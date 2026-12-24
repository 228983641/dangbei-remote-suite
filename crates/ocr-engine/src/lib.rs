pub mod manager;
pub mod model_store;
pub mod qr;
pub mod rapid_ocr;
pub mod table;
pub mod winrt_ocr;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use manager::{IdleWatcherGuard, OcrManager};
pub use model_store::{DownloadProgress, MODEL_MANIFEST, ModelAsset, ModelMirror, ModelStore, ORT_ZIP_URL};
pub use qr::{QrCodeResult, detect_qr_codes};
pub use rapid_ocr::{RapidOcrEngine, TextBox, ctc_greedy_decode, extract_db_boxes, sort_text_boxes};
pub use table::{ocr_lines_to_csv, ocr_lines_to_markdown, reconstruct_table, table_to_csv, table_to_markdown};
pub use winrt_ocr::WinRtOcr;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrLine {
    pub text: String,
    pub confidence: f32,
    /// Bounding rectangle `[x, y, width, height]` in source image pixels.
    pub bbox: [i32; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrResult {
    pub text: String,
    pub lines: Vec<OcrLine>,
    pub engine_used: String,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OcrEngineMode {
    Auto,
    RapidOcrOnly,
    WinRtOnly,
}

impl Default for OcrEngineMode {
    fn default() -> Self {
        Self::Auto
    }
}

impl OcrEngineMode {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "rapid" | "rapidocr" | "rapid_ocr" | "rapid_ocr_only" | "onnx" => Self::RapidOcrOnly,
            "winrt" | "winrt_only" | "windows" => Self::WinRtOnly,
            _ => Self::Auto,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::RapidOcrOnly => "rapid_ocr_only",
            Self::WinRtOnly => "winrt_only",
        }
    }
}

#[derive(Debug, Error)]
pub enum OcrError {
    #[error("invalid image input: {0}")]
    InvalidImage(String),
    #[error("OCR models not ready in {model_dir}; missing: {missing:?}")]
    ModelsNotReady {
        model_dir: PathBuf,
        missing: Vec<String>,
    },
    #[error("ONNX Runtime error: {0}")]
    Ort(String),
    #[error("WinRT OCR error: {0}")]
    WinRt(String),
    #[error("model download failed: {0}")]
    Download(String),
    #[error("SHA-256 verification failed for {file}: expected {expected}, got {actual}")]
    HashMismatch {
        file: String,
        expected: String,
        actual: String,
    },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("ZIP archive error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("configuration error: {0}")]
    Config(String),
}
