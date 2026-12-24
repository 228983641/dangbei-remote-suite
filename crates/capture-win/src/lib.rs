pub mod annotate;
pub mod clipboard;
pub mod dxgi;
pub mod gdi;
pub mod gif_recorder;
pub mod overlay;
pub mod pin_window;
pub mod scroll_capture;
pub mod window_snap;

use std::io::Cursor;
use std::path::Path;

use anyhow::{Result, bail};
use image::{ExtendedColorType, ImageEncoder, RgbaImage, codecs::png::PngEncoder};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

pub use annotate::{Annotation, AnnotationStack};
pub use clipboard::{
    copy_image_rgba, copy_text, read_clipboard_image_rgba, read_clipboard_text,
};
pub use dxgi::capture_virtual_screen_dxgi;
pub use gdi::capture_virtual_screen_gdi;
pub use gif_recorder::{
    encode_rgba_frames_to_gif, run_region_gif_recorder, save_rgba_frames_to_gif,
};
pub use overlay::{
    OverlayAction, OverlayCallbacks, OverlayResult, OverlayTextLine, PALETTE_COLORS, ToolMode,
    measure_ruler, run_selection_overlay, run_selection_overlay_with_callbacks,
    run_selection_overlay_with_capture, run_selection_overlay_with_capture_and_callbacks,
};
pub use pin_window::{
    PinAnnotateTool, PinCallbacks, PinHandle, nudge_delta_for_key, opacity_for_digit_key,
    spawn_pin_from_clipboard, spawn_pin_from_file, spawn_pin_window, spawn_pin_window_at,
    spawn_pin_window_at_with_callbacks, spawn_pin_window_with_callbacks,
};
pub use scroll_capture::{
    find_vertical_overlap, frames_nearly_identical, run_scroll_capture, stitch_vertical_frames,
};
pub use window_snap::{WindowRect, enumerate_snap_windows, find_window_at, find_window_at_in};

/// Rectangle in virtual-screen physical pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn from_xywh(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self {
            left: x,
            top: y,
            right: x.saturating_add(w),
            bottom: y.saturating_add(h),
        }
    }

    pub fn normalized(self) -> Self {
        Self {
            left: self.left.min(self.right),
            top: self.top.min(self.bottom),
            right: self.left.max(self.right),
            bottom: self.top.max(self.bottom),
        }
    }

    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub const fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// Captured RGBA8 image with virtual-screen origin coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedImage {
    pub width: u32,
    pub height: u32,
    pub origin_x: i32,
    pub origin_y: i32,
    pub rgba: Vec<u8>,
}

impl CapturedImage {
    pub fn new(
        width: u32,
        height: u32,
        origin_x: i32,
        origin_y: i32,
        rgba: Vec<u8>,
    ) -> Result<Self> {
        if width == 0 || height == 0 {
            bail!("CapturedImage dimensions must be non-zero ({width}x{height})");
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| anyhow::anyhow!("image size overflow"))?;
        if rgba.len() != expected {
            bail!(
                "RGBA buffer length mismatch: expected {expected} bytes for {width}x{height}, got {}",
                rgba.len()
            );
        }
        Ok(Self {
            width,
            height,
            origin_x,
            origin_y,
            rgba,
        })
    }

    pub fn from_solid(
        width: u32,
        height: u32,
        origin_x: i32,
        origin_y: i32,
        color: [u8; 4],
    ) -> Result<Self> {
        if width == 0 || height == 0 {
            bail!("CapturedImage dimensions must be non-zero ({width}x{height})");
        }
        let px_count = (width as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| anyhow::anyhow!("image size overflow"))?;
        let mut rgba = Vec::with_capacity(px_count * 4);
        for _ in 0..px_count {
            rgba.extend_from_slice(&color);
        }
        Self::new(width, height, origin_x, origin_y, rgba)
    }

    pub const fn bounds(&self) -> ScreenRect {
        ScreenRect {
            left: self.origin_x,
            top: self.origin_y,
            right: self.origin_x.saturating_add(self.width as i32),
            bottom: self.origin_y.saturating_add(self.height as i32),
        }
    }

    /// Crop using virtual-screen coordinates relative to `(self.origin_x, self.origin_y)`.
    pub fn crop(&self, rect: ScreenRect) -> Result<CapturedImage> {
        let r = rect.normalized();
        let img_bounds = self.bounds();
        let left = r.left.max(img_bounds.left);
        let top = r.top.max(img_bounds.top);
        let right = r.right.min(img_bounds.right);
        let bottom = r.bottom.min(img_bounds.bottom);

        if right <= left || bottom <= top {
            bail!(
                "crop rectangle {:?} does not intersect image bounds {:?}",
                r,
                img_bounds
            );
        }

        let local_x = (left - self.origin_x) as u32;
        let local_y = (top - self.origin_y) as u32;
        let crop_w = (right - left) as u32;
        let crop_h = (bottom - top) as u32;

        let mut out = Vec::with_capacity((crop_w as usize) * (crop_h as usize) * 4);
        let src_stride = (self.width as usize) * 4;
        let dst_row_bytes = (crop_w as usize) * 4;
        let x_off = (local_x as usize) * 4;

        for row in 0..(crop_h as usize) {
            let src_start = ((local_y as usize) + row) * src_stride + x_off;
            out.extend_from_slice(&self.rgba[src_start..src_start + dst_row_bytes]);
        }

        Ok(CapturedImage {
            width: crop_w,
            height: crop_h,
            origin_x: left,
            origin_y: top,
            rgba: out,
        })
    }

    /// Read pixel RGBA at local coordinates `(x, y)`.
    pub fn pixel_rgba(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        Some([
            self.rgba[idx],
            self.rgba[idx + 1],
            self.rgba[idx + 2],
            self.rgba[idx + 3],
        ])
    }

    /// Read pixel RGBA at virtual-screen coordinates `(sx, sy)`.
    pub fn pixel_rgba_screen(&self, sx: i32, sy: i32) -> Option<[u8; 4]> {
        let lx = sx - self.origin_x;
        let ly = sy - self.origin_y;
        if lx < 0 || ly < 0 {
            return None;
        }
        self.pixel_rgba(lx as u32, ly as u32)
    }

    pub fn to_rgba_image(&self) -> Result<RgbaImage> {
        RgbaImage::from_raw(self.width, self.height, self.rgba.clone())
            .ok_or_else(|| anyhow::anyhow!("invalid RGBA image buffer"))
    }

    pub fn to_png_bytes(&self) -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        let encoder = PngEncoder::new(Cursor::new(&mut buf));
        encoder.write_image(
            &self.rgba,
            self.width,
            self.height,
            ExtendedColorType::Rgba8,
        )?;
        Ok(buf)
    }

    pub fn save_png(&self, path: impl AsRef<Path>) -> Result<()> {
        let bytes = self.to_png_bytes()?;
        std::fs::write(path, bytes)?;
        Ok(())
    }
}

/// Enable Per-Monitor V2 DPI awareness for the current process, ignoring errors
/// when the process DPI awareness has already been set (e.g. via manifest or prior call).
pub fn ensure_per_monitor_dpi_aware() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Fast sampled check to detect an uninitialized all-black DXGI desktop frame.
pub fn is_effectively_all_black(img: &CapturedImage) -> bool {
    if img.width == 0 || img.height == 0 || img.rgba.len() < 4 {
        return true;
    }
    let step_x = (img.width / 16).max(1);
    let step_y = (img.height / 16).max(1);
    let mut y = 0u32;
    while y < img.height {
        let mut x = 0u32;
        while x < img.width {
            if let Some([r, g, b, _]) = img.pixel_rgba(x, y)
                && (r != 0 || g != 0 || b != 0)
            {
                return false;
            }
            x = x.saturating_add(step_x);
        }
        y = y.saturating_add(step_y);
    }
    // Also check the center pixel explicitly in case grid steps missed it.
    if let Some([r, g, b, _]) = img.pixel_rgba(img.width / 2, img.height / 2)
        && (r != 0 || g != 0 || b != 0)
    {
        return false;
    }
    true
}

/// Capture the entire virtual screen across all monitors.
/// Tries DXGI Desktop Duplication first (dropping all D3D11/DXGI COM resources immediately),
/// and falls back seamlessly to GDI BitBlt on timeout, uninitialized all-black frame, RDP,
/// secure desktop, or ACCESS_LOST.
pub fn capture_virtual_screen() -> Result<CapturedImage> {
    ensure_per_monitor_dpi_aware();
    match dxgi::capture_virtual_screen_dxgi() {
        Ok(img) if !is_effectively_all_black(&img) => Ok(img),
        Ok(_) | Err(_) => gdi::capture_virtual_screen_gdi(),
    }
}

/// Capture a specific virtual-screen region.
pub fn capture_region(rect: ScreenRect) -> Result<CapturedImage> {
    let r = rect.normalized();
    if r.is_empty() {
        bail!("capture_region called with empty rectangle {:?}", r);
    }
    ensure_per_monitor_dpi_aware();
    match dxgi::capture_virtual_screen_dxgi() {
        Ok(img) if !is_effectively_all_black(&img) => img.crop(r),
        Ok(_) | Err(_) => gdi::capture_region_gdi(r),
    }
}

/// Render a clean text note card onto an RGBA `CapturedImage` (using Win32 GDI `DrawTextW` so
/// Chinese/Unicode text renders crisply) for pinning OCR/translation text on screen (D1).
pub fn render_text_card(text: &str) -> Result<CapturedImage> {
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, CreateFontW,
        CreateSolidBrush, DIB_RGB_COLORS, DT_LEFT, DT_WORDBREAK, DeleteDC, DeleteObject,
        DrawTextW, FillRect, GdiFlush, HGDIOBJ, SelectObject, SetBkMode, SetTextColor,
        TRANSPARENT,
    };
    use windows::core::w;

    let display = if text.trim().is_empty() {
        "(空文本)"
    } else {
        text.trim()
    };
    let line_est = (display.lines().count().max(1) + display.chars().count() / 36).clamp(2, 24);
    let width = 440u32;
    let height = ((line_est as u32) * 24 + 36).clamp(96, 620);

    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        bail!("CreateCompatibleDC failed for text card");
    }

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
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
        bail!("CreateDIBSection failed for text card");
    }

    let prev_bmp = unsafe { SelectObject(dc, HGDIOBJ(hbm.0)) };
    let font = unsafe {
        CreateFontW(
            18,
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
    let prev_font = if !font.is_invalid() {
        unsafe { SelectObject(dc, HGDIOBJ(font.0)) }
    } else {
        HGDIOBJ::default()
    };

    let bg_rc = RECT {
        left: 0,
        top: 0,
        right: width as i32,
        bottom: height as i32,
    };
    let mut text_rc = RECT {
        left: 16,
        top: 14,
        right: (width as i32) - 16,
        bottom: (height as i32) - 14,
    };
    let mut wide: Vec<u16> = display.encode_utf16().collect();

    unsafe {
        let bg = CreateSolidBrush(COLORREF(0x00FFFBF7));
        FillRect(dc, &bg_rc, bg);
        let _ = DeleteObject(HGDIOBJ(bg.0));
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00241F1B));
        DrawTextW(dc, &mut wide, &mut text_rc, DT_LEFT | DT_WORDBREAK);
        let _ = GdiFlush();
    }

    let byte_len = (width as usize) * (height as usize) * 4;
    let src = unsafe { std::slice::from_raw_parts(bits as *const u8, byte_len) };
    let mut rgba = Vec::with_capacity(byte_len);
    for px in src.chunks_exact(4) {
        rgba.push(px[2]);
        rgba.push(px[1]);
        rgba.push(px[0]);
        rgba.push(255);
    }

    unsafe {
        if !prev_font.is_invalid() {
            SelectObject(dc, prev_font);
        }
        if !font.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(font.0));
        }
        SelectObject(dc, prev_bmp);
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        let _ = DeleteDC(dc);
    }

    CapturedImage::new(width, height, 140, 140, rgba)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    pub(crate) fn ui_test_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    #[test]
    fn test_dpi_aware_idempotent() {
        ensure_per_monitor_dpi_aware();
        ensure_per_monitor_dpi_aware();
    }

    #[test]
    fn test_captured_image_crop_png_and_pixel() {
        let mut rgba = vec![0u8; 4 * 4 * 4];
        // Set pixel (2, 1) in local coords -> screen (-1918, 1) when origin is (-1920, 0)
        let idx = (1 * 4 + 2) * 4;
        rgba[idx] = 10;
        rgba[idx + 1] = 20;
        rgba[idx + 2] = 30;
        rgba[idx + 3] = 255;

        let img = CapturedImage::new(4, 4, -1920, 0, rgba).unwrap();
        assert_eq!(img.pixel_rgba(2, 1), Some([10, 20, 30, 255]));
        assert_eq!(img.pixel_rgba_screen(-1918, 1), Some([10, 20, 30, 255]));

        let cropped = img
            .crop(ScreenRect::new(-1919, 1, -1917, 3))
            .expect("crop");
        assert_eq!(cropped.width, 2);
        assert_eq!(cropped.height, 2);
        assert_eq!(cropped.origin_x, -1919);
        assert_eq!(cropped.origin_y, 1);
        assert_eq!(cropped.pixel_rgba(1, 0), Some([10, 20, 30, 255]));

        let png = cropped.to_png_bytes().expect("png");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn test_is_effectively_all_black_detection() {
        let black = CapturedImage::from_solid(64, 64, 0, 0, [0, 0, 0, 255]).unwrap();
        assert!(is_effectively_all_black(&black));

        let mut single_px = black.clone();
        let center_idx = (32 * 64 + 32) * 4;
        single_px.rgba[center_idx] = 12;
        assert!(!is_effectively_all_black(&single_px));
    }

    #[test]
    fn test_capture_virtual_screen_and_gdi() {
        let gdi_img = gdi::capture_virtual_screen_gdi().expect("gdi capture");
        assert!(gdi_img.width > 0 && gdi_img.height > 0);
        assert_eq!(
            gdi_img.rgba.len(),
            (gdi_img.width as usize) * (gdi_img.height as usize) * 4
        );

        let virt_img = capture_virtual_screen().expect("virtual screen capture");
        assert!(virt_img.width > 0 && virt_img.height > 0);
        assert_eq!(
            virt_img.rgba.len(),
            (virt_img.width as usize) * (virt_img.height as usize) * 4
        );
        if !is_effectively_all_black(&gdi_img) {
            assert!(
                !is_effectively_all_black(&virt_img),
                "capture_virtual_screen returned all-black while GDI desktop is non-black"
            );
        }
    }

    #[test]
    fn test_capture_region_small() {
        let gdi_img = gdi::capture_virtual_screen_gdi().expect("gdi capture");
        let rect = ScreenRect::from_xywh(
            gdi_img.origin_x,
            gdi_img.origin_y,
            64.min(gdi_img.width as i32),
            64.min(gdi_img.height as i32),
        );
        let reg = capture_region(rect).expect("capture region");
        assert_eq!(reg.width, rect.width() as u32);
        assert_eq!(reg.height, rect.height() as u32);
    }

    #[test]
    fn test_render_text_card_for_pin_text() {
        let card = render_text_card("Hello 当贝 v2.1.0\nSecond line").expect("render_text_card");
        assert_eq!(card.width, 440);
        assert!(card.height >= 96);
        // Should contain both background pixels and rendered dark glyph pixels
        let has_dark = card
            .rgba
            .chunks_exact(4)
            .any(|px| px[0] < 100 && px[1] < 100 && px[2] < 100);
        assert!(has_dark, "expected rendered dark text pixels in text card");
    }
}
