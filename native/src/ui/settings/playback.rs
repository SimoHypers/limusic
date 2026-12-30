//! Settings ▸ Playback: audio quality and the playback switches, crossfade, music videos, blocked
//! artists, word-synced lyrics, and the stream clients. Each takes effect at once, as the Tauri
//! app's `set_setting` makes it.

use std::sync::Arc;

use gpui::{div, prelude::*, px, App, ClipboardItem, Context, Entity, FontWeight, Window};
use gpui_component::slider::{SliderEvent, SliderState};
use gpui_component::ActiveTheme as _;
use limusic_core::state::AppState;

use super::super::lyrics::Look;
use super::super::{nav, toast, widgets};
use super::rows::{self, Row, Section};
use super::{redraw, Settings};
use crate::i18n::{t, tf};

const QUALITIES: [(&str, &str); 3] = [
    ("LOW", "settings.playback.quality_low"),
    ("AUTO", "settings.playback.quality_auto"),
    ("HIGH", "settings.playback.quality_high"),
];

/// Where the two AI lists come from (D128), credited beside the switch.
const AISLIST_URL: &str = "https://github.com/Override92/AiSList";
const SOUNDPROOF_URL: &str = "https://github.com/NuclearBlox/SoundProof-Dumps";

/// How many blocked artists show before "Show all": the list is collapsed, never cut.
const BLOCKED_PREVIEW: usize = 5;

impl Settings {
    pub(super) fn playback(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        vec![
            Section::new("settings.sections.audio", self.audio(cx)),
            Section::new("settings.sections.video", self.video(cx)),
            Section::new("settings.sections.ai_music", vec![self.ai_row(cx)]),
            Section::new(
                "settings.sections.blocked",
                vec![Row::new("settings.playback.blocked_artists")
                    .hint("settings.playback.blocked_artists_hint")
                    .below(self.blocked_list(cx))],
            ),
            self.lyrics_look(window, cx),
            Section::new("settings.sections.lyrics", {
                let delay = self.lyrics_panel(window, cx).update(cx, |l, cx| l.delay(window, cx));
                vec![
                    self.sources_row(window, cx),
                    Row::new("lyrics.delay").hint("lyrics.delay_hint").control(delay),
                    Row::new("settings.playback.lyrics_prefer_words")
                        .hint("settings.playback.lyrics_prefer_words_hint")
                        .tall()
                        .control(self.flag("lyrics_prefer_words", false, cx, |st, _, _| {
                            // Cached lyrics outlive the order that produced them.
                            st.db.clear_lyrics_cache()
                        })),
                ]
            }),
            Section::new("settings.sections.translation", self.translate_rows(window, cx)),
            self.karaoke(window, cx),
            Section::new(
                "settings.sections.advanced",
                vec![Row::new("settings.general.stream_clients").below(self.clients(cx))],
            ),
        ]
    }

    /// How lyrics look: the panel behind the lyrics footer's button, here too because a button in a
    /// footer is easy to miss (D151).
    fn lyrics_look(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Section {
        let look = self.lyrics_panel(window, cx);
        Section::bare(rows::place(
            "lyrics.display".into(),
            div()
                .child(rows::label(t("lyrics.display"), cx))
                .child(rows::card(vec![look.into_any_element()], cx)),
            &self.places,
            &self.scroll,
        ))
    }

    fn lyrics_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Look> {
        let state = self.state.clone();
        self.lyrics_look
            .get_or_insert_with(|| cx.new(|cx| Look::new(state, false, window, cx)))
            .clone()
    }

    // shortcut: no "paused in a Listen Together room" or "while you edit lyrics" crossfade hints:
    // native has neither feature yet.
    fn audio(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let current = self.state.db.get_setting("quality").unwrap_or_else(|| "HIGH".into());
        let items = QUALITIES.iter().map(|(id, key)| (*id, t(key), None)).collect();
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let quality = rows::picker("quality", items, &current, move |q, _, cx| {
            st.db.set_setting("quality", q);
            // Cached stream URLs are keyed by video only: drop them so every song takes the new one.
            st.clear_caches();
            toast::success(cx, t("toasts.quality_updated"));
            redraw(&view, cx);
        });
        let experimental = t("settings.themes.experimental");
        let mut rows = vec![
            Row::new("settings.playback.audio_quality")
                .hint("settings.playback.audio_quality_hint")
                .control(quality),
            Row::new("dialogs.equalizer.title").hint("settings.playback.equalizer_hint").control(
                widgets::button("open-equalizer")
                    .outline()
                    .flex_none()
                    .px_3()
                    .label(t("settings.playback.equalizer_open"))
                    .on_click(|_, window, cx| super::super::equalizer::open(window, cx)),
            ),
            // Retunes the track that is playing, so the same loud part can be heard both ways (#298).
            switch_row(self, "normalize_volume", true, cx, |_, _, cx| {
                nav::run(cx, |st| Box::pin(async move { st.reapply_gain().await }))
            }),
            // The queue panel's switch follows through the queue event this sends.
            switch_row(self, "autoplay", true, cx, |_, on, cx| {
                nav::run(cx, move |st| Box::pin(async move { st.autoplay_changed(on).await }))
            }),
            switch_row(self, "crossfade", false, cx, |_, _, cx| apply_crossfade(cx))
                .badge(experimental.clone()),
        ];
        if self.on("crossfade", false) {
            let secs = self.fade.read(cx).value().start().to_string();
            let muted = cx.theme().muted_foreground;
            let mono = cx.theme().mono_font_family.clone();
            rows.push(
                Row::new("settings.playback.crossfade_duration")
                    .hint("settings.playback.crossfade_duration_hint")
                    .tall()
                    .control(
                        div()
                            .w(px(176.))
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(widgets::slider("crossfade-secs", &self.fade, false, true, cx))
                            .child(
                                div()
                                    .w(px(32.))
                                    .flex_none()
                                    .text_right()
                                    .text_xs()
                                    .font_family(mono)
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(muted)
                                    .child(tf(
                                        "settings.playback.crossfade_seconds",
                                        &[("secs", &secs)],
                                    )),
                            ),
                    ),
            );
            // Read at the next change of song, so there is nothing to apply.
            rows.push(switch_row(self, "crossfade_manual", true, cx, |_, _, _| {}));
            rows.push(switch_row(self, "crossfade_skip_album", false, cx, |_, _, cx| {
                nav::run(cx, |st| Box::pin(async move { st.albums_joined_changed().await }))
            }));
        }
        rows.push(switch_row(self, "prevent_duplicates", false, cx, |_, _, _| {}));
        // No media watcher on macOS, so the web does not offer it there.
        if !cfg!(target_os = "macos") {
            rows.push(switch_row(self, "auto_pause_other_audio", false, cx, |st, on, _| {
                st.set_auto_pause_enabled(on)
            }));
        }
        rows.push(switch_row(self, "sticky_shuffle", false, cx, |_, _, _| {}));
        rows.push(switch_row(self, "shuffle_whole_queue", false, cx, |_, _, _| {}));
        rows
    }

    /// Music videos on or off, whether a song with a video starts as it (`setMusicVideos`,
    /// `setVideosFirst`), and the ambient light: the view glowing with the video's own colours.
    /// The second and third only while the first is on, as the web's.
    fn video(&self, cx: &mut Context<Self>) -> Vec<Row> {
        let videos_on = super::super::video::videos(cx).read(cx).music_videos;
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let videos = rows::switch("music_videos", videos_on, move |on, _, cx| {
            st.db.set_setting("music_videos", if on { "true" } else { "false" });
            super::super::video::videos(cx).update(cx, |v, cx| {
                v.music_videos = on;
                cx.notify();
            });
            // The track already playing gets its picture now, and the queue moves to the version
            // the settings now pick.
            nav::run(cx, move |st| {
                Box::pin(async move {
                    if on {
                        st.attach_current_video().await;
                    }
                    st.apply_version_preference().await;
                })
            });
            redraw(&view, cx);
        });
        let mut rows = vec![Row::new("settings.playback.music_videos")
            .hint("settings.playback.music_videos_hint")
            .badge(t("settings.themes.experimental"))
            .tall()
            .control(videos)];
        if videos_on {
            rows.push(switch_row(self, "videos_first", true, cx, |_, _, cx| {
                nav::run(cx, |st| {
                    Box::pin(async move {
                        st.apply_version_preference().await;
                    })
                })
            }));
            // The Tauri app's key, written the way it writes it: both apps read the same setting.
            rows.push(
                switch_row(self, "ambient_light", false, cx, |_, on, cx| {
                    let panels = cx.global::<nav::Ui>().panels.clone();
                    panels.update(cx, |p, cx| {
                        p.ambient = on;
                        cx.notify();
                    })
                })
                .badge(t("settings.themes.experimental")),
            );
        }
        // Whether or not the picture shows: the talk is in the sound (D209).
        rows.push(switch_row(self, limusic_core::offtopic::KEY, false, cx, |_, _, cx| {
            nav::run(cx, |st| Box::pin(async move { st.offtopic_changed().await }))
        }));
        // Applies to what is fetched from here on: the live queue keeps what is already in it.
        rows.push(switch_row(self, "hide_videos", false, cx, |st, on, _| {
            st.it.set_hide_videos(on)
        }));
        rows
    }

    /// Hide AI-generated music (D128): the switch, then while it is on how fresh the lists are,
    /// whose they are, and the listener's own corrections.
    fn ai_row(&self, cx: &mut Context<Self>) -> Row {
        use limusic_core::aifilter;
        let on = aifilter::enabled(&self.state.db);
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let switch = rows::switch(aifilter::SETTING, on, move |on, _, cx| {
            // Written here too so the switch flips at once; the engine writes it again, applies
            // it and downloads the lists, then the page on screen is fetched through it.
            st.db.set_setting(aifilter::SETTING, if on { "true" } else { "false" });
            redraw(&view, cx);
            nav::try_run_then(
                cx,
                move |st| async move {
                    aifilter::set_enabled(&st, on).await;
                    Ok((None, ()))
                },
                |cx, ()| {
                    nav::refresh(cx);
                },
            );
        });
        let row = Row::new("settings.playback.hide_ai")
            .hint("settings.playback.hide_ai_hint")
            .tall()
            .control(switch);
        if on {
            row.below(self.ai_block(cx))
        } else {
            row
        }
    }

    fn ai_block(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        use limusic_core::aifilter;
        let muted = cx.theme().muted_foreground;
        let (count, built) = self.state.it.ai_stats();
        let status = match chrono::DateTime::from_timestamp(built as i64, 0) {
            Some(at) if count > 0 => {
                let lang = crate::i18n::current(self.state.db.get_setting("locale").as_deref());
                let day = at.with_timezone(&chrono::Local).date_naive();
                let date = super::super::stats::Dates::new(lang).medium(day);
                tf("settings.playback.ai_status", &[("count", &count.to_string()), ("date", &date)])
            }
            _ => t("settings.playback.ai_status_empty"),
        };
        // The licences ride on the links: credited, without a paragraph under the switch.
        let link = |id, name: &str, url, licence| {
            small_ghost(id, name.into(), Some("LinkSquare02Icon"), cx, move |cx| cx.open_url(url))
                .tooltip(t(licence))
        };
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .child(div().min_w_0().text_xs().text_color(muted).child(status))
            .child(link(
                "ai-aislist",
                "AiSList",
                AISLIST_URL,
                "settings.playback.ai_licence_aislist",
            ))
            .child(link(
                "ai-soundproof",
                "SoundProof",
                SOUNDPROOF_URL,
                "settings.playback.ai_licence_soundproof",
            ));
        let db = &self.state.db;
        let entries = aifilter::marked(db)
            .into_iter()
            .map(|e| (e, "settings.playback.ai_marked"))
            .chain(aifilter::allowed(db).into_iter().map(|e| (e, "settings.playback.ai_not_ai")));
        let view = cx.entity().downgrade();
        // shortcut: every correction shown, no "Show all" as blocked artists have; fold them
        // the same way if someone's list grows long.
        let lines: Vec<_> = entries
            .enumerate()
            .map(|(i, (entry, kind))| {
                let (key, st, view) = (entry.key().to_owned(), self.state.clone(), view.clone());
                rows::inset(cx)
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().min_w_0().truncate().text_xs().child(entry.name.clone()))
                            .child(rows::badge(t(kind), cx)),
                    )
                    .child(
                        widgets::icon_button(
                            ("ai-forget", i),
                            "Cancel01Icon",
                            14.,
                            tf("settings.playback.ai_forget", &[("name", &entry.name)]),
                            muted,
                            cx,
                            move |_, _, cx| {
                                aifilter::forget(&st.db, &key);
                                nav::run(cx, |st| Box::pin(async move { aifilter::apply(&st) }));
                                redraw(&view, cx);
                            },
                        )
                        .flex_none(),
                    )
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(head)
            .when(!lines.is_empty(), |d| d.child(div().flex().flex_col().gap_2().children(lines)))
            .into_any_element()
    }

    /// The blocked artists, each with its unblock button; past five behind "Show all", and the
    /// whole list copied as JSON (the stored value, so it can go into another install).
    fn blocked_list(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let list = limusic_core::blocked::list(&self.state.db);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        if list.is_empty() {
            return div()
                .text_xs()
                .line_height(px(19.5))
                .text_color(muted)
                .child(t("settings.playback.blocked_artists_empty"))
                .into_any_element();
        }
        let view = cx.entity().downgrade();
        let n = list.len();
        let shown = if self.all_blocked { n } else { n.min(BLOCKED_PREVIEW) };
        let lines = list.iter().take(shown).enumerate().map(|(i, entry)| {
            let (key, st, view) = (entry.key().to_owned(), self.state.clone(), view.clone());
            rows::inset(cx).child(div().truncate().text_xs().child(entry.name.clone())).child(
                widgets::icon_button(
                    ("unblock", i),
                    "Cancel01Icon",
                    14.,
                    tf("settings.playback.blocked_artists_remove", &[("name", &entry.name)]),
                    muted,
                    cx,
                    move |_, _, cx| {
                        limusic_core::blocked::unblock(&st.db, &key);
                        st.it.set_blocked(limusic_core::blocked::block_list(&st.db));
                        redraw(&view, cx);
                    },
                ),
            )
        });
        let more = (n > BLOCKED_PREVIEW).then(|| {
            let label = if self.all_blocked {
                t("settings.playback.blocked_artists_show_less")
            } else {
                tf("settings.playback.blocked_artists_show_all", &[("count", &n.to_string())])
            };
            let view = view.clone();
            small_ghost("blocked-more", label, None, cx, move |cx| {
                let _ = view.update(cx, |this, cx| {
                    this.all_blocked = !this.all_blocked;
                    cx.notify();
                });
            })
        });
        let json = serde_json::to_string_pretty(&list).unwrap_or_default();
        let copy = small_ghost(
            "blocked-copy",
            t("settings.playback.blocked_artists_copy"),
            Some("Copy01Icon"),
            cx,
            move |cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(json.clone()));
                toast::success(cx, tf("toasts.blocked_copied", &[("count", &n.to_string())]));
            },
        );
        div()
            .flex()
            .flex_col()
            .child(div().flex().flex_col().gap_2().children(lines))
            .child(
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children(more)
                    .child(div().ml_auto().child(copy)),
            )
            .into_any_element()
    }

    /// Every client the orchestrator tries, each on its own switch (`disabled_stream_clients`).
    fn clients(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let disabled = self.state.disabled_clients();
        let names = std::iter::once(innertube::MAIN_CLIENT)
            .chain(innertube::STREAM_FALLBACK_ORDER.iter().copied());
        let view = cx.entity().downgrade();
        let lines = names.map(|name| {
            let (st, view) = (self.state.clone(), view.clone());
            rows::inset(cx).child(div().text_xs().font_family(mono.clone()).child(name)).child(
                rows::switch(
                    gpui::SharedString::from(format!("client-{name}")),
                    !disabled.contains(name),
                    move |on, _, cx| {
                        let mut set = st.disabled_clients();
                        if on {
                            set.remove(name);
                        } else {
                            set.insert(name.to_owned());
                        }
                        let mut v: Vec<_> = set.into_iter().collect();
                        v.sort();
                        st.db.set_setting("disabled_stream_clients", &v.join(","));
                        redraw(&view, cx);
                    },
                ),
            )
        });
        div()
            .child(
                div()
                    .mb_3()
                    .max_w(px(560.))
                    .text_xs()
                    .line_height(px(19.5))
                    .text_color(muted)
                    .child(tf(
                        "settings.general.stream_clients_hint",
                        &[("var", "LIMUSIC_DISABLED_CLIENTS")],
                    )),
            )
            .child(div().flex().flex_col().gap_2().children(lines))
            .into_any_element()
    }
}

/// A Playback switch kept under its own key, its words at `settings.playback.<key>`, `<key>_hint`.
fn switch_row(
    s: &Settings,
    key: &'static str,
    default: bool,
    cx: &Context<Settings>,
    apply: impl Fn(&Arc<AppState>, bool, &mut App) + 'static,
) -> Row {
    Row::new(format!("settings.playback.{key}"))
        .hint(&format!("settings.playback.{key}_hint"))
        .tall()
        .control(s.flag(key, default, cx, apply))
}

/// A small ghost button in a row's block (`variant="ghost" size="sm" class="h-7 px-2 text-xs"`).
pub(super) fn small_ghost(
    id: &'static str,
    label: String,
    icon: Option<&'static str>,
    cx: &App,
    on_click: impl Fn(&mut App) + 'static,
) -> gpui_component::button::Button {
    use gpui_component::button::ButtonVariants as _;
    use gpui_component::{Icon, Sizable as _};
    let fg = cx.theme().foreground;
    let b = widgets::button(id)
        .custom(widgets::ghost(fg, cx))
        .label(label)
        .h_7()
        .px_2()
        .xsmall()
        .on_click(move |_, _, cx| on_click(cx));
    match icon {
        Some(name) => b.icon(Icon::new(super::super::tracks::Hi(name))),
        None => b,
    }
}

/// Both crossfade settings are one player setting; it applies from the next track change.
fn apply_crossfade(cx: &App) {
    nav::run(cx, |st| {
        Box::pin(async move {
            st.apply_crossfade().await;
        })
    });
}

/// The crossfade length, 1 to 10 seconds, saved when the thumb is let go. The player clamps a
/// stored value the same way (`saved_crossfade`), so the number shown is the one heard.
pub(super) fn crossfade_slider(state: &Arc<AppState>, cx: &mut App) -> Entity<SliderState> {
    let secs = state
        .db
        .get_setting("crossfade_secs")
        .and_then(|s| s.parse::<f32>().ok())
        .filter(|s| s.is_finite())
        .map_or(5., |s| s.clamp(1., 10.));
    let fade = cx.new(|_| SliderState::new().min(1.).max(10.).step(1.).default_value(secs));
    let st = state.clone();
    cx.subscribe(&fade, move |_, ev: &SliderEvent, cx| {
        if let SliderEvent::Release(v) = ev {
            st.db.set_setting("crossfade_secs", &(v.start() as u32).to_string());
            apply_crossfade(cx);
        }
    })
    .detach();
    fade
}
