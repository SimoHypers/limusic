//! Listening stats (`routes/stats/+page.svelte`, #396): how much, what and when, from the plays
//! this device has counted. One local query per visit, range switch or new song; the only network
//! is the top artists' photos, asked once per artist while the window lives.
//!
//! Rust counts (`limusic_core::stats`); this owns the calendar, the system's local one, as
//! `stats.ts` does for the web. Its functions are at the bottom, with `stats.check.ts`'s cases.

use std::borrow::Cow;
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Datelike as _, Local, Locale, Months, NaiveDate, NaiveTime, TimeZone as _, Utc};
use gpui::{
    canvas, div, img, list, point, prelude::*, px, relative, size, AnyElement, App, Bounds,
    Context, Div, ElementId, FontWeight, Hsla, ListAlignment, ListState, PathBuilder, Pixels,
    RenderImage, Rgba, Stateful, Subscription, Window,
};
use gpui_component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_component::tab::{Tab, TabBar};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Icon, WindowExt as _};
use innertube::{BrowseItem, SongItem};
use limusic_core::state::AppState;
use limusic_core::stats::Stats;
use limusic_core::takeout;

use super::detail::play_source;
use super::hover::{self, Draw};
use super::library::changed;
use super::nav::{self, fetch, Page};
use super::tracks::{self, Hi, RowOpts};
use super::widgets::{button, cover_for, cover_src, icon};
use super::{cards, motion, room, skeleton, toast};
use crate::i18n::{t, tf};
use crate::theme;

/// The header's artwork: `h-[28rem]`, the cover in its top `28rem - 4rem` (`bottom-16`).
const HERO_H: f32 = 448.;
const HERO_ART: f32 = 384.;
/// The activity chart's bars and the labels under them (`h-56` in all).
const PLOT_H: f32 = 200.;
const AXIS_H: f32 = 24.;
/// The heatmap's weekday column (`auto` on the web): room for the longest short name.
const DAY_W: f32 = 40.;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Range {
    Week,
    Month,
    Year,
    All,
}

const RANGES: [Range; 4] = [Range::Week, Range::Month, Range::Year, Range::All];

impl Range {
    fn label(self) -> &'static str {
        match self {
            Range::Week => "stats.ranges.week",
            Range::Month => "stats.ranges.month",
            Range::Year => "stats.ranges.year",
            Range::All => "stats.ranges.all",
        }
    }

    fn listened(self) -> &'static str {
        match self {
            Range::Week => "stats.listened.week",
            Range::Month => "stats.listened.month",
            Range::Year => "stats.listened.year",
            Range::All => "stats.listened.all",
        }
    }

    fn compared(self) -> &'static str {
        match self {
            Range::Week => "stats.compared.week",
            Range::Month => "stats.compared.month",
            Range::Year | Range::All => "stats.compared.year",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    /// Title, ranges, the total, the four tiles; the skeleton until the first answer.
    Head,
    /// Nothing counted yet.
    Empty,
    Activity,
    /// Top artists and top songs, side by side from `xl`.
    Tops,
    Albums,
    When,
    Foot,
}

pub struct StatsPage {
    state: Arc<AppState>,
    /// The range picked, and the one `stats` answers: the tabs move on the click, the numbers when
    /// the answer lands, and everything drawn from `stats` reads `shown`.
    range: Range,
    shown: Range,
    stats: Option<Stats>,
    /// How many of the plays on record came from a Google Takeout.
    imported: i64,
    /// Bumped by each ask, so only the newest answer lands.
    seq: u64,
    /// Bumped when an answer for another range lands: the chart rises from its baseline again.
    rise: u64,
    /// Artist photos by channel, asked once each while the window lives; `None` while asked or when
    /// the artist's page had none. Bound: the top eight of each range looked at, a URL each.
    photos: HashMap<String, Option<String>>,
    now: Option<String>,
    dates: Dates,
    rows: Vec<Row>,
    pub(super) list: ListState,
    hero: Option<(u64, Arc<RenderImage>)>,
    spent: Option<Arc<RenderImage>>,
    _subs: Vec<Subscription>,
}

impl StatsPage {
    pub(super) fn new(state: Arc<AppState>, cx: &mut Context<Self>) -> Self {
        let playback = cx.global::<nav::Ui>().playback.clone();
        // A song's time heard is settled when the next one starts: an open page counts again.
        let subs = vec![cx.observe(&playback, |this, pb, cx| {
            let now = pb.read(cx).now.as_ref().map(|s| s.video_id.clone());
            if now != this.now {
                this.now = now;
                if cx.global::<nav::Ui>().nav.read(cx).page == Page::Stats {
                    this.load(cx);
                }
                cx.notify();
            }
        })];
        let now = playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
        let lang = crate::i18n::current(state.db.get_setting("locale").as_deref());
        let mut me = StatsPage {
            state,
            range: Range::Month,
            shown: Range::Month,
            stats: None,
            imported: 0,
            seq: 0,
            rise: 0,
            photos: HashMap::new(),
            now,
            dates: Dates::new(lang),
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            hero: None,
            spent: None,
            _subs: subs,
        };
        me.layout();
        me
    }

    /// Counted again on every visit. The last numbers stay up meanwhile: a local query is quicker
    /// than a skeleton would be.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // Artists without a photo (none on their page, or the ask failed) are asked again once a
        // visit, as the Tauri page does; photos found stay.
        self.photos.retain(|_, src| src.is_some());
        self.load(cx);
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.seq += 1;
        let (seq, range, st) = (self.seq, self.range, self.state.clone());
        let since = range_start(range, Local::now().date_naive());
        let job = async move { (query(&st, since), st.db.listens_from(takeout::ORIGIN)) };
        fetch(cx, job, move |this, (stats, imported), cx| {
            if this.seq != seq {
                return;
            }
            if this.stats.is_none() || this.shown != range {
                this.rise += 1;
            }
            this.shown = range;
            this.stats = Some(stats);
            this.imported = imported;
            this.ask_photos(cx);
            this.layout();
            cx.notify();
        });
    }

    /// Artist photos only live on their pages (`artistPage` in the web UI).
    fn ask_photos(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.stats else { return };
        let ids: Vec<String> = s
            .top_artists
            .iter()
            .filter_map(|a| a.id.clone())
            .filter(|id| id.starts_with("UC") && !self.photos.contains_key(id))
            .collect();
        for id in ids {
            self.photos.insert(id.clone(), None);
            let (st, key) = (self.state.clone(), id.clone());
            let job = async move {
                let client = limusic_core::pages::metadata_client(&st).ok()?;
                let page = st.it.artist(client, &key).await.ok()?;
                page.avatar.or(page.thumbnail)
            };
            fetch(cx, job, move |this, src, cx| {
                if src.is_some() {
                    this.photos.insert(id, src);
                    cx.notify();
                }
            });
        }
    }

    fn layout(&mut self) {
        let mut rows = vec![Row::Head];
        if let Some(s) = &self.stats {
            if s.first_at.is_none() {
                rows.push(Row::Empty);
            } else {
                rows.push(Row::Activity);
                if s.plays > 0 {
                    rows.push(Row::Tops);
                    if !s.top_albums.is_empty() {
                        rows.push(Row::Albums);
                    }
                    rows.push(Row::When);
                }
                rows.push(Row::Foot);
            }
        }
        // The first answer replaces the lone header: a splice would keep the page where it was.
        if self.rows.len() <= 1 {
            self.list.reset(rows.len());
        } else {
            let (old, n) = changed(&self.rows, &rows);
            if !old.is_empty() || n > 0 {
                self.list.splice(old, n);
            }
            // The rows that stayed hold new numbers, and may be taller or shorter.
            self.list.remeasure_items(0..rows.len());
        }
        self.rows = rows;
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        fetch(cx, async move { st.db.clear_listens() }, |this, _, cx| {
            toast::success(cx, t("stats.cleared"));
            this.load(cx);
        });
    }

    /// What the Takeout dialog read, written down (`takeout.rs`). The page goes to all time, where
    /// years of it show.
    pub(super) fn import(&mut self, found: Arc<takeout::Import>, cx: &mut Context<Self>) {
        let (st, count) = (self.state.clone(), found.plays.len().to_string());
        let job = async move {
            let save = move || takeout::save(&st.db, &found);
            limusic_core::rt::spawn_blocking(save).await.unwrap_or(false)
        };
        fetch(cx, job, move |this, ok, cx| {
            match ok {
                true => toast::success(cx, tf("stats.import.done", &[("count", &count)])),
                false => toast::error(cx, t("stats.import.failed")),
            }
            this.range = Range::All;
            this.load(cx);
        });
    }

    pub(super) fn forget_import(&mut self, cx: &mut Context<Self>) {
        let st = self.state.clone();
        let job = async move { st.db.forget_listens_from(takeout::ORIGIN) };
        fetch(cx, job, |this, ok, cx| {
            match ok {
                true => toast::success(cx, t("stats.import.removed")),
                false => toast::error(cx, t("stats.import.failed")),
            }
            this.load(cx);
        });
    }

    fn import_button(&self, cx: &mut Context<Self>) -> Button {
        button("stats-import")
            .outline()
            .icon(Icon::new(Hi("FileImportIcon")))
            .label(t("stats.import.button"))
            .px_3()
            .on_click(cx.listener(|this, _, window, cx| {
                super::takeout::open(cx.entity().downgrade(), this.imported, window, cx);
            }))
    }

    fn ask_clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let danger = cx.theme().danger;
        window.open_alert_dialog(cx, move |alert, _, _| {
            let page = page.clone();
            alert
                .confirm()
                .icon(
                    div()
                        .p_2()
                        .rounded(theme::radius_lg())
                        .bg(danger.opacity(0.1))
                        .child(icon("Delete02Icon").size_6().text_color(danger)),
                )
                .title(t("stats.clear_title"))
                .description(t("stats.clear_desc"))
                .ok_text(t("stats.clear_confirm"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t("common.cancel"))
                .on_ok(move |_, _, cx| {
                    let _ = page.update(cx, |p, cx| p.clear(cx));
                    true
                })
        });
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let vw = f32::from(super::page_size(window).width);
        let Some(s) = &self.stats else {
            return self.head(None, vw, cx);
        };
        match self.rows.get(ix).copied().unwrap_or(Row::Foot) {
            Row::Head => self.head(Some(s), vw, cx),
            Row::Empty => empty(self.import_button(cx), cx),
            Row::Activity => {
                let rise = if motion::still(cx) {
                    1.
                } else {
                    let ms = Duration::from_millis(450);
                    motion::arrive("stats-rise", self.rise, ms, &motion::enter(cx), window, cx)
                };
                activity(s, self.shown, &self.dates, rise, cx)
            }
            Row::Tops => self.tops(s, vw, cx),
            Row::Albums => albums(s, super::detail::page_width(window, cx) - 48., cx),
            Row::When => when(&s.hours, &self.dates, vw, cx),
            Row::Foot => self.foot(cx),
        }
    }

    fn head(&self, s: Option<&Stats>, vw: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, primary, fg) = (theme.muted_foreground, theme.primary, theme.foreground);
        let lg = vw >= 1024.;
        let tabs = s.filter(|s| s.first_at.is_some()).map(|_| {
            TabBar::new("stats-ranges")
                .segmented()
                .selected_index(RANGES.iter().position(|r| *r == self.range).unwrap_or(1))
                .on_click(cx.listener(|this, ix: &usize, _, cx| {
                    this.range = RANGES[*ix];
                    this.load(cx);
                    cx.notify();
                }))
                .children(
                    RANGES.iter().map(|r| Tab::new().cursor_pointer().px_3().label(t(r.label()))),
                )
        });
        let top = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .font_family(theme::heading())
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .child(t("stats.title")),
            )
            .children(tabs);
        let col = div().w_full().px_6().pt_10().flex().flex_col().child(top);
        let Some(s) = s else {
            return col.child(skeleton::stats(if lg { 4 } else { 2 })).into_any_element();
        };
        let Some(first) = s.first_at else { return col.into_any_element() };

        let (big, small) = if vw >= 640. { (72., 36.) } else { (60., 30.) };
        let parts = big_duration(s.secs);
        let last = parts.len().saturating_sub(1);
        let total = div()
            .pt_6()
            .flex()
            .flex_wrap()
            .items_baseline()
            .font_family(theme::heading())
            .children(parts.into_iter().enumerate().map(|(i, (n, unit))| {
                div()
                    .flex()
                    .items_baseline()
                    .child(
                        div()
                            .text_size(px(big))
                            .line_height(relative(1.))
                            .font_weight(FontWeight::BOLD)
                            .child(n),
                    )
                    .child(
                        div()
                            .ml_1()
                            .when(i < last, |d| d.mr_4())
                            .text_size(px(small))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child(unit),
                    )
            }));
        let summary = match self.shown {
            Range::All => {
                let date = Local.timestamp_opt(first, 0).single().map(|d| d.date_naive());
                tf(
                    "stats.listened.all",
                    &[("date", &date.map(|d| self.dates.full(d)).unwrap_or_default())],
                )
            }
            r => t(r.listened()),
        };
        // Less listening isn't bad news, so a drop is quiet rather than red.
        let delta = change(s.secs, s.prev_secs).filter(|_| self.shown != Range::All).map(|d| {
            let (bg, ink, mark) = if d >= 0 {
                (primary.opacity(0.1), primary, "ArrowUpRight01Icon")
            } else {
                (fg.opacity(0.06), fg.opacity(0.7), "ArrowDownRight01Icon")
            };
            let pill = div()
                .flex()
                .items_center()
                .gap_0p5()
                .rounded(theme::radius_4xl())
                .px_2()
                .py_0p5()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .bg(bg)
                .text_color(ink)
                .child(icon(mark).size(px(14.)).text_color(ink))
                .child(signed(d));
            (pill, t(self.shown.compared()))
        });
        let line = div()
            .mt_3()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .gap_y_1()
            .text_sm()
            .text_color(muted)
            .child(summary)
            .when_some(delta, |d, (pill, vs)| d.child(pill).child(vs));

        let new_songs = (self.shown != Range::All && s.new_songs > 0)
            .then(|| tf("stats.new_songs", &[("count", &s.new_songs.to_string())]));
        let best = (s.best_streak > s.streak)
            .then(|| tf("stats.best_streak", &[("count", &s.best_streak.to_string())]));
        let tiles = div().pt_8().grid().grid_cols(if lg { 4 } else { 2 }).gap_3().children([
            tile("PlayCircleIcon", t("stats.plays"), s.plays.to_string(), None, cx),
            tile("MusicNote01Icon", t("common.songs"), s.songs.to_string(), new_songs, cx),
            tile("UserMultipleIcon", t("common.artists"), s.artists.to_string(), None, cx),
            tile("FireIcon", t("stats.streak"), s.streak.to_string(), best, cx),
        ]);
        // No Recap banner: the Recap is not ported (D96).
        col.child(total).child(line).child(tiles).into_any_element()
    }

    fn tops(&self, s: &Stats, vw: f32, cx: &mut Context<Self>) -> AnyElement {
        let artists = (!s.top_artists.is_empty()).then(|| {
            let top_secs = s.top_artists[0].secs;
            let faces: Vec<ArtistFace> = s
                .top_artists
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    let photo = a.id.as_ref().and_then(|id| self.photos.get(id).cloned().flatten());
                    let ratio = if top_secs > 0 { a.secs as f32 / top_secs as f32 } else { 0. };
                    ArtistFace {
                        rank: i + 1,
                        name: a.name.clone(),
                        id: a.id.clone(),
                        photo,
                        song_art: a.thumbnail.clone(),
                        heard: listened(a.secs),
                        plays: tf("library.play_count", &[("count", &a.plays.to_string())]),
                        share: (s.secs > 0).then(|| {
                            tf(
                                "stats.share",
                                &[("percent", &percent(a.secs as f64 / s.secs as f64))],
                            )
                        }),
                        ratio,
                    }
                })
                .collect();
            div()
                .child(cards::heading(t("stats.top_artists"), Some("UserStar01Icon"), None, cx))
                .children(faces.into_iter().map(|f| artist_surface(f, cx)))
        });
        // The rows carry our play count where an album page's carry YouTube's.
        let songs: Rc<Vec<SongItem>> = Rc::new(
            s.top_songs
                .iter()
                .map(|t| SongItem { play_count: Some(t.plays.to_string()), ..t.song.clone() })
                .collect(),
        );
        let opts = |song: &SongItem, i| RowOpts {
            index: Some(i),
            active: self.now.as_deref() == Some(song.video_id.as_str()),
            plays: true,
            wide: vw >= 1024.,
            ..Default::default()
        };
        let rows = songs.iter().enumerate().map(|(i, song)| {
            let all = songs.clone();
            tracks::track_row(
                ("stats-song", i),
                song,
                opts(song, i),
                tracks::From::List,
                cx,
                move |_, cx| {
                    play_source(
                        ((*all).clone(), None, t("stats.top_songs"), None),
                        Some(i),
                        false,
                        None,
                        cx,
                    )
                },
            )
        });
        let top_songs = div()
            .child(cards::heading(t("stats.top_songs"), Some("MusicNote01Icon"), None, cx))
            .children(rows);
        div()
            .w_full()
            .px_6()
            .pt_12()
            .flex()
            .gap_12()
            .map(|d| if vw >= 1280. { d.flex_row() } else { d.flex_col() })
            .children(artists.map(|a| div().flex_1().min_w_0().child(a)))
            .child(div().flex_1().min_w_0().child(top_songs))
            .into_any_element()
    }

    fn foot(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .w_full()
            .px_6()
            .pt_16()
            .pb_10()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(div().min_w_0().text_xs().text_color(muted).child(t(match self.imported {
                0 => "stats.on_device",
                _ => "stats.on_imported",
            })))
            .child(
                div().flex().flex_wrap().gap_2().child(self.import_button(cx)).child(
                    button("stats-clear")
                        .custom(super::widgets::danger(cx))
                        .icon(Icon::new(Hi("Delete02Icon")))
                        .label(t("stats.clear"))
                        .px_3()
                        .on_click(cx.listener(|this, _, window, cx| this.ask_clear(window, cx))),
                ),
            )
            .into_any_element()
    }

    /// The header's canvas for the cover, the theme and the page's width, baked when one of them
    /// changed and the cover has loaded (until then, the last one stays).
    fn hero_art(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let theme = cx.theme();
        let (bg, primary) = (theme.background.to_rgb(), theme.primary.to_rgb());
        // In steps: it is stretched over the page, and its blur hides the rest.
        let width = ((f32::from(super::page_size(window).width) - super::sidebar::width(window))
            / 128.)
            .round()
            .max(4.)
            * 128.;
        let art = self.stats.as_ref().and_then(|s| {
            s.top_songs
                .first()
                .and_then(|t| t.song.thumbnail.clone())
                .or_else(|| s.top_artists.first().and_then(|a| a.thumbnail.clone()))
        });
        let colours = [bg.r, bg.g, bg.b, primary.r, primary.g, primary.b].map(f32::to_bits);
        let key = motion::hash((&art, width as u32, colours));
        if self.hero.as_ref().is_none_or(|(k, _)| *k != key) {
            let song = SongItem { thumbnail: art, ..Default::default() };
            let cover = match song.thumbnail {
                Some(_) => motion::resolve(&cover_src(&song, 120), window, cx),
                None => Some(None),
            };
            if let Some(cover) = cover {
                let art = hero(cover.and_then(|c| room::rgba(&c)).as_ref(), bg, primary, width);
                if let Some((_, old)) = self.hero.replace((key, art)) {
                    if let Some(older) = self.spent.replace(old) {
                        let _ = window.drop_image(older);
                    }
                }
            }
        }
        self.hero.as_ref().map(|(_, a)| a.clone())
    }
}

impl Render for StatsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Hover copies follow their rows as the list scrolls (D85).
        super::hover::follow_list(&self.list);
        let art = self.hero_art(window, cx);
        let at_top = self.list.clone();
        // Behind the list, scrolled with it (Home's header does the same).
        let backdrop = canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                let top = b.origin.y + at_top.scroll_px_offset_for_scrollbar().y;
                let at = Bounds::new(point(b.origin.x, top), size(b.size.width, px(HERO_H)));
                let art = art.filter(|_| at.bottom() > b.origin.y);
                if let Some(art) = &art {
                    // Clipped to the hero too: `stretch` draws a texel past each edge, and below the
                    // hero that texel (and its atlas neighbour) showed as a line.
                    room::stretch(window, b.intersect(&at), at, art.clone());
                }
                hover::BACKDROP.set(art.map(|a| (a, at, at)).into_iter().collect());
            },
        )
        .absolute()
        .size_full();
        div().size_full().relative().child(backdrop).child(
            // Room under the last row for the player bar's card, which floats over the page (D72).
            list(self.list.clone(), cx.processor(|this, ix, window, cx| this.row(ix, window, cx)))
                .size_full()
                .pb(px(super::bar_h())),
        )
    }
}

/// The Tauri app's `listening_stats` command for `[since, now)`: the same engine calls, in the
/// same order.
pub(super) fn query(st: &AppState, since: i64) -> Stats {
    let now = Local::now().timestamp();
    let since = since.clamp(0, now);
    let raw = st.db.listening(since, now);
    let all_time = !matches!(raw.first_at, Some(first) if since > first);
    let mut stats = limusic_core::stats::shape(raw, all_time, limusic_core::stats::TOP_SONGS);
    for s in &mut stats.top_songs {
        s.song = limusic_core::pages::shed_queue_context(std::mem::take(&mut s.song));
    }
    stats
}

/// A number tile: its icon and label over the figure, a hint beside it.
fn tile(mark: &'static str, label: String, value: String, hint: Option<String>, cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, primary, fg) = (theme.muted_foreground, theme.primary, theme.foreground);
    div()
        .min_w_0()
        .rounded(theme::radius_2xl())
        .bg(fg.opacity(0.04))
        .p_4()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(icon(mark).size_4().text_color(primary.opacity(0.7)))
                .child(div().min_w_0().truncate().child(label)),
        )
        .child(
            div()
                .mt_1p5()
                .min_w_0()
                .flex()
                .items_baseline()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .font_family(theme::heading())
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .child(value),
                )
                .children(
                    hint.map(|h| div().min_w_0().truncate().text_xs().text_color(muted).child(h)),
                ),
        )
}

/// A label over a value, and a detail after it.
fn fact(label: String, value: String, detail: Option<String>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div().flex().flex_col().gap_0p5().child(div().text_xs().text_color(muted).child(label)).child(
        div().flex().text_sm().font_weight(FontWeight::SEMIBOLD).child(value).children(detail.map(
            |d| {
                div()
                    .ml_1()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(muted)
                    .child(format!("· {d}"))
            },
        )),
    )
}

fn facts() -> Div {
    div().mb_4().flex().flex_wrap().gap_x_10().gap_y_3()
}

/// Nothing counted yet: say what this page becomes, rather than a wall of zeros.
fn empty(import: Button, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, primary) = (theme.muted_foreground, theme.primary);
    div()
        .w_full()
        .px_6()
        .py_24()
        .flex()
        .flex_col()
        .items_center()
        .gap_3()
        .child(
            div()
                .size_16()
                .rounded(theme::radius_2xl())
                .bg(primary.opacity(0.1))
                .flex()
                .items_center()
                .justify_center()
                .child(icon("Chart02Icon").size_8().text_color(primary)),
        )
        .child(
            div()
                .font_family(theme::heading())
                .text_xl()
                .font_weight(FontWeight::BOLD)
                .child(t("stats.empty_title")),
        )
        .child(
            div().max_w(px(384.)).text_center().text_sm().text_color(muted).child(t("stats.empty")),
        )
        .child(import)
        .child(
            div()
                .max_w(px(384.))
                .text_center()
                .text_xs()
                .text_color(muted.opacity(0.7))
                .child(t("stats.on_device")),
        )
        .into_any_element()
}

/// Listening activity: the average and the busiest day in words, a bar per day (or month), the
/// busiest at full strength. The bars rise from the baseline when another range lands (`rise`).
fn activity(s: &Stats, range: Range, dates: &Dates, rise: f32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let (chart, monthly) = bars(&s.days, range, Local::now().date_naive());
    let average = if chart.is_empty() { 0 } else { s.secs / chart.len() as i64 };
    let peak = chart.iter().enumerate().fold(None, |top: Option<usize>, (i, b)| match top {
        Some(t) if chart[t].secs >= b.secs => Some(t),
        _ if b.secs > 0 => Some(i),
        top => top,
    });
    let mut row = facts().child(fact(
        t(if monthly { "stats.monthly_average" } else { "stats.daily_average" }),
        listened(average),
        None,
        cx,
    ));
    if let Some(p) = peak {
        let b = &chart[p];
        let when = if monthly { dates.month_long(b.date) } else { dates.day_weekday(b.date) };
        let label = t(if monthly { "stats.busiest_month" } else { "stats.busiest_day" });
        row = row.child(fact(label, when, Some(listened(b.secs)), cx));
    }

    let n = chart.len();
    let max = chart.iter().map(|b| b.secs).max().unwrap_or(0).max(1) as f32;
    let thin = n > 40;
    let r = px(if thin { 2. } else { 5. });
    let fill = if thin { 0.8 } else { 0.7 };
    let years =
        chart.first().zip(chart.last()).is_some_and(|(a, b)| a.date.year() != b.date.year());
    // A label every few bars, counted back from today so the newest is always named. A month
    // written whole with its year needs the room of two.
    let labels = match (monthly, years && whole_names(dates.loc)) {
        (true, true) => 6,
        (true, false) => 12,
        (false, _) => 7,
    };
    let step = n.div_ceil(labels).max(1);
    let plot = div().h(px(PLOT_H)).flex().children(chart.iter().enumerate().map(|(i, b)| {
        let strong = peak.is_none_or(|p| p == i);
        let (date, secs, dates) = (b.date, b.secs, *dates);
        let height = b.secs as f32 / max * rise;
        // The column at rest (`lit` 0) and lit, on the hover layer: a `.hover()` tint redrew the
        // whole page per column (6 ms a frame against 3).
        let column = move |lit: f32, cx: &App| {
            let theme = cx.theme();
            div()
                .size_full()
                .flex()
                .justify_center()
                .items_end()
                .bg(theme.foreground.opacity(0.05 * lit))
                .child(
                    div()
                        .w(relative(fill))
                        .h(relative(height))
                        .rounded_tl(r)
                        .rounded_tr(r)
                        .bg(if strong { theme.primary } else { theme.primary.opacity(0.55) }),
                )
        };
        let id = ElementId::from(("stats-bar", i));
        let draw: Draw = Rc::new(move |look, _, cx| {
            let base = (!hover::under()).then(|| cx.theme().background);
            div()
                .size_full()
                .when_some(base, |d, b| d.bg(b))
                .child(column(look.t, cx))
                .into_any_element()
        });
        let face = div().id(id.clone()).flex_1().h_full().child(column(0., cx)).tooltip(
            move |window, cx| {
                let label = if monthly { dates.month_long(date) } else { dates.day_long(date) };
                let primary = cx.theme().primary;
                Tooltip::element(move |_, _| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().font_weight(FontWeight::MEDIUM).child(label.clone()))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().size(px(10.)).rounded(px(2.)).bg(primary))
                                .child(div().font_weight(FontWeight::MEDIUM).child(listened(secs))),
                        )
                })
                .build(window, cx)
            },
        );
        hover::report(face, id, draw)
    }));
    let axis = div().h(px(AXIS_H)).flex().children(chart.iter().enumerate().map(|(i, b)| {
        let label = ((n - 1 - i) % step == 0).then(|| {
            if monthly {
                dates.month_short(b.date, years)
            } else if n <= 7 {
                dates.weekday(b.date.weekday().num_days_from_sunday(), false)
            } else {
                dates.day_short(b.date)
            }
        });
        div().flex_1().min_w_0().flex().justify_center().children(label.map(|l| {
            div().flex_none().pt_1p5().text_xs().text_color(muted).whitespace_nowrap().child(l)
        }))
    }));
    div()
        .w_full()
        .px_6()
        .pt_12()
        .child(cards::heading(t("stats.activity"), Some("Chart02Icon"), None, cx))
        .child(row)
        .child(plot)
        .child(axis)
        .when(s.plays == 0, |d| {
            d.child(div().mt_4().text_sm().text_color(muted).child(t("stats.nothing_in_range")))
        })
        .into_any_element()
}

/// What an artist's surface shows, owned, so the hover layer's copy can draw it too.
#[derive(Clone)]
struct ArtistFace {
    rank: usize,
    name: String,
    id: Option<String>,
    photo: Option<String>,
    song_art: Option<String>,
    heard: String,
    plays: String,
    share: Option<String>,
    /// Time heard against the top artist's, for the bar under the name.
    ratio: f32,
}

/// The top artist's card, or a row for the rest; one with a page opens it, and lights under the
/// pointer through the hover layer (D24).
fn artist_surface(f: ArtistFace, cx: &App) -> AnyElement {
    let id = ElementId::from(("stats-artist", f.rank));
    // The gap under the top card sits on the page's face only: the copy fills the face's bounds,
    // which leave a margin out, so drawn there too it landed 8 px low.
    let face = artist_face(&id, &f, 0., cx).when(f.rank == 2, |d| d.mt(px(8.)));
    let Some(page) = f.id.clone() else { return face.into_any_element() };
    let key = id.clone();
    let draw: Draw = Rc::new(move |look, _, cx| {
        // Opaque, over the page's background, unless the layer paints a canvas under it.
        let base = (!hover::under()).then(|| cx.theme().background);
        let r = if f.rank == 1 { theme::radius_2xl() } else { theme::radius_lg() };
        div()
            .w_full()
            .rounded(r)
            .when_some(base, |d, b| d.bg(b))
            .child(artist_face(&key, &f, look.t, cx))
            .into_any_element()
    });
    let face = face.cursor_pointer().on_click(move |_, _, cx| {
        // Files on disk have no channel behind them: a local artist opens as an album page.
        let to = if page.starts_with(limusic_core::local::ARTIST_PREFIX) {
            Page::Album(page.clone())
        } else {
            Page::Artist(page.clone())
        };
        nav::go(to, cx)
    });
    hover::report(face, id, draw).into_any_element()
}

fn artist_face(id: &ElementId, f: &ArtistFace, lit: f32, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (muted, primary, fg) = (theme.muted_foreground, theme.primary, theme.foreground);
    let face = div().id(id.clone()).w_full().flex().items_center();
    if f.rank == 1 {
        return face
            .gap_5()
            .rounded(theme::radius_2xl())
            .bg(fg.opacity(0.04 + 0.03 * lit))
            .p_4()
            .child(avatar(f, 112., cx))
            .child(
                div()
                    .min_w_0()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(primary)
                            .child("01"),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(theme::heading())
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .child(f.name.clone()),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_sm()
                            .text_color(muted)
                            .child(format!("{} · {}", f.heard, f.plays)),
                    )
                    .children(
                        f.share
                            .clone()
                            .map(|s| div().mt_0p5().text_sm().text_color(muted).child(s)),
                    ),
            );
    }
    face.gap_3()
        .rounded(theme::radius_lg())
        .bg(fg.opacity(0.05 * lit))
        .px_2()
        .py_2()
        .child(
            div()
                .w_5()
                .flex_none()
                .text_center()
                .text_xs()
                .text_color(muted)
                .child(format!("{:02}", f.rank)),
        )
        .child(avatar(f, 40., cx))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(f.name.clone()),
                )
                // Measured against #1, so the bars read as how close each one came.
                .child(div().mt_1p5().h_1().rounded_full().bg(fg.opacity(0.06)).child(
                    div().h_full().w(relative(f.ratio)).rounded_full().bg(primary.opacity(0.6)),
                )),
        )
        // A fixed width, so every bar's track ends at the same place whatever the time says.
        .child(
            div()
                .w_20()
                .flex_none()
                .text_right()
                .text_xs()
                .text_color(muted)
                .child(f.heard.clone()),
        )
}

/// Their photo, else the cover of their most-heard song, else a silhouette.
fn avatar(f: &ArtistFace, side: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let (bg, fg) = (theme.muted, theme.muted_foreground);
    let want = if side > 64. { 400 } else { 120 };
    let src = |url: &Option<String>| {
        cover_for(&SongItem { thumbnail: url.clone(), ..Default::default() }, want, side, side)
    };
    let silhouette = move || {
        div()
            .size(px(side))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("UserIcon").size(px(side / 3.)).text_color(fg.opacity(0.5)))
            .into_any_element()
    };
    let round = move |s| img(s).size(px(side)).rounded_full().object_fit(gpui::ObjectFit::Cover);
    let song = src(&f.song_art);
    let pic = match (src(&f.photo), song.clone()) {
        (Some(photo), Some(song)) => round(photo)
            .with_fallback(move || round(song.clone()).with_fallback(silhouette).into_any_element())
            .into_any_element(),
        (Some(one), None) | (None, Some(one)) => {
            round(one).with_fallback(silhouette).into_any_element()
        }
        (None, None) => silhouette(),
    };
    div()
        .size(px(side))
        .flex_none()
        .rounded_full()
        .bg(bg)
        .when(side > 64., |d| d.shadow_lg())
        .child(pic)
}

/// The top albums across `room`, the page's width less its padding.
fn albums(s: &Stats, room: f32, cx: &App) -> AnyElement {
    let items: Vec<BrowseItem> = s
        .top_albums
        .iter()
        .map(|al| {
            let heard = listened(al.secs);
            BrowseItem {
                kind: "album",
                id: al.id.clone(),
                title: al.title.clone(),
                subtitle: Some(if al.artist.is_empty() {
                    heard
                } else {
                    format!("{} · {heard}", al.artist)
                }),
                thumbnail: al.thumbnail.clone(),
                duration: None,
                album_id: None,
                artist_runs: Vec::new(),
                play_count: None,
                is_video: false,
                is_upload: false,
                explicit: false,
                avatar: None,
            }
        })
        .collect();
    // Six albums in whole rows, as the Tauri page's 2, 3 and 6 columns lay them: never 5 and 1.
    let fit = cards::columns(room);
    let cols = [6, 3, 2].into_iter().find(|&c| c <= fit).unwrap_or(1);
    div()
        .w_full()
        .px_6()
        .pt_12()
        .child(cards::heading(t("stats.top_albums"), Some("Vynil03Icon"), None, cx))
        .children(
            (0..items.len().div_ceil(cols))
                .map(|r| cards::grid_row("stats-album", &items, r, cols, room, cx)),
        )
        .into_any_element()
}

/// When you listen: the day in four parts beside the busiest weekday and hour over a week of hours.
fn when(hours: &[i64], dates: &Dates, vw: f32, cx: &App) -> AnyElement {
    let lg = vw >= 1024.;
    let busy = busiest(hours).map(|(day, hour)| {
        facts()
            .child(fact(t("stats.busiest_weekday"), dates.weekday(day, true), None, cx))
            .child(fact(t("stats.busiest_hour"), dates.hour(hour), None, cx))
    });
    div()
        .w_full()
        .px_6()
        .pt_12()
        .child(cards::heading(t("stats.when"), Some("Clock01Icon"), None, cx))
        .child(
            div()
                .flex()
                .gap_8()
                .map(|d| if lg { d.flex_row() } else { d.flex_col() })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .when(lg, |d| d.w(px(256.)).flex_none())
                        .child(dayparts_panel(hours, dates, cx)),
                )
                .child(
                    div().min_w_0().flex_1().children(busy).child(heatmap(hours, dates, vw, cx)),
                ),
        )
        .into_any_element()
}

/// Morning, afternoon, evening and night as a ring, the part with the most listening named in its
/// middle and what that makes you underneath (`ListeningDayparts.svelte`).
fn dayparts_panel(hours: &[i64], dates: &Dates, cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, primary, fg, bg) =
        (theme.muted_foreground, theme.primary, theme.foreground, theme.background);
    // The accent toward the text for morning, itself for afternoon, then sinking into the page.
    let colours = [
        motion::mix(fg, primary, 0.55),
        primary,
        motion::mix(bg, primary, 0.7),
        motion::mix(bg, primary, 0.45),
    ];
    let secs = dayparts(hours);
    let total: i64 = secs.iter().sum();
    let top = (0..4).fold(0, |a, b| if secs[b] > secs[a] { b } else { a });
    let share = |k: usize| percent(if total > 0 { secs[k] as f64 / total as f64 } else { 0. });
    let ring = canvas(|_, _, _| {}, move |b, _, window, _| paint_ring(b, &secs, &colours, window))
        .absolute()
        .top_0()
        .left_0()
        .size_full();
    let donut =
        div().relative().mx_auto().w_full().max_w(px(216.)).aspect_ratio(1.).child(ring).child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .font_family(theme::heading())
                        .text_3xl()
                        .font_weight(FontWeight::BOLD)
                        .child(share(top)),
                )
                .child(div().text_sm().text_color(muted).child(t(PARTS[top].label))),
        );
    let legend = div().mt_4().grid().grid_cols(2).gap_x_5().gap_y_2().children((0..4).map(|k| {
        let p = &PARTS[k];
        let (range, heard) =
            (format!("{} – {}", dates.hour(p.from), dates.hour(p.to)), listened(secs[k]));
        div()
            .id(("stats-part", k))
            .min_w_0()
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            // The ring has no pointer of its own: the legend says how long each part was.
            .tooltip(move |window, cx| Tooltip::new(format!("{range} · {heard}")).build(window, cx))
            .child(div().size(px(10.)).flex_none().rounded(px(3.)).bg(colours[k]))
            .child(div().min_w_0().truncate().text_color(muted).child(t(p.label)))
            .child(div().ml_auto().font_weight(FontWeight::MEDIUM).child(share(k)))
    }));
    let p = &PARTS[top];
    let persona = div()
        .mt_5()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(icon(p.icon).size_4().text_color(primary))
                .child(t(p.persona)),
        )
        .child(div().mt_1().text_xs().text_color(muted).child(tf(
            "stats.persona_hint",
            &[("from", &dates.hour(p.from)), ("to", &dates.hour(p.to))],
        )));
    div()
        .flex_1()
        .flex()
        .flex_col()
        .justify_center()
        .rounded(theme::radius_2xl())
        .bg(fg.opacity(0.04))
        .p_5()
        .child(donut)
        .child(legend)
        .child(persona)
}

/// The ring: each part's arc in the day's order clockwise from the top, a sliver apart, corners
/// rounded (`innerRadius 0.62`, `padAngle 0.02`, `cornerRadius 5`, `padding 6`).
fn paint_ring(b: Bounds<Pixels>, secs: &[i64; 4], colours: &[Hsla; 4], window: &mut Window) {
    let total: i64 = secs.iter().sum();
    if total <= 0 {
        return;
    }
    let side = f32::from(b.size.width.min(b.size.height));
    let (cx0, cy0) = (f32::from(b.center().x), f32::from(b.center().y));
    let ro = side / 2. - 6.;
    let ri = ro * 0.62;
    let at = |r: f32, a: f32| point(px(cx0 + r * a.sin()), px(cy0 - r * a.cos()));
    let parts = secs.iter().filter(|s| **s > 0).count();
    // The gap between parts is as wide at the inner edge as at the outer.
    let gap = if parts > 1 { 0.02 * ri.hypot(ro) } else { 0. };
    let mut a = 0f32;
    for (k, s) in secs.iter().enumerate() {
        if *s <= 0 {
            continue;
        }
        let span = *s as f32 / total as f32 * TAU;
        let (a0, a1) = (a, a + span);
        a = a1;
        let mut path = PathBuilder::fill();
        if span >= TAU - 1e-3 {
            // One part holds it all: a whole ring, as two halves of each edge.
            path.move_to(at(ro, 0.));
            path.arc_to(point(px(ro), px(ro)), px(0.), false, true, at(ro, TAU / 2.));
            path.arc_to(point(px(ro), px(ro)), px(0.), false, true, at(ro, 0.));
            path.move_to(at(ri, 0.));
            path.arc_to(point(px(ri), px(ri)), px(0.), false, false, at(ri, TAU / 2.));
            path.arc_to(point(px(ri), px(ri)), px(0.), false, false, at(ri, 0.));
        } else {
            let (o0, o1) = (a0 + gap / (2. * ro), a1 - gap / (2. * ro));
            let (i0, i1) = (a0 + gap / (2. * ri), a1 - gap / (2. * ri));
            if o1 <= o0 || i1 <= i0 {
                continue;
            }
            // Corners no bigger than a thin part allows.
            let c = 5f32.min((i1 - i0) * ri / 2.).min((ro - ri) / 2.);
            let large = o1 - o0 > TAU / 2.;
            path.move_to(at(ri + c, i0));
            path.line_to(at(ro - c, o0));
            path.curve_to(at(ro, o0 + c / ro), at(ro, o0));
            path.arc_to(point(px(ro), px(ro)), px(0.), large, true, at(ro, o1 - c / ro));
            path.curve_to(at(ro - c, o1), at(ro, o1));
            path.line_to(at(ri + c, i1));
            path.curve_to(at(ri, i1 - c / ri), at(ri, i1));
            path.arc_to(
                point(px(ri), px(ri)),
                px(0.),
                i1 - i0 > TAU / 2.,
                false,
                at(ri, i0 + c / ri),
            );
            path.curve_to(at(ri + c, i0), at(ri, i0));
            path.close();
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, colours[k]);
        }
    }
}

/// A week of hours, one cell per weekday and hour, shaded by how much was heard then; rows run
/// Monday to Sunday (`ListeningHours.svelte`). No hover style on the cells: 168 of them sit under
/// a sweeping pointer, so only their tooltip says the exact time and amount.
fn heatmap(hours: &[i64], dates: &Dates, vw: f32, cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, primary, fg) = (theme.muted_foreground, theme.primary, theme.foreground);
    let max = hours.iter().copied().max().unwrap_or(0).max(0);
    let xl = vw >= 1280.;
    let (gap, r) = (px(if xl { 6. } else { 4. }), px(if xl { 5. } else { 3. }));
    let shades = [
        fg.opacity(0.06),
        primary.opacity(0.25),
        primary.opacity(0.5),
        primary.opacity(0.75),
        primary,
    ];
    let day_w = px(if whole_names(dates.loc) { 56. } else { DAY_W });
    let label = |text: String| {
        div()
            .w(day_w)
            .flex_none()
            .pr_2()
            .text_xs()
            .text_color(muted)
            .whitespace_nowrap()
            .child(text)
    };
    let rows = [1u32, 2, 3, 4, 5, 6, 0].map(|d| {
        // A grid, not `flex_1` cells: a flex item's `aspect_ratio` reads its zero basis, 0 px tall.
        let cells =
            div().flex_1().min_w_0().grid().grid_cols(24).gap(gap).children((0..24u32).map(|h| {
                let secs = hours.get((d * 24 + h) as usize).copied().unwrap_or(0);
                let dates = *dates;
                let cell = div().aspect_ratio(1.).rounded(r).bg(shades[heat(secs, max)]);
                // An empty hour has nothing to say, and 168 tooltips cost 1.5 ms a scroll frame.
                if secs == 0 {
                    return cell.into_any_element();
                }
                cell.id(("stats-hour", (d * 24 + h) as usize))
                    .tooltip(move |window, cx| {
                        let tip = format!(
                            "{}, {} · {}",
                            dates.weekday(d, true),
                            dates.hour(h),
                            listened(secs)
                        );
                        Tooltip::new(tip).build(window, cx)
                    })
                    .into_any_element()
            }));
        div().flex().items_center().gap(gap).child(label(dates.weekday(d, false))).child(cells)
    });
    // Each label sits under six cells (and the five gaps between them), as `col-span-6` puts it.
    let clock = div().pt_1().flex().gap(gap).child(div().w(day_w).flex_none()).children(
        [0u32, 6, 12, 18].map(|h| {
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(muted)
                .whitespace_nowrap()
                .child(dates.hour(h))
        }),
    );
    let key = div()
        .mt_3()
        .flex()
        .items_center()
        .justify_end()
        .gap_1p5()
        .text_xs()
        .text_color(muted)
        .child(t("stats.less"))
        .children(shades.map(|c| div().size_3().rounded(px(3.)).bg(c)))
        .child(t("stats.more"));
    div().child(div().flex().flex_col().gap(gap).children(rows).child(clock)).child(key)
}

/// `HomeHero.svelte`'s canvas at this page's sizes (`HERO_H`, the cover in the top `HERO_ART` at
/// 60%), as one opaque picture over `bg` for a page `width` wide; with no cover, the primary as a
/// 20% wash from the top left. Stretched over the page; small, since nothing in it is sharp.
// shortcut: Home's `hero` with other constants. Fold the two into room.rs once the open rewrite of
// home.rs has landed.
fn hero(cover: Option<&image::RgbaImage>, bg: Rgba, primary: Rgba, width: f32) -> Arc<RenderImage> {
    const W: u32 = 192;
    const SIDE: u32 = 96;
    let h = ((W as f32 * HERO_H / width).round() as u32).clamp(24, 192);
    let n = SIDE as usize;
    // object-cover at 110%: the cover is drawn this many px across.
    let shown = 1.1 * width.max(HERO_ART);
    let art = cover.map(|c| {
        let small = image::imageops::resize(c, SIDE, SIDE, image::imageops::FilterType::Triangle);
        let mut px = room::floats(&small);
        room::blur(&mut px, n, (40. * n as f32 / shown).round().max(1.) as usize);
        px
    });
    let rgb = |c: Rgba| [c.r * 255., c.g * 255., c.b * 255.];
    let (back, prim) = (rgb(bg), rgb(primary));
    room::render(W, h, |i| {
        let x = ((i as u32 % W) as f32 + 0.5) / W as f32 * width;
        let y = ((i as u32 / W) as f32 + 0.5) / h as f32 * HERO_H;
        let mut c = back;
        if y < HERO_ART {
            match &art {
                Some(px) => {
                    let to = |d: f32, mid: f32| ((d - mid) / shown + 0.5) * n as f32 - 0.5;
                    let at = room::sample(px, n, to(x, width / 2.), to(y, HERO_ART / 2.));
                    room::over(&mut c, at, 0.6);
                }
                None => {
                    // radial-gradient(90% 75% at 10% 0%, primary 0%, transparent 70%), at 20%
                    let t = ((x - 0.1 * width) / (0.9 * width)).hypot(y / (0.75 * HERO_ART));
                    room::over(&mut c, prim, 0.2 * (1. - t / 0.7).max(0.));
                }
            }
        }
        // from-background/25 via-background/70 to-background to-85%
        let v = y / HERO_H;
        let down = if v < 0.5 { 0.25 + 0.9 * v } else { (0.7 + 0.3 * (v - 0.5) / 0.35).min(1.) };
        room::over(&mut c, back, down);
        // from-background/60 via-background/15 to-transparent, left to right
        let u = x / width;
        let left = if u < 0.5 { 0.6 - 0.9 * u } else { 0.3 * (1. - u) };
        room::over(&mut c, back, left);
        [c[0], c[1], c[2], 255.]
    })
}

// --- The calendar and the words (`stats.ts`) ---

/// The first day a range counts from: the last 7 or 30 days counting today, the last 12 months
/// counting this one; none for all time.
fn start_day(range: Range, today: NaiveDate) -> Option<NaiveDate> {
    match range {
        Range::Week => today.checked_sub_days(chrono::Days::new(6)),
        Range::Month => today.checked_sub_days(chrono::Days::new(29)),
        Range::Year => today.with_day(1)?.checked_sub_months(Months::new(11)),
        Range::All => None,
    }
}

/// Where a range starts, unix secs, local midnight; 0 for all time.
fn range_start(range: Range, today: NaiveDate) -> i64 {
    let Some(day) = start_day(range, today) else { return 0 };
    let midnight = day.and_time(NaiveTime::MIN);
    // A midnight a clock change skips (Havana, Beirut) starts the day an hour on, as
    // `new Date(y, m, d)` does: 0 would read as all time.
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .or_else(|| Local.from_local_datetime(&(midnight + chrono::Duration::hours(1))).earliest())
        .map_or_else(|| midnight.and_utc().timestamp(), |d| d.timestamp())
}

struct Bar {
    date: NaiveDate,
    secs: i64,
}

/// All time draws days until the history is about three months long, months after that.
const DAILY_UP_TO: i64 = 92;

/// One bar per day of the window, or per month for a year and a long all time, with nothing left
/// out: a day without a play is a bar of zero, not a gap. `days` is what the engine sent, only the
/// days that had something. Whether the bars are months comes with them.
fn bars(days: &[(String, i64)], range: Range, today: NaiveDate) -> (Vec<Bar>, bool) {
    let parse = |d: &str| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok();
    let first = start_day(range, today)
        .or_else(|| days.first().and_then(|(d, _)| parse(d)))
        .unwrap_or(today)
        .min(today);
    let monthly =
        range == Range::Year || (range == Range::All && (today - first).num_days() >= DAILY_UP_TO);
    let month = |d: NaiveDate| d.with_day(1).unwrap_or(d);
    let mut secs: HashMap<NaiveDate, i64> = HashMap::new();
    for (day, s) in days {
        if let Some(d) = parse(day) {
            *secs.entry(if monthly { month(d) } else { d }).or_default() += s;
        }
    }
    let mut out = Vec::new();
    let mut at = if monthly { month(first) } else { first };
    while at <= today {
        out.push(Bar { date: at, secs: secs.get(&at).copied().unwrap_or(0) });
        let next = if monthly { at.checked_add_months(Months::new(1)) } else { at.succ_opt() };
        let Some(next) = next else { break };
        at = next;
    }
    (out, monthly)
}

/// "4 hr 12 min", "35 min", "0 min": to the minute, in the window's language.
// shortcut: counts without grouping ("1234", not "1,234"), as the rest of the native app shows
// them; the web's Intl groups by language.
pub(super) fn listened(secs: i64) -> String {
    let mins = (secs as f64 / 60.).round() as i64;
    let (h, m) = (mins / 60, mins % 60);
    let hr = || tf("player.left_hours", &[("count", &h.to_string())]);
    let min = || tf("player.left_minutes", &[("count", &m.to_string())]);
    match (h, m) {
        (0, _) => min(),
        (_, 0) => hr(),
        _ => format!("{} {}", hr(), min()),
    }
}

/// The headline total as number and unit pairs, the numbers set large and the units small; past a
/// hundred hours only hours.
fn big_duration(secs: i64) -> Vec<(String, String)> {
    let mins = (secs as f64 / 60.).round() as i64;
    let (h, m) = (mins / 60, mins % 60);
    let unit = |key: &str| t(key).replace("{count}", "").trim().to_owned();
    let hr = (h.to_string(), unit("player.left_hours"));
    let min = (m.to_string(), unit("player.left_minutes"));
    if h >= 100 || (h > 0 && m == 0) {
        vec![hr]
    } else if h > 0 {
        vec![hr, min]
    } else {
        vec![min]
    }
}

/// Percent change against the window before; none with nothing before to compare.
fn change(secs: i64, prev: Option<i64>) -> Option<i64> {
    let prev = prev.filter(|p| *p != 0)?;
    Some(((secs - prev) as f64 / prev as f64 * 100.).round() as i64)
}

// shortcut: "42%" in every language; the web's Intl writes "42 %" in French and German.
fn percent(share: f64) -> String {
    format!("{}%", (share * 100.).round() as i64)
}

fn signed(delta: i64) -> String {
    if delta > 0 {
        format!("+{delta}%")
    } else {
        format!("{delta}%")
    }
}

/// The weekday (0 = Sunday) and the hour that hold the most listening, each summed on its own, so
/// one long Friday night doesn't decide both. None with nothing heard.
fn busiest(hours: &[i64]) -> Option<(u32, u32)> {
    let at = |d: usize, h: usize| hours.get(d * 24 + h).copied().unwrap_or(0);
    let days: Vec<i64> = (0..7).map(|d| (0..24).map(|h| at(d, h)).sum()).collect();
    let by_hour: Vec<i64> = (0..24).map(|h| (0..7).map(|d| at(d, h)).sum()).collect();
    // The first of equals, as `indexOf(Math.max(..))` picks.
    let top = |xs: &[i64]| (0..xs.len()).fold(0, |a, b| if xs[b] > xs[a] { b } else { a }) as u32;
    days.iter().any(|s| *s > 0).then(|| (top(&days), top(&by_hour)))
}

/// 0 for nothing, else 1-4 by the cell's share of the busiest one: the heatmap's five shades.
fn heat(secs: i64, max: i64) -> usize {
    if secs <= 0 || max <= 0 {
        0
    } else {
        ((secs as f64 / max as f64 * 4.).ceil() as usize).min(4)
    }
}

struct Part {
    label: &'static str,
    persona: &'static str,
    icon: &'static str,
    /// The local hour it starts at, and the next one's. Night runs past midnight.
    from: u32,
    to: u32,
}

const PARTS: [Part; 4] = [
    Part {
        label: "stats.dayparts.morning",
        persona: "stats.persona.morning",
        icon: "SunriseIcon",
        from: 5,
        to: 12,
    },
    Part {
        label: "stats.dayparts.afternoon",
        persona: "stats.persona.afternoon",
        icon: "Sun03Icon",
        from: 12,
        to: 17,
    },
    Part {
        label: "stats.dayparts.evening",
        persona: "stats.persona.evening",
        icon: "SunsetIcon",
        from: 17,
        to: 22,
    },
    Part {
        label: "stats.dayparts.night",
        persona: "stats.persona.night",
        icon: "Moon02Icon",
        from: 22,
        to: 5,
    },
];

/// The week's hours (`hours[day * 24 + hour]`) folded into seconds per part of the day.
fn dayparts(hours: &[i64]) -> [i64; 4] {
    let mut out = [0; 4];
    for (i, secs) in hours.iter().enumerate() {
        let h = (i % 24) as u32;
        let k = PARTS.iter().position(|p| p.from <= h && h < p.to).unwrap_or(3);
        out[k] += secs;
    }
    out
}

/// Day and month names in the window's language, from glibc's tables through chrono, laid out in
/// the order the language writes a date (the web asks Intl for both).
#[derive(Clone, Copy)]
pub(super) struct Dates {
    loc: Locale,
    order: Order,
    /// Hours as "3 PM": English only, as theater mode's clock decides it. Elsewhere "15:00".
    h12: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Order {
    /// Month first: "Nov 22".
    Md,
    /// Day first: "22 Nov".
    Dm,
    /// Day first with a point: "22. Nov" (German, Czech, Estonian).
    DotDm,
    /// Day first with "de": "22 de noviembre de 2026" (Spanish, Portuguese).
    De,
    /// Year first: "2026. november 22." (Hungarian).
    Ymd,
    /// "11月22日" (Japanese, Chinese).
    Cjk,
    /// "11월 22일".
    Ko,
}

impl Dates {
    /// A language missing from the table writes day first, which most do.
    pub(super) fn new(lang: &str) -> Self {
        let order = match lang {
            "en" => Order::Md,
            "de" | "cs" | "et" => Order::DotDm,
            "es" | "pt-PT" | "pt-BR" => Order::De,
            "hu" => Order::Ymd,
            "ja" | "zh-Hans" | "zh-Hant" => Order::Cjk,
            "ko" => Order::Ko,
            _ => Order::Dm,
        };
        Dates { loc: locale(lang), order, h12: lang == "en" }
    }

    /// `d` in the format for this language's order: `[Md, Dm, DotDm, De, Ymd, Cjk, Ko]`.
    fn fmt(&self, d: NaiveDate, f: [&str; 7]) -> String {
        render(d, f[self.order as usize], self.loc)
    }

    /// The day a song went into a playlist: "Aug 17, 2025" (Intl's `dateStyle: 'medium'`).
    pub(super) fn medium(&self, d: NaiveDate) -> String {
        let f = [
            "%b %-d, %Y",
            "%-d %b %Y",
            "%-d. %b %Y",
            "%-d %b %Y",
            "%Y. %b %-d.",
            "%Y年%-m月%-d日",
            "%Y. %-m. %-d.",
        ];
        self.fmt(d, f)
    }

    /// A chart label: "Nov 22".
    fn day_short(&self, d: NaiveDate) -> String {
        let f = ["%b %-d", "%-d %b", "%-d. %b", "%-d %b", "%b %-d.", "%-m月%-d日", "%-m월 %-d일"];
        self.fmt(d, f)
    }

    /// A bar's tooltip: "Sunday, November 22".
    fn day_long(&self, d: NaiveDate) -> String {
        self.fmt(
            d,
            [
                "%A, %B %-d",
                "%A %-d %B",
                "%A, %-d. %B",
                "%A, %-d de %B",
                "%B %-d., %A",
                "%-m月%-d日 %A",
                "%-m월 %-d일 %A",
            ],
        )
    }

    /// The busiest day: "Sun, Nov 22".
    fn day_weekday(&self, d: NaiveDate) -> String {
        self.fmt(
            d,
            [
                "%a, %b %-d",
                "%a %-d %b",
                "%a, %-d. %b",
                "%a, %-d %b",
                "%b %-d., %a",
                "%-m月%-d日 (%a)",
                "%-m월 %-d일 (%a)",
            ],
        )
    }

    /// "Listened since November 22, 2026".
    pub(super) fn full(&self, d: NaiveDate) -> String {
        self.fmt(
            d,
            [
                "%B %-d, %Y",
                "%-d %B %Y",
                "%-d. %B %Y",
                "%-d de %B de %Y",
                "%Y. %B %-d.",
                "%Y年%-m月%-d日",
                "%Y년 %-m월 %-d일",
            ],
        )
    }

    // shortcut: glibc's month names are the form a date takes (Russian "ноября"), so a month on its
    // own reads in that case too. Use pure-rust-locales' ALT_MON if a Slavic translator flags it.
    pub(super) fn month_long(&self, d: NaiveDate) -> String {
        let f = ["%B %Y", "%B %Y", "%B %Y", "%B de %Y", "%Y. %B", "%Y年%-m月", "%Y년 %-m월"];
        self.fmt(d, f)
    }

    fn month_short(&self, d: NaiveDate, year: bool) -> String {
        if year {
            self.fmt(d, ["%b %y", "%b %y", "%b %y", "%b %y", "%y. %b", "%y年%-m月", "%y년 %-m월"])
        } else {
            self.fmt(d, ["%b", "%b", "%b", "%b", "%b", "%-m月", "%-m월"])
        }
    }

    /// The weekday `d` falls on, in full: "Tuesday".
    pub(super) fn weekday_of(&self, d: NaiveDate) -> String {
        render(d, "%A", self.loc)
    }

    /// Weekday `d` (0 = Sunday), short or long.
    fn weekday(&self, d: u32, long: bool) -> String {
        // 4 January 2026 was a Sunday.
        let day = NaiveDate::from_ymd_opt(2026, 1, 4 + d.min(6)).unwrap_or_default();
        render(day, if long { "%A" } else { "%a" }, self.loc)
    }

    /// A unix second as a time of day on this machine's clock, as the language writes one:
    /// "6:40 PM", "18:40" (`toLocaleTimeString` with `timeStyle: 'short'`).
    pub(super) fn clock(&self, unix: i64) -> String {
        let Some(at) = Local.timestamp_opt(unix, 0).single() else { return String::new() };
        if self.h12 {
            let mut s = String::new();
            let _ = write!(s, "{}", at.format_localized("%-I:%M %p", self.loc));
            s
        } else {
            at.format("%H:%M").to_string()
        }
    }

    fn hour(&self, h: u32) -> String {
        if self.h12 {
            let at = NaiveDate::default().and_hms_opt(h % 24, 0, 0).unwrap_or_default();
            let mut s = String::new();
            let _ =
                write!(s, "{}", Utc.from_utc_datetime(&at).format_localized("%-I %p", self.loc));
            s
        } else {
            format!("{:02}:00", h % 24)
        }
    }
}

/// Whether a language writes its days and months whole where others shorten them. Arabic does:
/// glibc cuts its names to their first letters, which nobody writes.
fn whole_names(loc: Locale) -> bool {
    matches!(loc, Locale::ar_EG)
}

/// `d` in `f`, or the ISO date should chrono fail to write it. Runs of spaces close up: some of
/// glibc's short names are padded ("nov  ").
fn render(d: NaiveDate, f: &str, loc: Locale) -> String {
    let f = if whole_names(loc) {
        Cow::Owned(f.replace("%b", "%B").replace("%a", "%A"))
    } else {
        Cow::Borrowed(f)
    };
    let mut s = String::new();
    if write!(s, "{}", d.format_localized(&f, loc)).is_err() {
        s = d.format("%Y-%m-%d").to_string();
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The glibc locale for one of the app's languages (`i18n::CATALOGS`).
fn locale(lang: &str) -> Locale {
    let id = match lang {
        "es" => "es_ES",
        "fr" => "fr_FR",
        "tr" => "tr_TR",
        "pt-PT" => "pt_PT",
        "pt-BR" => "pt_BR",
        "id" => "id_ID",
        "ro" => "ro_RO",
        "ko" => "ko_KR",
        "ru" => "ru_RU",
        "uk" => "uk_UA",
        "zh-Hant" => "zh_TW",
        "pl" => "pl_PL",
        "de" => "de_DE",
        "it" => "it_IT",
        "ja" => "ja_JP",
        "vi" => "vi_VN",
        "zh-Hans" => "zh_CN",
        "ta" => "ta_IN",
        "hu" => "hu_HU",
        "ml" => "ml_IN",
        "cs" => "cs_CZ",
        "sq" => "sq_AL",
        "et" => "et_EE",
        "th" => "th_TH",
        "bg" => "bg_BG",
        "ar" => "ar_EG",
        _ => "en_US",
    };
    Locale::try_from(id).unwrap_or(Locale::en_US)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn days(v: &[(&str, i64)]) -> Vec<(String, i64)> {
        v.iter().map(|(d, s)| ((*d).to_owned(), *s)).collect()
    }

    #[test]
    fn ranges_start_where_stats_ts_starts_them() {
        let now = day(2026, 3, 3);
        assert_eq!(start_day(Range::Week, now), Some(day(2026, 2, 25)), "7 days count today");
        assert_eq!(start_day(Range::Month, now), Some(day(2026, 2, 2)), "30 days across February");
        assert_eq!(start_day(Range::Year, now), Some(day(2025, 4, 1)), "12 months from the 1st");
        assert_eq!(range_start(Range::All, now), 0);
        let at = Local.timestamp_opt(range_start(Range::Week, now), 0).unwrap();
        assert_eq!(
            (at.date_naive(), at.time()),
            (day(2026, 2, 25), NaiveTime::MIN),
            "from midnight"
        );
    }

    #[test]
    fn bars_fill_the_gaps_and_roll_days_into_months() {
        let now = day(2026, 3, 3);
        let (week, monthly) =
            bars(&days(&[("2026-02-26", 60), ("2026-03-03", 30)]), Range::Week, now);
        assert!(!monthly);
        assert_eq!(week.iter().map(|b| b.secs).collect::<Vec<_>>(), [0, 60, 0, 0, 0, 0, 30]);
        assert_eq!((week[0].date, week[6].date), (day(2026, 2, 25), now));

        let (year, monthly) = bars(
            &days(&[("2025-04-10", 5), ("2025-04-20", 5), ("2026-03-01", 7)]),
            Range::Year,
            now,
        );
        assert!(monthly && year.len() == 12, "twelve months");
        assert_eq!((year[0].date, year[0].secs, year[11].secs), (day(2025, 4, 1), 10, 7));

        assert_eq!(bars(&days(&[("2026-02-20", 1)]), Range::All, now).0.len(), 12, "short: days");
        let (long, monthly) = bars(&days(&[("2025-06-15", 1)]), Range::All, now);
        assert!(monthly && long[0].date == day(2025, 6, 1), "long: months");
        let (none, _) = bars(&[], Range::All, now);
        assert_eq!(none.iter().map(|b| b.date).collect::<Vec<_>>(), [now], "nothing yet: today");
    }

    #[test]
    fn durations_changes_and_the_busiest_hour() {
        crate::i18n::init(None);
        assert_eq!(listened(0), "0 min");
        assert_eq!(listened(4 * 3600 + 12 * 60), "4 hr 12 min");
        assert_eq!(listened(2 * 3600 + 10), "2 hr", "whole hours");
        let pair = |n: &str, u: &str| (n.to_owned(), u.to_owned());
        assert_eq!(big_duration(42 * 3600 + 17 * 60), [pair("42", "hr"), pair("17", "min")]);
        assert_eq!(big_duration(1234 * 3600 + 60), [pair("1234", "hr")], "past 100 hours");
        assert_eq!(big_duration(20), [pair("0", "min")]);

        assert_eq!((change(150, Some(100)), change(50, Some(100))), (Some(50), Some(-50)));
        assert_eq!((change(50, Some(0)), change(50, None)), (None, None));
        assert_eq!((signed(12), signed(-8), signed(0)), ("+12%".into(), "-8%".into(), "0%".into()));

        let mut hours = vec![0; 168];
        hours[5 * 24 + 23] = 500; // one long Friday night
        hours[2 * 24 + 9] = 300; // Tuesday and Wednesday mornings
        hours[3 * 24 + 9] = 300;
        assert_eq!(busiest(&hours), Some((5, 9)), "summed apart");
        assert_eq!(busiest(&[0; 168]), None);
        assert_eq!([0, 1, 25, 26, 100, 200].map(|s| heat(s, 100)), [0, 1, 1, 2, 4, 4]);

        let mut folded = vec![0; 168];
        folded[24 + 4] = 1; // Monday 4am: still the night before
        folded[24 + 5] = 2;
        folded[3 * 24 + 12] = 4;
        folded[6 * 24 + 21] = 8;
        folded[23] = 16;
        assert_eq!(dayparts(&folded), [2, 4, 8, 17]);
    }

    /// Every language the app speaks has its own glibc names, written in its own order.
    #[test]
    fn dates_read_in_every_language() {
        let d = day(2026, 11, 22);
        for (lang, _, _) in crate::i18n::locales() {
            let dates = Dates::new(lang);
            if lang != "en" {
                assert_ne!(dates.weekday(0, true), "Sunday", "{lang} has no names of its own");
            }
            for s in
                [dates.day_short(d), dates.day_long(d), dates.full(d), dates.month_short(d, true)]
            {
                assert!(!s.is_empty() && !s.contains('%'), "{lang}: {s}");
            }
        }
        let en = Dates::new("en");
        assert_eq!(en.order, Order::Md);
        assert_eq!(
            (en.day_short(d), en.day_long(d), en.full(d), en.hour(15)),
            (
                "Nov 22".into(),
                "Sunday, November 22".into(),
                "November 22, 2026".into(),
                "3 PM".into()
            )
        );
        let full = |lang| Dates::new(lang).full(d);
        assert_eq!(
            [full("de"), full("es"), full("ru"), full("hu"), full("ja")],
            [
                "22. November 2026",
                "22 de noviembre de 2026",
                "22 ноября 2026",
                "2026. november 22.",
                "2026年11月22日"
            ]
        );
        assert_eq!(Dates::new("de").hour(9), "09:00");
        let ar = Dates::new("ar");
        assert_eq!(ar.full(d), "22 نوفمبر 2026");
        assert_eq!(ar.medium(d), ar.full(d));
        assert_eq!(ar.month_short(d, false), "نوفمبر");
        assert_eq!(ar.weekday(0, false), "الأحد");
    }
}
