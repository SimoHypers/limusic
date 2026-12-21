//! The order the glyphs of a shaped run sit in. Windows' DirectWrite hands the text system one run
//! at a time in reading order with the edge it is laid out from, so a run of Arabic has to be
//! placed right to left or every title reads backwards.

use gpui::{px, run_glyph_origins};

/// The advances DirectWrite reports for "داكر": د, ا, ك, ر in reading order.
const ADVANCES: [f32; 4] = [6.0, 2.0, 6.5, 8.0];

fn origins(is_rtl: bool, left: f32) -> Vec<f32> {
    run_glyph_origins(is_rtl, px(left), ADVANCES.map(|advance| (px(advance), px(0.))))
        .into_iter()
        .map(f32::from)
        .collect()
}

#[test]
fn an_arabic_run_starts_at_its_right_edge_and_walks_left() {
    let placed = origins(true, 22.5);
    assert_eq!(placed, vec![16.5, 14.5, 8.0, 0.0]);
    assert!(
        placed.windows(2).all(|pair| pair[0] > pair[1]),
        "an Arabic run reads right to left: {placed:?}"
    );
}

#[test]
fn a_latin_run_starts_at_its_left_edge_and_walks_right() {
    let placed = origins(false, 10.0);
    assert_eq!(placed, vec![10.0, 16.0, 18.0, 24.5]);
    assert!(
        placed.windows(2).all(|pair| pair[0] < pair[1]),
        "a Latin run reads left to right: {placed:?}"
    );
}

#[test]
fn a_glyphs_offset_moves_it_within_its_advance() {
    let placed =
        run_glyph_origins(true, px(20.), [(px(6.), px(0.)), (px(4.), px(1.)), (px(4.), px(-1.))]);
    assert_eq!(placed, vec![px(14.), px(9.), px(7.)]);
}
