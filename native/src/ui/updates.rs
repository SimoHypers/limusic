//! The preview builds' updates in the window (D86): a quiet check after launch and every six hours,
//! the banner (the web's in `+layout.svelte`), and the buttons Settings ▸ About shows. The work
//! itself (the channel, the download, the install) is `crate::update`.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::{div, prelude::*, px, App, AsyncApp, Context, Global, Hsla, Subscription, Window};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _};

use super::{motion, toast, widgets};
use crate::i18n::{t, tf};
use crate::update::{self, Update};

const QUIET_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// The first quiet check waits, so it never competes with the first page's requests.
const FIRST_AFTER: Duration = Duration::from_secs(10);
/// The banner's height, so a toast can stand on it (`lift`).
const BANNER_H: f32 = 48.;
/// The air under the banner, as under a toast.
const AIR: f32 = 12.;

pub(in crate::ui) struct Updates {
    /// A newer build the channel offers.
    pub available: Option<Update>,
    /// `update::can_install`, read once.
    pub can_install: bool,
    /// Settings' check is out.
    pub checking: bool,
    /// Downloading, in percent.
    pub installing: Option<u32>,
    /// A check has answered: "up to date" is said only after one.
    pub checked: bool,
    /// Why Settings' last check failed.
    pub failed: Option<String>,
    /// The `update_banner` switch (shared with the Tauri app). Off, the quiet check is skipped too.
    banner: bool,
    /// The Beta versions switch (`update_channel`, shared with the Tauri app).
    beta: bool,
    /// The version whose banner was closed; a newer one shows again.
    dismissed: Option<String>,
    /// Back to the classic app is downloading it, in percent.
    pub classic: Option<u32>,
    /// Why the last Back to the classic app failed.
    pub classic_failed: Option<String>,
}

impl Global for Updates {}

impl Updates {
    /// The banner's update, while it should be up.
    fn offered(&self) -> Option<&Update> {
        self.available
            .as_ref()
            .filter(|a| self.banner && self.dismissed.as_deref() != Some(a.version.as_str()))
    }
}

pub(super) fn init(state: &limusic_core::state::AppState, cx: &mut App) {
    cx.set_global(Updates {
        available: None,
        can_install: update::can_install(),
        checking: false,
        installing: None,
        checked: false,
        failed: None,
        banner: state.db.get_setting("update_banner").as_deref() != Some("false"),
        beta: beta(&state.db),
        dismissed: None,
        classic: None,
        classic_failed: None,
    });
    cx.spawn(async move |cx| {
        cx.background_executor().timer(FIRST_AFTER).await;
        loop {
            // One on screen already: nothing to ask until it is installed or the app restarts.
            let quiet = cx.update(|cx| {
                let u = cx.global::<Updates>();
                u.banner && u.available.is_none()
            });
            if quiet {
                if let Err(e) = look(cx).await {
                    tracing::info!("update check failed: {e}");
                }
            }
            cx.background_executor().timer(QUIET_EVERY).await;
        }
    })
    .detach();
}

/// Whether the listener asked for betas, here or in the Tauri app.
pub(in crate::ui) fn beta(db: &limusic_core::db::Db) -> bool {
    db.get_setting("update_channel").as_deref() == Some("beta")
}

/// Asks the channel and keeps its answer.
async fn look(cx: &mut AsyncApp) -> Result<(), String> {
    loop {
        let beta = cx.update(|cx| cx.global::<Updates>().beta);
        let answer =
            limusic_core::rt::spawn(update::check(beta)).await.map_err(|e| e.to_string())?;
        let kept = cx.update_global::<Updates, _>(|u, _| {
            // The switch moved while this was out: its answer is the other list's.
            if u.beta != beta {
                return None;
            }
            Some(answer.map(|found| {
                u.checked = true;
                u.available = found;
            }))
        });
        if let Some(kept) = kept {
            return kept;
        }
    }
}

/// Settings ▸ About's Check for updates.
pub(in crate::ui) fn check_now(cx: &mut App) {
    if cx.global::<Updates>().checking {
        return;
    }
    cx.update_global::<Updates, _>(|u, _| {
        u.checking = true;
        u.failed = None;
    });
    cx.spawn(async move |cx| {
        let failed = look(cx).await.err().map(|e| {
            tf(
                "settings.about.update_check_failed",
                &[("error", &toast::friendly(&e, &t("errors.unreachable")))],
            )
        });
        cx.update_global::<Updates, _>(|u, _| {
            u.checking = false;
            u.failed = failed;
        });
    })
    .detach();
}

/// The `update_banner` switch moved, in Settings.
pub(in crate::ui) fn banner_switched(on: bool, cx: &mut App) {
    cx.update_global::<Updates, _>(|u, _| u.banner = on);
}

/// The Beta versions switch moved, in Settings. An update already on its way goes on.
pub(in crate::ui) fn beta_switched(on: bool, cx: &mut App) {
    let busy = cx.update_global::<Updates, _>(|u, _| {
        u.beta = on;
        if !on && u.installing.is_none() {
            u.available.take_if(|up| up.version.contains('-'));
        }
        u.installing.is_some()
    });
    if !busy {
        check_now(cx);
    }
}

/// Download, check, install, then start the new copy (on Windows the setup) and quit.
fn install(cx: &mut App) {
    let u = cx.global::<Updates>();
    if u.installing.is_some() || u.available.is_none() {
        return;
    }
    let beta = u.beta;
    cx.update_global::<Updates, _>(|u, _| u.installing = Some(0));
    let progress = Arc::new(AtomicU32::new(0));
    let p = progress.clone();
    let job = limusic_core::rt::spawn(async move {
        // Asked again: a banner can stay up for hours, and a build replaced under it since no
        // longer matches the signature it was offered with (the Tauri app's #436).
        let Some(fresh) = update::check(beta).await? else { return Ok(None) };
        let archive = update::download(&fresh, &p).await?;
        limusic_core::rt::spawn_blocking(move || update::install(&archive))
            .await
            .map_err(|e| e.to_string())?
            .map(Some)
    });
    cx.spawn(async move |cx| {
        while !job.is_finished() {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let done = progress.load(Ordering::Relaxed);
            if cx.update(|cx| cx.global::<Updates>().installing != Some(done)) {
                cx.update_global::<Updates, _>(|u, _| u.installing = Some(done));
            }
        }
        let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
        match result {
            Ok(Some(exe)) => match update::relaunch(&exe) {
                Ok(()) => cx.update(|cx| cx.quit()),
                // Linux and macOS: the new build is in place and the next launch runs it. Windows:
                // the setup never started, and the banner comes back with the next check.
                Err(e) => cx.update(|cx| {
                    toast::error(cx, tf("toasts.update_failed", &[("error", &e.to_string())]));
                    cx.update_global::<Updates, _>(|u, _| {
                        u.available = None;
                        u.installing = None;
                    });
                }),
            },
            // Nothing newer any more: the release was pulled.
            Ok(None) => cx.update_global::<Updates, _>(|u, _| {
                u.available = None;
                u.installing = None;
            }),
            Err(e) => cx.update(|cx| {
                toast::error(cx, tf("toasts.update_failed", &[("error", &e)]));
                let now = cx.update_global::<Updates, _>(|u, _| {
                    u.installing = None;
                    u.beta
                });
                // The switch moved meanwhile: what is still offered came from the other list.
                if now != beta {
                    beta_switched(now, cx);
                }
            }),
        }
    })
    .detach();
}

/// Back to the classic app (D119), asked first: it closes this app. Where the classic app is
/// installed apart from this copy it opens once we have quit; otherwise its newest release is
/// downloaded, checked with the same key and put in this copy's place (on Windows its setup runs),
/// then started. A copy that cannot replace itself gets the classic download page.
pub(in crate::ui) fn confirm_back(window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, |alert, _, _| {
        alert
            .confirm()
            .title(t("settings.about.back_classic_confirm"))
            .description(t("settings.about.back_classic_confirm_desc"))
            .ok_text(t("settings.about.back_classic_button"))
            .cancel_text(t("common.cancel"))
            .on_ok(|_, _, cx| {
                back(cx);
                true
            })
    });
}

fn back(cx: &mut App) {
    if cx.global::<Updates>().classic.is_some() {
        return;
    }
    cx.update_global::<Updates, _>(|u, _| u.classic_failed = None);
    if let Some(classic) = update::classic_beside() {
        return hand_back(&classic, false, cx);
    }
    if !cx.global::<Updates>().can_install {
        return cx.open_url(update::CLASSIC_PAGE);
    }
    cx.update_global::<Updates, _>(|u, _| u.classic = Some(0));
    let progress = Arc::new(AtomicU32::new(0));
    let p = progress.clone();
    let job = limusic_core::rt::spawn(async move {
        let build = update::classic().await?;
        let bytes = update::download(&build, &p).await?;
        limusic_core::rt::spawn_blocking(move || update::install_classic(&bytes))
            .await
            .map_err(|e| e.to_string())?
    });
    cx.spawn(async move |cx| {
        while !job.is_finished() {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let done = progress.load(Ordering::Relaxed);
            if cx.update(|cx| cx.global::<Updates>().classic != Some(done)) {
                cx.update_global::<Updates, _>(|u, _| u.classic = Some(done));
            }
        }
        match job.await.map_err(|e| e.to_string()).and_then(|r| r) {
            Ok(target) => cx.update(|cx| hand_back(&target, cfg!(windows), cx)),
            Err(e) => cx.update_global::<Updates, _>(|u, _| {
                u.classic = None;
                u.classic_failed = Some(e);
            }),
        }
    })
    .detach();
}

/// The classic app's next start is its own (no hand-over back to us), then it starts once we quit.
/// Linux and macOS: a failure here still leaves the classic build in place for the next launch.
fn hand_back(target: &std::path::Path, setup: bool, cx: &mut App) {
    let db = &super::nav::state(cx).db;
    db.delete_setting(update::FRONT_KEY);
    db.delete_setting(update::RAN_KEY);
    match update::start_after_exit(target, setup) {
        Ok(()) => cx.quit(),
        Err(e) => cx.update_global::<Updates, _>(|u, _| {
            u.classic = None;
            u.classic_failed = Some(e.to_string());
        }),
    }
}

/// The update's button: install, its progress, or, where this copy cannot replace itself, the
/// download page.
pub(in crate::ui) fn action(id: &'static str, up: &Update, cx: &App) -> Button {
    let u = cx.global::<Updates>();
    let b = widgets::button(id).primary().px_3();
    match u.installing {
        Some(p) => {
            b.label(tf("settings.about.downloading", &[("percent", &p.to_string())])).disabled(true)
        }
        None if u.can_install => {
            b.label(t("settings.about.install_update")).on_click(|_, _, cx| install(cx))
        }
        None => {
            let page = up.page();
            b.label(t("settings.about.download_page")).on_click(move |_, _, cx| cx.open_url(&page))
        }
    }
}

/// How far a toast stands up off the window's foot for the banner under it.
pub(super) fn lift(cx: &App) -> f32 {
    match cx.try_global::<Updates>().and_then(Updates::offered) {
        Some(_) => BANNER_H + AIR,
        None => 0.,
    }
}

/// The banner over the window's foot, above the player bar's card (D72): the version, What's new,
/// the update's button and ✕. Its own small view, so the download's progress redraws only it.
pub(super) struct Banner {
    /// What it showed last, kept to fade out with.
    last: Option<Update>,
    _sub: Subscription,
}

impl Banner {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        Self { last: None, _sub: cx.observe_global::<Updates>(|_, cx| cx.notify()) }
    }
}

impl Render for Banner {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let offered = cx.global::<Updates>().offered().cloned();
        let on = offered.is_some();
        if offered.is_some() {
            self.last = offered;
        }
        let shown = motion::follow(
            "update-banner",
            on,
            motion::normal(cx),
            motion::enter(cx),
            false,
            window,
            cx,
        );
        let row = div().absolute().left_0().right_0().bottom(px(super::window_foot(cx) + AIR));
        let Some(up) = self.last.clone().filter(|_| shown > 0.) else { return row };
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let installing = cx.global::<Updates>().installing.is_some();
        let notes_of = up.version.clone();
        // The web's `fly y: 16`.
        let rise = if motion::still(cx) { 0. } else { 16. * (1. - shown) };
        row.flex().justify_center().child(
            div()
                .id("update-banner")
                .occlude()
                .relative()
                .top(px(rise))
                .opacity(shown)
                .h(px(BANNER_H))
                .flex()
                .items_center()
                .gap_3()
                .pl_4()
                .pr_2()
                .rounded(crate::theme::radius_lg())
                .border_1()
                .border_color(theme.border)
                // Opaque: it floats over covers and the bar (D47).
                .bg(Hsla { a: 1., ..crate::theme::extra(cx).card })
                .shadow_lg()
                .text_sm()
                // Cut, not under the buttons, where the window is too narrow for the sentence.
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(tf("settings.about.update_available", &[("version", &up.version)])),
                )
                .child(
                    widgets::button("update-notes")
                        .ghost()
                        .px_3()
                        .label(t("settings.sections.whats_new"))
                        .on_click(move |_, window, cx| {
                            super::changelog::open(Some(notes_of.clone()), window, cx)
                        }),
                )
                .child(action("update-install", &up, cx))
                .when(!installing, |d| {
                    let version = up.version.clone();
                    d.child(widgets::icon_button(
                        "update-close",
                        "Cancel01Icon",
                        16.,
                        t("common.close"),
                        muted,
                        cx,
                        move |_, _, cx| {
                            let version = version.clone();
                            cx.update_global::<Updates, _>(|u, _| u.dismissed = Some(version));
                        },
                    ))
                }),
        )
    }
}
