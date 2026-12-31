//! The window: the picked file's preview card, its options in a card of their own, and the action
//! bar that converts it. Two or more files bring in the list at the left (with their thumbnails);
//! one file or none keeps the list out of the way. Drawn with gpui-kit the way rustyfiles' own
//! windows are, over HyperGlass when the look asks for it, and animated the way its dialogs are.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use gpui_kit::component::{Theme, ThemeMode, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use rc_core::{Family, Options, Target};
use rf_convert::Metadata;

use crate::convert;
use crate::defaults::{self, Defaults, Rows};
use crate::glass::{self, Glass, Poll};
use crate::look::{self, Look, Watch};
use crate::notify;
use crate::palette::Palette;
use crate::place::{self, Overwrite, Place};
use crate::session::Session;
use crate::settings::{self, Settings};
use crate::watch::{self, Watch as FolderWatch};

/// Every size the window is drawn with, in logical pixels before the look's text scale. Change
/// these to restyle the window; nothing below hard-codes a number that matters.
mod layout {
    pub const WINDOW_W: f32 = 920.0;
    pub const WINDOW_H: f32 = 700.0;
    pub const MIN_W: f32 = 760.0;
    pub const MIN_H: f32 = 540.0;
    pub const TITLE_H: f32 = 34.0;
    pub const LIST_W: f32 = 236.0;
    pub const BODY_PAD: f32 = 8.0;
    pub const BODY_GAP: f32 = 8.0;
    pub const CARD_PAD: f32 = 14.0;
    pub const RADIUS: f32 = 12.0;
    pub const ROW_H: f32 = 42.0;
    pub const CHIP_H: f32 = 26.0;
    pub const BUTTON_H: f32 = 28.0;
    pub const GO_H: f32 = 32.0;
    pub const THUMB_PX: f32 = 34.0;
    pub const GLYPH_PX: f32 = 30.0;
    pub const GLYPH_BIG_PX: f32 = 64.0;
    pub const ICON_PX: f32 = 72.0;
    pub const FOOT_H: f32 = 50.0;
    /// The window fades and slides at rustyfiles' pace (160-220 ms, ease-out quint).
    pub const FADE_MS: u64 = 180;
    pub const LIST_MS: u64 = 240;
    pub const ROW_MS: u64 = 230;
    pub const OUT_MS: u64 = 170;
    /// One lap of the light that sweeps while a file is converting (same pace as RustySweep's
    /// scan bar).
    pub const SWEEP_MS: u64 = 1300;
    /// How long the accent ring from a fresh drop washes out over the window.
    pub const LAND_MS: u64 = 460;
    /// A press: the control sinks in this fast, then settles back a touch slower with a small
    /// overshoot, the way a physical key does.
    pub const PRESS_MS: u64 = 90;
    pub const REBOUND_MS: u64 = 260;
    /// A panel card settling in over the window.
    pub const SHEET_MS: u64 = 190;
}

// The keyboard set: Enter converts, and the rest walk the list, add and remove files, cancel,
// flip the Settings panel and the key sheet. Every one is listed on the sheet F1 shows.
actions!(rc_window, [ConvertSelected, AddFiles, RemoveSelected, MoveUp, MoveDown, CancelBatch, ToggleSettings, KeySheet, Escape]);

/// Starts the window with the look it resolved and the files given on the command line (none
/// when rustyfiles opened the add-on by itself).
pub fn run(theme_arg: Option<String>, lang_arg: Option<String>, files: Vec<PathBuf>) {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.bind_keys([
                KeyBinding::new("enter", ConvertSelected, None),
                KeyBinding::new("ctrl-o", AddFiles, None),
                KeyBinding::new("up", MoveUp, None),
                KeyBinding::new("down", MoveDown, None),
                KeyBinding::new("delete", RemoveSelected, None),
                KeyBinding::new("ctrl-.", CancelBatch, None),
                KeyBinding::new("ctrl-,", ToggleSettings, None),
                KeyBinding::new("f1", KeySheet, None),
                KeyBinding::new("escape", Escape, None),
            ]);
            let build = look::windows_build();
            let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()));
            let look_path = look::resolve_path(std::env::var_os("RUSTYFILES_LOOK").as_deref(), exe_dir.as_deref());
            let file_look = look_path.as_deref().and_then(look::load).map(|f| look::resolve(&f, build));
            let chosen_theme = settings::load().theme;
            let resolved = match (chosen_theme.as_deref(), &file_look) {
                (Some(theme), _) => {
                    let system_dark = matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
                    look::fallback(Some(theme), system_dark, build)
                }
                (None, Some(f)) => f.clone(),
                (None, None) => {
                    let system_dark = matches!(cx.window_appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
                    look::fallback(theme_arg.as_deref(), system_dark, build)
                }
            };
            let p = resolved.palette;
            Theme::change(if p.dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
            sync_kit_theme(cx, &p);
            apply_font(cx, resolved.font_family.as_deref(), resolved.text_px);
            let look_watch = Watch::new(look_path);
            cx.on_window_closed(|cx, _| {
                glass::detach_attached();
                cx.quit();
            })
            .detach();

            let mut options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(layout::WINDOW_W), px(layout::WINDOW_H)), cx))),
                window_min_size: Some(size(px(layout::MIN_W), px(layout::MIN_H))),
                window_background: resolved.material,
                ..TitleBar::window_options()
            };
            let mut titlebar = options.titlebar.take().unwrap_or_default();
            titlebar.title = Some("RustyConverter".into());
            options.titlebar = Some(titlebar);
            let theme_for_view = theme_arg.clone();
            let lang_for_view = lang_arg.clone();
            let initial = resolved.clone();
            let file_for_view = file_look.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| {
                    Converter::new(
                        initial.clone(),
                        file_for_view.clone(),
                        look_watch,
                        theme_for_view.clone(),
                        lang_for_view.clone(),
                        files.clone(),
                        window,
                        cx,
                    )
                })
            })
            .detach_and_log_err(cx);
        });
}

fn sync_kit_theme(cx: &mut App, p: &Palette) {
    let t = Theme::global_mut(cx);
    t.colors.background = p.window_bg;
    t.tokens.background = p.window_bg.into();
    t.colors.accent = p.accent;
    t.colors.accent_foreground = p.accent_text;
    t.colors.foreground = p.text;
    t.colors.border = p.border;
    t.colors.muted = p.hover;
    t.colors.muted_foreground = p.text_secondary;
    t.colors.list_active = p.selection;
    t.colors.list_active_border = p.selection_border;
    t.colors.button_primary = p.accent;
    t.colors.button_primary_foreground = p.accent_text;
    t.colors.primary = p.accent;
    t.colors.primary_foreground = p.accent_text;
    t.colors.ring = p.accent;
    t.tokens = t.colors.into();
    t.tokens.background = p.window_bg.into();
}

/// The family the look names when it is installed, else rustyfiles' default story: Segoe UI
/// Variable Text where the variable font exists, else the system UI font.
fn resolve_family(cx: &App, want: Option<&str>) -> SharedString {
    if let Some(w) = want.map(str::trim).filter(|w| !w.is_empty()) {
        if cx.text_system().all_font_names().iter().any(|n| n == w) {
            return w.into();
        }
    }
    if std::path::Path::new(r"C:\Windows\Fonts\SegUIVar.ttf").exists() {
        "Segoe UI Variable Text".into()
    } else {
        ".SystemUIFont".into()
    }
}

fn apply_font(cx: &mut App, want: Option<&str>, text_px: f32) {
    let family = resolve_family(cx, want);
    let theme = Theme::global_mut(cx);
    theme.font_family = family;
    theme.font_size = px(text_px);
}

/// A line in `ui.log` under `%LOCALAPPDATA%\rustyconverter`: what the glass engine did, for when a
/// window looks wrong and there is no console to ask.
fn ui_log(line: &str) {
    use std::io::Write;
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = base.join(rc_core::ID).join("ui.log");
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{line}");
    }
}

/// The Windows file picker, multi-select. Empty when nothing was chosen or the picker could not
/// open.
#[cfg(windows)]
fn pick_files() -> Vec<PathBuf> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    let mut buf = vec![0u16; 65_536];
    // (a double NUL ends the filter list)
    let filter: Vec<u16> = "All files\0*.*\0\0".encode_utf16().collect();
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
    ofn.lpstrFilter = filter.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.Flags = OFN_ALLOWMULTISELECT | OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST;
    let opened = unsafe { GetOpenFileNameW(&mut ofn) };
    if opened == 0 {
        return Vec::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut i = 0;
    while i < buf.len() {
        let mut j = i;
        while j < buf.len() && buf[j] != 0 {
            j += 1;
        }
        if j == i {
            break;
        }
        parts.push(String::from_utf16_lossy(&buf[i..j]));
        i = j + 1;
    }
    if parts.is_empty() {
        return Vec::new();
    }
    if parts.len() == 1 {
        return vec![PathBuf::from(&parts[0])];
    }
    // multi-select: the first string is the folder, the rest are names in it
    let dir = PathBuf::from(&parts[0]);
    parts[1..].iter().map(|n| dir.join(n)).collect()
}

#[cfg(not(windows))]
fn pick_files() -> Vec<PathBuf> {
    Vec::new()
}

/// Where one job of the queue stands.
#[derive(Clone, Debug, PartialEq)]
enum JobState {
    Queued,
    /// 0..=1 as the work goes: the encoder's own numbers, or zero until a single-step job ends.
    Running(f32),
    Done { bytes_in: u64, bytes_out: u64 },
    Failed(String),
    /// Cut short by Cancel before it finished.
    Stopped,
}

/// One job of a run: one file on its way to one format.
#[derive(Clone, Debug)]
struct Job {
    file: PathBuf,
    target: Target,
    state: JobState,
}

/// What the worker thread tells the window while a batch runs.
enum BatchEvent {
    Started(PathBuf, Target),
    Progress(PathBuf, Target, f32),
    Done { file: PathBuf, target: Target, bytes_in: u64, bytes_out: u64, outs: Vec<PathBuf> },
    Failed(PathBuf, Target, String),
    Stopped(PathBuf, Target),
    Finished,
}

/// Converts the jobs, one by one, on the worker thread: a file can go to more than one format
/// and one format to many files. `tx` carries the progress to the window and the lines come
/// back at the end: what was made, and what failed or left a note. `cancel` stops the batch
/// between jobs and is asked by the converters between blocks. Where a result goes is the
/// `place`/`overwrite` pair the window chose; files out of a dropped folder mirror it under an
/// output folder through `roots`.
#[allow(clippy::too_many_arguments)]
fn run_batch(
    jobs: &[(PathBuf, Target)],
    options: &Options,
    place: &Place,
    overwrite: Overwrite,
    roots: &HashMap<PathBuf, PathBuf>,
    queue: &[PathBuf],
    cancel: &AtomicBool,
    tx: &Sender<BatchEvent>,
) -> (Vec<String>, Vec<String>) {
    let mut made = Vec::new();
    let mut failed = Vec::new();
    // (the queue's own files are claimed before the first plan, so no result can take a
    // source's name: converting a file to its own format with Replace must not eat it)
    let mut claimed: std::collections::HashSet<PathBuf> = queue.iter().cloned().collect();
    for (file, target) in jobs {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let _ = tx.send(BatchEvent::Started(file.clone(), *target));
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| file.display().to_string());
        let bytes_in = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
        let stopped = || cancel.load(Ordering::Relaxed);
        let mut tell = |fraction: f32| {
            let _ = tx.send(BatchEvent::Progress(file.clone(), *target, fraction.clamp(0.0, 1.0)));
        };
        let root = roots.get(file).map(|p| p.as_path());
        match convert::convert_placed(file, *target, options, place, root, overwrite, &mut claimed, &mut tell, &stopped) {
            Ok(done) => {
                let bytes_out = done.files.iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum();
                let outs = done.files.clone();
                let _ = tx.send(BatchEvent::Done { file: file.clone(), target: *target, bytes_in, bytes_out, outs });
                for p in &done.files {
                    // (a file beside the source goes by its name; one sent to a folder shows where it went)
                    let shown = if p.parent() == file.parent() {
                        p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
                    } else {
                        p.display().to_string()
                    };
                    made.push(format!("{name} -> {shown}"));
                }
                for note in done.notes {
                    failed.push(format!("{name}: {note}"));
                }
            }
            // a job stopped by Cancel is not a failure: the row says so and nothing is reported
            Err(_) if cancel.load(Ordering::Relaxed) => {
                let _ = tx.send(BatchEvent::Stopped(file.clone(), *target));
            }
            Err(e) => {
                let why = format!("{e:#}");
                let _ = tx.send(BatchEvent::Failed(file.clone(), *target, why.clone()));
                failed.push(format!("{name}: {why}"));
            }
        }
    }
    let _ = tx.send(BatchEvent::Finished);
    (made, failed)
}

/// The line under the options after a drop or a command line gave folders: what the walk left
/// out, and whether it stopped at the cap.
fn add_note(got: &rc_core::Collected) -> Option<String> {
    let mut parts = Vec::new();
    if got.hidden > 0 {
        parts.push(format!("{} hidden", got.hidden));
    }
    if got.unsupported > 0 {
        parts.push(format!("{} not convertible", got.unsupported));
    }
    let mut line = (!parts.is_empty()).then(|| format!("Left out: {}.", parts.join(", ")));
    if got.truncated {
        let stop = format!("Stopped at {} files.", rc_core::MAX_FILES);
        line = Some(match line {
            Some(l) => format!("{l} {stop}"),
            None => stop,
        });
    }
    line
}

/// The size change of a finished row: `63 KB → 82 KB (+30%)`. None when no size was recorded.
fn delta_label(jobs: &[&Job]) -> Option<String> {
    let (mut b_in, mut b_out) = (0u64, 0u64);
    let mut any = false;
    for j in jobs {
        if let JobState::Done { bytes_in, bytes_out } = j.state {
            any = true;
            b_in += bytes_in;
            b_out += bytes_out;
        }
    }
    if !any || b_in == 0 {
        return None;
    }
    let pct = ((b_out as f64 - b_in as f64) / b_in as f64 * 100.0).round() as i64;
    let sign = if pct > 0 { format!("+{pct}%") } else { format!("{pct}%") };
    Some(format!("{} → {} ({sign})", fmt_bytes(b_in), fmt_bytes(b_out)))
}

fn fmt_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let n = bytes as f64;
    if n < KB {
        format!("{} B", bytes)
    } else if n < KB * KB {
        format!("{:.0} KB", n / KB)
    } else {
        format!("{:.1} MB", n / (KB * KB))
    }
}

/// The extension as the glyph writes it: four letters at most, upper case.
fn ext_label(path: &Path) -> String {
    let ext = rf_convert::ext_of(path).to_uppercase();
    if ext.is_empty() {
        "FILE".to_string()
    } else {
        ext.chars().take(4).collect()
    }
}

/// A file's glyph: the extension in a tinted tile, tinted by the family it belongs to.
fn glyph(path: &Path, big: bool, z: f32) -> AnyElement {
    let (bg, fg) = match rc_core::family_of(path) {
        Some(Family::Pictures) => (rgba(0x60a5fa26), rgba(0x93c5fdff)),
        Some(Family::Video) => (rgba(0x2dd4bf26), rgba(0x5eead4ff)),
        Some(Family::Text) => (rgba(0x94a3b826), rgba(0xcbd5e1ff)),
        Some(Family::Tables) => (rgba(0x38bdf826), rgba(0x7dd3fcff)),
        Some(Family::Data) => (rgba(0x34d39926), rgba(0x6ee7b7ff)),
        Some(Family::Pdf) => (rgba(0xf8717126), rgba(0xfca5a5ff)),
        Some(Family::Sound) => (rgba(0xa78bfa26), rgba(0xc4b5fdff)),
        Some(Family::Archives) => (rgba(0xfbbf2626), rgba(0xfcd34dff)),
        None => (rgba(0x94a3b826), rgba(0xcbd5e1ff)),
    };
    let side = if big { layout::GLYPH_BIG_PX } else { layout::GLYPH_PX };
    let text = if big { 13.0 * z } else { 9.5 * z };
    div()
        .flex_shrink_0()
        .w(px(side * z))
        .h(px(side * z))
        .rounded(px(if big { 12.0 } else { 8.0 }))
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(text))
        .font_weight(FontWeight::BOLD)
        .text_color(fg)
        .child(ext_label(path))
        .into_any_element()
}

/// Decodes a picture at `max_side` into a GPUI image (BGRA, straight alpha).
fn picture_image(path: &Path, max_side: u32) -> Option<Arc<RenderImage>> {
    if rc_core::family_of(path) != Some(Family::Pictures) {
        return None;
    }
    let opened = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let img = opened.decode().ok()?;
    let small = img.thumbnail(max_side, max_side).to_rgba8();
    let (w, h) = small.dimensions();
    let mut data = small.into_raw();
    for px in data.chunks_exact_mut(4) {
        px.swap(0, 2); // RGBA -> BGRA
    }
    let buf = image::RgbaImage::from_raw(w, h, data)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

/// The counter that keeps a slow preview decode from painting over a newer pick: each pick
/// takes the next number, and a decode lands only while its number is still the current one.
#[derive(Default)]
struct PreviewPick {
    seq: u32,
}

impl PreviewPick {
    fn pick(&mut self) -> u32 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    fn still(&self, seq: u32) -> bool {
        seq == self.seq
    }
}

/// The app's own icon for the empty state, from the PNG that is compiled into the exe.
fn app_icon() -> Option<Arc<RenderImage>> {
    static BYTES: &[u8] = include_bytes!("../assets/rustyconverter-256.png");
    let img = image::load_from_memory(BYTES).ok()?;
    let rgba = img.thumbnail(160, 160).to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut data = rgba.into_raw();
    for px in data.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let buf = image::RgbaImage::from_raw(w, h, data)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
}

/// Backs up a little before it settles, for the tick that lands on a finished conversion.
fn ease_out_back(t: f32) -> f32 {
    const C1: f32 = 1.70158;
    const C3: f32 = C1 + 1.0;
    1.0 + C3 * (t - 1.0).powi(3) + C1 * (t - 1.0).powi(2)
}

/// A press that sinks under the pointer on the way down and settles back with a touch of
/// overshoot on release. `down` comes from the view's press state, so an interrupt (leaving the
/// control mid-press) lands on the other curve from wherever the first one got to.
fn press_fx<E: Styled + IntoElement + 'static>(el: E, key: &str, down: bool, z: f32) -> AnyElement {
    let sink = 1.2 * z;
    let dim = 0.14;
    let id = ElementId::Name(format!("rc-press-{key}-{}", usize::from(down)).into());
    if down {
        el.with_animation(
            id,
            Animation::new(Duration::from_millis(layout::PRESS_MS)).with_easing(ease_out_quint()),
            move |el, t| el.opacity(1.0 - dim * t).mt(px(sink * t)),
        )
        .into_any_element()
    } else {
        el.with_animation(
            id,
            Animation::new(Duration::from_millis(layout::REBOUND_MS)).with_easing(ease_out_back),
            move |el, t| el.opacity(((1.0 - dim) + dim * t).min(1.0)).mt(px(sink * (1.0 - t))),
        )
        .into_any_element()
    }
}

/// A bar of accent light that sweeps left to right forever, for work in progress: the same
/// scan bar RustySweep draws under its scanning cards.
fn sweep_line(p: Palette, z: f32) -> AnyElement {
    let h = 2.0 * z;
    let a = p.accent;
    let soft = Hsla { a: 0.0, ..a };
    div()
        .w_full()
        .h(px(h))
        .rounded(px(1.0))
        .overflow_hidden()
        .bg(Hsla { a: 0.10, ..a })
        .with_animation(
            ElementId::Name("rc-sweep".into()),
            Animation::new(Duration::from_millis(layout::SWEEP_MS)).repeat(),
            move |el, d| {
                el.child(
                    div()
                        .h_full()
                        .w(relative(0.34))
                        .ml(relative(d * 1.34 - 0.34))
                        .bg(linear_gradient(90., linear_color_stop(soft, 0.0), linear_color_stop(Hsla { a: 0.95, ..a }, 1.0))),
                )
            },
        )
        .into_any_element()
}

/// A determinate bar of accent under a row: how far its conversion got.
fn progress_bar(p: Palette, z: f32, fraction: f32) -> AnyElement {
    let a = p.accent;
    let f = fraction.clamp(0.0, 1.0);
    div()
        .w_full()
        .h(px(2.0 * z))
        .rounded(px(1.0))
        .overflow_hidden()
        .bg(Hsla { a: 0.16, ..a })
        .child(div().h_full().w(relative(f)).rounded(px(1.0)).bg(a))
        .into_any_element()
}

/// A caption and its pills.
fn option_group(caption: &str, chips: Vec<AnyElement>, z: f32, p: Palette) -> AnyElement {
    v_flex()
        .gap(px(3.0 * z))
        .child(div().text_size(px(10.5 * z)).text_color(p.text_secondary).child(caption.to_string()))
        .child(h_flex().flex_wrap().gap(px(3.0 * z)).children(chips))
        .into_any_element()
}

/// The label a kept output folder's chip shows: the folder's own name, or the whole path when
/// it has none (a drive's root).
fn folder_label(dir: &Path) -> String {
    dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.display().to_string())
}

/// Opens Explorer with the file picked (its folder if it is already gone).
fn reveal(path: &Path) {
    let arg = format!("/select,{}", path.display());
    let _ = std::process::Command::new("explorer").arg(arg).spawn();
}

pub struct Converter {
    focus: FocusHandle,
    look: Look,
    p: Palette,
    /// The look look.json gave at startup, kept so Theme → System falls back to it.
    file_look: Option<Look>,
    look_watch: Watch,
    theme_arg: Option<String>,
    #[allow(dead_code)]
    lang_arg: Option<String>,
    glass: Glass,
    glass_shown: bool,
    glass_started: bool,
    files: Vec<PathBuf>,
    /// For a file found inside a dropped folder, the folder that was dropped: an output folder
    /// mirrors it.
    roots: HashMap<PathBuf, PathBuf>,
    /// Beside the source, or one output folder for everything.
    place: Place,
    /// What happens to a file already at the result's name.
    overwrite: Overwrite,
    /// The first file the last run wrote, for the toast's "Open folder".
    last_out: Option<PathBuf>,
    /// The saved settings: output folder, overwrite policy, watched folder, notification flag.
    settings: Settings,
    /// The live watcher of `settings.watch`, when one is running.
    watch: Option<FolderWatch>,
    /// Bumped when the watch starts or stops, so an old polling loop lets go.
    watch_seq: u32,
    /// Files this window wrote, by `watch::key`: the watcher must never convert our own results.
    made: std::collections::HashSet<String>,
    /// The Settings panel is open over the window.
    panel: bool,
    /// The key sheet (F1) is open over the window.
    keys_sheet: bool,
    /// The row the preview card shows; `None` when the list is empty.
    selected: Option<usize>,
    /// The formats picked for the selected file, in the order they are offered. Empty when the
    /// window is on its default: the format used last, else the first one offered.
    picked: Vec<Target>,
    /// The jobs of the last run in order, with where each one stands: the queue the rows show.
    queue: Vec<Job>,
    /// The switch the running batch asks between jobs and blocks: true stops it.
    cancel: Option<Arc<AtomicBool>>,
    /// When the running batch began, for the time-left line.
    batch_started: Option<Instant>,
    /// A plain line under the options when a run was stopped part-way.
    note: Option<String>,
    options: Options,
    busy: bool,
    /// `a.png -> a.jpg` lines of the last conversion.
    results: Vec<String>,
    /// Why the last conversion (or part of it) failed.
    error: Option<String>,
    /// The big preview of the selected picture, decoded once per pick.
    preview: Option<(PathBuf, Arc<RenderImage>)>,
    /// Which pick the preview decode in flight belongs to.
    preview_seq: PreviewPick,
    /// Small thumbnails for the list rows, by path.
    thumbs: HashMap<PathBuf, Arc<RenderImage>>,
    /// The app icon drawn on the empty card.
    icon: Option<Arc<RenderImage>>,
    /// The file being taken out of the list: its row folds away for a moment before it goes.
    leaving: Option<PathBuf>,
    /// A drag is over the window right now.
    drag_hot: bool,
    /// The control the pointer is held down on (its element id): the press sinks while it is
    /// set and settles back when it clears.
    pressed: Option<SharedString>,
    /// When the last drag movement was seen, so the glow goes away if the drag leaves the window.
    drag_last: Option<std::time::Instant>,
    /// The watchdog that clears the glow is running.
    drag_watch: bool,
    /// Counts each fresh drag-over, so every one gets its own fade-in.
    drag_seq: u32,
    /// A drop has just landed: the ring that washes out over the window, while it lasts.
    land: Option<u32>,
    land_seq: u32,
    /// Bumped whenever what is on screen changes; the cards fade in each time.
    view_seq: u32,
    /// The format and the rows chosen last, kept across windows like rustyfiles' convert
    /// defaults.
    defaults: Defaults,
}

impl Converter {
    #[allow(clippy::too_many_arguments)]
    fn new(
        look: Look,
        file_look: Option<Look>,
        look_watch: Watch,
        theme_arg: Option<String>,
        lang_arg: Option<String>,
        files: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let p = look.palette;
        // a folder given on the command line is walked the same way a drop is; with nothing given,
        // the queue the last window left comes back from session.json
        let restored = if files.is_empty() { Some(Session::load()) } else { None };
        let got = rc_core::collect(&files);
        let note = add_note(&got);
        let mut files = got.files;
        let mut roots = got.roots;
        let mut recall = None;
        if let Some(s) = restored {
            if files.is_empty() {
                files = s.files;
                roots = s.roots;
                recall = s.selected;
            }
        }
        let selected = recall.and_then(|sel| files.iter().position(|f| *f == sel)).or_else(|| (!files.is_empty()).then_some(0));
        // where results go and what happens to a file already there come from settings.json
        let mut settings = settings::load();
        // (the folder an older settings file kept joins the recent list at its front)
        if let Some(dir) = settings.out.clone() {
            settings.remember_out(&dir);
        }
        let place = match &settings.out {
            Some(dir) => Place::Folder(dir.clone()),
            None => Place::Beside,
        };
        let overwrite = settings.overwrite;
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let this = Converter {
            focus,
            look,
            p,
            file_look,
            look_watch,
            theme_arg,
            lang_arg,
            glass: Glass::default(),
            glass_shown: false,
            glass_started: false,
            files,
            roots,
            place,
            overwrite,
            last_out: None,
            settings,
            watch: None,
            watch_seq: 0,
            made: std::collections::HashSet::new(),
            panel: false,
            keys_sheet: false,
            selected,
            picked: Vec::new(),
            queue: Vec::new(),
            cancel: None,
            batch_started: None,
            note,
            options: Options::default(),
            busy: false,
            results: Vec::new(),
            error: None,
            preview: None,
            preview_seq: PreviewPick::default(),
            thumbs: HashMap::new(),
            icon: app_icon(),
            leaving: None,
            drag_hot: false,
            pressed: None,
            drag_last: None,
            drag_watch: false,
            drag_seq: 0,
            land: None,
            land_seq: 0,
            view_seq: 0,
            defaults: defaults::load(),
        };
        let mut this = this;
        this.apply_defaults();
        this.reload_preview(cx);
        this.load_thumbs(cx);
        // look.json is followed while the window is open; the file is small and this costs nothing
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            if this.update_in(cx, |this, window, cx| this.poll_look(window, cx)).is_err() {
                break;
            }
        })
        .detach();
        // a watched folder saved in settings starts watching as the window opens
        this.save_session();
        this.start_watch(window, cx);
        this
    }

    // ----------------------------------------------------------- session & settings ----

    /// Writes the queue to session.json: what is in the list now, and the row that is picked.
    fn save_session(&self) {
        Session { files: self.files.clone(), roots: self.roots.clone(), selected: self.selected.and_then(|i| self.files.get(i).cloned()) }.save();
    }

    /// Copies the live choices into `settings` and writes settings.json.
    fn save_settings(&mut self) {
        self.settings.out = match &self.place {
            Place::Folder(dir) => Some(dir.clone()),
            Place::Beside => None,
        };
        self.settings.overwrite = self.overwrite;
        self.settings.save();
    }

    /// Starts (or restarts) watching `settings.watch`. The folder is listed once a second; new
    /// files that land in it join the list and convert with the formats chosen now. A file this
    /// window wrote is never taken for an arrival, so a watch that shares its folder with the
    /// output cannot loop.
    fn start_watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.watch = self.settings.watch.clone().map(FolderWatch::start);
        self.watch_seq = self.watch_seq.wrapping_add(1);
        let seq = self.watch_seq;
        if self.watch.is_none() {
            return;
        }
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(1000)).await;
            let keep = this.update_in(cx, |this, window, cx| {
                if this.watch_seq != seq {
                    return false;
                }
                if !this.busy {
                    if let Some(w) = this.watch.as_mut() {
                        let fresh: Vec<PathBuf> = w.poll().into_iter().filter(|p| !this.made.contains(&watch::key(p))).collect();
                        if !fresh.is_empty() {
                            this.on_arrivals(fresh, window, cx);
                        }
                    }
                }
                true
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    /// Files that landed in the watched folder: they join the list and convert by the formats
    /// chosen now. One that no picked format can take waits in the list until chosen.
    fn on_arrivals(&mut self, fresh: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let fresh: Vec<PathBuf> = fresh.into_iter().filter(|p| !self.files.contains(p)).collect();
        if fresh.is_empty() {
            return;
        }
        self.add_paths(fresh.clone(), cx);
        let chosen = self.effective_targets();
        let mut jobs = Vec::new();
        for t in &chosen {
            for f in self.batch_for(*t) {
                if fresh.contains(&f) {
                    jobs.push((f.clone(), *t));
                }
            }
        }
        if !jobs.is_empty() {
            self.start_convert(jobs, window, cx);
        }
    }

    // ------------------------------------------------------------------ the look ----

    fn poll_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.look_watch.poll() else { return };
        let build = look::windows_build();
        let parsed = text.as_deref().and_then(|t| serde_json::from_str::<look::LookFile>(t).ok());
        let resolved_file = parsed.as_ref().map(|f| look::resolve(f, build));
        if let Some(f) = &resolved_file {
            self.file_look = Some(f.clone());
        } else {
            self.file_look = None;
        }
        let system_dark = matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
        let new_look = match (self.settings.theme.as_deref(), &resolved_file) {
            (Some(theme), _) => look::fallback(Some(theme), system_dark, build),
            (None, Some(f)) => f.clone(),
            (None, None) => look::fallback(self.theme_arg.as_deref(), system_dark, build),
        };
        self.apply_look(new_look, window, cx);
    }

    /// Puts a resolved look on the window: palette, material, glass and font, all at once.
    fn apply_look(&mut self, new_look: Look, window: &mut Window, cx: &mut Context<Self>) {
        Theme::change(if new_look.dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
        let shown = self.glass_shown;
        let palette = if shown { new_look.palette.over_glass(new_look.surface) } else { new_look.palette };
        self.p = palette;
        if shown {
            window.set_background_appearance(WindowBackgroundAppearance::Transparent);
        } else {
            window.set_background_appearance(new_look.material);
        }
        sync_kit_theme(cx, &self.p);
        apply_font(cx, new_look.font_family.as_deref(), new_look.text_px);
        let want_glass = new_look.glass;
        self.look = new_look;
        if want_glass && !self.glass_started {
            self.glass_started = true;
            self.start_glass(window, cx);
        } else if !want_glass {
            self.glass.stop();
            self.glass_shown = false;
            self.glass_started = false;
        }
        cx.notify();
    }

    /// Theme chosen in Settings: `None` follows look.json or Windows, otherwise light, dark or
    /// black is applied straight away and kept in settings.json.
    fn set_theme(&mut self, choice: Option<&'static str>, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme = choice.map(str::to_string);
        self.settings.save();
        let build = look::windows_build();
        let system_dark = matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
        let new_look = match (self.settings.theme.as_deref(), &self.file_look) {
            (Some(theme), _) => look::fallback(Some(theme), system_dark, build),
            (None, Some(f)) => f.clone(),
            (None, None) => look::fallback(self.theme_arg.as_deref(), system_dark, build),
        };
        self.apply_look(new_look, window, cx);
    }

    fn palette_for(&self, glass_shown: bool) -> Palette {
        if glass_shown { self.look.palette.over_glass(self.look.surface) } else { self.look.palette }
    }

    fn start_glass(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        Glass::set_look(self.look.hg);
        let hwnd = glass::window_hwnd(window);
        let ok = self.glass.start(hwnd, self.p.dark);
        ui_log(&format!("glass start hwnd={hwnd} ok={ok} failure={:?}", self.glass.failure()));
        if !ok {
            return;
        }
        let generation = self.glass.generation();
        cx.spawn_in(window, async move |this, cx| {
            let mut last_state = "";
            loop {
                let Ok(shown) = this.update(cx, |this, _| this.glass.shown()) else { break };
                let Ok(cur) = this.update(cx, |this, _| this.glass.state_name()) else { break };
                if cur != last_state {
                    ui_log(&format!("glass state -> {cur}"));
                    last_state = cur;
                }
                let ms = if shown { 500 } else { 50 };
                cx.background_executor().timer(Duration::from_millis(ms)).await;
                let Ok(go_on) = this.update_in(cx, |this, window, cx| match this.glass.poll(generation) {
                    Poll::Stop => {
                        ui_log("glass stopped");
                        false
                    }
                    Poll::Starting => true,
                    Poll::Running { first } => {
                        if first {
                            ui_log("glass running");
                            this.set_glass_shown(true, window, cx);
                        }
                        true
                    }
                    Poll::Failed => {
                        ui_log(&format!("glass failed: {:?}", this.glass.failure()));
                        this.set_glass_shown(false, window, cx);
                        false
                    }
                }) else {
                    break;
                };
                if !go_on {
                    break;
                }
            }
        })
        .detach();
    }

    fn set_glass_shown(&mut self, shown: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.glass_shown == shown {
            return;
        }
        self.glass_shown = shown;
        self.p = self.palette_for(shown);
        if shown {
            window.set_background_appearance(WindowBackgroundAppearance::Transparent);
        } else {
            window.set_background_appearance(self.look.material);
        }
        sync_kit_theme(cx, &self.p);
        cx.notify();
    }

    fn titlebar_bg(&self) -> Hsla {
        if self.glass_shown { Hsla { a: look::glass_bar_wash(self.look.surface), ..self.p.card_bg } } else { self.p.window_bg }
    }

    // ----------------------------------------------------------------- the actions ----

    /// Queues the files that are new to the list: folders are walked for what the converter
    /// reads (dot-named entries and files no reader takes are left out and counted), loose files
    /// join as they are, and missing paths are left out. Each file walked out of a folder
    /// remembers that folder, so an output folder can mirror it.
    fn add_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let before = self.files.len();
        let got = rc_core::collect(&paths);
        let got_note = add_note(&got);
        self.roots.extend(got.roots);
        for path in got.files {
            if !self.files.contains(&path) {
                self.files.push(path);
            }
        }
        if self.selected.is_none() && !self.files.is_empty() {
            self.selected = Some(0);
            self.reload_preview(cx);
            self.apply_defaults();
        }
        self.results.clear();
        self.error = None;
        if !self.busy {
            self.queue.clear();
            self.note = got_note;
        }
        self.view_seq = self.view_seq.wrapping_add(1);
        self.save_session();
        self.load_thumbs(cx);
        if self.files.len() > before {
            // the drop landed: a ring of accent washes out over the window while the new rows
            // slide in and flash
            self.pulse_ring(cx);
        }
        cx.notify();
    }

    /// The accent ring that answers a change to the window: it washes out once, then lets go.
    fn pulse_ring(&mut self, cx: &mut Context<Self>) {
        self.land_seq = self.land_seq.wrapping_add(1);
        self.land = Some(self.land_seq);
        let seq = self.land_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(layout::LAND_MS + 40)).await;
            let _ = this.update(cx, |this, cx| {
                if this.land == Some(seq) {
                    this.land = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn add_files(&mut self, cx: &mut Context<Self>) {
        let picked = pick_files();
        self.add_paths(picked, cx);
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.files.len() || self.selected == Some(index) {
            return;
        }
        self.selected = Some(index);
        self.picked.clear();
        self.results.clear();
        self.error = None;
        if !self.busy {
            self.queue.clear();
            self.note = None;
        }
        self.view_seq = self.view_seq.wrapping_add(1);
        self.reload_preview(cx);
        self.apply_defaults();
        self.save_session();
        cx.notify();
    }

    /// Starts decoding the selected picture off the UI thread, so picking a row shows at once:
    /// the preview card keeps its big glyph tile until the picture lands. A decode that lands
    /// after another row was picked is dropped.
    fn reload_preview(&mut self, cx: &mut Context<Self>) {
        let file = self.selected.and_then(|i| self.files.get(i)).cloned();
        if file.as_ref().is_some_and(|f| self.preview.as_ref().is_some_and(|(p, _)| p == f)) {
            return;
        }
        let seq = self.preview_seq.pick();
        self.preview = None;
        let Some(path) = file else { return };
        cx.spawn(async move |this, cx| {
            let want = path.clone();
            let img = cx.background_executor().spawn(async move { picture_image(&want, 760) }).await;
            let _ = this.update(cx, |this, cx| {
                if !this.preview_seq.still(seq) {
                    return;
                }
                if let Some(img) = img {
                    this.preview = Some((path, img));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Starts decoding the list rows' thumbnails off the UI thread; a row keeps its tinted
    /// glyph tile until its picture lands.
    fn load_thumbs(&mut self, cx: &mut Context<Self>) {
        let missing: Vec<PathBuf> = self
            .files
            .iter()
            .filter(|f| !self.thumbs.contains_key(*f) && rc_core::family_of(f) == Some(Family::Pictures))
            .cloned()
            .collect();
        for path in missing {
            cx.spawn(async move |this, cx| {
                let want = path.clone();
                let img = cx.background_executor().spawn(async move { picture_image(&want, 128) }).await;
                let Some(img) = img else { return };
                let _ = this.update(cx, |this, cx| {
                    if this.files.iter().any(|f| f == &path) {
                        this.thumbs.insert(path, img);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Takes a file out of the list: its row folds away first, then the entry goes.
    fn remove_file(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.files.len() || self.busy {
            return;
        }
        let path = self.files[index].clone();
        self.roots.remove(&path);
        self.selected = match self.selected {
            _ if self.files.len() <= 1 => None,
            Some(s) if s == index => Some(index.min(self.files.len() - 2)),
            Some(s) if s > index => Some(s - 1),
            other => other,
        };
        self.picked.clear();
        self.results.clear();
        self.error = None;
        self.queue.clear();
        self.note = None;
        self.leaving = Some(path.clone());
        self.view_seq = self.view_seq.wrapping_add(1);
        self.reload_preview(cx);
        self.apply_defaults();
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(layout::OUT_MS + 30)).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(pos) = this.files.iter().position(|f| *f == path) {
                    this.files.remove(pos);
                    if this.selected.is_some_and(|s| s > pos) {
                        this.selected = this.selected.map(|s| s - 1);
                    }
                }
                if this.leaving.as_ref() == Some(&path) {
                    this.leaving = None;
                }
                this.reload_preview(cx);
                this.view_seq = this.view_seq.wrapping_add(1);
                this.save_session();
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_files(&mut self, cx: &mut Context<Self>) {
        self.files.clear();
        self.roots.clear();
        self.last_out = None;
        self.selected = None;
        self.picked.clear();
        self.preview_seq.pick();
        self.preview = None;
        self.leaving = None;
        self.results.clear();
        self.error = None;
        if !self.busy {
            self.queue.clear();
            self.note = None;
        }
        self.view_seq = self.view_seq.wrapping_add(1);
        self.save_session();
        cx.notify();
    }

    /// Walks the selection one row up or down, skipping a row that is on its way out. A key
    /// pressed at either end simply stays put.
    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(now) = self.selected else { return };
        let mut i = now as isize;
        loop {
            i += delta;
            if i < 0 || i as usize >= self.files.len() {
                return;
            }
            if self.leaving.as_ref() == Some(&self.files[i as usize]) {
                continue;
            }
            self.select(i as usize, cx);
            return;
        }
    }

    /// A click on a format chip: the format joins the picked set, or leaves it. The first click
    /// while the window still shows its default set starts from that set, so the shown format
    /// stays on and the clicked one joins it. The last remaining format stays picked.
    fn toggle_target(&mut self, target: Target, cx: &mut Context<Self>) {
        self.error = None;
        let offered = self.targets();
        if self.picked.is_empty() {
            self.picked = self.effective_targets();
        }
        if let Some(pos) = self.picked.iter().position(|t| *t == target) {
            self.picked.remove(pos);
        } else {
            self.picked.push(target);
            if let Some(rows) = self.defaults.rows.get(target.label()).copied() {
                rows.apply(target, &mut self.options);
            }
        }
        // back in the order the chips are shown
        self.picked.sort_by_key(|t| offered.iter().position(|o| o == t).unwrap_or(usize::MAX));
        self.keep_choice(cx);
    }

    /// A drag is moving over the window (or has left it): keep the glow in step, and bring up a
    /// watchdog that takes it down as soon as the drag stops coming.
    fn note_drag(&mut self, hot: bool, cx: &mut Context<Self>) {
        self.drag_last = Some(std::time::Instant::now());
        if hot != self.drag_hot {
            self.drag_hot = hot;
            if hot {
                self.drag_seq = self.drag_seq.wrapping_add(1);
            }
            cx.notify();
        }
        if hot && !self.drag_watch {
            self.drag_watch = true;
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                let stale = this
                    .update(cx, |this, cx| {
                        let quiet = this.drag_last.is_none_or(|t| t.elapsed() > Duration::from_millis(300));
                        if quiet {
                            this.drag_watch = false;
                            if this.drag_hot {
                                this.drag_hot = false;
                                cx.notify();
                            }
                        }
                        quiet
                    })
                    .unwrap_or(true);
                if stale {
                    break;
                }
            })
            .detach();
        }
    }

    /// The formats the selected file can become.
    fn targets(&self) -> Vec<Target> {
        match self.selected.and_then(|i| self.files.get(i)) {
            Some(f) => convert::targets_for(std::slice::from_ref(f)),
            None => Vec::new(),
        }
    }

    /// What the action bar will do: the picked formats this file can still take, else the set
    /// kept for its family, else the format used last if this file can still take it, else the
    /// first one offered.
    fn effective_targets(&self) -> Vec<Target> {
        let targets = self.targets();
        let picked: Vec<Target> = self.picked.iter().copied().filter(|t| targets.contains(t)).collect();
        if !picked.is_empty() {
            return picked;
        }
        let family = self.selected.and_then(|i| self.files.get(i)).and_then(|f| rc_core::family_of(f));
        if let Some(labels) = family.and_then(|f| self.defaults.picked.get(f.label())) {
            let kept: Vec<Target> = targets
                .iter()
                .copied()
                .filter(|t| labels.iter().any(|l| l == t.label()))
                .collect();
            if !kept.is_empty() {
                return kept;
            }
        }
        targets
            .iter()
            .copied()
            .find(|t| Some(t.label()) == self.defaults.last.as_deref())
            .or_else(|| targets.first().copied())
            .into_iter()
            .collect()
    }

    /// Puts the kept rows of the effective formats back into the options. Which formats those
    /// are is [`Self::effective_targets`]'s answer: the picks, the set kept for the family, or
    /// the format used last.
    fn apply_defaults(&mut self) {
        let targets = self.targets();
        self.picked.retain(|t| targets.contains(t));
        for target in self.effective_targets() {
            if let Some(rows) = self.defaults.rows.get(target.label()).copied() {
                rows.apply(target, &mut self.options);
            }
        }
    }

    /// Remembers the formats and the rows the window is on now, the way a kept default works in
    /// rustyfiles: the next window opens on them and a plain Enter uses them.
    fn keep_choice(&mut self, cx: &mut Context<Self>) {
        let chosen = self.effective_targets();
        if let Some(last) = self.picked.last().copied().or_else(|| chosen.first().copied()) {
            self.defaults.last = Some(last.label().to_string());
        }
        for target in &chosen {
            self.defaults.rows.insert(target.label().to_string(), Rows::capture(*target, &self.options));
        }
        if let Some(family) = self.selected.and_then(|i| self.files.get(i)).and_then(|f| rc_core::family_of(f)) {
            let labels: Vec<String> = chosen.iter().map(|t| t.label().to_string()).collect();
            if labels.len() > 1 {
                self.defaults.picked.insert(family.label().to_string(), labels);
            } else {
                self.defaults.picked.remove(family.label());
            }
        }
        self.defaults.save();
        cx.notify();
    }

    /// Every file in the list that can become `target`: a plain Convert takes them all at once,
    /// as one slice of rustyfiles' convert ring does for the selection.
    fn batch_for(&self, target: Target) -> Vec<PathBuf> {
        self.files
            .iter()
            .filter(|f| convert::targets_for(std::slice::from_ref(*f)).contains(&target))
            .cloned()
            .collect()
    }

    fn convert_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let targets = self.effective_targets();
        if targets.is_empty() {
            return;
        }
        // every picked format for every file that can take it: one pass writes them all
        let mut jobs: Vec<(PathBuf, Target)> = Vec::new();
        for target in targets {
            for file in self.batch_for(target) {
                jobs.push((file, target));
            }
        }
        if jobs.is_empty() {
            return;
        }
        self.start_convert(jobs, window, cx);
    }

    fn start_convert(&mut self, jobs: Vec<(PathBuf, Target)>, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || jobs.is_empty() {
            return;
        }
        self.busy = true;
        self.error = None;
        self.note = None;
        self.results.clear();
        self.queue = jobs
            .iter()
            .map(|(file, target)| Job { file: file.clone(), target: *target, state: JobState::Queued })
            .collect();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.batch_started = Some(Instant::now());
        self.view_seq = self.view_seq.wrapping_add(1);
        cx.notify();
        let options = self.options;
        let place = self.place.clone();
        let overwrite = self.overwrite;
        let roots = self.roots.clone();
        let queue = self.files.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (tx, rx) = std::sync::mpsc::channel::<BatchEvent>();
            let work = cx.background_executor().spawn(async move { run_batch(&jobs, &options, &place, overwrite, &roots, &queue, &cancel, &tx) });
            // the worker reports as it goes; the window reads its mail ten times a second
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let mut events = Vec::new();
                let mut finished = false;
                let mut closed = false;
                while let Ok(ev) = rx.try_recv() {
                    finished |= matches!(ev, BatchEvent::Finished);
                    events.push(ev);
                }
                if let Err(std::sync::mpsc::TryRecvError::Disconnected) = rx.try_recv() {
                    closed = true;
                }
                if !events.is_empty()
                    && this
                        .update_in(cx, |this, _, cx| {
                            this.apply_events(events);
                            cx.notify();
                        })
                        .is_err()
                {
                    return;
                }
                if finished || closed {
                    break;
                }
            }
            let outcome = work.await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.finish_batch(outcome, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts the events the worker sent since the last look into the queue.
    fn apply_events(&mut self, events: Vec<BatchEvent>) {
        for ev in events {
            match ev {
                BatchEvent::Started(file, target) => self.set_job(&file, target, JobState::Running(0.0)),
                BatchEvent::Progress(file, target, p) => {
                    if let Some(job) = self.queue.iter_mut().find(|j| j.file == file && j.target == target) {
                        if matches!(job.state, JobState::Running(_) | JobState::Queued) {
                            job.state = JobState::Running(p);
                        }
                    }
                }
                BatchEvent::Done { file, target, bytes_in, bytes_out, outs } => {
                    if let Some(first) = outs.first() {
                        self.last_out = Some(first.clone());
                    }
                    // (the watcher must recognise these as ours wherever they landed)
                    for p in &outs {
                        self.made.insert(watch::key(p));
                    }
                    self.set_job(&file, target, JobState::Done { bytes_in, bytes_out });
                }
                BatchEvent::Failed(file, target, why) => self.set_job(&file, target, JobState::Failed(why)),
                BatchEvent::Stopped(file, target) => self.set_job(&file, target, JobState::Stopped),
                BatchEvent::Finished => {}
            }
        }
    }

    fn set_job(&mut self, file: &Path, target: Target, state: JobState) {
        if let Some(job) = self.queue.iter_mut().find(|j| j.file == file && j.target == target) {
            job.state = state;
        }
    }

    /// The batch is over: what was never begun or cut short reads Stopped, and the lines land.
    /// When notifications are on and the batch took a while, a toast says how it went. A
    /// finished conversion answers with the accent ring, the same pulse a drop gives.
    fn finish_batch(&mut self, outcome: (Vec<String>, Vec<String>), cx: &mut Context<Self>) {
        let (made, failed) = outcome;
        let ran = self.batch_started.map(|t| t.elapsed()).unwrap_or_default();
        self.busy = false;
        self.cancel = None;
        self.batch_started = None;
        for job in &mut self.queue {
            if matches!(job.state, JobState::Queued | JobState::Running(_)) {
                job.state = JobState::Stopped;
            }
        }
        let total = self.queue.len();
        let stopped = self.queue.iter().filter(|j| matches!(j.state, JobState::Stopped)).count();
        if stopped > 0 {
            self.note = Some(if stopped == 1 {
                format!("Stopped, 1 of {total} not finished.")
            } else {
                format!("Stopped, {stopped} of {total} not finished.")
            });
        }
        self.results = made;
        if self.settings.notify && ran >= notify::LONG {
            let done = self.queue.iter().filter(|j| matches!(j.state, JobState::Done { .. })).count();
            let body = match failed.len() {
                0 if done == 1 => "1 file converted.".to_string(),
                0 => format!("{done} files converted."),
                n if done == 0 => format!("Nothing converted, {n} failed."),
                n => format!("{done} converted, {n} failed."),
            };
            notify::toast("RustyConverter", &body);
        }
        if !failed.is_empty() {
            self.error = Some(failed.join("\n"));
        }
        if !self.results.is_empty() {
            self.pulse_ring(cx);
        }
    }

    /// The Cancel press: the running batch stops between jobs and inside a job between blocks.
    fn cancel_batch(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = &self.cancel {
            flag.store(true, Ordering::Relaxed);
            cx.notify();
        }
    }

    /// Retries the jobs of `file` that failed, and only those.
    fn retry_file(&mut self, file: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let jobs: Vec<(PathBuf, Target)> = self
            .queue
            .iter()
            .filter(|j| j.file == file && matches!(j.state, JobState::Failed(_)))
            .map(|j| (j.file.clone(), j.target))
            .collect();
        if jobs.is_empty() {
            return;
        }
        self.start_convert(jobs, window, cx);
    }

    /// How far the whole batch is, 0..=1: a queued job counts as nothing, a finished one as all.
    fn batch_fraction(&self) -> f32 {
        if self.queue.is_empty() {
            return 0.0;
        }
        let sum: f32 = self
            .queue
            .iter()
            .map(|j| match j.state {
                JobState::Queued => 0.0,
                JobState::Running(p) => p.clamp(0.0, 1.0),
                JobState::Done { .. } | JobState::Failed(_) | JobState::Stopped => 1.0,
            })
            .sum();
        sum / self.queue.len() as f32
    }

    // ------------------------------------------------------------------ the parts ----

    /// Whether the pointer is held down on the control with this key.
    fn is_down(&self, key: &str) -> bool {
        self.pressed.as_deref() == Some(key)
    }

    /// A control went down under the pointer: it sinks until the pointer lifts.
    fn hold(&mut self, key: SharedString, cx: &mut Context<Self>) {
        if self.pressed.as_ref() != Some(&key) {
            self.pressed = Some(key);
            cx.notify();
        }
    }

    /// The pointer lifted, on the control or off it: the press settles back.
    fn let_go(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.pressed.as_deref() == Some(key) {
            self.pressed = None;
            cx.notify();
        }
    }

    /// One clickable button, drawn like rustyfiles' own. It answers on the way down and
    /// settles back on the way up.
    #[allow(clippy::too_many_arguments)]
    fn button(
        &self,
        id: &'static str,
        label: &str,
        primary: bool,
        enabled: bool,
        z: f32,
        p: Palette,
        cx: &mut Context<Self>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let key: SharedString = id.into();
        let down = self.is_down(&key);
        let (fg, bg) = if primary { (p.accent_text, p.accent) } else { (p.text, p.hover) };
        let base = div()
            .id(ElementId::Name(id.into()))
            .h(px(layout::BUTTON_H * z))
            .px(px(11.0 * z))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0 * z))
            .rounded(px(8.0))
            .border_1()
            .border_color(if primary { p.accent } else { p.border_strong })
            .bg(bg)
            .text_color(fg)
            .text_size(px(12.5 * z))
            .whitespace_nowrap()
            .cursor_pointer()
            .when(enabled, move |d| d.hover(move |s| s.bg(if primary { p.accent_hot() } else { p.pressed })));
        let base = if enabled {
            let down_key = key.clone();
            let up_key = key.clone();
            let out_key = key.clone();
            base.tab_index(0)
                .focus_visible(move |s| s.border_color(p.accent))
                .on_click(on_click)
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| this.hold(down_key.clone(), cx)))
                .on_mouse_up(MouseButton::Left, cx.listener(move |this, _: &MouseUpEvent, _, cx| this.let_go(&up_key, cx)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(move |this, _: &MouseUpEvent, _, cx| this.let_go(&out_key, cx)))
        } else {
            base.opacity(0.45)
        };
        press_fx(base.child(label.to_string()), &key, down, z)
    }

    /// The big action on the action bar: what the window will do, and how to do it from the
    /// keyboard. While it works the label stays on the accent and a band of light runs across
    /// the face; a press then cancels the batch. The press sinks and settles like every other
    /// control, and a hover lifts the accent a touch.
    #[allow(clippy::too_many_arguments)]
    fn go_button(
        &self,
        label: &str,
        hint: &str,
        enabled: bool,
        busy: bool,
        z: f32,
        p: Palette,
        cx: &mut Context<Self>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let key: SharedString = "rc-go".into();
        let down = self.is_down(&key);
        let quiet = !enabled;
        let base = h_flex()
            .id(ElementId::Name("rc-go".into()))
            .relative()
            .overflow_hidden()
            .h(px(layout::GO_H * z))
            .px(px(15.0 * z))
            .items_center()
            .gap(px(8.0 * z))
            .rounded(px(9.0))
            .bg(p.accent)
            .text_color(p.accent_text)
            .text_size(px(13.0 * z))
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .when(!quiet && !busy, move |d| d.hover(move |s| s.bg(p.accent_hot())))
            .child(
                div()
                    .with_animation(
                        ElementId::Name(format!("rc-go-face-{label}").into()),
                        Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                        move |el, t| el.opacity(t).mt(px(1.5 * (1.0 - t))),
                    )
                    .child(label.to_string()),
            )
            .when(busy, |d| {
                let ink = p.accent_text;
                let clear = Hsla { a: 0.0, ..ink };
                d.child(
                    div()
                        .absolute()
                        .top(px(0.0))
                        .left(px(0.0))
                        .h_full()
                        .w(relative(0.45))
                        .bg(linear_gradient(90., linear_color_stop(clear, 0.0), linear_color_stop(Hsla { a: 0.42, ..ink }, 1.0)))
                        .with_animation(
                            ElementId::Name("rc-go-sheen".into()),
                            Animation::new(Duration::from_millis(950)).repeat(),
                            move |el, d| el.ml(relative(d * 1.45 - 0.45)),
                        ),
                )
            })
            .when(!hint.is_empty(), |d| {
                d.child(
                    div()
                        .px(px(5.0 * z))
                        .py(px(1.0 * z))
                        .rounded(px(4.0))
                        .bg(rgba(0x00000038))
                        .text_size(px(9.5 * z))
                        .font_weight(FontWeight::NORMAL)
                        .child(hint.to_string()),
                )
            });
        let base = if enabled || busy {
            let down_key = key.clone();
            let up_key = key.clone();
            let out_key = key.clone();
            base.cursor_pointer()
                .tab_index(0)
                .focus_visible(move |s| s.border_1().border_color(p.text))
                .on_click(on_click)
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| this.hold(down_key.clone(), cx)))
                .on_mouse_up(MouseButton::Left, cx.listener(move |this, _: &MouseUpEvent, _, cx| this.let_go(&up_key, cx)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(move |this, _: &MouseUpEvent, _, cx| this.let_go(&out_key, cx)))
        } else {
            base.opacity(0.4)
        };
        press_fx(base, &key, down, z)
    }

    /// A small pill: one format the picked file can become, or one choice of an option. An
    /// unpicked pill brightens a step under the pointer; every pill sinks while pressed.
    #[allow(clippy::too_many_arguments)]
    fn chip(
        &self,
        id: String,
        label: &str,
        picked: bool,
        enabled: bool,
        z: f32,
        p: Palette,
        cx: &mut Context<Self>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let key: SharedString = id.clone().into();
        let down = self.is_down(&key);
        let base = div()
            .id(ElementId::Name(id.into()))
            .h(px(layout::CHIP_H * z))
            .px(px(10.0 * z))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.0))
            .border_1()
            .border_color(if picked { p.accent } else { p.border_strong })
            .bg(if picked { p.selection } else { p.hover })
            .text_size(px(12.0 * z))
            .text_color(p.text)
            .whitespace_nowrap()
            .tab_index(0)
            .focus_visible(move |s| s.border_color(p.accent))
            .cursor_pointer()
            .when(!picked && enabled, move |d| d.hover(move |s| s.bg(p.pressed)));
        let base = if enabled {
            let down_key = key.clone();
            let up_key = key.clone();
            let out_key = key.clone();
            base.on_click(on_click)
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| this.hold(down_key.clone(), cx)))
                .on_mouse_up(MouseButton::Left, cx.listener(move |this, _: &MouseUpEvent, _, cx| this.let_go(&up_key, cx)))
                .on_mouse_up_out(MouseButton::Left, cx.listener(move |this, _: &MouseUpEvent, _, cx| this.let_go(&out_key, cx)))
        } else {
            base.opacity(0.45)
        };
        press_fx(base.child(label.to_string()), &key, down, z)
    }

    /// The presets kept for the picked file's family as a chip row, with Save last. The family
    /// the options do nothing for gets no row.
    fn preset_row(&self, family: Family, z: f32, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !matches!(family, Family::Pictures | Family::Sound | Family::Video | Family::Pdf) {
            return None;
        }
        let fam = family.label().to_string();
        let mut chips: Vec<AnyElement> = Vec::new();
        for pre in self.settings.presets.iter().filter(|x| x.family == fam) {
            let apply = pre.clone();
            chips.push(self.chip(format!("rc-preset-{}", pre.name), &pre.name, false, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.apply_preset(&apply, cx);
            })));
        }
        let save_label = format!("Save {}", fam.to_lowercase());
        let fam_for_save = fam.clone();
        chips.push(self.chip("rc-preset-save".to_string(), &save_label, false, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.save_preset(&fam_for_save, cx);
        })));
        Some(option_group("Presets", chips, z, p))
    }

    /// Saves the options in force as the next preset for this family.
    fn save_preset(&mut self, family: &str, cx: &mut Context<Self>) {
        let o = &self.options;
        let mut pre = settings::Preset {
            name: String::new(),
            family: family.to_string(),
            quality: None,
            largest: None,
            bitrate_kbps: None,
            video_quality: None,
            video_size: None,
            metadata: None,
            all_pages: None,
        };
        match family {
            "Pictures" => {
                pre.quality = Some(o.picture.quality);
                pre.largest = o.picture.max_side;
                pre.metadata = Some(match o.picture.metadata {
                    Metadata::Remove => "strip",
                    Metadata::KeepWithoutLocation => "noplace",
                    Metadata::Keep => "keep",
                }.to_string());
            }
            "Sound" => pre.bitrate_kbps = Some(o.audio.bitrate_kbps),
            "Video" => {
                pre.bitrate_kbps = Some(o.audio.bitrate_kbps);
                pre.video_quality = Some(defaults::video_index(o.video.quality));
                pre.video_size = o.video.short_side;
            }
            "PDF" => pre.all_pages = Some(o.pdf.all_pages),
            _ => return,
        }
        let n = 1 + self.settings.presets.iter().filter(|x| x.family == family).count();
        pre.name = format!("{family} {n}");
        self.settings.presets.push(pre);
        self.settings.save();
        cx.notify();
    }

    /// Puts a preset's options back and keeps them like any other choice.
    fn apply_preset(&mut self, pre: &settings::Preset, cx: &mut Context<Self>) {
        if let Some(q) = pre.quality {
            self.options.picture.quality = q;
        }
        if pre.family == "Pictures" {
            self.options.picture.max_side = pre.largest;
            self.options.picture.metadata = match pre.metadata.as_deref() {
                Some("noplace") => Metadata::KeepWithoutLocation,
                Some("keep") => Metadata::Keep,
                _ => Metadata::Remove,
            };
        }
        if let Some(kbps) = pre.bitrate_kbps {
            self.options.audio.bitrate_kbps = kbps;
        }
        if let Some(q) = pre.video_quality {
            self.options.video.quality = defaults::video_of(q);
        }
        if pre.family == "Video" {
            self.options.video.short_side = pre.video_size;
        }
        if let Some(all) = pre.all_pages {
            self.options.pdf.all_pages = all;
        }
        self.keep_choice(cx);
    }

    /// The options that matter for the picked file's family.
    fn options_panel(&self, family: Family, z: f32, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut groups: Vec<AnyElement> = Vec::new();
        groups.extend(self.preset_row(family, z, p, cx));
        if family == Family::Pictures {
            let current = self.options.picture.quality;
            let chips = [75u8, 85, 90, 95, 100]
                .iter()
                .map(|&q| {
                    self.chip(format!("rc-quality-{q}"), &q.to_string(), current == q, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.picture.quality = q;
                        this.keep_choice(cx);
                    }))
                })
                .collect();
            groups.push(option_group("Quality", chips, z, p));
            let current = self.options.picture.max_side;
            let sizes: [(Option<u32>, &str); 5] = [(None, "Original"), (Some(1280), "1280"), (Some(1920), "1920"), (Some(2560), "2560"), (Some(3840), "3840")];
            let chips = sizes
                .iter()
                .map(|&(side, label)| {
                    self.chip(format!("rc-side-{}", side.unwrap_or(0)), label, current == side, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.picture.max_side = side;
                        this.keep_choice(cx);
                    }))
                })
                .collect();
            groups.push(option_group("Largest side", chips, z, p));
            let current = self.options.picture.metadata;
            let modes: [(Metadata, &str, &str); 3] = [
                (Metadata::Remove, "rc-exif-strip", "Strip"),
                (Metadata::KeepWithoutLocation, "rc-exif-noplace", "No place"),
                (Metadata::Keep, "rc-exif-keep", "Keep"),
            ];
            let chips = modes
                .iter()
                .map(|&(mode, id, label)| {
                    self.chip(id.to_string(), label, current == mode, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.picture.metadata = mode;
                        this.keep_choice(cx);
                    }))
                })
                .collect();
            groups.push(option_group("Metadata (camera notes)", chips, z, p));
        }
        if family == Family::Pdf {
            let current = self.options.pdf.all_pages;
            let pages: [(bool, &str, &str); 2] = [(false, "rc-pdfpage-first", "First page"), (true, "rc-pdfpage-all", "All pages")];
            let chips = pages
                .iter()
                .map(|&(all, id, label)| {
                    self.chip(id.to_string(), label, current == all, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.pdf.all_pages = all;
                        this.keep_choice(cx);
                    }))
                })
                .collect();
            groups.push(option_group("Page", chips, z, p));
        }
        if family == Family::Sound || family == Family::Video {
            let current = self.options.audio.bitrate_kbps;
            let chips = [128u32, 192, 256, 320]
                .iter()
                .map(|&kbps| {
                    self.chip(format!("rc-bitrate-{kbps}"), &format!("{kbps} kbps"), current == kbps, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.audio.bitrate_kbps = kbps;
                        this.keep_choice(cx);
                    }))
                })
                .collect();
            groups.push(option_group("Bitrate for MP3 and M4A", chips, z, p));
        }
        if family == Family::Video {
            let current = self.options.video.quality;
            let qualities = [(rf_convert::VideoQuality::Low, "Low"), (rf_convert::VideoQuality::Medium, "Medium"), (rf_convert::VideoQuality::High, "High")];
            let chips = qualities
                .iter()
                .enumerate()
                .map(|(i, &(q, label))| {
                    self.chip(format!("rc-vquality-{i}"), label, current == q, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.video.quality = q;
                        this.keep_choice(cx);
                    }))
                })
                .collect();
            groups.push(option_group("Video quality", chips, z, p));
            let current = self.options.video.short_side;
            let sides: [(Option<u32>, &str); 4] = [(None, "Original"), (Some(1080), "1080p"), (Some(720), "720p"), (Some(480), "480p")];
            let chips = sides
                .iter()
                .map(|&(side, label)| {
                    self.chip(format!("rc-vside-{}", side.unwrap_or(0)), label, current == side, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.video.short_side = side;
                        this.keep_choice(cx);
                    }))
                })
                .collect();
            groups.push(option_group("Video resolution", chips, z, p));
        }
        if family == Family::Tables {
            let semicolon = self.options.table.semicolon;
            let chips = [(false, "Comma"), (true, "Semicolon")]
                .iter()
                .map(|&(semi, label)| {
                    self.chip(format!("rc-csv-{semi}"), label, semicolon == semi, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.table.semicolon = semi;
                        this.keep_choice(cx);
                    }))
                })
                .collect();
            groups.push(option_group("CSV separator", chips, z, p));
            let compact = self.options.table.compact_json;
            let chips = [(false, "Indented"), (true, "One line")]
                .iter()
                .map(|&(one, label)| {
                    self.chip(format!("rc-json-{one}"), label, compact == one, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.table.compact_json = one;
                        this.keep_choice(cx);
                    }))
                })
                .collect();
            groups.push(option_group("JSON", chips, z, p));
        }
        groups
    }

    /// One row of the list at the left: thumbnail (or glyph), name, folder. Folds away when the
    /// file is being taken out.
    fn list_row(&self, i: usize, file: &Path, is_leaving: bool, z: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| file.display().to_string());
        let key = name.clone();
        let folder = file.parent().map(|d| d.display().to_string()).unwrap_or_default();
        let active = self.selected == Some(i) && !is_leaving;
        let on_click = cx.listener(move |this, _: &ClickEvent, _, cx| this.select(i, cx));
        // the press picks the row the moment it goes down, the way a selection answers a hand
        let on_press = cx.listener(move |this, _: &MouseDownEvent, _, cx| this.select(i, cx));
        // where this file stands in the queue: its jobs, how far they got and how it ended
        let mine: Vec<&Job> = self.queue.iter().filter(|j| j.file == file).collect();
        let failed = mine.iter().any(|j| matches!(j.state, JobState::Failed(_)));
        let working = self.busy && !mine.is_empty() && !failed;
        let frac = if mine.is_empty() {
            0.0
        } else {
            mine.iter()
                .map(|j| match j.state {
                    JobState::Queued => 0.0,
                    JobState::Running(p) => p.clamp(0.0, 1.0),
                    _ => 1.0,
                })
                .sum::<f32>()
                / mine.len() as f32
        };
        let started = mine.iter().any(|j| matches!(j.state, JobState::Running(_) | JobState::Done { .. }));
        let (second, second_color): (String, Hsla) = if failed {
            ("Failed".to_string(), p.danger)
        } else if working {
            if started {
                (format!("{}%", (frac * 100.0).round() as u32), p.text_secondary)
            } else {
                ("Queued".to_string(), p.text_tertiary)
            }
        } else if let Some(delta) = delta_label(&mine) {
            (delta, p.text_secondary)
        } else if mine.iter().any(|j| matches!(j.state, JobState::Stopped)) {
            ("Stopped".to_string(), p.text_tertiary)
        } else {
            (folder, p.text_tertiary)
        };
        let thumb: AnyElement = match self.thumbs.get(file) {
            Some(t) => div()
                .flex_shrink_0()
                .w(px(layout::THUMB_PX * z))
                .h(px(layout::THUMB_PX * z))
                .rounded(px(8.0))
                .overflow_hidden()
                .bg(p.card_bg)
                .child(img(t.clone()).size_full().object_fit(ObjectFit::Cover))
                .into_any_element(),
            None => glyph(file, false, z),
        };
        let row = h_flex()
            .id(ElementId::Name(format!("rc-file-{i}").into()))
            .relative()
            .w_full()
            .h(px(layout::ROW_H * z))
            .flex_shrink_0()
            .items_center()
            .gap(px(8.0 * z))
            .px(px(6.0 * z))
            .rounded(px(9.0))
            .border_1()
            .border_color(if active { p.selection_border } else { Hsla { a: 0.0, ..p.border } })
            .bg(if active { p.selection } else { Hsla { a: 0.0, ..p.hover } })
            .when(!active, move |d| d.hover(move |s| s.bg(p.hover)))
            .cursor_pointer()
            .tab_index(0)
            .focus_visible(move |s| s.border_color(p.accent))
            .on_click(on_click)
            .on_mouse_down(MouseButton::Left, on_press)
            .child(thumb)
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.0))
                    .gap(px(1.0 * z))
                    .child(div().text_size(px(12.5 * z)).text_color(p.text).whitespace_nowrap().overflow_hidden().text_ellipsis().child(key.clone()))
                    .child(div().text_size(px(10.0 * z)).text_color(second_color).whitespace_nowrap().overflow_hidden().text_ellipsis().child(second)),
            )
            .children(if failed {
                let retry_path = file.to_path_buf();
                let on_retry = cx.listener(move |this, _: &ClickEvent, window, cx| this.retry_file(&retry_path, window, cx));
                Some(
                    div()
                        .id(ElementId::Name(format!("rc-retry-{i}").into()))
                        .px(px(7.0 * z))
                        .py(px(3.0 * z))
                        .rounded(px(6.0))
                        .text_size(px(10.5 * z))
                        .text_color(p.accent)
                        .cursor_pointer()
                        .tab_index(0)
                        .focus_visible(move |s| s.border_1().border_color(p.accent))
                        .hover(move |s| s.bg(p.hover))
                        .active(move |s| s.bg(p.pressed))
                        .on_click(on_retry)
                        .child("Retry")
                        .into_any_element(),
                )
            } else if self.busy && active {
                Some(
                    div()
                        .w(px(8.0 * z))
                        .h(px(8.0 * z))
                        .rounded_full()
                        .bg(p.accent)
                        .with_animation(
                            "rc-busy-dot",
                            Animation::new(Duration::from_millis(800)).repeat(),
                            move |el, t| el.opacity(0.35 + 0.65 * (0.5 - 0.5 * (t * std::f32::consts::TAU).cos())),
                        )
                        .into_any_element(),
                )
            } else if active {
                let on_remove = cx.listener(move |this, _: &ClickEvent, _, cx| this.remove_file(i, cx));
                Some(
                    div()
                        .id(ElementId::Name(format!("rc-remove-{i}").into()))
                        .w(px(22.0 * z))
                        .h(px(22.0 * z))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.0))
                        .text_size(px(13.0 * z))
                        .text_color(p.text_secondary)
                        .cursor_pointer()
                        .tab_index(0)
                        .focus_visible(move |s| s.border_color(p.accent))
                        .hover(move |s| s.bg(p.hover).text_color(p.danger))
                        .active(move |s| s.bg(p.pressed).text_color(p.danger))
                        .on_click(on_remove)
                        .child("×")
                        .into_any_element(),
                )
            } else {
                None
            })
            .when(working, |d| {
                // the row being converted carries a bar along its foot: filled as far as it got,
                // or the scan light while there is no number yet
                let line = if started && frac > 0.0 { progress_bar(p, z, frac) } else { sweep_line(p, z) };
                d.child(div().absolute().bottom(px(0.0)).left(px(4.0 * z)).right(px(4.0 * z)).child(line))
            });

        if is_leaving {
            // fold the row away: height and opacity drop together, the content clips
            div()
                .w_full()
                .overflow_hidden()
                .with_animation(
                    ElementId::Name(format!("rc-out-{name}").into()),
                    Animation::new(Duration::from_millis(layout::OUT_MS)).with_easing(ease_in_out),
                    move |el, t| el.h(px(layout::ROW_H * z * (1.0 - t))).opacity(1.0 - t),
                )
                .child(row)
                .into_any_element()
        } else {
            // a row that has just arrived slides and fades in on its own key, with a wash of
            // accent that dies away behind it
            let a = p.accent;
            div()
                .w_full()
                .rounded(px(9.0))
                .with_animation(
                    ElementId::Name(format!("rc-in-{key}").into()),
                    Animation::new(Duration::from_millis(layout::ROW_MS)).with_easing(ease_out_quint()),
                    move |el, t| el.opacity(t).mt(px((1.0 - t) * 6.0)).bg(Hsla { a: 0.30 * (1.0 - t), ..a }),
                )
                .child(row)
                .into_any_element()
        }
    }

    /// The list at the left: shown once there are two files or more, sliding in when it appears.
    fn list_column(&self, z: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let rows: Vec<AnyElement> = self
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| self.list_row(i, f, self.leaving.as_ref() == Some(f), z, p, cx))
            .collect();
        let on_add = cx.listener(|this, _: &ClickEvent, _w, cx| this.add_files(cx));
        let on_clear = cx.listener(|this, _: &ClickEvent, _w, cx| this.clear_files(cx));
        let count = format!("Files ({})", self.files.len());

        let column = v_flex()
            .w(px(layout::LIST_W * z))
            .h_full()
            .flex_shrink_0()
            .gap(px(4.0 * z))
            .rounded(px(layout::RADIUS))
            .border_1()
            .border_color(p.border)
            .bg(p.card_bg)
            .p(px(6.0 * z))
            .drag_over::<ExternalPaths>(move |st, _, _, _| st.border_color(p.accent))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.add_paths(paths.paths().to_vec(), cx)))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(6.0 * z))
                    .px(px(4.0 * z))
                    .child(div().text_size(px(12.0 * z)).text_color(p.text_secondary).child(count))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id(ElementId::Name("rc-clear".into()))
                            .px(px(6.0 * z))
                            .py(px(2.0 * z))
                            .rounded(px(6.0))
                            .text_size(px(11.0 * z))
                            .text_color(p.text_secondary)
                            .cursor_pointer()
                            .tab_index(0)
                            .focus_visible(move |s| s.border_color(p.accent))
                            .hover(move |s| s.bg(p.hover).text_color(p.text))
                            .active(move |s| s.bg(p.pressed).text_color(p.text))
                            .on_click(on_clear)
                            .child("Clear"),
                    )
                    .child(self.button("rc-add", "+ Add", true, !self.busy, z, p, cx, on_add)),
            )
            .child(v_flex().id("rc-files").flex_1().min_h(px(0.0)).gap(px(2.0 * z)).overflow_y_scroll().children(rows));

        // the whole column eases in from the left when the second file arrives
        div()
            .h_full()
            .overflow_hidden()
            .with_animation(
                ElementId::Name("rc-list-in".into()),
                Animation::new(Duration::from_millis(layout::LIST_MS)).with_easing(ease_out_quint()),
                move |el, t| el.w(px(layout::LIST_W * z * t)).opacity(t),
            )
            .child(column)
            .into_any_element()
    }

    /// The preview card: the picked file's picture big, its name and size on a pill. A card of
    /// its own, never the same box as the options.
    fn preview_card(&self, z: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.selected.and_then(|i| self.files.get(i)).cloned();
        let Some(file) = selected else {
            return self.empty_card(z, p, cx);
        };
        let size = std::fs::metadata(&file).map(|m| fmt_bytes(m.len())).unwrap_or_default();
        let pill = if size.is_empty() { ext_label(&file) } else { format!("{} · {}", ext_label(&file), size) };

        let inner: AnyElement = match (&self.preview, Some(&file)) {
            (Some((path, picture)), Some(cur)) if path == cur => img(picture.clone()).size_full().object_fit(ObjectFit::Contain).into_any_element(),
            _ => v_flex().size_full().items_center().justify_center().child(glyph(&file, true, z)).into_any_element(),
        };

        // what the last run made, in the corner of the preview like a small notice
        let toast: Option<AnyElement> = if self.results.is_empty() {
            None
        } else {
            let first = self.results[0].clone();
            let more = self.results.len().saturating_sub(1);
            let on_open = cx.listener(move |this, _: &ClickEvent, _, _cx| {
                // the file the last run wrote (an output folder may be somewhere else entirely)
                if let Some(out) = this.last_out.clone().filter(|p| p.exists()) {
                    reveal(&out);
                } else if let Some(i) = this.selected {
                    if let Some(f) = this.files.get(i) {
                        reveal(f);
                    }
                }
            });
            Some(
                h_flex()
                    .absolute()
                    .right(px(12.0 * z))
                    .top(px(12.0 * z))
                    .items_center()
                    .gap(px(8.0 * z))
                    .px(px(10.0 * z))
                    .py(px(6.0 * z))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(p.border_strong)
                    .bg(p.card_bg)
                    .child(
                        div()
                            .w(px(17.0 * z))
                            .h(px(17.0 * z))
                            .rounded_full()
                            .bg(p.accent)
                            .text_color(p.accent_text)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.0 * z))
                            .font_weight(FontWeight::BOLD)
                            .child("✓")
                            // the tick lands with a small overshoot
                            .with_animation(
                                ElementId::Name(format!("rc-check-{}", self.view_seq).into()),
                                Animation::new(Duration::from_millis(320)),
                                move |el, t| {
                                    let t = t.clamp(0.0, 1.0);
                                    let pop = ease_out_back(t);
                                    el.size(px(17.0 * z * (0.6 + 0.4 * pop))).opacity(t.min(1.0))
                                },
                            ),
                    )
                    .child(div().text_size(px(11.5 * z)).text_color(p.text).child(if more > 0 { format!("{first} and {more} more") } else { first.clone() }))
                    .child(
                        div()
                            .id(ElementId::Name("rc-open-folder".into()))
                            .text_size(px(11.5 * z))
                            .text_color(p.accent)
                            .cursor_pointer()
                            .tab_index(0)
                            .focus_visible(move |s| s.border_color(p.accent))
                            .hover(move |s| s.bg(p.hover))
                            .active(move |s| s.bg(p.pressed))
                            .on_click(on_open)
                            .child("Open folder"),
                    )
                    .with_animation(
                        ElementId::Name(format!("rc-toast-{}", self.view_seq).into()),
                        Animation::new(Duration::from_millis(layout::FADE_MS + 40)).with_easing(ease_out_quint()),
                        move |el, t| el.opacity(t).mt(px(8.0 * (1.0 - t))),
                    )
                    .into_any_element(),
            )
        };

        let key = format!("rc-preview-{}", self.view_seq);
        let picture_area = div()
            .w_full()
            .h_full()
            .rounded(px(8.0))
            .overflow_hidden()
            .bg(p.content_bg)
            .flex()
            .items_center()
            .justify_center()
            .with_animation(
                ElementId::Name(key.into()),
                Animation::new(Duration::from_millis(layout::FADE_MS + 20)).with_easing(ease_out_quint()),
                move |el, t| el.opacity(t).mt(px(3.0 * (1.0 - t))),
            )
            .child(inner);
        div()
            .relative()
            .flex_1()
            .w_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .rounded(px(layout::RADIUS))
            .border_1()
            .border_color(p.border)
            .bg(p.card_bg)
            .overflow_hidden()
            .child(
                v_flex()
                    .size_full()
                    .p(px(layout::BODY_PAD * z))
                    .child(picture_area),
            )
            .child(
                div()
                    .absolute()
                    .top(px(14.0 * z))
                    .left(px(14.0 * z))
                    .px(px(8.0 * z))
                    .py(px(2.0 * z))
                    .rounded_full()
                    .bg(rgba(0x00000073))
                    .text_size(px(10.0 * z))
                    .text_color(rgba(0xd7e4e4ff))
                    .child(pill),
            )
            .children(toast)
            .children(self.busy.then(|| {
                // while the batch runs, the scan light sweeps along the foot of the picture
                div().absolute().bottom(px(0.0)).left(px(0.0)).right(px(0.0)).child(sweep_line(p, z)).into_any_element()
            }))
            .into_any_element()
    }

    /// The empty window: the app's own icon, a line, and the way in.
    fn empty_card(&self, z: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let on_add = cx.listener(|this, _: &ClickEvent, _w, cx| this.add_files(cx));
        v_flex()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .items_center()
            .justify_center()
            .gap(px(10.0 * z))
            .rounded(px(layout::RADIUS))
            .border_1()
            .border_color(p.border)
            .bg(p.card_bg)
            .when_some(self.icon.clone(), |d, icon| d.child(img(icon).size(px(layout::ICON_PX * z))))
            .child(div().text_size(px(14.0 * z)).text_color(p.text).child("Drop files here"))
            .child(div().text_size(px(11.5 * z)).text_color(p.text_secondary).child("or pick them from the computer"))
            .child(div().mt(px(4.0 * z)).child(self.button("rc-add-empty", "+ Add files", true, !self.busy, z, p, cx, on_add)))
            .into_any_element()
    }

    /// Where results go and what happens to a file already there: two small chip rows for the
    /// whole window, whatever kind of file is picked. Beside the file is the default and what
    /// rustyfiles does; an output folder mirrors the folders files were dropped as and shows its
    /// path in the row. Choosing a folder opens Windows' own browse dialog.
    fn where_row(&self, z: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let beside_on = self.place == Place::Beside;
        let on_beside = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.place = Place::Beside;
            this.save_settings();
            cx.notify();
        });
        let on_folder = cx.listener(|this, _: &ClickEvent, _, cx| {
            if let Some(dir) = place::pick_folder() {
                this.place = Place::Folder(dir.clone());
                this.settings.remember_out(&dir);
                this.save_settings();
                cx.notify();
            }
        });
        let folder_path: Option<String> = match &self.place {
            Place::Folder(dir) => Some(dir.display().to_string()),
            Place::Beside => None,
        };
        let mut save = h_flex()
            .w_full()
            .min_w(px(0.0))
            .gap(px(4.0 * z))
            .items_center()
            .child(div().text_size(px(10.5 * z)).text_color(p.text_secondary).child("Save"))
            .child(self.chip("rc-place-beside".to_string(), "Beside the file", beside_on, !self.busy, z, p, cx, on_beside))
            .child(self.chip("rc-place-folder".to_string(), "A folder", !beside_on, !self.busy, z, p, cx, on_folder));
        // (the folders used last, one click away instead of a trip through the browse dialog)
        for (i, dir) in self.settings.recent.iter().enumerate() {
            if self.place == Place::Folder(dir.clone()) {
                continue;
            }
            let pick = dir.clone();
            save = save.child(self.chip(
                format!("rc-recent-{i}"),
                &folder_label(dir),
                false,
                !self.busy,
                z,
                p,
                cx,
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.place = Place::Folder(pick.clone());
                    this.save_settings();
                    cx.notify();
                }),
            ));
        }
        let save = save.when_some(folder_path, |d, path| {
            d.child(div().flex_1().min_w(px(0.0)).text_size(px(10.5 * z)).text_color(p.text).whitespace_nowrap().overflow_hidden().text_ellipsis().child(path))
        });

        let mut over_chips = Vec::new();
        for (i, (mode, label)) in [(Overwrite::KeepBoth, "Keep both"), (Overwrite::Replace, "Replace"), (Overwrite::Recycle, "Recycle bin")].into_iter().enumerate() {
            let on = self.overwrite == mode;
            let mode_copy = mode;
            over_chips.push(self.chip(format!("rc-over-{i}"), label, on, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.overwrite = mode_copy;
                this.save_settings();
                cx.notify();
            })));
        }
        let over = h_flex()
            .w_full()
            .gap(px(4.0 * z))
            .items_center()
            .child(div().text_size(px(10.5 * z)).text_color(p.text_secondary).child("If it is there"))
            .children(over_chips);

        v_flex().w_full().pt(px(2.0 * z)).gap(px(4.0 * z)).child(save).child(over).into_any_element()
    }

    /// The options card: the file's name, the formats it can become, the options and the action
    /// bar. A card of its own, separate from the preview.
    fn options_card(&self, z: f32, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let file = self.selected.and_then(|i| self.files.get(i))?;
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| file.display().to_string());
        let family = rc_core::family_of(file);
        let targets = self.targets();
        let chosen = self.effective_targets();

        let plan = if chosen.is_empty() {
            "nothing converts this file".to_string()
        } else {
            format!("→ {}", chosen.iter().map(|t| t.label()).collect::<Vec<_>>().join(", "))
        };
        let name_line = h_flex()
            .w_full()
            .items_baseline()
            .gap(px(8.0 * z))
            .child(div().text_size(px(15.0 * z)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).whitespace_nowrap().overflow_hidden().text_ellipsis().child(name.clone()))
            .child(div().text_size(px(11.5 * z)).text_color(p.text_secondary).whitespace_nowrap().child(plan));

        let chips: Vec<AnyElement> = targets
            .iter()
            .enumerate()
            .map(|(i, target)| {
                let target = *target;
                let is_on = chosen.contains(&target);
                self.chip(format!("rc-chip-{i}"), target.label(), is_on, !self.busy, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_target(target, cx)))
            })
            .collect();

        let mut body: Vec<AnyElement> = vec![name_line.into_any_element()];
        match family {
            Some(f) => {
                if !chips.is_empty() {
                    body.push(div().pt(px(2.0 * z)).text_size(px(10.5 * z)).text_color(p.text_secondary).child("Convert to").into_any_element());
                    body.push(h_flex().w_full().flex_wrap().gap(px(4.0 * z)).children(chips).into_any_element());
                }
                body.extend(self.options_panel(f, z, p, cx));
            }
            None => {
                body.push(div().text_size(px(12.0 * z)).text_color(p.text_secondary).child("Nothing here can be converted yet.").into_any_element());
            }
        }
        body.push(self.where_row(z, p, cx));
        if let Some(err) = self.error.clone() {
            body.push(
                v_flex()
                    .w_full()
                    .gap(px(1.0 * z))
                    .children(err.lines().map(|l| div().text_size(px(11.5 * z)).text_color(p.danger).child(l.to_string())))
                    .into_any_element(),
            );
        }
        if let Some(note) = self.note.clone() {
            body.push(div().w_full().text_size(px(11.5 * z)).text_color(p.text_secondary).child(note).into_any_element());
        }

        // the action bar at the foot of the card: the summary and the one big action. Every
        // picked format goes to every file in the list that can take it, so a batch says how many.
        // While the batch runs the summary is the queue's own count and time left, and the button
        // reads Cancel.
        let outputs: usize = chosen.iter().map(|t| self.batch_for(*t).len()).sum();
        let (summary, go_label): (String, String) = if self.busy {
            let total = self.queue.len().max(1);
            let done = self
                .queue
                .iter()
                .filter(|j| matches!(j.state, JobState::Done { .. } | JobState::Failed(_) | JobState::Stopped))
                .count();
            let frac = self.batch_fraction();
            let pct = (frac * 100.0).round() as u32;
            let eta = match self.batch_started.map(|t| t.elapsed().as_secs_f32()).filter(|_| frac > 0.03) {
                Some(elapsed) => {
                    let left = elapsed * (1.0 - frac) / frac;
                    if left < 1.0 {
                        " · under 1 s left".to_string()
                    } else if left < 90.0 {
                        format!(" · ~{} s left", left.round() as u32)
                    } else {
                        format!(" · ~{} min left", (left / 60.0).ceil() as u32)
                    }
                }
                None => String::new(),
            };
            (format!("{done} of {total} · {pct}%{eta}"), "Cancel".to_string())
        } else {
            match chosen.len() {
                0 => ("Nothing to convert".to_string(), "Convert".to_string()),
                1 if outputs > 1 => (
                    format!("{outputs} files · {name} and {} more", outputs - 1),
                    format!("Convert → {}", chosen[0].label()),
                ),
                1 => (format!("1 file · {name}"), format!("Convert → {}", chosen[0].label())),
                _ => (
                    format!("{outputs} outputs · {}", chosen.iter().map(|t| t.label()).collect::<Vec<_>>().join(" + ")),
                    format!("Convert → {} formats", chosen.len()),
                ),
            }
        };
        let can_go = !self.busy && !chosen.is_empty();
        let on_go = cx.listener(|this, _: &ClickEvent, window, cx| {
            if this.busy {
                this.cancel_batch(cx);
            } else {
                this.convert_selected(window, cx);
            }
        });
        let go_hint = if self.busy { "" } else { "Enter" };
        let foot = h_flex()
            .w_full()
            .h(px(layout::FOOT_H * z))
            .flex_shrink_0()
            .items_center()
            .gap(px(10.0 * z))
            .px(px(layout::CARD_PAD * z))
            .border_t_1()
            .border_color(p.border)
            .child(div().text_size(px(11.5 * z)).text_color(p.text_secondary).whitespace_nowrap().overflow_hidden().text_ellipsis().child(summary))
            .child(div().flex_1())
            .child(self.chip(
                "rc-keys".to_string(),
                "Keys",
                self.keys_sheet,
                !self.busy,
                z,
                p,
                cx,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.keys_sheet = !this.keys_sheet;
                    this.panel = false;
                    cx.notify();
                }),
            ))
            .child(self.chip(
                "rc-settings".to_string(),
                "Settings",
                self.panel,
                !self.busy,
                z,
                p,
                cx,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.panel = !this.panel;
                    cx.notify();
                }),
            ))
            .child(self.go_button(&go_label, go_hint, can_go, self.busy, z, p, cx, on_go));

        let body = v_flex()
            .w_full()
            .gap(px(7.0 * z))
            .px(px(layout::CARD_PAD * z))
            .pt(px(10.0 * z))
            .pb(px(10.0 * z))
            .children(body)
            .with_animation(
                ElementId::Name(format!("rc-opts-{}", self.view_seq).into()),
                Animation::new(Duration::from_millis(layout::FADE_MS)).with_easing(ease_out_quint()),
                move |el, t| el.opacity(t).mt(px(6.0 * (1.0 - t))),
            );

        Some(
            v_flex()
                .w_full()
                .flex_shrink_0()
                .rounded(px(layout::RADIUS))
                .border_1()
                .border_color(p.border)
                .bg(p.card_bg)
                .overflow_hidden()
                .child(body)
                .child(foot)
                .into_any_element(),
        )
    }

    /// The Settings panel: a small card over the window with the four saved choices. Output and
    /// overwrite are the same switches as the Save and If it is there rows in the options card;
    /// the watched folder and notifications live here. A click outside the card closes it.
    fn settings_panel(&self, z: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let close_chip = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.panel = false;
            cx.notify();
        });
        let close_back = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.panel = false;
            cx.notify();
        });
        let swallow = cx.listener(|_, _: &ClickEvent, _, _| {});

        let on_watch_off = cx.listener(|this, _: &ClickEvent, window, cx| {
            this.settings.watch = None;
            this.settings.save();
            this.start_watch(window, cx);
            cx.notify();
        });
        let on_watch_folder = cx.listener(|this, _: &ClickEvent, window, cx| {
            if let Some(dir) = place::pick_folder() {
                this.settings.watch = Some(dir);
                this.settings.save();
                this.start_watch(window, cx);
                cx.notify();
            }
        });
        let watch_path = self.settings.watch.as_ref().map(|d| d.display().to_string());
        let watch_on = watch_path.is_some();
        let watch_row = v_flex()
            .w_full()
            .gap(px(4.0 * z))
            .child(
                h_flex()
                    .gap(px(4.0 * z))
                    .items_center()
                    .child(div().text_size(px(10.5 * z)).text_color(p.text_secondary).child("Watch folder"))
                    .child(self.chip("rc-watch-off".to_string(), "Off", !watch_on, !self.busy, z, p, cx, on_watch_off))
                    .child(self.chip("rc-watch-folder".to_string(), "A folder", watch_on, !self.busy, z, p, cx, on_watch_folder)),
            )
            .when_some(watch_path, |d, path| {
                d.child(div().w_full().text_size(px(10.5 * z)).text_color(p.text).whitespace_nowrap().overflow_hidden().text_ellipsis().child(path))
            })
            .child(div().w_full().text_size(px(10.5 * z)).text_color(p.text_secondary).child("New files that land in the folder join the list and convert as they arrive."));

        let theme_choice = self.settings.theme.clone();
        let preset_list: Vec<settings::Preset> = self.settings.presets.clone();
        let presets_row: Option<AnyElement> = (!preset_list.is_empty()).then(|| {
            let chips: Vec<AnyElement> = preset_list
                .iter()
                .map(|pre| {
                    let name = pre.name.clone();
                    let label = format!("{} x", pre.name);
                    self.chip(format!("rc-unpreset-{}", pre.name), &label, false, true, z, p, cx, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.settings.presets.retain(|x| x.name != name);
                        this.settings.save();
                        cx.notify();
                    }))
                })
                .collect();
            option_group("Saved presets", chips, z, p)
        });
        let theme_row = {
            const THEMES: [(&str, &str); 4] = [("system", "System"), ("light", "Light"), ("dark", "Dark"), ("black", "Black")];
            let chips = THEMES
                .iter()
                .map(|&(id, label)| {
                    let on = match (theme_choice.as_deref(), id) {
                        (None, "system") => true,
                        (Some(t), id) => t == id,
                        _ => false,
                    };
                    let choice: Option<&'static str> = match id {
                        "system" => None,
                        other => Some(if other == "light" {
                            "light"
                        } else if other == "dark" {
                            "dark"
                        } else {
                            "black"
                        }),
                    };
                    self.chip(format!("rc-theme-{id}"), label, on, true, z, p, cx, cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.set_theme(choice, window, cx);
                    }))
                })
                .collect();
            option_group("Theme", chips, z, p)
        };

        let notify_on = self.settings.notify;
        let on_notify_off = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.settings.notify = false;
            this.settings.save();
            cx.notify();
        });
        let on_notify_on = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.settings.notify = true;
            this.settings.save();
            cx.notify();
        });
        let notify_row = v_flex()
            .w_full()
            .gap(px(4.0 * z))
            .child(
                h_flex()
                    .gap(px(4.0 * z))
                    .items_center()
                    .child(div().text_size(px(10.5 * z)).text_color(p.text_secondary).child("Notifications"))
                    .child(self.chip("rc-notify-off".to_string(), "Off", !notify_on, true, z, p, cx, on_notify_off))
                    .child(self.chip("rc-notify-on".to_string(), "On", notify_on, true, z, p, cx, on_notify_on)),
            )
            .child(div().w_full().text_size(px(10.5 * z)).text_color(p.text_secondary).child("A desktop notification when a batch that took a while ends."));

        let card = v_flex()
            .id(ElementId::Name("rc-panel-card".into()))
            .w(px(430.0 * z))
            .rounded(px(layout::RADIUS))
            .border_1()
            .border_color(p.border_strong)
            .bg(p.window_bg)
            .p(px(16.0 * z))
            .gap(px(10.0 * z))
            .on_click(swallow)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.0 * z))
                    .child(div().text_size(px(15.0 * z)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("Settings"))
                    .child(div().flex_1())
                    .child(self.chip("rc-panel-close".to_string(), "Done", false, true, z, p, cx, close_chip)),
            )
            .child(self.where_row(z, p, cx))
            .child(theme_row)
            .children(presets_row)
            .child(watch_row)
            .child(notify_row);

        div()
            .id(ElementId::Name("rc-panel-back".into()))
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .rounded(px(layout::RADIUS + 2.0))
            .bg(rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .on_click(close_back)
            .child(card.with_animation(
                ElementId::Name("rc-panel-card-in".into()),
                Animation::new(Duration::from_millis(layout::SHEET_MS)).with_easing(ease_out_quint()),
                move |el, t| el.opacity(t).mt(px(6.0 * (1.0 - t))),
            ))
            .with_animation(
                ElementId::Name("rc-panel-in".into()),
                Animation::new(Duration::from_millis(layout::FADE_MS)).with_easing(ease_out_quint()),
                move |el, t| el.opacity(t),
            )
            .into_any_element()
    }

    /// The key sheet F1 opens: every shortcut the window answers, as the pair that goes
    /// together (what you press, what it does). A click outside the card, Esc or Done closes it.
    fn key_sheet(&self, z: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        const ROWS: [(&str, &str); 8] = [
            ("Enter", "Convert the selected file"),
            ("Ctrl+O", "Add files"),
            ("Up / Down", "Walk the list"),
            ("Del", "Remove the selected file"),
            ("Ctrl+.", "Cancel the batch"),
            ("Ctrl+,", "Open or close Settings"),
            ("Esc", "Close a panel, or cancel the batch"),
            ("F1", "This sheet"),
        ];
        let close_done = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.keys_sheet = false;
            cx.notify();
        });
        let close_back = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.keys_sheet = false;
            cx.notify();
        });
        let swallow = cx.listener(|_, _: &ClickEvent, _, _| {});
        let rows = ROWS.into_iter().map(|(keys, what)| {
            h_flex()
                .w_full()
                .gap(px(10.0 * z))
                .items_center()
                .child(div().w(px(120.0 * z)).text_size(px(11.5 * z)).font_weight(FontWeight::SEMIBOLD).text_color(p.accent).child(keys))
                .child(div().flex_1().text_size(px(11.5 * z)).text_color(p.text).child(what))
        });
        let card = v_flex()
            .id(ElementId::Name("rc-keys-card".into()))
            .w(px(430.0 * z))
            .rounded(px(layout::RADIUS))
            .border_1()
            .border_color(p.border_strong)
            .bg(p.window_bg)
            .p(px(16.0 * z))
            .gap(px(8.0 * z))
            .on_click(swallow)
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.0 * z))
                    .child(div().text_size(px(15.0 * z)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("Keys"))
                    .child(div().flex_1())
                    .child(self.chip("rc-keys-close".to_string(), "Done", false, true, z, p, cx, close_done)),
            )
            .children(rows);
        div()
            .id(ElementId::Name("rc-keys-back".into()))
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full()
            .rounded(px(layout::RADIUS + 2.0))
            .bg(rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .on_click(close_back)
            .child(card.with_animation(
                ElementId::Name("rc-keys-card-in".into()),
                Animation::new(Duration::from_millis(layout::SHEET_MS)).with_easing(ease_out_quint()),
                move |el, t| el.opacity(t).mt(px(6.0 * (1.0 - t))),
            ))
            .with_animation(
                ElementId::Name("rc-keys-in".into()),
                Animation::new(Duration::from_millis(layout::FADE_MS)).with_easing(ease_out_quint()),
                move |el, t| el.opacity(t),
            )
            .into_any_element()
    }
}

impl Render for Converter {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(self.look.text_px));
        if self.look.glass && !self.glass_started {
            self.glass_started = true;
            self.start_glass(window, cx);
        }
        let p = self.p;
        let z = self.look.text_px / 16.0;

        // the list only expands when there is more than one file (or a row is folding away)
        let show_list = self.files.len() >= 2 || self.leaving.is_some();
        let list_column = show_list.then(|| self.list_column(z, p, cx));

        let preview_card = self.preview_card(z, p, cx);
        let options_card = self.options_card(z, p, cx);

        let right = v_flex()
            .flex_1()
            .h_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .gap(px(layout::BODY_GAP * z))
            .child(preview_card)
            .children(options_card);

        let body = h_flex()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .gap(px(layout::BODY_GAP * z))
            .p(px(layout::BODY_PAD * z))
            .children(list_column)
            .child(right);

        // a drag over the window: the glow says the drop lands here
        let drop_overlay: Option<AnyElement> = self.drag_hot.then(|| {
            div()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full()
                .rounded(px(layout::RADIUS + 2.0))
                .border_2()
                .border_color(p.accent)
                .bg(Hsla { a: 0.07, ..p.accent })
                .flex()
                .items_center()
                .justify_center()
                .with_animation(
                    ElementId::Name(format!("rc-drop-{}", self.drag_seq).into()),
                    Animation::new(Duration::from_millis(layout::FADE_MS)).with_easing(ease_out_quint()),
                    move |el, t| el.opacity(t).border_2().border_color(p.accent).mt(px(0.0)).pb(px((1.0 - t) * 6.0)),
                )
                .child(div().text_size(px(14.0 * z)).font_weight(FontWeight::SEMIBOLD).text_color(p.accent).child("Drop to add files"))
                .into_any_element()
        });
        // a drop has just landed: a ring of accent around the whole window that washes out as
        // the new files settle in
        let land_overlay: Option<AnyElement> = match (self.land, self.drag_hot) {
            (Some(seq), false) => Some(
                div()
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .size_full()
                    .rounded(px(layout::RADIUS + 2.0))
                    .border_2()
                    .border_color(p.accent)
                    .bg(Hsla { a: 0.08, ..p.accent })
                    .with_animation(
                        ElementId::Name(format!("rc-land-{seq}").into()),
                        Animation::new(Duration::from_millis(layout::LAND_MS)).with_easing(ease_out_quint()),
                        move |el, t| el.opacity(1.0 - t.clamp(0.0, 1.0)),
                    )
                    .into_any_element(),
            ),
            _ => None,
        };

        let settings_overlay: Option<AnyElement> = self.panel.then(|| self.settings_panel(z, p, cx));
        let keys_overlay: Option<AnyElement> = self.keys_sheet.then(|| self.key_sheet(z, p, cx));

        let titlebar_bg = self.titlebar_bg();
        let bar_fg = p.text_secondary;
        div()
            .relative()
            .size_full()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.drag_hot = false;
                this.add_paths(paths.paths().to_vec(), cx)
            }))
            .on_action(cx.listener(|this, _: &ConvertSelected, window, cx| this.convert_selected(window, cx)))
            .on_action(cx.listener(|this, _: &AddFiles, _, cx| this.add_files(cx)))
            .on_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &RemoveSelected, _, cx| {
                if let Some(i) = this.selected {
                    this.remove_file(i, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CancelBatch, _, cx| {
                if this.busy {
                    this.cancel_batch(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleSettings, _, cx| {
                this.panel = !this.panel;
                this.keys_sheet = false;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &KeySheet, _, cx| {
                this.keys_sheet = !this.keys_sheet;
                this.panel = false;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Escape, _, cx| {
                if this.panel || this.keys_sheet {
                    this.panel = false;
                    this.keys_sheet = false;
                    cx.notify();
                } else if this.busy {
                    this.cancel_batch(cx);
                }
            }))
            .child(
                v_flex()
                    .id(ElementId::Name("rc-root".into()))
                    .size_full()
                    .bg(p.window_bg)
                    .text_color(p.text)
                    .track_focus(&self.focus)
                    // any fresh click lets go of a press the last one left behind (the button
                    // still under the pointer sets its own again on the run down)
                    .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                        if this.pressed.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_drag_move::<ExternalPaths>(cx.listener(|this, ev: &DragMoveEvent<ExternalPaths>, _window, cx| {
                        let hot = ev.bounds.contains(&ev.event.position);
                        this.note_drag(hot, cx);
                    }))
                    .child(
                        TitleBar::new().bg(titlebar_bg).child(
                            h_flex()
                                .w_full()
                                .h(px(layout::TITLE_H))
                                .items_center()
                                .gap(px(8.0))
                                .px(px(12.0))
                                .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(12.5)).child("RustyConverter"))
                                .child(div().text_color(bar_fg).text_size(px(10.5)).child(rc_core::VERSION))
                                .child(div().flex_1()),
                        ),
                    )
                    .child(body),
            )
            .children(drop_overlay)
            .children(land_overlay)
            .children(settings_overlay)
            .children(keys_overlay)
    }
}

#[cfg(test)]
mod tests {
    // (not `super::*`: the window's glob brings gpui's own `test` macro along with it)
    use super::PreviewPick;

    #[test]
    fn a_hovered_primary_control_lifts_on_a_dark_ground_and_deepens_on_a_light_one() {
        let dark = crate::palette::Palette::dark();
        let light = crate::palette::Palette::light();
        assert!(dark.accent_hot().l > dark.accent.l, "a dark ground lifts the accent on hover");
        assert!(light.accent_hot().l < light.accent.l, "a light ground deepens the accent on hover");
    }

    #[test]
    fn a_preview_decode_lands_only_for_the_pick_it_was_started_on() {
        let mut picks = PreviewPick::default();
        let first = picks.pick();
        let second = picks.pick();
        assert!(!picks.still(first), "a decode for an older row is dropped once another row is picked");
        assert!(picks.still(second));
        assert_eq!(picks.pick(), 3);
    }
}
