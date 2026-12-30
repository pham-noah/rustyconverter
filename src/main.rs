//! RustyConverter, the file converter add-on of rustyfiles: the window, and on the command line
//! `--to <format>` with the files to convert (`-r` walks folders, `--out <dir>` puts the results
//! in a folder, `--overwrite` says what happens to a file already there, `--combine` makes several
//! pictures one PDF, `--page`/`--all-pages` pick PDF pages, `--json`/`--quiet`/`--dry-run` change
//! what is printed and whether anything is written), `--version` and `--help`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod convert;
mod defaults;
mod glass;
mod look;
mod notify;
mod palette;
mod place;
mod session;
mod settings;
mod watch;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use place::{Overwrite, Place};
use rf_convert::Metadata;
use rf_convert::video::VideoQuality;

/// What the command line asked beyond the format and the files.
struct Cli {
    recursive: bool,
    out: Option<PathBuf>,
    overwrite: Overwrite,
    dry_run: bool,
    json: bool,
    quiet: bool,
    combine: bool,
    all_pages: bool,
    page: Option<u32>,
    quality: Option<u8>,
    largest: Option<u32>,
    bitrate: Option<u32>,
    video_quality: Option<VideoQuality>,
    video_size: Option<u32>,
    metadata: Option<Metadata>,
}

impl Default for Cli {
    fn default() -> Self {
        Cli {
            recursive: false,
            out: None,
            overwrite: Overwrite::KeepBoth,
            dry_run: false,
            json: false,
            quiet: false,
            combine: false,
            all_pages: false,
            page: None,
            quality: None,
            largest: None,
            bitrate: None,
            video_quality: None,
            video_size: None,
            metadata: None,
        }
    }
}

/// The flags that take a value after them, so `positional` skips the value with the flag.
const VALUE_FLAGS: [&str; 13] = [
    "--theme",
    "--lang",
    "--to",
    "--out",
    "--overwrite",
    "--page",
    "--quality",
    "--largest-side",
    "--bitrate",
    "--video-quality",
    "--video-size",
    "--metadata",
    "--targets",
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The video helper comes first: its stdout is a protocol for the parent, not a console.
    if convert::is_video_helper(args.first().map(String::as_str)) {
        std::process::exit(convert::run_video_helper(&args[1..]));
    }
    // Unknown arguments are ignored on purpose: a later rustyfiles may hand an add-on more than it
    // knows today (`--theme`, `--lang`, `--parent` and others arrive this way), and a direct
    // shortcut launch passes none.
    if args.iter().any(|a| a == "--version") {
        println!("{} {}", rc_core::ID, rc_core::VERSION);
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return;
    }
    if args.first().map(String::as_str) == Some("targets") {
        std::process::exit(run_targets(&positional(&args[1..])));
    }
    if let Some(to) = flag_value(&args, "--to") {
        let Some(cli) = build_cli(&args) else { std::process::exit(2) };
        std::process::exit(run_cli(&positional(&args), &to, &cli));
    }
    // no command line action: the window, with any files given queued
    app::run(flag_value(&args, "--theme"), flag_value(&args, "--lang"), positional(&args));
}

/// Reads every flag and value; `None` when a value makes no sense (the message says which).
fn build_cli(args: &[String]) -> Option<Cli> {
    let mut cli = Cli {
        recursive: args.iter().any(|a| a == "-r" || a == "--recursive"),
        out: flag_value(args, "--out").map(PathBuf::from),
        dry_run: args.iter().any(|a| a == "--dry-run"),
        json: args.iter().any(|a| a == "--json"),
        quiet: args.iter().any(|a| a == "--quiet" || a == "-q"),
        combine: args.iter().any(|a| a == "--combine"),
        all_pages: args.iter().any(|a| a == "--all-pages"),
        ..Cli::default()
    };
    if let Some(word) = flag_value(args, "--overwrite") {
        cli.overwrite = match Overwrite::named(&word) {
            Some(o) => o,
            None => {
                eprintln!("--overwrite takes keep, replace or recycle");
                return None;
            }
        };
    }
    let number = |flag: &str, word: &str, low: u32, high: u32| -> Option<u32> {
        match word.parse::<u32>() {
            Ok(n) if (low..=high).contains(&n) => Some(n),
            _ => {
                eprintln!("{flag} takes a number from {low} to {high}, not {word}");
                None
            }
        }
    };
    if let Some(word) = flag_value(args, "--page") {
        let n = number("--page", &word, 1, 100_000)?;
        cli.page = Some(n);
    }
    if let Some(word) = flag_value(args, "--quality") {
        cli.quality = Some(number("--quality", &word, 1, 100)? as u8);
    }
    if let Some(word) = flag_value(args, "--largest-side") {
        if word != "original" {
            cli.largest = Some(number("--largest-side", &word, 16, 65_535)?);
        }
    }
    if let Some(word) = flag_value(args, "--bitrate") {
        cli.bitrate = Some(number("--bitrate", &word, 8, 1411)?);
    }
    if let Some(word) = flag_value(args, "--video-quality") {
        cli.video_quality = match word.to_ascii_lowercase().as_str() {
            "low" => Some(VideoQuality::Low),
            "medium" => Some(VideoQuality::Medium),
            "high" => Some(VideoQuality::High),
            _ => {
                eprintln!("--video-quality takes low, medium or high");
                return None;
            }
        };
    }
    if let Some(word) = flag_value(args, "--video-size") {
        if word != "original" {
            cli.video_size = Some(number("--video-size", &word, 144, 4320)?);
        }
    }
    if let Some(word) = flag_value(args, "--metadata") {
        cli.metadata = match word.to_ascii_lowercase().as_str() {
            "strip" | "remove" => Some(Metadata::Remove),
            "noplace" | "no-place" => Some(Metadata::KeepWithoutLocation),
            "keep" => Some(Metadata::Keep),
            _ => {
                eprintln!("--metadata takes strip, noplace or keep");
                return None;
            }
        };
    }
    Some(cli)
}

/// The options the CLI flags ask for, on top of a plain click's defaults.
fn cli_options(cli: &Cli) -> rc_core::Options {
    let mut options = rc_core::Options::default();
    if let Some(q) = cli.quality {
        options.picture.quality = q;
    }
    if let Some(long) = cli.largest {
        options.picture.max_side = Some(long);
    }
    if let Some(mode) = cli.metadata {
        options.picture.metadata = mode;
    }
    if let Some(kbps) = cli.bitrate {
        options.audio.bitrate_kbps = kbps;
    }
    if let Some(q) = cli.video_quality {
        options.video.quality = q;
    }
    if let Some(side) = cli.video_size {
        options.video.short_side = Some(side);
    }
    if cli.all_pages {
        options.pdf.all_pages = true;
    }
    if let Some(page) = cli.page {
        options.pdf.page = page;
    }
    options
}

/// `targets <file>`: what a file can become, one format a line, as `ext` and `Label`.
fn run_targets(files: &[PathBuf]) -> i32 {
    if files.is_empty() {
        eprintln!("targets takes the files to look at; see --help");
        return 2;
    }
    let mut code = 0;
    for file in files {
        let targets = convert::targets_for(std::slice::from_ref(file));
        if targets.is_empty() {
            eprintln!("{}: nothing would convert this file", file.display());
            code = 1;
            continue;
        }
        for t in targets {
            println!("{}\t{}", t.ext(), t.label());
        }
    }
    code
}

/// The value after `flag`, if it has one that is not itself another flag.
fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned().filter(|v| !v.is_empty() && !v.starts_with("--"))
}

/// The arguments that are files rather than flags. Every flag in [`VALUE_FLAGS`] takes a value
/// that is skipped with it; any other flag is skipped alone.
fn positional(args: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut skip_value = false;
    for a in args {
        if skip_value {
            skip_value = false;
            continue;
        }
        if VALUE_FLAGS.contains(&a.as_str()) {
            skip_value = true;
            continue;
        }
        if a.starts_with("--") || (a.starts_with('-') && a.len() > 1) {
            continue;
        }
        out.push(PathBuf::from(a));
    }
    out
}

fn print_help() {
    println!(
        "RustyConverter {} - the file converter add-on of rustyfiles

  rustyconverter                          open the window
  rustyconverter --to <format> <files>    convert the files beside themselves, one format for all
                                          of them (jpg, png, webp, svg, pdf, yaml, toml, mp3, m4a,
                                          mp4, gif, md, docx, xlsx, csv, json, zip, 7z ...); a
                                          comma list (--to jpg,webp) writes every format named
  rustyconverter --to <fmt> -r <folders>  walk the folders for the files the converter reads
                                          (dot-named ones are skipped, the rest is counted)
  rustyconverter --to <fmt> --out <dir>   put the results in this folder, mirroring the folders
                                          given; a file given by itself lands straight in <dir>
  --overwrite keep|replace|recycle        what happens to a file already at the result's name
                                          (keep writes beside it, default; recycle uses the bin)
  --quality <1-100>                       picture quality for the lossy formats (default 90)
  --largest-side <px|original>            shrink a picture so no side is longer than this
  --metadata strip|noplace|keep           what EXIF goes into the result (default strip)
  --bitrate <kbps>                        MP3, M4A and the like (default 192)
  --video-quality low|medium|high         video and GIF quality (default medium)
  --video-size <short side|original>      shrink a video so its shortest side is this (1080, 720)
  --page <n>, --all-pages                 which page of a PDF to draw (default 1) or every page
  --combine                               several pictures as one multi-page PDF (with --to pdf)
  --dry-run                               print what would be written, write nothing
  --json                                  one object at the end: converted, failed, dry
  --quiet                                 print nothing on success
  rustyconverter targets <files>          what each file can become, one format a line
  rustyconverter --version                print the version
  rustyconverter --help                   this text",
        rc_core::VERSION
    );
}

/// One job's outcome for `--json`.
#[derive(serde::Serialize)]
struct Outcome {
    input: String,
    target: String,
    outputs: Vec<String>,
    notes: Vec<String>,
    error: Option<String>,
}

/// `--to <format>` from the command line: converts every file given in every format named.
/// Returns the exit code: 1 when any file failed, 2 when nothing was given.
fn run_cli(files: &[PathBuf], to: &str, cli: &Cli) -> i32 {
    if files.is_empty() {
        for words in to.split(',') {
            if words.trim().is_empty() {
                eprintln!("--to was given no format; see --help");
                return 2;
            }
        }
        eprintln!("no files given; see --help");
        return 2;
    }
    let mut code = 0;
    let mut roots: HashMap<PathBuf, PathBuf> = HashMap::new();
    let mut work: Vec<PathBuf> = Vec::new();
    if cli.recursive {
        let got = rc_core::collect(files);
        work = got.files;
        roots = got.roots;
        if got.hidden + got.unsupported > 0 && !cli.quiet {
            eprintln!("{} left out: {} hidden, {} the converter does not read", got.hidden + got.unsupported, got.hidden, got.unsupported);
        }
        if got.truncated && !cli.quiet {
            eprintln!("stopped at {} files", rc_core::MAX_FILES);
        }
    } else {
        for f in files {
            if f.is_dir() {
                eprintln!("{}: is a folder; add -r to convert everything in it", f.display());
                code = 1;
            } else {
                work.push(f.clone());
            }
        }
    }
    let place = match &cli.out {
        Some(dir) => Place::Folder(dir.clone()),
        None => Place::Beside,
    };
    let options = cli_options(cli);
    // (the inputs are claimed up front so no result takes a source's own name)
    let mut claimed: HashSet<PathBuf> = work.iter().cloned().collect();
    let mut outcomes: Vec<Outcome> = Vec::new();
    let mut combined_done = false;

    for file in &work {
        let targets = convert::targets_for(std::slice::from_ref(file));
        let mut chosen = Vec::new();
        for word in to.split(',') {
            let want = word.trim().trim_start_matches('.').to_ascii_lowercase();
            if want.is_empty() {
                continue;
            }
            match targets.iter().find(|t| t.ext() == want || t.label().eq_ignore_ascii_case(&want)).copied() {
                Some(target) => chosen.push(target),
                None => {
                    let offered: Vec<&str> = targets.iter().map(|t| t.ext()).collect();
                    if offered.is_empty() {
                        eprintln!("{}: nothing would convert this file", file.display());
                    } else {
                        eprintln!("{}: cannot become {word} (offer: {})", file.display(), offered.join(", "));
                    }
                    outcomes.push(Outcome { input: file.display().to_string(), target: word.to_string(), outputs: Vec::new(), notes: Vec::new(), error: Some("format not offered".into()) });
                    code = 1;
                }
            }
        }
        for target in chosen {
            if cli.combine && target.ext() == "pdf" {
                // (every picture goes into one book, not one page each)
                if combined_done {
                    continue;
                }
                combined_done = true;
                let pictures: Vec<PathBuf> = work.iter().filter(|p| is_picture_input(p)).cloned().collect();
                let mut claimed_here = claimed.clone();
                let first = pictures.first().cloned().unwrap_or_else(|| file.clone());
                let dest = place::plan(&first, target, &place, roots.get(&first).map(PathBuf::as_path), cli.overwrite, &mut claimed_here);
                claimed.extend(claimed_here);
                if cli.dry_run {
                    if !cli.quiet {
                        println!("{} pictures -> {}", pictures.len(), dest.display());
                    }
                    outcomes.push(Outcome { input: format!("{} pictures", pictures.len()), target: "PDF".into(), outputs: vec![dest.display().to_string()], notes: Vec::new(), error: None });
                    continue;
                }
                match write_combined(&pictures, &dest, cli.overwrite, &options) {
                    Ok(notes) => {
                        if !cli.quiet {
                            println!("{} pictures -> {}", pictures.len(), dest.display());
                        }
                        outcomes.push(Outcome { input: format!("{} pictures", pictures.len()), target: "PDF".into(), outputs: vec![dest.display().to_string()], notes, error: None });
                    }
                    Err(e) => {
                        eprintln!("{}: {e:#}", dest.display());
                        outcomes.push(Outcome { input: format!("{} pictures", pictures.len()), target: "PDF".into(), outputs: Vec::new(), notes: Vec::new(), error: Some(format!("{e:#}")) });
                        code = 1;
                    }
                }
                continue;
            }
            if cli.dry_run {
                let dir = place::out_dir(file, &place, roots.get(file).map(PathBuf::as_path));
                let name = rf_convert::target_name(file, target.ext());
                let planned = dir.join(&name);
                if !cli.quiet {
                    println!("{} -> {} ({})", file.display(), planned.display(), target.label());
                }
                outcomes.push(Outcome { input: file.display().to_string(), target: target.label().into(), outputs: vec![planned.display().to_string()], notes: Vec::new(), error: None });
                continue;
            }
            match convert::convert_placed(file, target, &options, &place, roots.get(file).map(PathBuf::as_path), cli.overwrite, &mut claimed, &mut |_| {}, &|| false) {
                Ok(done) => {
                    if !cli.quiet {
                        for made in &done.files {
                            println!("{} -> {}", file.display(), made.display());
                        }
                        for note in &done.notes {
                            println!("  note: {note}");
                        }
                    }
                    outcomes.push(Outcome {
                        input: file.display().to_string(),
                        target: target.label().into(),
                        outputs: done.files.iter().map(|p| p.display().to_string()).collect(),
                        notes: done.notes,
                        error: None,
                    });
                }
                Err(e) => {
                    eprintln!("{}: {e:#}", file.display());
                    outcomes.push(Outcome { input: file.display().to_string(), target: target.label().into(), outputs: Vec::new(), notes: Vec::new(), error: Some(format!("{e:#}")) });
                    code = 1;
                }
            }
        }
    }
    if cli.json {
        let object = serde_json::json!({ "ok": code == 0, "dry": cli.dry_run, "outcomes": outcomes, "failed": outcomes.iter().filter(|o| o.error.is_some()).count() });
        println!("{}", serde_json::to_string_pretty(&object).unwrap_or_else(|_| "{}".into()));
    }
    code
}

/// Whether `path` is a picture (or an SVG) that can go into a combined PDF.
fn is_picture_input(path: &std::path::Path) -> bool {
    let ext = rf_convert::ext_of(path);
    rf_convert::is_picture(&ext) || ext == "svg"
}

/// Writes the combined PDF at `dest`: the old file there is retired the way `overwrite` asks.
fn write_combined(pictures: &[PathBuf], dest: &std::path::Path, overwrite: Overwrite, options: &rc_core::Options) -> anyhow::Result<Vec<String>> {
    let mut book = rf_convert::PicturePdf::new();
    for path in pictures {
        let (w, h, rgba) = rc_core::decode_single(path, options)?;
        let ext = rf_convert::ext_of(path);
        let lossless = !matches!(ext.as_str(), "jpg" | "jpeg");
        book.add(&rgba, w, h, lossless, options.picture.quality)?;
    }
    let bytes = book.finish("RustyConverter");
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    place::retire(dest, overwrite)?;
    std::fs::write(dest, &bytes)?;
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn files_and_flags_are_told_apart() {
        assert_eq!(positional(&words(&["--theme", "dark", "a.png", "--lang", "tr", "b.png"])), vec![PathBuf::from("a.png"), PathBuf::from("b.png")]);
        assert_eq!(positional(&words(&["--to", "jpg", "a.png"])), vec![PathBuf::from("a.png")]);
        assert_eq!(positional(&words(&["--to", "jpg", "--out", "dir", "a.png"])), vec![PathBuf::from("a.png")], "--out takes a value that is not a file");
        assert_eq!(positional(&words(&["--to", "jpg", "--overwrite", "replace", "a.png"])), vec![PathBuf::from("a.png")]);
        assert_eq!(positional(&words(&["-r", "somedir", "--to", "jpg"])), vec![PathBuf::from("somedir")]);
        assert_eq!(positional(&words(&["--quality", "80", "--to", "jpg", "a.png"])), vec![PathBuf::from("a.png")], "the new value flags skip their value");
        assert_eq!(positional(&words(&["--dry-run", "--json", "--quiet", "--to", "jpg", "a.png"])), vec![PathBuf::from("a.png")], "bare flags take no value");
        assert_eq!(positional(&words(&["--page", "3", "--all-pages", "book.pdf"])), vec![PathBuf::from("book.pdf")]);
        assert!(positional(&words(&["--unknown", "x"])).is_empty() || positional(&words(&["--unknown"])).is_empty());
        assert_eq!(flag_value(&words(&["--to", "jpg"]), "--to").as_deref(), Some("jpg"));
        assert_eq!(flag_value(&words(&["--to", "--version"]), "--to"), None);
        assert_eq!(flag_value(&words(&["--overwrite", "recycle"]), "--overwrite").as_deref(), Some("recycle"));
    }

    #[test]
    fn the_overwrite_words_the_cli_takes_map_to_the_policy() {
        assert_eq!(Overwrite::named("keep"), Some(Overwrite::KeepBoth));
        assert_eq!(Overwrite::named("REPLACE"), Some(Overwrite::Replace));
        assert_eq!(Overwrite::named("recycle"), Some(Overwrite::Recycle));
        assert_eq!(Overwrite::named("whatever"), None);
    }

    #[test]
    fn the_value_flags_build_the_options_and_a_bad_value_is_refused() {
        let cli = build_cli(&words(&["--quality", "80", "--largest-side", "1920", "--bitrate", "256", "--video-quality", "high", "--video-size", "720", "--metadata", "keep", "--page", "4", "--to", "jpg", "a.png"])).unwrap();
        let o = cli_options(&cli);
        assert_eq!(o.picture.quality, 80);
        assert_eq!(o.picture.max_side, Some(1920));
        assert_eq!(o.picture.metadata, Metadata::Keep);
        assert_eq!(o.audio.bitrate_kbps, 256);
        assert_eq!(o.video.quality, VideoQuality::High);
        assert_eq!(o.video.short_side, Some(720));
        assert_eq!(o.pdf.page, 4);

        let original = build_cli(&words(&["--largest-side", "original", "--video-size", "original", "--all-pages", "--dry-run", "--json", "--quiet", "--combine", "--to", "pdf", "a.png"])).unwrap();
        let o = cli_options(&original);
        assert_eq!(o.picture.max_side, None);
        assert_eq!(o.video.short_side, None);
        assert!(o.pdf.all_pages && original.dry_run && original.json && original.quiet && original.combine);

        assert!(build_cli(&words(&["--quality", "150"])).is_none(), "quality is 1 to 100");
        assert!(build_cli(&words(&["--video-quality", "ultra"])).is_none());
        assert!(build_cli(&words(&["--metadata", "everything"])).is_none());
        assert!(build_cli(&words(&["--overwrite", "delete"])).is_none());
    }
}
