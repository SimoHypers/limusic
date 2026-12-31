//! Backup and restore (`BackupDialog.svelte`) and the automatic backups' state
//! (`AutomaticBackupSettings.svelte`, drawn in Settings ▸ Data and storage). The engine does the
//! work (`limusic_core::backup`, `auto_backup`), the same code the Tauri app runs over the same
//! profile; this draws it.
//!
//! Past the web: a restore lists this install's automatic backups by date, one click each, where
//! the web sends you into a folder of files named by random numbers; a backup file dropped on the
//! window or the dialog opens the restore on it; a dropped Spotify file still goes to the import.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    div, prelude::*, px, AnyElement, App, Context, ExternalPaths, FontWeight, Global, Hsla,
    PathPromptOptions, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, WindowExt as _};
use limusic_core::auto_backup::{self, AutoBackup, Kept, Status};
use limusic_core::backup::{self, Manifest, KINDS};
use limusic_core::state::AppState;

use super::stats::Dates;
use super::tracks::Hi;
use super::widgets::{button, icon};
use super::{motion, nav, toast};
use crate::i18n::{t, tf};
use crate::theme;

/// The automatic backups: the engine's worker, and its status as last read.
pub(super) struct Backups {
    pub(super) auto: Arc<AutoBackup>,
    pub(super) status: Status,
}

impl Global for Backups {}

/// Start the schedule. No webview here: a backup goes out without waiting for one (it carries the
/// Tauri app's preferences as that app last handed them in).
pub(super) fn init(state: &Arc<AppState>, cx: &mut App) {
    let auto = Arc::new(AutoBackup::new(&state.db, false));
    cx.set_global(Backups { auto: auto.clone(), status: auto.status() });
    auto_backup::start(state.app.clone(), auto, state.db.clone());
}

pub(super) fn on_event(name: &str, v: &serde_json::Value, cx: &mut App) {
    match name {
        auto_backup::STATUS_EVENT => refresh(cx),
        auto_backup::FAILED_EVENT => {
            let error = v.as_str().unwrap_or_default();
            toast::error(cx, tf("settings.data.auto_backup_failed", &[("error", error)]));
        }
        _ => {}
    }
}

/// Read the status again, telling whoever draws it only when it changed.
pub(super) fn refresh(cx: &mut App) {
    let status = cx.global::<Backups>().auto.status();
    if cx.global::<Backups>().status != status {
        cx.update_global::<Backups, _>(|b, _| b.status = status);
    }
}

/// A unix second as the language writes a day and a time: "Dec 17, 2026, 6:40 PM".
pub(super) fn when(unix: i64, cx: &App) -> String {
    let lang = nav::state(cx).db.get_setting("locale");
    let dates = Dates::new(crate::i18n::current(lang.as_deref()));
    let Some(at) = chrono::DateTime::from_timestamp(unix, 0) else { return String::new() };
    let day = dates.medium(at.with_timezone(&chrono::Local).date_naive());
    format!("{day}, {}", dates.clock(unix))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Export,
    Restore,
}

/// The dialog, over whatever is open (Settings, or the window for a dropped file). `file` starts a
/// restore on it.
pub(super) fn open(mode: Mode, file: Option<PathBuf>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| BackupDialog::new(mode, file, window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        // Nothing closes it while a file is being written or read back.
        let busy = view.read(cx).busy;
        let room = f32::from(super::page_size(window).width) - 32.;
        super::widgets::dialog(dialog, window, cx)
            .w(px(512_f32.min(room)))
            .keyboard(!busy)
            .overlay_closable(!busy)
            .close_button(!busy)
            .child(view.clone())
    });
}

/// The window's drop: a Limusic backup opens the restore on it. `false` for anything else, which
/// the Spotify import looks at next.
pub(super) fn dropped(paths: &ExternalPaths, window: &mut Window, cx: &mut App) -> bool {
    let Some(path) = paths.paths().iter().find(|p| is_backup(p)).cloned() else { return false };
    open(Mode::Restore, Some(path), window, cx);
    true
}

/// A backup names its format first (`backup::Backup`), so the head of the file says: a `.json`
/// whose `format` is ours.
fn is_backup(path: &Path) -> bool {
    let json =
        path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("json"));
    if !json {
        return false;
    }
    let mut head = [0u8; 256];
    let Ok(n) = std::fs::File::open(path).and_then(|mut f| f.read(&mut head)) else { return false };
    let head = String::from_utf8_lossy(&head[..n]);
    let Some(at) = head.find("\"format\"") else { return false };
    let value = head[at + "\"format\"".len()..].trim_start().strip_prefix(':').map(str::trim_start);
    value.is_some_and(|v| v.starts_with(&format!("\"{}\"", backup::FORMAT)))
}

/// The engine's codes as a sentence (`errorText`).
fn error_text(code: &str) -> String {
    match code {
        "bad_format" | "unreadable" => t("backup.error_bad_file"),
        "too_new" => t("backup.error_too_new"),
        other => other.to_owned(),
    }
}

fn kind_icon(kind: &str) -> &'static str {
    match kind {
        "settings" => "Settings02Icon",
        "playlists" => "PlaylistIcon",
        "history" => "HistoryIcon",
        // Link01Icon in the web; the chain everywhere else here.
        "connections" => "Link04Icon",
        "friends" => "UserMultiple02Icon",
        _ => "Key01Icon",
    }
}

struct BackupDialog {
    mode: Mode,
    /// What the file holds, or (export) what this install would write now.
    manifest: Option<Manifest>,
    path: Option<PathBuf>,
    picked: Vec<&'static str>,
    busy: bool,
    /// Restore: this install's automatic backups, newest first.
    kept: Vec<Kept>,
    /// Bumped by every file read: an answer for an earlier pick is dropped.
    reading: u64,
}

impl BackupDialog {
    fn new(mode: Mode, file: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = BackupDialog {
            mode,
            manifest: None,
            path: None,
            picked: Vec::new(),
            busy: false,
            kept: Vec::new(),
            reading: 0,
        };
        let st = nav::state(cx);
        let auto = cx.global::<Backups>().auto.clone();
        match (mode, file) {
            (Mode::Export, _) => {
                let job =
                    limusic_core::rt::spawn_blocking(move || backup::manifest(&st.db, auto.web()));
                cx.spawn_in(window, async move |this, cx| {
                    let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
                    let _ = this.update_in(cx, |this, window, cx| match got {
                        Ok(m) => this.show(m, None, cx),
                        Err(e) => {
                            toast::error(cx, e);
                            window.close_dialog(cx);
                        }
                    });
                })
                .detach();
            }
            (Mode::Restore, Some(path)) => this.read(path, window, cx),
            (Mode::Restore, None) => {
                let job = limusic_core::rt::spawn_blocking(move || auto.kept());
                cx.spawn(async move |this, cx| {
                    let kept = job.await.unwrap_or_default();
                    let _ = this.update(cx, |this, cx| {
                        this.kept = kept;
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        this
    }

    /// Everything the file or this install has, less credentials, which are only ever opted into,
    /// and a file's Friends profile where there is one here already: that key may be the only one.
    fn show(&mut self, m: Manifest, path: Option<PathBuf>, cx: &mut Context<Self>) {
        let keep = self.mode == Mode::Restore && nav::state(cx).friends.has_profile();
        self.picked = KINDS
            .into_iter()
            .filter(|k| m.present.contains(k) && *k != "credentials" && !(keep && *k == "friends"))
            .collect();
        self.manifest = Some(m);
        self.path = path;
        cx.notify();
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // shortcut: GPUI's file prompt takes no type filter; a file that is not a backup is
        // refused with the engine's own message.
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("backup.choose_file").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| this.read(path, window, cx));
        })
        .detach();
    }

    /// What `path` holds, and nothing else: no write happens until Restore.
    fn read(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.reading += 1;
        let reading = self.reading;
        self.busy = true;
        window.refresh();
        let at = path.clone();
        let job = limusic_core::rt::spawn_blocking(move || {
            let text = std::fs::read_to_string(&at).map_err(|_| "unreadable".to_owned())?;
            backup::read_manifest(&text)
        });
        cx.spawn_in(window, async move |this, cx| {
            let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = this.update_in(cx, |this, window, cx| {
                if this.reading != reading {
                    return;
                }
                this.busy = false;
                window.refresh();
                match got {
                    Ok(m) => this.show(m, Some(path), cx),
                    Err(e) => {
                        toast::error(cx, error_text(&e));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picked.is_empty() || self.busy || self.manifest.is_none() {
            return;
        }
        match self.mode {
            Mode::Export => self.export(window, cx),
            Mode::Restore => self.restore(window, cx),
        }
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = format!("limusic-backup-{}.json", chrono::Local::now().format("%Y-%m-%d"));
        let dir = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(|| ".".into());
        let target = cx.prompt_for_new_path(&dir, Some(&name));
        let kinds: Vec<String> = self.picked.iter().map(|k| k.to_string()).collect();
        let (st, auto) = (nav::state(cx), cx.global::<Backups>().auto.clone());
        self.set_busy(true, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let wrote = match target.await {
                Ok(Ok(Some(path))) => Some(
                    limusic_core::rt::spawn_blocking(move || {
                        let b = backup::export(&st.db, &kinds, auto.web())?;
                        backup::write_file(&path, &b, true)
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.to_string())),
                ),
                _ => None,
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.set_busy(false, window, cx);
                match wrote {
                    // The save prompt was closed: the picks stay for another go.
                    None => {}
                    Some(Ok(())) => {
                        window.close_dialog(cx);
                        toast::success(cx, t("backup.export_done"));
                    }
                    Some(Err(e)) => toast::error(cx, error_text(&e)),
                }
            });
        })
        .detach();
    }

    /// Put the picks back, then start again: most of a restore (the cookie, the scrobblers' keys,
    /// the Discord card, the proxy, the theme) is read once, at startup.
    fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else { return };
        let kinds: Vec<String> = self.picked.iter().map(|k| k.to_string()).collect();
        let (st, auto) = (nav::state(cx), cx.global::<Backups>().auto.clone());
        self.set_busy(true, window, cx);
        let job = limusic_core::rt::spawn_blocking(move || -> Result<(), String> {
            let text = std::fs::read_to_string(&path).map_err(|_| "unreadable".to_owned())?;
            let b = backup::parse(&text)?;
            let restored = auto.restore(&st.db, &b, &kinds)?;
            // No webview here to apply the Tauri app's preferences: keep them as its copy, which
            // is what it would have written after applying them, so a backup made here carries them.
            // Past the restore, nothing may stop the restart: that copy only feeds the next backup.
            if let Some(web) = restored.web {
                if let Err(error) = auto.sync_web(&st.db, web, true) {
                    tracing::warn!(%error, "could not keep the restored web preferences");
                }
            }
            Ok(())
        });
        // On the app, not the window: closed to the tray meanwhile, a landed restore still restarts.
        let (this, app) = (cx.entity().downgrade(), cx.to_async());
        cx.foreground_executor()
            .spawn(async move {
                let got = job.await.unwrap_or_else(|e| Err(e.to_string()));
                app.update(|cx| match got {
                    Ok(()) => {
                        toast::success(cx, t("backup.restore_done"));
                        cx.restart();
                    }
                    Err(e) => {
                        let _ = this.update(cx, |this, cx| {
                            this.busy = false;
                            cx.notify();
                        });
                        cx.refresh_windows();
                        toast::error(cx, error_text(&e));
                    }
                });
            })
            .detach();
    }

    /// The dialog's closing rules read `busy` in its builder, which runs only on a window draw.
    fn set_busy(&mut self, busy: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = busy;
        window.refresh();
        cx.notify();
    }

    fn toggle(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        if let Some(i) = self.picked.iter().position(|k| *k == kind) {
            self.picked.remove(i);
        } else {
            self.picked.push(kind);
        }
        cx.notify();
    }

    fn count(&self, kind: &str) -> usize {
        let Some(c) = self.manifest.as_ref().map(|m| &m.counts) else { return 0 };
        match kind {
            "settings" => c.settings + c.web,
            "playlists" => c.playlists,
            "history" => c.plays,
            "connections" => c.connections,
            "friends" => 1,
            _ => c.credentials + c.accounts,
        }
    }

    /// One section: the whole card is its checkbox (`card` in the web), ticked as a tint.
    fn card(
        &self,
        ix: usize,
        kind: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let present = self.manifest.as_ref().is_some_and(|m| m.present.contains(&kind));
        let on = self.picked.contains(&kind);
        let off = !present || self.busy;
        let n = self.count(kind);
        let ticked = motion::follow(
            ("backup-tick", ix),
            on,
            motion::fast(cx),
            motion::enter(cx),
            false,
            window,
            cx,
        );
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let ink = if kind == "credentials" { theme.danger } else { theme.primary };
        let side: AnyElement = match &self.manifest {
            None => div()
                .ml_auto()
                .h(px(24.))
                .w(px(40.))
                .rounded(theme::radius_md())
                .bg(theme.muted)
                .into_any_element(),
            Some(_) if present => {
                let unit = if n == 1 {
                    format!("backup.unit_{kind}_one")
                } else {
                    format!("backup.unit_{kind}")
                };
                div()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(px(24.))
                            .child(n.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(muted)
                            .child(t(&unit)),
                    )
                    .into_any_element()
            }
            Some(_) => div()
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(muted)
                .child(t("backup.not_in_file"))
                .into_any_element(),
        };
        let this = cx.entity().downgrade();
        let tile_bg = motion::mix(theme.muted, ink.opacity(0.12), ticked);
        let tile_ink = motion::mix(muted, ink, ticked);
        let check_bg = ink.opacity(if kind == "credentials" { 0.15 } else { 1. } * ticked);
        let check_border = motion::mix(theme.input, ink, ticked);
        let mark = if kind == "credentials" { ink } else { theme.primary_foreground };
        let fill = ink.opacity(0.10 * ticked);
        let accent = theme.accent;
        let foreground = theme.foreground;
        motion::hovered(("backup-card", ix), move |h, _, _| {
            let hover = if off { 0. } else { h.t };
            let card = div()
                .id(("backup-card", ix))
                .w_full()
                .flex()
                .items_center()
                .gap_3()
                .px(px(14.))
                .py_3()
                .rounded(theme::radius_xl())
                .border_1()
                .border_color(motion::mix(border, foreground.opacity(0.25), hover))
                .bg(fill.blend(accent.opacity(hover * 0.5)))
                .when(!off, |d| {
                    d.cursor_pointer().on_click(move |_, _, cx| {
                        let _ = this.update(cx, |this, cx| this.toggle(kind, cx));
                    })
                })
                .child(
                    div()
                        .size(px(36.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(theme::radius_lg())
                        .bg(tile_bg)
                        .when(!present, |d| d.opacity(0.5))
                        .child(icon(kind_icon(kind)).size(px(18.)).text_color(tile_ink)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(!present, |d| d.opacity(0.5))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .child(t(&format!("backup.kind_{kind}"))),
                        )
                        .child(
                            div()
                                .mt(px(2.))
                                .text_xs()
                                .line_height(relative_line())
                                .text_color(muted)
                                .child(t(&format!("backup.kind_{kind}_hint"))),
                        ),
                )
                .child(div().w(px(80.)).flex_none().text_right().child(side))
                .child(
                    div()
                        .size(px(16.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.))
                        .border_1()
                        .border_color(check_border)
                        .bg(check_bg)
                        .when(!present, |d| d.opacity(0.4))
                        .when(ticked > 0., |d| {
                            d.child(
                                icon("Tick02Icon").size(px(12.)).text_color(mark.opacity(ticked)),
                            )
                        }),
                );
            h.track(card).into_any_element()
        })
        .into_any_element()
    }

    /// Restore with no file yet: the file is the whole body, then this install's own backups.
    fn chooser(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let this = cx.entity().downgrade();
        let busy = self.busy;
        let (accent, border, foreground, muted_bg) =
            (theme.accent, theme.border, theme.foreground, theme.muted);
        let zone = motion::hovered("backup-choose", move |h, _, _| {
            let hover = if busy { 0. } else { h.t };
            let zone = div()
                .id("backup-choose")
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .px_6()
                .py_10()
                .rounded(theme::radius_xl())
                .border_1()
                .border_dashed()
                .border_color(motion::mix(border, foreground.opacity(0.3), hover))
                .bg(accent.opacity(hover * 0.5))
                .when(!busy, |d| {
                    d.cursor_pointer().on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| this.choose(window, cx));
                    })
                })
                .child(
                    div()
                        .size(px(48.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(theme::radius_2xl())
                        .bg(muted_bg)
                        .child(icon("FolderOpenIcon").size(px(24.)).text_color(muted)),
                )
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(t(if busy { "common.loading" } else { "backup.choose_file" })),
                )
                .child(
                    div()
                        .w_full()
                        .max_w(px(320.))
                        .text_center()
                        .text_xs()
                        .text_color(muted)
                        .child(t("backup.choose_file_hint"))
                        .child(div().child(t("backup.drop_hint"))),
                );
            h.track(zone).into_any_element()
        });
        let mut col = div().flex().flex_col().child(zone);
        if !self.kept.is_empty() {
            col = col.child(label(t("settings.data.auto_backup"), muted).mt_5());
            let rows = self.kept.iter().enumerate().map(|(i, k)| self.kept_row(i, k, cx));
            col = col.child(div().flex().flex_col().gap_1().children(rows));
        }
        col.into_any_element()
    }

    /// One of this install's automatic backups: its date, and a click reads it.
    fn kept_row(&self, i: usize, k: &Kept, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, accent) = (theme.muted_foreground, theme.accent);
        let busy = self.busy;
        let date = when(k.at, cx);
        let path = k.path.clone();
        let this = cx.entity().downgrade();
        motion::hovered(("backup-kept", i), move |h, _, _| {
            let row = div()
                .id(("backup-kept", i))
                .w_full()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .rounded(theme::radius_lg())
                .bg(accent.opacity(if busy { 0. } else { h.t }))
                .when(!busy, |d| {
                    d.cursor_pointer().on_click(move |_, window, cx| {
                        let path = path.clone();
                        let _ = this.update(cx, |this, cx| this.read(path, window, cx));
                    })
                })
                .child(icon("Clock01Icon").size(px(16.)).text_color(muted))
                .child(div().flex_1().min_w_0().truncate().text_sm().child(date))
                .child(icon("ArrowRight01Icon").size(px(16.)).text_color(muted));
            h.track(row).into_any_element()
        })
        .into_any_element()
    }

    /// Which file this is, before anything in it is trusted with this install.
    fn file_card(&self, m: &Manifest, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let name = self
            .path
            .as_deref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let made = tf(
            "backup.file_made",
            &[("version", &m.app_version), ("date", &when(m.exported_at, cx))],
        );
        div()
            .mb_5()
            .flex()
            .items_center()
            .gap_3()
            .rounded(theme::radius_xl())
            .bg(theme.muted.opacity(0.5))
            .px(px(14.))
            .py_3()
            .child(icon("File01Icon").size(px(20.)).text_color(muted))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().text_sm().font_weight(FontWeight::MEDIUM).child(name))
                    .child(div().text_xs().text_color(muted).child(made)),
            )
            .child(
                button("backup-change")
                    .ghost()
                    .px_3()
                    .flex_none()
                    .label(t("backup.change_file"))
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))),
            )
            .into_any_element()
    }
}

/// `text-xs leading-relaxed`.
fn relative_line() -> gpui::DefiniteLength {
    gpui::relative(1.625)
}

/// A group's small capitals (`LABEL`). GPUI has no letter spacing: the web's tracking is dropped.
fn label(text: String, muted: Hsla) -> gpui::Div {
    div()
        .mb_2()
        .px_1()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(muted)
        .child(text.to_uppercase())
}

impl Render for BackupDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let restoring = self.mode == Mode::Restore;
        let theme = cx.theme();
        let (muted, primary, danger, rule) =
            (theme.muted_foreground, theme.primary, theme.danger, theme.border);
        let mode_icon = if restoring { "DatabaseRestoreIcon" } else { "DatabaseExportIcon" };
        let head = div()
            .flex()
            .items_start()
            .gap_3()
            .pr_8()
            .child(
                div()
                    .size(px(40.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::radius_xl())
                    .bg(primary.opacity(0.1))
                    .child(icon(mode_icon).size(px(20.)).text_color(primary)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_family(theme::heading())
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(t(if restoring {
                                "backup.restore_title"
                            } else {
                                "backup.export_title"
                            })),
                    )
                    .child(div().text_xs().line_height(relative_line()).text_color(muted).child(
                        t(if restoring { "backup.restore_desc" } else { "backup.export_desc" }),
                    )),
            );

        let creds = self.picked.contains(&"credentials");
        // The file's sections fade in where the chooser was, and again for another file.
        let key = self.path.clone();
        let shown = motion::arrive(
            "backup-body",
            (self.manifest.is_some(), key),
            motion::normal(cx),
            &motion::enter(cx),
            window,
            cx,
        );
        let warned = motion::follow(
            "backup-warn",
            creds,
            motion::fast(cx),
            motion::enter(cx),
            false,
            window,
            cx,
        );
        let body: AnyElement = if restoring && self.manifest.is_none() {
            self.chooser(cx)
        } else {
            let mut col = div().flex().flex_col().opacity(shown);
            if let (true, Some(m)) = (restoring, &self.manifest) {
                col = col.child(self.file_card(m, cx));
            }
            // An export has nothing to say about Friends to someone without a profile.
            let friends = match &self.manifest {
                Some(m) => m.present.contains(&"friends"),
                None => nav::state(cx).friends.has_profile(),
            };
            let cards: Vec<AnyElement> = KINDS[..5]
                .iter()
                .enumerate()
                .filter(|(_, &k)| restoring || k != "friends" || friends)
                .map(|(i, &k)| self.card(i, k, window, cx))
                .collect();
            col = col
                .child(label(t("backup.group_data"), muted))
                .child(div().flex().flex_col().gap_2().children(cards))
                .child(label(t("backup.group_sign_in"), muted).mt_5())
                .child(self.card(5, "credentials", window, cx));
            if warned > 0. {
                let text = t(if restoring {
                    "backup.warn_credentials_restore"
                } else {
                    "backup.warn_credentials"
                });
                col = col.child(
                    div()
                        .mt_2()
                        .px_1()
                        .flex()
                        .gap_2()
                        .opacity(warned)
                        .text_xs()
                        .line_height(relative_line())
                        .text_color(danger)
                        .child(icon("Alert02Icon").size(px(16.)).mt(px(1.)).text_color(danger))
                        .child(div().flex_1().min_w_0().child(text)),
                );
            }
            if restoring {
                let note = |name: &'static str, key: &str| {
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(icon(name).size(px(16.)).mt(px(1.)).text_color(muted))
                        .child(div().flex_1().min_w_0().child(t(key)))
                };
                col = col.child(
                    div()
                        .mt_5()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .text_xs()
                        .line_height(relative_line())
                        .text_color(muted)
                        .child(note("DatabaseRestoreIcon", "backup.warn_replace"))
                        .child(note("Refresh01Icon", "backup.restart_note")),
                );
            }
            col.into_any_element()
        };

        let picked = self.manifest.as_ref().map(|m| {
            tf(
                "backup.picked",
                &[("n", &self.picked.len().to_string()), ("total", &m.present.len().to_string())],
            )
        });
        let off = self.busy || self.manifest.is_none() || self.picked.is_empty();
        let action = t(if restoring { "backup.restore_action" } else { "backup.export_action" });
        let foot = div()
            .flex()
            .items_center()
            .gap_2()
            .pt_4()
            .border_t_1()
            .border_color(rule)
            .child(div().flex_1().min_w_0().text_xs().text_color(muted).children(picked))
            .child(
                button("backup-cancel")
                    .outline()
                    .flex_none()
                    .h(px(36.))
                    .px_3()
                    .label(t("common.cancel"))
                    .disabled(self.busy)
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                button("backup-run")
                    .map(|b| if restoring && creds { b.danger() } else { b.primary() })
                    .flex_none()
                    .h(px(36.))
                    .px_3()
                    .icon(Icon::new(Hi(mode_icon)))
                    .label(if self.busy { t("common.loading") } else { action })
                    .disabled(off)
                    .when(off, |b| b.cursor_default())
                    .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
            );

        // The dialog's overlay hides the window's own drop: a backup dropped here opens it.
        let room = f32::from(super::page_size(window).height) * 0.85;
        div()
            .max_h(px(room))
            .flex()
            .flex_col()
            .gap_4()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                if this.mode == Mode::Restore && !this.busy {
                    if let Some(p) = paths.paths().iter().find(|p| is_backup(p)).cloned() {
                        this.read(p, window, cx);
                    }
                }
            }))
            .child(head)
            .child(div().id("backup-body").flex_1().min_h_0().overflow_y_scroll().child(body))
            .child(foot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `native_` setting the app writes is either a preference a backup carries or a cache
    /// it leaves behind (`backup::NATIVE_KEYS`, `NATIVE_INTERNAL_KEYS`): a new one named in
    /// neither would silently stay out of every backup. The engine's too: Shortcuts did.
    #[test]
    fn every_native_setting_is_sorted_for_backups() {
        let mut stack = vec![
            PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src")),
            PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../crates/core/src")),
        ];
        let mut unsorted = Vec::new();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                // Spelled in pieces, or this line would be one.
                let quoted = ["\"", "nat", "ive_"].concat();
                for (at, _) in text.match_indices(&quoted) {
                    let rest = &text[at + 1..];
                    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
                    let Some(end) = end.filter(|&e| rest[e..].starts_with('"')) else { continue };
                    let key = &rest[..end];
                    if !backup::NATIVE_KEYS.contains(&key)
                        && !backup::NATIVE_INTERNAL_KEYS.contains(&key)
                    {
                        unsorted.push(format!("{key} ({})", path.display()));
                    }
                }
            }
        }
        assert!(unsorted.is_empty(), "name these in crates/core backup.rs: {unsorted:?}");
    }

    #[test]
    fn a_backup_is_told_from_another_json_file_by_its_head() {
        let dir = std::env::temp_dir().join(format!("limusic-backup-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ours = dir.join("mine.json");
        let b = backup::Backup {
            format: backup::FORMAT.into(),
            version: backup::VERSION,
            ..Default::default()
        };
        backup::write_file(&ours, &b, true).unwrap();
        let spotify = dir.join("Playlist1.json");
        std::fs::write(&spotify, br#"{"playlists":[{"name":"limusic-backup"}]}"#).unwrap();
        let renamed = dir.join("mine.txt");
        std::fs::copy(&ours, &renamed).unwrap();
        assert!(is_backup(&ours));
        assert!(!is_backup(&spotify), "the format's name in a value is not a backup");
        assert!(!is_backup(&renamed), "only a .json file is looked into");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
