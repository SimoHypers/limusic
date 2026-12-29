//! Customize layout (D138, D157): the sidebar and the top bar, a tab each, arranged by the
//! listener. Every change is kept and drawn at once, in the window itself: the dialog barely dims
//! what is behind it, so the sidebar and the bar are their own preview.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{
    div, prelude::*, px, AnyView, App, Context, Div, Entity, FontWeight, Subscription, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::tab::{Tab as KitTab, TabBar};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, WindowExt as _};

use super::sidebar::customize::Customize as Sidebar;
use super::tracks::Hi;
use super::widgets::{button, ghost};
use super::{motion, topbar, widgets, Main};
use crate::i18n::t;
use crate::theme;

/// The dialog's width with the sidebar's two lists side by side, and with one over the other.
const WIDE: f32 = 640.;
const SLIM: f32 = 400.;
/// The tallest a tab gets, the same for both: going from one to the other moves nothing.
const TALL: f32 = 620.;
/// How much of a dialog's usual dim falls on the window: what is behind is the preview.
const DIM: f32 = 0.35;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Sidebar,
    TopBar,
}

fn width(tab: Tab, window: &Window) -> f32 {
    let room = f32::from(super::page_size(window).width);
    match tab {
        _ if room >= WIDE + 64. => WIDE,
        // Slim enough to leave the sidebar's rail in view.
        Tab::Sidebar => SLIM,
        Tab::TopBar => (room - 32.).min(WIDE),
    }
}

/// The room a tab has across, the dialog less its padding.
pub(super) fn inner_width(tab: Tab, window: &Window) -> f32 {
    width(tab, window) - 32.
}

pub(super) fn open(tab: Tab, window: &mut Window, cx: &mut App) {
    let shell = cx.try_global::<Main>().and_then(|m| m._shell.as_ref()).map(|(s, _)| s.clone());
    let Some(shell) = shell else { return };
    let sidebar = shell.read(cx).sidebar.clone();
    let view = cx.new(|cx| {
        let sidebar = cx.new(|cx| Sidebar::new(sidebar, cx));
        Customize {
            tab,
            _subs: [
                cx.observe(&sidebar, |_, _, cx| cx.notify()),
                cx.observe_global::<topbar::Bar>(|_, cx| cx.notify()),
            ],
            sidebar,
            topbar: cx.new(topbar::Editor::new),
        }
    });
    window.open_dialog(cx, move |dialog, window, cx| {
        let w = width(view.read(cx).tab, window);
        widgets::dialog(dialog, window, cx)
            .title(
                div()
                    .font_family(theme::heading())
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("customize.title")),
            )
            .w(px(w))
            .overlay_dim(DIM)
            .child(view.clone())
    });
}

struct Customize {
    tab: Tab,
    sidebar: Entity<Sidebar>,
    topbar: Entity<topbar::Editor>,
    _subs: [Subscription; 2],
}

impl Render for Customize {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const TABS: [(Tab, &str); 2] =
            [(Tab::Sidebar, "customize.sidebar"), (Tab::TopBar, "customize.topbar")];
        let muted = cx.theme().muted_foreground;
        let tabs = TabBar::new("customize-tabs")
            .segmented()
            .self_start()
            .max_w_full()
            .selected_index(TABS.iter().position(|(tab, _)| *tab == self.tab).unwrap_or(0))
            .on_click(cx.listener(|this, ix: &usize, window, _| {
                this.tab = TABS[*ix].0;
                // The dialog's own width is the tab's, and is read as the window draws.
                window.refresh();
            }))
            .children(TABS.map(|(_, label)| KitTab::new().cursor_pointer().label(t(label))));
        let (view, as_it_comes, hint) = match self.tab {
            Tab::Sidebar => (
                AnyView::from(self.sidebar.clone()),
                self.sidebar.read(cx).as_it_comes(cx),
                "customize.reset_sidebar",
            ),
            Tab::TopBar => (
                AnyView::from(self.topbar.clone()),
                *cx.global::<topbar::Bar>() == topbar::Bar::default(),
                "customize.reset_topbar",
            ),
        };
        let foot = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                button("customize-reset")
                    .custom(ghost(muted, cx))
                    .flex_none()
                    .h(px(36.))
                    .px_3()
                    .icon(Icon::new(Hi("ArrowTurnBackwardIcon")))
                    .label(t("common.reset"))
                    .tooltip(t(hint))
                    .disabled(as_it_comes)
                    .when(as_it_comes, |b| b.cursor_default())
                    .on_click(cx.listener(|this, _, _, cx| match this.tab {
                        Tab::Sidebar => this.sidebar.update(cx, |s, cx| s.reset(cx)),
                        Tab::TopBar => this.topbar.update(cx, |b, cx| b.reset(cx)),
                    })),
            )
            .child(
                button("customize-done")
                    .primary()
                    .flex_none()
                    .h(px(36.))
                    .px_4()
                    .label(t("common.done"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            );
        // The title and the dialog's own padding take the rest of the window's height.
        let room = f32::from(super::page_size(window).height) - 120.;
        let scroller = match self.tab {
            Tab::Sidebar => "customize-sidebar",
            Tab::TopBar => "customize-topbar",
        };
        div()
            .h(px(room.min(TALL)))
            .flex()
            .flex_col()
            .gap_4()
            .child(tabs)
            .child(div().id(scroller).flex_1().min_h_0().overflow_y_scroll().child(view))
            .child(foot)
    }
}

/// A group's name over its card.
pub(super) fn group(label: String, body: impl IntoElement, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .px_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child(label.to_uppercase()),
        )
        .child(
            div()
                .rounded(theme::radius_xl())
                .border_1()
                .border_color(theme.border)
                .bg(theme::extra(cx).card)
                .child(body),
        )
}

/// Things placed by hand along a line, gliding to their new places when their order changes: where
/// each was drawn last, where each set off from, and when.
#[derive(Default)]
pub(super) struct Glide {
    drawn: HashMap<&'static str, f32>,
    from: HashMap<&'static str, f32>,
    since: Option<Instant>,
}

impl Glide {
    /// The order is about to change.
    pub fn start(&mut self) {
        self.from = self.drawn.clone();
        self.since = Some(Instant::now());
    }

    /// How far along the glide is this frame, 0..1 eased, asking for the next one.
    pub fn step(&mut self, window: &mut Window, cx: &App) -> f32 {
        let p = match self.since {
            Some(at) if !motion::still(cx) => {
                (at.elapsed().as_secs_f32() / motion::normal(cx).as_secs_f32()).min(1.)
            }
            _ => 1.,
        };
        if p < 1. {
            window.request_animation_frame();
        } else {
            self.since = None;
            self.from.clear();
        }
        motion::moving(cx).sample(p)
    }

    /// Where `key` is drawn on its way to `to`.
    pub fn place(&mut self, key: &'static str, to: f32, e: f32) -> f32 {
        let at = self.from.get(key).map_or(to, |from| motion::lerp(*from, to, e));
        self.drawn.insert(key, at);
        at
    }
}
