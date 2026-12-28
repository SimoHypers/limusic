//! Making a Friends profile, changing how it looks, and coming back into one. What else there is to
//! it (the recovery code, devices, who is blocked) is a tab in Settings.

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, App, Context, Div, Entity, ExternalPaths, ImageSource,
    PathPromptOptions, Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, WindowExt as _};
use innertube::SongItem;
use limusic_core::friends::{clean_code, clean_name, google_image, Face, NAME_MAX, TINTS};

use super::super::widgets::{self, cover, dialog_footer, icon};
use super::super::{home, nav, together};
use super::{add, model, picture, round, tint, toast, words};
use crate::i18n::t;

/// A Friends dialog: its title, and `body` 24 px in from every edge.
pub(super) fn dialog(
    title: String,
    w: f32,
    body: impl Fn() -> AnyElement + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, window, cx| {
        widgets::dialog(dialog, window, cx)
            .w(px(w))
            .p_6()
            .title(div().min_w_0().truncate().child(title.clone()))
            .child(div().pt_2().child(body()))
    });
}

/// A one-line value under its name: underlined, no box, its text on the dialog's left edge.
pub(super) fn field(state: &Entity<InputState>, cx: &App) -> Div {
    div()
        .w_full()
        .min_w_0()
        .border_b_1()
        .border_color(cx.theme().foreground.opacity(0.25))
        .child(Input::new(state).appearance(false).h(px(34.)).px_0().py_0())
}

/// The small words over a field or a row of choices.
pub(super) fn label(key: &str, cx: &App) -> Div {
    div().text_xs().text_color(cx.theme().muted_foreground).child(t(key))
}

/// What the server knows and what it never does, in three sentences.
pub(in crate::ui) fn keeps(cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .children(["friends.kept_on", "friends.kept_never", "friends.kept_delete"].map(t))
}

// --- Making and changing it -----------------------------------------------------------------------

/// Make a profile; `then`: the code of the friend whose link led here.
pub(in crate::ui) fn open_setup(then: Option<String>, window: &mut Window, cx: &mut App) {
    show_setup(false, then, window, cx)
}

pub(in crate::ui) fn open_edit(window: &mut Window, cx: &mut App) {
    show_setup(true, None, window, cx)
}

fn show_setup(edit: bool, then: Option<String>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Setup::new(edit, then, window, cx));
    let title = if edit { "friends.edit_title" } else { "friends.setup_title" };
    let body = move || view.clone().into_any_element();
    dialog(t(title), SETUP_W, body, window, cx)
}

/// Eight choices of [`CHOICE`] with 12 px between them, and the dialog's own 24 and its border at
/// each side.
const SETUP_W: f32 = 8. * CHOICE + 7. * 12. + 48. + 2.;
const CHOICE: f32 = 36.;

struct Setup {
    edit: bool,
    then: Option<String>,
    name: Entity<InputState>,
    face: Face,
    /// A picture picked here and not sent yet, and how it draws.
    photo: Option<(Vec<u8>, ImageSource)>,
    covers: Vec<String>,
    /// Reading a picture, or waiting for the server.
    busy: bool,
    /// What Limusic keeps is unfolded.
    keeps: bool,
    _sub: Subscription,
}

impl Setup {
    fn new(edit: bool, then: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let st = nav::state(cx);
        let me = model(cx).read(cx).view.me.clone();
        // The name they typed for a room, if they ever did. Never the account's.
        let name = match edit {
            true => me.name,
            false => st.db.get_setting(together::NAME_KEY).unwrap_or_default(),
        };
        let mut face = me.face;
        if !edit {
            face = Face { tint: rand_tint(), ..Face::default() };
        }
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("friends.name_placeholder"))
                .validate(|s, _| s.chars().count() <= NAME_MAX)
                .default_value(name)
        });
        // Once the dialog is open: it takes the focus itself, and gives back what had it before.
        let field = name.clone();
        cx.defer_in(window, move |_, window, cx| field.update(cx, |i, cx| i.focus(window, cx)));
        let sub =
            cx.subscribe_in(&name, window, |this: &mut Self, _, ev: &InputEvent, window, cx| {
                match ev {
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            });
        // Seven covers of their own music: what plays, what they opened lately, their albums.
        let ui = cx.global::<nav::Ui>();
        let mut covers: Vec<String> = Vec::new();
        let playing = ui.playback.read(cx).now.as_ref().and_then(|s| s.thumbnail.clone());
        let recent = home::recents(&st).into_iter().filter_map(|i| i.thumbnail);
        let albums = ui.library.read(cx).albums.iter().filter_map(|i| i.thumbnail.clone());
        for url in face.cover.clone().into_iter().chain(playing).chain(recent).chain(albums) {
            if covers.len() < 7 && google_image(&url) && !covers.contains(&url) {
                covers.push(url);
            }
        }
        Setup { edit, then, name, face, photo: None, covers, busy: false, keeps: false, _sub: sub }
    }

    fn name(&self, cx: &App) -> Option<String> {
        clean_name(&self.name.read(cx).value())
    }

    /// A color or a cover takes the picture away.
    fn wear(&mut self, face: Face, cx: &mut Context<Self>) {
        (self.face, self.photo) = (face, None);
        cx.notify();
    }

    // shortcut: GPUI's file prompt takes no type filter; what is no picture is refused with a toast.
    // The cut is the middle (the upper part of a tall one), with no frame to drag: add one when
    // people ask.
    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("friends.choose_picture").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| this.take(path, cx));
        })
        .detach();
    }

    fn take(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let job = limusic_core::rt::spawn_blocking(move || picture::from_file(&path));
        cx.spawn(async move |this, cx| {
            let made = job.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match made {
                    Some(jpeg) => this.photo = Some((jpeg.clone(), jpeg_src(jpeg))),
                    None => toast::error(cx, words("bad_photo")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.name(cx).filter(|_| !self.busy) else { return };
        self.busy = true;
        cx.notify();
        let (s, was) = (nav::state(cx).friends.clone(), model(cx).read(cx).view.me.clone());
        let (edit, face, then) = (self.edit, self.face.clone(), self.then.clone());
        let photo = self.photo.as_ref().map(|(jpeg, _)| jpeg.clone());
        let job = limusic_core::rt::spawn(async move {
            if !edit {
                return s.create(&name, face, true, photo).await;
            }
            if name != was.name {
                s.set_name(&name).await?;
            }
            match photo {
                Some(jpeg) => s.set_photo(jpeg).await,
                None if face != was.face => s.set_face(face).await,
                None => Ok(()),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = job.await.unwrap_or_else(|_| Err("internal".into()));
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                cx.notify();
                // A profile without its picture is a profile all the same.
                let there = !edit && nav::state(cx).friends.signed_in();
                if let Err(e) = &done {
                    toast::error(cx, words(e));
                }
                if done.is_ok() || there {
                    window.close_dialog(cx);
                    if let Some(code) = then {
                        add::accept(code, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Everything a face can be, in one grid: a picture of your own, covers, colors.
    fn choices(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (fg, muted, fill) = (theme.foreground, theme.muted_foreground, theme.muted);
        let own = self.photo.is_some() || self.face.photo.is_some();
        // The picked one wears a ring just outside it.
        let one = move |on: bool, child: AnyElement| {
            div().relative().size(px(CHOICE)).child(child).when(on, |d| {
                let ring = div().absolute().inset(px(-4.)).rounded_full();
                d.child(ring.border_2().border_color(fg))
            })
        };
        let pick = div()
            .id("friends-picture-pick")
            .size(px(CHOICE))
            .rounded_full()
            .bg(fill)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(icon("Camera01Icon").size(px(18.)).text_color(if own { fg } else { muted }))
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new(t("friends.choose_picture")).build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx)));
        let mut out = vec![one(own, pick.into_any_element())];
        for (n, url) in self.covers.iter().enumerate() {
            let on = !own && self.face.cover.as_ref() == Some(url);
            let song = SongItem { thumbnail: Some(url.clone()), ..Default::default() };
            let (url, tint) = (url.clone(), self.face.tint);
            let el = div()
                .id(("friends-cover", n))
                .cursor_pointer()
                .child(cover(&song, CHOICE, px(CHOICE / 2.), 226, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let cover = Some(url.clone());
                    this.wear(Face { tint, cover, photo: None }, cx)
                }));
            out.push(one(on, el.into_any_element()));
        }
        for n in 0..TINTS {
            let on = !own && self.face.cover.is_none() && self.face.tint == n;
            let el = div()
                .id(("friends-tint", n as usize))
                .size(px(CHOICE))
                .rounded_full()
                .bg(tint(n))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.wear(Face { tint: n, ..Face::default() }, cx)
                }));
            out.push(one(on, el.into_any_element()));
        }
        div().flex().flex_wrap().gap_3().children(out)
    }
}

impl Render for Setup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let off = self.name(cx).is_none() || self.busy;
        let typed = self.name.read(cx).value().to_string();
        let choices = self.choices(cx);
        let own = self.photo.as_ref().map(|(_, src)| src.clone());
        let avatar = div()
            .id("friends-picture")
            .flex_none()
            .cursor_pointer()
            .child(round(own, &self.face, &typed, 72., cx))
            .drag_over::<ExternalPaths>(|s, _, _, _| s.opacity(0.6))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(p) = paths.paths().first() {
                    this.take(p.clone(), cx)
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx)));
        let (edit, keeps_open) = (self.edit, self.keeps);
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let small_print = (!edit).then(|| {
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .text_xs()
                .text_color(muted)
                .child(div().w_full().child(t("friends.setup_note")))
                .child(
                    div()
                        .id("friends-keeps")
                        .underline()
                        .cursor_pointer()
                        .hover(move |s| s.text_color(fg))
                        .child(t("friends.what_kept"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.keeps = !this.keeps;
                            cx.notify();
                        })),
                )
                .when(keeps_open, |d| d.child(keeps(cx).w_full()))
        });
        div()
            .id("friends-setup")
            .max_h(window.viewport_size().height - px(160.))
            // Room for the ring round a picked choice, which the scroller would cut.
            .mx(px(-4.))
            .px(px(4.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div().flex().items_center().gap_5().child(avatar).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(label("friends.see_me_as", cx))
                        .child(field(&self.name, cx)),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(label("friends.your_picture", cx))
                    .child(choices.pb(px(4.))),
            )
            .children(small_print)
            .child(dialog_footer(
                t(if edit { "common.save" } else { "common.create" }),
                off,
                cx.listener(|this, _, window, cx| this.save(window, cx)),
            ))
    }
}

/// A picture still in memory, to draw.
pub(super) fn jpeg_src(jpeg: Vec<u8>) -> ImageSource {
    Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Jpeg, jpeg)).into()
}

/// A new profile starts on a colour of its own, not everyone on the same pink.
fn rand_tint() -> u8 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_micros());
    (nanos % u32::from(TINTS)) as u8
}

// --- Coming back ----------------------------------------------------------------------------------

/// "I have a profile already": the recovery code, or the code another device shows.
pub(in crate::ui) fn open_restore(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let code = cx.new(|cx| InputState::new(window, cx).placeholder(t("friends.code")));
        let field = code.clone();
        cx.defer_in(window, move |_, window, cx| field.update(cx, |i, cx| i.focus(window, cx)));
        let sub =
            cx.subscribe_in(&code, window, |this: &mut Restore, _, ev, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.go(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            });
        Restore { code, busy: false, _sub: sub }
    });
    let body = move || view.clone().into_any_element();
    dialog(t("friends.restore_title"), 420., body, window, cx)
}

struct Restore {
    code: Entity<InputState>,
    busy: bool,
    _sub: Subscription,
}

/// Letters of a recovery code; a device code is shorter.
pub(in crate::ui) const RECOVERY: usize = 24;

impl Restore {
    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let code = clean_code(&self.code.read(cx).value());
        if self.busy || code.is_empty() {
            return;
        }
        self.busy = true;
        cx.notify();
        let s = nav::state(cx).friends.clone();
        let job = limusic_core::rt::spawn(async move {
            match code.len() >= RECOVERY {
                true => s.recover(&code).await,
                false => s.claim(&code).await,
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = job.await.unwrap_or_else(|_| Err("internal".into()));
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                cx.notify();
                match done {
                    Ok(()) => window.close_dialog(cx),
                    Err(e) => toast::error(cx, words(&e)),
                }
            });
        })
        .detach();
    }
}

impl Render for Restore {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let off = self.busy || clean_code(&self.code.read(cx).value()).is_empty();
        div()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("friends.restore_desc")),
            )
            .child(field(&self.code, cx))
            .child(dialog_footer(
                t("friends.restore_go"),
                off,
                cx.listener(|this, _, window, cx| this.go(window, cx)),
            ))
    }
}

/// `code` in groups a person can read out.
pub(in crate::ui) fn spaced(code: &str, n: usize) -> String {
    let letters: Vec<char> = code.chars().collect();
    letters.chunks(n).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}
