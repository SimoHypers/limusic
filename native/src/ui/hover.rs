//! The hover layer (native/DECISIONS.md D24, D25): the lit copy of whatever card or row the pointer is over,
//! drawn by one small view above the page instead of inside it.
//!
//! GPUI redraws a cached view's whole subtree when it redraws (a cache miss sets `refreshing` for
//! everything under it), so a hover animated inside a page redrew the entire page every frame:
//! 11-15 ms on Home, frames missed at 75 Hz. Here the page draws its surfaces at rest and stays
//! cached; the one under the pointer reports its bounds and clip, and this layer draws an opaque,
//! inert copy over it that fades its wash and shows its controls. A hover frame costs the shell
//! and one surface. Clicks and menus stay with the page's surface, which keeps bare hit areas where
//! the copy draws its buttons, so a menu outlives the hover that opened it.
//!
//! A copy is placed where its surface is in the frame being drawn, not where it was when the layer
//! last rendered: the page lays out before the layer, its surfaces write their bounds into [`PINS`]
//! as they do, and [`Pinned`] reads them back. Otherwise a copy trails its card by a frame on every
//! scroll step, a ghost card sliding behind the real one.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, size, AnyElement,
    AnyView, App, Bounds, ContentMask, Context, Div, ElementId, Entity, GlobalElementId, Hsla,
    InspectorElementId, LayoutId, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    PlatformInput, Point, RenderImage, Rgba, Stateful, Window,
};

use gpui_component::ActiveTheme as _;

use super::motion;
use super::nav::Ui;

thread_local! {
    /// The pictures a page painted under its surfaces (Home's header canvas, Search's wash and its
    /// top result's light) and where it last drew each, bottom first. A copy over one is painted
    /// on it, not on `background`, or it would show as a plain box on the wash (D24).
    pub static BACKDROP: RefCell<Vec<(Arc<RenderImage>, Bounds<Pixels>)>> =
        const { RefCell::new(Vec::new()) };
    static UNDER: Cell<bool> = const { Cell::new(false) };
    /// The fades at the ends of the rows the page drew, and whether each fades toward its left.
    /// A copy over one is faded the same, or a lit card at a row's end stands out of its fade. The
    /// page clears it when it draws; a page reused from its cache keeps it, being where it was.
    pub static FADES: RefCell<Vec<(Bounds<Pixels>, bool)>> = const { RefCell::new(Vec::new()) };
    /// The band a page's own sticky header paints over its list (Home's chips, Search's field),
    /// reported by [`cover`] while the header is pinned. A copy is clipped below it like the page's
    /// rows are, or a card scrolling under the header paints its copy over it: this layer is above
    /// the page, and the list runs on under the header.
    static COVER: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

/// The page's sticky header covers `band` (window coordinates) of its list: copies stay under it.
/// The page reports it while it draws its header over its list, and calls [`uncover`] when it
/// draws without one. A page reused from its cache keeps it, being where it was.
pub fn cover(band: Bounds<Pixels>) {
    COVER.set(Some(band));
}

/// The page draws again and has no header over its list.
pub fn uncover() {
    COVER.set(None);
}

/// `clip`, stopped below a page's sticky header. The header spans the clip's width at its top (a
/// pinned header does), so one rect is the whole of it.
fn clip_below_cover(clip: Bounds<Pixels>, cover: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let Some(band) = cover else { return clip };
    if band.top() > clip.top() || band.left() > clip.left() || band.right() < clip.right() {
        return clip;
    }
    let top = band.bottom().max(clip.top()).min(clip.bottom());
    Bounds::new(point(clip.left(), top), size(clip.size.width, clip.bottom() - top))
}

/// A row end's fade over `zone`, from what is under it (`bg`, or Home's header canvas where that
/// runs) to nothing, toward its left edge or its right.
pub fn paint_fade(window: &mut Window, zone: Bounds<Pixels>, left: bool, bg: Hsla) {
    let edge = if left { zone.left() } else { zone.right() };
    let band = |window: &mut Window, b: Bounds<Pixels>, c: Hsla| {
        let (from, to) = (linear_color_stop(c, 0.), linear_color_stop(c.opacity(0.), 1.));
        window.paint_quad(gpui::fill(b, linear_gradient(if left { 90. } else { 270. }, from, to)));
    };
    let backdrop =
        BACKDROP.with_borrow(|b| b.iter().rev().find(|(_, at)| at.intersects(&zone)).cloned());
    let Some((art, at)) = backdrop else { return band(window, zone, bg) };
    // The canvas changes colour downwards: a band every 4px, in the colour at its edge.
    let (top, bottom) = (f32::from(zone.top()), f32::from(zone.bottom()));
    let mut y = top;
    while y < bottom {
        let h = (bottom - y).min(4.);
        let c = canvas_colour(&art, at, f32::from(edge), y + h / 2.).unwrap_or(bg);
        band(window, Bounds::new(point(zone.left(), px(y)), size(zone.size.width, px(h))), c);
        y += h;
    }
}

/// The colour of Home's header canvas `art`, stretched over `at` as `room::stretch` does (its
/// outermost texels cut off), at (x, y); none below it, where the page's background is.
fn canvas_colour(art: &RenderImage, at: Bounds<Pixels>, x: f32, y: f32) -> Option<Hsla> {
    if y >= f32::from(at.bottom()) {
        return None;
    }
    let s = art.size(0);
    let (w, h) = (s.width.0 as usize, s.height.0 as usize);
    let bytes = art.as_bytes(0)?;
    let texel = |d: f32, from: Pixels, len: Pixels, n: usize| {
        ((d - f32::from(from)) / f32::from(len) * (n as f32 - 2.) + 0.5).clamp(0., n as f32 - 1.)
    };
    let (fx, fy) = (texel(x, at.left(), at.size.width, w), texel(y, at.top(), at.size.height, h));
    let (x0, y0) = (fx as usize, fy as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let at_px = |x: usize, y: usize, c: usize| bytes[(y * w + x) * 4 + c] as f32 / 255.;
    // BGRA.
    let [b, g, r] = [0, 1, 2].map(|c| {
        let top = at_px(x0, y0, c) + (at_px(x1, y0, c) - at_px(x0, y0, c)) * tx;
        let low = at_px(x0, y1, c) + (at_px(x1, y1, c) - at_px(x0, y1, c)) * tx;
        top + (low - top) * ty
    });
    Some(Rgba { r, g, b, a: 1. }.into())
}

/// Whether the copy being drawn sits on Home's header canvas: its face then leaves out its opaque
/// base, which the layer paints from the canvas.
pub fn under() -> bool {
    UNDER.get()
}

/// Where a surface is between rest (0) and lit (1): its wash and revealed controls (`t`), a card
/// cover's zoom and shadow, a card play button's fade. `busy`: since when it is held (a card whose
/// playlist is starting), its play button the loader. `since`: since when the pointer is on it,
/// for a copy that keeps moving while it stays (a mood tile's record).
#[derive(Clone, Copy)]
pub struct Look {
    pub t: f32,
    pub zoom: f32,
    pub play: f32,
    pub busy: Option<Instant>,
    pub since: Option<Instant>,
}

impl Look {
    pub const REST: Look = Look { t: 0., zoom: 0., play: 0., busy: None, since: None };
}

/// Draws a surface's copy at a [`Look`]: opaque, inert, filling the surface's bounds. It gets the
/// window so a copy can paint what an element cannot (a cover zoomed inside its frame).
pub type Draw = Rc<dyn Fn(Look, &mut Window, &mut App) -> AnyElement>;

struct Lit {
    key: ElementId,
    draw: Draw,
    bounds: Bounds<Pixels>,
    clip: Bounds<Pixels>,
    on: bool,
    /// When the pointer came, while it stays.
    since: Option<Instant>,
    /// Held lit past the pointer (see [`hold`]), since when.
    held: Option<Instant>,
    /// Just added: its fades still have to be seeded at rest, or they would start lit.
    fresh: bool,
}

pub struct HoverLayer {
    lit: Vec<Lit>,
    /// Where this layer sits in the window (the page area's corner), set by the shell each frame.
    pub origin: Rc<Cell<Point<Pixels>>>,
}

impl HoverLayer {
    pub fn new() -> Self {
        HoverLayer { lit: Vec::new(), origin: Rc::default() }
    }

    /// The page changed under it: nothing it showed is there any more.
    pub fn clear(&mut self) {
        self.lit.clear();
        PINS.with_borrow_mut(Vec::clear);
    }
}

/// Where a copy's surface was last laid out (window coordinates), in which frame, and whether the
/// page has been laid out since without it.
struct Pin {
    key: ElementId,
    bounds: Bounds<Pixels>,
    clip: Bounds<Pixels>,
    at: u64,
    gone: bool,
}

thread_local! {
    /// Each copy the layer shows, with its surface's bounds and clip as last laid out. The page's
    /// surfaces update theirs while the page draws, earlier in the same frame than the layer;
    /// reading the layer's entity there instead would make GPUI redraw the page whenever the layer
    /// changes.
    static PINS: RefCell<Vec<Pin>> = const { RefCell::new(Vec::new()) };
    /// Frames the layer has drawn, and the last one in which the page laid its surfaces out again
    /// (a page redraws whole or not at all, D24).
    static FRAME: Cell<u64> = const { Cell::new(0) };
    static PAGE_FRAME: Cell<u64> = const { Cell::new(0) };
    /// Copies the page drew again while the layer showed them, newest last: what a surface looks
    /// like may have changed under the pointer (a row ticked), and the layer's draw is the one it
    /// was handed when the pointer came. The layer takes them on its next render.
    static FRESH: RefCell<Vec<(ElementId, Draw)>> = const { RefCell::new(Vec::new()) };
    /// A redraw of the layer is queued for [`FRESH`].
    static FRESH_QUEUED: Cell<bool> = const { Cell::new(false) };
}

/// The bounds and clip `key`'s surface was last laid out at, if the layer shows it, and whether
/// it is gone: the page was laid out again without it (scrolled past what a list builds) and has
/// not brought it back, so its copy would hang where the surface last was.
fn pinned(key: &ElementId) -> Option<(Bounds<Pixels>, Bounds<Pixels>, bool)> {
    let frame = FRAME.get();
    let relaid = PAGE_FRAME.get() == frame;
    PINS.with_borrow_mut(|v| {
        let p = v.iter_mut().find(|p| p.key == *key)?;
        if p.at == frame {
            p.gone = false;
        } else if relaid {
            p.gone = true;
        }
        Some((p.bounds, p.clip, p.gone))
    })
}

/// The page's resting surface `el` (with id `key`), reporting the pointer to the layer, which then
/// draws `draw`'s copy over it. The surface itself carries no hover style and no kit control:
/// either makes GPUI redraw the whole page when the pointer crosses it.
pub fn report(el: Stateful<Div>, key: ElementId, draw: Draw) -> Stateful<Div> {
    let frame: Rc<Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>>> = Rc::default();
    let seen = frame.clone();
    let (pin_key, fresh) = (key.clone(), draw.clone());
    el.child(
        canvas(
            move |bounds, window, cx| {
                let clip = window.content_mask().bounds;
                seen.set(Some((bounds, clip)));
                let frame = FRAME.get();
                PAGE_FRAME.set(frame);
                let shown = PINS.with_borrow_mut(|v| {
                    let p = v.iter_mut().find(|p| p.key == pin_key)?;
                    (p.bounds, p.clip, p.at) = (bounds, clip, frame);
                    Some(())
                });
                // The page drew this surface again while its copy shows: the copy follows it,
                // a frame later. The layer has already rendered this frame, and a notify while
                // the window draws schedules nothing, so it waits for the draw to end. The page
                // is a cached view: the layer redrawing alone never lays it out again.
                if shown.is_some() {
                    FRESH.with_borrow_mut(|f| f.push((pin_key, fresh)));
                    if !FRESH_QUEUED.replace(true) {
                        let layer = cx.global::<Ui>().hover.entity_id();
                        cx.defer(move |cx| {
                            FRESH_QUEUED.set(false);
                            cx.notify(layer);
                        });
                    }
                }
            },
            |_, _, _, _| {},
        )
        // Insets, or it starts after the surface's padding and the copy lands off by as much.
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
    .on_hover(move |on, _, cx| {
        if let Some((bounds, clip)) = frame.get() {
            show(cx, key.clone(), draw.clone(), bounds, clip, *on);
        }
    })
}

/// A bare spot that opens the surrounding surface's context menu, as a right-click there would:
/// the ⋯ of a resting card or row (one menu, and it stays open once the hover has gone).
pub fn menu_spot(id: impl Into<ElementId>) -> Stateful<Div> {
    div().id(id).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(
        |ev, window, cx| {
            cx.stop_propagation();
            let at = ev.position();
            // After this click is done with: the menu opens from a fresh press.
            window.defer(cx, move |window, cx| {
                let (button, modifiers, click_count) =
                    (MouseButton::Right, Modifiers::default(), 1);
                let down = MouseDownEvent {
                    button,
                    position: at,
                    modifiers,
                    click_count,
                    first_mouse: false,
                };
                window.dispatch_event(PlatformInput::MouseDown(down), cx);
                let up = MouseUpEvent { button, position: at, modifiers, click_count };
                window.dispatch_event(PlatformInput::MouseUp(up), cx);
            });
        },
    )
}

/// A surface's pointer came or went. `bounds` and `clip` are in window coordinates.
fn show(
    cx: &mut App,
    key: ElementId,
    draw: Draw,
    bounds: Bounds<Pixels>,
    clip: Bounds<Pixels>,
    on: bool,
) {
    let layer = cx.global::<Ui>().hover.clone();
    layer.update(cx, |l, cx| {
        match l.lit.iter_mut().find(|x| x.key == key) {
            Some(x) => {
                if x.on != on {
                    x.since = on.then(Instant::now);
                }
                x.on = on;
                x.bounds = bounds;
                x.clip = clip;
                x.draw = draw;
            }
            None if on => {
                // A surface inside another (a row's button) draws above it, even when the pointer
                // landed on both in one move and the inner one reported first.
                let inside = |b: &Bounds<Pixels>| {
                    b.left() >= bounds.left()
                        && b.right() <= bounds.right()
                        && b.top() >= bounds.top()
                        && b.bottom() <= bounds.bottom()
                };
                let at = l.lit.iter().position(|x| inside(&x.bounds)).unwrap_or(l.lit.len());
                l.lit.insert(
                    at,
                    Lit {
                        key,
                        draw,
                        bounds,
                        clip,
                        on,
                        since: Some(Instant::now()),
                        held: None,
                        fresh: true,
                    },
                );
            }
            None => return,
        }
        cx.notify();
    });
}

/// Keep `key`'s copy (shown, so under the pointer) after the pointer leaves, its surface at rest
/// but for its play button, which shows the loader: a card whose playlist is starting
/// (MediaCard.svelte's `playing`). `false` lets it go back to following the pointer.
pub fn hold(cx: &mut App, key: &ElementId, on: bool) {
    let layer = cx.global::<Ui>().hover.clone();
    layer.update(cx, |l, cx| {
        if let Some(x) = l.lit.iter_mut().find(|x| x.key == *key) {
            x.held = on.then(|| x.held.unwrap_or_else(Instant::now));
            cx.notify();
        }
    });
}

/// `key`'s copy is held: its playlist is still starting.
pub fn held(cx: &App, key: &ElementId) -> bool {
    cx.global::<Ui>().hover.read(cx).lit.iter().any(|x| x.key == *key && x.held.is_some())
}

impl Render for HoverLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        FRAME.set(FRAME.get() + 1);
        for (key, draw) in FRESH.take() {
            if let Some(l) = self.lit.iter_mut().find(|l| l.key == key) {
                l.draw = draw;
            }
        }
        let origin = self.origin.get();
        let enter = motion::enter(cx);
        let mut faces = Vec::new();
        let mut alive = Vec::new();
        for l in &mut self.lit {
            // Its surface moved since this copy was made (the page scrolled).
            if let Some((b, c, _)) = pinned(&l.key) {
                (l.bounds, l.clip) = (b, c);
            }
            let ids = (
                motion::key(l.key.clone(), "t"),
                motion::key(l.key.clone(), "zoom"),
                motion::key(l.key.clone(), "play"),
            );
            let sample = |on: bool, held: bool, window: &mut Window, cx: &mut App| {
                let curve = motion::hover_curve();
                (
                    motion::follow(
                        ids.0.clone(),
                        on,
                        motion::HOVER,
                        curve.clone(),
                        false,
                        window,
                        cx,
                    ),
                    motion::follow(ids.1.clone(), on, motion::ZOOM, curve, false, window, cx),
                    motion::follow(
                        ids.2.clone(),
                        on || held,
                        Duration::from_millis(200),
                        enter.clone(),
                        false,
                        window,
                        cx,
                    ),
                )
            };
            if std::mem::take(&mut l.fresh) {
                sample(false, false, window, cx);
            }
            let (t, zoom, play) = sample(l.on, l.held.is_some(), window, cx);
            let live = l.on || l.held.is_some() || t > 0. || zoom > 0. || play > 0.;
            alive.push(live);
            if !live {
                continue;
            }
            if l.held.is_some() {
                // The loader turns.
                window.request_animation_frame();
            }
            let under = BACKDROP.with_borrow(|b| b.iter().any(|(_, at)| at.intersects(&l.bounds)));
            UNDER.set(under);
            let face = (l.draw)(Look { t, zoom, play, busy: l.held, since: l.since }, window, cx);
            UNDER.set(false);
            let bg = cx.theme().background;
            let base = under.then(|| {
                canvas(
                    |_, _, _| {},
                    move |b, _, window, _| {
                        window.paint_quad(gpui::fill(b, bg));
                        for (art, at) in BACKDROP.with_borrow(|x| x.clone()) {
                            // Clipped to the picture too: a top result's light ends at its card.
                            let clip = b.intersect(&at);
                            if !clip.is_empty() {
                                super::room::stretch(window, clip, at, art);
                            }
                        }
                    },
                )
                .absolute()
                .size_full()
            });
            let at = l.bounds;
            let placed = div()
                .absolute()
                .left(at.origin.x - origin.x)
                .top(at.origin.y - origin.y)
                .w(at.size.width)
                .h(at.size.height)
                .children(base)
                .child(face)
                .child(
                    canvas(
                        |_, _, _| {},
                        move |b, _, window, _| {
                            for (zone, left) in FADES.with_borrow(|f| f.clone()) {
                                if zone.intersects(&b) {
                                    let mask = Some(ContentMask { bounds: b });
                                    window.with_content_mask(mask, |window| {
                                        paint_fade(window, zone, left, bg)
                                    });
                                }
                            }
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                );
            faces.push(Pinned { key: l.key.clone(), child: placed.into_any_element() });
        }
        let mut i = 0;
        self.lit.retain(|_| {
            i += 1;
            alive[i - 1]
        });
        PINS.with_borrow_mut(|v| {
            let old = std::mem::take(v);
            v.extend(self.lit.iter().map(|l| {
                let seen =
                    old.iter().find(|p| p.key == l.key).map_or((0, false), |p| (p.at, p.gone));
                Pin { key: l.key.clone(), bounds: l.bounds, clip: l.clip, at: seen.0, gone: seen.1 }
            }));
        });
        div().size_full().children(faces)
    }
}

/// How the shell places the layer: over the page area, under the panels. Not a cached view: the
/// layer has to prepaint in every frame the page does, after it, or [`Pinned`] would replay last
/// frame's place. It is a few elements, so that costs nothing.
pub fn layer(layer: &Entity<HoverLayer>) -> Div {
    div().absolute().top_0().left_0().size_full().child(AnyView::from(layer.clone()))
}

/// A copy, moved at prepaint to wherever its surface was laid out in this frame and clipped like
/// it. The layer's render placed it where the surface was a frame ago.
struct Pinned {
    key: ElementId,
    child: AnyElement,
}

impl IntoElement for Pinned {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Pinned {
    type RequestLayoutState = ();
    /// `None`: not drawn (its surface is gone); otherwise the clip it is drawn in, if any.
    type PrepaintState = Option<Option<Bounds<Pixels>>>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        placed: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Option<Bounds<Pixels>>> {
        let Some((now, clip, gone)) = pinned(&self.key) else {
            self.child.prepaint(window, cx);
            return Some(None);
        };
        if gone {
            return None;
        }
        let clip = clip_below_cover(clip, COVER.get());
        let shift = now.origin - placed.origin;
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            window.with_element_offset(shift, |window| self.child.prepaint(window, cx))
        });
        Some(Some(clip))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        clip: &mut Option<Option<Bounds<Pixels>>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(clip) = clip else { return };
        let mask = clip.map(|bounds| ContentMask { bounds });
        window.with_content_mask(mask, |window| self.child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn a_copy_stops_below_a_pinned_header() {
        let page = at(0., 0., 1000., 800.);
        // No header: the whole page.
        assert_eq!(clip_below_cover(page, None), page);
        // A header across the page's top cuts the copy off at its bottom.
        assert_eq!(
            clip_below_cover(page, Some(at(0., 0., 1000., 152.))),
            at(0., 152., 1000., 648.)
        );
        // One that does not span the copy's width is no header over it (a centred panel).
        assert_eq!(clip_below_cover(page, Some(at(100., 0., 400., 100.))), page);
        // One lower down leaves the top of the page alone: it cannot be cut with a single rect.
        assert_eq!(clip_below_cover(page, Some(at(0., 300., 1000., 100.))), page);
        // A page's own mask already under it: nothing left to draw.
        assert!(clip_below_cover(page, Some(at(0., 0., 1000., 900.))).is_empty());
    }
}
