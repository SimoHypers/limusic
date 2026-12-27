//! The lyrics team (`routes/team` in the web UI), for admins and review leads: who reviews
//! Limusic Lyrics and how each one reviews, who could, and bans. Staff first, then the
//! contributors with points, best record first, so a reviewer is picked from their work. A lead
//! only makes and removes reviewers. A change shows at once and goes back if the service refuses.
//!
//! Better than the web's: each section says how many it holds, a role is a menu on the row
//! instead of a select that hides what the others are, the review record reads as a row of
//! figures with the worst one (overturned approvals) in the danger colour, and the page keeps the
//! list on screen while a search runs instead of blanking it.

use std::sync::Arc;
use std::time::Duration;

use gpui::Anchor;
use gpui::{
    div, img, prelude::*, px, AnyElement, App, Context, Div, Entity, FontWeight, Hsla,
    SharedString, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, WindowExt as _};
use limusic_core::limusic::{self, Member, ReviewStats};
use limusic_core::state::AppState;

use super::stats::Dates;
use super::tracks::Hi;
use super::{covers, nav, skeleton, toast, widgets};
use crate::i18n::{t, tf};
use crate::theme;

pub(super) struct TeamPage {
    state: Arc<AppState>,
    members: Vec<Member>,
    loading: bool,
    error: Option<String>,
    /// The account is an admin or a review lead.
    allowed: bool,
    /// The account the list was loaded for: another one never sees it.
    viewer: Option<String>,
    admin: bool,
    search: Entity<InputState>,
    /// Which search the list belongs to: an answer to an older one is dropped.
    asked: u64,
    _subs: Vec<gpui::Subscription>,
}

impl TeamPage {
    pub(super) fn new(state: Arc<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("team.search")));
        let subs = vec![cx.subscribe(&search, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.search_soon(cx);
            }
        })];
        let mut page = TeamPage {
            state,
            members: Vec::new(),
            loading: true,
            error: None,
            allowed: true,
            viewer: None,
            admin: false,
            search,
            asked: 0,
            _subs: subs,
        };
        page.refresh(cx);
        page
    }

    /// Who is asking, then the list.
    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if limusic::status(&self.state)["signed_in"] != true {
            self.members.clear();
            self.allowed = false;
        }
        self.loading = self.members.is_empty();
        self.error = None;
        let st = self.state.clone();
        nav::fetch(cx, async move { limusic::me(&st).await }, |this, me, cx| {
            match me {
                Err(e) => {
                    this.error = Some(error_text(&e));
                    this.loading = false;
                }
                Ok(a) => {
                    let who = a.as_ref().and_then(|a| a.handle.clone());
                    if who != this.viewer {
                        this.members.clear();
                        this.viewer = who;
                    }
                    let role = a.as_ref().filter(|a| !a.anonymous).map(|a| a.role.clone());
                    this.allowed = matches!(role.as_deref(), Some("admin" | "lead"));
                    this.admin = role.as_deref() == Some("admin");
                    if this.allowed {
                        this.load(cx);
                    } else {
                        this.loading = false;
                    }
                }
            }
            cx.notify();
        });
    }

    fn query(&self, cx: &App) -> String {
        self.search.read(cx).value().trim().to_string()
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.asked += 1;
        let (mine, q, st) = (self.asked, self.query(cx), self.state.clone());
        nav::fetch(
            cx,
            async move { limusic::admin_accounts(&st, &q).await },
            move |this, r, cx| {
                if mine != this.asked {
                    return;
                }
                this.loading = false;
                match r {
                    Ok(m) => {
                        this.members = m;
                        this.error = None;
                    }
                    Err(e) if e == "forbidden" => this.allowed = false,
                    Err(e) => this.error = Some(error_text(&e)),
                }
                cx.notify();
            },
        );
    }

    /// A quarter of a second after the last key: one request per pause, not per letter.
    fn search_soon(&mut self, cx: &mut Context<Self>) {
        self.asked += 1;
        let gen = self.asked;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let _ = this.update(cx, |this, cx| {
                if this.asked == gen {
                    this.load(cx);
                }
            });
        })
        .detach();
    }

    /// Optimistic: the row changes now, and comes back as it was if the service says no.
    fn change(
        &mut self,
        handle: String,
        role: Option<String>,
        banned: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let Some(at) = self.members.iter().position(|m| m.handle == handle) else { return };
        let before = (self.members[at].role.clone(), self.members[at].banned);
        if let Some(r) = &role {
            self.members[at].role = r.clone();
        }
        if let Some(b) = banned {
            self.members[at].banned = b;
        }
        cx.notify();
        let st = self.state.clone();
        let (h, r) = (handle.clone(), role.clone());
        nav::fetch(
            cx,
            async move { limusic::admin_update(&st, &h, r, banned).await },
            move |this, res, cx| {
                // Only this row goes back on a refusal: a search may have replaced the others.
                let row = this.members.iter_mut().find(|m| m.handle == handle);
                match res {
                    Ok(now) => {
                        if let Some(m) = row {
                            *m = now;
                        }
                        let said = match (&role, banned) {
                            (Some(r), _) => tf(
                                "team.role_set",
                                &[("handle", &handle), ("role", &role_label(r))],
                            ),
                            (None, Some(true)) => tf("team.banned_toast", &[("handle", &handle)]),
                            _ => tf("team.unbanned_toast", &[("handle", &handle)]),
                        };
                        toast::success(cx, said);
                    }
                    Err(e) => {
                        if let Some(m) = row {
                            (m.role, m.banned) = before;
                        }
                        toast::error(cx, error_text(&e));
                    }
                }
                cx.notify();
            },
        );
    }

    fn confirm_ban(&mut self, handle: String, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, window, cx| {
            let (me, handle) = (me.clone(), handle.clone());
            let muted = cx.theme().muted_foreground;
            widgets::dialog(dialog, window, cx)
                .w(px(420.))
                .title(tf("team.ban_title", &[("handle", &handle)]))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_4()
                        .child(div().text_sm().text_color(muted).child(t("team.ban_body")))
                        .child(widgets::dialog_footer(
                            t("team.ban"),
                            false,
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                let h = handle.clone();
                                let _ = me.update(cx, |p, cx| p.change(h, None, Some(true), cx));
                            },
                        )),
                )
        });
    }
}

fn error_text(code: &str) -> String {
    t(match code {
        "forbidden" => "team.err_forbidden",
        "own" => "team.err_own",
        "not_found" => "team.err_gone",
        _ => "review.err_unavailable",
    })
}

fn role_label(r: &str) -> String {
    t(match r {
        "admin" => "team.role_admin",
        "lead" => "team.role_lead",
        "reviewer" => "team.role_reviewer",
        _ => "team.role_user",
    })
}

/// A small heading over a part of the page, with how many it holds.
fn heading(title: String, count: Option<usize>, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .px_1()
        .flex()
        .items_center()
        .gap_2()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(muted)
        .child(title.to_uppercase())
        .children(count.map(|n| div().opacity(0.7).child(n.to_string())))
}

fn card(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .w_full()
        .overflow_hidden()
        .rounded(theme::radius_xl())
        .border_1()
        .border_color(theme.border)
        .bg(theme::extra(cx).card)
}

impl Render for TeamPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = theme.muted_foreground;
        let header = div()
            .flex()
            .items_center()
            .gap_3()
            .child(widgets::icon_button(
                "team-back",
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
                            .font_family(theme::heading())
                            .text_size(px(26.))
                            .font_weight(FontWeight::BOLD)
                            .child(t("team.title")),
                    )
                    .child(div().text_sm().text_color(muted).child(t(if self.admin {
                        "team.subtitle"
                    } else {
                        "team.subtitle_lead"
                    }))),
            );
        let mut col = div()
            .w_full()
            .max_w(px(980.))
            .mx_auto()
            .px_8()
            .pt_6()
            .pb(px(super::bar_h() + 24.))
            .flex()
            .flex_col()
            .gap_6()
            .child(header);
        if !self.allowed {
            col = col.child(
                card(cx)
                    .px_6()
                    .py_10()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size(px(44.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(theme::radius_lg())
                            .bg(theme.muted)
                            .child(widgets::icon("UserGroupIcon").size(px(20.)).text_color(muted)),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t("team.not_allowed_title")),
                    )
                    .child(
                        div()
                            .w_full()
                            .text_center()
                            .text_sm()
                            .text_color(muted)
                            .child(t("team.not_allowed")),
                    ),
            );
        } else {
            col = col.child(
                Input::new(&self.search)
                    .prefix(widgets::icon("Search01Icon").size(px(16.)).text_color(muted))
                    .cleanable(true)
                    .h(px(40.))
                    .rounded(theme::radius_4xl()),
            );
            if self.loading {
                col = col.child(
                    card(cx)
                        .flex()
                        .flex_col()
                        .children((0..5).map(|_| div().px_4().py_3().child(skeleton::row(true)))),
                );
            } else if let Some(e) = self.error.clone() {
                let me = cx.entity().downgrade();
                col = col.child(widgets::error_state("team-error", &e, cx, move |_, cx| {
                    let _ = me.update(cx, |p, cx| p.refresh(cx));
                }));
            } else {
                col = col.children(self.sections(window, cx));
            }
        }
        div().id("team").size_full().overflow_y_scroll().child(col)
    }
}

impl TeamPage {
    fn sections(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let searching = !self.query(cx).is_empty();
        let dates =
            Dates::new(crate::i18n::current(self.state.db.get_setting("locale").as_deref()));
        let now = chrono::Utc::now().timestamp();
        let (staff, others): (Vec<&Member>, Vec<&Member>) = if searching {
            (Vec::new(), self.members.iter().collect())
        } else {
            self.members.iter().partition(|m| m.role != "user")
        };
        let mut out = Vec::new();
        if !staff.is_empty() {
            let rows: Vec<AnyElement> = staff
                .iter()
                .enumerate()
                .map(|(i, m)| self.row(m, true, i == 0, &dates, now, cx))
                .collect();
            out.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(heading(t("team.staff"), Some(staff.len()), cx))
                    .child(card(cx).children(rows))
                    .into_any_element(),
            );
        }
        let muted = cx.theme().muted_foreground;
        let body = if others.is_empty() {
            card(cx)
                .px_4()
                .py_4()
                .flex()
                .items_center()
                .gap_3()
                .text_sm()
                .text_color(muted)
                .child(widgets::icon("UserIcon").size(px(16.)).text_color(muted))
                .child(div().flex_1().min_w_0().child(t(if searching {
                    "team.no_results"
                } else {
                    "team.no_contributors"
                })))
                .into_any_element()
        } else {
            let rows: Vec<AnyElement> = others
                .iter()
                .enumerate()
                .map(|(i, m)| self.row(m, m.role != "user", i == 0, &dates, now, cx))
                .collect();
            card(cx).children(rows).into_any_element()
        };
        out.push(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(heading(
                    t(if searching { "team.results" } else { "team.top" }),
                    (!others.is_empty()).then_some(others.len()),
                    cx,
                ))
                .when(!searching, |d| {
                    d.child(div().px_1().text_sm().text_color(muted).child(t("team.top_hint")))
                })
                .child(body)
                .into_any_element(),
        );
        out
    }

    /// One account: who, their record, what can be changed about them.
    fn row(
        &self,
        m: &Member,
        picker: bool,
        first: bool,
        dates: &Dates,
        now: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let can_change = !m.you && (self.admin || m.role == "user" || m.role == "reviewer");
        let initial = m.handle.chars().next().map_or("?".into(), |c| c.to_uppercase().to_string());
        let avatar = div()
            .size(px(38.))
            .flex_none()
            .rounded_full()
            .overflow_hidden()
            .bg(theme.muted)
            .flex()
            .items_center()
            .justify_center()
            .text_sm()
            .font_weight(FontWeight::BOLD)
            .text_color(muted)
            .map(|d| match m.avatar_url.clone() {
                Some(url) => d.child(img(covers::net(url)).size_full()),
                None => d.child(initial),
            });
        let joined = chrono::DateTime::from_timestamp(m.joined_at, 0)
            .map(|d| dates.medium(d.with_timezone(&chrono::Local).date_naive()))
            .unwrap_or_default();
        let who = div()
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
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(m.handle.clone()),
                    )
                    .when(m.you, |d| {
                        d.child(div().flex_none().text_sm().text_color(muted).child(t("team.you")))
                    })
                    .when(m.banned, |d| d.child(pill(t("team.banned"), theme.danger))),
            )
            .child(div().text_xs().text_color(muted).child(format!(
                "{} · {}",
                tf(
                    "team.stats",
                    &[
                        ("score", &m.score.to_string()),
                        ("approved", &m.approved.to_string()),
                        ("rejected", &m.rejected.to_string()),
                    ],
                ),
                tf("team.joined", &[("when", &joined)]),
            )));
        let handle = m.handle.clone();
        let control: AnyElement = if !can_change {
            div()
                .flex_none()
                .px_3()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(muted)
                .child(role_label(&m.role))
                .into_any_element()
        } else if picker {
            let roles: &[&str] = if self.admin {
                &["user", "reviewer", "lead", "admin"]
            } else {
                &["user", "reviewer"]
            };
            let me = cx.entity().downgrade();
            let (current, h) = (m.role.clone(), handle.clone());
            widgets::button(SharedString::from(format!("role-{handle}")))
                .outline()
                .label(role_label(&m.role))
                .icon(Icon::new(Hi("ArrowDown01Icon")))
                .h(px(32.))
                .px_3()
                .flex_none()
                .tooltip(tf("team.role_for", &[("handle", &handle)]))
                .on_click(|_, _, cx| cx.stop_propagation())
                .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu: PopupMenu, _, _| {
                    for r in roles {
                        let (me, h, r) = (me.clone(), h.clone(), r.to_string());
                        let on = current == r;
                        menu = menu.item(PopupMenuItem::new(role_label(&r)).checked(on).on_click(
                            move |_, _, cx| {
                                if !on {
                                    let _ = me.update(cx, |p, cx| {
                                        p.change(h.clone(), Some(r.clone()), None, cx)
                                    });
                                }
                            },
                        ));
                    }
                    menu
                })
                .into_any_element()
        } else {
            let me = cx.entity().downgrade();
            let h = handle.clone();
            widgets::button(SharedString::from(format!("promote-{handle}")))
                .outline()
                .label(t("team.make_reviewer"))
                .h(px(32.))
                .px_3()
                .flex_none()
                .disabled(m.banned)
                .on_click(move |_, _, cx| {
                    let _ = me
                        .update(cx, |p, cx| p.change(h.clone(), Some("reviewer".into()), None, cx));
                })
                .into_any_element()
        };
        let more = (!m.you).then(|| {
            let me = cx.entity().downgrade();
            let (h, banned, admin) = (handle.clone(), m.banned, self.admin);
            widgets::button(SharedString::from(format!("more-{handle}")))
                .custom(widgets::ghost(muted, cx))
                .icon(Icon::new(Hi("MoreHorizontalIcon")))
                .size(px(32.))
                .flex_none()
                .tooltip(tf("team.more", &[("handle", &handle)]))
                .on_click(|_, _, cx| cx.stop_propagation())
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu: PopupMenu, _, _| {
                    let page = format!("https://limusic.app/lyrics/?u={h}");
                    let (me, h) = (me.clone(), h.clone());
                    let menu = menu.item(
                        PopupMenuItem::new(t("team.open_profile"))
                            .icon(Icon::new(Hi("Link04Icon")))
                            .on_click(move |_, _, cx| cx.open_url(&page)),
                    );
                    if !admin {
                        return menu;
                    }
                    menu.separator().item(
                        PopupMenuItem::new(t(if banned { "team.unban" } else { "team.ban" }))
                            .icon(Icon::new(Hi("Cancel01Icon")))
                            .on_click(move |_, window, cx| {
                                let h = h.clone();
                                let _ = me.update(cx, |p, cx| {
                                    if banned {
                                        p.change(h, None, Some(false), cx);
                                    } else {
                                        p.confirm_ban(h, window, cx);
                                    }
                                });
                            }),
                    )
                })
        });
        let record = m
            .reviews
            .as_ref()
            .filter(|r| m.role != "user" || r.total > 0)
            .map(|r| review_record(r, now, dates, fg, muted, theme.danger, theme.border));
        div()
            .w_full()
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_3()
            .when(!first, |d| d.border_t_1().border_color(theme.border.opacity(0.6)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(avatar)
                    .child(who)
                    .child(control)
                    .children(more),
            )
            .children(record)
            .into_any_element()
    }
}

fn pill(text: String, tone: Hsla) -> Div {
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

/// How one account reviews, from the service's review log: a row of figures under the name.
fn review_record(
    r: &ReviewStats,
    now: i64,
    dates: &Dates,
    fg: Hsla,
    muted: Hsla,
    danger: Hsla,
    border: Hsla,
) -> Div {
    let last =
        r.last_at.map_or_else(|| t("team.stat_never"), |at| super::bell::ago(at, now, dates));
    let figure = |label: &str, value: String, tone: Hsla| {
        div()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(t(label).to_uppercase()),
            )
            .child(
                div()
                    .truncate()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tone)
                    .child(value),
            )
    };
    let overturned = if r.overturned > 0 { danger } else { fg };
    div()
        .ml(px(50.))
        .px_3()
        .py_2()
        .rounded(theme::radius_lg())
        .border_1()
        .border_color(border.opacity(0.6))
        .grid()
        .grid_cols(4)
        .gap_x_4()
        .gap_y_2()
        .child(figure("team.stat_reviewed", r.total.to_string(), fg))
        .child(figure("team.stat_30_days", r.last_30_days.to_string(), fg))
        .child(figure("team.stat_approved", r.approved.to_string(), fg))
        .child(figure("team.stat_fixed", r.fixed.to_string(), fg))
        .child(figure("team.stat_rejected", r.rejected.to_string(), fg))
        .child(figure("team.stat_taken_down", r.taken_down.to_string(), fg))
        .child(figure("team.stat_overturned", r.overturned.to_string(), overturned))
        .child(figure("team.stat_last", last, fg))
}
