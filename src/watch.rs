//! Watching a folder: files that land in it join the queue and convert as they arrive.
//!
//! No event API is used: the folder is listed once a second and compared with the last look.
//! What counts as a real arrival is [`wanted`], kept pure so it can be tested without a
//! filesystem event ever firing.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// How a path is compared: lowercased with backslashes, so `C:/Shots/A.PNG` and `c:\shots\a.png`
/// are one file. Without this an output written beside its source is never recognised as one of
/// our own and the watch would convert its own results for ever.
pub fn key(path: &Path) -> String {
    let s = path.to_string_lossy().replace('/', "\\").to_lowercase();
    s.strip_prefix("\\\\?\\").map(str::to_string).unwrap_or(s)
}

/// Is this a finished file worth queueing? Watchers are noisy: dotfiles, editor scratch, partly
/// downloaded files, folders that happen to be named like a format, and formats no reader takes
/// are all left alone.
pub fn wanted(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    if name.starts_with('.') || name.starts_with("~$") {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if [".part", ".partial", ".tmp", ".crdownload", ".download"].iter().any(|junk| lower.ends_with(junk)) {
        return false;
    }
    if !path.is_file() {
        return false;
    }
    rc_core::family_of(path).is_some()
}

/// One watched folder: the files it holds now, so `poll` can tell what is new.
pub struct Watch {
    pub dir: PathBuf,
    seen: HashSet<String>,
}

impl Watch {
    /// Starts watching `dir`; what is already in it is not a new arrival.
    pub fn start(dir: PathBuf) -> Watch {
        let mut watch = Watch { dir, seen: HashSet::new() };
        watch.seen = watch.now().iter().map(|p| key(p)).collect();
        watch
    }

    /// The files that appeared in the folder since the last poll, in name order. The folder is
    /// listed, not its subfolders: a deep tree would be walked every second for nothing.
    pub fn poll(&mut self) -> Vec<PathBuf> {
        let now = self.now();
        let seen = std::mem::take(&mut self.seen);
        let fresh: Vec<PathBuf> = now.iter().filter(|p| !seen.contains(&key(p))).cloned().collect();
        self.seen = now.iter().map(|p| key(p)).collect();
        fresh
    }

    fn now(&self) -> Vec<PathBuf> {
        let Ok(read) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut found: Vec<PathBuf> = read.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| wanted(p)).collect();
        found.sort();
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_compares_the_same_however_it_is_spelled() {
        assert_eq!(key(Path::new(r"C:\Shots\A.JPG")), key(Path::new("c:/shots/a.jpg")));
        assert_eq!(key(Path::new(r"\\?\C:\x.png")), key(Path::new(r"C:\x.png")));
    }

    #[test]
    fn only_finished_files_the_converter_reads_count() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("photo.png");
        std::fs::write(&photo, b"x").unwrap();
        assert!(wanted(&photo));
        for junk in ["photo.png.part", "photo.png.crdownload", ".photo.png", "~$photo.png", "notes.xyz"] {
            let p = dir.path().join(junk);
            std::fs::write(&p, b"x").unwrap();
            assert!(!wanted(&p), "{junk} should be ignored");
        }
        let shouting = dir.path().join("holiday.png");
        std::fs::create_dir(&shouting).unwrap();
        assert!(!wanted(&shouting), "a folder named like a format is still a folder");
        assert!(!wanted(&dir.path().join("missing.jpg")));
    }

    #[test]
    fn poll_answers_each_arrival_once_and_again_after_it_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("old.png"), b"x").unwrap();
        let mut watch = Watch::start(dir.path().to_path_buf());
        assert!(watch.poll().is_empty(), "what was there before is not an arrival");

        let new = dir.path().join("new.png");
        std::fs::write(&new, b"x").unwrap();
        assert_eq!(watch.poll(), vec![new.clone()]);
        assert!(watch.poll().is_empty(), "a file is only news once");
        std::fs::write(dir.path().join("a part.part"), b"x").unwrap();
        assert!(watch.poll().is_empty(), "half-written downloads wait");

        std::fs::remove_file(&new).unwrap();
        assert!(watch.poll().is_empty());
        std::fs::write(&new, b"x").unwrap();
        assert_eq!(watch.poll(), vec![new], "a file that comes back is a new arrival again");
    }
}
