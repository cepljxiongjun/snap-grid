//! Persistent user configuration saved as JSON in the OS config directory
//! (`%APPDATA%\snap-grid\config.json` on Windows, `~/.config/snap-grid/config.json` on Linux/macOS).

use std::path::PathBuf;

use core_ocr::VisionApiConfig;
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

/// Persisted SnapGrid OCR & UI preferences.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub use_vision_api: bool,
    pub ocr_enhance_image: bool,
    pub dark_mode: bool,
    pub vision_config: VisionApiConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            use_vision_api: false,
            ocr_enhance_image: true,
            dark_mode: false,
            vision_config: VisionApiConfig::default(),
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME"))
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(|h| PathBuf::from(h).join(".config"))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("snap-grid").join("config.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        match std::fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<Self>(&raw) {
                Ok(mut cfg) => {
                    // Auto-migrate retired DashScope `-latest` OCR aliases to stable IDs.
                    match cfg.vision_config.model.as_str() {
                        "qwen-vl-ocr-latest" => {
                            cfg.vision_config.model = "qwen-vl-ocr".to_owned();
                        }
                        "qwen-vl-max-latest" => {
                            cfg.vision_config.model = "qwen-vl-max".to_owned();
                        }
                        "qwen-vl-plus-latest" => {
                            cfg.vision_config.model = "qwen-vl-plus".to_owned();
                        }
                        _ => {}
                    }
                    // Fill from DASHSCOPE_API_KEY env var if saved key is blank.
                    if cfg.vision_config.api_key.trim().is_empty()
                        && let Ok(env_key) = std::env::var("DASHSCOPE_API_KEY")
                        && !env_key.trim().is_empty()
                    {
                        cfg.vision_config.api_key = env_key;
                    }
                    debug!(?path, "已加载 SnapGrid 本地配置");
                    cfg
                }
                Err(err) => {
                    warn!(?path, error = %err, "解析配置文件失败，使用默认配置");
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<PathBuf, String> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
        }
        let json =
            serde_json::to_string_pretty(self).map_err(|e| format!("序列化配置失败: {e}"))?;
        std::fs::write(&path, json).map_err(|e| format!("写入配置文件失败: {e}"))?;
        Ok(path)
    }
}
