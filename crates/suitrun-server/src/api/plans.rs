use super::prelude::*;
use crate::auth::{CasesView, ProjectManage, RequirementsManage, RunsManage};
use chrono::{DateTime, NaiveDate, Utc};

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreatePlan {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub milestone_id: Option<Uuid>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Plan {
    pub id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid>,
    pub name: String,
    pub description: String,
    pub milestone_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct PlanCreated {
    pub id: Uuid,
    pub name: String,
    pub project_id: Uuid,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ConfigGroup {
    pub id: Uuid,
    pub name: String,
    pub project_id: Uuid,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ConfigGroupCreated {
    pub id: Uuid,
    pub name: String,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Configuration {
    pub id: Uuid,
    pub name: String,
    pub group_id: Uuid,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct ConfigurationCreated {
    pub id: Uuid,
    pub name: String,
    pub group_id: Uuid,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Milestone {
    pub id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid>,
    pub name: String,
    pub description: String,
    pub is_completed: bool,
    pub parent_id: Option<Uuid>,
    pub start_on: Option<NaiveDate>,
    pub due_on: Option<NaiveDate>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct MilestoneCreated {
    pub id: Uuid,
    pub name: String,
    pub project_id: Uuid,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct Requirement {
    pub id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid>,
    pub external_key: String,
    pub title: String,
    pub description: String,
    pub parent_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub case_ids: Option<Vec<Uuid>>,
}

#[derive(Debug, Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub struct RequirementCreated {
    pub id: Uuid,
    pub external_key: String,
    pub title: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct LinkedCount {
    pub linked: usize,
}

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/plans", tag = "plans", security(("bearer" = [])), params(("project_id" = Uuid, Path), ListQuery),
    responses((status = 200, description = "Plans", body = Page<Plan>)))]
pub(crate) async fn list_plans(
    State(state): State<AppState>,
    user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<Plan>>> {
    user.require_project(project_id)?;
    Ok(Json(
        list_scoped_page(
            &state.db,
            r#"SELECT id, NULL::uuid AS project_id, name, description, milestone_id, created_at FROM plans WHERE project_id = $1 ORDER BY created_at DESC LIMIT $2 OFFSET $3"#,
            "SELECT count(*) FROM plans WHERE project_id = $1",
            project_id,
            q,
        )
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/projects/{project_id}/plans", tag = "plans", security(("bearer" = [])), params(("project_id" = Uuid, Path)), request_body = CreatePlan,
    responses((status = 201, description = "Created", body = PlanCreated)))]
pub(crate) async fn create_plan(
    State(state): State<AppState>,
    user: RunsManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreatePlan>,
) -> AppResult<(StatusCode, Json<PlanCreated>)> {
    user.require_project(project_id)?;
    if let Some(mid) = body.milestone_id {
        ensure_in_project(&state.db, Owned::Milestone, mid, project_id).await?;
    }
    let row = sqlx::query_as(
        r#"INSERT INTO plans (project_id, milestone_id, name, description, created_by) VALUES ($1,$2,$3,$4,$5) RETURNING id, name, project_id"#,
    )
    .bind(project_id)
    .bind(body.milestone_id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(user.id)
    .fetch_one(&state.db)
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

async fn load_plan(state: &AppState, id: Uuid) -> AppResult<Plan> {
    fetch_one(
        &state.db,
        r#"SELECT id, project_id, name, description, milestone_id, NULL::timestamptz AS created_at FROM plans WHERE id = $1"#,
        id,
    )
    .await
}

#[utoipa::path(get, path = "/api/v1/plans/{id}", tag = "plans", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Plan", body = Plan)))]
pub(crate) async fn get_plan(
    State(state): State<AppState>,
    user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Plan>> {
    user.require_owned(&state.db, Owned::Plan, id).await?;
    Ok(Json(load_plan(&state, id).await?))
}

#[utoipa::path(put, path = "/api/v1/plans/{id}", tag = "plans", security(("bearer" = [])), params(("id" = Uuid, Path)), request_body = CreatePlan,
    responses((status = 200, description = "Updated", body = Plan)))]
pub(crate) async fn update_plan(
    State(state): State<AppState>,
    user: RunsManage,
    Path(id): Path<Uuid>,
    Json(body): Json<CreatePlan>,
) -> AppResult<Json<Plan>> {
    let project_id = user.require_owned(&state.db, Owned::Plan, id).await?;
    if let Some(mid) = body.milestone_id {
        ensure_in_project(&state.db, Owned::Milestone, mid, project_id).await?;
    }
    ensure_affected(
        sqlx::query(
            r#"UPDATE plans SET name = $2, description = $3, milestone_id = $4 WHERE id = $1"#,
        )
        .bind(id)
        .bind(&body.name)
        .bind(&body.description)
        .bind(body.milestone_id)
        .execute(&state.db)
        .await?
        .rows_affected(),
    )?;
    Ok(Json(load_plan(&state, id).await?))
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct NamedBody {
    pub name: String,
}

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/configuration-groups", tag = "configurations", security(("bearer" = [])), params(("project_id" = Uuid, Path), ListQuery),
    responses((status = 200, description = "Groups", body = Page<ConfigGroup>)))]
pub(crate) async fn list_config_groups(
    State(state): State<AppState>,
    user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<ConfigGroup>>> {
    user.require_project(project_id)?;
    Ok(Json(
        list_scoped_page(
            &state.db,
            r#"SELECT id, name, project_id FROM configuration_groups WHERE project_id = $1 ORDER BY name LIMIT $2 OFFSET $3"#,
            "SELECT count(*) FROM configuration_groups WHERE project_id = $1",
            project_id,
            q,
        )
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/projects/{project_id}/configuration-groups", tag = "configurations", security(("bearer" = [])), params(("project_id" = Uuid, Path)), request_body = NamedBody,
    responses((status = 201, description = "Created", body = ConfigGroupCreated)))]
pub(crate) async fn create_config_group(
    State(state): State<AppState>,
    user: ProjectManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<NamedBody>,
) -> AppResult<(StatusCode, Json<ConfigGroupCreated>)> {
    user.require_project(project_id)?;
    let row = sqlx::query_as(
        r#"INSERT INTO configuration_groups (project_id, name) VALUES ($1, $2) RETURNING id, name"#,
    )
    .bind(project_id)
    .bind(&body.name)
    .fetch_one(&state.db)
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

#[utoipa::path(get, path = "/api/v1/configuration-groups/{group_id}/configurations", tag = "configurations", security(("bearer" = [])), params(("group_id" = Uuid, Path), ListQuery),
    responses((status = 200, description = "Configurations", body = Page<Configuration>)))]
pub(crate) async fn list_configurations(
    State(state): State<AppState>,
    user: CasesView,
    Path(group_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<Configuration>>> {
    user.require_owned(&state.db, Owned::ConfigGroup, group_id)
        .await?;
    Ok(Json(
        list_scoped_page(
            &state.db,
            r#"SELECT id, name, group_id FROM configurations WHERE group_id = $1 ORDER BY name LIMIT $2 OFFSET $3"#,
            "SELECT count(*) FROM configurations WHERE group_id = $1",
            group_id,
            q,
        )
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/configuration-groups/{group_id}/configurations", tag = "configurations", security(("bearer" = [])), params(("group_id" = Uuid, Path)), request_body = NamedBody,
    responses((status = 201, description = "Created", body = ConfigurationCreated)))]
pub(crate) async fn create_configuration(
    State(state): State<AppState>,
    user: ProjectManage,
    Path(group_id): Path<Uuid>,
    Json(body): Json<NamedBody>,
) -> AppResult<(StatusCode, Json<ConfigurationCreated>)> {
    user.require_owned(&state.db, Owned::ConfigGroup, group_id)
        .await?;
    let row = sqlx::query_as(
        r#"INSERT INTO configurations (group_id, name) VALUES ($1, $2) RETURNING id, name, group_id"#,
    )
    .bind(group_id)
    .bind(&body.name)
    .fetch_one(&state.db)
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreateMilestone {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub parent_id: Option<Uuid>,
    pub start_on: Option<NaiveDate>,
    pub due_on: Option<NaiveDate>,
}

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/milestones", tag = "milestones", security(("bearer" = [])), params(("project_id" = Uuid, Path), ListQuery),
    responses((status = 200, description = "Milestones", body = Page<Milestone>)))]
pub(crate) async fn list_milestones(
    State(state): State<AppState>,
    user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<Milestone>>> {
    user.require_project(project_id)?;
    Ok(Json(
        list_scoped_page(
            &state.db,
            r#"SELECT id, NULL::uuid AS project_id, name, description, is_completed, parent_id, start_on, due_on FROM milestones WHERE project_id = $1 ORDER BY due_on NULLS LAST, name LIMIT $2 OFFSET $3"#,
            "SELECT count(*) FROM milestones WHERE project_id = $1",
            project_id,
            q,
        )
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/projects/{project_id}/milestones", tag = "milestones", security(("bearer" = [])), params(("project_id" = Uuid, Path)), request_body = CreateMilestone,
    responses((status = 201, description = "Created", body = MilestoneCreated)))]
pub(crate) async fn create_milestone(
    State(state): State<AppState>,
    user: ProjectManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateMilestone>,
) -> AppResult<(StatusCode, Json<MilestoneCreated>)> {
    user.require_project(project_id)?;
    if let Some(parent_id) = body.parent_id {
        ensure_in_project(&state.db, Owned::Milestone, parent_id, project_id).await?;
    }
    let row = sqlx::query_as(
        r#"INSERT INTO milestones (project_id, parent_id, name, description, start_on, due_on) VALUES ($1, $2, $3, $4, $5, $6) RETURNING id, name, project_id"#,
    )
    .bind(project_id)
    .bind(body.parent_id)
    .bind(&body.name)
    .bind(&body.description)
    .bind(body.start_on)
    .bind(body.due_on)
    .fetch_one(&state.db)
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

async fn load_milestone(state: &AppState, id: Uuid) -> AppResult<Milestone> {
    fetch_one(
        &state.db,
        r#"SELECT id, project_id, name, description, is_completed, parent_id, start_on, due_on FROM milestones WHERE id = $1"#,
        id,
    )
    .await
}

#[utoipa::path(get, path = "/api/v1/milestones/{id}", tag = "milestones", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Milestone", body = Milestone)))]
pub(crate) async fn get_milestone(
    State(state): State<AppState>,
    user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Milestone>> {
    user.require_owned(&state.db, Owned::Milestone, id).await?;
    Ok(Json(load_milestone(&state, id).await?))
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct UpdateMilestone {
    pub name: Option<String>,
    pub description: Option<String>,
    pub is_completed: Option<bool>,
    pub start_on: Option<NaiveDate>,
    pub due_on: Option<NaiveDate>,
}

#[utoipa::path(put, path = "/api/v1/milestones/{id}", tag = "milestones", security(("bearer" = [])), params(("id" = Uuid, Path)), request_body = UpdateMilestone,
    responses((status = 200, description = "Updated", body = Milestone)))]
pub(crate) async fn update_milestone(
    State(state): State<AppState>,
    user: ProjectManage,
    Path(id): Path<Uuid>,
    Json(body): Json<UpdateMilestone>,
) -> AppResult<Json<Milestone>> {
    user.require_owned(&state.db, Owned::Milestone, id).await?;
    ensure_affected(
        sqlx::query(r#"UPDATE milestones SET name = COALESCE($2, name), description = COALESCE($3, description), is_completed = COALESCE($4, is_completed), start_on = COALESCE($5, start_on), due_on = COALESCE($6, due_on) WHERE id = $1"#)
            .bind(id)
            .bind(body.name.as_deref())
            .bind(body.description.as_deref())
            .bind(body.is_completed)
            .bind(body.start_on)
            .bind(body.due_on)
            .execute(&state.db)
            .await?
            .rows_affected(),
    )?;
    Ok(Json(load_milestone(&state, id).await?))
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct CreateRequirement {
    pub external_key: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub parent_id: Option<Uuid>,
}

#[utoipa::path(get, path = "/api/v1/projects/{project_id}/requirements", tag = "requirements", security(("bearer" = [])), params(("project_id" = Uuid, Path), ListQuery),
    responses((status = 200, description = "Requirements", body = Page<Requirement>)))]
pub(crate) async fn list_requirements(
    State(state): State<AppState>,
    user: CasesView,
    Path(project_id): Path<Uuid>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Page<Requirement>>> {
    user.require_project(project_id)?;
    Ok(Json(
        list_scoped_page(
            &state.db,
            r#"SELECT id, NULL::uuid AS project_id, external_key, title, description, parent_id, NULL::uuid[] AS case_ids FROM requirements WHERE project_id = $1 ORDER BY external_key LIMIT $2 OFFSET $3"#,
            "SELECT count(*) FROM requirements WHERE project_id = $1",
            project_id,
            q,
        )
        .await?,
    ))
}

#[utoipa::path(post, path = "/api/v1/projects/{project_id}/requirements", tag = "requirements", security(("bearer" = [])), params(("project_id" = Uuid, Path)), request_body = CreateRequirement,
    responses((status = 201, description = "Created", body = RequirementCreated)))]
pub(crate) async fn create_requirement(
    State(state): State<AppState>,
    user: RequirementsManage,
    Path(project_id): Path<Uuid>,
    Json(body): Json<CreateRequirement>,
) -> AppResult<(StatusCode, Json<RequirementCreated>)> {
    user.require_project(project_id)?;
    if let Some(parent_id) = body.parent_id {
        ensure_in_project(&state.db, Owned::Requirement, parent_id, project_id).await?;
    }
    let row = sqlx::query_as(
        r#"INSERT INTO requirements (project_id, parent_id, external_key, title, description) VALUES ($1, $2, $3, $4, $5) RETURNING id, external_key, title"#,
    )
    .bind(project_id)
    .bind(body.parent_id)
    .bind(&body.external_key)
    .bind(&body.title)
    .bind(&body.description)
    .fetch_one(&state.db)
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

pub(crate) async fn load_requirement(state: &AppState, id: Uuid) -> AppResult<Requirement> {
    fetch_one(
        &state.db,
        r#"SELECT r.id, r.project_id, r.external_key, r.title, r.description, r.parent_id, COALESCE((SELECT array_agg(case_id) FROM requirement_cases WHERE requirement_id = r.id), ARRAY[]::uuid[]) AS case_ids FROM requirements r WHERE r.id = $1"#,
        id,
    )
    .await
}

#[utoipa::path(get, path = "/api/v1/requirements/{id}", tag = "requirements", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, description = "Requirement", body = Requirement)))]
pub(crate) async fn get_requirement(
    State(state): State<AppState>,
    user: CasesView,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Requirement>> {
    user.require_owned(&state.db, Owned::Requirement, id)
        .await?;
    Ok(Json(load_requirement(&state, id).await?))
}

#[utoipa::path(put, path = "/api/v1/requirements/{id}", tag = "requirements", security(("bearer" = [])), params(("id" = Uuid, Path)), request_body = CreateRequirement,
    responses((status = 200, description = "Updated", body = Requirement)))]
pub(crate) async fn update_requirement(
    State(state): State<AppState>,
    user: RequirementsManage,
    Path(id): Path<Uuid>,
    Json(body): Json<CreateRequirement>,
) -> AppResult<Json<Requirement>> {
    let project_id = user
        .require_owned(&state.db, Owned::Requirement, id)
        .await?;
    if let Some(parent_id) = body.parent_id {
        ensure_in_project(&state.db, Owned::Requirement, parent_id, project_id).await?;
    }
    ensure_affected(
        sqlx::query(r#"UPDATE requirements SET external_key = $2, title = $3, description = $4, parent_id = $5 WHERE id = $1"#)
            .bind(id)
            .bind(&body.external_key)
            .bind(&body.title)
            .bind(&body.description)
            .bind(body.parent_id)
            .execute(&state.db)
            .await?
            .rows_affected(),
    )?;
    Ok(Json(load_requirement(&state, id).await?))
}

#[utoipa::path(delete, path = "/api/v1/requirements/{id}", tag = "requirements", security(("bearer" = [])), params(("id" = Uuid, Path)),
    responses((status = 204, description = "Deleted")))]
pub(crate) async fn delete_requirement(
    State(state): State<AppState>,
    user: RequirementsManage,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    user.require_owned(&state.db, Owned::Requirement, id)
        .await?;
    delete_id(&state.db, "DELETE FROM requirements WHERE id = $1", id).await
}

#[derive(Debug, Deserialize, Serialize, utoipa::ToSchema)]
pub struct LinkCases {
    pub case_ids: Vec<Uuid>,
}

#[utoipa::path(post, path = "/api/v1/requirements/{id}/cases", tag = "requirements", security(("bearer" = [])), params(("id" = Uuid, Path)), request_body = LinkCases,
    responses((status = 200, description = "Linked", body = LinkedCount)))]
pub(crate) async fn link_requirement_cases(
    State(state): State<AppState>,
    user: RequirementsManage,
    Path(id): Path<Uuid>,
    Json(body): Json<LinkCases>,
) -> AppResult<Json<LinkedCount>> {
    let project_id = user
        .require_owned(&state.db, Owned::Requirement, id)
        .await?;
    let mut tx = state.db.begin().await?;
    let matched: i64 = if body.case_ids.is_empty() {
        0
    } else {
        sqlx::query_scalar("SELECT COUNT(*) FROM cases WHERE id = ANY($1) AND project_id = $2")
            .bind(&body.case_ids)
            .bind(project_id)
            .fetch_one(&mut *tx)
            .await?
    };
    if matched as usize != body.case_ids.len() {
        return Err(AppError::BadRequest("Case not found in project".into()));
    }
    if !body.case_ids.is_empty() {
        sqlx::query(
            r#"
            INSERT INTO requirement_cases (requirement_id, case_id)
            SELECT $1, c.id
            FROM cases c
            WHERE c.id = ANY($2) AND c.project_id = $3
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(id)
        .bind(&body.case_ids)
        .bind(project_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Json(LinkedCount {
        linked: body.case_ids.len(),
    }))
}

#[derive(Debug, Deserialize)]
pub(crate) struct UnlinkCaseQuery {
    case_id: Uuid,
}

#[utoipa::path(delete, path = "/api/v1/requirements/{id}/cases", tag = "requirements", security(("bearer" = [])), params( ("id" = Uuid, Path), ("case_id" = Uuid, Query, description = "Case to unlink") ),
    responses((status = 204, description = "Unlinked")))]
pub(crate) async fn unlink_requirement_case(
    State(state): State<AppState>,
    user: RequirementsManage,
    Path(id): Path<Uuid>,
    Query(q): Query<UnlinkCaseQuery>,
) -> AppResult<StatusCode> {
    user.require_owned(&state.db, Owned::Requirement, id)
        .await?;
    sqlx::query("DELETE FROM requirement_cases WHERE requirement_id = $1 AND case_id = $2")
        .bind(id)
        .bind(q.case_id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct RequirementCoverageRow {
    pub id: Uuid,
    pub external_key: String,
    pub title: String,
    pub linked_cases: i64,
}

/// Linked-case counts per requirement (cheap via `requirement_cases`).
pub(crate) async fn requirement_coverage(
    state: &AppState,
    project_id: Uuid,
) -> AppResult<Vec<RequirementCoverageRow>> {
    Ok(sqlx::query_as(
        r#"
        SELECT r.id, r.external_key, r.title,
               COUNT(rc.case_id)::bigint AS linked_cases
        FROM requirements r
        LEFT JOIN requirement_cases rc ON rc.requirement_id = r.id
        WHERE r.project_id = $1
        GROUP BY r.id
        ORDER BY r.external_key
        "#,
    )
    .bind(project_id)
    .fetch_all(&state.db)
    .await?)
}
