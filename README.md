# RustyConverter

A file converter for Windows and a [RustyFiles](https://github.com/gelenmedya/rustyfiles) add-on.
Pick files, pick a format, press once. The result lands beside the source and never replaces a
file: a taken name gets ` (2)`, ` (3)` and so on.

It wears RustyFiles' own converter (`rf-convert`, MIT) and its HyperGlass window, and follows
RustyFiles' appearance file (`look.json`) and the `--theme` and `--lang` arguments the add-on
store passes.

## What it converts

| Family | From | To |
|---|---|---|
| Pictures | PNG, JPEG, WebP, GIF, BMP, TIFF, ICO, QOI (and any other the decoder reads) | JPEG, PNG, WebP, AVIF, JPEG XL, TIFF, BMP, GIF, ICO, QOI |
| Sound | MP3, AAC/M4A, ALAC, FLAC, WAV, AIFF, Ogg Vorbis, Opus | MP3, FLAC, WAV |
| Text | TXT, Markdown, HTML | TXT, Markdown, HTML, PDF, DOCX |
| Documents | DOCX, EPUB, ODT | PDF, TXT, Markdown, HTML |
| Tables | CSV, TSV, XLSX, ODS, JSON | CSV, TSV, XLSX, ODS, JSON, HTML, Markdown |

Not carried yet: video (Windows Media Foundation), M4A/AAC output, HEIC and camera RAW decoding,
and archive-to-archive conversion.

## Install

Download the zip from the [releases](https://github.com/pham-noah/rustyconverter/releases) page
and run `rustyconverter.exe`. Or install it from RustyFiles: Settings > Add-ons > Add-on store >
RustyConverter > Install.

The app is unsigned, so Windows SmartScreen may warn the first time.

## Command line

```
rustyconverter                          open the window
rustyconverter --to <format> <files>    convert the files beside themselves, one format for all
rustyconverter --version                print the version
rustyconverter --help                   this text
```

## Build

```
cargo test
cargo build --release -p rustyconverter
```

Rust 1.85 or newer. The first build fetches the GPUI fork and the converter crate from git.

## Licence

MIT
