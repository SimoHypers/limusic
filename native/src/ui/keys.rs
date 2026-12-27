//! App-wide keyboard shortcuts (`shortcuts.ts`) and the list of them (`KeyboardShortcuts.svelte`).
//!
//! One keystroke interceptor, ahead of every focused control: the web's #551 is why. A kit button
//! keeps focus after a click and takes Space itself, so Space would press the last button clicked
//! instead of pausing. A key a text field or a focused control binds (a menu's arrows, a select's
//! Space) is left to it.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, App, Bounds, Entity, FontWeight, Keystroke, Pixels,
    SharedString, WeakEntity, Window,
};
use gpui_component::{ActiveTheme as _, WindowExt as _};
use limusic_core::rt;
use limusic_core::state::AppState;

use super::nav::Page;
use super::{bar, engine, motion, rating, widgets::icon, Shell};
use crate::i18n::{t, tf};
use crate::theme;

const MAC: bool = cfg!(target_os = "macos");
/// Seconds per ← / → press, the same jump as the global seek hotkeys.
pub(super) const SEEK_SECS: f64 = 10.;
/// Percent per press, a notch of the wheel over the volume.
pub(super) const VOLUME_STEP: i64 = 5;
/// Page Up / Page Down's step, in page heights: a browser's 87.5% less the floating bar's room,
/// so the line that was last in view is still in view.
const PAGE_STEP: f32 = 0.7;
/// Home / End, in pages: more than any list holds.
const ALL_PAGES: f32 = 1e4;

thread_local! {
    /// The page's box in the shell's last frame: Page Up and Page Down scroll at its middle.
    pub(super) static PAGE: Cell<Bounds<Pixels>> = Cell::new(Bounds::default());
}

/// How this machine writes the modifier the shortcuts hang off.
const MOD: &str = if MAC { "⌘" } else { "Ctrl+" };
/// macOS keeps ⌘H for "hide the window", so the list answers to ⌘/ there.
const HELP_KEY: &str = if MAC { "/" } else { "h" };
/// macOS keeps ⌘M for "minimize", so mute asks for ⇧ on top there.
const MUTE_COMBO: &str = if MAC { "⌘⇧M" } else { "Ctrl+M" };
/// Shift after the modifier, as each platform writes it.
const SHIFT: &str = if MAC { "⇧" } else { "Shift+" };

fn help_combo() -> String {
    format!("{MOD}{}", HELP_KEY.to_uppercase())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shortcut {
    PlayPause,
    Seek(f64),
    Volume(i64),
    Next,
    Prev,
    Shuffle,
    Repeat,
    Like,
    Mute,
    PlayerView,
    Refresh,
    Palette,
    Quit,
    List,
    /// Fold the sidebar to its rail or open it (D73).
    Sidebar,
    /// The sidebar's field that finds a name in the library (D73).
    FindLibrary,
    /// One size up or down (D103).
    Zoom(i32),
    ZoomReset,
    /// Pages to scroll the page by, up positive (Page Up, Page Down, Home, End).
    Page(f32),
}

/// What `k` means. `typing`: a text field has focus. `owned`: a focused control binds the key.
/// `playing`: a song is loaded (the arrows scroll and Ctrl+E/L do nothing without one).
fn shortcut(k: &Keystroke, typing: bool, owned: bool, playing: bool) -> Option<Shortcut> {
    use Shortcut::*;
    let m = &k.modifiers;
    let key = k.key.as_str();
    if owned {
        return None;
    }
    // From a text field too, as a browser's F5.
    if key == "f5" && !m.modified() {
        return Some(Refresh);
    }
    let cmd = if MAC { m.platform } else { m.control };
    if !cmd {
        if typing || m.modified() {
            return None;
        }
        return match key {
            "space" | ";" => Some(PlayPause),
            "left" if playing => Some(Seek(-SEEK_SECS)),
            "right" if playing => Some(Seek(SEEK_SECS)),
            "up" if playing => Some(Volume(VOLUME_STEP)),
            "down" if playing => Some(Volume(-VOLUME_STEP)),
            "pageup" => Some(Page(1.)),
            "pagedown" => Some(Page(-1.)),
            "home" => Some(Page(ALL_PAGES)),
            "end" => Some(Page(-ALL_PAGES)),
            _ => None,
        };
    }
    // Ctrl+Alt is the global hotkeys' (and AltGr typing a character on Windows).
    if m.alt {
        return None;
    }
    Some(match key {
        k if k == HELP_KEY => List,
        "m" if !MAC || m.shift => Mute,
        "q" => Quit,
        "k" => Palette,
        "b" => Sidebar,
        "f" if m.shift => FindLibrary,
        // `=` is the key `+` is on in most layouts, so Ctrl+= zooms in as in a browser; `+` is a
        // layout's own plus (or Shift+=) and the keypad's.
        "=" | "+" => Zoom(1),
        "-" => Zoom(-1),
        "0" => ZoomReset,
        "e" if playing => PlayerView,
        "f" => Next,
        "d" => Prev,
        "s" => Shuffle,
        "r" => Repeat,
        "l" if playing => Like,
        // Shift+. and Shift+, on a US layout; the bare keys too, for layouts that move > and <.
        ">" | "." => Volume(VOLUME_STEP),
        "<" | "," => Volume(-VOLUME_STEP),
        _ => return None,
    })
}

/// Listen for the shortcuts in every window of the app, run in `shell`, until the subscription
/// is dropped (a new main window has its own shell).
pub(super) fn init(shell: WeakEntity<Shell>, cx: &mut App) -> gpui::Subscription {
    cx.intercept_keystrokes(move |ev, window, cx| {
        let Some(shell) = shell.upgrade() else { return };
        // It may open another page, which the last one's flick must not scroll.
        super::motion::stop_coast();
        // Settings › Hotkeys is recording a combination: every key is for it.
        let hk = super::hotkeys::entity(cx);
        if hk.read(cx).recording.is_some() {
            cx.stop_propagation();
            hk.update(cx, |h, cx| h.recorded(&ev.keystroke, cx));
            return;
        }
        let typing = ev.context_stack.iter().any(|c| c.contains("Input"));
        let owned = !cx
            .key_bindings()
            .borrow()
            .bindings_for_input(&[ev.keystroke.clone()], &ev.context_stack)
            .0
            .is_empty();
        let playing = shell.read(cx).models.playback.read(cx).now.is_some();
        // The lyric editor's keys come first while it is the page (F/J, ↑/↓, Ctrl+Z ...), unless
        // a dialog is over it or the player view covers it.
        let editor = shell.read(cx).editor.clone().filter(|_| {
            let p = shell.read(cx).panels.read(cx);
            !p.player && !p.theater
        });
        if let Some(e) = editor.filter(|_| !owned && !window.has_active_dialog(cx)) {
            if e.update(cx, |e, cx| e.key(&ev.keystroke, typing, window, cx)) {
                // An armed tap goes on to the shell root's key-down, which taps it.
                if e.read(cx).armed.is_none() {
                    cx.stop_propagation();
                }
                return;
            }
        }
        // The review page's keys (A, R, E, the arrows, Ctrl+Z) the same way, while it is the page.
        let review = shell.read(cx).review.clone().filter(|_| {
            let s = shell.read(cx);
            let p = s.panels.read(cx);
            !p.player && !p.theater && s.nav.read(cx).page == super::nav::Page::Review
        });
        if let Some(r) = review.filter(|_| !owned && !window.has_active_dialog(cx)) {
            if r.update(cx, |r, cx| r.key(&ev.keystroke, typing, window, cx)) {
                cx.stop_propagation();
                return;
            }
        }
        let Some(s) = shortcut(&ev.keystroke, typing, owned, playing) else { return };
        // The mini player keeps the transport keys; what changes the main window is not its own.
        if super::mini::is(window, cx)
            && matches!(
                s,
                Shortcut::Refresh
                    | Shortcut::PlayerView
                    | Shortcut::List
                    | Shortcut::Palette
                    | Shortcut::Sidebar
                    | Shortcut::FindLibrary
                    | Shortcut::Page(_)
            )
        {
            return;
        }
        cx.stop_propagation();
        // Held keys repeat; one quit is enough, and it goes before anything is drawn again.
        if s == Shortcut::Quit {
            cx.quit();
            return;
        }
        shell.update(cx, |shell, cx| run(shell, s, window, cx));
    })
}

/// The in-app shortcut a stored global combination (`Ctrl+F`) would also be, by its name in the
/// shortcuts list: a global key takes it before the window sees it.
pub(super) fn in_app(combo: &str) -> Option<String> {
    let mut k = Keystroke { modifiers: Default::default(), key: String::new(), key_char: None };
    for t in combo.split('+').map(str::trim) {
        match t {
            "Ctrl" | "Control" => k.modifiers.control = true,
            "Alt" | "Option" => k.modifiers.alt = true,
            "Shift" => k.modifiers.shift = true,
            "Super" | "Cmd" | "Command" => k.modifiers.platform = true,
            key => k.key = key.to_lowercase(),
        }
    }
    use Shortcut::*;
    let key = match shortcut(&k, false, false, true)? {
        PlayPause => "dialogs.shortcuts.play_pause",
        Next => "dialogs.shortcuts.next_song",
        Prev => "dialogs.shortcuts.previous_song",
        Shuffle => "dialogs.shortcuts.shuffle_queue",
        Repeat => "dialogs.shortcuts.toggle_repeat",
        Like => "dialogs.shortcuts.like_song",
        Mute => "dialogs.shortcuts.mute_unmute",
        Volume(v) if v > 0 => "dialogs.shortcuts.volume_up",
        Volume(_) => "dialogs.shortcuts.volume_down",
        Seek(_) | Page(_) => return None,
        PlayerView => "dialogs.shortcuts.toggle_now_playing",
        Refresh => "dialogs.shortcuts.refresh_page",
        Palette => "dialogs.shortcuts.search_anywhere",
        Quit => "dialogs.shortcuts.quit_app",
        List => "dialogs.shortcuts.show_this_list",
        Sidebar => "dialogs.shortcuts.toggle_sidebar",
        FindLibrary => "sidebar.find",
        Zoom(by) if by > 0 => "dialogs.shortcuts.zoom_in",
        Zoom(_) => "dialogs.shortcuts.zoom_out",
        ZoomReset => "dialogs.shortcuts.reset_zoom",
    };
    Some(t(key))
}

fn run(shell: &mut Shell, s: Shortcut, window: &mut Window, cx: &mut gpui::Context<Shell>) {
    use Shortcut::*;
    let st = shell.state.clone();
    match s {
        PlayPause => engine(&st, |st| Box::pin(async move { st.resume_or_toggle().await })),
        Next => engine(&st, |st| Box::pin(async move { st.next_in_queue().await })),
        Prev => engine(&st, |st| Box::pin(async move { st.prev_in_queue().await })),
        Shuffle => engine(&st, |st| Box::pin(async move { st.toggle_shuffle().await })),
        Repeat => engine(&st, |st| Box::pin(async move { st.cycle_repeat().await })),
        Seek(by) => seek(&st, &shell.models.playback, by, cx),
        Volume(by) => {
            rt::spawn_blocking(move || st.change_volume(|v| v + by));
        }
        Mute => bar::toggle_mute(&st),
        Like => {
            let now = shell.models.playback.read(cx).now.clone();
            // A file on this machine has no YouTube identity to rate, as in the bar (#621).
            if let Some(song) = now.filter(|s| !limusic_core::local::is_local_song(&s.video_id)) {
                rating::toggle_like(&song, cx);
            }
        }
        PlayerView => shell.panels.update(cx, |p, cx| {
            p.set_player(!p.player);
            cx.notify();
        }),
        Refresh => shell.refresh(window, cx),
        List => toggle_list(window, cx),
        Palette => super::palette::toggle(window, cx),
        Sidebar => shell.sidebar.update(cx, |s, cx| s.toggle_rail(window, cx)),
        FindLibrary => shell.sidebar.update(cx, |s, cx| s.open_find(window, cx)),
        Zoom(by) => super::zoom::step(by, window, cx),
        ZoomReset => super::zoom::reset(window, cx),
        Quit => cx.quit(),
        Page(pages) => {
            let p = shell.panels.read(cx);
            // The page only, and never under a drag: its ghost follows the scroll's position.
            if p.player || p.theater || window.has_active_dialog(cx) || cx.has_active_drag() {
                return;
            }
            let page = PAGE.get();
            let dy = px(pages * PAGE_STEP * f32::from(page.size.height));
            motion::scroll_at(page.center(), dy, window, cx);
        }
    }
}

/// Seek by `by` seconds from where the song is, clamped to its length, the bar moving at once
/// (`skipBy`). A broadcast has nothing to seek.
pub(super) fn seek(st: &Arc<AppState>, pb: &Entity<crate::model::Playback>, by: f64, cx: &mut App) {
    let p = pb.read(cx);
    if p.live {
        return;
    }
    let end = if p.duration > 0. { p.duration } else { f64::INFINITY };
    let to = (p.song_secs() + by).clamp(0., end);
    pb.update(cx, |p, cx| {
        p.position = to;
        p.position_at = std::time::Instant::now();
        cx.notify();
    });
    engine(st, move |st| {
        Box::pin(async move {
            let _ = st.user_seek(to).await;
        })
    });
}

thread_local! {
    /// Alive while the list is open: its dialog holds the only strong handle.
    static LIST: RefCell<Option<WeakEntity<()>>> = const { RefCell::new(None) };
}

/// Ctrl+H: open the list, or shut it when it is the dialog showing.
fn toggle_list(window: &mut Window, cx: &mut App) {
    let open = LIST.with_borrow(|l| l.as_ref().is_some_and(|w| w.upgrade().is_some()));
    if open {
        window.close_dialog(cx);
    } else {
        open_list(window, cx);
    }
}

pub(super) fn open_list(window: &mut Window, cx: &mut App) {
    let alive = cx.new(|_| ());
    LIST.with_borrow_mut(|l| *l = Some(alive.downgrade()));
    window.open_dialog(cx, move |dialog, window, cx| {
        let _ = &alive;
        let muted = cx.theme().muted_foreground;
        super::widgets::dialog(dialog, window, cx)
            .title(t("dialogs.shortcuts.title"))
            .w(px(672.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(tf("dialogs.shortcuts.reopen_hint", &[("key", &help_combo())])),
                    )
                    .child(
                        // Two columns side by side, as the web's `sm:columns-2` lays them out.
                        div()
                            .flex()
                            .gap_x_10()
                            .child(group(
                                t("dialogs.shortcuts.group_playback"),
                                playback_rows(),
                                cx,
                            ))
                            .child(group(t("dialogs.shortcuts.group_general"), general_rows(), cx)),
                    ),
            )
    });
}

fn playback_rows() -> Vec<(String, String)> {
    let secs = SEEK_SECS.to_string();
    vec![
        (t("dialogs.shortcuts.play_pause"), "Space / ;".into()),
        (t("dialogs.shortcuts.next_song"), format!("{MOD}F")),
        (t("dialogs.shortcuts.previous_song"), format!("{MOD}D")),
        (tf("player.skip_back", &[("seconds", &secs)]), "←".into()),
        (tf("player.skip_forward", &[("seconds", &secs)]), "→".into()),
        (t("dialogs.shortcuts.shuffle_queue"), format!("{MOD}S")),
        (t("dialogs.shortcuts.toggle_repeat"), format!("{MOD}R")),
        (t("dialogs.shortcuts.like_song"), format!("{MOD}L")),
        (t("dialogs.shortcuts.mute_unmute"), MUTE_COMBO.into()),
        (t("dialogs.shortcuts.volume_up"), format!("↑ / {MOD}>")),
        (t("dialogs.shortcuts.volume_down"), format!("↓ / {MOD}<")),
    ]
}

fn general_rows() -> Vec<(String, String)> {
    vec![
        (t("dialogs.shortcuts.refresh_page"), "F5".into()),
        (t("dialogs.shortcuts.zoom_in"), format!("{MOD}+")),
        (t("dialogs.shortcuts.zoom_out"), format!("{MOD}-")),
        (t("dialogs.shortcuts.reset_zoom"), format!("{MOD}0")),
        (t("dialogs.shortcuts.search_anywhere"), format!("{MOD}K")),
        (t("dialogs.shortcuts.toggle_now_playing"), format!("{MOD}E")),
        (t("dialogs.shortcuts.toggle_sidebar"), format!("{MOD}B")),
        (t("sidebar.find"), format!("{MOD}{SHIFT}F")),
        (t("dialogs.shortcuts.quit_app"), format!("{MOD}Q")),
        (t("dialogs.shortcuts.show_this_list"), help_combo()),
    ]
}

fn group(title: String, rows: Vec<(String, String)>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, border, mono) =
        (theme.muted_foreground, theme.border, theme.mono_font_family.clone());
    let last = rows.len().saturating_sub(1);
    div()
        .flex_1()
        .min_w_0()
        .mb_6()
        .child(div().mb_2().text_base().font_weight(FontWeight::SEMIBOLD).child(title))
        .children(rows.into_iter().enumerate().map(|(i, (what, keys))| {
            div()
                .flex()
                .items_center()
                .gap_4()
                .py_2()
                .when(i < last, |d| d.border_b_1().border_color(border))
                .child(div().flex_1().min_w_0().text_sm().text_color(muted).child(what))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(mono.clone())
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child(keys),
                )
        }))
        .into_any_element()
}

/// Settings > General's way in to the list (the chrome has no other): settings shuts first, two
/// stacked dialogs would leave the keys in the wrong one.
pub(super) fn settings_chip() -> impl IntoElement {
    let hint = t("settings.general.shortcuts_hint");
    let (before, after) = hint.split_once("{key}").unwrap_or((&hint, ""));
    let (before, after) = (SharedString::from(before.to_owned()), after.to_owned());
    motion::hovered("shortcuts-hint", move |h, _, cx| {
        let theme = cx.theme();
        let (fg, muted, wash) = (theme.foreground, theme.muted_foreground, theme.muted);
        let colour = motion::mix(muted, fg, h.t);
        let chip = div()
            .id("shortcuts-hint")
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .rounded(theme::radius_4xl())
            .border_1()
            .border_color(theme.border)
            .bg(motion::mix(wash.opacity(0.5), wash, h.t))
            .text_xs()
            .text_color(colour)
            .cursor_pointer()
            .child(icon("KeyboardIcon").size(px(14.)).text_color(colour))
            .child(
                div()
                    .flex()
                    .child(before.clone())
                    .child(
                        div()
                            .font_family(theme.mono_font_family.clone())
                            .font_weight(FontWeight::MEDIUM)
                            .child(help_combo()),
                    )
                    .child(after.clone()),
            )
            .on_click(|_, window, cx| {
                window.close_dialog(cx);
                open_list(window, cx);
            });
        div().flex().child(h.track(chip)).into_any_element()
    })
}

impl Shell {
    /// F5: the page on screen fetched again (`refreshView`). Also the way a menu that changes
    /// what a page lists fetches it again (`nav::block_artist`).
    pub(super) fn refresh(&mut self, window: &mut gpui::Window, cx: &mut gpui::Context<Self>) {
        match self.nav.read(cx).page.clone() {
            Page::Home => self.home.update(cx, |h, cx| h.reload(cx)),
            Page::Search => self.search.update(cx, |s, cx| s.search(cx)),
            Page::Library => self.library.update(cx, |l, cx| l.refresh(cx)),
            Page::History => self.history.update(cx, |h, cx| h.refresh(cx)),
            Page::Stats => self.stats.update(cx, |s, cx| s.refresh(cx)),
            Page::Album(_) | Page::Artist(_) | Page::Playlist(_) => {
                self.detail = None;
                self.show_page(window, cx);
            }
            // Read again under what shows: the filter, the sort and the place on the page stay.
            Page::Grid { .. } => {
                if let Some(g) = &self.grid {
                    g.update(cx, |g, cx| g.load(cx));
                }
            }
            // A folder lists the library's cards: the library is read again.
            Page::Folder(_) => self.library.update(cx, |l, cx| l.refresh(cx)),
            // A draft is not something to fetch again.
            Page::Editor(_) => {}
            Page::Team => {
                if let Some(p) = &self.team {
                    p.update(cx, |p, cx| p.refresh(cx));
                }
            }
            Page::Review => {
                if let Some(p) = &self.review {
                    p.update(cx, |p, cx| p.start(cx));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Shortcut::*;
    use super::*;

    fn key(s: &str) -> Keystroke {
        // `parse` takes a 'static str; a test can spare a few bytes.
        Keystroke::parse(Box::leak(s.to_owned().into_boxed_str())).unwrap()
    }
    const M: &str = if MAC { "cmd" } else { "ctrl" };

    #[test]
    fn plain_keys_stay_out_of_fields_and_owned_keys() {
        assert_eq!(shortcut(&key("space"), false, false, false), Some(PlayPause));
        assert_eq!(shortcut(&key(";"), false, false, true), Some(PlayPause));
        assert_eq!(shortcut(&key("space"), true, false, true), None);
        assert_eq!(shortcut(&key("left"), false, true, true), None);
        assert_eq!(shortcut(&key("shift-space"), false, false, true), None);
        assert_eq!(shortcut(&key("alt-left"), false, false, true), None);
    }

    #[test]
    fn arrows_need_a_song() {
        assert_eq!(shortcut(&key("right"), false, false, true), Some(Seek(SEEK_SECS)));
        assert_eq!(shortcut(&key("down"), false, false, true), Some(Volume(-VOLUME_STEP)));
        assert_eq!(shortcut(&key("up"), false, false, false), None);
    }

    #[test]
    fn page_keys_scroll_outside_fields() {
        assert_eq!(shortcut(&key("pagedown"), false, false, false), Some(Page(-1.)));
        assert_eq!(shortcut(&key("home"), false, false, true), Some(Page(ALL_PAGES)));
        assert_eq!(shortcut(&key("pageup"), true, false, true), None);
        assert_eq!(shortcut(&key("end"), false, true, true), None);
    }

    #[test]
    fn modified_keys_work_from_a_field() {
        assert_eq!(shortcut(&key(&format!("{M}-f")), true, false, false), Some(Next));
        assert_eq!(shortcut(&key(&format!("{M}-shift-.")), true, false, false), Some(Volume(5)));
        assert_eq!(shortcut(&key(&format!("{M}-{HELP_KEY}")), false, false, false), Some(List));
        assert_eq!(shortcut(&key(&format!("{M}-e")), false, false, false), None);
        assert_eq!(shortcut(&key(&format!("{M}-alt-m")), false, false, true), None);
        assert_eq!(shortcut(&key("f5"), true, false, false), Some(Refresh));
        assert_eq!(shortcut(&key(&format!("{M}-k")), true, false, false), Some(Palette));
        assert_eq!(shortcut(&key(&format!("{M}-b")), false, false, false), Some(Sidebar));
        assert_eq!(shortcut(&key(&format!("{M}-shift-f")), true, false, true), Some(FindLibrary));
        assert_eq!(shortcut(&key(&format!("{M}-f")), false, false, true), Some(Next));
    }

    #[test]
    fn a_global_combination_names_the_app_shortcut_it_shadows() {
        let cmd = if MAC { "Super" } else { "Ctrl" };
        assert_eq!(in_app(&format!("{cmd}+F")), Some(t("dialogs.shortcuts.next_song")));
        assert_eq!(in_app("Ctrl+Alt+Space"), None);
        assert_eq!(in_app(&format!("{cmd}+0")), Some(t("dialogs.shortcuts.reset_zoom")));
        assert_eq!(in_app("F5"), Some(t("dialogs.shortcuts.refresh_page")));
    }

    #[test]
    fn mute_takes_shift_on_mac_only() {
        let bare = shortcut(&key(&format!("{M}-m")), false, false, true);
        assert_eq!(bare, if MAC { None } else { Some(Mute) });
        assert_eq!(shortcut(&key(&format!("{M}-shift-m")), false, false, true), Some(Mute));
    }

    #[test]
    fn zoom_keys_work_from_a_field_too() {
        assert_eq!(shortcut(&key(&format!("{M}-=")), true, false, false), Some(Zoom(1)));
        assert_eq!(shortcut(&key(&format!("{M}-shift-=")), false, false, false), Some(Zoom(1)));
        assert_eq!(shortcut(&key(&format!("{M}-0")), false, false, false), Some(ZoomReset));
        let mut minus = key(&format!("{M}-a"));
        minus.key = "-".into();
        assert_eq!(shortcut(&minus, true, false, false), Some(Zoom(-1)));
    }
}
