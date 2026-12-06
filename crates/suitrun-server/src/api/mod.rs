use axum::{
    routing::{get, post},
    Router,
};

use crate::{
    auth::{create_api_token, list_api_tokens, revoke_api_token},
    state::AppState,
};

mod admin;
mod artifacts;
mod attachments;
mod cases;
mod clusters;
mod common;
mod configurations;
mod folders;
mod imports;
mod milestones;
mod plans;
mod projects;
mod reports;
mod requirements;
mod results;
mod runs;
mod search;
mod shared_steps;
mod system;
mod webhooks;

pub use cases::CaseStepInput;
pub use clusters::{ClusterDetail, ClusterMemberRecord, ClusterRecord};
pub use results::{
    BulkResultItem, BulkResults, CreateResult, RawFailure, ResultArtifactRecord, ResultRecord,
};

/// HTTP API used by tests (login is not rate-limited).
pub fn router() -> Router<AppState> {
    routes().route("/auth/login", post(system::auth_login))
}

/// Production API: login is rate-limited per client IP (`tower_governor`).
pub fn serve_router() -> Router<AppState> {
    use std::sync::Arc;
    use tower_governor::{
        governor::GovernorConfigBuilder, key_extractor::SmartIpKeyExtractor, GovernorLayer,
    };

    let limiter = Arc::new(
        GovernorConfigBuilder::default()
            .key_extractor(SmartIpKeyExtractor)
            .per_second(1)
            .burst_size(5)
            .finish()
            .expect("login rate limit"),
    );
    routes().route(
        "/auth/login",
        post(system::auth_login).layer(GovernorLayer::new(limiter)),
    )
}

fn routes() -> Router<AppState> {
    Router::new()
        .route("/health", get(system::health))
        .route("/auth/me", get(system::auth_me))
        .route("/auth/tokens", get(list_api_tokens).post(create_api_token))
        .route(
            "/auth/tokens/{id}",
            axum::routing::delete(revoke_api_token),
        )
        .merge(projects::router())
        .merge(folders::router())
        .merge(cases::router())
        .merge(shared_steps::router())
        .merge(runs::router())
        .merge(clusters::router())
        .merge(results::router())
        .merge(artifacts::router())
        .merge(plans::router())
        .merge(configurations::router())
        .merge(milestones::router())
        .merge(requirements::router())
        .merge(attachments::router())
        .merge(reports::router())
        .merge(search::router())
        .merge(webhooks::router())
        .merge(admin::router())
        .merge(imports::router())
}
