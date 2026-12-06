//! Pixel-diff first, optional local VLM on failed crops (issue #14).

use std::io::Cursor;
use std::path::Path;

use base64::Engine;
use image::{imageops, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit;
use crate::config::AiConfig;
use crate::error::{AppError, AppResult};
use crate::labeling::chat_json;

pub const VISUAL_OVERRIDE_ACTION: &str = "visual.triage.override";
pub const VISUAL_MODEL_ACTION: &str = "visual.triage.model";

const PIXEL_TOL: u8 = 8;
const RATIO_THRESHOLD: f64 = 0.001;
const CROP_PAD: u32 = 8;
const MAX_EDGE: u32 = 512;

const VLM_SYSTEM: &str = "Compare baseline and actual image crops. JSON only: \
{\"verdict\":\"regression\"|\"noise\",\"rationale\":\"…\"}. \
Noise includes anti-aliasing, font hinting, animation flicker. \
Regression is a real UI change. Never change test status.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum VisualVerdict {
    NoChange,
    Regression,
    Noise,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct VisualTriage {
    pub diff_ratio: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_verdict: Option<VisualVerdict>,
    pub model_rationale: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub override_verdict: Option<VisualVerdict>,
    pub override_rationale: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_verdict: Option<VisualVerdict>,
}

#[derive(Debug, Deserialize)]
struct VlmOut {
    verdict: VisualVerdict,
    #[serde(default)]
    rationale: String,
}

#[derive(Debug, sqlx::FromRow)]
struct ArtifactRow {
    kind: String,
    storage_key: String,
}

#[derive(Debug, Clone, Copy)]
struct BBox {
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

#[derive(Debug)]
struct DiffResult {
    ratio: f64,
    /// None when ratio is at/below threshold.
    bbox: Option<BBox>,
}

fn decode_png(bytes: &[u8]) -> AppResult<RgbaImage> {
    let img = image::load_from_memory(bytes)
        .map_err(|e| AppError::BadRequest(format!("invalid image: {e}")))?;
    Ok(img.to_rgba8())
}

fn pixel_diff(a: &RgbaImage, b: &RgbaImage) -> DiffResult {
    if a.dimensions() != b.dimensions() {
        let (w, h) = b.dimensions();
        return DiffResult {
            ratio: 1.0,
            bbox: Some(BBox {
                x0: 0,
                y0: 0,
                x1: w.saturating_sub(1),
                y1: h.saturating_sub(1),
            }),
        };
    }
    let (w, h) = a.dimensions();
    let total = (w as u64).saturating_mul(h as u64).max(1);
    let mut changed = 0u64;
    let mut x0 = w;
    let mut y0 = h;
    let mut x1 = 0u32;
    let mut y1 = 0u32;
    for y in 0..h {
        for x in 0..w {
            let pa = a.get_pixel(x, y).0;
            let pb = b.get_pixel(x, y).0;
            let hot = (0..3).any(|i| pa[i].abs_diff(pb[i]) > PIXEL_TOL);
            if hot {
                changed += 1;
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    let ratio = changed as f64 / total as f64;
    if ratio <= RATIO_THRESHOLD {
        DiffResult { ratio, bbox: None }
    } else {
        DiffResult {
            ratio,
            bbox: Some(BBox { x0, y0, x1, y1 }),
        }
    }
}

fn crop_downscale(img: &RgbaImage, bbox: BBox) -> AppResult<Vec<u8>> {
    let (w, h) = img.dimensions();
    let x0 = bbox.x0.saturating_sub(CROP_PAD);
    let y0 = bbox.y0.saturating_sub(CROP_PAD);
    let x1 = (bbox.x1 + CROP_PAD).min(w.saturating_sub(1));
    let y1 = (bbox.y1 + CROP_PAD).min(h.saturating_sub(1));
    let cw = (x1 - x0 + 1).max(1);
    let ch = (y1 - y0 + 1).max(1);
    let cropped = imageops::crop_imm(img, x0, y0, cw, ch).to_image();
    let (cw, ch) = cropped.dimensions();
    let edge = cw.max(ch).max(1);
    let scaled = if edge > MAX_EDGE {
        let scale = MAX_EDGE as f32 / edge as f32;
        let nw = ((cw as f32) * scale).round().max(1.0) as u32;
        let nh = ((ch as f32) * scale).round().max(1.0) as u32;
        imageops::resize(&cropped, nw, nh, imageops::FilterType::Triangle)
    } else {
        cropped
    };
    let mut buf = Cursor::new(Vec::new());
    scaled
        .write_to(&mut buf, ImageFormat::Png)
        .map_err(|e| AppError::Anyhow(anyhow::anyhow!("png encode: {e}")))?;
    Ok(buf.into_inner())
}

fn data_url_png(png: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    )
}

async fn load_pair(
    pool: &PgPool,
    attachment_dir: &Path,
    result_id: Uuid,
) -> AppResult<(RgbaImage, RgbaImage, Uuid)> {
    let rows: Vec<ArtifactRow> = sqlx::query_as(
        "SELECT kind, storage_key FROM result_artifacts \
         WHERE result_id = $1 AND kind IN ('baseline', 'actual')",
    )
    .bind(result_id)
    .fetch_all(pool)
    .await?;
    let project_id: Uuid = sqlx::query_scalar(
        "SELECT r.project_id FROM results res \
         JOIN tests t ON t.id = res.test_id JOIN runs r ON r.id = t.run_id \
         WHERE res.id = $1",
    )
    .bind(result_id)
    .fetch_optional(pool)
    .await?
    .ok_or(AppError::NotFound)?;
    let mut baseline = None;
    let mut actual = None;
    for row in rows {
        let bytes = tokio::fs::read(attachment_dir.join(&row.storage_key))
            .await
            .map_err(|e| AppError::Anyhow(anyhow::anyhow!("read artifact: {e}")))?;
        let img = decode_png(&bytes)?;
        match row.kind.as_str() {
            "baseline" => baseline = Some(img),
            "actual" => actual = Some(img),
            _ => {}
        }
    }
    let (Some(b), Some(a)) = (baseline, actual) else {
        return Err(AppError::BadRequest(
            "baseline and actual artifacts required".into(),
        ));
    };
    Ok((b, a, project_id))
}

async fn upsert_model(
    pool: &PgPool,
    result_id: Uuid,
    project_id: Uuid,
    diff_ratio: f64,
    verdict: Option<VisualVerdict>,
    rationale: &str,
    model: Option<&str>,
) -> AppResult<()> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO result_visual_triage \
         (result_id, project_id, diff_ratio, model_verdict, model_rationale, model, updated_at) \
         VALUES ($1,$2,$3,$4,$5,$6,now()) \
         ON CONFLICT (result_id) DO UPDATE SET \
           diff_ratio = EXCLUDED.diff_ratio, \
           model_verdict = EXCLUDED.model_verdict, \
           model_rationale = EXCLUDED.model_rationale, \
           model = EXCLUDED.model, \
           updated_at = now()",
    )
    .bind(result_id)
    .bind(project_id)
    .bind(diff_ratio)
    .bind(verdict)
    .bind(rationale)
    .bind(model)
    .execute(&mut *tx)
    .await?;
    audit::insert_event(
        &mut *tx,
        None,
        VISUAL_MODEL_ACTION,
        "result",
        result_id,
        Some(project_id),
        json!({
            "diff_ratio": diff_ratio,
            "model_verdict": verdict,
            "model": model,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Run pixel diff (+ optional VLM). Never mutates result status.
pub async fn triage_result(
    pool: &PgPool,
    attachment_dir: &Path,
    http: &reqwest::Client,
    ai: &AiConfig,
    result_id: Uuid,
) -> AppResult<()> {
    let (baseline, actual, project_id) = load_pair(pool, attachment_dir, result_id).await?;
    let diff = pixel_diff(&baseline, &actual);
    let Some(bbox) = diff.bbox else {
        upsert_model(
            pool,
            result_id,
            project_id,
            diff.ratio,
            Some(VisualVerdict::NoChange),
            "",
            None,
        )
        .await?;
        return Ok(());
    };

    if !ai.enabled {
        upsert_model(pool, result_id, project_id, diff.ratio, None, "", None).await?;
        return Ok(());
    }

    let base_png = crop_downscale(&baseline, bbox)?;
    let act_png = crop_downscale(&actual, bbox)?;
    let user = json!([
        {"type": "text", "text": "baseline crop then actual crop"},
        {"type": "image_url", "image_url": {"url": data_url_png(&base_png)}},
        {"type": "image_url", "image_url": {"url": data_url_png(&act_png)}},
    ]);
    let (out, _): (VlmOut, Value) = chat_json(http, ai, VLM_SYSTEM, user).await?;
    let verdict = match out.verdict {
        VisualVerdict::Regression | VisualVerdict::Noise => out.verdict,
        VisualVerdict::NoChange => VisualVerdict::Noise,
    };
    upsert_model(
        pool,
        result_id,
        project_id,
        diff.ratio,
        Some(verdict),
        &out.rationale,
        Some(&ai.model),
    )
    .await?;
    Ok(())
}

pub async fn override_verdict(
    pool: &PgPool,
    result_id: Uuid,
    actor_id: Uuid,
    verdict: VisualVerdict,
    rationale: &str,
) -> AppResult<()> {
    let mut tx = pool.begin().await?;
    let project_id: Uuid = sqlx::query_scalar(
        "SELECT r.project_id FROM results res \
         JOIN tests t ON t.id = res.test_id JOIN runs r ON r.id = t.run_id \
         WHERE res.id = $1",
    )
    .bind(result_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(AppError::NotFound)?;
    sqlx::query(
        "INSERT INTO result_visual_triage \
         (result_id, project_id, diff_ratio, override_verdict, override_rationale, \
          overridden_by, overridden_at, updated_at) \
         VALUES ($1,$2,0,$3,$4,$5,now(),now()) \
         ON CONFLICT (result_id) DO UPDATE SET \
           override_verdict = EXCLUDED.override_verdict, \
           override_rationale = EXCLUDED.override_rationale, \
           overridden_by = EXCLUDED.overridden_by, \
           overridden_at = now(), \
           updated_at = now()",
    )
    .bind(result_id)
    .bind(project_id)
    .bind(verdict)
    .bind(rationale)
    .bind(actor_id)
    .execute(&mut *tx)
    .await?;
    audit::insert_event(
        &mut *tx,
        Some(actor_id),
        VISUAL_OVERRIDE_ACTION,
        "result",
        result_id,
        Some(project_id),
        json!({ "verdict": verdict, "rationale": rationale }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct VisualRow {
    diff_ratio: f64,
    model_verdict: Option<VisualVerdict>,
    model_rationale: String,
    model: Option<String>,
    override_verdict: Option<VisualVerdict>,
    override_rationale: String,
}

pub async fn load_for_result(pool: &PgPool, result_id: Uuid) -> AppResult<Option<VisualTriage>> {
    let row: Option<VisualRow> = sqlx::query_as(
        "SELECT diff_ratio, model_verdict, model_rationale, model, \
                override_verdict, override_rationale \
         FROM result_visual_triage WHERE result_id = $1",
    )
    .bind(result_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| VisualTriage {
        diff_ratio: r.diff_ratio,
        model_verdict: r.model_verdict,
        model_rationale: r.model_rationale,
        model: r.model,
        override_verdict: r.override_verdict,
        override_rationale: r.override_rationale,
        effective_verdict: r.override_verdict.or(r.model_verdict),
    }))
}

#[cfg(test)]
mod unit {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn solid(w: u32, h: u32, c: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba(c))
    }

    #[test]
    fn identical_is_no_change() {
        let a = solid(8, 8, [10, 20, 30, 255]);
        let d = pixel_diff(&a, &a);
        assert!(d.bbox.is_none());
        assert!(d.ratio <= RATIO_THRESHOLD);
    }

    #[test]
    fn visible_change_has_bbox() {
        let mut a = solid(16, 16, [0, 0, 0, 255]);
        let b = a.clone();
        a.put_pixel(4, 5, Rgba([255, 0, 0, 255]));
        let d = pixel_diff(&a, &b);
        assert!(d.bbox.is_some());
        assert!(d.ratio > RATIO_THRESHOLD);
    }

    #[test]
    fn dimension_mismatch_is_full_change() {
        let a = solid(4, 4, [0, 0, 0, 255]);
        let b = solid(8, 8, [0, 0, 0, 255]);
        let d = pixel_diff(&a, &b);
        assert_eq!(d.ratio, 1.0);
        assert!(d.bbox.is_some());
    }
}
