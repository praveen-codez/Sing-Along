//! User choices from the tray menu, kept in
//! `%APPDATA%\Sing-Along\settings.json` between runs.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Position {
    #[default]
    Bottom,
    Top,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Size {
    Small,
    #[default]
    Medium,
    Large,
}

impl Size {
    pub fn scale(self) -> f32 {
        match self {
            Size::Small => 0.75,
            Size::Medium => 1.0,
            Size::Large => 1.35,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Background {
    None,
    Light,
    #[default]
    Medium,
    Dark,
}

impl Background {
    /// Opacity of the card behind the text.
    pub fn alpha(self) -> f32 {
        match self {
            Background::None => 0.0,
            Background::Light => 0.25,
            Background::Medium => 0.45,
            Background::Dark => 0.7,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub position: Position,
    pub size: Size,
    pub background: Background,
    /// Positive shows lyrics earlier.
    pub offset_ms: i64,
    pub audio_mode: bool,
    pub hidden: bool,
    /// The "Sing-Along is running" notification has been shown once.
    pub welcomed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            position: Position::Bottom,
            size: Size::Medium,
            background: Background::Medium,
            offset_ms: 0,
            audio_mode: false,
            hidden: false,
            welcomed: false,
        }
    }
}

impl Settings {
    fn path() -> Option<PathBuf> {
        let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("XDG_CONFIG_HOME"))?;
        Some(PathBuf::from(base).join("Sing-Along").join("settings.json"))
    }

    /// Loads saved settings; anything missing or unreadable uses defaults.
    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_or_partial_files_still_load() {
        let s: Settings = serde_json::from_str(r#"{"size":"large"}"#).unwrap();
        assert_eq!(s.size, Size::Large);
        assert_eq!(s.position, Position::Bottom);
    }
}
