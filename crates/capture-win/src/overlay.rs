use std::sync::{Arc, Mutex, Once, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BeginPaint, BitBlt, COLORONCOLOR,
    CreateCompatibleBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen,
    CreateSolidBrush, DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, DT_WORDBREAK, DeleteDC, DeleteObject, DrawTextW, Ellipse, EndPaint, FillRect,
    GdiFlush, GetDC, HBITMAP, HDC, HFONT, HGDIOBJ, HPEN, InvalidateRect, LineTo, MoveToEx,
    PAINTSTRUCT, PS_DASH, PS_NULL, PS_SOLID, Polygon, Polyline, ReleaseDC, RoundRect, SRCCOPY,
    SelectObject, SetBkMode, SetStretchBltMode, SetTextColor, StretchBlt, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN,
    VK_ESCAPE, VK_F3, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, GWLP_USERDATA, GetCursorPos, GetMessageW,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, IDC_CROSS, KillTimer, LoadCursorW,
    MSG, PostMessageW, PostQuitMessage, RegisterClassW, SW_SHOW, SendMessageW, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, ShowWindow, TranslateMessage, WM_CHAR, WM_CLOSE, WM_CREATE,
    WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFONT, WM_TIMER,
    WNDCLASSW, WS_BORDER, WS_CHILD, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCWSTR, w};

use crate::annotate::{Annotation, AnnotationStack};
use crate::window_snap::{WindowRect, enumerate_snap_windows, find_window_at_in};
use crate::{CapturedImage, ScreenRect, capture_virtual_screen, clipboard, ensure_per_monitor_dpi_aware};

static REGISTER_OVERLAY_CLASS: Once = Once::new();
const OVERLAY_CLASS_NAME: PCWSTR = w!("DangbeiCaptureOverlayWindow");
const TIMER_LASER_DECAY: usize = 201;
const TIMER_INLINE_POLL: usize = 202;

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
    ScrollCapture,
    RecordGif,
    SavePng,
    Cancel,
}

/// One OCR text line returned by the in-place overlay OCR callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayTextLine {
    pub text: String,
    /// Bounding box `[x, y, width, height]` in cropped-selection pixel coordinates.
    pub bbox: [i32; 4],
}

/// Optional callbacks enabling WeChat-style in-place OCR text selection and in-place
/// position-aligned translation directly inside the frozen screenshot overlay.
#[derive(Clone, Default)]
pub struct OverlayCallbacks {
    pub on_ocr: Option<
        Arc<dyn Fn(&CapturedImage) -> std::result::Result<Vec<OverlayTextLine>, String> + Send + Sync>,
    >,
    pub on_translate: Option<
        Arc<dyn Fn(&[String]) -> std::result::Result<Vec<String>, String> + Send + Sync>,
    >,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineMode {
    None,
    OcrLoading,
    OcrReady,
    TranslateLoading,
    TranslateReady,
}

#[derive(Debug, Clone)]
struct InlineTextBlock {
    /// Bounding box in overlay-local coordinates.
    rect: ScreenRect,
    source_text: String,
    translated_text: Option<String>,
    selected: bool,
    bg_color: [u8; 3],
    fg_color: [u8; 3],
}

enum InlineWorkerMsg {
    OcrDone(std::result::Result<Vec<OverlayTextLine>, String>),
    TranslateDone(std::result::Result<Vec<(OverlayTextLine, String)>, String>),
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
    Eraser,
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
    Erasing,
    SelectingText {
        start_x: i32,
        start_y: i32,
        cur_x: i32,
        cur_y: i32,
    },
}

struct ToolbarButton {
    id: ToolbarBtnId,
    label: &'static str,
    rect: RECT,
    row: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarBtnId {
    Separator,
    Tool(ToolMode),
    MoreToolsToggle,
    Color(usize),
    Stroke(u32),
    MultiToggle,
    Undo,
    Redo,
    DeleteAnn,
    Pin,
    ScrollCapture,
    RecordGif,
    Ocr,
    Translate,
    InlineCopySelected,
    InlineCopyAll,
    InlineToggleOriginal,
    InlineExit,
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
    text_edit_hwnd: Option<HWND>,
    text_edit_pos: Option<(i32, i32)>,
    freehand_pts: Vec<(i32, i32)>,
    preview_ann: Option<Annotation>,
    next_step_badge: u32,
    laser_trail: Vec<(i32, i32, Instant)>,
    cursor_local: POINT,
    created_at: Instant,
    dpi_scale: f32,
    more_tools_open: bool,
    hovered_btn: Option<ToolbarBtnId>,
    callbacks: OverlayCallbacks,
    inline_mode: InlineMode,
    inline_lines: Vec<InlineTextBlock>,
    inline_show_original: bool,
    inline_status: Option<String>,
    inline_rx: Option<mpsc::Receiver<InlineWorkerMsg>>,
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

fn sample_block_colors(img: &CapturedImage, rect: ScreenRect) -> ([u8; 3], [u8; 3]) {
    let w = img.width as i32;
    let h = img.height as i32;
    let l = rect.left.clamp(0, (w - 1).max(0));
    let r = rect.right.clamp(0, (w - 1).max(0));
    let t = rect.top.clamp(0, (h - 1).max(0));
    let b = rect.bottom.clamp(0, (h - 1).max(0));

    let mut sum_r = 0u64;
    let mut sum_g = 0u64;
    let mut sum_b = 0u64;
    let mut cnt = 0u64;

    let step_x = ((r - l) / 8).max(1);
    let mut x = l;
    while x <= r {
        for y in [t.saturating_sub(1), (b + 1).min((h - 1).max(0))] {
            if let Some([pr, pg, pb, _]) = img.pixel_rgba(x as u32, y as u32) {
                sum_r += pr as u64;
                sum_g += pg as u64;
                sum_b += pb as u64;
                cnt += 1;
            }
        }
        x += step_x;
    }
    if cnt == 0 {
        return ([248, 250, 252], [24, 28, 36]);
    }
    let bg = [
        (sum_r / cnt) as u8,
        (sum_g / cnt) as u8,
        (sum_b / cnt) as u8,
    ];
    let luma = 0.299 * bg[0] as f32 + 0.587 * bg[1] as f32 + 0.114 * bg[2] as f32;
    let fg = if luma > 135.0 {
        [24, 28, 36]
    } else {
        [250, 251, 252]
    };
    (bg, fg)
}

impl OverlayState {
    #[cfg(test)]
    fn new(
        captured: CapturedImage,
        snap_windows: Vec<WindowRect>,
        result_slot: Arc<Mutex<Option<OverlayResult>>>,
    ) -> Self {
        Self::new_with_callbacks(captured, snap_windows, result_slot, OverlayCallbacks::default())
    }

    fn new_with_callbacks(
        captured: CapturedImage,
        snap_windows: Vec<WindowRect>,
        result_slot: Arc<Mutex<Option<OverlayResult>>>,
        callbacks: OverlayCallbacks,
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
            text_edit_hwnd: None,
            text_edit_pos: None,
            freehand_pts: Vec::new(),
            preview_ann: None,
            next_step_badge: 1,
            laser_trail: Vec::new(),
            cursor_local: POINT { x: 0, y: 0 },
            created_at: Instant::now(),
            dpi_scale: query_system_dpi_scale(),
            more_tools_open: false,
            hovered_btn: None,
            callbacks,
            inline_mode: InlineMode::None,
            inline_lines: Vec::new(),
            inline_show_original: false,
            inline_status: None,
            inline_rx: None,
            gdi: None,
            result_slot,
        }
    }

    fn sc(&self, logical_px: i32) -> i32 {
        ((logical_px as f32) * self.dpi_scale).round().max(1.0) as i32
    }

    fn clear_inline_state(&mut self) {
        self.inline_mode = InlineMode::None;
        self.inline_lines.clear();
        self.inline_show_original = false;
        self.inline_status = None;
        self.inline_rx = None;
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

    fn open_native_text_edit(&mut self, parent: HWND, x: i32, y: i32) {
        self.commit_active_text();
        let w = self.sc(240);
        let h = self.sc(64);
        let max_w = self.captured.width as i32;
        let max_h = self.captured.height as i32;
        let ex = x.clamp(4, (max_w - w - 4).max(4));
        let ey = y.clamp(4, (max_h - h - 4).max(4));
        let hinst = unsafe { GetModuleHandleW(None) }
            .map(|m| HINSTANCE(m.0))
            .unwrap_or_default();
        if let Ok(edit) = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                w!(""),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_BORDER
                    | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                        (ES_MULTILINE | ES_AUTOVSCROLL | ES_AUTOHSCROLL) as u32,
                    ),
                ex,
                ey,
                w,
                h,
                parent,
                None,
                hinst,
                None,
            )
        } && !edit.is_invalid()
        {
            if let Some(gdi) = &self.gdi
                && !gdi.font.is_invalid()
            {
                unsafe {
                    SendMessageW(
                        edit,
                        WM_SETFONT,
                        WPARAM(gdi.font.0 as usize),
                        LPARAM(1),
                    );
                }
            }
            unsafe {
                let _ = SetFocus(edit);
            }
            self.text_edit_hwnd = Some(edit);
            self.text_edit_pos = Some((ex, ey));
            self.inline_status = Some("输入文字（支持中文输入法）· 点击外部确认，右键取消".to_owned());
        } else {
            self.active_text_input = Some((x, y, String::new()));
        }
    }

    fn cancel_active_text(&mut self) {
        if let Some(edit) = self.text_edit_hwnd.take() {
            unsafe {
                let _ = DestroyWindow(edit);
            }
        }
        self.text_edit_pos = None;
        self.active_text_input = None;
    }

    fn has_active_text(&self) -> bool {
        self.text_edit_hwnd.is_some() || self.active_text_input.is_some()
    }

    fn commit_active_text(&mut self) {
        if let Some(edit) = self.text_edit_hwnd.take() {
            let pos = self.text_edit_pos.take().unwrap_or((0, 0));
            let len = unsafe { GetWindowTextLengthW(edit) };
            let text = if len > 0 {
                let mut buf = vec![0u16; (len as usize) + 1];
                let copied = unsafe { GetWindowTextW(edit, &mut buf) };
                String::from_utf16_lossy(&buf[..copied as usize])
            } else {
                String::new()
            };
            unsafe {
                let _ = DestroyWindow(edit);
            }
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let font_px = ((self.stroke_width * 5).clamp(16, 42) as f32 * self.dpi_scale)
                    .round() as u32;
                self.annotations.push(Annotation::Text {
                    x: pos.0,
                    y: pos.1,
                    font_size: font_px.clamp(16, 64),
                    color: self.active_color(),
                    text: trimmed.replace("\r\n", "\n"),
                });
                self.rebuild_annotated_surface();
            }
        }
        if let Some((x, y, text)) = self.active_text_input.take() {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                let font_px = ((self.stroke_width * 5).clamp(16, 42) as f32 * self.dpi_scale)
                    .round() as u32;
                self.annotations.push(Annotation::Text {
                    x,
                    y,
                    font_size: font_px.clamp(16, 64),
                    color: self.active_color(),
                    text: trimmed.to_owned(),
                });
                self.rebuild_annotated_surface();
            }
        }
    }

    /// Re-rasterize committed annotations into `bright_dc`.
    /// Note: live drag previews are drawn directly via GDI in `paint_overlay` (0ms lag),
    /// so this is ONLY called on mouse-up / undo / redo / delete, and updates only the
    /// active selection region when possible for near-instant commits even on 4K displays.
    fn rebuild_annotated_surface(&mut self) {
        if self.annotations.is_empty() {
            self.annotated_cache = None;
        } else {
            let img = self.annotations.render_onto(&self.captured);
            self.annotated_cache = Some(img);
        }

        if let Some(gdi) = &self.gdi
            && !gdi.bright_bits.is_null()
        {
            let src = self.annotated_cache.as_ref().unwrap_or(&self.captured);
            if src.rgba.len() == gdi.bright_len {
                let w = self.captured.width as usize;
                let h = self.captured.height as usize;
                let has_spotlight = self
                    .annotations
                    .items()
                    .iter()
                    .any(|a| matches!(a, Annotation::Spotlight { .. }));
                let (y_start, y_end, x_start, x_end) = if !has_spotlight
                    && !self.annotations.is_empty()
                    && let Some(sel) = self.selection
                {
                    let norm = sel.normalized();
                    let pad = 48i32;
                    (
                        (norm.top - pad).clamp(0, h as i32) as usize,
                        (norm.bottom + pad).clamp(0, h as i32) as usize,
                        (norm.left - pad).clamp(0, w as i32) as usize,
                        (norm.right + pad).clamp(0, w as i32) as usize,
                    )
                } else {
                    (0, h, 0, w)
                };
                unsafe {
                    let _ = GdiFlush();
                    let dst = std::slice::from_raw_parts_mut(gdi.bright_bits, gdi.bright_len);
                    for y in y_start..y_end {
                        let row_off = y * w * 4;
                        let s_row = &src.rgba[row_off + x_start * 4..row_off + x_end * 4];
                        let d_row = &mut dst[row_off + x_start * 4..row_off + x_end * 4];
                        for (src_px, dst_px) in
                            s_row.chunks_exact(4).zip(d_row.chunks_exact_mut(4))
                        {
                            dst_px[0] = src_px[2];
                            dst_px[1] = src_px[1];
                            dst_px[2] = src_px[0];
                            dst_px[3] = 255;
                        }
                    }
                }
            }
        }
    }

    fn start_inline_ocr(&mut self, hwnd: HWND) -> bool {
        let Some(on_ocr) = self.callbacks.on_ocr.clone() else {
            return false;
        };
        let Some(sel) = self.active_local_rect() else {
            return false;
        };
        let norm = sel.normalized();
        if norm.width() < 4 || norm.height() < 4 {
            return false;
        }
        let screen_sel = self.local_to_screen_rect(norm);
        let Ok(cropped) = self.captured.crop(screen_sel) else {
            return false;
        };

        self.tool = ToolMode::Select;
        self.more_tools_open = false;
        self.inline_mode = InlineMode::OcrLoading;
        self.inline_status = Some("正在原位识别文字…".to_owned());
        self.inline_show_original = false;

        let (tx, rx) = mpsc::channel();
        self.inline_rx = Some(rx);
        unsafe {
            let _ = SetTimer(hwnd, TIMER_INLINE_POLL, 40, None);
        }
        std::thread::spawn(move || {
            let res = on_ocr(&cropped);
            let _ = tx.send(InlineWorkerMsg::OcrDone(res));
        });
        true
    }

    fn start_inline_translate(&mut self, hwnd: HWND) -> bool {
        let (Some(on_ocr), Some(on_translate)) = (
            self.callbacks.on_ocr.clone(),
            self.callbacks.on_translate.clone(),
        ) else {
            return false;
        };
        let Some(sel) = self.active_local_rect() else {
            return false;
        };
        let norm = sel.normalized();
        if norm.width() < 4 || norm.height() < 4 {
            return false;
        }
        let screen_sel = self.local_to_screen_rect(norm);
        let Ok(cropped) = self.captured.crop(screen_sel) else {
            return false;
        };

        // Reuse already-recognized lines if present for this selection
        let cached_lines: Option<Vec<OverlayTextLine>> = if !self.inline_lines.is_empty() {
            Some(
                self.inline_lines
                    .iter()
                    .map(|b| OverlayTextLine {
                        text: b.source_text.clone(),
                        bbox: [
                            b.rect.left - norm.left,
                            b.rect.top - norm.top,
                            b.rect.width(),
                            b.rect.height(),
                        ],
                    })
                    .collect(),
            )
        } else {
            None
        };

        self.tool = ToolMode::Select;
        self.more_tools_open = false;
        self.inline_mode = InlineMode::TranslateLoading;
        self.inline_status = Some("正在原位识别并翻译…".to_owned());
        self.inline_show_original = false;

        let (tx, rx) = mpsc::channel();
        self.inline_rx = Some(rx);
        unsafe {
            let _ = SetTimer(hwnd, TIMER_INLINE_POLL, 40, None);
        }
        std::thread::spawn(move || {
            let lines_res = match cached_lines {
                Some(lines) => Ok(lines),
                None => on_ocr(&cropped),
            };
            let msg = match lines_res {
                Err(e) => InlineWorkerMsg::TranslateDone(Err(e)),
                Ok(lines) if lines.is_empty() => InlineWorkerMsg::TranslateDone(Ok(Vec::new())),
                Ok(lines) => {
                    let texts: Vec<String> = lines.iter().map(|l| l.text.clone()).collect();
                    match on_translate(&texts) {
                        Ok(translated) => {
                            let pairs = lines
                                .into_iter()
                                .enumerate()
                                .map(|(i, l)| {
                                    let t = translated
                                        .get(i)
                                        .cloned()
                                        .unwrap_or_else(|| l.text.clone());
                                    (l, t)
                                })
                                .collect();
                            InlineWorkerMsg::TranslateDone(Ok(pairs))
                        }
                        Err(e) => InlineWorkerMsg::TranslateDone(Err(e)),
                    }
                }
            };
            let _ = tx.send(msg);
        });
        true
    }

    fn poll_inline_worker(&mut self, hwnd: HWND) -> bool {
        let Some(rx) = &self.inline_rx else {
            return false;
        };
        let Ok(msg) = rx.try_recv() else {
            return false;
        };
        self.inline_rx = None;
        unsafe {
            let _ = KillTimer(hwnd, TIMER_INLINE_POLL);
        }
        let sel = self
            .active_local_rect()
            .map(|r| r.normalized())
            .unwrap_or(ScreenRect::new(0, 0, 0, 0));

        match msg {
            InlineWorkerMsg::OcrDone(Ok(lines)) => {
                self.inline_lines = lines
                    .into_iter()
                    .filter(|l| !l.text.trim().is_empty())
                    .map(|l| {
                        let r = ScreenRect::from_xywh(
                            sel.left + l.bbox[0].max(0),
                            sel.top + l.bbox[1].max(0),
                            l.bbox[2].max(16),
                            l.bbox[3].max(16),
                        );
                        let (bg_color, fg_color) = sample_block_colors(&self.captured, r);
                        InlineTextBlock {
                            rect: r,
                            source_text: l.text,
                            translated_text: None,
                            selected: false,
                            bg_color,
                            fg_color,
                        }
                    })
                    .collect();
                self.inline_mode = InlineMode::OcrReady;
                if self.inline_lines.is_empty() {
                    self.inline_status = Some("未在选区内检测到文字".to_owned());
                } else {
                    self.inline_status = Some(format!(
                        "识别到 {} 行 · 点击或拖框选字，Ctrl+C 复制",
                        self.inline_lines.len()
                    ));
                }
            }
            InlineWorkerMsg::OcrDone(Err(e)) => {
                self.inline_mode = InlineMode::None;
                self.inline_status = Some(format!("OCR 失败: {e}"));
            }
            InlineWorkerMsg::TranslateDone(Ok(pairs)) => {
                self.inline_lines = pairs
                    .into_iter()
                    .filter(|(l, _)| !l.text.trim().is_empty())
                    .map(|(l, tr)| {
                        let r = ScreenRect::from_xywh(
                            sel.left + l.bbox[0].max(0),
                            sel.top + l.bbox[1].max(0),
                            l.bbox[2].max(16),
                            l.bbox[3].max(16),
                        );
                        let (bg_color, fg_color) = sample_block_colors(&self.captured, r);
                        InlineTextBlock {
                            rect: r,
                            source_text: l.text,
                            translated_text: Some(tr),
                            selected: false,
                            bg_color,
                            fg_color,
                        }
                    })
                    .collect();
                self.inline_mode = InlineMode::TranslateReady;
                self.inline_show_original = false;
                if self.inline_lines.is_empty() {
                    self.inline_status = Some("未检测到可翻译的文字".to_owned());
                } else {
                    self.inline_status = Some(format!(
                        "✓ 原位翻译完成 ({} 行) · 可直接贴图/保存/对照原文",
                        self.inline_lines.len()
                    ));
                }
            }
            InlineWorkerMsg::TranslateDone(Err(e)) => {
                self.inline_mode = InlineMode::None;
                self.inline_status = Some(format!("翻译失败: {e}"));
            }
        }
        true
    }

    fn copy_inline_text(&mut self, copy_all: bool, translated: bool) {
        if self.inline_lines.is_empty() {
            return;
        }
        let any_selected = self.inline_lines.iter().any(|b| b.selected);
        let use_all = copy_all || !any_selected;
        let mut picked = Vec::new();
        for b in &self.inline_lines {
            if use_all || b.selected {
                let txt = if translated {
                    b.translated_text
                        .as_deref()
                        .unwrap_or(b.source_text.as_str())
                } else {
                    b.source_text.as_str()
                };
                if !txt.trim().is_empty() {
                    picked.push(txt.trim());
                }
            }
        }
        if !picked.is_empty() {
            let joined = picked.join("\n");
            let _ = clipboard::copy_text(&joined);
            self.inline_status = Some(format!(
                "✓ 已复制 {} 行{}",
                picked.len(),
                if translated { "译文" } else { "文字" }
            ));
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

        if let Ok(mut cropped) = base.crop(screen_sel) {
            // If user is viewing WeChat-style in-place translation, burn translated text
            // directly into the exported image so Copy / Save / Pin includes the translation!
            if self.inline_mode == InlineMode::TranslateReady
                && !self.inline_show_original
                && !self.inline_lines.is_empty()
                && matches!(
                    action,
                    OverlayAction::Copy | OverlayAction::Pin | OverlayAction::SavePng
                )
            {
                if let Ok(rendered) =
                    render_inline_translations_onto_image(&cropped, norm, &self.inline_lines)
                {
                    cropped = rendered;
                }
            }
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
        let sep_w = self.sc(9);
        let row1: &[(ToolbarBtnId, &str, i32)] = &[
            (ToolbarBtnId::Tool(ToolMode::Rect), "矩形", self.sc(44)),
            (ToolbarBtnId::Tool(ToolMode::Ellipse), "椭圆", self.sc(44)),
            (ToolbarBtnId::Tool(ToolMode::Arrow), "箭头", self.sc(44)),
            (ToolbarBtnId::Tool(ToolMode::Freehand), "画笔", self.sc(44)),
            (ToolbarBtnId::Tool(ToolMode::Mosaic), "马赛克", self.sc(56)),
            (ToolbarBtnId::Tool(ToolMode::GaussianBlur), "模糊", self.sc(44)),
            (ToolbarBtnId::Tool(ToolMode::Text), "文字", self.sc(44)),
            (ToolbarBtnId::Tool(ToolMode::StepBadge), "序号", self.sc(44)),
            (ToolbarBtnId::Tool(ToolMode::Eraser), "橡皮", self.sc(44)),
            (ToolbarBtnId::MoreToolsToggle, "更多", self.sc(44)),
            (ToolbarBtnId::Separator, "", sep_w),
            (ToolbarBtnId::Undo, "撤销", self.sc(44)),
            (ToolbarBtnId::Redo, "重做", self.sc(44)),
            (ToolbarBtnId::Separator, "", sep_w),
            (ToolbarBtnId::Ocr, "OCR", self.sc(44)),
            (ToolbarBtnId::Translate, "翻译", self.sc(44)),
            (ToolbarBtnId::ScrollCapture, "长截图", self.sc(56)),
            (ToolbarBtnId::RecordGif, "录GIF", self.sc(52)),
            (ToolbarBtnId::Pin, "贴图", self.sc(44)),
            (ToolbarBtnId::Separator, "", sep_w),
            (ToolbarBtnId::Save, "保存", self.sc(44)),
            (ToolbarBtnId::Cancel, "×", self.sc(32)),
            (ToolbarBtnId::Copy, "完成", self.sc(52)),
        ];

        // Row 2 is contextual: only shown when needed (keeps main bar sleek & uncluttered!)
        let mut row2: Vec<(ToolbarBtnId, &str, i32)> = Vec::new();
        if self.more_tools_open {
            row2.extend_from_slice(&[
                (ToolbarBtnId::Tool(ToolMode::Select), "选择", self.sc(46)),
                (ToolbarBtnId::Tool(ToolMode::RoundedRect), "圆角", self.sc(46)),
                (ToolbarBtnId::Tool(ToolMode::CurvedArrow), "曲线", self.sc(46)),
                (ToolbarBtnId::Tool(ToolMode::Highlight), "高亮", self.sc(46)),
                (ToolbarBtnId::Tool(ToolMode::Spotlight), "聚光", self.sc(46)),
                (ToolbarBtnId::Tool(ToolMode::SolidRedact), "遮挡", self.sc(46)),
                (ToolbarBtnId::Tool(ToolMode::Ruler), "标尺", self.sc(46)),
                (ToolbarBtnId::Tool(ToolMode::Laser), "激光", self.sc(46)),
                (ToolbarBtnId::MultiToggle, "多区", self.sc(46)),
            ]);
        } else if self.inline_mode == InlineMode::OcrReady {
            row2.extend_from_slice(&[
                (ToolbarBtnId::InlineCopySelected, "复制所选", self.sc(74)),
                (ToolbarBtnId::InlineCopyAll, "复制全部", self.sc(74)),
                (ToolbarBtnId::Translate, "原位翻译", self.sc(74)),
                (ToolbarBtnId::InlineExit, "退出选字", self.sc(74)),
            ]);
        } else if self.inline_mode == InlineMode::TranslateReady {
            let toggle_lbl = if self.inline_show_original {
                "显示译文"
            } else {
                "对照原文"
            };
            row2.extend_from_slice(&[
                (ToolbarBtnId::InlineToggleOriginal, toggle_lbl, self.sc(74)),
                (ToolbarBtnId::InlineCopyAll, "复制译文", self.sc(74)),
                (ToolbarBtnId::Pin, "贴图译文", self.sc(74)),
                (ToolbarBtnId::InlineExit, "退出翻译", self.sc(74)),
            ]);
        } else if self.tool != ToolMode::Select || self.selected_ann.is_some() {
            let swatch_w = self.sc(24);
            for ci in 0..PALETTE_COLORS.len() {
                row2.push((ToolbarBtnId::Color(ci), "", swatch_w));
            }
            row2.push((ToolbarBtnId::Separator, "", sep_w));
            row2.push((ToolbarBtnId::Stroke(2), "细", self.sc(32)));
            row2.push((ToolbarBtnId::Stroke(4), "中", self.sc(32)));
            row2.push((ToolbarBtnId::Stroke(7), "粗", self.sc(32)));
            if self.selected_ann.is_some() {
                row2.push((ToolbarBtnId::Separator, "", sep_w));
                row2.push((ToolbarBtnId::DeleteAnn, "删除", self.sc(48)));
            }
        }

        let bar_h = self.sc(38);
        let row_gap = self.sc(6);
        let gap = self.sc(4);
        let pad_x = self.sc(8);
        let pad_y = self.sc(4);
        let margin = self.sc(8);
        let max_w = self.captured.width as i32;
        let max_h = self.captured.height as i32;

        let row1_w: i32 = row1.iter().map(|s| s.2 + gap).sum::<i32>() + pad_x * 2;
        let eff_w = row1_w.min((max_w - margin * 2).max(160));
        let mut x0 = (sel.right - eff_w).max(margin);
        if x0 + eff_w > max_w - margin {
            x0 = (max_w - eff_w - margin).max(margin);
        }

        let has_row2 = !row2.is_empty();
        let total_bar_h = if has_row2 {
            bar_h * 2 + row_gap + pad_y * 2
        } else {
            bar_h + pad_y * 2
        };
        let mut y0 = sel.bottom + self.sc(10);
        if y0 + total_bar_h > max_h - margin {
            y0 = (sel.top - total_bar_h - self.sc(10)).max(margin);
        }

        let mut btns = Vec::with_capacity(row1.len() + row2.len());

        // Layout Row 1
        let mut cy = y0;
        let mut cx = x0 + pad_x;
        for &(id, label, w) in row1 {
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
                row: 0,
            });
            cx += w + gap;
        }

        // Layout Row 2 (contextual sub-bar aligned with Row 1 left/right)
        if has_row2 {
            cy += bar_h + row_gap;
            let r2_w: i32 = row2.iter().map(|s| s.2 + gap).sum::<i32>() + pad_x * 2;
            let r2_eff = r2_w.min((max_w - margin * 2).max(120));
            let mut r2_x0 = x0;
            if r2_x0 + r2_eff > max_w - margin {
                r2_x0 = (max_w - r2_eff - margin).max(margin);
            }
            let mut cx2 = r2_x0 + pad_x;
            for &(id, label, w) in &row2 {
                if cx2 + w + gap > r2_x0 + r2_eff && cx2 > r2_x0 + pad_x {
                    cx2 = r2_x0 + pad_x;
                    cy += bar_h;
                }
                let r_right = (cx2 + w).min(max_w - margin);
                let r_bottom = (cy + bar_h - pad_y).min(max_h - margin);
                let r_top = (cy + pad_y).min(r_bottom);
                btns.push(ToolbarButton {
                    id,
                    label,
                    rect: RECT {
                        left: cx2,
                        top: r_top,
                        right: r_right,
                        bottom: r_bottom,
                    },
                    row: 1,
                });
                cx2 += w + gap;
            }
        }
        btns
    }
}

/// Burn WeChat-style in-place translation blocks directly into the cropped RGBA image
/// so Pin / Save / Copy exports carry the translated overlay.
fn render_inline_translations_onto_image(
    cropped: &CapturedImage,
    sel_local: ScreenRect,
    blocks: &[InlineTextBlock],
) -> Result<CapturedImage> {
    let w = cropped.width as i32;
    let h = cropped.height as i32;
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        anyhow::bail!("CreateCompatibleDC failed");
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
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
    let hbm = unsafe { CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }?;
    if hbm.is_invalid() || bits.is_null() {
        unsafe {
            let _ = DeleteDC(dc);
        }
        anyhow::bail!("CreateDIBSection failed");
    }
    let byte_len = (w as usize) * (h as usize) * 4;
    let prev = unsafe { SelectObject(dc, HGDIOBJ(hbm.0)) };
    unsafe {
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, byte_len);
        for (s, d) in cropped.rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 255;
        }
        draw_inline_translation_blocks(dc, blocks, -sel_local.left, -sel_local.top);
        let _ = GdiFlush();
        let src_bgra = std::slice::from_raw_parts(bits as *const u8, byte_len);
        let mut out_rgba = vec![0u8; byte_len];
        for (s, d) in src_bgra.chunks_exact(4).zip(out_rgba.chunks_exact_mut(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 255;
        }
        SelectObject(dc, prev);
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        let _ = DeleteDC(dc);
        CapturedImage::new(
            cropped.width,
            cropped.height,
            cropped.origin_x,
            cropped.origin_y,
            out_rgba,
        )
    }
}

unsafe fn draw_inline_translation_blocks(
    hdc: HDC,
    blocks: &[InlineTextBlock],
    offset_x: i32,
    offset_y: i32,
) {
    let no_pen = unsafe { CreatePen(PS_NULL, 0, COLORREF(0)) };
    // Sort indices top-to-bottom so we can prevent vertical overlap when translations wrap.
    let mut order: Vec<usize> = (0..blocks.len()).collect();
    order.sort_by_key(|&i| (blocks[i].rect.top, blocks[i].rect.left));
    let mut placed: Vec<RECT> = Vec::with_capacity(blocks.len());

    for idx in order {
        let b = &blocks[idx];
        let Some(ref tr) = b.translated_text else {
            continue;
        };
        if tr.trim().is_empty() {
            continue;
        }
        let orig_l = b.rect.left + offset_x - 2;
        let mut t = b.rect.top + offset_y - 2;
        let orig_r = b.rect.right + offset_x + 2;
        let orig_h = (b.rect.bottom - b.rect.top + 4).max(18);
        let orig_w = (orig_r - orig_l).max(36);

        // Pick largest readable font that fits comfortably (shrink down to 12px if needed)
        let mut wide: Vec<u16> = tr.encode_utf16().collect();
        let start_px = ((orig_h as f32 * 0.72).round() as i32).clamp(13, 30);
        let mut chosen_font = HFONT::default();
        let mut calc_w = orig_w;
        let mut calc_h = orig_h;
        let mut use_wrap = false;

        for px in (12..=start_px).rev() {
            let f = unsafe {
                CreateFontW(
                    -px,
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
            let prev_f = if !f.is_invalid() {
                unsafe { SelectObject(hdc, HGDIOBJ(f.0)) }
            } else {
                HGDIOBJ::default()
            };
            let mut single_rc = RECT {
                left: 0,
                top: 0,
                right: orig_w,
                bottom: 0,
            };
            unsafe {
                DrawTextW(
                    hdc,
                    &mut wide,
                    &mut single_rc,
                    DT_CALCRECT | DT_LEFT | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
            if single_rc.right <= orig_w + 16 {
                calc_w = orig_w.max(single_rc.right + 8);
                calc_h = orig_h.max(single_rc.bottom + 4);
                use_wrap = false;
                if !prev_f.is_invalid() {
                    unsafe { SelectObject(hdc, prev_f) };
                }
                chosen_font = f;
                break;
            }
            // Try wrapped text at slightly wider width
            let wrap_w = (orig_w as f32 * 1.15).round() as i32;
            let mut wrap_rc = RECT {
                left: 0,
                top: 0,
                right: wrap_w.max(60),
                bottom: 0,
            };
            unsafe {
                DrawTextW(
                    hdc,
                    &mut wide,
                    &mut wrap_rc,
                    DT_CALCRECT | DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
                );
            }
            if !prev_f.is_invalid() {
                unsafe { SelectObject(hdc, prev_f) };
            }
            if wrap_rc.bottom <= orig_h + px || px == 12 {
                calc_w = orig_w.max(wrap_rc.right + 8);
                calc_h = orig_h.max(wrap_rc.bottom + 6);
                use_wrap = true;
                chosen_font = f;
                break;
            }
            if !f.is_invalid() {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(f.0));
                }
            }
        }

        // Prevent vertical overlap with previously placed translated blocks sharing horizontal span
        let l = orig_l;
        let r = l + calc_w;
        for prev in &placed {
            let horiz_overlap = l < prev.right && r > prev.left;
            if horiz_overlap && t < prev.bottom + 2 && t + calc_h > prev.top {
                t = prev.bottom + 2;
            }
        }
        let bt = t + calc_h;
        placed.push(RECT {
            left: l,
            top: t,
            right: r,
            bottom: bt,
        });

        let bg_col = COLORREF(
            (b.bg_color[0] as u32) | ((b.bg_color[1] as u32) << 8) | ((b.bg_color[2] as u32) << 16),
        );
        let fg_col = COLORREF(
            (b.fg_color[0] as u32) | ((b.fg_color[1] as u32) << 8) | ((b.fg_color[2] as u32) << 16),
        );

        unsafe {
            let br = CreateSolidBrush(bg_col);
            let pp = SelectObject(hdc, HGDIOBJ(no_pen.0));
            let pb = SelectObject(hdc, HGDIOBJ(br.0));
            let _ = RoundRect(hdc, l, t, r, bt, 6, 6);
            SelectObject(hdc, pb);
            SelectObject(hdc, pp);
            let _ = DeleteObject(HGDIOBJ(br.0));

            let prev_f = if !chosen_font.is_invalid() {
                SelectObject(hdc, HGDIOBJ(chosen_font.0))
            } else {
                HGDIOBJ::default()
            };
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, fg_col);
            let mut text_rc = RECT {
                left: l + 4,
                top: t + 2,
                right: r - 4,
                bottom: bt - 2,
            };
            let flags = if use_wrap {
                DT_LEFT | DT_WORDBREAK | DT_NOPREFIX
            } else {
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX
            };
            DrawTextW(hdc, &mut wide, &mut text_rc, flags);
            if !prev_f.is_invalid() {
                SelectObject(hdc, prev_f);
            }
            if !chosen_font.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(chosen_font.0));
            }
        }
    }
    unsafe {
        let _ = DeleteObject(HGDIOBJ(no_pen.0));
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
    run_selection_overlay_with_callbacks(auto_snap_windows, OverlayCallbacks::default())
}

/// Capture the virtual screen and open the interactive native selection overlay with
/// optional in-place OCR / translation callbacks (WeChat-style frozen overlay experience).
pub fn run_selection_overlay_with_callbacks(
    auto_snap_windows: bool,
    callbacks: OverlayCallbacks,
) -> Result<Option<OverlayResult>> {
    ensure_per_monitor_dpi_aware();
    let captured = capture_virtual_screen()?;
    run_selection_overlay_with_capture_and_callbacks(captured, auto_snap_windows, callbacks)
}

/// Open the interactive native selection overlay over a pre-captured `CapturedImage`.
pub fn run_selection_overlay_with_capture(
    captured: CapturedImage,
    auto_snap_windows: bool,
) -> Result<Option<OverlayResult>> {
    run_selection_overlay_with_capture_and_callbacks(
        captured,
        auto_snap_windows,
        OverlayCallbacks::default(),
    )
}

/// Open the interactive native selection overlay over a pre-captured `CapturedImage`
/// with optional in-place OCR / translation callbacks.
pub fn run_selection_overlay_with_capture_and_callbacks(
    captured: CapturedImage,
    auto_snap_windows: bool,
    callbacks: OverlayCallbacks,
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
    let state = Box::new(OverlayState::new_with_callbacks(
        captured,
        snap_windows,
        Arc::clone(&result_slot),
        callbacks,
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
        ToolMode::Select
        | ToolMode::Text
        | ToolMode::Eraser
        | ToolMode::Ruler
        | ToolMode::Laser => None,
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
            } else if wparam.0 == TIMER_INLINE_POLL
                && let Some(state) = unsafe { get_overlay_state(hwnd) }
                && state.poll_inline_worker(hwnd)
            {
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
                            if btn.id == ToolbarBtnId::Separator {
                                return LRESULT(0);
                            }
                            state.commit_active_text();
                            match btn.id {
                                ToolbarBtnId::Separator => return LRESULT(0),
                                ToolbarBtnId::Tool(t) => {
                                    state.tool = if state.tool == t { ToolMode::Select } else { t };
                                    state.more_tools_open = false;
                                    if state.tool != ToolMode::Select {
                                        state.selected_ann = None;
                                        if state.inline_mode == InlineMode::OcrReady {
                                            state.clear_inline_state();
                                        }
                                    }
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::MoreToolsToggle => {
                                    state.more_tools_open = !state.more_tools_open;
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Color(ci) => {
                                    state.active_color_idx = ci;
                                    if let Some(idx) = state.selected_ann {
                                        let col = state.active_color();
                                        if state.annotations.update_item_style(idx, Some(col), None)
                                        {
                                            state.rebuild_annotated_surface();
                                        }
                                    }
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Stroke(sw) => {
                                    state.stroke_width = sw;
                                    if let Some(idx) = state.selected_ann {
                                        if state.annotations.update_item_style(idx, None, Some(sw))
                                        {
                                            state.rebuild_annotated_surface();
                                        }
                                    }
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
                                ToolbarBtnId::ScrollCapture => {
                                    if state.finalize_action(OverlayAction::ScrollCapture) {
                                        unsafe {
                                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                                        }
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::RecordGif => {
                                    if state.finalize_action(OverlayAction::RecordGif) {
                                        unsafe {
                                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                                        }
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Ocr => {
                                    if state.start_inline_ocr(hwnd) {
                                        unsafe {
                                            let _ = InvalidateRect(hwnd, None, false);
                                        }
                                    } else if state.finalize_action(OverlayAction::Ocr) {
                                        unsafe {
                                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                                        }
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::Translate => {
                                    if state.start_inline_translate(hwnd) {
                                        unsafe {
                                            let _ = InvalidateRect(hwnd, None, false);
                                        }
                                    } else if state.finalize_action(OverlayAction::Translate) {
                                        unsafe {
                                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                                        }
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::InlineCopySelected => {
                                    state.copy_inline_text(false, false);
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::InlineCopyAll => {
                                    let is_tr = state.inline_mode == InlineMode::TranslateReady;
                                    state.copy_inline_text(true, is_tr);
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::InlineToggleOriginal => {
                                    state.inline_show_original = !state.inline_show_original;
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return LRESULT(0);
                                }
                                ToolbarBtnId::InlineExit => {
                                    state.clear_inline_state();
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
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
                    // In-place OCR text selection mode: click a text block or drag marquee inside selection
                    if state.inline_mode == InlineMode::OcrReady && sel.contains(pt.x, pt.y) {
                        state.drag = DragState::SelectingText {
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
                    // A4: Multi-Region mode (toggle or hold Ctrl outside selection)
                    if (state.multi_region_mode || ctrl_down) && !sel.contains(pt.x, pt.y) {
                        state.clear_inline_state();
                        if sel.width() >= 2 && sel.height() >= 2 {
                            state.extra_selections.push(sel);
                        }
                        state.selection = Some(ScreenRect::new(pt.x, pt.y, pt.x, pt.y));
                        state.drag = DragState::Selecting {
                            start_x: pt.x,
                            start_y: pt.y,
                        };
                    } else if state.tool == ToolMode::Text && sel.contains(pt.x, pt.y) {
                        state.open_native_text_edit(hwnd, pt.x, pt.y);
                        state.drag = DragState::None;
                    } else if state.tool == ToolMode::Eraser && sel.contains(pt.x, pt.y) {
                        let tol = (state.stroke_width as i32 * 3).max(12);
                        if let Some(idx) = state.annotations.hit_test_with_tolerance(pt.x, pt.y, tol)
                        {
                            state.annotations.remove_item(idx);
                            state.selected_ann = None;
                            state.rebuild_annotated_surface();
                        }
                        state.drag = DragState::Erasing;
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
                        state.clear_inline_state();
                        state.drag = DragState::Resizing { handle, orig: sel };
                    } else if sel.contains(pt.x, pt.y) {
                        state.selected_ann = None;
                        state.clear_inline_state();
                        state.drag = DragState::Moving {
                            offset_x: pt.x - sel.left,
                            offset_y: pt.y - sel.top,
                            width: sel.width(),
                            height: sel.height(),
                        };
                    } else {
                        state.selected_ann = None;
                        state.clear_inline_state();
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
                        if let Some(sel) = state.selection {
                            let mut next_hover = None;
                            for btn in state.toolbar_buttons(sel) {
                                if btn.id != ToolbarBtnId::Separator
                                    && pt.x >= btn.rect.left
                                    && pt.x < btn.rect.right
                                    && pt.y >= btn.rect.top
                                    && pt.y < btn.rect.bottom
                                {
                                    next_hover = Some(btn.id);
                                    break;
                                }
                            }
                            state.hovered_btn = next_hover;
                        } else {
                            state.hovered_btn = None;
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
                            let push_pt = match state.freehand_pts.last() {
                                Some(&(lx, ly)) => (pt.x - lx).abs() + (pt.y - ly).abs() >= 2,
                                None => true,
                            };
                            if push_pt {
                                state.freehand_pts.push((pt.x, pt.y));
                            }
                        }
                        // Zero-lag live preview: DO NOT rebuild the 4K RGBA buffer on mousemove!
                        // `paint_overlay` draws `state.preview_ann` directly via fast Win32 GDI (<0.1ms).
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
                    DragState::Erasing => {
                        let tol = (state.stroke_width as i32 * 3).max(12);
                        if let Some(idx) = state.annotations.hit_test_with_tolerance(pt.x, pt.y, tol)
                        {
                            state.annotations.remove_item(idx);
                            state.selected_ann = None;
                            state.rebuild_annotated_surface();
                        }
                    }
                    DragState::SelectingText {
                        start_x, start_y, ..
                    } => {
                        state.drag = DragState::SelectingText {
                            start_x,
                            start_y,
                            cur_x: pt.x,
                            cur_y: pt.y,
                        };
                        let m = ScreenRect::new(start_x, start_y, pt.x, pt.y).normalized();
                        if m.width() >= 4 || m.height() >= 4 {
                            for b in &mut state.inline_lines {
                                let overlaps = b.rect.left < m.right
                                    && b.rect.right > m.left
                                    && b.rect.top < m.bottom
                                    && b.rect.bottom > m.top;
                                b.selected = overlaps;
                            }
                        }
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
                    DragState::SelectingText { start_x, start_y, .. } => {
                        let dx = (pt.x - start_x).abs();
                        let dy = (pt.y - start_y).abs();
                        if dx < 4 && dy < 4 {
                            // Single click toggles the clicked text block
                            for b in &mut state.inline_lines {
                                if b.rect.contains(pt.x, pt.y) {
                                    b.selected = !b.selected;
                                    break;
                                }
                            }
                        }
                        let sel_cnt = state.inline_lines.iter().filter(|b| b.selected).count();
                        if sel_cnt > 0 {
                            state.inline_status = Some(format!(
                                "已选中 {sel_cnt} 行 · 按 Ctrl+C 或点「复制所选」复制"
                            ));
                        }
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
            if let Some(state) = unsafe { get_overlay_state(hwnd) } {
                let pt = lparam_point(lparam);
                if state.inline_mode == InlineMode::OcrReady {
                    // Double-click in OCR mode selects the clicked paragraph (adjacent lines)
                    if let Some(hit) = state
                        .inline_lines
                        .iter()
                        .find(|b| b.rect.contains(pt.x, pt.y))
                        .cloned()
                    {
                        let para_gap = (hit.rect.height() * 2).max(36);
                        let mut min_y = hit.rect.top - para_gap;
                        let mut max_y = hit.rect.bottom + para_gap;
                        for b in &mut state.inline_lines {
                            if b.rect.top <= max_y && b.rect.bottom >= min_y {
                                b.selected = true;
                                min_y = min_y.min(b.rect.top - para_gap);
                                max_y = max_y.max(b.rect.bottom + para_gap);
                            }
                        }
                        let cnt = state.inline_lines.iter().filter(|b| b.selected).count();
                        state.inline_status = Some(format!("已选中整段 ({cnt} 行) · Ctrl+C 复制"));
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                } else if state.tool == ToolMode::Select
                    && state.inline_mode == InlineMode::None
                    && state.selected_ann.is_none()
                    && !state.has_active_text()
                    && state.selection.is_some_and(|s| s.contains(pt.x, pt.y))
                    && state.finalize_action(OverlayAction::Copy)
                {
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => LRESULT(0),
        WM_RBUTTONUP => {
            // Layered right-click backout (Snipaste / WeChat style): never destroy work by accident!
            if let Some(state) = unsafe { get_overlay_state(hwnd) } {
                if state.has_active_text() {
                    state.cancel_active_text();
                } else if state.inline_mode != InlineMode::None {
                    state.clear_inline_state();
                } else if state.tool != ToolMode::Select {
                    state.tool = ToolMode::Select;
                    state.more_tools_open = false;
                } else if state.selection.is_some() {
                    state.selection = None;
                    state.extra_selections.clear();
                    state.annotations.clear();
                    state.selected_ann = None;
                    state.rebuild_annotated_surface();
                } else {
                    let _ = state.finalize_action(OverlayAction::Cancel);
                    unsafe {
                        let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    return LRESULT(0);
                }
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            if let Some(state) = unsafe { get_overlay_state(hwnd) }
                && state.tool != ToolMode::Select
            {
                let delta = ((wparam.0 >> 16) as u16) as i16;
                if delta > 0 {
                    state.stroke_width = (state.stroke_width + 1).min(16);
                } else if delta < 0 {
                    state.stroke_width = state.stroke_width.saturating_sub(1).max(1);
                }
                state.inline_status = Some(format!("粗细: {} px", state.stroke_width));
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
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
                let shift = (unsafe { GetKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000) != 0;

                if state.has_active_text() {
                    if vk == VK_ESCAPE.0 {
                        state.cancel_active_text();
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return LRESULT(0);
                    }
                    if vk == VK_RETURN.0 && (ctrl || state.text_edit_hwnd.is_none()) {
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
                    if state.start_inline_ocr(hwnd) {
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    } else if state.finalize_action(OverlayAction::Ocr) {
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                    return LRESULT(0);
                }
                if vk == b'T' as u16 {
                    if state.start_inline_translate(hwnd) {
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    } else if state.finalize_action(OverlayAction::Translate) {
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                    return LRESULT(0);
                }
                if ctrl && vk == b'C' as u16 {
                    if state.inline_mode == InlineMode::OcrReady {
                        state.copy_inline_text(false, false);
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return LRESULT(0);
                    }
                    if state.inline_mode == InlineMode::TranslateReady {
                        state.copy_inline_text(true, true);
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return LRESULT(0);
                    }
                    if state.finalize_action(OverlayAction::Copy) {
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                    return LRESULT(0);
                }
                if ctrl && vk == b'S' as u16 {
                    if state.finalize_action(OverlayAction::SavePng) {
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                    return LRESULT(0);
                }
                if ctrl && vk == b'A' as u16 {
                    if state.inline_mode == InlineMode::OcrReady {
                        for b in &mut state.inline_lines {
                            b.selected = true;
                        }
                        state.inline_status = Some(format!(
                            "已全选 {} 行 · 按 Ctrl+C 复制",
                            state.inline_lines.len()
                        ));
                    } else {
                        state.selection = Some(ScreenRect::new(
                            0,
                            0,
                            state.captured.width as i32,
                            state.captured.height as i32,
                        ));
                    }
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }
                // Arrow keys: 1px nudge selection (or selected annotation), Ctrl+Arrow expand, Shift+Arrow shrink
                if matches!(vk, x if x == VK_LEFT.0 || x == VK_RIGHT.0 || x == VK_UP.0 || x == VK_DOWN.0) {
                    let dx = if vk == VK_LEFT.0 {
                        -1
                    } else if vk == VK_RIGHT.0 {
                        1
                    } else {
                        0
                    };
                    let dy = if vk == VK_UP.0 {
                        -1
                    } else if vk == VK_DOWN.0 {
                        1
                    } else {
                        0
                    };
                    if let Some(idx) = state.selected_ann {
                        state.annotations.move_item(idx, dx, dy);
                        state.rebuild_annotated_surface();
                    } else if let Some(mut sel) = state.selection {
                        let max_w = state.captured.width as i32;
                        let max_h = state.captured.height as i32;
                        if ctrl {
                            if dx < 0 {
                                sel.left = (sel.left - 1).max(0);
                            } else if dx > 0 {
                                sel.right = (sel.right + 1).min(max_w);
                            }
                            if dy < 0 {
                                sel.top = (sel.top - 1).max(0);
                            } else if dy > 0 {
                                sel.bottom = (sel.bottom + 1).min(max_h);
                            }
                        } else if shift {
                            if dx < 0 && sel.width() > 4 {
                                sel.right -= 1;
                            } else if dx > 0 && sel.width() > 4 {
                                sel.left += 1;
                            }
                            if dy < 0 && sel.height() > 4 {
                                sel.bottom -= 1;
                            } else if dy > 0 && sel.height() > 4 {
                                sel.top += 1;
                            }
                        } else {
                            let w = sel.width();
                            let h = sel.height();
                            let nl = (sel.left + dx).clamp(0, (max_w - w).max(0));
                            let nt = (sel.top + dy).clamp(0, (max_h - h).max(0));
                            sel = ScreenRect::from_xywh(nl, nt, w, h);
                        }
                        state.selection = Some(sel);
                    }
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }
                if vk == b'C' as u16 && !ctrl {
                    if let Some(px) = state.captured.pixel_rgba(
                        state.cursor_local.x.max(0) as u32,
                        state.cursor_local.y.max(0) as u32,
                    ) {
                        let hex = format_pixel_hex(px);
                        let _ = clipboard::copy_text(&hex);
                        state.inline_status = Some(format!("✓ 已复制色值 {hex}"));
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                    return LRESULT(0);
                }
                if ctrl && shift && vk == b'Z' as u16 {
                    state.annotations.redo();
                    state.selected_ann = None;
                    state.rebuild_annotated_surface();
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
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
                    x if x == b'E' as u16 => Some(ToolMode::Eraser),
                    x if x == b'X' as u16 => Some(ToolMode::Text),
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
                let _ = KillTimer(hwnd, TIMER_INLINE_POLL);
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

                // Zero-lag GDI live preview of the stroke/shape currently being dragged (<0.1ms!)
                if let Some(ref preview) = state.preview_ann {
                    draw_preview_annotation_gdi(back, preview);
                }

                // WeChat-style In-Place OCR selectable boxes OR In-Place Translation overlay
                if state.inline_mode == InlineMode::OcrReady {
                    let null_b = windows::Win32::Graphics::Gdi::GetStockObject(
                        windows::Win32::Graphics::Gdi::NULL_BRUSH,
                    );
                    for blk in &state.inline_lines {
                        let (pen_col, pen_w) = if blk.selected {
                            (COLORREF(0x00F6823B), state.sc(2).max(2)) // Vibrant M3 Blue #3B82F6
                        } else {
                            (COLORREF(0x00FACC60), 1) // Soft sky outline
                        };
                        let p = CreatePen(PS_SOLID, pen_w, pen_col);
                        let pp = SelectObject(back, HGDIOBJ(p.0));
                        let pb = SelectObject(back, null_b);
                        let _ = RoundRect(
                            back,
                            blk.rect.left - 1,
                            blk.rect.top - 1,
                            blk.rect.right + 1,
                            blk.rect.bottom + 1,
                            4,
                            4,
                        );
                        SelectObject(back, pb);
                        SelectObject(back, pp);
                        let _ = DeleteObject(HGDIOBJ(p.0));

                        if blk.selected {
                            // Subtle corner selection dot indicator
                            let dot = CreateSolidBrush(COLORREF(0x00F6823B));
                            let dr = RECT {
                                left: blk.rect.left - 3,
                                top: blk.rect.top - 3,
                                right: blk.rect.left + 4,
                                bottom: blk.rect.top + 4,
                            };
                            FillRect(back, &dr, dot);
                            let _ = DeleteObject(HGDIOBJ(dot.0));
                        }
                    }
                    if let DragState::SelectingText {
                        start_x,
                        start_y,
                        cur_x,
                        cur_y,
                    } = state.drag
                    {
                        let m = ScreenRect::new(start_x, start_y, cur_x, cur_y).normalized();
                        let mp = CreatePen(PS_DASH, 1, COLORREF(0x00F6823B));
                        let pp = SelectObject(back, HGDIOBJ(mp.0));
                        let pb = SelectObject(back, null_b);
                        let _ = windows::Win32::Graphics::Gdi::Rectangle(
                            back, m.left, m.top, m.right, m.bottom,
                        );
                        SelectObject(back, pb);
                        SelectObject(back, pp);
                        let _ = DeleteObject(HGDIOBJ(mp.0));
                    }
                } else if state.inline_mode == InlineMode::TranslateReady
                    && !state.inline_show_original
                {
                    draw_inline_translation_blocks(back, &state.inline_lines, 0, 0);
                }

                // Selection border (refined M3 bright blue #3B82F6)
                let pen: HPEN = CreatePen(PS_SOLID, 2, COLORREF(0x00F6823B));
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
                    // Refined circular white-filled handles with crisp M3 blue border
                    let h_half = state.sc(5);
                    let h_fill = CreateSolidBrush(COLORREF(0x00FFFFFF));
                    let h_pen = CreatePen(PS_SOLID, state.sc(2).max(2), COLORREF(0x00F6823B));
                    let prev_hp = SelectObject(back, HGDIOBJ(h_pen.0));
                    let prev_hb = SelectObject(back, HGDIOBJ(h_fill.0));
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
                        let _ = Ellipse(
                            back,
                            hx - h_half,
                            hy - h_half,
                            hx + h_half,
                            hy + h_half,
                        );
                    }
                    SelectObject(back, prev_hb);
                    SelectObject(back, prev_hp);
                    let _ = DeleteObject(HGDIOBJ(h_fill.0));
                    let _ = DeleteObject(HGDIOBJ(h_pen.0));

                    // Dimension badge + optional in-place status pill
                    let dim_text = if state.extra_selections.is_empty() {
                        format!("{} × {}", norm.width(), norm.height())
                    } else {
                        format!(
                            "{} × {} (+{})",
                            norm.width(),
                            norm.height(),
                            state.extra_selections.len()
                        )
                    };
                    let badge_h = state.sc(28);
                    let badge_w = state.sc(128);
                    let badge_y = (norm.top - badge_h - state.sc(8)).max(state.sc(6));
                    let badge_rc = RECT {
                        left: norm.left,
                        top: badge_y,
                        right: (norm.left + badge_w).min(w),
                        bottom: badge_y + badge_h,
                    };
                    let no_pen = CreatePen(PS_NULL, 0, COLORREF(0));
                    let pill_border = CreatePen(PS_SOLID, 1, COLORREF(0x00524138));
                    let bg = CreateSolidBrush(COLORREF(0x002B221E)); // Sleek dark slate #1E222B
                    let prev_pen = SelectObject(back, HGDIOBJ(pill_border.0));
                    let prev_br = SelectObject(back, HGDIOBJ(bg.0));
                    let badge_r = state.sc(10);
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
                    draw_label(back, gdi.font, &badge_rc, &dim_text, COLORREF(0x00F1F5F9));

                    if let Some(ref status) = state.inline_status {
                        let st_w = ((status.chars().count() as i32) * state.sc(13) + state.sc(28))
                            .clamp(state.sc(130), (w - badge_rc.right - state.sc(16)).max(state.sc(130)));
                        let st_l = (badge_rc.right + state.sc(8)).min((w - st_w - state.sc(6)).max(4));
                        let st_rc = RECT {
                            left: st_l,
                            top: badge_y,
                            right: (st_l + st_w).min(w - state.sc(4)),
                            bottom: badge_y + badge_h,
                        };
                        let st_bg = CreateSolidBrush(COLORREF(0x004A2A17)); // Deep M3 tonal blue
                        let pp = SelectObject(back, HGDIOBJ(pill_border.0));
                        let pb = SelectObject(back, HGDIOBJ(st_bg.0));
                        let _ = RoundRect(
                            back,
                            st_rc.left,
                            st_rc.top,
                            st_rc.right,
                            st_rc.bottom,
                            badge_r,
                            badge_r,
                        );
                        SelectObject(back, pb);
                        SelectObject(back, pp);
                        let _ = DeleteObject(HGDIOBJ(st_bg.0));
                        draw_label(back, gdi.font, &st_rc, status, COLORREF(0x00FFFFFF));
                    }
                    let _ = DeleteObject(HGDIOBJ(pill_border.0));

                    // Modern Sleek Two-Tier Floating Toolbar (M3 Dark Slate)
                    let btns = state.toolbar_buttons(norm);
                    let btn_r = state.sc(8);
                    let pad_x = state.sc(8);
                    let pad_y = state.sc(5);
                    let bar_r = state.sc(12);

                    // Draw separate sleek floating card containers for Row 0 (main bar) and Row 1 (contextual bar)
                    for target_row in [0u8, 1u8] {
                        let row_btns: Vec<&ToolbarButton> =
                            btns.iter().filter(|b| b.row == target_row).collect();
                        if row_btns.is_empty() {
                            continue;
                        }
                        let min_l = row_btns.iter().map(|b| b.rect.left).min().unwrap();
                        let min_t = row_btns.iter().map(|b| b.rect.top).min().unwrap();
                        let max_r = row_btns.iter().map(|b| b.rect.right).max().unwrap();
                        let max_b = row_btns.iter().map(|b| b.rect.bottom).max().unwrap();

                        // Subtle dark drop shadow
                        let sh_off = state.sc(2);
                        let sh_br = CreateSolidBrush(COLORREF(0x00100D0B));
                        let pp = SelectObject(back, HGDIOBJ(no_pen.0));
                        let pb = SelectObject(back, HGDIOBJ(sh_br.0));
                        let _ = RoundRect(
                            back,
                            min_l - pad_x + sh_off,
                            min_t - pad_y + sh_off,
                            max_r + pad_x + sh_off,
                            max_b + pad_y + sh_off,
                            bar_r,
                            bar_r,
                        );
                        SelectObject(back, pb);
                        SelectObject(back, pp);
                        let _ = DeleteObject(HGDIOBJ(sh_br.0));

                        // Main card body (#1E222B with crisp #384152 1px border)
                        let bar_bg = CreateSolidBrush(COLORREF(0x002B221E));
                        let bar_pen = CreatePen(PS_SOLID, 1, COLORREF(0x00524138));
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
                            ToolbarBtnId::Separator => {
                                let sx = (btn.rect.left + btn.rect.right) / 2;
                                let sp = CreatePen(PS_SOLID, 1, COLORREF(0x00524138));
                                let pp = SelectObject(back, HGDIOBJ(sp.0));
                                let _ = MoveToEx(back, sx, btn.rect.top + state.sc(4), None);
                                let _ = LineTo(back, sx, btn.rect.bottom - state.sc(4));
                                SelectObject(back, pp);
                                let _ = DeleteObject(HGDIOBJ(sp.0));
                            }
                            ToolbarBtnId::Color(ci) => {
                                let c = PALETTE_COLORS[ci];
                                let sw_brush = CreateSolidBrush(rgba_to_colorref(c));
                                let cx = (btn.rect.left + btn.rect.right) / 2;
                                let cy = (btn.rect.top + btn.rect.bottom) / 2;
                                let rad = ((btn.rect.right - btn.rect.left)
                                    .min(btn.rect.bottom - btn.rect.top)
                                    / 2)
                                .saturating_sub(state.sc(2))
                                .max(4);
                                let pp = SelectObject(back, HGDIOBJ(no_pen.0));
                                let pb = SelectObject(back, HGDIOBJ(sw_brush.0));
                                let _ = Ellipse(back, cx - rad, cy - rad, cx + rad, cy + rad);
                                SelectObject(back, pb);
                                SelectObject(back, pp);
                                let _ = DeleteObject(HGDIOBJ(sw_brush.0));
                                if ci == state.active_color_idx {
                                    let pen =
                                        CreatePen(PS_SOLID, state.sc(2).max(2), COLORREF(0x00FFFFFF));
                                    let pp = SelectObject(back, HGDIOBJ(pen.0));
                                    let pb = SelectObject(back, null_brush);
                                    let _ = Ellipse(
                                        back,
                                        cx - rad - 2,
                                        cy - rad - 2,
                                        cx + rad + 2,
                                        cy + rad + 2,
                                    );
                                    SelectObject(back, pb);
                                    SelectObject(back, pp);
                                    let _ = DeleteObject(HGDIOBJ(pen.0));
                                }
                            }
                            _ => {
                                let hovered = state.hovered_btn == Some(btn.id);
                                let active = matches!(btn.id, ToolbarBtnId::Tool(t) if t == state.tool)
                                    || matches!(btn.id, ToolbarBtnId::Stroke(s) if s == state.stroke_width)
                                    || (btn.id == ToolbarBtnId::MultiToggle && state.multi_region_mode)
                                    || (btn.id == ToolbarBtnId::MoreToolsToggle && state.more_tools_open)
                                    || (btn.id == ToolbarBtnId::Ocr
                                        && matches!(
                                            state.inline_mode,
                                            InlineMode::OcrLoading | InlineMode::OcrReady
                                        ))
                                    || (btn.id == ToolbarBtnId::Translate
                                        && matches!(
                                            state.inline_mode,
                                            InlineMode::TranslateLoading | InlineMode::TranslateReady
                                        ));

                                let (btn_col_opt, txt_col) = if active {
                                    (Some(COLORREF(0x00EB6325)), COLORREF(0x00FFFFFF)) // M3 Primary Blue #2563EB
                                } else if matches!(btn.id, ToolbarBtnId::Copy) {
                                    (
                                        Some(if hovered {
                                            COLORREF(0x005EC522)
                                        } else {
                                            COLORREF(0x004AA316) // Emerald Green #16A34A
                                        }),
                                        COLORREF(0x00FFFFFF),
                                    )
                                } else if matches!(btn.id, ToolbarBtnId::Cancel) {
                                    (
                                        Some(if hovered {
                                            COLORREF(0x004444EF)
                                        } else {
                                            COLORREF(0x002626DC) // Crisp Red #DC2626
                                        }),
                                        COLORREF(0x00FFFFFF),
                                    )
                                } else if hovered {
                                    (Some(COLORREF(0x004B3B33)), COLORREF(0x00FFFFFF)) // Soft Slate Hover #333B4B
                                } else {
                                    // Clean borderless toolbar item (sleek, modern, non-blocky!)
                                    (None, COLORREF(0x00E8E2DC))
                                };

                                let mut brc = btn.rect;
                                if let Some(btn_col) = btn_col_opt {
                                    let b_brush = CreateSolidBrush(btn_col);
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
                                }
                                draw_label(back, gdi.font, &mut brc, btn.label, txt_col);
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

        // 3. 4x pixel magnifier near cursor when hovering/selecting (hidden while hovering toolbar or in-place OCR/translate)
        if matches!(
            state.drag,
            DragState::None | DragState::Selecting { .. } | DragState::Resizing { .. }
        ) && state.active_text_input.is_none()
            && state.hovered_btn.is_none()
            && state.inline_mode == InlineMode::None
            && state.tool == ToolMode::Select
        {
            draw_magnifier(back, gdi, state, w, h);
        }

        // 4. Present back buffer
        let _ = BitBlt(hdc, 0, 0, w, h, back, 0, 0, SRCCOPY);
    }
}

/// Zero-lag native Win32 GDI live preview of an annotation currently being dragged (<0.1 ms).
unsafe fn draw_preview_annotation_gdi(hdc: HDC, ann: &Annotation) {
    let null_brush = unsafe {
        windows::Win32::Graphics::Gdi::GetStockObject(
            windows::Win32::Graphics::Gdi::NULL_BRUSH,
        )
    };
    match ann {
        Annotation::Rect {
            x,
            y,
            w,
            h,
            stroke_width,
            color,
        } => unsafe {
            let pen = CreatePen(PS_SOLID, (*stroke_width).max(1) as i32, rgba_to_colorref(*color));
            let pp = SelectObject(hdc, HGDIOBJ(pen.0));
            let pb = SelectObject(hdc, null_brush);
            let _ = windows::Win32::Graphics::Gdi::Rectangle(hdc, *x, *y, *x + *w, *y + *h);
            SelectObject(hdc, pb);
            SelectObject(hdc, pp);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        },
        Annotation::RoundedRect {
            x,
            y,
            w,
            h,
            radius,
            stroke_width,
            color,
        } => unsafe {
            let pen = CreatePen(PS_SOLID, (*stroke_width).max(1) as i32, rgba_to_colorref(*color));
            let pp = SelectObject(hdc, HGDIOBJ(pen.0));
            let pb = SelectObject(hdc, null_brush);
            let r = (*radius as i32 * 2).max(4);
            let _ = RoundRect(hdc, *x, *y, *x + *w, *y + *h, r, r);
            SelectObject(hdc, pb);
            SelectObject(hdc, pp);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        },
        Annotation::Ellipse {
            cx,
            cy,
            rx,
            ry,
            stroke_width,
            color,
        } => unsafe {
            let pen = CreatePen(PS_SOLID, (*stroke_width).max(1) as i32, rgba_to_colorref(*color));
            let pp = SelectObject(hdc, HGDIOBJ(pen.0));
            let pb = SelectObject(hdc, null_brush);
            let _ = Ellipse(hdc, cx - rx, cy - ry, cx + rx, cy + ry);
            SelectObject(hdc, pb);
            SelectObject(hdc, pp);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        },
        Annotation::Arrow {
            x1,
            y1,
            x2,
            y2,
            stroke_width,
            color,
        } => unsafe {
            let col = rgba_to_colorref(*color);
            let sw = (*stroke_width).max(1) as i32;
            let pen = CreatePen(PS_SOLID, sw, col);
            let pp = SelectObject(hdc, HGDIOBJ(pen.0));
            let _ = MoveToEx(hdc, *x1, *y1, None);
            let _ = LineTo(hdc, *x2, *y2);
            let dx = (*x2 - *x1) as f32;
            let dy = (*y2 - *y1) as f32;
            let len = (dx * dx + dy * dy).sqrt();
            if len > 4.0 {
                let ux = dx / len;
                let uy = dy / len;
                let head = (sw as f32 * 4.2).clamp(12.0, 28.0);
                let wing = head * 0.48;
                let bx = *x2 as f32 - ux * head;
                let by = *y2 as f32 - uy * head;
                let pts = [
                    POINT { x: *x2, y: *y2 },
                    POINT {
                        x: (bx - uy * wing).round() as i32,
                        y: (by + ux * wing).round() as i32,
                    },
                    POINT {
                        x: (bx + uy * wing).round() as i32,
                        y: (by - ux * wing).round() as i32,
                    },
                ];
                let br = CreateSolidBrush(col);
                let pb = SelectObject(hdc, HGDIOBJ(br.0));
                let _ = Polygon(hdc, &pts);
                SelectObject(hdc, pb);
                let _ = DeleteObject(HGDIOBJ(br.0));
            }
            SelectObject(hdc, pp);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        },
        Annotation::CurvedArrow {
            x1,
            y1,
            cx,
            cy,
            x2,
            y2,
            stroke_width,
            color,
        } => unsafe {
            let col = rgba_to_colorref(*color);
            let sw = (*stroke_width).max(1) as i32;
            let pen = CreatePen(PS_SOLID, sw, col);
            let pp = SelectObject(hdc, HGDIOBJ(pen.0));
            let mut pts = Vec::with_capacity(25);
            for i in 0..=24 {
                let t = i as f32 / 24.0;
                let inv = 1.0 - t;
                let px = inv * inv * (*x1 as f32) + 2.0 * inv * t * (*cx as f32) + t * t * (*x2 as f32);
                let py = inv * inv * (*y1 as f32) + 2.0 * inv * t * (*cy as f32) + t * t * (*y2 as f32);
                pts.push(POINT {
                    x: px.round() as i32,
                    y: py.round() as i32,
                });
            }
            let _ = Polyline(hdc, &pts);
            SelectObject(hdc, pp);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        },
        Annotation::Freehand {
            points,
            stroke_width,
            color,
        } => {
            if points.len() >= 2 {
                let pts: Vec<POINT> = points.iter().map(|&(x, y)| POINT { x, y }).collect();
                unsafe {
                    let pen = CreatePen(
                        PS_SOLID,
                        (*stroke_width).max(1) as i32,
                        rgba_to_colorref(*color),
                    );
                    let pp = SelectObject(hdc, HGDIOBJ(pen.0));
                    let _ = Polyline(hdc, &pts);
                    SelectObject(hdc, pp);
                    let _ = DeleteObject(HGDIOBJ(pen.0));
                }
            }
        }
        Annotation::SolidRedact { x, y, w, h, color } => unsafe {
            let br = CreateSolidBrush(rgba_to_colorref(*color));
            let rc = RECT {
                left: *x,
                top: *y,
                right: *x + *w,
                bottom: *y + *h,
            };
            FillRect(hdc, &rc, br);
            let _ = DeleteObject(HGDIOBJ(br.0));
        },
        Annotation::Highlight { x, y, w, h, color } => unsafe {
            let pen = CreatePen(PS_SOLID, 2, rgba_to_colorref(*color));
            let pp = SelectObject(hdc, HGDIOBJ(pen.0));
            let pb = SelectObject(hdc, null_brush);
            let _ = windows::Win32::Graphics::Gdi::Rectangle(hdc, *x, *y, *x + *w, *y + *h);
            SelectObject(hdc, pb);
            SelectObject(hdc, pp);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        },
        Annotation::Mosaic { x, y, w, h, .. }
        | Annotation::GaussianBlur { x, y, w, h, .. }
        | Annotation::Spotlight { x, y, w, h, .. } => unsafe {
            let pen = CreatePen(PS_DASH, 1, COLORREF(0x00F6823B));
            let pp = SelectObject(hdc, HGDIOBJ(pen.0));
            let pb = SelectObject(hdc, null_brush);
            let _ = windows::Win32::Graphics::Gdi::Rectangle(hdc, *x, *y, *x + *w, *y + *h);
            SelectObject(hdc, pb);
            SelectObject(hdc, pp);
            let _ = DeleteObject(HGDIOBJ(pen.0));
        },
        _ => {}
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

        // B1 Toolbar buttons (sleek Row 0 main bar, plus Row 1 contextual sub-bar when tool active)
        let btns = st.toolbar_buttons(resized);
        assert!(btns.len() >= 18);
        for b in &btns {
            assert!(b.rect.left >= 0 && b.rect.right <= 640);
            assert!(b.rect.top >= 0 && b.rect.bottom <= 360);
        }
        st.tool = ToolMode::Freehand;
        let btns_with_palette = st.toolbar_buttons(resized);
        assert!(btns_with_palette.len() > btns.len());
        assert!(st.finalize_action(OverlayAction::Cancel));
        assert!(slot.lock().unwrap().is_none());
    }
}
