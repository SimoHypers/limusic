//! Listen Together (`ListenTogether.svelte`, `lt.svelte.ts`, the titlebar's button): the room
//! dialog, the button that opens it, and the room's toasts. The connection, the sync and every
//! host and guest rule are the engine's (`limusic_core::listentogether`); this draws its
//! `lt-state` and calls it, as the Tauri commands do.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    div, prelude::*, px, relative, AnyElement, App, ClipboardItem, Context, Div, Entity,
    FontWeight, Global, MouseButton, SharedString, Subscription, Window,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::switch::Switch;
use gpui_component::tab::{Tab, TabBar};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _};
use innertube::SongItem;
use limusic_core::listentogether::{invite, Face, FACE_KEY, TINTS};
use serde_json::Value;

use super::face::{self, face};
use super::tracks::Hi;
use super::widgets::{button, ghost, icon, icon_button, thumb};
use super::{covers, motion, nav, toast};
use crate::i18n::{t, tf};
use crate::theme;

/// The room as the engine last described it (`LtSession::snapshot`, the `lt-state` event).
pub struct Lt {
    room: Value,
    /// The faces seen in this room by name, those who left included: their songs are still queued.
    faces: HashMap<String, Face>,
}

impl Lt {
    fn new(room: Value) -> Self {
        let mut lt = Lt { room: Value::Null, faces: HashMap::new() };
        lt.take(room);
        lt
    }
    fn take(&mut self, room: Value) {
        self.room = room;
        if !self.in_room() {
            return self.faces.clear();
        }
        for u in self.room["users"].as_array().into_iter().flatten() {
            self.faces.insert(name_of(u), face_of(u));
        }
    }
    fn str(&self, key: &str) -> &str {
        self.room[key].as_str().unwrap_or_default()
    }
    fn role(&self) -> &str {
        self.room["role"].as_str().unwrap_or("none")
    }
    /// The name this listener goes by in the room.
    fn my_name(&self) -> Option<String> {
        let me = self.room["myId"].as_str()?;
        let users = self.room["users"].as_array()?;
        users.iter().find(|u| u["user_id"] == me).map(name_of)
    }
    /// A guest adds to the room's queue and never replaces it.
    pub fn is_guest(&self) -> bool {
        self.role() == "guest"
    }
    /// This desktop may move and remove rows: anywhere but in a room whose host keeps the controls.
    pub fn edits_queue(&self) -> bool {
        !self.is_guest() || self.room["guestControl"].as_bool() == Some(true)
    }
    pub fn in_room(&self) -> bool {
        self.role() != "none"
    }
}

fn name_of(user: &Value) -> String {
    user["username"].as_str().unwrap_or_default().to_owned()
}

fn face_of(user: &Value) -> Face {
    serde_json::from_value(user["face"].clone()).unwrap_or_default()
}

struct LtModel(Entity<Lt>);
impl Global for LtModel {}

/// Who put a song in the room's queue.
pub(super) struct Adder {
    name: String,
    face: Face,
    me: bool,
}

impl Adder {
    /// The name as a row shows it.
    pub(super) fn shown(&self) -> SharedString {
        if self.me {
            t("player.added_you").into()
        } else {
            self.name.clone().into()
        }
    }
    pub(super) fn face(&self, side: f32) -> AnyElement {
        face(&self.face, &self.name, side)
    }
    /// The whole sentence, for a tooltip.
    pub(super) fn said(&self) -> String {
        match self.me {
            true => t("player.added_by_you"),
            false => tf("player.added_by", &[("name", &self.name)]),
        }
    }
}

/// Who added `song`, while in a room. The songs of the list the host started with have nobody.
pub(super) fn adder(song: &SongItem, cx: &App) -> Option<Adder> {
    adder_named(song.queued_by.as_deref()?, model(cx).read(cx))
}

fn adder_named(name: &str, lt: &Lt) -> Option<Adder> {
    lt.in_room().then(|| Adder {
        name: name.to_owned(),
        face: lt.faces.get(name).cloned().unwrap_or_default(),
        me: lt.my_name().as_deref() == Some(name),
    })
}

/// Read where the engine is (a room survives the mini player rebuilding the window, and the
/// window may open while a reconnect is under way). After the `Ui` global is set.
pub fn init(cx: &mut App) {
    let st = nav::state(cx);
    let snap = limusic_core::rt::block_on(async move { st.lt.snapshot().await });
    let lt = cx.new(|_| Lt::new(snap));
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
            if lt.room != *v {
                lt.take(v.clone());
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
        (l.in_room(), l.room["requesting"].as_bool() == Some(true))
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
    face: Face,
    /// The page of pictures is open, over the setup or the room.
    picking: bool,
    /// Covers of their own music to wear, read as that page opens.
    covers: Vec<String>,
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
        // The name friends know, before one is typed for a room.
        let saved = st.db.get_setting(NAME_KEY).filter(|n| !n.is_empty());
        let saved =
            saved.unwrap_or_else(|| super::friends::model(cx).read(cx).view.me.name.clone());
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
            face: read_face(&st),
            picking: false,
            covers: Vec::new(),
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
                if let Some(face) = st.friends.room_face() {
                    st.lt.wear_unless_picked(face).await;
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

/// The face picked for rooms, or the one friends know.
fn read_face(st: &limusic_core::state::AppState) -> Face {
    let saved = st.db.get_setting(FACE_KEY).unwrap_or_default();
    let picked = serde_json::from_str(&saved).ok().filter(|f| *f != Face::default());
    picked.or_else(|| st.friends.room_face()).unwrap_or_default()
}

/// Who the room's list shows, in order: the host, then everyone as they came, then those whose
/// connection dropped, until they are back or the server gives their place up. Someone who came
/// back as new before that is in it once.
fn roster(users: &[Value]) -> Vec<&Value> {
    let on = |u: &Value| u["is_connected"].as_bool() == Some(true);
    let mut list: Vec<&Value> = users
        .iter()
        .filter(|u| on(u) || !users.iter().any(|o| on(o) && o["username"] == u["username"]))
        .collect();
    // An id starts with when it was given out.
    list.sort_by_key(|u| (!on(u), u["is_host"] != true, u["user_id"].as_str()));
    list
}

/// One person of the room's list. A dropped connection says so in words: who left is not in it.
fn person(
    i: usize,
    look: Option<AnyElement>,
    name: String,
    online: bool,
    is_host: bool,
    cx: &App,
) -> gpui::Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(("lt-user-row", i))
        .w_full()
        .py_1()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(div().flex_none().when(!online, |d| d.opacity(0.4)).children(look))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .when(!online, |d| d.opacity(0.5))
                .child(name),
        )
        .when(!online, |d| {
            d.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(t("dialogs.listen_together.reconnecting")),
            )
        })
        .when(is_host, |d| d.child(icon("CrownIcon").size(px(14.)).text_color(theme.yellow)))
}

/// A choice in the page of pictures, and the ring of the one worn just outside it.
const CHOICE: f32 = 40.;

fn label(text: String, cx: &App) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

impl Render for Together {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snap = self.lt.read(cx).room.clone();
        let in_room = snap["role"].as_str().unwrap_or("none") != "none";
        let waiting = snap["requesting"].as_bool() == Some(true) && !in_room;
        let (dur, ease) = (motion::fast(cx), motion::enter(cx));
        let page = motion::arrive("lt-page", self.picking, dur, &ease, window, cx);
        let body = if waiting {
            self.waiting(&snap, window, cx)
        } else if self.picking {
            self.pictures(cx)
        } else if in_room {
            self.room(&snap, window, cx)
        } else {
            self.setup(cx)
        };
        body.opacity(page)
    }
}

/// Which picture to wear: a page of the dialog, not a dialog of its own.
impl Together {
    fn open_pictures(&mut self, cx: &mut Context<Self>) {
        let st = nav::state(cx);
        let ui = cx.global::<nav::Ui>();
        // What plays, what they opened lately, their albums.
        let playing = ui.playback.read(cx).now.as_ref().and_then(|s| s.thumbnail.clone());
        let recent = super::home::recents(&st).into_iter().filter_map(|i| i.thumbnail);
        let albums = ui.library.read(cx).albums.iter().filter_map(|i| i.thumbnail.clone());
        self.covers.clear();
        for url in self.face.cover.clone().into_iter().chain(playing).chain(recent).chain(albums) {
            if self.covers.len() < 8 && Face::can_wear(&url) && !self.covers.contains(&url) {
                self.covers.push(url);
            }
        }
        self.picking = true;
        cx.notify();
    }

    /// Worn at once, here and by the room, and kept for the next one.
    fn wear(&mut self, face: Face, cx: &mut Context<Self>) {
        if self.face == face {
            return;
        }
        self.face = face.clone();
        cx.notify();
        run(cx, move |st| async move {
            st.db.set_setting(FACE_KEY, &serde_json::to_string(&face).unwrap_or_default());
            st.lt.set_face(face).await;
        });
    }

    /// The name on their face: the room's, or the one being typed.
    fn my_name(&self, cx: &App) -> String {
        let lt = self.lt.read(cx);
        lt.my_name().unwrap_or_else(|| self.name.read(cx).value().to_string())
    }

    fn pictures(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let name = self.my_name(cx);
        let now = self.face.clone();
        let plain = Face { cover: None, pic: None, ..now.clone() };
        let me = cx.entity().downgrade();
        // One round choice: `worn` in a ring, a click wears `to`.
        let choice = |id: SharedString, worn: bool, to: Face, el: AnyElement| {
            let me = me.clone();
            div().flex().justify_center().child(
                div()
                    .id(id)
                    .relative()
                    .size(px(CHOICE))
                    .rounded_full()
                    .cursor_pointer()
                    .when(!worn, |d| d.hover(move |s| s.bg(fg.opacity(0.1))))
                    .child(el)
                    .when(worn, |d| {
                        let ring = div().absolute().inset(px(-4.)).rounded_full();
                        d.child(ring.border_2().border_color(fg))
                    })
                    .on_click(move |_, _, cx| {
                        let to = to.clone();
                        let _ = me.update(cx, |this, cx| this.wear(to, cx));
                    }),
            )
        };
        let grid = || div().grid().grid_cols(8).gap_y_2();
        let section = |key: &str, choices: Div| {
            div().flex().flex_col().gap_2().child(label(t(key), cx)).child(choices)
        };

        let letter = choice(
            "lt-face-letter".into(),
            now.cover.is_none() && now.pic.is_none(),
            plain.clone(),
            face(&plain, &name, CHOICE),
        );
        let pics = face::PICS.iter().map(|(pic, _)| {
            let to = Face { pic: Some((*pic).into()), ..plain.clone() };
            let worn = now == to;
            // The colour is on the one worn alone: on all of them it is a wall.
            let el = match worn {
                true => face(&to, &name, CHOICE),
                false => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(face::pic(pic, CHOICE * 0.76))
                    .into_any_element(),
            };
            choice(format!("lt-face-{pic}").into(), worn, to, el)
        });
        let covers = self.covers.iter().enumerate().map(|(i, url)| {
            let to = Face { cover: Some(url.clone()), ..plain.clone() };
            let worn = now.cover.as_ref() == Some(url);
            let el = face(&to, &name, CHOICE);
            choice(format!("lt-face-cover-{i}").into(), worn, to, el)
        });
        let tints = (0..TINTS).map(|n| {
            let to = Face { tint: Some(n), cover: None, ..now.clone() };
            let worn = now.cover.is_none() && face::tint_of(&now, &name) == n;
            let el = div().size_full().rounded_full().bg(face::tint(n)).into_any_element();
            choice(format!("lt-face-tint-{n}").into(), worn, to, el)
        });
        let covers = (!self.covers.is_empty())
            .then(|| section("dialogs.listen_together.from_your_music", grid().children(covers)));

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div().flex().items_center().gap_3().child(face(&now, &name, 48.)).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t("dialogs.listen_together.your_picture")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(t("dialogs.listen_together.your_picture_hint")),
                        ),
                ),
            )
            .child(grid().child(letter).children(pics))
            .children(covers)
            .child(section("dialogs.listen_together.color", grid().children(tints)))
            .child(
                button("lt-face-done")
                    .primary()
                    .w_full()
                    .h(px(36.))
                    .label(t("common.done"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.picking = false;
                        cx.notify();
                    })),
            )
    }

    /// Their own face, `side` across, as the way to the pictures: a pencil on its corner.
    fn my_face(&self, side: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let name = self.my_name(cx);
        let badge = (side * 0.45).clamp(13., 16.);
        div()
            .id("lt-my-face")
            .relative()
            .flex_none()
            .rounded_full()
            .cursor_pointer()
            .tooltip(|window, cx| {
                Tooltip::new(t("dialogs.listen_together.choose_picture")).build(window, cx)
            })
            .on_click(cx.listener(|this, _, _, cx| this.open_pictures(cx)))
            .child(face(&self.face, &name, side))
            .child(
                div()
                    .absolute()
                    .bottom(px(-3.))
                    .right(px(-3.))
                    .size(px(badge))
                    .rounded_full()
                    .border_2()
                    .border_color(theme.popover)
                    .bg(theme.foreground)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        icon("PencilEdit02Icon").size(px(badge - 6.)).text_color(theme.background),
                    ),
            )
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(self.my_face(36., cx))
                            .child(div().flex_1().min_w_0().child(Input::new(&self.name))),
                    ),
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
        let users = roster(&users);
        let others = users.iter().filter(|u| u["user_id"].as_str() != Some(&my_id)).count();

        let mut list = div()
            .id("lt-list")
            .flex()
            .flex_col()
            .gap_5()
            .max_h(super::page_size(window).height * 0.38)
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
                    .flex_wrap()
                    .gap_2()
                    .child(copy_button("lt-copy-code", Copied::Code, "Copy01Icon", copy_key))
                    .child(copy_button(
                        "lt-copy-link",
                        Copied::Link,
                        "Link04Icon",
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
        let by = track["queued_by"].as_str().and_then(|n| adder_named(n, self.lt.read(cx)));
        let art = track["thumbnail"].as_str().filter(|u| !u.is_empty()).map(|url| {
            gpui::img(covers::net(thumb(url, 96)))
                .size_10()
                .flex_none()
                .rounded(theme::radius_lg())
                .object_fit(gpui::ObjectFit::Cover)
        });
        Some(
            div()
                .px_1()
                .flex()
                .items_center()
                .gap_3()
                .children(art)
                .child(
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
                )
                .children(by.map(|by| {
                    div()
                        .flex_none()
                        .max_w(relative(0.45))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_xs()
                        .text_color(muted)
                        .child(by.face(20.))
                        .child(div().min_w_0().truncate().child(by.said()))
                })),
        )
    }

    /// Host: who is asking to come in.
    fn joins(&self, joins: &[Value], cx: &App) -> Div {
        let theme = cx.theme();
        let (fg, border) = (theme.foreground, theme.border);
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
                    .child(face(&face_of(p), &name, 28.))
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
    fn people(
        &self,
        users: &[&Value],
        my_id: &str,
        host: bool,
        alone: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let here = users.iter().filter(|u| u["is_connected"] == true).count();
        let mut mine = Some(self.my_face(28., cx).into_any_element());
        let rows = users.iter().enumerate().map(|(i, u)| {
            let id = u["user_id"].as_str().unwrap_or_default().to_owned();
            let name = name_of(u);
            let is_host = u["is_host"].as_bool() == Some(true);
            let online = u["is_connected"].as_bool() == Some(true);
            if id == my_id {
                let shown = format!("{name} {}", t("dialogs.listen_together.you"));
                return person(i, mine.take(), shown, true, is_host, cx).into_any_element();
            }
            let theirs = face_of(u);
            motion::hovered(("lt-user", i), move |h, _, cx| {
                let look = Some(face(&theirs, &name, 28.));
                let mut row = person(i, look, name.clone(), online, is_host, cx);
                if host {
                    let (to, out) = (id.clone(), id.clone());
                    let muted = cx.theme().muted_foreground;
                    // Nobody can hand the room to someone who is not there.
                    let hand = online.then(|| {
                        icon_button(
                            ("lt-make-host", i),
                            "Exchange01Icon",
                            16.,
                            t("dialogs.listen_together.make_host"),
                            muted,
                            cx,
                            move |_, _, cx| {
                                let id = to.clone();
                                run(cx, move |st| async move { st.lt.transfer_host(id).await })
                            },
                        )
                        .xsmall()
                    });
                    let remove = icon_button(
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
                    .xsmall();
                    row = row
                        .child(div().flex().flex_none().opacity(h.t).children(hand).child(remove));
                }
                h.track(row).into_any_element()
            })
            .into_any_element()
        });
        let rows: Vec<AnyElement> = rows.collect();
        div()
            .child(
                label(tf("dialogs.listen_together.in_room", &[("count", &here.to_string())]), cx)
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
                .child(div().flex_none().child(Switch::new(id).checked(on).small().on_click(
                    move |&on, _, cx| {
                        let flag = f(on);
                        run(cx, move |st| async move { flag.apply(&st).await })
                    },
                )))
                .child(div().min_w_0().child(t(key)))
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
            div()
                .flex()
                .child(
                    button("lt-resync")
                        .custom(ghost(fg, cx))
                        .px_3()
                        .icon(Icon::new(Hi("Refresh01Icon")))
                        .label(t("dialogs.listen_together.resync"))
                        .on_click(|_, _, cx| {
                            run(cx, |st| async move { st.lt.request_sync().await })
                        }),
                )
                .into_any_element()
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .border_t_1()
            .border_color(border)
            .pt_3()
            .child(div().flex_1().min_w_0().child(left))
            .child(
                destructive(button("lt-leave"), cx)
                    .flex_none()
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn user(id: &str, name: &str, on: bool) -> Value {
        json!({"user_id": id, "username": name, "is_host": false, "is_connected": on})
    }

    /// The reported room: someone's connection dropped, they came back as new, and both showed.
    #[test]
    fn who_came_back_is_listed_once() {
        let mut host = user("user_3", "Host", true);
        host["is_host"] = json!(true);
        let users = [
            user("user_1", "Ann", false),
            user("user_4", "Bob", true),
            user("user_2", "Cid", false),
            host,
            user("user_5", "Ann", true),
        ];
        let ids: Vec<_> =
            roster(&users).into_iter().map(|u| u["user_id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["user_3", "user_4", "user_5", "user_2"]);
    }

    /// A song keeps the face of who added it after they left, and outside a room it says nothing.
    #[test]
    fn a_song_keeps_its_adder() {
        let mut ann = user("user_1", "Ann", true);
        ann["face"] = json!({"pic": "fox"});
        let me = user("user_2", "Me", true);
        let room = |users: Value| json!({"role": "host", "myId": "user_2", "users": users});
        let mut lt = Lt::new(room(json!([ann, me.clone()])));
        lt.take(room(json!([me])));
        let by = adder_named("Ann", &lt).unwrap();
        assert_eq!((by.face.pic.as_deref(), by.me), (Some("fox"), false));
        assert!(adder_named("Me", &lt).unwrap().me);
        lt.take(json!({"role": "none"}));
        assert!(adder_named("Ann", &lt).is_none() && lt.faces.is_empty());
    }
}
