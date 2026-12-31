//! Likes (`ratingOf` / `toggleRating` in `player.svelte.ts`): what a song's rating is as far as
//! this window knows, and the optimistic write behind the menu's like and dislike and the bar's heart.
//! Library ▸ Songs too (`toggleSongLibrary`): another list, and another write.

use std::collections::{HashMap, HashSet};

use gpui::{App, Global};
use innertube::{BrowseItem, LibraryToggle, Rating, SongItem};
use limusic_core::writes::{self, LIKED_MUSIC_ID};

use super::{nav, toast};
use crate::i18n::t;

/// Ratings this window set, the songs the saved-in index has in Liked Music, and the rest of
/// that index: your other playlists holding each song.
#[derive(Default)]
pub struct Ratings {
    overrides: HashMap<String, Rating>,
    liked: HashSet<String>,
    saved: HashMap<String, Vec<String>>,
    /// Songs saved to the library or taken out here, over what their rows came with.
    library: HashMap<String, LibraryToggle>,
    /// Songs whose save or removal YouTube has not answered yet.
    saving: HashSet<String>,
    /// Times the playing song turned liked here: the bar's heart pops on each.
    pub pops: u32,
}

impl Global for Ratings {}

impl Ratings {
    /// The index the Tauri app keeps in SQLite (`playlist_index`). Read only: this app never
    /// crawls it, so it sends nothing to YouTube for it.
    pub fn load(db: &limusic_core::db::Db) -> Self {
        let mut r = Ratings::default();
        r.index(db);
        r
    }

    fn index(&mut self, db: &limusic_core::db::Db) {
        let mut saved = db.playlist_memberships();
        self.liked = saved
            .iter()
            .filter(|(_, lists)| lists.iter().any(|l| l == LIKED_MUSIC_ID))
            .map(|(id, _)| id.clone())
            .collect();
        // Liked Music is never named in the saved mark: the like beside it says so.
        saved.retain(|_, lists| {
            lists.retain(|l| l != LIKED_MUSIC_ID);
            !lists.is_empty()
        });
        self.saved = saved;
    }

    /// YouTube said what the playing song's rating is; that beats anything set here before.
    pub fn forget(id: &str, cx: &mut App) {
        cx.global_mut::<Ratings>().overrides.remove(id);
    }
}

/// Read the index again: this window just put songs in a playlist or took them out (the writes
/// keep it in SQLite), and a row's saved mark must not wait for the next crawl.
pub fn reindex(cx: &mut App) {
    let st = nav::state(cx);
    cx.global_mut::<Ratings>().index(&st.db);
    cx.refresh_windows();
}

/// Your playlists holding `song`, in the library's order (`savedPlaylists`): one the library no
/// longer lists is not named, nor the playlist on screen, where every row would say it (the web
/// marks them all).
pub fn saved_in(song: &SongItem, cx: &App) -> Vec<BrowseItem> {
    let Some(ids) = cx.global::<Ratings>().saved.get(&song.video_id) else { return Vec::new() };
    let ui = cx.global::<nav::Ui>();
    let here = match &ui.nav.read(cx).page {
        nav::Page::Playlist(id) => Some(id.as_str()),
        _ => None,
    };
    let library = ui.library.read(cx);
    let named = |p: &&BrowseItem| ids.contains(&p.id) && Some(p.id.as_str()) != here;
    library.playlists.iter().filter(named).cloned().collect()
}

/// `playlist` is one of yours and holds `video`: the index covers no others.
pub fn saved_to(video: &str, playlist: &str, cx: &App) -> bool {
    let lists = cx.global::<Ratings>().saved.get(video);
    lists.is_some_and(|l| l.iter().any(|id| id == playlist))
}

/// The playing song's own rating when it is known, then one set here, then the row's, then the
/// index. A search row states none (`search` has no `likeStatus`), so the index is what lights it.
pub fn rating_of(song: &SongItem, cx: &App) -> Rating {
    let now = cx
        .global::<nav::Ui>()
        .playback
        .read(cx)
        .now
        .as_ref()
        .and_then(|n| (n.video_id == song.video_id).then_some(n.rating).flatten());
    let r = cx.global::<Ratings>();
    pick(
        now,
        r.overrides.get(&song.video_id).copied(),
        song.rating,
        r.liked.contains(&song.video_id),
    )
}

fn pick(now: Option<Rating>, set: Option<Rating>, row: Option<Rating>, indexed: bool) -> Rating {
    now.or(set).or(row).unwrap_or(if indexed { Rating::Like } else { Rating::Indifferent })
}

/// Like it, or take the like back. Shown at once, put back if YouTube refuses.
pub fn toggle_like(song: &SongItem, cx: &mut App) {
    toggle(song, Rating::Like, cx)
}

/// Dislike it, or take the dislike back: the track menu's thumbs down.
pub fn toggle_dislike(song: &SongItem, cx: &mut App) {
    toggle(song, Rating::Dislike, cx)
}

/// Click the rating you already have to clear it (`toggleRating`), the same write either way.
fn toggle(song: &SongItem, want: Rating, cx: &mut App) {
    rate(song, toggled(rating_of(song, cx), want), |_| {}, cx)
}

/// The rating `want` leaves behind: clicking the one you have clears it.
fn toggled(prev: Rating, want: Rating) -> Rating {
    if prev == want {
        Rating::Indifferent
    } else {
        want
    }
}

/// What the toast says the write did (`rated` in `player.svelte.ts`).
fn rated(r: Rating) -> &'static str {
    match r {
        Rating::Like => "toasts.liked",
        Rating::Dislike => "toasts.disliked",
        Rating::Indifferent => "toasts.rating_removed",
    }
}

fn set(id: &str, rating: Rating, cx: &mut App) {
    cx.global_mut::<Ratings>().overrides.insert(id.to_owned(), rating);
    let playback = cx.global::<nav::Ui>().playback.clone();
    playback.update(cx, |p, cx| {
        if let Some(now) = p.now.as_mut().filter(|n| n.video_id == id) {
            now.rating = Some(rating);
            // Set here, never when YouTube reports the rating: only a like pops the heart.
            if rating == Rating::Like {
                cx.global_mut::<Ratings>().pops += 1;
            }
            cx.notify();
        }
    });
}

/// Show `ids` rated `rating`: a write over several songs, which the caller sends and undoes.
pub fn show(ids: &[String], rating: Rating, cx: &mut App) {
    for id in ids {
        set(id, rating, cx);
    }
}

/// Set `song`'s rating to `next` (`setRating` plus its toast), shown at once and put back if
/// YouTube refuses; `done` runs once YouTube took it. Every rating goes through here.
pub fn rate(song: &SongItem, next: Rating, done: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    let prev = rating_of(song, cx);
    let id = song.video_id.clone();
    set(&id, next, cx);
    let st = nav::state(cx);
    let job = {
        let id = id.clone();
        limusic_core::rt::spawn(async move { writes::rate(&st, &id, next).await })
    };
    cx.spawn(async move |cx| {
        let answer = job.await.unwrap_or_else(|e| Err(e.to_string()));
        let _ = cx.update(|cx| match answer {
            Ok(()) => {
                toast::success(cx, t(rated(next)));
                done(cx);
            }
            Err(e) => {
                set(&id, prev, cx);
                toast::error(cx, e);
            }
        });
    })
    .detach();
}

/// Whether `song` can be saved to the library: signed in, and a song of YouTube's, which gives a
/// video, an upload and an episode no way in unless the row came with one.
pub fn savable(song: &SongItem, cx: &App) -> bool {
    let song_row = !(song.is_video || song.is_upload || song.is_episode);
    !limusic_core::local::is_local_song(&song.video_id)
        && nav::state(cx).it.is_logged_in()
        && (song_row || song.library.is_some())
}

/// The library toggle `song` has: what this window did, else what its row came with.
fn toggle_of(song: &SongItem, cx: &App) -> Option<LibraryToggle> {
    cx.global::<Ratings>().library.get(&song.video_id).or(song.library.as_ref()).cloned()
}

/// In Library ▸ Songs, as far as this window knows. A row that never said reads as not.
pub fn in_library(song: &SongItem, cx: &App) -> bool {
    toggle_of(song, cx).is_some_and(|t| t.in_library)
}

/// Save `song` to the library or take it out, shown at once and put back if YouTube refuses.
pub fn set_in_library(song: &SongItem, save: bool, cx: &mut App) {
    let (st, id) = (nav::state(cx), song.video_id.clone());
    // One at a time for a song: undoing the second would put back what the first only hoped for.
    if !cx.global_mut::<Ratings>().saving.insert(id.clone()) {
        return;
    }
    let known = toggle_of(song, cx);
    let shown = LibraryToggle {
        in_library: save,
        ..known.clone().unwrap_or(LibraryToggle {
            in_library: save,
            add_token: None,
            remove_token: None,
        })
    };
    let before = cx.global_mut::<Ratings>().library.insert(id.clone(), shown);
    let account = st.it.data_sync_id();
    let job = {
        let (st, id) = (st.clone(), id.clone());
        limusic_core::rt::spawn(async move { writes::save_song(&st, &id, known, save).await })
    };
    let song = song.clone();
    cx.spawn(async move |cx| {
        let answer = job.await.unwrap_or_else(|e| Err(e.to_string()));
        let _ = cx.update(|cx| {
            cx.global_mut::<Ratings>().saving.remove(&id);
            match answer {
                // Another account's by now: its library is not this one's to show.
                _ if st.it.data_sync_id() != account => {}
                Ok((toggle, changed)) => {
                    let toggle = LibraryToggle { in_library: save, ..toggle };
                    cx.global_mut::<Ratings>().library.insert(id, toggle.clone());
                    let word = match (save, changed) {
                        (true, true) => "library.saved_to_library",
                        (true, false) => "toasts.already_in_library",
                        (false, _) => "toasts.removed_from_library",
                    };
                    toast::success(cx, t(word));
                    let song = SongItem { library: Some(toggle), ..writes::playlist_row(song) };
                    nav::song_saved(song, cx);
                }
                Err(e) => {
                    let library = &mut cx.global_mut::<Ratings>().library;
                    match before {
                        Some(toggle) => library.insert(id, toggle),
                        None => library.remove(&id),
                    };
                    toast::error(cx, e);
                }
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use Rating::*;

    #[test]
    fn the_freshest_answer_wins() {
        assert_eq!(pick(Some(Indifferent), Some(Like), Some(Like), true), Indifferent);
        assert_eq!(pick(None, Some(Indifferent), Some(Like), true), Indifferent);
        assert_eq!(pick(None, None, Some(Dislike), true), Dislike);
        assert_eq!(pick(None, None, None, true), Like, "a search row lit by the index");
        assert_eq!(pick(None, None, None, false), Indifferent);
    }

    #[test]
    fn the_saved_mark_leaves_liked_music_out() {
        let dir = std::env::temp_dir().join(format!("limusic-rating-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = limusic_core::db::Db::open(&dir.join("t.db")).unwrap();
        db.set_playlist_tracks(LIKED_MUSIC_ID, &["a".into(), "b".into()]);
        db.set_playlist_tracks("VL2", &["b".into()]);
        let r = Ratings::load(&db);
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(r.liked.contains("a") && r.liked.contains("b"));
        assert_eq!(r.saved.get("b"), Some(&vec!["VL2".to_owned()]));
        assert!(!r.saved.contains_key("a"), "only liked: no saved mark");
    }

    #[test]
    fn the_three_states_are_exclusive() {
        assert_eq!(toggled(Like, Dislike), Dislike, "a dislike clears the like");
        assert_eq!(toggled(Dislike, Like), Like, "a like clears the dislike");
        assert_eq!(toggled(Like, Like), Indifferent, "a like clicked again goes off");
        assert_eq!(toggled(Dislike, Dislike), Indifferent);
        assert_eq!(toggled(Indifferent, Dislike), Dislike);
    }

    #[test]
    fn each_answer_names_its_toast() {
        assert_eq!(rated(Like), "toasts.liked");
        assert_eq!(rated(Dislike), "toasts.disliked");
        assert_eq!(rated(Indifferent), "toasts.rating_removed");
    }
}
