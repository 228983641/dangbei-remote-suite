use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use core_proto::config::OcrConfig;

use crate::model_store::ModelStore;
use crate::rapid_ocr::RapidOcrEngine;
use crate::winrt_ocr::WinRtOcr;
use crate::{OcrEngineMode, OcrError, OcrResult};

#[derive(Default)]
struct ManagerState {
    rapid: Option<RapidOcrEngine>,
    winrt: Option<WinRtOcr>,
    loaded: bool,
    last_used: Option<Instant>,
    active_backend: Option<&'static str>,
}

pub struct OcrManager {
    mode: OcrEngineMode,
    model_store: ModelStore,
    winrt_lang: String,
    idle_unload_timeout: Duration,
    state: Mutex<ManagerState>,
}

impl OcrManager {
    pub fn new(
        mode: OcrEngineMode,
        model_store: ModelStore,
        winrt_lang: impl Into<String>,
        idle_unload_timeout: Duration,
    ) -> Self {
        let lang = winrt_lang.into();
        Self {
            mode,
            model_store,
            winrt_lang: if lang.trim().is_empty() {
                "zh-Hans-CN".to_owned()
            } else {
                lang
            },
            idle_unload_timeout,
            state: Mutex::new(ManagerState::default()),
        }
    }

    pub fn from_ocr_config(cfg: &OcrConfig) -> Self {
        Self::new(
            OcrEngineMode::parse(&cfg.engine),
            ModelStore::from_ocr_config(cfg),
            &cfg.winrt_lang,
            Duration::from_secs(cfg.idle_unload_secs.max(1)),
        )
    }

    pub fn mode(&self) -> OcrEngineMode {
        self.mode
    }

    pub fn model_store(&self) -> &ModelStore {
        &self.model_store
    }

    pub fn idle_unload_timeout(&self) -> Duration {
        self.idle_unload_timeout
    }

    pub fn is_loaded(&self) -> bool {
        self.state.lock().map(|g| g.loaded).unwrap_or(false)
    }

    pub fn last_used(&self) -> Option<Instant> {
        self.state.lock().ok().and_then(|g| g.last_used)
    }

    pub fn active_backend(&self) -> Option<&'static str> {
        self.state.lock().ok().and_then(|g| g.active_backend)
    }

    pub fn ensure_loaded(&self) -> Result<&'static str, OcrError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| OcrError::Ort("OCR manager mutex poisoned".to_owned()))?;
        self.ensure_loaded_locked(&mut guard)
    }

    fn ensure_loaded_locked(&self, state: &mut ManagerState) -> Result<&'static str, OcrError> {
        if state.loaded {
            if let Some(backend) = state.active_backend {
                state.last_used = Some(Instant::now());
                return Ok(backend);
            }
        }

        let backend = match self.mode {
            OcrEngineMode::RapidOcrOnly => {
                let engine = RapidOcrEngine::load(&self.model_store)?;
                state.rapid = Some(engine);
                state.winrt = None;
                "rapid_ocr"
            }
            OcrEngineMode::WinRtOnly => {
                let engine = WinRtOcr::new(&self.winrt_lang)?;
                state.winrt = Some(engine);
                state.rapid = None;
                "winrt"
            }
            OcrEngineMode::Auto => {
                if self.model_store.is_ready() {
                    match RapidOcrEngine::load(&self.model_store) {
                        Ok(engine) => {
                            state.rapid = Some(engine);
                            state.winrt = None;
                            "rapid_ocr"
                        }
                        Err(_) => {
                            let engine = WinRtOcr::new(&self.winrt_lang)?;
                            state.winrt = Some(engine);
                            state.rapid = None;
                            "winrt"
                        }
                    }
                } else {
                    let engine = WinRtOcr::new(&self.winrt_lang)?;
                    state.winrt = Some(engine);
                    state.rapid = None;
                    "winrt"
                }
            }
        };

        state.loaded = true;
        state.active_backend = Some(backend);
        state.last_used = Some(Instant::now());
        Ok(backend)
    }

    pub fn recognize_rgba(
        &self,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<OcrResult, OcrError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| OcrError::Ort("OCR manager mutex poisoned".to_owned()))?;

        let backend = self.ensure_loaded_locked(&mut guard)?;
        guard.last_used = Some(Instant::now());

        let result = match backend {
            "rapid_ocr" => {
                let rapid = guard
                    .rapid
                    .as_mut()
                    .ok_or_else(|| OcrError::Ort("RapidOCR session missing".to_owned()))?;
                rapid.recognize_rgba(rgba, width, height)
            }
            _ => {
                let winrt = guard
                    .winrt
                    .as_ref()
                    .ok_or_else(|| OcrError::WinRt("WinRT engine missing".to_owned()))?;
                winrt.recognize_rgba(rgba, width, height)
            }
        };

        guard.last_used = Some(Instant::now());
        result
    }

    pub fn maybe_unload_if_idle(&self) -> bool {
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        if !guard.loaded {
            return false;
        }
        let expired = guard
            .last_used
            .map(|t| t.elapsed() >= self.idle_unload_timeout)
            .unwrap_or(true);
        if expired {
            unload_locked(&mut guard);
            true
        } else {
            false
        }
    }

    pub fn unload(&self) -> bool {
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        if !guard.loaded {
            return false;
        }
        unload_locked(&mut guard);
        true
    }

    pub fn spawn_idle_watcher(self: &Arc<Self>, poll_interval: Duration) -> IdleWatcherGuard {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let mgr = Arc::clone(self);
        let interval = poll_interval.max(Duration::from_millis(10));

        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                thread::sleep(interval);
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                mgr.maybe_unload_if_idle();
            }
        });

        IdleWatcherGuard {
            stop,
            handle: Some(handle),
        }
    }
}

fn unload_locked(state: &mut ManagerState) {
    state.rapid = None;
    state.winrt = None;
    state.loaded = false;
    state.last_used = None;
    state.active_backend = None;
    trim_process_working_set();
}

#[cfg(windows)]
pub fn trim_process_working_set() {
    use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

#[cfg(not(windows))]
pub fn trim_process_working_set() {}

pub struct IdleWatcherGuard {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for IdleWatcherGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
