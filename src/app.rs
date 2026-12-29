//! The window: the files to convert, the formats they can become, and a click to convert them.
//! Drawn with gpui-kit the way rustyfiles' own windows are, over HyperGlass when the look asks
//! for it.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::{Theme, ThemeMode, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use rc_core::Target;

use crate::glass::{self, Glass, Poll};
use crate::look::{self, Look, Watch};
use crate::palette::Palette;

/// Starts the window with the look it resolved and the files given on the command line (none
/// when rustyfiles opened the add-on by itself).
pub fn run(theme_arg: Option<String>, lang_arg: Option<String>, files: Vec<PathBuf>) {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let build = look::windows_build();
            let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()));
            let look_path = look::resolve_path(std::env::var_os("RUSTYFILES_LOOK").as_deref(), exe_dir.as_deref());
            let resolved = match look_path.as_deref().and_then(look::load) {
                Some(f) => look::resolve(&f, build),
                None => {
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
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(880.), px(660.)), cx))),
                window_min_size: Some(size(px(720.), px(520.))),
                window_background: resolved.material,
                ..TitleBar::window_options()
            };
            let mut titlebar = options.titlebar.take().unwrap_or_default();
            titlebar.title = Some("RustyConverter".into());
            options.titlebar = Some(titlebar);
            let theme_for_view = theme_arg.clone();
            let lang_for_view = lang_arg.clone();
            let initial = resolved.clone();
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| {
                    Converter::new(
                        initial.clone(),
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

/// Converts every file in `files` to `target` off the interface thread. Lines say what was made;
/// files that failed come back as errors rather than stopping the rest.
fn run_batch(files: &[PathBuf], target: Target) -> Result<(Vec<String>, Vec<String>), String> {
    let mut made = Vec::new();
    let mut failed = Vec::new();
    for file in files {
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| file.display().to_string());
        match rc_core::convert_file(file, target) {
            Ok(done) => {
                for p in &done.files {
                    let out = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
                    made.push(format!("{name}  ->  {out}"));
                }
                for note in done.notes {
                    failed.push(format!("{name}: {note}"));
                }
            }
            Err(e) => failed.push(format!("{name}: {e:#}")),
        }
    }
    if made.is_empty() && !failed.is_empty() {
        return Err(failed.join("\n"));
    }
    Ok((made, failed))
}

/// One clickable button, drawn like rustyfiles' own.
fn button(
    id: &'static str,
    label: &str,
    primary: bool,
    enabled: bool,
    z: f32,
    p: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (fg, bg) = if primary { (p.accent_text, p.accent) } else { (p.text, p.hover) };
    let base = div()
        .id(ElementId::Name(id.into()))
        .h(px(32.0 * z))
        .px(px(14.0 * z))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(7.0 * z))
        .rounded(px(8.0))
        .border_1()
        .border_color(if primary { p.accent } else { p.border_strong })
        .bg(bg)
        .text_color(fg)
        .text_size(px(13.0 * z))
        .whitespace_nowrap()
        .cursor_pointer();
    let base = if enabled {
        base.tab_index(0).focus_visible(move |s| s.border_color(p.accent)).on_click(on_click)
    } else {
        base.opacity(0.45)
    };
    base.child(label.to_string()).into_any_element()
}

pub struct Converter {
    focus: FocusHandle,
    look: Look,
    p: Palette,
    look_watch: Watch,
    theme_arg: Option<String>,
    #[allow(dead_code)]
    lang_arg: Option<String>,
    glass: Glass,
    glass_shown: bool,
    glass_started: bool,
    files: Vec<PathBuf>,
    targets: Vec<Target>,
    busy: bool,
    /// `a.png -> a.jpg` lines of the last conversion.
    results: Vec<String>,
    /// Why the last conversion (or part of it) failed, or why nothing can be converted.
    error: Option<String>,
}

impl Converter {
    fn new(
        look: Look,
        look_watch: Watch,
        theme_arg: Option<String>,
        lang_arg: Option<String>,
        files: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let p = look.palette;
        let targets = rc_core::targets_for(&files);
        let mut this = Converter {
            focus: cx.focus_handle(),
            look,
            p,
            look_watch,
            theme_arg,
            lang_arg,
            glass: Glass::default(),
            glass_shown: false,
            glass_started: false,
            files,
            targets,
            busy: false,
            results: Vec::new(),
            error: None,
        };
        // look.json is followed while the window is open; the file is small and this costs nothing
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            if this.update_in(cx, |this, window, cx| this.poll_look(window, cx)).is_err() {
                break;
            }
        })
        .detach();
        this.refresh_targets();
        this
    }

    fn refresh_targets(&mut self) {
        self.targets = rc_core::targets_for(&self.files);
    }

    // ------------------------------------------------------------------ the look ----

    fn poll_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.look_watch.poll() else { return };
        let build = look::windows_build();
        let parsed = text.as_deref().and_then(|t| serde_json::from_str::<look::LookFile>(t).ok());
        let new_look = match parsed {
            Some(f) => look::resolve(&f, build),
            None => {
                let system_dark = matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark);
                look::fallback(self.theme_arg.as_deref(), system_dark, build)
            }
        };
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

    fn add_files(&mut self, cx: &mut Context<Self>) {
        for path in pick_files() {
            if !self.files.contains(&path) {
                self.files.push(path);
            }
        }
        self.results.clear();
        self.error = None;
        self.refresh_targets();
        cx.notify();
    }

    fn clear_files(&mut self, cx: &mut Context<Self>) {
        self.files.clear();
        self.targets.clear();
        self.results.clear();
        self.error = None;
        cx.notify();
    }

    fn start_convert(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.files.is_empty() {
            return;
        }
        self.busy = true;
        self.error = None;
        self.results.clear();
        cx.notify();
        let files = self.files.clone();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx.background_executor().spawn(async move { run_batch(&files, target) }).await;
            let _ = this.update_in(cx, |this, _window, cx| {
                this.busy = false;
                match outcome {
                    Ok((made, failed)) => {
                        this.results = made;
                        if !failed.is_empty() {
                            this.error = Some(failed.join("\n"));
                        }
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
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

        // the title bar
        let titlebar_bg = self.titlebar_bg();
        let bar_fg = p.text_secondary;

        // the files card
        let file_rows: Vec<AnyElement> = self
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.display().to_string());
                let folder = f.parent().map(|d| d.display().to_string()).unwrap_or_default();
                v_flex()
                    .id(ElementId::Name(format!("rc-file-{i}").into()))
                    .w_full()
                    .gap(px(1.0 * z))
                    .py(px(5.0 * z))
                    .px(px(10.0 * z))
                    .rounded(px(6.0))
                    .child(div().text_size(px(13.0 * z)).text_color(p.text).child(name))
                    .child(div().text_size(px(11.0 * z)).text_color(p.text_tertiary).child(folder))
                    .into_any_element()
            })
            .collect();

        let files_card = v_flex()
            .w_full()
            .flex_1()
            .min_h(px(0.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(p.border)
            .bg(p.card_bg)
            .p(px(8.0 * z))
            .when(self.files.is_empty(), |d| {
                d.items_center().justify_center().child(
                    div()
                        .text_size(px(13.0 * z))
                        .text_color(p.text_secondary)
                        .child("Pick files to convert."),
                )
            })
            .when(!self.files.is_empty(), |d| {
                d.child(v_flex().id("rc-files").w_full().overflow_y_scroll().children(file_rows))
            });

        let on_add = cx.listener(|this, _: &ClickEvent, _w, cx| this.add_files(cx));
        let on_clear = cx.listener(|this, _: &ClickEvent, _w, cx| this.clear_files(cx));

        let count_line = match self.files.len() {
            0 => "No files yet".to_string(),
            1 => "1 file".to_string(),
            n => format!("{n} files"),
        };
        let header = h_flex()
            .w_full()
            .items_center()
            .gap(px(8.0 * z))
            .child(div().text_size(px(20.0 * z)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("Convert"))
            .child(div().text_size(px(12.0 * z)).text_color(p.text_secondary).child(count_line))
            .child(div().flex_1())
            .child(button("rc-add", "Add files", true, !self.busy, z, p, on_add))
            .child(button("rc-clear", "Clear", false, !self.busy && !self.files.is_empty(), z, p, on_clear));

        // the target chips: what the selection can become
        let chips: Vec<AnyElement> = self
            .targets
            .iter()
            .enumerate()
            .map(|(i, target)| {
                let target = *target;
                let on_click = cx.listener(move |this, _: &ClickEvent, window, cx| this.start_convert(target, window, cx));
                let base = div()
                    .id(ElementId::Name(format!("rc-chip-{i}").into()))
                    .h(px(30.0 * z))
                    .px(px(12.0 * z))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(p.border_strong)
                    .bg(p.hover)
                    .text_size(px(12.5 * z))
                    .text_color(p.text)
                    .whitespace_nowrap()
                    .tab_index(0)
                    .focus_visible(move |s| s.border_color(p.accent))
                    .cursor_pointer();
                let base = if self.busy { base.opacity(0.45) } else { base.on_click(on_click) };
                base.child(target.label()).into_any_element()
            })
            .collect();

        let targets_section: Option<AnyElement> = if self.targets.is_empty() {
            let message = if self.files.is_empty() {
                None
            } else {
                Some("These files are not all of one kind, or nothing here can convert them yet.")
            };
            message.map(|m| div().text_size(px(12.0 * z)).text_color(p.text_secondary).child(m).into_any_element())
        } else {
            Some(
                v_flex()
                    .w_full()
                    .gap(px(6.0 * z))
                    .child(div().text_size(px(12.0 * z)).text_color(p.text_secondary).child(if self.busy { "Converting…" } else { "Convert to" }))
                    .child(h_flex().w_full().flex_wrap().gap(px(6.0 * z)).children(chips))
                    .into_any_element(),
            )
        };

        let status: Option<AnyElement> = if let Some(err) = self.error.clone() {
            Some(
                v_flex()
                    .w_full()
                    .gap(px(2.0 * z))
                    .children(err.lines().map(|l| div().text_size(px(12.0 * z)).text_color(p.danger).child(l.to_string())))
                    .into_any_element(),
            )
        } else if !self.results.is_empty() {
            Some(
                v_flex()
                    .w_full()
                    .gap(px(2.0 * z))
                    .children(self.results.iter().map(|l| div().text_size(px(12.0 * z)).text_color(p.text_secondary).child(l.clone())))
                    .into_any_element(),
            )
        } else {
            None
        };

        let content = v_flex()
            .flex_1()
            .min_h(px(0.0))
            .bg(p.content_bg)
            .px(px(20.0 * z))
            .pt(px(10.0 * z))
            .pb(px(16.0 * z))
            .gap(px(12.0 * z))
            .child(header)
            .child(files_card)
            .children(targets_section)
            .children(status);

        div()
            .relative()
            .size_full()
            .child(
                v_flex()
                    .size_full()
                    .bg(p.window_bg)
                    .text_color(p.text)
                    .track_focus(&self.focus)
                    .child(
                        TitleBar::new().bg(titlebar_bg).child(
                            h_flex()
                                .w_full()
                                .h(px(38.0))
                                .items_center()
                                .gap(px(8.0))
                                .px(px(14.0))
                                .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(13.0)).child("RustyConverter"))
                                .child(div().text_color(bar_fg).text_size(px(11.0)).child(rc_core::VERSION))
                                .child(div().flex_1()),
                        ),
                    )
                    .child(content),
            )
    }
}
