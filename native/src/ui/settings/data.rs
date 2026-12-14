//! Settings ▸ Data and storage: the proxy, and what the app keeps on disk by kind (#705), with the
//! audio cache's clear button.

use std::path::{Path, PathBuf};

use gpui::{div, prelude::*, px, relative, AnyElement, Context, FontWeight, Hsla, Window};
use gpui_component::input::Input;
use gpui_component::ActiveTheme as _;

use super::super::{motion, toast};
use super::rows::{self, Row, Section};
use super::Settings;
use crate::i18n::t;
use crate::theme;

/// Bytes on disk by what they are, as the Tauri app's `StorageUsage` counts them: both apps keep
/// one profile.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Usage {
    library: u64,
    audio: u64,
    karaoke: u64,
    models: u64,
    web: u64,
    other: u64,
}

impl Usage {
    fn get(&self, kind: &str) -> u64 {
        match kind {
            "library" => self.library,
            "audio" => self.audio,
            "karaoke" => self.karaoke,
            "models" => self.models,
            "web" => self.web,
            _ => self.other,
        }
    }

    fn total(&self) -> u64 {
        self.library + self.audio + self.karaoke + self.models + self.web + self.other
    }
}

/// The kinds in the bar's order, each with its hint (`STORAGE`). The colours are layout.css's
/// `--storage-N`, the last one muted.
const KINDS: [(&str, &str); 6] = [
    ("library", "settings.data.library_hint"),
    ("audio", "settings.data.audio_hint"),
    ("karaoke", "karaoke.settings.cache_used_desc"),
    ("models", "settings.data.models_hint"),
    ("web", "settings.data.web_hint"),
    ("other", "settings.data.other_hint"),
];

/// Apparent size of a file, or of everything under a directory. Symlinks are not followed.
fn disk_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path).into_iter().flatten().flatten().map(|e| disk_size(&e.path())).sum()
}

/// The data dir's top-level entries, sorted. Anything not named is a webview's: the Tauri app's
/// WebKitGTK keeps its folders here, beside ours, and the sign-in helper's browser profile too.
fn tally(dir: &Path) -> Usage {
    let mut u = Usage::default();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let slot = match name.to_string_lossy().as_ref() {
            "audio-cache" => &mut u.audio,
            "karaoke-cache" => &mut u.karaoke,
            "models" | "runtime" => &mut u.models,
            // Also a quarantined `limusic.corrupt-<stamp>.sqlite`.
            n if n.starts_with("limusic.") && n.contains("sqlite") => &mut u.library,
            n if n.starts_with("limusic") => &mut u.other,
            "cipher_cache" | "covers" | "app-icon.png" => &mut u.other,
            _ => &mut u.web,
        };
        *slot += disk_size(&entry.path());
    }
    u
}

/// The profile's folders: the data dir, then the cache and local data dirs where they differ.
fn measure() -> Usage {
    const ID: &str = "com.limusic.desktop";
    let data = dirs::data_dir().map(|d| d.join(ID));
    let mut u = data.as_deref().map(tally).unwrap_or_default();
    let mut seen: Vec<PathBuf> = data.into_iter().collect();
    for dir in [dirs::data_local_dir(), dirs::cache_dir()].into_iter().flatten() {
        let dir = dir.join(ID);
        if !seen.contains(&dir) {
            u.web += disk_size(&dir);
            seen.push(dir);
        }
    }
    u
}

/// `formatCacheSize`: one decimal, binary steps.
pub(super) fn size(bytes: u64) -> String {
    if bytes < 1024 {
        return "0 KB".into();
    }
    let kb = bytes as f64 / 1024.;
    if kb < 1024. {
        return format!("{kb:.1} KB");
    }
    let mb = kb / 1024.;
    if mb < 1024. {
        return format!("{mb:.1} MB");
    }
    format!("{:.1} GB", mb / 1024.)
}

impl Settings {
    /// Measure the disk, off the window's thread: a big audio cache is many files.
    pub(super) fn measure(&mut self, cx: &mut Context<Self>) {
        let job = cx.background_executor().spawn(async { measure() });
        cx.spawn(async move |this, cx| {
            let usage = job.await;
            let _ = this.update(cx, |this, cx| {
                this.usage = Some(usage);
                this.clearing = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn data(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let theme = cx.theme();
        let (muted, dark) = (theme.muted_foreground, theme.is_dark());
        let colours = theme::storage(dark);
        let usage = self.usage;
        // The sizes fade in over the dots once measured.
        let shown = motion::arrive(
            "settings-usage",
            usage.is_some(),
            motion::normal(cx),
            &motion::enter(cx),
            window,
            cx,
        );
        let mut rows = vec![Row::new("settings.data.used")
            .hint("settings.data.used_hint")
            .control(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(usage.map_or_else(|| "…".to_owned(), |u| size(u.total()))),
            )
            .below(bar(usage, &colours, muted, shown, cx))];
        for (i, (kind, hint)) in KINDS.iter().enumerate() {
            let dot = colours.get(i).copied().unwrap_or(muted);
            let bytes = usage.map(|u| u.get(kind));
            let mut row =
                Row::new(format!("settings.data.{kind}")).hint(hint).dot(dot).tall().control(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(bytes.map_or_else(|| "…".to_owned(), size)),
                );
            // The action rides next to the title, so every size stays in one column.
            match *kind {
                "audio" => row = row.extra(self.clear_button(cx)),
                "karaoke" => row = row.extra(self.karaoke_clear(true, cx)),
                // Models are removed one by one in Playback ▸ Karaoke.
                "models" => row = row.extra(self.manage_models(cx)),
                _ => {}
            }
            rows.push(row);
        }
        vec![
            Section::new(
                "settings.sections.network",
                vec![Row::new("settings.general.proxy")
                    .hint("settings.general.proxy_hint")
                    .below(self.proxy_form(cx))],
            ),
            Section::new("settings.sections.storage", rows),
        ]
    }

    fn proxy_form(&self, _: &mut Context<Self>) -> AnyElement {
        let (st, input) = (self.state.clone(), self.proxy.clone());
        let save = move |cx: &mut gpui::App| {
            let value = input.read(cx).value().trim().to_owned();
            st.db.set_setting("proxy", &value);
            toast::success(cx, t("toasts.proxy_saved"));
        };
        let save2 = save.clone();
        div()
            .flex()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .on_action(move |_: &gpui_component::input::Enter, _, cx| save2(cx))
                    .child(Input::new(&self.proxy).rounded(theme::radius_4xl())),
            )
            .child(rows::outline("proxy-save", t("common.save"), move |_, _, cx| save(cx)).h_9())
            .into_any_element()
    }

    /// The audio cache's clear, the size measured again after it.
    /// Manage: over to Playback ▸ Karaoke, scrolled to the tiers and lit.
    fn manage_models(&self, cx: &mut Context<Self>) -> AnyElement {
        use gpui_component::Sizable as _;
        let view = cx.entity().downgrade();
        super::super::widgets::button("karaoke-manage")
            .outline()
            .xsmall()
            .h_5()
            .px_2()
            .label(t("settings.data.manage"))
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    // Through `go`: Data's rows leave `places`, or `land` gives up on the key.
                    this.go(super::Tab::Playback, window, cx);
                    this.land = Some(super::KARAOKE.into());
                });
            })
            .into_any_element()
    }

    fn clear_button(&self, cx: &mut Context<Self>) -> AnyElement {
        use gpui_component::{Disableable as _, Sizable as _};
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        let label =
            if self.clearing { t("common.loading") } else { t("settings.data.clear_cache_button") };
        super::super::widgets::button("clear-cache")
            .outline()
            .xsmall()
            .h_5()
            .px_2()
            .label(label)
            .disabled(self.clearing)
            .on_click(move |_, _, cx| {
                st.clear_caches();
                toast::success(cx, t("toasts.caches_cleared"));
                let _ = view.update(cx, |this, cx| {
                    this.clearing = true;
                    this.measure(cx);
                    cx.notify();
                });
            })
            .into_any_element()
    }
}

/// One segment per kind, sized by its share, 2px apart; the rows below are its legend. Grey until
/// measured, the segments fading in over it.
fn bar(
    usage: Option<Usage>,
    colours: &[Hsla],
    muted: Hsla,
    shown: f32,
    cx: &gpui::App,
) -> AnyElement {
    let track = cx.theme().muted;
    let total = usage.map(|u| u.total()).unwrap_or(0) as f32;
    let segments = KINDS.iter().enumerate().filter_map(|(i, (kind, _))| {
        let bytes = usage?.get(kind) as f32;
        (total > 0. && bytes > 0.).then(|| {
            div()
                .min_w_1()
                .flex_basis(relative(0.))
                .flex_grow(bytes / total)
                .bg(colours.get(i).copied().unwrap_or(muted))
        })
    });
    div()
        .relative()
        .h_2()
        .rounded_full()
        .overflow_hidden()
        .bg(track)
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .gap(px(2.))
                .opacity(shown)
                .children(segments),
        )
        .into_any_element()
}
