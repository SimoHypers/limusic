//! Custom app icon (#173): a picture of the user's in place of Limusic's.
//!
//! The file is the Tauri app's, `<data dir>/app-icon.png`, and its being there is the whole setting:
//! an icon picked in that app is worn here from the first launch. The picture is copied rather than
//! referenced, so moving or deleting the original changes nothing.
//!
//! Where it goes, the last three past what the Tauri app reached:
//! - in the app (top bar, search) and the tray, everywhere;
//! - each open window, for the taskbar and Alt-Tab: [`dress`], on Windows and Linux;
//! - what starts the app, kept after it quits: [`sync`]. On Windows its shortcuts, which is where
//!   Windows 11 takes a taskbar button's icon from (#299); on Linux the launcher's icon;
//! - macOS: the Dock, while the app runs. Its icon on disk is sealed by the app's signature.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{BufRead, Cursor, Seek};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, RwLock};

use gpui::{App, ImageSource, RenderImage, Window};
use image::{imageops, DynamicImage, ImageDecoder as _, ImageFormat, ImageReader, RgbaImage};
use limusic_core::db::Db;

/// Limusic's own, 64 px.
const BUNDLED: &[u8] = include_bytes!("../../assets/icons/64x64.png");

/// The most a side is kept at: the largest icon any system asks for.
const KEPT: u32 = 512;

/// The `stamp` of the icon the shortcuts and launchers were last given, empty for Limusic's own.
const WORN_KEY: &str = "native_app_icon_worn";

/// The user's icon, square, in the sizes drawn while the app runs.
pub struct Picked {
    full: RgbaImage,
    small: RgbaImage,
    logo: Arc<RenderImage>,
    /// Tells one picture from the next, in the names of the files made from it: the systems cache
    /// an icon by its path.
    stamp: String,
}

static PICKED: LazyLock<RwLock<Option<Arc<Picked>>>> = LazyLock::new(|| {
    let read = std::fs::read(path()).ok().and_then(|png| {
        Picked::new(&png).inspect_err(|e| tracing::warn!("app icon unreadable: {e}")).ok()
    });
    RwLock::new(read.map(Arc::new))
});

/// One change at a time: each writes the same files.
static CHANGING: Mutex<()> = Mutex::new(());

fn path() -> PathBuf {
    crate::data_dir().join("app-icon.png")
}

/// The user's icon, if they picked one.
pub fn picked() -> Option<Arc<Picked>> {
    PICKED.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The app's icon at 64 px, for the tray.
pub fn small() -> RgbaImage {
    static OURS: LazyLock<RgbaImage> = LazyLock::new(|| {
        image::load_from_memory_with_format(BUNDLED, ImageFormat::Png)
            .expect("the bundled icon is a PNG")
            .into_rgba8()
    });
    picked().map_or_else(|| OURS.clone(), |p| p.small.clone())
}

/// The app's icon as a file, for what Windows and Linux draw from a path: the picked one, or
/// Limusic's, written here once.
#[cfg(any(windows, target_os = "linux"))]
pub fn file() -> std::io::Result<PathBuf> {
    if picked().is_some() {
        return Ok(path());
    }
    let ours = crate::data_dir().join("notification-icon.png");
    if std::fs::read(&ours).ok().as_deref() != Some(BUNDLED) {
        write(&ours, BUNDLED)?;
    }
    Ok(ours)
}

/// The icon a Linux notification carries: by name where a package installed it, which an icon theme
/// may have its own version of, else a file. An AppImage nobody integrated has no icon by that name.
/// Reads the disk: off the main thread.
#[cfg(target_os = "linux")]
pub fn named() -> String {
    let dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty());
    let dirs = dirs.as_deref().unwrap_or("/usr/local/share:/usr/share").split(':').map(Into::into);
    if installed(dirs.chain(dirs::data_dir())) {
        return crate::APP_ID.to_owned();
    }
    match file() {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(e) => {
            tracing::debug!("notification: no icon file: {e}");
            crate::APP_ID.to_owned()
        }
    }
}

/// Whether one of these data folders has the icon as the packages install it
/// (packaging/linux/packages.sh), or as [`sync`] does for a picked one.
#[cfg(target_os = "linux")]
fn installed(mut dirs: impl Iterator<Item = PathBuf>) -> bool {
    let icon = format!("icons/hicolor/128x128/apps/{}.png", crate::APP_ID);
    dirs.any(|d| d.join(&icon).is_file())
}

/// The app's icon, to draw in the app.
pub fn logo() -> ImageSource {
    static OURS: LazyLock<Arc<gpui::Image>> = LazyLock::new(|| {
        Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, BUNDLED.to_vec()))
    });
    match picked() {
        Some(p) => ImageSource::Render(p.logo.clone()),
        None => ImageSource::Image(OURS.clone()),
    }
}

/// Why a picture was not taken.
#[derive(Debug)]
pub enum Refused {
    /// Not a picture, or not one the app reads.
    Kind,
    Failed(String),
}

/// Take the picture at `src` as the app's icon, or with `None` go back to Limusic's. Decodes and
/// writes files: off the main thread, and [`apply`] on it after.
pub fn choose(src: Option<&Path>, db: &Db) -> Result<(), Refused> {
    let failed = |e: std::io::Error| Refused::Failed(e.to_string());
    {
        let _one = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
        let picked = match src {
            Some(src) => {
                let file = std::fs::File::open(src).map_err(failed)?;
                let img = decode(std::io::BufReader::new(file)).map_err(|e| {
                    tracing::info!("app icon refused: {e}");
                    Refused::Kind
                })?;
                let side = img.width().max(img.height()).min(KEPT);
                let png = png(&fit(&img.into_rgba8(), side));
                let picked = Picked::new(&png).map_err(|e| Refused::Failed(e.to_string()))?;
                write(&path(), &png).map_err(failed)?;
                Some(Arc::new(picked))
            }
            None => {
                remove(&path()).map_err(failed)?;
                None
            }
        };
        *PICKED.write().unwrap_or_else(|e| e.into_inner()) = picked;
    }
    sync(db);
    Ok(())
}

/// Give what starts the app the icon it wears. At launch too, where it carries over an icon picked
/// in the Tauri app, and puts back what an update's installer wrote over. Off the main thread.
pub fn sync(db: &Db) {
    let _one = CHANGING.lock().unwrap_or_else(|e| e.into_inner());
    let picked = picked();
    let worn = db.get_setting(WORN_KEY).unwrap_or_default();
    let stamp = picked.as_ref().map_or("", |p| p.stamp.as_str());
    if stamp.is_empty() && worn.is_empty() {
        return;
    }
    #[cfg(not(target_os = "macos"))]
    let given = shell::give(picked.as_deref(), stamp != worn);
    #[cfg(target_os = "macos")]
    let given = true;
    // One that failed is tried again at the next launch.
    if given && stamp != worn {
        db.set_setting(WORN_KEY, stamp);
    }
}

/// Draw the icon again wherever the running app shows it, after [`choose`]. On the main thread.
pub fn apply(cx: &mut App) {
    for window in cx.windows() {
        let _ = window.update(cx, |_, window, _| dress(window));
    }
    #[cfg(target_os = "macos")]
    dock();
    crate::tray::redraw();
    cx.refresh_windows();
}

/// The user's icon on this window, for the taskbar and Alt-Tab, or the app's own without one. Every
/// window that opens, since the tray and the mini player build the main one again.
pub fn dress(window: &Window) {
    #[cfg(windows)]
    crate::taskbar::set_icon(window, picked().as_ref().map(|p| (p.stamp.as_str(), &p.full)));
    #[cfg(target_os = "linux")]
    {
        const SIDE: u32 = 128;
        let icon = picked().map(|p| fit(&p.full, SIDE));
        window.set_icon(icon.as_ref().map(|i| (SIDE, i.as_raw().as_slice())));
    }
    #[cfg(target_os = "macos")]
    let _ = window;
}

/// The Dock's icon while the app runs, and Cmd-Tab's; without a picked one, the bundle's.
#[cfg(target_os = "macos")]
pub fn dock() {
    use objc2::{AllocAnyThread as _, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let Some(mtm) = MainThreadMarker::new() else { return };
    let image = picked().and_then(|p| {
        let data = NSData::with_bytes(&png(&inset(&p.full)));
        NSImage::initWithData(NSImage::alloc(), &data)
    });
    // SAFETY: AppKit documents nil here as "restore the original icon".
    unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(image.as_deref()) };
}

/// The picture as the Dock's own icons sit, 824 of 1024 with a clear margin, or it stands larger
/// than every icon beside it. One that already keeps clear of its edges stays as it is.
#[cfg(any(target_os = "macos", test))]
fn inset(img: &RgbaImage) -> RgbaImage {
    let side = img.width();
    let edge = |i| [(i, 0), (i, side - 1), (0, i), (side - 1, i)];
    if (0..side).flat_map(edge).all(|(x, y)| img.get_pixel(x, y).0[3] == 0) {
        return img.clone();
    }
    let art = (side * 824 / 1024).max(1);
    let mut out = RgbaImage::new(side, side);
    let at = i64::from((side - art) / 2);
    imageops::replace(&mut out, &fit(img, art), at, at);
    out
}

impl Picked {
    fn new(png: &[u8]) -> image::ImageResult<Self> {
        let img = decode(Cursor::new(png))?.into_rgba8();
        // The Tauri app kept a picture as it was: up to 1024 px, and any shape.
        let side = img.width().max(img.height()).min(KEPT);
        let full = fit(&img, side);
        let small = fit(&full, 64);
        // GPUI draws BGRA, as `widgets::shrink` says.
        let mut bgra = small.clone();
        bgra.chunks_exact_mut(4).for_each(|px| px.swap(0, 2));
        let logo = Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]));
        let mut hash = DefaultHasher::new();
        png.hash(&mut hash);
        Ok(Self { full, small, logo, stamp: format!("{:016x}", hash.finish()) })
    }
}

/// A picture of any kind GPUI reads, the way up its camera says. The picker offers every file, so
/// what this is given may be anything: the size is capped before a pixel is unpacked.
fn decode(r: impl BufRead + Seek) -> image::ImageResult<DynamicImage> {
    let mut reader = ImageReader::new(r).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let turned = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(turned);
    Ok(img)
}

/// `img` whole in a square of `side`, clear beside a picture that is not square. Scaled with its
/// colour multiplied by its alpha: the colour clear pixels happen to carry (black, mostly) would
/// otherwise come out as a dark line around the picture.
pub fn fit(img: &RgbaImage, side: u32) -> RgbaImage {
    if img.dimensions() == (side, side) {
        return img.clone();
    }
    let mut src = img.clone();
    for px in src.chunks_exact_mut(4) {
        let a = u16::from(px[3]);
        px[..3].iter_mut().for_each(|c| *c = (u16::from(*c) * a / 255) as u8);
    }
    let scale = f64::from(side) / f64::from(img.width().max(img.height()));
    let scaled = |d: u32| ((f64::from(d) * scale).round() as u32).clamp(1, side);
    let (w, h) = (scaled(img.width()), scaled(img.height()));
    let mut scaled = imageops::resize(&src, w, h, imageops::FilterType::Lanczos3);
    for px in scaled.chunks_exact_mut(4) {
        let a = u16::from(px[3]).max(1);
        px[..3].iter_mut().for_each(|c| *c = (u16::from(*c) * 255 / a).min(255) as u8);
    }
    let mut out = RgbaImage::new(side, side);
    imageops::replace(&mut out, &scaled, i64::from((side - w) / 2), i64::from((side - h) / 2));
    out
}

fn png(img: &RgbaImage) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).expect("a PNG written to memory");
    out.into_inner()
}

/// Write beside `path` and rename over it, so a write cut short never leaves half a file; the
/// permissions of the one it replaces stay.
fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".limusic-tmp");
    let written = std::fs::write(&tmp, bytes).and_then(|()| {
        if let Ok(old) = std::fs::metadata(path) {
            std::fs::set_permissions(&tmp, old.permissions())?;
        }
        std::fs::rename(&tmp, path)
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Already gone is what was asked for.
fn remove(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The start of the name of a file a launcher or shortcut points at, `app-icon-<stamp>.<ext>`
/// beside the picked one.
#[cfg(not(target_os = "macos"))]
const GIVEN: &str = "app-icon-";

/// Every such file but `keep` gone. The last step of `shell::give`, once nothing points at them.
#[cfg(not(target_os = "macos"))]
fn drop_stale(keep: Option<&Path>) {
    for f in std::fs::read_dir(crate::data_dir()).into_iter().flatten().flatten() {
        if f.file_name().to_string_lossy().starts_with(GIVEN) && Some(&*f.path()) != keep {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// Linux names an icon and lets the icon theme find it, so the user's folder of the theme, read
/// before the system's, gives the launcher, the dock and the notifications theirs with no file of
/// the package touched. An AppImage's launcher entry was written by whatever integrated it (Gear
/// Lever, AppImageLauncher) with an icon of its own: that entry is the user's file, and its icon
/// line is pointed at theirs.
#[cfg(target_os = "linux")]
mod shell {
    use std::path::Path;

    use super::{drop_stale, fit, png, remove, write, Picked, GIVEN};

    /// The sizes the packages install (packaging/linux/packages.sh). All of them: a theme is
    /// searched for a size first and a folder second, so one left out would show the package's.
    const SIZES: [u32; 5] = [32, 64, 128, 256, 512];

    /// The icon an entry named before ours, kept in the entry itself.
    const WAS: &str = "X-Limusic-Icon=";

    /// Whether all of it was given.
    pub fn give(picked: Option<&Picked>, changed: bool) -> bool {
        let Some(data) = dirs::data_dir() else { return true };
        let mut given = true;
        if changed {
            let theme = data.join("icons/hicolor");
            for s in SIZES {
                let file = theme.join(format!("{s}x{s}/apps/{}.png", crate::APP_ID));
                let done = match picked {
                    Some(p) => write(&file, &png(&fit(&p.full, s))),
                    None => remove(&file),
                };
                if let Err(e) = done {
                    tracing::warn!("app icon: {}: {e}", file.display());
                    given = false;
                }
            }
            // GTK (GNOME's shell, most bars) reads a theme again when its folder's time moves.
            let now = std::time::SystemTime::now();
            let _ = std::fs::File::open(&theme).and_then(|dir| dir.set_modified(now));
        }
        let own = picked.map(|p| crate::data_dir().join(format!("{GIVEN}{}.png", p.stamp)));
        if let Some(appimage) = crate::update::installed() {
            if entries(&data.join("applications"), &appimage, picked, own.as_deref()) {
                drop_stale(own.as_deref());
            } else {
                given = false;
            }
        }
        if changed {
            tell_plasma();
        }
        given
    }

    /// The launcher entries that start this AppImage. Whether each has its icon.
    fn entries(dir: &Path, appimage: &Path, picked: Option<&Picked>, own: Option<&Path>) -> bool {
        if let (Some(p), Some(own)) = (picked, own) {
            if !own.is_file() {
                if let Err(e) = write(own, &png(&p.full)) {
                    tracing::warn!("app icon: {}: {e}", own.display());
                    return false;
                }
            }
        }
        let mut given = true;
        let own = own.map(|p| p.to_string_lossy());
        for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = f.path();
            // Not through a link: that file is managed somewhere else (dotfiles, Nix).
            let ours = path.extension().is_some_and(|e| e == "desktop")
                && f.file_type().is_ok_and(|t| t.is_file());
            let Some(text) = ours.then(|| std::fs::read_to_string(&path).ok()).flatten() else {
                continue;
            };
            if !starts(&text, &appimage.to_string_lossy()) {
                continue;
            }
            if let Some(new) = with_icon(&text, own.as_deref()) {
                if let Err(e) = write(&path, new.as_bytes()) {
                    tracing::warn!("app icon: {}: {e}", path.display());
                    given = false;
                }
            }
        }
        given
    }

    /// Whole, bare or in quotes, wherever it stands: `env` or a wrapper may come before it.
    pub(super) fn starts(entry: &str, program: &str) -> bool {
        let edge = |c: Option<char>| c.is_none_or(|c| c.is_whitespace() || "\"'=".contains(c));
        entry.lines().filter_map(|l| l.strip_prefix("Exec=")).any(|run| {
            run.match_indices(program).any(|(at, _)| {
                edge(run[..at].chars().next_back())
                    && edge(run[at + program.len()..].chars().next())
            })
        })
    }

    /// The entry with `icon` for its icon, or with `None` the one it had. `None` when that changes
    /// nothing.
    pub(super) fn with_icon(entry: &str, icon: Option<&str>) -> Option<String> {
        let named = |key| entry.lines().find_map(|l: &str| l.strip_prefix(key));
        let was = named(WAS);
        let icon_line = match icon {
            Some(new) => format!("Icon={new}\n{WAS}{}", was.or_else(|| named("Icon="))?),
            None => format!("Icon={}", was?),
        };
        let mut put = false;
        let mut out = String::with_capacity(entry.len() + 128);
        for line in entry.lines().filter(|l| !l.starts_with(WAS)) {
            // The first is the entry's own; an action further down may have another.
            let mine = !put && line.starts_with("Icon=");
            put |= mine;
            out.push_str(if mine { &icon_line } else { line });
            out.push('\n');
        }
        (out.trim_end() != entry.trim_end()).then_some(out)
    }

    /// Plasma reads its icons again on this signal, KDE's own `KIconLoader::emitChange`; nobody
    /// else listens.
    fn tell_plasma() {
        let _rt = limusic_core::rt::handle().enter();
        let sent = zbus::blocking::Connection::session().and_then(|bus| {
            let to = None::<zbus::names::BusName>;
            bus.emit_signal(to, "/KIconLoader", "org.kde.KIconLoader", "iconChanged", &0i32)
        });
        if let Err(e) = sent {
            tracing::debug!("app icon: Plasma not told: {e}");
        }
    }
}

/// Windows draws the Start menu, the desktop and on Windows 11 the taskbar from the shortcut that
/// starts the app, not from its window (#299). So each of the user's shortcuts to this exe gets the
/// picture, as an .ico: what the dialog behind Properties > Change Icon does. An update's installer
/// writes the Start menu one again, and the launch after it puts the icon back.
#[cfg(windows)]
mod shell {
    use std::path::{Path, PathBuf};

    use windows::core::{Interface as _, Result, HSTRING};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::UI::Shell::{
        IShellLinkW, SHChangeNotify, ShellLink, SHCNE_ASSOCCHANGED, SHCNE_UPDATEITEM, SHCNF_IDLIST,
        SHCNF_PATHW,
    };

    use super::{drop_stale, ico, write, Picked, GIVEN};

    /// Whether every shortcut was given it.
    pub fn give(picked: Option<&Picked>, _changed: bool) -> bool {
        let own = picked.map(|p| crate::data_dir().join(format!("{GIVEN}{}.ico", p.stamp)));
        if let (Some(p), Some(own)) = (picked, &own) {
            if !own.is_file() {
                if let Err(e) = write(own, &ico(&p.full)) {
                    tracing::warn!("app icon: {}: {e}", own.display());
                    return false;
                }
            }
        }
        let Ok(exe) = std::env::current_exe() else { return false };
        let mut given = true;
        // SAFETY: COM for this worker thread alone, let go after its last object.
        unsafe {
            let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let mut moved = false;
            for link in links() {
                match point(&link, &exe, own.as_deref()) {
                    Ok(did) => moved |= did,
                    Err(e) => {
                        tracing::warn!("app icon: {}: {e}", link.display());
                        given = false;
                    }
                }
            }
            if moved {
                // Explorer keeps what it drew for a shortcut until told its icons changed.
                SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
            }
            if com.is_ok() {
                CoUninitialize();
            }
        }
        if given {
            drop_stale(own.as_deref());
        }
        given
    }

    /// The user's shortcuts where Windows shows them: Start and its folders, the desktop, pinned to
    /// the taskbar.
    fn links() -> Vec<PathBuf> {
        let inside =
            |dir: PathBuf| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|f| f.path());
        let roaming = dirs::config_dir();
        let under = |p: &str| roaming.as_ref().map(|r| r.join(p));
        let start = under(r"Microsoft\Windows\Start Menu\Programs");
        let folders = start.clone().into_iter().flat_map(inside).filter(|p| p.is_dir());
        let pins = under(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar");
        folders
            .chain([start, pins, dirs::desktop_dir()].into_iter().flatten())
            .flat_map(inside)
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")))
            .collect()
    }

    /// Point the shortcut at `icon`, or without one back at the exe's own, and say whether it
    /// moved. Only a shortcut to this exe, and only one wearing the exe's icon or an earlier one of
    /// ours: an icon the user gave it in Windows stays.
    unsafe fn point(link: &Path, exe: &Path, icon: Option<&Path>) -> Result<bool> {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL)?;
        let file: IPersistFile = shell.cast()?;
        let path = HSTRING::from(link);
        // One that cannot be read is no shortcut of ours.
        if file.Load(&path, STGM_READ).is_err() {
            return Ok(false);
        }
        let mut buf = [0u16; 1024];
        shell.GetPath(&mut buf, std::ptr::null_mut(), 0)?;
        if !same(&text(&buf), exe) {
            return Ok(false);
        }
        let (mut buf, mut index) = ([0u16; 1024], 0);
        shell.GetIconLocation(&mut buf, &mut index)?;
        let now = text(&buf);
        let (dir, name) = (Path::new(&now).parent(), Path::new(&now).file_name());
        let ours = dir.is_some_and(|d| same_path(d, &crate::data_dir()))
            && name.is_some_and(|n| n.to_string_lossy().starts_with(GIVEN));
        let wanted = icon.map(|i| i.to_string_lossy().into_owned()).unwrap_or_default();
        if !(now.is_empty() || ours || same(&now, exe))
            || now.eq_ignore_ascii_case(&wanted)
            || (icon.is_none() && !ours)
        {
            return Ok(false);
        }
        shell.SetIconLocation(&HSTRING::from(wanted), 0)?;
        file.Save(&path, true)?;
        SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(path.as_ptr().cast()), None);
        tracing::info!("app icon: {}", link.display());
        Ok(true)
    }

    fn text(buf: &[u16]) -> String {
        String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(buf.len())])
    }

    fn same(a: &str, b: &Path) -> bool {
        same_path(Path::new(a), b)
    }

    /// Windows reads paths in any case.
    fn same_path(a: &Path, b: &Path) -> bool {
        a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
    }
}

/// An .ico of `img`: a directory of the sizes Windows draws (100% to 200% of 16, 24, 32 and 48),
/// each a PNG, as Windows has read them since Vista.
#[cfg(any(windows, test))]
fn ico(img: &RgbaImage) -> Vec<u8> {
    const SIZES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 96, 256];
    let pngs = SIZES.map(|s| png(&fit(img, s)));
    let mut out = [0u16, 1, SIZES.len() as u16].map(u16::to_le_bytes).concat();
    let mut at = 6 + 16 * SIZES.len() as u32;
    for (side, png) in SIZES.into_iter().zip(&pngs) {
        // 256 is written 0; then no palette, one plane, 32 bits.
        out.extend([side as u8, side as u8, 0, 0, 1, 0, 32, 0]);
        out.extend((png.len() as u32).to_le_bytes());
        out.extend(at.to_le_bytes());
        at += png.len() as u32;
    }
    out.extend(pngs.concat());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];

    fn solid(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, image::Rgba(RED))
    }

    #[test]
    fn a_picture_is_kept_whole_in_a_square() {
        let out = fit(&solid(200, 100), 64);
        assert_eq!(out.dimensions(), (64, 64));
        // Clear above and below, the picture across the middle.
        assert_eq!(out.get_pixel(32, 4).0[3], 0);
        assert_eq!(out.get_pixel(32, 60).0[3], 0);
        assert_eq!(out.get_pixel(1, 32).0, RED);
        // A sliver still has a pixel to show, and a small one grows.
        assert_eq!(fit(&solid(1000, 1), 32).get_pixel(16, 15).0[3], 255);
        assert_eq!(fit(&solid(3, 3), 32).get_pixel(16, 16).0, RED);
    }

    #[test]
    fn clear_pixels_leave_no_dark_edge() {
        // A white disc on black clear pixels: scaled, every pixel still showing is white.
        let mut img = RgbaImage::new(200, 200);
        for (x, y, px) in img.enumerate_pixels_mut() {
            if (x as i32 - 100).pow(2) + (y as i32 - 100).pow(2) < 80 * 80 {
                px.0 = [255; 4];
            }
        }
        let out = fit(&img, 32);
        assert!(out.pixels().any(|p| (30..200).contains(&p.0[3])), "a soft edge");
        for p in out.pixels().filter(|p| p.0[3] > 30) {
            assert!(p.0[..3].iter().all(|c| *c > 240), "{:?}", p.0);
        }
    }

    #[test]
    fn the_tauri_apps_file_is_read_as_it_left_it() {
        // It kept the picked PNG byte for byte: up to 1024 px, not always square.
        let picked = Picked::new(&png(&solid(1024, 600))).unwrap();
        assert_eq!(picked.full.dimensions(), (KEPT, KEPT));
        assert_eq!(picked.small.dimensions(), (64, 64));
        assert_eq!(picked.small.get_pixel(32, 32).0, RED);
        // Never blown up: a small one stays its size.
        assert_eq!(Picked::new(&png(&solid(48, 48))).unwrap().full.dimensions(), (48, 48));
        // Another picture is another name on disk.
        assert_ne!(picked.stamp, Picked::new(&png(&solid(1024, 601))).unwrap().stamp);
    }

    #[test]
    fn what_is_no_picture_is_refused() {
        assert!(decode(Cursor::new(b"\x89PNG\r\n\x1a\nnot really")).is_err());
        assert!(decode(Cursor::new(b"#!/bin/sh\necho hello")).is_err());
        assert!(decode(Cursor::new(b"")).is_err());
        // A header alone, asking for 60000 x 60000: turned down for its size, not unpacked.
        let mut huge = png(&solid(1, 1));
        huge[16..24].copy_from_slice(&[0, 0, 0xea, 0x60, 0, 0, 0xea, 0x60]);
        assert!(decode(Cursor::new(huge)).is_err());
    }

    #[test]
    fn the_formats_people_have_all_open() {
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::WebP,
            ImageFormat::Gif,
            ImageFormat::Bmp,
        ] {
            let mut out = Cursor::new(Vec::new());
            DynamicImage::ImageRgba8(solid(40, 40)).to_rgb8().write_to(&mut out, format).unwrap();
            out.set_position(0);
            assert_eq!(decode(out).unwrap().width(), 40, "{format:?}");
        }
        assert_eq!(decode(Cursor::new(ico(&solid(300, 300)))).unwrap().width(), 256);
    }

    #[test]
    fn the_dock_gets_a_margin_unless_the_picture_has_one() {
        let out = inset(&solid(256, 256));
        assert_eq!(out.dimensions(), (256, 256));
        assert_eq!(out.get_pixel(10, 128).0[3], 0);
        assert_eq!(out.get_pixel(128, 128).0, RED);
        assert_eq!(inset(&out), out);
    }

    #[test]
    fn the_ico_holds_every_size_where_its_directory_says() {
        let bytes = ico(&solid(512, 512));
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        assert_eq!(bytes[..6], [0, 0, 1, 0, 9, 0]);
        let mut end = 0;
        for i in 0..9 {
            let entry = 6 + 16 * i;
            let (len, at) = (u32_at(entry + 8), u32_at(entry + 12));
            let img = decode(Cursor::new(&bytes[at..at + len])).unwrap();
            assert_eq!(img.width() as u8, bytes[entry]);
            end = at + len;
        }
        assert_eq!(end, bytes.len());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_launcher_entry_gets_the_icon_and_gives_it_back() {
        use super::shell::with_icon;
        let entry = "[Desktop Entry]\nName=Limusic\nExec=/apps/limusic.AppImage %U\n\
                     Icon=/apps/.icons/limusic\n\n[Desktop Action x]\nIcon=other\n";
        let a = with_icon(entry, Some("/data/app-icon-a.png")).unwrap();
        assert!(a.contains("\nIcon=/data/app-icon-a.png\n"), "{a}");
        assert!(a.contains("\nIcon=other\n"), "{a}");
        // Again changes nothing; another picture keeps the first icon to go back to.
        assert_eq!(with_icon(&a, Some("/data/app-icon-a.png")), None);
        let b = with_icon(&a, Some("/data/app-icon-b.png")).unwrap();
        assert!(!b.contains("app-icon-a"), "{b}");
        assert_eq!(with_icon(&b, None).unwrap(), entry);
        // An entry never given one is left alone, and so is one that names no icon.
        assert_eq!(with_icon(entry, None), None);
        assert_eq!(with_icon("[Desktop Entry]\nName=x\n", Some("/a.png")), None);
    }

    /// The path the packages write: a notification names the icon only where it is.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_installed_icon_is_found_where_the_packages_put_it() {
        let dir = std::env::temp_dir().join(format!("limusic-icon-{}", std::process::id()));
        let (empty, share) = (dir.join("empty"), dir.join("share"));
        let apps = share.join("icons/hicolor/128x128/apps");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join("limusic-native.png"), BUNDLED).unwrap();
        let found = [installed([empty.clone()].into_iter()), installed([empty, share].into_iter())];
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, [false, true]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_entry_is_ours_by_the_whole_program_it_starts() {
        use super::shell::starts;
        let ours = |run: &str| starts(&format!("Name=x\nExec={run}\n"), "/my apps/l.AppImage");
        assert!(ours("/my apps/l.AppImage"));
        assert!(ours("\"/my apps/l.AppImage\" %U"));
        assert!(ours("env A=1 '/my apps/l.AppImage' %U"));
        assert!(!ours("/my apps/l.AppImage.backup %U"));
        assert!(!ours("/old/my apps/l.AppImage"));
        assert!(!ours("/usr/bin/other"));
    }
}
