//! A page's list of rows used with the keyboard (D210): one tab stop for the whole list, and a
//! cursor that names a row by its place and what it holds. No row has a focus handle, so a long list
//! still builds only the rows on screen, and a row that scrolls away loses nothing.

use gpui::{
    actions, anchored, deferred, div, prelude::*, px, Anchor, AnyElement, App, Context, Entity,
    FocusHandle, KeyBinding, KeyDownEvent, Pixels, Point, Subscription, Window,
};
use gpui_component::menu::PopupMenu;

const KEYS: &str = "Rows";
actions!(rows, [Up, Down, PageUp, PageDown, First, Last, Menu]);

/// Bound, so that the app's own shortcuts leave these keys to the list while it has the focus
/// (`keys.rs`). Space, Left and Right are not: they still pause and seek.
pub(super) fn init(cx: &mut App) {
    let rows = Some(KEYS);
    cx.bind_keys([
        KeyBinding::new("up", Up, rows),
        KeyBinding::new("down", Down, rows),
        KeyBinding::new("pageup", PageUp, rows),
        KeyBinding::new("pagedown", PageDown, rows),
        KeyBinding::new("home", First, rows),
        KeyBinding::new("end", Last, rows),
        KeyBinding::new("menu", Menu, rows),
        KeyBinding::new("shift-f10", Menu, rows),
    ]);
}

/// What a key asks of the list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Key {
    Line(isize),
    Page(isize),
    First,
    Last,
    /// Enter: what a click on the row does.
    Press,
    /// The menu key or Shift+F10: what a right-click does.
    Menu,
    /// Esc, on its way to the shell, which closes what is open before the list lets go.
    Leave,
}

/// The row `key` goes to from row `at` of `len`, with `page` rows in view. It stops at the ends.
pub(super) fn step(at: usize, key: Key, len: usize, page: usize) -> usize {
    let by = match key {
        Key::Line(by) => by,
        Key::Page(by) => by * page.max(1) as isize,
        Key::First => return 0,
        Key::Last => return len.saturating_sub(1),
        Key::Press | Key::Menu | Key::Leave => 0,
    };
    at.saturating_add_signed(by).min(len.saturating_sub(1))
}

/// Where a row at `y` goes so that all of it shows, its top between `top` and `bottom`: none when
/// it does already.
pub(super) fn reveal(y: Pixels, top: Pixels, bottom: Pixels) -> Option<Pixels> {
    if y < top {
        Some(top)
    } else {
        (y > bottom).then_some(bottom.max(top))
    }
}

/// The first of `len` rows, each `height` tall and the first at `y`, that starts at `top` or below.
pub(super) fn first_shown(y: Pixels, top: Pixels, height: f32, len: usize) -> usize {
    // A cast from a float stops at the ends, endless ones too.
    ((f32::from(top - y) / height).ceil() as usize).min(len.saturating_sub(1))
}

/// Where the row that was at `at` and held `held` is among `len` rows, and what is there.
fn placed<K: PartialEq>(
    at: usize,
    held: Option<K>,
    len: usize,
    key: impl Fn(usize) -> Option<K>,
) -> Option<(usize, Option<K>)> {
    let last = len.checked_sub(1)?;
    let same = |n: &usize| held.is_some() && key(*n) == held;
    let at = match at {
        at if at <= last && same(&at) => at,
        _ if held.is_none() => at.min(last),
        _ => (0..len).find(same).unwrap_or(at.min(last)),
    };
    Some((at, key(at)))
}

/// Where the keyboard is in a list whose rows are told apart by a `K`.
pub(super) struct Cursor<K> {
    pub focus: FocusHandle,
    /// The row's place, and what it held; without that, whatever is at the place now.
    at: Option<(usize, Option<K>)>,
    /// The list had the focus, or its menu did, the last time the page drew.
    on: bool,
    menu: Option<(Entity<PopupMenu>, Point<Pixels>, Subscription)>,
}

impl<K: PartialEq> Cursor<K> {
    pub fn new(cx: &App) -> Self {
        Cursor { focus: cx.focus_handle().tab_stop(true), at: None, on: false, menu: None }
    }

    pub fn set(&mut self, at: usize, key: Option<K>) {
        self.at = Some((at, key));
    }

    /// The row is about to move away: the cursor stays where it is, on the row that takes its place.
    pub fn stay(&mut self) {
        if let Some((_, key)) = &mut self.at {
            *key = None;
        }
    }

    /// The cursor's place among the `len` rows as they are now: it goes with its row through a sort
    /// or a filter, and when the row is gone the one that took its place has it.
    pub fn place(&mut self, len: usize, key: impl Fn(usize) -> Option<K>) -> Option<usize> {
        let (at, held) = self.at.take()?;
        self.at = placed(at, held, len, key);
        self.at.as_ref().map(|(at, _)| *at)
    }

    /// Whether the list has the keyboard (its open menu counts), and whether it just came.
    pub fn watch(&mut self, window: &Window) -> (bool, bool) {
        let on = self.focus.is_focused(window) || self.menu.is_some();
        let came = on && !self.on;
        self.on = on;
        (on, came)
    }

    /// Show `menu`, its top right corner at `at`. It takes the focus; it was made with
    /// `action_context(focus)`, which is what gives it back.
    pub fn open(
        &mut self,
        menu: Entity<PopupMenu>,
        at: Point<Pixels>,
        closed: Subscription,
        window: &mut Window,
        cx: &mut App,
    ) {
        gpui::Focusable::focus_handle(&menu, cx).focus(window, cx);
        self.menu = Some((menu, at, closed));
    }

    pub fn closed(&mut self) {
        self.menu = None;
    }

    /// The list's tab stop, drawn beside the list and never in it, with the menu while it is open.
    /// `live`: something may be over the page, and then the keys are not the list's.
    pub fn stop<P: 'static>(
        &self,
        live: bool,
        on_key: impl Fn(&mut P, Key, &mut Window, &mut Context<P>) + Clone + 'static,
        window: &Window,
        cx: &Context<P>,
    ) -> AnyElement {
        let menu = self.menu.as_ref().map(|(menu, at, _)| {
            // As the kit draws a right-click's menu: a scroll under it goes nowhere.
            let all = window.viewport_size();
            let menu = anchored()
                .position(*at)
                .snap_to_window_with_margin(px(8.))
                .anchor(Anchor::TopRight)
                .child(menu.clone());
            deferred(
                anchored().child(
                    div()
                        .w(all.width)
                        .h(all.height)
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .child(menu),
                ),
            )
            .with_priority(gpui_base::POPUP_PRIORITY)
        });
        macro_rules! keys {
            ($el:expr, $($action:ident => $key:expr),*) => {
                $el$(.on_action({
                    let on_key = on_key.clone();
                    cx.listener(move |this, _: &$action, window, cx| on_key(this, $key, window, cx))
                }))*
            };
        }
        let stop = div().absolute().size_0().track_focus(&self.focus);
        let stop = if live {
            let press = on_key.clone();
            keys!(stop.key_context(KEYS),
                Up => Key::Line(-1), Down => Key::Line(1),
                PageUp => Key::Page(-1), PageDown => Key::Page(1),
                First => Key::First, Last => Key::Last, Menu => Key::Menu)
            // Not an action: held down, that would play the song again and again.
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                if k.key == "enter" && !k.modifiers.modified() {
                    cx.stop_propagation();
                    if !ev.is_held {
                        press(this, Key::Press, window, cx);
                    }
                } else if k.key == "escape" {
                    press(this, Key::Leave, window, cx);
                }
            }))
        } else {
            stop
        };
        div().absolute().size_0().child(stop).children(menu).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_step_and_stop_at_the_ends() {
        assert_eq!(step(4, Key::Line(1), 10, 5), 5);
        assert_eq!(step(4, Key::Line(-1), 10, 5), 3);
        assert_eq!(step(0, Key::Line(-1), 10, 5), 0);
        assert_eq!(step(9, Key::Line(1), 10, 5), 9);
        assert_eq!(step(1, Key::Page(1), 10, 5), 6);
        assert_eq!(step(6, Key::Page(1), 10, 5), 9);
        assert_eq!(step(3, Key::Page(-1), 10, 5), 0);
        // A window too small for a whole row still moves.
        assert_eq!(step(3, Key::Page(1), 10, 0), 4);
        assert_eq!(step(7, Key::First, 10, 5), 0);
        assert_eq!(step(7, Key::Last, 10, 5), 9);
        assert_eq!(step(0, Key::Last, 0, 5), 0);
    }

    #[test]
    fn a_row_scrolls_only_as_far_as_it_must() {
        let see = |y: f32| reveal(px(y), px(40.), px(500.)).map(f32::from);
        assert_eq!(see(40.), None);
        assert_eq!(see(500.), None);
        assert_eq!(see(-16.), Some(40.));
        assert_eq!(see(556.), Some(500.));
        // A list far from what it has drawn cannot say how far.
        assert_eq!(see(f32::INFINITY), Some(500.));
        assert_eq!(see(f32::NEG_INFINITY), Some(40.));
        // Too low a window for the row: its top wins.
        assert_eq!(reveal(px(90.), px(40.), px(10.)), Some(px(40.)));
    }

    #[test]
    fn tab_lands_on_the_first_row_in_view() {
        let first = |y: f32| first_shown(px(y), px(40.), 56., 100);
        // Under the header, at the top of the page.
        assert_eq!(first(400.), 0);
        assert_eq!(first(40.), 0);
        // Half of row 0 is gone.
        assert_eq!(first(12.), 1);
        assert_eq!(first(40. - 56. * 7.), 7);
        assert_eq!(first(f32::INFINITY), 0);
        assert_eq!(first(f32::NEG_INFINITY), 99);
    }

    /// Without a window: the focus handle is the only part of a cursor that needs an app.
    fn place(at: usize, held: Option<char>, rows: &str) -> Option<(usize, Option<char>)> {
        let rows: Vec<char> = rows.chars().collect();
        placed(at, held, rows.len(), |n| rows.get(n).copied())
    }

    #[test]
    fn the_cursor_goes_with_its_row() {
        assert_eq!(place(1, Some('b'), "abc"), Some((1, Some('b'))));
        // A sort, a filter.
        assert_eq!(place(1, Some('b'), "cab"), Some((2, Some('b'))));
        assert_eq!(place(3, Some('d'), "d"), Some((0, Some('d'))));
        // A song the list holds twice keeps its own copy.
        assert_eq!(place(2, Some('a'), "aba"), Some((2, Some('a'))));
        // Taken out: the next one, or the new last.
        assert_eq!(place(1, Some('b'), "ac"), Some((1, Some('c'))));
        assert_eq!(place(2, Some('c'), "ab"), Some((1, Some('b'))));
        // Moved away on purpose: the cursor stays.
        assert_eq!(place(1, None, "acb"), Some((1, Some('c'))));
        assert_eq!(place(1, Some('b'), ""), None);
    }
}
