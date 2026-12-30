//! Settings search (#624, `settings-search.ts`): every row native draws, by its translation keys.
//! A query swaps the tab for the rows that match, grouped by tab; picking one opens its tab, glides
//! to the row and lights it.

use gpui::{div, prelude::*, px, AnyElement, App, Context, FontWeight, SharedString, Window};
use gpui_component::ActiveTheme as _;

use super::super::{motion, widgets};
use super::rows;
use super::{Settings, Tab};
use crate::i18n::{t, t_en, tf};

/// A row: its tab, its section label, title and hint keys, and the switch it shows under.
#[derive(Clone, Copy, Debug)]
pub(super) struct Entry {
    tab: Tab,
    section: Option<&'static str>,
    pub title: &'static str,
    desc: Option<&'static str>,
    under: Option<&'static str>,
}

type R = (&'static str, Option<&'static str>, Option<&'static str>);

/// The rows in the order the dialog shows them. A row added to a tab is added here; the test below
/// holds every key to en.json, and `every_row_is_indexed` to the tabs' own code.
const TABLE: &[(Tab, Option<&str>, &[R])] = &[
    // One entry per tab, so a word from a tab's hint finds the tab itself.
    (Tab::General, None, &[("settings.tabs.general", Some("settings.tabs.general_hint"), None)]),
    (Tab::Themes, None, &[("settings.tabs.themes", Some("settings.tabs.themes_hint"), None)]),
    (Tab::Playback, None, &[("settings.tabs.playback", Some("settings.tabs.playback_hint"), None)]),
    (Tab::Discord, None, &[("settings.tabs.discord", Some("settings.tabs.discord_hint"), None)]),
    (
        Tab::Scrobbling,
        None,
        &[("settings.tabs.scrobbling", Some("settings.tabs.scrobbling_hint"), None)],
    ),
    (Tab::Hotkeys, None, &[("settings.tabs.hotkeys", Some("settings.tabs.hotkeys_hint"), None)]),
    (Tab::Friends, None, &[("settings.tabs.friends", Some("settings.tabs.friends_hint"), None)]),
    (Tab::Devices, None, &[("settings.tabs.devices", Some("settings.tabs.devices_hint"), None)]),
    (Tab::Data, None, &[("settings.tabs.data", Some("settings.tabs.data_hint"), None)]),
    (
        Tab::Contributing,
        None,
        &[("settings.tabs.contributing", Some("settings.tabs.contributing_hint"), None)],
    ),
    (Tab::About, None, &[("settings.tabs.about", Some("settings.tabs.about_hint"), None)]),
    (
        Tab::Hotkeys,
        None,
        &[
            ("settings.hotkeys.enable", Some("settings.hotkeys.description"), None),
            (
                "settings.hotkeys.osd",
                Some("settings.hotkeys.osd_hint"),
                Some("settings.hotkeys.enable"),
            ),
            ("settings.hotkeys.in_app", Some("settings.hotkeys.in_app_hint"), None),
        ],
    ),
    (
        Tab::Hotkeys,
        Some("settings.hotkeys.section_playback"),
        &[
            (
                "settings.hotkeys.action_play_pause",
                Some("settings.hotkeys.action_play_pause_hint"),
                Some("settings.hotkeys.enable"),
            ),
            (
                "settings.hotkeys.action_next_track",
                Some("settings.hotkeys.action_next_track_hint"),
                Some("settings.hotkeys.enable"),
            ),
            (
                "settings.hotkeys.action_prev_track",
                Some("settings.hotkeys.action_prev_track_hint"),
                Some("settings.hotkeys.enable"),
            ),
            (
                "settings.hotkeys.action_seek_forward",
                Some("settings.hotkeys.action_seek_forward_hint"),
                Some("settings.hotkeys.enable"),
            ),
            (
                "settings.hotkeys.action_seek_backward",
                Some("settings.hotkeys.action_seek_backward_hint"),
                Some("settings.hotkeys.enable"),
            ),
            (
                "settings.hotkeys.action_toggle_shuffle",
                Some("settings.hotkeys.action_toggle_shuffle_hint"),
                Some("settings.hotkeys.enable"),
            ),
            (
                "settings.hotkeys.action_toggle_repeat",
                Some("settings.hotkeys.action_toggle_repeat_hint"),
                Some("settings.hotkeys.enable"),
            ),
        ],
    ),
    (
        Tab::Hotkeys,
        Some("settings.hotkeys.section_audio"),
        &[
            (
                "settings.hotkeys.action_volume_up",
                Some("settings.hotkeys.action_volume_up_hint"),
                Some("settings.hotkeys.enable"),
            ),
            (
                "settings.hotkeys.action_volume_down",
                Some("settings.hotkeys.action_volume_down_hint"),
                Some("settings.hotkeys.enable"),
            ),
            (
                "settings.hotkeys.action_mute_toggle",
                Some("settings.hotkeys.action_mute_toggle_hint"),
                Some("settings.hotkeys.enable"),
            ),
        ],
    ),
    (
        Tab::Hotkeys,
        Some("settings.hotkeys.section_library"),
        &[
            (
                "settings.hotkeys.action_like_song",
                Some("settings.hotkeys.action_like_song_hint"),
                Some("settings.hotkeys.enable"),
            ),
            (
                "settings.hotkeys.action_toggle_playlist",
                Some("settings.hotkeys.action_toggle_playlist_hint"),
                Some("settings.hotkeys.enable"),
            ),
            (
                "settings.hotkeys.target_playlist",
                Some("settings.hotkeys.target_playlist_hint"),
                Some("settings.hotkeys.enable"),
            ),
        ],
    ),
    (
        Tab::Hotkeys,
        Some("settings.hotkeys.section_window"),
        &[(
            "settings.hotkeys.action_show_app",
            Some("settings.hotkeys.action_show_app_hint"),
            Some("settings.hotkeys.enable"),
        )],
    ),
    (
        Tab::General,
        Some("settings.sections.language"),
        &[("settings.general.language", Some("settings.general.language_hint"), None)],
    ),
    (
        Tab::General,
        Some("settings.sections.activity"),
        &[
            ("player.history", Some("settings.playback.play_history_hint"), None),
            ("private.title", Some("private.hint"), None),
        ],
    ),
    (
        Tab::General,
        Some("settings.sections.system"),
        &[
            ("settings.general.close_to_tray", Some("settings.general.close_to_tray_hint"), None),
            ("settings.general.play_on_start", Some("settings.general.play_on_start_hint"), None),
            (
                "settings.general.track_notifications",
                Some("settings.general.track_notifications_hint"),
                None,
            ),
            (
                "settings.general.track_notifications_focused",
                Some("settings.general.track_notifications_focused_hint"),
                Some("settings.general.track_notifications"),
            ),
            ("settings.general.autostart", Some("settings.general.autostart_hint"), None),
            (
                "settings.general.start_minimized",
                Some("settings.general.start_minimized_hint"),
                Some("settings.general.autostart"),
            ),
            (
                "settings.general.system_titlebar",
                Some("settings.general.system_titlebar_hint"),
                None,
            ),
        ],
    ),
    (
        Tab::Themes,
        Some("settings.sections.theme"),
        &[
            ("settings.sections.theme", None, None),
            ("settings.themes.mode", Some("settings.themes.mode_hint"), None),
            ("settings.themes.match", Some("settings.themes.match_hint_any"), None),
        ],
    ),
    (
        Tab::Themes,
        Some("settings.sections.colors"),
        &[
            ("settings.themes.primary_color", Some("settings.themes.accent_hint"), None),
            ("settings.themes.background_color", Some("settings.themes.tint_hint"), None),
            ("settings.themes.artwork_accent", Some("settings.themes.artwork_accent_hint"), None),
            ("settings.themes.matugen", Some("settings.themes.matugen_hint"), None),
        ],
    ),
    (
        Tab::Themes,
        Some("settings.sections.interface"),
        &[
            ("settings.themes.roundness", Some("settings.themes.roundness_hint"), None),
            ("settings.themes.zoom", Some("settings.themes.zoom_hint"), None),
            ("settings.themes.app_icon", Some(super::appearance::APP_ICON_HINT), None),
            (
                "settings.themes.blur_playlist_header",
                Some("settings.themes.blur_playlist_header_hint"),
                None,
            ),
            (
                "settings.themes.now_playing_pill",
                Some("settings.themes.now_playing_pill_hint"),
                None,
            ),
            ("settings.themes.docked_bar", Some("settings.themes.docked_bar_hint"), None),
            ("settings.themes.bars", Some("settings.themes.bars_hint"), None),
            ("settings.themes.hide_liked", Some("settings.themes.hide_liked_hint"), None),
            ("settings.themes.hide_on_repeat", Some("settings.themes.hide_on_repeat_hint"), None),
        ],
    ),
    (
        Tab::Themes,
        Some("settings.sections.typography"),
        &[
            (
                "settings.themes.interface_font_label",
                Some("settings.themes.interface_font_short_hint"),
                None,
            ),
            (
                "settings.themes.heading_font_label",
                Some("settings.themes.heading_font_short_hint"),
                None,
            ),
            (
                "settings.themes.load_font_file",
                Some("settings.themes.load_font_file_hint_native"),
                None,
            ),
        ],
    ),
    (
        Tab::Themes,
        Some("settings.sections.player_view"),
        &[
            ("settings.themes.classic_player", Some("settings.themes.classic_player_hint"), None),
            ("settings.themes.cover_lyric", Some("settings.themes.cover_lyric_hint"), None),
            (
                "settings.themes.cover_lyric_romanized",
                Some("settings.themes.cover_lyric_romanized_hint"),
                Some("settings.themes.cover_lyric"),
            ),
            ("settings.themes.player_album", Some("settings.themes.player_album_hint"), None),
            ("settings.themes.open_player", Some("settings.themes.open_player_hint"), None),
            (
                "settings.themes.empty_click_player",
                Some("settings.themes.empty_click_player_hint"),
                None,
            ),
            (
                "settings.themes.artwork_background",
                Some("settings.themes.artwork_background_hint"),
                None,
            ),
            ("settings.themes.tabbed_player", Some("settings.themes.tabbed_player_hint"), None),
            ("settings.themes.theater_clock", Some("settings.themes.theater_clock_hint"), None),
            ("settings.themes.theater_clock_side", None, Some("settings.themes.theater_clock")),
            ("settings.themes.theater_clock_format", None, Some("settings.themes.theater_clock")),
        ],
    ),
    (
        Tab::Playback,
        Some("settings.sections.audio"),
        &[
            ("settings.playback.audio_quality", Some("settings.playback.audio_quality_hint"), None),
            ("dialogs.equalizer.title", Some("settings.playback.equalizer_hint"), None),
            (
                "settings.playback.normalize_volume",
                Some("settings.playback.normalize_volume_hint"),
                None,
            ),
            ("settings.playback.autoplay", Some("settings.playback.autoplay_hint"), None),
            ("settings.playback.crossfade", Some("settings.playback.crossfade_hint"), None),
            (
                "settings.playback.crossfade_duration",
                Some("settings.playback.crossfade_duration_hint"),
                Some("settings.playback.crossfade"),
            ),
            (
                "settings.playback.crossfade_manual",
                Some("settings.playback.crossfade_manual_hint"),
                Some("settings.playback.crossfade"),
            ),
            (
                "settings.playback.crossfade_skip_album",
                Some("settings.playback.crossfade_skip_album_hint"),
                Some("settings.playback.crossfade"),
            ),
            (
                "settings.playback.prevent_duplicates",
                Some("settings.playback.prevent_duplicates_hint"),
                None,
            ),
            (
                "settings.playback.auto_pause_other_audio",
                Some("settings.playback.auto_pause_other_audio_hint"),
                None,
            ),
            (
                "settings.playback.sticky_shuffle",
                Some("settings.playback.sticky_shuffle_hint"),
                None,
            ),
            (
                "settings.playback.shuffle_whole_queue",
                Some("settings.playback.shuffle_whole_queue_hint"),
                None,
            ),
        ],
    ),
    (
        Tab::Playback,
        Some("settings.sections.video"),
        &[
            ("settings.playback.music_videos", Some("settings.playback.music_videos_hint"), None),
            (
                "settings.playback.videos_first",
                Some("settings.playback.videos_first_hint"),
                Some("settings.playback.music_videos"),
            ),
            (
                "settings.playback.ambient_light",
                Some("settings.playback.ambient_light_hint"),
                Some("settings.playback.music_videos"),
            ),
            ("settings.playback.skip_offtopic", Some("settings.playback.skip_offtopic_hint"), None),
            ("settings.playback.hide_videos", Some("settings.playback.hide_videos_hint"), None),
        ],
    ),
    (
        Tab::Playback,
        Some("settings.sections.ai_music"),
        &[("settings.playback.hide_ai", Some("settings.playback.hide_ai_hint"), None)],
    ),
    (
        Tab::Playback,
        Some("settings.sections.blocked"),
        &[(
            "settings.playback.blocked_artists",
            Some("settings.playback.blocked_artists_hint"),
            None,
        )],
    ),
    (
        Tab::Playback,
        Some("settings.sections.lyrics"),
        &[
            ("lyrics.display", Some("lyrics.display_hint"), None),
            (
                "settings.playback.lyrics_sources",
                Some("settings.playback.lyrics_sources_hint"),
                None,
            ),
            (
                "settings.playback.lyrics_prefer_words",
                Some("settings.playback.lyrics_prefer_words_hint"),
                None,
            ),
            ("lyrics.delay", Some("lyrics.delay_hint"), None),
        ],
    ),
    (
        Tab::Playback,
        Some("settings.sections.translation"),
        &[
            ("settings.playback.translate", Some("settings.playback.translate_hint"), None),
            (
                "settings.playback.translate_with",
                Some("settings.playback.translate_with_hint"),
                Some("settings.playback.translate"),
            ),
            ("settings.playback.translate_to", None, Some("settings.playback.translate")),
            (
                "settings.playback.translate_words",
                Some("settings.playback.translate_words_hint"),
                None,
            ),
        ],
    ),
    (
        Tab::Playback,
        Some("karaoke.settings.title"),
        &[
            ("karaoke.settings.model", Some("karaoke.settings.model_desc"), None),
            ("karaoke.settings.cache_limit", Some("karaoke.settings.cache_limit_desc"), None),
            ("karaoke.settings.cache_used", Some("karaoke.settings.cache_used_desc"), None),
            ("karaoke.settings.device", Some("karaoke.settings.device_desc"), None),
            ("karaoke.settings.status", Some("karaoke.settings.status_desc"), None),
            ("karaoke.settings.credit", Some("karaoke.consent.credit"), None),
        ],
    ),
    (
        Tab::Playback,
        Some("settings.sections.advanced"),
        &[("settings.general.stream_clients", None, None)],
    ),
    (
        Tab::Discord,
        Some("settings.tabs.discord"),
        &[
            ("settings.discord.enable", Some("settings.discord.enable_hint"), None),
            ("settings.discord.show_paused", Some("settings.discord.show_paused_hint"), None),
            ("settings.discord.hide_details", Some("settings.discord.hide_details_hint"), None),
        ],
    ),
    (
        Tab::Discord,
        Some("settings.sections.discord_status"),
        &[
            ("settings.discord.status_line", Some("settings.discord.status_line_hint"), None),
            ("settings.discord.app_name", Some("settings.discord.app_name_hint"), None),
        ],
    ),
    (
        Tab::Discord,
        Some("settings.sections.discord_card"),
        &[
            ("settings.discord.line1", Some("settings.discord.line1_hint"), None),
            ("settings.discord.line2", Some("settings.discord.line2_hint"), None),
            ("settings.discord.cover", Some("settings.discord.cover_hint"), None),
            (
                "settings.discord.badge",
                Some("settings.discord.badge_hint"),
                Some("settings.discord.cover"),
            ),
            (
                "settings.discord.line3",
                Some("settings.discord.line3_hint"),
                Some("settings.discord.cover"),
            ),
            ("settings.discord.timestamps", Some("settings.discord.timestamps_hint"), None),
        ],
    ),
    (
        Tab::Discord,
        Some("settings.sections.discord_links"),
        &[
            ("settings.discord.link_line1", Some("settings.discord.links_hint"), None),
            ("settings.discord.link_line2", Some("settings.discord.links_hint"), None),
            (
                "settings.discord.link_cover",
                Some("settings.discord.links_hint"),
                Some("settings.discord.cover"),
            ),
        ],
    ),
    (
        Tab::Discord,
        Some("settings.sections.discord_buttons"),
        &[
            ("settings.discord.button1", Some("settings.discord.buttons_hint"), None),
            ("settings.discord.button2", Some("settings.discord.buttons_hint"), None),
        ],
    ),
    (
        Tab::Scrobbling,
        None,
        &[
            // The account cards have no title of their own; these read as one in a result.
            (
                "integrations.lastfm_scrobble_to",
                Some("settings.scrobbling.account_disconnected"),
                None,
            ),
            (
                "settings.scrobbling.lb_token_placeholder",
                Some("settings.scrobbling.lb_disconnected"),
                None,
            ),
            ("settings.scrobbling.enable", Some("settings.scrobbling.enable_hint"), None),
            ("settings.scrobbling.now_playing", Some("settings.scrobbling.now_playing_hint"), None),
        ],
    ),
    (
        Tab::Scrobbling,
        Some("settings.scrobbling.section_timing"),
        &[
            ("settings.scrobbling.percent", Some("settings.scrobbling.percent_hint"), None),
            ("settings.scrobbling.minutes", Some("settings.scrobbling.minutes_hint"), None),
        ],
    ),
    (
        Tab::Scrobbling,
        Some("settings.scrobbling.section_metadata"),
        &[
            (
                "settings.scrobbling.split_titles",
                Some("settings.scrobbling.split_titles_hint"),
                None,
            ),
            (
                "settings.playback.lastfm_primary_artist",
                Some("settings.playback.lastfm_primary_artist_hint"),
                None,
            ),
            (
                "settings.playback.lastfm_primary_strict",
                Some("settings.playback.lastfm_primary_strict_hint"),
                Some("settings.playback.lastfm_primary_artist"),
            ),
        ],
    ),
    (
        Tab::Scrobbling,
        None,
        &[
            ("settings.scrobbling.section_rules", Some("settings.scrobbling.rules_hint"), None),
            ("settings.scrobbling.section_edits", Some("settings.scrobbling.edits_hint"), None),
        ],
    ),
    (
        Tab::Friends,
        None,
        &[
            ("friends.edit_title", None, None),
            ("friends.shares", Some("friends.shares_hint"), None),
            ("friends.notify", Some("friends.notify_hint"), None),
            ("friends.recovery_title", Some("friends.recovery_desc"), None),
            ("friends.devices", Some("friends.devices_hint"), None),
            ("friends.blocked", Some("friends.blocked_hint"), None),
            ("friends.privacy", Some("friends.privacy_songs"), None),
            ("friends.sign_out", Some("friends.sign_out_hint"), None),
            ("friends.delete_profile", Some("friends.delete_hint"), None),
        ],
    ),
    (
        Tab::Data,
        Some("settings.sections.network"),
        &[("settings.general.proxy", Some("settings.general.proxy_hint"), None)],
    ),
    (
        Tab::Data,
        Some("settings.sections.storage"),
        &[
            ("settings.data.used", Some("settings.data.used_hint"), None),
            ("settings.data.library", Some("settings.data.library_hint"), None),
            ("settings.data.audio", Some("settings.data.audio_hint"), None),
            ("settings.data.karaoke", Some("karaoke.settings.cache_used_desc"), None),
            ("settings.data.models", Some("settings.data.models_hint"), None),
            ("settings.data.web", Some("settings.data.web_hint"), None),
            ("settings.data.other", Some("settings.data.other_hint"), None),
        ],
    ),
    (
        Tab::Data,
        Some("settings.sections.backup"),
        &[
            ("settings.data.backup_export", Some("settings.data.backup_export_hint"), None),
            ("settings.data.backup_restore", Some("settings.data.backup_restore_hint"), None),
            ("settings.data.auto_backup", Some("settings.data.auto_backup_hint"), None),
        ],
    ),
    (
        Tab::About,
        Some("settings.sections.support"),
        &[
            ("settings.about.discord", Some("settings.about.discord_hint"), None),
            ("settings.about.kofi", Some("settings.about.kofi_hint"), None),
        ],
    ),
    (
        Tab::About,
        Some("settings.sections.whats_new"),
        &[("settings.about.changelog", Some("settings.about.changelog_hint"), None)],
    ),
    (
        Tab::About,
        Some("settings.sections.updates"),
        &[
            ("settings.about.check_updates", None, None),
            ("settings.general.update_banner", Some("settings.general.update_banner_hint"), None),
            ("settings.about.beta", Some("settings.about.beta_hint"), None),
            ("settings.about.back_classic", Some("settings.about.back_classic_hint"), None),
        ],
    ),
    (
        Tab::About,
        Some("settings.sections.report"),
        &[
            ("settings.about.diagnostics", Some("settings.about.diagnostics_hint"), None),
            ("settings.about.diagnostics_save", Some("settings.about.diagnostics_save_hint"), None),
            ("settings.about.report_issue", Some("settings.about.report_issue_hint"), None),
        ],
    ),
];

/// Rows General leaves out on macOS.
const NOT_ON_MAC: [&str; 2] =
    ["settings.general.close_to_tray", "settings.general.system_titlebar"];

fn entries() -> impl Iterator<Item = Entry> {
    TABLE
        .iter()
        .flat_map(|(tab, section, rows)| {
            rows.iter().map(move |(title, desc, under)| Entry {
                tab: *tab,
                section: *section,
                title,
                desc: *desc,
                under: *under,
            })
        })
        // No media watcher on macOS, so the row is not there to find.
        .filter(|e| {
            !(cfg!(target_os = "macos") && e.title == "settings.playback.auto_pause_other_audio")
        })
        // Nor a close-to-tray or frame choice on macOS (✕ closes into the Dock, the traffic
        // lights are the frame).
        .filter(|e| !cfg!(target_os = "macos") || !NOT_ON_MAC.contains(&e.title))
        // Karaoke's processor row only where there is a graphics card path to pick.
        .filter(|e| {
            e.title != "karaoke.settings.device"
                || limusic_core::karaoke_ctl::DevicePref::gpu_supported()
        })
}

/// Every word of `query` somewhere in the row's words, in the window's language or English (the
/// web's `match`); the title's own hits first.
fn matches(query: &str) -> Vec<Entry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let terms: Vec<&str> = q.split_whitespace().collect();
    let mut hits: Vec<(u8, Entry)> = entries()
        .filter_map(|e| {
            let keys = [Some(e.title), e.desc, e.section];
            let mut hay = String::new();
            for k in keys.into_iter().flatten() {
                hay.push_str(&t(k).to_lowercase());
                hay.push('\n');
                hay.push_str(&t_en(k).to_lowercase());
                hay.push('\n');
            }
            if !terms.iter().all(|w| hay.contains(w)) {
                return None;
            }
            // Without the mark that keeps an Arabic title opening in Latin right to left.
            let name = t(e.title).trim_start_matches('\u{200F}').to_lowercase();
            let rank = if name == q {
                0
            } else if name.starts_with(&q) {
                1
            } else if name.contains(&q) {
                2
            } else {
                3
            };
            Some((rank, e))
        })
        .collect();
    hits.sort_by_key(|(r, _)| *r);
    hits.into_iter().map(|(_, e)| e).collect()
}

impl Settings {
    /// The hits for the query in the field, best first.
    pub(super) fn hits(&self, cx: &App) -> Vec<Entry> {
        matches(&self.query.read(cx).value())
    }

    /// Open the hit's tab and glide to its row, lit. A row behind a switch that is off lands on
    /// the switch.
    pub(super) fn open_hit(&mut self, e: Entry, window: &mut Window, cx: &mut Context<Self>) {
        self.go(e.tab, window, cx);
        let shown = match e.under {
            Some(under) if !self.under_on(under) => under,
            _ => e.title,
        };
        // A tab's own entry has no row: the tab opening is the answer. Other rows may sit under
        // no label (the Scrobbling accounts, rules and edits).
        if e.title != format!("settings.tabs.{}", e.tab.id()) {
            self.land = Some(SharedString::from(shown));
        }
        self.lit = None;
        cx.notify();
    }

    /// Whether the switch a row shows under is on now.
    fn under_on(&self, under: &str) -> bool {
        use super::super::theater::CLOCK_KEY;
        match under {
            "settings.playback.crossfade" => self.on("crossfade", false),
            "settings.playback.music_videos" => self.on("music_videos", false),
            "settings.themes.theater_clock" => {
                self.state.db.get_setting(CLOCK_KEY).as_deref() == Some("1")
            }
            "settings.themes.cover_lyric" => {
                self.state.db.get_setting(super::super::now::COVER_KEY).as_deref() != Some("0")
            }
            "settings.discord.cover" => self.rpc["cover"].as_bool().unwrap_or(true),
            "settings.playback.lastfm_primary_artist" => self.on("lastfm_primary_artist", false),
            "settings.hotkeys.enable" => limusic_core::hotkeys::load_config(&self.state.db).enabled,
            _ => true,
        }
    }

    /// The hits grouped by tab, in the order of each tab's best hit, so the top row is the one
    /// Enter opens. No hover transition on them: they scroll.
    pub(super) fn results(&self, cx: &mut Context<Self>) -> AnyElement {
        let q = self.query.read(cx).value().trim().to_owned();
        let first = q.to_lowercase().split_whitespace().next().unwrap_or("").to_owned();
        let hits = self.hits(cx);
        if hits.is_empty() {
            let muted = cx.theme().muted_foreground;
            return div()
                .py_16()
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tf("settings.search.empty", &[("query", &q)])),
                )
                .child(
                    div()
                        .mt(px(6.))
                        .text_xs()
                        .text_color(muted)
                        .child(t("settings.search.empty_hint")),
                )
                .into_any_element();
        }
        let mut groups: Vec<(Tab, Vec<Entry>)> = Vec::new();
        for e in hits {
            match groups.iter_mut().find(|(tab, _)| *tab == e.tab) {
                Some((_, rows)) => rows.push(e),
                None => groups.push((e.tab, vec![e])),
            }
        }
        let view = cx.entity().downgrade();
        let sections = groups.into_iter().map(|(tab, entries)| {
            let lines: Vec<AnyElement> = entries
                .into_iter()
                .enumerate()
                .map(|(i, e)| {
                    let view = view.clone();
                    let first = first.clone();
                    motion::hovered(
                        gpui::SharedString::from(format!("hit-{}-{i}", tab.id())),
                        move |h, _, cx| {
                            let theme = cx.theme();
                            let (fg, muted, primary) =
                                (theme.foreground, theme.muted_foreground, theme.primary);
                            let el = div()
                                .id(("hit", i))
                                .flex()
                                .items_center()
                                .gap_3()
                                .px_4()
                                .py_3()
                                .cursor_pointer()
                                .bg(fg.opacity(0.05 * h.t))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(marked(&t(e.title), &first, primary, cx))
                                        .when_some(e.desc, |d, k| {
                                            d.child(
                                                div()
                                                    .mt(px(2.))
                                                    .truncate()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(t(k)),
                                            )
                                        })
                                        .when_some(e.under, |d, k| {
                                            d.child(
                                                div().mt(px(2.)).text_xs().text_color(muted).child(
                                                    tf(
                                                        "settings.search.shown_when",
                                                        &[("setting", &t(k))],
                                                    ),
                                                ),
                                            )
                                        }),
                                )
                                .when_some(e.section, |d, k| {
                                    d.child(
                                        div().flex_none().text_xs().text_color(muted).child(t(k)),
                                    )
                                })
                                .child(
                                    widgets::icon("ArrowRight01Icon")
                                        .size(px(14.))
                                        .flex_none()
                                        .text_color(muted),
                                )
                                .on_click(move |_, window, cx| {
                                    let _ =
                                        view.update(cx, |this, cx| this.open_hit(e, window, cx));
                                });
                            h.track(el).into_any_element()
                        },
                    )
                    .into_any_element()
                })
                .collect();
            div().child(rows::label(tab.label(), cx)).child(rows::card(lines, cx))
        });
        div().flex().flex_col().gap_7().children(sections).into_any_element()
    }
}

/// The title with the query's first word marked, where lowercasing kept the length (or the mark
/// would land off by a letter).
fn marked(text: &str, term: &str, primary: gpui::Hsla, cx: &App) -> AnyElement {
    let lower = text.to_lowercase();
    let at = (lower.len() == text.len() && !term.is_empty()).then(|| lower.find(term)).flatten();
    let fg = cx.theme().foreground;
    let mark = gpui::HighlightStyle {
        color: Some(fg),
        background_color: Some(primary.opacity(0.25)),
        ..Default::default()
    };
    let styled = gpui::StyledText::new(text.to_owned())
        .with_highlights(at.map(|i| (i..i + term.len(), mark)));
    div().text_sm().font_weight(FontWeight::MEDIUM).child(styled).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_in_en_json() {
        let en: serde_json::Value =
            serde_json::from_str(include_str!("../../../../locales/en.json")).unwrap();
        let has =
            |k: &str| k.split('.').try_fold(&en, |v, p| v.get(p)).is_some_and(|v| v.is_string());
        for e in entries() {
            for k in [Some(e.title), e.desc, e.section, e.under].into_iter().flatten() {
                assert!(has(k), "{k} is not in en.json");
            }
        }
    }

    #[test]
    fn every_row_is_indexed() {
        let src = [
            include_str!("general.rs"),
            include_str!("appearance.rs"),
            include_str!("playback.rs"),
            include_str!("vocals.rs"),
            include_str!("data.rs"),
            include_str!("discord.rs"),
            include_str!("scrobbling.rs"),
            include_str!("hotkeys.rs"),
            include_str!("./friends.rs"),
            include_str!("about.rs"),
        ]
        .concat();
        // `Row::new("…")` with a literal key; the rows built from a name are listed by hand above.
        for part in src.split("Row::new(\"").skip(1) {
            let key = part.split('"').next().unwrap();
            // Rows built everywhere but macOS, which `entries` leaves out there to match.
            if cfg!(target_os = "macos") && NOT_ON_MAC.contains(&key)
                || key == "karaoke.settings.device"
                    && !limusic_core::karaoke_ctl::DevicePref::gpu_supported()
            {
                continue;
            }
            assert!(entries().any(|e| e.title == key), "{key} has no search entry");
        }
    }

    #[test]
    fn finds_by_any_word_in_order() {
        let hits = matches("crossfade");
        assert_eq!(hits[0].title, "settings.playback.crossfade");
        assert!(matches("zzzz qqqq").is_empty());
        assert!(matches("   ").is_empty());
    }
}
