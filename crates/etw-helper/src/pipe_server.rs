use crate::etw::BthEtwSniffer;
use crate::security::PipeSecurity;
use core_proto::ipc::{
    Command, CommandAck, ETW_PIPE_SDDL, HeartbeatStats, IpcError, PIPE_NAME_ETW, PipeFrame,
    PipeMessage,
};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak, mpsc};
use std::thread::{self, JoinHandle};
use thiserror::Error;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_CONNECTED,
    ERROR_PIPE_NOT_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects};

const PIPE_OUT_BUFFER_SIZE: u32 = 64 * 1024;
const PIPE_IN_BUFFER_SIZE: u32 = 8 * 1024;
const PIPE_MAX_INSTANCES: u32 = 4;

#[derive(Debug, Error)]
pub enum PipeServerError {
    #[error("security descriptor error: {0}")]
    Security(#[from] windows::core::Error),
    #[error("pipe creation failed: {0}")]
    CreatePipe(windows::core::Error),
    #[error("thread spawn failed: {0}")]
    Spawn(#[from] std::io::Error),
}

pub trait CaptureController: Send + Sync + 'static {
    fn start_capture(&self) -> Result<(), (u32, String)>;
    fn stop_capture(&self) -> Result<(), (u32, String)>;
    fn stats(&self) -> HeartbeatStats;
}

pub struct EtwCaptureController {
    sniffer: Arc<BthEtwSniffer>,
}

impl EtwCaptureController {
    pub fn new(sniffer: Arc<BthEtwSniffer>) -> Self {
        Self { sniffer }
    }
}

impl CaptureController for EtwCaptureController {
    fn start_capture(&self) -> Result<(), (u32, String)> {
        self.sniffer
            .start()
            .map_err(|e| (e.win32_err(), e.to_string()))
    }

    fn stop_capture(&self) -> Result<(), (u32, String)> {
        self.sniffer.stop();
        Ok(())
    }

    fn stats(&self) -> HeartbeatStats {
        self.sniffer.stats()
    }
}

/// Thread-safe handle for pushing frames to connected Named Pipe clients.
#[derive(Clone)]
pub struct PipeBroadcaster {
    tx: mpsc::Sender<PipeMessage>,
    wake_event: Weak<OwnedEvent>,
}

impl PipeBroadcaster {
    pub fn send(&self, msg: PipeMessage) -> bool {
        let ok = self.tx.send(msg).is_ok();
        if ok {
            if let Some(ev) = self.wake_event.upgrade() {
                ev.set();
            }
        }
        ok
    }
}

struct OwnedEvent(HANDLE);

unsafe impl Send for OwnedEvent {}
unsafe impl Sync for OwnedEvent {}

impl OwnedEvent {
    fn new_manual_reset() -> Result<Self, windows::core::Error> {
        let h = unsafe { CreateEventW(None, true, false, PCWSTR::null())? };
        Ok(Self(h))
    }

    fn handle(&self) -> HANDLE {
        self.0
    }

    fn set(&self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = SetEvent(self.0);
            }
        }
    }

    fn reset(&self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = ResetEvent(self.0);
            }
        }
    }
}

impl Drop for OwnedEvent {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
            self.0 = INVALID_HANDLE_VALUE;
        }
    }
}

struct ActiveClient {
    handle: HANDLE,
    read_ov: Box<OVERLAPPED>,
    read_event: OwnedEvent,
    read_buf: Box<[u8; 4096]>,
    read_pending: bool,
    rx_accum: Vec<u8>,
}

impl ActiveClient {
    fn new(handle: HANDLE) -> Result<Self, windows::core::Error> {
        let read_event = OwnedEvent::new_manual_reset()?;
        let mut read_ov = Box::new(OVERLAPPED::default());
        read_ov.hEvent = read_event.handle();
        Ok(Self {
            handle,
            read_ov,
            read_event,
            read_buf: Box::new([0u8; 4096]),
            read_pending: false,
            rx_accum: Vec::with_capacity(512),
        })
    }

    fn close_cleanly(mut self) {
        if self.handle != INVALID_HANDLE_VALUE {
            if self.read_pending {
                unsafe {
                    let _ = CancelIoEx(self.handle, Some(&*self.read_ov));
                }
                let mut dummy = 0u32;
                unsafe {
                    let _ = GetOverlappedResult(self.handle, &*self.read_ov, &mut dummy, true);
                }
                self.read_pending = false;
            }
            unsafe {
                let _ = DisconnectNamedPipe(self.handle);
                let _ = CloseHandle(self.handle);
            }
            self.handle = INVALID_HANDLE_VALUE;
        }
    }
}

impl Drop for ActiveClient {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE {
            if self.read_pending {
                unsafe {
                    let _ = CancelIoEx(self.handle, Some(&*self.read_ov));
                }
                let mut dummy = 0u32;
                unsafe {
                    let _ = GetOverlappedResult(self.handle, &*self.read_ov, &mut dummy, true);
                }
            }
            unsafe {
                let _ = DisconnectNamedPipe(self.handle);
                let _ = CloseHandle(self.handle);
            }
            self.handle = INVALID_HANDLE_VALUE;
        }
    }
}

struct ListeningPipe {
    handle: HANDLE,
    ov: Box<OVERLAPPED>,
    event: OwnedEvent,
    pending: bool,
}

unsafe impl Send for ListeningPipe {}

impl ListeningPipe {
    fn create_and_listen(
        pipe_name_utf16: &[u16],
        sec: &mut PipeSecurity,
    ) -> Result<Self, windows::core::Error> {
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(pipe_name_utf16.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_MAX_INSTANCES,
                PIPE_OUT_BUFFER_SIZE,
                PIPE_IN_BUFFER_SIZE,
                0,
                Some(sec.as_security_attributes()),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(windows::core::Error::from_win32());
        }

        let event = OwnedEvent::new_manual_reset()?;
        let mut ov = Box::new(OVERLAPPED::default());
        ov.hEvent = event.handle();

        let mut lp = Self {
            handle,
            ov,
            event,
            pending: false,
        };
        lp.begin_connect()?;
        Ok(lp)
    }

    fn begin_connect(&mut self) -> Result<(), windows::core::Error> {
        self.event.reset();
        let res = unsafe { ConnectNamedPipe(self.handle, Some(&mut *self.ov)) };
        match res {
            Ok(()) => {
                // Connected immediately
                self.pending = false;
                self.event.set();
                Ok(())
            }
            Err(err) => {
                let win_err = unsafe { GetLastError() };
                if win_err == ERROR_IO_PENDING {
                    self.pending = true;
                    Ok(())
                } else if win_err == ERROR_PIPE_CONNECTED {
                    self.pending = false;
                    self.event.set();
                    Ok(())
                } else {
                    Err(err)
                }
            }
        }
    }

    fn into_handle(mut self) -> HANDLE {
        let h = self.handle;
        self.handle = INVALID_HANDLE_VALUE;
        self.pending = false;
        h
    }
}

impl Drop for ListeningPipe {
    fn drop(&mut self) {
        if self.handle != INVALID_HANDLE_VALUE {
            if self.pending {
                unsafe {
                    let _ = CancelIoEx(self.handle, Some(&*self.ov));
                }
                let mut dummy = 0u32;
                unsafe {
                    let _ = GetOverlappedResult(self.handle, &*self.ov, &mut dummy, true);
                }
            }
            unsafe {
                let _ = CloseHandle(self.handle);
            }
            self.handle = INVALID_HANDLE_VALUE;
        }
    }
}

#[allow(dead_code)]
pub struct PipeServer {
    pipe_name: String,
    stop_flag: Arc<AtomicBool>,
    shutdown_requested: Arc<AtomicBool>,
    stop_event: Arc<OwnedEvent>,
    wake_event: Arc<OwnedEvent>,
    outbound_tx: mpsc::Sender<PipeMessage>,
    thread: Option<JoinHandle<()>>,
}

impl PipeServer {
    pub fn start(
        pipe_name: Option<&str>,
        controller: Arc<dyn CaptureController>,
    ) -> Result<(Self, PipeBroadcaster), PipeServerError> {
        let pipe_name = pipe_name.unwrap_or(PIPE_NAME_ETW).to_owned();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let shutdown_requested = Arc::new(AtomicBool::new(false));
        let stop_event = Arc::new(OwnedEvent::new_manual_reset()?);
        let wake_event = Arc::new(OwnedEvent::new_manual_reset()?);
        let (outbound_tx, outbound_rx) = mpsc::channel::<PipeMessage>();

        let broadcaster = PipeBroadcaster {
            tx: outbound_tx.clone(),
            wake_event: Arc::downgrade(&wake_event),
        };

        // Create initial security descriptor + first listening pipe synchronously so callers
        // can immediately connect once `start` returns Ok.
        let mut sec = PipeSecurity::from_sddl(ETW_PIPE_SDDL)?;
        let pipe_wide: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
        let initial_listener = ListeningPipe::create_and_listen(&pipe_wide, &mut sec)
            .map_err(PipeServerError::CreatePipe)?;

        let stop_flag_t = Arc::clone(&stop_flag);
        let shutdown_t = Arc::clone(&shutdown_requested);
        let stop_ev_t = Arc::clone(&stop_event);
        let wake_ev_t = Arc::clone(&wake_event);

        let thread = thread::Builder::new()
            .name("DangbeiEtwPipeServer".to_owned())
            .spawn(move || {
                run_server_loop(
                    pipe_wide,
                    sec,
                    initial_listener,
                    controller,
                    outbound_rx,
                    stop_flag_t,
                    shutdown_t,
                    stop_ev_t,
                    wake_ev_t,
                );
            })?;

        Ok((
            Self {
                pipe_name,
                stop_flag,
                shutdown_requested,
                stop_event,
                wake_event,
                outbound_tx,
                thread: Some(thread),
            },
            broadcaster,
        ))
    }

    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    pub fn shutdown_requested(&self) -> bool {
        self.shutdown_requested.load(Ordering::Acquire)
    }

    #[allow(dead_code)]
    pub fn broadcaster(&self) -> PipeBroadcaster {
        PipeBroadcaster {
            tx: self.outbound_tx.clone(),
            wake_event: Arc::downgrade(&self.wake_event),
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        self.stop_event.set();
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }

    #[allow(dead_code)]
    pub fn join(mut self) {
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_server_loop(
    pipe_wide: Vec<u16>,
    mut sec: PipeSecurity,
    listener: ListeningPipe,
    controller: Arc<dyn CaptureController>,
    outbound_rx: mpsc::Receiver<PipeMessage>,
    stop_flag: Arc<AtomicBool>,
    shutdown_requested: Arc<AtomicBool>,
    stop_event: Arc<OwnedEvent>,
    wake_event: Arc<OwnedEvent>,
) {
    let mut seq: u16 = 0;
    let mut next_seq = || -> u16 {
        let cur = seq;
        seq = seq.wrapping_add(1);
        cur
    };

    let mut listener_opt = Some(listener);
    let mut active: Option<ActiveClient> = None;
    let mut shutdown_deadline: Option<std::time::Instant> = None;
    let write_event = match OwnedEvent::new_manual_reset() {
        Ok(e) => e,
        Err(_) => return,
    };

    while !stop_flag.load(Ordering::Acquire) {
        if let Some(dl) = shutdown_deadline {
            if active.is_none() || std::time::Instant::now() >= dl {
                shutdown_requested.store(true, Ordering::Release);
                stop_flag.store(true, Ordering::Release);
                break;
            }
        }

        // Ensure a listening instance is always ready so rapid disconnect/reconnect never hits ERROR_PIPE_BUSY.
        if listener_opt.is_none() && shutdown_deadline.is_none() {
            match ListeningPipe::create_and_listen(&pipe_wide, &mut sec) {
                Ok(lp) => listener_opt = Some(lp),
                Err(_) => {
                    thread::sleep(std::time::Duration::from_millis(20));
                    continue;
                }
            }
        }

        // Start async read on active client if not pending.
        if let Some(client) = active.as_mut() {
            if !client.read_pending {
                match start_or_complete_read(client) {
                    ReadStep::Data => {
                        match process_incoming_commands(
                            client,
                            &controller,
                            &write_event,
                            &stop_event,
                            &mut next_seq,
                        ) {
                            CommandOutcome::Continue => {}
                            CommandOutcome::CloseClient => {
                                if let Some(c) = active.take() {
                                    c.close_cleanly();
                                }
                            }
                            CommandOutcome::ShutdownPending => {
                                shutdown_deadline = Some(
                                    std::time::Instant::now()
                                        + std::time::Duration::from_millis(100),
                                );
                            }
                        }
                        continue;
                    }
                    ReadStep::Pending => {}
                    ReadStep::Disconnected => {
                        if let Some(c) = active.take() {
                            c.close_cleanly();
                        }
                        continue;
                    }
                }
            }
        }

        // Drain outbound messages if we have an active client; otherwise discard stale queued frames.
        if active.is_some() {
            let mut drop_client = false;
            while let Ok(msg) = outbound_rx.try_recv() {
                if let Some(client) = active.as_mut() {
                    let frame = PipeFrame::new(next_seq(), msg);
                    if let Ok(bytes) = frame.encode() {
                        if !write_all_overlapped(client.handle, &bytes, &write_event, &stop_event) {
                            drop_client = true;
                            break;
                        }
                    }
                }
            }
            if drop_client {
                if let Some(c) = active.take() {
                    c.close_cleanly();
                }
                continue;
            }
        } else {
            while outbound_rx.try_recv().is_ok() {}
        }

        wake_event.reset();
        // Re-check channel right after resetting wake_event to avoid missed wakeups.
        if active.is_some() {
            let mut has_more = false;
            while let Ok(msg) = outbound_rx.try_recv() {
                has_more = true;
                if let Some(client) = active.as_mut() {
                    let frame = PipeFrame::new(next_seq(), msg);
                    if let Ok(bytes) = frame.encode() {
                        if !write_all_overlapped(client.handle, &bytes, &write_event, &stop_event) {
                            if let Some(c) = active.take() {
                                c.close_cleanly();
                            }
                            break;
                        }
                    }
                }
            }
            if has_more {
                continue;
            }
        }

        // Build WaitForMultipleObjects handle list:
        // [0] stop_event, [1] wake_event, [2] listener.event, [3] active.read_event (optional)
        let mut wait_handles = Vec::with_capacity(4);
        wait_handles.push(stop_event.handle());
        wait_handles.push(wake_event.handle());
        if let Some(lp) = listener_opt.as_ref() {
            wait_handles.push(lp.event.handle());
        }
        let read_idx = if let Some(client) = active.as_ref() {
            wait_handles.push(client.read_event.handle());
            Some(wait_handles.len() - 1)
        } else {
            None
        };

        let wait_timeout_ms = match shutdown_deadline {
            Some(dl) => dl
                .saturating_duration_since(std::time::Instant::now())
                .as_millis()
                .clamp(1, 100) as u32,
            None => 1000,
        };
        let wait_res = unsafe { WaitForMultipleObjects(&wait_handles, false, wait_timeout_ms) };
        if stop_flag.load(Ordering::Acquire) {
            break;
        }
        if wait_res == WAIT_TIMEOUT {
            continue;
        }
        let idx = wait_res.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        if idx == 0 {
            break;
        } else if idx == 1 {
            continue;
        } else if idx == 2 {
            // New client connected on listener!
            if let Some(mut lp) = listener_opt.take() {
                let connected = if lp.pending {
                    let mut dummy = 0u32;
                    let ok = unsafe {
                        GetOverlappedResult(lp.handle, &*lp.ov, &mut dummy, true).is_ok()
                    };
                    lp.pending = false;
                    ok
                } else {
                    true
                };
                if connected {
                    let new_handle = lp.into_handle();
                    if let Some(old) = active.take() {
                        old.close_cleanly();
                    }
                    if let Ok(new_client) = ActiveClient::new(new_handle) {
                        active = Some(new_client);
                    } else {
                        unsafe {
                            let _ = DisconnectNamedPipe(new_handle);
                            let _ = CloseHandle(new_handle);
                        }
                    }
                }
            }
        } else if Some(idx) == read_idx {
            if let Some(client) = active.as_mut() {
                client.read_pending = false;
                let mut bytes_read = 0u32;
                let ok = unsafe {
                    GetOverlappedResult(client.handle, &*client.read_ov, &mut bytes_read, true)
                };
                match ok {
                    Ok(()) if bytes_read > 0 => {
                        client
                            .rx_accum
                            .extend_from_slice(&client.read_buf[..bytes_read as usize]);
                        match process_incoming_commands(
                            client,
                            &controller,
                            &write_event,
                            &stop_event,
                            &mut next_seq,
                        ) {
                            CommandOutcome::Continue => {}
                            CommandOutcome::CloseClient => {
                                if let Some(c) = active.take() {
                                    c.close_cleanly();
                                }
                            }
                            CommandOutcome::ShutdownPending => {
                                shutdown_deadline = Some(
                                    std::time::Instant::now()
                                        + std::time::Duration::from_millis(100),
                                );
                            }
                        }
                    }
                    _ => {
                        if let Some(c) = active.take() {
                            c.close_cleanly();
                        }
                    }
                }
            }
        }
    }

    if let Some(c) = active.take() {
        c.close_cleanly();
    }
    drop(listener_opt);
}

enum ReadStep {
    Data,
    Pending,
    Disconnected,
}

fn start_or_complete_read(client: &mut ActiveClient) -> ReadStep {
    client.read_event.reset();
    let res = unsafe {
        ReadFile(
            client.handle,
            Some(&mut client.read_buf[..]),
            None,
            Some(&mut *client.read_ov),
        )
    };
    match res {
        Ok(()) => {
            let mut bytes_read = 0u32;
            if unsafe { GetOverlappedResult(client.handle, &*client.read_ov, &mut bytes_read, true) }
                .is_ok()
                && bytes_read > 0
            {
                client
                    .rx_accum
                    .extend_from_slice(&client.read_buf[..bytes_read as usize]);
                ReadStep::Data
            } else {
                ReadStep::Disconnected
            }
        }
        Err(_) => {
            let err = unsafe { GetLastError() };
            if err == ERROR_IO_PENDING {
                client.read_pending = true;
                ReadStep::Pending
            } else if err == ERROR_BROKEN_PIPE || err == ERROR_NO_DATA || err == ERROR_PIPE_NOT_CONNECTED {
                ReadStep::Disconnected
            } else {
                ReadStep::Disconnected
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CommandOutcome {
    Continue,
    CloseClient,
    ShutdownPending,
}

fn process_incoming_commands(
    client: &mut ActiveClient,
    controller: &Arc<dyn CaptureController>,
    write_event: &OwnedEvent,
    stop_event: &OwnedEvent,
    next_seq: &mut impl FnMut() -> u16,
) -> CommandOutcome {
    let mut outcome = CommandOutcome::Continue;
    loop {
        match PipeFrame::decode(&client.rx_accum) {
            Ok((frame, used)) => {
                client.rx_accum.drain(..used);
                if let PipeMessage::Command(cmd) = frame.msg {
                    match handle_command(
                        client.handle,
                        cmd,
                        controller,
                        write_event,
                        stop_event,
                        next_seq,
                    ) {
                        CommandOutcome::Continue => {}
                        CommandOutcome::CloseClient => return CommandOutcome::CloseClient,
                        CommandOutcome::ShutdownPending => {
                            outcome = CommandOutcome::ShutdownPending;
                        }
                    }
                }
            }
            Err(IpcError::Incomplete { .. }) => return outcome,
            Err(_) => {
                // Corrupt frame stream -> drop client to resync cleanly
                return CommandOutcome::CloseClient;
            }
        }
    }
}

fn handle_command(
    handle: HANDLE,
    cmd: Command,
    controller: &Arc<dyn CaptureController>,
    write_event: &OwnedEvent,
    stop_event: &OwnedEvent,
    next_seq: &mut impl FnMut() -> u16,
) -> CommandOutcome {
    let mut extra_stats: Option<HeartbeatStats> = None;
    let mut is_shutdown = false;
    let ack = match cmd {
        Command::StartCapture => match controller.start_capture() {
            Ok(()) => CommandAck {
                cmd,
                ok: true,
                win32_err: 0,
                message: "capture started".to_owned(),
            },
            Err((err, msg)) => CommandAck {
                cmd,
                ok: false,
                win32_err: err,
                message: msg,
            },
        },
        Command::StopCapture => match controller.stop_capture() {
            Ok(()) => CommandAck {
                cmd,
                ok: true,
                win32_err: 0,
                message: "capture stopped".to_owned(),
            },
            Err((err, msg)) => CommandAck {
                cmd,
                ok: false,
                win32_err: err,
                message: msg,
            },
        },
        Command::GetStats => {
            extra_stats = Some(controller.stats());
            CommandAck {
                cmd,
                ok: true,
                win32_err: 0,
                message: "ok".to_owned(),
            }
        }
        Command::Ping => CommandAck {
            cmd,
            ok: true,
            win32_err: 0,
            message: "pong".to_owned(),
        },
        Command::Shutdown => {
            let _ = controller.stop_capture();
            is_shutdown = true;
            CommandAck {
                cmd,
                ok: true,
                win32_err: 0,
                message: "shutting down".to_owned(),
            }
        }
    };

    if let Ok(bytes) = PipeFrame::new(next_seq(), PipeMessage::CommandAck(ack)).encode() {
        if !write_all_overlapped(handle, &bytes, write_event, stop_event) {
            return CommandOutcome::CloseClient;
        }
    }
    if let Some(stats) = extra_stats {
        if let Ok(bytes) = PipeFrame::new(next_seq(), PipeMessage::HeartbeatStats(stats)).encode() {
            if !write_all_overlapped(handle, &bytes, write_event, stop_event) {
                return CommandOutcome::CloseClient;
            }
        }
    }
    if is_shutdown {
        CommandOutcome::ShutdownPending
    } else {
        CommandOutcome::Continue
    }
}

fn write_all_overlapped(
    handle: HANDLE,
    data: &[u8],
    write_event: &OwnedEvent,
    stop_event: &OwnedEvent,
) -> bool {
    let mut offset = 0usize;
    while offset < data.len() {
        write_event.reset();
        let mut ov = Box::new(OVERLAPPED::default());
        ov.hEvent = write_event.handle();
        let chunk = &data[offset..];
        let res = unsafe {
            WriteFile(
                handle,
                Some(chunk),
                None,
                Some(&mut *ov as *mut OVERLAPPED),
            )
        };
        let written = match res {
            Ok(()) => {
                let mut n = 0u32;
                if unsafe { GetOverlappedResult(handle, &*ov, &mut n, true) }.is_err() {
                    return false;
                }
                n as usize
            }
            Err(_) => {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    return false;
                }
                let handles = [stop_event.handle(), write_event.handle()];
                let w = unsafe { WaitForMultipleObjects(&handles, false, 2000) };
                if w == WAIT_OBJECT_0 || w == WAIT_TIMEOUT {
                    unsafe {
                        let _ = CancelIoEx(handle, Some(&*ov as *const OVERLAPPED));
                    }
                    let mut dummy = 0u32;
                    unsafe {
                        let _ = GetOverlappedResult(handle, &*ov, &mut dummy, true);
                    }
                    return false;
                }
                let mut n = 0u32;
                if unsafe { GetOverlappedResult(handle, &*ov, &mut n, true) }.is_err() {
                    return false;
                }
                n as usize
            }
        };
        if written == 0 {
            return false;
        }
        offset += written;
    }
    true
}

#[allow(dead_code)]
fn _unused(_: *const c_void) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::sync::atomic::AtomicU64;

    struct MockController {
        starts: AtomicU64,
        stops: AtomicU64,
        capturing: AtomicBool,
    }

    impl MockController {
        fn new() -> Self {
            Self {
                starts: AtomicU64::new(0),
                stops: AtomicU64::new(0),
                capturing: AtomicBool::new(false),
            }
        }
    }

    impl CaptureController for MockController {
        fn start_capture(&self) -> Result<(), (u32, String)> {
            self.starts.fetch_add(1, Ordering::Relaxed);
            self.capturing.store(true, Ordering::Release);
            Ok(())
        }

        fn stop_capture(&self) -> Result<(), (u32, String)> {
            self.stops.fetch_add(1, Ordering::Relaxed);
            self.capturing.store(false, Ordering::Release);
            Ok(())
        }

        fn stats(&self) -> HeartbeatStats {
            HeartbeatStats {
                voice_frames: 42,
                truncated_frames: 1,
                key_reports: 7,
                events: 100,
                capturing: self.capturing.load(Ordering::Acquire),
            }
        }
    }

    fn unique_test_pipe() -> String {
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!(r"\\.\pipe\DangbeiRemoteSuiteEtwTest_{pid}_{nanos}")
    }

    #[test]
    fn live_named_pipe_roundtrip_injection_and_reconnect() {
        let pipe_name = unique_test_pipe();
        let controller = Arc::new(MockController::new());
        let (server, broadcaster) =
            PipeServer::start(Some(&pipe_name), controller.clone()).expect("start pipe server");

        // 1. Connect client 1
        let mut client1 = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&pipe_name)
            .expect("connect client1");

        // Ping -> CommandAck
        PipeFrame::new(1, PipeMessage::Command(Command::Ping))
            .write_to(&mut client1)
            .unwrap();
        let ack = PipeFrame::read_from(&mut client1).unwrap();
        assert_eq!(
            ack.msg,
            PipeMessage::CommandAck(CommandAck {
                cmd: Command::Ping,
                ok: true,
                win32_err: 0,
                message: "pong".to_owned(),
            })
        );

        // StartCapture + GetStats -> CommandAck + HeartbeatStats
        PipeFrame::new(2, PipeMessage::Command(Command::StartCapture))
            .write_to(&mut client1)
            .unwrap();
        let start_ack = PipeFrame::read_from(&mut client1).unwrap();
        assert!(matches!(
            start_ack.msg,
            PipeMessage::CommandAck(CommandAck {
                cmd: Command::StartCapture,
                ok: true,
                ..
            })
        ));

        PipeFrame::new(3, PipeMessage::Command(Command::GetStats))
            .write_to(&mut client1)
            .unwrap();
        let stats_ack = PipeFrame::read_from(&mut client1).unwrap();
        assert!(matches!(
            stats_ack.msg,
            PipeMessage::CommandAck(CommandAck {
                cmd: Command::GetStats,
                ok: true,
                ..
            })
        ));
        let stats_frame = PipeFrame::read_from(&mut client1).unwrap();
        assert_eq!(
            stats_frame.msg,
            PipeMessage::HeartbeatStats(HeartbeatStats {
                voice_frames: 42,
                truncated_frames: 1,
                key_reports: 7,
                events: 100,
                capturing: true,
            })
        );

        // Injected Voice60 / Key8 / Consumer6 forwarding
        let voice = [0xABu8; 60];
        let key8 = [0x00, 0x00, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00];
        let cc6 = [0x23, 0x02, 0x00, 0x00, 0x00, 0x00];
        assert!(broadcaster.send(PipeMessage::Voice60(voice)));
        assert!(broadcaster.send(PipeMessage::Key8(key8)));
        assert!(broadcaster.send(PipeMessage::Consumer6(cc6)));

        assert_eq!(
            PipeFrame::read_from(&mut client1).unwrap().msg,
            PipeMessage::Voice60(voice)
        );
        assert_eq!(
            PipeFrame::read_from(&mut client1).unwrap().msg,
            PipeMessage::Key8(key8)
        );
        assert_eq!(
            PipeFrame::read_from(&mut client1).unwrap().msg,
            PipeMessage::Consumer6(cc6)
        );

        // 2. Disconnect and immediately reconnect without ERROR_PIPE_BUSY!
        drop(client1);
        let mut client2 = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&pipe_name)
            .expect("reconnect client2 immediately without ERROR_PIPE_BUSY");

        PipeFrame::new(1, PipeMessage::Command(Command::Ping))
            .write_to(&mut client2)
            .unwrap();
        let ack2 = PipeFrame::read_from(&mut client2).unwrap();
        assert!(matches!(
            ack2.msg,
            PipeMessage::CommandAck(CommandAck {
                cmd: Command::Ping,
                ok: true,
                ..
            })
        ));

        // 3. Shutdown command cleanly stops server
        PipeFrame::new(2, PipeMessage::Command(Command::Shutdown))
            .write_to(&mut client2)
            .unwrap();
        let shutdown_ack = PipeFrame::read_from(&mut client2).unwrap();
        assert!(matches!(
            shutdown_ack.msg,
            PipeMessage::CommandAck(CommandAck {
                cmd: Command::Shutdown,
                ok: true,
                ..
            })
        ));
        drop(client2);

        server.join();
        assert_eq!(controller.starts.load(Ordering::Relaxed), 1);
        assert_eq!(controller.stops.load(Ordering::Relaxed), 1);
    }
}
