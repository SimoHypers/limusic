//! Friends: what they play right now, and songs sent to each other. The rules, the connection and
//! what may leave this computer are the engine's (`limusic_core::friends`); this draws its `View`
//! and calls it.
//!
//! In files of their own: the page (`page.rs`) and its cards (`cards.rs`), the dots and your own
//! menu (`status.rs`), the faces in the title bar (`bar.rs`), the dialogs that make and edit a
//! profile (`profile.rs`, with the picture maker in `picture.rs`), adding someone (`add.rs`) and
//! sending a song (`send.rs`). The account behind it is a tab in Settings (`settings/friends.rs`).

use std::collections::HashSet;
use std::future::Future;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use gpui::{
    canvas, div, hsla, img, prelude::*, px, AnyElement, App, DispatchPhase, Entity, FontWeight,
    Global, HighlightStyle, Hsla, ImageSource, MouseDownEvent, MouseMoveEvent, SharedString,
    StyledText, Window,
};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Icon, Side, WindowExt as _};
use innertube::{BrowseItem, SongItem};
pub(super) use limusic_core::friends::Item;
use limusic_core::friends::{
    Face, Friend, FriendsSession, ItemKind, Phase, Status, Track, View, MARKS,
};
use serde_json::Value;

use super::tracks::Hi;
use super::widgets::{icon, thumb};
use super::{covers, nav, toast};
use crate::i18n::{t, tf};

pub(super) mod add;
pub(super) mod bar;
mod cards;
mod page;
mod picture;
pub(super) mod profile;
pub(super) mod send;
mod status;

pub(super) use page::FriendsPage;

/// What the engine last said about friends, and what only this window knows.
pub(super) struct Friends {
    pub view: View,
    /// Songs sent to us that were played or queued here: off the page the next time it opens, so
    /// there is still time to put a heart on them.
    done: HashSet<String>,
    /// Who is listening, newest arrival first. A new song keeps their place, or a card would slip
    /// away under the pointer.
    order: Vec<String>,
    /// Whose card is open under the title bar.
    card: Option<String>,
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

    fn listening(&self) -> Vec<Friend> {
        self.order.iter().filter_map(|id| self.view.friend(id).cloned()).collect()
    }

    /// Everyone who is here: who is listening first, then by name.
    fn here(&self) -> Vec<Friend> {
        let quiet = |f: &&Friend| f.now.is_none() && f.status != Status::Off;
        let mut all = self.listening();
        all.extend(self.view.friends.iter().filter(quiet).cloned());
        all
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
    let m = cx.new(|_| Friends { view, done: HashSet::new(), order, card: None });
    cx.set_global(Model(m));
}

pub(super) fn model(cx: &App) -> Entity<Friends> {
    cx.global::<Model>().0.clone()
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
        "in_room" => "friends.err_in_room",
        "no_room" => "friends.err_no_room",
        _ => "friends.err_internal",
    })
}

// --- Faces ----------------------------------------------------------------------------------------

/// The eight colours a face can have. Not from the theme: it is somebody's own colour, and has to
/// be the same one on every friend's screen.
const TINTS: [(f32, f32); 8] = [
    (348., 0.86),
    (24., 0.84),
    (44., 0.62),
    (130., 0.42),
    (182., 0.62),
    (209., 0.9),
    (258., 0.86),
    (318., 0.62),
];

pub(super) fn tint(n: u8) -> Hsla {
    let (h, s) = TINTS[usize::from(n) % TINTS.len()];
    let l = if s < 0.7 { 0.62 } else { 0.76 };
    hsla(h / 360., s, l, 1.)
}

/// Dark enough to read on every tint.
fn tint_ink(n: u8) -> Hsla {
    Hsla { s: 0.5, l: 0.13, ..tint(n) }
}

/// Somebody's face, a circle `side` across: their picture, or a cover, or their first letter.
pub(super) fn face(f: &Face, name: &str, side: f32, cx: &App) -> AnyElement {
    round(None, f, name, side, cx)
}

/// [`face`], wearing `picture` when there is one that is not on the server or not on this disk.
fn round(picture: Option<ImageSource>, f: &Face, name: &str, side: f32, cx: &App) -> AnyElement {
    let letter =
        name.trim().chars().next().map_or_else(|| "?".into(), |c| c.to_uppercase().to_string());
    let (fill, ink) = (tint(f.tint), tint_ink(f.tint));
    let plain = move || {
        div()
            .size(px(side))
            .flex_none()
            .rounded_full()
            .bg(fill)
            .text_color(ink)
            .text_size(px((side * 0.42).round()))
            .line_height(px(side))
            .text_center()
            .font_weight(FontWeight::BOLD)
            .child(letter.clone())
            .into_any_element()
    };
    let photo = || nav::state(cx).friends.photo(f, true);
    let src = picture
        .or_else(|| Some(covers::disk_at(Arc::from(photo()?.as_path()), side, 256)))
        .or_else(|| Some(covers::net_at(thumb(f.cover.as_ref()?, 226), side, side)));
    let Some(src) = src else { return plain() };
    img(src)
        .size(px(side))
        .aspect_ratio(1.)
        .flex_none()
        .rounded_full()
        .object_fit(gpui::ObjectFit::Cover)
        .with_fallback(plain)
        .into_any_element()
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

/// Somebody's name and their line of text after it.
fn noted(name: &str, note: &str, ink: Hsla) -> StyledText {
    StyledText::new(format!("{name}  {note}")).with_highlights([(0..name.len(), strong(ink))])
}

// --- Songs and marks ------------------------------------------------------------------------------

pub(super) fn song_of(t: &Track) -> SongItem {
    SongItem {
        video_id: t.id.clone(),
        title: t.title.clone(),
        artists: t.artist.clone(),
        thumbnail: t.thumbnail.clone(),
        ..Default::default()
    }
}

fn card_of(t: &Track) -> BrowseItem {
    super::home::song_card(song_of(t))
}

/// A mark's own picture, `side` across; one from a later version is a heart. Pictures, not letters
/// of a font: not every Linux has the font, and each system's looks different.
fn emoji(m: &str, side: f32) -> AnyElement {
    static ART: LazyLock<[Arc<gpui::Image>; 5]> = LazyLock::new(|| {
        [
            include_bytes!("../../assets/emoji/heart.png").as_slice(),
            include_bytes!("../../assets/emoji/fire.png"),
            include_bytes!("../../assets/emoji/laugh.png"),
            include_bytes!("../../assets/emoji/cry.png"),
            include_bytes!("../../assets/emoji/headphones.png"),
        ]
        .map(|png| Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, png.to_vec())))
    });
    let at = MARKS.iter().position(|x| *x == m).unwrap_or(0);
    img(ImageSource::Image(ART[at].clone())).size(px(side)).flex_none().into_any_element()
}

fn mark_name(m: &str) -> String {
    t(match m {
        "fire" => "friends.mark_fire",
        "laugh" => "friends.mark_laugh",
        "cry" => "friends.mark_cry",
        "headphones" => "friends.mark_headphones",
        _ => "friends.mark_heart",
    })
}

pub(super) fn react(friend: String, track: Track, mark: &'static str, cx: &App) {
    act(cx, move |s| async move { s.react(&friend, track, mark).await }, |(), _| {});
}

// --- Something arrived ----------------------------------------------------------------------------

/// What an item says, in one line.
pub(super) fn line_of(item: &Item, name: &str) -> String {
    let title = item.track.as_ref().map(|t| t.title.as_str()).unwrap_or_default();
    match item.kind {
        ItemKind::Song => tf("friends.toast_song", &[("name", name), ("title", title)]),
        ItemKind::React => tf("friends.toast_react", &[("name", name), ("title", title)]),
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
                done(&i.id, cx);
                super::cards::play_song(song.clone(), cx)
            });
            Some((t("player.play"), play))
        }
        ItemKind::Room => Some((t("friends.join"), Rc::new(move |cx| join(&i, cx)))),
        ItemKind::Knock => Some((t("friends.let_in"), Rc::new(move |cx| let_in(&i, cx)))),
        ItemKind::React | ItemKind::Friend | ItemKind::Unknown => None,
    }
}

/// An item as a row tells it: the face it is from (with the emoji on it), the line, and what it is
/// about.
pub(super) fn told(item: &Item, side: f32, cx: &App) -> (AnyElement, String, Option<String>) {
    let m = model(cx);
    let from = m.read(cx).view.friend(&item.from).cloned().unwrap_or_default();
    let badge = (item.kind == ItemKind::React).then(|| {
        let mark = item.mark.as_deref().unwrap_or_default();
        div().absolute().right(px(-6.)).bottom(px(-4.)).child(emoji(mark, 20.))
    });
    let art =
        div().relative().flex_none().child(face(&from.face, &from.name, side, cx)).children(badge);
    let under = match item.kind {
        ItemKind::Song | ItemKind::React => item.track.as_ref().map(|t| t.artist.clone()),
        ItemKind::Room => Some(t("friends.invites_hint")),
        ItemKind::Knock => Some(t("friends.knocks_hint")),
        ItemKind::Friend | ItemKind::Unknown => None,
    };
    (art.into_any_element(), line_of(item, &from.name), under.filter(|u| !u.is_empty()))
}

fn arrived(item: &Item, cx: &mut App) {
    let m = model(cx);
    // Do not disturb: it waits on the page and under the bell.
    if m.read(cx).view.me.status == Status::Dnd {
        return;
    }
    let Some(f) = m.read(cx).view.friend(&item.from).cloned() else { return };
    let i = item.clone();
    let art = move |cx: &App| told(&i, 36., cx).0;
    toast::from_friend(cx, Rc::new(art), line_of(item, &f.name), action_of(item));
}

/// How much is new, at the sidebar link's right end; a dot where it is folded to its icon.
pub(super) fn sidebar_mark(rail: bool, cx: &App) -> Option<AnyElement> {
    let unseen = model(cx).read(cx).view.unseen;
    let theme = cx.theme();
    if unseen == 0 {
        return None;
    }
    if rail {
        let dot = div().absolute().top_1().right_1().size(px(8.)).rounded_full().bg(theme.primary);
        return Some(dot.into_any_element());
    }
    let count = div()
        .ml_auto()
        .flex_none()
        .min_w(px(18.))
        .h(px(18.))
        .px_1()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(theme.primary)
        .text_color(theme.primary_foreground)
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .child(if unseen > 9 { "9+".to_owned() } else { unseen.to_string() });
    Some(count.into_any_element())
}

/// Played or queued: off the page the next time it opens.
fn done(id: &str, cx: &mut App) {
    model(cx).update(cx, |f, _| {
        f.done.insert(id.to_owned());
    });
}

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

fn let_in(item: &Item, cx: &App) {
    let i = item.clone();
    act(cx, move |s| async move { s.let_in(&i).await }, |(), _| {});
}

/// Ask to listen along; the answer opens the room by itself.
pub(super) fn listen_with(f: &Friend, cx: &mut App) {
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
    let wait = std::time::Duration::from_secs(limusic_core::friends::KNOCK_SECS as u64);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        cx.update(|cx| {
            if model(cx).read(cx).view.asked.contains_key(&id2) {
                nav::state(cx).friends.stop_asking(&id2);
                toast::info(cx, tf("friends.no_answer", &[("name", &name2)]));
            }
        });
    })
    .detach();
}

// --- A friend's menu ------------------------------------------------------------------------------

pub(super) fn friend_menu(menu: PopupMenu, id: &str, cx: &App) -> PopupMenu {
    let m = model(cx);
    let view = &m.read(cx).view;
    let Some(f) = view.friend(id).cloned() else { return menu };
    let entry =
        |label: String, glyph: &'static str| PopupMenuItem::new(label).icon(Icon::new(Hi(glyph)));
    let mut menu = menu;
    if let Some(s) = f.now.as_ref().or(f.last.as_ref()) {
        let song = song_of(&s.track);
        let (play, queue, radio) = (song.clone(), song.clone(), song);
        menu = menu
            .item(
                entry(t("player.play"), "PlayIcon")
                    .on_click(move |_, _, cx| super::cards::play_song(play.clone(), cx)),
            )
            .item(
                entry(t("player.add_to_queue"), "ArrowDownWideNarrowIcon").on_click(
                    move |_, _, cx| nav::enqueue(cx, vec![queue.clone()], false, None, None),
                ),
            )
            .item(entry(t("player.start_radio"), "Radio02Icon").on_click(move |_, _, cx| {
                nav::start_radio(cx, "song", radio.video_id.clone(), Some(radio.title.clone()))
            }))
            .separator();
    }
    let (to, with) = (f.id.clone(), f.clone());
    menu = menu.item(
        entry(t("friends.send_playing"), "SendIcon")
            .on_click(move |_, _, cx| send::playing_to(vec![to.clone()], cx)),
    );
    if f.now.is_some() {
        menu = menu.item(
            entry(tf("friends.listen_with", &[("name", &f.name)]), "HeadphonesIcon")
                .on_click(move |_, _, cx| listen_with(&with, cx)),
        );
    }
    let (sees, on) = (f.id.clone(), !f.shows);
    let (gone, blocked, told) = (f.clone(), f.clone(), f.id.clone());
    menu.separator()
        .check_side(Side::Right)
        .item(entry(t("friends.sees"), "ViewIcon").checked(f.shows).on_click(move |_, _, cx| {
            let id = sees.clone();
            act(cx, move |s| async move { s.set_shows(&id, on).await }, |(), _| {})
        }))
        .separator()
        .item(entry(t("friends.report"), "Alert02Icon").on_click(move |_, _, cx| {
            let id = told.clone();
            let thanks = |(), cx: &mut App| toast::success(cx, t("friends.reported"));
            act(cx, move |s| async move { s.report(&id).await }, thanks)
        }))
        .item(
            entry(t("friends.block"), "UserBlock01Icon")
                .on_click(move |_, window, cx| part(blocked.clone(), true, window, cx)),
        )
        .item(
            entry(t("friends.remove"), "UserRemove01Icon")
                .danger(true)
                .on_click(move |_, window, cx| part(gone.clone(), false, window, cx)),
        )
}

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
}
