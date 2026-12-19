use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub model_root: String,
    pub work_root: String,
    pub tools: ToolPaths,
    pub source_language: String,
    pub auto_fallback_language: String,
    pub picture_mode: String,
    pub image_enhancer: String,
    pub vision_api_url: String,
    pub vision_model: String,
    pub vision_api_key_env: String,
    pub ocr_dpi: u32,
    pub pdf_font_size: f64,
    pub replace_existing_output: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolPaths {
    pub pdfinfo: String,
    pub pdfimages: String,
    pub pdftotext: String,
    pub pdftoppm: String,
    pub tesseract: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            model_root: std::env::var_os("CT2_HOME")
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            work_root: default_data_dir()
                .join("work")
                .to_string_lossy()
                .into_owned(),
            tools: ToolPaths::default(),
            source_language: "auto".into(),
            auto_fallback_language: "hi".into(),
            picture_mode: "preserve_originals".into(),
            image_enhancer: String::new(),
            vision_api_url: String::new(),
            vision_model: "gemini-2.5-flash".into(),
            vision_api_key_env: "GEMINI_API_KEY".into(),
            ocr_dpi: 300,
            pdf_font_size: 12.0,
            replace_existing_output: false,
        }
    }
}

impl Default for ToolPaths {
    fn default() -> Self {
        Self {
            pdfinfo: "pdfinfo".into(),
            pdfimages: "pdfimages".into(),
            pdftotext: "pdftotext".into(),
            pdftoppm: "pdftoppm".into(),
            tesseract: "tesseract".into(),
        }
    }
}

pub fn config_file() -> Result<PathBuf, String> {
    let base = if let Some(path) = std::env::var_os("XDG_CONFIG_HOME") {
        PathBuf::from(path)
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".config")
    } else {
        std::env::current_exe()
            .map_err(|error| format!("Cannot locate application settings directory: {error}"))?
            .parent()
            .ok_or("Application executable has no parent directory")?
            .join("config")
    };

    Ok(base.join("kannada-pdf-studio").join("settings.json"))
}

pub fn load_from(path: &Path) -> Result<AppSettings, String> {
    if !path.exists() {
        return Ok(AppSettings::default());
    }
    let data = fs::read_to_string(path)
        .map_err(|error| format!("Cannot read settings file {}: {error}", path.display()))?;
    serde_json::from_str(&data)
        .map_err(|error| format!("Settings file {} is invalid: {error}", path.display()))
}

pub fn save_to(path: &Path, settings: &AppSettings) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or("Settings file path has no parent directory")?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("Cannot create settings directory: {error}"))?;
    let data = serde_json::to_vec_pretty(settings)
        .map_err(|error| format!("Cannot serialize settings: {error}"))?;
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, data)
        .map_err(|error| format!("Cannot write temporary settings: {error}"))?;
    fs::rename(&temporary, path).map_err(|error| format!("Cannot save settings file: {error}"))
}

fn default_data_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("XDG_DATA_HOME") {
        PathBuf::from(path).join("kannada-pdf-studio")
    } else if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("kannada-pdf-studio")
    } else {
        PathBuf::from("kannada-pdf-studio")
    }
}

#[cfg(test)]
mod tests {
    use super::{load_from, save_to, AppSettings};

    #[test]
    fn settings_round_trip_through_json() {
        let path =
            std::env::temp_dir().join(format!("kannada-pdf-settings-{}.json", std::process::id()));
        let settings = AppSettings {
            model_root: "/models/indictrans".into(),
            work_root: "/var/tmp/kannada-jobs".into(),
            ..AppSettings::default()
        };

        save_to(&path, &settings).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.model_root, settings.model_root);
        assert_eq!(loaded.work_root, settings.work_root);
        assert_eq!(loaded.tools.tesseract, settings.tools.tesseract);
        std::fs::remove_file(path).unwrap();
    }
}
