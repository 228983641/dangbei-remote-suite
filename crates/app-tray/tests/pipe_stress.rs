use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{Child, Command as ProcCommand, Stdio};
use std::time::{Duration, Instant};

use core_proto::ipc::{Command, CommandAck, PipeFrame, PipeMessage};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_PIPE_BUSY, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE,
    FlushFileBuffers, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT, WaitNamedPipeW,
};
use windows::core::PCWSTR;

struct ChildGuard(Option<Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

struct OwnedHandle(HANDLE);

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

fn find_etw_exe() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap().parent().unwrap();
    let release = root.join("target").join("release").join("dangbei-etw.exe");
    if release.exists() {
        return release;
    }
    root.join("target").join("debug").join("dangbei-etw.exe")
}

fn connect_sync_pipe_no_busy(pipe_name: &str, timeout: Duration) -> Result<OwnedHandle, String> {
    let wide: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();
    let deadline = Instant::now() + timeout;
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
            Ok(valid) if valid != INVALID_HANDLE_VALUE => return Ok(OwnedHandle(valid)),
            _ => {
                let err = unsafe { GetLastError() };
                if err == ERROR_PIPE_BUSY {
                    return Err(format!("observed ERROR_PIPE_BUSY on {pipe_name}"));
                }
                if Instant::now() >= deadline {
                    return Err(format!("timeout connecting {pipe_name}: win32={}", err.0));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

fn sync_write(h: HANDLE, buf: &[u8]) -> io::Result<()> {
    let mut off = 0;
    while off < buf.len() {
        let mut written = 0u32;
        unsafe {
            WriteFile(h, Some(&buf[off..]), Some(&mut written), None)
                .map_err(|e| io::Error::from_raw_os_error(e.code().0))?;
        }
        if written == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "write 0"));
        }
        off += written as usize;
    }
    Ok(())
}

fn sync_read_exact(h: HANDLE, buf: &mut [u8]) -> io::Result<()> {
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

fn read_frame_sync(h: HANDLE) -> io::Result<PipeFrame> {
    struct HandleReader(HANDLE);
    impl Read for HandleReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut n = 0u32;
            unsafe {
                ReadFile(self.0, Some(buf), Some(&mut n), None)
                    .map_err(|e| io::Error::from_raw_os_error(e.code().0))?;
            }
            Ok(n as usize)
        }
    }
    let mut r = HandleReader(h);
    PipeFrame::read_from(&mut r).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

#[test]
fn probe_etw_helper_rapid_reconnect_cycles_without_pipe_busy() {
    let etw_exe = find_etw_exe();
    assert!(etw_exe.exists(), "dangbei-etw.exe not found at {}", etw_exe.display());

    let pipe_name = format!(r"\\.\pipe\DangbeiEtwStress_{}", std::process::id());
    let child = ProcCommand::new(&etw_exe)
        .args(["--test-mode", "--pipe", &pipe_name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn dangbei-etw.exe");
    let _guard = ChildGuard(Some(child));

    // Wait briefly for initial pipe creation
    let first = connect_sync_pipe_no_busy(&pipe_name, Duration::from_secs(3))
        .expect("initial connect must succeed without ERROR_PIPE_BUSY");
    drop(first);

    // 8 rapid connect / Ping + StartCapture + GetStats / immediate disconnect / reconnect cycles
    for cycle in 0..8u16 {
        // Give server loop a tiny window (or test WaitNamedPipeW-free direct connect with small retry on FILE_NOT_FOUND only)
        std::thread::sleep(Duration::from_millis(25));
        let client = connect_sync_pipe_no_busy(&pipe_name, Duration::from_secs(2))
            .unwrap_or_else(|e| panic!("cycle {cycle} failed: {e}"));

        let ping = PipeFrame::new(cycle, PipeMessage::Command(Command::Ping))
            .encode()
            .unwrap();
        sync_write(client.0, &ping).unwrap();
        let ack = read_frame_sync(client.0).unwrap();
        assert!(matches!(
            ack.msg,
            PipeMessage::CommandAck(CommandAck {
                cmd: Command::Ping,
                ok: true,
                ..
            })
        ));

        let stats_cmd = PipeFrame::new(cycle + 100, PipeMessage::Command(Command::GetStats))
            .encode()
            .unwrap();
        sync_write(client.0, &stats_cmd).unwrap();
        let _stats_ack = read_frame_sync(client.0).unwrap();
        let stats_frame = read_frame_sync(client.0).unwrap();
        assert!(matches!(stats_frame.msg, PipeMessage::HeartbeatStats(_)));

        // If this is the final cycle, send Shutdown cleanly
        if cycle == 7 {
            let sd = PipeFrame::new(999, PipeMessage::Command(Command::Shutdown))
                .encode()
                .unwrap();
            sync_write(client.0, &sd).unwrap();
            let sd_ack = read_frame_sync(client.0).unwrap();
            assert!(matches!(
                sd_ack.msg,
                PipeMessage::CommandAck(CommandAck {
                    cmd: Command::Shutdown,
                    ok: true,
                    ..
                })
            ));
        }
    }
}

#[test]
fn probe_suite_headless_burst_frames_and_etw_reconnect() {
    let suite_exe = PathBuf::from(env!("CARGO_BIN_EXE_dangbei-suite"));
    let pid = std::process::id();
    let etw_pipe = format!(r"\\.\pipe\DangbeiSuiteBurstEtw_{pid}");
    let ctrl_pipe = format!(r"\\.\pipe\DangbeiSuiteBurstCtrl_{pid}");

    let etw_wide: Vec<u16> = etw_pipe.encode_utf16().chain(std::iter::once(0)).collect();
    let create_pipe = || unsafe {
        let h = CreateNamedPipeW(
            PCWSTR(etw_wide.as_ptr()),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            4,
            64 * 1024,
            64 * 1024,
            0,
            None,
        );
        assert_ne!(h, INVALID_HANDLE_VALUE, "CreateNamedPipeW failed");
        OwnedHandle(h)
    };

    let srv1 = create_pipe();
    let child = ProcCommand::new(&suite_exe)
        .args([
            "--headless",
            "--etw-pipe",
            &etw_pipe,
            "--control-pipe",
            &ctrl_pipe,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn dangbei-suite --headless");
    let _guard = ChildGuard(Some(child));

    let burst_once = |srv: OwnedHandle, seq_base: u16| {
        unsafe {
            ConnectNamedPipe(srv.0, None).expect("ConnectNamedPipe");
        }
        let cmd = read_frame_sync(srv.0).expect("read StartCapture");
        assert_eq!(cmd.msg, PipeMessage::Command(Command::StartCapture));
        let ack = PipeFrame::new(
            seq_base,
            PipeMessage::CommandAck(CommandAck {
                cmd: Command::StartCapture,
                ok: true,
                win32_err: 0,
                message: "started".to_owned(),
            }),
        )
        .encode()
        .unwrap();
        sync_write(srv.0, &ack).unwrap();

        // Burst 50x (Voice60 + Key8 release + Consumer6 vol_up(none) + Consumer6 release + RawNotify)
        let mut batch = Vec::new();
        let mut seq = seq_base + 1;
        for i in 0..50u8 {
            let voice = [i.wrapping_mul(3); 60];
            let key_rel = [0u8; 8];
            let cc_vol_up = [0xE9, 0x00, 0, 0, 0, 0];
            let cc_rel = [0u8; 6];
            for msg in [
                PipeMessage::Voice60(voice),
                PipeMessage::Key8(key_rel),
                PipeMessage::Consumer6(cc_vol_up),
                PipeMessage::Consumer6(cc_rel),
                PipeMessage::RawNotify {
                    handle: 0x0044,
                    payload: vec![0x01, i, 0xAA, 0x55],
                },
            ] {
                batch.extend_from_slice(&PipeFrame::new(seq, msg).encode().unwrap());
                seq = seq.wrapping_add(1);
            }
        }
        sync_write(srv.0, &batch).unwrap();
        unsafe {
            let _ = FlushFileBuffers(srv.0);
            let _ = DisconnectNamedPipe(srv.0);
        }
    };

    // Round 1 burst, then drop server pipe to trigger PipeClient disconnect -> reconnect
    burst_once(srv1, 1);

    // Round 2: open new listening pipe and let dangbei-suite reconnect automatically
    let srv2 = create_pipe();
    burst_once(srv2, 1000);

    // Keep srv3 open briefly? No need; check status over control pipe (wait briefly for frames to be processed)
    let srv3 = create_pipe();
    unsafe {
        ConnectNamedPipe(srv3.0, None).expect("reconnect 3");
    }
    let _ = read_frame_sync(srv3.0);
    let ack3 = PipeFrame::new(
        2000,
        PipeMessage::CommandAck(CommandAck {
            cmd: Command::StartCapture,
            ok: true,
            win32_err: 0,
            message: "started".to_owned(),
        }),
    )
    .encode()
    .unwrap();
    sync_write(srv3.0, &ack3).unwrap();
    std::thread::sleep(Duration::from_millis(150));

    // Query GetStatus over control pipe
    let ctrl_wide: Vec<u16> = ctrl_pipe.encode_utf16().chain(std::iter::once(0)).collect();
    let deadline = Instant::now() + Duration::from_secs(3);
    let ctrl_handle = loop {
        let h = unsafe {
            CreateFileW(
                PCWSTR(ctrl_wide.as_ptr()),
                FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        };
        if let Ok(valid) = h {
            if valid != INVALID_HANDLE_VALUE {
                break OwnedHandle(valid);
            }
        }
        let err = unsafe { GetLastError() };
        if err == ERROR_PIPE_BUSY {
            unsafe {
                let _ = WaitNamedPipeW(PCWSTR(ctrl_wide.as_ptr()), 100);
            }
        } else {
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(Instant::now() < deadline, "timeout connecting control pipe");
    };

    let req = br#"{"method":"GetStatus"}"#;
    sync_write(ctrl_handle.0, &(req.len() as u32).to_le_bytes()).unwrap();
    sync_write(ctrl_handle.0, req).unwrap();

    let mut rlen = [0u8; 4];
    sync_read_exact(ctrl_handle.0, &mut rlen).unwrap();
    let mut rbuf = vec![0u8; u32::from_le_bytes(rlen) as usize];
    sync_read_exact(ctrl_handle.0, &mut rbuf).unwrap();

    let resp: serde_json::Value = serde_json::from_slice(&rbuf).unwrap();
    assert_eq!(resp["ok"], true, "GetStatus failed: {resp}");
    let data = &resp["data"];
    assert_eq!(data["etw_connected"], true, "data={data}");
    assert_eq!(data["capturing"], true, "data={data}");
    assert_eq!(data["voice_frames"], 100, "expected 100 voice frames across 2 bursts: {data}");
    assert!(
        data["key_reports"].as_u64().unwrap_or(0) >= 300,
        "expected >= 300 key/cc reports across 2 bursts: {data}"
    );
    assert_eq!(data["last_error"], "", "unexpected error: {data}");
}
