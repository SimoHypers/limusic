//! The system tray, as the Tauri app's: the app's icon, a click that brings the window back, and a
//! menu with Show, play or pause, next, previous, restart and quit. ✕ closes the window into it
//! (`ui::close_main`) while an icon is showing and Settings ▸ General ▸ Close to system tray is on.
//!
//! Linux only for now: a StatusNotifierItem through ksni, as the Tauri app on Linux. Its
//! libappindicator route exposes no `Activate`, so a click could not bring the window back. Windows
//! has no tray here yet, and there ✕ quits; macOS has none either, but there ✕ only closes the
//! window, the Dock icon bringing it back (`ui::close_main`).
//!
//! The menu runs on the engine's runtime: the transport goes to the engine as the keys do, and
//! what needs the window goes through the window's channel.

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

pub use imp::init;

#[cfg(target_os = "linux")]
mod imp {
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, LazyLock, OnceLock};

    use ksni::menu::{MenuItem, StandardItem};
    use ksni::{Handle, Icon, OfflineReason, Tray, TrayMethods};
    use limusic_core::rt;
    use limusic_core::state::AppState;
    use tokio::sync::mpsc::UnboundedSender;

    use super::{AVAILABLE, NO_WATCHER, PLAYING};
    use crate::front::Msg;
    use crate::i18n::t;

    static HANDLE: OnceLock<Handle<LimusicTray>> = OnceLock::new();

    /// The bundled 64 px icon, as StatusNotifierItem wants it: ARGB32 in network byte order.
    static ICON: LazyLock<Vec<Icon>> = LazyLock::new(|| {
        let png = include_bytes!("../../src-tauri/icons/64x64.png");
        let Ok(img) = image::load_from_memory_with_format(png, image::ImageFormat::Png) else {
            return Vec::new();
        };
        let img = img.to_rgba8();
        let (width, height) = (img.width() as i32, img.height() as i32);
        let mut data = img.into_raw();
        for px in data.chunks_exact_mut(4) {
            px.rotate_right(1); // [R,G,B,A] -> [A,R,G,B]
        }
        vec![Icon { width, height, data }]
    });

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
            "Limusic".into()
        }

        fn icon_pixmap(&self) -> Vec<Icon> {
            ICON.clone()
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

    /// Build the menu again: ksni compares it with the last and sends what changed.
    pub fn refresh() {
        if let Some(handle) = HANDLE.get() {
            rt::spawn(async move {
                handle.update(|_| ()).await;
            });
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::sync::Arc;

    use limusic_core::state::AppState;
    use tokio::sync::mpsc::UnboundedSender;

    use crate::front::Msg;

    pub fn init(_state: Arc<AppState>, _tx: UnboundedSender<Msg>) {}

    pub fn refresh() {}
}
