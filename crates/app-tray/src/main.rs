#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod control_ipc;
mod diagnostics;
mod ocr_worker;
mod pipe_client;
mod tray;
mod ui;
mod updater;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use capture_win::ensure_per_monitor_dpi_aware;
use windows::Win32::Foundation::{BOOL, CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::PCWSTR;

use crate::bridge::{HbgBridge, focus_existing_ui_window};
use crate::control_ipc::{ControlPipeClient, ControlPipeServer};
use crate::diagnostics::execute_setup_elevated;
use crate::ocr_worker::run_ocr_worker_server;
use crate::tray::run_tray_loop;
use crate::ui::popup::run_floating_popup;
use crate::ui::run_ui_window;
use crate::updater::apply_update_elevated;

const MUTEX_TRAY: &str = r"Local\DangbeiRemoteSuiteTrayMutex";
const MUTEX_UI: &str = r"Local\DangbeiRemoteSuiteUiMutex";

static STOP_SIGNAL: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> BOOL {
    if matches!(ctrl_type, CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT) {
        STOP_SIGNAL.store(true, Ordering::Release);
        BOOL(1)
    } else {
        BOOL(0)
    }
}

struct SingleInstanceMutex(HANDLE);

impl Drop for SingleInstanceMutex {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn try_acquire_mutex(name: &str) -> Result<Option<SingleInstanceMutex>> {
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }
        .context("CreateMutexW failed")?;
    let err = unsafe { GetLastError() };
    if err == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = CloseHandle(handle);
        }
        return Ok(None);
    }
    Ok(Some(SingleInstanceMutex(handle)))
}

#[derive(Debug)]
enum CliMode {
    Tray {
        etw_pipe: Option<String>,
        control_pipe: Option<String>,
    },
    Headless {
        etw_pipe: Option<String>,
        control_pipe: Option<String>,
    },
    Ui {
        tab: Option<String>,
    },
    Popup {
        file: Option<String>,
    },
    OcrWorker {
        pipe: Option<String>,
        idle_secs: u64,
    },
    SetupElevated {
        action: String,
    },
    ApplyUpdate {
        stage_dir: PathBuf,
        target_dir: PathBuf,
    },
}

fn parse_cli() -> Result<CliMode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut mode = "tray";
    let mut tab: Option<String> = None;
    let mut file: Option<String> = None;
    let mut pipe: Option<String> = None;
    let mut idle_secs: u64 = 90;
    let mut etw_pipe: Option<String> = None;
    let mut control_pipe: Option<String> = None;
    let mut setup_action: Option<String> = None;
    let mut update_dirs: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--tray" | "--minimized" => {
                mode = "tray";
            }
            "--headless" => {
                mode = "headless";
            }
            "--ui" => {
                mode = "ui";
            }
            "--popup" => {
                mode = "popup";
            }
            "--file" => {
                i += 1;
                if i < args.len() {
                    file = Some(args[i].clone());
                }
            }
            "--ocr-worker" => {
                mode = "ocr-worker";
            }
            "--setup-elevated" => {
                mode = "setup-elevated";
                i += 1;
                if i < args.len() {
                    setup_action = Some(args[i].clone());
                }
            }
            "--apply-update" => {
                mode = "apply-update";
                if i + 2 < args.len() {
                    update_dirs.push(args[i + 1].clone());
                    update_dirs.push(args[i + 2].clone());
                    i += 2;
                }
            }
            "--tab" => {
                i += 1;
                if i < args.len() {
                    tab = Some(args[i].clone());
                }
            }
            "--pipe" => {
                i += 1;
                if i < args.len() {
                    pipe = Some(args[i].clone());
                }
            }
            "--idle-secs" => {
                i += 1;
                if i < args.len() {
                    idle_secs = args[i].parse::<u64>().unwrap_or(90).max(1);
                }
            }
            "--etw-pipe" => {
                i += 1;
                if i < args.len() {
                    etw_pipe = Some(args[i].clone());
                }
            }
            "--control-pipe" => {
                i += 1;
                if i < args.len() {
                    control_pipe = Some(args[i].clone());
                }
            }
            _ => {}
        }
        i += 1;
    }

    match mode {
        "ui" => Ok(CliMode::Ui { tab }),
        "popup" => Ok(CliMode::Popup { file }),
        "ocr-worker" => Ok(CliMode::OcrWorker { pipe, idle_secs }),
        "setup-elevated" => Ok(CliMode::SetupElevated {
            action: setup_action.ok_or_else(|| anyhow::anyhow!("--setup-elevated requires action"))?,
        }),
        "apply-update" => {
            if update_dirs.len() != 2 {
                bail!("--apply-update requires <stage_dir> <target_dir>");
            }
            Ok(CliMode::ApplyUpdate {
                stage_dir: PathBuf::from(&update_dirs[0]),
                target_dir: PathBuf::from(&update_dirs[1]),
            })
        }
        "headless" => Ok(CliMode::Headless {
            etw_pipe,
            control_pipe,
        }),
        _ => Ok(CliMode::Tray {
            etw_pipe,
            control_pipe,
        }),
    }
}

fn main() -> Result<()> {
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), true);
    }

    match parse_cli()? {
        CliMode::SetupElevated { action } => execute_setup_elevated(&action),
        CliMode::ApplyUpdate {
            stage_dir,
            target_dir,
        } => apply_update_elevated(&stage_dir, &target_dir),
        CliMode::OcrWorker { pipe, idle_secs } => {
            run_ocr_worker_server(pipe.as_deref(), idle_secs, None)
        }
        CliMode::Ui { tab } => {
            let Some(_ui_guard) = try_acquire_mutex(MUTEX_UI)? else {
                let _ = ControlPipeClient::default().focus_ui(tab.as_deref());
                let _ = focus_existing_ui_window();
                return Ok(());
            };
            run_ui_window(tab.as_deref())
        }
        CliMode::Popup { file } => run_floating_popup(file.as_deref()),
        CliMode::Headless {
            etw_pipe,
            control_pipe,
        } => {
            ensure_per_monitor_dpi_aware();
            let bridge = HbgBridge::new(etw_pipe.as_deref());
            let mut control = ControlPipeServer::start(control_pipe.as_deref(), Arc::clone(&bridge))?;
            if bridge.config().auto_start_service {
                let b = Arc::clone(&bridge);
                thread::spawn(move || {
                    let _ = b.start_service();
                });
            }
            while !STOP_SIGNAL.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(50));
            }
            control.stop();
            bridge.shutdown();
            Ok(())
        }
        CliMode::Tray {
            etw_pipe,
            control_pipe,
        } => {
            let Some(_tray_guard) = try_acquire_mutex(MUTEX_TRAY)? else {
                let _ = ControlPipeClient::default().focus_ui(None);
                let _ = focus_existing_ui_window();
                return Ok(());
            };
            ensure_per_monitor_dpi_aware();
            let bridge = HbgBridge::new(etw_pipe.as_deref());
            let mut control = ControlPipeServer::start(control_pipe.as_deref(), Arc::clone(&bridge))?;
            if bridge.config().auto_start_service {
                let b = Arc::clone(&bridge);
                thread::spawn(move || {
                    let _ = b.start_service();
                });
            }
            let stop_flag = Arc::new(AtomicBool::new(false));
            let res = run_tray_loop(Arc::clone(&bridge), Arc::clone(&stop_flag));
            control.stop();
            bridge.shutdown();
            res
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::{Cursor, Write};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use capture_win::CapturedImage;
    use core_proto::config::AppConfig;
    use windows::Win32::UI::Input::KeyboardAndMouse::{MOD_ALT, MOD_CONTROL, MOD_NOREPEAT};
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use crate::bridge::{HbgBridge, LastOcrResult, write_wav_16k_mono};
    use crate::control_ipc::{ControlPipeClient, ControlPipeServer, ControlRequest, ControlResponse};
    use crate::diagnostics::collect_diagnostics;
    use crate::ocr_worker::{OcrWorkerClient, run_ocr_worker_server};
    use crate::tray::parse_global_hotkey;
    use crate::updater::{
        asset_filename_for_tag, build_download_url, extract_tag_from_release_url,
        extract_update_zip, is_newer_version, parse_semver, verify_zip_magic,
    };

    fn unique_pipe(tag: &str) -> String {
        format!(r"\\.\pipe\DangbeiSuiteTest_{tag}_{}", std::process::id())
    }

    #[test]
    fn control_ipc_json_and_named_pipe_roundtrip() {
        let dir = std::env::temp_dir().join(format!("dangbei_ctrl_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.json");

        let bridge = HbgBridge::with_config(AppConfig::default(), cfg_path.clone(), None);
        let pipe = unique_pipe("ctrl");
        let mut server = ControlPipeServer::start(Some(&pipe), Arc::clone(&bridge)).unwrap();
        assert_eq!(server.pipe_name(), pipe);
        let client = ControlPipeClient::new(&pipe);

        let st = client.get_status().expect("GetStatus");
        assert!(!st.service_running);
        assert_eq!(st.version, core_proto::config::APP_VERSION);

        let updated = client
            .update_config(serde_json::json!({ "gain_db": 18.5, "ime_preset": "doubao" }))
            .expect("UpdateConfig");
        assert_eq!(updated.gain_db, 18.5);
        assert_eq!(updated.ime_preset, "doubao");
        assert!(cfg_path.exists());

        let preset_cfg = client.apply_preset("win_dictation").expect("ApplyPreset");
        assert_eq!(preset_cfg.ime_preset, "win_dictation");

        let learned = client
            .learn_button(Some("power".to_owned()))
            .expect("LearnButton");
        assert_eq!(learned.as_deref(), Some("power"));

        let devs = client.list_devices(true).expect("ListDevices");
        let _ = devs;

        // May be Some(_) if a real user capture already wrote last_ocr_result.json on disk
        let _last_ocr = client.get_last_ocr_result().expect("GetLastOcrResult");

        // Serialization check for all ControlRequest/Response variants
        let req = ControlRequest::RunTranslate {
            text: "hello".to_owned(),
            source_lang: Some("en".to_owned()),
            target_lang: Some("zh-CN".to_owned()),
        };
        let encoded = serde_json::to_string(&req).unwrap();
        let decoded: ControlRequest = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, req);

        // v2.1.0 config defaults & last_region persistence + new RPC serialization
        let v21_cfg = client
            .update_config(serde_json::json!({
                "capture": {
                    "last_region": [100, 200, 500, 600],
                    "delayed_secs": 5,
                    "gif_fps": 15
                }
            }))
            .expect("UpdateConfig v2.1");
        assert_eq!(v21_cfg.capture.last_region, Some([100, 200, 500, 600]));
        assert_eq!(v21_cfg.capture.delayed_secs, 5);
        assert_eq!(v21_cfg.capture.gif_fps, 15);
        assert_eq!(v21_cfg.capture.hotkey_selection_translate, "ctrl+alt+d");

        let req_latex = ControlRequest::RunFormulaLatex {
            image_path: Some("test.png".to_owned()),
            text: "E=mc^2".to_owned(),
        };
        assert_eq!(
            serde_json::from_str::<ControlRequest>(&serde_json::to_string(&req_latex).unwrap())
                .unwrap(),
            req_latex
        );
        let req_pin_file = ControlRequest::PinImageFile {
            path: "sample.jpg".to_owned(),
        };
        assert_eq!(
            serde_json::from_str::<ControlRequest>(&serde_json::to_string(&req_pin_file).unwrap())
                .unwrap(),
            req_pin_file
        );
        let req_pin_text = ControlRequest::PinTextCard {
            text: "Hello\n---\n你好".to_owned(),
        };
        assert_eq!(
            serde_json::from_str::<ControlRequest>(&serde_json::to_string(&req_pin_text).unwrap())
                .unwrap(),
            req_pin_text
        );

        // Multi-region capture paths created within the same millisecond must never collide
        let p1 = crate::bridge::build_capture_path(&dir.display().to_string(), "dangbei_capture", "png").unwrap();
        let p2 = crate::bridge::build_capture_path(&dir.display().to_string(), "dangbei_capture", "png").unwrap();
        assert_ne!(p1, p2);

        let ok_resp = ControlResponse::ok(serde_json::json!({"ping": true}));
        let err_resp = ControlResponse::err("boom");
        assert!(ok_resp.ok && !err_resp.ok);

        server.stop();
        bridge.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ocr_worker_pipe_roundtrip_and_auto_exits_after_idle_timeout() {
        let pipe = unique_pipe("ocr_idle");
        let pipe_srv = pipe.clone();

        let started = Instant::now();
        let server_handle = thread::spawn(move || {
            run_ocr_worker_server(Some(&pipe_srv), 1, None).expect("ocr worker server");
        });

        let client = OcrWorkerClient::new(&pipe);
        // Wait briefly for in-thread server to create the pipe without spawning test runner exe
        let mut pinged = false;
        for _ in 0..40 {
            if let Ok(true) = client.ping_existing() {
                pinged = true;
                break;
            }
            thread::sleep(Duration::from_millis(40));
        }
        assert!(pinged, "failed to ping ocr worker server");

        // Send 4 concurrent WinRT recognize requests on a synthetic white RGBA image
        let img = CapturedImage::from_solid(64, 32, 0, 0, [255, 255, 255, 255]).unwrap();
        let mut cfg = core_proto::config::OcrConfig::default();
        cfg.engine = "winrt_only".to_owned();
        cfg.idle_unload_secs = 1;

        let mut workers = Vec::new();
        for _ in 0..4 {
            let p = pipe.clone();
            let im = img.clone();
            let c = cfg.clone();
            workers.push(thread::spawn(move || {
                let cli = OcrWorkerClient::new(&p);
                let res = cli.recognize(&im, &c).expect("WinRT recognize over worker pipe");
                assert_eq!(res.engine_used, "winrt");
            }));
        }
        for w in workers {
            w.join().expect("concurrent ocr request join");
        }

        // Do not send Shutdown: verify the worker exits automatically after ~1s of idle time.
        server_handle.join().expect("ocr worker join");
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(900) && elapsed < Duration::from_secs(6),
            "unexpected idle exit timing: {:?}",
            elapsed
        );
    }

    #[test]
    fn updater_semver_redirect_and_mock_zip_verification() {
        assert_eq!(parse_semver("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_semver("0.10.2-rc1"), Some((0, 10, 2)));
        assert!(is_newer_version("v0.2.0", "0.1.0"));
        assert!(!is_newer_version("v0.1.0", "0.1.0"));
        assert!(!is_newer_version("v0.0.9", "0.1.0"));

        let tag = extract_tag_from_release_url(
            "https://github.com/228983641/dangbei-remote-suite/releases/tag/v0.2.1",
        )
        .unwrap();
        assert_eq!(tag, "v0.2.1");
        assert_eq!(
            asset_filename_for_tag(&tag),
            "dangbei-remote-suite-v0.2.1-win-x64.zip"
        );
        assert_eq!(
            build_download_url("228983641/dangbei-remote-suite", &tag),
            "https://github.com/228983641/dangbei-remote-suite/releases/download/v0.2.1/dangbei-remote-suite-v0.2.1-win-x64.zip"
        );

        // Build mock update zip with PK + MZ PE headers
        let mut zip_buf = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut zip_buf);
            let opts = SimpleFileOptions::default();
            zw.start_file("dangbei-suite.exe", opts).unwrap();
            zw.write_all(b"MZ\x90\x00dummy_suite_pe").unwrap();
            zw.start_file("dangbei-etw.exe", opts).unwrap();
            zw.write_all(b"MZ\x90\x00dummy_etw_pe").unwrap();
            zw.finish().unwrap();
        }
        let raw_zip = zip_buf.into_inner();
        verify_zip_magic(&raw_zip).unwrap();

        let stage_dir = std::env::temp_dir().join(format!("dangbei_upd_stage_{}", std::process::id()));
        let staged = extract_update_zip(Cursor::new(&raw_zip), &stage_dir).unwrap();
        assert!(staged.suite_exe.exists());
        assert!(staged.etw_exe.exists());
        let _ = fs::remove_dir_all(&stage_dir);

        // Reject invalid non-MZ binary inside zip
        let mut bad_zip = Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut bad_zip);
            let opts = SimpleFileOptions::default();
            zw.start_file("dangbei-suite.exe", opts).unwrap();
            zw.write_all(b"NOT_A_PE").unwrap();
            zw.start_file("dangbei-etw.exe", opts).unwrap();
            zw.write_all(b"MZ\x90\x00ok").unwrap();
            zw.finish().unwrap();
        }
        let stage_bad = std::env::temp_dir().join(format!("dangbei_upd_bad_{}", std::process::id()));
        assert!(extract_update_zip(Cursor::new(bad_zip.into_inner()), &stage_bad).is_err());
        let _ = fs::remove_dir_all(&stage_bad);
    }

    #[test]
    fn diagnostics_last_ocr_wav_and_hotkeys_work() {
        let diag = collect_diagnostics(None);
        let json = serde_json::to_string(&diag).unwrap();
        let parsed: crate::diagnostics::DiagnosticsSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, diag);

        let dir = std::env::temp_dir().join(format!("dangbei_misc_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let ocr_path = dir.join("last_ocr_result.json");
        let rec = LastOcrResult {
            timestamp_ms: 123456,
            mode: "translate".to_owned(),
            source_text: "Hello".to_owned(),
            translated_text: "你好".to_owned(),
            engine_used: "winrt".to_owned(),
            provider_used: "free".to_owned(),
            image_path: "last_capture.png".to_owned(),
            lines: Vec::new(),
            qr_codes: Vec::new(),
            latex_formula: String::new(),
            elapsed_ms: 12,
        };
        rec.save_atomic(&ocr_path).unwrap();
        assert_eq!(LastOcrResult::load_from(&ocr_path).unwrap(), rec);

        let wav_path = dir.join("test.wav");
        write_wav_16k_mono(&wav_path, &[0, 1000, -1000, 32767]).unwrap();
        let wav = fs::read(&wav_path).unwrap();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 8);

        let (mods, vk) = parse_global_hotkey("ctrl+alt+a").unwrap();
        assert_eq!(mods, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT);
        assert_eq!(vk, u32::from(b'A'));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pipe_client_receives_frames_and_sends_commands() {
        use core_proto::ipc::{Command, CommandAck, HeartbeatStats, PipeFrame, PipeMessage};
        use std::sync::mpsc;
        use windows::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
        use windows::Win32::Storage::FileSystem::{
            FlushFileBuffers, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
        };
        use windows::Win32::System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        };
        use windows::core::PCWSTR;

        use crate::pipe_client::{PipeClient, can_connect_etw_pipe};

        let pipe = unique_pipe("etw_cli");
        let pipe_w: Vec<u16> = pipe.encode_utf16().chain(std::iter::once(0)).collect();
        let h = unsafe {
            CreateNamedPipeW(
                PCWSTR(pipe_w.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                2,
                8192,
                8192,
                0,
                None,
            )
        };
        assert_ne!(h, INVALID_HANDLE_VALUE);
        let h_raw = h.0 as usize;

        assert!(can_connect_etw_pipe(Some(&pipe)));

        let srv = thread::spawn(move || {
            let h = windows::Win32::Foundation::HANDLE(h_raw as *mut _);
            unsafe {
                let _ = ConnectNamedPipe(h, None);
            }
            // Read Command::Ping from PipeClient
            let mut buf = [0u8; 64];
            let mut read = 0u32;
            unsafe {
                ReadFile(h, Some(&mut buf), Some(&mut read), None).unwrap();
            }
            let (cmd_frame, _) = PipeFrame::decode(&buf[..read as usize]).unwrap();
            assert_eq!(cmd_frame.msg, PipeMessage::Command(Command::Ping));

            // Send CommandAck + HeartbeatStats
            let ack = PipeFrame::new(
                1,
                PipeMessage::CommandAck(CommandAck {
                    cmd: Command::Ping,
                    ok: true,
                    win32_err: 0,
                    message: "pong".to_owned(),
                }),
            )
            .encode()
            .unwrap();
            let stats = PipeFrame::new(
                2,
                PipeMessage::HeartbeatStats(HeartbeatStats {
                    voice_frames: 7,
                    truncated_frames: 0,
                    key_reports: 3,
                    events: 10,
                    capturing: true,
                }),
            )
            .encode()
            .unwrap();

            let mut written = 0u32;
            unsafe {
                WriteFile(h, Some(&ack), Some(&mut written), None).unwrap();
                WriteFile(h, Some(&stats), Some(&mut written), None).unwrap();
                let _ = FlushFileBuffers(h);
                let _ = DisconnectNamedPipe(h);
                let _ = CloseHandle(h);
            }
        });

        let client = PipeClient::connect(Some(&pipe), Duration::from_secs(2)).unwrap();
        assert_eq!(client.pipe_name(), pipe);
        assert!(!client.is_stopped());

        let (tx, rx) = mpsc::channel();
        client
            .start_reader(move |frame| {
                let _ = tx.send(frame);
            }, |_| {})
            .unwrap();

        client.send_command(Command::Ping).unwrap();

        let f1 = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let f2 = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(f1.msg, PipeMessage::CommandAck(ref a) if a.message == "pong"));
        assert!(matches!(f2.msg, PipeMessage::HeartbeatStats(s) if s.voice_frames == 7));

        srv.join().unwrap();
        client.close();
        assert!(client.is_stopped());
    }

    #[test]
    fn raw_hid_device_name_matching_and_diagnostics_compat() {
        use crate::diagnostics::{
            DiagnosticsSnapshot, is_dangbei_hid_device_name, remote_hid_present,
        };

        assert!(is_dangbei_hid_device_name(
            r"\\?\HID#{00001812-0000-1000-8000-00805f9b34fb}_Dev_VID&021d5a_PID&c081&REV&0100&f82be6b74ab9&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"
        ));
        assert!(is_dangbei_hid_device_name(r"\\?\HID#Dangbei_Remote#1"));
        assert!(!is_dangbei_hid_device_name(
            r"\\?\HID#VID_046D&PID_C548&MI_01#7&123456&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"
        ));
        // Live Win32 RawInput probe must not panic
        let _present = remote_hid_present();

        // Backwards-compatible deserialization when `remote_connected` is omitted
        let legacy_json = r#"{"is_admin":false,"etw_pipe_connected":true,"etw_helper_installed":true,"etw_full_enabled":true,"vbcable":{"output_found":true,"output_device_name":"CABLE Input","capture_found":true,"capture_device_name":"CABLE Output","channels":1,"bits_per_sample":16,"sample_rate":48000,"format_ok":true},"remote_paired":true,"startup_enabled":false,"desktop_shortcut_exists":false}"#;
        let parsed: DiagnosticsSnapshot = serde_json::from_str(legacy_json).unwrap();
        assert!(parsed.remote_paired);
        assert!(!parsed.remote_connected);
    }

    #[test]
    fn bridge_counts_raw_notify_and_guards_voice60_during_mic_test() {
        use core_proto::ipc::{PipeFrame, PipeMessage};

        let dir = std::env::temp_dir().join(format!("dangbei_bridge_edge_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.json");

        let mut cfg = AppConfig::default();
        cfg.ime_preset = "mic_only".to_owned();
        let bridge = HbgBridge::with_config(cfg, cfg_path, None);

        // RawNotify must increment key_reports just like Key8/Consumer6
        bridge.inject_etw_frame_for_test(PipeFrame::new(
            1,
            PipeMessage::RawNotify {
                handle: 0x0044,
                payload: vec![0x01, 0x02],
            },
        ));
        assert_eq!(bridge.status().key_reports, 1);

        // Voice60 during mic test must increment voice_frames and record into mic test buffer
        bridge.start_mic_test().unwrap();
        bridge.inject_etw_frame_for_test(PipeFrame::new(2, PipeMessage::Voice60([0u8; 60])));
        let st = bridge.status();
        assert_eq!(st.voice_frames, 1);
        assert!(st.voice_active);
        assert!(st.mic_test_recording);

        bridge.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
