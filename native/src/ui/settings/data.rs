//! Settings ▸ Data and storage: the proxy, what the app keeps on disk by kind (#705) with the
//! audio cache's clear button, and the backups: export, restore and the automatic ones
//! (`AutomaticBackupSettings.svelte`). The backup dialog itself is `ui/backup.rs`.

use std::path::{Path, PathBuf};

use gpui::{
    div, prelude::*, px, relative, AnyElement, App, Context, Entity, FontWeight, Hsla,
    PathPromptOptions, Window,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _};
use limusic_core::auto_backup::{Schedule, Status};

use super::super::backup::{self, Backups, Mode};
use super::super::{motion, toast};
use super::rows::{self, Row, Section};
use super::Settings;
use crate::i18n::{t, tf};
use crate::theme;

/// The interval's units, as the schedule counts them (`backup-interval.ts`).
const UNITS: [(&str, u32); 3] = [("hours", 1), ("days", 24), ("weeks", 168)];

/// `backupInterval`: the largest unit that divides `hours`.
fn split(hours: u32) -> (u32, &'static str) {
    for (unit, h) in [("weeks", 168), ("days", 24)] {
        if hours % h == 0 {
            return (hours / h, unit);
        }
    }
    (hours, "hours")
}

fn unit_hours(unit: &str) -> u32 {
    UNITS.iter().find(|(u, _)| *u == unit).map_or(1, |(_, h)| *h)
}

/// The automatic backups' interval as it is being edited: every change saves at once, like the
/// rest of Settings, and the fields fall back to the saved schedule when a save fails.
pub(super) struct BackupForm {
    pub(super) amount: Entity<InputState>,
    unit: &'static str,
    /// The interval the fields were filled from: a schedule changed elsewhere refills them.
    seen: u32,
    saving: bool,
    error: Option<String>,
}

impl BackupForm {
    pub(super) fn new(window: &mut Window, cx: &mut App) -> Self {
        let hours = cx.global::<Backups>().status.schedule.interval_hours;
        let (n, unit) = split(hours);
        let amount = cx.new(|cx| InputState::new(window, cx).default_value(n.to_string()));
        BackupForm { amount, unit, seen: hours, saving: false, error: None }
    }

    /// The schedule changed (a save here, or a status read): show it, unless it is already shown,
    /// so a field being typed in keeps what is typed.
    pub(super) fn follow(&mut self, window: &mut Window, cx: &mut App) {
        let hours = cx.global::<Backups>().status.schedule.interval_hours;
        if hours != self.seen {
            self.fill(hours, window, cx);
        }
    }

    fn fill(&mut self, hours: u32, window: &mut Window, cx: &mut App) {
        let (n, unit) = split(hours);
        self.seen = hours;
        self.unit = unit;
        self.amount.update(cx, |s, cx| s.set_value(n.to_string(), window, cx));
    }
}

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
            "cipher_cache" | "covers" | "fonts" | "system-fonts.list" | "lyric-drafts"
            | "ai-lists" => &mut u.other,
            n if n.starts_with("native-") => &mut u.other,
            // The picked app icon, and the copies shortcuts and launchers point at.
            n if n.starts_with("app-icon") => &mut u.other,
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
            self.backups(window, cx),
        ]
    }

    fn backups(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Section {
        let status = cx.global::<Backups>().status.clone();
        let on = status.schedule.enabled;
        let view = cx.entity().downgrade();
        let export = rows::outline(
            "backup-export",
            t("settings.data.backup_export_action"),
            |_, window, cx| backup::open(Mode::Export, None, window, cx),
        );
        let restore = rows::outline(
            "backup-restore",
            t("settings.data.backup_restore_action"),
            |_, window, cx| backup::open(Mode::Restore, None, window, cx),
        );
        let switch = rows::switch("auto-backup", on, move |on, window, cx| {
            let _ = view.update(cx, |this, cx| this.switch_auto(on, window, cx));
        })
        .disabled(self.backup.saving);
        let mut auto = Row::new("settings.data.auto_backup")
            .hint("settings.data.auto_backup_hint")
            .control(switch);
        if on || self.backup.error.is_some() {
            auto = auto.below(self.auto_details(&status, window, cx));
        }
        Section::new(
            "settings.sections.backup",
            vec![
                Row::new("settings.data.backup_export")
                    .hint("settings.data.backup_export_hint")
                    .tall()
                    .control(export),
                Row::new("settings.data.backup_restore")
                    .hint("settings.data.backup_restore_hint")
                    .tall()
                    .control(restore),
                auto,
            ],
        )
    }

    /// Under the switch while backups are on: how often, where, how many are kept, how it went.
    fn auto_details(
        &mut self,
        status: &Status,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use gpui_component::Sizable as _;
        let saving = self.backup.saving;
        // The lines under the switch fade in as backups are turned on.
        let shown = motion::arrive(
            "auto-backup-details",
            status.schedule.enabled,
            motion::normal(cx),
            &motion::enter(cx),
            window,
            cx,
        );
        let theme = cx.theme();
        let (muted, danger, rule) = (theme.muted_foreground, theme.danger, theme.border);
        let view = cx.entity().downgrade();
        let units = UNITS
            .iter()
            .map(|(u, _)| (*u, t(&format!("settings.data.auto_backup_{u}")), None))
            .collect();
        let pick = rows::picker("auto-backup-unit", units, self.backup.unit, {
            let view = view.clone();
            move |unit, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.backup.unit = unit;
                    this.commit_interval(window, cx);
                });
            }
        });
        let field = div().w(px(48.)).flex_none().border_b_1().border_color(rule).child(
            Input::new(&self.backup.amount)
                .appearance(false)
                .disabled(saving)
                .h(px(22.))
                .px_0()
                .py_0()
                .text_xs()
                .line_height(px(22.)),
        );
        let every = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().flex_none().child(t("settings.data.auto_backup_interval")))
            .child(field)
            .child(div().flex_none().child(pick));
        let small = |id: &'static str, key: &str| {
            super::super::widgets::button(id)
                .outline()
                .xsmall()
                .h_5()
                .px_2()
                .flex_none()
                .label(t(key))
                .disabled(saving)
        };
        let folder = status.schedule.folder.clone();
        let open_at = folder.clone();
        let place = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().min_w_0().text_color(muted).child(folder))
            .child(small("auto-backup-folder", "settings.data.auto_backup_folder").on_click({
                let view = view.clone();
                move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.change_folder(window, cx));
                }
            }))
            .child(
                small("auto-backup-open", "settings.data.auto_backup_open")
                    .on_click(move |_, _, cx| cx.open_with_system(std::path::Path::new(&open_at))),
            );
        let line = |text: String, colour: Hsla| div().text_color(colour).child(text);
        let mut lines = vec![];
        if let Some(e) = &status.error {
            lines.push(line(tf("settings.data.auto_backup_failed", &[("error", e)]), danger));
        }
        if status.paused_for_restore {
            lines.push(line(t("settings.data.auto_backup_paused"), muted));
        } else if let Some(last) = status.last_success {
            lines.push(line(
                tf("settings.data.auto_backup_last", &[("date", &backup::when(last, cx))]),
                muted,
            ));
            let next = last + i64::from(status.schedule.interval_hours) * 3_600;
            lines.push(line(
                tf("settings.data.auto_backup_next", &[("date", &backup::when(next, cx))]),
                muted,
            ));
        } else if status.error.is_none() {
            lines.push(line(t("settings.data.auto_backup_pending"), muted));
        }
        let retained = status.retained_backups.to_string();
        // Signed out by the server, the recovery code is still here, and in the file.
        let friends = &self.state.friends;
        let friends = friends.signed_in() || friends.recovery().is_some();
        div()
            .mt_3()
            .flex()
            .flex_col()
            .gap_2()
            .text_xs()
            .when(status.schedule.enabled, |d| {
                d.opacity(shown)
                    .child(every)
                    .child(place)
                    .child(line(
                        tf("settings.data.auto_backup_retention", &[("count", &retained)]),
                        muted,
                    ))
                    .when(friends, |d| d.child(line(t("settings.data.auto_backup_friends"), muted)))
                    .children(lines)
            })
            .children(self.backup.error.clone().map(|e| line(e, danger)))
            .into_any_element()
    }

    /// The switch: turning on with no folder yet starts with the folder.
    fn switch_auto(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let schedule = cx.global::<Backups>().status.schedule.clone();
        if on && schedule.folder.is_empty() {
            self.pick_folder(window, cx, |this, folder, window, cx| {
                // Read again: the schedule may have moved while the picker was open.
                let schedule = cx.global::<Backups>().status.schedule.clone();
                this.save_schedule(Schedule { enabled: true, folder, ..schedule }, window, cx);
            });
            return;
        }
        self.save_schedule(Schedule { enabled: on, ..schedule }, window, cx);
    }

    fn change_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pick_folder(window, cx, |this, folder, window, cx| {
            let schedule = cx.global::<Backups>().status.schedule.clone();
            if folder != schedule.folder {
                this.save_schedule(Schedule { folder, ..schedule }, window, cx);
            }
        });
    }

    /// A folder from the system's picker, then `then` with it. A closed picker draws again, so a
    /// switch flipped on with no folder shows off.
    fn pick_folder(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let folder = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let _ = this.update_in(cx, |this, window, cx| match folder {
                Some(f) => then(this, f.to_string_lossy().into_owned(), window, cx),
                None => cx.notify(),
            });
        })
        .detach();
    }

    /// The interval field and unit, saved when they make a whole number of hours in range.
    pub(super) fn commit_interval(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let schedule = cx.global::<Backups>().status.schedule.clone();
        let per = unit_hours(self.backup.unit);
        let max = 8_760 / per;
        let typed = self.backup.amount.read(cx).value().trim().parse::<u32>().ok();
        let Some(n) = typed.filter(|n| (1..=max).contains(n)) else {
            self.backup.error = Some(tf(
                "settings.data.auto_backup_invalid_interval",
                &[("max", &max.to_string())],
            ));
            let saved = schedule.interval_hours;
            self.backup.fill(saved, window, cx);
            cx.notify();
            return;
        };
        self.backup.error = None;
        if n * per != schedule.interval_hours {
            self.save_schedule(Schedule { interval_hours: n * per, ..schedule }, window, cx);
        }
        cx.notify();
    }

    fn save_schedule(&mut self, schedule: Schedule, window: &mut Window, cx: &mut Context<Self>) {
        self.backup.saving = true;
        self.backup.error = None;
        cx.notify();
        let (auto, db) = (cx.global::<Backups>().auto.clone(), self.state.db.clone());
        let job = limusic_core::rt::spawn_blocking(move || auto.configure(&db, schedule));
        cx.spawn_in(window, async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update_in(cx, |this, window, cx| {
                this.backup.saving = false;
                if let Err(e) = got {
                    this.backup.error =
                        Some(tf("settings.data.auto_backup_save_failed", &[("error", &e)]));
                }
                backup::refresh(cx);
                let saved = cx.global::<Backups>().status.schedule.interval_hours;
                this.backup.fill(saved, window, cx);
                cx.notify();
            });
        })
        .detach();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interval_shows_in_its_largest_whole_unit() {
        assert_eq!(split(24), (1, "days"));
        assert_eq!(split(48), (2, "days"));
        assert_eq!(split(168), (1, "weeks"));
        assert_eq!(split(36), (36, "hours"));
        assert_eq!(split(8_760), (365, "days"));
    }
}
