//! Save to playlist (`AddToPlaylist.svelte`): the playlists a song can go in, filtered as you type
//! and ticked as you go, then the duplicates step when the ticked playlists already hold some of
//! the songs. A kit dialog over the window.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, App, Context, Entity, FocusHandle, Focusable,
    FontWeight, Global, Subscription, Window,
};
use gpui_base::actions::{Cancel, Confirm};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Enter, Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _};
use innertube::{BrowseItem, SongItem};
use limusic_core::local::is_local_song;
use limusic_core::state::{is_local_playlist, AppState, ON_REPEAT_ID, PLAYLIST_INDEX_READONLY};
use limusic_core::writes::{self, LIKED_MUSIC_ID, NOT_EDITABLE};

use super::widgets::{self, cover};
use super::{cards, motion, nav, toast};
use crate::i18n::{t, tf};
use crate::theme;

pub fn open(song: &SongItem, window: &mut Window, cx: &mut App) {
    open_many(vec![song.clone()], false, window, cx);
}

/// A page's "Save to playlist" (`openAddManyToPlaylist`): the whole album or list at once.
/// `partial` says the list has more pages than the page holds, so only what loaded goes in.
pub fn open_many(songs: Vec<SongItem>, partial: bool, window: &mut Window, cx: &mut App) {
    if songs.is_empty() {
        return;
    }
    let picker = cx.new(|cx| Picker::new(songs, partial, window, cx));
    // The title names the step, so it is a view of its own over the same picker. Made here, not in
    // the dialog's builder: that one may run again when the layer is rebuilt.
    let title = cx.new(|_| Header { picker: picker.clone() });
    window.open_dialog(cx, move |dialog, window, cx| {
        super::widgets::dialog(dialog, window, cx)
            .title(title.clone())
            .w(px(420.))
            .child(picker.clone())
    });
}

/// What the add does with a song the playlist already holds: leave it to the playlist (YouTube
/// refuses it, and a playlist on this machine never takes one), or ask YouTube for a second copy.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Skip,
    Anyway,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Pick,
    Dupes,
}

struct Picker {
    songs: Vec<SongItem>,
    /// The list had pages still unfetched: only what loaded goes in.
    partial: bool,
    input: Entity<InputState>,
    /// The picker's own focus, for when the field is not there to hold it.
    focus: FocusHandle,
    /// Whether the field is drawn at all, from the playlists on offer as it opened.
    filterable: bool,
    /// What the filter lets through, as last drawn.
    shown: Vec<BrowseItem>,
    /// The playlists ticked, in the order they were.
    chosen: Vec<String>,
    step: Step,
    /// How many of `songs` each playlist already holds, from the index the Tauri app crawls.
    holds: HashMap<String, usize>,
    /// The ticked playlists holding some of `songs`, as the duplicates step opened.
    dupes: Vec<(BrowseItem, usize)>,
    _sub: Subscription,
}

impl Picker {
    fn new(
        songs: Vec<SongItem>,
        partial: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("library.search_playlists")));
        let _sub = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
        let focus = cx.focus_handle();
        let holds = held_by(&songs, cx);
        let mut picker = Picker {
            songs,
            partial,
            input,
            focus,
            filterable: false,
            shown: Vec::new(),
            chosen: Vec::new(),
            step: Step::Pick,
            holds,
            dupes: Vec::new(),
            _sub,
        };
        picker.filterable = picker.targets(cx).len() > 1;
        // The field is only drawn with more than one playlist to choose between, and the dialog
        // takes the window's focus as it opens: focus the field, or with no field the picker's own
        // root, once it has, so typing lands in the field and Enter in the picker.
        cx.defer_in(window, |this, window, cx| this.focus_entry(window, cx));
        picker
    }

    fn targets(&self, cx: &App) -> Vec<BrowseItem> {
        targets(&self.songs, cx)
    }

    /// The ticked playlists, in the library's order (`chosen` in `AddToPlaylist.svelte`).
    fn chosen_targets(&self, cx: &App) -> Vec<BrowseItem> {
        self.targets(cx).into_iter().filter(|p| self.chosen.contains(&p.id)).collect()
    }

    /// The field while the first step can filter, the picker's own root otherwise: a step that
    /// draws no field and holds no focus answers Enter as the dialog's `Confirm`, and closes.
    fn focus_entry(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step == Step::Pick && self.filterable {
            self.input.update(cx, |i, cx| i.focus(window, cx));
        } else {
            self.focus.focus(window, cx);
        }
    }

    /// Whether a key pressed here belongs to the picker rather than to a control inside it: the
    /// field, the picker's own root, or nothing at all. A focused Add button keeps its own Enter,
    /// as a button does on the web.
    fn owns_focus(&self, window: &Window, cx: &App) -> bool {
        match window.focused(cx) {
            None => true,
            Some(focused) => {
                focused == self.focus || focused == self.input.read(cx).focus_handle(cx)
            }
        }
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

    /// The web's Enter: the field ticks the first playlist it shows, and the duplicates step takes
    /// what its "Skip duplicates" would (`onkeydown` and `skipBtn` in `AddToPlaylist.svelte`).
    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.step {
            Step::Dupes => self.commit(Mode::Skip, window, cx),
            Step::Pick => {
                if let Some(first) = self.shown.first().map(|p| p.id.clone()) {
                    self.toggle(&first, cx);
                }
            }
        }
    }

    /// The Add button: straight in when nothing ticked holds one of these songs, else the
    /// duplicates step first (`confirm`).
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chosen.is_empty() {
            return;
        }
        self.dupes = self
            .chosen_targets(cx)
            .into_iter()
            .filter_map(|p| self.holds.get(&p.id).filter(|n| **n > 0).map(|n| (p, *n)))
            .collect();
        if self.dupes.is_empty() {
            self.commit(Mode::Skip, window, cx);
        } else {
            self.step = Step::Dupes;
            self.focus_entry(window, cx);
            cx.notify();
        }
    }

    /// Back to the playlists, the ticks where they were: what Escape does on the duplicates step
    /// (`svelte:window`), and what its back button does.
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.step = Step::Pick;
        self.focus_entry(window, cx);
        cx.notify();
    }

    /// The one add both steps take, and the only place the dialog closes.
    fn commit(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let targets = self.chosen_targets(cx);
        if targets.is_empty() {
            return;
        }
        window.close_dialog(cx);
        add(self.songs.clone(), targets, mode, self.partial, cx);
    }
}

impl Picker {
    /// Row `i` of what the filter shows: the tick, the cover, the name, the count. Its wash fades
    /// in place: the picker is a small view of its own, above the page.
    fn row(&self, i: usize, p: BrowseItem, me: Entity<Self>) -> AnyElement {
        let ticked = self.chosen.contains(&p.id);
        motion::hovered(("pick", i), move |h, _, cx| {
            let theme = cx.theme();
            let (muted, wash) = (theme.muted_foreground, theme.accent);
            let row = div()
                .id(("pick", i))
                .w_full()
                .h(px(ROW))
                .p_2()
                .flex()
                .items_center()
                .gap_3()
                .rounded(theme::radius_lg())
                .cursor_pointer()
                .when(h.t > 0., |d| d.bg(wash.opacity(h.t)))
                .child(tick(ticked, cx))
                .child(cover(&cards::as_song(&p), 40., theme::radius_md(), 96, cx))
                .child(name_over_subtitle(&p, muted))
                .on_click(move |_, _, cx| {
                    let id = p.id.clone();
                    me.update(cx, |this, cx| this.toggle(&id, cx));
                });
            h.track(row).into_any_element()
        })
        .into_any_element()
    }

    /// The playlists step: the field, the rows, and the Add button with its count (`step === 'pick'`).
    fn pick(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let filterable = self.filterable;
        let filter = self.input.read(cx).value().trim().to_lowercase();
        let mut targets = self.targets(cx);
        targets.retain(|p| p.title.to_lowercase().contains(&filter));
        self.shown = targets;
        let n = self.shown.len();
        let loading = cx.global::<nav::Ui>().library.read(cx).loading;
        let me = cx.entity();
        let local_song = self.songs.iter().any(|s| is_local_song(&s.video_id));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.new_row())
            .when(local_song, |d| {
                d.child(
                    div()
                        .px_2()
                        .text_xs()
                        .text_color(muted)
                        .child(t("dialogs.new_playlist.local_files")),
                )
            })
            .when(filterable, |d| d.child(Input::new(&self.input)))
            .child(if n == 0 {
                let note = t(if loading { "common.loading" } else { "common.no_matches" });
                div().py_6().text_sm().text_color(muted).child(note).into_any_element()
            } else {
                // Only the rows on screen are built: a library of hundreds of playlists hovers as
                // cheaply as one of ten.
                let rows = me.clone();
                uniform_list(
                    "picks",
                    n,
                    cx.processor(move |this, range: Range<usize>, _, _| {
                        range
                            .map(|i| this.row(i, this.shown[i].clone(), rows.clone()))
                            .collect::<Vec<_>>()
                    }),
                )
                .h(px((n as f32 * ROW).min(360.)))
                .into_any_element()
            })
            .child(div().mt_3().pt_2().child(add_button(self.chosen.len(), me, cx)))
            .into_any_element()
    }

    /// The duplicates step: the ticked playlists that hold some of these songs, and the two ways on,
    /// each with how many songs it adds (`{:else}` of `step === 'pick'`).
    fn dupes(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let total = self.songs.len();
        let chosen = self.chosen.len();
        let dupe_total: usize = self.dupes.iter().map(|(_, n)| *n).sum();
        let local_dupes: usize =
            self.dupes.iter().filter(|(p, _)| is_local_playlist(&p.id)).map(|(_, n)| *n).sum();
        let skip_adds = chosen * total - dupe_total;
        let anyway_adds = chosen * total - local_dupes;
        let me = cx.entity();
        let rows = self.dupes.clone();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div().id("dupes-list").flex_col().max_h(px(360.)).overflow_y_scroll().children(
                    rows.iter().enumerate().map(|(i, (p, n))| dupe_row(i, p, *n, total, cx)),
                ),
            )
            .child(div().flex().flex_col().gap_2().child(dupes_action(
                "dupes-skip",
                true,
                "SquareArrowRightDoubleIcon",
                t("add_playlist.dupes_skip"),
                t(if skip_adds > 0 { "add_playlist.skip_hint" } else { "add_playlist.skip_none" }),
                skip_adds,
                me.clone(),
                Mode::Skip,
                cx,
            )))
            .when(anyway_adds > skip_adds, |d| {
                d.child(dupes_action(
                    "dupes-anyway",
                    false,
                    "Copy01Icon",
                    t("add_playlist.dupes_add"),
                    t(if local_dupes > 0 {
                        "add_playlist.anyway_hint_local"
                    } else {
                        "add_playlist.anyway_hint"
                    }),
                    anyway_adds,
                    me.clone(),
                    Mode::Anyway,
                    cx,
                ))
            })
            .into_any_element()
    }
}

impl Picker {
    /// "New playlist" over the list (`createNew`): this dialog gives way to that one, which adds
    /// the songs once the playlist exists.
    fn new_row(&self) -> AnyElement {
        let (songs, partial) = (self.songs.clone(), self.partial);
        motion::hovered("pick-new", move |h, _, cx| {
            let theme = cx.theme();
            let primary = theme.primary;
            let songs = songs.clone();
            let row = div()
                .id("pick-new")
                .w_full()
                .p_2()
                .flex()
                .items_center()
                .gap_3()
                .rounded(theme::radius_lg())
                .cursor_pointer()
                .when(h.t > 0., |d| d.bg(theme.accent.opacity(h.t)))
                .child(
                    div()
                        .size_10()
                        .flex_none()
                        .rounded(theme::radius_md())
                        .bg(primary.opacity(0.1))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(super::widgets::icon("Add01Icon").size_5().text_color(primary)),
                )
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(t("nav.new_playlist")))
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    super::playlists::open_new(songs.clone(), partial, window, cx);
                });
            h.track(row).into_any_element()
        })
        .into_any_element()
    }
}

/// A row's height; the list shows up to six and a half before it scrolls.
const ROW: f32 = 56.;

/// The web's 16px box: the primary with a tick once it is in, a plain outline before that.
pub(super) fn tick(on: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let border = if on { theme.primary } else { theme.border };
    div()
        .flex_none()
        .size(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::radius_md())
        .border_1()
        .border_color(border)
        .when(on, |d| d.bg(theme.primary))
        .when(on, |d| {
            d.child(widgets::icon("Tick02Icon").size(px(12.)).text_color(theme.primary_foreground))
        })
        .into_any_element()
}

/// A playlist's name over its subtitle, with the computer mark on one kept on this machine.
pub(super) fn name_over_subtitle(p: &BrowseItem, muted: gpui::Hsla) -> AnyElement {
    let Some(sub) = p.subtitle.clone() else {
        return div().flex_1().min_w_0().flex().flex_col().child(name(p)).into_any_element();
    };
    let sub = div()
        .min_w_0()
        .flex()
        .items_center()
        .gap_1()
        .when(is_local_playlist(&p.id), |d| {
            d.child(widgets::icon("ComputerIcon").size(px(12.)).flex_none().text_color(muted))
        })
        .child(div().min_w_0().truncate().child(sub));
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(name(p))
        .child(div().text_xs().text_color(muted).child(sub))
        .into_any_element()
}

fn name(p: &BrowseItem) -> AnyElement {
    div()
        .min_w_0()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .truncate()
        .child(p.title.clone())
        .into_any_element()
}

/// The Add button: the step's label and, once something is ticked, how many playlists it adds to.
fn add_button(chosen: usize, me: Entity<Picker>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let label = t(if chosen == 1 { "add_playlist.confirm_one" } else { "add_playlist.confirm" });
    let button = widgets::button("pick-add")
        .primary()
        .w_full()
        .h(px(36.))
        .px_3()
        .disabled(chosen == 0)
        .when(chosen == 0, |b| b.cursor_default())
        .when(chosen > 0, |b| {
            b.on_click(move |_, window, cx| {
                me.update(cx, |this, cx| this.confirm(window, cx));
            })
        })
        .label(label);
    if chosen == 0 {
        return button.into_any_element();
    }
    button
        .child(
            div()
                .flex_none()
                .h(px(20.))
                .min_w(px(20.))
                .px_1p5()
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::radius_4xl())
                .bg(theme.primary_foreground)
                .text_color(theme.primary)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(chosen.to_string()),
        )
        .into_any_element()
}

/// One playlist the batch is partly already in, and how much of it (`dupes` in the web).
fn dupe_row(i: usize, p: &BrowseItem, n: usize, total: usize, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let sub = if total == 1 {
        t("add_playlist.dupes_there")
    } else {
        tf("add_playlist.dupes_of", &[("count", &n.to_string()), ("total", &total.to_string())])
    };
    div()
        .id(("dupe", i))
        .w_full()
        .h(px(ROW))
        .p_2()
        .flex()
        .items_center()
        .gap_3()
        .child(cover(&cards::as_song(p), 40., theme::radius_md(), 96, cx))
        .child(
            div().flex_1().min_w_0().flex().flex_col().child(name(p)).child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(muted)
                    .when(is_local_playlist(&p.id), |d| {
                        d.child(
                            widgets::icon("ComputerIcon")
                                .size(px(12.))
                                .flex_none()
                                .text_color(muted),
                        )
                    })
                    .child(div().min_w_0().truncate().child(sub)),
            ),
        )
        .when(total > 1, |d| {
            // How much of the batch this playlist already has.
            d.child(
                div().flex_none().h(px(6.)).w(px(48.)).rounded_full().bg(theme.muted).child(
                    div()
                        .h_full()
                        .w(px(48. * n as f32 / total as f32))
                        .rounded_full()
                        .bg(theme.primary),
                ),
            )
        })
        .into_any_element()
}

/// One of the two ways on from the duplicates step: the filled primary "Skip duplicates" or the
/// outlined "Add anyway", each with its icon, its hint and how many songs it adds.
fn dupes_action(
    id: &'static str,
    filled: bool,
    icon: &'static str,
    title: String,
    hint: String,
    adds: usize,
    me: Entity<Picker>,
    mode: Mode,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (ink, fill, icon_fill, hover) = if filled {
        let ink = theme.primary_foreground;
        (ink, theme.primary, ink.opacity(0.15), theme.primary.opacity(0.85))
    } else {
        (theme.foreground, theme.transparent, theme.muted, theme.muted)
    };
    let border = if filled { theme.transparent } else { theme.border };
    motion::hovered(id, move |h, _, _| {
        let row = div()
            .id(id)
            .w_full()
            .p_3()
            .flex()
            .items_center()
            .gap_3()
            .rounded(theme::radius_xl())
            .border_1()
            .border_color(border)
            .bg(fill)
            .text_color(ink)
            .cursor_pointer()
            .when(h.t > 0., |d| d.bg(hover.opacity(h.t)))
            .child(
                div()
                    .flex_none()
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::radius_lg())
                    .bg(icon_fill)
                    .child(widgets::icon(icon).size(px(16.)).text_color(ink)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div().text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(title),
                    )
                    .child(div().text_xs().opacity(0.8).truncate().child(hint)),
            )
            .when(adds > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .font_family(theme::heading())
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tf("add_playlist.adds", &[("count", &adds.to_string())])),
                )
            })
            .on_click(move |_, window, cx| {
                me.update(cx, |this, cx| this.commit(mode, window, cx));
            });
        h.track(row).into_any_element()
    })
    .into_any_element()
}

/// The dialog's title row: which step it is on, the back button the duplicates step grows, and the
/// songs being saved under the title.
struct Header {
    picker: Entity<Picker>,
}

impl Render for Header {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (step, title, songs) = {
            let p = self.picker.read(cx);
            let dupes = p.step == Step::Dupes;
            let title =
                t(if dupes { "add_playlist.dupes_title" } else { "player.add_to_playlist" });
            let songs = dupes.then(|| {
                if p.songs.len() == 1 {
                    p.songs[0].title.clone()
                } else {
                    tf("library.songs_count", &[("count", &p.songs.len().to_string())])
                }
            });
            (p.step, title, songs)
        };
        let mut row = div().w_full().flex().items_center().gap_2().min_w_0();
        if step == Step::Dupes {
            let me = self.picker.clone();
            row = row.child(widgets::icon_button(
                "pick-back",
                "ArrowLeft01Icon",
                16.,
                t("common.back"),
                muted,
                cx,
                move |_, window, cx| {
                    me.update(cx, |this, cx| this.back(window, cx));
                },
            ));
        }
        row.child(
            div()
                .flex_1()
                .min_w_0()
                .pr(px(28.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .min_w_0()
                        .font_family(theme::heading())
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(title),
                )
                .when_some(songs, |d, songs| {
                    d.child(div().min_w_0().text_xs().text_color(muted).truncate().child(songs))
                }),
        )
    }
}

impl Render for Picker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.step {
            Step::Pick => self.pick(cx),
            Step::Dupes => self.dupes(cx),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .track_focus(&self.focus)
            // Ahead of the field's own bindings: Enter ticks the first playlist the filter shows,
            // or takes the duplicates step's skip, as the web picker's `onkeydown` and its focused
            // skip button do (`AddToPlaylist.svelte`). A focused Add button keeps its Enter, and
            // with no field the picker holds the focus, where Enter is also the dialog's `Confirm`:
            // taken here too, so it neither closes the dialog nor loses the tick.
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                if this.owns_focus(window, cx) {
                    cx.stop_propagation();
                    this.enter(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Confirm, window, cx| {
                if this.owns_focus(window, cx) {
                    cx.stop_propagation();
                    this.enter(window, cx);
                }
            }))
            // Escape on the duplicates step is the web's Back, not the dialog's close.
            .capture_action(cx.listener(|this, _: &Cancel, window, cx| {
                if this.step == Step::Dupes {
                    cx.stop_propagation();
                    this.back(window, cx);
                }
            }))
            .child(body)
    }
}

/// How many of `songs` each of the account's playlists already holds, from the index the Tauri app
/// crawls (`savedIn.map`). A playlist it never walked has no rows here, so nothing is claimed to be
/// in it: the add goes ahead and YouTube refuses the duplicates itself, as the web's stale index
/// does.
fn held_by(songs: &[SongItem], cx: &App) -> HashMap<String, usize> {
    let index = nav::state(cx).db.playlist_memberships();
    let mut holds: HashMap<String, usize> = HashMap::new();
    for song in songs {
        for id in index.get(&song.video_id).into_iter().flatten() {
            *holds.entry(id.clone()).or_insert(0) += 1;
        }
    }
    holds
}

/// The library's playlists `songs` can go in: not On Repeat (built from plays), not Liked Music
/// (likes, not edits), not a playlist saved from someone else (only its owner adds; one saved on
/// this machine is always someone else's), and for a batch holding a file on this machine, only
/// playlists on this machine. The track menu's playlist rows offer the same.
pub(super) fn targets(songs: &[SongItem], cx: &App) -> Vec<BrowseItem> {
    let state = nav::state(cx);
    let read_only: Vec<String> = state
        .db
        .get_setting(PLAYLIST_INDEX_READONLY)
        .and_then(|ids| serde_json::from_str(&ids).ok())
        .unwrap_or_default();
    let local_song = songs.iter().any(|s| is_local_song(&s.video_id));
    let lib = cx.global::<nav::Ui>().library.read(cx);
    lib.playlists
        .iter()
        .filter(|p| p.id != ON_REPEAT_ID && p.id != LIKED_MUSIC_ID && !read_only.contains(&p.id))
        .filter(|p| !lib.saved.iter().any(|s| s.id == p.id))
        .filter(|p| !local_song || is_local_playlist(&p.id))
        .cloned()
        .collect()
}

/// The playlist songs last went into, for the track menu's one-click "Add to" row.
pub(super) const LAST_PLAYLIST: &str = "native_last_playlist";

/// What one batch of adds came to, for the toast and the counts (`addSongsToPlaylists`).
struct Outcome {
    /// The one playlist asked for, when the batch is one (`toasts.already_in`).
    name: String,
    /// The playlists that took something, in the order they were added to: id, name, songs.
    added: Vec<(String, String, usize)>,
    /// Songs a playlist already held, over every playlist in the batch.
    dupes: usize,
    /// Playlists finished before the batch stopped, and how many it was asked for.
    done: usize,
    total: usize,
    /// Why the batch stopped, already worded.
    error: Option<String>,
}

/// The songs last sent to a playlist, whichever dialog, menu or drop sent them, as [`sent_id`]: the
/// selection they came from is done with.
pub(super) struct Sent(pub u64);

impl Global for Sent {}

pub(super) fn sent_id(songs: &[SongItem]) -> u64 {
    motion::hash(songs.iter().map(|s| s.video_id.as_str()).collect::<Vec<_>>())
}

/// Add them and say what happened (`addSongsToPlaylists`): every ticked playlist, one after the
/// other, and one toast for the batch. What went in moves the playlist's count where the sidebar
/// and the cards read it.
pub(super) fn add(
    songs: Vec<SongItem>,
    targets: Vec<BrowseItem>,
    mode: Mode,
    partial: bool,
    cx: &mut App,
) {
    if let Some(last) = targets.last() {
        nav::state(cx).db.set_setting(LAST_PLAYLIST, &last.id);
    }
    cx.set_global(Sent(sent_id(&songs)));
    let total = targets.len();
    let count = songs.len();
    let name = if total == 1 { targets[0].title.clone() } else { String::new() };
    let st = nav::state(cx);
    let job = limusic_core::rt::spawn(async move {
        let mut out = Outcome { name, added: Vec::new(), dupes: 0, done: 0, total, error: None };
        // A batch belongs to the account it started under: a switch stops it where it is.
        let who = st.account_snapshot();
        for target in targets {
            match add_one(&st, &songs, &target, mode, &who).await {
                Ok((added, dupes)) => {
                    out.dupes += dupes;
                    if added > 0 {
                        out.added.push((target.id.clone(), target.title.clone(), added));
                    }
                    out.done += 1;
                }
                Err((added, e)) => {
                    if added > 0 {
                        out.added.push((target.id.clone(), target.title.clone(), added));
                    }
                    out.error = Some(e);
                    break;
                }
            }
        }
        out
    });
    cx.spawn(async move |cx| {
        let out = match job.await {
            Ok(out) => out,
            Err(e) => Outcome {
                name: String::new(),
                added: Vec::new(),
                dupes: 0,
                done: 0,
                total,
                error: Some(e.to_string()),
            },
        };
        let _ = cx.update(|cx| finish(cx, out, count, partial));
    })
    .detach();
}

/// One playlist: a playlist on this machine takes the lot in one write, a YouTube one a request per
/// song. Answers how many went in and how many it already held; a failure carries how many went in
/// before it, so the counts still move for those.
async fn add_one(
    st: &Arc<AppState>,
    songs: &[SongItem],
    target: &BrowseItem,
    mode: Mode,
    who: &serde_json::Value,
) -> Result<(usize, usize), (usize, String)> {
    if is_local_playlist(&target.id) {
        let went =
            writes::add_to_local_playlist(st, &target.id, songs.to_vec()).map_err(|e| (0, e))?;
        let added = went.iter().filter(|went| **went).count();
        return Ok((added, songs.len() - added));
    }
    let mut added = 0usize;
    for song in songs {
        if st.account_snapshot() != *who {
            return Err((added, t("selection.account_changed")));
        }
        let went = writes::add_to_playlist(st, &target.id, &song.video_id, mode == Mode::Anyway)
            .await
            .map_err(|e| (added, why(e, &target.title)))?;
        added += usize::from(went);
    }
    Ok((added, songs.len() - added))
}

/// What a refused add says.
pub(super) fn why(e: String, playlist: &str) -> String {
    if e == NOT_EDITABLE {
        tf("toasts.playlist_not_editable", &[("playlist", playlist)])
    } else {
        e
    }
}

fn finish(cx: &mut App, out: Outcome, songs: usize, partial: bool) {
    // A song a playlist already held is in it too: the mark shows either way.
    super::rating::reindex(cx);
    let took = out.added.iter().any(|(_, _, n)| *n > 0);
    if took {
        let st = nav::state(cx);
        let library = cx.global::<nav::Ui>().library.clone();
        library.update(cx, |l, cx| {
            for (id, _, n) in &out.added {
                for _ in 0..*n {
                    l.bump_track_count(&st, id, 1);
                }
            }
            cx.notify();
        });
        let ids: Vec<&str> = out.added.iter().map(|(id, ..)| id.as_str()).collect();
        nav::songs_added(&ids, cx);
    }
    if let Some(error) = out.error {
        // One playlist and nothing in it: "0 of 1 playlists" says no more than the reason does.
        if out.total == 1 && !took {
            toast::error(cx, error);
            return;
        }
        toast::error(
            cx,
            tf(
                "selection.playlists_partial",
                &[
                    ("done", &out.done.to_string()),
                    ("total", &out.total.to_string()),
                    ("error", &error),
                ],
            ),
        );
        return;
    }
    let touched = out.added.len();
    let msg = if touched == 0 {
        if out.total == 1 {
            tf("toasts.already_in", &[("playlist", &out.name)])
        } else {
            t("toasts.already_in_selected")
        }
    } else if touched == 1 {
        let (_, name, n) = &out.added[0];
        let count = n.to_string();
        if out.dupes > 0 {
            tf(
                "toasts.added_to_playlist_dupes",
                &[("count", &count), ("playlist", name), ("dupes", &out.dupes.to_string())],
            )
        } else if *n > 1 {
            tf("toasts.added_songs", &[("count", &count), ("playlist", name)])
        } else {
            tf("toasts.added_one", &[("playlist", name)])
        }
    } else {
        let count = touched.to_string();
        if out.dupes > 0 {
            tf(
                "toasts.added_to_playlists_dupes",
                &[("count", &count), ("dupes", &out.dupes.to_string())],
            )
        } else {
            tf("toasts.added_to_playlists", &[("count", &count)])
        }
    };
    toast::success(cx, msg);
    if partial && took && songs > 0 {
        toast::info(cx, t("toasts.partial_playlist_added"));
    }
}
