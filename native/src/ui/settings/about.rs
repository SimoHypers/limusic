//! Settings ▸ About: what Limusic is and which version this is, where to get help or chip in, the
//! diagnostics a bug report needs, and the bug form.

use gpui::{
    div, linear_color_stop, linear_gradient, prelude::*, px, App, ClipboardItem, Context,
    FontWeight, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::tooltip::Tooltip;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon};
use limusic_core::db::Db;
use limusic_core::diagnostics;

use super::super::tracks::Hi;
use super::super::widgets;
use super::super::{nav, toast, updates};
use super::rows::{self, Row, Section};
use super::{redraw, Settings};
use crate::i18n::{t, tf};
use crate::theme;

/// The sidebar's Discord button opens it too.
pub(in crate::ui) const DISCORD_URL: &str = "https://discord.gg/jWWydPV3FF";
const KOFI_URL: &str = "https://ko-fi.com/simohypers";

impl Settings {
    pub(super) fn about(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let version = crate::version();
        let theme = cx.theme();
        let (primary, muted, border) = (theme.primary, theme.muted_foreground, theme.border);
        let hero = div()
            .rounded(theme::radius_xl())
            .border_1()
            .border_color(border)
            .bg(linear_gradient(
                135.,
                linear_color_stop(primary.opacity(0.08), 0.),
                linear_color_stop(primary.opacity(0.), 1.),
            ))
            .px_4()
            .py_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .font_family(theme::heading())
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .child(crate::APP_NAME),
                    )
                    .child(
                        div()
                            .id("version")
                            .cursor_pointer()
                            .hover(|d| d.bg(primary.opacity(0.2)))
                            .tooltip(|window, cx| {
                                Tooltip::new(t("settings.about.copy")).build(window, cx)
                            })
                            .on_click(|_, _, cx| {
                                crate::ui::share::copy_text(&format!("v{}", crate::version()), cx)
                            })
                            .rounded(theme::radius_4xl())
                            .bg(primary.opacity(0.12))
                            .px_2()
                            .py(px(2.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(primary)
                            .child(format!("v{version}")),
                    ),
            )
            .child(
                div()
                    .mt(px(6.))
                    .max_w(px(560.))
                    .text_xs()
                    .line_height(px(19.5))
                    .text_color(muted)
                    .child(t("settings.about.description_native")),
            );
        let link = |id: &'static str, icon: &'static str, label: String, url: &'static str| {
            widgets::button(id)
                .secondary()
                .px_3()
                .icon(Icon::new(Hi(icon)))
                .label(label)
                .on_click(move |_, _, cx| cx.open_url(url))
        };
        let report = widgets::button("report-issue")
            .primary()
            .px_3()
            .label(t("settings.about.report_issue_button"))
            .on_click(move |_, _, cx| {
                let version = version.clone();
                off_main(
                    cx,
                    |db| Ok(diagnostics::redact(&header(db))),
                    move |system, cx| cx.open_url(&bug_form(&version, &system)),
                )
            });
        let copy = widgets::button("diagnostics-copy")
            .secondary()
            .px_3()
            .label(t("settings.about.copy"))
            .on_click(|_, _, cx| copy_diagnostics(cx));
        let save = widgets::button("diagnostics-save")
            .secondary()
            .px_3()
            .label(t("common.save"))
            .on_click(|_, _, cx| save_diagnostics(cx));
        vec![
            Section::bare(hero),
            Section::new(
                "settings.sections.support",
                vec![
                    Row::new("settings.about.discord")
                        .hint("settings.about.discord_hint")
                        .tall()
                        .control(link(
                            "about-discord",
                            "DiscordIcon",
                            t("settings.about.discord_button"),
                            DISCORD_URL,
                        )),
                    Row::new("settings.about.kofi")
                        .hint("settings.about.kofi_hint")
                        .tall()
                        .control(link(
                            "about-kofi",
                            "Coffee02Icon",
                            t("settings.about.kofi_button"),
                            KOFI_URL,
                        )),
                ],
            ),
            Section::new(
                "settings.sections.whats_new",
                vec![Row::new("settings.about.changelog")
                    .hint("settings.about.changelog_hint")
                    .control(
                        widgets::button("about-changelog")
                            .outline()
                            .px_3()
                            .label(t("settings.about.changelog_open"))
                            .on_click(|_, window, cx| {
                                super::super::changelog::open(None, window, cx)
                            }),
                    )],
            ),
            Section::new(
                "settings.sections.updates",
                vec![
                    self.update_row(cx),
                    Row::new("settings.general.update_banner")
                        .hint("settings.general.update_banner_hint")
                        .tall()
                        .control(self.flag("update_banner", true, cx, |_, on, cx| {
                            updates::banner_switched(on, cx)
                        })),
                    Row::new("settings.about.beta")
                        .hint("settings.about.beta_hint")
                        .tall()
                        .control(self.beta_switch(cx)),
                    back_row(cx),
                ],
            ),
            Section::new(
                "settings.sections.report",
                vec![
                    Row::new("settings.about.diagnostics")
                        .hint("settings.about.diagnostics_hint")
                        .tall()
                        .control(copy),
                    Row::new("settings.about.diagnostics_save")
                        .hint("settings.about.diagnostics_save_hint")
                        .control(save),
                    Row::new("settings.about.report_issue")
                        .hint("settings.about.report_issue_hint")
                        .control(report),
                ],
            ),
        ]
    }
}

impl Settings {
    /// Beta versions, under the Tauri app's own key: who had them on there has them on here (D195).
    fn beta_switch(&self, cx: &Context<Self>) -> gpui_component::switch::Switch {
        let (st, view) = (self.state.clone(), cx.entity().downgrade());
        rows::switch("update_channel", updates::beta(&st.db), move |on, _, cx| {
            st.db.set_setting("update_channel", if on { "beta" } else { "stable" });
            updates::beta_switched(on, cx);
            redraw(&view, cx);
        })
    }

    /// Check for updates: what the last check found, and its button.
    fn update_row(&self, cx: &Context<Self>) -> Row {
        let u = cx.global::<updates::Updates>();
        let row = Row::new("settings.about.check_updates");
        let Some(up) = &u.available else {
            let row = match (&u.failed, u.checked) {
                (Some(_), _) | (None, false) => row,
                (None, true) => row.hint("settings.about.up_to_date"),
            };
            let check = widgets::button("update-check")
                .outline()
                .px_3()
                .label(t(if u.checking {
                    "settings.about.checking_updates"
                } else {
                    "settings.about.check_updates"
                }))
                .disabled(u.checking)
                .on_click(|_, _, cx| updates::check_now(cx));
            let row = row.control(check);
            return match u.failed.clone() {
                Some(e) => row.below(div().text_xs().text_color(cx.theme().danger).child(e)),
                None => row,
            };
        };
        let found = tf("settings.about.update_available", &[("version", &up.version)]);
        let desc = if u.can_install {
            found
        } else {
            format!("{found} {}", t("settings.about.update_manual"))
        };
        row.desc(desc).control(updates::action("update-row", up, cx))
    }
}

/// Back to the classic app (D119): its button, the download's progress, the last failure.
fn back_row(cx: &Context<Settings>) -> Row {
    let u = cx.global::<updates::Updates>();
    let button = widgets::button("back-classic").outline().px_3();
    let button = match u.classic {
        Some(p) => button
            .label(tf("settings.about.downloading", &[("percent", &p.to_string())]))
            .disabled(true),
        None => button
            .label(t("settings.about.back_classic_button"))
            .on_click(|_, window, cx| updates::confirm_back(window, cx)),
    };
    let row = Row::new("settings.about.back_classic")
        .hint("settings.about.back_classic_hint")
        .tall()
        .control(button);
    match &u.classic_failed {
        Some(e) => row.below(
            div()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(tf("settings.about.back_classic_failed", &[("error", e)])),
        ),
        None => row,
    }
}

/// This app's diagnostics header, unredacted: which build and how it was installed, then the
/// lines both apps share (system, settings, env).
fn header(db: &Db) -> String {
    let kind = if cfg!(debug_assertions) {
        "dev build"
    } else if crate::update::can_install() {
        "installed, updates itself"
    } else if crate::update::installed().is_some() {
        "installed, cannot update itself"
    } else if crate::portable_dir().is_some() {
        "portable"
    } else {
        "test build"
    };
    format!(
        "{} {} ({} {}, {kind})\n{}{}",
        crate::APP_NAME,
        crate::version(),
        std::env::consts::OS,
        std::env::consts::ARCH,
        diagnostics::system(),
        diagnostics::settings(db),
    )
}

/// The whole report: the header, then the tail of this app's log (and of the previous run's).
fn report(db: &Db) -> String {
    diagnostics::report(&header(db), &crate::data_dir(), "limusic-native", crate::uptime())
}

/// Runs `work` off the main thread (the report reads the log and redacts up to 60,000 characters),
/// then `done` with what it made, or a toast with what failed.
fn off_main<R: Send + 'static>(
    cx: &mut App,
    work: impl FnOnce(&Db) -> Result<R, String> + Send + 'static,
    done: impl FnOnce(R, &mut App) + 'static,
) {
    let db = nav::state(cx).db.clone();
    let task = limusic_core::rt::spawn_blocking(move || work(&db));
    cx.spawn(async move |cx| {
        let made = task.await.unwrap_or_else(|e| Err(e.to_string()));
        let _ = cx.update(|cx| match made {
            Ok(r) => done(r, cx),
            Err(e) => toast::error(cx, e),
        });
    })
    .detach();
}

fn copy_diagnostics(cx: &mut App) {
    off_main(
        cx,
        |db| Ok(report(db)),
        |text, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            toast::success(cx, t("settings.about.diagnostics_copied_toast"));
        },
    );
}

fn save_diagnostics(cx: &mut App) {
    let name = format!("limusic-diagnostics-{}.txt", chrono::Local::now().format("%Y-%m-%d"));
    let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| ".".into());
    let target = cx.prompt_for_new_path(&dir, Some(&name));
    cx.spawn(async move |cx| {
        // The save prompt was closed: nothing to do.
        let Ok(Ok(Some(path))) = target.await else { return };
        let _ = cx.update(|cx| {
            off_main(
                cx,
                move |db| std::fs::write(&path, report(db)).map_err(|e| e.to_string()),
                |(), cx| toast::success(cx, t("settings.about.diagnostics_saved_toast")),
            )
        });
    })
    .detach();
}

/// GitHub's bug form with the version and `system` (the redacted header) filled in: its prefill
/// reaches `input` and `textarea` fields only, so "Which system?" stays the user's one click.
fn bug_form(version: &str, system: &str) -> String {
    let q = |s: &str| {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    format!(
        "https://github.com/SimoHypers/limusic/issues/new?template=bug_report.yml&version={}&system={}",
        q(version),
        q(system)
    )
}
