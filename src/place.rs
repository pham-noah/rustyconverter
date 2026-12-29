//! Where a converted file goes, and what happens to a file that is already there. The default is
//! rustyfiles' own way: beside the source, never replacing anything (a taken name gets ` (2)`).
//! An output folder takes the files instead, mirroring the folders they were dropped as, and a
//! file in the way can be replaced or sent to the Recycle Bin first.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use rc_core::Target;

/// Chosen in the window or on the command line: beside the source, or into one folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Place {
    #[default]
    Beside,
    Folder(PathBuf),
}

/// What happens when the file we would write is already there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Overwrite {
    /// The default: the new file gets the next free name, nothing is lost.
    #[default]
    KeepBoth,
    /// The old file is deleted.
    Replace,
    /// The old file is sent to the Recycle Bin, so it can still be brought back.
    Recycle,
}

impl Overwrite {
    /// Reads the word the command line takes: `keep`, `replace` or `recycle`.
    pub fn named(word: &str) -> Option<Overwrite> {
        match word.to_ascii_lowercase().as_str() {
            "keep" | "keep-both" => Some(Overwrite::KeepBoth),
            "replace" | "overwrite" => Some(Overwrite::Replace),
            "recycle" => Some(Overwrite::Recycle),
            _ => None,
        }
    }
}

/// The folder `source`'s result goes into. An output folder mirrors the folder the file was
/// dropped as: `photos/2023/a.png` dropped as the folder `photos` lands in `out/2023/`, and a
/// file dropped by itself lands straight in `out`. Beside the source is the source's own folder.
pub fn out_dir(source: &Path, place: &Place, root: Option<&Path>) -> PathBuf {
    match place {
        Place::Beside => source.parent().map(Path::to_path_buf).unwrap_or_default(),
        Place::Folder(base) => {
            let rel = root.and_then(|r| source.parent().and_then(|p| p.strip_prefix(r).ok())).filter(|rel| !rel.as_os_str().is_empty());
            match rel {
                Some(rel) => base.join(rel),
                None => base.clone(),
            }
        }
    }
}

/// Plans where `source` → `target` lands and claims the name so no two jobs of one batch pick
/// the same file. With [`Overwrite::KeepBoth`], and when another job of the batch already took
/// the name, a free `stem (2).ext`, `stem (3).ext` is chosen. With `Replace` or `Recycle` the
/// plain name is handed out; the caller retires whatever is there before the result is moved in.
pub fn plan(source: &Path, target: Target, place: &Place, root: Option<&Path>, overwrite: Overwrite, claimed: &mut HashSet<PathBuf>) -> PathBuf {
    let dir = out_dir(source, place, root);
    let name = rf_convert::target_name(source, target.ext());
    let first = dir.join(&name);
    // (the source is never the destination: converting a file to its own format with Replace
    // or Recycle would retire the original and leave the result in its place)
    if overwrite != Overwrite::KeepBoth && first != source && !claimed.contains(&first) {
        claimed.insert(first.clone());
        return first;
    }
    if !first.exists() && !claimed.contains(&first) {
        claimed.insert(first.clone());
        return first;
    }
    let stem = Path::new(&name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut n = 2u32;
    loop {
        let candidate = dir.join(format!("{stem} ({n}).{}", target.ext()));
        if !candidate.exists() && !claimed.contains(&candidate) {
            claimed.insert(candidate.clone());
            return candidate;
        }
        n += 1;
    }
}

/// Retires the file already at `dest` the way `mode` asks. `KeepBoth` never comes here.
pub fn retire(dest: &Path, mode: Overwrite) -> std::io::Result<()> {
    if mode == Overwrite::KeepBoth || !dest.exists() {
        return Ok(());
    }
    if mode == Overwrite::Recycle {
        // (the shell's delete wants a full path; a relative one is refused)
        let full = std::path::absolute(dest).unwrap_or_else(|_| dest.to_path_buf());
        if recycle(&full) {
            return Ok(());
        }
    }
    std::fs::remove_file(dest)
}

/// Moves a freshly written file to its planned spot, making the folders it needs. Across two
/// drives a rename fails, so it copies and removes the original instead.
pub fn move_into(produced: &Path, dest: &Path) -> std::io::Result<PathBuf> {
    if produced == dest {
        return Ok(dest.to_path_buf());
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::rename(produced, dest).is_ok() {
        return Ok(dest.to_path_buf());
    }
    std::fs::copy(produced, dest)?;
    let _ = std::fs::remove_file(produced);
    Ok(dest.to_path_buf())
}

/// Sends one file to the Recycle Bin (FOF_ALLOWUNDO: the shell's own undo). False when the shell
/// refused, and the caller then deletes the file the plain way.
#[cfg(windows)]
fn recycle(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW, SHFileOperationW};

    let mut from: Vec<u16> = path.as_os_str().encode_wide().collect();
    from.push(0);
    from.push(0);
    unsafe {
        let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
        op.wFunc = FO_DELETE;
        op.pFrom = from.as_ptr();
        op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16;
        SHFileOperationW(&mut op) == 0 && op.fAnyOperationsAborted == 0
    }
}

#[cfg(not(windows))]
fn recycle(_path: &Path) -> bool {
    false
}

/// The folder picker behind "Choose folder": Windows' own browse dialog, starting explain.
#[cfg(windows)]
pub fn pick_folder() -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
    use windows_sys::Win32::UI::Shell::{BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW, SHGetPathFromIDListW};

    let title: Vec<u16> = "Choose where converted files go\0".encode_utf16().collect();
    unsafe {
        // (the window's thread; a second call answers RPC_E_CHANGED_MODE and does no harm)
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let mut bi: BROWSEINFOW = std::mem::zeroed();
        bi.lpszTitle = title.as_ptr();
        bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
        let pidl = SHBrowseForFolderW(&bi);
        if pidl.is_null() {
            return None;
        }
        let mut buf = [0u16; 520];
        let ok = SHGetPathFromIDListW(pidl, buf.as_mut_ptr());
        CoTaskMemFree(pidl as *const std::ffi::c_void);
        if ok == 0 {
            return None;
        }
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
    }
}

#[cfg(not(windows))]
pub fn pick_folder() -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rf_convert::PictureFormat;

    #[test]
    fn an_output_folder_mirrors_the_dropped_folder_and_loose_files_land_in_the_folder() {
        let place = Place::Folder(PathBuf::from("out"));
        let root = Path::new("photos");
        assert_eq!(out_dir(Path::new("photos/2023/a.png"), &place, Some(root)), PathBuf::from("out/2023"));
        assert_eq!(out_dir(Path::new("photos/a.png"), &place, Some(root)), PathBuf::from("out"));
        assert_eq!(out_dir(Path::new("elsewhere/b.png"), &place, None), PathBuf::from("out"));
        assert_eq!(out_dir(Path::new("photos/2023/a.png"), &Place::Beside, Some(root)), PathBuf::from("photos/2023"));
    }

    #[test]
    fn a_taken_name_gets_the_next_free_one_and_the_batch_never_plans_a_name_twice() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path();
        let take = |name: &str| std::fs::write(out.join(name), b"old").unwrap();
        take("a.jpg");

        let place = Place::Folder(out.to_path_buf());
        let mut claimed = HashSet::new();
        let jpeg = Target::Picture(PictureFormat::Jpeg);
        // "a.jpg" is taken on disk: the first free name is "a (2).jpg" -- which for KeepBoth only
        // exists when a file has that name already, so write one and look again
        take("a (2).jpg");
        let first = plan(Path::new("x/a.png"), jpeg, &place, None, Overwrite::KeepBoth, &mut claimed);
        assert_eq!(first, out.join("a (3).jpg"));

        // the same source twice in one batch: the second job takes the next free name
        take("b.jpg");
        let mut claimed = HashSet::new();
        let b1 = plan(Path::new("x/b.png"), jpeg, &place, None, Overwrite::KeepBoth, &mut claimed);
        let b2 = plan(Path::new("y/b.png"), jpeg, &place, None, Overwrite::KeepBoth, &mut claimed);
        assert_eq!(b1, out.join("b (2).jpg"));
        assert_ne!(b1, b2);
    }

    #[test]
    fn replacing_takes_the_plain_name_and_keep_both_writes_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path();
        std::fs::write(out.join("c.jpg"), b"old").unwrap();
        let place = Place::Folder(out.to_path_buf());
        let mut claimed = HashSet::new();
        let jpeg = Target::Picture(PictureFormat::Jpeg);

        let dest = plan(Path::new("x/c.png"), jpeg, &place, None, Overwrite::Replace, &mut claimed);
        assert_eq!(dest, out.join("c.jpg"), "the existing file's name is the destination");
        retire(&dest, Overwrite::Replace).unwrap();
        assert!(!out.join("c.jpg").exists(), "Replace deleted it before the move");
        // a second job of the batch cannot also take "c.jpg"
        let other = plan(Path::new("y/c.png"), jpeg, &place, None, Overwrite::Replace, &mut claimed);
        assert_ne!(other, dest);

        // beside the source with KeepBoth: the name planned next to the source is plain when free
        let mut claimed = HashSet::new();
        let beside = Place::Beside;
        let copy = out.join("d.png");
        std::fs::write(&copy, b"x").unwrap();
        assert_eq!(plan(&copy, jpeg, &beside, None, Overwrite::KeepBoth, &mut claimed), out.join("d.jpg"));
    }

    #[test]
    fn the_source_is_never_the_destination_even_with_replace_or_recycle() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path();
        let source = out.join("clip.mp4");
        std::fs::write(&source, b"original").unwrap();
        let place = Place::Folder(out.to_path_buf());
        let mp4 = Target::Video(rf_convert::VideoTarget::Mp4H264);

        // converting a file to its own format: Replace must not name the source as the result
        let mut claimed = HashSet::new();
        let dest = plan(&source, mp4, &place, None, Overwrite::Replace, &mut claimed);
        assert_ne!(dest, source, "the original cannot be retired and overwritten by its own result");
        assert_eq!(dest, out.join("clip (2).mp4"));
        let mut claimed = HashSet::new();
        assert_eq!(plan(&source, mp4, &place, None, Overwrite::Recycle, &mut claimed), out.join("clip (2).mp4"));

        // the same when the source is one of several queued files: claimed up front keeps it safe
        let other = out.join("other.mp4");
        std::fs::write(&other, b"also mine").unwrap();
        let mut claimed: HashSet<PathBuf> = [source.clone(), other.clone()].into_iter().collect();
        let dest = plan(&source, mp4, &Place::Beside, None, Overwrite::Replace, &mut claimed);
        assert_eq!(dest, out.join("clip (2).mp4"));
        // nothing was retired on the way
        assert_eq!(std::fs::read(&source).unwrap(), b"original");
        assert_eq!(std::fs::read(&other).unwrap(), b"also mine");
    }

    #[test]
    fn a_moved_file_lands_in_a_made_folder_and_its_old_place_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let produced = dir.path().join("a.jpg");
        std::fs::write(&produced, b"new picture").unwrap();
        let dest = dir.path().join("out").join("deep").join("a.jpg");
        let landed = move_into(&produced, &dest).unwrap();
        assert_eq!(landed, dest);
        assert_eq!(std::fs::read(&dest).unwrap(), b"new picture");
        assert!(!produced.exists(), "the file beside the source is gone after the move");
    }
}
