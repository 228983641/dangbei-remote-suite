use std::fs::{self, File};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use audio_win::keyboard_hook::{F5SwallowHook, set_browser_home_disabled};
use audio_win::net_audio::{
    LanAudioEvent, LanAudioReceiver, LanAudioSender, is_oink_controlling_remote,
};
use audio_win::send_input::{WinHotkeyExecutor, tap_hotkey};
use audio_win::wasapi::{AudioDeviceInfo, VirtualMicSink, list_output_devices};
use audio_win::window_ops::{ActionCallbacks, SuiteAction, execute_action};
use capture_win::{
    CapturedImage, OverlayAction, OverlayCallbacks, OverlayTextLine, PinCallbacks, PinHandle,
    ScreenRect, capture_region, copy_image_rgba, copy_text, read_clipboard_text, render_text_card,
    run_region_gif_recorder, run_scroll_capture, run_selection_overlay_with_callbacks,
    spawn_pin_from_clipboard, spawn_pin_from_file, spawn_pin_window_with_callbacks,
};
use core_proto::config::{APP_VERSION, AppConfig};
use core_proto::hbg_decoder::StreamingHbgDecoder;
use core_proto::ime_profiles::{
    HotkeyMode, IME_CYCLE_ORDER, IME_PRESETS, find_ime_preset,
};
use core_proto::ipc::{Command as EtwCommand, PIPE_NAME_ETW, PipeFrame, PipeMessage};
use core_proto::key_mapper::{KeyMapperEngine, MapperOutput};
use ocr_engine::{OcrLine, QrCodeResult, detect_qr_codes};
use serde::{Deserialize, Serialize};
use translator::{TranslateRequest, TranslatorRouter};
use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow,
};
use windows::core::PCWSTR;

use crate::diagnostics::{DiagnosticsSnapshot, collect_diagnostics};
use crate::ocr_worker::{OcrWorkerClient, run_ocr_for_tray};
use crate::pipe_client::PipeClient;

pub const UI_WINDOW_TITLE: &str = "当贝无线麦与截图套件 · Dangbei Remote Suite";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const MIC_TEST_MAX_SAMPLES: usize = 16_000 * 6; // up to 6 seconds at 16 kHz

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastOcrResult {
    pub timestamp_ms: u64,
    pub mode: String,
    pub source_text: String,
    pub translated_text: String,
    pub engine_used: String,
    pub provider_used: String,
    pub image_path: String,
    pub lines: Vec<OcrLine>,
    pub qr_codes: Vec<QrCodeResult>,
    pub latex_formula: String,
    pub elapsed_ms: u64,
}

impl LastOcrResult {
    pub fn default_path() -> PathBuf {
        AppConfig::default_data_dir().join("last_ocr_result.json")
    }

    pub fn load_from(path: &Path) -> Option<Self> {
        let raw = fs::read_to_string(path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let json = serde_json::to_string_pretty(self)?;
        fs::write(&tmp, json.as_bytes())?;
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BridgeStatus {
    pub version: String,
    pub service_running: bool,
    pub etw_connected: bool,
    pub capturing: bool,
    pub voice_active: bool,
    pub auto_send_after_voice: bool,
    pub current_rms: f32,
    pub voice_frames: u64,
    pub truncated_frames: u64,
    pub key_reports: u64,
    pub active_output_device: String,
    pub last_activity: String,
    pub last_error: String,
    pub learning_button: Option<String>,
    pub mic_test_recording: bool,
    pub mic_test_wav_path: String,
    pub requested_ui_tab: Option<String>,
    pub requested_ui_seq: u64,
    pub diagnostics: DiagnosticsSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioDeviceItem {
    pub id: String,
    pub name: String,
    pub samplerate: u32,
    pub channels: u16,
    pub is_vbcable: bool,
}

impl From<AudioDeviceInfo> for AudioDeviceItem {
    fn from(d: AudioDeviceInfo) -> Self {
        Self {
            id: d.id,
            name: d.name,
            samplerate: d.samplerate,
            channels: d.channels,
            is_vbcable: d.is_vbcable,
        }
    }
}

struct BridgeInner {
    config: AppConfig,
    config_path: PathBuf,
    decoder: StreamingHbgDecoder,
    key_mapper: KeyMapperEngine,
    hotkey_exec: WinHotkeyExecutor,
    voice_active: bool,
    voice_routed_remote: bool,
    f5_held: bool,
    last_voice_frame_at: Option<Instant>,
    session_voice_frames: u64,
    etw_connected: bool,
    capturing: bool,
    voice_frames: u64,
    truncated_frames: u64,
    key_reports: u64,
    current_rms: f32,
    last_activity: String,
    last_error: String,
    mic_test_buf: Option<Vec<i16>>,
    mic_test_started_at: Option<Instant>,
    mic_test_wav_path: String,
    requested_ui_tab: Option<String>,
    requested_ui_seq: u64,
    cached_devices: Vec<AudioDeviceItem>,
}

pub struct HbgBridge {
    inner: Arc<Mutex<BridgeInner>>,
    sink: Arc<VirtualMicSink>,
    hook: Arc<F5SwallowHook>,
    ocr_worker: Arc<OcrWorkerClient>,
    etw_pipe_name: String,
    pipe_client: Mutex<Option<Arc<PipeClient>>>,
    service_desired: Arc<AtomicBool>,
    capture_in_flight: Arc<AtomicBool>,
    pin_windows: Mutex<Vec<PinHandle>>,
    last_ocr: Mutex<Option<LastOcrResult>>,
    tick_stop: Arc<AtomicBool>,
    tick_thread: Mutex<Option<JoinHandle<()>>>,
    reconnect_seq: AtomicU64,
    lan_sender: Mutex<Option<LanAudioSender>>,
    lan_receiver: Mutex<Option<LanAudioReceiver>>,
}

impl HbgBridge {
    pub fn new(etw_pipe_name: Option<&str>) -> Arc<Self> {
        let config_path = AppConfig::default_config_path();
        let legacy_path = AppConfig::default_legacy_config_path();
        let config = AppConfig::load_from_paths(&config_path, legacy_path.as_deref());
        Self::with_config(config, config_path, etw_pipe_name)
    }

    pub fn with_config(
        config: AppConfig,
        config_path: PathBuf,
        etw_pipe_name: Option<&str>,
    ) -> Arc<Self> {
        let (hk, mode) = resolve_ime_hotkey(&config);
        let decoder = StreamingHbgDecoder::new(config.gain_db);
        let key_mapper = KeyMapperEngine::new(
            config.ai_key_mapping_enabled,
            config.button_actions.clone(),
            config.button_double_actions.clone(),
            config.button_long_actions.clone(),
            config.button_codes.clone(),
        );
        let hotkey_exec = WinHotkeyExecutor::new(&hk, mode);
        let sink = Arc::new(VirtualMicSink::new(&config.output_device));
        let hook = Arc::new(F5SwallowHook::new(
            config.swallow_f5,
            config.ai_key_mapping_enabled,
        ));
        let last_ocr = LastOcrResult::load_from(&LastOcrResult::default_path());

        let inner = Arc::new(Mutex::new(BridgeInner {
            config,
            config_path,
            decoder,
            key_mapper,
            hotkey_exec,
            voice_active: false,
            voice_routed_remote: false,
            f5_held: false,
            last_voice_frame_at: None,
            session_voice_frames: 0,
            etw_connected: false,
            capturing: false,
            voice_frames: 0,
            truncated_frames: 0,
            key_reports: 0,
            current_rms: 0.0,
            last_activity: "待机中".to_owned(),
            last_error: String::new(),
            mic_test_buf: None,
            mic_test_started_at: None,
            mic_test_wav_path: AppConfig::default_data_dir()
                .join("last_test.wav")
                .display()
                .to_string(),
            requested_ui_tab: None,
            requested_ui_seq: 0,
            cached_devices: Vec::new(),
        }));

        let bridge = Arc::new(Self {
            inner,
            sink,
            hook,
            ocr_worker: Arc::new(OcrWorkerClient::default()),
            etw_pipe_name: etw_pipe_name.unwrap_or(PIPE_NAME_ETW).to_owned(),
            pipe_client: Mutex::new(None),
            service_desired: Arc::new(AtomicBool::new(false)),
            capture_in_flight: Arc::new(AtomicBool::new(false)),
            pin_windows: Mutex::new(Vec::new()),
            last_ocr: Mutex::new(last_ocr),
            tick_stop: Arc::new(AtomicBool::new(false)),
            tick_thread: Mutex::new(None),
            reconnect_seq: AtomicU64::new(0),
            lan_sender: Mutex::new(None),
            lan_receiver: Mutex::new(None),
        });

        let initial_lan = bridge.config().lan_audio;
        bridge.apply_lan_audio_config(&initial_lan);
        bridge.spawn_tick_loop();
        bridge
    }

    fn apply_lan_audio_config(&self, lan: &core_proto::config::LanAudioConfig) {
        if let Some(rx) = self.lan_receiver.lock().unwrap().take() {
            rx.stop();
        }
        *self.lan_sender.lock().unwrap() = None;

        match lan.mode.trim().to_ascii_lowercase().as_str() {
            "sender" => {
                if !lan.target_host.trim().is_empty() {
                    let sender = LanAudioSender::new(&lan.target_host, lan.port, &lan.token);
                    let ready = sender.is_ready();
                    let target_str = sender
                        .target_addr()
                        .map(|a| a.to_string())
                        .unwrap_or_else(|| format!("{}:{}", lan.target_host, lan.port));
                    *self.lan_sender.lock().unwrap() = Some(sender);
                    let mut st = self.inner.lock().unwrap();
                    if ready {
                        st.last_activity = format!("📡 双机语音发射已开启 -> {target_str}");
                    } else {
                        st.last_error = format!("双机发射目标地址无效：{target_str}");
                    }
                }
            }
            "receiver" => {
                let _ = self.sink.start();
                let sink = Arc::clone(&self.sink);
                let inner = Arc::clone(&self.inner);
                match LanAudioReceiver::start(lan.port, &lan.token, move |ev| match ev {
                    LanAudioEvent::VoiceStart => {
                        if let Ok(mut st) = inner.lock() {
                            st.last_voice_frame_at = Some(Instant::now());
                            if !st.voice_active {
                                st.voice_active = true;
                                st.voice_routed_remote = false;
                                st.session_voice_frames = 0;
                                st.hotkey_exec.on_voice_start();
                                st.last_activity = "📡 远程语音输入中（电脑 B）...".to_owned();
                            }
                        }
                    }
                    LanAudioEvent::Pcm { pcm, rms } => {
                        sink.push_pcm_16k(&pcm);
                        if let Ok(mut st) = inner.lock() {
                            st.voice_frames = st.voice_frames.saturating_add(1);
                            st.session_voice_frames = st.session_voice_frames.saturating_add(1);
                            st.current_rms = rms;
                            st.last_voice_frame_at = Some(Instant::now());
                        }
                    }
                    LanAudioEvent::VoiceStop { auto_send } => {
                        let mut stopped = false;
                        if let Ok(mut st) = inner.lock() {
                            if st.voice_active {
                                st.voice_active = false;
                                st.session_voice_frames = 0;
                                st.current_rms = 0.0;
                                st.hotkey_exec.on_voice_stop();
                                st.last_activity = "📡 远程语音输入结束".to_owned();
                                stopped = true;
                            }
                        }
                        if stopped && auto_send {
                            let _ = thread::Builder::new()
                                .name("DangbeiRemoteAutoSend".to_owned())
                                .spawn(|| {
                                    thread::sleep(Duration::from_millis(650));
                                    tap_hotkey("enter");
                                });
                        }
                    }
                }) {
                    Ok(rx) => {
                        let bound = rx
                            .bound_addr()
                            .map(|a| a.to_string())
                            .unwrap_or_else(|| format!("0.0.0.0:{}", lan.port));
                        *self.lan_receiver.lock().unwrap() = Some(rx);
                        let mut st = self.inner.lock().unwrap();
                        st.last_error.clear();
                        st.last_activity = format!("📡 双机语音接收就绪，监听 UDP {bound}");
                    }
                    Err(e) => {
                        let mut st = self.inner.lock().unwrap();
                        st.last_error = format!("双机语音接收端口 {} 绑定失败: {e}", lan.port);
                    }
                }
            }
            _ => {}
        }
    }

    fn spawn_tick_loop(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let stop = Arc::clone(&self.tick_stop);
        let jh = thread::Builder::new()
            .name("DangbeiBridgeTick".to_owned())
            .spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let Some(bridge) = weak.upgrade() else {
                        break;
                    };
                    let fast = bridge.tick_once();
                    drop(bridge);
                    thread::sleep(Duration::from_millis(if fast { 20 } else { 150 }));
                }
            })
            .expect("spawn DangbeiBridgeTick");
        *self.tick_thread.lock().unwrap() = Some(jh);
    }

    fn tick_once(self: &Arc<Self>) -> bool {
        let now_ms = monotonic_ms();
        let mut actions_to_run: Vec<String> = Vec::new();
        let mut should_stop_voice = false;
        let mut stopped_was_remote = false;
        let mut auto_send = false;
        let mut finalize_wav: Option<(PathBuf, Vec<i16>)> = None;
        let mut fast = false;

        {
            let mut st = self.inner.lock().unwrap();
            let outputs = st.key_mapper.tick(now_ms);
            if st.key_mapper.next_deadline_ms().is_some() {
                fast = true;
            }
            for out in outputs {
                if let MapperOutput::ExecuteAction(act) = out {
                    actions_to_run.push(act);
                }
            }

            if st.voice_active {
                fast = true;
                let timeout = Duration::from_millis(st.config.voice_stop_timeout_ms.max(80));
                if !st.f5_held {
                    if let Some(last) = st.last_voice_frame_at {
                        if last.elapsed() >= timeout {
                            let session_frames = st.session_voice_frames;
                            let in_mic_test = st.mic_test_started_at.is_some();
                            stopped_was_remote = st.voice_routed_remote;
                            st.voice_active = false;
                            st.voice_routed_remote = false;
                            st.session_voice_frames = 0;
                            st.current_rms = 0.0;
                            st.decoder.reset();
                            should_stop_voice = true;
                            auto_send = st.config.auto_send_after_voice
                                && !in_mic_test
                                && session_frames >= 15;
                        }
                    }
                }
            }

            if let Some(started) = st.mic_test_started_at {
                fast = true;
                let timed_out = started.elapsed() >= Duration::from_secs(5);
                let full = st
                    .mic_test_buf
                    .as_ref()
                    .map(|b| b.len() >= MIC_TEST_MAX_SAMPLES)
                    .unwrap_or(false);
                if timed_out || full {
                    st.mic_test_started_at = None;
                    if let Some(buf) = st.mic_test_buf.take() {
                        finalize_wav = Some((PathBuf::from(&st.mic_test_wav_path), buf));
                    }
                }
            }
        }

        if should_stop_voice {
            if stopped_was_remote {
                if let Ok(guard) = self.lan_sender.lock()
                    && let Some(ref sender) = *guard
                {
                    sender.send_voice_stop(auto_send);
                }
                let mut st = self.inner.lock().unwrap();
                st.last_activity = "📡 远端语音输入结束（电脑 B）".to_owned();
            } else {
                let mut st = self.inner.lock().unwrap();
                st.hotkey_exec.on_voice_stop();
                st.last_activity = "语音输入结束".to_owned();
                drop(st);
                if auto_send {
                    // Wait briefly on a background thread for IME to commit recognized text before Enter,
                    // matching the Python reference (650 ms) without blocking DangbeiBridgeTick.
                    let _ = thread::Builder::new()
                        .name("DangbeiAutoSend".to_owned())
                        .spawn(|| {
                            thread::sleep(Duration::from_millis(650));
                            tap_hotkey("enter");
                        });
                }
            }
        }

        if let Some((path, samples)) = finalize_wav {
            if let Err(e) = write_wav_16k_mono(&path, &samples) {
                let mut st = self.inner.lock().unwrap();
                st.last_error = format!("写入测试录音失败: {e}");
            } else {
                let mut st = self.inner.lock().unwrap();
                st.last_activity = format!("试音完成 ({} 采样点)", samples.len());
            }
        }

        for act in actions_to_run {
            self.dispatch_action(&act);
        }

        fast
    }

    pub fn config(&self) -> AppConfig {
        self.inner.lock().unwrap().config.clone()
    }

    pub fn update_config_patch(&self, patch: &serde_json::Value) -> Result<AppConfig> {
        let updated = {
            let mut st = self.inner.lock().unwrap();
            st.config.merge_json_value(patch);
            let cfg = st.config.clone();
            cfg.save_atomic(&st.config_path)?;

            st.decoder.set_gain_db(cfg.gain_db);
            let (hk, mode) = resolve_ime_hotkey(&cfg);
            st.hotkey_exec.configure(&hk, mode);

            st.key_mapper.ai_key_mapping_enabled = cfg.ai_key_mapping_enabled;
            st.key_mapper.button_actions = cfg.button_actions.clone();
            st.key_mapper.button_double_actions = cfg.button_double_actions.clone();
            st.key_mapper.button_long_actions = cfg.button_long_actions.clone();
            st.key_mapper.button_codes = cfg.button_codes.clone();

            self.sink.set_device_name(&cfg.output_device);
            self.hook.set_swallow_f5(cfg.swallow_f5);
            self.hook
                .set_ai_key_mapping_enabled(cfg.ai_key_mapping_enabled);
            let _ = set_browser_home_disabled(cfg.ai_key_mapping_enabled);

            cfg
        };
        self.apply_lan_audio_config(&updated.lan_audio);
        Ok(updated)
    }

    pub fn apply_preset(&self, preset_id: &str) -> Result<AppConfig> {
        let Some(p) = find_ime_preset(preset_id) else {
            bail!("unknown IME preset: {preset_id}");
        };
        let patch = serde_json::json!({
            "ime_preset": p.id,
            "ime_mode_override": "auto",
        });
        self.update_config_patch(&patch)
    }

    pub fn list_devices(&self, refresh: bool) -> Vec<AudioDeviceItem> {
        if !refresh {
            let cached = self.inner.lock().unwrap().cached_devices.clone();
            if !cached.is_empty() {
                return cached;
            }
        }
        let items: Vec<AudioDeviceItem> =
            list_output_devices().into_iter().map(Into::into).collect();
        self.inner.lock().unwrap().cached_devices = items.clone();
        items
    }

    pub fn start_learn_button(&self, button_id: Option<String>) -> Option<String> {
        let mut st = self.inner.lock().unwrap();
        st.key_mapper
            .start_learn_button(button_id)
            .map(ToOwned::to_owned)
    }

    pub fn start_mic_test(&self) -> Result<String> {
        let mut st = self.inner.lock().unwrap();
        st.mic_test_buf = Some(Vec::with_capacity(16_000 * 3));
        st.mic_test_started_at = Some(Instant::now());
        st.last_activity = "试音录音中（请按住遥控器语音键说话，最多 5 秒）".to_owned();
        Ok(st.mic_test_wav_path.clone())
    }

    pub fn test_wav_path(&self) -> PathBuf {
        PathBuf::from(&self.inner.lock().unwrap().mic_test_wav_path)
    }

    pub fn last_ocr_result(&self) -> Option<LastOcrResult> {
        self.last_ocr.lock().unwrap().clone()
    }

    pub fn status(&self) -> BridgeStatus {
        let (
            voice_active,
            auto_send,
            etw_connected,
            capturing,
            voice_frames,
            truncated_frames,
            key_reports,
            current_rms,
            last_activity,
            last_error,
            learning_button,
            mic_test_recording,
            mic_test_wav_path,
            requested_ui_tab,
            requested_ui_seq,
        ) = {
            let st = self.inner.lock().unwrap();
            (
                st.voice_active,
                st.config.auto_send_after_voice,
                st.etw_connected,
                st.capturing,
                st.voice_frames,
                st.truncated_frames,
                st.key_reports,
                st.current_rms,
                st.last_activity.clone(),
                st.last_error.clone(),
                st.key_mapper.learning_button_id().map(ToOwned::to_owned),
                st.mic_test_started_at.is_some(),
                st.mic_test_wav_path.clone(),
                st.requested_ui_tab.clone(),
                st.requested_ui_seq,
            )
        };

        let active_output_device = self
            .sink
            .active_device_info()
            .map(|d| d.name)
            .unwrap_or_default();

        let diagnostics = collect_diagnostics(Some(&self.etw_pipe_name));

        BridgeStatus {
            version: APP_VERSION.to_owned(),
            service_running: self.service_desired.load(Ordering::Acquire),
            etw_connected,
            capturing,
            voice_active,
            auto_send_after_voice: auto_send,
            current_rms,
            voice_frames,
            truncated_frames,
            key_reports,
            active_output_device,
            last_activity,
            last_error,
            learning_button,
            mic_test_recording,
            mic_test_wav_path,
            requested_ui_tab,
            requested_ui_seq,
            diagnostics,
        }
    }

    pub fn is_service_running(&self) -> bool {
        self.service_desired.load(Ordering::Acquire)
    }

    pub fn start_service(self: &Arc<Self>) -> Result<()> {
        self.service_desired.store(true, Ordering::Release);
        let cfg = self.config();
        let _ = set_browser_home_disabled(cfg.ai_key_mapping_enabled);

        let weak_down = Arc::downgrade(self);
        let on_f5_down: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(b) = weak_down.upgrade() {
                let has_sender = b
                    .lan_sender
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|s| s.is_ready()))
                    .unwrap_or(false);
                let mut send_remote_start = false;
                {
                    let mut st = b.inner.lock().unwrap();
                    st.f5_held = true;
                    st.last_voice_frame_at = Some(Instant::now());
                    if !st.voice_active {
                        let in_mic_test = st.mic_test_started_at.is_some();
                        let route_remote =
                            !in_mic_test && has_sender && is_oink_controlling_remote();
                        st.voice_active = true;
                        st.voice_routed_remote = route_remote;
                        st.session_voice_frames = 0;
                        st.decoder.reset();
                        if !in_mic_test {
                            if route_remote {
                                send_remote_start = true;
                                st.last_activity = "📡 语音键按下 -> 正在输入到电脑 B...".to_owned();
                            } else {
                                st.hotkey_exec.on_voice_start();
                                st.last_activity = "语音键按下，正在语音输入...".to_owned();
                            }
                        }
                    }
                }
                if send_remote_start
                    && let Ok(guard) = b.lan_sender.lock()
                    && let Some(ref sender) = *guard
                {
                    sender.send_voice_start();
                }
            }
        });

        let weak_up = Arc::downgrade(self);
        let on_f5_up: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            if let Some(b) = weak_up.upgrade() {
                let mut st = b.inner.lock().unwrap();
                st.f5_held = false;
                st.last_voice_frame_at = Some(Instant::now());
            }
        });

        let _ = self.hook.start(Some(on_f5_down), Some(on_f5_up));
        let _ = self.sink.start();
        self.apply_lan_audio_config(&cfg.lan_audio);

        if cfg.lan_audio.mode.eq_ignore_ascii_case("receiver") {
            // Receiver PC does not need Bluetooth ETW admin helper; UDP audio relay is already live.
            return Ok(());
        }

        self.connect_etw_pipe_internal()
    }

    fn connect_etw_pipe_internal(self: &Arc<Self>) -> Result<()> {
        if let Some(existing) = self.pipe_client.lock().unwrap().take() {
            existing.close();
        }

        let client = match PipeClient::connect(Some(&self.etw_pipe_name), Duration::from_secs(2)) {
            Ok(c) => Arc::new(c),
            Err(e) => {
                let mut st = self.inner.lock().unwrap();
                st.etw_connected = false;
                st.capturing = false;
                st.last_error = format!("未能连接 ETW 辅助进程 ({e})，请在「引导与支持」中开启 ETW 任务");
                return Err(e);
            }
        };

        {
            let mut st = self.inner.lock().unwrap();
            st.etw_connected = true;
            st.last_error.clear();
            st.last_activity = "已连接 ETW 蓝牙监控服务".to_owned();
        }

        let weak_frame = Arc::downgrade(self);
        let weak_disc = Arc::downgrade(self);
        client.start_reader(
            move |frame| {
                if let Some(b) = weak_frame.upgrade() {
                    b.handle_etw_frame(frame);
                }
            },
            move |reason| {
                if let Some(b) = weak_disc.upgrade() {
                    b.handle_etw_disconnect(reason);
                }
            },
        )?;

        client.send_command(EtwCommand::StartCapture)?;
        *self.pipe_client.lock().unwrap() = Some(client);
        Ok(())
    }

    pub fn stop_service(&self) {
        self.service_desired.store(false, Ordering::Release);
        if let Some(client) = self.pipe_client.lock().unwrap().take() {
            let _ = client.send_command(EtwCommand::StopCapture);
            client.close();
        }
        self.hook.stop();
        self.sink.stop();
        let mut st = self.inner.lock().unwrap();
        st.etw_connected = false;
        st.capturing = false;
        st.voice_active = false;
        st.f5_held = false;
        st.current_rms = 0.0;
        st.hotkey_exec.on_voice_stop();
        st.decoder.reset();
        st.last_activity = "服务已停止".to_owned();
    }

    fn handle_etw_disconnect(self: &Arc<Self>, reason: Option<String>) {
        {
            let mut st = self.inner.lock().unwrap();
            st.etw_connected = false;
            st.capturing = false;
            if let Some(r) = reason {
                st.last_error = r;
            }
        }
        if self.service_desired.load(Ordering::Acquire) {
            let seq = self.reconnect_seq.fetch_add(1, Ordering::AcqRel) + 1;
            let weak = Arc::downgrade(self);
            let _ = thread::Builder::new()
                .name("DangbeiEtwReconnect".to_owned())
                .spawn(move || {
                    let mut delay = 500u64;
                    while let Some(b) = weak.upgrade() {
                        if !b.service_desired.load(Ordering::Acquire)
                            || b.reconnect_seq.load(Ordering::Acquire) != seq
                        {
                            break;
                        }
                        if b.connect_etw_pipe_internal().is_ok() {
                            break;
                        }
                        thread::sleep(Duration::from_millis(delay));
                        delay = (delay * 2).min(5000);
                    }
                });
        }
    }

    #[cfg(test)]
    pub(crate) fn inject_etw_frame_for_test(self: &Arc<Self>, frame: PipeFrame) {
        self.handle_etw_frame(frame);
    }

    fn handle_etw_frame(self: &Arc<Self>, frame: PipeFrame) {
        let now_ms = monotonic_ms();
        match frame.msg {
            PipeMessage::Voice60(bytes) => {
                let has_sender = self
                    .lan_sender
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|s| s.is_ready()))
                    .unwrap_or(false);
                let mut send_remote_start = false;
                let (pcm, rms, in_mic_test) = {
                    let mut st = self.inner.lock().unwrap();
                    let in_mic_test = st.mic_test_started_at.is_some();
                    if !st.voice_active {
                        let route_remote =
                            !in_mic_test && has_sender && is_oink_controlling_remote();
                        st.voice_active = true;
                        st.voice_routed_remote = route_remote;
                        st.session_voice_frames = 0;
                        st.decoder.reset();
                        if !in_mic_test {
                            if route_remote {
                                send_remote_start = true;
                                st.last_activity = "📡 正在语音输入到电脑 B...".to_owned();
                            } else {
                                st.hotkey_exec.on_voice_start();
                                st.last_activity = "🎙️ 正在语音输入...".to_owned();
                            }
                        }
                    }
                    st.last_voice_frame_at = Some(Instant::now());
                    st.voice_frames = st.voice_frames.saturating_add(1);
                    st.session_voice_frames = st.session_voice_frames.saturating_add(1);
                    let (pcm, rms) = st.decoder.decode_frame60(&bytes);
                    st.current_rms = rms;
                    if let Some(ref mut buf) = st.mic_test_buf {
                        if buf.len() < MIC_TEST_MAX_SAMPLES {
                            let take = (MIC_TEST_MAX_SAMPLES - buf.len()).min(pcm.len());
                            buf.extend_from_slice(&pcm[..take]);
                        }
                    }
                    (pcm, rms, in_mic_test)
                };
                let _ = rms;
                if send_remote_start
                    && let Ok(guard) = self.lan_sender.lock()
                    && let Some(ref sender) = *guard
                {
                    sender.send_voice_start();
                }
                if !in_mic_test {
                    self.sink.push_pcm_16k(&pcm);
                    if let Ok(guard) = self.lan_sender.lock()
                        && let Some(ref sender) = *guard
                    {
                        sender.send_pcm_16k(&pcm);
                    }
                }
            }
            PipeMessage::Key8(rep) => {
                let mut learned_cfg: Option<(AppConfig, PathBuf)> = None;
                let mut actions = Vec::new();
                {
                    let mut st = self.inner.lock().unwrap();
                    st.key_reports = st.key_reports.saturating_add(1);
                    let outs = st.key_mapper.on_key_report(&rep, now_ms);
                    for o in outs {
                        match o {
                            MapperOutput::ExecuteAction(a) => actions.push(a),
                            MapperOutput::LearnedButton {
                                button_id,
                                code,
                                name,
                            } => {
                                st.config.button_codes.insert(button_id, code.clone());
                                st.last_activity = format!("学习绑定：{name} -> {code}");
                                learned_cfg = Some((st.config.clone(), st.config_path.clone()));
                            }
                            MapperOutput::KeyActivity { name, .. } => {
                                st.last_activity = format!("按键：{name}");
                            }
                        }
                    }
                }
                if let Some((cfg, path)) = learned_cfg {
                    let _ = cfg.save_atomic(&path);
                }
                for act in actions {
                    self.dispatch_action(&act);
                }
            }
            PipeMessage::Consumer6(rep) => {
                let mut learned_cfg: Option<(AppConfig, PathBuf)> = None;
                let mut actions = Vec::new();
                {
                    let mut st = self.inner.lock().unwrap();
                    st.key_reports = st.key_reports.saturating_add(1);
                    let outs = st.key_mapper.on_consumer_report(&rep, now_ms);
                    for o in outs {
                        match o {
                            MapperOutput::ExecuteAction(a) => actions.push(a),
                            MapperOutput::LearnedButton {
                                button_id,
                                code,
                                name,
                            } => {
                                st.config.button_codes.insert(button_id, code.clone());
                                st.last_activity = format!("学习绑定：{name} -> {code}");
                                learned_cfg = Some((st.config.clone(), st.config_path.clone()));
                            }
                            MapperOutput::KeyActivity { name, .. } => {
                                st.last_activity = format!("按键：{name}");
                            }
                        }
                    }
                }
                if let Some((cfg, path)) = learned_cfg {
                    let _ = cfg.save_atomic(&path);
                }
                for act in actions {
                    self.dispatch_action(&act);
                }
            }
            PipeMessage::RawNotify { handle, payload } => {
                let mut learned_cfg: Option<(AppConfig, PathBuf)> = None;
                let mut actions = Vec::new();
                {
                    let mut st = self.inner.lock().unwrap();
                    st.key_reports = st.key_reports.saturating_add(1);
                    let outs = st.key_mapper.on_raw_notify(handle, &payload, now_ms);
                    for o in outs {
                        match o {
                            MapperOutput::ExecuteAction(a) => actions.push(a),
                            MapperOutput::LearnedButton {
                                button_id,
                                code,
                                name,
                            } => {
                                st.config.button_codes.insert(button_id, code.clone());
                                st.last_activity = format!("学习绑定：{name} -> {code}");
                                learned_cfg = Some((st.config.clone(), st.config_path.clone()));
                            }
                            MapperOutput::KeyActivity { name, .. } => {
                                st.last_activity = format!("按键：{name}");
                            }
                        }
                    }
                }
                if let Some((cfg, path)) = learned_cfg {
                    let _ = cfg.save_atomic(&path);
                }
                for act in actions {
                    self.dispatch_action(&act);
                }
            }
            PipeMessage::TruncatedWarning => {
                let mut st = self.inner.lock().unwrap();
                st.truncated_frames = st.truncated_frames.saturating_add(1);
                st.last_error = "警告：检测到 60B 蓝牙语音帧被截断，请检查 EtwLogSensitiveData=1 并重启电脑"
                    .to_owned();
            }
            PipeMessage::HeartbeatStats(stats) => {
                let mut st = self.inner.lock().unwrap();
                st.voice_frames = stats.voice_frames;
                st.truncated_frames = stats.truncated_frames;
                st.key_reports = stats.key_reports;
                st.capturing = stats.capturing;
            }
            PipeMessage::CommandAck(ack) => {
                let mut st = self.inner.lock().unwrap();
                if ack.cmd == EtwCommand::StartCapture {
                    st.capturing = ack.ok;
                } else if ack.cmd == EtwCommand::StopCapture && ack.ok {
                    st.capturing = false;
                }
                if !ack.ok {
                    st.last_error = format!("ETW 指令失败 ({}): {}", ack.win32_err, ack.message);
                }
            }
            PipeMessage::Command(_) => {}
        }
    }

    pub fn dispatch_action(self: &Arc<Self>, action_id: &str) {
        let weak_ime = Arc::downgrade(self);
        let weak_auto = Arc::downgrade(self);
        let weak_notify = Arc::downgrade(self);
        let weak_suite = Arc::downgrade(self);

        let callbacks = ActionCallbacks {
            on_switch_ime: Some(Box::new(move || {
                if let Some(b) = weak_ime.upgrade() {
                    b.cycle_ime_preset();
                }
            })),
            on_toggle_auto_send: Some(Box::new(move || {
                if let Some(b) = weak_auto.upgrade() {
                    let cur = b.config().auto_send_after_voice;
                    let _ = b.update_config_patch(&serde_json::json!({
                        "auto_send_after_voice": !cur
                    }));
                    b.inner.lock().unwrap().last_activity = if !cur {
                        "⚡ 已开启「松手自动发送」".to_owned()
                    } else {
                        "已关闭「松手自动发送」".to_owned()
                    };
                }
            })),
            on_notify: Some(Box::new(move |msg| {
                if let Some(b) = weak_notify.upgrade() {
                    b.inner.lock().unwrap().last_activity = msg.to_owned();
                }
            })),
            on_suite_action: Some(Box::new(move |act| {
                if let Some(b) = weak_suite.upgrade() {
                    b.trigger_suite_action(act);
                }
            })),
        };

        execute_action(action_id, &callbacks);
    }

    fn cycle_ime_preset(&self) {
        let cur = self.config().ime_preset;
        let idx = IME_CYCLE_ORDER
            .iter()
            .position(|&id| id == cur)
            .map(|i| (i + 1) % IME_CYCLE_ORDER.len())
            .unwrap_or(0);
        let next = IME_CYCLE_ORDER[idx];
        if let Ok(_) = self.apply_preset(next) {
            let name = IME_PRESETS
                .iter()
                .find(|p| p.id == next)
                .map(|p| p.name)
                .unwrap_or(next);
            self.inner.lock().unwrap().last_activity = format!("🔄 已切换输入法：{name}");
        }
    }

    fn pin_callbacks(self: &Arc<Self>) -> PinCallbacks {
        let weak_ocr = Arc::downgrade(self);
        let weak_tr = Arc::downgrade(self);
        let weak_save = Arc::downgrade(self);
        PinCallbacks {
            on_ocr: Some(Arc::new(move |img| {
                if let Some(b) = weak_ocr.upgrade() {
                    thread::spawn(move || {
                        let _ = b.finish_ocr_or_translate(img, false, true);
                    });
                }
            })),
            on_translate: Some(Arc::new(move |img| {
                if let Some(b) = weak_tr.upgrade() {
                    thread::spawn(move || {
                        let _ = b.finish_ocr_or_translate(img, true, true);
                    });
                }
            })),
            on_save: Some(Arc::new(move |img| {
                if let Some(b) = weak_save.upgrade() {
                    let dir = b.config().capture.save_dir;
                    if let Ok(path) = save_capture_png(&img, &dir) {
                        b.inner.lock().unwrap().last_activity =
                            format!("💾 已保存贴图：{}", path.display());
                    }
                }
            })),
        }
    }

    fn persist_last_region(&self, rect: ScreenRect) {
        let arr = [rect.left, rect.top, rect.right, rect.bottom];
        let _ = self.update_config_patch(&serde_json::json!({
            "capture": { "last_region": arr }
        }));
    }

    pub fn pin_local_image_file(self: &Arc<Self>, path: &Path) -> Result<()> {
        let handle = spawn_pin_from_file(path, self.pin_callbacks())?;
        let mut pins = self.pin_windows.lock().unwrap();
        pins.retain(|p| p.is_open());
        pins.push(handle);
        self.inner.lock().unwrap().last_activity =
            format!("📌 已置顶本地图片：{}", path.display());
        Ok(())
    }

    pub fn pin_text_card(self: &Arc<Self>, text: &str) -> Result<()> {
        let card = render_text_card(text)?;
        let handle = spawn_pin_window_with_callbacks(card, self.pin_callbacks())?;
        let mut pins = self.pin_windows.lock().unwrap();
        pins.retain(|p| p.is_open());
        pins.push(handle);
        self.inner.lock().unwrap().last_activity = "📌 已置顶文本卡片".to_owned();
        Ok(())
    }

    pub fn trigger_suite_action(self: &Arc<Self>, action: SuiteAction) {
        if self
            .capture_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }

        let this = Arc::clone(self);
        let _ = thread::Builder::new()
            .name("DangbeiCapturePipeline".to_owned())
            .spawn(move || {
                let res = this.run_capture_pipeline(action);
                if let Err(e) = res {
                    this.inner.lock().unwrap().last_error = format!("截图流程失败: {e}");
                }
                this.capture_in_flight.store(false, Ordering::Release);
                trim_working_set();
            });
    }

    fn run_capture_pipeline(self: &Arc<Self>, action: SuiteAction) -> Result<()> {
        let cfg = self.config();

        // A1: Repeat Last Region without opening overlay
        if action == SuiteAction::ScreenshotRepeatLast {
            if let Some([l, t, r, b]) = cfg.capture.last_region {
                let rect = ScreenRect::new(l, t, r, b).normalized();
                if rect.width() >= 2 && rect.height() >= 2 {
                    let img = capture_region(rect)?;
                    copy_image_rgba(&img)?;
                    if !cfg.capture.save_dir.trim().is_empty() {
                        let _ = save_capture_png(&img, &cfg.capture.save_dir);
                    }
                    self.inner.lock().unwrap().last_activity =
                        format!("🔁 已重复截取上次区域 ({}x{})", img.width, img.height);
                    return Ok(());
                }
            }
        }

        // C3: Pin directly from Windows clipboard
        if action == SuiteAction::PinClipboard {
            let handle = spawn_pin_from_clipboard(self.pin_callbacks())?;
            let mut pins = self.pin_windows.lock().unwrap();
            pins.retain(|p| p.is_open());
            pins.push(handle);
            self.inner.lock().unwrap().last_activity = "📋 已将剪贴板图片置顶贴图".to_owned();
            return Ok(());
        }

        // D3: Global Selection Translate (划词翻译)
        if action == SuiteAction::SelectionTranslate {
            return self.run_selection_translate();
        }

        // A2: Delayed Capture (3s / 5s countdown)
        if action == SuiteAction::ScreenshotDelayed {
            let secs = cfg.capture.delayed_secs.clamp(1, 15);
            for rem in (1..=secs).rev() {
                self.inner.lock().unwrap().last_activity = format!("⏱️ 延时截图倒计时 {rem} 秒...");
                thread::sleep(Duration::from_secs(1));
            }
        }

        let overlay_callbacks = {
            let ocr_cfg = cfg.ocr.clone();
            let tr_cfg = cfg.translation.clone();
            let ocr_worker = Arc::clone(&self.ocr_worker);
            OverlayCallbacks {
                on_ocr: Some(Arc::new(move |img: &CapturedImage| {
                    let res = run_ocr_for_tray(img, &ocr_cfg, &ocr_worker)
                        .map_err(|e| e.to_string())?;
                    Ok(res
                        .lines
                        .into_iter()
                        .map(|l| OverlayTextLine {
                            text: l.text,
                            bbox: l.bbox,
                        })
                        .collect())
                })),
                on_translate: Some(Arc::new(move |lines: &[String]| {
                    if lines.is_empty() {
                        return Ok(Vec::new());
                    }
                    let router = TranslatorRouter::from_config(&tr_cfg);
                    let joined = lines.join("\n");
                    let req = TranslateRequest::to_target(&joined, &tr_cfg.target_lang);
                    let tr = router.translate(&req).map_err(|e| e.to_string())?;
                    let split: Vec<String> = tr
                        .translated_text
                        .lines()
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if split.len() == lines.len() {
                        return Ok(split);
                    }
                    // Fallback: translate each line individually if line count changed (up to 16 lines)
                    if lines.len() <= 16 {
                        let mut out = Vec::with_capacity(lines.len());
                        for line in lines {
                            let r = TranslateRequest::to_target(line, &tr_cfg.target_lang);
                            match router.translate(&r) {
                                Ok(t) if !t.translated_text.trim().is_empty() => {
                                    out.push(t.translated_text.trim().to_owned());
                                }
                                _ => out.push(line.clone()),
                            }
                        }
                        return Ok(out);
                    }
                    let mut out = split;
                    out.resize(lines.len(), String::new());
                    Ok(out)
                })),
            }
        };

        let Some(overlay_res) =
            run_selection_overlay_with_callbacks(cfg.capture.auto_snap_windows, overlay_callbacks)?
        else {
            return Ok(());
        };
        self.persist_last_region(overlay_res.region);

        // A3: Scrolling Long Screenshot (triggered via hotkey/menu OR toolbar "长截图" button)
        if action == SuiteAction::ScreenshotScroll
            || overlay_res.action == OverlayAction::ScrollCapture
        {
            self.inner.lock().unwrap().last_activity =
                "📜 正在自动滚动拼接长截图（按 Esc 可提前结束）...".to_owned();
            let stitched = run_scroll_capture(overlay_res.region, 24, 320)?;
            copy_image_rgba(&stitched)?;
            let saved = save_capture_png(&stitched, &cfg.capture.save_dir)?;
            let handle = spawn_pin_window_with_callbacks(stitched, self.pin_callbacks())?;
            let mut pins = self.pin_windows.lock().unwrap();
            pins.retain(|p| p.is_open());
            pins.push(handle);
            self.inner.lock().unwrap().last_activity =
                format!("📜 滚动长截图已完成并置顶：{}", saved.display());
            return Ok(());
        }

        // E1: Pure-Rust Region GIF Recording (triggered via hotkey/menu OR toolbar "录GIF" button)
        if action == SuiteAction::RecordGif || overlay_res.action == OverlayAction::RecordGif {
            let gif_path = build_capture_path(&cfg.capture.save_dir, "dangbei_rec", "gif")?;
            self.inner.lock().unwrap().last_activity =
                "🎞️ 正在录制区域 GIF（点击 Stop & Save 或按 Enter/F9 停止）...".to_owned();
            if let Some(saved) =
                run_region_gif_recorder(overlay_res.region, cfg.capture.gif_fps, 30, &gif_path)?
            {
                let p_str = saved.display().to_string();
                let _ = copy_text(&p_str);
                self.inner.lock().unwrap().last_activity = format!("🎞️ GIF 已保存并复制路径：{p_str}");
            } else {
                self.inner.lock().unwrap().last_activity = "已取消 GIF 录屏".to_owned();
            }
            return Ok(());
        }

        let chosen_action = match (action, overlay_res.action) {
            (SuiteAction::ScreenshotOcr, OverlayAction::Copy) => OverlayAction::Ocr,
            (SuiteAction::ScreenshotTranslate, OverlayAction::Copy) => OverlayAction::Translate,
            (SuiteAction::PinCapture, OverlayAction::Copy) => OverlayAction::Pin,
            (_, act) => act,
        };

        match chosen_action {
            OverlayAction::Cancel | OverlayAction::ScrollCapture | OverlayAction::RecordGif => {}
            OverlayAction::Copy => {
                copy_image_rgba(&overlay_res.image)?;
                if !cfg.capture.save_dir.trim().is_empty() {
                    let _ = save_capture_png(&overlay_res.image, &cfg.capture.save_dir);
                }
                for extra in &overlay_res.extra_images {
                    let _ = save_capture_png(extra, &cfg.capture.save_dir);
                }
                let extra_cnt = overlay_res.extra_images.len();
                self.inner.lock().unwrap().last_activity = if extra_cnt > 0 {
                    format!("📸 已复制主截图并额外保存 {extra_cnt} 个多选区域")
                } else {
                    "📸 已复制截图到剪贴板".to_owned()
                };
            }
            OverlayAction::SavePng => {
                let path = save_capture_png(&overlay_res.image, &cfg.capture.save_dir)?;
                for extra in &overlay_res.extra_images {
                    let _ = save_capture_png(extra, &cfg.capture.save_dir);
                }
                if cfg.capture.copy_to_clipboard {
                    let _ = copy_image_rgba(&overlay_res.image);
                }
                self.inner.lock().unwrap().last_activity =
                    format!("💾 已保存截图：{}", path.display());
            }
            OverlayAction::Pin => {
                let cbs = self.pin_callbacks();
                let handle = spawn_pin_window_with_callbacks(overlay_res.image, cbs.clone())?;
                let mut pins = self.pin_windows.lock().unwrap();
                pins.retain(|p| p.is_open());
                pins.push(handle);
                for extra in overlay_res.extra_images {
                    if let Ok(eh) = spawn_pin_window_with_callbacks(extra, cbs.clone()) {
                        pins.push(eh);
                    }
                }
                self.inner.lock().unwrap().last_activity = "📌 已置顶贴图".to_owned();
            }
            OverlayAction::Ocr => {
                self.finish_ocr_or_translate(overlay_res.image, false, true)?;
            }
            OverlayAction::Translate => {
                self.finish_ocr_or_translate(overlay_res.image, true, true)?;
            }
        }
        Ok(())
    }

    fn run_selection_translate(&self) -> Result<()> {
        let cfg = self.config();
        let prev_clip = read_clipboard_text().ok();
        let sentinel = format!("__DANGBEI_SEL_{}__", unix_ms());
        let _ = copy_text(&sentinel);

        // Wait briefly for Alt/Shift/Win modifiers from the global hotkey (e.g. Ctrl+Alt+D)
        // to be released so the target window receives a clean Ctrl+C instead of Ctrl+Alt+C.
        let wait_start = Instant::now();
        while wait_start.elapsed() < Duration::from_millis(350) {
            let mod_down = unsafe {
                let alt = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                let shift = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                let lwin = (GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0;
                let rwin = (GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0;
                alt || shift || lwin || rwin
            };
            if !mod_down {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        thread::sleep(Duration::from_millis(35));
        tap_hotkey("lctrl+c");
        thread::sleep(Duration::from_millis(140));

        let copied = read_clipboard_text().unwrap_or_default();
        // Restore previous clipboard cleanly (or clear sentinel if clipboard had no prior text)
        match prev_clip {
            Some(prev) => {
                if copied == sentinel || !cfg.ocr.auto_copy_text {
                    let _ = copy_text(&prev);
                }
            }
            None => {
                if copied == sentinel {
                    let _ = copy_text("");
                }
            }
        }

        let selected = if copied == sentinel {
            String::new()
        } else {
            copied.trim().to_owned()
        };

        if selected.is_empty() {
            self.inner.lock().unwrap().last_activity = "✨ 划词翻译：未检测到选中文本".to_owned();
            return Ok(());
        }

        let router = TranslatorRouter::from_config(&cfg.translation);
        let req = TranslateRequest::to_target(&selected, &cfg.translation.target_lang);
        let tr = router
            .translate(&req)
            .map_err(|e| anyhow::anyhow!("划词翻译失败: {e}"))?;

        if cfg.ocr.auto_copy_text && !tr.translated_text.is_empty() {
            let _ = copy_text(&tr.translated_text);
        }

        let record = LastOcrResult {
            timestamp_ms: unix_ms(),
            mode: "selection_translate".to_owned(),
            source_text: selected,
            translated_text: tr.translated_text,
            engine_used: "selection".to_owned(),
            provider_used: tr.provider_used,
            image_path: String::new(),
            lines: Vec::new(),
            qr_codes: Vec::new(),
            latex_formula: String::new(),
            elapsed_ms: tr.elapsed_ms,
        };
        record.save_atomic(&LastOcrResult::default_path())?;
        *self.last_ocr.lock().unwrap() = Some(record);
        self.inner.lock().unwrap().last_activity = "✨ 划词翻译完成".to_owned();

        self.launch_floating_popup();
        Ok(())
    }

    pub fn finish_ocr_or_translate(
        &self,
        image: CapturedImage,
        do_translate: bool,
        show_result_ui: bool,
    ) -> Result<LastOcrResult> {
        let cfg = self.config();
        let preview_path = AppConfig::default_data_dir().join("last_capture.png");
        if let Some(parent) = preview_path.parent() {
            fs::create_dir_all(parent)?;
        }
        image.save_png(&preview_path)?;

        // D2: Pure-Rust QR code recognition alongside OCR
        let qr_codes = detect_qr_codes(&image.rgba, image.width, image.height);
        let ocr_res = run_ocr_for_tray(&image, &cfg.ocr, &self.ocr_worker)?;

        let mut source_text = ocr_res.text;
        if source_text.trim().is_empty() && !qr_codes.is_empty() {
            source_text = qr_codes
                .iter()
                .map(|q| q.content.as_str())
                .collect::<Vec<_>>()
                .join("\n");
        }

        let mut translated_text = String::new();
        let mut provider_used = String::new();

        if do_translate && !source_text.trim().is_empty() {
            let router = TranslatorRouter::from_config(&cfg.translation);
            let req = TranslateRequest::to_target(&source_text, &cfg.translation.target_lang);
            let tr = router
                .translate(&req)
                .map_err(|e| anyhow::anyhow!("翻译失败: {e}"))?;
            translated_text = tr.translated_text;
            provider_used = tr.provider_used;
        }

        if cfg.ocr.auto_copy_text {
            let clip_text = if do_translate && !translated_text.trim().is_empty() {
                &translated_text
            } else {
                &source_text
            };
            if !clip_text.is_empty() {
                let _ = copy_text(clip_text);
            }
        }

        let record = LastOcrResult {
            timestamp_ms: unix_ms(),
            mode: if do_translate {
                "translate".to_owned()
            } else {
                "ocr".to_owned()
            },
            source_text,
            translated_text,
            engine_used: ocr_res.engine_used,
            provider_used,
            image_path: preview_path.display().to_string(),
            lines: ocr_res.lines,
            qr_codes,
            latex_formula: String::new(),
            elapsed_ms: ocr_res.elapsed_ms,
        };

        let json_path = LastOcrResult::default_path();
        record.save_atomic(&json_path)?;
        *self.last_ocr.lock().unwrap() = Some(record.clone());
        self.inner.lock().unwrap().last_activity = if do_translate {
            "🌐 截图翻译完成".to_owned()
        } else {
            "🔍 截图识别完成".to_owned()
        };

        if show_result_ui {
            if cfg.capture.show_floating_popup {
                self.launch_floating_popup();
            } else {
                self.focus_or_launch_ui(Some("ocr"));
            }
        }
        Ok(record)
    }

    pub fn run_formula_latex(
        &self,
        image_path: Option<&Path>,
        ocr_text: &str,
    ) -> Result<translator::TranslateResponse> {
        let cfg = self.config();
        let router = TranslatorRouter::from_config(&cfg.translation);
        let png_bytes = image_path.and_then(|p| fs::read(p).ok());
        let resp = router
            .recognize_formula_latex(png_bytes.as_deref(), ocr_text)
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        if let Some(ref mut last) = *self.last_ocr.lock().unwrap() {
            last.latex_formula = resp.translated_text.clone();
            let _ = last.save_atomic(&LastOcrResult::default_path());
        }
        Ok(resp)
    }

    pub fn launch_floating_popup(&self) {
        if let Ok(exe) = std::env::current_exe() {
            let _ = Command::new(exe)
                .arg("--popup")
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }

    pub fn run_ocr_on_path(&self, image_path: &Path) -> Result<LastOcrResult> {
        let dyn_img = image::open(image_path).with_context(|| format!("open {}", image_path.display()))?;
        let rgba = dyn_img.to_rgba8();
        let (w, h) = rgba.dimensions();
        let captured = CapturedImage::new(w, h, 0, 0, rgba.into_raw())?;
        self.finish_ocr_or_translate(captured, false, false)
    }

    pub fn run_translate_text(
        &self,
        text: &str,
        source_lang: Option<&str>,
        target_lang: Option<&str>,
    ) -> Result<translator::TranslateResponse> {
        let cfg = self.config();
        let router = TranslatorRouter::from_config(&cfg.translation);
        let req = TranslateRequest::new(
            text,
            source_lang.unwrap_or("auto"),
            target_lang.unwrap_or(&cfg.translation.target_lang),
        );
        router.translate(&req).map_err(|e| anyhow::anyhow!("{e}"))
    }

    pub fn focus_or_launch_ui(&self, tab: Option<&str>) {
        if let Some(t) = tab {
            let mut st = self.inner.lock().unwrap();
            st.requested_ui_tab = Some(t.to_owned());
            st.requested_ui_seq = st.requested_ui_seq.saturating_add(1);
        }

        if focus_existing_ui_window() {
            return;
        }

        if let Ok(exe) = std::env::current_exe() {
            let mut cmd = Command::new(exe);
            cmd.arg("--ui");
            if let Some(t) = tab {
                cmd.arg("--tab").arg(t);
            }
            let _ = cmd
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }

    pub fn close_all_pins(&self) {
        let pins = std::mem::take(&mut *self.pin_windows.lock().unwrap());
        for p in pins {
            p.close();
        }
    }

    pub fn shutdown(&self) {
        self.tick_stop.store(true, Ordering::Release);
        if let Some(jh) = self.tick_thread.lock().unwrap().take() {
            let _ = jh.join();
        }
        self.stop_service();
        if let Some(rx) = self.lan_receiver.lock().unwrap().take() {
            rx.stop();
        }
        *self.lan_sender.lock().unwrap() = None;
        let _ = self.ocr_worker.shutdown_if_running();
        self.close_all_pins();
    }
}

impl Drop for HbgBridge {
    fn drop(&mut self) {
        self.tick_stop.store(true, Ordering::Release);
        if let Some(jh) = self.tick_thread.lock().unwrap().take() {
            let _ = jh.join();
        }
        self.stop_service();
        self.close_all_pins();
    }
}

pub fn focus_existing_ui_window() -> bool {
    let title_w: Vec<u16> = UI_WINDOW_TITLE
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let Ok(hwnd) = FindWindowW(PCWSTR::null(), PCWSTR(title_w.as_ptr())) else {
            return false;
        };
        if hwnd.0.is_null() {
            return false;
        }
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
        true
    }
}

pub fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

fn resolve_ime_hotkey(cfg: &AppConfig) -> (String, HotkeyMode) {
    if cfg.ime_preset == "custom" {
        let mode = HotkeyMode::from_str(&cfg.custom_mode).unwrap_or(HotkeyMode::Hold);
        return (cfg.custom_hotkey.clone(), mode);
    }
    let preset = find_ime_preset(&cfg.ime_preset).unwrap_or(&IME_PRESETS[0]);
    let mode = if cfg.ime_mode_override != "auto" {
        HotkeyMode::from_str(&cfg.ime_mode_override).unwrap_or(preset.mode)
    } else {
        preset.mode
    };
    (preset.hotkey.to_owned(), mode)
}

pub(crate) fn build_capture_path(configured_dir: &str, prefix: &str, ext: &str) -> Result<PathBuf> {
    static CAPTURE_SEQ: AtomicU64 = AtomicU64::new(1);
    let dir = if configured_dir.trim().is_empty() {
        std::env::var_os("USERPROFILE")
            .map(|u| PathBuf::from(u).join("Pictures").join("DangbeiScreenshots"))
            .unwrap_or_else(|| AppConfig::default_data_dir().join("screenshots"))
    } else {
        PathBuf::from(configured_dir.trim())
    };
    fs::create_dir_all(&dir)?;
    let seq = CAPTURE_SEQ.fetch_add(1, Ordering::Relaxed);
    Ok(dir.join(format!("{prefix}_{}_{seq}.{ext}", unix_ms())))
}

fn save_capture_png(img: &CapturedImage, configured_dir: &str) -> Result<PathBuf> {
    let path = build_capture_path(configured_dir, "dangbei_capture", "png")?;
    img.save_png(&path)?;
    Ok(path)
}

pub fn write_wav_16k_mono(path: &Path, samples: &[i16]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36 + data_bytes;

    let mut f = File::create(path)?;
    f.write_all(b"RIFF")?;
    f.write_all(&riff_size.to_le_bytes())?;
    f.write_all(b"WAVE")?;
    f.write_all(b"fmt ")?;
    f.write_all(&16u32.to_le_bytes())?; // PCM fmt chunk size
    f.write_all(&1u16.to_le_bytes())?; // PCM format
    f.write_all(&1u16.to_le_bytes())?; // mono
    f.write_all(&16_000u32.to_le_bytes())?; // sample rate
    f.write_all(&(16_000u32 * 2).to_le_bytes())?; // byte rate
    f.write_all(&2u16.to_le_bytes())?; // block align
    f.write_all(&16u16.to_le_bytes())?; // bits per sample
    f.write_all(b"data")?;
    f.write_all(&data_bytes.to_le_bytes())?;
    for &s in samples {
        f.write_all(&s.to_le_bytes())?;
    }
    f.flush()?;
    Ok(())
}

fn monotonic_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
