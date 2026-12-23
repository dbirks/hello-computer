//! HTTP-only access to the mock control server and Chromium's debugging API.

use std::time::Duration;

use anyhow::{Result, anyhow};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug)]
pub struct Sandbox {
    client: Client,
    control_base: String,
    app_base: String,
    debug_base: String,
}

#[derive(Debug, Deserialize)]
struct Tab {
    id: String,
    #[serde(rename = "type", default)]
    kind: String,
}

impl Sandbox {
    /// Uses the sandbox's documented localhost ports.
    pub fn localhost() -> Result<Self> {
        Self::new(
            "http://127.0.0.1:8081",
            "http://localhost:8080",
            "http://127.0.0.1:9222",
        )
    }

    /// Endpoint injection keeps the HTTP protocol testable without a browser.
    pub fn new(
        control_base: impl Into<String>,
        app_base: impl Into<String>,
        debug_base: impl Into<String>,
    ) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|error| anyhow!("could not create HTTP client: {error}"))?;
        Ok(Self {
            client,
            control_base: control_base.into().trim_end_matches('/').to_owned(),
            app_base: app_base.into().trim_end_matches('/').to_owned(),
            debug_base: debug_base.into().trim_end_matches('/').to_owned(),
        })
    }

    pub async fn reset(&self, app: &str, options: &Value) -> Result<()> {
        let body = serde_json::json!({"app": app, "options": options});
        let request = self
            .client
            .post(format!("{}/__reset", self.control_base))
            .json(&body);
        send(request, "reset mock state").await?;
        Ok(())
    }

    pub async fn state(&self, app: &str) -> Result<Value> {
        let request = self
            .client
            .get(format!("{}/__state/{app}", self.control_base));
        let response = send(request, "read mock state").await?;
        response
            .json::<Value>()
            .await
            .map_err(|error| anyhow!("could not decode mock state: {error}"))
    }

    /// Opens one fresh page, closes every other page tab, and activates the new page.
    /// The returned id is the newly opened Chromium tab.
    pub async fn open_tab(&self, app: &str) -> Result<String> {
        // Chromium takes the whole query string of /json/new as the target URL.
        let target = format!("{}/{app}/", self.app_base);
        let request = self
            .client
            .put(format!("{}/json/new?{target}", self.debug_base));
        let response = send(request, "open Chromium tab").await?;
        let tab = response
            .json::<Tab>()
            .await
            .map_err(|error| anyhow!("could not decode new Chromium tab: {error}"))?;

        let request = self.client.get(format!("{}/json/list", self.debug_base));
        let response = send(request, "list Chromium tabs").await?;
        let tabs = response
            .json::<Vec<Tab>>()
            .await
            .map_err(|error| anyhow!("could not decode Chromium tabs: {error}"))?;
        for other in tabs {
            let is_page = other.kind.is_empty() || other.kind == "page";
            if is_page && other.id != tab.id {
                let request = self
                    .client
                    .get(format!("{}/json/close/{}", self.debug_base, other.id));
                send(request, "close old Chromium tab").await?;
            }
        }

        let request = self
            .client
            .get(format!("{}/json/activate/{}", self.debug_base, tab.id));
        send(request, "activate Chromium tab").await?;
        Ok(tab.id)
    }
}

async fn send(request: RequestBuilder, context: &str) -> Result<reqwest::Response> {
    let response = request
        .send()
        .await
        .map_err(|error| anyhow!("{context}: {}", error.without_url()))?;
    if response.status() != StatusCode::OK {
        return Err(anyhow!("{context}: HTTP {}", response.status()));
    }
    Ok(response)
}
