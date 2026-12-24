//! The playing track's comments, the now-playing view's third tab (`CommentsView.svelte`,
//! `CommentRow.svelte`, `CommentComposer.svelte` and the store in `comments.svelte.ts`). The
//! requests and the session that remembers who each token belongs to are core's
//! (`limusic_core::comments`); this holds what the tab shows and does with them.
//!
//! Only fetched while the tab is drawn: `render` follows the playing track, as the web's mounted
//! effect does, and a draft or a send keeps it on the track it was written for (`held`). A comment
//! is someone else's text: it is drawn as text, and only a timecode in it ("1:23") takes a click.
//! No motion on the rows: they stream under a resting pointer while the list scrolls.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    div, img, list, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, HighlightStyle,
    InteractiveText, ListAlignment, ListState, SharedString, StyledText, Subscription, Window,
};
use gpui_base::SelectableText;
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Enter, Escape, InputEvent, Textarea, TextareaState};
use gpui_component::scroll::Scrollbar;
use gpui_component::skeleton::Skeleton;
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _};
use innertube::{
    models::comments::CommentsHeader, Comment, CommentAction, CommentSortKey, CommentThread,
    CommentWrite, CommentsPage, CommentsState, VoteState,
};
use limusic_core::comments::CommentsError;
use limusic_core::state::AppState;

use super::widgets::{button, copyable, ghost, icon, icon_button, selectable, thumb};
use super::{account, covers, engine, nav, toast};
use crate::i18n::{t, tf};
use crate::model::{clock_secs, Playback, Queue};
use crate::theme;

/// A comment this long is cut to a few lines with a Show more. By length, as the web does.
const LONG: usize = 280;
const CLAMP: usize = 5;

/// A thread, and what the tab is doing with its replies.
struct ThreadView {
    comment: Comment,
    /// Replies loaded so far, nested levels already flattened by the engine.
    replies: Vec<Comment>,
    /// The next page of replies; none when there is nothing (more) to fetch.
    replies_token: Option<String>,
    open: bool,
    loading: bool,
    error: bool,
}

impl ThreadView {
    fn of(t: CommentThread) -> Self {
        ThreadView {
            comment: t.comment,
            replies: t.replies,
            replies_token: t.replies_token,
            open: false,
            loading: false,
            error: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Status {
    Idle,
    Loading,
    Ready,
    /// A request failed: Retry.
    Error,
    /// The session changed under the comments (another account, signed out): Reload.
    Reload,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum DraftKind {
    Reply,
    Edit,
}

/// What the list draws, one entry per row. Equal rows keep the height the list measured, so a
/// field that changes a row's height is part of it (`relayout` splices what differs).
#[derive(Clone, PartialEq, Debug)]
enum Row {
    Composer {
        open: bool,
    },
    Skeleton(u8),
    Message(Status, Option<CommentsState>),
    Comment {
        t: usize,
        r: Option<usize>,
        shape: Shape,
    },
    Toggle {
        t: usize,
    },
    RepliesLoading {
        t: usize,
    },
    RepliesRetry {
        t: usize,
    },
    RepliesMore {
        t: usize,
    },
    LoadMore,
    /// The end of the list: where Svelte's sentinel sits. Its own row so the list always reaches
    /// one past the last comment, and the scroll handler sees it come into view.
    End,
}

/// What changes a comment row's height.
#[derive(Clone, PartialEq, Debug)]
struct Shape {
    id: String,
    expanded: bool,
    draft: Option<DraftKind>,
    text: usize,
}

pub struct CommentsView {
    state: Arc<AppState>,
    playback: Entity<Playback>,
    queue: Entity<Queue>,
    /// The track the comments on screen belong to, and its title.
    video_id: Option<String>,
    title: String,
    /// Held on `video_id` while another track plays, because a composer has something in it.
    held: bool,
    status: Status,
    page_state: CommentsState,
    header: Option<CommentsHeader>,
    threads: Vec<ThreadView>,
    continuation: Option<String>,
    loading_more: bool,
    more_error: bool,
    /// `account.epoch` the comments were loaded under.
    epoch: u32,
    /// Comments with a vote on its way, and those hidden since their delete was confirmed.
    acting: HashSet<String>,
    hidden: HashSet<String>,
    expanded: HashSet<String>,
    /// The inline composer under or in place of one comment.
    draft_target: Option<(DraftKind, String)>,
    draft_pending: bool,
    create_pending: bool,
    create_focused: bool,
    create: Entity<TextareaState>,
    draft: Entity<TextareaState>,
    /// Bumped on every (re)load and sort switch: an answer from an older one is dropped.
    gen: u64,
    /// Bumped only by a (re)load of the track: what a write was started under.
    session: u64,
    rows: Vec<Row>,
    list: ListState,
    _subs: Vec<Subscription>,
}

impl CommentsView {
    pub fn new(
        state: Arc<AppState>,
        playback: Entity<Playback>,
        queue: Entity<Queue>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let create = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(t("comments.add_placeholder"))
                .auto_grow(1, 8)
        });
        let draft = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 8));
        let list = ListState::new(0, ListAlignment::Top, px(600.));
        let this = cx.entity().downgrade();
        // Deferred: the list holds its state while it calls this, and `load_more` splices it.
        list.set_scroll_handler(move |ev, _, cx| {
            if ev.visible_range.end + 3 >= ev.count {
                let this = this.clone();
                cx.defer(move |cx| {
                    let _ = this.update(cx, |this, cx| this.load_more(cx));
                });
            }
        });
        // Redraw on what the tab follows: the track, its length (timecodes past it stay text) and
        // the account. Never on the position ticks (D27).
        let mut seen = playback.read(cx).now.as_ref().map(|s| (s.video_id.clone(), 0.));
        let _subs = vec![
            cx.observe(&playback, move |_, pb, cx| {
                let p = pb.read(cx);
                let now = p.now.as_ref().map(|s| (s.video_id.clone(), p.duration));
                if now != seen {
                    seen = now;
                    cx.notify();
                }
            }),
            cx.observe(&account::entity(cx), |this, acc, cx| {
                if acc.read(cx).epoch != this.epoch {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&create, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Focus => this.set_create_focus(true, window, cx),
                InputEvent::Blur => this.set_create_focus(false, window, cx),
                // The box grows as it fills, and a held tab follows the track again once emptied.
                InputEvent::Change => this.relayout(cx),
                _ => {}
            }),
            cx.subscribe(&draft, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.relayout(cx);
                }
            }),
        ];
        CommentsView {
            state,
            playback,
            queue,
            video_id: None,
            title: String::new(),
            held: false,
            status: Status::Idle,
            page_state: CommentsState::Ok,
            header: None,
            threads: Vec::new(),
            continuation: None,
            loading_more: false,
            more_error: false,
            epoch: 0,
            acting: HashSet::new(),
            hidden: HashSet::new(),
            expanded: HashSet::new(),
            draft_target: None,
            draft_pending: false,
            create_pending: false,
            create_focused: false,
            create,
            draft,
            gen: 0,
            session: 0,
            rows: Vec::new(),
            list,
            _subs,
        }
    }

    // --- what the tab follows ------------------------------------------------------------------

    fn text_of(field: &Entity<TextareaState>, cx: &App) -> String {
        field.read(cx).value().trim().to_owned()
    }

    /// A composer has text in it, or is sending: the tab stays on the track it was written for.
    fn composing(&self, cx: &App) -> bool {
        self.create_pending
            || self.draft_pending
            || !Self::text_of(&self.create, cx).is_empty()
            || (self.draft_target.is_some() && !Self::text_of(&self.draft, cx).is_empty())
    }

    fn sending(&self) -> bool {
        self.create_pending || self.draft_pending
    }

    /// Follow the playing track (`followTrack`): load it, unless a composer holds the tab on the
    /// comments it shows. `force` is the held line's button: drop the drafts and follow.
    fn follow(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(now) = self.playback.read(cx).now.clone() else { return };
        if force && self.sending() {
            return;
        }
        let epoch = account::entity(cx).read(cx).epoch;
        let current = epoch == self.epoch;
        let other = self.video_id.as_deref().is_some_and(|v| v != now.video_id);
        if !force && current && other && self.composing(cx) {
            self.held = true;
            return;
        }
        self.held = false;
        self.title = now.title.clone();
        self.load(&now.video_id, force, window, cx);
    }

    /// Load a track's comments. Nothing to do when this track's are already here, or failed,
    /// under the same account: `render` calls this on every draw, so only Retry and Reload
    /// (`force`) ask again for the same track.
    fn load(&mut self, video_id: &str, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let epoch = account::entity(cx).read(cx).epoch;
        if !force
            && self.video_id.as_deref() == Some(video_id)
            && self.epoch == epoch
            && self.status != Status::Idle
        {
            return;
        }
        self.gen += 1;
        self.session += 1;
        let gen = self.gen;
        self.video_id = Some(video_id.to_owned());
        self.held = false;
        self.epoch = epoch;
        self.header = None;
        self.clear_list();
        self.hidden.clear();
        self.expanded.clear();
        self.draft_target = None;
        self.draft_pending = false;
        self.create_pending = false;
        self.create.update(cx, |f, cx| f.set_value("", window, cx));
        self.page_state = CommentsState::Ok;
        // Another track's comments start at the top.
        self.rows.clear();
        // A file on this machine has no YouTube comments to ask for.
        if limusic_core::local::is_local_song(video_id) {
            self.page_state = CommentsState::Disabled;
            self.status = Status::Ready;
            self.relayout(cx);
            return;
        }
        self.status = Status::Loading;
        self.relayout(cx);
        let (st, id) = (self.state.clone(), video_id.to_owned());
        nav::fetch(
            cx,
            async move { limusic_core::comments::first_page(&st, &id).await },
            move |this, got, cx| {
                if gen != this.gen {
                    return;
                }
                match got {
                    Ok(page) => this.apply(page),
                    Err(e) => this.read_failed(e, cx, |this| this.status = Status::Error),
                }
                this.relayout(cx);
            },
        );
    }

    fn clear_list(&mut self) {
        self.threads.clear();
        self.continuation = None;
        self.loading_more = false;
        self.more_error = false;
        self.acting.clear();
    }

    fn apply(&mut self, page: CommentsPage) {
        self.page_state = page.state;
        if page.header.is_some() {
            self.header = page.header;
        }
        self.threads.clear();
        self.add_threads(page.threads);
        self.continuation = page.continuation;
        self.status = Status::Ready;
    }

    /// What of `incoming` is not on screen yet, by id: YouTube repeats a thread across pages.
    fn add_threads(&mut self, incoming: Vec<CommentThread>) {
        let mut seen: HashSet<String> = self.threads.iter().map(|v| v.comment.id.clone()).collect();
        for th in incoming {
            if seen.insert(th.comment.id.clone()) {
                self.threads.push(ThreadView::of(th));
            }
        }
    }

    /// A read failed: the Reload screen when the session is gone, else `other` and a toast.
    fn read_failed(&mut self, e: CommentsError, cx: &mut App, other: impl FnOnce(&mut Self)) {
        if matches!(e, CommentsError::AccountChanged) {
            self.status = Status::Reload;
            return;
        }
        other(self);
        toast::error(cx, t("toasts.could_not_load_comments"));
    }

    /// The next page of threads. An empty page is the end of the list.
    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(token) = self.continuation.clone() else { return };
        if self.loading_more || self.more_error || self.status != Status::Ready {
            return;
        }
        let gen = self.gen;
        self.loading_more = true;
        self.relayout(cx);
        let st = self.state.clone();
        let asked = token.clone();
        nav::fetch(
            cx,
            async move { limusic_core::comments::more(&st, &token).await },
            move |this, got, cx| {
                if gen != this.gen || this.continuation.as_deref() != Some(asked.as_str()) {
                    return;
                }
                this.loading_more = false;
                match got {
                    Ok(page) => {
                        let any = !page.threads.is_empty();
                        this.add_threads(page.threads);
                        this.continuation = page.continuation.filter(|_| any);
                    }
                    // Stops loading by itself and offers a button: a retry from the scroll
                    // handler would spin while the end stays in view.
                    Err(e) => this.read_failed(e, cx, |this| this.more_error = true),
                }
                this.relayout(cx);
            },
        );
    }

    /// The same comments in the other order: the header's sort entries carry their own tokens.
    fn set_sort(&mut self, key: CommentSortKey, cx: &mut Context<Self>) {
        let Some(sort) = self.header.as_ref().and_then(|h| h.sorts.iter().find(|s| s.key == key))
        else {
            return;
        };
        // A vote or write in flight lands in the list a sort swaps out: let it settle first.
        let busy = !self.acting.is_empty() || self.create_pending || self.draft_pending;
        if sort.selected || self.status == Status::Loading || busy {
            return;
        }
        let token = sort.token.clone();
        self.gen += 1;
        let gen = self.gen;
        // What to put back if the switch fails: the old order is still the truth.
        let mut threads = std::mem::take(&mut self.threads);
        // Reply loads in flight belong to the old generation and will never land.
        for v in &mut threads {
            v.loading = false;
        }
        let prev = (threads, self.continuation.take(), self.page_state);
        self.clear_list();
        self.status = Status::Loading;
        self.relayout(cx);
        let st = self.state.clone();
        nav::fetch(
            cx,
            async move { limusic_core::comments::more(&st, &token).await },
            move |this, got, cx| {
                if gen != this.gen {
                    return;
                }
                match got {
                    Ok(page) => {
                        let had_header = page.header.is_some();
                        this.apply(page);
                        // An answer without a header keeps the old entries: flip them by hand.
                        if !had_header {
                            if let Some(h) = this.header.as_mut() {
                                for s in &mut h.sorts {
                                    s.selected = s.key == key;
                                }
                            }
                        }
                    }
                    Err(e) => this.read_failed(e, cx, move |this| {
                        (this.threads, this.continuation, this.page_state) = prev;
                        this.status = Status::Ready;
                    }),
                }
                this.relayout(cx);
            },
        );
    }

    /// Show or hide a thread's replies, fetching the first page the first time.
    fn toggle_replies(&mut self, t: usize, cx: &mut Context<Self>) {
        let Some(v) = self.threads.get_mut(t) else { return };
        v.open = !v.open;
        if v.open && v.replies.is_empty() && v.replies_token.is_some() && !v.loading {
            self.more_replies(t, cx);
        } else {
            self.relayout(cx);
        }
    }

    fn more_replies(&mut self, t: usize, cx: &mut Context<Self>) {
        let Some(v) = self.threads.get_mut(t) else { return };
        let Some(token) = v.replies_token.clone() else { return };
        if v.loading {
            return;
        }
        v.loading = true;
        v.error = false;
        let (gen, thread) = (self.gen, v.comment.id.clone());
        self.relayout(cx);
        let st = self.state.clone();
        let asked = token.clone();
        nav::fetch(
            cx,
            async move { limusic_core::comments::replies(&st, &token).await },
            move |this, got, cx| {
                if gen != this.gen {
                    return;
                }
                let Some(v) = this.threads.iter_mut().find(|v| v.comment.id == thread) else {
                    return;
                };
                if v.replies_token.as_deref() != Some(asked.as_str()) {
                    return;
                }
                v.loading = false;
                match got {
                    Ok(page) => {
                        let any = !page.replies.is_empty();
                        let mut seen: HashSet<String> =
                            v.replies.iter().map(|r| r.id.clone()).collect();
                        v.replies
                            .extend(page.replies.into_iter().filter(|r| seen.insert(r.id.clone())));
                        // An empty page ends the thread's replies, whatever token it carries.
                        v.replies_token = page.continuation.filter(|_| any);
                    }
                    Err(e) => {
                        let thread = thread.clone();
                        this.read_failed(e, cx, move |this| {
                            if let Some(v) =
                                this.threads.iter_mut().find(|v| v.comment.id == thread)
                            {
                                v.error = true;
                            }
                        })
                    }
                }
                this.relayout(cx);
            },
        );
    }

    // --- the viewer's own vote -----------------------------------------------------------------

    fn find_mut(&mut self, id: &str) -> Option<&mut Comment> {
        self.threads.iter_mut().find_map(|v| {
            if v.comment.id == id {
                Some(&mut v.comment)
            } else {
                v.replies.iter_mut().find(|r| r.id == id)
            }
        })
    }

    /// Like, unlike, dislike or undislike (`actOnComment`): the vote changes at once and a failure
    /// puts it back. One request per comment at a time; its buttons are off meanwhile.
    fn act(&mut self, id: String, action: CommentAction, cx: &mut Context<Self>) {
        if self.acting.contains(&id) {
            return;
        }
        let Some(c) = self.find_mut(&id) else { return };
        if !c.actions.contains(&action) {
            return;
        }
        let prev = (c.vote, c.actions.clone());
        c.vote = Some(action.resulting_vote());
        self.acting.insert(id.clone());
        cx.notify();
        let gen = self.gen;
        let (st, cid) = (self.state.clone(), id.clone());
        nav::fetch(
            cx,
            async move { limusic_core::comments::act(&st, &cid, action).await },
            move |this, got, cx| {
                if gen != this.gen {
                    return;
                }
                this.acting.remove(&id);
                match got {
                    Ok(out) => {
                        if let Some(c) = this.find_mut(&id) {
                            c.vote = Some(out.vote);
                            c.actions = out.actions;
                        }
                    }
                    Err(CommentsError::AccountChanged) => this.status = Status::Reload,
                    Err(CommentsError::Gone) => this.drop_gone(&id, cx),
                    Err(e) => {
                        if let Some(c) = this.find_mut(&id) {
                            (c.vote, c.actions) = prev;
                        }
                        // Busy is a second click racing the first: nothing to say.
                        if !matches!(e, CommentsError::Busy) {
                            toast::error(
                                cx,
                                t(if matches!(e, CommentsError::Rejected) {
                                    "toasts.comment_action_rejected"
                                } else {
                                    "toasts.comment_action_failed"
                                }),
                            );
                        }
                    }
                }
                this.relayout(cx);
            },
        );
    }

    // --- writing: post, reply, edit, delete ----------------------------------------------------

    /// The comment is gone on YouTube's side (404): off the screen, with anything open on it.
    fn drop_gone(&mut self, id: &str, cx: &mut App) {
        self.remove(id);
        toast::error(cx, t("toasts.comment_gone"));
    }

    /// Take a comment, and a thread's loaded replies with it, off the screen.
    fn remove(&mut self, id: &str) {
        self.hidden.insert(id.to_owned());
        self.threads.retain(|v| v.comment.id != id);
        for v in &mut self.threads {
            v.replies.retain(|r| r.id != id);
        }
        if let Some((_, d)) = &self.draft_target {
            let d = d.clone();
            if self.find_mut(&d).is_none() {
                self.draft_target = None;
            }
        }
    }

    /// A write failed: the text stays in its box and the toast says why in our words.
    fn write_failed(&mut self, e: CommentsError, cx: &mut App) {
        let key = match e {
            CommentsError::AccountChanged => {
                self.status = Status::Reload;
                return;
            }
            CommentsError::Busy => return,
            // A post or reply that may have gone through: the text stays, the user checks first.
            CommentsError::Uncertain => "toasts.comment_write_unconfirmed",
            CommentsError::Rejected => "toasts.comment_write_rejected",
            _ => "toasts.comment_write_failed",
        };
        toast::error(cx, t(key));
    }

    fn submit_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = Self::text_of(&self.create, cx);
        let Some(video_id) = self.video_id.clone() else { return };
        let can = self.header.as_ref().is_some_and(|h| h.composer.is_some());
        if text.is_empty() || self.create_pending || !can || self.status == Status::Loading {
            return;
        }
        self.create_pending = true;
        self.create.update(cx, |f, cx| f.set_disabled(true, cx));
        self.relayout(cx);
        let (session, st) = (self.session, self.state.clone());
        let job = limusic_core::rt::spawn(async move {
            limusic_core::comments::create(&st, &video_id, &text).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(got) = job.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if session != this.session {
                    return;
                }
                this.create_pending = false;
                this.create.update(cx, |f, cx| f.set_disabled(false, cx));
                match got {
                    Ok(posted) => {
                        this.create.update(cx, |f, cx| f.set_value("", window, cx));
                        this.create_focused = false;
                        match posted {
                            // The answer did not carry it: it shows on the next load.
                            None => toast::success(cx, t("toasts.comment_posted")),
                            Some(th) => {
                                if !this.threads.iter().any(|v| v.comment.id == th.comment.id) {
                                    this.threads.insert(0, ThreadView::of(th));
                                }
                                if this.page_state == CommentsState::Empty {
                                    this.page_state = CommentsState::Ok;
                                }
                            }
                        }
                    }
                    Err(e) => this.write_failed(e, cx),
                }
                this.relayout(cx);
            });
        })
        .detach();
    }

    fn open_draft(
        &mut self,
        kind: DraftKind,
        c: &Comment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.draft_pending {
            return;
        }
        let (text, hint) = match kind {
            DraftKind::Edit => {
                (c.edit_text.clone().unwrap_or_else(|| c.text.clone()), t("comments.edit_label"))
            }
            DraftKind::Reply => (
                String::new(),
                c.reply_placeholder.clone().unwrap_or_else(|| t("comments.reply_placeholder")),
            ),
        };
        self.draft_target = Some((kind, c.id.clone()));
        self.draft.update(cx, |f, cx| {
            f.set_value(text, window, cx);
            f.set_placeholder(hint, window, cx);
            f.set_disabled(false, cx);
            f.focus(window, cx);
        });
        self.relayout(cx);
    }

    fn cancel_draft(&mut self, cx: &mut Context<Self>) {
        if self.draft_pending {
            return;
        }
        self.draft_target = None;
        self.relayout(cx);
    }

    fn submit_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((kind, id)) = self.draft_target.clone() else { return };
        let text = Self::text_of(&self.draft, cx);
        if text.is_empty() || self.draft_pending {
            return;
        }
        self.draft_pending = true;
        self.draft.update(cx, |f, cx| f.set_disabled(true, cx));
        self.relayout(cx);
        let (session, st, cid, sent) = (self.session, self.state.clone(), id.clone(), text.clone());
        let job = limusic_core::rt::spawn(async move {
            match kind {
                DraftKind::Reply => limusic_core::comments::reply(&st, &cid, &sent).await,
                DraftKind::Edit => {
                    limusic_core::comments::edit(&st, &cid, &sent).await.map(|()| None)
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(got) = job.await else { return };
            let _ = this.update_in(cx, |this, _, cx| {
                if session != this.session {
                    return;
                }
                this.draft_pending = false;
                this.draft.update(cx, |f, cx| f.set_disabled(false, cx));
                match got {
                    Ok(posted) => {
                        this.draft_target = None;
                        match kind {
                            DraftKind::Edit => {
                                // The text YouTube accepted is the text that was sent.
                                if let Some(c) = this.find_mut(&id) {
                                    c.text = text.clone();
                                    c.edit_text = Some(text);
                                }
                            }
                            DraftKind::Reply => match posted {
                                None => toast::success(cx, t("toasts.comment_posted")),
                                // Under its thread, open.
                                Some(reply) => {
                                    let thread = this.threads.iter_mut().find(|v| {
                                        v.comment.id == id || v.replies.iter().any(|r| r.id == id)
                                    });
                                    if let Some(v) = thread {
                                        if !v.replies.iter().any(|r| r.id == reply.id) {
                                            v.replies.push(reply);
                                        }
                                        v.open = true;
                                    }
                                }
                            },
                        }
                    }
                    Err(CommentsError::Gone) => this.drop_gone(&id, cx),
                    Err(e) => this.write_failed(e, cx),
                }
                this.relayout(cx);
            });
        })
        .detach();
    }

    /// Ask before deleting; on yes the row goes at once and comes back if the delete fails.
    fn ask_delete(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let danger = cx.theme().danger;
            let (this, id) = (this.clone(), id.clone());
            alert
                .confirm()
                .icon(icon("Delete02Icon").size_6().text_color(danger))
                .title(t("comments.delete_title"))
                .description(t("comments.delete_desc"))
                .ok_text(t("common.delete"))
                .ok_variant(gpui_component::button::ButtonVariant::Danger)
                .cancel_text(t("common.cancel"))
                .on_ok(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.delete(id.clone(), cx));
                    true
                })
        });
    }

    fn delete(&mut self, id: String, cx: &mut Context<Self>) {
        self.hidden.insert(id.clone());
        self.relayout(cx);
        let (session, st, cid) = (self.session, self.state.clone(), id.clone());
        nav::fetch(
            cx,
            async move { limusic_core::comments::delete(&st, &cid).await },
            move |this, got, cx| {
                if session != this.session {
                    return;
                }
                match got {
                    // Gone: deleted elsewhere already, which is what was asked.
                    Ok(()) | Err(CommentsError::Gone) => this.remove(&id),
                    Err(e) => {
                        this.hidden.remove(&id);
                        match e {
                            CommentsError::AccountChanged => this.status = Status::Reload,
                            CommentsError::Busy => {}
                            _ => toast::error(cx, t("toasts.comment_delete_failed")),
                        }
                    }
                }
                this.relayout(cx);
            },
        );
    }

    /// Jump to a timecode: in the playing track, in the queue, or a radio started there
    /// (`playAt`).
    fn jump(&self, secs: f64, cx: &mut Context<Self>) {
        let Some(id) = self.video_id.clone() else { return };
        let playing = self.playback.read(cx).now.as_ref().is_some_and(|s| s.video_id == id);
        let queued = self.queue.read(cx).items.iter().position(|s| s.video_id == id);
        match (playing, queued) {
            (true, _) => engine(&self.state, move |st| {
                Box::pin(async move {
                    let _ = st.user_seek(secs).await;
                })
            }),
            (false, Some(ix)) => engine(&self.state, move |st| {
                Box::pin(async move { st.play_index_at(ix, Some(secs)).await })
            }),
            (false, None) => {
                let title = Some(self.title.clone());
                nav::try_run(cx, move |st| async move {
                    st.start_radio("song", &id, title, Some(secs)).await.map(|_| None)
                })
            }
        }
    }

    /// The length timecodes are held to: the playing track's, or the queue's for a held track,
    /// and 0 (no limit) once it has left the queue.
    fn max_secs(&self, cx: &App) -> f64 {
        let Some(id) = self.video_id.as_deref() else { return 0. };
        let pb = self.playback.read(cx);
        if pb.now.as_ref().is_some_and(|s| s.video_id == id) {
            return pb.duration;
        }
        self.queue
            .read(cx)
            .items
            .iter()
            .find(|s| s.video_id == id)
            .and_then(|s| s.duration.as_deref().and_then(clock_secs))
            .unwrap_or(0.)
    }

    fn set_create_focus(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.create_focused = on;
        let open = self.create_open(cx);
        self.create.update(cx, |f, cx| f.set_auto_grow(if open { 3 } else { 1 }, 8, cx));
        let _ = window;
        self.relayout(cx);
    }

    /// The top box is one line with no buttons until focused, and again once left empty.
    fn create_open(&self, cx: &App) -> bool {
        self.create_focused || self.create_pending || !Self::text_of(&self.create, cx).is_empty()
    }

    // --- rows ----------------------------------------------------------------------------------

    fn build_rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = Vec::new();
        let composer = self.header.as_ref().is_some_and(|h| h.composer.is_some());
        if composer && matches!(self.status, Status::Ready | Status::Loading) {
            rows.push(Row::Composer { open: self.create_open(cx) });
        }
        match self.status {
            Status::Idle | Status::Loading => rows.extend((0..4).map(Row::Skeleton)),
            Status::Reload | Status::Error => rows.push(Row::Message(self.status, None)),
            Status::Ready if self.page_state == CommentsState::Disabled => {
                rows.push(Row::Message(self.status, Some(CommentsState::Disabled)))
            }
            Status::Ready if self.page_state == CommentsState::Empty || self.threads.is_empty() => {
                rows.push(Row::Message(self.status, Some(CommentsState::Empty)))
            }
            Status::Ready => {
                for (t, v) in self.threads.iter().enumerate() {
                    if self.hidden.contains(&v.comment.id) {
                        continue;
                    }
                    rows.push(Row::Comment { t, r: None, shape: self.shape(&v.comment) });
                    if v.replies.is_empty() && v.replies_token.is_none() {
                        continue;
                    }
                    rows.push(Row::Toggle { t });
                    if !v.open {
                        continue;
                    }
                    for (r, reply) in v.replies.iter().enumerate() {
                        if !self.hidden.contains(&reply.id) {
                            rows.push(Row::Comment { t, r: Some(r), shape: self.shape(reply) });
                        }
                    }
                    if v.loading {
                        rows.push(Row::RepliesLoading { t });
                    } else if v.error {
                        rows.push(Row::RepliesRetry { t });
                    } else if v.replies_token.is_some() {
                        rows.push(Row::RepliesMore { t });
                    }
                }
                if self.loading_more {
                    rows.extend((10..14).map(Row::Skeleton));
                } else if self.more_error {
                    rows.push(Row::LoadMore);
                }
            }
        }
        rows.push(Row::End);
        rows
    }

    fn shape(&self, c: &Comment) -> Shape {
        Shape {
            id: c.id.clone(),
            expanded: self.expanded.contains(&c.id),
            draft: self.draft_target.as_ref().filter(|(_, id)| *id == c.id).map(|(k, _)| *k),
            text: c.text.len(),
        }
    }

    /// Rebuild the rows and re-measure only those that changed, keeping the scroll where it is.
    /// The composers grow as they fill, so their rows are always measured again.
    fn relayout(&mut self, cx: &mut Context<Self>) {
        let new = self.build_rows(cx);
        let old = std::mem::replace(&mut self.rows, new);
        let new = &self.rows;
        let growing = |r: &Row| {
            matches!(r, Row::Composer { .. })
                || matches!(r, Row::Comment { shape, .. } if shape.draft.is_some())
        };
        let same = |a: &Row, b: &Row| a == b && !growing(a);
        let head = old.iter().zip(new).take_while(|(a, b)| same(a, b)).count();
        let tail = old[head..]
            .iter()
            .rev()
            .zip(new[head..].iter().rev())
            .take_while(|(a, b)| same(a, b))
            .count();
        if old.is_empty() {
            self.list.reset(new.len());
        } else if head < old.len() || head < new.len() {
            self.list.splice(head..old.len() - tail, new.len() - tail - head);
        }
        cx.notify();
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix).cloned() else { return div().into_any_element() };
        let theme = cx.theme();
        let (fg, muted, primary, border) =
            (theme.foreground, theme.muted_foreground, theme.primary, theme.border);
        match row {
            Row::Composer { open } => div()
                .w_full()
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(border)
                .child(self.composer(true, open, window, cx))
                .into_any_element(),
            Row::Skeleton(_) => skeleton().into_any_element(),
            Row::Message(status, page) => {
                let (msg, action) = match (status, page) {
                    (Status::Reload, _) => ("comments.reload_needed", Some("comments.reload")),
                    (Status::Error, _) => ("comments.load_failed", Some("comments.retry")),
                    (_, Some(CommentsState::Disabled)) => ("comments.disabled", None),
                    _ => ("comments.empty", None),
                };
                div()
                    .w_full()
                    .px_6()
                    .py_10()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(div().text_sm().text_color(muted).text_center().child(t(msg)))
                    .children(action.map(|key| {
                        button("comments-retry").secondary().label(t(key)).px_3().on_click(
                            cx.listener(|this, _, window, cx| {
                                if let Some(id) = this.video_id.clone() {
                                    this.load(&id, true, window, cx);
                                }
                            }),
                        )
                    }))
                    .into_any_element()
            }
            Row::Comment { t: th, r, shape } => {
                let Some(v) = self.threads.get(th) else { return div().into_any_element() };
                let c = match r {
                    None => &v.comment,
                    Some(r) => match v.replies.get(r) {
                        Some(c) => c,
                        None => return div().into_any_element(),
                    },
                };
                let c = c.clone();
                let el = self.comment_row(&c, r.is_some(), shape.expanded, shape.draft, window, cx);
                // Replies sit under the thread's text column, as the web's `-mx-4 pl-6` does.
                div().w_full().when(r.is_some(), |d| d.pl(px(44.))).child(el).into_any_element()
            }
            Row::Toggle { t: th } => {
                let Some(v) = self.threads.get(th) else { return div().into_any_element() };
                let label = if v.open {
                    t("comments.hide_replies")
                } else {
                    match v.comment.reply_count.as_deref() {
                        None => t("comments.show_replies"),
                        Some("1") => t("comments.replies_one"),
                        Some(n) => tf("comments.replies", &[("count", n)]),
                    }
                };
                div()
                    .w_full()
                    .pl(px(60.))
                    .pb_1()
                    .child(
                        div()
                            .id(("comment-replies", th))
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(primary)
                            .child(
                                icon(if v.open { "ArrowUp01Icon" } else { "ArrowDown01Icon" })
                                    .size(px(14.))
                                    .text_color(primary),
                            )
                            .child(label)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.toggle_replies(th, cx)),
                            ),
                    )
                    .into_any_element()
            }
            Row::RepliesLoading { .. } => div()
                .w_full()
                .pl(px(60.))
                .py_2()
                .child(Skeleton::new().h_3().w(px(120.)).rounded(theme::radius_md()))
                .into_any_element(),
            Row::RepliesRetry { t: th } => div()
                .w_full()
                .pl(px(56.))
                .py_1()
                .child(
                    button(("comment-replies-retry", th))
                        .custom(ghost(fg, cx))
                        .label(t("comments.retry"))
                        .px_3()
                        .on_click(cx.listener(move |this, _, _, cx| this.more_replies(th, cx))),
                )
                .into_any_element(),
            Row::RepliesMore { t: th } => div()
                .w_full()
                .pl(px(60.))
                .py_1()
                .child(
                    div()
                        .id(("comment-replies-more", th))
                        .cursor_pointer()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(primary)
                        .child(t("comments.show_more_replies"))
                        .on_click(cx.listener(move |this, _, _, cx| this.more_replies(th, cx))),
                )
                .into_any_element(),
            Row::LoadMore => div()
                .w_full()
                .flex()
                .justify_center()
                .px_4()
                .py_3()
                .child(
                    button("comments-more")
                        .custom(ghost(fg, cx))
                        .label(t("comments.load_more"))
                        .px_3()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.more_error = false;
                            this.load_more(cx);
                        })),
                )
                .into_any_element(),
            Row::End => div().w_full().h(px(1.)).into_any_element(),
        }
    }

    /// One comment (`CommentRow.svelte`).
    fn comment_row(
        &self,
        c: &Comment,
        reply: bool,
        expanded: bool,
        draft: Option<DraftKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, primary, wash) =
            (theme.foreground, theme.muted_foreground, theme.primary, theme.muted);
        let id = c.id.clone();
        let author = &c.author;
        let side = if reply { 24. } else { 32. };
        let badge = |key: &str| {
            div()
                .rounded(theme::radius_md())
                .bg(wash)
                .px_1()
                .text_size(px(10.))
                .text_color(muted)
                .child(t(key))
        };
        let key = |part: &str| SharedString::from(format!("comment-{part}-{id}"));
        let name_line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_1p5()
            .text_xs()
            .child(
                div()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .child(selectable(key("author"), author.name.clone())),
            )
            .when(author.verified, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("verified-{id}")))
                        .tooltip(|window, cx| {
                            gpui_component::tooltip::Tooltip::new(t("comments.verified"))
                                .build(window, cx)
                        })
                        .child(icon("CheckmarkBadge01Icon").size(px(14.)).text_color(muted)),
                )
            })
            .when(author.is_creator, |d| d.child(badge("comments.creator")))
            .when(author.is_artist, |d| d.child(badge("comments.artist")))
            .children(c.published.clone().map(|p| div().text_color(muted).child(p)));

        let long = c.text.len() > LONG || c.text.lines().count() > CLAMP;
        let body = if draft == Some(DraftKind::Edit) {
            div().mt_1().child(self.composer(false, true, window, cx)).into_any_element()
        } else {
            let marks = timecodes(&c.text, self.max_secs(cx));
            let ranges: Vec<Range<usize>> = marks.iter().map(|(r, _)| r.clone()).collect();
            let secs: Vec<f64> = marks.iter().map(|(_, s)| *s).collect();
            let styled = StyledText::new(c.text.clone()).with_highlights(ranges.iter().map(|r| {
                (r.clone(), HighlightStyle { color: Some(primary), ..Default::default() })
            }));
            let this = cx.entity().downgrade();
            let layout = styled.layout().clone();
            let text =
                InteractiveText::new(key("text"), styled).on_click(ranges, move |ix, _, cx| {
                    let secs = secs[ix];
                    let _ = this.update(cx, |this, cx| this.jump(secs, cx));
                });
            let whole = SharedString::from(c.text.clone());
            let text = SelectableText::over("words", whole.clone(), layout, text);
            let text = copyable(key("body"), whole, text);
            div()
                .flex()
                .flex_col()
                .items_start()
                .child(
                    div()
                        .mt_1()
                        .w_full()
                        .text_sm()
                        // Ellipsis too: a bare clamp spends its lines on the first paragraph
                        // and leaves the rest unwrapped, and caches that for Show more.
                        .when(long && !expanded, |d| d.line_clamp(CLAMP).text_ellipsis())
                        .child(text),
                )
                .when(long, |d| {
                    let id = id.clone();
                    d.child(
                        div()
                            .id(SharedString::from(format!("comment-more-{id}")))
                            .mt_0p5()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(muted)
                            .hover(|s| s.text_color(fg))
                            .child(t(if expanded {
                                "comments.show_less"
                            } else {
                                "comments.show_more"
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.expanded.remove(&id) {
                                    this.expanded.insert(id.clone());
                                }
                                this.relayout(cx);
                            })),
                    )
                })
                .into_any_element()
        };

        // Like and dislike only where the answer offered an action (never signed out). A lit
        // button's action undoes its vote; one not on offer is off.
        let acting = self.acting.contains(&id);
        let liked = c.vote == Some(VoteState::Liked);
        let disliked = c.vote == Some(VoteState::Disliked);
        let shown = if liked { c.like_count_liked.clone() } else { c.like_count_notliked.clone() }
            .or_else(|| c.like_count.clone());
        let vote = |name: &'static str,
                    lit: bool,
                    action: CommentAction,
                    label: String,
                    cx: &mut Context<Self>| {
            let id = id.clone();
            let offered = c.actions.contains(&action);
            let key = SharedString::from(format!("comment-{}-{id}", action.name()));
            let on = cx.listener(move |this, _, _, cx| this.act(id.clone(), action, cx));
            icon_button(key, name, 14., label, if lit { primary } else { muted }, cx, on)
                .size(px(24.))
                .disabled(acting || !offered)
        };
        let votes = (!c.actions.is_empty()).then(|| {
            div()
                .ml(px(-6.))
                .flex()
                .items_center()
                .gap_0p5()
                .child(vote(
                    if liked { "ThumbsUpIconFill" } else { "ThumbsUpIcon" },
                    liked,
                    if liked { CommentAction::Unlike } else { CommentAction::Like },
                    t(if liked { "comments.remove_like" } else { "comments.like" }),
                    cx,
                ))
                .children(shown.clone().map(|n| div().min_w(px(12.)).child(n)))
                .child(vote(
                    if disliked { "ThumbsDownIconFill" } else { "ThumbsDownIcon" },
                    disliked,
                    if disliked { CommentAction::Undislike } else { CommentAction::Dislike },
                    t(if disliked { "comments.remove_dislike" } else { "comments.dislike" }),
                    cx,
                ))
        });
        let count_only = (c.actions.is_empty()).then_some(shown).flatten().map(|n| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(icon("ThumbsUpIcon").size(px(14.)).text_color(muted))
                .child(n)
        });
        let pending = self.draft_pending;
        let writes = |w: CommentWrite| c.writes.contains(&w);
        let reply_link = writes(CommentWrite::Reply).then(|| {
            let c = c.clone();
            div()
                .id(SharedString::from(format!("comment-reply-{id}")))
                .flex()
                .items_center()
                .gap_1()
                .when(!pending, |d| d.cursor_pointer().hover(|s| s.text_color(fg)))
                .when(pending, |d| d.opacity(0.5))
                .child(icon("ArrowTurnBackwardIcon").size(px(14.)).text_color(muted))
                .child(t("comments.reply"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_draft(DraftKind::Reply, &c, window, cx)
                }))
        });
        let edit = writes(CommentWrite::Edit).then(|| {
            let c = c.clone();
            let on = cx.listener(move |this, _, window, cx| {
                this.open_draft(DraftKind::Edit, &c, window, cx)
            });
            let key = SharedString::from(format!("comment-edit-{id}"));
            icon_button(key, "PencilEdit02Icon", 14., t("comments.edit"), muted, cx, on)
                .size(px(24.))
                .disabled(pending)
        });
        let delete = writes(CommentWrite::Delete).then(|| {
            let key = SharedString::from(format!("comment-delete-{id}"));
            let id = id.clone();
            let on =
                cx.listener(move |this, _, window, cx| this.ask_delete(id.clone(), window, cx));
            icon_button(key, "Delete02Icon", 14., t("comments.delete"), muted, cx, on)
                .custom(super::widgets::danger_icon(muted, cx))
                .size(px(24.))
        });
        let hearted = c.hearted.then(|| {
            div()
                .id(SharedString::from(format!("comment-hearted-{id}")))
                .tooltip(|window, cx| {
                    gpui_component::tooltip::Tooltip::new(t("comments.hearted")).build(window, cx)
                })
                .child(icon("FavouriteIconFill").size(px(14.)).text_color(primary))
        });
        let actions = div()
            .mt_1()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .text_xs()
            .text_color(muted)
            .children(votes)
            .children(count_only)
            .children(hearted)
            .children(reply_link)
            .children(edit)
            .children(delete);

        div()
            .w_full()
            .flex()
            .gap_3()
            .px_4()
            .py_2p5()
            .child(avatar(author.avatar.as_deref(), &author.name, side, cx))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .when(c.pinned, |d| {
                        d.child(
                            div()
                                .mb_0p5()
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_xs()
                                .text_color(muted)
                                .child(icon("Pin02Icon").size(px(12.)).text_color(muted))
                                .child(t("comments.pinned")),
                        )
                    })
                    .child(name_line)
                    .child(body)
                    .child(actions)
                    .when(draft == Some(DraftKind::Reply), |d| {
                        d.child(div().mt_2().child(self.composer(false, true, window, cx)))
                    }),
            )
            .into_any_element()
    }

    /// A text box with its buttons (`CommentComposer.svelte`): the top box (`top`), or the one
    /// replying under or editing a comment. Ctrl+Enter sends, Esc closes an inline one.
    fn composer(
        &self,
        top: bool,
        open: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (field, pending) = if top {
            (&self.create, self.create_pending)
        } else {
            (&self.draft, self.draft_pending)
        };
        let empty = Self::text_of(field, cx).is_empty();
        let edit = !top && matches!(self.draft_target, Some((DraftKind::Edit, _)));
        let submit_label = t(if pending {
            "comments.sending"
        } else if top {
            "comments.post"
        } else if edit {
            "comments.save"
        } else {
            "comments.post_reply"
        });
        let fg = cx.theme().foreground;
        let me = account::entity(cx).read(cx).info.clone();
        let who = (!edit).then(|| {
            avatar(
                me["thumbnail"].as_str(),
                me["name"].as_str().unwrap_or_default(),
                if top { 32. } else { 24. },
                cx,
            )
        });
        let buttons = open.then(|| {
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .pt_2()
                .when(!top, |d| {
                    d.child(
                        button("comment-cancel")
                            .custom(ghost(fg, cx))
                            .label(t("common.cancel"))
                            .px_3()
                            .disabled(pending)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_draft(cx))),
                    )
                })
                .child(
                    button(if top { "comment-post" } else { "comment-send" })
                        .primary()
                        .label(submit_label)
                        .px_3()
                        .disabled(empty || pending)
                        .when(empty || pending, |b| b.cursor_default())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if top {
                                this.submit_create(window, cx)
                            } else {
                                this.submit_draft(window, cx)
                            }
                        })),
                )
        });
        div()
            .flex()
            .gap_3()
            .children(who)
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .flex_col()
                    // Ctrl+Enter sends; the kit would put a newline in first (it only skips it
                    // with submit-on-enter, which plain Enter would then take).
                    .capture_action(cx.listener(move |this, a: &Enter, window, cx| {
                        if a.secondary {
                            cx.stop_propagation();
                            if top {
                                this.submit_create(window, cx)
                            } else {
                                this.submit_draft(window, cx)
                            }
                        }
                    }))
                    .when(!top, |d| {
                        d.capture_action(cx.listener(|this, _: &Escape, _, cx| {
                            cx.stop_propagation();
                            this.cancel_draft(cx);
                        }))
                    })
                    .child(Textarea::new(field).disabled(pending))
                    .children(buttons),
            )
            .into_any_element()
    }
}

/// The two sorts as plain words, the one on screen underlined (no pill: the tabs sit right
/// above).
fn sort_word(key: CommentSortKey, on: bool, cx: &mut Context<CommentsView>) -> impl IntoElement {
    let theme = cx.theme();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    div()
        .id(match key {
            CommentSortKey::Top => "comments-sort-top",
            CommentSortKey::Newest => "comments-sort-newest",
        })
        .py_1()
        .cursor_pointer()
        .text_color(if on { fg } else { muted })
        .when(on, |d| d.font_weight(FontWeight::MEDIUM).underline())
        .when(!on, |d| d.hover(|s| s.text_color(fg)))
        .child(t(match key {
            CommentSortKey::Top => "comments.sort_top",
            CommentSortKey::Newest => "comments.sort_newest",
        }))
        .on_click(cx.listener(move |this, _, _, cx| this.set_sort(key, cx)))
}

impl Render for CommentsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Mounted: follow the playing track, as the web's effect does. Nothing happens when the
        // comments on screen are already this track's, under this account.
        self.follow(false, window, cx);
        let theme = cx.theme();
        let (border, muted, fg) = (theme.border, theme.muted_foreground, theme.foreground);
        let playing = self.playback.read(cx).now.as_ref().map(|s| s.video_id.clone());
        let held = (self.held && playing.is_some()).then(|| {
            let sending = self.sending();
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(border)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .child(tf("comments.held", &[("title", &self.title)])),
                )
                .child(
                    button("comments-follow")
                        .custom(ghost(fg, cx))
                        .label(t("comments.follow_current"))
                        .px_3()
                        .disabled(sending)
                        .on_click(cx.listener(|this, _, window, cx| this.follow(true, window, cx))),
                )
        });
        let sorts = self.header.as_ref().filter(|h| !h.sorts.is_empty()).map(|h| {
            let count = h.count_text.as_deref().map(|n| {
                if n == "1" {
                    t("comments.count_one")
                } else {
                    tf("comments.count", &[("count", n)])
                }
            });
            let selected =
                h.sorts.iter().find(|s| s.selected).map_or(CommentSortKey::Top, |s| s.key);
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(border)
                .child(div().min_w_0().truncate().text_xs().text_color(muted).children(count))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_3()
                        .text_xs()
                        .child(sort_word(CommentSortKey::Top, selected == CommentSortKey::Top, cx))
                        .child(sort_word(
                            CommentSortKey::Newest,
                            selected == CommentSortKey::Newest,
                            cx,
                        )),
                )
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(held)
            .children(sorts)
            .child(
                list(
                    self.list.clone(),
                    cx.processor(|this, ix, window, cx| this.row(ix, window, cx)),
                )
                .flex_1()
                .min_h_0(),
            )
            .child(Scrollbar::vertical(&self.list))
    }
}

/// A round picture, or the name's first letter on the muted fill (`Avatar` with its fallback).
fn avatar(url: Option<&str>, name: &str, side: f32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    match url.filter(|u| !u.is_empty()) {
        Some(u) => img(covers::net(thumb(u, 64)))
            .size(px(side))
            .flex_none()
            .rounded_full()
            .into_any_element(),
        None => div()
            .size(px(side))
            .flex_none()
            .rounded_full()
            .bg(theme.muted)
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                name.trim_start_matches('@')
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default(),
            )
            .into_any_element(),
    }
}

/// The comment skeleton: an avatar and three lines (`CommentsView.svelte`'s `skeletons`).
fn skeleton() -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .gap_3()
        .px_4()
        .py_2p5()
        .child(Skeleton::new().size(px(32.)).flex_none().rounded_full())
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap_2()
                .child(Skeleton::new().h_3().w(gpui::relative(0.33)).rounded(theme::radius_md()))
                .child(Skeleton::new().h_3().w_full().rounded(theme::radius_md()))
                .child(Skeleton::new().h_3().w(gpui::relative(0.66)).rounded(theme::radius_md())),
        )
}

/// The timecodes in a comment (`splitTimecodes`): `m:ss` or `h:mm:ss` standing alone, not glued
/// to a word, a digit, a colon or a decimal point, so "12:30pm", "v1:23" and "10:20:30:40" stay
/// text. One past `max_secs` stays text too when the length is known (> 0), which keeps a "12:30"
/// meaning lunch from jumping in a three-minute song. Byte ranges, with their seconds.
fn timecodes(text: &str, max_secs: f64) -> Vec<(Range<usize>, f64)> {
    let b = text.as_bytes();
    // Any letter counts, so "é1:23" and "1:23秒" stay text (the web's \w is ASCII only).
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let starts = b[i].is_ascii_digit()
            && (i == 0 || !(word(text[..i].chars().next_back()) || b":.".contains(&b[i - 1])));
        if !starts {
            i += 1;
            continue;
        }
        // A clock is the whole run of digits and colons from here, and never runs into a word.
        let end = i + b[i..].iter().take_while(|c| c.is_ascii_digit() || **c == b':').count();
        // Nor into a decimal ("1:23.5"); a full stop ending the sentence is fine.
        let decimal = b.get(end) == Some(&b'.') && b.get(end + 1).is_some_and(u8::is_ascii_digit);
        if word(text[end..].chars().next()) || decimal {
            i = end;
            continue;
        }
        let parts: Vec<&str> = text[i..end].split(':').collect();
        let secs = match parts.as_slice() {
            [m, s] if (1..=3).contains(&m.len()) && s.len() == 2 => clock(None, m, s),
            [h, m, s] if (1..=2).contains(&h.len()) && m.len() == 2 && s.len() == 2 => {
                clock(Some(h), m, s)
            }
            _ => None,
        };
        if let Some(secs) = secs.filter(|s| max_secs <= 0. || *s <= max_secs) {
            out.push((i..end, secs));
        }
        i = end;
    }
    out
}

/// Seconds of a clock; none for a second past 59 (`1:75`), or a minute past 59 when hours lead
/// it. A bare `m:ss` may run past an hour of minutes, as the web allows.
fn clock(h: Option<&str>, m: &str, s: &str) -> Option<f64> {
    let hours = match h {
        Some(h) => h.parse::<u32>().ok()?,
        None => 0,
    };
    let (m, s) = (m.parse::<u32>().ok()?, s.parse::<u32>().ok()?);
    (s < 60 && (h.is_none() || m < 60)).then(|| f64::from(hours * 3600 + m * 60 + s))
}

#[cfg(test)]
mod tests {
    use super::timecodes;

    fn found(text: &str, max: f64) -> Vec<(&str, f64)> {
        timecodes(text, max).into_iter().map(|(r, s)| (&text[r], s)).collect()
    }

    #[test]
    fn timecodes_are_clocks_standing_alone() {
        assert_eq!(found("1:23 is the drop", 0.), [("1:23", 83.)]);
        assert_eq!(found("at 1:02:03!", 0.), [("1:02:03", 3723.)]);
        assert_eq!(found("123:45", 0.), [("123:45", 7425.)]);
        assert_eq!(found("(0:45) and 2:10.", 0.), [("0:45", 45.), ("2:10", 130.)]);
        for text in [
            "12:30pm",
            "v1:23abc",
            "1.5:30",
            "10:20:30:40",
            "1:75",
            "1:2:03",
            "a1:23",
            "é1:23",
            "1:23秒",
            "1:23.5",
        ] {
            assert!(found(text, 0.).is_empty(), "{text}");
        }
    }

    #[test]
    fn a_timecode_past_the_track_stays_text() {
        assert_eq!(found("12:30 lunch, 1:10 chorus", 180.), [("1:10", 70.)]);
    }

    #[test]
    fn ranges_land_on_char_boundaries() {
        assert_eq!(found("é 1:23 ü", 0.), [("1:23", 83.)]);
    }
}
