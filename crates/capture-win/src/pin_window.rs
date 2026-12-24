use std::path::Path;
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
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RIGHT,
    VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_DBLCLKS, CREATESTRUCTW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetClientRect, GetCursorPos,
    GetMessageW, GetWindowLongPtrW, GetWindowRect, IDC_CROSS, IDC_SIZEALL, LWA_ALPHA, LoadCursorW,
    MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SetCursor, SetForegroundWindow, SetLayeredWindowAttributes, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, TrackPopupMenu,
    TranslateMessage, WM_CLOSE, WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_RBUTTONUP, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::annotate::{Annotation, AnnotationStack, rasterize_annotation};
use crate::{CapturedImage, clipboard, ensure_per_monitor_dpi_aware};

static REGISTER_PIN_CLASS: Once = Once::new();
const PIN_CLASS_NAME: PCWSTR = w!("DangbeiCapturePinWindow");

const CMD_COPY: usize = 1001;
const CMD_SAVE: usize = 1002;
const CMD_OCR: usize = 1003;
const CMD_TRANSLATE: usize = 1004;
const CMD_OPACITY_100: usize = 1010;
const CMD_OPACITY_80: usize = 1011;
const CMD_OPACITY_60: usize = 1012;
const CMD_OPACITY_40: usize = 1013;
const CMD_OPACITY_20: usize = 1014;
const CMD_ANN_TOGGLE: usize = 1020;
const CMD_ANN_ARROW: usize = 1021;
const CMD_ANN_RECT: usize = 1022;
const CMD_ANN_MOSAIC: usize = 1023;
const CMD_ANN_BLUR: usize = 1024;
const CMD_ANN_UNDO: usize = 1025;
const CMD_CLOSE: usize = 1099;

/// Optional host callbacks invoked from a Pin window's right-click context menu.
#[derive(Clone, Default)]
pub struct PinCallbacks {
    pub on_ocr: Option<Arc<dyn Fn(CapturedImage) + Send + Sync>>,
    pub on_translate: Option<Arc<dyn Fn(CapturedImage) + Send + Sync>>,
    pub on_save: Option<Arc<dyn Fn(CapturedImage) + Send + Sync>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinAnnotateTool {
    Arrow,
    Rect,
    Mosaic,
    Blur,
}

/// Map number keys `'1'..='9'` (or numpad `1..=9`) to 10%..90% opacity and `'0'` / numpad `0` to 100% opacity (C2).
pub fn opacity_for_digit_key(vk: u16) -> Option<u8> {
    match vk {
        x if x == b'0' as u16 || x == 0x60 => Some(255),
        x if x >= b'1' as u16 && x <= b'9' as u16 => {
            let pct = (x - b'0' as u16) as u32 * 10;
            Some(((pct * 255) / 100).max(26) as u8)
        }
        x if (0x61..=0x69).contains(&x) => {
            let pct = (x - 0x60) as u32 * 10;
            Some(((pct * 255) / 100).max(26) as u8)
        }
        _ => None,
    }
}

/// Map arrow keys to 1px (or 10px with Shift) nudge deltas `(dx, dy)` (C2).
pub fn nudge_delta_for_key(vk: u16, shift: bool) -> Option<(i32, i32)> {
    let step = if shift { 10 } else { 1 };
    if vk == VK_LEFT.0 {
        Some((-step, 0))
    } else if vk == VK_RIGHT.0 {
        Some((step, 0))
    } else if vk == VK_UP.0 {
        Some((0, -step))
    } else if vk == VK_DOWN.0 {
        Some((0, step))
    } else {
        None
    }
}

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
    base_image: CapturedImage,
    rendered_image: CapturedImage,
    /// Top-down 32-bit BGRA pixels for `StretchDIBits`.
    bgra: Vec<u8>,
    zoom: f32,
    opacity: u8,
    dragging: bool,
    drag_start_cursor: POINT,
    drag_start_win: POINT,
    annotate_mode: bool,
    annotate_tool: PinAnnotateTool,
    annotating_drag: Option<(i32, i32)>,
    preview_ann: Option<Annotation>,
    annotations: AnnotationStack,
    callbacks: PinCallbacks,
    open_flag: Arc<AtomicBool>,
}

impl PinWindowState {
    fn new(image: CapturedImage, callbacks: PinCallbacks, open_flag: Arc<AtomicBool>) -> Self {
        let bgra = rgba_to_bgra(&image.rgba);
        Self {
            rendered_image: image.clone(),
            base_image: image,
            bgra,
            zoom: 1.0,
            opacity: 255,
            dragging: false,
            drag_start_cursor: POINT::default(),
            drag_start_win: POINT::default(),
            annotate_mode: false,
            annotate_tool: PinAnnotateTool::Arrow,
            annotating_drag: None,
            preview_ann: None,
            annotations: AnnotationStack::new(),
            callbacks,
            open_flag,
        }
    }

    fn scaled_size(&self) -> (i32, i32) {
        let w = ((self.base_image.width as f32) * self.zoom).round().max(32.0) as i32;
        let h = ((self.base_image.height as f32) * self.zoom).round().max(32.0) as i32;
        (w, h)
    }

    fn client_to_image(&self, cx: i32, cy: i32) -> (i32, i32) {
        let z = self.zoom.max(0.05);
        let ix = ((cx as f32) / z).round() as i32;
        let iy = ((cy as f32) / z).round() as i32;
        (
            ix.clamp(0, self.base_image.width as i32 - 1),
            iy.clamp(0, self.base_image.height as i32 - 1),
        )
    }

    fn rebuild_rendered(&mut self) {
        let mut img = if self.annotations.is_empty() {
            self.base_image.clone()
        } else {
            self.annotations.render_onto(&self.base_image)
        };
        if let Some(ref prev) = self.preview_ann {
            rasterize_annotation(&mut img, prev);
        }
        self.bgra = rgba_to_bgra(&img.rgba);
        self.rendered_image = img;
    }

    fn build_pin_annotation(&self, x1: i32, y1: i32, x2: i32, y2: i32) -> Annotation {
        let min_x = x1.min(x2);
        let min_y = y1.min(y2);
        let w = (x2 - x1).abs();
        let h = (y2 - y1).abs();
        match self.annotate_tool {
            PinAnnotateTool::Arrow => Annotation::Arrow {
                x1,
                y1,
                x2,
                y2,
                stroke_width: 3,
                color: [239, 68, 68, 255],
            },
            PinAnnotateTool::Rect => Annotation::Rect {
                x: min_x,
                y: min_y,
                w,
                h,
                stroke_width: 3,
                color: [239, 68, 68, 255],
            },
            PinAnnotateTool::Mosaic => Annotation::Mosaic {
                x: min_x,
                y: min_y,
                w,
                h,
                block_size: 10,
            },
            PinAnnotateTool::Blur => Annotation::GaussianBlur {
                x: min_x,
                y: min_y,
                w,
                h,
                radius: 6,
            },
        }
    }

    fn trigger_save(&self) {
        if let Some(cb) = &self.callbacks.on_save {
            cb(self.rendered_image.clone());
        } else {
            let dir = std::env::var_os("USERPROFILE")
                .map(|u| std::path::PathBuf::from(u).join("Pictures").join("DangbeiScreenshots"))
                .unwrap_or_else(std::env::temp_dir);
            let _ = std::fs::create_dir_all(&dir);
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let _ = self
                .rendered_image
                .save_png(dir.join(format!("dangbei_pin_{ts}.png")));
        }
    }
}

fn rgba_to_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut bgra = Vec::with_capacity(rgba.len());
    for px in rgba.chunks_exact(4) {
        bgra.push(px[2]);
        bgra.push(px[1]);
        bgra.push(px[0]);
        bgra.push(px[3]);
    }
    bgra
}

/// Spawn a floating Pin-on-Top window at the image's captured virtual-screen origin.
pub fn spawn_pin_window(image: CapturedImage) -> Result<PinHandle> {
    spawn_pin_window_with_callbacks(image, PinCallbacks::default())
}

/// Spawn a floating Pin-on-Top window with right-click context menu callbacks (OCR/Translate/Save).
pub fn spawn_pin_window_with_callbacks(
    image: CapturedImage,
    callbacks: PinCallbacks,
) -> Result<PinHandle> {
    let x = image.origin_x;
    let y = image.origin_y;
    spawn_pin_window_at_with_callbacks(image, x, y, true, callbacks)
}

/// Spawn a floating Pin-on-Top window from whatever image is currently in the Windows clipboard (C3).
pub fn spawn_pin_from_clipboard(callbacks: PinCallbacks) -> Result<PinHandle> {
    let img = clipboard::read_clipboard_image_rgba()
        .context("剪贴板中没有可贴图的图片 (PNG / CF_DIB)")?;
    spawn_pin_window_at_with_callbacks(img, 120, 120, true, callbacks)
}

/// Spawn a floating Pin-on-Top window from a local PNG/JPG image file (C3).
pub fn spawn_pin_from_file(path: &Path, callbacks: PinCallbacks) -> Result<PinHandle> {
    let dyn_img = image::open(path)
        .with_context(|| format!("无法打开图片文件 {}", path.display()))?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let img = CapturedImage::new(w, h, 120, 120, rgba.into_raw())?;
    spawn_pin_window_at_with_callbacks(img, 120, 120, true, callbacks)
}

/// Spawn a floating Pin-on-Top window at explicit `(x, y)` coordinates and visibility.
pub fn spawn_pin_window_at(
    image: CapturedImage,
    x: i32,
    y: i32,
    initially_visible: bool,
) -> Result<PinHandle> {
    spawn_pin_window_at_with_callbacks(image, x, y, initially_visible, PinCallbacks::default())
}

pub fn spawn_pin_window_at_with_callbacks(
    image: CapturedImage,
    x: i32,
    y: i32,
    initially_visible: bool,
    callbacks: PinCallbacks,
) -> Result<PinHandle> {
    ensure_per_monitor_dpi_aware();
    let open = Arc::new(AtomicBool::new(false));
    let open_thread = Arc::clone(&open);
    let (tx, rx) = mpsc::sync_channel::<Result<isize>>(1);

    let join = std::thread::Builder::new()
        .name("dangbei-pin-window".to_string())
        .spawn(move || {
            let init_res = create_and_run_pin_loop(
                image,
                x,
                y,
                initially_visible,
                callbacks,
                open_thread,
                tx,
            );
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
    callbacks: PinCallbacks,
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
    let state = Box::new(PinWindowState::new(image, callbacks, Arc::clone(&open_flag)));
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

unsafe fn show_pin_context_menu(hwnd: HWND, state: &mut PinWindowState) {
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        return;
    };
    let opacity_sub = unsafe { CreatePopupMenu() }.ok();
    let ann_sub = unsafe { CreatePopupMenu() }.ok();

    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, CMD_COPY, w!("复制图片 (Ctrl+C)"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_SAVE, w!("另存为 PNG (Ctrl+S)"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_OCR, w!("OCR 识别文字"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_TRANSLATE, w!("截图翻译"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        if let Some(sub) = opacity_sub {
            let _ = AppendMenuW(sub, MF_STRING, CMD_OPACITY_100, w!("100% (键 0)"));
            let _ = AppendMenuW(sub, MF_STRING, CMD_OPACITY_80, w!("80% (键 8)"));
            let _ = AppendMenuW(sub, MF_STRING, CMD_OPACITY_60, w!("60% (键 6)"));
            let _ = AppendMenuW(sub, MF_STRING, CMD_OPACITY_40, w!("40% (键 4)"));
            let _ = AppendMenuW(sub, MF_STRING, CMD_OPACITY_20, w!("20% (键 2)"));
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("透明度 (1-0)"));
        }

        if let Some(sub) = ann_sub {
            let tog_flags = if state.annotate_mode {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            let _ = AppendMenuW(sub, tog_flags, CMD_ANN_TOGGLE, w!("开启/关闭原地标注 (A)"));
            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(sub, MF_STRING, CMD_ANN_ARROW, w!("箭头"));
            let _ = AppendMenuW(sub, MF_STRING, CMD_ANN_RECT, w!("矩形框"));
            let _ = AppendMenuW(sub, MF_STRING, CMD_ANN_MOSAIC, w!("马赛克"));
            let _ = AppendMenuW(sub, MF_STRING, CMD_ANN_BLUR, w!("高斯模糊"));
            let _ = AppendMenuW(sub, MF_STRING, CMD_ANN_UNDO, w!("撤销 (Ctrl+Z)"));
            let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w!("原地标注"));
        }

        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_CLOSE, w!("关闭贴图 (Esc)"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);

        match cmd.0 as usize {
            CMD_COPY => {
                let _ = clipboard::copy_image_rgba(&state.rendered_image);
            }
            CMD_SAVE => {
                state.trigger_save();
            }
            CMD_OCR => {
                if let Some(cb) = &state.callbacks.on_ocr {
                    cb(state.rendered_image.clone());
                }
            }
            CMD_TRANSLATE => {
                if let Some(cb) = &state.callbacks.on_translate {
                    cb(state.rendered_image.clone());
                }
            }
            CMD_OPACITY_100 => apply_opacity(hwnd, state, 255),
            CMD_OPACITY_80 => apply_opacity(hwnd, state, 204),
            CMD_OPACITY_60 => apply_opacity(hwnd, state, 153),
            CMD_OPACITY_40 => apply_opacity(hwnd, state, 102),
            CMD_OPACITY_20 => apply_opacity(hwnd, state, 51),
            CMD_ANN_TOGGLE => {
                state.annotate_mode = !state.annotate_mode;
                let _ = InvalidateRect(hwnd, None, false);
            }
            CMD_ANN_ARROW => {
                state.annotate_mode = true;
                state.annotate_tool = PinAnnotateTool::Arrow;
                let _ = InvalidateRect(hwnd, None, false);
            }
            CMD_ANN_RECT => {
                state.annotate_mode = true;
                state.annotate_tool = PinAnnotateTool::Rect;
                let _ = InvalidateRect(hwnd, None, false);
            }
            CMD_ANN_MOSAIC => {
                state.annotate_mode = true;
                state.annotate_tool = PinAnnotateTool::Mosaic;
                let _ = InvalidateRect(hwnd, None, false);
            }
            CMD_ANN_BLUR => {
                state.annotate_mode = true;
                state.annotate_tool = PinAnnotateTool::Blur;
                let _ = InvalidateRect(hwnd, None, false);
            }
            CMD_ANN_UNDO => {
                state.annotations.undo();
                state.rebuild_rendered();
                let _ = InvalidateRect(hwnd, None, false);
            }
            CMD_CLOSE => {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            _ => {}
        }
    }
}

unsafe fn apply_opacity(hwnd: HWND, state: &mut PinWindowState, alpha: u8) {
    state.opacity = alpha.clamp(26, 255);
    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), state.opacity, LWA_ALPHA);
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
                            biWidth: state.rendered_image.width as i32,
                            biHeight: -(state.rendered_image.height as i32),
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
                            state.rendered_image.width as i32,
                            state.rendered_image.height as i32,
                            Some(state.bgra.as_ptr().cast()),
                            &bmi,
                            DIB_RGB_COLORS,
                            windows::Win32::Graphics::Gdi::SRCCOPY,
                        );

                        // Accent frame (red when annotate mode is active, blue otherwise)
                        let border_col = if state.annotate_mode {
                            COLORREF(0x004444EF)
                        } else {
                            COLORREF(0x00FF901E)
                        };
                        let border_brush = CreateSolidBrush(border_col);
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
                if state.annotate_mode {
                    let cx = (lparam.0 & 0xFFFF) as i16 as i32;
                    let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let (ix, iy) = state.client_to_image(cx, cy);
                    state.annotating_drag = Some((ix, iy));
                    unsafe {
                        SetCapture(hwnd);
                        if let Ok(cur) = LoadCursorW(None, IDC_CROSS) {
                            SetCursor(cur);
                        }
                    }
                } else {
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
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(state) = unsafe { get_pin_state(hwnd) } {
                if let Some((sx, sy)) = state.annotating_drag {
                    let cx = (lparam.0 & 0xFFFF) as i16 as i32;
                    let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let (ix, iy) = state.client_to_image(cx, cy);
                    state.preview_ann = Some(state.build_pin_annotation(sx, sy, ix, iy));
                    state.rebuild_rendered();
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if state.dragging {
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
                                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE,
                            );
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some(state) = unsafe { get_pin_state(hwnd) } {
                if let Some((sx, sy)) = state.annotating_drag.take() {
                    let cx = (lparam.0 & 0xFFFF) as i16 as i32;
                    let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let (ix, iy) = state.client_to_image(cx, cy);
                    state.preview_ann = None;
                    if (ix - sx).abs() > 2 || (iy - sy).abs() > 2 {
                        let ann = state.build_pin_annotation(sx, sy, ix, iy);
                        state.annotations.push(ann);
                    }
                    state.rebuild_rendered();
                    unsafe {
                        let _ = ReleaseCapture();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if state.dragging {
                    state.dragging = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if let Some(state) = unsafe { get_pin_state(hwnd) } {
                unsafe {
                    show_pin_context_menu(hwnd, state);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            if let Some(state) = unsafe { get_pin_state(hwnd) }
                && !state.annotate_mode
            {
                unsafe {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            if let Some(state) = unsafe { get_pin_state(hwnd) } {
                let delta = ((wparam.0 >> 16) as u16) as i16;
                let steps = (delta as f32) / 120.0;
                let ctrl_down =
                    (unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0;

                if ctrl_down {
                    let next = (state.opacity as f32 + steps * 20.0)
                        .round()
                        .clamp(26.0, 255.0) as u8;
                    unsafe {
                        apply_opacity(hwnd, state, next);
                    }
                } else {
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
            let ctrl_down = (unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0;
            let shift_down = (unsafe { GetKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000) != 0;

            if vk == VK_ESCAPE.0 {
                unsafe {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                return LRESULT(0);
            }

            if let Some(state) = unsafe { get_pin_state(hwnd) } {
                // C2: Opacity 1..9 (10%..90%), 0 (100%)
                if !ctrl_down
                    && let Some(alpha) = opacity_for_digit_key(vk)
                {
                    unsafe {
                        apply_opacity(hwnd, state, alpha);
                    }
                    return LRESULT(0);
                }

                // C2: Arrow-key 1px (Shift=10px) nudging
                if let Some((dx, dy)) = nudge_delta_for_key(vk, shift_down) {
                    let mut wrc = RECT::default();
                    unsafe {
                        if GetWindowRect(hwnd, &mut wrc).is_ok() {
                            let _ = SetWindowPos(
                                hwnd,
                                None,
                                wrc.left + dx,
                                wrc.top + dy,
                                0,
                                0,
                                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE,
                            );
                        }
                    }
                    return LRESULT(0);
                }

                if ctrl_down && vk == b'C' as u16 {
                    let _ = clipboard::copy_image_rgba(&state.rendered_image);
                    return LRESULT(0);
                }
                if ctrl_down && vk == b'S' as u16 {
                    state.trigger_save();
                    return LRESULT(0);
                }
                if ctrl_down && vk == b'Z' as u16 {
                    state.annotations.undo();
                    state.rebuild_rendered();
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }
                if !ctrl_down && vk == b'A' as u16 {
                    state.annotate_mode = !state.annotate_mode;
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }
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
    fn test_pin_opacity_and_nudge_hotkeys() {
        assert_eq!(opacity_for_digit_key(b'0' as u16), Some(255));
        assert_eq!(opacity_for_digit_key(b'5' as u16), Some(127));
        assert_eq!(opacity_for_digit_key(b'1' as u16), Some(26));
        assert_eq!(opacity_for_digit_key(0x60), Some(255)); // VK_NUMPAD0
        assert_eq!(opacity_for_digit_key(0x65), Some(127)); // VK_NUMPAD5
        assert_eq!(opacity_for_digit_key(b'A' as u16), None);

        assert_eq!(nudge_delta_for_key(VK_LEFT.0, false), Some((-1, 0)));
        assert_eq!(nudge_delta_for_key(VK_RIGHT.0, true), Some((10, 0)));
        assert_eq!(nudge_delta_for_key(VK_UP.0, false), Some((0, -1)));
        assert_eq!(nudge_delta_for_key(VK_DOWN.0, true), Some((0, 10)));
    }

    #[test]
    fn test_pin_window_in_place_annotation_and_file_loading() {
        let img = CapturedImage::from_solid(64, 48, 0, 0, [240, 240, 240, 255]).unwrap();
        let mut st = PinWindowState::new(img, PinCallbacks::default(), Arc::new(AtomicBool::new(true)));
        st.annotate_mode = true;
        st.annotate_tool = PinAnnotateTool::Rect;
        let ann = st.build_pin_annotation(4, 4, 30, 20);
        st.annotations.push(ann);
        st.rebuild_rendered();
        assert_eq!(st.rendered_image.pixel_rgba(4, 4), Some([239, 68, 68, 255]));
        st.annotations.undo();
        st.rebuild_rendered();
        assert_eq!(st.rendered_image.pixel_rgba(4, 4), Some([240, 240, 240, 255]));
    }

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
