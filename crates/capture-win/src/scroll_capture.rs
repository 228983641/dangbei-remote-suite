use std::thread;
use std::time::Duration;

use anyhow::{Result, bail};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_WHEEL,
    MOUSEINPUT, SendInput, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

use crate::{CapturedImage, ScreenRect, capture_region};

/// Compute normalized SAD similarity (0.0 = identical, 255.0 = max diff) between
/// the bottom `overlap_h` rows of `top` and the top `overlap_h` rows of `bottom`,
/// ignoring left/right margins (e.g. scrollbars).
fn strip_mean_abs_diff(
    top: &CapturedImage,
    bottom: &CapturedImage,
    overlap_h: u32,
    x_start: u32,
    x_end: u32,
) -> f32 {
    let w = top.width as usize;
    let top_y0 = (top.height - overlap_h) as usize;
    let step_y = (overlap_h / 24).max(1) as usize;
    let step_x = ((x_end - x_start) / 64).max(1) as usize;

    let mut sum = 0u64;
    let mut count = 0u64;
    let mut dy = 0usize;
    while dy < overlap_h as usize {
        let ty = top_y0 + dy;
        let by = dy;
        let mut x = x_start as usize;
        while x < x_end as usize {
            let ti = (ty * w + x) * 4;
            let bi = (by * w + x) * 4;
            let dr = (top.rgba[ti] as i32 - bottom.rgba[bi] as i32).unsigned_abs() as u64;
            let dg = (top.rgba[ti + 1] as i32 - bottom.rgba[bi + 1] as i32).unsigned_abs() as u64;
            let db = (top.rgba[ti + 2] as i32 - bottom.rgba[bi + 2] as i32).unsigned_abs() as u64;
            sum += dr + dg + db;
            count += 3;
            x += step_x;
        }
        dy += step_y;
    }

    if count == 0 {
        255.0
    } else {
        sum as f32 / count as f32
    }
}

/// Check if two same-sized frames are effectively identical (end-of-scroll detection).
pub fn frames_nearly_identical(a: &CapturedImage, b: &CapturedImage) -> bool {
    if a.width != b.width || a.height != b.height {
        return false;
    }
    let margin = (a.width / 12).min(24);
    let x0 = margin.min(a.width.saturating_sub(1));
    let x1 = a.width.saturating_sub(margin).max(x0 + 1);
    strip_mean_abs_diff(a, b, a.height, x0, x1) < 1.8
}

/// Find the best vertical overlap height `h` (in pixels) where the bottom `h` rows of `top`
/// match the top `h` rows of `bottom`. Returns `Some((overlap_h, mean_abs_diff))`.
pub fn find_vertical_overlap(
    top: &CapturedImage,
    bottom: &CapturedImage,
    min_overlap: u32,
    max_overlap: u32,
) -> Option<(u32, f32)> {
    if top.width != bottom.width || top.width < 4 || top.height < 8 || bottom.height < 8 {
        return None;
    }
    let lo = min_overlap.max(8).min(top.height).min(bottom.height);
    let hi = max_overlap.min(top.height).min(bottom.height);
    if lo > hi {
        return None;
    }

    // Ignore scrollbar margin on right and thin border on left.
    let margin_l = (top.width / 20).min(12);
    let margin_r = (top.width / 10).min(28);
    let x0 = margin_l.min(top.width.saturating_sub(2));
    let x1 = top.width.saturating_sub(margin_r).max(x0 + 2).min(top.width);

    // Evaluate every integer overlap height using fast strided SAD so sharp 1px text/line
    // alignments are never missed by a coarse step.
    let mut best_h = lo;
    let mut best_err = f32::MAX;
    for cand in lo..=hi {
        let err = strip_mean_abs_diff(top, bottom, cand, x0, x1);
        if err < best_err {
            best_err = err;
            best_h = cand;
        }
    }

    // Require strong match (< 12.0 mean channel diff out of 255).
    if best_err <= 12.0 {
        Some((best_h, best_err))
    } else {
        None
    }
}

/// Sequentially stitch vertically scrolled frames into a single tall `CapturedImage`.
pub fn stitch_vertical_frames(frames: &[CapturedImage]) -> Result<CapturedImage> {
    if frames.is_empty() {
        bail!("no frames to stitch");
    }
    let w = frames[0].width;
    let origin_x = frames[0].origin_x;
    let origin_y = frames[0].origin_y;
    let row_bytes = (w as usize) * 4;

    let mut stitched_rgba = frames[0].rgba.clone();
    let mut stitched_h = frames[0].height;
    let mut prev = &frames[0];

    for cur in &frames[1..] {
        if cur.width != w {
            continue;
        }
        if frames_nearly_identical(prev, cur) {
            continue;
        }

        // Detect & skip a webpage Sticky Header (identical top rows between consecutive frames)
        let max_sticky = (cur.height / 4).min(prev.height / 4);
        let mut sticky_h = 0u32;
        while sticky_h < max_sticky {
            let p_off = (sticky_h as usize) * row_bytes;
            let c_off = (sticky_h as usize) * row_bytes;
            let mut diff_sum = 0u64;
            let step = (w as usize / 24).max(1);
            let mut samples = 0u64;
            let mut x = 0usize;
            while x < w as usize {
                let po = p_off + x * 4;
                let co = c_off + x * 4;
                diff_sum += (prev.rgba[po] as i32 - cur.rgba[co] as i32).unsigned_abs() as u64
                    + (prev.rgba[po + 1] as i32 - cur.rgba[co + 1] as i32).unsigned_abs() as u64
                    + (prev.rgba[po + 2] as i32 - cur.rgba[co + 2] as i32).unsigned_abs() as u64;
                samples += 3;
                x += step;
            }
            if samples > 0 && diff_sum / samples <= 2 {
                sticky_h += 1;
            } else {
                break;
            }
        }

        let effective_cur = if sticky_h >= 12 && sticky_h + 16 < cur.height {
            let start = (sticky_h as usize) * row_bytes;
            CapturedImage::new(
                cur.width,
                cur.height - sticky_h,
                cur.origin_x,
                cur.origin_y + sticky_h as i32,
                cur.rgba[start..].to_vec(),
            )
            .ok()
        } else {
            None
        };
        let cur_ref = effective_cur.as_ref().unwrap_or(cur);

        let min_ov = (cur_ref.height / 12).max(12);
        let max_ov = cur_ref.height.saturating_sub(4).max(min_ov);
        let overlap = match find_vertical_overlap(prev, cur_ref, min_ov, max_ov) {
            Some((h, _)) => h,
            None => {
                // Avoid blind duplication if overlap failed on a bad/too-fast scroll step
                continue;
            }
        };

        let append_rows = cur_ref.height.saturating_sub(overlap);
        if append_rows == 0 {
            continue;
        }
        let start_byte = (overlap as usize) * row_bytes;
        stitched_rgba.extend_from_slice(&cur_ref.rgba[start_byte..]);
        stitched_h = stitched_h.saturating_add(append_rows);
        prev = cur;
    }

    CapturedImage::new(w, stitched_h, origin_x, origin_y, stitched_rgba)
}

fn send_scroll_wheel(delta: i32) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: delta as u32,
                dwFlags: MOUSE_EVENT_FLAGS(MOUSEEVENTF_WHEEL.0),
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

/// Automatically scroll inside `region` via `SendInput` mouse wheel and stitch all captured frames
/// until end-of-page, `max_steps`, or user presses `Esc`.
pub fn run_scroll_capture(
    region: ScreenRect,
    max_steps: usize,
    step_delay_ms: u64,
) -> Result<CapturedImage> {
    let norm = region.normalized();
    if norm.width() < 16 || norm.height() < 16 {
        bail!("scroll capture region too small: {:?}", norm);
    }

    let cx = (norm.left + norm.right) / 2;
    let cy = (norm.top + norm.bottom) / 2;
    unsafe {
        let _ = SetCursorPos(cx, cy);
    }
    thread::sleep(Duration::from_millis(80));

    let mut frames = Vec::with_capacity(max_steps.min(32) + 1);
    let first = capture_region(norm)?;
    frames.push(first);

    let steps = max_steps.clamp(1, 40);
    let delay = Duration::from_millis(step_delay_ms.clamp(120, 1500));
    let mut stagnant = 0u32;

    for _ in 0..steps {
        let stop_down = (unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) } as u16 & 0x8000) != 0
            || (unsafe { GetAsyncKeyState(VK_RETURN.0 as i32) } as u16 & 0x8000) != 0;
        if stop_down {
            break;
        }
        send_scroll_wheel(-360);
        thread::sleep(delay);

        let next = capture_region(norm)?;
        if let Some(prev) = frames.last() {
            if frames_nearly_identical(prev, &next) {
                stagnant += 1;
                if stagnant >= 2 {
                    break;
                }
                continue;
            }
        }
        stagnant = 0;
        frames.push(next);
    }

    stitch_vertical_frames(&frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_synthetic_page(w: u32, total_h: u32) -> CapturedImage {
        let mut rgba = vec![0u8; (w as usize) * (total_h as usize) * 4];
        for y in 0..total_h {
            // Distinct non-repeating horizontal band signature per row
            let r = ((y * 7) % 251) as u8;
            let g = ((y * 13 + 37) % 251) as u8;
            let b = ((y * 29 + 91) % 251) as u8;
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                let stripe = ((x + y * 3) % 17 == 0) as u8 * 40;
                rgba[idx] = r.saturating_add(stripe);
                rgba[idx + 1] = g.saturating_sub(stripe / 2);
                rgba[idx + 2] = b;
                rgba[idx + 3] = 255;
            }
        }
        CapturedImage::new(w, total_h, 0, 0, rgba).unwrap()
    }

    #[test]
    fn stitches_overlapping_scroll_frames_accurately_and_skips_duplicates() {
        let page = make_synthetic_page(120, 260);
        let f1 = page.crop(ScreenRect::new(0, 0, 120, 120)).unwrap();
        let f2 = page.crop(ScreenRect::new(0, 70, 120, 190)).unwrap(); // 50px overlap
        let f3 = page.crop(ScreenRect::new(0, 140, 120, 260)).unwrap(); // 50px overlap
        let f3_dup = f3.clone();

        let (ov12, err12) = find_vertical_overlap(&f1, &f2, 16, 100).expect("overlap 1-2");
        assert_eq!(ov12, 50);
        assert!(err12 < 1.0);

        let stitched = stitch_vertical_frames(&[f1, f2, f3, f3_dup]).expect("stitch");
        assert_eq!(stitched.width, 120);
        assert_eq!(stitched.height, 260);
        assert_eq!(stitched.rgba, page.rgba);

        // Narrow 1px/2px images must return None cleanly instead of panicking
        let narrow = CapturedImage::from_solid(1, 32, 0, 0, [10, 20, 30, 255]).unwrap();
        assert!(find_vertical_overlap(&narrow, &narrow, 8, 24).is_none());
    }
}
