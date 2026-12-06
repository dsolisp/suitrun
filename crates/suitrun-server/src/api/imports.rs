use axum::{
    extract::State,
    routing::post,
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use super::cases::{create_case_in_project, CaseStepInput, CreateCase};
use crate::{
    auth::AuthUser,
    error::{AppError, AppResult},
    imports::{parse_testlink_xml, parse_testrail_csv},
    state::AppState,
};

pub(crate) fn router() -> Router<AppState> {
    Router::new()
        .route("/imports/testlink-xml", post(import_testlink_xml))
        .route("/imports/testrail-csv", post(import_testrail_csv))
}

#[derive(Debug, Deserialize)]
struct ImportBody {
    project_id: Uuid,
    folder_id: Option<Uuid>,
    content: String,
}

async fn ensure_import_folder(
    state: &AppState,
    project_id: Uuid,
    folder_id: Option<Uuid>,
) -> AppResult<Uuid> {
    if let Some(fid) = folder_id {
        return Ok(fid);
    }
    let root: Option<Uuid> = sqlx::query_scalar(
        r#"SELECT id FROM folders WHERE project_id = $1 AND parent_id IS NULL ORDER BY position LIMIT 1"#,
    )
    .bind(project_id)
    .fetch_optional(&state.db)
    .await?;
    root.ok_or_else(|| AppError::BadRequest("no root folder; create a project first".into()))
}

async fn import_cases_into_project(
    state: &AppState,
    user: &AuthUser,
    project_id: Uuid,
    folder_id: Uuid,
    cases: Vec<crate::imports::ImportedCase>,
) -> AppResult<Json<Value>> {
    let mut created = 0usize;
    let mut imported = Vec::new();
    for c in cases {
        let create = CreateCase {
            folder_id,
            title: c.title.clone(),
            priority: "medium".into(),
            case_type: "functional".into(),
            tags: vec!["imported".into()],
            summary: c.summary.clone(),
            preconditions: c.preconditions.clone(),
            steps: c
                .steps
                .iter()
                .map(|(a, e)| CaseStepInput {
                    action: a.clone(),
                    expected: e.clone(),
                    shared_step_id: None,
                })
                .collect(),
        };
        match create_case_in_project(state, user.id, project_id, create).await {
            Ok(v) => {
                created += 1;
                imported.push(v);
            }
            Err(e) => {
                imported.push(json!({ "error": e.to_string(), "title": c.title }));
            }
        }
    }
    Ok(Json(json!({ "created": created, "cases": imported })))
}

async fn import_testlink_xml(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<ImportBody>,
) -> AppResult<Json<Value>> {
    user.require("cases.edit")?;
    let cases = parse_testlink_xml(&body.content)?;
    let folder_id = ensure_import_folder(&state, body.project_id, body.folder_id).await?;
    import_cases_into_project(&state, &user, body.project_id, folder_id, cases).await
}

async fn import_testrail_csv(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<ImportBody>,
) -> AppResult<Json<Value>> {
    user.require("cases.edit")?;
    let cases = parse_testrail_csv(&body.content)?;
    let folder_id = ensure_import_folder(&state, body.project_id, body.folder_id).await?;
    import_cases_into_project(&state, &user, body.project_id, folder_id, cases).await
}


