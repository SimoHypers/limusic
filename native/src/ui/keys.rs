//! App-wide keyboard shortcuts (`shortcuts.ts`) and the list of them (`KeyboardShortcuts.svelte`),
//! where a click on a shortcut's keys changes them (#876, D175).
//!
//! One keystroke interceptor, ahead of every focused control: the web's #551 is why. A kit button
//! keeps focus after a click and takes Space itself, so Space would press the last button clicked
//! instead of pausing. A key a text field or a focused control binds (a menu's arrows, a select's
//! Space) is left to it.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, App, Bounds, Context, Entity, FontWeight, Global, Keystroke,
    OperatingSystem, Pixels, SharedString, Subscription, WeakEntity, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, WindowExt as _};
use limusic_core::rt;
use limusic_core::state::AppState;

use super::nav::Page;
use super::{bar, engine, hotkeys, motion, nav, rating, theater, widgets, widgets::icon, Shell};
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

/// Where the keys the user changed are kept (`{"next_song": "right"}`, "" for no key at all).
const KEYS_KEY: &str = "native_app_keys";
const OS: OperatingSystem = if MAC {
    OperatingSystem::Mac
} else if cfg!(windows) {
    OperatingSystem::Windows
} else {
    OperatingSystem::Linux
};
/// macOS keeps ⌘H for "hide the window", so the list answers to ⌘/ there.
const HELP_KEY: &str = if MAC { "/" } else { "h" };

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Shortcut {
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
    Theater,
    Refresh,
    Palette,
    Back,
    Forward,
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

/// One line of the list: what the keys do, the name they are kept under, and the keys it has until
/// the user changes them (GPUI's form; every one of them is one `shortcut` knows).
struct Entry {
    does: Shortcut,
    id: &'static str,
    keys: &'static [&'static str],
}

const fn entry(does: Shortcut, id: &'static str, keys: &'static [&'static str]) -> Entry {
    Entry { does, id, keys }
}

const PLAYBACK: [Entry; 11] = [
    entry(Shortcut::PlayPause, "play_pause", &["space", ";"]),
    entry(Shortcut::Next, "next_song", &["secondary-f"]),
    entry(Shortcut::Prev, "previous_song", &["secondary-d"]),
    entry(Shortcut::Seek(-SEEK_SECS), "skip_back", &["left"]),
    entry(Shortcut::Seek(SEEK_SECS), "skip_forward", &["right"]),
    entry(Shortcut::Shuffle, "shuffle", &["secondary-s"]),
    entry(Shortcut::Repeat, "repeat", &["secondary-r"]),
    entry(Shortcut::Like, "like", &["secondary-l"]),
    // macOS keeps ⌘M for "minimize", so mute asks for ⇧ on top there.
    entry(Shortcut::Mute, "mute", if MAC { &["cmd-shift-m"] } else { &["ctrl-m"] }),
    entry(Shortcut::Volume(VOLUME_STEP), "volume_up", &["up", "secondary->"]),
    entry(Shortcut::Volume(-VOLUME_STEP), "volume_down", &["down", "secondary-<"]),
];

const GENERAL: [Entry; 13] = [
    entry(Shortcut::Back, "back", if MAC { &["cmd-[", "alt-left"] } else { &["alt-left"] }),
    entry(Shortcut::Forward, "forward", if MAC { &["cmd-]", "alt-right"] } else { &["alt-right"] }),
    entry(Shortcut::Refresh, "refresh", &["f5"]),
    entry(Shortcut::Zoom(1), "zoom_in", &["secondary-+"]),
    entry(Shortcut::Zoom(-1), "zoom_out", &["secondary--"]),
    entry(Shortcut::ZoomReset, "zoom_reset", &["secondary-0"]),
    entry(Shortcut::Palette, "palette", &["secondary-k"]),
    entry(Shortcut::PlayerView, "player_view", &["secondary-e"]),
    entry(Shortcut::Theater, "theater", &["secondary-t"]),
    entry(Shortcut::Sidebar, "sidebar", &["secondary-b"]),
    entry(Shortcut::FindLibrary, "find_library", &["secondary-shift-f"]),
    entry(Shortcut::Quit, "quit", &["secondary-q"]),
    entry(Shortcut::List, "list", if MAC { &["secondary-/"] } else { &["secondary-h"] }),
];

fn entries() -> impl Iterator<Item = &'static Entry> {
    PLAYBACK.iter().chain(&GENERAL)
}

/// What the list calls it. None for the page keys, which it leaves out.
fn title(s: Shortcut) -> Option<String> {
    use Shortcut::*;
    let secs = SEEK_SECS.to_string();
    Some(match s {
        Seek(by) if by < 0. => tf("player.skip_back", &[("seconds", &secs)]),
        Seek(_) => tf("player.skip_forward", &[("seconds", &secs)]),
        PlayPause => t("dialogs.shortcuts.play_pause"),
        Next => t("dialogs.shortcuts.next_song"),
        Prev => t("dialogs.shortcuts.previous_song"),
        Shuffle => t("dialogs.shortcuts.shuffle_queue"),
        Repeat => t("dialogs.shortcuts.toggle_repeat"),
        Like => t("dialogs.shortcuts.like_song"),
        Mute => t("dialogs.shortcuts.mute_unmute"),
        Volume(v) if v > 0 => t("dialogs.shortcuts.volume_up"),
        Volume(_) => t("dialogs.shortcuts.volume_down"),
        PlayerView => t("dialogs.shortcuts.toggle_now_playing"),
        Theater => t("player.theater_mode"),
        Refresh => t("dialogs.shortcuts.refresh_page"),
        Palette => t("dialogs.shortcuts.search_anywhere"),
        Back => t("common.back"),
        Forward => t("common.forward"),
        Quit => t("dialogs.shortcuts.quit_app"),
        List => t("dialogs.shortcuts.show_this_list"),
        Sidebar => t("dialogs.shortcuts.toggle_sidebar"),
        FindLibrary => t("sidebar.find"),
        Zoom(by) if by > 0 => t("dialogs.shortcuts.zoom_in"),
        Zoom(_) => t("dialogs.shortcuts.zoom_out"),
        ZoomReset => t("dialogs.shortcuts.reset_zoom"),
        Page(_) => return None,
    })
}

fn parse(keys: &str) -> Option<Keystroke> {
    Keystroke::parse_with_os(keys, OS).ok()
}

/// A word under a line of the list after its keys were asked to change.
enum Note {
    /// The keys were this other shortcut's, which gave them up.
    MovedFrom(Shortcut),
    /// The system hands them to this global hotkey before the window sees them.
    Global(hotkeys::Action),
}

/// The keys the user changed, over the ones `shortcut` knows: a changed shortcut answers to its
/// new keys only, and those keys do nothing else.
#[derive(Default)]
pub(super) struct Keymap {
    changed: Vec<(Shortcut, Option<Keystroke>)>,
    /// The line of the list waiting for its new keys.
    recording: Option<Shortcut>,
    note: Option<(Shortcut, Note)>,
}

struct Keys(Entity<Keymap>);
impl Global for Keys {}

fn keymap(cx: &App) -> Entity<Keymap> {
    cx.global::<Keys>().0.clone()
}

/// Read the changed keys, before the first window.
pub(super) fn load(state: &AppState, cx: &mut App) {
    let changed = state.db.get_setting(KEYS_KEY).map(|v| Keymap::read(&v)).unwrap_or_default();
    let keys = cx.new(|_| Keymap { changed, ..Default::default() });
    cx.set_global(Keys(keys));
}

impl Keymap {
    fn read(stored: &str) -> Vec<(Shortcut, Option<Keystroke>)> {
        let stored: std::collections::HashMap<String, String> =
            serde_json::from_str(stored).unwrap_or_default();
        entries()
            .filter_map(|e| {
                let keys = stored.get(e.id)?;
                // Keys that no longer read leave the shortcut the ones it came with.
                if keys.is_empty() {
                    Some((e.does, None))
                } else {
                    parse(keys).map(|k| (e.does, Some(k)))
                }
            })
            .collect()
    }

    fn written(&self) -> String {
        let keys: serde_json::Map<String, serde_json::Value> = entries()
            .filter_map(|e| {
                let (_, k) = self.changed.iter().find(|(s, _)| *s == e.does)?;
                let k = k.as_ref().map(|k| k.unparse(OS)).unwrap_or_default();
                Some((e.id.to_owned(), k.into()))
            })
            .collect();
        serde_json::Value::Object(keys).to_string()
    }

    /// [`shortcut`] with the user's own keys over it.
    fn resolve(&self, k: &Keystroke, typing: bool, owned: bool, playing: bool) -> Option<Shortcut> {
        use Shortcut::*;
        let same = |c: &Keystroke| c.key == k.key && c.modifiers == k.modifiers;
        let mine = self.changed.iter().find(|(_, c)| c.as_ref().is_some_and(same));
        if let Some(&(s, _)) = mine {
            let m = &k.modifiers;
            // What may type a character stays with the field, Ctrl+Alt (AltGr on Windows) and the
            // Mac's Option included.
            let types = (m.alt || !(m.control || m.platform)) && !is_f(&k.key);
            let off = owned
                || typing && types
                || !playing && matches!(s, Seek(_) | PlayerView | Theater | Like);
            return (!off).then_some(s);
        }
        let s = shortcut(k, typing, owned, playing)?;
        (!self.changed.iter().any(|(c, _)| *c == s)).then_some(s)
    }

    /// The keys `s` answers to now.
    fn keys(&self, s: Shortcut) -> Vec<Keystroke> {
        if let Some((_, k)) = self.changed.iter().find(|(c, _)| *c == s) {
            return k.iter().cloned().collect();
        }
        entries()
            .filter(|e| e.does == s)
            .flat_map(|e| e.keys)
            .filter_map(|k| parse(k))
            .filter(|k| self.resolve(k, false, false, true) == Some(s))
            .collect()
    }

    /// Give `s` the keys `k` (none: no keys at all), taking them from the shortcut that has them,
    /// which goes back to its own. Returns that shortcut.
    fn give(&mut self, s: Shortcut, k: Option<Keystroke>) -> Option<Shortcut> {
        let from = k.as_ref().and_then(|k| self.resolve(k, false, false, true));
        let from = from.filter(|f| *f != s);
        self.changed.retain(|(c, _)| *c != s && Some(*c) != from);
        // Its first keys again: as it came, with the others it had.
        if k.is_none() || k.as_ref().and_then(|k| self.resolve(k, false, false, true)) != Some(s) {
            self.changed.push((s, k));
        }
        from
    }

    fn record(&mut self, s: Option<Shortcut>, cx: &mut Context<Self>) {
        self.recording = s;
        self.note = None;
        cx.notify();
    }

    /// A key pressed while a line waits for one: Escape alone leaves it as it was, Backspace or
    /// Delete alone takes its keys off.
    fn recorded(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        let Some(s) = self.recording else { return };
        let m = &k.modifiers;
        let bare = !m.modified();
        let k = match k.key.as_str() {
            "escape" if bare => return self.record(None, cx),
            "backspace" | "delete" if bare => None,
            // Enter and Tab press buttons and move between them, and Escape closes: never taken.
            "enter" | "tab" | "escape" if !(m.control || m.alt || m.platform) => return,
            _ => Some(Keystroke { key_char: None, ..k.clone() }),
        };
        self.record(None, cx);
        self.note = self.give(s, k).map(|from| (s, Note::MovedFrom(from)));
        self.save(cx);
    }

    fn save(&self, cx: &mut Context<Self>) {
        nav::state(cx).db.set_setting(KEYS_KEY, &self.written());
        cx.notify();
        // The tooltips and the titlebar name the keys.
        cx.refresh_windows();
    }
}

fn is_f(key: &str) -> bool {
    key.strip_prefix('f').is_some_and(|n| n.parse::<u8>().is_ok())
}

/// A global hotkey fired while the list waits for keys: the system took them, so the list says
/// whose they are. True when it was waiting.
pub(super) fn heard_global(a: hotkeys::Action, cx: &mut App) -> bool {
    keymap(cx).update(cx, |m, cx| {
        let Some(s) = m.recording else { return false };
        m.record(None, cx);
        m.note = Some((s, Note::Global(a)));
        true
    })
}

/// The keys a tooltip shows for the shortcut that comes with `keys` (GPUI's form, `secondary` being
/// ⌘ on macOS and Ctrl elsewhere): the ones the user gave it, none if they took them off. Keys that
/// are no app-wide shortcut are shown as they are.
pub(super) fn current(keys: &str, cx: &App) -> Option<Keystroke> {
    let k = parse(keys)?;
    match shortcut(&k, false, false, true) {
        Some(s) => keymap(cx).read(cx).keys(s).into_iter().next(),
        None => Some(k),
    }
}

/// `k` as keycaps, one for each key held.
pub(super) fn caps(k: &Keystroke) -> Vec<String> {
    let m = &k.modifiers;
    let held = [(m.control, "Ctrl"), (m.alt, "Alt"), (m.shift, "Shift"), (m.platform, "Super")];
    let mut caps: Vec<String> =
        held.into_iter().filter(|(on, _)| *on).flat_map(|(_, n)| hotkeys::keycaps(n)).collect();
    caps.push(match k.key.as_str() {
        "left" => "←".into(),
        "right" => "→".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "pageup" => "Page Up".into(),
        "pagedown" => "Page Down".into(),
        key => hotkeys::capital(key),
    });
    caps
}

/// The list's own keys as text, for the lines that name them. None once they are taken off.
fn list_keys(cx: &App) -> Option<String> {
    let keys = keymap(cx).read(cx).keys(Shortcut::List).into_iter().next()?;
    Some(caps(&keys).join(if MAC { "" } else { "+" }))
}

/// What `k` means. `typing`: a text field has focus. `owned`: a focused control binds the key.
/// `playing`: a song is loaded (the arrows scroll and Ctrl+E/T/L do nothing without one).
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
        if m.alt && !m.control && !m.shift && !typing {
            return match key {
                "left" => Some(Back),
                "right" => Some(Forward),
                _ => None,
            };
        }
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
        "[" if MAC && !m.shift => Back,
        "]" if MAC && !m.shift => Forward,
        // `=` is the key `+` is on in most layouts, so Ctrl+= zooms in as in a browser; `+` is a
        // layout's own plus (or Shift+=) and the keypad's.
        "=" | "+" => Zoom(1),
        "-" => Zoom(-1),
        "0" => ZoomReset,
        "e" if playing => PlayerView,
        "t" if playing => Theater,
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
        super::nav::state(cx).friends.used();
        // It may open another page, which the last one's flick must not scroll.
        super::motion::stop_coast();
        // Settings › Hotkeys is recording a combination: every key is for it.
        let hk = hotkeys::entity(cx);
        if hk.read(cx).recording.is_some() {
            cx.stop_propagation();
            hk.update(cx, |h, cx| h.recorded(&ev.keystroke, cx));
            return;
        }
        // The same for a line of the shortcuts' list.
        let keymap = keymap(cx);
        if keymap.read(cx).recording.is_some() {
            cx.stop_propagation();
            keymap.update(cx, |m, cx| m.recorded(&ev.keystroke, cx));
            return;
        }
        let typing = ev.context_stack.iter().any(|c| c.contains("Input"));
        // On macOS, gpui-base binds ⌘[ / ⌘] to Outdent / Indent on every Input (even single-line
        // ones); let those pass so ⌘[ / ⌘] still navigate from a text field.
        let owned = cx
            .key_bindings()
            .borrow()
            .bindings_for_input(&[ev.keystroke.clone()], &ev.context_stack)
            .0
            .iter()
            .any(|b| {
                !(MAC
                    && (b.action().as_any().is::<gpui_component::input::Indent>()
                        || b.action().as_any().is::<gpui_component::input::Outdent>()))
            });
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
        // Tab with nothing focused starts at the page's songs (D210).
        if ev.keystroke.key == "tab"
            && !ev.keystroke.modifiers.modified()
            && !super::mini::is(window, cx)
            && shell.update(cx, |shell, cx| shell.tab_to_rows(window, cx))
        {
            cx.stop_propagation();
            return;
        }
        let s = keymap.read(cx).resolve(&ev.keystroke, typing, owned, playing);
        let Some(s) = s else { return };
        // The mini player keeps the transport keys; what changes the main window is not its own.
        if super::mini::is(window, cx)
            && matches!(
                s,
                Shortcut::Refresh
                    | Shortcut::Back
                    | Shortcut::Forward
                    | Shortcut::PlayerView
                    | Shortcut::Theater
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
pub(super) fn in_app(combo: &str, cx: &App) -> Option<String> {
    title(keymap(cx).read(cx).resolve(&stroke(combo), false, false, true)?)
}

/// A stored global combination as the window would hear it.
fn stroke(combo: &str) -> Keystroke {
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
    k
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
        Theater => theater::set_open(!shell.panels.read(cx).theater, window, cx),
        Refresh => shell.refresh(window, cx),
        Back => {
            nav::back(cx);
        }
        Forward => {
            nav::forward(cx);
        }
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
    static LIST: RefCell<Option<WeakEntity<KeyList>>> = const { RefCell::new(None) };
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
    let list = cx.new(|cx| {
        let keymap = keymap(cx);
        KeyList {
            _subs: [
                cx.observe(&keymap, |_, _, cx| cx.notify()),
                // Shut while a line waits for its keys: the next key is the app's again.
                cx.on_release(move |_, cx| keymap.update(cx, |m, cx| m.record(None, cx))),
            ],
        }
    });
    LIST.with_borrow_mut(|l| *l = Some(list.downgrade()));
    window.open_dialog(cx, move |dialog, window, cx| {
        widgets::dialog(dialog, window, cx)
            .title(t("dialogs.shortcuts.title"))
            .w(px(720.))
            .child(list.clone())
    });
}

/// The list: every shortcut with its keys, each a button that waits for new ones.
struct KeyList {
    _subs: [Subscription; 2],
}

impl Render for KeyList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let changed = !keymap(cx).read(cx).changed.is_empty();
        let hint = t("dialogs.shortcuts.change_hint");
        let hint = match list_keys(cx) {
            Some(k) => format!("{hint} {}", tf("dialogs.shortcuts.reopen_hint", &[("key", &k)])),
            None => hint,
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .min_h(px(32.))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(div().flex_1().min_w_0().text_sm().text_color(muted).child(hint))
                    .when(changed, |d| {
                        d.child(
                            widgets::button("keys-reset")
                                .outline()
                                .label(t("settings.hotkeys.reset"))
                                .flex_none()
                                .on_click(|_, _, cx| {
                                    keymap(cx).update(cx, |m, cx| {
                                        m.changed.clear();
                                        m.record(None, cx);
                                        m.save(cx);
                                    })
                                }),
                        )
                    }),
            )
            .child(
                // Two columns side by side, as the web's `sm:columns-2` lays them out.
                div()
                    .flex()
                    .gap_x_8()
                    .child(group(t("dialogs.shortcuts.group_playback"), &PLAYBACK, cx))
                    .child(group(t("dialogs.shortcuts.group_general"), &GENERAL, cx)),
            )
    }
}

fn group(title: String, entries: &'static [Entry], cx: &App) -> AnyElement {
    let border = cx.theme().border;
    let last = entries.len() - 1;
    div()
        .flex_1()
        .min_w_0()
        .child(div().mb_1().text_base().font_weight(FontWeight::SEMIBOLD).child(title))
        .children(
            entries
                .iter()
                .enumerate()
                .map(|(i, e)| line(e, cx).when(i < last, |d| d.border_b_1().border_color(border))),
        )
        .into_any_element()
}

/// One shortcut: what it does, its keys at the right, and a word under them after a change.
fn line(e: &'static Entry, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let (muted, primary) = (theme.muted_foreground, theme.primary);
    let m = keymap(cx);
    let m = m.read(cx);
    let recording = m.recording == Some(e.does);
    let keys = m.keys(e.does);
    let content = if recording {
        div().text_xs().text_color(primary).child(t("dialogs.shortcuts.press_key"))
    } else if keys.is_empty() {
        div().text_xs().italic().text_color(muted.opacity(0.7)).child(t("settings.hotkeys.off"))
    } else {
        div().flex().items_center().gap_1p5().children(keys.iter().map(|k| {
            div().flex().items_center().gap(px(3.)).children(
                caps(k)
                    .iter()
                    .map(|c| super::topbar::keycap(c, theme.foreground, theme.foreground)),
            )
        }))
    };
    let does = e.does;
    let button = widgets::button(e.id)
        .custom(widgets::ghost(theme.foreground, cx))
        .when(recording, |b| b.bg(primary.opacity(0.1)))
        .flex_none()
        .h(px(28.))
        .px_2()
        .child(content)
        .when(!recording, |b| b.tooltip(t("settings.hotkeys.rebind")))
        .on_click(move |_, _, cx| {
            keymap(cx).update(cx, |m, cx| m.record((!recording).then_some(does), cx))
        });
    let note = match &m.note {
        _ if recording => Some(t("settings.hotkeys.cancel_hint")),
        Some((s, note)) if *s == e.does => match note {
            Note::MovedFrom(from) => {
                title(*from).map(|a| tf("settings.hotkeys.moved_from", &[("action", &a)]))
            }
            Note::Global(a) => Some(tf("dialogs.shortcuts.is_global", &[("action", &a.title())])),
        },
        _ => None,
    };
    div()
        .py(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(muted)
                        .child(title(e.does).unwrap_or_default()),
                )
                .child(button),
        )
        .children(note.map(|n| div().pb_1().text_xs().text_color(muted).child(n)))
}

/// Shut settings and open the list: two stacked dialogs would leave the keys in the wrong one.
pub(super) fn from_settings(window: &mut Window, cx: &mut App) {
    window.close_dialog(cx);
    open_list(window, cx);
}

/// Settings > General's way in to the list; its other one is a row of Global Hotkeys.
pub(super) fn settings_chip(cx: &App) -> impl IntoElement {
    let keys = list_keys(cx);
    // With the list's own keys taken off, there are none to name.
    let hint = match keys {
        Some(_) => t("settings.general.shortcuts_hint"),
        None => t("dialogs.shortcuts.title"),
    };
    let (before, after) = hint.split_once("{key}").unwrap_or((&hint, ""));
    let (before, after) = (SharedString::from(before.to_owned()), after.to_owned());
    motion::hovered("shortcuts-hint", move |h, _, cx| {
        let theme = cx.theme();
        let (fg, muted, wash) = (theme.foreground, theme.muted_foreground, theme.muted);
        let colour = motion::mix(muted, fg, h.t);
        let chip = div()
            .id("shortcuts-hint")
            .min_w_0()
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
                    .min_w_0()
                    .flex()
                    .child(div().min_w_0().truncate().child(before.clone()))
                    .child(
                        div()
                            .font_family(theme.mono_font_family.clone())
                            .font_weight(FontWeight::MEDIUM)
                            .children(keys.clone()),
                    )
                    .child(div().min_w_0().truncate().child(after.clone())),
            )
            .on_click(|_, window, cx| from_settings(window, cx));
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
        assert_eq!(shortcut(&key("alt-left"), false, false, true), Some(Back));
        assert_eq!(shortcut(&key("alt-right"), false, false, true), Some(Forward));
        assert_eq!(shortcut(&key("alt-left"), true, false, true), None);
        assert_eq!(shortcut(&key("shift-alt-left"), false, false, true), None);
        assert_eq!(shortcut(&key("ctrl-alt-right"), false, false, true), None);
    }

    #[test]
    fn back_and_forward_bracket_keys_are_mac_only_and_work_in_fields() {
        let back = shortcut(&key("cmd-["), true, false, false);
        let forward = shortcut(&key("cmd-]"), true, false, false);
        assert_eq!(back, if MAC { Some(Back) } else { None });
        assert_eq!(forward, if MAC { Some(Forward) } else { None });
        assert_eq!(shortcut(&key("cmd-shift-["), false, false, false), None);
        assert_eq!(shortcut(&key("cmd-shift-]"), false, false, false), None);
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
        assert_eq!(shortcut(&key(&format!("{M}-t")), false, false, false), None);
        assert_eq!(shortcut(&key(&format!("{M}-alt-m")), false, false, true), None);
        assert_eq!(shortcut(&key("f5"), true, false, false), Some(Refresh));
        assert_eq!(shortcut(&key(&format!("{M}-k")), true, false, false), Some(Palette));
        assert_eq!(shortcut(&key(&format!("{M}-b")), false, false, false), Some(Sidebar));
        assert_eq!(shortcut(&key(&format!("{M}-shift-f")), true, false, true), Some(FindLibrary));
        assert_eq!(shortcut(&key(&format!("{M}-f")), false, false, true), Some(Next));
    }

    #[test]
    fn a_global_combination_is_the_app_shortcut_it_shadows() {
        let cmd = if MAC { "Super" } else { "Ctrl" };
        let means = |combo: &str| shortcut(&stroke(combo), false, false, true);
        assert_eq!(means(&format!("{cmd}+F")), Some(Next));
        assert_eq!(means("Ctrl+Alt+Space"), None);
        assert_eq!(means(&format!("{cmd}+0")), Some(ZoomReset));
        assert_eq!(means("F5"), Some(Refresh));
    }

    /// The list says what `shortcut` does, and each line keeps its keys under a name of its own.
    #[test]
    fn every_line_of_the_list_has_keys_that_do_what_it_says() {
        let mut ids = Vec::new();
        for e in entries() {
            assert!(title(e.does).is_some());
            assert!(!ids.contains(&e.id), "{}", e.id);
            ids.push(e.id);
            for k in e.keys {
                let k = parse(k).unwrap_or_else(|| panic!("{k} is not a key"));
                assert_eq!(shortcut(&k, false, false, true), Some(e.does), "{}", e.id);
            }
        }
    }

    #[test]
    fn changed_keys_move_a_shortcut_and_what_had_them_gives_them_up() {
        let mut m = Keymap::default();
        let hears = |m: &Keymap, k: &str| m.resolve(&key(k), false, false, true);
        // #876: the arrows change the song.
        assert_eq!(m.give(Next, Some(key("right"))), Some(Seek(SEEK_SECS)));
        assert_eq!(m.give(Prev, Some(key("left"))), Some(Seek(-SEEK_SECS)));
        assert_eq!(hears(&m, "right"), Some(Next));
        assert_eq!(hears(&m, &format!("{M}-f")), None);
        assert!(m.keys(Seek(SEEK_SECS)).is_empty());
        assert_eq!(m.keys(Volume(VOLUME_STEP)).len(), 2);
        // The same after a restart.
        let back = Keymap { changed: Keymap::read(&m.written()), ..Default::default() };
        assert_eq!(hears(&back, "left"), Some(Prev));
        assert_eq!(back.changed.len(), 2);
        // Taken back by the shortcut they came with: both are as they were.
        assert_eq!(m.give(Seek(SEEK_SECS), Some(key("right"))), Some(Next));
        assert_eq!(hears(&m, "right"), Some(Seek(SEEK_SECS)));
        assert_eq!(hears(&m, &format!("{M}-f")), Some(Next));
        assert_eq!(m.changed.len(), 1);
    }

    #[test]
    fn a_shortcut_can_have_no_keys_and_a_typed_character_stays_in_the_field() {
        let mut m = Keymap::default();
        assert_eq!(m.give(Quit, None), None);
        assert_eq!(m.resolve(&key(&format!("{M}-q")), false, false, false), None);
        assert!(Keymap::read(&m.written()).iter().any(|(s, k)| *s == Quit && k.is_none()));
        m.give(Next, Some(key("n")));
        m.give(Shuffle, Some(key("ctrl-alt-q")));
        m.give(Refresh, Some(key("f6")));
        assert_eq!(m.resolve(&key("n"), false, false, true), Some(Next));
        assert_eq!(m.resolve(&key("n"), true, false, true), None);
        assert_eq!(m.resolve(&key("ctrl-alt-q"), true, false, true), None);
        assert_eq!(m.resolve(&key("f6"), true, false, false), Some(Refresh));
        // Junk in the setting, or a name from another version: the keys it came with.
        assert!(Keymap::read("nonsense").is_empty());
        assert!(Keymap::read(r#"{"gone": "x", "quit": "a-b-c"}"#).is_empty());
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
