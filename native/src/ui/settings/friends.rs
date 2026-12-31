//! Friends: the profile itself, what friends see, how to get back into it, and the way out. What is
//! about other people hangs under the title bar (`ui/friends/`).

use std::future::Future;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, App, ClipboardItem, Context, Div, FontWeight, SharedString,
    WeakEntity, Window,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _};
use limusic_core::friends::{Blocked, Device, FriendsSession, Phase};

use super::super::friends::{act, ask, come_back, face, hidden, model, profile, NOTIFY};
use super::super::tracks::Hi;
use super::super::widgets::{self, button, danger, dialog_footer, ghost, icon};
use super::super::{nav, stats, toast};
use super::rows::{self, Row, Section};
use super::Settings;
use crate::i18n::{t, tf};
use crate::theme;

/// What only this tab asks the server for.
#[derive(Default)]
pub(super) struct Account {
    devices: Vec<Device>,
    blocked: Vec<Blocked>,
    /// The recovery code is readable.
    shown: bool,
    /// The code another device can come in with, while it is up.
    adding: Option<String>,
}

impl Settings {
    pub(super) fn friends_opened(&mut self, cx: &mut Context<Self>) {
        self.friends = Account::default();
        if !self.state.friends.signed_in() {
            return;
        }
        let s = self.state.friends.clone();
        let job = limusic_core::rt::spawn(async move { (s.devices().await, s.blocked().await) });
        cx.spawn(async move |this, cx| {
            let Ok((devices, blocked)) = job.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.friends.devices = devices.unwrap_or_default();
                this.friends.blocked = blocked.unwrap_or_default();
                cx.notify();
            });
        })
        .detach();
    }

    /// Run an action and read the lists again after it.
    fn friends_do<F>(
        &self,
        job: impl FnOnce(Arc<FriendsSession>) -> F,
        shown: bool,
        cx: &mut Context<Self>,
    ) where
        F: Future<Output = Result<(), String>> + Send + 'static,
    {
        let this = cx.entity().downgrade();
        act(cx, job, move |(), cx| {
            let _ = this.update(cx, |this, cx| {
                this.friends_opened(cx);
                this.friends.shown = shown;
                cx.notify();
            });
        });
    }

    pub(super) fn friends(&mut self, cx: &mut Context<Self>) -> Vec<Section> {
        let view = model(cx).read(cx).view.clone();
        let privacy = Section::plain(vec![Row::new("friends.privacy").below(privacy(cx))]);
        if view.phase == Phase::Off {
            let have = rows::outline("friends-have", t("friends.have_profile"), |_, window, cx| {
                profile::open_restore(window, cx)
            });
            let start = button("friends-start")
                .label(t("friends.start"))
                .px_3()
                .on_click(|_, window, cx| profile::open_setup(None, window, cx));
            let buttons = div().flex().flex_wrap().gap_2();
            // No search entry of its own: the tab's says the same.
            let title = "friends.title";
            let row = Row::new(title);
            if view.way_back {
                let back = button("friends-back")
                    .primary()
                    .label(t("friends.sign_in_again"))
                    .px_3()
                    .on_click(|_, _, cx| come_back(cx));
                let start = start.outline();
                let row = row
                    .hint("friends.signed_out_back")
                    .below(buttons.child(back).child(start).child(have));
                let out = Row::new("friends.sign_out").hint("friends.forget_hint").control(leave());
                return vec![
                    Section::plain(vec![row, self.friends_code(cx)]),
                    privacy,
                    Section::plain(vec![out]),
                ];
            }
            let hint =
                if view.signed_out { "friends.signed_out_note" } else { "friends.intro_text" };
            let row = row.hint(hint).below(buttons.child(start.primary()).child(have));
            return vec![Section::plain(vec![row]), privacy];
        }
        let muted = cx.theme().muted_foreground;
        let count = match view.friends.len() {
            1 => t("friends.one_friend"),
            n => tf("friends.friends_count", &[("count", &n.to_string())]),
        };
        let me = div()
            .flex()
            .items_center()
            .gap_4()
            .child(face(&view.me.face, &view.me.name, 48., cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(view.me.name.clone()),
                    )
                    .child(div().text_xs().text_color(muted).child(count)),
            )
            .child(
                rows::outline("friends-edit", t("friends.edit_title"), |_, window, cx| {
                    profile::open_edit(window, cx)
                })
                .flex_none(),
            );
        let sharing = rows::switch("friends-sharing", view.me.sharing, |on, _, cx| {
            act(cx, move |s| async move { s.set_sharing(on).await }, hidden)
        });
        let mut out = vec![
            Section::plain(vec![
                Row::new("friends.edit_title").untitled().below(me),
                Row::new("friends.shares").hint("friends.shares_hint").control(sharing),
                Row::new("friends.notify").hint("friends.notify_hint").control(self.flag(
                    NOTIFY,
                    true,
                    cx,
                    |_, _, _| {},
                )),
            ]),
            Section::new(
                "friends.another_device",
                vec![self.friends_code(cx), self.friends_devices(cx)],
            ),
        ];
        if !self.friends.blocked.is_empty() {
            let row = Row::new("friends.blocked").hint("friends.blocked_hint");
            out.push(Section::plain(vec![row.below(self.friends_blocked(cx))]));
        }
        out.push(privacy);
        let delete = button("friends-delete")
            .custom(danger(cx))
            .icon(Icon::new(Hi("Delete02Icon")))
            .label(t("common.delete"))
            .px_3()
            .on_click(|_, window, cx| {
                let (title, desc) = (t("friends.delete_title"), t("friends.delete_desc"));
                ask(title, desc, t("common.delete"), "Delete02Icon", true, window, cx, |_, cx| {
                    act(cx, |s| async move { s.delete().await }, |(), _| {})
                })
            });
        out.push(Section::plain(vec![
            Row::new("friends.sign_out").hint("friends.sign_out_hint").control(leave()),
            Row::new("friends.delete_profile").hint("friends.delete_hint").control(delete),
        ]));
        out
    }

    /// The recovery code in one box: covered until it is clicked, and copied without that.
    fn friends_code(&self, cx: &mut Context<Self>) -> Row {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let row = Row::new("friends.recovery_title");
        let Some(code) = self.state.friends.recovery() else {
            let new = button("friends-code-new")
                .outline()
                .label(t("friends.new_code"))
                .px_3()
                .on_click(cx.listener(|this, _, _, cx| {
                    let new =
                        |s: Arc<FriendsSession>| async move { s.new_recovery().await.map(|_| ()) };
                    this.friends_do(new, true, cx)
                }));
            return row.hint("friends.recovery_none").control(new).wraps();
        };
        let shown = self.friends.shown;
        let code = profile::spaced(&code, 4);
        let text = match shown {
            true => code.clone(),
            false => profile::spaced(&"•".repeat(profile::RECOVERY), 4),
        };
        let words = t(if shown { "friends.hide" } else { "friends.show" });
        let read = div()
            .id("friends-code-read")
            .flex_1()
            .min_w_0()
            .truncate()
            .cursor_pointer()
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .text_color(if shown { fg } else { muted })
            .child(text)
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(words.clone()).build(window, cx)
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.friends.shown = !this.friends.shown;
                this.state.friends.code_read();
                cx.notify();
            }));
        let copy = copy_code(code, cx);
        row.hint("friends.recovery_desc").below(rows::inset(cx).child(read).child(copy))
    }

    fn friends_devices(&self, cx: &mut Context<Self>) -> Row {
        let muted = cx.theme().muted_foreground;
        let today = chrono::Utc::now().timestamp() / 86_400;
        let row = |d: &Device| {
            let glyph = match d.name.as_str() {
                "Android" | "iPhone" | "Phone" => "SmartPhone01Icon",
                _ => "LaptopIcon",
            };
            let when = match d {
                d if d.this => Some(t("friends.this_device")),
                d if d.day == today => Some(t("friends.today")),
                d => chrono::DateTime::from_timestamp(d.day * 86_400, 0).map(|at| {
                    let lang = self.state.db.get_setting("locale");
                    stats::Dates::new(crate::i18n::current(lang.as_deref())).medium(at.date_naive())
                }),
            };
            let (id, name, this) = (d.id.clone(), d.name.clone(), d.this);
            let end = (!this).then(|| {
                button(SharedString::from(format!("friends-end-{id}")))
                    .custom(ghost(muted, cx))
                    .flex_none()
                    .label(t("nav.sign_out"))
                    .small()
                    .px(px(10.))
                    .on_click(cx.listener(move |_, _, window, cx| {
                        let tab = cx.entity().downgrade();
                        let view = cx.new(|_| End { tab, id: id.clone(), new_code: false });
                        let body = move || view.clone().into_any_element();
                        let title = tf("friends.end_title", &[("name", &name)]);
                        profile::dialog(title, 420., body, window, cx)
                    }))
            });
            one(glyph, d.name.clone(), when, end.map(|b| b.into_any_element()), cx)
        };
        let list: Vec<_> = self.friends.devices.iter().map(row).collect();
        let code = self.friends.adding.as_ref().map(|code| {
            div()
                .p_4()
                .rounded(theme::radius_lg())
                .bg(cx.theme().muted.opacity(0.6))
                .child(
                    div()
                        .font_family(theme::heading())
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .child(widgets::selectable(
                            "friends-device-code",
                            profile::spaced(code, 4),
                        )),
                )
                .child(div().mt_1().text_xs().text_color(muted).child(tf(
                    "friends.add_device_desc",
                    &[("button", &t("friends.have_profile"))],
                )))
        });
        let add =
            button("friends-device-add").outline().label(t("friends.add_device")).px_3().on_click(
                cx.listener(|_, _, _, cx| {
                    let this = cx.entity().downgrade();
                    let show = move |code, cx: &mut gpui::App| {
                        let _ = this.update(cx, |this, cx| {
                            this.friends.adding = Some(code);
                            cx.notify();
                        });
                    };
                    act(cx, |s| async move { s.device_code().await }, show)
                }),
            );
        Row::new("friends.devices")
            .hint("friends.devices_hint")
            .control(add)
            // Empty until the server says, or for good without a connection.
            .below(div().flex().flex_col().gap_2().children(code).children(list))
    }

    fn friends_blocked(&self, cx: &mut Context<Self>) -> Div {
        let rows = self.friends.blocked.iter().map(|b| {
            let id = b.id.clone();
            let back = button(SharedString::from(format!("friends-unblock-{id}")))
                .custom(ghost(cx.theme().muted_foreground, cx))
                .flex_none()
                .label(t("friends.unblock"))
                .small()
                .px(px(10.))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let (id, shown) = (id.clone(), this.friends.shown);
                    this.friends_do(|s| async move { s.unblock(&id).await }, shown, cx)
                }));
            one("UserBlock01Icon", b.name.clone(), None, Some(back.into_any_element()), cx)
        });
        let rows: Vec<_> = rows.collect();
        div().flex().flex_col().gap_2().children(rows)
    }
}

/// Signing another device out. The recovery code on one that is lost would still work, so the same
/// step offers a new one.
struct End {
    tab: WeakEntity<Settings>,
    id: String,
    new_code: bool,
}

impl Render for End {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let set = cx.listener(|this, on: &bool, _, cx| {
            this.new_code = *on;
            cx.notify();
        });
        let flick =
            rows::switch("friends-end-code", self.new_code, move |on, w, cx| set(&on, w, cx));
        let new_code = div()
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().child(t("friends.end_new_code")))
                    .child(
                        div()
                            .mt_1()
                            .text_xs()
                            .text_color(muted)
                            .child(t("friends.end_new_code_hint")),
                    ),
            )
            .child(div().flex_none().child(flick));
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(div().text_sm().text_color(muted).child(t("friends.end_desc")))
            .child(new_code)
            .child(dialog_footer(
                t("nav.sign_out"),
                false,
                cx.listener(|this, _, window, cx| {
                    let (id, new_code) = (this.id.clone(), this.new_code);
                    let _ = this.tab.update(cx, |tab, cx| {
                        let shown = tab.friends.shown || new_code;
                        let end = |s: Arc<FriendsSession>| async move {
                            s.end_device(&id, new_code).await
                        };
                        tab.friends_do(end, shown, cx)
                    });
                    window.close_dialog(cx);
                }),
            ))
    }
}

/// The button that puts the recovery code on the clipboard.
fn copy_code(code: String, cx: &App) -> Button {
    button("friends-code-copy")
        .custom(ghost(cx.theme().foreground, cx))
        .icon(Icon::new(Hi("Copy01Icon")))
        .tooltip(t("friends.copy_code"))
        .small()
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
            nav::state(cx).friends.code_read();
            toast::success(cx, t("friends.copied"));
        })
}

/// Signing this device out, after a question.
fn leave() -> Button {
    rows::outline("friends-out", t("nav.sign_out"), |_, window, cx| {
        let title = t("friends.sign_out_title");
        profile::dialog(title, 420., || Leave.into_any_element(), window, cx)
    })
}

/// The question before that, with the code to come back by: it goes from this device as well.
#[derive(IntoElement)]
struct Leave;

impl RenderOnce for Leave {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let words = |key: &str| div().text_sm().text_color(muted).child(t(key));
        let code = nav::state(cx).friends.recovery();
        let code = match code {
            None => words("friends.sign_out_no_code"),
            Some(code) => {
                let dots = profile::spaced(&"•".repeat(profile::RECOVERY), 4);
                let dots = div().flex_1().min_w_0().truncate().text_sm().child(dots);
                rows::inset(cx)
                    .text_color(muted)
                    .child(dots)
                    .child(copy_code(profile::spaced(&code, 4), cx))
            }
        };
        div().flex().flex_col().gap_4().child(words("friends.sign_out_desc")).child(code).child(
            div().mt_2().child(dialog_footer(t("nav.sign_out"), false, |_, window, cx| {
                window.close_dialog(cx);
                let told = |told: bool, cx: &mut App| {
                    if !told {
                        toast::info(cx, t("friends.signed_out_here"));
                    }
                };
                act(cx, |s| async move { Ok(s.sign_out().await) }, told)
            })),
        )
    }
}

/// What Friends is and is not, as three plain facts, and the way to all of it.
fn privacy(cx: &Context<Settings>) -> Div {
    let muted = cx.theme().muted_foreground;
    let fact = |glyph, key: &str| {
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(icon(glyph).size(px(18.)).flex_none().text_color(muted))
            .child(div().flex_1().min_w_0().text_xs().text_color(muted).child(t(key)))
    };
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(fact("UserCircleIcon", "friends.privacy_apart"))
        .child(fact("MusicNote03Icon", "friends.privacy_songs"))
        .child(fact("Tick02Icon", "friends.privacy_yours"))
        .child(div().flex().text_xs().text_color(muted).child(profile::privacy_link(cx)))
}

/// A device or someone blocked: what it is, its name, when, and what can be done.
fn one(
    glyph: &'static str,
    name: String,
    when: Option<String>,
    end: Option<AnyElement>,
    cx: &Context<Settings>,
) -> Div {
    let muted = cx.theme().muted_foreground;
    rows::inset(cx)
        .min_h(px(40.))
        .gap_3()
        .child(icon(glyph).size(px(18.)).flex_none().text_color(muted))
        .child(div().flex_1().min_w_0().truncate().text_sm().child(name))
        .children(when.map(|w| {
            let last = end.is_none();
            div().flex_none().when(last, |d| d.pr_2()).text_xs().text_color(muted).child(w)
        }))
        .children(end)
}
