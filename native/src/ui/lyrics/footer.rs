//! The lyrics footer (the bottom of `LyricsView.svelte`) and its source picker
//! (`LyricsSourcePicker.svelte`): who the lyrics are from, every provider's answer for this song
//! side by side, a timing nudge, a search by title, the Translation and Romanized switches, and the
//! display popover ([`Look`]). Its own view, so the lyrics redrawing every frame of a sweep never
//! rebuilds it, and its popovers never redraw the lyrics.

mod file;
mod rate;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    div, percentage, prelude::*, px, relative, Anchor, AnyElement, App, Context, Entity,
    FontWeight, SharedString, StyleRefinement, Transformation, Window,
};
use gpui_base::ElementExt as _;
use gpui_component::button::{ButtonCustomVariant, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::popover::Popover;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _};
use innertube::SongItem;
use limusic_core::lyrics::{self as core_lyrics, Lyrics, LyricsRequest, ProviderInfo};
use limusic_core::state::AppState;

pub(super) use file::lyric_file;

use super::{Look, Prefs};
use crate::i18n::{t, tf};
use crate::model::{NowLyrics, Playback, Queue, Translating};
use crate::theme;
use crate::ui::settings::{translate, Tab};
use crate::ui::widgets::{button, icon, icon_button};
use crate::ui::{engine, karaoke, motion, nav, toast};

/// One step of the timing nudge. A quarter second is under what anyone hears as early.
const STEP_MS: i64 = 250;
const MAX_OFFSET_MS: i64 = 15_000;
/// Below this width the Translation and Romanized pills keep only their icons, so the source has
/// room to be read: every switch and a long source name come to about 535 px.
const FOLD_PX: f32 = 560.;
/// Below this height the picker's rows scroll with its sources.
const SHORT_PX: f32 = 600.;

/// One provider's answer for this song.
#[derive(Clone)]
enum Answer {
    /// Not asked: switched off in Settings.
    Idle,
    Loading,
    Error,
    Done(Option<Arc<Lyrics>>),
}

/// What a set of lyrics turned out to be, the picker's pill (`lyricsKind`).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Words,
    Synced,
    Plain,
    Instrumental,
}

fn kind(l: &Lyrics) -> Kind {
    if l.instrumental {
        Kind::Instrumental
    } else if !l.synced {
        Kind::Plain
    } else if l.lines.iter().any(|l| l.words.as_ref().is_some_and(|w| !w.is_empty())) {
        Kind::Words
    } else {
        Kind::Synced
    }
}

/// "+0.25 s", "−1.50 s", "0.00 s" (`signDisplay: 'exceptZero'`).
// shortcut: a point for the decimal mark in every language; the app's own number formatting
// (PARITY "numbers grouped by the language") brings the comma where it belongs.
fn offset_label(ms: i64) -> String {
    let v = ms as f64 / 1000.;
    let n = if ms > 0 { format!("+{v:.2}") } else { format!("{v:.2}") };
    tf("lyrics.timing_value", &[("value", &n)])
}

fn clamp_offset(now: i64, by: i64) -> i64 {
    if by == 0 {
        0
    } else {
        (now + by).clamp(-MAX_OFFSET_MS, MAX_OFFSET_MS)
    }
}

pub struct Footer {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    lyrics: Entity<NowLyrics>,
    /// The source picker and the display popover.
    open: bool,
    size_open: bool,
    /// The offer to translate, on the Translation pill while that is switched off.
    offer_open: bool,
    /// The display popover's content, made as it opens so its sample line plays from the start.
    look: Option<Entity<Look>>,
    providers: Vec<ProviderInfo>,
    answers: HashMap<&'static str, Answer>,
    /// Which song and query `answers` belong to. A late answer for another one is dropped.
    answers_for: String,
    /// Bumped whenever `answers` starts over: an answer asked before it is dropped, even when
    /// the query has come back to the same key.
    answers_gen: u64,
    /// A title and artist typed by hand, in place of the song's own.
    query: Option<(String, String)>,
    search_open: bool,
    title: Entity<InputState>,
    artists: Entity<InputState>,
    /// The row being kept (`"auto"` for Automatic) while the engine stores the choice, and since
    /// when, for its loader.
    busy: Option<(&'static str, Instant)>,
    /// The song the picker was last drawn for: a new one closes it and forgets the search.
    shown_for: String,
    /// The timing nudge waiting to be saved: a later click or a pick makes it stale. Shared with
    /// the save's task, so the save still lands when the window closes to the tray meanwhile.
    nudge_gen: Arc<AtomicU64>,
    /// Karaoke's switch: singing is what the lyrics are open for (`KaraokeButton.svelte`).
    karaoke: Entity<karaoke::Switcher>,
    /// The votes and reports on a lyric of Limusic's.
    rate: rate::Rate,
    /// Whether the footer was last laid out narrower than `FOLD_PX`.
    narrow: std::rc::Rc<std::cell::Cell<bool>>,
    _subs: Vec<gpui::Subscription>,
}

impl Footer {
    pub(super) fn new(
        state: Arc<AppState>,
        playback: Entity<Playback>,
        lyrics: Entity<NowLyrics>,
        queue: Entity<Queue>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let karaoke = cx.new(|cx| karaoke::Switcher::new(playback.clone(), queue, cx));
        let title = cx.new(|cx| InputState::new(window, cx).placeholder(t("lyrics.search_title")));
        let artists =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("lyrics.search_artist")));
        let enter = |this: &mut Self,
                     _: &Entity<InputState>,
                     ev: &InputEvent,
                     _: &mut Window,
                     cx: &mut Context<Self>| {
            if let InputEvent::PressEnter { .. } = ev {
                this.search(cx);
            }
        };
        let (rate, rate_sub) = rate::Rate::new(window, cx);
        let subs = vec![
            rate_sub,
            cx.subscribe_in(&title, window, enter),
            cx.subscribe_in(&artists, window, enter),
            cx.observe(&playback, |this, pb, cx| {
                let id = pb.read(cx).now.as_ref().map(|n| n.video_id.clone()).unwrap_or_default();
                if id != this.shown_for {
                    this.shown_for = id;
                    this.open = false;
                    this.size_open = false;
                    this.offer_open = false;
                    this.query = None;
                    this.search_open = false;
                    this.answers_for.clear();
                    this.answers_gen += 1;
                    cx.notify();
                }
            }),
            cx.observe(&lyrics, |this, _, cx| {
                // Another source or revision on screen: its votes, not the old one's.
                if this.open {
                    this.ask_votes(cx);
                }
                cx.notify();
            }),
            cx.observe_global::<Prefs>(|_, cx| cx.notify()),
        ];
        let shown_for =
            playback.read(cx).now.as_ref().map(|n| n.video_id.clone()).unwrap_or_default();
        Footer {
            state,
            playback,
            lyrics,
            open: false,
            size_open: false,
            offer_open: false,
            look: None,
            providers: Vec::new(),
            answers: HashMap::new(),
            answers_for: String::new(),
            answers_gen: 0,
            query: None,
            search_open: false,
            title,
            artists,
            busy: None,
            shown_for,
            nudge_gen: Arc::default(),
            karaoke,
            rate,
            narrow: Default::default(),
            _subs: subs,
        }
    }

    fn song(&self, cx: &App) -> Option<SongItem> {
        self.playback.read(cx).now.clone()
    }

    /// The lyrics on screen: the playing song's, loaded.
    fn shown(&self, cx: &App) -> Option<Arc<Lyrics>> {
        let l = self.lyrics.read(cx);
        let now = self.playback.read(cx).now.as_ref()?;
        l.lyrics.clone().filter(|_| !l.loading && l.id == now.video_id)
    }

    /// What the providers are asked. A typed title is a different song as far as they know, so
    /// the album goes; the length stays, it is still the recording that is playing.
    fn request(&self, cx: &App) -> Option<LyricsRequest> {
        let mut r = NowLyrics::request(&self.song(cx)?);
        if let Some((title, artists)) = &self.query {
            r.title = title.clone();
            r.artists = artists.clone();
            r.album = None;
            r.searched = true;
        }
        Some(r)
    }

    /// Open or shut the picker. Opened on a song nothing was found for, every provider has
    /// already said no: the title search is the useful part, so it opens with it.
    pub(super) fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        self.rate.close_form();
        if open {
            self.refresh(cx);
            self.ask_votes(cx);
            if self.shown(cx).is_none() && self.query.is_none() {
                self.open_search(window, cx);
            }
        }
        cx.notify();
    }

    /// Ask every provider that is on, once per song and query. The one on screen already answered.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.providers = core_lyrics::providers(&self.state);
        let Some(req) = self.request(cx) else { return };
        let (title, artists) = self.query.clone().unwrap_or_default();
        let key = format!("{}\n{title}\n{artists}", req.video_id);
        if key == self.answers_for {
            return;
        }
        self.answers_for = key;
        self.answers_gen += 1;
        self.answers.clear();
        let shown = self.shown(cx).filter(|_| self.query.is_none());
        for p in self.providers.clone() {
            match &shown {
                Some(l) if l.provider == p.id => {
                    self.answers.insert(p.id, Answer::Done(Some(l.clone())));
                }
                _ if p.on => self.check(p.id, cx),
                _ => {
                    self.answers.insert(p.id, Answer::Idle);
                }
            }
        }
    }

    fn check(&mut self, id: &'static str, cx: &mut Context<Self>) {
        let Some(req) = self.request(cx) else { return };
        let gen = self.answers_gen;
        self.answers.insert(id, Answer::Loading);
        let st = self.state.clone();
        let job = limusic_core::rt::spawn(async move {
            core_lyrics::get_lyrics(&st, req, Some(id.to_owned())).await
        });
        cx.spawn(async move |this, cx| {
            let got = job.await.ok();
            let _ = this.update(cx, |this, cx| {
                if this.answers_gen != gen {
                    return;
                }
                let answer = match got {
                    Some(Ok(l)) => Answer::Done(l.map(Arc::new)),
                    _ => Answer::Error,
                };
                this.answers.insert(id, answer);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Keep a provider's lyrics for this song (`None`: back to Automatic). Shown before the engine
    /// has stored it: the answer already is those lyrics.
    fn choose(&mut self, id: Option<&'static str>, cx: &mut Context<Self>) {
        // One choice at a time: a slower earlier one would land over a later one.
        if self.busy.is_some() {
            return;
        }
        let Some(song) = self.song(cx) else { return };
        let hit = id.and_then(|id| match self.answers.get(id) {
            Some(Answer::Done(Some(l))) => Some(l.clone()),
            _ => None,
        });
        if id.is_some() && hit.is_none() {
            return;
        }
        // A nudge still waiting to be saved belongs to the lyrics being replaced.
        self.nudge_gen.fetch_add(1, Ordering::Relaxed);
        let video_id = song.video_id.clone();
        // What to put back if the choice cannot be stored.
        let before = self.shown(cx);
        if let Some(l) = &hit {
            let shown = Lyrics { pinned: true, offset_ms: 0, ..(**l).clone() };
            self.lyrics.update(cx, |n, cx| n.set(&video_id, Some(shown), cx));
        }
        self.busy = Some((id.unwrap_or("auto"), Instant::now()));
        // Automatic is the song's own details; a pick is fetched again with what found it.
        let req = if id.is_some() { self.request(cx) } else { Some(NowLyrics::request(&song)) };
        let Some(req) = req else { return };
        let st = self.state.clone();
        let source = id.map(str::to_owned);
        let job =
            limusic_core::rt::spawn(
                async move { core_lyrics::choose_source(&st, req, source).await },
            );
        cx.spawn(async move |this, cx| {
            let got = job.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match got {
                    Some(l) => this.lyrics.update(cx, |n, cx| n.set(&video_id, Some(l), cx)),
                    None if id.is_none() => {
                        this.lyrics.update(cx, |n, cx| n.set(&video_id, None, cx))
                    }
                    // The preview never got stored: back to what was there, so the row can be
                    // tried again.
                    None => {
                        let before = before.map(|l| (*l).clone());
                        this.lyrics.update(cx, |n, cx| n.set(&video_id, before, cx));
                        toast::error(cx, t("lyrics.choose_failed"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Nudge the timing (`by = 0` resets it), saved once the clicking stops. Not while a pick is
    /// being stored: that write would land after this one and put the timing back.
    fn nudge(&mut self, by: i64, cx: &mut Context<Self>) {
        let (Some(l), None) = (self.shown(cx), self.busy) else { return };
        let ms = clamp_offset(l.offset_ms, by);
        if ms == l.offset_ms {
            return;
        }
        let video_id = self.lyrics.read(cx).id.clone();
        let nudged = Lyrics { offset_ms: ms, pinned: true, ..(*l).clone() };
        self.lyrics.update(cx, |n, cx| n.set(&video_id, Some(nudged), cx));
        let gen = self.nudge_gen.fetch_add(1, Ordering::Relaxed) + 1;
        let (latest, state) = (self.nudge_gen.clone(), self.state.clone());
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            if latest.load(Ordering::Relaxed) == gen {
                engine(&state, move |st| {
                    Box::pin(async move { core_lyrics::set_offset(&st, &video_id, ms).await })
                });
            }
        })
        .detach();
    }

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(song) = self.song(cx) else { return };
        let (title, artists) =
            self.query.clone().unwrap_or_else(|| (song.title.clone(), song.artists.clone()));
        self.title.update(cx, |s, cx| {
            s.set_value(title, window, cx);
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        self.artists.update(cx, |s, cx| s.set_value(artists, window, cx));
        self.search_open = true;
        cx.notify();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let title = self.title.read(cx).value().trim().to_owned();
        if title.is_empty() {
            return;
        }
        let artists = self.artists.read(cx).value().trim().to_owned();
        self.query = Some((title, artists));
        self.search_open = false;
        self.refresh(cx);
        cx.notify();
    }

    fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.query = None;
        self.search_open = false;
        self.refresh(cx);
        cx.notify();
    }

    fn set_prefs(&self, change: impl FnOnce(&mut Prefs), cx: &mut App) {
        let mut p = *cx.global::<Prefs>();
        change(&mut p);
        p.save(&self.state.db);
        cx.set_global(p);
    }
}

/// Settings on the translation's rows.
pub(super) fn open_translation_settings(window: &mut Window, cx: &mut App) {
    // Out of this view's update: the dialog's rows read the lyrics.
    window.defer(cx, |window, cx| {
        let row = Some("settings.playback.translate".into());
        super::super::open_settings_on(Tab::Playback, row, window, cx);
    });
}

impl Footer {
    /// The Translation pill before anything was ever sent: it opens a card that says what would go
    /// where, and the button on it switches translating on.
    fn offer(&self, narrow: bool, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let open = self.offer_open;
        let weak = cx.entity().downgrade();
        let card = weak.clone();
        let trigger =
            pill("lyrics-translate", false, open, cx).tooltip(t("lyrics.translate")).child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(icon("TranslateIcon").size(px(14.)).text_color(muted))
                    .when(!narrow, |d| d.child(t("lyrics.translation"))),
            );
        Popover::new("lyrics-translate-offer")
            .anchor(Anchor::BottomRight)
            .offset(px(8.))
            .open(open)
            .on_open_change(move |open, _, cx| {
                let open = *open;
                let _ = weak.update(cx, |f, cx| {
                    f.offer_open = open;
                    cx.notify();
                });
            })
            .trigger(trigger)
            .p_0()
            .rounded(theme::radius_xl())
            .content(move |_, _, cx| {
                let db = &nav::state(cx).db;
                let to = translate::name(&core_lyrics::translate::target(db));
                let service = translate::service(db);
                let (on, settings) = (card.clone(), card.clone());
                let muted = cx.theme().muted_foreground;
                div()
                    .w(px(288.))
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tf("lyrics.translate_into", &[("language", &to)])),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tf("lyrics.translate_offer", &[("service", &service)])),
                    )
                    .child(
                        div()
                            .mt_1()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap_2()
                            .child(
                                button("lyrics-translate-settings")
                                    .ghost()
                                    .flex_none()
                                    .px_3()
                                    .label(t("lyrics.translate_settings"))
                                    .on_click(move |_, window, cx| {
                                        let _ = settings.update(cx, |f, cx| {
                                            f.offer_open = false;
                                            cx.notify();
                                        });
                                        open_translation_settings(window, cx);
                                    }),
                            )
                            .child(
                                button("lyrics-translate-on")
                                    .primary()
                                    .flex_none()
                                    .px_3()
                                    .label(t("lyrics.translate_on"))
                                    .on_click(move |_, _, cx| {
                                        let _ = on.update(cx, |f, cx| {
                                            f.offer_open = false;
                                            f.set_prefs(|p| p.translated = true, cx);
                                        });
                                        translate::switch(true, cx);
                                    }),
                            ),
                    )
            })
            .into_any_element()
    }
}

/// A footer pill (`rounded-full px-2 py-0.5`): muted, lit on hover and while its popover is open,
/// the primary when `on`.
fn pill(id: &'static str, on: bool, open: bool, cx: &App) -> gpui_component::button::Button {
    let theme = cx.theme();
    let fg = if on { theme.primary } else { theme.muted_foreground };
    let wash = theme.foreground.opacity(0.1);
    let variant = ButtonCustomVariant::new(cx)
        .color(theme.transparent)
        .foreground(fg)
        .hover(wash)
        .active(wash);
    button(id).custom(variant).when(open, |b| b.bg(wash)).h(px(20.)).px_2().flex_none().text_xs()
}

/// The `− value +` stepper both popovers use: a bordered pill, its ends dead when they would do
/// nothing.
pub(super) fn stepper(
    id: &'static str,
    value: String,
    lit: bool,
    less: (String, bool),
    more: (String, bool),
    on_step: impl Fn(isize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let on_step = std::rc::Rc::new(on_step);
    let end = |dir: isize, name: &'static str, (label, enabled): (String, bool)| {
        let on_step = on_step.clone();
        motion::hovered(motion::key(id, if dir < 0 { "less" } else { "more" }), move |h, _, cx| {
            let theme = cx.theme();
            let el = div()
                .id(motion::key(id, if dir < 0 { "less" } else { "more" }))
                .size_7()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.foreground.opacity(0.1 * h.t))
                .when(!enabled, |d| d.opacity(0.4))
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .on_click(move |_, window, cx| on_step(dir, window, cx))
                        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                })
                .child(icon(name).size(px(14.)).text_color(motion::mix(
                    theme.muted_foreground,
                    theme.foreground,
                    h.t,
                )));
            h.track(el).into_any_element()
        })
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .rounded(theme::radius_4xl())
        .border_1()
        .border_color(theme.border)
        .bg(theme.muted.opacity(0.4))
        .child(end(-1, "MinusSignIcon", less))
        .child(
            div()
                .w(px(56.))
                .text_center()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .when(lit, |d| d.text_color(theme.primary))
                .child(value),
        )
        .child(end(1, "PlusSignIcon", more))
}

/// A setting-like row in a popover: an icon, a title and a hint, and its control.
pub(super) fn setting_row(
    name: &'static str,
    title: String,
    hint: Option<String>,
    control: AnyElement,
    cx: &App,
) -> gpui::Div {
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_4()
        .py_3()
        .child(icon(name).size_4().flex_none().text_color(muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                .children(hint.map(|h| {
                    div().text_xs().line_height(relative(1.375)).text_color(muted).child(h)
                })),
        )
        .child(control)
}

/// A row of the picker that is no provider (Automatic, the listener's own file): a tile, a title
/// and what it stands for, ticked while it is what plays.
fn own_row(
    id: &'static str,
    name: &'static str,
    title: String,
    sub: String,
    chosen: bool,
    busy: Option<Instant>,
    on: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    motion::hovered(id, move |h, _, cx| {
        let still = motion::still(cx);
        let theme = cx.theme();
        let rest = if chosen { 0.5 } else { 0. };
        let el = div()
            .id(id)
            .w_full()
            .flex()
            .items_center()
            .gap_3()
            .rounded(theme::radius_xl())
            .px(px(10.))
            .py_2()
            .bg(theme.muted.opacity(rest + (0.6 - rest) * h.t))
            .cursor_pointer()
            .on_click(move |_, window, cx| on(window, cx))
            .child(
                div()
                    .size_8()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::radius_lg())
                    .bg(if chosen { theme.primary.opacity(0.12) } else { theme.muted })
                    .child(icon(name).size_4().text_color(if chosen {
                        theme.primary
                    } else {
                        theme.muted_foreground
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                    .child(
                        div().truncate().text_xs().text_color(theme.muted_foreground).child(sub),
                    ),
            )
            .map(|d| match busy {
                Some(at) => d.child(motion::loader(at, 16., theme.primary, still)),
                None if chosen => {
                    d.child(icon("Tick02Icon").size_4().flex_none().text_color(theme.primary))
                }
                None => d,
            });
        h.track(el).into_any_element()
    })
}

/// A quiet full-width row along the picker's bottom (search, a provider's site).
fn link_row(
    id: &'static str,
    name: &'static str,
    label: String,
    arrow: bool,
    on: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    motion::hovered(id, move |h, _, cx| {
        let theme = cx.theme();
        let el = div()
            .id(id)
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py(px(10.))
            .border_t_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.5 * h.t))
            .text_xs()
            .text_color(motion::mix(theme.muted_foreground, theme.foreground, h.t))
            .cursor_pointer()
            .on_click(move |_, window, cx| on(window, cx))
            .child(icon(name).size(px(14.)).text_color(motion::mix(
                theme.muted_foreground,
                theme.foreground,
                h.t,
            )))
            .child(div().min_w_0().truncate().child(label.clone()))
            .when(arrow, |d| {
                d.child(div().ml_auto().child(
                    icon("ArrowRight01Icon").size(px(14.)).text_color(motion::mix(
                        theme.muted_foreground,
                        theme.foreground,
                        h.t,
                    )),
                ))
            });
        h.track(el).into_any_element()
    })
}

impl Footer {
    /// The picker's popover (`Popover.Content` in LyricsSourcePicker.svelte).
    fn picker(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (fg, muted, primary, border) =
            (theme.foreground, theme.muted_foreground, theme.primary, theme.border);
        let lyrics = self.shown(cx);
        let pinned = lyrics.as_ref().is_some_and(|l| l.pinned);
        if self.busy.is_some() {
            window.request_animation_frame();
        }
        let still = motion::still(cx);
        let loader = move |side: f32, since: Instant| motion::loader(since, side, primary, still);
        let busy_on = |id: &str| self.busy.filter(|(b, _)| *b == id).map(|(_, at)| at);

        let header = div()
            .flex()
            .items_start()
            .gap_3()
            .px_4()
            .pt(px(14.))
            .pb_3()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_family(theme::heading())
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("lyrics.sources_title")),
                    )
                    .child(
                        div()
                            .mt_0p5()
                            .text_xs()
                            .line_height(relative(1.625))
                            .text_color(muted)
                            .child(t("lyrics.sources_hint")),
                    ),
            )
            .child(div().mr(px(-6.)).mt(px(-4.)).child(icon_button(
                "lyrics-settings",
                "Settings02Icon",
                16.,
                t("lyrics.open_settings"),
                muted,
                cx,
                |_, window, cx| crate::ui::open_settings(window, cx),
            )));

        let wash = theme.muted;
        let row_bg = move |h: f32, chosen: bool| {
            let rest = if chosen { 0.5 } else { 0. };
            wash.opacity(rest + (0.6 - rest) * h)
        };

        let mut list = div().p_1p5();
        if let Some((title, artists)) = &self.query {
            let q =
                if artists.is_empty() { title.clone() } else { format!("{title} · {artists}") };
            list = list.child(
                div()
                    .mx_1()
                    .mb_1p5()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(theme::radius_lg())
                    .bg(primary.opacity(0.08))
                    .px(px(10.))
                    .py_1p5()
                    .text_xs()
                    .child(icon("Search01Icon").size(px(14.)).flex_none().text_color(primary))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(tf("lyrics.search_results", &[("query", &q)])),
                    )
                    .child(
                        div()
                            .id("lyrics-search-reset")
                            .flex_none()
                            .cursor_pointer()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(primary)
                            .hover(|s| s.text_color(primary.opacity(0.8)))
                            .on_click(cx.listener(|this, _, _, cx| this.clear_search(cx)))
                            .child(t("lyrics.search_reset")),
                    ),
            );
        } else {
            let sub = match &lyrics {
                Some(l) if !pinned => tf("lyrics.automatic_showing", &[("source", &l.source)]),
                _ => t("lyrics.automatic_hint"),
            };
            let this = cx.entity().downgrade();
            let auto = own_row(
                "lyrics-auto",
                "MagicWand01Icon",
                t("lyrics.automatic"),
                sub,
                !pinned,
                busy_on("auto"),
                move |_, cx| {
                    if pinned {
                        let _ = this.update(cx, |f, cx| f.choose(None, cx));
                    }
                },
            );
            let from_file = lyrics.as_ref().filter(|l| l.provider == core_lyrics::FILE);
            let this = cx.entity().downgrade();
            let file = own_row(
                "lyrics-file",
                "FileImportIcon",
                t("lyrics.file"),
                from_file.map_or_else(|| t("lyrics.file_hint"), |l| l.source.clone()),
                from_file.is_some(),
                busy_on(core_lyrics::FILE),
                move |window, cx| {
                    let _ = this.update(cx, |f, cx| f.pick_file(window, cx));
                },
            );
            list = list
                .child(auto)
                .child(file)
                .child(div().mx(px(10.)).my_1p5().h_px().bg(border.opacity(0.7)));
        }

        for (ix, p) in self.providers.iter().enumerate() {
            let answer = self.answers.get(p.id).cloned().unwrap_or(Answer::Idle);
            let hit = match &answer {
                Answer::Done(l) => l.clone(),
                _ => None,
            };
            let showing = lyrics.as_ref().is_some_and(|l| l.provider == p.id);
            // A search's answer from the same provider is another lyric: it can still be kept.
            let chosen = showing && pinned && self.query.is_none();
            let dead = matches!(answer, Answer::Done(None));
            let via = hit
                .as_ref()
                .and_then(|l| l.via.clone())
                .or_else(|| lyrics.as_ref().filter(|_| showing).and_then(|l| l.via.clone()));
            let (id, name, on) = (p.id, p.name, p.on);
            let busy = busy_on(id);
            let this = cx.entity().downgrade();
            let key = ("lyrics-source", ix);
            list = list.child(motion::hovered(key, move |h, _, cx| {
                let theme = cx.theme();
                let ht = if dead { 0. } else { h.t };
                let (muted, primary) = (theme.muted_foreground, theme.primary);
                let small =
                    |s: String| div().flex_none().text_size(px(11.)).text_color(muted).child(s);
                let action = |what: &str| {
                    div()
                        .flex_none()
                        .flex()
                        .gap_1()
                        .text_size(px(11.))
                        .text_color(muted)
                        .child(format!("{} ·", t(what)))
                };
                let link = |label: &str| {
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(primary)
                        .when(h.t > 0.5, |d| d.underline())
                        .child(t(label))
                };
                let status = match &answer {
                    Answer::Loading => div()
                        .flex_none()
                        .w(px(56.))
                        .h_4()
                        .rounded(theme::radius_md())
                        .bg(theme.muted)
                        .into_any_element(),
                    Answer::Idle => {
                        action("lyrics.off").child(link("lyrics.check")).into_any_element()
                    }
                    Answer::Error => {
                        action("lyrics.unreachable").child(link("lyrics.retry")).into_any_element()
                    }
                    Answer::Done(Some(l)) => {
                        let k = kind(l);
                        let (bg, fg, label) = match k {
                            Kind::Words => (primary.opacity(0.12), primary, "lyrics.kind_words"),
                            Kind::Synced => (
                                theme.foreground.opacity(0.08),
                                theme.foreground.opacity(0.8),
                                "lyrics.kind_synced",
                            ),
                            Kind::Plain => (theme.muted, muted, "lyrics.kind_plain"),
                            Kind::Instrumental => (theme.muted, muted, "lyrics.instrumental"),
                        };
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_3()
                            .when(l.lines.iter().any(|l| l.translation.is_some()), |d| {
                                d.child(
                                    div()
                                        .id(("lyrics-translated", ix))
                                        .tooltip(|window, cx| {
                                            Tooltip::new(t("lyrics.translated")).build(window, cx)
                                        })
                                        .child(
                                            icon("TranslateIcon").size(px(14.)).text_color(muted),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .rounded(theme::radius_4xl())
                                    .px_2()
                                    .py_0p5()
                                    .bg(bg)
                                    .text_color(fg)
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t(label).to_uppercase()),
                            )
                            .into_any_element()
                    }
                    Answer::Done(None) => small(t("lyrics.not_found"))
                        .text_color(muted.opacity(0.7))
                        .into_any_element(),
                };
                // The dot is what is on screen, whether Automatic put it there or the user did.
                let ring = if showing {
                    primary
                } else if dead {
                    theme.border.opacity(0.6)
                } else {
                    muted.opacity(0.4 + 0.3 * ht)
                };
                let el = div()
                    .id(key)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded(theme::radius_xl())
                    .px(px(10.))
                    .py_2()
                    .bg(row_bg(ht, chosen))
                    .when(!dead, |d| d.cursor_pointer())
                    .when(!on && matches!(answer, Answer::Idle), |d| {
                        d.tooltip(|window, cx| Tooltip::new(t("lyrics.off_hint")).build(window, cx))
                    })
                    .on_click({
                        let answer = answer.clone();
                        move |_, _, cx| {
                            let _ = this.update(cx, |f, cx| match answer {
                                Answer::Idle | Answer::Error => f.check(id, cx),
                                Answer::Done(Some(_)) if !chosen => f.choose(Some(id), cx),
                                _ => {}
                            });
                        }
                    })
                    .child(
                        div()
                            .size_4()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_2()
                            .border_color(ring)
                            .when(showing, |d| {
                                d.child(div().size(px(6.)).rounded_full().bg(primary))
                            }),
                    )
                    // The name and "· via X" on one line, the via giving way first.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap_1p5()
                            .overflow_hidden()
                            .text_sm()
                            .when(dead || !on, |d| d.text_color(muted))
                            .when(showing, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(div().flex_none().child(name))
                            .children(via.clone().map(|v| {
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(muted)
                                    .child(format!("· {}", tf("lyrics.via", &[("source", &v)])))
                            })),
                    )
                    .children(busy.map(|at| loader(16., at)))
                    .child(status);
                h.track(el).into_any_element()
            }));
        }

        let timing = lyrics.as_ref().filter(|l| l.synced).map(|l| {
            let offset = l.offset_ms;
            let idle = self.busy.is_none();
            let this = cx.entity().downgrade();
            let reset = cx.entity().downgrade();
            let control = div()
                .flex()
                .items_center()
                .gap_3()
                .child(stepper(
                    "lyrics-timing",
                    offset_label(offset),
                    offset != 0,
                    (t("lyrics.timing_earlier"), idle && offset > -MAX_OFFSET_MS),
                    (t("lyrics.timing_later"), idle && offset < MAX_OFFSET_MS),
                    move |dir, _, cx| {
                        let _ = this.update(cx, |f, cx| f.nudge(dir as i64 * STEP_MS, cx));
                    },
                    cx,
                ))
                // Held in place when there is nothing to reset, so the stepper does not jump.
                .child(if offset != 0 {
                    icon_button(
                        "lyrics-timing-reset",
                        "ArrowTurnBackwardIcon",
                        14.,
                        t("lyrics.timing_reset"),
                        muted,
                        cx,
                        move |_, _, cx| {
                            let _ = reset.update(cx, |f, cx| f.nudge(0, cx));
                        },
                    )
                    .size_7()
                    .into_any_element()
                } else {
                    div().size_7().flex_none().into_any_element()
                })
                .into_any_element();
            setting_row(
                "Timer01Icon",
                t("lyrics.timing"),
                Some(t("lyrics.timing_hint")),
                control,
                cx,
            )
            .border_t_1()
            .border_color(border)
        });

        // Lrc.Red's terms ask for a link back wherever its lyrics show; Unison's votes are signed
        // with a Better Lyrics key, so they happen on its site (#342).
        let song_id = self.lyrics.read(cx).id.clone();
        let site = lyrics.as_ref().and_then(|l| match l.provider.as_str() {
            // A video id is already safe in a path.
            "unison" => Some((
                "lyrics-unison",
                "lyrics.unison_rate",
                format!("https://unison.betterlyrics.org/song/{song_id}"),
            )),
            "lrcred" => Some(("lyrics-lrcred", "lyrics.lrcred_view", "https://lrc.red".to_owned())),
            _ => None,
        });
        let site = site.map(|(id, label, url)| {
            link_row(id, "LinkSquare02Icon", t(label), false, move |_, cx: &mut App| {
                cx.open_url(&url)
            })
        });

        let search = if self.search_open {
            let ready = !self.title.read(cx).value().trim().is_empty();
            div()
                .flex()
                .flex_col()
                .gap_2()
                .px_4()
                .py_3()
                .border_t_1()
                .border_color(border)
                .child(
                    Input::new(&self.title).rounded(theme::radius_4xl()).min_h(px(32.)).text_sm(),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(Input::new(&self.artists).min_h(px(32.)).text_sm()),
                        )
                        .child(
                            button("lyrics-search-go")
                                .primary()
                                .px_3()
                                .flex_none()
                                .disabled(!ready)
                                .when(!ready, |b| b.cursor_default())
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            icon("Search01Icon")
                                                .size(px(14.))
                                                .text_color(theme.primary_foreground),
                                        )
                                        .child(t("lyrics.search_go")),
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.search(cx))),
                        ),
                )
                .into_any_element()
        } else {
            let this = cx.entity().downgrade();
            link_row(
                "lyrics-search-open",
                "Search01Icon",
                t("lyrics.search_open"),
                true,
                move |window, cx| {
                    let _ = this.update(cx, |f, cx| f.open_search(window, cx));
                },
            )
            .into_any_element()
        };

        let reporting = self.rate.form();
        // `max-h-[min(40rem, available)]`: the window can be shorter than the list.
        let max_h = (f32::from(window.viewport_size().height) - 120.).clamp(240., 640.);
        // The report form takes the room of the other rows, which are of no use to it.
        let rows = div()
            .flex_none()
            .children(timing.filter(|_| !reporting))
            .children(self.rate_rows(cx))
            .when(!reporting, |d| d.children(site).children(self.editor_row(cx)));
        // In a short window the rows would leave the sources no height: they scroll with them.
        let (scrolled, pinned_rows) = match max_h < SHORT_PX && !reporting {
            true => (Some(rows), None),
            false => (None, Some(rows)),
        };
        div()
            .w(px(352.))
            .max_h(px(max_h))
            .flex()
            .flex_col()
            .overflow_hidden()
            .text_color(fg)
            .child(header)
            .child(
                div()
                    .id("lyrics-sources")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list)
                    .children(scrolled),
            )
            .children(pinned_rows)
            .when(!reporting, |d| d.child(search))
            .into_any_element()
    }

    /// The way into the lyric editor: the one row here with a filled icon and a second line, so it
    /// does not pass for another setting. It knows about a draft of the song. Not for a local file,
    /// a broadcast, or while the bar controls another device.
    fn editor_row(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let song = crate::ui::editor::Song::playing(self.playback.read(cx))?;
        if self.state.showing_remote() {
            return None;
        }
        let theme = cx.theme().clone();
        let draft = crate::ui::editor::draft_of(&self.state, &song.video_id);
        let improving = self.shown(cx).is_some_and(|l| {
            l.lines.iter().any(|l| l.words.as_ref().is_some_and(|w| !w.is_empty()))
        });
        let (glyph, title, hint) = match &draft {
            Some(d) if d.ready => ("PencilEdit02Icon", t("lyrics.draft"), t("lyrics.draft_ready")),
            Some(d) => (
                "PencilEdit02Icon",
                t("lyrics.draft"),
                tf(
                    "lyrics.draft_hint",
                    &[("done", &d.done.to_string()), ("total", &d.total.to_string())],
                ),
            ),
            None if improving => {
                ("PencilEdit02Icon", t("lyrics.improve"), t("lyrics.improve_hint"))
            }
            None => ("Tap01Icon", t("lyrics.sync"), t("lyrics.sync_hint")),
        };
        Some(
            div()
                .id("lyrics-editor-row")
                .flex()
                .items_center()
                .gap_3()
                .px(px(14.))
                .py_3()
                .border_t_1()
                .border_color(theme.border)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_open(false, window, cx);
                    crate::ui::editor::open(song.clone(), cx);
                }))
                .child(
                    div()
                        .size(px(36.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.))
                        .bg(theme.primary)
                        .child(icon(glyph).size(px(18.)).text_color(theme.primary_foreground)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(theme.muted_foreground)
                                .child(hint),
                        ),
                )
                .child(icon("ArrowRight01Icon").size(px(14.)).text_color(theme.muted_foreground))
                .into_any_element(),
        )
    }
}

impl Render for Footer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, primary, border) = (theme.muted_foreground, theme.primary, theme.border);
        let prefs = *cx.global::<Prefs>();
        let lyrics = self.shown(cx);
        let offset = lyrics.as_ref().map_or(0, |l| l.offset_ms);
        let pinned = lyrics.as_ref().is_some_and(|l| l.pinned);
        // A community lyric is credited to the people who synced it; anything else to its source.
        // shortcut: names joined with commas, not the language's "A, B and C" list.
        let attribution = match &lyrics {
            None => t("lyrics.find"),
            Some(l) if !l.authors.is_empty() => {
                tf("lyrics.synced_by", &[("names", &l.authors.join(", "))])
            }
            // A file goes by its name alone: in the side panel "Lyrics from" would be all that shows.
            Some(l) if l.provider == core_lyrics::FILE => l.source.clone(),
            Some(l) if l.source.starts_with("Source:") => l.source.clone(),
            Some(l) => tf("lyrics.source", &[("source", &l.source)]),
        };
        let tip: Option<SharedString> = if pinned {
            Some(t("lyrics.chosen").into())
        } else if lyrics.as_ref().is_some_and(|l| !l.authors.is_empty()) {
            Some(attribution.clone().into())
        } else {
            None
        };
        let open = self.open;
        // The pill holds its width elsewhere; this one gives way, its name truncating.
        let trigger = pill("lyrics-source", false, open, cx)
            .flex_shrink(1.)
            .min_w_0()
            .ml(px(-8.))
            .pl_2()
            .pr_1p5()
            .when(open, |b| b.text_color(theme.foreground))
            .when_some(tip, |b, tip| b.tooltip(tip))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .when(lyrics.is_none(), |d| {
                        d.child(icon("Search01Icon").size(px(14.)).flex_none().text_color(muted))
                    })
                    .child(div().min_w_0().truncate().child(attribution))
                    .when(pinned, |d| {
                        d.child(icon("PinIcon").size_3().flex_none().text_color(primary))
                    })
                    .when(offset != 0, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(primary)
                                .child(offset_label(offset)),
                        )
                    })
                    .child(
                        icon("ArrowUp01Icon")
                            .size_3()
                            .flex_none()
                            .text_color(muted.opacity(0.6))
                            .with_transformation(Transformation::rotate(percentage(if open {
                                0.5
                            } else {
                                0.
                            }))),
                    ),
            );
        let weak = cx.entity().downgrade();
        let content = weak.clone();
        let picker = Popover::new("lyrics-picker")
            .anchor(Anchor::BottomLeft)
            .offset(px(8.))
            .open(open)
            .on_open_change(move |open, window, cx| {
                let _ = weak.update(cx, |f, cx| f.set_open(*open, window, cx));
            })
            .trigger(trigger)
            .trigger_style(StyleRefinement::default().flex().min_w_0())
            .p_0()
            .rounded(theme::radius_xl())
            .content(move |_, window, cx| {
                content
                    .update(cx, |f, cx| f.picker(window, cx))
                    .unwrap_or_else(|_| div().into_any_element())
            });

        // Each only on lyrics that have something for it, so neither sits there dead.
        let can = |f: fn(&core_lyrics::LyricLine) -> bool| {
            lyrics.as_ref().is_some_and(|l| l.lines.iter().any(f))
        };
        let narrow = self.narrow.get();
        let translating = self.lyrics.read(cx).translating;
        let translated = can(|l| l.translation.is_some());
        // Not switched on, and nothing to show: the pill asks first, since the lines go out.
        let offer = (translating == Translating::Off && !translated && lyrics.is_some())
            .then(|| self.offer(narrow, cx));
        let toggle = |id: &'static str, name: &'static str, label: &str, hint: &str, on: bool| {
            let hint = hint.to_owned();
            pill(id, on, false, cx).tooltip(t(&hint)).child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(icon(name).size(px(14.)).text_color(if on { primary } else { muted }))
                    .when(!narrow, |d| d.child(t(label))),
            )
        };
        let translate = match translating {
            _ if lyrics.is_none() => None,
            _ if offer.is_some() => offer,
            Translating::Unknown | Translating::Done if !translated => None,
            _ => {
                let working = translating == Translating::Working;
                let hint = match working {
                    true => "lyrics.translating",
                    false => "lyrics.translation_hint",
                };
                let el = toggle(
                    "lyrics-translate",
                    "TranslateIcon",
                    "lyrics.translation",
                    hint,
                    prefs.translated,
                )
                .when(working, |b| b.opacity(0.6))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_prefs(|p| p.translated = !p.translated, cx)
                }));
                Some(el.into_any_element())
            }
        };
        let romanize = can(|l| l.romanized.is_some()).then(|| {
            toggle(
                "lyrics-romanize",
                "CharacterPhoneticIcon",
                "lyrics.romanize",
                "lyrics.romanize_hint",
                prefs.romanized,
            )
            .on_click(
                cx.listener(|this, _, _, cx| this.set_prefs(|p| p.romanized = !p.romanized, cx)),
            )
        });
        // Nothing to show on an instrumental or a song with no lyrics at all. Lit while anything in
        // it is off its default.
        let changed = prefs != prefs.plain();
        let sizer = lyrics.as_ref().filter(|l| !l.instrumental).map(|_| {
            let size_open = self.size_open;
            let weak = cx.entity().downgrade();
            let content = weak.clone();
            Popover::new("lyrics-size")
                .anchor(Anchor::BottomRight)
                .offset(px(8.))
                .open(size_open)
                .on_open_change(move |open, window, cx| {
                    let _ = weak.update(cx, |f, cx| {
                        f.size_open = *open;
                        if *open {
                            let state = f.state.clone();
                            f.look = Some(cx.new(|cx| Look::new(state, true, window, cx)));
                        }
                        cx.notify();
                    });
                })
                .trigger(
                    pill("lyrics-size-btn", changed, size_open, cx)
                        .tooltip(t("lyrics.display"))
                        .child(icon("PaintBoardIcon").size(px(14.)).text_color(if changed {
                            primary
                        } else {
                            muted
                        })),
                )
                .p_0()
                .rounded(theme::radius_xl())
                .content(move |_, _, cx| {
                    let look = content.upgrade().and_then(|f| f.read(cx).look.clone());
                    div().children(look)
                })
        });

        let save = self.savable(cx).then(|| {
            pill("lyrics-save", false, false, cx)
                .tooltip(t("lyrics.save_lrc_hint"))
                .child(icon("Download04Icon").size(px(14.)).text_color(muted))
                .on_click(cx.listener(|this, _, _, cx| this.save_file(cx)))
        });

        div()
            .size_full()
            .flex()
            .items_center()
            .gap_1()
            .px_4()
            .pt_2()
            .pb_1p5()
            .border_t_1()
            .border_color(border.opacity(0.6))
            .text_xs()
            .text_color(muted)
            .child(div().flex().flex_1().min_w_0().child(picker))
            .on_prepaint({
                let (was, weak) = (self.narrow.clone(), cx.entity().downgrade());
                move |b, _, cx| {
                    let narrow = b.size.width < px(FOLD_PX);
                    if was.replace(narrow) != narrow {
                        // Mid-frame a notify schedules nothing; once the frame is done it does.
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        });
                    }
                }
            })
            .children(translate)
            .children(romanize)
            .child(self.karaoke.clone())
            .children(save)
            .children(sizer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nudges_stop_at_their_ends() {
        assert_eq!(clamp_offset(14_900, STEP_MS), MAX_OFFSET_MS);
        assert_eq!(clamp_offset(-14_900, -STEP_MS), -MAX_OFFSET_MS);
        assert_eq!(clamp_offset(1_000, 0), 0);
    }

    #[test]
    fn kinds_and_labels() {
        let mut l = Lyrics { synced: true, ..Default::default() };
        assert_eq!(kind(&l), Kind::Synced);
        l.synced = false;
        assert_eq!(kind(&l), Kind::Plain);
        l.instrumental = true;
        assert_eq!(kind(&l), Kind::Instrumental);
        assert!(offset_label(250).contains("+0.25"));
        assert!(offset_label(-1500).contains("-1.50"));
        assert!(offset_label(0).contains("0.00") && !offset_label(0).contains('+'));
    }
}
