//! The equalizer: ten sliders or free points on one graph, over the sound that is playing. A
//! correction for the listener's headphones goes under either, and the level over both is worked out
//! so that a boost never distorts. Every change is heard while it is being made.

use std::time::{Duration, Instant};

use gpui::{
    actions, canvas, div, point, prelude::*, px, relative, AnyElement, AnyView, App, Bounds,
    Context, CursorStyle, Div, Entity, FocusHandle, Focusable as _, FontWeight, HitboxBehavior,
    Hsla, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder,
    Pixels, Point, ScrollEvent, ScrollSource, StyleRefinement, Subscription, TouchDragEvent,
    TouchPhase, WeakEntity, Window,
};
use gpui_base::actions::Confirm;
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use gpui_component::popover::Popover;
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::switch::Switch;
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _};
use limusic_core::equalizer::{
    headroom, read_presets, Equalizer, Headphones, Preset, Shape, CENTRES, PRESETS_KEY, RANGE,
};
use limusic_core::rt;
use player::{Band, BandKind};

use super::tracks::Hi;
use super::widgets::{self, button, ghost, icon, icon_button};
use super::{motion, nav, toast};
use crate::i18n::{t, tf};
use crate::theme;

mod graph;
mod headphones;
mod presets;
mod spectrum;

use graph::Curve;
use headphones::Picker;
use presets::Tile;
use spectrum::Spectrum;

const WIDTH: f32 = 760.;
/// The levels' column at the graph's left, and the room at its right.
const GUTTER: f32 = 34.;
const EDGE: f32 = 16.;
/// The row of values and frequencies under it.
const SCALE_H: f32 = 40.;
/// The narrowest a preset's tile gets before the grid drops a column.
const TILE_MIN: f32 = 104.;
const NAME_MAX: usize = 80;
/// A click on "Hear the original" this short leaves it on; a longer one was a hold.
const TAP: Duration = Duration::from_millis(300);
/// How many changes can be taken back.
const PAST: usize = 100;
/// The level's slider, in dB.
const LEVELS: std::ops::RangeInclusive<f64> = -24. ..=12.;

const KEYS: &str = "Equalizer";
const GRAPH_KEYS: &str = "EqualizerGraph";
actions!(
    equalizer,
    [Raise, Lower, RaiseFine, LowerFine, Before, After, Remove, UndoChange, RedoChange]
);

/// The graph's keys. Bound, so that the app's own shortcuts leave the arrows to it (`keys.rs`).
pub fn init(cx: &mut App) {
    let graph = Some(GRAPH_KEYS);
    let (undo, redo) = if cfg!(target_os = "macos") {
        ("cmd-z", "cmd-shift-z")
    } else {
        ("ctrl-z", "ctrl-shift-z")
    };
    cx.bind_keys([
        KeyBinding::new("up", Raise, graph),
        KeyBinding::new("down", Lower, graph),
        KeyBinding::new("shift-up", RaiseFine, graph),
        KeyBinding::new("shift-down", LowerFine, graph),
        KeyBinding::new("left", Before, graph),
        KeyBinding::new("right", After, graph),
        KeyBinding::new("delete", Remove, graph),
        KeyBinding::new("backspace", Remove, graph),
        KeyBinding::new(undo, UndoChange, Some(KEYS)),
        KeyBinding::new(redo, RedoChange, Some(KEYS)),
    ]);
}

/// Whether the equalizer is on, for the tick in the ⋮ menus.
pub fn on(cx: &App) -> bool {
    nav::state(cx).equalizer().on
}

pub fn open(window: &mut Window, cx: &mut App) {
    let board = cx.new(|cx| Board::new(window, cx));
    // Views of their own: the dialog builds its title and foot again only with the window.
    let title = cx.new(|cx| Part::new(&board, title, cx));
    let foot = cx.new(|cx| Part::new(&board, foot, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        widgets::dialog(dialog, window, cx)
            .w(px(WIDTH))
            .title(title.clone())
            .child(board.clone())
            .footer(foot.clone())
    });
}

struct Part {
    board: Entity<Board>,
    draw: fn(&Entity<Board>, &App) -> AnyElement,
    _sub: Subscription,
}

impl Part {
    fn new(
        board: &Entity<Board>,
        draw: fn(&Entity<Board>, &App) -> AnyElement,
        cx: &mut Context<Self>,
    ) -> Self {
        Part { board: board.clone(), draw, _sub: cx.observe(board, |_, _, cx| cx.notify()) }
    }
}

impl Render for Part {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        (self.draw)(&self.board, cx)
    }
}

/// A drag on the graph.
struct Held {
    /// The thumb in the hand, or none while a line is drawn across the sliders.
    thumb: Option<usize>,
    was: Equalizer,
    last: Point<Pixels>,
    /// Where the hand is: ahead of the thumb, which keeps to its range and rests at 0.
    x: f32,
    db: f64,
    touch: bool,
}

/// What the graph last worked out, and from what.
struct Drawn {
    shape: Shape,
    pair: Option<Headphones>,
    mine: Curve,
    theirs: Option<Curve>,
    /// The highest level that cannot distort.
    clear: f64,
    /// The curve `mine` glides from.
    from: Option<(Curve, Instant)>,
}

/// The fields a picked thumb is typed into.
const HZ: usize = 0;
const DB: usize = 1;
const Q: usize = 2;

pub struct Board {
    eq: Equalizer,
    /// The player is taking a change; another came meanwhile.
    busy: bool,
    again: bool,
    picked: Option<usize>,
    over: Option<usize>,
    held: Option<Held>,
    drawn: Drawn,
    past: Vec<Equalizer>,
    undone: Vec<Equalizer>,
    /// The thumb the arrow keys or the wheel last moved, and when: a run of them is one change.
    run: Option<(usize, Instant)>,
    /// The shape left behind when the kind was switched, and what it became: switching straight
    /// back brings it back as it was.
    twin: Option<(Shape, Shape)>,
    level: Entity<SliderState>,
    /// What the level's slider started from, while it is in the hand.
    leveling: Option<Equalizer>,
    fields: [Entity<InputState>; 3],
    /// The thumb a field is being typed for: a click elsewhere picks another before the field ends.
    typing: [Option<usize>; 3],
    built_in: Vec<Tile>,
    /// `None`: what is stored could not be read, and saving is off to protect it.
    saved: Option<Vec<Tile>>,
    naming: bool,
    name: Entity<InputState>,
    original: bool,
    /// When "Hear the original" was pressed, until it is let go.
    pressed: Option<Instant>,
    pairs_open: bool,
    focus: FocusHandle,
    spectrum: Option<Entity<Spectrum>>,
    _subs: Vec<Subscription>,
}

impl Board {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let st = nav::state(cx);
        let eq = st.equalizer();
        let clear = headroom(&eq.bands());
        let at = eq.preamp.unwrap_or(clear) as f32;
        let level = cx.new(|_| {
            let (min, max) = (*LEVELS.start() as f32, *LEVELS.end() as f32);
            SliderState::new().min(min).max(max).step(0.1).default_value(at.clamp(min, max))
        });
        let fields: [_; 3] = std::array::from_fn(|_| cx.new(|cx| InputState::new(window, cx)));
        let name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("dialogs.tempo_pitch.preset_name"))
        });
        let mut subs = vec![
            cx.subscribe(&level, |this, _, ev: &SliderEvent, cx| match ev {
                SliderEvent::Change(v) => this.set_level(f64::from(v.start()), false, cx),
                SliderEvent::Release(v) => this.set_level(f64::from(v.start()), true, cx),
            }),
            cx.subscribe(&name, |this, _, ev: &InputEvent, cx| match ev {
                InputEvent::PressEnter { .. } => this.save(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.on_release(|this, cx| {
                let st = nav::state(cx);
                if this.original {
                    st.hear_original(false);
                }
                // Closed with something in the hand: it was heard, so it stays.
                if this.held.is_some() || this.leveling.is_some() {
                    st.set_equalizer(this.eq.clone(), true);
                }
            }),
        ];
        for (k, field) in fields.iter().enumerate() {
            subs.push(cx.subscribe_in(field, window, move |this, _, ev, window, cx| match ev {
                InputEvent::Focus => this.typing[k] = this.picked,
                InputEvent::PressEnter { .. } => this.typed(k, window, cx),
                InputEvent::Blur => {
                    this.typed(k, window, cx);
                    this.typing[k] = None;
                }
                _ => {}
            }));
        }
        cx.defer_in(window, |this, window, cx| window.focus(&this.focus, cx));
        let saved = read_presets(st.db.get_setting(PRESETS_KEY).as_deref())
            .map(|all| all.into_iter().map(|p| Tile::new(p.name, p.shape)).collect());
        Board {
            drawn: Drawn {
                mine: graph::curve(&eq.shape.bands()),
                theirs: eq.headphones.as_ref().map(|h| graph::curve(&h.bands)),
                shape: eq.shape.clone(),
                pair: eq.headphones.clone(),
                clear,
                from: None,
            },
            eq,
            busy: false,
            again: false,
            picked: None,
            over: None,
            held: None,
            past: Vec::new(),
            undone: Vec::new(),
            run: None,
            twin: None,
            level,
            leveling: None,
            fields,
            typing: [None; 3],
            built_in: presets::built_in(),
            saved,
            naming: false,
            name,
            original: false,
            pressed: None,
            pairs_open: false,
            focus: cx.focus_handle(),
            // Nothing but movement, so not for someone who asked for less of it.
            spectrum: (!motion::still(cx)).then(|| cx.new(Spectrum::new)),
            _subs: subs,
        }
    }

    // What changes it.

    /// Hand the equalizer to the player. A drag asks far more often than it can answer, so while it
    /// is at one change the rest wait as one, the latest; `save` is the end of a change.
    fn tell(&mut self, save: bool, cx: &mut Context<Self>) {
        cx.notify();
        self.again = self.busy && !save;
        if self.again {
            return;
        }
        self.busy = true;
        let job = nav::state(cx).set_equalizer(self.eq.clone(), save);
        super::topbar::relight(cx);
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if got.is_err() && this.eq.on {
                    // Said once, and off: it would be the same for every pixel of a drag.
                    (this.eq.on, this.held, this.again) = (false, None, false);
                    this.tell(true, cx);
                    toast::error(cx, t("dialogs.equalizer.unavailable"));
                } else if this.again {
                    this.tell(false, cx);
                }
            });
        })
        .detach();
    }

    /// Keep `was` to come back to, unless only the switch moved since.
    fn remember(&mut self, was: Equalizer) {
        if (Equalizer { on: self.eq.on, ..was.clone() }) != self.eq {
            self.past.push(was);
            self.past.drain(..self.past.len().saturating_sub(PAST));
            self.undone.clear();
        }
    }

    /// One finished change: heard, kept, and drawn as a glide from the curve before.
    fn change(&mut self, cx: &mut Context<Self>, with: impl FnOnce(&mut Equalizer)) {
        self.run = None;
        let (was, before) = (self.eq.clone(), self.curve(cx).0);
        with(&mut self.eq);
        if self.eq == was {
            return cx.notify();
        }
        if self.eq.shape != was.shape {
            self.drawn.from = Some((before, Instant::now()));
        }
        self.remember(was);
        self.tell(true, cx);
    }

    /// A new shape, which turns the equalizer on: nobody shapes a sound not to hear it.
    fn reshape(&mut self, shape: Shape, cx: &mut Context<Self>) {
        self.change(cx, |eq| {
            eq.on |= !shape.is_flat();
            eq.shape = shape;
        });
    }

    fn take_back(&mut self, cx: &mut Context<Self>) {
        let Some(to) = self.past.pop() else { return };
        self.undone.push(self.eq.clone());
        self.travel(to, cx);
    }

    fn do_again(&mut self, cx: &mut Context<Self>) {
        let Some(to) = self.undone.pop() else { return };
        self.past.push(self.eq.clone());
        self.travel(to, cx);
    }

    fn travel(&mut self, to: Equalizer, cx: &mut Context<Self>) {
        self.drawn.from = Some((self.curve(cx).0, Instant::now()));
        (self.held, self.run) = (None, None);
        self.eq = Equalizer { on: self.eq.on, ..to };
        self.unpick();
        self.tell(true, cx);
    }

    /// Lets go of a thumb that is no longer there.
    fn unpick(&mut self) {
        let n = graph::thumbs(&self.eq.shape).len();
        self.picked = self.picked.filter(|i| *i < n);
        self.over = None;
    }

    pub fn wear(&mut self, pair: Option<Headphones>, cx: &mut Context<Self>) {
        self.pairs_open = false;
        self.change(cx, |eq| {
            eq.on |= pair.is_some();
            eq.headphones = pair;
        });
    }

    fn switch_kind(&mut self, points: bool, cx: &mut Context<Self>) {
        let now = self.eq.shape.clone();
        if matches!(now, Shape::Points(_)) == points {
            return;
        }
        let next = match self.twin.take() {
            Some((left, became)) if became == now => left,
            _ if points => Shape::Points(graph::to_points(&now)),
            _ => Shape::Sliders(graph::to_sliders(&now)),
        };
        self.twin = Some((now, next.clone()));
        (self.picked, self.over) = (None, None);
        self.change(cx, |eq| eq.shape = next);
    }

    fn set_level(&mut self, db: f64, done: bool, cx: &mut Context<Self>) {
        let was = self.leveling.take().unwrap_or_else(|| self.eq.clone());
        self.eq.preamp = Some((db * 10.).round() / 10. + 0.);
        match done {
            true => self.remember(was),
            false => self.leveling = Some(was),
        }
        self.tell(done, cx);
    }

    fn hear(&mut self, original: bool, cx: &mut Context<Self>) {
        if self.original != original {
            self.original = original;
            nav::state(cx).hear_original(original);
            cx.notify();
        }
    }

    // The pointer.

    fn press(
        &mut self,
        at: Point<Pixels>,
        b: Bounds<Pixels>,
        clicks: usize,
        touch: bool,
        cx: &mut Context<Self>,
    ) {
        for k in [HZ, DB, Q] {
            self.take_typed(k, cx);
            self.typing[k] = None;
        }
        let size = (f32::from(b.size.width), f32::from(b.size.height));
        let (px_x, px_y) = (f32::from(at.x - b.left()), f32::from(at.y - b.top()));
        let (x, db) = (px_x / size.0, graph::db_at(px_y / size.1));
        let was = self.eq.clone();
        let hit = graph::hit(&self.eq.shape, (px_x, px_y), size);
        (self.run, self.drawn.from) = (None, None);
        let (thumb, (x, db)) = match (&mut self.eq.shape, hit) {
            (_, Some(i)) if clicks == 2 => {
                self.picked = Some(i);
                self.held = None;
                return self.set_gain(i, 0., cx);
            }
            // From where the thumb is, not where the pointer took it, so it does not jump.
            (shape, Some(i)) => (Some(i), graph::thumbs(shape)[i]),
            (Shape::Sliders(levels), None) => {
                graph::draw(levels, (x, db), (x, db), true);
                self.eq.on = true;
                (None, (x, db))
            }
            (Shape::Points(bands), None) if clicks == 2 && graph::gap(bands).is_some() => {
                bands.push(graph::point(graph::hz_at(x), db));
                self.eq.on = true;
                (Some(bands.len() - 1), (x, db))
            }
            (Shape::Points(_), None) => {
                self.picked = None;
                return cx.notify();
            }
        };
        self.picked = thumb.or_else(|| Some(graph::column(x)));
        self.over = self.picked;
        let changed = self.eq != was;
        self.held = Some(Held { thumb, was, last: at, x, db, touch });
        match changed {
            true => self.tell(false, cx),
            false => cx.notify(),
        }
    }

    /// The hand moved. `fine` slows it to a fifth, and lets a thumb stop just beside 0.
    fn drag(&mut self, at: Point<Pixels>, b: Bounds<Pixels>, fine: bool, cx: &mut Context<Self>) {
        let Some(held) = &mut self.held else { return };
        let k = if fine { 0.2 } else { 1. };
        let from = (held.x, held.db);
        held.x += (at.x - held.last.x) / b.size.width * k;
        held.db -= f64::from((at.y - held.last.y) / b.size.height * k) * 2. * graph::TOP;
        held.last = at;
        let to = (held.x, held.db);
        let was = self.eq.shape.clone();
        match (&mut self.eq.shape, held.thumb) {
            (Shape::Sliders(levels), Some(i)) => levels[i] = graph::tidy_db(to.1, !fine),
            (Shape::Sliders(levels), None) => {
                graph::draw(levels, from, to, !fine);
                self.picked = Some(graph::column(to.0));
            }
            (Shape::Points(bands), Some(i)) => {
                if let Some(band) = bands.get_mut(i) {
                    band.freq = graph::tidy_hz(graph::hz_at(to.0));
                    band.gain = graph::tidy_db(to.1, !fine);
                }
            }
            (Shape::Points(_), None) => {}
        }
        if self.eq.shape != was {
            self.eq.on = true;
            self.tell(false, cx);
        }
    }

    fn let_go(&mut self, cx: &mut Context<Self>) {
        let Some(held) = self.held.take() else { return };
        match self.eq != held.was {
            true => {
                self.remember(held.was);
                self.tell(true, cx);
            }
            false => cx.notify(),
        }
    }

    fn hover(&mut self, over: Option<usize>, cx: &mut Context<Self>) {
        if self.over != over {
            self.over = over;
            cx.notify();
        }
    }

    /// The wheel over a point makes it wider or narrower.
    fn widen(&mut self, i: usize, notches: f32, cx: &mut Context<Self>) {
        self.nudge(i, cx, |band| band.q = graph::tidy_q(band.q * 1.12f64.powf(f64::from(notches))));
    }

    // The keys and the fields.

    /// A small change to thumb `i`; a run of them comes back in one step.
    fn nudge(&mut self, i: usize, cx: &mut Context<Self>, with: impl FnOnce(&mut Band)) {
        let run = self.run.filter(|(at, when)| *at == i && when.elapsed() < Duration::from_secs(1));
        let mut shape = self.eq.shape.clone();
        match &mut shape {
            Shape::Sliders(levels) => {
                let mut band = graph::point(CENTRES[i], 0.);
                band.gain = levels[i];
                with(&mut band);
                levels[i] = band.gain;
            }
            Shape::Points(bands) => match bands.get_mut(i) {
                Some(band) => with(band),
                None => return,
            },
        }
        let steps = self.past.len();
        self.reshape(shape, cx);
        if run.is_some() {
            self.past.truncate(steps);
        }
        self.run = Some((i, Instant::now()));
    }

    fn set_gain(&mut self, i: usize, gain: f64, cx: &mut Context<Self>) {
        self.nudge(i, cx, |band| band.gain = graph::tidy_db(gain, false));
        self.run = None;
    }

    fn lift(&mut self, by: f64, cx: &mut Context<Self>) {
        match self.picked {
            Some(i) => self.nudge(i, cx, |band| band.gain = graph::tidy_db(band.gain + by, false)),
            None => self.walk(1, cx),
        }
    }

    /// To the next thumb up or down in frequency.
    fn walk(&mut self, by: isize, cx: &mut Context<Self>) {
        let thumbs = graph::thumbs(&self.eq.shape);
        let mut order: Vec<usize> = (0..thumbs.len()).collect();
        order.sort_by(|a, b| thumbs[*a].0.total_cmp(&thumbs[*b].0));
        let last = order.len().saturating_sub(1);
        let at = order.iter().position(|i| Some(*i) == self.picked);
        let to = at.map_or(0, |at| at.saturating_add_signed(by).min(last));
        self.picked = order.get(to).copied();
        cx.notify();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.picked else { return };
        let Shape::Points(mut bands) = self.eq.shape.clone() else {
            return self.set_gain(i, 0., cx);
        };
        if i < bands.len() {
            bands.remove(i);
            (self.picked, self.over, self.held) = (None, None, None);
            self.change(cx, |eq| eq.shape = Shape::Points(bands));
        }
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let Shape::Points(mut bands) = self.eq.shape.clone() else { return };
        let Some(hz) = graph::gap(&bands) else { return };
        bands.push(graph::point(hz, 0.));
        self.picked = Some(bands.len() - 1);
        self.change(cx, |eq| eq.shape = Shape::Points(bands));
    }

    fn band(&self, i: usize) -> Option<Band> {
        match &self.eq.shape {
            Shape::Sliders(l) => Some(Band { gain: *l.get(i)?, ..graph::point(CENTRES[i], 0.) }),
            Shape::Points(bands) => bands.get(i).copied(),
        }
    }

    fn picked_band(&self) -> Option<Band> {
        self.band(self.picked?)
    }

    /// Take what is typed in a field, for the thumb it was typed for.
    fn take_typed(&mut self, k: usize, cx: &mut Context<Self>) {
        let text = self.fields[k].read(cx).value();
        // A field left as it was is not a change: what it shows is rounded.
        let was = self.typing[k].and_then(|i| Some((i, self.band(i)?)));
        let was = was.filter(|(_, band)| text != field_text(band, k).as_str());
        if let Some(((i, _), n)) = was.zip(graph::typed(&text)) {
            self.nudge(i, cx, |band| match k {
                HZ => band.freq = graph::tidy_hz(n),
                DB => band.gain = graph::tidy_db(n, false),
                _ => band.q = graph::tidy_q(n),
            });
            self.run = None;
        }
    }

    fn typed(&mut self, k: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.take_typed(k, cx);
        let shown = self.picked_band().map(|b| field_text(&b, k)).unwrap_or_default();
        self.fields[k].update(cx, |f, cx| f.set_value(shown, window, cx));
    }

    // The presets.

    fn save(&mut self, cx: &mut Context<Self>) {
        let raw = self.name.read(cx).value();
        let name: String = raw.trim().chars().take(NAME_MAX).collect::<String>().trim().to_owned();
        let Some(saved) = &mut self.saved else { return };
        if name.is_empty() {
            return;
        }
        let tile = Tile::new(name, self.eq.shape.clone());
        match saved.iter().position(|p| same_name(&p.name, &tile.name)) {
            Some(i) => saved[i] = tile,
            None => saved.push(tile),
        }
        self.naming = false;
        self.store(cx);
    }

    /// Write what is heard now, the headphones' correction included, to a filter file where the
    /// listener picks.
    fn export(&self, cx: &mut Context<Self>) {
        let text = limusic_core::equalizer::write_filters(&self.eq);
        let dir = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| ".".into());
        let target = cx.prompt_for_new_path(&dir, Some("Limusic equalizer.txt"));
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = target.await else { return };
            let wrote = rt::spawn_blocking(move || std::fs::write(path, text)).await;
            cx.update(|cx| match wrote.map_err(|e| e.to_string()) {
                Ok(Ok(())) => toast::success(cx, t("dialogs.equalizer.export_done")),
                Ok(Err(e)) => toast::error(cx, e.to_string()),
                Err(e) => toast::error(cx, e),
            });
        })
        .detach();
    }

    fn forget(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(saved) = &mut self.saved {
            saved.retain(|p| p.name != name);
            self.store(cx);
        }
    }

    fn store(&self, cx: &mut Context<Self>) {
        if let Some(saved) = &self.saved {
            let all: Vec<Preset> = saved
                .iter()
                .map(|p| Preset { name: p.name.clone(), shape: p.shape.clone() })
                .collect();
            nav::state(cx).db.set_setting(PRESETS_KEY, &serde_json::json!(all).to_string());
        }
        cx.notify();
    }

    // What it looks like.

    /// The level over everything, without working it out on every draw.
    fn level(&self) -> f64 {
        self.eq.preamp.unwrap_or(self.drawn.clear)
    }

    /// Bring the curves to the equalizer, once a draw however often it moved since.
    fn catch_up(&mut self) {
        let d = &mut self.drawn;
        let (shape, pair) = (d.shape != self.eq.shape, d.pair != self.eq.headphones);
        if shape {
            d.shape = self.eq.shape.clone();
            d.mine = graph::curve(&d.shape.bands());
        }
        if pair {
            d.pair = self.eq.headphones.clone();
            d.theirs = d.pair.as_ref().map(|h| graph::curve(&h.bands));
        }
        if shape || pair {
            d.clear = headroom(&self.eq.bands());
        }
    }

    /// The curve as it is drawn now, and whether it is still on its way.
    fn curve(&self, cx: &App) -> (Curve, bool) {
        let mine = &self.drawn.mine;
        let Some((from, since)) = self.drawn.from.as_ref().filter(|_| !motion::still(cx)) else {
            return (mine.clone(), false);
        };
        let p = since.elapsed().as_secs_f32() / motion::slow(cx).as_secs_f32();
        if p >= 1. {
            return (mine.clone(), false);
        }
        let k = motion::moving(cx).sample(p);
        (from.iter().zip(mine.iter()).map(|(a, b)| motion::lerp(*a, *b, k)).collect(), true)
    }

    /// The fields and the level's slider show the equalizer, except the one in the hand.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self.picked_band();
        for k in [HZ, DB, Q] {
            let text = picked.map(|b| field_text(&b, k)).unwrap_or_default();
            let field = self.fields[k].clone();
            // A field just left holds what was typed until its `Blur`, which comes after this draw.
            let typing = field.focus_handle(cx).is_focused(window) || self.typing[k].is_some();
            if !typing && field.read(cx).value() != text.as_str() {
                field.update(cx, |f, cx| f.set_value(text, window, cx));
            }
        }
        let at = self.level().clamp(*LEVELS.start(), *LEVELS.end()) as f32;
        if self.leveling.is_none() && (self.level.read(cx).value().start() - at).abs() > 0.05 {
            self.level.update(cx, |s, cx| s.set_value(at, window, cx));
        }
    }
}

fn field_text(band: &Band, k: usize) -> String {
    match k {
        HZ => graph::hz_text(band.freq),
        DB => format!("{} dB", graph::db_text(band.gain)),
        _ => graph::figure(band.q, 2),
    }
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Two shapes that sound the same to someone picking a preset: flat is flat, of either kind.
fn same_shape(a: &Shape, b: &Shape) -> bool {
    a == b || (a.is_flat() && b.is_flat())
}

fn title(board: &Entity<Board>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (primary, muted) = (theme.primary, theme.muted_foreground);
    let turn = board.downgrade();
    div()
        .flex()
        .items_center()
        .gap_3()
        // Clear of the dialog's own cross.
        .pr(px(28.))
        .child(
            div()
                .size(px(40.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::radius_xl())
                .bg(primary.opacity(0.1))
                .child(icon("AudioLinesIcon").size(px(20.)).text_color(primary)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .font_family(theme::heading())
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("dialogs.equalizer.title")),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(muted)
                        .child(t("dialogs.equalizer.desc")),
                ),
        )
        .child(div().flex_none().child(
            Switch::new("eq-on").checked(board.read(cx).eq.on).on_click(move |on, _, cx| {
                let on = *on;
                let _ = turn.update(cx, |b, cx| {
                    b.hear(false, cx);
                    b.change(cx, |eq| eq.on = on);
                });
            }),
        ))
        .into_any_element()
}

fn foot(board: &Entity<Board>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let b = board.read(cx);
    let (flat, original, on) = (b.eq.shape.is_flat() && b.eq.preamp.is_none(), b.original, b.eq.on);
    let (reset, press, click, out) =
        (board.downgrade(), board.downgrade(), board.downgrade(), board.downgrade());
    div()
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .child(
            button("eq-reset")
                .custom(ghost(theme.foreground, cx))
                .flex_none()
                .icon(Icon::new(Hi("ArrowTurnBackwardIcon")))
                .label(t("common.reset"))
                .px_3()
                .disabled(flat)
                .when(flat, |b| b.cursor_default())
                .on_click(move |_, _, cx| {
                    let _ = reset.update(cx, |b, cx| {
                        b.picked = None;
                        b.change(cx, |eq| {
                            eq.preamp = None;
                            eq.shape = match eq.shape {
                                Shape::Sliders(_) => Shape::FLAT,
                                Shape::Points(_) => Shape::Points(Vec::new()),
                            };
                        });
                    });
                }),
        )
        .child(
            div()
                .min_w_0()
                // Let go of outside the button: it is a hold all the same.
                .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                    let _ = out.update(cx, |b, cx| {
                        if b.pressed.take().is_some() {
                            b.hear(false, cx);
                        }
                    });
                })
                .child(
                    button("eq-original")
                        .custom(ghost(theme.foreground, cx))
                        .when(original, |b| b.bg(theme.primary.opacity(0.25)))
                        .icon(Icon::new(Hi("EarIcon")))
                        .label(t("dialogs.equalizer.original"))
                        .tooltip(t("dialogs.equalizer.original_hint"))
                        .px_3()
                        .disabled(!on)
                        .when(!on, |b| b.cursor_default())
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            let _ = press.update(cx, |b, cx| {
                                // Pressed while it is on already: the click turns it off.
                                b.pressed = (!b.original).then(Instant::now);
                                b.hear(true, cx);
                            });
                        })
                        .on_click(move |ev, _, cx| {
                            let by_mouse = !ev.is_keyboard();
                            let _ = click.update(cx, |b, cx| {
                                let stay = match b.pressed.take() {
                                    Some(since) => since.elapsed() < TAP,
                                    // No press seen before it: a key, or a finger's tap.
                                    None => !b.original && !by_mouse,
                                };
                                b.hear(stay, cx);
                            });
                        }),
                ),
        )
        .child(div().flex_1())
        .child(
            button("eq-done")
                .primary()
                .flex_none()
                .label(t("common.done"))
                .px_3()
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .into_any_element()
}

impl Board {
    /// What the graph is made of, under the thumbs.
    fn canvas(&self, curve: Curve, ink: Ink) -> impl IntoElement {
        let theirs = self.drawn.theirs.clone();
        let sliders = matches!(self.eq.shape, Shape::Sliders(_));
        // The picked point's own part in the sum.
        let own = self.picked_band().filter(|_| !sliders).map(|b| graph::curve(&[b]));
        canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                rules(b, sliders, ink, window);
                if let Some(own) = &own {
                    paint_fill(own, b, ink.accent.opacity(0.14), window);
                }
                paint_fill(&curve, b, ink.accent.opacity(0.16), window);
                if let Some(theirs) = &theirs {
                    let line = PathBuilder::stroke(px(1.5)).dash_array(&[px(4.), px(4.)]);
                    paint_line(theirs, b, line, ink.text.opacity(0.45), window);
                }
                paint_line(&curve, b, PathBuilder::stroke(px(2.5)), ink.accent, window);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// Takes the pointer over the graph, and wherever it goes with a thumb in its hand: a pen's or a
    /// finger's too, which GPUI sends as `TouchDragEvent` (D107).
    fn listener(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let points = matches!(self.eq.shape, Shape::Points(_));
        let cursor = match (self.held.is_some(), self.over.is_some(), points) {
            (true, _, true) => CursorStyle::ClosedHand,
            (false, true, true) => CursorStyle::OpenHand,
            (_, true, false) => CursorStyle::ResizeUpDown,
            (_, _, false) => CursorStyle::Crosshair,
            _ => CursorStyle::Arrow,
        };
        canvas(
            |b, window, _| window.insert_hitbox(b, HitboxBehavior::Normal),
            move |b, hitbox, window, _| {
                window.set_cursor_style(cursor, &hitbox);
                listen(view, b, hitbox, window)
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    fn thumb(
        &self,
        i: usize,
        (x, db): (f32, f64),
        ink: Ink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let held = self.held.as_ref().is_some_and(|h| h.thumb == Some(i));
        let mut ease = |name, on| {
            let id = motion::key(("eq-thumb", i), name);
            motion::follow(id, on, motion::HOVER, motion::hover_curve(), true, window, cx)
        };
        let grown = ease("grown", held || self.over == Some(i));
        let halo = ease("halo", self.picked == Some(i));
        // Material You's sliders have a bar for a thumb (D130), which lies across an upright one.
        let bar = theme::extra(cx).material && matches!(self.eq.shape, Shape::Sliders(_));
        let (w, h) = match bar {
            true => (24. + 4. * grown, 8. + grown),
            false => (15. + 3. * grown, 15. + 3. * grown),
        };
        let centred = |w: f32, h: f32| {
            div().absolute().left(px(-w / 2.)).top(px(-h / 2.)).w(px(w)).h(px(h)).rounded_full()
        };
        div()
            .absolute()
            .left(relative(x))
            .top(relative(graph::y_of(db)))
            .size(px(0.))
            .child(centred(w + 14., h + 14.).bg(ink.accent.opacity(0.22 * halo)))
            .child(centred(w, h).bg(ink.accent).border_2().border_color(ink.card))
    }

    /// What the thumb under the pointer is at, beside it.
    fn bubble(&self, cx: &App) -> Option<Div> {
        let held = self.held.as_ref().and_then(|h| h.thumb);
        let (i, text) = match &self.eq.shape {
            Shape::Sliders(l) => {
                let i = held?;
                (i, format!("{} dB", graph::db_text(l[i])))
            }
            Shape::Points(bands) => {
                let i = held.or(self.over)?;
                let b = bands.get(i)?;
                (i, format!("{} · {} dB", graph::hz_text(b.freq), graph::db_text(b.gain)))
            }
        };
        let (x, db) = *graph::thumbs(&self.eq.shape).get(i)?;
        let y = graph::y_of(db);
        let theme = cx.theme();
        // Over the thumb, or under it where the graph ends.
        let off = if y < 0.2 { 18. } else { -42. };
        Some(
            div()
                .absolute()
                .left(relative(x))
                .top(relative(y))
                .w(px(0.))
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .mt(px(off))
                        .flex_none()
                        .whitespace_nowrap()
                        .rounded(theme::radius_md())
                        .border_1()
                        .border_color(theme.border)
                        .bg(Hsla { a: 1., ..theme.popover })
                        .px_2()
                        .py(px(3.))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(text),
                ),
        )
    }

    /// Under the graph: each slider's level over its frequency, or the frequencies alone.
    fn scale(&self, cx: &App) -> Div {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let mark = |hz: f64, level: Option<(f64, bool)>| {
            div()
                .absolute()
                .top_0()
                .left(relative(graph::x_of(hz)))
                .w(px(0.))
                .h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .children(level.map(|(db, picked)| {
                    let ink = if db == 0. && !picked { muted } else { fg };
                    div()
                        .whitespace_nowrap()
                        .px_1p5()
                        .rounded_full()
                        // A wash and not the accent as text, which is dim on a dark card.
                        .when(picked, |d| d.bg(theme.primary.opacity(0.25)))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink)
                        .child(graph::db_text(db))
                }))
                .child(
                    div()
                        .whitespace_nowrap()
                        .text_size(px(10.))
                        .text_color(muted)
                        .child(graph::hz_label(hz)),
                )
        };
        let row = div().relative().h(px(SCALE_H)).ml(px(GUTTER)).mr(px(EDGE));
        match &self.eq.shape {
            Shape::Sliders(l) => row.children(
                (0..CENTRES.len()).map(|i| mark(CENTRES[i], Some((l[i], self.picked == Some(i))))),
            ),
            Shape::Points(_) => row.children(OCTAVE_MARKS.map(|hz| mark(hz, None))),
        }
    }

    fn graph(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // As tall as leaves every preset in view (588 px is all the rest of the dialog at its full
        // width), and in the smallest window the first row of them, so they are known to be there.
        let tall = (f32::from(super::page_size(window).height) - 588.).clamp(150., 280.);
        let (curve, moving) = self.curve(cx);
        if moving {
            window.request_animation_frame();
        }
        let lit = self.eq.on && !self.original;
        let lit = motion::follow(
            "eq-lit",
            lit,
            motion::normal(cx),
            motion::moving(cx),
            false,
            window,
            cx,
        );
        let theme = cx.theme();
        let card = theme::extra(cx).card;
        let ink = Ink {
            // Off, the graph is there to be read and taken hold of, but it is not what is heard.
            accent: motion::mix(theme.muted_foreground.opacity(0.7), theme.primary, lit),
            text: theme.foreground,
            card: Hsla { a: 1., ..card },
        };
        let (muted, border) = (theme.muted_foreground, theme.border);
        let focused = self.focus.is_focused(window) && window.last_input_was_keyboard();
        let edge = if focused { theme.ring } else { border };
        let mut thumbs = graph::thumbs(&self.eq.shape);
        if moving && matches!(self.eq.shape, Shape::Sliders(_)) {
            // On the curve while it glides, as they are when it rests.
            for (x, db) in &mut thumbs {
                *db = f64::from(graph::level_at(&curve, *x));
            }
        }
        let thumbs: Vec<_> = thumbs
            .into_iter()
            .enumerate()
            .map(|(i, at)| self.thumb(i, at, ink, window, cx))
            .collect();
        let levels = [RANGE, RANGE / 2., 0., -RANGE / 2., -RANGE].map(|db| {
            let text = if db == 0. { "0".into() } else { graph::db_text(db).replace(".0", "") };
            div()
                .absolute()
                .left_0()
                .w(px(GUTTER - 8.))
                .top(px(graph::y_of(db) * tall - 7.))
                .text_right()
                .text_size(px(10.))
                .line_height(px(14.))
                .text_color(muted)
                .child(text)
        });
        let listener = self.listener(cx);
        div()
            .id("eq-graph")
            .track_focus(&self.focus)
            .key_context(GRAPH_KEYS)
            .on_action(cx.listener(|this, _: &Raise, _, cx| this.lift(0.5, cx)))
            .on_action(cx.listener(|this, _: &Lower, _, cx| this.lift(-0.5, cx)))
            .on_action(cx.listener(|this, _: &RaiseFine, _, cx| this.lift(0.1, cx)))
            .on_action(cx.listener(|this, _: &LowerFine, _, cx| this.lift(-0.1, cx)))
            .on_action(cx.listener(|this, _: &Before, _, cx| this.walk(-1, cx)))
            .on_action(cx.listener(|this, _: &After, _, cx| this.walk(1, cx)))
            .on_action(cx.listener(|this, _: &Remove, _, cx| this.remove(cx)))
            .rounded(theme::radius_xl())
            .border_1()
            .border_color(edge)
            .bg(card)
            .child(
                div().relative().h(px(tall)).children(levels).child(
                    div()
                        .absolute()
                        .top_0()
                        .left(px(GUTTER))
                        .right(px(EDGE))
                        .h_full()
                        .children(self.spectrum.clone().map(|s| {
                            AnyView::from(s).cached(
                                StyleRefinement::default().absolute().top_0().left_0().size_full(),
                            )
                        }))
                        .child(self.canvas(curve, ink))
                        .children(thumbs)
                        .child(listener)
                        .children(self.bubble(cx)),
                ),
            )
            .child(self.scale(cx))
            .into_any_element()
    }

    /// A value typed or read, on an underline (never a boxed field: it sits in a line of words).
    fn field(&self, k: usize, label: Option<&str>, w: f32, cx: &App) -> Div {
        let theme = cx.theme();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .children(label.map(|key| {
                div().flex_none().text_xs().text_color(theme.muted_foreground).child(t(key))
            }))
            .child(
                div().w(px(w)).flex_none().border_b_1().border_color(theme.border).child(
                    Input::new(&self.fields[k])
                        .appearance(false)
                        .h(px(22.))
                        .px_0()
                        .py_0()
                        .text_xs()
                        .line_height(px(22.)),
                ),
            )
    }

    /// The picked thumb's exact values, or what the graph can do while none is picked.
    fn strip(&self, w: f32, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let row = div()
            .min_h(px(32.))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap_x_4()
            .gap_y_2();
        let hint =
            |key: &str| div().min_w_0().text_center().text_xs().text_color(muted).child(t(key));
        let points = matches!(self.eq.shape, Shape::Points(_));
        let Some(band) = self.picked_band() else {
            let full = matches!(&self.eq.shape, Shape::Points(b) if graph::gap(b).is_none());
            return row
                .child(hint(match points {
                    true => "dialogs.equalizer.points_hint",
                    false => "dialogs.equalizer.sliders_hint",
                }))
                .when(points && !full, |d| {
                    d.child(
                        button("eq-add")
                            .outline()
                            .small()
                            .flex_none()
                            .icon(Icon::new(Hi("Add01Icon")))
                            .label(t("dialogs.equalizer.add_point"))
                            .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
                    )
                });
        };
        // "125 Hz" and "+6.0 dB" say what they are where there is no room for the words.
        let word = |key: &'static str| (w > 640. || !points).then_some(key);
        let gain = self.field(DB, word("dialogs.equalizer.gain"), 58., cx);
        if !points {
            return row
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(graph::hz_text(band.freq)),
                )
                .child(gain);
        }
        let kinds = [BandKind::LowShelf, BandKind::Peak, BandKind::HighShelf];
        let names = [
            "dialogs.equalizer.low_shelf",
            "dialogs.equalizer.peak",
            "dialogs.equalizer.high_shelf",
        ];
        row.child(
            div().flex_none().child(
                TabBar::new("eq-band-kind")
                    .segmented()
                    .small()
                    .selected_index(kinds.iter().position(|k| *k == band.kind).unwrap_or(1))
                    .on_click(cx.listener(move |this, ix: &usize, _, cx| {
                        let (Some(i), kind) = (this.picked, kinds[*ix]) else { return };
                        this.nudge(i, cx, |band| band.kind = kind);
                        this.run = None;
                    }))
                    .children(names.map(|n| Tab::new().cursor_pointer().label(t(n)))),
            ),
        )
        .child(
            // One piece, so a narrow window never leaves the bin on a line of its own.
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_x_4()
                .child(self.field(HZ, word("dialogs.equalizer.frequency"), 58., cx))
                .child(gain)
                .child(self.field(Q, Some("dialogs.equalizer.width"), 34., cx))
                .child(
                    icon_button(
                        "eq-remove",
                        "Delete02Icon",
                        15.,
                        t("dialogs.equalizer.remove_point"),
                        muted,
                        cx,
                        cx.listener(|this, _, _, cx| this.remove(cx)),
                    )
                    .custom(widgets::danger_icon(muted, cx))
                    .flex_none()
                    .size(px(28.)),
                ),
        )
    }

    /// The kinds, the way back, and the headphones.
    fn tools(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (fg, muted, primary) = (theme.foreground, theme.muted_foreground, theme.primary);
        let step = |id: &'static str, mark, key: &str, some: bool| {
            icon_button(
                id,
                mark,
                16.,
                t(key),
                muted,
                cx,
                cx.listener(move |this, _, _, cx| match id {
                    "eq-undo" => this.take_back(cx),
                    "eq-export" => this.export(cx),
                    _ => this.do_again(cx),
                }),
            )
            .flex_none()
            .disabled(!some)
            .when(!some, |b| b.cursor_default())
        };
        let flat = self.eq.shape.is_flat() && self.eq.headphones.is_none();
        let pair = self.eq.headphones.as_ref().map(|h| h.name.clone());
        let worn = pair.is_some();
        let (view, open) = (cx.entity().downgrade(), cx.entity().downgrade());
        let pairs = Popover::new("eq-pairs")
            .anchor(gpui::Anchor::TopRight)
            .open(self.pairs_open)
            .on_open_change(move |on, _, cx| {
                let on = *on;
                let _ = open.update(cx, |this, cx| {
                    this.pairs_open = on;
                    cx.notify();
                });
            })
            .trigger(
                button("eq-pairs-btn")
                    .outline()
                    .when(worn, |b| b.bg(primary.opacity(0.08)).border_color(primary.opacity(0.4)))
                    .px_3()
                    .max_w_full()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                icon("HeadphonesIcon").size_4().flex_none().text_color(if worn {
                                    primary
                                } else {
                                    fg
                                }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(pair.unwrap_or(t("dialogs.equalizer.headphones"))),
                            )
                            .child(
                                icon("ArrowDown01Icon").size(px(14.)).flex_none().text_color(muted),
                            ),
                    ),
            )
            .w(px(headphones::PANEL_W))
            .p_0()
            .rounded(theme::radius_xl())
            .content(move |_, window, cx| {
                let view = view.clone();
                window.use_keyed_state("eq-picker", cx, |window, cx| Picker::new(view, window, cx))
            });
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div().flex_none().child(
                    TabBar::new("eq-kind")
                        .segmented()
                        .small()
                        .selected_index(matches!(self.eq.shape, Shape::Points(_)) as usize)
                        .on_click(
                            cx.listener(|this, ix: &usize, _, cx| this.switch_kind(*ix == 1, cx)),
                        )
                        .child(Tab::new().cursor_pointer().label(t("dialogs.equalizer.sliders")))
                        .child(Tab::new().cursor_pointer().label(t("dialogs.equalizer.points"))),
                ),
            )
            .child(step("eq-undo", "Undo02Icon", "lyrics_editor.undo", !self.past.is_empty()))
            .child(step("eq-redo", "Redo02Icon", "lyrics_editor.redo", !self.undone.is_empty()))
            .child(step("eq-export", "FileExportIcon", "dialogs.equalizer.export", !flat))
            .child(div().flex_1().min_w_0().flex().justify_end().child(pairs))
    }

    /// The level over everything: worked out, or set by hand.
    fn preamp(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let auto = self.eq.preamp.is_none();
        let level = self.level();
        // Louder than the highest boost leaves room for.
        let hot = self.eq.on && level > self.drawn.clear + 0.05;
        let tip = |key: &'static str| {
            move |window: &mut Window, cx: &mut App| {
                gpui_component::tooltip::Tooltip::new(t(key)).build(window, cx)
            }
        };
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .id("eq-preamp")
                    .flex_none()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(fg)
                    .tooltip(tip("dialogs.equalizer.preamp_hint"))
                    .child(t("dialogs.equalizer.preamp")),
            )
            .child(widgets::slider("eq-level", &self.level, false, true, cx))
            .child(
                div()
                    .id("eq-level-text")
                    .flex_none()
                    .min_w(px(76.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1()
                    .text_xs()
                    .text_color(if hot { theme.warning } else { muted })
                    .when(hot, |d| {
                        d.tooltip(tip("dialogs.equalizer.may_distort")).child(
                            icon("Alert02Icon").size(px(13.)).flex_none().text_color(theme.warning),
                        )
                    })
                    .child(
                        div().whitespace_nowrap().child(format!("{} dB", graph::db_text(level))),
                    ),
            )
            .child(
                widgets::chip("eq-auto", t("dialogs.equalizer.auto"), auto, cx)
                    .h(px(26.))
                    .px(px(10.))
                    .text_xs()
                    .tooltip(t("dialogs.equalizer.preamp_hint"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let keep = (this.level() * 10.).round() / 10. + 0.;
                        this.change(cx, |eq| {
                            eq.preamp = match auto {
                                true => Some(keep.clamp(*LEVELS.start(), *LEVELS.end())),
                                false => None,
                            }
                        })
                    })),
            )
    }

    fn tiles(&self, cols: u16, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let mut grid = div().grid().grid_cols(cols).gap_2();
        for (i, tile) in self.built_in.iter().enumerate() {
            let shape = tile.shape.clone();
            grid = grid.child(presets::face(
                ("eq-preset", i).into(),
                t(&tile.name),
                tile.curve.clone(),
                same_shape(&self.eq.shape, &tile.shape),
                cx.listener(move |this, _, _, cx| this.choose(shape.clone(), cx)),
            ));
        }
        for (i, tile) in self.saved.iter().flatten().enumerate() {
            let (shape, name) = (tile.shape.clone(), tile.name.clone());
            let group = gpui::SharedString::from(format!("eq-saved-{i}"));
            let face = presets::face(
                ("eq-saved", i).into(),
                tile.name.clone(),
                tile.curve.clone(),
                self.eq.shape == tile.shape,
                cx.listener(move |this, _, _, cx| this.choose(shape.clone(), cx)),
            );
            let label = tf("dialogs.tempo_pitch.preset_delete", &[("name", &name)]);
            // Beside the tile rather than in it: a click on the cross is not one on the preset.
            grid = grid.child(
                div().relative().min_w_0().group(group.clone()).child(face).child(
                    div()
                        .id(("eq-forget", i))
                        .absolute()
                        .top(px(3.))
                        .right(px(3.))
                        .opacity(0.)
                        .group_hover(group, |s| s.opacity(1.))
                        .child(
                            icon_button(
                                ("eq-forget-btn", i),
                                "Cancel01Icon",
                                12.,
                                label,
                                muted,
                                cx,
                                cx.listener(move |this, _, _, cx| this.forget(&name, cx)),
                            )
                            .custom(widgets::danger_icon(muted, cx))
                            .size(px(20.)),
                        ),
                ),
            );
        }
        let kept = self.built_in.iter().any(|p| same_shape(&p.shape, &self.eq.shape))
            || self.saved.iter().flatten().any(|p| p.shape == self.eq.shape);
        let name = self.name.read(cx).value().trim().to_owned();
        let taken = self.naming && self.saved.iter().flatten().any(|p| same_name(&p.name, &name));
        let note = |key: &str, ink| div().mt_2().px_1().text_xs().text_color(ink).child(t(key));
        div()
            .child(grid.child(self.save_tile(kept || self.saved.is_none(), cx)))
            .when(taken, |d| d.child(note("dialogs.tempo_pitch.preset_duplicate", muted)))
            .when(self.saved.is_none(), |d| {
                d.child(note("dialogs.tempo_pitch.preset_load_error", danger))
            })
    }

    fn choose(&mut self, shape: Shape, cx: &mut Context<Self>) {
        self.picked = None;
        self.reshape(shape, cx);
    }

    /// The last tile keeps the shape on the graph; pressed, it asks for the name in its own place.
    fn save_tile(&self, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, border) = (theme.foreground, theme.muted_foreground, theme.border);
        let tile = |d: Div| {
            d.w_full()
                .min_w_0()
                .min_h(px(58.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_1()
                .rounded(theme::radius_lg())
                .border_1()
                .border_dashed()
                .px_2()
        };
        if self.naming {
            return tile(div())
                .border_color(theme.primary)
                // Escape backs out of the name, not out of the dialog.
                .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                    cx.stop_propagation();
                    this.naming = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div().flex_1().min_w_0().border_b_1().border_color(border).child(
                                Input::new(&self.name)
                                    .appearance(false)
                                    .h(px(24.))
                                    .px_0()
                                    .py_0()
                                    .text_xs(),
                            ),
                        )
                        .child(
                            icon_button(
                                "eq-save-name",
                                "Tick02Icon",
                                14.,
                                t("common.save"),
                                theme.primary,
                                cx,
                                cx.listener(|this, _, _, cx| this.save(cx)),
                            )
                            .flex_none()
                            .size(px(24.)),
                        ),
                )
                .into_any_element();
        }
        let view = cx.entity().downgrade();
        let tip = t(match off {
            true => "dialogs.tempo_pitch.preset_save_none",
            false => "dialogs.tempo_pitch.preset_save_hint",
        });
        motion::hovered("eq-save", move |h, _, _| {
            let k = if off { 0. } else { h.t };
            let ink = motion::mix(muted, fg, k);
            let el = tile(div())
                .id("eq-save")
                .border_color(motion::mix(border, fg.opacity(0.25), k))
                .when(off, |d| d.opacity(0.5))
                .when(!off, |d| {
                    d.cursor_pointer().on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.naming = true;
                            this.name.update(cx, |i, cx| {
                                i.set_value("", window, cx);
                                i.focus(window, cx);
                            });
                            cx.notify();
                        });
                    })
                })
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .child(icon("BookmarkAdd02Icon").size_4().flex_none().text_color(ink))
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_center()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ink)
                        .child(t("dialogs.tempo_pitch.preset_save")),
                );
            h.track(el).into_any_element()
        })
        .into_any_element()
    }
}

/// The frequencies marked under the points: no slider stands there to name them.
const OCTAVE_MARKS: [f64; 10] = [20., 50., 100., 200., 500., 1e3, 2e3, 5e3, 1e4, 2e4];

#[derive(Clone, Copy)]
struct Ink {
    accent: Hsla,
    text: Hsla,
    card: Hsla,
}

/// The graph's lines: a level every 6 dB, and a track for each slider or a line for each mark.
fn rules(b: Bounds<Pixels>, sliders: bool, ink: Ink, window: &mut Window) {
    let mut bar = |x: Pixels, y: Pixels, w: Pixels, h: Pixels, a: f32| {
        let at = Bounds::new(point(x, y), gpui::size(w, h));
        window.paint_quad(gpui::fill(at, ink.text.opacity(a)));
    };
    for db in [RANGE, RANGE / 2., 0., -RANGE / 2., -RANGE] {
        let y = b.top() + b.size.height * graph::y_of(db);
        bar(b.left(), y, b.size.width, px(1.), if db == 0. { 0.18 } else { 0.05 });
    }
    if sliders {
        let (top, foot) = (graph::y_of(RANGE), graph::y_of(-RANGE));
        for hz in CENTRES {
            let x = b.left() + b.size.width * graph::x_of(hz);
            let y = b.top() + b.size.height * top;
            bar(x - px(1.), y, px(2.), b.size.height * (foot - top), 0.1);
        }
    } else {
        for hz in &OCTAVE_MARKS[1..OCTAVE_MARKS.len() - 1] {
            let x = b.left() + b.size.width * graph::x_of(*hz);
            bar(x, b.top(), px(1.), b.size.height, 0.05);
        }
    }
}

/// Where `curve` runs in `b`, kept within it: a correction may go past what the graph shows.
fn run_of(curve: &[f32], b: Bounds<Pixels>) -> impl Iterator<Item = Point<Pixels>> + '_ {
    let last = (curve.len() - 1) as f32;
    curve.iter().enumerate().map(move |(i, db)| {
        let y = graph::y_of(f64::from(*db)).clamp(0., 1.);
        point(b.left() + b.size.width * (i as f32 / last), b.top() + b.size.height * y)
    })
}

fn paint_line(
    curve: &[f32],
    b: Bounds<Pixels>,
    mut line: PathBuilder,
    ink: Hsla,
    window: &mut Window,
) {
    for (i, at) in run_of(curve, b).enumerate() {
        match i {
            0 => line.move_to(at),
            _ => line.line_to(at),
        }
    }
    if let Ok(line) = line.build() {
        window.paint_path(line, ink);
    }
}

/// The room between the curve and 0.
fn paint_fill(curve: &[f32], b: Bounds<Pixels>, ink: Hsla, window: &mut Window) {
    let mut area = PathBuilder::fill();
    area.move_to(point(b.left(), b.center().y));
    run_of(curve, b).for_each(|at| area.line_to(at));
    area.line_to(point(b.right(), b.center().y));
    area.close();
    if let Ok(area) = area.build() {
        window.paint_path(area, ink);
    }
}

fn listen(view: WeakEntity<Board>, b: Bounds<Pixels>, hitbox: gpui::Hitbox, window: &mut Window) {
    let (hit, v) = (hitbox.clone(), view.clone());
    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
        if !phase.bubble() || ev.button != MouseButton::Left || !hit.is_hovered(window) {
            return;
        }
        cx.stop_propagation();
        let _ = v.update(cx, |this, cx| {
            window.focus(&this.focus, cx);
            this.press(ev.position, b, ev.click_count, false, cx);
        });
    });
    let (hit, v) = (hitbox.clone(), view.clone());
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
        if !phase.bubble() {
            return;
        }
        let _ = v.update(cx, |this, cx| match &this.held {
            // Let go of outside the window, which never says so.
            Some(h) if !h.touch && ev.pressed_button.is_none() => this.let_go(cx),
            Some(h) if !h.touch => this.drag(ev.position, b, ev.modifiers.shift, cx),
            Some(_) => {}
            None => {
                let at = ev.position - b.origin;
                let size = (f32::from(b.size.width), f32::from(b.size.height));
                let over = hit
                    .is_hovered(window)
                    .then(|| graph::hit(&this.eq.shape, (f32::from(at.x), f32::from(at.y)), size));
                this.hover(over.flatten(), cx);
            }
        });
    });
    let v = view.clone();
    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
        if phase.bubble() && ev.button == MouseButton::Left {
            let _ = v.update(cx, |this, cx| this.let_go(cx));
        }
    });
    let (hit, v) = (hitbox.clone(), view.clone());
    window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
        if !phase.bubble() || ev.source == ScrollSource::Touch || !hit.should_handle_scroll(window)
        {
            return;
        }
        let _ = v.update(cx, |this, cx| {
            // Anywhere else on the graph the wheel scrolls the dialog.
            let Some(i) = this.over.filter(|_| matches!(this.eq.shape, Shape::Points(_))) else {
                return;
            };
            cx.stop_propagation();
            let travel = ev.delta.pixel_delta(px(20.));
            // Shift turns it sideways everywhere but on a Mac.
            let travel = if travel.y == px(0.) { travel.x } else { travel.y };
            this.widen(i, -f32::from(travel) / 60., cx);
        });
    });
    window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
        if !phase.bubble() {
            return;
        }
        if ev.phase == TouchPhase::Started {
            if window.default_prevented() || !hitbox.is_hovered(window) {
                return;
            }
            let _ = view.update(cx, |this, cx| {
                this.press(ev.start_position, b, 1, true, cx);
                if this.held.is_some() {
                    // Taken: past here it does not scroll the dialog.
                    window.prevent_default();
                    cx.stop_propagation();
                    this.drag(ev.position, b, false, cx);
                }
            });
            return;
        }
        let _ = view.update(cx, |this, cx| {
            if this.held.as_ref().is_some_and(|h| h.touch) {
                cx.stop_propagation();
                match ev.phase {
                    TouchPhase::Moved => this.drag(ev.position, b, false, cx),
                    _ => this.let_go(cx),
                }
            }
        });
    });
}

impl Render for Board {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.catch_up();
        self.sync(window, cx);
        // The dialog's width less its padding, as the kit caps it: 16 px clear of the window, and
        // 16 px inside.
        let w = f32::from(super::page_size(window).width - px(32.)).min(WIDTH) - 32.;
        let cols = (((w + 8.) / (TILE_MIN + 8.)) as u16).clamp(3, 6);
        let muted = cx.theme().muted_foreground;
        let graph = self.graph(window, cx);
        div()
            .key_context(KEYS)
            .on_action(cx.listener(|this, _: &UndoChange, _, cx| this.take_back(cx)))
            .on_action(cx.listener(|this, _: &RedoChange, _, cx| this.do_again(cx)))
            // Enter ends a typed value or a name. Let through, it is also the dialog's own Done.
            .on_action(|_: &Confirm, _, _| {})
            .pb_2()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.tools(cx))
            .child(graph)
            .child(self.strip(w, cx))
            .child(self.preamp(cx))
            .child(
                div()
                    .mt_1()
                    .child(
                        div()
                            .mb_2()
                            .px_1()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child(t("dialogs.tempo_pitch.presets").to_uppercase()),
                    )
                    .child(self.tiles(cols, cx)),
            )
    }
}
