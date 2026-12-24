//! LIMUSIC: the system's font list, kept on disk between launches.
//!
//! cosmic-text opens every installed font at startup to read its names, and every one again for each
//! family, weight and style the first texts use, to ask for a weight axis. With 900 fonts that no
//! program has read lately that is 2 to 3 s on a SATA SSD, all of it before the first frame. What it
//! reads only changes when a font folder does, so it is read once and written next to the app's data;
//! a launch then looks at the folders, as fontconfig does with its own cache. A font is opened when a
//! text needs it, as before.
//!
//! shortcut: a font folder of the user's own fontconfig setup that held no font when the list was
//! made is not watched; read the folders from the config if anyone misses a font there.

use super::system::{weight_axis, FontSystem, WeightAxis};
use fontdb::{Database, FaceInfo, Language, Source, Stretch, Style, Weight, ID};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::{ffi::OsStrExt as _, fs::MetadataExt as _};
use std::path::{Path, PathBuf};
use std::prelude::v1::*;
use std::sync::Mutex;
use std::thread::JoinHandle;

/// Changes with what the file holds, and with fontdb.
const MAGIC: &[u8] = b"limusic font list 1, fontdb 0.23";

static PRELOAD: Mutex<Option<JoinHandle<FontSystem>>> = Mutex::new(None);

pub(super) fn preload(cache: PathBuf) {
    let thread = std::thread::spawn(move || font_system(&cache));
    *PRELOAD.lock().unwrap() = Some(thread);
}

/// What `preload` loaded. `None` without it, and if its thread panicked.
pub(super) fn take() -> Option<FontSystem> {
    let thread = PRELOAD.lock().unwrap().take()?;
    thread.join().ok()
}

fn font_system(cache: &Path) -> FontSystem {
    let roots = roots();
    let kept = std::fs::read(cache)
        .ok()
        .and_then(|bytes| decode(&bytes, &roots));
    let mut db = Database::new();
    let axes = match kept {
        Some(faces) => faces
            .into_iter()
            .map(|(face, axis)| (db.push_face_info(face), axis))
            .collect(),
        None => {
            // Looked at before the fonts are read: a font added meanwhile is found next time.
            let watched = watch(&roots);
            db.load_system_fonts();
            let faces: Vec<_> = db.faces().map(|f| (f, weight_axis(&db, f.id))).collect();
            if let Some(bytes) = encode(&roots, watched, &faces) {
                // Renamed into place, so a launch never reads half a list.
                let new = cache.with_extension("new");
                if let Err(error) =
                    std::fs::write(&new, bytes).and_then(|()| std::fs::rename(&new, cache))
                {
                    log::warn!("the font list was not kept: {error}");
                }
            }
            faces.into_iter().map(|(f, axis)| (f.id, axis)).collect()
        }
    };
    // As `FontSystem::new_with_fonts`.
    db.set_monospace_family("Noto Sans Mono");
    db.set_sans_serif_family("Open Sans");
    db.set_serif_family("DejaVu Serif");
    let mut fonts = FontSystem::new_with_locale_and_db(FontSystem::get_locale(), db);
    fonts.weight_axes = axes;
    fonts
}

/// Where fontdb looks for fonts, and what tells it where to look.
fn roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = [
        "/etc/fonts/fonts.conf",
        "/etc/fonts/local.conf",
        "/etc/fonts/conf.d",
        "/usr/share/fonts",
        "/usr/local/share/fonts",
    ]
    .map(PathBuf::from)
    .to_vec();
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    roots.extend(var("FONTCONFIG_FILE"));
    if let Some(home) = var("HOME") {
        roots.extend([".config/fontconfig", ".fonts", ".local/share/fonts"].map(|d| home.join(d)));
    }
    roots.extend(var("XDG_CONFIG_HOME").map(|d| d.join("fontconfig")));
    roots.extend(var("XDG_DATA_HOME").map(|d| d.join("fonts")));
    roots
}

/// `roots` and every folder below them.
fn watch(roots: &[PathBuf]) -> BTreeSet<PathBuf> {
    let mut all = BTreeSet::new();
    // Each folder is read once, whatever links lead to it: they can go in circles.
    let mut read = BTreeSet::new();
    let mut todo = roots.to_vec();
    while let Some(path) = todo.pop() {
        if path.canonicalize().is_ok_and(|real| read.insert(real)) {
            if let Ok(entries) = std::fs::read_dir(&path) {
                todo.extend(entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
            }
        }
        all.insert(path);
    }
    all
}

/// What changes when a file is added to a folder, removed from it or renamed in it. The change time
/// and not the modification time, which NixOS and ostree hold at the epoch.
fn stamp(path: &Path) -> [i64; 3] {
    std::fs::metadata(path).map_or([-1; 3], |m| [m.ino() as i64, m.ctime(), m.ctime_nsec()])
}

/// `None` for a font with no file, which no list can bring back.
fn encode(
    roots: &[PathBuf],
    mut watched: BTreeSet<PathBuf>,
    faces: &[(&FaceInfo, WeightAxis)],
) -> Option<Vec<u8>> {
    let mut faces_out = Vec::new();
    for (face, axis) in faces {
        let (Source::File(path) | Source::SharedFile(path, _)) = &face.source else {
            return None;
        };
        watched.extend(path.parent().map(PathBuf::from));
        put(&mut faces_out, path.as_os_str().as_bytes());
        put(&mut faces_out, face.post_script_name.as_bytes());
        let style = match face.style {
            Style::Normal => 0,
            Style::Italic => 1,
            Style::Oblique => 2,
        };
        for n in [
            face.index.into(),
            style,
            face.weight.0.into(),
            face.stretch.to_number().into(),
            face.monospaced.into(),
            axis.is_some().into(),
            axis.map_or(0, |(min, _)| min.to_bits().into()),
            axis.map_or(0, |(_, max)| max.to_bits().into()),
            face.families.len() as i64,
        ] {
            put_number(&mut faces_out, n);
        }
        for (family, _) in &face.families {
            put(&mut faces_out, family.as_bytes());
        }
    }
    let mut out = Vec::new();
    put(&mut out, MAGIC);
    put_number(&mut out, roots.len() as i64);
    for root in roots {
        put(&mut out, root.as_os_str().as_bytes());
    }
    put_number(&mut out, watched.len() as i64);
    for path in &watched {
        put(&mut out, path.as_os_str().as_bytes());
        for n in stamp(path) {
            put_number(&mut out, n);
        }
    }
    put_number(&mut out, faces.len() as i64);
    out.extend(faces_out);
    Some(out)
}

/// The fonts of a list made for the same `roots`, none of whose folders changed since. `None` for
/// any other file, a damaged one included.
fn decode(mut bytes: &[u8], roots: &[PathBuf]) -> Option<Vec<(FaceInfo, WeightAxis)>> {
    let from = &mut bytes;
    if get(from)? != MAGIC || get_number(from)? != roots.len() as i64 {
        return None;
    }
    for root in roots {
        if get(from)? != root.as_os_str().as_bytes() {
            return None;
        }
    }
    for _ in 0..get_number(from)? {
        let path = get_path(from)?;
        let kept = [get_number(from)?, get_number(from)?, get_number(from)?];
        if stamp(&path) != kept {
            return None;
        }
    }
    let mut faces = Vec::new();
    for _ in 0..get_number(from)? {
        let source = Source::File(get_path(from)?);
        let post_script_name = get_string(from)?;
        let index = get_number(from)?.try_into().ok()?;
        let style = match get_number(from)? {
            0 => Style::Normal,
            1 => Style::Italic,
            2 => Style::Oblique,
            _ => return None,
        };
        let weight = Weight(get_number(from)?.try_into().ok()?);
        let stretch = stretch(get_number(from)?)?;
        let monospaced = get_number(from)? != 0;
        let variable = get_number(from)? != 0;
        let [min, max] = [get_number(from)?, get_number(from)?].map(|n| f32::from_bits(n as u32));
        // Nothing reads the language of a name.
        let families = (0..get_number(from)?)
            .map(|_| Some((get_string(from)?, Language::English_UnitedStates)))
            .collect::<Option<_>>()?;
        let face = FaceInfo {
            id: ID::dummy(),
            source,
            index,
            families,
            post_script_name,
            style,
            weight,
            stretch,
            monospaced,
        };
        faces.push((face, variable.then_some((min, max))));
    }
    from.is_empty().then_some(faces)
}

fn stretch(n: i64) -> Option<Stretch> {
    [
        Stretch::UltraCondensed,
        Stretch::ExtraCondensed,
        Stretch::Condensed,
        Stretch::SemiCondensed,
        Stretch::Normal,
        Stretch::SemiExpanded,
        Stretch::Expanded,
        Stretch::ExtraExpanded,
        Stretch::UltraExpanded,
    ]
    .into_iter()
    .find(|s| i64::from(s.to_number()) == n)
}

fn put(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend((bytes.len() as u32).to_le_bytes());
    out.extend(bytes);
}

fn put_number(out: &mut Vec<u8>, n: i64) {
    out.extend(n.to_le_bytes());
}

fn get<'a>(from: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = u32::from_le_bytes(*from.split_off(..4)?.first_chunk()?);
    from.split_off(..len as usize)
}

fn get_number(from: &mut &[u8]) -> Option<i64> {
    Some(i64::from_le_bytes(*from.split_off(..8)?.first_chunk()?))
}

fn get_path(from: &mut &[u8]) -> Option<PathBuf> {
    get(from).map(|b| OsStr::from_bytes(b).into())
}

fn get_string(from: &mut &[u8]) -> Option<String> {
    String::from_utf8(get(from)?.to_vec()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_font_list_holds_until_a_folder_changes() {
        let dir = std::env::temp_dir().join(format!("limusic-fonts-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        // Two links back up: followed, they double at each level.
        for link in ["sub/x", "sub/y"] {
            std::os::unix::fs::symlink(&dir, dir.join(link)).unwrap();
        }
        let roots = [dir.clone(), dir.join("absent")];
        let face = FaceInfo {
            id: ID::dummy(),
            source: Source::File(dir.join("sub/a.ttc")),
            index: 3,
            families: vec![
                ("Ä\tB".into(), Language::English_UnitedStates),
                ("乙".into(), Language::English_UnitedStates),
            ],
            post_script_name: "A-B".into(),
            style: Style::Italic,
            weight: Weight(650),
            stretch: Stretch::Condensed,
            monospaced: true,
        };
        let faces = [(&face, None), (&face, Some((100., 912.5)))];
        let list = || encode(&roots, watch(&roots), &faces).unwrap();

        let bytes = list();
        let back = decode(&bytes, &roots).expect("nothing changed");
        assert_eq!(back.len(), 2);
        for ((face, axis), kept) in faces.iter().zip(&back) {
            assert_eq!(format!("{:?}", kept.0), format!("{face:?}"));
            assert_eq!(kept.1, *axis);
        }
        // Other roots, and a file cut short or with something after it.
        assert!(decode(&bytes, &roots[..1]).is_none());
        assert!((0..bytes.len()).all(|n| decode(&bytes[..n], &roots).is_none()));
        assert!(decode(&[&bytes[..], b"x"].concat(), &roots).is_none());

        // A font added to a folder below a root, then a root that was not there.
        std::fs::write(dir.join("sub/new.ttf"), b"").unwrap();
        assert!(decode(&bytes, &roots).is_none());
        let bytes = list();
        assert!(decode(&bytes, &roots).is_some());
        std::fs::create_dir(dir.join("absent")).unwrap();
        assert!(decode(&bytes, &roots).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
