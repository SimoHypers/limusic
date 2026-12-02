//! The hover layer (context/21 D24): the lit copy of whatever card or row the pointer is over,
//! drawn by one small view above the page instead of inside it.
//!
//! GPUI redraws a cached view's whole subtree when it redraws (a cache miss sets `refreshing` for
//! everything under it), so a hover animated inside a page redrew the entire page every frame:
//! 11-15 ms on Home, frames missed at 75 Hz. Here the page draws its surfaces at rest and stays
//! cached; the one under the pointer reports its bounds and clip, and this layer draws an opaque,
//! inert copy over it that fades its wash and shows its controls. A hover frame costs the shell
//! and one surface. Clicks and menus stay with the page's surface, which keeps bare hit areas where
//! the copy draws its buttons, so a menu outlives the hover that opened it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    canvas, div, prelude::*, px, AnyElement, App, Bounds, Context, Div, ElementId, Modifiers,
    MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, Point, Stateful,
    StyleRefinement, Window,
};

use super::motion;
use super::nav::Ui;

/// Where a surface is between rest (0) and lit (1): its wash and revealed controls (`t`), a card
/// cover's lean, a card play button's rise.
#[derive(Clone, Copy)]
pub struct Look {
    pub t: f32,
    pub lean: f32,
    pub rise: f32,
}

impl Look {
    pub const REST: Look = Look { t: 0., lean: 0., rise: 0. };
}

/// Draws a surface's copy at a [`Look`]: opaque, inert, filling the surface's bounds.
pub type Draw = Rc<dyn Fn(Look, &App) -> AnyElement>;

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
    }
}

thread_local! {
    /// Where the layer last drew each copy. The page checks it while it draws; reading the layer's
    /// entity there instead would make GPUI redraw the page whenever the layer changes.
    static SHOWN: RefCell<Vec<(ElementId, Bounds<Pixels>, Bounds<Pixels>)>> =
        const { RefCell::new(Vec::new()) };
}

/// The page's resting surface `el` (with id `key`), reporting the pointer to the layer, which then
/// draws `draw`'s copy over it. The surface itself carries no hover style and no kit control:
/// either makes GPUI redraw the whole page when the pointer crosses it.
pub fn report(el: Stateful<Div>, key: ElementId, draw: Draw) -> Stateful<Div> {
    let frame: Rc<Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>>> = Rc::default();
    let seen = frame.clone();
    let moved_key = key.clone();
    el.child(
        canvas(
            move |bounds, window, cx| {
                let clip = window.content_mask().bounds;
                seen.set(Some((bounds, clip)));
                moved(cx, &moved_key, bounds, clip);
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
            None if on => l.lit.push(Lit { key, draw, bounds, clip, on, fresh: true }),
            None => return,
        }
        cx.notify();
    });
}

/// A surface the layer is showing moved (the page scrolled): the copy follows, a frame later.
fn moved(cx: &mut App, key: &ElementId, bounds: Bounds<Pixels>, clip: Bounds<Pixels>) {
    let stale =
        SHOWN.with_borrow(|v| v.iter().any(|(k, b, c)| k == key && (*b != bounds || *c != clip)));
    if !stale {
        return;
    }
    let layer = cx.global::<Ui>().hover.clone();
    // Called while the page is being drawn: a notify now would be lost with that frame.
    let key = key.clone();
    cx.defer(move |cx| {
        layer.update(cx, |l, cx| {
            if let Some(x) = l.lit.iter_mut().find(|x| x.key == key) {
                x.bounds = bounds;
                x.clip = clip;
                cx.notify();
            }
        })
    });
}

impl Render for HoverLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let origin = self.origin.get();
        let enter = motion::enter(cx);
        let mut faces = Vec::new();
        let mut alive = Vec::new();
        for l in &mut self.lit {
            let ids = (
                motion::key(l.key.clone(), "t"),
                motion::key(l.key.clone(), "lean"),
                motion::key(l.key.clone(), "rise"),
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
            let (t, lean, rise) = sample(l.on, window, cx);
            let live = l.on || t > 0. || lean > 0. || rise > 0.;
            alive.push(live);
            if !live {
                continue;
            }
            let face = (l.draw)(Look { t, lean, rise }, cx);
            faces.push(
                div()
                    .absolute()
                    .left(l.clip.origin.x - origin.x)
                    .top(l.clip.origin.y - origin.y)
                    .w(l.clip.size.width)
                    .h(l.clip.size.height)
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .left(l.bounds.origin.x - l.clip.origin.x)
                            .top(l.bounds.origin.y - l.clip.origin.y)
                            .w(l.bounds.size.width)
                            .h(l.bounds.size.height)
                            .child(face),
                    ),
            );
        }
        let mut i = 0;
        self.lit.retain(|_| {
            i += 1;
            alive[i - 1]
        });
        SHOWN.with_borrow_mut(|v| {
            v.clear();
            v.extend(self.lit.iter().map(|l| (l.key.clone(), l.bounds, l.clip)));
        });
        div().size_full().children(faces)
    }
}

/// How the shell places the layer: over the page area, under the panels.
pub fn style() -> StyleRefinement {
    StyleRefinement::default().absolute().top(px(0.)).left(px(0.)).size_full()
}
