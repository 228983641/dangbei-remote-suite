use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::{
    TranslateError, TranslateProvider, TranslateRequest, TranslateResponse, build_http_agent,
    map_ureq_error,
};

pub const DEFAULT_GOOGLE_GTX_URL: &str = "https://translate.googleapis.com/translate_a/single";
pub const DEFAULT_MYMEMORY_URL: &str = "https://api.mymemory.translated.net/get";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FreeEndpoint {
    GoogleFirst,
    MyMemoryFirst,
}

impl FreeEndpoint {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "mymemory" | "my_memory" => Self::MyMemoryFirst,
            _ => Self::GoogleFirst,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FreeFallbackProvider {
    pub endpoint_preference: FreeEndpoint,
    pub google_base_url: String,
    pub mymemory_base_url: String,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
}

impl Default for FreeFallbackProvider {
    fn default() -> Self {
        Self {
            endpoint_preference: FreeEndpoint::GoogleFirst,
            google_base_url: DEFAULT_GOOGLE_GTX_URL.to_owned(),
            mymemory_base_url: DEFAULT_MYMEMORY_URL.to_owned(),
            connect_timeout: Duration::from_secs(4),
            request_timeout: Duration::from_secs(12),
        }
    }
}

impl FreeFallbackProvider {
    pub fn new(endpoint_preference: FreeEndpoint) -> Self {
        Self {
            endpoint_preference,
            ..Self::default()
        }
    }

    pub fn with_endpoints(
        mut self,
        google_base_url: impl Into<String>,
        mymemory_base_url: impl Into<String>,
    ) -> Self {
        self.google_base_url = google_base_url.into();
        self.mymemory_base_url = mymemory_base_url.into();
        self
    }

    pub fn with_timeouts(mut self, connect: Duration, request: Duration) -> Self {
        self.connect_timeout = connect;
        self.request_timeout = request;
        self
    }

    pub fn translate_google(&self, req: &TranslateRequest) -> Result<String, TranslateError> {
        let sl = if req.source_lang.trim().is_empty() {
            "auto"
        } else {
            req.source_lang.trim()
        };
        let tl = normalize_google_lang(&req.target_lang);
        let url = format!(
            "{}?client=gtx&sl={}&tl={}&dt=t&q={}",
            self.google_base_url.trim_end_matches('?'),
            url_encode(sl),
            url_encode(&tl),
            url_encode(&req.text),
        );

        let agent = build_http_agent(self.connect_timeout, self.request_timeout);
        let mut resp = agent
            .get(&url)
            .header("Accept", "application/json")
            .header("User-Agent", "Mozilla/5.0")
            .call()
            .map_err(map_ureq_error)?;

        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| TranslateError::Network(format!("failed to read Google GTX body: {e}")))?;

        if !(200..300).contains(&status) {
            return Err(TranslateError::HttpStatus { status, body });
        }

        parse_google_gtx_response(&body)
    }

    pub fn translate_mymemory(&self, req: &TranslateRequest) -> Result<String, TranslateError> {
        let sl = infer_mymemory_source_lang(&req.source_lang, &req.target_lang, &req.text);
        let tl = normalize_mymemory_lang(&req.target_lang);
        let langpair = format!("{sl}|{tl}");
        let url = format!(
            "{}?q={}&langpair={}",
            self.mymemory_base_url.trim_end_matches('?'),
            url_encode(&req.text),
            url_encode(&langpair),
        );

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
            .map_err(|e| TranslateError::Network(format!("failed to read MyMemory body: {e}")))?;

        if !(200..300).contains(&status) {
            return Err(TranslateError::HttpStatus { status, body });
        }

        parse_mymemory_response(&body)
    }
}

impl TranslateProvider for FreeFallbackProvider {
    fn name(&self) -> &'static str {
        "free"
    }

    fn translate(&self, req: &TranslateRequest) -> Result<TranslateResponse, TranslateError> {
        if req.text.trim().is_empty() {
            return Err(TranslateError::EmptyInput);
        }
        let started = Instant::now();

        let result = match self.endpoint_preference {
            FreeEndpoint::GoogleFirst => self
                .translate_google(req)
                .or_else(|first_err| self.translate_mymemory(req).map_err(|_| first_err)),
            FreeEndpoint::MyMemoryFirst => self
                .translate_mymemory(req)
                .or_else(|first_err| self.translate_google(req).map_err(|_| first_err)),
        };

        let translated_text = result?;
        Ok(TranslateResponse {
            translated_text,
            provider_used: self.name().to_owned(),
            fallback_used: false,
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

pub(crate) fn parse_google_gtx_response(body: &str) -> Result<String, TranslateError> {
    let val: serde_json::Value = serde_json::from_str(body)
        .map_err(|e| TranslateError::InvalidResponse(format!("Google GTX JSON error: {e}")))?;

    let segments = val
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            TranslateError::InvalidResponse("Google GTX missing top-level segment array".to_owned())
        })?;

    let mut out = String::new();
    for seg in segments {
        if let Some(piece) = seg.as_array().and_then(|a| a.first()).and_then(|v| v.as_str()) {
            out.push_str(piece);
        }
    }

    let trimmed = out.trim().to_owned();
    if trimmed.is_empty() {
        return Err(TranslateError::InvalidResponse(
            "Google GTX returned empty translation".to_owned(),
        ));
    }
    Ok(trimmed)
}

#[derive(Deserialize)]
struct MyMemoryResp {
    #[serde(rename = "responseData")]
    response_data: Option<MyMemoryData>,
    #[serde(rename = "responseStatus")]
    response_status: Option<serde_json::Value>,
    #[serde(rename = "responseDetails")]
    response_details: Option<String>,
}

#[derive(Deserialize)]
struct MyMemoryData {
    #[serde(rename = "translatedText")]
    translated_text: Option<String>,
}

pub(crate) fn parse_mymemory_response(body: &str) -> Result<String, TranslateError> {
    let parsed: MyMemoryResp = serde_json::from_str(body)
        .map_err(|e| TranslateError::InvalidResponse(format!("MyMemory JSON error: {e}")))?;

    if let Some(status_val) = parsed.response_status {
        let code = status_val
            .as_u64()
            .or_else(|| status_val.as_str().and_then(|s| s.parse::<u64>().ok()))
            .unwrap_or(200);
        if code != 200 {
            return Err(TranslateError::HttpStatus {
                status: code as u16,
                body: parsed.response_details.unwrap_or_default(),
            });
        }
    }

    let text = parsed
        .response_data
        .and_then(|d| d.translated_text)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            TranslateError::InvalidResponse("MyMemory missing translatedText".to_owned())
        })?;

    Ok(text)
}

fn normalize_google_lang(lang: &str) -> String {
    let trimmed = lang.trim();
    if trimmed.is_empty() {
        "zh-CN".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn normalize_mymemory_lang(lang: &str) -> String {
    let trimmed = lang.trim();
    if trimmed.is_empty() {
        "zh-CN".to_owned()
    } else if trimmed.eq_ignore_ascii_case("zh") || trimmed.eq_ignore_ascii_case("zh-hans") {
        "zh-CN".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn infer_mymemory_source_lang(source_lang: &str, target_lang: &str, text: &str) -> String {
    let trimmed = source_lang.trim();
    if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("auto") {
        return normalize_mymemory_lang(trimmed);
    }

    let has_cjk = text
        .chars()
        .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c));
    if has_cjk {
        "zh-CN".to_owned()
    } else if target_lang.to_ascii_lowercase().starts_with("en") {
        "zh-CN".to_owned()
    } else {
        "en".to_owned()
    }
}

pub(crate) fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for &b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => {
                out.push('%');
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0F) as usize] as char);
            }
        }
    }
    out
}
