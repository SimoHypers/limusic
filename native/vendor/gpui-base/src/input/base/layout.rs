use std::{ops::Range, rc::Rc};

use gpui::{Bounds, Half, Pixels, ShapedLine, TextAlign, px};

use super::{WrappingIndent, display_map::LineLayout, element::clamp_horizontal_scroll_offset};

#[derive(Clone, Default)]
pub(crate) struct WhitespaceIndicators {
    pub(crate) space: ShapedLine,
    pub(crate) tab: ShapedLine,
}

#[derive(Clone)]
pub(super) struct LastLayout {
    pub(super) visible_range: Range<usize>,
    pub(super) visible_buffer_lines: Vec<usize>,
    pub(super) visible_line_byte_offsets: Vec<usize>,
    pub(super) visible_top: Pixels,
    pub(super) visible_range_offset: Range<usize>,
    pub(super) lines: Rc<Vec<LineLayout>>,
    pub(super) line_height: Pixels,
    pub(super) wrap_width: Option<Pixels>,
    pub(super) wrapping_indent: WrappingIndent,
    pub(super) line_number_width: Pixels,
    /// Width of one space in the editor font.
    ///
    /// Past the end of a line there are no glyphs to hit-test against, so this is the
    /// step used to measure how far past the end a pointer sits.
    pub(super) space_width: Pixels,
    pub(super) cursor_bounds: Option<Bounds<Pixels>>,
    pub(super) text_align: TextAlign,
    pub(super) content_width: Pixels,
    /// LIMUSIC: where the rows of a line that reads right to left end on the right, in a field
    /// that is given no alignment and does not scroll sideways past its rows (one line, or lines
    /// wrapped to its width). There is room for the caret after it.
    pub(super) right_edge: Option<Pixels>,
}

impl LastLayout {
    pub(crate) fn line(&self, row: usize) -> Option<&LineLayout> {
        let pos = self.visible_buffer_lines.binary_search(&row).ok()?;
        self.lines.get(pos)
    }

    /// LIMUSIC: [`Self::right_edge`], for `line`.
    fn right_edge_of(&self, line: &LineLayout) -> Option<Pixels> {
        self.right_edge.filter(|_| line.right_to_left())
    }

    /// LIMUSIC: the alignment `line` is painted with, and the width it is aligned in.
    pub(super) fn painted_align(&self, line: &LineLayout) -> (TextAlign, Pixels) {
        match self.right_edge_of(line) {
            Some(edge) => (TextAlign::Right, edge),
            None => (self.text_align, self.content_width),
        }
    }

    /// LIMUSIC: whether the field is one line that reads right to left. What does not fit is then
    /// out on the left, and the field scrolls from 0, its start, up.
    pub(super) fn scrolls_from_right(&self) -> bool {
        self.wrap_width.is_none()
            && self
                .lines
                .first()
                .is_some_and(|line| self.right_edge_of(line).is_some())
    }

    /// LIMUSIC: [`clamp_horizontal_scroll_offset`], for the way this text reads.
    pub(super) fn clamp_scroll_x(
        &self,
        offset: Pixels,
        scroll_width: Pixels,
        input_width: Pixels,
    ) -> Pixels {
        if self.scrolls_from_right() {
            offset.clamp(px(0.), (scroll_width - input_width).max(px(0.)))
        } else {
            clamp_horizontal_scroll_offset(offset, scroll_width, input_width, self.text_align)
        }
    }

    /// LIMUSIC: takes the line and the width of one of its rows, for right-to-left text, whose
    /// rows each end at the right edge.
    pub(super) fn alignment_offset(&self, line: &LineLayout, row_width: Pixels) -> Pixels {
        if let Some(edge) = self.right_edge_of(line) {
            return edge - row_width;
        }
        let line_width = line.longest_width;
        match self.text_align {
            TextAlign::Left => px(0.),
            TextAlign::Center => (self.content_width - line_width).half().max(px(0.)),
            TextAlign::Right => (self.content_width - line_width).max(px(0.)),
        }
    }
}
