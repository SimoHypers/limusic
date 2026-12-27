//! An invite to someone's playlist (`LinkDialog.svelte`'s collaboration half): a link with a `jct`
//! asks before it joins, since joining puts the playlist in the library under the account's name.
//! What it is shows first. An account already in goes straight to the playlist.

use gpui::{div, prelude::*, px, App, Context, Entity, FontWeight, SharedString, Subscription};
use gpui::{WeakEntity, Window};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _};
use innertube::{PlaylistPage, SongItem};
use limusic_core::writes;

use super::nav::{self, Page};
use super::widgets::{self, icon};
use super::{account, toast};
use crate::i18n::t;
use crate::theme;

struct Invite {
    /// The playlist's browse id, as its page takes it.
    id: String,
    token: String,
    page: Option<PlaylistPage>,
    loading: bool,
    joining: bool,
    signed_in: bool,
    _account: Subscription,
}

pub(super) fn open(id: String, token: String, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Invite {
        id,
        token,
        page: None,
        loading: false,
        joining: false,
        signed_in: nav::state(cx).it.is_logged_in(),
        // Signed in from here: the playlist may be theirs already.
        _account: cx.observe_in(&account::account(cx), window, |this: &mut Invite, _, w, cx| {
            let now = nav::state(cx).it.is_logged_in();
            if std::mem::replace(&mut this.signed_in, now) != now {
                this.load(w, cx);
            }
        }),
    });
    view.update(cx, |this, cx| this.load(window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        widgets::dialog(dialog, window, cx).w(px(400.)).child(view.clone())
    });
}

impl Invite {
    /// What the link leads to. When it cannot be read (closed to others since), the invite still
    /// shows, and joining says what is wrong.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        let (st, id) = (nav::state(cx), self.id.clone());
        let job = limusic_core::rt::spawn(async move {
            limusic_core::pages::playlist(&st, id, None, None).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let page = job.await.ok().and_then(Result::ok);
            let _ = this.update_in(cx, |this, window, cx| {
                this.loading = false;
                if page.as_ref().is_some_and(|p| p.owned || p.contributor) {
                    if !this.joining {
                        toast::info(cx, t("toasts.collab_already_joined"));
                        this.leave(window, cx);
                    }
                    return;
                }
                this.page = page;
                cx.notify();
            });
        })
        .detach();
    }

    /// To the playlist itself.
    fn leave(&self, window: &mut Window, cx: &mut App) {
        window.close_dialog(cx);
        nav::go(Page::Playlist(self.id.clone()), cx);
    }

    /// Join, going on behind a dialog closed meanwhile: the toast tells either way.
    fn join(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.joining {
            return;
        }
        self.joining = true;
        cx.notify();
        let (st, id, token) = (nav::state(cx), self.id.clone(), self.token.clone());
        // Read before, it said this account is not in: a refusal then is a dead link. Without it,
        // the library tells, which holds every playlist the account has joined.
        let read = self.page.is_some();
        let job = limusic_core::rt::spawn({
            let (st, id) = (st.clone(), id.clone());
            async move { writes::join_playlist(&st, &id, &token).await }
        });
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = cx.update(|window, cx| {
                let library = cx.global::<nav::Ui>().library.clone();
                let inside = match got {
                    Ok(true) => {
                        library.update(cx, |l, cx| l.load(&st, cx));
                        toast::success(cx, t("toasts.collab_joined"));
                        true
                    }
                    Ok(false) if !read && holds(&library, &id, cx) => {
                        toast::info(cx, t("toasts.collab_already_joined"));
                        true
                    }
                    Err(e) if e != writes::INVITE_INVALID => {
                        toast::error(cx, e);
                        false
                    }
                    _ => {
                        toast::error(cx, t("toasts.collab_invite_invalid"));
                        false
                    }
                };
                let _ = this.update(cx, |this, cx| {
                    this.joining = false;
                    cx.notify();
                    if inside {
                        this.leave(window, cx);
                    }
                });
            });
        })
        .detach();
    }
}

fn holds(library: &Entity<crate::model::Library>, id: &str, cx: &App) -> bool {
    let bare = |id: &str| id.strip_prefix("VL").unwrap_or(id).to_owned();
    library.read(cx).playlists.iter().any(|p| bare(&p.id) == bare(id))
}

impl Render for Invite {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, primary, on_primary) =
            (theme.muted_foreground, theme.primary, theme.primary_foreground);
        let page = self.page.as_ref();
        let art = SongItem {
            thumbnail: page.and_then(|p| p.cover.clone().or(p.thumbnail.clone())),
            ..Default::default()
        };
        let title = page.and_then(|p| p.title.clone());
        let title = title.unwrap_or_else(|| t("dialogs.collab_invite.fallback_title"));
        let line = match page {
            Some(p) => p.subtitle.clone().unwrap_or_default(),
            None if self.loading => t("dialogs.collab_invite.loading"),
            None => String::new(),
        };
        let signed_in = self.signed_in;
        let badge = div()
            .absolute()
            .right(px(-8.))
            .bottom(px(-8.))
            .size(px(36.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_4()
            .border_color(theme.popover)
            .bg(primary)
            .child(icon("UserGroupIcon").size(px(16.)).text_color(on_primary));
        // View keeps its own width and the other takes the rest: its label is the long one, and is
        // cut inside the button rather than spill out of it.
        let label = |text: String| div().min_w_0().truncate().child(text);
        let main = widgets::button("invite-join").primary().h(px(36.)).flex_1().min_w_0();
        let main = match (signed_in, self.joining) {
            (false, _) => main
                .child(label(t("nav.sign_in")))
                .on_click(|_, window, cx| account::sign_in(false, window, cx)),
            (true, joining) => main
                .child(label(t(match joining {
                    true => "dialogs.collab_invite.joining",
                    false => "dialogs.collab_invite.join",
                })))
                .disabled(joining)
                .on_click(cx.listener(|this, _, window, cx| this.join(window, cx))),
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .pt_2()
            .text_center()
            .child(
                div()
                    .relative()
                    .mb_2()
                    .child(widgets::cover(&art, 128., theme::radius_2xl(), 400, cx))
                    .child(badge),
            )
            .child(
                div()
                    .w_full()
                    .line_clamp(2)
                    .font_family(theme::heading())
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            // Its height is there from the start, so the dialog does not jump as it fills.
            .child(
                div()
                    .w_full()
                    .h(px(16.))
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(SharedString::from(line)),
            )
            .child(div().w_full().text_sm().text_color(muted).child(t(match signed_in {
                true => "dialogs.collab_invite.desc",
                false => "dialogs.collab_invite.sign_in_required",
            })))
            .child(
                div()
                    .w_full()
                    .mt_2()
                    .flex()
                    .gap_2()
                    .child(
                        widgets::button("invite-view")
                            .outline()
                            .h(px(36.))
                            .flex_none()
                            .label(t("dialogs.collab_invite.view_only"))
                            .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx))),
                    )
                    .child(main),
            )
    }
}
