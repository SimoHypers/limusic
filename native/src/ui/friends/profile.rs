//! Making a Friends profile, changing it, and everything about it: the recovery code, the devices
//! it is on, who is blocked, and deleting it.

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, App, ClickEvent, ClipboardItem, Context, Div, Entity,
    ExternalPaths, FontWeight, ImageSource, PathPromptOptions, Stateful, Subscription, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, WindowExt as _};
use innertube::SongItem;
use limusic_core::friends::{
    clean_code, clean_name, google_image, Blocked, Device, Face, NAME_MAX, TINTS,
};

use super::super::tracks::Hi;
use super::super::widgets::{self, button, cover, danger, dialog_footer, ghost, icon};
use super::super::{home, nav, together};
use super::{act, add, ask, model, picture, round, tint, toast, words};
use crate::i18n::{t, tf};
use crate::theme;

/// A dialog in the feature's clothes: its icon before the title.
pub(super) fn dialog(
    glyph: &'static str,
    title: String,
    w: f32,
    body: impl Fn() -> AnyElement + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, window, cx| {
        let primary = cx.theme().primary;
        widgets::dialog(dialog, window, cx)
            .w(px(w))
            .title(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(glyph).size_5().flex_none().text_color(primary))
                    .child(div().min_w_0().truncate().child(title.clone())),
            )
            .child(div().pt_2().child(body()))
    });
}

/// A one-line value inside a dialog's own words: underlined, no box.
pub(super) fn field(state: &Entity<InputState>, w: f32, cx: &App) -> Div {
    div()
        .w(px(w))
        .flex_none()
        .border_b_2()
        .border_color(cx.theme().primary)
        .child(Input::new(state).appearance(false).h(px(32.)).px_1().py_0().text_lg())
}

/// A line of small print with its icon.
fn fact(glyph: &'static str, text: String, cx: &App) -> Div {
    let primary = cx.theme().primary;
    div()
        .flex()
        .gap_2p5()
        .text_sm()
        .child(icon(glyph).size(px(18.)).mt(px(1.)).flex_none().text_color(primary))
        .child(div().min_w_0().child(text))
}

fn keeps_link(cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (muted, fg) = (theme.muted_foreground, theme.foreground);
    div()
        .id("friends-keeps")
        .min_w_0()
        .text_sm()
        .text_color(muted)
        .underline()
        .cursor_pointer()
        .hover(move |s| s.text_color(fg))
        .child(t("friends.what_kept"))
        .on_click(|_, window, cx| {
            let body = || Keeps.into_any_element();
            dialog("LockIcon", t("friends.what_kept"), 448., body, window, cx)
        })
}

#[derive(IntoElement)]
struct Keeps;

impl RenderOnce for Keeps {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(fact("InformationCircleIcon", t("friends.kept_on"), cx))
            .child(fact("ViewOffIcon", t("friends.kept_never"), cx))
            .child(fact("Delete02Icon", t("friends.kept_delete"), cx))
    }
}

// --- Making and changing it -----------------------------------------------------------------------

/// Make a profile; `then`: the code of the friend whose link led here.
pub(in crate::ui) fn open_setup(then: Option<String>, window: &mut Window, cx: &mut App) {
    show_setup(false, then, window, cx)
}

fn show_setup(edit: bool, then: Option<String>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Setup::new(edit, then, window, cx));
    let (glyph, title) = match edit {
        true => ("PencilEdit02Icon", "friends.edit_title"),
        false => ("UserMultipleIcon", "friends.setup_title"),
    };
    let body = move || view.clone().into_any_element();
    dialog(glyph, t(title), 448., body, window, cx)
}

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
        Setup { edit, then, name, face, photo: None, covers, busy: false, _sub: sub }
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

    fn swatches(&self, cx: &mut Context<Self>) -> Div {
        let plain = self.photo.is_none() && self.face.photo.is_none();
        let ring = cx.theme().foreground;
        let ringed = move |on: bool| {
            div().p(px(2.)).rounded_full().border_2().border_color(if on {
                ring
            } else {
                gpui::transparent_black()
            })
        };
        let tints = (0..TINTS).map(|n| {
            let on = plain && self.face.cover.is_none() && self.face.tint == n;
            ringed(on).child(
                div()
                    .id(("friends-tint", n as usize))
                    .size(px(28.))
                    .rounded_full()
                    .bg(tint(n))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.wear(Face { tint: n, ..Face::default() }, cx)
                    })),
            )
        });
        let tints: Vec<_> = tints.collect();
        let mut covers = Vec::new();
        for (n, url) in self.covers.iter().enumerate() {
            let on = plain && self.face.cover.as_ref() == Some(url);
            let song = SongItem { thumbnail: Some(url.clone()), ..Default::default() };
            let (url, tint) = (url.clone(), self.face.tint);
            covers.push(
                ringed(on).child(
                    div()
                        .id(("friends-cover", n))
                        .cursor_pointer()
                        .child(cover(&song, 40., px(20.), 226, cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let cover = Some(url.clone());
                            this.wear(Face { tint, cover, photo: None }, cx)
                        })),
                ),
            );
        }
        let theme = cx.theme();
        let label = |key| div().text_sm().text_color(theme.muted_foreground).child(t(key));
        div()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(theme::radius_xl())
            .border_1()
            .border_color(theme.border)
            .child(label("friends.a_color"))
            .child(div().flex().flex_wrap().justify_between().children(tints))
            .when(!covers.is_empty(), |d| {
                d.child(label("friends.a_cover").mt_1())
                    .child(div().flex().flex_wrap().gap_1().children(covers))
            })
    }
}

impl Render for Setup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.name(cx);
        let typed = self.name.read(cx).value().to_string();
        let swatches = self.swatches(cx);
        let theme = cx.theme();
        let (primary, on_primary, muted) =
            (theme.primary, theme.primary_foreground, theme.muted_foreground);
        let base = theme.popover;
        let has = self.photo.is_some() || self.face.photo.is_some();
        let own = self.photo.as_ref().map(|(_, src)| src.clone());
        let avatar = div()
            .id("friends-picture")
            .relative()
            .cursor_pointer()
            .child(round(own, &self.face, &typed, 96., cx))
            .child(
                div()
                    .absolute()
                    .right(px(-4.))
                    .bottom(px(-4.))
                    .p(px(3.))
                    .rounded_full()
                    .bg(base)
                    .child(
                        div()
                            .size(px(30.))
                            .rounded_full()
                            .bg(primary)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon("Camera01Icon").size(px(16.)).text_color(on_primary)),
                    ),
            )
            .tooltip(|window, cx| {
                gpui_component::tooltip::Tooltip::new(t("friends.choose_picture")).build(window, cx)
            })
            .drag_over::<ExternalPaths>(|s, _, _, _| s.opacity(0.6))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if let Some(p) = paths.paths().first() {
                    this.take(p.clone(), cx)
                }
            }))
            .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx)));
        let under = match has {
            true => button("friends-picture-off")
                .custom(ghost(muted, cx))
                .label(t("friends.remove_picture"))
                .on_click(cx.listener(|this, _, _, cx| {
                    let face = Face { photo: None, ..this.face.clone() };
                    this.wear(face, cx)
                })),
            false => button("friends-picture-pick")
                .custom(ghost(muted, cx))
                .label(t("friends.choose_picture"))
                .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx))),
        };
        let edit = self.edit;
        div()
            .id("friends-setup")
            .max_h(window.viewport_size().height - px(140.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .pt_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(avatar)
                    .child(div().mt_1().child(under.h_7().px_3().text_xs())),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_center()
                    .gap_x_2()
                    .text_lg()
                    .child(div().child(t("friends.see_me_as")))
                    .child(field(&self.name, 180., cx)),
            )
            .child(swatches)
            .when(!edit, |d| {
                let fact = |glyph, key| fact(glyph, t(key), cx);
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(fact("ViewIcon", "friends.fact_songs"))
                        .child(fact("LockIcon", "friends.fact_account"))
                        .child(fact("InformationCircleIcon", "friends.fact_age")),
                )
            })
            .child(
                div().flex().items_center().justify_between().gap_4().child(keeps_link(cx)).child(
                    button("friends-create")
                        .primary()
                        .flex_none()
                        .label(t(if edit { "common.save" } else { "common.create" }))
                        .h(px(38.))
                        .px_6()
                        .loading(self.busy)
                        .disabled(name.is_none() || self.busy)
                        .on_click(
                            cx.listener(|this, _: &ClickEvent, window, cx| this.save(window, cx)),
                        ),
                ),
            )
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
    dialog("Key01Icon", t("friends.restore_title"), 448., body, window, cx)
}

struct Restore {
    code: Entity<InputState>,
    busy: bool,
    _sub: Subscription,
}

/// Letters of a recovery code; a device code is shorter.
const RECOVERY: usize = 24;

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
            .gap_5()
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("friends.restore_desc")),
            )
            .child(field(&self.code, 384., cx).max_w_full())
            .child(dialog_footer(
                t("friends.restore_go"),
                off,
                cx.listener(|this, _, window, cx| this.go(window, cx)),
            ))
    }
}

// --- Everything about it --------------------------------------------------------------------------

pub(in crate::ui) fn open(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let friends = model(cx);
        let sub = cx.observe(&friends, |_, _, cx| cx.notify());
        let mut me = Profile {
            devices: Vec::new(),
            blocked: Vec::new(),
            shown: false,
            adding: None,
            _sub: sub,
        };
        me.load(cx);
        me
    });
    let body = move || view.clone().into_any_element();
    dialog("UserCircleIcon", t("friends.your_profile"), 480., body, window, cx)
}

struct Profile {
    devices: Vec<Device>,
    blocked: Vec<Blocked>,
    /// The recovery code is readable.
    shown: bool,
    /// The code another device can come in with, while it is up.
    adding: Option<String>,
    _sub: Subscription,
}

impl Profile {
    /// The devices and the blocked, which only this window needs.
    fn load(&mut self, cx: &mut Context<Self>) {
        let s = nav::state(cx).friends.clone();
        let job = limusic_core::rt::spawn(async move { (s.devices().await, s.blocked().await) });
        cx.spawn(async move |this, cx| {
            let Ok((devices, blocked)) = job.await else { return };
            let _ = this.update(cx, |this, cx| {
                this.devices = devices.unwrap_or_default();
                this.blocked = blocked.unwrap_or_default();
                cx.notify();
            });
        })
        .detach();
    }

    /// Run an action and read the lists again after it.
    fn then_load<F>(
        &self,
        job: impl FnOnce(Arc<limusic_core::friends::FriendsSession>) -> F,
        cx: &mut Context<Self>,
    ) where
        F: std::future::Future<Output = Result<(), String>> + Send + 'static,
    {
        let this = cx.entity().downgrade();
        act(cx, job, move |(), cx| {
            let _ = this.update(cx, |this, cx| this.load(cx));
        });
    }

    fn save_code(&self, code: String, cx: &mut Context<Self>) {
        let dir = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| ".".into());
        let target = cx.prompt_for_new_path(&dir, Some("limusic-friends-code.txt"));
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = target.await else { return };
            let wrote = std::fs::write(path, format!("{}\n", spaced(&code, 4)));
            cx.update(|cx| match wrote {
                Ok(()) => toast::success(cx, t("friends.saved_file")),
                Err(e) => toast::error(cx, e.to_string()),
            });
        })
        .detach();
    }

    fn recovery(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let code = nav::state(cx).friends.recovery();
        let line = match &code {
            Some(_) => t("friends.recovery_desc"),
            None => t("friends.recovery_none"),
        };
        let act_button = |id: &'static str, glyph: &'static str, label: String| {
            button(id).outline().icon(Icon::new(Hi(glyph))).label(label).h(px(34.)).px_3()
        };
        let fresh = act_button("friends-code-new", "Key01Icon", t("friends.new_code")).on_click(
            cx.listener(|this, _, _, cx| {
                this.shown = true;
                let new = |s: Arc<limusic_core::friends::FriendsSession>| async move {
                    s.new_recovery().await.map(|_| ())
                };
                this.then_load(new, cx)
            }),
        );
        let row = div().mt_3().flex().flex_wrap().gap_2();
        let boxed = div()
            .p_4()
            .rounded(theme::radius_xl())
            .border_1()
            .border_color(border)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(t("friends.recovery_title")))
            .child(div().mt_0p5().text_sm().text_color(muted).child(line));
        let Some(code) = code else { return boxed.child(row.child(fresh)) };
        let written = match self.shown {
            true => spaced(&code, 4),
            false => spaced(&"•".repeat(RECOVERY), 4),
        };
        let (copy, save) = (code.clone(), code);
        boxed
            .child(
                div()
                    .mt_3()
                    .font_weight(FontWeight::MEDIUM)
                    .child(widgets::selectable("friends-recovery", written)),
            )
            .child(
                row.child(
                    act_button(
                        "friends-code-show",
                        if self.shown { "ViewOffIcon" } else { "ViewIcon" },
                        t(if self.shown { "friends.hide" } else { "friends.show" }),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shown = !this.shown;
                        cx.notify();
                    })),
                )
                .child(act_button("friends-code-copy", "Copy01Icon", t("friends.copy")).on_click(
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(spaced(&copy, 4)));
                        toast::success(cx, t("friends.copied"));
                    },
                ))
                .child(
                    act_button("friends-code-save", "FloppyDiskIcon", t("friends.save_file"))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.save_code(save.clone(), cx)),
                        ),
                ),
            )
    }

    fn device_rows(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let today = chrono::Utc::now().timestamp() / 86_400;
        let rows = self.devices.iter().map(|d| {
            let glyph = match d.name.as_str() {
                "Android" | "iPhone" | "Phone" => "SmartPhone01Icon",
                _ => "LaptopIcon",
            };
            let when = match d {
                d if d.this => Some(t("friends.this_device")),
                d if d.day == today => Some(t("friends.today")),
                d => chrono::DateTime::from_timestamp(d.day * 86_400, 0).map(|at| {
                    let lang = nav::state(cx).db.get_setting("locale");
                    super::super::stats::Dates::new(crate::i18n::current(lang.as_deref()))
                        .medium(at.date_naive())
                }),
            };
            let id = d.id.clone();
            div()
                .h(px(40.))
                .flex()
                .items_center()
                .gap_3()
                .child(icon(glyph).size(px(20.)).flex_none().text_color(muted))
                .child(div().flex_1().min_w_0().truncate().child(d.name.clone()))
                .children(when.map(|w| div().flex_none().text_xs().text_color(muted).child(w)))
                .when(!d.this, |row| {
                    row.child(
                        button(gpui::SharedString::from(format!("friends-end-{id}")))
                            .outline()
                            .flex_none()
                            .label(t("nav.sign_out"))
                            .h_7()
                            .px_3()
                            .text_xs()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let id = id.clone();
                                this.then_load(|s| async move { s.end_device(&id).await }, cx)
                            })),
                    )
                })
        });
        let rows: Vec<_> = rows.collect();
        let more = match &self.adding {
            Some(code) => div()
                .mt_1()
                .child(
                    div()
                        .font_family(theme::heading())
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .child(widgets::selectable("friends-device-code", spaced(code, 4))),
                )
                .child(div().text_sm().text_color(muted).child(tf(
                    "friends.add_device_desc",
                    &[("button", &t("friends.have_profile"))],
                ))),
            None => div().mt_1().child(
                button("friends-device-add")
                    .outline()
                    .icon(Icon::new(Hi("Add01Icon")))
                    .label(t("friends.add_device"))
                    .h(px(34.))
                    .px_3()
                    .on_click(cx.listener(|_, _, _, cx| {
                        let this = cx.entity().downgrade();
                        act(
                            cx,
                            |s| async move { s.device_code().await },
                            move |code, cx| {
                                let _ = this.update(cx, |this, cx| {
                                    this.adding = Some(code);
                                    cx.notify();
                                });
                            },
                        )
                    })),
            ),
        };
        div().flex().flex_col().children(rows).child(more)
    }

    fn blocked_rows(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        div().flex().flex_col().children(self.blocked.iter().map(|b| {
            let id = b.id.clone();
            div()
                .h(px(40.))
                .flex()
                .items_center()
                .gap_3()
                .child(icon("UserBlock01Icon").size(px(20.)).flex_none().text_color(muted))
                .child(div().flex_1().min_w_0().truncate().child(b.name.clone()))
                .child(
                    button(gpui::SharedString::from(format!("friends-unblock-{id}")))
                        .outline()
                        .flex_none()
                        .label(t("friends.unblock"))
                        .h_7()
                        .px_3()
                        .text_xs()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let id = id.clone();
                            this.then_load(|s| async move { s.unblock(&id).await }, cx)
                        })),
                )
        }))
    }
}

/// `code` in groups a person can read out.
pub(super) fn spaced(code: &str, n: usize) -> String {
    let letters: Vec<char> = code.chars().collect();
    letters.chunks(n).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

impl Render for Profile {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = model(cx).read(cx).view.clone();
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let count = match view.friends.len() {
            1 => t("friends.one_friend"),
            n => tf("friends.friends_count", &[("count", &n.to_string())]),
        };
        let label = |key| div().text_sm().text_color(muted).child(t(key));
        let head = div()
            .flex()
            .items_center()
            .gap_4()
            .child(super::face(&view.me.face, &view.me.name, 72., cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_family(theme::heading())
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(view.me.name.clone()),
                    )
                    .child(div().text_sm().text_color(muted).child(count)),
            )
            .child(
                button("friends-edit")
                    .outline()
                    .flex_none()
                    .icon(Icon::new(Hi("PencilEdit02Icon")))
                    .label(t("friends.edit"))
                    .h(px(36.))
                    .px_4()
                    .on_click(|_, window, cx| show_setup(true, None, window, cx)),
            );
        let out = |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            ask(
                t("friends.sign_out_title"),
                t("friends.sign_out_desc"),
                t("nav.sign_out"),
                "Logout03Icon",
                false,
                window,
                cx,
                |window, cx| {
                    window.close_dialog(cx);
                    act(cx, |s| async move { s.sign_out().await }, |(), _| {})
                },
            )
        };
        let gone = |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            ask(
                t("friends.delete_title"),
                t("friends.delete_desc"),
                t("common.delete"),
                "Delete02Icon",
                true,
                window,
                cx,
                |window, cx| {
                    window.close_dialog(cx);
                    act(cx, |s| async move { s.delete().await }, |(), _| {})
                },
            )
        };
        div()
            .id("friends-profile-body")
            .max_h(window.viewport_size().height - px(140.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .child(head)
            .child(self.recovery(cx))
            .child(
                div()
                    // Empty until the server says, or for good without a connection.
                    .when(!self.devices.is_empty(), |d| d.child(label("friends.signed_in_on")))
                    .child(self.device_rows(cx)),
            )
            .when(!self.blocked.is_empty(), |d| {
                d.child(div().child(label("friends.blocked")).child(self.blocked_rows(cx)))
            })
            .child(div().h(px(1.)).flex_none().bg(border))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w(px(120.)).child(keeps_link(cx)))
                    .child(
                        button("friends-out")
                            .custom(ghost(muted, cx))
                            .label(t("nav.sign_out"))
                            .h(px(36.))
                            .px_3()
                            .on_click(out),
                    )
                    .child(
                        button("friends-delete")
                            .custom(danger(cx))
                            .icon(Icon::new(Hi("Delete02Icon")))
                            .label(t("friends.delete_profile"))
                            .h(px(36.))
                            .px_3()
                            .on_click(gone),
                    ),
            )
    }
}
