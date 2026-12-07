//! Shared HTTP helper for Suitrun API calls.

use anyhow::{bail, Context, Result};
use reqwest::multipart::Form;
use reqwest::{Method, RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;

#[derive(Clone)]
pub struct ApiClient {
    base: String,
    token: String,
    http: reqwest::Client,
}

fn ensure_crypto_provider() {
    use std::sync::Once;
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        rustls::crypto::aws_lc_rs::default_provider()
            .install_default()
            .expect("install aws-lc-rs as the default rustls CryptoProvider");
    });
}

impl ApiClient {
    pub fn new(url: &str, token: &str) -> Self {
        ensure_crypto_provider();
        Self {
            base: url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            http: reqwest::Client::new(),
        }
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token)
    }

    async fn send_text(req: RequestBuilder) -> Result<(StatusCode, String)> {
        let resp = req.send().await?;
        Ok((resp.status(), resp.text().await.unwrap_or_default()))
    }

    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let (status, text) = Self::send_text(self.request(Method::GET, path)).await?;
        if !status.is_success() {
            bail!("request failed ({status}): {text}");
        }
        serde_json::from_str(&text).with_context(|| format!("parse response: {text}"))
    }

    pub async fn post_json_text(
        &self,
        path: &str,
        body: &impl Serialize,
        headers: &[(&str, &str)],
    ) -> Result<(StatusCode, String)> {
        self.send_json(Method::POST, path, body, headers).await
    }

    pub async fn put_json_text(
        &self,
        path: &str,
        body: &impl Serialize,
        headers: &[(&str, &str)],
    ) -> Result<(StatusCode, String)> {
        self.send_json(Method::PUT, path, body, headers).await
    }

    async fn send_json(
        &self,
        method: Method,
        path: &str,
        body: &impl Serialize,
        headers: &[(&str, &str)],
    ) -> Result<(StatusCode, String)> {
        let mut req = self.request(method, path).json(body);
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        Self::send_text(req).await
    }

    pub async fn post_multipart(&self, path: &str, form: Form) -> Result<(StatusCode, String)> {
        Self::send_text(self.request(Method::POST, path).multipart(form)).await
    }
}
