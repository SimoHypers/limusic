//! Adding a friend: the link that makes whoever opens it one, and the question before you become
//! one through somebody else's.

use base64::Engine as _;
use gpui::{
    div, prelude::*, px, AnyElement, App, ClipboardItem, Context, Div, Entity, FontWeight,
    SharedString, Subscription, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, WindowExt as _};
use limusic_core::friends::{clean_code, Link, LinkOwner, Phase};

use super::super::tracks::Hi;
use super::super::widgets::{button, dialog_footer, ghost};
use super::super::{nav, stats};
use super::profile::{dialog, field, jpeg_src, label, open_setup};
use super::{act, model, round, toast, words};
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
    dialog(t("friends.add"), 448., body, window, cx)
}

/// Your link, and a field for one you were sent: on the page while there is no friend yet, else in
/// a dialog.
pub(super) struct Invite {
    page: bool,
    link: Option<Link>,
    loading: bool,
    /// Just copied: the button says so for a moment. The count keeps an older click's timer from
    /// ending a newer one's.
    copied: bool,
    copies: u32,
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
        Invite { page, link: None, loading: false, copied: false, copies: 0, code, _subs: subs }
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

    fn copy(&mut self, url: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        self.copied = true;
        self.copies += 1;
        let n = self.copies;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(1800)).await;
            let _ = this.update(cx, |this, cx| {
                if this.copies == n {
                    this.copied = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The link in a box with its Copy, and how long it works under it.
    fn link(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let url = self.link.as_ref().map(|l| format!("{PAGE}{}", l.code));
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
        let (glyph, word) = match self.copied {
            true => ("Tick02Icon", "friends.copied"),
            false => ("Copy01Icon", "player.copy_link"),
        };
        // Without the part that is the same in every link.
        let shown = url.as_deref().map(|u| u.trim_start_matches("https://").to_owned());
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(theme::radius_lg())
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.muted.opacity(0.4))
                    .p_1()
                    .pl_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .child(shown.unwrap_or_default()),
                    )
                    .child(
                        button("friends-copy-link")
                            .primary()
                            .icon(Icon::new(Hi(glyph)))
                            .label(t(word))
                            .flex_none()
                            .h(px(34.))
                            .px_3()
                            .rounded(theme::radius_md())
                            .disabled(url.is_none())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(url) = url.clone() {
                                    this.copy(url, cx)
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .min_h(px(28.))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(muted)
                    .child(div().flex_1().min_w_0().child(works.unwrap_or_default()))
                    .child(
                        button("friends-new-link")
                            .custom(ghost(muted, cx))
                            .label(t("friends.new_link"))
                            .tooltip(t("friends.new_link_hint"))
                            .flex_none()
                            .h(px(28.))
                            .px(px(10.))
                            .text_xs()
                            // Its word, not its wash, ends where the box does.
                            .mr(px(-10.))
                            .rounded(theme::radius_md())
                            .disabled(self.link.is_none() || self.loading)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ask(true, cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    fn got_code(&self, cx: &mut Context<Self>) -> Div {
        let empty = clean_code(&self.code.read(cx).value()).is_empty();
        div().child(label("friends.got_code", cx)).child(
            div()
                .flex()
                .items_end()
                .gap_3()
                .child(div().flex_1().min_w_0().child(field(&self.code, cx)))
                .child(
                    button("friends-code-go")
                        .outline()
                        .label(t("common.add"))
                        .flex_none()
                        .h(px(34.))
                        .px_4()
                        .disabled(empty)
                        .on_click(cx.listener(|this, _, window, cx| this.enter(window, cx))),
                ),
        )
    }
}

impl Render for Invite {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (link, code) = (self.link(cx), self.got_code(cx));
        let theme = cx.theme();
        let desc =
            div().text_sm().text_color(theme.muted_foreground).child(t("friends.invite_desc"));
        let title = self.page.then(|| {
            div()
                .mb_1()
                .font_family(theme::heading())
                .text_xl()
                .font_weight(FontWeight::SEMIBOLD)
                .child(t("friends.invite_title"))
        });
        let body = div()
            .flex()
            .flex_col()
            .gap_5()
            .child(div().children(title).child(desc))
            .child(link)
            .child(div().h_px().bg(theme.border.opacity(0.6)))
            .child(code);
        match self.page {
            false => body,
            true => body
                .w_full()
                .max_w(px(560.))
                .p_6()
                .rounded(theme::radius_2xl())
                .border_1()
                .border_color(theme.border)
                .bg(theme::extra(cx).card),
        }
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
    dialog(t("friends.add"), 400., body, window, cx)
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
            .child(div().mt_2().w_full().child(dialog_footer(ok, false, move |_, window, cx| {
                window.close_dialog(cx);
                match ready {
                    true => accept(code.clone(), cx),
                    false => open_setup(Some(code.clone()), window, cx),
                }
            })))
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
