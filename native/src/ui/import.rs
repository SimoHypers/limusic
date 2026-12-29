//! Import from Spotify (#375): `ImportDialog.svelte` and `import.svelte.ts`. The work is the
//! engine's (`limusic_core::import`); this follows its `import-progress` events in one model that
//! the dialog, the sidebar's pill and a playlist's "From Spotify" badge read.
//!
//! Past the web dialog (D39): the time left is the engine's estimate from the first search, the
//! hourly budget's waits included, with the clock time past an hour and a half; a row to check
//! says what differs from the Spotify track; a link imported before offers to update that
//! playlist rather than make a copy; a Spotify link on the clipboard fills the field; a row's
//! picker opens in the row instead of a popover over the list; a file dropped anywhere on the
//! window reads, the dialog open or not.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    div, img, list, prelude::*, px, relative, AnyElement, App, Context, Div, Entity, ExternalPaths,
    FontWeight, Global, ListAlignment, ListState, PathPromptOptions, SharedString, Subscription,
    Window,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::radio::Radio;
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, WindowExt as _};
use innertube::{BrowseItem, SongItem};
use limusic_core::db::now_secs;
use limusic_core::import::{
    self, CreateOptions, Phase, Preview, Resolved, ReviewRow, Snapshot, Tier,
};
use limusic_core::spotify::{self, ListKind};

use super::nav::{self, Page};
use super::palette::{open_song, How};
use super::stats::Dates;
use super::tracks::Hi;
use super::widgets::{button, cover, icon, icon_button, placeholder, thumb};
use super::{covers, motion, toast};
use crate::i18n::{t, tf};
use crate::theme;

const SPOTIFY_PRIVACY: &str = "https://www.spotify.com/account/privacy/";
/// The dialog's widths: shadcn's `sm:max-w-lg`, and `sm:max-w-3xl` while reviewing.
const NARROW: f32 = 512.;
const WIDE: f32 = 768.;

// --- the model ----------------------------------------------------------------------------------

/// What the window knows of the import: the engine's job as its last event told it, what the last
/// read found, and whether the dialog is up.
#[derive(Default)]
pub(super) struct Model {
    snapshot: Option<Snapshot>,
    /// The newest job an event spoke for. A command's reply can land after that job's first
    /// events (a re-import that is all cached reaches review at once), and must not undo them.
    seen: u64,
    preview: Option<Preview>,
    /// Counts the reads, so the dialog ticks every list of a new one.
    reads: u64,
    /// The link the preview was read from.
    link: Option<String>,
    /// The lists picked at the last start, so Try again starts the same import.
    picked: Vec<usize>,
    reading: bool,
    open: bool,
    /// An "Update from Spotify" asked for and not answered yet: the badge says Updating at once.
    asking: Option<String>,
}

struct Imports(Entity<Model>);

impl Global for Imports {}

pub(super) fn model(cx: &mut App) -> Entity<Model> {
    if let Some(m) = cx.try_global::<Imports>() {
        return m.0.clone();
    }
    let m = cx.new(|_| Model::default());
    cx.set_global(Imports(m.clone()));
    m
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Source,
    Pick,
    Matching,
    Review,
    Creating,
    Done,
    Failed,
}

impl Model {
    /// The import holding the dialog: an update of a playlist never does.
    fn job(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref().filter(|s| s.update.is_none())
    }

    fn step(&self) -> Step {
        match self.job().map(|j| j.phase) {
            Some(Phase::Matching) => Step::Matching,
            Some(Phase::Review) => Step::Review,
            Some(Phase::Creating) => Step::Creating,
            Some(Phase::Done | Phase::Cancelled) => Step::Done,
            Some(Phase::Failed) => Step::Failed,
            None if self.preview.is_some() => Step::Pick,
            None => Step::Source,
        }
    }

    /// A command's answer: taken unless an event about this job or a newer one came first.
    fn reply(&mut self, s: Snapshot) -> bool {
        let newer = s.gen > self.seen;
        if newer {
            self.snapshot = Some(s);
        }
        newer
    }

    /// The playlist is being brought up to date with Spotify.
    pub(super) fn updating(&self, playlist_id: &str) -> bool {
        self.asking.as_deref().is_some_and(|a| same_playlist(a, playlist_id))
            || self.snapshot.as_ref().is_some_and(|s| {
                matches!(s.phase, Phase::Matching | Phase::Creating)
                    && s.update.as_deref().is_some_and(|u| same_playlist(u, playlist_id))
            })
    }
}

/// `VLPL…` and `PL…` are one playlist.
fn same_playlist(a: &str, b: &str) -> bool {
    a.strip_prefix("VL").unwrap_or(a) == b.strip_prefix("VL").unwrap_or(b)
}

/// An `import-progress` event (`onSnapshot`): the step on screen follows it, a playlist made lands
/// in the library, and with the dialog closed, a step worth knowing about says so.
pub(super) fn on_event(name: &str, v: &serde_json::Value, cx: &mut App) {
    if name != "import-progress" {
        return;
    }
    let Ok(s) = serde_json::from_value::<Snapshot>(v.clone()) else { return };
    let m = model(cx);
    let (before, open) = m.update(cx, |m, cx| {
        m.seen = m.seen.max(s.gen);
        let before = m.snapshot.replace(s.clone());
        cx.notify();
        (before, m.open)
    });
    if before.is_some_and(|b| (b.gen, b.phase) == (s.gen, s.phase)) {
        return;
    }
    if s.update.is_some() {
        return updated(s, cx);
    }
    if s.phase == Phase::Done {
        landed(&s, cx);
    }
    if open {
        return;
    }
    match s.phase {
        Phase::Review => toast::info(cx, t("import.toast_review")),
        Phase::Done => toast::success(cx, t("import.toast_done")),
        Phase::Failed => {
            let msg = error_text(s.message.as_deref().unwrap_or_default(), cx);
            toast::error(cx, msg)
        }
        _ => {}
    }
}

/// The new playlists, into the library the sidebar and Library draw from. This machine's are read
/// back; the account's are added by hand, since YouTube's library list lags a new one.
fn landed(s: &Snapshot, cx: &mut App) {
    let st = nav::state(cx);
    let library = cx.global::<nav::Ui>().library.clone();
    if s.results.iter().any(|r| r.local) {
        let fresh: Vec<BrowseItem> = st
            .db
            .local_playlists()
            .iter()
            .map(|p| limusic_core::pages::local_playlist_card(&st, p))
            .collect();
        library.update(cx, |l, cx| {
            l.set_local(fresh);
            cx.notify();
        });
    }
    let owner = st.account_snapshot()["name"].as_str().map(str::to_owned);
    // Last first: each goes in at the top of the account's playlists, so they end in order.
    for r in s.results.iter().rev().filter(|r| !r.local) {
        library.update(cx, |l, cx| {
            if l.playlists.iter().any(|p| same_playlist(&p.id, &r.id)) {
                return;
            }
            l.add_made(BrowseItem {
                kind: "playlist",
                id: r.id.clone(),
                title: r.name.clone(),
                subtitle: owner.as_ref().map(|o| format!("{o} \u{2022} {} tracks", r.added)),
                ..super::detail::header_item()
            });
            cx.notify();
        });
    }
}

/// An update has nothing to review: it says what changed and puts itself away. One the background
/// check started speaks only when it changed something.
fn updated(s: Snapshot, cx: &mut App) {
    if !matches!(s.phase, Phase::Done | Phase::Failed | Phase::Cancelled) {
        return;
    }
    let r = s.results.first();
    let changed = r.is_some_and(|r| r.added > 0 || r.removed > 0);
    if s.phase == Phase::Failed {
        if !s.auto {
            let msg = error_text(s.message.as_deref().unwrap_or_default(), cx);
            toast::error(cx, msg);
        }
    } else if s.phase == Phase::Done && (changed || !s.auto) {
        let (added, removed) = r.map_or((0, 0), |r| (r.added, r.removed));
        let (added, removed) = (added.to_string(), removed.to_string());
        let name = r.map(|r| r.name.as_str()).unwrap_or_default();
        toast::success(
            cx,
            match (changed, s.auto) {
                (false, _) => t("import.update_none"),
                (true, true) => tf(
                    "import.auto_update_done",
                    &[("name", name), ("added", &added), ("removed", &removed)],
                ),
                (true, false) => {
                    tf("import.update_done", &[("added", &added), ("removed", &removed)])
                }
            },
        );
    }
    // Only a change is worth fetching the page again for.
    if let (true, Some(id)) = (changed, s.update.as_deref()) {
        if r.is_some_and(|r| r.local) {
            landed(&s, cx);
        }
        let page = cx.global::<nav::Ui>().nav.read(cx).page.clone();
        if matches!(&page, Page::Playlist(p) if same_playlist(p, id)) {
            nav::refresh(cx);
        }
    }
    if !s.auto {
        import::cancel(&nav::state(cx));
    }
    model(cx).update(cx, |m, cx| {
        m.snapshot = None;
        cx.notify();
    });
}

/// A rejection from the engine in the user's language when it is one of ours
/// (`import.errors.<code>`, `cooldown:<unix second>`), else as the app words a failed request.
pub(super) fn error_text(raw: &str, cx: &App) -> String {
    if let Some(until) = cooldown_until(raw) {
        return tf("import.errors.cooldown", &[("time", &clock(until, cx))]);
    }
    let key = format!("import.errors.{raw}");
    let text = t(&key);
    if text == key {
        // A dropped connection reads as one, not as the transport's error.
        toast::friendly(raw, &t("errors.unreachable"))
    } else {
        text
    }
}

fn cooldown_until(raw: &str) -> Option<i64> {
    raw.strip_prefix("cooldown:")?.parse().ok()
}

/// A unix second as a time of day, the way the app's language writes one.
fn clock(unix: i64, cx: &App) -> String {
    let lang = nav::state(cx).db.get_setting("locale");
    Dates::new(crate::i18n::current(lang.as_deref())).clock(unix)
}

/// "About 12 min left", and past an hour and a half also the time it should end.
fn time_left(eta_at: i64, cx: &App) -> Option<String> {
    let left = eta_at - now_secs();
    if left <= 0 {
        return None;
    }
    let minutes = (left + 59) / 60;
    Some(if minutes < 90 {
        tf("import.eta", &[("minutes", &minutes.to_string())])
    } else {
        tf(
            "import.eta_hours",
            &[
                ("hours", &(minutes / 60).to_string()),
                ("minutes", &(minutes % 60).to_string()),
                ("time", &clock(eta_at, cx)),
            ],
        )
    })
}

fn list_name(kind: ListKind, name: &str) -> String {
    if kind == ListKind::Liked {
        t("import.liked_songs")
    } else {
        name.to_owned()
    }
}

fn mmss(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

// --- ways in ------------------------------------------------------------------------------------

/// Show the dialog (`openImport`), reading `link` straight away when no import holds it.
pub(super) fn open(link: Option<String>, window: &mut Window, cx: &mut App) {
    let m = model(cx);
    let holding = m.read(cx).job().is_some();
    if let Some(link) = link.filter(|_| !holding) {
        m.update(cx, |m, _| m.preview = None);
        read_link(link, cx);
    }
    show(window, cx);
}

fn show(window: &mut Window, cx: &mut App) {
    let m = model(cx);
    if m.read(cx).open {
        return;
    }
    m.update(cx, |m, _| m.open = true);
    let view = cx.new(|cx| ImportDialog::new(m.clone(), window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        let wide = view.read(cx).step == Step::Review;
        let room = f32::from(super::page_size(window).width) - 32.;
        super::widgets::dialog(dialog, window, cx)
            .w(px((if wide { WIDE } else { NARROW }).min(room)))
            .child(view.clone())
    });
}

/// The window's drop: the export zip, one of its JSON files or a CSV opens the dialog on it. A
/// playlist file (M3U) is no Spotify export: it becomes a playlist on this machine at once.
pub(super) fn dropped(paths: &ExternalPaths, window: &mut Window, cx: &mut App) {
    if let Some(path) = paths.paths().iter().find(|p| super::playlists::is_playlist_file(p)) {
        if model(cx).read(cx).open {
            window.close_dialog(cx);
        }
        return super::playlists::import_file(path.clone(), cx);
    }
    let Some(path) = paths.paths().iter().find(|p| readable(p)).cloned() else { return };
    let m = model(cx);
    if m.read(cx).job().is_none() {
        m.update(cx, |m, _| m.preview = None);
        read_file(path, cx);
    }
    show(window, cx);
}

fn readable(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["zip", "json", "csv"].contains(&e.to_ascii_lowercase().as_str()))
}

/// A Spotify link from Ctrl+K or the titlebar's field (`openSpotifyLink`): a playlist goes to the
/// import, a track does what `how` says, an album or artist opens its YouTube Music page.
pub(super) fn open_link(link: String, how: How, window: &mut Window, cx: &mut App) {
    toast::info(cx, t("import.resolving"));
    let st = nav::state(cx);
    let asked = link.clone();
    let job = limusic_core::rt::spawn(async move { import::resolve(&st, &asked).await });
    let win = window.window_handle();
    cx.spawn(async move |cx| {
        let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
        let _ = cx.update(|cx| match got {
            Ok(Resolved::Playlist) => {
                let _ = win.update(cx, |_, window, cx| open(Some(link), window, cx));
            }
            Ok(Resolved::Song { song }) => {
                open_song(song.video_id.clone(), Some(*song), None, how, cx)
            }
            Ok(Resolved::Album { id }) => nav::go(Page::Album(id), cx),
            Ok(Resolved::Artist { id }) => nav::go(Page::Artist(id), cx),
            Err(e) => {
                let msg = error_text(&e, cx);
                toast::error(cx, msg)
            }
        });
    })
    .detach();
}

/// "Update from Spotify" on a playlist's page.
pub(super) fn update(playlist_id: String, cx: &mut App) {
    let m = model(cx);
    m.update(cx, |m, cx| {
        m.asking = Some(playlist_id.clone());
        cx.notify();
    });
    let st = nav::state(cx);
    let job = limusic_core::rt::spawn(async move { import::update(&st, playlist_id).await });
    cx.spawn(async move |cx| {
        let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
        let _ = cx.update(|cx| {
            m.update(cx, |m, cx| {
                m.asking = None;
                if let Ok(s) = &got {
                    m.reply(s.clone());
                }
                cx.notify();
            });
            if let Err(e) = got {
                let msg = error_text(&e, cx);
                toast::error(cx, msg);
            }
        });
    })
    .detach();
}

fn read_link(link: String, cx: &mut App) {
    let asked = link.clone();
    read(Some(link), async move { import::read_link(&asked).await }, cx);
}

fn read_file(path: PathBuf, cx: &mut App) {
    // Picked here by someone looking for the way in for a playlist file.
    if super::playlists::is_playlist_file(&path) {
        return super::playlists::import_file(path, cx);
    }
    read(
        None,
        async move {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            let bytes = limusic_core::rt::spawn_blocking(move || std::fs::read(&path))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            import::read_file(&bytes, &name.unwrap_or_default())
        },
        cx,
    );
}

fn read(
    link: Option<String>,
    job: impl std::future::Future<Output = Result<Preview, String>> + Send + 'static,
    cx: &mut App,
) {
    let m = model(cx);
    m.update(cx, |m, cx| {
        m.reading = true;
        cx.notify();
    });
    let job = limusic_core::rt::spawn(job);
    cx.spawn(async move |cx| {
        let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
        let _ = cx.update(|cx| {
            let failed = m.update(cx, |m, cx| {
                m.reading = false;
                cx.notify();
                match got {
                    Ok(p) => {
                        m.preview = Some(p);
                        m.link = link;
                        m.reads += 1;
                        None
                    }
                    Err(e) => Some(e),
                }
            });
            if let Some(e) = failed {
                let msg = error_text(&e, cx);
                toast::error(cx, msg);
            }
        });
    })
    .detach();
}

fn start(picked: Vec<usize>, cx: &mut App) {
    let m = model(cx);
    m.update(cx, |m, _| m.picked = picked.clone());
    match import::start(&nav::state(cx), picked) {
        Ok(s) => m.update(cx, |m, cx| {
            if m.reply(s) {
                cx.notify()
            }
        }),
        Err(e) => {
            let msg = error_text(&e, cx);
            toast::error(cx, msg)
        }
    }
}

/// Put a finished import away, and what was read for it (`dismissImport`).
fn dismiss(cx: &mut App) {
    import::cancel(&nav::state(cx));
    model(cx).update(cx, |m, cx| {
        m.snapshot = None;
        m.preview = None;
        cx.notify();
    });
}

// --- the sidebar's pill -------------------------------------------------------------------------

/// What an import working in the background is doing, under the sidebar's links. Its own view, so
/// the four progress events a second redraw it alone.
pub(super) struct Pill {
    model: Entity<Model>,
    _sub: Subscription,
}

impl Pill {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        let model = model(cx);
        let _sub = cx.observe(&model, |_, _, cx| cx.notify());
        Pill { model, _sub }
    }
}

impl Render for Pill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(s) = self.model.read(cx).snapshot.clone() else { return div() };
        let of =
            |done: usize, total: usize| if total > 0 { done as f32 / total as f32 } else { 0. };
        let (label, progress) = match (&s.update, s.phase) {
            (Some(_), _) if s.auto => return div(),
            (Some(_), Phase::Matching) => (t("import.pill_updating"), Some(of(s.done, s.total))),
            (Some(_), _) => (t("import.pill_updating"), None),
            (None, Phase::Matching) => {
                let pct = (of(s.done, s.total) * 100.).round().to_string();
                (tf("import.pill_matching", &[("percent", &pct)]), Some(of(s.done, s.total)))
            }
            (None, Phase::Review) => (t("import.pill_review"), None),
            (None, Phase::Creating) => (t("import.pill_creating"), Some(of(s.step[0], s.step[1]))),
            (None, Phase::Done) => (t("import.pill_done"), None),
            (None, _) => (t("import.pill_failed"), None),
        };
        // An update has no dialog, so its pill says how long, and has the only Stop.
        let note = s.update.as_ref().and_then(|_| match s.waiting_until {
            Some(until) => Some(tf("import.waiting", &[("time", &clock(until, cx))])),
            None => s.eta_at.and_then(|at| time_left(at, cx)),
        });
        let rail = super::sidebar::width(window) < 100.;
        let shown = motion::arrive(
            SharedString::from(format!("import-pill-{}", cx.entity_id())),
            s.gen,
            motion::normal(cx),
            &motion::enter(cx),
            window,
            cx,
        );
        let theme = cx.theme();
        let primary = theme.primary;
        let muted = theme.muted_foreground;
        let update = s.update.clone();
        let stop = (update.is_some() && !rail).then(|| {
            icon_button(
                "import-pill-stop",
                "Cancel01Icon",
                14.,
                t("import.stop"),
                primary,
                cx,
                |_, _, cx| import::cancel(&nav::state(cx)),
            )
            .size(px(24.))
            .mx(px(-6.))
            .flex_none()
        });
        let pill = div()
            .id("import-pill")
            .mt_2()
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .gap_1p5()
            .rounded(theme::radius_lg())
            .bg(primary.opacity(0.1))
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(primary)
            .cursor_pointer()
            .opacity(shown)
            .on_click(move |_, window, cx| match &update {
                // An update has no dialog to go back to: its pill goes to the playlist.
                Some(id) => nav::go(Page::Playlist(id.clone()), cx),
                None => show(window, cx),
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .when(rail, |d| d.justify_center())
                    .child(icon("SpotifyIcon").size(px(20.)).flex_none().text_color(primary))
                    .when(!rail, |d| d.child(div().flex_1().min_w_0().child(label.clone())))
                    .children(stop),
            )
            .children(progress.map(|p| {
                div()
                    .h_1()
                    .w_full()
                    .rounded_full()
                    .bg(primary.opacity(0.15))
                    .child(div().h_full().rounded_full().bg(primary).w(relative(p)))
            }))
            .when_some(note.clone().filter(|_| !rail), |d, note| {
                d.child(div().min_w_0().text_color(muted).child(note))
            });
        let pill = if rail {
            let label = note.map_or(label.clone(), |note| format!("{label}. {note}"));
            pill.tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
            })
        } else {
            pill
        };
        div().child(pill)
    }
}

// --- the dialog ---------------------------------------------------------------------------------

struct ImportDialog {
    model: Entity<Model>,
    step: Step,
    link: Entity<InputState>,
    name: Entity<InputState>,
    query: Entity<InputState>,
    /// Pick: which of the read lists are ticked, for read number `picked_read`.
    picked: Vec<bool>,
    picked_read: u64,
    /// Pick: the playlist an earlier import made from this link, and its name.
    before: Option<(String, String)>,
    /// Review: the tab, its rows, and what was settled on each in this sitting (kept or out).
    tab: Tier,
    rows: Vec<ReviewRow>,
    settled: HashMap<String, bool>,
    list: ListState,
    /// Review: the row whose picker is open, and what its search found.
    open_row: Option<usize>,
    found: Option<Vec<SongItem>>,
    searching: bool,
    device: bool,
    keep_updated: bool,
    /// The progress bar's glide: from, to, and where it is now.
    bar: (f32, f32, f32),
    /// Review: the dialog is too narrow for Change's label, read from the window in `render`.
    narrow: bool,
    _subs: Vec<Subscription>,
}

impl ImportDialog {
    fn new(model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let link = cx.new(|cx| {
            InputState::new(window, cx).placeholder("https://open.spotify.com/playlist/...")
        });
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(t("import.name_label")));
        let query = cx.new(|cx| InputState::new(window, cx));
        let subs = vec![
            cx.subscribe_in(&link, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } => this.submit_link(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.subscribe_in(&query, window, |this, _, ev: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.search(cx)
                }
            }),
            cx.observe_in(&model, window, |this, _, window, cx| this.sync(window, cx)),
            // However it closes (a button, Esc, a click outside), the import goes on.
            cx.on_release(|this, cx| this.model.update(cx, |m, _| m.open = false)),
        ];
        // A Spotify link copied a moment ago is most likely the one to import.
        let clip = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
        if spotify::parse_link(&clip).is_some() {
            link.update(cx, |i, cx| i.set_value(clip.trim().to_owned(), window, cx));
        }
        let focus = link.clone();
        cx.defer_in(window, move |_, window, cx| focus.update(cx, |i, cx| i.focus(window, cx)));
        // The time left and Try again's clock move on their own.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(15)).await;
            let alive = this.update(cx, |this, cx| {
                if matches!(this.step, Step::Matching | Step::Failed) {
                    cx.notify()
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
        let device =
            nav::state(cx).db.get_setting(super::playlists::WHERE_KEY).as_deref() == Some("device");
        let mut this = ImportDialog {
            model,
            step: Step::Source,
            link,
            name,
            query,
            picked: Vec::new(),
            picked_read: 0,
            before: None,
            tab: Tier::Check,
            rows: Vec::new(),
            settled: HashMap::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
            open_row: None,
            found: None,
            searching: false,
            device,
            keep_updated: false,
            bar: (0., 0., 0.),
            narrow: false,
            _subs: subs,
        };
        this.sync(window, cx);
        this
    }

    /// The model moved: set up the step it is on now when that changed.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let m = self.model.read(cx);
        let step = m.step();
        if step == Step::Pick && m.reads != self.picked_read {
            self.picked_read = m.reads;
            let lists = m.preview.as_ref().map_or(0, |p| p.lists.len());
            self.picked = vec![true; lists];
            self.before = (lists == 1).then(|| m.link.clone()).flatten().and_then(|link| {
                let id = import::imported_as(&nav::state(cx), &link)?;
                let library = cx.global::<nav::Ui>().library.read(cx);
                let item = library.playlists.iter().find(|p| same_playlist(&p.id, &id))?;
                Some((item.id.clone(), item.title.clone()))
            });
        }
        if step != self.step {
            self.step = step;
            if step == Step::Review {
                let job = self.model.read(cx).job().cloned();
                self.settled.clear();
                self.keep_updated = false;
                let first = job.as_ref().map_or(Tier::Matched, |j| {
                    if j.check > 0 {
                        Tier::Check
                    } else if j.missing > 0 {
                        Tier::Missing
                    } else {
                        Tier::Matched
                    }
                });
                let name = match job.as_ref().map(|j| j.lists.as_slice()) {
                    Some([only]) => list_name(only.kind, &only.name),
                    _ => String::new(),
                };
                self.name.update(cx, |i, cx| i.set_value(name, window, cx));
                self.load_rows(first, cx);
            }
            // The dialog's width follows the step, and its builder runs only on a window draw.
            window.refresh();
        }
        cx.notify();
    }

    fn submit_link(&mut self, cx: &mut Context<Self>) {
        let link = self.link.read(cx).value().trim().to_owned();
        if !link.is_empty() && !self.model.read(cx).reading {
            read_link(link, cx);
        }
    }

    fn choose_file(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("import.choose_file").into()),
        });
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = cx.update(|cx| read_file(path, cx));
                }
            }
        })
        .detach();
    }

    fn load_rows(&mut self, tier: Tier, cx: &mut Context<Self>) {
        self.tab = tier;
        self.rows = import::rows(tier);
        self.open_row = None;
        self.found = None;
        self.list.reset(self.rows.len());
        cx.notify();
    }

    /// The user's call on a row: a song, or `None` to leave the track out.
    fn choose(&mut self, ix: usize, song: Option<SongItem>, cx: &mut Context<Self>) {
        let Some(key) = self.rows.get(ix).map(|r| r.key.clone()) else { return };
        match import::pick(&nav::state(cx), &key, song.clone()) {
            Ok(s) => {
                self.model.update(cx, |m, cx| {
                    m.snapshot = Some(s);
                    cx.notify();
                });
                if let Some(song) = &song {
                    self.rows[ix].pick = Some(song.clone());
                }
                self.settled.insert(key, song.is_some());
                if self.open_row == Some(ix) {
                    self.open_row = None;
                }
                self.list.splice(ix..ix + 1, 1);
                cx.notify();
            }
            Err(e) => {
                let msg = error_text(&e, cx);
                toast::error(cx, msg)
            }
        }
    }

    /// Open a row's picker, or close it; one at a time.
    fn toggle_picker(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.open_row.take();
        if let Some(o) = was {
            self.list.splice(o..o + 1, 1);
        }
        if was != Some(ix) {
            self.open_row = Some(ix);
            self.found = None;
            self.searching = false;
            let q = self.rows.get(ix).map(|r| format!("{} {}", r.title, r.artists));
            self.query.update(cx, |i, cx| i.set_value(q.unwrap_or_default(), window, cx));
            self.list.splice(ix..ix + 1, 1);
            let focus = self.query.clone();
            cx.defer_in(window, move |_, window, cx| focus.update(cx, |i, cx| i.focus(window, cx)));
        }
        cx.notify();
    }

    /// The picker's search; a pasted YouTube link finds that one song or video (#441), which a
    /// song search never turns up when it is only up as a video.
    fn search(&mut self, cx: &mut Context<Self>) {
        let q = self.query.read(cx).value().trim().to_owned();
        if q.is_empty() || self.searching {
            return;
        }
        self.searching = true;
        cx.notify();
        let st = nav::state(cx);
        let job = async move {
            let client =
                st.clients.get(innertube::METADATA_CLIENT).ok_or("metadata client missing")?;
            if let Some(target) = limusic_core::ytlink::parse(&q).filter(|l| l.kind == "song") {
                let next =
                    st.it.next(client, Some(&target.id), None).await.map_err(|e| e.to_string())?;
                let song = next.items.into_iter().find(|i| i.video_id == target.id);
                return song.map(|s| vec![s]).ok_or_else(|| "not_found".to_owned());
            }
            st.it.search_songs(client, &q, false).await.map(|r| r.items).map_err(|e| e.to_string())
        };
        let asked = self.open_row;
        nav::fetch(cx, job, move |this, got: Result<Vec<SongItem>, String>, cx| {
            // The picker moved to another row meanwhile: this answer is not for it.
            if this.open_row != asked {
                return;
            }
            this.searching = false;
            match got {
                Ok(songs) => this.found = Some(songs),
                Err(e) => {
                    let msg = error_text(&e, cx);
                    toast::error(cx, msg)
                }
            }
            if let Some(ix) = this.open_row {
                this.list.splice(ix..ix + 1, 1);
            }
            cx.notify();
        });
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.model.read(cx).job().cloned() else { return };
        let mut names = HashMap::new();
        for (i, l) in job.lists.iter().enumerate() {
            if l.kind == ListKind::Liked {
                names.insert(i, t("import.liked_songs_playlist"));
            }
        }
        let typed = self.name.read(cx).value().trim().to_owned();
        if job.lists.len() == 1 && !typed.is_empty() {
            names.insert(0, typed);
        }
        let st = nav::state(cx);
        let linked = job.lists.iter().any(|l| l.linked);
        let opts = CreateOptions {
            names,
            local: !st.it.is_logged_in() || self.device,
            auto: linked && self.keep_updated,
        };
        if let Err(e) = import::create(&st, opts) {
            let msg = error_text(&e, cx);
            toast::error(cx, msg);
        }
    }

    fn set_device(&mut self, device: bool, cx: &mut Context<Self>) {
        self.device = device;
        let value = if device { "device" } else { "account" };
        nav::state(cx).db.set_setting(super::playlists::WHERE_KEY, value);
        cx.notify();
    }

    fn copy_missing(&mut self, cx: &mut Context<Self>) {
        let missing = import::rows(Tier::Missing);
        if missing.is_empty() {
            return;
        }
        // Tab-separated, so it pastes into a spreadsheet as two columns.
        let text: Vec<String> =
            missing.iter().map(|r| format!("{}\t{}", r.artists, r.title)).collect();
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.join("\n")));
        toast::success(cx, tf("import.copied", &[("count", &missing.len().to_string())]));
    }

    /// The bar's fill, gliding to each new value.
    fn glide(&mut self, to: f32, window: &mut Window, cx: &mut Context<Self>) -> f32 {
        if (to - self.bar.1).abs() > f32::EPSILON {
            self.bar = (self.bar.2, to, self.bar.2);
        }
        let id = SharedString::from(format!("import-bar-{}", cx.entity_id()));
        let p = motion::arrive(
            id,
            self.bar.1.to_bits(),
            motion::slow(cx),
            &motion::enter(cx),
            window,
            cx,
        );
        self.bar.2 = motion::lerp(self.bar.0, self.bar.1, p);
        self.bar.2
    }
}

// --- drawing ------------------------------------------------------------------------------------

/// A footer button, shadcn's default size.
fn action(id: &'static str, label: String, primary: bool, off: bool) -> Button {
    let b = button(id).label(label).h(px(36.)).px_3().flex_none().disabled(off);
    let b = if primary { b.primary() } else { b.outline() };
    b.when(off, |b| b.cursor_default())
}

fn footer(children: Vec<AnyElement>) -> Div {
    div().mt_2().flex().flex_wrap().justify_end().gap_2().children(children)
}

fn bar(fill: f32, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .h_2()
        .w_full()
        .rounded_full()
        .bg(theme.muted)
        .child(div().h_full().rounded_full().bg(theme.primary).w(relative(fill.clamp(0., 1.))))
}

fn tier_icon(tier: Tier, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (name, colour) = match tier {
        Tier::Matched => ("CheckmarkCircle02Icon", theme.primary),
        Tier::Check => ("AlertCircleIcon", theme.foreground),
        _ => ("Cancel01Icon", theme.muted_foreground),
    };
    icon(name).size(px(16.)).flex_none().text_color(colour).into_any_element()
}

fn note(icon_name: &'static str, text: String, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div()
        .flex()
        .items_start()
        .gap_2()
        .text_xs()
        .text_color(muted)
        .child(icon(icon_name).size(px(14.)).mt(px(1.)).flex_none().text_color(muted))
        .child(div().min_w_0().child(text))
}

fn small(text: String, cx: &App) -> Div {
    div().text_xs().text_color(cx.theme().muted_foreground).child(text)
}

/// A picture off the network in a rounded square, or the app's mark.
fn art(url: Option<&str>, side: f32, cx: &App) -> AnyElement {
    let r = theme::radius_md();
    match url {
        Some(url) if url.starts_with("http") => img(covers::net(thumb(url, (side * 2.) as u32)))
            .size(px(side))
            .flex_none()
            .rounded(r)
            .object_fit(gpui::ObjectFit::Cover)
            .into_any_element(),
        _ => placeholder(px(side), r, cx).into_any_element(),
    }
}

/// A YouTube Music song: its cover, title, and "artists • album • length".
fn song_line(s: &SongItem, cx: &App) -> Div {
    let sub: Vec<&str> = [Some(s.artists.as_str()), s.album.as_deref(), s.duration.as_deref()]
        .into_iter()
        .flatten()
        .filter(|p| !p.is_empty())
        .collect();
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap_2()
        .child(cover(s, 36., theme::radius_md(), 96, cx))
        .child(
            div()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(s.title.clone()),
                )
                .child(small(sub.join(" \u{2022} "), cx).truncate()),
        )
}

impl ImportDialog {
    fn title(&self, cx: &App) -> Div {
        let key = match self.step {
            Step::Matching => "import.matching_title",
            Step::Review => "import.review_title",
            Step::Creating => "import.creating_title",
            Step::Done
                if self.model.read(cx).job().is_some_and(|j| j.phase == Phase::Cancelled) =>
            {
                "import.cancelled_title"
            }
            Step::Done => "import.done_title",
            Step::Failed => "import.failed_title",
            _ => "import.title",
        };
        let primary = cx.theme().primary;
        div()
            .pr_8()
            .flex()
            .items_center()
            .gap_2()
            .child(icon("SpotifyIcon").size(px(20.)).flex_none().text_color(primary))
            .child(div().min_w_0().text_lg().font_weight(FontWeight::SEMIBOLD).child(t(key)))
            .child(super::settings::rows::badge(t("import.experimental"), cx))
    }

    fn source(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let reading = self.model.read(cx).reading;
        let empty = self.link.read(cx).value().trim().is_empty();
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let card = |icon_name: &'static str, title: &str, desc: &str| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .rounded(theme::radius_2xl())
                .border_1()
                .border_color(border)
                .p_4()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(icon(icon_name).size(px(16.)).flex_none().text_color(muted))
                        .child(div().min_w_0().child(t(title))),
                )
                .child(div().text_xs().text_color(muted).child(t(desc)))
        };
        let link = card("Link04Icon", "import.link_title", "import.link_desc").child(
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&self.link).rounded(theme::radius_4xl())),
                )
                .child(
                    action(
                        "import-continue",
                        t(if reading { "import.reading" } else { "import.continue" }),
                        true,
                        empty || reading,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.submit_link(cx))),
                ),
        );
        let data = card("FileImportIcon", "import.data_title", "import.data_desc")
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button("import-request")
                            .outline()
                            .label(t("import.request_data"))
                            .px_3()
                            .on_click(|_, _, cx| cx.open_url(SPOTIFY_PRIVACY)),
                    )
                    .child(
                        button("import-file")
                            .primary()
                            .label(t("import.choose_file"))
                            .px_3()
                            .disabled(reading)
                            .on_click(cx.listener(|this, _, _, cx| this.choose_file(cx))),
                    ),
            )
            .child(small(t("import.drop_hint"), cx));
        vec![
            div().text_sm().text_color(muted).child(t("import.desc")).into_any_element(),
            link.into_any_element(),
            data.into_any_element(),
        ]
    }

    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let m = self.model.read(cx);
        let Some(p) = m.preview.as_ref() else { return Vec::new() };
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let mut out = Vec::new();
        if let [l] = p.lists.as_slice() {
            out.push(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .rounded(theme::radius_2xl())
                    .border_1()
                    .border_color(border)
                    .p_4()
                    .child(art(l.cover.as_deref(), 80., cx))
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(list_name(l.kind, &l.name)),
                            )
                            .children(l.owner.as_ref().map(|o| {
                                small(tf("import.by", &[("owner", o)]), cx).text_sm().truncate()
                            }))
                            .child(
                                small(
                                    tf("import.songs_count", &[("count", &l.count.to_string())]),
                                    cx,
                                )
                                .text_sm(),
                            ),
                    )
                    .into_any_element(),
            );
            if l.truncated {
                out.push(note("AlertCircleIcon", t("import.truncated"), cx).into_any_element());
            }
            if let Some((id, name)) = self.before.clone() {
                let primary = theme.primary;
                out.push(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_3()
                        .rounded(theme::radius_2xl())
                        .bg(primary.opacity(0.06))
                        .border_1()
                        .border_color(primary.opacity(0.3))
                        .px_4()
                        .py_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(200.))
                                .text_sm()
                                .child(tf("import.imported_before", &[("name", &name)])),
                        )
                        .child(
                            button("import-update-instead")
                                .primary()
                                .icon(Icon::new(Hi("Refresh01Icon")))
                                .label(t("import.update_instead"))
                                .px_3()
                                .flex_none()
                                .on_click(move |_, window, cx| {
                                    update(id.clone(), cx);
                                    model(cx).update(cx, |m, cx| {
                                        m.preview = None;
                                        cx.notify();
                                    });
                                    nav::go(Page::Playlist(id.clone()), cx);
                                    window.close_dialog(cx);
                                }),
                        )
                        .into_any_element(),
                );
            }
        } else {
            let any = self.picked.iter().any(|p| *p);
            out.push(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .text_color(muted)
                    .child(
                        div().min_w_0().child(tf(
                            "import.lists_found",
                            &[("count", &p.lists.len().to_string())],
                        )),
                    )
                    .child(
                        div()
                            .id("import-all")
                            .flex_none()
                            .cursor_pointer()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t(if any { "import.select_none" } else { "import.select_all" }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.picked.iter_mut().for_each(|p| *p = !any);
                                cx.notify();
                            })),
                    )
                    .into_any_element(),
            );
            let max_h = (f32::from(super::page_size(window).height) * 0.45).max(160.);
            out.push(
                div()
                    .id("import-lists")
                    .max_h(px(max_h))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(p.lists.iter().enumerate().map(|(i, l)| {
                        let on = self.picked.get(i).copied().unwrap_or(false);
                        let this = cx.entity().downgrade();
                        let (name, count) = (list_name(l.kind, &l.name), l.count);
                        motion::hovered(("import-list", i), move |h, _, cx| {
                            let accent = cx.theme().accent;
                            let toggle = this.clone();
                            let row = div()
                                .id(("import-list-row", i))
                                .flex()
                                .items_center()
                                .gap_3()
                                .rounded(theme::radius_xl())
                                .px_2()
                                .py_2()
                                .cursor_pointer()
                                .bg(accent.opacity(h.t))
                                .on_click(move |_, _, cx| {
                                    let _ = toggle.update(cx, |this, cx| {
                                        if let Some(p) = this.picked.get_mut(i) {
                                            *p = !*p;
                                        }
                                        cx.notify();
                                    });
                                })
                                .child(Checkbox::new(("import-tick", i)).checked(on))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .truncate()
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(name.clone()),
                                        )
                                        .child(small(
                                            tf(
                                                "import.songs_count",
                                                &[("count", &count.to_string())],
                                            ),
                                            cx,
                                        )),
                                );
                            h.track(row).into_any_element()
                        })
                    }))
                    .into_any_element(),
            );
        }
        let picked: Vec<usize> =
            self.picked.iter().enumerate().filter(|(_, p)| **p).map(|(i, _)| i).collect();
        let songs: usize = picked.iter().filter_map(|&i| p.lists.get(i)).map(|l| l.count).sum();
        out.push(
            footer(vec![
                action("import-back", t("common.back"), false, false)
                    .on_click(|_, _, cx| {
                        model(cx).update(cx, |m, cx| {
                            m.preview = None;
                            cx.notify();
                        })
                    })
                    .into_any_element(),
                action(
                    "import-start",
                    tf("import.start_count", &[("count", &songs.to_string())]),
                    true,
                    picked.is_empty(),
                )
                .on_click(move |_, _, cx| start(picked.clone(), cx))
                .into_any_element(),
            ])
            .into_any_element(),
        );
        out
    }

    fn matching(
        &mut self,
        job: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let fill = self.glide(
            if job.total > 0 { job.done as f32 / job.total as f32 } else { 1. },
            window,
            cx,
        );
        // The song just found fades in at the top of the list.
        let newest = job.recent.first().map(|r| (r.title.clone(), r.artists.clone()));
        let came = motion::arrive(
            SharedString::from(format!("import-recent-{}", cx.entity_id())),
            &newest,
            motion::normal(cx),
            &motion::enter(cx),
            window,
            cx,
        );
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let count = |tier: Tier, key: &str, n: usize| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(tier_icon(tier, cx))
                .child(tf(key, &[("count", &n.to_string())]))
        };
        let recent: Vec<AnyElement> = if job.recent.is_empty() {
            vec![small(t("import.reading"), cx).px_2().py_1p5().into_any_element()]
        } else {
            job.recent
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_2()
                        .py_1p5()
                        .when(i == 0, |d| d.opacity(came))
                        .child(art(r.thumbnail.as_deref(), 32., cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().truncate().text_sm().child(r.title.clone()))
                                .child(small(r.artists.clone(), cx).truncate()),
                        )
                        .child(tier_icon(r.tier, cx))
                        .into_any_element()
                })
                .collect()
        };
        let eta = job.eta_at.and_then(|at| time_left(at, cx));
        vec![
            div()
                .flex()
                .flex_wrap()
                .items_baseline()
                .justify_between()
                .gap_2()
                .child(div().text_2xl().font_weight(FontWeight::SEMIBOLD).child(tf(
                    "import.progress",
                    &[("done", &job.done.to_string()), ("total", &job.total.to_string())],
                )))
                .child(div().min_w_0().text_xs().text_color(muted).children(eta))
                .into_any_element(),
            bar(fill, cx).into_any_element(),
            div()
                .flex()
                .flex_wrap()
                .gap_x_4()
                .gap_y_1()
                .text_xs()
                .text_color(muted)
                .child(count(Tier::Matched, "import.matched", job.matched))
                .child(count(Tier::Check, "import.to_check", job.check))
                .child(count(Tier::Missing, "import.not_found", job.missing))
                .into_any_element(),
            div()
                .flex()
                .flex_col()
                .gap_1()
                .rounded(theme::radius_2xl())
                .border_1()
                .border_color(border)
                .p_2()
                .children(recent)
                .into_any_element(),
            div()
                .when_some(job.waiting_until, |d, until| {
                    d.child(note(
                        "AlertCircleIcon",
                        tf("import.waiting", &[("time", &clock(until, cx))]),
                        cx,
                    ))
                })
                .into_any_element(),
            small(t("import.pace_hint"), cx).into_any_element(),
            small(t("import.keep_browsing_hint"), cx).into_any_element(),
            self.running_footer().into_any_element(),
        ]
    }

    /// Stop, or close the dialog and let it run.
    fn running_footer(&self) -> Div {
        footer(vec![
            action("import-stop", t("import.stop"), false, false)
                .on_click(|_, _, cx| import::cancel(&nav::state(cx)))
                .into_any_element(),
            action("import-browse", t("import.keep_browsing"), true, false)
                .on_click(|_, window, cx| window.close_dialog(cx))
                .into_any_element(),
        ])
    }

    fn review(
        &mut self,
        job: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let tabs = [
            (Tier::Check, "import.tab_check", job.check),
            (Tier::Missing, "import.tab_missing", job.missing),
            (Tier::Matched, "import.tab_matched", job.matched),
        ];
        let tab_bar = TabBar::new("import-tabs")
            .segmented()
            .self_start()
            .max_w_full()
            .selected_index(tabs.iter().position(|(t, ..)| *t == self.tab).unwrap_or(0))
            .on_click(cx.listener(move |this, ix: &usize, _, cx| this.load_rows(tabs[*ix].0, cx)))
            .children(tabs.iter().map(|(_, key, n)| {
                Tab::new().cursor_pointer().label(tf(key, &[("count", &n.to_string())]))
            }));
        // The list takes what the window leaves, so the dialog fits the 620 px minimum.
        let list_h = (f32::from(super::page_size(window).height) - 430.).clamp(150., 420.);
        let rows = if self.rows.is_empty() {
            div().p_4().child(small(t("import.nothing_here"), cx).text_sm()).into_any_element()
        } else {
            list(self.list.clone(), cx.processor(|this, ix, window, cx| this.row(ix, window, cx)))
                .size_full()
                .into_any_element()
        };
        let signed_in = nav::state(cx).it.is_logged_in();
        let linked = job.lists.iter().any(|l| l.linked);
        let mut out = vec![
            div()
                .text_sm()
                .text_color(muted)
                .child(tf(
                    "import.review_desc",
                    &[("matched", &job.matched.to_string()), ("total", &job.total.to_string())],
                ))
                .into_any_element(),
            tab_bar.into_any_element(),
            div()
                .h(px(list_h))
                .rounded(theme::radius_2xl())
                .border_1()
                .border_color(border)
                .overflow_hidden()
                .child(rows)
                .into_any_element(),
        ];
        match job.lists.len() {
            1 => out.push(Input::new(&self.name).rounded(theme::radius_4xl()).into_any_element()),
            n if n > 1 => out.push(
                small(tf("import.many_lists", &[("count", &n.to_string())]), cx).into_any_element(),
            ),
            _ => {}
        }
        if signed_in {
            out.push(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap_2()
                    .child(self.place(false, cx))
                    .child(self.place(true, cx))
                    .into_any_element(),
            );
        } else {
            out.push(note("ComputerIcon", t("import.device_only"), cx).into_any_element());
        }
        if linked {
            let on = self.keep_updated;
            let this = cx.entity().downgrade();
            out.push(
                motion::hovered("import-keep", move |h, _, cx| {
                    let theme = cx.theme();
                    let (border, accent, muted) =
                        (theme.border, theme.accent, theme.muted_foreground);
                    let row = div()
                        .id("import-keep-row")
                        .flex()
                        .items_start()
                        .gap_3()
                        .rounded(theme::radius_2xl())
                        .border_1()
                        .border_color(border)
                        .bg(accent.opacity(h.t))
                        .px_3()
                        .py_2()
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            let _ = this.update(cx, |this, cx| {
                                this.keep_updated = !this.keep_updated;
                                cx.notify();
                            });
                        })
                        .child(
                            div().mt(px(2.)).child(Checkbox::new("import-keep-tick").checked(on)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .child(div().text_sm().child(t("import.keep_updated")))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(t("import.keep_updated_desc")),
                                ),
                        );
                    h.track(row).into_any_element()
                })
                .into_any_element(),
            );
        }
        let n = job.lists.len();
        out.push(
            footer(vec![
                action("import-cancel", t("common.cancel"), false, false)
                    .on_click(|_, window, cx| {
                        dismiss(cx);
                        window.close_dialog(cx)
                    })
                    .into_any_element(),
                action(
                    "import-create",
                    if n > 1 {
                        tf("import.create_many", &[("count", &n.to_string())])
                    } else {
                        t("import.create")
                    },
                    true,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| this.create(cx)))
                .into_any_element(),
            ])
            .into_any_element(),
        );
        out
    }

    /// Where the playlists go (`RadioGroup.Item` in a bordered card), as New playlist asks it.
    fn place(&self, device: bool, cx: &mut Context<Self>) -> AnyElement {
        let on = self.device == device;
        let (icon_name, label) = if device {
            ("ComputerIcon", "dialogs.new_playlist.device")
        } else {
            ("CloudIcon", "dialogs.new_playlist.account")
        };
        let this = cx.entity().downgrade();
        motion::hovered(("import-where", device as usize), move |h, _, cx| {
            let theme = cx.theme();
            let (muted, primary) = (theme.muted_foreground, theme.primary);
            let fill = if on { primary.opacity(0.05) } else { theme.transparent };
            let card = div()
                .id(("import-where-card", device as usize))
                .min_w_0()
                .flex()
                .items_center()
                .gap_3()
                .rounded(theme::radius_2xl())
                .border_1()
                .border_color(if on { primary } else { theme.border })
                .px_3()
                .py_2()
                .bg(fill.blend(theme.accent.opacity(h.t)))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.set_device(device, cx));
                })
                .child(Radio::new(("import-where-dot", device as usize)).checked(on))
                .child(icon(icon_name).size(px(16.)).flex_none().text_color(muted))
                .child(div().min_w_0().truncate().text_sm().child(t(label)));
            h.track(card).into_any_element()
        })
        .into_any_element()
    }

    /// One review row: the Spotify track, what it became, and the calls on it; its picker under it
    /// when open.
    fn row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix) else { return div().into_any_element() };
        let mark = self.settled.get(&row.key).copied();
        let out = mark == Some(false);
        let open = self.open_row == Some(ix);
        let narrow = self.narrow;
        let theme = cx.theme();
        let (border, fg) = (theme.border, theme.foreground);
        let src_sub: Vec<String> = [
            Some(row.artists.clone()),
            row.album.clone(),
            row.duration_ms.map(|ms| mmss((ms + 500) / 1000)),
        ]
        .into_iter()
        .flatten()
        .filter(|p| !p.is_empty())
        .collect();
        // What a match to check differs in, for the eye to land on.
        let d = row.doubts;
        let mut doubts = Vec::new();
        if row.tier == Tier::Check && mark.is_none() {
            if let Some(off) = d.length_off {
                let key = if off > 0 { "import.doubt_longer" } else { "import.doubt_shorter" };
                doubts.push(tf(key, &[("time", &mmss(off.unsigned_abs()))]));
            }
            if d.other_artist {
                doubts.push(t("import.doubt_artist"));
            }
            if d.other_version {
                doubts.push(t("import.doubt_version"));
            }
        }
        let picked: AnyElement = if out {
            small(t("import.left_out"), cx).into_any_element()
        } else if let Some(p) = &row.pick {
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(song_line(p, cx))
                .when(!doubts.is_empty(), |d| {
                    d.child(div().flex().flex_wrap().gap_1().children(doubts.into_iter().map(
                        |w| {
                            div()
                                .flex_none()
                                .px(px(6.))
                                .rounded(theme::radius_4xl())
                                .bg(fg.opacity(0.08))
                                .text_size(px(11.))
                                .text_color(fg.opacity(0.85))
                                .child(w)
                        },
                    )))
                })
                .into_any_element()
        } else {
            small(t("import.not_found_row"), cx).into_any_element()
        };
        let this = cx.entity().downgrade();
        let pick = row.pick.clone();
        let mut actions = div().flex_none().flex().items_center().gap_1();
        if let Some(song) = pick.clone().filter(|_| !out) {
            actions = actions.child(icon_button(
                ("import-play", ix),
                "PlayIcon",
                16.,
                t("import.preview_play"),
                fg,
                cx,
                move |_, _, cx| {
                    let song = song.clone();
                    nav::run(cx, move |st| Box::pin(async move { st.play_song(song).await }))
                },
            ));
        }
        let change = t(if row.pick.is_some() { "import.change" } else { "import.choose" });
        let toggle = this.clone();
        let on_change = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
            let _ = toggle.update(cx, |this, cx| this.toggle_picker(ix, window, cx));
        };
        actions = actions.child(if narrow {
            icon_button(("import-change", ix), "Search01Icon", 16., change, fg, cx, on_change)
                .into_any_element()
        } else {
            button(("import-change", ix))
                .outline()
                .px_3()
                .flex_none()
                .label(change)
                .on_click(on_change)
                .into_any_element()
        });
        if row.tier == Tier::Check && mark.is_none() && pick.is_some() {
            let keep = this.clone();
            let song = pick.clone();
            actions = actions.child(icon_button(
                ("import-keep", ix),
                "Tick02Icon",
                16.,
                t("import.keep"),
                fg,
                cx,
                move |_, _, cx| {
                    let song = song.clone();
                    let _ = keep.update(cx, |this, cx| this.choose(ix, song, cx));
                },
            ));
        }
        if pick.is_some() && !out {
            let skip = this.clone();
            actions = actions.child(icon_button(
                ("import-skip", ix),
                "Cancel01Icon",
                16.,
                t("import.skip"),
                fg,
                cx,
                move |_, _, cx| {
                    let _ = skip.update(cx, |this, cx| this.choose(ix, None, cx));
                },
            ));
        }
        let main = div()
            .flex()
            .items_center()
            .gap_3()
            .min_h(px(48.))
            .child(
                div()
                    .w(relative(0.38))
                    .flex_none()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(row.title.clone()),
                    )
                    .child(small(src_sub.join(" \u{2022} "), cx).truncate()),
            )
            .child(div().flex_1().min_w_0().child(picked))
            .child(actions);
        div()
            .w_full()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(border)
            .when(out, |d| d.opacity(0.5))
            .child(main)
            .when(open, |d| d.child(self.picker(ix, cx)))
            .into_any_element()
    }

    /// The open row's choices: its search, then what it found or the row's own candidates.
    fn picker(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, bg) = (theme.muted_foreground, theme.muted.opacity(0.5));
        let choices: Vec<SongItem> = match &self.found {
            Some(found) => found.clone(),
            None => self.rows.get(ix).map(|r| r.candidates.clone()).unwrap_or_default(),
        };
        let this = cx.entity().downgrade();
        let body: Vec<AnyElement> = if choices.is_empty() {
            let key = if self.searching { "common.searching" } else { "import.no_candidates" };
            vec![small(t(key), cx).px_2().py_2().into_any_element()]
        } else {
            choices
                .into_iter()
                .enumerate()
                .map(|(n, song)| {
                    let this = this.clone();
                    motion::hovered(("import-choice", ix * 64 + n), move |h, _, cx| {
                        let accent = cx.theme().accent;
                        let line = song_line(&song, cx);
                        let song = song.clone();
                        let el = div()
                            .id(("import-choice-row", ix * 64 + n))
                            .w_full()
                            .rounded(theme::radius_lg())
                            .px_2()
                            .py_1p5()
                            .cursor_pointer()
                            .bg(accent.opacity(h.t))
                            .on_click(move |_, _, cx| {
                                let song = song.clone();
                                let _ = this.update(cx, |this, cx| this.choose(ix, Some(song), cx));
                            })
                            .child(line);
                        h.track(el).into_any_element()
                    })
                    .into_any_element()
                })
                .collect()
        };
        div()
            .mt_2()
            .p_2()
            .rounded(theme::radius_xl())
            .bg(bg)
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.query).rounded(theme::radius_4xl())),
                    )
                    .child(
                        icon_button(
                            ("import-search", ix),
                            "Search01Icon",
                            16.,
                            t("import.search_ytm"),
                            muted,
                            cx,
                            {
                                let this = this.clone();
                                move |_, _, cx| {
                                    let _ = this.update(cx, |this, cx| this.search(cx));
                                }
                            },
                        )
                        .disabled(self.searching),
                    ),
            )
            .child(small(t("import.paste_link_hint"), cx).px_1())
            .children(body)
            .into_any_element()
    }

    fn creating(
        &mut self,
        job: &Snapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let [done, total] = job.step;
        let fill = self.glide(if total > 0 { done as f32 / total as f32 } else { 0. }, window, cx);
        vec![
            small(
                tf(
                    "import.creating_progress",
                    &[("done", &done.to_string()), ("total", &total.to_string())],
                ),
                cx,
            )
            .text_sm()
            .into_any_element(),
            bar(fill, cx).into_any_element(),
            small(t("import.keep_browsing_hint"), cx).into_any_element(),
            self.running_footer().into_any_element(),
        ]
    }

    fn done(&mut self, job: &Snapshot, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let mut out = Vec::new();
        if job.phase == Phase::Cancelled {
            out.push(small(t("import.cancelled_desc"), cx).text_sm().into_any_element());
        }
        for (i, r) in job.results.iter().enumerate() {
            let mut line = tf("import.result_added", &[("count", &r.added.to_string())]);
            if r.missing > 0 {
                line.push_str(" \u{2022} ");
                line.push_str(&tf("import.result_missing", &[("count", &r.missing.to_string())]));
            }
            let id = r.id.clone();
            out.push(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .py_2()
                    .child(
                        icon(if r.local { "ComputerIcon" } else { "CloudIcon" })
                            .size(px(20.))
                            .flex_none()
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(r.name.clone()),
                            )
                            .child(small(line, cx)),
                    )
                    .child(
                        button(("import-open", i))
                            .outline()
                            .label(t("import.open"))
                            .px_3()
                            .flex_none()
                            .on_click(move |_, window, cx| {
                                nav::go(Page::Playlist(id.clone()), cx);
                                dismiss(cx);
                                window.close_dialog(cx);
                            }),
                    )
                    .into_any_element(),
            );
        }
        let mut buttons = Vec::new();
        if job.missing > 0 {
            buttons.push(
                action("import-copy", t("import.copy_missing"), false, false)
                    .icon(Icon::new(Hi("Copy01Icon")))
                    .on_click(cx.listener(|this, _, _, cx| this.copy_missing(cx)))
                    .into_any_element(),
            );
        }
        buttons.push(
            action("import-done", t("common.done"), true, false)
                .on_click(|_, window, cx| {
                    dismiss(cx);
                    window.close_dialog(cx)
                })
                .into_any_element(),
        );
        out.push(footer(buttons).into_any_element());
        out
    }

    fn failed(&mut self, job: &Snapshot, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let message = job.message.clone().unwrap_or_default();
        // Not before the cooldown is over: pressing it again and again is the traffic it stops.
        let until = cooldown_until(&message).filter(|u| *u > now_secs());
        let again = match until {
            Some(u) => tf("import.try_again_at", &[("time", &clock(u, cx))]),
            None => t("import.try_again"),
        };
        vec![
            div().text_sm().child(error_text(&message, cx)).into_any_element(),
            small(t("import.failed_hint"), cx).into_any_element(),
            footer(vec![
                action("import-close", t("common.close"), false, false)
                    .on_click(|_, window, cx| {
                        dismiss(cx);
                        window.close_dialog(cx)
                    })
                    .into_any_element(),
                action("import-again", again, true, until.is_some())
                    .on_click(|_, _, cx| {
                        let picked = model(cx).read(cx).picked.clone();
                        start(picked, cx)
                    })
                    .into_any_element(),
            ])
            .into_any_element(),
        ]
    }
}

impl Render for ImportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let job = self.model.read(cx).job().cloned();
        // Change drops its label for an icon where the dialog cannot reach its full width.
        self.narrow = f32::from(super::page_size(window).width) - 32. < WIDE;
        // Each step comes in with a fade, as the web's views swap.
        let shown = motion::arrive(
            SharedString::from(format!("import-step-{}", cx.entity_id())),
            self.step as u8,
            motion::normal(cx),
            &motion::enter(cx),
            window,
            cx,
        );
        let body = match (self.step, job.as_ref()) {
            (Step::Source, _) => self.source(cx),
            (Step::Pick, _) => self.pick(window, cx),
            (Step::Matching, Some(j)) => self.matching(j, window, cx),
            (Step::Review, Some(j)) => self.review(j, window, cx),
            (Step::Creating, Some(j)) => self.creating(j, window, cx),
            (Step::Done, Some(j)) => self.done(j, cx),
            (Step::Failed, Some(j)) => self.failed(j, cx),
            _ => Vec::new(),
        };
        let primary = cx.theme().primary;
        let takes_drop = self.step == Step::Source;
        div()
            .id("import-dialog")
            .flex()
            .flex_col()
            .gap_3()
            .rounded(theme::radius_2xl())
            .when(takes_drop, |d| {
                d.drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(primary.opacity(0.06)))
            })
            .on_drop(|paths: &ExternalPaths, window, cx| dropped(paths, window, cx))
            .child(self.title(cx))
            .child(div().flex().flex_col().gap_3().opacity(shown).children(body))
    }
}
