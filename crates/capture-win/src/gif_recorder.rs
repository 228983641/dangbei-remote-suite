use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Once};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
    DeleteObject, DrawTextW, EndPaint, FillRect, HFONT, HGDIOBJ, InvalidateRect, PAINTSTRUCT,
    PS_NULL, PS_SOLID, RoundRect, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey, VK_ESCAPE, VK_F8, VK_F9, VK_RETURN,
    VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, IDC_ARROW, KillTimer,
    LoadCursorW, MSG, PostMessageW, PostQuitMessage, RegisterClassW, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, SW_SHOWNOACTIVATE,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, ShowWindow, TranslateMessage, WM_CLOSE,
    WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_PAINT,
    WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::{CapturedImage, ScreenRect, capture_region, ensure_per_monitor_dpi_aware};

static REGISTER_GIF_BAR_CLASS: Once = Once::new();
const GIF_BAR_CLASS_NAME: PCWSTR = w!("DangbeiGifRecorderBar");
static REGISTER_GIF_BORDER_CLASS: Once = Once::new();
const GIF_BORDER_CLASS_NAME: PCWSTR = w!("DangbeiGifRecorderBorder");

/// Pure-Rust GIF encoder: converts a sequence of RGBA8 `CapturedImage` frames into an animated GIF.
pub fn encode_rgba_frames_to_gif(frames: &[CapturedImage], fps: u32) -> Result<Vec<u8>> {
    if frames.is_empty() {
        bail!("cannot encode empty GIF frame list");
    }
    let w = frames[0].width.min(u16::MAX as u32) as u16;
    let h = frames[0].height.min(u16::MAX as u32) as u16;
    if w == 0 || h == 0 {
        bail!("invalid GIF dimensions {w}x{h}");
    }

    let delay_cs = (100 / fps.clamp(1, 30)).max(2) as u16; // centiseconds
    let mut out = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut out, w, h, &[])
            .context("gif::Encoder::new failed")?;
        encoder
            .set_repeat(gif::Repeat::Infinite)
            .context("gif::Encoder::set_repeat failed")?;

        // Deduplicate consecutive identical frames by accumulating delay_cs (dramatically shrinks static GIFs)
        let mut idx = 0usize;
        while idx < frames.len() {
            let frame = &frames[idx];
            if frame.width as u16 != w || frame.height as u16 != h {
                idx += 1;
                continue;
            }
            let mut acc_delay = delay_cs;
            let mut next = idx + 1;
            while next < frames.len()
                && frames[next].width == frame.width
                && frames[next].height == frame.height
                && frames[next].rgba == frame.rgba
                && acc_delay <= 600
            {
                acc_delay = acc_delay.saturating_add(delay_cs);
                next += 1;
            }
            let mut pixels = frame.rgba.clone();
            let mut gf = gif::Frame::from_rgba_speed(w, h, &mut pixels, 10);
            gf.delay = acc_delay;
            encoder
                .write_frame(&gf)
                .context("gif::Encoder::write_frame failed")?;
            idx = next;
        }
    }
    Ok(out)
}

/// Encode RGBA8 frames to an animated GIF file on disk.
pub fn save_rgba_frames_to_gif(frames: &[CapturedImage], fps: u32, path: &Path) -> Result<()> {
    let bytes = encode_rgba_frames_to_gif(frames, fps)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

// 0 = recording, 1 = stop & save, 2 = cancel, 3 = paused
const REC_STATE_RUNNING: u8 = 0;
const REC_STATE_SAVE: u8 = 1;
const REC_STATE_CANCEL: u8 = 2;
const REC_STATE_PAUSED: u8 = 3;

const HK_GIF_PAUSE: i32 = 9101;
const HK_GIF_STOP: i32 = 9102;

struct GifBarState {
    started: Instant,
    #[allow(dead_code)]
    fps: u32,
    state_flag: Arc<AtomicU8>,
    frame_count: Arc<AtomicU32>,
    font: HFONT,
    bar_w: i32,
    bar_h: i32,
    dpi_scale: f32,
    pause_btn: RECT,
    stop_btn: RECT,
    cancel_btn: RECT,
}

impl Drop for GifBarState {
    fn drop(&mut self) {
        if !self.font.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.font.0));
            }
        }
    }
}

fn ensure_gif_bar_class() -> Result<HINSTANCE> {
    let hmod = unsafe { GetModuleHandleW(None) }.context("GetModuleHandleW failed")?;
    let hinst = HINSTANCE(hmod.0);
    let mut reg_err: Option<windows::core::Error> = None;

    REGISTER_GIF_BAR_CLASS.call_once(|| {
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(gif_bar_wnd_proc),
            hInstance: hinst,
            hCursor: cursor,
            lpszClassName: GIF_BAR_CLASS_NAME,
            ..Default::default()
        };
        if unsafe { RegisterClassW(&wc) } == 0 {
            let err = windows::core::Error::from_win32();
            if err.code().0 as u32 & 0xFFFF != 1410 {
                reg_err = Some(err);
            }
        }
    });

    if let Some(e) = reg_err {
        return Err(e).context("RegisterClassW(DangbeiGifRecorderBar) failed");
    }
    Ok(hinst)
}

fn ensure_gif_border_class() -> Result<HINSTANCE> {
    let hmod = unsafe { GetModuleHandleW(None) }.context("GetModuleHandleW failed")?;
    let hinst = HINSTANCE(hmod.0);
    let mut reg_err: Option<windows::core::Error> = None;

    REGISTER_GIF_BORDER_CLASS.call_once(|| {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(gif_border_wnd_proc),
            hInstance: hinst,
            lpszClassName: GIF_BORDER_CLASS_NAME,
            ..Default::default()
        };
        if unsafe { RegisterClassW(&wc) } == 0 {
            let err = windows::core::Error::from_win32();
            if err.code().0 as u32 & 0xFFFF != 1410 {
                reg_err = Some(err);
            }
        }
    });

    if let Some(e) = reg_err {
        return Err(e).context("RegisterClassW(DangbeiGifRecorderBorder) failed");
    }
    Ok(hinst)
}

unsafe extern "system" fn gif_border_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !hdc.is_invalid() {
                let mut rc = RECT::default();
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut rc);
                    let br = CreateSolidBrush(COLORREF(0x004444EF));
                    FillRect(hdc, &rc, br);
                    let _ = DeleteObject(HGDIOBJ(br.0));
                    let _ = EndPaint(hwnd, &ps);
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Compute clamped `(x, y)` for the floating GIF Stop/Cancel control bar so it never
/// falls outside `screen` bounds (even for fullscreen, top-edge, right-edge, or negative
/// multi-monitor coordinates).
pub fn compute_bar_position(
    norm: ScreenRect,
    screen: ScreenRect,
    bar_w: i32,
    bar_h: i32,
) -> (i32, i32) {
    let margin = 8;
    let min_x = screen.left + 4;
    let max_x = (screen.right - bar_w - 4).max(min_x);
    let min_y = screen.top + 4;
    let max_y = (screen.bottom - bar_h - 4).max(min_y);

    let bar_x = norm.left.clamp(min_x, max_x);
    let bar_y = if norm.top - bar_h - margin >= min_y {
        norm.top - bar_h - margin
    } else if norm.bottom + margin <= max_y {
        norm.bottom + margin
    } else {
        (norm.top + margin).clamp(min_y, max_y)
    };
    (bar_x, bar_y)
}

fn spawn_recording_border_strips(hinst: HINSTANCE, norm: ScreenRect) -> Vec<HWND> {
    const T: i32 = 2;
    let strips = [
        // Top strip just outside norm
        (norm.left - T, norm.top - T, norm.width() + T * 2, T),
        // Bottom strip just outside norm
        (norm.left - T, norm.bottom, norm.width() + T * 2, T),
        // Left strip just outside norm
        (norm.left - T, norm.top, T, norm.height()),
        // Right strip just outside norm
        (norm.right, norm.top, T, norm.height()),
    ];
    let mut hwnds = Vec::with_capacity(4);
    for (x, y, w, h) in strips {
        if w <= 0 || h <= 0 {
            continue;
        }
        if let Ok(hwnd) = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
                GIF_BORDER_CLASS_NAME,
                w!(""),
                WS_POPUP,
                x,
                y,
                w,
                h,
                None,
                None,
                hinst,
                None,
            )
        } && !hwnd.is_invalid()
        {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            hwnds.push(hwnd);
        }
    }
    hwnds
}

unsafe extern "system" fn gif_bar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
                let _ = SetTimer(hwnd, 1, 200, None);
                let _ = RegisterHotKey(hwnd, HK_GIF_PAUSE, HOT_KEY_MODIFIERS(0), VK_F8.0 as u32);
                let _ = RegisterHotKey(hwnd, HK_GIF_STOP, HOT_KEY_MODIFIERS(0), VK_F9.0 as u32);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_HOTKEY => {
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut GifBarState;
            if !ptr.is_null() {
                let st = unsafe { &*ptr };
                if wparam.0 as i32 == HK_GIF_PAUSE {
                    let cur = st.state_flag.load(Ordering::Acquire);
                    if cur == REC_STATE_RUNNING {
                        st.state_flag.store(REC_STATE_PAUSED, Ordering::Release);
                    } else if cur == REC_STATE_PAUSED {
                        st.state_flag.store(REC_STATE_RUNNING, Ordering::Release);
                    }
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if wparam.0 as i32 == HK_GIF_STOP {
                    st.state_flag.store(REC_STATE_SAVE, Ordering::Release);
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut GifBarState;
            if !ptr.is_null() {
                let st = unsafe { &*ptr };
                let cur = st.state_flag.load(Ordering::Acquire);
                if cur != REC_STATE_RUNNING && cur != REC_STATE_PAUSED {
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    return LRESULT(0);
                }
            }
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !hdc.is_invalid() {
                let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut GifBarState;
                if !ptr.is_null() {
                    let st = unsafe { &*ptr };
                    let bg_rc = RECT {
                        left: 0,
                        top: 0,
                        right: st.bar_w,
                        bottom: st.bar_h,
                    };
                    let paused = st.state_flag.load(Ordering::Acquire) == REC_STATE_PAUSED;
                    let frames = st.frame_count.load(Ordering::Relaxed);
                    let secs = st.started.elapsed().as_secs();
                    let rad = (7.0 * st.dpi_scale).round() as i32;
                    unsafe {
                        let bg = CreateSolidBrush(COLORREF(0x002B221E)); // M3 Dark Slate #1E222B
                        let border = CreatePen(PS_SOLID, 1, COLORREF(0x00524138));
                        let no_pen = CreatePen(PS_NULL, 0, COLORREF(0));
                        FillRect(hdc, &bg_rc, bg);
                        let pp = SelectObject(hdc, HGDIOBJ(border.0));
                        let pb = SelectObject(hdc, HGDIOBJ(bg.0));
                        let _ = RoundRect(hdc, 0, 0, st.bar_w, st.bar_h, rad, rad);
                        SelectObject(hdc, pb);
                        SelectObject(hdc, pp);
                        let _ = DeleteObject(HGDIOBJ(bg.0));
                        let _ = DeleteObject(HGDIOBJ(border.0));

                        let dot = if paused {
                            "⏸"
                        } else if (st.started.elapsed().as_millis() / 500) % 2 == 0 {
                            "●"
                        } else {
                            "○"
                        };
                        let label = format!(
                            "{dot} {:02}:{:02} · {}帧",
                            secs / 60,
                            secs % 60,
                            frames
                        );
                        let lbl_rc = RECT {
                            left: (8.0 * st.dpi_scale).round() as i32,
                            top: 2,
                            right: st.pause_btn.left - 4,
                            bottom: st.bar_h - 2,
                        };
                        let lbl_col = if paused {
                            COLORREF(0x000B9EF5) // Amber
                        } else {
                            COLORREF(0x005555FF) // Red
                        };
                        draw_bar_text(hdc, st.font, &lbl_rc, &label, lbl_col);

                        let pause_bg = CreateSolidBrush(if paused {
                            COLORREF(0x00EB6325)
                        } else {
                            COLORREF(0x004B3B33)
                        });
                        let pp = SelectObject(hdc, HGDIOBJ(no_pen.0));
                        let pb = SelectObject(hdc, HGDIOBJ(pause_bg.0));
                        let _ = RoundRect(
                            hdc,
                            st.pause_btn.left,
                            st.pause_btn.top,
                            st.pause_btn.right,
                            st.pause_btn.bottom,
                            rad,
                            rad,
                        );
                        SelectObject(hdc, pb);
                        let _ = DeleteObject(HGDIOBJ(pause_bg.0));
                        draw_bar_text(
                            hdc,
                            st.font,
                            &st.pause_btn,
                            if paused { "继续(F8)" } else { "暂停(F8)" },
                            COLORREF(0x00FFFFFF),
                        );

                        let stop_bg = CreateSolidBrush(COLORREF(0x004AA316));
                        let pb = SelectObject(hdc, HGDIOBJ(stop_bg.0));
                        let _ = RoundRect(
                            hdc,
                            st.stop_btn.left,
                            st.stop_btn.top,
                            st.stop_btn.right,
                            st.stop_btn.bottom,
                            rad,
                            rad,
                        );
                        SelectObject(hdc, pb);
                        let _ = DeleteObject(HGDIOBJ(stop_bg.0));
                        draw_bar_text(hdc, st.font, &st.stop_btn, "完成(F9)", COLORREF(0x00FFFFFF));

                        let cancel_bg = CreateSolidBrush(COLORREF(0x002626DC));
                        let pb = SelectObject(hdc, HGDIOBJ(cancel_bg.0));
                        let _ = RoundRect(
                            hdc,
                            st.cancel_btn.left,
                            st.cancel_btn.top,
                            st.cancel_btn.right,
                            st.cancel_btn.bottom,
                            rad,
                            rad,
                        );
                        SelectObject(hdc, pb);
                        SelectObject(hdc, pp);
                        let _ = DeleteObject(HGDIOBJ(cancel_bg.0));
                        let _ = DeleteObject(HGDIOBJ(no_pen.0));
                        draw_bar_text(hdc, st.font, &st.cancel_btn, "取消", COLORREF(0x00FFFFFF));
                    }
                }
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut GifBarState;
            if !ptr.is_null() {
                let st = unsafe { &*ptr };
                if x >= st.pause_btn.left
                    && x < st.pause_btn.right
                    && y >= st.pause_btn.top
                    && y < st.pause_btn.bottom
                {
                    let cur = st.state_flag.load(Ordering::Acquire);
                    st.state_flag.store(
                        if cur == REC_STATE_PAUSED {
                            REC_STATE_RUNNING
                        } else {
                            REC_STATE_PAUSED
                        },
                        Ordering::Release,
                    );
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if x >= st.stop_btn.left
                    && x < st.stop_btn.right
                    && y >= st.stop_btn.top
                    && y < st.stop_btn.bottom
                {
                    st.state_flag.store(REC_STATE_SAVE, Ordering::Release);
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                } else if x >= st.cancel_btn.left
                    && x < st.cancel_btn.right
                    && y >= st.cancel_btn.top
                    && y < st.cancel_btn.bottom
                {
                    st.state_flag.store(REC_STATE_CANCEL, Ordering::Release);
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut GifBarState;
            if !ptr.is_null() {
                let st = unsafe { &*ptr };
                if vk == VK_ESCAPE.0 {
                    st.state_flag.store(REC_STATE_CANCEL, Ordering::Release);
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                } else if vk == VK_RETURN.0 || vk == VK_F9.0 {
                    st.state_flag.store(REC_STATE_SAVE, Ordering::Release);
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                } else if vk == VK_SPACE.0 || vk == VK_F8.0 {
                    let cur = st.state_flag.load(Ordering::Acquire);
                    st.state_flag.store(
                        if cur == REC_STATE_PAUSED {
                            REC_STATE_RUNNING
                        } else {
                            REC_STATE_PAUSED
                        },
                        Ordering::Release,
                    );
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe {
                let _ = UnregisterHotKey(hwnd, HK_GIF_PAUSE);
                let _ = UnregisterHotKey(hwnd, HK_GIF_STOP);
                let _ = KillTimer(hwnd, 1);
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut GifBarState;
            if !ptr.is_null() {
                unsafe {
                    drop(Box::from_raw(ptr));
                }
            }
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn draw_bar_text(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    font: HFONT,
    rc: &RECT,
    text: &str,
    color: COLORREF,
) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut r = *rc;
    unsafe {
        let prev = if !font.is_invalid() {
            SelectObject(hdc, HGDIOBJ(font.0))
        } else {
            HGDIOBJ::default()
        };
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, color);
        DrawTextW(hdc, &mut wide, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        if !prev.is_invalid() {
            SelectObject(hdc, prev);
        }
    }
}

/// Interactive region GIF recorder: shows a compact floating Stop/Cancel bar anchored outside
/// `region`, captures frames at `fps` until Stop (`Enter`/`F9`/click), Cancel (`Esc`/click), or
/// `max_duration_secs`, and writes the pure-Rust animated `.gif` to `out_path`.
pub fn run_region_gif_recorder(
    region: ScreenRect,
    fps: u32,
    max_duration_secs: u64,
    out_path: &Path,
) -> Result<Option<PathBuf>> {
    ensure_per_monitor_dpi_aware();
    let norm = region.normalized();
    if norm.width() < 8 || norm.height() < 8 {
        bail!("GIF recording region too small: {:?}", norm);
    }

    let eff_fps = fps.clamp(5, 20);
    let state_flag = Arc::new(AtomicU8::new(REC_STATE_RUNNING));
    let frame_count = Arc::new(AtomicU32::new(0));
    let capture_done = Arc::new(AtomicBool::new(false));
    let frames_out: Arc<std::sync::Mutex<Vec<CapturedImage>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));

    // Spawn frame capture thread
    let flag_cap = Arc::clone(&state_flag);
    let count_cap = Arc::clone(&frame_count);
    let done_cap = Arc::clone(&capture_done);
    let frames_cap = Arc::clone(&frames_out);
    let max_dur = Duration::from_secs(max_duration_secs.clamp(3, 60));
    let frame_interval = Duration::from_millis((1000 / eff_fps).max(40) as u64);

    let cap_handle = thread::Builder::new()
        .name("DangbeiGifCapture".to_owned())
        .spawn(move || {
            let started = Instant::now();
            loop {
                let cur = flag_cap.load(Ordering::Acquire);
                if cur == REC_STATE_SAVE || cur == REC_STATE_CANCEL {
                    break;
                }
                if cur == REC_STATE_PAUSED {
                    thread::sleep(Duration::from_millis(50));
                    continue;
                }
                if started.elapsed() >= max_dur {
                    flag_cap.store(REC_STATE_SAVE, Ordering::Release);
                    break;
                }
                let tick = Instant::now();
                if let Ok(frame) = capture_region(norm) {
                    if let Ok(mut guard) = frames_cap.lock() {
                        guard.push(frame);
                        count_cap.store(guard.len() as u32, Ordering::Relaxed);
                    }
                }
                let elapsed = tick.elapsed();
                if elapsed < frame_interval {
                    thread::sleep(frame_interval - elapsed);
                }
            }
            done_cap.store(true, Ordering::Release);
        })
        .context("spawn GIF capture thread")?;

    // Run floating control bar + live recording border strips on current thread
    let hinst = ensure_gif_bar_class()?;
    let border_hwnds = if let Ok(bh) = ensure_gif_border_class() {
        spawn_recording_border_strips(bh, norm)
    } else {
        Vec::new()
    };
    let dpi_scale = {
        let dpi = unsafe { GetDpiForSystem() };
        if dpi >= 96 {
            (dpi as f32 / 96.0).clamp(1.0, 3.0)
        } else {
            1.0
        }
    };
    let sc = |v: i32| ((v as f32) * dpi_scale).round().max(1.0) as i32;
    let font = unsafe {
        CreateFontW(
            -sc(14),
            0,
            0,
            0,
            500,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            w!("Microsoft YaHei UI"),
        )
    };
    let bar_w = sc(390);
    let bar_h = sc(40);
    let screen = unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(bar_w + 16);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(bar_h + 16);
        ScreenRect::from_xywh(vx, vy, vw, vh)
    };
    let (bar_x, bar_y) = compute_bar_position(norm, screen, bar_w, bar_h);
    let pad_y = sc(6);
    let btn_b = bar_h - pad_y;
    let gap = sc(6);
    let cancel_w = sc(54);
    let stop_w = sc(82);
    let pause_w = sc(82);
    let cancel_r = bar_w - sc(8);
    let cancel_l = cancel_r - cancel_w;
    let stop_r = cancel_l - gap;
    let stop_l = stop_r - stop_w;
    let pause_r = stop_l - gap;
    let pause_l = pause_r - pause_w;

    let bar_state = Box::new(GifBarState {
        started: Instant::now(),
        fps: eff_fps,
        state_flag: Arc::clone(&state_flag),
        frame_count: Arc::clone(&frame_count),
        font,
        bar_w,
        bar_h,
        dpi_scale,
        pause_btn: RECT {
            left: pause_l,
            top: pad_y,
            right: pause_r,
            bottom: btn_b,
        },
        stop_btn: RECT {
            left: stop_l,
            top: pad_y,
            right: stop_r,
            bottom: btn_b,
        },
        cancel_btn: RECT {
            left: cancel_l,
            top: pad_y,
            right: cancel_r,
            bottom: btn_b,
        },
    });
    let ptr = Box::into_raw(bar_state);
    let hwnd_res = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            GIF_BAR_CLASS_NAME,
            w!("Dangbei GIF Recorder"),
            WS_POPUP,
            bar_x,
            bar_y,
            bar_w,
            bar_h,
            None,
            None,
            hinst,
            Some(ptr.cast()),
        )
    };

    match hwnd_res {
        Ok(hwnd) if !hwnd.is_invalid() => unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        },
        _ => {
            unsafe {
                drop(Box::from_raw(ptr));
            }
            state_flag.store(REC_STATE_CANCEL, Ordering::Release);
        }
    }

    for bh in border_hwnds {
        unsafe {
            let _ = DestroyWindow(bh);
        }
    }

    let _ = cap_handle.join();
    if state_flag.load(Ordering::Acquire) != REC_STATE_SAVE {
        return Ok(None);
    }

    let frames = frames_out.lock().unwrap().clone();
    if frames.is_empty() {
        return Ok(None);
    }
    save_rgba_frames_to_gif(&frames, eff_fps, out_path)?;
    Ok(Some(out_path.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gif_encoding_roundtrip_writes_valid_gif89a() {
        let f1 = CapturedImage::from_solid(32, 24, 0, 0, [255, 0, 0, 255]).unwrap();
        let f2 = CapturedImage::from_solid(32, 24, 0, 0, [0, 255, 0, 255]).unwrap();
        let f3 = CapturedImage::from_solid(32, 24, 0, 0, [0, 0, 255, 255]).unwrap();

        let bytes = encode_rgba_frames_to_gif(&[f1, f2, f3], 12).expect("encode gif");
        assert!(bytes.len() > 32);
        assert_eq!(&bytes[0..6], b"GIF89a");

        // Decode back with `gif::DecodeOptions` to confirm 3 valid frames
        let mut decoder = gif::DecodeOptions::new()
            .read_info(std::io::Cursor::new(&bytes))
            .expect("decode gif header");
        assert_eq!(decoder.width(), 32);
        assert_eq!(decoder.height(), 24);
        let mut frame_count = 0usize;
        while let Some(_frame) = decoder.read_next_frame().expect("read frame") {
            frame_count += 1;
        }
        assert_eq!(frame_count, 3);
    }

    #[test]
    fn gif_encoding_rejects_empty_frames() {
        assert!(encode_rgba_frames_to_gif(&[], 10).is_err());
    }

    #[test]
    fn gif_bar_position_clamps_fullscreen_edge_and_negative_monitors() {
        let screen = ScreenRect::from_xywh(0, 0, 1920, 1080);
        // Normal region: anchored above
        assert_eq!(
            compute_bar_position(ScreenRect::new(200, 200, 600, 500), screen, 320, 36),
            (200, 156)
        );
        // Top-edge region: anchored below
        assert_eq!(
            compute_bar_position(ScreenRect::new(200, 10, 600, 300), screen, 320, 36),
            (200, 308)
        );
        // Fullscreen region: clamped safely inside top of screen (never off-screen!)
        let (fx, fy) = compute_bar_position(screen, screen, 320, 36);
        assert!(fx >= screen.left && fx + 320 <= screen.right);
        assert!(fy >= screen.top && fy + 36 <= screen.bottom);
        // Right-edge narrow region: clamped left so bar stays visible
        let (rx, _) = compute_bar_position(ScreenRect::new(1850, 400, 1910, 600), screen, 320, 36);
        assert!(rx + 320 <= screen.right);
        // Negative-origin secondary monitor
        let multi = ScreenRect::new(-1920, 0, 1920, 1080);
        let (mx, my) = compute_bar_position(ScreenRect::new(-1800, 200, -1400, 500), multi, 320, 36);
        assert_eq!((mx, my), (-1800, 156));
    }
}
