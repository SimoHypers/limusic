//! The playing track's chapters on every seek bar (#852): a gap where each starts and its title
//! under the pointer, in the player bar, theater and the mini player, Material You's wave included.
//! The list is `limusic_core::chapters`'s, asked for once a long track plays, and kept for the run.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{div, prelude::*, px, relative, AnyElement, App, Entity, Global, Hsla};
use gpui_component::slider::SliderState;
use gpui_component::tooltip::Tooltip;
use limusic_core::chapters::{self as core, Chapter};

use super::nav;
use super::widgets::{clock, range_cut};
use crate::model::{clock_secs, Playback};

#[derive(Default)]
struct Chapters {
    /// By track, those without any too: one played again asks nothing.
    known: HashMap<String, Rc<[Chapter]>>,
    asking: Option<String>,
}

struct Model(Entity<Chapters>);

impl Global for Model {}

pub(super) fn init(playback: &Entity<Playback>, cx: &mut App) {
    let model = cx.new(|cx| {
        cx.observe(playback, |this: &mut Chapters, pb, cx| {
            let pb = pb.read(cx);
            // The row's own length: the player's is still the last track's as a new one starts.
            let (Some(now), true) = (pb.now.as_ref().filter(|_| !pb.live), pb.playing) else {
                return;
            };
            let secs = now.duration.as_deref().and_then(clock_secs).unwrap_or(0.);
            let id = now.video_id.clone();
            if secs < core::LONG
                || this.known.contains_key(&id)
                || this.asking.as_ref() == Some(&id)
            {
                return;
            }
            this.asking = Some(id.clone());
            let (st, of) = (nav::state(cx), id.clone());
            let job = async move { core::of(&st, &of, secs).await };
            nav::fetch(cx, job, move |this, got, cx| {
                if let Some(list) = got {
                    this.known.insert(id, list.into());
                    cx.notify();
                }
            });
        })
        .detach();
        Chapters::default()
    });
    cx.set_global(Model(model));
}

/// What plays, its chapters and its length.
fn now(cx: &App) -> Option<(Rc<[Chapter]>, f64)> {
    let pb = cx.global::<nav::Ui>().playback.read(cx);
    let list = cx.global::<Model>().0.read(cx).known.get(&pb.now.as_ref()?.video_id)?;
    (!list.is_empty() && pb.duration > 0.).then(|| (list.clone(), pb.duration))
}

/// Where a seek bar is cut, as shares of its length: the start of every chapter but the first.
pub(super) fn cuts(cx: &App) -> Vec<f32> {
    let Some((list, secs)) = now(cx) else { return Vec::new() };
    list.iter().skip(1).map(|c| (c.at / secs) as f32).filter(|at| *at < 1.).collect()
}

/// The range a seek bar draws ([`super::widgets::range_in`]), cut at the chapters.
pub(super) fn seek(
    id: &'static str,
    state: &Entity<SliderState>,
    disabled: bool,
    held: bool,
    thumb: bool,
    art: Option<Hsla>,
    cx: &App,
) -> AnyElement {
    titled(range_cut(id, state, disabled, held, thumb, art, &cuts(cx), cx), cx)
}

/// `bar` with each chapter's title and start on hover. The strips lie over it and take no press: a
/// click seeks where it lands, as without them.
pub(super) fn titled(bar: AnyElement, cx: &App) -> AnyElement {
    let slot = div().relative().flex_1().min_w_0().h(px(16.)).flex().child(bar);
    let Some((list, secs)) = now(cx) else { return slot.into_any_element() };
    let speed = cx.global::<nav::Ui>().playback.read(cx).speed.max(0.01);
    let share = |at: f64| (at / secs).clamp(0., 1.) as f32;
    let strips = list.iter().enumerate().map(|(i, c)| {
        let from = share(c.at);
        let to = list.get(i + 1).map_or(1., |next| share(next.at));
        // The time as the bar tells it, at the chosen tempo.
        let says = format!("{} · {}", c.title, clock(c.at / speed));
        div()
            .id(("chapter", i))
            .absolute()
            .top_0()
            .h_full()
            .left(relative(from))
            .w(relative(to - from))
            // Quick: the pointer is reading along the bar, not resting on a button.
            .tooltip_show_delay(Duration::from_millis(100))
            .tooltip(move |window, cx| Tooltip::new(says.clone()).build(window, cx))
    });
    slot.children(strips).into_any_element()
}
