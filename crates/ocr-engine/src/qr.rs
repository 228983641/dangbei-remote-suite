use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QrCodeResult {
    pub content: String,
    pub is_url: bool,
    /// Bounding rectangle `[x, y, width, height]` in source image pixels.
    pub bounds: [i32; 4],
}

/// Detect and decode all QR codes in an RGBA8 image using pure-Rust `rqrr`.
pub fn detect_qr_codes(rgba: &[u8], width: u32, height: u32) -> Vec<QrCodeResult> {
    if width < 8 || height < 8 {
        return Vec::new();
    }
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if rgba.len() < expected {
        return Vec::new();
    }

    let w = width as usize;
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, height as usize, |x, y| {
        let idx = (y * w + x) * 4;
        let r = rgba[idx] as u32;
        let g = rgba[idx + 1] as u32;
        let b = rgba[idx + 2] as u32;
        ((r * 77 + g * 150 + b * 29) >> 8) as u8
    });

    let grids = prepared.detect_grids();
    let mut results = Vec::new();

    for grid in grids {
        if let Ok((_meta, content)) = grid.decode() {
            let trimmed = content.trim().to_owned();
            if trimmed.is_empty() {
                continue;
            }
            let min_x = grid.bounds.iter().map(|p| p.x).min().unwrap_or(0);
            let min_y = grid.bounds.iter().map(|p| p.y).min().unwrap_or(0);
            let max_x = grid.bounds.iter().map(|p| p.x).max().unwrap_or(0);
            let max_y = grid.bounds.iter().map(|p| p.y).max().unwrap_or(0);
            let lower = trimmed.to_ascii_lowercase();
            let is_url = lower.starts_with("http://") || lower.starts_with("https://");
            results.push(QrCodeResult {
                content: trimmed,
                is_url,
                bounds: [
                    min_x,
                    min_y,
                    (max_x - min_x).max(1),
                    (max_y - min_y).max(1),
                ],
            });
        }
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use qrcode::{Color, QrCode};

    fn render_qr_rgba(payload: &str, scale: usize, quiet: usize) -> (Vec<u8>, u32, u32) {
        let code = QrCode::new(payload.as_bytes()).expect("encode synthetic QR");
        let dim = code.width();
        let total = (dim + quiet * 2) * scale;
        let mut rgba = vec![255u8; total * total * 4];
        for y in 0..dim {
            for x in 0..dim {
                if code[(x, y)] == Color::Dark {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let px = (x + quiet) * scale + dx;
                            let py = (y + quiet) * scale + dy;
                            let idx = (py * total + px) * 4;
                            rgba[idx] = 0;
                            rgba[idx + 1] = 0;
                            rgba[idx + 2] = 0;
                            rgba[idx + 3] = 255;
                        }
                    }
                }
            }
        }
        (rgba, total as u32, total as u32)
    }

    #[test]
    fn decodes_synthetic_url_qr_code() {
        let url = "https://github.com/228983641/dangbei-remote-suite";
        let (rgba, w, h) = render_qr_rgba(url, 6, 4);
        let found = detect_qr_codes(&rgba, w, h);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].content, url);
        assert!(found[0].is_url);
        assert!(found[0].bounds[2] > 0 && found[0].bounds[3] > 0);
    }

    #[test]
    fn decodes_synthetic_plain_text_qr_and_handles_blank_or_tiny_images() {
        let text = "Dangbei-v2.1.0-OK";
        let (rgba, w, h) = render_qr_rgba(text, 5, 4);
        let found = detect_qr_codes(&rgba, w, h);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].content, text);
        assert!(!found[0].is_url);

        // Blank white image yields no QR codes
        let blank = vec![255u8; 64 * 64 * 4];
        assert!(detect_qr_codes(&blank, 64, 64).is_empty());

        // Tiny / truncated buffers do not panic
        assert!(detect_qr_codes(&[0u8; 16], 2, 2).is_empty());
        assert!(detect_qr_codes(&[0u8; 16], 32, 32).is_empty());
    }
}
