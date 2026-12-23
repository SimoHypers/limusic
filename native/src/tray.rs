//! The system tray, as the Tauri app's: the app's icon, a click that brings the window back, and a
//! menu with Show, play or pause, next, previous, restart and quit. ✕ closes the window into it
//! (`ui::close_main`) while an icon is showing and Settings ▸ General ▸ Close to system tray is on;
//! on macOS ✕ always closes into the Dock, and the menu bar icon is one more way back.
//!
//! Two backends, as in the Tauri app. Linux: a StatusNotifierItem through ksni (D55); the
//! libappindicator route exposes no `Activate`, so a click could not bring the window back. Windows
//! and macOS: `tray-icon`, made and kept on the main thread, where both systems want it (D118).
//! A left click shows the window and the menu opens on a right click, so a click that restores
//! never also opens the menu behind it.
//!
//! The transport goes to the engine as the keys do, and what needs the window goes through the
//! window's channel.

use std::sync::atomic::{AtomicBool, Ordering};

/// Whether an icon exists to come back from. A bar with no StatusNotifierWatcher (i3bar, dwm, a
/// bare X11 session) shows none, and closing into a tray that is not there would leave the app
/// running with no way back but a second launch (#232). Off until the icon has registered, so a
/// close in the first moments of a launch on such a bar quits instead.
static AVAILABLE: AtomicBool = AtomicBool::new(false);

/// ksni found no watcher. It says so before `spawn` returns, so this tells a registered icon from
/// one waiting for a watcher.
#[cfg(target_os = "linux")]
static NO_WATCHER: AtomicBool = AtomicBool::new(false);

/// Playing or paused, for the menu's first transport item. Kept here rather than in the tray, so
/// a change that lands before the tray has registered is not lost.
static PLAYING: AtomicBool = AtomicBool::new(false);

pub fn available() -> bool {
    AVAILABLE.load(Ordering::Relaxed)
}

/// The engine's play state changed (`Frontend::tray_playing`).
pub fn set_playing(playing: bool) {
    PLAYING.store(playing, Ordering::Relaxed);
    imp::refresh();
}

/// The menu again in the app's language, after Settings changed it.
pub fn relabel() {
    imp::refresh();
}

pub use imp::{init, redraw, sync};

#[cfg(target_os = "linux")]
mod imp {
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, OnceLock};

    use ksni::menu::{MenuItem, StandardItem};
    use ksni::{Handle, Icon, OfflineReason, Tray, TrayMethods};
    use limusic_core::rt;
    use limusic_core::state::AppState;
    use tokio::sync::mpsc::UnboundedSender;

    use super::{AVAILABLE, NO_WATCHER, PLAYING};
    use crate::front::Msg;
    use crate::i18n::t;

    static HANDLE: OnceLock<Handle<LimusicTray>> = OnceLock::new();

    struct LimusicTray {
        state: Arc<AppState>,
        tx: UnboundedSender<Msg>,
    }

    impl LimusicTray {
        fn send(&self, msg: Msg) {
            let _ = self.tx.send(msg);
        }
    }

    impl Tray for LimusicTray {
        fn id(&self) -> String {
            "limusic".into()
        }

        fn title(&self) -> String {
            crate::APP_NAME.into()
        }

        /// The app's icon as StatusNotifierItem wants it: ARGB32 in network byte order.
        fn icon_pixmap(&self) -> Vec<Icon> {
            let img = crate::appicon::small();
            let (width, height) = (img.width() as i32, img.height() as i32);
            let mut data = img.into_raw();
            for px in data.chunks_exact_mut(4) {
                px.rotate_right(1); // [R,G,B,A] -> [A,R,G,B]
            }
            vec![Icon { width, height, data }]
        }

        fn watcher_online(&self) {
            NO_WATCHER.store(false, Ordering::Relaxed);
            AVAILABLE.store(true, Ordering::Relaxed);
        }

        /// No watcher on the bus, so no icon anywhere. Returning `true` keeps the service up, so a
        /// watcher that starts later (`snixembed`, a restarted bar) still gets the icon.
        fn watcher_offline(&self, reason: OfflineReason) -> bool {
            tracing::warn!("tray: no StatusNotifierWatcher ({reason:?}); closing the window quits");
            NO_WATCHER.store(true, Ordering::Relaxed);
            AVAILABLE.store(false, Ordering::Relaxed);
            true
        }

        /// A left click, where the bar sends one (Plasma, waybar).
        fn activate(&mut self, _x: i32, _y: i32) {
            self.send(Msg::Raise);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            let item = |label: String, act: fn(&mut Self)| {
                MenuItem::from(StandardItem {
                    label,
                    activate: Box::new(act),
                    ..Default::default()
                })
            };
            let playing = PLAYING.load(Ordering::Relaxed);
            vec![
                item(t("tray.show"), |tr| tr.send(Msg::Raise)),
                MenuItem::Separator,
                item(t(if playing { "player.pause" } else { "player.play" }), |tr| {
                    let st = tr.state.clone();
                    rt::spawn(async move { st.resume_or_toggle().await });
                }),
                item(t("player.next"), |tr| {
                    let st = tr.state.clone();
                    rt::spawn(async move { st.next_in_queue().await });
                }),
                item(t("player.previous"), |tr| {
                    let st = tr.state.clone();
                    rt::spawn(async move { st.prev_in_queue().await });
                }),
                MenuItem::Separator,
                item(t("tray.restart"), |tr| tr.send(Msg::Restart)),
                item(t("tray.quit"), |tr| tr.send(Msg::Quit)),
            ]
        }
    }

    /// Register the icon. A failure costs the tray, not the app: ✕ then quits.
    pub fn init(state: Arc<AppState>, tx: UnboundedSender<Msg>) {
        rt::spawn(async move {
            // A missing watcher becomes `watcher_offline` instead of an error, which keeps the
            // service up for one that starts later and is how `AVAILABLE` learns the truth.
            let tray = LimusicTray { state, tx };
            match tray.assume_sni_available(true).spawn().await {
                Ok(handle) => {
                    AVAILABLE.store(!NO_WATCHER.load(Ordering::Relaxed), Ordering::Relaxed);
                    let _ = HANDLE.set(handle);
                    // A play state that changed while it registered: its menu was built before.
                    refresh();
                }
                Err(e) => {
                    AVAILABLE.store(false, Ordering::Relaxed);
                    tracing::error!("tray: StatusNotifierItem registration failed: {e}");
                }
            }
        });
    }

    /// The icon again, after the user picked another.
    pub fn redraw() {
        refresh();
    }

    /// Build the menu and the icon again: ksni compares them with the last and sends what changed.
    pub fn refresh() {
        if let Some(handle) = HANDLE.get() {
            rt::spawn(async move {
                handle.update(|_| ()).await;
            });
        }
    }

    /// Only the main-thread backend asks for this (`Msg::TrayMenu`).
    pub fn sync() {}
}

#[cfg(any(windows, target_os = "macos"))]
mod imp {
    use std::cell::RefCell;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, OnceLock};

    use limusic_core::rt;
    use limusic_core::state::AppState;
    use tokio::sync::mpsc::UnboundedSender;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    use super::{AVAILABLE, PLAYING};
    use crate::front::Msg;
    use crate::i18n::t;

    /// The icon and the items whose labels change, on the main thread: the crate's menus are
    /// neither `Send` nor usable from another thread on either system.
    struct Live {
        tray: TrayIcon,
        show: MenuItem,
        play: MenuItem,
        next: MenuItem,
        prev: MenuItem,
        restart: MenuItem,
        quit: MenuItem,
    }

    impl Live {
        fn label(&self) {
            let playing = PLAYING.load(Ordering::Relaxed);
            self.show.set_text(t("tray.show"));
            self.play.set_text(t(if playing { "player.pause" } else { "player.play" }));
            self.next.set_text(t("player.next"));
            self.prev.set_text(t("player.previous"));
            self.restart.set_text(t("tray.restart"));
            self.quit.set_text(t("tray.quit"));
        }
    }

    thread_local! {
        static LIVE: RefCell<Option<Live>> = const { RefCell::new(None) };
    }

    /// The window's channel, for a change that arrives on another thread (the engine's play
    /// state) to reach the menu on the main one.
    static TX: OnceLock<UnboundedSender<Msg>> = OnceLock::new();

    /// The app's icon. Windows draws the notification area at `SM_CXSMICON` and stretches
    /// anything else unfiltered (half of the Tauri app's #225), so it is resampled to that; macOS
    /// gets it at 16 pt, the size of the menu bar's own items, sharp on Retina.
    fn icon() -> Result<Icon, String> {
        let img = crate::appicon::small();
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
            let s = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
            let img = crate::appicon::fit(&img, s);
            Icon::from_rgba(img.into_raw(), s, s).map_err(|e| e.to_string())
        }
        #[cfg(target_os = "macos")]
        {
            let (w, h) = img.dimensions();
            Icon::from_rgba_with_scale(img.into_raw(), w, h, f64::from(w) / 16.)
                .map_err(|e| e.to_string())
        }
    }

    /// Make the icon. A failure costs the tray, not the app: ✕ then quits (Windows) or only closes
    /// into the Dock (macOS).
    pub fn init(state: Arc<AppState>, tx: UnboundedSender<Msg>) {
        match make(state, tx.clone()) {
            Ok(live) => {
                live.label();
                LIVE.set(Some(live));
                let _ = TX.set(tx);
                AVAILABLE.store(true, Ordering::Relaxed);
            }
            Err(e) => tracing::error!("tray: the icon could not be made: {e}"),
        }
    }

    fn make(state: Arc<AppState>, tx: UnboundedSender<Msg>) -> Result<Live, String> {
        // Labelled by `label` once made, and again on each change.
        let item = || MenuItem::new("", true, None);
        let (show, play, next, prev, restart, quit) =
            (item(), item(), item(), item(), item(), item());
        let menu = Menu::new();
        menu.append_items(&[
            &show,
            &PredefinedMenuItem::separator(),
            &play,
            &next,
            &prev,
            &PredefinedMenuItem::separator(),
            &restart,
            &quit,
        ])
        .map_err(|e| e.to_string())?;
        let ids = [&show, &play, &next, &prev, &restart, &quit].map(|i| i.id().clone());
        let menu_tx = tx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            let send = |msg| {
                let _ = menu_tx.send(msg);
            };
            let st = state.clone();
            match ids.iter().position(|id| *id == e.id) {
                Some(0) => send(Msg::Raise),
                Some(1) => {
                    rt::spawn(async move { st.resume_or_toggle().await });
                }
                Some(2) => {
                    rt::spawn(async move { st.next_in_queue().await });
                }
                Some(3) => {
                    rt::spawn(async move { st.prev_in_queue().await });
                }
                Some(4) => send(Msg::Restart),
                Some(5) => send(Msg::Quit),
                _ => {}
            }
        })));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                let _ = tx.send(Msg::Raise);
            }
        }));
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip(crate::APP_NAME)
            .with_icon(icon()?)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Live { tray, show, play, next, prev, restart, quit })
    }

    /// Ask the main thread to relabel the menu (`Msg::TrayMenu`, then [`sync`]).
    pub fn refresh() {
        if let Some(tx) = TX.get() {
            let _ = tx.send(Msg::TrayMenu);
        }
    }

    /// On the main thread: the labels for the play state and language now.
    pub fn sync() {
        LIVE.with_borrow(|live| {
            if let Some(live) = live {
                live.label();
            }
        });
    }

    /// On the main thread: the icon again, after the user picked another.
    pub fn redraw() {
        LIVE.with_borrow(|live| {
            let Some(live) = live else { return };
            let set = icon().and_then(|i| live.tray.set_icon(Some(i)).map_err(|e| e.to_string()));
            if let Err(e) = set {
                tracing::warn!("tray: the icon could not be changed: {e}");
            }
        });
    }
}
