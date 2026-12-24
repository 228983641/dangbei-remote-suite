use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use core_proto::ipc::{Command, IpcError, PIPE_NAME_ETW, PipeFrame, PipeMessage};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_DATA,
    ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE,
    OPEN_EXISTING, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects};
use windows::core::PCWSTR;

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

/// Connects to `\\.\pipe\DangbeiRemoteSuiteEtw` (or a custom pipe path) using overlapped I/O
/// so concurrent reads and command writes never deadlock.
pub struct PipeClient {
    #[allow(dead_code)]
    pipe_name: String,
    handle: Arc<OwnedHandle>,
    stop_flag: Arc<AtomicBool>,
    stop_event: Arc<OwnedHandle>,
    write_lock: Mutex<()>,
    seq: AtomicU16,
    reader_thread: Mutex<Option<JoinHandle<()>>>,
}

impl PipeClient {
    /// Connects to the ETW pipe with `WaitNamedPipeW` + `100ms..2000ms` backoff on `ERROR_PIPE_BUSY`.
    pub fn connect(pipe_name: Option<&str>, timeout: Duration) -> Result<Self> {
        let pipe_name = pipe_name.unwrap_or(PIPE_NAME_ETW).to_owned();
        let wide: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
        let deadline = Instant::now() + timeout;
        let mut backoff_ms = 100u64;

        let handle = loop {
            let h = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    None,
                )
            };

            match h {
                Ok(valid) if valid != INVALID_HANDLE_VALUE => break valid,
                _ => {
                    let err = unsafe { GetLastError() };
                    let now = Instant::now();
                    if now >= deadline {
                        bail!(
                            "failed to connect to pipe {pipe_name} within {} ms (last win32 error: {})",
                            timeout.as_millis(),
                            err.0
                        );
                    }
                    let remaining_ms = deadline
                        .saturating_duration_since(now)
                        .as_millis()
                        .max(1) as u64;
                    if err == ERROR_PIPE_BUSY {
                        let wait_ms = backoff_ms.min(2000).min(remaining_ms) as u32;
                        unsafe {
                            let _ = WaitNamedPipeW(PCWSTR(wide.as_ptr()), wait_ms);
                        }
                        backoff_ms = (backoff_ms * 2).min(2000);
                    } else if err == ERROR_FILE_NOT_FOUND {
                        thread::sleep(Duration::from_millis(backoff_ms.min(250).min(remaining_ms)));
                        backoff_ms = (backoff_ms * 2).min(500);
                    } else {
                        bail!("CreateFileW({pipe_name}) failed with win32 error {}", err.0);
                    }
                }
            }
        };

        let stop_event_h = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .context("CreateEventW(stop) failed")?;

        Ok(Self {
            pipe_name,
            handle: Arc::new(OwnedHandle(handle)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            stop_event: Arc::new(OwnedHandle(stop_event_h)),
            write_lock: Mutex::new(()),
            seq: AtomicU16::new(1),
            reader_thread: Mutex::new(None),
        })
    }

    #[allow(dead_code)]
    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    #[allow(dead_code)]
    pub fn is_stopped(&self) -> bool {
        self.stop_flag.load(Ordering::Acquire)
    }

    pub fn send_command(&self, cmd: Command) -> Result<()> {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let frame = PipeFrame::new(seq, PipeMessage::Command(cmd));
        let bytes = frame.encode().context("encode pipe command")?;
        self.write_all(&bytes)
    }

    fn write_all(&self, data: &[u8]) -> Result<()> {
        let _guard = self.write_lock.lock().unwrap();
        let ev = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .context("CreateEventW(write) failed")?;
        let ev_guard = OwnedHandle(ev);

        let mut offset = 0usize;
        while offset < data.len() {
            unsafe {
                let _ = ResetEvent(ev_guard.0);
            }
            let mut ov = OVERLAPPED::default();
            ov.hEvent = ev_guard.0;
            let mut written = 0u32;
            let res = unsafe {
                WriteFile(
                    self.handle.0,
                    Some(&data[offset..]),
                    Some(&mut written),
                    Some(&mut ov),
                )
            };
            match res {
                Ok(()) => {
                    if written == 0 {
                        bail!("WriteFile wrote 0 bytes");
                    }
                    offset += written as usize;
                }
                Err(_) => {
                    let err = unsafe { GetLastError() };
                    if err == ERROR_IO_PENDING {
                        let wait_handles = [self.stop_event.0, ev_guard.0];
                        let w = unsafe { WaitForMultipleObjects(&wait_handles, false, 3000) };
                        if w == WAIT_OBJECT_0 {
                            unsafe {
                                let _ = CancelIoEx(self.handle.0, Some(&ov));
                            }
                            bail!("pipe write aborted by stop");
                        }
                        if w == WAIT_TIMEOUT {
                            unsafe {
                                let _ = CancelIoEx(self.handle.0, Some(&ov));
                            }
                            bail!("pipe write timed out");
                        }
                        let mut xfer = 0u32;
                        unsafe {
                            GetOverlappedResult(self.handle.0, &ov, &mut xfer, true)
                                .context("GetOverlappedResult(write) failed")?;
                        }
                        if xfer == 0 {
                            bail!("overlapped write transferred 0 bytes");
                        }
                        offset += xfer as usize;
                    } else {
                        bail!("WriteFile failed with win32 error {}", err.0);
                    }
                }
            }
        }
        Ok(())
    }

    /// Spawns a background reader thread invoking `on_frame` for each decoded `PipeFrame`
    /// and `on_disconnect` when the pipe closes or errors.
    pub fn start_reader<F, D>(&self, mut on_frame: F, on_disconnect: D) -> Result<()>
    where
        F: FnMut(PipeFrame) + Send + 'static,
        D: FnOnce(Option<String>) + Send + 'static,
    {
        let mut slot = self.reader_thread.lock().unwrap();
        if slot.is_some() {
            return Ok(());
        }

        let handle = Arc::clone(&self.handle);
        let stop_flag = Arc::clone(&self.stop_flag);
        let stop_event = Arc::clone(&self.stop_event);

        let read_ev = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .context("CreateEventW(read) failed")?;
        let read_ev_guard = OwnedHandle(read_ev);

        let jh = thread::Builder::new()
            .name("DangbeiEtwPipeReader".to_owned())
            .spawn(move || {
                let mut accum = Vec::<u8>::with_capacity(8192);
                let mut buf = [0u8; 4096];
                let mut disconnect_reason: Option<String> = None;

                while !stop_flag.load(Ordering::Acquire) {
                    unsafe {
                        let _ = ResetEvent(read_ev_guard.0);
                    }
                    let mut ov = OVERLAPPED::default();
                    ov.hEvent = read_ev_guard.0;

                    let res = unsafe {
                        ReadFile(
                            handle.0,
                            Some(&mut buf[..]),
                            None,
                            Some(&mut ov),
                        )
                    };

                    let bytes_read = match res {
                        Ok(()) => {
                            let mut n = 0u32;
                            if unsafe { GetOverlappedResult(handle.0, &ov, &mut n, true) }.is_err()
                            {
                                disconnect_reason = Some("pipe read failed".to_owned());
                                break;
                            }
                            n
                        }
                        Err(_) => {
                            let err = unsafe { GetLastError() };
                            if err == ERROR_IO_PENDING {
                                let handles = [stop_event.0, read_ev_guard.0];
                                let w = unsafe {
                                    WaitForMultipleObjects(&handles, false, u32::MAX)
                                };
                                if w == WAIT_OBJECT_0 || stop_flag.load(Ordering::Acquire) {
                                    unsafe {
                                        let _ = CancelIoEx(handle.0, Some(&ov));
                                        let mut dummy = 0u32;
                                        let _ =
                                            GetOverlappedResult(handle.0, &ov, &mut dummy, true);
                                    }
                                    break;
                                }
                                let mut n = 0u32;
                                if let Err(e) =
                                    unsafe { GetOverlappedResult(handle.0, &ov, &mut n, true) }
                                {
                                    disconnect_reason = Some(format!("pipe closed: {e}"));
                                    break;
                                }
                                n
                            } else if err == ERROR_BROKEN_PIPE
                                || err == ERROR_NO_DATA
                                || err == ERROR_PIPE_NOT_CONNECTED
                            {
                                disconnect_reason = Some("ETW helper disconnected".to_owned());
                                break;
                            } else {
                                disconnect_reason =
                                    Some(format!("ReadFile error {}", err.0));
                                break;
                            }
                        }
                    };

                    if bytes_read == 0 {
                        disconnect_reason = Some("EOF on ETW pipe".to_owned());
                        break;
                    }

                    accum.extend_from_slice(&buf[..bytes_read as usize]);
                    loop {
                        match PipeFrame::decode(&accum) {
                            Ok((frame, used)) => {
                                accum.drain(..used);
                                on_frame(frame);
                            }
                            Err(IpcError::Incomplete { .. }) => break,
                            Err(e) => {
                                disconnect_reason = Some(format!("corrupt ETW frame: {e}"));
                                stop_flag.store(true, Ordering::Release);
                                break;
                            }
                        }
                    }
                }

                let _ = &read_ev_guard;
                let _ = std::ptr::null::<c_void>();
                on_disconnect(disconnect_reason);
            })?;

        *slot = Some(jh);
        Ok(())
    }

    pub fn close(&self) {
        self.stop_flag.store(true, Ordering::Release);
        unsafe {
            let _ = SetEvent(self.stop_event.0);
        }
        if let Some(jh) = self.reader_thread.lock().unwrap().take() {
            let _ = jh.join();
        }
    }
}

impl Drop for PipeClient {
    fn drop(&mut self) {
        self.close();
    }
}

/// Quick non-blocking / short-timeout connectivity probe to `\\.\pipe\DangbeiRemoteSuiteEtw`.
pub fn can_connect_etw_pipe(pipe_name: Option<&str>) -> bool {
    let name = pipe_name.unwrap_or(PIPE_NAME_ETW);
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if WaitNamedPipeW(PCWSTR(wide.as_ptr()), 50).as_bool() {
            return true;
        }
        // WaitNamedPipeW returns FALSE if pipe doesn't exist OR if an instance is available?
        // WaitNamedPipeW returns TRUE when an instance is available to connect! If FALSE with ERROR_SEM_TIMEOUT, pipe exists but busy; ERROR_FILE_NOT_FOUND means no pipe.
        let err = GetLastError();
        err == ERROR_PIPE_BUSY || err.0 == 121 // ERROR_SEM_TIMEOUT
    }
}
