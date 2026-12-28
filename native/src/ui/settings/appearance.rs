//! Settings ▸ Appearance (`AppearanceSettings.svelte`): the theme and light or dark, the accent and
//! the tint, the corners, the faces, the player view and theater mode's clock, beside a preview of
//! the app that follows every drag before the app does (`ThemeMock.svelte`).

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, relative, Anchor, AnyElement,
    App, Bounds, Context, CursorStyle, DragMoveEvent, Empty, Entity, FontWeight, Hsla, ImageSource,
    MouseButton, MouseDownEvent, ObjectFit, PathPromptOptions, Pixels, Point, RenderImage, Rgba,
    SharedString, Subscription, Window,
};
use gpui_base::{ElementExt as _, Slider as BaseSlider, SliderIndicator, SliderThumb, SliderTrack};
use gpui_component::button::{ButtonCustomVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::popover::Popover;
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::{oklch, ActiveTheme as _, Disableable as _, Icon, WindowExt as _};
use limusic_core::state::AppState;

use super::super::bar::{self, DOCKED_KEY};
use super::super::detail::{BLUR_HEADER_KEY, NOW_PILL_KEY};
use super::super::now::{
    ALBUM_KEY, ARTWORK_BG_KEY, CLASSIC_KEY, COVER_KEY, EMPTY_CLICK_KEY, OPEN_ON_PLAY_KEY,
    TABBED_KEY,
};
use super::super::tracks::Hi;
use super::super::{customize, devices, motion, nav::Ui, room, toast, wallpaper, widgets, Panels};
use super::rows::{self, Row, Section};
use super::{redraw, Settings};
use crate::appicon;
use crate::i18n::{t, tf};
use crate::model::{HIDE_LIKED_KEY, HIDE_REPEAT_KEY};
use crate::theme::{self, hsv_rgb, rgb_hsv, Custom, SYSTEM};

const MODES: [(&str, &str, &str); 3] = [
    ("light", "settings.themes.mode_light", "Sun01Icon"),
    ("dark", "settings.themes.mode_dark", "Moon02Icon"),
    ("system", "settings.themes.mode_system", "ComputerIcon"),
];

/// Picked to hold up as a fill under white text in both modes. Anything else is in the picker.
pub(in crate::ui) const ACCENTS: [&str; 8] =
    ["#e11d48", "#ea580c", "#d97706", "#16a34a", "#0d9488", "#2563eb", "#7c3aed", "#db2777"];

/// The two face rows: the setting each keeps, its title and its hint.
const FONT_ROWS: [(&str, &str, &str); 2] = [
    (
        theme::SANS_KEY,
        "settings.themes.interface_font_label",
        "settings.themes.interface_font_short_hint",
    ),
    (
        theme::HEADING_KEY,
        "settings.themes.heading_font_label",
        "settings.themes.heading_font_short_hint",
    ),
];

/// Where a picked app icon shows is not the same on a Mac.
pub(super) const APP_ICON_HINT: &str = if cfg!(target_os = "macos") {
    "settings.themes.app_icon_hint_mac"
} else {
    "settings.themes.app_icon_hint_native"
};

/// The picker's square, in pixels: fixed, so the marker needs no measuring.
const SQUARE: (f32, f32) = (224., 128.);

/// What a drag in progress would set. The preview draws it over the saved layer; the app follows
/// on release (`draft` in the web).
#[derive(Default)]
struct Draft {
    accent: Option<String>,
    hue: Option<f32>,
    radius: Option<f32>,
}

struct FontRow {
    /// The family typed while the row sits on Custom.
    input: Entity<InputState>,
    custom: bool,
    /// Applying a face redraws the whole app: it waits for the typing to pause (#97). The count
    /// lets only the last keystroke's wait save, even after the dialog has closed.
    typed: u64,
}

/// What the tab keeps between draws: its sliders and fields, made once, as the tab is built again
/// on every draw.
pub(super) struct Look {
    tint: Entity<SliderState>,
    radius: Entity<SliderState>,
    /// The accent picker: its hue strip, hex field, and where on the square the pointer sat, which
    /// a hex cannot say for a grey.
    hue: Entity<SliderState>,
    hex: Entity<InputState>,
    sv: (f32, f32),
    picking: bool,
    square: Rc<Cell<Bounds<Pixels>>>,
    draft: Draft,
    fonts: [FontRow; 2],
    font_open: Option<usize>,
    /// The system's families, read the first time a typed face needs checking.
    installed: Option<Rc<Vec<String>>>,
}

impl Look {
    pub fn new(state: &Arc<AppState>, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let custom = Custom::load(&state.db);
        let p = effective(state, &custom, cx);
        let tint = cx.new(|_| SliderState::new().min(0.).max(360.).step(1.).default_value(p.hue));
        let radius = cx
            .new(|_| SliderState::new().min(0.).max(1.5).step(0.05).default_value(p.radius / 16.));
        let hue = cx.new(|_| SliderState::new().min(0.).max(360.).step(1.));
        let hex = cx.new(|cx| InputState::new(window, cx));
        let mut font = |mine: &Option<String>| {
            let custom = mine.as_deref().is_some_and(|m| !choices().iter().any(|c| c == m));
            let input = cx.new(|cx| {
                let mut s =
                    InputState::new(window, cx).placeholder(t("settings.themes.font_placeholder"));
                if custom {
                    s.set_value(mine.clone().unwrap_or_default(), window, cx);
                }
                s
            });
            FontRow { input, custom, typed: 0 }
        };
        let fonts = [font(&custom.sans), font(&custom.heading)];
        Look {
            tint,
            radius,
            hue,
            hex,
            sv: (1., 1.),
            picking: false,
            square: Rc::default(),
            draft: Draft::default(),
            fonts,
            font_open: None,
            installed: None,
        }
    }

    pub fn subscriptions(
        &self,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> Vec<Subscription> {
        let mut subs = vec![
            cx.subscribe_in(
                &self.tint,
                window,
                |this: &mut Settings, _, ev: &SliderEvent, _, cx| {
                    match ev {
                        SliderEvent::Change(v) => this.look.draft.hue = Some(v.start()),
                        SliderEvent::Release(v) => {
                            this.look.draft.hue = None;
                            this.save(theme::HUE_KEY, &v.start().round().to_string(), cx);
                        }
                    }
                    cx.notify();
                },
            ),
            cx.subscribe_in(&self.radius, window, |this, _, ev: &SliderEvent, _, cx| {
                match ev {
                    SliderEvent::Change(v) => this.look.draft.radius = Some(v.start()),
                    SliderEvent::Release(v) => {
                        this.look.draft.radius = None;
                        this.save(theme::RADIUS_KEY, &format!("{:.2}", v.start()), cx);
                    }
                }
                cx.notify();
            }),
            cx.subscribe_in(&self.hue, window, |this, _, ev: &SliderEvent, window, cx| {
                let (s, val) = this.look.sv;
                match ev {
                    SliderEvent::Change(v) => this.pick(v.start(), s, val, window, cx),
                    SliderEvent::Release(v) => {
                        this.pick(v.start(), s, val, window, cx);
                        this.commit_accent(cx);
                    }
                }
            }),
            // A typed hex lands as soon as it is a whole one.
            cx.subscribe_in(&self.hex, window, |this, input, ev: &InputEvent, window, cx| {
                if !matches!(ev, InputEvent::Change) {
                    return;
                }
                let Some(rgb) = rgb_of(input.read(cx).value().trim()) else { return };
                let (h, s, v) = rgb_hsv(rgb);
                this.look.sv = (s, v);
                this.look.hue.update(cx, |st, cx| st.set_value(h, window, cx));
                this.look.draft.accent = None;
                this.save(theme::ACCENT_KEY, &hex_of(rgb), cx);
                cx.notify();
            }),
        ];
        for (i, row) in self.fonts.iter().enumerate() {
            subs.push(cx.subscribe_in(
                &row.input,
                window,
                move |this, input, ev: &InputEvent, _, cx| {
                    if !matches!(ev, InputEvent::Change) {
                        return;
                    }
                    // Blank clears the face, so the preset's comes back.
                    let name = input.read(cx).value().trim().to_owned();
                    this.look.fonts[i].typed += 1;
                    let (gen, st) = (this.look.fonts[i].typed, this.state.clone());
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(300)).await;
                        let newer = this.update(cx, |this, _| this.look.fonts[i].typed != gen);
                        if newer.unwrap_or(false) {
                            return;
                        }
                        st.db.set_setting(FONT_ROWS[i].0, &name);
                        cx.update(|cx| theme::apply_saved(&st.db, cx));
                        let _ = this.update(cx, |_, cx| cx.notify());
                    })
                    .detach();
                    cx.notify();
                },
            ));
        }
        subs
    }

    /// The Custom font fields' placeholder, after a language change.
    pub fn relabel(&self, window: &mut Window, cx: &mut App) {
        for f in &self.fonts {
            f.input.update(cx, |s, cx| {
                s.set_placeholder(t("settings.themes.font_placeholder"), window, cx)
            });
        }
    }

    /// Shut an open picker or font list: Esc takes these before the dialog.
    pub fn close_popups(&mut self) -> bool {
        let open = self.picking || self.font_open.is_some();
        self.picking = false;
        self.font_open = None;
        self.draft.accent = None;
        open
    }

    /// Whether one of this tab's fields has the keyboard.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        std::iter::once(&self.hex)
            .chain(self.fonts.iter().map(|f| &f.input))
            .any(|s| gpui::Focusable::focus_handle(s.read(cx), cx).is_focused(window))
    }
}

/// The font list's choices, by the name each is kept under.
fn choices() -> Vec<String> {
    let mut out: Vec<String> =
        theme::bundled_faces().chain(std::iter::once(SYSTEM)).map(str::to_owned).collect();
    out.extend(theme::user_families());
    out
}

/// What the app is drawn in now: the saved preset and mode with `custom` over them.
fn effective(state: &AppState, custom: &Custom, cx: &App) -> theme::Palette {
    let preset = state.db.get_setting(theme::THEME_KEY).unwrap_or_else(|| "default".into());
    theme::palette(&preset, cx.theme().is_dark(), custom)
}

impl Settings {
    pub(super) fn appearance(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let preset = self.preset();
        let current = self.state.db.get_setting(theme::MODE_KEY).unwrap_or_else(|| "dark".into());
        let items = MODES.iter().map(|(id, key, icon)| (*id, t(key), Some(*icon))).collect();
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let mode = rows::picker("mode", items, &current, move |id, _, cx| {
            set_theme(&st, theme::MODE_KEY, id, cx);
            redraw(&view, cx);
        });
        let mut theme_rows = vec![
            Row::new("settings.sections.theme").untitled().below(self.presets(cx)),
            Row::new("settings.themes.mode")
                .hint("settings.themes.mode_hint")
                .wide_desc()
                .below(div().flex().child(mode)),
        ];
        let link = devices::model(cx);
        let link = link.read(cx);
        if link.linked() {
            let (st, on) = (self.state.clone(), link.matches_look());
            theme_rows.push(
                Row::new("settings.themes.match")
                    .hint("settings.themes.match_hint_any")
                    .wide_desc()
                    .control(rows::switch("match-look", on, move |on, _, _| {
                        st.link.sync_set_match_theme(on)
                    })),
            );
        }
        if preset == "material" {
            theme_rows.push(
                Row::new("settings.themes.material_scheme")
                    .hint("settings.themes.material_scheme_hint")
                    .wide_desc()
                    .below(self.material_schemes(cx)),
            );
        }

        let saved = theme::custom();
        // While the wallpaper or a song's cover colours the app, the swatches do not show: say so.
        let ui = cx.global::<Ui>();
        let paper = theme::has_paper();
        let covered = if paper {
            Some("settings.themes.matugen_note")
        } else {
            let on = ui.panels.read(cx).artwork && ui.playback.read(cx).now.is_some();
            on.then_some("settings.themes.accent_artwork_note")
        };
        let muted = cx.theme().muted_foreground;
        let accent = Row::new("settings.themes.primary_color")
            .hint("settings.themes.accent_hint")
            .wide_desc()
            .below(div().child(self.swatches(&preset, cx)).when_some(covered, |d, note| {
                d.child(
                    div()
                        .mt_3()
                        .max_w(px(560.))
                        .text_xs()
                        .line_height(px(19.5))
                        .text_color(muted)
                        .child(t(note)),
                )
            }));
        // The tint shades the greys of the default palette and Material You; the others bring theirs.
        let tint = Row::new("settings.themes.background_color").wide_desc();
        let tint = if matches!(preset.as_str(), "default" | "material") {
            let h = self.look.draft.hue.unwrap_or_else(|| self.look.tint.read(cx).value().start());
            let fill = oklch(0.72, 0.1, h);
            tint.hint("settings.themes.tint_hint")
                .control(self.reset("reset-tint", saved.hue.is_some(), theme::HUE_KEY, window, cx))
                .below(strip_slider(&self.look.tint, TINT.with(Arc::clone), fill, cx))
        } else {
            let name = theme::PRESETS.iter().find(|(id, _)| *id == preset).map_or("", |p| p.1);
            tint.desc(tf("settings.themes.tint_palette_hint", &[("theme", name)]))
        };
        let artwork = self
            .layout_switch(
                theme::ARTWORK_KEY,
                "artwork_accent",
                |p| p.artwork,
                |p, on| p.artwork = on,
                cx,
            )
            .badge(t("settings.themes.experimental"));

        let wallpaper = self.wallpaper(cx);

        let r = self.look.draft.radius.unwrap_or_else(|| self.look.radius.read(cx).value().start());
        let mono = cx.theme().mono_font_family.clone();
        let radius = Row::new("settings.themes.roundness")
            .hint("settings.themes.roundness_hint")
            .wide_desc()
            .control(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .font_family(mono)
                            .text_xs()
                            .text_color(muted)
                            .child(format!("{}px", (r * 16.).round())),
                    )
                    .child(self.reset(
                        "reset-radius",
                        saved.radius.is_some(),
                        theme::RADIUS_KEY,
                        window,
                        cx,
                    )),
            )
            .below(div().flex().child(widgets::slider(
                "radius",
                &self.look.radius,
                false,
                true,
                cx,
            )));

        let mut player = vec![
            self.layout_switch(
                CLASSIC_KEY,
                "classic_player",
                |p| p.classic,
                |p, on| p.classic = on,
                cx,
            ),
            self.layout_switch(
                TABBED_KEY,
                "tabbed_player",
                |p| !p.untabbed,
                |p, on| p.untabbed = !on,
                cx,
            ),
        ];
        player.extend(self.cover_lyric(cx));
        player.extend([
            self.layout_switch(ALBUM_KEY, "player_album", |p| p.album, |p, on| p.album = on, cx),
            self.layout_switch(
                OPEN_ON_PLAY_KEY,
                "open_player",
                |p| p.open_on_play,
                |p, on| p.open_on_play = on,
                cx,
            ),
            self.layout_switch(
                EMPTY_CLICK_KEY,
                "empty_click_player",
                |p| p.empty_click,
                |p, on| p.empty_click = on,
                cx,
            ),
            self.layout_switch(
                ARTWORK_BG_KEY,
                "artwork_background",
                |p| p.artwork_bg,
                |p, on| p.artwork_bg = on,
                cx,
            ),
        ]);
        player.extend(self.clock(cx));
        let mut typography: Vec<Row> =
            (0..2).map(|i| self.font_row(&preset, i, window, cx)).collect();
        typography.push(self.font_files(cx));
        let interface = vec![
            radius,
            zoom_row(window, cx),
            self.app_icon(window, cx),
            self.layout_switch(
                BLUR_HEADER_KEY,
                "blur_playlist_header",
                |p| p.blur_header,
                |p, on| p.blur_header = on,
                cx,
            ),
            self.layout_switch(
                NOW_PILL_KEY,
                "now_playing_pill",
                |p| p.now_pill,
                |p, on| p.now_pill = on,
                cx,
            ),
            self.layout_switch(
                DOCKED_KEY,
                "docked_bar",
                |_| bar::docked(),
                |_, on| bar::dock(on),
                cx,
            ),
            Row::new("settings.themes.bars").hint("settings.themes.bars_hint").wide_desc().control(
                rows::outline(
                    "sidebar-customize",
                    t("settings.themes.sidebar_customize"),
                    // Settings closes: it would cover the sidebar and the bar the changes show in.
                    |_, window, cx| {
                        window.close_dialog(cx);
                        customize::open(customize::Tab::Sidebar, window, cx)
                    },
                ),
            ),
            self.hide_switch(HIDE_LIKED_KEY, "hide_liked", cx),
            self.hide_switch(HIDE_REPEAT_KEY, "hide_on_repeat", cx),
        ];
        vec![
            Section::new("settings.sections.theme", theme_rows),
            Section::new("settings.sections.colors", vec![accent, tint, artwork, wallpaper]),
            Section::new("settings.sections.interface", interface),
            Section::new("settings.sections.typography", typography),
            Section::new("settings.sections.player_view", player),
        ]
    }

    fn preset(&self) -> String {
        self.state.db.get_setting(theme::THEME_KEY).unwrap_or_else(|| "default".into())
    }

    /// Keep `value` under `key` and draw the app in it.
    fn save(&mut self, key: &str, value: &str, cx: &mut Context<Self>) {
        self.state.db.set_setting(key, value);
        theme::apply_saved(&self.state.db, cx);
    }

    /// Put the sliders where the app is now: after a preset or a reset moved it under them.
    fn reseat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p = effective(&self.state, &theme::custom(), cx);
        self.look.draft = Draft::default();
        self.look.tint.update(cx, |s, cx| s.set_value(p.hue, window, cx));
        self.look.radius.update(cx, |s, cx| s.set_value(p.radius / 16., window, cx));
    }

    /// Another device's look was put on: the sliders and the font fields show it.
    pub(super) fn follow_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let custom = theme::custom();
        for (f, mine) in self.look.fonts.iter_mut().zip([custom.sans, custom.heading]) {
            f.custom = mine.as_ref().is_some_and(|m| !choices().contains(m));
            f.typed += 1;
            let name = mine.filter(|_| f.custom).unwrap_or_default();
            f.input.update(cx, |s, cx| s.set_value(name, window, cx));
        }
        self.look.close_popups();
        self.reseat(window, cx);
        cx.notify();
    }

    /// The palette a tool makes from the wallpaper (#631). While there is none to show, the row
    /// says where the file goes and how to get one, which the classic app left to its docs.
    fn wallpaper(&self, cx: &mut Context<Self>) -> Row {
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let on = wallpaper::on(&self.state);
        let row = Row::new("settings.themes.matugen")
            .hint("settings.themes.matugen_hint")
            .wide_desc()
            .control(rows::switch("wallpaper", on, move |on, _, cx| {
                wallpaper::set(on, &st, cx);
                redraw(&view, cx);
            }));
        if theme::has_paper() {
            return row;
        }
        let missing = wallpaper::path().filter(|_| on).map(|p| {
            let path = p.display().to_string();
            let key = if p.exists() { "matugen_empty" } else { "matugen_missing" };
            div()
                .max_w(px(560.))
                .text_xs()
                .line_height(px(19.5))
                .text_color(cx.theme().muted_foreground)
                .child(tf(&format!("settings.themes.{key}"), &[("path", &path)]))
        });
        let guide =
            rows::outline("wallpaper-guide", t("settings.themes.matugen_guide"), |_, _, cx| {
                cx.open_url(wallpaper::GUIDE)
            });
        row.below(div().flex().flex_col().items_start().gap_2().children(missing).child(guide))
    }

    /// The icon the app wears (#173): Limusic's, or a picture of the user's.
    fn app_icon(&self, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let on = appicon::picked().is_some();
        let undo =
            self.undo("app-icon-reset", on, window, cx, |this, _, cx| this.set_icon(None, cx));
        let pick = rows::outline(
            "app-icon-pick",
            t("settings.themes.app_icon_pick"),
            cx.listener(|_, _, _, cx| {
                let picked = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: Some(t("settings.themes.app_icon_dialog").into()),
                });
                cx.spawn(async move |this, cx| {
                    let Ok(Ok(Some(paths))) = picked.await else { return };
                    let Some(path) = paths.into_iter().next() else { return };
                    let _ = this.update(cx, |this, cx| this.set_icon(Some(path), cx));
                })
                .detach();
            }),
        );
        Row::new("settings.themes.app_icon").hint(APP_ICON_HINT).wide_desc().control(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(undo)
                .child(img(appicon::logo()).size_7().flex_none())
                .child(pick),
        )
    }

    /// Wear the picture at `path`, or with `None` Limusic's own icon again, or say why not.
    fn set_icon(&self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        let st = self.state.clone();
        let done = cx.background_spawn(async move { appicon::choose(path.as_deref(), &st.db) });
        // Off this view: the choice holds when Settings closes before the picture is read.
        cx.spawn(async move |_, cx| {
            let done = done.await;
            cx.update(|cx| match done {
                Ok(()) => {
                    appicon::apply(cx);
                    toast::success(cx, t("toasts.app_icon_set"));
                }
                Err(appicon::Refused::Kind) => toast::error(cx, t("folders.image_kind")),
                Err(appicon::Refused::Failed(e)) => {
                    toast::error(cx, tf("folders.image_failed", &[("error", &e)]))
                }
            });
        })
        .detach();
    }

    /// The small reset beside a control moved off the theme's value.
    fn reset(
        &self,
        id: &'static str,
        on: bool,
        key: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.undo(id, on, window, cx, move |this, window, cx| {
            this.save(key, "", cx);
            this.reseat(window, cx);
        })
    }

    /// The button that takes a row back to its default. It holds its place when there is nothing to
    /// reset, so the row does not shift as it comes and goes.
    fn undo(
        &self,
        id: &'static str,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let shown = motion::follow(id, on, motion::fast(cx), motion::enter(cx), false, window, cx);
        if shown <= 0. {
            return div().size(px(32.)).into_any_element();
        }
        let view = cx.entity().downgrade();
        widgets::icon_button(
            id,
            "ArrowTurnBackwardIcon",
            15.,
            t("common.reset"),
            cx.theme().muted_foreground,
            cx,
            move |_, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    act(this, window, cx);
                    cx.notify();
                });
            },
        )
        .opacity(shown)
        .into_any_element()
    }

    /// The presets as chips, each with its own background and accent in a split dot.
    fn presets(&self, cx: &mut Context<Self>) -> AnyElement {
        let current = self.preset();
        let dark = cx.theme().is_dark();
        let view = cx.entity().downgrade();
        let chips = theme::PRESETS.iter().enumerate().map(|(i, (id, label))| {
            let on = *id == current;
            let (st, view, id) = (self.state.clone(), view.clone(), *id);
            let (bg, primary) = theme::swatch(id, dark);
            motion::hovered(("preset", i), move |h, _, cx| {
                let theme = cx.theme();
                let material = theme::extra(cx).material;
                let (fg, muted, wash, primary_c, border) = (
                    theme.foreground,
                    theme.muted_foreground,
                    theme.muted,
                    theme.primary,
                    theme.border,
                );
                let el = div()
                    .id(("preset", i))
                    .flex()
                    .items_center()
                    .gap_2()
                    .py(px(6.))
                    .pl_2()
                    .pr(px(14.))
                    .rounded(theme::radius_4xl())
                    .border_1()
                    .cursor_pointer()
                    .text_sm()
                    .map(|d| {
                        if material {
                            if on {
                                d.border_color(theme.transparent)
                                    .bg(theme.secondary)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.secondary_foreground)
                            } else {
                                let hover =
                                    crate::m3::state_layer(wash, fg, crate::m3::STATE_HOVER);
                                d.border_color(theme.transparent)
                                    .bg(motion::mix(wash, hover, h.t))
                                    .text_color(fg)
                            }
                        } else if on {
                            d.border_color(primary_c)
                                .bg(primary_c.opacity(0.1))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(fg)
                        } else {
                            d.border_color(border)
                                .bg(wash.opacity(h.t))
                                .text_color(motion::mix(muted, fg, h.t))
                        }
                    })
                    .child(theme::split_dot(bg, primary, px(16.), fg.opacity(0.2)))
                    .child(*label)
                    .on_click(move |_, window, cx| {
                        set_theme(&st, theme::THEME_KEY, id, cx);
                        let _ = view.update(cx, |this, cx| {
                            this.reseat(window, cx);
                            cx.notify();
                        });
                    });
                h.track(el).into_any_element()
            })
        });
        div().flex().flex_wrap().gap_2().children(chips).into_any_element()
    }

    fn material_schemes(&self, cx: &mut Context<Self>) -> AnyElement {
        let saved = theme::custom();
        let current = saved.material_scheme.unwrap_or_default();
        let dark = cx.theme().is_dark();
        let view = cx.entity().downgrade();
        let chips = crate::m3::Variant::ALL.into_iter().enumerate().map(|(i, variant)| {
            let on = variant == current;
            let (st, view) = (self.state.clone(), view.clone());
            let (bg, primary) = theme::m3_swatch(variant, &saved, dark);
            motion::hovered(("m3-scheme", i), move |h, _, cx| {
                let theme = cx.theme();
                let (fg, wash) = (theme.foreground, theme.muted);
                let el = div()
                    .id(("m3-scheme", i))
                    .flex()
                    .items_center()
                    .gap_2()
                    .py(px(6.))
                    .pl_2()
                    .pr(px(14.))
                    .rounded(theme::radius_4xl())
                    .border_1()
                    .cursor_pointer()
                    .text_sm()
                    .map(|d| {
                        if on {
                            d.border_color(theme.transparent)
                                .bg(theme.secondary)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.secondary_foreground)
                        } else {
                            let hover = crate::m3::state_layer(wash, fg, crate::m3::STATE_HOVER);
                            d.border_color(theme.transparent)
                                .bg(motion::mix(wash, hover, h.t))
                                .text_color(fg)
                        }
                    })
                    .child(theme::split_dot(bg, primary, px(16.), fg.opacity(0.2)))
                    .child(variant.label())
                    .on_click(move |_, _, cx| {
                        let value = if variant == crate::m3::Variant::default() {
                            ""
                        } else {
                            variant.as_str()
                        };
                        set_theme(&st, theme::MATERIAL_SCHEME_KEY, value, cx);
                        redraw(&view, cx);
                    });
                h.track(el).into_any_element()
            })
        });
        div().flex().flex_wrap().gap_2().children(chips).into_any_element()
    }

    /// The preset's own accent, a rule, the eight picks, and the picker for anything else.
    fn swatches(&mut self, preset: &str, cx: &mut Context<Self>) -> AnyElement {
        let base = theme::palette(preset, cx.theme().is_dark(), &Custom::default());
        let now = self.look.draft.accent.clone().or_else(|| theme::custom().accent);
        let now = now.map(|a| a.to_lowercase());
        let mine = now.clone().filter(|a| !ACCENTS.contains(&a.as_str()));
        let border = cx.theme().border;
        let view = cx.entity().downgrade();
        let choose = |value: &'static str| {
            let view = view.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.look.draft.accent = None;
                    this.save(theme::ACCENT_KEY, value, cx);
                    cx.notify();
                });
            }
        };
        let mut dots = vec![
            swatch(
                "accent-theme",
                28.,
                Face::Colour(base.primary),
                now.is_none(),
                Some(choose("")),
            )
            .into_any_element(),
            div().mx(px(2.)).h_5().w(px(1.)).bg(border).into_any_element(),
        ];
        for (i, hex) in ACCENTS.iter().enumerate() {
            let c = theme::parse_hex(hex).unwrap_or_default();
            let on = now.as_deref() == Some(*hex);
            dots.push(
                swatch(("accent", i), 28., Face::Colour(c), on, Some(choose(hex)))
                    .into_any_element(),
            );
        }
        // A colour wheel until a colour of the user's own is picked, then that colour.
        let face = match mine.as_deref().and_then(theme::parse_hex) {
            Some(c) => Face::Colour(c),
            None => Face::Wheel,
        };
        let picking = self.look.picking;
        let clear = ButtonCustomVariant::new(cx)
            .color(cx.theme().transparent)
            .hover(cx.theme().transparent)
            .active(cx.theme().transparent);
        let trigger = widgets::button("accent-custom")
            .custom(clear)
            .size(px(28.))
            .p_0()
            .rounded_full()
            .tooltip(t("a11y.choose_accent"))
            .child(swatch(
                "accent-mine",
                28.,
                face,
                mine.is_some() || picking,
                None::<fn(&mut Window, &mut App)>,
            ));
        let (open_view, panel_view) = (view.clone(), view.clone());
        dots.push(
            Popover::new("accent-picker")
                .anchor(Anchor::TopRight)
                .open(picking)
                .on_open_change(move |open, window, cx| {
                    let open = *open;
                    let _ = open_view.update(cx, |this, cx| this.open_picker(open, window, cx));
                })
                .trigger(trigger)
                .p_3()
                .rounded(theme::radius_xl())
                .content(move |_, window, cx| {
                    panel_view
                        .update(cx, |this, cx| this.picker_panel(window, cx))
                        .unwrap_or_else(|_| Empty.into_any_element())
                })
                .into_any_element(),
        );
        div().flex().flex_wrap().items_center().gap_2().children(dots).into_any_element()
    }

    /// Seat the picker on the accent drawn now as it opens; drop an unfinished drag as it shuts.
    fn open_picker(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.look.picking = open;
        self.look.font_open = None;
        if open {
            let p = effective(&self.state, &theme::custom(), cx);
            let c = Rgba::from(p.primary);
            let rgb = [c.r, c.g, c.b];
            let (h, s, v) = rgb_hsv(rgb);
            self.look.sv = (s, v);
            self.look.hue.update(cx, |st, cx| st.set_value(h, window, cx));
            let hex = hex_of(rgb);
            self.look.hex.update(cx, |st, cx| st.set_value(hex, window, cx));
        } else {
            self.look.draft.accent = None;
        }
        cx.notify();
    }

    /// A colour picked on the square or the strip: shown in the preview and the field, kept on
    /// release.
    fn pick(&mut self, h: f32, s: f32, v: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.look.sv = (s, v);
        let hex = hex_of(hsv_rgb(h, s, v));
        self.look.hex.update(cx, |st, cx| st.set_value(hex.clone(), window, cx));
        self.look.draft.accent = Some(hex);
        cx.notify();
    }

    fn commit_accent(&mut self, cx: &mut Context<Self>) {
        if let Some(hex) = self.look.draft.accent.take() {
            self.save(theme::ACCENT_KEY, &hex, cx);
            cx.notify();
        }
    }

    fn drag_square(
        &mut self,
        at: Point<Pixels>,
        b: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if b.size.width <= px(0.) {
            return;
        }
        let s = ((at.x - b.left()) / b.size.width).clamp(0., 1.);
        let v = 1. - ((at.y - b.top()) / b.size.height).clamp(0., 1.);
        let h = self.look.hue.read(cx).value().start();
        self.pick(h, s, v, window, cx);
    }

    /// The picker (`ColorPicker.svelte`): saturation and brightness on a square, the hue on a
    /// strip, the hex in a field. The square and strip show in the preview as they move; the app
    /// follows on release.
    fn picker_panel(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let h = self.look.hue.read(cx).value().start();
        let (s, v) = self.look.sv;
        let pure = hsla_of(hsv_rgb(h, 1., 1.));
        let colour = hsla_of(hsv_rgb(h, s, v));
        // White and black over the hue, the marker white on a dark hairline: a picture of
        // colours, whatever the theme.
        let (white, black) = (gpui::white(), gpui::black());
        let fade = |c: Hsla, angle: f32| {
            div().absolute().top_0().left_0().size_full().rounded(theme::radius_lg()).bg(
                linear_gradient(
                    angle,
                    linear_color_stop(c, 0.),
                    linear_color_stop(c.opacity(0.), 1.),
                ),
            )
        };
        let marker = div()
            .absolute()
            .left(px(s * SQUARE.0 - 9.))
            .top(px((1. - v) * SQUARE.1 - 9.))
            .size(px(18.))
            .rounded_full()
            .border_1()
            .border_color(black.opacity(0.5))
            .child(div().size_full().rounded_full().border_2().border_color(white));
        let place = self.look.square.clone();
        let square = div()
            .id("accent-square")
            .relative()
            .w(px(SQUARE.0))
            .h(px(SQUARE.1))
            .rounded(theme::radius_lg())
            .bg(pure)
            .cursor(CursorStyle::Crosshair)
            .child(fade(white, 90.))
            .child(fade(black, 0.))
            .child(marker)
            .on_prepaint(move |b, _, _| place.set(b))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    let b = this.look.square.get();
                    this.drag_square(ev.position, b, window, cx);
                }),
            )
            .on_drag(SquareDrag, |d, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| d.clone())
            })
            .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<SquareDrag>, window, cx| {
                this.drag_square(ev.event.position, ev.bounds, window, cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.commit_accent(cx)))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.commit_accent(cx)),
            );
        div()
            .w(px(SQUARE.0))
            .flex()
            .flex_col()
            .gap_3()
            .child(square)
            .child(strip_slider(&self.look.hue, WHEEL.with(Arc::clone), pure, cx))
            .child(
                Input::new(&self.look.hex)
                    .prefix(
                        div()
                            .size(px(14.))
                            .flex_none()
                            .rounded(theme::radius_sm())
                            .border_1()
                            .border_color(cx.theme().foreground.opacity(0.15))
                            .bg(colour),
                    )
                    .rounded(theme::radius_lg()),
            )
            .into_any_element()
    }

    /// A face row: its list, and the field a family is typed into while it sits on Custom.
    fn font_row(
        &mut self,
        preset: &str,
        i: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Row {
        let (_, title, hint) = FONT_ROWS[i];
        let row =
            Row::new(title).hint(hint).wide_desc().control(self.font_select(preset, i, window, cx));
        if !self.look.fonts[i].custom {
            return row;
        }
        let typed = self.look.fonts[i].input.read(cx).value().trim().to_lowercase();
        let missing = !typed.is_empty() && {
            let installed = self
                .look
                .installed
                .get_or_insert_with(|| Rc::new(cx.text_system().all_font_names()))
                .clone();
            !installed.iter().any(|f| f.to_lowercase() == typed)
        };
        let muted = cx.theme().muted_foreground;
        row.below(
            div().child(Input::new(&self.look.fonts[i].input).rounded(theme::radius_4xl())).when(
                missing,
                |d| {
                    d.child(
                        div()
                            .mt(px(6.))
                            .text_xs()
                            .text_color(muted)
                            .child(t("settings.themes.font_not_installed")),
                    )
                },
            ),
        )
    }

    /// The face drawn in row `i` now: the user's own, else the preset's.
    fn face_now(&self, preset: &str, i: usize) -> Option<String> {
        let saved = theme::custom();
        let mine = if i == 0 { saved.sans } else { saved.heading };
        mine.or_else(|| {
            let (sans, heading) = theme::preset_faces(preset);
            let face = if i == 0 { sans } else { heading.or(sans) };
            Some(face.unwrap_or(SYSTEM).to_owned())
        })
    }

    /// The face list (`fontSelect`): each face named in itself, then Custom.
    fn font_select(
        &mut self,
        preset: &str,
        i: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.look.font_open == Some(i);
        let custom = self.look.fonts[i].custom;
        let now = self.face_now(preset, i).unwrap_or_else(|| SYSTEM.to_owned());
        let label = if custom {
            t("common.custom")
        } else if now == SYSTEM {
            t("settings.themes.mode_system")
        } else {
            now.clone()
        };
        let turn = motion::follow(
            ("font-turn", i),
            open,
            motion::normal(cx),
            motion::moving(cx),
            true,
            window,
            cx,
        );
        let theme = cx.theme();
        let (fg, muted, input) = (theme.foreground, theme.muted_foreground, theme.input);
        let variant = ButtonCustomVariant::new(cx)
            .color(input.opacity(0.3))
            .foreground(fg)
            .hover(input.opacity(0.5))
            .active(input.opacity(0.5));
        let trigger = widgets::button(("font-select", i))
            .custom(variant)
            .h_9()
            .w(px(176.))
            .px_3()
            .border_1()
            .border_color(input)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_family(family(&now))
                            .child(label),
                    )
                    .child(
                        widgets::icon("ArrowDown01Icon")
                            .size_4()
                            .flex_none()
                            .text_color(muted)
                            .with_transformation(gpui::Transformation::rotate(gpui::Radians(
                                std::f32::consts::PI * turn,
                            ))),
                    ),
            );
        let (open_view, list_view) = (cx.entity().downgrade(), cx.entity().downgrade());
        let preset = preset.to_owned();
        Popover::new(("font-list", i))
            .anchor(Anchor::TopRight)
            .open(open)
            .on_open_change(move |open, _, cx| {
                let open = *open;
                let _ = open_view.update(cx, |this, cx| {
                    this.look.font_open = open.then_some(i);
                    this.look.picking = false;
                    cx.notify();
                });
            })
            .trigger(trigger)
            .p_1()
            .rounded(theme::radius_xl())
            .content(move |_, window, cx| {
                list_view
                    .update(cx, |this, cx| this.font_list(&preset, i, window, cx))
                    .unwrap_or_else(|_| Empty.into_any_element())
            })
            .into_any_element()
    }

    fn font_list(
        &mut self,
        preset: &str,
        row: usize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let custom = self.look.fonts[row].custom;
        let now = self.face_now(preset, row);
        let view = cx.entity().downgrade();
        let item =
            |n: usize,
             label: String,
             face: SharedString,
             on: bool,
             pick: Rc<dyn Fn(&mut Settings, &mut Window, &mut Context<Settings>)>| {
                let view = view.clone();
                motion::hovered(("font-item", row * 1000 + n), move |h, _, cx| {
                    let theme = cx.theme();
                    let (fg, wash) = (theme.foreground, theme.accent);
                    let el = div()
                        .id(("font-item", row * 1000 + n))
                        .h_8()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .rounded(theme::radius_md())
                        .bg(wash.opacity(h.t))
                        .cursor_pointer()
                        .text_sm()
                        .child(div().flex_1().min_w_0().truncate().font_family(face).child(label))
                        .when(on, |d| {
                            d.child(widgets::icon("Tick02Icon").size_4().flex_none().text_color(fg))
                        })
                        .on_click(move |_, window, cx| {
                            let pick = pick.clone();
                            let _ = view.update(cx, |this, cx| {
                                this.look.font_open = None;
                                pick(this, window, cx);
                                cx.notify();
                            });
                        });
                    h.track(el).into_any_element()
                })
                .into_any_element()
            };
        let key = FONT_ROWS[row].0;
        let preset = preset.to_owned();
        let muted = cx.theme().muted_foreground;
        let bundled = theme::bundled_faces().count() + 1;
        let mut items: Vec<AnyElement> = Vec::new();
        for (n, name) in choices().into_iter().enumerate() {
            // The loaded files follow the bundled faces under their own heading (`your_fonts`).
            if n == bundled {
                items.push(
                    div()
                        .px_2()
                        .pt_2()
                        .pb_1()
                        .text_xs()
                        .text_color(muted)
                        .child(t("settings.themes.your_fonts"))
                        .into_any_element(),
                );
            }
            let label =
                if name == SYSTEM { t("settings.themes.mode_system") } else { name.clone() };
            let on = !custom && now.as_deref() == Some(name.as_str());
            let face = family(&name);
            items.push(item(
                n,
                label,
                face,
                on,
                Rc::new(move |this: &mut Settings, _, cx| {
                    this.look.fonts[row].custom = false;
                    // A typed family still waiting to save would overwrite this pick.
                    this.look.fonts[row].typed += 1;
                    this.save(key, &name, cx);
                }),
            ));
        }
        items.push(div().my_1().h(px(1.)).bg(cx.theme().border).into_any_element());
        items.push(item(
            999,
            t("settings.themes.custom_font"),
            cx.theme().font_family.clone(),
            custom,
            Rc::new(move |this: &mut Settings, window, cx| {
                this.look.fonts[row].custom = true;
                let name = this.face_now(&preset, row).filter(|n| n != SYSTEM).unwrap_or_default();
                let input = this.look.fonts[row].input.clone();
                input.update(cx, |s, cx| {
                    s.set_value(name, window, cx);
                    s.focus(window, cx);
                });
            }),
        ));
        // Loaded files can make the list taller than the window.
        div()
            .id(("font-items", row))
            .w(px(176.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .children(items)
            .into_any_element()
    }

    /// Load font from file: the button, then each loaded file named in its own face, with its
    /// remove.
    fn font_files(&mut self, cx: &mut Context<Self>) -> Row {
        let view = cx.entity().downgrade();
        let add = rows::outline("add-font", t("settings.themes.add_font"), move |_, _, cx| {
            let _ = view.update(cx, |this, cx| this.pick_font_files(cx));
        });
        let row = Row::new("settings.themes.load_font_file")
            .hint("settings.themes.load_font_file_hint_native")
            .wide_desc()
            .control(add);
        let files = theme::user_font_files();
        if files.is_empty() {
            return row;
        }
        let muted = cx.theme().muted_foreground;
        let view = cx.entity().downgrade();
        let lines = files.into_iter().enumerate().map(|(i, (face, path))| {
            let file =
                path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            let view = view.clone();
            let label = tf("a11y.remove_font", &[("name", &face)]);
            rows::inset(cx)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .child(
                            div()
                                .flex_none()
                                .max_w(relative(0.6))
                                .truncate()
                                .text_sm()
                                .font_family(SharedString::from(face.clone()))
                                .child(face),
                        )
                        // Two files of one family (Regular and Bold) read apart by their names.
                        .child(div().min_w_0().truncate().text_xs().text_color(muted).child(file)),
                )
                .child(widgets::icon_button(
                    ("remove-font", i),
                    "Cancel01Icon",
                    14.,
                    label,
                    muted,
                    cx,
                    move |_, window, cx| {
                        let path = path.clone();
                        let _ =
                            view.update(cx, |this, cx| this.remove_font_file(&path, window, cx));
                    },
                ))
        });
        row.below(div().flex().flex_col().gap(px(6.)).children(lines))
    }

    fn pick_font_files(&mut self, cx: &mut Context<Self>) {
        // shortcut: the dialog cannot filter by type here; a file that is not a font is refused
        // after the pick, with a toast naming it.
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t("settings.themes.load_font_dialog").into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match picked.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Err(e)) => {
                    let msg = e.to_string();
                    cx.update(|cx| toast::error(cx, msg));
                    return;
                }
                _ => return,
            };
            let _ = this.update(cx, |this, cx| {
                // The typed-face check reads the system's families once; a loaded one joins them.
                this.look.installed = None;
                for path in paths {
                    match theme::add_font_file(&path, cx) {
                        Ok(face) => {
                            toast::success(cx, tf("toasts.font_loaded", &[("name", &face)]))
                        }
                        Err(e) => toast::error(cx, e),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Drop a loaded file. A row drawn in its family, gone with it, goes back to the preset's.
    fn remove_font_file(
        &mut self,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(gone) = theme::remove_font_file(path) {
            for (i, (key, _, _)) in FONT_ROWS.iter().enumerate() {
                if self.state.db.get_setting(key).as_deref() == Some(gone.as_str()) {
                    self.state.db.set_setting(key, "");
                    let f = &mut self.look.fonts[i];
                    f.custom = false;
                    f.typed += 1;
                    f.input.update(cx, |s, cx| s.set_value("", window, cx));
                }
            }
            theme::apply_saved(&self.state.db, cx);
        }
        cx.notify();
    }

    /// The preview beside the rows (`ThemeMock.svelte` in its aside): the app in miniature, in the
    /// palette a drag in progress would make, and the reset of every override.
    pub(super) fn preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut custom = theme::custom();
        let d = &self.look.draft;
        if let Some(a) = &d.accent {
            custom.accent = Some(a.clone());
        }
        custom.hue = d.hue.or(custom.hue);
        custom.radius = d.radius.or(custom.radius);
        let dark = cx.theme().is_dark();
        let p = theme::palette(&self.preset(), dark, &custom).over_paper(dark);
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let untouched = theme::custom() == Custom::default();
        let view = cx.entity().downgrade();
        let reset = rows::outline("reset-look", t("common.reset"), move |_, window, cx| {
            let _ = view.update(cx, |this, cx| this.reset_all(window, cx));
        })
        .icon(Icon::new(Hi("ArrowTurnBackwardIcon")))
        .disabled(untouched)
        .when(untouched, |b| b.cursor_default());
        let note =
            |key: &str| div().text_xs().line_height(px(19.5)).text_color(muted).child(t(key));
        div()
            .w(px(352.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap_3()
            .border_l_1()
            // Material You's aside is in the sidebar's colour with no rule (D130).
            .map(|d| match crate::theme::extra(cx).material {
                true => d.border_color(theme.transparent).bg(theme.sidebar),
                false => d.border_color(border).bg(theme.muted.opacity(0.3)),
            })
            .px_5()
            .py_5()
            .child(rows::label(t("settings.themes.preview"), cx).mb_0())
            .child(mock(&p, cx))
            .child(note("settings.themes.preview_hint"))
            .child(
                div()
                    .mt_auto()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(6.))
                    .child(reset)
                    .child(note("settings.themes.reset_theme_hint")),
            )
            .into_any_element()
    }

    /// Every override dropped; the preset stays.
    fn reset_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for key in [
            theme::ACCENT_KEY,
            theme::HUE_KEY,
            theme::RADIUS_KEY,
            theme::SANS_KEY,
            theme::HEADING_KEY,
            theme::MATERIAL_SCHEME_KEY,
        ] {
            self.state.db.set_setting(key, "");
        }
        theme::apply_saved(&self.state.db, cx);
        for f in &mut self.look.fonts {
            f.custom = false;
            f.typed += 1;
            f.input.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.look.close_popups();
        self.reseat(window, cx);
        cx.notify();
    }

    /// A switch the window's panels hold (`settings.themes.<name>`, kept under `key`): a player
    /// view one, or the artwork's colours. The window follows it at once, and it is kept for the
    /// next launch.
    fn layout_switch(
        &self,
        key: &'static str,
        name: &str,
        get: fn(&Panels) -> bool,
        set: fn(&mut Panels, bool),
        cx: &mut Context<Self>,
    ) -> Row {
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let on = get(cx.global::<Ui>().panels.read(cx));
        let switch = rows::switch(format!("layout-{name}"), on, move |on, _, cx| {
            st.db.set_setting(key, if on { "1" } else { "0" });
            cx.global::<Ui>().panels.clone().update(cx, |p, cx| {
                set(p, on);
                cx.notify();
            });
            // Pages that read a switch in render without observing `Panels` (a playlist's header
            // blur) draw again too.
            cx.refresh_windows();
            redraw(&view, cx);
        });
        Row::new(format!("settings.themes.{name}"))
            .hint(&format!("settings.themes.{name}_hint"))
            .wide_desc()
            .control(switch)
    }

    /// Liked Music or On Repeat kept out of sight. The library notifies, so every list drawn from it
    /// (sidebar, Library, Home) lays out again.
    fn hide_switch(&self, key: &'static str, name: &str, cx: &mut Context<Self>) -> Row {
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let (liked, repeat) = crate::model::hiding();
        let on = if key == HIDE_LIKED_KEY { liked } else { repeat };
        let switch = rows::switch(format!("hide-{name}"), on, move |on, _, cx| {
            st.db.set_setting(key, if on { "1" } else { "0" });
            crate::model::set_hidden(key, on);
            cx.global::<Ui>().library.clone().update(cx, |_, cx| cx.notify());
            redraw(&view, cx);
        });
        Row::new(format!("settings.themes.{name}"))
            .hint(&format!("settings.themes.{name}_hint"))
            .wide_desc()
            .control(switch)
    }

    /// The line being sung under the stage's cover, and its romanized reading while it is on.
    /// Both belong to the new layout, so the classic one greys them out (the web leaves the first
    /// live there, a switch that does nothing).
    fn cover_lyric(&self, cx: &mut Context<Self>) -> Vec<Row> {
        use super::super::lyrics::{Prefs, COVER_ROMAN_KEY};
        let p = cx.global::<Ui>().panels.read(cx);
        let (on, classic) = (p.cover, p.classic);
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let cover = rows::switch("layout-cover_lyric", on, move |on, _, cx| {
            st.db.set_setting(COVER_KEY, if on { "1" } else { "0" });
            cx.global::<Ui>().panels.clone().update(cx, |p, cx| {
                p.cover = on;
                cx.notify();
            });
            redraw(&view, cx);
        })
        .disabled(classic);
        let mut out = vec![Row::new("settings.themes.cover_lyric")
            .hint("settings.themes.cover_lyric_hint")
            .wide_desc()
            .control(cover)];
        if on {
            let roman = Prefs::current(&self.state.db, cx).cover_romanized;
            let (st, view) = (self.state.clone(), cx.entity().downgrade());
            let switch = rows::switch("layout-cover_lyric_romanized", roman, move |on, _, cx| {
                st.db.set_setting(COVER_ROMAN_KEY, if on { "1" } else { "0" });
                let prefs = Prefs { cover_romanized: on, ..Prefs::current(&st.db, cx) };
                cx.set_global(prefs);
                redraw(&view, cx);
            })
            .disabled(classic);
            out.push(
                Row::new("settings.themes.cover_lyric_romanized")
                    .hint("settings.themes.cover_lyric_romanized_hint")
                    .wide_desc()
                    .control(switch),
            );
        }
        out
    }

    /// Theater mode's clock (`theaterClock`), and its corner and format while it is on.
    fn clock(&self, cx: &mut Context<Self>) -> Vec<Row> {
        use super::super::theater::{CLOCK_FORMAT_KEY, CLOCK_KEY, CLOCK_SIDE_KEY};
        let on = self.state.db.get_setting(CLOCK_KEY).as_deref() == Some("1");
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let switch = rows::switch("theater-clock", on, move |on, _, cx| {
            st.db.set_setting(CLOCK_KEY, if on { "1" } else { "0" });
            redraw(&view, cx);
        });
        let mut out = vec![Row::new("settings.themes.theater_clock")
            .hint("settings.themes.theater_clock_hint")
            .wide_desc()
            .control(switch)];
        if !on {
            return out;
        }
        let choice = |key: &'static str,
                      fallback: &str,
                      name: &str,
                      ids: &[&'static str],
                      cx: &Context<Self>| {
            let current = self.state.db.get_setting(key).unwrap_or_else(|| fallback.into());
            let items = ids
                .iter()
                .map(|id| (*id, t(&format!("settings.themes.{name}_{id}")), None))
                .collect();
            let (st, view) = (self.state.clone(), cx.entity().downgrade());
            rows::picker(key, items, &current, move |v, _, cx| {
                st.db.set_setting(key, v);
                redraw(&view, cx);
            })
        };
        out.push(Row::new("settings.themes.theater_clock_side").control(choice(
            CLOCK_SIDE_KEY,
            "right",
            "theater_clock",
            &["left", "right"],
            cx,
        )));
        out.push(Row::new("settings.themes.theater_clock_format").control(choice(
            CLOCK_FORMAT_KEY,
            "auto",
            "theater_clock_format",
            &["auto", "12", "24"],
            cx,
        )));
        out
    }
}

/// No rebuild: the kit's theme update repaints every view, cached ones included, and a rebuild
/// would make Home fetch its shelves again.
pub(super) fn set_theme(state: &AppState, key: &str, value: &str, cx: &mut App) {
    state.db.set_setting(key, value);
    theme::apply_saved(&state.db, cx);
}

/// The family a font list choice draws in.
fn family(name: &str) -> SharedString {
    if name == SYSTEM {
        ".SystemUIFont".into()
    } else {
        SharedString::from(name.to_owned())
    }
}

/// The square being dragged.
#[derive(Clone)]
struct SquareDrag;

impl Render for SquareDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

#[derive(Clone, Copy)]
pub(in crate::ui) enum Face {
    Colour(Hsla),
    Wheel,
}

/// A round swatch `side` px across, ringed while chosen (`ring-2 ring-offset-2`) with a tick on it, the ring
/// fading in on hover too. `pick` None: a face for a button that takes the click itself.
pub(in crate::ui) fn swatch(
    id: impl Into<gpui::ElementId>,
    side: f32,
    face: Face,
    on: bool,
    pick: Option<impl Fn(&mut Window, &mut App) + 'static>,
) -> impl IntoElement {
    let id: gpui::ElementId = id.into();
    motion::hovered(id.clone(), move |h, window, cx| {
        let sel = motion::follow(
            motion::key(id.clone(), "sel"),
            on,
            motion::fast(cx),
            motion::enter(cx),
            false,
            window,
            cx,
        );
        let fg = cx.theme().foreground;
        let ring = (0.6 * sel).max(0.25 * h.t);
        let (fill, tick) = match face {
            Face::Colour(c) => (Some(c), theme::on_accent(c)),
            Face::Wheel => (None, gpui::white()),
        };
        let mark = if matches!(face, Face::Wheel) { "PlusSignIcon" } else { "Tick02Icon" };
        let mark_shown = if mark == "PlusSignIcon" { 1. } else { sel };
        let el = div()
            .id(id.clone())
            .relative()
            .size(px(side))
            .flex_none()
            .rounded_full()
            .cursor_pointer()
            .map(|d| match fill {
                Some(c) => d.bg(c),
                None => d.child(
                    img(ImageSource::Render(DISC.with(Arc::clone)))
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                ),
            })
            .child(
                div()
                    .absolute()
                    .top(px(-4.))
                    .left(px(-4.))
                    .size(px(side + 8.))
                    .rounded_full()
                    .border_2()
                    .border_color(fg.opacity(ring)),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(mark_shown)
                    .child(widgets::icon(mark).size(px(side / 2.)).text_color(tick)),
            )
            .when_some(pick, |d, pick| d.on_click(move |_, window, cx| pick(window, cx)));
        h.track(el).into_any_element()
    })
}

/// A slider over a picture of what it picks (the hue, the tint), its thumb a ring filled with the
/// colour under it.
fn strip_slider(
    state: &Entity<SliderState>,
    track: Arc<RenderImage>,
    fill: Hsla,
    cx: &App,
) -> impl IntoElement {
    let pct = state.read(cx).percentage().end;
    // Material You's thumb is its 6x22 pill bordered in the card's colour (D130), still filled with
    // the colour it sits on, and its track 12px tall.
    let material = crate::theme::extra(cx).material;
    let card = Hsla { a: 1., ..crate::theme::extra(cx).card };
    BaseSlider::new(state).flex().w_full().items_center().child(
        SliderTrack::new(state).flex().items_center().h_6().w_full().child(
            SliderIndicator::new(state)
                .relative()
                .w_full()
                .h(px(if material { 12. } else { 10. }))
                .child(
                    img(ImageSource::Render(track))
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded_full()
                        .object_fit(ObjectFit::Fill),
                )
                .child(if material {
                    SliderThumb::new(state)
                        .absolute()
                        .top(px(-5.))
                        .left(relative(pct))
                        .ml(px(-3.))
                        .w(px(6.))
                        .h(px(22.))
                        .rounded_full()
                        .border_2()
                        .border_color(card)
                        .cursor_pointer()
                        .bg(fill)
                } else {
                    SliderThumb::new(state)
                        .absolute()
                        .top(px(-4.))
                        .left(relative(pct))
                        .ml(px(-9.))
                        .size(px(18.))
                        .rounded_full()
                        .border_1()
                        .border_color(gpui::black().opacity(0.35))
                        .cursor_pointer()
                        .child(
                            div()
                                .size_full()
                                .rounded_full()
                                .border_2()
                                .border_color(gpui::white())
                                .bg(fill),
                        )
                }),
        ),
    )
}

thread_local! {
    /// Every hue, left to right.
    static WHEEL: Arc<RenderImage> = strip(|t| hsv_rgb(t * 360., 1., 1.));
    /// The tint's hues as a shade of grey can carry them (`TINT_TRACK`, here a true oklch sweep
    /// rather than the web's stops every 30 degrees).
    static TINT: Arc<RenderImage> = strip(|t| {
        let c = Rgba::from(oklch(0.72, 0.1, t * 360.));
        [c.r, c.g, c.b]
    });
    /// The picker's swatch before a colour is picked: a hue wheel, drawn at twice its size.
    static DISC: Arc<RenderImage> = disc(56);
}

fn strip(colour: impl Fn(f32) -> [f32; 3]) -> Arc<RenderImage> {
    const W: u32 = 512;
    room::render(W, 2, |i| {
        let [r, g, b] = colour(((i as u32 % W) as f32 + 0.5) / W as f32);
        [r * 255., g * 255., b * 255., 255.]
    })
}

/// `conic-gradient(red, yellow, lime, aqua, blue, magenta, red)` in a circle, edges smoothed.
fn disc(side: u32) -> Arc<RenderImage> {
    let half = side as f32 / 2.;
    room::render(side, side, |i| {
        let (x, y) = ((i as u32 % side) as f32 + 0.5 - half, (i as u32 / side) as f32 + 0.5 - half);
        let a = (half - x.hypot(y)).clamp(0., 1.);
        let deg = x.atan2(-y).to_degrees().rem_euclid(360.);
        let [r, g, b] = hsv_rgb(deg, 1., 1.);
        [r * 255., g * 255., b * 255., a * 255.]
    })
}

/// The miniature: sidebar, a heading, a shelf of cards and the player bar, in `p`, sized off a
/// 10px em as the web's, its corners scaled down so a small card does not read as a pill.
fn mock(p: &theme::Palette, cx: &App) -> AnyElement {
    const K: f32 = 0.7;
    const W: f32 = 312.;
    let r = p.radius;
    let song = cx.global::<Ui>().playback.read(cx).now.clone();
    let (title, artist) = song.as_ref().map_or_else(
        || ("Higher Ground".to_owned(), "Nova Sky".to_owned()),
        |s| (s.title.clone(), s.artists.clone()),
    );
    let cover = match &song {
        Some(s) => widgets::cover(s, 26., px(r * K), 120, cx),
        None => div().size(px(26.)).flex_none().rounded(px(r * K)).bg(p.muted).into_any_element(),
    };
    let nav = |on: bool, short: bool| {
        div()
            .h(px(if on { 14. } else { 7. }))
            .when(short, |d| d.w(relative(0.65)))
            .rounded(px(r * K))
            .bg(if on { p.sidebar_accent } else { p.muted_foreground.opacity(0.35) })
    };
    // (W - 1px border) × 76%, less the main column's padding and the shelf's gaps, in three.
    let card_w = ((W - 2.) * 0.76 - 24. - 16.) / 3.;
    let card = || {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(5.))
            .p(px(6.))
            .border_1()
            .border_color(p.border)
            .rounded(px(r * K * 1.4))
            .bg(p.card)
            .child(div().h(px(card_w - 14.)).rounded(px(r * K)).bg(p.muted))
            .child(div().h(px(5.5)).rounded_full().bg(p.muted_foreground.opacity(0.45)))
            .child(
                div()
                    .h(px(5.5))
                    .w(relative(0.6))
                    .rounded_full()
                    .bg(p.muted_foreground.opacity(0.25)),
            )
    };
    let hour = chrono::Timelike::hour(&chrono::Local::now());
    let greeting = t(match hour {
        0..5 => "home.good_night",
        5..12 => "home.good_morning",
        12..18 => "home.good_afternoon",
        _ => "home.good_evening",
    });
    div()
        .w(px(W))
        .h(px(W * 10. / 16.))
        .flex_none()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(r * 1.6))
        .border_1()
        .border_color(p.border)
        .bg(p.background)
        .text_color(p.foreground)
        .font_family(p.sans.clone())
        .text_size(px(10.))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(
                    div()
                        .w(relative(0.24))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(7.))
                        .px(px(9.))
                        .py(px(10.))
                        .bg(p.sidebar)
                        .border_r_1()
                        .border_color(p.sidebar_border)
                        .child(div().size(px(14.)).mb(px(4.)).rounded_full().bg(p.primary))
                        .child(nav(true, false))
                        .child(nav(false, false))
                        .child(nav(false, true))
                        .child(nav(false, false)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(9.))
                        .overflow_hidden()
                        .px(px(12.))
                        .py(px(11.))
                        // `.main > * { flex-shrink: 0 }`: the shelf runs off the bottom, as a page
                        // that scrolls on.
                        .child(
                            div()
                                .flex_none()
                                .truncate()
                                .font_family(p.heading.clone())
                                .text_size(px(14.5))
                                .line_height(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(greeting),
                        )
                        .child(
                            div().flex_none().flex().child(
                                div()
                                    .px(px(10.))
                                    .py(px(3.5))
                                    .rounded(px(r * 2.6 * K))
                                    .bg(p.primary)
                                    .text_color(p.primary_foreground)
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t("common.play_all")),
                            ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .gap(px(8.))
                                .child(card())
                                .child(card())
                                .child(card()),
                        ),
                ),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(12.))
                .py(px(8.))
                .border_t_1()
                .border_color(p.border)
                .bg(p.card)
                .child(cover)
                .child(
                    div()
                        .w(relative(0.26))
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.5))
                        .line_height(px(11.5))
                        .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(8.5))
                                .text_color(p.muted_foreground)
                                .child(artist),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .h(px(4.5))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(p.muted)
                        .child(div().w(relative(0.38)).h_full().rounded_full().bg(p.primary)),
                )
                .child(div().size(px(22.)).flex_none().rounded_full().bg(p.primary)),
        )
        .into_any_element()
}

fn hex_of(rgb: [f32; 3]) -> String {
    let [r, g, b] = rgb.map(|c| (c.clamp(0., 1.) * 255.).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// `#rrggbb`, the hash optional, as typed.
fn rgb_of(text: &str) -> Option<[f32; 3]> {
    let hex = text.strip_prefix('#').unwrap_or(text);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some([(v >> 16) & 255, (v >> 8) & 255, v & 255].map(|c| c as f32 / 255.))
}

fn hsla_of([r, g, b]: [f32; 3]) -> Hsla {
    Rgba { r, g, b, a: 1. }.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_hsv_round_trip() {
        for hex in ACCENTS {
            let rgb = rgb_of(hex).unwrap();
            let (h, s, v) = rgb_hsv(rgb);
            assert_eq!(hex_of(hsv_rgb(h, s, v)), hex);
        }
        assert_eq!(hex_of(hsv_rgb(0., 1., 1.)), "#ff0000");
        assert_eq!(hex_of(hsv_rgb(120., 1., 1.)), "#00ff00");
        assert_eq!(rgb_of("12345"), None);
        assert_eq!(rgb_of("+12345"), None);
        assert!(rgb_of("E11D48").is_some());
    }
}

/// Interface scale (the web's `zoomStepper`): a step either way, the size between them, which goes
/// back to 100% when clicked. A step the screen has no room for is greyed out and says so (D103).
/// No bubble here: the row shows the size itself.
fn zoom_row(window: &Window, cx: &App) -> Row {
    use super::super::zoom;
    let level = zoom::drawn(window, cx);
    let (grow, shrink) = (zoom::can_grow(window, cx), !zoom::at_smallest(window, cx));
    let colors = cx.theme();
    let fg = colors.foreground;
    let step = |id: &'static str, icon: &'static str, label: String, by: i32, on: bool| {
        widgets::icon_button(id, icon, 14., label, fg, cx, move |_, window, cx| {
            zoom::change(by, window, cx);
        })
        .size(px(28.))
        .rounded(theme::radius_md())
        .disabled(!on)
        .when(!on, |b| b.cursor_default())
    };
    let more =
        if grow { t("dialogs.shortcuts.zoom_in") } else { t("settings.themes.zoom_screen_limit") };
    Row::new("settings.themes.zoom").hint("settings.themes.zoom_hint").control(
        div()
            .flex()
            .flex_none()
            .items_center()
            .p(px(2.))
            .rounded(theme::radius_lg())
            .bg(colors.muted)
            .child(step("zoom-out", "MinusSignIcon", t("dialogs.shortcuts.zoom_out"), -1, shrink))
            .child(
                widgets::button("zoom-level")
                    .custom(widgets::ghost(fg, cx))
                    .label(zoom::percent(level))
                    .h(px(28.))
                    .w(px(56.))
                    .rounded(theme::radius_md())
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .tooltip(t("dialogs.shortcuts.reset_zoom"))
                    .on_click(|_, window, cx| zoom::set(1., window, cx)),
            )
            .child(step("zoom-in", "PlusSignIcon", more, 1, grow)),
    )
}
