//! The Friends page: songs sent to you, who is listening right now, and what the others played
//! last. Before there is a profile it says what this is; before there is a friend it is the link to
//! send one.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, img, linear_color_stop, linear_gradient, list, prelude::*, px, AnyElement, App, Context,
    Div, ElementId, Entity, FontWeight, Hsla, ListAlignment, ListState, SharedString, Stateful,
    Subscription, WeakEntity, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::switch::Switch;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon};
use innertube::SongItem;
use limusic_core::friends::{track_of, Friend, Item, ItemKind, Phase, Track, MARKS};
use limusic_core::state::AppState;

use super::super::hover::{self, Draw, Look};
use super::super::tracks::Hi;
use super::super::widgets::{button, cover, cover_for, icon, icon_button, placeholder};
use super::super::{bell, cards, detail, library, motion, nav, skeleton, stats, topbar};
use super::{add, face, mark, model, named, profile, send, song_of, Friends};
use crate::i18n::{t, tf};
use crate::theme;

const GAP: f32 = 16.;
/// The words and buttons under a card's cover.
const FOOT: f32 = 144.;
/// Faces on a Now card, over the edge between cover and foot.
const FACE: f32 = 52.;
/// From this width two sent songs, or two friends, sit beside each other.
const PAIR: f32 = 760.;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    ForYou,
    Now,
    Earlier,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Head,
    /// Why the page may be behind: offline, full, too old, or a private session.
    Note,
    Title(Part),
    /// Rows of a section, by the row's number in it.
    ForYou(usize),
    Now(usize),
    /// Nobody is on: what plays here, to send.
    Quiet,
    Earlier(usize),
    /// Before there is a profile.
    Intro,
    /// Before there is a friend.
    Invite,
    Loading,
}

pub struct FriendsPage {
    state: Arc<AppState>,
    friends: Entity<Friends>,
    invite: Entity<add::Invite>,
    playing: Option<SongItem>,
    rows: Vec<Row>,
    pub(in crate::ui) list: ListState,
    width: f32,
    /// The song whose five marks are unfolded.
    open: Option<(String, String)>,
    _subs: Vec<Subscription>,
}

impl FriendsPage {
    pub(in crate::ui) fn new(
        state: Arc<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let playback = cx.global::<nav::Ui>().playback.clone();
        let friends = model(cx);
        let subs = vec![
            cx.observe(&playback, |this, pb, cx| {
                let now = pb.read(cx).now.clone();
                if now.as_ref().map(|s| &s.video_id) != this.playing.as_ref().map(|s| &s.video_id) {
                    this.playing = now;
                    cx.notify();
                }
            }),
            cx.observe_in(&friends, window, |this, _, window, cx| {
                // What comes in while the page is looked at is seen.
                let here = cx.global::<nav::Ui>().nav.read(cx).page == nav::Page::Friends;
                if here && window.is_window_active() {
                    this.state.friends.mark_seen();
                }
                cx.notify();
            }),
            cx.observe_global::<topbar::Status>(|_, cx| cx.notify()),
        ];
        let playing = playback.read(cx).now.clone();
        FriendsPage {
            state,
            friends,
            invite: cx.new(|cx| add::Invite::new(true, window, cx)),
            playing,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            width: 0.,
            open: None,
            _subs: subs,
        }
    }

    /// The page is opened: what was played or queued since the last time leaves "For you", and
    /// nothing on it is new any more.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let done = self.friends.update(cx, |f, _| std::mem::take(&mut f.done));
        if !done.is_empty() {
            super::dismiss(done.into_iter().collect(), cx);
        }
        self.state.friends.mark_seen();
        self.invite.update(cx, |i, cx| i.load(cx));
        cx.notify();
    }

    /// What waits on the page. A mark or a new friend is told by a toast and the bell.
    fn waiting(&self, cx: &App) -> Vec<Item> {
        let kind = |i: &&Item| matches!(i.kind, ItemKind::Song | ItemKind::Room | ItemKind::Knock);
        self.friends.read(cx).view.items.iter().filter(kind).cloned().collect()
    }

    fn split(&self, cx: &App) -> (Vec<Friend>, Vec<Friend>) {
        let friends = self.friends.read(cx);
        let mut rest: Vec<_> =
            friends.view.friends.iter().filter(|f| f.now.is_none()).cloned().collect();
        // The latest to stop comes first.
        rest.sort_by_key(|f| std::cmp::Reverse(f.last.as_ref().map(|s| s.at)));
        (friends.listening(), rest)
    }

    fn cols(&self) -> usize {
        (((self.width + GAP) / (220. + GAP)) as usize).max(1)
    }

    fn pair(&self) -> usize {
        if self.width >= PAIR {
            2
        } else {
            1
        }
    }

    fn layout(&mut self, cx: &App) {
        let view = &self.friends.read(cx).view;
        let (phase, alone) = (view.phase, view.friends.is_empty());
        let mut rows = Vec::new();
        if phase == Phase::Off {
            rows.push(Row::Intro);
        } else {
            rows.push(Row::Head);
            if self.note(cx).is_some() {
                rows.push(Row::Note);
            }
            let (now, rest) = self.split(cx);
            let runs = |n: usize, per: usize| 0..n.div_ceil(per);
            let waiting = self.waiting(cx).len();
            if waiting > 0 {
                rows.push(Row::Title(Part::ForYou));
                rows.extend(runs(waiting, self.pair()).map(Row::ForYou));
            }
            if !now.is_empty() {
                rows.push(Row::Title(Part::Now));
                rows.extend(runs(now.len(), self.cols()).map(Row::Now));
            } else if !alone && self.playing.as_ref().is_some_and(|s| track_of(s).is_some()) {
                rows.push(Row::Quiet);
            }
            if !rest.is_empty() {
                rows.push(Row::Title(Part::Earlier));
                rows.extend(runs(rest.len(), self.pair()).map(Row::Earlier));
            }
            match phase {
                Phase::On if alone => rows.push(Row::Invite),
                Phase::Connecting if alone => rows.push(Row::Loading),
                _ => {}
            }
        }
        if rows != self.rows {
            let (old, n) = library::changed(&self.rows, &rows);
            match self.rows.is_empty() {
                true => self.list.reset(rows.len()),
                false => self.list.splice(old, n),
            }
            self.rows = rows;
        }
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Every row root is `w_full` (D20).
        let row = div().w_full().px_6();
        match self.rows.get(ix).copied().unwrap_or(Row::Loading) {
            Row::Head => row.pt_6().pb_2().child(self.head(cx)),
            Row::Note => row.pt_4().children(self.note(cx).map(|n| self.note_row(n, cx))),
            Row::Title(part) => {
                let key = match part {
                    Part::ForYou => "friends.for_you",
                    Part::Now => "friends.listening_now",
                    Part::Earlier => "friends.earlier",
                };
                row.pt_6().child(cards::heading(t(key), None, None, cx))
            }
            Row::ForYou(n) => row.pb_3().child(self.for_you(n, cx)),
            Row::Now(n) => row.pb_4().child(self.now_row(n, window, cx)),
            Row::Quiet => row.pt_6().child(self.quiet(window, cx)),
            Row::Earlier(n) => row.child(self.earlier(n, cx)),
            Row::Intro => row.py_6().child(self.intro(cx)),
            Row::Invite => row.pt_6().pb_6().child(self.invite.clone()),
            Row::Loading => row.pt_6().children((0..5).map(|_| skeleton::row(true))),
        }
        .into_any_element()
    }

    // --- The top ------------------------------------------------------------------------------

    fn head(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let card = theme::extra(cx).card;
        let view = &self.friends.read(cx).view;
        let on = view.friends.iter().filter(|f| f.now.is_some()).count();
        let line = match on {
            _ if view.friends.is_empty() || view.phase != Phase::On => None,
            0 => Some(t("friends.nobody_on")),
            1 => Some(t("friends.one_on")),
            n => Some(tf("friends.many_on", &[("count", &n.to_string())])),
        };
        let (me, alone) = (view.me.clone(), view.friends.is_empty());
        let sharing = div()
            .h(px(40.))
            .max_w_full()
            .flex()
            .items_center()
            .gap_2p5()
            .pl(px(8.))
            .pr_3()
            .rounded(theme::radius_4xl())
            .border_1()
            .border_color(border)
            .bg(card)
            .child(face(&me.face, &me.name, 24., cx))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t("friends.shares")),
            )
            .child(Switch::new("friends-sharing").checked(me.sharing).on_click(|on, _, cx| {
                let on = *on;
                super::act(cx, move |s| async move { s.set_sharing(on).await }, |(), _| {})
            }));
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_4()
            .gap_y_3()
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.))
                    .child(detail::title(t("friends.title"), 34.))
                    .children(line.map(|l| div().text_sm().text_color(muted).child(l))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(sharing)
                    .when(!alone, |d| {
                        d.child(
                            button("friends-add")
                                .primary()
                                .icon(Icon::new(Hi("UserAdd01Icon")))
                                .label(t("friends.add"))
                                .h(px(40.))
                                .px_4()
                                .on_click(|_, window, cx| add::open(window, cx)),
                        )
                    })
                    .child(
                        icon_button(
                            "friends-profile",
                            "UserCircleIcon",
                            20.,
                            t("friends.your_profile"),
                            muted,
                            cx,
                            |_, window, cx| profile::open(window, cx),
                        )
                        .size(px(40.))
                        .border_1()
                        .border_color(border),
                    ),
            )
    }

    fn note(&self, cx: &App) -> Option<(&'static str, String, bool)> {
        let phase = self.friends.read(cx).view.phase;
        Some(match phase {
            Phase::Offline => ("WifiDisconnected01Icon", t("friends.offline_note"), true),
            Phase::Full => ("InformationCircleIcon", t("friends.full_note"), true),
            Phase::Update => ("InformationCircleIcon", t("friends.update_note"), false),
            _ if topbar::private(cx) => ("ViewOffIcon", t("friends.private_on"), false),
            _ => return None,
        })
    }

    fn note_row(
        &self,
        (glyph, text, again): (&'static str, String, bool),
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_2p5()
            .rounded(theme::radius_xl())
            .bg(theme.muted.opacity(0.4))
            .text_sm()
            .child(icon(glyph).size(px(18.)).flex_none().text_color(theme.muted_foreground))
            .child(div().flex_1().min_w_0().child(text))
            .when(again, |d| {
                d.child(
                    button("friends-retry")
                        .outline()
                        .flex_none()
                        .label(t("common.retry"))
                        .h_8()
                        .px_3()
                        .on_click(cx.listener(|this, _, _, _| this.state.friends.retry())),
                )
            })
    }

    // --- For you ------------------------------------------------------------------------------

    fn for_you(&self, n: usize, cx: &mut Context<Self>) -> Div {
        let per = self.pair();
        let w = (self.width - GAP * (per - 1) as f32) / per as f32;
        let dates = self.dates();
        let items = self.waiting(cx);
        let mut out = Vec::new();
        for item in items.iter().skip(n * per).take(per) {
            let Some(from) = self.friends.read(cx).view.friend(&item.from).cloned() else {
                continue;
            };
            let when = bell::ago(item.at, chrono::Utc::now().timestamp(), &dates);
            let card = match (&item.kind, &item.track) {
                (ItemKind::Song, Some(track)) => self.sent(item, &from, track, when, w, cx),
                _ => self.asks(item, &from, w, cx),
            };
            out.push(card);
        }
        div().flex().gap(px(GAP)).children(out)
    }

    /// A song a friend sent.
    fn sent(
        &self,
        item: &Item,
        from: &Friend,
        track: &Track,
        when: String,
        w: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id: ElementId = SharedString::from(format!("friends-sent-{}", item.id)).into();
        let s = Sent {
            item: item.id.clone(),
            from: from.clone(),
            track: track.clone(),
            when,
            mark: self.mark_on(&from.id, &track.id, cx),
            open: self.is_open(&from.id, &track.id),
            w,
        };
        let page = cx.entity().downgrade();
        let draw: Draw = {
            let (s, id, page) = (s.clone(), id.clone(), page.clone());
            Rc::new(move |look, _, cx| s.face(&id, look, false, &page, cx).into_any_element())
        };
        let song = song_of(track);
        hover::report_card(s.face(&id, Look::REST, true, &page, cx), id, draw)
            .context_menu(move |m, window, cx| {
                cards::item_menu(m, &super::super::home::song_card(song.clone()), window, cx)
            })
            .into_any_element()
    }

    /// Something a friend asks: come into my room, or can I come into yours.
    fn asks(&self, item: &Item, from: &Friend, w: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let (line, hint, yes) = match item.kind {
            ItemKind::Room => ("friends.invites", "friends.invites_hint", "friends.join"),
            _ => ("friends.knocks", "friends.knocks_hint", "friends.let_in"),
        };
        let go = super::action_of(item).map(|(_, go)| go);
        let gone = item.id.clone();
        shell(cx)
            .w(px(w))
            .min_h(px(112.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_4()
            .child(face(&from.face, &from.name, 56., cx))
            .child(
                div()
                    .flex_1()
                    .min_w(px(160.))
                    .child(div().text_base().child(named(line, &from.name, fg)))
                    .child(div().mt_0p5().text_sm().text_color(muted).child(t(hint))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap_2()
                    .child(
                        button(SharedString::from(format!("friends-no-{gone}")))
                            .custom(super::super::widgets::ghost(muted, cx))
                            .label(t("friends.not_now"))
                            .h(px(36.))
                            .px_3()
                            .on_click(move |_, _, cx| super::dismiss(vec![gone.clone()], cx)),
                    )
                    .child(
                        button(SharedString::from(format!("friends-yes-{}", item.id)))
                            .primary()
                            .label(t(yes))
                            .h(px(36.))
                            .px_4()
                            .disabled(go.is_none())
                            .on_click(move |_, _, cx| {
                                if let Some(go) = &go {
                                    go(cx)
                                }
                            }),
                    ),
            )
            .into_any_element()
    }

    // --- Listening now ------------------------------------------------------------------------

    fn now_row(&self, n: usize, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let cols = self.cols();
        let w = ((self.width - GAP * (cols - 1) as f32) / cols as f32).floor();
        let (now, _) = self.split(cx);
        let mut out = Vec::new();
        for f in now.into_iter().skip(n * cols).take(cols) {
            let Some(song) = f.now.clone() else { continue };
            let asking = self.friends.read(cx).view.asked.contains_key(&f.id);
            let card = Now {
                tint: cards::tint_of(&super::card_of(&song.track), window, cx),
                mark: self.mark_on(&f.id, &song.track.id, cx),
                open: self.is_open(&f.id, &song.track.id),
                track: song.track,
                asking,
                w,
                f,
            };
            out.push(self.now_card(card, cx));
        }
        div().flex().gap(px(GAP)).children(out)
    }

    fn now_card(&self, c: Now, cx: &mut Context<Self>) -> AnyElement {
        let id: ElementId = SharedString::from(format!("friends-now-{}", c.f.id)).into();
        let page = cx.entity().downgrade();
        let draw: Draw = {
            let (c, id, page) = (c.clone(), id.clone(), page.clone());
            Rc::new(move |look, _, cx| c.face(&id, look, false, &page, cx).into_any_element())
        };
        let who = c.f.id.clone();
        hover::report_card(c.face(&id, Look::REST, true, &page, cx), id, draw)
            .context_menu(move |m, _, cx| super::friend_menu(m, &who, cx))
            .into_any_element()
    }

    /// Nobody is on: the song playing here and the faces it can go to.
    fn quiet(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(song) = self.playing.clone() else { return div().into_any_element() };
        let lit = cards::tint_of(&super::super::home::song_card(song.clone()), window, cx);
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let (card, side) = (theme::extra(cx).card, if self.width < 560. { 88. } else { 120. });
        let light = if theme.is_dark() { 0.6 } else { 0.22 };
        // The ones who were on last are the ones to send it to.
        let (_, to) = self.split(cx);
        let faces = to.into_iter().take(4).map(|f| {
            let id = f.id.clone();
            div()
                .id(SharedString::from(format!("friends-quiet-{id}")))
                .w(px(64.))
                .flex()
                .flex_col()
                .items_center()
                .gap_1p5()
                .cursor_pointer()
                .child(face(&f.face, &f.name, 44., cx))
                .child(
                    div().max_w_full().truncate().text_xs().text_color(muted).child(f.name.clone()),
                )
                .on_click(move |_, _, cx| send::playing_to(vec![id.clone()], cx))
        });
        let faces: Vec<_> = faces.collect();
        div()
            .relative()
            .w_full()
            .p_5()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_6()
            .rounded(theme::radius_2xl())
            .bg(card)
            .child(div().absolute().inset_0().rounded(theme::radius_2xl()).bg(linear_gradient(
                90.,
                linear_color_stop(lit.opacity(light), 0.),
                linear_color_stop(lit.opacity(0.), 0.6),
            )))
            .child(div().relative().child(cover(&song, side, theme::radius_lg(), 400, cx)))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w(px(180.))
                    .child(div().text_sm().text_color(muted).child(t("friends.you_play")))
                    .child(
                        div()
                            .font_family(theme::heading())
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_clamp(2)
                            .child(song.title.clone()),
                    )
                    .child(
                        div().text_sm().text_color(muted).truncate().child(song.artists.clone()),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_sm().child(t("friends.send_it_to")))
                    .child(div().flex().gap_1().children(faces)),
            )
            .child(cards::hairline(theme::radius_2xl(), theme.foreground).border_color(border))
            .into_any_element()
    }

    // --- Earlier ------------------------------------------------------------------------------

    fn earlier(&self, n: usize, cx: &mut Context<Self>) -> Div {
        let per = self.pair();
        let w = (self.width - GAP * (per - 1) as f32) / per as f32;
        let (_, rest) = self.split(cx);
        let dates = self.dates();
        let now = chrono::Utc::now().timestamp();
        div().flex().gap(px(GAP)).children(rest.into_iter().skip(n * per).take(per).map(|f| {
            let id: ElementId = SharedString::from(format!("friends-was-{}", f.id)).into();
            let when = f.last.as_ref().map(|s| bell::ago(s.at, now, &dates));
            let draw: Draw = {
                let (f, id, when) = (f.clone(), id.clone(), when.clone());
                Rc::new(move |look, _, cx| {
                    was(&f, &id, when.clone(), w, look, false, cx).into_any_element()
                })
            };
            let who = f.id.clone();
            hover::report(was(&f, &id, when, w, Look::REST, true, cx), id, draw)
                .context_menu(move |m, _, cx| super::friend_menu(m, &who, cx))
        }))
    }

    // --- Before the first friend --------------------------------------------------------------

    fn intro(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        let (radius, card, border) = (theme::radius_2xl(), theme::extra(cx).card, theme.border);
        let white = gpui::white();
        let w = self.width;
        let h = if w < PAIR { 340. } else { 400. };
        // The listener's own music, never a stock picture.
        let art = self.playing.clone().filter(|s| s.thumbnail.is_some()).or_else(|| {
            let recent = super::super::home::recents(&self.state);
            let one = recent.into_iter().find(|i| i.thumbnail.is_some())?;
            Some(SongItem { thumbnail: one.thumbnail, ..Default::default() })
        });
        let dark = gpui::black();
        let photo = art.as_ref().and_then(|s| cover_for(s, 1200, w, w)).map(|src| {
            img(src)
                .absolute()
                .inset_0()
                .w(px(w))
                .h(px(h))
                .rounded(radius)
                .object_fit(gpui::ObjectFit::Cover)
        });
        let hero = div()
            .relative()
            .w_full()
            .h(px(h))
            .rounded(radius)
            .bg(cards::shade(primary))
            .children(photo)
            .child(div().absolute().inset_0().rounded(radius).bg(linear_gradient(
                90.,
                linear_color_stop(dark.opacity(0.82), 0.),
                linear_color_stop(dark.opacity(0.25), 1.),
            )))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .p(px(if w < PAIR { 24. } else { 40. }))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .text_color(white)
                    .child(
                        div()
                            .max_w(px(560.))
                            .font_family(theme::heading())
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(if w < PAIR { 32. } else { 46. }))
                            .line_height(gpui::relative(1.15))
                            .child(t("friends.intro_title")),
                    )
                    .child(
                        div()
                            .mt_3()
                            .max_w(px(500.))
                            .text_base()
                            .text_color(white.opacity(0.85))
                            .child(t("friends.intro_text")),
                    )
                    .child(
                        div()
                            .mt_6()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_3()
                            .child(
                                button("friends-start")
                                    .primary()
                                    .icon(Icon::new(Hi("UserMultipleIcon")))
                                    .label(t("friends.start"))
                                    .h(px(46.))
                                    .px_5()
                                    .on_click(|_, window, cx| {
                                        profile::open_setup(None, window, cx)
                                    }),
                            )
                            .child(
                                button("friends-have")
                                    .custom(
                                        super::super::widgets::ghost(white, cx)
                                            .hover(white.opacity(0.12))
                                            .active(white.opacity(0.18)),
                                    )
                                    .label(t("friends.have_profile"))
                                    .h(px(46.))
                                    .px_4()
                                    .on_click(|_, window, cx| profile::open_restore(window, cx)),
                            ),
                    ),
            )
            .child(cards::hairline(radius, white));
        let fact = |glyph: &'static str, name: &'static str, hint: &'static str| {
            div()
                .p_5()
                .flex()
                .gap_3p5()
                .rounded(radius)
                .border_1()
                .border_color(border)
                .bg(card)
                .child(icon(glyph).size(px(22.)).flex_none().text_color(primary))
                .child(
                    div()
                        .min_w_0()
                        .child(
                            div()
                                .font_family(theme::heading())
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t(name)),
                        )
                        .child(div().mt_0p5().text_sm().text_color(muted).child(t(hint))),
                )
        };
        let signed_out = self.friends.read(cx).view.signed_out;
        div()
            .when(signed_out, |d| {
                d.child(div().pb_4().child(
                    self.note_row(
                        ("InformationCircleIcon", t("friends.signed_out_note"), false),
                        cx,
                    ),
                ))
            })
            .child(hero)
            .child(
                div()
                    .mt_4()
                    .grid()
                    .grid_cols(if w < PAIR { 1 } else { 3 })
                    .gap_4()
                    .child(fact("AudioLinesIcon", "friends.intro_see", "friends.intro_see_hint"))
                    .child(fact("SentIcon", "friends.intro_send", "friends.intro_send_hint"))
                    .child(fact("HeadphonesIcon", "friends.intro_join", "friends.intro_join_hint")),
            )
            .child(
                div()
                    .mt_5()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .text_sm()
                    .text_color(muted)
                    .child(icon("LockIcon").size(px(18.)).flex_none().text_color(muted))
                    .child(div().min_w_0().child(t("friends.intro_private"))),
            )
    }

    // --- Marks --------------------------------------------------------------------------------

    fn mark_on(&self, friend: &str, song: &str, cx: &App) -> Option<String> {
        self.friends.read(cx).view.mark(friend, song).map(str::to_owned)
    }

    fn is_open(&self, friend: &str, song: &str) -> bool {
        self.open.as_ref().is_some_and(|(f, s)| f == friend && s == song)
    }

    fn dates(&self) -> stats::Dates {
        let lang = self.state.db.get_setting("locale");
        stats::Dates::new(crate::i18n::current(lang.as_deref()))
    }
}

impl Render for FriendsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Hover copies follow their rows as the list scrolls (D85).
        hover::follow_list(&self.list);
        // A resize redraws a cached view, so this is where the cards learn the page's new width.
        self.width = detail::page_width(window, cx) - 48.;
        self.layout(cx);
        div().size_full().child(
            // Room under the last row for the player bar's card, which floats over the page (D72).
            list(self.list.clone(), cx.processor(|this, ix, window, cx| this.row(ix, window, cx)))
                .size_full()
                .pb(px(super::super::bar_h())),
        )
    }
}

// --- A card's pieces ------------------------------------------------------------------------------

/// The box of a sent song or a question.
fn shell(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .p_3()
        .rounded(theme::radius_2xl())
        .border_1()
        .border_color(theme.border)
        .bg(theme::extra(cx).card)
}

type Go = Box<dyn Fn(&mut Window, &mut App)>;

/// A card's round button: the glyph on `fill`, and on the page's own card (`go`) the click.
fn spot(
    id: String,
    glyph: &'static str,
    tip: String,
    side: f32,
    (fill, ink): (Hsla, Hsla),
    go: Option<Go>,
) -> AnyElement {
    let el = div()
        .size(px(side))
        .flex_none()
        .rounded_full()
        .bg(fill)
        .flex()
        .items_center()
        .justify_center()
        .child(icon(glyph).size(px((side * 0.53).round())).text_color(ink));
    let Some(go) = go else { return el.into_any_element() };
    el.id(SharedString::from(id))
        .cursor_pointer()
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            go(window, cx)
        })
        .into_any_element()
}

/// The react button, or the five marks unfolded in its place.
#[allow(clippy::too_many_arguments)]
fn marks(
    id: &ElementId,
    friend: &str,
    track: &Track,
    chosen: Option<&str>,
    open: bool,
    side: f32,
    (fill, ink, lit): (Hsla, Hsla, Hsla),
    live: bool,
    page: &WeakEntity<FriendsPage>,
) -> AnyElement {
    let at = (friend.to_owned(), track.id.clone());
    if !open {
        let (glyph, tip) = match chosen {
            Some(m) => mark(m),
            None => ("FavouriteIcon", t("friends.react")),
        };
        let page = page.clone();
        let go: Go = Box::new(move |_, cx| {
            let _ = page.update(cx, |p, cx| {
                p.open = Some(at.clone());
                cx.notify();
            });
        });
        let ink = if chosen.is_some() { lit } else { ink };
        return spot(format!("{id}-react"), glyph, tip, side, (fill, ink), live.then_some(go));
    }
    let clear = gpui::transparent_black();
    div()
        .flex()
        .flex_none()
        .rounded_full()
        .bg(fill)
        .children(MARKS.map(|m| {
            let (glyph, tip) = mark(m);
            let on = chosen == Some(m);
            let (page, track, at) = (page.clone(), track.clone(), at.clone());
            let go: Go = Box::new(move |_, cx| {
                super::react(at.0.clone(), track.clone(), m, cx);
                let _ = page.update(cx, |p, cx| {
                    p.open = None;
                    cx.notify();
                });
            });
            let look = if on { (ink.opacity(0.18), lit) } else { (clear, ink) };
            spot(format!("{id}-{m}"), glyph, tip, side, look, live.then_some(go))
        }))
        .into_any_element()
}

/// A song a friend sent, as its card.
#[derive(Clone)]
struct Sent {
    item: String,
    from: Friend,
    track: Track,
    when: String,
    mark: Option<String>,
    open: bool,
    w: f32,
}

impl Sent {
    fn face(
        &self,
        id: &ElementId,
        look: Look,
        live: bool,
        page: &WeakEntity<FriendsPage>,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, primary, on_primary) =
            (theme.foreground, theme.muted_foreground, theme.primary, theme.primary_foreground);
        let clear = gpui::transparent_black();
        let song = song_of(&self.track);
        let side = if self.w < 400. { 72. } else { 88. };
        let play = |song: &SongItem| {
            let (item, song) = (self.item.clone(), song.clone());
            move |cx: &mut App| {
                super::done(&item, cx);
                cards::play_song(song.clone(), cx)
            }
        };
        let (all, disc) = (play(&song), play(&song));
        let queue: Go = {
            let (item, song) = (self.item.clone(), song.clone());
            Box::new(move |_, cx| {
                super::done(&item, cx);
                nav::enqueue(cx, vec![song.clone()], false, None, None)
            })
        };
        let gone = self.item.clone();
        let away: Go = Box::new(move |_, cx| super::dismiss(vec![gone.clone()], cx));
        shell(cx)
            .id(id.clone())
            .relative()
            .w(px(self.w))
            .flex()
            .items_center()
            .gap_4()
            // Opaque, so the hover layer's copy covers the card under it.
            .bg(theme
                .background
                .blend(theme::extra(cx).card)
                .blend(theme.accent.opacity(look.t * 0.6)))
            .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| all(cx)))
            .child(cover(&song, side, theme::radius_lg(), 400, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .text_color(muted)
                            .child(face(&self.from.face, &self.from.name, 20., cx))
                            .child(div().min_w_0().truncate().child(named(
                                "friends.sent_this",
                                &self.from.name,
                                fg,
                            )))
                            .child(div().flex_none().child(self.when.clone())),
                    )
                    .child(
                        div()
                            .mt_1p5()
                            .font_family(theme::heading())
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(self.track.title.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .truncate()
                            .child(self.track.artist.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(marks(
                        id,
                        &self.from.id,
                        &self.track,
                        self.mark.as_deref(),
                        self.open,
                        34.,
                        (clear, fg, primary),
                        live,
                        page,
                    ))
                    .when(!self.open, |d| {
                        d.child(spot(
                            format!("{id}-queue"),
                            "ArrowDownWideNarrowIcon",
                            t("player.add_to_queue"),
                            34.,
                            (clear, fg),
                            live.then_some(queue),
                        ))
                    })
                    .child(spot(
                        format!("{id}-play"),
                        "PlayIcon",
                        t("player.play"),
                        40.,
                        (primary, on_primary),
                        live.then(|| Box::new(move |_: &mut Window, cx: &mut App| disc(cx)) as Go),
                    )),
            )
            // Done with it without playing it: on the corner, once the pointer is here.
            .child(motion_corner(
                spot(
                    format!("{id}-away"),
                    "Cancel01Icon",
                    t("common.remove"),
                    24.,
                    (if live { clear } else { theme.muted }, if live { clear } else { fg }),
                    live.then_some(away),
                ),
                if live { 1. } else { look.t },
            ))
    }
}

fn motion_corner(el: AnyElement, t: f32) -> Div {
    motion::reveal(div().absolute().top(px(-8.)).right(px(-8.)).child(el), t)
}

/// A friend who is listening, as their card: the whole cover, and under it who it is, what it is
/// and what can be done, on the cover's own colour.
#[derive(Clone)]
struct Now {
    f: Friend,
    track: Track,
    tint: Hsla,
    mark: Option<String>,
    open: bool,
    asking: bool,
    w: f32,
}

impl Now {
    fn face(
        &self,
        id: &ElementId,
        look: Look,
        live: bool,
        page: &WeakEntity<FriendsPage>,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (primary, on_primary) = (theme.primary, theme.primary_foreground);
        let (white, w, r) = (gpui::white(), self.w, theme::radius_2xl());
        let song = song_of(&self.track);
        let art = match cover_for(&song, 400, w, w) {
            Some(src) => img(src)
                .size(px(w))
                .flex_none()
                .rounded_tl(r)
                .rounded_tr(r)
                .object_fit(gpui::ObjectFit::Cover)
                .into_any_element(),
            None => placeholder(px(w), px(0.), cx).rounded_t(r).into_any_element(),
        };
        // Lit, the foot leans a little to its own colour's light side.
        let panel = self.tint.blend(white.opacity(0.05 * look.t));
        let quiet = white.opacity(0.1);
        let round = 34_f32.min((w - 28. - 38. - 8.) / 5.);
        let (all, disc, sent) = (song.clone(), song.clone(), self.f.id.clone());
        let sub = match self.asking {
            true => tf("friends.asking", &[("name", &self.f.name)]),
            false => self.track.artist.clone(),
        };
        div()
            .id(id.clone())
            .relative()
            .w(px(w))
            .h(px(w + FOOT))
            .flex_none()
            .flex()
            .flex_col()
            .rounded(r)
            .bg(panel)
            .text_color(white)
            .when(live, |d| {
                d.cursor_pointer().on_click(move |_, _, cx| cards::play_song(all.clone(), cx))
            })
            .child(div().size(px(w)).flex_none().relative().child(art).child(
                div().absolute().inset_0().rounded_t(r).bg(gpui::black().opacity(0.15 * look.t)),
            ))
            .child(
                div()
                    .absolute()
                    .left(px(11.))
                    .top(px(w - 34.))
                    .p(px(3.))
                    .rounded_full()
                    .bg(panel)
                    .child(face(&self.f.face, &self.f.name, FACE, cx)),
            )
            .child(
                div()
                    .h(px(28.))
                    .pl(px(11. + FACE + 6. + 8.))
                    .pr(px(14.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(theme::heading())
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.f.name.clone()),
                    )
                    .child(icon("AudioLinesIcon").size(px(16.)).flex_none().text_color(white)),
            )
            .child(
                div()
                    .px(px(14.))
                    .pt(px(5.))
                    .child(
                        div()
                            .font_family(theme::heading())
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(self.track.title.clone()),
                    )
                    .child(div().text_sm().text_color(white.opacity(0.75)).truncate().child(sub)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(14.))
                    .right(px(14.))
                    .bottom(px(14.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(marks(
                        id,
                        &self.f.id,
                        &self.track,
                        self.mark.as_deref(),
                        self.open,
                        round,
                        (if self.open { gpui::black().opacity(0.3) } else { quiet }, white, white),
                        live,
                        page,
                    ))
                    .when(!self.open, |d| {
                        d.child(spot(
                            format!("{id}-send"),
                            "SentIcon",
                            t("friends.send_playing"),
                            round,
                            (quiet, white),
                            live.then(|| {
                                Box::new(move |_: &mut Window, cx: &mut App| {
                                    send::playing_to(vec![sent.clone()], cx)
                                }) as Go
                            }),
                        ))
                        .child(match live {
                            true => hover::menu_spot(SharedString::from(format!("{id}-more")))
                                .cursor_pointer()
                                .child(more(round, quiet, white))
                                .into_any_element(),
                            false => more(round, quiet, white),
                        })
                    })
                    .child(div().flex_1())
                    .child(spot(
                        format!("{id}-play"),
                        "PlayIcon",
                        t("player.play"),
                        38.,
                        (primary, on_primary),
                        live.then(|| {
                            Box::new(move |_: &mut Window, cx: &mut App| {
                                cards::play_song(disc.clone(), cx)
                            }) as Go
                        }),
                    )),
            )
            .child(cards::hairline(r, white))
    }
}

fn more(side: f32, fill: Hsla, ink: Hsla) -> AnyElement {
    spot(String::new(), "MoreHorizontalIcon", String::new(), side, (fill, ink), None)
}

/// A friend who is not listening: what they played last, and when.
fn was(
    f: &Friend,
    id: &ElementId,
    when: Option<String>,
    w: f32,
    look: Look,
    live: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    let song = f.last.as_ref().map(|s| song_of(&s.track));
    let line = match &f.last {
        Some(s) if s.track.artist.is_empty() => s.track.title.clone(),
        Some(s) => format!("{} · {}", s.track.title, s.track.artist),
        None => t("friends.nothing_lately"),
    };
    let (play, has) = (song.clone(), song.is_some());
    div()
        .id(id.clone())
        .relative()
        .w(px(w))
        .h(px(64.))
        .px_3()
        .flex()
        .items_center()
        .gap_3()
        .rounded(theme::radius_xl())
        // Opaque over the row it covers.
        .when(!live, |d| d.bg(theme.background.blend(theme.accent.opacity(look.t))))
        .when_some(play.filter(|_| live), |d, song| {
            d.cursor_pointer().on_click(move |_, _, cx| cards::play_song(song.clone(), cx))
        })
        .child(face(&f.face, &f.name, 40., cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(f.name.clone()))
                .child(div().text_sm().text_color(muted).truncate().child(line)),
        )
        .children(when.map(|w| div().flex_none().text_xs().text_color(muted).child(w)))
        .child(
            div()
                .relative()
                .flex_none()
                .size(px(40.))
                .children(song.map(|s| cover(&s, 40., theme::radius_md(), 120, cx)))
                .when(has && !live, |d| d.child(cards::dim(theme::radius_md(), look.t * 1.6)))
                .child(cards::more_spot(
                    id,
                    live,
                    look.t,
                    4.,
                    4.,
                    if has { gpui::transparent_black() } else { theme.muted },
                    if has { gpui::white() } else { fg },
                )),
        )
}
