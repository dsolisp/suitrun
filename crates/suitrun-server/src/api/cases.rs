use super::prelude::*;
use crate::auth::{CasesEdit, CasesView};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use super::clamp_limit;

#[derive(Debug, Deserialize)]
pub(crate) struct CreateCase {
    pub folder_id: Uuid,
    pub title: String,
    #[serde(default = "default_priority")]
    pub priority: String,
    #[serde(default = "default_case_type")]
    pub case_type: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub preconditions: String,
    #[serde(default)]
    pub steps: Vec<CaseStepInput>,
}

fn default_priority() -> String {
    "medium".into()
}
fn default_case_type() -> String {
    "functional".into()
}

#[derive(Debug, Deserialize, Serialize, Clone, utoipa::ToSchema)]
pub struct CaseStepInput {
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub expected: String,
    pub shared_step_id: Option<Uuid>,
}

pub(crate) async fn cases_list(
    state: &AppState,
    project_id: Uuid,
    q: ListCasesQuery,
) -> AppResult<Value> {
    let limit = clamp_limit(q.limit.unwrap_or(50));
    let offset = q.offset.unwrap_or(0).max(0);
    let rows: Vec<(
        Uuid,
        Uuid,
        String,
        String,
        String,
        String,
        i32,
        chrono::DateTime<Utc>,
    )> = if let Some(folder_id) = q.folder_id {
        sqlx::query_as(
                r#"
                SELECT id, folder_id, external_key, title, priority, case_type, current_version, updated_at
                FROM cases WHERE project_id = $1 AND folder_id = $2
                ORDER BY external_key
                LIMIT $3 OFFSET $4
                "#,
            )
            .bind(project_id)
            .bind(folder_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(&state.db)
            .await?
    } else {
        sqlx::query_as(
                r#"
                SELECT id, folder_id, external_key, title, priority, case_type, current_version, updated_at
                FROM cases WHERE project_id = $1
                ORDER BY external_key
                LIMIT $2 OFFSET $3
                "#,
            )
            .bind(project_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(&state.db)
            .await?
    };

    let total: i64 = if let Some(folder_id) = q.folder_id {
        sqlx::query_scalar("SELECT count(*) FROM cases WHERE project_id = $1 AND folder_id = $2")
            .bind(project_id)
            .bind(folder_id)
            .fetch_one(&state.db)
            .await?
    } else {
        sqlx::query_scalar("SELECT count(*) FROM cases WHERE project_id = $1")
            .bind(project_id)
            .fetch_one(&state.db)
            .await?
    };

    let items: Vec<Value> = rows
        .into_iter()
        .map(|(id, folder_id, external_key, title, priority, case_type, current_version, updated_at)| {
            json!({
                "id": id, "folder_id": folder_id, "external_key": external_key, "title": title,
                "priority": priority, "case_type": case_type, "current_version": current_version,
                "updated_at": updated_at, "project_id": project_id
            })
        })
        .collect();

    Ok(json!({
        "items": items,
        "total": total,
        "limit": limit,
        "offset": offset
    }))
}

pub(crate) async fn list_cases(
    State(state): State<AppState>,
    _user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListCasesQuery>,
) -> AppResult<Json<Value>> {
    Ok(Json(cases_list(&state, project_id, q).await?))
}

#[derive(Debug, Deserialize)]
pub(crate) struct ListCasesQuery {
    pub folder_id: Option<Uuid>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub(crate) async fn insert_case(
    state: &AppState,
    user_id: Uuid,
    project_id: Uuid,
    body: &CreateCase,
) -> AppResult<Value> {
    let mut tx = state.db.begin().await?;

    let counter: i64 = sqlx::query_scalar(
        r#"UPDATE projects SET case_counter = case_counter + 1, updated_at = now() WHERE id = $1 RETURNING case_counter"#,
    )
    .bind(project_id)
    .fetch_one(&mut *tx)
    .await?;

    let project_key: String = sqlx::query_scalar("SELECT key FROM projects WHERE id = $1")
        .bind(project_id)
        .fetch_one(&mut *tx)
        .await?;
    let external_key = format!("{project_key}-{counter}");

    let case_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO cases (project_id, folder_id, external_key, title, priority, case_type, tags, created_by)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(body.folder_id)
    .bind(&external_key)
    .bind(&body.title)
    .bind(&body.priority)
    .bind(&body.case_type)
    .bind(&body.tags)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;

    let version_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO case_versions (case_id, version, summary, preconditions, created_by)
        VALUES ($1, 1, $2, $3, $4)
        RETURNING id
        "#,
    )
    .bind(case_id)
    .bind(&body.summary)
    .bind(&body.preconditions)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;

    for (i, step) in body.steps.iter().enumerate() {
        sqlx::query(
            r#"
            INSERT INTO case_steps (case_version_id, position, action, expected, shared_step_id)
            VALUES ($1, $2, $3, $4, $5)
            "#,
        )
        .bind(version_id)
        .bind(i as i32)
        .bind(&step.action)
        .bind(&step.expected)
        .bind(step.shared_step_id)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;

    Ok(json!({
        "id": case_id,
        "external_key": external_key,
        "title": body.title,
        "project_id": project_id,
        "current_version": 1
    }))
}

pub(crate) async fn create_case(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateCase>,
) -> AppResult<(StatusCode, Json<Value>)> {
    Ok((StatusCode::CREATED, Json(insert_case(&state, user.id, project_id, &body).await?)))
}

async fn case_json(state: &AppState, id: Uuid) -> AppResult<Value> {
    let row: Option<(Uuid, Uuid, Uuid, String, String, String, String, Vec<String>, i32)> =
        sqlx::query_as(
            r#"
            SELECT id, project_id, folder_id, external_key, title, priority, case_type, tags, current_version
            FROM cases WHERE id = $1
            "#,
        )
        .bind(id)
        .fetch_optional(&state.db)
        .await?;
    let Some((
        id,
        project_id,
        folder_id,
        external_key,
        title,
        priority,
        case_type,
        tags,
        current_version,
    )) = row
    else {
        return Err(AppError::NotFound);
    };

    let version: Option<(Uuid, String, String)> = sqlx::query_as(
        r#"SELECT id, summary, preconditions FROM case_versions WHERE case_id = $1 AND version = $2"#,
    )
    .bind(id)
    .bind(current_version)
    .fetch_optional(&state.db)
    .await?;

    let mut steps = Vec::new();
    if let Some((version_id, _, _)) = &version {
        let step_rows: Vec<(i32, String, String, Option<Uuid>)> = sqlx::query_as(
            r#"SELECT position, action, expected, shared_step_id FROM case_steps WHERE case_version_id = $1 ORDER BY position"#,
        )
        .bind(version_id)
        .fetch_all(&state.db)
        .await?;
        steps = step_rows
            .into_iter()
            .map(|(position, action, expected, shared_step_id)| {
                json!({ "position": position, "action": action, "expected": expected, "shared_step_id": shared_step_id })
            })
            .collect();
    }

    let (summary, preconditions) = version.map(|(_, s, p)| (s, p)).unwrap_or_default();

    Ok(json!({
        "id": id,
        "project_id": project_id,
        "folder_id": folder_id,
        "external_key": external_key,
        "title": title,
        "priority": priority,
        "case_type": case_type,
        "tags": tags,
        "current_version": current_version,
        "summary": summary,
        "preconditions": preconditions,
        "steps": steps
    }))
}

pub(crate) async fn get_case(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    Ok(Json(case_json(&state, id).await?))
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateCase {
    title: Option<String>,
    folder_id: Option<Uuid>,
    priority: Option<String>,
    case_type: Option<String>,
    tags: Option<Vec<String>>,
}

pub(crate) async fn update_case(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateCase>,
) -> AppResult<Json<Value>> {
    let n = sqlx::query(
        r#"
        UPDATE cases SET
          title = COALESCE($2, title),
          folder_id = COALESCE($3, folder_id),
          priority = COALESCE($4, priority),
          case_type = COALESCE($5, case_type),
          tags = COALESCE($6, tags),
          updated_at = now()
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(body.title.as_deref())
    .bind(body.folder_id)
    .bind(body.priority.as_deref())
    .bind(body.case_type.as_deref())
    .bind(body.tags.as_ref())
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(case_json(&state, id).await?))
}

pub(crate) async fn delete_case(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let n = sqlx::query("DELETE FROM cases WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn list_case_versions(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    let rows: Vec<(Uuid, i32, String, String, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, version, summary, preconditions, created_at FROM case_versions WHERE case_id = $1 ORDER BY version DESC"#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(vid, version, summary, preconditions, created_at)| {
            json!({ "id": vid, "version": version, "summary": summary, "preconditions": preconditions, "created_at": created_at })
        })
        .collect::<Vec<_>>())))
}

#[derive(Debug, Deserialize)]
pub(crate) struct CreateCaseVersion {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    preconditions: String,
    #[serde(default)]
    steps: Vec<CaseStepInput>,
}

async fn insert_case_version(
    state: &AppState,
    user_id: Uuid,
    id: Uuid,
    body: CreateCaseVersion,
) -> AppResult<Value> {
    let mut tx = state.db.begin().await?;
    let next: i32 = sqlx::query_scalar(
        r#"UPDATE cases SET current_version = current_version + 1, updated_at = now() WHERE id = $1 RETURNING current_version"#,
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| match e {
        sqlx::Error::RowNotFound => AppError::NotFound,
        other => AppError::from(other),
    })?;

    let version_id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO case_versions (case_id, version, summary, preconditions, created_by)
        VALUES ($1, $2, $3, $4, $5) RETURNING id
        "#,
    )
    .bind(id)
    .bind(next)
    .bind(&body.summary)
    .bind(&body.preconditions)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;

    for (i, step) in body.steps.iter().enumerate() {
        sqlx::query(
            r#"INSERT INTO case_steps (case_version_id, position, action, expected, shared_step_id) VALUES ($1,$2,$3,$4,$5)"#,
        )
        .bind(version_id)
        .bind(i as i32)
        .bind(&step.action)
        .bind(&step.expected)
        .bind(step.shared_step_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(json!({ "id": version_id, "version": next, "case_id": id }))
}

pub(crate) async fn create_case_version(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateCaseVersion>,
) -> AppResult<(StatusCode, Json<Value>)> {
    Ok((StatusCode::CREATED, Json(insert_case_version(&state, user.id, id, body).await?)))
}

pub(crate) async fn list_case_steps(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    let version_id: Option<Uuid> = sqlx::query_scalar(
        r#"
        SELECT cv.id FROM case_versions cv
        JOIN cases c ON c.id = cv.case_id AND c.current_version = cv.version
        WHERE c.id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some(version_id) = version_id else {
        return Err(AppError::NotFound);
    };
    let rows: Vec<(Uuid, i32, String, String, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT id, position, action, expected, shared_step_id FROM case_steps WHERE case_version_id = $1 ORDER BY position"#,
    )
    .bind(version_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(sid, position, action, expected, shared_step_id)| {
            json!({ "id": sid, "position": position, "action": action, "expected": expected, "shared_step_id": shared_step_id })
        })
        .collect::<Vec<_>>())))
}

pub(crate) async fn replace_case_steps(
    State(state): State<AppState>,
    user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<Vec<CaseStepInput>>,
) -> AppResult<Json<Value>> {
    Ok(Json(insert_case_version(
        &state,
        user.id,
        id,
        CreateCaseVersion {
            summary: String::new(),
            preconditions: String::new(),
            steps: body,
        },
    )
    .await?))
}

#[derive(Debug, Deserialize)]
pub(crate) struct CreateSharedStep {
    name: String,
    #[serde(default)]
    content: Value,
}

pub(crate) async fn list_shared_steps(
    State(state): State<AppState>,
    _user: CasesView,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    let rows: Vec<(Uuid, String, Value, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, name, content, updated_at FROM shared_steps WHERE project_id = $1 ORDER BY name"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, name, content, updated_at)| {
            json!({ "id": id, "name": name, "content": content, "updated_at": updated_at, "project_id": project_id })
        })
        .collect::<Vec<_>>())))
}

pub(crate) async fn create_shared_step(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateSharedStep>,
) -> AppResult<(StatusCode, Json<Value>)> {
    let content = if body.content.is_null() {
        json!([])
    } else {
        body.content
    };
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO shared_steps (project_id, name, content) VALUES ($1, $2, $3) RETURNING id"#,
    )
    .bind(project_id)
    .bind(&body.name)
    .bind(&content)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": body.name, "project_id": project_id })),
    ))
}

async fn shared_step_json(state: &AppState, id: Uuid) -> AppResult<Value> {
    let row: Option<(Uuid, Uuid, String, Value)> =
        sqlx::query_as(r#"SELECT id, project_id, name, content FROM shared_steps WHERE id = $1"#)
            .bind(id)
            .fetch_optional(&state.db)
            .await?;
    let Some((id, project_id, name, content)) = row else {
        return Err(AppError::NotFound);
    };
    Ok(
        json!({ "id": id, "project_id": project_id, "name": name, "content": content }),
    )
}

pub(crate) async fn get_shared_step(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    Ok(Json(shared_step_json(&state, id).await?))
}

pub(crate) async fn update_shared_step(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateSharedStep>,
) -> AppResult<Json<Value>> {
    let n = sqlx::query(
        r#"UPDATE shared_steps SET name = $2, content = $3, updated_at = now() WHERE id = $1"#,
    )
    .bind(id)
    .bind(&body.name)
    .bind(&body.content)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(shared_step_json(&state, id).await?))
}

pub(crate) async fn delete_shared_step(
    State(state): State<AppState>,
    _user: CasesEdit,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let n = sqlx::query("DELETE FROM shared_steps WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}
