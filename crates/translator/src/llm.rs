use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{
    TranslateError, TranslateProvider, TranslateRequest, TranslateResponse, build_http_agent,
    build_translation_prompt, map_ureq_error,
};

pub const DEFAULT_LLM_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_LLM_MODEL: &str = "gpt-4o-mini";

#[derive(Debug, Clone)]
pub struct LlmProvider {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
}

impl Default for LlmProvider {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_LLM_BASE_URL.to_owned(),
            api_key: String::new(),
            model: DEFAULT_LLM_MODEL.to_owned(),
            connect_timeout: Duration::from_secs(5),
            request_timeout: Duration::from_secs(30),
        }
    }
}

impl LlmProvider {
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        let base = base_url.into();
        let mdl = model.into();
        Self {
            base_url: if base.trim().is_empty() {
                DEFAULT_LLM_BASE_URL.to_owned()
            } else {
                base
            },
            api_key: api_key.into(),
            model: if mdl.trim().is_empty() {
                DEFAULT_LLM_MODEL.to_owned()
            } else {
                mdl
            },
            ..Self::default()
        }
    }

    pub fn with_timeouts(mut self, connect: Duration, request: Duration) -> Self {
        self.connect_timeout = connect;
        self.request_timeout = request;
        self
    }

    pub fn completions_url(&self) -> String {
        normalize_completions_url(&self.base_url)
    }
}

pub fn normalize_completions_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return format!("{DEFAULT_LLM_BASE_URL}/chat/completions");
    }
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_owned()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    }
}

#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: [ChatMessage<'a>; 2],
    temperature: f32,
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ChatChoiceMessage,
}

#[derive(Deserialize)]
struct ChatChoiceMessage {
    content: Option<serde_json::Value>,
}

pub(crate) fn post_chat_completions(
    url: &str,
    api_key: Option<&str>,
    model: &str,
    req: &TranslateRequest,
    connect_timeout: Duration,
    request_timeout: Duration,
) -> Result<String, TranslateError> {
    if req.text.trim().is_empty() {
        return Err(TranslateError::EmptyInput);
    }

    let (system_prompt, user_prompt) = build_translation_prompt(req);
    let payload = ChatCompletionRequest {
        model,
        messages: [
            ChatMessage {
                role: "system",
                content: &system_prompt,
            },
            ChatMessage {
                role: "user",
                content: &user_prompt,
            },
        ],
        temperature: 0.2,
    };

    let json_body = serde_json::to_string(&payload)
        .map_err(|e| TranslateError::Config(format!("failed to serialize request: {e}")))?;

    let agent = build_http_agent(connect_timeout, request_timeout);
    let mut builder = agent
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json");

    if let Some(key) = api_key {
        let key_trimmed = key.trim();
        if !key_trimmed.is_empty() {
            builder = builder.header("Authorization", &format!("Bearer {key_trimmed}"));
        }
    }

    let mut resp = builder.send(&json_body).map_err(map_ureq_error)?;
    let status = resp.status().as_u16();
    let body = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| TranslateError::Network(format!("failed to read response body: {e}")))?;

    if !(200..300).contains(&status) {
        return Err(TranslateError::HttpStatus { status, body });
    }

    parse_chat_completion_content(&body)
}

pub(crate) fn parse_chat_completion_content(body: &str) -> Result<String, TranslateError> {
    let parsed: ChatCompletionResponse = serde_json::from_str(body)
        .map_err(|e| TranslateError::InvalidResponse(format!("malformed JSON: {e}")))?;

    let first = parsed
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| TranslateError::InvalidResponse("missing choices[0]".to_owned()))?;

    let content = match first.message.content {
        Some(serde_json::Value::String(s)) => s,
        Some(serde_json::Value::Array(parts)) => {
            let mut out = String::new();
            for part in parts {
                if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                    out.push_str(text);
                }
            }
            out
        }
        _ => {
            return Err(TranslateError::InvalidResponse(
                "missing choices[0].message.content".to_owned(),
            ));
        }
    };

    let trimmed = content.trim().to_owned();
    if trimmed.is_empty() {
        return Err(TranslateError::InvalidResponse(
            "empty choices[0].message.content".to_owned(),
        ));
    }
    Ok(trimmed)
}

impl TranslateProvider for LlmProvider {
    fn name(&self) -> &'static str {
        "llm"
    }

    fn translate(&self, req: &TranslateRequest) -> Result<TranslateResponse, TranslateError> {
        if self.api_key.trim().is_empty() && self.base_url == DEFAULT_LLM_BASE_URL {
            return Err(TranslateError::Config(
                "llm_api_key is empty for default OpenAI endpoint".to_owned(),
            ));
        }
        let started = Instant::now();
        let url = self.completions_url();
        let translated_text = post_chat_completions(
            &url,
            Some(&self.api_key),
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
