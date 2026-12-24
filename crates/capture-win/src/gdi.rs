use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, HDC, HGDIOBJ,
    ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use crate::{CapturedImage, ScreenRect, ensure_per_monitor_dpi_aware};

struct ScreenDcGuard(HDC);
impl Drop for ScreenDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                ReleaseDC(HWND::default(), self.0);
            }
        }
    }
}

struct MemDcGuard(HDC);
impl Drop for MemDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct SelectGuard {
    dc: HDC,
    prev: HGDIOBJ,
}
impl Drop for SelectGuard {
    fn drop(&mut self) {
        if !self.dc.is_invalid() && !self.prev.is_invalid() {
            unsafe {
                SelectObject(self.dc, self.prev);
            }
        }
    }
}

struct BitmapGuard(windows::Win32::Graphics::Gdi::HBITMAP);
impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

/// Capture the entire virtual screen via GDI `BitBlt` + `GetDIBits`.
pub fn capture_virtual_screen_gdi() -> Result<CapturedImage> {
    ensure_per_monitor_dpi_aware();
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };

    if vw <= 0 || vh <= 0 {
        bail!("GetSystemMetrics returned empty virtual screen ({vw}x{vh})");
    }

    capture_region_gdi(ScreenRect::from_xywh(vx, vy, vw, vh))
}

/// Capture a specific screen region via GDI `BitBlt` + `GetDIBits`.
pub fn capture_region_gdi(rect: ScreenRect) -> Result<CapturedImage> {
    ensure_per_monitor_dpi_aware();
    let r = rect.normalized();
    let w = r.width();
    let h = r.height();
    if w <= 0 || h <= 0 {
        bail!("capture_region_gdi called with empty rect {:?}", r);
    }

    let screen_dc = unsafe { GetDC(HWND::default()) };
    if screen_dc.is_invalid() {
        bail!("GetDC(0) failed");
    }
    let _screen_guard = ScreenDcGuard(screen_dc);

    let mem_dc = unsafe { CreateCompatibleDC(screen_dc) };
    if mem_dc.is_invalid() {
        bail!("CreateCompatibleDC failed");
    }
    let _mem_guard = MemDcGuard(mem_dc);

    let hbm = unsafe { CreateCompatibleBitmap(screen_dc, w, h) };
    if hbm.is_invalid() {
        bail!("CreateCompatibleBitmap({w}x{h}) failed");
    }
    let _bmp_guard = BitmapGuard(hbm);

    let prev = unsafe { SelectObject(mem_dc, HGDIOBJ(hbm.0)) };
    if prev.is_invalid() {
        bail!("SelectObject failed");
    }
    let _sel_guard = SelectGuard { dc: mem_dc, prev };

    unsafe {
        BitBlt(
            mem_dc,
            0,
            0,
            w,
            h,
            screen_dc,
            r.left,
            r.top,
            SRCCOPY | CAPTUREBLT,
        )
        .context("GDI BitBlt failed")?;
    }

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down DIB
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

    let byte_len = (w as usize)
        .checked_mul(h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("GDI buffer size overflow"))?;
    let mut bgra = vec![0u8; byte_len];

    let lines = unsafe {
        GetDIBits(
            mem_dc,
            hbm,
            0,
            h as u32,
            Some(bgra.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        bail!("GetDIBits returned 0 scanlines");
    }

    // Convert BGRA -> RGBA8 with opaque alpha.
    for px in bgra.chunks_exact_mut(4) {
        let b = px[0];
        let g = px[1];
        let r_ch = px[2];
        px[0] = r_ch;
        px[1] = g;
        px[2] = b;
        px[3] = 255;
    }

    CapturedImage::new(w as u32, h as u32, r.left, r.top, bgra)
}
