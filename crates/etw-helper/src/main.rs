mod etw;
mod pipe_server;
mod security;

use crate::etw::{BthEtwSniffer, DEFAULT_ETW_SESSION_NAME};
use crate::pipe_server::{CaptureController, EtwCaptureController, PipeBroadcaster, PipeServer};
use crate::security::is_process_elevated;
use anyhow::Result;
use core_proto::ipc::{HeartbeatStats, PIPE_NAME_ETW};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::BOOL;
use windows::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};

static STOP_SIGNAL: AtomicBool = AtomicBool::new(false);
static CTRL_INSTALLED: OnceLock<()> = OnceLock::new();

unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> BOOL {
    if matches!(ctrl_type, CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT) {
        STOP_SIGNAL.store(true, Ordering::Release);
        BOOL(1)
    } else {
        BOOL(0)
    }
}

struct TestModeController {
    capturing: AtomicBool,
}

impl TestModeController {
    fn new() -> Self {
        Self {
            capturing: AtomicBool::new(false),
        }
    }
}

impl CaptureController for TestModeController {
    fn start_capture(&self) -> Result<(), (u32, String)> {
        self.capturing.store(true, Ordering::Release);
        Ok(())
    }

    fn stop_capture(&self) -> Result<(), (u32, String)> {
        self.capturing.store(false, Ordering::Release);
        Ok(())
    }

    fn stats(&self) -> HeartbeatStats {
        HeartbeatStats {
            capturing: self.capturing.load(Ordering::Acquire),
            ..HeartbeatStats::default()
        }
    }
}

struct CliArgs {
    pipe_name: String,
    session_name: String,
    test_mode: bool,
    auto_start: bool,
}

fn parse_args() -> CliArgs {
    let mut pipe_name = PIPE_NAME_ETW.to_owned();
    let mut session_name = DEFAULT_ETW_SESSION_NAME.to_owned();
    let mut test_mode = false;
    let mut auto_start = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--pipe" => {
                if let Some(val) = args.next() {
                    pipe_name = val;
                }
            }
            "--session" => {
                if let Some(val) = args.next() {
                    session_name = val;
                }
            }
            "--test-mode" => {
                test_mode = true;
            }
            "--auto-start" => {
                auto_start = true;
            }
            _ => {}
        }
    }

    CliArgs {
        pipe_name,
        session_name,
        test_mode,
        auto_start,
    }
}

fn main() -> Result<()> {
    let args = parse_args();
    CTRL_INSTALLED.get_or_init(|| unsafe {
        let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), true);
    });

    let broadcaster_slot: Arc<Mutex<Option<PipeBroadcaster>>> = Arc::new(Mutex::new(None));

    let controller: Arc<dyn CaptureController> = if args.test_mode {
        Arc::new(TestModeController::new())
    } else {
        let slot = Arc::clone(&broadcaster_slot);
        let sniffer = Arc::new(BthEtwSniffer::new(args.session_name.clone(), move |msg| {
            if let Ok(guard) = slot.lock() {
                if let Some(b) = guard.as_ref() {
                    let _ = b.send(msg);
                }
            }
        }));
        Arc::new(EtwCaptureController::new(sniffer))
    };

    let (mut server, broadcaster) = PipeServer::start(Some(&args.pipe_name), controller.clone())?;
    {
        let mut guard = broadcaster_slot.lock().unwrap();
        *guard = Some(broadcaster);
    }

    let elevated = is_process_elevated().unwrap_or(false);
    eprintln!(
        "[dangbei-etw] listening on {} (elevated={}, test_mode={})",
        server.pipe_name(),
        elevated,
        args.test_mode
    );

    if args.auto_start {
        if let Err((err, msg)) = controller.start_capture() {
            eprintln!("[dangbei-etw] auto-start capture failed ({err}): {msg}");
        }
    }

    while !STOP_SIGNAL.load(Ordering::Acquire) && !server.shutdown_requested() {
        thread::sleep(Duration::from_millis(50));
    }

    let _ = controller.stop_capture();
    server.stop();
    Ok(())
}
