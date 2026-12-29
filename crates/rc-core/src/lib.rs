//! RustyConverter's conversion core: which files the converter takes, what each can become, and
//! the conversion itself. Pure Rust — the window and the command line both call it, and the
//! tests run without either.
//!
//! The format tables, the encoders and the writing of results are rustyfiles' own `rf-convert`
//! crate (MIT), the same converter its right-click menu and convert command use. What lives here
//! is the selection policy: a whole selection converts together, so every file in it must be in
//! one family, and a target every file already is gets left out.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, ensure};
use rf_convert::audio::{self, AudioReader, PcmSink};
use rf_convert::{
    AudioFormat, AudioOptions, DocFormat, Picture, PictureFormat, PictureOptions, TableFormat, TableOptions, TextFormat,
};

pub const ID: &str = "rustyconverter";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The audio formats the converter can write on its own. M4A is left out: its encoder is Windows'
/// Media Foundation, which lives in `rf-win` and is not carried here yet.
pub const AUDIO_TARGETS: [AudioFormat; 3] = [AudioFormat::Mp3, AudioFormat::Flac, AudioFormat::Wav];

/// One format a selection can become. The family is part of the target because the same word
/// (`md`, `txt`, `html`) means a text conversion for one source and a document conversion for
/// another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Picture(PictureFormat),
    Text(TextFormat),
    Table(TableFormat),
    Audio(AudioFormat),
    Document(DocFormat),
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
        }
    }
}

/// What one source's conversion produced.
#[derive(Debug, Default)]
pub struct Converted {
    pub files: Vec<PathBuf>,
    /// What was not kept, in words for the person; empty when everything was.
    pub notes: Vec<String>,
}

/// The targets for a selection. Empty when the files are mixed (one is no picture with the other
/// pictures) or nothing is known to convert them.
pub fn targets_for(paths: &[PathBuf]) -> Vec<Target> {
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

    let sounds: Vec<AudioFormat> =
        rf_convert::audio_targets(refs.iter().copied()).into_iter().filter(|f| AUDIO_TARGETS.contains(f)).collect();
    if !sounds.is_empty() {
        return sounds.into_iter().map(Target::Audio).collect();
    }
    Vec::new()
}

/// Converts one file to one target. The result is written beside the source and never replaces a
/// file: a taken name gets ` (2)`, ` (3)` and so on.
pub fn convert_file(source: &Path, target: Target) -> Result<Converted> {
    match target {
        Target::Picture(format) => convert_picture(source, format),
        Target::Text(format) => {
            let file = rf_convert::convert_text_file(source, format)?;
            Ok(Converted { files: vec![file], notes: Vec::new() })
        }
        Target::Table(format) => {
            let files = rf_convert::convert_table_file(source, format, &TableOptions::default())?;
            Ok(Converted { files, notes: Vec::new() })
        }
        Target::Audio(format) => convert_audio(source, format),
        Target::Document(format) => {
            let done = rf_convert::convert_document_file(source, format)?;
            Ok(Converted { files: done.files, notes: done.notes })
        }
    }
}

/// Decodes with the `image` crate (rustyfiles asks Windows' codecs through `rf-win`), then hands
/// the pixels to rustyfiles' encoder so the output matches what rustyfiles itself would write.
fn convert_picture(source: &Path, format: PictureFormat) -> Result<Converted> {
    let opened = image::ImageReader::open(source)
        .with_context(|| format!("{} cannot be opened", source.display()))?
        .with_guessed_format()
        .with_context(|| format!("{} cannot be read", source.display()))?;
    let decoded = opened.decode().with_context(|| format!("{} cannot be decoded as a picture", source.display()))?;
    let rgba = decoded.to_rgba8();
    let (width, height) = rgba.dimensions();
    let bytes = rf_convert::encode_picture(
        Picture { width, height, rgba: rgba.as_raw() },
        format,
        &PictureOptions::default(),
    )
    .with_context(|| format!("{} cannot be written as {}", source.display(), format.label()))?;
    let dir = source.parent().ok_or_else(|| anyhow!("{} has no folder", source.display()))?;
    let name = rf_convert::target_name(source, format.ext());
    let path = rf_convert::write_new(dir, &name, &bytes).with_context(|| format!("{} cannot be written", dir.join(&name).display()))?;
    Ok(Converted { files: vec![path], notes: Vec::new() })
}

fn convert_audio(source: &Path, format: AudioFormat) -> Result<Converted> {
    ensure!(
        format != AudioFormat::M4a,
        "M4A is written by Windows' encoder, which RustyConverter does not carry yet"
    );
    let reader = AudioReader::open(source)?;
    let options = AudioOptions::default();
    let (rate, channels) = audio::plain_output(reader.sample_rate, reader.channels, format, &options);
    let bits = audio::output_bits(&options, reader.bits_per_sample);
    let dir = source.parent().ok_or_else(|| anyhow!("{} has no folder", source.display()))?;
    let name = rf_convert::target_name(source, format.ext());
    let (file, path) = audio::create_new_in(dir, &name)?;
    let sink: Box<dyn PcmSink> = match format {
        AudioFormat::Wav => Box::new(audio::WavSink::new(file, rate, channels, bits)?),
        AudioFormat::Flac => Box::new(audio::FlacSink::new(file, rate, channels, bits)?),
        AudioFormat::Mp3 => Box::new(audio::Mp3Sink::new(file, rate, channels, options.bitrate_kbps)?),
        AudioFormat::M4a => unreachable!("checked above"),
    };
    let finished = audio::transcode(reader, rate, channels, sink, &mut |_| {}, &|| false);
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
        // M4A is Windows' encoder in rustyfiles; this converter does not offer it
        assert_eq!(
            targets_for(&paths(&["song.mp3"])),
            vec![Target::Audio(AudioFormat::Flac), Target::Audio(AudioFormat::Wav)]
        );
        assert_eq!(targets_for(&paths(&["song.wav"])), vec![Target::Audio(AudioFormat::Mp3), Target::Audio(AudioFormat::Flac)]);
    }

    #[test]
    fn nothing_known_gives_no_targets() {
        assert!(targets_for(&[]).is_empty());
        assert!(targets_for(&paths(&["archive.zip"])).is_empty());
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
    fn a_note_becomes_a_pdf() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("note.md");
        std::fs::write(&src, "# Title\n\nSome text.\n").unwrap();
        let done = convert_file(&src, Target::Document(DocFormat::Pdf)).unwrap();
        assert_eq!(done.files.len(), 1);
        let bytes = std::fs::read(&done.files[0]).unwrap();
        assert!(bytes.starts_with(b"%PDF"));
    }
}
