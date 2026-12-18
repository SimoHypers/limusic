//! Global hotkeys, the platform half: getting a key combination to the app while another app has
//! the keyboard (D104). What each action does is `ui::hotkeys`; the bindings themselves are kept by
//! core (`limusic_core::hotkeys`), shared with the Tauri app.
//!
//! Two routes. Windows, macOS and an X11 session register each combination with the system
//! (`global-hotkey`, the crate under the Tauri app's plugin). A Wayland session cannot: no client
//! may read keys meant for another, and the Tauri app's X11 grab only fired while its own window
//! had focus. There the desktop's GlobalShortcuts portal owns the keys: KDE and GNOME show their
//! own dialog to assign them (our combination is offered as the suggestion), Hyprland lists them
//! for a `global` bind. Either way a press arrives here as `Msg::Hotkey`.

use std::collections::HashMap;

use tokio::sync::mpsc::UnboundedSender;

use crate::front::Msg;

/// Who the app is to the desktop's shortcuts portal: the profile's identifier, which Hyprland
/// shows as the prefix of each shortcut (`com.limusic.desktop:play_pause`) and KDE and GNOME file
/// the keys under.
pub const APP_ID: &str = "com.limusic.desktop";

/// How keys reach the app on this desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// The app registers each combination itself (Windows, macOS, X11).
    Direct,
    /// The desktop assigns the keys (KDE, GNOME and others through the portal).
    Portal,
    /// The portal lists the shortcuts and a `global` bind in Hyprland's config triggers them.
    Hyprland,
    /// No way in: a Wayland desktop without the portal. A key the desktop binds to
    /// `limusic-native --hotkey <action>` still works.
    Command,
}

/// Where one binding stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Registered: the key works anywhere.
    Live,
    /// The system turned it down, most often because another app holds it.
    Refused,
    /// The portal took it; the desktop says it is on this key (its own wording).
    Desktop(String),
    /// The portal took it, and no key is assigned to it in the desktop yet.
    Unassigned,
    /// Sent to the desktop, no answer yet.
    Waiting,
}

/// A binding to register: the action's stored name, its combination as core stores it
/// ("Ctrl+Alt+Space"), and what it does, in the app's language, for the desktop's list.
pub struct Binding {
    pub id: &'static str,
    pub combo: String,
    pub description: String,
}

/// What the platform half tells the window.
#[derive(Debug)]
pub enum News {
    Pressed(String),
    Statuses(Vec<(String, Status)>),
    /// The portal turned out to be missing: the route is `Command` from now on.
    NoPortal,
}

pub fn route() -> Route {
    if !wayland() {
        return Route::Direct;
    }
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        Route::Hyprland
    } else {
        Route::Portal
    }
}

fn wayland() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// Why a combination cannot be a global hotkey, before the system is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Not a key combination at all.
    Unreadable,
    /// A plain key (or Shift and a key): grabbed globally it would be taken from every app. F-keys
    /// are the exception, nothing types with them.
    NeedsModifier,
}

/// The Tauri app's rule (`parse_shortcut`), so a combination one app takes the other takes too.
pub fn check(combo: &str) -> Result<(), Refusal> {
    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    let key: HotKey = combo.trim().parse().map_err(|_| Refusal::Unreadable)?;
    let modified = key.mods.intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER);
    use Code::*;
    #[rustfmt::skip]
    let fkey = matches!(key.key, F1 | F2 | F3 | F4 | F5 | F6 | F7 | F8 | F9 | F10 | F11 | F12
        | F13 | F14 | F15 | F16 | F17 | F18 | F19 | F20 | F21 | F22 | F23 | F24);
    if !modified && !fkey {
        return Err(Refusal::NeedsModifier);
    }
    Ok(())
}

/// Register `bindings` in place of what was registered before; none turns every key off. The
/// direct route answers at once; the portal answers `Waiting` now and the rest as `News` later.
pub fn apply(bindings: Vec<Binding>, route: Route) -> HashMap<String, Status> {
    let Some(tx) = TX.get() else { return HashMap::new() };
    match route {
        Route::Direct => direct::apply(bindings, tx),
        Route::Portal | Route::Hyprland => portal::apply(bindings, tx),
        Route::Command => HashMap::new(),
    }
}

static TX: std::sync::OnceLock<UnboundedSender<Msg>> = std::sync::OnceLock::new();

/// Where presses go: the window's channel. Once, at start.
pub fn init(tx: UnboundedSender<Msg>) {
    let _ = TX.set(tx);
}

/// The portal's trigger format (the XDG shortcuts spec: `CTRL+ALT+space`), from core's
/// `Ctrl+Alt+Space`. Keys are xkb keysym names, as in the web's Hyprland copy.
pub fn xdg_trigger(combo: &str) -> String {
    combo
        .split('+')
        .map(|t| match t.trim() {
            "Ctrl" | "Control" => "CTRL".to_owned(),
            "Alt" | "Option" => "ALT".to_owned(),
            "Shift" => "SHIFT".to_owned(),
            "Super" | "Cmd" | "Command" => "LOGO".to_owned(),
            key => keysym(key),
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// A key token as xkb names it.
pub fn keysym(key: &str) -> String {
    let name = match key {
        "Up" | "ArrowUp" => "Up",
        "Down" | "ArrowDown" => "Down",
        "Left" | "ArrowLeft" => "Left",
        "Right" | "ArrowRight" => "Right",
        "PageUp" => "Prior",
        "PageDown" => "Next",
        "Space" => "space",
        "Enter" => "Return",
        "Backspace" => "BackSpace",
        "-" => "minus",
        "=" => "equal",
        "[" => "bracketleft",
        "]" => "bracketright",
        "\\" => "backslash",
        ";" => "semicolon",
        "'" => "apostrophe",
        "," => "comma",
        "." => "period",
        "/" => "slash",
        "`" => "grave",
        k => {
            if let Some(n) = k.strip_prefix("Numpad").filter(|n| n.len() == 1) {
                return format!("KP_{n}");
            }
            // A letter is lowercase in xkb; F-keys, Home, End, Insert, Delete, Tab keep theirs.
            if k.len() == 1 {
                return k.to_lowercase();
            }
            k
        }
    };
    name.to_owned()
}

/// Windows, macOS and X11: the system holds each combination for us.
mod direct {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    use global_hotkey::hotkey::HotKey;
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
    use tokio::sync::mpsc::UnboundedSender;

    use super::{Binding, News, Status};
    use crate::front::Msg;

    thread_local! {
        /// Made on the main thread, which runs the event loop both Windows and macOS need it on;
        /// kept there with what it registered, to take it back.
        static MANAGER: RefCell<Option<(GlobalHotKeyManager, Vec<HotKey>)>> =
            const { RefCell::new(None) };
    }

    /// Hotkey id to action name, read on whichever thread the crate reports a press from.
    fn ids() -> &'static Mutex<HashMap<u32, String>> {
        static IDS: OnceLock<Mutex<HashMap<u32, String>>> = OnceLock::new();
        IDS.get_or_init(Default::default)
    }

    pub fn apply(bindings: Vec<Binding>, tx: &UnboundedSender<Msg>) -> HashMap<String, Status> {
        let mut out = HashMap::new();
        MANAGER.with_borrow_mut(|slot| {
            if slot.is_none() {
                if bindings.is_empty() {
                    return;
                }
                match GlobalHotKeyManager::new() {
                    Ok(m) => {
                        let tx = tx.clone();
                        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
                            if e.state() != HotKeyState::Pressed {
                                return;
                            }
                            let name = ids().lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(name) = name.get(&e.id()) {
                                let _ = tx.send(Msg::Hotkey(News::Pressed(name.clone())));
                            }
                        }));
                        *slot = Some((m, Vec::new()));
                    }
                    Err(e) => {
                        tracing::warn!("global hotkeys: no manager: {e}");
                        for b in &bindings {
                            out.insert(b.id.to_owned(), Status::Refused);
                        }
                        return;
                    }
                }
            }
            let Some((manager, held)) = slot.as_mut() else { return };
            // One at a time: Windows' `unregister_all` stops at the first failure and leaves the
            // rest grabbed. A key that stays grabbed stays held, and the next apply tries again.
            held.retain(|k| match manager.unregister(*k) {
                Ok(()) => false,
                Err(e) => {
                    tracing::warn!("global hotkeys: unregistering: {e}");
                    true
                }
            });
            let mut map = HashMap::new();
            for b in bindings {
                let status = match b.combo.parse::<HotKey>() {
                    Ok(key) if super::check(&b.combo).is_ok() => match manager.register(key) {
                        Ok(()) => {
                            held.push(key);
                            map.insert(key.id(), b.id.to_owned());
                            Status::Live
                        }
                        Err(e) => {
                            tracing::warn!(action = b.id, combo = %b.combo, "global hotkey refused: {e}");
                            Status::Refused
                        }
                    },
                    _ => Status::Refused,
                };
                out.insert(b.id.to_owned(), status);
            }
            *ids().lock().unwrap_or_else(|e| e.into_inner()) = map;
        });
        out
    }
}

/// Wayland: the desktop's GlobalShortcuts portal. One session at a time, on the engine's runtime
/// (ashpd here runs on async-io, never zbus's tokio feature: see the tray's note in Cargo.toml).
#[cfg(target_os = "linux")]
mod portal {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut, Shortcut};
    use futures_util::StreamExt as _;
    use tokio::sync::mpsc::UnboundedSender;
    use tokio::sync::oneshot;

    use super::{Binding, News, Status, APP_ID};
    use crate::front::Msg;

    /// The running session: the sender that stops it, and a receiver that resolves once its task
    /// has ended (its sender is dropped then, whatever way the task ended).
    type Running = (oneshot::Sender<()>, oneshot::Receiver<()>);
    static STOP: Mutex<Option<Running>> = Mutex::new(None);

    pub fn apply(bindings: Vec<Binding>, tx: &UnboundedSender<Msg>) -> HashMap<String, Status> {
        let mut slot = STOP.lock().unwrap_or_else(|e| e.into_inner());
        // The next session opens once the last has closed, so the desktop never sees two at once.
        let before = slot.take().map(|(stop, ended)| {
            let _ = stop.send(());
            ended
        });
        let out: HashMap<String, Status> =
            bindings.iter().map(|b| (b.id.to_owned(), Status::Waiting)).collect();
        if bindings.is_empty() {
            // Nothing runs now, but a session may still be closing: the next apply waits on it.
            *slot = before.map(|ended| (oneshot::channel().0, ended));
            return out;
        }
        let (stop_tx, stop) = oneshot::channel();
        let (ended_tx, ended) = oneshot::channel::<()>();
        *slot = Some((stop_tx, ended));
        drop(slot);
        let tx = tx.clone();
        limusic_core::rt::spawn(async move {
            let _ended = ended_tx;
            if let Some(before) = before {
                let _ = before.await;
            }
            let wanted: Vec<String> = bindings.iter().map(|b| b.id.to_owned()).collect();
            if let Err(e) = session(bindings, &tx, stop).await {
                tracing::warn!("global shortcuts portal: {e}");
                // No portal, or one that will not serve this app: the desktop's own command is
                // the way. Anything else (the session bus away a moment) waits for the next apply.
                let news = if absent(&e) {
                    News::NoPortal
                } else {
                    News::Statuses(wanted.into_iter().map(|id| (id, Status::Refused)).collect())
                };
                let _ = tx.send(Msg::Hotkey(news));
            }
        });
        out
    }

    /// The desktop has no shortcuts portal, or its portal turns this app away.
    fn absent(e: &ashpd::Error) -> bool {
        match e {
            ashpd::Error::PortalNotFound(_)
            | ashpd::Error::RequiresVersion(..)
            | ashpd::Error::Portal(_) => true,
            ashpd::Error::Zbus(zbus::Error::MethodError(name, ..)) => matches!(
                name.as_str(),
                "org.freedesktop.DBus.Error.ServiceUnknown"
                    | "org.freedesktop.DBus.Error.UnknownInterface"
                    | "org.freedesktop.DBus.Error.UnknownMethod"
                    | "org.freedesktop.DBus.Error.UnknownObject"
            ),
            _ => false,
        }
    }

    fn statuses(bound: &[Shortcut], wanted: &[String]) -> Vec<(String, Status)> {
        wanted
            .iter()
            .map(|id| {
                let status = match bound.iter().find(|s| s.id() == id) {
                    Some(s) if !s.trigger_description().trim().is_empty() => {
                        Status::Desktop(s.trigger_description().trim().to_owned())
                    }
                    _ => Status::Unassigned,
                };
                (id.clone(), status)
            })
            .collect()
    }

    async fn session(
        bindings: Vec<Binding>,
        tx: &UnboundedSender<Msg>,
        mut stop: oneshot::Receiver<()>,
    ) -> Result<(), ashpd::Error> {
        // A connection of our own: the portal learns who an app outside a sandbox is from the first
        // call on its connection (the host registry), and GPUI has made calls on the shared one long
        // before. Without it the portal answers "An app id is required". An older portal has no
        // registry and works out the app itself, so a failed register is not the end.
        let conn = zbus::Connection::session().await?;
        if let Err(e) =
            ashpd::register_host_app_with_connection(conn.clone(), APP_ID.try_into()?).await
        {
            tracing::debug!("global shortcuts: no host registry: {e}");
        }
        let portal = GlobalShortcuts::with_connection(conn).await?;
        let session = portal.create_session(Default::default()).await?;
        let wanted: Vec<String> = bindings.iter().map(|b| b.id.to_owned()).collect();
        let shortcuts: Vec<NewShortcut> = bindings
            .iter()
            .map(|b| {
                let trigger = super::xdg_trigger(&b.combo);
                NewShortcut::new(b.id, b.description.clone()).preferred_trigger(trigger.as_str())
            })
            .collect();
        // Listen first: a key pressed right after the desktop's dialog closes is not lost.
        let mut pressed = portal.receive_activated().await?;
        let mut changed = portal.receive_shortcuts_changed().await?;
        // The desktop may ask the listener first, and they may turn hotkeys off or change a key
        // meanwhile: then the question goes with the session, and nothing it answers is told.
        let answer = tokio::select! {
            _ = &mut stop => {
                let _ = session.close().await;
                return Ok(());
            }
            answer = portal.bind_shortcuts(&session, &shortcuts, None, Default::default()) => answer?,
        };
        match answer.response() {
            Ok(bound) => {
                let _ = tx.send(Msg::Hotkey(News::Statuses(statuses(bound.shortcuts(), &wanted))));
            }
            // Turned down in the desktop's dialog: nothing is bound, and nothing listens.
            Err(e) => {
                tracing::info!("global shortcuts: the desktop did not bind them: {e}");
                let none = wanted.iter().map(|id| (id.clone(), Status::Refused)).collect();
                let _ = tx.send(Msg::Hotkey(News::Statuses(none)));
                let _ = session.close().await;
                return Ok(());
            }
        }
        // The portal sends a session's signals to its own connection only, and this app holds one
        // session at a time (the last closes before the next opens); an id not ours is ignored.
        loop {
            tokio::select! {
                _ = &mut stop => break,
                Some(e) = pressed.next() => {
                    if wanted.iter().any(|id| id == e.shortcut_id()) {
                        let _ = tx.send(Msg::Hotkey(News::Pressed(e.shortcut_id().to_owned())));
                    }
                }
                Some(c) = changed.next() => {
                    let _ = tx.send(Msg::Hotkey(News::Statuses(statuses(c.shortcuts(), &wanted))));
                }
                else => break,
            }
        }
        let _ = session.close().await;
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
mod portal {
    use std::collections::HashMap;

    use tokio::sync::mpsc::UnboundedSender;

    use super::{Binding, Status};
    use crate::front::Msg;

    pub fn apply(_: Vec<Binding>, _: &UnboundedSender<Msg>) -> HashMap<String, Status> {
        HashMap::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tauri_rule_holds() {
        assert!(check("Ctrl+Alt+Space").is_ok());
        assert!(check("Ctrl+Shift+F1").is_ok());
        assert!(check("Super+Numpad5").is_ok());
        assert!(check("F13").is_ok());
        assert_eq!(check("Space"), Err(Refusal::NeedsModifier));
        assert_eq!(check("Shift+Enter"), Err(Refusal::NeedsModifier));
        assert_eq!(check("Ctrl+Alt"), Err(Refusal::Unreadable));
        assert_eq!(check(""), Err(Refusal::Unreadable));
        for combo in limusic_core::hotkeys::HotkeysConfig::default().bindings.values() {
            assert!(check(combo).is_ok(), "{combo}");
        }
    }

    #[test]
    fn portal_triggers_use_keysym_names() {
        assert_eq!(xdg_trigger("Ctrl+Alt+Space"), "CTRL+ALT+space");
        assert_eq!(xdg_trigger("Ctrl+Alt+PageUp"), "CTRL+ALT+Prior");
        assert_eq!(xdg_trigger("Super+Shift+K"), "LOGO+SHIFT+k");
        assert_eq!(xdg_trigger("Ctrl+Numpad5"), "CTRL+KP_5");
        assert_eq!(xdg_trigger("Alt+F13"), "ALT+F13");
    }
}
