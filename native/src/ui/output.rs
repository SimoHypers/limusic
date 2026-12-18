//! Where this computer's sound comes out: its outputs, under "This computer" in the player bar's
//! devices picker (D109). New in the native app: the Tauri app plays through the system's default
//! output only, so moving to headphones or a USB DAC meant the system's sound settings.
//!
//! The engine's player lists the outputs and plays through the pick (`Player::set_audio_device`);
//! an output unplugged plays through the system's default until it is back, and the list follows
//! an output plugged in or out while the picker is open. The pick belongs to this computer, so a
//! backup does not carry it.

use std::sync::Arc;

use gpui::{div, prelude::*, px, AnyElement, App, ElementId, Entity, FontWeight, Global};
use gpui_component::ActiveTheme as _;
use limusic_core::rt;
use limusic_core::state::AppState;
use player::AudioDevice;
use serde_json::{json, Value};

use super::widgets::icon;
use super::{motion, nav};
use crate::i18n::t;
use crate::theme;

const KEY: &str = "native_audio_device";
/// The rows sit under the name of "This computer": its padding, glyph box and gap.
const INDENT: f32 = 10. + 32. + 12.;

/// The outputs as the player last listed them, and the pick.
pub struct Outputs {
    list: Vec<AudioDevice>,
    /// What the listener picked, kept with the name the system gave it so it can be named while
    /// unplugged. `None` is the system's default.
    picked: Option<AudioDevice>,
    /// The latest listing asked for: an older one finishing after it is dropped.
    asked: u64,
}

struct OutputsModel(Entity<Outputs>);
impl Global for OutputsModel {}

fn model(cx: &App) -> Entity<Outputs> {
    cx.global::<OutputsModel>().0.clone()
}

/// The stored pick, `{name, description}`.
fn read(raw: Option<String>) -> Option<AudioDevice> {
    let v: Value = serde_json::from_str(&raw?).ok()?;
    let name = v["name"].as_str().filter(|n| !n.is_empty())?.to_owned();
    let description = v["description"].as_str().unwrap_or(&name).to_owned();
    Some(AudioDevice { name, description })
}

/// Read the pick and hand it to the player, before anything plays. After the `Ui` global.
pub fn init(state: &Arc<AppState>, cx: &mut App) {
    let picked = read(state.db.get_setting(KEY));
    let entity = cx.new(|_| Outputs { list: Vec::new(), picked: picked.clone(), asked: 0 });
    cx.set_global(OutputsModel(entity));
    // From the player's own thread; the window hears it as an event (`on_event`).
    let app = state.app.clone();
    state.player.on_audio_devices(move || {
        let _ = app.emit("audio-devices", ());
    });
    if let Some(p) = picked {
        state.player.set_audio_device(Some(&p.name));
    }
}

/// `audio-devices`: an output came or went, or the sound moved.
pub fn on_event(name: &str, cx: &mut App) {
    if name == "audio-devices" {
        refresh(cx);
    }
}

/// List the outputs again, off the window's thread: mpv answers on its core lock.
pub fn refresh(cx: &mut App) {
    let st = nav::state(cx);
    let entity = model(cx);
    let asked = entity.update(cx, |o, _| {
        o.asked += 1;
        o.asked
    });
    let job = rt::spawn_blocking(move || st.player.audio_devices());
    cx.spawn(async move |cx| {
        let Ok(list) = job.await else { return };
        cx.update(|cx| {
            let changed = entity.update(cx, |o, cx| {
                let changed = o.asked == asked && o.list != list;
                if changed {
                    o.list = list;
                    cx.notify();
                }
                changed
            });
            // The picker's rows are built by its popover, which nothing else redraws.
            if changed {
                cx.refresh_windows();
            }
        });
    })
    .detach();
}

/// Play through `pick`, or the system's default with `None`, and remember it.
fn pick(pick: Option<AudioDevice>, cx: &mut App) {
    let st = nav::state(cx);
    match &pick {
        Some(d) => st
            .db
            .set_setting(KEY, &json!({ "name": d.name, "description": d.description }).to_string()),
        None => st.db.delete_setting(KEY),
    }
    st.player.set_audio_device(pick.as_ref().map(|d| d.name.as_str()));
    model(cx).update(cx, |o, cx| {
        o.picked = pick;
        cx.notify();
    });
}

/// The glyph for an output, from what the system calls it.
fn glyph(d: &AudioDevice) -> &'static str {
    let s = format!("{} {}", d.name, d.description).to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| s.contains(w));
    if has(&["headphone", "headset", "earbud", "airpods", "buds", "bluez", "bluetooth"]) {
        "HeadphonesIcon"
    } else if has(&["hdmi", "displayport", "monitor", " tv"]) {
        "Tv01Icon"
    } else if has(&["usb"]) {
        "UsbIcon"
    } else {
        "Speaker01Icon"
    }
}

/// The picker's rows for this computer's outputs: the system's default, then each output, the one
/// playing ticked; a pick that is unplugged stays listed, greyed, with the default ticked meanwhile.
/// Nothing when there is one output and no pick: no choice to make. `chosen` runs after a row is
/// clicked (the picker closes, and moves the music here when it played elsewhere).
pub fn rows(chosen: impl Fn(&mut App) + Clone + 'static, cx: &App) -> Option<AnyElement> {
    let o = model(cx).read(cx);
    if o.list.len() < 2 && o.picked.is_none() {
        return None;
    }
    let present = |name: &str| o.list.iter().any(|d| d.name == name);
    let missing = o.picked.clone().filter(|p| !present(&p.name));
    let in_use = o.picked.as_ref().filter(|p| present(&p.name)).map(|p| p.name.clone());
    let mut rows = vec![row(
        "output-default".into(),
        "ComputerSettingsIcon",
        t("player.output_default"),
        None,
        in_use.is_none(),
        None,
        chosen.clone(),
    )];
    for d in &o.list {
        rows.push(row(
            ElementId::Name(format!("output-{}", d.name).into()),
            glyph(d),
            d.description.clone(),
            None,
            in_use.as_deref() == Some(&d.name),
            Some(d.clone()),
            chosen.clone(),
        ));
    }
    if let Some(m) = missing {
        rows.push(row(
            "output-missing".into(),
            glyph(&m),
            m.description.clone(),
            Some(t("player.output_missing")),
            false,
            None,
            chosen,
        ));
    }
    Some(div().flex().flex_col().children(rows).into_any_element())
}

/// One output: its glyph, its name, and a tick on the one playing. `to` is what a click picks
/// (`None` is the default); `note` greys a row out and says why, and it takes no click.
fn row(
    id: ElementId,
    glyph: &'static str,
    name: String,
    note: Option<String>,
    active: bool,
    to: Option<AudioDevice>,
    chosen: impl Fn(&mut App) + 'static,
) -> AnyElement {
    let key = id.clone();
    let enabled = note.is_none();
    let chosen = std::rc::Rc::new(chosen);
    motion::hovered(id, move |h, _, cx| {
        let theme = cx.theme();
        let (fg, muted, primary) = (theme.foreground, theme.muted_foreground, theme.primary);
        let lit = if enabled { h.t } else { 0. };
        let (to, chosen) = (to.clone(), chosen.clone());
        let el = div()
            .id(key.clone())
            .w_full()
            .h(px(32.))
            .pl(px(INDENT))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap_2()
            .rounded(theme::radius_lg())
            .bg(theme.accent.opacity(lit))
            .when(!enabled, |d| d.opacity(0.5))
            .when(enabled, |d| {
                d.cursor_pointer().on_click(move |_, _, cx| {
                    pick(to.clone(), cx);
                    chosen(cx)
                })
            })
            .child(icon(glyph).size(px(16.)).flex_none().text_color(if active {
                primary
            } else {
                muted
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .when(active, |d| d.font_weight(FontWeight::MEDIUM))
                    .text_color(if active { primary } else { fg })
                    .child(name.clone()),
            )
            .when_some(note.clone(), |d, n| {
                d.child(div().flex_none().text_xs().text_color(muted).child(n))
            })
            .when(active, |d| {
                d.child(icon("Tick02Icon").size(px(16.)).flex_none().text_color(primary))
            });
        h.track(el).into_any_element()
    })
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use player::AudioDevice;

    fn out(name: &str, description: &str) -> AudioDevice {
        AudioDevice { name: name.into(), description: description.into() }
    }

    #[test]
    fn each_kind_of_output_has_its_glyph() {
        use super::glyph;
        assert_eq!(
            glyph(&out("pipewire/alsa_output.analog-stereo", "Built-in Audio")),
            "Speaker01Icon"
        );
        assert_eq!(glyph(&out("pipewire/bluez_output.AC_80.1", "WH-1000XM4")), "HeadphonesIcon");
        assert_eq!(
            glyph(&out("pipewire/alsa_output.hdmi-stereo", "GP106 Digital Stereo (HDMI)")),
            "Tv01Icon"
        );
        assert_eq!(glyph(&out("wasapi/{0.0.0}", "Speakers (USB Audio DAC)")), "UsbIcon");
    }

    #[test]
    fn a_stored_pick_reads_back_and_a_broken_one_is_the_default() {
        use super::read;
        let p = read(Some(r#"{"name":"pipewire/x","description":"Desk"}"#.into())).unwrap();
        assert_eq!((p.name.as_str(), p.description.as_str()), ("pipewire/x", "Desk"));
        assert!(read(Some("not json".into())).is_none());
        assert!(read(Some(r#"{"name":""}"#.into())).is_none());
        assert!(read(None).is_none());
    }
}
