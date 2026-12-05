//! Remembered state between runs, stored as JSON in the user config dir
//! (%APPDATA%\RadioFreeMareep on Windows, ~/.config/RadioFreeMareep on Linux).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub browse_dir: Option<PathBuf>,
    pub playlist_dir: Option<PathBuf>,
    pub last_playlist: Option<PathBuf>,
    pub search_root: Option<PathBuf>,
    pub window_size: Option<[f32; 2]>,
}

fn path() -> Option<PathBuf> {
    Some(
        dirs::config_dir()?
            .join("RadioFreeMareep")
            .join("config.json"),
    )
}

impl Config {
    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Best effort: failing to remember settings shouldn't bother the user.
    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, s);
        }
    }
}
