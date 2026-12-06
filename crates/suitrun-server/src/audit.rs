//! Shared `audit_events` insert used by triage and labeling.

use serde_json::Value;
use uuid::Uuid;

pub async fn insert_event<'c, E>(
    executor: E,
    actor_id: Option<Uuid>,
    action: &str,
    entity_type: &str,
    entity_id: Uuid,
    project_id: Option<Uuid>,
    after: Value,
) -> Result<(), sqlx::Error>
where
    E: sqlx::Executor<'c, Database = sqlx::Postgres>,
{
    sqlx::query(
        r#"
        INSERT INTO audit_events (actor_id, action, entity_type, entity_id, project_id, after)
        VALUES ($1, $2, $3, $4, $5, $6)
        "#,
    )
    .bind(actor_id)
    .bind(action)
    .bind(entity_type)
    .bind(entity_id)
    .bind(project_id)
    .bind(after)
    .execute(executor)
    .await?;
    Ok(())
}
