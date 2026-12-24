pub mod formula;
pub mod free_fallback;
pub mod llm;
pub mod magpie;
pub mod router;

use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use ureq::Agent;

pub use formula::{encode_base64, normalize_latex_output, post_formula_latex};
pub use free_fallback::{FreeEndpoint, FreeFallbackProvider};
pub use llm::LlmProvider;
pub use magpie::MagpieProvider;
pub use router::{RouterMode, TranslatorRouter};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslateRequest {
    pub text: String,
    pub source_lang: String,
    pub target_lang: String,
}

impl TranslateRequest {
    pub fn new(
        text: impl Into<String>,
        source_lang: impl Into<String>,
        target_lang: impl Into<String>,
    ) -> Self {
        Self {
            text: text.into(),
            source_lang: source_lang.into(),
            target_lang: target_lang.into(),
        }
    }

    pub fn to_target(text: impl Into<String>, target_lang: impl Into<String>) -> Self {
        Self::new(text, "auto", target_lang)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslateResponse {
    pub translated_text: String,
    pub provider_used: String,
    pub fallback_used: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Error)]
pub enum TranslateError {
    #[error("input text is empty")]
    EmptyInput,
    #[error("configuration error: {0}")]
    Config(String),
    #[error("request timed out: {0}")]
    Timeout(String),
    #[error("network error: {0}")]
    Network(String),
    #[error("HTTP {status}: {body}")]
    HttpStatus { status: u16, body: String },
    #[error("invalid provider response: {0}")]
    InvalidResponse(String),
    #[error("provider unavailable: {0}")]
    Unavailable(String),
}

pub trait TranslateProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn translate(&self, req: &TranslateRequest) -> Result<TranslateResponse, TranslateError>;
}

pub(crate) fn build_http_agent(connect_timeout: Duration, global_timeout: Duration) -> Agent {
    Agent::config_builder()
        .timeout_connect(Some(connect_timeout))
        .timeout_global(Some(global_timeout))
        .http_status_as_error(false)
        .build()
        .into()
}

pub(crate) fn map_ureq_error(err: ureq::Error) -> TranslateError {
    match err {
        ureq::Error::Timeout(t) => TranslateError::Timeout(format!("{t:?}")),
        ureq::Error::StatusCode(status) => TranslateError::HttpStatus {
            status,
            body: String::new(),
        },
        other => TranslateError::Network(other.to_string()),
    }
}

pub(crate) fn extract_host_port(base_url: &str) -> Option<(String, u16)> {
    let trimmed = base_url.trim();
    let (default_port, rest) = if let Some(r) = trimmed.strip_prefix("http://") {
        (80u16, r)
    } else if let Some(r) = trimmed.strip_prefix("https://") {
        (443u16, r)
    } else {
        return None;
    };

    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return None;
    }

    if let Some(after_bracket) = authority.strip_prefix('[') {
        let end = after_bracket.find(']')?;
        let host = &after_bracket[..end];
        let port = after_bracket[end + 1..]
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(default_port);
        return Some((host.to_owned(), port));
    }

    if let Some((host, port_str)) = authority.rsplit_once(':') {
        if let Ok(port) = port_str.parse::<u16>() {
            return Some((host.to_owned(), port));
        }
    }

    Some((authority.to_owned(), default_port))
}

pub(crate) fn probe_tcp_endpoint(base_url: &str, timeout: Duration) -> Result<(), TranslateError> {
    let (host, port) = extract_host_port(base_url)
        .ok_or_else(|| TranslateError::Config(format!("invalid URL: {base_url}")))?;

    let addrs: Vec<SocketAddr> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| TranslateError::Network(format!("DNS resolution failed for {host}:{port}: {e}")))?
        .collect();

    if addrs.is_empty() {
        return Err(TranslateError::Unavailable(format!(
            "no addresses resolved for {host}:{port}"
        )));
    }

    let per_addr_timeout = if addrs.len() > 1 {
        (timeout / addrs.len() as u32).max(Duration::from_millis(25))
    } else {
        timeout
    };

    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, per_addr_timeout) {
            Ok(stream) => {
                drop(stream);
                return Ok(());
            }
            Err(err) => {
                last_err = Some(err);
            }
        }
    }

    Err(TranslateError::Unavailable(format!(
        "TCP probe failed for {host}:{port}: {}",
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unreachable".to_owned())
    )))
}

pub(crate) fn build_translation_prompt(req: &TranslateRequest) -> (String, String) {
    let src_hint = if req.source_lang.trim().is_empty()
        || req.source_lang.eq_ignore_ascii_case("auto")
    {
        "the detected source language".to_owned()
    } else {
        req.source_lang.clone()
    };

    let system = format!(
        "You are a precise translation engine. Translate the user's text from {src_hint} to {}. \
         Output ONLY the translated text with no explanations, quotes, or markdown wrappers.",
        req.target_lang
    );
    (system, req.text.clone())
}
