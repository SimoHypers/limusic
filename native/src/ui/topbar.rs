//! The window's titlebar (`Titlebar.svelte`), past the web's (D77). The browser's group at the
//! left; in the middle a search field with the typeahead under it, which also opens a pasted link
//! and offers a copied one, and names Ctrl+K for the palette; at the right what is live (Discord
//! and Last.fm, each only once it is switched on), the views (Listen Together, theater, mini
//! player), then the account beside the window's buttons.

use std::sync::Arc;
use std::time::Duration;

use gpui::Focusable as _;
use gpui::{
    anchored, deferred, div, img, prelude::*, px, Anchor, AnyElement, AnyView, App, Context,
    Entity, EventEmitter, FontWeight, Global, Hsla, MouseButton, StyleRefinement, Window,
};
use gpui_base::ElementExt as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme as _, TitleBar};
use innertube::BrowseItem;
use limusic_core::state::AppState;
use serde_json::Value;

use super::home::Search;
use super::palette::{how_face, open_link, How, Offer};
use super::settings::Tab;
use super::suggest::{self, Host, Typeahead};
use super::widgets::{button, ghost, icon};
use super::{
    account, cards, close_main, mini, motion, nav, palette, theater, toast, together, Shell,
};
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
            // Material You's titlebar buttons are pills (D130).
            .when(crate::theme::extra(cx).material, |d| d.rounded_full())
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

/// Where the field sits in the free space between the bar's two sides, `(x0, x1)` in the window,
/// as the last frame laid it out: its left offset in that space and its width. Centred on the
/// window when it can be at a useful width, else centred in the space; up to 520 px. `None` when
/// even the space is too narrow: the bar shows a search button there instead.
fn place(room: (f32, f32), window_w: f32) -> Option<(f32, f32)> {
    const PAD: f32 = 12.;
    const MAX: f32 = 520.;
    let (x0, x1) = room;
    let space = x1 - x0;
    if space < 220. {
        return None;
    }
    let mid = window_w / 2.;
    let centred = 2. * (mid - x0).min(x1 - mid) - 2. * PAD;
    Some(if centred >= 320. {
        let w = centred.min(MAX);
        (mid - w / 2. - x0, w)
    } else {
        let w = (space - 2. * PAD).min(MAX);
        ((space - w) / 2., w)
    })
}

/// The panel under the field is never narrower than this: its rows carry a picture and two lines.
const PANEL_MIN: f32 = 400.;

/// A key as a keycap: a raised edge at the bottom, the label centred on it.
fn keycap(label: &str, fg: Hsla, muted: Hsla) -> gpui::Div {
    div()
        .h(px(18.))
        .min_w(px(18.))
        .px(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::radius_md())
        .border_1()
        .border_b_2()
        .border_color(fg.opacity(0.1))
        .bg(fg.opacity(0.05))
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(muted)
        .child(label.to_owned())
}

/// The search field in the middle (`SearchSuggest.svelte`, as Home's): YouTube's suggestions as
/// you type, Enter on the search page. A pasted link turns the panel into one row that opens it, or
/// a row for each thing to do with it, and focusing the empty field offers a link already on the
/// clipboard. Ctrl+K, named at its right, opens the palette.
pub(super) struct TopSearch {
    input: Entity<InputState>,
    /// The free space between the bar's sides, from the shell's last frame (`place`).
    pub(super) room: std::rc::Rc<std::cell::Cell<Option<(f32, f32)>>>,
    typeahead: Typeahead,
    /// The link the panel offers: the field's text, or the clipboard's.
    link: Option<Offer>,
    /// Which of the link's rows Enter takes.
    link_at: usize,
}

impl EventEmitter<Search> for TopSearch {}

impl TopSearch {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("dialogs.link.search_or_paste")));
        cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => {
                if this.link.is_some() {
                    this.open(this.link_at, window, cx);
                } else {
                    this.submit(cx);
                }
            }
            InputEvent::Change => {
                let text = input.read(cx).value().trim().to_owned();
                this.offer(Offer::typed(&text, cx));
                if this.link.is_some() {
                    this.typeahead.close();
                } else {
                    suggest::typed(this, text, cx);
                }
                cx.notify();
            }
            // The clipboard is read only now, as the user comes to the field: it is theirs, and
            // only a link on it is ever shown. A link left in the field is offered afresh: a queue
            // may have started since.
            InputEvent::Focus => {
                let text = input.read(cx).value();
                let text = text.trim();
                let link = if text.is_empty() { Offer::copied(cx) } else { Offer::typed(text, cx) };
                this.offer(link);
                cx.notify();
            }
            // Clicking anywhere else moves the focus away, which is when the panel goes.
            InputEvent::Blur => {
                this.typeahead.close();
                this.link.take_if(|l| l.copied);
                cx.notify();
            }
            _ => {}
        })
        .detach();
        TopSearch {
            input,
            room: Default::default(),
            typeahead: Typeahead::default(),
            link: None,
            link_at: 0,
        }
    }

    fn offer(&mut self, link: Option<Offer>) {
        self.link = link;
        self.link_at = 0;
    }

    /// The field's offset and width this frame, or `None` while it folds to a button.
    pub(super) fn place(&self, window: &Window) -> Option<(f32, f32)> {
        place(self.room.get()?, f32::from(window.viewport_size().width))
    }

    /// Empty the field and shut what hangs off it. `set_value` sends no change of its own.
    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| {
            i.set_value("", window, cx);
            i.focus(window, cx);
        });
        self.typeahead.close();
        self.link = None;
        cx.notify();
    }

    fn focused(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    /// Do what row `k` says with the offered link and empty the field, as the web's dialog does.
    fn open(&mut self, k: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Offer { link, hows, .. }) = self.link.take() else { return };
        self.input.update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
        open_link(link, hows[k], window, cx);
    }

    /// The arrows walk a link's rows, and wrap.
    fn walk(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(link) = &self.link {
            self.link_at = palette::step(self.link_at, link.hows.len(), down);
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// The panel for a link: the row that opens it, or what it is over a row for each thing to do
    /// with it. The first is lit from the start, as Enter takes it, and the pointer lights the one
    /// it moves over.
    fn link_panel(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(offer) = &self.link else { return div().into_any_element() };
        let theme = cx.theme();
        let (fg, muted, border, pop) =
            (theme.foreground, theme.muted_foreground, theme.border, theme.popover);
        let accent = theme.accent;
        let several = offer.hows.len() > 1;
        let heading = several.then(|| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(border)
                .children(offer.face(36., cx))
        });
        let rows: Vec<_> = (offer.hows.iter().enumerate())
            .map(|(k, &how)| {
                let on = k == self.link_at;
                let face = match how {
                    How::Open => offer.face(36., cx).into(),
                    _ => how_face(how, 36., if on { fg } else { muted }, cx),
                };
                div()
                    .id(("title-link-row", k))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .cursor_pointer()
                    .when(on, |d| d.bg(accent.opacity(6.)))
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if this.link_at != k {
                            this.link_at = k;
                            cx.notify();
                        }
                    }))
                    // On press, ahead of the field's blur, as the typeahead's rows.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open(k, window, cx);
                        }),
                    )
                    .children(face)
            })
            .collect();
        div()
            .absolute()
            .top_full()
            .left_0()
            .child(deferred(
                anchored().child(
                    div()
                        .id("title-link")
                        .occlude()
                        .mt_2()
                        .w(px(width))
                        .overflow_hidden()
                        .rounded(theme::radius_xl())
                        .border_1()
                        .border_color(border)
                        .bg(pop)
                        .shadow_xl()
                        .children(heading)
                        .children(rows),
                ),
            ))
            .into_any_element()
    }
}

impl Host for TopSearch {
    fn typeahead(&mut self) -> &mut Typeahead {
        &mut self.typeahead
    }

    fn take_item(&mut self, item: &BrowseItem, cx: &mut Context<Self>) {
        self.typeahead.close();
        cx.notify();
        cards::open_item(item, cx);
    }

    fn take_query(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| s.set_value(text, window, cx));
        self.submit(cx);
    }

    /// The search runs on the search page (the shell's subscription).
    fn submit(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().trim().to_owned();
        if !query.is_empty() {
            self.typeahead.close();
            cx.notify();
            cx.emit(Search(query));
        }
    }
}

impl Render for TopSearch {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((left, width)) = self.place(window) else { return div().into_any_element() };
        let theme = cx.theme();
        let (fg, muted, ring) = (theme.foreground, theme.muted_foreground, theme.ring);
        let (border, solid) = (theme.border, theme.background);
        let focused = self.focused(window, cx);
        let typed = !self.input.read(cx).value().is_empty();
        let panel_w = width.max(PANEL_MIN);
        let panel = if !focused {
            None
        } else if self.link.is_some() {
            Some(self.link_panel(panel_w, cx))
        } else {
            self.typeahead.open.as_ref().map(|s| suggest::panel(s, panel_w, false, cx))
        };

        // At the right: the palette's keys while the field is empty, a clear button once it is not.
        let end = if typed {
            let this = cx.entity().downgrade();
            motion::hovered("title-search-clear", move |h, _, _| {
                let el = div()
                    .id("title-search-clear")
                    .size(px(20.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::radius_4xl())
                    .bg(fg.opacity(0.08 * h.t))
                    .cursor_pointer()
                    .tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new(t("dialogs.link.clear"))
                            .build(window, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| this.clear(window, cx));
                    })
                    .child(
                        icon("Cancel01Icon").size(px(12.)).text_color(motion::mix(muted, fg, h.t)),
                    );
                h.track(el).into_any_element()
            })
            .into_any_element()
        } else {
            // Ctrl+K (Cmd+K): the palette, which searches from anywhere.
            let keys: &[&str] =
                if cfg!(target_os = "macos") { &["⌘", "K"] } else { &["Ctrl", "K"] };
            motion::hovered("title-palette-key", move |h, _, _| {
                let el = div()
                    .id("title-palette-key")
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .opacity(0.8 + 0.2 * h.t)
                    .cursor_pointer()
                    .tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new(t("dialogs.link.command_menu"))
                            .build(window, cx)
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, window, cx| palette::toggle(window, cx))
                    .children(keys.iter().map(|k| keycap(k, fg, motion::mix(muted, fg, h.t))));
                h.track(el).into_any_element()
            })
            .into_any_element()
        };

        let input = self.input.clone();
        let field = motion::hovered("title-search-box", move |h, _, _| {
            let lit = if focused { 1. } else { h.t };
            let el = div()
                .id("title-search-box")
                .w(px(width))
                .h(px(28.))
                .pl(px(11.))
                .pr(px(5.))
                .flex()
                .items_center()
                .gap_2()
                .rounded(theme::radius_4xl())
                .border_1()
                .border_color(if focused {
                    ring
                } else {
                    motion::mix(border, fg.opacity(0.16), h.t)
                })
                .bg(if focused { solid } else { fg.opacity(0.05 + 0.03 * lit) })
                .cursor_text()
                .child(icon("Search01Icon").size(px(14.)).flex_none().text_color(muted))
                .child(
                    div().flex_1().min_w_0().h(px(18.)).flex().items_center().child(
                        Input::new(&input)
                            .appearance(false)
                            .h(px(18.))
                            .px_0()
                            .py_0()
                            .text_size(px(13.))
                            .line_height(px(18.)),
                    ),
                )
                .child(end);
            h.track(el).into_any_element()
        });

        div()
            .size_full()
            .flex()
            .items_center()
            .pl(px(left))
            .child(
                suggest::keys(div().id("title-search").relative(), cx)
                    // A link takes Enter before the field's own search.
                    .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                        if this.link.is_some() && this.focused(window, cx) {
                            this.open(this.link_at, window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.walk(true, cx)))
                    .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.walk(false, cx)))
                    .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                        if this.link.take().is_some() {
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }))
                    // The kit's bar starts a window move on a press anywhere in it; a press on
                    // the frame round the text still puts the caret in it.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.input.update(cx, |i, cx| i.focus(window, cx))
                    }))
                    .children(panel)
                    .child(field),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::place;

    #[test]
    fn the_field_centres_on_the_window_while_it_can() {
        // A 1200 px window, the free space from 150 to 900: centred on 600, 520 wide.
        assert_eq!(place((150., 900.), 1200.), Some((190., 520.)));
        // Off-centre sides squeeze a centred field under 320: centred in the space instead.
        let (left, w) = place((150., 560.), 800.).unwrap();
        assert_eq!((left, w), (12., 386.));
        // No room at all: the button.
        assert_eq!(place((150., 360.), 640.), None);
    }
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
        .tooltip(label)
        // Room round the icon for its badge: the button clips to its child's box.
        .child(
            div()
                .relative()
                .flex_none()
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(glyph).size(px(16.)).text_color(cx.theme().foreground))
                .child(badge),
        )
}

/// A dot over a button's top right corner, ringed in the bar's colour so it reads over the icon.
fn dot(colour: Hsla, cx: &App) -> AnyElement {
    div()
        .absolute()
        .top(px(1.))
        .right(px(1.))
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
        let nav = self.nav.read(cx);
        let (can_back, can_forward) = (nav.can_back(), nav.can_forward());
        // Where there is no room for the field, a search button that opens the palette.
        let search = self.top_search.clone();
        let folded = search.read(cx).place(window).is_none();
        let room = search.read(cx).room.clone();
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
                .bottom_0()
                .right_0()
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
        // Under Windows' own caption (Use system title bar) its buttons are the window's. Linux
        // needs nothing: the kit reads what the compositor granted, and keeps them where it
        // refused (GNOME).
        let own_buttons = !(cfg!(windows) && super::system_frame(&nav::state(cx).db));
        let bar = TitleBar::new()
            .h(px(36.))
            .window_controls(own_buttons)
            .on_close_window(|_, window, cx| close_main(window, cx));
        bar.child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .child(img(crate::appicon::logo()).size_4().ml_1().mr_1().flex_none())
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
                // The free space between the sides, the window still dragging by it. Measured
                // each frame: the field centres on the window from it (`place`).
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .on_prepaint(move |b, window, _| {
                            let at = (f32::from(b.origin.x), f32::from(b.origin.x + b.size.width));
                            if room.get() != Some(at) {
                                room.set(Some(at));
                                window.refresh();
                            }
                        })
                        .when(folded, |d| {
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
                        // Cached: a text field writes to its own state as it draws, which counts as a
                        // change for a view that is not, and built the field again on every frame
                        // anything in the window moved.
                        .when(!folded, |d| {
                            d.child(
                                AnyView::from(search)
                                    .cached(StyleRefinement::default().size_full()),
                            )
                        }),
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
