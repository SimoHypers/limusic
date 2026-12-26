//! Settings ▸ Contributing (`LimusicAccountSettings.svelte`, `LyricsDraftsDialog.svelte`): the
//! Limusic Lyrics account, what it has sent and how often each lyric was seen, the drafts on this
//! device, and the way into the editor.
//!
//! One view of its own inside the tab: it keeps the account and the lists between draws, and asks
//! the service again each time the tab opens.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{div, img, prelude::*, px, AnyElement, App, Context, Div, Entity, FontWeight, Window};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::skeleton::Skeleton;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, WindowExt as _};
use limusic_core::limusic::{self, Account, MyLyric};
use limusic_core::state::AppState;

use super::super::editor::{self, DraftInfo};
use super::super::stats::Dates;
use super::super::tracks::Hi;
use super::super::{bell, covers, motion, nav, skeleton, toast, widgets};
use crate::i18n::{t, tf};
use crate::theme;

pub(in crate::ui) struct Contributing {
    state: Arc<AppState>,
    account: Option<Account>,
    /// Signed in, and the service has not said as whom yet: the tab draws the shape of what is
    /// coming, never the signed-out page.
    loading: bool,
    /// The service could not be asked.
    unreachable: bool,
    lyrics: Option<Vec<MyLyric>>,
    next: Option<i64>,
    more_loading: bool,
    drafts: Vec<DraftInfo>,
    /// Each draft's song as the service has it now: its live revision, `None` when nothing is
    /// live. A song missing here was not asked about or could not be.
    live: HashMap<String, Option<i64>>,
    /// A sign-in under way: the provider and the code its page shows.
    waiting: Option<(String, String)>,
    providers: Vec<String>,
    rename: Entity<InputState>,
    renaming: bool,
    /// The name field is open: it waits behind a button.
    naming: bool,
    /// Which page of "Your lyrics" is shown, `MY_PAGE` rows each.
    page: usize,
    /// A draft's Delete pressed once: the second press deletes it.
    armed: Option<String>,
    /// For a reviewer: how many wait for review, from the queue's first page, and whether more
    /// pages follow.
    to_review: Option<(usize, bool)>,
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
            live: HashMap::new(),
            state,
            account: None,
            loading: false,
            unreachable: false,
            lyrics: None,
            next: None,
            more_loading: false,
            waiting: None,
            providers: Vec::new(),
            rename,
            renaming: false,
            naming: false,
            page: 0,
            armed: None,
            to_review: None,
            _subs: subs,
        };
        c.refresh(cx);
        c.name_drafts(cx);
        c
    }

    /// Drafts saved without their song get it, once (`editor::find_songs`).
    fn name_drafts(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = (self.drafts.iter())
            .filter(|d| d.song.title.is_empty())
            .map(|d| d.song.video_id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        nav::fetch(cx, editor::find_songs(self.state.clone(), ids), |this, found, cx| {
            for (id, song) in &found {
                editor::name_draft(&this.state, id, song);
            }
            this.drafts = editor::drafts(&this.state);
            cx.notify();
        });
    }

    /// The account, its lyrics and the drafts, asked again.
    pub(in crate::ui) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.drafts = editor::drafts(&self.state);
        self.check_live(cx);
        self.loading = self.account.is_none() && limusic::status(&self.state)["signed_in"] == true;
        nav::fetch(cx, limusic::providers(), |this, p, cx| {
            this.providers = p.providers;
            cx.notify();
        });
        let st = self.state.clone();
        nav::fetch(cx, async move { limusic::me(&st).await }, |this, me, cx| {
            this.loading = false;
            this.unreachable = me.is_err();
            this.account = me.ok().flatten();
            if this.account.is_some() {
                this.load_lyrics(None, cx);
                this.count_waiting(cx);
            } else {
                this.lyrics = None;
            }
            cx.notify();
        });
    }

    /// Whether someone else's lyric went live on a draft's song since it began: one `/state` a
    /// draft, one at a time, given up at the first the service does not answer.
    fn check_live(&mut self, cx: &mut Context<Self>) {
        // shortcut: the 20 newest drafts only; a batch endpoint if people keep more than that.
        let ids: Vec<String> = (self.drafts.iter())
            .map(|d| d.song.video_id.clone())
            .filter(|id| limusic::plausible_id(id))
            .take(20)
            .collect();
        if ids.is_empty() {
            return;
        }
        let ask = async move {
            let mut out = HashMap::new();
            for id in ids {
                let Ok(rev) = limusic::live_revision(&id).await else { break };
                out.insert(id, rev);
            }
            out
        };
        nav::fetch(cx, ask, |this, live, cx| {
            this.live = live;
            cx.notify();
        });
    }

    /// How many wait for review, for a reviewer's card.
    fn count_waiting(&mut self, cx: &mut Context<Self>) {
        let reviewer = self.account.as_ref().is_some_and(|a| a.can_review && !a.anonymous);
        if !reviewer {
            self.to_review = None;
            return;
        }
        let st = self.state.clone();
        nav::fetch(cx, async move { limusic::review_queue(&st, None).await }, |this, q, cx| {
            this.to_review = q.ok().map(|q| (q.items.len(), q.next.is_some()));
            cx.notify();
        });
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
                    // "Next" asked for these: show them; a fresh list starts at its first page.
                    match before {
                        Some(_) if !list.is_empty() => this.page += 1,
                        Some(_) => {}
                        None => this.page = 0,
                    }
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
                    this.naming = false;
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
        self.to_review = None;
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
/// Rows on one page of "Your lyrics".
const MY_PAGE: usize = 5;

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

/// A part of the tab: its small heading, the line under it, then what it holds.
fn section(title: String, hint: Option<String>, body: impl IntoElement, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .w_full()
                .min_w_0()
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
        .w_full()
        .rounded(theme::radius_xl())
        .border_1()
        .border_color(theme.border)
        .bg(theme::extra(cx).card)
}

/// One row of a card's list: a hairline above every row but the first, a wash under the pointer
/// (the dialog is above the page, so a hover style here redraws nothing else).
fn list_row(id: impl Into<gpui::ElementId>, first: bool, cx: &App) -> gpui::Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(id)
        .w_full()
        .flex()
        .items_center()
        .gap_3()
        .px_4()
        .py_3()
        .when(!first, |d| d.border_t_1().border_color(theme.border.opacity(0.6)))
}

/// A square with an icon in the primary's wash: what a call to action leads with.
fn badge_icon(glyph: &'static str, cx: &App) -> Div {
    let primary = cx.theme().primary;
    div()
        .size(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::radius_lg())
        .bg(primary.opacity(0.12))
        .child(widgets::icon(glyph).size(px(18.)).text_color(primary))
}

/// A status: the strongest ink of its kind on a light wash, never cut.
fn pill(text: String, tone: gpui::Hsla) -> Div {
    div()
        .flex_none()
        .px(px(8.))
        .py(px(2.))
        .rounded_full()
        .bg(tone.opacity(0.12))
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tone)
        .child(text)
}

impl Render for Contributing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // What the service answers fades in over its skeleton.
        let (dur, easing) = (motion::normal(cx), motion::enter(cx));
        let known = motion::arrive("contrib-account", self.loading, dur, &easing, window, cx);
        let listed =
            motion::arrive("contrib-lyrics", self.lyrics.is_some(), dur, &easing, window, cx);
        let faded = |el: AnyElement| div().w_full().opacity(known).child(el);
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_6()
            .child(faded(self.profile(cx)))
            .children(self.link_card(cx).map(faded))
            .child(self.start_card(cx))
            .children(self.review_card(cx).map(faded))
            .children(self.team_card(cx).map(faded))
            .child(div().w_full().opacity(listed).child(self.my_lyrics(cx)))
            .child(self.drafts_card(window, cx))
    }
}

impl Contributing {
    /// Who sends: the name, the standing, and the numbers that say what it added up to.
    fn profile(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        if self.loading {
            let line =
                |h: f32, w: f32| Skeleton::new().h(px(h)).w(px(w)).rounded(theme::radius_md());
            let head = div()
                .flex()
                .items_center()
                .gap_4()
                .child(Skeleton::new().size(px(52.)).flex_none().rounded_full())
                .child(
                    div().flex().flex_col().gap_2().child(line(18., 140.)).child(line(14., 200.)),
                );
            let stats = Skeleton::new().w_full().h(px(80.)).rounded(theme::radius_lg());
            let body = card(cx).p_5().flex().flex_col().gap_5().child(head).child(stats);
            return section(t("limusic.account"), None, body, cx).into_any_element();
        }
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
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(badge_icon("UserIcon", cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .children(hint.map(|h| div().text_sm().text_color(muted).child(h))),
                    ),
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
            .size(px(52.))
            .flex_none()
            .rounded_full()
            .overflow_hidden()
            .bg(primary.opacity(0.15))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(20.))
            .font_weight(FontWeight::BOLD)
            .text_color(primary)
            .map(|d| match a.avatar_url.clone() {
                Some(url) => d.child(img(covers::net(url)).size_full()),
                None => d.child(initial),
            });
        let sent = self.lyrics.as_ref().map(|l| l.len());
        let live = self.lyrics.as_ref().map(|l| l.iter().filter(|x| x.live).count());
        let role = match a.role.as_str() {
            "admin" => Some(t("team.role_admin")),
            "lead" => Some(t("team.role_lead")),
            _ if a.can_review => Some(t("limusic.role_reviewer")),
            _ if a.trusted => Some(t("limusic.stat_live")),
            _ => None,
        };
        let head = div()
            .flex()
            .items_center()
            .gap_4()
            .child(avatar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_x_2()
                            .gap_y_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_lg()
                                    .font_weight(FontWeight::BOLD)
                                    .child(name),
                            )
                            .children(role.map(|r| pill(r, primary))),
                    )
                    .child(div().text_sm().text_color(muted).child(if a.anonymous {
                        t("limusic.anonymous_hint")
                    } else {
                        t("limusic.linked_hint")
                    })),
            )
            .when(!a.anonymous && !self.naming, |d| {
                d.child(
                    widgets::button("limusic-rename-open")
                        .outline()
                        .icon(Icon::new(Hi("PencilEdit02Icon")))
                        .label(t("limusic.rename"))
                        .h(px(32.))
                        .px_3()
                        .flex_none()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.naming = true;
                            let h = gpui::Focusable::focus_handle(this.rename.read(cx), cx);
                            window.focus(&h, cx);
                            cx.notify();
                        })),
                )
            })
            .when(!a.anonymous, |d| {
                d.child(
                    widgets::button("limusic-sign-out")
                        .outline()
                        .label(t("limusic.sign_out"))
                        .h(px(32.))
                        .px_3()
                        .flex_none()
                        .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
                )
            });
        // Four numbers in a row of equal columns, a hairline between them.
        let stat = |i: usize, label: String, value: String, glyph: &'static str| {
            div()
                .min_w_0()
                .px_4()
                .py_3()
                .when(i > 0, |d| d.border_l_1().border_color(theme.border.opacity(0.6)))
                .child(
                    div()
                        .font_family(theme::heading())
                        .text_size(px(22.))
                        .font_weight(FontWeight::BOLD)
                        .child(value),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .text_xs()
                        .text_color(muted)
                        .child(widgets::icon(glyph).flex_none().size(px(12.)).text_color(muted))
                        .child(div().min_w_0().truncate().child(label)),
                )
        };
        let dot = || "·".to_string();
        let stats = div()
            .grid()
            .grid_cols(4)
            .rounded(theme::radius_lg())
            .bg(theme.foreground.opacity(0.03))
            .child(stat(0, t("limusic.stat_points"), a.score.to_string(), "StarIcon"))
            .child(stat(
                1,
                t("limusic.stat_lyrics"),
                sent.map_or_else(dot, |n| n.to_string()),
                "MicVocalIcon",
            ))
            .child(stat(
                2,
                t("limusic.stat_live_now"),
                live.map_or_else(dot, |n| n.to_string()),
                "CheckmarkCircle02Icon",
            ))
            .child(stat(3, t("limusic.stat_views"), compact(a.views), "EyeIcon"));
        let mut body = card(cx).p_5().flex().flex_col().gap_5().child(head).child(stats);
        if !a.anonymous && self.naming {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div().text_sm().font_weight(FontWeight::MEDIUM).child(t("limusic.rename")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&self.rename)
                                        .h(px(32.))
                                        .text_sm()
                                        .rounded(theme::radius_4xl()),
                                ),
                            )
                            .child(
                                widgets::button("limusic-rename")
                                    .outline()
                                    .label(t("common.save"))
                                    .h(px(32.))
                                    .px_3()
                                    .flex_none()
                                    .disabled(self.renaming)
                                    .on_click(cx.listener(|this, _, _, cx| this.save_name(cx))),
                            )
                            .child(
                                widgets::button("limusic-rename-cancel")
                                    .custom(widgets::ghost(muted, cx))
                                    .label(t("common.cancel"))
                                    .h(px(32.))
                                    .px_3()
                                    .flex_none()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.naming = false;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        section(t("limusic.account"), None, body, cx).into_any_element()
    }

    /// For an anonymous account or none: link one, for a name on the lyrics.
    fn link_card(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Unreachable is only ever said of someone signed in: linking is not what they need.
        let signed_in = self.account.as_ref().is_some_and(|a| !a.anonymous);
        if self.loading || self.unreachable || signed_in {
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
                                .h(px(32.))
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
                    widgets::icon("Tick02Icon")
                        .flex_none()
                        .size(px(14.))
                        .mt(px(3.))
                        .text_color(theme.primary),
                )
                .child(div().flex_1().min_w_0().child(s))
        };
        let mut buttons = div().flex().flex_wrap().gap_2();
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
                    .flex_none()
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
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            div().font_weight(FontWeight::SEMIBOLD).child(t("limusic.link_title")),
                        )
                        .child(pill(t("limusic.optional"), muted)),
                )
                .child(point(t("limusic.link_name")))
                .child(point(t("limusic.link_trust")))
                .child(div().text_xs().text_color(muted).child(t("limusic.link_shares")))
                .child(buttons)
                .into_any_element(),
        )
    }

    /// The way into the editor: for the song playing, or how to get there without one.
    fn start_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let playing = editor::Song::playing(cx.global::<nav::Ui>().playback.read(cx));
        let (title, hint) = match &playing {
            Some(s) => (t("limusic.open_editor"), format!("{} · {}", s.title, s.artists)),
            None => (t("limusic.how_open"), t("limusic.how_open_hint")),
        };
        card(cx)
            .p_4()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_4()
            .gap_y_3()
            .child(badge_icon("Tap01Icon", cx))
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().truncate().text_xs().text_color(muted).child(hint)),
            )
            .children(playing.map(|song| {
                widgets::button("open-editor")
                    .primary()
                    .label(t("lyrics_editor.start_kicker"))
                    .h(px(32.))
                    .px_4()
                    .flex_none()
                    .tooltip(t("limusic.open_editor_hint"))
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        editor::open(song.clone(), cx);
                    })
            }))
            .into_any_element()
    }

    /// For reviewers: how much waits, and the way in.
    fn review_card(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let a = self.account.as_ref()?;
        if a.anonymous || !a.can_review {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let waiting = self.to_review.filter(|(n, _)| *n > 0);
        // No line until the count is in: a failed or slow count is not an empty queue.
        let line = self.to_review.map(|(n, more)| match n {
            0 => t("review.settings_none"),
            _ => {
                let count = if more { format!("{n}+") } else { n.to_string() };
                tf("review.settings_waiting", &[("count", &count)])
            }
        });
        Some(
            card(cx)
                .p_4()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x_4()
                .gap_y_3()
                .child(badge_icon("TaskDone01Icon", cx))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(180.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("review.settings_open")),
                        )
                        .children(line.map(|l| div().text_xs().text_color(muted).child(l))),
                )
                .child(
                    widgets::button("open-review")
                        .map(|b| if waiting.is_some() { b.primary() } else { b.outline() })
                        .label(t("review.settings_open"))
                        .h(px(32.))
                        .px_4()
                        .flex_none()
                        .on_click(|_, window, cx| {
                            window.close_dialog(cx);
                            nav::go(nav::Page::Review, cx);
                        }),
                )
                .into_any_element(),
        )
    }

    /// For admins and review leads: the team, who reviews and who is banned.
    fn team_card(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let a = self.account.as_ref()?;
        if a.anonymous || !matches!(a.role.as_str(), "admin" | "lead") {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        Some(
            card(cx)
                .p_4()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x_4()
                .gap_y_3()
                .child(badge_icon("UserGroupIcon", cx))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(180.))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(t("team.settings_open")),
                        )
                        .child(div().text_xs().text_color(muted).child(t("team.settings_hint"))),
                )
                .child(
                    widgets::button("open-team")
                        .outline()
                        .label(t("team.settings_manage"))
                        .h(px(32.))
                        .px_4()
                        .flex_none()
                        .on_click(|_, window, cx| {
                            window.close_dialog(cx);
                            nav::go(nav::Page::Team, cx);
                        }),
                )
                .into_any_element(),
        )
    }

    /// Every lyric this account sent: where it stands and how often it was seen.
    fn my_lyrics(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let Some(list) = self.lyrics.clone() else {
            if !self.loading && self.account.is_none() {
                return div().into_any_element();
            }
            let rows = card(cx).px_2().children((0..3).map(|_| skeleton::row(false)));
            let (title, hint) = (t("limusic.my_lyrics_title"), t("limusic.my_lyrics_hint"));
            return section(title, Some(hint), rows, cx).into_any_element();
        };
        let hover = theme.accent;
        let mut rows: Vec<AnyElement> = Vec::new();
        let from = (self.page * MY_PAGE).min(list.len().saturating_sub(1) / MY_PAGE * MY_PAGE);
        for (i, l) in list.iter().enumerate().skip(from).take(MY_PAGE) {
            let (label, tone) = match l.status.as_str() {
                "published" if l.live => (t("limusic.status_live"), theme.success),
                "published" | "superseded" => (t("limusic.status_replaced"), muted),
                "pending" => (t("limusic.status_pending"), theme.warning),
                "rejected" if l.stale => (t("limusic.status_stale"), muted),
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
                list_row(("my-lyric", i), i == from, cx)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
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
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .text_sm()
                            .text_color(if l.views > 0 { fg } else { muted })
                            .child(widgets::icon("EyeIcon").size(px(14.)).text_color(muted))
                            .child(compact(l.views)),
                    )
                    .child(pill(label, tone))
                    .into_any_element(),
            );
        }
        let body = if rows.is_empty() {
            card(cx)
                .p_5()
                .flex()
                .items_center()
                .gap_4()
                .child(badge_icon("MicVocalIcon", cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .text_color(muted)
                        .child(t("limusic.my_lyrics_empty")),
                )
                .into_any_element()
        } else {
            // Pages of a few rows: the list can run to hundreds, and this is a dialog.
            let page = from / MY_PAGE;
            let has_next = from + MY_PAGE < list.len() || self.next.is_some();
            let label = if self.next.is_none() {
                tf(
                    "limusic.my_lyrics_page_of",
                    &[
                        ("n", &(page + 1).to_string()),
                        ("total", &list.len().div_ceil(MY_PAGE).to_string()),
                    ],
                )
            } else {
                tf("limusic.my_lyrics_page", &[("n", &(page + 1).to_string())])
            };
            let next_from = self.next;
            let more = (page > 0 || has_next).then(|| {
                div()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(theme.border.opacity(0.6))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(label),
                    )
                    .child(
                        widgets::button("my-lyrics-prev")
                            .custom(widgets::ghost(fg, cx))
                            .icon(Icon::new(Hi("ArrowLeft01Icon")))
                            .tooltip(t("limusic.my_lyrics_prev"))
                            .h(px(30.))
                            .px_2()
                            .flex_none()
                            .disabled(page == 0)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.page = page.saturating_sub(1);
                                cx.notify();
                            })),
                    )
                    .child(
                        widgets::button("my-lyrics-next")
                            .custom(widgets::ghost(fg, cx))
                            .icon(Icon::new(Hi("ArrowRight01Icon")))
                            .tooltip(t("limusic.my_lyrics_next"))
                            .h(px(30.))
                            .px_2()
                            .flex_none()
                            .disabled(!has_next || self.more_loading)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let len = this.lyrics.as_ref().map_or(0, Vec::len);
                                match next_from {
                                    // The rows are fetched already: just turn the page.
                                    _ if (page + 1) * MY_PAGE < len => this.page = page + 1,
                                    Some(before) => this.load_lyrics(Some(before), cx),
                                    None => {}
                                }
                                cx.notify();
                            })),
                    )
            });
            card(cx).overflow_hidden().children(rows).children(more).into_any_element()
        };
        section(t("limusic.my_lyrics_title"), Some(t("limusic.my_lyrics_hint")), body, cx)
            .into_any_element()
    }

    fn drafts_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let body = if self.drafts.is_empty() {
            card(cx)
                .p_5()
                .flex()
                .items_center()
                .gap_4()
                .child(badge_icon("PencilEdit02Icon", cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t("limusic.drafts.empty")),
                        )
                        .child(
                            div().text_xs().text_color(muted).child(t("limusic.drafts.empty_hint")),
                        ),
                )
                .into_any_element()
        } else {
            let dates =
                Dates::new(crate::i18n::current(self.state.db.get_setting("locale").as_deref()));
            let now = chrono::Utc::now().timestamp();
            let mine = self.lyrics.as_deref().unwrap_or(&[]);
            let (dur, easing) = (motion::normal(cx), motion::enter(cx));
            let rows = self.drafts.clone().into_iter().enumerate().map(|(i, d)| {
                let id = d.song.video_id.clone();
                let armed = self.armed.as_deref() == Some(id.as_str());
                let stage = stage(&d, mine, self.live.get(&id).copied());
                let (label, tip, tone) = match stage {
                    Stage::TurnedDown => (
                        t("limusic.status_rejected"),
                        t("limusic.drafts.turned_down_tip"),
                        theme.danger,
                    ),
                    Stage::Overtaken if d.improving => (
                        t("limusic.drafts.changed"),
                        t("limusic.drafts.changed_tip"),
                        theme.warning,
                    ),
                    Stage::Overtaken => (
                        t("limusic.drafts.has_lyrics"),
                        t("limusic.drafts.has_lyrics_tip"),
                        theme.warning,
                    ),
                    Stage::InReview => (
                        t("limusic.status_pending"),
                        t("limusic.drafts.in_review_tip"),
                        theme.warning,
                    ),
                    Stage::Ready => {
                        (t("limusic.drafts.ready"), t("limusic.drafts.ready_tip"), theme.success)
                    }
                    Stage::InProgress => (
                        t("limusic.drafts.in_progress"),
                        t("limusic.drafts.in_progress_tip"),
                        theme.primary,
                    ),
                };
                // A status the service's answer changed fades in over the one it replaces.
                let key = gpui::SharedString::from(format!("draft-stage-{id}"));
                let shown = motion::arrive(key, stage, dur, &easing, window, cx);
                let kind = t(if d.improving { "limusic.kind_edit" } else { "limusic.kind_new" });
                // A draft from before `savedAt` has 0: no date rather than 1970.
                let saved = (d.saved_at > 0).then(|| bell::ago(d.saved_at / 1000, now, &dates));
                let meta = [d.song.artists.clone(), kind, saved.unwrap_or_default()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                let share = if d.total == 0 { 0. } else { d.done as f32 / d.total as f32 };
                let song = d.song.clone();
                let item = innertube::SongItem {
                    video_id: d.song.video_id.clone(),
                    title: d.song.title.clone(),
                    artists: d.song.artists.clone(),
                    thumbnail: d.song.thumbnail.clone(),
                    ..Default::default()
                };
                list_row(("draft", i), i == 0, cx)
                    .child(div().flex_none().child(widgets::cover(
                        &item,
                        40.,
                        theme::radius_md(),
                        96,
                        cx,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            // Until its song is found, as the Tauri app shows it.
                                            .child(if d.song.title.is_empty() {
                                                d.song.video_id.clone()
                                            } else {
                                                d.song.title.clone()
                                            }),
                                    )
                                    .child(
                                        pill(label, tone)
                                            .id(("draft-stage", i))
                                            .opacity(shown)
                                            .tooltip(move |window, cx| {
                                                gpui_component::tooltip::Tooltip::new(tip.clone())
                                                    .build(window, cx)
                                            }),
                                    ),
                            )
                            .child(div().truncate().text_xs().text_color(muted).child(meta))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .pt(px(2.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .max_w(px(160.))
                                            .h(px(4.))
                                            .rounded_full()
                                            .bg(theme.muted)
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(gpui::relative(share))
                                                    .rounded_full()
                                                    .bg(if d.ready {
                                                        theme.success
                                                    } else {
                                                        theme.primary
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(tf(
                                                "limusic.drafts.progress",
                                                &[
                                                    ("timed", &d.done.to_string()),
                                                    ("total", &d.total.to_string()),
                                                ],
                                            )),
                                    ),
                            ),
                    )
                    .child(
                        widgets::button(("draft-open", i))
                            .outline()
                            .label(t("limusic.drafts.open"))
                            .h(px(30.))
                            .px_3()
                            .flex_none()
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
                            .when(!armed, |b| b.tooltip(t("limusic.drafts.delete_title")))
                            .h(px(30.))
                            .px_2()
                            .flex_none()
                            .on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.delete_draft(id.clone(), cx)
                                }),
                            ),
                    )
            });
            let rows: Vec<_> = rows.collect();
            card(cx).overflow_hidden().children(rows).into_any_element()
        };
        section(t("limusic.drafts.title"), Some(t("limusic.drafts.hint")), body, cx)
            .into_any_element()
    }
}

/// Where a draft stands, the most pressing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Stage {
    /// A reviewer turned down this account's last lyric for the song.
    TurnedDown,
    /// Someone else's lyric went live on the song after the draft began.
    Overtaken,
    /// This account's last lyric for the song waits for a reviewer.
    InReview,
    /// Nothing stands between it and Send.
    Ready,
    InProgress,
}

/// `mine`: this account's lyrics, newest first; `live`: the song's live revision now, `None` when
/// the service was not asked or did not answer.
fn stage(d: &DraftInfo, mine: &[MyLyric], live: Option<Option<i64>>) -> Stage {
    let mut ours = mine.iter().filter(|m| m.video_id == d.song.video_id);
    let newest = ours.clone().next();
    let ours_live = ours.find(|m| m.live).map(|m| m.revision);
    if newest.is_some_and(|m| m.status == "rejected" && !m.stale) {
        return Stage::TurnedDown;
    }
    // An edit that never kept what it began from can't tell: it says nothing rather than warn.
    let knows_base = d.base_revision.is_some() || !d.improving;
    if let Some(Some(now)) = live {
        if knows_base && Some(now) != d.base_revision && Some(now) != ours_live {
            return Stage::Overtaken;
        }
    }
    match newest {
        Some(m) if m.status == "pending" => Stage::InReview,
        _ if d.ready => Stage::Ready,
        _ => Stage::InProgress,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(improving: bool, base: Option<i64>, ready: bool) -> DraftInfo {
        DraftInfo {
            song: editor::Song {
                video_id: "aaaaaaaaaaa".into(),
                title: String::new(),
                artists: String::new(),
                album: None,
                duration: None,
                thumbnail: None,
            },
            done: 0,
            total: 0,
            saved_at: 0,
            improving,
            base_revision: base,
            ready,
        }
    }

    fn mine(revision: i64, status: &str, live: bool) -> MyLyric {
        serde_json::from_value(serde_json::json!({
            "revision": revision, "video_id": "aaaaaaaaaaa", "status": status, "live": live,
        }))
        .unwrap()
    }

    #[test]
    fn a_draft_says_the_most_pressing_thing_about_it() {
        let new = draft(false, None, false);
        assert_eq!(stage(&new, &[], None), Stage::InProgress);
        assert_eq!(stage(&draft(false, None, true), &[], Some(None)), Stage::Ready);
        // Someone's lyric went live on a song that had none.
        assert_eq!(stage(&new, &[], Some(Some(4))), Stage::Overtaken);
        // An edit of revision 4: still 4 is fine, 5 is someone else's.
        let edit = draft(true, Some(4), true);
        assert_eq!(stage(&edit, &[], Some(Some(4))), Stage::Ready);
        assert_eq!(stage(&edit, &[], Some(Some(5))), Stage::Overtaken);
        // 5 is this account's own, gone live: nothing to warn about.
        assert_eq!(stage(&edit, &[mine(5, "published", true)], Some(Some(5))), Stage::Ready);
        // Its own send waits for review; its older lyric being the live one is no warning.
        let sent = [mine(6, "pending", false), mine(5, "published", true)];
        assert_eq!(stage(&edit, &sent, Some(Some(5))), Stage::InReview);
        // Turned down outranks everything; an older refusal under a newer send does not.
        assert_eq!(stage(&edit, &[mine(6, "rejected", false)], Some(Some(9))), Stage::TurnedDown);
        // Closed because another version went live first: nobody turned it down.
        let beaten = MyLyric { stale: true, ..mine(6, "rejected", false) };
        assert_eq!(stage(&new, &[beaten], Some(Some(9))), Stage::Overtaken);
        let resent = [mine(7, "pending", false), mine(6, "rejected", false)];
        assert_eq!(stage(&edit, &resent, None), Stage::InReview);
        // An edit saved before drafts kept their base never claims the lyric moved.
        assert_eq!(stage(&draft(true, None, false), &[], Some(Some(3))), Stage::InProgress);
    }
}
