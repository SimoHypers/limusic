//! The window's titlebar (`Titlebar.svelte`), past the web's (D77). The browser's group at the
//! left; in the middle a search field that opens the Ctrl+K palette, which is also the way in by
//! link; at the right what is live (Discord and Last.fm, each only once it is switched on), the
//! views (Listen Together, theater, mini player), then the account beside the window's buttons.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use gpui::{
    div, img, prelude::*, px, Anchor, AnyElement, App, Context, FontWeight, Global, Hsla,
    ImageSource, Keystroke, MouseButton, Window,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::kbd::Kbd;
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme as _, TitleBar};
use limusic_core::state::AppState;
use serde_json::Value;

use super::settings::Tab;
use super::widgets::{button, ghost, icon};
use super::{account, close_main, mini, motion, nav, palette, theater, toast, together, Shell};
use crate::i18n::{t, tf};
use crate::theme;

/// What the status buttons show. App-wide, so Settings and the engine's events can change it; the
/// shell observes it.
pub(super) struct Status {
    /// The `discord_rpc` setting.
    discord_on: bool,
    /// Discord's socket is open: the app runs and shows the card.
    discord_live: bool,
    /// The Last.fm account scrobbled to, when one is connected.
    lastfm: Option<String>,
    /// The status menu open, by its id.
    open: Option<&'static str>,
}

impl Global for Status {}

const DISCORD: &str = "title-discord";
const LASTFM: &str = "title-lastfm";

/// Read the switches once, then follow Discord: the presence thread opens its socket when the
/// Discord app starts and drops it when it quits, and tells nobody, so this looks every few
/// seconds. Only a changed answer redraws.
pub(super) fn init(state: &Arc<AppState>, cx: &mut App) {
    cx.set_global(Status {
        discord_on: state.db.get_setting("discord_rpc").as_deref() == Some("true"),
        discord_live: state.discord_connected(),
        lastfm: lastfm_user(&limusic_core::lastfm::status(state)),
        open: None,
    });
    let st = state.clone();
    cx.spawn(async move |cx| loop {
        cx.background_executor().timer(Duration::from_secs(3)).await;
        let live = st.discord_connected();
        cx.update(|cx| {
            if cx.global::<Status>().discord_live != live {
                cx.update_global::<Status, _>(|s, _| s.discord_live = live);
            }
        });
    })
    .detach();
}

fn lastfm_user(v: &Value) -> Option<String> {
    (v["connected"].as_bool() == Some(true))
        .then(|| v["username"].as_str().unwrap_or_default().to_owned())
}

/// Last.fm connected or let go, from Settings or this menu (`lastfm-state`).
pub(super) fn on_event(name: &str, v: &Value, cx: &mut App) {
    if name != "lastfm-state" {
        return;
    }
    let user = lastfm_user(v);
    if cx.global::<Status>().lastfm != user {
        cx.update_global::<Status, _>(|s, _| s.lastfm = user);
    }
}

/// The Discord switch flipped, in Settings or here.
pub(in crate::ui) fn discord_switched(on: bool, cx: &mut App) {
    let live = nav::state(cx).discord_connected();
    cx.update_global::<Status, _>(|s, _| {
        s.discord_on = on;
        s.discord_live = live;
    });
}

fn set_open(id: Option<&'static str>, cx: &mut App) {
    if cx.global::<Status>().open != id {
        cx.update_global::<Status, _>(|s, _| s.open = id);
    }
}

/// A plain button in the bar: an icon on the bar's height, the accent washing in on hover. The
/// browser's group draws stronger (`strong`); off, it fades to a quarter and takes no click.
fn plain(
    id: &'static str,
    glyph: &'static str,
    size: f32,
    label: String,
    strong: bool,
    on: bool,
    go: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    motion::hovered(id, move |h, _, cx| {
        let theme = cx.theme();
        let t = if on { h.t } else { 0. };
        let rest = if strong { theme.foreground.opacity(0.8) } else { theme.muted_foreground };
        let el = div()
            .id(id)
            .when(strong, |d| d.w_9())
            .when(!strong, |d| d.w_8())
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.accent.opacity(t))
            .when(!on, |d| d.opacity(0.25))
            .when(on, |d| d.cursor_pointer())
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
            })
            // The kit's bar starts a window move on a press anywhere in it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| {
                if on {
                    go(window, cx)
                }
            })
            .child(icon(glyph).size(px(size)).text_color(motion::mix(rest, theme.foreground, t)));
        h.track(el).into_any_element()
    })
}

/// The search field in the middle. It is not a field: it opens the palette, which searches from
/// any page and opens a pasted link, so the bar never holds a second copy of either.
fn search_field() -> impl IntoElement {
    motion::hovered("title-search", |h, _, cx| {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let keys = Keystroke::parse("secondary-k").ok().map(|k| Kbd::new(k).outline());
        let el = div()
            .id("title-search")
            .w_full()
            .max_w(px(440.))
            .h(px(26.))
            .pl_3()
            .pr_1()
            .flex()
            .items_center()
            .gap_2()
            .rounded_full()
            .border_1()
            .border_color(motion::mix(theme.border, fg.opacity(0.2), h.t))
            .bg(motion::mix(fg.opacity(0.03), fg.opacity(0.07), h.t))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, window, cx| palette::toggle(window, cx))
            .child(icon("Search01Icon").size(px(14.)).flex_none().text_color(muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(motion::mix(muted, fg, h.t * 0.5))
                    .child(t("dialogs.link.search_or_paste")),
            )
            .children(keys.map(|k| div().flex_none().child(k)));
        h.track(el).into_any_element()
    })
}

/// A status button: its service's mark, and a dot or a tick saying how it is.
fn status_button(
    id: &'static str,
    glyph: &'static str,
    badge: AnyElement,
    label: String,
    cx: &App,
) -> Button {
    button(id)
        .custom(ghost(cx.theme().foreground, cx))
        .h_full()
        .w_8()
        .p_0()
        .rounded(px(0.))
        .tooltip(label)
        .child(
            div()
                .relative()
                .flex_none()
                .child(icon(glyph).size(px(16.)).text_color(cx.theme().foreground))
                .child(badge),
        )
}

/// A dot over a button's top right corner, ringed in the bar's colour so it reads over the icon.
fn dot(colour: Hsla, cx: &App) -> AnyElement {
    div()
        .absolute()
        .top(px(-3.))
        .right(px(-3.))
        .size(px(8.))
        .rounded_full()
        .border_1()
        .border_color(cx.theme().title_bar)
        .bg(colour)
        .into_any_element()
}

/// A status button and the card it opens under it.
fn status_menu(
    id: &'static str,
    trigger: Button,
    content: fn(&mut Window, &mut App) -> AnyElement,
    cx: &App,
) -> impl IntoElement {
    Popover::new(id)
        .anchor(Anchor::TopRight)
        .open(cx.global::<Status>().open == Some(id))
        .on_open_change(move |open, _, cx| set_open(open.then_some(id), cx))
        .trigger(trigger)
        .w(px(264.))
        .p_3()
        .rounded(theme::radius_xl())
        .content(move |_, window, cx| content(window, cx))
}

/// The card's head: the service, and how it is in one line, after its dot.
fn head(glyph: &'static str, name: &'static str, line: String, live: Hsla, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .mb_3()
        .flex()
        .items_center()
        .gap_3()
        .child(
            div()
                .size_9()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.muted)
                .child(icon(glyph).size(px(18.)).text_color(theme.foreground)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(name))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(div().size(px(6.)).flex_none().rounded_full().bg(live))
                        .child(div().min_w_0().truncate().child(line)),
                ),
        )
        .into_any_element()
}

fn discord_line(live: bool) -> String {
    t(if live { "integrations.discord_live" } else { "integrations.discord_waiting" })
}

fn discord_colour(live: bool, cx: &App) -> Hsla {
    if live {
        cx.theme().green
    } else {
        cx.theme().warning
    }
}

fn discord_card(_: &mut Window, cx: &mut App) -> AnyElement {
    let live = cx.global::<Status>().discord_live;
    div()
        .flex()
        .flex_col()
        .child(head("DiscordIcon", "Discord", discord_line(live), discord_colour(live, cx), cx))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(account::action(
                    "title-discord-settings",
                    "Settings02Icon",
                    t("integrations.discord_settings"),
                    |window, cx| {
                        set_open(None, cx);
                        super::open_settings_at(Tab::Discord, window, cx);
                    },
                ))
                .child(account::action(
                    "title-discord-off",
                    "Logout01Icon",
                    t("integrations.discord_turn_off"),
                    |_, cx| {
                        set_open(None, cx);
                        let st = nav::state(cx);
                        st.db.set_setting("discord_rpc", "false");
                        st.set_discord_enabled(false);
                        discord_switched(false, cx);
                        toast::success(cx, t("integrations.discord_off"));
                    },
                )),
        )
        .into_any_element()
}

fn lastfm_card(_: &mut Window, cx: &mut App) -> AnyElement {
    let user = cx.global::<Status>().lastfm.clone().unwrap_or_default();
    let line = tf("integrations.lastfm_scrobbling_as", &[("user", &user)]);
    div()
        .flex()
        .flex_col()
        .child(head("LastFmIcon", "Last.fm", line, cx.theme().green, cx))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(account::action(
                    "title-lastfm-settings",
                    "Settings02Icon",
                    t("integrations.lastfm_settings"),
                    |window, cx| {
                        set_open(None, cx);
                        super::open_settings_at(Tab::Scrobbling, window, cx);
                    },
                ))
                // The engine says so (`lastfm-state`): the toast, and this button going.
                .child(account::action(
                    "title-lastfm-off",
                    "Logout01Icon",
                    t("integrations.disconnect"),
                    |_, cx| {
                        set_open(None, cx);
                        limusic_core::lastfm::disconnect(&nav::state(cx));
                    },
                )),
        )
        .into_any_element()
}

impl Shell {
    pub(super) fn titlebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        static ICON: LazyLock<Arc<gpui::Image>> = LazyLock::new(|| {
            Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                include_bytes!("../../../src-tauri/icons/64x64.png").to_vec(),
            ))
        });
        let nav = self.nav.read(cx);
        let (can_back, can_forward) = (nav.can_back(), nav.can_forward());
        // Below this the field would squeeze to nothing between the two sides: a search button
        // after the browser's group takes its place.
        let roomy = window.viewport_size().width >= px(760.);
        let status = cx.global::<Status>();
        let (discord, live, lastfm) =
            (status.discord_on, status.discord_live, status.lastfm.clone());
        let border = cx.theme().border;
        let rule = move || div().flex_none().w_px().h_4().mx_1().bg(border);

        let discord = discord.then(|| {
            let trigger = status_button(
                DISCORD,
                "DiscordIcon",
                dot(discord_colour(live, cx), cx),
                format!("Discord: {}", discord_line(live)),
                cx,
            );
            status_menu(DISCORD, trigger, discord_card, cx)
        });
        let lastfm = lastfm.map(|user| {
            let tick = div()
                .absolute()
                .bottom(px(-5.))
                .right(px(-6.))
                .rounded_full()
                .bg(cx.theme().title_bar)
                .child(icon("CheckmarkCircle02Icon").size(px(12.)).text_color(cx.theme().primary))
                .into_any_element();
            let label =
                format!("Last.fm: {}", tf("integrations.lastfm_scrobbling_as", &[("user", &user)]));
            status_menu(
                LASTFM,
                status_button(LASTFM, "LastFmIcon", tick, label, cx),
                lastfm_card,
                cx,
            )
        });
        let live_group = discord.is_some() || lastfm.is_some();

        let models = self.models.clone();
        let playing = self.showing.is_some();
        TitleBar::new().h(px(36.)).on_close_window(|_, window, cx| close_main(window, cx)).child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .child(img(ImageSource::Image(ICON.clone())).size_4().ml_1().mr_1().flex_none())
                .child(plain(
                    "title-back",
                    "ArrowLeft01Icon",
                    20.,
                    t("common.back"),
                    true,
                    can_back,
                    |_, cx| {
                        nav::back(cx);
                    },
                ))
                .child(plain(
                    "title-forward",
                    "ArrowRight01Icon",
                    20.,
                    t("common.forward"),
                    true,
                    can_forward,
                    |_, cx| {
                        nav::forward(cx);
                    },
                ))
                // Third in the browser's own group, never off: the page it fetches is always there.
                .child(plain(
                    "title-refresh",
                    "Refresh03Icon",
                    16.,
                    t("common.refresh"),
                    true,
                    true,
                    |_, cx| {
                        nav::refresh(cx);
                    },
                ))
                .when(!roomy, |d| {
                    d.child(plain(
                        "title-search-narrow",
                        "Search01Icon",
                        16.,
                        t("dialogs.link.search_or_paste"),
                        true,
                        true,
                        palette::toggle,
                    ))
                })
                // The free space between the sides, the window still dragging by it.
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .px_4()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(roomy, |d| d.child(search_field())),
                )
                .children(discord)
                .children(lastfm)
                .when(live_group, |d| d.child(rule()))
                .child(together::title_button(cx))
                // Theater mode, off with nothing playing: there would be nothing to show.
                .child(plain(
                    "title-theater",
                    "CameraVideoIcon",
                    16.,
                    t("player.theater_mode"),
                    false,
                    playing,
                    |window, cx| theater::set_open(true, window, cx),
                ))
                .child(plain(
                    "title-mini",
                    "MinimizeScreenIcon",
                    16.,
                    t("a11y.toggle_mini"),
                    false,
                    true,
                    move |window, cx| mini::open(models.clone(), window, cx),
                ))
                .child(rule())
                .child(div().flex_none().pr_1().child(account::control(window, cx))),
        )
    }
}
