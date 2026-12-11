//! Home's artist cards (D68): the lineup of the artists played most, as posters printed in two tones,
//! and the editorial card, an artist's photograph with their newest release on its corner.

use super::*;
use gpui::{Bounds, ObjectFit};

/// A lineup poster's narrowest and widest. Past the widest the headliner takes what is left; under
/// the narrowest the last artist is left out.
const MIN_W: f32 = 150.;
const MAX_W: f32 = 250.;
/// The widest a print is baked: a banner 1080 wide is cut down to this first.
const PRINT_W: u32 = 720;

/// An artist in the lineup.
pub struct Poster {
    /// The artist as a card: `kind` "artist", their channel, the name, and their round photograph
    /// in `thumbnail` when their page has one (most have only the banner).
    pub item: BrowseItem,
    /// Their page's banner, the headliner's picture.
    pub banner: Option<String>,
    /// The cover of their song heard most, whose colour the print takes.
    pub cover: Option<String>,
    /// What is under the name ("42 plays · 2 hr 10 min").
    pub line: String,
}

/// Home's lineup (D68): the artists heard most, ranked from the left, each a poster printed in two
/// tones of their own music's colour, #1 a headliner two posters wide. Under the pointer a poster's
/// photograph comes up through the print in its own colours. The row fills the page's width and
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
        if w >= MIN_W || n <= 3 {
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
            // The headliner's frame is wide, as a banner is; a poster's is tall, as a face is.
            let url = match i {
                0 => p.banner.as_deref().map(|b| wide(b, 1080)).or(p.item.thumbnail.clone()),
                _ => p
                    .item
                    .thumbnail
                    .as_deref()
                    .map(|a| thumb(a, 480))
                    .or(p.banner.as_deref().map(|b| wide(b, 1080))),
            };
            let (art, print) = printed(url.as_deref(), p.cover.as_deref(), window, cx);
            let id = ElementId::from(SharedString::from(format!("{key}-{i}")));
            let line = SharedString::from(p.line.clone());
            let width = if i == 0 { head } else { w };
            surface(&p.item, id, cx, move |item, id, look, live, _, cx| {
                poster_face(
                    item,
                    &line,
                    i + 1,
                    width,
                    h,
                    print.clone(),
                    art.clone(),
                    id,
                    look,
                    live,
                    cx,
                )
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
    print: Option<Arc<RenderImage>>,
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
    let zoom = 1. + 0.04 * look.t;
    // The photograph's own colours, coming up through the print as the hover does.
    let true_colour = art.filter(|_| !live && look.t > 0.).map(|art| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .opacity(look.t)
            .child(layer(art, radius, zoom))
    });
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
        .children(print.map(|print| layer(print, radius, zoom)))
        .children(true_colour)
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

/// What an editorial card has behind its words: the artist's photograph, or, without one, the
/// release cover's aura.
#[derive(Clone)]
pub(super) enum Shot {
    Photo(Arc<RenderImage>),
    Aura(Arc<RenderImage>),
    Loading,
}

/// `item`'s editorial picture, read in the render that draws it (D51).
pub(super) fn shot(
    item: &BrowseItem,
    story: Option<&Story>,
    window: &mut Window,
    cx: &mut App,
) -> Shot {
    if let Some(url) = story.and_then(|s| s.photo.as_deref()) {
        match motion::resolve(&Some(super::super::covers::net(wide(url, 1080))), window, cx) {
            Some(Some(art)) => return Shot::Photo(art),
            None => return Shot::Loading,
            // Failed: the cover's light instead.
            Some(None) => {}
        }
    }
    match lit_of(item.thumbnail.as_deref(), window, cx) {
        Some((_, aura)) => Shot::Aura(aura),
        None => Shot::Loading,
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
        Shot::Photo(art) => Some(layer(art, radius, 1. + 0.05 * look.t)),
        Shot::Aura(aura) => Some(
            canvas(
                |_, _, _| {},
                move |b, _, window, _| {
                    room::stretch_round(window, b, b, aura.clone(), Corners::all(radius))
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        ),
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
                .children(sub_line(item, sub, white.opacity(0.75)).map(|d| d.text_sm())),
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
                .when(!live, |d| d.child(dim(inner, look.t)))
                .child(hairline(inner, white))
                .when(on, |d| d.child(now_badge(cx)))
                .child(cover_play(item, id, live, look, cx)),
        )
        .child(more_spot(id, live, look.t, 8., 8., bg.opacity(0.9), fg))
        .child(if on { ring(radius, primary) } else { hairline(radius, white) })
}

/// The editorial card's cover as its play button: the page's card keeps a bare hit area over it, the
/// layer's copy a play disc in its middle, the loader while the release is starting.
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
                    play_item(&it, false, Some(card.clone()), cx)
                }
            })
            .into_any_element();
    }
    let (primary, on_primary) = (cx.theme().primary, cx.theme().primary_foreground);
    motion::reveal(
        div().absolute().inset_0().flex().items_center().justify_center().child(
            div()
                .size_10()
                .rounded_full()
                .bg(primary)
                .shadow_lg()
                .flex()
                .items_center()
                .justify_center()
                .child(match look.busy {
                    Some(since) => {
                        motion::loader(since, 26., on_primary, motion::still(cx)).into_any_element()
                    }
                    None => {
                        icon("PlayIcon").size(px(18.)).text_color(on_primary).into_any_element()
                    }
                }),
        ),
        look.play,
    )
    .into_any_element()
}

/// `art` filling its box as `object-fit: cover` does, grown by `zoom` about its middle, inside the
/// box's rounded corners.
fn layer(art: Arc<RenderImage>, radius: Pixels, zoom: f32) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            let fit = ObjectFit::Cover.get_bounds(b, art.size(0));
            let grown = Bounds::centered_at(fit.center(), fit.size.map(|d| d * zoom));
            let _ = window.paint_image(b, grown, Corners::all(radius), art.clone(), 0, false);
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// A banner's address at `w` px wide, its shape kept: `thumb` makes a square of what it sizes.
fn wide(url: &str, w: u32) -> String {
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

thread_local! {
    /// Lineup prints by picture and the hue they were printed in, worked out once.
    static PRINTS: RefCell<HashMap<(String, u32), Arc<RenderImage>>> = RefCell::default();
    /// Covers' own hues (`room::accent_hue`), by cover.
    static HUES: RefCell<HashMap<String, Option<f32>>> = RefCell::default();
}

/// The picture at `url` decoded, and its print in two tones of the colour of the cover at `cover`
/// (the theme's own hue when it has none), once both have loaded.
fn printed(
    url: Option<&str>,
    cover: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) -> (Option<Arc<RenderImage>>, Option<Arc<RenderImage>>) {
    let Some(url) = url else { return (None, None) };
    let Some(Some(art)) =
        motion::resolve(&Some(super::super::covers::net(url.to_owned())), window, cx)
    else {
        return (None, None);
    };
    let Some(hue) = hue_of(cover, window, cx) else { return (Some(art), None) };
    let hue = hue.unwrap_or_else(|| cx.theme().primary.h * 360.);
    let key = (url.to_owned(), hue.round() as u32);
    if let Some(print) = PRINTS.with_borrow(|p| p.get(&key).cloned()) {
        return (Some(art), Some(print));
    }
    let print = duotone(&art, hue);
    if let Some(print) = &print {
        PRINTS.with_borrow_mut(|p| {
            // shortcut: starts over past a few dozen prints; Home shows eight at a time.
            if p.len() >= 48 {
                p.clear();
            }
            p.insert(key, print.clone())
        });
    }
    (Some(art), print)
}

/// The hue of the cover at `url`: `None` while it loads, `Some(None)` when it has none to give.
fn hue_of(url: Option<&str>, window: &mut Window, cx: &mut App) -> Option<Option<f32>> {
    let Some(url) = url else { return Some(None) };
    if let Some(h) = HUES.with_borrow(|h| h.get(url).copied()) {
        return Some(h);
    }
    let song = SongItem { thumbnail: Some(url.to_owned()), ..Default::default() };
    let art = motion::resolve(&cover_src(&song, 120), window, cx)?;
    let hue = art
        .and_then(|a| room::rgba(&a))
        .and_then(|c| room::accent_hue(&image::imageops::resize(&c, 32, 32, FilterType::Triangle)));
    HUES.with_borrow_mut(|h| {
        if h.len() >= 512 {
            h.clear();
        }
        h.insert(url.to_owned(), hue)
    });
    Some(hue)
}

/// `art` printed in two tones (D68), as a screen print or a festival poster would have it: its
/// shadows a deep shade a little round the wheel from `hue`, its lights a bright tint of `hue`,
/// with a little more contrast than the photograph had.
fn duotone(art: &RenderImage, hue: f32) -> Option<Arc<RenderImage>> {
    let mut img = room::rgba(art)?;
    if img.width() > PRINT_W {
        let h = (img.height() as f32 * PRINT_W as f32 / img.width() as f32).round().max(1.);
        img = image::imageops::resize(&img, PRINT_W, h as u32, FilterType::Triangle);
    }
    let tone =
        |h: f32, s: f32, l: f32| -> Rgba { gpui::hsla(h.rem_euclid(360.) / 360., s, l, 1.).into() };
    let (dark, light) = (tone(hue - 30., 0.6, 0.09), tone(hue, 0.85, 0.7));
    let raw = img.as_raw();
    Some(room::render(img.width(), img.height(), |i| {
        let p = &raw[i * 4..i * 4 + 3];
        let y = (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.;
        let x = ((y - 0.06) / 0.88).clamp(0., 1.);
        let t = x * x * (3. - 2. * x);
        let mix = |a: f32, b: f32| (a + (b - a) * t) * 255.;
        [mix(dark.r, light.r), mix(dark.g, light.g), mix(dark.b, light.b), 255.]
    }))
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
            wide("https://i.ytimg.com/vi/x/hq.jpg", 1080),
            "https://i.ytimg.com/vi/x/hq.jpg"
        );
    }
}
