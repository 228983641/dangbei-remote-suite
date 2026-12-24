use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::llm::{normalize_completions_url, post_chat_completions};
use crate::{
    TranslateError, TranslateProvider, TranslateRequest, TranslateResponse, build_http_agent,
    map_ureq_error, probe_tcp_endpoint,
};

pub const DEFAULT_MAGPIE_BASE_URL: &str = "http://127.0.0.1:3425";
pub const DEFAULT_MAGPIE_MODEL: &str = "auto/gemini-4-argon";
pub const DEFAULT_MAGPIE_CONNECT_TIMEOUT_MS: u64 = 200;

#[derive(Debug, Clone)]
pub struct MagpieProvider {
    pub base_url: String,
    pub model: String,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
}

impl Default for MagpieProvider {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_MAGPIE_BASE_URL.to_owned(),
            model: DEFAULT_MAGPIE_MODEL.to_owned(),
            connect_timeout: Duration::from_millis(DEFAULT_MAGPIE_CONNECT_TIMEOUT_MS),
            request_timeout: Duration::from_secs(30),
        }
    }
}

impl MagpieProvider {
    pub fn new(base_url: impl Into<String>, model: impl Into<String>) -> Self {
        let base = base_url.into();
        let mdl = model.into();
        Self {
            base_url: if base.trim().is_empty() {
                DEFAULT_MAGPIE_BASE_URL.to_owned()
            } else {
                base.trim().trim_end_matches('/').to_owned()
            },
            model: if mdl.trim().is_empty() {
                DEFAULT_MAGPIE_MODEL.to_owned()
            } else {
                mdl
            },
            ..Self::default()
        }
    }

    pub fn with_connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout.min(Duration::from_millis(DEFAULT_MAGPIE_CONNECT_TIMEOUT_MS));
        self
    }

    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    pub fn models_url(&self) -> String {
        let trimmed = self.base_url.trim().trim_end_matches('/');
        if trimmed.ends_with("/v1") {
            format!("{trimmed}/models")
        } else {
            format!("{trimmed}/v1/models")
        }
    }

    pub fn completions_url(&self) -> String {
        normalize_completions_url(&self.base_url)
    }

    pub fn is_reachable(&self) -> bool {
        probe_tcp_endpoint(&self.base_url, self.connect_timeout).is_ok()
    }

    pub fn list_models(&self) -> Result<Vec<String>, TranslateError> {
        probe_tcp_endpoint(&self.base_url, self.connect_timeout)?;
        let url = self.models_url();
        let agent = build_http_agent(self.connect_timeout, self.request_timeout);
        let mut resp = agent
            .get(&url)
            .header("Accept", "application/json")
            .call()
            .map_err(map_ureq_error)?;

        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| TranslateError::Network(format!("failed to read /v1/models body: {e}")))?;

        if !(200..300).contains(&status) {
            return Err(TranslateError::HttpStatus { status, body });
        }

        let parsed: ModelsResponse = serde_json::from_str(&body)
            .map_err(|e| TranslateError::InvalidResponse(format!("malformed models JSON: {e}")))?;
        Ok(parsed.data.into_iter().map(|m| m.id).collect())
    }
}

#[derive(Deserialize)]
struct ModelsResponse {
    data: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    id: String,
}

impl TranslateProvider for MagpieProvider {
    fn name(&self) -> &'static str {
        "magpie"
    }

    fn translate(&self, req: &TranslateRequest) -> Result<TranslateResponse, TranslateError> {
        if req.text.trim().is_empty() {
            return Err(TranslateError::EmptyInput);
        }
        let started = Instant::now();
        probe_tcp_endpoint(&self.base_url, self.connect_timeout)?;
        let url = self.completions_url();
        let translated_text = post_chat_completions(
            &url,
            None,
            &self.model,
            req,
            self.connect_timeout,
            self.request_timeout,
        )?;
        Ok(TranslateResponse {
            translated_text,
            provider_used: self.name().to_owned(),
            fallback_used: false,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}
