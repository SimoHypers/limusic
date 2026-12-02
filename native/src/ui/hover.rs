//! The hover layer (context/21 D24): the lit copy of whatever card the pointer is over, drawn by one
//! small view above the page instead of inside it.
//!
//! GPUI redraws a cached view's whole subtree when it redraws (a cache miss sets `refreshing` for
//! everything under it), so a hover animated inside a page redrew the entire page every frame:
//! 11-15 ms on Home, frames missed at 75 Hz. Here the page draws its cards at rest and stays
//! cached; a card under the pointer reports its bounds and clip, and this layer draws an opaque
//! copy over it, fading its wash, leaning its cover in, showing its buttons. A hover frame costs
//! the shell and one card. The copy takes no input: clicks, menus and the buttons (kept in the
//! page's card, see-through) stay where they were, so a menu outlives the hover that opened it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    div, prelude::*, px, App, Bounds, Context, ElementId, Pixels, Point, StyleRefinement, Window,
};
use innertube::BrowseItem;

use super::motion;
use super::nav::Ui;

struct Lit {
    key: ElementId,
    item: BrowseItem,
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

/// A card's pointer came or went. `bounds` and `clip` are in window coordinates.
pub fn card(
    cx: &mut App,
    key: ElementId,
    item: &BrowseItem,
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
                x.item = item.clone();
            }
            None if on => {
                l.lit.push(Lit { key, item: item.clone(), bounds, clip, on, fresh: true })
            }
            None => return,
        }
        cx.notify();
    });
}

/// A card the layer is showing moved (the page scrolled): the copy follows, a frame later.
pub fn moved(cx: &mut App, key: &ElementId, bounds: Bounds<Pixels>, clip: Bounds<Pixels>) {
    let layer = cx.global::<Ui>().hover.clone();
    let stale =
        layer.read(cx).lit.iter().any(|x| x.key == *key && (x.bounds != bounds || x.clip != clip));
    if !stale {
        return;
    }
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
            let (t_id, lean_id, rise_id) = (
                motion::key(l.key.clone(), "t"),
                motion::key(l.key.clone(), "lean"),
                motion::key(l.key.clone(), "rise"),
            );
            let sample = |on: bool, window: &mut Window, cx: &mut App| {
                (
                    motion::follow(
                        t_id.clone(),
                        on,
                        motion::HOVER,
                        motion::hover_curve(),
                        false,
                        window,
                        cx,
                    ),
                    motion::follow(
                        lean_id.clone(),
                        on,
                        motion::ZOOM,
                        motion::hover_curve(),
                        false,
                        window,
                        cx,
                    ),
                    motion::follow(
                        rise_id.clone(),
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
            let look = super::cards::Look { t, lean, rise };
            let face = super::cards::face(&l.item, &l.key, look, false, cx);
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
                            .child(face),
                    ),
            );
        }
        let mut i = 0;
        self.lit.retain(|_| {
            i += 1;
            alive[i - 1]
        });
        div().size_full().children(faces)
    }
}

/// How the shell places the layer: over the page area, under the panels.
pub fn style() -> StyleRefinement {
    StyleRefinement::default().absolute().top(px(0.)).left(px(0.)).size_full()
}
