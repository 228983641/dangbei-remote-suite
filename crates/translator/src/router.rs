use std::time::{Duration, Instant};

use core_proto::config::TranslationConfig;

use crate::free_fallback::{FreeEndpoint, FreeFallbackProvider};
use crate::llm::LlmProvider;
use crate::magpie::MagpieProvider;
use crate::{
    TranslateError, TranslateProvider, TranslateRequest, TranslateResponse, probe_tcp_endpoint,
};

pub const AUTO_MAGPIE_PROBE_TIMEOUT_MS: u64 = 150;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouterMode {
    Auto,
    Magpie,
    Llm,
    Free,
}

impl RouterMode {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "magpie" => Self::Magpie,
            "llm" | "openai" => Self::Llm,
            "free" => Self::Free,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TranslatorRouter {
    pub mode: RouterMode,
    pub magpie: MagpieProvider,
    pub llm: LlmProvider,
    pub free: FreeFallbackProvider,
    pub fallback_to_free: bool,
    pub prefer_llm_over_magpie: bool,
    pub magpie_probe_timeout: Duration,
}

impl Default for TranslatorRouter {
    fn default() -> Self {
        Self::from_config(&TranslationConfig::default())
    }
}

impl TranslatorRouter {
    pub fn from_config(cfg: &TranslationConfig) -> Self {
        let magpie = MagpieProvider::new(&cfg.magpie_base_url, &cfg.magpie_model)
            .with_connect_timeout(Duration::from_millis(AUTO_MAGPIE_PROBE_TIMEOUT_MS));
        let llm = LlmProvider::new(&cfg.llm_base_url, &cfg.llm_api_key, &cfg.llm_model);
        let free = FreeFallbackProvider::new(FreeEndpoint::parse(&cfg.free_endpoint));

        Self {
            mode: RouterMode::parse(&cfg.provider),
            magpie,
            llm,
            free,
            fallback_to_free: cfg.fallback_to_free,
            prefer_llm_over_magpie: false,
            magpie_probe_timeout: Duration::from_millis(AUTO_MAGPIE_PROBE_TIMEOUT_MS),
        }
    }

    pub fn with_prefer_llm(mut self, prefer: bool) -> Self {
        self.prefer_llm_over_magpie = prefer;
        self
    }

    fn has_llm_credentials(&self) -> bool {
        !self.llm.api_key.trim().is_empty()
    }

    fn probe_magpie(&self) -> bool {
        probe_tcp_endpoint(
            &self.magpie.base_url,
            self.magpie_probe_timeout
                .min(Duration::from_millis(AUTO_MAGPIE_PROBE_TIMEOUT_MS)),
        )
        .is_ok()
    }

    pub fn translate(&self, req: &TranslateRequest) -> Result<TranslateResponse, TranslateError> {
        if req.text.trim().is_empty() {
            return Err(TranslateError::EmptyInput);
        }

        let started = Instant::now();
        let mut resp = match self.mode {
            RouterMode::Free => self.free.translate(req),
            RouterMode::Magpie => match self.magpie.translate(req) {
                Ok(r) => Ok(r),
                Err(err) if self.fallback_to_free => {
                    let mut fb = self.free.translate(req).map_err(|_| err)?;
                    fb.fallback_used = true;
                    Ok(fb)
                }
                Err(err) => Err(err),
            },
            RouterMode::Llm => match self.llm.translate(req) {
                Ok(r) => Ok(r),
                Err(err) if self.fallback_to_free => {
                    let mut fb = self.free.translate(req).map_err(|_| err)?;
                    fb.fallback_used = true;
                    Ok(fb)
                }
                Err(err) => Err(err),
            },
            RouterMode::Auto => self.translate_auto(req),
        }?;

        resp.elapsed_ms = started.elapsed().as_millis() as u64;
        Ok(resp)
    }

    fn translate_auto(&self, req: &TranslateRequest) -> Result<TranslateResponse, TranslateError> {
        if self.prefer_llm_over_magpie && self.has_llm_credentials() {
            return match self.llm.translate(req) {
                Ok(r) => Ok(r),
                Err(err) => {
                    if self.probe_magpie() {
                        if let Ok(mut mr) = self.magpie.translate(req) {
                            mr.fallback_used = true;
                            return Ok(mr);
                        }
                    }
                    if self.fallback_to_free {
                        let mut fb = self.free.translate(req).map_err(|_| err)?;
                        fb.fallback_used = true;
                        Ok(fb)
                    } else {
                        Err(err)
                    }
                }
            };
        }

        if self.probe_magpie() {
            return match self.magpie.translate(req) {
                Ok(r) => Ok(r),
                Err(err) => {
                    if self.has_llm_credentials() {
                        if let Ok(mut lr) = self.llm.translate(req) {
                            lr.fallback_used = true;
                            return Ok(lr);
                        }
                    }
                    if self.fallback_to_free {
                        let mut fb = self.free.translate(req).map_err(|_| err)?;
                        fb.fallback_used = true;
                        Ok(fb)
                    } else {
                        Err(err)
                    }
                }
            };
        }

        if self.has_llm_credentials() {
            return match self.llm.translate(req) {
                Ok(r) => Ok(r),
                Err(err) if self.fallback_to_free => {
                    let mut fb = self.free.translate(req).map_err(|_| err)?;
                    fb.fallback_used = true;
                    Ok(fb)
                }
                Err(err) => Err(err),
            };
        }

        self.free.translate(req)
    }
}

impl TranslateProvider for TranslatorRouter {
    fn name(&self) -> &'static str {
        "router"
    }

    fn translate(&self, req: &TranslateRequest) -> Result<TranslateResponse, TranslateError> {
        TranslatorRouter::translate(self, req)
    }
}
