//! The editor's dialogs: sending (or marking the song instrumental), naming the singers, and
//! discarding the draft.

use gpui::{
    div, prelude::*, px, App, Context, Entity, FontWeight, Subscription, WeakEntity, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _};
use limusic_core::limusic::{self, Submission, Submitted};

use super::model;
use super::{Answer, Editor};
use crate::i18n::{t, tf};
use crate::theme;
use crate::ui::widgets::{self, button};
use crate::ui::{nav, toast};

/// What the service made of a submission, in words (`submitMessage`).
fn answer_of(o: &Submitted, mark: bool) -> Answer {
    let m = if mark { "_mark" } else { "" };
    let a = |title: String, body: String, error: bool| Answer {
        title,
        body,
        error,
        sent: false,
        stale: false,
    };
    match o {
        Submitted::Published { .. } => Answer {
            title: t(&format!("lyrics_editor.sent_published{m}_title")),
            body: t(&format!("lyrics_editor.sent_published{m}")),
            error: false,
            sent: true,
            stale: false,
        },
        Submitted::Pending { .. } => Answer {
            title: t("lyrics_editor.sent_pending_title"),
            body: t(&format!("lyrics_editor.sent_pending{m}")),
            error: false,
            sent: true,
            stale: false,
        },
        Submitted::Failed { code, detail } => match code.as_str() {
            "unauthorized" => a(
                t("lyrics_editor.err_signed_out_title"),
                t(&format!("lyrics_editor.err_signed_out{m}")),
                false,
            ),
            "banned" => a(
                t("lyrics_editor.err_banned_title"),
                t(&format!("lyrics_editor.err_banned{m}")),
                true,
            ),
            "invalid" => match detail {
                Some(d) => a(
                    t(&format!("lyrics_editor.err_invalid{m}_title")),
                    tf(&format!("lyrics_editor.err_invalid_detail{m}"), &[("detail", d)]),
                    true,
                ),
                None => a(
                    t(&format!("lyrics_editor.err_invalid{m}_title")),
                    t(&format!("lyrics_editor.err_invalid{m}")),
                    true,
                ),
            },
            "stale" => Answer {
                stale: true,
                ..a(
                    t(&format!("lyrics_editor.err_stale{m}_title")),
                    t(&format!("lyrics_editor.err_stale{m}")),
                    true,
                )
            },
            "unchanged" => match detail {
                Some(d) => a(
                    t("lyrics_editor.err_unchanged_title"),
                    tf("lyrics_editor.err_copied", &[("source", d)]),
                    false,
                ),
                None => a(
                    t("lyrics_editor.err_unchanged_title"),
                    t(&format!("lyrics_editor.err_unchanged{m}")),
                    false,
                ),
            },
            "rate_limited" => a(
                t("lyrics_editor.err_rate_limited_title"),
                t(&format!("lyrics_editor.err_rate_limited{m}")),
                true,
            ),
            _ => a(
                t("lyrics_editor.err_unavailable_title"),
                t(&format!("lyrics_editor.err_unavailable{m}")),
                true,
            ),
        },
    }
}

impl Editor {
    /// The send dialog, or with `mark` the one that marks the song as having no lyrics.
    pub(super) fn open_send(&mut self, mark: bool, window: &mut Window, cx: &mut Context<Self>) {
        // A word still in the text field counts before readiness is judged.
        self.commit_field(cx);
        if !mark && !model::missing(&self.lines).ready() {
            return;
        }
        self.marking = mark;
        self.answer = None;
        // Who it goes out as, and whether a reviewer checks it first: asked fresh.
        let st = self.state.clone();
        nav::fetch(cx, async move { limusic::me(&st).await }, |this, r, cx| {
            this.account = r.ok().flatten();
            cx.notify();
        });
        let me = cx.entity();
        let body = cx.new(|cx| SendBody::new(me, cx));
        let title =
            t(if mark { "lyrics_editor.send_mark_title" } else { "lyrics_editor.send_title" });
        window.open_dialog(cx, move |dialog, window, cx| {
            widgets::dialog(dialog, window, cx).w(px(460.)).title(title.clone()).child(body.clone())
        });
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let mark = self.marking;
        if self.submitting {
            return;
        }
        self.commit_field(cx);
        if !(mark || model::missing(&self.lines).ready()) {
            return;
        }
        self.flush();
        self.submitting = true;
        self.answer = None;
        let built = if mark { Vec::new() } else { model::build_lines(&self.lines) };
        let singers = if mark {
            Some(Default::default())
        } else {
            self.names.as_ref().map(|n| model::build_singers(n, &built))
        };
        let s = Submission {
            video_id: self.song.video_id.clone(),
            lines: built,
            title: self.song.title.clone(),
            artist: self.song.artists.clone(),
            album: self.song.album.clone(),
            duration: self.song.duration,
            base_revision: self.base_revision,
            singers,
            instrumental: mark,
        };
        let st = self.state.clone();
        let sent_lines = self.lines.clone();
        nav::fetch(cx, async move { limusic::submit(&st, s).await }, move |this, o, cx| {
            this.submitting = false;
            let a = answer_of(&o, mark);
            // It is on the service now: the draft has done its job, unless it changed meanwhile.
            if a.sent && this.lines == sent_lines {
                this.sent = true;
                this.save_gen += 1;
                super::delete_draft(&this.state, &this.song.video_id);
            }
            if a.sent {
                toast::success(cx, a.title.clone());
            }
            this.answer = Some(a);
            cx.notify();
        });
        cx.notify();
    }

    /// "Send mine" after a stale answer: sent on top of what is live now.
    fn keep_mine(&mut self, cx: &mut Context<Self>) {
        if self.submitting {
            return;
        }
        let id = self.song.video_id.clone();
        nav::fetch(cx, async move { limusic::live_revision(&id).await }, |this, r, cx| match r {
            Ok(rev) => {
                this.base_revision = rev;
                this.flush();
                this.submit(cx);
            }
            Err(_) => {
                this.answer = Some(Answer {
                    title: t("lyrics_editor.err_unavailable_title"),
                    body: t("lyrics_editor.err_unavailable"),
                    error: true,
                    sent: false,
                    stale: false,
                });
                cx.notify();
            }
        });
    }
}

/// The send dialog's body: it follows the editor, so the answer shows as it lands.
struct SendBody {
    editor: Entity<Editor>,
    _sub: Subscription,
}

impl SendBody {
    fn new(editor: Entity<Editor>, cx: &mut Context<Self>) -> Self {
        let _sub = cx.observe(&editor, |_, _, cx| cx.notify());
        SendBody { editor, _sub }
    }
}

impl Render for SendBody {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let e = self.editor.read(cx);
        let mark = e.marking;
        let sung = e.lines.iter().filter(|l| !l.words.is_empty()).count();
        let status = limusic::status(&e.state);
        let anonymous = status["signed_in"] != true || status["anonymous"] == true;
        let handle = status["handle"].as_str().map(str::to_owned);
        let trusted = e.account.as_ref().is_some_and(|a| a.trusted);
        let row = |k: String, v: String| {
            div()
                .flex()
                .gap_4()
                .py_2()
                .border_b_1()
                .border_color(theme.border)
                .child(div().w(px(90.)).flex_none().text_sm().text_color(muted).child(k))
                .child(div().flex_1().text_sm().child(v))
        };
        let lines = if mark {
            row(t("lyrics_editor.send_mark_lyrics"), t("lyrics_editor.send_mark_lyrics_value"))
        } else {
            row(
                t("lyrics_editor.send_lines"),
                tf("lyrics_editor.send_lines_value", &[("count", &sung.to_string())]),
            )
        };
        let who = match (&handle, anonymous) {
            (Some(h), false) => format!("@{h}"),
            _ => t("lyrics_editor.send_as_anonymous"),
        };
        let then = match (mark, trusted) {
            (false, true) => t("lyrics_editor.send_then_live"),
            (false, false) => t("lyrics_editor.send_then_review"),
            (true, true) => t("lyrics_editor.send_mark_then_live"),
            (true, false) => t("lyrics_editor.send_mark_then_review"),
        };
        let answer = e.answer.clone();
        let (submitting, sent, stale) = (
            e.submitting,
            answer.as_ref().is_some_and(|a| a.sent),
            answer.as_ref().is_some_and(|a| a.stale),
        );
        let ed = self.editor.downgrade();
        let footer = if sent {
            div().flex().justify_end().child(
                button("send-done")
                    .primary()
                    .label(t("lyrics_editor.done"))
                    .h(px(36.))
                    .px_3()
                    .on_click(|_, window, cx| {
                        window.close_dialog(cx);
                        // A lyric that went out is the way off the page.
                        nav::back(cx);
                    }),
            )
        } else if stale {
            let (a, b) = (ed.clone(), ed.clone());
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    button("stale-load")
                        .outline()
                        .label(t("lyrics_editor.stale_load"))
                        .h(px(36.))
                        .px_3()
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            let _ = a.update(cx, |e, cx| e.discard(cx));
                        }),
                )
                .child(
                    button("stale-keep")
                        .primary()
                        .label(t(if mark {
                            "lyrics_editor.stale_keep_mark"
                        } else {
                            "lyrics_editor.stale_keep"
                        }))
                        .h(px(36.))
                        .px_3()
                        .disabled(submitting)
                        .on_click(move |_, _, cx| {
                            let _ = b.update(cx, |e, cx| e.keep_mine(cx));
                        }),
                )
        } else {
            let label = if submitting {
                t("lyrics_editor.sending")
            } else {
                t(if mark { "lyrics_editor.start_mark_go" } else { "lyrics_editor.submit" })
            };
            widgets::dialog_footer(label, submitting, move |_, _, cx| {
                let _ = ed.update(cx, |e, cx| e.submit(cx));
            })
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(lines)
                    .child(row(t("lyrics_editor.send_as"), who))
                    .child(row(t("lyrics_editor.send_then"), then)),
            )
            .children(answer.map(|a| {
                let tone = if a.error {
                    theme.danger
                } else if a.sent {
                    theme.success
                } else {
                    theme.primary
                };
                div()
                    .px_4()
                    .py_3()
                    .rounded(theme::radius_xl())
                    .bg(tone.opacity(0.1))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .child(a.title),
                    )
                    .child(div().text_size(px(13.)).text_color(muted).child(a.body))
            }))
            .child(footer)
    }
}

/// "Discard this draft?" before it goes.
pub(super) fn confirm_discard(editor: WeakEntity<Editor>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, window, cx| {
        let editor = editor.clone();
        let muted = cx.theme().muted_foreground;
        widgets::dialog(dialog, window, cx)
            .w(px(420.))
            .title(t("lyrics_editor.discard_title"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(div().text_sm().text_color(muted).child(t("lyrics_editor.discard_body")))
                    .child(widgets::dialog_footer(
                        t("lyrics_editor.discard"),
                        false,
                        move |_, window, cx| {
                            window.close_dialog(cx);
                            let _ = editor.update(cx, |e, cx| e.discard(cx));
                        },
                    )),
            )
    });
}

/// The singers' names (#768, #909): one field per singer the lyric has, and the next free one.
struct NamesBody {
    editor: Entity<Editor>,
    fields: Vec<(String, Entity<InputState>)>,
}

impl Render for NamesBody {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut col =
            div().flex().flex_col().gap_3().child(
                div().text_sm().text_color(muted).child(t("lyrics_editor.singer_names_hint")),
            );
        for (a, f) in &self.fields {
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(90.))
                            .flex_none()
                            .text_sm()
                            .text_color(muted)
                            .child(super::singer_n(a)),
                    )
                    .child(Input::new(f).h(px(32.)).text_sm().rounded(theme::radius_lg())),
            );
        }
        let (ed, fields) = (self.editor.downgrade(), self.fields.clone());
        col.child(widgets::dialog_footer(t("common.save"), false, move |_, window, cx| {
            let typed: Vec<(String, String)> =
                fields.iter().map(|(a, f)| (a.clone(), f.read(cx).value().to_string())).collect();
            window.close_dialog(cx);
            let _ = ed.update(cx, |e, cx| {
                for (a, name) in typed {
                    e.set_name(&a, &name, cx);
                }
            });
        }))
    }
}

pub(super) fn open_names(editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
    let e = editor.read(cx);
    let mut agents: Vec<String> = e.agents().into_iter().filter(|a| a != "v1000").collect();
    if agents.is_empty() {
        agents.push("v1".into());
    }
    let names = e.names.clone().unwrap_or_default();
    let fields: Vec<(String, Entity<InputState>)> = agents
        .into_iter()
        .map(|a| {
            let v = names.get(&a).cloned().unwrap_or_default();
            let label = tf("lyrics_editor.singer_name_of", &[("singer", &super::singer_n(&a))]);
            let f = cx.new(|cx| InputState::new(window, cx).placeholder(label).default_value(v));
            (a, f)
        })
        .collect();
    let body = cx.new(|_| NamesBody { editor, fields });
    window.open_dialog(cx, move |dialog, window, cx| {
        widgets::dialog(dialog, window, cx)
            .w(px(420.))
            .title(t("lyrics_editor.singer_names"))
            .child(body.clone())
    });
}
