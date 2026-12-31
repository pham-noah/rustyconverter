//! The window's own settings, beside `defaults.json`: where results go, what happens to a file
//! already at the result's name, which folder is watched, and whether a long batch ends with a
//! notification. A missing or unreadable file is a first run with the plain defaults.

use std::path::{Path, PathBuf};

use crate::place::Overwrite;

/// How many output folders the Save row keeps at hand.
pub const RECENT_OUT: usize = 3;

/// A named set of options the user kept, for one family: the chips in Settings save it and the
/// options row beside a file puts it back.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Preset {
    pub name: String,
    pub family: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<u8>,
    /// None inside a preset means "Original" (the preset always carries this row).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub largest: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_quality: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_pages: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Where results go: `None` is beside the source.
    pub out: Option<PathBuf>,
    pub overwrite: Overwrite,
    /// Files that land in this folder are queued and converted as they arrive.
    pub watch: Option<PathBuf>,
    /// A desktop notification when a batch that took a while finishes.
    pub notify: bool,
    /// The window's theme: None follows look.json or Windows, else "light", "dark" or "black".
    pub theme: Option<String>,
    /// Named option sets per family, saved from Settings and put back from the options row.
    pub presets: Vec<Preset>,
    /// The output folders used last, most recent first. The Save row offers them as chips.
    pub recent: Vec<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            out: None,
            overwrite: Overwrite::KeepBoth,
            watch: None,
            notify: false,
            theme: None,
            presets: Vec::new(),
            recent: Vec::new(),
        }
    }
}

/// `%APPDATA%\rustyconverter\settings.json`, next to `defaults.json`.
pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA").map(PathBuf::from)?;
    Some(base.join("rustyconverter").join("settings.json"))
}

pub fn load() -> Settings {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

impl Settings {
    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, text);
        }
    }

    /// Puts `dir` at the front of the recent output folders, once each, keeping the last few.
    pub fn remember_out(&mut self, dir: &Path) {
        self.recent.retain(|d| d != dir);
        self.recent.insert(0, dir.to_path_buf());
        self.recent.truncate(RECENT_OUT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_an_old_file_loads_with_defaults() {
        let s = Settings {
            out: Some(PathBuf::from(r"C:\out")),
            overwrite: Overwrite::Recycle,
            watch: Some(PathBuf::from(r"C:\drop")),
            notify: true,
            theme: Some("light".into()),
            presets: vec![Preset {
                name: "Pictures 1".into(),
                family: "Pictures".into(),
                quality: Some(85),
                largest: Some(1920),
                bitrate_kbps: None,
                video_quality: None,
                video_size: None,
                metadata: Some("noplace".into()),
                all_pages: None,
            }],
            recent: vec![PathBuf::from(r"C:\out")],
        };
        let text = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back, s);

        // written before some fields existed: the rest takes the plain defaults
        let old: Settings = serde_json::from_str(r#"{"notify":true}"#).unwrap();
        assert!(old.notify);
        assert_eq!(old.out, None);
        assert_eq!(old.overwrite, Overwrite::KeepBoth);
        assert_eq!(old.watch, None);
        assert_eq!(Settings::default().overwrite, Overwrite::KeepBoth);
    }

    #[test]
    fn the_recent_output_folders_keep_the_newest_three_once_each() {
        let dir = |name: &str| PathBuf::from(r"C:\out").join(name);
        let mut s = Settings::default();
        for name in ["a", "b", "c", "b", "d"] {
            s.remember_out(&dir(name));
        }
        assert_eq!(s.recent, vec![dir("d"), dir("b"), dir("c")], "a repeat use moves a folder to the front and the oldest drops off");
        let text = serde_json::to_string(&s).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back.recent, s.recent);
        let old: Settings = serde_json::from_str(r#"{"out":"C:\\out"}"#).unwrap();
        assert!(old.recent.is_empty(), "a settings file from before the list existed has none");
    }
}
