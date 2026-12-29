//! Review lyrics (`routes/review` in the web UI): what waits for a reviewer, oldest first, beside
//! the one open. Opening one plays the song from the start and tells the service this reviewer
//! has it (#712); a decision moves on to the next one nobody else holds. A submission that is
//! nearly right is fixed in the editor and approved from there, still its author's. The player
//! bar is the only transport. The rules are in `model.rs`, the drawing in `view.rs`.
//!
//! Better than the web's (D93):
//! - The queue and the open one share the page from the start: nothing jumps from a full-width
//!   table to a split when the first one opens, and before one is open the room says how much
//!   waits, of what kind, and how the keys work.
//! - The queue filters by kind (new, edits, reported), each with its count.
//! - Lines are numbered (#878), and an edit's Lines view marks what it changes in place: a bar and
//!   a word on each reworded, added or retimed line, the old wording under a reworded one, a
//!   removed line where it was. A row of Changes jumps to its line and plays from it.
//! - "Worth a look": a late first line with no break before it (#895), a long silence with no
//!   break, a word with no length, a line after the song's end. Each jumps to its line.
//! - A decision waits five seconds before it is sent, with Undo (and Ctrl+Z) meanwhile: a stray A
//!   no longer publishes a lyric to every listener.
//! - Reasons to reject combine: each preset adds or takes back its sentence.
//! - The keys show in each button's tooltip and on the empty room; the lit line follows the song
//!   and the words already sung, and stops following for a while once the reviewer scrolls.

mod model;
mod view;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    prelude::*, px, App, Context, Entity, Keystroke, ListAlignment, ListOffset, ListState,
    Subscription, Task, Window,
};
use gpui_component::input::{InputEvent, InputState};
use limusic_core::limusic::{self, Claim, QueueItem, Revision};
use limusic_core::lyrics::Lyrics;
use limusic_core::state::AppState;
use limusic_core::{romanize, rt};

use super::lyrics::{LyricsView, Prefs};
use super::nav::{self, Page, Ui};
use super::{editor, engine, toast, Models};
use crate::i18n::{t, tf};
use crate::model::NowLyrics;

/// Below this page width the queue and the open one take turns.
const SPLIT_FROM: f32 = 860.;
/// How long a decision can still be taken back.
const UNDO_FOR: Duration = Duration::from_secs(5);
/// The first page again, this often, while the page is in front.
const POLL: Duration = Duration::from_secs(10);
/// A reviewer who scrolled the lines is left alone this long before the list follows the song.
const HANDS_OFF: Duration = Duration::from_secs(4);
/// How long the page waits, back on screen, before holding crossfade again (`shown`).
const HOLD_AFTER: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Filter {
    All,
    New,
    Edit,
    Reported,
}

impl Filter {
    fn takes(self, kind: &str) -> bool {
        match self {
            Filter::All => true,
            Filter::New => kind == "new",
            Filter::Reported => kind == "reported",
            Filter::Edit => kind != "new" && kind != "reported",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum View {
    Lines,
    Player,
    Changes,
    Current,
}

/// What is live now, for an edit.
#[derive(Clone)]
enum Live {
    Loading,
    None,
    Some(Arc<Lyrics>),
}

/// One row of the lines list: a line of the lyric shown, or a line an edit removes, at the place
/// it left (an index into `changes`).
#[derive(Clone, Copy, PartialEq)]
enum Row {
    Line(usize),
    Gone(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Verdict {
    Approve,
    Reject,
}

/// A decision inside its undo window.
struct Pending {
    row: QueueItem,
    verdict: Verdict,
    reason: Option<String>,
    gen: u64,
}

thread_local! {
    /// A submission the editor approved with the reviewer's fixes: the page opens the next one
    /// when it shows again, instead of calling it decided by someone else.
    static FIXED: Cell<Option<i64>> = const { Cell::new(None) };
}

/// A refusal from the service, in words, and whether it means the submission is no longer there
/// to decide.
pub(super) fn refusal(code: &str) -> (String, bool) {
    (t(model::error_key(code)), model::is_gone(code))
}

pub(super) use model::{has_sentence, toggle_sentence};

/// The editor approved `revision` with fixes.
pub(super) fn fixed(revision: i64) {
    FIXED.set(Some(revision));
}

/// What the editor needs to fix a submission before approving it.
#[derive(Clone)]
pub(super) struct Fix {
    pub revision: i64,
    pub author: Option<String>,
    pub lines: Vec<limusic_core::lyrics::LyricLine>,
    pub singers: std::collections::BTreeMap<String, String>,
}

pub(super) struct ReviewPage {
    state: Arc<AppState>,
    models: Models,
    allowed: bool,
    /// An admin or a review lead: the team's button.
    lead: bool,
    /// The account the queue was loaded for: another one never sees it.
    viewer: Option<String>,
    items: Vec<QueueItem>,
    next: Option<i64>,
    loading: bool,
    load_error: Option<String>,
    filter: Filter,
    queue: ListState,
    /// The revisions `queue` has rows for, `None` for the one that loads more.
    listed: Vec<Option<i64>>,
    open: Option<QueueItem>,
    detail: Option<Arc<Revision>>,
    detail_error: Option<String>,
    current: Live,
    view: View,
    /// The submission as listeners would see it (romanized), and the live one.
    shown: Option<Arc<Lyrics>>,
    shown_current: Option<Arc<Lyrics>>,
    /// Each word's reading, under it in the Lines view: the editor's word track engine.
    readings: Vec<Vec<Option<String>>>,
    changes: Vec<model::Change>,
    renames: Vec<model::Renamed>,
    checks: Vec<model::Check>,
    rows: Vec<Row>,
    lines: ListState,
    player_lyrics: Entity<NowLyrics>,
    player: Option<Entity<LyricsView>>,
    /// Another reviewer who has the open one.
    taken: Option<Claim>,
    rejecting: bool,
    reason: Entity<InputState>,
    pending: Option<Pending>,
    pending_gen: u64,
    /// Verdicts on their way to the service.
    sending: usize,
    /// What the service said to the last decision that did not go through.
    notice: Option<String>,
    claim_wanted: Option<Option<i64>>,
    claim_sending: bool,
    wheeled: Rc<Cell<Option<Instant>>>,
    /// The lit line of the lines list and how many of its words have begun.
    lit: (Option<usize>, usize),
    /// Decisions made: a poll that left before one landed is dropped.
    decided: u64,
    polling: bool,
    /// Into the editor with the open one: it stays this reviewer's.
    fixing: bool,
    /// On screen: `leave` has something to do.
    on: bool,
    /// Crossfade held for the song under review (#694).
    holding: bool,
    _poll: Task<()>,
    _subs: Vec<Subscription>,
}

impl ReviewPage {
    pub(super) fn new(
        state: Arc<AppState>,
        models: &Models,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let reason = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("review.reason")).default_value("")
        });
        let player_lyrics = cx.new(|_| NowLyrics::default());
        let subs = vec![
            cx.subscribe_in(&reason, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    window.blur(cx);
                    this.decide(Verdict::Reject, window, cx);
                }
            }),
            cx.observe(&models.playback, |this, _, cx| this.playback_changed(cx)),
            crate::model::on_tick(&models.playback, cx, |this, cx| this.playback_changed(cx)),
            cx.observe_global::<Prefs>(|_, cx| cx.notify()),
            cx.on_release(|this, _| this.release()),
            // Back from another window: whatever changed meanwhile shows at once.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() && on_screen(cx) {
                    this.refresh(cx);
                }
            }),
        ];
        let poll = cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(POLL).await;
            let alive = this.update_in(cx, |this, window, cx| {
                if window.is_window_active() && on_screen(cx) {
                    this.refresh(cx);
                }
            });
            if alive.is_err() {
                break;
            }
        });
        let wheeled: Rc<Cell<Option<Instant>>> = Rc::default();
        let lines = ListState::new(0, ListAlignment::Top, px(600.));
        let w = wheeled.clone();
        lines.set_scroll_handler(move |_, _, _| w.set(Some(Instant::now())));
        let mut page = ReviewPage {
            state,
            models: Models {
                playback: models.playback.clone(),
                queue: models.queue.clone(),
                lyrics: models.lyrics.clone(),
                library: models.library.clone(),
            },
            allowed: true,
            lead: false,
            viewer: None,
            items: Vec::new(),
            next: None,
            loading: true,
            load_error: None,
            filter: Filter::All,
            queue: ListState::new(0, ListAlignment::Top, px(600.)),
            listed: Vec::new(),
            open: None,
            detail: None,
            detail_error: None,
            current: Live::None,
            view: View::Lines,
            shown: None,
            shown_current: None,
            readings: Vec::new(),
            changes: Vec::new(),
            renames: Vec::new(),
            checks: Vec::new(),
            rows: Vec::new(),
            lines,
            player_lyrics,
            player: None,
            taken: None,
            rejecting: false,
            reason,
            pending: None,
            pending_gen: 0,
            sending: 0,
            notice: None,
            claim_wanted: None,
            claim_sending: false,
            wheeled,
            lit: (None, 0),
            decided: 0,
            polling: false,
            fixing: false,
            on: true,
            holding: false,
            _poll: poll,
            _subs: subs,
        };
        page.start(cx);
        page
    }

    /// The page is on screen again (back from the editor, F5, the sidebar): the queue fresh, the
    /// open one claimed again, or after an approved fix the next one opened.
    pub(super) fn shown(&mut self, cx: &mut Context<Self>) {
        self.on = true;
        self.fixing = false;
        if let Some(rev) = FIXED.take() {
            let at = self.items.iter().position(|i| i.revision == rev);
            model::without(&mut self.items, rev);
            self.relist();
            self.decided += 1;
            if self.open.as_ref().is_some_and(|o| o.revision == rev) {
                self.open_after(at.unwrap_or(0), cx);
            }
        } else if let Some(id) = self.open.as_ref().map(|o| o.revision) {
            self.claim(Some(id), cx);
        }
        // The editor's release is still in flight when we come back from it: holding again at
        // once could land first and be undone by it.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOLD_AFTER).await;
            let _ = this.update(cx, |this, cx| this.sync_hold(cx));
        })
        .detach();
        if self.allowed && !self.loading {
            self.start(cx);
        }
        cx.notify();
    }

    /// The page is left for `to`: a decision in its undo window goes now, the claim lets go
    /// unless `to` is the editor fixing the open one, and crossfade is the listener's again.
    /// Called on every page change; a fix left for anywhere but the page lets its claim go too.
    pub(super) fn leave(&mut self, to: &Page, cx: &mut Context<Self>) {
        let keep = self.fixing
            && self.open.as_ref().is_some_and(|o| *to == Page::Editor(o.video_id.clone()));
        if !self.on {
            if self.fixing && !keep {
                self.fixing = false;
                self.claim(None, cx);
            }
            return;
        }
        self.on = false;
        self.send_pending(cx);
        if !keep {
            self.fixing = false;
            self.claim(None, cx);
        }
        // The editor holds crossfade itself.
        if std::mem::take(&mut self.holding) && !keep {
            engine(&self.state, |st| Box::pin(async move { st.set_crossfade_hold(false).await }));
        }
    }

    /// The page goes with its window (closed to the tray, a language change): what `leave` would
    /// send goes now, with nobody left to show the answer.
    fn release(&mut self) {
        let pending = self.pending.take();
        let claimed = self.on || self.fixing;
        let hold = self.holding;
        if pending.is_none() && !claimed && !hold {
            return;
        }
        let st = self.state.clone();
        rt::spawn(async move {
            if let Some(p) = pending {
                let verdict = if p.verdict == Verdict::Approve { "approve" } else { "reject" };
                let (rev, vid) = (p.row.revision, p.row.video_id);
                let _ =
                    limusic::review_verdict(&st, rev, &vid, verdict, p.reason, None, None).await;
            }
            if claimed {
                let _ = limusic::review_claim(&st, None).await;
            }
            if hold {
                st.set_crossfade_hold(false).await;
            }
        });
    }

    // --- The queue ----------------------------------------------------------------------------

    /// Who this is, then the queue. Also the retry and F5.
    pub(super) fn start(&mut self, cx: &mut Context<Self>) {
        if limusic::status(&self.state)["signed_in"] != true {
            self.items.clear();
            self.allowed = false;
            self.loading = false;
            cx.notify();
            return;
        }
        self.load_error = None;
        self.loading = self.items.is_empty();
        let st = self.state.clone();
        nav::fetch(cx, async move { limusic::me(&st).await }, |this, me, cx| {
            match me {
                // The service could not say who this is, which is not the same as not a reviewer.
                Err(e) => {
                    this.load_error = Some(t(model::error_key(&e)));
                    this.loading = false;
                }
                Ok(a) => {
                    let who = a.as_ref().and_then(|a| a.handle.clone());
                    if who != this.viewer {
                        this.items.clear();
                        this.close(cx);
                        this.viewer = who;
                    }
                    let a = a.filter(|a| !a.anonymous);
                    this.allowed = a.as_ref().is_some_and(|a| a.can_review);
                    this.lead = a.is_some_and(|a| matches!(a.role.as_str(), "admin" | "lead"));
                    if this.allowed && !this.items.is_empty() {
                        // Back from the editor: the pages already loaded stay.
                        this.refresh(cx);
                    } else if this.allowed {
                        this.load(false, cx);
                    } else {
                        this.loading = false;
                    }
                }
            }
            cx.notify();
        });
    }

    fn load(&mut self, more: bool, cx: &mut Context<Self>) {
        let (st, after) = (self.state.clone(), if more { self.next } else { None });
        nav::fetch(
            cx,
            async move { limusic::review_queue(&st, after).await },
            move |this, r, cx| {
                this.loading = false;
                match r {
                    Ok(q) => {
                        this.load_error = None;
                        if more {
                            for i in q.items {
                                if !this.items.iter().any(|x| x.revision == i.revision) {
                                    this.items.push(i);
                                }
                            }
                        } else {
                            this.items = q.items;
                        }
                        // A decision in its undo window stays out, as in `refresh`.
                        if let Some(p) = &this.pending {
                            model::without(&mut this.items, p.row.revision);
                        }
                        this.next = q.next;
                    }
                    Err(e) if e == "forbidden" => this.allowed = false,
                    Err(e) => this.load_error = Some(t(model::error_key(&e))),
                }
                this.relist();
                cx.notify();
            },
        );
    }

    /// The first page again, so another reviewer's claim or verdict, or a new submission, shows
    /// without leaving. Rows from later pages stay as they were.
    // shortcut: polling every 10 s while in front; a push channel from the service if the team
    // outgrows it.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.polling || self.loading || !self.allowed {
            return;
        }
        self.polling = true;
        let (before, was) = (self.decided, self.open.as_ref().map(|o| o.revision));
        let st = self.state.clone();
        nav::fetch(
            cx,
            async move { limusic::review_queue(&st, None).await },
            move |this, r, cx| {
                this.polling = false;
                // A decision made or settled meanwhile: this answer may still list its row.
                let Ok(q) = r else { return };
                if before != this.decided {
                    return;
                }
                let rest: Vec<QueueItem> = match q.next {
                    Some(n) => this.items.iter().filter(|i| i.revision > n).cloned().collect(),
                    None => Vec::new(),
                };
                let open = this.open.as_ref().map(|o| o.revision);
                let left = open.filter(|o| open == was && model::left_queue(&q, *o));
                let free = open
                    .and_then(|o| q.items.iter().find(|i| i.revision == o))
                    .map(|i| i.reviewing.is_none());
                let first = q.next;
                this.items = q.items;
                if rest.is_empty() {
                    this.next = first;
                }
                this.items.extend(rest);
                // A decision waiting in its undo window: its row stays out.
                if let Some(p) = &this.pending {
                    model::without(&mut this.items, p.row.revision);
                }
                this.relist();
                if let Some(id) = left {
                    this.gone(id, cx);
                } else if this.taken.is_some() && free == Some(true) {
                    // The open one was someone else's and they let go: it is this reviewer's now.
                    this.claim(open, cx);
                }
                cx.notify();
            },
        );
    }

    /// The rows the filter lets through, as places in `items`.
    fn visible(&self) -> Vec<usize> {
        (0..self.items.len()).filter(|&i| self.filter.takes(&self.items[i].kind)).collect()
    }

    /// The rows again, the list kept where it is scrolled.
    fn relist(&mut self) {
        let mut rows: Vec<Option<i64>> =
            self.visible().into_iter().map(|i| Some(self.items[i].revision)).collect();
        rows.extend(self.next.map(|_| None));
        model::relist(&self.queue, &self.listed, &rows);
        self.listed = rows;
    }

    fn set_filter(&mut self, f: Filter, cx: &mut Context<Self>) {
        self.filter = f;
        self.relist();
        self.queue.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(0.) });
        cx.notify();
    }

    /// Claims go one at a time and only the latest waits: arrowing through the queue must leave
    /// the last one held. Advisory: a failure (an older service) changes nothing.
    fn claim(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        self.claim_wanted = Some(id);
        if self.claim_sending {
            return;
        }
        self.send_claim(cx);
    }

    fn send_claim(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.claim_wanted.take() else {
            self.claim_sending = false;
            return;
        };
        self.claim_sending = true;
        let st = self.state.clone();
        nav::fetch(cx, async move { limusic::review_claim(&st, id).await }, move |this, r, cx| {
            if let (Ok(held), Some(id)) = (r, id) {
                if this.open.as_ref().is_some_and(|o| o.revision == id) {
                    this.taken = held.clone();
                }
                if let Some(i) = this.items.iter_mut().find(|i| i.revision == id) {
                    i.reviewing = held.map(|h| h.by);
                }
                cx.notify();
            }
            this.send_claim(cx);
        });
    }

    // --- One submission -----------------------------------------------------------------------

    fn open_item(&mut self, item: QueueItem, cx: &mut Context<Self>) {
        let id = item.revision;
        self.detail = None;
        self.detail_error = None;
        self.current = if item.kind == "edit" { Live::Loading } else { Live::None };
        if self.view != View::Player {
            self.view = View::Lines;
        }
        self.rejecting = false;
        self.notice = None;
        self.taken = None;
        self.shown = None;
        self.shown_current = None;
        self.readings.clear();
        self.changes.clear();
        self.renames.clear();
        self.checks.clear();
        self.wheeled.set(None);
        self.lit = (None, 0);
        self.play(&item, cx);
        self.open = Some(item.clone());
        self.rebuild_rows();
        self.claim(Some(id), cx);
        if item.kind == "edit" {
            let vid = item.video_id.clone();
            nav::fetch(cx, async move { limusic::live_lyrics(&vid).await }, move |this, l, cx| {
                if this.open.as_ref().is_some_and(|o| o.revision == id) {
                    this.current = l.map_or(Live::None, |l| Live::Some(Arc::new(l)));
                    this.prepare(cx);
                }
            });
        }
        let st = self.state.clone();
        nav::fetch(
            cx,
            async move { limusic::review_revision(&st, id).await },
            move |this, r, cx| {
                // Moved on, or a refresh found it gone while this was on its way.
                if this.open.as_ref().is_none_or(|o| o.revision != id)
                    || this.detail_error.is_some()
                {
                    return;
                }
                match r {
                    // The list was a few seconds old and another reviewer got there first.
                    Ok(r) if !model::reviewable(&item, &r.status) => this.gone(id, cx),
                    Ok(r) => {
                        this.detail = Some(Arc::new(r));
                        this.prepare(cx);
                    }
                    Err(e) if model::is_gone(&e) => this.gone(id, cx),
                    Err(e) => this.detail_error = Some(t(model::error_key(&e))),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    /// Once the submission (and for an edit, the live lyric) is here: the romanized lines and
    /// each word's reading, off the UI thread, then what it changes and what is worth a look.
    fn prepare(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.open.clone() else { return };
        let proposed = self.detail.as_ref().and_then(|d| d.lyrics.clone());
        let current = match &self.current {
            Live::Some(l) => Some((**l).clone()),
            _ => None,
        };
        if let (Some(p), Some(c)) = (&proposed, &current) {
            self.changes = model::diff(&c.lines, &p.lines);
            self.renames = model::renamed(&c.singers, &p.singers);
        }
        if let Some(p) = &proposed {
            let dur = open.duration.map(|d| (d * 1000.) as u64);
            self.checks = model::checks(&p.lines, dur);
        }
        // The raw lines until the romanization lands.
        self.shown = proposed.clone().map(Arc::new);
        self.shown_current = current.clone().map(Arc::new);
        self.rebuild_rows();
        self.update_player(cx);
        let id = open.revision;
        let job = rt::spawn_blocking(move || {
            let fill = |l: Option<Lyrics>| {
                l.map(|mut l| {
                    romanize::fill(&mut l);
                    Arc::new(l)
                })
            };
            let texts: Vec<Vec<String>> = proposed
                .as_ref()
                .map(|l| {
                    l.lines
                        .iter()
                        .map(|l| {
                            l.words.iter().flatten().map(|w| w.text.clone()).collect::<Vec<_>>()
                        })
                        .collect()
                })
                .unwrap_or_default();
            let proposed = fill(proposed);
            let given: Vec<Option<String>> =
                proposed.iter().flat_map(|l| &l.lines).map(|l| l.romanized.clone()).collect();
            (proposed, fill(current), romanize::word_readings(&texts, &given))
        });
        cx.spawn(async move |this, cx| {
            let Ok((p, c, readings)) = job.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.open.as_ref().is_none_or(|o| o.revision != id) {
                    return;
                }
                this.shown = p;
                this.shown_current = c;
                this.readings = readings;
                this.lines.remeasure();
                this.update_player(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The Player view's lyric follows what is shown.
    fn update_player(&mut self, cx: &mut Context<Self>) {
        let (id, l) = match (&self.open, self.view) {
            (Some(o), View::Current) => (o.video_id.clone(), self.shown_current.clone()),
            (Some(o), _) => (o.video_id.clone(), self.shown.clone()),
            (None, _) => (String::new(), None),
        };
        self.player_lyrics.update(cx, |p, cx| {
            p.id = id;
            p.lyrics = l;
            cx.notify();
        });
    }

    /// Decided by another reviewer, or replaced by its author: the row leaves, and if it is the
    /// open one it says so in place of the lyric. The song keeps playing.
    fn gone(&mut self, id: i64, cx: &mut Context<Self>) {
        model::without(&mut self.items, id);
        self.relist();
        if self.open.as_ref().is_some_and(|o| o.revision == id) {
            self.detail = None;
            self.rejecting = false;
            self.taken = None;
            self.detail_error = Some(t("review.err_gone"));
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open.take().is_some() {
            self.detail = None;
            self.detail_error = None;
            self.rejecting = false;
            self.claim(None, cx);
            self.sync_hold(cx);
        }
        cx.notify();
    }

    /// The next one nobody else has open, from `at` (a place in `items` once the decided row has
    /// left), else the one before it, else nothing.
    fn open_after(&mut self, at: usize, cx: &mut Context<Self>) {
        let free = |i: &&QueueItem| i.reviewing.is_none() && self.filter.takes(&i.kind);
        let next = self
            .items
            .iter()
            .skip(at)
            .find(free)
            .or_else(|| self.items.iter().take(at).filter(free).last());
        match next.cloned() {
            Some(n) => self.open_item(n, cx),
            None => self.close(cx),
        }
    }

    /// The song plays from the start, as a song radio: that is what fetches its cover and album.
    /// The player view is not opened; this page stays in front. From 0, not `None`: that is what
    /// keeps a music video from playing as the song it is of, which these lyrics are not for.
    fn play(&mut self, item: &QueueItem, cx: &mut Context<Self>) {
        if self.on(item, cx) {
            self.seek(0., cx);
            return;
        }
        let (id, title) = (item.video_id.clone(), item.title.clone());
        nav::try_run(cx, move |st| async move {
            st.start_radio("song", &id, Some(title), Some(0.)).await.map(|_| None)
        });
    }

    fn on(&self, item: &QueueItem, cx: &App) -> bool {
        self.models.playback.read(cx).now.as_ref().is_some_and(|n| n.video_id == item.video_id)
    }

    fn on_song(&self, cx: &App) -> bool {
        self.open.as_ref().is_some_and(|o| self.on(o, cx))
    }

    fn seek(&mut self, secs: f64, cx: &mut Context<Self>) {
        self.models.playback.update(cx, |p, cx| {
            p.position = secs;
            p.position_at = Instant::now();
            cx.notify();
        });
        engine(&self.state, move |st| {
            Box::pin(async move {
                let _ = st.user_seek(secs).await;
            })
        });
    }

    /// Play from a line of the lyric shown: seek on the song, or start it.
    fn play_line(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(open) = self.open.clone() else { return };
        let at = self.lyric().and_then(|l| l.lines.get(i)).and_then(|l| l.time_ms);
        match at {
            Some(ms) if self.on_song(cx) => self.seek(ms as f64 / 1000., cx),
            _ => self.play(&open, cx),
        }
        self.wheeled.set(None);
    }

    /// Lines view on line `i`, scrolled to it and playing from it (a change, a check).
    fn go_to_line(&mut self, i: usize, cx: &mut Context<Self>) {
        self.set_view(View::Lines, cx);
        if let Some(r) = self.rows.iter().position(|r| *r == Row::Line(i)) {
            self.lines
                .scroll_to(ListOffset { item_ix: r.saturating_sub(2), offset_in_item: px(0.) });
        }
        self.play_line(i, cx);
        cx.notify();
    }

    fn set_view(&mut self, v: View, cx: &mut Context<Self>) {
        if self.view == v {
            return;
        }
        self.view = v;
        self.rebuild_rows();
        self.update_player(cx);
        self.lit = (None, 0);
        self.playback_changed(cx);
        cx.notify();
    }

    /// The lyric the lines list shows.
    fn lyric(&self) -> Option<&Arc<Lyrics>> {
        if self.view == View::Current {
            self.shown_current.as_ref()
        } else {
            self.shown.as_ref()
        }
    }

    fn rebuild_rows(&mut self) {
        let n = self.lyric().map_or(0, |l| l.lines.len());
        let mut rows: Vec<Row> = Vec::with_capacity(n);
        let edit = self.view == View::Lines && !self.changes.is_empty();
        for i in 0..=n {
            if edit {
                rows.extend(
                    self.changes
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| c.at == i && c.kind == model::Kind::Removed)
                        .map(|(k, _)| Row::Gone(k)),
                );
            }
            if i < n {
                rows.push(Row::Line(i));
            }
        }
        self.rows = rows;
        self.lines.reset(self.rows.len());
    }

    /// The lit line and the words begun follow the song; the list follows the lit line unless
    /// the reviewer scrolled it a moment ago. Crossfade is held while the song under review plays.
    fn playback_changed(&mut self, cx: &mut Context<Self>) {
        self.sync_hold(cx);
        let lit = if self.on_song(cx) && matches!(self.view, View::Lines | View::Current) {
            let ms = self.models.playback.read(cx).song_secs() * 1000.;
            self.lyric().map_or((None, 0), |l| {
                let at = l.lines.iter().rposition(|x| x.time_ms.is_some_and(|t| t as f64 <= ms));
                let begun = at
                    .and_then(|i| l.lines[i].words.as_ref())
                    .map_or(0, |w| w.iter().filter(|w| w.start_ms as f64 <= ms).count());
                (at, begun)
            })
        } else {
            (None, 0)
        };
        if lit == self.lit {
            return;
        }
        let moved = lit.0 != self.lit.0;
        self.lit = lit;
        if let (true, Some(i)) = (moved, lit.0) {
            let held = self.wheeled.get().is_some_and(|w| w.elapsed() < HANDS_OFF);
            if let Some(r) = self.rows.iter().position(|r| *r == Row::Line(i)).filter(|_| !held) {
                let out = self.lines.item_is_above_viewport(r) == Some(true)
                    || self.lines.item_is_below_viewport(r + 1) != Some(false);
                if out {
                    self.lines.scroll_to(ListOffset {
                        item_ix: r.saturating_sub(2),
                        offset_in_item: px(0.),
                    });
                }
            }
        }
        cx.notify();
    }

    /// A click on a late line seeks into the crossfade window, which fades to the next song
    /// (#694): held while the song under review plays on this page.
    fn sync_hold(&mut self, cx: &mut Context<Self>) {
        let want = on_screen(cx) && self.on_song(cx);
        if want == self.holding {
            return;
        }
        self.holding = want;
        engine(&self.state, move |st| Box::pin(async move { st.set_crossfade_hold(want).await }));
    }

    // --- Deciding -----------------------------------------------------------------------------

    fn can_decide(&self) -> bool {
        self.open.is_some() && self.detail.is_some() && self.detail_error.is_none()
    }

    /// The row leaves at once and the next one opens; the verdict waits out its undo window,
    /// then goes. If the service refuses, the row comes back with the reason.
    fn decide(&mut self, verdict: Verdict, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_decide() {
            return;
        }
        let Some(row) = self.open.clone() else { return };
        let reason = (verdict == Verdict::Reject)
            .then(|| self.reason.read(cx).value().trim().to_string())
            .filter(|r| !r.is_empty());
        // One window at a time: an earlier decision still waiting goes now.
        self.send_pending(cx);
        let at = self.items.iter().position(|i| i.revision == row.revision).unwrap_or(0);
        model::without(&mut self.items, row.revision);
        self.relist();
        self.decided += 1;
        self.pending_gen += 1;
        let gen = self.pending_gen;
        self.pending = Some(Pending { row, verdict, reason, gen });
        self.clear_reason(window, cx);
        self.open_after(at, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UNDO_FOR).await;
            let _ = this.update(cx, |this, cx| {
                if this.pending.as_ref().is_some_and(|p| p.gen == gen) {
                    this.send_pending(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The decision in its window back: its row returns and opens again.
    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.pending.take() else { return };
        self.decided += 1;
        model::restore(&mut self.items, p.row.clone());
        self.relist();
        let reason = p.reason.clone().unwrap_or_default();
        self.reason.update(cx, |s, cx| s.set_value(reason, window, cx));
        let back = self.listed.iter().position(|r| *r == Some(p.row.revision));
        self.open_item(p.row, cx);
        if let Some(at) = back {
            self.queue.scroll_to_reveal_item(at);
        }
        self.rejecting = p.verdict == Verdict::Reject;
        cx.notify();
    }

    fn send_pending(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.pending.take() else { return };
        self.sending += 1;
        let st = self.state.clone();
        let (rev, vid, reason) = (p.row.revision, p.row.video_id.clone(), p.reason.clone());
        let verdict = if p.verdict == Verdict::Approve { "approve" } else { "reject" };
        nav::fetch(
            cx,
            async move { limusic::review_verdict(&st, rev, &vid, verdict, reason, None, None).await },
            move |this, r, cx| {
                this.sending -= 1;
                this.decided += 1;
                match r {
                    Ok(status) => toast::success(
                        cx,
                        t(match (p.verdict, status.as_str()) {
                            (Verdict::Approve, _) => "review.approved",
                            (Verdict::Reject, "reverted") => "review.taken_down",
                            _ => "review.rejected",
                        }),
                    ),
                    Err(code) => {
                        this.notice = Some(t(model::error_key(&code)));
                        if !model::is_gone(&code) {
                            model::restore(&mut this.items, p.row);
                            this.relist();
                        }
                    }
                }
                this.refresh(cx);
                cx.notify();
            },
        );
        cx.notify();
    }

    fn clear_reason(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rejecting = false;
        self.reason.update(cx, |s, cx| s.set_value("", window, cx));
    }

    /// A preset reason adds its sentence, or takes it back when it is already there.
    fn toggle_preset(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = toggle_sentence(&self.reason.read(cx).value(), &t(key));
        self.reason.update(cx, |s, cx| s.set_value(text, window, cx));
        cx.notify();
    }

    fn open_reject(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_decide() {
            return;
        }
        self.rejecting = true;
        let input = self.reason.clone();
        cx.defer_in(window, move |_, window, cx| input.update(cx, |s, cx| s.focus(window, cx)));
        cx.notify();
    }

    /// Fixing it is allowed once the song is playing: the editor times against it.
    fn can_fix(&self, cx: &App) -> bool {
        self.can_decide()
            && self.on_song(cx)
            && self.detail.as_ref().is_some_and(|d| d.lyrics.is_some() && !d.instrumental)
    }

    /// Into the editor with the song playing. A pending submission goes with it, and the editor's
    /// send becomes the approval; a reported live lyric is edited like any other, and the edit
    /// replacing it takes it out of the queue.
    fn fix(&mut self, cx: &mut Context<Self>) {
        if !self.can_fix(cx) {
            return;
        }
        let (Some(open), Some(d)) = (self.open.clone(), self.detail.clone()) else { return };
        let Some(song) = editor::Song::playing(self.models.playback.read(cx)) else { return };
        let fix = (open.kind != "reported").then(|| Fix {
            revision: open.revision,
            author: open.author.clone(),
            lines: d.lyrics.as_ref().map(|l| l.lines.clone()).unwrap_or_default(),
            singers: d.lyrics.as_ref().map(|l| l.singers.clone()).unwrap_or_default(),
        });
        self.fixing = fix.is_some();
        editor::open_to_fix(song, fix, cx);
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let vis = self.visible();
        let here = self
            .open
            .as_ref()
            .and_then(|o| vis.iter().position(|&i| self.items[i].revision == o.revision));
        let to = match here {
            None => Some(0),
            Some(h) => h.checked_add_signed(by),
        };
        if let Some(&i) = to.and_then(|to| vis.get(to)) {
            let item = self.items[i].clone();
            self.open_item(item, cx);
            self.queue.scroll_to_reveal_item(to.unwrap_or(0));
        }
    }

    /// A key while the page is in front, before the app's own. True when the page took it. None
    /// collide with the app's: every global shortcut but Space and `;` hangs off Ctrl or Cmd.
    pub(super) fn key(
        &mut self,
        k: &Keystroke,
        typing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &k.modifiers;
        let cmd = if cfg!(target_os = "macos") { m.platform } else { m.control };
        if cmd && !m.alt && !m.shift && k.key == "z" && !typing && self.pending.is_some() {
            self.undo(window, cx);
            return true;
        }
        if typing || m.modified() || self.open.is_none() && !matches!(k.key.as_str(), "down") {
            return false;
        }
        match k.key.as_str() {
            "down" => self.step(1, cx),
            "up" => self.step(-1, cx),
            "a" if self.can_decide() && !self.rejecting => {
                self.decide(Verdict::Approve, window, cx)
            }
            "r" if self.can_decide() && !self.rejecting => self.open_reject(window, cx),
            "e" if self.can_fix(cx) => self.fix(cx),
            _ => return false,
        }
        true
    }

    fn escape(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.rejecting {
            return false;
        }
        self.rejecting = false;
        cx.notify();
        true
    }

    /// Shown in the error state's retry.
    fn retry(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.start(cx);
        cx.notify();
    }

    fn wide(window: &Window, cx: &App) -> bool {
        super::detail::page_width(window, cx) >= SPLIT_FROM
    }

    fn undo_label(&self) -> Option<String> {
        let p = self.pending.as_ref()?;
        let key = match (p.verdict, p.row.kind.as_str()) {
            (Verdict::Approve, "reported") => "review.decided_kept",
            (Verdict::Approve, _) => "review.decided_approved",
            (Verdict::Reject, "reported") => "review.decided_taken_down",
            (Verdict::Reject, _) => "review.decided_rejected",
        };
        Some(tf(key, &[("title", &p.row.title)]))
    }
}

/// The review page is the page on screen.
fn on_screen(cx: &App) -> bool {
    cx.try_global::<Ui>().is_some_and(|ui| ui.nav.read(cx).page == Page::Review)
}
