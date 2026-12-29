//! The review page's drawing: the header, the queue, the open submission and its views.

use std::rc::Rc;

use gpui::{
    div, img, list, prelude::*, px, AnyElement, App, Context, Div, ElementId, FontWeight, Hsla,
    SharedString, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::Input;
use gpui_component::skeleton::Skeleton;
use gpui_component::switch::Switch;
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon};
use limusic_core::limusic::QueueItem;
use limusic_core::lyrics::{LyricLine, Lyrics};

use super::model::{self, Check, Kind};
use super::{Filter, Live, ReviewPage, Row, Verdict, View};
use crate::i18n::{t, tf};
use crate::theme;
use crate::ui::hover::{self, Draw};
use crate::ui::lyrics::{LyricsView, Prefs};
use crate::ui::stats::Dates;
use crate::ui::tracks::Hi;
use crate::ui::widgets::{button, error_state, ghost, icon, icon_button};
use crate::ui::{bar, covers, motion, nav, skeleton};

/// The queue's column beside the open one.
const QUEUE_W: f32 = 320.;
const PRESETS: [&str; 4] = [
    "review.preset_timing",
    "review.preset_words",
    "review.preset_missing",
    "review.preset_wrong_song",
];

/// A cover for a queue row, which carries only the video id: YouTube's thumbnail for it, its
/// middle square (the whole cover, for a song).
fn cover_of(video_id: &str, side: f32, radius: gpui::Pixels, cx: &App) -> AnyElement {
    let ok = video_id.len() == 11
        && video_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    let (bg, fg) = (cx.theme().muted, cx.theme().muted_foreground);
    let frame = div().size(px(side)).flex_none().rounded(radius).overflow_hidden().bg(bg);
    if !ok {
        return frame.into_any_element();
    }
    let src = covers::net(format!("https://i.ytimg.com/vi/{video_id}/mqdefault.jpg"));
    frame
        .child(
            img(src)
                .size(px(side))
                .aspect_ratio(1.)
                .rounded(radius)
                .object_fit(gpui::ObjectFit::Cover)
                .with_fallback(move || {
                    div()
                        .size(px(side))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("MusicNote01Icon").size(px(side * 0.4)).text_color(fg))
                        .into_any_element()
                }),
        )
        .into_any_element()
}

/// The kind as a shape as well as a word.
fn kind_pill(item: &QueueItem, cx: &App) -> Div {
    let theme = cx.theme();
    let (glyph, text, ink, wash) = match item.kind.as_str() {
        "new" => ("Add01Icon", t("review.kind_new"), theme.foreground, theme.primary.opacity(0.16)),
        "reported" => (
            "Flag02Icon",
            tf("review.kind_reported_n", &[("count", &item.reports.to_string())]),
            theme.danger,
            theme.danger.opacity(0.14),
        ),
        _ => ("PencilEdit02Icon", t("review.kind_edit"), theme.muted_foreground, theme.muted),
    };
    div()
        .flex_none()
        .h(px(20.))
        .px_2()
        .flex()
        .items_center()
        .gap_1()
        .rounded_full()
        .bg(wash)
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink)
        .child(icon(glyph).size(px(12.)).text_color(ink))
        .child(text)
}

fn chip(text: String, tone: Hsla) -> Div {
    div()
        .flex_none()
        .px(px(8.))
        .py(px(1.))
        .rounded_full()
        .bg(tone.opacity(0.12))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tone)
        .child(text)
}

fn singer(agent: &str) -> String {
    if agent == "v1000" {
        t("lyrics_editor.singer_all")
    } else {
        let n = agent.get(1..).and_then(|n| n.parse::<u32>().ok()).unwrap_or(1);
        tf("lyrics_editor.singer_n", &[("n", &n.to_string())])
    }
}

/// "1:02.35": a line's start as a reviewer checks it.
fn stamp(ms: Option<u64>) -> String {
    let Some(ms) = ms else { return String::new() };
    let s = ms as f64 / 1000.;
    format!("{}:{:05.2}", (s / 60.).floor() as u64, s % 60.)
}

fn clock(secs: f64) -> String {
    let s = secs.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn secs_label(ms: i64) -> String {
    format!("{:.2}", ms.unsigned_abs() as f64 / 1000.)
}

/// The small kbd chip beside a key's meaning.
fn kbd(key: &str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .h(px(22.))
        .min_w(px(22.))
        .px(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_b_2()
        .border_color(theme.border)
        .bg(theme.muted)
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(key.to_owned())
}

impl Render for ReviewPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        hover::follow_list(&self.queue);
        hover::follow_list(&self.lines);
        let wide = Self::wide(window, cx);
        let theme = cx.theme().clone();
        let body: AnyElement = if !self.allowed {
            self.room("LockIcon", t("review.not_allowed_title"), t("review.not_allowed"), None, cx)
        } else if self.loading {
            div()
                .flex_1()
                .px_6()
                .flex()
                .flex_col()
                .children((0..6).map(|_| skeleton::row(true)))
                .into_any_element()
        } else if let Some(e) = self.load_error.clone() {
            let me = cx.entity().downgrade();
            div()
                .px_6()
                .child(error_state("review-error", &e, cx, move |_, cx| {
                    let _ = me.update(cx, |p, cx| p.retry(cx));
                }))
                .into_any_element()
        } else if self.items.is_empty() && self.open.is_none() {
            self.room("TaskDone01Icon", t("review.empty_title"), t("review.empty"), None, cx)
        } else if wide {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .border_t_1()
                .border_color(theme.border)
                .child(
                    div()
                        .w(px(QUEUE_W))
                        .flex_none()
                        .h_full()
                        .border_r_1()
                        .border_color(theme.border)
                        .child(self.queue_column(cx)),
                )
                .child(div().flex_1().min_w_0().h_full().child(match self.open {
                    Some(_) => self.detail(true, cx),
                    None => self.pick(cx),
                }))
                .into_any_element()
        } else if self.open.is_some() {
            div()
                .flex_1()
                .min_h_0()
                .border_t_1()
                .border_color(theme.border)
                .child(self.detail(false, cx))
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .border_t_1()
                .border_color(theme.border)
                .child(self.queue_column(cx))
                .into_any_element()
        };
        div()
            .id("review")
            .size_full()
            .flex()
            .flex_col()
            .capture_action(cx.listener(|this, _: &gpui_component::input::Escape, _, cx| {
                if this.escape(cx) {
                    cx.stop_propagation();
                }
            }))
            .when(wide || self.open.is_none(), |d| d.child(self.header(window, cx)))
            // Narrow with one open, the header is gone: the pending decision shows on its own.
            .when(!wide && self.open.is_some(), |d| {
                d.children(
                    self.undo_pill(window, cx)
                        .map(|p| div().flex_none().px_6().pt_3().flex().child(p)),
                )
            })
            .children(self.notice_strip(cx))
            .child(body)
    }
}

impl ReviewPage {
    fn header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let waiting = (self.allowed && !self.loading && !self.items.is_empty()).then(|| {
            tf(
                "review.waiting",
                &[("count", &model::waiting_label(self.items.len(), self.next.is_some()))],
            )
        });
        let undo = self.undo_pill(window, cx);
        div()
            .flex_none()
            .px_6()
            .pt_5()
            .pb_4()
            .flex()
            .items_center()
            .gap_3()
            .child(icon_button(
                "review-back",
                "ArrowLeft01Icon",
                18.,
                t("common.back"),
                theme.foreground,
                cx,
                |_, _, cx| {
                    nav::back(cx);
                },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_family(theme::heading())
                            .text_size(px(24.))
                            .font_weight(FontWeight::BOLD)
                            .child(t("review.title")),
                    )
                    .children(
                        waiting.map(|w| div().truncate().text_sm().text_color(muted).child(w)),
                    ),
            )
            .children(undo)
            .when(self.lead, |d| {
                d.child(
                    button("review-team")
                        .outline()
                        .icon(Icon::new(Hi("UserGroupIcon")))
                        .label(t("team.title"))
                        .h(px(36.))
                        .px_3()
                        .flex_none()
                        .on_click(|_, _, cx| nav::go(nav::Page::Team, cx)),
                )
            })
    }

    /// A decision in its undo window, with Undo.
    fn undo_pill(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let theme = cx.theme().clone();
        self.undo_label().map(|label| {
            let fade = motion::arrive(
                ("review-undo", cx.entity_id()),
                &self.pending_gen,
                motion::normal(cx),
                &motion::enter(cx),
                window,
                cx,
            );
            div()
                .max_w(px(420.))
                .min_w_0()
                .opacity(fade)
                .h(px(36.))
                .pl_4()
                .pr_1()
                .flex()
                .items_center()
                .gap_3()
                .rounded(theme::radius_4xl())
                .bg(theme.foreground.opacity(0.06))
                .child(icon("Tick02Icon").size(px(15.)).text_color(theme.success))
                .child(div().min_w_0().truncate().text_sm().child(label))
                .child(
                    div().flex_none().child(bar::hint(
                        "review-undo-hint",
                        t("review.undo"),
                        Some("secondary-z"),
                        button("review-undo")
                            .custom(ghost(theme.primary, cx))
                            .label(t("review.undo"))
                            .h(px(28.))
                            .px_3()
                            .on_click(cx.listener(|this, _, window, cx| this.undo(window, cx))),
                    )),
                )
        })
    }

    fn notice_strip(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = self.notice.clone()?;
        let theme = cx.theme().clone();
        Some(
            div()
                .px_6()
                .pb_3()
                .child(
                    notice(theme.warning, "InformationCircleIcon", text, cx).child(
                        button("review-notice-close")
                            .custom(ghost(theme.foreground, cx))
                            .label(t("common.close"))
                            .h(px(28.))
                            .px_3()
                            .flex_none()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.notice = None;
                                cx.notify();
                            })),
                    ),
                )
                .into_any_element(),
        )
    }

    /// A whole-page state: an icon, a line, a sentence, maybe a button.
    fn room(
        &self,
        glyph: &'static str,
        title: String,
        body: String,
        action: Option<AnyElement>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        div()
            .flex_1()
            .px_6()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .mb_1()
                    .size(px(48.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::radius_lg())
                    .bg(theme.muted)
                    .child(icon(glyph).size(px(22.)).text_color(theme.foreground)),
            )
            .child(
                div()
                    .w_full()
                    .text_center()
                    .font_family(theme::heading())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .w_full()
                    .text_center()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(body),
            )
            .children(action.map(|a| div().mt_3().child(a)))
            .into_any_element()
    }

    // --- The queue ----------------------------------------------------------------------------

    fn queue_column(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let count = |f: Filter| self.items.iter().filter(|i| f.takes(&i.kind)).count();
        let chips = [
            (Filter::All, "review.filter_all"),
            (Filter::New, "review.kind_new"),
            (Filter::Edit, "review.filter_edits"),
            (Filter::Reported, "review.kind_reported"),
        ]
        .into_iter()
        .filter(|(f, _)| *f == Filter::All || *f == self.filter || count(*f) > 0)
        .map(|(f, key)| {
            crate::ui::widgets::chip(
                SharedString::from(format!("review-filter-{key}")),
                format!("{} {}", t(key), count(f)),
                self.filter == f,
                cx,
            )
            .h(px(28.))
            .px_3()
            .on_click(cx.listener(move |this, _, _, cx| this.set_filter(f, cx)))
        });
        let empty = self.visible().is_empty();
        let muted = cx.theme().muted_foreground;
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div().flex_none().px_3().pt_3().pb_2().flex().flex_wrap().gap_1p5().children(chips),
            )
            .child(if empty {
                div()
                    .px_4()
                    .py_6()
                    .text_sm()
                    .text_color(muted)
                    .child(t("review.filter_none"))
                    .into_any_element()
            } else {
                list(self.queue.clone(), cx.processor(|this, ix, _, cx| this.queue_row(ix, cx)))
                    .flex_1()
                    .px_2()
                    .pb(px(crate::ui::foot(cx) + 8.))
                    .into_any_element()
            })
            .into_any_element()
    }

    fn queue_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let vis = self.visible();
        let Some(&i) = vis.get(ix) else {
            return div()
                .w_full()
                .p_2()
                .child(
                    button("review-more")
                        .outline()
                        .label(t("review.load_more"))
                        .h(px(32.))
                        .px_3()
                        .on_click(cx.listener(|this, _, _, cx| this.load(true, cx))),
                )
                .into_any_element();
        };
        let mut item = self.items[i].clone();
        item.versions = model::versions(&item, &self.items);
        let on = self.open.as_ref().is_some_and(|o| o.revision == item.revision);
        let dates = self.dates();
        let now = chrono::Utc::now().timestamp();
        let key: ElementId = SharedString::from(format!("review-q-{}", item.revision)).into();
        let draw: Draw = {
            let (item, key, dates) = (item.clone(), key.clone(), dates.clone());
            Rc::new(move |look, _, cx| {
                queue_face(&key, &item, on, look.t, &dates, now, cx).into_any_element()
            })
        };
        let face = queue_face(&key, &item, on, 0., &dates, now, cx)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.open_item(item.clone(), cx)));
        div().w_full().py(px(1.)).child(hover::report(face, key, draw)).into_any_element()
    }

    fn dates(&self) -> Dates {
        Dates::new(crate::i18n::current(self.state.db.get_setting("locale").as_deref()))
    }

    /// Before one is open: how much waits, and how the page works.
    fn pick(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let keys = [
            ("A", "review.key_approve"),
            ("R", "review.key_reject"),
            ("E", "review.key_fix"),
            ("↑ ↓", "review.key_next"),
            (if cfg!(target_os = "macos") { "⌘ Z" } else { "Ctrl Z" }, "review.key_undo"),
        ];
        let first = self.visible().first().map(|&i| self.items[i].clone());
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .px_8()
            .pb(px(crate::ui::foot(cx)))
            .child(
                div()
                    .w_full()
                    .max_w(px(440.))
                    .flex()
                    .flex_col()
                    .gap_5()
                    .child(
                        div()
                            .child(
                                div()
                                    .font_family(theme::heading())
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(t("review.pick_title")),
                            )
                            .child(
                                div()
                                    .mt_1()
                                    .text_sm()
                                    .text_color(muted)
                                    .child(t("review.pick_body")),
                            ),
                    )
                    .children(first.map(|f| {
                        button("review-start")
                            .primary()
                            .icon(Icon::new(Hi("PlayIcon")))
                            .label(t("review.start_oldest"))
                            .h(px(40.))
                            .px_4()
                            .self_start()
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.open_item(f.clone(), cx)),
                            )
                    }))
                    .child(
                        div()
                            .p_4()
                            .rounded(theme::radius_xl())
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme::extra(cx).card)
                            .grid()
                            .grid_cols(2)
                            .gap_x_4()
                            .gap_y_2p5()
                            .children(keys.into_iter().map(|(k, what)| {
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(kbd(k, cx))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .text_color(muted)
                                            .child(t(what)),
                                    )
                            })),
                    )
                    .child(div().text_xs().text_color(muted).child(t("review.lines_hint"))),
            )
            .into_any_element()
    }

    // --- One submission -----------------------------------------------------------------------

    fn detail(&mut self, wide: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(open) = self.open.clone() else { return div().into_any_element() };
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let dates = self.dates();
        let now = chrono::Utc::now().timestamp();
        let reported = open.kind == "reported";
        let author = open.author.clone();
        let who = div()
            .min_w_0()
            .flex()
            .items_center()
            .gap_1p5()
            .text_color(theme.foreground)
            .child(
                div()
                    .size(px(20.))
                    .flex_none()
                    .rounded_full()
                    .bg(theme.muted)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .map(|d| match author.as_deref().and_then(|a| a.chars().next()) {
                        Some(c) => d.child(c.to_uppercase().to_string()),
                        None => d.child(icon("UserIcon").size(px(12.)).text_color(muted)),
                    }),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(author.clone().unwrap_or_else(|| t("review.anonymous"))),
            );
        let record = self.detail.as_ref().and_then(|d| d.author_record.as_ref()).map(|r| {
            tf(
                "review.record",
                &[("approved", &r.approved.to_string()), ("rejected", &r.rejected.to_string())],
            )
        });
        let sent =
            tf("review.sent_ago", &[("when", &crate::ui::bell::ago(open.created_at, now, &dates))]);
        let can = self.can_decide();
        let can_fix = self.can_fix(cx);
        let on_song = self.on_song(cx);
        let fix_label = t(if reported { "review.fix_live" } else { "review.fix" });
        let fix = bar::hint(
            "review-fix-hint",
            if on_song { fix_label.clone() } else { t("review.fix_wait") },
            Some("e"),
            button("review-fix")
                .outline()
                .icon(Icon::new(Hi("PencilEdit02Icon")))
                .label(fix_label)
                .h(px(36.))
                .px_3()
                .disabled(!can_fix)
                .when(!can_fix, |b| b.cursor_default())
                .on_click(cx.listener(|this, _, _, cx| this.fix(cx))),
        );
        let reject_label = t(if reported { "review.take_down" } else { "review.reject" });
        let reject = bar::hint(
            "review-reject-hint",
            reject_label.clone(),
            Some("r"),
            button("review-reject")
                .map(|b| if reported { b.danger() } else { b.outline() })
                .icon(Icon::new(Hi(if reported { "Delete02Icon" } else { "Cancel01Icon" })))
                .label(reject_label)
                .h(px(36.))
                .px_3()
                .disabled(!can || self.rejecting)
                .on_click(cx.listener(|this, _, window, cx| this.open_reject(window, cx))),
        );
        let approve_label = t(if reported { "review.keep_live" } else { "review.approve" });
        let approve = bar::hint(
            "review-approve-hint",
            approve_label.clone(),
            Some("a"),
            button("review-approve")
                .primary()
                .icon(Icon::new(Hi("Tick02Icon")))
                .label(approve_label)
                .h(px(36.))
                .px_3()
                .disabled(!can)
                .on_click(
                    cx.listener(|this, _, window, cx| this.decide(Verdict::Approve, window, cx)),
                ),
        );
        let head = div()
            .flex_none()
            .px_6()
            .pt_4()
            .pb_3()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_4()
            .gap_y_3()
            .when(!wide, |d| {
                d.child(icon_button(
                    "review-close",
                    "ArrowLeft01Icon",
                    18.,
                    t("common.back"),
                    theme.foreground,
                    cx,
                    cx.listener(|this, _, _, cx| this.close(cx)),
                ))
            })
            .child(div().flex_none().rounded(theme::radius_lg()).shadow_lg().child(cover_of(
                &open.video_id,
                if wide { 76. } else { 56. },
                theme::radius_lg(),
                cx,
            )))
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .child(
                        div()
                            .truncate()
                            .font_family(theme::heading())
                            .text_size(px(22.))
                            .font_weight(FontWeight::BOLD)
                            .child(open.title.clone()),
                    )
                    .child(div().truncate().text_sm().text_color(muted).child(
                        match open.duration {
                            Some(d) if d > 0. => format!("{}  ·  {}", open.artist, clock(d)),
                            _ => open.artist.clone(),
                        },
                    ))
                    .child(
                        div()
                            .mt_2()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x_2p5()
                            .gap_y_1()
                            .text_size(px(13.))
                            .text_color(muted)
                            .child(kind_pill(&open, cx))
                            .child(who)
                            .children(record.map(|r| div().flex_none().child(r)))
                            .child(div().flex_none().child(sent)),
                    ),
            )
            .child(
                // Not flex_none: alone on its line in a narrow window, it wraps its buttons.
                div()
                    .max_w_full()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(fix)
                    .child(reject)
                    .child(approve),
            );
        div()
            .size_full()
            .flex()
            .flex_col()
            .pb(px(crate::ui::foot(cx) + 12.))
            .child(head)
            .children(self.reject_panel(reported, cx))
            .children(self.notes(&open, cx))
            .child(self.tabs(&open, cx))
            .child(
                div()
                    .mx_6()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .rounded(theme::radius_xl())
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme::extra(cx).card)
                    .child(self.content(cx)),
            )
            .into_any_element()
    }

    fn reject_panel(&mut self, reported: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.rejecting {
            return None;
        }
        let theme = cx.theme().clone();
        let now = self.reason.read(cx).value().to_string();
        let chips = PRESETS.iter().map(|&key| {
            let on = model::has_sentence(&now, &t(key));
            crate::ui::widgets::chip(
                SharedString::from(format!("review-preset-{key}")),
                t(key),
                on,
                cx,
            )
            .h(px(28.))
            .px_3()
            .on_click(cx.listener(move |this, _, window, cx| this.toggle_preset(key, window, cx)))
        });
        let go = t(if reported { "review.take_down" } else { "review.reject" });
        Some(
            div()
                .mx_6()
                .mb_3()
                .p_3()
                .flex()
                .flex_col()
                .gap_2p5()
                .rounded(theme::radius_xl())
                .border_1()
                .border_color(theme.danger.opacity(0.3))
                .bg(theme.danger.opacity(0.05))
                .child(div().flex().flex_wrap().gap_1p5().children(chips))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(
                            Input::new(&self.reason).min_h(px(36.)).rounded(theme::radius_4xl()),
                        ))
                        .child(
                            button("review-reject-cancel")
                                .custom(ghost(theme.foreground, cx))
                                .label(t("common.cancel"))
                                .h(px(36.))
                                .px_3()
                                .flex_none()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.escape(cx);
                                })),
                        )
                        .child(
                            button("review-reject-go")
                                .danger()
                                .icon(Icon::new(Hi("Cancel01Icon")))
                                .label(go)
                                .h(px(36.))
                                .px_3()
                                .flex_none()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.decide(Verdict::Reject, window, cx)
                                })),
                        ),
                )
                .into_any_element(),
        )
    }

    /// What to know before deciding: who else has it, why it is here, the sender's note, and what
    /// is worth a look.
    fn notes(&mut self, open: &QueueItem, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let mut out = Vec::new();
        let dates = self.dates();
        let now = chrono::Utc::now().timestamp();
        let wrap = |el: Div| div().flex_none().px_6().pb_2p5().child(el).into_any_element();
        if let Some(c) = &self.taken {
            let when = crate::ui::bell::ago(c.since, now, &dates);
            out.push(wrap(notice(
                theme.primary,
                "ViewIcon",
                tf("review.taken", &[("name", &c.by), ("when", &when)]),
                cx,
            )));
        }
        // By the queue's own row: the one opened keeps the count it was opened with.
        let row = self.items.iter().find(|i| i.revision == open.revision).unwrap_or(open);
        let versions = model::versions(row, &self.items);
        if versions > 1 {
            out.push(wrap(notice(
                theme.warning,
                "Copy01Icon",
                tf("review.versions_hint", &[("count", &versions.to_string())]),
                cx,
            )));
        }
        if open.kind == "reported" {
            out.push(wrap(notice(
                theme.danger,
                "Flag02Icon",
                tf("review.reported_hint", &[("count", &open.reports.to_string())]),
                cx,
            )));
        }
        if let Some(note) = self.detail.as_ref().and_then(|d| d.note.clone()) {
            out.push(wrap(
                div()
                    .px_3()
                    .py_2()
                    .rounded(theme::radius_lg())
                    .bg(theme.muted.opacity(0.5))
                    .text_size(px(13.5))
                    .child(div().text_color(theme.muted_foreground).child(t("review.note")))
                    .child(div().child(note)),
            ));
        }
        if !self.checks.is_empty() && self.detail_error.is_none() {
            let rows = self.checks.clone().into_iter().enumerate().map(|(k, c)| {
                let line = c.line();
                let text = match &c {
                    Check::LateStart { ms, .. } => {
                        tf("review.check_late_start", &[("time", &clock(*ms as f64 / 1000.))])
                    }
                    Check::Gap { line, ms } => tf(
                        "review.check_gap",
                        &[
                            ("secs", &((*ms + 500) / 1000).to_string()),
                            ("n", &(line + 1).to_string()),
                        ],
                    ),
                    Check::Flat { line, word } => {
                        tf("review.check_flat", &[("word", word), ("n", &(line + 1).to_string())])
                    }
                    Check::PastEnd { line } => {
                        tf("review.check_past_end", &[("n", &(line + 1).to_string())])
                    }
                };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().text_size(px(13.)).child(text))
                    .child(
                        button(SharedString::from(format!("review-check-{k}")))
                            .custom(ghost(theme.foreground, cx))
                            .label(tf("review.check_go", &[("n", &(line + 1).to_string())]))
                            .icon(Icon::new(Hi("ArrowRight01Icon")))
                            .h(px(26.))
                            .px_2()
                            .flex_none()
                            .on_click(cx.listener(move |this, _, _, cx| this.go_to_line(line, cx))),
                    )
            });
            out.push(wrap(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .rounded(theme::radius_lg())
                    .border_1()
                    .border_color(theme.warning.opacity(0.3))
                    .bg(theme.warning.opacity(0.06))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.warning)
                            .child(icon("Search01Icon").size(px(13.)).text_color(theme.warning))
                            .child(t("review.checks_title").to_uppercase()),
                    )
                    // A short window keeps room for the lines: past three, the list scrolls.
                    .child(
                        div()
                            .id("review-checks")
                            .max_h(px(104.))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .children(rows),
                    ),
            ));
        }
        out
    }

    fn tabs(&mut self, open: &QueueItem, cx: &mut Context<Self>) -> AnyElement {
        let edit = open.kind == "edit";
        let n = self.changes.len() + self.renames.len();
        let mut views =
            vec![(View::Lines, t("review.view_lines")), (View::Player, t("review.view_player"))];
        if edit {
            let changes = match self.current {
                Live::Some(_) if self.detail.is_some() => format!("{}  {n}", t("review.changes")),
                _ => t("review.changes"),
            };
            views.push((View::Changes, changes));
            views.push((View::Current, t("review.current")));
        }
        let at = views.iter().position(|(v, _)| *v == self.view).unwrap_or(0);
        let ids: Vec<View> = views.iter().map(|(v, _)| *v).collect();
        let prefs = cx.try_global::<Prefs>().copied();
        let can_read = self.view != View::Changes
            && (self.readings.iter().any(|r| r.iter().any(Option::is_some))
                || self.lyric().is_some_and(|l| l.lines.iter().any(|l| l.romanized.is_some())));
        let romanized = prefs.is_some_and(|p| p.romanized);
        let muted = cx.theme().muted_foreground;
        div()
            .flex_none()
            .px_6()
            .pb_3()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_4()
            .gap_y_2()
            .child(
                TabBar::new("review-views")
                    .segmented()
                    .max_w_full()
                    .selected_index(at)
                    .on_click(cx.listener(move |this, ix: &usize, _, cx| {
                        if let Some(v) = ids.get(*ix) {
                            this.set_view(*v, cx);
                        }
                    }))
                    .children(views.into_iter().map(|(_, l)| Tab::new().label(l))),
            )
            .when(can_read, |d| {
                d.child(
                    div()
                        .id("review-romanize")
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(13.))
                        .text_color(muted)
                        .tooltip(|window, cx| {
                            gpui_component::tooltip::Tooltip::new(t("lyrics.romanize_hint"))
                                .build(window, cx)
                        })
                        .child(Switch::new("review-romanize-switch").checked(romanized).on_click(
                            |on: &bool, _, cx| {
                                let st = nav::state(cx);
                                let mut p = cx
                                    .try_global::<Prefs>()
                                    .copied()
                                    .unwrap_or_else(|| Prefs::load(&st.db));
                                p.romanized = *on;
                                p.save(&st.db);
                                cx.set_global(p);
                            },
                        ))
                        .child(t("lyrics.romanize")),
                )
            })
            .into_any_element()
    }

    fn content(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let say =
            |text: String| div().p_6().text_sm().text_color(muted).child(text).into_any_element();
        if let Some(e) = self.detail_error.clone() {
            return div()
                .p_4()
                .child(notice(theme.primary, "InformationCircleIcon", e, cx))
                .into_any_element();
        }
        let waiting_current = matches!(self.view, View::Changes | View::Current)
            && matches!(self.current, Live::Loading);
        let Some(d) = self.detail.clone().filter(|_| !waiting_current) else {
            return div()
                .p_6()
                .flex()
                .flex_col()
                .gap_3p5()
                .children([0.6, 0.78, 0.52, 0.7].map(|w| {
                    Skeleton::new().h(px(22.)).w(gpui::relative(w)).rounded(theme::radius_md())
                }))
                .into_any_element();
        };
        if d.instrumental && self.view != View::Current {
            return say(t("review.instrumental"));
        }
        match self.view {
            View::Changes => self.changes_pane(cx),
            View::Player => {
                if self.shown.is_none() {
                    return say(t("review.no_lyrics"));
                }
                if self.player.is_none() {
                    let models = crate::ui::Models {
                        playback: self.models.playback.clone(),
                        queue: self.models.queue.clone(),
                        lyrics: self.player_lyrics.clone(),
                        library: self.models.library.clone(),
                    };
                    let st = self.state.clone();
                    self.player = Some(cx.new(|cx| LyricsView::preview(st, &models, cx)));
                }
                match self.player.clone() {
                    Some(p) => div().flex_1().min_h_0().pt_2().child(p).into_any_element(),
                    None => say(t("review.no_lyrics")),
                }
            }
            View::Current if self.shown_current.is_none() => say(t("review.no_current")),
            View::Lines if self.shown.is_none() => say(t("review.no_lyrics")),
            _ => list(self.lines.clone(), cx.processor(|this, ix, _, cx| this.line_row(ix, cx)))
                .flex_1()
                .p_2()
                .into_any_element(),
        }
    }

    // --- The lines ----------------------------------------------------------------------------

    fn line_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix).copied() else { return div().into_any_element() };
        match row {
            Row::Gone(k) => {
                let Some(c) = self.changes.get(k) else { return div().into_any_element() };
                gone_row(c, cx).into_any_element()
            }
            Row::Line(i) => {
                let Some(lyric) = self.lyric().cloned() else { return div().into_any_element() };
                let Some(line) = lyric.lines.get(i).cloned() else {
                    return div().into_any_element();
                };
                let mark = (self.view == View::Lines)
                    .then(|| self.changes.iter().find(|c| c.at == i && c.kind != Kind::Removed))
                    .flatten()
                    .cloned();
                let lit = (self.lit.0 == Some(i)).then_some(self.lit.1);
                let readings = (self.view == View::Lines)
                    .then(|| self.readings.get(i).cloned())
                    .flatten()
                    .unwrap_or_default();
                let romanized = cx.try_global::<Prefs>().is_some_and(|p| p.romanized);
                let voices = voices(&lyric);
                let brk = break_secs(&lyric, i);
                let face = Rc::new(LineFace {
                    n: i + 1,
                    line,
                    lit,
                    mark,
                    readings,
                    romanized,
                    agent: voices.then(|| agent_label(&lyric, i)),
                    brk,
                });
                let key: ElementId =
                    SharedString::from(format!("review-l-{}-{i}", self.view as u8)).into();
                let draw: Draw = {
                    let (face, key) = (face.clone(), key.clone());
                    Rc::new(move |look, _, cx| face.draw(&key, look.t, cx).into_any_element())
                };
                let el = face
                    .draw(&key, 0., cx)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.play_line(i, cx)));
                div().w_full().child(hover::report(el, key, draw)).into_any_element()
            }
        }
    }

    fn changes_pane(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        if self.changes.is_empty() && self.renames.is_empty() {
            let text = if matches!(self.current, Live::Some(_)) {
                t("review.no_changes")
            } else {
                t("review.no_current")
            };
            return div().p_6().text_sm().text_color(muted).child(text).into_any_element();
        }
        let summary = summary(&self.changes, !self.renames.is_empty());
        let renames = self.renames.iter().map(|r| {
            div()
                .w_full()
                .px_3()
                .py_2()
                .flex()
                .items_baseline()
                .gap_3()
                .child(div().w(px(28.)).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .gap_x_2()
                        .child(div().text_color(muted).child(singer(&r.agent)))
                        .children(
                            r.old.clone().map(|o| div().text_color(muted).line_through().child(o)),
                        )
                        .children(r.name.clone().map(|n| {
                            div()
                                .px_1()
                                .rounded(theme::radius_sm())
                                .bg(theme.primary.opacity(0.2))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(n)
                        })),
                )
                .child(
                    div().flex_none().text_xs().text_color(muted).child(t("review.change_renamed")),
                )
                .into_any_element()
        });
        let changes = self.changes.clone().into_iter().enumerate().map(|(k, c)| {
            let key: ElementId = SharedString::from(format!("review-c-{k}")).into();
            let c = Rc::new(c);
            let draw: Draw = {
                let (c, key) = (c.clone(), key.clone());
                Rc::new(move |look, _, cx| change_face(&key, &c, look.t, cx).into_any_element())
            };
            let at = c.at;
            let gone = c.kind == Kind::Removed;
            let el = change_face(&key, &c, 0., cx).when(!gone, |d| {
                d.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.go_to_line(at, cx)))
            });
            hover::report(el, key, draw).into_any_element()
        });
        div()
            .id("review-changes")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .text_sm()
            .child(div().px_3().pt_2().pb_3().text_size(px(13.)).text_color(muted).child(summary))
            .children(renames)
            .children(changes)
            .into_any_element()
    }
}

/// "3 reworded, 1 added, singer names changed".
fn summary(changes: &[model::Change], renamed: bool) -> String {
    let count = |f: fn(&Kind) -> bool| changes.iter().filter(|c| f(&c.kind)).count();
    let mut parts: Vec<String> = [
        (count(|k| matches!(k, Kind::Reworded(_))), "review.sum_reworded"),
        (count(|k| matches!(k, Kind::Retimed(_))), "review.sum_retimed"),
        (count(|k| *k == Kind::Added), "review.sum_added"),
        (count(|k| *k == Kind::Removed), "review.sum_removed"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, key)| tf(key, &[("count", &n.to_string())]))
    .collect();
    if renamed {
        parts.push(t("review.sum_renamed"));
    }
    parts.join(", ")
}

fn kind_label(k: &Kind) -> String {
    match k {
        Kind::Reworded(_) => t("review.change_reworded"),
        Kind::Added => t("review.change_added"),
        Kind::Removed => t("review.change_removed"),
        Kind::Retimed(Some(ms)) => tf(
            if *ms > 0 { "review.change_later" } else { "review.change_earlier" },
            &[("secs", &secs_label(*ms))],
        ),
        Kind::Retimed(None) => t("review.change_words"),
    }
}

fn kind_tone(k: &Kind, cx: &App) -> Hsla {
    let theme = cx.theme();
    match k {
        Kind::Removed => theme.danger,
        Kind::Retimed(_) => theme.warning,
        _ => theme.primary,
    }
}

fn change_face(key: &ElementId, c: &model::Change, lit: f32, cx: &App) -> gpui::Stateful<Div> {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let base = theme.background.blend(theme::extra(cx).card).blend(theme.accent.opacity(lit));
    let text = match &c.kind {
        Kind::Reworded(old) => div()
            .flex()
            .flex_col()
            .child(div().text_color(muted).line_through().child(old.clone()))
            .child(ins(c.text.clone(), cx)),
        Kind::Added => div().child(ins(c.text.clone(), cx)),
        Kind::Removed => div().text_color(muted).line_through().child(c.text.clone()),
        Kind::Retimed(_) => div().child(c.text.clone()),
    };
    div()
        .id(key.clone())
        .w_full()
        .px_3()
        .py_2()
        .flex()
        .items_start()
        .gap_3()
        .rounded(theme::radius_lg())
        .bg(base)
        .child(
            div()
                .w(px(28.))
                .flex_none()
                .pt(px(2.))
                .flex()
                .justify_end()
                .text_xs()
                .text_color(muted)
                .child(c.n.to_string()),
        )
        .child(div().flex_1().min_w_0().child(text))
        .child(chip(kind_label(&c.kind), kind_tone(&c.kind, cx)))
}

fn ins(text: String, cx: &App) -> Div {
    let theme = cx.theme();
    div().flex().child(
        div()
            .px_1()
            .rounded(theme::radius_sm())
            .bg(theme.primary.opacity(0.2))
            .font_weight(FontWeight::SEMIBOLD)
            .child(text),
    )
}

/// Two singers or more: each line says whose it is.
fn voices(l: &Lyrics) -> bool {
    let mut first: Option<&str> = None;
    l.lines.iter().filter(|x| !model::is_break(x)).any(|x| {
        let a = x.agent.as_deref().unwrap_or("v1");
        *first.get_or_insert(a) != a
    })
}

fn agent_label(l: &Lyrics, i: usize) -> String {
    let a = l.lines[i].agent.clone().unwrap_or_else(|| "v1".into());
    l.singers.get(&a).filter(|n| !n.trim().is_empty()).cloned().unwrap_or_else(|| singer(&a))
}

/// A break's length, to its next line or its own end.
fn break_secs(l: &Lyrics, i: usize) -> Option<String> {
    let line = l.lines.get(i)?;
    if !model::is_break(line) {
        return None;
    }
    let from = line.time_ms.unwrap_or(0);
    let to = l.lines.get(i + 1).and_then(|n| n.time_ms).or(line.end_time_ms).unwrap_or(from);
    Some(format!("{:.1}", to.saturating_sub(from) as f64 / 1000.))
}

/// One line of the lines list, as its rest face and its lit copy both draw it.
struct LineFace {
    n: usize,
    line: LyricLine,
    /// The line being sung, and how many of its words have begun.
    lit: Option<usize>,
    mark: Option<model::Change>,
    readings: Vec<Option<String>>,
    romanized: bool,
    agent: Option<String>,
    brk: Option<String>,
}

impl LineFace {
    fn draw(&self, key: &ElementId, hover_t: f32, cx: &App) -> gpui::Stateful<Div> {
        let theme = cx.theme();
        let (muted, fg, primary) = (theme.muted_foreground, theme.foreground, theme.primary);
        let lit = self.lit.is_some();
        let base = theme
            .background
            .blend(theme::extra(cx).card)
            .blend(if lit { primary.opacity(0.1) } else { theme.transparent })
            .blend(theme.accent.opacity(hover_t));
        let words = self.line.words.clone().unwrap_or_default();
        let begun = self.lit.unwrap_or(usize::MAX);
        let body: AnyElement = if let Some(secs) = &self.brk {
            div()
                .pt(px(2.))
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(13.))
                .text_color(muted)
                .child(icon("MusicNote01Icon").size(px(16.)).text_color(muted))
                .child(tf("review.break", &[("secs", secs)]))
                .into_any_element()
        } else if !words.is_empty() {
            div()
                .flex()
                .flex_wrap()
                .items_end()
                .gap_x(px(3.))
                .gap_y(px(2.))
                .children(words.iter().enumerate().map(|(k, w)| {
                    let ink = if k >= begun { muted } else { fg };
                    div()
                        .flex_none()
                        .px(px(3.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(
                            div()
                                .font_family(theme::heading())
                                .font_weight(FontWeight::BOLD)
                                .text_color(ink)
                                .map(|d| {
                                    if w.bg {
                                        d.text_size(px(16.)).italic().opacity(0.8)
                                    } else {
                                        d.text_size(px(20.))
                                    }
                                })
                                .child(w.text.clone()),
                        )
                        .children(
                            self.readings.get(k).cloned().flatten().filter(|_| self.romanized).map(
                                |r| {
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(muted)
                                        .child(r)
                                },
                            ),
                        )
                }))
                .into_any_element()
        } else {
            div()
                .font_family(theme::heading())
                .text_size(px(20.))
                .font_weight(FontWeight::BOLD)
                .child(self.line.text.clone())
                .into_any_element()
        };
        let old = match &self.mark {
            Some(model::Change { kind: Kind::Reworded(old), .. }) => Some(
                div().mt_1().text_size(px(13.)).text_color(muted).line_through().child(old.clone()),
            ),
            _ => None,
        };
        let roman = self
            .line
            .romanized
            .clone()
            .filter(|_| self.romanized && self.readings.iter().all(Option::is_none));
        div()
            .id(key.clone())
            .relative()
            .w_full()
            .px_3()
            .py_2()
            .flex()
            .items_start()
            .gap_3()
            .rounded(theme::radius_lg())
            .bg(base)
            .children(self.mark.as_ref().map(|m| {
                div()
                    .absolute()
                    .top_1()
                    .bottom_1()
                    .left_0()
                    .w(px(3.))
                    .rounded_full()
                    .bg(kind_tone(&m.kind, cx))
            }))
            .child(
                div()
                    .w(px(28.))
                    .flex_none()
                    .pt(px(5.))
                    .flex()
                    .justify_end()
                    .text_xs()
                    .text_color(muted.opacity(0.8))
                    .child(self.n.to_string()),
            )
            .child(
                div()
                    .w(px(64.))
                    .flex_none()
                    .pt(px(5.))
                    .text_xs()
                    .text_color(if lit { primary } else { muted })
                    .child(stamp(self.line.time_ms)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(body)
                    .children(
                        roman.map(|r| div().mt_1().text_size(px(13.)).text_color(muted).child(r)),
                    )
                    .children(old),
            )
            .children(self.agent.clone().filter(|_| self.brk.is_none()).map(|a| {
                div()
                    .mt_1()
                    .flex_none()
                    .max_w(px(140.))
                    .truncate()
                    .px_2()
                    .rounded_full()
                    .bg(theme.muted)
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(a)
            }))
            .children(
                self.mark
                    .as_ref()
                    .map(|m| div().mt_1().child(chip(kind_label(&m.kind), kind_tone(&m.kind, cx)))),
            )
    }
}

/// A line the edit takes out, where it was.
fn gone_row(c: &model::Change, cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, danger) = (theme.muted_foreground, theme.danger);
    div()
        .relative()
        .w_full()
        .px_3()
        .py_1p5()
        .flex()
        .items_center()
        .gap_3()
        .child(div().absolute().top_1().bottom_1().left_0().w(px(3.)).rounded_full().bg(danger))
        .child(
            div()
                .w(px(28.))
                .flex_none()
                .flex()
                .justify_end()
                .text_xs()
                .text_color(muted.opacity(0.8))
                .child(icon("Remove01Icon").size(px(12.)).text_color(danger)),
        )
        .child(div().w(px(64.)).flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(15.))
                .text_color(muted)
                .line_through()
                .child(c.text.clone()),
        )
        .child(chip(t("review.change_removed"), danger))
}

fn queue_face(
    key: &ElementId,
    item: &QueueItem,
    on: bool,
    lit: f32,
    dates: &Dates,
    now: i64,
    cx: &App,
) -> gpui::Stateful<Div> {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let base = theme
        .background
        .blend(if on { theme.primary.opacity(0.16) } else { theme.transparent })
        .blend(theme.accent.opacity(lit));
    let byline = format!(
        "{} · {}",
        item.author.clone().unwrap_or_else(|| t("review.anonymous")),
        crate::ui::bell::ago(item.created_at, now, dates)
    );
    div()
        .id(key.clone())
        .w_full()
        .p_2()
        .flex()
        .items_center()
        .gap_2p5()
        .rounded(theme::radius_lg())
        .bg(base)
        .child(cover_of(&item.video_id, 44., theme::radius_md(), cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(item.title.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(px(11.5))
                        .text_color(muted)
                        .child(kind_pill(item, cx))
                        .child(div().min_w_0().truncate().child(byline)),
                )
                .when(item.versions > 1, |d| {
                    // The row's own line, like the one naming who has it open.
                    d.child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.warning)
                            .child(icon("Copy01Icon").size(px(13.)).text_color(theme.warning))
                            .child(div().min_w_0().truncate().child(tf(
                                "review.versions",
                                &[("count", &item.versions.to_string())],
                            ))),
                    )
                })
                .children(item.reviewing.clone().map(|by| {
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.primary)
                        .child(icon("ViewIcon").size(px(13.)).text_color(theme.primary))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(tf("review.reviewing", &[("name", &by)])),
                        )
                })),
        )
}

/// A line to know, in its tone: an icon, the words, room for an action after them.
fn notice(tone: Hsla, glyph: &'static str, text: String, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .rounded(theme::radius_lg())
        .border_1()
        .border_color(tone.opacity(0.3))
        .bg(tone.opacity(0.07))
        .child(icon(glyph).size(px(16.)).flex_none().text_color(tone))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(13.))
                .text_color(cx.theme().foreground)
                .child(text),
        )
}
