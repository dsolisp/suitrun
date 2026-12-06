use axum::{
    body::Body,
    extract::{Multipart, Path, State},
    http::{header, StatusCode},
    response::Response,
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::{
    auth::AuthUser,
    error::{AppError, AppResult},
    state::AppState,
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/attachments", post(upload_attachment))
        .route(
            "/attachments/{id}",
            get(download_attachment).delete(delete_attachment),
        )
}

async fn upload_attachment(
    State(state): State<AppState>,
    user: AuthUser,
    mut multipart: Multipart,
) -> AppResult<(StatusCode, Json<Value>)> {
    user.require("cases.edit")?;

    let mut owner_type = String::from("case");
    let mut owner_id: Option<Uuid> = None;
    let mut project_id: Option<Uuid> = None;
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
            "owner_type" => {
                owner_type = field
                    .text()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?;
            }
            "owner_id" => {
                let t = field
                    .text()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?;
                owner_id = Some(
                    Uuid::parse_str(&t).map_err(|_| AppError::BadRequest("bad owner_id".into()))?,
                );
            }
            "project_id" => {
                let t = field
                    .text()
                    .await
                    .map_err(|e| AppError::BadRequest(e.to_string()))?;
                project_id = Some(
                    Uuid::parse_str(&t)
                        .map_err(|_| AppError::BadRequest("bad project_id".into()))?,
                );
            }
            "file" => {
                if let Some(fname) = field.file_name() {
                    filename = fname.to_string();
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

    let owner_id = owner_id.ok_or_else(|| AppError::BadRequest("owner_id required".into()))?;
    let project_id =
        project_id.ok_or_else(|| AppError::BadRequest("project_id required".into()))?;
    if data.is_empty() {
        return Err(AppError::BadRequest("file required".into()));
    }

    let mut hasher = Sha256::new();
    hasher.update(&data);
    let sha256 = hex::encode(hasher.finalize());
    let storage_key = format!("{}/{}_{}", project_id, Uuid::new_v4(), filename);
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

    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO attachments (owner_type, owner_id, project_id, filename, content_type, byte_size, sha256, storage_key, uploaded_by)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        RETURNING id
        "#,
    )
    .bind(&owner_type)
    .bind(owner_id)
    .bind(project_id)
    .bind(&filename)
    .bind(&content_type)
    .bind(data.len() as i64)
    .bind(&sha256)
    .bind(&storage_key)
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "filename": filename,
            "content_type": content_type,
            "byte_size": data.len(),
            "sha256": sha256
        })),
    ))
}

async fn download_attachment(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Response> {
    user.require("cases.view")?;
    let row: Option<(String, String, String)> = sqlx::query_as(
        r#"SELECT filename, content_type, storage_key FROM attachments WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((filename, content_type, storage_key)) = row else {
        return Err(AppError::NotFound);
    };
    let path: PathBuf = state.config.attachment_dir.join(&storage_key);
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

async fn delete_attachment(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require("cases.edit")?;
    let storage_key: Option<String> =
        sqlx::query_scalar("SELECT storage_key FROM attachments WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.db)
            .await?;
    let Some(storage_key) = storage_key else {
        return Err(AppError::NotFound);
    };
    sqlx::query("DELETE FROM attachments WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?;
    let path = state.config.attachment_dir.join(storage_key);
    let _ = tokio::fs::remove_file(path).await;
    Ok(StatusCode::NO_CONTENT)
}


