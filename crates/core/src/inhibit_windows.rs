//! Hold off sleep while music plays, Windows side (#788). Linux is `inhibit.rs`.
//!
//! An open audio stream was supposed to keep Windows awake by itself, and on some laptops it
//! doesn't: #788's went to sleep mid-song on battery and its Bluetooth headphones dropped. These
//! requests hold off idle sleep only, so the screen still turns off and locks, and `powercfg
//! /requests` lists them as "Playing music". Windows still ends them on lid close, the power button
//! or Start ▸ Sleep, and on a Modern Standby laptop on battery 5 minutes after its sleep timeout.

use std::sync::Mutex;

use windows::core::{w, PWSTR};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Power::{
    PowerClearRequest, PowerCreateRequest, PowerRequestExecutionRequired,
    PowerRequestSystemRequired, PowerSetRequest, POWER_REQUEST_TYPE,
};
use windows::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};

/// System: no idle sleep. Execution: Windows doesn't suspend Limusic while it plays (Chromium takes
/// this one for a tab playing audio); on an S3 laptop it implies System anyway.
const KINDS: [POWER_REQUEST_TYPE; 2] = [PowerRequestSystemRequired, PowerRequestExecutionRequired];

/// The `windows` crate's HANDLE isn't `Send`, but a power request is a kernel handle that any
/// thread may use.
struct Request(HANDLE);
// SAFETY: see above.
unsafe impl Send for Request {}

/// The request, made on the first play and kept for the app's life, and whether it is set. Windows
/// counts sets and clears, so a repeat of the same state must do nothing.
static STATE: Mutex<Option<(Request, bool)>> = Mutex::new(None);

/// Called on every play/pause from `AppState::media_set_playing`. Two cheap kernel calls, no thread.
pub fn set_playing(playing: bool) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.is_none() && playing {
        match create() {
            Ok(h) => *state = Some((Request(h), false)),
            Err(e) => tracing::warn!(error = %e, "could not hold off sleep"),
        }
    }
    let Some((req, held)) = state.as_mut() else { return };
    if *held == playing {
        return;
    }
    *held = playing;
    for kind in KINDS {
        // SAFETY: `req.0` is a live power request, never closed.
        let done = unsafe {
            if playing {
                PowerSetRequest(req.0, kind)
            } else {
                PowerClearRequest(req.0, kind)
            }
        };
        if let Err(e) = done {
            tracing::warn!(error = %e, playing, kind = kind.0, "sleep power request failed");
        }
    }
}

fn create() -> windows::core::Result<HANDLE> {
    let reason = REASON_CONTEXT {
        Version: 0, // POWER_REQUEST_CONTEXT_VERSION, which needs a whole extra crate feature
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: PWSTR(w!("Playing music").as_ptr().cast_mut()),
        },
    };
    // SAFETY: `reason` outlives the call, and Windows copies the string.
    unsafe { PowerCreateRequest(&reason) }
}
