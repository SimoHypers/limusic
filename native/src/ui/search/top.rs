//! Search's top result, a card a third of the page wide (D68's editorial card): the artist's own
//! photograph, what it is and its name at the foot over Play, and on the corner the cover it is
//! about, an artist's newest release. A video, a playlist and an artist with no banner fill it with
//! their own picture. The whole of it opens what it shows.

use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, px, Anchor, AnyElement, Context, Div,
    FontWeight, MouseButton, Window,
};
use gpui_component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use innertube::{BrowseItem, SongItem};
use limusic_core::db::now_secs;
use limusic_core::state::AppState;

use super::super::tracks::Hi;
use super::super::widgets::{button, cover, explicit_mark};
use super::super::{artists, cards, motion, nav, queue};
use super::SearchPage;
use crate::i18n::t;
use crate::model::rest;
use crate::theme;

/// The margin inside the card, and the cover on its corner.
const PAD: f32 = 20.;
const INSET: f32 = 104.;

/// Whose photograph the top result wears, and what their page says: asked for as the search lands,
/// `None` while it is on its way.
#[derive(Default)]
pub(super) struct TopArtist {
    id: String,
    page: Option<artists::Known>,
}

/// The artist behind a top result: themselves, or who made the song or the album. A video has a
/// picture of its own, and a playlist is nobody's.
fn whose(item: &BrowseItem) -> Option<&str> {
    match item.kind {
        "artist" => Some(&item.id),
        "song" if item.is_video => None,
        _ => item.artist_runs.iter().find_map(|r| r.id.as_deref()),
    }
}

impl SearchPage {
    /// The page of the artist behind the top result, for its banner and newest release: one
    /// request, or none when Home already keeps it. One that fails leaves the card's own picture.
    pub(super) fn load_top_artist(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.top().and_then(whose).map(str::to_owned) else { return };
        if self.artist.id == id {
            return;
        }
        self.artist = TopArtist { id: id.clone(), page: None };
        let (st, want) = (self.state.clone(), id.clone());
        let job = async move { artists::one(&st, &id, now_secs()).await };
        nav::fetch(cx, job, move |this, got, cx| {
            if this.artist.id == want {
                this.artist.page = Some(got.unwrap_or_default());
                cx.notify();
            }
        });
    }

    pub(super) fn top_card(
        &mut self,
        item: &BrowseItem,
        w: f32,
        h: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let r = theme::radius_2xl();
        let (white, black) = (gpui::white(), gpui::black());
        let page = self.artist.page.as_ref();
        let page = whose(item).filter(|id| *id == self.artist.id).map(|_| page);
        let banner = page.flatten().and_then(|p| p.banner.clone());
        let banner = banner.filter(|b| b.starts_with("http"));
        // The banner is waited for on the picture's own colour, or the cover would show first and
        // then give way to it.
        let waiting = matches!(page, Some(None));
        let story = cards::Story { photo: banner.clone(), kicker: String::new() };
        let photo = match waiting {
            true => None,
            false => cards::shot(item, Some(&story), window, cx),
        };
        let tint = cards::tint_of(item, window, cx);
        let (enter, slow) = (motion::enter(cx), motion::slow(cx));
        let key = (item.id.as_str(), photo.is_some());
        let shown = motion::arrive("search-top-photo", key, slow, &enter, window, cx);

        // On the corner: the artist's newest release, or the song's or album's own cover where the
        // photograph behind it is not that cover already.
        let artist = item.kind == "artist";
        let latest = page.flatten().and_then(|p| p.latest.clone()).filter(|_| artist);
        let inset = match artist {
            true => latest.clone(),
            false => (waiting || banner.is_some()).then(|| item.clone()),
        };
        let inset = inset.map(|i| {
            let song = SongItem { thumbnail: i.thumbnail.clone(), ..Default::default() };
            let inner = theme::radius_lg();
            div()
                .id("search-top-inset")
                .relative()
                .size(px(INSET))
                .flex_none()
                .rounded(inner)
                .shadow_xl()
                .child(cover(&song, INSET, inner, 400, cx))
                .child(cards::hairline(inner, white))
        });
        let inset = match (inset, latest) {
            (Some(el), Some(latest)) => {
                let year = chrono::Datelike::year(&chrono::Local::now());
                let new = artists::year(&latest).is_some_and(|y| y >= year);
                let label = if new { "home.new_release" } else { "home.latest_release" };
                let tip = format!("{} · {}", latest.title, t(label));
                Some(
                    el.cursor_pointer()
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            cards::open_item(&latest, cx)
                        }),
                )
            }
            (el, _) => el,
        };

        let (kind, line) = facts(item);
        let size = if w >= 460. { 30. } else { 24. };
        let words = div()
            .text_color(white)
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(white.opacity(0.8))
                    .truncate()
                    .child(format!("{} · {kind}", t("common.top_result")).to_uppercase()),
            )
            .child(
                div()
                    .mt_1()
                    .font_family(theme::heading())
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(size))
                    .line_height(px((size * 1.2).round()))
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(item.title.clone()),
            )
            .when(line.is_some() || item.explicit, |d| {
                d.child(
                    div()
                        .mt_0p5()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_sm()
                        .text_color(white.opacity(0.75))
                        .when(item.explicit, |d| d.child(explicit_mark(14., white.opacity(0.75))))
                        .children(line.map(|l| div().min_w_0().truncate().child(l))),
                )
            });
        let scrim = linear_gradient(
            180.,
            linear_color_stop(black.opacity(0.05), 0.2),
            linear_color_stop(black.opacity(0.85), 1.),
        );
        let layer = || div().absolute().top_0().left_0().size_full().rounded(r);
        let (open, menu) = (item.clone(), item.clone());
        div()
            .relative()
            .w(px(w))
            .h(px(h))
            .flex_none()
            .rounded(r)
            .bg(tint)
            .children(photo.map(|p| layer().opacity(shown).child(cards::layer(p, r, 1.))))
            .child(layer().bg(scrim))
            .child(cards::hairline(r, white))
            // Under the words and the buttons, which keep their own presses.
            .child(
                layer()
                    .id("search-top")
                    .cursor_pointer()
                    .on_click(move |_, _, cx| cards::open_item(&open, cx))
                    .context_menu(move |m, window, cx| cards::item_menu(m, &menu, window, cx)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(PAD))
                    .right(px(PAD))
                    .bottom(px(PAD))
                    .flex()
                    .items_end()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(words)
                            .child(self.top_buttons(item, cx).mt_4()),
                    )
                    .children(inset),
            )
            .into_any_element()
    }

    /// Play, what else the kind can start (an artist's or a song's radio, an album or a playlist
    /// shuffled), and the ⋯. Marks alone: a word would not fit the card in every language.
    fn top_buttons(&self, item: &BrowseItem, cx: &mut Context<Self>) -> Div {
        let (white, black) = (gpui::white(), gpui::black());
        let disc = |id: &'static str, icon: &'static str, tip: String, on: bool| {
            let (ink, fill) = if on { (black, white) } else { (white, white.opacity(0.16)) };
            let variant = ButtonCustomVariant::new(cx)
                .color(cx.theme().transparent)
                .foreground(ink)
                .hover(white.opacity(if on { 0.88 } else { 0.28 }))
                .active(white.opacity(if on { 0.8 } else { 0.34 }));
            button(id)
                .custom(variant)
                .bg(fill)
                .icon(Icon::new(Hi(icon)))
                .with_size(px(20. / 0.75))
                .size(px(40.))
                .rounded_full()
                .tooltip(tip)
        };
        let (play, more) = (item.clone(), item.clone());
        let (kind, id, title) = (item.kind, item.id.clone(), item.title.clone());
        let second: Button = if matches!(kind, "artist" | "song") {
            disc("search-top-radio", "Radio02Icon", t("player.start_radio"), false).on_click(
                move |_, _, cx| nav::start_radio(cx, kind, id.clone(), Some(title.clone())),
            )
        } else {
            let item = item.clone();
            disc("search-top-shuffle", "ShuffleIcon", t("common.shuffle"), false)
                .on_click(move |_, _, cx| cards::play_item(&item, true, None, cx))
        };
        let playing = cards::is_playing(item);
        let first_icon = if playing { "PauseIcon" } else { "PlayIcon" };
        let first_tip = t(if playing { "player.pause" } else { "player.play" });
        let first = disc("search-top-play", first_icon, first_tip, true).on_click(
            move |_, _, cx| match play.kind {
                "artist" => play_artist(&play, cx),
                _ => cards::toggle_or_play(&play, None, cx),
            },
        );
        let quiet =
            |b: Button| b.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        div().flex().items_center().gap_2().child(quiet(first)).child(quiet(second)).child(
            disc("search-top-more", "MoreHorizontalIcon", t("a11y.more_options"), false)
                .dropdown_menu_with_anchor(Anchor::TopLeft, move |m, window, cx| {
                    cards::item_menu(m, &more, window, cx)
                }),
        )
    }
}

/// `item` less the word that says what it is, under a heading that says so already: YouTube leads
/// an artist's line and a playlist's with it ("Playlist • Eko • 26 songs"), in its own language, so
/// it is told by how many parts there are.
pub(super) fn plain(item: &BrowseItem) -> BrowseItem {
    let least = match item.kind {
        "artist" => 2,
        "playlist" => 3,
        _ => return item.clone(),
    };
    let line = item.subtitle.as_deref().unwrap_or_default();
    let rest = line.split_once(" • ").filter(|_| line.split(" • ").count() >= least);
    match rest {
        Some((_, rest)) => BrowseItem { subtitle: Some(rest.to_owned()), ..item.clone() },
        None => item.clone(),
    }
}

/// What a top result is, and the line under its name. YouTube leads the line with the kind in its
/// own words ("EP", "Artist"), but for a song, whose line is its artists.
fn facts(item: &BrowseItem) -> (String, Option<String>) {
    let line = item.subtitle.clone().filter(|s| !s.is_empty());
    let kind = match item.kind {
        "song" if item.is_video => "player.video",
        "song" => "common.song_singular",
        "album" => "common.album_singular",
        "artist" => "common.artist_singular",
        _ => "common.playlist_singular",
    };
    let Some(l) = line.as_deref().filter(|_| item.kind != "song") else { return (t(kind), line) };
    let (first, rest) = l.split_once(" • ").map_or((l, None), |(a, b)| (a, Some(b.to_owned())));
    match first.contains(char::is_numeric) {
        true => (t(kind), line),
        false => (first.to_owned(), rest),
    }
}

/// An artist's Play, as their own page's: their songs playlist, else their top songs, from the
/// page read now (the card names neither).
fn play_artist(item: &BrowseItem, cx: &mut gpui::App) {
    let (id, name) = (item.id.clone(), item.title.clone());
    queue::remember_art(&name, item.thumbnail.clone(), cx);
    nav::try_run_then(
        cx,
        move |st| async move { songs_of(&st, id, name).await.map(|_| (None, ())) },
        |cx, ()| nav::open_player(cx),
    );
}

async fn songs_of(st: &std::sync::Arc<AppState>, id: String, name: String) -> Result<(), String> {
    let client = limusic_core::pages::metadata_client(st)?;
    let page = st.it.artist(client, &id).await.map_err(|e| {
        tracing::warn!("could not play artist {id}: {e}");
        t("toasts.could_not_play")
    })?;
    let songs = match page.top_songs_id {
        Some(pid) => limusic_core::pages::playlist(st, pid.clone(), None, None)
            .await
            .ok()
            .filter(|p| !p.items.is_empty())
            .map(|p| (p.items, Some(pid), rest(p.continuation, p.subtitle.as_deref()))),
        None => None,
    };
    let (items, source, more) = songs.unwrap_or((page.top_songs, None, None));
    if items.is_empty() {
        return Err(t("toasts.could_not_play"));
    }
    st.play_tracks(items, None, source, Some(name), false, more, None).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::detail::header_item;

    #[test]
    fn a_top_result_says_its_kind_once() {
        let top = |kind, line: &str| {
            facts(&BrowseItem { kind, subtitle: Some(line.into()), ..header_item() })
        };
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(top("album", "EP • J. Cole • 2026"), ("EP".to_owned(), some("J. Cole • 2026")));
        assert_eq!(top("artist", "Artist"), ("Artist".to_owned(), None));
        assert_eq!(
            top("artist", "15M listeners"),
            (t("common.artist_singular"), some("15M listeners"))
        );
        assert_eq!(top("song", "J. Cole"), (t("common.song_singular"), some("J. Cole")));
    }

    #[test]
    fn a_card_under_its_kinds_heading_does_not_say_it_again() {
        let line = |kind, line: &str| {
            plain(&BrowseItem { kind, subtitle: Some(line.into()), ..header_item() }).subtitle
        };
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(line("playlist", "Playlist • Eko • 26 songs"), some("Eko • 26 songs"));
        assert_eq!(line("playlist", "Eko • 26 songs"), some("Eko • 26 songs"));
        assert_eq!(line("artist", "Artist • 15M listeners"), some("15M listeners"));
        assert_eq!(line("artist", "15M listeners"), some("15M listeners"));
        assert_eq!(line("album", "EP • J. Cole • 2026"), some("EP • J. Cole • 2026"));
    }
}
