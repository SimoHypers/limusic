//! Adding a friend: the link that makes whoever opens it one, and the question before you become
//! one through somebody else's.

use base64::Engine as _;
use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, px, AnyElement, App, ClipboardItem,
    Context, Div, Entity, FontWeight, SharedString, Subscription, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, WindowExt as _};
use limusic_core::friends::{clean_code, Link, LinkOwner, Phase};

use super::super::tracks::Hi;
use super::super::widgets::{button, dialog_footer_icon, ghost, selectable};
use super::super::{cards, nav, stats};
use super::profile::{dialog, field, jpeg_src, open_setup, spaced};
use super::{act, model, round, tint, toast, words};
use crate::i18n::{t, tf};
use crate::theme;

const PAGE: &str = "https://limusic.app/friend/#";
/// Letters of a link's code.
const CODE: usize = 10;

/// The code in a friend link, as it is opened (`limusic://friend/…`) or sent (the web page's).
pub(in crate::ui) fn code_in(link: &str) -> Option<String> {
    let link = link.trim();
    let bare = link.strip_prefix("https://").or_else(|| link.strip_prefix("http://"));
    let code = match link.strip_prefix("limusic://friend") {
        Some(rest) => rest,
        None => {
            bare?.strip_prefix("limusic.app/friend")?.trim_start_matches('/').strip_prefix('#')?
        }
    };
    Some(clean_code(code)).filter(|c| c.len() == CODE)
}

/// "Add friend": your link, and a place for the code you were sent.
pub(in crate::ui) fn open(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Invite::new(false, window, cx));
    view.update(cx, |v, cx| v.load(cx));
    let body = move || view.clone().into_any_element();
    dialog("UserAdd01Icon", t("friends.add"), 480., body, window, cx)
}

/// Your link and its code: on the page while there is no friend yet, else in a dialog.
pub(super) struct Invite {
    page: bool,
    link: Option<Link>,
    loading: bool,
    code: Entity<InputState>,
    _subs: [Subscription; 2],
}

impl Invite {
    pub fn new(page: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let code =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("friends.code_placeholder")));
        let friends = model(cx);
        let subs = [
            cx.subscribe_in(&code, window, |this: &mut Self, _, ev: &InputEvent, window, cx| {
                match ev {
                    InputEvent::PressEnter { .. } => this.enter(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            }),
            cx.observe(&friends, |this, f, cx| {
                match f.read(cx).view.phase {
                    // Signed out: another profile's link is not this one's.
                    Phase::Off => this.link = None,
                    // The profile was just made, or the server is back.
                    Phase::On if this.page && this.link.is_none() => this.load(cx),
                    _ => {}
                }
                cx.notify();
            }),
        ];
        Invite { page, link: None, loading: false, code, _subs: subs }
    }

    /// The link as it stands now: how many it still works for changes as people open it.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let view = &model(cx).read(cx).view;
        // The page shows it to someone with no friends only: nothing to ask for otherwise.
        if view.phase != Phase::On || (self.page && !view.friends.is_empty()) {
            return;
        }
        self.ask(false, cx)
    }

    fn ask(&mut self, new: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.loading, true) {
            return;
        }
        let s = nav::state(cx).friends.clone();
        let job = limusic_core::rt::spawn(async move { s.link(new).await });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|_| Err("internal".into()));
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match got {
                    Ok(link) => this.link = Some(link),
                    Err(e) => toast::error(cx, words(&e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.code.read(cx).value().to_string();
        let code = code_in(&typed).unwrap_or_else(|| clean_code(&typed));
        if !code.is_empty() {
            self.code.update(cx, |i, cx| i.set_value("", window, cx));
            confirm(code, window, cx)
        }
    }

    fn card(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let code = self.link.as_ref().map(|l| l.code.clone()).unwrap_or_default();
        let works = self.link.as_ref().map(|l| {
            let lang = nav::state(cx).db.get_setting("locale");
            let dates = stats::Dates::new(crate::i18n::current(lang.as_deref()));
            let date = chrono::DateTime::from_timestamp(l.expires_at, 0)
                .map(|d| dates.medium(d.with_timezone(&chrono::Local).date_naive()))
                .unwrap_or_default();
            match l.left {
                1 => tf("friends.works_for_one", &[("date", &date)]),
                n => tf("friends.works_for", &[("count", &n.to_string()), ("date", &date)]),
            }
        });
        let off = code.is_empty();
        let (link, copy) = (format!("{PAGE}{code}"), code.clone());
        let put = |text: String| {
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                toast::success(cx, t("friends.copied"));
            }
        };
        let big = if self.page { 40. } else { 34. };
        div()
            .flex()
            .flex_col()
            .when(self.page, |d| {
                d.child(
                    div()
                        .font_family(theme::heading())
                        .text_2xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("friends.invite_title")),
                )
            })
            .child(div().mt_1().text_color(muted).child(t("friends.invite_desc")))
            .child(
                div()
                    .mt_4()
                    .h(px(big * 1.3))
                    .font_family(theme::heading())
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(big))
                    .line_height(px(big * 1.3))
                    .child(selectable("friends-link-code", spaced(&code, CODE / 2))),
            )
            .child(
                div().min_h(px(20.)).text_sm().text_color(muted).child(works.unwrap_or_default()),
            )
            .child(
                div()
                    .mt_4()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button("friends-copy-link")
                            .primary()
                            .icon(Icon::new(Hi("Link04Icon")))
                            .label(t("player.copy_link"))
                            .h(px(40.))
                            .px_4()
                            .disabled(off)
                            .on_click(put(link)),
                    )
                    .child(
                        button("friends-copy-code")
                            .outline()
                            .icon(Icon::new(Hi("Copy01Icon")))
                            .label(t("friends.copy_code"))
                            .h(px(40.))
                            .px_4()
                            .disabled(off)
                            .on_click(put(copy)),
                    )
                    .child(
                        button("friends-new-link")
                            .custom(ghost(muted, cx))
                            .label(t("friends.new_link"))
                            .tooltip(t("friends.new_link_hint"))
                            .h(px(40.))
                            .px_3()
                            .disabled(off || self.loading)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ask(true, cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    /// What the friend sees when they open it.
    fn preview(&self, cx: &App) -> Div {
        let me = &model(cx).read(cx).view.me;
        let theme = cx.theme();
        let own = tint(me.face.tint);
        let (from, to) = (0.34, 0.12);
        let base = theme::extra(cx).card;
        div()
            .flex_1()
            .min_w_0()
            .rounded_r(theme::radius_2xl())
            .bg(linear_gradient(
                160.,
                linear_color_stop(base.blend(own.opacity(from)), 0.),
                linear_color_stop(base.blend(own.opacity(to)), 1.),
            ))
            .p_8()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .text_center()
            .child(super::face(&me.face, &me.name, 104., cx))
            .child(
                div()
                    .max_w(px(340.))
                    .font_family(theme::heading())
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tf("friends.wants", &[("name", &me.name)])),
            )
            .child(div().text_sm().text_color(theme.muted_foreground).child(t("friends.they_see")))
    }

    fn got_code(&self, cx: &mut Context<Self>) -> Div {
        let empty = clean_code(&self.code.read(cx).value()).is_empty();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .gap_y_2()
            .child(div().child(t("friends.got_code")))
            .child(field(&self.code, if self.page { 190. } else { 140. }, cx))
            .child(
                button("friends-code-go")
                    .outline()
                    .label(t("common.add"))
                    .h(px(34.))
                    .px_4()
                    .disabled(empty)
                    .on_click(cx.listener(|this, _, window, cx| this.enter(window, cx))),
            )
    }
}

impl Render for Invite {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = self.card(cx);
        let enter = self.got_code(cx);
        let theme = cx.theme();
        if !self.page {
            return div()
                .flex()
                .flex_col()
                .gap_5()
                .child(card)
                .child(div().h(px(1.)).bg(theme.border))
                .child(enter)
                .into_any_element();
        }
        let wide = super::super::detail::page_width(window, cx) >= 860.;
        let radius = theme::radius_2xl();
        div()
            .child(
                div()
                    .relative()
                    .flex()
                    .rounded(radius)
                    .bg(theme::extra(cx).card)
                    .child(div().flex_1().min_w_0().p_8().child(card))
                    .when(wide, |d| d.child(self.preview(cx)))
                    .child(cards::hairline(radius, theme.foreground)),
            )
            .child(div().mt_6().child(enter))
            .into_any_element()
    }
}

// --- Somebody else's link -------------------------------------------------------------------------

/// Ask who a code is from, then ask whether to add them: nobody becomes a friend by a click on a
/// link alone.
pub(in crate::ui) fn confirm(code: String, window: &mut Window, cx: &mut App) {
    let s = nav::state(cx).friends.clone();
    let asked = code.clone();
    let job = limusic_core::rt::spawn(async move { s.look(&asked).await });
    window
        .spawn(cx, async move |cx| {
            let got = job.await.unwrap_or_else(|_| Err("internal".into()));
            let _ = cx.update(|window, cx| match got {
                Ok(owner) => question(code, owner, window, cx),
                Err(e) => toast::error(cx, words(&e)),
            });
        })
        .detach();
}

fn question(code: String, owner: LinkOwner, window: &mut Window, cx: &mut App) {
    let picture = owner
        .picture
        .as_deref()
        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
        .map(jpeg_src);
    let owner = std::rc::Rc::new(owner);
    let body = move || {
        Question { code: code.clone(), owner: owner.clone(), picture: picture.clone() }
            .into_any_element()
    };
    dialog("UserAdd01Icon", t("friends.add"), 420., body, window, cx)
}

#[derive(IntoElement)]
struct Question {
    code: String,
    owner: std::rc::Rc<LinkOwner>,
    picture: Option<gpui::ImageSource>,
}

impl RenderOnce for Question {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let ready = nav::state(cx).friends.signed_in();
        let (owner, code) = (self.owner, self.code);
        let desc: SharedString =
            t(if ready { "friends.add_desc" } else { "friends.add_setup_first" }).into();
        let ok = t(if ready { "friends.add" } else { "friends.start" });
        let face: AnyElement = round(self.picture, &owner.face, &owner.name, 96., cx);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_4()
            .child(face)
            .child(
                div()
                    .text_center()
                    .child(
                        div()
                            .font_family(theme::heading())
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tf("friends.add_title", &[("name", &owner.name)])),
                    )
                    .child(div().mt_1().text_sm().text_color(muted).child(desc)),
            )
            .child(div().w_full().child(dialog_footer_icon(
                ok,
                Some("UserAdd01Icon"),
                false,
                move |_, window, cx| {
                    window.close_dialog(cx);
                    match ready {
                        true => accept(code.clone(), cx),
                        false => open_setup(Some(code.clone()), window, cx),
                    }
                },
            )))
    }
}

/// Add whoever the code is from.
pub(super) fn accept(code: String, cx: &mut App) {
    act(
        cx,
        move |s| async move { s.add(&code).await },
        |f, cx| {
            let line = tf("friends.toast_friend", &[("name", &f.name)]);
            let art = move |cx: &App| super::face(&f.face, &f.name, 36., cx);
            toast::from_friend(cx, std::rc::Rc::new(art), line, None)
        },
    );
}

#[cfg(test)]
mod tests {
    use super::code_in;

    #[test]
    fn a_friend_link_in_every_form() {
        for link in [
            "https://limusic.app/friend/#K7QM2XPT9A",
            " https://limusic.app/friend#K7QM2-XPT9A ",
            "http://limusic.app/friend/#k7qm2xpt9a",
            "limusic://friend/K7QM2XPT9A",
            "limusic://friend/K7QM2XPT9A/",
        ] {
            assert_eq!(code_in(link).as_deref(), Some("K7QM2XPT9A"), "{link}");
        }
        for link in [
            "https://limusic.app/friend/",
            "https://limusic.app/listen/#K7QM2XPT9A",
            "https://limusic.app.evil.example/friend/#K7QM2XPT9A",
            "limusic://friend/K7QM",
            "K7QM2XPT9A",
        ] {
            assert_eq!(code_in(link), None, "{link}");
        }
    }
}
