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

impl ApiClient {
    pub fn new(url: &str, token: &str) -> Self {
        Self {
            base: url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            http: reqwest::Client::new(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, self.url(path))
            .bearer_auth(&self.token)
    }

    async fn send_text(&self, method: Method, path: &str, req: RequestBuilder) -> Result<(StatusCode, String)> {
        let resp = req
            .send()
            .await
            .with_context(|| format!("{method} {}", self.url(path)))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        Ok((status, text))
    }

    pub async fn get_json<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let (status, text) = self
            .send_text(Method::GET, path, self.request(Method::GET, path))
            .await?;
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
        let mut req = self.request(Method::POST, path).json(body);
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        self.send_text(Method::POST, path, req).await
    }

    pub async fn post_multipart(&self, path: &str, form: Form) -> Result<(StatusCode, String)> {
        self.send_text(
            Method::POST,
            path,
            self.request(Method::POST, path).multipart(form),
        )
        .await
    }
}
