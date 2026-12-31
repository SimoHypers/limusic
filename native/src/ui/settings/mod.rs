//! Settings (`SettingsDialog.svelte`): a rail of tabs with the search over them, the tab's header,
//! and its sections of rows, in a kit Dialog. Drawn by hand in the web's shapes (`rows.rs`) on kit
//! controls (switches, inputs, sliders, segmented pickers): the kit's own Settings page could not
//! take the web's rail, header or cards (D49).

mod about;
pub(super) mod appearance;
mod contributing;

pub(super) use contributing::compact as compact_count;
mod data;
mod discord;
mod friends;
mod general;
mod hotkeys;
mod playback;
pub(super) mod rows;
mod scrobble_import;
mod scrobbling;
mod search;
mod sources;
pub(super) mod translate;
mod vocals;

pub(super) use about::DISCORD_URL;

/// The karaoke section's first row: where karaoke's own "Karaoke settings" lands.
pub(super) const KARAOKE: &str = "karaoke.settings.model";

/// The Experimental pill, for a screen outside Settings (karaoke's panel and setup).
pub(super) fn badge(text: String, cx: &App) -> gpui::Div {
    rows::badge(text, cx)
}
pub(super) use scrobble_import::dropped as scrobble_dropped;
pub(super) use scrobbling::{listenbrainz_problem, on_event as scrobbling_event};

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    div, prelude::*, px, AnyElement, App, Context, Entity, FocusHandle, FontWeight, KeyDownEvent,
    Pixels, ScrollHandle, SharedString, Subscription, WeakEntity, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::slider::SliderState;
use gpui_component::{ActiveTheme as _, WindowExt as _};
use limusic_core::state::AppState;

use super::{motion, widgets};
use crate::i18n::t;
use crate::theme;
use rows::{Lit, Places, Section};

/// Makes every view again, for a change in language (stored strings, and YouTube answers in it).
type Redraw = Rc<dyn Fn(&mut App)>;

/// The tabs, in the web's order.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Tab {
    General,
    Themes,
    Playback,
    Discord,
    Scrobbling,
    Hotkeys,
    Friends,
    Devices,
    Contributing,
    Data,
    About,
}

impl Tab {
    const ALL: [Tab; 11] = [
        Tab::General,
        Tab::Themes,
        Tab::Playback,
        Tab::Discord,
        Tab::Scrobbling,
        Tab::Hotkeys,
        Tab::Friends,
        Tab::Devices,
        Tab::Contributing,
        Tab::Data,
        Tab::About,
    ];

    /// The web's tab id: `settings.tabs.<id>` and `<id>_hint`.
    fn id(self) -> &'static str {
        match self {
            Tab::General => "general",
            Tab::Themes => "themes",
            Tab::Playback => "playback",
            Tab::Discord => "discord",
            Tab::Scrobbling => "scrobbling",
            Tab::Hotkeys => "hotkeys",
            Tab::Friends => "friends",
            Tab::Devices => "devices",
            Tab::Contributing => "contributing",
            Tab::Data => "data",
            Tab::About => "about",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Tab::General => "Settings02Icon",
            Tab::Themes => "PaintBoardIcon",
            Tab::Playback => "PlayCircleIcon",
            Tab::Discord => "DiscordIcon",
            Tab::Scrobbling => "LastFmIcon",
            Tab::Hotkeys => "KeyboardIcon",
            Tab::Friends => "UserMultiple02Icon",
            Tab::Devices => "ComputerPhoneSyncIcon",
            Tab::Contributing => "MicVocalIcon",
            Tab::Data => "Database02Icon",
            Tab::About => "InformationCircleIcon",
        }
    }

    /// The dialog's width on this tab (`sm:max-w-3xl`, and `5xl` where a preview sits beside the
    /// rows). Not animated: the rows would reflow on every frame of it.
    fn width(self) -> Pixels {
        match self {
            Tab::Themes | Tab::Discord | Tab::Scrobbling => px(1024.),
            _ => px(768.),
        }
    }

    fn label(self) -> String {
        t(&format!("settings.tabs.{}", self.id()))
    }

    fn hint(self) -> String {
        t(&format!("settings.tabs.{}_hint", self.id()))
    }
}

/// Settings over the window. A click outside, Esc or the close button shuts it.
pub(super) fn open(
    state: Arc<AppState>,
    redraw: impl Fn(&mut App) + 'static,
    tab: Tab,
    land: Option<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Settings> {
    let view = cx.new(|cx| {
        let mut s = Settings::new(state, Rc::new(redraw), tab, window, cx);
        s.land = land;
        // Opened straight on a tab, it still has its fields to fill and its sizes to measure.
        s.on_tab(window, cx);
        s
    });
    let settings = view.clone();
    let focus = view.read(cx).focus.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        let w = view.read(cx).tab.width();
        // The rail's tint and the pane end at the surface's own corners.
        widgets::dialog(dialog, window, cx)
            .w(w)
            .p_0()
            .close_button(false)
            .rounded(theme::radius_4xl())
            .child(view.clone())
    });
    // The kit focuses the dialog's own handle on open, above the view: give the keys back to
    // Settings so "/" reaches its search.
    focus.focus(window, cx);
    settings
}

pub(super) struct Settings {
    state: Arc<AppState>,
    redraw: Redraw,
    tab: Tab,
    query: Entity<InputState>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// Where each row was drawn last, by its title key, in the pane's content: search scrolls to
    /// one and lights it.
    places: Places,
    /// A search hit to scroll to once its tab has drawn.
    land: Option<SharedString>,
    /// The search hit being lit, and since when.
    lit: Option<(SharedString, Instant)>,
    /// The crossfade length (Playback). Created here: the tab is built again on every draw.
    fade: Entity<SliderState>,
    /// General: the language list open under its row, and its filter.
    lang_open: bool,
    lang_query: Entity<InputState>,
    /// Playback: every blocked artist listed, not only the first five.
    all_blocked: bool,
    /// Playback: how lyrics look, the panel the lyrics footer opens. Made as the tab first draws,
    /// so its sample line plays then.
    lyrics_look: Option<Entity<super::lyrics::Look>>,
    /// Playback: the lyrics sources list, a row held and the rows' glide.
    sources: sources::Sources,
    /// Data and storage: the proxy field, the measured sizes, a clear in progress.
    proxy: Entity<InputState>,
    usage: Option<data::Usage>,
    clearing: bool,
    /// Data and storage: the automatic backups' interval field and unit, the interval they were
    /// filled from, a save on its way, and what the last save or check said.
    backup: data::BackupForm,
    /// A two-click action armed (karaoke's Delete and Clear cache), and the arming that set it:
    /// it falls back after a few seconds, unless armed again meanwhile.
    confirm: Option<&'static str>,
    confirm_gen: u64,
    /// Appearance: the tint, roundness and font sliders and inputs.
    look: appearance::Look,
    /// Discord: the card's layout as core keeps it, its app name field, the edit count that lets
    /// only the last edit save, and the dropdown open.
    rpc: serde_json::Value,
    rpc_name: Entity<InputState>,
    rpc_gen: u64,
    open_select: Option<&'static str>,
    /// Scrobbling: the config being edited, its fields, the profiles, the track editor.
    scrob: scrobbling::Scrobbling,
    /// Playback: the fields of the listener's own AI, for translated lyrics.
    translator: translate::Form,
    /// Friends: the devices and the blocked, and the codes being shown.
    friends: friends::Account,
    /// Contributing: the account and lists, kept while the dialog is open.
    contrib: Option<Entity<contributing::Contributing>>,
    /// Devices: the link's page, kept while the dialog is open.
    devices: Option<Entity<super::devices::DevicesPage>>,
    _subs: Vec<Subscription>,
}

impl Settings {
    fn new(
        state: Arc<AppState>,
        redraw: Redraw,
        tab: Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("settings.search.placeholder")));
        let lang_query = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("settings.general.language_search"))
        });
        let proxy = cx.new(|cx| {
            let mut s =
                InputState::new(window, cx).placeholder(t("settings.general.proxy_placeholder"));
            s.set_value(state.db.get_setting("proxy").unwrap_or_default(), window, cx);
            s
        });
        let rpc = discord::load(&state);
        let rpc_name = cx.new(|cx| {
            let mut s =
                InputState::new(window, cx).placeholder(t("settings.discord.app_name_placeholder"));
            s.set_value(rpc["app_name"].as_str().unwrap_or("").to_owned(), window, cx);
            s
        });
        let fade = playback::crossfade_slider(&state, cx);
        let look = appearance::Look::new(&state, window, cx);
        let karaoke = super::karaoke::model(cx);
        karaoke.update(cx, |k, cx| k.refresh(cx));
        let backup = data::BackupForm::new(window, cx);
        let mut subs = vec![
            cx.observe(&fade, |_, _, cx| cx.notify()),
            cx.observe_global_in::<super::backup::Backups>(
                window,
                |this: &mut Self, window, cx| {
                    this.backup.follow(window, cx);
                    cx.notify()
                },
            ),
            cx.observe(&karaoke, |_, _, cx| cx.notify()),
            cx.observe_global::<super::updates::Updates>(|_, cx| cx.notify()),
            // A device linked or unlinked, Match switched, and a look that came with it.
            cx.observe(&super::devices::model(cx), |_, _, cx| cx.notify()),
            cx.observe_global_in::<super::linked::Arrived>(window, |this, window, cx| {
                this.follow_look(window, cx)
            }),
            // The profile, made, edited or gone.
            cx.observe(&super::friends::model(cx), |_, _, cx| cx.notify()),
            // A hotkey's status, a press lighting its row, a recording.
            cx.observe(&super::hotkeys::entity(cx), |_, _, cx| cx.notify()),
            // A recording left running when the dialog goes keeps the keys let go: give them back.
            cx.on_release(|_, cx| {
                super::hotkeys::entity(cx).update(cx, |h, cx| h.stop_recording(cx));
            }),
        ];
        subs.extend(look.subscriptions(window, cx));
        let (scrob, scrob_subs) = scrobbling::Scrobbling::new(&state, window, cx);
        subs.extend(scrob_subs);
        let (translator, translator_subs) = translate::Form::new(&state.db, window, cx);
        subs.extend(translator_subs);
        let mut this = Settings {
            state,
            redraw,
            tab,
            query,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            places: Rc::default(),
            land: None,
            confirm: None,
            confirm_gen: 0,
            lit: None,
            fade,
            lang_open: false,
            lang_query,
            all_blocked: false,
            lyrics_look: None,
            sources: Default::default(),
            proxy,
            usage: None,
            clearing: false,
            backup,
            look,
            rpc,
            rpc_name,
            rpc_gen: 0,
            open_select: None,
            scrob,
            translator,
            friends: Default::default(),
            contrib: None,
            devices: None,
            _subs: subs,
        };
        this.subscribe_inputs(cx);
        // Its own: the field outlives a change of language, which subscribes the others again.
        let amount = this.backup.amount.clone();
        this._subs.push(cx.subscribe_in(
            &amount,
            window,
            |this: &mut Self, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.commit_interval(window, cx);
                }
            },
        ));
        this
    }

    /// Draw again as the search or the language filter is typed in.
    fn subscribe_inputs(&mut self, cx: &mut Context<Self>) {
        self._subs.push(cx.subscribe(&self.query, |this: &mut Self, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.lit = None;
                cx.notify();
            }
        }));
        self._subs.push(cx.subscribe(&self.lang_query, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        }));
        self._subs.push(cx.subscribe(
            &self.rpc_name,
            |this: &mut Self, input, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    let name = input.read(cx).value().to_string();
                    this.set_rpc("app_name", serde_json::Value::String(name), cx);
                }
            },
        ));
    }

    /// The setting at `key`, `default` when it was never written.
    fn on(&self, key: &str, default: bool) -> bool {
        match self.state.db.get_setting(key).as_deref() {
            Some(v) => v == "true",
            None => default,
        }
    }

    /// A switch kept under `key` as "true" or "false"; `apply` runs after the write.
    fn flag(
        &self,
        key: &'static str,
        default: bool,
        cx: &Context<Self>,
        apply: impl Fn(&Arc<AppState>, bool, &mut App) + 'static,
    ) -> gpui_component::switch::Switch {
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        rows::switch(key, self.on(key, default), move |on, _, cx| {
            st.db.set_setting(key, if on { "true" } else { "false" });
            apply(&st, on, cx);
            redraw(&view, cx);
        })
    }

    fn go(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            // A key pressed on another tab is not a new combination.
            super::hotkeys::entity(cx).update(cx, |h, cx| h.stop_recording(cx));
            self.scroll.set_offset(gpui::Point::default());
            self.on_tab(window, cx);
        }
        // The results list drew last, so a hit on this same tab measures the tab again.
        self.places.borrow_mut().clear();
        self.clear_query(window, cx);
        cx.notify();
    }

    /// What a tab measures when it opens.
    fn on_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.tab {
            Tab::Data => self.measure(cx),
            Tab::Scrobbling => self.scrob_opened(window, cx),
            Tab::Friends => self.friends_opened(cx),
            _ => {}
        }
    }

    fn clear_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.query.read(cx).value().is_empty() {
            self.query.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    /// Whether a field has the keyboard: "/" is a character there, not the search key.
    fn typing(&self, window: &Window, cx: &App) -> bool {
        [&self.query, &self.lang_query, &self.proxy, &self.rpc_name]
            .iter()
            .any(|s| gpui::Focusable::focus_handle(s.read(cx), cx).is_focused(window))
            || self.look.typing(window, cx)
            || self.scrob.typing(window, cx)
            || self.translator.typing(window, cx)
    }

    fn searching(&self, cx: &App) -> bool {
        !self.query.read(cx).value().trim().is_empty()
    }

    /// The first Esc shuts an open picker or list, then clears the search, then shuts the language
    /// list; only then the dialog.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.look.close_popups() || self.open_select.take().is_some() {
        } else if self.searching(cx) {
            self.clear_query(window, cx);
        } else if self.lang_open {
            self.lang_open = false;
            self.lang_query.update(cx, |s, cx| s.set_value("", window, cx));
        } else {
            return false;
        }
        cx.notify();
        true
    }

    fn rail(&self, searching: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        // Gap 2px, row 36px: the lit pill glides between them rather than jumping.
        const STEP: f32 = 38.;
        let ix = Tab::ALL.iter().position(|t| *t == self.tab).unwrap_or(0);
        let y = gpui_base::transition(
            gpui::ElementId::from("settings-pill-y"),
            ix as f32 * STEP,
            gpui_base::Transition::new(motion::normal(cx)).easing(motion::moving(cx)),
            window,
            cx,
        );
        let shown = motion::follow(
            "settings-pill-on",
            !searching,
            motion::fast(cx),
            motion::enter(cx),
            false,
            window,
            cx,
        );
        let theme = cx.theme();
        // Material You's rail (`[data-settings-nav]`, D130): in the sidebar's colour, the open tab
        // a secondary pill, every tab 20px round squeezing to 12 under a press.
        let material = crate::theme::extra(cx).material;
        let pill =
            div().absolute().top(px(y)).left_0().w_full().h(px(36.)).opacity(shown).map(|d| {
                match material {
                    true => d.rounded(px(20.)).bg(theme.secondary),
                    false => d
                        .rounded(theme::radius_lg())
                        .bg(theme.background)
                        .border_1()
                        .border_color(border.opacity(0.7))
                        .shadow_xs(),
                }
            });
        let view = cx.entity().downgrade();
        let tabs = Tab::ALL.into_iter().enumerate().map(|(i, tab)| {
            let active = !searching && tab == self.tab;
            let view = view.clone();
            motion::hovered(("settings-tab", i), move |h, window, cx| {
                let press = material.then(|| {
                    gpui_component::material::Press::new(("settings-tab-press", i), window, cx)
                });
                let squeeze = press.as_ref().map(|p| {
                    let id = ("settings-tab-squeeze", i);
                    gpui_component::material::ease(id, p.on, 260, window, cx)
                });
                let theme = cx.theme();
                let (fg, muted, primary) = match material {
                    true => (theme.foreground, theme.muted_foreground, theme.secondary_foreground),
                    false => (theme.foreground, theme.muted_foreground, theme.primary),
                };
                let t = if active { 1. } else { h.t };
                let ink = if material && active { primary } else { motion::mix(muted, fg, t) };
                let el =
                    div()
                        .id(("settings-tab", i))
                        .h(px(36.))
                        .flex_none()
                        .px_3()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .rounded(match squeeze {
                            Some(s) => px(motion::lerp(20., 12., s)),
                            None => theme::radius_lg(),
                        })
                        .cursor_pointer()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(ink)
                        .when(!active, |d| d.bg(fg.opacity(0.05 * h.t)))
                        .child(
                            widgets::icon(tab.icon()).size(px(17.)).flex_none().text_color(
                                if active { primary } else { motion::mix(muted, fg, t) },
                            ),
                        )
                        .child(div().truncate().child(tab.label()))
                        .on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| this.go(tab, window, cx));
                        });
                let el = match press {
                    Some(p) => p.track(el),
                    None => el,
                };
                h.track(el).into_any_element()
            })
        });
        let theme = cx.theme();
        let kbd = div()
            .rounded(theme::radius_md())
            .border_1()
            .border_color(border)
            .px_1()
            .text_size(px(10.))
            .line_height(px(16.))
            .font_family(theme.mono_font_family.clone())
            .text_color(muted)
            .child("/");
        let search = Input::new(&self.query)
            .prefix(widgets::icon("Search01Icon").size(px(15.)).text_color(muted))
            .when(!searching, |i| i.suffix(kbd))
            .cleanable(searching)
            .rounded(theme::radius_lg())
            .text_size(px(13.));
        let version = crate::version();
        div()
            .w(px(208.))
            .flex_none()
            .flex()
            .flex_col()
            .p_3()
            .border_r_1()
            .map(|d| match material {
                true => d.border_color(theme.transparent).bg(theme.sidebar).rounded_l(px(28.)),
                false => d
                    .border_color(border)
                    .bg(theme.muted.opacity(0.4))
                    .rounded_l(theme::radius_4xl()),
            })
            .child(
                div()
                    .px_3()
                    .pt_1()
                    .pb_4()
                    .font_family(theme::heading())
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("settings.title")),
            )
            .child(div().mb(px(10.)).child(search))
            // Too short for every tab (768 px high at 100%), the rows keep their height and the
            // list scrolls: squeezed, they drifted off the pill's fixed steps further down.
            .child(
                div().id("settings-rail").flex_1().min_h_0().overflow_y_scroll().child(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .flex_shrink_0()
                        .gap(px(2.))
                        .child(pill)
                        .children(tabs),
                ),
            )
            .child(
                div()
                    .mt_auto()
                    .px_3()
                    .pb_1()
                    .text_size(px(11.))
                    .text_color(muted)
                    .child(format!("v{version}")),
            )
            .into_any_element()
    }

    fn header(&self, searching: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (title, hint) = if searching {
            (t("common.search"), t("settings.search.hint"))
        } else {
            (self.tab.label(), self.tab.hint())
        };
        let close = widgets::icon_button(
            "settings-close",
            "Cancel01Icon",
            16.,
            t("common.close"),
            theme.muted_foreground,
            cx,
            |_, window, cx| window.close_dialog(cx),
        );
        div()
            .relative()
            .h(px(56.))
            .flex_none()
            .flex()
            .flex_col()
            .justify_center()
            .border_b_1()
            .border_color(theme.border.opacity(if crate::theme::extra(cx).material {
                0.4
            } else {
                1.
            }))
            .px_6()
            .pr(px(56.))
            .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().truncate().text_xs().text_color(theme.muted_foreground).child(hint))
            .child(div().absolute().top(px(12.)).right(px(12.)).child(close))
            .into_any_element()
    }

    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        match self.tab {
            Tab::General => self.general(window, cx),
            Tab::Themes => self.appearance(window, cx),
            Tab::Playback => self.playback(window, cx),
            Tab::Discord => self.discord(window, cx),
            Tab::Scrobbling => self.scrobbling(window, cx),
            Tab::Hotkeys => self.hotkeys(window, cx),
            Tab::Friends => self.friends(cx),
            Tab::Contributing => {
                let c = self.contrib.get_or_insert_with(|| {
                    let st = self.state.clone();
                    cx.new(|cx| contributing::Contributing::new(st, window, cx))
                });
                vec![Section::bare(gpui::AnyView::from(c.clone()))]
            }
            Tab::Devices => {
                let d = self.devices.get_or_insert_with(|| {
                    let st = self.state.clone();
                    cx.new(|cx| super::devices::DevicesPage::new(st, window, cx))
                });
                vec![Section::bare(gpui::AnyView::from(d.clone()))]
            }
            Tab::Data => self.data(window, cx),
            Tab::About => self.about(window, cx),
        }
    }

    /// The lit search hit, with how far its fade has run; asks for frames while it runs.
    fn lit(&mut self, window: &mut Window) -> Option<(SharedString, u64, f32)> {
        let (key, since) = self.lit.clone()?;
        let t = since.elapsed().as_secs_f32() / rows::FLASH.as_secs_f32();
        if t >= 1. {
            self.lit = None;
            return None;
        }
        window.request_animation_frame();
        Some((key, motion::hash(since), t))
    }

    /// Scroll to a search hit once its row has a place, centred as `scrollIntoView` puts it.
    fn land(&mut self, window: &mut Window) {
        let Some(key) = self.land.clone() else { return };
        let Some(at) = self.places.borrow().get(&key).copied() else {
            // The tab has not drawn yet; once it has, a row it did not draw is not coming.
            if self.places.borrow().is_empty() {
                window.request_animation_frame();
            } else {
                self.land = None;
            }
            return;
        };
        self.land = None;
        let view = self.scroll.bounds();
        let want = at.origin.y - (view.size.height - at.size.height) / 2.;
        let max = self.scroll.max_offset().y;
        self.scroll.set_offset(gpui::point(px(0.), -want.clamp(px(0.), max)));
        self.lit = Some((key, Instant::now()));
        window.request_animation_frame();
    }
}

/// A window without room for a tab's preview beside its rows.
fn narrow(window: &Window) -> bool {
    crate::ui::page_size(window).width < px(1024.)
}

fn redraw(view: &WeakEntity<Settings>, cx: &mut App) {
    let _ = view.update(cx, |_, cx| cx.notify());
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let searching = self.searching(cx);
        let height = (crate::ui::page_size(window).height * 0.8).min(px(608.));
        let rail = self.rail(searching, window, cx);
        let header = self.header(searching, cx);
        self.land(window);
        let lit = self.lit(window);
        let body = if searching {
            self.results(cx)
        } else {
            let sections = self.content(window, cx);
            let lit: Lit = lit.as_ref().map(|(k, n, t)| (k.as_ref(), *n, *t));
            rows::sections(sections, lit, &self.places, &self.scroll, cx).into_any_element()
        };
        let arrive = motion::arrive(
            "settings-pane",
            (self.tab, searching),
            motion::fast(cx),
            &motion::enter(cx),
            window,
            cx,
        );
        // Appearance's preview stands beside its rows and does not scroll with them. In a window too
        // narrow for both (the web's `lg`) it goes: it would cover the rows.
        let narrow = narrow(window);
        let aside = match self.tab {
            _ if searching || narrow => None,
            Tab::Themes => Some(self.preview(cx)),
            Tab::Discord => Some(self.discord_preview(cx)),
            Tab::Scrobbling => Some(self.scrobble_preview(cx)),
            _ => None,
        };
        let aside = aside.map(|a| div().h_full().opacity(arrive).child(a));
        // The bar hangs on the still wrapper: inside the scrolled box it sizes itself to its own
        // layout bounds, which move with the offset, so it rode up with the rows.
        let scroller = div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .id("settings-scroll")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().px_6().py_5().opacity(arrive).child(body)),
            )
            .vertical_scrollbar(&self.scroll);
        let pane = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex_1().min_h_0().flex().child(scroller).children(aside));
        div()
            .id("settings")
            .key_context("Settings")
            .track_focus(&self.focus)
            .flex()
            .w_full()
            .h(height)
            .capture_action(cx.listener(|this, _: &gpui_base::actions::Cancel, window, cx| {
                if this.escape(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &gpui_component::input::Escape, window, cx| {
                if this.escape(window, cx) {
                    cx.stop_propagation();
                }
            }))
            // Enter opens the first hit, or ends a typed value. Let through, it is the dialog's own
            // Confirm, which closes Settings.
            .on_action(cx.listener(|this, _: &gpui_base::actions::Confirm, window, cx| {
                if this.searching(cx) {
                    if let Some(hit) = this.hits(cx).into_iter().next() {
                        this.open_hit(hit, window, cx);
                    }
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                if k.key == "/"
                    && !k.modifiers.control
                    && !k.modifiers.platform
                    && !k.modifiers.alt
                    && !this.typing(window, cx)
                {
                    this.query.update(cx, |s, cx| s.focus(window, cx));
                    cx.stop_propagation();
                }
            }))
            // The dialog's overlay hides the window's own drop.
            .when(self.tab == Tab::Scrobbling, |d| {
                d.on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                    if let Some(path) = paths.paths().first() {
                        this.read_import(path.clone(), window, cx);
                    }
                }))
            })
            .child(rail)
            .child(pane)
    }
}
