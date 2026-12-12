#[cfg(test)]
#[macro_use]
mod test_db;
#[cfg(test)]
mod test_support;

pub mod api;
pub mod audit;
pub mod auth;
pub mod config;
pub mod embeddings;
pub mod error;
pub mod github;
pub mod gold;
pub mod imports;
pub mod jobs;
pub mod labeling;
pub mod mcp;
pub mod oidc;
pub mod openapi;
pub mod purge;
pub mod quarantine;
pub mod recommend;
pub mod scopes;
pub mod state;
pub mod text;
pub mod tls;
pub mod triage;
pub mod visual;
pub mod webhooks;

#[cfg(test)]
mod visual_tests;

#[cfg(test)]
mod draft_tests;
#[cfg(test)]
mod embeddings_tests;
#[cfg(test)]
mod eval;
#[cfg(test)]
mod evidence_tests;
#[cfg(test)]
mod github_webhook_tests;
#[cfg(test)]
mod gold_export_tests;
#[cfg(test)]
mod labeling_tests;
#[cfg(test)]
mod mcp_tests;
#[cfg(test)]
mod perf_ingest_purge_tests;
#[cfg(test)]
mod quarantine_tests;
#[cfg(test)]
mod recommend_tests;
#[cfg(test)]
mod triage_tests;
