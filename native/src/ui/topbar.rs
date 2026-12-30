//! The window's titlebar (`Titlebar.svelte`), past the web's (D77). The browser's group at the
//! left; in the middle a search field with the typeahead under it, which also opens a pasted link
//! and offers a copied one, and names Ctrl+K for the palette; at the right what is live (Discord,
//! Last.fm and ListenBrainz, each only once it is switched on), the views (Listen Together,
//! theater, mini player), then the account beside the window's buttons. That is how it comes: what
//! it holds and where is the listener's (`layout::Bar`, D157).

mod customize;
mod layout;

use std::sync::Arc;
use std::time::Duration;

use gpui::Focusable as _;
use gpui::{
    div, img, prelude::*, px, Anchor, AnyElement, AnyView, App, ClickEvent, Context, Decorations,
    Entity, EventEmitter, FontWeight, Global, Hsla, MouseButton, StyleRefinement, Subscription,
    Window,
};
use gpui_base::ElementExt as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_component::popover::Popover;
use gpui_component::{ActiveTheme as _, Icon, TitleBar};
use innertube::BrowseItem;
use limusic_core::state::AppState;
use serde_json::Value;

use super::home::Search;
use super::nav::Page;
use super::settings::Tab;
use super::suggest::{self, Host, Typeahead};
use super::tracks::Hi;
use super::widgets::{button, ghost, icon};
use super::{
    account, bell, cards, close_main, devices, effects, equalizer, friends, mini, motion, nav,
    palette, settings, sleep, theater, toast, together, Models, Shell,
};
use crate::i18n::{t, tf};
use crate::theme;

pub(super) use customize::Editor;
pub(super) use layout::Bar;
use layout::{Item, Side};

/// What the status buttons show. App-wide, so Settings and the engine's events can change it; the
/// shell observes it.
pub(super) struct Status {
    /// The `discord_rpc` setting.
    discord_on: bool,
    /// It was switched at least once, so its button stays by itself ([`always`]).
    discord_used: bool,
    /// Discord's socket is open: the app runs and shows the card.
    discord_live: bool,
    /// The Last.fm account scrobbled to, when one is connected.
    lastfm: Option<String>,
    /// The ListenBrainz account listens go to, when one is connected.
    listenbrainz: Option<String>,
    /// ListenBrainz is refusing them.
    listenbrainz_problem: bool,
    /// A private session is on (D202).
    private: bool,
    lit: Lit,
    /// The status menu open, by its id.
    open: Option<&'static str>,
}

impl Global for Status {}

/// What the listener can have a button for up here, and is on.
#[derive(Clone, Copy, Default, PartialEq)]
struct Lit {
    effects: bool,
    equalizer: bool,
    sleep: bool,
    /// The bar plays another device: the equalizer and the sleep timer are this one's.
    remote: bool,
}

/// Look again at what is on; only a changed answer redraws.
pub(super) fn relight(cx: &mut App) {
    let lit = Lit {
        effects: effects::effects_on(cx.global::<nav::Ui>().playback.read(cx)),
        equalizer: equalizer::on(cx),
        sleep: sleep::running(cx),
        remote: devices::model(cx).read(cx).remote(),
    };
    if cx.global::<Status>().lit != lit {
        cx.update_global::<Status, _>(|s, _| s.lit = lit);
    }
}

/// What the shell redraws the bar for.
pub(super) fn watch(models: &Models, cx: &mut Context<Shell>) -> Vec<Subscription> {
    relight(cx);
    vec![
        cx.observe_global::<Status>(|_, cx| cx.notify()),
        cx.observe_global::<Bar>(|_, cx| cx.notify()),
        cx.observe(&bell::model(cx), |_, _, cx| {
            if cx.global::<Bar>().has(Item::Bell) {
                cx.notify();
            }
        }),
        cx.observe(&friends::model(cx), |_, _, cx| {
            if cx.global::<Bar>().has(Item::Friends) {
                cx.notify();
            }
        }),
        cx.observe(&models.playback, |_, _, cx| relight(cx)),
        cx.observe(&sleep::model(cx), |_, _, cx| relight(cx)),
        cx.observe(&devices::model(cx), |_, _, cx| relight(cx)),
    ]
}

const DISCORD: &str = "title-discord";
const LASTFM: &str = "title-lastfm";
const LISTENBRAINZ: &str = "title-listenbrainz";

/// Read the switches once, then follow Discord: the presence thread opens its socket when the
/// Discord app starts and drops it when it quits, and tells nobody, so this looks every few
/// seconds. Only a changed answer redraws.
pub(super) fn init(state: &Arc<AppState>, cx: &mut App) {
    cx.set_global(Status {
        discord_on: state.db.get_setting("discord_rpc").as_deref() == Some("true"),
        discord_used: state.db.get_setting("discord_rpc").is_some(),
        discord_live: state.discord_connected(),
        lastfm: user(&limusic_core::lastfm::status(state)),
        listenbrainz: user(&limusic_core::listenbrainz::status(state)),
        listenbrainz_problem: false,
        private: state.db.private_session(),
        lit: Lit::default(),
        open: None,
    });
    cx.set_global(Bar::load(&state.db));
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

fn user(v: &Value) -> Option<String> {
    (v["connected"].as_bool() == Some(true))
        .then(|| v["username"].as_str().unwrap_or_default().to_owned())
}

/// Last.fm or ListenBrainz connected or let go, from Settings or this menu, and ListenBrainz
/// refusing what it is sent.
pub(super) fn on_event(name: &str, v: &Value, cx: &mut App) {
    if !matches!(name, "lastfm-state" | "listenbrainz-state" | "listenbrainz-problem") {
        return;
    }
    cx.update_global::<Status, _>(|s, _| match name {
        "lastfm-state" => s.lastfm = user(v),
        "listenbrainz-state" => (s.listenbrainz, s.listenbrainz_problem) = (user(v), false),
        _ => s.listenbrainz_problem = v.is_string(),
    });
}

/// Change what the bar holds: kept and drawn at once.
fn arrange(f: impl FnOnce(&mut Bar), cx: &mut App) {
    let mut bar = cx.global::<Bar>().clone();
    f(&mut bar);
    if *cx.global::<Bar>() != bar {
        bar.save(&nav::state(cx).db);
        cx.set_global(bar);
    }
}

/// Whether what `item` stands for is on: a service with nothing to say takes no room, unless it is
/// there always.
fn on(item: Item, cx: &App) -> bool {
    let s = cx.global::<Status>();
    match item {
        Item::Discord => s.discord_on,
        Item::LastFm => s.lastfm.is_some(),
        Item::ListenBrainz => s.listenbrainz.is_some(),
        _ => true,
    }
}

/// Whether a service shows while it is off too: the listener's own pick, else only Discord once
/// presence was used, so whoever turned it off from the bar can turn it on again there.
fn always(item: Item, cx: &App) -> bool {
    let used = item == Item::Discord && cx.global::<Status>().discord_used;
    cx.global::<Bar>().always(item).unwrap_or(used)
}

fn shows(item: Item, cx: &App) -> bool {
    on(item, cx) || always(item, cx)
}

/// Discord presence on or off, from here.
fn switch_discord(on: bool, cx: &mut App) {
    let st = nav::state(cx);
    st.db.set_setting("discord_rpc", if on { "true" } else { "false" });
    st.set_discord_enabled(on);
    discord_switched(on, cx);
    toast::success(cx, t(if on { "integrations.discord_on" } else { "integrations.discord_off" }));
}

/// Whether a private session is on.
pub(in crate::ui) fn private(cx: &App) -> bool {
    cx.global::<Status>().private
}

/// `f` whenever one of the marks and switches up here changes.
pub(in crate::ui) fn on_status<T: 'static>(
    cx: &mut Context<T>,
    f: fn(&mut Context<T>),
) -> gpui::Subscription {
    cx.observe_global::<Status>(move |_, cx| f(cx))
}

/// Private session on or off, from Settings, the account menu or its mark up here.
pub(in crate::ui) fn switch_private(on: bool, cx: &mut App) {
    let st = nav::state(cx);
    st.set_private(on);
    let live = st.discord_connected();
    cx.update_global::<Status, _>(|s, _| (s.private, s.discord_live) = (on, live));
    toast::success(cx, t(if on { "private.started" } else { "private.ended" }));
}

/// The Discord switch flipped, in Settings or here.
pub(in crate::ui) fn discord_switched(on: bool, cx: &mut App) {
    let live = nav::state(cx).discord_connected();
    cx.update_global::<Status, _>(|s, _| {
        s.discord_on = on;
        s.discord_used = true;
        s.discord_live = live;
    });
}

fn set_open(id: Option<&'static str>, cx: &mut App) {
    if cx.global::<Status>().open != id {
        cx.update_global::<Status, _>(|s, _| s.open = id);
    }
}

/// How a plain button draws.
#[derive(Clone, Copy, PartialEq)]
enum Ink {
    /// The browser's group: wider, in a stronger ink.
    Strong,
    Quiet,
    /// What it opens is on, or on screen: the primary.
    Lit,
}

impl Ink {
    fn lit(on: bool) -> Ink {
        if on {
            Ink::Lit
        } else {
            Ink::Quiet
        }
    }
}

/// A plain button in the bar: an icon on the bar's height, the accent washing in on hover. Off, it
/// fades to a quarter and takes no click.
fn plain(
    id: &'static str,
    glyph: &'static str,
    size: f32,
    label: String,
    ink: Ink,
    on: bool,
    go: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    motion::hovered(id, move |h, _, cx| {
        let theme = cx.theme();
        let t = if on { h.t } else { 0. };
        let strong = ink == Ink::Strong;
        let (rest, over) = match ink {
            Ink::Strong => (theme.foreground.opacity(0.8), theme.foreground),
            Ink::Quiet => (theme.muted_foreground, theme.foreground),
            Ink::Lit => (theme.primary, theme.primary),
        };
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
            .child(icon(glyph).size(px(size)).text_color(motion::mix(rest, over, t)));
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
pub(super) fn keycap(label: &str, fg: Hsla, muted: Hsla) -> gpui::Div {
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
    /// How wide the account's button was drawn last.
    account_w: std::rc::Rc<std::cell::Cell<f32>>,
    typeahead: Typeahead,
}

impl EventEmitter<Search> for TopSearch {}

impl TopSearch {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("dialogs.link.search_or_paste")));
        cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, _, cx| match ev {
            InputEvent::PressEnter { .. } => this.submit(cx),
            InputEvent::Change => {
                let text = input.read(cx).value().trim().to_owned();
                suggest::typed(this, text, cx);
                cx.notify();
            }
            InputEvent::Focus => {
                suggest::focused(this, cx);
                cx.notify();
            }
            InputEvent::Blur => {
                if this.typeahead.dismiss_on_blur() {
                    cx.notify();
                }
            }
        })
        .detach();
        TopSearch {
            input,
            room: Default::default(),
            account_w: Default::default(),
            typeahead: Typeahead::default(),
        }
    }

    /// The field's offset and width this frame, or `None` while it folds to a button.
    pub(super) fn place(&self, window: &Window) -> Option<(f32, f32)> {
        place(self.room.get()?, f32::from(super::page_size(window).width))
    }

    /// Empty the field and shut what hangs off it. `set_value` sends no change of its own.
    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| {
            i.set_value("", window, cx);
            i.focus(window, cx);
        });
        self.typeahead.close();
        cx.notify();
    }

    fn focused(&self, window: &Window, cx: &App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }
}

impl Host for TopSearch {
    fn typeahead(&mut self) -> &mut Typeahead {
        &mut self.typeahead
    }

    fn field(&self) -> &Entity<InputState> {
        &self.input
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
        let panel = if focused || self.typeahead.menu_is_open() {
            suggest::panel(&self.typeahead, panel_w, false, cx)
        } else {
            None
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
            let keys = super::keys::current("secondary-k", cx).map(|k| super::keys::caps(&k));
            let keys = keys.unwrap_or_default();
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
    badge: Option<AnyElement>,
    label: String,
    cx: &App,
) -> Button {
    // Off, and there only because the listener wants it to be: quiet, with nothing to say.
    let theme = cx.theme();
    let ink = if badge.is_some() { theme.foreground } else { theme.muted_foreground.opacity(0.7) };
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
                .child(icon(glyph).size(px(16.)).text_color(ink))
                .children(badge),
        )
}

/// A tick over a button's lower right corner: the account behind it is connected.
fn tick(cx: &App) -> AnyElement {
    div()
        .absolute()
        .bottom_0()
        .right_0()
        .rounded_full()
        .bg(cx.theme().title_bar)
        .child(icon("CheckmarkCircle02Icon").size(px(12.)).text_color(cx.theme().primary))
        .into_any_element()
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
    side: Side,
    cx: &App,
) -> AnyElement {
    Popover::new(id)
        .anchor(under(side))
        .open(cx.global::<Status>().open == Some(id))
        .on_open_change(move |open, _, cx| set_open(open.then_some(id), cx))
        .trigger(trigger)
        .w(px(264.))
        .p_3()
        .rounded(theme::radius_xl())
        .content(move |_, window, cx| content(window, cx))
        .into_any_element()
}

/// The corner a card under the bar hangs by: it opens towards the middle.
fn under(side: Side) -> Anchor {
    match side {
        Side::Left => Anchor::TopLeft,
        Side::Right => Anchor::TopRight,
    }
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

fn discord_line(cx: &App) -> String {
    let s = cx.global::<Status>();
    t(match (s.discord_on, s.discord_live) {
        (true, _) if s.private => "private.discord",
        (false, _) => "integrations.discord_off",
        (true, true) => "integrations.discord_live",
        (true, false) => "integrations.discord_waiting",
    })
}

fn discord_colour(cx: &App) -> Hsla {
    let s = cx.global::<Status>();
    match (s.discord_on && !s.private, s.discord_live) {
        (false, _) => cx.theme().muted_foreground,
        (true, true) => cx.theme().green,
        (true, false) => cx.theme().warning,
    }
}

/// A card: the service and how it is, then what can be done about it.
fn card(head: AnyElement, actions: [AnyElement; 2]) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .child(head)
        .child(div().flex().flex_col().gap_2().children(actions))
        .into_any_element()
}

/// The card's way to its tab in Settings.
fn to_settings(id: &'static str, label: String, tab: Tab) -> AnyElement {
    account::action(id, "Settings02Icon", label, move |window, cx| {
        set_open(None, cx);
        super::open_settings_at(tab, window, cx);
    })
    .into_any_element()
}

fn discord_card(_: &mut Window, cx: &mut App) -> AnyElement {
    let on = cx.global::<Status>().discord_on;
    let (glyph, label) = if on {
        ("Logout01Icon", "integrations.discord_turn_off")
    } else {
        ("Tick02Icon", "integrations.discord_turn_on")
    };
    card(
        head("DiscordIcon", "Discord", discord_line(cx), discord_colour(cx), cx),
        [
            to_settings("title-discord-settings", t("integrations.discord_settings"), Tab::Discord),
            account::action("title-discord-switch", glyph, t(label), move |_, cx| {
                set_open(None, cx);
                switch_discord(!on, cx);
            })
            .into_any_element(),
        ],
    )
}

fn lastfm_card(_: &mut Window, cx: &mut App) -> AnyElement {
    let Some(user) = cx.global::<Status>().lastfm.clone() else {
        return not_connected("LastFmIcon", "Last.fm", cx);
    };
    let line = tf("integrations.lastfm_scrobbling_as", &[("user", &user)]);
    card(
        head("LastFmIcon", "Last.fm", line, cx.theme().green, cx),
        [
            to_settings(
                "title-lastfm-settings",
                t("integrations.lastfm_settings"),
                Tab::Scrobbling,
            ),
            // The engine says so (`lastfm-state`): the toast, and this button going.
            disconnect("title-lastfm-off", |cx| {
                limusic_core::lastfm::disconnect(&nav::state(cx));
            }),
        ],
    )
}

fn listenbrainz_card(_: &mut Window, cx: &mut App) -> AnyElement {
    let s = cx.global::<Status>();
    let Some(user) = s.listenbrainz.clone() else {
        return not_connected("ListenBrainzIcon", "ListenBrainz", cx);
    };
    let line = settings::listenbrainz_problem(cx)
        .unwrap_or_else(|| tf("integrations.listenbrainz_connected_as", &[("user", &user)]));
    let live = if s.listenbrainz_problem { cx.theme().warning } else { cx.theme().green };
    card(
        head("ListenBrainzIcon", "ListenBrainz", line, live, cx),
        [
            to_settings(
                "title-listenbrainz-settings",
                t("integrations.lastfm_settings"),
                Tab::Scrobbling,
            ),
            disconnect("title-listenbrainz-off", |cx| {
                limusic_core::listenbrainz::disconnect(&nav::state(cx));
            }),
        ],
    )
}

fn disconnect(id: &'static str, go: fn(&mut App)) -> AnyElement {
    account::action(id, "Logout01Icon", t("integrations.disconnect"), move |_, cx| {
        set_open(None, cx);
        go(cx);
    })
    .into_any_element()
}

/// The card of a scrobbling account kept in the bar with nobody connected.
fn not_connected(glyph: &'static str, name: &'static str, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .flex_col()
        .child(head(glyph, name, t("integrations.not_connected"), muted, cx))
        .child(to_settings("title-connect", t("settings.scrobbling.connect"), Tab::Scrobbling))
        .into_any_element()
}

/// The window's own buttons at the bar's right (none on macOS, whose lights are at the left).
const CONTROLS: f32 = if cfg!(target_os = "macos") { 0. } else { 102. };
/// The bar's padding at the left, the kit's (`TITLE_BAR_LEFT_PADDING`).
const LEAD: f32 = if cfg!(target_os = "macos") { 80. } else { 12. };
/// Kept free in the middle however many icons there are: the search button, and room to drag the
/// window by.
const MIDDLE: f32 = 76.;

/// The bar is drawn from what the last frame measured, and that has changed: draw it once more. A
/// `refresh` while the window draws does nothing, so it waits for the next frame.
fn draw_again(window: &mut Window) {
    window.on_next_frame(|window, _| window.refresh());
}

/// An icon's own menu, on a right-click: take it off, and Customize top bar.
fn item_menu(item: Item) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu {
    move |m, _, _| {
        let name = item.name();
        let m = match item {
            Item::Account => m,
            _ => m.item(
                PopupMenuItem::new(tf("sidebar.hide_named", &[("name", &name)]))
                    .icon(Icon::new(Hi("ViewOffSlashIcon")))
                    .on_click(move |_: &ClickEvent, _, cx: &mut App| {
                        arrange(|bar| bar.remove(item), cx);
                        toast::info(cx, tf("customize.hidden_toast", &[("name", &name)]));
                    }),
            ),
        };
        m.item(
            PopupMenuItem::new(t("customize.topbar_menu"))
                .icon(Icon::new(Hi("DashboardSquareEditIcon")))
                .on_click(|_: &ClickEvent, window, cx: &mut App| {
                    super::customize::open(super::customize::Tab::TopBar, window, cx)
                }),
        )
    }
}

impl Shell {
    /// One of the bar's icons, on the side it stands.
    fn bar_item(
        &self,
        item: Item,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let s = cx.global::<Status>();
        let lit = s.lit;
        let name = item.name();
        let el = match item {
            Item::Logo => {
                img(crate::appicon::logo()).size_4().ml_1().mr_1().flex_none().into_any_element()
            }
            Item::Divider(_) => {
                return div()
                    .flex_none()
                    .w_px()
                    .h_4()
                    .mx_1()
                    .bg(cx.theme().border)
                    .into_any_element()
            }
            Item::Search => return div().into_any_element(),
            Item::Back => {
                let on = self.nav.read(cx).can_back();
                plain("title-back", item.icon(), 20., name, Ink::Strong, on, |_, cx| {
                    nav::back(cx);
                })
                .into_any_element()
            }
            Item::Forward => {
                let on = self.nav.read(cx).can_forward();
                plain("title-forward", item.icon(), 20., name, Ink::Strong, on, |_, cx| {
                    nav::forward(cx);
                })
                .into_any_element()
            }
            // Never off: the page it fetches is always there.
            Item::Refresh => {
                plain("title-refresh", item.icon(), 16., name, Ink::Strong, true, |_, cx| {
                    nav::refresh(cx);
                })
                .into_any_element()
            }
            Item::Discord => {
                let badge = s.discord_on.then(|| dot(discord_colour(cx), cx));
                let label = format!("Discord: {}", discord_line(cx));
                let trigger = status_button(DISCORD, item.icon(), badge, label, cx);
                status_menu(DISCORD, trigger, discord_card, side, cx)
            }
            Item::LastFm => {
                let label = match &s.lastfm {
                    Some(user) => tf("integrations.lastfm_scrobbling_as", &[("user", user)]),
                    None => t("integrations.not_connected"),
                };
                let badge = s.lastfm.is_some().then(|| tick(cx));
                let label = format!("Last.fm: {label}");
                let trigger = status_button(LASTFM, item.icon(), badge, label, cx);
                status_menu(LASTFM, trigger, lastfm_card, side, cx)
            }
            Item::ListenBrainz => {
                let label = match (&s.listenbrainz, settings::listenbrainz_problem(cx)) {
                    (None, _) => t("integrations.not_connected"),
                    (_, Some(problem)) => problem,
                    (Some(user), None) => {
                        tf("integrations.listenbrainz_connected_as", &[("user", user)])
                    }
                };
                let badge = s.listenbrainz.is_some().then(|| match s.listenbrainz_problem {
                    true => dot(cx.theme().warning, cx),
                    false => tick(cx),
                });
                let label = format!("ListenBrainz: {label}");
                let trigger = status_button(LISTENBRAINZ, item.icon(), badge, label, cx);
                status_menu(LISTENBRAINZ, trigger, listenbrainz_card, side, cx)
            }
            Item::Together => together::title_button(cx).into_any_element(),
            // Off with nothing playing: there would be nothing to show.
            Item::Theater => {
                let playing = self.showing.is_some();
                plain("title-theater", item.icon(), 16., name, Ink::Quiet, playing, |window, cx| {
                    theater::set_open(true, window, cx)
                })
                .into_any_element()
            }
            Item::Mini => {
                let models = self.models.clone();
                let label = t("a11y.toggle_mini");
                plain("title-mini", item.icon(), 16., label, Ink::Quiet, true, move |window, cx| {
                    mini::open(models.clone(), window, cx)
                })
                .into_any_element()
            }
            Item::Account => {
                let width = self.top_search.read(cx).account_w.clone();
                div()
                    .flex_none()
                    .when(side == Side::Right, |d| d.pr_1())
                    // How wide the name or Sign in is, for what the bar has room for.
                    .on_prepaint(move |b, window, _| {
                        let w = f32::from(b.size.width);
                        if (width.get() - w).abs() > 0.5 {
                            width.set(w);
                            draw_again(window);
                        }
                    })
                    .child(account::control(under(side), window, cx))
                    .into_any_element()
            }
            Item::Go(link) => {
                let page = link.page();
                let here = page.as_ref() == Some(&self.nav.read(cx).page);
                let id = match item.key() {
                    "home" => "title-home",
                    "library" => "title-library",
                    "history" => "title-history",
                    "stats" => "title-stats",
                    _ => "title-settings",
                };
                plain(
                    id,
                    item.icon(),
                    16.,
                    name,
                    Ink::lit(here),
                    true,
                    move |window, cx| match page.clone() {
                        Some(page) => nav::go(page, cx),
                        None => super::open_settings(window, cx),
                    },
                )
                .into_any_element()
            }
            Item::Bell => bell::title_button(under(side), window, cx).into_any_element(),
            Item::Friends => friends::bar::row(under(side), window, cx),
            Item::Palette => {
                plain("title-palette", item.icon(), 16., name, Ink::Quiet, true, palette::toggle)
                    .into_any_element()
            }
            Item::Effects => {
                let ink = Ink::lit(lit.effects);
                plain("title-effects", item.icon(), 16., name, ink, true, effects::open)
                    .into_any_element()
            }
            Item::Equalizer => {
                let ink = Ink::lit(lit.equalizer);
                plain("title-equalizer", item.icon(), 16., name, ink, !lit.remote, equalizer::open)
                    .into_any_element()
            }
            Item::Sleep => {
                let ink = Ink::lit(lit.sleep);
                plain("title-sleep", item.icon(), 16., name, ink, !lit.remote, sleep::open)
                    .into_any_element()
            }
            Item::Theme => {
                let glyph = if cx.theme().is_dark() { "Moon02Icon" } else { "Sun01Icon" };
                let label = t("a11y.toggle_theme");
                plain("title-theme", glyph, 16., label, Ink::Quiet, true, |_, cx| {
                    theme::flip(&nav::state(cx).db, cx)
                })
                .into_any_element()
            }
        };
        div()
            .id(item.key())
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .child(el)
            .context_menu(item_menu(item))
            .into_any_element()
    }

    pub(super) fn titlebar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nav = self.nav.read(cx);
        // Where there is no room for the field, a search button that opens the palette.
        let search = self.top_search.clone();
        // On the Search page the page's own field is the one: two of them, one under the other, only
        // asked which. The player view and theater cover the page, and its field with it.
        let on_page =
            nav.page == Page::Search && !(self.panels.read(cx).player && self.showing.is_some());
        let folded = !on_page && search.read(cx).place(window).is_none();
        let room = search.read(cx).room.clone();
        // Under Windows' own caption (Use system title bar) its buttons are the window's. Linux
        // needs nothing: the kit reads what the compositor granted, and keeps them where it
        // refused (GNOME).
        let own_buttons = !(cfg!(windows) && super::system_frame(&nav::state(cx).db));
        let framed = cfg!(target_os = "linux")
            && !matches!(window.window_decorations(), Decorations::Client { .. });
        let controls = if own_buttons && !framed { CONTROLS } else { 0. };
        let bar = cx.global::<Bar>();
        let account_w = search.read(cx).account_w.get();
        let private = private(cx);
        let mark = if private { 32. } else { 0. };
        let space =
            f32::from(super::page_size(window).width) - LEAD - controls - account_w - MIDDLE - mark;
        // The account's own width is out of the sum already.
        let faces = friends::bar::width(window, cx);
        let width = |i: Item| match i {
            Item::Account => 0.,
            Item::Friends => faces,
            i => i.width(),
        };
        let [left, right] = bar.fit(space, |i| shows(i, cx), width);
        let field = bar.has(Item::Search);
        let mut draw = |items: Vec<Item>, side: Side| -> Vec<AnyElement> {
            items.into_iter().map(|i| self.bar_item(i, side, window, cx)).collect()
        };
        let (left, right) = (draw(left, Side::Left), draw(right, Side::Right));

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
                .children(left)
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
                                draw_again(window);
                            }
                        })
                        .when(folded && field, |d| {
                            d.child(plain(
                                "title-search-narrow",
                                "Search01Icon",
                                16.,
                                t("dialogs.link.search_or_paste"),
                                Ink::Strong,
                                true,
                                palette::toggle,
                            ))
                        })
                        // Cached: a text field writes to its own state as it draws, which counts as a
                        // change for a view that is not, and built the field again on every frame
                        // anything in the window moved.
                        .when(field && !folded && !on_page, |d| {
                            d.child(
                                AnyView::from(search)
                                    .cached(StyleRefinement::default().size_full()),
                            )
                        }),
                )
                // Not one of the bar's own buttons: as long as it is on, it says so.
                .when(private, |d| {
                    let label = t("private.mark");
                    let end = |_: &mut Window, cx: &mut App| switch_private(false, cx);
                    d.child(plain(
                        "title-private",
                        "IncognitoIcon",
                        16.,
                        label,
                        Ink::Lit,
                        true,
                        end,
                    ))
                })
                .children(right),
        )
    }
}
