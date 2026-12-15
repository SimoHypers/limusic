//! Middle-click autoscroll, as browsers on Windows do it (the Tauri app has it there through
//! WebView2): press the wheel and move away from where it went down, and whatever is under the
//! pointer scrolls that way, faster the further the pointer goes. Let go after moving and it
//! stops; a click that never left the mark keeps it going until the next press anywhere.
//!
//! It scrolls by sending pixel wheel steps where the pointer is, the way `motion::smooth_wheel`
//! hands out a wheel notch, so every scroller in the window works without knowing about it.

use std::time::{Duration, Instant};

use gpui::{
    anchored, canvas, deferred, div, point, px, Context, CursorStyle, DispatchPhase, Hsla,
    IntoElement, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement, Pixels, Point, Render,
    ScrollDelta, ScrollEvent, Styled, TouchPhase, Window,
};
use gpui_base::Easing;
use gpui_component::ActiveTheme as _;

use super::{motion, widgets};

/// Around the mark nothing scrolls, so a press can be let go without moving the page.
const DEAD: f32 = 12.;
/// The mark's diameter.
const MARK: f32 = 32.;

#[derive(Default)]
pub struct AutoScroll {
    on: Option<On>,
    /// Bumped on every start, so a clock left from an earlier run stops on its next tick.
    run: u64,
}

#[derive(Clone, Copy)]
struct On {
    origin: Point<Pixels>,
    /// Let go without moving: runs until the next press.
    sticky: bool,
    cursor: CursorStyle,
}

impl AutoScroll {
    fn down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.on.is_some() {
            // Any press ends it and is spent doing so, as in a browser: it never also clicks a card.
            self.stop(cx);
            cx.stop_propagation();
            return;
        }
        if ev.button != MouseButton::Middle {
            return;
        }
        self.on =
            Some(On { origin: ev.position, sticky: false, cursor: CursorStyle::ResizeUpDown });
        self.run += 1;
        cx.notify();
        self.clock(self.run, window, cx);
    }

    fn up(&mut self, ev: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(on) = &mut self.on else { return };
        if ev.button != MouseButton::Middle || on.sticky {
            return;
        }
        let d = ev.position - on.origin;
        if d.x.abs() <= px(DEAD) && d.y.abs() <= px(DEAD) {
            on.sticky = true;
        } else {
            self.stop(cx);
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.on.take().is_some() {
            cx.notify();
        }
    }

    /// Steps the scroll on a 120 Hz clock of its own, like `motion::smooth_wheel`: frames stop
    /// coming once a list hits its end, and the pointer may rest while it scrolls.
    fn clock(&self, run: u64, window: &mut Window, cx: &mut Context<Self>) {
        let win = window.window_handle();
        cx.spawn(async move |this, cx| {
            let mut last = Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(8)).await;
                let dt = last.elapsed().as_secs_f32();
                last = Instant::now();
                let going = win.update(cx, |_, window, cx| {
                    let Some(on) =
                        this.read_with(cx, |s, _| s.on.filter(|_| s.run == run)).ok().flatten()
                    else {
                        return false;
                    };
                    if !window.is_window_active() {
                        let _ = this.update(cx, |s, cx| s.stop(cx));
                        return false;
                    }
                    let at = window.mouse_position();
                    let d = at - on.origin;
                    let (vx, vy) = (speed(d.x.into()), speed(d.y.into()));
                    let cursor = cursor(vx, vy);
                    if cursor != on.cursor {
                        let _ = this.update(cx, |s, cx| {
                            if let Some(on) = &mut s.on {
                                on.cursor = cursor;
                                cx.notify();
                            }
                        });
                    }
                    if vx != 0. || vy != 0. {
                        // shortcut: a step with no vertical part is read as a vertical one by a
                        // scroller that only goes up and down, so a sideways drag would scroll the
                        // page; a hair of vertical keeps it on its own axis.
                        let vy = if vy == 0. { 1e-4 } else { vy };
                        window.dispatch_event(
                            gpui::PlatformInput::Scroll(ScrollEvent {
                                position: at,
                                delta: ScrollDelta::Pixels(point(px(-vx * dt), px(-vy * dt))),
                                modifiers: window.modifiers(),
                                touch_phase: TouchPhase::Moved,
                                source: gpui::ScrollSource::Pointer,
                            }),
                            cx,
                        );
                    }
                    true
                });
                if !going.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }
}

/// Pixels a second along one axis, for a pointer `d` px from the mark: still inside the dead
/// zone, then gentle near it and quick across the window.
fn speed(d: f32) -> f32 {
    let e = (d.abs() - DEAD).max(0.);
    (e * 4. + e * e * 0.04).min(6000.) * d.signum()
}

/// The pointer shows which way it scrolls; GPUI has no four-way cursor for the dead zone.
fn cursor(vx: f32, vy: f32) -> CursorStyle {
    match (vx, vy) {
        (0., 0.) => CursorStyle::ResizeUpDown,
        (x, y) if x.abs() > y.abs() && x > 0. => CursorStyle::ResizeRight,
        (x, y) if x.abs() > y.abs() => CursorStyle::ResizeLeft,
        (_, y) if y > 0. => CursorStyle::ResizeDown,
        _ => CursorStyle::ResizeUp,
    }
}

impl Render for AutoScroll {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        let on = self.on;
        let listen = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let w = this.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = w.update(cx, |s, cx| s.down(ev, window, cx));
                    }
                });
                let w = this.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = w.update(cx, |s, cx| s.up(ev, cx));
                    }
                });
                if let Some(on) = on {
                    window.set_window_cursor_style(on.cursor);
                }
            },
        )
        .absolute()
        .size_0();
        let root = div().absolute().size_0().child(listen);
        let Some(on) = on else { return root };
        let fade = motion::arrive(
            ("autoscroll", cx.entity_id()),
            self.run,
            motion::fast(cx),
            &Easing::Linear,
            window,
            cx,
        );
        let theme = cx.theme();
        let half = px(MARK / 2.);
        let mark = div()
            .size(px(MARK))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(Hsla { a: 1., ..theme.popover })
            .border_1()
            .border_color(theme.border)
            .opacity(fade)
            .child(
                widgets::icon("ArrowAllDirectionIcon").size(px(18.)).text_color(theme.foreground),
            );
        root.child(deferred(
            anchored().position(point(on.origin.x - half, on.origin.y - half)).child(mark),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn still_near_the_mark_then_faster_with_distance_and_capped() {
        assert_eq!(speed(0.), 0.);
        assert_eq!(speed(DEAD), 0.);
        assert_eq!(speed(-DEAD), 0.);
        assert_eq!(speed(-60.), -speed(60.));
        assert!(speed(30.) > 0. && speed(30.) < speed(100.) && speed(100.) < speed(400.));
        assert_eq!(speed(5000.), 6000.);
        assert_eq!(cursor(0., 0.), CursorStyle::ResizeUpDown);
        assert_eq!(cursor(0., -3.), CursorStyle::ResizeUp);
        assert_eq!(cursor(9., 3.), CursorStyle::ResizeRight);
    }
}
