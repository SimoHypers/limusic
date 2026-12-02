//! What a page draws while it loads: the kit's `Skeleton` in the shape of what is coming
//! (`MediaCardSkeleton.svelte`, `TrackRowSkeleton.svelte`), so nothing moves when it lands, and
//! the kit's `Spinner` where the web UI shows its loader.
//!
//! Each of these animates, which re-renders the view holding it every frame (D6). They only stand
//! in for a page that has nothing else to draw yet, so that view is these and little more.

use gpui::{div, prelude::*, px, relative, Div};
use gpui_component::skeleton::Skeleton;
use gpui_component::spinner::Spinner;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};

use super::cards::CARD_W;
use super::tracks::Hi;
use crate::theme;

/// The web UI's `rounded` on a skeleton's text lines.
const LINE_R: f32 = 4.;

/// A card: the cover, a title line and a shorter subtitle.
pub fn card() -> Div {
    let side = CARD_W - 16.;
    div()
        .w(px(CARD_W))
        .flex_none()
        .p_2()
        .flex()
        .flex_col()
        .gap_2()
        .child(Skeleton::new().size(px(side)).rounded(theme::radius_lg()))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(Skeleton::new().h(px(14.)).w(relative(0.75)).rounded(px(LINE_R)))
                .child(Skeleton::new().h_3().w(relative(0.5)).rounded(px(LINE_R))),
        )
}

/// A grid of `n` cards (`.card-grid`).
pub fn grid(n: usize) -> Div {
    div().flex().flex_wrap().gap_2().children((0..n).map(|_| card()))
}

/// `n` shelves, each a heading over a row of six cards (Home's `shelfSkeletons`).
pub fn shelves(n: usize) -> Div {
    div().flex().flex_col().gap_12().children((0..n).map(|_| {
        div()
            .child(Skeleton::new().mb_4().h_6().w(px(176.)).rounded(px(LINE_R)))
            .child(div().flex().gap_2().overflow_hidden().pb_2().children((0..6).map(|_| card())))
    }))
}

/// A song row: cover, title over artists, the length.
pub fn row() -> Div {
    div()
        .h(px(56.))
        .p_2()
        .flex()
        .items_center()
        .gap_3()
        .child(Skeleton::new().size_10().flex_none().rounded(theme::radius_md()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(Skeleton::new().h(px(14.)).w(relative(1. / 3.)).rounded(px(LINE_R)))
                .child(Skeleton::new().h_3().w(relative(0.2)).rounded(px(LINE_R))),
        )
        .child(Skeleton::new().h_3().w_8().flex_none().rounded(px(LINE_R)))
}

/// The web UI's loader (`LimusicLoader.svelte`), centred in a padded block.
// shortcut: the kit's turning arc, not the web UI's logo loader (an arc round a note that traces
// itself); that one is a named transition for the motion pass (D12).
pub fn spinner(cx: &gpui::App) -> Div {
    div().w_full().py_10().flex().justify_center().child(
        Spinner::new().icon(Icon::new(Hi("Loading03Icon"))).large().color(cx.theme().primary),
    )
}
