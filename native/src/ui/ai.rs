//! Hide AI-generated music on screen (D128): the badge, the fold in search and in other people's
//! playlists, Mark as AI and where a mistake is reported. The lists, the listener's corrections
//! and what is dropped at the fetch are the engine's (`limusic_core::aifilter`).

use gpui::{div, prelude::*, px, App, Div, Global};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Sizable as _};
use innertube::{Ai, BrowseItem, InnerTube, SongItem};
use limusic_core::aifilter;
use limusic_core::blocked::BlockedArtist;

use super::{nav, toast, widgets};
use crate::i18n::{t, tf};

/// AiSList's forms: a channel listed by mistake, and one it missed.
pub const AISLIST_REMOVE: &str =
    "https://github.com/Override92/AiSList/issues/new?template=removal-request.md";
pub const AISLIST_REPORT: &str =
    "https://github.com/Override92/AiSList/issues/new?template=report-ai-channel.md";
/// SoundProof takes reports on its extension's tracker.
pub const SOUNDPROOF_ISSUES: &str =
    "https://github.com/NuclearBlox/SoundProof-extension/issues/new";

/// Bumped on every `ai-filter-changed` (the switch, a download, a correction). A page that folds
/// rows on screen keeps the one it laid out for and lays out again when it moved.
#[derive(Default)]
struct Gen(u64);
impl Global for Gen {}

/// The engine's `ai-filter-changed`: every window draws again (the badges), and folding pages
/// see a new generation in their next render.
pub fn changed(cx: &mut App) {
    cx.default_global::<Gen>().0 += 1;
    cx.refresh_windows();
}

/// Whether the filter changed since `seen`, which then catches up.
pub fn stale(seen: &mut u64, cx: &App) -> bool {
    let now = cx.try_global::<Gen>().map_or(0, |g| g.0);
    std::mem::replace(seen, now) != now
}

/// The switch in Settings › Playback.
pub fn on(cx: &App) -> bool {
    aifilter::enabled(&nav::state(cx).db)
}

pub fn song_is(song: &SongItem, cx: &App) -> bool {
    nav::state(cx).it.ai_song(song) != Ai::Clean
}

pub fn card_is(item: &BrowseItem, cx: &App) -> bool {
    nav::state(cx).it.ai_card(item) != Ai::Clean
}

/// The AI badge on a song or card the filter names, wherever it still shows: a 10 px chip in the
/// strongest ink (SCREENS.md section 3).
pub fn badge(cx: &App) -> Div {
    super::settings::rows::badge(t("ai.badge"), cx)
}

/// `songs` less what the filter hides, and how many that was; every one once shown.
pub fn fold(mut songs: Vec<SongItem>, show: bool, it: &InnerTube) -> (Vec<SongItem>, usize) {
    if show {
        return (songs, 0);
    }
    let n = songs.len();
    songs.retain(|s| it.ai_song(s) != Ai::Hide);
    let hidden = n - songs.len();
    (songs, hidden)
}

/// Take what `hidden` names out of a list about to play from `start`, which then names the same
/// song in what is left, or the next one kept (none past the end).
pub fn drop_hidden(
    songs: &mut Vec<SongItem>,
    start: Option<usize>,
    hidden: impl Fn(&SongItem) -> bool,
) -> Option<usize> {
    let start = start.map(|i| songs[..i.min(songs.len())].iter().filter(|s| !hidden(s)).count());
    songs.retain(|s| !hidden(s));
    start.filter(|&i| i < songs.len())
}

/// The line after folded rows: how many songs from AI artists it left out, and Show.
pub fn fold_line(
    id: &'static str,
    hidden: usize,
    cx: &App,
    show: impl Fn(&mut App) + 'static,
) -> Div {
    let (fg, muted) = (cx.theme().foreground, cx.theme().muted_foreground);
    let text = match hidden {
        1 => t("ai.hidden_one"),
        n => tf("ai.hidden", &[("count", &n.to_string())]),
    };
    div()
        .w_full()
        .py_2()
        .px_2()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .text_xs()
        .text_color(muted)
        .child(widgets::icon("AiAudioIcon").size(px(16.)).flex_none().text_color(muted))
        .child(div().min_w_0().child(text))
        .child(
            widgets::button(id)
                .custom(widgets::ghost(fg, cx))
                .label(t("ai.show"))
                .h_7()
                .px_2()
                .xsmall()
                .flex_none()
                .on_click(move |_, _, cx| show(cx)),
        )
}

/// Mark as AI from a menu (offered only while the filter is on): hidden from here on, their
/// upcoming songs out of the queue (by channel), the page on screen fetched again, and
/// the toast offering AiSList's form for the channel it missed.
pub fn mark(cx: &mut App, id: Option<String>, name: String) {
    let name = name.trim().to_owned();
    if name.is_empty() {
        return;
    }
    let id = id.filter(|i| !i.is_empty());
    let st = nav::state(cx);
    aifilter::mark(&st.db, BlockedArtist { id: id.clone(), name: name.clone() });
    // By channel id only: a name would also take another artist of the same name out of the
    // queue. A row that links no channel leaves the queue alone.
    let one = id.clone().map(|id| innertube::BlockList::new([(Some(id), String::new())]));
    nav::try_run_then(
        cx,
        move |st| async move {
            aifilter::apply(&st);
            if let Some(one) = one {
                st.purge_blocked(&one).await;
            }
            Ok((None, ()))
        },
        |cx, ()| {
            nav::refresh(cx);
        },
    );
    let msg = tf("toasts.marked_ai", &[("name", &name)]);
    match id {
        Some(_) => toast::success_link(cx, msg, t("ai.report_to_aislist"), AISLIST_REPORT),
        None => toast::success(cx, msg),
    }
}

/// Not AI, from an AI artist's page: beats every list for them.
pub fn allow(cx: &mut App, id: Option<String>, name: String) {
    let st = nav::state(cx);
    aifilter::allow(&st.db, BlockedArtist { id: id.filter(|i| !i.is_empty()), name });
    nav::run(cx, |st| Box::pin(async move { aifilter::apply(&st) }));
}

/// Where a wrong listing of this artist is reported: AiSList's removal form for a channel it
/// lists, SoundProof for a name; none for an artist the listener marked themselves.
pub fn report_url(id: &str, name: &str, cx: &App) -> Option<&'static str> {
    let st = nav::state(cx);
    let own = aifilter::marked(&st.db)
        .iter()
        .any(|e| e.id.as_deref() == Some(id) || (e.id.is_none() && same_name(&e.name, name)));
    if own {
        return None;
    }
    // With no name only the channel lists (and the listener's marks, ruled out above) can match.
    Some(match st.it.ai_artist(Some(id), "") {
        Ai::Clean => SOUNDPROOF_ISSUES,
        _ => AISLIST_REMOVE,
    })
}

fn same_name(a: &str, b: &str) -> bool {
    innertube::ailist::norm_name(a) == innertube::ailist::norm_name(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(ids: &[&str]) -> Vec<SongItem> {
        ids.iter().map(|id| SongItem { video_id: (*id).into(), ..Default::default() }).collect()
    }

    #[test]
    fn dropping_hidden_songs_keeps_the_start_on_the_same_song() {
        let ai = |s: &SongItem| s.video_id.starts_with("ai");
        let mut list = songs(&["a", "ai1", "b", "ai2", "c"]);
        assert_eq!(drop_hidden(&mut list, Some(2), ai), Some(1), "b is second of a, b, c");
        assert_eq!(list.len(), 3);
        let mut list = songs(&["a", "ai1", "b"]);
        assert_eq!(
            drop_hidden(&mut list, Some(1), ai),
            Some(1),
            "a hidden start moves to the next"
        );
        let mut list = songs(&["a", "ai1"]);
        assert_eq!(drop_hidden(&mut list, Some(1), ai), None, "nothing after it");
        let mut list = songs(&["ai1", "a"]);
        assert_eq!(drop_hidden(&mut list, None, ai), None);
    }
}
