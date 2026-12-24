use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, COLORONCOLOR,
    CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen,
    CreateSolidBrush, DIB_RGB_COLORS, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteDC,
    DeleteObject, DrawTextW, Ellipse, EndPaint, FillRect, GdiFlush, GetDC, HBITMAP, HDC, HFONT,
    HGDIOBJ, HPEN, InvalidateRect, LineTo, MoveToEx, PAINTSTRUCT, PS_NULL, PS_SOLID, ReleaseDC,
    RoundRect, SRCCOPY, SelectObject, SetBkMode, SetStretchBltMode, SetTextColor, StretchBlt,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_BACK, VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_F3,
    VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW, IDC_CROSS, KillTimer, LoadCursorW,
    MSG, PostMessageW, PostQuitMessage, RegisterClassW, SW_SHOW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, ShowWindow, TranslateMessage, WM_CHAR, WM_CLOSE, WM_CREATE, WM_DESTROY,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_PAINT, WM_RBUTTONDOWN, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::annotate::{Annotation, AnnotationStack};
use crate::window_snap::{WindowRect, enumerate_snap_windows, find_window_at_in};
use crate::{CapturedImage, ScreenRect, capture_virtual_screen, clipboard, ensure_per_monitor_dpi_aware};

static REGISTER_OVERLAY_CLASS: Once = Once::new();
const OVERLAY_CLASS_NAME: PCWSTR = w!("DangbeiCaptureOverlayWindow");
const TIMER_LASER_DECAY: usize = 201;

pub const PALETTE_COLORS: [[u8; 4]; 8] = [
    [239, 68, 68, 255],   // Red
    [249, 115, 22, 255],  // Orange
    [250, 204, 21, 255],  // Yellow
    [34, 197, 94, 255],   // Green
    [59, 130, 246, 255],  // Blue
    [168, 85, 247, 255],  // Purple
    [255, 255, 255, 255], // White
    [17, 24, 39, 255],    // Dark Charcoal
];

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
    /// Additional regions captured when Multi-Region mode (A4) is used.
    pub extra_regions: Vec<ScreenRect>,
    /// Additional cropped images corresponding to `extra_regions`.
    pub extra_images: Vec<CapturedImage>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolMode {
    Select,
    Rect,
    RoundedRect,
    Ellipse,
    Arrow,
    CurvedArrow,
    Freehand,
    Highlight,
    Spotlight,
    Mosaic,
    GaussianBlur,
    SolidRedact,
    Text,
    StepBadge,
    Ruler,
    Laser,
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
    MovingAnnotation {
        idx: usize,
        last_x: i32,
        last_y: i32,
    },
    ResizingAnnotation {
        idx: usize,
        last_x: i32,
        last_y: i32,
    },
    Measuring {
        start_x: i32,
        start_y: i32,
        cur_x: i32,
        cur_y: i32,
    },
    LaserDrawing,
}

struct ToolbarButton {
    id: ToolbarBtnId,
    label: &'static str,
    rect: RECT,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarBtnId {
    Tool(ToolMode),
    Color(usize),
    Stroke(u32),
    MultiToggle,
    Undo,
    Redo,
    DeleteAnn,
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
    fn new(screen_dc: HDC, captured: &CapturedImage, dpi_scale: f32) -> Result<Self> {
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

        // Negative height requests exact character height (not cell height) scaled by monitor DPI.
        let font_h = -((15.0 * dpi_scale).round().clamp(14.0, 42.0) as i32);
        let font = unsafe {
            CreateFontW(
                font_h,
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
            biHeight: -(img.height as i32),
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
        dst_px[0] = ((src_px[2] as u32 * scale) >> 8) as u8;
        dst_px[1] = ((src_px[1] as u32 * scale) >> 8) as u8;
        dst_px[2] = ((src_px[0] as u32 * scale) >> 8) as u8;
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
    extra_selections: Vec<ScreenRect>,
    multi_region_mode: bool,
    drag: DragState,
    tool: ToolMode,
    active_color_idx: usize,
    stroke_width: u32,
    rounded_radius: u32,
    annotations: AnnotationStack,
    selected_ann: Option<usize>,
    active_text_input: Option<(i32, i32, String)>,
    freehand_pts: Vec<(i32, i32)>,
    preview_ann: Option<Annotation>,
    next_step_badge: u32,
    laser_trail: Vec<(i32, i32, Instant)>,
    cursor_local: POINT,
    created_at: Instant,
    dpi_scale: f32,
    gdi: Option<GdiCache>,
    result_slot: Arc<Mutex<Option<OverlayResult>>>,
}

fn query_system_dpi_scale() -> f32 {
    let dpi = unsafe { GetDpiForSystem() };
    if dpi >= 96 {
        (dpi as f32 / 96.0).clamp(1.0, 3.0)
    } else {
        1.0
    }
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
            extra_selections: Vec::new(),
            multi_region_mode: false,
            drag: DragState::None,
            tool: ToolMode::Select,
            active_color_idx: 0,
            stroke_width: 4,
            rounded_radius: 10,
            annotations: AnnotationStack::new(),
            selected_ann: None,
            active_text_input: None,
            freehand_pts: Vec::new(),
            preview_ann: None,
            next_step_badge: 1,
            laser_trail: Vec::new(),
            cursor_local: POINT { x: 0, y: 0 },
            created_at: Instant::now(),
            dpi_scale: query_system_dpi_scale(),
            gdi: None,
            result_slot,
        }
    }

    fn sc(&self, logical_px: i32) -> i32 {
        ((logical_px as f32) * self.dpi_scale).round().max(1.0) as i32
    }

    fn active_color(&self) -> [u8; 4] {
        PALETTE_COLORS[self.active_color_idx % PALETTE_COLORS.len()]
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

    fn commit_active_text(&mut self) {
        if let Some((x, y, text)) = self.active_text_input.take() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                self.annotations.push(Annotation::Text {
                    x,
                    y,
                    font_size: (self.stroke_width * 5).clamp(14, 36),
                    color: self.active_color(),
                    text: trimmed.to_owned(),
                });
                self.rebuild_annotated_surface();
            }
        }
    }

    fn rebuild_annotated_surface(&mut self) {
        if self.annotations.is_empty() && self.preview_ann.is_none() {
            self.annotated_cache = None;
        } else {
            let img = self
                .annotations
                .render_onto_with_preview(&self.captured, self.preview_ann.as_ref());
            self.annotated_cache = Some(img);
        }

        if let Some(gdi) = &self.gdi
            && !gdi.bright_bits.is_null()
        {
            let src = self.annotated_cache.as_ref().unwrap_or(&self.captured);
            if src.rgba.len() == gdi.bright_len {
                unsafe {
                    let _ = GdiFlush();
                    let dst = std::slice::from_raw_parts_mut(gdi.bright_bits, gdi.bright_len);
                    for (src_px, dst_px) in src.rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                        dst_px[0] = src_px[2];
                        dst_px[1] = src_px[1];
                        dst_px[2] = src_px[0];
                        dst_px[3] = 255;
                    }
                }
            }
        }
    }

    fn finalize_action(&mut self, action: OverlayAction) -> bool {
        self.commit_active_text();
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

        let mut extra_regions = Vec::new();
        let mut extra_images = Vec::new();
        for &er in &self.extra_selections {
            let en = er.normalized();
            if en.width() >= 2 && en.height() >= 2 {
                let scr_er = self.local_to_screen_rect(en);
                if let Ok(cropped) = base.crop(scr_er) {
                    extra_regions.push(scr_er);
                    extra_images.push(cropped);
                }
            }
        }

        if let Ok(cropped) = base.crop(screen_sel) {
            if let Ok(mut slot) = self.result_slot.lock() {
                *slot = Some(OverlayResult {
                    action,
                    region: screen_sel,
                    image: cropped,
                    extra_regions,
                    extra_images,
                });
            }
            return true;
        }
        false
    }

    fn toolbar_buttons(&self, sel: ScreenRect) -> Vec<ToolbarButton> {
        let row1: &[(ToolbarBtnId, &str, i32)] = &[
            (ToolbarBtnId::Tool(ToolMode::Select), "选择", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::Rect), "矩形", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::RoundedRect), "圆角", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::Ellipse), "椭圆", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::Arrow), "箭头", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::CurvedArrow), "曲线", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::Freehand), "画笔", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::Highlight), "高亮", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::Spotlight), "聚光", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::Mosaic), "马赛克", self.sc(64)),
            (ToolbarBtnId::Tool(ToolMode::GaussianBlur), "模糊", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::SolidRedact), "遮挡", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::Text), "文字", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::StepBadge), "序号", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::Ruler), "标尺", self.sc(50)),
            (ToolbarBtnId::Tool(ToolMode::Laser), "激光", self.sc(50)),
        ];

        let swatch_w = self.sc(24);
        let mut row2: Vec<(ToolbarBtnId, &str, i32)> = Vec::with_capacity(24);
        for ci in 0..PALETTE_COLORS.len() {
            row2.push((ToolbarBtnId::Color(ci), "", swatch_w));
        }
        row2.push((ToolbarBtnId::Stroke(2), "细", self.sc(32)));
        row2.push((ToolbarBtnId::Stroke(4), "中", self.sc(32)));
        row2.push((ToolbarBtnId::Stroke(7), "粗", self.sc(32)));
        row2.push((ToolbarBtnId::MultiToggle, "多区", self.sc(50)));
        row2.push((ToolbarBtnId::Undo, "撤销", self.sc(50)));
        row2.push((ToolbarBtnId::Redo, "重做", self.sc(50)));
        row2.push((ToolbarBtnId::DeleteAnn, "删除", self.sc(50)));
        row2.push((ToolbarBtnId::Pin, "贴图", self.sc(50)));
        row2.push((ToolbarBtnId::Ocr, "OCR", self.sc(48)));
        row2.push((ToolbarBtnId::Translate, "翻译", self.sc(50)));
        row2.push((ToolbarBtnId::Save, "保存", self.sc(50)));
        row2.push((ToolbarBtnId::Copy, "复制", self.sc(56)));
        row2.push((ToolbarBtnId::Cancel, "×", self.sc(34)));

        let bar_h = self.sc(38);
        let gap = self.sc(5);
        let pad_x = self.sc(8);
        let pad_y = self.sc(4);
        let margin = self.sc(6);
        let max_w = self.captured.width as i32;
        let max_h = self.captured.height as i32;
        let row1_w: i32 = row1.iter().map(|s| s.2 + gap).sum::<i32>() + pad_x * 2;
        let row2_w: i32 = row2.iter().map(|s| s.2 + gap).sum::<i32>() + pad_x * 2;
        let eff_w = row1_w.max(row2_w).min((max_w - margin * 2).max(120));

        let mut x0 = (sel.right - eff_w).max(margin);
        if x0 + eff_w > max_w - margin {
            x0 = (max_w - eff_w - margin).max(margin);
        }

        // Estimate wrapped height
        let total_bar_h = bar_h * 2 + pad_y * 2;
        let mut y0 = sel.bottom + self.sc(10);
        if y0 + total_bar_h > max_h - margin {
            y0 = (sel.top - total_bar_h - self.sc(10)).max(margin);
        }

        let mut btns = Vec::with_capacity(row1.len() + row2.len());
        let mut cy = y0;
        for row_spec in [row1, row2.as_slice()] {
            let mut cx = x0 + pad_x;
            for &(id, label, w) in row_spec {
                if cx + w + gap > x0 + eff_w && cx > x0 + pad_x {
                    cx = x0 + pad_x;
                    cy += bar_h;
                }
                let r_right = (cx + w).min(max_w - margin);
                let r_bottom = (cy + bar_h - pad_y).min(max_h - margin);
                let r_top = (cy + pad_y).min(r_bottom);
                btns.push(ToolbarButton {
                    id,
                    label,
                    rect: RECT {
                        left: cx,
                        top: r_top,
                        right: r_right,
                        bottom: r_bottom,
                    },
                });
                cx += w + gap;
            }
            cy += bar_h;
        }
        btns
    }
}

/// Measure Euclidean pixel distance and `(dx, dy)` for the Pixel Ruler (B7).
pub fn measure_ruler(x1: i32, y1: i32, x2: i32, y2: i32) -> (i32, i32, f32) {
    let w = (x2 - x1).abs();
    let h = (y2 - y1).abs();
    let dist = ((w as f32).powi(2) + (h as f32).powi(2)).sqrt();
    (w, h, dist)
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

#[allow(clippy::too_many_arguments)]
fn build_drag_annotation(
    tool: ToolMode,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    freehand_pts: &[(i32, i32)],
    step_num: u32,
    color: [u8; 4],
    stroke_width: u32,
    rounded_radius: u32,
) -> Option<Annotation> {
    let min_x = x1.min(x2);
    let min_y = y1.min(y2);
    let w = (x2 - x1).abs();
    let h = (y2 - y1).abs();
    match tool {
        ToolMode::Select | ToolMode::Text | ToolMode::Ruler | ToolMode::Laser => None,
        ToolMode::Rect => Some(Annotation::Rect {
            x: min_x,
            y: min_y,
            w,
            h,
            stroke_width,
            color,
        }),
        ToolMode::RoundedRect => Some(Annotation::RoundedRect {
            x: min_x,
            y: min_y,
            w,
            h,
            radius: rounded_radius,
            stroke_width,
            color,
        }),
        ToolMode::Ellipse => Some(Annotation::Ellipse {
            cx: (x1 + x2) / 2,
            cy: (y1 + y2) / 2,
            rx: (w / 2).max(1),
            ry: (h / 2).max(1),
            stroke_width,
            color,
        }),
        ToolMode::Arrow => Some(Annotation::Arrow {
            x1,
            y1,
            x2,
            y2,
            stroke_width,
            color,
        }),
        ToolMode::CurvedArrow => {
            let mx = (x1 + x2) / 2;
            let my = (y1 + y2) / 2;
            let dx = (x2 - x1) as f32;
            let dy = (y2 - y1) as f32;
            let len = (dx * dx + dy * dy).sqrt().max(1.0);
            let bend = (len * 0.28).clamp(16.0, 90.0);
            let cx = (mx as f32 - (dy / len) * bend).round() as i32;
            let cy = (my as f32 + (dx / len) * bend).round() as i32;
            Some(Annotation::CurvedArrow {
                x1,
                y1,
                cx,
                cy,
                x2,
                y2,
                stroke_width,
                color,
            })
        }
        ToolMode::Freehand => Some(Annotation::Freehand {
            points: freehand_pts.to_vec(),
            stroke_width,
            color,
        }),
        ToolMode::Highlight => {
            let mut hi_col = color;
            hi_col[3] = 105;
            Some(Annotation::Highlight {
                x: min_x,
                y: min_y,
                w,
                h,
                color: hi_col,
            })
        }
        ToolMode::Spotlight => Some(Annotation::Spotlight {
            x: min_x,
            y: min_y,
            w,
            h,
            dim_alpha: 155,
        }),
        ToolMode::Mosaic => Some(Annotation::Mosaic {
            x: min_x,
            y: min_y,
            w,
            h,
            block_size: (stroke_width * 3).clamp(8, 24),
        }),
        ToolMode::GaussianBlur => Some(Annotation::GaussianBlur {
            x: min_x,
            y: min_y,
            w,
            h,
            radius: (stroke_width * 2).clamp(4, 16),
        }),
        ToolMode::SolidRedact => Some(Annotation::SolidRedact {
            x: min_x,
            y: min_y,
            w,
            h,
            color,
        }),
        ToolMode::StepBadge => Some(Annotation::StepBadge {
            cx: x2,
            cy: y2,
            radius: (10 + stroke_width).clamp(12, 20),
            number: step_num,
            color,
        }),
    }
}

pub fn format_pixel_hex(rgba: [u8; 4]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgba[0], rgba[1], rgba[2])
}

fn rgba_to_colorref(c: [u8; 4]) -> COLORREF {
    COLORREF((c[0] as u32) | ((c[1] as u32) << 8) | ((c[2] as u32) << 16))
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
                let _ = SetTimer(hwnd, TIMER_LASER_DECAY, 30, None);
            }
            if !ptr.is_null() {
                let state = unsafe { &mut *ptr };
                let win_dpi = unsafe { GetDpiForWindow(hwnd) };
                if win_dpi >= 96 {
                    state.dpi_scale = (win_dpi as f32 / 96.0).clamp(1.0, 3.0);
                }
                let screen_dc = unsafe { GetDC(hwnd) };
                if !screen_dc.is_invalid() {
                    if let Ok(cache) = GdiCache::new(screen_dc, &state.captured, state.dpi_scale) {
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
        WM_TIMER => {
            if wparam.0 == TIMER_LASER_DECAY
                && let Some(state) = unsafe { get_overlay_state(hwnd) }
                && !state.laser_trail.is_empty()
            {
                let now = Instant::now();
                state
                    .laser_trail
                    .retain(|(_, _, ts)| now.duration_since(*ts) < Duration::from_millis(600));
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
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

                // Check toolbar click first
                if let Some(sel) = state.selection {
                    for btn in state.toolbar_buttons(sel) {
                        if pt.x >= btn.rect.left
                            && pt.x < btn.rect.right
                            && pt.y >= btn.rect.top
                            && pt.y < btn.rect.bottom
                        {
                            state.commit_active_text();
                            match btn.id {
                                ToolbarBtnId::Tool(t) => {
                                    state.tool = if state.tool == t { ToolMode::Select } else { t };
                                    if state.tool != ToolMode::Select {
                                        state.selected_ann = None;
                                    }
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Color(ci) => {
                                    state.active_color_idx = ci;
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Stroke(sw) => {
                                    state.stroke_width = sw;
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::MultiToggle => {
                                    state.multi_region_mode = !state.multi_region_mode;
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Undo => {
                                    state.annotations.undo();
                                    state.selected_ann = None;
                                    state.rebuild_annotated_surface();
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Redo => {
                                    state.annotations.redo();
                                    state.selected_ann = None;
                                    state.rebuild_annotated_surface();
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::DeleteAnn => {
                                    if let Some(idx) = state.selected_ann.take() {
                                        state.annotations.remove_item(idx);
                                        state.rebuild_annotated_surface();
                                    }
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

                state.commit_active_text();
                unsafe {
                    SetCapture(hwnd);
                }

                let ctrl_down =
                    (unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0;

                // B7: Ruler & Laser work anywhere on the overlay
                if state.tool == ToolMode::Ruler {
                    state.drag = DragState::Measuring {
                        start_x: pt.x,
                        start_y: pt.y,
                        cur_x: pt.x,
                        cur_y: pt.y,
                    };
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }
                if state.tool == ToolMode::Laser {
                    state.laser_trail.push((pt.x, pt.y, Instant::now()));
                    state.drag = DragState::LaserDrawing;
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }

                if let Some(sel) = state.selection {
                    // A4: Multi-Region mode (toggle or hold Ctrl outside selection)
                    if (state.multi_region_mode || ctrl_down) && !sel.contains(pt.x, pt.y) {
                        if sel.width() >= 2 && sel.height() >= 2 {
                            state.extra_selections.push(sel);
                        }
                        state.selection = Some(ScreenRect::new(pt.x, pt.y, pt.x, pt.y));
                        state.drag = DragState::Selecting {
                            start_x: pt.x,
                            start_y: pt.y,
                        };
                    } else if state.tool == ToolMode::Text && sel.contains(pt.x, pt.y) {
                        state.active_text_input = Some((pt.x, pt.y, String::new()));
                        state.drag = DragState::None;
                    } else if state.tool != ToolMode::Select && sel.contains(pt.x, pt.y) {
                        if state.tool == ToolMode::StepBadge {
                            if let Some(ann) = build_drag_annotation(
                                ToolMode::StepBadge,
                                pt.x,
                                pt.y,
                                pt.x,
                                pt.y,
                                &[],
                                state.next_step_badge,
                                state.active_color(),
                                state.stroke_width,
                                state.rounded_radius,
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
                    } else if state.tool == ToolMode::Select
                        && let Some(idx) = state.selected_ann
                        && let Some(ann) = state.annotations.items().get(idx)
                        && {
                            let (_, _, r, b) = ann.bounding_box();
                            (pt.x - r).abs() <= 7 && (pt.y - b).abs() <= 7
                        }
                    {
                        // B6: Resize selected annotation via bottom-right handle
                        state.drag = DragState::ResizingAnnotation {
                            idx,
                            last_x: pt.x,
                            last_y: pt.y,
                        };
                    } else if state.tool == ToolMode::Select
                        && sel.contains(pt.x, pt.y)
                        && let Some(idx) = state.annotations.hit_test(pt.x, pt.y)
                    {
                        // B6: Select & drag existing annotation
                        state.selected_ann = Some(idx);
                        state.drag = DragState::MovingAnnotation {
                            idx,
                            last_x: pt.x,
                            last_y: pt.y,
                        };
                    } else if let Some(handle) = hit_test_handles(sel, pt.x, pt.y) {
                        state.selected_ann = None;
                        state.drag = DragState::Resizing { handle, orig: sel };
                    } else if sel.contains(pt.x, pt.y) {
                        state.selected_ann = None;
                        state.drag = DragState::Moving {
                            offset_x: pt.x - sel.left,
                            offset_y: pt.y - sel.top,
                            width: sel.width(),
                            height: sel.height(),
                        };
                    } else {
                        state.selected_ann = None;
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
                            ScreenRect::new(
                                start_x,
                                start_y,
                                pt.x.clamp(0, max_w),
                                pt.y.clamp(0, max_h),
                            )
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
                        state.selection =
                            Some(apply_resize(orig, handle, pt.x, pt.y, max_w, max_h));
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
                            state.active_color(),
                            state.stroke_width,
                            state.rounded_radius,
                        );
                        state.rebuild_annotated_surface();
                    }
                    DragState::MovingAnnotation {
                        idx,
                        last_x,
                        last_y,
                    } => {
                        let dx = pt.x - last_x;
                        let dy = pt.y - last_y;
                        if dx != 0 || dy != 0 {
                            state.annotations.move_item(idx, dx, dy);
                            state.drag = DragState::MovingAnnotation {
                                idx,
                                last_x: pt.x,
                                last_y: pt.y,
                            };
                            state.rebuild_annotated_surface();
                        }
                    }
                    DragState::ResizingAnnotation {
                        idx,
                        last_x,
                        last_y,
                    } => {
                        let dx = pt.x - last_x;
                        let dy = pt.y - last_y;
                        if dx != 0 || dy != 0 {
                            state.annotations.resize_item(idx, dx, dy);
                            state.drag = DragState::ResizingAnnotation {
                                idx,
                                last_x: pt.x,
                                last_y: pt.y,
                            };
                            state.rebuild_annotated_surface();
                        }
                    }
                    DragState::Measuring {
                        start_x, start_y, ..
                    } => {
                        state.drag = DragState::Measuring {
                            start_x,
                            start_y,
                            cur_x: pt.x,
                            cur_y: pt.y,
                        };
                    }
                    DragState::LaserDrawing => {
                        state.laser_trail.push((pt.x, pt.y, Instant::now()));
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
                            state.selection = state.hovered_window;
                        } else {
                            state.selection =
                                Some(ScreenRect::new(start_x, start_y, pt.x, pt.y).normalized());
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
                            state.active_color(),
                            state.stroke_width,
                            state.rounded_radius,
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
        WM_CHAR => {
            if let Some(state) = unsafe { get_overlay_state(hwnd) }
                && let Some((_, _, ref mut buf)) = state.active_text_input
            {
                if let Some(ch) = char::from_u32(wparam.0 as u32) {
                    if ch == '\r' || ch == '\n' {
                        state.commit_active_text();
                    } else if ch == '\x08' {
                        buf.pop();
                    } else if !ch.is_control() {
                        buf.push(ch);
                    }
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if let Some(state) = unsafe { get_overlay_state(hwnd) } {
                let vk = wparam.0 as u16;
                let ctrl = (unsafe { GetKeyState(VK_CONTROL.0 as i32) } as u16 & 0x8000) != 0;

                if state.active_text_input.is_some() {
                    if vk == VK_ESCAPE.0 {
                        state.active_text_input = None;
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return LRESULT(0);
                    }
                    if vk == VK_RETURN.0 {
                        state.commit_active_text();
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return LRESULT(0);
                    }
                    return LRESULT(0);
                }

                if vk == VK_ESCAPE.0 {
                    // Ignore trailing hardware VK_ESCAPE within 220ms of opening (e.g. Dangbei
                    // remote Back key sends HID kbd:0x29 which Windows also translates to Esc).
                    if state.created_at.elapsed() < Duration::from_millis(220) {
                        return LRESULT(0);
                    }
                    let _ = state.finalize_action(OverlayAction::Cancel);
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    return LRESULT(0);
                }
                if vk == VK_DELETE.0 || vk == VK_BACK.0 {
                    if let Some(idx) = state.selected_ann.take() {
                        state.annotations.remove_item(idx);
                        state.rebuild_annotated_surface();
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return LRESULT(0);
                    }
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
                    state.selected_ann = None;
                    state.rebuild_annotated_surface();
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }
                if ctrl && vk == b'Y' as u16 {
                    state.annotations.redo();
                    state.selected_ann = None;
                    state.rebuild_annotated_surface();
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }
                // Adjust RoundedRect corner radius with '[' and ']' (VK_OEM_4 = 0xDB, VK_OEM_6 = 0xDD)
                if vk == 0xDB {
                    state.rounded_radius = state.rounded_radius.saturating_sub(2).max(2);
                    return LRESULT(0);
                }
                if vk == 0xDD {
                    state.rounded_radius = (state.rounded_radius + 2).min(48);
                    return LRESULT(0);
                }

                let next_tool = match vk {
                    x if x == b'0' as u16 => Some(ToolMode::Select),
                    x if x == b'1' as u16 => Some(ToolMode::Rect),
                    x if x == b'2' as u16 => Some(ToolMode::Ellipse),
                    x if x == b'3' as u16 => Some(ToolMode::Arrow),
                    x if x == b'4' as u16 => Some(ToolMode::Freehand),
                    x if x == b'5' as u16 => Some(ToolMode::Highlight),
                    x if x == b'6' as u16 => Some(ToolMode::Mosaic),
                    x if x == b'7' as u16 => Some(ToolMode::StepBadge),
                    x if x == b'8' as u16 => Some(ToolMode::GaussianBlur),
                    x if x == b'9' as u16 => Some(ToolMode::Spotlight),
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
                let _ = KillTimer(hwnd, TIMER_LASER_DECAY);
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

        // 1b. Extra multi-regions (A4)
        for (i, er) in state.extra_selections.iter().enumerate() {
            let norm = er.normalized();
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
                let pen: HPEN = CreatePen(PS_SOLID, 2, COLORREF(0x005EC522));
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

                let badge_rc = RECT {
                    left: norm.left,
                    top: (norm.top - 20).max(2),
                    right: (norm.left + 32).min(w),
                    bottom: (norm.top - 2).max(20),
                };
                let bg = CreateSolidBrush(COLORREF(0x00228833));
                FillRect(back, &badge_rc, bg);
                let _ = DeleteObject(HGDIOBJ(bg.0));
                draw_label(
                    back,
                    gdi.font,
                    &badge_rc,
                    &format!("#{}", i + 1),
                    COLORREF(0x00FFFFFF),
                );
            }
        }

        // 2. Primary selected or hovered window region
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

                // Highlight selected annotation bounding box + resize handle (B6)
                if let Some(idx) = state.selected_ann
                    && let Some(ann) = state.annotations.items().get(idx)
                {
                    let (al, at, ar, ab) = ann.bounding_box();
                    let apen = CreatePen(PS_SOLID, 1, COLORREF(0x0000D7FF));
                    let p_prev = SelectObject(back, HGDIOBJ(apen.0));
                    let b_prev = SelectObject(back, null_brush);
                    let _ = windows::Win32::Graphics::Gdi::Rectangle(
                        back,
                        al - 2,
                        at - 2,
                        ar + 2,
                        ab + 2,
                    );
                    SelectObject(back, b_prev);
                    SelectObject(back, p_prev);
                    let _ = DeleteObject(HGDIOBJ(apen.0));

                    let hbr = CreateSolidBrush(COLORREF(0x0000D7FF));
                    let hrc = RECT {
                        left: ar - 4,
                        top: ab - 4,
                        right: ar + 4,
                        bottom: ab + 4,
                    };
                    FillRect(back, &hrc, hbr);
                    let _ = DeleteObject(HGDIOBJ(hbr.0));
                }

                // Live text input preview (B4)
                if let Some((tx, ty, ref text)) = state.active_text_input {
                    let display = format!("{text}_");
                    let trc = RECT {
                        left: tx,
                        top: ty,
                        right: (tx + (display.len() as i32 * 9).max(60)).min(w - 4),
                        bottom: (ty + 24).min(h - 4),
                    };
                    let tbg = CreateSolidBrush(COLORREF(0x0024201E));
                    FillRect(back, &trc, tbg);
                    let _ = DeleteObject(HGDIOBJ(tbg.0));
                    draw_label(
                        back,
                        gdi.font,
                        &trc,
                        &display,
                        rgba_to_colorref(state.active_color()),
                    );
                }

                if state.selection.is_some() {
                    let h_half = state.sc(5);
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
                            left: hx - h_half,
                            top: hy - h_half,
                            right: hx + h_half,
                            bottom: hy + h_half,
                        };
                        FillRect(back, &hr, hbrush);
                    }
                    let _ = DeleteObject(HGDIOBJ(hbrush.0));

                    // Dimension badge
                    let dim_text = if state.extra_selections.is_empty() {
                        format!("{} x {}", norm.width(), norm.height())
                    } else {
                        format!(
                            "{} x {} (+{})",
                            norm.width(),
                            norm.height(),
                            state.extra_selections.len()
                        )
                    };
                    let badge_h = state.sc(26);
                    let badge_w = state.sc(150);
                    let badge_y = (norm.top - badge_h - state.sc(6)).max(state.sc(4));
                    let badge_rc = RECT {
                        left: norm.left,
                        top: badge_y,
                        right: (norm.left + badge_w).min(w),
                        bottom: badge_y + badge_h,
                    };
                    let no_pen = CreatePen(PS_NULL, 0, COLORREF(0));
                    let bg = CreateSolidBrush(COLORREF(0x0028201B)); // M3 Dark Surface #1B2028
                    let prev_pen = SelectObject(back, HGDIOBJ(no_pen.0));
                    let prev_br = SelectObject(back, HGDIOBJ(bg.0));
                    let badge_r = state.sc(8);
                    let _ = RoundRect(
                        back,
                        badge_rc.left,
                        badge_rc.top,
                        badge_rc.right,
                        badge_rc.bottom,
                        badge_r,
                        badge_r,
                    );
                    SelectObject(back, prev_br);
                    SelectObject(back, prev_pen);
                    let _ = DeleteObject(HGDIOBJ(bg.0));
                    draw_label(back, gdi.font, &badge_rc, &dim_text, COLORREF(0x00FFFFFF));

                    // M3 Dark Tonal Floating Toolbar (B1)
                    let btns = state.toolbar_buttons(norm);
                    let btn_r = state.sc(8);
                    let sw_r = state.sc(6);
                    if !btns.is_empty() {
                        let min_l = btns.iter().map(|b| b.rect.left).min().unwrap();
                        let min_t = btns.iter().map(|b| b.rect.top).min().unwrap();
                        let max_r = btns.iter().map(|b| b.rect.right).max().unwrap();
                        let max_b = btns.iter().map(|b| b.rect.bottom).max().unwrap();
                        let pad_x = state.sc(8);
                        let pad_y = state.sc(6);
                        let bar_r = state.sc(14);
                        let bar_bg = CreateSolidBrush(COLORREF(0x0028201B)); // #1B2028
                        let bar_pen = CreatePen(PS_SOLID, 1, COLORREF(0x0052463D));
                        let pp = SelectObject(back, HGDIOBJ(bar_pen.0));
                        let pb = SelectObject(back, HGDIOBJ(bar_bg.0));
                        let _ = RoundRect(
                            back,
                            min_l - pad_x,
                            min_t - pad_y,
                            max_r + pad_x,
                            max_b + pad_y,
                            bar_r,
                            bar_r,
                        );
                        SelectObject(back, pb);
                        SelectObject(back, pp);
                        let _ = DeleteObject(HGDIOBJ(bar_bg.0));
                        let _ = DeleteObject(HGDIOBJ(bar_pen.0));
                    }
                    for btn in &btns {
                        match btn.id {
                            ToolbarBtnId::Color(ci) => {
                                let c = PALETTE_COLORS[ci];
                                let sw_brush = CreateSolidBrush(rgba_to_colorref(c));
                                let pp = SelectObject(back, HGDIOBJ(no_pen.0));
                                let pb = SelectObject(back, HGDIOBJ(sw_brush.0));
                                let _ = RoundRect(
                                    back,
                                    btn.rect.left,
                                    btn.rect.top,
                                    btn.rect.right,
                                    btn.rect.bottom,
                                    sw_r,
                                    sw_r,
                                );
                                SelectObject(back, pb);
                                SelectObject(back, pp);
                                let _ = DeleteObject(HGDIOBJ(sw_brush.0));
                                if ci == state.active_color_idx {
                                    let pen = CreatePen(PS_SOLID, state.sc(2), COLORREF(0x00FFFFFF));
                                    let pp = SelectObject(back, HGDIOBJ(pen.0));
                                    let pb = SelectObject(back, null_brush);
                                    let _ = RoundRect(
                                        back,
                                        btn.rect.left,
                                        btn.rect.top,
                                        btn.rect.right,
                                        btn.rect.bottom,
                                        sw_r,
                                        sw_r,
                                    );
                                    SelectObject(back, pb);
                                    SelectObject(back, pp);
                                    let _ = DeleteObject(HGDIOBJ(pen.0));
                                }
                            }
                            _ => {
                                let active = matches!(btn.id, ToolbarBtnId::Tool(t) if t == state.tool)
                                    || matches!(btn.id, ToolbarBtnId::Stroke(s) if s == state.stroke_width)
                                    || (btn.id == ToolbarBtnId::MultiToggle && state.multi_region_mode);
                                let btn_col = if active {
                                    COLORREF(0x00D0570B) // M3 Primary Blue #0B57D0
                                } else if matches!(btn.id, ToolbarBtnId::Copy) {
                                    COLORREF(0x002E6C14) // M3 Success Green #146C2E
                                } else if matches!(btn.id, ToolbarBtnId::Cancel) {
                                    COLORREF(0x001E26B3) // M3 Error Red #B3261E
                                } else {
                                    COLORREF(0x003D322B) // M3 Dark Surface Container
                                };
                                let b_brush = CreateSolidBrush(btn_col);
                                let mut brc = btn.rect;
                                let pp = SelectObject(back, HGDIOBJ(no_pen.0));
                                let pb = SelectObject(back, HGDIOBJ(b_brush.0));
                                let _ = RoundRect(
                                    back,
                                    brc.left,
                                    brc.top,
                                    brc.right,
                                    brc.bottom,
                                    btn_r,
                                    btn_r,
                                );
                                SelectObject(back, pb);
                                SelectObject(back, pp);
                                let _ = DeleteObject(HGDIOBJ(b_brush.0));
                                draw_label(back, gdi.font, &mut brc, btn.label, COLORREF(0x00FFFFFF));
                            }
                        }
                    }
                    let _ = DeleteObject(HGDIOBJ(no_pen.0));
                }
            }
        }

        // B7: Pixel Ruler overlay (ephemeral)
        if let DragState::Measuring {
            start_x,
            start_y,
            cur_x,
            cur_y,
        } = state.drag
        {
            let pen = CreatePen(PS_SOLID, 2, COLORREF(0x0000D7FF));
            let prev = SelectObject(back, HGDIOBJ(pen.0));
            let _ = MoveToEx(back, start_x, start_y, None);
            let _ = LineTo(back, cur_x, cur_y);
            SelectObject(back, prev);
            let _ = DeleteObject(HGDIOBJ(pen.0));

            let (rw, rh, dist) = measure_ruler(start_x, start_y, cur_x, cur_y);
            let txt = format!("{rw}x{rh} · {dist:.1}px");
            let mx = ((start_x + cur_x) / 2).clamp(4, (w - 130).max(4));
            let my = ((start_y + cur_y) / 2 - 22).clamp(4, (h - 24).max(4));
            let rrc = RECT {
                left: mx,
                top: my,
                right: (mx + 126).min(w - 4),
                bottom: my + 20,
            };
            let bg = CreateSolidBrush(COLORREF(0x001E1E1E));
            FillRect(back, &rrc, bg);
            let _ = DeleteObject(HGDIOBJ(bg.0));
            draw_label(back, gdi.font, &rrc, &txt, COLORREF(0x0000D7FF));
        }

        // B7: Fading Laser Pointer trail (ephemeral)
        if state.laser_trail.len() >= 2 {
            let now = Instant::now();
            for win in state.laser_trail.windows(2) {
                let age_ms = now.duration_since(win[1].2).as_millis() as f32;
                let frac = (1.0 - age_ms / 600.0).clamp(0.0, 1.0);
                if frac > 0.05 {
                    let thick = (frac * 5.0).ceil() as i32;
                    let r = (255.0 * frac) as u32;
                    let g = (60.0 * frac) as u32;
                    let pen = CreatePen(PS_SOLID, thick.max(1), COLORREF(r | (g << 8)));
                    let prev = SelectObject(back, HGDIOBJ(pen.0));
                    let _ = MoveToEx(back, win[0].0, win[0].1, None);
                    let _ = LineTo(back, win[1].0, win[1].1);
                    SelectObject(back, prev);
                    let _ = DeleteObject(HGDIOBJ(pen.0));
                }
            }
        }

        // 3. 4x pixel magnifier near cursor when hovering or selecting/resizing
        if matches!(
            state.drag,
            DragState::None | DragState::Selecting { .. } | DragState::Resizing { .. }
        ) && state.active_text_input.is_none()
        {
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
    let mag_size = state.sc(125);
    let box_w = mag_size.max(state.sc(188));
    let line_h = state.sc(24);
    let pad = state.sc(6);
    let box_h = mag_size + line_h * 2 + pad * 2;
    let offset = state.sc(20);

    let mut mx = cx + offset;
    if mx + box_w > screen_w - pad {
        mx = (cx - box_w - offset).max(pad);
    }
    let mut my = cy + offset;
    if my + box_h > screen_h - pad {
        my = (cy - box_h - offset).max(pad);
    }

    let bg_rc = RECT {
        left: mx - pad,
        top: my - pad,
        right: mx + box_w + pad,
        bottom: my + box_h + pad,
    };
    let mag_x = mx + (box_w - mag_size) / 2;
    unsafe {
        let bg = CreateSolidBrush(COLORREF(0x0028201B));
        let border_pen = CreatePen(PS_SOLID, 1, COLORREF(0x0052463D));
        let prev_bp = SelectObject(back, HGDIOBJ(border_pen.0));
        let prev_bb = SelectObject(back, HGDIOBJ(bg.0));
        let mag_r = state.sc(12);
        let _ = RoundRect(
            back,
            bg_rc.left,
            bg_rc.top,
            bg_rc.right,
            bg_rc.bottom,
            mag_r,
            mag_r,
        );
        SelectObject(back, prev_bb);
        SelectObject(back, prev_bp);
        let _ = DeleteObject(HGDIOBJ(bg.0));
        let _ = DeleteObject(HGDIOBJ(border_pen.0));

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
        let line2 = "[C] 复制色值";
        let line1_rc = RECT {
            left: mx,
            top: my + mag_size + pad,
            right: mx + box_w,
            bottom: my + mag_size + pad + line_h,
        };
        let line2_rc = RECT {
            left: mx,
            top: my + mag_size + pad + line_h,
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
        let img = CapturedImage::from_solid(640, 360, -640, 0, [50, 100, 150, 255]).unwrap();
        let slot = Arc::new(Mutex::new(None));
        let mut st = OverlayState::new(img, Vec::new(), Arc::clone(&slot));

        st.selection = Some(ScreenRect::new(20, 30, 120, 130));
        assert_eq!(hit_test_handles(st.selection.unwrap(), 20, 30), Some(ResizeHandle::Nw));
        assert_eq!(hit_test_handles(st.selection.unwrap(), 120, 130), Some(ResizeHandle::Se));

        let resized = apply_resize(st.selection.unwrap(), ResizeHandle::Se, 220, 180, 640, 360);
        assert_eq!(resized, ScreenRect::new(20, 30, 220, 180));
        st.selection = Some(resized);

        // Add multi-region extra selection (A4)
        st.extra_selections.push(ScreenRect::new(300, 40, 400, 140));

        // Add annotation in overlay-local coordinates and finalize
        let ann = build_drag_annotation(
            ToolMode::Rect,
            30,
            40,
            80,
            90,
            &[],
            1,
            PALETTE_COLORS[0],
            3,
            10,
        )
        .unwrap();
        st.annotations.push(ann);
        assert!(st.finalize_action(OverlayAction::Pin));

        let out = slot.lock().unwrap().take().expect("overlay result");
        assert_eq!(out.action, OverlayAction::Pin);
        assert_eq!(out.region, ScreenRect::new(-620, 30, -420, 180));
        assert_eq!(out.image.width, 200);
        assert_eq!(out.image.height, 150);
        assert_eq!(out.extra_regions.len(), 1);
        assert_eq!(out.extra_images.len(), 1);
        assert_eq!(out.extra_images[0].width, 100);
        assert_eq!(out.image.pixel_rgba(10, 10), Some([239, 68, 68, 255]));
        assert_eq!(format_pixel_hex([255, 16, 0, 255]), "#FF1000");

        // B7 Ruler measurement
        let (rw, rh, dist) = measure_ruler(10, 20, 13, 24);
        assert_eq!((rw, rh), (3, 4));
        assert!((dist - 5.0).abs() < 1e-4);

        // B1 Toolbar buttons (tools + palette + strokes + actions) stay inside image bounds
        let btns = st.toolbar_buttons(resized);
        assert!(btns.len() >= 30);
        for b in &btns {
            assert!(b.rect.left >= 0 && b.rect.right <= 640);
            assert!(b.rect.top >= 0 && b.rect.bottom <= 360);
        }
        assert!(st.finalize_action(OverlayAction::Cancel));
        assert!(slot.lock().unwrap().is_none());
    }
}
