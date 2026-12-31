//! Home's artist cards (D68): the lineup of the artists played most, as photo posters, and the
//! editorial card, an artist's photograph with their newest release on its corner.

use super::super::widgets::zoomed;
use super::*;
use gpui::Bounds;

/// A lineup poster's narrowest and widest. Past the widest the headliner takes what is left; under
/// the narrowest the last artist is left out.
const MIN_W: f32 = 150.;
const MAX_W: f32 = 250.;

/// An artist in the lineup.
pub struct Poster {
    /// The artist as a card: `kind` "artist", their channel, the name, and their round photograph
    /// in `thumbnail` when their page has one (most have only the banner).
    pub item: BrowseItem,
    /// Their page's banner, the headliner's picture.
    pub banner: Option<String>,
    /// What is under the name ("42 plays · 2 hr 10 min").
    pub line: String,
}

/// Home's lineup (D68): the artists heard most, ranked from the left, each a poster of their own
/// photograph, #1 a headliner two posters wide. Under the pointer the photograph drifts closer. The
/// row fills the page's width and
/// never pages: the posters share it, the headliner takes what they leave past `MAX_W`, and one
/// that would come out under `MIN_W` is left out.
pub fn lineup(
    key: &str,
    title: String,
    posters: &[Poster],
    more: Option<More>,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let room = super::super::detail::page_width(window, cx) - 2. * PAD;
    let mut n = posters.len();
    let mut w = 0.;
    while n > 0 {
        w = (room - n as f32 * GAP) / (n + 1) as f32;
        // Down to two: a poster any narrower than `MIN_W` cannot hold a name.
        if w >= MIN_W || n <= 2 {
            break;
        }
        n -= 1;
    }
    let w = w.min(MAX_W).floor();
    let h = (w * 4. / 3.).round();
    let head = (room - n.saturating_sub(1) as f32 * (w + GAP)).floor();
    let cells: Vec<AnyElement> = posters[..n]
        .iter()
        .enumerate()
        .map(|(i, p)| {
            // The headliner's frame is wide, as a banner is; a poster's is tall, as a face is. The
            // other picture stands in once the first has failed, not while it loads.
            let banner = p.banner.as_deref().map(|b| wide(b, 1080));
            let face = p.item.thumbnail.as_deref().map(|a| thumb(a, 480));
            let (first, then) = if i == 0 { (banner, face) } else { (face, banner) };
            let art = match first.map(|u| picture(u, window, cx)) {
                Some(Some(Some(art))) => Some(art),
                Some(None) => None,
                _ => then.and_then(|u| picture(u, window, cx).flatten()),
            };
            let id = ElementId::from(SharedString::from(format!("{key}-{i}")));
            let line = SharedString::from(p.line.clone());
            let width = if i == 0 { head } else { w };
            surface(&p.item, id, cx, move |item, id, look, live, _, cx| {
                poster_face(item, &line, i + 1, width, h, art.clone(), id, look, live, cx)
            })
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .child(seeded_heading(title, None, more.as_ref(), None, cx).px_6())
        .child(div().flex().gap(px(GAP)).px(px(PAD)).pb_2().children(cells))
}

#[allow(clippy::too_many_arguments)]
fn poster_face(
    item: &BrowseItem,
    line: &SharedString,
    rank: usize,
    w: f32,
    h: f32,
    art: Option<Arc<RenderImage>>,
    id: &ElementId,
    look: Look,
    live: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, fg) = (theme.background, theme.foreground);
    let (radius, white, black) = (theme::radius_2xl(), gpui::white(), gpui::black());
    let head = rank == 1;
    let zoom = 1. + 0.05 * look.zoom;
    let top = linear_gradient(
        180.,
        linear_color_stop(black.opacity(0.4), 0.),
        linear_color_stop(black.opacity(0.), 0.35),
    );
    let foot = linear_gradient(
        180.,
        linear_color_stop(black.opacity(0.), 0.4),
        linear_color_stop(black.opacity(0.8), 1.),
    );
    let size = if head { 64. } else { 44. };
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .rounded(radius)
        // Opaque, so the hover layer's copy covers the poster under it.
        .bg(theme.muted)
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .children(art.map(|art| layer(art, radius, zoom)))
        .child(div().absolute().top_0().left_0().size_full().rounded(radius).bg(top))
        .child(div().absolute().top_0().left_0().size_full().rounded(radius).bg(foot))
        .child(
            div()
                .absolute()
                .top_3()
                .left_4()
                .font_family(theme::heading())
                .text_size(px(size))
                .line_height(px(size))
                .font_weight(FontWeight::BOLD)
                .text_color(white.opacity(0.92))
                .child(rank.to_string()),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .when(head, |d| d.p_5())
                .when(!head, |d| d.p_4())
                .min_w_0()
                .child(
                    div()
                        .font_family(theme::heading())
                        .when(head, |d| d.text_3xl())
                        .when(!head, |d| d.text_lg())
                        .font_weight(FontWeight::BOLD)
                        .line_clamp(2)
                        .text_color(white)
                        .child(item.title.clone()),
                )
                .child(
                    div()
                        .mt_0p5()
                        .when(head, |d| d.text_sm())
                        .when(!head, |d| d.text_xs())
                        .truncate()
                        .text_color(white.opacity(0.75))
                        .child(line.clone()),
                ),
        )
        .child(more_spot(id, live, look.t, 8., 8., bg.opacity(0.9), fg))
        .child(hairline(radius, white))
}

/// The picture at `url`: `None` while it loads, `Some(None)` once it has failed (D51).
fn picture(url: String, window: &mut Window, cx: &mut App) -> Option<Option<Arc<RenderImage>>> {
    motion::resolve(&Some(super::super::covers::net(url)), window, cx)
}

/// What an editorial card has behind its words: the artist's photograph, or, without one, the
/// release cover itself, sharp. Its blurred aura read as mud (maintainer, 2026-12-14).
#[derive(Clone)]
pub(super) enum Shot {
    Photo(Arc<RenderImage>),
    Loading,
}

/// `item`'s editorial picture, read in the render that draws it (D51).
pub(super) fn shot(
    item: &BrowseItem,
    story: Option<&Story>,
    window: &mut Window,
    cx: &mut App,
) -> Shot {
    let net = |url: &str| super::super::covers::net(wide(url, 1080));
    let photo = story.and_then(|s| s.photo.as_deref()).map(net);
    // A playlist's own cover is a file on this disk.
    let cover = match item.thumbnail.as_deref() {
        Some(url) if url.starts_with("http") => Some(net(url)),
        _ => {
            let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
            super::super::widgets::cover_src(&song, 1080)
        }
    };
    // A photograph that failed falls back to the cover.
    for src in [photo, cover].into_iter().flatten() {
        match motion::resolve(&Some(src), window, cx) {
            Some(Some(art)) => return Shot::Photo(art),
            None => return Shot::Loading,
            Some(None) => {}
        }
    }
    Shot::Loading
}

/// [`shot`]'s picture once it is here, for a card drawn outside a shelf.
pub(in crate::ui) fn picture_of(
    item: &BrowseItem,
    story: Option<&Story>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    match shot(item, story, window, cx) {
        Shot::Photo(art) => Some(art),
        Shot::Loading => None,
    }
}

/// An editorial card (D68), as music stores run them: the artist's photograph filling a wide card,
/// the cover of their newest release on its bottom right corner, and at the bottom left what it is
/// (`kicker`), its title and the artist. The card opens the release; its cover plays it.
pub(super) fn feature(
    item: &BrowseItem,
    kicker: String,
    shot: Shot,
    w: f32,
    id: ElementId,
    cx: &App,
) -> AnyElement {
    let kicker = SharedString::from(kicker);
    surface(item, id, cx, move |item, id, look, live, on, cx| {
        feature_face(item, &kicker, shot.clone(), w, id, look, live, on, cx)
    })
}

#[allow(clippy::too_many_arguments)]
fn feature_face(
    item: &BrowseItem,
    kicker: &SharedString,
    shot: Shot,
    w: f32,
    id: &ElementId,
    look: Look,
    live: bool,
    on: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let (bg, fg, primary) = (theme.background, theme.foreground, theme.primary);
    let (radius, inner, white, black) =
        (theme::radius_2xl(), theme::radius_lg(), gpui::white(), gpui::black());
    let h = (w * FEATURE_H / FEATURE_W).round();
    let side = (h * 0.34).round();
    let backdrop = match shot {
        Shot::Photo(art) => Some(layer(art, radius, 1. + 0.05 * look.zoom)),
        Shot::Loading => None,
    };
    let scrim = linear_gradient(
        180.,
        linear_color_stop(black.opacity(0.), 0.3),
        linear_color_stop(black.opacity(0.85), 1.),
    );
    let song = SongItem { thumbnail: item.thumbnail.clone(), ..Default::default() };
    let sub = item.subtitle.clone().filter(|s| !s.is_empty());
    let open = item.clone();
    div()
        .id(id.clone())
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .rounded(radius)
        // Opaque, so the hover layer's copy covers the card under it.
        .bg(theme.muted)
        .when(live, |d| d.cursor_pointer().on_click(move |_, _, cx| open_item(&open, cx)))
        .children(backdrop)
        .child(div().absolute().top_0().left_0().size_full().rounded(radius).bg(scrim))
        .child(
            div()
                .absolute()
                .left_5()
                .bottom_4()
                .right(px(side + 36.))
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .text_color(white.opacity(0.8))
                        .child(kicker.to_uppercase()),
                )
                .child(
                    div()
                        .font_family(theme::heading())
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .line_clamp(2)
                        .text_color(if on { primary } else { white })
                        .child(item.title.clone()),
                )
                .children(sub_line(item, sub, white.opacity(0.75), cx).map(|d| d.text_sm())),
        )
        .child(
            div()
                .absolute()
                .right_4()
                .bottom_4()
                .size(px(side))
                .rounded(inner)
                .shadow_xl()
                .child(div().absolute().inset_0().child(cover(&song, side, inner, 400, cx)))
                .when(!live, |d| {
                    d.child(
                        div().absolute().inset_0().rounded(inner).bg(black.opacity(0.45 * look.t)),
                    )
                })
                .child(hairline(inner, white))
                .when(on, |d| d.child(now_badge(cx)))
                .child(cover_play(item, id, live, look, cx)),
        )
        .child(more_spot(id, live, look.t, 8., 8., bg.opacity(0.9), fg))
        .child(if on { ring(radius, primary) } else { hairline(radius, white) })
}

/// The editorial card's cover as its play button: the page's card keeps a bare hit area over it, the
/// layer's copy a bare play mark on the dimmed cover as Quick picks have it (no disc, the
/// maintainer's call), the loader while the release is starting.
fn cover_play(item: &BrowseItem, id: &ElementId, live: bool, look: Look, cx: &App) -> AnyElement {
    if live {
        let (it, card) = (item.clone(), id.clone());
        return div()
            .id(SharedString::from(format!("{id}-play")))
            .absolute()
            .inset_0()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                if !hover::held(cx, &card) {
                    super::toggle_or_play(&it, Some(card.clone()), cx)
                }
            })
            .into_any_element();
    }
    let white = gpui::white();
    motion::reveal(
        div().absolute().inset_0().flex().items_center().justify_center().child(match look.busy {
            Some(since) => motion::loader(since, 26., white, motion::still(cx)).into_any_element(),
            None => icon(super::play_icon(item)).size(px(24.)).text_color(white).into_any_element(),
        }),
        look.play,
    )
    .into_any_element()
}

/// `art` filling its box as `object-fit: cover` does, grown by `zoom` about its middle, inside the
/// box's rounded corners.
pub(in crate::ui) fn layer(
    art: Arc<RenderImage>,
    corners: impl Into<Corners<Pixels>>,
    zoom: f32,
) -> gpui::Canvas<()> {
    let corners = corners.into();
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            let grown = zoomed(b, art.size(0), zoom);
            let _ = window.paint_image(b, grown, corners, art.clone(), 0, false);
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A banner's address at `w` px wide, its shape kept: `thumb` makes a square of what it sizes. A
/// video's still comes cut to 400 px by its query, and whole without one.
fn wide(url: &str, w: u32) -> String {
    if let Some((still, _)) = url.split_once('?').filter(|_| url.contains("i.ytimg.com")) {
        return still.to_owned();
    }
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let Some(at) = url.find("=w") else { return url.to_owned() };
    let rest = &url[at + 2..];
    let n = digits(rest);
    let Some(tail) = rest[n..].strip_prefix("-h") else { return url.to_owned() };
    let m = digits(tail);
    match (rest[..n].parse::<f32>(), tail[..m].parse::<f32>()) {
        (Ok(w0), Ok(h0)) if w0 > 0. => {
            let h = (w as f32 * h0 / w0).round();
            format!("{}=w{w}-h{h}{}", &url[..at], &tail[m..])
        }
        _ => url.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::wide;

    #[test]
    fn a_banner_keeps_its_shape_at_any_width() {
        assert_eq!(
            wide("https://lh3.x/a=w2880-h1200-p-l90-rj", 1080),
            "https://lh3.x/a=w1080-h450-p-l90-rj"
        );
        assert_eq!(wide("https://yt3.x/a=s88-c-k", 1080), "https://yt3.x/a=s88-c-k");
        assert_eq!(
            wide("https://i.ytimg.com/vi/x/hq.jpg?sqp=-oay&rs=AM", 1080),
            "https://i.ytimg.com/vi/x/hq.jpg"
        );
    }
}
