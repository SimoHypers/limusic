//! The hover layer (context/21 D24, D25): the lit copy of whatever card or row the pointer is over,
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
use std::time::Duration;

use gpui::{
    canvas, div, prelude::*, AnyElement, AnyView, App, Bounds, ContentMask, Context, Div,
    ElementId, Entity, GlobalElementId, InspectorElementId, LayoutId, Modifiers, MouseButton,
    MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, Point, Stateful, Window,
};

use super::motion;
use super::nav::Ui;

/// Where a surface is between rest (0) and lit (1): its wash and revealed controls (`t`), a card
/// cover's zoom and shadow, a card play button's fade.
#[derive(Clone, Copy)]
pub struct Look {
    pub t: f32,
    pub zoom: f32,
    pub play: f32,
}

impl Look {
    pub const REST: Look = Look { t: 0., zoom: 0., play: 0. };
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

thread_local! {
    /// Each copy the layer shows, with its surface's bounds and clip as last laid out. The page's
    /// surfaces update theirs while the page draws, earlier in the same frame than the layer;
    /// reading the layer's entity there instead would make GPUI redraw the page whenever the layer
    /// changes.
    static PINS: RefCell<Vec<(ElementId, Bounds<Pixels>, Bounds<Pixels>)>> =
        const { RefCell::new(Vec::new()) };
}

/// The bounds and clip `key`'s surface was last laid out at, if the layer shows it.
fn pinned(key: &ElementId) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
    PINS.with_borrow(|v| v.iter().find(|(k, ..)| k == key).map(|(_, b, c)| (*b, *c)))
}

/// The page's resting surface `el` (with id `key`), reporting the pointer to the layer, which then
/// draws `draw`'s copy over it. The surface itself carries no hover style and no kit control:
/// either makes GPUI redraw the whole page when the pointer crosses it.
pub fn report(el: Stateful<Div>, key: ElementId, draw: Draw) -> Stateful<Div> {
    let frame: Rc<Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>>> = Rc::default();
    let seen = frame.clone();
    let pin_key = key.clone();
    el.child(
        canvas(
            move |bounds, window, _| {
                let clip = window.content_mask().bounds;
                seen.set(Some((bounds, clip)));
                PINS.with_borrow_mut(|v| {
                    if let Some(p) = v.iter_mut().find(|(k, ..)| *k == pin_key) {
                        (p.1, p.2) = (bounds, clip);
                    }
                });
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
                l.lit.insert(at, Lit { key, draw, bounds, clip, on, fresh: true });
            }
            None => return,
        }
        cx.notify();
    });
}

impl Render for HoverLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let origin = self.origin.get();
        let enter = motion::enter(cx);
        let mut faces = Vec::new();
        let mut alive = Vec::new();
        for l in &mut self.lit {
            // Its surface moved since this copy was made (the page scrolled).
            if let Some((b, c)) = pinned(&l.key) {
                (l.bounds, l.clip) = (b, c);
            }
            let ids = (
                motion::key(l.key.clone(), "t"),
                motion::key(l.key.clone(), "zoom"),
                motion::key(l.key.clone(), "play"),
            );
            let sample = |on: bool, window: &mut Window, cx: &mut App| {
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
                        on,
                        Duration::from_millis(200),
                        enter.clone(),
                        false,
                        window,
                        cx,
                    ),
                )
            };
            if std::mem::take(&mut l.fresh) {
                sample(false, window, cx);
            }
            let (t, zoom, play) = sample(l.on, window, cx);
            let live = l.on || t > 0. || zoom > 0. || play > 0.;
            alive.push(live);
            if !live {
                continue;
            }
            let face = (l.draw)(Look { t, zoom, play }, window, cx);
            let at = l.bounds;
            let placed = div()
                .absolute()
                .left(at.origin.x - origin.x)
                .top(at.origin.y - origin.y)
                .w(at.size.width)
                .h(at.size.height)
                .child(face);
            faces.push(Pinned { key: l.key.clone(), child: placed.into_any_element() });
        }
        let mut i = 0;
        self.lit.retain(|_| {
            i += 1;
            alive[i - 1]
        });
        PINS.with_borrow_mut(|v| {
            v.clear();
            v.extend(self.lit.iter().map(|l| (l.key.clone(), l.bounds, l.clip)));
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
    type PrepaintState = Option<Bounds<Pixels>>;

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
    ) -> Option<Bounds<Pixels>> {
        let Some((now, clip)) = pinned(&self.key) else {
            self.child.prepaint(window, cx);
            return None;
        };
        let shift = now.origin - placed.origin;
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
            window.with_element_offset(shift, |window| self.child.prepaint(window, cx))
        });
        Some(clip)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        clip: &mut Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mask = clip.map(|bounds| ContentMask { bounds });
        window.with_content_mask(mask, |window| self.child.paint(window, cx));
    }
}
