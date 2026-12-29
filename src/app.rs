//! The window: the files to convert, the formats they can become, the options that matter for
//! them, and a click to convert. Drawn with gpui-kit the way rustyfiles' own windows are, over
//! HyperGlass when the look asks for it.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::{Theme, ThemeMode, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use rc_core::{Family, FamilyTargets, Options, Target};

use crate::convert;
use crate::glass::{self, Glass, Poll};
use crate::look::{self, Look, Watch};
use crate::palette::Palette;

/// Every size the window is drawn with, in logical pixels before the look's text scale. Change
/// these to restyle the window; nothing below hard-codes a number that matters.
mod layout {
    pub const WINDOW_W: f32 = 920.0;
    pub const WINDOW_H: f32 = 700.0;
    pub const MIN_W: f32 = 760.0;
    pub const MIN_H: f32 = 540.0;
    pub const TITLE_H: f32 = 34.0;
    pub const SIDEBAR_W: f32 = 188.0;
    pub const BODY_PAD: f32 = 8.0;
    pub const BODY_GAP: f32 = 8.0;
    pub const PANE_PAD_X: f32 = 16.0;
    pub const PANE_PAD_Y: f32 = 10.0;
    pub const COLUMN_GAP: f32 = 8.0;
    pub const RADIUS: f32 = 10.0;
    pub const ROW_H: f32 = 30.0;
    pub const CHIP_H: f32 = 26.0;
    pub const BUTTON_H: f32 = 28.0;
    pub const LIST_MAX_H: f32 = 180.0;
    pub const EMPTY_H: f32 = 132.0;
    pub const MARK_PX: f32 = 18.0;
    /// How long a change of view or a new result takes to fade in (rustyfiles' 160-200 ms feel).
    pub const FADE_MS: u64 = 180;
}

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
fn run_batch(files: &[PathBuf], target: Target, options: &Options) -> Result<(Vec<String>, Vec<String>), String> {
    let mut made = Vec::new();
    let mut failed = Vec::new();
    for file in files {
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| file.display().to_string());
        match convert::convert(file, target, options) {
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
        .h(px(layout::BUTTON_H * z))
        .px(px(12.0 * z))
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
        .cursor_pointer();
    let base = if enabled {
        base.tab_index(0).focus_visible(move |s| s.border_color(p.accent)).on_click(on_click)
    } else {
        base.opacity(0.45)
    };
    base.child(label.to_string()).into_any_element()
}

/// A small pill: a format to convert to, or one choice of an option. The picked choice carries
/// the accent edge and its fill.
fn chip(
    id: String,
    label: &str,
    picked: bool,
    enabled: bool,
    z: f32,
    p: Palette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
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
        .cursor_pointer();
    let base = if enabled { base.on_click(on_click) } else { base.opacity(0.45) };
    base.child(label.to_string()).into_any_element()
}

/// A caption and its pills.
fn option_group(caption: &str, chips: Vec<AnyElement>, z: f32, p: Palette) -> AnyElement {
    v_flex()
        .gap(px(3.0 * z))
        .child(div().text_size(px(10.5 * z)).text_color(p.text_secondary).child(caption.to_string()))
        .child(h_flex().flex_wrap().gap(px(3.0 * z)).children(chips))
        .into_any_element()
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
    /// The kind of file the sidebar has picked; `None` is all files.
    filter: Option<Family>,
    /// The small rustyfiles mark, drawn once for the sidebar badge.
    mark: Option<Arc<RenderImage>>,
    /// Bumped whenever what is on screen changes; the pane fades in each time.
    view_seq: u32,
    families: Vec<FamilyTargets>,
    options: Options,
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
        let families = convert::families(&files);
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
            filter: None,
            mark: crate::brand::small_logo_image(72),
            view_seq: 0,
            families,
            options: Options::default(),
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

    /// The files the sidebar filter shows: all of them, or the ones of the picked kind.
    fn visible_files(&self) -> Vec<PathBuf> {
        match self.filter {
            None => self.files.clone(),
            Some(kind) => self.files.iter().filter(|p| rc_core::family_of(p) == Some(kind)).cloned().collect(),
        }
    }

    fn refresh_targets(&mut self) {
        if let Some(kind) = self.filter {
            if !self.files.iter().any(|p| rc_core::family_of(p) == Some(kind)) {
                self.filter = None;
            }
        }
        self.families = convert::families(&self.visible_files());
    }

    fn pick_filter(&mut self, kind: Option<Family>, cx: &mut Context<Self>) {
        self.filter = kind;
        self.results.clear();
        self.error = None;
        self.refresh_targets();
        self.view_seq = self.view_seq.wrapping_add(1);
        cx.notify();
    }

    /// The pane's fade key: the look of the list, the filter and the results together.
    fn pane_animation(&self) -> (ElementId, Animation) {
        (
            ElementId::Name(format!("rc-pane-{}", self.view_seq).into()),
            Animation::new(Duration::from_millis(layout::FADE_MS)).with_easing(ease_out_quint()),
        )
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

    /// Queues the files that are new to the list; folders and missing paths are left out.
    fn add_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            if path.is_file() && !self.files.contains(&path) {
                self.files.push(path);
            }
        }
        self.results.clear();
        self.error = None;
        self.refresh_targets();
        self.view_seq = self.view_seq.wrapping_add(1);
        cx.notify();
    }

    fn add_files(&mut self, cx: &mut Context<Self>) {
        let picked = pick_files();
        self.add_paths(picked, cx);
    }

    fn remove_file(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.files.len() {
            self.files.remove(index);
        }
        self.results.clear();
        self.error = None;
        self.refresh_targets();
        self.view_seq = self.view_seq.wrapping_add(1);
        cx.notify();
    }

    fn clear_files(&mut self, cx: &mut Context<Self>) {
        self.files.clear();
        self.filter = None;
        self.families.clear();
        self.results.clear();
        self.error = None;
        self.view_seq = self.view_seq.wrapping_add(1);
        cx.notify();
    }

    fn start_convert(&mut self, files: Vec<PathBuf>, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || files.is_empty() {
            return;
        }
        self.busy = true;
        self.error = None;
        self.results.clear();
        self.view_seq = self.view_seq.wrapping_add(1);
        cx.notify();
        let options = self.options;
        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx.background_executor().spawn(async move { run_batch(&files, target, &options) }).await;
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
                this.view_seq = this.view_seq.wrapping_add(1);
                cx.notify();
            });
        })
        .detach();
    }

    fn has(&self, family: Family) -> bool {
        self.families.iter().any(|f| f.family == family)
    }

    /// The left column, laid out like a rustyfiles sidebar: All files, then the kinds of file in
    /// the list with their counts. Picking one shows only those files and only their formats.
    fn sidebar(&self, z: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let row = |id: String, label: String, count: usize, active: bool, kind: Option<Family>| -> AnyElement {
            let base = h_flex()
                .id(ElementId::Name(id.into()))
                .w_full()
                .h(px(layout::ROW_H * z))
                .px(px(8.0 * z))
                .items_center()
                .gap(px(6.0 * z))
                .rounded(px(7.0))
                .border_1()
                .border_color(if active { p.selection_border } else { Hsla { a: 0.0, ..p.border } })
                .bg(if active { p.selection } else { Hsla { a: 0.0, ..p.hover } })
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(move |s| s.border_color(p.accent))
                .child(div().text_size(px(12.5 * z)).text_color(p.text).child(label))
                .child(div().flex_1())
                .child(div().text_size(px(10.5 * z)).text_color(p.text_tertiary).child(count.to_string()));
            base.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.pick_filter(kind, cx))).into_any_element()
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(row("rc-nav-all".to_string(), "All files".to_string(), self.files.len(), self.filter.is_none(), None));
        let kinds: Vec<(Family, usize)> = [Family::Pictures, Family::Video, Family::Text, Family::Tables, Family::Sound, Family::Archives]
            .into_iter()
            .filter_map(|f| {
                let n = self.files.iter().filter(|p| rc_core::family_of(p) == Some(f)).count();
                (n > 0).then_some((f, n))
            })
            .collect();
        if !kinds.is_empty() {
            rows.push(div().pt(px(6.0 * z)).pb(px(1.0 * z)).px(px(8.0 * z)).text_size(px(10.5 * z)).text_color(p.text_tertiary).child("Kinds").into_any_element());
            for (f, n) in kinds {
                rows.push(row(format!("rc-nav-{}", f.label()), f.label().to_string(), n, self.filter == Some(f), Some(f)));
            }
        }

        // the badge at the foot of the sidebar: the rustyfiles mark and what the window is
        let badge = h_flex()
            .px(px(8.0 * z))
            .pb(px(2.0 * z))
            .items_center()
            .gap(px(6.0 * z))
            .when_some(self.mark.clone(), |d, m| d.child(img(m).size(px(layout::MARK_PX * z))))
            .child(div().text_size(px(10.5 * z)).text_color(p.text_tertiary).child("for RustyFiles"));

        v_flex()
            .w(px(layout::SIDEBAR_W * z))
            .flex_shrink_0()
            .h_full()
            .gap(px(1.0 * z))
            .rounded(px(layout::RADIUS))
            .border_1()
            .border_color(p.border)
            .bg(p.card_bg)
            .p(px(6.0 * z))
            .child(v_flex().w_full().gap(px(1.0 * z)).children(rows))
            .child(div().flex_1())
            .child(badge)
            .into_any_element()
    }

    // ------------------------------------------------------------------ the parts ----

    /// The options that matter for the families on screen: quality and size for pictures, bitrate
    /// for sound, video quality and size for video, delimiter and JSON layout for tables.
    fn options_panel(&self, z: f32, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.families.is_empty() {
            return None;
        }
        let mut groups: Vec<AnyElement> = Vec::new();
        if self.has(Family::Pictures) {
            let current = self.options.picture.quality;
            let chips = [75u8, 85, 90, 95, 100]
                .iter()
                .map(|&q| {
                    chip(format!("rc-quality-{q}"), &q.to_string(), current == q, !self.busy, z, p, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.picture.quality = q;
                        cx.notify();
                    }))
                })
                .collect();
            groups.push(option_group("Quality", chips, z, p));
            let current = self.options.picture.max_side;
            let sizes: [(Option<u32>, &str); 5] = [(None, "Original"), (Some(1280), "1280"), (Some(1920), "1920"), (Some(2560), "2560"), (Some(3840), "3840")];
            let chips = sizes
                .iter()
                .map(|&(side, label)| {
                    chip(format!("rc-side-{}", side.unwrap_or(0)), label, current == side, !self.busy, z, p, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.picture.max_side = side;
                        cx.notify();
                    }))
                })
                .collect();
            groups.push(option_group("Largest side", chips, z, p));
        }
        if self.has(Family::Sound) || self.has(Family::Video) {
            let current = self.options.audio.bitrate_kbps;
            let chips = [128u32, 192, 256, 320]
                .iter()
                .map(|&kbps| {
                    chip(format!("rc-bitrate-{kbps}"), &format!("{kbps} kbps"), current == kbps, !self.busy, z, p, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.audio.bitrate_kbps = kbps;
                        cx.notify();
                    }))
                })
                .collect();
            groups.push(option_group("Bitrate for MP3 and M4A", chips, z, p));
        }
        if self.has(Family::Video) {
            let current = self.options.video.quality;
            let qualities = [(rf_convert::VideoQuality::Low, "Low"), (rf_convert::VideoQuality::Medium, "Medium"), (rf_convert::VideoQuality::High, "High")];
            let chips = qualities
                .iter()
                .enumerate()
                .map(|(i, &(q, label))| {
                    chip(format!("rc-vquality-{i}"), label, current == q, !self.busy, z, p, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.video.quality = q;
                        cx.notify();
                    }))
                })
                .collect();
            groups.push(option_group("Video quality", chips, z, p));
            let current = self.options.video.short_side;
            let sides: [(Option<u32>, &str); 4] = [(None, "Original"), (Some(1080), "1080p"), (Some(720), "720p"), (Some(480), "480p")];
            let chips = sides
                .iter()
                .map(|&(side, label)| {
                    chip(format!("rc-vside-{}", side.unwrap_or(0)), label, current == side, !self.busy, z, p, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.video.short_side = side;
                        cx.notify();
                    }))
                })
                .collect();
            groups.push(option_group("Video resolution", chips, z, p));
        }
        if self.has(Family::Tables) {
            let semicolon = self.options.table.semicolon;
            let chips = [(false, "Comma"), (true, "Semicolon")]
                .iter()
                .map(|&(semi, label)| {
                    chip(format!("rc-csv-{semi}"), label, semicolon == semi, !self.busy, z, p, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.table.semicolon = semi;
                        cx.notify();
                    }))
                })
                .collect();
            groups.push(option_group("CSV separator", chips, z, p));
            let compact = self.options.table.compact_json;
            let chips = [(false, "Indented"), (true, "One line")]
                .iter()
                .map(|&(one, label)| {
                    chip(format!("rc-json-{one}"), label, compact == one, !self.busy, z, p, cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.options.table.compact_json = one;
                        cx.notify();
                    }))
                })
                .collect();
            groups.push(option_group("JSON", chips, z, p));
        }
        if groups.is_empty() {
            return None;
        }
        Some(v_flex().w_full().gap(px(6.0 * z)).child(h_flex().w_full().flex_wrap().gap(px(12.0 * z)).children(groups)).into_any_element())
    }

    /// The format pills. One family fills the row under "Convert to"; a mixed selection gets one
    /// row per family, each converting only that family's files.
    fn targets_panel(&self, z: f32, p: Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.families.is_empty() {
            let message = if self.files.is_empty() { None } else { Some("Nothing here can be converted yet.") };
            return message
                .map(|m| vec![div().text_size(px(12.0 * z)).text_color(p.text_secondary).child(m).into_any_element()])
                .unwrap_or_default();
        }
        let mut out = Vec::new();
        if self.families.len() == 1 {
            let fam = &self.families[0];
            let chips: Vec<AnyElement> = fam
                .targets
                .iter()
                .enumerate()
                .map(|(i, target)| {
                    let target = *target;
                    let files = fam.files.clone();
                    let on_click = cx.listener(move |this, _: &ClickEvent, window, cx| this.start_convert(files.clone(), target, window, cx));
                    chip(format!("rc-chip-{i}"), target.label(), false, !self.busy, z, p, on_click)
                })
                .collect();
            out.push(
                v_flex()
                    .w_full()
                    .gap(px(4.0 * z))
                    .child(div().text_size(px(11.5 * z)).text_color(p.text_secondary).child(if self.busy { "Converting…" } else { "Convert to" }))
                    .child(h_flex().w_full().flex_wrap().gap(px(4.0 * z)).children(chips))
                    .into_any_element(),
            );
            return out;
        }
        for fam in &self.families {
            let chips: Vec<AnyElement> = fam
                .targets
                .iter()
                .enumerate()
                .map(|(i, target)| {
                    let target = *target;
                    let files = fam.files.clone();
                    let on_click = cx.listener(move |this, _: &ClickEvent, window, cx| this.start_convert(files.clone(), target, window, cx));
                    chip(format!("rc-chip-{}-{i}", fam.family.label()), target.label(), false, !self.busy, z, p, on_click)
                })
                .collect();
            out.push(
                v_flex()
                    .w_full()
                    .gap(px(3.0 * z))
                    .child(
                        h_flex()
                            .gap(px(5.0 * z))
                            .items_center()
                            .child(div().text_size(px(11.5 * z)).text_color(p.text_secondary).child(fam.family.label().to_string()))
                            .child(div().text_size(px(10.5 * z)).text_color(p.text_tertiary).child(if fam.files.len() == 1 { "1 file".to_string() } else { format!("{} files", fam.files.len()) })),
                    )
                    .child(h_flex().w_full().flex_wrap().gap(px(4.0 * z)).children(chips))
                    .into_any_element(),
            );
        }
        out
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

        // the files card: what the sidebar filter shows
        let visible: Vec<(usize, PathBuf)> = self
            .files
            .iter()
            .enumerate()
            .filter(|(_, p)| self.filter.is_none_or(|kind| rc_core::family_of(p) == Some(kind)))
            .map(|(i, p)| (i, p.clone()))
            .collect();
        let file_rows: Vec<AnyElement> = visible
            .iter()
            .map(|(i, f)| {
                let (i, f) = (*i, f.clone());
                let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.display().to_string());
                let folder = f.parent().map(|d| d.display().to_string()).unwrap_or_default();
                let on_remove = cx.listener(move |this, _: &ClickEvent, _, cx| this.remove_file(i, cx));
                h_flex()
                    .id(ElementId::Name(format!("rc-file-{i}").into()))
                    .w_full()
                    .items_center()
                    .gap(px(8.0 * z))
                    .py(px(3.0 * z))
                    .px(px(8.0 * z))
                    .rounded(px(6.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .gap(px(1.0 * z))
                            .child(div().text_size(px(13.0 * z)).text_color(p.text).child(name))
                            .child(div().text_size(px(11.0 * z)).text_color(p.text_tertiary).child(folder)),
                    )
                    .child(
                        div()
                            .id(ElementId::Name(format!("rc-remove-{i}").into()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(24.0 * z))
                            .h(px(24.0 * z))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(p.border)
                            .bg(p.hover)
                            .text_size(px(13.0 * z))
                            .text_color(p.text_secondary)
                            .cursor_pointer()
                            .tab_index(0)
                            .focus_visible(move |s| s.border_color(p.accent))
                            .child("×")
                            .on_click(on_remove),
                    )
                    .into_any_element()
            })
            .collect();

        let empty_border = p.border;
        let drop_accent = p.accent;
        let files_card = v_flex()
            .w_full()
            .rounded(px(layout::RADIUS))
            .border_1()
            .border_color(empty_border)
            .drag_over::<ExternalPaths>(move |st, _, _, _| st.border_color(drop_accent))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.add_paths(paths.paths().to_vec(), cx)))
            .bg(p.card_bg)
            .p(px(6.0 * z))
            .when(self.files.is_empty(), |d| {
                d.h(px(layout::EMPTY_H * z)).items_center().justify_center().child(
                    div()
                        .text_size(px(12.5 * z))
                        .text_color(p.text_secondary)
                        .child("Drop files here, or use Add files."),
                )
            })
            .when(!self.files.is_empty(), |d| {
                d.child(v_flex().id("rc-files").w_full().max_h(px(layout::LIST_MAX_H * z)).overflow_y_scroll().children(file_rows))
            });

        let on_add = cx.listener(|this, _: &ClickEvent, _w, cx| this.add_files(cx));
        let on_clear = cx.listener(|this, _: &ClickEvent, _w, cx| this.clear_files(cx));

        let count_line = match visible.len() {
            0 => "No files yet".to_string(),
            1 => "1 file".to_string(),
            n => format!("{n} files"),
        };
        let header = h_flex()
            .w_full()
            .items_center()
            .gap(px(8.0 * z))
            .child(div().text_size(px(18.0 * z)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("Convert"))
            .child(div().text_size(px(11.5 * z)).text_color(p.text_secondary).child(count_line))
            .child(div().flex_1())
            .child(button("rc-add", "Add files", true, !self.busy, z, p, on_add))
            .child(button("rc-clear", "Clear", false, !self.busy && !self.files.is_empty(), z, p, on_clear));

        let options_panel = self.options_panel(z, p, cx);
        let target_sections = self.targets_panel(z, p, cx);

        let status: Option<AnyElement> = if let Some(err) = self.error.clone() {
            Some(
                v_flex()
                    .w_full()
                    .gap(px(1.0 * z))
                    .children(err.lines().map(|l| div().text_size(px(11.5 * z)).text_color(p.danger).child(l.to_string())))
                    .into_any_element(),
            )
        } else if !self.results.is_empty() {
            Some(
                v_flex()
                    .w_full()
                    .gap(px(1.0 * z))
                    .children(self.results.iter().map(|l| div().text_size(px(11.5 * z)).text_color(p.text_secondary).child(l.clone())))
                    .into_any_element(),
            )
        } else {
            None
        };

        let column = v_flex()
            .w_full()
            .gap(px(layout::COLUMN_GAP * z))
            .px(px(layout::PANE_PAD_X * z))
            .pt(px(layout::PANE_PAD_Y * z))
            .pb(px((layout::PANE_PAD_Y + 4.0) * z))
            .child(header)
            .child(files_card)
            .children(options_panel)
            .children(target_sections)
            .children(status);
        // every change of view or result fades the pane in, the way rustyfiles' dialogs do
        let (pane_id, pane_anim) = self.pane_animation();
        let column = column.with_animation(pane_id, pane_anim, move |el, t| el.opacity(t).mt(px(6.0 * (1.0 - t))));
        let content = v_flex()
            .id("rc-scroll")
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .overflow_y_scroll()
            .rounded(px(layout::RADIUS))
            .bg(p.content_bg)
            .child(column);

        // the body, laid out like a rustyfiles window: sidebar at the left, the pane at the right
        let body = h_flex()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .gap(px(layout::BODY_GAP * z))
            .p(px(layout::BODY_PAD * z))
            .child(self.sidebar(z, p, cx))
            .child(content);

        div()
            .relative()
            .size_full()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.add_paths(paths.paths().to_vec(), cx)))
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
    }
}
