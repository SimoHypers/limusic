//! The account control at the titlebar's right (`AccountMenu.svelte`) and what hangs off it: the
//! Google sign-in window (`crate::signin`), the saved Google accounts, the channel picker
//! (`ChannelPicker.svelte`), and a pasted cookie for a machine where the window can't open.
//!
//! The web UI's menu, plus what it lacks: while the sign-in window is open the button says so and
//! the menu offers Cancel, and a sign-in that needs a channel opens the picker from the call that
//! knows it, not from an event that can race the dialog it came from.

use gpui::{
    div, img, percentage, prelude::*, px, Anchor, AnyElement, App, Context, Entity, FontWeight,
    Global, SharedString, Transformation, WeakEntity, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::popover::Popover;
use gpui_component::spinner::Spinner;
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _};
use limusic_core::state::SignInOutcome;
use serde_json::Value;

use super::widgets::{button, ghost, icon, thumb};
use super::{motion, nav, toast, topbar};
use crate::i18n::{t, tf};
use crate::signin::{self, Look, Window as Ended};
use crate::theme;

/// What the window knows of the account (`auth` in player.svelte.ts), kept current by
/// `auth-changed`.
pub struct Account {
    /// `account_snapshot()`: signedIn, name, handle, email, thumbnail, selectionRequired.
    pub info: Value,
    /// The saved Google accounts, display fields only (`google_accounts()`).
    saved: Vec<Value>,
    busy: Busy,
    /// The sign-in window under way, for Cancel.
    task: Option<tokio::task::AbortHandle>,
    open: bool,
    /// Bumped on every sign-in, switch and sign-out: the shell makes its pages again
    /// (`auth.epoch` in the web UI).
    pub epoch: u32,
    picker: Option<WeakEntity<Channels>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Busy {
    No,
    /// The sign-in window is open.
    Window,
    /// Signing in with what it gave, or switching to a saved account.
    Checking,
}

struct Handle(Entity<Account>);
impl Global for Handle {}

pub fn init(cx: &mut App) -> Entity<Account> {
    let state = nav::state(cx);
    let account = cx.new(|_| Account {
        info: state.account_snapshot(),
        saved: state.google_accounts(),
        busy: Busy::No,
        task: None,
        open: false,
        epoch: 0,
        picker: None,
    });
    cx.set_global(Handle(account.clone()));
    account
}

pub(super) fn entity(cx: &App) -> Entity<Account> {
    account(cx)
}

pub(super) fn account(cx: &App) -> Entity<Account> {
    cx.global::<Handle>().0.clone()
}

impl Account {
    fn signed_in(&self) -> bool {
        self.info["signedIn"].as_bool() == Some(true)
    }

    /// `auth-changed`: someone else signed in, out or switched.
    pub fn changed(&mut self, cx: &mut Context<Self>) {
        let state = nav::state(cx);
        (self.info, self.saved) = (state.account_snapshot(), state.google_accounts());
        self.epoch += 1;
        cx.notify();
    }

    fn set(&mut self, busy: Busy, cx: &mut Context<Self>) {
        self.busy = busy;
        if busy != Busy::Window {
            self.task = None;
        }
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }
}

/// Pick a channel when a sign-in or a switch stopped for one; at startup too, for a sign-in left
/// unfinished.
pub fn want_channel(window: &mut Window, cx: &mut App) {
    if account(cx).read(cx).info["selectionRequired"].as_bool() == Some(true) {
        open_channels(true, window, cx);
    }
}

/// "Signed in as ..." once the engine has the account, or what stopped it.
fn signed_in(result: Result<SignInOutcome, String>, window: &mut Window, cx: &mut App) {
    match result {
        Ok(SignInOutcome::Complete) => {
            let info = nav::state(cx).account_snapshot();
            let msg = match info["name"].as_str() {
                Some(name) => tf("toasts.signed_in_as", &[("name", name)]),
                None => t("toasts.signed_in"),
            };
            toast::success(cx, msg);
        }
        Ok(SignInOutcome::SelectionRequired) => open_channels(true, window, cx),
        Err(e) => toast::error(cx, e),
    }
}

/// Open Google's sign-in window (`add_account`: its Add account screen, signed out of the Google
/// account it held). The menu closes; the button shows the window is open until it ends.
pub(super) fn sign_in(add_account: bool, window: &mut Window, cx: &mut App) {
    let acc = account(cx);
    if acc.read(cx).busy != Busy::No {
        return;
    }
    let theme = cx.theme();
    let bg = gpui::Rgba::from(theme.background);
    let look = Look {
        title: t("nav.sign_in_window"),
        dark: theme.is_dark(),
        background: format!(
            "{:02x}{:02x}{:02x}",
            (bg.r * 255.).round() as u8,
            (bg.g * 255.).round() as u8,
            (bg.b * 255.).round() as u8
        ),
    };
    let job = limusic_core::rt::spawn(signin::window(add_account, look));
    acc.update(cx, |a, cx| {
        a.task = Some(job.abort_handle());
        a.open = false;
        a.set(Busy::Window, cx);
    });
    let state = nav::state(cx);
    window
        .spawn(cx, async move |cx| {
            // An error is Cancel, which has already put the button back.
            let Ok(ended) = job.await else { return };
            let jar = match ended {
                Ended::Jar(jar) => jar,
                ended => {
                    let _ = cx.update(|window, cx| {
                        acc.update(cx, |a, cx| a.set(Busy::No, cx));
                        match ended {
                            Ended::ClearFailed => toast::error(cx, t("nav.add_account_failed")),
                            Ended::Failed => open_cookie(true, window, cx),
                            _ => {}
                        }
                    });
                    return;
                }
            };
            let _ = cx.update(|_, cx| acc.update(cx, |a, cx| a.set(Busy::Checking, cx)));
            let got = limusic_core::rt::spawn(async move { state.sign_in(jar, None).await }).await;
            let _ = cx.update(|window, cx| {
                acc.update(cx, |a, cx| a.set(Busy::No, cx));
                if let Ok(result) = got {
                    signed_in(result, window, cx);
                }
            });
        })
        .detach();
}

/// Close the sign-in window: dropping its task kills it.
fn cancel(cx: &mut App) {
    account(cx).update(cx, |a, cx| {
        if let Some(task) = a.task.take() {
            task.abort();
        }
        a.set(Busy::No, cx);
    });
}

/// Activate a saved account. The engine checks its cookie first and stays where it was if Google
/// has let it go.
fn switch(id: String, name: String, window: &mut Window, cx: &mut App) {
    let acc = account(cx);
    if acc.read(cx).busy != Busy::No {
        return;
    }
    acc.update(cx, |a, cx| a.set(Busy::Checking, cx));
    let state = nav::state(cx);
    window
        .spawn(cx, async move |cx| {
            let got =
                limusic_core::rt::spawn(async move { state.switch_google_account(&id).await })
                    .await;
            let _ = cx.update(|window, cx| {
                acc.update(cx, |a, cx| {
                    a.set(Busy::No, cx);
                    a.close_menu(cx);
                });
                // The engine's own answer: `auth-changed` may not have reached the menu yet.
                let pick = nav::state(cx).account_snapshot()["selectionRequired"].as_bool();
                match got {
                    Ok(Ok(_)) if pick == Some(true) => open_channels(true, window, cx),
                    Ok(Ok(_)) => toast::success(cx, tf("toasts.switched_to", &[("name", &name)])),
                    Ok(Err(e)) => toast::error(cx, e),
                    Err(_) => {}
                }
            });
        })
        .detach();
}

/// Ask before removing: only a fresh sign-in brings a removed account back.
fn ask_remove(id: String, name: String, window: &mut Window, cx: &mut App) {
    account(cx).update(cx, |a, cx| a.close_menu(cx));
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let id = id.clone();
        alert
            .confirm()
            // Muted, not destructive red: this deletes a row from a list, and dressing it as a
            // danger reads as "delete your Google account".
            .icon(icon("UserMinus01Icon").size_6().text_color(cx.theme().muted_foreground))
            .title(t("nav.remove_account_title"))
            .description(tf("nav.remove_account_desc", &[("name", &name)]))
            .ok_text(t("common.remove"))
            .cancel_text(t("common.cancel"))
            .on_ok(move |_, _, cx| {
                let id = id.clone();
                let acc = account(cx);
                // The row goes at once; a failure would arrive as a toast.
                acc.update(cx, |a, cx| {
                    a.saved.retain(|s| s["id"].as_str() != Some(id.as_str()));
                    cx.notify();
                });
                nav::run(cx, move |st| {
                    Box::pin(async move { st.remove_google_account(&id).await })
                });
                true
            })
    });
}

/// The button in the titlebar and the menu under it, hanging by its corner `anchor`.
pub fn control(anchor: Anchor, window: &Window, cx: &App) -> impl IntoElement {
    let acc = account(cx);
    let a = acc.read(cx);
    let theme = cx.theme();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    let signed = a.signed_in();
    let label = match (signed, a.busy) {
        (false, Busy::No) => t("nav.sign_in"),
        (false, _) => t("nav.signing_in"),
        (true, _) => a.info["name"].as_str().map(str::to_owned).unwrap_or_else(|| t("nav.account")),
    };
    // The name and the arrow from 1024px, as the web's `lg:`.
    let wide = super::page_size(window).width >= px(1024.);
    let thumb_url = a.info["thumbnail"].as_str().filter(|_| signed).map(str::to_owned);
    let trailing = if a.busy != Busy::No {
        Spinner::new().with_size(px(14.)).color(muted).into_any_element()
    } else {
        icon("ArrowDown01Icon")
            .size(px(14.))
            .text_color(muted)
            .with_transformation(Transformation::rotate(percentage(if a.open { 0.5 } else { 0. })))
            .into_any_element()
    };
    // Signed out and idle, the one filled button in the bar: signing in is what the app needs
    // first. Signed in, a round chip around the picture, the name beside it when there is room.
    let invite = !signed && a.busy == Busy::No;
    let named = wide || invite;
    let trigger = button("account")
        .when(invite, |b| b.primary())
        .when(!invite, |b| b.custom(ghost(fg, cx)))
        .h(px(28.))
        .pl(px(if invite { 10. } else { 4. }))
        .pr(px(if named { 10. } else { 4. }))
        .when(!named, |b| b.tooltip(label.clone()))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .child(if invite {
                    icon("UserIcon")
                        .size(px(14.))
                        .text_color(theme.primary_foreground)
                        .into_any_element()
                } else {
                    avatar(thumb_url.as_deref(), 20., cx)
                })
                .when(named, |d| {
                    d.child(
                        div()
                            .max_w(px(112.))
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(label),
                    )
                })
                // Narrow, the arrow goes, but not the sign that a sign-in is under way.
                .when(!invite && (wide || a.busy != Busy::No), |d| d.child(trailing)),
        );
    Popover::new("account-menu")
        .anchor(anchor)
        .open(a.open)
        .on_open_change(move |open, _, cx| {
            let open = *open;
            account(cx).update(cx, |a, cx| {
                a.open = open;
                if open {
                    // Refetched on every open, so it can't go stale while the menu was shut.
                    a.saved = nav::state(cx).google_accounts();
                }
                cx.notify();
            });
        })
        .trigger(trigger)
        .w(px(288.))
        .p_4()
        .rounded(theme::radius_xl())
        .content(|_, window, cx| menu(window, cx))
}

/// The menu (`AccountMenu.svelte`'s popover): who is signed in, the other saved accounts, then
/// what can be done. While the sign-in window is open, only that.
fn menu(_window: &mut Window, cx: &App) -> AnyElement {
    let acc = account(cx);
    let a = acc.read(cx);
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let signed = a.signed_in();
    let busy = a.busy;
    if busy != Busy::No {
        let waiting = busy == Busy::Window;
        return div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(div().pt(px(2.)).child(Spinner::new().with_size(px(16.)).color(muted)))
                    .child(div().flex_1().min_w_0().text_sm().child(if waiting {
                        t("nav.finish_in_window")
                    } else {
                        t("nav.signing_in")
                    })),
            )
            .when(waiting, |d| {
                d.child(action(
                    "account-cancel",
                    "Cancel01Icon",
                    t("nav.cancel_sign_in"),
                    |_, cx| cancel(cx),
                ))
                .child(link(
                    "account-cookie",
                    t("nav.use_cookie"),
                    |window, cx| {
                        cancel(cx);
                        open_cookie(false, window, cx);
                    },
                ))
            })
            .into_any_element();
    }
    let active = a.saved.iter().find(|s| s["active"].as_bool() == Some(true));
    let others: Vec<Value> =
        a.saved.iter().filter(|s| s["active"].as_bool() != Some(true)).cloned().collect();
    let line = |v: &Value| {
        v["handle"].as_str().or(v["email"].as_str()).filter(|s| !s.is_empty()).map(str::to_owned)
    };
    let mut body = div().flex().flex_col();
    if signed {
        let name = a.info["name"].as_str().map(str::to_owned).unwrap_or_else(|| t("nav.account"));
        let sub = line(&a.info).or_else(|| active.and_then(line));
        body = body.child(
            div()
                .mb_3()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).truncate().child(name))
                .children(sub.map(|s| div().text_xs().text_color(muted).truncate().child(s))),
        );
    } else if others.is_empty() {
        body = body
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(t("nav.sign_in")))
            .child(div().mt_1().text_xs().text_color(muted).child(t("nav.sign_in_hint")));
    } else {
        body = body
            .child(div().mb_2().text_xs().text_color(muted).child(t("nav.saved_accounts_hint")));
    }
    if !others.is_empty() {
        body = body.child(
            div()
                .mb_2()
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(others.into_iter().enumerate().map(|(i, s)| saved_row(i, s, cx))),
        );
    }
    if signed {
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(action("account-add", "Add01Icon", t("nav.add_account"), |window, cx| {
                    sign_in(true, window, cx)
                }))
                // Always offered: the picker asks YouTube itself and shows its own error.
                .child(action(
                    "account-channel",
                    "UserCircleIcon",
                    t("nav.switch_channel"),
                    |window, cx| {
                        account(cx).update(cx, |a, cx| a.close_menu(cx));
                        open_channels(false, window, cx);
                    },
                ))
                .child(action("account-out", "Logout01Icon", t("nav.sign_out"), |_, cx| {
                    account(cx).update(cx, |a, cx| a.close_menu(cx));
                    nav::run(cx, |st| Box::pin(async move { st.sign_out().await }));
                })),
        );
    } else {
        // The plain sign-in reuses the window's own Google session, the fast way back into the
        // account it last held; Add account clears it first, the way to a different one.
        body = body.child(
            button("account-google")
                .primary()
                .w_full()
                .mt_3()
                .label(t("common.sign_in_google"))
                .on_click(|_, window, cx| sign_in(false, window, cx)),
        );
        if !a.saved.is_empty() {
            body = body.child(div().mt_2().child(action(
                "account-add",
                "Add01Icon",
                t("nav.add_account"),
                |window, cx| sign_in(true, window, cx),
            )));
        }
    }
    let private = topbar::private(cx);
    body.child(div().mt_2().child(action(
        "account-private",
        "IncognitoIcon",
        t(if private { "private.end" } else { "private.start" }),
        move |_, cx| {
            account(cx).update(cx, |a, cx| a.close_menu(cx));
            topbar::switch_private(!private, cx)
        },
    )))
    .into_any_element()
}

/// A saved account: click to switch to it, the cross to remove it.
fn saved_row(i: usize, s: Value, cx: &App) -> impl IntoElement {
    let destructive = cx.theme().danger;
    motion::hovered(("saved", i), move |h, _, cx| {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let wash = if theme.is_dark() { theme.muted.opacity(0.5) } else { theme.muted };
        let id = s["id"].as_str().unwrap_or_default().to_owned();
        let name = s["name"].as_str().map(str::to_owned).unwrap_or_else(|| t("nav.account"));
        let sub = s["handle"].as_str().or(s["email"].as_str()).map(str::to_owned);
        let (pick_id, pick_name) = (id.clone(), name.clone());
        let row = div()
            .id(("saved", i))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .rounded(theme::radius_md())
            .cursor_pointer()
            .when(h.t > 0., |d| d.bg(wash.opacity(h.t)))
            .on_click(move |_, window, cx| switch(pick_id.clone(), pick_name.clone(), window, cx))
            .child(avatar(s["thumbnail"].as_str(), 20., cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(name.clone()),
                    )
                    .children(
                        sub.map(|s| div().text_size(px(11.)).text_color(muted).truncate().child(s)),
                    ),
            )
            .child(
                div()
                    .id(("saved-remove", i))
                    .flex_none()
                    .p(px(2.))
                    .rounded(theme::radius_sm())
                    .cursor_pointer()
                    .text_color(muted)
                    .hover(|d| d.text_color(destructive))
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(t("nav.remove_account"))
                            .build(window, cx)
                    })
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        ask_remove(id.clone(), name.clone(), window, cx);
                    })
                    .child(icon("Cancel01Icon").size(px(14.))),
            );
        h.track(row).into_any_element()
    })
}

/// The web's `outline` `sm` button with its icon and label at the start, as the account menu has
/// them: centred, each label's width would put every icon at a different x.
pub(super) fn action(
    id: &'static str,
    name: &'static str,
    label: String,
    on: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    motion::hovered(id, move |h, _, cx| {
        let theme = cx.theme();
        let dark = theme.is_dark();
        let (rest, lit) = if dark {
            (theme.input.opacity(0.3), theme.input.opacity(0.5))
        } else {
            (theme.background, theme.accent)
        };
        let el = div()
            .id(id)
            .w_full()
            .h_8()
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .rounded(theme::radius_md())
            .border_1()
            .border_color(if dark { theme.input } else { theme.border })
            .bg(motion::mix(rest, lit, h.t))
            .when(!dark, |d| d.shadow_xs())
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .on_click(move |_, window, cx| on(window, cx))
            .child(icon(name).size_5().flex_none().text_color(theme.foreground))
            .child(div().min_w_0().truncate().child(label.clone()));
        h.track(el).into_any_element()
    })
}

/// A quiet text link under the menu's buttons.
fn link(
    id: &'static str,
    label: String,
    on: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    motion::hovered(id, move |h, _, cx| {
        let muted = cx.theme().muted_foreground;
        let el = div()
            .id(id)
            .text_xs()
            .cursor_pointer()
            .text_color(motion::mix(muted, cx.theme().foreground, h.t))
            .when(h.t > 0., |d| d.underline())
            .on_click(move |_, window, cx| on(window, cx))
            .child(label.clone());
        h.track(el).into_any_element()
    })
}

/// A round picture, or the person icon where there is none.
fn avatar(url: Option<&str>, side: f32, cx: &App) -> AnyElement {
    match url.filter(|u| !u.is_empty()) {
        Some(u) => img(super::covers::net(thumb(u, (side * 3.) as u32)))
            .size(px(side))
            .flex_none()
            .rounded_full()
            .border_1()
            .border_color(cx.theme().border)
            .into_any_element(),
        None => icon("UserCircleIcon")
            .size(px(side))
            .flex_none()
            .text_color(cx.theme().muted_foreground)
            .into_any_element(),
    }
}

/// The channel picker (`ChannelPicker.svelte`). `required`: a new multi-channel sign-in is
/// unfinished until a channel is picked, so Esc and a click outside do nothing, and its way out is
/// Cancel sign in.
pub fn open_channels(required: bool, window: &mut Window, cx: &mut App) {
    let acc = account(cx);
    if acc.read(cx).picker.as_ref().is_some_and(|p| p.upgrade().is_some()) {
        return;
    }
    let view = cx.new(|cx| Channels::new(required, cx));
    acc.update(cx, |a, _| a.picker = Some(view.downgrade()));
    window.open_dialog(cx, move |dialog, window, cx| {
        super::widgets::dialog(dialog, window, cx)
            .w(px(448.))
            .title(t("nav.choose_channel"))
            .close_button(!required)
            .overlay_closable(!required)
            .keyboard(!required)
            .child(view.clone())
    });
}

enum Identities {
    Loading,
    Failed(String),
    Ready(Vec<Value>),
}

struct Channels {
    required: bool,
    identities: Identities,
    /// The channel being switched to, or Cancel sign in under way.
    working: Option<String>,
}

impl Channels {
    fn new(required: bool, cx: &mut Context<Self>) -> Self {
        let mut me = Channels { required, identities: Identities::Loading, working: None };
        me.load(cx);
        me
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.identities = Identities::Loading;
        cx.notify();
        let st = nav::state(cx);
        nav::fetch(cx, async move { st.account_identities().await }, |this, got, cx| {
            this.identities = match got {
                Ok(list) => Identities::Ready(list),
                Err(e) => Identities::Failed(e),
            };
            cx.notify();
        });
    }

    fn choose(&mut self, key: String, name: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.working.is_some() {
            return;
        }
        self.working = Some(key.clone());
        cx.notify();
        let (st, required) = (nav::state(cx), self.required);
        cx.spawn_in(window, async move |this, cx| {
            let got = limusic_core::rt::spawn(async move { st.switch_account(&key).await }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.working = None;
                cx.notify();
                match got {
                    Ok(Ok(_)) => {
                        window.close_dialog(cx);
                        let key =
                            if required { "toasts.signed_in_as" } else { "toasts.switched_to" };
                        toast::success(cx, tf(key, &[("name", &name)]));
                    }
                    Ok(Err(e)) => toast::error(cx, e),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    fn cancel_sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.working.is_some() {
            return;
        }
        self.working = Some(String::new());
        cx.notify();
        let st = nav::state(cx);
        cx.spawn_in(window, async move |this, cx| {
            let _ = limusic_core::rt::spawn(async move { st.sign_out().await }).await;
            let _ = this.update_in(cx, |_, window, cx| window.close_dialog(cx));
        })
        .detach();
    }

    fn row(&self, i: usize, identity: &Value, me: WeakEntity<Self>) -> AnyElement {
        let key = identity["selectionKey"].as_str().unwrap_or_default().to_owned();
        let name = identity["name"].as_str().unwrap_or_default().to_owned();
        let sub = identity["handle"].as_str().or(identity["email"].as_str()).map(str::to_owned);
        let thumb_url = identity["thumbnail"].as_str().map(str::to_owned);
        let selected = identity["selected"].as_bool() == Some(true);
        let switching = self.working.as_deref() == Some(key.as_str());
        let idle = self.working.is_none();
        motion::hovered(("channel", i), move |h, _, cx| {
            let theme = cx.theme();
            let (muted, primary) = (theme.muted_foreground, theme.primary);
            let wash = if theme.is_dark() { theme.muted.opacity(0.5) } else { theme.muted };
            let t_hover = if idle { h.t } else { 0. };
            let (pick_key, pick_name) = (key.clone(), name.clone());
            let picture = match thumb_url.as_deref().filter(|u| !u.is_empty()) {
                Some(u) => img(super::covers::net(thumb(u, 96)))
                    .size_10()
                    .flex_none()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .into_any_element(),
                None => div()
                    .size_10()
                    .flex_none()
                    .rounded_full()
                    .bg(theme.muted)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("UserCircleIcon").size_6().text_color(muted))
                    .into_any_element(),
            };
            let row = div()
                .id(("channel", i))
                .w_full()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py(px(10.))
                .rounded(theme::radius_lg())
                .when(idle, |d| d.cursor_pointer())
                .when(!idle && !switching, |d| d.opacity(0.6))
                .when(t_hover > 0., |d| d.bg(wash.opacity(t_hover)))
                .on_click(move |_, window, cx| {
                    let (key, name) = (pick_key.clone(), pick_name.clone());
                    let _ = me.update(cx, |c, cx| c.choose(key, name, window, cx));
                })
                .child(picture)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .truncate()
                                .child(name.clone()),
                        )
                        .children(
                            sub.clone()
                                .map(|s| div().text_xs().text_color(muted).truncate().child(s)),
                        ),
                )
                .map(|d| {
                    if switching {
                        d.child(Spinner::new().with_size(px(16.)).color(muted))
                    } else if selected {
                        d.child(
                            icon("CheckmarkCircle02Icon").size_5().flex_none().text_color(primary),
                        )
                    } else {
                        d
                    }
                });
            h.track(row).into_any_element()
        })
        .into_any_element()
    }
}

impl Render for Channels {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let me = cx.entity().downgrade();
        let note =
            |s: String| div().px_3().py_8().text_center().text_sm().text_color(muted).child(s);
        let list = match &self.identities {
            Identities::Loading => note(t("common.loading")).into_any_element(),
            Identities::Failed(e) => {
                let msg = toast::words(e);
                div()
                    .px_3()
                    .py_6()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(div().text_center().text_sm().text_color(muted).child(msg))
                    .child(
                        button("channels-retry")
                            .outline()
                            .small()
                            .label(t("common.retry"))
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    )
                    .into_any_element()
            }
            Identities::Ready(list) if list.is_empty() => {
                note(t("nav.no_channels")).into_any_element()
            }
            Identities::Ready(list) => div()
                .id("channels")
                .max_h(px(416.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(list.iter().enumerate().map(|(i, v)| self.row(i, v, me.clone())))
                .into_any_element(),
        };
        let working = self.working.is_some();
        let footer = if self.required {
            button("channels-cancel")
                .outline()
                .small()
                .label(t("nav.cancel_sign_in"))
                .disabled(working)
                .loading(self.working.as_deref() == Some(""))
                .on_click(cx.listener(|this, _, window, cx| this.cancel_sign_in(window, cx)))
        } else {
            button("channels-close")
                .outline()
                .small()
                .label(t("common.cancel"))
                .on_click(|_, window, cx| window.close_dialog(cx))
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xs().text_color(muted).child(t("nav.choose_channel_desc")))
            .child(div().min_h(px(128.)).child(list))
            .child(div().flex().justify_end().child(footer))
    }
}

/// Sign in with a `Cookie` header copied from a browser: the way in when the sign-in window can't
/// open (`window_failed`) or Google won't take it.
fn open_cookie(window_failed: bool, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| CookieForm::new(window_failed, window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        super::widgets::dialog(dialog, window, cx)
            .w(px(448.))
            .title(t("nav.cookie_title"))
            .child(form.clone())
    });
}

struct CookieForm {
    input: Entity<InputState>,
    window_failed: bool,
    error: Option<String>,
    busy: bool,
}

impl CookieForm {
    fn new(window_failed: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("nav.cookie_placeholder")));
        cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => this.submit(window, cx),
            InputEvent::Change => {
                if this.error.take().is_some() {
                    cx.notify();
                }
            }
            _ => {}
        })
        .detach();
        // After the dialog, which takes the focus as it opens.
        let field = input.clone();
        cx.defer_in(window, move |_, window, cx| field.update(cx, |i, cx| i.focus(window, cx)));
        CookieForm { input, window_failed, error: None, busy: false }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cookie = self.input.read(cx).value().trim().to_owned();
        if self.busy || cookie.is_empty() {
            return;
        }
        (self.busy, self.error) = (true, None);
        cx.notify();
        let st = nav::state(cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = limusic_core::rt::spawn(async move { st.sign_in(cookie, None).await }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                cx.notify();
                match got {
                    // Closed first: the channel picker, if one is needed, goes on top of nothing.
                    Ok(Ok(outcome)) => {
                        window.close_dialog(cx);
                        signed_in(Ok(outcome), window, cx);
                    }
                    Ok(Err(e)) => this.error = Some(toast::words(&e)),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }
}

impl Render for CookieForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let empty = self.input.read(cx).value().trim().is_empty();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when(self.window_failed, |d| {
                d.child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(t("nav.cookie_window_failed")),
                )
            })
            .child(div().text_sm().text_color(muted).child(t("nav.cookie_desc")))
            .child(Input::new(&self.input).disabled(self.busy))
            .children(
                self.error
                    .clone()
                    .map(|e| div().text_xs().text_color(danger).child(SharedString::from(e))),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("cookie-cancel")
                            .outline()
                            .small()
                            .label(t("common.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        button("cookie-sign-in")
                            .primary()
                            .small()
                            .label(t("nav.sign_in"))
                            .disabled(empty || self.busy)
                            .loading(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}
