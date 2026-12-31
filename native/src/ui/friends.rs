//! Friends: what they play right now, and songs sent to each other. The rules, the connection and
//! what may leave this computer are the engine's (`limusic_core::friends`); this draws its `View`
//! and calls it.
//!
//! There is no page: who is here stands in the title bar, and everyone in a side panel. In files of
//! their own: the faces up there (`bar.rs`), a friend's card (`card.rs`), the panel (`panel.rs`),
//! the marks on a face and your own menu (`status.rs`), the dialogs that make and edit a profile
//! (`profile.rs`, with the picture maker in `picture.rs`), adding someone (`add.rs`) and sending a
//! song (`send.rs`). The account behind it is a tab in Settings (`settings/friends.rs`).

use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    canvas, div, img, prelude::*, px, AnyElement, App, DispatchPhase, Div, Entity, FontWeight,
    Global, HighlightStyle, Hsla, ImageSource, MouseDownEvent, MouseMoveEvent, SharedString,
    StyledText, Window,
};
use gpui_component::input::InputState;
use gpui_component::{ActiveTheme as _, WindowExt as _};
use innertube::SongItem;
pub(super) use limusic_core::friends::Item;
use limusic_core::friends::{
    clean_note, Face, Friend, FriendsSession, ItemKind, Phase, Status, Track, View,
};
use serde_json::Value;

use super::widgets::icon;
use super::{covers, nav, toast};
use crate::i18n::{t, tf};

pub(super) mod add;
pub(super) mod bar;
mod card;
pub(super) mod panel;
mod picture;
pub(super) mod profile;
pub(super) mod send;
mod status;

/// Whether what a friend sends is a system notification while the app is in the background.
pub(super) const NOTIFY: &str = "native_friends_notify";

/// What the engine last said about friends, and what only this window knows.
#[derive(Default)]
pub(super) struct Friends {
    pub view: View,
    /// Who is listening, newest arrival first. A new song keeps their place, or a face would slip
    /// away under the pointer.
    order: Vec<String>,
    /// Your own menu is open under your face.
    mine: bool,
    /// Whose card is open under the title bar.
    card: Option<String>,
    /// The field for your line of text, which belongs to the window.
    note: Option<Entity<InputState>>,
    /// Who was invited to the room this desktop hosts, and until when that stands (unix seconds).
    invited: HashMap<String, i64>,
}

impl Friends {
    /// A profile is here and works: the menus and windows offer what needs friends.
    pub fn on(&self) -> bool {
        !matches!(self.view.phase, Phase::Off | Phase::Update)
    }

    fn set(&mut self, view: View) {
        self.order = in_order(&self.order, &view);
        self.view = view;
    }

    /// What friends sent or ask, newest first. A new friend is told by a toast and the bell on
    /// Home.
    fn waiting(&self) -> Vec<Item> {
        let kind = |i: &&Item| matches!(i.kind, ItemKind::Song | ItemKind::Room | ItemKind::Knock);
        self.view.items.iter().filter(kind).cloned().collect()
    }

    /// Something from `id` still waits: their face wears a bell.
    fn wants(&self, id: &str) -> bool {
        self.waiting().iter().any(|i| i.from == id)
    }

    /// Who has a face in the title bar: who is listening, who else is here, and who is not but left
    /// something. A song coming in moves nobody.
    fn faces(&self) -> Vec<Friend> {
        let here = self.view.friends.iter().filter(|f| f.status != Status::Off).map(|f| &f.id);
        let left = self.view.friends.iter().map(|f| &f.id).filter(|id| self.wants(id));
        let mut ids: Vec<&String> = Vec::new();
        for id in self.order.iter().chain(here).chain(left) {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids.into_iter().filter_map(|id| self.view.friend(id).cloned()).collect()
    }
}

fn in_order(old: &[String], view: &View) -> Vec<String> {
    let mut on: Vec<_> =
        view.friends.iter().filter_map(|f| f.now.as_ref().map(|s| (&f.id, s.at))).collect();
    on.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
    let stays = |id: &String| on.iter().any(|(on, _)| *on == id);
    let new = on.iter().map(|(id, _)| *id).filter(|id| !old.contains(id));
    new.chain(old.iter().filter(|id| stays(id))).cloned().collect()
}

struct Model(Entity<Friends>);
impl Global for Model {}

pub(super) fn init(cx: &mut App) {
    let view = nav::state(cx).friends.view();
    let order = in_order(&[], &view);
    let m = cx.new(|_| Friends { view, order, ..Friends::default() });
    cx.set_global(Model(m));
}

pub(super) fn model(cx: &App) -> Entity<Friends> {
    cx.global::<Model>().0.clone()
}

/// Open or shut your own menu. Your line of text is kept as it goes, however it does.
fn show_mine(open: bool, window: &mut Window, cx: &mut App) {
    let m = model(cx);
    let (was, said, note) = {
        let f = m.read(cx);
        (f.mine, f.view.me.note.clone(), f.note.clone())
    };
    if was == open {
        return;
    }
    if let Some(note) = note {
        if open {
            note.update(cx, |i, cx| i.set_value(said, window, cx));
        } else if let Some(note) = clean_note(&note.read(cx).value()).filter(|n| *n != said) {
            act(cx, move |s| async move { s.set_note(&note).await }, |(), _| {});
        }
    }
    m.update(cx, |f, cx| {
        f.mine = open;
        cx.notify();
    });
}

fn panel_open(cx: &App) -> bool {
    cx.global::<nav::Ui>().panels.read(cx).friends
}

/// Open the side panel, or shut it.
fn toggle_panel(window: &Window, cx: &mut App) {
    let narrow = super::now::narrow(window);
    cx.global::<nav::Ui>().panels.clone().update(cx, |p, cx| {
        p.toggle_friends(narrow);
        cx.notify();
    });
}

fn open_panel(window: &Window, cx: &mut App) {
    if !panel_open(cx) {
        toggle_panel(window, cx)
    }
}

pub(super) fn on_event(name: &str, v: &Value, cx: &mut App) {
    match name {
        "friends-state" => {
            let view = nav::state(cx).friends.view();
            let news = model(cx).update(cx, |f, cx| {
                let news = (f.view.unseen, &f.view.items) != (view.unseen, &view.items);
                f.set(view);
                cx.notify();
                news
            });
            // The bell lists what they sent.
            if news {
                super::bell::model(cx).update(cx, |_, cx| cx.notify());
            }
        }
        "friends-item" => {
            if let Ok(item) = serde_json::from_value::<Item>(v.clone()) {
                arrived(&item, cx);
            }
        }
        _ => {}
    }
}

/// The pointer moving or pressing anywhere in the window: whoever does that is not away. Keys say
/// the same from `keys.rs`.
pub(super) fn touched() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|_: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    nav::state(cx).friends.used()
                }
            });
            window.on_mouse_event(|_: &MouseDownEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    nav::state(cx).friends.used()
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// How long ago a last song was, or nothing in the first minute: "Now" reads as if it still played.
fn since(at: i64, dates: &super::stats::Dates) -> Option<String> {
    let now = chrono::Utc::now().timestamp();
    (now - at >= 60).then(|| super::bell::ago(at, now, dates))
}

/// Run one of the engine's actions. What went wrong is a toast in words, what came back goes to
/// `then`.
pub(super) fn act<T, F>(
    cx: &App,
    job: impl FnOnce(Arc<FriendsSession>) -> F,
    then: impl FnOnce(T, &mut App) + 'static,
) where
    T: Send + 'static,
    F: Future<Output = Result<T, String>> + Send + 'static,
{
    let job = limusic_core::rt::spawn(job(nav::state(cx).friends.clone()));
    cx.spawn(async move |cx| {
        let answer = job.await;
        cx.update(|cx| match answer {
            Ok(Ok(v)) => then(v, cx),
            Ok(Err(e)) => toast::error(cx, words(&e)),
            Err(_) => {}
        });
    })
    .detach();
}

/// After a switch that hides something: it holds here, and `heard` is whether the server knows.
pub(super) fn hidden(heard: bool, cx: &mut App) {
    if !heard {
        toast::info(cx, t("friends.off_later"));
    }
}

/// Back into the profile this device was signed out of.
pub(super) fn come_back(cx: &App) {
    act(cx, |s| async move { s.come_back().await }, |(), _| {})
}

/// What the engine's error code means.
pub(super) fn words(code: &str) -> String {
    t(match code {
        "offline" => "friends.err_offline",
        "bad_name" => "friends.err_bad_name",
        "bad_photo" => "friends.err_bad_photo",
        "slow_down" => "friends.err_slow_down",
        "waiting" => "friends.err_waiting",
        "gone" => "friends.err_gone",
        "own" => "friends.err_own",
        "already" => "friends.err_already",
        "full" => "friends.err_full",
        "signed_out" => "friends.signed_out_note",
        "no_way_back" => "friends.err_no_way_back",
        "in_room" => "friends.err_in_room",
        "no_room" => "friends.err_no_room",
        _ => "friends.err_internal",
    })
}

// --- Faces ----------------------------------------------------------------------------------------

/// Somebody's face, a circle `side` across: their picture, or a cover, or their first letter.
pub(super) fn face(f: &Face, name: &str, side: f32, cx: &App) -> AnyElement {
    round(None, f, name, side, cx)
}

/// [`face`], wearing `picture` when there is one that is not on the server or not on this disk. The
/// rest is a face as rooms have them.
fn round(picture: Option<ImageSource>, f: &Face, name: &str, side: f32, cx: &App) -> AnyElement {
    let plain = limusic_core::listentogether::Face {
        tint: Some(f.tint),
        cover: f.cover.clone(),
        pic: None,
    };
    let photo = || nav::state(cx).friends.photo(f, true);
    let src = picture.or_else(|| Some(covers::disk_at(Arc::from(photo()?.as_path()), side, 256)));
    let Some(src) = src else { return super::face::face(&plain, name, side) };
    let name = name.to_owned();
    img(src)
        .size(px(side))
        .aspect_ratio(1.)
        .flex_none()
        .rounded_full()
        .object_fit(gpui::ObjectFit::Cover)
        .with_fallback(move || super::face::face(&plain, &name, side))
        .into_any_element()
}

/// The two sizes of text under the title bar, the app's menus' own: a name or a line of a menu...
fn body() -> Div {
    div().text_size(px(13.)).line_height(px(18.))
}

/// ...and what stands under it.
fn fine() -> Div {
    div().text_size(px(11.)).line_height(px(15.))
}

fn strong(ink: Hsla) -> HighlightStyle {
    HighlightStyle {
        font_weight: Some(FontWeight::SEMIBOLD),
        color: Some(ink),
        ..Default::default()
    }
}

/// Somebody's name in bold inside a sentence, wherever the language puts it.
pub(super) fn named(key: &str, name: &str, ink: Hsla) -> StyledText {
    let said = t(key);
    let at = said.find("{name}");
    StyledText::new(said.replacen("{name}", name, 1))
        .with_highlights(at.map(|at| (at..at + name.len(), strong(ink))))
}

// --- Songs ----------------------------------------------------------------------------------------

pub(super) fn song_of(t: &Track) -> SongItem {
    SongItem {
        video_id: t.id.clone(),
        title: t.title.clone(),
        artists: t.artist.clone(),
        thumbnail: t.thumbnail.clone(),
        ..Default::default()
    }
}

// --- Something arrived ----------------------------------------------------------------------------

/// What an item says, in one line.
pub(super) fn line_of(item: &Item, name: &str) -> String {
    let title = item.track.as_ref().map(|t| t.title.as_str()).unwrap_or_default();
    match item.kind {
        ItemKind::Song => tf("friends.toast_song", &[("name", name), ("title", title)]),
        ItemKind::Room => tf("friends.invites", &[("name", name)]),
        ItemKind::Knock => tf("friends.knocks", &[("name", name)]),
        ItemKind::Friend | ItemKind::Unknown => tf("friends.toast_friend", &[("name", name)]),
    }
}

/// What a click on an item does, and what it is called where it has a button.
pub(super) fn action_of(item: &Item) -> Option<(String, Rc<dyn Fn(&mut App)>)> {
    let i = item.clone();
    match item.kind {
        ItemKind::Song => {
            let song = song_of(item.track.as_ref()?);
            let play: Rc<dyn Fn(&mut App)> = Rc::new(move |cx| {
                dismiss(vec![i.id.clone()], cx);
                super::cards::play_song(song.clone(), cx)
            });
            Some((t("player.play"), play))
        }
        ItemKind::Room => Some((t("friends.join"), Rc::new(move |cx| join(&i, cx)))),
        ItemKind::Knock => Some((t("friends.let_in"), Rc::new(move |cx| let_in(&i, cx)))),
        ItemKind::Friend | ItemKind::Unknown => None,
    }
}

/// An item as a row tells it: the face it is from, the line, and what it is about.
pub(super) fn told(item: &Item, side: f32, cx: &App) -> (AnyElement, String, Option<String>) {
    let m = model(cx);
    let from = m.read(cx).view.friend(&item.from).cloned().unwrap_or_default();
    let art = face(&from.face, &from.name, side, cx);
    let under = match item.kind {
        ItemKind::Song => item.track.as_ref().map(|t| t.artist.clone()),
        ItemKind::Room => Some(t("friends.invites_hint")),
        ItemKind::Knock => Some(t("friends.knocks_hint")),
        ItemKind::Friend | ItemKind::Unknown => None,
    };
    (art, line_of(item, &from.name), under.filter(|u| !u.is_empty()))
}

fn arrived(item: &Item, cx: &mut App) {
    let m = model(cx);
    // The bell on their face says it.
    if m.read(cx).view.me.status == Status::Dnd {
        return;
    }
    let Some(f) = m.read(cx).view.friend(&item.from).cloned() else { return };
    let (_, line, under) = told(item, 36., cx);
    // In the background nobody sees a toast, and a question waits five minutes only.
    if nav::state(cx).db.get_setting(NOTIFY).as_deref() != Some("false") {
        crate::notify::told(&line, &under.unwrap_or_default(), cx);
    }
    let i = item.clone();
    let art = move |cx: &App| told(&i, 36., cx).0;
    toast::from_friend(cx, Rc::new(art), line_of(item, &f.name), action_of(item));
}

/// Off the card and the panel, and off the server.
pub(super) fn dismiss(ids: Vec<String>, cx: &App) {
    nav::state(cx).friends.dismiss(&ids);
}

/// Go into a friend's room. One on somebody's own server is asked about first, in the window every
/// invite opens: going there tells that server who is coming.
fn join(item: &Item, cx: &App) {
    let (i, invite) = (item.clone(), item.invite.clone().unwrap_or_default());
    act(
        cx,
        move |s| async move {
            match s.same_server(&i).await {
                true => s.join(&i).await.map(|()| true),
                false => Ok(false),
            }
        },
        move |inside, cx| {
            let main = cx.try_global::<super::Main>().and_then(|m| m.window);
            if let Some(w) = main.filter(|_| !inside) {
                let _ = gpui::AnyWindowHandle::from(w)
                    .update(cx, |_, window, cx| super::together::open_invite(invite, window, cx));
            }
        },
    );
}

fn let_in(item: &Item, cx: &mut App) {
    let i = item.clone();
    calling(item.from.clone(), cx, move |s| async move { s.let_in(&i).await }, |_| {});
}

/// Whether a friend can be called into a room from here.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Call {
    /// Not into a room somebody else holds.
    No,
    Can,
    Called,
    /// They are in it.
    Here,
}

pub(super) fn call(f: &Friend, cx: &App) -> Call {
    let (lt, m) = (super::together::model(cx), model(cx));
    let (lt, m) = (lt.read(cx), m.read(cx));
    let stands = m.invited.get(&f.id).is_some_and(|until| *until > chrono::Utc::now().timestamp());
    if lt.has(&f.name) {
        Call::Here
    } else if lt.is_guest() || !m.on() {
        Call::No
    } else if stands {
        Call::Called
    } else if lt.entering() && m.invited.is_empty() {
        // Waiting at somebody's door: a room of our own would end that.
        Call::No
    } else {
        Call::Can
    }
}

/// Call a friend into the room, which opens for it when there is none.
pub(super) fn invite(f: &Friend, cx: &mut App) {
    let (id, name) = (f.id.clone(), f.name.clone());
    calling(
        f.id.clone(),
        cx,
        move |s| async move { s.invite(vec![id]).await },
        move |cx| toast::info(cx, tf("friends.invited_them", &[("name", &name)])),
    )
}

/// Run `job`, which calls `id` in. They count as invited from the click on, unless it fails.
fn calling<F>(
    id: String,
    cx: &mut App,
    job: impl FnOnce(Arc<FriendsSession>) -> F,
    then: impl FnOnce(&mut App) + 'static,
) where
    F: Future<Output = Result<(), String>> + Send + 'static,
{
    let until = chrono::Utc::now().timestamp() + limusic_core::friends::ROOM_SECS;
    set_invited(cx, |all| all.insert(id.clone(), until));
    let job = limusic_core::rt::spawn(job(nav::state(cx).friends.clone()));
    cx.spawn(async move |cx| {
        let done = job.await.unwrap_or_else(|_| Err("internal".into()));
        cx.update(|cx| match done {
            Ok(()) => then(cx),
            Err(e) => {
                set_invited(cx, |all| all.remove(&id));
                toast::error(cx, words(&e))
            }
        });
    })
    .detach();
}

fn set_invited<R>(cx: &mut App, change: impl FnOnce(&mut HashMap<String, i64>) -> R) {
    model(cx).update(cx, |m, cx| {
        change(&mut m.invited);
        cx.notify();
    })
}

/// The room is closed: whoever was invited to it can be invited to the next.
pub(super) fn room_over(cx: &mut App) {
    set_invited(cx, |all| all.clear())
}

/// Somebody came into the room. Once they leave again they can be called back.
pub(super) fn came(name: &str, cx: &mut App) {
    let m = model(cx);
    let friends = m.read(cx).view.friends.iter();
    let ids: Vec<_> = friends.filter(|f| f.name == name).map(|f| f.id.clone()).collect();
    set_invited(cx, |all| all.retain(|id, _| !ids.contains(id)))
}

/// Ask to listen along; the answer opens the room by itself. While they are being asked: stop that.
pub(super) fn listen_with(f: &Friend, cx: &mut App) {
    if model(cx).read(cx).view.asked.contains_key(&f.id) {
        return nav::state(cx).friends.stop_asking(&f.id);
    }
    if super::together::model(cx).read(cx).in_room() {
        return toast::error(cx, words("in_room"));
    }
    let (id, name) = (f.id.clone(), f.name.clone());
    let (id2, name2) = (id.clone(), name.clone());
    act(
        cx,
        move |s| async move { s.knock(&id).await },
        move |(), cx| toast::info(cx, tf("friends.asked", &[("name", &name)])),
    );
    // Nobody says no on a friend's behalf, so silence is the answer (the engine lets go of it too).
    // A little later than that: the engine counts from when it sent the question.
    let wait = std::time::Duration::from_secs(limusic_core::friends::KNOCK_SECS as u64 + 2);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(|cx| {
            // Asked once more meanwhile: that one has its own five minutes.
            let until = model(cx).read(cx).view.asked.get(&id2).copied();
            if until.is_some_and(|t| t <= chrono::Utc::now().timestamp()) {
                nav::state(cx).friends.stop_asking(&id2);
                toast::info(cx, tf("friends.no_answer", &[("name", &name2)]));
            }
        });
    })
    .detach();
}

// --- Leaving somebody -----------------------------------------------------------------------------

/// Remove or block, once they said so twice.
fn part(f: Friend, block: bool, window: &mut Window, cx: &mut App) {
    let (title, desc, ok) = match block {
        true => ("friends.block_title", "friends.block_desc", "friends.block"),
        false => ("friends.remove_title", "friends.remove_desc", "common.remove"),
    };
    let title = tf(title, &[("name", &f.name)]);
    ask(title, t(desc), t(ok), "UserRemove01Icon", true, window, cx, move |_, cx| {
        let id = f.id.clone();
        act(
            cx,
            move |s| async move {
                match block {
                    true => s.block(&id).await,
                    false => s.remove(&id).await,
                }
            },
            |(), _| {},
        )
    });
}

/// The question before something that cannot be undone.
pub(super) fn ask(
    title: String,
    desc: String,
    ok: String,
    glyph: &'static str,
    red: bool,
    window: &mut Window,
    cx: &mut App,
    go: impl Fn(&mut Window, &mut App) + 'static,
) {
    let go = Rc::new(go);
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let (theme, go) = (cx.theme(), go.clone());
        let ink = if red { theme.danger } else { theme.muted_foreground };
        let alert = alert
            .confirm()
            .icon(icon(glyph).size_6().text_color(ink))
            .title(SharedString::from(title.clone()))
            .description(SharedString::from(desc.clone()))
            .ok_text(ok.clone())
            .cancel_text(t("common.cancel"))
            .on_ok(move |_, window, cx| {
                go(window, cx);
                true
            });
        match red {
            true => alert.ok_variant(gpui_component::button::ButtonVariant::Danger),
            false => alert,
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_song_keeps_a_friends_place() {
        let view = |on: &[(&str, i64)]| -> View {
            let friends: Vec<Value> = on
                .iter()
                .map(|(id, at)| {
                    let song = serde_json::json!({ "track": { "id": "v", "title": "t", "artist": "a" }, "at": at });
                    serde_json::json!({ "id": id, "name": id, "now": song })
                })
                .collect();
            View { friends: serde_json::from_value(friends.into()).unwrap(), ..View::default() }
        };
        let first = in_order(&[], &view(&[("leo", 1), ("maya", 2)]));
        assert_eq!(first, ["maya", "leo"]);
        // Leo's next song moves nothing, Noor comes in front, Maya stops.
        let next = in_order(&first, &view(&[("leo", 5), ("maya", 2), ("noor", 4)]));
        assert_eq!(next, ["noor", "maya", "leo"]);
        assert_eq!(in_order(&next, &view(&[("leo", 5), ("noor", 4)])), ["noor", "leo"]);
    }

    #[test]
    fn a_face_for_who_is_here_and_who_left_something() {
        let song =
            serde_json::json!({ "track": { "id": "v", "title": "t", "artist": "a" }, "at": 1 });
        let friends = serde_json::json!([
            { "id": "ava", "name": "Ava", "status": "idle" },
            { "id": "leo", "name": "Leo", "status": "on", "now": song },
            { "id": "sam", "name": "Sam", "status": "off" },
            { "id": "tom", "name": "Tom", "status": "off" },
        ]);
        let items = serde_json::json!([
            { "id": "1", "kind": "song", "from": "sam", "at": 5, "track": song["track"] },
            { "id": "2", "kind": "friend", "from": "tom", "at": 6 },
            { "id": "3", "kind": "knock", "from": "leo", "at": 7 },
        ]);
        let view = View {
            friends: serde_json::from_value(friends).unwrap(),
            items: serde_json::from_value(items).unwrap(),
            ..View::default()
        };
        let mut f = Friends { order: in_order(&[], &view), view, ..Friends::default() };
        let ids = |f: &Friends| f.faces().into_iter().map(|f| f.id).collect::<Vec<_>>();
        let left = |f: &Friends| f.waiting().into_iter().map(|i| i.id).collect::<Vec<_>>();
        // A new friend waits for nothing.
        assert_eq!(ids(&f), ["leo", "ava", "sam"]);
        assert_eq!(left(&f), ["1", "3"]);
        // Played: no bell and no face for it.
        f.view.items.remove(0);
        assert_eq!(ids(&f), ["leo", "ava"]);
        assert_eq!(left(&f), ["3"]);
        assert!(f.wants("leo") && !f.wants("sam"));
    }
}
