//! The Friends page: what waits for you, who is listening, who else is here, and who is not. One
//! grid for all of it. Before there is a profile it says what this is; before there is a friend it
//! is the link to send one.

use std::sync::Arc;

use gpui::{
    div, list, prelude::*, px, AnyElement, App, Context, Div, Entity, FontWeight, ListAlignment,
    ListState, Subscription, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Icon};
use limusic_core::friends::{Face, Friend, Item, ItemKind, Phase, Status, Track};
use limusic_core::state::AppState;

use super::super::tracks::Hi;
use super::super::widgets::{button, ghost, icon};
use super::super::{bell, detail, hover, library, nav, skeleton, stats, topbar};
use super::super::{cards as tiles, home};
use super::cards::{asks, sample, FriendCard, SongCard};
use super::status::Mine;
use super::{add, model, profile, Friends};
use crate::i18n::{t, tf};
use crate::theme;

const GAP: f32 = 16.;
/// The narrowest a card gets: another column comes as soon as one this wide fits.
const CARD: f32 = 320.;
/// From this width the page's opening words have the preview beside them.
const WIDE: f32 = 820.;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    ForYou,
    Listening,
    Online,
    Offline,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Head,
    /// Why the page may be behind: offline, full, too old, or a private session.
    Note,
    Title(Part),
    /// A row of a section's cards, by its number in it.
    Cards(Part, usize),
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
    mine: Entity<Mine>,
    rows: Vec<Row>,
    pub(in crate::ui) list: ListState,
    width: f32,
    /// The friend and song whose five emoji are unfolded.
    open: Option<(String, String)>,
    _subs: Vec<Subscription>,
}

impl FriendsPage {
    pub(in crate::ui) fn new(
        state: Arc<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let friends = model(cx);
        let subs = vec![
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
        FriendsPage {
            state,
            friends,
            invite: cx.new(|cx| add::Invite::new(true, window, cx)),
            mine: cx.new(|cx| Mine::new(window, cx)),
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

    /// Unfold the five emoji on a friend's song, or fold them.
    pub(super) fn unfold(&mut self, at: Option<(String, String)>, cx: &mut Context<Self>) {
        self.open = at;
        cx.notify();
    }

    /// What waits on the page. An emoji or a new friend is told by a toast and the bell.
    fn waiting(&self, cx: &App) -> Vec<Item> {
        let kind = |i: &&Item| matches!(i.kind, ItemKind::Song | ItemKind::Room | ItemKind::Knock);
        self.friends.read(cx).view.items.iter().filter(kind).cloned().collect()
    }

    /// The friends who are not listening: here, or not.
    fn quiet(&self, here: bool, cx: &App) -> Vec<Friend> {
        let friends = &self.friends.read(cx).view.friends;
        let one = |f: &&Friend| f.now.is_none() && (f.status != Status::Off) == here;
        let mut all: Vec<_> = friends.iter().filter(one).cloned().collect();
        if !here {
            // The latest to stop comes first.
            all.sort_by_key(|f| std::cmp::Reverse(f.last.as_ref().map(|s| s.at)));
        }
        all
    }

    /// How many cards stand in a row, and how wide each is.
    fn grid(&self) -> (usize, f32) {
        let cols = (((self.width + GAP) / (CARD + GAP)) as usize).max(1);
        (cols, ((self.width - GAP * (cols - 1) as f32) / cols as f32).floor())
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
            let counts = [
                (Part::ForYou, self.waiting(cx).len()),
                (Part::Listening, self.friends.read(cx).order.len()),
                (Part::Online, self.quiet(true, cx).len()),
                (Part::Offline, self.quiet(false, cx).len()),
            ];
            for (part, n) in counts.into_iter().filter(|(_, n)| *n > 0) {
                rows.push(Row::Title(part));
                rows.extend((0..n.div_ceil(self.grid().0)).map(|r| Row::Cards(part, r)));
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
            Row::Head => row.pt_6().child(self.head(cx)),
            Row::Note => row.pt_4().children(self.note(cx).map(|n| self.note_row(n, cx))),
            Row::Title(part) => {
                let key = match part {
                    Part::ForYou => "friends.for_you",
                    Part::Listening => "friends.listening_now",
                    Part::Online => "friends.online",
                    Part::Offline => "friends.offline",
                };
                // The cards' own 16 px under the section before it makes this 32.
                row.pt_4().child(tiles::heading(t(key), None, None, cx))
            }
            Row::Cards(part, n) => row.pb_4().child(self.cards(part, n, window, cx)),
            Row::Intro => row.py_6().child(self.intro(window, cx)),
            Row::Invite => row.pt_6().pb_6().child(self.invite.clone()),
            Row::Loading => row.pt_6().children((0..5).map(|_| skeleton::row(true))),
        }
        .into_any_element()
    }

    // --- The top ------------------------------------------------------------------------------

    fn head(&self, cx: &mut Context<Self>) -> Div {
        let view = &self.friends.read(cx).view;
        let here = view.friends.iter().filter(|f| f.status != Status::Off).count();
        let on = view.friends.iter().filter(|f| f.now.is_some()).count();
        let line = match (here, on) {
            _ if view.friends.is_empty() || view.phase != Phase::On => None,
            (0, 0) => Some(t("friends.nobody_on")),
            (here, 0) => Some(tf("friends.count_online", &[("count", &here.to_string())])),
            (here, on) => {
                // Someone can play with their status hidden for a moment: never fewer than play.
                let here = tf("friends.count_online", &[("count", &here.max(on).to_string())]);
                let on = tf("friends.count_listening", &[("count", &on.to_string())]);
                Some(format!("{here} · {on}"))
            }
        };
        let alone = view.friends.is_empty();
        let muted = cx.theme().muted_foreground;
        div()
            .pb_2()
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(detail::title(t("friends.title"), 34.))
                    .children(line.map(|l| div().truncate().text_sm().text_color(muted).child(l))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .when(!alone, |d| {
                        d.child(
                            button("friends-add")
                                .outline()
                                .icon(Icon::new(Hi("UserAdd01Icon")))
                                .label(t("friends.add"))
                                .h(px(36.))
                                .px_4()
                                .on_click(|_, window, cx| add::open(window, cx)),
                        )
                    })
                    .child(self.mine.clone()),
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

    // --- The cards ----------------------------------------------------------------------------

    fn cards(&self, part: Part, n: usize, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let (cols, w) = self.grid();
        let lang = self.state.db.get_setting("locale");
        let dates = stats::Dates::new(crate::i18n::current(lang.as_deref()));
        let ago = |at: i64| bell::ago(at, chrono::Utc::now().timestamp(), &dates);
        let page = cx.entity().downgrade();
        let at = n * cols;
        let out: Vec<AnyElement> = match part {
            Part::ForYou => {
                let items = self.waiting(cx).into_iter().skip(at).take(cols);
                items
                    .filter_map(|i| {
                        let from = self.friends.read(cx).view.friend(&i.from).cloned()?;
                        let Some(track) = i.track.clone().filter(|_| i.kind == ItemKind::Song)
                        else {
                            return Some(asks(&i, &from, w, cx));
                        };
                        let sent = Some((i.id.clone(), ago(i.at)));
                        let card = self.song(from, track, sent, w, window, cx);
                        Some(card.draw(page.clone(), cx))
                    })
                    .collect()
            }
            Part::Listening => {
                let on = self.friends.read(cx).listening().into_iter().skip(at).take(cols);
                on.filter_map(|f| {
                    let track = f.now.clone()?.track;
                    Some(self.song(f, track, None, w, window, cx).draw(page.clone(), cx))
                })
                .collect()
            }
            Part::Online | Part::Offline => {
                let all = self.quiet(part == Part::Online, cx).into_iter().skip(at).take(cols);
                all.map(|f| {
                    let when = f.last.as_ref().and_then(|s| super::since(s.at, &dates));
                    FriendCard { f, when, w }.draw(cx)
                })
                .collect()
            }
        };
        div().flex().gap(px(GAP)).children(out)
    }

    fn song(
        &self,
        from: Friend,
        track: Track,
        sent: Option<(String, String)>,
        w: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> SongCard {
        let tint = tiles::tint_of(&super::card_of(&track), window, cx);
        let view = &self.friends.read(cx).view;
        let at = (from.id.clone(), track.id.clone());
        SongCard {
            mark: view.mark(&at.0, &at.1).map(str::to_owned),
            asking: view.asked.contains_key(&from.id),
            open: self.open.as_ref() == Some(&at),
            from,
            track,
            sent,
            tint,
            w,
        }
    }

    // --- Before the first friend --------------------------------------------------------------

    fn intro(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let wide = self.width >= WIDE;
        let preview = self.preview(window, cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .child(
                div()
                    .w_full()
                    .max_w(px(480.))
                    .font_family(theme::heading())
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(40.))
                    .line_height(gpui::relative(1.15))
                    .child(t("friends.intro_title")),
            )
            .child(
                div()
                    .mt_4()
                    .w_full()
                    .max_w(px(440.))
                    .text_color(muted)
                    .child(t("friends.intro_text")),
            )
            .child(
                div()
                    .mt_8()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button("friends-start")
                            .primary()
                            .label(t("friends.start"))
                            .h(px(40.))
                            .px_5()
                            .on_click(|_, window, cx| profile::open_setup(None, window, cx)),
                    )
                    .child(
                        button("friends-have")
                            .custom(ghost(theme.foreground, cx))
                            .label(t("friends.have_profile"))
                            .h(px(40.))
                            .px_4()
                            .on_click(|_, window, cx| profile::open_restore(window, cx)),
                    ),
            )
            .child(
                div()
                    .mt_8()
                    .w_full()
                    .max_w(px(440.))
                    .text_xs()
                    .text_color(muted)
                    .child(t("friends.intro_private")),
            );
        let signed_out = self.friends.read(cx).view.signed_out;
        div()
            .when(signed_out, |d| {
                let said = ("InformationCircleIcon", t("friends.signed_out_note"), false);
                d.child(self.note_row(said, cx))
            })
            .child(
                div()
                    .pt(px(if wide { 64. } else { 24. }))
                    .flex()
                    .map(|d| if wide { d.items_center() } else { d.flex_col() })
                    .gap(px(if wide { 48. } else { 40. }))
                    .child(words.when(!wide, |d| d.flex_none().w_full()))
                    .children(preview),
            )
    }

    /// How the page looks with friends on it, made of the listener's own music. Nothing until there
    /// is some.
    fn preview(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        // Names, not words: there is nothing to translate.
        const WHO: [(&str, u8, Status, Option<&str>); 3] = [
            ("Maya", 1, Status::On, None),
            ("Leo", 4, Status::On, Some("fire")),
            ("Noor", 6, Status::Dnd, None),
        ];
        // An album reads as a song here; a playlist or an artist does not.
        let albums = cx.global::<nav::Ui>().library.read(cx).albums.clone();
        let fits = |i: &innertube::BrowseItem| {
            matches!(i.kind, "song" | "album") && i.thumbnail.is_some() && i.subtitle.is_some()
        };
        let all = home::recents(&self.state).into_iter().chain(albums).filter(fits);
        let mut songs: Vec<innertube::BrowseItem> = Vec::new();
        for i in all {
            if songs.len() < WHO.len() && songs.iter().all(|s| s.title != i.title) {
                songs.push(i);
            }
        }
        if songs.is_empty() {
            return None;
        }
        let w = self.width.min(400.);
        let page = cx.entity().downgrade();
        let mut out = Vec::new();
        for (i, (name, face, status, mark)) in songs.iter().zip(WHO) {
            let c = SongCard {
                from: Friend {
                    id: name.into(),
                    name: name.into(),
                    face: Face { tint: face, ..Face::default() },
                    status,
                    ..Friend::default()
                },
                track: Track {
                    id: String::new(),
                    title: i.title.clone(),
                    artist: i.subtitle.clone().unwrap_or_default(),
                    thumbnail: i.thumbnail.clone(),
                    duration_ms: 0,
                    queued_by: None,
                },
                sent: None,
                tint: tiles::tint_of(i, window, cx),
                mark: mark.map(str::to_owned),
                open: false,
                asking: false,
                w,
            };
            out.push(sample(&c, &page, cx));
        }
        Some(div().flex_none().flex().flex_col().gap(px(GAP)).children(out))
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
