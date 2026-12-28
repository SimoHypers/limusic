//! What stands in the page's grid: a song (one a friend is playing, or one they sent), a friend
//! who is not listening, and something a friend asks. Every card in a column is as wide, and the
//! ones that can share a row are as high.

use std::rc::Rc;

use gpui::{
    div, img, prelude::*, px, AnyElement, App, Div, ElementId, FontWeight, Hsla, SharedString,
    Stateful, WeakEntity, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _};
use limusic_core::friends::{Friend, Item, ItemKind, Status, Track, MARKS};

use super::super::hover::{self, Draw, Look};
use super::super::widgets::{button, cover, cover_for, ghost, icon, placeholder};
use super::super::{cards, nav};
use super::page::FriendsPage;
use super::status::{word, worn};
use super::{emoji, face, named, song_of};
use crate::i18n::t;
use crate::theme;

/// A song card's height, and the side of its cover.
const TALL: f32 = 144.;
/// A friend who is not listening.
const SHORT: f32 = 64.;
/// Buttons in a card.
const SPOT: f32 = 28.;

type Go = Box<dyn Fn(&mut Window, &mut App)>;

/// The page's own colour under a card, opaque so the hover layer's copy covers the card under it.
fn ground(lit: f32, tint: Option<Hsla>, cx: &App) -> Hsla {
    let theme = cx.theme();
    let base = theme.background.blend(theme::extra(cx).card);
    let base = match tint {
        Some(c) => base.blend(c.opacity(if theme.is_dark() { 0.42 } else { 0.09 })),
        None => base,
    };
    base.blend(theme.foreground.opacity(0.05 * lit))
}

/// A bare round button; `go` only on the page's own card, not on its lit copy.
fn spot(
    id: String,
    tip: String,
    fill: Hsla,
    child: impl IntoElement,
    go: Option<Go>,
) -> AnyElement {
    let el = div()
        .size(px(SPOT))
        .flex_none()
        .rounded_full()
        .bg(fill)
        .flex()
        .items_center()
        .justify_center()
        .child(child);
    let Some(go) = go else { return el.into_any_element() };
    pressed(el.id(SharedString::from(id)), go)
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .into_any_element()
}

/// `el` as a button on a card that is a click itself.
fn pressed(el: Stateful<Div>, go: Go) -> Stateful<Div> {
    el.cursor_pointer()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            go(window, cx)
        })
}

/// A card's one button with words.
fn pill(id: String, label: String, go: Option<Go>, cx: &App) -> AnyElement {
    let fg = cx.theme().foreground;
    let el = div()
        .h(px(SPOT))
        .min_w_0()
        .px_3()
        .flex()
        .items_center()
        .rounded_full()
        .bg(fg.opacity(0.1))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .child(div().min_w_0().truncate().child(label));
    match go {
        Some(go) => pressed(el.id(SharedString::from(id)), go).into_any_element(),
        None => el.into_any_element(),
    }
}

/// A song a friend plays now, or one they sent.
#[derive(Clone)]
pub(super) struct SongCard {
    pub from: Friend,
    pub track: Track,
    /// The item it came as and how long ago, for one that was sent.
    pub sent: Option<(String, String)>,
    /// The cover's own colour.
    pub tint: Hsla,
    /// The reader's emoji on it.
    pub mark: Option<String>,
    /// The five emoji are unfolded.
    pub open: bool,
    /// They were asked to listen together, and have not answered yet.
    pub asking: bool,
    pub w: f32,
}

impl SongCard {
    pub fn draw(self, page: WeakEntity<FriendsPage>, cx: &App) -> AnyElement {
        let key = self.sent.as_ref().map_or(&self.from.id, |(item, _)| item);
        let id: ElementId = SharedString::from(format!("friends-song-{key}")).into();
        let copy: Draw = {
            let (c, id, page) = (self.clone(), id.clone(), page.clone());
            Rc::new(move |look, _, cx| c.face(&id, look, false, &page, cx).into_any_element())
        };
        let el = hover::report_card(self.face(&id, Look::REST, true, &page, cx), id, copy);
        if self.sent.is_some() {
            let song = song_of(&self.track);
            return el
                .context_menu(move |m, window, cx| {
                    let card = super::super::home::song_card(song.clone());
                    cards::item_menu(m, &card, window, cx)
                })
                .into_any_element();
        }
        let who = self.from.id;
        el.context_menu(move |m, _, cx| super::friend_menu(m, &who, cx)).into_any_element()
    }

    fn face(
        &self,
        id: &ElementId,
        look: Look,
        live: bool,
        page: &WeakEntity<FriendsPage>,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, r) = (theme.foreground, theme.muted_foreground, theme::radius_2xl());
        let base = ground(look.t, Some(self.tint), cx);
        let song = song_of(&self.track);
        let art = match cover_for(&song, 400, TALL, TALL) {
            Some(src) => img(src)
                .size(px(TALL))
                .rounded_tl(r)
                .rounded_bl(r)
                .object_fit(gpui::ObjectFit::Cover)
                .into_any_element(),
            None => {
                placeholder(px(TALL), px(0.), cx).rounded_tl(r).rounded_bl(r).into_any_element()
            }
        };
        let play = {
            let (item, song) = (self.sent.as_ref().map(|(i, _)| i.clone()), song.clone());
            Rc::new(move |cx: &mut App| {
                if let Some(item) = &item {
                    super::done(item, cx);
                }
                cards::play_song(song.clone(), cx)
            })
        };
        let (all, pressed) = (play.clone(), play);
        let who = div().flex_1().min_w_0().truncate().text_sm().text_color(muted).child(
            match (&self.sent, self.from.note.is_empty()) {
                (Some(_), _) => named("friends.sent_this", &self.from.name, fg).into_any_element(),
                (None, true) => div()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(self.from.name.clone())
                    .into_any_element(),
                (None, false) => {
                    super::noted(&self.from.name, &self.from.note, fg).into_any_element()
                }
            },
        );
        let corner = match &self.sent {
            Some((item, _)) => {
                let item = item.clone();
                let go: Go = Box::new(move |_, cx| super::dismiss(vec![item.clone()], cx));
                let glyph = icon("Cancel01Icon").size(px(14.)).text_color(muted);
                spot(
                    format!("{id}-away"),
                    t("common.remove"),
                    gpui::transparent_black(),
                    glyph,
                    live.then_some(go),
                )
            }
            None => more(id, live, muted),
        };
        let when = self
            .sent
            .as_ref()
            .map(|(_, when)| div().flex_none().text_xs().text_color(muted).child(when.clone()));
        div()
            .id(id.clone())
            .relative()
            .w(px(self.w))
            .h(px(TALL))
            .flex_none()
            .flex()
            .rounded(r)
            .bg(base)
            .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| all(cx)))
            .child(div().relative().size(px(TALL)).flex_none().child(art).when(!live, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded_tl(r)
                        .rounded_bl(r)
                        .bg(gpui::black().opacity(0.35 * look.t))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(44.))
                                .rounded_full()
                                .bg(theme.primary)
                                .opacity(look.t)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    icon("PlayIcon")
                                        .size(px(20.))
                                        .text_color(theme.primary_foreground),
                                ),
                        ),
                )
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl_4()
                    .pr_4()
                    .py(px(14.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(24.))
                            // The corner button's glyph, not its box, ends where the text does.
                            .mr(px(-7.))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(worn(
                                &self.from.face,
                                &self.from.name,
                                // A song they sent says nothing about now.
                                if self.sent.is_some() { Status::Off } else { self.from.status },
                                22.,
                                base,
                                cx,
                            ))
                            .child(who)
                            .children(when)
                            .child(corner),
                    )
                    .child(
                        div()
                            .mt_2()
                            .truncate()
                            .font_family(theme::heading())
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.track.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .text_color(muted)
                            .child(self.track.artist.clone()),
                    )
                    .child(div().flex_1())
                    .child(self.foot(id, live, pressed, page, cx)),
            )
            .child(cards::hairline(r, fg))
    }

    /// The buttons, or the five emoji in their place.
    fn foot(
        &self,
        id: &ElementId,
        live: bool,
        play: Rc<dyn Fn(&mut App)>,
        page: &WeakEntity<FriendsPage>,
        cx: &App,
    ) -> Div {
        let theme = cx.theme();
        let (fg, clear) = (theme.foreground, gpui::transparent_black());
        let at = (self.from.id.clone(), self.track.id.clone());
        let row = div().flex().items_center().gap_2();
        if self.open {
            let marks = MARKS.map(|m| {
                let on = self.mark.as_deref() == Some(m);
                let (page, track, at) = (page.clone(), self.track.clone(), at.clone());
                let go: Go = Box::new(move |_, cx| {
                    super::react(at.0.clone(), track.clone(), m, cx);
                    let _ = page.update(cx, |p, cx| p.unfold(None, cx));
                });
                let fill = if on { fg.opacity(0.16) } else { clear };
                spot(
                    format!("{id}-{m}"),
                    super::mark_name(m),
                    fill,
                    emoji(m, 20.),
                    live.then_some(go),
                )
            });
            return row.gap_1().ml(px(-4.)).children(marks);
        }
        let unfold: Go = {
            let page = page.clone();
            Box::new(move |_, cx| {
                let _ = page.update(cx, |p, cx| p.unfold(Some(at.clone()), cx));
            })
        };
        let face = match &self.mark {
            Some(m) => emoji(m, 18.),
            None => icon("SmilePlusIcon").size(px(16.)).text_color(fg).into_any_element(),
        };
        let react = spot(
            format!("{id}-react"),
            t("friends.react"),
            fg.opacity(0.1),
            face,
            live.then_some(unfold),
        );
        let row = match &self.sent {
            Some((item, _)) => {
                let (item, song) = (item.clone(), song_of(&self.track));
                let queue: Go = Box::new(move |_, cx| {
                    super::done(&item, cx);
                    nav::enqueue(cx, vec![song.clone()], false, None, None)
                });
                let go: Go = Box::new(move |_, cx| play(cx));
                let glyph = icon("ArrowDownWideNarrowIcon").size(px(16.)).text_color(fg);
                row.child(pill(format!("{id}-play"), t("player.play"), live.then_some(go), cx))
                    .child(spot(
                        format!("{id}-queue"),
                        t("player.add_to_queue"),
                        fg.opacity(0.1),
                        glyph,
                        live.then_some(queue),
                    ))
            }
            None => {
                let from = self.from.clone();
                let go: Go = Box::new(move |_, cx| super::listen_with(&from, cx));
                let label = t(if self.asking { "friends.asking" } else { "friends.listen_along" });
                let go = (live && !self.asking).then_some(go);
                row.child(pill(format!("{id}-join"), label, go, cx))
            }
        };
        row.child(react)
    }
}

/// The ⋯ at a card's right end, which opens the menu a right-click does.
fn more(id: &ElementId, live: bool, ink: Hsla) -> AnyElement {
    let glyph = icon("MoreHorizontalIcon").size(px(16.)).text_color(ink);
    let el = spot(String::new(), String::new(), gpui::transparent_black(), glyph, None);
    match live {
        true => hover::menu_spot(SharedString::from(format!("{id}-more")))
            .flex_none()
            .cursor_pointer()
            .child(el)
            .into_any_element(),
        false => el,
    }
}

/// A friend who is not listening: how they are, and what they played last.
#[derive(Clone)]
pub(super) struct FriendCard {
    pub f: Friend,
    /// How long ago their last song ended, from a minute on.
    pub when: Option<String>,
    pub w: f32,
}

impl FriendCard {
    pub fn draw(self, cx: &App) -> AnyElement {
        let id: ElementId = SharedString::from(format!("friends-friend-{}", self.f.id)).into();
        let copy: Draw = {
            let (c, id) = (self.clone(), id.clone());
            Rc::new(move |look, _, cx| c.face(&id, look, false, cx).into_any_element())
        };
        let el = hover::report(self.face(&id, Look::REST, true, cx), id, copy);
        let who = self.f.id;
        el.context_menu(move |m, _, cx| super::friend_menu(m, &who, cx)).into_any_element()
    }

    fn face(&self, id: &ElementId, look: Look, live: bool, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, r) = (theme.foreground, theme.muted_foreground, theme::radius_2xl());
        let base = ground(look.t, None, cx);
        let (f, here) = (&self.f, self.f.status != Status::Off);
        let song = f.last.as_ref().map(|s| song_of(&s.track));
        let line = match (&f.last, &self.when) {
            _ if !f.note.is_empty() => Some(f.note.clone()),
            (Some(s), Some(when)) => Some(format!("{} · {when}", s.track.title)),
            (Some(s), None) => Some(s.track.title.clone()),
            // The heading over the card says it.
            _ if !here => None,
            _ => Some(word(f.status)),
        };
        let play = song.clone();
        div()
            .id(id.clone())
            .relative()
            .w(px(self.w))
            .h(px(SHORT))
            .flex_none()
            .pl_3()
            .pr_2()
            .flex()
            .items_center()
            .gap_3()
            .rounded(r)
            .bg(base)
            .when_some(play.filter(|_| live), |d, song| {
                d.cursor_pointer().on_click(move |_, _, cx| cards::play_song(song.clone(), cx))
            })
            .child(
                // Who is not here steps back a little.
                div()
                    .flex_none()
                    .when(!here, |d| d.opacity(0.6))
                    .child(worn(&f.face, &f.name, f.status, 40., base, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if here { fg } else { muted })
                            .child(f.name.clone()),
                    )
                    .children(line.map(|l| div().truncate().text_xs().text_color(muted).child(l))),
            )
            .children(song.map(|s| {
                let r = theme::radius_md();
                div().relative().size(px(40.)).flex_none().child(cover(&s, 40., r, 120, cx)).when(
                    !live,
                    |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(r)
                                .bg(gpui::black().opacity(0.5))
                                .opacity(look.t)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("PlayIcon").size(px(18.)).text_color(gpui::white())),
                        )
                    },
                )
            }))
            .child(more(id, live, muted))
            .child(cards::hairline(r, fg))
    }
}

/// Something a friend asks: come into my room, or may I come into yours.
pub(super) fn asks(item: &Item, from: &Friend, w: f32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (fg, muted, r) = (theme.foreground, theme.muted_foreground, theme::radius_2xl());
    let (line, hint, yes) = match item.kind {
        ItemKind::Room => ("friends.invites", "friends.invites_hint", "friends.join"),
        _ => ("friends.knocks", "friends.knocks_hint", "friends.let_in"),
    };
    let go = super::action_of(item).map(|(_, go)| go);
    let gone = item.id.clone();
    div()
        .relative()
        .w(px(w))
        .h(px(TALL))
        .flex_none()
        .p_4()
        .flex()
        .gap_4()
        .rounded(r)
        .bg(ground(0., None, cx))
        .child(face(&from.face, &from.name, 48., cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .line_clamp(2)
                        .text_ellipsis()
                        .text_sm()
                        .child(named(line, &from.name, fg)),
                )
                .child(div().truncate().text_xs().text_color(muted).child(t(hint)))
                .child(div().flex_1())
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            button(SharedString::from(format!("friends-yes-{}", item.id)))
                                .primary()
                                .label(t(yes))
                                .h(px(30.))
                                .px_4()
                                .text_xs()
                                .disabled(go.is_none())
                                .on_click(move |_, _, cx| {
                                    if let Some(go) = &go {
                                        go(cx)
                                    }
                                }),
                        )
                        .child(
                            button(SharedString::from(format!("friends-no-{gone}")))
                                .custom(ghost(muted, cx))
                                .label(t("friends.not_now"))
                                .h(px(30.))
                                .px_3()
                                .text_xs()
                                .on_click(move |_, _, cx| super::dismiss(vec![gone.clone()], cx)),
                        ),
                ),
        )
        .child(cards::hairline(r, fg))
        .into_any_element()
}

/// Two songs as they would stand on the page, before there is a friend to play them: no clicks.
pub(super) fn sample(c: &SongCard, page: &WeakEntity<FriendsPage>, cx: &App) -> AnyElement {
    let id: ElementId = SharedString::from(format!("friends-sample-{}", c.from.id)).into();
    c.face(&id, Look::REST, false, page, cx).into_any_element()
}
