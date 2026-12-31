//! The lyric editor (`/lyrics-editor` in the web UI): a song's lyrics timed word by word against
//! the song itself, one line at a time on a loop, then sent to Limusic Lyrics.
//!
//! The page owns the draft, the take in progress and what it does to the player (a slower tempo,
//! crossfade held, a loop). Its drawing is in `view.rs` and `track.rs`; the playhead that runs
//! across the word track every frame is `Playhead`, a small view the shell draws above the page
//! (D23), so a playing song never redraws the page itself on every frame.

#[allow(dead_code)]
pub(super) mod model;
mod playhead;
mod send;
mod track;
mod view;

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use gpui::{
    prelude::*, App, Context, Entity, Keystroke, PathPromptOptions, Subscription, Task,
    UniformListScrollHandle, Window,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use gpui_component::slider::{SliderEvent, SliderState};
use limusic_core::lyrics::{EditorStart, LyricLine, Lyrics, LyricsRequest};
use limusic_core::state::AppState;
use limusic_core::{limusic, rt};

use self::model::{Line, Ms, Pattern, Singers};
use super::nav::{self, Page};
use super::{engine, toast, Models, Panels};
use crate::i18n::t;
use crate::model::Playback;

pub(super) use playhead::{Playhead, Spot};

const SPEED_KEY: &str = "native_lyrics_editor_speed";
const OFFSET_KEY: &str = "native_lyrics_editor_offset";
const READINGS_KEY: &str = "native_lyrics_editor_readings";
/// Tempo the editor plays at: the web's floor was 0.5x; fast rap needs less (#864).
const SPEED_MIN: f32 = 0.25;
const SPEED_MAX: f32 = 1.;
/// The tap offset's bounds, in real milliseconds.
const MAX_OFFSET_MS: i64 = 500;
/// Undo steps kept.
const UNDO_MAX: usize = 100;
/// How often the loop and the lit word are looked at.
const TICK: Duration = Duration::from_millis(25);

/// The song the editor is for, fixed for the page's life: the one playing when it opened, or the
/// one a draft was saved for.
#[derive(Clone, Debug)]
pub(super) struct Song {
    pub video_id: String,
    pub title: String,
    pub artists: String,
    pub album: Option<String>,
    /// Seconds, when known.
    pub duration: Option<f64>,
    pub thumbnail: Option<String>,
}

impl Song {
    /// The song playing, when the service can file it: not a local file and not a broadcast.
    pub(super) fn playing(p: &Playback) -> Option<Song> {
        let s = p.now.as_ref()?;
        if p.live || limusic_core::local::is_local_song(&s.video_id) {
            return None;
        }
        let clock = s.duration.as_deref().map(clock_secs).filter(|d| *d > 0.);
        Some(Song {
            video_id: s.video_id.clone(),
            title: s.title.clone(),
            artists: s.artists.clone(),
            album: s.album.clone(),
            duration: clock.or((p.duration > 0.).then_some(p.duration)),
            thumbnail: s.thumbnail.clone(),
        })
    }

    fn request(&self) -> LyricsRequest {
        LyricsRequest {
            video_id: self.video_id.clone(),
            title: self.title.clone(),
            artists: self.artists.clone(),
            album: self.album.clone(),
            duration: self.duration,
            searched: false,
        }
    }
}

/// "3:21" / "1:02:03" in seconds, 0 when it is not one.
fn clock_secs(d: &str) -> f64 {
    let parts: Vec<f64> =
        d.split(':').map(|p| p.trim().parse::<f64>()).collect::<Result<_, _>>().unwrap_or_default();
    parts.iter().fold(0., |a, b| a * 60. + b)
}

/// Unix milliseconds now: a tap's time, taken first thing at the key press.
pub(super) fn wall_ms() -> f64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0., |d| d.as_secs_f64() * 1000.)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Loading,
    Start,
    Edit,
    Preview,
}

/// What one provider has for the song, in the start screen's list of sources.
#[derive(Clone)]
enum Found {
    Loading,
    Error,
    Done(Option<Arc<Lyrics>>),
}

/// One undo step: the lines, the line on the stage and the singers' names.
#[derive(Clone)]
struct Snap {
    lines: Vec<Line>,
    cur: usize,
    names: Option<Singers>,
}

/// Why the editor cannot drive the player.
#[derive(Clone, Copy, PartialEq)]
enum Blocked {
    Room,
    Remote,
}

/// What the service said to the last send, until the next one.
#[derive(Clone)]
struct Answer {
    title: String,
    body: String,
    error: bool,
    sent: bool,
    stale: bool,
}

pub(super) struct Editor {
    state: Arc<AppState>,
    models: Models,
    panels: Entity<Panels>,
    pub(super) song: Song,
    mode: Mode,
    lines: Vec<Line>,
    next_id: u32,
    base_revision: Option<i64>,
    /// The singers' names as typed (#768). `None` for a draft saved before names.
    names: Option<Singers>,
    /// The names were filled from the artists, or had no need to be: once per start.
    suggested: bool,
    /// Every singer the Singer menu has offered since the start, used by a line or not (#909).
    kept: Vec<String>,
    improving: bool,
    cur: usize,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    // The take: one pass of taps over the current line's words.
    tap_bg: bool,
    /// The words the pass in progress times, fixed at its first tap.
    pass: Option<Vec<usize>>,
    taps: Vec<Option<Ms>>,
    marks: Vec<Ms>,
    /// The tap key the interceptor took and its press time, until the shell root's key-down says
    /// whether the OS repeats it (`tap_armed`).
    pub(super) armed: Option<(String, f64)>,
    /// The word picked on the track or the stage, for its length and its grips.
    picked: Option<usize>,
    // The player.
    speed: f32,
    loop_on: bool,
    offset_ms: i64,
    readings_on: bool,
    bg_mode: bool,
    home_speed: Option<f64>,
    engaged: bool,
    blocked: Option<Blocked>,
    last_seek: Instant,
    // The start screen.
    start: Option<EditorStart>,
    found: BTreeMap<String, Found>,
    load_gen: u64,
    paste: Entity<TextareaState>,
    // Fields.
    field: Entity<InputState>,
    field_for: Option<u32>,
    text_open: bool,
    filter: Entity<InputState>,
    offset_field: Entity<InputState>,
    /// What the wheel over the stage has turned towards its next notch.
    wheel: gpui::Pixels,
    /// The stage, timeline and dock, which scroll in a short window.
    column: gpui::ScrollHandle,
    speed_state: Entity<SliderState>,
    // Sending.
    answer: Option<Answer>,
    submitting: bool,
    marking: bool,
    sent: bool,
    /// The account sending, asked when the send dialog opens.
    account: Option<limusic::Account>,
    /// A word held on the track: the drag runs from what it was when taken.
    hold: Option<track::Hold>,
    /// The start screen's paste panel is open.
    paste_open: bool,
    // Notices.
    restored: bool,
    ready_note: bool,
    was_ready: Option<bool>,
    save_failed: bool,
    save_gen: u64,
    rejection: Option<limusic::Rejection>,
    /// Timing copied from a line or a section (#959), pasted onto another.
    copied: Option<Pattern>,
    /// The other end of a section picked with Shift in the sheet.
    anchor: Option<usize>,
    readings: HashMap<Vec<String>, Vec<Option<String>>>,
    readings_for: u64,
    preview: Option<Entity<super::lyrics::LyricsView>>,
    sheet: UniformListScrollHandle,
    spot: Rc<Cell<Option<Spot>>>,
    /// The lead word and the background word lit at the last draw, so the tick redraws only when
    /// they change.
    lit: [Option<usize>; 2],
    /// The song was the one playing at the last look.
    was_on: bool,
    /// A reviewer fixing a submission before approving it: its lines are the start, sending is
    /// the approval, and nothing is saved as a draft, so the reviewer's own draft of the song
    /// stays as it was.
    pub(super) fixing: Option<super::review::Fix>,
    /// A line to play from once the song is loaded again.
    pending_jump: Option<usize>,
    _tick: Task<()>,
    _subs: Vec<Subscription>,
}

impl Editor {
    pub(super) fn new(
        state: Arc<AppState>,
        models: &Models,
        panels: Entity<Panels>,
        song: Song,
        spot: Rc<Cell<Option<Spot>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Taken either way: a fix asked for another song must not wait for the next editor.
        let fixing = OPENING_FIX
            .with_borrow_mut(|f| f.take())
            .filter(|(id, _)| *id == song.video_id)
            .map(|(_, f)| f);
        let setting = |k: &str| state.db.get_setting(k);
        let speed = setting(SPEED_KEY)
            .and_then(|v| v.parse::<f32>().ok())
            .unwrap_or(0.75)
            .clamp(SPEED_MIN, SPEED_MAX);
        let offset_ms = setting(OFFSET_KEY)
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0)
            .clamp(-MAX_OFFSET_MS, MAX_OFFSET_MS);
        let readings_on = setting(READINGS_KEY).is_none_or(|v| v != "0");
        let paste = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(t("lyrics_editor.start_paste_placeholder"))
                .auto_grow(6, 12)
        });
        let field = cx
            .new(|cx| InputState::new(window, cx).placeholder(t("lyrics_editor.text_placeholder")));
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("lyrics_editor.filter")));
        let offset_field =
            cx.new(|cx| InputState::new(window, cx).default_value(offset_ms.to_string()));
        let speed_state = cx.new(|_| {
            SliderState::new().min(SPEED_MIN).max(SPEED_MAX).step(0.05).default_value(speed)
        });
        let subs = vec![
            cx.subscribe_in(&field, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    this.commit_field(cx);
                    this.text_open = false;
                    super::focus_shell(window, cx);
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.commit_field(cx);
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe(&filter, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&offset_field, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.commit_offset(window, cx);
                }
            }),
            cx.subscribe(&speed_state, |this, _, ev: &SliderEvent, cx| {
                if let SliderEvent::Release(v) = ev {
                    this.commit_speed(v.start(), cx);
                }
            }),
            cx.observe(&models.playback, |this, _, cx| this.playback_changed(cx)),
            crate::model::on_tick(&models.playback, cx, |this, cx| this.playback_changed(cx)),
            cx.observe(&panels, |this, _, cx| this.sync_active(cx)),
            // A room ended: the tempo it held is the editor's again.
            cx.observe(&super::together::model(cx), |this, lt, cx| {
                if this.blocked == Some(Blocked::Room) && !lt.read(cx).in_room() {
                    this.blocked = None;
                    this.sync_active(cx);
                    cx.notify();
                }
            }),
        ];
        let tick = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            if this.update(cx, |this, cx| this.tick(cx)).is_err() {
                break;
            }
        });
        let mut ed = Editor {
            state: state.clone(),
            models: Models {
                playback: models.playback.clone(),
                queue: models.queue.clone(),
                lyrics: models.lyrics.clone(),
                library: models.library.clone(),
            },
            panels,
            song,
            mode: Mode::Loading,
            lines: Vec::new(),
            next_id: 1,
            base_revision: None,
            names: Some(Singers::new()),
            suggested: false,
            kept: Vec::new(),
            improving: false,
            cur: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            tap_bg: false,
            pass: None,
            taps: Vec::new(),
            marks: Vec::new(),
            armed: None,
            picked: None,
            speed,
            loop_on: true,
            offset_ms,
            readings_on,
            bg_mode: false,
            home_speed: None,
            engaged: false,
            blocked: None,
            last_seek: Instant::now() - Duration::from_secs(10),
            start: None,
            found: BTreeMap::new(),
            load_gen: 0,
            paste,
            field,
            field_for: None,
            text_open: false,
            filter,
            offset_field,
            wheel: gpui::px(0.),
            column: gpui::ScrollHandle::new(),
            speed_state,
            answer: None,
            submitting: false,
            marking: false,
            sent: false,
            account: None,
            hold: None,
            paste_open: false,
            restored: false,
            ready_note: false,
            was_ready: None,
            save_failed: false,
            save_gen: 0,
            rejection: None,
            copied: None,
            anchor: None,
            readings: HashMap::new(),
            readings_for: 0,
            preview: None,
            sheet: UniformListScrollHandle::new(),
            spot,
            lit: [None; 2],
            was_on: false,
            fixing,
            pending_jump: None,
            _tick: tick,
            _subs: subs,
        };
        // The editor's hold on crossfade (#694): a loop that wraps must not fade into the next song.
        engine(&state, |st| Box::pin(async move { st.set_crossfade_hold(true).await }));
        // Never played here (plays inside the editor are not counted): YouTube's row brings the
        // cover, once per open.
        if ed.song.thumbnail.is_none() {
            let (st, id) = (state.clone(), ed.song.video_id.clone());
            let job = async move { limusic_core::pages::song(&st, &id).await };
            nav::fetch(cx, job, |this: &mut Editor, row, cx| {
                if let Some(row) = row {
                    fill(&mut this.song, row);
                    cx.notify();
                }
            });
        }
        if let Some(f) = ed.fixing.clone() {
            ed.begin(model::from_lyrics(&f.lines), false, f.singers, cx);
        } else if let Some(d) = read_draft(&state, &ed.song.video_id) {
            ed.next_id = d.next_id;
            ed.base_revision = d.base_revision;
            ed.names = d.singers;
            ed.improving = d.improving;
            ed.cur = first_todo(&d.lines);
            ed.tap_bg = model::start_voice(&d.lines[ed.cur].words);
            ed.lines = d.lines;
            ed.suggested = true;
            ed.restored = true;
            ed.mode = Mode::Edit;
            ed.was_ready = Some(model::missing(&ed.lines).ready());
            ed.refresh_readings(cx);
        } else {
            ed.load_start(cx);
        }
        if ed.fixing.is_none() {
            ed.ask_rejection(cx);
        }
        ed.was_on = ed.on_track(cx);
        ed.sync_active(cx);
        if ed.mode == Mode::Edit {
            ed.select(ed.cur, true, cx);
        }
        ed
    }

    pub(super) fn video_id(&self) -> &str {
        &self.song.video_id
    }

    /// The page is left: the draft goes to disk now, and the player gets back what the editor
    /// changed.
    pub(super) fn leave(&mut self, cx: &mut Context<Self>) {
        self.commit_field(cx);
        self.flush();
        self.spot.set(None);
        self.release(cx);
        engine(&self.state, |st| Box::pin(async move { st.set_crossfade_hold(false).await }));
    }

    // --- The player ---------------------------------------------------------------------------

    fn on_track(&self, cx: &App) -> bool {
        self.models.playback.read(cx).now.as_ref().is_some_and(|s| s.video_id == self.song.video_id)
    }

    /// The editor is driving playback: editing, on its song, the page in front, nothing forbids it.
    fn active(&self, cx: &App) -> bool {
        let p = self.panels.read(cx);
        self.mode == Mode::Edit
            && self.on_track(cx)
            && self.blocked.is_none()
            && !p.player
            && !p.theater
    }

    fn duration_ms(&self, cx: &App) -> Ms {
        let p = self.models.playback.read(cx);
        let secs = if self.on_track(cx) && p.duration > 0. {
            p.duration
        } else {
            self.song.duration.unwrap_or(0.)
        };
        (secs * 1000.).max(0.) as Ms
    }

    fn position_ms(&self, cx: &App) -> f64 {
        self.models.playback.read(cx).song_secs() * 1000.
    }

    fn playback_changed(&mut self, cx: &mut Context<Self>) {
        let on = self.on_track(cx);
        if on != self.was_on {
            self.was_on = on;
            cx.notify();
            if on && self.mode == Mode::Edit {
                // Back on its song: the stage's line plays once the engine has it.
                let cur = self.cur;
                self.pending_jump = Some(cur);
            }
        }
        if let Some(i) = self.pending_jump.filter(|_| self.models.playback.read(cx).duration > 0.) {
            self.pending_jump = None;
            self.select(i, true, cx);
        }
        let remote = self.state.showing_remote();
        let was = self.blocked;
        if remote {
            self.blocked = Some(Blocked::Remote);
        } else if self.blocked == Some(Blocked::Remote) {
            self.blocked = None;
        }
        if was != self.blocked {
            cx.notify();
        }
        self.sync_active(cx);
    }

    /// The tempo follows `active`: the editor's speed while it drives, the listener's otherwise.
    fn sync_active(&mut self, cx: &mut Context<Self>) {
        let active = self.active(cx);
        if active == self.engaged {
            return;
        }
        self.engaged = active;
        if active {
            if self.home_speed.is_none() {
                self.home_speed = Some(self.models.playback.read(cx).speed);
            }
            self.apply_speed(self.speed as f64, false, cx);
        } else {
            self.release(cx);
        }
        cx.notify();
    }

    /// The listener's own tempo back.
    fn release(&mut self, cx: &mut Context<Self>) {
        self.engaged = false;
        if let Some(home) = self.home_speed.take() {
            self.apply_speed(home, true, cx);
        }
    }

    fn apply_speed(&mut self, speed: f64, quiet: bool, cx: &mut Context<Self>) {
        let p = self.models.playback.read(cx);
        // Giving the tempo back (`quiet`) always sends: the editor's own change may still be on
        // its way, and would land after a skipped restore.
        if !quiet && (p.speed - speed).abs() < 1e-6 {
            return;
        }
        let (semitones, reverb) = (p.semitones, p.reverb);
        let st = self.state.clone();
        nav::fetch(
            cx,
            async move { st.set_playback_params(speed, semitones, reverb).await },
            move |this, r, cx| {
                let Err(e) = r else { return };
                if quiet {
                    return;
                }
                if super::together::model(cx).read(cx).in_room() {
                    // A room keeps everyone on one clock: the editor waits for it to end.
                    this.blocked = Some(Blocked::Room);
                    this.engaged = false;
                    this.home_speed = None;
                    cx.notify();
                } else {
                    // Any other refusal is the engine's to word; blaming a room locked the
                    // editor for good when the saved tempo was the one refused.
                    toast::error(cx, e);
                }
            },
        );
    }

    fn commit_speed(&mut self, v: f32, cx: &mut Context<Self>) {
        self.speed = ((v * 20.).round() / 20.).clamp(SPEED_MIN, SPEED_MAX);
        self.state.db.set_setting(SPEED_KEY, &self.speed.to_string());
        if self.engaged {
            self.apply_speed(self.speed as f64, false, cx);
        }
        cx.notify();
    }

    fn commit_offset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.offset_field.read(cx).value().trim().parse::<f64>().ok();
        self.offset_ms = typed.map_or(0, |v| v.round() as i64).clamp(-MAX_OFFSET_MS, MAX_OFFSET_MS);
        self.state.db.set_setting(OFFSET_KEY, &self.offset_ms.to_string());
        let shown = self.offset_ms.to_string();
        self.offset_field.update(cx, |f, cx| f.set_value(shown, window, cx));
        cx.notify();
    }

    fn set_readings(&mut self, on: bool, cx: &mut Context<Self>) {
        self.readings_on = on;
        self.state.db.set_setting(READINGS_KEY, if on { "1" } else { "0" });
        cx.notify();
    }

    fn jump(&mut self, ms: Ms, cx: &mut Context<Self>) {
        self.last_seek = Instant::now();
        let to = ms as f64 / 1000.;
        self.models.playback.update(cx, |p, cx| {
            p.position = to;
            p.position_at = Instant::now();
            cx.notify();
        });
        engine(&self.state, move |st| {
            Box::pin(async move {
                let _ = st.user_seek(to).await;
            })
        });
    }

    /// Play the draft's song again; the stage jumps to its line once it is the one playing.
    fn play_song(&mut self, _: &mut Context<Self>) {
        let seed = innertube::SongItem {
            video_id: self.song.video_id.clone(),
            title: self.song.title.clone(),
            artists: self.song.artists.clone(),
            album: self.song.album.clone(),
            thumbnail: self.song.thumbnail.clone(),
            ..Default::default()
        };
        engine(&self.state, move |st| Box::pin(async move { st.play_song(seed).await }));
    }

    // --- The draft ----------------------------------------------------------------------------

    fn draft(&self) -> model::Draft {
        model::Draft {
            video_id: self.song.video_id.clone(),
            lines: self.lines.clone(),
            next_id: self.next_id,
            base_revision: self.base_revision,
            improving: self.improving,
            singers: self.names.clone(),
            title: self.song.title.clone(),
            artists: self.song.artists.clone(),
            thumbnail: self.song.thumbnail.clone(),
            saved_at: limusic_core::db::now_secs() * 1000,
        }
    }

    /// The draft on disk now. Nothing once the lyric is sent, and nothing for an empty draft.
    fn flush(&mut self) {
        if self.sent
            || self.fixing.is_some()
            || self.lines.is_empty()
            || self.mode == Mode::Start
            || self.mode == Mode::Loading
        {
            return;
        }
        self.save_gen += 1;
        let Some(path) = draft_path(&self.state, &self.song.video_id) else { return };
        let json = model::pack(&self.draft()).to_string();
        self.save_failed = write_draft(&path, &json).is_err();
    }

    /// Every change lands here: on screen at once, on disk within half a second.
    fn save_soon(&mut self, cx: &mut Context<Self>) {
        self.save_gen += 1;
        let gen = self.save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            let _ = this.update(cx, |this, cx| {
                if this.save_gen == gen {
                    let failed = this.save_failed;
                    this.flush();
                    if failed != this.save_failed {
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn snapshot(&mut self) {
        self.undo.push(Snap {
            lines: self.lines.clone(),
            cur: self.cur,
            names: self.names.clone(),
        });
        if self.undo.len() > UNDO_MAX {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn restore(&mut self, s: Snap, cx: &mut Context<Self>) {
        self.lines = s.lines;
        self.names = s.names;
        self.cur = s.cur.min(self.lines.len().saturating_sub(1));
        self.field_for = None;
        self.reset_take();
        self.after_change(cx);
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        // The preview shows the lines as they were when it opened.
        if self.mode == Mode::Preview {
            return;
        }
        let Some(s) = self.undo.pop() else { return };
        self.redo.push(Snap {
            lines: self.lines.clone(),
            cur: self.cur,
            names: self.names.clone(),
        });
        self.restore(s, cx);
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        // The preview shows the lines as they were when it opened.
        if self.mode == Mode::Preview {
            return;
        }
        let Some(s) = self.redo.pop() else { return };
        self.undo.push(Snap {
            lines: self.lines.clone(),
            cur: self.cur,
            names: self.names.clone(),
        });
        self.restore(s, cx);
    }

    /// After any change to the lines: saved soon, readings asked again if the text changed, and
    /// the ready note shown the moment every line is timed.
    fn after_change(&mut self, cx: &mut Context<Self>) {
        self.save_soon(cx);
        self.refresh_readings(cx);
        let ready = model::missing(&self.lines).ready();
        if ready && self.was_ready == Some(false) {
            self.ready_note = true;
        }
        if !ready {
            self.ready_note = false;
        }
        self.was_ready = Some(ready);
        cx.notify();
    }

    /// One undoable change to the lines.
    fn change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Self)) {
        self.snapshot();
        f(self);
        self.after_change(cx);
    }

    fn line_index(&self, id: u32) -> Option<usize> {
        self.lines.iter().position(|l| l.id == id)
    }

    /// The text of every sung line, as the readings are asked and kept by.
    fn refresh_readings(&mut self, cx: &mut Context<Self>) {
        use std::hash::{Hash, Hasher};
        let (texts, given): (Vec<Vec<String>>, Vec<Option<String>>) = self
            .lines
            .iter()
            .filter(|l| !l.words.is_empty())
            .map(|l| (l.words.iter().map(|w| w.text.clone()).collect(), model::own_reading(l)))
            .unzip();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (&texts, &given).hash(&mut h);
        let key = h.finish();
        if key == self.readings_for {
            return;
        }
        self.readings_for = key;
        nav::fetch(
            cx,
            async move {
                let r = rt::spawn_blocking({
                    let texts = texts.clone();
                    move || limusic_core::romanize::word_readings(&texts, &given)
                })
                .await
                .unwrap_or_default();
                (texts, r)
            },
            move |this, (texts, r), cx| {
                if this.readings_for != key {
                    return;
                }
                this.readings = texts.into_iter().zip(r).collect();
                cx.notify();
            },
        );
    }

    fn readings_of(&self, line: &Line) -> Option<&Vec<Option<String>>> {
        if !self.readings_on {
            return None;
        }
        let k: Vec<String> = line.words.iter().map(|w| w.text.clone()).collect();
        self.readings.get(&k).filter(|r| r.iter().any(Option::is_some))
    }

    fn can_read(&self) -> bool {
        self.readings.values().any(|r| r.iter().any(Option::is_some))
    }

    // --- Starting points ----------------------------------------------------------------------

    fn load_start(&mut self, cx: &mut Context<Self>) {
        self.load_gen += 1;
        let gen = self.load_gen;
        self.found.clear();
        let (st, req) = (self.state.clone(), self.song.request());
        nav::fetch(
            cx,
            async move { limusic_core::lyrics::editor_start(&st, req).await },
            move |this, start, cx| {
                if this.load_gen != gen {
                    return;
                }
                this.base_revision = start.base_revision;
                if let Some(l) = &start.lyrics {
                    this.found.insert(l.provider.clone(), Found::Done(Some(Arc::new(l.clone()))));
                }
                this.start = Some(start);
                if this.mode == Mode::Loading {
                    this.mode = Mode::Start;
                }
                // The other sources, for the start screen's list.
                this.ask_sources(cx);
                cx.notify();
            },
        );
    }

    /// Every provider that is on, asked for this song: the start screen's other sources.
    fn ask_sources(&mut self, cx: &mut Context<Self>) {
        for p in limusic_core::lyrics::providers(&self.state) {
            if p.on && !self.found.contains_key(p.id) {
                self.ask(p.id.to_string(), cx);
            }
        }
    }

    fn ask(&mut self, id: String, cx: &mut Context<Self>) {
        let gen = self.load_gen;
        self.found.insert(id.clone(), Found::Loading);
        let (st, req, key) = (self.state.clone(), self.song.request(), id.clone());
        nav::fetch(
            cx,
            async move { limusic_core::lyrics::editor_source(&st, req, &key).await },
            move |this, r, cx| {
                if this.load_gen != gen {
                    return;
                }
                let f = match r {
                    Ok(l) => Found::Done(l.map(Arc::new)),
                    Err(_) => Found::Error,
                };
                this.found.insert(id, f);
                cx.notify();
            },
        );
        cx.notify();
    }

    fn pick(&mut self, lyrics: Arc<Lyrics>, cx: &mut Context<Self>) {
        let base = self.start.as_ref().and_then(|s| s.base_revision);
        self.start = Some(EditorStart { lyrics: Some((*lyrics).clone()), base_revision: base });
        cx.notify();
    }

    fn begin(
        &mut self,
        lines: Vec<Line>,
        improving: bool,
        singers: Singers,
        cx: &mut Context<Self>,
    ) {
        if lines.is_empty() {
            toast::error(cx, t("lyrics_editor.start_failed"));
            return;
        }
        self.next_id = lines.iter().map(|l| l.id).max().unwrap_or(0) + 1;
        self.improving = improving;
        self.suggested = !singers.is_empty();
        self.kept.clear();
        self.names = Some(singers);
        self.cur = first_todo(&lines);
        self.lines = lines;
        self.undo.clear();
        self.redo.clear();
        self.restored = false;
        self.sent = false;
        self.mode = Mode::Edit;
        let singers = model::singers_of(&self.lines);
        if singers.len() > 1 {
            self.suggest_names(&singers);
        }
        self.was_ready = Some(model::missing(&self.lines).ready());
        self.select(self.cur, true, cx);
        self.after_change(cx);
        self.flush();
        self.sync_active(cx);
    }

    fn start_with(&mut self, cx: &mut Context<Self>) {
        let Some(l) = self.start.as_ref().and_then(|s| s.lyrics.clone()) else { return };
        let lines = model::from_lyrics(&l.lines);
        let improving = model::kind_of(&lines) == model::Kind::Words;
        self.begin(lines, improving, l.singers.clone(), cx);
    }

    /// Pasted or picked text: a lyric file if the engine reads one out of it, else plain lines.
    fn import_text(&mut self, text: String, cx: &mut Context<Self>) {
        if text.trim().is_empty() {
            return;
        }
        match limusic_core::lyrics::parse_file(&text) {
            Ok(parsed) if !parsed.is_empty() => {
                self.begin(model::from_lyrics(&parsed), false, Singers::new(), cx)
            }
            Ok(_) => self.begin(model::from_text(&text), false, Singers::new(), cx),
            Err(e) => toast::error(
                cx,
                t(if e == "too_large" {
                    "lyrics_editor.too_large"
                } else {
                    "lyrics_editor.start_failed"
                }),
            ),
        }
    }

    fn pick_file(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("lyrics_editor.start_file_go").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let read = rt::spawn_blocking(move || -> Result<String, &'static str> {
                let meta = std::fs::metadata(&path).map_err(|_| "lyrics_editor.start_failed")?;
                if meta.len() > 1024 * 1024 {
                    return Err("lyrics_editor.too_large");
                }
                std::fs::read_to_string(&path).map_err(|_| "lyrics_editor.start_failed")
            })
            .await;
            let _ = this.update(cx, |this, cx| match read {
                // Started another way while the file was read: that start stands.
                Ok(Ok(_)) if this.mode != Mode::Start => {}
                Ok(Ok(text)) => this.import_text(text, cx),
                Ok(Err(key)) => toast::error(cx, t(key)),
                Err(_) => toast::error(cx, t("lyrics_editor.start_failed")),
            });
        })
        .detach();
    }

    fn ask_rejection(&mut self, cx: &mut Context<Self>) {
        let (st, id) = (self.state.clone(), self.song.video_id.clone());
        if limusic_core::limusic::status(&st)["signed_in"] != true {
            return;
        }
        nav::fetch(cx, async move { limusic::my_rejection(&st, &id).await }, |this, r, cx| {
            this.rejection = r;
            cx.notify();
        });
    }

    /// The version that is not live, back on the stage: to fix it, or to send it on top of the one
    /// that went live first.
    fn reopen(&mut self, cx: &mut Context<Self>) {
        let Some(rev) = self.rejection.as_ref().map(|r| r.revision) else { return };
        let st = self.state.clone();
        nav::fetch(cx, async move { limusic::review_revision(&st, rev).await }, |this, r, cx| {
            match r {
                Ok(r) if this.mode == Mode::Start || this.mode == Mode::Loading => {
                    let l = r.lyrics.unwrap_or_default();
                    this.rejection = None;
                    this.begin(model::from_lyrics(&l.lines), false, l.singers, cx);
                }
                Ok(_) => {}
                Err(_) => toast::error(cx, t("lyrics_editor.start_failed")),
            }
        });
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        // A fix starts over from the submission as it was sent.
        if let Some(f) = self.fixing.clone() {
            self.preview = None;
            // Else `select` writes the open field's edited text into the restored line.
            self.field_for = None;
            self.begin(model::from_lyrics(&f.lines), false, f.singers, cx);
            cx.notify();
            return;
        }
        self.save_gen += 1;
        if let Some(p) = draft_path(&self.state, &self.song.video_id) {
            let _ = std::fs::remove_file(p);
        }
        self.lines.clear();
        self.undo.clear();
        self.redo.clear();
        self.save_failed = false;
        self.restored = false;
        self.ready_note = false;
        self.cur = 0;
        self.mode = Mode::Loading;
        self.preview = None;
        self.sync_active(cx);
        self.load_start(cx);
        cx.notify();
    }

    // --- The take -----------------------------------------------------------------------------

    fn reset_take(&mut self) {
        self.pass = None;
        self.taps.clear();
        self.marks.clear();
    }

    fn tap_count(&self) -> usize {
        self.taps.len()
    }

    /// A take is under way and its words are not all tapped: the line's old timings stay saved
    /// until the take ends, but showing them would compete with the taps.
    fn retaking(&self) -> bool {
        self.tap_count() > 0 && self.tap_count() < self.pass.as_ref().map_or(0, Vec::len)
    }

    /// The loop around the current line, when it has a start.
    fn range(&self, cx: &App) -> Option<model::Range> {
        let line = self.lines.get(self.cur)?;
        if model::needs_line_time(line) {
            return None;
        }
        // The next singer may come in before this line is over: a take of it plays on through
        // theirs, or the loop would drop its last words.
        let spill = self.backing()
            || model::answered(&self.lines, self.cur)
                && (!model::words_timed(line) || self.take_open());
        model::loop_range(&self.lines, self.cur, self.duration_ms(cx), spill)
    }

    /// Timing the background of a line that has a lead too: the loop runs on over the next line.
    fn backing(&self) -> bool {
        self.lines.get(self.cur).is_some_and(|l| self.tap_bg && model::two_voices(&l.words))
    }

    /// A take is under way, up to the tap that says where its last word ends.
    fn take_open(&self) -> bool {
        self.pass.as_ref().is_some_and(|p| self.tap_count() <= p.len())
    }

    pub(super) fn select(&mut self, i: usize, seek: bool, cx: &mut Context<Self>) {
        if i >= self.lines.len() {
            return;
        }
        self.commit_field(cx);
        self.cur = i;
        self.text_open = self.lines[i].words.is_empty() && !self.lines[i].gap;
        self.picked = None;
        self.reset_take();
        self.tap_bg = model::start_voice(&self.lines[i].words);
        self.sheet.scroll_to_item(i, gpui::ScrollStrategy::Center);
        cx.notify();
        if !seek || !self.active(cx) {
            return;
        }
        let line = &self.lines[i];
        if model::needs_line_time(line) {
            // No start to loop from: play up to it from the line before, and let the user tap.
            let from = self.lines[..i].iter().rev().find_map(|p| p.time).unwrap_or(0);
            self.jump(from, cx);
        } else if let Some(r) = model::loop_range(&self.lines, i, self.duration_ms(cx), false) {
            self.jump(r.start, cx);
        }
    }

    /// The wheel over the stage: a line a notch, down for the next, and no further than the ends.
    /// Not under a line's text being typed.
    fn wheel_lines(&mut self, up: i64, cx: &mut Context<Self>) {
        if self.text_open && self.lines.get(self.cur).is_some_and(|l| !l.words.is_empty()) {
            return;
        }
        let last = self.lines.len().saturating_sub(1) as i64;
        let to = (self.cur as i64 - up).clamp(0, last) as usize;
        if to != self.cur {
            self.select(to, true, cx);
        }
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        self.reset_take();
        if self.active(cx) {
            if let Some(r) = self.range(cx) {
                self.jump(r.start, cx);
            }
        }
        cx.notify();
    }

    fn choose_voice(&mut self, bg: bool, cx: &mut Context<Self>) {
        let Some(l) = self.lines.get(self.cur) else { return };
        if !model::two_voices(&l.words) {
            return;
        }
        self.tap_bg = bg;
        self.restart(cx);
    }

    /// At the loop's wrap: a pass that reached every word of one voice hands the next time round
    /// to the other voice, while that one is still owed.
    fn pass_done(&mut self) {
        let Some(l) = self.lines.get(self.cur) else { return };
        let n = self.pass.as_ref().map_or(0, Vec::len);
        if model::two_voices(&l.words)
            && n > 0
            && self.tap_count() >= n
            && !model::voice_timed(&l.words, !self.tap_bg)
        {
            self.tap_bg = !self.tap_bg;
        }
    }

    /// A tap at `wall` (Unix ms, taken at the key press).
    fn tap(&mut self, wall: f64, cx: &mut Context<Self>) {
        if !self.active(cx) || !self.models.playback.read(cx).playing {
            return;
        }
        let Some(line) = self.lines.get(self.cur).cloned() else { return };
        let Some(clock) = self.state.playback_clock().and_then(|v| model::Clock::from_json(&v))
        else {
            return;
        };
        let Some(ms) = model::stamp_tap(&clock, wall, self.offset_ms as f64) else { return };
        // A break has nothing but a start: a tap sets it, another moves it.
        if model::needs_line_time(&line) || line.gap {
            let owes = model::needs_line_time(&line);
            let at = self.cur;
            self.change(cx, |this| this.lines[at] = model::set_line_time(&line, ms));
            // Through an untimed lyric the cursor walks on with the song.
            if owes && self.lines.get(at + 1).is_some_and(model::needs_line_time) {
                self.cur = at + 1;
                self.tap_bg = model::start_voice(&self.lines[at + 1].words);
            }
            cx.notify();
            return;
        }
        let pass =
            self.pass.get_or_insert_with(|| model::pass_of(&line.words, self.tap_bg)).clone();
        let n = pass.len();
        if n == 0 || self.taps.len() > n {
            return;
        }
        let slot = self.taps.len();
        self.taps.push(Some(ms));
        self.marks =
            if slot + 1 >= n { Vec::new() } else { self.taps.iter().flatten().copied().collect() };
        let backing = self.backing();
        let end =
            model::line_span(&self.lines, self.cur, self.duration_ms(cx), backing).map(|r| r.end);
        let end = if backing { end } else { line.end.or(end) };
        if let Some(words) = model::words_from_pass(&line.words, &pass, &self.taps, end) {
            let at = self.cur;
            let next = model::with_words(&line, words);
            // The pass's last word is one undo step; the closing tap after it joins that step.
            if slot + 1 == n {
                self.change(cx, |this| this.lines[at] = next);
            } else {
                self.lines[at] = next;
                self.after_change(cx);
            }
        }
        cx.notify();
    }

    /// The lead word and the background word sung now on the current line, to light them:
    /// background vocals run over the lead, so one of each can be sung at once.
    fn lit_word(&self, cx: &App) -> [Option<usize>; 2] {
        let line = self.lines.get(self.cur).filter(|_| !self.retaking());
        let pos = self.position_ms(cx) as Ms;
        let at = |bg: bool| {
            line?.words.iter().position(|w| {
                w.bg == bg && matches!((w.start, w.end), (Some(s), Some(e)) if pos >= s && pos < e)
            })
        };
        [at(false), at(true)]
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Edit {
            return;
        }
        let lit = self.lit_word(cx);
        if lit != self.lit {
            self.lit = lit;
            cx.notify();
        }
        if !self.loop_on || !self.models.playback.read(cx).playing || !self.active(cx) {
            return;
        }
        let Some(r) = self.range(cx) else { return };
        let since = self.last_seek.elapsed().as_secs_f64() * 1000.;
        if model::loop_wraps(r, self.position_ms(cx), since) {
            self.pass_done();
            self.reset_take();
            self.jump(r.start, cx);
            cx.notify();
        }
    }

    // --- Text, singers, background ------------------------------------------------------------

    fn open_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.lines.get(self.cur) else { return };
        let text = model::field_text(&line.words);
        self.field_for = Some(line.id);
        self.text_open = true;
        self.field.update(cx, |f, cx| {
            f.set_value(text, window, cx);
            f.focus(window, cx);
        });
        cx.notify();
    }

    /// The field's text into the line it was opened for.
    fn commit_field(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.field_for else { return };
        let Some(i) = self.line_index(id) else { return };
        let text = self.field.read(cx).value().to_string();
        if let Some(next) = model::set_line_text(&self.lines[i], &text) {
            self.change(cx, |this| this.lines[i] = next);
            self.reset_take();
        }
    }

    fn split_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.lines.get(self.cur).cloned() else { return };
        let (text, caret) = {
            let f = self.field.read(cx);
            (f.value().to_string(), f.cursor())
        };
        let id = self.next_id;
        let Some((a, b)) = model::split_line(&line, &text, caret, id) else { return };
        self.next_id += 1;
        let at = self.cur;
        self.change(cx, |this| {
            this.lines.splice(at..=at, [a.clone(), b]);
        });
        self.field_for = Some(a.id);
        let shown = model::field_text(&a.words);
        self.field.update(cx, |f, cx| f.set_value(shown, window, cx));
        self.reset_take();
    }

    fn join_next(&mut self, cx: &mut Context<Self>) {
        self.commit_field(cx);
        let at = self.cur;
        if at + 1 >= self.lines.len() {
            return;
        }
        let joined = model::join_lines(&self.lines[at], &self.lines[at + 1]);
        self.field_for = None;
        self.change(cx, |this| {
            this.lines.splice(at..=at + 1, [joined]);
        });
        self.reset_take();
    }

    /// A new line at `at`: empty for text, or an instrumental break (#895: before the first line
    /// too).
    fn insert_line(&mut self, at: usize, gap: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_field(cx);
        let id = self.next_id;
        self.next_id += 1;
        let line = if gap {
            // After a line, the break starts where its singing ends when that is known.
            let from = at.checked_sub(1).and_then(|p| self.lines.get(p)).and_then(model::line_end);
            model::gap_line(id, from)
        } else {
            Line { id, dirty: true, ..Line::default() }
        };
        let at = at.min(self.lines.len());
        self.change(cx, |this| this.lines.insert(at, line));
        self.select(at, gap, cx);
        if !gap {
            self.open_text(window, cx);
        }
    }

    fn remove_line(&mut self, cx: &mut Context<Self>) {
        if self.lines.len() < 2 {
            return;
        }
        let at = self.cur;
        self.field_for = None;
        self.change(cx, |this| {
            this.lines.remove(at);
            this.cur = at.min(this.lines.len() - 1);
        });
        self.reset_take();
    }

    /// The line one up or down (Alt+↑ / Alt+↓): a line synced under the wrong one swaps back.
    fn move_line(&mut self, down: bool, cx: &mut Context<Self>) {
        let at = self.cur;
        let to = if down { at + 1 } else { at.wrapping_sub(1) };
        if to >= self.lines.len() {
            return;
        }
        self.change(cx, |this| {
            this.lines.swap(at, to);
            // Lines sort by time when sent: two timed lines trade places by trading their times.
            let (a, b) = (this.lines[at].clone(), this.lines[to].clone());
            // Each place keeps its start, so the order holds when sent; the words are timed again.
            if let (Some(ta), Some(tb)) = (model::start_of(&a), model::start_of(&b)) {
                this.lines[at] = Line { time: Some(tb), ..model::clear_timing(&a) };
                this.lines[to] = Line { time: Some(ta), ..model::clear_timing(&b) };
            }
            this.cur = to;
        });
        self.reset_take();
        self.sheet.scroll_to_item(to, gpui::ScrollStrategy::Center);
    }

    fn clear_line(&mut self, cx: &mut Context<Self>) {
        let at = self.cur;
        let Some(line) = self.lines.get(at) else { return };
        let cleared = model::clear_timing(line);
        self.change(cx, |this| this.lines[at] = cleared);
        self.reset_take();
    }

    fn resplit(&mut self, cx: &mut Context<Self>) {
        self.commit_field(cx);
        let at = self.cur;
        let Some(next) = self.lines.get(at).and_then(model::resplit_line) else { return };
        self.change(cx, |this| this.lines[at] = next);
        self.reset_take();
    }

    /// The lines whose timing Copy takes: the section picked with Shift, else the current line.
    fn section(&self) -> std::ops::Range<usize> {
        match self.anchor {
            Some(a) if a < self.lines.len() => a.min(self.cur)..a.max(self.cur) + 1,
            _ => self.cur..self.cur + 1,
        }
    }

    fn copy_timing(&mut self, cx: &mut Context<Self>) {
        let r = self.section();
        match model::pattern(&self.lines[r.clone()]) {
            Some(p) => {
                let n = p.lines.len();
                self.copied = Some(p);
                toast::info(
                    cx,
                    crate::i18n::tf("lyrics_editor.copied_timing", &[("count", &n.to_string())]),
                );
            }
            None => toast::error(cx, t("lyrics_editor.copy_untimed")),
        }
        cx.notify();
    }

    /// The copied timing laid over the current line and those after it, from the current line's
    /// start, or from where the song is when it has none.
    fn paste_timing(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.copied.clone() else { return };
        let at = self.cur;
        let n = p.lines.len();
        if at + n > self.lines.len() {
            toast::error(cx, t("lyrics_editor.paste_no_room"));
            return;
        }
        let start = self
            .lines
            .get(at)
            .and_then(model::start_of)
            .unwrap_or_else(|| self.position_ms(cx).max(0.) as Ms);
        let Some(new) = model::paste(&self.lines[at..at + n], &p, start) else { return };
        self.change(cx, |this| {
            this.lines.splice(at..at + n, new);
        });
        self.reset_take();
    }

    fn agents(&self) -> Vec<String> {
        let named = self.names.iter().flat_map(|n| n.keys());
        model::agents(&self.lines, self.kept.iter().chain(named))
    }

    fn set_agent(&mut self, agent: Option<String>, cx: &mut Context<Self>) {
        let at = self.cur;
        let Some(next) = self.lines.get(at).and_then(|l| model::set_agent(l, agent.as_deref()))
        else {
            return;
        };
        let singers = model::singers_of(&self.lines);
        self.kept = self.agents();
        self.change(cx, |this| this.lines[at] = next);
        if singers.len() > 1 {
            self.suggest_names(&singers);
        }
    }

    /// Singers nobody has named get the song's artists: once, and never over a name.
    fn suggest_names(&mut self, singers: &[String]) {
        if self.suggested || self.names.as_ref().is_some_and(|n| !n.is_empty()) {
            return;
        }
        let s = model::names_from_artists(singers, &model::artist_names(&self.song.artists));
        if s.is_empty() {
            return;
        }
        self.suggested = true;
        self.names = Some(s);
    }

    fn set_name(&mut self, agent: &str, name: &str, cx: &mut Context<Self>) {
        let mut names = self.names.clone().unwrap_or_default();
        let clean = model::clean_name(name);
        if names.get(agent).map(String::as_str).unwrap_or("") == clean {
            return;
        }
        if clean.is_empty() {
            names.remove(agent);
        } else {
            names.insert(agent.to_string(), clean);
        }
        self.change(cx, |this| this.names = Some(names));
    }

    fn agent_label(&self, a: &str) -> String {
        if let Some(n) = self.names.as_ref().and_then(|n| n.get(a)).filter(|n| !n.trim().is_empty())
        {
            return n.clone();
        }
        singer_n(a)
    }

    fn toggle_bg_word(&mut self, k: usize, cx: &mut Context<Self>) {
        let at = self.cur;
        let Some(line) = self.lines.get(at) else { return };
        let next = model::toggle_bg(line, k);
        self.change(cx, |this| this.lines[at] = next);
        self.reset_take();
    }

    /// The held word dragged to song time `t` (the pointer): its edge or the whole word, worked
    /// out from the words as they were when it was taken, so a neighbour it crossed and left
    /// comes back as it was.
    fn drag_word(&mut self, t: f64, cx: &mut Context<Self>) {
        let Some(h) = self.hold.as_ref() else { return };
        let Some(at) = self.line_index(h.line) else { return };
        // A song whose length isn't known yet ends, for the drag, where the track does.
        let max = match self.duration_ms(cx) {
            0 => h.range.end,
            d => d,
        };
        let next = h.apply(t, max);
        if next != self.lines[at].words {
            self.lines[at] = model::with_words(&self.lines[at], next);
            self.save_soon(cx);
            cx.notify();
        }
    }

    // --- Progress -----------------------------------------------------------------------------

    fn next_todo(&mut self, cx: &mut Context<Self>) {
        let miss = model::missing(&self.lines);
        let todo = |i: &usize| miss.untimed.contains(&self.lines[*i].id);
        let after = (self.cur + 1..self.lines.len())
            .find(todo)
            .or_else(|| (0..self.lines.len()).find(todo));
        if let Some(i) = after {
            self.select(i, true, cx);
        }
    }

    // --- Preview ------------------------------------------------------------------------------

    fn preview_lyrics(&self) -> Lyrics {
        let shown: Vec<Line> = self
            .lines
            .iter()
            .filter(|l| l.time.is_some() || model::words_timed(l))
            .cloned()
            .collect();
        let lines: Vec<LyricLine> = model::build_lines(&shown);
        let singers = model::build_singers(&self.names.clone().unwrap_or_default(), &lines);
        let mut l = Lyrics { synced: true, lines, singers, ..Lyrics::default() };
        limusic_core::romanize::fill(&mut l);
        l
    }

    fn set_preview(&mut self, on: bool, cx: &mut Context<Self>) {
        self.commit_field(cx);
        if !on {
            self.preview = None;
            self.mode = Mode::Edit;
            self.sync_active(cx);
            cx.notify();
            return;
        }
        let lyrics = cx.new(|_| {
            crate::model::NowLyrics::of(self.song.video_id.clone(), Some(self.preview_lyrics()))
        });
        let models = Models {
            playback: self.models.playback.clone(),
            queue: self.models.queue.clone(),
            lyrics,
            library: self.models.library.clone(),
        };
        let st = self.state.clone();
        self.preview = Some(cx.new(|cx| super::lyrics::LyricsView::preview(st, &models, cx)));
        self.mode = Mode::Preview;
        // The preview plays at the song's real speed.
        self.sync_active(cx);
        cx.notify();
    }

    // --- Keys ---------------------------------------------------------------------------------

    /// A key while the editor is the page, before the app's own shortcuts. `typing`: a text field
    /// has the focus. True when the editor took it.
    pub(super) fn key(
        &mut self,
        k: &Keystroke,
        typing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let wall = wall_ms();
        // Never left over from a press whose key-down did not reach the shell root.
        self.armed = None;
        let m = &k.modifiers;
        let key = k.key.as_str();
        let cmd = if cfg!(target_os = "macos") { m.platform } else { m.control };
        if self.mode != Mode::Edit {
            return false;
        }
        if cmd && !m.alt {
            if typing {
                return false;
            }
            match key {
                "z" if m.shift => self.redo(cx),
                "z" => self.undo(cx),
                "y" if !cfg!(target_os = "macos") => self.redo(cx),
                "c" => self.copy_timing(cx),
                "v" if self.copied.is_some() => self.paste_timing(cx),
                _ => return false,
            }
            return true;
        }
        if m.alt && !cmd && !m.shift && !typing {
            match key {
                "up" => self.move_line(false, cx),
                "down" => self.move_line(true, cx),
                _ => return false,
            }
            return true;
        }
        if typing {
            if key == "escape" {
                self.field_for = None;
                self.text_open = false;
                super::focus_shell(window, cx);
                cx.notify();
                return true;
            }
            return false;
        }
        if m.modified() {
            return false;
        }
        match key {
            // The interceptor has no `is_held`: the tap waits for the key-down that has it.
            "f" | "j" => self.armed = Some((key.to_string(), wall)),
            "down" => self.select(self.cur + 1, true, cx),
            "up" if self.cur > 0 => self.select(self.cur - 1, true, cx),
            "up" => {}
            "r" => self.restart(cx),
            "l" => {
                self.loop_on = !self.loop_on;
                cx.notify();
            }
            "b" => {
                self.bg_mode = !self.bg_mode;
                cx.notify();
            }
            "v" => self.choose_voice(!self.tap_bg, cx),
            "e" => self.open_text(window, cx),
            "escape" if self.anchor.is_some() => {
                self.anchor = None;
                cx.notify();
            }
            d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
                // Singer n, 0 for none, and only the singers the Singer menu offers.
                let a = format!("v{d}");
                if d == "0" {
                    self.set_agent(None, cx);
                } else if self.agents().contains(&a) {
                    self.set_agent(Some(a), cx);
                }
            }
            _ => return false,
        }
        true
    }

    /// The key-down of a tap key `key` armed: a tap unless the OS repeats it (`held`), so a held
    /// key is one tap. Read off the press itself, never a key-up: Windows can drop a `WM_KEYUP`,
    /// which once left F or J dead until the other was pressed. True when it was the editor's.
    pub(super) fn tap_armed(&mut self, key: &str, held: bool, cx: &mut Context<Self>) -> bool {
        match self.armed.take() {
            Some((k, wall)) if k == key => {
                if !held {
                    self.tap(wall, cx);
                }
                true
            }
            _ => false,
        }
    }
}

/// The singer's number as words: "Singer 2", or "Everyone".
fn singer_n(a: &str) -> String {
    if a == "v1000" {
        return t("lyrics_editor.singer_all");
    }
    crate::i18n::tf("lyrics_editor.singer_n", &[("n", a.trim_start_matches('v'))])
}

/// The first line with something left to do, else the first.
fn first_todo(lines: &[Line]) -> usize {
    lines.iter().position(|l| !l.words.is_empty() && !model::words_timed(l)).unwrap_or(0)
}

/// `None` for an id that is not a plain video id: it becomes a file name.
fn draft_path(st: &AppState, video_id: &str) -> Option<PathBuf> {
    limusic_core::limusic::plausible_id(video_id)
        .then(|| st.drafts_dir().join(format!("{video_id}.json")))
}

/// Written whole beside the old one, then moved over it: a crash mid-write keeps the last draft.
fn write_draft(path: &std::path::Path, json: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

fn read_draft(st: &AppState, video_id: &str) -> Option<model::Draft> {
    let text = std::fs::read_to_string(draft_path(st, video_id)?).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    model::unpack(&v, video_id).filter(|d| !d.lines.is_empty())
}

/// A saved draft, as the Contributing tab and the lyrics picker list it.
#[derive(Clone, Debug)]
pub(super) struct DraftInfo {
    pub song: Song,
    pub done: usize,
    pub total: usize,
    pub saved_at: i64,
    /// An edit of the live lyric, not a new one.
    pub improving: bool,
    /// The live revision the draft began from: `None` when nothing was live.
    pub base_revision: Option<i64>,
    /// Nothing stands between it and Send.
    pub ready: bool,
}

impl DraftInfo {
    fn of(d: model::Draft) -> DraftInfo {
        let (done, total) = model::progress(&d.lines);
        let ready = model::missing(&d.lines).ready();
        DraftInfo {
            improving: d.improving,
            base_revision: d.base_revision,
            ready,
            song: Song {
                video_id: d.video_id,
                title: d.title,
                artists: d.artists,
                album: None,
                duration: None,
                thumbnail: d.thumbnail,
            },
            done,
            total,
            saved_at: d.saved_at,
        }
    }
}

/// The draft of one song, if there is one.
pub(super) fn draft_of(st: &AppState, video_id: &str) -> Option<DraftInfo> {
    read_draft(st, video_id).map(DraftInfo::of)
}

/// Every draft on this device, newest first.
pub(super) fn drafts(st: &AppState) -> Vec<DraftInfo> {
    let Ok(dir) = std::fs::read_dir(st.drafts_dir()) else { return Vec::new() };
    let mut out: Vec<DraftInfo> = dir
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let id = name.strip_suffix(".json")?;
            read_draft(st, id).map(DraftInfo::of)
        })
        .collect();
    out.sort_by(|a, b| b.saved_at.cmp(&a.saved_at));
    out
}

/// The song of each draft in `ids` (drafts the Tauri app saved before it kept the song): from
/// this device's history, else one `next`. Ten lookups a pass, one at a time.
pub(super) async fn find_songs(
    st: Arc<AppState>,
    ids: Vec<String>,
) -> Vec<(String, innertube::SongItem)> {
    let (mut out, mut asked) = (Vec::new(), 0);
    for id in ids {
        let song = match limusic_core::pages::heard(&st, &id) {
            Some(s) => Some(s),
            // shortcut: the rest wait for the next visit; a pacing gate if drafts number hundreds.
            None if asked < 10 => {
                asked += 1;
                limusic_core::pages::song(&st, &id).await
            }
            None => None,
        };
        out.extend(song.filter(|s| !s.title.is_empty()).map(|s| (id, s)));
    }
    out
}

/// Writes `song` into its draft so it is looked up once. On the UI thread, as the editor's own
/// writes are, so neither lands over the other; the lines and `savedAt` stay as they were.
pub(super) fn name_draft(st: &AppState, video_id: &str, song: &innertube::SongItem) {
    let Some(path) = draft_path(st, video_id) else { return };
    let text = std::fs::read_to_string(&path).ok();
    let Some(mut v) = text.and_then(|t| serde_json::from_str(&t).ok()) else { return };
    model::name(&mut v, &song.title, &song.artists, song.thumbnail.as_deref());
    let _ = write_draft(&path, &v.to_string());
}

pub(super) fn delete_draft(st: &AppState, video_id: &str) {
    if let Some(p) = draft_path(st, video_id) {
        let _ = std::fs::remove_file(p);
    }
}

thread_local! {
    /// The song the next editor page opens for, set by whoever opens it.
    static OPENING: std::cell::RefCell<Option<Song>> = const { std::cell::RefCell::new(None) };
    /// The submission a reviewer fixes on that page, with the song it is for.
    static OPENING_FIX: std::cell::RefCell<Option<(String, super::review::Fix)>> =
        const { std::cell::RefCell::new(None) };
}

/// Open the editor for `song` to fix a submission before approving it (`fix`), or with `None`
/// as a plain edit (a reported live lyric).
pub(super) fn open_to_fix(song: Song, fix: Option<super::review::Fix>, cx: &mut App) {
    OPENING_FIX.with_borrow_mut(|f| *f = fix.map(|x| (song.video_id.clone(), x)));
    open(song, cx);
}

/// Open the editor for `song`.
pub(super) fn open(song: Song, cx: &mut App) {
    let id = song.video_id.clone();
    OPENING.with_borrow_mut(|o| *o = Some(song));
    nav::go(Page::Editor(id), cx);
}

/// The song the page for `video_id` is for: the one asked for, the one playing, or the draft's.
pub(super) fn song_for(video_id: &str, st: &AppState, playback: &Playback) -> Option<Song> {
    if let Some(s) = OPENING.with_borrow_mut(|o| o.take()).filter(|s| s.video_id == video_id) {
        return Some(heard(s, st));
    }
    if let Some(s) = Song::playing(playback).filter(|s| s.video_id == video_id) {
        return Some(s);
    }
    read_draft(st, video_id).map(|d| heard(DraftInfo::of(d).song, st))
}

/// What this device last played the song as fills what its opener left out (`fill`).
fn heard(mut s: Song, st: &AppState) -> Song {
    let gaps =
        s.title.is_empty() || s.thumbnail.is_none() || s.album.is_none() || s.duration.is_none();
    if let Some(row) = gaps.then(|| limusic_core::pages::heard(st, &s.video_id)).flatten() {
        fill(&mut s, row);
    }
    s
}

/// The song's own row fills what its opener left out: a lyric from the service's list comes with
/// no cover, album or length, and the lyrics lookup matches on the last two.
fn fill(s: &mut Song, row: innertube::SongItem) {
    if s.title.is_empty() {
        s.title = row.title;
        s.artists = row.artists;
    }
    s.thumbnail = s.thumbnail.take().or(row.thumbnail);
    s.album = s.album.take().or(row.album);
    s.duration = s.duration.or(row.duration.as_deref().map(clock_secs).filter(|d| *d > 0.));
}
