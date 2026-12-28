//! Listen Together (`ListenTogether.svelte`, `lt.svelte.ts`, the titlebar's button): the room
//! dialog, the button that opens it, and the room's toasts. The connection, the sync and every
//! host and guest rule are the engine's (`limusic_core::listentogether`); this draws its
//! `lt-state` and calls it, as the Tauri commands do.

use std::time::{Duration, Instant};

use gpui::{
    div, prelude::*, px, relative, AnyElement, App, ClipboardItem, Context, Div, Entity,
    FontWeight, Global, Hsla, MouseButton, Subscription, Window,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::switch::Switch;
use gpui_component::tab::{Tab, TabBar};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _};
use limusic_core::listentogether::invite;
use serde_json::Value;

use super::tracks::Hi;
use super::widgets::{button, ghost, icon, icon_button, thumb};
use super::{covers, motion, nav, toast};
use crate::i18n::{t, tf};
use crate::theme;

/// The room as the engine last described it (`LtSession::snapshot`, the `lt-state` event).
pub struct Lt(Value);

impl Lt {
    fn str(&self, key: &str) -> &str {
        self.0[key].as_str().unwrap_or_default()
    }
    fn role(&self) -> &str {
        self.0["role"].as_str().unwrap_or("none")
    }
    /// A guest adds to the room's queue and never replaces it.
    pub fn is_guest(&self) -> bool {
        self.role() == "guest"
    }
    /// This desktop may move and remove rows: anywhere but in a room whose host keeps the controls.
    pub fn edits_queue(&self) -> bool {
        !self.is_guest() || self.0["guestControl"].as_bool() == Some(true)
    }
    pub fn in_room(&self) -> bool {
        self.role() != "none"
    }
}

struct LtModel(Entity<Lt>);
impl Global for LtModel {}

/// Read where the engine is (a room survives the mini player rebuilding the window, and the
/// window may open while a reconnect is under way). After the `Ui` global is set.
pub fn init(cx: &mut App) {
    let st = nav::state(cx);
    let snap = limusic_core::rt::block_on(async move { st.lt.snapshot().await });
    let lt = cx.new(|_| Lt(snap));
    cx.set_global(LtModel(lt));
}

pub fn model(cx: &App) -> Entity<Lt> {
    cx.global::<LtModel>().0.clone()
}

/// The room's events: its state, the engine's notices, and someone coming in (`onLtState`,
/// `onLtNotice`, `onLtJoined`).
pub fn on_event(name: &str, v: &Value, cx: &mut App) {
    match (name, v.as_str()) {
        ("lt-state", _) => model(cx).update(cx, |lt, cx| {
            if lt.0 != *v {
                lt.0 = v.clone();
                cx.notify();
            }
        }),
        ("lt-notice", Some(msg)) => toast::notice(cx, msg),
        ("lt-joined", Some(user)) => {
            toast::info(cx, tf("dialogs.listen_together.user_joined", &[("user", user)]))
        }
        _ => {}
    }
}

/// The titlebar's button: the dialog, in the primary with a green dot while in a room. The web's
/// dot also pings forever; here it stands still, since a ping would draw the window every frame
/// for as long as the room lasts.
pub fn title_button(cx: &App) -> impl IntoElement {
    let on = model(cx).read(cx).in_room();
    motion::hovered("title-lt", move |h, _, cx| {
        let theme = cx.theme();
        let fg = if on {
            theme.primary
        } else {
            motion::mix(theme.muted_foreground, theme.foreground, h.t)
        };
        let el = div()
            .id("title-lt")
            .w_8()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.accent.opacity(h.t))
            .cursor_pointer()
            .tooltip(|window, cx| Tooltip::new(t("nav.listen_together")).build(window, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, window, cx| open(window, cx))
            .child(
                div().relative().child(icon("UserGroup02Icon").size(px(16.)).text_color(fg)).when(
                    on,
                    |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(-3.))
                                .right(px(-3.))
                                .size(px(8.))
                                .rounded_full()
                                .border_1()
                                .border_color(theme.title_bar)
                                .bg(theme.green),
                        )
                    },
                ),
            );
        h.track(el).into_any_element()
    })
}

/// The dialog (`ui.ltOpen`): set up a room, wait to be let in, or the room itself.
pub fn open(window: &mut Window, cx: &mut App) {
    open_with(None, window, cx)
}

/// A room link from outside the dialog (the Ctrl+K palette): the dialog with its Join form filled
/// in, as the web's `openRoom`. The click on Join stays the user's. Already in a room, the dialog
/// shows that room, and says so when the link was for another.
pub fn open_invite(link: String, window: &mut Window, cx: &mut App) {
    let lt = model(cx);
    let (in_room, waiting) = {
        let l = lt.read(cx);
        (l.in_room(), l.0["requesting"].as_bool() == Some(true))
    };
    if !in_room && !waiting {
        return open_with(Some(link), window, cx);
    }
    let code = invite::parse_link(&link).map(|i| i.code.to_uppercase()).unwrap_or_default();
    if lt.read(cx).str("roomCode").to_uppercase() != code {
        toast::error(cx, t("dialogs.listen_together.err_already_in_room"));
    }
    open_with(None, window, cx)
}

fn open_with(invite: Option<String>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Together::new(invite, window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        let primary = cx.theme().primary;
        super::widgets::dialog(dialog, window, cx)
            .w(px(448.))
            .title(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("UserGroupIcon").size_5().text_color(primary))
                    .child(t("dialogs.listen_together.title")),
            )
            .child(view.clone())
    });
}

/// The name a guest or host goes by, remembered for the next room (the web's `lt_name`).
pub(super) const NAME_KEY: &str = "native_lt_name";
/// The web's `maxlength` on the name.
pub(super) const NAME_MAX: usize = 24;

#[derive(Clone, Copy, PartialEq)]
enum Copied {
    Code,
    Link,
}

struct Together {
    lt: Entity<Lt>,
    hosting: bool,
    name: Entity<InputState>,
    invite: Entity<InputState>,
    server: Entity<InputState>,
    show_server: bool,
    busy: bool,
    copied: Option<Copied>,
    copy_gen: u64,
    /// Friends asked into this room from here.
    asked: Vec<String>,
    /// The waiting loader's cycle.
    since: Instant,
    /// The room's server as last seen, to tell an edited server field from a stale one.
    last_server: String,
    _subs: Vec<Subscription>,
}

impl Together {
    fn new(given: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let st = nav::state(cx);
        let lt = model(cx);
        let saved = st.db.get_setting(NAME_KEY).unwrap_or_default();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("dialogs.listen_together.your_name_placeholder"))
                .validate(|s, _| s.chars().count() <= NAME_MAX)
                .default_value(saved.clone())
        });
        let invite = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("dialogs.listen_together.invite_placeholder"))
                .default_value(given.unwrap_or_default())
        });
        // Empty on the default server: the address only shows once the panel is opened.
        let url = lt.read(cx).str("serverUrl").to_owned();
        let server = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("dialogs.listen_together.sync_server_placeholder"))
                .default_value(url.clone())
        });
        // The server field follows the room's server (a self-hosted invite joined, then left)
        // unless it was typed in since: Start would otherwise save what it last showed.
        let mut subs = vec![cx.observe_in(&lt, window, |this: &mut Self, lt, window, cx| {
            let url = lt.read(cx).str("serverUrl").to_owned();
            if url != this.last_server {
                if this.server.read(cx).value() == this.last_server {
                    this.server.update(cx, |i, cx| i.set_value(url.clone(), window, cx));
                }
                this.last_server = url;
            }
            cx.notify();
        })];
        // Enter submits, as the web's forms do; the server field's "Use the default" follows it.
        for input in [&name, &invite, &server] {
            subs.push(cx.subscribe(input, |this, _, ev: &InputEvent, cx| match ev {
                InputEvent::PressEnter { .. } => this.submit(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }));
        }
        let first = if saved.is_empty() { &name } else { &invite };
        first.update(cx, |i, cx| i.focus(window, cx));
        Together {
            lt,
            hosting: false,
            name,
            invite,
            server,
            show_server: false,
            busy: false,
            copied: None,
            copy_gen: 0,
            asked: Vec::new(),
            since: Instant::now(),
            last_server: url,
            _subs: subs,
        }
    }

    fn default_server(&self, cx: &App) -> String {
        self.lt.read(cx).str("defaultServerUrl").to_owned()
    }

    /// The default is stored as empty, so typing it in by hand still mints bare invites.
    fn normalize(&self, url: &str, cx: &App) -> String {
        let u = url.trim();
        if u == self.default_server(cx) {
            String::new()
        } else {
            u.to_owned()
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.lt.read(cx).in_room() {
            return;
        }
        let Some(name) = self.checked_name(cx) else { return };
        if self.hosting {
            let server = self.normalize(&self.server.read(cx).value(), cx);
            self.start(name, server, None, cx);
        } else {
            let Some(room) =
                invite::parse(&self.invite.read(cx).value()).filter(|r| !r.code.is_empty())
            else {
                return toast::error(cx, t("dialogs.listen_together.err_paste_code"));
            };
            // A bare code is what a host on the default server sends, so it means the default
            // even for a guest who set their own: a self-hosted room's invite carries its address.
            let server = self.normalize(&room.server, cx);
            self.start(name, server, Some(room.code), cx);
        }
    }

    fn checked_name(&self, cx: &mut App) -> Option<String> {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            toast::error(cx, t("dialogs.listen_together.err_enter_name"));
            return None;
        }
        Some(name)
    }

    /// Host (`code` None) or join, on `server`, saving both as the Tauri commands do.
    fn start(
        &mut self,
        name: String,
        server: String,
        code: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let current = self.lt.read(cx).str("serverUrl").to_owned();
        let st = nav::state(cx);
        self.busy = true;
        cx.notify();
        nav::fetch(
            cx,
            async move {
                st.db.set_setting(NAME_KEY, &name);
                if server != current {
                    st.db.set_setting("lt_server_url", &server);
                    st.lt.set_server_url(server).await;
                }
                match code {
                    Some(code) => st.lt.join_room(code, name).await,
                    None => st.lt.create_room(name).await,
                }
            },
            |this, _, cx| {
                this.busy = false;
                cx.notify();
            },
        );
    }

    fn copy(&mut self, what: Copied, cx: &mut Context<Self>) {
        let lt = self.lt.read(cx);
        let (server, code) = (lt.str("serverUrl"), lt.str("roomCode"));
        let text = match what {
            Copied::Code => invite::make(server, code),
            Copied::Link => invite::make_link(server, code),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some(what);
        self.copy_gen += 1;
        let gen = self.copy_gen;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1600)).await;
            let _ = this.update(cx, |this, cx| {
                if this.copy_gen == gen {
                    this.copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// Run one of the room's calls; what it changes comes back as `lt-state`.
fn run<F>(
    cx: &App,
    f: impl FnOnce(std::sync::Arc<limusic_core::state::AppState>) -> F + Send + 'static,
) where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    nav::run(cx, move |st| Box::pin(f(st)));
}

fn leave(cx: &App) {
    run(cx, |st| async move { st.lt.leave().await });
}

/// shadcn's destructive button: the danger colour on a tenth of itself (a fifth in dark).
fn destructive(b: Button, cx: &App) -> Button {
    let theme = cx.theme();
    let (d, dark) = (theme.danger, theme.is_dark());
    let variant = ButtonCustomVariant::new(cx)
        .color(theme.transparent)
        .foreground(d)
        .hover(d.opacity(if dark { 0.3 } else { 0.2 }))
        .active(d.opacity(if dark { 0.3 } else { 0.2 }));
    b.custom(variant).bg(d.opacity(if dark { 0.2 } else { 0.1 }))
}

/// A participant's circle: the first letter of their name.
fn initial(name: &str, fill: Hsla, fg: Hsla) -> Div {
    let letter = name.trim().chars().next().map_or("?".into(), |c| c.to_uppercase().to_string());
    div()
        .size_7()
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .bg(fill)
        .text_color(fg)
        .child(letter)
}

fn label(text: String, cx: &App) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

impl Render for Together {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.lt.read(cx).0.clone();
        let in_room = snap["role"].as_str().unwrap_or("none") != "none";
        let waiting = snap["requesting"].as_bool() == Some(true) && !in_room;
        if waiting {
            self.waiting(&snap, window, cx).into_any_element()
        } else if in_room {
            self.room(&snap, window, cx).into_any_element()
        } else {
            self.setup(cx).into_any_element()
        }
    }
}

impl Together {
    /// Asked to join, or opening a room: waiting on it.
    fn waiting(&self, snap: &Value, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let still = motion::still(cx);
        if !still {
            window.request_animation_frame();
        }
        let note = if snap["status"] == "connecting" {
            "dialogs.listen_together.connecting"
        } else {
            "dialogs.listen_together.waiting_for_host"
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_4()
            .py_12()
            .child(div().size_12().child(motion::loader(self.since, 48., theme.primary, still)))
            .child(
                div()
                    .w_full()
                    .text_sm()
                    .text_center()
                    .text_color(theme.muted_foreground)
                    .child(t(note)),
            )
            .child(
                button("lt-cancel")
                    .custom(ghost(theme.foreground, cx))
                    .px_3()
                    .label(t("common.cancel"))
                    .on_click(|_, _, cx| leave(cx)),
            )
    }

    /// Join with a code, or open a room of your own.
    fn setup(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, primary, border) = (theme.muted_foreground, theme.primary, theme.border);
        let fill = theme.muted.opacity(0.4);
        let mono = theme.mono_font_family.clone();
        let tabs = TabBar::new("lt-mode")
            .segmented()
            .w_full()
            .selected_index(self.hosting as usize)
            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                this.hosting = *ix == 1;
                let field = if this.hosting { &this.name } else { &this.invite };
                field.update(cx, |i, cx| i.focus(window, cx));
                cx.notify();
            }))
            .child(
                Tab::new().cursor_pointer().flex_1().label(t("dialogs.listen_together.join_tab")),
            )
            .child(
                Tab::new().cursor_pointer().flex_1().label(t("dialogs.listen_together.host_tab")),
            );
        let submit = |id: &'static str, key: &str, busy: bool| {
            button(id)
                .primary()
                .w_full()
                .h(px(36.))
                .label(t(key))
                .disabled(busy)
                .when(busy, |b| b.cursor_default())
        };
        let form = if !self.hosting {
            div()
                .flex()
                .flex_col()
                .gap_5()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(label(t("dialogs.listen_together.invite_code"), cx))
                        .child(Input::new(&self.invite).font_family(mono.clone()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(t("dialogs.listen_together.invite_hint")),
                        ),
                )
                .child(
                    submit("lt-join", "dialogs.listen_together.join_button", self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                )
        } else {
            let custom = !self.lt.read(cx).str("serverUrl").is_empty();
            let off_default = !self.normalize(&self.server.read(cx).value(), cx).is_empty();
            div()
                .flex()
                .flex_col()
                .gap_5()
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .rounded(theme::radius_2xl())
                        .border_1()
                        .border_color(border)
                        .bg(fill)
                        .p(px(14.))
                        .child(icon("PlusSignIcon").size_4().mt(px(2.)).text_color(primary))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .line_height(relative(1.625))
                                .text_color(muted)
                                .child(t("dialogs.listen_together.host_blurb")),
                        ),
                )
                .child(
                    submit("lt-host", "dialogs.listen_together.start_button", self.busy)
                        .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                )
                // The server address lives behind this, and nowhere else: almost nobody runs one.
                .child(
                    div()
                        .border_t_1()
                        .border_color(border)
                        .pt_3()
                        .child(self.server_toggle(custom, cx))
                        .when(self.show_server, |d| {
                            d.child(
                                div()
                                    .mt_3()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .child(Input::new(&self.server).small().font_family(mono))
                                    .child(
                                        div()
                                            .flex()
                                            .items_start()
                                            .justify_between()
                                            .gap_3()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(t(
                                                        "dialogs.listen_together.sync_server_hint",
                                                    )),
                                            )
                                            .when(off_default, |d| d.child(self.use_default(cx))),
                                    ),
                            )
                        }),
                )
        };
        div()
            .flex()
            .flex_col()
            .gap_5()
            .child(div().text_xs().text_color(muted).child(t("dialogs.listen_together.subtitle")))
            .child(tabs)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(label(t("dialogs.listen_together.your_name"), cx))
                    .child(Input::new(&self.name)),
            )
            .child(form)
    }

    fn server_toggle(&self, custom: bool, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity().downgrade();
        motion::hovered("lt-server", move |h, _, cx| {
            let theme = cx.theme();
            let fg = motion::mix(theme.muted_foreground, theme.foreground, h.t);
            let primary = theme.primary;
            let el = div()
                .id("lt-server")
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .text_color(fg)
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    let _ = me.update(cx, |this, cx| {
                        this.show_server = !this.show_server;
                        // The one moment the address is worth showing: what the field replaces.
                        if this.show_server && this.server.read(cx).value().is_empty() {
                            let url = this.default_server(cx);
                            this.server.update(cx, |i, cx| i.set_value(url, window, cx));
                        }
                        cx.notify();
                    });
                })
                .child(icon("ServerStack01Icon").size(px(14.)).text_color(fg))
                .child(t("dialogs.listen_together.change_server"))
                .when(custom, |d| {
                    d.child(
                        div()
                            .rounded(theme::radius_4xl())
                            .bg(primary.opacity(0.1))
                            .px(px(6.))
                            .py(px(2.))
                            .text_size(px(10.))
                            .text_color(primary)
                            .child(t("dialogs.listen_together.custom_server")),
                    )
                });
            h.track(el).into_any_element()
        })
        .into_any_element()
    }

    fn use_default(&self, cx: &mut Context<Self>) -> AnyElement {
        let me = cx.entity().downgrade();
        let primary = cx.theme().primary;
        div()
            .id("lt-use-default")
            .flex_none()
            .text_xs()
            .text_color(primary)
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                let _ = me.update(cx, |this, cx| {
                    let url = this.default_server(cx);
                    this.server.update(cx, |i, cx| i.set_value(url, window, cx));
                    cx.notify();
                });
            })
            .child(t("dialogs.listen_together.use_default"))
            .into_any_element()
    }

    /// In a room: the invite, what plays, who is here, and the way out.
    fn room(&mut self, snap: &Value, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let host = snap["role"] == "host";
        let my_id = snap["myId"].as_str().unwrap_or_default().to_owned();
        let users = snap["users"].as_array().cloned().unwrap_or_default();
        let joins = snap["pendingJoins"].as_array().cloned().unwrap_or_default();
        let suggestions = snap["suggestions"].as_array().cloned().unwrap_or_default();
        let others = users.iter().filter(|u| u["user_id"].as_str() != Some(&my_id)).count();

        let mut list = div()
            .id("lt-list")
            .flex()
            .flex_col()
            .gap_5()
            .max_h(window.viewport_size().height * 0.38)
            .overflow_y_scroll();
        if host && !joins.is_empty() {
            list = list.child(self.joins(&joins, cx));
        }
        list = list.child(self.people(&users, &my_id, host, others == 0 && joins.is_empty(), cx));
        if host && !suggestions.is_empty() {
            list = list.child(self.suggestions(&suggestions, cx));
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(self.invite_card(snap, host, cx))
            .when(host, |d| d.children(self.friends(cx)))
            .when_some(self.now_playing(snap, cx), |d, now| d.child(now))
            .child(list)
            .child(self.footer(snap, host, cx))
    }

    /// Friends the host can call in with one click. They come in without a second yes.
    fn friends(&self, cx: &mut Context<Self>) -> Option<Div> {
        let me = cx.entity().downgrade();
        let row = super::friends::send::invite_row(&self.asked, cx, move |id, cx| {
            let _ = me.update(cx, |this, cx| {
                this.asked.push(id.clone());
                cx.notify();
            });
            let (me, back) = (me.clone(), id.clone());
            let s = nav::state(cx).friends.clone();
            let job = limusic_core::rt::spawn(async move { s.invite(vec![id]).await });
            cx.spawn(async move |cx| {
                let done = job.await.unwrap_or_else(|_| Err("internal".into()));
                cx.update(|cx| {
                    if let Err(e) = done {
                        toast::error(cx, super::friends::words(&e));
                        let _ = me.update(cx, |this, cx| {
                            this.asked.retain(|a| *a != back);
                            cx.notify();
                        });
                    }
                });
            })
            .detach();
        })?;
        let muted = cx.theme().muted_foreground;
        let title = div().text_sm().text_color(muted).child(t("friends.invite_friend"));
        Some(div().child(title).child(row))
    }

    fn invite_card(&mut self, snap: &Value, host: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let fill = theme.muted.opacity(0.4);
        let mono = theme.mono_font_family.clone();
        let status = snap["status"].as_str().unwrap_or("disconnected");
        let (dot, status_key) = match status {
            "connected" => (theme.green, "dialogs.listen_together.status_connected"),
            "connecting" => (theme.yellow, "dialogs.listen_together.status_connecting"),
            _ => (muted.opacity(0.4), "dialogs.listen_together.status_disconnected"),
        };
        let role = t(if host {
            "dialogs.listen_together.hosting"
        } else {
            "dialogs.listen_together.listening"
        });
        let server = snap["serverUrl"].as_str().unwrap_or_default();
        let code = snap["roomCode"].as_str().unwrap_or("······");
        let custom = !server.is_empty();
        let copy_key = if custom {
            "dialogs.listen_together.copy_invite"
        } else {
            "dialogs.listen_together.copy_code"
        };
        let copy_button = |id: &'static str, what: Copied, icon_name: &'static str, key: &str| {
            let done = self.copied == Some(what);
            button(id)
                .outline()
                .px_3()
                .flex_1()
                .icon(Icon::new(Hi(if done { "Tick02Icon" } else { icon_name })))
                .label(t(if done { "dialogs.listen_together.copied" } else { key }))
                .on_click(cx.listener(move |this, _, _, cx| this.copy(what, cx)))
        };
        div()
            .rounded(theme::radius_2xl())
            .border_1()
            .border_color(border)
            .bg(fill)
            .p_4()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(muted)
                    .child(div().size(px(6.)).rounded_full().bg(dot))
                    .child(format!("{} · {}", t(status_key), role)),
            )
            // Spaced out because it gets read aloud and typed by hand (`tracking-[0.3em]`).
            .child(
                div()
                    .mt_3()
                    .flex()
                    .gap(px(9.))
                    .font_family(mono.clone())
                    .text_3xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .children(code.chars().map(|c| div().child(c.to_string()))),
            )
            .when(custom, |d| {
                d.child(
                    div()
                        .mt(px(6.))
                        .max_w_full()
                        .truncate()
                        .font_family(mono)
                        .text_size(px(11.))
                        .text_color(muted)
                        .child(invite::make(server, code)),
                )
            })
            .child(
                div()
                    .mt_4()
                    .w_full()
                    .flex()
                    .gap_2()
                    .child(copy_button("lt-copy-code", Copied::Code, "Copy01Icon", copy_key))
                    .child(copy_button(
                        "lt-copy-link",
                        Copied::Link,
                        "Link01Icon",
                        "dialogs.listen_together.copy_link",
                    )),
            )
            .child(
                div()
                    .mt_2()
                    .w_full()
                    .text_center()
                    .text_xs()
                    .text_color(muted)
                    .child(t("dialogs.listen_together.share_hint")),
            )
    }

    fn now_playing(&self, snap: &Value, cx: &App) -> Option<Div> {
        let track = snap.get("currentTrack").filter(|v| v.is_object())?;
        let muted = cx.theme().muted_foreground;
        let art = track["thumbnail"].as_str().filter(|u| !u.is_empty()).map(|url| {
            gpui::img(covers::net(thumb(url, 96)))
                .size_10()
                .flex_none()
                .rounded(theme::radius_lg())
                .object_fit(gpui::ObjectFit::Cover)
        });
        Some(
            div().px_1().flex().items_center().gap_3().children(art).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(track["title"].as_str().unwrap_or_default().to_owned()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .truncate()
                            .child(track["artist"].as_str().unwrap_or_default().to_owned()),
                    ),
            ),
        )
    }

    /// Host: who is asking to come in.
    fn joins(&self, joins: &[Value], cx: &App) -> Div {
        let theme = cx.theme();
        let (fg, primary, border) = (theme.foreground, theme.primary, theme.border);
        let fill = theme.muted.opacity(0.4);
        div().child(label(t("dialogs.listen_together.join_requests"), cx).mb_2()).child(
            div().flex().flex_col().gap_2().children(joins.iter().enumerate().map(|(i, p)| {
                let id = p["userId"].as_str().unwrap_or_default().to_owned();
                let name = p["username"].as_str().unwrap_or_default().to_owned();
                let (yes, no) = (id.clone(), id);
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(theme::radius_xl())
                    .border_1()
                    .border_color(border)
                    .bg(fill)
                    .p_2()
                    .child(initial(&name, primary.opacity(0.1), primary))
                    .child(div().flex_1().min_w_0().truncate().text_sm().child(name))
                    .child(
                        button(("lt-let-in", i))
                            .primary()
                            .px_3()
                            .label(t("dialogs.listen_together.approve"))
                            .on_click(move |_, _, cx| {
                                let id = yes.clone();
                                run(cx, move |st| async move { st.lt.approve_join(id).await })
                            }),
                    )
                    .child(
                        button(("lt-decline", i))
                            .custom(ghost(fg, cx))
                            .px_3()
                            .label(t("dialogs.listen_together.decline"))
                            .on_click(move |_, _, cx| {
                                let id = no.clone();
                                run(cx, move |st| async move { st.lt.reject_join(id).await })
                            }),
                    )
            })),
        )
    }

    /// Everyone in the room. The host's Make host and Remove show on a row's hover, as the web's.
    fn people(&self, users: &[Value], my_id: &str, host: bool, alone: bool, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        let rows = users.iter().enumerate().map(|(i, u)| {
            let id = u["user_id"].as_str().unwrap_or_default().to_owned();
            let name = u["username"].as_str().unwrap_or_default().to_owned();
            let is_host = u["is_host"].as_bool() == Some(true);
            let online = u["is_connected"].as_bool() == Some(true);
            let me = id == my_id;
            let manage = host && !me;
            motion::hovered(("lt-user", i), move |h, _, cx| {
                let theme = cx.theme();
                let (muted, primary) = (theme.muted_foreground, theme.primary);
                let (circle, letter) =
                    if is_host { (primary.opacity(0.1), primary) } else { (theme.muted, muted) };
                let shown = if me {
                    format!("{name} {}", t("dialogs.listen_together.you"))
                } else {
                    name.clone()
                };
                let state_dot = if online { theme.green } else { muted.opacity(0.4) };
                let mut row = div()
                    .id(("lt-user-row", i))
                    .w_full()
                    .py_1()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(initial(&name, circle, letter).when(!online, |d| d.opacity(0.4)))
                            .child(
                                div()
                                    .id(("lt-user-dot", i))
                                    .absolute()
                                    .bottom(px(-2.))
                                    .right(px(-2.))
                                    .size(px(10.))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(theme.popover)
                                    .bg(state_dot)
                                    .tooltip(move |window, cx| {
                                        let key = if online {
                                            "dialogs.listen_together.connected"
                                        } else {
                                            "dialogs.listen_together.disconnected"
                                        };
                                        Tooltip::new(t(key)).build(window, cx)
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .when(!online, |d| d.opacity(0.5))
                            .child(shown),
                    )
                    .when(is_host, |d| {
                        d.child(icon("CrownIcon").size(px(14.)).text_color(theme.yellow))
                    });
                if manage {
                    let (to, out) = (id.clone(), id.clone());
                    row = row.child(
                        div()
                            .flex()
                            .flex_none()
                            .opacity(h.t)
                            .child(
                                icon_button(
                                    ("lt-make-host", i),
                                    "Exchange01Icon",
                                    16.,
                                    t("dialogs.listen_together.make_host"),
                                    muted,
                                    cx,
                                    move |_, _, cx| {
                                        let id = to.clone();
                                        run(
                                            cx,
                                            move |st| async move { st.lt.transfer_host(id).await },
                                        )
                                    },
                                )
                                .xsmall(),
                            )
                            .child(
                                icon_button(
                                    ("lt-remove", i),
                                    "UserRemove01Icon",
                                    16.,
                                    t("dialogs.listen_together.remove"),
                                    muted,
                                    cx,
                                    move |_, _, cx| {
                                        let id = out.clone();
                                        run(cx, move |st| async move { st.lt.kick(id).await })
                                    },
                                )
                                .custom(super::widgets::danger_icon(muted, cx))
                                .xsmall(),
                            ),
                    );
                }
                h.track(row).into_any_element()
            })
        });
        div()
            .child(
                label(
                    tf("dialogs.listen_together.in_room", &[("count", &users.len().to_string())]),
                    cx,
                )
                .mb_2(),
            )
            .child(div().flex().flex_col().gap(px(2.)).children(rows))
            .when(host && alone, |d| {
                d.child(
                    div()
                        .mt_2()
                        .text_xs()
                        .text_color(muted)
                        .child(t("dialogs.listen_together.alone_hint")),
                )
            })
    }

    /// Host: tracks guests sent, to queue or dismiss.
    fn suggestions(&self, list: &[Value], cx: &App) -> Div {
        let theme = cx.theme();
        let (fg, muted, border) = (theme.foreground, theme.muted_foreground, theme.border);
        let fill = theme.muted.opacity(0.4);
        div().child(label(t("dialogs.listen_together.suggestions"), cx).mb_2()).child(
            div().flex().flex_col().gap_2().children(list.iter().enumerate().map(|(i, s)| {
                let id = s["id"].as_str().unwrap_or_default().to_owned();
                let (queue, drop) = (id.clone(), id);
                let from = tf(
                    "dialogs.listen_together.from_user",
                    &[("user", s["from_username"].as_str().unwrap_or_default())],
                );
                let artist = s["track"]["artist"].as_str().unwrap_or_default();
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(theme::radius_xl())
                    .border_1()
                    .border_color(border)
                    .bg(fill)
                    .p_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div().text_sm().truncate().child(
                                    s["track"]["title"].as_str().unwrap_or_default().to_owned(),
                                ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .truncate()
                                    .child(format!("{artist} · {from}")),
                            ),
                    )
                    .child(
                        button(("lt-queue-it", i))
                            .primary()
                            .px_3()
                            .label(t("dialogs.listen_together.queue_it"))
                            .on_click(move |_, _, cx| {
                                let id = queue.clone();
                                run(cx, move |st| async move {
                                    if let Some(track) = st.lt.approve_suggestion(id).await {
                                        st.lt_enqueue_track(track).await;
                                    }
                                })
                            }),
                    )
                    .child(icon_button(
                        ("lt-dismiss", i),
                        "Cancel01Icon",
                        16.,
                        t("dialogs.listen_together.dismiss"),
                        fg,
                        cx,
                        move |_, _, cx| {
                            let id = drop.clone();
                            run(cx, move |st| async move { st.lt.reject_suggestion(id).await })
                        },
                    ))
            })),
        )
    }

    fn footer(&self, snap: &Value, host: bool, cx: &App) -> Div {
        let theme = cx.theme();
        let (fg, muted, border) = (theme.foreground, theme.muted_foreground, theme.border);
        let switch = |id: &'static str, key: &str, on: bool, f: fn(bool) -> SetFlag| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(Switch::new(id).checked(on).small().on_click(move |&on, _, cx| {
                    let flag = f(on);
                    run(cx, move |st| async move { flag.apply(&st).await })
                }))
                .child(t(key))
        };
        let left = if host {
            // Both remembered across rooms. Turning auto-admit on also lets in whoever is waiting;
            // guests' controls run on this app, which stays the room's clock.
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(switch(
                    "lt-auto-admit",
                    "dialogs.listen_together.auto_admit",
                    snap["autoAdmit"] == true,
                    SetFlag::AutoAdmit,
                ))
                .child(switch(
                    "lt-allow-guests",
                    "dialogs.listen_together.allow_guests",
                    snap["allowGuests"] == true,
                    SetFlag::AllowGuests,
                ))
                .into_any_element()
        } else {
            button("lt-resync")
                .custom(ghost(fg, cx))
                .px_3()
                .icon(Icon::new(Hi("Refresh01Icon")))
                .label(t("dialogs.listen_together.resync"))
                .on_click(|_, _, cx| run(cx, |st| async move { st.lt.request_sync().await }))
                .into_any_element()
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .border_t_1()
            .border_color(border)
            .pt_3()
            .child(left)
            .child(div().flex_1())
            .child(
                destructive(button("lt-leave"), cx)
                    .px_3()
                    .icon(Icon::new(Hi("Logout01Icon")))
                    .label(t("dialogs.listen_together.leave"))
                    .on_click(|_, _, cx| leave(cx)),
            )
    }
}

/// The host's two switches, saved as the Tauri commands save them.
enum SetFlag {
    AutoAdmit(bool),
    AllowGuests(bool),
}

impl SetFlag {
    async fn apply(self, st: &limusic_core::state::AppState) {
        let flag = |on: bool| if on { "1" } else { "0" };
        match self {
            SetFlag::AutoAdmit(on) => {
                st.db.set_setting("lt_auto_admit", flag(on));
                st.lt.set_auto_admit(on).await;
            }
            SetFlag::AllowGuests(on) => {
                st.db.set_setting("lt_guest_control", flag(on));
                st.lt.set_allow_guests(on).await;
            }
        }
    }
}
