//! Settings ▸ Appearance (`AppearanceSettings.svelte`): the theme, light or dark, the player view
//! and theater mode's clock.

use std::sync::Arc;

use gpui::{div, prelude::*, px, App, Context, FontWeight, Subscription, Window};
use gpui_component::ActiveTheme as _;
use limusic_core::state::AppState;

use super::super::now::{CLASSIC_KEY, TABBED_KEY};
use super::super::{motion, nav::Ui, Panels};
use super::rows::{self, Row, Section};
use super::{redraw, Settings};
use crate::i18n::t;
use crate::theme;

const MODES: [(&str, &str, &str); 3] = [
    ("light", "settings.themes.mode_light", "Sun01Icon"),
    ("dark", "settings.themes.mode_dark", "Moon02Icon"),
    ("system", "settings.themes.mode_system", "ComputerIcon"),
];

/// What the tab keeps between draws: its sliders and fields.
pub(super) struct Look {}

impl Look {
    pub fn new(_: &Arc<AppState>, _: &mut Window, _: &mut Context<Settings>) -> Self {
        Look {}
    }

    pub fn subscriptions(&self, _: &mut Context<Settings>) -> Vec<Subscription> {
        Vec::new()
    }
}

impl Settings {
    pub(super) fn appearance(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let current = self.state.db.get_setting(theme::MODE_KEY).unwrap_or_else(|| "dark".into());
        let items = MODES.iter().map(|(id, key, icon)| (*id, t(key), Some(*icon))).collect();
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let mode = rows::picker("mode", items, &current, move |id, _, cx| {
            set_theme(&st, theme::MODE_KEY, id, cx);
            redraw(&view, cx);
        });
        let mut theme_rows = vec![Row::new("settings.themes.mode")
            .hint("settings.themes.mode_hint")
            .wide_desc()
            .below(div().flex().child(mode))];
        theme_rows
            .insert(0, Row::new("settings.sections.theme").untitled().below(self.presets(cx)));
        let mut player = vec![
            self.layout_switch("classic_player", |p| p.classic, |p, on| p.classic = on, cx),
            self.layout_switch("tabbed_player", |p| !p.untabbed, |p, on| p.untabbed = !on, cx),
        ];
        player.extend(self.clock(cx));
        vec![
            Section::new("settings.sections.theme", theme_rows),
            Section::new("settings.sections.player_view", player),
        ]
    }

    /// The presets as chips, each with its own background and accent in a split dot.
    fn presets(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let current =
            self.state.db.get_setting(theme::THEME_KEY).unwrap_or_else(|| "default".into());
        let dark = cx.theme().is_dark();
        let view = cx.entity().downgrade();
        let chips = theme::PRESETS.iter().enumerate().map(|(i, (id, label))| {
            let on = *id == current;
            let (st, view, id) = (self.state.clone(), view.clone(), *id);
            let (bg, primary) = theme::swatch(id, dark);
            motion::hovered(("preset", i), move |h, _, cx| {
                let theme = cx.theme();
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
                    .rounded_full()
                    .border_1()
                    .cursor_pointer()
                    .text_sm()
                    .map(|d| {
                        if on {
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
                    .on_click(move |_, _, cx| {
                        set_theme(&st, theme::THEME_KEY, id, cx);
                        redraw(&view, cx);
                    });
                h.track(el).into_any_element()
            })
        });
        div().flex().flex_wrap().gap_2().children(chips).into_any_element()
    }

    /// A player view layout switch (`settings.themes.<name>`): the window's panels follow it at
    /// once, and it is kept for the next launch.
    fn layout_switch(
        &self,
        name: &str,
        get: fn(&Panels) -> bool,
        set: fn(&mut Panels, bool),
        cx: &mut Context<Self>,
    ) -> Row {
        let key = if name == "classic_player" { CLASSIC_KEY } else { TABBED_KEY };
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let on = get(cx.global::<Ui>().panels.read(cx));
        let switch = rows::switch(format!("layout-{name}"), on, move |on, _, cx| {
            st.db.set_setting(key, if on { "1" } else { "0" });
            cx.global::<Ui>().panels.clone().update(cx, |p, cx| {
                set(p, on);
                cx.notify();
            });
            redraw(&view, cx);
        });
        Row::new(format!("settings.themes.{name}"))
            .hint(&format!("settings.themes.{name}_hint"))
            .control(switch)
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
