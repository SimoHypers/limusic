//! What a page draws while it loads: the kit's `Skeleton` in the shape of what is coming
//! (`MediaCardSkeleton.svelte`, `TrackRowSkeleton.svelte`), so nothing moves when it lands. The
//! album, playlist and artist pages get one too where the web UI shows its loader, since a bare
//! spinner there says nothing about what is coming (2026-12-02).
//!
//! Each of these animates, which re-renders the view holding it every frame (D6). They only stand
//! in for a page that has nothing else to draw yet, so that view is these and little more.

use gpui::{div, prelude::*, px, relative, Div};
use gpui_component::skeleton::Skeleton;

use super::cards::{columns, fill, CARD_W, PICK_TEXT, PICK_W};
use crate::theme;

/// A card: the cover, a title line and a shorter subtitle.
pub fn card() -> Div {
    card_w(CARD_W)
}

/// A card `side` wide: the cover, a title line and a shorter subtitle.
fn card_w(side: f32) -> Div {
    div()
        .w(px(side))
        .flex_none()
        .flex()
        .flex_col()
        .gap_2()
        .child(Skeleton::new().size(px(side)).rounded(theme::radius_lg()))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(Skeleton::new().h(px(14.)).w(relative(0.75)).rounded(theme::radius_md()))
                .child(Skeleton::new().h_3().w(relative(0.5)).rounded(theme::radius_md())),
        )
}

/// A grid of `n` cards (`.card-grid`) across `width`, cut as the grid itself is.
pub fn grid(n: usize, width: f32) -> Div {
    let cols = columns(width);
    let w = fill(width, cols);
    div().grid().grid_cols(cols as u16).gap_4().children((0..n).map(|_| card_w(w)))
}

/// `rows` rows of `cols` 16:9 cards across `width`: videos, with their captions (`words`), or
/// playlists' banners, whose names are on them.
pub fn wide(rows: usize, cols: usize, width: f32, words: bool) -> Div {
    let w = fill(width, cols);
    div().grid().grid_cols(cols as u16).gap_4().children((0..rows * cols).map(|_| {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Skeleton::new().w(px(w)).h(px(w * 9. / 16.)).rounded(theme::radius_lg()))
            .when(words, |d| {
                d.child(Skeleton::new().h(px(14.)).w(relative(0.75)).rounded(theme::radius_md()))
                    .child(Skeleton::new().h_3().w(relative(0.5)).rounded(theme::radius_md()))
            })
    }))
}

/// Home's Top picks: a heading over a row of tall cards.
pub fn picks() -> Div {
    div().child(Skeleton::new().mb_3().h_6().w(px(120.)).rounded(theme::radius_md())).child(
        div().flex().gap_4().overflow_hidden().children((0..6).map(|_| {
            Skeleton::new()
                .w(px(PICK_W))
                .h(px(PICK_W + PICK_TEXT))
                .flex_none()
                .rounded(theme::radius_xl())
        })),
    )
}

/// `n` shelves, each a heading over a row of six cards (Home's `shelfSkeletons`).
pub fn shelves(n: usize) -> Div {
    div().flex().flex_col().gap_12().children((0..n).map(|_| {
        div()
            .child(Skeleton::new().mb_4().h_6().w(px(176.)).rounded(theme::radius_md()))
            .child(div().flex().gap_4().overflow_hidden().pb_2().children((0..6).map(|_| card())))
    }))
}

/// An album or playlist page: the header (cover, kicker, title, line, two pills, as
/// `DetailPage::header` lays them out) over `rows` song rows. An album's rows have no covers.
pub fn detail(thumbs: bool, rows: usize) -> Div {
    let side = 112.;
    let line = |h: f32, w: f32| Skeleton::new().h(px(h)).w(px(w)).rounded(theme::radius_md());
    let pill = |w: f32| Skeleton::new().h(px(40.)).w(px(w)).rounded(theme::radius_4xl());
    let art = Skeleton::new().size(px(side)).flex_none().rounded(theme::radius_xl());
    div()
        .child(
            div()
                .px_6()
                .pt_10()
                .pb_5()
                .flex()
                .flex_col()
                .gap_5()
                .child(
                    div().flex().items_end().gap_5().child(art).child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(line(12., 64.))
                            .child(line(30., 280.))
                            .child(line(14., 180.)),
                    ),
                )
                .child(div().flex().gap_3().child(pill(104.)).child(pill(112.))),
        )
        .child(div().px_4().children((0..rows).map(|_| row(thumbs))))
}

/// The artist page (D71): the hero `hero` tall with the name, two badges and the three buttons at
/// its foot, then the top songs.
pub fn artist(hero: f32) -> Div {
    let line = |h: f32, w: f32| Skeleton::new().h(px(h)).w(px(w)).rounded(theme::radius_md());
    let disc = |side: f32| Skeleton::new().size(px(side)).rounded_full();
    div()
        .child(
            div()
                .h(px(hero))
                .px_6()
                .pb_8()
                .flex()
                .flex_col()
                .justify_end()
                .gap_4()
                .child(line(64., 320.))
                .child(div().flex().gap_1p5().child(line(26., 150.)).child(line(26., 190.)))
                .child(
                    div()
                        .mt_2()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(disc(56.))
                        .child(disc(40.))
                        .child(disc(40.)),
                ),
        )
        .child(
            div().px_6().pt_8().child(line(24., 140.).mb_3()).children((0..5).map(|_| row(true))),
        )
}

/// The stats page under its title: the total, the line under it, `cols` tiles, the chart.
pub fn stats(cols: u16) -> Div {
    div()
        .pt_6()
        .child(Skeleton::new().h_16().w(px(288.)).rounded(theme::radius_lg()))
        .child(Skeleton::new().mt_4().h_4().w(px(224.)).rounded(theme::radius_md()))
        .child(
            div()
                .mt_8()
                .grid()
                .grid_cols(cols)
                .gap_3()
                .children((0..4).map(|_| Skeleton::new().h(px(84.)).rounded(theme::radius_2xl()))),
        )
        .child(Skeleton::new().mt_12().h(px(224.)).rounded(theme::radius_2xl()))
}

/// The band over Library ▸ Songs and Uploads (`h-36 rounded-2xl` in `LibrarySongs.svelte`).
pub fn band() -> Div {
    div().pb_4().child(Skeleton::new().h(px(144.)).rounded(theme::radius_2xl()))
}

/// A song row: the cover unless `thumb` is off, title over artists, the length.
pub fn row(thumb: bool) -> Div {
    div()
        .h(px(56.))
        .p_2()
        .flex()
        .items_center()
        .gap_3()
        .when(thumb, |d| d.child(Skeleton::new().size_10().flex_none().rounded(theme::radius_md())))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(Skeleton::new().h(px(14.)).w(relative(1. / 3.)).rounded(theme::radius_md()))
                .child(Skeleton::new().h_3().w(relative(0.2)).rounded(theme::radius_md())),
        )
        .child(Skeleton::new().h_3().w_8().flex_none().rounded(theme::radius_md()))
}
