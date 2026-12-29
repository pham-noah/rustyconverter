//! RustyConverter's conversion core: which files the converter takes, what each can become, and
//! the conversion itself. Pure Rust — the window and the command line both call it, and the
//! tests run without either.
//!
//! The format tables, the encoders and the writing of results are rustyfiles' own `rf-convert`
//! crate (MIT), the same converter its right-click menu and convert command use. What lives here
//! is the selection policy: a selection is grouped by family (pictures, video, text, tables,
//! sound, archives), and each group is offered what its files can become together.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use rf_convert::audio::{self, AudioReader, PcmSink};
use rf_convert::video::{self, VideoTarget};
use rf_convert::{
    AudioFormat, AudioOptions, DocFormat, Picture, PictureFormat, PictureOptions, TableFormat, TableOptions, TextFormat, VideoOptions,
};

pub const ID: &str = "rustyconverter";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The audio formats the pure core writes on its own. M4A is written by Windows' Media Foundation
/// encoder (`rf-win`), which the window and command line carry; it is offered when the platform
/// says so.
pub const AUDIO_TARGETS: [AudioFormat; 3] = [AudioFormat::Mp3, AudioFormat::Flac, AudioFormat::Wav];

/// What the machine offers that the pure core cannot know: the video encoders Media Foundation
/// reports (H.264 is always there), and whether Windows' AAC encoder can write M4A.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps {
    pub video: video::Encoders,
    pub m4a: bool,
}

impl Caps {
    /// What a Windows PC offers: AAC for M4A, and the encoders the caller found for video.
    pub fn windows(encoders: video::Encoders) -> Self {
        Caps { video: encoders, m4a: true }
    }
}

/// One format a selection can become. The family is part of the target because the same word
/// (`md`, `txt`, `html`, `m4a`, `mp3`, `gif`, `png`, `jpg`) means a different conversion for
/// different sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Picture(PictureFormat),
    Text(TextFormat),
    Table(TableFormat),
    Audio(AudioFormat),
    Document(DocFormat),
    Video(VideoTarget),
    Archive(rf_archive::Format),
}

impl Target {
    /// The extension the result gets, without the dot.
    pub fn ext(self) -> &'static str {
        match self {
            Target::Picture(f) => f.ext(),
            Target::Text(f) => f.ext(),
            Target::Table(f) => f.ext(),
            Target::Audio(f) => f.ext(),
            Target::Document(f) => f.ext(),
            Target::Video(f) => f.ext(),
            Target::Archive(f) => f.extension(),
        }
    }

    /// The name shown in the interface (a format's name is the same in every language).
    pub fn label(self) -> &'static str {
        match self {
            Target::Picture(f) => f.label(),
            Target::Text(f) => f.label(),
            Target::Table(f) => f.label(),
            Target::Audio(f) => f.label(),
            Target::Document(f) => f.label(),
            Target::Video(f) => f.label(),
            Target::Archive(f) => archive_label(f),
        }
    }
}

fn archive_label(f: rf_archive::Format) -> &'static str {
    match f {
        rf_archive::Format::Zip => "ZIP",
        rf_archive::Format::SevenZ => "7Z",
        rf_archive::Format::TarZst => "TAR.ZST",
        rf_archive::Format::Tar => "TAR",
        rf_archive::Format::TarGz => "TAR.GZ",
    }
}

/// The groups a selection is split into: one family of files, its targets, and the files that go
/// with them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Pictures,
    Video,
    Text,
    Tables,
    Sound,
    Archives,
}

impl Family {
    /// The heading the window puts over a family's formats.
    pub fn label(self) -> &'static str {
        match self {
            Family::Pictures => "Pictures",
            Family::Video => "Video",
            Family::Text => "Text",
            Family::Tables => "Tables",
            Family::Sound => "Sound",
            Family::Archives => "Archives",
        }
    }
}

/// One family's part of a selection.
#[derive(Clone, Debug)]
pub struct FamilyTargets {
    pub family: Family,
    pub targets: Vec<Target>,
    /// The selected files of this family; a click converts only these.
    pub files: Vec<PathBuf>,
}

/// What one source's conversion produced.
#[derive(Debug, Default)]
pub struct Converted {
    pub files: Vec<PathBuf>,
    /// What was not kept, in words for the person; empty when everything was.
    pub notes: Vec<String>,
}

/// How the formats are written, family by family. The defaults are what a plain click does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Options {
    pub picture: PictureOptions,
    pub audio: AudioOptions,
    pub table: TableOptions,
    pub video: VideoOptions,
}

/// The archive suffixes the converter takes as sources, as rustyfiles' file list does.
const ARCHIVE_SUFFIXES: [&str; 18] =
    [".zip", ".7z", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.zst", ".tzst", ".tar.bz2", ".tbz2", ".tbz", ".jar", ".apk", ".nupkg", ".vsix", ".rar", ".iso"];

/// The archives the converter writes itself.
const ARCHIVE_TARGETS: [rf_archive::Format; 3] = [rf_archive::Format::Zip, rf_archive::Format::SevenZ, rf_archive::Format::TarZst];

fn lower_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Whether `path` is an archive: its name ends like one, or it is the first part of a split one.
pub fn is_archive(path: &Path) -> bool {
    let n = lower_name(path);
    ARCHIVE_SUFFIXES.iter().any(|s| n.ends_with(s)) || rf_archive::is_numbered_tar_name(&n) || (n.ends_with(".001") && rf_archive::is_supported(path))
}

/// The family a single file belongs to, by its extension alone.
pub fn family_of(path: &Path) -> Option<Family> {
    let ext = rf_convert::ext_of(path);
    if rf_convert::is_picture(&ext) {
        Some(Family::Pictures)
    } else if video::is_video(&ext) {
        Some(Family::Video)
    } else if TextFormat::of_ext(&ext).is_some() || rf_convert::is_document_source(&ext) {
        Some(Family::Text)
    } else if TableFormat::reads(&ext) {
        Some(Family::Tables)
    } else if rf_convert::is_audio(&ext) {
        Some(Family::Sound)
    } else if is_archive(path) {
        Some(Family::Archives)
    } else {
        None
    }
}

/// The targets for a selection of one family. Empty when the files are mixed (one is no picture
/// with the other pictures) or nothing is known to convert them.
pub fn targets_for(paths: &[PathBuf]) -> Vec<Target> {
    targets_for_caps(paths, Caps::default())
}

/// [`targets_for`] with what the machine offers (an AAC encoder, video encoders).
pub fn targets_for_caps(paths: &[PathBuf], caps: Caps) -> Vec<Target> {
    if paths.is_empty() {
        return Vec::new();
    }
    let exts: Vec<String> = paths.iter().map(|p| rf_convert::ext_of(p)).collect();
    let refs: Vec<&str> = exts.iter().map(String::as_str).collect();

    // Pictures first, as rustyfiles does: every one at once must be a picture.
    let pictures = rf_convert::picture_targets(refs.iter().copied());
    if !pictures.is_empty() {
        return pictures.into_iter().map(Target::Picture).collect();
    }

    // Video: only when every file is a video and the PC has the encoders the targets need.
    let videos = video::video_targets(refs.iter().copied(), caps.video);
    if !videos.is_empty() {
        return videos.into_iter().map(Target::Video).collect();
    }

    // Text files and documents share txt, md and html: those files get the text rows and the two
    // document rows text cannot make itself (PDF, DOCX); DOCX, EPUB and ODT get their four.
    let text = rf_convert::text_targets(refs.iter().copied());
    let docs = rf_convert::document_targets(refs.iter().copied());
    if !text.is_empty() || !docs.is_empty() {
        let from_text = !text.is_empty();
        let mut out: Vec<Target> = text.iter().copied().map(Target::Text).collect();
        for doc in docs {
            let repeated = from_text && matches!(doc, DocFormat::Txt | DocFormat::Md | DocFormat::Html);
            if !repeated {
                out.push(Target::Document(doc));
            }
        }
        if !out.is_empty() {
            return out;
        }
    }

    let tables = rf_convert::table_targets(refs.iter().copied());
    if !tables.is_empty() {
        return tables.into_iter().map(Target::Table).collect();
    }

    let sounds: Vec<AudioFormat> = rf_convert::audio_targets(refs.iter().copied())
        .into_iter()
        .filter(|f| AUDIO_TARGETS.contains(f) || (*f == AudioFormat::M4a && caps.m4a))
        .collect();
    if !sounds.is_empty() {
        return sounds.into_iter().map(Target::Audio).collect();
    }

    let archives: Vec<rf_archive::Format> = archive_targets(paths);
    if !archives.is_empty() {
        return archives.into_iter().map(Target::Archive).collect();
    }
    Vec::new()
}

/// The archive formats a selection of archives can become: the three the converter writes, and
/// never a format every file already is.
fn archive_targets(paths: &[PathBuf]) -> Vec<rf_archive::Format> {
    if paths.is_empty() || !paths.iter().all(|p| is_archive(p)) {
        return Vec::new();
    }
    let is = |p: &Path, f: rf_archive::Format| lower_name(p).ends_with(&format!(".{}", f.extension()));
    ARCHIVE_TARGETS.into_iter().filter(|&f| !paths.iter().all(|p| is(p, f))).collect()
}

/// The selection split into its families, in the order the families come up. A selection of one
/// family gives one entry with exactly [`targets_for_caps`]'s targets; a mixed selection gives one
/// entry per family, each with only that family's files.
pub fn families_caps(paths: &[PathBuf], caps: Caps) -> Vec<FamilyTargets> {
    let mut groups: Vec<(Family, Vec<PathBuf>)> = Vec::new();
    for path in paths {
        let Some(family) = family_of(path) else { continue };
        match groups.iter_mut().find(|(f, _)| *f == family) {
            Some((_, files)) => {
                if !files.contains(path) {
                    files.push(path.clone());
                }
            }
            None => groups.push((family, vec![path.clone()])),
        }
    }
    groups
        .into_iter()
        .filter_map(|(family, files)| {
            let mut targets = targets_for_caps(&files, caps);
            if targets.is_empty() && files.len() > 1 {
                // text beside a document: what each file can become, in common
                let mut common = targets_for_caps(std::slice::from_ref(&files[0]), caps);
                for f in &files[1..] {
                    let one = targets_for_caps(std::slice::from_ref(f), caps);
                    common.retain(|t| one.contains(t));
                }
                targets = common;
            }
            (!targets.is_empty()).then_some(FamilyTargets { family, targets, files })
        })
        .collect()
}

/// A folder dropped on the window can hold thousands of files and things the converter does not
/// read. The walk takes the readable ones, skips dot-named entries, and remembers the folder each
/// file came from so the output can mirror that folder under an output folder.
#[derive(Clone, Debug, Default)]
pub struct Collected {
    /// The files to add, loose files first, then each dropped folder's walk in name order.
    pub files: Vec<PathBuf>,
    /// For a file found inside a dropped folder, the folder that was dropped.
    pub roots: std::collections::HashMap<PathBuf, PathBuf>,
    /// Dot-named files and folders that were left out.
    pub hidden: usize,
    /// Files the converter has no reader for.
    pub unsupported: usize,
    /// The walk reached [`MAX_FILES`] and stopped there.
    pub truncated: bool,
}

/// The most files one drop takes; past this the walk stops and says so.
pub const MAX_FILES: usize = 5000;
/// How many folders deep a walk goes.
const MAX_DEPTH: usize = 8;

/// Expands what was dropped: loose files are kept whatever they are (an unsupported one shows as
/// "nothing converts this file"), folders are walked for files the converter reads.
pub fn collect(paths: &[PathBuf]) -> Collected {
    let mut out = Collected::default();
    // loose files first (in the order given), then each folder's walk
    for path in paths {
        if path.is_file() {
            out.files.push(path.clone());
        }
    }
    for path in paths {
        if path.is_dir() {
            walk(path, path, 0, &mut out);
        }
    }
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Collected) {
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = read.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if out.files.len() >= MAX_FILES {
            out.truncated = true;
            return;
        }
        let dot_named = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'));
        if dot_named {
            out.hidden += 1;
            continue;
        }
        if path.is_dir() {
            if depth < MAX_DEPTH {
                walk(root, &path, depth + 1, out);
            }
        } else if path.is_file() {
            if family_of(&path).is_some() {
                out.roots.insert(path.clone(), root.to_path_buf());
                out.files.push(path);
            } else {
                out.unsupported += 1;
            }
        }
    }
}

/// Converts one file to one target with the usual options. The result is written beside the source
/// and never replaces a file: a taken name gets ` (2)`, ` (3)` and so on.
pub fn convert_file(source: &Path, target: Target) -> Result<Converted> {
    convert_file_with(source, target, &Options::default())
}

/// [`convert_file`] with the options the person picked. Video targets and M4A are written by the
/// platform layer (`rf-win`) the window and command line carry; this function refuses them.
pub fn convert_file_with(source: &Path, target: Target, options: &Options) -> Result<Converted> {
    let mut none = |_: f32| {};
    let never = || false;
    convert_file_controlled(source, target, options, &mut none, &never)
}

/// [`convert_file_with`] with two callbacks the window's queue uses: `progress(0..=1)` as the
/// work goes, and `cancel()` asked between blocks — true stops it and no half-written file
/// stays. A target with no inner steps of its own still reports 0 and 1.
pub fn convert_file_controlled(
    source: &Path,
    target: Target,
    options: &Options,
    progress: &mut dyn FnMut(f32),
    cancel: &dyn Fn() -> bool,
) -> Result<Converted> {
    progress(0.0);
    if cancel() {
        return Err(anyhow!("{} was cancelled", source.display()));
    }
    let done = match target {
        Target::Picture(format) => convert_picture(source, format, &options.picture, progress)?,
        Target::Text(format) => {
            let file = rf_convert::convert_text_file(source, format)?;
            Converted { files: vec![file], notes: Vec::new() }
        }
        Target::Table(format) => {
            let files = rf_convert::convert_table_file(source, format, &options.table)?;
            Converted { files, notes: Vec::new() }
        }
        Target::Audio(format) => convert_audio(source, format, &options.audio, progress, cancel)?,
        Target::Document(format) => {
            let done = rf_convert::convert_document_file(source, format)?;
            Converted { files: done.files, notes: done.notes }
        }
        Target::Video(_) => return Err(anyhow!("video is converted by Windows' Media Foundation, which the core does not carry")),
        Target::Archive(format) => convert_archive(source, format, progress, cancel)?,
    };
    progress(1.0);
    Ok(done)
}

/// Decodes with the `image` crate (rustyfiles asks Windows' codecs through `rf-win`), then hands
/// the pixels to rustyfiles' encoder so the output matches what rustyfiles itself would write.
fn convert_picture(source: &Path, format: PictureFormat, options: &PictureOptions, progress: &mut dyn FnMut(f32)) -> Result<Converted> {
    let opened = image::ImageReader::open(source)
        .with_context(|| format!("{} cannot be opened", source.display()))?
        .with_guessed_format()
        .with_context(|| format!("{} cannot be read", source.display()))?;
    let decoded = opened.decode().with_context(|| format!("{} cannot be decoded as a picture", source.display()))?;
    progress(0.35);
    let rgba = decoded.to_rgba8();
    let (width, height) = rgba.dimensions();
    let bytes = rf_convert::encode_picture(
        Picture { width, height, rgba: rgba.as_raw() },
        format,
        options,
    )
    .with_context(|| format!("{} cannot be written as {}", source.display(), format.label()))?;
    progress(0.8);
    let dir = source.parent().ok_or_else(|| anyhow!("{} has no folder", source.display()))?;
    let name = rf_convert::target_name(source, format.ext());
    let path = rf_convert::write_new(dir, &name, &bytes).with_context(|| format!("{} cannot be written", dir.join(&name).display()))?;
    Ok(Converted { files: vec![path], notes: Vec::new() })
}

fn convert_audio(
    source: &Path,
    format: AudioFormat,
    options: &AudioOptions,
    progress: &mut dyn FnMut(f32),
    cancel: &dyn Fn() -> bool,
) -> Result<Converted> {
    ensure!(
        format != AudioFormat::M4a,
        "M4A is written by Windows' encoder, which the core does not carry"
    );
    let reader = AudioReader::open(source)?;
    let (rate, channels) = audio::plain_output(reader.sample_rate, reader.channels, format, options);
    let bits = audio::output_bits(options, reader.bits_per_sample);
    let dir = source.parent().ok_or_else(|| anyhow!("{} has no folder", source.display()))?;
    let name = rf_convert::target_name(source, format.ext());
    let (file, path) = audio::create_new_in(dir, &name)?;
    let sink: Box<dyn PcmSink> = match format {
        AudioFormat::Wav => Box::new(audio::WavSink::new(file, rate, channels, bits)?),
        AudioFormat::Flac => Box::new(audio::FlacSink::new(file, rate, channels, bits)?),
        AudioFormat::Mp3 => Box::new(audio::Mp3Sink::new(file, rate, channels, options.bitrate_kbps)?),
        AudioFormat::M4a => unreachable!("checked above"),
    };
    let finished = audio::transcode(reader, rate, channels, sink, progress, cancel);
    match finished {
        Ok(true) => {
            if options.keep_tags {
                // (a tag the target cannot hold is not a failed conversion: the sound is written)
                let _ = audio::copy_tags(source, &path, format);
            }
            Ok(Converted { files: vec![path], notes: Vec::new() })
        }
        Ok(false) => {
            let _ = std::fs::remove_file(&path);
            Err(anyhow!("{} was cancelled", source.display()))
        }
        Err(e) => {
            let _ = std::fs::remove_file(&path);
            Err(e)
        }
    }
}

/// Archives into another archive: the members go straight from the old archive's reader into the
/// new one and land beside the source.
fn convert_archive(source: &Path, format: rf_archive::Format, progress: &mut dyn FnMut(f32), cancel: &dyn Fn() -> bool) -> Result<Converted> {
    let made = rf_archive::convert(
        source,
        format,
        5,
        &mut |p| {
            if p.total_bytes > 0 {
                progress((p.done_bytes as f64 / p.total_bytes as f64).clamp(0.0, 1.0) as f32);
            }
        },
        cancel,
    )?;
    let mut notes = Vec::new();
    if made.links_left_out > 0 {
        notes.push(format!("{} links could not be carried into the new archive", made.links_left_out));
    }
    Ok(Converted { files: vec![made.path], notes })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn pictures_offer_every_other_picture_format() {
        let targets = targets_for(&paths(&["a.png"]));
        assert_eq!(targets.len(), PictureFormat::ALL.len() - 1);
        assert!(targets.iter().all(|t| matches!(t, Target::Picture(_))));
        assert!(!targets.contains(&Target::Picture(PictureFormat::Png)), "the source's own format is left out");
        assert!(targets_for(&paths(&["a.png", "b.jpg"])).contains(&Target::Picture(PictureFormat::Png)));
        assert!(!targets_for(&paths(&["a.png", "b.txt"])).iter().any(|t| matches!(t, Target::Picture(_))));
    }

    #[test]
    fn text_files_get_text_rows_and_the_two_document_rows() {
        let targets = targets_for(&paths(&["notes.txt"]));
        assert_eq!(
            targets,
            vec![
                Target::Text(TextFormat::Md),
                Target::Text(TextFormat::Html),
                Target::Document(DocFormat::Pdf),
                Target::Document(DocFormat::Docx),
            ]
        );
    }

    #[test]
    fn word_processor_files_get_the_document_rows_only() {
        let targets = targets_for(&paths(&["report.docx"]));
        assert_eq!(
            targets,
            vec![
                Target::Document(DocFormat::Pdf),
                Target::Document(DocFormat::Txt),
                Target::Document(DocFormat::Md),
                Target::Document(DocFormat::Html),
            ]
        );
    }

    #[test]
    fn tables_offer_the_other_table_formats() {
        let targets = targets_for(&paths(&["data.csv"]));
        assert!(targets.contains(&Target::Table(TableFormat::Xlsx)));
        assert!(targets.contains(&Target::Table(TableFormat::Json)));
        assert!(!targets.contains(&Target::Table(TableFormat::Csv)));
    }

    #[test]
    fn sound_offers_the_formats_the_converter_writes_itself() {
        // M4A is Windows' encoder; the pure core does not offer it
        assert_eq!(
            targets_for(&paths(&["song.mp3"])),
            vec![Target::Audio(AudioFormat::Flac), Target::Audio(AudioFormat::Wav)]
        );
        assert_eq!(targets_for(&paths(&["song.wav"])), vec![Target::Audio(AudioFormat::Mp3), Target::Audio(AudioFormat::Flac)]);
        // on Windows M4A sits beside them, in rf-convert's order (MP3, FLAC, M4A)
        assert_eq!(
            targets_for_caps(&paths(&["song.wav"]), Caps::windows(Default::default())),
            vec![Target::Audio(AudioFormat::Mp3), Target::Audio(AudioFormat::Flac), Target::Audio(AudioFormat::M4a)]
        );
    }

    #[test]
    fn video_is_offered_only_with_the_encoders_the_pc_has() {
        let best = Caps { video: video::Encoders { hevc: true, av1: true }, m4a: true };
        let targets = targets_for_caps(&paths(&["clip.mkv"]), best);
        assert!(targets.contains(&Target::Video(VideoTarget::Mp4H264)));
        assert!(targets.contains(&Target::Video(VideoTarget::Mp4Hevc)));
        assert!(targets.contains(&Target::Video(VideoTarget::Mp4Av1)));
        assert!(targets.contains(&Target::Video(VideoTarget::M4a)));
        assert!(targets.contains(&Target::Video(VideoTarget::Gif)));
        assert!(targets.contains(&Target::Video(VideoTarget::FrameJpeg)));
        // with no HEVC or AV1 encoder only H.264 is offered
        let plain = targets_for_caps(&paths(&["clip.mkv"]), Caps::windows(Default::default()));
        assert!(plain.contains(&Target::Video(VideoTarget::Mp4H264)));
        assert!(!plain.contains(&Target::Video(VideoTarget::Mp4Hevc)));
        assert!(!plain.contains(&Target::Video(VideoTarget::Mp4Av1)));
        // the plain core assumes the base Windows encoders: H.264 only, no extra hardware encoders
        let base = targets_for(&paths(&["clip.mkv"]));
        assert!(base.contains(&Target::Video(VideoTarget::Mp4H264)));
        assert!(!base.contains(&Target::Video(VideoTarget::Mp4Hevc)));
        // a video beside a picture is not a video selection
        assert!(targets_for_caps(&paths(&["clip.mkv", "a.png"]), best).iter().all(|t| matches!(t, Target::Picture(_))));
    }

    #[test]
    fn archives_offer_the_other_archive_formats() {
        assert_eq!(
            targets_for(&paths(&["pack.zip"])),
            vec![Target::Archive(rf_archive::Format::SevenZ), Target::Archive(rf_archive::Format::TarZst)]
        );
        assert_eq!(
            targets_for(&paths(&["pack.7z", "old.rar"])),
            vec![
                Target::Archive(rf_archive::Format::Zip),
                Target::Archive(rf_archive::Format::SevenZ),
                Target::Archive(rf_archive::Format::TarZst),
            ]
        );
        assert!(targets_for(&paths(&["pack.zip", "notes.txt"])).is_empty());
    }

    #[test]
    fn a_mixed_selection_is_split_into_its_families() {
        let mixed = paths(&["a.png", "tone.wav", "b.jpg", "notes.txt"]);
        let fams = families_caps(&mixed, Caps::default());
        let names: Vec<Family> = fams.iter().map(|f| f.family).collect();
        assert_eq!(names, vec![Family::Pictures, Family::Sound, Family::Text]);
        assert_eq!(fams[0].files, paths(&["a.png", "b.jpg"]));
        assert!(fams[0].targets.contains(&Target::Picture(PictureFormat::Png)), "b.jpg makes PNG an offer");
        assert!(fams[1].targets.contains(&Target::Audio(AudioFormat::Mp3)));
        assert_eq!(fams[2].files, paths(&["notes.txt"]));
        // one family: exactly what targets_for says
        let fams = families_caps(&paths(&["a.png", "b.jpg"]), Caps::default());
        assert_eq!(fams.len(), 1);
        assert_eq!(fams[0].targets, targets_for(&paths(&["a.png", "b.jpg"])));
        // an unknown file is left out, not offered
        assert!(families_caps(&paths(&["archive.xyz"]), Caps::default()).is_empty());
    }

    #[test]
    fn a_dropped_folder_is_walked_for_what_the_converter_reads_and_the_rest_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("photos");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join("a.png"), b"x").unwrap();
        std::fs::write(root.join(".dot.png"), b"x").unwrap();
        std::fs::write(root.join("sub").join("b.txt"), b"x").unwrap();
        std::fs::write(root.join("sub").join("notes.xyz"), b"x").unwrap();
        std::fs::write(root.join(".hidden").join("c.png"), b"x").unwrap();
        let loose = dir.path().join("loose.png");
        std::fs::write(&loose, b"x").unwrap();

        let got = collect(&[root.clone(), loose.clone(), dir.path().join("missing.png")]);
        assert_eq!(got.files, vec![loose.clone(), root.join("a.png"), root.join("sub").join("b.txt")]);
        assert_eq!(got.roots.get(&root.join("a.png")), Some(&root), "each walked file remembers the folder that was dropped");
        assert_eq!(got.roots.get(&root.join("sub").join("b.txt")), Some(&root));
        assert!(!got.roots.contains_key(&loose), "a loose file has no root to mirror");
        assert_eq!(got.hidden, 2, ".dot.png and the .hidden folder");
        assert_eq!(got.unsupported, 1, "notes.xyz");
        assert!(!got.truncated);

        // a folder that is not there adds nothing and is not an error
        assert!(collect(&[dir.path().join("gone")]).files.is_empty());
    }

    #[test]
    fn nothing_known_gives_no_targets() {
        assert!(targets_for(&[]).is_empty());
        assert!(targets_for(&paths(&["notes.xyz"])).is_empty());
    }

    #[test]
    fn a_picture_is_converted_beside_its_source() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("dot.png");
        let img = image::RgbaImage::from_pixel(3, 2, image::Rgba([200, 60, 30, 255]));
        img.save(&src).unwrap();

        let done = convert_file(&src, Target::Picture(PictureFormat::Jpeg)).unwrap();
        assert_eq!(done.files, vec![dir.path().join("dot.jpg")]);
        let out = image::open(&done.files[0]).unwrap();
        assert_eq!((out.width(), out.height()), (3, 2));

        // a second time never replaces the first result
        let again = convert_file(&src, Target::Picture(PictureFormat::Jpeg)).unwrap();
        assert_ne!(again.files[0], done.files[0]);
    }

    #[test]
    fn picture_options_reach_the_encoder() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("big.png");
        let img = image::RgbaImage::from_pixel(40, 20, image::Rgba([10, 120, 200, 255]));
        img.save(&src).unwrap();
        let options = Options { picture: PictureOptions { quality: 40, max_side: Some(10), ..PictureOptions::default() }, ..Options::default() };
        let done = convert_file_with(&src, Target::Picture(PictureFormat::Jpeg), &options).unwrap();
        let out = image::open(&done.files[0]).unwrap();
        assert_eq!((out.width(), out.height()), (10, 5), "the long side is 10 and the shape is kept");
    }

    #[test]
    fn progress_runs_from_zero_to_one_and_cancel_stops_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("dot.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([1, 2, 3, 255])).save(&src).unwrap();
        let mut seen: Vec<f32> = Vec::new();
        let never = || false;
        let done = convert_file_controlled(&src, Target::Picture(PictureFormat::Jpeg), &Options::default(), &mut |p| seen.push(p), &never).unwrap();
        assert_eq!(seen.first(), Some(&0.0), "starts at zero");
        assert_eq!(seen.last(), Some(&1.0), "ends at one");
        assert!(seen.windows(2).all(|w| w[1] >= w[0]), "never goes backwards: {seen:?}");
        assert!(done.files[0].exists());

        // a cancel before the work starts writes nothing and says why
        let other = dir.path().join("again.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([9, 9, 9, 255])).save(&other).unwrap();
        let yes = || true;
        let err = convert_file_controlled(&other, Target::Picture(PictureFormat::Jpeg), &Options::default(), &mut |_| {}, &yes).unwrap_err();
        assert!(format!("{err:#}").contains("cancelled"), "{err:#}");
        assert!(!dir.path().join("again.jpg").exists(), "no file from a cancelled job");
    }

    #[test]
    fn text_is_converted_beside_its_source() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("notes.txt");
        std::fs::write(&src, "hello\n").unwrap();
        let done = convert_file(&src, Target::Text(TextFormat::Md)).unwrap();
        assert_eq!(done.files, vec![dir.path().join("notes.md")]);
        assert!(std::fs::read_to_string(&done.files[0]).unwrap().contains("hello"));
    }

    #[test]
    fn a_table_becomes_json() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("data.csv");
        std::fs::write(&src, "name,size\nnotes,12\n").unwrap();
        let done = convert_file(&src, Target::Table(TableFormat::Json)).unwrap();
        assert_eq!(done.files.len(), 1);
        let text = std::fs::read_to_string(&done.files[0]).unwrap();
        assert!(text.contains("\"name\"") && text.contains("notes"));
    }

    #[test]
    fn table_options_change_the_separator_and_the_json_layout() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("data.csv");
        std::fs::write(&src, "name,size\nnotes,12\n").unwrap();
        let options = Options { table: TableOptions { semicolon: true, compact_json: true }, ..Options::default() };
        let csv = convert_file_with(&src, Target::Table(TableFormat::Csv), &options).unwrap();
        let csv_text = std::fs::read_to_string(&csv.files[0]).unwrap();
        assert!(csv_text.contains("name;size"), "the separator asked for: {csv_text}");
        let json = convert_file_with(&src, Target::Table(TableFormat::Json), &options).unwrap();
        let json_text = std::fs::read_to_string(&json.files[0]).unwrap();
        assert!(!json_text.trim_end().contains('\n'), "compact JSON is one line");
    }

    #[test]
    fn sound_is_converted_with_rustyfiles_own_encoder() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("tone.wav");
        // a 0.2 s 440 Hz tone, written with rustyfiles' own WAV sink
        let file = std::fs::File::create(&src).unwrap();
        let mut sink: Box<dyn PcmSink> = Box::new(audio::WavSink::new(std::io::BufWriter::new(file), 44_100, 2, 16).unwrap());
        let frames: Vec<f32> = (0..8820)
            .flat_map(|i| {
                let v = (i as f32 * 440.0 * std::f32::consts::TAU / 44_100.0).sin() * 0.25;
                [v, v]
            })
            .collect();
        sink.write(&frames).unwrap();
        sink.finish().unwrap();

        let done = convert_file(&src, Target::Audio(AudioFormat::Mp3)).unwrap();
        assert_eq!(done.files, vec![dir.path().join("tone.mp3")]);
        let bytes = std::fs::read(&done.files[0]).unwrap();
        assert!(bytes.len() > 1000, "an MP3 of 0.2 s is more than a frame");
    }

    #[test]
    fn audio_bitrate_reaches_the_encoder() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("tone.wav");
        let file = std::fs::File::create(&src).unwrap();
        let mut sink: Box<dyn PcmSink> = Box::new(audio::WavSink::new(std::io::BufWriter::new(file), 44_100, 2, 16).unwrap());
        let frames: Vec<f32> = (0..44100)
            .flat_map(|i| {
                let v = (i as f32 * 440.0 * std::f32::consts::TAU / 44_100.0).sin() * 0.25;
                [v, v]
            })
            .collect();
        sink.write(&frames).unwrap();
        sink.finish().unwrap();
        let slow = Options { audio: AudioOptions { bitrate_kbps: 96, ..AudioOptions::default() }, ..Options::default() };
        let fast = Options { audio: AudioOptions { bitrate_kbps: 320, ..AudioOptions::default() }, ..Options::default() };
        let a = convert_file_with(&src, Target::Audio(AudioFormat::Mp3), &slow).unwrap();
        let b = convert_file_with(&src, Target::Audio(AudioFormat::Mp3), &fast).unwrap();
        let (la, lb) = (std::fs::metadata(&a.files[0]).unwrap().len(), std::fs::metadata(&b.files[0]).unwrap().len());
        assert!(lb > la, "320 kbps writes more than 96: {la} vs {lb}");
    }

    #[test]
    fn a_note_becomes_a_pdf() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("note.md");
        std::fs::write(&src, "# Title\n\nSome text.\n").unwrap();
        let done = convert_file(&src, Target::Document(DocFormat::Pdf)).unwrap();
        assert_eq!(done.files.len(), 1);
        let bytes = std::fs::read(&done.files[0]).unwrap();
        assert!(bytes.starts_with(b"%PDF"));
    }

    /// A tiny valid ZIP (one stored member) so the archive test needs nothing outside the crate.
    fn write_zip(path: &Path, name: &str, data: &[u8]) {
        let crc = crc32(data);
        let mut out = Vec::new();
        let u16le = |v: &mut Vec<u8>, x: u16| v.extend_from_slice(&x.to_le_bytes());
        let u32le = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
        // local header
        u32le(&mut out, 0x0403_4b50);
        u16le(&mut out, 20);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u16le(&mut out, 0x0021);
        u32le(&mut out, crc);
        u32le(&mut out, data.len() as u32);
        u32le(&mut out, data.len() as u32);
        u16le(&mut out, name.len() as u16);
        u16le(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        let cd_offset = out.len();
        // central directory
        u32le(&mut out, 0x0201_4b50);
        u16le(&mut out, 20);
        u16le(&mut out, 20);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u16le(&mut out, 0x0021);
        u32le(&mut out, crc);
        u32le(&mut out, data.len() as u32);
        u32le(&mut out, data.len() as u32);
        u16le(&mut out, name.len() as u16);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u32le(&mut out, 0);
        u32le(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        let cd_size = out.len() - cd_offset;
        // end of central directory
        u32le(&mut out, 0x0605_4b50);
        u16le(&mut out, 0);
        u16le(&mut out, 0);
        u16le(&mut out, 1);
        u16le(&mut out, 1);
        u32le(&mut out, cd_size as u32);
        u32le(&mut out, cd_offset as u32);
        u16le(&mut out, 0);
        std::fs::write(path, out).unwrap();
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    #[test]
    fn an_archive_becomes_another_archive_beside_itself() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("pack.zip");
        write_zip(&zip, "hello.txt", b"hello from inside");
        let done = convert_file(&zip, Target::Archive(rf_archive::Format::SevenZ)).unwrap();
        assert_eq!(done.files, vec![dir.path().join("pack.7z")]);
        assert!(std::fs::metadata(&done.files[0]).unwrap().len() > 32);
    }
}
