//! Every picture the app loads, network or disk, held in memory only while it is worth it (D51).
//! GPUI's asset cache keeps whatever it decodes, in RAM and as a GPU texture, until the app quits,
//! so each new page added its covers for good. Here a cover off screen gives up its texture at the
//! next sweep (drawn again, it is uploaded again in the same frame) and stays decoded while the
//! newest ones fit in `KEEP`: a page you go back to finds its covers ready, and memory stops
//! growing however long you browse. A sweep follows every page once its covers settle, so the
//! GPU holds what is on screen once browsing stops (D132).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Global, ImageCacheError, ImageSource, ImgResourceLoader, RenderImage, Resource, SharedUri,
    Window,
};

use super::widgets::DiskCover;

/// Decoded covers held in all, newest first; what is on screen stays even past it. About a page of
/// cards: the page you just left finds its covers ready, older ones decode again from the kept
/// downloads. 64 MB was most of the live heap on a real Home (87 of 186 MB, heaptrack, D52).
const KEEP: usize = 16 << 20;
/// How long no new cover may land before a sweep: a page still loading, or a list scrolling to new
/// rows, is left alone until it settles, for at most `WAITS` of these.
const SETTLE: Duration = Duration::from_secs(1);
/// A list scrolled on and on keeps covers landing: it still gets a sweep every five seconds.
const WAITS: u32 = 5;

/// Where a picture comes from: a URL, a file decoded at a size (`DiskCover`), or a card's light
/// baked from the cover at a URL for a card shape (`bake`).
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(super) enum Key {
    Net(SharedUri),
    Disk(Arc<Path>, u32),
    Baked(SharedUri, u32),
}

/// A picture off the network, for `img` or `motion::resolve`. Never `img(url)`: GPUI would keep
/// it until the app quits.
pub(super) fn net(url: impl Into<SharedUri>) -> ImageSource {
    src(Key::Net(url.into()))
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
        Key::Net(uri) => window.use_asset::<ImgResourceLoader>(&Resource::Uri(uri.clone()), cx),
        Key::Disk(path, px) => window.use_asset::<DiskCover>(&(path.clone(), *px), cx),
        Key::Baked(..) => cx.default_global::<Covers>().held.get(key).map(|h| Ok(h.art.clone())),
    };
    let covers = cx.default_global::<Covers>();
    let due = match &got {
        Some(Ok(art)) => covers.drawn(key, art),
        _ => covers.due_for_spare(),
    };
    if due {
        sweep_soon(window, cx);
    }
    // GPUI keeps a failure until the app quits. A 404 is final; a dropped connection gets one
    // more try (an artist's banner stayed blank all session after a reset).
    if let (Some(Err(e)), Key::Net(uri)) = (&got, key) {
        if !matches!(e, ImageCacheError::BadStatus { .. })
            && cx.default_global::<Covers>().retried.insert(uri.clone())
        {
            retry_soon(uri.clone(), window, cx);
        }
    }
    got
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

/// How long a failed download waits before its one retry.
const RETRY: Duration = Duration::from_secs(5);

fn retry_soon(uri: SharedUri, window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(RETRY).await;
            let _ = cx.update(|window, cx| {
                cx.remove_asset::<ImgResourceLoader>(&Resource::Uri(uri));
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
    retried: HashSet<SharedUri>,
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
    for art in idle {
        cx.drop_image(art, Some(window));
    }
    if gone.is_empty() {
        return;
    }
    for (key, art) in gone {
        cx.drop_image(art, Some(window));
        match key {
            Key::Net(uri) => cx.remove_asset::<ImgResourceLoader>(&Resource::Uri(uri)),
            Key::Disk(path, px) => cx.remove_asset::<DiskCover>(&(path, px)),
            Key::Baked(..) => {}
        }
    }
    // The decoded pictures were glibc's to keep: give the pages back, as D44 does after a video.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: takes no pointer; it only hands free pages back to the system.
    unsafe {
        malloc_trim(0);
    }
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
}
