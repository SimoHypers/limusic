//! Toasts, through the kit's notifications (its stack, hover pause and slide), in a face of our
//! own: the kind's icon on a tinted disc, the card lit from that side in the kind's colour. The
//! web UI's `toast` (`player.svelte.ts`).

use std::rc::Rc;

use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, px, AnyElement, App, FontWeight, Hsla,
    SharedString,
};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, Theme, WindowExt as _};

use limusic_core::orchestrator::NOT_OFFERED;

use crate::i18n::{engine, t, tf};

/// The air between the toast and the player bar's card, or the window's foot when nothing plays.
const AIR: f32 = 12.;

#[derive(Clone, Copy)]
enum Kind {
    Info,
    Success,
    Error,
}

pub fn error(cx: &mut App, msg: impl AsRef<str>) {
    show(cx, Kind::Error, words(msg.as_ref()).into());
}

/// `raw` in the listener's language where we know it: a dead connection, YouTube answering with an
/// error, or audio servers that stay silent while the rest of YouTube answers (the engine's
/// `ResolveError::StreamsUnreachable`).
pub(super) fn words(raw: &str) -> String {
    if raw.contains("audio servers did not answer") {
        return t("errors.streams_unreachable");
    }
    if raw.contains(NOT_OFFERED) {
        return t("errors.not_offered");
    }
    if let Some((at, code)) = youtube_answered(raw) {
        let key = match code {
            404 | 410 => "errors.gone",
            500.. => "errors.youtube_down",
            _ => "errors.refused",
        };
        return instead(&raw[..at], &tf(key, &[("code", &code.to_string())]));
    }
    let said = engine(raw);
    friendly(said.as_deref().unwrap_or(raw), &t("errors.unreachable"))
}

/// What the engine says happened by itself: a song it skipped, a hint about a room.
pub fn notice(cx: &mut App, msg: &str) {
    info(cx, notice_words(msg));
}

fn notice_words(msg: &str) -> String {
    match msg.strip_prefix(&format!("Skipped ({NOT_OFFERED}): ")) {
        Some(title) => tf("errors.not_offered_skip", &[("title", title)]),
        None => engine(msg).unwrap_or_else(|| msg.to_owned()),
    }
}

pub fn success(cx: &mut App, msg: impl Into<SharedString>) {
    show(cx, Kind::Success, msg.into());
}

pub fn info(cx: &mut App, msg: impl Into<SharedString>) {
    show(cx, Kind::Info, msg.into());
}

/// A success with a link the listener may want to follow (a form to report something on): a small
/// button that opens `url` and closes the toast, which still hides by itself.
pub fn success_link(cx: &mut App, msg: impl Into<SharedString>, label: String, url: &'static str) {
    show_with(
        cx,
        Kind::Success,
        msg.into(),
        Some((label, Rc::new(move |cx| cx.open_url(url)))),
        None,
    );
}

/// A success that can be taken back, or taken further: a small button that does `go`.
pub(super) fn success_with(
    cx: &mut App,
    msg: impl Into<SharedString>,
    label: String,
    go: impl Fn(&mut App) + 'static,
) {
    show_with(cx, Kind::Success, msg.into(), Some((label, Rc::new(go))), None);
}

/// Something a friend sent: their face where the kind's icon goes.
pub(super) fn from_friend(cx: &mut App, art: Art, msg: String, action: Option<Action>) {
    show_with(cx, Kind::Info, msg.into(), action, Some(art));
}

/// A toast's button: its label and what it does.
pub(super) type Action = (String, Rc<dyn Fn(&mut App)>);
/// What stands in the icon's place.
pub(super) type Art = Rc<dyn Fn(&App) -> AnyElement>;

fn show(cx: &mut App, kind: Kind, msg: SharedString) {
    show_with(cx, kind, msg, None, None);
}

fn show_with(
    cx: &mut App,
    kind: Kind,
    msg: SharedString,
    action: Option<Action>,
    art: Option<Art>,
) {
    // Deferred: a click handler runs while its window is being updated, and an update of the same
    // window from inside it fails.
    cx.defer(move |cx| {
        // Just above the player bar's card (D72), read as each toast comes.
        // shortcut: a toast already up keeps its place if the card or the update banner comes or
        // goes under it, and it can cover the selection bar; move both with the card if that turns
        // out to bother anyone.
        // Over the update banner while it is up, as the web stacks them.
        Theme::global_mut(cx).notification.margins.bottom =
            px(super::window_foot(cx) + super::updates::lift(cx) + AIR);
        // The main window's: the mini player's has no kit root to show them, nor any place to.
        if let Some(w) = cx.try_global::<super::Main>().and_then(|m| m.window) {
            let note = note(kind, msg, art, cx).when_some(action, |n, (label, go)| {
                n.action(move |_, _, cx| {
                    let (me, go) = (cx.entity(), go.clone());
                    super::widgets::button("toast-link").outline().label(label.clone()).on_click(
                        move |_, window, cx| {
                            go(cx);
                            me.update(cx, |n, cx| n.dismiss(window, cx));
                        },
                    )
                })
                // `action` turns hiding off: this one is a passing offer, not a question.
                .autohide(true)
            });
            // Untyped: a typed handle's update holds the kit root, which the notification reads.
            let w = gpui::AnyWindowHandle::from(w);
            let _ = w.update(cx, |_, window, cx| window.push_notification(note, cx));
        }
    });
}

fn note(kind: Kind, msg: SharedString, art: Option<Art>, cx: &App) -> Notification {
    let theme = cx.theme();
    // Opaque: it floats over covers and the player bar (D47).
    let base = Hsla { a: 1., ..theme.popover };
    let ink = ink(kind, cx);
    Notification::new()
        .content(move |_, _, cx| face(kind, &msg, art.as_ref(), cx).into_any_element())
        .rounded(crate::theme::radius_xl())
        .border_color(theme.border.blend(ink.opacity(0.25)))
        .bg(linear_gradient(
            90.,
            linear_color_stop(base.blend(ink.opacity(0.14)), 0.),
            linear_color_stop(base, 0.55),
        ))
        .py_3()
        .pl_3()
        .pr_4()
}

/// The kind's colour: the web's icon colours (success in primary, a notice in muted text).
fn ink(kind: Kind, cx: &App) -> Hsla {
    let theme = cx.theme();
    match kind {
        Kind::Info => theme.foreground,
        Kind::Success => theme.success,
        Kind::Error => theme.danger,
    }
}

fn face(kind: Kind, msg: &SharedString, art: Option<&Art>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let ink = ink(kind, cx);
    let glyph = match kind {
        Kind::Info => "InformationCircleIcon",
        Kind::Success => "CheckmarkCircle02Icon",
        Kind::Error => "AlertCircleIcon",
    };
    div()
        .flex()
        .items_center()
        .gap_3()
        // Room for the kit's close button, which shows over the top right on hover.
        .pr_5()
        .child(match art {
            Some(art) => art(cx),
            None => div()
                .flex_none()
                .size(px(32.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(ink.opacity(0.16))
                .child(super::widgets::icon(glyph).size(px(18.)).text_color(ink))
                .into_any_element(),
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.foreground)
                .line_clamp(3)
                .child(msg.clone()),
        )
}

/// The web UI's `friendlyNetError` (`neterr.ts`): a dead connection reads as `offline`, keeping
/// whatever the caller put before the transport's words. Anything else passes through untouched,
/// so a real error can still be copied into an issue.
pub(super) fn friendly(raw: &str, offline: &str) -> String {
    let Some(at) = net_at(raw) else { return raw.to_owned() };
    instead(&raw[..at], offline)
}

/// `said` for the transport's words, after what the caller put before them in `head`.
fn instead(head: &str, said: &str) -> String {
    // The transport's own `http: ` / `json: ` prefix goes with it.
    let head = head.trim_end();
    let head = head.strip_suffix("http:").or_else(|| head.strip_suffix("json:")).unwrap_or(head);
    match head.trim() {
        "" => said.to_owned(),
        head => format!("{head} {said}"),
    }
}

/// An error status YouTube answered with, and where the transport's words for it start. Only
/// YouTube's: another service's (an update, a scrobbler) is not YouTube Music being down.
fn youtube_answered(raw: &str) -> Option<(usize, u16)> {
    let at = raw.find("HTTP status ")?;
    let (_, rest) = raw[at..].split_once('(')?;
    let code = rest.get(..3)?.parse().ok()?;
    rest.contains("for url (https://music.youtube.com/").then_some((at, code))
}

/// A dead connection, rather than a refusal (`isUnreachable` in `neterr.ts`).
pub fn is_unreachable(raw: &str) -> bool {
    net_at(raw).is_some()
}

/// Where the transport's words for a dead connection start in `raw`.
fn net_at(raw: &str) -> Option<usize> {
    const NET: &[&str] = &[
        "error sending request",
        "request or response body error",
        "error trying to connect",
        "dns error",
        "failed to lookup address",
        "connection refused",
        "connection reset",
        "connection closed",
        "network is unreachable",
        "no route to host",
        "operation timed out",
        "could not reach youtube",
    ];
    let lower = raw.to_ascii_lowercase(); // same byte offsets as `raw`
    NET.iter().filter_map(|n| lower.find(n)).min()
}

#[cfg(test)]
mod tests {
    use super::{friendly, is_unreachable, notice_words, words, NOT_OFFERED};
    use crate::i18n::{t, tf};
    use limusic_core::orchestrator::ResolveError;

    const OFF: &str = "Offline.";

    #[test]
    fn network_failures_read_as_one_sentence() {
        let req =
            "http: error sending request for url (https://music.youtube.com/youtubei/v1/browse)";
        assert_eq!(friendly(req, OFF), OFF);
        assert_eq!(
            friendly("could not reach YouTube. Check your connection (no client answered)", OFF),
            OFF
        );
        assert_eq!(
            friendly(&format!("Couldn't sort this playlist: {req}"), OFF),
            "Couldn't sort this playlist: Offline."
        );
        assert_eq!(friendly("Sign in first to use this.", OFF), "Sign in first to use this.");
    }

    #[test]
    fn an_error_youtube_answers_with_is_said_in_words() {
        // As reqwest words them.
        let raw = |kind: &str, host: &str| {
            format!(
                "http: HTTP status {kind} for url (https://{host}/youtubei/v1/browse?prettyPrint=false)"
            )
        };
        let ytm = "music.youtube.com";
        let gone = raw("client error (404 Not Found)", ytm);
        let down = raw("server error (503 Service Unavailable)", ytm);
        let busy = raw("client error (429 Too Many Requests)", ytm);
        let says = |key, code: &str| tf(key, &[("code", code)]);
        assert_eq!(words(&gone), says("errors.gone", "404"));
        assert_eq!(words(&down), says("errors.youtube_down", "503"));
        assert_eq!(words(&busy), says("errors.refused", "429"));
        assert!(words(&busy).contains("429") && !words(&busy).contains("http"));
        assert_eq!(
            words(&format!("Couldn't sort this playlist: {down}")),
            format!("Couldn't sort this playlist: {}", words(&down))
        );
        let other = raw("server error (500 Internal Server Error)", "api.github.com");
        assert_eq!(words(&other), other, "another service is not YouTube");
    }

    /// The engine's outages are told in the listener's words, and not as each other: with only the
    /// audio servers out of reach, "can't reach YouTube Music" is untrue on a page that just loaded.
    #[test]
    fn the_engines_outages_are_recognised() {
        let says = |e: ResolveError| words(&e.to_string());
        let id = || "dQw4w9WgXcQ".to_owned();
        assert_eq!(says(ResolveError::Unreachable(id())), t("errors.unreachable"));
        for e in [ResolveError::StreamsUnreachable(id()), ResolveError::StreamSilent(id())] {
            assert_eq!(says(e), t("errors.streams_unreachable"));
        }
        assert_ne!(t("errors.streams_unreachable"), "errors.streams_unreachable");
    }

    #[test]
    fn a_country_without_youtube_music_is_said_in_our_words() {
        let e = ResolveError::NotOffered("abc".into()).to_string();
        assert_eq!(words(&e), t("errors.not_offered"));
        assert!(!is_unreachable(&e));
        // As `emit_skip` writes it.
        let skipped = notice_words(&format!("Skipped ({NOT_OFFERED}): Song"));
        assert_eq!(skipped, tf("errors.not_offered_skip", &[("title", "Song")]));
        assert!(skipped.contains("Song"));
        assert_eq!(notice_words("Skipped (unavailable): Song"), "Skipped (unavailable): Song");
    }
}
