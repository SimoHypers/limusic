//! Settings (`SettingsDialog.svelte`): GPUI Kit's Settings in a kit Dialog, one page per web UI tab
//! the first beta has. General: the language. Appearance: the theme, light or dark, and the player
//! view's layout. Playback: the audio quality and switches, crossfade, music videos.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{div, prelude::*, px, App, Entity, FontWeight, SharedString, Window};
use gpui_component::setting::{SettingField, SettingGroup, SettingItem, SettingPage, Settings};
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _};
use limusic_core::state::AppState;

use super::nav::Ui;
use super::now::{CLASSIC_KEY, TABBED_KEY};
use super::tracks::Hi;
use super::Panels;
use crate::i18n::{self, t, tf};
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

/// Makes every view again, for a change in language (stored strings, and YouTube answers in it).
type Redraw = Rc<dyn Fn(&mut App)>;

/// Settings over the window. A click outside, Esc or the close button shuts it.
pub(super) fn open(
    state: Arc<AppState>,
    redraw: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let redraw: Redraw = Rc::new(redraw);
    // Lives as long as the dialog: its pages are built again on every draw.
    let fade = crossfade_slider(&state, cx);
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(t("settings.title")).w(px(760.)).child(
            // A height of its own: the kit's Settings fills what it is given.
            div().h(px(560.)).child(
                Settings::new("settings")
                    .sidebar_width(px(200.))
                    .pages(pages(&state, &redraw, &fade)),
            ),
        )
    });
}

fn page(title: String, icon: &'static str, group: SettingGroup) -> SettingPage {
    SettingPage::new(title).icon(Icon::new(Hi(icon))).resettable(false).group(group)
}

fn item(title: String, hint: Option<String>, field: SettingField<SharedString>) -> SettingItem {
    let item = SettingItem::new(title, field);
    match hint {
        Some(h) => item.description(SharedString::from(h)),
        None => item,
    }
}

fn pages(state: &Arc<AppState>, redraw: &Redraw, fade: &Entity<SliderState>) -> Vec<SettingPage> {
    let languages = i18n::locales()
        .into_iter()
        .map(|(id, native, english)| {
            let label =
                if native == english { native.to_owned() } else { format!("{native} ({english})") };
            (SharedString::from(id), SharedString::from(label))
        })
        .collect();
    let (st, set) = (state.clone(), state.clone());
    let rd = redraw.clone();
    let language = SettingField::scrollable_dropdown(
        languages,
        move |_| i18n::current(st.db.get_setting("locale").as_deref()).into(),
        move |id, cx| {
            set.db.set_setting("locale", &id);
            // YouTube answers in it too (#274), as the Tauri app's `set_setting` does.
            set.it.set_locale(&id);
            i18n::init(Some(&id));
            rd(cx);
        },
    );

    let presets = theme::PRESETS
        .iter()
        .map(|(id, label)| (SharedString::from(*id), SharedString::from(*label)))
        .collect();
    let (st, set) = (state.clone(), state.clone());
    let preset = SettingField::dropdown(
        presets,
        move |_| st.db.get_setting(theme::THEME_KEY).unwrap_or_else(|| "default".into()).into(),
        move |id, cx| set_theme(&set, theme::THEME_KEY, &id, cx),
    );

    let st = state.clone();
    let mode = SettingField::render(move |_, _, _| {
        let current = st.db.get_setting(theme::MODE_KEY).unwrap_or_else(|| "dark".into());
        let items = MODES.iter().map(|(id, key, icon)| (*id, t(key), Some(*icon))).collect();
        let st = st.clone();
        picker("mode", items, &current, move |id, cx| set_theme(&st, theme::MODE_KEY, id, cx))
    });

    let st = state.clone();
    let quality = SettingField::render(move |_, _, _| {
        let current = st.db.get_setting("quality").unwrap_or_else(|| "HIGH".into());
        let items = QUALITIES.iter().map(|(id, key)| (*id, t(key), None)).collect();
        let st = st.clone();
        picker("quality", items, &current, move |q, _| {
            st.db.set_setting("quality", q);
            // Cached stream URLs are keyed by video only: drop them so every song takes the new one.
            st.clear_caches();
        })
    });

    vec![
        page(
            t("settings.tabs.general"),
            "Settings02Icon",
            // Bare, not a card: the web's chip sits above the sections.
            SettingGroup::new()
                .variant(gpui_component::group_box::GroupBoxVariant::Normal)
                .item(super::keys::settings_item()),
        )
        .group(SettingGroup::new().title(t("settings.sections.language")).item(item(
            t("settings.general.language"),
            Some(t("settings.general.language_hint")),
            language,
        ))),
        page(
            t("settings.tabs.themes"),
            "PaintBoardIcon",
            SettingGroup::new()
                .title(t("settings.sections.theme"))
                .item(item(t("settings.sections.theme"), None, preset))
                .item(item(t("settings.themes.mode"), Some(t("settings.themes.mode_hint")), mode)),
        )
        .group(
            SettingGroup::new()
                .title(t("settings.sections.player_view"))
                .item(layout_switch(state, "classic_player", |p| p.classic, |p, on| p.classic = on))
                .item(layout_switch(
                    state,
                    "tabbed_player",
                    |p| !p.untabbed,
                    |p, on| p.untabbed = !on,
                )),
        )
        .group(clock_group(state)),
        page(t("settings.tabs.playback"), "PlayCircleIcon", audio_group(state, quality, fade))
            .group(video_group(state)),
    ]
}

/// Settings ▸ Video: music videos on or off, and whether a song with a video starts as it
/// (`setMusicVideos`, `setVideosFirst`). The second only while the first is on, as the web's.
// shortcut: no ambient light switch: the room always takes the video's colours (room.rs), which
// costs a bake four times a second rather than the web's WebGL glow.
fn video_group(state: &Arc<AppState>) -> SettingGroup {
    let st = state.clone();
    let videos = SettingField::switch(
        |cx| super::video::videos(cx).read(cx).music_videos,
        move |on, cx| {
            st.db.set_setting("music_videos", if on { "true" } else { "false" });
            super::video::videos(cx).update(cx, |v, cx| {
                v.music_videos = on;
                cx.notify();
            });
            // The dialog shows the second switch only while this one is on.
            cx.refresh_windows();
            // The track already playing gets its picture now, and the queue moves to the
            // version the settings now pick.
            super::nav::run(cx, move |st| {
                Box::pin(async move {
                    if on {
                        st.attach_current_video().await;
                    }
                    st.apply_version_preference().await;
                })
            });
        },
    );
    let st = state.clone();
    let first = SettingField::switch(
        move |_| st.db.get_setting("videos_first").as_deref() != Some("false"),
        {
            let st = state.clone();
            move |on, cx| {
                st.db.set_setting("videos_first", if on { "true" } else { "false" });
                super::nav::run(cx, |st| {
                    Box::pin(async move {
                        st.apply_version_preference().await;
                    })
                });
            }
        },
    );
    let switch = |key: &str, field| {
        SettingItem::new(t(&format!("settings.playback.{key}")), field)
            .description(SharedString::from(t(&format!("settings.playback.{key}_hint"))))
    };
    let mut group = SettingGroup::new()
        .title(t("settings.sections.video"))
        .item(switch("music_videos", videos));
    if state.db.get_setting("music_videos").as_deref() == Some("true") {
        group = group.item(switch("videos_first", first));
    }
    // Applies to what is fetched from here on: the live queue keeps what is already in it.
    group.item(toggle(state, "hide_videos", false, |st, on, _| st.it.set_hide_videos(on)))
}

/// Settings ▸ Audio: quality, then the web's playback switches. Each takes effect at once, as the
/// Tauri app's `set_setting` makes it.
// shortcut: no "paused in a Listen Together room" or "while you edit lyrics" crossfade hints, and
// no Experimental badge: native has neither feature yet, and the kit's row has no badge.
fn audio_group(
    state: &Arc<AppState>,
    quality: SettingField<SharedString>,
    fade: &Entity<SliderState>,
) -> SettingGroup {
    let mut group = SettingGroup::new()
        .title(t("settings.sections.audio"))
        .item(item(
            t("settings.playback.audio_quality"),
            Some(t("settings.playback.audio_quality_hint")),
            quality,
        ))
        // Retunes the track that is playing, so the same loud part can be heard both ways (#298).
        .item(toggle(state, "normalize_volume", true, |_, _, cx| {
            super::nav::run(cx, |st| Box::pin(async move { st.reapply_gain().await }))
        }))
        // The queue panel's switch follows through the queue event this sends.
        .item(toggle(state, "autoplay", true, |_, on, cx| {
            super::nav::run(cx, move |st| Box::pin(async move { st.autoplay_changed(on).await }))
        }))
        .item(toggle(state, "crossfade", false, |_, _, cx| {
            apply_crossfade(cx);
            // The duration row shows only while crossfade is on.
            cx.refresh_windows();
        }));
    if state.db.get_setting("crossfade").as_deref() == Some("true") {
        let fade = fade.clone();
        let duration = SettingField::render(move |_, _, cx| {
            let secs = fade.read(cx).value().start().to_string();
            div()
                .w(px(176.))
                .flex()
                .items_center()
                .gap_3()
                .child(super::widgets::range("crossfade-secs", &fade, false, false, cx))
                .child(
                    div()
                        .w(px(32.))
                        .flex_none()
                        .text_right()
                        .text_xs()
                        .font_family(cx.theme().mono_font_family.clone())
                        .font_weight(FontWeight::NORMAL)
                        .text_color(cx.theme().muted_foreground)
                        .child(tf("settings.playback.crossfade_seconds", &[("secs", &secs)])),
                )
        });
        group = group.item(item(
            t("settings.playback.crossfade_duration"),
            Some(t("settings.playback.crossfade_duration_hint")),
            duration,
        ));
    }
    group = group.item(toggle(state, "prevent_duplicates", false, |_, _, _| {}));
    // No media watcher on macOS, so the web does not offer it there.
    if !cfg!(target_os = "macos") {
        group = group.item(toggle(state, "auto_pause_other_audio", false, |st, on, _| {
            st.set_auto_pause_enabled(on)
        }));
    }
    group.item(toggle(state, "sticky_shuffle", false, |_, _, _| {})).item(toggle(
        state,
        "shuffle_whole_queue",
        false,
        |_, _, _| {},
    ))
}

/// Both crossfade settings are one player setting; it applies from the next track change.
fn apply_crossfade(cx: &App) {
    super::nav::run(cx, |st| {
        Box::pin(async move {
            st.apply_crossfade().await;
        })
    });
}

/// A Playback switch kept under its own setting key, with the row's words at
/// `settings.playback.<key>` and `<key>_hint`. `default` is what an unset key means.
fn toggle(
    state: &Arc<AppState>,
    key: &'static str,
    default: bool,
    apply: impl Fn(&Arc<AppState>, bool, &mut App) + 'static,
) -> SettingItem {
    let (get, set) = (state.clone(), state.clone());
    let field = SettingField::switch(
        move |_| match get.db.get_setting(key).as_deref() {
            Some(v) => v == "true",
            None => default,
        },
        move |on, cx| {
            set.db.set_setting(key, if on { "true" } else { "false" });
            apply(&set, on, cx);
        },
    );
    SettingItem::new(t(&format!("settings.playback.{key}")), field)
        .description(SharedString::from(t(&format!("settings.playback.{key}_hint"))))
}

/// The crossfade length, 1 to 10 seconds, saved when the thumb is let go. The player clamps a
/// stored value the same way (`saved_crossfade`), so the number shown is the one heard.
fn crossfade_slider(state: &Arc<AppState>, cx: &mut App) -> Entity<SliderState> {
    let secs = state
        .db
        .get_setting("crossfade_secs")
        .and_then(|s| s.parse::<f32>().ok())
        .filter(|s| s.is_finite())
        .map_or(5., |s| s.clamp(1., 10.));
    let fade = cx.new(|_| SliderState::new().min(1.).max(10.).step(1.).default_value(secs));
    let st = state.clone();
    cx.subscribe(&fade, move |_, ev: &SliderEvent, cx| {
        if let SliderEvent::Release(v) = ev {
            st.db.set_setting("crossfade_secs", &(v.start() as u32).to_string());
            apply_crossfade(cx);
        }
    })
    .detach();
    fade
}

/// Theater mode's clock (`theaterClock`), and its corner and format while it is on.
fn clock_group(state: &Arc<AppState>) -> SettingGroup {
    use super::theater::{CLOCK_FORMAT_KEY, CLOCK_KEY, CLOCK_SIDE_KEY};
    let (st, set) = (state.clone(), state.clone());
    let on = SettingField::switch(
        move |_| st.db.get_setting(CLOCK_KEY).as_deref() == Some("1"),
        move |on, cx| {
            set.db.set_setting(CLOCK_KEY, if on { "1" } else { "0" });
            // The dialog shows the other two only while this is on.
            cx.refresh_windows();
        },
    );
    let group = SettingGroup::new().item(
        SettingItem::new(t("settings.themes.theater_clock"), on)
            .description(SharedString::from(t("settings.themes.theater_clock_hint"))),
    );
    if state.db.get_setting(CLOCK_KEY).as_deref() != Some("1") {
        return group;
    }
    let choice = |key: &'static str, fallback: &'static str, ids: &'static [&'static str]| {
        let st = state.clone();
        SettingField::render(move |_, _, _| {
            let current = st.db.get_setting(key).unwrap_or_else(|| fallback.into());
            let items = ids
                .iter()
                .map(|id| {
                    let name = if key == CLOCK_SIDE_KEY {
                        "theater_clock"
                    } else {
                        "theater_clock_format"
                    };
                    (*id, t(&format!("settings.themes.{name}_{id}")), None)
                })
                .collect();
            let st = st.clone();
            picker(key, items, &current, move |v, _| st.db.set_setting(key, v))
        })
    };
    group
        .item(item(
            t("settings.themes.theater_clock_side"),
            None,
            choice(CLOCK_SIDE_KEY, "right", &["left", "right"]),
        ))
        .item(item(
            t("settings.themes.theater_clock_format"),
            None,
            choice(CLOCK_FORMAT_KEY, "auto", &["auto", "12", "24"]),
        ))
}

/// A player view layout switch (`settings.themes.<name>`): the window's panels follow it at once,
/// and it is kept for the next launch.
fn layout_switch(
    state: &Arc<AppState>,
    name: &str,
    get: fn(&Panels) -> bool,
    set: fn(&mut Panels, bool),
) -> SettingItem {
    let (st, key) =
        (state.clone(), if name == "classic_player" { CLASSIC_KEY } else { TABBED_KEY });
    let field = SettingField::switch(
        move |cx| get(cx.global::<Ui>().panels.read(cx)),
        move |on, cx| {
            st.db.set_setting(key, if on { "1" } else { "0" });
            cx.global::<Ui>().panels.clone().update(cx, |p, cx| {
                set(p, on);
                cx.notify();
            });
        },
    );
    SettingItem::new(t(&format!("settings.themes.{name}")), field)
        .description(SharedString::from(t(&format!("settings.themes.{name}_hint"))))
}

/// No rebuild: the kit's theme update repaints every view, cached ones included, and a rebuild
/// would make Home fetch its shelves again.
fn set_theme(state: &AppState, key: &str, value: &str, cx: &mut App) {
    state.db.set_setting(key, value);
    let preset = state.db.get_setting(theme::THEME_KEY).unwrap_or_else(|| "default".into());
    let dark = theme::is_dark(state.db.get_setting(theme::MODE_KEY).as_deref(), cx);
    theme::apply(&preset, dark, cx);
}

/// A few choices, one lit (the web UI's segmented pickers): the kit's segmented tab bar.
fn picker(
    id: &'static str,
    items: Vec<(&'static str, String, Option<&'static str>)>,
    current: &str,
    pick: impl Fn(&'static str, &mut App) + 'static,
) -> TabBar {
    let selected = items.iter().position(|(v, ..)| *v == current).unwrap_or(0);
    let values: Vec<&'static str> = items.iter().map(|(v, ..)| *v).collect();
    // `small`: the web's segmented picker (SettingsDialog's qualityPicker), not its tabs.
    TabBar::new(id)
        .segmented()
        .small()
        .selected_index(selected)
        .on_click(move |ix, window, cx| {
            pick(values[*ix], cx);
            // The setting lives in SQLite: nothing else tells the dialog it changed.
            window.refresh();
        })
        .children(items.into_iter().map(|(_, label, icon)| {
            let tab = Tab::new().cursor_pointer().label(label);
            match icon {
                Some(name) => tab.icon(Icon::new(Hi(name))),
                None => tab,
            }
        }))
}
