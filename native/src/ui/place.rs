//! Where the main window sits: kept as it changes, so it opens there again after the tray, the mini
//! player and the next launch (#1055), on the screen it was on (D197).
//!
//! Wayland tells no window where it is, so there only its size and whether it was maximized count.

use gpui::{
    point, px, size, App, Bounds, DisplayId, Pixels, PlatformDisplay, Point, Size, Window,
    WindowBounds,
};

use super::{nav, zoom};

const KEY: &str = "native_window";

/// Kept as one line, `x,y,width,height,maximized,screen`.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    /// The window's own size and spot, a maximized one's from before it was. On macOS the spot is
    /// counted from its screen's corner, elsewhere from the desktop's.
    at: Bounds<Pixels>,
    maximized: bool,
    /// The screen's lasting id, empty where there is none.
    screen: String,
}

impl Place {
    fn read(s: &str) -> Option<Self> {
        let mut parts = s.split(',');
        let mut next = || parts.next()?.parse::<f32>().ok().filter(|n| n.is_finite()).map(px);
        let at = Bounds { origin: point(next()?, next()?), size: size(next()?, next()?) };
        let (maximized, screen) = (parts.next()? == "true", parts.next()?.to_owned());
        Some(Self { at, maximized, screen })
    }

    fn write(&self) -> String {
        let Bounds { origin: o, size: s } = self.at;
        let [x, y, w, h] = [o.x, o.y, s.width, s.height].map(f32::from);
        format!("{x},{y},{w},{h},{},{}", self.maximized, self.screen)
    }

    /// Which of `screens` (its id, all of it, and all but its panels) the window goes on, and
    /// where: as it was, shrunk to a screen it is now too big for (#984), or in the middle of its
    /// own screen when that one moved. None when its middle is on no screen, one having been
    /// unplugged: a corner alone could be on one with nothing of the window in sight (#459).
    fn on(
        &self,
        screens: &[(String, Bounds<Pixels>, Bounds<Pixels>)],
    ) -> Option<(usize, Bounds<Pixels>)> {
        let holds = |all: &Bounds<Pixels>| all.contains(&self.at.center());
        let i = screens
            .iter()
            .position(|(id, ..)| !id.is_empty() && *id == self.screen)
            .or_else(|| screens.iter().position(|(_, all, _)| holds(all)))?;
        let (_, all, room) = &screens[i];
        let mut at = Bounds { size: fit(self.at.size, room.size), ..self.at };
        if !holds(all) {
            return Some((i, Bounds::centered_at(room.center(), at.size)));
        }
        if at.size.width < self.at.size.width {
            at.origin.x = room.origin.x;
        }
        if at.size.height < self.at.size.height {
            at.origin.y = room.origin.y;
        }
        Some((i, at))
    }
}

/// `s` within `room`, but never under the window's floor.
fn fit(s: Size<Pixels>, room: Size<Pixels>) -> Size<Pixels> {
    s.min(&room).max(&zoom::FLOOR)
}

fn id_of(d: &dyn PlatformDisplay) -> String {
    // X11 has one display for every screen, and gives it no id but zeros.
    d.uuid().ok().filter(|u| !u.is_nil()).map(|u| u.to_string()).unwrap_or_default()
}

fn kept(cx: &App) -> Option<Place> {
    Place::read(&nav::state(cx).db.get_setting(KEY)?)
}

/// Keep where `window`, the main one, is now. Fullscreen is theater mode's, which the next window
/// does not open in: what it was before stays kept.
pub(super) fn keep(window: &Window, cx: &App) {
    if window.is_fullscreen() {
        return;
    }
    let screen = window.display(cx);
    let wayland = cx.compositor_name() == "Wayland";
    // A Wayland window's own size counts the shadow round it, and the next window would add
    // another: it grew by 40 px every time.
    let bounds = if wayland { window.inner_window_bounds() } else { window.window_bounds() };
    let maximized = matches!(bounds, WindowBounds::Maximized(_));
    let mut at = bounds.get_bounds();
    let was = kept(cx);
    // Linux has no honest size to go back to from there: X11 gives the big one, Wayland the plain
    // one with its shadow.
    if let Some(was) = was.as_ref().filter(|_| cfg!(target_os = "linux") && maximized) {
        at = was.at;
    }
    if wayland {
        at.origin = screen.as_ref().map_or(Point::default(), |d| d.bounds().origin);
    }
    // Windows gives a window snapped to a side its place from before the snap. (Minimized, it is
    // nowhere on a screen.)
    let live = window.bounds();
    if cfg!(windows)
        && !maximized
        && live.size != at.size
        && cx.displays().iter().any(|d| d.bounds().contains(&live.center()))
    {
        at = live;
    }
    // Maximized on another screen than the one it was last a plain window on.
    if let Some(d) = screen.as_ref().filter(|d| maximized && !d.bounds().contains(&at.center())) {
        at.origin = d.visible_bounds().origin;
    }
    let now =
        Place { at, maximized, screen: screen.map(|d| id_of(d.as_ref())).unwrap_or_default() };
    if was.as_ref() != Some(&now) {
        nav::state(cx).db.set_setting(KEY, &now.write());
    }
}

/// [`keep`] for the main window, if it is open: the app is quitting.
pub(super) fn keep_main(cx: &mut App) {
    if let Some(main) = cx.global::<super::Main>().window {
        let _ = main.update(cx, |_, window, cx| keep(window, cx));
    }
}

/// Where the main window opens: where it was, or the first time in the middle of the main screen.
pub(super) fn opening(cx: &App) -> (WindowBounds, Option<DisplayId>) {
    let Some(was) = kept(cx) else {
        let at = Bounds::centered(None, zoom::first_size(cx), cx);
        return (WindowBounds::Windowed(at), None);
    };
    let displays = cx.displays();
    let screens: Vec<_> =
        displays.iter().map(|d| (id_of(d.as_ref()), d.bounds(), d.visible_bounds())).collect();
    let (at, screen) = match was.on(&screens) {
        Some((i, at)) => (at, Some(displays[i].id())),
        None => {
            let room = cx.primary_display().map(|d| d.visible_bounds().size);
            let size = room.map_or(was.at.size, |r| fit(was.at.size, r));
            (Bounds::centered(None, size, cx), None)
        }
    };
    let at = if was.maximized { WindowBounds::Maximized(at) } else { WindowBounds::Windowed(at) };
    (at, screen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) }
    }

    fn place(at: Bounds<Pixels>, screen: &str) -> Place {
        Place { at, maximized: false, screen: screen.into() }
    }

    #[test]
    fn a_place_survives_being_kept() {
        for p in [
            place(at(-1820.5, 40., 1200., 800.), "a1"),
            Place { maximized: true, ..place(at(0., 0., 640., 620.), "") },
        ] {
            assert_eq!(Place::read(&p.write()), Some(p));
        }
        for junk in ["", "1,2,3", "1,2,3,x,true,a", "1,2,NaN,4,true,a", "1,2,3,4,true"] {
            assert_eq!(Place::read(junk), None, "{junk}");
        }
    }

    #[test]
    fn a_window_opens_where_it_was_or_where_it_can_be_seen() {
        let screen = |id: &str, b: Bounds<Pixels>| {
            let mut room = b;
            room.size.height -= px(40.);
            (id.to_owned(), b, room)
        };
        let two =
            [screen("main", at(0., 0., 1920., 1080.)), screen("side", at(1920., 0., 2560., 1440.))];
        // On the second screen, and hanging a little over an edge.
        let side = place(at(2100., 100., 1200., 800.), "side");
        assert_eq!(side.on(&two), Some((1, side.at)));
        let over = place(at(-300., 500., 1200., 800.), "main");
        assert_eq!(over.on(&two), Some((0, over.at)));
        // That screen is gone, and with it the spot.
        assert_eq!(side.on(&two[..1]), None);
        // It moved over and another took its spot: the middle of its own.
        let moved =
            [two[0].clone(), screen("new", two[1].1), screen("side", at(4480., 0., 2560., 1440.))];
        assert_eq!(side.on(&moved), Some((2, at(5160., 300., 1200., 800.))));
        // Bigger than the screen left (#984): shrunk to it, clear of its panel.
        let big = place(at(0., 0., 1900., 1300.), "main");
        assert_eq!(big.on(&two[..1]), Some((0, at(0., 0., 1900., 1040.))));
        // macOS counts every screen from its own corner: the id tells them apart.
        let mac = [screen("a", at(0., 0., 1512., 982.)), screen("b", at(0., 0., 2560., 1440.))];
        assert_eq!(place(at(50., 50., 900., 700.), "b").on(&mac).map(|(i, _)| i), Some(1));
        assert_eq!(place(at(50., 50., 900., 700.), "gone").on(&mac).map(|(i, _)| i), Some(0));
    }
}
