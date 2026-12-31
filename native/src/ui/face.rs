//! What stands for a person in a Listen Together room: a cover they picked, or one of the pictures
//! here, or their first letter, the last two on a colour of theirs. A picture crosses the wire as its
//! name, so choosing one uploads nothing.
//!
//! The pictures are Microsoft's Fluent Emoji (MIT, `assets/LICENSE-FluentEmoji.md`) at 128 px.

use std::sync::Arc;

use gpui::{
    div, hsla, img, prelude::*, px, AnyElement, App, FontWeight, Hsla, ImageSource, RenderImage,
    Window,
};
use limusic_core::listentogether::Face;

use super::covers;
use super::widgets::thumb;

macro_rules! pics {
    ($($name:ident),* $(,)?) => {
        /// In the order the picker shows them. A name is what other people's apps know a picture
        /// by: never rename one, only add.
        pub(super) const PICS: &[(&str, &[u8])] = &[$((
            stringify!($name),
            include_bytes!(concat!("../../assets/faces/", stringify!($name), ".webp")),
        )),*];
    };
}

pics!(
    fox, cat, dog, panda, bear, tiger, lion, koala, rabbit, frog, penguin, owl, raccoon, unicorn,
    octopus, headphones, microphone, guitar, saxophone, drum, ghost, alien, robot,
);

/// The eight colours a face can have. Not from the theme: it is somebody's own colour, and has to be
/// the same one on everybody's screen.
const TINTS: [(f32, f32); limusic_core::listentogether::TINTS as usize] = [
    (348., 0.86),
    (24., 0.84),
    (44., 0.62),
    (130., 0.42),
    (182., 0.62),
    (209., 0.9),
    (258., 0.86),
    (318., 0.62),
];

pub(super) fn tint(n: u8) -> Hsla {
    let (h, s) = TINTS[usize::from(n) % TINTS.len()];
    hsla(h / 360., s, if s < 0.7 { 0.62 } else { 0.76 }, 1.)
}

/// The colour of somebody's face: the one they picked, or their name's.
pub(super) fn tint_of(f: &Face, name: &str) -> u8 {
    f.tint.unwrap_or_else(|| Face::tint_for(name))
}

/// Somebody's face, a circle `side` across.
pub(super) fn face(f: &Face, name: &str, side: f32) -> AnyElement {
    let round = || div().size(px(side)).flex_none().rounded_full();
    if let Some(url) = &f.cover {
        let plain = Face { cover: None, ..f.clone() };
        let name = name.to_owned();
        return img(covers::net_at(thumb(url, 226), side, side))
            .size(px(side))
            .aspect_ratio(1.)
            .flex_none()
            .rounded_full()
            .object_fit(gpui::ObjectFit::Cover)
            .with_fallback(move || face(&plain, &name, side))
            .into_any_element();
    }
    let fill = tint(tint_of(f, name));
    if let Some(art) = f.pic.as_deref().and_then(|p| pic(p, side * 0.76)) {
        return round()
            .bg(fill)
            .flex()
            .items_center()
            .justify_center()
            .child(art)
            .into_any_element();
    }
    let letter = name.trim().chars().next().map_or("?".into(), |c| c.to_uppercase().to_string());
    round()
        .bg(fill)
        // Dark enough to read on every tint.
        .text_color(Hsla { s: 0.5, l: 0.13, ..fill })
        .text_size(px((side * 0.42).round()))
        .line_height(px(side))
        .text_center()
        .font_weight(FontWeight::BOLD)
        .child(letter)
        .into_any_element()
}

/// One of the bundled pictures by itself, `side` square. None for a name this build doesn't have.
pub(super) fn pic(name: &str, side: f32) -> Option<impl IntoElement> {
    let (name, file) = *PICS.iter().find(|(n, _)| *n == name)?;
    let src: ImageSource = (move |window: &mut Window, cx: &mut App| {
        // Shrunk to its box here: the GPU's own shrinking is rough at a sixth of the size.
        let px = (side * window.scale_factor()).ceil() as u32;
        let key = covers::Key::Baked(format!("face:{name}").into(), px);
        covers::bake(&key, window, cx, || decode(file, px)).map(Ok)
    })
    .into();
    Some(img(src).size(px(side)).flex_none())
}

fn decode(file: &[u8], px: u32) -> Option<Arc<RenderImage>> {
    let art = image::load_from_memory_with_format(file, image::ImageFormat::WebP).ok()?;
    let mut bgra = art.resize(px, px, image::imageops::FilterType::CatmullRom).into_rgba8();
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(bgra)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each one decodes, and its name survives the wire: a name the protocol refuses would show
    /// everyone else a letter.
    #[test]
    fn every_picture_can_be_worn() {
        for (name, file) in PICS {
            assert!(decode(file, 40).is_some(), "{name}");
            let sent = Face { pic: Some((*name).into()), ..Face::default() };
            let json = serde_json::to_string(&sent).unwrap();
            assert_eq!(serde_json::from_str::<Face>(&json).unwrap(), sent);
        }
    }
}
