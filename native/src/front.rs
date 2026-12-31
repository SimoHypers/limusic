//! What the engine and GPUI need from this app: the engine's [`Frontend`] (UI events into a
//! channel the window drains), GPUI's HTTP client (covers fetched through the engine's own client,
//! so they honour the proxy setting), and the bundled icons.

use std::borrow::Cow;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

use gpui::{AssetSource, SharedString};
use http_client::{http::HeaderValue, AsyncBody, HttpClient, Request, Response, Url};
use limusic_core::host::{self, Frontend};
use tokio::sync::mpsc::UnboundedSender;

/// What the engine tells the window.
pub enum Msg {
    /// A UI event by name, its payload as JSON (the same ones the web UI listens to).
    Event(String, String),
    /// Show and focus the window: an MPRIS Raise, a second launch handing off to us, the tray.
    Raise,
    /// A link handed in from outside (#348): `limusic-native <link>` at launch, a second launch
    /// through the single-instance guard, or a `limusic://` open on macOS. Raw strings, as from
    /// the Tauri app's `LAUNCH_ARGS`: the window decides what a link means, once.
    OpenLink(Vec<String>),
    /// A global hotkey pressed, or what the system or desktop made of the bindings (D104).
    Hotkey(crate::hotkeys::News),
    /// A song started and `track_notifications` is on: the window decides whether it notifies.
    Notify {
        title: String,
        artists: String,
        even_focused: bool,
    },
    /// The tray's Quit and Restart.
    Quit,
    Restart,
    /// The tray's menu wants relabelling on the main thread (Windows and macOS, `tray::sync`).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    TrayMenu,
}

/// What a launch's arguments ask of the running app: a `--hotkey <action>` a desktop bound runs
/// that action and leaves the window where it is; anything else shows the window and opens the
/// arguments as a link.
pub fn handed(args: Vec<String>) -> Vec<Msg> {
    if let Some(action) = limusic_core::hotkeys::hotkey_arg(&args) {
        return vec![Msg::Hotkey(crate::hotkeys::News::Pressed(action.to_owned()))];
    }
    let mut out = vec![Msg::Raise];
    if !args.is_empty() {
        out.push(Msg::OpenLink(args));
    }
    out
}

pub struct NativeFront(pub UnboundedSender<Msg>);

impl Frontend for NativeFront {
    fn emit_json(&self, event: &str, json: String) {
        let _ = self.0.send(Msg::Event(event.to_owned(), json));
    }

    fn raise(&self) {
        let _ = self.0.send(Msg::Raise);
    }

    /// The taskbar preview's play/pause button (taskbar.rs).
    #[cfg(windows)]
    fn set_playing(&self, playing: bool) {
        crate::taskbar::set_playing(playing);
    }

    /// The taskbar preview's buttons grey out while nothing is current.
    #[cfg(windows)]
    fn now_playing(&self, item: Option<&innertube::SongItem>) {
        crate::taskbar::set_loaded(item.is_some());
    }

    fn notify_track(&self, title: &str, artists: &str, even_focused: bool) {
        let (title, artists) = (title.to_owned(), artists.to_owned());
        let _ = self.0.send(Msg::Notify { title, artists, even_focused });
    }

    fn tray_playing(&self, playing: bool) {
        crate::tray::set_playing(playing);
    }

    fn heal_session(
        &self,
        state: std::sync::Arc<limusic_core::state::AppState>,
    ) -> host::BoxFuture {
        Box::pin(crate::signin::heal(state))
    }

    /// mpv renders music videos off screen for the window to draw (ui/video.rs).
    fn native_video(&self) -> bool {
        true
    }
}

/// GPUI's `img(url)` loads through this.
pub struct Http;

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

impl HttpClient for Http {
    fn user_agent(&self) -> Option<&HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(&self, req: Request<AsyncBody>) -> BoxFuture<anyhow::Result<Response<AsyncBody>>> {
        let url = req.uri().to_string();
        if let Some(body) = FETCHED.lock().unwrap().get(&url) {
            return Box::pin(async move { Ok(Response::builder().status(200).body(body.into())?) });
        }
        // reqwest needs tokio; GPUI's executor is not one.
        let job = limusic_core::rt::spawn(async move {
            let resp = limusic_core::http::client().get(&url).send().await?;
            let status = resp.status().as_u16();
            anyhow::Ok((url, status, resp.bytes().await?.to_vec()))
        });
        Box::pin(async move {
            let (url, status, body) = job.await??;
            if status == 200 {
                FETCHED.lock().unwrap().put(url, body.clone());
            }
            Ok(Response::builder().status(status).body(AsyncBody::from(body))?)
        })
    }
}

/// Pictures as they came off the network, the newest up to `KEEP_FETCHED`: a cover the cover cache
/// let go (`ui/covers.rs`, D51) decodes again from here instead of downloading again. A 400 px
/// cover is tens of KB here and 640 KB decoded.
static FETCHED: Mutex<Fetched> = Mutex::new(Fetched { by_url: None, bytes: 0, tick: 0 });
const KEEP_FETCHED: usize = 24 << 20;

struct Fetched {
    by_url: Option<HashMap<String, (Vec<u8>, u64)>>,
    bytes: usize,
    tick: u64,
}

impl Fetched {
    fn get(&mut self, url: &str) -> Option<Vec<u8>> {
        self.tick += 1;
        let (body, used) = self.by_url.as_mut()?.get_mut(url)?;
        *used = self.tick;
        Some(body.clone())
    }

    fn put(&mut self, url: String, body: Vec<u8>) {
        self.tick += 1;
        let map = self.by_url.get_or_insert_with(HashMap::new);
        self.bytes += body.len();
        if let Some((old, _)) = map.insert(url, (body, self.tick)) {
            self.bytes -= old.len();
        }
        while self.bytes > KEEP_FETCHED {
            let Some(oldest) =
                map.iter().min_by_key(|(_, (_, used))| *used).map(|(u, _)| u.clone())
            else {
                break;
            };
            let (body, _) = map.remove(&oldest).expect("found above");
            self.bytes -= body.len();
        }
    }
}

macro_rules! icons {
    ($($name:ident),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[$(
            (concat!("icons/", stringify!($name), ".svg"),
             include_bytes!(concat!("../assets/icons/", stringify!($name), ".svg"))),
        )*];
    };
}

// HugeIcons, exported by `icons.mjs`. Add the name here and run the script. `LogoMark` is the app's
// own logo (`LogoMark.svelte`), the cover placeholder.
icons!(
    Add01Icon,
    AiAudioIcon,
    Alert02Icon,
    AlertCircleIcon,
    ArrowAllDirectionIcon,
    ArrowDown01Icon,
    ArrowDown02Icon,
    ArrowDownBigIcon,
    ArrowDownRight01Icon,
    ArrowDownWideNarrowIcon,
    ArrowExpand01Icon,
    ArrowLeft01Icon,
    ArrowRight01Icon,
    ArrowTurnBackwardIcon,
    ArrowUp01Icon,
    ArrowUpBigIcon,
    ArrowUpDownIcon,
    ArrowUpNarrowWideIcon,
    ArrowUpRight01Icon,
    AudioLinesIcon,
    Bookmark02Icon,
    BookmarkAdd02Icon,
    BookmarkCheck02Icon,
    BookmarkMinus02Icon,
    BookPlusIcon,
    BulbIcon,
    Calendar03Icon,
    CameraVideoIcon,
    Cancel01Icon,
    CdIcon,
    CharacterPhoneticIcon,
    Chart02Icon,
    CheckmarkBadge01Icon,
    CheckmarkCircle02Icon,
    CheckmarkCircle03Icon,
    ClipboardIcon,
    ClipboardPasteIcon,
    Clock01Icon,
    ColorsIcon,
    Comment01Icon,
    CloudIcon,
    CloudUploadIcon,
    Coffee02Icon,
    ComputerIcon,
    ComputerPhoneSyncIcon,
    ComputerSettingsIcon,
    Copy01Icon,
    CopyIconFlip,
    CrownIcon,
    CursorMagicSelection04Icon,
    DashboardSquare02Icon,
    DashboardSquareAddIcon,
    DashboardSquareRemoveIcon,
    Database02Icon,
    DatabaseExportIcon,
    DatabaseRestoreIcon,
    Delete02Icon,
    DiscordIcon,
    Download04Icon,
    DriveIcon,
    DynamicShuffleIcon,
    EarIcon,
    Eraser01Icon,
    Exchange01Icon,
    ExplicitIcon,
    EyeIcon,
    FavouriteIcon,
    File01Icon,
    FavouriteIconFill,
    FileExportIcon,
    FileImportIcon,
    FilterHorizontalIcon,
    FireIcon,
    Flag02Icon,
    Folder01Icon,
    FolderAddIcon,
    FolderEditIcon,
    FolderLibraryIcon,
    FolderOpenIcon,
    FolderRemoveIcon,
    FolderTransferIcon,
    FolderUpIcon,
    FullScreenIcon,
    GoBackward5SecIcon,
    GoBackward10SecIcon,
    GoBackward15SecIcon,
    GoBackward30SecIcon,
    GoBackward60SecIcon,
    GoForward5SecIcon,
    GoForward10SecIcon,
    GoForward15SecIcon,
    GoForward30SecIcon,
    GoForward60SecIcon,
    Globe02Icon,
    GridViewIcon,
    GuitarIcon,
    HardDriveIcon,
    HeadphonesIcon,
    HighlighterIcon,
    HistoryIcon,
    Home01Icon,
    HourglassIcon,
    ImageAdd02Icon,
    IncognitoIcon,
    InfinityIcon,
    InformationCircleIcon,
    IterationCcwIcon,
    Key01Icon,
    KeyboardIcon,
    LastFmIcon,
    LayerAddIcon,
    LibraryIcon,
    ListenBrainzIcon,
    Link01Icon,
    Link04Icon,
    LinkSquare02Icon,
    ListRestartIcon,
    ListViewIcon,
    Loading03Icon,
    LockIcon,
    LogoMark,
    Logout01Icon,
    Logout03Icon,
    MagicWand01Icon,
    Maximize01Icon,
    MaximizeScreenIcon,
    Mic01Icon,
    MicVocalIcon,
    Minimize01Icon,
    MinimizeIcon,
    MinimizeScreenIcon,
    MinusSignIcon,
    MonitorSmartphoneIcon,
    Moon02Icon,
    MoreHorizontalIcon,
    MoreVerticalIcon,
    Motion01Icon,
    Music02IconFill,
    MusicNote01Icon,
    MusicNote03Icon,
    MusicNoteSquare02Icon,
    NextIcon,
    NoInternetIcon,
    Notification01Icon,
    Notification01IconFill,
    PaintBoardIcon,
    PauseIcon,
    PencilEdit02Icon,
    Pin02Icon,
    PinIcon,
    PinOffIcon,
    PlayCircleIcon,
    PlayIcon,
    PlayListAddIcon,
    PlayListIcon,
    PlayListRemoveIcon,
    Playlist02Icon,
    PlaylistIcon,
    PlusSignIcon,
    PreferenceVerticalIcon,
    PreviousIcon,
    Queue01Icon,
    Radio02Icon,
    Redo02Icon,
    Refresh01Icon,
    Refresh03Icon,
    Remove01Icon,
    RepeatIcon,
    RepeatOne01Icon,
    RowInsertIcon,
    ScissorIcon,
    Search01Icon,
    SearchList01Icon,
    SendIcon,
    SentIcon,
    SmilePlusIcon,
    ServerStack01Icon,
    Settings01Icon,
    Settings02Icon,
    Share08Icon,
    ShuffleIcon,
    SidebarLeftIcon,
    SmileIcon,
    Sorting01Icon,
    SparklesIcon,
    Speaker01Icon,
    SpotifyIcon,
    SquareArrowRightDoubleIcon,
    SquareIcon,
    SquareLock02Icon,
    SquareStackIcon,
    StarAward02Icon,
    StarIcon,
    SuggestedIcon,
    Sun01Icon,
    Sun03Icon,
    SunriseIcon,
    SunsetIcon,
    Tap01Icon,
    TaskDone01Icon,
    TextFontIcon,
    TheaterIcon,
    ThumbsUpIcon,
    ThumbsUpIconFill,
    ThumbsDownIcon,
    ThumbsDownIconFill,
    Tick02Icon,
    Timer01Icon,
    TranslateIcon,
    Tv01Icon,
    Undo02Icon,
    Unlink04Icon,
    UsbIcon,
    UserBlock01Icon,
    UserCheck01Icon,
    UserCircleIcon,
    UserGroup02Icon,
    UserGroupIcon,
    UserIcon,
    UserListIcon,
    UserMinus01Icon,
    UserMultiple02Icon,
    UserMultipleIcon,
    UserRemove01Icon,
    UserSharingIcon,
    UserStar01Icon,
    Video01Icon,
    VideoOffIcon,
    ViewIcon,
    VolumeHighIcon,
    VolumeLowIcon,
    VolumeMute02Icon,
    Vynil02Icon,
    Vynil03Icon,
    ArrowDownDoubleIcon,
    ArrowUpDoubleIcon,
    DashboardSquareEditIcon,
    DragDropVerticalIcon,
    ViewOffSlashIcon,
    YoutubeIcon,
    UserAdd01Icon,
    SmartPhone01Icon,
    Camera01Icon,
    LaptopIcon,
    ViewOffIcon,
    WifiDisconnected01Icon,
    // Makers' own marks, in one colour (Simple Icons, CC0).
    OllamaLogo,
    OpenAiLogo,
    OpenRouterLogo,
);

pub struct Assets;

/// The icons gpui-component draws inside its own menus, dialogs and inputs, by the path it asks
/// for, as the HugeIcons the rest of the app uses.
const KIT: &[(&str, &str)] = &[
    ("icons/check.svg", "icons/Tick02Icon.svg"),
    ("icons/circle-check.svg", "icons/CheckmarkCircle02Icon.svg"),
    ("icons/circle-x.svg", "icons/AlertCircleIcon.svg"),
    ("icons/info.svg", "icons/InformationCircleIcon.svg"),
    ("icons/loader.svg", "icons/Loading03Icon.svg"),
    ("icons/chevron-right.svg", "icons/ArrowRight01Icon.svg"),
    ("icons/chevron-down.svg", "icons/ArrowDown01Icon.svg"),
    ("icons/close.svg", "icons/Cancel01Icon.svg"),
    ("icons/search.svg", "icons/Search01Icon.svg"),
    // The switch in a password field.
    ("icons/eye.svg", "icons/ViewIcon.svg"),
    ("icons/eye-off.svg", "icons/ViewOffSlashIcon.svg"),
    // The titlebar's window buttons, as the web titlebar draws them.
    ("icons/window-minimize.svg", "icons/MinusSignIcon.svg"),
    ("icons/window-maximize.svg", "icons/SquareIcon.svg"),
    ("icons/window-restore.svg", "icons/CopyIconFlip.svg"),
    ("icons/window-close.svg", "icons/Cancel01Icon.svg"),
];

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if let Some(path) = path.strip_prefix("soft/") {
            return Ok(self.load(path)?.map(|svg| Cow::Owned(soften(&svg))));
        }
        let path = KIT.iter().find(|(kit, _)| *kit == path).map_or(path, |(_, ours)| ours);
        Ok(ICONS.iter().find(|(p, _)| *p == path).map(|(_, b)| Cow::Borrowed(*b)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS.iter().filter(|(p, _)| p.starts_with(path)).map(|(p, _)| (*p).into()).collect())
    }
}

/// An icon to draw while it scales (`soft/icons/...`): blurred by 0.4 of its 24 units (a quarter to
/// half a pixel at 16 to 28 px), so its edges are about a pixel wide. GPUI rasterizes an SVG at twice
/// its size and scales it on the GPU, sampling at pixel centres: its own edges, a third of a pixel
/// wide, cross each pixel in a jump and a slow scale reads as steps.
fn soften(svg: &[u8]) -> Vec<u8> {
    let svg = String::from_utf8_lossy(svg);
    let (Some(open), Some(close)) = (svg.find('>'), svg.rfind("</svg>")) else {
        return svg.into_owned().into_bytes();
    };
    let blur = r#"<defs><filter id="soft" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="0.4"/></filter></defs>"#;
    format!(r#"{}{blur}<g filter="url(#soft)">{}</g></svg>"#, &svg[..=open], &svg[open + 1..close])
        .into_bytes()
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_icon_loads() {
        use gpui::AssetSource;
        for (path, _) in super::ICONS {
            let svg = super::Assets.load(path).unwrap().unwrap();
            assert!(svg.starts_with(b"<svg"), "{path}");
            let soft = super::Assets.load(&format!("soft/{path}")).unwrap().unwrap();
            assert!(soft.starts_with(b"<svg") && soft.ends_with(b"</g></svg>"), "{path}");
        }
        assert!(super::Assets.load("icons/Nope.svg").unwrap().is_none());
        for (kit, _) in super::KIT {
            assert!(super::Assets.load(kit).unwrap().is_some(), "{kit}");
        }
    }

    /// An exported icon left out of `icons!` draws nothing, with no error anywhere.
    #[test]
    fn every_exported_icon_is_listed() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons");
        for entry in std::fs::read_dir(dir).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let path = format!("icons/{name}");
            assert!(super::ICONS.iter().any(|(p, _)| *p == path), "{name} is not in icons!()");
        }
    }

    /// An icon named in the code but never exported draws an empty box (the review card did).
    #[test]
    fn every_named_icon_is_exported() {
        fn walk(dir: &std::path::Path, missing: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, missing);
                    continue;
                }
                let Ok(src) = std::fs::read_to_string(&path) else { continue };
                // Every piece between quotes: a char literal of a quote would throw off odd/even.
                for name in src.split('"') {
                    let named = name.len() > 4
                        && name.ends_with("Icon")
                        && name.starts_with(|c: char| c.is_ascii_uppercase())
                        && name.chars().all(|c| c.is_ascii_alphanumeric());
                    let file = format!("icons/{name}.svg");
                    if named && !super::ICONS.iter().any(|(p, _)| *p == file) {
                        missing.push(format!("{name} ({})", path.display()));
                    }
                }
            }
        }
        let mut missing = Vec::new();
        walk(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")), &mut missing);
        assert!(missing.is_empty(), "run icons.mjs for: {missing:?}");
    }
}
