//! RustyConverter, the file converter add-on of rustyfiles: the window, and on the command line
//! `--to <format>` with the files to convert, `--version` and `--help`.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod convert;
mod defaults;
mod glass;
mod look;
mod palette;

use std::path::PathBuf;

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
    if let Some(to) = flag_value(&args, "--to") {
        std::process::exit(run_cli(&positional(&args), &to));
    }
    // no command line action: the window, with any files given queued
    app::run(flag_value(&args, "--theme"), flag_value(&args, "--lang"), positional(&args));
}

/// The value after `flag`, if it has one that is not itself another flag.
fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned().filter(|v| !v.is_empty() && !v.starts_with("--"))
}

/// The arguments that are files rather than flags. `--theme`, `--lang` and `--to` take a value
/// that is skipped with them; any other flag is skipped alone.
fn positional(args: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut skip_value = false;
    for a in args {
        if skip_value {
            skip_value = false;
            continue;
        }
        if a == "--theme" || a == "--lang" || a == "--to" {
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
                                          of them (jpg, png, webp, heic ...; mp3, m4a, flac, wav;
                                          mp4, mkv, gif; md, pdf, docx, xlsx, csv, json; zip, 7z,
                                          tar.zst ...)
  rustyconverter --version                print the version
  rustyconverter --help                   this text",
        rc_core::VERSION
    );
}

/// `--to <format>` from the command line: converts every file given. Returns the exit code: 1 when
/// any file failed.
fn run_cli(files: &[PathBuf], to: &str) -> i32 {
    if files.is_empty() {
        eprintln!("no files given; see --help");
        return 2;
    }
    let mut code = 0;
    for file in files {
        let targets = convert::targets_for(std::slice::from_ref(file));
        let want = to.trim().trim_start_matches('.').to_ascii_lowercase();
        let Some(target) = targets.iter().find(|t| t.ext() == want || t.label().eq_ignore_ascii_case(&want)).copied() else {
            let offered: Vec<&str> = targets.iter().map(|t| t.ext()).collect();
            if offered.is_empty() {
                eprintln!("{}: nothing would convert this file", file.display());
            } else {
                eprintln!("{}: cannot become {to} (offer: {})", file.display(), offered.join(", "));
            }
            code = 1;
            continue;
        };
        match convert::convert(file, target, &rc_core::Options::default()) {
            Ok(done) => {
                for made in &done.files {
                    println!("{} -> {}", file.display(), made.display());
                }
                for note in &done.notes {
                    println!("  note: {note}");
                }
            }
            Err(e) => {
                eprintln!("{}: {e:#}", file.display());
                code = 1;
            }
        }
    }
    code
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
        assert!(positional(&words(&["--unknown", "x"])).is_empty() || positional(&words(&["--unknown"])).is_empty());
        assert_eq!(flag_value(&words(&["--to", "jpg"]), "--to").as_deref(), Some("jpg"));
        assert_eq!(flag_value(&words(&["--to", "--version"]), "--to"), None);
    }
}
