use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use capture_win::CapturedImage;
use core_proto::config::OcrConfig;
use core_proto::ipc::{ETW_PIPE_SDDL, PIPE_NAME_OCR};
use ocr_engine::{ModelStore, OcrEngineMode, OcrManager, OcrResult, WinRtOcr};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
    ERROR_SEM_TIMEOUT, GetLastError, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, LocalFree, S_FALSE,
    S_OK, WAIT_OBJECT_0, WAIT_TIMEOUT,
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
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows::core::PCWSTR;

const OCR_FRAME_MAGIC: [u8; 4] = *b"OCR1";
const MAX_OCR_META_LEN: usize = 64 * 1024;
const MAX_OCR_RGBA_LEN: usize = 128 * 1024 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrWorkerCommand {
    Recognize,
    Ping,
    Shutdown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrWorkerMeta {
    pub command: OcrWorkerCommand,
    pub width: u32,
    pub height: u32,
    pub mode: String,
    pub model_dir: String,
    pub winrt_lang: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrWorkerResponse {
    pub ok: bool,
    pub result: Option<OcrResult>,
    pub error: Option<String>,
}

struct OwnedSd {
    sd: PSECURITY_DESCRIPTOR,
    sa: SECURITY_ATTRIBUTES,
}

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
            .context("ConvertStringSecurityDescriptorToSecurityDescriptorW failed")?;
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

struct OwnedPipe(HANDLE);

impl Drop for OwnedPipe {
    fn drop(&mut self) {
        if self.0 != INVALID_HANDLE_VALUE && !self.0.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
            self.0 = INVALID_HANDLE_VALUE;
        }
    }
}

fn pipe_read_exact(h: HANDLE, buf: &mut [u8]) -> io::Result<()> {
    let mut off = 0;
    while off < buf.len() {
        let mut read = 0u32;
        unsafe {
            ReadFile(h, Some(&mut buf[off..]), Some(&mut read), None)
                .map_err(|e| io::Error::from_raw_os_error(e.code().0))?;
        }
        if read == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "pipe EOF"));
        }
        off += read as usize;
    }
    Ok(())
}

fn pipe_write_all(h: HANDLE, buf: &[u8]) -> io::Result<()> {
    let mut off = 0;
    while off < buf.len() {
        let mut written = 0u32;
        unsafe {
            WriteFile(h, Some(&buf[off..]), Some(&mut written), None)
                .map_err(|e| io::Error::from_raw_os_error(e.code().0))?;
        }
        if written == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "pipe write zero"));
        }
        off += written as usize;
    }
    Ok(())
}

fn read_response_from_pipe(h: HANDLE) -> Result<OcrWorkerResponse> {
    let mut len_buf = [0u8; 4];
    pipe_read_exact(h, &mut len_buf).context("read OCR response length")?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > 16 * 1024 * 1024 {
        bail!("invalid OCR response length {len}");
    }
    let mut buf = vec![0u8; len];
    pipe_read_exact(h, &mut buf).context("read OCR response body")?;
    let resp: OcrWorkerResponse = serde_json::from_slice(&buf).context("parse OCR response")?;
    Ok(resp)
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn enter() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            should_uninit: hr == S_OK || hr == S_FALSE,
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn create_ocr_pipe_instance(
    pipe_wide: &[u16],
    sa: &SECURITY_ATTRIBUTES,
) -> Result<OwnedPipe> {
    let pipe_h = unsafe {
        CreateNamedPipeW(
            PCWSTR(pipe_wide.as_ptr()),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            8,
            256 * 1024,
            16 * 1024 * 1024,
            0,
            Some(sa),
        )
    };
    if pipe_h == INVALID_HANDLE_VALUE {
        return Err(windows::core::Error::from_win32())
            .context("CreateNamedPipeW(ocr-worker) failed");
    }
    Ok(OwnedPipe(pipe_h))
}

/// Runs the `--ocr-worker` Named Pipe server, automatically exiting after `idle_secs`
/// of inactivity so ONNX Runtime & PP-OCRv4 models stay unloaded when idle.
pub fn run_ocr_worker_server(
    pipe_name: Option<&str>,
    idle_secs: u64,
    external_stop: Option<Arc<AtomicBool>>,
) -> Result<()> {
    let _com = ComGuard::enter();
    let pipe_name = pipe_name.unwrap_or(PIPE_NAME_OCR);
    let idle_timeout = Duration::from_secs(idle_secs.max(1));
    let pipe_wide: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
    let sec = OwnedSd::from_sddl(ETW_PIPE_SDDL)?;

    let mut manager: Option<OcrManager> = None;
    let mut manager_key: Option<(String, String, String)> = None;
    let mut last_activity = Instant::now();

    let ev_h = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
        .context("CreateEventW(ocr-worker) failed")?;
    let ev = OwnedPipe(ev_h);

    let mut next_pipe = Some(create_ocr_pipe_instance(&pipe_wide, &sec.sa)?);

    eprintln!(
        "[dangbei-ocr-worker] listening on {pipe_name} (idle_timeout={}s)",
        idle_timeout.as_secs()
    );

    loop {
        if external_stop
            .as_ref()
            .map(|s| s.load(Ordering::Acquire))
            .unwrap_or(false)
        {
            break;
        }
        if last_activity.elapsed() >= idle_timeout {
            eprintln!("[dangbei-ocr-worker] idle timeout reached, exiting cleanly");
            break;
        }

        let pipe_guard = match next_pipe.take() {
            Some(p) => p,
            None => create_ocr_pipe_instance(&pipe_wide, &sec.sa)?,
        };

        unsafe {
            let _ = ResetEvent(ev.0);
        }
        let mut ov = OVERLAPPED::default();
        ov.hEvent = ev.0;

        let connected = match unsafe { ConnectNamedPipe(pipe_guard.0, Some(&mut ov)) } {
            Ok(()) => true,
            Err(e) => {
                let win_err = unsafe { GetLastError() };
                if win_err == ERROR_PIPE_CONNECTED {
                    true
                } else if win_err == ERROR_IO_PENDING {
                    loop {
                        if external_stop
                            .as_ref()
                            .map(|s| s.load(Ordering::Acquire))
                            .unwrap_or(false)
                        {
                            unsafe {
                                let _ = CancelIoEx(pipe_guard.0, Some(&ov));
                            }
                            return Ok(());
                        }
                        let wait = unsafe { WaitForSingleObject(ev.0, 200) };
                        if wait == WAIT_OBJECT_0 {
                            let mut dummy = 0u32;
                            break unsafe {
                                GetOverlappedResult(pipe_guard.0, &ov, &mut dummy, true).is_ok()
                            };
                        } else if wait == WAIT_TIMEOUT {
                            if last_activity.elapsed() >= idle_timeout {
                                unsafe {
                                    let _ = CancelIoEx(pipe_guard.0, Some(&ov));
                                    let mut dummy = 0u32;
                                    let _ = GetOverlappedResult(pipe_guard.0, &ov, &mut dummy, true);
                                }
                                eprintln!(
                                    "[dangbei-ocr-worker] idle timeout reached, exiting cleanly"
                                );
                                return Ok(());
                            }
                        } else {
                            break false;
                        }
                    }
                } else {
                    eprintln!("[dangbei-ocr-worker] ConnectNamedPipe error: {e}");
                    false
                }
            }
        };

        if !connected {
            continue;
        }

        // Pre-create the next listening pipe instance BEFORE handling this client so
        // concurrent OCR requests never hit a listen gap / ERROR_FILE_NOT_FOUND.
        if next_pipe.is_none() {
            next_pipe = create_ocr_pipe_instance(&pipe_wide, &sec.sa).ok();
        }

        let outcome = handle_ocr_client_overlapped(
            pipe_guard.0,
            &mut manager,
            &mut manager_key,
            idle_timeout,
        );
        last_activity = Instant::now();

        unsafe {
            let _ = DisconnectNamedPipe(pipe_guard.0);
        }

        if let Ok(true) = outcome {
            eprintln!("[dangbei-ocr-worker] shutdown command received, exiting");
            break;
        }
    }

    if let Some(mgr) = manager.take() {
        mgr.unload();
    }
    let _ = &sec;
    Ok(())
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
            bail!("unexpected EOF reading OCR pipe");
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
            bail!("zero-byte write on OCR pipe");
        }
        off += n as usize;
    }
    Ok(())
}

fn handle_ocr_client_overlapped(
    h: HANDLE,
    manager: &mut Option<OcrManager>,
    manager_key: &mut Option<(String, String, String)>,
    idle_timeout: Duration,
) -> Result<bool> {
    let io_ev_h = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
    let io_ev = OwnedPipe(io_ev_h);

    let mut header = [0u8; 8];
    overlapped_read_exact(h, io_ev.0, &mut header)?;
    if header[0..4] != OCR_FRAME_MAGIC {
        bail!("invalid OCR frame magic");
    }
    let meta_len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if meta_len == 0 || meta_len > MAX_OCR_META_LEN {
        bail!("invalid OCR meta len {meta_len}");
    }
    let mut meta_bytes = vec![0u8; meta_len];
    overlapped_read_exact(h, io_ev.0, &mut meta_bytes)?;
    let meta: OcrWorkerMeta = serde_json::from_slice(&meta_bytes)?;

    let mut rgba_len_buf = [0u8; 4];
    overlapped_read_exact(h, io_ev.0, &mut rgba_len_buf)?;
    let rgba_len = u32::from_le_bytes(rgba_len_buf) as usize;
    if rgba_len > MAX_OCR_RGBA_LEN {
        bail!("OCR RGBA len too large: {rgba_len}");
    }
    let mut rgba = vec![0u8; rgba_len];
    if rgba_len > 0 {
        overlapped_read_exact(h, io_ev.0, &mut rgba)?;
    }

    let (resp, should_shutdown) = match meta.command {
        OcrWorkerCommand::Ping => (
            OcrWorkerResponse {
                ok: true,
                result: None,
                error: None,
            },
            false,
        ),
        OcrWorkerCommand::Shutdown => (
            OcrWorkerResponse {
                ok: true,
                result: None,
                error: None,
            },
            true,
        ),
        OcrWorkerCommand::Recognize => {
            let key = (
                meta.mode.clone(),
                meta.model_dir.clone(),
                meta.winrt_lang.clone(),
            );
            if manager.is_none() || manager_key.as_ref() != Some(&key) {
                let model_path = if meta.model_dir.trim().is_empty() {
                    None
                } else {
                    Some(Path::new(meta.model_dir.trim()))
                };
                let mgr = OcrManager::new(
                    OcrEngineMode::parse(&meta.mode),
                    ModelStore::new(model_path),
                    &meta.winrt_lang,
                    idle_timeout,
                );
                *manager = Some(mgr);
                *manager_key = Some(key);
            }
            let mgr = manager.as_ref().unwrap();
            match mgr.recognize_rgba(&rgba, meta.width, meta.height) {
                Ok(r) => (
                    OcrWorkerResponse {
                        ok: true,
                        result: Some(r),
                        error: None,
                    },
                    false,
                ),
                Err(e) => (
                    OcrWorkerResponse {
                        ok: false,
                        result: None,
                        error: Some(e.to_string()),
                    },
                    false,
                ),
            }
        }
    };

    let json = serde_json::to_vec(&resp)?;
    let len_bytes = (json.len() as u32).to_le_bytes();
    overlapped_write_all(h, io_ev.0, &len_bytes)?;
    overlapped_write_all(h, io_ev.0, &json)?;
    unsafe {
        let _ = FlushFileBuffers(h);
    }
    Ok(should_shutdown)
}

/// Client used by the tray / UI to communicate with `dangbei-suite.exe --ocr-worker`,
/// spawning it on demand so ONNX Runtime stays unloaded when idle.
pub struct OcrWorkerClient {
    pipe_name: String,
    spawn_lock: Mutex<()>,
}

impl Default for OcrWorkerClient {
    fn default() -> Self {
        Self::new(PIPE_NAME_OCR)
    }
}

impl OcrWorkerClient {
    pub fn new(pipe_name: impl Into<String>) -> Self {
        Self {
            pipe_name: pipe_name.into(),
            spawn_lock: Mutex::new(()),
        }
    }

    pub fn recognize(&self, image: &CapturedImage, cfg: &OcrConfig) -> Result<OcrResult> {
        let req = OcrWorkerMeta {
            command: OcrWorkerCommand::Recognize,
            width: image.width,
            height: image.height,
            mode: cfg.engine.clone(),
            model_dir: cfg.model_dir.clone(),
            winrt_lang: cfg.winrt_lang.clone(),
        };
        let resp = self.send_request(&req, &image.rgba, cfg.idle_unload_secs)?;
        if resp.ok {
            resp.result
                .ok_or_else(|| anyhow::anyhow!("OCR worker returned empty result"))
        } else {
            bail!(
                "{}",
                resp.error
                    .unwrap_or_else(|| "unknown OCR worker error".to_owned())
            )
        }
    }

    #[allow(dead_code)]
    pub fn ping_existing(&self) -> Result<bool> {
        let Some(handle) = self.try_connect(Duration::from_millis(100))? else {
            return Ok(false);
        };
        let req = OcrWorkerMeta {
            command: OcrWorkerCommand::Ping,
            width: 0,
            height: 0,
            mode: "auto".to_owned(),
            model_dir: String::new(),
            winrt_lang: "zh-Hans-CN".to_owned(),
        };
        let resp = send_over_handle(handle.0, &req, &[])?;
        Ok(resp.ok)
    }

    pub fn shutdown_if_running(&self) -> Result<()> {
        let h = self.try_connect(Duration::from_millis(150))?;
        let Some(handle) = h else {
            return Ok(());
        };
        let req = OcrWorkerMeta {
            command: OcrWorkerCommand::Shutdown,
            width: 0,
            height: 0,
            mode: "auto".to_owned(),
            model_dir: String::new(),
            winrt_lang: "zh-Hans-CN".to_owned(),
        };
        let _ = send_over_handle(handle.0, &req, &[]);
        Ok(())
    }

    fn send_request(
        &self,
        meta: &OcrWorkerMeta,
        rgba: &[u8],
        idle_secs: u64,
    ) -> Result<OcrWorkerResponse> {
        let handle = if let Some(h) = self.try_connect(Duration::from_millis(1500))? {
            h
        } else {
            let _guard = self.spawn_lock.lock().unwrap();
            if let Some(h) = self.try_connect(Duration::from_millis(1500))? {
                h
            } else {
                self.spawn_worker(idle_secs)?;
                self.connect_with_wait(Duration::from_secs(6))?
            }
        };
        send_over_handle(handle.0, meta, rgba)
    }

    fn spawn_worker(&self, idle_secs: u64) -> Result<()> {
        let exe = std::env::current_exe().context("current_exe failed")?;
        Command::new(exe)
            .arg("--ocr-worker")
            .arg("--pipe")
            .arg(&self.pipe_name)
            .arg("--idle-secs")
            .arg(idle_secs.max(1).to_string())
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("failed to spawn --ocr-worker subprocess")?;
        Ok(())
    }

    fn try_connect(&self, busy_wait: Duration) -> Result<Option<OwnedPipe>> {
        let wide: Vec<u16> = self.pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
        let deadline = Instant::now() + busy_wait;
        let mut backoff_ms = 50u64;

        loop {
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
                Ok(valid) if valid != INVALID_HANDLE_VALUE => return Ok(Some(OwnedPipe(valid))),
                _ => {
                    let err = unsafe { GetLastError() };
                    if err == ERROR_FILE_NOT_FOUND {
                        return Ok(None);
                    }
                    let now = Instant::now();
                    if now >= deadline {
                        return Ok(None);
                    }
                    if err == ERROR_PIPE_BUSY || err == ERROR_SEM_TIMEOUT {
                        let rem = deadline.saturating_duration_since(now).as_millis().max(1) as u64;
                        let wait_ms = backoff_ms.min(250).min(rem) as u32;
                        unsafe {
                            let _ = WaitNamedPipeW(PCWSTR(wide.as_ptr()), wait_ms);
                        }
                        backoff_ms = (backoff_ms * 2).min(250);
                    } else {
                        return Ok(None);
                    }
                }
            }
        }
    }

    fn connect_with_wait(&self, timeout: Duration) -> Result<OwnedPipe> {
        let deadline = Instant::now() + timeout;
        let mut backoff = 40u64;
        while Instant::now() < deadline {
            if let Some(h) = self.try_connect(Duration::from_millis(200))? {
                return Ok(h);
            }
            std::thread::sleep(Duration::from_millis(backoff));
            backoff = (backoff * 2).min(250);
        }
        bail!(
            "timed out waiting for OCR worker pipe {}",
            self.pipe_name
        )
    }
}

fn send_over_handle(h: HANDLE, meta: &OcrWorkerMeta, rgba: &[u8]) -> Result<OcrWorkerResponse> {
    let meta_json = serde_json::to_vec(meta)?;
    let mut pkt = Vec::with_capacity(8 + meta_json.len() + 4 + rgba.len());
    pkt.extend_from_slice(&OCR_FRAME_MAGIC);
    pkt.extend_from_slice(&(meta_json.len() as u32).to_le_bytes());
    pkt.extend_from_slice(&meta_json);
    pkt.extend_from_slice(&(rgba.len() as u32).to_le_bytes());
    pkt.extend_from_slice(rgba);
    pipe_write_all(h, &pkt).context("write OCR request")?;
    read_response_from_pipe(h)
}

/// Executes OCR keeping `onnxruntime.dll` 100% outside the tray process:
/// - If RapidOCR ONNX is selected/ready, uses the auto-exiting `--ocr-worker` subprocess.
/// - Otherwise uses Windows WinRT OCR directly (zero ORT/ONNX memory overhead), with worker fallback.
pub fn run_ocr_for_tray(
    image: &CapturedImage,
    cfg: &OcrConfig,
    worker: &OcrWorkerClient,
) -> Result<OcrResult> {
    let mode = OcrEngineMode::parse(&cfg.engine);
    let store = ModelStore::from_ocr_config(cfg);
    let use_worker = match mode {
        OcrEngineMode::RapidOcrOnly => true,
        OcrEngineMode::Auto => store.is_ready(),
        OcrEngineMode::WinRtOnly => false,
    };

    if use_worker {
        match worker.recognize(image, cfg) {
            Ok(res) => return Ok(res),
            Err(e) if mode == OcrEngineMode::RapidOcrOnly => return Err(e),
            Err(_) => {}
        }
    }

    let winrt = WinRtOcr::new(&cfg.winrt_lang).context("WinRT OCR init failed")?;
    winrt
        .recognize_rgba(&image.rgba, image.width, image.height)
        .map_err(|e| anyhow::anyhow!("{e}"))
}
