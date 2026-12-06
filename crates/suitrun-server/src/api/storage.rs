use axum::body::Body;
use axum::http::{header, StatusCode};
use axum::response::Response;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use crate::error::{AppError, AppResult};
use crate::state::AppState;

pub(crate) fn safe_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("upload.bin");
    let mut out = String::new();
    for c in base.chars() {
        if out.len() >= 180 {
            break;
        }
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            out.push(c);
        } else if c.is_whitespace() {
            out.push('_');
        }
    }
    let out = out.trim_matches('.').to_string();
    if out.is_empty() {
        "upload.bin".into()
    } else {
        out
    }
}

pub(crate) async fn store_bytes(
    state: &AppState,
    storage_key: &str,
    data: &[u8],
) -> AppResult<String> {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let sha256 = hex::encode(hasher.finalize());
    let path: PathBuf = state.config.attachment_dir.join(storage_key);
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| AppError::Anyhow(e.into()))?;
    }
    tokio::fs::write(&path, data)
        .await
        .map_err(|e| AppError::Anyhow(e.into()))?;
    Ok(sha256)
}

pub(crate) async fn read_stored(state: &AppState, storage_key: &str) -> AppResult<Vec<u8>> {
    tokio::fs::read(state.config.attachment_dir.join(storage_key))
        .await
        .map_err(|_| AppError::NotFound)
}

pub(crate) fn attachment_response(
    filename: &str,
    content_type: String,
    data: Vec<u8>,
) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .body(Body::from(data))
        .unwrap()
}

pub(crate) async fn remove_stored(state: &AppState, storage_key: &str) {
    let _ = tokio::fs::remove_file(state.config.attachment_dir.join(storage_key)).await;
}
