//! Settings ▸ About: what Limusic is and which version this is, where to get help or chip in, and
//! the bug form.

use gpui::{div, linear_color_stop, linear_gradient, prelude::*, px, Context, FontWeight, Window};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon};

use super::super::tracks::Hi;
use super::super::updates;
use super::super::widgets;
use super::rows::{Row, Section};
use super::Settings;
use crate::i18n::{t, tf};
use crate::theme;

/// The sidebar's Discord button opens it too.
pub(in crate::ui) const DISCORD_URL: &str = "https://discord.gg/jWWydPV3FF";
const KOFI_URL: &str = "https://ko-fi.com/simohypers";

// shortcut: no Copy or Save diagnostics rows yet: the report (`src-tauri/src/diagnostics.rs`) and
// its redaction live in the Tauri app. Move them into core, then add the rows.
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
            .on_click(move |_, _, cx| cx.open_url(&bug_form(&version)));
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
            // One channel, the native previews (D86): no beta row.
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
                    back_row(cx),
                ],
            ),
            Section::new(
                "settings.sections.report",
                vec![Row::new("settings.about.report_issue")
                    .hint("settings.about.report_issue_hint")
                    .control(report)],
            ),
        ]
    }
}

impl Settings {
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

/// GitHub's bug form with the version and system filled in: its prefill reaches `input` and
/// `textarea` fields only, so "Which system?" stays the user's one click.
fn bug_form(version: &str) -> String {
    let system = format!("{} {} (native GPUI build)", std::env::consts::OS, std::env::consts::ARCH);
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
        q(&system)
    )
}
