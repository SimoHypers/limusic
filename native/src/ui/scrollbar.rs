//! The scrollbar of a `list`: a page's, drawn by the shell above the hover layer (a lit card's copy
//! would cover one inside the page, and its fade would draw the page again), and the sidebar's.

use gpui::{px, size, Bounds, ListState, Pixels, Point, Size};
use gpui_component::scroll::{Scrollbar, ScrollbarHandle};

/// A list whose bar ends `cut` short of its right edge and its foot: a side panel lies over the
/// one, the player bar's card over the other.
#[derive(Clone)]
struct Cut {
    list: ListState,
    cut: Size<Pixels>,
}

impl ScrollbarHandle for Cut {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        let b = self.list.viewport_bounds();
        Bounds::new(b.origin, (b.size - self.cut).max(&Size::default()))
    }

    fn offset(&self) -> Point<Pixels> {
        self.list.scroll_px_offset_for_scrollbar()
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        self.list.set_offset_from_scrollbar(offset);
    }

    /// The bar's own height and what the list scrolls, so its end is the list's end.
    fn content_size(&self) -> Size<Pixels> {
        self.viewport_bounds().size + self.list.max_offset_for_scrollbar().into()
    }

    fn start_drag(&self) {
        self.list.scrollbar_drag_started();
    }

    fn end_drag(&self) {
        self.list.scrollbar_drag_ended();
    }
}

/// `list`'s scrollbar, `right` in from its right edge (under 0: past it) and `foot` above its foot.
/// It places itself over the list from anywhere in the window. A drag notifies the view it is
/// drawn in, so one drawn outside the list's own view has to notify that one.
pub(super) fn over(list: &ListState, right: f32, foot: f32) -> Scrollbar {
    Scrollbar::vertical(&Cut { list: list.clone(), cut: size(px(right), px(foot)) })
}
