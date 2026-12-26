//! Device link (`DevicePicker.svelte`, `DevicesSettings.svelte`, `LinkSharePrompt.svelte`): every
//! computer and phone on one link shows and controls what the one playing plays, and the music
//! moves to whichever is picked. The link, the pairing and the sync are the engine's
//! (`limusic_core::devicelink`); this draws its `link-state` and calls it.
//!
//! Better than the web's: several computers share a link, since a computer can enter a code as
//! well as show one; the devices are a button in the player bar and a page of their own instead of
//! a Settings tab alone; the button is there before anything is linked, so the feature can be found; an
//! offline device says when it was last seen; the page reads as one list of devices with the
//! playing one lit and its song under it, and adding a device offers both ways side by side.

use std::sync::Arc;
use std::time::Duration;

use gpui::Anchor;
use gpui::{
    div, prelude::*, px, AnyElement, App, Context, Div, ElementId, Entity, FontWeight, Global,
    Hsla, Subscription, Window,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::popover::Popover;
use gpui_component::spinner::Spinner;
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _};
use innertube::SongItem;
use limusic_core::state::AppState;
use serde_json::Value;

use super::motion;
use super::nav;
use super::stats::Dates;
use super::tracks::Hi;
use super::widgets::{self, button, ghost, icon, icon_button};
use crate::i18n::{t, tf};
use crate::theme;

/// A pairing code lives this long on the server (sync-server's `PAIR_TTL`).
const CODE_SECS: i64 = 120;

/// The link as the engine last described it (`LinkSession::snapshot`, the `link-state` event).
pub struct Link {
    snap: Value,
    /// The player bar's picker is open.
    open: bool,
    /// The device the share question is up for, so a repeat of the same state asks once.
    asking: Option<String>,
}

impl Link {
    fn status(&self) -> &str {
        self.snap["status"].as_str().unwrap_or("off")
    }
    pub fn linked(&self) -> bool {
        self.status() != "off"
    }
    /// The windows show and control another device's playback.
    pub fn remote(&self) -> bool {
        self.snap["remote"].as_bool() == Some(true)
    }
    /// Whether this computer matches the other devices' look.
    pub fn matches_look(&self) -> bool {
        self.snap["matchTheme"].as_bool() == Some(true)
    }

    fn devices(&self) -> &[Value] {
        self.snap["devices"].as_array().map_or(&[], Vec::as_slice)
    }
    /// The device that plays, or played last, when it is another one.
    fn player_id(&self) -> &str {
        self.snap["player"]["id"].as_str().unwrap_or_default()
    }
    fn player_name(&self) -> &str {
        self.snap["player"]["name"].as_str().unwrap_or_default()
    }
    fn playing(&self) -> bool {
        self.snap["isPlaying"].as_bool() == Some(true)
    }
    fn self_name(&self) -> &str {
        self.snap["selfName"].as_str().unwrap_or_default()
    }
    fn pairing(&self) -> Option<(&str, i64)> {
        let p = &self.snap["pairing"];
        Some((p["code"].as_str()?, p["expiresAt"].as_i64()?))
    }
    /// Why linking stopped, as a message key.
    fn failed(&self) -> Option<&'static str> {
        match self.status() {
            "unsupported" => Some("settings.devices.unsupported"),
            "unreachable" => Some("settings.devices.unreachable"),
            _ => None,
        }
    }
    fn claiming(&self) -> bool {
        self.snap["claiming"].as_bool() == Some(true)
    }
    fn claim_failed(&self) -> Option<&'static str> {
        Some(match self.snap["claimFailed"].as_str()? {
            "code_invalid" => "settings.devices.code_invalid",
            "same_link" => "settings.devices.same_link",
            "unsupported" => "settings.devices.unsupported",
            _ => "settings.devices.unreachable",
        })
    }
    fn online(&self) -> usize {
        self.devices().iter().filter(|d| d["online"].as_bool() == Some(true)).count()
    }
}

struct LinkModel(Entity<Link>);
impl Global for LinkModel {}

/// Read where the engine is: a link reconnects on its own at startup. After the `Ui` global.
pub fn init(cx: &mut App) {
    let snap = nav::state(cx).link.snapshot();
    let link = cx.new(|_| Link { snap, open: false, asking: None });
    cx.set_global(LinkModel(link));
}

pub fn model(cx: &App) -> Entity<Link> {
    cx.global::<LinkModel>().0.clone()
}

/// `link-state`, and the share question when a device asks it for the first time.
pub fn on_event(name: &str, v: &Value, cx: &mut App) {
    if name != "link-state" {
        return;
    }
    let link = model(cx);
    let asked = v["prompt"]["id"].as_str().map(str::to_owned);
    let ask = link.update(cx, |l, cx| {
        if l.snap != *v {
            l.snap = v.clone();
            cx.notify();
        }
        let new = asked.is_some() && l.asking != asked;
        l.asking = asked.clone();
        new
    });
    if let (true, Some(id)) = (ask, asked) {
        let name = v["prompt"]["name"].as_str().unwrap_or_default().to_owned();
        cx.defer(move |cx| ask_share(id, name, cx));
    }
}

/// "Share with <device>?" (`LinkSharePrompt.svelte`), over the main window. Only its two buttons
/// close it: a close any other way would leave the engine asking again.
fn ask_share(id: String, name: String, cx: &mut App) {
    let Some(w) = cx.try_global::<super::Main>().and_then(|m| m.window) else {
        // In the tray or the mini player: asked again when a main window is back (`reask`).
        model(cx).update(cx, |l, _| l.asking = None);
        return;
    };
    // Untyped: a typed handle's update holds the kit root, which the dialog reads.
    let _ = gpui::AnyWindowHandle::from(w).update(cx, |_, window, cx| {
        window.open_dialog(cx, move |dialog, window, cx| {
            let muted = cx.theme().muted_foreground;
            let (yes, no) = (id.clone(), id.clone());
            widgets::dialog(dialog, window, cx)
                .w(px(440.))
                .overlay_closable(false)
                .keyboard(false)
                .close_button(false)
                .title(tf("settings.devices.share_title", &[("name", &name)]))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(
                            div()
                                .text_sm()
                                .text_color(muted)
                                .child(tf("settings.devices.share_message", &[("name", &name)])),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .gap_2()
                                .child(
                                    button("share-no")
                                        .outline()
                                        .label(t("settings.devices.share_not_now"))
                                        .h(px(36.))
                                        .px_3()
                                        .on_click(move |_, window, cx| {
                                            nav::state(cx).link.sync_set_sharing(&no, false);
                                            window.close_dialog(cx);
                                        }),
                                )
                                .child(
                                    button("share-yes")
                                        .primary()
                                        .label(t("settings.devices.share_yes"))
                                        .h(px(36.))
                                        .px_3()
                                        .on_click(move |_, window, cx| {
                                            nav::state(cx).link.sync_set_sharing(&yes, true);
                                            window.close_dialog(cx);
                                        }),
                                ),
                        ),
                )
        });
    });
}

/// The share question that could not be shown when it came, once a main window is open.
pub fn reask(cx: &mut App) {
    let link = model(cx);
    let l = link.read(cx);
    let Some(id) = l.snap["prompt"]["id"].as_str().map(str::to_owned) else { return };
    if l.asking.is_some() {
        return;
    }
    let name = l.snap["prompt"]["name"].as_str().unwrap_or_default().to_owned();
    link.update(cx, |l, _| l.asking = Some(id.clone()));
    cx.defer(move |cx| ask_share(id, name, cx));
}

/// Move the music to `id`, or here when it is empty (`link_play_on`).
fn play_on(id: String, cx: &App) {
    nav::run(cx, move |st| Box::pin(async move { st.link_play_on(id).await }));
}

fn close(cx: &mut App) {
    model(cx).update(cx, |l, cx| {
        l.open = false;
        cx.notify();
    });
}

fn open_page(cx: &mut App) {
    close(cx);
    super::open_devices(cx);
}

// --- the player bar's button and picker --------------------------------------------------------

/// The bar's devices button (`DevicePicker.svelte`), there before anything is linked so the
/// feature can be found. While the bar shows another device it is a pill naming that device: the
/// only sign that the controls around it are not this computer's.
pub fn bar_button(cx: &App) -> impl IntoElement {
    let l = model(cx).read(cx);
    let theme = cx.theme();
    let (muted, primary) = (theme.muted_foreground, theme.primary);
    let trigger: Button = if l.remote() {
        let name = l.player_name().to_owned();
        let label = tf(
            if l.playing() { "player.link_playing_on" } else { "player.link_paused_on" },
            &[("name", &name)],
        );
        button("devices")
            .custom(ghost(primary, cx))
            .bg(primary.opacity(0.15))
            .h(px(32.))
            .px_3()
            .tooltip(label)
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(
                        icon("MonitorSmartphoneIcon").size(px(16.)).flex_none().text_color(primary),
                    )
                    .child(div().max_w(px(136.)).truncate().child(name)),
            )
    } else {
        // A live link shows as a dot, as Listen Together's titlebar button does.
        let live = l.online() > 0;
        button("devices")
            .custom(ghost(muted, cx))
            .size(px(32.))
            .p_0()
            .tooltip(t("player.devices_output"))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(icon("ComputerPhoneSyncIcon").size(px(18.)).text_color(muted))
                    .when(live, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(-2.))
                                .right(px(-2.))
                                .size(px(6.))
                                .rounded_full()
                                .bg(primary),
                        )
                    }),
            )
    };
    Popover::new("devices-picker")
        .anchor(Anchor::BottomCenter)
        .offset(px(10.))
        .open(l.open)
        .on_open_change(|open, _, cx| {
            let open = *open;
            model(cx).update(cx, |l, cx| {
                l.open = open;
                cx.notify();
            });
            // This computer's outputs, as they are now.
            if open {
                super::output::refresh(cx);
            }
        })
        .trigger(trigger)
        .w(px(320.))
        .p_0()
        .rounded(theme::radius_xl())
        .content(|_, window, cx| picker(window, cx))
}

/// The picker: this computer with its outputs (`output.rs`), and every linked device, each a row
/// that moves the music there.
fn picker(_: &mut Window, cx: &mut App) -> AnyElement {
    let link = model(cx);
    let l = link.read(cx);
    let theme = cx.theme();
    let (muted, border) = (theme.muted_foreground, theme.border);
    let pb = cx.global::<nav::Ui>().playback.read(cx);
    let here = !l.remote();
    let here_status = if here && pb.now.is_some() {
        t(if pb.playing { "player.devices_playing_here" } else { "player.devices_paused" })
    } else {
        t("player.devices_this_computer_hint")
    };
    let dates = dates(cx);
    let now = now_ms();
    let mut rows: Vec<AnyElement> = vec![pick_row(
        "pick-here".into(),
        "ComputerIcon",
        tf("settings.devices.this_computer_named", &[("name", l.self_name())]),
        here_status,
        here,
        true,
        move |cx| {
            if !here {
                play_on(String::new(), cx);
            }
        },
        cx,
    )];
    // An output picked while another device plays brings the music here to it.
    rows.extend(super::output::rows(
        move |cx| {
            close(cx);
            if !here {
                play_on(String::new(), cx);
            }
        },
        cx,
    ));
    for d in l.devices() {
        let id = d["id"].as_str().unwrap_or_default().to_owned();
        let active = !here && l.player_id() == id;
        let online = d["online"].as_bool() == Some(true);
        let status = status_line(d, l, now, &dates);
        let target = id.clone();
        rows.push(pick_row(
            ElementId::Name(format!("pick-{id}").into()),
            "MonitorSmartphoneIcon",
            d["name"].as_str().unwrap_or_default().to_owned(),
            status,
            active,
            online,
            move |cx| {
                if !active {
                    play_on(target.clone(), cx);
                }
            },
            cx,
        ));
    }
    let linked = !l.devices().is_empty();
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .px_4()
                .pt(px(14.))
                .pb_3()
                .border_b_1()
                .border_color(border)
                .flex()
                .items_start()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .font_family(theme::heading())
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("player.devices_title")),
                        )
                        .child(div().mt_0p5().text_xs().text_color(muted).child(t(if linked {
                            "player.devices_hint"
                        } else {
                            "player.devices_unlinked"
                        }))),
                )
                .child(
                    icon_button(
                        "devices-manage",
                        "Settings02Icon",
                        16.,
                        t("player.devices_manage"),
                        muted,
                        cx,
                        |_, _, cx| open_page(cx),
                    )
                    .flex_none(),
                ),
        )
        .child(div().p(px(6.)).flex().flex_col().gap_0p5().children(rows))
        .child(div().border_t_1().border_color(border).p(px(6.)).child(pick_row(
            "pick-add".into(),
            "PlusSignIcon",
            t("player.devices_link"),
            t("player.devices_link_hint"),
            false,
            true,
            |cx| open_page(cx),
            cx,
        )))
        .into_any_element()
}

/// One row of the picker: a device, lit where the music plays, greyed out while offline.
#[allow(clippy::too_many_arguments)]
fn pick_row(
    id: ElementId,
    glyph: &'static str,
    name: String,
    status: String,
    active: bool,
    enabled: bool,
    on: impl Fn(&mut App) + 'static,
    _: &App,
) -> AnyElement {
    let key = id.clone();
    motion::hovered(id, move |h, _, cx| {
        let theme = cx.theme();
        let (fg, muted, primary) = (theme.foreground, theme.muted_foreground, theme.primary);
        let t_h = if enabled { h.t } else { 0. };
        let bg = if active { primary.opacity(0.1) } else { theme.accent.opacity(t_h) };
        let el = div()
            .id(key.clone())
            .w_full()
            .px(px(10.))
            .py_2()
            .flex()
            .items_center()
            .gap_3()
            .rounded(theme::radius_lg())
            .bg(bg)
            .when(!enabled, |d| d.opacity(0.5))
            .when(enabled, |d| {
                d.cursor_pointer().on_click(move |_, _, cx| {
                    close(cx);
                    on(cx)
                })
            })
            .child(
                div()
                    .size_8()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::radius_md())
                    .bg(if active { primary.opacity(0.15) } else { theme.muted })
                    .child(icon(glyph).size(px(16.)).text_color(if active {
                        primary
                    } else {
                        muted
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if active { primary } else { fg })
                            .child(name.clone()),
                    )
                    .child(div().truncate().text_xs().text_color(muted).child(status.clone())),
            )
            .when(active, |d| {
                d.child(icon("VolumeHighIcon").size(px(16.)).flex_none().text_color(primary))
            });
        h.track(el).into_any_element()
    })
    .into_any_element()
}

// --- the page ----------------------------------------------------------------------------------

/// Settings › Devices: every device on the link, and the two ways to add one.
pub(super) struct DevicesPage {
    state: Arc<AppState>,
    link: Entity<Link>,
    code: Entity<InputState>,
    /// The countdown's clock is running (only while a code is on screen).
    ticking: bool,
    /// "Show a code" was pressed and the code has not come back yet.
    waiting: bool,
    /// The engine was trading the typed code for a link, as last seen.
    claiming: bool,
    _subs: Vec<Subscription>,
}

impl DevicesPage {
    pub(super) fn new(state: Arc<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let link = model(cx);
        let code = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("settings.devices.code_placeholder"))
        });
        let subs = vec![
            cx.observe_in(&link, window, |this, link, window, cx| {
                let l = link.read(cx);
                let ended = l.snap["error"].is_string();
                if l.pairing().is_some() || l.failed().is_some() || !l.linked() || ended {
                    this.waiting = false;
                }
                // A code that worked has done its job.
                let (claiming, failed) = (l.claiming(), l.claim_failed().is_some());
                if std::mem::replace(&mut this.claiming, claiming) && !claiming && !failed {
                    this.code.update(cx, |i, cx| i.set_value("", window, cx));
                }
                this.tick(cx);
                cx.notify();
            }),
            cx.subscribe(&code, |this, _, ev: &InputEvent, cx| match ev {
                InputEvent::PressEnter { .. } => this.join(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            // The playing song under this computer's row.
            cx.observe(&cx.global::<nav::Ui>().playback.clone(), |_, _, cx| cx.notify()),
        ];
        let mut page = DevicesPage {
            state,
            link,
            code,
            ticking: false,
            waiting: false,
            claiming: false,
            _subs: subs,
        };
        page.tick(cx);
        page
    }

    /// Redraw once a second while a code counts down, and stop when it is gone.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.ticking || self.link.read(cx).pairing().is_none() {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let go = this
                .update(cx, |p, cx| {
                    let on = p.link.read(cx).pairing().is_some();
                    p.ticking = on;
                    cx.notify();
                    on
                })
                .unwrap_or(false);
            if !go {
                break;
            }
        })
        .detach();
    }

    /// Cancel on a code: a linked computer keeps its link, so nothing else says the wait is over.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.waiting = false;
        self.state.link.cancel_pairing();
        cx.notify();
    }

    fn join(&mut self, cx: &mut Context<Self>) {
        let code = self.code.read(cx).value().trim().to_owned();
        if code.is_empty() || self.link.read(cx).claiming() {
            return;
        }
        self.state.link.join_with_code(&code);
    }

    fn confirm_unlink(&self, id: String, name: String, window: &mut Window, cx: &mut App) {
        let st = self.state.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            let (st, id) = (st.clone(), id.clone());
            let muted = cx.theme().muted_foreground;
            widgets::dialog(dialog, window, cx)
                .w(px(420.))
                .title(tf("settings.devices.unlink_title", &[("name", &name)]))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(
                            div()
                                .text_sm()
                                .text_color(muted)
                                .child(t("settings.devices.unlink_any")),
                        )
                        .child(widgets::dialog_footer(
                            t("settings.devices.unlink"),
                            false,
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                st.link.unlink(&id);
                            },
                        )),
                )
        });
    }

    fn confirm_leave(&self, window: &mut Window, cx: &mut App) {
        let st = self.state.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            let st = st.clone();
            let muted = cx.theme().muted_foreground;
            widgets::dialog(dialog, window, cx)
                .w(px(420.))
                .title(t("settings.devices.leave_title"))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(
                            div()
                                .text_sm()
                                .text_color(muted)
                                .child(t("settings.devices.leave_desc")),
                        )
                        .child(widgets::dialog_footer(
                            t("settings.devices.leave"),
                            false,
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                st.link.forget();
                            },
                        )),
                )
        });
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn dates(cx: &App) -> Dates {
    Dates::new(crate::i18n::current(nav::state(cx).db.get_setting("locale").as_deref()))
}

/// When an offline device was last online, as a phrase.
fn seen(at: i64, now: i64, dates: &Dates) -> String {
    let secs = (now - at).max(0) / 1000;
    let n = |d: i64| (secs / d).to_string();
    match secs {
        0..60 => t("settings.devices.seen_now"),
        60..3_600 => tf("settings.devices.seen_minutes", &[("count", &n(60))]),
        3_600..86_400 => tf("settings.devices.seen_hours", &[("count", &n(3_600))]),
        86_400..604_800 => tf("settings.devices.seen_days", &[("count", &n(86_400))]),
        _ => chrono::DateTime::from_timestamp(at / 1000, 0)
            .map(|d| {
                let day = dates.medium(d.with_timezone(&chrono::Local).date_naive());
                tf("settings.devices.seen_on", &[("date", &day)])
            })
            .unwrap_or_else(|| t("settings.devices.offline")),
    }
}

/// What a linked device is doing, in a few words.
fn status_line(d: &Value, l: &Link, now: i64, dates: &Dates) -> String {
    if d["online"].as_bool() != Some(true) {
        return d["lastSeen"]
            .as_i64()
            .map_or_else(|| t("settings.devices.offline"), |at| seen(at, now, dates));
    }
    if l.player_id() == d["id"].as_str().unwrap_or_default() && l.snap["track"].is_object() {
        return t(if l.playing() { "settings.devices.playing" } else { "settings.devices.paused" });
    }
    t("settings.devices.online")
}

/// The room's track as a song, for its cover and its line.
fn track_song(v: &Value) -> Option<SongItem> {
    Some(SongItem {
        video_id: v["id"].as_str()?.to_owned(),
        title: v["title"].as_str().unwrap_or_default().to_owned(),
        artists: v["artist"].as_str().unwrap_or_default().to_owned(),
        thumbnail: v["thumbnail"].as_str().map(str::to_owned),
        ..Default::default()
    })
}

fn heading(text: String, cx: &App) -> Div {
    div()
        .px_1()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(text.to_uppercase())
}

fn card(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .w_full()
        .overflow_hidden()
        .rounded(theme::radius_xl())
        .border_1()
        .border_color(theme.border)
        .bg(theme::extra(cx).card)
}

/// A device's round mark, filled where the music plays.
fn mark(glyph: &'static str, lit: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .size_10()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(if lit { theme.primary } else { theme.muted })
        .child(icon(glyph).size(px(20.)).text_color(if lit {
            theme.primary_foreground
        } else {
            theme.muted_foreground
        }))
}

/// The song a device plays, under its row.
fn song_strip(song: &SongItem, line: String, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .mt_3()
        .ml(px(52.))
        .p_2()
        .flex()
        .items_center()
        .gap_3()
        .rounded(theme::radius_lg())
        .bg(theme.muted.opacity(0.5))
        .child(widgets::cover(song, 40., theme::radius_md(), 80, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(song.title.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("{} · {line}", song.artists)),
                ),
        )
}

/// A device's name and how it is, with its dot.
fn name_block(name: String, status: String, dot: Option<Hsla>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .flex_1()
        .min_w_0()
        .child(div().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(name))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .text_xs()
                .text_color(muted)
                .children(dot.map(|c| div().size(px(6.)).flex_none().rounded_full().bg(c)))
                .child(div().min_w_0().truncate().child(status)),
        )
}

impl DevicesPage {
    fn this_row(&self, l: &Link, cx: &Context<Self>) -> Div {
        let pb = cx.global::<nav::Ui>().playback.read(cx);
        let remote = l.remote();
        let status = if remote {
            tf("settings.devices.remote_for", &[("name", l.player_name())])
        } else if pb.now.is_some() {
            t(if pb.playing { "settings.devices.playing_here" } else { "settings.devices.paused" })
        } else {
            t("settings.devices.ready")
        };
        let lit = !remote && pb.now.is_some() && pb.playing;
        let strip = (!remote).then(|| pb.now.clone()).flatten().map(|song| {
            let line =
                t(if pb.playing { "settings.devices.playing" } else { "settings.devices.paused" });
            song_strip(&song, line, cx)
        });
        div()
            .p_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(mark("ComputerIcon", lit, cx))
                    .child(name_block(
                        tf("settings.devices.this_computer_named", &[("name", l.self_name())]),
                        status,
                        None,
                        cx,
                    ))
                    .when(remote, |d| {
                        d.child(
                            button("dev-play-here")
                                .primary()
                                .px_3()
                                .flex_none()
                                .label(t("settings.devices.play_here"))
                                .on_click(|_, _, cx| play_on(String::new(), cx)),
                        )
                    }),
            )
            .children(strip)
    }

    fn device_row(&self, d: &Value, l: &Link, now: i64, dates: &Dates, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        let id = d["id"].as_str().unwrap_or_default().to_owned();
        let name = d["name"].as_str().unwrap_or_default().to_owned();
        let online = d["online"].as_bool() == Some(true);
        let is_player = l.player_id() == id;
        let showing = l.remote() && is_player;
        let lit = is_player && l.playing() && online;
        let share = d["share"].as_bool() == Some(true);
        let off_there = share && d["theyShare"].as_bool() == Some(false);
        let dot = if online { primary } else { muted.opacity(0.4) };
        let strip = is_player.then(|| track_song(&l.snap["track"])).flatten().map(|song| {
            let line =
                t(if l.playing() { "settings.devices.playing" } else { "settings.devices.paused" });
            song_strip(&song, line, cx)
        });
        let (unlink_id, unlink_name, target, share_id) =
            (id.clone(), name.clone(), id.clone(), id.clone());
        let page = cx.entity().downgrade();
        let more = button(ElementId::Name(format!("dev-more-{id}").into()))
            .custom(ghost(muted, cx))
            .icon(Icon::new(Hi("MoreHorizontalIcon")))
            .with_size(px(16. / 0.75))
            .size(px(32.))
            .flex_none()
            .tooltip(t("settings.devices.more"))
            .on_click(|_, _, cx| cx.stop_propagation())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu: PopupMenu, _, _| {
                let (page, id, name) = (page.clone(), unlink_id.clone(), unlink_name.clone());
                menu.item(
                    PopupMenuItem::new(t("settings.devices.unlink"))
                        .icon(Icon::new(Hi("Unlink04Icon")))
                        .on_click(move |_, window, cx| {
                            let (id, name) = (id.clone(), name.clone());
                            let _ = page.update(cx, |p, cx| p.confirm_unlink(id, name, window, cx));
                        }),
                )
            });
        div()
            .p_4()
            .border_t_1()
            .border_color(theme.border)
            .when(!online, |d| d.opacity(0.75))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(mark("MonitorSmartphoneIcon", lit, cx))
                    .child(name_block(name.clone(), status_line(d, l, now, dates), Some(dot), cx))
                    .when(online && !showing, |d| {
                        d.child(
                            button(ElementId::Name(format!("dev-play-{id}").into()))
                                .secondary()
                                .px_3()
                                .flex_none()
                                .label(t("settings.devices.play_there"))
                                .on_click(move |_, _, cx| play_on(target.clone(), cx)),
                        )
                    })
                    .child(more),
            )
            .children(strip)
            .child(
                div()
                    .mt_3()
                    .ml(px(52.))
                    .flex()
                    .items_start()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().child(t("settings.devices.share")))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t("settings.devices.share_hint")),
                            )
                            .when(off_there, |d| {
                                d.child(
                                    div().mt_1().text_xs().font_weight(FontWeight::MEDIUM).child(
                                        tf("settings.devices.share_off_there", &[("name", &name)]),
                                    ),
                                )
                            }),
                    )
                    .child(
                        Switch::new(ElementId::Name(format!("dev-share-{id}").into()))
                            .checked(share)
                            .flex_none()
                            .on_click(move |&on, _, cx| {
                                nav::state(cx).link.sync_set_sharing(&share_id, on)
                            }),
                    ),
            )
    }

    /// Show a code, or enter one: side by side, stacked when narrow.
    fn add(&self, l: &Link, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border, fg) = (theme.muted_foreground, theme.border, theme.foreground);
        let mono = theme.mono_font_family.clone();
        let now = now_ms();
        // Show a code.
        let pairing = l.pairing();
        let left = pairing.map(|(_, until)| ((until - now) / 1000).clamp(0, CODE_SECS));
        let expired = left == Some(0);
        let custom = l.snap["server"].as_str().unwrap_or_default().to_owned();
        let show = {
            let mut col = div()
                .flex()
                .flex_col()
                .gap_3()
                .p_5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            icon("ComputerPhoneSyncIcon").size(px(18.)).flex_none().text_color(fg),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("settings.devices.show_code")),
                        ),
                )
                .child(
                    div().text_sm().text_color(muted).child(t("settings.devices.show_code_hint")),
                );
            match pairing {
                Some((code, _)) => {
                    let tiles = code.chars().map(|c| {
                        div()
                            .w(px(40.))
                            .h(px(52.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme::radius_lg())
                            .border_1()
                            .border_color(border)
                            .bg(theme.muted.opacity(0.4))
                            .font_family(mono.clone())
                            .text_2xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(c.to_string())
                    });
                    let left = left.unwrap_or(0);
                    let share = left as f32 / CODE_SECS as f32;
                    col = col
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(6.))
                                .when(expired, |d| d.opacity(0.4))
                                .children(tiles),
                        )
                        .child(if expired {
                            div().text_xs().text_color(muted).child(t("settings.devices.expired"))
                        } else {
                            let clock = format!("{}:{:02}", left / 60, left % 60);
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .w_full()
                                        .max_w(px(276.))
                                        .h(px(3.))
                                        .rounded_full()
                                        .bg(theme.muted)
                                        .child(
                                            div()
                                                .h_full()
                                                .w(gpui::relative(share))
                                                .rounded_full()
                                                .bg(theme.primary),
                                        ),
                                )
                                .child(
                                    div().text_xs().text_color(muted).child(tf(
                                        "settings.devices.expires_in",
                                        &[("time", &clock)],
                                    )),
                                )
                        })
                        .when(!custom.is_empty() && !expired, |d| {
                            let invite = limusic_core::listentogether::invite::make(&custom, code);
                            d.child(div().text_xs().text_color(muted).child(tf(
                                "settings.devices.custom_server",
                                &[("invite", &invite)],
                            )))
                        })
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .when(expired, |d| {
                                    d.child(
                                        button("dev-new-code")
                                            .primary()
                                            .px_3()
                                            .label(t("settings.devices.new_code"))
                                            .on_click(|_, _, cx| {
                                                nav::state(cx).link.start_pairing()
                                            }),
                                    )
                                })
                                .child(
                                    button("dev-cancel-code")
                                        .ghost()
                                        .px_3()
                                        .label(t("common.cancel"))
                                        .on_click(cx.listener(|p, _, _, cx| p.cancel(cx))),
                                ),
                        );
                }
                None if self.waiting => {
                    // The code is on its way: the button says so until it lands.
                    col = col.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                button("dev-show-code")
                                    .primary()
                                    .px_3()
                                    .disabled(true)
                                    .cursor_default()
                                    .child(Spinner::new().with_size(px(14.)))
                                    .label(t("settings.devices.connecting")),
                            )
                            .child(
                                button("dev-cancel-wait")
                                    .ghost()
                                    .px_3()
                                    .label(t("common.cancel"))
                                    .on_click(cx.listener(|p, _, _, cx| p.cancel(cx))),
                            ),
                    );
                }
                None => {
                    let page = cx.entity().downgrade();
                    col = col.child(
                        div().child(
                            button("dev-show-code")
                                .primary()
                                .px_3()
                                .label(t(if l.failed().is_some() {
                                    "settings.devices.try_again"
                                } else {
                                    "settings.devices.show_code"
                                }))
                                .on_click(move |_, _, cx| {
                                    let _ = page.update(cx, |p, cx| {
                                        p.waiting = true;
                                        p.state.link.start_pairing();
                                        cx.notify();
                                    });
                                }),
                        ),
                    );
                }
            }
            col
        };
        // Enter a code.
        let claiming = l.claiming();
        let typed = !self.code.read(cx).value().trim().is_empty();
        let page = cx.entity().downgrade();
        let enter = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon("KeyboardIcon").size(px(18.)).flex_none().text_color(fg))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("settings.devices.enter_code")),
                    ),
            )
            .child(div().text_sm().text_color(muted).child(t(if !l.devices().is_empty() {
                "settings.devices.enter_code_hint_linked"
            } else {
                "settings.devices.enter_code_hint"
            })))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().max_w(px(220.)).child(
                            Input::new(&self.code)
                                .rounded(theme::radius_4xl())
                                .font_family(mono)
                                .disabled(claiming),
                        ),
                    )
                    .child(
                        button("dev-join")
                            .primary()
                            .px_3()
                            .flex_none()
                            .disabled(!typed || claiming)
                            .when(!typed || claiming, |b| b.cursor_default())
                            .when(claiming, |b| b.child(Spinner::new().with_size(px(14.))))
                            .label(t(if claiming {
                                "settings.devices.joining"
                            } else {
                                "settings.devices.join"
                            }))
                            .on_click(move |_, _, cx| {
                                let _ = page.update(cx, |p, cx| p.join(cx));
                            }),
                    ),
            )
            .children(
                l.claim_failed().map(|key| div().text_xs().text_color(theme.danger).child(t(key))),
            );
        card(cx).child(show).child(div().border_t_1().border_color(border).child(enter))
    }
}

impl Render for DevicesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let link = self.link.clone();
        let l = link.read(cx);
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let now = now_ms();
        let dates = dates(cx);
        // Another device on the link: a first pairing has none yet.
        let has = !l.devices().is_empty();
        let header = div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .font_family(theme::heading())
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("settings.devices.title")),
            )
            .child(div().text_sm().text_color(muted).child(t("settings.devices.subtitle")));
        let mut col = div().w_full().flex().flex_col().gap_6().child(header);
        // The link's trouble, whether or not a device is on it yet.
        let note = l
            .failed()
            .map(|k| (t(k), theme.danger))
            .or_else(|| l.snap["error"].as_str().map(|e| (e.to_owned(), theme.danger)))
            .or_else(|| {
                (l.status() == "connecting" && has)
                    .then(|| (t("settings.devices.connecting"), muted))
            })
            .map(|(text, c)| div().px_1().text_xs().text_color(c).child(text));
        if has {
            let mut list = card(cx).child(self.this_row(l, cx));
            for d in l.devices() {
                list = list.child(self.device_row(d, l, now, &dates, cx));
            }
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(heading(t("settings.devices.your_devices"), cx))
                    .child(list)
                    .children(note),
            );
        } else {
            col = col.children(note).child(
                card(cx)
                    .p_5()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(mark("ComputerPhoneSyncIcon", true, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(muted)
                            .child(t("settings.devices.intro_any")),
                    ),
            );
        }
        col = col.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(heading(t("settings.devices.add_device"), cx))
                .child(self.add(l, cx)),
        );
        if has {
            let page = cx.entity().downgrade();
            col = col.child(
                div().child(
                    button("dev-leave")
                        .ghost()
                        .px_3()
                        .icon(Icon::new(Hi("Logout03Icon")))
                        .label(t("settings.devices.leave"))
                        .text_color(theme.danger)
                        .on_click(move |_, window, cx| {
                            let _ = page.update(cx, |p, cx| p.confirm_leave(window, cx));
                        }),
                ),
            );
        }
        // Settings' own pane scrolls it.
        col
    }
}
