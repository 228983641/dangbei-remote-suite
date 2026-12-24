use core_proto::ipc::{HeartbeatStats, PipeMessage};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use thiserror::Error;
use windows::core::{GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_SUCCESS, ERROR_WMI_INSTANCE_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Diagnostics::Etw::{
    CloseTrace, CONTROLTRACE_HANDLE, ControlTraceW, EVENT_CONTROL_CODE_ENABLE_PROVIDER,
    EVENT_RECORD, EVENT_TRACE_CONTROL_FLUSH, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW,
    EVENT_TRACE_PROPERTIES, EVENT_TRACE_REAL_TIME_MODE, EnableTraceEx2, OpenTraceW,
    PROCESS_TRACE_MODE_EVENT_RECORD, PROCESS_TRACE_MODE_REAL_TIME, PROCESSTRACE_HANDLE,
    ProcessTrace, StartTraceW, TRACE_LEVEL_VERBOSE, WNODE_FLAG_TRACED_GUID,
};

pub const DEFAULT_ETW_SESSION_NAME: &str = "DangbeiRemoteSuiteETW";

/// `{8A1F9517-3A8C-4A9E-A018-4F17A200F277}` Microsoft-Windows-BTH-BTHPORT
pub const BTHPORT_GUID: GUID = GUID::from_values(
    0x8A1F9517,
    0x3A8C,
    0x4A9E,
    [0xA0, 0x18, 0x4F, 0x17, 0xA2, 0x00, 0xF2, 0x77],
);

/// L2CAP len=63 (0x003F), CID=0x0004 (ATT), ATT Notify (0x1B), handle=0x0033
pub const DANGBEI_VOICE_NEEDLE: [u8; 7] = [0x3F, 0x00, 0x04, 0x00, 0x1B, 0x33, 0x00];
/// L2CAP len=11 (0x000B), CID=0x0004 (ATT), ATT Notify (0x1B), handle=0x002F (Keyboard 8B)
pub const DANGBEI_KBD_NEEDLE: [u8; 7] = [0x0B, 0x00, 0x04, 0x00, 0x1B, 0x2F, 0x00];
/// L2CAP len=9 (0x0009), CID=0x0004 (ATT), ATT Notify (0x1B), handle=0x003A (Consumer Control 6B)
pub const DANGBEI_CC_NEEDLE: [u8; 7] = [0x09, 0x00, 0x04, 0x00, 0x1B, 0x3A, 0x00];
/// Generic ATT Notify marker: CID=0x0004 + opcode=0x1B
pub const ATT_NOTIFY_MARKER: [u8; 3] = [0x04, 0x00, 0x1B];

const INVALID_PROCESSTRACE_HANDLE: u64 = u64::MAX;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedEtwPacket {
    Voice60([u8; 60]),
    TruncatedVoice,
    Key8([u8; 8]),
    Consumer6([u8; 6]),
    RawNotify { handle: u16, payload: Vec<u8> },
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Pure, testable ETW payload parser matching `src/etw_hci.py`.
pub fn parse_etw_payload(raw: &[u8]) -> Option<ParsedEtwPacket> {
    if raw.len() < 7 {
        return None;
    }

    if let Some(idx) = find_subslice(raw, &DANGBEI_VOICE_NEEDLE) {
        let start = idx + DANGBEI_VOICE_NEEDLE.len();
        let avail = raw.len().saturating_sub(start);
        if avail >= 60 {
            let mut frame = [0u8; 60];
            frame.copy_from_slice(&raw[start..start + 60]);
            return Some(ParsedEtwPacket::Voice60(frame));
        } else {
            return Some(ParsedEtwPacket::TruncatedVoice);
        }
    }

    if let Some(kidx) = find_subslice(raw, &DANGBEI_KBD_NEEDLE) {
        let start = kidx + DANGBEI_KBD_NEEDLE.len();
        if raw.len() >= start + 8 {
            let mut report = [0u8; 8];
            report.copy_from_slice(&raw[start..start + 8]);
            return Some(ParsedEtwPacket::Key8(report));
        }
    }

    if let Some(cidx) = find_subslice(raw, &DANGBEI_CC_NEEDLE) {
        let start = cidx + DANGBEI_CC_NEEDLE.len();
        if raw.len() >= start + 6 {
            let mut report = [0u8; 6];
            report.copy_from_slice(&raw[start..start + 6]);
            return Some(ParsedEtwPacket::Consumer6(report));
        }
    }

    if let Some(midx) = find_subslice(raw, &ATT_NOTIFY_MARKER) {
        if midx >= 2 && raw.len() >= midx + 6 {
            let l2len = u16::from_le_bytes([raw[midx - 2], raw[midx - 1]]) as usize;
            let hnd = u16::from_le_bytes([raw[midx + 3], raw[midx + 4]]);
            if l2len >= 4 {
                let plen = l2len - 3;
                if (1..=20).contains(&plen)
                    && !matches!(hnd, 0x002F | 0x0033 | 0x003A)
                    && raw.len() >= midx + 5 + plen
                {
                    let payload = &raw[midx + 5..midx + 5 + plen];
                    if payload.iter().any(|&b| b != 0) {
                        return Some(ParsedEtwPacket::RawNotify {
                            handle: hnd,
                            payload: payload.to_vec(),
                        });
                    }
                }
            }
        }
    }

    None
}

#[derive(Debug, Error)]
pub enum EtwError {
    #[error("StartTraceW failed with Win32 error {0} (elevated privileges required)")]
    StartTraceFailed(u32),
    #[error("EnableTraceEx2 failed with Win32 error {0}")]
    EnableTraceFailed(u32),
    #[error("OpenTraceW failed with Win32 error {0}")]
    OpenTraceFailed(u32),
}

impl EtwError {
    pub fn win32_err(&self) -> u32 {
        match *self {
            Self::StartTraceFailed(e) | Self::EnableTraceFailed(e) | Self::OpenTraceFailed(e) => e,
        }
    }
}

struct TracePropsBuffer {
    buf: Vec<u8>,
}

impl TracePropsBuffer {
    fn new(session_name: &str) -> Self {
        let name_utf16: Vec<u16> = session_name.encode_utf16().chain(std::iter::once(0)).collect();
        let name_bytes_len = name_utf16.len() * 2;
        let props_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
        let total_size = props_size + name_bytes_len + 64;
        let mut buf = vec![0u8; total_size];

        unsafe {
            let props = &mut *(buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES);
            props.Wnode.BufferSize = total_size as u32;
            props.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
            props.Wnode.ClientContext = 1;
            props.BufferSize = 4;
            props.MinimumBuffers = 8;
            props.MaximumBuffers = 64;
            props.LogFileMode = EVENT_TRACE_REAL_TIME_MODE;
            props.FlushTimer = 1;
            props.LoggerNameOffset = props_size as u32;

            let dst = buf.as_mut_ptr().add(props_size) as *mut u16;
            std::ptr::copy_nonoverlapping(name_utf16.as_ptr(), dst, name_utf16.len());
        }

        Self { buf }
    }

    fn as_mut_ptr(&mut self) -> *mut EVENT_TRACE_PROPERTIES {
        self.buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES
    }

    fn reset_for_flush(&mut self) {
        let total_size = self.buf.len() as u32;
        let props_size = std::mem::size_of::<EVENT_TRACE_PROPERTIES>() as u32;
        unsafe {
            let props = &mut *(self.buf.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES);
            props.Wnode.BufferSize = total_size;
            props.LoggerNameOffset = props_size;
        }
    }
}

#[derive(Default)]
struct SharedStats {
    voice_frames: AtomicU64,
    truncated_frames: AtomicU64,
    key_reports: AtomicU64,
    events: AtomicU64,
    truncated_warned: AtomicBool,
    capturing: AtomicBool,
}

impl SharedStats {
    fn reset_for_start(&self) {
        self.voice_frames.store(0, Ordering::Relaxed);
        self.truncated_frames.store(0, Ordering::Relaxed);
        self.key_reports.store(0, Ordering::Relaxed);
        self.events.store(0, Ordering::Relaxed);
        self.truncated_warned.store(false, Ordering::Release);
    }

    fn snapshot(&self) -> HeartbeatStats {
        HeartbeatStats {
            voice_frames: self.voice_frames.load(Ordering::Relaxed),
            truncated_frames: self.truncated_frames.load(Ordering::Relaxed),
            key_reports: self.key_reports.load(Ordering::Relaxed),
            events: self.events.load(Ordering::Relaxed),
            capturing: self.capturing.load(Ordering::Acquire),
        }
    }
}

struct CallbackContext {
    stop_flag: Arc<AtomicBool>,
    stats: Arc<SharedStats>,
    emit: Box<dyn Fn(PipeMessage) + Send + Sync>,
}

unsafe extern "system" fn etw_event_record_callback(record: *mut EVENT_RECORD) {
    if record.is_null() {
        return;
    }
    let rec = unsafe { &*record };
    if rec.UserContext.is_null() {
        return;
    }
    let ctx = unsafe { &*(rec.UserContext as *const CallbackContext) };
    if ctx.stop_flag.load(Ordering::Acquire) {
        return;
    }
    let ulen = rec.UserDataLength as usize;
    if ulen < 7 || rec.UserData.is_null() {
        return;
    }
    ctx.stats.events.fetch_add(1, Ordering::Relaxed);
    let raw = unsafe { std::slice::from_raw_parts(rec.UserData as *const u8, ulen) };

    match parse_etw_payload(raw) {
        Some(ParsedEtwPacket::Voice60(frame)) => {
            ctx.stats.voice_frames.fetch_add(1, Ordering::Relaxed);
            (ctx.emit)(PipeMessage::Voice60(frame));
        }
        Some(ParsedEtwPacket::TruncatedVoice) => {
            ctx.stats.truncated_frames.fetch_add(1, Ordering::Relaxed);
            if !ctx.stats.truncated_warned.swap(true, Ordering::AcqRel) {
                (ctx.emit)(PipeMessage::TruncatedWarning);
            }
        }
        Some(ParsedEtwPacket::Key8(report)) => {
            ctx.stats.key_reports.fetch_add(1, Ordering::Relaxed);
            (ctx.emit)(PipeMessage::Key8(report));
        }
        Some(ParsedEtwPacket::Consumer6(report)) => {
            ctx.stats.key_reports.fetch_add(1, Ordering::Relaxed);
            (ctx.emit)(PipeMessage::Consumer6(report));
        }
        Some(ParsedEtwPacket::RawNotify { handle, payload }) => {
            ctx.stats.key_reports.fetch_add(1, Ordering::Relaxed);
            (ctx.emit)(PipeMessage::RawNotify { handle, payload });
        }
        None => {}
    }
}

unsafe extern "system" fn etw_buffer_callback(logfile: *mut EVENT_TRACE_LOGFILEW) -> u32 {
    if logfile.is_null() {
        return 0;
    }
    let lf = unsafe { &*logfile };
    if lf.Context.is_null() {
        return 1;
    }
    let ctx = unsafe { &*(lf.Context as *const CallbackContext) };
    if ctx.stop_flag.load(Ordering::Acquire) {
        0
    } else {
        1
    }
}

/// Real-time kernel-memory ETW sniffer for `Microsoft-Windows-BTH-BTHPORT`.
pub struct BthEtwSniffer {
    session_name: String,
    stop_flag: Arc<AtomicBool>,
    stats: Arc<SharedStats>,
    session_handle: Arc<AtomicU64>,
    trace_handle: Arc<AtomicU64>,
    threads: Mutex<(Option<JoinHandle<()>>, Option<JoinHandle<()>>)>,
    emit: Arc<dyn Fn(PipeMessage) + Send + Sync>,
}

impl BthEtwSniffer {
    pub fn new(
        session_name: impl Into<String>,
        emit: impl Fn(PipeMessage) + Send + Sync + 'static,
    ) -> Self {
        Self {
            session_name: session_name.into(),
            stop_flag: Arc::new(AtomicBool::new(false)),
            stats: Arc::new(SharedStats::default()),
            session_handle: Arc::new(AtomicU64::new(0)),
            trace_handle: Arc::new(AtomicU64::new(INVALID_PROCESSTRACE_HANDLE)),
            threads: Mutex::new((None, None)),
            emit: Arc::new(emit),
        }
    }

    pub fn stats(&self) -> HeartbeatStats {
        self.stats.snapshot()
    }

    pub fn is_capturing(&self) -> bool {
        self.stats.capturing.load(Ordering::Acquire)
    }

    pub fn stop_existing_session(&self) {
        let name_wide: Vec<u16> = self
            .session_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut props = TracePropsBuffer::new(&self.session_name);
        let rc = unsafe {
            ControlTraceW(
                CONTROLTRACE_HANDLE::default(),
                PCWSTR(name_wide.as_ptr()),
                props.as_mut_ptr(),
                EVENT_TRACE_CONTROL_STOP,
            )
        };
        if rc != ERROR_SUCCESS && rc != ERROR_WMI_INSTANCE_NOT_FOUND {
            // Best-effort cleanup; StartTraceW will report real permission/state errors.
        }
    }

    pub fn start(&self) -> Result<(), EtwError> {
        if self.is_capturing() {
            return Ok(());
        }
        self.stop_flag.store(false, Ordering::Release);
        self.stats.reset_for_start();

        // Always stop any stale session before StartTraceW to avoid ERROR_ALREADY_EXISTS (183).
        self.stop_existing_session();
        thread::sleep(Duration::from_millis(150));

        let name_wide: Vec<u16> = self
            .session_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut props = TracePropsBuffer::new(&self.session_name);
        let mut sess = CONTROLTRACE_HANDLE::default();

        let rc = unsafe {
            StartTraceW(
                &mut sess,
                PCWSTR(name_wide.as_ptr()),
                props.as_mut_ptr(),
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(EtwError::StartTraceFailed(rc.0));
        }
        self.session_handle.store(sess.Value, Ordering::Release);

        let rc = unsafe {
            EnableTraceEx2(
                sess,
                &BTHPORT_GUID,
                EVENT_CONTROL_CODE_ENABLE_PROVIDER.0,
                TRACE_LEVEL_VERBOSE as u8,
                0xFFFF_FFFF_FFFF_FFFF,
                0,
                0,
                None,
            )
        };
        if rc != ERROR_SUCCESS {
            self.stop();
            return Err(EtwError::EnableTraceFailed(rc.0));
        }

        // Verify OpenTraceW before launching background threads so errors return synchronously.
        let mut ctx = Box::new(CallbackContext {
            stop_flag: Arc::clone(&self.stop_flag),
            stats: Arc::clone(&self.stats),
            emit: {
                let emit = Arc::clone(&self.emit);
                Box::new(move |m| emit(m))
            },
        });
        let ctx_ptr = &mut *ctx as *mut CallbackContext as *mut std::ffi::c_void;

        let mut logger_name_buf = name_wide;
        let mut logfile = EVENT_TRACE_LOGFILEW::default();
        logfile.LoggerName = PWSTR(logger_name_buf.as_mut_ptr());
        logfile.Anonymous1.ProcessTraceMode =
            PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        logfile.Anonymous2.EventRecordCallback = Some(etw_event_record_callback);
        logfile.BufferCallback = Some(etw_buffer_callback);
        logfile.Context = ctx_ptr;

        let trace = unsafe { OpenTraceW(&mut logfile) };
        if trace.Value == INVALID_PROCESSTRACE_HANDLE {
            let err = unsafe { windows::Win32::Foundation::GetLastError().0 };
            self.stop();
            return Err(EtwError::OpenTraceFailed(err));
        }
        self.trace_handle.store(trace.Value, Ordering::Release);
        self.stats.capturing.store(true, Ordering::Release);

        let stop_reader = Arc::clone(&self.stop_flag);
        let stats_reader = Arc::clone(&self.stats);
        let trace_reader = Arc::clone(&self.trace_handle);
        let reader_thread = thread::Builder::new()
            .name("BthEtwReader".to_owned())
            .spawn(move || {
                // Keep `ctx` and `logger_name_buf` alive across the entire ProcessTrace call.
                let _keep_ctx = ctx;
                let _keep_name = logger_name_buf;
                let handles = [PROCESSTRACE_HANDLE { Value: trace.Value }];
                unsafe {
                    let _ = ProcessTrace(&handles, None, None);
                }
                let _ = stop_reader;
                trace_reader.store(INVALID_PROCESSTRACE_HANDLE, Ordering::Release);
                stats_reader.capturing.store(false, Ordering::Release);
            })
            .expect("spawn BthEtwReader");

        let stop_flush = Arc::clone(&self.stop_flag);
        let stats_flush = Arc::clone(&self.stats);
        let sess_flush = Arc::clone(&self.session_handle);
        let sess_name_flush = self.session_name.clone();
        let flush_thread = thread::Builder::new()
            .name("BthEtwFlusher".to_owned())
            .spawn(move || {
                let mut flush_props = TracePropsBuffer::new(&sess_name_flush);
                while !stop_flush.load(Ordering::Acquire) && stats_flush.capturing.load(Ordering::Acquire)
                {
                    thread::sleep(Duration::from_millis(40));
                    if stop_flush.load(Ordering::Acquire) {
                        break;
                    }
                    let val = sess_flush.load(Ordering::Acquire);
                    if val == 0 {
                        break;
                    }
                    flush_props.reset_for_flush();
                    unsafe {
                        let _ = ControlTraceW(
                            CONTROLTRACE_HANDLE { Value: val },
                            PCWSTR::null(),
                            flush_props.as_mut_ptr(),
                            EVENT_TRACE_CONTROL_FLUSH,
                        );
                    }
                }
            })
            .expect("spawn BthEtwFlusher");

        let mut guard = self.threads.lock().unwrap();
        *guard = (Some(reader_thread), Some(flush_thread));
        Ok(())
    }

    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
        self.stats.capturing.store(false, Ordering::Release);

        let trace_val = self
            .trace_handle
            .swap(INVALID_PROCESSTRACE_HANDLE, Ordering::AcqRel);
        if trace_val != INVALID_PROCESSTRACE_HANDLE {
            unsafe {
                let _ = CloseTrace(PROCESSTRACE_HANDLE { Value: trace_val });
            }
        }

        self.stop_existing_session();
        self.session_handle.store(0, Ordering::Release);

        let (reader, flusher) = {
            let mut guard = self.threads.lock().unwrap();
            (guard.0.take(), guard.1.take())
        };
        if let Some(h) = flusher {
            let _ = h.join();
        }
        if let Some(h) = reader {
            let _ = h.join();
        }
    }
}

impl Drop for BthEtwSniffer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(dead_code)]
fn _win32_err(code: u32) -> WIN32_ERROR {
    WIN32_ERROR(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_voice60_and_truncated_voice() {
        let mut raw = vec![0xAA, 0xBB];
        raw.extend_from_slice(&DANGBEI_VOICE_NEEDLE);
        let payload: Vec<u8> = (0u8..60).collect();
        raw.extend_from_slice(&payload);

        let parsed = parse_etw_payload(&raw);
        let mut expected = [0u8; 60];
        expected.copy_from_slice(&payload);
        assert_eq!(parsed, Some(ParsedEtwPacket::Voice60(expected)));

        // Truncated voice frame (e.g., EtwLogSensitiveData unset -> only 12 bytes after needle)
        let mut trunc = vec![0x01, 0x02];
        trunc.extend_from_slice(&DANGBEI_VOICE_NEEDLE);
        trunc.extend_from_slice(&[0x11; 12]);
        assert_eq!(parse_etw_payload(&trunc), Some(ParsedEtwPacket::TruncatedVoice));
    }

    #[test]
    fn parses_keyboard_8b_and_consumer_6b() {
        let mut kbd = vec![0x10, 0x20];
        kbd.extend_from_slice(&DANGBEI_KBD_NEEDLE);
        kbd.extend_from_slice(&[0x00, 0x00, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(
            parse_etw_payload(&kbd),
            Some(ParsedEtwPacket::Key8([0x00, 0x00, 0x3E, 0x00, 0x00, 0x00, 0x00, 0x00]))
        );

        let mut cc = vec![0x99];
        cc.extend_from_slice(&DANGBEI_CC_NEEDLE);
        cc.extend_from_slice(&[0x23, 0x02, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(
            parse_etw_payload(&cc),
            Some(ParsedEtwPacket::Consumer6([0x23, 0x02, 0x00, 0x00, 0x00, 0x00]))
        );
    }

    #[test]
    fn parses_short_att_notify_and_ignores_zeros_or_known_handles() {
        // L2CAP len = 7 (0x0007) -> plen = 4; CID=0x0004, op=0x1B, handle=0x0044, payload=[1,2,3,4]
        let raw = [0x07, 0x00, 0x04, 0x00, 0x1B, 0x44, 0x00, 0x01, 0x02, 0x03, 0x04];
        assert_eq!(
            parse_etw_payload(&raw),
            Some(ParsedEtwPacket::RawNotify {
                handle: 0x0044,
                payload: vec![1, 2, 3, 4],
            })
        );

        // All-zero payload ignored
        let zero_raw = [0x07, 0x00, 0x04, 0x00, 0x1B, 0x44, 0x00, 0x00, 0x00, 0x00, 0x00];
        assert_eq!(parse_etw_payload(&zero_raw), None);

        // Known handles (0x002F, 0x0033, 0x003A) ignored by fallback
        let known_raw = [0x07, 0x00, 0x04, 0x00, 0x1B, 0x2F, 0x00, 0x01, 0x02, 0x03, 0x04];
        assert_eq!(parse_etw_payload(&known_raw), None);
    }
}
