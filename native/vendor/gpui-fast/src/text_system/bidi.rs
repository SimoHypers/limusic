//! LIMUSIC: right-to-left text (Arabic, Hebrew), wrapped, hit and drawn in the right order.
//!
//! GPUI takes a line's glyphs as the platform hands them over and treats their order on screen
//! as the order of the text: it breaks a paragraph from the left, looks an index up by walking
//! to the right, and puts a caret at the left edge of the character after it. All of that is
//! wrong as soon as a line holds Arabic or Hebrew.
//!
//! So a line with such text is placed again here, by the Unicode bidirectional algorithm (UAX #9),
//! from what the platform shaped: rows are broken in text order and each is then reordered on its
//! own (rules L1 and L2). The rows stand one after the other in x, each in screen order, which is
//! what the rest of GPUI expects of a wrapped line, so painting needs little else. Where each
//! character ended up is kept beside the glyphs, for the caret, the selection and hit testing.
//!
//! A paragraph's direction is that of its first strong letter (rules P2 and P3), left to right
//! when it has none, on every platform.
//!
//! Left-to-right text never comes here: [`PlacedLine::new`] looks for a right-to-left character
//! once, as the line is shaped, and leaves the line as it is when there is none.

use super::{FontId, LineLayout, ShapedGlyph, ShapedRun, WrapBoundary};
use crate::{Pixels, Point, point, px};
use derive_more::Deref;
use icu_segmenter::LineSegmenter;
use itertools::Either;
use smallvec::{SmallVec, smallvec};
use std::{ops::Range, sync::Arc};
use unicode_bidi::{Level, ParagraphBidiInfo};

/// Whether `text` is a right-to-left paragraph: its first strong letter is Arabic, Hebrew or the
/// like. Text without a strong letter reads left to right.
pub fn reads_right_to_left(text: &str) -> bool {
    needs_placing(text) && unicode_bidi::get_base_direction(text) == unicode_bidi::Direction::Rtl
}

/// Whether a character of `text` can put it out of left-to-right order.
pub(crate) fn needs_placing(text: &str) -> bool {
    let of_note = |c| {
        matches!(
            c,
            '\u{590}'..='\u{8FF}'
                // The right-to-left mark, embedding, override and isolate.
                | '\u{200F}' | '\u{202B}' | '\u{202E}' | '\u{2067}'
                | '\u{FB1D}'..='\u{FDFF}'
                | '\u{FE70}'..='\u{FEFC}'
                | '\u{10800}'..='\u{10FFF}'
                | '\u{1E800}'..='\u{1EFFF}'
        )
    };
    !text.is_ascii() && text.chars().any(|c| c >= '\u{590}' && of_note(c))
}

/// A shaped line, and where its characters are if some of it reads right to left.
#[derive(Default, Debug, Deref)]
pub struct PlacedLine {
    #[deref]
    line: LineLayout,
    bidi: Option<Box<Bidi>>,
}

impl From<LineLayout> for PlacedLine {
    fn from(line: LineLayout) -> Self {
        Self { line, bidi: None }
    }
}

/// Where the characters of a line with right-to-left text are, in the line's own x, in which its
/// rows follow each other.
#[derive(Clone, Debug)]
pub(crate) struct Bidi {
    /// Whether the paragraph reads right to left.
    rtl: bool,
    /// In text order.
    clusters: Vec<Cluster>,
    rows: SmallVec<[Row; 1]>,
    /// The bytes of the text.
    len: usize,
    /// Whether the last row left out text that did not fit (a line clamp).
    cut: bool,
}

/// Characters shaped as one: a letter with its marks, a ligature.
#[derive(Clone, Copy, Debug)]
struct Cluster {
    start: usize,
    left: Pixels,
    right: Pixels,
    rtl: bool,
}

#[derive(Clone, Copy, Debug)]
struct Row {
    /// The first of the row's clusters.
    first: usize,
    left: Pixels,
    right: Pixels,
}

impl Cluster {
    /// The edge the cluster is read from, and the one it is read to.
    fn edges(&self) -> (Pixels, Pixels) {
        if self.rtl {
            (self.right, self.left)
        } else {
            (self.left, self.right)
        }
    }

    /// The x of a caret before the byte `index` of a cluster that ends at `end`. Inside a
    /// ligature it goes as far as the bytes before it.
    fn caret(&self, index: usize, end: usize) -> Pixels {
        let (from, to) = self.edges();
        let read = index.clamp(self.start, end) - self.start;
        from + (to - from) * (read as f32 / (end - self.start).max(1) as f32)
    }
}

impl Bidi {
    fn row(&self, row: usize) -> (Row, &[Cluster]) {
        let end = self
            .rows
            .get(row + 1)
            .map_or(self.clusters.len(), |next| next.first);
        (self.rows[row], &self.clusters[self.rows[row].first..end])
    }

    /// The bytes of the text on `row`.
    pub(crate) fn text_range(&self, row: usize) -> Range<usize> {
        let start_of = |row: usize| self.rows.get(row).map(|row| self.clusters[row.first].start);
        let start = if row == 0 {
            0
        } else {
            start_of(row).unwrap_or(self.len)
        };
        start..start_of(row + 1).unwrap_or(self.len)
    }

    /// The x, from the left of `row`, of a caret before the byte `index` on it.
    fn x_for_index(&self, row: usize, index: usize) -> Pixels {
        let (bounds, clusters) = self.row(row);
        let ix = clusters
            .partition_point(|cluster| cluster.start <= index)
            .saturating_sub(1);
        let end = clusters
            .get(ix + 1)
            .map_or(self.text_range(row).end, |next| next.start);
        clusters[ix].caret(index, end) - bounds.left
    }

    /// The character at `x`, from the left of `row`: its start, and the caret nearest to `x`.
    fn hit(&self, row: usize, x: Pixels) -> Option<(usize, usize)> {
        let (bounds, clusters) = self.row(row);
        let x = x + bounds.left;
        let ix = clusters
            .iter()
            .position(|cluster| cluster.left <= x && x < cluster.right)?;
        let cluster = clusters[ix];
        let end = clusters
            .get(ix + 1)
            .map_or(self.text_range(row).end, |next| next.start);
        let left_half = x - cluster.left < cluster.right - x;
        Some((
            cluster.start,
            if left_half == cluster.rtl {
                end
            } else {
                cluster.start
            },
        ))
    }

    /// The caret at the end of `row` that `x`, left or right of its text, lies beyond.
    fn beyond(&self, row: usize, x: Pixels) -> usize {
        let text = self.text_range(row);
        if (x < px(0.)) == self.rtl {
            text.end
        } else {
            text.start
        }
    }

    fn closest_index(&self, row: usize, x: Pixels) -> usize {
        self.hit(row, x)
            .map_or_else(|| self.beyond(row, x), |(_, caret)| caret)
    }
}

impl PlacedLine {
    /// `line`, shaped from `text`, placed again if some of it reads right to left.
    pub(crate) fn new(line: LineLayout, text: &str) -> Self {
        if !needs_placing(text) {
            return line.into();
        }
        place(clusters_of(&line, text), &line, text, None, None).0
    }

    /// `self`, which has right-to-left text and was shaped from `text` without a width, wrapped at
    /// `wrap_width` into at most `max_lines` rows.
    #[cold]
    pub(crate) fn wrap(
        &self,
        text: &str,
        wrap_width: Pixels,
        max_lines: Option<usize>,
    ) -> (Arc<Self>, SmallVec<[WrapBoundary; 1]>) {
        let wrap = (self.width > wrap_width).then_some((wrap_width, max_lines));
        let (line, boundaries) = place(clusters_of(self, text), self, text, None, wrap);
        (Arc::new(line), boundaries)
    }

    /// Whether some of the line reads right to left.
    pub fn has_right_to_left(&self) -> bool {
        self.bidi.is_some()
    }

    /// Whether the line, as a paragraph, reads right to left.
    pub fn right_to_left(&self) -> bool {
        self.bidi.as_ref().is_some_and(|bidi| bidi.rtl)
    }

    /// Whether a line clamp left out text that did not fit.
    pub(crate) fn cut(&self) -> bool {
        self.bidi.as_ref().is_some_and(|bidi| bidi.cut)
    }

    /// Whether the rows are the ones a limit of `max_lines` gives.
    pub(crate) fn clamped_to(&self, max_lines: Option<usize>) -> bool {
        self.bidi.as_ref().is_none_or(|bidi| {
            let rows = bidi.rows.len();
            max_lines.map_or(!bidi.cut, |max| rows <= max && (!bidi.cut || rows == max))
        })
    }

    /// How wide the text on `row` is, in a line that has right-to-left text.
    pub(crate) fn row_width(&self, row: usize) -> Pixels {
        self.bidi
            .as_ref()
            .and_then(|bidi| bidi.rows.get(row))
            .map_or(self.width, |row| row.right - row.left)
    }

    pub(crate) fn bidi(&self) -> Option<&Bidi> {
        self.bidi.as_deref()
    }

    /// The line placed as part of a paragraph that reads right to left, or left to right, rather
    /// than by its own first letter: a row of a wrapped text field, shaped by itself.
    pub(crate) fn in_paragraph(&self, text: &str, rtl: bool) -> Self {
        let base = if rtl { Level::rtl() } else { Level::ltr() };
        place(clusters_of(self, text), self, text, Some(base), None).0
    }

    /// [`LineLayout::index_for_x`].
    pub fn index_for_x(&self, x: Pixels) -> Option<usize> {
        match &self.bidi {
            Some(bidi) if x < px(0.) => Some(bidi.beyond(0, x)),
            Some(bidi) => bidi.hit(0, x).map(|(index, _)| index),
            None => self.line.index_for_x(x),
        }
    }

    /// [`LineLayout::closest_index_for_x`].
    pub fn closest_index_for_x(&self, x: Pixels) -> usize {
        match &self.bidi {
            Some(bidi) => bidi.closest_index(0, x),
            None => self.line.closest_index_for_x(x),
        }
    }

    /// [`LineLayout::x_for_index`].
    pub fn x_for_index(&self, index: usize) -> Pixels {
        match &self.bidi {
            Some(bidi) => bidi.x_for_index(0, index),
            None => self.line.x_for_index(index),
        }
    }

    /// Where the characters in `range` are along the line, left to right: one stretch, or
    /// several when the range takes in text of both directions.
    pub fn stretches(&self, range: Range<usize>) -> SmallVec<[Range<Pixels>; 1]> {
        let Some(bidi) = &self.bidi else {
            return smallvec![self.x_for_index(range.start)..self.x_for_index(range.end)];
        };
        let ends = bidi
            .clusters
            .iter()
            .skip(1)
            .map(|next| next.start)
            .chain([bidi.len]);
        let mut parts: Vec<_> = bidi
            .clusters
            .iter()
            .zip(ends)
            .filter(|(cluster, end)| cluster.start < range.end && range.start < *end)
            .map(|(cluster, end)| {
                let (a, b) = (
                    cluster.caret(range.start, end),
                    cluster.caret(range.end, end),
                );
                a.min(b)..a.max(b)
            })
            .collect();
        parts.sort_by(|a, b| a.start.0.total_cmp(&b.start.0));
        let mut stretches: SmallVec<[Range<Pixels>; 1]> = SmallVec::new();
        for part in parts {
            match stretches.last_mut() {
                // Sums of the same widths, so they meet but for rounding.
                Some(last) if part.start - last.end < px(0.01) => last.end = last.end.max(part.end),
                _ => stretches.push(part),
            }
        }
        stretches
    }

    /// [`LineLayout::split_at`], given the text the line was shaped from.
    pub(crate) fn split_at(&self, text: &str, byte_index: usize) -> (Self, Self) {
        let Some(bidi) = &self.bidi else {
            let (left, right) = self.line.split_at(byte_index);
            return (left.into(), right.into());
        };
        let base = Some(if bidi.rtl { Level::rtl() } else { Level::ltr() });
        let mut before = clusters_of(self, text);
        let mut after = before.split_off(before.partition_point(|c| c.start < byte_index));
        for cluster in &mut after {
            cluster.start -= byte_index;
            for (_, glyph) in &mut cluster.glyphs {
                glyph.index -= byte_index;
            }
        }
        (
            place(before, self, &text[..byte_index], base, None).0,
            place(after, self, &text[byte_index..], base, None).0,
        )
    }
}

impl super::WrappedLineLayout {
    /// Hit testing for a line with right-to-left text. See [`Self::index_for_position`].
    pub(super) fn bidi_index_for_position(
        &self,
        bidi: &Bidi,
        position: Point<Pixels>,
        line_height: Pixels,
        closest: bool,
    ) -> Result<usize, usize> {
        let row = (position.y / line_height) as usize;
        if row >= bidi.rows.len() {
            return Err(0);
        }
        match bidi.hit(row, position.x) {
            Some((_, caret)) if closest => Ok(caret),
            Some((index, _)) => Ok(index),
            None => Err(bidi.beyond(row, position.x)),
        }
    }

    /// The caret in a line with right-to-left text. See [`Self::position_for_index`].
    pub(super) fn bidi_position_for_index(
        &self,
        bidi: &Bidi,
        index: usize,
        line_height: Pixels,
    ) -> Option<Point<Pixels>> {
        // An index two rows share is the end of the first, as in left-to-right text.
        let row = (0..bidi.rows.len()).find(|&row| index <= bidi.text_range(row).end)?;
        Some(point(
            bidi.x_for_index(row, index),
            row as f32 * line_height,
        ))
    }
}

/// A cluster as the platform shaped it.
struct Shaped {
    start: usize,
    left: Pixels,
    width: Pixels,
    glyphs: SmallVec<[(FontId, ShapedGlyph); 1]>,
}

/// The clusters of `line`, which has a single row, in text order. The platforms do not agree on
/// the order of the glyphs of a line, only on where each is.
fn clusters_of(line: &LineLayout, text: &str) -> Vec<Shaped> {
    let mut glyphs: Vec<_> = line
        .runs
        .iter()
        .flat_map(|run| run.glyphs.iter().map(|glyph| (run.font_id, glyph.clone())))
        .collect();
    // The leftmost glyph of a cluster comes first: a row starts at its first glyph.
    glyphs.sort_by(|(_, a), (_, b)| {
        a.index
            .cmp(&b.index)
            .then(a.position.x.0.total_cmp(&b.position.x.0))
    });
    let mut clusters: Vec<Shaped> = Vec::with_capacity(glyphs.len());
    for (font_id, glyph) in glyphs {
        match clusters.last_mut() {
            Some(last) if last.start == glyph.index => last.glyphs.push((font_id, glyph)),
            _ => clusters.push(Shaped {
                start: glyph.index,
                left: glyph.position.x,
                width: px(0.),
                glyphs: smallvec![(font_id, glyph)],
            }),
        }
    }
    // A cluster ends where the next one on screen begins. One without a width stands where its
    // neighbour does, and which comes first is told by the direction they read in.
    let levels = ParagraphBidiInfo::new(text, None).levels;
    let mut order: Vec<(f32, isize, usize)> = clusters
        .iter()
        .enumerate()
        .map(|(ix, cluster)| {
            let rtl = levels
                .get(cluster.start)
                .is_some_and(|level| level.is_rtl());
            (
                cluster.left.0,
                if rtl { -(ix as isize) } else { ix as isize },
                ix,
            )
        })
        .collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for (&(left, _, ix), next) in order.iter().zip(
        order
            .iter()
            .skip(1)
            .map(|next| next.0)
            .chain([line.width.0]),
    ) {
        clusters[ix].width = px((next - left).max(0.));
    }
    clusters
}

/// Breaks `clusters` into rows no wider than `wrap_width`, in text order: the first cluster of
/// each row, and the first one left out, if the last of `max_lines` rows cannot take them all.
/// The spaces a row ends with take no room.
fn break_rows(
    clusters: &mut [Shaped],
    text: &str,
    wrap_width: Pixels,
    max_lines: Option<usize>,
) -> (SmallVec<[usize; 1]>, Option<usize>) {
    let is_space =
        |cluster: &Shaped| text[cluster.start..].starts_with(|c: char| c.is_whitespace());
    let mut rows: SmallVec<[usize; 1]> = smallvec![0];
    // The breaks `LineWrapper::break_indices` finds, by way of bytes: a second user of its iterator
    // keeps the compiler from inlining it where left-to-right text wraps, which cost that 4%.
    let segmenter = LineSegmenter::new_for_non_complex_scripts(Default::default());
    let mut breaks = segmenter.segment_utf8(text.as_bytes()).peekable();
    let mut candidate = None;
    let mut width = px(0.);
    for ix in 0..clusters.len() {
        let start = clusters[ix].start;
        while breaks.next_if(|index| *index < start).is_some() {}
        if ix > rows[rows.len() - 1] && breaks.peek() == Some(&start) {
            candidate = Some((ix, width));
        }
        while !is_space(&clusters[ix])
            && width + clusters[ix].width > wrap_width
            && ix > rows[rows.len() - 1]
        {
            let (at, width_before) = candidate.take().unwrap_or((ix, width));
            let row = &mut clusters[rows[rows.len() - 1]..at];
            for space in row.iter_mut().rev().take_while(|cluster| is_space(cluster)) {
                space.width = px(0.);
            }
            if max_lines.is_some_and(|max_lines| rows.len() >= max_lines) {
                return (rows, Some(at));
            }
            rows.push(at);
            width -= width_before;
        }
        width += clusters[ix].width;
    }
    (rows, None)
}

/// Places `clusters`, the clusters of `line`, in the order they are read in: `text` as one
/// paragraph, in the direction of its first strong letter unless `base` says, and in rows if
/// `wrap` gives a width and a limit to their number. Gives where the rows after the first begin.
fn place(
    mut clusters: Vec<Shaped>,
    line: &LineLayout,
    text: &str,
    base: Option<Level>,
    wrap: Option<(Pixels, Option<usize>)>,
) -> (PlacedLine, SmallVec<[WrapBoundary; 1]>) {
    let info = ParagraphBidiInfo::new(text, base);
    let (firsts, cut) = match wrap {
        Some((width, max_lines)) => break_rows(&mut clusters, text, width, max_lines),
        None => (smallvec![0], None),
    };
    let mut bidi = Bidi {
        rtl: info.paragraph_level.is_rtl(),
        clusters: clusters
            .iter()
            .map(|cluster| Cluster {
                start: cluster.start,
                left: px(0.),
                right: px(0.),
                rtl: false,
            })
            .collect(),
        rows: firsts
            .iter()
            .map(|&first| Row {
                first,
                left: px(0.),
                right: px(0.),
            })
            .collect(),
        len: text.len(),
        cut: cut.is_some(),
    };
    let mut runs: Vec<ShapedRun> = Vec::with_capacity(line.runs.len());
    let mut boundaries = SmallVec::new();
    let mut x = px(0.);
    if !clusters.is_empty() {
        for row in 0..firsts.len() {
            bidi.rows[row].left = x;
            let (levels, visual) = info.visual_runs(bidi.text_range(row));
            for run in visual {
                let rtl = levels[run.start].is_rtl();
                let at = |index| clusters.partition_point(|cluster| cluster.start < index);
                let within = at(run.start)..at(run.end);
                let ordered = if rtl {
                    Either::Left(within.rev())
                } else {
                    Either::Right(within)
                };
                for ix in ordered {
                    let cluster = &clusters[ix];
                    let shown = cut.is_none_or(|cut| ix < cut);
                    let left = x;
                    if shown {
                        x += cluster.width;
                    }
                    let place = &mut bidi.clusters[ix];
                    (place.left, place.right, place.rtl) = (left, x, rtl);
                    if !shown {
                        continue;
                    }
                    for (font_id, glyph) in &cluster.glyphs {
                        if runs.last().is_none_or(|run| run.font_id != *font_id) {
                            runs.push(ShapedRun {
                                font_id: *font_id,
                                glyphs: Vec::new(),
                            });
                        }
                        let run_ix = runs.len() - 1;
                        let glyphs = &mut runs[run_ix].glyphs;
                        if boundaries.len() < row {
                            boundaries.push(WrapBoundary {
                                run_ix,
                                glyph_ix: glyphs.len(),
                            });
                        }
                        glyphs.push(ShapedGlyph {
                            position: point(
                                left + (glyph.position.x - cluster.left),
                                glyph.position.y,
                            ),
                            ..glyph.clone()
                        });
                    }
                }
            }
            bidi.rows[row].right = x;
        }
    }
    let line = LineLayout {
        font_size: line.font_size,
        width: x,
        ascent: line.ascent,
        descent: line.descent,
        runs,
        len: text.len(),
    };
    let bidi = (!clusters.is_empty()).then(|| Box::new(bidi));
    (PlacedLine { line, bidi }, boundaries)
}
