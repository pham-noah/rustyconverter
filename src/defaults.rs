//! What was chosen last, kept the way rustyfiles keeps its convert defaults
//! (`crates/rf-app/src/convert_defaults.rs`, MIT): each format's rows — picture quality and
//! largest side, the bitrate, video quality and resolution, the CSV separator — under the
//! format's own name, in one small JSON file. The next window opens on the same format and the
//! same rows, so Enter converts the way it did last time without a trip through the chips.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rc_core::{Options, Target};
use rf_convert::VideoQuality;

/// A longest-side row: never set, the source's own size, or a cap in pixels. Three states, so
/// "Original" stays a kept choice and is not read back as a missing row.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    Unset,
    Original,
    /// The cap, in pixels (`{"px": 1920}`).
    Px(u32),
}

/// What happens to a picture's camera notes, as the defaults file spells it.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetaRow {
    Strip,
    NoPlace,
    Keep,
}

/// The rows of one format. `None` is a row that was never set.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Rows {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<u8>,
    #[serde(default)]
    pub side: Side,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_quality: Option<u8>,
    #[serde(default)]
    pub video_side: Side,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub semicolon: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_json: Option<bool>,
    /// What happens to the camera notes in a picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<MetaRow>,
    /// A PDF's every page instead of the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub all_pages: Option<bool>,
}

impl Side {
    fn of(side: Option<u32>) -> Side {
        match side {
            Some(px) => Side::Px(px),
            None => Side::Original,
        }
    }
    fn or_current(self, current: Option<u32>) -> Option<u32> {
        match self {
            Side::Unset => current,
            Side::Original => None,
            Side::Px(px) => Some(px),
        }
    }
}

impl Rows {
    /// The rows that bear on `target`, read out of the current options.
    pub fn capture(target: Target, options: &Options) -> Rows {
        let mut rows = Rows::default();
        match target {
            Target::Picture(_) => {
                rows.quality = Some(options.picture.quality);
                rows.side = Side::of(options.picture.max_side);
                rows.metadata = Some(match options.picture.metadata {
                    rf_convert::Metadata::Remove => MetaRow::Strip,
                    rf_convert::Metadata::KeepWithoutLocation => MetaRow::NoPlace,
                    rf_convert::Metadata::Keep => MetaRow::Keep,
                });
            }
            Target::Audio(_) | Target::Video(_) => {
                rows.bitrate_kbps = Some(options.audio.bitrate_kbps);
            }
            _ => {}
        }
        if matches!(target, Target::Video(_)) {
            rows.video_quality = Some(video_index(options.video.quality));
            rows.video_side = Side::of(options.video.short_side);
        }
        if matches!(target, Target::Table(_)) {
            rows.semicolon = Some(options.table.semicolon);
            rows.compact_json = Some(options.table.compact_json);
        }
        if matches!(target, Target::Document(_)) {
            rows.all_pages = Some(options.pdf.all_pages);
        }
        rows
    }

    /// Writes the kept rows back into the options the app converts with.
    pub fn apply(self, target: Target, options: &mut Options) {
        if let Some(q) = self.quality {
            options.picture.quality = q;
        }
        options.picture.max_side = self.side.or_current(options.picture.max_side);
        if let Some(kbps) = self.bitrate_kbps {
            options.audio.bitrate_kbps = kbps;
        }
        if let Some(q) = self.video_quality {
            options.video.quality = video_of(q);
        }
        options.video.short_side = self.video_side.or_current(options.video.short_side);
        if let Some(semi) = self.semicolon {
            options.table.semicolon = semi;
        }
        if let Some(one) = self.compact_json {
            options.table.compact_json = one;
        }
        if let Some(mode) = self.metadata {
            options.picture.metadata = match mode {
                MetaRow::NoPlace => rf_convert::Metadata::KeepWithoutLocation,
                MetaRow::Keep => rf_convert::Metadata::Keep,
                MetaRow::Strip => rf_convert::Metadata::Remove,
            };
        }
        if let Some(all) = self.all_pages {
            options.pdf.all_pages = all;
        }
        _ = target;
    }
}

pub fn video_index(q: VideoQuality) -> u8 {
    match q {
        VideoQuality::Low => 0,
        VideoQuality::Medium => 1,
        VideoQuality::High => 2,
    }
}

pub fn video_of(index: u8) -> VideoQuality {
    match index {
        0 => VideoQuality::Low,
        2 => VideoQuality::High,
        _ => VideoQuality::Medium,
    }
}

/// Every kept format and the one used last.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Defaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    #[serde(default)]
    pub rows: BTreeMap<String, Rows>,
    /// The formats picked together, by family ("Pictures", "Sound" ...): the next picture
    /// selection opens on the same set, so one Enter writes them all again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub picked: BTreeMap<String, Vec<String>>,
}

/// Where the defaults live beside the window's own look: `%APPDATA%\rustyconverter`.
pub fn path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA").map(PathBuf::from)?;
    Some(base.join("rustyconverter").join("defaults.json"))
}

/// Reads the kept defaults; a missing or unreadable file is a first run, not an error.
pub fn load() -> Defaults {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

impl Defaults {
    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(p, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rf_convert::{PictureFormat, TableFormat, VideoTarget};

    #[test]
    fn the_rows_round_trip_through_the_file_and_the_video_quality_keeps_its_place() {
        let mut options = Options::default();
        options.picture.quality = 95;
        options.picture.max_side = Some(1920);
        options.audio.bitrate_kbps = 320;
        options.video.quality = VideoQuality::High;
        options.video.short_side = Some(720);
        options.table.semicolon = true;

        let picture = Rows::capture(Target::Picture(PictureFormat::Jpeg), &options);
        let video = Rows::capture(Target::Video(VideoTarget::Mp4H264), &options);
        let table = Rows::capture(Target::Table(TableFormat::Csv), &options);
        let mut defaults = Defaults { last: Some("JPEG".into()), ..Defaults::default() };
        defaults.rows.insert("JPEG".into(), picture);
        defaults.rows.insert("MP4 (H.264)".into(), video);
        defaults.rows.insert("CSV".into(), table);
        defaults.picked.insert("Pictures".into(), vec!["JPEG".into(), "WebP".into()]);

        let text = serde_json::to_string(&defaults).expect("serialises");
        let back: Defaults = serde_json::from_str(&text).expect("reads back");
        assert_eq!(back.last.as_deref(), Some("JPEG"));
        assert_eq!(back.rows["JPEG"], picture);
        assert_eq!(back.rows["MP4 (H.264)"], video);
        assert_eq!(back.rows["CSV"], table);
        assert_eq!(back.picked["Pictures"], vec!["JPEG".to_string(), "WebP".to_string()], "the picked set is kept per family");

        // into a fresh options set: every kept row lands where it came from
        let mut fresh = Options::default();
        for (i, t) in [Target::Picture(PictureFormat::Jpeg), Target::Video(VideoTarget::Mp4H264), Target::Table(TableFormat::Csv)]
            .into_iter()
            .enumerate()
        {
            let key = ["JPEG", "MP4 (H.264)", "CSV"][i];
            back.rows[key].apply(t, &mut fresh);
        }
        assert_eq!(fresh.picture.quality, 95);
        assert_eq!(fresh.picture.max_side, Some(1920));
        assert_eq!(fresh.audio.bitrate_kbps, 320);
        assert_eq!(fresh.video.quality, VideoQuality::High);
        assert_eq!(fresh.video.short_side, Some(720));
        assert!(fresh.table.semicolon);
        assert_eq!(video_of(video_index(VideoQuality::Medium)), VideoQuality::Medium);
    }

    #[test]
    fn a_first_run_has_no_defaults_and_original_is_kept_as_a_row() {
        let d = Defaults::default();
        assert!(d.rows.is_empty() && d.last.is_none() && d.picked.is_empty());
        // a file kept before picked sets existed still loads: the new key is optional
        let legacy: Defaults = serde_json::from_str(r#"{"last":"JPEG","rows":{"JPEG":{"quality":90}}}"#).expect("reads back");
        assert_eq!(legacy.last.as_deref(), Some("JPEG"));
        assert!(legacy.picked.is_empty());
        let mut options = Options::default();
        options.picture.max_side = None;
        let rows = Rows::capture(Target::Picture(PictureFormat::Png), &options);
        assert_eq!(rows.side, Side::Original, "Original is a row, not a missing one");
        let text = serde_json::to_string(&rows).unwrap();
        let back: Rows = serde_json::from_str(&text).unwrap();
        assert_eq!(back.side, Side::Original);
        let mut other = Options::default();
        other.picture.max_side = Some(3840);
        back.apply(Target::Picture(PictureFormat::Png), &mut other);
        assert_eq!(other.picture.max_side, None);
    }
}
