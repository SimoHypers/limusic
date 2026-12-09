//! Toasts, through the kit's notifications: the web UI's `toast` (`player.svelte.ts`).

use gpui::{App, SharedString};
use gpui_component::notification::Notification;
use gpui_component::WindowExt as _;

use crate::i18n::t;

pub fn error(cx: &mut App, msg: impl AsRef<str>) {
    show(cx, Notification::error(friendly(msg.as_ref(), &t("errors.unreachable"))));
}

pub fn success(cx: &mut App, msg: impl Into<SharedString>) {
    show(cx, Notification::success(msg));
}

pub fn info(cx: &mut App, msg: impl Into<SharedString>) {
    show(cx, Notification::info(msg));
}

fn show(cx: &mut App, note: Notification) {
    // Deferred: a click handler runs while its window is being updated, and an update of the same
    // window from inside it fails.
    cx.defer(move |cx| {
        // The main window's: the mini player's has no kit root to show them, nor any place to.
        if let Some(w) = cx.try_global::<super::Main>().and_then(|m| m.window) {
            // Untyped: a typed handle's update holds the kit root, which the notification reads.
            let w = gpui::AnyWindowHandle::from(w);
            let _ = w.update(cx, |_, window, cx| window.push_notification(note, cx));
        }
    });
}

/// The web UI's `friendlyNetError` (`neterr.ts`): a dead connection reads as `offline`, keeping
/// whatever the caller put before the transport's words. Anything else passes through untouched,
/// so a real error can still be copied into an issue.
fn friendly(raw: &str, offline: &str) -> String {
    let Some(at) = net_at(raw) else { return raw.to_owned() };
    // The transport's own `http: ` / `json: ` prefix goes with it.
    let head = raw[..at].trim_end();
    let head = head.strip_suffix("http:").or_else(|| head.strip_suffix("json:")).unwrap_or(head);
    match head.trim() {
        "" => offline.to_owned(),
        head => format!("{head} {offline}"),
    }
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
    use super::friendly;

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
}
