//! Folders of the library (D124, D127): the listener's own grouping of playlists, albums, artists
//! and songs, folders inside folders too, kept on this machine by the engine
//! (`limusic_core::folders`). The sidebar draws them as a tree that opens in place
//! (`sidebar/tree.rs`); a folder's own page
//! (`Page::Folder`) shows what it holds by kind, filtered and sorted, as cards or rows. Every
//! card's menu moves it into one; a folder can wear a picture of the listener's own.

use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    canvas, div, list, prelude::*, px, uniform_list, Anchor, AnyElement, App, ClickEvent, Context,
    Div, ElementId, Entity, ExternalPaths, FontWeight, Global, ListAlignment, ListState,
    PathPromptOptions, Pixels, RenderImage, SharedString, Stateful, Subscription, WeakEntity,
    Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Escape, Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _};
use innertube::{BrowseItem, SongItem};
use limusic_core::folders::{self as store, bare, CoverError, Folder};
use limusic_core::state::AppState;

use super::detail::{
    art_frame, art_side, badge, badge_row, hero, more_button, page_width, solid, title, title_room,
    title_size, title_width,
};
use super::home::{ARRIVE, RISE, STAGGER};
use super::hover::{self, Look};
use super::library::{filter_input, maker, query};
use super::nav::{self, Page};
use super::sidebar::Dragged;
use super::sidebar::{ghost_of, Moved};
use super::tracks::{self, Hi, RowOpts};
use super::widgets::{button, chip, cover, dialog_footer_icon, ghost, icon, icon_button};
use super::{cards, motion, picker, queue, room, toast};
use crate::i18n::{t, tf};
use crate::model::Library;
use crate::theme;

pub struct Folders {
    pub all: Vec<Folder>,
}

pub(super) struct Model(Entity<Folders>);

impl Global for Model {}

pub(super) fn init(state: &AppState, cx: &mut App) {
    let all = store::list(&state.db);
    let model = cx.new(|_| Folders { all });
    cx.set_global(Model(model));
}

pub(super) fn model(cx: &App) -> Entity<Folders> {
    cx.global::<Model>().0.clone()
}

/// Read the folders again after the engine changed them: every view that draws one follows.
pub(super) fn reload(cx: &mut App) {
    let all = store::list(&nav::state(cx).db);
    model(cx).update(cx, |f, cx| {
        f.all = all;
        cx.notify();
    });
}

/// What is being moved into a folder: a card of the library, or another folder.
#[derive(Clone)]
pub(super) enum Moving {
    Item(BrowseItem),
    Folder(String),
}

/// The folders in `parent` (`None`: at the top), A to Z.
pub(super) fn kids<'a>(all: &'a [Folder], parent: Option<&str>) -> Vec<&'a Folder> {
    let mut out: Vec<&Folder> = all.iter().filter(|f| f.parent.as_deref() == parent).collect();
    out.sort_by_cached_key(|f| f.name.to_lowercase());
    out
}

/// A folder's cards, each as the library has it now when it has it (a renamed playlist shows its
/// new name), else as it was filed: a song, or a list never saved (D127). Liked Music and On
/// Repeat stay out while Settings hides them (D123).
pub(super) fn shown(f: &Folder, lib: &Library) -> Vec<BrowseItem> {
    let live = |i: &BrowseItem| {
        let list = match i.kind {
            "album" => &lib.albums,
            "artist" => &lib.artists,
            "playlist" => &lib.playlists,
            _ => return None,
        };
        list.iter().find(|l| bare(&l.id) == bare(&i.id)).cloned()
    };
    f.items
        .iter()
        .filter(|i| !crate::model::hidden(&i.id))
        .map(|i| live(i).unwrap_or_else(|| i.clone()))
        .collect()
}

/// How much `f` holds where it is: its folders and its cards.
pub(super) fn size(all: &[Folder], f: &Folder, lib: &Library) -> usize {
    kids(all, Some(&f.id)).len() + shown(f, lib).len()
}

pub(super) fn count_label(n: usize) -> String {
    match n {
        0 => t("folders.empty"),
        1 => t("folders.count_one"),
        n => tf("folders.count", &[("count", &n.to_string())]),
    }
}

fn name_of(id: &str, cx: &App) -> String {
    model(cx).read(cx).all.iter().find(|f| f.id == id).map(|f| f.name.clone()).unwrap_or_default()
}

/// Moves a card or a folder into `into` (`None`: out of every folder), and says where it went.
pub(super) fn move_to(what: &Moving, into: Option<&str>, cx: &mut App) {
    let db = nav::state(cx).db.clone();
    let all = model(cx).read(cx).all.clone();
    let from = match what {
        Moving::Item(i) => store::holder(&all, &i.id).map(|f| f.id.clone()),
        Moving::Folder(id) => all.iter().find(|f| f.id == *id).and_then(|f| f.parent.clone()),
    };
    if from.as_deref() == into {
        return;
    }
    match what {
        Moving::Item(item) => store::put(&db, item, into),
        Moving::Folder(id) => {
            if !store::nest(&db, id, into) {
                return;
            }
        }
    }
    reload(cx);
    match (into, from) {
        (Some(to), _) => toast::success(cx, tf("folders.moved", &[("name", &name_of(to, cx))])),
        (None, Some(was)) => {
            let name = all.iter().find(|f| f.id == was).map(|f| f.name.clone()).unwrap_or_default();
            toast::success(cx, tf("folders.taken_out", &[("name", &name)]))
        }
        (None, None) => {}
    }
}

/// Songs dropped on the folder `into` go in, each out of the folder it was in (D127).
pub(super) fn put_songs(songs: &[SongItem], into: &str, cx: &mut App) {
    let cards: Vec<BrowseItem> = songs
        .iter()
        .filter(|s| !s.video_id.is_empty())
        .map(|s| super::home::song_card(s.clone()))
        .collect();
    if cards.is_empty() {
        return;
    }
    store::put_many(&nav::state(cx).db, &cards, Some(into));
    reload(cx);
    let (n, name) = (cards.len().to_string(), name_of(into, cx));
    toast::success(cx, tf("folders.added", &[("count", &n), ("name", &name)]));
}

/// Asks for a name and makes a folder inside `parent`; `then` moves into it once it exists.
pub(super) fn open_new(
    parent: Option<String>,
    then: Option<Moving>,
    window: &mut Window,
    cx: &mut App,
) {
    open_name(Naming::New { parent, then }, window, cx);
}

/// The folder's name and picture.
pub(super) fn open_edit(id: String, window: &mut Window, cx: &mut App) {
    let name = name_of(&id, cx);
    open_name(Naming::Edit { id, name }, window, cx);
}

/// Asks for a picture and makes it `id`'s.
// shortcut: GPUI's file prompt takes no type filter, so it offers every file; the engine refuses
// what is not a picture, with a toast.
pub(super) fn pick_cover(id: String, cx: &mut App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(t("folders.pick_image").into()),
    });
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(paths))) = picked.await else { return };
        if let Some(path) = paths.into_iter().next() {
            cx.update(|cx| set_cover(&id, Some(path), cx));
        }
    })
    .detach();
}

/// Makes `path` the folder's picture (`None` takes it away), or says why not.
fn set_cover(id: &str, path: Option<PathBuf>, cx: &mut App) {
    let st = nav::state(cx);
    match store::set_cover(&st.db, &st.covers_dir(), id, path.as_deref()) {
        Ok(_) => reload(cx),
        Err(e) => toast::error(
            cx,
            match e {
                CoverError::Kind => t("folders.image_kind"),
                CoverError::Size => t("folders.image_size"),
                CoverError::Failed(e) => tf("folders.image_failed", &[("error", &e)]),
            },
        ),
    }
}

/// Deletes `id`: at once when it is empty, after asking when it holds something. Nothing in it is
/// deleted either way: it moves up to where the folder was.
pub(super) fn confirm_delete(id: String, window: &mut Window, cx: &mut App) {
    let all = model(cx).read(cx).all.clone();
    let Some(f) = all.iter().find(|f| f.id == id) else { return };
    let lib = cx.global::<nav::Ui>().library.clone();
    if size(&all, f, lib.read(cx)) == 0 && f.items.is_empty() {
        return delete(&id, cx);
    }
    let desc = t("folders.delete_desc");
    let title = tf("folders.delete_confirm", &[("name", &f.name)]);
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let danger = cx.theme().danger;
        let id = id.clone();
        alert
            .confirm()
            .icon(icon("FolderRemoveIcon").size_6().text_color(danger))
            .title(title.clone())
            .description(desc.clone())
            .ok_text(t("common.delete"))
            .ok_variant(gpui_component::button::ButtonVariant::Danger)
            .cancel_text(t("common.cancel"))
            .on_ok(move |_, _, cx| {
                delete(&id, cx);
                true
            })
    });
}

fn delete(id: &str, cx: &mut App) {
    let st = nav::state(cx);
    store::delete(&st.db, &st.covers_dir(), id);
    reload(cx);
    // Its page goes with it: back to where the listener came from.
    if matches!(&cx.global::<nav::Ui>().nav.read(cx).page, Page::Folder(f) if f == id) {
        nav::back(cx);
    }
}

/// "Move to folder" in a card's or a song's menu, for anything a folder can hold, saved or not
/// (D127).
pub(super) fn menu_entry(
    menu: PopupMenu,
    item: &BrowseItem,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    if !store::holds(item.kind) || item.id.is_empty() {
        return menu;
    }
    let all = model(cx).read(cx).all.clone();
    let now = store::holder(&all, &item.id).map(|f| f.id.clone());
    let what = Moving::Item(item.clone());
    let label = t("folders.move_to");
    menu.submenu_with_icon(Some(Icon::new(Hi("FolderTransferIcon"))), label, window, cx, {
        move |m, _, _| targets(m, &all, &what, now.as_deref(), None)
    })
}

/// A folder's own menu: open it (unless its page is on screen), make one inside, rename, move,
/// delete. `steps`: the sidebar's Move up and Move down (`sidebar/own.rs`).
pub(super) fn folder_menu(
    menu: PopupMenu,
    id: &str,
    steps: Vec<PopupMenuItem>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let all = model(cx).read(cx).all.clone();
    let Some(f) = all.iter().find(|f| f.id == id).cloned() else { return menu };
    let entry = |label: String, name: &'static str, run: Box<dyn Fn(&mut Window, &mut App)>| {
        PopupMenuItem::new(label)
            .icon(Icon::new(Hi(name)))
            .on_click(move |_: &ClickEvent, window: &mut Window, cx: &mut App| run(window, cx))
    };
    let (a, b, c, d, e) = (f.id.clone(), f.id.clone(), f.id.clone(), f.id.clone(), f.id.clone());
    let what = Moving::Folder(f.id.clone());
    let here = matches!(&cx.global::<nav::Ui>().nav.read(cx).page, Page::Folder(p) if *p == f.id);
    let menu = menu.min_w(px(220.)).when(!here, |m| {
        m.item(entry(
            t("folders.open"),
            "FolderOpenIcon",
            Box::new(move |_, cx| nav::go(Page::Folder(a.clone()), cx)),
        ))
    });
    let menu = menu
        .item(entry(
            t("folders.add"),
            "Add01Icon",
            Box::new(move |window, cx| open_add(e.clone(), window, cx)),
        ))
        .item(entry(
            t("folders.new_inside"),
            "FolderAddIcon",
            Box::new(move |window, cx| open_new(Some(b.clone()), None, window, cx)),
        ))
        .item(entry(
            t("folders.edit"),
            "FolderEditIcon",
            Box::new(move |window, cx| open_edit(c.clone(), window, cx)),
        ));
    let parent = f.parent.clone();
    let menu = menu.submenu_with_icon(
        Some(Icon::new(Hi("FolderTransferIcon"))),
        t("folders.move_to"),
        window,
        cx,
        move |m, _, _| targets(m, &all, &what, parent.as_deref(), Some(&f.id)),
    );
    let menu = steps.into_iter().fold(menu, PopupMenu::item);
    menu.separator().item(
        entry(
            t("folders.delete"),
            "FolderRemoveIcon",
            Box::new(move |window, cx| confirm_delete(d.clone(), window, cx)),
        )
        .danger(true),
    )
}

/// The places `what` can go, as the sidebar's tree orders them: a new folder first, then every
/// folder (indented by depth, the one it is in ticked), then out of them. `skip` leaves out a
/// folder and everything inside it (a folder never goes into itself).
fn targets(
    mut m: PopupMenu,
    all: &[Folder],
    what: &Moving,
    now: Option<&str>,
    skip: Option<&str>,
) -> PopupMenu {
    let w = what.clone();
    let mut tree = Vec::new();
    walk(all, None, 0, skip, &mut tree);
    // Scrollable only when it has to be: the kit scrolls a scrollable menu to its ticked row,
    // which pushes a short one up and cuts "New folder" off the top.
    let long = tree.len() > 12;
    m = m.min_w(px(200.)).when(long, |m| m.max_h(px(360.)).scrollable(true)).item(
        PopupMenuItem::new(t("folders.new")).icon(Icon::new(Hi("FolderAddIcon"))).on_click(
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                open_new(None, Some(w.clone()), window, cx)
            },
        ),
    );
    if !tree.is_empty() {
        m = m.separator();
    }
    for (f, depth) in tree {
        let (w, id) = (what.clone(), f.id.clone());
        // An em space a level: the menu's own rows have no indent.
        let label = format!("{}{}", "\u{2003}".repeat(depth), f.name);
        m = m.item(
            PopupMenuItem::new(label)
                .icon(Icon::new(Hi("Folder01Icon")))
                .checked(now == Some(f.id.as_str()))
                .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    move_to(&w, Some(&id), cx)
                }),
        );
    }
    if now.is_some() {
        let w = what.clone();
        let label = match what {
            Moving::Item(_) => t("folders.take_out"),
            Moving::Folder(_) => t("folders.top"),
        };
        m = m.separator().item(
            PopupMenuItem::new(label)
                .icon(Icon::new(Hi("FolderUpIcon")))
                // Out of folders only takes a card out; a folder moving to the top loses nothing.
                .danger(matches!(what, Moving::Item(_)))
                .on_click(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    move_to(&w, None, cx)
                }),
        );
    }
    m
}

/// The folders under `parent` depth first, as the tree lists them.
fn walk<'a>(
    all: &'a [Folder],
    parent: Option<&str>,
    depth: usize,
    skip: Option<&str>,
    out: &mut Vec<(&'a Folder, usize)>,
) {
    for f in kids(all, parent) {
        if Some(f.id.as_str()) == skip {
            continue;
        }
        out.push((f, depth));
        walk(all, Some(&f.id), depth + 1, skip, out);
    }
}

/// What the name dialog does.
enum Naming {
    New {
        parent: Option<String>,
        then: Option<Moving>,
    },
    /// The name and the picture of a folder there already.
    Edit {
        id: String,
        name: String,
    },
}

fn open_name(naming: Naming, window: &mut Window, cx: &mut App) {
    let title = t(match naming {
        Naming::New { .. } => "folders.new",
        Naming::Edit { .. } => "folders.edit",
    });
    let view = cx.new(|cx| NameFolder::new(naming, window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        super::widgets::dialog(dialog, window, cx)
            .title(title.clone())
            .w(px(440.))
            .child(view.clone())
    });
}

struct NameFolder {
    input: Entity<InputState>,
    naming: Naming,
    _subs: Vec<Subscription>,
}

impl NameFolder {
    fn new(naming: Naming, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut i = InputState::new(window, cx).placeholder(t("folders.name_placeholder"));
            if let Naming::Edit { name, .. } = &naming {
                i.set_value(name.clone(), window, cx);
            }
            i
        });
        let subs = vec![
            cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.save(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            // A picture applies the moment it is picked: the dialog shows the folder as it is.
            cx.observe(&model(cx), |_, _, cx| cx.notify()),
        ];
        // Focused once the dialog has opened, or the dialog takes the focus back.
        let field = input.clone();
        cx.defer_in(window, move |_, window, cx| field.update(cx, |i, cx| i.focus(window, cx)));
        NameFolder { input, naming, _subs: subs }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let db = nav::state(cx).db.clone();
        match &self.naming {
            Naming::New { parent, then } => {
                let Some(id) = store::create(&db, &name, parent.as_deref()) else { return };
                match then {
                    Some(Moving::Item(item)) => store::put(&db, item, Some(&id)),
                    Some(Moving::Folder(f)) => {
                        store::nest(&db, f, Some(&id));
                    }
                    None => {}
                }
                if then.is_some() {
                    toast::success(cx, tf("folders.moved", &[("name", &name)]));
                }
            }
            Naming::Edit { id, .. } => store::rename(&db, id, &name),
        }
        reload(cx);
        window.close_dialog(cx);
    }
}

impl Render for NameFolder {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let empty = self.input.read(cx).value().trim().is_empty();
        let (ok, mark) = match self.naming {
            Naming::New { .. } => (t("common.create"), "FolderAddIcon"),
            Naming::Edit { .. } => (t("common.save"), "FolderEditIcon"),
        };
        let field = Input::new(&self.input).rounded(theme::radius_4xl());
        let body = match &self.naming {
            Naming::New { .. } => div()
                .flex()
                .flex_col()
                .gap_4()
                .child(div().text_sm().text_color(muted).child(t("folders.new_desc")))
                .child(field),
            Naming::Edit { id, .. } => {
                let own = model(cx)
                    .read(cx)
                    .all
                    .iter()
                    .find(|f| f.id == *id)
                    .and_then(|f| f.cover.clone());
                let gone = id.clone();
                let remove = button("folder-image-remove")
                    .custom(super::widgets::danger(cx))
                    .icon(Icon::new(Hi("Delete02Icon")))
                    .label(t("dialogs.edit_playlist.remove_cover"))
                    .h(px(32.))
                    .px_3()
                    .flex_none()
                    .on_click(move |_, _, cx| set_cover(&gone, None, cx));
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(picture_button(id.clone(), own.clone()))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .items_start()
                                    .gap_3()
                                    .child(div().w_full().child(field))
                                    .when(own.is_some(), |d| d.child(remove)),
                            ),
                    )
                    .child(div().text_xs().text_color(muted).child(t("folders.image_note")))
            }
        };
        div().flex().flex_col().gap_5().child(body).child(dialog_footer_icon(
            ok,
            Some(mark),
            empty,
            cx.listener(|this, _, window, cx| this.save(window, cx)),
        ))
    }
}

/// The edit dialog's picture: the folder's own, else its glyph, "Change image" fading in over it on
/// hover (always there over the glyph), as a playlist's artwork button. A click picks a file.
fn picture_button(id: String, own: Option<String>) -> AnyElement {
    const SIDE: f32 = 112.;
    motion::hovered("folder-edit-image", move |h, _, cx| {
        let theme = cx.theme();
        let r = theme::radius_xl();
        let shown = if own.is_none() { 1. } else { h.t };
        let id = id.clone();
        let face = div()
            .id("folder-edit-image")
            .relative()
            .size(px(SIDE))
            .flex_none()
            .overflow_hidden()
            .rounded(r)
            .bg(theme.muted)
            .cursor_pointer()
            .child(art(own.as_deref(), SIDE, r, cx))
            .child(change_veil(shown, r))
            .child(div().absolute().inset_0().rounded(r).border_1().border_color(theme.border))
            .on_click(move |_, _, cx| pick_cover(id.clone(), cx));
        h.track(face).into_any_element()
    })
    .into_any_element()
}

/// "Change image" over a picture, `shown` of the way in.
fn change_veil(shown: f32, r: Pixels) -> Div {
    let ink = gpui::white().opacity(shown);
    div()
        .absolute()
        .inset_0()
        .rounded(r)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_1()
        .bg(gpui::black().opacity(0.55 * shown))
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .child(icon("ImageAdd02Icon").size_6().text_color(ink))
        .child(t("dialogs.edit_playlist.change_cover"))
}

/// A folder's tile where a cover would be: its glyph on the primary's wash, open or shut, as On
/// Repeat's tile is drawn. `open` 0..1 crossfades the two glyphs; `side` and `r` are the tile's.
pub(super) fn glyph(side: f32, open: f32, r: Pixels, cx: &App) -> AnyElement {
    let primary = cx.theme().primary;
    let mark = side / 2.;
    let glyph = |name: &'static str, a: f32| {
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .opacity(a)
            .child(icon(name).size(px(mark)).text_color(primary))
    };
    div()
        .relative()
        .size(px(side))
        .flex_none()
        .rounded(r)
        .bg(primary.opacity(0.1))
        .when(open < 1., |d| d.child(glyph("Folder01Icon", 1. - open)))
        .when(open > 0., |d| d.child(glyph("FolderOpenIcon", open)))
        .into_any_element()
}

/// A folder's picture at `side`, rounded `r`: the one chosen for it, else its glyph. Never a cover
/// borrowed from inside it (D127): that reads as the playlist, not the folder.
fn art(own: Option<&str>, side: f32, r: Pixels, cx: &App) -> AnyElement {
    match own {
        Some(p) => {
            let song = SongItem { thumbnail: Some(p.to_owned()), ..Default::default() };
            cover(&song, side, r, if side > 120. { 544 } else { 240 }, cx)
        }
        None => glyph(side, 0., r, cx),
    }
}

/// What a folder holds, by kind: its folders, then its cards by what they are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Folders,
    Playlists,
    Albums,
    Artists,
    /// Songs and videos: rows that play, never cards.
    Songs,
}

impl Kind {
    const ALL: [Kind; 5] =
        [Kind::Folders, Kind::Playlists, Kind::Albums, Kind::Artists, Kind::Songs];
    /// The kinds a card can be.
    const CARDS: [Kind; 4] = [Kind::Playlists, Kind::Albums, Kind::Artists, Kind::Songs];

    fn of(item: &BrowseItem) -> Kind {
        match item.kind {
            "album" => Kind::Albums,
            "artist" => Kind::Artists,
            "song" => Kind::Songs,
            _ => Kind::Playlists,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Kind::Folders => "folders",
            Kind::Playlists => "playlists",
            Kind::Albums => "albums",
            Kind::Artists => "artists",
            Kind::Songs => "songs",
        }
    }

    fn label(self) -> String {
        t(match self {
            Kind::Folders => "folders.title",
            Kind::Playlists => "common.playlists",
            Kind::Albums => "common.albums",
            Kind::Artists => "common.artists",
            Kind::Songs => "common.songs",
        })
    }

    /// "3 playlists", for a badge.
    fn count(self, n: usize) -> String {
        let (one, many) = match self {
            Kind::Folders => ("folders.folders_one", "folders.folders_count"),
            Kind::Playlists => ("folders.playlists_one", "folders.playlists_count"),
            Kind::Albums => ("folders.albums_one", "folders.albums_count"),
            Kind::Artists => ("folders.artists_one", "folders.artists_count"),
            Kind::Songs => ("folders.songs_one", "folders.songs_count"),
        };
        if n == 1 {
            t(one)
        } else {
            tf(many, &[("count", &n.to_string())])
        }
    }

    /// The sidebar's icon for the part that lists the kind.
    fn icon(self) -> &'static str {
        match self {
            Kind::Folders => "FolderLibraryIcon",
            Kind::Playlists => "Playlist02Icon",
            Kind::Albums => "MusicNoteSquare02Icon",
            Kind::Artists => "UserSharingIcon",
            Kind::Songs => "MusicNote01Icon",
        }
    }
}

/// How a folder's cards are ordered; its folders stay A to Z, as the sidebar lists them.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Sort {
    /// What went in last first.
    Added,
    /// What plays last started from first (Jump back in's list), the rest by Added.
    Played,
    Title,
    Maker,
}

impl Sort {
    const ALL: [Sort; 4] = [Sort::Added, Sort::Played, Sort::Title, Sort::Maker];

    fn key(self) -> &'static str {
        match self {
            Sort::Added => "added",
            Sort::Played => "played",
            Sort::Title => "title",
            Sort::Maker => "maker",
        }
    }

    fn label(self) -> String {
        t(match self {
            Sort::Added => "library.sort_added",
            Sort::Played => "library.sort_played",
            Sort::Title => "sort.title",
            Sort::Maker => "library.sort_creator",
        })
    }
}

/// The order chosen last, for every folder's page.
const SORT_KEY: &str = "native_folder_sort";
/// Grid or list, for every folder's page: its own switch, not Library's.
const VIEW_KEY: &str = "native_folder_view";

/// A card's title or line holds `q` (lowercase).
fn finds(i: &BrowseItem, q: &str) -> bool {
    q.is_empty()
        || i.title.to_lowercase().contains(q)
        || i.subtitle.as_deref().is_some_and(|s| s.to_lowercase().contains(q))
}

/// `items`, in the order they went in, as `sort` orders them, keeping what `q` finds. `recent`:
/// Jump back in's list, newest first.
fn arrange(items: &[BrowseItem], sort: Sort, q: &str, recent: &[BrowseItem]) -> Vec<BrowseItem> {
    let mut out: Vec<BrowseItem> = items.iter().rev().filter(|i| finds(i, q)).cloned().collect();
    match sort {
        Sort::Added => {}
        // Stable: what was never played keeps the newest-in-first order, after the rest.
        Sort::Played => out.sort_by_cached_key(|i| {
            recent.iter().position(|r| bare(&r.id) == bare(&i.id)).unwrap_or(usize::MAX)
        }),
        Sort::Title => out.sort_by_cached_key(|i| i.title.to_lowercase()),
        Sort::Maker => out.sort_by_cached_key(|i| (maker(i), i.title.to_lowercase())),
    }
    out
}

/// A folder inside the one on screen, as its card draws it.
#[derive(Clone, PartialEq)]
struct Sub {
    id: String,
    name: String,
    count: usize,
    /// Its own picture, if one was chosen.
    cover: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Head,
    /// A part's name and size, when the page shows more than one kind.
    Heading(Kind),
    /// Row `r` of a part's cards.
    Grid(Kind, usize),
    /// One of a part's cards as a row (the list view).
    Line(Kind, usize),
    /// The folder holds nothing yet.
    Empty,
    /// The filter or the chip leaves nothing.
    NoMatch,
    End,
}

/// A folder's page (D124, D126): its picture over its own colours, where it sits, its name, what
/// it holds as badges, Add from library, New folder, Edit and the ⋯; then the kinds as chips, the
/// filter, the sort and the view; then each kind as a part of cards or rows, its folders first and
/// its songs last, as rows that play (D127).
pub struct FolderPage {
    id: String,
    /// The folders inside, as the filter leaves them.
    subs: Vec<Sub>,
    /// Its playlists, albums, artists and songs (`Kind::CARDS`), filtered and sorted.
    cards: [Vec<BrowseItem>; 4],
    /// How many of each kind it holds, unfiltered (`Kind::ALL`'s order).
    totals: [usize; 5],
    /// The song playing, which its row marks.
    now: Option<String>,
    /// The chip on, `None` for All.
    kind: Option<Kind>,
    sort: Sort,
    list_view: bool,
    filter: Entity<InputState>,
    recents: Vec<BrowseItem>,
    /// The header's wash and what it was baked from, and the one it replaced.
    wash: Option<(u64, Arc<RenderImage>)>,
    spent: Option<Arc<RenderImage>>,
    rows: Vec<Row>,
    cols: usize,
    width: f32,
    /// When the page opened, so its rows of cards arrive as Home's shelves do.
    opened: Instant,
    pub(super) list: ListState,
    _subs: Vec<Subscription>,
}

impl FolderPage {
    pub(super) fn new(id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let library = cx.global::<nav::Ui>().library.clone();
        let playback = cx.global::<nav::Ui>().playback.clone();
        let folders = model(cx);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t("folders.filter")));
        let subs = vec![
            cx.observe(&playback, |this, pb, cx| {
                let now = pb.read(cx).now.as_ref().map(|s| s.video_id.clone());
                if now != this.now {
                    this.now = now;
                    cx.notify();
                }
            }),
            cx.observe(&folders, |this, _, cx| {
                this.layout(cx);
                cx.notify();
            }),
            cx.observe(&library, |this, _, cx| {
                this.layout(cx);
                cx.notify();
            }),
            cx.subscribe(&filter, |this, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.layout(cx);
                    cx.notify();
                }
            }),
        ];
        let st = nav::state(cx);
        let sort = st
            .db
            .get_setting(SORT_KEY)
            .and_then(|s| Sort::ALL.into_iter().find(|k| k.key() == s))
            .unwrap_or(Sort::Added);
        let list_view = st.db.get_setting(VIEW_KEY).as_deref() == Some("list");
        let mut me = FolderPage {
            id,
            subs: Vec::new(),
            cards: Default::default(),
            totals: [0; 5],
            now: playback.read(cx).now.as_ref().map(|s| s.video_id.clone()),
            kind: None,
            sort,
            list_view,
            filter,
            recents: super::home::recents(&st),
            wash: None,
            spent: None,
            rows: Vec::new(),
            cols: 1,
            width: 0.,
            opened: Instant::now(),
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            _subs: subs,
        };
        me.layout(cx);
        me
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    fn folder<'a>(&self, all: &'a [Folder]) -> Option<&'a Folder> {
        all.iter().find(|f| f.id == self.id)
    }

    /// How many of `k` show now.
    fn len(&self, k: Kind) -> usize {
        match k {
            Kind::Folders => self.subs.len(),
            k => self.cards[k as usize - 1].len(),
        }
    }

    fn layout(&mut self, cx: &App) {
        let all = model(cx).read(cx).all.clone();
        let lib = cx.global::<nav::Ui>().library.read(cx);
        let q = query(&self.filter, cx);
        let (kids, items) = match self.folder(&all) {
            Some(f) => (kids(&all, Some(&self.id)), shown(f, lib)),
            None => (Vec::new(), Vec::new()),
        };
        self.totals = Kind::ALL.map(|k| match k {
            Kind::Folders => kids.len(),
            k => items.iter().filter(|i| Kind::of(i) == k).count(),
        });
        // A chip whose kind has all gone (moved out elsewhere) gives way to All.
        if self.kind.is_some_and(|k| self.totals[k as usize] == 0) {
            self.kind = None;
        }
        let on = |k: Kind| self.kind.is_none_or(|c| c == k);
        self.subs = if on(Kind::Folders) {
            kids.iter()
                .filter(|k| q.is_empty() || k.name.to_lowercase().contains(&q))
                .map(|k| Sub {
                    id: k.id.clone(),
                    name: k.name.clone(),
                    count: size(&all, k, lib),
                    cover: k.cover.clone(),
                })
                .collect()
        } else {
            Vec::new()
        };
        for k in Kind::CARDS {
            let of: Vec<BrowseItem> = items.iter().filter(|i| Kind::of(i) == k).cloned().collect();
            self.cards[k as usize - 1] =
                if on(k) { arrange(&of, self.sort, &q, &self.recents) } else { Vec::new() };
        }
        let mut rows = vec![Row::Head];
        let parts: Vec<Kind> = Kind::ALL.into_iter().filter(|k| self.len(*k) > 0).collect();
        if self.totals.iter().sum::<usize>() == 0 {
            rows.push(Row::Empty);
        } else if parts.is_empty() {
            rows.push(Row::NoMatch);
        }
        let headed = parts.len() > 1;
        for k in parts {
            // Songs always say what they are: their heading holds Play all and Shuffle.
            if headed || k == Kind::Songs {
                rows.push(Row::Heading(k));
            }
            let n = self.len(k);
            if self.list_view || k == Kind::Songs {
                rows.extend((0..n).map(|i| Row::Line(k, i)));
            } else {
                rows.extend((0..n.div_ceil(self.cols)).map(|r| Row::Grid(k, r)));
            }
        }
        rows.push(Row::End);
        if rows != self.rows {
            self.rows = rows;
            self.list.reset(self.rows.len());
        } else {
            // The header grows its tools once there is something to sort: measured again.
            self.list.remeasure_items(0..1);
        }
    }

    fn set_kind(&mut self, kind: Option<Kind>, cx: &mut Context<Self>) {
        self.kind = kind;
        self.layout(cx);
        cx.notify();
    }

    fn set_sort(&mut self, sort: Sort, cx: &mut Context<Self>) {
        self.sort = sort;
        nav::state(cx).db.set_setting(SORT_KEY, sort.key());
        self.layout(cx);
        cx.notify();
    }

    fn set_list_view(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.list_view == on {
            return;
        }
        self.list_view = on;
        nav::state(cx).db.set_setting(VIEW_KEY, if on { "list" } else { "grid" });
        self.layout(cx);
        cx.notify();
    }

    /// Back to everything: the chip to All, the filter emptied.
    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |i, cx| i.set_value("", window, cx));
        self.set_kind(None, cx);
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let row = self.rows.get(ix).copied().unwrap_or(Row::End);
        let el = match row {
            Row::Head => return self.head(window, cx),
            Row::Heading(k) => self.heading(k, cx),
            Row::Grid(k, r) => self.grid(k, r, cx),
            Row::Line(Kind::Songs, i) => self.song(i, cx),
            Row::Line(k, i) => self.line(k, i, cx),
            Row::Empty => self.empty(cx),
            Row::NoMatch => self.no_match(cx),
            Row::End => return div().h_6().into_any_element(),
        };
        // Each row arrives a beat after the one above it; rows of the list view four at a time.
        let nth = if matches!(row, Row::Line(..)) { ix / 4 } else { ix.saturating_sub(1) };
        self.arriving(nth, el, window, cx)
    }

    /// A row as the page opens: it fades and rises in a beat after the one above, as See all's do.
    fn arriving(&self, nth: usize, el: AnyElement, window: &mut Window, cx: &App) -> AnyElement {
        let delay = nth.min(6) as f32 * STAGGER;
        let p =
            ((self.opened.elapsed().as_secs_f32() - delay) / ARRIVE.as_secs_f32()).clamp(0., 1.);
        if p >= 1. {
            return el;
        }
        window.request_animation_frame();
        let shown = motion::enter(cx).sample(p);
        let rise = if motion::still(cx) { 0. } else { RISE * (1. - shown) };
        div().relative().top(px(rise)).opacity(shown).child(el).into_any_element()
    }

    /// The header (D66's, as an album's): the picture over a wash of its colours, the folders it
    /// sits in as links over the name sized to fit, what it holds as badges, then Add from
    /// library, New folder, Edit and the ⋯, and the tools under it all.
    fn head(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let all = model(cx).read(cx).all.clone();
        let Some(f) = self.folder(&all).cloned() else {
            let muted = cx.theme().muted_foreground;
            return div()
                .w_full()
                .p_6()
                .text_sm()
                .text_color(muted)
                .child(t("common.nothing_here"))
                .into_any_element();
        };
        let wash =
            super::detail::wash(f.cover.clone(), &mut self.wash, &mut self.spent, window, cx);
        let width = page_width(window, cx);
        let tools = self.tools(cx);
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let (primary, on_primary) = (theme.primary, theme.primary_foreground);
        let (side, r) = (art_side(width), theme::radius_xl());
        let art = art_frame(r, picture(&f.id, f.cover.clone(), side, r, cx), cx);
        let size = title_size(title_width(&f.name, window), title_room(width, side), width);
        let head = div()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .child(crumbs(&all, &f, cx))
            .child(title(f.name.clone(), size));
        let mut badges: Vec<AnyElement> = Kind::ALL
            .into_iter()
            .filter(|k| self.totals[*k as usize] > 0)
            .map(|k| badge(k.icon(), k.count(self.totals[k as usize]), cx))
            .collect();
        if badges.is_empty() {
            badges.push(badge("Folder01Icon", t("folders.empty"), cx));
        }
        let (add, new, edit, me) = (f.id.clone(), f.id.clone(), f.id.clone(), f.id.clone());
        let controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .child(
                solid("folder-add", "Add01Icon", t("folders.add"), primary, on_primary, 20., cx)
                    .flex_none()
                    .on_click(move |_, window, cx| open_add(add.clone(), window, cx)),
            )
            .child(
                button("folder-new")
                    .outline()
                    .icon(Icon::new(Hi("FolderAddIcon")))
                    .label(t("folders.new"))
                    .h(px(40.))
                    .px_4()
                    .flex_none()
                    .on_click(move |_, window, cx| open_new(Some(new.clone()), None, window, cx)),
            )
            .child(
                button("folder-edit")
                    .custom(ghost(muted, cx))
                    .border_1()
                    .border_color(border)
                    .icon(Icon::new(Hi("FolderEditIcon")))
                    .with_size(px(20. / 0.75))
                    .size(px(40.))
                    .flex_none()
                    .tooltip(t("folders.edit"))
                    .on_click(move |_, window, cx| open_edit(edit.clone(), window, cx)),
            )
            .child(more_button("folder-more", muted, cx, move |m, window, cx| {
                folder_menu(m, &me, Vec::new(), window, cx)
            }));
        let wash = wash.map(|art| {
            canvas(|_, _, _| {}, move |b, _, window, _| room::stretch(window, b, b, art.clone()))
                .absolute()
                .top_0()
                .left_0()
                .size_full()
        });
        div()
            .w_full()
            .relative()
            .overflow_hidden()
            .children(wash)
            .child(div().relative().p_6().pt_10().child(hero(
                width,
                art,
                head,
                badge_row(badges),
                controls,
                None,
                tools,
            )))
            .into_any_element()
    }

    /// The kinds as chips (when it holds more than one), the filter, the sort and the view. Shown
    /// once there is more than one thing to find, and while a filter is on.
    fn tools(&self, cx: &mut Context<Self>) -> Option<Div> {
        let total: usize = self.totals.iter().sum();
        if total < 2 && self.kind.is_none() && query(&self.filter, cx).is_empty() {
            return None;
        }
        let (fg, muted) = (cx.theme().foreground, cx.theme().muted_foreground);
        let kinds: Vec<Kind> =
            Kind::ALL.into_iter().filter(|k| self.totals[*k as usize] > 0).collect();
        let chips = (kinds.len() > 1).then(|| {
            let chip_for = |id: ElementId, label: String, kind: Option<Kind>| {
                let page = cx.entity().downgrade();
                chip(id, label, self.kind == kind, cx).on_click(move |_, _, cx| {
                    let _ = page.update(cx, |this, cx| this.set_kind(kind, cx));
                })
            };
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(chip_for("folder-kind-all".into(), t("common.all"), None))
                .children(kinds.iter().map(|&k| {
                    let n = self.totals[k as usize].to_string();
                    let label = tf("folders.chip", &[("label", &k.label()), ("count", &n)]);
                    chip_for(("folder-kind", k as usize).into(), label, Some(k))
                }))
        });
        let sort = self.sort;
        let page = cx.entity().downgrade();
        let picker = button("folder-sort")
            .custom(ghost(if sort == Sort::Added { muted } else { fg }, cx))
            .px_3()
            .icon(Icon::new(Hi("Sorting01Icon")))
            .label(sort.label())
            // Right-anchored: the button sits at the row's end, so the menu opens leftwards.
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut m, _, _| {
                for k in Sort::ALL {
                    let page = page.clone();
                    m = m.item(PopupMenuItem::new(k.label()).checked(k == sort).on_click(
                        move |_: &ClickEvent, _, cx: &mut App| {
                            let _ = page.update(cx, |this, cx| this.set_sort(k, cx));
                        },
                    ));
                }
                m
            });
        let view = |id: &'static str, name: &'static str, label: &str, list: bool| {
            let page = cx.entity().downgrade();
            let on = self.list_view == list;
            icon_button(
                id,
                name,
                16.,
                t(label),
                if on { fg } else { muted },
                cx,
                move |_, _, cx| {
                    let _ = page.update(cx, |this, cx| this.set_list_view(list, cx));
                },
            )
        };
        let (this, field) = (cx.entity().downgrade(), self.filter.clone());
        let find = div()
            .min_w_0()
            // Escape empties the box, as a playlist's does; an empty box lets it through.
            .capture_action(move |_: &Escape, window, cx| {
                if field.read(cx).value().is_empty() {
                    return;
                }
                let _ = this.update(cx, |this, cx| {
                    this.filter.update(cx, |i, cx| i.set_value("", window, cx));
                    this.layout(cx);
                    cx.notify();
                });
                cx.stop_propagation();
            })
            .child(filter_input(&self.filter, cx).w(px(240.)));
        Some(
            div().flex().flex_col().gap_3().children(chips).child(
                div().flex().flex_wrap().items_center().gap_1().child(find).child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .ml_auto()
                        .child(picker)
                        .child(view("folder-grid", "GridViewIcon", "library.view_grid", false))
                        .child(view("folder-list", "ListViewIcon", "library.view_list", true)),
                ),
            ),
        )
    }

    /// A part's name and how many it shows, over its cards; over the songs, Play all and Shuffle.
    fn heading(&self, k: Kind, cx: &mut Context<Self>) -> AnyElement {
        let first =
            self.rows.iter().find(|r| matches!(r, Row::Heading(_))) == Some(&Row::Heading(k));
        let plays = (k == Kind::Songs).then(|| {
            let (a, b) = (cx.entity().downgrade(), cx.entity().downgrade());
            let theme = cx.theme();
            let (muted, primary, on_primary) =
                (theme.muted_foreground, theme.primary, theme.primary_foreground);
            div()
                .flex_none()
                .ml_auto()
                .flex()
                .items_center()
                .gap_2()
                .child(icon_button(
                    "folder-songs-shuffle",
                    "ShuffleIcon",
                    18.,
                    t("common.shuffle_all"),
                    muted,
                    cx,
                    move |_, _, cx| play_from(&a, None, true, cx),
                ))
                .child(
                    solid(
                        "folder-songs-play",
                        "PlayIcon",
                        t("common.play_all"),
                        primary,
                        on_primary,
                        14.,
                        cx,
                    )
                    .h(px(32.))
                    .on_click(move |_, _, cx| play_from(&b, None, false, cx)),
                )
        });
        let theme = cx.theme();
        div()
            .w_full()
            .px_6()
            .when(!first, |d| d.pt_8())
            .pb_3()
            .flex()
            .items_center()
            .gap_2()
            .child(icon(k.icon()).size(px(18.)).text_color(theme.muted_foreground))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(theme::heading())
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.foreground)
                    .child(k.label()),
            )
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(self.len(k).to_string()),
            )
            .children(plays)
            .into_any_element()
    }

    /// The folder's songs to play: all of them in the page's order, the filter aside (it finds a
    /// song, it does not decide what plays after it, as Library's Songs), with its name and picture.
    fn songs(&self, cx: &App) -> Option<(Vec<SongItem>, String, Option<String>)> {
        let all = model(cx).read(cx).all.clone();
        let f = self.folder(&all)?;
        let lib = cx.global::<nav::Ui>().library.read(cx);
        let of: Vec<BrowseItem> =
            shown(f, lib).into_iter().filter(|i| Kind::of(i) == Kind::Songs).collect();
        let songs = arrange(&of, self.sort, "", &self.recents).iter().map(cards::as_song).collect();
        Some((songs, f.name.clone(), f.cover.clone()))
    }

    /// Song `i` of the Songs part: a track row that plays the folder's songs from it, and drags
    /// into another folder or onto a playlist.
    fn song(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.cards[Kind::Songs as usize - 1].get(i) else {
            return div().into_any_element();
        };
        let song = cards::as_song(item);
        let (page, id) = (cx.entity().downgrade(), song.video_id.clone());
        let opts =
            RowOpts { active: self.now.as_deref() == Some(id.as_str()), ..Default::default() };
        let row = tracks::track_row(
            SharedString::from(format!("folder-song-{i}")),
            &song,
            opts,
            tracks::From::List,
            cx,
            move |_, cx| play_from(&page, Some(&id), false, cx),
        );
        div().w_full().px_6().child(row).into_any_element()
    }

    /// Row `r` of a part's cards: folders open their page and take drops, the rest are the
    /// library's cards, which drag to another folder.
    fn grid(&self, k: Kind, r: usize, cx: &App) -> AnyElement {
        let w = cards::fill(self.width, self.cols);
        let start = (r * self.cols).min(self.len(k));
        let end = (start + self.cols).min(self.len(k));
        let row = div()
            .w_full()
            .flex()
            .gap(px(cards::GRID_GAP))
            .when(r > 0, |d| d.pt(px(cards::GRID_GAP)));
        let row = match k {
            Kind::Folders => {
                row.children(self.subs[start..end].iter().map(|s| folder_card(s, w, cx)))
            }
            k => row.children(self.cards[k as usize - 1][start..end].iter().zip(start..).map(
                |(item, i)| {
                    let id = SharedString::from(format!("folder-{}-{i}", k.key()));
                    dragged(item, cards::grid_card(item, id.clone().into(), w, cx), id, false)
                },
            )),
        };
        div().w_full().px_6().child(row).into_any_element()
    }

    /// One of a part's cards as a row (the list view).
    fn line(&self, k: Kind, i: usize, cx: &App) -> AnyElement {
        // The row pads its cover by 8, so its cover lines up with the page's 24.
        let el = match k {
            Kind::Folders => match self.subs.get(i) {
                Some(s) => folder_line(s, cx),
                None => return div().into_any_element(),
            },
            k => {
                let Some(item) = self.cards[k as usize - 1].get(i) else {
                    return div().into_any_element();
                };
                let id = SharedString::from(format!("folder-{}-row-{i}", k.key()));
                dragged(item, cards::list_row(item, id.clone(), None, cx), id, true)
            }
        };
        div().w_full().px_4().child(el).into_any_element()
    }

    /// Nothing in it yet: what it is for, and the two ways to fill it.
    fn empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let (primary, on_primary) = (theme.primary, theme.primary_foreground);
        let (add, new) = (self.id.clone(), self.id.clone());
        div()
            .w_full()
            .px_6()
            .pt_10()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .child(glyph(72., 0., theme::radius_xl(), cx))
            .child(
                div()
                    .w_full()
                    .mt_2()
                    .text_center()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fg)
                    .child(t("folders.empty_title")),
            )
            .child(
                div()
                    .w_full()
                    .max_w(px(420.))
                    .text_center()
                    .text_sm()
                    .text_color(muted)
                    .child(t("folders.empty_hint")),
            )
            .child(
                div()
                    .mt_3()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_3()
                    .child(
                        solid(
                            "folder-empty-add",
                            "Add01Icon",
                            t("folders.add"),
                            primary,
                            on_primary,
                            20.,
                            cx,
                        )
                        .flex_none()
                        .on_click(move |_, window, cx| open_add(add.clone(), window, cx)),
                    )
                    .child(
                        button("folder-empty-new")
                            .outline()
                            .icon(Icon::new(Hi("FolderAddIcon")))
                            .label(t("folders.new_inside"))
                            .h(px(40.))
                            .px_4()
                            .flex_none()
                            .on_click(move |_, window, cx| {
                                open_new(Some(new.clone()), None, window, cx)
                            }),
                    ),
            )
            .into_any_element()
    }

    /// The filter or the chip leaves nothing: say so, and offer the way back.
    fn no_match(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        div()
            .w_full()
            .px_6()
            .pt_4()
            .flex()
            .flex_col()
            .items_start()
            .gap_3()
            .child(div().text_sm().text_color(muted).child(t("common.no_matches")))
            .child(
                button("folder-clear")
                    .outline()
                    .icon(Icon::new(Hi("FilterHorizontalIcon")))
                    .label(t("folders.clear_filters"))
                    .h(px(36.))
                    .px_3()
                    .flex_none()
                    .on_click(cx.listener(|this, _, window, cx| this.clear_filters(window, cx))),
            )
            .into_any_element()
    }
}

impl Render for FolderPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        hover::follow_list(&self.list);
        let width = page_width(window, cx) - 48.;
        self.width = width;
        let cols = cards::columns(width);
        if cols != self.cols {
            self.cols = cols;
            self.layout(cx);
        }
        list(self.list.clone(), cx.processor(|this, ix, window, cx| this.row(ix, window, cx)))
            .size_full()
            .pb(px(super::bar_h()))
    }
}

/// The folders `f` sits in, outermost first, each a link to its page, after the Folders mark.
fn crumbs(all: &[Folder], f: &Folder, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let mut trail: Vec<&Folder> = Vec::new();
    let mut up = f.parent.as_deref();
    while let Some(p) = up.and_then(|p| all.iter().find(|f| f.id == p)) {
        if trail.iter().any(|t| t.id == p.id) {
            break;
        }
        trail.insert(0, p);
        up = p.parent.as_deref();
    }
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(muted)
        .child(icon("FolderLibraryIcon").size(px(14.)).text_color(muted))
        .child(t("folders.title"))
        .children(trail.into_iter().enumerate().map(|(i, p)| {
            let id = p.id.clone();
            div()
                .flex()
                .items_center()
                .gap_1()
                .min_w_0()
                .child(icon("ArrowRight01Icon").size(px(12.)).text_color(muted))
                .child(
                    button(("folder-crumb", i))
                        .custom(ghost(muted, cx))
                        // Cut, not run past the header: a name may be 80 characters.
                        .child(div().max_w(px(200.)).truncate().child(p.name.clone()))
                        .h(px(24.))
                        .px_2()
                        .min_w_0()
                        .on_click(move |_, _, cx| nav::go(Page::Folder(id.clone()), cx)),
                )
        }))
}

/// The header's picture. Under the pointer "Change image" fades in over it, through the hover
/// layer (D24); a click picks a file, and a picture dropped on it from the file manager is taken.
fn picture(id: &str, own: Option<String>, side: f32, r: Pixels, cx: &App) -> AnyElement {
    let key: ElementId = SharedString::from(format!("folder-picture-{id}")).into();
    let face = move |own: Option<&str>, t: f32, cx: &App| {
        div()
            .relative()
            .size(px(side))
            .flex_none()
            .child(art(own, side, r, cx))
            .when(t > 0., |d| d.child(change_veil(t, r)))
    };
    let draw: hover::Draw = {
        let own = own.clone();
        Rc::new(move |look, _, cx| face(own.as_deref(), look.t, cx).into_any_element())
    };
    let (pick, drop) = (id.to_owned(), id.to_owned());
    let el = div()
        .id(key.clone())
        .cursor_pointer()
        .child(face(own.as_deref(), 0., cx))
        .drag_over::<ExternalPaths>(|s, _, _, _| s.opacity(0.6))
        .on_drop(move |paths: &ExternalPaths, _, cx| {
            if let Some(p) = paths.paths().first() {
                set_cover(&drop, Some(p.clone()), cx);
            }
        })
        .on_click(move |_, _, cx| pick_cover(pick.clone(), cx));
    hover::report(el, key, draw).into_any_element()
}

/// Plays the folder page's songs from the one `from` (none: the top, or shuffled).
fn play_from(page: &WeakEntity<FolderPage>, from: Option<&str>, shuffle: bool, cx: &mut App) {
    let Some((songs, name, art)) = page.upgrade().and_then(|p| p.read(cx).songs(cx)) else {
        return;
    };
    let start = from.and_then(|id| songs.iter().position(|s| s.video_id == id));
    queue::remember_art(&name, art, cx);
    super::detail::play_source((songs, None, name, None), start, shuffle, None, cx);
}

/// A library card on a folder's page, wrapped so it drags into another folder (here or in the
/// sidebar) as the sidebar's rows do.
fn dragged(item: &BrowseItem, el: AnyElement, id: SharedString, full: bool) -> AnyElement {
    let moved = Moved { what: Moving::Item(item.clone()), card: ghost_of(item) };
    div()
        .id(SharedString::from(format!("{id}-drag")))
        .when(full, |d| d.w_full())
        .child(el)
        .on_drag(moved, |d, grab, _, cx| cx.new(|_| queue::Ghost { song: d.card.clone(), grab }))
        .into_any_element()
}

/// What a folder's card or row does beyond its face: a card, a folder or songs dropped on it go
/// in, it drags into another, and its menu is a folder's.
fn folder_surface(face: Stateful<Div>, s: &Sub) -> Stateful<Div> {
    let (into, songs_into) = (s.id.clone(), s.id.clone());
    let moved = Moved {
        what: Moving::Folder(s.id.clone()),
        card: SongItem { title: s.name.clone(), thumbnail: s.cover.clone(), ..Default::default() },
    };
    face.on_drop(move |d: &Moved, _, cx| {
        if takes(&model(cx).read(cx).all, &d.what, &into) {
            move_to(&d.what, Some(&into), cx);
        }
    })
    .on_drop(move |d: &Dragged, _, cx| put_songs(d.songs(), &songs_into, cx))
    .on_drag(moved, |d, grab, _, cx| cx.new(|_| queue::Ghost { song: d.card.clone(), grab }))
}

/// A folder inside this one as a card: its picture with the folder mark on it, its name and size.
/// It lights through the hover layer as a library card does (D24).
fn folder_card(s: &Sub, w: f32, cx: &App) -> AnyElement {
    let key: ElementId = SharedString::from(format!("folder-sub-{}", s.id)).into();
    let draw: hover::Draw = {
        let (s, key) = (s.clone(), key.clone());
        Rc::new(move |look, _, cx| folder_face(&s, &key, look, false, w, cx).into_any_element())
    };
    let menu = s.id.clone();
    let face = folder_surface(folder_face(s, &key, Look::REST, true, w, cx), s);
    hover::report_card(face, key, draw)
        .context_menu(move |m, window, cx| folder_menu(m, &menu, Vec::new(), window, cx))
        .into_any_element()
}

fn folder_face(s: &Sub, id: &ElementId, look: Look, live: bool, w: f32, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, fg, muted) = (theme.background, theme.foreground, theme.muted_foreground);
    let r = theme::radius_lg();
    // On a picture, a small folder in the corner says this opens a folder, not a playlist.
    let mark = s.cover.is_some().then(|| {
        div()
            .absolute()
            .top_2()
            .left_2()
            .size_7()
            .rounded_full()
            .bg(bg.opacity(0.9))
            .shadow_md()
            .flex()
            .items_center()
            .justify_center()
            .child(icon("Folder01Icon").size(px(14.)).text_color(fg))
    });
    let picture = div()
        .relative()
        .size(px(w))
        .flex_none()
        .child(div().absolute().inset_0().child(art(s.cover.as_deref(), w, r, cx)))
        .when(!live, |d| d.child(cards::dim(r, look.t)))
        .child(cards::hairline(r, fg))
        .children(mark)
        .child(cards::more_spot(id, live, look.t, 8., w - 40., bg.opacity(0.9), fg));
    let open = s.id.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(w))
        .flex_none()
        .flex()
        .flex_col()
        .gap_2()
        // Opaque over the card it covers (D24).
        .when(!live && !hover::under(), |d| d.bg(bg))
        .when(live, |d| {
            d.cursor_pointer().on_click(move |_, _, cx| nav::go(Page::Folder(open.clone()), cx))
        })
        .child(picture)
        .child(
            div()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(s.name.clone()),
                )
                .child(div().text_xs().text_color(muted).truncate().child(count_label(s.count))),
        )
}

/// A folder inside this one as a row (the list view), as `cards::list_row` draws a card.
fn folder_line(s: &Sub, cx: &App) -> AnyElement {
    let key: ElementId = SharedString::from(format!("folder-line-{}", s.id)).into();
    let draw: hover::Draw = {
        let (s, key) = (s.clone(), key.clone());
        Rc::new(move |look, _, cx| line_face(&s, &key, look, false, cx).into_any_element())
    };
    let menu = s.id.clone();
    let face = folder_surface(line_face(s, &key, Look::REST, true, cx), s);
    hover::report(face, key, draw)
        .context_menu(move |m, window, cx| folder_menu(m, &menu, Vec::new(), window, cx))
        .into_any_element()
}

fn line_face(s: &Sub, id: &ElementId, look: Look, live: bool, cx: &App) -> Stateful<Div> {
    const ART: f32 = 48.;
    let theme = cx.theme();
    let (bg, fg, muted) = (theme.background, theme.foreground, theme.muted_foreground);
    let r = theme::radius_md();
    let open = s.id.clone();
    div()
        .id(id.clone())
        .relative()
        .w_full()
        .h(px(cards::LIST_H))
        .px_2()
        .flex()
        .items_center()
        .gap_3()
        .rounded(theme::radius_lg())
        // Opaque over the row it covers, the accent's wash over it as the pointer comes (D24).
        .when(!live, |d| d.bg(bg.blend(theme.accent.opacity(look.t))))
        .when(live, |d| {
            d.cursor_pointer().on_click(move |_, _, cx| nav::go(Page::Folder(open.clone()), cx))
        })
        .child(
            div()
                .relative()
                .size(px(ART))
                .flex_none()
                .child(art(s.cover.as_deref(), ART, r, cx))
                .child(cards::hairline(r, fg)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(s.name.clone()),
                )
                .child(div().text_xs().text_color(muted).truncate().child(count_label(s.count))),
        )
        .child(div().flex_none().w_10())
        .child(cards::more_spot(
            id,
            live,
            look.t,
            8.,
            (cards::LIST_H - 32.) / 2.,
            bg.opacity(0.9),
            fg,
        ))
}

/// Add from library: the library's playlists, albums and artists not in the folder yet, ticked
/// many at a time and put in with one write. One in another folder says so: adding moves it.
pub(super) fn open_add(id: String, window: &mut Window, cx: &mut App) {
    let title = tf("folders.add_title", &[("name", &name_of(&id, cx))]);
    let view = cx.new(|cx| AddPicker::new(id, window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        super::widgets::dialog(dialog, window, cx)
            .title(title.clone())
            .w(px(520.))
            .child(view.clone())
    });
}

struct AddPicker {
    id: String,
    input: Entity<InputState>,
    kind: Option<Kind>,
    /// What shows, as the last render listed it: the rows read it.
    shown: Vec<BrowseItem>,
    /// Ticked ids, in the order they were ticked.
    chosen: Vec<String>,
    /// Where each of `shown` sits now, if in another folder.
    elsewhere: Vec<Option<String>>,
    _subs: Vec<Subscription>,
}

/// A row of the picker.
const ADD_ROW: f32 = 56.;

impl AddPicker {
    fn new(id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("folders.add_filter")));
        let subs = vec![
            cx.subscribe(&input, |_, _, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    cx.notify();
                }
            }),
            // The library may still be loading as the dialog opens.
            cx.observe(&cx.global::<nav::Ui>().library.clone(), |_, _, cx| cx.notify()),
        ];
        let field = input.clone();
        cx.defer_in(window, move |_, window, cx| field.update(cx, |i, cx| i.focus(window, cx)));
        AddPicker {
            id,
            input,
            kind: None,
            shown: Vec::new(),
            chosen: Vec::new(),
            elsewhere: Vec::new(),
            _subs: subs,
        }
    }

    /// What the library holds that can go in and is not in this folder, kinds in the sidebar's
    /// order. Liked Music and On Repeat stay out while Settings hides them (D123).
    fn targets(&self, cx: &App) -> Vec<BrowseItem> {
        let all = &model(cx).read(cx).all;
        let lib = cx.global::<nav::Ui>().library.read(cx);
        let here = all.iter().find(|f| f.id == self.id);
        lib.playlists
            .iter()
            .chain(&lib.albums)
            .chain(&lib.artists)
            .filter(|i| store::holds(i.kind) && !i.id.is_empty())
            .filter(|i| !crate::model::hidden(&i.id))
            .filter(|i| here.is_none_or(|f| !f.items.iter().any(|x| bare(&x.id) == bare(&i.id))))
            .cloned()
            .collect()
    }

    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.chosen.iter().position(|c| c == id) {
            Some(at) => {
                self.chosen.remove(at);
            }
            None => self.chosen.push(id.to_owned()),
        }
        cx.notify();
    }

    /// Ticks everything shown, or clears the ticks when it all is.
    fn toggle_shown(&mut self, cx: &mut Context<Self>) {
        let all_on = self.shown.iter().all(|i| self.chosen.contains(&i.id));
        if all_on {
            self.chosen.retain(|c| !self.shown.iter().any(|i| i.id == *c));
        } else {
            for i in &self.shown {
                if !self.chosen.contains(&i.id) {
                    self.chosen.push(i.id.clone());
                }
            }
        }
        cx.notify();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.targets(cx);
        let picked: Vec<BrowseItem> = self
            .chosen
            .iter()
            .filter_map(|c| targets.iter().find(|i| i.id == *c).cloned())
            .collect();
        if picked.is_empty() {
            return;
        }
        store::put_many(&nav::state(cx).db, &picked, Some(&self.id));
        reload(cx);
        let (n, name) = (picked.len().to_string(), name_of(&self.id, cx));
        toast::success(cx, tf("folders.added", &[("count", &n), ("name", &name)]));
        window.close_dialog(cx);
    }

    fn row(&self, i: usize, me: Entity<Self>) -> AnyElement {
        let Some(p) = self.shown.get(i).cloned() else { return div().into_any_element() };
        let ticked = self.chosen.contains(&p.id);
        let note = self.elsewhere.get(i).cloned().flatten();
        motion::hovered(("folder-pick", i), move |h, _, cx| {
            let theme = cx.theme();
            let (muted, wash) = (theme.muted_foreground, theme.accent);
            let r = if p.kind == "artist" { px(20.) } else { theme::radius_md() };
            let id = p.id.clone();
            let me = me.clone();
            let row = div()
                .id(("folder-pick", i))
                .w_full()
                .h(px(ADD_ROW))
                .p_2()
                .flex()
                .items_center()
                .gap_3()
                .rounded(theme::radius_lg())
                .cursor_pointer()
                .when(h.t > 0., |d| d.bg(wash.opacity(h.t)))
                .child(picker::tick(ticked, cx))
                .child(cover(&cards::as_song(&p), 40., r, 96, cx))
                .child(picker::name_over_subtitle(&p, muted))
                .children(note.clone().map(|n| {
                    div()
                        .flex_none()
                        .max_w(px(140.))
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(muted)
                        .child(icon("Folder01Icon").size(px(12.)).flex_none().text_color(muted))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(tf("folders.in_folder", &[("name", &n)])),
                        )
                }))
                .on_click(move |_, _, cx| me.update(cx, |this, cx| this.toggle(&id, cx)));
            h.track(row).into_any_element()
        })
        .into_any_element()
    }
}

impl Render for AddPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let q = self.input.read(cx).value().trim().to_lowercase();
        let targets = self.targets(cx);
        let kinds: Vec<Kind> =
            Kind::CARDS.into_iter().filter(|k| targets.iter().any(|i| Kind::of(i) == *k)).collect();
        if self.kind.is_some_and(|k| !kinds.contains(&k)) {
            self.kind = None;
        }
        // Ticks on what has gone (moved in from the sidebar meanwhile) are dropped.
        self.chosen.retain(|c| targets.iter().any(|i| i.id == *c));
        self.shown = targets
            .iter()
            .filter(|i| self.kind.is_none_or(|k| Kind::of(i) == k) && finds(i, &q))
            .cloned()
            .collect();
        let all = model(cx).read(cx).all.clone();
        self.elsewhere =
            self.shown.iter().map(|i| store::holder(&all, &i.id).map(|f| f.name.clone())).collect();
        let n = self.shown.len();
        let me = cx.entity();
        let chips = (kinds.len() > 1).then(|| {
            let chip_for = |id: ElementId, label: String, kind: Option<Kind>| {
                let me = me.clone();
                chip(id, label, self.kind == kind, cx).on_click(move |_, _, cx| {
                    me.update(cx, |this, cx| {
                        this.kind = kind;
                        cx.notify();
                    })
                })
            };
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(chip_for("folder-pick-all".into(), t("common.all"), None))
                .children(kinds.iter().map(|&k| {
                    chip_for(("folder-pick-kind", k as usize).into(), k.label(), Some(k))
                }))
        });
        let all_on = n > 0 && self.shown.iter().all(|i| self.chosen.contains(&i.id));
        let bulk = (n > 1).then(|| {
            let me = me.clone();
            let label = if all_on {
                t("selection.clear")
            } else {
                tf("selection.select_all", &[("count", &n.to_string())])
            };
            button("folder-pick-bulk")
                .custom(ghost(muted, cx))
                .label(label)
                .h(px(28.))
                .px_3()
                .flex_none()
                .ml_auto()
                .on_click(move |_, _, cx| me.update(cx, |this, cx| this.toggle_shown(cx)))
        });
        let body = if n == 0 {
            let note = if !q.is_empty() || self.kind.is_some() {
                t("common.no_matches")
            } else if cx.global::<nav::Ui>().library.read(cx).loading {
                t("common.loading")
            } else {
                t("folders.all_here")
            };
            div().py_6().text_sm().text_color(muted).child(note).into_any_element()
        } else {
            // Only the rows on screen are built: a library of hundreds of playlists stays cheap.
            let rows = me.clone();
            uniform_list(
                "folder-picks",
                n,
                cx.processor(move |this, range: Range<usize>, _, _| {
                    range.map(|i| this.row(i, rows.clone())).collect::<Vec<_>>()
                }),
            )
            .h(px((n as f32 * ADD_ROW).min(392.)))
            .into_any_element()
        };
        let count = self.chosen.len();
        let ok = if count == 0 {
            t("common.add")
        } else {
            tf("folders.add_count", &[("count", &count.to_string())])
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(filter_input(&self.input, cx).w_full())
            .when(chips.is_some() || bulk.is_some(), |d| {
                d.child(
                    div().flex().flex_wrap().items_center().gap_2().children(chips).children(bulk),
                )
            })
            .child(body)
            .child(div().pt_2().child(dialog_footer_icon(
                ok,
                Some("Add01Icon"),
                count == 0,
                cx.listener(|this, _, window, cx| this.add(window, cx)),
            )))
    }
}

/// The folders a drag can be dropped on: `id` itself and its kin, never a folder `what` holds.
pub(super) fn takes(all: &[Folder], what: &Moving, into: &str) -> bool {
    match what {
        Moving::Item(i) => store::holder(all, &i.id).is_none_or(|f| f.id != into),
        Moving::Folder(f) => {
            !store::within(all, into, f)
                && all.iter().find(|x| x.id == *f).is_none_or(|x| x.parent.as_deref() != Some(into))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(kind: &'static str, id: &str, title: &str) -> BrowseItem {
        BrowseItem {
            kind,
            id: id.into(),
            title: title.into(),
            subtitle: None,
            thumbnail: None,
            duration: None,
            album_id: None,
            artist_runs: Vec::new(),
            play_count: None,
            is_video: false,
            is_upload: false,
            explicit: false,
            avatar: None,
        }
    }

    #[test]
    fn a_folder_sorts_newest_in_first_and_by_what_played() {
        let items = [
            card("playlist", "PL1", "b"),
            card("album", "MPRE2", "c"),
            card("playlist", "PL3", "a"),
        ];
        let ids = |v: Vec<BrowseItem>| v.into_iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(arrange(&items, Sort::Added, "", &[])), ["PL3", "MPRE2", "PL1"]);
        assert_eq!(ids(arrange(&items, Sort::Title, "", &[])), ["PL3", "PL1", "MPRE2"]);
        // Played: the recents' order (a library id finds its bare twin), the rest newest in first.
        let recent = [card("playlist", "VLPL1", "b")];
        assert_eq!(ids(arrange(&items, Sort::Played, "", &recent)), ["PL1", "PL3", "MPRE2"]);
        assert_eq!(ids(arrange(&items, Sort::Added, "c", &[])), ["MPRE2"]);
        assert_eq!(Kind::of(&items[1]), Kind::Albums);
    }
}
