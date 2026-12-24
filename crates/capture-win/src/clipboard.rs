use std::ffi::c_void;

use anyhow::{Context, Result, bail};
use image::ImageFormat;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::Graphics::Gdi::{BI_BITFIELDS, BI_RGB, BITMAPINFOHEADER};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};
use windows::core::w;

use crate::CapturedImage;

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self> {
        for attempt in 0..10 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            if attempt < 9 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        unsafe { OpenClipboard(None) }.context("OpenClipboard failed")?;
        Ok(Self)
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

struct GlobalLockGuard {
    hmem: HGLOBAL,
}

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = GlobalUnlock(self.hmem);
        }
    }
}

fn alloc_hglobal_bytes(bytes: &[u8]) -> Result<HGLOBAL> {
    let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }
        .context("GlobalAlloc failed")?;
    let ptr = unsafe { GlobalLock(hmem) };
    if ptr.is_null() {
        unsafe {
            let _ = GlobalFree(hmem);
        }
        bail!("GlobalLock returned null");
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        let _ = GlobalUnlock(hmem);
    }
    Ok(hmem)
}

fn set_clipboard_bytes(format: u32, bytes: &[u8]) -> Result<()> {
    let hmem = alloc_hglobal_bytes(bytes)?;
    match unsafe { SetClipboardData(format, HANDLE(hmem.0)) } {
        Ok(_) => Ok(()),
        Err(e) => {
            unsafe {
                let _ = GlobalFree(hmem);
            }
            Err(e).context("SetClipboardData failed")
        }
    }
}

/// Copy `CapturedImage` to the Windows clipboard in both `CF_DIB` (32-bit BGRA)
/// and registered `"PNG"` formats.
pub fn copy_image_rgba(img: &CapturedImage) -> Result<()> {
    let png_bytes = img.to_png_bytes()?;
    let dib_bytes = build_cf_dib_bytes(img)?;
    let png_fmt = unsafe { RegisterClipboardFormatW(w!("PNG")) };

    let _guard = ClipboardGuard::open()?;
    unsafe { EmptyClipboard() }.context("EmptyClipboard failed")?;

    set_clipboard_bytes(CF_DIB.0 as u32, &dib_bytes)?;
    if png_fmt != 0 {
        set_clipboard_bytes(png_fmt, &png_bytes)?;
    }
    Ok(())
}

/// Read an image from the Windows clipboard (`"PNG"` format preferred, `CF_DIB` fallback).
pub fn read_clipboard_image_rgba() -> Result<CapturedImage> {
    let png_fmt = unsafe { RegisterClipboardFormatW(w!("PNG")) };
    let _guard = ClipboardGuard::open()?;

    if png_fmt != 0 && unsafe { IsClipboardFormatAvailable(png_fmt) }.is_ok() {
        let handle = unsafe { GetClipboardData(png_fmt) }.context("GetClipboardData(PNG) failed")?;
        let hmem = HGLOBAL(handle.0 as *mut c_void);
        let size = unsafe { GlobalSize(hmem) };
        let ptr = unsafe { GlobalLock(hmem) };
        if !ptr.is_null() && size > 0 {
            let _lock_guard = GlobalLockGuard { hmem };
            let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, size) };
            let dyn_img = image::load_from_memory_with_format(slice, ImageFormat::Png)
                .context("decode clipboard PNG failed")?;
            let rgba = dyn_img.to_rgba8();
            let (w, h) = rgba.dimensions();
            return CapturedImage::new(w, h, 0, 0, rgba.into_raw());
        }
    }

    if unsafe { IsClipboardFormatAvailable(CF_DIB.0 as u32) }.is_ok() {
        let handle =
            unsafe { GetClipboardData(CF_DIB.0 as u32) }.context("GetClipboardData(CF_DIB) failed")?;
        let hmem = HGLOBAL(handle.0 as *mut c_void);
        let size = unsafe { GlobalSize(hmem) };
        let ptr = unsafe { GlobalLock(hmem) };
        if ptr.is_null() || size < std::mem::size_of::<BITMAPINFOHEADER>() {
            if !ptr.is_null() {
                unsafe {
                    let _ = GlobalUnlock(hmem);
                }
            }
            bail!("invalid CF_DIB clipboard handle");
        }
        let _lock_guard = GlobalLockGuard { hmem };
        let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, size) };
        return parse_cf_dib_bytes(slice);
    }

    bail!("no image format (PNG or CF_DIB) available on clipboard")
}

/// Copy UTF-8 text to the Windows clipboard as `CF_UNICODETEXT`.
pub fn copy_text(text: &str) -> Result<()> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let byte_slice = unsafe {
        std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * std::mem::size_of::<u16>())
    };

    let _guard = ClipboardGuard::open()?;
    unsafe { EmptyClipboard() }.context("EmptyClipboard failed")?;
    set_clipboard_bytes(CF_UNICODETEXT.0 as u32, byte_slice)?;
    Ok(())
}

/// Read UTF-8 text from the Windows clipboard (`CF_UNICODETEXT`).
pub fn read_clipboard_text() -> Result<String> {
    let _guard = ClipboardGuard::open()?;
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32) }.is_err() {
        bail!("CF_UNICODETEXT is not available on clipboard");
    }
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT.0 as u32) }
        .context("GetClipboardData(CF_UNICODETEXT) failed")?;
    let hmem = HGLOBAL(handle.0 as *mut c_void);
    let size = unsafe { GlobalSize(hmem) };
    let ptr = unsafe { GlobalLock(hmem) };
    if ptr.is_null() || size < 2 {
        if !ptr.is_null() {
            unsafe {
                let _ = GlobalUnlock(hmem);
            }
        }
        return Ok(String::new());
    }
    let _lock_guard = GlobalLockGuard { hmem };
    let u16_len = size / 2;
    let slice = unsafe { std::slice::from_raw_parts(ptr as *const u16, u16_len) };
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    Ok(String::from_utf16_lossy(&slice[..end]))
}

fn build_cf_dib_bytes(img: &CapturedImage) -> Result<Vec<u8>> {
    let hdr_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let pixel_bytes = (img.width as usize)
        .checked_mul(img.height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("CF_DIB size overflow"))?;

    let hdr = BITMAPINFOHEADER {
        biSize: hdr_size as u32,
        biWidth: img.width as i32,
        biHeight: img.height as i32, // bottom-up DIB for broad CF_DIB compatibility
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: pixel_bytes as u32,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };

    let mut out = Vec::with_capacity(hdr_size + pixel_bytes);
    let hdr_bytes =
        unsafe { std::slice::from_raw_parts((&hdr as *const BITMAPINFOHEADER) as *const u8, hdr_size) };
    out.extend_from_slice(hdr_bytes);

    let row_bytes = (img.width as usize) * 4;
    for y in (0..img.height as usize).rev() {
        let row = &img.rgba[y * row_bytes..(y + 1) * row_bytes];
        for px in row.chunks_exact(4) {
            out.push(px[2]); // B
            out.push(px[1]); // G
            out.push(px[0]); // R
            out.push(px[3]); // A
        }
    }

    Ok(out)
}

fn parse_cf_dib_bytes(data: &[u8]) -> Result<CapturedImage> {
    if data.len() < std::mem::size_of::<BITMAPINFOHEADER>() {
        bail!("CF_DIB buffer too small");
    }
    let hdr: BITMAPINFOHEADER =
        unsafe { std::ptr::read_unaligned(data.as_ptr() as *const BITMAPINFOHEADER) };
    let header_len = hdr.biSize as usize;
    if header_len < std::mem::size_of::<BITMAPINFOHEADER>() || data.len() < header_len {
        bail!("invalid BITMAPINFOHEADER size {}", hdr.biSize);
    }
    if hdr.biWidth <= 0 || hdr.biHeight == 0 {
        bail!("invalid DIB dimensions {}x{}", hdr.biWidth, hdr.biHeight);
    }
    let w = hdr.biWidth as usize;
    let top_down = hdr.biHeight < 0;
    let h = hdr.biHeight.unsigned_abs() as usize;
    let bpp = hdr.biBitCount;

    let extra_masks = if hdr.biCompression == BI_BITFIELDS.0 && header_len == 40 {
        12usize
    } else {
        0usize
    };
    let pixel_offset = header_len + extra_masks;
    if pixel_offset > data.len() {
        bail!("CF_DIB pixel offset out of range");
    }
    let pixels = &data[pixel_offset..];
    let stride = ((w * (bpp as usize) + 31) / 32) * 4;
    if pixels.len() < stride * h {
        bail!("CF_DIB pixel data truncated");
    }

    let mut rgba = vec![0u8; w * h * 4];
    for row in 0..h {
        let src_row_idx = if top_down { row } else { h - 1 - row };
        let src_row = &pixels[src_row_idx * stride..src_row_idx * stride + stride];
        let dst_row = &mut rgba[row * w * 4..(row + 1) * w * 4];
        match bpp {
            32 => {
                for x in 0..w {
                    let s = &src_row[x * 4..x * 4 + 4];
                    let d = &mut dst_row[x * 4..x * 4 + 4];
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = if s[3] == 0 { 255 } else { s[3] };
                }
            }
            24 => {
                for x in 0..w {
                    let s = &src_row[x * 3..x * 3 + 3];
                    let d = &mut dst_row[x * 4..x * 4 + 4];
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            }
            other => bail!("unsupported CF_DIB bpp: {other}"),
        }
    }

    CapturedImage::new(w as u32, h as u32, 0, 0, rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clipboard_text_roundtrip() {
        let _lock = crate::tests::ui_test_lock().lock().unwrap();
        let sample = "当贝截图标注 Hello 123 #FF6B00";
        copy_text(sample).expect("copy_text");
        let got = read_clipboard_text().expect("read_clipboard_text");
        assert_eq!(got, sample);
    }

    #[test]
    fn test_clipboard_image_roundtrip() {
        let _lock = crate::tests::ui_test_lock().lock().unwrap();
        let mut img = CapturedImage::from_solid(16, 12, 0, 0, [12, 34, 56, 255]).unwrap();
        // Set a distinct pixel
        let idx = (5 * 16 + 7) * 4;
        img.rgba[idx..idx + 4].copy_from_slice(&[250, 120, 40, 255]);

        copy_image_rgba(&img).expect("copy_image_rgba");
        let got = read_clipboard_image_rgba().expect("read_clipboard_image_rgba");
        assert_eq!(got.width, 16);
        assert_eq!(got.height, 12);
        assert_eq!(got.pixel_rgba(0, 0), Some([12, 34, 56, 255]));
        assert_eq!(got.pixel_rgba(7, 5), Some([250, 120, 40, 255]));
    }
}
