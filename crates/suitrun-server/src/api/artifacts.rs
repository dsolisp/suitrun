use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::{header, StatusCode},
    response::Response,
    routing::get,
    Json, Router,
};
use chrono::Utc;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use super::results::{get_result, ResultArtifactRecord};
use crate::{
    auth::AuthUser,
    error::{AppError, AppResult},
    state::AppState,
};

/// Largest accepted result-artifact file. Multipart overhead sits on top.
const MAX_ARTIFACT_BYTES: usize = 64 * 1024 * 1024;
const MAX_ARTIFACT_BODY: usize = MAX_ARTIFACT_BYTES + 256 * 1024;

/// Result reads and artifact uploads. The body limit is raised here so a trace
/// can exceed the 2 MiB default without raising it for every JSON route.
pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/results/{id}", get(get_result))
        .route(
            "/results/{id}/artifacts",
            axum::routing::post(upload_result_artifact).get(list_result_artifacts),
        )
        .route(
            "/results/{id}/artifacts/{artifact_id}",
            get(download_result_artifact).delete(delete_result_artifact),
        )
        .layer(DefaultBodyLimit::max(MAX_ARTIFACT_BODY))
}

fn parse_artifact_kind(raw: &str) -> AppResult<&'static str> {
    let kind = raw.trim().to_ascii_lowercase();
    match kind.as_str() {
        "screenshot" => Ok("screenshot"),
        "trace" => Ok("trace"),
        "video" => Ok("video"),
        "log" => Ok("log"),
        "other" => Ok("other"),
        "" => Err(AppError::BadRequest(
            "kind is required (screenshot, trace, video, log, or other)".into(),
        )),
        _ => Err(AppError::BadRequest(
            "kind must be one of: screenshot, trace, video, log, other".into(),
        )),
    }
}

fn safe_filename(raw: &str) -> String {
    let base = std::path::Path::new(raw)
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

async fn result_project_id(state: &AppState, result_id: Uuid) -> AppResult<Uuid> {
    let project_id: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT r.project_id
        FROM results res
        JOIN tests t ON t.id = res.test_id
        JOIN runs r ON r.id = t.run_id
        WHERE res.id = $1
        "#,
    )
    .bind(result_id)
    .fetch_optional(&state.db)
    .await?;
    project_id.ok_or(AppError::NotFound)
}

#[derive(Debug, sqlx::FromRow)]
struct ArtifactRow {
    id: Uuid,
    result_id: Uuid,
    project_id: Uuid,
    kind: String,
    filename: String,
    content_type: String,
    byte_size: i64,
    sha256: String,
    uploaded_by: Option<Uuid>,
    created_at: chrono::DateTime<Utc>,
}

impl ArtifactRow {
    fn into_record(self) -> ResultArtifactRecord {
        ResultArtifactRecord {
            id: self.id,
            result_id: self.result_id,
            project_id: self.project_id,
            kind: self.kind,
            filename: self.filename,
            content_type: self.content_type,
            byte_size: self.byte_size,
            sha256: self.sha256,
            uploaded_by: self.uploaded_by,
            created_at: self.created_at,
        }
    }
}

async fn upload_result_artifact(
    State(state): State<AppState>,
    user: AuthUser,
    Path(result_id): Path<Uuid>,
    mut multipart: Multipart,
) -> AppResult<(StatusCode, Json<ResultArtifactRecord>)> {
    user.require("results.edit")?;
    let project_id = result_project_id(&state, result_id).await?;

    let mut kind_raw: Option<String> = None;
    let mut filename = String::from("upload.bin");
    let mut content_type = String::from("application/octet-stream");
    let mut data: Vec<u8> = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "kind" => {
                kind_raw = Some(
                    field
                        .text()
                        .await
                        .map_err(|e| AppError::BadRequest(e.to_string()))?,
                );
            }
            "file" => {
                if let Some(fname) = field.file_name() {
                    filename = safe_filename(fname);
                }
                if let Some(ct) = field.content_type() {
                    content_type = ct.to_string();
                }
                data = field
                    .bytes()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?
                    .to_vec();
            }
            _ => {}
        }
    }

    let kind = parse_artifact_kind(kind_raw.as_deref().unwrap_or(""))?;
    if data.is_empty() {
        return Err(AppError::BadRequest("file required".into()));
    }
    if data.len() > MAX_ARTIFACT_BYTES {
        return Err(AppError::BadRequest(format!(
            "artifact exceeds {} MiB limit",
            MAX_ARTIFACT_BYTES / (1024 * 1024)
        )));
    }

    let mut hasher = Sha256::new();
    hasher.update(&data);
    let sha256 = hex::encode(hasher.finalize());
    let storage_key = format!(
        "{project_id}/results/{result_id}/{}_{filename}",
        Uuid::new_v4()
    );
    let path = state.config.attachment_dir.join(&storage_key);
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| AppError::Anyhow(e.into()))?;
    }
    let mut file = tokio::fs::File::create(&path)
        .await
        .map_err(|e| AppError::Anyhow(e.into()))?;
    file.write_all(&data)
        .await
        .map_err(|e| AppError::Anyhow(e.into()))?;

    let row: ArtifactRow = sqlx::query_as(
        r#"
        INSERT INTO result_artifacts (
            result_id, project_id, kind, filename, content_type, byte_size, sha256, storage_key, uploaded_by
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING id, result_id, project_id, kind, filename, content_type, byte_size, sha256, uploaded_by, created_at
        "#,
    )
    .bind(result_id)
    .bind(project_id)
    .bind(kind)
    .bind(&filename)
    .bind(&content_type)
    .bind(data.len() as i64)
    .bind(&sha256)
    .bind(&storage_key)
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;

    Ok((StatusCode::CREATED, Json(row.into_record())))
}

async fn list_result_artifacts(
    State(state): State<AppState>,
    user: AuthUser,
    Path(result_id): Path<Uuid>,
) -> AppResult<Json<Vec<ResultArtifactRecord>>> {
    user.require("cases.view")?;
    let exists: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM results WHERE id = $1")
        .bind(result_id)
        .fetch_optional(&state.db)
        .await?;
    if exists.is_none() {
        return Err(AppError::NotFound);
    }
    let rows: Vec<ArtifactRow> = sqlx::query_as(
        r#"
        SELECT id, result_id, project_id, kind, filename, content_type, byte_size, sha256, uploaded_by, created_at
        FROM result_artifacts
        WHERE result_id = $1
        ORDER BY created_at, id
        "#,
    )
    .bind(result_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(
        rows.into_iter().map(ArtifactRow::into_record).collect(),
    ))
}

async fn download_result_artifact(
    State(state): State<AppState>,
    user: AuthUser,
    Path((result_id, artifact_id)): Path<(Uuid, Uuid)>,
) -> AppResult<Response> {
    user.require("cases.view")?;
    let row: Option<(String, String, String)> = sqlx::query_as(
        r#"
        SELECT filename, content_type, storage_key
        FROM result_artifacts
        WHERE id = $1 AND result_id = $2
        "#,
    )
    .bind(artifact_id)
    .bind(result_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((filename, content_type, storage_key)) = row else {
        return Err(AppError::NotFound);
    };
    let path = state.config.attachment_dir.join(&storage_key);
    let data = tokio::fs::read(&path)
        .await
        .map_err(|_| AppError::NotFound)?;
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .body(Body::from(data))
        .unwrap())
}

async fn delete_result_artifact(
    State(state): State<AppState>,
    user: AuthUser,
    Path((result_id, artifact_id)): Path<(Uuid, Uuid)>,
) -> AppResult<StatusCode> {
    user.require("results.edit")?;
    let storage_key: Option<String> = sqlx::query_scalar(
        "SELECT storage_key FROM result_artifacts WHERE id = $1 AND result_id = $2",
    )
    .bind(artifact_id)
    .bind(result_id)
    .fetch_optional(&state.db)
    .await?;
    let Some(storage_key) = storage_key else {
        return Err(AppError::NotFound);
    };
    sqlx::query("DELETE FROM result_artifacts WHERE id = $1 AND result_id = $2")
        .bind(artifact_id)
        .bind(result_id)
        .execute(&state.db)
        .await?;
    let path = state.config.attachment_dir.join(storage_key);
    let _ = tokio::fs::remove_file(path).await;
    Ok(StatusCode::NO_CONTENT)
}


