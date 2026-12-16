//! Settings ▸ Contributing (`LimusicAccountSettings.svelte`, `LyricsDraftsDialog.svelte`): the
//! Limusic Lyrics account, what it has sent and how often each lyric was seen, the drafts on this
//! device, and the way into the editor.
//!
//! One view of its own inside the tab: it keeps the account and the lists between draws, and asks
//! the service again each time the tab opens.

use std::sync::Arc;
use std::time::Duration;

use gpui::{div, img, prelude::*, px, AnyElement, App, Context, Div, Entity, FontWeight, Window};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, WindowExt as _};
use limusic_core::limusic::{self, Account, MyLyric};
use limusic_core::state::AppState;

use super::super::editor::{self, DraftInfo};
use super::super::tracks::Hi;
use super::super::{covers, nav, toast, widgets};
use crate::i18n::{t, tf};
use crate::theme;

pub(in crate::ui) struct Contributing {
    state: Arc<AppState>,
    account: Option<Account>,
    /// The service could not be asked.
    unreachable: bool,
    lyrics: Option<Vec<MyLyric>>,
    next: Option<i64>,
    more_loading: bool,
    drafts: Vec<DraftInfo>,
    /// A sign-in under way: the provider and the code its page shows.
    waiting: Option<(String, String)>,
    providers: Vec<String>,
    rename: Entity<InputState>,
    renaming: bool,
    /// A draft's Delete pressed once: the second press deletes it.
    armed: Option<String>,
    _subs: Vec<gpui::Subscription>,
}

impl Contributing {
    pub(in crate::ui) fn new(
        state: Arc<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let rename = cx.new(|cx| InputState::new(window, cx).placeholder(t("limusic.rename_hint")));
        let subs = vec![cx.subscribe(&rename, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.save_name(cx);
            }
        })];
        let mut c = Contributing {
            drafts: editor::drafts(&state),
            state,
            account: None,
            unreachable: false,
            lyrics: None,
            next: None,
            more_loading: false,
            waiting: None,
            providers: Vec::new(),
            rename,
            renaming: false,
            armed: None,
            _subs: subs,
        };
        c.refresh(cx);
        c
    }

    /// The account, its lyrics and the drafts, asked again.
    pub(in crate::ui) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.drafts = editor::drafts(&self.state);
        let st = self.state.clone();
        nav::fetch(
            cx,
            async move { (limusic::me(&st).await, limusic::providers().await) },
            |this, (me, p), cx| {
                this.unreachable = me.is_err();
                this.account = me.ok().flatten();
                this.providers = p.providers;
                if this.account.is_some() {
                    this.load_lyrics(None, cx);
                } else {
                    this.lyrics = None;
                }
                cx.notify();
            },
        );
    }

    fn load_lyrics(&mut self, before: Option<i64>, cx: &mut Context<Self>) {
        let st = self.state.clone();
        self.more_loading = before.is_some();
        nav::fetch(cx, async move { limusic::my_lyrics(&st, before).await }, move |this, r, cx| {
            this.more_loading = false;
            match r {
                Ok((list, next)) => {
                    let mut all = if before.is_some() {
                        this.lyrics.take().unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    all.extend(list);
                    this.lyrics = Some(all);
                    this.next = next;
                }
                Err(_) if before.is_none() => this.lyrics = Some(Vec::new()),
                Err(_) => toast::error(cx, t("limusic.unreachable")),
            }
            cx.notify();
        });
    }

    fn link(&mut self, provider: String, cx: &mut Context<Self>) {
        let st = self.state.clone();
        let p = provider.clone();
        nav::fetch(cx, async move { limusic::sign_in(st, p).await }, move |this, r, cx| match r {
            Ok(code) => {
                this.waiting = Some((provider.clone(), code));
                this.watch_sign_in(cx);
                cx.notify();
            }
            Err(e) => toast::error(cx, t(sign_in_error(&e))),
        });
    }

    /// The sign-in finishes in the browser: the stored session says when, so the tab looks every
    /// second and a half while it waits (no request: the session is on this machine).
    fn watch_sign_in(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            for _ in 0..(11 * 40) {
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                let done = this.update(cx, |this, cx| {
                    if this.waiting.is_none() {
                        return true;
                    }
                    let s = limusic::status(&this.state);
                    if s["signed_in"] == true && s["anonymous"] != true {
                        this.waiting = None;
                        let handle = s["handle"].as_str().unwrap_or("").to_string();
                        toast::success(cx, tf("limusic.signed_in_toast", &[("handle", &handle)]));
                        this.refresh(cx);
                        return true;
                    }
                    false
                });
                if done.unwrap_or(true) {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if this.waiting.take().is_some() {
                    toast::error(cx, t("limusic.signin_expired"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        limusic::cancel();
        self.waiting = None;
        cx.notify();
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let name = self.rename.read(cx).value().trim().to_string();
        if name.is_empty() || self.renaming {
            return;
        }
        self.renaming = true;
        let st = self.state.clone();
        nav::fetch(cx, async move { limusic::rename(&st, name).await }, |this, r, cx| {
            this.renaming = false;
            match r {
                Ok(a) => {
                    this.account = Some(a);
                    toast::success(cx, t("limusic.renamed"));
                }
                Err(e) => toast::error(
                    cx,
                    t(match e.as_str() {
                        "taken" => "limusic.name_taken",
                        "invalid" => "limusic.name_invalid",
                        "rate_limited" => "limusic.name_rate_limited",
                        _ => "limusic.unreachable",
                    }),
                ),
            }
            cx.notify();
        });
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        limusic::sign_out(&self.state);
        self.account = None;
        self.lyrics = None;
        cx.notify();
    }

    fn delete_draft(&mut self, id: String, cx: &mut Context<Self>) {
        if self.armed.as_deref() != Some(id.as_str()) {
            self.armed = Some(id);
            cx.notify();
            return;
        }
        self.armed = None;
        editor::delete_draft(&self.state, &id);
        self.drafts = editor::drafts(&self.state);
        cx.notify();
    }
}

fn sign_in_error(e: &str) -> &'static str {
    match e {
        "banned" => "limusic.signin_banned",
        "rate_limited" => "limusic.signin_rate_limited",
        "expired" => "limusic.signin_expired",
        _ => "limusic.signin_failed",
    }
}

/// "1.2k", "34k", "1.2M": a view count at a glance.
// shortcut: the decimal mark is a point in every language; the app has no number formatting yet.
pub(in crate::ui) fn compact(n: i64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6).replace(".0M", "M"),
        n if n >= 10_000 => format!("{}k", n / 1000),
        n if n >= 1_000 => format!("{:.1}k", n as f64 / 1e3).replace(".0k", "k"),
        n => n.max(0).to_string(),
    }
}

fn provider_name(p: &str) -> String {
    match p {
        "discord" => "Discord".into(),
        "github" => "GitHub".into(),
        other => {
            let mut c = other.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

fn section(title: String, hint: Option<String>, body: impl IntoElement, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .px_1()
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child(title.to_uppercase()),
                )
                .children(hint.map(|h| div().text_xs().text_color(muted).child(h))),
        )
        .child(body)
}

fn card(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .rounded(theme::radius_xl())
        .border_1()
        .border_color(theme.border)
        .bg(theme::extra(cx).card)
}

impl Render for Contributing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(self.profile(cx))
            .children(self.link_card(cx))
            .child(self.my_lyrics(cx))
            .child(self.drafts_card(cx))
            .child(self.how(cx))
    }
}

impl Contributing {
    /// Who sends: the name, the standing, and the numbers that say what it added up to.
    fn profile(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (muted, fg, primary) = (theme.muted_foreground, theme.foreground, theme.primary);
        let Some(a) = self.account.clone() else {
            let (title, hint) = if self.unreachable {
                (t("limusic.unreachable"), None)
            } else {
                (t("limusic.none_title"), Some(t("limusic.none_hint")))
            };
            return section(
                t("limusic.account"),
                None,
                card(cx)
                    .p_5()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                    .children(hint.map(|h| div().text_sm().text_color(muted).child(h))),
                cx,
            )
            .into_any_element();
        };
        let name = a
            .handle
            .clone()
            .map(|h| format!("@{h}"))
            .unwrap_or_else(|| t("limusic.anonymous_title"));
        let initial = a
            .handle
            .as_deref()
            .and_then(|h| h.chars().next())
            .map_or("?".to_string(), |c| c.to_uppercase().collect());
        let avatar = div()
            .size(px(56.))
            .flex_none()
            .rounded_full()
            .overflow_hidden()
            .bg(primary.opacity(0.15))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(22.))
            .font_weight(FontWeight::BOLD)
            .text_color(primary)
            .map(|d| match a.avatar_url.clone() {
                Some(url) => d.child(img(covers::net(url)).size_full()),
                None => d.child(initial),
            });
        let sent = self.lyrics.as_ref().map(|l| l.len());
        let live = self.lyrics.as_ref().map_or(0, |l| l.iter().filter(|x| x.live).count());
        let tile = |label: String, value: String, glyph: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .p_4()
                .rounded(theme::radius_xl())
                .bg(fg.opacity(0.04))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_xs()
                        .text_color(muted)
                        .child(widgets::icon(glyph).size(px(13.)).text_color(muted))
                        .child(label),
                )
                .child(
                    div()
                        .mt_1()
                        .font_family(theme::heading())
                        .text_size(px(24.))
                        .font_weight(FontWeight::BOLD)
                        .child(value),
                )
        };
        let role = if a.can_review {
            Some(t("limusic.role_reviewer"))
        } else if a.trusted {
            Some(t("limusic.stat_live"))
        } else {
            None
        };
        let mut head = div().flex().items_center().gap_4().child(avatar).child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_lg().font_weight(FontWeight::BOLD).child(name))
                        .children(role.map(|r| {
                            div()
                                .px(px(8.))
                                .py(px(1.))
                                .rounded_full()
                                .bg(primary.opacity(0.12))
                                .text_size(px(11.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(primary)
                                .child(r)
                        })),
                )
                .child(div().text_sm().text_color(muted).child(if a.anonymous {
                    t("limusic.anonymous_hint")
                } else {
                    t("limusic.linked_hint")
                })),
        );
        if !a.anonymous {
            head = head.child(
                widgets::button("limusic-sign-out")
                    .outline()
                    .label(t("limusic.sign_out"))
                    .h(px(30.))
                    .px_3()
                    .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
            );
        }
        let stats = div()
            .flex()
            .gap_3()
            .child(tile(t("limusic.stat_points"), a.score.to_string(), "StarIcon"))
            .child(tile(
                t("limusic.stat_lyrics"),
                sent.map_or("·".into(), |n| n.to_string()),
                "MicVocalIcon",
            ))
            .child(tile(t("limusic.stat_live_now"), live.to_string(), "CheckmarkCircle02Icon"))
            .child(tile(t("limusic.stat_views"), compact(a.views), "EyeIcon"));
        let mut body = card(cx).p_5().flex().flex_col().gap_5().child(head).child(stats);
        if !a.anonymous {
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w(px(120.))
                            .flex_none()
                            .text_sm()
                            .text_color(muted)
                            .child(t("limusic.rename")),
                    )
                    .child(
                        Input::new(&self.rename).h(px(32.)).text_sm().rounded(theme::radius_lg()),
                    )
                    .child(
                        widgets::button("limusic-rename")
                            .outline()
                            .label(t("common.save"))
                            .h(px(32.))
                            .px_3()
                            .disabled(self.renaming)
                            .on_click(cx.listener(|this, _, _, cx| this.save_name(cx))),
                    ),
            );
        }
        section(t("limusic.account"), None, body, cx).into_any_element()
    }

    /// For an anonymous account or none: link one, for a name on the lyrics.
    fn link_card(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.account.as_ref().is_some_and(|a| !a.anonymous) {
            return None;
        }
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        if let Some((p, code)) = self.waiting.clone() {
            return Some(
                card(cx)
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tf("limusic.waiting_for", &[("provider", &provider_name(&p))])),
                    )
                    .child(div().text_sm().text_color(muted).child(t("limusic.code_hint")))
                    .child(
                        div()
                            .font_family(theme::heading())
                            .text_size(px(28.))
                            .font_weight(FontWeight::BOLD)
                            .child(code),
                    )
                    .child(
                        div().child(
                            widgets::button("limusic-cancel")
                                .outline()
                                .label(t("common.cancel"))
                                .h(px(30.))
                                .px_3()
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_sign_in(cx))),
                        ),
                    )
                    .into_any_element(),
            );
        }
        let point = |s: String| {
            div()
                .flex()
                .gap_2()
                .text_sm()
                .child(
                    widgets::icon("Tick02Icon").size(px(14.)).mt(px(3.)).text_color(theme.primary),
                )
                .child(div().flex_1().child(s))
        };
        let mut buttons = div().flex().gap_2();
        for p in &self.providers {
            let id = p.clone();
            let glyph = if p == "discord" { "DiscordIcon" } else { "Link04Icon" };
            buttons = buttons.child(
                widgets::button(gpui::SharedString::from(format!("link-{p}")))
                    .outline()
                    .icon(Icon::new(Hi(glyph)))
                    .label(tf("limusic.link_with", &[("provider", &provider_name(p))]))
                    .h(px(32.))
                    .px_3()
                    .on_click(cx.listener(move |this, _, _, cx| this.link(id.clone(), cx))),
            );
        }
        Some(
            card(cx)
                .p_5()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div().font_weight(FontWeight::SEMIBOLD).child(t("limusic.link_title")),
                        )
                        .child(div().text_xs().text_color(muted).child(t("limusic.optional"))),
                )
                .child(point(t("limusic.link_name")))
                .child(point(t("limusic.link_trust")))
                .child(div().text_xs().text_color(muted).child(t("limusic.link_shares")))
                .child(buttons)
                .into_any_element(),
        )
    }

    /// Every lyric this account sent: where it stands and how often it was seen.
    fn my_lyrics(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let Some(list) = self.lyrics.clone() else {
            return div().into_any_element();
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, l) in list.iter().enumerate() {
            let (label, tone) = match l.status.as_str() {
                "published" if l.live => (t("limusic.status_live"), theme.success),
                "published" | "superseded" => (t("limusic.status_replaced"), muted),
                "pending" => (t("limusic.status_pending"), theme.warning),
                "rejected" => (t("limusic.status_rejected"), theme.danger),
                _ => (t("limusic.status_taken_down"), theme.danger),
            };
            let kind = if l.instrumental {
                t("limusic.kind_instrumental")
            } else if l.kind == "edit" {
                t("limusic.kind_edit")
            } else {
                t("limusic.kind_new")
            };
            let song = editor::Song {
                video_id: l.video_id.clone(),
                title: l.title.clone(),
                artists: l.artist.clone(),
                album: None,
                duration: None,
                thumbnail: None,
            };
            rows.push(
                div()
                    .id(("my-lyric", i))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .cursor_pointer()
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        editor::open(song.clone(), cx);
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(
                                    if l.title.is_empty() {
                                        l.video_id.clone()
                                    } else {
                                        l.title.clone()
                                    },
                                ),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(format!("{} · {kind}", l.artist)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_sm()
                            .text_color(if l.views > 0 { fg } else { muted })
                            .child(widgets::icon("EyeIcon").size(px(14.)).text_color(muted))
                            .child(compact(l.views)),
                    )
                    .child(
                        div().w(px(110.)).flex().justify_end().child(
                            div()
                                .px_2()
                                .py(px(1.))
                                .rounded_full()
                                .bg(tone.opacity(0.12))
                                .text_xs()
                                .text_color(tone)
                                .child(label),
                        ),
                    )
                    .into_any_element(),
            );
        }
        let body = if rows.is_empty() {
            card(cx)
                .p_5()
                .child(div().text_sm().text_color(muted).child(t("limusic.my_lyrics_empty")))
                .into_any_element()
        } else {
            let more = self.next.map(|before| {
                div().p_2().flex().justify_center().child(
                    widgets::button("my-lyrics-more")
                        .ghost()
                        .label(t("common.show_more"))
                        .h(px(30.))
                        .px_3()
                        .disabled(self.more_loading)
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.load_lyrics(Some(before), cx)),
                        ),
                )
            });
            let n = rows.len();
            card(cx)
                .overflow_hidden()
                .children(rows.into_iter().enumerate().map(|(i, r)| {
                    div()
                        .when(i + 1 < n, |d| d.border_b_1().border_color(theme.border.opacity(0.6)))
                        .child(r)
                }))
                .children(more)
                .into_any_element()
        };
        section(t("limusic.my_lyrics_title"), Some(t("limusic.my_lyrics_hint")), body, cx)
            .into_any_element()
    }

    fn drafts_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let body = if self.drafts.is_empty() {
            card(cx)
                .p_5()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(t("limusic.drafts.empty")),
                )
                .child(div().text_xs().text_color(muted).child(t("limusic.drafts.empty_hint")))
                .into_any_element()
        } else {
            let n = self.drafts.len();
            let rows = self.drafts.clone().into_iter().enumerate().map(|(i, d)| {
                let id = d.song.video_id.clone();
                let armed = self.armed.as_deref() == Some(id.as_str());
                let song = d.song.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .when(i + 1 < n, |r| r.border_b_1().border_color(theme.border.opacity(0.6)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(d.song.title.clone()),
                            )
                            .child(div().truncate().text_xs().text_color(muted).child(format!(
                                "{} · {}",
                                d.song.artists,
                                tf(
                                    "limusic.drafts.progress",
                                    &[
                                        ("timed", &d.done.to_string()),
                                        ("total", &d.total.to_string())
                                    ]
                                )
                            ))),
                    )
                    .child(
                        widgets::button(("draft-open", i))
                            .outline()
                            .label(t("limusic.drafts.open"))
                            .h(px(28.))
                            .px_3()
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                editor::open(song.clone(), cx);
                            }),
                    )
                    .child(
                        widgets::button(("draft-delete", i))
                            .custom(widgets::ghost(if armed { theme.danger } else { muted }, cx))
                            .icon(Icon::new(Hi("Delete02Icon")))
                            .when(armed, |b| b.label(t("limusic.drafts.delete_confirm")))
                            .h(px(28.))
                            .px_2()
                            .on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.delete_draft(id.clone(), cx)
                                }),
                            ),
                    )
            });
            card(cx).overflow_hidden().children(rows).into_any_element()
        };
        section(t("limusic.drafts.title"), Some(t("limusic.drafts.hint")), body, cx)
            .into_any_element()
    }

    /// How to add lyrics, and the editor for the song playing.
    fn how(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let playing = editor::Song::playing(cx.global::<nav::Ui>().playback.read(cx));
        section(
            t("limusic.how_title"),
            None,
            card(cx)
                .p_5()
                .flex()
                .items_center()
                .gap_4()
                .child(
                    div()
                        .flex_1()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t("limusic.how_open")),
                        )
                        .child(div().text_xs().text_color(muted).child(t("limusic.how_open_hint"))),
                )
                .child(
                    widgets::button("open-editor")
                        .primary()
                        .icon(Icon::new(Hi("Tap01Icon")))
                        .label(t("limusic.open_editor"))
                        .h(px(32.))
                        .px_3()
                        .disabled(playing.is_none())
                        .when(playing.is_none(), |b| {
                            b.cursor_default().tooltip(t("lyrics_editor.no_song_hint"))
                        })
                        .when_some(playing, |b, song| {
                            b.tooltip(t("limusic.open_editor_hint")).on_click(
                                move |_, window, cx| {
                                    window.close_dialog(cx);
                                    editor::open(song.clone(), cx);
                                },
                            )
                        }),
                ),
            cx,
        )
        .into_any_element()
    }
}
