//! The side panel with everyone, beside the queue and the lyrics: what waits for you, who is
//! listening and to what, who else is here, and who is not. What can be done stands at the end of
//! its row while the pointer is there, and in words on a right-click. Before there is a profile it
//! says what this is; before there is a friend, how to get one.

use std::rc::Rc;

use gpui::{
    div, linear_color_stop, linear_gradient, point, prelude::*, px, AnyElement, App, Context, Div,
    Entity, FontWeight, Hsla, MouseButton, ScrollHandle, SharedString, Subscription, Window,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_component::scroll::Scrollbar;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Sizable as _};
use limusic_core::friends::{Friend, Item, ItemKind, Phase, Song, Status, Track};

use super::super::tracks::{track_menu, From};
use super::super::widgets::{button, ghost, icon, icon_button};
use super::super::{
    bell, cards, hover, motion, nav, open_settings_on, settings, skeleton, stats, topbar, Panels,
};
use super::card::{self, dates, how, joinable, last_played, line_up, played, plays};
use super::status::worn;
use super::{
    add, body, come_back, dismiss, face, fine, invite, listen_with, model, profile, send, song_of,
    Call, Face,
};
use crate::i18n::{t, tf};
use crate::theme;

/// From the panel's edge to a card or a row's wash, and from there to what is in it.
const EDGE: f32 = 12.;
const PAD: f32 = 8.;
/// What waits before the rest folds away: who listens now is what the panel is opened for.
const WAITING: usize = 4;

pub(in crate::ui) struct Panel {
    list: ScrollHandle,
    /// Everything that waits, unfolded until the panel closes.
    all: bool,
    _subs: [Subscription; 4],
}

impl Panel {
    pub fn new(panels: Entity<Panels>, cx: &mut Context<Self>) -> Self {
        let open = panels.clone();
        // Looked at is seen, on the way in and while it stands open.
        let look = move |this: &mut Self, cx: &mut Context<Self>| {
            match open.read(cx).friends {
                true => nav::state(cx).friends.mark_seen(),
                // It opens at what is new, however far down it was left.
                false => {
                    this.all = false;
                    this.list.set_offset(point(px(0.), px(0.)));
                }
            }
            cx.notify();
        };
        let look2 = look.clone();
        Panel {
            list: ScrollHandle::new(),
            all: false,
            _subs: [
                cx.observe(&model(cx), move |this, _, cx| look(this, cx)),
                cx.observe(&panels, move |this, _, cx| look2(this, cx)),
                topbar::on_status(cx, |cx| cx.notify()),
                // Whether anybody can be called into a room.
                cx.observe(&super::super::together::model(cx), |_, _, cx| cx.notify()),
            ],
        }
    }
}

/// The button at the end of the panel's title.
pub(in crate::ui) fn add_button(cx: &App) -> Option<AnyElement> {
    let ink = cx.theme().muted_foreground;
    let on = model(cx).read(cx).on();
    on.then(|| {
        icon_button("friends-add", "UserAdd01Icon", 16., t("friends.add"), ink, cx, {
            |_, window, cx| add::open(window, cx)
        })
        .size(px(24.))
        .into_any_element()
    })
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (phase, out, back, friends, mut waiting) = {
            let m = model(cx);
            let m = m.read(cx);
            let v = &m.view;
            (v.phase, v.signed_out, v.way_back, v.friends.clone(), m.waiting())
        };
        let middle = |el: AnyElement| {
            div().size_full().p_6().flex().flex_col().items_center().justify_center().child(el)
        };
        if phase == Phase::Off {
            return middle(intro(out, back, cx)).into_any_element();
        }
        if friends.is_empty() && phase != Phase::Connecting {
            return middle(empty(note(phase, cx), cx)).into_any_element();
        }
        let mut rows: Vec<AnyElement> = Vec::new();
        rows.extend(note(phase, cx).map(|n| n.into_any_element()));
        if phase == Phase::On && model(cx).read(cx).view.keep_code {
            rows.push(keep_code(cx).into_any_element());
        }
        if friends.is_empty() {
            rows.extend((0..3).map(|_| skeleton::row(true).into_any_element()));
        }
        let dates = dates(cx);
        // A question waits for minutes, a song for days.
        waiting.sort_by_key(|i| i.kind == ItemKind::Song);
        // One row more is no reason to fold.
        let fold = !self.all && waiting.len() > WAITING + 1;
        if fold {
            waiting.truncate(WAITING);
        }
        let left: Vec<_> = waiting
            .iter()
            .filter_map(|i| Some(left(i, model(cx).read(cx).view.friend(&i.from)?, &dates, cx)))
            .collect();
        if !left.is_empty() {
            rows.push(title("friends.for_you", None, cx));
            rows.extend(left);
        }
        if fold {
            let more = button("friends-left-all")
                .custom(ghost(cx.theme().muted_foreground, cx))
                .label(t("common.show_more"))
                .w_full()
                .h(px(28.))
                .xsmall()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.all = true;
                    cx.notify();
                }));
            rows.push(more.into_any_element());
        }
        // As in the title bar: who is listening first. Of who is not here, the latest to stop.
        let here = model(cx).read(cx).faces().into_iter().filter(|f| f.status != Status::Off);
        let (on, idle): (Vec<Friend>, Vec<Friend>) = here.partition(|f| f.now.is_some());
        let mut off: Vec<Friend> =
            friends.into_iter().filter(|f| f.status == Status::Off).collect();
        off.sort_by_key(|f| std::cmp::Reverse(f.last.as_ref().map(|s| s.at)));
        // shortcut: every friend is a row that is built, on screen or not; a virtual list when
        // somebody with the full 200 finds it slow.
        for (key, all) in
            [("friends.listening_now", on), ("friends.online", idle), ("friends.offline", off)]
        {
            if all.is_empty() {
                continue;
            }
            rows.push(title(key, Some(all.len()), cx));
            rows.extend(all.into_iter().map(|f| match f.now.clone() {
                Some(s) => listening(f, &s, cx),
                None => person(f, &dates, cx),
            }));
        }
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("friends-panel-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.list)
                    .px(px(EDGE))
                    .pt(px(6.))
                    .pb_4()
                    .flex()
                    .flex_col()
                    .children(rows.into_iter().map(|r| div().flex_none().child(r))),
            )
            .child(Scrollbar::vertical(&self.list))
            .into_any_element()
    }
}

fn title(key: &str, count: Option<usize>, cx: &App) -> AnyElement {
    fine()
        .px(px(4.))
        .pt(px(10.))
        .pb(px(6.))
        .flex()
        .gap_1p5()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(div().min_w_0().truncate().child(t(key)))
        .children(count.map(|n| div().flex_none().opacity(0.6).child(n.to_string())))
        .into_any_element()
}

/// Why the panel may be behind.
fn note(phase: Phase, cx: &App) -> Option<Div> {
    let (glyph, text, again) = match phase {
        Phase::Offline => ("WifiDisconnected01Icon", t("friends.offline_note"), true),
        Phase::Full => ("InformationCircleIcon", t("friends.full_note"), true),
        Phase::Update => ("InformationCircleIcon", t("friends.update_note"), false),
        _ if topbar::private(cx) => ("IncognitoIcon", t("friends.private_on"), false),
        _ => return None,
    };
    let retry = again.then(|| {
        small("friends-retry", "common.retry").on_click(|_, _, cx| nav::state(cx).friends.retry())
    });
    Some(strip(glyph, text, cx).children(retry))
}

/// The one way back to these people, which the user has not looked at yet.
fn keep_code(cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let show = small("friends-keep-code", "friends.show").on_click(|_, window, cx| {
        open_settings_on(settings::Tab::Friends, Some("friends.recovery_title".into()), window, cx);
    });
    let later = t("friends.not_now");
    let away = icon_button("friends-keep-away", "Cancel01Icon", 12., later, muted, cx, {
        |_, _, cx| nav::state(cx).friends.code_read()
    });
    strip("Key01Icon", t("friends.keep_code"), cx).child(show).child(away.size(px(20.)).flex_none())
}

/// A word to the user over the list. What can be done about it goes at its end.
fn strip(glyph: &'static str, text: String, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .mt(px(6.))
        .px(px(10.))
        .py_2()
        .flex()
        .items_center()
        .gap_2()
        .rounded(theme::radius_lg())
        .bg(theme.foreground.opacity(0.06))
        .child(icon(glyph).size(px(14.)).flex_none().text_color(theme.muted_foreground))
        .child(fine().flex_1().min_w_0().child(text))
}

fn small(id: &'static str, label: &str) -> Button {
    button(id).outline().flex_none().label(t(label)).h(px(24.)).px_2().xsmall()
}

// --- Rows -----------------------------------------------------------------------------------------

type Lead = Box<dyn FnOnce(Hsla, f32, &App) -> AnyElement>;
type Menu = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// One row of the panel, the same for everything in it.
struct Row {
    id: SharedString,
    tall: f32,
    /// The colour under it, opaque.
    base: Hsla,
    /// What it starts with. It gets the colour it stands on, and how far the pointer is in.
    lead: Lead,
    words: (String, String),
    /// Not here: the words step back too.
    faint: bool,
    /// Always at its end.
    end: Option<AnyElement>,
    /// Over the end of the words while the pointer is on the row, or as far as `shown`.
    tools: Vec<AnyElement>,
    shown: f32,
    go: Option<Rc<dyn Fn(&mut App)>>,
    /// On a right-click, and on any click where there is no `go`.
    menu: Option<Menu>,
}

impl Row {
    fn draw(self) -> AnyElement {
        let id = self.id.clone();
        motion::hovered(id.clone(), move |h, _, cx| {
            let theme = cx.theme();
            let lit = if self.go.is_some() || self.menu.is_some() { h.t } else { 0. };
            let base = self.base.blend(theme.accent.opacity(lit));
            let muted = theme.muted_foreground;
            let (name, line) = self.words;
            let tools = (!self.tools.is_empty()).then(|| {
                let (clear, solid) =
                    (linear_color_stop(base.opacity(0.), 0.), linear_color_stop(base, 0.35));
                let tools = div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .h_full()
                    .pl(px(28.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .bg(linear_gradient(90., clear, solid))
                    .children(self.tools);
                motion::reveal(tools, h.t.max(self.shown))
            });
            let el = match self.go {
                Some(go) => div().id(id).cursor_pointer().on_click(move |_, _, cx| go(cx)),
                None if self.menu.is_some() => hover::menu_spot(id).cursor_pointer(),
                None => div().id(id),
            };
            let el = el
                .h(px(self.tall))
                .px(px(PAD))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(theme::radius_md())
                // The panel lets a little of the page through: the wash alone, not `base`, or the
                // row shows as a patch on it.
                .bg(theme.accent.opacity(lit))
                .child((self.lead)(base, h.t, cx))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .child(
                            body()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .when(self.faint, |d| d.text_color(muted))
                                .child(name),
                        )
                        .when(!line.is_empty(), |d| {
                            d.child(fine().truncate().text_color(muted).child(line))
                        })
                        .children(tools),
                )
                .children(self.end);
            let el = h.track(el);
            match self.menu {
                Some(menu) => el.context_menu(move |m, w, cx| menu(m, w, cx)).into_any_element(),
                None => el.into_any_element(),
            }
        })
        .into_any_element()
    }
}

/// The colour a row of the panel stands on.
fn ground(cx: &App) -> Hsla {
    theme::extra(cx).card
}

/// The menu of somebody's row, and the ⋯ that opens it.
fn about(f: &Friend, cx: &App) -> (Menu, AnyElement) {
    let who = f.id.clone();
    let menu: Menu = Rc::new(move |m, _, cx| card::menu(m, &who, cx));
    let id = SharedString::from(format!("friends-more-{}", f.id));
    let spot = hover::menu_spot(id)
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::radius_md())
        .cursor_pointer()
        .child(icon("MoreHorizontalIcon").size(px(16.)).text_color(cx.theme().foreground));
    (menu, spot.into_any_element())
}

/// One click sends them what plays here, while something does.
fn sender(f: &Friend, cx: &App) -> Option<AnyElement> {
    let (id, to) = (format!("friends-send-{}", f.id), f.id.clone());
    let (tip, ink) = (t("friends.send_playing"), cx.theme().foreground);
    let send = |cx: &App| {
        icon_button(SharedString::from(id), "SendIcon", 16., tip, ink, cx, move |_, _, cx| {
            send::playing_to(vec![to.clone()], cx)
        })
    };
    plays(cx).then(|| send(cx).size(px(24.)).into_any_element())
}

/// One click calls them into the room here, and opens one when there is none.
fn caller(f: &Friend, cx: &App) -> Option<AnyElement> {
    let (id, who) = (format!("friends-call-{}", f.id), f.clone());
    let (tip, ink) = (t("friends.invite_along"), cx.theme().foreground);
    let call = |cx: &App| {
        let id = SharedString::from(id);
        icon_button(id, "UserGroup02Icon", 16., tip, ink, cx, move |_, _, cx| invite(&who, cx))
    };
    (super::call(f, cx) == Call::Can).then(|| call(cx).size(px(24.)).into_any_element())
}

/// How somebody is, or what they have not answered yet, which says so without the pointer.
fn line(f: &Friend, cx: &App) -> String {
    if model(cx).read(cx).view.asked.contains_key(&f.id) {
        t("friends.asking")
    } else if super::call(f, cx) == Call::Called {
        t("friends.invited")
    } else {
        how(f)
    }
}

/// Somebody listening: them over their song. What is about the person stands in the upper row, what
/// is about the song in the lower one, which a click plays.
fn listening(f: Friend, s: &Song, cx: &App) -> AnyElement {
    let who = f.id.clone();
    let id = move |what: &str| SharedString::from(format!("friends-{what}-{who}"));
    let theme = cx.theme();
    let (border, fg) = (theme.border, theme.foreground);
    let base = ground(cx).blend(fg.opacity(0.02));
    let top = ground(cx).blend(fg.opacity(0.07));
    let (menu, more) = about(&f, cx);
    let asking = model(cx).read(cx).view.asked.contains_key(&f.id);
    let with = f.clone();
    let join = icon_button(
        id("along"),
        "HeadphonesIcon",
        16.,
        t(if asking { "friends.stop_asking" } else { "friends.listen_along" }),
        if asking { theme.primary } else { fg },
        cx,
        move |_, _, cx| listen_with(&with, cx),
    )
    .size(px(24.))
    .into_any_element();
    // In a room there is nobody to go to, only friends to call in.
    let along = if joinable(&f, cx) { Some(join) } else { caller(&f, cx) };
    let line_up = line_up(id("line-up"), &s.track, false, |_| {}, cx).into_any_element();
    let (song, track) = (song_of(&s.track), s.track.clone());
    let play = song.clone();
    let body = Row {
        id: id("song"),
        tall: 44.,
        base,
        lead: Box::new(move |_, lit, cx| played(&track, 32., lit, cx)),
        words: (s.track.title.clone(), s.track.artist.clone()),
        faint: false,
        end: None,
        tools: vec![line_up],
        shown: 0.,
        go: Some(Rc::new(move |cx| cards::play_song(play.clone(), cx))),
        menu: Some(Rc::new(move |m, w, cx| track_menu(m, &song, From::List, w, cx))),
    };
    let head = Row {
        id: id("row"),
        tall: 48.,
        base: top,
        words: (f.name.clone(), line(&f, cx)),
        faint: false,
        end: None,
        tools: sender(&f, cx).into_iter().chain(along).chain([more]).collect(),
        lead: Box::new(move |base, _, cx| worn(&f, 32., base, cx).into_any_element()),
        shown: 0.,
        go: None,
        menu: Some(menu),
    };
    motion::hovered(id("card"), move |h, _, _| {
        // The pointer on either half shows what both can do.
        let (head, body) = (Row { shown: h.t, ..head }, Row { shown: h.t, ..body });
        let r = theme::radius_lg();
        let el = div()
            .id(id("card"))
            .mb_2()
            .rounded(r)
            .border_1()
            .border_color(border)
            .bg(base)
            .child(div().rounded_t(r).bg(top).px(px(4.)).child(head.draw()))
            .child(div().p(px(4.)).child(body.draw()));
        h.track(el).into_any_element()
    })
    .into_any_element()
}

/// Somebody who plays nothing now: how they are, or what they played last when they are gone, which
/// the cover at the end plays.
fn person(f: Friend, dates: &stats::Dates, cx: &App) -> AnyElement {
    let off = f.status == Status::Off;
    let line = match &f.last {
        Some(s) if off => match super::since(s.at, dates) {
            Some(ago) => format!("{} · {ago}", s.track.title),
            None => s.track.title.clone(),
        },
        // They stand under the title that says so already.
        None if off && f.note.is_empty() => String::new(),
        _ => line(&f, cx),
    };
    let last = f.last.as_ref().map(|s| {
        let id = SharedString::from(format!("friends-last-{}", f.id));
        let tip = format!("{}\n{} · {}", last_played(s.at, dates), s.track.title, s.track.artist);
        let (track, song) = (s.track.clone(), song_of(&s.track));
        motion::hovered(id.clone(), move |h, _, cx| {
            let el = div()
                .id(id)
                .flex_none()
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cards::play_song(song.clone(), cx)
                })
                .child(
                    div()
                        .opacity(if off { 0.6 + 0.4 * h.t } else { 1. })
                        .child(played(&track, 28., h.t, cx)),
                );
            h.track(el).into_any_element()
        })
        .into_any_element()
    });
    let (menu, more) = about(&f, cx);
    // An invite stands for minutes: for who is gone it is in the menu only.
    let call = if off { None } else { caller(&f, cx) };
    let tools = sender(&f, cx).into_iter().chain(call).chain([more]).collect();
    Row {
        id: format!("friends-row-{}", f.id).into(),
        tall: 44.,
        base: ground(cx),
        words: (f.name.clone(), line),
        lead: Box::new(move |base, _, cx| worn(&f, 32., base, cx).into_any_element()),
        faint: off,
        end: last,
        tools,
        shown: 0.,
        go: None,
        menu: Some(menu),
    }
    .draw()
}

/// Something a friend left: a song, which a click plays, or a question with its yes.
fn left(item: &Item, from: &Friend, dates: &stats::Dates, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let at = |what: &str| SharedString::from(format!("friends-left-{what}-{}", item.id));
    let gone = item.id.clone();
    let away = move |cx: &mut App| dismiss(vec![gone.clone()], cx);
    let cross = {
        let away = away.clone();
        icon_button(
            at("away"),
            "Cancel01Icon",
            14.,
            t("common.remove"),
            muted,
            cx,
            move |_, _, cx| away(cx),
        )
        .size(px(24.))
        .into_any_element()
    };
    let go = super::action_of(item);
    let Some(track) = item.track.clone().filter(|_| item.kind == ItemKind::Song) else {
        let line = t(match item.kind {
            ItemKind::Room => "friends.asks_along",
            _ => "friends.asks_with",
        });
        let yes = go.map(|(label, go)| {
            let yes = button(at("yes")).primary().label(label).flex_none().h(px(24.)).px(px(10.));
            yes.xsmall().on_click(move |_, _, cx| go(cx))
        });
        let who = from.clone();
        return Row {
            id: at("ask"),
            tall: 44.,
            base: ground(cx),
            words: (from.name.clone(), line),
            lead: Box::new(move |_, _, cx| face(&who.face, &who.name, 32., cx)),
            faint: false,
            end: Some(
                div().flex().items_center().gap_1().children(yes).child(cross).into_any_element(),
            ),
            tools: Vec::new(),
            shown: 0.,
            go: None,
            menu: None,
        }
        .draw();
    };
    let line_up = line_up(at("line-up"), &track, false, away, cx).into_any_element();
    let ago = bell::ago(item.at, chrono::Utc::now().timestamp(), dates);
    let said = format!("{} · {ago}", tf("friends.sent_this", &[("name", &from.name)]));
    let song = song_of(&track);
    Row {
        id: at("song"),
        tall: 44.,
        base: ground(cx),
        words: (track.title.clone(), said),
        lead: Box::new(move |_, lit, cx| played(&track, 32., lit, cx)),
        faint: false,
        end: None,
        tools: vec![line_up, cross],
        shown: 0.,
        go: go.map(|(_, go)| go),
        menu: Some(Rc::new(move |m, w, cx| track_menu(m, &song, From::List, w, cx))),
    }
    .draw()
}

// --- Before there is anybody ------------------------------------------------------------------------

const WORDS: f32 = 232.;

/// The words in the middle of the panel while there is nobody in it.
fn plain(name: &str, text: &str, cx: &App) -> Div {
    let (name, text) = (t(name), t(text));
    div()
        .w_full()
        .text_center()
        .child(body().w_full().font_weight(FontWeight::SEMIBOLD).child(name))
        .child(
            div()
                .mt_1()
                .w_full()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(cx.theme().muted_foreground)
                .child(text),
        )
}

/// A button as wide as the words.
fn wide(id: &'static str, label: &str) -> Button {
    button(id).xsmall().label(t(label)).w_full().h(px(28.))
}

fn empty(note: Option<Div>, cx: &App) -> AnyElement {
    div()
        .w(px(WORDS))
        .flex()
        .flex_col()
        .gap_3()
        .children(note)
        .child(plain("friends.invite_title", "friends.empty_text", cx))
        .child(
            wide("friends-add-first", "friends.add")
                .primary()
                .on_click(|_, window, cx| add::open(window, cx)),
        )
        .into_any_element()
}

/// Before there is a profile, or after the server signed this device out (`back`: the recovery code is
/// still here): three faces as they will stand there, what this is, and the way in.
fn intro(signed_out: bool, back: bool, cx: &App) -> AnyElement {
    // Not people of anybody's: nothing to translate, and nothing to load.
    let song = Song {
        track: Track {
            id: String::new(),
            title: String::new(),
            artist: String::new(),
            thumbnail: None,
            duration_ms: 0,
            queued_by: None,
        },
        at: 0,
    };
    let who =
        [("M", 1, Status::On, true), ("L", 4, Status::On, true), ("N", 6, Status::Idle, false)];
    let base = ground(cx);
    let faces = who.map(|(name, tint, status, on)| {
        let f = Friend {
            name: name.into(),
            face: Face { tint, ..Face::default() },
            status,
            now: on.then(|| song.clone()),
            ..Friend::default()
        };
        worn(&f, 32., base, cx)
    });
    let muted = cx.theme().muted_foreground;
    let said = match (back, signed_out) {
        (true, _) => "friends.signed_out_back",
        (_, true) => "friends.signed_out_note",
        _ => "friends.intro_text",
    };
    let start = wide("friends-start", "friends.start");
    let start = if back { start.custom(ghost(muted, cx)) } else { start.primary() };
    div()
        .w(px(WORDS))
        .flex()
        .flex_col()
        .items_center()
        .gap_3()
        .child(div().flex().gap(px(10.)).children(faces))
        .child(plain("friends.intro_title", said, cx))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .children(back.then(|| {
                    wide("friends-back", "friends.sign_in_again")
                        .primary()
                        .on_click(|_, _, cx| come_back(cx))
                }))
                .child(start.on_click(|_, window, cx| profile::open_setup(None, window, cx)))
                .child(
                    wide("friends-have", "friends.have_profile")
                        .custom(ghost(muted, cx))
                        .on_click(|_, window, cx| profile::open_restore(window, cx)),
                ),
        )
        .child(fine().w_full().text_center().text_color(muted).child(t("friends.intro_private")))
        .into_any_element()
}
