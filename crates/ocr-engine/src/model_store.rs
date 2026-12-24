use std::fs;
use std::io::{Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use core_proto::config::OcrConfig;
use serde::{Deserialize, Serialize};
use ureq::Agent;
use zip::ZipArchive;

use crate::OcrError;
use crate::rapid_ocr::RapidOcrEngine;

pub const ORT_DLL_NAME: &str = "onnxruntime.dll";
pub const DET_MODEL_NAME: &str = "ch_PP-OCRv4_det_infer.onnx";
pub const CLS_MODEL_NAME: &str = "ch_ppocr_mobile_v2.0_cls_infer.onnx";
pub const REC_MODEL_NAME: &str = "ch_PP-OCRv4_rec_infer.onnx";
pub const KEYS_FILE_NAME: &str = "ppocr_keys_v1.txt";

pub const ORT_VERSION: &str = "1.22.0";
pub const ORT_ZIP_URL: &str =
    "https://github.com/microsoft/onnxruntime/releases/download/v1.22.0/onnxruntime-win-x64-1.22.0.zip";
pub const ORT_ZIP_SHA256: &str =
    "174c616efc0271194488642a72f1a514e01487da4dfe84c49296d66e40ebe0da";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelMirror {
    HuggingFace,
    ModelScope,
}

impl Default for ModelMirror {
    fn default() -> Self {
        Self::HuggingFace
    }
}

impl ModelMirror {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "modelscope" | "ms" | "cn" => Self::ModelScope,
            _ => Self::HuggingFace,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSource {
    pub url: &'static str,
    pub sha256: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelAsset {
    pub file_name: &'static str,
    pub huggingface: ModelSource,
    pub modelscope: ModelSource,
}

impl ModelAsset {
    pub fn source_for(&self, mirror: ModelMirror) -> ModelSource {
        match mirror {
            ModelMirror::HuggingFace => self.huggingface,
            ModelMirror::ModelScope => self.modelscope,
        }
    }

    pub fn url_for(&self, mirror: ModelMirror) -> &'static str {
        self.source_for(mirror).url
    }

    pub fn matches_any_pinned_hash(&self, path: &Path) -> bool {
        verify_file_sha256(path, self.huggingface.sha256).is_ok()
            || verify_file_sha256(path, self.modelscope.sha256).is_ok()
    }
}

pub const MODEL_MANIFEST: &[ModelAsset] = &[
    ModelAsset {
        file_name: DET_MODEL_NAME,
        huggingface: ModelSource {
            url: "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_infer.onnx",
            sha256: "d2a7720d45a54257208b1e13e36a8479894cb74155a5efe29462512d42f49da9",
        },
        modelscope: ModelSource {
            url: "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/master/onnx/PP-OCRv4/det/ch_PP-OCRv4_det_mobile.onnx",
            sha256: "d2a7720d45a54257208b1e13e36a8479894cb74155a5efe29462512d42f49da9",
        },
    },
    ModelAsset {
        file_name: CLS_MODEL_NAME,
        huggingface: ModelSource {
            url: "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv1/ch_ppocr_mobile_v2.0_cls_infer.onnx",
            sha256: "e47acedf663230f8863ff1ab0e64dd2d82b838fceb5957146dab185a89d6215c",
        },
        modelscope: ModelSource {
            url: "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/master/onnx/PP-OCRv4/cls/ch_ppocr_mobile_v2.0_cls_mobile.onnx",
            sha256: "e47acedf663230f8863ff1ab0e64dd2d82b838fceb5957146dab185a89d6215c",
        },
    },
    ModelAsset {
        file_name: REC_MODEL_NAME,
        huggingface: ModelSource {
            url: "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_infer.onnx",
            sha256: "48fc40f24f6d2a207a2b1091d3437eb3cc3eb6b676dc3ef9c37384005483683b",
        },
        modelscope: ModelSource {
            url: "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/master/onnx/PP-OCRv4/rec/ch_PP-OCRv4_rec_mobile.onnx",
            sha256: "48fc40f24f6d2a207a2b1091d3437eb3cc3eb6b676dc3ef9c37384005483683b",
        },
    },
    ModelAsset {
        file_name: KEYS_FILE_NAME,
        huggingface: ModelSource {
            url: "https://raw.githubusercontent.com/PaddlePaddle/PaddleOCR/main/ppocr/utils/ppocr_keys_v1.txt",
            sha256: "a1c84d9bdb9ab29043c58896224d32941783eb821629618416dcb08f12886492",
        },
        modelscope: ModelSource {
            url: "https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/master/paddle/PP-OCRv4/rec/ch_PP-OCRv4_rec_mobile/ppocr_keys_v1.txt",
            sha256: "28b2362ad4ab2dc38769aa72feb535e3a9ddb3fd2a7585a05920e6393b1dc7f7",
        },
    },
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProgress {
    pub file: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub file_index: usize,
    pub total_files: usize,
}

#[derive(Debug, Clone)]
pub struct ModelStore {
    model_dir: PathBuf,
}

impl Default for ModelStore {
    fn default() -> Self {
        Self::new(None)
    }
}

impl ModelStore {
    pub fn default_model_dir() -> PathBuf {
        core_proto::config::AppConfig::default_data_dir()
            .join("models")
            .join("ppocr-v4")
    }

    pub fn new(model_dir: Option<&Path>) -> Self {
        let dir = match model_dir {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => Self::default_model_dir(),
        };
        Self { model_dir: dir }
    }

    pub fn from_ocr_config(cfg: &OcrConfig) -> Self {
        let trimmed = cfg.model_dir.trim();
        if trimmed.is_empty() {
            Self::default()
        } else {
            Self::new(Some(Path::new(trimmed)))
        }
    }

    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }

    pub fn ort_dll_path(&self) -> PathBuf {
        self.model_dir.join(ORT_DLL_NAME)
    }

    pub fn det_model_path(&self) -> PathBuf {
        self.model_dir.join(DET_MODEL_NAME)
    }

    pub fn cls_model_path(&self) -> PathBuf {
        self.model_dir.join(CLS_MODEL_NAME)
    }

    pub fn rec_model_path(&self) -> PathBuf {
        self.model_dir.join(REC_MODEL_NAME)
    }

    pub fn keys_path(&self) -> PathBuf {
        self.model_dir.join(KEYS_FILE_NAME)
    }

    pub fn required_paths(&self) -> [(&'static str, PathBuf); 5] {
        [
            (ORT_DLL_NAME, self.ort_dll_path()),
            (DET_MODEL_NAME, self.det_model_path()),
            (CLS_MODEL_NAME, self.cls_model_path()),
            (REC_MODEL_NAME, self.rec_model_path()),
            (KEYS_FILE_NAME, self.keys_path()),
        ]
    }

    pub fn missing_files(&self) -> Vec<String> {
        self.required_paths()
            .into_iter()
            .filter_map(|(name, path)| {
                let valid = fs::metadata(&path)
                    .map(|m| m.is_file() && m.len() > 0)
                    .unwrap_or(false);
                if valid { None } else { Some(name.to_owned()) }
            })
            .collect()
    }

    pub fn is_ready(&self) -> bool {
        self.missing_files().is_empty()
    }

    pub fn download_all<F>(&self, mirror: ModelMirror, mut on_progress: F) -> Result<(), OcrError>
    where
        F: FnMut(DownloadProgress),
    {
        fs::create_dir_all(&self.model_dir)?;
        let total_files = MODEL_MANIFEST.len() + 1;

        let agent: Agent = Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(300)))
            .build()
            .into();

        // 1. Download & SHA-256 verify PP-OCRv4 models + dictionary
        for (idx, asset) in MODEL_MANIFEST.iter().enumerate() {
            let dest = self.model_dir.join(asset.file_name);
            if file_nonempty(&dest) && asset.matches_any_pinned_hash(&dest) {
                continue;
            }

            let primary = asset.source_for(mirror);
            let secondary = match mirror {
                ModelMirror::HuggingFace => asset.modelscope,
                ModelMirror::ModelScope => asset.huggingface,
            };

            let mut last_err = None;
            let mut ok = false;
            for src in [primary, secondary] {
                match download_verified_file(
                    &agent,
                    src.url,
                    src.sha256,
                    &dest,
                    asset.file_name,
                    idx,
                    total_files,
                    &mut on_progress,
                ) {
                    Ok(()) => {
                        ok = true;
                        break;
                    }
                    Err(e) => {
                        last_err = Some(e);
                    }
                }
            }

            if !ok {
                return Err(last_err.unwrap_or_else(|| {
                    OcrError::Download(format!("failed to download {}", asset.file_name))
                }));
            }
        }

        // 2. Download, SHA-256 verify, and extract onnxruntime.dll v1.22.0
        let ort_dest = self.ort_dll_path();
        if !file_nonempty(&ort_dest) {
            let zip_tmp = self.model_dir.join(".onnxruntime-win-x64.zip.part");
            let dl_res = download_to_part_and_verify(
                &agent,
                ORT_ZIP_URL,
                ORT_ZIP_SHA256,
                &zip_tmp,
                ORT_DLL_NAME,
                MODEL_MANIFEST.len(),
                total_files,
                &mut on_progress,
            );
            if let Err(e) = dl_res {
                let _ = fs::remove_file(&zip_tmp);
                return Err(e);
            }

            let zip_file = fs::File::open(&zip_tmp)?;
            let extract_res = extract_onnxruntime_dll_from_zip(zip_file, &ort_dest);
            let _ = fs::remove_file(&zip_tmp);
            extract_res?;
        }

        // 3. Validate all 3 ONNX sessions + dictionary load cleanly before marking ready
        let validated = RapidOcrEngine::load(self)?;
        drop(validated);

        Ok(())
    }
}

fn file_nonempty(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

fn download_verified_file<F>(
    agent: &Agent,
    url: &str,
    expected_sha256: &str,
    dest: &Path,
    display_name: &str,
    file_index: usize,
    total_files: usize,
    on_progress: &mut F,
) -> Result<(), OcrError>
where
    F: FnMut(DownloadProgress),
{
    let tmp_path = dest.with_extension("part");
    if let Err(e) = download_to_part_and_verify(
        agent,
        url,
        expected_sha256,
        &tmp_path,
        display_name,
        file_index,
        total_files,
        on_progress,
    ) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    if dest.exists() {
        let _ = fs::remove_file(dest);
    }
    fs::rename(&tmp_path, dest)?;
    Ok(())
}

fn download_to_part_and_verify<F>(
    agent: &Agent,
    url: &str,
    expected_sha256: &str,
    tmp_path: &Path,
    display_name: &str,
    file_index: usize,
    total_files: usize,
    on_progress: &mut F,
) -> Result<(), OcrError>
where
    F: FnMut(DownloadProgress),
{
    let resp = agent
        .get(url)
        .header("User-Agent", "DangbeiRemoteSuite/0.1")
        .call()
        .map_err(|e| OcrError::Download(format!("{url}: {e}")))?;

    let total_bytes = resp
        .headers()
        .get("Content-Length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());

    let mut file = fs::File::create(tmp_path)?;
    let mut reader = resp.into_body().into_reader();
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded = 0u64;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        downloaded += n as u64;
        on_progress(DownloadProgress {
            file: display_name.to_owned(),
            downloaded_bytes: downloaded,
            total_bytes,
            file_index,
            total_files,
        });
    }
    file.flush()?;
    drop(file);

    if downloaded == 0 {
        return Err(OcrError::Download(format!("{url} returned empty body")));
    }

    verify_file_sha256(tmp_path, expected_sha256)?;
    Ok(())
}

pub fn extract_onnxruntime_dll_from_zip<R: Read + Seek>(
    reader: R,
    dest_dll: &Path,
) -> Result<(), OcrError> {
    if let Some(parent) = dest_dll.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let mut archive = ZipArchive::new(reader)?;
    let mut target_index = None;

    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let name_norm = entry.name()?.replace('\\', "/").to_ascii_lowercase();
        if name_norm.ends_with("/lib/onnxruntime.dll")
            || name_norm.ends_with("/native/onnxruntime.dll")
            || name_norm == "onnxruntime.dll"
        {
            target_index = Some(i);
            break;
        }
        if target_index.is_none() && name_norm.ends_with("/onnxruntime.dll") {
            target_index = Some(i);
        }
    }

    let idx = target_index.ok_or_else(|| {
        OcrError::Download("onnxruntime.dll not found inside ORT zip archive".to_owned())
    })?;

    let mut entry = archive.by_index(idx)?;
    let tmp_path = dest_dll.with_extension("dll.part");
    {
        let mut out = fs::File::create(&tmp_path)?;
        std::io::copy(&mut entry, &mut out)?;
        out.flush()?;
    }

    if dest_dll.exists() {
        let _ = fs::remove_file(dest_dll);
    }
    fs::rename(&tmp_path, dest_dll)?;
    Ok(())
}

pub fn extract_onnxruntime_dll_from_bytes(zip_bytes: &[u8], dest_dll: &Path) -> Result<(), OcrError> {
    extract_onnxruntime_dll_from_zip(Cursor::new(zip_bytes), dest_dll)
}

/// Compact pure-Rust FIPS 180-4 SHA-256 hasher (avoids extra workspace crate dependencies).
pub struct Sha256 {
    state: [u32; 8],
    bit_len: u64,
    buf: [u8; 64],
    buf_len: usize,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    const H0: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];

    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    pub fn new() -> Self {
        Self {
            state: Self::H0,
            bit_len: 0,
            buf: [0u8; 64],
            buf_len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.bit_len = self.bit_len.wrapping_add((data.len() as u64) * 8);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let block: [u8; 64] = data[..64].try_into().expect("64 bytes");
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&self.bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);

        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(Self::K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (s, v) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *s = s.wrapping_add(v);
        }
    }
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize()
}

pub fn sha256_hex(data: &[u8]) -> String {
    bytes_to_hex(&sha256_bytes(data))
}

pub fn sha256_file(path: &Path) -> Result<String, OcrError> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(bytes_to_hex(&hasher.finalize()))
}

pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> Result<(), OcrError> {
    let actual = sha256_file(path)?;
    let expected = expected_hex.trim().to_ascii_lowercase();
    if actual != expected {
        return Err(OcrError::HashMismatch {
            file: path.display().to_string(),
            expected,
            actual,
        });
    }
    Ok(())
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}
