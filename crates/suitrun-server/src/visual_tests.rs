//! Visual triage: pixel diff + mock VLM (no GPU).

use std::io::Cursor;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use image::{ImageFormat, Rgba, RgbaImage};
use serde_json::json;
use tower::ServiceExt;

use crate::config::AiConfig;
use crate::jobs::{self, WorkerClients};
use crate::test_support::{auth, boot, mock_openai, seed_failed_run, send};
use crate::visual;

fn png_bytes(img: &RgbaImage) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png).unwrap();
    buf.into_inner()
}

fn solid(w: u32, h: u32, c: [u8; 4]) -> Vec<u8> {
    png_bytes(&RgbaImage::from_pixel(w, h, Rgba(c)))
}

fn multipart(kind: &str, filename: &str, data: &[u8]) -> (String, Vec<u8>) {
    let boundary = "----suitrunvisual";
    let mut body = Vec::new();
    body.extend(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"kind\"\r\n\r\n{kind}\r\n")
            .into_bytes(),
    );
    body.extend(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: image/png\r\n\r\n"
        )
        .into_bytes(),
    );
    body.extend_from_slice(data);
    body.extend(format!("\r\n--{boundary}--\r\n").into_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn upload_pair(
    app: &axum::Router,
    token: &str,
    result_id: &str,
    baseline: &[u8],
    actual: &[u8],
) {
    for (kind, data) in [("baseline", baseline), ("actual", actual)] {
        let (ct, body) = multipart(kind, &format!("{kind}.png"), data);
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/results/{result_id}/artifacts"))
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", ct)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
    }
}

async fn result_for_run(pool: &sqlx::PgPool, run_id: uuid::Uuid) -> uuid::Uuid {
    sqlx::query_scalar(
        "SELECT r.id FROM results r JOIN tests t ON t.id = r.test_id \
         WHERE t.run_id = $1 ORDER BY r.created_at LIMIT 1",
    )
    .bind(run_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

db_test!(
    visual_diff_vlm_override_and_status_unchanged,
    |pool, dir| {
        let identical = solid(16, 16, [20, 30, 40, 255]);
        let mut changed_img = RgbaImage::from_pixel(16, 16, Rgba([20, 30, 40, 255]));
        changed_img.put_pixel(8, 8, Rgba([255, 0, 0, 255]));
        let changed = png_bytes(&changed_img);

        // --- identical => no_change, zero adapter calls ---
        let (base_url, requests) =
            mock_openai(json!({"verdict":"regression","rationale":"x"})).await;
        let ai = AiConfig {
            enabled: true,
            base_url: base_url.clone(),
            model: "vision-test".into(),
            ..AiConfig::default()
        };
        let (state, app, token) = boot(pool.clone(), &dir, ai.clone()).await;
        let run_id = seed_failed_run(&app, &token).await;
        let result_id = result_for_run(&pool, run_id).await;
        let result_id_s = result_id.to_string();
        let status_before = {
            let (_, r) = send(
                &app,
                auth("GET", &format!("/results/{result_id_s}"), &token, None),
            )
            .await;
            r["status"].as_str().unwrap().to_string()
        };

        upload_pair(&app, &token, &result_id_s, &identical, &identical).await;
        let clients = WorkerClients {
            http: state.http.clone(),
            ai: ai.clone(),
            attachment_dir: dir.clone(),
        };
        assert_eq!(jobs::run_once(&pool, &clients, 10).await.unwrap(), 1);
        assert!(
            requests.lock().unwrap().is_empty(),
            "identical must skip VLM"
        );
        let (_, r) = send(
            &app,
            auth("GET", &format!("/results/{result_id_s}"), &token, None),
        )
        .await;
        assert_eq!(r["visual"]["effective_verdict"], "no_change", "{r}");
        assert_eq!(r["status"], status_before);

        // --- real change => regression via mock ---
        let run_id2 = seed_failed_run(&app, &token).await;
        let result2 = result_for_run(&pool, run_id2).await.to_string();
        upload_pair(&app, &token, &result2, &identical, &changed).await;
        assert_eq!(jobs::run_once(&pool, &clients, 10).await.unwrap(), 1);
        assert_eq!(requests.lock().unwrap().len(), 1);
        let (_, r2) = send(
            &app,
            auth("GET", &format!("/results/{result2}"), &token, None),
        )
        .await;
        assert_eq!(r2["visual"]["effective_verdict"], "regression", "{r2}");
        assert!(r2["visual"]["diff_ratio"].as_f64().unwrap() > 0.0);
        assert_eq!(r2["status"], "failed");

        // --- noise path + status unchanged ---
        let (noise_url, noise_reqs) =
            mock_openai(json!({"verdict":"noise","rationale":"aa flicker"})).await;
        let ai_noise = AiConfig {
            enabled: true,
            base_url: noise_url,
            model: "vision-noise".into(),
            ..AiConfig::default()
        };
        let (state_n, app_n, token_n) = boot(pool.clone(), &dir, ai_noise.clone()).await;
        let run_n = seed_failed_run(&app_n, &token_n).await;
        let result_n = result_for_run(&pool, run_n).await;
        let result_n_s = result_n.to_string();
        upload_pair(&app_n, &token_n, &result_n_s, &identical, &changed).await;
        let clients_n = WorkerClients {
            http: state_n.http.clone(),
            ai: ai_noise,
            attachment_dir: dir.clone(),
        };
        assert_eq!(jobs::run_once(&pool, &clients_n, 10).await.unwrap(), 1);
        assert_eq!(noise_reqs.lock().unwrap().len(), 1);
        let (_, rn) = send(
            &app_n,
            auth("GET", &format!("/results/{result_n_s}"), &token_n, None),
        )
        .await;
        assert_eq!(rn["visual"]["effective_verdict"], "noise", "{rn}");
        assert_eq!(rn["status"], "failed");

        // --- override + audit ---
        let (st, ov) = send(
            &app_n,
            auth(
                "POST",
                &format!("/results/{result_n_s}/visual/override"),
                &token_n,
                Some(r#"{"verdict":"regression","rationale":"real bug"}"#),
            ),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{ov}");
        let (_, rn2) = send(
            &app_n,
            auth("GET", &format!("/results/{result_n_s}"), &token_n, None),
        )
        .await;
        assert_eq!(rn2["visual"]["effective_verdict"], "regression");
        assert_eq!(rn2["visual"]["override_verdict"], "regression");
        assert_eq!(rn2["status"], "failed");
        let audits: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_events WHERE action = $1 AND entity_id = $2",
        )
        .bind(visual::VISUAL_OVERRIDE_ACTION)
        .bind(result_n)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audits, 1);

        // AI off still records a diff-only row.
        let ai_off = AiConfig {
            enabled: false,
            ..AiConfig::default()
        };
        let (state_off, app_off, token_off) = boot(pool.clone(), &dir, ai_off.clone()).await;
        let run_off = seed_failed_run(&app_off, &token_off).await;
        let result_off = result_for_run(&pool, run_off).await.to_string();
        upload_pair(&app_off, &token_off, &result_off, &identical, &changed).await;
        let clients_off = WorkerClients {
            http: state_off.http.clone(),
            ai: ai_off,
            attachment_dir: dir.clone(),
        };
        assert_eq!(jobs::run_once(&pool, &clients_off, 10).await.unwrap(), 1);
        let (_, ro) = send(
            &app_off,
            auth("GET", &format!("/results/{result_off}"), &token_off, None),
        )
        .await;
        assert!(ro["visual"]["model_verdict"].is_null(), "{ro}");
        assert!(ro["visual"]["diff_ratio"].as_f64().unwrap() > 0.0);
        let _ = VisualVerdict::Regression;
    }
);
