use std::{fs, io, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::{graph, theme::Theme};

/// Display choices that persist between runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub graph: graph::Style,
    pub cards: bool,
    pub theme: Theme,
}

impl Settings {
    /// `$XDG_CONFIG_HOME/intervals-weeks/settings.json`, falling back to `~/.config`.
    fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("intervals-weeks").join("settings.json"))
    }

    /// Missing or unreadable settings fall back to the defaults.
    pub fn load() -> Self {
        Self::path()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let path = Self::path().ok_or_else(|| io::Error::other("no HOME for settings"))?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, serde_json::to_string_pretty(self)? + "\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_and_unknown_fields_fall_back_to_defaults() {
        let s: Settings = serde_json::from_str(r#"{"graph":"lines","extra":1}"#).unwrap();
        assert_eq!(
            s,
            Settings {
                graph: graph::Style::Lines,
                cards: false,
                theme: Theme::Classic,
            }
        );
        assert_eq!(
            serde_json::from_str::<Settings>("{}").unwrap(),
            Settings::default()
        );
    }
}
