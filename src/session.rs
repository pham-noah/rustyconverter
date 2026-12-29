//! The queue, on disk. Files still in the list when the window closes come back on the next
//! launch; results are not kept, because a converted file on disk is the result. The dropped
//! folder each walked file came from is kept with it, so an output folder can still mirror it.

use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Session {
    pub files: Vec<PathBuf>,
    /// Walked files' dropped folders.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub roots: HashMap<PathBuf, PathBuf>,
    /// The row that was selected, by path rather than by number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<PathBuf>,
}

/// `%APPDATA%\rustyconverter\session.json`, next to `defaults.json`.
pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA").map(PathBuf::from)?;
    Some(base.join("rustyconverter").join("session.json"))
}

impl Session {
    /// The queue as it was left, minus files that are gone (moved, deleted, a drive no longer
    /// plugged in): a stale entry would only fail at convert time.
    pub fn load() -> Session {
        let Some(p) = path() else { return Session::default() };
        let Ok(text) = std::fs::read_to_string(p) else { return Session::default() };
        let mut s: Session = serde_json::from_str(&text).unwrap_or_default();
        s.files.retain(|f| f.is_file());
        s.roots.retain(|f, _| s.files.contains(f));
        if s.selected.as_ref().is_some_and(|sel| !s.files.contains(sel)) {
            s.selected = None;
        }
        s
    }

    /// Writes the file aside and renames it over the old one, so a crash mid-write cannot leave
    /// a half-written queue for the next launch. An empty queue removes the file instead.
    pub fn save(&self) {
        let Some(p) = path() else { return };
        if self.files.is_empty() {
            let _ = std::fs::remove_file(&p);
            return;
        }
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let Ok(text) = serde_json::to_string_pretty(self) else { return };
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_round_trips_and_drops_what_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path().join("a.png");
        std::fs::write(&here, b"x").unwrap();
        let root = dir.path().to_path_buf();
        let mut roots = HashMap::new();
        roots.insert(here.clone(), root);
        let s = Session { files: vec![here.clone(), dir.path().join("gone.png")], roots, selected: Some(dir.path().join("gone.png")) };
        let text = serde_json::to_string(&s).unwrap();
        let mut back: Session = serde_json::from_str(&text).unwrap();
        assert_eq!(back.files.len(), 2);

        back.files.retain(|f| f.is_file());
        back.roots.retain(|f, _| back.files.contains(f));
        if back.selected.as_ref().is_some_and(|sel| !back.files.contains(sel)) {
            back.selected = None;
        }
        assert_eq!(back.files, vec![here.clone()], "only what is still there stays");
        assert_eq!(back.roots.get(&here), Some(&dir.path().to_path_buf()));
        assert!(back.selected.is_none());
    }

    #[test]
    fn an_empty_or_damaged_file_is_an_empty_queue() {
        assert!(Session::default().files.is_empty());
        let none: Session = serde_json::from_str("not json").unwrap_or_default();
        assert!(none.files.is_empty());
        let old: Session = serde_json::from_str(r#"{"files":["C:/a.png"]}"#).unwrap();
        assert_eq!(old.files, vec![PathBuf::from("C:/a.png")]);
        assert!(old.roots.is_empty() && old.selected.is_none(), "an older file loads with the fields it had");
    }
}
