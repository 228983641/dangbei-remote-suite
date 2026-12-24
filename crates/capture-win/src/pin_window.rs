use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once, mpsc};
use std::thread::JoinHandle;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, CreateSolidBrush, DIB_RGB_COLORS,
    DeleteObject, EndPaint, FillRect, HALFTONE, HBRUSH, InvalidateRect, PAINTSTRUCT,
    SetBrushOrgEx, SetStretchBltMode, StretchDIBits,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetClientRect, GetCursorPos, GetMessageW, GetWindowLongPtrW, GetWindowRect,
    IDC_SIZEALL, LWA_ALPHA, LoadCursorW, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
    SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetLayeredWindowAttributes,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WM_CLOSE, WM_CREATE,
    WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::{CapturedImage, clipboard, ensure_per_monitor_dpi_aware};

static REGISTER_PIN_CLASS: Once = Once::new();
const PIN_CLASS_NAME: PCWSTR = w!("DangbeiCapturePinWindow");

/// Handle to a floating Pin-on-Top window running on its own Win32 message-loop thread.
pub struct PinHandle {
    pub hwnd: isize,
    open: Arc<AtomicBool>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl PinHandle {
    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }

    /// Close the pin window cleanly and wait for its Win32 message-loop thread to exit.
    pub fn close(&self) {
        if self.hwnd != 0 && self.open.load(Ordering::Acquire) {
            unsafe {
                let _ = PostMessageW(
                    HWND(self.hwnd as *mut _),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        if let Ok(mut guard) = self.join.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
    }
}

impl Drop for PinHandle {
    fn drop(&mut self) {
        self.close();
    }
}

struct PinWindowState {
    image: CapturedImage,
    /// Top-down 32-bit BGRA pixels for `StretchDIBits`.
    bgra: Vec<u8>,
    zoom: f32,
    opacity: u8,
    dragging: bool,
    drag_start_cursor: POINT,
    drag_start_win: POINT,
    open_flag: Arc<AtomicBool>,
}

impl PinWindowState {
    fn new(image: CapturedImage, open_flag: Arc<AtomicBool>) -> Self {
        let mut bgra = Vec::with_capacity(image.rgba.len());
        for px in image.rgba.chunks_exact(4) {
            bgra.push(px[2]);
            bgra.push(px[1]);
            bgra.push(px[0]);
            bgra.push(px[3]);
        }
        Self {
            image,
            bgra,
            zoom: 1.0,
            opacity: 255,
            dragging: false,
            drag_start_cursor: POINT::default(),
            drag_start_win: POINT::default(),
            open_flag,
        }
    }

    fn scaled_size(&self) -> (i32, i32) {
        let w = ((self.image.width as f32) * self.zoom).round().max(32.0) as i32;
        let h = ((self.image.height as f32) * self.zoom).round().max(32.0) as i32;
        (w, h)
    }
}

/// Spawn a floating Pin-on-Top window at the image's captured virtual-screen origin.
pub fn spawn_pin_window(image: CapturedImage) -> Result<PinHandle> {
    let x = image.origin_x;
    let y = image.origin_y;
    spawn_pin_window_at(image, x, y, true)
}

/// Spawn a floating Pin-on-Top window at explicit `(x, y)` coordinates and visibility.
pub fn spawn_pin_window_at(
    image: CapturedImage,
    x: i32,
    y: i32,
    initially_visible: bool,
) -> Result<PinHandle> {
    ensure_per_monitor_dpi_aware();
    let open = Arc::new(AtomicBool::new(false));
    let open_thread = Arc::clone(&open);
    let (tx, rx) = mpsc::sync_channel::<Result<isize>>(1);

    let join = std::thread::Builder::new()
        .name("dangbei-pin-window".to_string())
        .spawn(move || {
            let init_res = create_and_run_pin_loop(image, x, y, initially_visible, open_thread, tx);
            if init_res.is_err() {
                // Error already reported via channel if creation failed before loop.
            }
        })
        .context("spawn pin window thread failed")?;

    let hwnd = rx
        .recv()
        .context("pin window thread exited before reporting HWND")??;

    Ok(PinHandle {
        hwnd,
        open,
        join: Mutex::new(Some(join)),
    })
}

fn ensure_pin_class_registered() -> Result<HINSTANCE> {
    let hmod = unsafe { GetModuleHandleW(None) }.context("GetModuleHandleW failed")?;
    let hinst = HINSTANCE(hmod.0);
    let mut reg_err: Option<windows::core::Error> = None;

    REGISTER_PIN_CLASS.call_once(|| {
        let cursor = unsafe { LoadCursorW(None, IDC_SIZEALL) }.unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(pin_wnd_proc),
            hInstance: hinst,
            hCursor: cursor,
            lpszClassName: PIN_CLASS_NAME,
            ..Default::default()
        };
        let atom = unsafe { RegisterClassW(&wc) };
        if atom == 0 {
            let err = windows::core::Error::from_win32();
            // ERROR_CLASS_ALREADY_EXISTS = 1410
            if err.code().0 as u32 & 0xFFFF != 1410 {
                reg_err = Some(err);
            }
        }
    });

    if let Some(e) = reg_err {
        return Err(e).context("RegisterClassW(DangbeiCapturePinWindow) failed");
    }
    Ok(hinst)
}

fn create_and_run_pin_loop(
    image: CapturedImage,
    x: i32,
    y: i32,
    initially_visible: bool,
    open_flag: Arc<AtomicBool>,
    tx: mpsc::SyncSender<Result<isize>>,
) -> Result<()> {
    let hinst = match ensure_pin_class_registered() {
        Ok(h) => h,
        Err(e) => {
            let _ = tx.send(Err(anyhow::anyhow!("{e:#}")));
            return Err(e);
        }
    };

    let w = (image.width as i32).max(32);
    let h = (image.height as i32).max(32);
    let state = Box::new(PinWindowState::new(image, Arc::clone(&open_flag)));
    let state_ptr = Box::into_raw(state);

    let hwnd_res = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            PIN_CLASS_NAME,
            w!("Dangbei Pin"),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            hinst,
            Some(state_ptr.cast()),
        )
    };

    let hwnd = match hwnd_res {
        Ok(hwnd) if !hwnd.is_invalid() => hwnd,
        Ok(_) | Err(_) => {
            unsafe {
                drop(Box::from_raw(state_ptr));
            }
            let err = windows::core::Error::from_win32();
            let msg = anyhow::anyhow!("CreateWindowExW(Pin) failed: {err}");
            let _ = tx.send(Err(anyhow::anyhow!("{msg}")));
            return Err(msg);
        }
    };

    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        let _ = ShowWindow(hwnd, if initially_visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
    }

    open_flag.store(true, Ordering::Release);
    if tx.send(Ok(hwnd.0 as isize)).is_err() {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        bail!("pin handle receiver dropped");
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    open_flag.store(false, Ordering::Release);
    Ok(())
}

unsafe fn get_pin_state<'a>(hwnd: HWND) -> Option<&'a mut PinWindowState> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut PinWindowState;
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { &mut *ptr })
    }
}

unsafe extern "system" fn pin_wnd_proc(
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
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !hdc.is_invalid() {
                if let Some(state) = unsafe { get_pin_state(hwnd) } {
                    let mut rc = RECT::default();
                    unsafe {
                        let _ = GetClientRect(hwnd, &mut rc);
                    }
                    let cw = (rc.right - rc.left).max(1);
                    let ch = (rc.bottom - rc.top).max(1);

                    let bmi = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: state.image.width as i32,
                            biHeight: -(state.image.height as i32), // top-down
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            biSizeImage: 0,
                            biXPelsPerMeter: 0,
                            biYPelsPerMeter: 0,
                            biClrUsed: 0,
                            biClrImportant: 0,
                        },
                        bmiColors: [Default::default(); 1],
                    };

                    unsafe {
                        SetStretchBltMode(hdc, HALFTONE);
                        let _ = SetBrushOrgEx(hdc, 0, 0, None);
                        StretchDIBits(
                            hdc,
                            0,
                            0,
                            cw,
                            ch,
                            0,
                            0,
                            state.image.width as i32,
                            state.image.height as i32,
                            Some(state.bgra.as_ptr().cast()),
                            &bmi,
                            DIB_RGB_COLORS,
                            windows::Win32::Graphics::Gdi::SRCCOPY,
                        );

                        // Crisp 1px accent frame around pinned capture
                        let border_brush = CreateSolidBrush(COLORREF(0x00FF901E));
                        if !border_brush.is_invalid() {
                            draw_frame_rect(hdc, &rc, border_brush);
                            let _ = DeleteObject(border_brush);
                        }
                    }
                }
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(state) = unsafe { get_pin_state(hwnd) } {
                let mut pt = POINT::default();
                let mut wrc = RECT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    let _ = GetWindowRect(hwnd, &mut wrc);
                    SetCapture(hwnd);
                }
                state.dragging = true;
                state.drag_start_cursor = pt;
                state.drag_start_win = POINT {
                    x: wrc.left,
                    y: wrc.top,
                };
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(state) = unsafe { get_pin_state(hwnd) }
                && state.dragging
            {
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                }
                let dx = pt.x - state.drag_start_cursor.x;
                let dy = pt.y - state.drag_start_cursor.y;
                if dx != 0 || dy != 0 {
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            state.drag_start_win.x + dx,
                            state.drag_start_win.y + dy,
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOZORDER | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE,
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some(state) = unsafe { get_pin_state(hwnd) }
                && state.dragging
            {
                state.dragging = false;
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            unsafe {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            if let Some(state) = unsafe { get_pin_state(hwnd) } {
                let delta = ((wparam.0 >> 16) as u16) as i16;
                let steps = (delta as f32) / 120.0;
                let ctrl_down = (unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0;

                if ctrl_down {
                    // Opacity: 20% (51) .. 100% (255)
                    let next = (state.opacity as f32 + steps * 20.0).round().clamp(51.0, 255.0) as u8;
                    state.opacity = next;
                    unsafe {
                        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), next, LWA_ALPHA);
                    }
                } else {
                    // Zoom: 0.25x .. 4.0x
                    let factor = if steps >= 0.0 {
                        1.1_f32.powf(steps)
                    } else {
                        1.0 / 1.1_f32.powf(-steps)
                    };
                    state.zoom = (state.zoom * factor).clamp(0.25, 4.0);
                    let (nw, nh) = state.scaled_size();
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            0,
                            0,
                            nw,
                            nh,
                            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE,
                        );
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                unsafe {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                return LRESULT(0);
            }
            if vk == b'C' as u16 {
                let ctrl_down = (unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0;
                if ctrl_down
                    && let Some(state) = unsafe { get_pin_state(hwnd) }
                {
                    let _ = clipboard::copy_image_rgba(&state.image);
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut PinWindowState;
            if !ptr.is_null() {
                let state = unsafe { Box::from_raw(ptr) };
                state.open_flag.store(false, Ordering::Release);
                drop(state);
            }
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe fn draw_frame_rect(hdc: windows::Win32::Graphics::Gdi::HDC, rc: &RECT, brush: HBRUSH) {
    let top = RECT {
        left: rc.left,
        top: rc.top,
        right: rc.right,
        bottom: rc.top + 1,
    };
    let bottom = RECT {
        left: rc.left,
        top: (rc.bottom - 1).max(rc.top),
        right: rc.right,
        bottom: rc.bottom,
    };
    let left = RECT {
        left: rc.left,
        top: rc.top,
        right: rc.left + 1,
        bottom: rc.bottom,
    };
    let right = RECT {
        left: (rc.right - 1).max(rc.left),
        top: rc.top,
        right: rc.right,
        bottom: rc.bottom,
    };
    unsafe {
        FillRect(hdc, &top, brush);
        FillRect(hdc, &bottom, brush);
        FillRect(hdc, &left, brush);
        FillRect(hdc, &right, brush);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pin_window_offscreen_create_close_stress() {
        let _lock = crate::tests::ui_test_lock().lock().unwrap();
        let img = CapturedImage::from_solid(96, 64, -32000, -32000, [30, 144, 255, 255]).unwrap();

        for _ in 0..8 {
            let handle = spawn_pin_window_at(img.clone(), -32000, -32000, false)
                .expect("spawn offscreen pin window");
            assert_ne!(handle.hwnd, 0);
            assert!(handle.is_open());
            handle.close();
            assert!(!handle.is_open());
        }
    }

    #[test]
    fn test_pin_window_drop_closes_cleanly() {
        let _lock = crate::tests::ui_test_lock().lock().unwrap();
        let img = CapturedImage::from_solid(64, 48, -32000, -32000, [10, 200, 120, 255]).unwrap();
        let handle = spawn_pin_window_at(img, -32000, -32000, false)
            .expect("spawn offscreen pin window");
        let hwnd = HWND(handle.hwnd as *mut _);
        assert!(unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(hwnd) }.as_bool());
        drop(handle);
        assert!(!unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(hwnd) }.as_bool());
    }
}
