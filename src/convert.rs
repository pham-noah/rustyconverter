//! Windows conversion: the work that needs Windows' own codecs and encoders, on top of rc-core's
//! pure conversion.
//!
//! Pictures are decoded here through `rf-win` (the image crate first, then Windows' codecs for
//! HEIC, AVIF and camera RAW), M4A is written by Windows' AAC encoder, and a video is converted by
//! Windows' Media Foundation in a helper process of this program (`--convert-video-helper`, the
//! same protocol rustyfiles uses): a decoder or a driver that crashes ends only the helper.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use rc_core::{Converted, Options, Target};
use rf_convert::video::{VideoJob, VideoTarget};
use rf_convert::{AudioFormat, VideoOptions};

use crate::place::{self, Overwrite, Place};

/// What this Windows PC can do beyond the pure core: the video encoders Media Foundation reports,
/// and Windows' AAC encoder for M4A.
pub fn caps() -> rc_core::Caps {
    rc_core::Caps::windows(rf_win::convert_video::encoders_cached())
}

/// The targets for a selection, with what this PC offers (AAC, video encoders).
pub fn targets_for(paths: &[PathBuf]) -> Vec<Target> {
    rc_core::targets_for_caps(paths, caps())
}

/// Converts one file to one target, on the right layer: pictures, M4A and video through Windows'
/// codecs and encoders, everything else through the pure core.
/// `progress(0..=1)` reports as the work goes and `cancel()` is asked between steps. Pictures go
/// through Windows' decode with no inner steps of their own, so they report zero until written;
/// the video helper's permilles and the sound and archive encoders' own numbers come through as
/// they are.
pub fn convert_controlled(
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
    match target {
        Target::Picture(format) => {
            // (a PDF page is drawn by hayro on rc-core's side, and the camera's EXIF turn is
            // applied on that side too: Windows' codecs here leave a rotated photo sideways)
            let ext = rf_convert::ext_of(source);
            if ext == "pdf" || matches!(ext.as_str(), "jpg" | "jpeg" | "tif" | "tiff" | "bmp" | "qoi") {
                return rc_core::convert_file_controlled(source, target, options, progress, cancel);
            }
            let path = rf_win::convert::picture(source, format, &options.picture)?;
            progress(1.0);
            Ok(Converted { files: vec![path], notes: Vec::new() })
        }
        Target::Audio(AudioFormat::M4a) => {
            let made = rf_win::convert_audio::convert_file(source, AudioFormat::M4a, &options.audio, &|_| {}, progress, cancel)?;
            match made {
                Some(path) => {
                    progress(1.0);
                    Ok(Converted { files: vec![path], notes: Vec::new() })
                }
                None => Err(anyhow!("{} was cancelled", source.display())),
            }
        }
        Target::Video(video) => convert_video(source, video, &options.video, progress, cancel),
        other => rc_core::convert_file_controlled(source, other, options, progress, cancel),
    }
}

// ---------------------------------------------------------------------------------- video ----

/// The switch the helper process is started with.
pub const VIDEO_HELPER_ARG: &str = "--convert-video-helper";

/// A helper that says nothing for this long is stuck (a driver that hangs) and is ended.
const SILENCE: Duration = Duration::from_secs(180);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Whether the command line asks for the video helper.
pub fn is_video_helper(first: Option<&str>) -> bool {
    first == Some(VIDEO_HELPER_ARG)
}

/// The helper process: converts the one video on its command line into the empty file made for
/// it, and speaks the protocol on stdout (`P <0-1000>`, `N <note>`, `OK`, or `E <why>`).
pub fn run_video_helper(args: &[String]) -> i32 {
    struct Lines {
        last: i32,
    }
    impl Lines {
        fn say(&self, line: &str) {
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{}", line.replace(['\r', '\n'], " "));
            let _ = out.flush();
        }
    }
    impl rf_win::convert_video::Reporter for Lines {
        fn progress(&mut self, done: f64) -> bool {
            let permille = (done * 1000.0) as i32;
            if permille != self.last {
                self.last = permille;
                self.say(&format!("P {permille}"));
            }
            true
        }
        fn note(&mut self, what: &str) {
            self.say(&format!("N {what}"));
        }
    }
    let mut lines = Lines { last: -1 };
    let Some(job) = VideoJob::from_args(args).filter(allowed) else {
        lines.say("E the converter was not asked for a video it takes");
        return 2;
    };
    match rf_win::convert_video::run(&job, &mut lines) {
        Ok(()) => {
            lines.say("OK");
            0
        }
        Err(e) => {
            lines.say(&format!("E {e:#}"));
            1
        }
    }
}

/// A plain path to a file on a drive: full, and not one of Windows' device paths (`\\.\`,
/// `\\?\GLOBALROOT`), which name devices rather than files a person dropped.
fn plain_path(p: &Path) -> bool {
    if !p.is_absolute() {
        return false;
    }
    let s = p.to_string_lossy();
    let mut chars = s.chars();
    let starts_verbatim = chars.next() == Some('\\') && chars.next() == Some('\\');
    if starts_verbatim {
        let device = s.chars().nth(2) == Some('.') || s.to_ascii_uppercase().contains("GLOBALROOT");
        return !device;
    }
    true
}

/// What the helper agrees to do: a file of a container the converter takes to a full path of the
/// target's extension, made empty by the caller.
fn allowed(job: &VideoJob) -> bool {
    job.source != job.dest
        && plain_path(&job.source)
        && plain_path(&job.dest)
        && std::fs::metadata(&job.source).is_ok_and(|m| m.is_file())
        && rf_convert::is_video(&rf_convert::ext_of(&job.source))
        && rf_convert::ext_of(&job.dest) == job.target.ext()
        && std::fs::metadata(&job.dest).is_ok_and(|m| m.is_file())
}

#[allow(dead_code)]
enum Line {
    Progress(u32),
    Note(String),
    Done,
    Failed(String),
}

fn parse_line(line: &str) -> Option<Line> {
    let line = line.trim_end();
    if line == "OK" {
        return Some(Line::Done);
    }
    let (kind, rest) = line.split_once(' ')?;
    match kind {
        "P" => Some(Line::Progress(rest.trim().parse::<u32>().ok()?.min(1000))),
        "N" => Some(Line::Note(rest.to_string())),
        "E" => Some(Line::Failed(rest.to_string())),
        _ => None,
    }
}

/// [`convert_controlled`] plus where the result goes. The converters write beside the source
/// (their own rule), so a file bound for an output folder is written beside the source and moved
/// into its mirrored place; an existing file in the way is kept both, replaced, or sent to the
/// Recycle Bin first, as `overwrite` asks. `claimed` keeps two jobs of one batch from planning the
/// same destination.
#[allow(clippy::too_many_arguments)]
pub fn convert_placed(
    source: &Path,
    target: Target,
    options: &Options,
    place: &Place,
    root: Option<&Path>,
    overwrite: Overwrite,
    claimed: &mut std::collections::HashSet<PathBuf>,
    progress: &mut dyn FnMut(f32),
    cancel: &dyn Fn() -> bool,
) -> Result<Converted> {
    let dest = place::plan(source, target, place, root, overwrite, claimed);
    if dest != source {
        place::retire(&dest, overwrite).map_err(|e| anyhow!("{} could not be cleared: {e}", dest.display()))?;
    }
    let mut done = convert_controlled(source, target, options, progress, cancel)?;
    let mut files = Vec::with_capacity(done.files.len());
    for (i, produced) in done.files.iter().enumerate() {
        // (a source that writes one file is the rule; a second file keeps its name in the same folder)
        let want = if i == 0 { dest.clone() } else { spare_name(dest.parent().unwrap_or(Path::new(".")), produced, claimed) };
        let landed = place::move_into(produced, &want).map_err(|e| anyhow!("{} could not be moved to {}: {e}", produced.display(), want.display()))?;
        files.push(landed);
    }
    done.files = files;
    Ok(done)
}

/// The first free name beside `dir` for a file of `produced`'s name that the batch has not claimed.
fn spare_name(dir: &Path, produced: &Path, claimed: &mut std::collections::HashSet<PathBuf>) -> PathBuf {
    let name = produced.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let first = dir.join(&name);
    if !first.exists() && !claimed.contains(&first) {
        claimed.insert(first.clone());
        return first;
    }
    let stem = Path::new(&name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = Path::new(&name).extension().map(|s| s.to_string_lossy()).unwrap_or_default();
    let mut n = 2u32;
    loop {
        let cand = dir.join(format!("{stem} ({n}).{ext}"));
        if !cand.exists() && !claimed.contains(&cand) {
            claimed.insert(cand.clone());
            return cand;
        }
        n += 1;
    }
}

/// Converts one video beside itself: the new file is made empty here, the helper fills it, and it
/// is removed again when the helper fails, crashes, hangs or is cancelled.
fn convert_video(
    source: &Path,
    target: VideoTarget,
    options: &VideoOptions,
    progress: &mut dyn FnMut(f32),
    cancel: &dyn Fn() -> bool,
) -> Result<Converted> {
    // (the helper is given full paths: a command line may name the file relative to its folder)
    let source = std::path::absolute(source)?;
    let source = source.as_path();
    let dir = source.parent().ok_or_else(|| anyhow!("{} has no folder", source.display()))?;
    let dest = rf_convert::video::reserve_new(dir, &rf_convert::target_name(source, target.ext()))?;
    let job = VideoJob { source: source.to_path_buf(), dest: dest.clone(), target, options: *options };
    let mut notes = Vec::new();
    match run_helper(&job, &mut notes, progress, cancel) {
        Ok(()) => Ok(Converted { files: vec![dest], notes }),
        Err(e) => {
            // (the half file is never left: the name was ours, so removing it takes nobody's file)
            let _ = std::fs::remove_file(&dest);
            Err(e)
        }
    }
}

fn run_helper(job: &VideoJob, notes: &mut Vec<String>, progress: &mut dyn FnMut(f32), cancel: &dyn Fn() -> bool) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(exe);
    cmd.arg(VIDEO_HELPER_ARG).args(job.to_args()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow!("no pipe to the converter"))?;
    let (tx, rx) = std::sync::mpsc::channel::<Line>();
    std::thread::Builder::new().name("rc-video-reader".into()).spawn(move || {
        // ends with the helper: its output closes
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Some(l) = parse_line(&line) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        }
    })?;
    let mut last_heard = Instant::now();
    let outcome: Result<()> = loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Line::Progress(p)) => {
                last_heard = Instant::now();
                progress(p as f32 / 1000.0);
            }
            Ok(Line::Note(what)) => {
                last_heard = Instant::now();
                notes.push(what);
            }
            Ok(Line::Done) => break Ok(()),
            Ok(Line::Failed(why)) => break Err(anyhow!("{why}")),
            Err(RecvTimeoutError::Timeout) => {
                if cancel() {
                    break Err(anyhow!("the conversion was cancelled"));
                }
                if last_heard.elapsed() > SILENCE {
                    break Err(anyhow!("the converter stopped answering and was ended"));
                }
            }
            // the output closed with no word of the end: the helper crashed (a driver, a decoder)
            Err(RecvTimeoutError::Disconnected) => break Err(anyhow!("the converter closed unexpectedly")),
        }
    };
    if outcome.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helpers_lines_are_read() {
        assert_eq!(parse_line("P 250\r\n").map(|l| match l { Line::Progress(p) => Some(p), _ => None }), Some(Some(250)));
        assert!(matches!(parse_line("P 99999"), Some(Line::Progress(1000))));
        assert!(matches!(parse_line("OK\n"), Some(Line::Done)));
        assert!(matches!(parse_line("E the file is broken"), Some(Line::Failed(_))));
        assert!(matches!(parse_line("N no sound"), Some(Line::Note(_))));
        assert!(parse_line("hello").is_none());
        assert!(parse_line("P x").is_none());
    }

    #[test]
    fn the_helper_takes_only_what_it_was_made_for() {
        let dir = std::env::temp_dir().join(format!("rc-video-helper-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, dst) = (dir.join("a.mkv"), dir.join("a.mp4"));
        std::fs::write(&src, b"x").unwrap();
        std::fs::write(&dst, b"").unwrap();
        let job = |s: &Path, d: &Path, t| VideoJob { source: s.into(), dest: d.into(), target: t, options: VideoOptions::default() };
        assert!(allowed(&job(&src, &dst, VideoTarget::Mp4H264)));
        assert!(!allowed(&job(&src, &dst, VideoTarget::Mp3)), "the new file is not of the target's kind");
        assert!(!allowed(&job(Path::new("a.mkv"), &dst, VideoTarget::Mp4H264)), "not a full path");
        let text = dir.join("a.txt");
        std::fs::write(&text, b"x").unwrap();
        assert!(!allowed(&job(&text, &dst, VideoTarget::Mp4H264)), "a source that is no video file");
        assert!(!allowed(&job(&dst, &dst, VideoTarget::Mp4H264)), "onto itself");
        std::fs::remove_file(&dst).unwrap();
        assert!(!allowed(&job(&src, &dst, VideoTarget::Mp4H264)), "the new file must have been made by the caller");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_picture_converts_through_the_windows_layer() {
        let dir = tempfile_dir("rc-winpic");
        let src = dir.join("dot.png");
        let img = image::RgbaImage::from_pixel(5, 4, image::Rgba([10, 140, 200, 255]));
        img.save(&src).unwrap();
        let done = convert_controlled(&src, Target::Picture(rf_convert::PictureFormat::Jpeg), &Options::default(), &mut |_| {}, &|| false).unwrap();
        assert_eq!(done.files, vec![dir.join("dot.jpg")]);
        let bytes = std::fs::read(&done.files[0]).unwrap();
        assert!(bytes.starts_with(&[0xFF, 0xD8]), "a JPEG file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tone_becomes_m4a_through_the_windows_encoder() {
        use rf_convert::audio::{self, PcmSink};
        let dir = tempfile_dir("rc-winm4a");
        let src = dir.join("tone.wav");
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
        let done = convert_controlled(&src, Target::Audio(AudioFormat::M4a), &Options::default(), &mut |_| {}, &|| false).unwrap();
        assert_eq!(done.files, vec![dir.join("tone.m4a")]);
        let bytes = std::fs::read(&done.files[0]).unwrap();
        assert!(bytes.len() > 1000, "an M4A of 0.2 s is more than a header: {}", bytes.len());
        assert_eq!(&bytes[4..8], b"ftyp", "an MPEG-4 file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn tempfile_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
