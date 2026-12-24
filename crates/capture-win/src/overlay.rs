use std::sync::{Arc, Mutex, Once};

use anyhow::{Context, Result};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, COLORONCOLOR,
    CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen,
    CreateSolidBrush, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC,
    DeleteObject, DrawTextW, Ellipse, EndPaint, FillRect, GdiFlush, GetDC, HBITMAP, HDC,
    HFONT, HGDIOBJ, HPEN, InvalidateRect, LineTo, MoveToEx, PAINTSTRUCT, PS_SOLID, ReleaseDC,
    SRCCOPY, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor, StretchBlt, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_ESCAPE, VK_F3, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW, IDC_CROSS, LoadCursorW, MSG,
    PostMessageW, PostQuitMessage, RegisterClassW, SW_SHOW, SetForegroundWindow, SetWindowLongPtrW,
    ShowWindow, TranslateMessage, WM_CLOSE, WM_CREATE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN,
    WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::annotate::{Annotation, AnnotationStack, rasterize_annotation};
use crate::window_snap::{WindowRect, enumerate_snap_windows, find_window_at_in};
use crate::{CapturedImage, ScreenRect, capture_virtual_screen, clipboard, ensure_per_monitor_dpi_aware};

static REGISTER_OVERLAY_CLASS: Once = Once::new();
const OVERLAY_CLASS_NAME: PCWSTR = w!("DangbeiCaptureOverlayWindow");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayAction {
    Copy,
    Pin,
    Ocr,
    Translate,
    SavePng,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct OverlayResult {
    pub action: OverlayAction,
    pub region: ScreenRect,
    pub image: CapturedImage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolMode {
    Select,
    Rect,
    Ellipse,
    Arrow,
    Freehand,
    Highlight,
    Mosaic,
    StepBadge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResizeHandle {
    Nw,
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragState {
    None,
    Selecting { start_x: i32, start_y: i32 },
    Moving {
        offset_x: i32,
        offset_y: i32,
        width: i32,
        height: i32,
    },
    Resizing {
        handle: ResizeHandle,
        orig: ScreenRect,
    },
    Annotating {
        tool: ToolMode,
        start_x: i32,
        start_y: i32,
    },
}

struct ToolbarButton {
    id: ToolbarBtnId,
    label: &'static str,
    rect: RECT,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarBtnId {
    Tool(ToolMode),
    Undo,
    Pin,
    Ocr,
    Translate,
    Save,
    Copy,
    Cancel,
}

struct GdiCache {
    bright_dc: HDC,
    bright_bmp: HBITMAP,
    bright_prev: HGDIOBJ,
    bright_bits: *mut u8,
    bright_len: usize,
    dim_dc: HDC,
    dim_bmp: HBITMAP,
    dim_prev: HGDIOBJ,
    back_dc: HDC,
    back_bmp: HBITMAP,
    back_prev: HGDIOBJ,
    font: HFONT,
}

impl GdiCache {
    fn new(screen_dc: HDC, captured: &CapturedImage) -> Result<Self> {
        let w = captured.width as i32;
        let h = captured.height as i32;

        let (bright_dc, bright_bmp, bright_prev, bright_bits, bright_len) =
            create_dib_from_rgba(screen_dc, captured, 1.0)?;
        let (dim_dc, dim_bmp, dim_prev, _, _) =
            match create_dib_from_rgba(screen_dc, captured, 0.45) {
                Ok(v) => v,
                Err(e) => {
                    unsafe {
                        cleanup_dc_bmp(bright_dc, bright_bmp, bright_prev);
                    }
                    return Err(e);
                }
            };

        let back_dc = unsafe { CreateCompatibleDC(screen_dc) };
        if back_dc.is_invalid() {
            unsafe {
                cleanup_dc_bmp(bright_dc, bright_bmp, bright_prev);
                cleanup_dc_bmp(dim_dc, dim_bmp, dim_prev);
            }
            anyhow::bail!("CreateCompatibleDC(back) failed");
        }
        let back_bmp = unsafe { CreateCompatibleBitmap(screen_dc, w, h) };
        if back_bmp.is_invalid() {
            unsafe {
                let _ = DeleteDC(back_dc);
                cleanup_dc_bmp(bright_dc, bright_bmp, bright_prev);
                cleanup_dc_bmp(dim_dc, dim_bmp, dim_prev);
            }
            anyhow::bail!("CreateCompatibleBitmap(back) failed");
        }
        let back_prev = unsafe { SelectObject(back_dc, HGDIOBJ(back_bmp.0)) };

        let font = unsafe {
            CreateFontW(
                14,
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
                w!("Segoe UI"),
            )
        };

        Ok(Self {
            bright_dc,
            bright_bmp,
            bright_prev,
            bright_bits,
            bright_len,
            dim_dc,
            dim_bmp,
            dim_prev,
            back_dc,
            back_bmp,
            back_prev,
            font,
        })
    }
}

impl Drop for GdiCache {
    fn drop(&mut self) {
        unsafe {
            if !self.font.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.font.0));
            }
            cleanup_dc_bmp(self.back_dc, self.back_bmp, self.back_prev);
            cleanup_dc_bmp(self.dim_dc, self.dim_bmp, self.dim_prev);
            cleanup_dc_bmp(self.bright_dc, self.bright_bmp, self.bright_prev);
        }
    }
}

unsafe fn cleanup_dc_bmp(dc: HDC, bmp: HBITMAP, prev: HGDIOBJ) {
    if !dc.is_invalid() {
        if !prev.is_invalid() {
            unsafe {
                SelectObject(dc, prev);
            }
        }
        unsafe {
            let _ = DeleteDC(dc);
        }
    }
    if !bmp.is_invalid() {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(bmp.0));
        }
    }
}

fn create_dib_from_rgba(
    ref_dc: HDC,
    img: &CapturedImage,
    brightness: f32,
) -> Result<(HDC, HBITMAP, HGDIOBJ, *mut u8, usize)> {
    let mem_dc = unsafe { CreateCompatibleDC(ref_dc) };
    if mem_dc.is_invalid() {
        anyhow::bail!("CreateCompatibleDC failed");
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: img.width as i32,
            biHeight: -(img.height as i32), // top-down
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

    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let hbm = unsafe { CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
        .context("CreateDIBSection failed")?;
    if hbm.is_invalid() || bits.is_null() {
        unsafe {
            let _ = DeleteDC(mem_dc);
        }
        anyhow::bail!("CreateDIBSection returned null");
    }

    let byte_len = (img.width as usize) * (img.height as usize) * 4;
    let dst = unsafe { std::slice::from_raw_parts_mut(bits as *mut u8, byte_len) };
    let scale = (brightness * 256.0).round() as u32;
    for (src_px, dst_px) in img.rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        dst_px[0] = ((src_px[2] as u32 * scale) >> 8) as u8; // B
        dst_px[1] = ((src_px[1] as u32 * scale) >> 8) as u8; // G
        dst_px[2] = ((src_px[0] as u32 * scale) >> 8) as u8; // R
        dst_px[3] = 255;
    }

    let prev = unsafe { SelectObject(mem_dc, HGDIOBJ(hbm.0)) };
    Ok((mem_dc, hbm, prev, bits as *mut u8, byte_len))
}

struct OverlayState {
    captured: CapturedImage,
    annotated_cache: Option<CapturedImage>,
    snap_windows: Vec<WindowRect>,
    hovered_window: Option<ScreenRect>,
    selection: Option<ScreenRect>,
    drag: DragState,
    tool: ToolMode,
    annotations: AnnotationStack,
    freehand_pts: Vec<(i32, i32)>,
    preview_ann: Option<Annotation>,
    next_step_badge: u32,
    cursor_local: POINT,
    gdi: Option<GdiCache>,
    result_slot: Arc<Mutex<Option<OverlayResult>>>,
}

impl OverlayState {
    fn new(
        captured: CapturedImage,
        snap_windows: Vec<WindowRect>,
        result_slot: Arc<Mutex<Option<OverlayResult>>>,
    ) -> Self {
        Self {
            captured,
            annotated_cache: None,
            snap_windows,
            hovered_window: None,
            selection: None,
            drag: DragState::None,
            tool: ToolMode::Select,
            annotations: AnnotationStack::new(),
            freehand_pts: Vec::new(),
            preview_ann: None,
            next_step_badge: 1,
            cursor_local: POINT { x: 0, y: 0 },
            gdi: None,
            result_slot,
        }
    }

    fn local_to_screen_rect(&self, local: ScreenRect) -> ScreenRect {
        ScreenRect {
            left: local.left + self.captured.origin_x,
            top: local.top + self.captured.origin_y,
            right: local.right + self.captured.origin_x,
            bottom: local.bottom + self.captured.origin_y,
        }
    }

    fn screen_to_local_rect(&self, scr: ScreenRect) -> ScreenRect {
        let w = self.captured.width as i32;
        let h = self.captured.height as i32;
        ScreenRect {
            left: (scr.left - self.captured.origin_x).clamp(0, w),
            top: (scr.top - self.captured.origin_y).clamp(0, h),
            right: (scr.right - self.captured.origin_x).clamp(0, w),
            bottom: (scr.bottom - self.captured.origin_y).clamp(0, h),
        }
    }

    fn active_local_rect(&self) -> Option<ScreenRect> {
        self.selection.or(self.hovered_window)
    }

    fn rebuild_annotated_surface(&mut self) {
        if self.annotations.is_empty() && self.preview_ann.is_none() {
            self.annotated_cache = None;
        } else {
            let mut img = self.annotations.render_onto(&self.captured);
            if let Some(prev) = &self.preview_ann {
                rasterize_annotation(&mut img, prev);
            }
            self.annotated_cache = Some(img);
        }

        // Update bright_dc CreateDIBSection backing buffer directly (no SetDIBits while selected).
        if let Some(gdi) = &self.gdi
            && !gdi.bright_bits.is_null()
        {
            let src = self.annotated_cache.as_ref().unwrap_or(&self.captured);
            if src.rgba.len() == gdi.bright_len {
                unsafe {
                    let _ = GdiFlush();
                    let dst = std::slice::from_raw_parts_mut(gdi.bright_bits, gdi.bright_len);
                    for (src_px, dst_px) in src.rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                        dst_px[0] = src_px[2]; // B
                        dst_px[1] = src_px[1]; // G
                        dst_px[2] = src_px[0]; // R
                        dst_px[3] = 255;
                    }
                }
            }
        }
    }

    fn finalize_action(&mut self, action: OverlayAction) -> bool {
        if action == OverlayAction::Cancel {
            if let Ok(mut slot) = self.result_slot.lock() {
                *slot = None;
            }
            return true;
        }
        let Some(local_sel) = self.active_local_rect() else {
            return false;
        };
        let norm = local_sel.normalized();
        if norm.width() < 2 || norm.height() < 2 {
            return false;
        }
        let screen_sel = self.local_to_screen_rect(norm);
        let base = if self.annotations.is_empty() {
            self.captured.clone()
        } else {
            self.annotations.render_onto(&self.captured)
        };
        if let Ok(cropped) = base.crop(screen_sel) {
            if let Ok(mut slot) = self.result_slot.lock() {
                *slot = Some(OverlayResult {
                    action,
                    region: screen_sel,
                    image: cropped,
                });
            }
            return true;
        }
        false
    }

    fn toolbar_buttons(&self, sel: ScreenRect) -> Vec<ToolbarButton> {
        let specs: &[(ToolbarBtnId, &str, i32)] = &[
            (ToolbarBtnId::Tool(ToolMode::Rect), "1:Rect", 46),
            (ToolbarBtnId::Tool(ToolMode::Ellipse), "2:Oval", 46),
            (ToolbarBtnId::Tool(ToolMode::Arrow), "3:Arr", 44),
            (ToolbarBtnId::Tool(ToolMode::Freehand), "4:Pen", 44),
            (ToolbarBtnId::Tool(ToolMode::Highlight), "5:Hi", 38),
            (ToolbarBtnId::Tool(ToolMode::Mosaic), "6:Mos", 44),
            (ToolbarBtnId::Undo, "Undo", 42),
            (ToolbarBtnId::Pin, "Pin", 36),
            (ToolbarBtnId::Ocr, "OCR", 38),
            (ToolbarBtnId::Translate, "Trans", 44),
            (ToolbarBtnId::Save, "Save", 40),
            (ToolbarBtnId::Copy, "Copy", 42),
            (ToolbarBtnId::Cancel, "X", 26),
        ];

        let bar_h = 28;
        let max_w = self.captured.width as i32;
        let max_h = self.captured.height as i32;
        let total_w: i32 = specs.iter().map(|s| s.2 + 4).sum::<i32>() + 4;
        let eff_w = total_w.min((max_w - 8).max(80));

        let mut x0 = (sel.right - eff_w).max(8);
        if x0 + eff_w > max_w - 4 {
            x0 = (max_w - eff_w - 4).max(4);
        }
        let row_count = if total_w <= eff_w { 1 } else { 2 };
        let total_bar_h = bar_h * row_count;
        let mut y0 = sel.bottom + 8;
        if y0 + total_bar_h > max_h - 4 {
            y0 = (sel.top - total_bar_h - 8).max(4);
        }

        let mut btns = Vec::with_capacity(specs.len());
        let mut cx = x0 + 4;
        let mut cy = y0;
        for &(id, label, w) in specs {
            if cx + w + 4 > x0 + eff_w && cx > x0 + 4 {
                cx = x0 + 4;
                cy += bar_h;
            }
            btns.push(ToolbarButton {
                id,
                label,
                rect: RECT {
                    left: cx,
                    top: cy + 3,
                    right: (cx + w).min(max_w - 4),
                    bottom: cy + bar_h - 3,
                },
            });
            cx += w + 4;
        }
        btns
    }
}

/// Capture the virtual screen and open the interactive native selection overlay.
/// Returns `Ok(None)` if cancelled (`Esc` / RightClick), or `Ok(Some(OverlayResult))`.
pub fn run_selection_overlay(auto_snap_windows: bool) -> Result<Option<OverlayResult>> {
    ensure_per_monitor_dpi_aware();
    let captured = capture_virtual_screen()?;
    run_selection_overlay_with_capture(captured, auto_snap_windows)
}

/// Open the interactive native selection overlay over a pre-captured `CapturedImage`.
pub fn run_selection_overlay_with_capture(
    captured: CapturedImage,
    auto_snap_windows: bool,
) -> Result<Option<OverlayResult>> {
    ensure_per_monitor_dpi_aware();
    let snap_windows = if auto_snap_windows {
        enumerate_snap_windows()
    } else {
        Vec::new()
    };

    let hinst = ensure_overlay_class_registered()?;
    let ox = captured.origin_x;
    let oy = captured.origin_y;
    let ow = captured.width as i32;
    let oh = captured.height as i32;

    let result_slot = Arc::new(Mutex::new(None));
    let state = Box::new(OverlayState::new(
        captured,
        snap_windows,
        Arc::clone(&result_slot),
    ));
    let state_ptr = Box::into_raw(state);

    let hwnd_res = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            OVERLAY_CLASS_NAME,
            w!("Dangbei Capture Overlay"),
            WS_POPUP,
            ox,
            oy,
            ow,
            oh,
            None,
            None,
            hinst,
            Some(state_ptr.cast()),
        )
    };

    let hwnd = match hwnd_res {
        Ok(h) if !h.is_invalid() => h,
        Ok(_) | Err(_) => {
            unsafe {
                drop(Box::from_raw(state_ptr));
            }
            let err = windows::core::Error::from_win32();
            return Err(err).context("CreateWindowExW(Overlay) failed");
        }
    };

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    let res = result_slot.lock().ok().and_then(|mut g| g.take());
    Ok(res)
}

fn ensure_overlay_class_registered() -> Result<HINSTANCE> {
    let hmod = unsafe { GetModuleHandleW(None) }.context("GetModuleHandleW failed")?;
    let hinst = HINSTANCE(hmod.0);
    let mut reg_err: Option<windows::core::Error> = None;

    REGISTER_OVERLAY_CLASS.call_once(|| {
        let cursor = unsafe { LoadCursorW(None, IDC_CROSS) }.unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(overlay_wnd_proc),
            hInstance: hinst,
            hCursor: cursor,
            lpszClassName: OVERLAY_CLASS_NAME,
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
        return Err(e).context("RegisterClassW(DangbeiCaptureOverlayWindow) failed");
    }
    Ok(hinst)
}

unsafe fn get_overlay_state<'a>(hwnd: HWND) -> Option<&'a mut OverlayState> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayState;
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { &mut *ptr })
    }
}

fn lparam_point(lparam: LPARAM) -> POINT {
    POINT {
        x: (lparam.0 & 0xFFFF) as i16 as i32,
        y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
    }
}

fn hit_test_handles(sel: ScreenRect, x: i32, y: i32) -> Option<ResizeHandle> {
    let mx = (sel.left + sel.right) / 2;
    let my = (sel.top + sel.bottom) / 2;
    let handles = [
        (ResizeHandle::Nw, sel.left, sel.top),
        (ResizeHandle::N, mx, sel.top),
        (ResizeHandle::Ne, sel.right, sel.top),
        (ResizeHandle::E, sel.right, my),
        (ResizeHandle::Se, sel.right, sel.bottom),
        (ResizeHandle::S, mx, sel.bottom),
        (ResizeHandle::Sw, sel.left, sel.bottom),
        (ResizeHandle::W, sel.left, my),
    ];
    for (h, hx, hy) in handles {
        if (x - hx).abs() <= 6 && (y - hy).abs() <= 6 {
            return Some(h);
        }
    }
    None
}

fn apply_resize(
    orig: ScreenRect,
    handle: ResizeHandle,
    x: i32,
    y: i32,
    max_w: i32,
    max_h: i32,
) -> ScreenRect {
    let mut r = orig;
    let cx = x.clamp(0, max_w);
    let cy = y.clamp(0, max_h);
    match handle {
        ResizeHandle::Nw => {
            r.left = cx;
            r.top = cy;
        }
        ResizeHandle::N => r.top = cy,
        ResizeHandle::Ne => {
            r.right = cx;
            r.top = cy;
        }
        ResizeHandle::E => r.right = cx,
        ResizeHandle::Se => {
            r.right = cx;
            r.bottom = cy;
        }
        ResizeHandle::S => r.bottom = cy,
        ResizeHandle::Sw => {
            r.left = cx;
            r.bottom = cy;
        }
        ResizeHandle::W => r.left = cx,
    }
    r.normalized()
}

fn build_drag_annotation(
    tool: ToolMode,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    freehand_pts: &[(i32, i32)],
    step_num: u32,
) -> Option<Annotation> {
    let min_x = x1.min(x2);
    let min_y = y1.min(y2);
    let w = (x2 - x1).abs();
    let h = (y2 - y1).abs();
    match tool {
        ToolMode::Select => None,
        ToolMode::Rect => Some(Annotation::Rect {
            x: min_x,
            y: min_y,
            w,
            h,
            stroke_width: 3,
            color: [239, 68, 68, 255],
        }),
        ToolMode::Ellipse => Some(Annotation::Ellipse {
            cx: (x1 + x2) / 2,
            cy: (y1 + y2) / 2,
            rx: (w / 2).max(1),
            ry: (h / 2).max(1),
            stroke_width: 3,
            color: [239, 68, 68, 255],
        }),
        ToolMode::Arrow => Some(Annotation::Arrow {
            x1,
            y1,
            x2,
            y2,
            stroke_width: 3,
            color: [239, 68, 68, 255],
        }),
        ToolMode::Freehand => Some(Annotation::Freehand {
            points: freehand_pts.to_vec(),
            stroke_width: 3,
            color: [239, 68, 68, 255],
        }),
        ToolMode::Highlight => Some(Annotation::Highlight {
            x: min_x,
            y: min_y,
            w,
            h,
            color: [250, 204, 21, 110],
        }),
        ToolMode::Mosaic => Some(Annotation::Mosaic {
            x: min_x,
            y: min_y,
            w,
            h,
            block_size: 10,
        }),
        ToolMode::StepBadge => Some(Annotation::StepBadge {
            cx: x2,
            cy: y2,
            radius: 13,
            number: step_num,
            color: [239, 68, 68, 255],
        }),
    }
}

pub fn format_pixel_hex(rgba: [u8; 4]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgba[0], rgba[1], rgba[2])
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
            let ptr = cs.lpCreateParams as *mut OverlayState;
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            }
            if !ptr.is_null() {
                let state = unsafe { &mut *ptr };
                let screen_dc = unsafe { GetDC(hwnd) };
                if !screen_dc.is_invalid() {
                    if let Ok(cache) = GdiCache::new(screen_dc, &state.captured) {
                        state.gdi = Some(cache);
                    }
                    unsafe {
                        ReleaseDC(hwnd, screen_dc);
                    }
                }
                let mut cur = POINT::default();
                if unsafe { GetCursorPos(&mut cur) }.is_ok() {
                    state.cursor_local = POINT {
                        x: cur.x - state.captured.origin_x,
                        y: cur.y - state.captured.origin_y,
                    };
                    if let Some(win) = find_window_at_in(&state.snap_windows, cur.x, cur.y) {
                        state.hovered_window = Some(state.screen_to_local_rect(win.to_screen_rect()));
                    }
                }
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            if !hdc.is_invalid() {
                if let Some(state) = unsafe { get_overlay_state(hwnd) } {
                    paint_overlay(hdc, state);
                }
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(state) = unsafe { get_overlay_state(hwnd) } {
                let pt = lparam_point(lparam);
                state.cursor_local = pt;

                // Check toolbar button click first if a selection exists.
                if let Some(sel) = state.selection {
                    for btn in state.toolbar_buttons(sel) {
                        if pt.x >= btn.rect.left
                            && pt.x < btn.rect.right
                            && pt.y >= btn.rect.top
                            && pt.y < btn.rect.bottom
                        {
                            match btn.id {
                                ToolbarBtnId::Tool(t) => {
                                    state.tool = if state.tool == t { ToolMode::Select } else { t };
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Undo => {
                                    state.annotations.undo();
                                    state.rebuild_annotated_surface();
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Pin => {
                                    if state.finalize_action(OverlayAction::Pin) {
                                        unsafe {
                                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                                        }
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Ocr => {
                                    if state.finalize_action(OverlayAction::Ocr) {
                                        unsafe {
                                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                                        }
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Translate => {
                                    if state.finalize_action(OverlayAction::Translate) {
                                        unsafe {
                                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                                        }
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Save => {
                                    if state.finalize_action(OverlayAction::SavePng) {
                                        unsafe {
                                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                                        }
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Copy => {
                                    if state.finalize_action(OverlayAction::Copy) {
                                        unsafe {
                                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                                        }
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Cancel => {
                                    let _ = state.finalize_action(OverlayAction::Cancel);
                                    unsafe {
                                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                                    }
                                    return LRESULT(0);
                                }
                            }
                        }
                    }
                }

                unsafe {
                    SetCapture(hwnd);
                }

                if let Some(sel) = state.selection {
                    if state.tool != ToolMode::Select && sel.contains(pt.x, pt.y) {
                        if state.tool == ToolMode::StepBadge {
                            if let Some(ann) = build_drag_annotation(
                                ToolMode::StepBadge,
                                pt.x,
                                pt.y,
                                pt.x,
                                pt.y,
                                &[],
                                state.next_step_badge,
                            ) {
                                state.next_step_badge += 1;
                                state.annotations.push(ann);
                                state.rebuild_annotated_surface();
                            }
                            state.drag = DragState::None;
                        } else {
                            state.freehand_pts.clear();
                            if state.tool == ToolMode::Freehand {
                                state.freehand_pts.push((pt.x, pt.y));
                            }
                            state.drag = DragState::Annotating {
                                tool: state.tool,
                                start_x: pt.x,
                                start_y: pt.y,
                            };
                        }
                    } else if let Some(handle) = hit_test_handles(sel, pt.x, pt.y) {
                        state.drag = DragState::Resizing { handle, orig: sel };
                    } else if sel.contains(pt.x, pt.y) {
                        state.drag = DragState::Moving {
                            offset_x: pt.x - sel.left,
                            offset_y: pt.y - sel.top,
                            width: sel.width(),
                            height: sel.height(),
                        };
                    } else {
                        state.selection = Some(ScreenRect::new(pt.x, pt.y, pt.x, pt.y));
                        state.drag = DragState::Selecting {
                            start_x: pt.x,
                            start_y: pt.y,
                        };
                    }
                } else {
                    state.drag = DragState::Selecting {
                        start_x: pt.x,
                        start_y: pt.y,
                    };
                    state.selection = Some(ScreenRect::new(pt.x, pt.y, pt.x, pt.y));
                }
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(state) = unsafe { get_overlay_state(hwnd) } {
                let pt = lparam_point(lparam);
                state.cursor_local = pt;
                let max_w = state.captured.width as i32;
                let max_h = state.captured.height as i32;

                match state.drag {
                    DragState::None => {
                        if state.selection.is_none() {
                            let sx = pt.x + state.captured.origin_x;
                            let sy = pt.y + state.captured.origin_y;
                            state.hovered_window = find_window_at_in(&state.snap_windows, sx, sy)
                                .map(|w| state.screen_to_local_rect(w.to_screen_rect()));
                        }
                    }
                    DragState::Selecting { start_x, start_y } => {
                        state.selection = Some(
                            ScreenRect::new(start_x, start_y, pt.x.clamp(0, max_w), pt.y.clamp(0, max_h))
                                .normalized(),
                        );
                    }
                    DragState::Moving {
                        offset_x,
                        offset_y,
                        width,
                        height,
                    } => {
                        let nx = (pt.x - offset_x).clamp(0, (max_w - width).max(0));
                        let ny = (pt.y - offset_y).clamp(0, (max_h - height).max(0));
                        state.selection = Some(ScreenRect::from_xywh(nx, ny, width, height));
                    }
                    DragState::Resizing { handle, orig } => {
                        state.selection = Some(apply_resize(orig, handle, pt.x, pt.y, max_w, max_h));
                    }
                    DragState::Annotating {
                        tool,
                        start_x,
                        start_y,
                    } => {
                        if tool == ToolMode::Freehand {
                            state.freehand_pts.push((pt.x, pt.y));
                        }
                        state.preview_ann = build_drag_annotation(
                            tool,
                            start_x,
                            start_y,
                            pt.x,
                            pt.y,
                            &state.freehand_pts,
                            state.next_step_badge,
                        );
                        state.rebuild_annotated_surface();
                    }
                }
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some(state) = unsafe { get_overlay_state(hwnd) } {
                let pt = lparam_point(lparam);
                state.cursor_local = pt;
                if state.drag != DragState::None {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                match state.drag {
                    DragState::Selecting { start_x, start_y } => {
                        let dx = (pt.x - start_x).abs();
                        let dy = (pt.y - start_y).abs();
                        if dx < 4 && dy < 4 {
                            // Single click without drag snaps to hovered window if available.
                            state.selection = state.hovered_window;
                        } else {
                            state.selection = Some(ScreenRect::new(start_x, start_y, pt.x, pt.y).normalized());
                        }
                    }
                    DragState::Annotating {
                        tool,
                        start_x,
                        start_y,
                    } => {
                        state.preview_ann = None;
                        if let Some(ann) = build_drag_annotation(
                            tool,
                            start_x,
                            start_y,
                            pt.x,
                            pt.y,
                            &state.freehand_pts,
                            state.next_step_badge,
                        ) {
                            state.annotations.push(ann);
                        }
                        state.freehand_pts.clear();
                        state.rebuild_annotated_surface();
                    }
                    _ => {}
                }
                state.drag = DragState::None;
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            if let Some(state) = unsafe { get_overlay_state(hwnd) }
                && state.finalize_action(OverlayAction::Copy)
            {
                unsafe {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            if let Some(state) = unsafe { get_overlay_state(hwnd) } {
                let _ = state.finalize_action(OverlayAction::Cancel);
                unsafe {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if let Some(state) = unsafe { get_overlay_state(hwnd) } {
                let vk = wparam.0 as u16;
                let ctrl = (unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0;

                if vk == VK_ESCAPE.0 {
                    let _ = state.finalize_action(OverlayAction::Cancel);
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    return LRESULT(0);
                }
                if vk == VK_RETURN.0 {
                    if state.finalize_action(OverlayAction::Copy) {
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                    return LRESULT(0);
                }
                if vk == VK_F3.0 || vk == b'P' as u16 {
                    if state.finalize_action(OverlayAction::Pin) {
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                    return LRESULT(0);
                }
                if vk == b'O' as u16 {
                    if state.finalize_action(OverlayAction::Ocr) {
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                    return LRESULT(0);
                }
                if vk == b'T' as u16 {
                    if state.finalize_action(OverlayAction::Translate) {
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                    return LRESULT(0);
                }
                if vk == b'S' as u16 {
                    if state.finalize_action(OverlayAction::SavePng) {
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                    return LRESULT(0);
                }
                if vk == b'C' as u16 && !ctrl {
                    if let Some(px) = state.captured.pixel_rgba(
                        state.cursor_local.x.max(0) as u32,
                        state.cursor_local.y.max(0) as u32,
                    ) {
                        let _ = clipboard::copy_text(&format_pixel_hex(px));
                    }
                    return LRESULT(0);
                }
                if ctrl && vk == b'Z' as u16 {
                    state.annotations.undo();
                    state.rebuild_annotated_surface();
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }
                if ctrl && vk == b'Y' as u16 {
                    state.annotations.redo();
                    state.rebuild_annotated_surface();
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }

                // 1..6 (plus 0 = Select, 7 = StepBadge)
                let next_tool = match vk {
                    x if x == b'0' as u16 => Some(ToolMode::Select),
                    x if x == b'1' as u16 => Some(ToolMode::Rect),
                    x if x == b'2' as u16 => Some(ToolMode::Ellipse),
                    x if x == b'3' as u16 => Some(ToolMode::Arrow),
                    x if x == b'4' as u16 => Some(ToolMode::Freehand),
                    x if x == b'5' as u16 => Some(ToolMode::Highlight),
                    x if x == b'6' as u16 => Some(ToolMode::Mosaic),
                    x if x == b'7' as u16 => Some(ToolMode::StepBadge),
                    _ => None,
                };
                if let Some(t) = next_tool {
                    state.tool = t;
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut OverlayState;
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

fn paint_overlay(hdc: HDC, state: &OverlayState) {
    let Some(gdi) = &state.gdi else {
        return;
    };
    let w = state.captured.width as i32;
    let h = state.captured.height as i32;
    let back = gdi.back_dc;

    unsafe {
        // 1. Dimmed background
        let _ = BitBlt(back, 0, 0, w, h, gdi.dim_dc, 0, 0, SRCCOPY);

        // 2. Crisp selected or hovered window region
        if let Some(sel) = state.active_local_rect() {
            let norm = sel.normalized();
            if norm.width() > 0 && norm.height() > 0 {
                let _ = BitBlt(
                    back,
                    norm.left,
                    norm.top,
                    norm.width(),
                    norm.height(),
                    gdi.bright_dc,
                    norm.left,
                    norm.top,
                    SRCCOPY,
                );

                // Selection border
                let pen: HPEN = CreatePen(PS_SOLID, 2, COLORREF(0x00FF901E));
                let prev_pen = SelectObject(back, HGDIOBJ(pen.0));
                let null_brush = windows::Win32::Graphics::Gdi::GetStockObject(
                    windows::Win32::Graphics::Gdi::NULL_BRUSH,
                );
                let prev_brush = SelectObject(back, null_brush);
                let _ = windows::Win32::Graphics::Gdi::Rectangle(
                    back,
                    norm.left,
                    norm.top,
                    norm.right,
                    norm.bottom,
                );
                SelectObject(back, prev_brush);
                SelectObject(back, prev_pen);
                let _ = DeleteObject(HGDIOBJ(pen.0));

                // 8 resize handles if explicit selection exists
                if state.selection.is_some() {
                    let hbrush = CreateSolidBrush(COLORREF(0x00FF901E));
                    let mx = (norm.left + norm.right) / 2;
                    let my = (norm.top + norm.bottom) / 2;
                    for (hx, hy) in [
                        (norm.left, norm.top),
                        (mx, norm.top),
                        (norm.right, norm.top),
                        (norm.right, my),
                        (norm.right, norm.bottom),
                        (mx, norm.bottom),
                        (norm.left, norm.bottom),
                        (norm.left, my),
                    ] {
                        let hr = RECT {
                            left: hx - 4,
                            top: hy - 4,
                            right: hx + 4,
                            bottom: hy + 4,
                        };
                        FillRect(back, &hr, hbrush);
                    }
                    let _ = DeleteObject(HGDIOBJ(hbrush.0));

                    // Dimension badge above top-left
                    let dim_text = format!("{} x {}", norm.width(), norm.height());
                    let badge_y = (norm.top - 24).max(4);
                    let badge_rc = RECT {
                        left: norm.left,
                        top: badge_y,
                        right: (norm.left + 96).min(w),
                        bottom: badge_y + 20,
                    };
                    let bg = CreateSolidBrush(COLORREF(0x0024201E));
                    FillRect(back, &badge_rc, bg);
                    let _ = DeleteObject(HGDIOBJ(bg.0));
                    draw_label(back, gdi.font, &badge_rc, &dim_text, COLORREF(0x00FFFFFF));

                    // Floating toolbar
                    let btns = state.toolbar_buttons(norm);
                    if !btns.is_empty() {
                        let min_l = btns.iter().map(|b| b.rect.left).min().unwrap();
                        let min_t = btns.iter().map(|b| b.rect.top).min().unwrap();
                        let max_r = btns.iter().map(|b| b.rect.right).max().unwrap();
                        let max_b = btns.iter().map(|b| b.rect.bottom).max().unwrap();
                        let bar_rc = RECT {
                            left: min_l - 4,
                            top: min_t - 3,
                            right: max_r + 4,
                            bottom: max_b + 3,
                        };
                        let bar_bg = CreateSolidBrush(COLORREF(0x002B2624));
                        FillRect(back, &bar_rc, bar_bg);
                        let _ = DeleteObject(HGDIOBJ(bar_bg.0));
                    }
                    for btn in &btns {
                        let active = matches!(btn.id, ToolbarBtnId::Tool(t) if t == state.tool);
                        let btn_col = if active {
                            COLORREF(0x00FF901E)
                        } else if matches!(btn.id, ToolbarBtnId::Copy) {
                            COLORREF(0x005E9C3C)
                        } else {
                            COLORREF(0x00403A36)
                        };
                        let b_brush = CreateSolidBrush(btn_col);
                        let mut brc = btn.rect;
                        FillRect(back, &brc, b_brush);
                        let _ = DeleteObject(HGDIOBJ(b_brush.0));
                        draw_label(back, gdi.font, &mut brc, btn.label, COLORREF(0x00FFFFFF));
                    }
                }
            }
        }

        // 3. 4x pixel magnifier near cursor when hovering or selecting/resizing
        if matches!(
            state.drag,
            DragState::None | DragState::Selecting { .. } | DragState::Resizing { .. }
        ) {
            draw_magnifier(back, gdi, state, w, h);
        }

        // 4. Present back buffer
        let _ = BitBlt(hdc, 0, 0, w, h, back, 0, 0, SRCCOPY);
    }
}

unsafe fn draw_magnifier(
    back: HDC,
    gdi: &GdiCache,
    state: &OverlayState,
    screen_w: i32,
    screen_h: i32,
) {
    let cx = state.cursor_local.x.clamp(0, (screen_w - 1).max(0));
    let cy = state.cursor_local.y.clamp(0, (screen_h - 1).max(0));

    let sample_size = 25;
    let half = sample_size / 2;
    let mag_size = sample_size * 4; // 4x zoom = 100x100
    let box_w = mag_size.max(148);
    let box_h = mag_size + 42;

    let mut mx = cx + 18;
    if mx + box_w > screen_w - 6 {
        mx = (cx - box_w - 18).max(4);
    }
    let mut my = cy + 18;
    if my + box_h > screen_h - 6 {
        my = (cy - box_h - 18).max(4);
    }

    let bg_rc = RECT {
        left: mx - 2,
        top: my - 2,
        right: mx + box_w + 2,
        bottom: my + box_h + 2,
    };
    let mag_x = mx + (box_w - mag_size) / 2;
    unsafe {
        let bg = CreateSolidBrush(COLORREF(0x00201C1A));
        FillRect(back, &bg_rc, bg);
        let _ = DeleteObject(HGDIOBJ(bg.0));

        SetStretchBltMode(back, COLORONCOLOR);
        let _ = StretchBlt(
            back,
            mag_x,
            my,
            mag_size,
            mag_size,
            gdi.bright_dc,
            (cx - half).clamp(0, (screen_w - sample_size).max(0)),
            (cy - half).clamp(0, (screen_h - sample_size).max(0)),
            sample_size,
            sample_size,
            SRCCOPY,
        );

        // Crosshair at magnifier center
        let pen = CreatePen(PS_SOLID, 1, COLORREF(0x0000D7FF));
        let prev = SelectObject(back, HGDIOBJ(pen.0));
        let _ = MoveToEx(back, mag_x, my + mag_size / 2, None);
        let _ = LineTo(back, mag_x + mag_size, my + mag_size / 2);
        let _ = MoveToEx(back, mag_x + mag_size / 2, my, None);
        let _ = LineTo(back, mag_x + mag_size / 2, my + mag_size);
        SelectObject(back, prev);
        let _ = DeleteObject(HGDIOBJ(pen.0));

        let px = state
            .captured
            .pixel_rgba(cx as u32, cy as u32)
            .unwrap_or([0, 0, 0, 255]);
        let line1 = format!("{} ({},{},{})", format_pixel_hex(px), px[0], px[1], px[2]);
        let line2 = "[C] Copy HEX";
        let line1_rc = RECT {
            left: mx,
            top: my + mag_size + 4,
            right: mx + box_w,
            bottom: my + mag_size + 22,
        };
        let line2_rc = RECT {
            left: mx,
            top: my + mag_size + 22,
            right: mx + box_w,
            bottom: my + box_h,
        };
        let _ = Ellipse(
            back,
            mag_x + mag_size / 2 - 2,
            my + mag_size / 2 - 2,
            mag_x + mag_size / 2 + 2,
            my + mag_size / 2 + 2,
        );
        draw_label(back, gdi.font, &line1_rc, &line1, COLORREF(0x00E5E5E5));
        draw_label(back, gdi.font, &line2_rc, line2, COLORREF(0x00A8A8A8));
    }
}

unsafe fn draw_label(hdc: HDC, font: HFONT, rc: &RECT, text: &str, color: COLORREF) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut r = *rc;
    let flags = if text.contains('\n') {
        DT_CENTER
    } else {
        DT_CENTER | DT_VCENTER | DT_SINGLELINE
    };
    unsafe {
        let prev_font = if !font.is_invalid() {
            SelectObject(hdc, HGDIOBJ(font.0))
        } else {
            HGDIOBJ::default()
        };
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, color);
        DrawTextW(hdc, &mut wide, &mut r, flags);
        if !prev_font.is_invalid() {
            SelectObject(hdc, prev_font);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_overlay_state_geometry_tools_and_finalize() {
        let img = CapturedImage::from_solid(400, 300, -400, 0, [50, 100, 150, 255]).unwrap();
        let slot = Arc::new(Mutex::new(None));
        let mut st = OverlayState::new(img, Vec::new(), Arc::clone(&slot));

        st.selection = Some(ScreenRect::new(20, 30, 120, 130));
        assert_eq!(hit_test_handles(st.selection.unwrap(), 20, 30), Some(ResizeHandle::Nw));
        assert_eq!(hit_test_handles(st.selection.unwrap(), 120, 130), Some(ResizeHandle::Se));

        let resized = apply_resize(st.selection.unwrap(), ResizeHandle::Se, 220, 180, 400, 300);
        assert_eq!(resized, ScreenRect::new(20, 30, 220, 180));
        st.selection = Some(resized);

        // Add annotation in overlay-local coordinates and finalize
        let ann = build_drag_annotation(ToolMode::Rect, 30, 40, 80, 90, &[], 1).unwrap();
        st.annotations.push(ann);
        assert!(st.finalize_action(OverlayAction::Pin));

        let out = slot.lock().unwrap().take().expect("overlay result");
        assert_eq!(out.action, OverlayAction::Pin);
        assert_eq!(out.region, ScreenRect::new(-380, 30, -180, 180));
        assert_eq!(out.image.width, 200);
        assert_eq!(out.image.height, 150);
        // Rect border at local (30, 40) -> cropped (10, 10)
        assert_eq!(out.image.pixel_rgba(10, 10), Some([239, 68, 68, 255]));
        assert_eq!(format_pixel_hex([255, 16, 0, 255]), "#FF1000");

        // Toolbar buttons are positioned inside image bounds and Cancel clears result
        let btns = st.toolbar_buttons(resized);
        assert!(btns.len() >= 12);
        for b in &btns {
            assert!(b.rect.left >= 0 && b.rect.right <= 400);
            assert!(b.rect.top >= 0 && b.rect.bottom <= 300);
        }
        assert!(st.finalize_action(OverlayAction::Cancel));
        assert!(slot.lock().unwrap().is_none());
    }
}
