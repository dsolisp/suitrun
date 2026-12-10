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

use crate::api::storage::read_stored;
use crate::api::{project_of, Owned};
use crate::audit;
use crate::config::AiConfig;
use crate::error::{AppError, AppResult};
use crate::labeling::chat_json;

pub const VISUAL_OVERRIDE_ACTION: &str = "visual.triage.override";
pub const VISUAL_MODEL_ACTION: &str = "visual.triage.model";

/// Nullable JSONB matching [`VisualTriage`]; join alias must be `v` (`result_visual_triage`).
pub const VISUAL_JSON_SELECT: &str =
    "CASE WHEN v.result_id IS NULL THEN NULL ELSE jsonb_build_object(\
'diff_ratio', v.diff_ratio, \
'model_verdict', v.model_verdict, \
'model_rationale', v.model_rationale, \
'model', v.model, \
'override_verdict', v.override_verdict, \
'override_rationale', v.override_rationale, \
'effective_verdict', COALESCE(v.override_verdict, v.model_verdict)\
) END";

const PIXEL_TOL: u8 = 8;
const RATIO_THRESHOLD: f64 = 0.001;
const CROP_PAD: u32 = 8;
const MAX_EDGE: u32 = 512;

const VLM_SYSTEM: &str = "Compare baseline and actual image crops. JSON only: \
{\"verdict\":\"regression\"|\"noise\",\"rationale\":\"…\"}. \
Noise includes anti-aliasing, font hinting, animation flicker. \
Regression is a real UI change. Never change test status.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[sqlx(type_name = "visual_verdict", rename_all = "snake_case")]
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
#[serde(rename_all = "snake_case")]
enum VlmVerdict {
    Regression,
    Noise,
}

impl From<VlmVerdict> for VisualVerdict {
    fn from(v: VlmVerdict) -> Self {
        match v {
            VlmVerdict::Regression => Self::Regression,
            VlmVerdict::Noise => Self::Noise,
        }
    }
}

#[derive(Debug, Deserialize)]
struct VlmOut {
    verdict: VlmVerdict,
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
) -> AppResult<(RgbaImage, RgbaImage)> {
    let rows: Vec<ArtifactRow> = sqlx::query_as(
        "SELECT kind, storage_key FROM result_artifacts \
         WHERE result_id = $1 AND kind IN ('baseline', 'actual')",
    )
    .bind(result_id)
    .fetch_all(pool)
    .await?;
    let mut baseline = None;
    let mut actual = None;
    for row in rows {
        let bytes = read_stored(attachment_dir, &row.storage_key).await?;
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
    Ok((b, a))
}

async fn commit_with_audit(
    mut tx: sqlx::Transaction<'_, sqlx::Postgres>,
    result_id: Uuid,
    actor_id: Option<Uuid>,
    action: &str,
    details: Value,
) -> AppResult<()> {
    let project_id = project_of(&mut *tx, Owned::Result, result_id).await?;
    audit::insert_event(
        &mut *tx,
        actor_id,
        action,
        "result",
        result_id,
        Some(project_id),
        details,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Persist model (or pixel-only) fields and audit.
async fn save_model(
    pool: &PgPool,
    result_id: Uuid,
    diff_ratio: f64,
    verdict: Option<VisualVerdict>,
    rationale: &str,
    model: Option<&str>,
) -> AppResult<()> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO result_visual_triage \
         (result_id, diff_ratio, model_verdict, model_rationale, model, updated_at) \
         VALUES ($1,$2,$3,$4,$5,now()) \
         ON CONFLICT (result_id) DO UPDATE SET \
           diff_ratio = EXCLUDED.diff_ratio, \
           model_verdict = EXCLUDED.model_verdict, \
           model_rationale = EXCLUDED.model_rationale, \
           model = EXCLUDED.model, \
           updated_at = now()",
    )
    .bind(result_id)
    .bind(diff_ratio)
    .bind(verdict)
    .bind(rationale)
    .bind(model)
    .execute(&mut *tx)
    .await?;
    commit_with_audit(
        tx,
        result_id,
        None,
        VISUAL_MODEL_ACTION,
        json!({
            "diff_ratio": diff_ratio,
            "model_verdict": verdict,
            "model": model,
        }),
    )
    .await
}

/// Run pixel diff (+ optional VLM). Never mutates result status.
pub async fn triage_result(
    pool: &PgPool,
    attachment_dir: &Path,
    http: &reqwest::Client,
    ai: &AiConfig,
    result_id: Uuid,
) -> AppResult<()> {
    let (baseline, actual) = load_pair(pool, attachment_dir, result_id).await?;
    let diff = pixel_diff(&baseline, &actual);
    let Some(bbox) = diff.bbox else {
        save_model(
            pool,
            result_id,
            diff.ratio,
            Some(VisualVerdict::NoChange),
            "",
            None,
        )
        .await?;
        return Ok(());
    };

    if !ai.enabled {
        save_model(pool, result_id, diff.ratio, None, "", None).await?;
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
    save_model(
        pool,
        result_id,
        diff.ratio,
        Some(out.verdict.into()),
        &out.rationale,
        Some(&ai.model),
    )
    .await?;
    Ok(())
}

/// Human override of an existing visual triage row. 404 if none.
pub async fn override_verdict(
    pool: &PgPool,
    result_id: Uuid,
    actor_id: Uuid,
    verdict: VisualVerdict,
    rationale: &str,
) -> AppResult<()> {
    let mut tx = pool.begin().await?;
    let updated: Option<(Uuid,)> = sqlx::query_as(
        "UPDATE result_visual_triage SET \
           override_verdict = $2, override_rationale = $3, \
           overridden_by = $4, overridden_at = now(), updated_at = now() \
         WHERE result_id = $1 \
         RETURNING result_id",
    )
    .bind(result_id)
    .bind(verdict)
    .bind(rationale)
    .bind(actor_id)
    .fetch_optional(&mut *tx)
    .await?;
    if updated.is_none() {
        return Err(AppError::NotFound);
    }
    commit_with_audit(
        tx,
        result_id,
        Some(actor_id),
        VISUAL_OVERRIDE_ACTION,
        json!({ "verdict": verdict, "rationale": rationale }),
    )
    .await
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
