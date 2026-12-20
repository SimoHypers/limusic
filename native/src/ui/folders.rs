//! Folders of the library (D124): the listener's own grouping of playlists, albums and artists,
//! folders inside folders too, kept on this machine by the engine (`limusic_core::folders`). The
//! sidebar draws them as a tree that opens in place (`sidebar/tree.rs`); a folder's own page
//! (`Page::Folder`) shows what it holds as cards. Every card's menu moves it into one.

use std::time::Instant;

use gpui::{
    div, img, list, prelude::*, px, Anchor, AnyElement, App, ClickEvent, Context, Entity,
    FontWeight, Global, ListAlignment, ListState, Subscription, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_component::{ActiveTheme as _, Icon, WindowExt as _};
use innertube::{BrowseItem, SongItem};
use limusic_core::folders::{self as store, bare, Folder};
use limusic_core::state::AppState;

use super::home::{ARRIVE, RISE, STAGGER};
use super::nav::{self, Page};
use super::tracks::Hi;
use super::widgets::{button, chip, cover, cover_src, dialog_footer_icon, ghost, icon};
use super::{cards, motion, toast};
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
fn reload(cx: &mut App) {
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

/// The library's own list for a card of `kind`, and whether it has loaded.
fn list_of<'a>(lib: &'a Library, kind: &str) -> (&'a [BrowseItem], bool) {
    match kind {
        "album" => (&lib.albums, lib.extras_loaded),
        "artist" => (&lib.artists, lib.extras_loaded),
        _ => (&lib.playlists, lib.loaded),
    }
}

/// A folder's cards as the library has them now (a renamed playlist shows its new name). One the
/// library no longer has goes once its list has loaded without it, as a pin does; it comes back if
/// it is saved again. Liked Music and On Repeat stay out while Settings hides them (D123).
pub(super) fn shown(f: &Folder, lib: &Library) -> Vec<BrowseItem> {
    f.items
        .iter()
        .filter(|i| !crate::model::hidden(&i.id))
        .filter_map(|i| {
            let (list, loaded) = list_of(lib, i.kind);
            match list.iter().find(|l| bare(&l.id) == bare(&i.id)) {
                Some(live) => Some(live.clone()),
                None if loaded => None,
                None => Some(i.clone()),
            }
        })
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

/// Up to four pictures for `f`'s mosaic: its cards first, then its folders'.
pub(super) fn covers(all: &[Folder], f: &Folder, lib: &Library) -> Vec<String> {
    let mut out: Vec<String> = shown(f, lib).into_iter().filter_map(|i| i.thumbnail).collect();
    for k in kids(all, Some(&f.id)) {
        if out.len() >= 4 {
            break;
        }
        out.extend(covers(all, k, lib));
    }
    out.truncate(4);
    out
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

/// Asks for a name and makes a folder inside `parent`; `then` moves into it once it exists.
pub(super) fn open_new(
    parent: Option<String>,
    then: Option<Moving>,
    window: &mut Window,
    cx: &mut App,
) {
    open_name(Naming::New { parent, then }, window, cx);
}

pub(super) fn open_rename(id: String, window: &mut Window, cx: &mut App) {
    let name = name_of(&id, cx);
    open_name(Naming::Rename { id, name }, window, cx);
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
    store::delete(&nav::state(cx).db, id);
    reload(cx);
    // Its page goes with it: back to where the listener came from.
    if matches!(&cx.global::<nav::Ui>().nav.read(cx).page, Page::Folder(f) if f == id) {
        nav::back(cx);
    }
}

/// "Move to folder" in a card's menu, for what a folder can hold and the library has.
pub(super) fn menu_entry(
    menu: PopupMenu,
    item: &BrowseItem,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let all = model(cx).read(cx).all.clone();
    let lib = cx.global::<nav::Ui>().library.clone();
    let mine = lib.read(cx).has(item) || store::holder(&all, &item.id).is_some();
    if !store::holds(item.kind) || item.id.is_empty() || !mine {
        return menu;
    }
    let now = store::holder(&all, &item.id).map(|f| f.id.clone());
    let what = Moving::Item(item.clone());
    let label = t("folders.move_to");
    menu.submenu_with_icon(Some(Icon::new(Hi("FolderTransferIcon"))), label, window, cx, {
        move |m, _, _| targets(m, &all, &what, now.as_deref(), None)
    })
}

/// A folder's own menu: open it (unless its page is on screen), make one inside, rename, move,
/// delete.
pub(super) fn folder_menu(
    menu: PopupMenu,
    id: &str,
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
    let (a, b, c, d) = (f.id.clone(), f.id.clone(), f.id.clone(), f.id.clone());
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
            t("folders.new_inside"),
            "FolderAddIcon",
            Box::new(move |window, cx| open_new(Some(b.clone()), None, window, cx)),
        ))
        .item(entry(
            t("folders.rename"),
            "FolderEditIcon",
            Box::new(move |window, cx| open_rename(c.clone(), window, cx)),
        ));
    let parent = f.parent.clone();
    let menu = menu.submenu_with_icon(
        Some(Icon::new(Hi("FolderTransferIcon"))),
        t("folders.move_to"),
        window,
        cx,
        move |m, _, _| targets(m, &all, &what, parent.as_deref(), Some(&f.id)),
    );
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
    New { parent: Option<String>, then: Option<Moving> },
    Rename { id: String, name: String },
}

fn open_name(naming: Naming, window: &mut Window, cx: &mut App) {
    let title = t(match naming {
        Naming::New { .. } => "folders.new",
        Naming::Rename { .. } => "folders.rename",
    });
    let view = cx.new(|cx| NameFolder::new(naming, window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        super::widgets::dialog(dialog, window, cx)
            .title(title.clone())
            .w(px(400.))
            .child(view.clone())
    });
}

struct NameFolder {
    input: Entity<InputState>,
    naming: Naming,
    _sub: Subscription,
}

impl NameFolder {
    fn new(naming: Naming, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut i = InputState::new(window, cx).placeholder(t("folders.name_placeholder"));
            if let Naming::Rename { name, .. } = &naming {
                i.set_value(name.clone(), window, cx);
            }
            i
        });
        let _sub =
            cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.save(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            });
        // Focused once the dialog has opened, or the dialog takes the focus back.
        let field = input.clone();
        cx.defer_in(window, move |_, window, cx| field.update(cx, |i, cx| i.focus(window, cx)));
        NameFolder { input, naming, _sub }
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
            Naming::Rename { id, .. } => store::rename(&db, id, &name),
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
            Naming::Rename { .. } => (t("common.save"), "FolderEditIcon"),
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .when(matches!(self.naming, Naming::New { .. }), |d| {
                d.child(div().text_sm().text_color(muted).child(t("folders.new_desc")))
            })
            .child(Input::new(&self.input).rounded(theme::radius_4xl()))
            .child(dialog_footer_icon(
                ok,
                Some(mark),
                empty,
                cx.listener(|this, _, window, cx| this.save(window, cx)),
            ))
    }
}

/// A folder's tile where a cover would be: its glyph on the primary's wash, open or shut, as On
/// Repeat's tile is drawn. `open` 0..1 crossfades the two glyphs; `side` is the tile's.
pub(super) fn glyph(side: f32, open: f32, cx: &App) -> AnyElement {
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
        .rounded(theme::radius_md())
        .bg(primary.opacity(0.1))
        .when(open < 1., |d| d.child(glyph("Folder01Icon", 1. - open)))
        .when(open > 0., |d| d.child(glyph("FolderOpenIcon", open)))
        .into_any_element()
}

/// A folder's picture on its page: four covers in a square once it holds four, else its first
/// cover, else its glyph.
fn mosaic(pics: &[String], side: f32, cx: &App) -> AnyElement {
    let r = theme::radius_xl();
    let song = |url: &String| SongItem { thumbnail: Some(url.clone()), ..Default::default() };
    let srcs: Vec<_> = pics.iter().filter_map(|p| cover_src(&song(p), 240)).collect();
    if srcs.len() < 4 {
        return match pics.first() {
            Some(p) => cover(&song(p), side, r, 400, cx),
            None => glyph(side, 0., cx),
        };
    }
    let half = px(side / 2.);
    // The frame clips to a plain box: each quarter rounds its own outer corner.
    let quarter = |(i, src)| {
        let el = img(src).size(half).flex_none().object_fit(gpui::ObjectFit::Cover);
        match i {
            0 => el.rounded_tl(r),
            1 => el.rounded_tr(r),
            2 => el.rounded_bl(r),
            _ => el.rounded_br(r),
        }
    };
    div()
        .size(px(side))
        .flex_none()
        .flex()
        .flex_wrap()
        .children(srcs.into_iter().take(4).enumerate().map(quarter))
        .into_any_element()
}

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Head,
    /// The folders inside, as chips.
    Subs,
    Grid(usize),
    Empty,
    End,
}

/// A folder's page: its picture, where it sits, its name and size, then what it holds as cards.
pub struct FolderPage {
    id: String,
    items: Vec<BrowseItem>,
    rows: Vec<Row>,
    cols: usize,
    width: f32,
    /// When the page opened, so its rows of cards arrive as Home's shelves do.
    opened: Instant,
    list: ListState,
    _subs: Vec<Subscription>,
}

impl FolderPage {
    pub(super) fn new(id: String, cx: &mut Context<Self>) -> Self {
        let library = cx.global::<nav::Ui>().library.clone();
        let folders = model(cx);
        let subs = vec![
            cx.observe(&folders, |this, _, cx| {
                this.layout(cx);
                cx.notify();
            }),
            cx.observe(&library, |this, _, cx| {
                this.layout(cx);
                cx.notify();
            }),
        ];
        let mut me = FolderPage {
            id,
            items: Vec::new(),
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

    fn layout(&mut self, cx: &App) {
        let all = model(cx).read(cx).all.clone();
        let lib = cx.global::<nav::Ui>().library.read(cx);
        self.items = self.folder(&all).map(|f| shown(f, lib)).unwrap_or_default();
        let subs = !kids(&all, Some(&self.id)).is_empty();
        let mut rows = vec![Row::Head];
        if subs {
            rows.push(Row::Subs);
        }
        if self.items.is_empty() && !subs {
            rows.push(Row::Empty);
        }
        rows.extend((0..self.items.len().div_ceil(self.cols)).map(Row::Grid));
        rows.push(Row::End);
        if rows != self.rows {
            self.rows = rows;
            self.list.reset(self.rows.len());
        }
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let row = self.rows.get(ix).copied().unwrap_or(Row::End);
        let el = match row {
            Row::Head => return self.head(window, cx),
            Row::Subs => self.subs(cx),
            Row::Grid(r) => div()
                .w_full()
                .px_6()
                .child(cards::grid_row("folder-card", &self.items, r, self.cols, self.width, cx))
                .into_any_element(),
            Row::Empty => self.empty(cx),
            Row::End => return div().h_6().into_any_element(),
        };
        let nth = match row {
            Row::Grid(r) => r + 1,
            _ => 0,
        };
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

    /// The picture, the way here (the folders it sits in, each one a link), the name, the size,
    /// Rename and the ⋯.
    fn head(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let all = model(cx).read(cx).all.clone();
        let Some(f) = self.folder(&all) else {
            let muted = cx.theme().muted_foreground;
            return div()
                .w_full()
                .p_6()
                .text_sm()
                .text_color(muted)
                .child(t("common.nothing_here"))
                .into_any_element();
        };
        let lib = cx.global::<nav::Ui>().library.read(cx);
        let pics = covers(&all, f, lib);
        let n = size(&all, f, lib);
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let narrow = super::detail::page_width(window, cx) < 560.;
        let side = if narrow { 120. } else { 168. };
        // The folders it sits in, outermost first.
        let mut trail = Vec::new();
        let mut up = f.parent.clone();
        while let Some(p) = up.and_then(|p| all.iter().find(|f| f.id == p)) {
            if trail.iter().any(|t: &Folder| t.id == p.id) {
                break;
            }
            trail.insert(0, p.clone());
            up = p.parent.clone();
        }
        let crumbs = div()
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
                    .child(icon("ArrowRight01Icon").size(px(12.)).text_color(muted))
                    .child(
                        button(("folder-crumb", i))
                            .custom(ghost(muted, cx))
                            .label(p.name.clone())
                            .h(px(24.))
                            .px_2()
                            .on_click(move |_, _, cx| nav::go(Page::Folder(id.clone()), cx)),
                    )
            }));
        let me = self.id.clone();
        let rename = button("folder-rename")
            .outline()
            .icon(Icon::new(Hi("FolderEditIcon")))
            .label(t("folders.rename"))
            .h(px(36.))
            .px_3()
            .flex_none()
            .on_click(move |_, window, cx| open_rename(me.clone(), window, cx));
        let me = self.id.clone();
        let more = button("folder-more")
            .custom(ghost(muted, cx))
            .icon(Icon::new(Hi("MoreHorizontalIcon")))
            .size(px(36.))
            .flex_none()
            .tooltip(t("a11y.more_options"))
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |m, window, cx| {
                folder_menu(m, &me, window, cx)
            });
        div()
            .w_full()
            .px_6()
            .pt_6()
            .pb_6()
            .flex()
            .items_end()
            .gap_6()
            .child(
                div()
                    .flex_none()
                    .rounded(theme::radius_xl())
                    .shadow_lg()
                    .child(mosaic(&pics, side, cx)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(crumbs)
                    .child(
                        div()
                            .min_w_0()
                            .font_family(theme::heading())
                            .text_size(px(if narrow { 28. } else { 40. }))
                            .line_height(px(if narrow { 34. } else { 46. }))
                            .font_weight(FontWeight::BOLD)
                            .text_color(fg)
                            .child(f.name.clone()),
                    )
                    .child(div().text_sm().text_color(muted).child(count_label(n)))
                    .child(div().mt_2().flex().items_center().gap_2().child(rename).child(more)),
            )
            .into_any_element()
    }

    /// The folders inside this one, as chips that open them.
    fn subs(&self, cx: &mut Context<Self>) -> AnyElement {
        let all = model(cx).read(cx).all.clone();
        let muted = cx.theme().muted_foreground;
        let chips = kids(&all, Some(&self.id)).into_iter().enumerate().map(|(i, k)| {
            let id = k.id.clone();
            chip(("folder-sub", i), k.name.clone(), false, cx)
                .icon(Icon::new(Hi("Folder01Icon")))
                .flex_none()
                .on_click(move |_, _, cx| nav::go(Page::Folder(id.clone()), cx))
        });
        div()
            .w_full()
            .px_6()
            .pb_6()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child(t("folders.subfolders")),
            )
            .child(div().flex().flex_wrap().gap_2().children(chips))
            .into_any_element()
    }

    /// Nothing in it yet: how to fill it.
    fn empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        div()
            .w_full()
            .px_6()
            .pt_8()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .child(glyph(64., 0., cx))
            .child(
                div()
                    .w_full()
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
            .into_any_element()
    }
}

impl Render for FolderPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        super::hover::follow_list(&self.list);
        let width = super::detail::page_width(window, cx) - 48.;
        self.width = width;
        let cols = cards::columns(width);
        if cols != self.cols {
            self.cols = cols;
            self.layout(cx);
        }
        list(self.list.clone(), cx.processor(|this, ix, window, cx| this.row(ix, window, cx)))
            .size_full()
            .pb(px(super::BAR_H))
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
