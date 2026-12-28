use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::key_mapper::{
    default_button_actions, default_button_codes, default_button_double_actions,
    default_button_long_actions,
};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DATA_DIR_NAME: &str = "DangbeiRemoteSuite";
pub const LEGACY_DATA_DIR_NAME: &str = "DangbeiRemoteMic";

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Windows atomic rename failed: {0}")]
    WinMove(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureConfig {
    pub hotkey_region: String,
    pub hotkey_ocr: String,
    pub hotkey_translate: String,
    pub hotkey_repeat_last: String,
    pub hotkey_delayed: String,
    pub hotkey_scroll: String,
    pub hotkey_pin_clipboard: String,
    pub hotkey_selection_translate: String,
    pub hotkey_record_gif: String,
    pub delayed_secs: u32,
    pub gif_fps: u32,
    pub last_region: Option<[i32; 4]>,
    pub show_floating_popup: bool,
    pub save_dir: String,
    pub copy_to_clipboard: bool,
    pub auto_snap_windows: bool,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            hotkey_region: "ctrl+alt+a".to_owned(),
            hotkey_ocr: "ctrl+alt+o".to_owned(),
            hotkey_translate: "ctrl+alt+t".to_owned(),
            hotkey_repeat_last: String::new(),
            hotkey_delayed: String::new(),
            hotkey_scroll: String::new(),
            hotkey_pin_clipboard: String::new(),
            hotkey_selection_translate: "ctrl+alt+d".to_owned(),
            hotkey_record_gif: String::new(),
            delayed_secs: 3,
            gif_fps: 12,
            last_region: None,
            show_floating_popup: true,
            save_dir: String::new(),
            copy_to_clipboard: true,
            auto_snap_windows: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OcrConfig {
    pub engine: String,
    pub idle_unload_secs: u64,
    pub model_dir: String,
    pub model_mirror: String,
    pub winrt_lang: String,
    pub auto_copy_text: bool,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            engine: "auto".to_owned(),
            idle_unload_secs: 90,
            model_dir: String::new(),
            model_mirror: "huggingface".to_owned(),
            winrt_lang: "zh-Hans-CN".to_owned(),
            auto_copy_text: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TranslationConfig {
    pub provider: String,
    pub target_lang: String,
    pub llm_base_url: String,
    pub llm_api_key: String,
    pub llm_model: String,
    pub magpie_base_url: String,
    pub magpie_model: String,
    pub free_endpoint: String,
    pub fallback_to_free: bool,
}

impl Default for TranslationConfig {
    fn default() -> Self {
        Self {
            provider: "auto".to_owned(),
            target_lang: "zh-CN".to_owned(),
            llm_base_url: "https://api.openai.com/v1".to_owned(),
            llm_api_key: String::new(),
            llm_model: "gpt-4o-mini".to_owned(),
            magpie_base_url: "http://127.0.0.1:3425".to_owned(),
            magpie_model: "auto/gemini-4-argon".to_owned(),
            free_endpoint: "mymemory".to_owned(),
            fallback_to_free: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdaterConfig {
    pub github_repo: String,
}

impl Default for UpdaterConfig {
    fn default() -> Self {
        Self {
            github_repo: "228983641/dangbei-remote-suite".to_owned(),
        }
    }
}

/// Dual-PC LAN/Tailscale ultra-low-latency 16 kHz mono PCM voice relay configuration.
/// - `"off"`: local VB-Cable only (default)
/// - `"sender"`: main PC (connected to Dangbei Bluetooth remote) plays locally AND forwards PCM over UDP
/// - `"receiver"`: secondary PC listens on UDP and feeds received PCM directly into its local VB-Cable
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LanAudioConfig {
    pub mode: String,
    pub target_host: String,
    pub port: u16,
    pub token: String,
}

impl Default for LanAudioConfig {
    fn default() -> Self {
        Self {
            mode: "off".to_owned(),
            target_host: String::new(),
            port: 39821,
            token: "dangbei".to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub ime_preset: String,
    pub ime_mode_override: String,
    pub custom_hotkey: String,
    pub custom_mode: String,
    pub gain_db: f32,
    pub output_device: String,
    pub auto_start_service: bool,
    pub hide_to_tray_on_close: bool,
    pub swallow_f5: bool,
    pub auto_send_after_voice: bool,
    pub voice_stop_timeout_ms: u64,
    pub ai_key_mapping_enabled: bool,
    pub button_actions: BTreeMap<String, String>,
    pub button_double_actions: BTreeMap<String, String>,
    pub button_long_actions: BTreeMap<String, String>,
    pub button_codes: BTreeMap<String, String>,
    pub capture: CaptureConfig,
    pub ocr: OcrConfig,
    pub translation: TranslationConfig,
    pub updater: UpdaterConfig,
    pub lan_audio: LanAudioConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            ime_preset: "wetype".to_owned(),
            ime_mode_override: "auto".to_owned(),
            custom_hotkey: "lalt+z".to_owned(),
            custom_mode: "hold".to_owned(),
            gain_db: 14.0,
            output_device: String::new(),
            auto_start_service: true,
            hide_to_tray_on_close: true,
            swallow_f5: true,
            auto_send_after_voice: false,
            voice_stop_timeout_ms: 300,
            ai_key_mapping_enabled: true,
            button_actions: default_button_actions(),
            button_double_actions: default_button_double_actions(),
            button_long_actions: default_button_long_actions(),
            button_codes: default_button_codes(),
            capture: CaptureConfig::default(),
            ocr: OcrConfig::default(),
            translation: TranslationConfig::default(),
            updater: UpdaterConfig::default(),
            lan_audio: LanAudioConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn default_data_dir() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        base.join(DATA_DIR_NAME)
    }

    pub fn default_config_path() -> PathBuf {
        Self::default_data_dir().join("config.json")
    }

    pub fn default_legacy_config_path() -> Option<PathBuf> {
        std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join(LEGACY_DATA_DIR_NAME).join("config.json"))
    }

    pub fn load_default() -> Self {
        let path = Self::default_config_path();
        let legacy = Self::default_legacy_config_path();
        Self::load_from_paths(&path, legacy.as_deref())
    }

    /// Loads config from `path`, merging missing fields and nested maps with defaults.
    /// If `path` does not exist and `legacy_path` exists, performs a one-time read-only
    /// import of compatible legacy fields without modifying `legacy_path`.
    pub fn load_from_paths(path: &Path, legacy_path: Option<&Path>) -> Self {
        let mut cfg = Self::default();
        if path.exists() {
            if let Ok(raw) = fs::read_to_string(path) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                    cfg.merge_json_value(&val);
                }
            }
            return cfg;
        }

        if let Some(lp) = legacy_path {
            if lp.exists() {
                if let Ok(raw) = fs::read_to_string(lp) {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                        cfg.import_legacy_read_only(&val);
                    }
                }
            }
        }
        cfg
    }

    pub fn import_legacy_read_only(&mut self, legacy: &serde_json::Value) {
        let Some(obj) = legacy.as_object() else {
            return;
        };
        let allowed = [
            "ime_preset",
            "ime_mode_override",
            "custom_hotkey",
            "custom_mode",
            "gain_db",
            "output_device",
            "auto_start_service",
            "hide_to_tray_on_close",
            "swallow_f5",
            "auto_send_after_voice",
            "voice_stop_timeout_ms",
            "ai_key_mapping_enabled",
            "button_actions",
            "button_double_actions",
            "button_long_actions",
            "button_codes",
        ];
        let mut filtered = serde_json::Map::new();
        for key in allowed {
            if let Some(v) = obj.get(key) {
                filtered.insert(key.to_owned(), v.clone());
            }
        }
        self.merge_json_value(&serde_json::Value::Object(filtered));
    }

    /// Merges a partial JSON object onto `self`, preserving default keys inside nested maps
    /// (`button_actions`, `button_double_actions`, `button_long_actions`, `button_codes`)
    /// and nested config structs (`capture`, `ocr`, `translation`, `updater`).
    pub fn merge_json_value(&mut self, patch: &serde_json::Value) {
        let Ok(mut base_val) = serde_json::to_value(&*self) else {
            return;
        };
        merge_json_objects(&mut base_val, patch);
        if let Ok(updated) = serde_json::from_value::<AppConfig>(base_val) {
            *self = updated;
        }
    }

    pub fn save_default(&self) -> Result<(), ConfigError> {
        self.save_atomic(&Self::default_config_path())
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let json = serde_json::to_string_pretty(self)?;
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("config.json");
        let tmp_name = format!(".{file_name}.{}.tmp", std::process::id());
        let tmp_path = path.with_file_name(tmp_name);

        {
            let mut file = fs::File::create(&tmp_path)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
        }

        atomic_replace(&tmp_path, path)
    }
}

fn merge_json_objects(dst: &mut serde_json::Value, src: &serde_json::Value) {
    match (dst, src) {
        (serde_json::Value::Object(d_map), serde_json::Value::Object(s_map)) => {
            for (k, v) in s_map {
                match d_map.get_mut(k) {
                    Some(existing) if existing.is_object() && v.is_object() => {
                        merge_json_objects(existing, v);
                    }
                    _ => {
                        d_map.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        _ => {}
    }
}

#[cfg(windows)]
fn atomic_replace(src: &Path, dst: &Path) -> Result<(), ConfigError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let src_w: Vec<u16> = src.as_os_str().encode_wide().chain(Some(0)).collect();
    let dst_w: Vec<u16> = dst.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        MoveFileExW(
            PCWSTR(src_w.as_ptr()),
            PCWSTR(dst_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
        .map_err(|e| {
            let _ = fs::remove_file(src);
            ConfigError::WinMove(e.to_string())
        })
    }
}

#[cfg(not(windows))]
fn atomic_replace(src: &Path, dst: &Path) -> Result<(), ConfigError> {
    fs::rename(src, dst)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dangbei_cfg_test_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_match_spec() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.ime_preset, "wetype");
        assert_eq!(cfg.gain_db, 14.0);
        assert_eq!(cfg.translation.provider, "auto");
        assert_eq!(cfg.ocr.engine, "auto");
        assert_eq!(cfg.ocr.idle_unload_secs, 90);
        assert_eq!(cfg.capture.hotkey_region, "ctrl+alt+a");
        assert_eq!(cfg.updater.github_repo, "228983641/dangbei-remote-suite");
        assert_eq!(cfg.button_codes.len(), 14);
    }

    #[test]
    fn partial_load_merges_missing_defaults_and_nested_maps() {
        let dir = temp_dir("merge");
        let cfg_path = dir.join("config.json");
        fs::write(
            &cfg_path,
            r#"{
              "gain_db": 9.5,
              "button_codes": { "side_red": "kbd:0x99" },
              "translation": { "target_lang": "en" }
            }"#,
        )
        .unwrap();

        let loaded = AppConfig::load_from_paths(&cfg_path, None);
        assert_eq!(loaded.gain_db, 9.5);
        assert_eq!(loaded.button_codes.get("side_red").unwrap(), "kbd:0x99");
        assert_eq!(loaded.button_codes.get("voice").unwrap(), "kbd:0x3e");
        assert_eq!(loaded.translation.target_lang, "en");
        assert_eq!(loaded.translation.provider, "auto");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_save_and_readonly_legacy_import() {
        let dir = temp_dir("legacy");
        let suite_cfg = dir.join("suite").join("config.json");
        let legacy_cfg = dir.join("legacy").join("config.json");
        fs::create_dir_all(legacy_cfg.parent().unwrap()).unwrap();
        let legacy_json = r#"{"ime_preset":"doubao","gain_db":11.0,"port":18765,"button_codes":{"power":"kbd:0x77"}}"#;
        fs::write(&legacy_cfg, legacy_json).unwrap();

        let imported = AppConfig::load_from_paths(&suite_cfg, Some(&legacy_cfg));
        assert_eq!(imported.ime_preset, "doubao");
        assert_eq!(imported.gain_db, 11.0);
        assert_eq!(imported.button_codes.get("power").unwrap(), "kbd:0x77");
        assert_eq!(imported.button_codes.get("ok").unwrap(), "kbd:0x28");
        assert!(!suite_cfg.exists());
        assert_eq!(fs::read_to_string(&legacy_cfg).unwrap(), legacy_json);

        imported.save_atomic(&suite_cfg).unwrap();
        assert!(suite_cfg.exists());
        let reloaded = AppConfig::load_from_paths(&suite_cfg, Some(&legacy_cfg));
        assert_eq!(reloaded, imported);
        let _ = fs::remove_dir_all(&dir);
    }
}
