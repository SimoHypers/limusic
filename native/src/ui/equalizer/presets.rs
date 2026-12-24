//! The equalizer's ready-made shapes, and the tile that shows one as its own small curve.

use gpui::{
    canvas, div, point, prelude::*, px, AnyElement, App, ClickEvent, ElementId, FontWeight, Hsla,
    PathBuilder, Window,
};
use gpui_component::ActiveTheme as _;
use limusic_core::equalizer::Shape;

use super::super::motion;
use super::graph::{sketch, Curve, TOP};
use crate::theme;

/// What each does to the ten octaves from 31 Hz to 16 kHz, in dB. Flat comes first.
const BUILT_IN: [(&str, [f64; 10]); 17] = [
    ("dialogs.equalizer.presets.flat", [0.; 10]),
    ("dialogs.equalizer.presets.bass_boost", [6., 5.5, 4., 2., 0.5, 0., 0., 0., 0., 0.]),
    ("dialogs.equalizer.presets.less_bass", [-6., -5.5, -4., -2., -0.5, 0., 0., 0., 0., 0.]),
    ("dialogs.equalizer.presets.treble_boost", [0., 0., 0., 0., 0., 0.5, 2., 4., 5.5, 6.]),
    ("dialogs.equalizer.presets.less_treble", [0., 0., 0., 0., 0., -0.5, -2., -4., -5.5, -6.]),
    ("dialogs.equalizer.presets.vocals", [-3., -2.5, -1.5, 0.5, 2.5, 4., 4., 3., 1., 0.]),
    ("dialogs.equalizer.presets.warm", [2., 3., 3., 2., 1., 0., -1., -2., -2.5, -3.]),
    ("dialogs.equalizer.presets.quiet", [6., 4.5, 2., 0., -1., -1., 0., 1.5, 4., 5.]),
    ("dialogs.equalizer.presets.small_speakers", [-8., -3., 3., 4., 2., 0., 0., 1., 2., 2.]),
    ("dialogs.equalizer.presets.rock", [4.5, 3.5, 2., 0., -1., -0.5, 1., 2.5, 3.5, 4.]),
    ("dialogs.equalizer.presets.pop", [-1., 0., 1.5, 3., 3.5, 2.5, 1., 0., 0.5, 1.]),
    ("dialogs.equalizer.presets.electronic", [5., 4.5, 2., 0., -1.5, 0.5, 1., 2., 4., 4.5]),
    ("dialogs.equalizer.presets.hip_hop", [5.5, 4.5, 2.5, 1.5, -0.5, -0.5, 1., 0.5, 2., 2.5]),
    ("dialogs.equalizer.presets.jazz", [3., 2., 1., 1.5, -1., -1., 0., 1., 2., 3.]),
    ("dialogs.equalizer.presets.classical", [3.5, 2.5, 1.5, 0.5, -0.5, -0.5, 0., 1.5, 2.5, 3.]),
    ("dialogs.equalizer.presets.acoustic", [3.5, 3.5, 2.5, 1., 1.5, 1.5, 2.5, 3., 2.5, 1.5]),
    ("dialogs.equalizer.presets.speech", [-8., -5., -1.5, 1., 2.5, 3.5, 3.5, 2.5, 0., -2.]),
];

/// A shape on a tile, with the curve it draws.
#[derive(Clone)]
pub struct Tile {
    /// A translation key for one of ours, the listener's own words for one of theirs.
    pub name: String,
    pub shape: Shape,
    pub curve: Curve,
}

impl Tile {
    pub fn new(name: String, shape: Shape) -> Self {
        Tile { name, curve: sketch(&shape), shape }
    }
}

pub fn built_in() -> Vec<Tile> {
    BUILT_IN.iter().map(|(key, l)| Tile::new((*key).to_owned(), Shape::Sliders(*l))).collect()
}

/// The tile: the curve over its name, in the accent while it is what plays.
pub fn face(
    id: ElementId,
    name: String,
    curve: Curve,
    on: bool,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    motion::hovered(id.clone(), move |h, window, cx| {
        let lit = motion::follow(
            motion::key(id.clone(), "on"),
            on,
            motion::HOVER,
            motion::hover_curve(),
            false,
            window,
            cx,
        );
        let theme = cx.theme();
        let (fg, muted, primary) = (theme.foreground, theme.muted_foreground, theme.primary);
        let edge = motion::mix(theme.border, fg.opacity(0.25), h.t);
        let line = motion::mix(muted.opacity(0.6), fg.opacity(0.8), h.t);
        let tip = name.clone();
        let el = div()
            .id(id)
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .rounded(theme::radius_lg())
            .border_1()
            .border_color(motion::mix(edge, primary, lit))
            .bg(primary.opacity(0.08 * lit))
            .px_2()
            .pt_1()
            .pb_1p5()
            .cursor_pointer()
            .on_click(click)
            // The whole name, where it may have been cut.
            .when(name.chars().count() > 13, |d| {
                d.tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
            })
            .child(line_of(curve, motion::mix(line, primary, lit), fg.opacity(0.1)))
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_center()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(motion::mix(muted, fg, lit.max(h.t)))
                    .child(name),
            );
        h.track(el).into_any_element()
    })
    .into_any_element()
}

fn line_of(curve: Curve, ink: Hsla, zero: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            let mid = b.center().y;
            let rule = gpui::Bounds::new(point(b.left(), mid), gpui::size(b.size.width, px(1.)));
            window.paint_quad(gpui::fill(rule, zero));
            // Twice as steep as the graph: most presets stay within half of its range.
            let k = b.size.height * (1. / TOP as f32);
            let mut line = PathBuilder::stroke(px(1.75));
            for (i, db) in curve.iter().enumerate() {
                let x = b.left() + b.size.width * (i as f32 / (curve.len() - 1) as f32);
                let y = (mid - k * *db).clamp(b.top() + px(1.), b.bottom() - px(1.));
                match i {
                    0 => line.move_to(point(x, y)),
                    _ => line.line_to(point(x, y)),
                }
            }
            if let Ok(line) = line.build() {
                window.paint_path(line, ink);
            }
        },
    )
    .w_full()
    .h(px(28.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_is_one_the_sliders_can_show_and_no_two_are_the_same() {
        let all = built_in();
        assert!(all[0].shape.is_flat());
        for (i, a) in all.iter().enumerate() {
            assert!(a.shape.valid(), "{}", a.name);
            assert!(all[i + 1..].iter().all(|b| b.shape != a.shape), "{}", a.name);
        }
    }
}
