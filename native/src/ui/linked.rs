//! What linked devices share that this window keeps (D158): the look, for a device that matches it
//! (Settings › Appearance, "Match my other devices"), and the recent searches (`search/recent.rs`).
//! The engine carries both and asks who shares what (`limusic_core::devicelink`); this reads them
//! off the wire, puts them on, and tells the engine what they are here.
//!
//! The wire's look is a preset, an accent, a hue, a corner and two bundled faces, null for the
//! preset's own. Light or dark is not on it, and neither is a face of this computer's: each device
//! keeps its own.

use gpui::{App, Global};
use gpui_component::Theme;
use limusic_core::db::Db;
use serde_json::{json, Value};

use super::{nav, search::recent};
use crate::theme::{self, Custom};

/// The look as the wire has it now. What is drawn is held against it, so only a change of what the
/// wire carries goes out, and one that just came in does not.
struct Sent(Value);
impl Global for Sent {}

/// Set each time another device's look has been put on: what shows the look's own values (the
/// Appearance page's sliders and fields) reads them again.
pub struct Arrived;
impl Global for Arrived {}

/// After the `Ui` global and the saved theme.
pub fn init(cx: &mut App) {
    recent::init(cx);
    let state = nav::state(cx);
    let look = current(&state.db);
    state.link.sync_look_changed(look.clone(), false);
    cx.set_global(Sent(look));
    // Every way of changing the look ends in `theme::apply`. So do a song's colours and light or
    // dark, which leave the wire's look as it was.
    cx.observe_global::<Theme>(|cx| {
        let state = nav::state(cx);
        let look = current(&state.db);
        if look != cx.global::<Sent>().0 {
            cx.set_global(Sent(look.clone()));
            state.link.sync_look_changed(look, true);
        }
    })
    .detach();
}

pub fn on_event(name: &str, v: &Value, cx: &mut App) {
    match name {
        "link-sync-searches" => recent::arrived(v, cx),
        "link-sync-theme" => put_on(v, cx),
        _ => {}
    }
}

/// Wear another device's look, in one draw.
fn put_on(v: &Value, cx: &mut App) {
    let state = nav::state(cx);
    // Changed here, or by a third device, since the engine took this one.
    if v["at_ms"].as_i64() != Some(state.link.theme_at()) {
        return;
    }
    let before = current(&state.db);
    for (key, value) in taken(v, &Custom::load(&state.db)) {
        state.db.set_setting(key, &value);
    }
    let look = current(&state.db);
    cx.set_global(Sent(look.clone()));
    if look != before {
        theme::apply_saved(&state.db, cx);
        cx.set_global(Arrived);
    }
    state.link.sync_look_changed(look, false);
}

fn current(db: &Db) -> Value {
    let preset = db.get_setting(theme::THEME_KEY).unwrap_or_default();
    wire(&preset, &Custom::load(db))
}

/// Whether both devices have this face under this name.
fn shared(face: &str) -> bool {
    face == theme::SYSTEM || theme::bundled_faces().any(|f| f == face)
}

/// A look as linked devices share it: `sync_theme` without what the engine adds.
fn wire(preset: &str, c: &Custom) -> Value {
    let preset = theme::PRESETS.iter().find(|(id, _)| *id == preset).map_or("default", |p| p.0);
    let face = |f: &Option<String>| f.clone().filter(|f| shared(f));
    // An f32 written out in full is 5.599999904...
    let num = |n: f32| (n as f64 * 100.).round() / 100.;
    json!({
        "theme": preset,
        "accent": c.accent.as_ref().map(|a| a.to_lowercase()),
        "hue": c.hue.map(num),
        // In px, the phone's unit.
        "radius_px": c.radius.map(|r| num(r * 16.)),
        "font_body": face(&c.sans),
        "font_heading": face(&c.heading),
    })
}

/// The settings that put `look` on over `mine`, "" for the preset's own. A preset or a face this app
/// does not know keeps the one here. So does no face at all while the one here is this computer's:
/// the wire cannot name that one, and the other device does not know it is there.
fn taken(look: &Value, mine: &Custom) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Some((id, _)) = theme::PRESETS.iter().find(|(id, _)| look["theme"] == **id) {
        out.push((theme::THEME_KEY, id.to_string()));
    }
    let accent = look["accent"].as_str().filter(|a| theme::parse_hex(a).is_some());
    out.push((theme::ACCENT_KEY, accent.unwrap_or_default().to_lowercase()));
    let num = |name: &str, max: f64, unit: f64| {
        look[name].as_f64().map_or(String::new(), |n| (n.clamp(0., max) / unit).to_string())
    };
    out.push((theme::HUE_KEY, num("hue", 360., 1.)));
    out.push((theme::RADIUS_KEY, num("radius_px", 24., 16.)));
    for (name, key, mine) in [
        ("font_body", theme::SANS_KEY, &mine.sans),
        ("font_heading", theme::HEADING_KEY, &mine.heading),
    ] {
        match look[name].as_str() {
            Some(face) if shared(face) => out.push((key, face.to_owned())),
            Some(_) => {}
            None if mine.as_ref().is_some_and(|f| !shared(f)) => {}
            None => out.push((key, String::new())),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Db {
        Db::open(std::path::Path::new(":memory:")).unwrap()
    }

    fn put(db: &Db, look: &Value) {
        for (key, value) in taken(look, &Custom::load(db)) {
            db.set_setting(key, &value);
        }
    }

    /// `sync_theme` as the phone writes it (`toThemeWire` in SyncWire.kt).
    fn phone() -> Value {
        json!({
            "kind": "sync_theme", "at_ms": 9, "theme": "breeze", "accent": "#e11d48", "hue": null,
            "radius_px": 5.6, "font_body": "DM Sans", "font_heading": null,
        })
    }

    #[test]
    fn a_phones_look_is_put_on_and_reads_back_as_the_same_one() {
        let db = db();
        db.set_setting(theme::HUE_KEY, "120");
        db.set_setting(theme::MODE_KEY, "light");
        put(&db, &phone());
        let c = Custom::load(&db);
        assert_eq!(db.get_setting(theme::THEME_KEY).as_deref(), Some("breeze"));
        assert_eq!(c.accent.as_deref(), Some("#e11d48"));
        assert_eq!((c.hue, c.radius), (None, Some(0.35)), "null is the preset's own");
        assert_eq!((c.sans.as_deref(), c.heading), (Some("DM Sans"), None));
        assert_eq!(db.get_setting(theme::MODE_KEY).as_deref(), Some("light"), "not on the wire");

        // What goes out is what came in, or every look taken would be sent back as a new one.
        let mut sent = phone();
        for added in ["kind", "at_ms"] {
            sent.as_object_mut().unwrap().remove(added);
        }
        assert_eq!(current(&db), sent);
    }

    #[test]
    fn every_look_the_wire_has_survives_the_round() {
        for (id, _) in theme::PRESETS {
            for face in theme::bundled_faces().chain([theme::SYSTEM]) {
                for (hue, radius) in [(0., 0.), (17.5, 7.2), (360., 24.)] {
                    let look = json!({
                        "theme": id, "accent": "#0a0b0c", "hue": hue, "radius_px": radius,
                        "font_body": face, "font_heading": face,
                    });
                    let db = db();
                    put(&db, &look);
                    assert_eq!(current(&db), look);
                }
            }
        }
    }

    #[test]
    fn what_the_wire_cannot_say_stays_here() {
        let db = db();
        db.set_setting(theme::SANS_KEY, "Terminal Propo");
        db.set_setting(theme::HEADING_KEY, "Outfit");
        assert_eq!(current(&db)["font_body"], Value::Null, "a face of this computer's");
        let look = json!({ "theme": "neon", "font_body": null, "font_heading": null });
        put(&db, &look);
        let c = Custom::load(&db);
        assert_eq!((c.sans.as_deref(), c.heading), (Some("Terminal Propo"), None));
        // A look that names a face replaces it.
        put(&db, &json!({ "theme": "neon", "font_body": "Outfit" }));
        assert_eq!(Custom::load(&db).sans.as_deref(), Some("Outfit"));
    }

    #[test]
    fn a_look_this_app_does_not_know_keeps_its_own() {
        let db = db();
        db.set_setting(theme::THEME_KEY, "amoled");
        db.set_setting(theme::SANS_KEY, "Outfit");
        put(
            &db,
            &json!({ "theme": "new one", "accent": "red", "hue": "x", "radius_px": 900, "font_body": "Comic Sans" }),
        );
        let c = Custom::load(&db);
        assert_eq!(db.get_setting(theme::THEME_KEY).as_deref(), Some("amoled"));
        assert_eq!((c.accent, c.hue, c.radius), (None, None, Some(1.5)));
        assert_eq!(c.sans.as_deref(), Some("Outfit"));
    }
}
