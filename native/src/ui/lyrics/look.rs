//! How the line being sung looks: text size, highlight, word animation, guessed timing, glow and
//! colour (D151), over a sample line that plays each pick, and how late every song's lyrics show. One panel in two places, the lyrics
//! footer's popover and Settings ▸ Playback, and every change shows at once in every lyrics view.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{div, prelude::*, px, relative, AnyElement, App, Context, Entity, FontWeight, Window};
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Disableable as _};
use limusic_core::lyrics::{LyricLine, LyricWord};
use limusic_core::state::AppState;

use super::footer::{setting_row, stepper};
use super::moves::{Anim, Clock};
use super::sweep::{self, Ink};
use super::timing::Timing;
use super::voices::guess_line;
use super::{fade_for, ink, Fill, Prefs, Tint, GLOW, SIZES, STRENGTH};
use crate::i18n::t;
use crate::theme;
use crate::ui::settings::appearance::{swatch, Face, ACCENTS};
use crate::ui::{motion, widgets};

/// The sample line: its size at 100%, room for two rows of it at 150%, how long it waits before it
/// is sung, how much slower than a guessed line, and how long its last word takes (under a second,
/// or it is a held note, which no animation moves).
const SAMPLE_PX: f32 = 20.;
const SAMPLE_H: f32 = 76.;
const LEAD_MS: u64 = 350;
const SLOW: f64 = 1.5;
const LAST_MS: u64 = 700;
/// How long a whole line takes to light.
const LINE_MS: f64 = 300.;
/// Every step of a slider, in percent.
const STEP: f32 = 5.;

/// The text size one step from `now`, or `None` at either end of [`SIZES`].
fn size_step(now: f32, by: isize) -> Option<f32> {
    let at = SIZES.iter().position(|s| *s == now)? as isize + by;
    SIZES.get(usize::try_from(at).ok()?).copied()
}

pub struct Look {
    state: Arc<AppState>,
    /// In the footer's popover: its own width, and it scrolls on a short window. In Settings it is
    /// as wide as its card, on a page that scrolls.
    floating: bool,
    sample: Entity<Sample>,
    strength: Entity<SliderState>,
    glow: Entity<SliderState>,
    delay: Entity<Timing>,
}

impl Look {
    pub fn new(
        state: Arc<AppState>,
        floating: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if !cx.has_global::<Prefs>() {
            cx.set_global(Prefs::load(&state.db));
        }
        let prefs = *cx.global::<Prefs>();
        let mut slider = |(lo, hi): (f32, f32), now: f32, put: fn(&mut Prefs, f32)| {
            let s = cx.new(|_| SliderState::new().min(lo).max(hi).step(STEP).default_value(now));
            // A drag draws every step and is kept once, where it ends.
            cx.subscribe(&s, move |this: &mut Self, _, ev: &SliderEvent, cx| {
                let (SliderEvent::Change(v) | SliderEvent::Release(v)) = ev;
                let mut p = *cx.global::<Prefs>();
                put(&mut p, v.end());
                if p != *cx.global::<Prefs>() {
                    cx.set_global(p);
                }
                if let SliderEvent::Release(_) = ev {
                    p.save(&this.state.db);
                }
            })
            .detach();
            s
        };
        let strength = slider(STRENGTH, prefs.strength, |p, v| p.strength = v);
        let glow = slider(GLOW, prefs.glow, |p, v| p.glow = v);
        let db = state.db.clone();
        let delay = cx.new(|cx| {
            let set = move |ms, _: &str, _: &mut Window, cx: &mut App| {
                let p = Prefs { delay: ms, ..*cx.global::<Prefs>() };
                p.save(&db);
                cx.set_global(p);
            };
            Timing::new("lyrics-delay", set, window, cx)
        });
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            let p = *cx.global::<Prefs>();
            // Reset, or the same panel open in the other place.
            for (s, v) in [(&this.strength, p.strength), (&this.glow, p.glow)] {
                if s.read(cx).value().end() != v {
                    s.update(cx, |s, cx| s.set_value(v, window, cx));
                }
            }
            cx.notify();
        })
        .detach();
        Look { state, floating, sample: cx.new(Sample::new), strength, glow, delay }
    }

    /// How late every song's lyrics show, at what holds now.
    pub fn delay(&self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Timing> {
        let ms = cx.global::<Prefs>().delay;
        self.delay.update(cx, |d, cx| d.show(ms, "", true, window, cx));
        self.delay.clone()
    }

    fn set(&self, change: impl FnOnce(&mut Prefs), cx: &mut App) {
        let mut p = *cx.global::<Prefs>();
        change(&mut p);
        p.save(&self.state.db);
        cx.set_global(p);
        self.sample.update(cx, |s, cx| s.play(cx));
    }

    /// A click that changes the settings.
    fn on<E: 'static>(
        &self,
        change: impl Fn(&mut Prefs, &E) + 'static,
        cx: &Context<Self>,
    ) -> impl Fn(&E, &mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |ev, _, cx| {
            let _ = this.update(cx, |this, cx| this.set(|p| change(p, ev), cx));
        }
    }

    /// The sample line and, once anything is off its default, the way back.
    fn preview(&self, prefs: Prefs, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let sample = self.sample.clone();
        div()
            .relative()
            .flex_none()
            .h(px(SAMPLE_H))
            .child(
                div()
                    .id("lyrics-sample")
                    .size_full()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .pl_4()
                    .pr_12()
                    .bg(cx.theme().muted.opacity(0.4))
                    .cursor_pointer()
                    .on_click(move |_, _, cx| sample.update(cx, |s, cx| s.play(cx)))
                    .child(div().flex_1().min_w_0().child(self.sample.clone())),
            )
            .when(prefs != prefs.plain(), |d| {
                d.child(div().absolute().top_2().right_2().child(widgets::icon_button(
                    "lyrics-look-reset",
                    "ArrowTurnBackwardIcon",
                    16.,
                    t("common.reset"),
                    muted,
                    cx,
                    cx.listener(|this, _, _, cx| this.set(|p| *p = p.plain(), cx)),
                )))
            })
            .into_any_element()
    }

    fn size_row(&self, size: f32, cx: &mut Context<Self>) -> gpui::Div {
        let this = cx.entity().downgrade();
        // shortcut: "115%" in every language; the web formats it as a percent for the locale.
        let control = stepper(
            "lyrics-size",
            format!("{}%", (size * 100.).round()),
            size != 1.,
            (t("lyrics.text_size_smaller"), size_step(size, -1).is_some()),
            (t("lyrics.text_size_larger"), size_step(size, 1).is_some()),
            move |dir, _, cx| {
                let Some(next) = size_step(cx.global::<Prefs>().size, dir) else { return };
                let _ = this.update(cx, |this, cx| this.set(|p| p.size = next, cx));
            },
            cx,
        );
        setting_row("TextFontIcon", t("lyrics.text_size"), None, control.into_any_element(), cx)
    }

    /// The eight accent picks after the theme's text and its accent, each as the words will show it.
    fn colors(&self, now: Tint, cx: &mut Context<Self>) -> AnyElement {
        let own = ACCENTS.iter().filter_map(|h| u32::from_str_radix(&h[1..], 16).ok());
        let dots: Vec<AnyElement> = [Tint::Text, Tint::Accent]
            .into_iter()
            .chain(own.map(Tint::Own))
            .enumerate()
            .map(|(i, tint)| {
                let on = self.on(move |p, _: &()| p.tint = tint, cx);
                let dot = swatch(
                    ("lyrics-color", i),
                    22.,
                    Face::Colour(tint.ink(cx)),
                    now == tint,
                    Some(move |window: &mut Window, cx: &mut App| on(&(), window, cx)),
                );
                let tip = match tint {
                    Tint::Text => t("lyrics.color_text"),
                    Tint::Accent => t("lyrics.accent"),
                    Tint::Own(_) => return dot.into_any_element(),
                };
                div()
                    .id(("lyrics-color-tip", i))
                    .flex_none()
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    })
                    .child(dot)
                    .into_any_element()
            })
            .collect();
        div().flex().flex_wrap().items_center().gap(px(9.)).children(dots).into_any_element()
    }
}

/// A row with its control under its title, as wide as the panel.
fn block(
    name: &'static str,
    title: String,
    hint: Option<AnyElement>,
    control: impl IntoElement,
    cx: &App,
) -> gpui::Div {
    let muted = cx.theme().muted_foreground;
    let hint =
        hint.map(|h| div().text_xs().line_height(relative(1.375)).text_color(muted).child(h));
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .px_4()
        .py_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(widgets::icon(name).size_4().flex_none().text_color(muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                        .children(hint),
                ),
        )
        .child(control)
}

/// One of a few names, as chips that wrap where a language needs the room.
fn picks<T: Copy + PartialEq + 'static>(
    id: &'static str,
    all: &[T],
    now: T,
    label: fn(T) -> &'static str,
    off: bool,
    pick: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> gpui::Div {
    let pick = std::rc::Rc::new(pick);
    div().flex().flex_wrap().gap_1p5().children(all.iter().enumerate().map(|(i, &v)| {
        let pick = pick.clone();
        widgets::chip((id, i), t(label(v)), v == now, cx)
            .h_7()
            .px(px(11.))
            .text_xs()
            .when(off, |b| b.disabled(true).cursor_default())
            .on_click(move |_, window, cx| pick(v, window, cx))
    }))
}

/// A slider and what it stands at.
fn percent(id: &'static str, state: &Entity<SliderState>, off: bool, cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let row = div().w(px(170.)).flex_none().flex().items_center().gap_2();
    row.child(widgets::slider(id, state, off, true, cx)).child(
        div()
            .w(px(36.))
            .flex_none()
            .text_right()
            .text_xs()
            .font_family(theme.mono_font_family.clone())
            .text_color(theme.muted_foreground)
            .child(format!("{}%", state.read(cx).value().end())),
    )
}

impl Render for Look {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = *cx.global::<Prefs>();
        // A whole line lights no word: what is about words keeps its place, dimmed.
        let line = prefs.fill == Fill::Line;
        let still = line || prefs.anim == Anim::None;
        let mut dim = |id: &'static str, off: bool, cx: &mut App| {
            let (dur, ease) = (motion::fast(cx), motion::enter(cx));
            motion::lerp(1., 0.5, motion::follow(id, off, dur, ease, false, window, cx))
        };
        let words = dim("lyrics-look-words", line, cx);
        // Under the animation's own dimming when the line is whole.
        let reach = dim("lyrics-look-reach", !line && still, cx);
        // The hint says what the pick does, and comes in with it.
        let (dur, ease) = (motion::fast(cx), motion::enter(cx));
        let hint_in = motion::arrive("lyrics-fill-hint", prefs.fill.key(), dur, &ease, window, cx);

        let fill = self.on(|p, f: &Fill| p.fill = *f, cx);
        let highlight = block(
            "HighlighterIcon",
            t("lyrics.highlight"),
            Some(div().opacity(hint_in).child(t(prefs.fill.hint())).into_any_element()),
            picks(
                "lyrics-fill",
                &Fill::ALL,
                prefs.fill,
                Fill::label,
                false,
                move |f, w, cx| fill(&f, w, cx),
                cx,
            ),
            cx,
        );
        let anim = self.on(|p, a: &Anim| p.anim = *a, cx);
        let animation = block(
            "Motion01Icon",
            t("settings.themes.lyrics_anim"),
            None,
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(picks(
                    "lyrics-anim",
                    &Anim::ALL,
                    prefs.anim,
                    Anim::label,
                    line,
                    move |a, w, cx| anim(&a, w, cx),
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .opacity(reach)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(t("settings.themes.lyrics_anim_strength")),
                        )
                        .child(percent("lyrics-strength", &self.strength, still, cx)),
                ),
            cx,
        )
        .opacity(words);
        let guess = setting_row(
            "MagicWand01Icon",
            t("lyrics.guess_timing"),
            Some(t("lyrics.guess_timing_hint")),
            Switch::new("lyrics-guess")
                .checked(prefs.guess)
                .disabled(line)
                .on_change(self.on(|p, on: &bool| p.guess = *on, cx))
                .flex_none()
                .into_any_element(),
            cx,
        )
        .opacity(words);
        let glow = setting_row(
            "BulbIcon",
            t("settings.themes.lyrics_glow"),
            None,
            percent("lyrics-glow", &self.glow, line, cx).into_any_element(),
            cx,
        )
        .opacity(words);
        let colors = self.colors(prefs.tint, cx);
        let color = block("ColorsIcon", t("lyrics.color"), None, colors, cx);

        // Settings has it as a row of its own.
        let delay = self.floating.then(|| {
            let control = self.delay(window, cx).into_any_element();
            setting_row("Timer01Icon", t("lyrics.delay"), Some(t("lyrics.delay_hint")), control, cx)
        });
        let size = self.size_row(prefs.size, cx);
        let border = cx.theme().border;
        let rows = div().flex().flex_col().children(
            [size, highlight, color, animation, glow, guess]
                .into_iter()
                .chain(delay)
                .map(|r| r.flex_none().border_t_1().border_color(border)),
        );
        let floating = self.floating;
        div()
            .flex()
            .flex_col()
            .when(floating, |d| {
                let max = (f32::from(crate::ui::page_size(window).height) - 120.).clamp(240., 640.);
                d.w(px(352.)).max_h(px(max)).overflow_hidden().rounded(theme::radius_xl())
            })
            .child(self.preview(prefs, cx))
            .child(match floating {
                // The sample stays in view while the rows under it scroll.
                true => div()
                    .id("lyrics-look-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(rows)
                    .into_any_element(),
                false => rows.into_any_element(),
            })
    }
}

/// A line of words sung once when it first shows, on a click, and after each pick. Its own view, so
/// its frames redraw nothing else.
struct Sample {
    words: Vec<LyricWord>,
    at: Option<Instant>,
    clock: Clock,
}

impl Sample {
    fn new(cx: &mut Context<Self>) -> Self {
        let line = LyricLine::simple(Some(0), t("lyrics.preview"));
        let mut words = guess_line(&[line], 0);
        for w in &mut words {
            let slow = |ms: u64| LEAD_MS + (ms as f64 * SLOW) as u64;
            (w.start_ms, w.end_ms) = (slow(w.start_ms), slow(w.end_ms));
        }
        if let Some(w) = words.last_mut() {
            w.end_ms = w.start_ms + LAST_MS;
        }
        // While a slider is dragged it is sung through, then again, not started over at each step.
        cx.observe_global::<Prefs>(|this, cx| {
            let end = this.words.last().map_or(0, |w| w.end_ms);
            if this.at.is_some_and(|at| at.elapsed() > Duration::from_millis(end)) {
                this.at = None;
            }
            cx.notify();
        })
        .detach();
        Sample { words, at: None, clock: Clock::default() }
    }

    fn play(&mut self, cx: &mut Context<Self>) {
        self.at = None;
        cx.notify();
    }
}

impl Render for Sample {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = *cx.global::<Prefs>();
        let ink = Ink { fade: fade_for(prefs.fill, false, cx), ..ink(&prefs, window, cx) };
        let ms = self.at.get_or_insert_with(Instant::now).elapsed().as_secs_f64() * 1000.;
        let line = div()
            .font_family(theme::heading())
            .text_size(px(SAMPLE_PX * prefs.size))
            .line_height(relative(1.25))
            .font_weight(FontWeight::BOLD);
        if prefs.fill == Fill::Line {
            let t = ((ms - LEAD_MS as f64) / LINE_MS).clamp(0., 1.) as f32;
            if t < 1. {
                window.request_animation_frame();
            }
            let text: String = self.words.iter().map(|w| w.text.as_str()).collect();
            return line.text_color(sweep::oklab_mix(ink.dim, ink.lit, t)).child(text);
        }
        self.clock.follow(&self.words, |w| ink.lasts(w), ms, Some(1.), window, cx);
        let words: Vec<&LyricWord> = self.words.iter().collect();
        line.text_color(ink.lit).child(sweep::run(
            &words,
            ms,
            true,
            true,
            FontWeight::BOLD,
            &ink,
            None,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_stop_at_their_ends() {
        assert_eq!(size_step(1., 1), Some(1.15));
        assert_eq!(size_step(0.85, -1), None);
        assert_eq!(size_step(1.5, 1), None);
    }
}
