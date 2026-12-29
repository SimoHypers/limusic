//! Windows taskbar thumbnail toolbar: previous / play-pause / next under the taskbar preview, as
//! the Tauri app has had since #47.
//!
//! SMTC (the engine's media controls) feeds the media flyout and the lock screen; the buttons on
//! the hover preview come from `ITaskbarList3::ThumbBarAddButtons` and nothing else. They live on
//! one window, and GPUI cannot hide a window, so the main window is built again after the tray and
//! the mini player: [`attach`] runs on every one of them.
//!
//! The toolbar itself is UI-thread only (`ITaskbarList3` is apartment-bound, its clicks arrive as
//! `WM_COMMAND` on the window we subclass). The engine's play state comes from its own threads,
//! so [`set_playing`] and [`set_loaded`] only store the state and post a message to the window.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Arc;

use gpui::Window;
use limusic_core::rt;
use limusic_core::state::AppState;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    DefSubclassProc, ITaskbarList3, RemoveWindowSubclass, SetWindowSubclass, TaskbarList,
    THBF_DISABLED, THBF_ENABLED, THBN_CLICKED, THB_FLAGS, THB_ICON, THB_TOOLTIP, THUMBBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, GetSystemMetrics, GetWindowLongPtrW, IsWindowVisible,
    PostMessageW, RegisterWindowMessageW, SendMessageW, SetWindowLongPtrW, GWL_EXSTYLE, HICON,
    ICONINFO, ICON_BIG, ICON_SMALL, SM_CXICON, SM_CXSMICON, SM_CYSMICON, SYSTEM_METRICS_INDEX,
    WM_COMMAND, WM_NCDESTROY, WM_SETICON, WS_EX_TOOLWINDOW,
};

use crate::i18n::t;

const ID_PREV: u32 = 1;
const ID_PLAY_PAUSE: u32 = 2;
const ID_NEXT: u32 = 3;
const SUBCLASS_ID: usize = 0x11_4d_05_1c;

/// The main window while it is open, 0 while it is closed.
static HWND_NOW: AtomicIsize = AtomicIsize::new(0);
static PLAYING: AtomicBool = AtomicBool::new(false);
/// Something is current. An empty queue greys the buttons out: the Tauri app's stayed clickable
/// and did nothing.
static LOADED: AtomicBool = AtomicBool::new(false);
/// `RegisterWindowMessageW("TaskbarButtonCreated")`. The shell sends it once the taskbar button
/// exists, and again after an Explorer restart; `ThumbBarAddButtons` before it does nothing.
static BUTTON_CREATED: AtomicU32 = AtomicU32::new(0);
/// Ours, posted from any thread: draw the buttons again from the statics above.
static REFRESH: AtomicU32 = AtomicU32::new(0);

struct Bar {
    state: Arc<AppState>,
    /// prev, play, pause, next.
    icons: [HICON; 4],
    list: Option<ITaskbarList3>,
}

thread_local! {
    static BAR: RefCell<Option<Bar>> = const { RefCell::new(None) };
}

/// Give a newly opened main window its toolbar. On the UI thread, from inside `open_window`.
/// A failure here just means no toolbar.
pub fn attach(window: &Window, state: Arc<AppState>) {
    // The trait's, not `Window::window_handle`, which is GPUI's own handle and shadows it.
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let hwnd = HWND(h.hwnd.get() as _);
    let ready = BAR.with(|b| {
        let mut bar = b.borrow_mut();
        if bar.is_none() {
            let Some(icons) = make_icons() else {
                tracing::warn!("taskbar toolbar: could not build the button icons");
                return false;
            };
            // SAFETY: plain Win32 calls with static strings.
            unsafe {
                BUTTON_CREATED
                    .store(RegisterWindowMessageW(w!("TaskbarButtonCreated")), Ordering::Relaxed);
                REFRESH
                    .store(RegisterWindowMessageW(w!("LimusicThumbBarRefresh")), Ordering::Relaxed);
            }
            *bar = Some(Bar { state, icons, list: None });
        }
        true
    });
    if !ready {
        return;
    }
    // SAFETY: this thread's own live window; the subclass comes off again at WM_NCDESTROY.
    unsafe {
        if !SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0).as_bool() {
            tracing::warn!("taskbar toolbar: SetWindowSubclass failed");
            return;
        }
    }
    HWND_NOW.store(hwnd.0 as isize, Ordering::Relaxed);
    // Shown already, the shell may have sent its one `TaskbarButtonCreated` before the subclass
    // existed (#47 in the Tauri app). Still hidden, the message lands on first show instead.
    if unsafe { IsWindowVisible(hwnd) }.as_bool() {
        add(hwnd);
    }
}

/// Playback started or stopped (`Frontend::set_playing`). Any thread.
pub fn set_playing(playing: bool) {
    if PLAYING.swap(playing, Ordering::Relaxed) != playing {
        refresh();
    }
}

/// A track became current, or the queue was cleared (`Frontend::now_playing`). Any thread.
pub fn set_loaded(loaded: bool) {
    if LOADED.swap(loaded, Ordering::Relaxed) != loaded {
        refresh();
    }
}

/// Draw the buttons again: a state change, or the app's language changed. Any thread.
pub fn refresh() {
    let hwnd = HWND_NOW.load(Ordering::Relaxed);
    let msg = REFRESH.load(Ordering::Relaxed);
    if hwnd != 0 && msg != 0 {
        // SAFETY: posting to a window that has since gone just fails.
        let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), msg, WPARAM(0), LPARAM(0)) };
    }
}

/// Add the toolbar to this window's taskbar button, or redraw it when it is there already.
fn add(hwnd: HWND) {
    let Some((icons, list)) = BAR.with(|b| b.borrow().as_ref().map(|x| (x.icons, x.list.clone())))
    else {
        return;
    };
    let list = match list {
        Some(l) => l,
        None => match new_list() {
            Some(l) => l,
            None => return,
        },
    };
    let b = buttons(&icons);
    // SAFETY: COM calls on the thread that made `list`, for this thread's window.
    unsafe {
        // One add per window per Explorer session: a second `TaskbarButtonCreated` (a hide and
        // show) gets the update instead. After an Explorer restart the add is the one that takes.
        if let Err(add) = list.ThumbBarAddButtons(hwnd, &b) {
            if let Err(update) = list.ThumbBarUpdateButtons(hwnd, &b) {
                tracing::warn!(%add, %update, "taskbar toolbar: no buttons added");
                return;
            }
        }
    }
    // The borrow only after the COM calls, which can pump messages back into the subclass proc.
    BAR.with(|b| {
        if let Some(bar) = b.borrow_mut().as_mut() {
            bar.list = Some(list);
        }
    });
}

fn new_list() -> Option<ITaskbarList3> {
    // SAFETY: COM setup on the UI thread; a second init of the same apartment is a no-op.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_ALL)
            .inspect_err(|e| tracing::warn!(error = %e, "taskbar toolbar: no TaskbarList"))
            .ok()?;
        list.HrInit()
            .inspect_err(|e| tracing::warn!(error = %e, "taskbar toolbar: HrInit"))
            .ok()?;
        Some(list)
    }
}

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if umsg == BUTTON_CREATED.load(Ordering::Relaxed) {
        add(hwnd);
    } else if umsg == REFRESH.load(Ordering::Relaxed) {
        let bar = BAR.with(|b| b.borrow().as_ref().and_then(|x| Some((x.icons, x.list.clone()?))));
        // No list yet: the shell has not given us the button, and the add draws the state then.
        if let Some((icons, list)) = bar {
            let _ = unsafe { list.ThumbBarUpdateButtons(hwnd, &buttons(&icons)) };
        }
        return LRESULT(0);
    } else if umsg == WM_COMMAND && (wparam.0 >> 16) as u32 & 0xffff == THBN_CLICKED {
        let id = (wparam.0 & 0xffff) as u32;
        if let Some(st) = BAR.with(|b| b.borrow().as_ref().map(|x| x.state.clone())) {
            match id {
                ID_PREV => drop(rt::spawn(async move { st.prev_in_queue().await })),
                ID_PLAY_PAUSE => drop(rt::spawn(async move { st.resume_or_toggle().await })),
                ID_NEXT => drop(rt::spawn(async move { st.next_in_queue().await })),
                _ => {}
            }
        }
        return LRESULT(0);
    } else if umsg == WM_NCDESTROY {
        // Closed to the tray or for the mini player: the next main window attaches again.
        let _ = HWND_NOW.compare_exchange(hwnd.0 as isize, 0, Ordering::Relaxed, Ordering::Relaxed);
        let _ = unsafe { RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID) };
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

fn buttons(icons: &[HICON; 4]) -> [THUMBBUTTON; 3] {
    let (mid, tip) = if PLAYING.load(Ordering::Relaxed) {
        (icons[2], "player.pause")
    } else {
        (icons[1], "player.play")
    };
    [
        button(ID_PREV, icons[0], "player.previous"),
        button(ID_PLAY_PAUSE, mid, tip),
        button(ID_NEXT, icons[3], "player.next"),
    ]
}

fn button(id: u32, icon: HICON, key: &str) -> THUMBBUTTON {
    let enabled = LOADED.load(Ordering::Relaxed);
    let mut b = THUMBBUTTON {
        dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
        iId: id,
        hIcon: icon,
        dwFlags: if enabled { THBF_ENABLED } else { THBF_DISABLED },
        ..Default::default()
    };
    // In the app's language (the Tauri app's were English only); the last slot stays the NUL.
    let n = b.szTip.len() - 1;
    for (slot, c) in b.szTip[..n].iter_mut().zip(t(key).encode_utf16()) {
        *slot = c;
    }
    b
}

// --- the mini player ----------------------------------------------------------------------------

/// Let OBS and other streaming programs capture the mini player: they leave a tool window, which is
/// what GPUI makes of a `PopUp`, out of their list. Its other effect, no taskbar button, comes from
/// deleting the button, as in the Tauri app. Not from an owner window: Discord and browsers leave
/// owned windows out of theirs.
pub fn capturable(window: &Window) {
    // The trait's, not `Window::window_handle`, which is GPUI's own handle and shadows it.
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let hwnd = HWND(h.hwnd.get() as _);
    // SAFETY: plain Win32 calls on this thread's own live window; the subclass comes off again at
    // WM_NCDESTROY.
    unsafe {
        BUTTON_CREATED.store(RegisterWindowMessageW(w!("TaskbarButtonCreated")), Ordering::Relaxed);
        if !SetWindowSubclass(hwnd, Some(no_button_proc), SUBCLASS_ID, 0).as_bool() {
            tracing::warn!("mini player: SetWindowSubclass failed, it stays a tool window");
            return;
        }
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style & !(WS_EX_TOOLWINDOW.0 as isize));
    }
}

/// The shell says so each time it gives the window a button, an Explorer restart included.
unsafe extern "system" fn no_button_proc(
    hwnd: HWND,
    umsg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if umsg == BUTTON_CREATED.load(Ordering::Relaxed) {
        if let Some(list) = new_list() {
            let _ = unsafe { list.DeleteTab(hwnd) };
        }
    } else if umsg == WM_NCDESTROY {
        let _ = unsafe { RemoveWindowSubclass(hwnd, Some(no_button_proc), SUBCLASS_ID) };
    }
    unsafe { DefSubclassProc(hwnd, umsg, wparam, lparam) }
}

// --- the window's own icon (#173) ---------------------------------------------------------------

/// The picked icon as handles every window shares, made once for each picture.
struct Worn {
    stamp: String,
    /// `ICON_BIG`, `ICON_SMALL`.
    now: [HICON; 2],
    before: [HICON; 2],
}

thread_local! {
    static WORN: RefCell<Worn> =
        const { RefCell::new(Worn { stamp: String::new(), now: [NO_ICON; 2], before: [NO_ICON; 2] }) };
}

const NO_ICON: HICON = HICON(std::ptr::null_mut());

/// Give this window the user's icon (its stamp and picture), for Alt-Tab, the title bar and the
/// taskbar where Windows asks the window (`appicon::shell` has the rest), or with `None` the exe's,
/// which is its class's. Resampled to the sizes Windows asks for: it stretches any other unfiltered
/// (#225). On the UI thread.
pub fn set_icon(window: &Window, icon: Option<(&str, &image::RgbaImage)>) {
    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let hwnd = HWND(h.hwnd.get() as _);
    let stamp = icon.map_or("", |(stamp, _)| stamp);
    // Never one picked: the window is left as Windows made it.
    if stamp.is_empty() && WORN.with_borrow(|worn| worn.stamp.is_empty()) {
        return;
    }
    let now = WORN.with_borrow_mut(|worn| {
        if worn.stamp != stamp {
            let made = icon.map_or([NO_ICON; 2], |(_, img)| {
                [SM_CXICON, SM_CXSMICON].map(|size| picture(img, size).unwrap_or(NO_ICON))
            });
            // A window still wears the pair being replaced until its own call here, so that one is
            // freed on the change after this.
            for old in std::mem::replace(&mut worn.before, std::mem::replace(&mut worn.now, made)) {
                if old != NO_ICON {
                    let _ = unsafe { DestroyIcon(old) };
                }
            }
            worn.stamp = stamp.into();
        }
        worn.now
    });
    for (which, icon) in [ICON_BIG, ICON_SMALL].into_iter().zip(now) {
        // SAFETY: this thread's own live window, and handles kept until no window has them.
        unsafe {
            SendMessageW(hwnd, WM_SETICON, Some(WPARAM(which as _)), Some(LPARAM(icon.0 as _)))
        };
    }
}

fn picture(img: &image::RgbaImage, size: SYSTEM_METRICS_INDEX) -> Option<HICON> {
    let side = unsafe { GetSystemMetrics(size) }.max(16);
    let pixels: Vec<u32> = crate::appicon::fit(img, side as u32)
        .pixels()
        .map(|px| {
            let [r, g, b, a] = px.0.map(u32::from);
            let pm = |c: u32| c * a / 255;
            a << 24 | pm(r) << 16 | pm(g) << 8 | pm(b)
        })
        .collect();
    let icon = icon_from_bgra(&pixels, side, side);
    if icon.is_none() {
        tracing::warn!(side, "app icon: could not build the HICON");
    }
    icon
}

// --- icons: the Tauri app's (src-tauri/src/taskbar.rs) -------------------------------------------
//
// Drawn at startup instead of shipped as .ico resources: four flat glyphs at ~16px, scaled to
// SM_CXSMICON for free.

/// Is the normalized point inside the glyph? `x`/`y` run 0..1 over the icon box.
type Glyph = fn(f32, f32) -> bool;

fn play_glyph(x: f32, y: f32) -> bool {
    (0.28..=0.76).contains(&x) && (y - 0.5).abs() <= 0.32 * (0.76 - x) / 0.48
}

fn pause_glyph(x: f32, y: f32) -> bool {
    (0.20..=0.80).contains(&y) && ((0.28..=0.43).contains(&x) || (0.57..=0.72).contains(&x))
}

fn next_glyph(x: f32, y: f32) -> bool {
    ((0.20..=0.62).contains(&x) && (y - 0.5).abs() <= 0.32 * (0.62 - x) / 0.42)
        || ((0.68..=0.80).contains(&x) && (0.20..=0.80).contains(&y))
}

fn prev_glyph(x: f32, y: f32) -> bool {
    next_glyph(1.0 - x, y)
}

fn make_icons() -> Option<[HICON; 4]> {
    let w = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let h = unsafe { GetSystemMetrics(SM_CYSMICON) }.max(16);
    let g: [Glyph; 4] = [prev_glyph, play_glyph, pause_glyph, next_glyph];
    let mut out = [HICON::default(); 4];
    for (slot, glyph) in out.iter_mut().zip(g) {
        *slot = make_icon(w, h, glyph)?;
    }
    Some(out)
}

/// One white glyph on transparent, as a 32bpp alpha icon, edges 4x4 supersampled.
fn make_icon(w: i32, h: i32, glyph: Glyph) -> Option<HICON> {
    const SS: i32 = 4;
    let mut pixels = vec![0u32; (w * h) as usize];
    for py in 0..h {
        for px in 0..w {
            let mut hits = 0;
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (px as f32 + (sx as f32 + 0.5) / SS as f32) / w as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / SS as f32) / h as f32;
                    hits += glyph(x, y) as i32;
                }
            }
            // Premultiplied white: every channel equals the coverage.
            let a = (hits * 255 / (SS * SS)) as u32;
            pixels[(py * w + px) as usize] = a << 24 | a << 16 | a << 8 | a;
        }
    }
    icon_from_bgra(&pixels, w, h)
}

/// A 32bpp alpha icon from premultiplied pixels, `0xAARRGGBB` each.
fn icon_from_bgra(pixels: &[u32], w: i32, h: i32) -> Option<HICON> {
    if pixels.len() != (w * h) as usize {
        return None;
    }
    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h; // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;
    // SAFETY: `bits` is the DIB's own w*h*4 bytes, filled from a buffer of exactly that size.
    unsafe {
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), pixels.len());
        // The alpha channel masks; CreateIconIndirect still wants a mask bitmap, and a zeroed one
        // leaves it alone. 1bpp scanlines are WORD aligned.
        let mask_bytes = vec![0u8; (((w + 15) / 16) * 2 * h) as usize];
        let mask = CreateBitmap(w, h, 1, 1, Some(mask_bytes.as_ptr().cast()));
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info).ok();
        // CreateIconIndirect copies both bitmaps.
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
        icon
    }
}
