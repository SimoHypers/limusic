//! The app updates itself (D86, D87, D142). A beta is a prerelease of its own (`native-v<version>`), a
//! stable release is GitHub's Latest (`v<version>`), and the permanent `native` prerelease holds the
//! channel's `latest.json`, and `beta.json` for who asked for betas (D195), in the Tauri updater's format and signed with its key. The release workflow
//! (`.github/workflows/native-release.yml`) ships each system's installer, and an update arrives in
//! the shape the copy was installed in: on Linux the AppImage, renamed over the running one; on
//! macOS the `.app`, swapped whole; on Windows the setup, run silently once this copy has quit.
//!
//! On Linux and macOS the new copy is started before this one quits and waits for it to exit
//! (`wait_for_parent`); on Windows the setup waits, installs, and starts it.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use base64::Engine as _;

/// The channel's manifest: the `native` prerelease, moved to each release as it is published. Not
/// the Latest release's own `latest.json`: that one is the classic app's (D142).
const MANIFEST: &str = "https://github.com/SimoHypers/limusic/releases/download/native/latest.json";
/// The Tauri app's updater key: every Limusic build is signed with it.
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDk0MENDMzA1NUFGMDI0NTQKUldSVUpQQmFCY01NbENPbW9XOTRvVU9YQ2lCQytOU2RyeDhHNFhkWHlNc1dITkFmbkd1ZTBlM1gK";
/// Beside the AppImage or the `.app`, what the update is written or unpacked into before the swap.
#[cfg_attr(windows, allow(dead_code))]
const NEW: &str = ".limusic-new";
/// What the replaced `.app` is renamed to; the next launch deletes it (`clean`).
#[cfg_attr(windows, allow(dead_code))]
const OLD: &str = ".limusic-old";
/// Set on the copy `relaunch` starts.
const RELAUNCH: &str = "LIMUSIC_RELAUNCH";
/// The classic (Tauri) app's own channel: its latest release, under the bare `<os>-<arch>` keys.
const CLASSIC_MANIFEST: &str =
    "https://github.com/SimoHypers/limusic/releases/latest/download/latest.json";
/// The classic app's downloads, for a copy that cannot put it in its own place.
pub const CLASSIC_PAGE: &str = "https://github.com/SimoHypers/limusic/releases/latest";
/// The shared row the classic app reads at its start to hand its launches to this app (D119):
/// written by its Try the new Limusic, deleted by Back to the classic app.
pub const FRONT_KEY: &str = "native_front";
/// What starts this copy, for that hand-over: the AppImage, the `.app` or the exe.
pub const EXE_KEY: &str = "native_exe";
/// Set by the first start whose window stayed up, on Windows: the next one retires the classic app
/// (takeover.rs). Back to the classic app deletes it, so a return here has to prove itself again.
pub const RAN_KEY: &str = "native_ran";
/// Set by a launch from the classic app: the pid of the copy to wait for (`wait_for_switch`).
const SWITCH: &str = "LIMUSIC_SWITCH";
/// `limusic-native --start-after <pid> <program> [args]`: Back to the classic app's waiter on
/// Windows (`start_after_exit`), handled first in `main`.
#[cfg_attr(not(windows), allow(dead_code))]
pub const START_AFTER: &str = "--start-after";

/// A newer build the channel offers this system.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    url: String,
    signature: String,
}

impl Update {
    /// A made-up offer, for the bell's samples (`LIMUSIC_BELL_DEMO`, debug builds).
    pub fn sample(version: &str) -> Self {
        Update { version: version.into(), url: String::new(), signature: String::new() }
    }

    /// Its release on GitHub, for the notes and the manual download.
    pub fn page(&self) -> String {
        release_page(&self.version)
    }
}

/// A beta's tag is `native-v<version>`, a stable release's `v<version>` (native-release.yml).
pub fn release_page(version: &str) -> String {
    let kind = if version.contains('-') { "native-v" } else { "v" };
    format!("https://github.com/SimoHypers/limusic/releases/tag/{kind}{version}")
}

/// The version a release's tag names, when it is one of this app's: the classic app's end at 1.x.
fn tag_version(tag: &str) -> Option<&str> {
    let version = tag.strip_prefix("native-v").or_else(|| tag.strip_prefix('v'))?;
    (semver::Version::parse(version).ok()?.major >= 2).then_some(version)
}

/// The manifest's key for this system's installer, as the Tauri updater names them. The bare
/// `<os>-<arch>` keys stay out of the manifest: test builds from before the installers read those,
/// and could not install what an installer key points at.
fn platform() -> String {
    let (os, kind) = match std::env::consts::OS {
        "macos" => ("darwin", "app"),
        "windows" => ("windows", "nsis"),
        os => (os, "appimage"),
    };
    format!("{os}-{}-{kind}", std::env::consts::ARCH)
}

/// What `manifest` offers `platform`, when it is newer than `current`. Never an older one: a
/// broken release is fixed by a newer one, so dev and test builds ahead of the channel stay put.
fn pick(
    manifest: &serde_json::Value,
    current: &str,
    platform: &str,
) -> Result<Option<Update>, String> {
    let version = manifest["version"].as_str().ok_or("the manifest names no version")?;
    let version = version.trim_start_matches('v');
    let parse = |v: &str| semver::Version::parse(v).map_err(|e| format!("version {v}: {e}"));
    if parse(version)? <= parse(current)? {
        return Ok(None);
    }
    entry(manifest, platform).map(Some)
}

/// `platform`'s build in `manifest`, whatever its version.
fn entry(manifest: &serde_json::Value, platform: &str) -> Result<Update, String> {
    let version = manifest["version"].as_str().ok_or("the manifest names no version")?;
    let version = version.trim_start_matches('v');
    let entry = &manifest["platforms"][platform];
    match (entry["url"].as_str(), entry["signature"].as_str()) {
        (Some(url), Some(signature)) => Ok(Update {
            version: version.to_owned(),
            url: url.to_owned(),
            signature: signature.to_owned(),
        }),
        _ => Err(format!("{version} has no build for {platform}")),
    }
}

/// One native release's notes: its GitHub description, verbatim markdown (the Tauri app's
/// `ReleaseNote`).
#[derive(Clone, Debug, PartialEq)]
pub struct Notes {
    pub version: String,
    /// `YYYY-MM-DD`, empty when GitHub gives none.
    pub date: String,
    pub body: String,
}

/// Every native release's notes, newest first, read from GitHub's releases API so the release
/// description stays the changelog's only source. Kept for the process once read: they change only
/// when a release is cut, and GitHub allows 60 requests an hour without a token. Read again when
/// `need` names a version the kept list lacks (an update published since).
pub async fn release_notes(need: Option<String>) -> Result<Vec<Notes>, String> {
    static KEPT: std::sync::Mutex<Option<Vec<Notes>>> = std::sync::Mutex::new(None);
    if let Some(kept) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if need.as_ref().is_none_or(|v| kept.iter().any(|n| &n.version == v)) {
            return Ok(kept.clone());
        }
    }
    // shortcut: one page, GitHub's largest (100), shared with the Tauri app's releases and RCs; the
    // oldest previews drop off it in time. Page through if older notes are ever missed.
    let body = limusic_core::http::client()
        .get("https://api.github.com/repos/SimoHypers/limusic/releases?per_page=100")
        .header("User-Agent", user_agent())
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .bytes()
        .await
        .map_err(|e| e.to_string())?;
    let list: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("the releases: {e}"))?;
    let notes = native_notes(&list);
    *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = Some(notes.clone());
    Ok(notes)
}

/// This app's releases in GitHub's list, drafts left out. The permanent `native` prerelease (the
/// manifest's home) has no version and drops out with the classic app's.
fn native_notes(list: &serde_json::Value) -> Vec<Notes> {
    let list = list.as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .filter(|r| !r["draft"].as_bool().unwrap_or(false))
        .filter_map(|r| {
            let version = tag_version(r["tag_name"].as_str()?)?;
            let date = r["published_at"].as_str().and_then(|d| d.split('T').next());
            Some(Notes {
                version: version.to_owned(),
                date: date.unwrap_or_default().to_owned(),
                body: r["body"].as_str().unwrap_or_default().to_owned(),
            })
        })
        .collect()
}

fn user_agent() -> String {
    format!("Limusic/{} (https://github.com/SimoHypers/limusic)", env!("CARGO_PKG_VERSION"))
}

/// Asks the channel, and with `beta` its list of betas too. `LIMUSIC_UPDATE_MANIFEST` points it
/// elsewhere for a test; the signature is still checked against the real key.
pub async fn check(beta: bool) -> Result<Option<Update>, String> {
    let url = std::env::var("LIMUSIC_UPDATE_MANIFEST").unwrap_or_else(|_| MANIFEST.into());
    let (current, platform) = (env!("CARGO_PKG_VERSION"), platform());
    let stable = pick(&fetch(&url).await?, current, &platform);
    if !beta {
        return stable;
    }
    let betas = fetch(&beta_manifest(&url)).await;
    newest(stable, betas.and_then(|m| pick(&m, current, &platform)))
}

/// The list of betas, beside the channel's own.
fn beta_manifest(manifest: &str) -> String {
    let dir = manifest.rsplit_once('/').map_or(manifest, |(dir, _)| dir);
    format!("{dir}/beta.json")
}

/// The newer of the two offers: a stable release passes the beta before it. A list of betas that
/// can't be read, or has no build for this system, never holds a regular release back.
fn newest(
    stable: Result<Option<Update>, String>,
    beta: Result<Option<Update>, String>,
) -> Result<Option<Update>, String> {
    let beta = beta.unwrap_or_else(|e| {
        tracing::info!("the list of betas: {e}");
        None
    });
    let Some(beta) = beta else { return stable };
    let version = |u: &Update| semver::Version::parse(&u.version).ok();
    match stable {
        Ok(Some(stable)) if version(&stable) > version(&beta) => Ok(Some(stable)),
        _ => Ok(Some(beta)),
    }
}

/// The classic app's newest release for this system, older than this build by design: Back to the
/// classic app takes whatever its channel names.
pub async fn classic() -> Result<Update, String> {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    };
    entry(&fetch(CLASSIC_MANIFEST).await?, &format!("{os}-{}", std::env::consts::ARCH))
}

async fn fetch(manifest: &str) -> Result<serde_json::Value, String> {
    // GitHub's edge caches the download redirect for up to an hour, so for that long after the
    // pointer moves the bare URL can still name the old manifest. A query it ignores makes each
    // check its own entry (the Tauri app's `check_beta_update`).
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let sep = if manifest.contains('?') { '&' } else { '?' };
    let resp = limusic_core::http::client()
        .get(format!("{manifest}{sep}t={now}"))
        .header("User-Agent", user_agent())
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?;
    let body = resp.bytes().await.map_err(|e| e.to_string())?;
    serde_json::from_slice(&body).map_err(|e| format!("the manifest: {e}"))
}

/// Downloads `update` and checks its signature; `progress` follows in percent.
pub async fn download(update: &Update, progress: &AtomicU32) -> Result<Vec<u8>, String> {
    let mut resp = limusic_core::http::client()
        .get(&update.url)
        .header("User-Agent", user_agent())
        // The whole download, on a slow line: about 60 MB.
        .timeout(Duration::from_secs(30 * 60))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?;
    let total = resp.content_length().filter(|&n| n > 0);
    let mut body = Vec::with_capacity(total.unwrap_or(0) as usize);
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        body.extend_from_slice(&chunk);
        if let Some(total) = total {
            progress.store((body.len() as u64 * 100 / total).min(100) as u32, Ordering::Relaxed);
        }
    }
    verify(&body, &update.signature, &pubkey())?;
    Ok(body)
}

/// The real key, or in a debug build `LIMUSIC_UPDATE_PUBKEY`, to test the whole flow against a
/// manifest signed with a throwaway key.
fn pubkey() -> String {
    #[cfg(debug_assertions)]
    if let Ok(key) = std::env::var("LIMUSIC_UPDATE_PUBKEY") {
        return key;
    }
    PUBKEY.to_owned()
}

/// `tauri signer`'s output checked the way the Tauri updater does: the key and the signature are
/// each a whole minisign file, base64 encoded.
fn verify(data: &[u8], signature: &str, pubkey: &str) -> Result<(), String> {
    let text = |b64: &str, what: &str| {
        base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .ok_or_else(|| format!("unreadable {what}"))
    };
    let key = minisign_verify::PublicKey::decode(&text(pubkey, "key")?)
        .map_err(|e| format!("the key: {e}"))?;
    let sig = minisign_verify::Signature::decode(&text(signature, "signature")?)
        .map_err(|e| format!("the signature: {e}"))?;
    key.verify(data, &sig, true)
        .map_err(|e| format!("the download failed its signature check: {e}"))
}

/// What an update replaces, when this copy came from a release's installer: the AppImage, the
/// `.app` bundle, or on Windows the folder the setup installed into (it leaves its uninstaller
/// there). Anything else, a cargo build or a test build's loose folder, has nothing to replace.
pub(crate) fn installed() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    #[cfg(windows)]
    {
        let dir = exe.parent()?;
        dir.join("uninstall.exe").is_file().then(|| dir.to_path_buf())
    }
    #[cfg(target_os = "macos")]
    {
        // <name>.app/Contents/MacOS/limusic-native
        let app = exe.parent()?.parent()?.parent()?;
        (app.extension()? == "app").then(|| app.to_path_buf())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        // The runtime sets both for the binary it mounts. One running inside another AppImage's
        // launcher inherits that one's: only ours holds this binary.
        let appdir = std::env::var_os("APPDIR")?;
        let appimage = PathBuf::from(std::env::var_os("APPIMAGE")?);
        exe.starts_with(appdir).then_some(appimage)
    }
}

/// Whether this copy can replace itself: it came from an installer, and the folder an update
/// writes in is the user's to write. Otherwise it is updated by downloading the new one.
pub fn can_install() -> bool {
    let Some(target) = installed() else { return false };
    // The setup rewrites its own folder; the AppImage and the bundle are swapped in theirs.
    let dir = if cfg!(windows) { Some(target.as_path()) } else { target.parent() };
    let Some(dir) = dir else { return false };
    let probe = dir.join(".limusic-write-test");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// What starts this copy from outside, for the classic app's hand-over (`EXE_KEY`): the AppImage,
/// the `.app`, or the setup's exe. Nothing for a copy not installed from a release.
pub fn launch_path() -> Option<PathBuf> {
    let installed = installed()?;
    if cfg!(windows) {
        std::env::current_exe().ok()
    } else {
        Some(installed)
    }
}

/// The classic app when it is installed apart from this copy: Back to the classic app opens it
/// rather than putting a download in this copy's place. On Linux its .deb, .rpm or AUR package;
/// a classic AppImage elsewhere is not found, and this copy becomes one.
pub fn classic_beside() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        classic_windows(true).filter(|exe| exe.is_file())
    }
    #[cfg(target_os = "macos")]
    {
        let home = dirs::home_dir().map(|h| h.join("Applications"));
        [Some(PathBuf::from("/Applications")), home].into_iter().flatten().find_map(|dir| {
            let app = dir.join("limusic").with_extension("app");
            let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).ok()?;
            // Ours may sit at the same path: macOS ignores case, and it is Limusic.app (D141).
            let ours = plist_exe(&plist) == Some("limusic-native");
            (!ours && plist.contains("com.limusic.desktop")).then_some(app)
        })
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        // Our own package keeps limusic-app as a link to this app (packages.sh).
        let classic = |p: &PathBuf| p.canonicalize().is_ok_and(|p| !p.ends_with("limusic-native"));
        ["/usr/bin/limusic-app", "/usr/bin/limusic"].iter().map(PathBuf::from).find(classic)
    }
}

/// The classic setup's uninstall entry names its exe (`DisplayIcon`, quoted), for a per-user
/// install and then, with `all_users`, a per-machine one. The entry is the last thing its
/// uninstaller deletes, so the exe may be gone already.
// shortcut: an .msi install keeps its entry under a product code and is not found; Back then
// downloads the setup, which installs beside it. Look the code up if .msi users ask.
#[cfg(windows)]
pub fn classic_windows(all_users: bool) -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
    };
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\limusic");
    // Split so the icon test does not read it as one of ours.
    let value = wide(concat!("Display", "Icon"));
    let roots = [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE];
    roots.into_iter().take(1 + usize::from(all_users)).find_map(|root| {
        let mut buf = [0u16; 1024];
        let mut len = std::mem::size_of_val(&buf) as u32;
        let status = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if status != 0 {
            return None;
        }
        let text = String::from_utf16_lossy(&buf[..len as usize / 2]);
        Some(PathBuf::from(text.trim_end_matches('\0').trim().trim_matches('"')))
    })
}

/// `path` with `suffix` added to its name.
#[cfg_attr(windows, allow(dead_code))]
fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Puts the verified `update` in place; returns what `relaunch` starts.
pub fn install(update: &[u8]) -> Result<PathBuf, String> {
    let target = installed().ok_or("this copy was not installed from a release")?;
    #[cfg(windows)]
    {
        let _ = target;
        // The setup itself, run by `relaunch`: it waits for this copy to exit and installs over it.
        let setup = setup_path();
        std::fs::write(&setup, update).map_err(|e| format!("saving the setup: {e}"))?;
        Ok(setup)
    }
    #[cfg(target_os = "macos")]
    {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let name = exe.file_name().ok_or("no name for the running binary")?;
        install_bundle(&target, Some(&name.to_string_lossy()), update)?;
        Ok(exe)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        install_file(&target, update)?;
        Ok(target)
    }
}

#[cfg(windows)]
fn setup_path() -> PathBuf {
    std::env::temp_dir().join("limusic-native-setup.exe")
}

/// Puts the verified classic build where it goes for Back to the classic app; returns what
/// `start_after_exit` starts. Linux and macOS: in this copy's place, the AppImage renamed over it
/// or the `.app` swapped whole (the old one deleted by the waiter). Windows: the setup, saved to
/// run once this copy has quit.
pub fn install_classic(build: &[u8]) -> Result<PathBuf, String> {
    let target = installed().ok_or("this copy was not installed from a release")?;
    #[cfg(windows)]
    {
        let _ = target;
        let setup = std::env::temp_dir().join("limusic-classic-setup.exe");
        std::fs::write(&setup, build).map_err(|e| format!("saving the setup: {e}"))?;
        Ok(setup)
    }
    #[cfg(target_os = "macos")]
    {
        install_bundle(&target, None, build)?;
        Ok(target)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        install_file(&target, build)?;
        Ok(target)
    }
}

/// The AppImage: written beside the running one, then renamed over it, which swaps it whole in
/// one step. The running copy keeps the old file's mount until it exits.
#[cfg(unix)]
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn install_file(target: &Path, update: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let new = beside(target, NEW);
    let result = std::fs::write(&new, update)
        .and_then(|()| std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)))
        .and_then(|()| std::fs::rename(&new, target))
        .map_err(|e| format!("replacing {}: {e}", target.display()));
    remove(&new);
    result
}

/// The `.app`: the archive unpacks beside it, then the bundle is swapped whole (its signature
/// covers every file in it), the old one kept as `<name>.app.limusic-old` until the next launch.
/// The update keeps the name the user gave the bundle. `exe_name`: the binary it must hold, or
/// none for the one its Info.plist names (the classic app's).
#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn install_bundle(app: &Path, exe_name: Option<&str>, archive: &[u8]) -> Result<(), String> {
    let staging = beside(app, NEW);
    remove(&staging);
    let result = unpack(archive, &staging).and_then(|()| {
        let new = std::fs::read_dir(&staging)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "app"))
            .ok_or("the update holds no .app")?;
        // Never leave the app without its binary.
        let plist = std::fs::read_to_string(new.join("Contents/Info.plist")).unwrap_or_default();
        let exe_name =
            exe_name.or_else(|| plist_exe(&plist)).ok_or("the update names no binary")?;
        if !new.join("Contents/MacOS").join(exe_name).is_file() {
            return Err(format!("the update holds no {exe_name}"));
        }
        let old = beside(app, OLD);
        remove(&old); // an earlier update's, if the launch after it never ran
        std::fs::rename(app, &old).map_err(|e| format!("moving the old app aside: {e}"))?;
        std::fs::rename(&new, app).map_err(|e| {
            let _ = std::fs::rename(&old, app);
            format!("moving the new app in: {e}")
        })
    });
    remove(&staging);
    result
}

/// The binary an XML Info.plist names (`CFBundleExecutable`), as both apps' bundles carry it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn plist_exe(plist: &str) -> Option<&str> {
    let after = plist.split_once("<key>CFBundleExecutable</key>")?.1;
    let value = after.split_once("<string>")?.1.split_once("</string>")?.0.trim();
    (!value.is_empty()).then_some(value)
}

#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn unpack(archive: &[u8], to: &Path) -> Result<(), String> {
    if !archive.starts_with(&[0x1f, 0x8b]) {
        return Err("unpacking the update: not a tar.gz".into());
    }
    tar::Archive::new(flate2::read::GzDecoder::new(archive))
        .unpack(to)
        .map_err(|e| format!("unpacking the update: {e}"))
}

fn remove(path: &Path) {
    if std::fs::remove_file(path).is_err() {
        let _ = std::fs::remove_dir_all(path);
    }
}

/// At launch, before any update can start: what the last update left behind.
pub fn clean() {
    #[cfg(windows)]
    remove(&setup_path());
    #[cfg(not(windows))]
    if let Some(target) = installed() {
        remove(&beside(&target, NEW));
        remove(&beside(&target, OLD));
    }
}

/// Starts what `install` returned. On Linux and macOS the new binary, which waits for this process
/// to exit before it takes the profile; on Windows the setup, which waits for it too, installs,
/// and starts the new copy itself.
pub fn relaunch(path: &Path) -> std::io::Result<()> {
    if cfg!(windows) {
        Command::new(path).args(["/S", "/UPDATE"]).spawn()?;
        return Ok(());
    }
    let mut cmd = Command::new(path);
    cmd.args(std::env::args_os().skip(1)).env(RELAUNCH, "1").stdin(Stdio::piped());
    keep_no_fds(&mut cmd);
    let mut child = cmd.spawn()?;
    // Its stdin stays open until this process exits, which is the signal `wait_for_parent` reads.
    std::mem::forget(child.stdin.take());
    Ok(())
}

/// The AppImage runtime hands the app its keep-alive pipe and its mount without close-on-exec, so a
/// child inheriting them would keep the old version mounted until it quits. Every fd past stderr
/// closes at exec; the spawn's own error pipe is already close-on-exec, so a failed exec is still
/// reported. A kernel before 5.11 refuses the flag and the old mount just lingers.
fn keep_no_fds(cmd: &mut Command) {
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::unix::process::CommandExt;
        cmd.pre_exec(|| {
            libc::close_range(3, libc::c_uint::MAX, libc::CLOSE_RANGE_CLOEXEC as libc::c_int);
            Ok(())
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = cmd;
}

/// Starts the classic app once this process has exited, so its own single-instance guard finds the
/// name and the profile free instead of handing its launch back to us. `target`: the AppImage or
/// package binary, the `.app` (opened, and the `.limusic-old` a swap left deleted first), or the
/// exe; `setup`, on Windows, runs it as the classic setup, passive, starting the app when done.
pub fn start_after_exit(target: &Path, setup: bool) -> std::io::Result<()> {
    let pid = std::process::id().to_string();
    #[cfg(windows)]
    {
        // This exe waits (`START_AFTER`): no shell, so no console flashes up.
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.arg(START_AFTER).arg(&pid).arg(target);
        if setup {
            cmd.args(["/P", "/R"]);
        }
        cmd.spawn().map(drop)
    }
    #[cfg(not(windows))]
    {
        let _ = setup;
        // A shell from outside this copy, whose mount or bundle the swap may already have replaced.
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(WAITER).arg("limusic-back").arg(&pid);
        if cfg!(target_os = "macos") {
            cmd.arg(beside(target, OLD)).args(["open", "-n"]).arg(target);
        } else {
            cmd.arg("").arg(target);
        }
        // What this copy's runtime set for itself is not the classic app's.
        for var in [RELAUNCH, SWITCH, "APPDIR", "APPIMAGE", "ARGV0", "OWD"] {
            cmd.env_remove(var);
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        keep_no_fds(&mut cmd);
        cmd.spawn().map(drop)
    }
}

/// `sh -c WAITER limusic-back <pid> <leftover or ""> <program> [args]`: waits for `pid`, deletes
/// the leftover, then becomes the program.
#[cfg_attr(windows, allow(dead_code))]
const WAITER: &str = r#"while kill -0 "$1" 2>/dev/null; do sleep 0.1; done; [ -n "$2" ] && rm -rf "$2"; shift 2; exec "$@""#;

/// `--start-after <pid> <program> [args]` (Windows): waits for `pid`, starts the program, done.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn start_after(mut args: impl Iterator<Item = std::ffi::OsString>) {
    let pid = args.next().and_then(|p| p.to_str()?.parse().ok());
    let Some(program) = args.next() else { return };
    if let Some(pid) = pid {
        wait_for_pid(pid, Duration::from_secs(30));
    }
    let _ = Command::new(program).args(args).spawn();
}

/// In a copy the classic app started on its way out (Try the new Limusic): wait for that copy to
/// exit, so the single-instance name and the profile are free. At most 20 s, as `wait_for_parent`.
/// The variable is dropped so nothing this copy starts waits on that pid again.
pub fn wait_for_switch() {
    let pid = std::env::var(SWITCH).ok().and_then(|p| p.parse().ok());
    std::env::remove_var(SWITCH);
    if let Some(pid) = pid {
        wait_for_pid(pid, Duration::from_secs(20));
    }
}

/// Waits until process `pid` has exited, at most `limit`.
fn wait_for_pid(pid: u32, limit: Duration) {
    #[cfg(unix)]
    {
        let end = std::time::Instant::now() + limit;
        // Signal 0 only asks whether it is there.
        while std::time::Instant::now() < end && unsafe { libc::kill(pid as libc::pid_t, 0) } == 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if !handle.is_null() {
            unsafe {
                WaitForSingleObject(handle, limit.as_millis() as u32);
                CloseHandle(handle);
            }
        }
    }
}

/// Whether this process is the one an update started to replace the running copy. That launch
/// replays the old argv, so what it was started with has been handled already.
pub fn relaunched() -> bool {
    std::env::var_os(RELAUNCH).is_some()
}

/// In a copy `relaunch` started: wait until the old one has exited, so the single-instance name
/// and the profile are free. At most 20 s; past that, carry on as a plain launch would.
pub fn wait_for_parent() {
    if !relaunched() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(Duration::from_secs(20));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_keep_only_native_releases() {
        assert!(release_page("2.0.0-beta.4").ends_with("/tag/native-v2.0.0-beta.4"));
        assert!(release_page("2.0.0").ends_with("/tag/v2.0.0"));
        let list = serde_json::json!([
            { "tag_name": "v2.0.0", "draft": false,
              "published_at": "2026-12-26T10:00:00Z", "body": "Stable" },
            { "tag_name": "native-v2.0.0-alpha.6", "draft": false,
              "published_at": "2026-12-17T10:00:00Z", "body": "New" },
            { "tag_name": "native", "draft": false, "body": "manifest" },
            { "tag_name": "v1.6.0-rc.4", "draft": false, "body": "Tauri" },
            { "tag_name": "native-v2.0.0-alpha.7", "draft": true, "body": "unpublished" },
            { "tag_name": "native-v2.0.0-alpha.5", "draft": false, "body": null },
        ]);
        let notes = native_notes(&list);
        assert_eq!(
            notes,
            vec![
                Notes { version: "2.0.0".into(), date: "2026-12-26".into(), body: "Stable".into() },
                Notes {
                    version: "2.0.0-alpha.6".into(),
                    date: "2026-12-17".into(),
                    body: "New".into()
                },
                Notes { version: "2.0.0-alpha.5".into(), date: String::new(), body: String::new() },
            ]
        );
    }

    // A throwaway key made with `cargo tauri signer generate`, and its signature of `PAYLOAD`.
    const TEST_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDk3RUI1QzBENjhCQTE0MjAKUldRZ0ZMcG9EVnpybHdpc3ByZlEyMlp1cGYyTGZqRmZIaGIwS3VrUDV4Y0pJQlJJV1k1eTlUM2oK";
    const TEST_SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVRZ0ZMcG9EVnpybDNBaDcyZENXazBFaU04RVhkN05SQUpRWlNyOUZOVTNFb3d4cjJsOWVCQmdHbXBLbnZOc3krTkpsOVBOZHRZZkNqZHh4Z3o5ejBZYzNDenVMYkVid3cwPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3MzI1MDI5CWZpbGU6cGF5bG9hZApPZTljeVlhWlc2SWJlanoxZlJLN1VEM241bEcwSVZDWE1qaEJSVG9tZ1ZHQSswdVkxaXM1dm9RaUFQcVROZzV5NnVqanEycWNhbjRRU3F1ZGRFU1BDQT09Cg==";
    const PAYLOAD: &[u8] = b"limusic update test";

    #[test]
    fn signatures_are_checked() {
        assert_eq!(verify(PAYLOAD, TEST_SIG, TEST_KEY), Ok(()));
        assert!(verify(b"limusic update tesT", TEST_SIG, TEST_KEY).is_err(), "changed bytes");
        assert!(verify(PAYLOAD, TEST_SIG, PUBKEY).is_err(), "another key");
        assert!(verify(PAYLOAD, "not base64", TEST_KEY).is_err());
        // The real key parses.
        assert!(base64::engine::general_purpose::STANDARD.decode(PUBKEY).is_ok());
    }

    #[test]
    fn picks_only_a_newer_build_for_this_system() {
        let m = serde_json::json!({
            "version": "2.0.0-alpha.2",
            "platforms": {
                "linux-x86_64-appimage": { "url": "https://x/l.AppImage", "signature": "s" },
                "windows-x86_64-nsis": { "url": "https://x/w-setup.exe", "signature": "s" },
            }
        });
        let up = pick(&m, "2.0.0-alpha.1", "linux-x86_64-appimage").unwrap().unwrap();
        assert_eq!(
            (up.version.as_str(), up.url.as_str()),
            ("2.0.0-alpha.2", "https://x/l.AppImage")
        );
        assert_eq!(pick(&m, "2.0.0-alpha.2", "linux-x86_64-appimage"), Ok(None), "same");
        assert_eq!(pick(&m, "2.0.0-alpha.10", "linux-x86_64-appimage"), Ok(None), "ahead");
        assert_eq!(pick(&m, "2.0.0", "linux-x86_64-appimage"), Ok(None), "the stable one is ahead");
        assert!(
            pick(&m, "2.0.0-alpha.1", "darwin-aarch64-app").is_err(),
            "a missing build says so"
        );
        // What a test build from before the installers asks for: never an installer it can't open.
        assert!(pick(&m, "2.0.0-alpha.1", "linux-x86_64").is_err());
        assert!(pick(&serde_json::json!({}), "2.0.0-alpha.1", "linux-x86_64-appimage").is_err());
        let key = platform();
        assert!(["-appimage", "-nsis", "-app"].iter().any(|k| key.ends_with(k)), "{key}");
    }

    #[test]
    fn betas_come_only_beside_the_regular_releases() {
        let up = |v: &str| Update::sample(v);
        let offer = |stable, beta| newest(stable, beta).unwrap().map(|u| u.version);
        assert_eq!(offer(Ok(None), Ok(Some(up("2.1.0-beta.1")))).as_deref(), Some("2.1.0-beta.1"));
        let both = offer(Ok(Some(up("2.0.2"))), Ok(Some(up("2.1.0-beta.1"))));
        assert_eq!(both.as_deref(), Some("2.1.0-beta.1"));
        let passed = offer(Ok(Some(up("2.1.0"))), Ok(Some(up("2.1.0-beta.10"))));
        assert_eq!(passed.as_deref(), Some("2.1.0"), "the release a beta led to");
        assert_eq!(offer(Ok(Some(up("2.0.2"))), Ok(None)).as_deref(), Some("2.0.2"));
        let unread = offer(Ok(Some(up("2.0.2"))), Err("404".into()));
        assert_eq!(unread.as_deref(), Some("2.0.2"), "no list of betas yet");
        assert!(newest(Err("offline".into()), Err("offline".into())).is_err());
        let beside = beta_manifest(MANIFEST);
        assert!(beside.ends_with("/releases/download/native/beta.json"), "{beside}");
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("limusic-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn read(p: PathBuf) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn an_appimage_is_replaced_whole() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("appimage");
        let app = dir.join("Limusic.AppImage");
        std::fs::write(&app, "old").unwrap();
        install_file(&app, b"new").unwrap();
        assert_eq!(read(app.clone()), "new");
        assert!(std::fs::metadata(&app).unwrap().permissions().mode() & 0o111 != 0, "executable");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing left beside it");
        // A folder the user cannot write: the old one stays, nothing is left behind.
        let locked = dir.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("Limusic.AppImage"), "old").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        // Root writes anyway (a CI container): the refusal is only checked as a user.
        if std::fs::write(locked.join("probe"), "").is_err() {
            assert!(install_file(&locked.join("Limusic.AppImage"), b"new").is_err());
            assert_eq!(read(locked.join("Limusic.AppImage")), "old");
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A `<name>.app` holding `files`, as the release's `.app.tar.gz` does.
    fn bundle(name: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (path, body) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            tar.append_data(&mut h, format!("{name}/{path}"), *body).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn a_bundle_is_swapped_whole_under_the_users_name() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("bundle");
        // Renamed by the user; the update keeps the name.
        let app = dir.join("Mine.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(app.join("Contents/MacOS/limusic-native"), "old").unwrap();
        std::fs::write(app.join("Contents/MacOS/stale"), "dropped by the new build").unwrap();
        let archive = bundle(
            "Limusic Native.app",
            &[
                ("Contents/MacOS/limusic-native", b"new"),
                ("Contents/Frameworks/libmpv.2.dylib", b"lib"),
            ],
        );
        install_bundle(&app, Some("limusic-native"), &archive).unwrap();
        assert_eq!(read(app.join("Contents/MacOS/limusic-native")), "new");
        assert_eq!(read(app.join("Contents/Frameworks/libmpv.2.dylib")), "lib");
        assert!(!app.join("Contents/MacOS/stale").exists(), "swapped whole, not file by file");
        let mode = std::fs::metadata(app.join("Contents/MacOS/limusic-native")).unwrap();
        assert!(mode.permissions().mode() & 0o111 != 0, "still executable");
        assert_eq!(read(dir.join("Mine.app.limusic-old/Contents/MacOS/limusic-native")), "old");
        assert!(!dir.join("Limusic Native.app").exists());
        assert!(!beside(&app, NEW).exists());
        // A second update before any relaunch replaces the leftover.
        install_bundle(&app, Some("limusic-native"), &archive).unwrap();
        assert_eq!(read(dir.join("Mine.app.limusic-old/Contents/MacOS/limusic-native")), "new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_bad_bundle_changes_nothing() {
        let dir = scratch("bad-bundle");
        let app = dir.join("Limusic Native.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(app.join("Contents/MacOS/limusic-native"), "old").unwrap();
        let no_binary = bundle("Limusic Native.app", &[("Contents/MacOS/limusic-login", b"x")]);
        let no_app = bundle("limusic-native", &[("limusic-native", b"x")]);
        for archive in [no_binary, no_app, b"garbage".to_vec()] {
            assert!(install_bundle(&app, Some("limusic-native"), &archive).is_err());
            assert_eq!(read(app.join("Contents/MacOS/limusic-native")), "old");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing left beside it");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_classic_build_is_taken_whatever_its_version() {
        let m = serde_json::json!({
            "version": "1.6.0",
            "platforms": {
                "linux-x86_64": { "url": "https://x/limusic.AppImage", "signature": "s" },
                "darwin-aarch64": { "url": "https://x/limusic.app.tar.gz", "signature": "s" },
            }
        });
        let up = entry(&m, "linux-x86_64").unwrap();
        assert_eq!((up.version.as_str(), up.url.as_str()), ("1.6.0", "https://x/limusic.AppImage"));
        assert!(entry(&m, "windows-x86_64").is_err(), "a missing build says so");
        assert_eq!(pick(&m, "2.0.0-beta.1", "linux-x86_64"), Ok(None), "updates never go back");
    }

    #[test]
    fn a_plist_names_its_binary() {
        let plist = "<dict>\n\t<key>CFBundleExecutable</key>\n\t<string>limusic</string>\n</dict>";
        assert_eq!(plist_exe(plist), Some("limusic"));
        assert_eq!(plist_exe("<key>CFBundleExecutable</key><string> </string>"), None);
        assert_eq!(plist_exe("<key>CFBundleName</key><string>Limusic</string>"), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_classic_bundle_goes_in_by_the_binary_its_plist_names() {
        let dir = scratch("classic-bundle");
        let app = dir.join("Limusic Native.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(app.join("Contents/MacOS/limusic-native"), "native").unwrap();
        let plist: &[u8] = b"<key>CFBundleExecutable</key><string>limusic</string>";
        let lying = bundle("limusic.app", &[("Contents/Info.plist", plist)]);
        assert!(install_bundle(&app, None, &lying).is_err(), "no binary where the plist says");
        assert_eq!(read(app.join("Contents/MacOS/limusic-native")), "native");
        let classic = bundle(
            "limusic.app",
            &[("Contents/Info.plist", plist), ("Contents/MacOS/limusic", b"classic")],
        );
        install_bundle(&app, None, &classic).unwrap();
        assert_eq!(read(app.join("Contents/MacOS/limusic")), "classic");
        assert!(beside(&app, OLD).exists(), "the waiter deletes it once we have quit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The waiter Back to the classic app leaves behind: it starts the program only once the pid
    /// is gone (reaped), and deletes the leftover first.
    #[cfg(unix)]
    #[test]
    fn the_waiter_starts_the_classic_app_after_we_exit() {
        let dir = scratch("waiter");
        let (leftover, started) = (dir.join("Limusic.app.limusic-old"), dir.join("started"));
        std::fs::create_dir(&leftover).unwrap();
        let mut us = Command::new("sleep").arg("0.5").spawn().unwrap();
        let mut waiter = Command::new("/bin/sh")
            .args(["-c", WAITER, "limusic-back", &us.id().to_string()])
            .arg(&leftover)
            .arg("touch")
            .arg(&started)
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(!started.exists(), "not while we run");
        us.wait().unwrap();
        assert!(waiter.wait().unwrap().success());
        assert!(started.exists() && !leftover.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_wait_on_a_gone_pid_returns_at_once() {
        let mut gone = Command::new("true").spawn().unwrap();
        let pid = gone.id();
        gone.wait().unwrap();
        let t = std::time::Instant::now();
        wait_for_pid(pid, Duration::from_secs(5));
        assert!(t.elapsed() < Duration::from_secs(1));
    }
}
