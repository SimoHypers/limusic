//! Settings ▸ Discord (`DiscordSettings.svelte`): every Rich Presence control, beside a mock of the
//! card they shape (`DiscordCard.svelte`). The layout is one JSON blob (`discord_rpc_config`) the
//! presence thread in core reads; this tab edits it and hands it over as the typing settles.

use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, relative, rgb, Anchor,
    AnyElement, App, Context, FontWeight, Hsla, ImageSource, SharedString, Window,
};
use gpui_component::button::{ButtonCustomVariant, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::popover::Popover;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon};
use limusic_core::discord::RpcConfig;
use limusic_core::state::AppState;
use serde_json::Value;

use super::super::tracks::Hi;
use super::super::{motion, nav::Ui, widgets};
use super::rows::{self, Row, Section};
use super::Settings;
use crate::i18n::t;
use crate::theme;

pub(super) const CONFIG_KEY: &str = "discord_rpc_config";
const ENABLED_KEY: &str = "discord_rpc";

const LINE1: &[&str] = &["title", "artist", "album"];
const LINE2: &[&str] = &["artist", "artist_album", "album", "title", "off"];
const LINE3: &[&str] = &["album", "artist", "title", "off"];
const BUTTONS: &[&str] = &["listen", "album", "artist", "app", "off"];

/// The saved layout with every field filled, as core reads it.
pub(super) fn load(state: &AppState) -> Value {
    let cfg = RpcConfig::parse(state.db.get_setting(CONFIG_KEY).as_deref());
    serde_json::to_value(cfg).unwrap_or_default()
}

fn defaults() -> Value {
    serde_json::to_value(RpcConfig::default()).unwrap_or_default()
}

/// What a line slot reads for `t` (`cardText`, the same rules as `text_for` in core).
fn card_text(slot: &str, t: &Track) -> Option<String> {
    fn some(s: &Option<String>) -> Option<&str> {
        s.as_deref().map(str::trim).filter(|s| !s.is_empty())
    }
    let (artist, album) = (some(&t.artists), some(&t.album));
    match slot {
        "title" => some(&t.title).map(str::to_owned),
        "artist" => artist.map(str::to_owned),
        "album" => album.map(str::to_owned),
        "artist_album" => match (artist, album) {
            (Some(a), Some(b)) => Some(format!("{a} \u{2014} {b}")),
            (a, b) => a.or(b).map(str::to_owned),
        },
        _ => None,
    }
}

/// Whether a slot has something to open (`cardLink`): a local file has no page at all.
fn has_link(slot: &str, t: &Track) -> bool {
    !t.local
        && match slot {
            "title" => true,
            "artist" | "artist_album" => t.artist_id.is_some(),
            "album" => t.album_id.is_some(),
            _ => false,
        }
}

/// The button labels exactly as core sends them: English on the wire, so English on the card.
fn button_label(kind: &str) -> &'static str {
    match kind {
        "listen" => "Listen on YouTube Music",
        "album" => "View album",
        "artist" => "View artist",
        _ => "Get Limusic",
    }
}

/// What the card shows: the playing song, or a stand-in.
struct Track {
    song: Option<innertube::SongItem>,
    title: Option<String>,
    artists: Option<String>,
    album: Option<String>,
    artist_id: Option<String>,
    album_id: Option<String>,
    local: bool,
}

impl Settings {
    fn rpc_on(&self, key: &str) -> bool {
        self.rpc[key].as_bool().unwrap_or(false)
    }

    fn rpc_str(&self, key: &str) -> String {
        self.rpc[key].as_str().unwrap_or("").to_owned()
    }

    /// Change one field: the preview at once, the presence once the edits settle (Discord drops
    /// updates that come too close together). Detached, so closing the dialog keeps the last one.
    pub(super) fn set_rpc(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        self.rpc[key] = value;
        self.rpc_gen += 1;
        let (gen, json, st) = (self.rpc_gen, self.rpc.to_string(), self.state.clone());
        // Stored now, so Settings reopened within the wait loads this edit; only the push waits.
        st.db.set_setting(CONFIG_KEY, &json);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let newer = this.update(cx, |this, _| this.rpc_gen != gen).unwrap_or(false);
            if !newer {
                st.set_discord_config(&json);
            }
        })
        .detach();
        cx.notify();
    }

    fn rpc_switch(&self, key: &'static str, cx: &Context<Self>) -> gpui_component::switch::Switch {
        let view = cx.entity().downgrade();
        rows::switch(
            SharedString::from(format!("rpc-{key}")),
            self.rpc_on(key),
            move |on, _, cx| {
                let _ = view.update(cx, |this, cx| this.set_rpc(key, Value::Bool(on), cx));
            },
        )
    }

    /// A dropdown over one slot's choices, each named by `label`.
    fn rpc_pick(
        &mut self,
        key: &'static str,
        ids: &'static [&'static str],
        label: fn(&str) -> String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let current = self.rpc_str(key);
        let items = ids.iter().map(|id| (*id, label(id))).collect();
        self.select(
            key,
            items,
            &current,
            move |this, id, cx| this.set_rpc(key, Value::String(id.into()), cx),
            window,
            cx,
        )
    }

    pub(super) fn discord(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let enabled = self.on(ENABLED_KEY, false);
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let enable = rows::switch("rpc-enabled", enabled, move |on, _, cx| {
            st.db.set_setting(ENABLED_KEY, if on { "true" } else { "false" });
            st.set_discord_enabled(on);
            crate::ui::topbar::discord_switched(on, cx);
            super::redraw(&view, cx);
        });
        let row = |key: &str| Row::new(SharedString::from(format!("settings.discord.{key}")));
        let hinted = |key: &str| row(key).hint(&format!("settings.discord.{key}_hint")).wide_desc();
        let mut out = vec![Section::plain(vec![
            Row::new("settings.discord.enable")
                .hint("settings.discord.enable_hint")
                .wide_desc()
                .control(enable),
            hinted("show_paused").control(self.rpc_switch("show_paused", cx)),
            hinted("hide_details").control(self.rpc_switch("hide_details", cx)),
        ])];
        // Under "hide details" nothing else reaches Discord: the rest goes, as the web's does.
        if self.rpc_on("hide_details") {
            return out;
        }
        let content = |id: &str| t(&format!("settings.discord.content_{id}"));
        let line = |n: &str, this: &Settings| content(&this.rpc_str(n));
        let status_items = vec![
            ("app", t("settings.discord.status_app")),
            ("line1", format!("{} · {}", t("settings.discord.status_line1"), line("line1", self))),
            ("line2", format!("{} · {}", t("settings.discord.status_line2"), line("line2", self))),
        ];
        let status_now = self.rpc_str("status_line");
        let status = self.select(
            "status_line",
            status_items,
            &status_now,
            |this, id, cx| this.set_rpc("status_line", Value::String(id.into()), cx),
            window,
            cx,
        );
        out.push(Section::new(
            "settings.sections.discord_status",
            vec![
                hinted("status_line").control(status),
                hinted("app_name").control(
                    div()
                        .w(px(192.))
                        .child(Input::new(&self.rpc_name).rounded(theme::radius_4xl())),
                ),
            ],
        ));
        let content_label = |id: &str| t(&format!("settings.discord.content_{id}"));
        let mut card = vec![
            hinted("line1").control(self.rpc_pick("line1", LINE1, content_label, window, cx)),
            hinted("line2").control(self.rpc_pick("line2", LINE2, content_label, window, cx)),
            hinted("cover").control(self.rpc_switch("cover", cx)),
        ];
        let cover = self.rpc_on("cover");
        if cover {
            card.push(hinted("badge").control(self.rpc_switch("badge", cx)));
            card.push(hinted("line3").control(self.rpc_pick(
                "line3",
                LINE3,
                content_label,
                window,
                cx,
            )));
        }
        card.push(hinted("timestamps").control(self.rpc_switch("timestamps", cx)));
        out.push(Section::new("settings.sections.discord_card", card));
        let mut links = vec![
            row("link_line1").control(self.rpc_switch("link_line1", cx)),
            row("link_line2").control(self.rpc_switch("link_line2", cx)),
        ];
        if cover {
            links.push(row("link_cover").control(self.rpc_switch("link_cover", cx)));
        }
        out.push(
            Section::new("settings.sections.discord_links", links)
                .note("settings.discord.links_hint"),
        );
        let button = |id: &str| t(&format!("settings.discord.button_{id}"));
        out.push(
            Section::new(
                "settings.sections.discord_buttons",
                vec![
                    row("button1").control(self.rpc_pick("button1", BUTTONS, button, window, cx)),
                    row("button2").control(self.rpc_pick("button2", BUTTONS, button, window, cx)),
                ],
            )
            .note("settings.discord.buttons_hint"),
        );
        out
    }

    /// A dropdown (shadcn's Select, `w-48`): the choice on a pill, the list under it on a click.
    /// One is open at a time, by `id`.
    pub(super) fn select(
        &mut self,
        id: &'static str,
        items: Vec<(&'static str, String)>,
        current: &str,
        pick: impl Fn(&mut Settings, &'static str, &mut Context<Settings>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.open_select == Some(id);
        let label = items.iter().find(|(v, _)| *v == current).map(|(_, l)| l.clone());
        let label = label.unwrap_or_else(|| current.to_owned());
        let turn = motion::follow(
            motion::key(id, "turn"),
            open,
            motion::normal(cx),
            motion::moving(cx),
            true,
            window,
            cx,
        );
        let theme = cx.theme();
        let (fg, muted, input) = (theme.foreground, theme.muted_foreground, theme.input);
        // Material You's trigger (`[data-slot='select-trigger']`): a muted fill with no border, and
        // not a button's squeeze (D130). The kit draws a custom colour at a fifth: the fill is set
        // on the button.
        let material = crate::theme::extra(cx).material;
        let (fill, edge, lit) = if material {
            (theme.muted, theme.transparent, theme.muted.blend(fg.opacity(0.06)))
        } else {
            (input.opacity(0.3), input, input.opacity(0.5))
        };
        let variant = ButtonCustomVariant::new(cx)
            .color(if material { theme.transparent } else { fill })
            .foreground(fg)
            .hover(lit)
            .active(lit);
        let trigger = widgets::button(motion::key(id, "select"))
            .custom(variant)
            .when(material, |b| b.bg(fill).squeeze(None))
            .h_9()
            .w(px(192.))
            .px_3()
            .border_1()
            .border_color(edge)
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().text_sm().child(label))
                    .child(
                        widgets::icon("ArrowDown01Icon")
                            .size_4()
                            .flex_none()
                            .text_color(muted)
                            .with_transformation(gpui::Transformation::rotate(gpui::Radians(
                                std::f32::consts::PI * turn,
                            ))),
                    ),
            );
        let (view, list_view) = (cx.entity().downgrade(), cx.entity().downgrade());
        let pick = Rc::new(pick);
        let current = current.to_owned();
        Popover::new(motion::key(id, "list"))
            .anchor(Anchor::TopRight)
            .open(open)
            .on_open_change(move |open, _, cx| {
                let open = *open;
                let _ = view.update(cx, |this, cx| {
                    this.open_select = open.then_some(id);
                    cx.notify();
                });
            })
            .trigger(trigger)
            .p_1()
            .rounded(theme::radius_xl())
            .content(move |_, _, _| {
                let list = items.iter().enumerate().map(|(n, (value, label))| {
                    let (value, label, on) = (*value, label.clone(), *value == current);
                    let pick = pick.clone();
                    let view = list_view.clone();
                    motion::hovered(motion::key((id, n), "item"), move |h, _, cx| {
                        let theme = cx.theme();
                        let (fg, wash) = (theme.foreground, theme.accent);
                        let el = div()
                            .id(motion::key((id, n), "row"))
                            .h_8()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .rounded(theme::radius_md())
                            .bg(wash.opacity(h.t))
                            .cursor_pointer()
                            .text_sm()
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            .when(on, |d| {
                                d.child(
                                    widgets::icon("Tick02Icon").size_4().flex_none().text_color(fg),
                                )
                            })
                            .on_click(move |_, _, cx| {
                                let pick = pick.clone();
                                let _ = view.update(cx, |this, cx| {
                                    this.open_select = None;
                                    pick(this, value, cx);
                                });
                            });
                        h.track(el).into_any_element()
                    })
                });
                // Languages run past the window; the short lists stay as tall as they are.
                div()
                    .id(motion::key(id, "scroll"))
                    .w(px(192.))
                    .max_h(px(320.))
                    .overflow_y_scrollbar()
                    .child(div().flex().flex_col().children(list))
            })
            .into_any_element()
    }

    /// The preview beside the rows: the card your friends see and the line under your name, live
    /// on the playing song.
    pub(super) fn discord_preview(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, primary) = (theme.muted_foreground, theme.border, theme.primary);
        let pb = cx.global::<Ui>().playback.read(cx);
        let (position, duration, paused) = (pb.position, pb.duration, !pb.playing);
        let song = pb.now.clone();
        let track = match &song {
            Some(s) => Track {
                title: Some(s.title.clone()),
                artists: Some(s.artists.clone()),
                album: s.album.clone(),
                artist_id: s.artist_id.clone(),
                album_id: s.album_id.clone(),
                local: limusic_core::local::is_local_song(&s.video_id),
                song: Some(s.clone()),
            },
            None => Track {
                song: None,
                title: Some("Higher Ground".into()),
                artists: Some("Nova Sky".into()),
                album: Some("Night Signals".into()),
                artist_id: Some("UCsample".into()),
                album_id: Some("MPREsample".into()),
                local: false,
            },
        };
        // A sample track needs a plausible bar.
        let (position, duration, paused) =
            if song.is_some() { (position, duration, paused) } else { (66., 204., false) };
        let enabled = self.on(ENABLED_KEY, false);
        let untouched = self.rpc == defaults();
        let view = cx.entity().downgrade();
        let reset = widgets::button("rpc-reset")
            .custom(widgets::ghost(muted, cx))
            .h_7()
            .px_2()
            .text_xs()
            .icon(Icon::new(Hi("ArrowTurnBackwardIcon")))
            .label(t("settings.discord.reset"))
            .disabled(untouched)
            .when(untouched, |b| b.cursor_default())
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    let fresh = defaults();
                    let name = fresh["app_name"].as_str().unwrap_or("").to_owned();
                    this.rpc_name.update(cx, |s, cx| s.set_value(name, window, cx));
                    if let Value::Object(map) = fresh {
                        for (k, v) in map {
                            this.set_rpc(&k, v, cx);
                        }
                    }
                });
            });
        let sub = |key: &str| {
            div()
                .mb(px(6.))
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .child(t(key))
        };
        let pill = div()
            .rounded(theme::radius_4xl())
            .bg(primary.opacity(0.12))
            .px(px(6.))
            .py(px(2.))
            .text_size(px(10.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(primary)
            .child(if song.is_some() {
                t("settings.discord.preview_live")
            } else {
                t("settings.discord.preview_sample")
            });
        let show_paused = self.rpc_on("show_paused");
        let off_air = !enabled || (paused && !show_paused);
        div()
            .w(px(352.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(border)
            .bg(theme.muted.opacity(0.3))
            .px_5()
            .py_5()
            .child(
                div()
                    .mb(px(10.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(rows::label(t("settings.discord.preview"), cx).mb_0())
                    .child(pill),
            )
            .child(sub("settings.discord.preview_card"))
            .child(
                div()
                    .opacity(if off_air { 0.45 } else { 1. })
                    .child(self.card(&track, paused, position, duration, cx)),
            )
            .child(div().mt_4().child(sub("settings.discord.preview_status")))
            // Dimmed with the card: nothing is sent, so the member list shows no song either.
            .child(
                div().opacity(if off_air { 0.45 } else { 1. }).child(self.status_row(&track, cx)),
            )
            .when(off_air, |d| {
                d.child(div().mt(px(10.)).text_xs().line_height(px(19.5)).text_color(muted).child(
                    if enabled {
                        t("settings.discord.preview_paused")
                    } else {
                        t("settings.discord.off_notice")
                    },
                ))
            })
            .child(div().mt_auto().pt_3().flex().child(reset))
            .into_any_element()
    }

    /// Discord's "Listening to" card, in Discord's own colours: a picture of another app, so the
    /// Limusic theme would make it less true, not more. The same for its English strings.
    fn card(
        &self,
        track: &Track,
        paused: bool,
        position: f64,
        duration: f64,
        cx: &App,
    ) -> AnyElement {
        static ICON: LazyLock<Arc<gpui::Image>> = LazyLock::new(|| {
            Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                include_bytes!("../../../../assets/icons/64x64.png").to_vec(),
            ))
        });
        let c = |hex: u32| -> Hsla { rgb(hex).into() };
        let app = Some(self.rpc_str("app_name"))
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Limusic".into());
        let line1_slot = self.rpc_str("line1");
        let line1 =
            card_text(&line1_slot, track).or_else(|| track.title.clone()).unwrap_or_default();
        let line2 = card_text(&self.rpc_str("line2"), track);
        let cover = self.rpc_on("cover");
        let line3 = cover.then(|| card_text(&self.rpc_str("line3"), track)).flatten();
        let link1_slot =
            if card_text(&line1_slot, track).is_none() { "title".into() } else { line1_slot };
        let link1 = self.rpc_on("link_line1") && has_link(&link1_slot, track);
        let link2 = self.rpc_on("link_line2") && has_link(&self.rpc_str("line2"), track);
        let link_cover =
            self.rpc_on("link_cover") && (has_link("album", track) || has_link("title", track));
        let hide = self.rpc_on("hide_details");
        let bar = self.rpc_on("timestamps") && !(paused && self.rpc_on("show_paused"));
        let buttons: Vec<String> = ["button1", "button2"]
            .iter()
            .map(|k| self.rpc_str(k))
            .filter(|k| {
                k != "off"
                    && (k == "app" || has_link(if k == "listen" { "title" } else { k }, track))
            })
            .collect();
        let underline = |d: gpui::Div, on: bool| {
            if on {
                d.underline().cursor_pointer()
            } else {
                d
            }
        };
        let art = match &track.song {
            Some(s) => widgets::cover(s, 60., px(4.), 128, cx),
            None => div()
                .size_full()
                .rounded(theme::radius_md())
                .flex()
                .items_center()
                .justify_center()
                .bg(linear_gradient(
                    135.,
                    linear_color_stop(c(0x5865f2).opacity(0.5), 0.),
                    linear_color_stop(c(0xeb459e).opacity(0.4), 1.),
                ))
                .child(
                    widgets::icon("MusicNote01Icon")
                        .size(px(22.))
                        .text_color(gpui::white().opacity(0.7)),
                )
                .into_any_element(),
        };
        let pct = if duration > 0. { (position / duration).clamp(0., 1.) as f32 } else { 0. };
        let mono = cx.theme().mono_font_family.clone();
        let time = |s: f64| {
            div()
                .flex_none()
                .font_family(mono.clone())
                .text_size(px(11.))
                .text_color(c(0xb5bac1))
                .child(widgets::clock(s))
        };
        div()
            .w_full()
            .rounded(theme::radius_lg())
            .bg(c(0x232428))
            .border_1()
            .border_color(gpui::black().opacity(0.4))
            .px_3()
            .py(px(10.))
            .child(
                div()
                    .mb_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(0xb5bac1))
                            .child(format!("Listening to {app}")),
                    )
                    .child(
                        widgets::icon("MoreHorizontalIcon")
                            .size_4()
                            .flex_none()
                            .text_color(c(0xb5bac1)),
                    ),
            )
            .when(!hide, |d| {
                d.child(
                    div()
                        .flex()
                        .gap_3()
                        .when(cover, |d| {
                            d.child(
                                div()
                                    .relative()
                                    .size(px(60.))
                                    .flex_none()
                                    .rounded(theme::radius_md())
                                    .bg(c(0x1e1f22))
                                    .when(link_cover, |d| {
                                        d.border_1().border_color(c(0xb5bac1).opacity(0.5))
                                    })
                                    .child(art)
                                    .when(self.rpc_on("badge"), |d| {
                                        // `small_image`: a circle clipped to the artwork's corner.
                                        d.child(
                                            div()
                                                .absolute()
                                                .right(px(-6.))
                                                .bottom(px(-6.))
                                                .size(px(26.))
                                                .rounded_full()
                                                .bg(c(0x232428))
                                                .p(px(2.))
                                                .child(
                                                    img(ImageSource::Image(ICON.clone()))
                                                        .size_full()
                                                        .rounded_full(),
                                                ),
                                        )
                                    }),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .justify_center()
                                .gap(px(1.))
                                .child(
                                    underline(
                                        div()
                                            .truncate()
                                            .text_size(px(14.))
                                            .line_height(px(18.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(0xf2f3f5)),
                                        link1,
                                    )
                                    .child(line1),
                                )
                                .children(line2.map(|l| {
                                    underline(
                                        div()
                                            .truncate()
                                            .text_size(px(13.))
                                            .line_height(px(17.))
                                            .text_color(c(0xdbdee1)),
                                        link2,
                                    )
                                    .child(l)
                                }))
                                .children(line3.map(|l| {
                                    div()
                                        .truncate()
                                        .text_size(px(13.))
                                        .line_height(px(17.))
                                        .text_color(c(0xb5bac1))
                                        .child(l)
                                }))
                                .when(bar, |d| {
                                    d.child(
                                        div()
                                            .mt(px(6.))
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(time(position))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .h(px(4.))
                                                    .rounded_full()
                                                    .overflow_hidden()
                                                    .bg(gpui::white().opacity(0.15))
                                                    .child(
                                                        div()
                                                            .h_full()
                                                            .w(relative(pct))
                                                            .rounded_full()
                                                            .bg(c(0xdbdee1)),
                                                    ),
                                            )
                                            .child(time(duration)),
                                    )
                                }),
                        ),
                )
            })
            .when(!hide && !buttons.is_empty(), |d| {
                d.child(div().mt(px(10.)).flex().flex_col().gap(px(6.)).children(
                    buttons.iter().map(|k| {
                        div()
                            .rounded(px(3.))
                            .bg(c(0x4e5058))
                            .px_3()
                            .py(px(6.))
                            .text_center()
                            .text_size(px(13.))
                            .line_height(px(16.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::white())
                            .child(button_label(k))
                    }),
                ))
            })
            .into_any_element()
    }

    /// The member list's line under your name: the one place the status setting shows.
    fn status_row(&self, track: &Track, cx: &App) -> AnyElement {
        let c = |hex: u32| -> Hsla { rgb(hex).into() };
        let app = Some(self.rpc_str("app_name"))
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Limusic".into());
        let line1 = card_text(&self.rpc_str("line1"), track).or_else(|| track.title.clone());
        let status = if self.rpc_on("hide_details") {
            app
        } else {
            match self.rpc_str("status_line").as_str() {
                "line1" => line1.unwrap_or(app),
                "line2" => card_text(&self.rpc_str("line2"), track).unwrap_or(app),
                _ => app,
            }
        };
        let _ = cx;
        div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .rounded(theme::radius_lg())
            .bg(c(0x2b2d31))
            .border_1()
            .border_color(gpui::black().opacity(0.4))
            .px_2()
            .py(px(6.))
            .child(div().size_8().flex_none().rounded_full().bg(linear_gradient(
                135.,
                linear_color_stop(c(0x5865f2), 0.),
                linear_color_stop(c(0xeb459e), 1.),
            )))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(15.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(0xdbdee1))
                            .child(t("settings.discord.preview_you")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(c(0xb5bac1))
                            .child(
                                widgets::icon("MusicNote01Icon")
                                    .size(px(11.))
                                    .flex_none()
                                    .text_color(c(0xb5bac1)),
                            )
                            .child(div().truncate().child(status)),
                    ),
            )
            .into_any_element()
    }
}
