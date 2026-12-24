# Dangbei Remote Suite (`dangbei-remote-suite`) — Architecture

> Pure-Rust Windows x64 (`x86_64-pc-windows-msvc`) unified suite combining Dangbei Bluetooth HID voice/remote control, native screen capture & pin-on-top annotations, offline PP-OCRv4/WinRT OCR, and pluggable translation — with **zero Python, zero FFmpeg DLLs, and zero persistent WebView2**.

---

## 1. Open-Source Survey & Adoption Decisions

| Project / Crate | Category | Evaluated Strengths & Overhead | Decision & Adopted Pattern |
| :--- | :--- | :--- | :--- |
| **`mg-chao/snow-shot`** | Screenshot + OCR + Translate | Complete desktop capture UX (multi-monitor, DWM window snapping, magnifier + color picker, rich annotations, pin-on-top, OCR + translation), built on Tauri (WebView2 ~80–120 MB). | **Adopt UX & workflow, reject WebView2**. Re-implement region selection, DWM window snapping, 4× pixel magnifier + HEX/RGB picker, annotation rasterizer, and pin-on-top natively via Win32 + DXGI/GDI in `capture-win`. |
| **`Snipaste`** | Capture & Pin-on-Top | Sub-50 ms overlay launch, pixel-snapping magnifier (`C` copies HEX/RGB), borderless wheel-zoomable & translucent pin windows. | **Adopt interaction ergonomics** in `capture-win`: double-buffered Win32 layered overlay + `PinWindow` (`0.25x–4.0x` zoom, `20%–100%` opacity, `Esc`/double-click close). |
| **`ShareX`** | Post-Capture Pipelines | Composable post-capture actions (clipboard, save PNG, pin, OCR, OCR+translate). | **Adopt composable post-capture action model** wired to both global hotkeys and Dangbei remote actions (`screenshot_region`, `screenshot_ocr`, `screenshot_translate`, `pin_capture`). |
| **`hiroi-sora/Umi-OCR` & `PearOCR`** | Offline OCR | RapidOCR / PP-OCRv4 (`det` → `cls` → `rec`) ONNX pipeline; Umi-OCR uses lazy load + idle memory release. | **Adopt PP-OCRv4 ONNX pipeline + lazy-load / idle-unload lifecycle**. Pure-Rust pre/post-processing (`zero OpenCV`) + `ort` (`api-22`, `load-dynamic`) inside an auto-exiting `--ocr-worker` subprocess + `WinRT` `Windows::Media::Ocr` fallback. |
| **`pot-app/pot-desktop`** | Translation | Multi-provider translator routing (OpenAI-compatible LLM, local backends, free endpoints) + OCR-translate view. | **Adopt `TranslateProvider` router pattern** in `translator` (`MagpieProvider`, `LlmProvider`, `FreeFallbackProvider`, `"auto"` default with ≤150 ms local probe). |
| **`windows` (`0.58`)** | OS / COM / WinRT | Official Microsoft bindings for Advapi32 ETW, Named Pipes + SDDL, WASAPI, DXGI, DWM, GDI, `SendInput`, `WH_KEYBOARD_LL`, `Windows::Media::Ocr`. | **Sole OS/WinRT layer** across `etw-helper`, `audio-win`, `capture-win`, `ocr-engine`, and `app-tray`. |
| **Clean-room Pure-Rust SBC** | Audio Codec | Existing crates lack FFmpeg `sbcdec.c` fixed-point alignment or stateful multi-frame synthesis parity. | **Clean-room pure-Rust fixed-point 8-subband SBC decoder** in `core-proto` matching FFmpeg `libavcodec/sbcdec.c` (`i16` byte-for-byte parity with `hbg_decoder.py`). |
| **`ort` (`=2.0.0-rc.15`) + `zip` (`9.10`)** | ONNX Runtime | Dynamic loading (`load-dynamic`, `api-22`) of `onnxruntime.dll` v1.22.0. | **Adopt** so idle tray never links or retains ORT DLL memory; loaded only inside `--ocr-worker` or explicit in-process OCR calls. |
| **`eframe` / `egui` (`0.38`)** | Settings & OCR UI | Immediate-mode Rust GPU UI (`glow`) with zero browser/WebView2 runtime. | **Adopt strictly inside `--ui` subprocess** with runtime-loaded system CJK font (`msyh.ttc`/`simsun.ttc`); exits cleanly on close. |
| **`tray-icon` (`0.29`) + `muda` (`0.22`)** | System Tray | Native `Shell_NotifyIconW` + Win32 menu (< 1 MB). | **Adopt** in unprivileged `dangbei-suite.exe`. |
| **`ureq` (`3.6`) + `image` (`0.25`) + `serde`** | HTTP / Imaging / Config | Synchronous `rustls` HTTP (no `tokio` runtime bloat), PNG/RGBA buffers, JSON schema. | **Adopt** across `core-proto`, `capture-win`, `ocr-engine`, `translator`, and `app-tray`. |

---

## 2. Split-Privilege Runtime Boundary & Named Pipe IPC

`dangbei-remote-suite` strictly isolates the single privileged Win32 capability (real-time Bluetooth ETW consumption) from all user-space audio, input, capture, OCR, network, and UI logic:

```text
+-------------------------------------------------------------------------+
| dangbei-etw.exe  (Elevated: SYSTEM / Highest Scheduled Task)            |
|  - Subscribes ONLY to Microsoft-Windows-BTH-BTHPORT ETW                 |
|  - Stops stale DangbeiRemoteSuiteETW session before StartTraceW         |
|  - 40 ms ControlTraceW(FLUSH) thread for low voice latency              |
|  - Extracts Voice60 / Key8 / Consumer6 / RawNotify                      |
|  - Serves \\.\pipe\DangbeiRemoteSuiteEtw (target idle WS: < 5 MB)       |
+-------------------------------------------------------------------------+
                                    |
         Binary Pipe Frames (magic=[0xDB, 0xE7], version=1, LE)
                                    v
+-------------------------------------------------------------------------+
| dangbei-suite.exe  (Unprivileged User-Space Tray Daemon)                |
|  - Mutex: Local\DangbeiRemoteSuiteTrayMutex                             |
|  - HbgDecoder -> WASAPI CABLE Input sink (16 kHz -> 48 kHz)             |
|  - HotkeyController (7 IMEs) + non-blocking WH_KEYBOARD_LL + 14 buttons |
|  - DXGI/GDI Capture Overlay + PinWindow HWNDs + Tray (tray-icon/muda)   |
|  - Control Pipe: \\.\pipe\DangbeiRemoteSuiteControl                     |
|  - Target idle WS: ~10–15 MB (combined idle WS <= 20 MB)                |
+-------------------------------------------------------------------------+
         |                                            |
         | On demand; exits(0) on close               | On demand; exits after idle
         v                                            v
+-----------------------------------+   +---------------------------------+
| dangbei-suite.exe --ui            |   | dangbei-suite.exe --ocr-worker  |
|  - eframe/egui (glow) + CJK font  |   |  - Loads onnxruntime.dll +      |
|  - Syncs via Control Named Pipe   |   |    PP-OCRv4 det/cls/rec models  |
|  - 0 MB when closed (no WebView2) |   |  - Pipe \\.\pipe\Dangbei...Ocr  |
+-----------------------------------+   +---------------------------------+
```

### 2.1 Named Pipe Security & SDDL

- **ETW Data Pipe** (`\\.\pipe\DangbeiRemoteSuiteEtw`):
  - Flags: `PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED`, `PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS` (`0x00000008`), `nMaxInstances = 4`.
  - SDDL Security Descriptor:
    ```text
    D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)S:(ML;;NW;;;ME)
    ```
    - **DACL**: `SY` (LocalSystem) & `BA` (Built-in Administrators) receive `GENERIC_ALL`; `IU` (Interactive Users) receive `GENERIC_READ | GENERIC_WRITE` so unprivileged `dangbei-suite.exe` can read ETW frames and send control commands (`StartCapture`, `StopCapture`, `GetStats`, `Ping`, `Shutdown`).
    - **SACL**: Medium Mandatory Integrity Level with `NO_WRITE_UP` (`S:(ML;;NW;;;ME)`), allowing Medium-IL user sessions to write commands without requiring `SeSecurityPrivilege` while blocking Low-IL sandboxes and remote network clients (`PIPE_REJECT_REMOTE_CLIENTS`).
- **Control Pipe** (`\\.\pipe\DangbeiRemoteSuiteControl`):
  - SDDL `D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;CO)` + `PIPE_REJECT_REMOTE_CLIENTS`; carries length-prefixed UTF-8 JSON RPCs between `--ui` and the tray daemon.

### 2.2 Binary Frame Format (`core-proto::ipc`)

All multi-byte fields are **little-endian**:

| Offset | Size | Field | Notes |
| :--- | :--- | :--- | :--- |
| `0` | `2` | `magic` | `[0xDB, 0xE7]` |
| `2` | `1` | `version` | `1` |
| `3` | `1` | `msg_type` | `0x01` Voice60, `0x02` Key8, `0x03` Consumer6, `0x04` RawNotify, `0x05` TruncatedWarning, `0x06` HeartbeatStats, `0x10` Command, `0x11` CommandAck |
| `4` | `2` | `payload_len` | `0..=4096` |
| `6` | `2` | `seq` | Wrapping monotonic counter |
| `8` | `payload_len` | `payload` | Exact message payload |

### 2.3 Cross-Crate Callback Boundary

`audio-win` stays decoupled from `capture-win`, `ocr-engine`, `translator`, and `app-tray` by defining a narrow `SuiteAction` enum (`ScreenshotRegion`, `ScreenshotOcr`, `ScreenshotTranslate`, `PinCapture`) and passing an `ActionCallbacks` struct into `execute_action(...)`.

---

## 3. On-Demand `--ui` & OCR Memory Unloading Lifecycle

1. **Zero Persistent WebView2 (`--ui`)**:
   - The resident `dangbei-suite.exe` tray process never creates an `eframe`/OpenGL context or loads CJK fonts.
   - Launching `dangbei-suite.exe --ui [--tab <device|keys|voice|ocr|support>]` acquires `Local\DangbeiRemoteSuiteUiMutex` (or focuses the existing `"当贝无线麦与截图套件 · Dangbei Remote Suite"` window via `FocusUi` / `FindWindowW`).
   - Closing the window exits the `--ui` subprocess immediately (`std::process::exit(0)`), guaranteeing **0 MB** UI/GPU/font retention in the background.
2. **OCR Worker Auto-Exit & Explicit Unload (`--ocr-worker` + `OcrManager::unload()`)**:
   - In tray runtime, RapidOCR ONNX requests spawn `dangbei-suite.exe --ocr-worker`, which dynamically loads `onnxruntime.dll` v1.22.0 and the three PP-OCRv4 models (`det`, `cls`, `rec`) only on demand and exits automatically after `ocr.idle_unload_secs` (default `90s`).
   - `ocr-engine::OcrManager` also exposes in-process `ensure_loaded()`, `is_loaded()`, and `unload()`, which drops all `ort::Session` handles and invokes `SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX)` on Windows to trim physical pages immediately.

---

## 4. Idle Memory Target vs Python + WebView2 Reference

| Component / Mode | Python + WebView2 Reference (`dangbei-remote-mic`) | `dangbei-remote-suite` (Pure Rust) |
| :--- | :--- | :--- |
| **Background Idle (Tray + ETW)** | ~126 MB (Python runtime + PyAV/NumPy + Edge WebView2) | **10–20 MB** (`dangbei-etw.exe` < 5 MB + `dangbei-suite.exe` ~10–15 MB) |
| **UI Open** | Persistent WebView2 in-process | On-demand `--ui` subprocess (`eframe`/`glow`); reclaimed 100% on close |
| **OCR Idle Overhead** | N/A | **0 MB** (`--ocr-worker` exited / `OcrManager::unload()` trimmed) |
