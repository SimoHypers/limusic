//! Small pieces every view draws with: icons, covers, buttons, sliders, times.

use gpui::{
    div, img, prelude::*, px, relative, svg, AnyElement, App, ClickEvent, Div, Entity, Hsla,
    MouseButton, Pixels, SharedString, SharedUri, Stateful, Window,
};
use gpui_base::{Slider, SliderIndicator, SliderThumb, SliderTrack};
use gpui_component::slider::SliderState;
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

/// m:ss, or h:mm:ss from an hour; 0:00 for nothing yet.
pub(super) fn clock(secs: f64) -> String {
    let s = if secs.is_finite() { secs.max(0.) as u64 } else { 0 };
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// The app's logo on a muted square, where a song has no art (`LogoMark` in the web UI).
pub(super) fn placeholder(side: Pixels, radius: Pixels, cx: &App) -> Div {
    let theme = cx.theme();
    logo_square(side, radius, theme.muted, theme.muted_foreground)
}

fn logo_square(side: Pixels, radius: Pixels, bg: Hsla, fg: Hsla) -> Div {
    div()
        .size(side)
        .flex_none()
        .rounded(radius)
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .child(icon("LogoMark").size(side * 0.75).text_color(fg.opacity(0.2)))
}

/// The cover of a song at `side`, asked for at `want` px, or the placeholder.
pub(super) fn cover(song: &SongItem, side: f32, radius: Pixels, want: u32, cx: &App) -> AnyElement {
    let (bg, fg) = (cx.theme().muted, cx.theme().muted_foreground);
    match song.thumbnail.as_deref().filter(|u| u.starts_with("http")) {
        // A download that fails (Google's CDN resets the odd one) shows the placeholder, not a hole.
        Some(url) => img(SharedUri::from(thumb(url, want)))
            .size(px(side))
            .flex_none()
            .rounded(radius)
            .object_fit(gpui::ObjectFit::Cover)
            .with_fallback(move || logo_square(px(side), radius, bg, fg).into_any_element())
            .into_any_element(),
        None => placeholder(px(side), radius, cx).into_any_element(),
    }
}

/// A round icon button (the web UI's ghost `icon-sm`): a wash on hover, a tooltip saying what it
/// does. It keeps its click (and the press before it) to itself, so the bar under it does not
/// also take it.
pub(super) fn icon_button(
    id: impl Into<gpui::ElementId>,
    name: &str,
    icon_px: f32,
    label: String,
    color: Hsla,
    cx: &App,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let hover = cx.theme().muted.opacity(0.5);
    bare_icon_button(id, name, icon_px, label, color, on_click).hover(move |s| s.bg(hover))
}

/// [`icon_button`] without its hover wash, for a caller that sets its own: GPUI allows one.
pub(super) fn bare_icon_button(
    id: impl Into<gpui::ElementId>,
    name: &str,
    icon_px: f32,
    label: String,
    color: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(32.))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |ev, window, cx| {
            cx.stop_propagation();
            on_click(ev, window, cx)
        })
        .child(icon(name).size(px(icon_px)).text_color(color))
}

/// The app's range input (`input.range` in layout.css): a 4px track filled with the primary color
/// up to the value, a 12px thumb that shows only on hover. Holds its presses, like a button.
pub(super) fn range(
    id: &'static str,
    state: &Entity<SliderState>,
    disabled: bool,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (fill, rest) = (theme.primary, theme.muted);
    let pct = state.read(cx).percentage().end;
    div()
        .flex_1()
        .min_w_0()
        .h(px(16.))
        .group(id)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Slider::new(state)
                .disabled(disabled)
                .size_full()
                .flex()
                .items_center()
                .when(!disabled, |s| s.cursor_pointer())
                .child(
                    SliderTrack::new(state)
                        .disabled(disabled)
                        .w_full()
                        .h_full()
                        .flex()
                        .items_center()
                        .child(
                            SliderIndicator::new(state)
                                .relative()
                                .w_full()
                                .h(px(4.))
                                .rounded_full()
                                .bg(rest)
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .h_full()
                                        .w(relative(pct))
                                        .rounded_full()
                                        .bg(fill),
                                )
                                .when(!disabled, |d| {
                                    d.child(
                                        SliderThumb::new(state)
                                            .absolute()
                                            .top(px(-4.))
                                            .left(relative(pct))
                                            .ml(px(-6.))
                                            .size(px(12.))
                                            .rounded_full()
                                            .bg(fill)
                                            .invisible()
                                            .group_hover(id, |s| s.visible()),
                                    )
                                }),
                        ),
                ),
        )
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
        assert_eq!(clock(f64::NAN), "0:00");
    }
}
