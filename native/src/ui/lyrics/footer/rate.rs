//! Votes and reports on the lyric Limusic has live, in the source picker
//! (`LyricsSourcePicker.svelte`). Nobody has to sign in: the engine makes an anonymous account
//! with the first one.

use std::collections::HashSet;

use gpui::{
    div, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, Global, SharedString, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _};
use limusic_core::limusic::{self, LyricState};

use super::{setting_row, Footer};
use crate::i18n::t;
use crate::theme;
use crate::ui::widgets::{button, icon};
use crate::ui::{motion, toast};

/// The service's reasons and their words.
const REASONS: [(&str, &str); 4] = [
    ("timing", "lyrics.report_timing"),
    ("text", "lyrics.report_text"),
    ("wrong_song", "lyrics.report_wrong_song"),
    ("abuse", "lyrics.report_abuse"),
];

/// The most of a note the service keeps, in bytes.
const NOTE_MAX: usize = 300;

/// A lyric as the service files it: the video id and the revision on screen.
type Lyric = (String, Option<i64>);

/// What was reported since the app started, so no view offers it again: the service keeps one
/// report per account and revision and answers a repeat the same way.
#[derive(Default)]
struct Reported(HashSet<Lyric>);

impl Global for Reported {}

/// The votes on the lyric on screen.
#[derive(Default)]
enum Votes {
    /// Not asked, or there is nothing to vote on.
    #[default]
    None,
    Loading,
    /// The service is away: the next look asks again.
    Failed,
    Live(LyricState),
}

pub(super) struct Rate {
    votes: Votes,
    /// The lyric and the account `votes` belongs to: a late answer for another is dropped.
    of: Option<(Lyric, String)>,
    /// The lyric whose vote is on its way. A click meanwhile is sent once that one is back.
    sending: Option<Lyric>,
    /// Votes and reports on their way. The first of them makes the account, which is no reason to
    /// ask again: that answer would undo the vote still going out.
    writing: usize,
    form: bool,
    reason: Option<&'static str>,
    note: Entity<InputState>,
}

impl Rate {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Footer>) -> (Self, gpui::Subscription) {
        let note = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("lyrics.report_note"))
                .validate(|s, _| s.len() <= NOTE_MAX)
        });
        let enter = cx.subscribe(&note, |this: &mut Footer, _, ev: &InputEvent, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.send_report(cx);
            }
        });
        let rate = Rate {
            votes: Votes::None,
            of: None,
            sending: None,
            writing: 0,
            form: false,
            reason: None,
            note,
        };
        (rate, enter)
    }

    /// The report form is open: the picker makes room for it.
    pub(super) fn form(&self) -> bool {
        self.form
    }

    pub(super) fn close_form(&mut self) {
        self.form = false;
    }
}

/// The vote a click on a thumb asks for: the pressed one lets go.
fn next_vote(mine: i64, clicked: i64) -> i64 {
    if mine == clicked {
        0
    } else {
        clicked
    }
}

/// `s` with this account's vote changed to `value`, counts included.
fn with_vote(s: &LyricState, value: i64) -> LyricState {
    let count =
        |n: i64, side: i64| (n - i64::from(s.my_vote == side) + i64::from(value == side)).max(0);
    LyricState { up: count(s.up, 1), down: count(s.down, -1), my_vote: value, ..s.clone() }
}

/// The service's code as a sentence.
fn error_key(code: &str) -> &'static str {
    match code {
        "own" => "lyrics.feedback_own",
        "not_found" => "lyrics.feedback_gone",
        "rate_limited" => "lyrics.feedback_rate_limited",
        "banned" => "lyrics.feedback_banned",
        _ => "lyrics.feedback_failed",
    }
}

impl Footer {
    /// The lyric on screen, when it is one Limusic has.
    fn rateable(&self, cx: &App) -> Option<Lyric> {
        let l = self.shown(cx).filter(|l| l.provider == "limusic")?;
        // Filed under another upload of the song at times: votes go where the lyric is.
        let id = l.limusic_id.clone().unwrap_or_else(|| self.shown_for.clone());
        limusic::plausible_id(&id).then_some((id, l.revision))
    }

    /// Whose vote it is: a link, a rename or a sign-out makes `my_vote` and `own` someone else's.
    fn account(&self) -> String {
        limusic::status(&self.state).to_string()
    }

    /// Ask for the votes on the lyric on screen, once for each lyric and account.
    pub(super) fn ask_votes(&mut self, cx: &mut Context<Self>) {
        let of = self.rateable(cx).map(|l| (l, self.account()));
        if of == self.rate.of && !matches!(self.rate.votes, Votes::Failed) {
            return;
        }
        if of.as_ref().map(|o| &o.0) != self.rate.of.as_ref().map(|o| &o.0) {
            // Another lyric: what was being written was about the old one.
            self.rate.form = false;
            self.rate.reason = None;
        } else if self.rate.writing > 0 {
            return;
        }
        self.rate.of = of.clone();
        let Some((lyric, account)) = of else {
            self.rate.votes = Votes::None;
            return;
        };
        self.rate.votes = Votes::Loading;
        let (st, id) = (self.state.clone(), lyric.0.clone());
        let job = limusic_core::rt::spawn(async move { limusic::lyric_state(&st, &id).await });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                if this.rate.of.as_ref() != Some(&(lyric.clone(), account)) {
                    return;
                }
                this.rate.votes = match got {
                    // Votes are on the live revision. With an older one on screen (a pick, or a
                    // copy the daily check has not caught up with) they would land on words
                    // nobody here has seen. A copy from before revisions were kept passes.
                    Ok(Some(s)) if lyric.1.is_none_or(|shown| shown == s.revision) => {
                        Votes::Live(s)
                    }
                    Ok(_) => Votes::None,
                    Err(_) => Votes::Failed,
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// The lyric on screen is this account's work. `false` until the service has said so.
    pub(super) fn is_own(&mut self, cx: &mut Context<Self>) -> bool {
        let of = self.rateable(cx).map(|l| (l, self.account()));
        // Not again after a failure: this is asked from every draw, and the picker's next opening
        // tries again.
        if of != self.rate.of {
            self.ask_votes(cx);
        }
        matches!(&self.rate.votes, Votes::Live(s) if s.own)
    }

    /// A thumb: pressed and counted at once, put back when the service refuses it.
    fn vote(&mut self, clicked: i64, cx: &mut Context<Self>) {
        let Votes::Live(before) = &self.rate.votes else { return };
        let Some((lyric, _)) = self.rate.of.clone().filter(|_| !before.own) else { return };
        let (before, value) = (before.clone(), next_vote(before.my_vote, clicked));
        self.rate.votes = Votes::Live(with_vote(&before, value));
        cx.notify();
        if self.rate.sending.as_ref() != Some(&lyric) {
            self.send_vote(lyric, value, before, cx);
        }
    }

    /// A vote or a report came back (`refused` with a code). Whether its lyric is still on screen.
    fn written(&mut self, lyric: &Lyric, refused: Option<&str>) -> bool {
        self.rate.writing -= 1;
        let here = self.rate.of.as_ref().is_some_and(|(l, _)| l == lyric);
        // The account it made is the same person's. A session that ended is not: ask again.
        if here && refused != Some("unauthorized") {
            self.rate.of = Some((lyric.clone(), self.account()));
        }
        here
    }

    /// Send `value`, and after it whatever was clicked meanwhile. `before` is what the service last
    /// said.
    fn send_vote(&mut self, lyric: Lyric, value: i64, before: LyricState, cx: &mut Context<Self>) {
        self.rate.sending = Some(lyric.clone());
        self.rate.writing += 1;
        let (st, id) = (self.state.clone(), lyric.0.clone());
        let job = limusic_core::rt::spawn(async move { limusic::vote(&st, &id, value).await });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                if this.rate.sending.as_ref() == Some(&lyric) {
                    this.rate.sending = None;
                }
                let here = this.written(&lyric, got.as_ref().err().map(String::as_str));
                match got {
                    Ok(v) if here => {
                        let said =
                            LyricState { up: v.up, down: v.down, my_vote: v.my_vote, ..before };
                        let wanted = match &this.rate.votes {
                            Votes::Live(s) => s.my_vote,
                            _ => value,
                        };
                        this.rate.votes = Votes::Live(with_vote(&said, wanted));
                        if wanted != value {
                            this.send_vote(lyric, wanted, said, cx);
                        }
                    }
                    Ok(_) => {}
                    Err(code) => {
                        if here {
                            this.rate.votes = match code.as_str() {
                                // The service knows better whose lyric this is.
                                "own" => Votes::Live(LyricState { own: true, ..before }),
                                "not_found" => Votes::None,
                                _ => Votes::Live(before),
                            };
                        }
                        toast::error(cx, t(error_key(&code)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Reported at once; a refusal opens the form again as it was left.
    fn send_report(&mut self, cx: &mut Context<Self>) {
        let (Some(reason), Some((lyric, _)), true) =
            (self.rate.reason, self.rate.of.clone(), self.rate.form)
        else {
            return;
        };
        self.rate.form = false;
        self.rate.writing += 1;
        cx.default_global::<Reported>().0.insert(lyric.clone());
        let note = self.rate.note.read(cx).value().trim().to_owned();
        let (st, id) = (self.state.clone(), lyric.0.clone());
        let job =
            limusic_core::rt::spawn(
                async move { limusic::report(&st, &id, reason, Some(note)).await },
            );
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update(cx, |this, cx| {
                let here = this.written(&lyric, got.as_ref().err().map(String::as_str));
                match got {
                    Ok(()) => {}
                    Err(code) => {
                        cx.default_global::<Reported>().0.remove(&lyric);
                        if here && code == "not_found" {
                            this.rate.votes = Votes::None;
                        } else if here {
                            this.rate.form = true;
                        }
                        toast::error(cx, t(error_key(&code)));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The picker's rating row, with the report form under it while that is open. Nothing for
    /// lyrics Limusic does not have.
    pub(super) fn rate_rows(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let border = theme.border;
        let s = match &self.rate.votes {
            Votes::Live(s) => s.clone(),
            Votes::Loading => {
                // Held in place, so the row does not grow when the counts land.
                let bar = div()
                    .w(px(112.))
                    .h(px(30.))
                    .flex_none()
                    .rounded(theme::radius_4xl())
                    .bg(theme.muted)
                    .into_any_element();
                let row =
                    setting_row("StarIcon", t("lyrics.rate"), Some(t("lyrics.rate_hint")), bar, cx);
                return Some(row.border_t_1().border_color(border).into_any_element());
            }
            Votes::None | Votes::Failed => return None,
        };
        let lyric = self.rate.of.as_ref().map(|(l, _)| l);
        let reported =
            lyric.is_some_and(|l| cx.try_global::<Reported>().is_some_and(|r| r.0.contains(l)));
        // The author sees the counts; the service takes no vote or report on one's own work.
        let hint = if s.own {
            "lyrics.feedback_own"
        } else if reported {
            "lyrics.reported"
        } else {
            "lyrics.rate_hint"
        };
        let weak = cx.entity().downgrade();
        let thumb = |side: i64, n: i64| {
            let (id, name, filled, label) = match side {
                1 => ("lyrics-vote-up", "ThumbsUpIcon", "ThumbsUpIconFill", "lyrics.vote_up"),
                _ => {
                    ("lyrics-vote-down", "ThumbsDownIcon", "ThumbsDownIconFill", "lyrics.vote_down")
                }
            };
            let mine = s.my_vote == side;
            let weak = weak.clone();
            segment(
                id,
                if mine { filled } else { name },
                Some(n),
                t(label),
                mine,
                s.own,
                move |_, cx| {
                    let _ = weak.update(cx, |f, cx| f.vote(side, cx));
                },
            )
        };
        let flag = (!s.own && !reported).then(|| {
            let weak = weak.clone();
            segment(
                "lyrics-report",
                "Flag02Icon",
                None,
                t("lyrics.report"),
                self.rate.form,
                false,
                move |_, cx| {
                    let _ = weak.update(cx, |f, cx| {
                        f.rate.form = !f.rate.form;
                        cx.notify();
                    });
                },
            )
        });
        let control = div()
            .flex()
            .flex_none()
            .items_center()
            .rounded(theme::radius_4xl())
            .border_1()
            .border_color(border)
            .bg(theme.muted.opacity(0.4))
            .child(thumb(1, s.up))
            .child(thumb(-1, s.down))
            .children(flag)
            .into_any_element();
        let row = setting_row("StarIcon", t("lyrics.rate"), Some(t(hint)), control, cx);
        Some(
            div()
                .flex_none()
                .border_t_1()
                .border_color(border)
                .child(row)
                .when(self.rate.form, |d| d.child(self.report_form(cx)))
                .into_any_element(),
        )
    }

    fn report_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, primary, border) = (theme.muted_foreground, theme.primary, theme.border);
        let on_primary = theme.primary_foreground;
        let chosen = self.rate.reason;
        let reasons = REASONS.map(|(id, label)| {
            let on = chosen == Some(id);
            let weak = cx.entity().downgrade();
            motion::hovered(SharedString::from(id), move |h, _, cx| {
                let theme = cx.theme();
                let rest = if on { theme.primary.opacity(0.08) } else { theme.transparent };
                let el = div()
                    .id(SharedString::from(id))
                    .h_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(theme::radius_lg())
                    .border_1()
                    .border_color(if on { primary.opacity(0.6) } else { border })
                    .bg(if on { rest } else { theme.muted.opacity(0.6 * h.t) })
                    .px(px(10.))
                    .py_2()
                    .text_xs()
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |f, cx| {
                            f.rate.reason = Some(id);
                            cx.notify();
                        });
                    })
                    .child(
                        div()
                            .size(px(14.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_2()
                            .border_color(if on { primary } else { muted.opacity(0.4) })
                            .when(on, |d| d.child(div().size(px(6.)).rounded_full().bg(primary))),
                    )
                    .child(div().flex_1().min_w_0().child(t(label)));
                h.track(el).into_any_element()
            })
        });
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px_4()
            .pb(px(14.))
            .child(div().text_xs().font_weight(FontWeight::MEDIUM).child(t("lyrics.report_title")))
            .child(div().grid().grid_cols(2).gap_1p5().children(reasons))
            .child(
                Input::new(&self.rate.note).rounded(theme::radius_4xl()).min_h(px(32.)).text_sm(),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("lyrics-report-cancel")
                            .ghost()
                            .px_3()
                            .label(t("common.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.rate.form = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        button("lyrics-report-send")
                            .primary()
                            .px_3()
                            .disabled(chosen.is_none())
                            .when(chosen.is_none(), |b| b.cursor_default())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(icon("Flag02Icon").size(px(14.)).text_color(on_primary))
                                    .child(t("lyrics.report_send")),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.send_report(cx))),
                    ),
            )
    }
}

/// One button of the votes' pill: `on` in the primary, `dead` for the lyric's own author.
fn segment(
    id: &'static str,
    name: &'static str,
    count: Option<i64>,
    label: String,
    on: bool,
    dead: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    motion::hovered(id, move |h, _, cx| {
        let theme = cx.theme();
        let ht = if dead { 0. } else { h.t };
        let fg = match on {
            true => theme.primary,
            false => motion::mix(theme.muted_foreground, theme.foreground, ht),
        };
        let bg = match on {
            true => theme.primary.opacity(0.12),
            false => theme.foreground.opacity(0.1 * ht),
        };
        let el = div()
            .id(id)
            .h_7()
            .min_w_8()
            .px_2()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap_1p5()
            .rounded(theme::radius_4xl())
            .bg(bg)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .when(!dead, |d| d.cursor_pointer().on_click(move |_, window, cx| on_click(window, cx)))
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
            .child(icon(name).size(px(14.)).text_color(fg))
            .children(count.map(|n| n.to_string()));
        h.track(el).into_any_element()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vote_moves_the_counts_and_the_same_thumb_takes_it_back() {
        let s = LyricState { revision: 7, up: 4, down: 1, my_vote: 0, own: false };
        let up = with_vote(&s, next_vote(s.my_vote, 1));
        assert_eq!((up.up, up.down, up.my_vote), (5, 1, 1));
        let down = with_vote(&up, next_vote(up.my_vote, -1));
        assert_eq!((down.up, down.down, down.my_vote), (4, 2, -1));
        assert_eq!(with_vote(&down, next_vote(down.my_vote, -1)), s);
        // The service's counts already hold this account's vote: the same vote changes nothing.
        assert_eq!(with_vote(&down, -1), down);
    }

    #[test]
    fn every_refusal_and_reason_has_its_words() {
        let codes = ["own", "not_found", "rate_limited", "banned", "unavailable"];
        let words: HashSet<_> = codes.iter().map(|c| error_key(c)).collect();
        assert_eq!(words.len(), codes.len());
        for key in words.into_iter().chain(REASONS.map(|(_, k)| k)) {
            assert_ne!(t(key), key, "{key} is not in en.json");
        }
    }
}
