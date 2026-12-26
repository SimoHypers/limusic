//! The listener's own lyric files: saving the lyrics on screen as an LRC (`LyricsFileButton.svelte`,
//! #772) and loading one for the song, from the source picker or dropped on the lyrics.

use std::path::PathBuf;
use std::time::Instant;

use gpui::{App, Context, ExternalPaths, PathPromptOptions, Window};
use innertube::SongItem;
use limusic_core::{limusic, lyrics as core_lyrics};

use super::Footer;
use crate::i18n::{t, tf};
use crate::model::NowLyrics;
use crate::ui::toast;

/// The first lyric file of a drop. By its name only, so none of them is a file the window's own
/// drop takes (a zip, a JSON, a CSV, a playlist).
pub(in crate::ui::lyrics) fn lyric_file(paths: &ExternalPaths) -> Option<PathBuf> {
    let lyric = |p: &&PathBuf| {
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or_default();
        ["lrc", "elrc", "ttml"].iter().any(|e| ext.eq_ignore_ascii_case(e))
    };
    paths.paths().iter().find(lyric).cloned()
}

fn error_key(code: &str) -> &'static str {
    match code {
        "too_large" => "lyrics_editor.too_large",
        "not_utf8" => "lyrics.file_not_utf8",
        "untimed" => "lyrics.file_untimed",
        _ => "lyrics.file_failed",
    }
}

impl Footer {
    /// Whether the lyrics on screen are the listener's to keep as a file: their own work on Limusic,
    /// or a file they loaded. The app hands out nobody else's, a provider's or a contributor's.
    /// Asks the service whose a community lyric is, only when it can be this account's.
    pub(super) fn savable(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(l) = self.shown(cx) else { return false };
        if l.provider == core_lyrics::FILE {
            return true;
        }
        if l.provider != "limusic" || l.instrumental || l.revision.is_none() || l.via.is_some() {
            return false;
        }
        let status = limusic::status(&self.state);
        // The service credits a linked account by its handle and an anonymous one not at all.
        let maybe = status["signed_in"] == true
            && match status["handle"].as_str() {
                Some(h) => l.authors.iter().any(|a| a.eq_ignore_ascii_case(h)),
                None => status["anonymous"] == true,
            };
        maybe && self.is_own(cx)
    }

    pub(super) fn save_file(&mut self, cx: &mut Context<Self>) {
        let (Some(lyrics), Some(song)) = (self.shown(cx), self.song(cx)) else { return };
        let dir = dirs::audio_dir().filter(|d| d.is_dir()).or_else(dirs::home_dir);
        let name = core_lyrics::lrc_file_name(&song.title, &song.artists);
        let target = cx.prompt_for_new_path(&dir.unwrap_or_else(|| ".".into()), Some(&name));
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = target.await else { return };
            let saved =
                limusic_core::rt::spawn_blocking(move || core_lyrics::save_file(&lyrics, &path))
                    .await;
            cx.update(|cx| match saved {
                Ok(Ok(())) => toast::success(cx, t("lyrics.save_lrc_done")),
                _ => toast::error(cx, t("lyrics.save_lrc_failed")),
            });
        })
        .detach();
    }

    /// Pick a file for the song on screen now, however long the dialog stays open.
    pub(super) fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(song) = self.song(cx) else { return };
        self.set_open(false, window, cx);
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("lyrics.file").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| this.load_for(song, path, cx));
        })
        .detach();
    }

    /// A file dropped on the lyrics.
    pub(in crate::ui::lyrics) fn load_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match self.song(cx) {
            Some(song) => self.load_for(song, path, cx),
            None => toast::info(cx, t("lyrics_editor.no_song")),
        }
    }

    fn load_for(&mut self, song: SongItem, path: PathBuf, cx: &mut Context<Self>) {
        self.busy = Some((core_lyrics::FILE, Instant::now()));
        let (st, id) = (self.state.clone(), song.video_id.clone());
        let job =
            limusic_core::rt::spawn(async move { core_lyrics::load_file(&st, &id, path).await });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match got {
                    Ok(l) => {
                        // A nudge still waiting to be saved was for the lyrics this replaces.
                        this.nudge_gen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        this.lyrics
                            .update(cx, |n: &mut NowLyrics, cx| n.set(&song.video_id, Some(l), cx));
                        toast::success(cx, tf("lyrics.file_loaded", &[("title", &song.title)]));
                    }
                    Err(code) => toast::error(cx, t(error_key(&code))),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_on_the_lyrics_takes_lyric_files_and_leaves_the_windows() {
        let drop =
            |names: &[&str]| lyric_file(&ExternalPaths(names.iter().map(PathBuf::from).collect()));
        assert_eq!(drop(&["a/cover.png", "a/Paper Boats.LRC"]), Some("a/Paper Boats.LRC".into()));
        assert!(drop(&["x.ttml"]).is_some() && drop(&["x.elrc"]).is_some());
        // The import's, the backup's and the playlist file's.
        assert_eq!(drop(&["e.zip", "e.json", "e.csv", "e.m3u8", "e.txt", "lrc"]), None);
    }

    #[test]
    fn every_refusal_has_its_words() {
        for code in ["too_large", "not_utf8", "untimed", "unreadable"] {
            assert_ne!(t(error_key(code)), error_key(code));
        }
    }
}
