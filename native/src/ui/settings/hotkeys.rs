//! Settings ▸ Global Hotkeys (`GlobalHotkeysSettings.svelte`), past the web's (D104): each row says
//! where its key stands (ready, taken by another app, waiting on the desktop, the desktop's own
//! key), lights when its key is pressed anywhere, warns of a clash with an in-app shortcut or a
//! Ctrl+Alt letter AltGr types with, and a combination already on another action moves here with a
//! word instead of failing. Recording goes through the one key listener (`keys.rs`).

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use gpui::{div, prelude::*, px, AnyElement, ClickEvent, Context, FontWeight, Hsla, Window};
use gpui_component::button::ButtonVariants as _;
use gpui_component::ActiveTheme as _;
use limusic_core::state::{ON_REPEAT_ID, PLAYLIST_INDEX_READONLY};

use super::super::hotkeys::{entity, keycaps, Action, Hotkeys, Note, Section as Group};
use super::super::{keys, motion, nav, toast, widgets};
use super::rows::{self, Row, Section};
use super::Settings;
use crate::hotkeys::{Route, Status};
use crate::i18n::{t, tf};
use crate::theme;

/// How long a row stays lit after its key fires.
const LIT: Duration = Duration::from_millis(1200);
/// The target playlist select's "none".
const NONE: &str = "";

/// `Settings::select` takes `'static` values; a playlist id is interned once (a library holds a
/// few hundred at most).
fn intern(s: &str) -> &'static str {
    static SEEN: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let set = seen.get_or_insert_with(HashSet::new);
    if let Some(&s) = set.get(s) {
        return s;
    }
    let leaked: &'static str = Box::leak(s.to_owned().into_boxed_str());
    set.insert(leaked);
    leaked
}

impl Settings {
    pub(super) fn hotkeys(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let hk = entity(cx);
        let (enabled, route, osd) = {
            let h = hk.read(cx);
            (h.cfg.enabled, h.route, h.osd)
        };
        let route_text = t(match route {
            Route::Direct => "settings.hotkeys.route_direct",
            Route::Portal => "settings.hotkeys.route_portal",
            Route::Hyprland => "settings.hotkeys.route_hyprland",
            Route::Command => "settings.hotkeys.route_command",
        });
        let on = hk.clone();
        let mut enable = Row::new("settings.hotkeys.enable")
            .desc(format!("{} {}", t("settings.hotkeys.description"), route_text))
            .tall()
            .control(rows::switch("hk-enabled", enabled, move |v, _, cx| {
                on.update(cx, |h, cx| h.set_enabled(v, cx))
            }));
        if enabled && route == Route::Hyprland {
            enable = enable.below(rows::outline(
                "hk-copy-all",
                t("settings.hotkeys.copy_all"),
                |_, _, cx| copy(hyprland_lines(cx), cx),
            ));
        }
        let mut top = vec![enable];
        if enabled {
            let on = hk.clone();
            top.push(Row::new("settings.hotkeys.osd").hint("settings.hotkeys.osd_hint").control(
                rows::switch("hk-osd", osd, move |v, _, cx| {
                    on.update(cx, |h, cx| h.set_osd(v, cx))
                }),
            ));
        }
        let mut out = vec![Section::plain(top)];
        if !enabled {
            out.push(Section::bare(self.off_note(cx)));
            return out;
        }
        for (group, label) in [
            (Group::Playback, "settings.hotkeys.section_playback"),
            (Group::Audio, "settings.hotkeys.section_audio"),
            (Group::Library, "settings.hotkeys.section_library"),
            (Group::Window, "settings.hotkeys.section_window"),
        ] {
            let mut rows_: Vec<Row> = Action::ALL
                .into_iter()
                .filter(|a| a.section() == group)
                .map(|a| self.hotkey_row(a, &hk, window, cx))
                .collect();
            if group == Group::Library {
                rows_.push(self.target_row(&hk, window, cx));
            }
            out.push(Section::new(label, rows_));
        }
        let reset = hk.clone();
        let muted = cx.theme().muted_foreground;
        out.push(Section::bare(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_xs()
                        .text_color(muted)
                        .child(t("settings.hotkeys.try_it")),
                )
                .child(div().flex_none().child(rows::outline(
                    "hk-reset",
                    t("settings.hotkeys.reset"),
                    move |_, _, cx| reset.update(cx, |h, cx| h.reset(cx)),
                ))),
        ));
        out
    }

    /// The web's dashed box while hotkeys are off.
    fn off_note(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        div()
            .rounded(theme::radius_xl())
            .border_1()
            .border_dashed()
            .border_color(theme.border)
            .p_6()
            .text_center()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(t("settings.hotkeys.enable_hint"))
            .into_any_element()
    }

    fn hotkey_row(
        &mut self,
        a: Action,
        hk: &gpui::Entity<Hotkeys>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Row {
        let h = hk.read(cx);
        let combo = h.combo(a).map(str::to_owned);
        let recording = h.recording == Some(a);
        // Hyprland's portal never says which key a bind gave, so "none" there is no news.
        let status = combo
            .as_ref()
            .and_then(|_| h.status.get(a.name()).cloned())
            .filter(|s| !(h.route == Route::Hyprland && *s == Status::Unassigned));
        let note = h.note.filter(|(n, _)| *n == a).map(|(_, n)| n);
        // Lit while its key's press is recent, fading out.
        let lit =
            h.fired.as_ref().filter(|f| f.action == a).map(|f| f.at.elapsed()).filter(|e| *e < LIT);
        let route = h.route;
        let theme = cx.theme();
        let (muted, primary, danger, border, fg) =
            (theme.muted_foreground, theme.primary, theme.danger, theme.border, theme.foreground);
        let glow = lit.map_or(0., |e| {
            window.request_animation_frame();
            1. - e.as_secs_f32() / LIT.as_secs_f32()
        });

        let control: AnyElement = if recording {
            let stop = hk.clone();
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_3()
                        .py_1p5()
                        .rounded(theme::radius_lg())
                        .border_1()
                        .border_color(primary.opacity(0.5))
                        .bg(primary.opacity(0.1))
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(primary)
                        .child(widgets::icon("KeyboardIcon").size(px(14.)).text_color(primary))
                        .child(t("settings.hotkeys.recording")),
                )
                .child(
                    widgets::button(motion::key(a.name(), "hk-cancel"))
                        .ghost()
                        .label(t("common.cancel"))
                        .px_2()
                        .on_click(move |_, _, cx| stop.update(cx, |h, cx| h.stop_recording(cx))),
                )
                .into_any_element()
        } else {
            let caps: AnyElement = match &combo {
                Some(c) => div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(keycaps(c).into_iter().map(|k| {
                        div()
                            .min_w(px(22.))
                            .flex()
                            .justify_center()
                            .px_2()
                            .py(px(2.))
                            .rounded(theme::radius_sm())
                            .border_1()
                            .border_color(motion::mix(border, primary, glow))
                            .bg(motion::mix(theme.muted.opacity(0.8), primary.opacity(0.25), glow))
                            .font_family(theme.mono_font_family.clone())
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .child(k)
                    }))
                    .into_any_element(),
                None => div()
                    .text_xs()
                    .italic()
                    .text_color(muted.opacity(0.7))
                    .child(t("settings.hotkeys.off"))
                    .into_any_element(),
            };
            let rec = hk.clone();
            let clear = hk.clone();
            let name = a.name();
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap_2()
                .child(caps)
                .child(rows::outline(
                    motion::key(name, "hk-rebind"),
                    t("settings.hotkeys.rebind"),
                    move |_, _, cx| rec.update(cx, |h, cx| h.record(a, cx)),
                ))
                .when(route == Route::Command, |d| {
                    d.child(widgets::icon_button(
                        motion::key(name, "hk-command"),
                        "Copy01Icon",
                        14.,
                        t("settings.hotkeys.copy_command"),
                        muted,
                        cx,
                        move |_: &ClickEvent, _, cx| copy(command_for(name), cx),
                    ))
                })
                .when(combo.is_some(), |d| {
                    d.child(widgets::icon_button(
                        motion::key(name, "hk-clear"),
                        "Cancel01Icon",
                        14.,
                        t("settings.hotkeys.clear"),
                        muted,
                        cx,
                        move |_: &ClickEvent, _, cx| clear.update(cx, |h, cx| h.set(a, None, cx)),
                    ))
                })
                .into_any_element()
        };

        let mut lines: Vec<(String, Hsla)> = Vec::new();
        if recording {
            lines.push((t("settings.hotkeys.cancel_hint"), muted));
        }
        match note {
            Some(Note::NeedsModifier) => lines.push((t("settings.hotkeys.needs_modifier"), danger)),
            Some(Note::MovedFrom(other)) => lines
                .push((tf("settings.hotkeys.moved_from", &[("action", &other.title())]), muted)),
            None => {}
        }
        if let Some(c) = combo.as_deref().filter(|_| !recording) {
            if let Some(name) = keys::in_app(c) {
                lines.push((tf("settings.hotkeys.app_clash", &[("action", &name)]), muted));
            }
            if cfg!(windows) && altgr_letter(c) {
                lines.push((t("settings.hotkeys.altgr_clash"), muted));
            }
        }
        let below = (!lines.is_empty()).then(|| {
            div().flex().flex_col().gap_1().children(
                lines
                    .into_iter()
                    .map(|(l, c)| div().max_w(px(560.)).text_xs().text_color(c).child(l)),
            )
        });

        // The pill under the keys it speaks of: beside the title it squeezed the title to a letter
        // a line.
        let control = match status.filter(|_| !recording) {
            Some(s) => div()
                .flex()
                .flex_col()
                .items_end()
                .gap_1p5()
                .child(control)
                .child(status_pill(&s, cx))
                .into_any_element(),
            None => control,
        };
        let mut row = Row::new(format!("settings.hotkeys.action_{}", a.name()))
            .desc(a.hint())
            .control(control)
            .wraps();
        if let Some(b) = below {
            row = row.below(b);
        }
        row
    }

    /// The playlist the add-or-remove key works on: the library's playlists one can add to, and
    /// Liked Music, as the web lists them.
    fn target_row(
        &mut self,
        hk: &gpui::Entity<Hotkeys>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Row {
        let read_only: Vec<String> = self
            .state
            .db
            .get_setting(PLAYLIST_INDEX_READONLY)
            .and_then(|ids| serde_json::from_str(&ids).ok())
            .unwrap_or_default();
        let mut items: Vec<(&'static str, String)> =
            vec![(NONE, t("settings.hotkeys.target_playlist_none"))];
        let playlists = cx.global::<nav::Ui>().library.read(cx).playlists.clone();
        items.extend(
            playlists
                .iter()
                .filter(|p| p.id != ON_REPEAT_ID && !read_only.contains(&p.id))
                .map(|p| (intern(&p.id), p.title.clone())),
        );
        let h = hk.read(cx);
        let current = h.cfg.target_playlist_id.clone().unwrap_or_default();
        // A target the library no longer lists still shows its name.
        if !current.is_empty() && !items.iter().any(|(v, _)| *v == current) {
            let name = h.cfg.target_playlist_name.clone().unwrap_or_else(|| current.clone());
            items.push((intern(&current), name));
        }
        let names = items.clone();
        let hk = hk.clone();
        let select = self.select(
            "hk-target",
            items,
            &current,
            move |_, id, cx| {
                let name = names.iter().find(|(v, _)| *v == id).map(|(_, n)| n.clone());
                hk.update(cx, |h, cx| {
                    if id.is_empty() {
                        h.set_target(None, None, cx)
                    } else {
                        h.set_target(Some(id.to_owned()), name, cx)
                    }
                });
            },
            window,
            cx,
        );
        Row::new("settings.hotkeys.target_playlist")
            .hint("settings.hotkeys.target_playlist_hint")
            .control(select)
    }
}

/// A small word beside the title: how the system took the key.
fn status_pill(s: &Status, cx: &Context<Settings>) -> AnyElement {
    let theme = cx.theme();
    let (text, colour) = match s {
        Status::Live => (t("settings.hotkeys.status_live"), theme.success),
        Status::Refused => (t("settings.hotkeys.status_refused"), theme.danger),
        Status::Waiting => (t("settings.hotkeys.status_waiting"), theme.muted_foreground),
        Status::Unassigned => (t("settings.hotkeys.status_unassigned"), theme.muted_foreground),
        Status::Desktop(k) => (tf("settings.hotkeys.status_desktop", &[("key", k)]), theme.primary),
    };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap_1()
        .px(px(6.))
        .py(px(1.))
        .rounded(theme::radius_4xl())
        .bg(colour.opacity(0.12))
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(colour)
        .child(div().size_1p5().rounded_full().bg(colour))
        .child(text)
        .into_any_element()
}

/// Ctrl+Alt and a letter or digit with nothing else: what AltGr sends on Windows.
fn altgr_letter(combo: &str) -> bool {
    let parts: Vec<&str> = combo.split('+').map(str::trim).collect();
    let key = parts.last().copied().unwrap_or("");
    parts.len() == 3
        && parts.contains(&"Ctrl")
        && parts.contains(&"Alt")
        && key.chars().count() == 1
        && key.chars().all(|c| c.is_ascii_alphanumeric())
}

/// The program a desktop runs for a key: the AppImage when this is one, else this binary.
fn program() -> String {
    std::env::var("APPIMAGE")
        .ok()
        .or_else(|| std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "limusic-native".into())
}

fn command_for(name: &str) -> String {
    format!("{} --hotkey {name}", program())
}

/// The hyprland.lua lines that bind every set key to the shortcut the portal registered. The
/// portal names it `<app id>:<id>`, and the app id is the desktop's to pick, so it is read back.
fn hyprland_lines(cx: &gpui::App) -> String {
    let registered = std::process::Command::new("hyprctl")
        .args(["-j", "globalshortcuts"])
        .output()
        .ok()
        .and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    let h = entity(cx).read(cx);
    Action::ALL
        .into_iter()
        .filter_map(|a| {
            let combo = h.combo(a)?;
            let name = registered
                .iter()
                .filter_map(|s| s["name"].as_str())
                .find(|n| n.rsplit_once(':').is_some_and(|(_, id)| id == a.name()))
                .map_or_else(|| format!(":{}", a.name()), str::to_owned);
            let keys = combo
                .split('+')
                .map(|t| match t.trim() {
                    m @ ("Ctrl" | "Alt" | "Shift") => m.to_uppercase(),
                    "Super" => "SUPER".to_owned(),
                    k => crate::hotkeys::keysym(k),
                })
                .collect::<Vec<_>>()
                .join(" + ");
            Some(format!("hl.bind(\"{keys}\", hl.dsp.global(\"{name}\"))"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn copy(text: String, cx: &mut gpui::App) {
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
    let landed = cx.read_from_clipboard().and_then(|i| i.text()).is_none_or(|t| t == text);
    if landed {
        toast::success(cx, t("settings.hotkeys.copied"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn altgr_letters_are_only_bare_ctrl_alt_with_a_character() {
        assert!(altgr_letter("Ctrl+Alt+S"));
        assert!(altgr_letter("Ctrl+Alt+4"));
        assert!(!altgr_letter("Ctrl+Alt+Shift+S"));
        assert!(!altgr_letter("Ctrl+Alt+Space"));
        assert!(!altgr_letter("Ctrl+Shift+S"));
    }

    #[test]
    fn interned_ids_are_one_copy() {
        let a = intern("VLPL1");
        let b = intern(&String::from("VLPL1"));
        assert!(std::ptr::eq(a, b));
    }
}
