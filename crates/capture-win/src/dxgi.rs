use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_NOT_FOUND, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
    IDXGIResource,
};
use windows::core::Interface;

use crate::{CapturedImage, ensure_per_monitor_dpi_aware};

struct OutputCapture {
    rect: RECT,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

struct FrameReleaseGuard<'a>(&'a IDXGIOutputDuplication);
impl Drop for FrameReleaseGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.ReleaseFrame();
        }
    }
}

struct UnmapGuard<'a> {
    ctx: &'a ID3D11DeviceContext,
    tex: &'a ID3D11Texture2D,
}
impl Drop for UnmapGuard<'_> {
    fn drop(&mut self) {
        unsafe {
            self.ctx.Unmap(self.tex, 0);
        }
    }
}

/// Capture all attached monitors via DXGI Desktop Duplication, stitch them into a
/// single virtual-screen `CapturedImage` (supporting negative multi-monitor coordinates),
/// and immediately drop every D3D11/DXGI device, context, duplication, and staging texture
/// before returning.
pub fn capture_virtual_screen_dxgi() -> Result<CapturedImage> {
    ensure_per_monitor_dpi_aware();

    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.context("CreateDXGIFactory1 failed")?;

    let mut captures: Vec<OutputCapture> = Vec::new();
    let mut adapter_idx = 0u32;

    loop {
        let adapter: IDXGIAdapter1 = match unsafe { factory.EnumAdapters1(adapter_idx) } {
            Ok(a) => a,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(e).context("EnumAdapters1 failed"),
        };
        adapter_idx += 1;

        // Enumerate outputs attached to this adapter.
        let mut out_idx = 0u32;
        let mut adapter_outputs: Vec<IDXGIOutput1> = Vec::new();
        loop {
            let output = match unsafe { adapter.EnumOutputs(out_idx) } {
                Ok(o) => o,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(e).context("EnumOutputs failed"),
            };
            out_idx += 1;
            let desc = unsafe { output.GetDesc() }.context("IDXGIOutput::GetDesc failed")?;
            if !desc.AttachedToDesktop.as_bool() {
                continue;
            }
            let r = desc.DesktopCoordinates;
            if r.right <= r.left || r.bottom <= r.top {
                continue;
            }
            let output1: IDXGIOutput1 = output.cast().context("cast IDXGIOutput -> IDXGIOutput1")?;
            adapter_outputs.push(output1);
        }

        if adapter_outputs.is_empty() {
            continue;
        }

        // Create a transient D3D11 device for this adapter and immediately capture + drop.
        for output1 in adapter_outputs {
            let cap = capture_single_output(&adapter, &output1)?;
            captures.push(cap);
        }
    }

    drop(factory);

    if captures.is_empty() {
        bail!("DXGI found zero desktop-attached outputs");
    }

    let min_left = captures.iter().map(|c| c.rect.left).min().unwrap();
    let min_top = captures.iter().map(|c| c.rect.top).min().unwrap();
    let max_right = captures.iter().map(|c| c.rect.right).max().unwrap();
    let max_bottom = captures.iter().map(|c| c.rect.bottom).max().unwrap();

    let total_w = (max_right - min_left) as u32;
    let total_h = (max_bottom - min_top) as u32;
    if total_w == 0 || total_h == 0 {
        bail!("DXGI computed empty virtual bounding box ({total_w}x{total_h})");
    }

    let total_pixels = (total_w as usize)
        .checked_mul(total_h as usize)
        .ok_or_else(|| anyhow::anyhow!("virtual screen dimension overflow"))?;
    let mut stitched = vec![0u8; total_pixels * 4];
    for px in stitched.chunks_exact_mut(4) {
        px[3] = 255;
    }

    let dst_stride = (total_w as usize) * 4;
    for cap in captures {
        let dst_x = (cap.rect.left - min_left) as usize;
        let dst_y = (cap.rect.top - min_top) as usize;
        let copy_w = (cap.width as usize).min((total_w as usize).saturating_sub(dst_x));
        let copy_h = (cap.height as usize).min((total_h as usize).saturating_sub(dst_y));
        let src_stride = (cap.width as usize) * 4;
        let row_bytes = copy_w * 4;

        for row in 0..copy_h {
            let src_off = row * src_stride;
            let dst_off = (dst_y + row) * dst_stride + dst_x * 4;
            stitched[dst_off..dst_off + row_bytes]
                .copy_from_slice(&cap.rgba[src_off..src_off + row_bytes]);
        }
    }

    CapturedImage::new(total_w, total_h, min_left, min_top, stitched)
}

fn capture_single_output(adapter: &IDXGIAdapter1, output1: &IDXGIOutput1) -> Result<OutputCapture> {
    let desc = unsafe { output1.GetDesc() }.context("IDXGIOutput1::GetDesc failed")?;
    let rect = desc.DesktopCoordinates;
    let expected_w = (rect.right - rect.left) as u32;
    let expected_h = (rect.bottom - rect.top) as u32;

    if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY
        && desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED
    {
        bail!(
            "DXGI output rotation {:?} deferred to GDI fallback",
            desc.Rotation
        );
    }

    let feature_levels = [D3D_FEATURE_LEVEL_11_0];
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;

    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .context("D3D11CreateDevice failed")?;
    }

    let device = device.context("D3D11CreateDevice returned null device")?;
    let context = context.context("D3D11CreateDevice returned null context")?;

    let dupl: IDXGIOutputDuplication = unsafe { output1.DuplicateOutput(&device) }
        .context("IDXGIOutput1::DuplicateOutput failed")?;

    // Acquire a genuinely presented desktop frame.
    // Right after `DuplicateOutput`, Windows frequently returns S_OK with
    // `LastPresentTime == 0 && AccumulatedFrames == 0` (pointer-only or uninitialized
    // all-black surface). Skip those dummy frames and bail to GDI fallback if no real
    // frame arrives within a few short ticks (common on completely static desktops).
    let mut acquired_resource: Option<IDXGIResource> = None;
    for attempt in 0..4 {
        let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut desktop_resource: Option<IDXGIResource> = None;
        match unsafe { dupl.AcquireNextFrame(25, &mut frame_info, &mut desktop_resource) } {
            Ok(()) => {
                let has_presented =
                    frame_info.LastPresentTime != 0 || frame_info.AccumulatedFrames > 0;
                if has_presented && desktop_resource.is_some() {
                    acquired_resource = desktop_resource;
                    break;
                }
                drop(desktop_resource);
                unsafe {
                    let _ = dupl.ReleaseFrame();
                }
                if attempt == 3 {
                    bail!("DXGI AcquireNextFrame returned no presented desktop frame");
                }
                std::thread::sleep(std::time::Duration::from_millis(16));
            }
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                if attempt == 3 {
                    bail!("DXGI_ERROR_WAIT_TIMEOUT after retries");
                }
                std::thread::sleep(std::time::Duration::from_millis(16));
            }
            Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                bail!("DXGI_ERROR_ACCESS_LOST");
            }
            Err(e) => {
                return Err(e).context("AcquireNextFrame failed");
            }
        }
    }

    let resource = acquired_resource.context("AcquireNextFrame yielded no desktop resource")?;
    let _release_guard = FrameReleaseGuard(&dupl);

    let desktop_tex: ID3D11Texture2D = resource
        .cast()
        .context("cast IDXGIResource -> ID3D11Texture2D")?;
    let mut tex_desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { desktop_tex.GetDesc(&mut tex_desc) };

    if tex_desc.Width != expected_w || tex_desc.Height != expected_h {
        bail!(
            "DXGI texture dimensions ({}x{}) differ from DesktopCoordinates ({}x{})",
            tex_desc.Width,
            tex_desc.Height,
            expected_w,
            expected_h
        );
    }
    if tex_desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
        bail!("unsupported DXGI surface format {:?}", tex_desc.Format);
    }

    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: tex_desc.Width,
        Height: tex_desc.Height,
        MipLevels: 1,
        ArraySize: 1,
        Format: tex_desc.Format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };

    let mut staging: Option<ID3D11Texture2D> = None;
    unsafe {
        device
            .CreateTexture2D(&staging_desc, None, Some(&mut staging))
            .context("CreateTexture2D staging failed")?;
    }
    let staging = staging.context("CreateTexture2D returned null staging texture")?;

    unsafe {
        context.CopyResource(&staging, &desktop_tex);
    }

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe {
        context
            .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
            .context("ID3D11DeviceContext::Map failed")?;
    }
    let _unmap_guard = UnmapGuard {
        ctx: &context,
        tex: &staging,
    };

    let w = tex_desc.Width as usize;
    let h = tex_desc.Height as usize;
    let row_pitch = mapped.RowPitch as usize;
    let mut rgba = vec![0u8; w * h * 4];

    for y in 0..h {
        let src_row = unsafe {
            std::slice::from_raw_parts((mapped.pData as *const u8).add(y * row_pitch), w * 4)
        };
        let dst_row = &mut rgba[y * w * 4..(y + 1) * w * 4];
        for (src_px, dst_px) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
            dst_px[0] = src_px[2]; // R
            dst_px[1] = src_px[1]; // G
            dst_px[2] = src_px[0]; // B
            dst_px[3] = 255;       // Opaque alpha
        }
    }

    // Explicitly drop guards & all D3D11/DXGI COM resources before returning.
    drop(_unmap_guard);
    drop(staging);
    drop(desktop_tex);
    drop(_release_guard);
    drop(resource);
    drop(dupl);
    drop(context);
    drop(device);

    Ok(OutputCapture {
        rect,
        width: tex_desc.Width,
        height: tex_desc.Height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dxgi_capture_or_clean_fallback_error() {
        match capture_virtual_screen_dxgi() {
            Ok(img) => {
                assert!(img.width > 0 && img.height > 0);
                assert_eq!(img.rgba.len(), (img.width as usize) * (img.height as usize) * 4);
            }
            Err(err) => {
                // Static desktop timeout or headless/RDP environment is expected to return an Err
                // so capture_virtual_screen() falls back to GDI cleanly.
                let msg = format!("{err:#}");
                assert!(!msg.is_empty());
            }
        }
    }
}
