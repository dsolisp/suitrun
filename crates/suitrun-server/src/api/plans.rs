use super::prelude::*;
use crate::auth::{CasesView, ProjectManage, RequirementsManage, RunsManage};
use chrono::{NaiveDate, Utc};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub(crate) struct CreatePlan {
    name: String,
    #[serde(default)]
    description: String,
    milestone_id: Option<Uuid>,
}

pub(crate) async fn list_plans(
    State(state): State<AppState>,
    _user: CasesView,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    let rows: Vec<(Uuid, String, String, Option<Uuid>, chrono::DateTime<Utc>)> = sqlx::query_as(
        r#"SELECT id, name, description, milestone_id, created_at FROM plans WHERE project_id = $1 ORDER BY created_at DESC"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, name, description, milestone_id, created_at)| {
            json!({ "id": id, "name": name, "description": description, "milestone_id": milestone_id, "created_at": created_at })
        })
        .collect::<Vec<_>>())))
}

pub(crate) async fn create_plan(
    State(state): State<AppState>,
    user: RunsManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreatePlan>,
) -> AppResult<(StatusCode, Json<Value>)> {
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO plans (project_id, milestone_id, name, description, created_by) VALUES ($1,$2,$3,$4,$5) RETURNING id"#,
    )
    .bind(project_id)
    .bind(body.milestone_id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": body.name, "project_id": project_id })),
    ))
}

async fn plan_json(state: &AppState, id: Uuid) -> AppResult<Value> {
    let row: Option<(Uuid, Uuid, String, String, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT id, project_id, name, description, milestone_id FROM plans WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, project_id, name, description, milestone_id)) = row else {
        return Err(AppError::NotFound);
    };
    Ok(
        json!({ "id": id, "project_id": project_id, "name": name, "description": description, "milestone_id": milestone_id }),
    )
}

pub(crate) async fn get_plan(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    Ok(Json(plan_json(&state, id).await?))
}

pub(crate) async fn update_plan(
    State(state): State<AppState>,
    _user: RunsManage,
    Path(id): Path<Uuid>,
    Json(body): Json<CreatePlan>,
) -> AppResult<Json<Value>> {
    let n = sqlx::query(
        r#"UPDATE plans SET name = $2, description = $3, milestone_id = $4 WHERE id = $1"#,
    )
    .bind(id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(body.milestone_id)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(plan_json(&state, id).await?))
}

#[derive(Debug, Deserialize)]
pub(crate) struct NamedBody {
    name: String,
}

pub(crate) async fn list_config_groups(
    State(state): State<AppState>,
    _user: CasesView,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        r#"SELECT id, name FROM configuration_groups WHERE project_id = $1 ORDER BY name"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, name)| json!({ "id": id, "name": name, "project_id": project_id }))
        .collect::<Vec<_>>())))
}

pub(crate) async fn create_config_group(
    State(state): State<AppState>,
    _user: ProjectManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<NamedBody>,
) -> AppResult<(StatusCode, Json<Value>)> {
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO configuration_groups (project_id, name) VALUES ($1, $2) RETURNING id"#,
    )
    .bind(project_id)
    .bind(&body.name)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": body.name })),
    ))
}

pub(crate) async fn list_configurations(
    State(state): State<AppState>,
    _user: CasesView,
    Path(group_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    let rows: Vec<(Uuid, String)> =
        sqlx::query_as(r#"SELECT id, name FROM configurations WHERE group_id = $1 ORDER BY name"#)
            .bind(group_id)
            .fetch_all(&state.db)
            .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, name)| json!({ "id": id, "name": name, "group_id": group_id }))
        .collect::<Vec<_>>())))
}

pub(crate) async fn create_configuration(
    State(state): State<AppState>,
    _user: ProjectManage,
    Path(group_id): Path<Uuid>,
    Json(body): Json<NamedBody>,
) -> AppResult<(StatusCode, Json<Value>)> {
    let id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO configurations (group_id, name) VALUES ($1, $2) RETURNING id"#,
    )
    .bind(group_id)
    .bind(&body.name)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": body.name, "group_id": group_id })),
    ))
}

#[derive(Debug, Deserialize)]
pub(crate) struct CreateMilestone {
    name: String,
    #[serde(default)]
    description: String,
    parent_id: Option<Uuid>,
    start_on: Option<NaiveDate>,
    due_on: Option<NaiveDate>,
}

pub(crate) async fn list_milestones(
    State(state): State<AppState>,
    _user: CasesView,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    let rows: Vec<(
        Uuid,
        String,
        String,
        Option<Uuid>,
        bool,
        Option<NaiveDate>,
        Option<NaiveDate>,
    )> = sqlx::query_as(
        r#"
            SELECT id, name, description, parent_id, is_completed, start_on, due_on
            FROM milestones WHERE project_id = $1 ORDER BY due_on NULLS LAST, name
            "#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(
            |(id, name, description, parent_id, is_completed, start_on, due_on)| {
                json!({
                    "id": id, "name": name, "description": description, "parent_id": parent_id,
                    "is_completed": is_completed, "start_on": start_on, "due_on": due_on
                })
            }
        )
        .collect::<Vec<_>>())))
}

pub(crate) async fn create_milestone(
    State(state): State<AppState>,
    _user: ProjectManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateMilestone>,
) -> AppResult<(StatusCode, Json<Value>)> {
    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO milestones (project_id, parent_id, name, description, start_on, due_on)
        VALUES ($1, $2, $3, $4, $5, $6) RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(body.parent_id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(body.start_on)
    .bind(body.due_on)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "name": body.name, "project_id": project_id })),
    ))
}

async fn milestone_json(state: &AppState, id: Uuid) -> AppResult<Value> {
    let row: Option<(Uuid, Uuid, String, String, bool)> = sqlx::query_as(
        r#"SELECT id, project_id, name, description, is_completed FROM milestones WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, project_id, name, description, is_completed)) = row else {
        return Err(AppError::NotFound);
    };
    Ok(
        json!({ "id": id, "project_id": project_id, "name": name, "description": description, "is_completed": is_completed }),
    )
}

pub(crate) async fn get_milestone(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    Ok(Json(milestone_json(&state, id).await?))
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateMilestone {
    name: Option<String>,
    description: Option<String>,
    is_completed: Option<bool>,
    start_on: Option<NaiveDate>,
    due_on: Option<NaiveDate>,
}

pub(crate) async fn update_milestone(
    State(state): State<AppState>,
    _user: ProjectManage,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateMilestone>,
) -> AppResult<Json<Value>> {
    let n = sqlx::query(
        r#"
        UPDATE milestones SET
          name = COALESCE($2, name),
          description = COALESCE($3, description),
          is_completed = COALESCE($4, is_completed),
          start_on = COALESCE($5, start_on),
          due_on = COALESCE($6, due_on)
        WHERE id = $1
        "#,
    )
    .bind(id)
    .bind(body.name.as_deref())
    .bind(body.description.as_deref())
    .bind(body.is_completed)
    .bind(body.start_on)
    .bind(body.due_on)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(milestone_json(&state, id).await?))
}

#[derive(Debug, Deserialize)]
pub(crate) struct CreateRequirement {
    external_key: String,
    title: String,
    #[serde(default)]
    description: String,
    parent_id: Option<Uuid>,
}

pub(crate) async fn list_requirements(
    State(state): State<AppState>,
    _user: CasesView,
    Path(project_id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    let rows: Vec<(Uuid, String, String, String, Option<Uuid>)> = sqlx::query_as(
        r#"SELECT id, external_key, title, description, parent_id FROM requirements WHERE project_id = $1 ORDER BY external_key"#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, external_key, title, description, parent_id)| {
            json!({ "id": id, "external_key": external_key, "title": title, "description": description, "parent_id": parent_id })
        })
        .collect::<Vec<_>>())))
}

pub(crate) async fn create_requirement(
    State(state): State<AppState>,
    _user: RequirementsManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateRequirement>,
) -> AppResult<(StatusCode, Json<Value>)> {
    let id: Uuid = sqlx::query_scalar(
        r#"
        INSERT INTO requirements (project_id, parent_id, external_key, title, description)
        VALUES ($1, $2, $3, $4, $5) RETURNING id
        "#,
    )
    .bind(project_id)
    .bind(body.parent_id)
    .bind(&body.external_key)
    .bind(&body.title)
    .bind(&body.description)
    .fetch_one(&state.db)
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": id, "external_key": body.external_key, "title": body.title })),
    ))
}

async fn requirement_json(state: &AppState, id: Uuid) -> AppResult<Value> {
    let row: Option<(Uuid, Uuid, String, String, String)> = sqlx::query_as(
        r#"SELECT id, project_id, external_key, title, description FROM requirements WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, project_id, external_key, title, description)) = row else {
        return Err(AppError::NotFound);
    };
    let case_ids: Vec<(Uuid,)> =
        sqlx::query_as("SELECT case_id FROM requirement_cases WHERE requirement_id = $1")
            .bind(id)
            .fetch_all(&state.db)
            .await?;
    Ok(json!({
        "id": id, "project_id": project_id, "external_key": external_key,
        "title": title, "description": description,
        "case_ids": case_ids.into_iter().map(|(c,)| c).collect::<Vec<_>>()
    }))
}

pub(crate) async fn get_requirement(
    State(state): State<AppState>,
    _user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Value>> {
    Ok(Json(requirement_json(&state, id).await?))
}

pub(crate) async fn update_requirement(
    State(state): State<AppState>,
    _user: RequirementsManage,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateRequirement>,
) -> AppResult<Json<Value>> {
    let n = sqlx::query(
        r#"UPDATE requirements SET external_key = $2, title = $3, description = $4, parent_id = $5 WHERE id = $1"#,
    )
    .bind(id)
    .bind(&body.external_key)
    .bind(&body.title)
    .bind(&body.description)
    .bind(body.parent_id)
    .execute(&state.db)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(Json(requirement_json(&state, id).await?))
}

pub(crate) async fn delete_requirement(
    State(state): State<AppState>,
    _user: RequirementsManage,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let n = sqlx::query("DELETE FROM requirements WHERE id = $1")
        .bind(id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub(crate) struct LinkCases {
    case_ids: Vec<Uuid>,
}

pub(crate) async fn link_requirement_cases(
    State(state): State<AppState>,
    _user: RequirementsManage,
    Path(id): Path<Uuid>,
    Json(body): Json<LinkCases>,
) -> AppResult<Json<Value>> {
    for case_id in &body.case_ids {
        sqlx::query(
            r#"INSERT INTO requirement_cases (requirement_id, case_id) VALUES ($1, $2) ON CONFLICT DO NOTHING"#,
        )
        .bind(id)
        .bind(case_id)
        .execute(&state.db)
        .await?;
    }
    Ok(Json(json!({ "linked": body.case_ids.len() })))
}

#[derive(Debug, Deserialize)]
pub(crate) struct UnlinkCaseQuery {
    case_id: Uuid,
}

pub(crate) async fn unlink_requirement_case(
    State(state): State<AppState>,
    _user: RequirementsManage,
    Path(id): Path<Uuid>,
    Query(q): Query<UnlinkCaseQuery>,
) -> AppResult<StatusCode> {
    sqlx::query("DELETE FROM requirement_cases WHERE requirement_id = $1 AND case_id = $2")
        .bind(id)
        .bind(q.case_id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
