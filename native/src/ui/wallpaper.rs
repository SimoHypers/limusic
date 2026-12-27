//! The wallpaper palette (#631, D176): while the switch is on, the colours Matugen, wallust or pywal
//! wrote to `limusic/matugen.css` draw the app, and a new wallpaper's follow within seconds. The
//! file is the classic app's, templates and all (docs/MATUGEN.md); `theme::set_paper` reads it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui::{App, Global, Task};
use limusic_core::state::AppState;

use crate::theme;

/// The switch, "1" or "0"; off unless set.
pub(super) const KEY: &str = "native_wallpaper_palette";
pub(super) const GUIDE: &str = "https://github.com/SimoHypers/Limusic/blob/master/docs/MATUGEN.md";
/// How often the file is looked at. A look is one `stat`, through a link as well: pywal's users
/// link the file to its cache, where a directory watch sees nothing.
const EVERY: Duration = Duration::from_secs(2);

/// Following the file; dropped to stop.
struct Following(#[allow(dead_code)] Option<Task<()>>);
impl Global for Following {}

/// `~/.config/limusic/matugen.css`, and its like on Windows and macOS.
pub(super) fn path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("limusic").join("matugen.css"))
}

pub(super) fn on(state: &AppState) -> bool {
    state.db.get_setting(KEY).as_deref() == Some("1")
}

/// The palette read before the first window is drawn, so it opens in its colours.
pub(super) fn init(state: &Arc<AppState>, cx: &mut App) {
    if on(state) {
        follow(state, cx);
    }
}

/// Turn it on or off, at once.
pub(super) fn set(on: bool, state: &Arc<AppState>, cx: &mut App) {
    state.db.set_setting(KEY, if on { "1" } else { "0" });
    if on {
        follow(state, cx);
    } else {
        cx.set_global(Following(None));
        theme::set_paper(None);
    }
    theme::apply_saved(&state.db, cx);
}

/// When the file was last written and its size, what says it changed. None while there is no file.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The stamp is taken before the read: a file caught half written has another one the next time.
/// One that would not read has none, so it is tried again.
fn read(path: &Path) -> (Stamp, Option<String>) {
    let stamp = stamp(path);
    let css = std::fs::read_to_string(path).ok();
    (stamp.filter(|_| css.is_some()), css)
}

fn follow(state: &Arc<AppState>, cx: &mut App) {
    let Some(path) = path() else { return };
    let (mut seen, css) = read(&path);
    theme::set_paper(css.as_deref());
    let state = state.clone();
    let task = cx.spawn(async move |cx| loop {
        cx.background_executor().timer(EVERY).await;
        let (at, was) = (path.clone(), seen);
        let look = async move { (stamp(&at) != was).then(|| read(&at)) };
        let Some((now, css)) = cx.background_executor().spawn(look).await else { continue };
        seen = now;
        if css.is_none() && !theme::has_paper() {
            continue;
        }
        cx.update(|cx| {
            theme::set_paper(css.as_deref());
            theme::apply_saved(&state.db, cx);
        });
    });
    cx.set_global(Following(Some(task)));
}
