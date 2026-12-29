//! User settings, stored as JSON in %APPDATA%\ShiftDrop\settings.json.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::catalog::WedgeId;
use crate::tools::Level;

/// Quality knobs the converters read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub jpg_quality: u8,
    pub webp_quality: u8,
    pub avif_quality: u8,
    pub heic_quality: u8,
    /// Default for one-shot Compress and for the compress window's first view.
    pub compress_level: Level,
    /// DPI for PDF pages rendered to images.
    pub pdf_dpi: u32,
    /// Use the GPU's video encoder when there is one.
    pub video_hw: bool,
    pub gif_fps: u32,
    pub gif_max_width: u32,
    pub mp3_kbps: u32,
    pub aac_kbps: u32,
    pub opus_kbps: u32,
    /// Runtime copy of `Settings.output_dir` for worker jobs (`None` = beside the original).
    #[serde(skip)]
    pub output_dir: Option<PathBuf>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            jpg_quality: 90,
            webp_quality: 85,
            avif_quality: 65,
            heic_quality: 80,
            compress_level: Level::Medium,
            pdf_dpi: 300,
            video_hw: true,
            gif_fps: 15,
            gif_max_width: 720,
            mp3_kbps: 256,
            aac_kbps: 256,
            opus_kbps: 160,
            output_dir: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Modifier {
    Shift,
    Ctrl,
    Alt,
    Off,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keys {
    pub convert: Modifier,
    pub tools: Modifier,
    pub actions: Modifier,
}

impl Default for Keys {
    fn default() -> Self {
        Keys { convert: Modifier::Shift, tools: Modifier::Ctrl, actions: Modifier::Alt }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Colourway {
    #[default]
    Apricot,
    /// The Windows accent colour.
    Accent,
    Mint,
    Lavender,
    Rose,
    Graphite,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub keys: Keys,
    pub theme: Theme,
    pub colourway: Colourway,
    pub sound: bool,
    /// Select the new files in Explorer when a job finishes.
    pub reveal: bool,
    /// None = beside the original.
    pub output_dir: Option<PathBuf>,
    /// Opens the wheel for the files selected in Explorer, e.g. "Ctrl+Alt+Space". Empty = off.
    pub hotkey: String,
    pub context_menu: bool,
    pub paused: bool,
    pub hidden: Vec<WedgeId>,
    pub prefs: Prefs,
    /// The welcome tour has been shown once.
    pub welcomed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            keys: Keys::default(),
            theme: Theme::System,
            colourway: Colourway::Apricot,
            sound: true,
            reveal: false,
            output_dir: None,
            hotkey: "Ctrl+Alt+Space".into(),
            context_menu: true,
            paused: false,
            hidden: vec![],
            prefs: Prefs::default(),
            welcomed: false,
        }
    }
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("ShiftDrop")
}

fn path() -> PathBuf {
    data_dir().join("settings.json")
}

impl Settings {
    /// Missing file = defaults. A file that doesn't parse is kept as settings.bad.json.
    pub fn load() -> Settings {
        let p = path();
        match std::fs::read_to_string(&p) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_else(|_| {
                let _ = std::fs::rename(&p, p.with_extension("bad.json"));
                Settings::default()
            }),
            Err(_) => Settings::default(),
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = path();
        std::fs::create_dir_all(p.parent().unwrap())?;
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_settings_file_missing_new_fields_still_loads() {
        let s: Settings = serde_json::from_str(r#"{"sound": false, "prefs": {"jpg_quality": 70}}"#).unwrap();
        assert!(!s.sound);
        assert_eq!(s.prefs.jpg_quality, 70);
        assert_eq!(s.prefs.webp_quality, 85);
        assert_eq!(s.keys.convert, Modifier::Shift);
    }
}
