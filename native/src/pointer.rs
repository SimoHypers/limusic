//! The pointer in theater mode: hidden with the chrome, back with it.
//!
//! GPUI has no public way to hide the cursor. The pinned release keeps
//! `Platform::hide_cursor_until_mouse_moves` for itself (`App::platform` is `pub(crate)`), and the
//! policy it does expose, [`gpui::CursorHideMode`], hides on typing only. So the hide is the
//! system's own call, gated per system (DECISIONS.md D98). The decision of when belongs to calm,
//! the state that fades the chrome out: [`Pointer`] only remembers what the platform was told, so
//! the pointer can never be left hidden while the chrome is on screen.

/// What the platform has taken, so one change makes one call.
#[derive(Default)]
pub struct Pointer {
    hidden: bool,
}

impl Drop for Pointer {
    /// A rebuilt window (an account switch) makes a new `Pointer`, which starts out shown: one left
    /// hidden would leave the platform's count one ahead of the app and the pointer invisible.
    fn drop(&mut self) {
        if self.hidden {
            set_hidden(false);
        }
    }
}

impl Pointer {
    /// Follows the chrome: hidden with it, shown with it. `Some` is the state to tell the system,
    /// `None` when the two already agree. A call that fails is not recorded, so the next wake of
    /// the interface asks again.
    pub fn follow(&mut self, chrome_hidden: bool) -> Option<bool> {
        if chrome_hidden == self.hidden {
            return None;
        }
        Some(chrome_hidden)
    }

    /// The system took the call. `follow` asks again until it does.
    pub fn told(&mut self, hidden: bool) {
        self.hidden = hidden;
    }
}

/// Hides or shows the pointer, and says whether the system took it. Called for a change only,
/// never a frame: both systems count calls.
pub fn set_hidden(hidden: bool) -> bool {
    #[cfg(target_os = "macos")]
    return macos::set_hidden(hidden);
    #[cfg(windows)]
    return windows::set_hidden(hidden);
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        // Linux: GPUI's Wayland and X11 backends hide the pointer for themselves, on typing only,
        // and neither crate is one the app depends on (DECISIONS.md D98).
        let _ = hidden;
        true
    }
}

#[cfg(target_os = "macos")]
mod macos {
    // Quartz's cursor count (`CGDirectDisplay.h`): every hide needs a matching show, and the
    // display argument is not used. Only the foreground app hides the pointer, and the count belongs
    // to the window server connection, so quitting or crashing puts it back.
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayHideCursor(display: u32) -> i32;
        fn CGDisplayShowCursor(display: u32) -> i32;
    }

    /// Quartz refuses while another app is in front, which is the case this has to survive: a
    /// refused show must not be recorded, or the pointer stays hidden over a chrome that came back.
    pub(super) fn set_hidden(hidden: bool) -> bool {
        // SAFETY: both calls take and return plain integers, and Quartz ignores the display id.
        unsafe {
            let display = CGMainDisplayID();
            let error =
                if hidden { CGDisplayHideCursor(display) } else { CGDisplayShowCursor(display) };
            error == 0
        }
    }
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::UI::WindowsAndMessaging::ShowCursor;

    pub(super) fn set_hidden(hidden: bool) -> bool {
        // SAFETY: ShowCursor takes and returns a plain integer. Its count is per process, which is
        // why calm also asks whether the window is active before hiding (DECISIONS.md D98).
        unsafe {
            // The count that comes back is how the calling thread sees the pointer: below zero,
            // hidden.
            (ShowCursor(if hidden { 0 } else { 1 }) >= 0) != hidden
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Pointer;

    #[test]
    fn one_call_per_change_of_the_interface() {
        let mut pointer = Pointer::default();
        // The chrome on screen: nothing to tell the system.
        assert_eq!(pointer.follow(false), None);
        // Calm: hidden.
        assert_eq!(pointer.follow(true), Some(true));
        pointer.told(true);
        // Still calm, however many times it is settled: no second hide to count.
        assert_eq!(pointer.follow(true), None);
        // Any wake: shown.
        assert_eq!(pointer.follow(false), Some(false));
        pointer.told(false);
        assert_eq!(pointer.follow(false), None);
    }

    #[test]
    fn a_call_the_system_refused_is_asked_for_again() {
        let mut pointer = Pointer::default();
        assert_eq!(pointer.follow(true), Some(true));
        // macOS hides and shows for the app in front only, so it can say no: the state keeps
        // asking rather than believing it is hidden.
        assert_eq!(pointer.follow(true), Some(true));
        pointer.told(true);
        assert_eq!(pointer.follow(true), None);
    }
}
