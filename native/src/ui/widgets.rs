//! Small pieces every view draws with: icons, covers, buttons, times.

use gpui::{
    div, img, prelude::*, px, svg, AnyElement, App, ClickEvent, Hsla, SharedString, SharedUri,
    Window,
};
use gpui_component::ActiveTheme as _;
use innertube::SongItem;

pub(super) fn icon(name: &str) -> gpui::Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).flex_none()
}

/// Google's art at `px`, as the web UI's `thumb()` asks for it: `=w<n>-h<n>` or `=s<n>`.
pub(super) fn thumb(url: &str, px: u32) -> String {
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    if let Some(at) = url.find("=w") {
        let rest = &url[at + 2..];
        let w = digits(rest);
        if w > 0 && rest[w..].starts_with("-h") {
            let h = digits(&rest[w + 2..]);
            if h > 0 {
                return format!("{}=w{px}-h{px}{}", &url[..at], &rest[w + 2 + h..]);
            }
        }
    }
    if let Some(at) = url.find("=s") {
        let rest = &url[at + 2..];
        let n = digits(rest);
        if n > 0 {
            return format!("{}=s{px}{}", &url[..at], &rest[n..]);
        }
    }
    url.to_owned()
}

/// m:ss, or h:mm:ss from an hour.
pub(super) fn clock(secs: f64) -> String {
    let s = secs.max(0.) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The cover of a song, or a note where it has none.
pub(super) fn cover(song: &SongItem, side: f32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let frame = div()
        .size(px(side))
        .flex_none()
        .rounded_md()
        .overflow_hidden()
        .bg(theme.muted)
        .flex()
        .items_center()
        .justify_center();
    match song.thumbnail.as_deref().filter(|u| u.starts_with("http")) {
        Some(url) => {
            frame.child(img(SharedUri::from(thumb(url, 120))).size_full()).into_any_element()
        }
        None => frame
            .child(icon("MusicNote01Icon").size(px(side * 0.4)).text_color(theme.muted_foreground))
            .into_any_element(),
    }
}

/// An icon button: round hover wash, a tooltip with what it does.
pub(super) fn icon_button(
    id: impl Into<gpui::ElementId>,
    name: &str,
    label: String,
    color: Hsla,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hover = cx.theme().muted;
    div()
        .id(id)
        .size(px(32.))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
        })
        .on_click(on_click)
        .child(icon(name).size(px(20.)).text_color(color))
}

#[cfg(test)]
mod tests {
    use super::{clock, thumb};

    #[test]
    fn thumb_resizes_google_art_only() {
        assert_eq!(
            thumb("https://lh3.x/a=w60-h60-l90-rj", 120),
            "https://lh3.x/a=w120-h120-l90-rj"
        );
        assert_eq!(thumb("https://yt3.x/a=s88-c-k", 120), "https://yt3.x/a=s120-c-k");
        assert_eq!(
            thumb("https://i.ytimg.com/vi/x/hq.jpg", 120),
            "https://i.ytimg.com/vi/x/hq.jpg"
        );
        assert_eq!(clock(125.9), "2:05");
        assert_eq!(clock(3725.), "1:02:05");
    }
}
