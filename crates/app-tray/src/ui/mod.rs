pub mod popup;
pub mod remote_svg;
pub mod tab_device;
pub mod tab_keys;
pub mod tab_ocr_translate;
pub mod tab_support;
pub mod tab_voice;
pub mod theme;

use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use capture_win::ensure_per_monitor_dpi_aware;
use core_proto::config::{APP_VERSION, AppConfig};
use eframe::egui::{self, RichText};
use ocr_engine::{DownloadProgress, ModelMirror, ModelStore};

use crate::bridge::{AudioDeviceItem, BridgeStatus, LastOcrResult, UI_WINDOW_TITLE};
use crate::control_ipc::ControlPipeClient;
use crate::diagnostics::collect_diagnostics;
use crate::updater::UpdateCheckResult;

const APP_PNG_BYTES: &[u8] = include_bytes!("../../../../assets/app.png");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiTab {
    Device,
    Keys,
    Voice,
    OcrTranslate,
    Support,
}

impl UiTab {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "keys" | "key" | "remote" => Self::Keys,
            "voice" | "ime" | "mic" => Self::Voice,
            "ocr" | "translate" | "capture" | "ocr_translate" => Self::OcrTranslate,
            "support" | "setup" | "about" => Self::Support,
            _ => Self::Device,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Device => "设备",
            Self::Keys => "按键",
            Self::Voice => "语音",
            Self::OcrTranslate => "截图",
            Self::Support => "支持",
        }
    }
}

enum WorkerCmd {
    RefreshAll,
    RefreshStatus,
    RefreshConfig,
    ListDevices(bool),
    StartService,
    StopService,
    UpdateConfig(serde_json::Value),
    ApplyPreset(String),
    LearnButton(Option<String>),
    StartMicTest,
    TriggerCapture(String),
    TestAction(String),
    RunOcr(String),
    RunTranslate {
        text: String,
        target_lang: String,
    },
    RunFormulaLatex {
        image_path: Option<String>,
        text: String,
    },
    PinImageFile(String),
    FetchLastOcr,
    CheckUpdates,
    ApplyUpdate(String),
    RunSetupAction(String),
    DownloadModels {
        store: ModelStore,
        mirror: ModelMirror,
    },
}

enum WorkerEvt {
    Status(BridgeStatus, bool),
    Config(AppConfig),
    Devices(Vec<AudioDeviceItem>),
    LastOcr(Option<LastOcrResult>),
    OcrError(String),
    TranslateOk {
        translated: String,
        provider: String,
        elapsed_ms: u64,
    },
    FormulaOk {
        latex: String,
        provider: String,
    },
    UpdateChecked(Result<UpdateCheckResult, String>),
    UpdateApplyMsg(String),
    SetupMsg(String),
    ModelProgress(DownloadProgress),
    ModelDone(Result<String, String>),
    Toast(String),
}

pub struct UiState {
    pub active_tab: UiTab,
    pub status: BridgeStatus,
    pub config: AppConfig,
    pub devices: Vec<AudioDeviceItem>,
    pub tray_connected: bool,
    pub selected_button_id: String,
    pub key_picker_modal: Option<(String, String)>,
    pub ocr_source_text: String,
    pub ocr_translated_text: String,
    pub ocr_latex_formula: String,
    pub ocr_lines: Vec<ocr_engine::OcrLine>,
    pub ocr_qr_codes: Vec<ocr_engine::QrCodeResult>,
    pub ocr_meta_line: String,
    pub ocr_test_image_path: String,
    pub ocr_error: String,
    pub update_result: Option<UpdateCheckResult>,
    pub update_msg: String,
    pub setup_msg: String,
    pub model_downloading: bool,
    pub model_progress: Option<DownloadProgress>,
    pub model_download_msg: String,
    pub toast_msg: String,
    toast_at: Option<Instant>,
    prev_learning_button: Option<String>,
    last_ui_seq: u64,
    last_poll: Instant,
    cmd_tx: Sender<WorkerCmd>,
    evt_rx: Receiver<WorkerEvt>,
}

impl UiState {
    fn new(initial_tab: UiTab, ctx: egui::Context) -> Self {
        let config = AppConfig::load_default();
        let last_ocr = LastOcrResult::load_from(&LastOcrResult::default_path());
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (evt_tx, evt_rx) = mpsc::channel::<WorkerEvt>();

        spawn_ui_worker(cmd_rx, evt_tx, ctx);
        let _ = cmd_tx.send(WorkerCmd::RefreshAll);

        let mut st = Self {
            active_tab: initial_tab,
            status: BridgeStatus {
                version: APP_VERSION.to_owned(),
                diagnostics: collect_diagnostics(None),
                ..BridgeStatus::default()
            },
            config,
            devices: Vec::new(),
            tray_connected: false,
            selected_button_id: "side_red".to_owned(),
            key_picker_modal: None,
            ocr_source_text: String::new(),
            ocr_translated_text: String::new(),
            ocr_latex_formula: String::new(),
            ocr_lines: Vec::new(),
            ocr_qr_codes: Vec::new(),
            ocr_meta_line: String::new(),
            ocr_test_image_path: AppConfig::default_data_dir()
                .join("last_capture.png")
                .display()
                .to_string(),
            ocr_error: String::new(),
            update_result: None,
            update_msg: String::new(),
            setup_msg: String::new(),
            model_downloading: false,
            model_progress: None,
            model_download_msg: String::new(),
            toast_msg: String::new(),
            toast_at: None,
            prev_learning_button: None,
            last_ui_seq: 0,
            last_poll: Instant::now(),
            cmd_tx,
            evt_rx,
        };
        if let Some(ocr) = last_ocr {
            st.apply_last_ocr(ocr);
        }
        st
    }

    fn apply_last_ocr(&mut self, res: LastOcrResult) {
        self.ocr_source_text = res.source_text;
        self.ocr_translated_text = res.translated_text;
        self.ocr_latex_formula = res.latex_formula;
        self.ocr_lines = res.lines;
        self.ocr_qr_codes = res.qr_codes;
        if !res.image_path.is_empty() {
            self.ocr_test_image_path = res.image_path;
        }
        self.ocr_meta_line = format!(
            "引擎: {} {} | 耗时: {} ms",
            res.engine_used,
            if res.provider_used.is_empty() {
                String::new()
            } else {
                format!("· 翻译: {}", res.provider_used)
            },
            res.elapsed_ms
        );
        self.ocr_error.clear();
    }

    pub fn send_refresh_status(&self) {
        let _ = self.cmd_tx.send(WorkerCmd::RefreshStatus);
    }

    pub fn send_list_devices(&self, refresh: bool) {
        let _ = self.cmd_tx.send(WorkerCmd::ListDevices(refresh));
    }

    pub fn send_start_service(&self) {
        let _ = self.cmd_tx.send(WorkerCmd::StartService);
    }

    pub fn send_stop_service(&self) {
        let _ = self.cmd_tx.send(WorkerCmd::StopService);
    }

    pub fn send_config_patch(&mut self, patch: serde_json::Value) {
        let _ = self.cmd_tx.send(WorkerCmd::UpdateConfig(patch));
    }

    pub fn send_apply_preset(&self, id: &str) {
        let _ = self.cmd_tx.send(WorkerCmd::ApplyPreset(id.to_owned()));
    }

    pub fn send_learn_button(&self, button_id: Option<String>) {
        let _ = self.cmd_tx.send(WorkerCmd::LearnButton(button_id));
    }

    pub fn send_start_mic_test(&self) {
        let _ = self.cmd_tx.send(WorkerCmd::StartMicTest);
    }

    pub fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast_msg = msg.into();
        self.toast_at = Some(Instant::now());
    }

    pub fn send_trigger_capture(&self, action: &str) {
        let _ = self
            .cmd_tx
            .send(WorkerCmd::TriggerCapture(action.to_owned()));
    }

    pub fn send_test_action(&self, action_id: &str) {
        let _ = self
            .cmd_tx
            .send(WorkerCmd::TestAction(action_id.to_owned()));
    }

    pub fn send_run_ocr(&mut self, path: String) {
        self.ocr_error.clear();
        let _ = self.cmd_tx.send(WorkerCmd::RunOcr(path));
    }

    pub fn send_run_translate(&mut self) {
        self.ocr_error.clear();
        let _ = self.cmd_tx.send(WorkerCmd::RunTranslate {
            text: self.ocr_source_text.clone(),
            target_lang: self.config.translation.target_lang.clone(),
        });
    }

    pub fn send_run_formula_latex(&mut self) {
        self.ocr_error.clear();
        let img_p = self.ocr_test_image_path.trim();
        let _ = self.cmd_tx.send(WorkerCmd::RunFormulaLatex {
            image_path: if img_p.is_empty() {
                None
            } else {
                Some(img_p.to_owned())
            },
            text: self.ocr_source_text.clone(),
        });
    }

    pub fn send_pin_image_file(&self, path: String) {
        let _ = self.cmd_tx.send(WorkerCmd::PinImageFile(path));
    }

    pub fn send_fetch_last_ocr(&self) {
        let _ = self.cmd_tx.send(WorkerCmd::FetchLastOcr);
    }

    pub fn send_check_updates(&mut self) {
        self.update_msg = "正在检查 GitHub Release...".to_owned();
        let _ = self.cmd_tx.send(WorkerCmd::CheckUpdates);
    }

    pub fn send_apply_update(&mut self, url: String) {
        self.update_msg = "正在下载并校验更新包...".to_owned();
        let _ = self.cmd_tx.send(WorkerCmd::ApplyUpdate(url));
    }

    pub fn send_setup_action(&mut self, action: &str) {
        self.setup_msg = "正在执行系统配置...".to_owned();
        let _ = self
            .cmd_tx
            .send(WorkerCmd::RunSetupAction(action.to_owned()));
    }

    pub fn start_model_download(&mut self, store: ModelStore, mirror: ModelMirror) {
        self.model_downloading = true;
        self.model_progress = None;
        self.model_download_msg = "正在下载 PP-OCRv4 模型与 ONNX Runtime v1.22.0...".to_owned();
        let _ = self
            .cmd_tx
            .send(WorkerCmd::DownloadModels { store, mirror });
    }

    fn drain_events(&mut self) {
        if let Some(at) = self.toast_at {
            if at.elapsed() >= Duration::from_secs(4) {
                self.toast_msg.clear();
                self.toast_at = None;
            }
        }
        while let Ok(ev) = self.evt_rx.try_recv() {
            match ev {
                WorkerEvt::Status(st, connected) => {
                    self.tray_connected = connected;
                    if self.prev_learning_button.is_some() && st.learning_button.is_none() {
                        let _ = self.cmd_tx.send(WorkerCmd::RefreshConfig);
                    }
                    self.prev_learning_button = st.learning_button.clone();
                    if st.requested_ui_seq > self.last_ui_seq {
                        self.last_ui_seq = st.requested_ui_seq;
                        if let Some(ref tab) = st.requested_ui_tab {
                            self.active_tab = UiTab::parse(tab);
                            if self.active_tab == UiTab::OcrTranslate {
                                self.send_fetch_last_ocr();
                            }
                        }
                    }
                    self.status = st;
                }
                WorkerEvt::Config(cfg) => {
                    self.config = cfg;
                }
                WorkerEvt::Devices(devs) => {
                    self.devices = devs;
                }
                WorkerEvt::LastOcr(Some(res)) => {
                    self.apply_last_ocr(res);
                }
                WorkerEvt::LastOcr(None) => {}
                WorkerEvt::OcrError(err) => {
                    self.ocr_error = err;
                }
                WorkerEvt::TranslateOk {
                    translated,
                    provider,
                    elapsed_ms,
                } => {
                    self.ocr_translated_text = translated;
                    self.ocr_meta_line =
                        format!("翻译引擎: {provider} | 耗时: {elapsed_ms} ms");
                    self.ocr_error.clear();
                }
                WorkerEvt::FormulaOk { latex, provider } => {
                    self.ocr_latex_formula = latex;
                    self.set_toast(format!("✓ LaTeX 公式识别完成 ({provider})"));
                    self.ocr_error.clear();
                }
                WorkerEvt::UpdateChecked(Ok(res)) => {
                    self.update_msg.clear();
                    self.update_result = Some(res);
                }
                WorkerEvt::UpdateChecked(Err(e)) => {
                    self.update_msg = format!("检查更新失败: {e}");
                }
                WorkerEvt::UpdateApplyMsg(msg) => {
                    self.update_msg = msg;
                }
                WorkerEvt::SetupMsg(msg) => {
                    self.setup_msg = msg;
                }
                WorkerEvt::ModelProgress(p) => {
                    self.model_progress = Some(p);
                }
                WorkerEvt::ModelDone(Ok(msg)) => {
                    self.model_downloading = false;
                    self.model_progress = None;
                    self.model_download_msg = msg;
                }
                WorkerEvt::ModelDone(Err(err)) => {
                    self.model_downloading = false;
                    self.model_progress = None;
                    self.model_download_msg = format!("下载失败: {err}");
                }
                WorkerEvt::Toast(msg) => {
                    self.set_toast(msg);
                }
            }
        }
    }
}

fn spawn_ui_worker(cmd_rx: Receiver<WorkerCmd>, evt_tx: Sender<WorkerEvt>, ctx: egui::Context) {
    let _ = thread::Builder::new()
        .name("DangbeiUiIpcWorker".to_owned())
        .spawn(move || {
            let client = ControlPipeClient::default();
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    WorkerCmd::RefreshAll => {
                        match client.get_status() {
                            Ok(st) => {
                                let _ = evt_tx.send(WorkerEvt::Status(st, true));
                                if let Ok(cfg) = client.get_config() {
                                    let _ = evt_tx.send(WorkerEvt::Config(cfg));
                                }
                                if let Ok(devs) = client.list_devices(false) {
                                    let _ = evt_tx.send(WorkerEvt::Devices(devs));
                                }
                                if let Ok(last) = client.get_last_ocr_result() {
                                    let _ = evt_tx.send(WorkerEvt::LastOcr(last));
                                }
                            }
                            Err(_) => {
                                let st = BridgeStatus {
                                    version: APP_VERSION.to_owned(),
                                    diagnostics: collect_diagnostics(None),
                                    ..BridgeStatus::default()
                                };
                                let _ = evt_tx.send(WorkerEvt::Status(st, false));
                                let devs = audio_win::wasapi::list_output_devices()
                                    .into_iter()
                                    .map(Into::into)
                                    .collect();
                                let _ = evt_tx.send(WorkerEvt::Devices(devs));
                            }
                        }
                    }
                    WorkerCmd::RefreshStatus => match client.get_status() {
                        Ok(st) => {
                            let _ = evt_tx.send(WorkerEvt::Status(st, true));
                        }
                        Err(_) => {
                            let st = BridgeStatus {
                                version: APP_VERSION.to_owned(),
                                diagnostics: collect_diagnostics(None),
                                ..BridgeStatus::default()
                            };
                            let _ = evt_tx.send(WorkerEvt::Status(st, false));
                        }
                    },
                    WorkerCmd::RefreshConfig => {
                        if let Ok(cfg) = client.get_config() {
                            let _ = evt_tx.send(WorkerEvt::Config(cfg));
                        }
                    }
                    WorkerCmd::ListDevices(refresh) => match client.list_devices(refresh) {
                        Ok(devs) => {
                            let _ = evt_tx.send(WorkerEvt::Devices(devs));
                        }
                        Err(_) => {
                            let devs = audio_win::wasapi::list_output_devices()
                                .into_iter()
                                .map(Into::into)
                                .collect();
                            let _ = evt_tx.send(WorkerEvt::Devices(devs));
                        }
                    },
                    WorkerCmd::StartService => match client.start_service() {
                        Ok(st) => {
                            let _ = evt_tx.send(WorkerEvt::Status(st, true));
                        }
                        Err(_) => {
                            if let Ok(exe) = std::env::current_exe() {
                                let _ = std::process::Command::new("explorer.exe")
                                    .arg(exe.as_os_str())
                                    .spawn();
                                thread::sleep(Duration::from_millis(1200));
                                match client.start_service() {
                                    Ok(st) => {
                                        let _ = evt_tx.send(WorkerEvt::Status(st, true));
                                        let _ = evt_tx.send(WorkerEvt::Toast(
                                            "已自动拉起后台托盘并启动桥接".to_owned(),
                                        ));
                                    }
                                    Err(e) => {
                                        let _ = evt_tx
                                            .send(WorkerEvt::Toast(format!("启动失败: {e}")));
                                    }
                                }
                            }
                        }
                    },
                    WorkerCmd::StopService => match client.stop_service() {
                        Ok(st) => {
                            let _ = evt_tx.send(WorkerEvt::Status(st, true));
                        }
                        Err(e) => {
                            let _ = evt_tx.send(WorkerEvt::Toast(format!("停止失败: {e}")));
                        }
                    },
                    WorkerCmd::UpdateConfig(patch) => match client.update_config(patch.clone()) {
                        Ok(cfg) => {
                            let _ = evt_tx.send(WorkerEvt::Config(cfg));
                            let _ = evt_tx.send(WorkerEvt::Toast("配置已保存".to_owned()));
                        }
                        Err(_) => {
                            let mut cfg = AppConfig::load_default();
                            cfg.merge_json_value(&patch);
                            let _ = cfg.save_default();
                            let _ = evt_tx.send(WorkerEvt::Config(cfg));
                            let _ = evt_tx.send(WorkerEvt::Toast("已本地保存配置（托盘未运行）".to_owned()));
                        }
                    },
                    WorkerCmd::ApplyPreset(id) => match client.apply_preset(&id) {
                        Ok(cfg) => {
                            let _ = evt_tx.send(WorkerEvt::Config(cfg));
                        }
                        Err(_) => {
                            let mut cfg = AppConfig::load_default();
                            cfg.ime_preset = id;
                            cfg.ime_mode_override = "auto".to_owned();
                            let _ = cfg.save_default();
                            let _ = evt_tx.send(WorkerEvt::Config(cfg));
                        }
                    },
                    WorkerCmd::LearnButton(btn) => {
                        let _ = client.learn_button(btn);
                        if let Ok(st) = client.get_status() {
                            let _ = evt_tx.send(WorkerEvt::Status(st, true));
                        }
                    }
                    WorkerCmd::StartMicTest => {
                        if let Err(e) = client.start_mic_test() {
                            let _ = evt_tx.send(WorkerEvt::Toast(format!("试音失败: {e}")));
                        }
                    }
                    WorkerCmd::TriggerCapture(act) => {
                        if let Err(e) = client.trigger_capture(&act) {
                            let _ = evt_tx.send(WorkerEvt::Toast(format!("触发截图失败: {e}")));
                        }
                    }
                    WorkerCmd::TestAction(action_id) => {
                        if let Err(e) = client.test_action(&action_id) {
                            let _ = evt_tx.send(WorkerEvt::Toast(format!("测试执行失败: {e}")));
                        } else {
                            let _ = evt_tx.send(WorkerEvt::Toast(format!("已测试执行: {action_id}")));
                        }
                    }
                    WorkerCmd::RunOcr(path) => match client.run_ocr(&path) {
                        Ok(res) => {
                            let _ = evt_tx.send(WorkerEvt::LastOcr(Some(res)));
                        }
                        Err(_) => {
                            // Offline fallback if tray daemon isn't running
                            let cfg = AppConfig::load_default();
                            let img_res = image::open(Path::new(&path))
                                .map_err(|e| e.to_string())
                                .and_then(|d| {
                                    let rgba = d.to_rgba8();
                                    let (w, h) = rgba.dimensions();
                                    let store = ModelStore::from_ocr_config(&cfg.ocr);
                                    let mgr = ocr_engine::OcrManager::new(
                                        ocr_engine::OcrEngineMode::parse(&cfg.ocr.engine),
                                        store,
                                        &cfg.ocr.winrt_lang,
                                        Duration::from_secs(cfg.ocr.idle_unload_secs.max(1)),
                                    );
                                    mgr.recognize_rgba(&rgba, w, h).map_err(|e| e.to_string())
                                });
                            match img_res {
                                Ok(ocr) => {
                                    let _ = evt_tx.send(WorkerEvt::LastOcr(Some(LastOcrResult {
                                        timestamp_ms: 0,
                                        mode: "ocr".to_owned(),
                                        source_text: ocr.text,
                                        translated_text: String::new(),
                                        engine_used: ocr.engine_used,
                                        provider_used: String::new(),
                                        image_path: path,
                                        lines: ocr.lines,
                                        qr_codes: Vec::new(),
                                        latex_formula: String::new(),
                                        elapsed_ms: ocr.elapsed_ms,
                                    })));
                                }
                                Err(e) => {
                                    let _ = evt_tx.send(WorkerEvt::OcrError(e));
                                }
                            }
                        }
                    },
                    WorkerCmd::RunTranslate { text, target_lang } => {
                        match client.run_translate(&text, Some("auto"), Some(&target_lang)) {
                            Ok(tr) => {
                                let _ = evt_tx.send(WorkerEvt::TranslateOk {
                                    translated: tr.translated_text,
                                    provider: tr.provider_used,
                                    elapsed_ms: tr.elapsed_ms,
                                });
                            }
                            Err(_) => {
                                let cfg = AppConfig::load_default();
                                let router = translator::TranslatorRouter::from_config(&cfg.translation);
                                let req = translator::TranslateRequest::to_target(&text, &target_lang);
                                match router.translate(&req) {
                                    Ok(tr) => {
                                        let _ = evt_tx.send(WorkerEvt::TranslateOk {
                                            translated: tr.translated_text,
                                            provider: tr.provider_used,
                                            elapsed_ms: tr.elapsed_ms,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = evt_tx.send(WorkerEvt::OcrError(e.to_string()));
                                    }
                                }
                            }
                        }
                    }
                    WorkerCmd::RunFormulaLatex { image_path, text } => {
                        let res = client
                            .run_formula_latex(image_path.as_deref(), &text)
                            .or_else(|_| {
                                let cfg = AppConfig::load_default();
                                let router =
                                    translator::TranslatorRouter::from_config(&cfg.translation);
                                let png_bytes = image_path
                                    .as_deref()
                                    .and_then(|p| std::fs::read(Path::new(p)).ok());
                                router
                                    .recognize_formula_latex(png_bytes.as_deref(), &text)
                                    .map_err(|e| anyhow::anyhow!("{e}"))
                            });
                        match res {
                            Ok(r) => {
                                let _ = evt_tx.send(WorkerEvt::FormulaOk {
                                    latex: r.translated_text,
                                    provider: r.provider_used,
                                });
                            }
                            Err(e) => {
                                let _ = evt_tx.send(WorkerEvt::OcrError(format!(
                                    "公式识别失败: {e}"
                                )));
                            }
                        }
                    }
                    WorkerCmd::PinImageFile(path) => match client.pin_image_file(&path) {
                        Ok(()) => {
                            let _ = evt_tx
                                .send(WorkerEvt::Toast(format!("📌 已置顶本地图片: {path}")));
                        }
                        Err(e) => {
                            let _ = evt_tx.send(WorkerEvt::Toast(format!("置顶图片失败: {e}")));
                        }
                    },
                    WorkerCmd::FetchLastOcr => {
                        if let Ok(last) = client.get_last_ocr_result() {
                            let _ = evt_tx.send(WorkerEvt::LastOcr(last));
                        } else {
                            let local = LastOcrResult::load_from(&LastOcrResult::default_path());
                            let _ = evt_tx.send(WorkerEvt::LastOcr(local));
                        }
                    }
                    WorkerCmd::CheckUpdates => {
                        let res = match client.check_updates() {
                            Ok(r) => Ok(r),
                            Err(e) => {
                                let repo = AppConfig::load_default().updater.github_repo;
                                crate::updater::check_latest_release(&repo)
                                    .map_err(|_| e.to_string())
                            }
                        };
                        let _ = evt_tx.send(WorkerEvt::UpdateChecked(res));
                    }
                    WorkerCmd::ApplyUpdate(url) => match client.apply_update(&url) {
                        Ok(()) => {
                            let _ = evt_tx.send(WorkerEvt::UpdateApplyMsg(
                                "更新包已校验并启动替换，请稍候...".to_owned(),
                            ));
                        }
                        Err(e) => {
                            let _ = evt_tx.send(WorkerEvt::UpdateApplyMsg(format!(
                                "安装更新失败: {e}"
                            )));
                        }
                    },
                    WorkerCmd::RunSetupAction(action) => {
                        let res = match client.run_setup_action(&action) {
                            Ok(st) => {
                                let _ = evt_tx.send(WorkerEvt::Status(st, true));
                                Ok(())
                            }
                            Err(_) => {
                                let local_res = match action.as_str() {
                                    "enable_startup" => crate::diagnostics::set_startup_enabled(true),
                                    "disable_startup" => crate::diagnostics::set_startup_enabled(false),
                                    "create_shortcut" => {
                                        crate::diagnostics::create_desktop_shortcut().map(|_| ())
                                    }
                                    other => crate::diagnostics::run_setup_action_elevated(other),
                                };
                                let st = BridgeStatus {
                                    version: APP_VERSION.to_owned(),
                                    diagnostics: collect_diagnostics(None),
                                    ..BridgeStatus::default()
                                };
                                let _ = evt_tx.send(WorkerEvt::Status(st, false));
                                local_res
                            }
                        };
                        let msg = match res {
                            Ok(()) => format!("已完成操作: {action}"),
                            Err(e) => format!("操作失败: {e}"),
                        };
                        let _ = evt_tx.send(WorkerEvt::SetupMsg(msg));
                    }
                    WorkerCmd::DownloadModels { store, mirror } => {
                        let tx_p = evt_tx.clone();
                        let ctx_p = ctx.clone();
                        let res = store.download_all(mirror, move |prog| {
                            let _ = tx_p.send(WorkerEvt::ModelProgress(prog));
                            ctx_p.request_repaint();
                        });
                        match res {
                            Ok(()) => {
                                let _ = evt_tx.send(WorkerEvt::ModelDone(Ok(
                                    "✓ PP-OCRv4 模型与 ONNX Runtime v1.22.0 下载完成！".to_owned(),
                                )));
                            }
                            Err(e) => {
                                let _ = evt_tx.send(WorkerEvt::ModelDone(Err(e.to_string())));
                            }
                        }
                    }
                }
                ctx.request_repaint();
            }
        });
}

struct SuiteUiApp {
    state: UiState,
}

impl eframe::App for SuiteUiApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.state.drain_events();

        if self.state.last_poll.elapsed() >= Duration::from_millis(650) {
            self.state.last_poll = Instant::now();
            self.state.send_refresh_status();
        }

        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(Duration::from_millis(if self.state.status.voice_active { 45 } else { 300 }));

        // Google Material Design 3 Navigation Rail (84px wide, surface_container_low, 56x32 icon pill)
        egui::Panel::left("left_sidebar")
            .exact_size(84.0)
            .resizable(false)
            .frame(
                egui::Frame::NONE
                    .fill(theme::M3_SURFACE_LOW)
                    .inner_margin(egui::Margin::symmetric(8, 16)),
            )
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    // M3 Rounded-Square Brand FAB (48x48, 16px corner radius)
                    let (logo_rect, _) =
                        ui.allocate_exact_size(egui::vec2(48.0, 48.0), egui::Sense::hover());
                    let lp = ui.painter();
                    lp.rect_filled(
                        logo_rect,
                        egui::CornerRadius::same(16),
                        theme::M3_PRIMARY,
                    );
                    let lc = logo_rect.center();
                    lp.rect_filled(
                        egui::Rect::from_center_size(
                            lc + egui::vec2(-1.0, -3.0),
                            egui::vec2(8.0, 14.0),
                        ),
                        egui::CornerRadius::same(4),
                        egui::Color32::WHITE,
                    );
                    lp.line_segment(
                        [lc + egui::vec2(-1.0, 5.5), lc + egui::vec2(-1.0, 10.5)],
                        egui::Stroke::new(2.0, egui::Color32::WHITE),
                    );
                    lp.line_segment(
                        [lc + egui::vec2(-6.0, 10.5), lc + egui::vec2(4.0, 10.5)],
                        egui::Stroke::new(2.0, egui::Color32::WHITE),
                    );
                    lp.rect_filled(
                        egui::Rect::from_min_size(
                            egui::pos2(logo_rect.right() - 9.0, logo_rect.top() + 9.0),
                            egui::vec2(4.0, 10.0),
                        ),
                        egui::CornerRadius::same(2),
                        egui::Color32::from_rgb(255, 105, 97),
                    );

                    ui.add_space(18.0);

                    for tab in [
                        UiTab::Device,
                        UiTab::Keys,
                        UiTab::Voice,
                        UiTab::OcrTranslate,
                        UiTab::Support,
                    ] {
                        let active = self.state.active_tab == tab;
                        let (rect, resp) =
                            ui.allocate_exact_size(egui::vec2(64.0, 56.0), egui::Sense::click());
                        let hovered = resp.hovered();
                        let p = ui.painter();

                        // Signature M3 Navigation Rail 56x32 Active Icon Pill
                        let pill_rect = egui::Rect::from_center_size(
                            egui::pos2(rect.center().x, rect.top() + 18.0),
                            egui::vec2(56.0, 32.0),
                        );
                        if active {
                            p.rect_filled(
                                pill_rect,
                                egui::CornerRadius::same(16),
                                theme::M3_PRIMARY_CONTAINER,
                            );
                        } else if hovered {
                            p.rect_filled(
                                pill_rect,
                                egui::CornerRadius::same(16),
                                theme::M3_SURFACE_HIGH,
                            );
                        }

                        let icon_fg = if active {
                            theme::M3_ON_PRIMARY_CONTAINER
                        } else if hovered {
                            theme::M3_ON_SURFACE
                        } else {
                            theme::M3_ON_SURFACE_VARIANT
                        };
                        let label_fg = if active {
                            theme::M3_ON_SURFACE
                        } else {
                            theme::M3_ON_SURFACE_VARIANT
                        };

                        let ic = pill_rect.center();
                        match tab {
                            UiTab::Device => {
                                p.rect_stroke(
                                    egui::Rect::from_center_size(ic, egui::vec2(16.0, 11.0)),
                                    egui::CornerRadius::same(2),
                                    egui::Stroke::new(1.8, icon_fg),
                                    egui::StrokeKind::Inside,
                                );
                                p.line_segment(
                                    [ic + egui::vec2(-5.0, 8.5), ic + egui::vec2(5.0, 8.5)],
                                    egui::Stroke::new(1.8, icon_fg),
                                );
                            }
                            UiTab::Keys => {
                                p.rect_stroke(
                                    egui::Rect::from_center_size(ic, egui::vec2(10.0, 18.0)),
                                    egui::CornerRadius::same(4),
                                    egui::Stroke::new(1.8, icon_fg),
                                    egui::StrokeKind::Inside,
                                );
                                p.circle_filled(ic + egui::vec2(0.0, -3.5), 2.0, icon_fg);
                                p.circle_filled(ic + egui::vec2(0.0, 3.0), 1.5, icon_fg);
                            }
                            UiTab::Voice => {
                                p.rect_stroke(
                                    egui::Rect::from_center_size(
                                        ic + egui::vec2(0.0, -2.5),
                                        egui::vec2(7.0, 11.0),
                                    ),
                                    egui::CornerRadius::same(4),
                                    egui::Stroke::new(1.8, icon_fg),
                                    egui::StrokeKind::Inside,
                                );
                                p.line_segment(
                                    [ic + egui::vec2(0.0, 4.0), ic + egui::vec2(0.0, 8.5)],
                                    egui::Stroke::new(1.8, icon_fg),
                                );
                                p.line_segment(
                                    [ic + egui::vec2(-4.5, 8.5), ic + egui::vec2(4.5, 8.5)],
                                    egui::Stroke::new(1.8, icon_fg),
                                );
                            }
                            UiTab::OcrTranslate => {
                                p.rect_stroke(
                                    egui::Rect::from_center_size(ic, egui::vec2(15.0, 13.0)),
                                    egui::CornerRadius::same(3),
                                    egui::Stroke::new(1.8, icon_fg),
                                    egui::StrokeKind::Inside,
                                );
                                p.circle_stroke(ic, 3.0, egui::Stroke::new(1.7, icon_fg));
                            }
                            UiTab::Support => {
                                p.circle_stroke(ic, 7.5, egui::Stroke::new(1.8, icon_fg));
                                p.circle_filled(ic + egui::vec2(0.0, -3.0), 1.2, icon_fg);
                                p.line_segment(
                                    [ic + egui::vec2(0.0, -0.5), ic + egui::vec2(0.0, 4.5)],
                                    egui::Stroke::new(1.8, icon_fg),
                                );
                            }
                        }

                        p.text(
                            egui::pos2(rect.center().x, rect.bottom() - 10.0),
                            egui::Align2::CENTER_CENTER,
                            tab.label(),
                            egui::FontId::proportional(12.0),
                            label_fg,
                        );

                        if resp.clicked() {
                            self.state.active_tab = tab;
                        }
                        ui.add_space(6.0);
                    }

                    // Bottom M3 status pill + version
                    ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("v{APP_VERSION}"))
                                .size(11.0)
                                .color(theme::M3_ON_SURFACE_VARIANT),
                        );
                        ui.add_space(6.0);
                        let (dot_fg, dot_bg, dot_lbl) = if self.state.tray_connected {
                            (theme::STATUS_OK, theme::STATUS_OK_BG, "● 在线")
                        } else {
                            (theme::STATUS_WARN, theme::STATUS_WARN_BG, "○ 独立")
                        };
                        egui::Frame::NONE
                            .fill(dot_bg)
                            .corner_radius(egui::CornerRadius::same(12))
                            .inner_margin(egui::Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.label(RichText::new(dot_lbl).size(11.0).strong().color(dot_fg));
                            });
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(theme::BG_PRIMARY)
                    .inner_margin(egui::Margin::symmetric(20, 16)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| match self.state.active_tab {
                    UiTab::Device => tab_device::show(ui, &mut self.state),
                    UiTab::Keys => tab_keys::show(ui, &mut self.state),
                    UiTab::Voice => crate::ui::tab_voice::show(ui, &mut self.state),
                    UiTab::OcrTranslate => tab_ocr_translate::show(ui, &mut self.state),
                    UiTab::Support => tab_support::show(ui, &mut self.state),
                });

                theme::show_snackbar(ui.ctx(), &self.state.toast_msg);
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // Exit immediately on window close so 100% of eframe/glow/font memory is reclaimed.
        std::process::exit(0);
    }
}

pub(crate) fn load_window_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(APP_PNG_BYTES).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

pub fn run_ui_window(initial_tab: Option<&str>) -> Result<()> {
    ensure_per_monitor_dpi_aware();
    let tab = initial_tab.map(UiTab::parse).unwrap_or(UiTab::Device);

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(UI_WINDOW_TITLE)
        .with_inner_size([1060.0, 720.0])
        .with_min_inner_size([920.0, 620.0]);
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        UI_WINDOW_TITLE,
        options,
        Box::new(move |cc| {
            theme::install_system_cjk_fonts(&cc.egui_ctx);
            theme::apply_theme(&cc.egui_ctx);
            Ok(Box::new(SuiteUiApp {
                state: UiState::new(tab, cc.egui_ctx.clone()),
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe failed: {e}"))?;

    std::process::exit(0);
}
