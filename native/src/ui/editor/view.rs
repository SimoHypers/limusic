//! The editor's drawing: the start screen, and the studio. Every action is a method in
//! `editor.rs`.
//!
//! The studio fills the window, the way a recording program does, and nothing in it scrolls but
//! the sheet of lines: a header (the song, progress, undo, preview, send), the stage (the line
//! being timed, as big as the room allows, between the lines around it), the timeline (the word
//! track and the song map), and the dock (tap, the loop, the tempo). The sheet of lines runs down
//! the right where there is room for it. The preview takes the stage's whole place, with the
//! lyrics at the size the enlarged lyrics view shows them.

use std::ops::Range as Span;

use gpui::{
    div, prelude::*, px, uniform_list, Anchor, AnyElement, App, ClickEvent, Context, Div,
    FontWeight, Hsla, MouseButton, MouseDownEvent, ScrollEvent, SharedString, Window,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, Textarea};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon};

use super::model::{self, Line};
use super::{Blocked, Editor, Found, Mode};
use crate::i18n::{t, tf};
use crate::theme;
use crate::ui::nav;
use crate::ui::tracks::Hi;
use crate::ui::widgets::{self, button, ghost, icon, icon_button};

const ROW_H: f32 = 34.;
const SHEET_W: f32 = 300.;
/// The dock at its lowest. With more than this below the window, the Tap button is out of sight.
const DOCK_H: f32 = 112.;
/// The page is at least this wide when the sheet of lines shows beside the stage.
const SHEET_FROM: f32 = 1000.;

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The track's canvas sets it again as it paints; a frame without a track has no playhead.
        self.spot.set(None);
        let body = match self.mode {
            Mode::Loading => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(crate::ui::motion::loader(
                    std::time::Instant::now(),
                    28.,
                    cx.theme().muted_foreground,
                    true,
                ))
                .into_any_element(),
            Mode::Start => self.start_screen(window, cx),
            Mode::Edit | Mode::Preview => self.studio(window, cx),
        };
        div().size_full().flex().flex_col().child(body)
    }
}

/// A small keyboard key, as the web's `<kbd>`.
fn kbd(label: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .px(px(5.))
        .min_w(px(18.))
        .h(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.muted_foreground)
        .child(label.into())
}

/// A menu row with its key at the right edge, the way the Singer menu shows its digits.
fn keyed(label: String, key: Option<String>) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap_3()
            .child(div().flex_1().min_w_0().truncate().child(label.clone()))
            .children(key.clone().map(|k| kbd(k, cx)))
    })
}

/// Keys on a primary button: white on the button's own colour.
fn kbd_on(label: &'static str, cx: &App) -> Div {
    let ink = cx.theme().primary_foreground;
    div()
        .flex_none()
        .min_w(px(18.))
        .h(px(18.))
        .px(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .bg(ink.opacity(0.2))
        .text_size(px(10.5))
        .font_weight(FontWeight::BOLD)
        .text_color(ink)
        .child(label)
}

/// A panel of the studio or the start screen: the card colour, a hairline, the large radius.
fn panel(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .rounded(theme::radius_2xl())
        .border_1()
        .border_color(theme.border)
        .bg(theme::extra(cx).card)
}

/// A small heading over a part of a screen: the `text-[11px] uppercase` label.
fn label(text: String, cx: &App) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(text.to_uppercase())
}

/// A status pill: the strongest ink of its kind on a light wash of it.
fn pill(text: String, tone: Hsla) -> Div {
    div()
        .flex_none()
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(tone.opacity(0.12))
        .text_size(px(10.5))
        .font_weight(FontWeight::BOLD)
        .text_color(tone)
        .child(text.to_uppercase())
}

/// A notice over the stage: a title, a line under it and the buttons it offers.
fn notice(
    title: String,
    body: Option<String>,
    tone: Hsla,
    actions: Vec<AnyElement>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_4()
        .gap_y_2()
        .px_4()
        .py_3()
        .rounded(theme::radius_xl())
        .border_1()
        .border_color(tone.opacity(0.3))
        .bg(tone.opacity(0.07))
        .child(div().size(px(8.)).flex_none().rounded_full().bg(tone))
        .child(
            div()
                .flex_1()
                .min_w(px(200.))
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
                .children(
                    body.map(|b| {
                        div().text_size(px(13.)).text_color(theme.muted_foreground).child(b)
                    }),
                ),
        )
        .child(div().flex().flex_none().items_center().gap_2().children(actions))
}

/// The web's `size="sm"` button: 32 px.
fn small(b: Button) -> Button {
    b.h(px(32.)).px_3()
}

/// A ghost toggle in a toolbar: the primary and its wash while on.
fn toggle(id: &'static str, label: String, glyph: &'static str, on: bool, cx: &App) -> Button {
    let theme = cx.theme();
    let ink = if on { theme.primary } else { theme.foreground };
    small(button(id).custom(ghost(ink, cx)).icon(Icon::new(Hi(glyph))).label(label))
        .when(on, |b| b.bg(theme.primary.opacity(0.12)))
}

impl Editor {
    fn song_item(&self) -> innertube::SongItem {
        innertube::SongItem {
            video_id: self.song.video_id.clone(),
            title: self.song.title.clone(),
            artists: self.song.artists.clone(),
            thumbnail: self.song.thumbnail.clone(),
            ..Default::default()
        }
    }

    /// The page's width: the window less the sidebar.
    fn page_w(window: &Window) -> f32 {
        f32::from(crate::ui::page_size(window).width) - crate::ui::sidebar::width(window)
    }

    // --- The start screen ---------------------------------------------------------------------

    fn start_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let wide = Self::page_w(window) >= 820.;

        // The song, and what the page is for.
        let head = div()
            .flex()
            .items_center()
            .gap_5()
            .child(div().flex_none().child(widgets::cover(
                &self.song_item(),
                88.,
                theme::radius_xl(),
                176,
                cx,
            )))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.primary)
                            .child(t("lyrics_editor.start_kicker").to_uppercase()),
                    )
                    .child(
                        div()
                            .font_family(theme::heading())
                            .text_size(px(28.))
                            .line_height(px(34.))
                            .font_weight(FontWeight::BOLD)
                            .child(t("lyrics_editor.start_title")),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .text_color(muted)
                            .child(format!("{} · {}", self.song.title, self.song.artists)),
                    ),
            );

        // How it goes: three steps, one row of equal thirds.
        let step = |n: &str, title: &str, hint: &str| {
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .size(px(28.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(theme.primary.opacity(0.12))
                        .text_color(theme.primary)
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .child(n.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t(title)),
                        )
                        .child(div().truncate().text_xs().text_color(muted).child(t(hint))),
                )
        };
        let steps = panel(cx)
            .px_5()
            .py_4()
            .grid()
            .grid_cols(if wide { 3 } else { 1 })
            .gap_5()
            .child(step("1", "lyrics_editor.how_text", "lyrics_editor.how_text_hint"))
            .child(step("2", "lyrics_editor.how_tap", "lyrics_editor.how_tap_hint"))
            .child(step("3", "lyrics_editor.how_send", "lyrics_editor.how_send_hint"));

        let mut col = div()
            .w_full()
            .max_w(px(820.))
            .mx_auto()
            .px_8()
            .pt_10()
            .pb(px(crate::ui::bar_h() + 32.))
            .flex()
            .flex_col()
            .gap_6()
            .child(head)
            .child(div().text_sm().text_color(muted).child(t("lyrics_editor.start_lead")))
            .child(steps);
        if let Some(r) = &self.rejection {
            let (title, body, tone) = match &r.reason {
                _ if r.stale => {
                    (t("lyrics_editor.beaten_title"), t("lyrics_editor.beaten"), theme.primary)
                }
                Some(reason) => (
                    t("lyrics_editor.rejected_title"),
                    tf("lyrics_editor.rejected_reason", &[("reason", reason)]),
                    theme.warning,
                ),
                None => (
                    t("lyrics_editor.rejected_title"),
                    t("lyrics_editor.rejected_no_reason"),
                    theme.warning,
                ),
            };
            col = col.child(notice(
                title,
                Some(body),
                tone,
                vec![small(button("reopen").outline().label(t("lyrics_editor.rejected_open")))
                    .on_click(cx.listener(|this, _, _, cx| this.reopen(cx)))
                    .into_any_element()],
                cx,
            ));
        }
        col = col.child(self.source_card(cx));

        // The other ways in, three tiles of one size.
        let tile = |id: &'static str,
                    glyph: &'static str,
                    title: &str,
                    hint: &str,
                    go: &str,
                    on: bool,
                    cx: &mut Context<Self>| {
            let t_ = cx.theme().clone();
            div()
                .id(id)
                .min_w_0()
                .p_5()
                .flex()
                .flex_col()
                .gap_3()
                .rounded(theme::radius_2xl())
                .border_1()
                .border_color(if on { t_.primary.opacity(0.6) } else { t_.border })
                .bg(if on { t_.primary.opacity(0.05) } else { theme::extra(cx).card })
                .child(
                    div()
                        .size(px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(theme::radius_lg())
                        .bg(t_.primary.opacity(0.12))
                        .child(icon(glyph).size(px(18.)).text_color(t_.primary)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(t(title)))
                        .child(
                            div().mt_1().text_xs().text_color(t_.muted_foreground).child(t(hint)),
                        ),
                )
                .child(div().child(small(
                    button(SharedString::from(format!("{id}-go"))).outline().label(t(go)),
                )))
        };
        let paste_open = self.paste_open;
        let tiles = div()
            .grid()
            .grid_cols(if wide { 3 } else { 1 })
            .gap_4()
            .child(
                tile(
                    "start-paste",
                    "ClipboardPasteIcon",
                    "lyrics_editor.start_paste",
                    "lyrics_editor.start_paste_hint",
                    "lyrics_editor.start_paste_open",
                    paste_open,
                    cx,
                )
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.toggle_paste(window, cx))),
            )
            .child(
                tile(
                    "start-file",
                    "FileImportIcon",
                    "lyrics_editor.start_file",
                    "lyrics_editor.start_file_hint",
                    "lyrics_editor.start_file_go",
                    false,
                    cx,
                )
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.pick_file(cx))),
            )
            .child(
                tile(
                    "start-mark",
                    "MusicNote03Icon",
                    "lyrics_editor.start_mark",
                    "lyrics_editor.start_mark_hint",
                    "lyrics_editor.start_mark_go",
                    false,
                    cx,
                )
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| this.open_send(true, window, cx))),
            );
        col = col.child(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(label(t("lyrics_editor.start_other"), cx).px_1())
                .child(tiles),
        );
        if paste_open {
            col = col.child(
                panel(cx)
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(Textarea::new(&self.paste).rounded(theme::radius_lg()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t("lyrics_editor.start_paste_hint")),
                            )
                            .child(
                                small(
                                    button("paste-go")
                                        .primary()
                                        .label(t("lyrics_editor.start_paste_go")),
                                )
                                .flex_none()
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        let text = this.paste.read(cx).value().to_string();
                                        this.import_text(text, cx);
                                    },
                                )),
                            ),
                    ),
            );
        }
        div().id("editor-start").size_full().overflow_y_scroll().child(col).into_any_element()
    }

    fn toggle_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_open = !self.paste_open;
        if self.paste_open {
            let h = gpui::Focusable::focus_handle(self.paste.read(cx), cx);
            window.focus(&h, cx);
        }
        cx.notify();
    }

    /// The lyrics every source has for the song: pick one, then start from it. Sources with
    /// nothing for it fold into one quiet line.
    fn source_card(&mut self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let (muted, fg, primary) = (theme.muted_foreground, theme.foreground, theme.primary);
        let start = self.start.as_ref().and_then(|s| s.lyrics.clone());
        let chosen = start.as_ref().map(|l| l.provider.clone());
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut empty: Vec<String> = Vec::new();
        for p in limusic_core::lyrics::providers(&self.state) {
            let state = self.found.get(p.id).cloned();
            let on = chosen.as_deref() == Some(p.id);
            let id = p.id.to_string();
            // What it has: a kind and a count, or a word for where it stands.
            let (right, lyrics): (AnyElement, _) = match &state {
                Some(Found::Loading) => (
                    div().text_xs().text_color(muted).child(t("common.loading")).into_any_element(),
                    None,
                ),
                Some(Found::Error) | Some(Found::Done(None)) => {
                    empty.push(p.name.to_string());
                    continue;
                }
                Some(Found::Done(Some(l))) => {
                    let lines = model::from_lyrics(&l.lines);
                    let n = lines.iter().filter(|l| !l.words.is_empty()).count().to_string();
                    let kind = model::kind_of(&lines);
                    let tone = match kind {
                        model::Kind::Words | model::Kind::Synced => primary,
                        model::Kind::Plain => muted,
                    };
                    (
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(tf("lyrics_editor.start_lines", &[("count", &n)])),
                            )
                            .child(pill(t(kind.key()), tone))
                            .into_any_element(),
                        Some(l.clone()),
                    )
                }
                None if !p.on => (
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t("lyrics_editor.start_off"))
                        .into_any_element(),
                    None,
                ),
                None => (div().into_any_element(), None),
            };
            let off = !p.on && state.is_none();
            let pickable = lyrics.is_some() || off;
            rows.push(
                div()
                    .id(SharedString::from(format!("src-{id}")))
                    .flex()
                    .items_center()
                    .gap_3()
                    .h(px(44.))
                    .px_3()
                    .rounded(theme::radius_lg())
                    .when(on, |d| d.bg(primary.opacity(0.08)))
                    .when(pickable, |d| d.cursor_pointer())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(l) = lyrics.clone() {
                            this.pick(l, cx);
                        } else if off {
                            this.ask(id.clone(), cx);
                        }
                    }))
                    // A radio: the one to start from.
                    .child(
                        div()
                            .size(px(16.))
                            .flex_none()
                            .rounded_full()
                            .border_1()
                            .border_color(if on { primary } else { fg.opacity(0.25) })
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(on, |d| d.child(div().size(px(8.)).rounded_full().bg(primary))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                            .child(p.name),
                    )
                    .child(div().flex_none().child(right))
                    .into_any_element(),
            );
        }
        let mut c = panel(cx).p_3().flex().flex_col().gap_1();
        c = c.child(
            div()
                .px_3()
                .pt_2()
                .pb_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t("lyrics_editor.start_from")))
                .child(
                    div().text_xs().text_color(muted).child(t("lyrics_editor.start_sources_hint")),
                ),
        );
        if rows.is_empty() && self.found.values().all(|f| !matches!(f, Found::Loading)) {
            c = c.child(
                div()
                    .px_3()
                    .py_3()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("lyrics_editor.start_none")),
                    )
                    .child(
                        div().text_xs().text_color(muted).child(t("lyrics_editor.start_none_hint")),
                    ),
            );
        }
        c = c.children(rows);
        if !empty.is_empty() {
            c =
                c.child(div().px_3().py_2().text_xs().text_color(muted).child(tf(
                    "lyrics_editor.start_nothing_at",
                    &[("sources", &empty.join(", "))],
                )));
        }
        // What the pick holds, and the way in.
        if let Some(l) = &start {
            let lines = model::from_lyrics(&l.lines);
            let n = lines.iter().filter(|l| !l.words.is_empty()).count().to_string();
            let source = if l.source.is_empty() { l.provider.clone() } else { l.source.clone() };
            let what = tf(
                match model::kind_of(&lines) {
                    model::Kind::Words => "lyrics_editor.start_current_words",
                    model::Kind::Synced => "lyrics_editor.start_current_synced",
                    model::Kind::Plain => "lyrics_editor.start_current_plain",
                },
                &[("count", &n)],
            );
            c = c.child(
                div()
                    .mt_2()
                    .pt_3()
                    .px_3()
                    .pb_1()
                    .border_t_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x_4()
                    .gap_y_2()
                    .child(div().flex_1().min_w(px(220.)).text_sm().text_color(muted).child(what))
                    .child(
                        small(
                            button("start-use")
                                .primary()
                                .icon(Icon::new(Hi("ArrowRight01Icon")))
                                .label(tf("lyrics_editor.start_use_from", &[("source", &source)])),
                        )
                        .flex_none()
                        .on_click(cx.listener(|this, _, _, cx| this.start_with(cx))),
                    ),
            );
        }
        c
    }

    // --- The studio ---------------------------------------------------------------------------

    fn studio(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let preview = self.mode == Mode::Preview;
        let sheet = !preview && Self::page_w(window) >= SHEET_FROM;
        let header = self.header(window, cx);
        let notices = self.notices(cx);
        let main = if preview {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_4()
                .px_6()
                .pt_5()
                .pb(px(crate::ui::bar_h() + 8.))
                .children(notices)
                .child(self.preview_pane(cx))
                .into_any_element()
        } else {
            let line = self.lines.get(self.cur).cloned();
            // A short window scrolls the column instead of pushing the dock off its bottom.
            div()
                .id("studio-main")
                .overflow_y_scroll()
                .track_scroll(&self.column)
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_4()
                .px_6()
                .pt_5()
                .pb(px(crate::ui::bar_h() + 8.))
                .children(notices)
                .children(line.map(|line| {
                    div()
                        .flex_auto()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(self.stage(&line, window, cx))
                        .child(self.timeline(&line, cx))
                        .child(self.dock(&line, cx))
                }))
                .into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(main)
                    .when(sheet, |d| d.child(self.sheet(cx))),
            )
            .into_any_element()
    }

    fn header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let (muted, fg, primary) = (theme.muted_foreground, theme.foreground, theme.primary);
        let (done, total) = model::progress(&self.lines);
        let ready = model::missing(&self.lines).ready();
        let roomy = Self::page_w(window) >= 900.;
        // Under this the two buttons keep only their icons, so the title still has room.
        let tight = Self::page_w(window) < 720.;
        let share = if total == 0 { 0. } else { done as f32 / total as f32 };
        let me = cx.entity().downgrade();
        let fixing = self.fixing.is_some();
        let send_label = t(if fixing { "review.approve_fixes" } else { "lyrics_editor.submit" });
        let more = button("editor-more")
            .custom(ghost(muted, cx))
            .icon(Icon::new(Hi("MoreHorizontalIcon")))
            .size(px(32.))
            .tooltip(t("lyrics_editor.more"))
            .on_click(|_, _, cx| cx.stop_propagation())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |m: PopupMenu, _, _| {
                let (a, b) = (me.clone(), me.clone());
                // Fixing a submission: it cannot become a mark, and starting over is undoing
                // the fixes.
                let m = if fixing {
                    m
                } else {
                    m.item(
                        PopupMenuItem::new(t("lyrics_editor.start_mark_go"))
                            .icon(Icon::new(Hi("MusicNote03Icon")))
                            .on_click(move |_, window, cx| {
                                let _ = a.update(cx, |e, cx| e.open_send(true, window, cx));
                            }),
                    )
                    .separator()
                };
                m.item(
                    PopupMenuItem::new(t(if fixing {
                        "review.fix_undo"
                    } else {
                        "lyrics_editor.discard"
                    }))
                    .icon(Icon::new(Hi("Delete02Icon")))
                    .on_click(move |_, window, cx| {
                        let b = b.clone();
                        super::send::confirm_discard(b, window, cx);
                    }),
                )
            });
        let preview_on = self.mode == Mode::Preview;
        let progress = div()
            .flex_none()
            .w(px(170.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .child(div().text_color(muted).child(t("lyrics_editor.progress_label")))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(tf(
                        "lyrics_editor.progress",
                        &[("done", &done.to_string()), ("total", &total.to_string())],
                    ))),
            )
            .child(
                div()
                    .h(px(4.))
                    .w_full()
                    .rounded_full()
                    .bg(fg.opacity(0.1))
                    .child(div().h_full().w(gpui::relative(share)).rounded_full().bg(primary)),
            );
        let sep = || div().flex_none().w(px(1.)).h(px(20.)).bg(theme.border);
        div()
            .flex_none()
            .h(px(68.))
            .flex()
            .items_center()
            .gap_3()
            .px_6()
            .border_b_1()
            .border_color(theme.border)
            .child(icon_button(
                "editor-back",
                "ArrowLeft01Icon",
                18.,
                t("common.back"),
                fg,
                cx,
                |_, _, cx| {
                    nav::back(cx);
                },
            ))
            .child(div().flex_none().child(widgets::cover(
                &self.song_item(),
                40.,
                theme::radius_md(),
                96,
                cx,
            )))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.song.title.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(self.song.artists.clone()),
                    ),
            )
            .when(roomy, |d| d.child(progress).child(sep()))
            .child(
                icon_button("editor-undo", "Undo02Icon", 16., t("lyrics_editor.undo"), fg, cx, {
                    let me = cx.entity().downgrade();
                    move |_, _, cx| {
                        let _ = me.update(cx, |e, cx| e.undo(cx));
                    }
                })
                .disabled(self.undo.is_empty() || preview_on),
            )
            .child(
                icon_button("editor-redo", "Redo02Icon", 16., t("lyrics_editor.redo"), fg, cx, {
                    let me = cx.entity().downgrade();
                    move |_, _, cx| {
                        let _ = me.update(cx, |e, cx| e.redo(cx));
                    }
                })
                .disabled(self.redo.is_empty() || preview_on),
            )
            .child(sep())
            .child(
                small(
                    button("editor-preview")
                        .outline()
                        .icon(Icon::new(Hi(if preview_on {
                            "PencilEdit02Icon"
                        } else {
                            "EyeIcon"
                        })))
                        .map(|b| {
                            let l = t(if preview_on {
                                "lyrics_editor.edit"
                            } else {
                                "lyrics_editor.preview"
                            });
                            if tight {
                                b.tooltip(l)
                            } else {
                                b.label(l)
                            }
                        }),
                )
                .flex_none()
                .on_click(cx.listener(move |this, _, _, cx| this.set_preview(!preview_on, cx))),
            )
            .child(
                small(
                    button("editor-send")
                        .primary()
                        .icon(Icon::new(Hi(if fixing { "Tick02Icon" } else { "SentIcon" })))
                        .when(!tight, |b| b.label(send_label.clone())),
                )
                .flex_none()
                .disabled(!ready)
                .when(!ready, |b| b.cursor_default().tooltip(t("lyrics_editor.submit_not_ready")))
                .when(ready && tight, |b| b.tooltip(send_label.clone()))
                .on_click(cx.listener(|this, _, window, cx| this.open_send(false, window, cx))),
            )
            .child(more)
    }

    /// One notice at a time over the stage, the most pressing first.
    fn notices(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let (warn, info, ok, danger) = (theme.warning, theme.primary, theme.success, theme.danger);
        let miss = model::missing(&self.lines);
        let n = |title: String, body: &str, tone: Hsla, actions: Vec<AnyElement>, cx: &App| {
            Some(notice(title, Some(t(body)), tone, actions, cx).into_any_element())
        };
        if self.save_failed {
            return n(
                t("lyrics_editor.save_failed_title"),
                "lyrics_editor.save_failed",
                danger,
                vec![],
                cx,
            );
        }
        match self.blocked {
            Some(Blocked::Room) => {
                return n(
                    t("lyrics_editor.blocked_room_title"),
                    "lyrics_editor.blocked_room",
                    warn,
                    vec![],
                    cx,
                )
            }
            Some(Blocked::Remote) => {
                return n(
                    t("lyrics_editor.blocked_remote_title"),
                    "lyrics_editor.blocked_remote",
                    warn,
                    vec![],
                    cx,
                )
            }
            None => {}
        }
        if !self.on_track(cx) {
            return n(
                tf("lyrics_editor.other_song_title", &[("title", &self.song.title)]),
                "lyrics_editor.other_song",
                info,
                vec![small(
                    button("play-again").primary().label(t("lyrics_editor.other_song_play")),
                )
                .on_click(cx.listener(|this, _, _, cx| this.play_song(cx)))
                .into_any_element()],
                cx,
            );
        }
        if let Some(&id) = miss.too_long.first() {
            let k = self.line_index(id).map_or(0, |i| i + 1).to_string();
            return n(
                tf("lyrics_editor.too_long_title", &[("n", &k)]),
                "lyrics_editor.too_long",
                warn,
                vec![small(
                    button("too-long")
                        .outline()
                        .label(tf("lyrics_editor.too_long_go", &[("n", &k)])),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(i) = this.line_index(id) {
                        this.select(i, true, cx);
                    }
                }))
                .into_any_element()],
                cx,
            );
        }
        if self.ready_note && self.mode == Mode::Edit {
            // Not a screen in the way (#959): a note, and the stage stays where it is.
            return n(
                t("lyrics_editor.ready_title"),
                "lyrics_editor.ready_body",
                ok,
                vec![
                    small(
                        button("ready-preview").outline().label(t("lyrics_editor.ready_preview")),
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.set_preview(true, cx)))
                    .into_any_element(),
                    small(button("ready-send").primary().label(t(if self.fixing.is_some() {
                        "review.approve_fixes"
                    } else {
                        "lyrics_editor.submit"
                    })))
                    .on_click(cx.listener(|this, _, window, cx| this.open_send(false, window, cx)))
                    .into_any_element(),
                    icon_button(
                        "ready-close",
                        "Cancel01Icon",
                        14.,
                        t("common.close"),
                        theme.muted_foreground,
                        cx,
                        {
                            let me = cx.entity().downgrade();
                            move |_, _, cx| {
                                let _ = me.update(cx, |e, cx| {
                                    e.ready_note = false;
                                    cx.notify();
                                });
                            }
                        },
                    )
                    .into_any_element(),
                ],
                cx,
            );
        }
        // Whose work this is, and what approving does with it, while nothing is more pressing.
        if let Some(f) = &self.fixing {
            let title = match &f.author {
                Some(h) => tf("review.fixing_title", &[("handle", h)]),
                None => t("review.fixing_title_anonymous"),
            };
            return n(title, "review.fixing_body", info, vec![], cx);
        }
        if self.restored {
            let (done, total) = model::progress(&self.lines);
            return Some(
                notice(
                    t("lyrics_editor.restored_title"),
                    Some(tf(
                        "lyrics_editor.restored_body",
                        &[("done", &done.to_string()), ("total", &total.to_string())],
                    )),
                    info,
                    vec![small(
                        button("restored-ok").outline().label(t("lyrics_editor.restored_ok")),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.restored = false;
                        cx.notify();
                    }))
                    .into_any_element()],
                    cx,
                )
                .into_any_element(),
            );
        }
        None
    }

    /// The lyrics as listeners will see them, in the stage's whole place.
    fn preview_pane(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        panel(cx)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_6()
                    .pt_4()
                    .child(icon("EyeIcon").size(px(15.)).text_color(muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.5))
                            .text_color(muted)
                            .child(t("lyrics_editor.preview_note")),
                    ),
            )
            .map(|d| match self.preview.clone() {
                // The preview follows the player: with the song stopped it would be an empty box.
                Some(_) if !self.on_track(cx) => d.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .px_6()
                        .child(icon("PlayCircleIcon").size(px(28.)).text_color(muted))
                        .child(
                            div()
                                .w_full()
                                .text_center()
                                .text_size(px(14.))
                                .text_color(muted)
                                .child(t("lyrics_editor.preview_stopped")),
                        ),
                ),
                Some(p) => d.child(div().flex_1().min_h_0().child(p)),
                None => d,
            })
            .into_any_element()
    }

    // --- The stage ----------------------------------------------------------------------------

    /// The line being timed, as big as the room allows, between the lines around it.
    fn stage(&mut self, line: &Line, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let n = self.lines.len();
        let timed = model::words_timed(line) || (line.gap && line.time.is_some());
        let (status, tone) = if line.gap {
            (t("lyrics_editor.gap"), muted)
        } else if model::needs_line_time(line) {
            (t("lyrics_editor.line_no_time"), theme.warning)
        } else if timed {
            (t("lyrics_editor.line_timed"), theme.success)
        } else {
            (t("lyrics_editor.line_todo"), theme.warning)
        };
        let can_read = self.can_read();
        let toolbar = div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .gap_y_2()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(tf(
                        "lyrics_editor.line_of",
                        &[("n", &(self.cur + 1).to_string()), ("total", &n.to_string())],
                    )))
                    .child(pill(status, tone)),
            )
            .child(div().flex_1())
            .when(!line.gap, |d| {
                d.child(
                    small(
                        button("edit-text")
                            .custom(ghost(fg, cx))
                            .icon(Icon::new(Hi("PencilEdit02Icon")))
                            .label(t("lyrics_editor.edit_text")),
                    )
                    .tooltip(t("lyrics_editor.edit_text_key"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_text(window, cx))),
                )
                .child(self.singer_button(line, cx))
                .child(
                    toggle("bg-mode", t("lyrics_editor.bg"), "MicVocalIcon", self.bg_mode, cx)
                        .tooltip(t("lyrics_editor.bg_hint"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.bg_mode = !this.bg_mode;
                            cx.notify();
                        })),
                )
                .when(can_read, |d| {
                    d.child(
                        toggle(
                            "readings",
                            t("lyrics_editor.readings"),
                            "TextFontIcon",
                            self.readings_on,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let on = !this.readings_on;
                            this.set_readings(on, cx)
                        })),
                    )
                })
            })
            .child(self.line_menu_button(cx));

        let neighbour = |i: Option<usize>, this: &Self| -> AnyElement {
            let Some((i, l)) = i.and_then(|i| this.lines.get(i).map(|l| (i, l))) else {
                // Holds the place, so the line on the stage stays where it is.
                return div().h(px(22.)).into_any_element();
            };
            let text = if l.gap { t("lyrics_editor.gap") } else { model::line_text(l) };
            div()
                .id(("neighbour", i))
                .w_full()
                .h(px(22.))
                .truncate()
                .text_center()
                .text_size(px(15.))
                .text_color(muted.opacity(0.75))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.select(i, true, cx)))
                .child(text)
                .into_any_element()
        };
        let prev = neighbour(self.cur.checked_sub(1), self);
        let next = neighbour(Some(self.cur + 1), self);

        let big = if self.text_open || (line.words.is_empty() && !line.gap) {
            self.text_editor(window, cx)
        } else if line.gap {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(icon("MusicNote03Icon").size(px(36.)).text_color(muted))
                .child(
                    div().text_size(px(15.)).text_color(muted).child(t("lyrics_editor.gap_hint")),
                )
                .into_any_element()
        } else {
            self.big_line(line, cx)
        };

        let (say, sub) = self.say(line, cx);
        panel(cx)
            .flex_1()
            .min_h(px(200.))
            .overflow_hidden()
            .flex()
            .flex_col()
            .px_6()
            .pt_4()
            .pb_5()
            .child(toolbar)
            .child(
                div()
                    .id("stage-lines")
                    // The wheel goes through the lines as the arrow keys do (#1013), and leaves
                    // the page where it is. In a window so short that the dock is off the bottom
                    // it scrolls there: the stage is nearly all there is to scroll from.
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                        if this.column.max_offset().y > px(DOCK_H) {
                            return;
                        }
                        cx.stop_propagation();
                        let up = crate::ui::bar::wheel_steps(&mut this.wheel, ev, window);
                        this.wheel_lines(up, cx);
                    }))
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .items_center()
                    .gap_4()
                    .py_4()
                    .child(prev)
                    .child(div().w_full().child(big))
                    .child(next),
            )
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .text_center()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(say))
                    .children(sub.map(|s| div().text_xs().text_color(muted).child(s))),
            )
            .into_any_element()
    }

    /// What the stage says to do next.
    fn say(&self, line: &Line, cx: &App) -> (String, Option<String>) {
        let playing = self.models.playback.read(cx).playing;
        let key = |k: &str| t(k);
        if !playing && self.on_track(cx) {
            return (key("lyrics_editor.say_paused"), Some(key("lyrics_editor.say_paused_sub")));
        }
        if line.gap {
            return if line.time.is_some() {
                (key("lyrics_editor.say_gap"), Some(key("lyrics_editor.say_gap_sub")))
            } else {
                (key("lyrics_editor.say_gap_todo"), None)
            };
        }
        if model::needs_line_time(line) {
            return (key("lyrics_editor.say_line"), Some(key("lyrics_editor.say_line_sub")));
        }
        let pass = self.pass.clone().unwrap_or_else(|| model::pass_of(&line.words, self.tap_bg));
        let taps = self.tap_count();
        if !pass.is_empty() && taps >= pass.len() {
            return (key("lyrics_editor.say_last"), Some(key("lyrics_editor.say_last_sub")));
        }
        if model::words_timed(line) && taps == 0 {
            return (key("lyrics_editor.say_timed"), Some(key("lyrics_editor.say_timed_sub")));
        }
        if self.tap_bg && model::two_voices(&line.words) {
            return (
                key("lyrics_editor.say_bg_words"),
                Some(key("lyrics_editor.say_bg_words_sub")),
            );
        }
        (key("lyrics_editor.say_words"), Some(key("lyrics_editor.say_words_sub")))
    }

    /// The line as it is sung: a word per chip, the next one to tap marked, the one sung lit,
    /// each word's reading under it (#676). In Background mode a click flags a word.
    fn big_line(&self, line: &Line, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (muted, fg, primary) = (theme.muted_foreground, theme.foreground, theme.primary);
        let next = self.next_word();
        let readings = self.readings_of(line).cloned();
        // Mid-take, the words still to tap read as untimed: their old timings are about to go.
        let redo = self.pass.as_deref().filter(|_| self.retaking()).map(|p| &p[self.tap_count()..]);
        let mut row = div()
            .w_full()
            .flex()
            .flex_wrap()
            .justify_center()
            .items_end()
            .gap_x(px(2.))
            .gap_y_2()
            .font_family(theme::heading());
        for (k, w) in line.words.iter().enumerate() {
            let lit = self.lit.contains(&Some(k));
            let up_next = next == Some(k) && self.active(cx);
            let color = if lit {
                primary
            } else if w.timed() && !redo.is_some_and(|r| r.contains(&k)) {
                fg
            } else {
                muted.opacity(0.75)
            };
            let reading = readings.as_ref().and_then(|r| r.get(k).cloned().flatten());
            row = row.child(
                div()
                    .id(("word", k))
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(7.))
                    .pt(px(2.))
                    .pb(px(4.))
                    .rounded(theme::radius_lg())
                    .border_1()
                    .border_color(theme.transparent)
                    .cursor_pointer()
                    .when(up_next, |d| d.bg(primary.opacity(0.1)))
                    .when(self.picked == Some(k), |d| d.border_color(primary.opacity(0.7)))
                    .when(self.bg_mode, |d| d.border_dashed().border_color(fg.opacity(0.3)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if this.bg_mode {
                            this.toggle_bg_word(k, cx);
                        } else {
                            this.pick_word(k, true, cx);
                        }
                    }))
                    .child(
                        div()
                            .text_size(px(if w.bg { 24. } else { 36. }))
                            .line_height(px(46.))
                            .font_weight(FontWeight::BOLD)
                            .when(w.bg, |d| d.italic())
                            .text_color(color)
                            .child(w.label().trim().to_string()),
                    )
                    .children(reading.map(|r| {
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if lit { primary } else { muted })
                            .child(r)
                    })),
            );
        }
        row.into_any_element()
    }

    /// The line's text as a field: Enter keeps it, a space ends a word, | splits one.
    fn text_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.field_for != self.lines.get(self.cur).map(|l| l.id) {
            self.open_text(window, cx);
        }
        let muted = cx.theme().muted_foreground;
        div()
            .w_full()
            .max_w(px(820.))
            .mx_auto()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                Input::new(&self.field).rounded(theme::radius_xl()).h(px(52.)).text_size(px(20.)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.))
                            .text_xs()
                            .text_color(muted)
                            .child(t("lyrics_editor.text_hint")),
                    )
                    .child(
                        small(
                            button("split")
                                .outline()
                                .icon(Icon::new(Hi("ScissorIcon")))
                                .label(t("lyrics_editor.split_short")),
                        )
                        .flex_none()
                        .tooltip(t("lyrics_editor.split"))
                        .on_click(cx.listener(|this, _, window, cx| this.split_here(window, cx))),
                    )
                    .child(
                        small(button("text-done").primary().label(t("lyrics_editor.text_done")))
                            .flex_none()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.commit_field(cx);
                                this.text_open = false;
                                this.field_for = None;
                                super::super::focus_shell(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn singer_button(&self, line: &Line, cx: &mut Context<Self>) -> impl IntoElement {
        let fg = cx.theme().foreground;
        let label =
            line.agent.as_deref().map_or(t("lyrics_editor.singer"), |a| self.agent_label(a));
        let agents = self.agents();
        let labels: Vec<(String, String)> =
            agents.iter().map(|a| (a.clone(), self.agent_label(a))).collect();
        let current = line.agent.clone();
        let next_free = (1..=9).map(|n| format!("v{n}")).find(|a| !agents.contains(a));
        let me = cx.entity().downgrade();
        small(button("singer").custom(ghost(fg, cx)).icon(Icon::new(Hi("UserIcon"))).label(label))
            .tooltip(t("lyrics_editor.singer_hint"))
            .on_click(|_, _, cx| cx.stop_propagation())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut m: PopupMenu, _, _| {
                let pick = |a: Option<String>| {
                    let me = me.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let _ = me.update(cx, |e, cx| e.set_agent(a.clone(), cx));
                    }
                };
                m = m.item(
                    keyed(t("lyrics_editor.singer_none"), Some("0".into()))
                        .checked(current.is_none())
                        .on_click(pick(None)),
                );
                for (a, l) in &labels {
                    // The digit keys reach singers 1 to 9.
                    let key = (a.len() == 2).then(|| a[1..].to_string());
                    m = m.item(
                        keyed(l.clone(), key)
                            .checked(current.as_deref() == Some(a.as_str()))
                            .on_click(pick(Some(a.clone()))),
                    );
                }
                m = m.item(
                    PopupMenuItem::new(t("lyrics_editor.singer_all"))
                        .checked(current.as_deref() == Some("v1000"))
                        .on_click(pick(Some("v1000".into()))),
                );
                if let Some(a) = next_free.clone() {
                    m = m.item(
                        PopupMenuItem::new(t("lyrics_editor.singer_add"))
                            .icon(Icon::new(Hi("PlusSignIcon")))
                            .on_click(pick(Some(a))),
                    );
                }
                let me2 = me.clone();
                m.separator().item(
                    PopupMenuItem::new(t("lyrics_editor.singer_names"))
                        .icon(Icon::new(Hi("PencilEdit02Icon")))
                        .on_click(move |_, window, cx| {
                            if let Some(e) = me2.upgrade() {
                                super::send::open_names(e, window, cx);
                            }
                        }),
                )
            })
    }

    fn line_menu_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let me = cx.entity().downgrade();
        let (has_copy, n, cur) = (self.copied.is_some(), self.lines.len(), self.cur);
        button("line-more")
            .custom(ghost(muted, cx))
            .icon(Icon::new(Hi("MoreHorizontalIcon")))
            .size(px(32.))
            .flex_none()
            .tooltip(t("lyrics_editor.line_more"))
            .on_click(|_, _, cx| cx.stop_propagation())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |m: PopupMenu, _, _| {
                line_menu(m, me.clone(), cur, n, has_copy)
            })
    }

    // --- The timeline and the dock ------------------------------------------------------------

    /// The word track for the line on the stage, the picked word's times over it, and the whole
    /// song under it.
    fn timeline(&mut self, line: &Line, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let track = match self.track_range(cx) {
            Some(r) if !line.gap => self.word_track(line, r, cx),
            _ => div()
                .h(px(64.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::radius_lg())
                .border_1()
                .border_dashed()
                .border_color(theme.border)
                .px_4()
                .text_size(px(13.))
                .text_color(muted)
                .child(t(if line.gap {
                    if line.time.is_some() {
                        "lyrics_editor.strip_gap"
                    } else {
                        "lyrics_editor.strip_gap_no_start"
                    }
                } else if line.words.is_empty() {
                    "lyrics_editor.empty_line"
                } else {
                    "lyrics_editor.strip_no_start"
                }))
                .into_any_element(),
        };
        let info = if line.gap {
            div()
        } else if self.picked.is_some() {
            self.track_info(line, cx)
        } else {
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(muted)
                .child(t("lyrics_editor.track_hint"))
        };
        panel(cx)
            .flex_none()
            .px_5()
            .pt_4()
            .pb_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(label(t("lyrics_editor.timeline"), cx).flex_none())
                    .child(div().flex_1().min_w_0().flex().justify_end().child(info)),
            )
            .child(track)
            .child(self.song_map(cx))
            .into_any_element()
    }

    /// Tap and the ways round the line, then the loop and the tempo.
    fn dock(&mut self, line: &Line, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let n = self.lines.len();
        let two = model::two_voices(&line.words);
        let small_label = |s: String| {
            div().flex_none().text_xs().font_weight(FontWeight::MEDIUM).text_color(muted).child(s)
        };
        let speed = format!("{:.2}x", self.speed);
        let transport = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(
                small(
                    button("again")
                        .outline()
                        .icon(Icon::new(Hi("Refresh01Icon")))
                        .label(t("lyrics_editor.again")),
                )
                .flex_none()
                .tooltip(t("lyrics_editor.restart"))
                .child(kbd("R", cx))
                .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
            )
            .child(
                button("tap")
                    .primary()
                    .flex_none()
                    .h(px(44.))
                    .px_6()
                    .icon(Icon::new(Hi("Tap01Icon")))
                    .label(t("lyrics_editor.tap"))
                    .child(div().flex().gap_1().child(kbd_on("F", cx)).child(kbd_on("J", cx)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, _, cx| {
                            this.tap(super::wall_ms(), cx);
                        }),
                    ),
            )
            .child(
                small(
                    button("next-line")
                        .outline()
                        .icon(Icon::new(Hi("ArrowDown01Icon")))
                        .label(t("lyrics_editor.next_line")),
                )
                .flex_none()
                .tooltip(t("lyrics_editor.next_line_hint"))
                .disabled(self.cur + 1 >= n)
                .on_click(cx.listener(|this, _, _, cx| this.select(this.cur + 1, true, cx))),
            )
            .when(two, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .p(px(3.))
                        .rounded_full()
                        .bg(fg.opacity(0.06))
                        .child(
                            widgets::chip(
                                "voice-lead",
                                t("lyrics_editor.voice_lead"),
                                !self.tap_bg,
                                cx,
                            )
                            .h(px(26.))
                            .on_click(cx.listener(|this, _, _, cx| this.choose_voice(false, cx))),
                        )
                        .child(
                            widgets::chip("voice-bg", t("lyrics_editor.bg"), self.tap_bg, cx)
                                .h(px(26.))
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.choose_voice(true, cx)),
                                ),
                        )
                        .child(div().pr_1().child(kbd("V", cx))),
                )
            });
        let options = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_5()
            .gap_y_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .w(px(220.))
                    .child(small_label(t("lyrics_editor.speed")))
                    .child(widgets::slider("editor-speed", &self.speed_state, false, false, cx))
                    .child(
                        div()
                            .flex_none()
                            .w(px(40.))
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(speed),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(Switch::new("editor-loop").checked(self.loop_on).on_click(cx.listener(
                        |this, v: &bool, _, cx| {
                            this.loop_on = *v;
                            cx.notify();
                        },
                    )))
                    .child(small_label(t("lyrics_editor.loop")))
                    .child(kbd("L", cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(small_label(t("lyrics_editor.tap_offset")))
                    .child(
                        div().w(px(64.)).child(
                            Input::new(&self.offset_field)
                                .h(px(28.))
                                .text_sm()
                                .rounded(theme::radius_lg()),
                        ),
                    )
                    .child(small_label(t("lyrics_editor.ms_unit"))),
            )
            .when_some(self.copied.as_ref().map(|p| p.lines.len()), |d, n| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(muted)
                        .child(icon("ClipboardIcon").size(px(14.)).text_color(muted))
                        .child(tf("lyrics_editor.copied_timing", &[("count", &n.to_string())]))
                        .child(kbd(if cfg!(target_os = "macos") { "⌘V" } else { "Ctrl+V" }, cx)),
                )
            });
        panel(cx)
            .flex_none()
            .px_4()
            .py_3()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_x_6()
            .gap_y_3()
            .child(transport)
            .child(options)
            .into_any_element()
    }

    // --- The sheet of lines -------------------------------------------------------------------

    fn sheet(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let miss = model::missing(&self.lines);
        let todo = miss.untimed.len();
        let sung = self.lines.iter().filter(|l| !l.words.is_empty()).count();
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let shown: Vec<usize> = (0..self.lines.len())
            .filter(|&i| {
                query.is_empty() || model::line_text(&self.lines[i]).to_lowercase().contains(&query)
            })
            .collect();
        let count = shown.len();
        let section = if self.anchor.is_some() { self.section() } else { 0..0 };
        let list = uniform_list(
            "editor-lines",
            count + 1,
            cx.processor(move |this, range: Span<usize>, _, cx| {
                range
                    .map(|r| match shown.get(r) {
                        Some(&i) => this.sheet_row(i, section.contains(&i), cx),
                        // Room for the player bar's card under the last row.
                        None => div().h(px(crate::ui::bar_h())).into_any_element(),
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.sheet)
        .flex_1();
        div()
            .w(px(SHEET_W))
            .flex_none()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .pt_5()
                    .pb_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t("lyrics_editor.lines")),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(if todo == 0 {
                                        tf(
                                            "lyrics_editor.all_timed",
                                            &[("count", &sung.to_string())],
                                        )
                                    } else {
                                        tf("lyrics_editor.to_go", &[("count", &todo.to_string())])
                                    }),
                            )
                            .child(
                                small(
                                    button("todo-next")
                                        .custom(ghost(fg, cx))
                                        .label(t("lyrics_editor.todo_next")),
                                )
                                .h(px(28.))
                                .px_2()
                                .flex_none()
                                .disabled(todo == 0)
                                .on_click(cx.listener(|this, _, _, cx| this.next_todo(cx))),
                            ),
                    )
                    .child(
                        Input::new(&self.filter)
                            .prefix(icon("Search01Icon").size(px(14.)).text_color(muted))
                            .cleanable(true)
                            .h(px(32.))
                            .text_sm()
                            .rounded(theme::radius_4xl()),
                    )
                    .when(self.anchor.is_some(), |d| {
                        d.child(
                            small(
                                button("copy-section")
                                    .outline()
                                    .icon(Icon::new(Hi("ClipboardIcon")))
                                    .label(t("lyrics_editor.copy_timing")),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.copy_timing(cx))),
                        )
                    }),
            )
            .child(div().flex_1().min_h_0().px_2().flex().flex_col().child(list))
            .into_any_element()
    }

    fn sheet_row(&self, i: usize, in_section: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (muted, fg, primary) = (theme.muted_foreground, theme.foreground, theme.primary);
        let l = &self.lines[i];
        let current = i == self.cur;
        // A mark for what the line still needs: nothing loud for the lines still to do.
        let mark = if l.gap {
            icon("MusicNote03Icon").size(px(13.)).text_color(muted).into_any_element()
        } else if l.words.is_empty() {
            icon("PencilEdit02Icon").size(px(13.)).text_color(muted).into_any_element()
        } else if model::words_timed(l) {
            icon("Tick02Icon").size(px(13.)).text_color(theme.success).into_any_element()
        } else if model::needs_line_time(l) {
            icon("Clock01Icon").size(px(13.)).text_color(theme.warning).into_any_element()
        } else {
            div().size(px(6.)).rounded_full().bg(theme.warning).into_any_element()
        };
        let text = if l.gap {
            t("lyrics_editor.gap")
        } else if l.words.is_empty() {
            t("lyrics_editor.empty_short")
        } else {
            model::line_text(l)
        };
        let singer = l.agent.as_deref().filter(|a| *a != "v1").map(|a| {
            if a == "v1000" {
                "∞".to_string()
            } else {
                a.trim_start_matches('v').to_string()
            }
        });
        let me = cx.entity().downgrade();
        let (has_copy, n) = (self.copied.is_some(), self.lines.len());
        div()
            .id(("line", i))
            .w_full()
            .h(px(ROW_H))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .rounded(theme::radius_lg())
            .when(current, |d| d.bg(primary.opacity(0.12)))
            .when(in_section && !current, |d| d.bg(fg.opacity(0.06)))
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if ev.modifiers.shift {
                        // A section, for copying its timing. Selecting clears the line's take.
                        let from = this.cur;
                        this.select(i, false, cx);
                        this.anchor = Some(from);
                    } else {
                        this.anchor = None;
                        this.select(i, true, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    if this.cur != i {
                        this.select(i, false, cx);
                    }
                }),
            )
            .context_menu(move |m, _, _| line_menu(m, me.clone(), i, n, has_copy))
            .child(
                div()
                    .w(px(22.))
                    .flex_none()
                    .text_right()
                    .text_size(px(11.5))
                    .text_color(if current { primary } else { muted })
                    .child((i + 1).to_string()),
            )
            .child(div().w(px(16.)).flex_none().flex().justify_center().child(mark))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .when(current, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .text_color(if l.words.is_empty() && !l.gap { muted } else { fg })
                    .child(text),
            )
            .children(singer.map(|s| {
                div()
                    .flex_none()
                    .px(px(6.))
                    .rounded_full()
                    .bg(fg.opacity(0.08))
                    .text_size(px(10.5))
                    .text_color(muted)
                    .child(s)
            }))
            .into_any_element()
    }
}

/// The actions on one line: the stage's ⋯ and the sheet's right click.
fn line_menu(
    mut m: PopupMenu,
    me: gpui::WeakEntity<Editor>,
    i: usize,
    n: usize,
    has_copy: bool,
) -> PopupMenu {
    type Act = fn(&mut Editor, usize, &mut Window, &mut Context<Editor>);
    let item = |label: &str, glyph: &'static str, act: Act, off: bool| {
        let me = me.clone();
        PopupMenuItem::new(t(label)).icon(Icon::new(Hi(glyph))).disabled(off).on_click(
            move |_, window, cx| {
                let _ = me.update(cx, |e, cx| {
                    if e.cur != i {
                        e.select(i, false, cx);
                    }
                    act(e, i, window, cx);
                });
            },
        )
    };
    m = m
        .item(item(
            "lyrics_editor.add_above",
            "RowInsertIcon",
            |e, i, w, cx| e.insert_line(i, false, w, cx),
            false,
        ))
        .item(item(
            "lyrics_editor.add_line",
            "PlusSignIcon",
            |e, i, w, cx| e.insert_line(i + 1, false, w, cx),
            false,
        ))
        .item(item(
            "lyrics_editor.add_gap_before",
            "MusicNote03Icon",
            |e, i, w, cx| e.insert_line(i, true, w, cx),
            false,
        ))
        .item(item(
            "lyrics_editor.add_gap",
            "MusicNote03Icon",
            |e, i, w, cx| e.insert_line(i + 1, true, w, cx),
            false,
        ))
        .separator()
        .item(item(
            "lyrics_editor.move_up",
            "ArrowUp01Icon",
            |e, _, _, cx| e.move_line(false, cx),
            i == 0,
        ))
        .item(item(
            "lyrics_editor.move_down",
            "ArrowDown01Icon",
            |e, _, _, cx| e.move_line(true, cx),
            i + 1 >= n,
        ))
        .separator()
        .item(item(
            "lyrics_editor.copy_timing",
            "ClipboardIcon",
            |e, _, _, cx| e.copy_timing(cx),
            false,
        ))
        .item(item(
            "lyrics_editor.paste_timing",
            "ClipboardPasteIcon",
            |e, _, _, cx| e.paste_timing(cx),
            !has_copy,
        ))
        .item(
            item(
                "lyrics_editor.clear_timing",
                "Eraser01Icon",
                |e, _, _, cx| e.clear_line(cx),
                false,
            )
            .danger(true),
        )
        .item(item("lyrics_editor.resplit", "TextFontIcon", |e, _, _, cx| e.resplit(cx), false))
        .item(item(
            "lyrics_editor.join",
            "ArrowDownRight01Icon",
            |e, _, _, cx| e.join_next(cx),
            i + 1 >= n,
        ))
        .separator()
        .item(
            item(
                "lyrics_editor.delete_line",
                "Delete02Icon",
                |e, _, _, cx| e.remove_line(cx),
                n < 2,
            )
            .danger(true),
        );
    m
}
