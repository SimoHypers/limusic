//! Likes (`ratingOf` / `toggleRating` in `player.svelte.ts`): what a song's rating is as far as
//! this window knows, and the optimistic write behind the menu's like and the bar's heart.

use std::collections::{HashMap, HashSet};

use gpui::{App, Global};
use innertube::{Rating, SongItem};
use limusic_core::writes::{self, LIKED_MUSIC_ID};

use super::{nav, toast};
use crate::i18n::t;

/// Ratings this window set, and the songs the saved-in index has in Liked Music.
#[derive(Default)]
pub struct Ratings {
    overrides: HashMap<String, Rating>,
    liked: HashSet<String>,
    /// Times the playing song turned liked here: the bar's heart pops on each.
    pub pops: u32,
}

impl Global for Ratings {}

impl Ratings {
    /// The index the Tauri app keeps in SQLite (`playlist_index`). Read only: this app never
    /// crawls it, so it sends nothing to YouTube for it.
    pub fn load(db: &limusic_core::db::Db) -> Self {
        let liked = db
            .playlist_memberships()
            .into_iter()
            .filter(|(_, lists)| lists.iter().any(|l| l == LIKED_MUSIC_ID))
            .map(|(id, _)| id)
            .collect();
        Ratings { overrides: HashMap::new(), liked, pops: 0 }
    }

    /// YouTube said what the playing song's rating is; that beats anything set here before.
    pub fn forget(id: &str, cx: &mut App) {
        cx.global_mut::<Ratings>().overrides.remove(id);
    }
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

/// Click the rating you already have to clear it (`toggleRating`), the same write either way.
fn toggle(song: &SongItem, want: Rating, cx: &mut App) {
    let prev = rating_of(song, cx);
    let next = toggled(prev, want);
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
            Ok(()) => toast::success(cx, t(rated(next))),
            Err(e) => {
                set(&id, prev, cx);
                toast::error(cx, e);
            }
        });
    })
    .detach();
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

/// Set `song`'s rating to `next` (`setRating` plus its toast), shown at once and put back if
/// YouTube refuses; `done` runs once YouTube took it. The mini player's dislike goes through here.
/// shortcut: toggle_like's write again for any rating; fold the two into one once the track menu
/// has its dislike.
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
                toast::success(
                    cx,
                    t(match next {
                        Rating::Like => "toasts.liked",
                        Rating::Dislike => "toasts.disliked",
                        Rating::Indifferent => "toasts.rating_removed",
                    }),
                );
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
