# RustyConverter

A file converter for Windows and a [RustyFiles](https://github.com/gelenmedya/rustyfiles) add-on.
Drop files on the window or pick them, pick a format, press once. The result lands beside the
source and never replaces a file: a taken name gets ` (2)`, ` (3)` and so on.

It wears RustyFiles' own converter (`rf-convert`, MIT) and its HyperGlass window, and follows
RustyFiles' appearance file (`look.json`) and the `--theme` and `--lang` arguments the add-on
store passes.

<img src="docs/readme/dark.png" alt="RustyConverter in the dark theme">

<img src="docs/readme/light.png" alt="RustyConverter in the light theme">

## What it converts

| Family | From | To |
|---|---|---|
| Pictures | PNG, JPEG, WebP, GIF, BMP, TIFF, ICO, QOI, SVG, HEIC/HEIF, AVIF, camera RAW (NEF, CR2, ARW ...) and more | JPEG, PNG, WebP, AVIF, JPEG XL, TIFF, BMP, GIF, ICO, QOI, PDF |
| PDF | PDF (first page, or every page) | JPEG, PNG, WebP, AVIF, JPEG XL, TIFF, BMP, GIF, ICO, QOI |
| Data | YAML, TOML | JSON, YAML, TOML |
| Video | MP4, M4V, MOV, MKV, AVI, WMV, WebM, MPG, M2TS, MTS, MXF ... | MP4 (H.264; HEVC and AV1 where the PC's encoder has them), MP3, AAC (M4A), WAV, GIF, one frame as PNG or JPEG |
| Sound | MP3, AAC/M4A, ALAC, FLAC, WAV, AIFF, Ogg Vorbis, Opus | MP3, AAC (M4A), FLAC, WAV |
| Text | TXT, Markdown, HTML | TXT, Markdown, HTML, PDF, DOCX |
| Documents | DOCX, EPUB, ODT | PDF, TXT, Markdown, HTML |
| Tables | CSV, TSV, XLSX, ODS, JSON | CSV, TSV, XLSX, ODS, JSON, HTML, Markdown |
| Archives | ZIP, 7Z, RAR, TAR, TAR.GZ, TAR.XZ, TAR.ZST, TAR.BZ2, ISO and the rest ZIP or 7z reads | ZIP, 7Z, TAR.ZST |

Pictures decode through the pure-Rust decoder first and Windows' own codecs for HEIC, AVIF and
camera RAW. M4A and video use Windows' encoders (Media Foundation), the same ones RustyFiles'
converter calls. A video conversion runs in a helper process, so a codec that crashes takes the
one file down and not the window.

## Options

The options that matter for the files you picked show up under the list:

- Pictures: quality (75 to 100), the largest side (original, 1280, 1920, 2560, 3840), and what
  happens to the camera notes: Strip (the default), No place (keep the notes but drop the
  location), or Keep. The camera's own turn is always applied, so a photo taken sideways comes
  out upright.
- PDF: first page or all pages.
- Saved presets for the family sit in the Presets row. Save pictures (or sound, video, PDF) keeps
  the options on screen as `Pictures 1`; clicking the chip later puts them back. Settings lists
  every saved preset and removes one when its chip is clicked.
- Sound and video: bitrate for MP3 and M4A (128, 192, 256, 320 kbps).
- Video: quality and resolution (original, 1080p, 720p, 480p).
- Tables: comma or semicolon as the CSV separator, and indented or one-line JSON.

A mixed selection shows one set of formats per kind of file. Clicking a format converts the files
of that kind and leaves the others alone. Click a second format and both stay lit: one press then
writes each picked format for every file that can take it, so a PNG can become a JPEG and a WebP
in the same run. The set is kept per kind of file, like the options.

## While it converts

Each row shows how far its own file got, as a percentage with a bar along its foot. The action
bar counts the files finished out of the batch and the time left, and its button reads Cancel:
clicking it stops the batch between files, and inside a file wherever the encoder can stop.
A finished row shows what changed in size, like `63 KB → 82 KB (+30%)`. A row that failed reads
Failed, the reason is written under the options, and its Retry button runs that file again.

## Folders and where results go

A folder dropped on the window is walked up to 8 folders deep and takes up to 5,000 files.
Dot-named entries and files the converter has no reader for are left out, and the line under the
options counts them, like `Left out: 1 hidden, 1 not convertible.` Past 5,000 the walk stops and
says so on the same line.

Results go beside the source by default. The Save row can point them at one folder instead, picked
with Windows' own browse dialog: the folder you dropped is mirrored under it, so dropping `photos`
with `photos/2023/a.png` inside writes `out/2023/a.jpg`, and a file dropped by itself lands
straight in the folder. The three folders used last stay as chips on that row, so going back to
one takes a click.

The If it is there row says what happens when the result's name is taken: Keep both is the
default and gives the new file ` (2)`; Replace deletes the old file first; Recycle bin sends the
old file to the bin, where it can still be brought back. Neither ever touches the file you
dropped, so converting a video to its own format with Replace still writes `name (2).mp4` and
leaves the original alone.

## Settings and the next launch

The choices you make are kept between launches, in `%APPDATA%\rustyconverter` beside
`defaults.json`:

- `settings.json` holds the Save row, the If it is there row, the Theme, the saved presets, the
  watched folder and Notifications. The Settings button in the footer opens a small panel over
  the window where all of them can be changed. The watched folder takes new files as they land:
  each one joins the list and converts by the formats picked now. Results the window wrote itself
  are never taken for arrivals, so a folder that is also the output folder cannot loop.
- `session.json` holds the file list and the selected row. Open the window with nothing given and
  the queue from the last launch comes back; files that are no longer on disk drop out quietly,
  and an empty list removes the file.

With Notifications on, a batch that took more than a few seconds ends with a Windows toast
saying how it went, like `1 file converted.` or `3 converted, 1 failed.`

## Keys

The window answers to the keyboard as well as the mouse:

| Keys | What it does |
|---|---|
| Enter | Convert the selected file |
| Ctrl+O | Add files |
| Up / Down | Walk the list |
| Del | Remove the selected file |
| Ctrl+. | Cancel the batch |
| Ctrl+, | Open or close Settings |
| Esc | Close a panel, or cancel the batch |
| F1 | The key sheet, the same list over the window |

The Keys button beside Settings opens the same sheet.

## Install

Download the zip from the [releases](https://github.com/pham-noah/rustyconverter/releases) page
and run `rustyconverter.exe`. Or install it from RustyFiles: Settings > Add-ons > Add-on store >
RustyConverter > Install.

The app is unsigned, so Windows SmartScreen may warn the first time.

## Command line

```
rustyconverter                          open the window
rustyconverter --to <format> <files>    convert the files beside themselves, one format for all
rustyconverter --to <fmt> -r <folders>  walk the folders for the files the converter reads
rustyconverter --to <fmt> --out <dir>   put the results in this folder, mirroring the folders
                                        given; a file named by itself lands in <dir>
--overwrite keep|replace|recycle        what happens to a file already at the result's name
--quality <1-100>                       picture quality for the lossy formats (default 90)
--largest-side <px|original>            shrink a picture so no side is longer than this
--metadata strip|noplace|keep           what EXIF goes into the result (default strip)
--bitrate <kbps>                        MP3, M4A and the like (default 192)
--video-quality low|medium|high         video and GIF quality (default medium)
--video-size <short side|original>      shrink a video so its shortest side is this (1080, 720)
--page <n>, --all-pages                 which page of a PDF to draw (default 1) or every page
--combine                               several pictures as one multi-page PDF (with --to pdf)
--dry-run                               print what would be written, write nothing
--json                                  one object at the end: ok, dry, outcomes, failed
--quiet                                 print nothing on success
rustyconverter targets <files>          what each file can become, one format a line
rustyconverter --version                print the version
rustyconverter --help                   this text
```

`--to` takes a comma list too: `--to jpg,webp` writes each format named. The exit code is 0 when
everything converted, 1 when any file failed, and 2 when the arguments make no sense.

## Build

```
cargo test
cargo build --release -p rustyconverter
python tools/make_icon.py
```

Rust 1.85 or newer. The first build fetches the GPUI fork and the converter crate from git.
`tools/make_icon.py` redraws `assets/rustyconverter-256.png` and `assets/rustyconverter.ico` from
one set of shapes (needs Pillow).

## Licence

MIT
