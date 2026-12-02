//! Settings, the first beta's few (`SettingsDialog.svelte`): the language, the theme and light or
//! dark, the audio quality. A centred dialog over the window, like the web UI's.

use std::sync::Arc;

use gpui::{div, prelude::*, px, App, Context, FontWeight, SharedString, Window};
use gpui_component::button::Button;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Icon};
use limusic_core::state::AppState;

use super::tracks::Hi;
use super::widgets::icon;
use crate::i18n::{self, t};
use crate::theme;

const QUALITIES: [(&str, &str); 3] = [
    ("LOW", "settings.playback.quality_low"),
    ("AUTO", "settings.playback.quality_auto"),
    ("HIGH", "settings.playback.quality_high"),
];

const MODES: [(&str, &str, &str); 3] = [
    ("light", "settings.themes.mode_light", "Sun01Icon"),
    ("dark", "settings.themes.mode_dark", "Moon02Icon"),
    ("system", "settings.themes.mode_system", "ComputerIcon"),
];

pub struct SettingsView {
    state: Arc<AppState>,
}

/// Something the window draws changed (the language, the theme): every view is made again.
pub struct Redraw;

impl gpui::EventEmitter<Redraw> for SettingsView {}

impl SettingsView {
    pub(super) fn new(state: Arc<AppState>) -> Self {
        SettingsView { state }
    }

    fn setting(&self, key: &str) -> Option<String> {
        self.state.db.get_setting(key)
    }

    fn set_locale(&mut self, id: &str, cx: &mut Context<Self>) {
        self.state.db.set_setting("locale", id);
        // YouTube answers in it too (#274), as the Tauri app's `set_setting` does.
        self.state.it.set_locale(id);
        i18n::init(Some(id));
        cx.emit(Redraw);
    }

    fn set_theme(&mut self, preset: Option<&str>, mode: Option<&str>, cx: &mut Context<Self>) {
        if let Some(p) = preset {
            self.state.db.set_setting(theme::THEME_KEY, p);
        }
        if let Some(m) = mode {
            self.state.db.set_setting(theme::MODE_KEY, m);
        }
        let preset = self.setting(theme::THEME_KEY).unwrap_or_else(|| "default".into());
        let dark = theme::is_dark(self.setting(theme::MODE_KEY).as_deref(), cx);
        theme::apply(&preset, dark, cx);
        cx.emit(Redraw);
    }

    fn set_quality(&mut self, q: &str, cx: &mut Context<Self>) {
        self.state.db.set_setting("quality", q);
        // Cached stream URLs are keyed by video only: drop them so every song takes the new one.
        self.state.clear_caches();
        cx.notify();
    }

    /// A row of choices, one lit (the web UI's segmented pickers).
    fn segments(
        &self,
        key: &'static str,
        items: Vec<(String, String, Option<&'static str>)>,
        current: &str,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, &str, &mut Context<Self>) + Clone + 'static,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (fg, muted, on_bg, border, track) =
            (theme.foreground, theme.muted_foreground, theme.background, theme.border, theme.muted);
        div().p_1().flex().gap_1().rounded(theme::radius_lg()).bg(track).children(
            items.into_iter().map(|(id, label, icon_name)| {
                let on = id == current;
                let pick = pick.clone();
                div()
                    .id(SharedString::from(format!("{key}-{id}")))
                    .px_3()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .rounded(theme::radius_md())
                    .text_sm()
                    .cursor_pointer()
                    .text_color(if on { fg } else { muted })
                    .when(on, |d| d.bg(on_bg).border_1().border_color(border).shadow_sm())
                    .on_click(cx.listener(move |this, _, _, cx| pick(this, &id, cx)))
                    .when_some(icon_name, |d, name| {
                        d.child(icon(name).size(px(16.)).text_color(if on { fg } else { muted }))
                    })
                    .child(label)
            }),
        )
    }

    /// A titled group of rows (`GROUP` + `CARD` in SettingsDialog.svelte).
    fn group(title: String, rows: Vec<gpui::AnyElement>, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(title.to_uppercase()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(theme::radius_xl())
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme::extra(cx).card)
                    .children(rows),
            )
    }

    fn row(
        title: String,
        hint: Option<String>,
        control: impl IntoElement,
        cx: &App,
    ) -> gpui::AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .px_4()
            .py_3()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                    .when_some(hint, |d, h| d.child(div().text_xs().text_color(muted).child(h))),
            )
            .child(control)
            .into_any_element()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = i18n::current(self.setting("locale").as_deref());
        let languages = i18n::locales();
        let shown = languages.iter().find(|(id, _, _)| *id == locale).map_or("English", |l| l.1);
        let me = cx.entity().downgrade();
        let language = Button::new("language")
            .outline()
            .label(shown.to_owned())
            .icon(Icon::new(Hi("ArrowDown01Icon")))
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.max_h(px(360.)).scrollable(true);
                for (id, native, english) in &languages {
                    let me = me.clone();
                    let id = *id;
                    let label = if native == english {
                        native.to_string()
                    } else {
                        format!("{native} ({english})")
                    };
                    menu = menu.item(PopupMenuItem::new(label).checked(id == locale).on_click(
                        move |_, _, cx| {
                            let _ = me.update(cx, |this, cx| this.set_locale(id, cx));
                        },
                    ));
                }
                menu
            });

        let preset = self.setting(theme::THEME_KEY).unwrap_or_else(|| "default".into());
        let mode = self.setting(theme::MODE_KEY).unwrap_or_else(|| "dark".into());
        let presets = theme::PRESETS
            .iter()
            .map(|(id, label)| (id.to_string(), label.to_string(), None))
            .collect::<Vec<_>>();
        let modes =
            MODES.iter().map(|(id, key, icon)| (id.to_string(), t(key), Some(*icon))).collect();
        let quality = self.setting("quality").unwrap_or_else(|| "HIGH".into());
        let qualities = QUALITIES.iter().map(|(id, key)| (id.to_string(), t(key), None)).collect();

        let theme_rows = vec![
            Self::row(
                t("settings.sections.theme"),
                None,
                div().flex().flex_wrap().justify_end().max_w(px(380.)).child(self.segments(
                    "preset",
                    presets,
                    &preset,
                    cx,
                    |this, id, cx| this.set_theme(Some(id), None, cx),
                )),
                cx,
            ),
            Self::row(
                t("settings.themes.mode"),
                Some(t("settings.themes.mode_hint")),
                self.segments("mode", modes, &mode, cx, |this, id, cx| {
                    this.set_theme(None, Some(id), cx)
                }),
                cx,
            ),
        ];
        let body = div()
            .flex()
            .flex_col()
            .gap_6()
            .child(Self::group(
                t("settings.sections.language"),
                vec![Self::row(
                    t("settings.general.language"),
                    Some(t("settings.general.language_hint")),
                    language,
                    cx,
                )],
                cx,
            ))
            .child(Self::group(t("settings.tabs.themes"), theme_rows, cx))
            .child(Self::group(
                t("settings.sections.audio"),
                vec![Self::row(
                    t("settings.playback.audio_quality"),
                    Some(t("settings.playback.audio_quality_hint")),
                    self.segments("quality", qualities, &quality, cx, |this, q, cx| {
                        this.set_quality(q, cx)
                    }),
                    cx,
                )],
                cx,
            ));
        div().id("settings-body").size_full().overflow_y_scroll().p_6().child(body)
    }
}
