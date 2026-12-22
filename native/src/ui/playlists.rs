//! Making and changing your own playlists: New playlist (`NewPlaylistDialog.svelte`), from the
//! sidebar, the Library page and the picker's first row; and on the playlist page, Edit playlist
//! (`EditPlaylistDialog.svelte`) and Delete (`routes/playlist`'s confirm).
//!
//! Past the web (D39): a playlist on this machine goes out as a playlist file (M3U8) and one comes
//! back in, from New playlist or dropped on the window, so it is no longer stuck on one computer.

use std::path::PathBuf;

use gpui::{
    div, prelude::*, px, AnyElement, App, ClickEvent, Context, Entity, FontWeight,
    PathPromptOptions, Subscription, WeakEntity, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::radio::Radio;
use gpui_component::switch::Switch;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, WindowExt as _};
use innertube::{BrowseItem, PlaylistPage, SongItem};
use limusic_core::state::is_local_playlist;
use limusic_core::writes::{self, LIKED_MUSIC_ID};

use super::detail::DetailPage;
use super::nav::{self, Page};
use super::tracks::Hi;
use super::widgets::{button, cover, dialog_footer, dialog_footer_icon, ghost, icon};
use super::{motion, toast};
use crate::i18n::{t, tf};
use crate::theme;

/// Where the last new playlist went: it sticks until changed, so someone who keeps their playlists
/// on this machine does not say so every time. Unset, it is the account.
pub(super) const WHERE_KEY: &str = "native_new_playlist_where";

/// "New playlist". `songs` go into it once it exists: the picker's row hands over the batch it was
/// opened for (`partial` as the picker had it).
pub fn open_new(songs: Vec<SongItem>, partial: bool, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| NewPlaylist::new(songs, partial, window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        super::widgets::dialog(dialog, window, cx)
            .title(t("dialogs.edit_playlist.new_title"))
            .w(px(448.))
            .child(view.clone())
    });
}

struct NewPlaylist {
    input: Entity<InputState>,
    songs: Vec<SongItem>,
    /// The batch came from a list with pages still unfetched.
    partial: bool,
    /// The pick, this machine over the account; what is made also depends on the account.
    device: bool,
    creating: bool,
    _sub: Subscription,
}

impl NewPlaylist {
    fn new(
        songs: Vec<SongItem>,
        partial: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("dialogs.edit_playlist.name_placeholder"))
        });
        let _sub =
            cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.create(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            });
        input.update(cx, |i, cx| i.focus(window, cx));
        let device = nav::state(cx).db.get_setting(WHERE_KEY).as_deref() == Some("device");
        NewPlaylist { input, songs, partial, device, creating: false, _sub }
    }

    /// A file on disk has no YouTube identity, so a batch holding one can only go on this machine.
    fn has_local_file(&self) -> bool {
        self.songs.iter().any(|s| limusic_core::local::is_local_song(&s.video_id))
    }

    fn local(&self, cx: &App) -> bool {
        !nav::state(cx).it.is_logged_in() || self.has_local_file() || self.device
    }

    fn choose(&mut self, device: bool, cx: &mut Context<Self>) {
        self.device = device;
        nav::state(cx).db.set_setting(WHERE_KEY, if device { "device" } else { "account" });
        cx.notify();
    }

    /// The dialog stays up until the playlist exists, so a refusal leaves the name in the box.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.input.read(cx).value().trim().to_owned();
        if name.is_empty() || self.creating {
            return;
        }
        self.creating = true;
        cx.notify();
        let (st, local, songs, partial) =
            (nav::state(cx), self.local(cx), self.songs.clone(), self.partial);
        let title = name.clone();
        let job =
            limusic_core::rt::spawn(
                async move { writes::create_playlist(&st, &title, local).await },
            );
        cx.spawn_in(window, async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update_in(cx, |this, window, cx| {
                this.creating = false;
                cx.notify();
                if got.is_ok() {
                    window.close_dialog(cx);
                }
            });
            // Outside the dialog: a Cancel while it was being made still leaves a playlist, which
            // lists and takes its songs like any other.
            let _ = cx.update(|_, cx| match got {
                Ok(id) => made(id, name, local, songs, partial, cx),
                Err(e) => toast::error(cx, e),
            });
        })
        .detach();
    }

    /// One of the two places a playlist can live (`RadioGroup.Item` in a bordered card). Its wash
    /// fades in place: the dialog is above the page.
    fn option(&self, device: bool, cx: &mut Context<Self>) -> AnyElement {
        let on = self.local(cx) == device;
        let off = !device && self.has_local_file();
        let (icon_name, label, desc) = match device {
            false => {
                ("CloudIcon", "dialogs.new_playlist.account", "dialogs.new_playlist.account_desc")
            }
            true => {
                ("ComputerIcon", "dialogs.new_playlist.device", "dialogs.new_playlist.device_desc")
            }
        };
        let this = cx.entity().downgrade();
        let pick = move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.choose(device, cx));
        };
        motion::hovered(("where", device as usize), move |h, _, cx| {
            let theme = cx.theme();
            let (muted, primary) = (theme.muted_foreground, theme.primary);
            let fill = if on { primary.opacity(0.05) } else { theme.transparent };
            let card = div()
                .id(("where", device as usize))
                .flex()
                .items_center()
                .gap_3()
                .rounded(theme::radius_2xl())
                .border_1()
                .border_color(if on { primary } else { theme.border })
                .px_3()
                .py(px(10.))
                .bg(fill)
                .when(!off && h.t > 0., |d| d.bg(fill.blend(theme.accent.opacity(h.t))))
                .when(off, |d| d.opacity(0.5))
                .when(!off, |d| d.cursor_pointer().on_click(pick.clone()))
                .child(Radio::new(("where-dot", device as usize)).checked(on).disabled(off))
                .child(icon(icon_name).size(px(20.)).flex_none().text_color(muted))
                .child(
                    div()
                        .min_w_0()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(t(label)))
                        .child(div().text_xs().text_color(muted).child(t(desc))),
                );
            h.track(card).into_any_element()
        })
        .into_any_element()
    }
}

impl Render for NewPlaylist {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let signed_in = nav::state(cx).it.is_logged_in();
        let empty = self.input.read(cx).value().trim().is_empty();
        let off = self.creating || empty;
        let note = |text: String| div().text_xs().text_color(muted).child(text);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_sm().text_color(muted).child(t("dialogs.edit_playlist.new_desc")))
            .child(Input::new(&self.input))
            .when(signed_in, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(self.option(false, cx))
                        .child(self.option(true, cx)),
                )
                .when(self.has_local_file(), |d| {
                    d.child(note(t("dialogs.new_playlist.local_files")))
                })
            })
            .when(!signed_in, |d| {
                d.child(
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(icon("ComputerIcon").size(px(14.)).mt(px(1.)).text_color(muted))
                        .child(note(t("dialogs.new_playlist.device_desc")).flex_1().min_w_0()),
                )
            })
            .child(
                // The way in for a playlist made elsewhere; it wraps over the buttons when a
                // language runs long.
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        button("new-import")
                            .custom(ghost(muted, cx))
                            .icon(Icon::new(Hi("FileImportIcon")))
                            .label(t("library.import_file"))
                            .h(px(36.))
                            .px_3()
                            .tooltip(t("library.import_file_tooltip"))
                            .on_click(|_, window, cx| {
                                window.close_dialog(cx);
                                pick_file(cx);
                            }),
                    )
                    .child(div().ml_auto().child(dialog_footer_icon(
                        t(if self.creating { "common.loading" } else { "common.create" }),
                        Some("PlusSignIcon"),
                        off,
                        cx.listener(|this, _, window, cx| this.create(window, cx)),
                    ))),
            )
    }
}

/// Put the new playlist where every list sees it, then add the songs it was made for or say it
/// exists. The account's library list takes a few seconds to include a new one, so it is added
/// here rather than read back; this machine's are read back, one SQLite read.
fn made(id: String, title: String, local: bool, songs: Vec<SongItem>, partial: bool, cx: &mut App) {
    let st = nav::state(cx);
    let library = cx.global::<nav::Ui>().library.clone();
    let item = if local {
        let fresh = crate::model::local_playlists(&st);
        let item = fresh.iter().find(|p| p.id == id).cloned();
        library.update(cx, |l, cx| {
            l.set_local(fresh);
            cx.notify();
        });
        item.unwrap_or_else(|| BrowseItem { kind: "playlist", id, title: title.clone(), ..blank() })
    } else {
        // The owner line in YouTube's own format, which is what tells an owned playlist apart
        // before the library reloads and says so itself.
        let me = st.account_snapshot()["name"].as_str().map(|n| format!("{n} \u{2022} 0 tracks"));
        let browse = if id.starts_with("VL") { id } else { format!("VL{id}") };
        let item = BrowseItem {
            kind: "playlist",
            id: browse,
            title: title.clone(),
            subtitle: me,
            ..blank()
        };
        library.update(cx, |l, cx| {
            l.add_made(item.clone());
            cx.notify();
        });
        item
    };
    if songs.is_empty() {
        return toast::success(cx, tf("toasts.playlist_created", &[("title", &title)]));
    }
    // Adding says what happened on its own ("Added to ..."), which covers the creation too. A new
    // playlist holds nothing yet, so there is no duplicates step to ask.
    super::picker::add(songs, vec![item], super::picker::Mode::Skip, partial, cx);
}

/// Save a playlist on this machine as a playlist file, where the user picks.
fn export_file(id: String, title: String, cx: &mut App) {
    let dir = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| ".".into());
    let target = cx.prompt_for_new_path(&dir, Some(&format!("{}.m3u8", file_name(&title))));
    let st = nav::state(cx);
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(path))) = target.await else { return };
        let got =
            limusic_core::rt::spawn_blocking(move || limusic_core::m3u::export(&st.db, &id, &path))
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
        cx.update(|cx| match got {
            Ok(()) => toast::success(cx, tf("library.export_file_done", &[("title", &title)])),
            Err(e) => toast::error(cx, e),
        });
    })
    .detach();
}

/// A playlist's name as a file name: what no file system takes becomes a space.
fn file_name(title: &str) -> String {
    let bad = |c: char| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    };
    let mut name = String::new();
    for c in title.chars().map(|c| if bad(c) { ' ' } else { c }).take(120) {
        // Linux holds 255 bytes a name, `.m3u8` included; 120 characters of CJK are 360.
        if name.len() + c.len_utf8() > 240 {
            break;
        }
        name.push(c);
    }
    let name = name.trim();
    // Windows keeps device names for itself, whatever follows the first dot.
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    // A name of dots alone is no file name on any system.
    match name.trim_matches('.') {
        "" => "playlist".into(),
        _ if device => format!("{name} playlist"),
        _ => name.into(),
    }
}

/// "Import a file": pick a playlist file and make a playlist on this machine from it.
pub(super) fn pick_file(cx: &mut App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(t("library.import_file_pick").into()),
    });
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(paths))) = picked.await else { return };
        if let Some(path) = paths.into_iter().next() {
            cx.update(|cx| import_file(path, cx));
        }
    })
    .detach();
}

/// Whether a dropped or picked file is a playlist file rather than a Spotify export.
pub(super) fn is_playlist_file(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("m3u") || e.eq_ignore_ascii_case("m3u8"))
}

/// Make a playlist on this machine from a playlist file, then open it. Offline: a YouTube entry
/// keeps its video id, a file plays only when the Local tab knows it.
pub(super) fn import_file(path: PathBuf, cx: &mut App) {
    let st = nav::state(cx);
    let job = limusic_core::rt::spawn_blocking(move || limusic_core::m3u::import(&st.db, &path));
    cx.spawn(async move |cx| {
        let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
        cx.update(|cx| match got {
            Ok(done) => imported(done, cx),
            Err(e) => toast::error(
                cx,
                match e.as_str() {
                    limusic_core::m3u::EMPTY => t("library.import_file_empty"),
                    limusic_core::m3u::TOO_BIG => t("library.import_file_too_big"),
                    _ => e,
                },
            ),
        });
    })
    .detach();
}

fn imported(done: limusic_core::m3u::Imported, cx: &mut App) {
    let st = nav::state(cx);
    let library = cx.global::<nav::Ui>().library.clone();
    library.update(cx, |l, cx| {
        l.set_local(crate::model::local_playlists(&st));
        cx.notify();
    });
    super::rating::reindex(cx);
    let title = done.title.as_str();
    let mut said = match done.added {
        1 => tf("library.import_file_done_one", &[("title", title)]),
        n => tf("library.import_file_done", &[("count", &n.to_string()), ("title", title)]),
    };
    if done.missing > 0 {
        said.push(' ');
        said += &tf("library.import_file_missing", &[("count", &done.missing.to_string())]);
    }
    toast::success(cx, said);
    nav::go(Page::Playlist(done.id), cx);
}

fn blank() -> BrowseItem {
    super::detail::header_item()
}

/// A playlist the signed-in account can rename and delete. A collaborative one reads not owned
/// (YouTube drops the editable header there), so the owner's name on its library row decides.
/// Liked Music reads owned and is neither.
pub(super) fn editable(id: &str, page: &PlaylistPage, cx: &App) -> bool {
    if id == LIKED_MUSIC_ID {
        return false;
    }
    if page.owned || !page.collaborative {
        return page.owned;
    }
    let st = nav::state(cx);
    let Some(me) = st.account_snapshot()["name"].as_str().map(str::trim).map(str::to_owned) else {
        return false;
    };
    let library = cx.global::<nav::Ui>().library.read(cx);
    let subtitle = library.playlists.iter().find(|p| p.id == id).and_then(|p| p.subtitle.clone());
    subtitle.or(page.subtitle.clone()).is_some_and(|s| owned_by(&s, &me))
}

/// Whether a row's "Owner • N tracks" names `me`. Matched from the start, not split on the
/// separator: a display name can hold one itself.
pub(super) fn owned_by(subtitle: &str, me: &str) -> bool {
    subtitle
        .trim_start()
        .strip_prefix(me)
        .map(str::trim_start)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('\u{2022}'))
}

/// Edit and Delete at the end of your own playlist's ⋮.
pub(super) fn owner_items(
    menu: PopupMenu,
    page: WeakEntity<DetailPage>,
    id: String,
    title: String,
) -> PopupMenu {
    let menu = menu.item(
        PopupMenuItem::new(t("player.edit_playlist"))
            .icon(Icon::new(Hi("PencilEdit02Icon")))
            .on_click(move |_, window, cx| {
                let Some(seed) = page.upgrade().and_then(|p| p.read(cx).edit_seed()) else {
                    return;
                };
                open_edit(seed, page.clone(), window, cx);
            }),
    );
    let menu = match is_local_playlist(&id) {
        true => menu.item(
            PopupMenuItem::new(t("library.export_file"))
                .icon(Icon::new(Hi("FileExportIcon")))
                .on_click({
                    let (id, title) = (id.clone(), title.clone());
                    move |_, _, cx| export_file(id.clone(), title.clone(), cx)
                }),
        ),
        false => menu,
    };
    menu.item(
        PopupMenuItem::new(t("player.delete_playlist"))
            .icon(Icon::new(Hi("Delete02Icon")))
            .danger(true)
            .on_click(move |_, window, cx| confirm_delete(id.clone(), title.clone(), window, cx)),
    )
}

/// What the Edit dialog starts from, and what it hands back to the page as it changes (only the
/// fields that changed are `Some`; `cover: Some(None)` is a cover removed).
#[derive(Clone, Default)]
pub(super) struct Edit {
    pub id: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub privacy: Option<String>,
    pub collaborative: Option<bool>,
    pub cover: Option<Option<String>>,
    pub thumbnail: Option<String>,
}

/// "Edit playlist" on a playlist you own. Name, description and visibility are one write, sent on
/// Save and only for what changed. The cover applies the moment a file is picked (stored here,
/// uploaded behind the dialog), and collaboration at once, since turning it on is what hands back
/// the invite link.
fn open_edit(seed: Edit, page: WeakEntity<DetailPage>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| EditPlaylist::new(seed, page, window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        super::widgets::dialog(dialog, window, cx)
            .title(t("dialogs.edit_playlist.title"))
            .w(px(576.))
            .child(view.clone())
    });
}

struct EditPlaylist {
    page: WeakEntity<DetailPage>,
    /// The page as it stands: what Save compares against, kept current as the cover and
    /// collaboration change it.
    now: Edit,
    name: Entity<InputState>,
    description: Entity<TextareaState>,
    public: bool,
    collaborative: bool,
    collab_busy: bool,
    /// A fresh link per request, so none is kept between openings.
    invite: Option<String>,
    /// Done's timer: a new copy drops the last one, so Done always lasts its full time.
    copied: Option<gpui::Task<()>>,
    removing: bool,
    _subs: Vec<Subscription>,
}

impl EditPlaylist {
    fn new(
        now: Edit,
        page: WeakEntity<DetailPage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("dialogs.edit_playlist.name_placeholder"))
                .default_value(now.title.clone().unwrap_or_default())
        });
        let description = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(t("dialogs.edit_playlist.desc_placeholder"))
                .default_value(now.description.clone().unwrap_or_default())
                .rows(4)
        });
        let _subs =
            vec![cx.subscribe_in(&name, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.save(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            })];
        name.update(cx, |i, cx| i.focus(window, cx));
        EditPlaylist {
            page,
            public: now.privacy.as_deref() == Some("PUBLIC"),
            collaborative: now.collaborative == Some(true),
            now,
            name,
            description,
            collab_busy: false,
            invite: None,
            copied: None,
            removing: false,
            _subs,
        }
    }

    /// Show a change on the page (and the library row) now.
    fn patch(&mut self, patch: Edit, cx: &mut Context<Self>) {
        let now = &mut self.now;
        now.title = patch.title.clone().or(now.title.take());
        now.description = patch.description.clone().or(now.description.take());
        now.privacy = patch.privacy.clone().or(now.privacy.take());
        now.collaborative = patch.collaborative.or(now.collaborative);
        if let Some(cover) = &patch.cover {
            now.cover = Some(cover.clone());
        }
        now.thumbnail = patch.thumbnail.clone().or(now.thumbnail.take());
        let _ = self.page.update(cx, |p, cx| p.apply_edit(patch, cx));
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Wait for collaboration to settle: Off picks unlisted or private by whether it is on.
        if self.collab_busy {
            return;
        }
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let description = self.description.read(cx).value().to_string();
        let was = self.now.clone();
        let changed = |new: &str, old: &Option<String>| new != old.as_deref().unwrap_or_default();
        let mut change = Edit { id: was.id.clone(), ..Default::default() };
        change.title = changed(&name, &was.title).then_some(name);
        change.description = changed(&description, &was.description).then_some(description);
        // Off means private, except on a playlist open to collaborators: private would shut
        // them out, so it goes unlisted instead.
        if self.public != (was.privacy.as_deref() == Some("PUBLIC")) {
            let p = match (self.public, self.collaborative) {
                (true, _) => "PUBLIC",
                (false, true) => "UNLISTED",
                (false, false) => "PRIVATE",
            };
            change.privacy = Some(p.to_owned());
        }
        window.close_dialog(cx);
        if change.title.is_none() && change.description.is_none() && change.privacy.is_none() {
            return;
        }
        let back = Edit {
            id: was.id.clone(),
            title: change.title.as_ref().and(was.title),
            description: change.description.as_ref().map(|_| was.description.unwrap_or_default()),
            privacy: change.privacy.as_ref().and(was.privacy),
            ..Default::default()
        };
        self.patch(change.clone(), cx);
        let (st, page) = (nav::state(cx), self.page.clone());
        let job = limusic_core::rt::spawn(async move {
            let Edit { id, title, description, privacy, .. } = change;
            writes::edit_playlist_details(
                &st,
                &id,
                title.as_deref(),
                description.as_deref(),
                privacy.as_deref(),
            )
            .await
        });
        cx.spawn(async move |_, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            cx.update(|cx| match got {
                Ok(()) => toast::success(cx, t("toasts.playlist_updated")),
                Err(e) => {
                    let _ = page.update(cx, |p, cx| p.apply_edit(back, cx));
                    toast::error(cx, e);
                }
            });
        })
        .detach();
    }

    /// Open or close the playlist to collaborators. A private playlist takes none, so turning
    /// it on makes the playlist unlisted first.
    fn collaborate(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.collab_busy {
            return;
        }
        self.collab_busy = true;
        self.collaborative = on;
        cx.notify();
        let unlist = on && self.now.privacy.as_deref() == Some("PRIVATE");
        let (st, id, page) = (nav::state(cx), self.now.id.clone(), self.page.clone());
        let job = limusic_core::rt::spawn(async move {
            writes::set_playlist_collaboration(&st, &id, on, unlist).await
        });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let unlisted = Some("UNLISTED".to_owned());
            let settled = match &got {
                Ok(_) => {
                    let privacy = if unlist { unlisted } else { None };
                    Some(Edit { collaborative: Some(on), privacy, ..Default::default() })
                }
                Err(e) if e == writes::COLLAB_LEFT_UNLISTED => {
                    Some(Edit { privacy: unlisted, ..Default::default() })
                }
                Err(_) => None,
            };
            let open = this.update(cx, |this, cx| {
                this.collab_busy = false;
                match &got {
                    Ok(link) => this.invite = link.clone(),
                    Err(_) => this.collaborative = !on,
                }
                if let Some(s) = settled.clone() {
                    this.patch(s, cx);
                }
                cx.notify();
            });
            settle_closed(open.is_err(), &page, settled, cx);
            let _ = cx.update(|cx| match got {
                Ok(_) if !on => toast::success(cx, t("toasts.collab_disabled")),
                Ok(_) => {}
                Err(e) => toast::error(cx, collab_error(e)),
            });
        })
        .detach();
    }

    fn invite_link(&mut self, cx: &mut Context<Self>) {
        if self.collab_busy {
            return;
        }
        self.collab_busy = true;
        cx.notify();
        let (st, id) = (nav::state(cx), self.now.id.clone());
        let job =
            limusic_core::rt::spawn(async move { writes::playlist_invite_link(&st, &id).await });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.collab_busy = false;
                match got {
                    Ok(link) => this.invite = Some(link),
                    Err(e) => toast::error(cx, collab_error(e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_invite(&mut self, cx: &mut Context<Self>) {
        let Some(link) = self.invite.clone() else { return };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(link));
        self.copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
            let _ = this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// JPEG and PNG only, which is what YouTube's uploader takes; the engine refuses anything
    /// else with a toast.
    // shortcut: GPUI's file prompt takes no type filter, so the picker offers every file.
    fn pick_cover(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("dialogs.edit_playlist.pick_artwork").into()),
        });
        cx.spawn(async move |this, cx| {
            let path = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            if let Some(path) = path {
                let _ = this.update(cx, |this, cx| this.store_cover(Some(path), cx));
            }
        })
        .detach();
    }

    /// Picking answers once the file is copied. Removing waits on YouTube, whose own thumbnail is
    /// the cover being removed: the header changes once, to the collage it rebuilt.
    fn store_cover(&mut self, path: Option<std::path::PathBuf>, cx: &mut Context<Self>) {
        if self.removing {
            return;
        }
        self.removing = path.is_none();
        cx.notify();
        let (st, id, page) = (nav::state(cx), self.now.id.clone(), self.page.clone());
        let job = limusic_core::rt::spawn(async move {
            let path = path.as_ref().map(|p| p.to_string_lossy().into_owned());
            writes::set_playlist_cover(&st, &id, path.as_deref()).await
        });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let settled = got.as_ref().ok().map(|r| Edit {
                cover: Some(r.cover.clone()),
                thumbnail: r.thumbnail.clone(),
                ..Default::default()
            });
            let open = this.update(cx, |this, cx| {
                this.removing = false;
                if let Some(s) = settled.clone() {
                    this.patch(s, cx);
                }
                cx.notify();
            });
            settle_closed(open.is_err(), &page, settled, cx);
            if let Err(e) = got {
                let _ = cx.update(|cx| toast::error(cx, e));
            }
        })
        .detach();
    }

    /// The artwork button (`h-32 w-32 rounded-xl border bg-muted`): the prompt fades in over a
    /// picture on hover, and stays on an empty one.
    fn cover_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let art = self.now.cover.clone().flatten().or(self.now.thumbnail.clone());
        let this = cx.entity().downgrade();
        motion::hovered("edit-cover", move |h, _, cx| {
            let theme = cx.theme();
            let r = theme::radius_xl();
            let shown = if art.is_some() { h.t } else { 1. };
            let song = SongItem { thumbnail: art.clone(), ..Default::default() };
            let this = this.clone();
            let face = div()
                .id("edit-cover")
                .relative()
                .size(px(128.))
                .flex_none()
                .overflow_hidden()
                .rounded(r)
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted)
                .cursor_pointer()
                .when(art.is_some(), |d| d.child(cover(&song, 128., r, 400, cx)))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .bg(gpui::black().opacity(0.6 * shown))
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(gpui::white().opacity(shown))
                        .child(
                            icon("ImageAdd02Icon")
                                .size_6()
                                .text_color(gpui::white().opacity(shown)),
                        )
                        .child(t("dialogs.edit_playlist.change_cover")),
                )
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.pick_cover(cx));
                });
            h.track(face).into_any_element()
        })
        .into_any_element()
    }

    /// One row of the bordered settings card: a name, what it means now, its switch.
    fn switch_row(
        &self,
        id: &'static str,
        label: String,
        note: String,
        on: bool,
        off: bool,
        cx: &mut Context<Self>,
        set: impl Fn(&mut Self, bool, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let this = cx.entity().downgrade();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .min_w_0()
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(label))
                    .child(div().text_xs().text_color(muted).child(note)),
            )
            .child(Switch::new(id).checked(on).disabled(off).on_click(move |v, _, cx| {
                let _ = this.update(cx, |this, cx| set(this, *v, cx));
            }))
    }

    /// Under Collaborate once it is on: the invite link with Copy, or the button that asks for one.
    fn invite_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let Some(link) = self.invite.clone() else {
            let busy = self.collab_busy;
            let (icon_name, label) = match busy {
                true => ("Loading03Icon", t("common.loading")),
                false => ("Link04Icon", t("dialogs.edit_playlist.get_invite_link")),
            };
            return div()
                .child(
                    button("invite-get")
                        .outline()
                        .icon(Icon::new(Hi(icon_name)))
                        .label(label)
                        .text_xs()
                        .px_3()
                        .disabled(busy)
                        .when(busy, |b| b.cursor_default())
                        .on_click(cx.listener(|this, _, _, cx| this.invite_link(cx))),
                )
                .into_any_element();
        };
        let (icon_name, label) = match self.copied.is_some() {
            true => ("Tick02Icon", t("common.done")),
            false => ("Copy01Icon", t("dialogs.share.copy_link")),
        };
        div()
            .flex()
            .items_center()
            .gap_1p5()
            .rounded(theme::radius_xl())
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.4))
            .py_1()
            .pl(px(10.))
            .pr_1()
            .child(div().min_w_0().flex_1().truncate().text_xs().text_color(muted).child(link))
            .child(
                button("invite-copy")
                    .custom(super::widgets::ghost(theme.foreground, cx))
                    .icon(Icon::new(Hi(icon_name)))
                    .label(label)
                    .text_xs()
                    .h(px(28.))
                    .px_2()
                    .on_click(cx.listener(|this, _, _, cx| this.copy_invite(cx))),
            )
            .into_any_element()
    }
}

fn collab_error(e: String) -> String {
    match e.as_str() {
        writes::COLLAB_REFUSED => t("toasts.collab_refused"),
        writes::COLLAB_LEFT_UNLISTED => t("toasts.collab_left_unlisted"),
        _ => e,
    }
}

impl Render for EditPlaylist {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let local = is_local_playlist(&self.now.id);
        let has_cover = matches!(self.now.cover, Some(Some(_)));
        let privacy = self.now.privacy.clone();
        let public_note =
            match (self.public, self.collaborative || privacy.as_deref() == Some("UNLISTED")) {
                (true, _) => "dialogs.edit_playlist.public_on",
                (false, true) => "dialogs.edit_playlist.public_unlisted",
                (false, false) => "dialogs.edit_playlist.public_off",
            };
        let collab_note = match (self.collaborative, privacy.as_deref() == Some("PRIVATE")) {
            (true, _) => "dialogs.edit_playlist.collaborate_on",
            (false, true) => "dialogs.edit_playlist.collaborate_private_note",
            (false, false) => "dialogs.edit_playlist.collaborate_off",
        };
        let empty = self.name.read(cx).value().trim().is_empty();
        let art = div()
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .gap_1p5()
            .child(self.cover_button(cx))
            .when(has_cover, |d| {
                let removing = self.removing;
                d.child(
                    button("cover-remove")
                        .custom(super::widgets::danger(cx))
                        .icon(Icon::new(Hi("Delete02Icon")))
                        .label(t(if removing {
                            "common.loading"
                        } else {
                            "dialogs.edit_playlist.remove_cover"
                        }))
                        .text_xs()
                        .px_3()
                        .disabled(removing)
                        .on_click(cx.listener(|this, _, _, cx| this.store_cover(None, cx))),
                )
            });
        let fields = div()
            .min_w_0()
            .flex_1()
            .flex()
            .flex_col()
            .gap_3()
            .child(Input::new(&self.name))
            .child(Textarea::new(&self.description));
        let settings = (!local).then(|| {
            div()
                .rounded(theme::radius_2xl())
                .border_1()
                .border_color(border)
                .child(div().px_3().py(px(10.)).child(self.switch_row(
                    "edit-public",
                    t("common.public"),
                    t(public_note),
                    self.public,
                    false,
                    cx,
                    |this, on, cx| {
                        this.public = on;
                        cx.notify();
                    },
                )))
                .child(
                    div()
                        .px_3()
                        .py(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .border_t_1()
                        .border_color(border.opacity(0.6))
                        .child(self.switch_row(
                            "edit-collab",
                            t("dialogs.edit_playlist.collaborate"),
                            t(collab_note),
                            self.collaborative,
                            self.collab_busy,
                            cx,
                            |this, on, cx| this.collaborate(on, cx),
                        ))
                        .when(self.collaborative, |d| d.child(self.invite_row(cx))),
                )
        });
        let note = match local {
            true => "dialogs.edit_playlist.local_artwork_note",
            false => "dialogs.edit_playlist.artwork_note",
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(t("dialogs.edit_playlist.desc_placeholder")),
            )
            .child(div().flex().gap_4().child(art).child(fields))
            .children(settings)
            .child(div().text_xs().text_color(muted).child(t(note)))
            .child(dialog_footer(
                t("dialogs.edit_playlist.save_btn"),
                self.collab_busy || empty,
                cx.listener(|this, _, window, cx| this.save(window, cx)),
            ))
    }
}

/// A write that finished after Edit closed: the page still takes what YouTube now holds.
fn settle_closed(
    closed: bool,
    page: &WeakEntity<DetailPage>,
    settled: Option<Edit>,
    cx: &mut gpui::AsyncApp,
) {
    if let (true, Some(s)) = (closed, settled) {
        let _ = page.update(cx, |p, cx| p.apply_edit(s, cx));
    }
}

/// Ask first: a YouTube playlist cannot be brought back. The dialog stays up until the delete
/// lands, so the page never looks deleted while it might still come back with an error.
pub(super) fn confirm_delete(id: String, title: String, window: &mut Window, cx: &mut App) {
    let busy = std::rc::Rc::new(std::cell::Cell::new(false));
    let desc = if is_local_playlist(&id) {
        "library.delete_playlist_desc_local"
    } else {
        "library.delete_playlist_desc"
    };
    let desc = tf(desc, &[("title", &title)]);
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let danger = cx.theme().danger;
        let (id, busy, waiting) = (id.clone(), busy.clone(), busy.clone());
        alert
            .confirm()
            .icon(icon("Delete02Icon").size_6().text_color(danger))
            .title(t("library.delete_playlist_confirm"))
            .description(desc.clone())
            .ok_text(t(if busy.get() { "common.loading" } else { "common.delete" }))
            .ok_variant(gpui_component::button::ButtonVariant::Danger)
            .cancel_text(t("common.cancel"))
            .on_ok(move |_, window, cx| {
                if !busy.replace(true) {
                    delete(id.clone(), busy.clone(), window, cx);
                    window.refresh();
                }
                false
            })
            // Closing mid-request is refused: the delete is already on its way.
            .on_cancel(move |_, _, _| !waiting.get())
    });
}

fn delete(id: String, busy: std::rc::Rc<std::cell::Cell<bool>>, window: &mut Window, cx: &mut App) {
    let st = nav::state(cx);
    let gone = id.clone();
    let job = limusic_core::rt::spawn(async move { writes::delete_playlist(&st, &gone).await });
    window
        .spawn(cx, async move |cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = cx.update(|window, cx| {
                busy.set(false);
                window.close_dialog(cx);
                match got {
                    Ok(()) => {
                        let library = cx.global::<nav::Ui>().library.clone();
                        library.update(cx, |l, cx| {
                            l.playlists.retain(|p| p.id != id);
                            cx.notify();
                        });
                        // The engine took it out of its folder too: a folder keeps what the
                        // library lacks, so it would linger until the next read.
                        super::folders::reload(cx);
                        toast::success(cx, t("toasts.playlist_deleted"));
                        nav::go(Page::Library, cx);
                    }
                    Err(e) => toast::error(cx, e),
                }
            });
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::{file_name, owned_by};

    #[test]
    fn a_title_makes_a_file_name_every_system_takes() {
        assert_eq!(file_name("AC/DC: Best?"), "AC DC  Best");
        assert_eq!(file_name(" .. "), "playlist");
        assert_eq!(file_name("Road trip"), "Road trip");
        assert_eq!(file_name("con"), "con playlist");
        assert_eq!(file_name("COM1.mix"), "COM1.mix playlist");
        assert_eq!(file_name("Console"), "Console");
        assert_eq!(file_name(&"\u{591c}".repeat(100)).len(), 240);
    }

    #[test]
    fn owner_line_matches_whole_names() {
        assert!(owned_by("Sam \u{2022} 3 tracks", "Sam"));
        assert!(owned_by("A \u{2022} B \u{2022} 0 tracks", "A \u{2022} B"));
        assert!(owned_by("Sam", "Sam"));
        assert!(!owned_by("Samuel \u{2022} 3 tracks", "Sam"));
        assert!(!owned_by("Kim \u{2022} 3 tracks", "Sam"));
    }
}
