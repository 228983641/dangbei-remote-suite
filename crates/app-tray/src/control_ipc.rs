use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use audio_win::window_ops::SuiteAction;
use core_proto::config::AppConfig;
use core_proto::ipc::{CONTROL_PIPE_SDDL, PIPE_NAME_CONTROL};
use serde::{Deserialize, Serialize};
use translator::TranslateResponse;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, HANDLE,
    HLOCAL, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_SHARE_NONE, FlushFileBuffers, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects,
};
use windows::core::PCWSTR;

use crate::bridge::{AudioDeviceItem, BridgeStatus, HbgBridge, LastOcrResult};
use crate::diagnostics::{create_desktop_shortcut, run_setup_action_elevated, set_startup_enabled};
use crate::updater::{
    UpdateCheckResult, check_latest_release, download_and_stage_update, launch_apply_update,
};

const MAX_CONTROL_MSG_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params")]
pub enum ControlRequest {
    GetStatus,
    GetConfig,
    UpdateConfig {
        patch: serde_json::Value,
    },
    ListDevices {
        refresh: bool,
    },
    StartService,
    StopService,
    StartMicTest,
    GetTestWav,
    LearnButton {
        button_id: Option<String>,
    },
    ApplyPreset {
        preset_id: String,
    },
    RunOcr {
        image_path: String,
    },
    RunTranslate {
        text: String,
        source_lang: Option<String>,
        target_lang: Option<String>,
    },
    RunFormulaLatex {
        image_path: Option<String>,
        text: String,
    },
    PinImageFile {
        path: String,
    },
    PinTextCard {
        text: String,
    },
    GetLastOcrResult,
    TriggerCapture {
        action: String,
    },
    TestAction {
        action_id: String,
    },
    FocusUi {
        tab: Option<String>,
    },
    CheckUpdates,
    ApplyUpdate {
        download_url: String,
    },
    RunSetupAction {
        action: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlResponse {
    pub ok: bool,
    pub data: Option<serde_json::Value>,
    pub error: Option<String>,
}

impl ControlResponse {
    pub fn ok(data: impl Serialize) -> Self {
        match serde_json::to_value(data) {
            Ok(v) => Self {
                ok: true,
                data: Some(v),
                error: None,
            },
            Err(e) => Self::err(e.to_string()),
        }
    }

    pub fn ok_empty() -> Self {
        Self {
            ok: true,
            data: None,
            error: None,
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            data: None,
            error: Some(msg.into()),
        }
    }
}

struct OwnedSd {
    sd: PSECURITY_DESCRIPTOR,
    sa: SECURITY_ATTRIBUTES,
}

unsafe impl Send for OwnedSd {}
unsafe impl Sync for OwnedSd {}

impl OwnedSd {
    fn from_sddl(sddl: &str) -> Result<Self> {
        let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .context("ConvertStringSecurityDescriptorToSecurityDescriptorW(control) failed")?;
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        Ok(Self { sd, sa })
    }
}

impl Drop for OwnedSd {
    fn drop(&mut self) {
        if !self.sd.0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(self.sd.0));
            }
            self.sd = PSECURITY_DESCRIPTOR::default();
        }
    }
}

struct OwnedHandle(HANDLE);

unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if self.0 != INVALID_HANDLE_VALUE && !self.0.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
            self.0 = INVALID_HANDLE_VALUE;
        }
    }
}

pub struct ControlPipeServer {
    #[allow(dead_code)]
    pipe_name: String,
    stop_flag: Arc<AtomicBool>,
    stop_event: Arc<OwnedHandle>,
    thread: Option<JoinHandle<()>>,
}

impl ControlPipeServer {
    pub fn start(pipe_name: Option<&str>, bridge: Arc<HbgBridge>) -> Result<Self> {
        let pipe_name = pipe_name.unwrap_or(PIPE_NAME_CONTROL).to_owned();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_ev_h = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .context("CreateEventW(control-stop) failed")?;
        let stop_event = Arc::new(OwnedHandle(stop_ev_h));

        let sec = OwnedSd::from_sddl("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;CO)(A;;GRGW;;;OW)")?;
        let _ = CONTROL_PIPE_SDDL;
        let pipe_wide: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();

        // Synchronously create the first pipe instance so callers can connect immediately
        // once `ControlPipeServer::start` returns.
        let initial_pipe = create_control_pipe_instance(&pipe_wide, &sec.sa)?;

        let stop_flag_t = Arc::clone(&stop_flag);
        let stop_event_t = Arc::clone(&stop_event);
        let pipe_name_t = pipe_name.clone();

        let thread = thread::Builder::new()
            .name("DangbeiControlPipeServer".to_owned())
            .spawn(move || {
                run_control_server(
                    pipe_name_t,
                    pipe_wide,
                    sec,
                    initial_pipe,
                    bridge,
                    stop_flag_t,
                    stop_event_t,
                );
            })?;

        Ok(Self {
            pipe_name,
            stop_flag,
            stop_event,
            thread: Some(thread),
        })
    }

    #[allow(dead_code)]
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        unsafe {
            let _ = SetEvent(self.stop_event.0);
        }
        if let Some(jh) = self.thread.take() {
            let _ = jh.join();
        }
    }
}

impl Drop for ControlPipeServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn create_control_pipe_instance(
    pipe_wide: &[u16],
    sa: &SECURITY_ATTRIBUTES,
) -> Result<OwnedHandle> {
    let h = unsafe {
        CreateNamedPipeW(
            PCWSTR(pipe_wide.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            8,
            256 * 1024,
            256 * 1024,
            0,
            Some(sa),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(windows::core::Error::from_win32())
            .context("CreateNamedPipeW(control) failed");
    }
    Ok(OwnedHandle(h))
}

fn run_control_server(
    _pipe_name: String,
    pipe_wide: Vec<u16>,
    sec: OwnedSd,
    initial_pipe: OwnedHandle,
    bridge: Arc<HbgBridge>,
    stop_flag: Arc<AtomicBool>,
    stop_event: Arc<OwnedHandle>,
) {
    let conn_ev = match unsafe { CreateEventW(None, true, false, PCWSTR::null()) } {
        Ok(h) => OwnedHandle(h),
        Err(_) => return,
    };

    let mut next_pipe = Some(initial_pipe);

    while !stop_flag.load(Ordering::Acquire) {
        let pipe = match next_pipe.take() {
            Some(p) => p,
            None => match create_control_pipe_instance(&pipe_wide, &sec.sa) {
                Ok(p) => p,
                Err(_) => {
                    thread::sleep(Duration::from_millis(50));
                    continue;
                }
            },
        };

        unsafe {
            let _ = ResetEvent(conn_ev.0);
        }
        let mut ov = OVERLAPPED::default();
        ov.hEvent = conn_ev.0;

        let connected = match unsafe { ConnectNamedPipe(pipe.0, Some(&mut ov)) } {
            Ok(()) => true,
            Err(_) => {
                let err = unsafe { GetLastError() };
                if err == ERROR_PIPE_CONNECTED {
                    true
                } else if err == ERROR_IO_PENDING {
                    let handles = [stop_event.0, conn_ev.0];
                    let w = unsafe { WaitForMultipleObjects(&handles, false, u32::MAX) };
                    if w == WAIT_OBJECT_0 || stop_flag.load(Ordering::Acquire) {
                        unsafe {
                            let _ = CancelIoEx(pipe.0, Some(&ov));
                            let mut dummy = 0u32;
                            let _ = GetOverlappedResult(pipe.0, &ov, &mut dummy, true);
                        }
                        break;
                    }
                    let mut dummy = 0u32;
                    unsafe { GetOverlappedResult(pipe.0, &ov, &mut dummy, true).is_ok() }
                } else {
                    false
                }
            }
        };

        if !connected {
            continue;
        }

        // Pre-create next listening pipe before handling client on a short thread so concurrent
        // UI + CLI callers never hit ERROR_PIPE_BUSY.
        if let Ok(p) = create_control_pipe_instance(&pipe_wide, &sec.sa) {
            next_pipe = Some(p);
        }

        let b = Arc::clone(&bridge);
        let _ = thread::Builder::new()
            .name("DangbeiControlClient".to_owned())
            .spawn(move || {
                let pipe = pipe;
                let _ = handle_control_client(pipe.0, &b);
                unsafe {
                    let _ = FlushFileBuffers(pipe.0);
                    let _ = DisconnectNamedPipe(pipe.0);
                }
            });
    }
}

fn overlapped_read_exact(h: HANDLE, ev: HANDLE, buf: &mut [u8]) -> Result<()> {
    let mut off = 0;
    while off < buf.len() {
        unsafe {
            let _ = ResetEvent(ev);
        }
        let mut ov = OVERLAPPED::default();
        ov.hEvent = ev;
        let res = unsafe { ReadFile(h, Some(&mut buf[off..]), None, Some(&mut ov)) };
        let n = match res {
            Ok(()) => {
                let mut xfer = 0u32;
                unsafe { GetOverlappedResult(h, &ov, &mut xfer, true)? };
                xfer
            }
            Err(_) => {
                let err = unsafe { GetLastError() };
                if err == ERROR_IO_PENDING {
                    let mut xfer = 0u32;
                    unsafe { GetOverlappedResult(h, &ov, &mut xfer, true)? };
                    xfer
                } else {
                    return Err(windows::core::Error::from_win32().into());
                }
            }
        };
        if n == 0 {
            bail!("control pipe EOF");
        }
        off += n as usize;
    }
    Ok(())
}

fn overlapped_write_all(h: HANDLE, ev: HANDLE, buf: &[u8]) -> Result<()> {
    let mut off = 0;
    while off < buf.len() {
        unsafe {
            let _ = ResetEvent(ev);
        }
        let mut ov = OVERLAPPED::default();
        ov.hEvent = ev;
        let res = unsafe { WriteFile(h, Some(&buf[off..]), None, Some(&mut ov)) };
        let n = match res {
            Ok(()) => {
                let mut xfer = 0u32;
                unsafe { GetOverlappedResult(h, &ov, &mut xfer, true)? };
                xfer
            }
            Err(_) => {
                let err = unsafe { GetLastError() };
                if err == ERROR_IO_PENDING {
                    let mut xfer = 0u32;
                    unsafe { GetOverlappedResult(h, &ov, &mut xfer, true)? };
                    xfer
                } else {
                    return Err(windows::core::Error::from_win32().into());
                }
            }
        };
        if n == 0 {
            bail!("control pipe write zero");
        }
        off += n as usize;
    }
    Ok(())
}

fn handle_control_client(h: HANDLE, bridge: &Arc<HbgBridge>) -> Result<()> {
    let ev = OwnedHandle(unsafe { CreateEventW(None, true, false, PCWSTR::null())? });

    let mut len_buf = [0u8; 4];
    overlapped_read_exact(h, ev.0, &mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_CONTROL_MSG_BYTES {
        bail!("invalid control request length {len}");
    }
    let mut body = vec![0u8; len];
    overlapped_read_exact(h, ev.0, &mut body)?;

    let req: ControlRequest = serde_json::from_slice(&body).context("decode ControlRequest")?;
    let resp = dispatch_control_request(req, bridge);

    let resp_bytes = serde_json::to_vec(&resp)?;
    let resp_len = (resp_bytes.len() as u32).to_le_bytes();
    overlapped_write_all(h, ev.0, &resp_len)?;
    overlapped_write_all(h, ev.0, &resp_bytes)?;
    Ok(())
}

pub fn dispatch_control_request(req: ControlRequest, bridge: &Arc<HbgBridge>) -> ControlResponse {
    match req {
        ControlRequest::GetStatus => ControlResponse::ok(bridge.status()),
        ControlRequest::GetConfig => ControlResponse::ok(bridge.config()),
        ControlRequest::UpdateConfig { patch } => match bridge.update_config_patch(&patch) {
            Ok(cfg) => ControlResponse::ok(cfg),
            Err(e) => ControlResponse::err(e.to_string()),
        },
        ControlRequest::ListDevices { refresh } => {
            ControlResponse::ok(bridge.list_devices(refresh))
        }
        ControlRequest::StartService => match bridge.start_service() {
            Ok(()) => ControlResponse::ok(bridge.status()),
            Err(e) => ControlResponse::err(e.to_string()),
        },
        ControlRequest::StopService => {
            bridge.stop_service();
            ControlResponse::ok(bridge.status())
        }
        ControlRequest::StartMicTest => match bridge.start_mic_test() {
            Ok(path) => ControlResponse::ok(serde_json::json!({ "wav_path": path })),
            Err(e) => ControlResponse::err(e.to_string()),
        },
        ControlRequest::GetTestWav => {
            let path = bridge.test_wav_path();
            if path.exists() {
                ControlResponse::ok(serde_json::json!({
                    "exists": true,
                    "wav_path": path.display().to_string(),
                }))
            } else {
                ControlResponse::ok(serde_json::json!({
                    "exists": false,
                    "wav_path": path.display().to_string(),
                }))
            }
        }
        ControlRequest::LearnButton { button_id } => {
            let target = bridge.start_learn_button(button_id);
            ControlResponse::ok(serde_json::json!({ "learning_button": target }))
        }
        ControlRequest::ApplyPreset { preset_id } => match bridge.apply_preset(&preset_id) {
            Ok(cfg) => ControlResponse::ok(cfg),
            Err(e) => ControlResponse::err(e.to_string()),
        },
        ControlRequest::RunOcr { image_path } => {
            match bridge.run_ocr_on_path(Path::new(&image_path)) {
                Ok(res) => ControlResponse::ok(res),
                Err(e) => ControlResponse::err(e.to_string()),
            }
        }
        ControlRequest::RunTranslate {
            text,
            source_lang,
            target_lang,
        } => match bridge.run_translate_text(
            &text,
            source_lang.as_deref(),
            target_lang.as_deref(),
        ) {
            Ok(res) => ControlResponse::ok(res),
            Err(e) => ControlResponse::err(e.to_string()),
        },
        ControlRequest::RunFormulaLatex { image_path, text } => {
            let opt_p = image_path.as_deref().map(Path::new);
            match bridge.run_formula_latex(opt_p, &text) {
                Ok(res) => ControlResponse::ok(res),
                Err(e) => ControlResponse::err(e.to_string()),
            }
        }
        ControlRequest::PinImageFile { path } => match bridge.pin_local_image_file(Path::new(&path)) {
            Ok(()) => ControlResponse::ok_empty(),
            Err(e) => ControlResponse::err(e.to_string()),
        },
        ControlRequest::PinTextCard { text } => match bridge.pin_text_card(&text) {
            Ok(()) => ControlResponse::ok_empty(),
            Err(e) => ControlResponse::err(e.to_string()),
        },
        ControlRequest::GetLastOcrResult => match bridge.last_ocr_result() {
            Some(res) => ControlResponse::ok(res),
            None => ControlResponse::ok_empty(),
        },
        ControlRequest::TriggerCapture { action } => {
            let suite_act = match action.trim().to_ascii_lowercase().as_str() {
                "ocr" | "screenshot_ocr" => SuiteAction::ScreenshotOcr,
                "translate" | "screenshot_translate" => SuiteAction::ScreenshotTranslate,
                "pin" | "pin_capture" => SuiteAction::PinCapture,
                "repeat" | "repeat_last" | "screenshot_repeat_last" => {
                    SuiteAction::ScreenshotRepeatLast
                }
                "delayed" | "screenshot_delayed" => SuiteAction::ScreenshotDelayed,
                "scroll" | "screenshot_scroll" => SuiteAction::ScreenshotScroll,
                "pin_clipboard" => SuiteAction::PinClipboard,
                "selection_translate" | "select_translate" => SuiteAction::SelectionTranslate,
                "gif" | "record_gif" => SuiteAction::RecordGif,
                _ => SuiteAction::ScreenshotRegion,
            };
            bridge.trigger_suite_action(suite_act);
            ControlResponse::ok_empty()
        }
        ControlRequest::TestAction { action_id } => {
            bridge.dispatch_action(&action_id);
            ControlResponse::ok_empty()
        }
        ControlRequest::FocusUi { tab } => {
            bridge.focus_or_launch_ui(tab.as_deref());
            ControlResponse::ok_empty()
        }
        ControlRequest::CheckUpdates => {
            let repo = bridge.config().updater.github_repo;
            match check_latest_release(&repo) {
                Ok(res) => ControlResponse::ok(res),
                Err(e) => ControlResponse::err(e.to_string()),
            }
        }
        ControlRequest::ApplyUpdate { download_url } => {
            match download_and_stage_update(&download_url)
                .and_then(|staged| launch_apply_update(&staged, None))
            {
                Ok(()) => ControlResponse::ok_empty(),
                Err(e) => ControlResponse::err(e.to_string()),
            }
        }
        ControlRequest::RunSetupAction { action } => {
            let res = match action.as_str() {
                "enable_startup" => set_startup_enabled(true),
                "disable_startup" => set_startup_enabled(false),
                "create_shortcut" => create_desktop_shortcut().map(|_| ()),
                other => run_setup_action_elevated(other),
            };
            match res {
                Ok(()) => ControlResponse::ok(bridge.status()),
                Err(e) => ControlResponse::err(e.to_string()),
            }
        }
    }
}

fn sync_pipe_read_exact(h: HANDLE, buf: &mut [u8]) -> io::Result<()> {
    let mut off = 0;
    while off < buf.len() {
        let mut read = 0u32;
        unsafe {
            ReadFile(h, Some(&mut buf[off..]), Some(&mut read), None)
                .map_err(|e| io::Error::from_raw_os_error(e.code().0))?;
        }
        if read == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "EOF"));
        }
        off += read as usize;
    }
    Ok(())
}

fn sync_pipe_write_all(h: HANDLE, buf: &[u8]) -> io::Result<()> {
    let mut off = 0;
    while off < buf.len() {
        let mut written = 0u32;
        unsafe {
            WriteFile(h, Some(&buf[off..]), Some(&mut written), None)
                .map_err(|e| io::Error::from_raw_os_error(e.code().0))?;
        }
        if written == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "write zero"));
        }
        off += written as usize;
    }
    Ok(())
}

/// Client used by `--ui` and tests to invoke RPCs on `\\.\pipe\DangbeiRemoteSuiteControl`.
#[derive(Debug, Clone)]
pub struct ControlPipeClient {
    pipe_name: String,
}

impl Default for ControlPipeClient {
    fn default() -> Self {
        Self::new(PIPE_NAME_CONTROL)
    }
}

impl ControlPipeClient {
    pub fn new(pipe_name: impl Into<String>) -> Self {
        Self {
            pipe_name: pipe_name.into(),
        }
    }

    pub fn call(&self, req: &ControlRequest) -> Result<ControlResponse> {
        let wide: Vec<u16> = self.pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut backoff = 40u64;

        let handle = loop {
            let h = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    None,
                )
            };
            match h {
                Ok(valid) if valid != INVALID_HANDLE_VALUE => break OwnedHandle(valid),
                _ => {
                    let err = unsafe { GetLastError() };
                    if Instant::now() >= deadline {
                        bail!(
                            "control pipe {} unavailable (win32 error {})",
                            self.pipe_name,
                            err.0
                        );
                    }
                    if err == ERROR_PIPE_BUSY {
                        unsafe {
                            let _ = WaitNamedPipeW(PCWSTR(wide.as_ptr()), backoff as u32);
                        }
                    } else {
                        thread::sleep(Duration::from_millis(backoff));
                    }
                    backoff = (backoff * 2).min(250);
                }
            }
        };

        let req_bytes = serde_json::to_vec(req)?;
        let len_bytes = (req_bytes.len() as u32).to_le_bytes();
        sync_pipe_write_all(handle.0, &len_bytes)?;
        sync_pipe_write_all(handle.0, &req_bytes)?;

        let mut resp_len_buf = [0u8; 4];
        sync_pipe_read_exact(handle.0, &mut resp_len_buf)?;
        let resp_len = u32::from_le_bytes(resp_len_buf) as usize;
        if resp_len == 0 || resp_len > MAX_CONTROL_MSG_BYTES {
            bail!("invalid control response length {resp_len}");
        }
        let mut resp_buf = vec![0u8; resp_len];
        sync_pipe_read_exact(handle.0, &mut resp_buf)?;
        let resp: ControlResponse = serde_json::from_slice(&resp_buf)?;
        Ok(resp)
    }

    pub fn call_typed<T: for<'de> Deserialize<'de>>(&self, req: &ControlRequest) -> Result<T> {
        let resp = self.call(req)?;
        if !resp.ok {
            bail!("{}", resp.error.unwrap_or_else(|| "RPC failed".to_owned()));
        }
        let val = resp
            .data
            .ok_or_else(|| anyhow::anyhow!("RPC returned empty data"))?;
        Ok(serde_json::from_value(val)?)
    }

    pub fn get_status(&self) -> Result<BridgeStatus> {
        self.call_typed(&ControlRequest::GetStatus)
    }

    pub fn get_config(&self) -> Result<AppConfig> {
        self.call_typed(&ControlRequest::GetConfig)
    }

    pub fn update_config(&self, patch: serde_json::Value) -> Result<AppConfig> {
        self.call_typed(&ControlRequest::UpdateConfig { patch })
    }

    pub fn list_devices(&self, refresh: bool) -> Result<Vec<AudioDeviceItem>> {
        self.call_typed(&ControlRequest::ListDevices { refresh })
    }

    pub fn start_service(&self) -> Result<BridgeStatus> {
        self.call_typed(&ControlRequest::StartService)
    }

    pub fn stop_service(&self) -> Result<BridgeStatus> {
        self.call_typed(&ControlRequest::StopService)
    }

    pub fn start_mic_test(&self) -> Result<String> {
        let v: serde_json::Value = self.call_typed(&ControlRequest::StartMicTest)?;
        Ok(v.get("wav_path")
            .and_then(|s| s.as_str())
            .unwrap_or_default()
            .to_owned())
    }

    pub fn learn_button(&self, button_id: Option<String>) -> Result<Option<String>> {
        let v: serde_json::Value = self.call_typed(&ControlRequest::LearnButton { button_id })?;
        Ok(v.get("learning_button")
            .and_then(|s| s.as_str())
            .map(ToOwned::to_owned))
    }

    pub fn apply_preset(&self, preset_id: &str) -> Result<AppConfig> {
        self.call_typed(&ControlRequest::ApplyPreset {
            preset_id: preset_id.to_owned(),
        })
    }

    pub fn run_ocr(&self, image_path: &str) -> Result<LastOcrResult> {
        self.call_typed(&ControlRequest::RunOcr {
            image_path: image_path.to_owned(),
        })
    }

    pub fn run_translate(
        &self,
        text: &str,
        source_lang: Option<&str>,
        target_lang: Option<&str>,
    ) -> Result<TranslateResponse> {
        self.call_typed(&ControlRequest::RunTranslate {
            text: text.to_owned(),
            source_lang: source_lang.map(ToOwned::to_owned),
            target_lang: target_lang.map(ToOwned::to_owned),
        })
    }

    pub fn run_formula_latex(
        &self,
        image_path: Option<&str>,
        text: &str,
    ) -> Result<TranslateResponse> {
        self.call_typed(&ControlRequest::RunFormulaLatex {
            image_path: image_path.map(ToOwned::to_owned),
            text: text.to_owned(),
        })
    }

    pub fn pin_image_file(&self, path: &str) -> Result<()> {
        let resp = self.call(&ControlRequest::PinImageFile {
            path: path.to_owned(),
        })?;
        if !resp.ok {
            bail!("{}", resp.error.unwrap_or_else(|| "RPC failed".to_owned()));
        }
        Ok(())
    }

    pub fn pin_text_card(&self, text: &str) -> Result<()> {
        let resp = self.call(&ControlRequest::PinTextCard {
            text: text.to_owned(),
        })?;
        if !resp.ok {
            bail!("{}", resp.error.unwrap_or_else(|| "RPC failed".to_owned()));
        }
        Ok(())
    }

    pub fn get_last_ocr_result(&self) -> Result<Option<LastOcrResult>> {
        let resp = self.call(&ControlRequest::GetLastOcrResult)?;
        if !resp.ok {
            bail!("{}", resp.error.unwrap_or_else(|| "RPC failed".to_owned()));
        }
        match resp.data {
            Some(v) if !v.is_null() => Ok(Some(serde_json::from_value(v)?)),
            _ => Ok(None),
        }
    }

    pub fn trigger_capture(&self, action: &str) -> Result<()> {
        let resp = self.call(&ControlRequest::TriggerCapture {
            action: action.to_owned(),
        })?;
        if !resp.ok {
            bail!("{}", resp.error.unwrap_or_else(|| "RPC failed".to_owned()));
        }
        Ok(())
    }

    pub fn test_action(&self, action_id: &str) -> Result<()> {
        let resp = self.call(&ControlRequest::TestAction {
            action_id: action_id.to_owned(),
        })?;
        if !resp.ok {
            bail!("{}", resp.error.unwrap_or_else(|| "RPC failed".to_owned()));
        }
        Ok(())
    }

    pub fn focus_ui(&self, tab: Option<&str>) -> Result<()> {
        let resp = self.call(&ControlRequest::FocusUi {
            tab: tab.map(ToOwned::to_owned),
        })?;
        if !resp.ok {
            bail!("{}", resp.error.unwrap_or_else(|| "RPC failed".to_owned()));
        }
        Ok(())
    }

    pub fn check_updates(&self) -> Result<UpdateCheckResult> {
        self.call_typed(&ControlRequest::CheckUpdates)
    }

    pub fn apply_update(&self, download_url: &str) -> Result<()> {
        let resp = self.call(&ControlRequest::ApplyUpdate {
            download_url: download_url.to_owned(),
        })?;
        if !resp.ok {
            bail!("{}", resp.error.unwrap_or_else(|| "RPC failed".to_owned()));
        }
        Ok(())
    }

    pub fn run_setup_action(&self, action: &str) -> Result<BridgeStatus> {
        self.call_typed(&ControlRequest::RunSetupAction {
            action: action.to_owned(),
        })
    }
}
