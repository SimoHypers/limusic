//! Every picture the app loads, network or disk, held in memory only while it is worth it (D51).
//! GPUI's asset cache keeps whatever it decodes, in RAM and as a GPU texture, until the app quits,
//! so each new page added its covers for good. Here a cover off screen gives up its texture at the
//! next sweep (drawn again, it is uploaded again in the same frame) and stays decoded while the
//! newest ones fit in `KEEP`: a page you go back to finds its covers ready, and memory stops
//! growing however long you browse. A sweep follows every page once its covers settle, so the
//! GPU holds what is on screen once browsing stops (D133).

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Asset, Global, ImageCacheError, ImageSource, ImgResourceLoader, RenderImage, Resource,
    SharedUri, Window,
};

use image::imageops::{self, FilterType};
use image::{ImageBuffer, RgbaImage};

use super::widgets::{thumb, DiskCover};

/// Decoded covers held in all, newest first; what is on screen stays even past it. About 140 cards,
/// each decoded for its box (D136): the pages you just left find their covers ready, older ones
/// decode again from the kept downloads. 64 MB of whole covers was most of the live heap on a real
/// Home (87 of 186 MB, heaptrack, D52).
const KEEP: usize = 16 << 20;
/// How long no new cover may land before a sweep: a page still loading, or a list scrolling to new
/// rows, is left alone until it settles, for at most `WAITS` of these.
const SETTLE: Duration = Duration::from_secs(1);
/// A list scrolled on and on keeps covers landing: it still gets a sweep every five seconds.
const WAITS: u32 = 5;

/// The sizes a cover is decoded at, in device pixels: the smallest that covers what is drawn. Up to
/// 1024 a whole number of them fills a row of the atlas's texture, so the least is left empty; and
/// a card that grows by a pixel with its window keeps the cover it has.
const STEPS: [u16; 19] = [
    32, 42, 51, 64, 85, 102, 128, 146, 170, 204, 256, 341, 512, 1024, 1280, 1600, 1920, 2560, 3840,
];

/// A box in device pixels, on `STEPS`, that a picture is decoded to cover; `WHOLE` as it came.
type Fit = [u16; 2];
const WHOLE: Fit = [0, 0];

fn fit(w: f32, h: f32, scale: f32) -> Fit {
    let step = |d: f32| STEPS.into_iter().find(|s| f32::from(*s) >= d * scale).unwrap_or(0);
    match [step(w), step(h)] {
        [0, _] | [_, 0] => WHOLE,
        fit => fit,
    }
}

/// Where a picture comes from: a URL decoded for a box, a file decoded at a size (`DiskCover`), a
/// card's light baked from the cover at a URL for a card shape (`bake`), or the covers at a few URLs
/// joined into one (`collage`).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(super) enum Key {
    Net(SharedUri, Fit),
    Disk(Arc<Path>, u32),
    Baked(SharedUri, u32),
    Collage(Arc<[SharedUri]>),
}

/// A picture off the network, for `img` or `motion::resolve`. Never `img(url)`: GPUI would keep
/// it until the app quits.
pub(super) fn net(url: impl Into<SharedUri>) -> ImageSource {
    src(Key::Net(url.into(), WHOLE))
}

/// The same, for a box `w` by `h` that it covers: decoded no bigger than that box needs on this
/// screen (D136). For a picture that zooms in its frame, ask for twice the box: a zoom moves by a
/// texel at a time.
pub(super) fn net_at(url: impl Into<SharedUri>, w: f32, h: f32) -> ImageSource {
    let url = url.into();
    (move |window: &mut Window, cx: &mut App| {
        let fit = fit(w, h, window.scale_factor());
        load(&Key::Net(url.clone(), fit), window, cx)
    })
    .into()
}

/// The picture file at `path` for a box `side` square, at most `most` pixels wide.
pub(super) fn disk_at(path: Arc<Path>, side: f32, most: u32) -> ImageSource {
    (move |window: &mut Window, cx: &mut App| {
        let px = match fit(side, side, window.scale_factor()) {
            WHOLE => most,
            [px, _] => most.min(px.into()),
        };
        load(&Key::Disk(path.clone(), px), window, cx)
    })
    .into()
}

/// The first of the covers at `urls` as a square with the next two stacked beside it, as one picture,
/// or the first that loads across all of it when there are fewer than three. One picture, for a card
/// that zooms: zoomed apart, each stepped at a moment of its own. None for no `urls`.
pub(super) fn collage(urls: &[String]) -> Option<ImageSource> {
    let urls: Arc<[SharedUri]> = urls.iter().map(|u| thumb(u, 400).into()).collect();
    (!urls.is_empty()).then(|| src(Key::Collage(urls)))
}

pub(super) fn src(key: Key) -> ImageSource {
    (move |window: &mut Window, cx: &mut App| load(&key, window, cx)).into()
}

/// The picture at `key` as far as it has loaded, through GPUI's asset cache (which redraws the
/// view when it lands), noting that it was drawn.
pub(super) fn load(
    key: &Key,
    window: &mut Window,
    cx: &mut App,
) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
    let got = match key {
        Key::Net(uri, fit) => window.use_asset::<NetCover>(&(uri.clone(), *fit), cx),
        Key::Disk(path, px) => window.use_asset::<DiskCover>(&(path.clone(), *px), cx),
        Key::Baked(..) => cx.default_global::<Covers>().held.get(key).map(|h| Ok(h.art.clone())),
        Key::Collage(urls) => window.use_asset::<Collage>(urls, cx),
    };
    let covers = cx.default_global::<Covers>();
    // The same picture at another size stands in until this one lands: a card that crosses a step
    // as the window grows, or a page's big cover opened from its small one, never shows a hole.
    let other = if got.is_none() { covers.other_size(key) } else { None };
    let due = match (&got, &other) {
        (Some(Ok(art)), _) => covers.drawn(key, art),
        (_, Some((other, art))) => covers.drawn(other, art),
        _ => covers.due_for_spare(),
    };
    if due {
        sweep_soon(window, cx);
    }
    // GPUI keeps a failure until the app quits. A missing picture is final; a dropped connection or a
    // busy server gets one more try (an artist's banner stayed blank all session after a reset, #729).
    let once = match key {
        Key::Net(uri, _) => Some(Key::Net(uri.clone(), WHOLE)),
        Key::Collage(_) => Some(key.clone()),
        Key::Disk(..) | Key::Baked(..) => None,
    };
    if let (Some(Err(e)), Some(once)) = (&got, once) {
        if !missing(e) && cx.default_global::<Covers>().retried.insert(once) {
            retry_soon(key.clone(), window, cx);
        }
    }
    got.or(other.map(|(_, art)| Ok(art)))
}

/// A picture off the network, decoded and shrunk to what its box needs. The download is the same
/// for every size of it and is kept (`front`), so another size costs a decode, not a request.
enum NetCover {}

impl Asset for NetCover {
    type Source = (SharedUri, Fit);
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        (uri, fit): Self::Source,
        cx: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        // Google's server has answered 404 for a size of a cover it has at 400 px.
        let proven = SharedUri::from(thumb(uri.as_ref(), 400));
        let mut get = |url| -> Pin<Box<dyn Future<Output = Self::Output> + Send>> {
            Box::pin(ImgResourceLoader::load(Resource::Uri(url), cx))
        };
        let proven = (proven != uri).then(|| get(proven));
        let whole = get(uri);
        async move {
            let art = match (whole.await, proven) {
                (Err(e), Some(proven)) if missing(&e) => proven.await,
                (got, _) => got,
            };
            art.map(|art| shrunk(art, fit))
        }
    }
}

/// The picture is not there, so asking again changes nothing. Any other answer (429, 503) or a
/// dropped connection may pass.
fn missing(e: &ImageCacheError) -> bool {
    matches!(e, ImageCacheError::BadStatus { status, .. } if matches!(status.as_u16(), 404 | 410))
}

/// `art` at the smallest size that still covers `fit`, its shape kept; as it is when it is no
/// bigger than that, or moves.
fn shrunk(art: Arc<RenderImage>, fit: Fit) -> Arc<RenderImage> {
    let size = art.size(0);
    let (w, h) = (size.width.0 as u32, size.height.0 as u32);
    let scale = (f32::from(fit[0]) / w as f32).max(f32::from(fit[1]) / h as f32);
    if fit == WHOLE || scale >= 1. || art.frame_count() != 1 {
        return art;
    }
    let small =
        art.as_bytes(0).and_then(|b| image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(w, h, b));
    let Some(whole) = small else { return art };
    let side = |d: u32| ((d as f32 * scale).round() as u32).max(1);
    let small = image::imageops::resize(&whole, side(w), side(h), FilterType::Triangle);
    Arc::new(RenderImage::new(vec![image::Frame::new(small)]))
}

/// A collage, joined off the main thread: its covers are decoded for it alone and let go.
enum Collage {}

impl Asset for Collage {
    type Source = Arc<[SharedUri]>;
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        urls: Self::Source,
        cx: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        // Tasks of their own, so the covers load beside each other.
        let mut all = Vec::new();
        for url in urls.iter() {
            let cover = ImgResourceLoader::load(Resource::Uri(url.clone()), cx);
            all.push(cx.background_executor().spawn(cover));
        }
        async move {
            let (mut arts, mut failed) = (Vec::new(), None);
            for cover in all {
                match cover.await {
                    Ok(art) => arts.push(art),
                    // One that may pass on a retry outranks a missing one, which is final.
                    Err(e) if missing(&e) && failed.is_some() => {}
                    Err(e) => failed = Some(e),
                }
            }
            joined(&arts).ok_or_else(|| {
                failed.unwrap_or_else(|| {
                    ImageCacheError::Other(Arc::new(anyhow::anyhow!("no cover to join")))
                })
            })
        }
    }
}

/// A collage's size: near twice what a poster draws, so its zoom moves by half a pixel (D25), and
/// two of them fill a row of the GPU's texture.
const SHEET: (u32, u32) = (512, 341);

/// Three of `all` laid out as `collage` says, or its first alone, each filling its cell as
/// `object-fit: cover` does.
fn joined(all: &[Arc<RenderImage>]) -> Option<Arc<RenderImage>> {
    let ((w, h), half) = (SHEET, SHEET.1 / 2);
    let cells = match all.len() {
        0 => return None,
        3.. => vec![(0, 0, h, h), (h, 0, w - h, half), (h, half, w - h, h - half)],
        _ => vec![(0, 0, w, h)],
    };
    let mut sheet = RgbaImage::new(w, h);
    for (art, (x, y, cw, ch)) in all.iter().zip(cells) {
        let s = art.size(0);
        let (aw, ah) = (s.width.0 as u32, s.height.0 as u32);
        // GPUI's BGRA goes in and comes out as it is: nothing here reads a colour.
        let art = ImageBuffer::<image::Rgba<u8>, _>::from_raw(aw, ah, art.as_bytes(0)?)?;
        let fit = (aw as f32 / cw as f32).min(ah as f32 / ch as f32);
        let part = |d: u32, most: u32| ((d as f32 * fit) as u32).clamp(1, most);
        let (sw, sh) = (part(cw, aw), part(ch, ah));
        let part = imageops::crop_imm(&art, (aw - sw) / 2, (ah - sh) / 2, sw, sh);
        let cell = imageops::resize(&*part, cw, ch, FilterType::Triangle);
        imageops::replace(&mut sheet, &cell, x.into(), y.into());
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(sheet)])))
}

/// The picture baked at `key` (`Key::Baked`), made by `make` when none is held; let go as covers
/// are, and made again when it is drawn again.
pub(super) fn bake(
    key: &Key,
    window: &mut Window,
    cx: &mut App,
    make: impl FnOnce() -> Option<Arc<RenderImage>>,
) -> Option<Arc<RenderImage>> {
    if let Some(Ok(art)) = load(key, window, cx) {
        return Some(art);
    }
    let art = make()?;
    if cx.default_global::<Covers>().drawn(key, &art) {
        sweep_soon(window, cx);
    }
    Some(art)
}

/// A picture made for something that is gone (a page's header wash), handed to the next sweep:
/// GPUI keeps an image in its atlas until it is dropped, and only a frame that drew everything
/// again proves nothing paints it any more.
pub(super) fn release(art: Arc<RenderImage>, cx: &mut App) {
    cx.default_global::<Covers>().spare.push(art);
}

/// Takes `key` out of GPUI's asset cache, which keeps what it loads, failures too, until the app quits.
fn forget(key: Key, cx: &mut App) {
    match key {
        Key::Net(uri, fit) => cx.remove_asset::<NetCover>(&(uri, fit)),
        Key::Disk(path, px) => cx.remove_asset::<DiskCover>(&(path, px)),
        Key::Baked(..) => {}
        Key::Collage(urls) => cx.remove_asset::<Collage>(&urls),
    }
}

/// How long a failed download waits before its one retry.
const RETRY: Duration = Duration::from_secs(5);

fn retry_soon(key: Key, window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(RETRY).await;
            let _ = cx.update(|window, cx| {
                forget(key, cx);
                window.refresh();
            });
        })
        .detach();
}

#[derive(Default)]
struct Covers {
    held: HashMap<Key, Held>,
    bytes: usize,
    /// Pictures of things gone, dropped by the next sweep (`release`).
    spare: Vec<Arc<RenderImage>>,
    /// Counts sweeps: a cover drawn in a sweep's frame carries its number.
    scan: u64,
    landed: Option<Instant>,
    due: bool,
    /// Downloads that failed and were tried once more.
    retried: HashSet<Key>,
}

impl Global for Covers {}

struct Held {
    art: Arc<RenderImage>,
    bytes: usize,
    used: Instant,
    scan: u64,
    /// Its texture was given up: drawn again, it is uploaded again, and a sweep is due.
    bare: bool,
}

impl Covers {
    /// Notes that `key` was drawn; true when it made a sweep due: a new cover, or one whose
    /// texture went back to the GPU, so what the window holds changed and settles soon.
    fn drawn(&mut self, key: &Key, art: &Arc<RenderImage>) -> bool {
        let now = Instant::now();
        if let Some(h) = self.held.get_mut(key) {
            (h.used, h.scan) = (now, self.scan);
            if !std::mem::take(&mut h.bare) {
                return self.due_for_spare();
            }
        } else {
            let bytes =
                (0..art.frame_count()).filter_map(|i| art.as_bytes(i)).map(<[u8]>::len).sum();
            let held = Held { art: art.clone(), bytes, used: now, scan: self.scan, bare: false };
            self.held.insert(key.clone(), held);
            self.bytes += bytes;
        }
        self.landed = Some(now);
        !std::mem::replace(&mut self.due, true)
    }

    /// The picture at `key` held at another size.
    fn other_size(&self, key: &Key) -> Option<(Key, Arc<RenderImage>)> {
        let same = |k: &Key| match (k, key) {
            (Key::Net(a, _), Key::Net(b, _)) => a == b,
            (Key::Disk(a, _), Key::Disk(b, _)) => a == b,
            _ => false,
        };
        self.held.iter().find(|(k, _)| same(k)).map(|(k, h)| (k.clone(), h.art.clone()))
    }

    /// True once when something released waits for a sweep and none is coming.
    fn due_for_spare(&mut self) -> bool {
        !self.spare.is_empty() && !std::mem::replace(&mut self.due, true)
    }

    /// The covers the last frame did not draw: those past what `KEEP` holds, oldest first, taken
    /// out, and the rest, which only give up their textures. A cover held anywhere but here and in
    /// GPUI's cache (which holds no baked one) counts as drawn: a crossfade keeps the last song's
    /// cover on screen while the next one loads, without asking for it again.
    fn spent(&mut self) -> (Vec<(Key, Arc<RenderImage>)>, Vec<Arc<RenderImage>>) {
        let mut off: Vec<(Instant, Key)> = (self.held.iter())
            .filter(|(k, h)| {
                let ours = if matches!(k, Key::Baked(..)) { 1 } else { 2 };
                h.scan != self.scan && Arc::strong_count(&h.art) <= ours
            })
            .map(|(k, h)| (h.used, k.clone()))
            .collect();
        off.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        let mut kept = self.bytes - off.iter().map(|(_, k)| self.held[k].bytes).sum::<usize>();
        let (mut gone, mut idle) = (Vec::new(), Vec::new());
        for (_, key) in off {
            kept += self.held[&key].bytes;
            if kept > KEEP {
                let h = self.held.remove(&key).expect("listed above");
                self.bytes -= h.bytes;
                gone.push((key, h.art));
            } else {
                let h = self.held.get_mut(&key).expect("listed above");
                h.bare = true;
                idle.push(h.art.clone());
            }
        }
        self.due = false;
        idle.append(&mut self.spare);
        (gone, idle)
    }
}

/// The page or the player view changed: a sweep once the new one settles. It often brings no cover
/// the window did not have, and the old one's memory goes all the same.
pub(super) fn moved(window: &mut Window, cx: &mut App) {
    let covers = cx.default_global::<Covers>();
    covers.landed = Some(Instant::now());
    if !std::mem::replace(&mut covers.due, true) {
        sweep_soon(window, cx);
    }
}

/// Once covers stop landing, finds what the window draws and lets the rest go. Each view draws
/// again in the next frame, cached ones too, so every cover on screen passes through `load` and
/// takes the new scan number; the frame after, before anything draws, covers without it go. A
/// view that kept its last frame would still paint a texture freed in between: that is why the
/// sweep never trusts an older frame.
fn sweep_soon(window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            for _ in 0..WAITS {
                cx.background_executor().timer(SETTLE).await;
                let calm = cx.update(|_, cx| {
                    cx.global::<Covers>().landed.is_none_or(|t| t.elapsed() >= SETTLE)
                });
                match calm {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(_) => return,
                }
            }
            let _ = cx.update(|window, _| {
                window.refresh();
                window.on_next_frame(|window, cx| {
                    cx.global_mut::<Covers>().scan += 1;
                    window.on_next_frame(sweep);
                });
            });
        })
        .detach();
}

fn sweep(window: &mut Window, cx: &mut App) {
    let (gone, idle) = cx.global_mut::<Covers>().spent();
    // Covers let go leave holes, and one cover keeps its texture of 36. So those on screen give
    // theirs up too, and the next frame, which draws every view again, puts them side by side.
    if !(gone.is_empty() && idle.is_empty()) {
        for held in cx.global::<Covers>().held.values() {
            let _ = window.drop_image(held.art.clone());
        }
        window.refresh();
    }
    for art in idle {
        cx.drop_image(art, Some(window));
    }
    for (key, art) in gone {
        cx.drop_image(art, Some(window));
        forget(key, cx);
    }
    // The frame after this one lets go of the last page's memory. Then glibc keeps what is free, as
    // after a video (D44), until it is told to give it back, off this thread as it walks every free
    // list. The GPU layer keeps an emptied texture for a second and frees only while it draws, what
    // the last frame used one frame later: two frames an idle window would not draw by itself, 12
    // MiB at 1080p until the pointer moved (D136).
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(SETTLE + SETTLE / 2).await;
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            cx.background_executor()
                .spawn(async {
                    // SAFETY: takes no pointer; it only hands free pages back to the system.
                    unsafe { malloc_trim(0) };
                })
                .await;
            for _ in 0..2 {
                let _ = cx.update(|window, _| window.refresh());
                cx.background_executor().timer(SETTLE / 5).await;
            }
        })
        .detach();
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
extern "C" {
    fn malloc_trim(pad: usize) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn art(side: u32) -> Arc<RenderImage> {
        let img = image::RgbaImage::new(side, side);
        Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
    }

    fn key(n: u32) -> Key {
        Key::Disk(Arc::from(Path::new("/c.jpg")), n)
    }

    #[test]
    fn only_a_missing_cover_is_final() {
        let status = |code: u16| ImageCacheError::BadStatus {
            uri: "https://x/a".into(),
            status: http_client::StatusCode::from_u16(code).unwrap(),
            body: String::new(),
        };
        assert!(missing(&status(404)) && missing(&status(410)));
        for passing in
            [status(429), status(503), ImageCacheError::Other(anyhow::anyhow!("reset").into())]
        {
            assert!(!missing(&passing), "{passing}");
        }
    }

    #[test]
    fn a_sweep_keeps_what_was_drawn_and_the_newest_that_fit() {
        let mut c = Covers::default();
        // GPUI's asset cache holds each cover too.
        let gpui: Vec<_> = (0..7).map(|_| art(1024)).collect();
        // 4 MB each: the first new one makes a sweep due, once until it runs.
        let due: Vec<bool> = (0..7).map(|n| c.drawn(&key(n), &gpui[n as usize])).collect();
        assert_eq!(due, [true, false, false, false, false, false, false]);
        // The sweep's frame draws only cover 0, the oldest; a crossfade still holds cover 1.
        c.scan += 1;
        c.drawn(&key(0), &gpui[0]);
        let fading = c.held[&key(1)].art.clone();
        let (gone, idle) = c.spent();
        let gone: Vec<Key> = gone.into_iter().map(|(k, _)| k).collect();
        // Kept: 0 and 1, then 6 and 5 newest first up to KEEP; 4, 3 and 2 go.
        assert_eq!(gone, vec![key(4), key(3), key(2)]);
        // Kept off screen, without their textures: 6 and 5.
        assert_eq!(idle.len(), 2);
        drop(fading);
        assert_eq!(c.bytes, KEEP);
        assert!(!c.due);
        // Drawn again, a cover that gave up its texture makes the next sweep due; one that kept
        // it does not.
        assert!(!c.drawn(&key(0), &gpui[0]));
        assert!(c.drawn(&key(6), &gpui[6]));
        assert!(!c.drawn(&key(5), &gpui[5]));
    }

    #[test]
    fn a_baked_light_nothing_draws_goes_with_no_copy_in_gpuis_cache() {
        let mut c = Covers::default();
        let light = |n| Key::Baked("https://c.jpg".to_owned().into(), n);
        for n in 0..5 {
            c.drawn(&light(n), &art(1024));
        }
        let on_screen = c.held[&light(0)].art.clone();
        c.scan += 1;
        // 4 MB each: the one something still holds stays, the newest four that fit KEEP with it.
        let (gone, idle) = c.spent();
        assert_eq!((gone.len(), idle.len()), (1, 3));
        assert!(c.held.contains_key(&light(0)));
        drop((on_screen, idle));
        assert_eq!(c.spent().1.len(), 4);
    }

    #[test]
    fn a_cover_is_decoded_for_its_box_and_never_blown_up() {
        // A card's 160 px, at 1x, at 2x and past the last step.
        assert_eq!(fit(160., 160., 1.), [170, 170]);
        assert_eq!(fit(160., 160., 2.), [341, 341]);
        assert_eq!(fit(160., 5000., 1.), WHOLE);
        let size = |art: &RenderImage| (art.size(0).width.0, art.size(0).height.0);
        assert_eq!(size(&shrunk(art(400), [170, 170])), (170, 170));
        assert_eq!(size(&shrunk(art(120), [170, 170])), (120, 120));
        assert_eq!(size(&shrunk(art(400), WHOLE)), (400, 400));
        // A wide picture in a square box covers it, its shape kept.
        let wide = image::Frame::new(image::RgbaImage::new(640, 360));
        let wide = Arc::new(RenderImage::new(vec![wide]));
        assert_eq!(size(&shrunk(wide, [170, 170])), (302, 170));
    }

    #[test]
    fn another_size_of_a_cover_stands_in_for_it() {
        let mut c = Covers::default();
        let net = |fit| Key::Net("https://c.jpg".to_owned().into(), [fit, fit]);
        let small = art(64);
        c.drawn(&net(64), &small);
        let (key, got) = c.other_size(&net(170)).unwrap();
        assert!(key == net(64) && Arc::ptr_eq(&got, &small));
        assert!(c.other_size(&Key::Net("https://d.jpg".to_owned().into(), [64, 64])).is_none());
        assert!(c.other_size(&Key::Baked("https://c.jpg".to_owned().into(), 64)).is_none());
    }

    #[test]
    fn a_released_picture_waits_for_a_sweep_and_goes_with_it() {
        let mut c = Covers::default();
        c.spare.push(art(8));
        // Whatever draws next asks for the sweep, once.
        assert!(c.due_for_spare());
        assert!(!c.due_for_spare());
        let (gone, idle) = c.spent();
        assert!(gone.is_empty());
        assert_eq!(idle.len(), 1);
        assert!(c.spare.is_empty() && !c.due_for_spare());
    }

    #[test]
    fn a_collage_is_one_picture_of_its_covers() {
        let flat = |w, h, c: [u8; 4]| {
            let img = RgbaImage::from_pixel(w, h, image::Rgba(c));
            Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
        };
        let (a, b, c) = ([200, 0, 0, 255], [0, 200, 0, 255], [0, 0, 200, 255]);
        let at = |art: &RenderImage, x: u32, y: u32| {
            let i = ((y * SHEET.0 + x) * 4) as usize;
            <[u8; 4]>::try_from(&art.as_bytes(0).unwrap()[i..i + 4]).unwrap()
        };
        // A wide still is cropped into its cell, not squeezed or left short of it.
        let sheet = joined(&[flat(341, 341, a), flat(320, 180, b), flat(204, 204, c)]).unwrap();
        let (x, y) = (SHEET.0 - 1, SHEET.1 - 1);
        assert_eq!((at(&sheet, 0, 0), at(&sheet, SHEET.1 - 1, y)), (a, a));
        assert_eq!((at(&sheet, SHEET.1, 0), at(&sheet, x, SHEET.1 / 2 - 1)), (b, b));
        assert_eq!((at(&sheet, SHEET.1, SHEET.1 / 2), at(&sheet, x, y)), (c, c));
        let one = joined(&[flat(341, 341, a)]).unwrap();
        assert_eq!((at(&one, 0, 0), at(&one, x, y)), (a, a));
        assert!(joined(&[]).is_none());
    }
}
