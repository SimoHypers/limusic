//! The preview builds update themselves (D86). Each native release is a prerelease of its own
//! (`native-v<version>`), and the permanent `native` prerelease holds the channel's `latest.json`,
//! in the Tauri updater's format and signed with its key. The release workflow
//! (`.github/workflows/native-release.yml`) packs each system's build as one archive holding a
//! `limusic-native/` folder: a tar.gz on Linux and macOS, a zip on Windows.
//!
//! An update unpacks beside the running binary and swaps its files in, keeping each one it replaces
//! as `<name>.limusic-old` until the next launch; any failure puts back what it had swapped. The
//! new copy is started before this one quits and waits for it to exit (`wait_for_parent`).

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use base64::Engine as _;

/// The channel's manifest: the `native` prerelease, moved to each native release as it is published.
const MANIFEST: &str = "https://github.com/SimoHypers/limusic/releases/download/native/latest.json";
/// The Tauri app's updater key (`src-tauri/tauri.conf.json`): every Limusic build is signed with it.
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDk0MENDMzA1NUFGMDI0NTQKUldSVUpQQmFCY01NbENPbW9XOTRvVU9YQ2lCQytOU2RyeDhHNFhkWHlNc1dITkFmbkd1ZTBlM1gK";
/// The folder an update unpacks into, beside the binary, gone once it is swapped in.
const STAGING: &str = ".limusic-update";
/// What a replaced file is renamed to; the next launch deletes it (`clean`).
const OLD: &str = ".limusic-old";
/// Set on the copy `relaunch` starts.
const RELAUNCH: &str = "LIMUSIC_RELAUNCH";

/// A newer build the channel offers this system.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    url: String,
    signature: String,
}

impl Update {
    /// Its release on GitHub, for the notes and the manual download.
    pub fn page(&self) -> String {
        release_page(&self.version)
    }
}

pub fn release_page(version: &str) -> String {
    format!("https://github.com/SimoHypers/limusic/releases/tag/native-v{version}")
}

/// The manifest's key for this system, as the Tauri updater names it.
fn platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    };
    format!("{os}-{}", std::env::consts::ARCH)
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
    let entry = &manifest["platforms"][platform];
    match (entry["url"].as_str(), entry["signature"].as_str()) {
        (Some(url), Some(signature)) => Ok(Some(Update {
            version: version.to_owned(),
            url: url.to_owned(),
            signature: signature.to_owned(),
        })),
        _ => Err(format!("{version} has no build for {platform}")),
    }
}

fn user_agent() -> String {
    format!("Limusic/{} (https://github.com/SimoHypers/limusic)", env!("CARGO_PKG_VERSION"))
}

/// Asks the channel. `LIMUSIC_UPDATE_MANIFEST` points it elsewhere for a test; the signature is
/// still checked against the real key.
pub async fn check() -> Result<Option<Update>, String> {
    let manifest = std::env::var("LIMUSIC_UPDATE_MANIFEST").unwrap_or_else(|_| MANIFEST.into());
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
    let manifest: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| format!("the manifest: {e}"))?;
    pick(&manifest, env!("CARGO_PKG_VERSION"), &platform())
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

/// Whether this copy can replace itself: not a cargo build, and its folder is writable. A copy
/// installed where the user cannot write is updated by downloading the new one.
pub fn can_install() -> bool {
    let Some(dir) = exe_dir() else { return false };
    // `target/<profile>/`, beside the CACHEDIR.TAG cargo writes: a developer's build.
    if dir.parent().is_some_and(|t| t.join("CACHEDIR.TAG").exists()) {
        return false;
    }
    let probe = dir.join(".limusic-write-test");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

fn exe_dir() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.to_path_buf())
}

/// Swaps the verified `archive` in beside the running binary; returns the binary to start.
pub fn install(archive: &[u8]) -> Result<PathBuf, String> {
    // Read before the swap: on Linux the running binary's path follows it to its new name.
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else {
        return Err("no folder for the running binary".into());
    };
    install_into(dir, &name.to_string_lossy(), archive)?;
    Ok(exe)
}

fn install_into(dir: &Path, exe_name: &str, archive: &[u8]) -> Result<(), String> {
    let staging = dir.join(STAGING);
    remove(&staging);
    let result = unpack(archive, &staging)
        .and_then(|()| swap(&staging.join("limusic-native"), dir, exe_name));
    remove(&staging);
    result
}

fn unpack(archive: &[u8], to: &Path) -> Result<(), String> {
    let err = |e: &dyn std::fmt::Display| format!("unpacking the update: {e}");
    if archive.starts_with(b"PK\x03\x04") {
        zip::ZipArchive::new(Cursor::new(archive))
            .and_then(|mut z| z.extract(to))
            .map_err(|e| err(&e))
    } else if archive.starts_with(&[0x1f, 0x8b]) {
        tar::Archive::new(flate2::read::GzDecoder::new(archive)).unpack(to).map_err(|e| err(&e))
    } else {
        Err(err(&"not a zip or a tar.gz"))
    }
}

/// Moves every entry of `from` into `dir`, the one there before kept as `<name>.limusic-old`.
/// All or nothing: a failure part way puts back what it had swapped.
fn swap(from: &Path, dir: &Path, exe_name: &str) -> Result<(), String> {
    // Never leave the app without its binary.
    if !from.join(exe_name).is_file() {
        return Err(format!("the update holds no {exe_name}"));
    }
    let mut entries: Vec<_> = std::fs::read_dir(from)
        .and_then(|d| d.map(|e| e.map(|e| e.file_name())).collect())
        .map_err(|e| e.to_string())?;
    entries.sort();
    let mut done: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    for name in entries {
        let target = dir.join(&name);
        let mut old = target.clone().into_os_string();
        old.push(OLD);
        let old = PathBuf::from(old);
        remove(&old); // an earlier update's, if the launch after it never ran
        let had = target.exists();
        let moved = (if had { std::fs::rename(&target, &old) } else { Ok(()) })
            .and_then(|()| std::fs::rename(from.join(&name), &target));
        if let Err(e) = moved {
            if had && !target.exists() {
                let _ = std::fs::rename(&old, &target);
            }
            for (target, old) in done.into_iter().rev() {
                remove(&target);
                if let Some(old) = old {
                    let _ = std::fs::rename(old, target);
                }
            }
            return Err(format!("replacing {}: {e}", name.to_string_lossy()));
        }
        done.push((target, had.then_some(old)));
    }
    Ok(())
}

fn remove(path: &Path) {
    if std::fs::remove_file(path).is_err() {
        let _ = std::fs::remove_dir_all(path);
    }
}

/// At launch, before any update can start: what the last update left behind. A few file
/// operations in the binary's folder.
pub fn clean() {
    let Some(dir) = exe_dir() else { return };
    remove(&dir.join(STAGING));
    let Ok(entries) = std::fs::read_dir(&dir) else { return };
    for e in entries.flatten() {
        if e.file_name().to_string_lossy().ends_with(OLD) {
            remove(&e.path());
        }
    }
}

/// Starts the new binary, which waits for this process to exit before it takes the profile.
pub fn relaunch(exe: &Path) -> std::io::Result<()> {
    let mut child = Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env(RELAUNCH, "1")
        .stdin(Stdio::piped())
        .spawn()?;
    // Its stdin stays open until this process exits, which is the signal `wait_for_parent` reads.
    std::mem::forget(child.stdin.take());
    Ok(())
}

/// In a copy `relaunch` started: wait until the old one has exited, so the single-instance name
/// and the profile are free. At most 20 s; past that, carry on as a plain launch would.
pub fn wait_for_parent() {
    if std::env::var_os(RELAUNCH).is_none() {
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
    use std::io::Write;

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
                "linux-x86_64": { "url": "https://x/l.tar.gz", "signature": "s" },
                "windows-x86_64": { "url": "https://x/w.zip", "signature": "s" },
            }
        });
        let up = pick(&m, "2.0.0-alpha.1", "linux-x86_64").unwrap().unwrap();
        assert_eq!((up.version.as_str(), up.url.as_str()), ("2.0.0-alpha.2", "https://x/l.tar.gz"));
        assert_eq!(pick(&m, "2.0.0-alpha.2", "linux-x86_64"), Ok(None), "same");
        assert_eq!(pick(&m, "2.0.0-alpha.10", "linux-x86_64"), Ok(None), "ahead, numerically");
        assert_eq!(pick(&m, "2.0.0", "linux-x86_64"), Ok(None), "the stable one is ahead");
        assert!(pick(&m, "2.0.0-alpha.1", "darwin-aarch64").is_err(), "a missing build says so");
        assert!(pick(&serde_json::json!({}), "2.0.0-alpha.1", "linux-x86_64").is_err());
        assert!(platform().contains('-'));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("limusic-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn tgz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, body) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(body.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            tar.append_data(&mut h, format!("limusic-native/{name}"), *body).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, body) in files {
            z.start_file(format!("limusic-native/{name}"), opts).unwrap();
            z.write_all(body).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    fn read(p: PathBuf) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn an_update_swaps_every_file_and_keeps_the_old_ones() {
        for (kind, archive) in [
            ("tgz", tgz(&[("app", b"new app"), ("login", b"new login")])),
            ("zip", zip(&[("app", b"new app"), ("login", b"new login")])),
        ] {
            let dir = scratch(kind);
            std::fs::write(dir.join("app"), "old app").unwrap();
            std::fs::write(dir.join("login"), "old login").unwrap();
            std::fs::write(dir.join("notes.txt"), "mine").unwrap();
            install_into(&dir, "app", &archive).unwrap();
            assert_eq!(read(dir.join("app")), "new app", "{kind}");
            assert_eq!(read(dir.join("login")), "new login", "{kind}");
            assert_eq!(read(dir.join("app.limusic-old")), "old app", "{kind}");
            assert_eq!(read(dir.join("notes.txt")), "mine", "{kind}");
            assert!(!dir.join(STAGING).exists(), "{kind}");
            // The tar.gz carries the mode (Linux and macOS); Windows' zip needs none.
            #[cfg(unix)]
            if kind == "tgz" {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(dir.join("app")).unwrap().permissions().mode();
                assert!(mode & 0o111 != 0, "{kind}: still executable");
            }
            // A second update before any relaunch replaces the leftovers.
            install_into(&dir, "app", &archive).unwrap();
            assert_eq!(read(dir.join("app.limusic-old")), "new app", "{kind}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_bad_update_changes_nothing() {
        let dir = scratch("bad");
        std::fs::write(dir.join("app"), "old app").unwrap();
        // No binary in it.
        assert!(install_into(&dir, "app", &tgz(&[("login", b"new login")])).is_err());
        assert!(install_into(&dir, "app", b"garbage").is_err());
        // A swap that fails part way, after `app` went in: the kept name of a 250-byte one is
        // past every system's 255-byte limit. What was swapped is put back.
        let long = "z".repeat(250);
        std::fs::write(dir.join(&long), "old long").unwrap();
        let archive = tgz(&[("app", b"new app"), (&long, b"new long")]);
        assert!(install_into(&dir, "app", &archive).is_err());
        assert_eq!(read(dir.join("app")), "old app");
        assert_eq!(read(dir.join(&long)), "old long");
        assert!(!dir.join("app.limusic-old").exists());
        assert!(!dir.join(STAGING).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
