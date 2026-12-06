use axum::body::Body;
use axum::http::{StatusCode, header};
use axum::response::Response;
use sha2::{Digest, Sha256};
use std::path::Path;
use tokio::io::AsyncWriteExt;

use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// Client-supplied names are metadata only. Strip path components and unsafe chars.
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

/// Quoted-string Content-Disposition value; blocks quote/CRLF header injection.
pub(crate) fn content_disposition_attachment(filename: &str) -> String {
    let safe: String = filename
        .chars()
        .map(|c| match c {
            '"' | '\\' | '\r' | '\n' => '_',
            c if c.is_ascii() && !c.is_control() => c,
            _ => '_',
        })
        .take(180)
        .collect();
    let safe = if safe.is_empty() {
        "download"
    } else {
        safe.as_str()
    };
    format!("attachment; filename=\"{safe}\"")
}

pub(crate) struct StoredBytes {
    pub storage_key: String,
    pub sha256: String,
    pub byte_size: i64,
}

/// Persist bytes under a server-generated relative key. Never put client names in `storage_key`.
pub(crate) async fn store_bytes(
    root: &Path,
    storage_key: String,
    data: &[u8],
) -> AppResult<StoredBytes> {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let sha256 = hex::encode(hasher.finalize());
    let path = root.join(&storage_key);
    if !path.starts_with(root) {
        return Err(AppError::BadRequest("invalid storage key".into()));
    }
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| AppError::Anyhow(e.into()))?;
    }
    let mut file = tokio::fs::File::create(&path)
        .await
        .map_err(|e| AppError::Anyhow(e.into()))?;
    file.write_all(data)
        .await
        .map_err(|e| AppError::Anyhow(e.into()))?;
    Ok(StoredBytes {
        storage_key,
        sha256,
        byte_size: data.len() as i64,
    })
}

pub(crate) async fn read_stored(state: &AppState, storage_key: &str) -> AppResult<Vec<u8>> {
    tokio::fs::read(state.config.attachment_dir.join(storage_key))
        .await
        .map_err(|_| AppError::NotFound)
}

pub(crate) fn attachment_response(filename: &str, content_type: String, data: Vec<u8>) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CONTENT_DISPOSITION,
            content_disposition_attachment(filename),
        )
        .body(Body::from(data))
        .unwrap()
}

pub(crate) async fn remove_stored(state: &AppState, storage_key: &str) {
    let _ = tokio::fs::remove_file(state.config.attachment_dir.join(storage_key)).await;
}

#[cfg(test)]
mod storage_path_tests {
    use super::{content_disposition_attachment, safe_filename};

    #[test]
    fn safe_filename_strips_traversal_and_absolute_paths() {
        assert_eq!(safe_filename("../../escape.txt"), "escape.txt");
        assert_eq!(safe_filename("/etc/passwd"), "passwd");
        assert_eq!(safe_filename("a/b/c.bin"), "c.bin");
        // Backslash is not a path separator on Unix; it is stripped as unsafe.
        let win = safe_filename(r"..\..\windows\system32\x");
        assert!(!win.contains('\\'));
        assert!(!win.contains('/'));
    }

    #[test]
    fn safe_filename_flattens_encoded_separators() {
        // Multipart filenames are not URL-decoded; %2F is not a path separator.
        // Non-alnum chars (including '%') are stripped, so the name stays a single component.
        assert_eq!(safe_filename("..%2Fescape.txt"), "2Fescape.txt");
        assert_eq!(safe_filename("%2e%2e%2fescape.txt"), "2e2e2fescape.txt");
        for raw in ["..%2Fescape.txt", "%2e%2e%2fescape.txt", "a%5Cb.bin"] {
            let name = safe_filename(raw);
            assert!(!name.contains('/'), "{raw} -> {name}");
            assert!(!name.contains('\\'), "{raw} -> {name}");
        }
    }

    #[test]
    fn content_disposition_escapes_quotes_and_crlf() {
        let header = content_disposition_attachment("say\"hi\r\nX-Injected: 1.txt");
        assert!(!header.contains('\r'));
        assert!(!header.contains('\n'));
        assert_eq!(header, "attachment; filename=\"say_hi__X-Injected: 1.txt\"");
    }
}
