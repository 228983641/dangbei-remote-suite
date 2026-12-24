use std::sync::OnceLock;
use std::time::Instant;

use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::Com::CoIncrementMTAUsage;
use windows::core::HSTRING;

use crate::{OcrError, OcrLine, OcrResult};

/// Process-wide MTA usage cookie so COM/WinRT stays initialized across all threads
/// without prematurely calling `CoUninitialize` while `OcrEngine` handles exist.
static MTA_COOKIE: OnceLock<Result<isize, String>> = OnceLock::new();

fn ensure_winrt_mta() -> Result<(), OcrError> {
    let res = MTA_COOKIE.get_or_init(|| {
        unsafe { CoIncrementMTAUsage() }
            .map(|cookie| cookie.0 as isize)
            .map_err(|e| format!("CoIncrementMTAUsage failed: {e}"))
    });
    match res {
        Ok(_) => Ok(()),
        Err(msg) => Err(OcrError::WinRt(msg.clone())),
    }
}

pub struct WinRtOcr {
    preferred_lang: String,
    engine: OcrEngine,
}

impl WinRtOcr {
    pub fn new(preferred_lang: impl Into<String>) -> Result<Self, OcrError> {
        ensure_winrt_mta()?;
        let lang_str = preferred_lang.into();
        let trimmed = if lang_str.trim().is_empty() {
            "zh-Hans-CN".to_owned()
        } else {
            lang_str.trim().to_owned()
        };

        let engine = create_winrt_engine(&trimmed)?;
        Ok(Self {
            preferred_lang: trimmed,
            engine,
        })
    }

    pub fn preferred_lang(&self) -> &str {
        &self.preferred_lang
    }

    pub fn recognizer_language(&self) -> Result<String, OcrError> {
        ensure_winrt_mta()?;
        let lang = self
            .engine
            .RecognizerLanguage()
            .map_err(|e| OcrError::WinRt(e.to_string()))?;
        let tag = lang
            .LanguageTag()
            .map_err(|e| OcrError::WinRt(e.to_string()))?;
        Ok(tag.to_string())
    }

    pub fn recognize_rgba(
        &self,
        rgba: &[u8],
        width: u32,
        height: u32,
    ) -> Result<OcrResult, OcrError> {
        let expected_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| OcrError::InvalidImage("image dimensions overflow".to_owned()))?;
        if width == 0 || height == 0 || rgba.len() != expected_len {
            return Err(OcrError::InvalidImage(format!(
                "expected {expected_len} RGBA bytes for {width}x{height}, got {}",
                rgba.len()
            )));
        }

        ensure_winrt_mta()?;
        let started = Instant::now();

        // Convert RGBA8 -> BGRA8 for Windows::Graphics::Imaging::BitmapPixelFormat::Bgra8
        let mut bgra = Vec::with_capacity(rgba.len());
        for px in rgba.chunks_exact(4) {
            bgra.push(px[2]);
            bgra.push(px[1]);
            bgra.push(px[0]);
            bgra.push(px[3]);
        }

        let writer = DataWriter::new().map_err(|e| OcrError::WinRt(e.to_string()))?;
        writer
            .WriteBytes(&bgra)
            .map_err(|e| OcrError::WinRt(e.to_string()))?;
        let buffer = writer
            .DetachBuffer()
            .map_err(|e| OcrError::WinRt(e.to_string()))?;

        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            width as i32,
            height as i32,
        )
        .map_err(|e| OcrError::WinRt(format!("CreateCopyFromBuffer failed: {e}")))?;

        let async_op = self
            .engine
            .RecognizeAsync(&bitmap)
            .map_err(|e| OcrError::WinRt(format!("RecognizeAsync start failed: {e}")))?;
        let winrt_result = async_op
            .get()
            .map_err(|e| OcrError::WinRt(format!("RecognizeAsync failed: {e}")))?;

        let mut lines = Vec::new();
        let winrt_lines = winrt_result
            .Lines()
            .map_err(|e| OcrError::WinRt(e.to_string()))?;
        let line_count = winrt_lines
            .Size()
            .map_err(|e| OcrError::WinRt(e.to_string()))?;

        for i in 0..line_count {
            let line = winrt_lines
                .GetAt(i)
                .map_err(|e| OcrError::WinRt(e.to_string()))?;
            let text = line
                .Text()
                .map_err(|e| OcrError::WinRt(e.to_string()))?
                .to_string();

            let bbox = compute_line_bbox(&line).unwrap_or([0, 0, width as i32, height as i32]);
            if !text.trim().is_empty() {
                lines.push(OcrLine {
                    text,
                    confidence: 1.0,
                    bbox,
                });
            }
        }

        let full_text = if !lines.is_empty() {
            lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            winrt_result
                .Text()
                .map_err(|e| OcrError::WinRt(e.to_string()))?
                .to_string()
        };

        let _ = bitmap.Close();

        Ok(OcrResult {
            text: full_text,
            lines,
            engine_used: "winrt".to_owned(),
            elapsed_ms: started.elapsed().as_millis() as u64,
        })
    }
}

fn create_winrt_engine(preferred_lang: &str) -> Result<OcrEngine, OcrError> {
    if !preferred_lang.is_empty() {
        if let Ok(lang) = Language::CreateLanguage(&HSTRING::from(preferred_lang)) {
            if OcrEngine::IsLanguageSupported(&lang).unwrap_or(false) {
                if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
                    return Ok(engine);
                }
            }
        }
    }

    OcrEngine::TryCreateFromUserProfileLanguages().map_err(|e| {
        OcrError::WinRt(format!(
            "failed to create WinRT OcrEngine for '{preferred_lang}' or user profile languages: {e}"
        ))
    })
}

fn compute_line_bbox(line: &windows::Media::Ocr::OcrLine) -> Option<[i32; 4]> {
    let words = line.Words().ok()?;
    let count = words.Size().ok()?;
    if count == 0 {
        return None;
    }

    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for i in 0..count {
        if let Ok(word) = words.GetAt(i) {
            if let Ok(rect) = word.BoundingRect() {
                min_x = min_x.min(rect.X);
                min_y = min_y.min(rect.Y);
                max_x = max_x.max(rect.X + rect.Width);
                max_y = max_y.max(rect.Y + rect.Height);
            }
        }
    }

    if !min_x.is_finite() || !min_y.is_finite() {
        return None;
    }

    Some([
        min_x.floor() as i32,
        min_y.floor() as i32,
        (max_x - min_x).ceil().max(1.0) as i32,
        (max_y - min_y).ceil().max(1.0) as i32,
    ])
}
