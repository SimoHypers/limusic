//! Import the plays of a Google Takeout on the stats page (#867): how to get the file, then what is
//! in it as counts, before anything is written. The reading is core's (`limusic_core::takeout`).

use std::path::PathBuf;
use std::sync::Arc;

use chrono::{DateTime, Local};
use gpui::{
    div, prelude::*, px, AnyElement, App, Context, Div, ExternalPaths, FontWeight,
    PathPromptOptions, WeakEntity, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, WindowExt as _};
use limusic_core::takeout::{self, Import, Refused};

use super::nav::{self, fetch};
use super::settings::rows;
use super::stats::{Dates, StatsPage};
use super::tracks::Hi;
use super::widgets::{self, button, icon};
use crate::i18n::{t, tf};
use crate::theme;

/// Google's own page for it, with YouTube already ticked.
const TAKEOUT: &str = "https://takeout.google.com/takeout/custom/youtube";

struct Dialog {
    page: WeakEntity<StatsPage>,
    /// Plays an earlier import brought, which can be taken out again.
    before: i64,
    reading: bool,
    found: Option<Arc<Import>>,
    error: Option<String>,
}

pub(super) fn open(page: WeakEntity<StatsPage>, before: i64, window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| Dialog { page, before, reading: false, found: None, error: None });
    window.open_dialog(cx, move |dialog, window, cx| {
        let room = f32::from(super::page_size(window).width) - 32.;
        let ok = view.clone();
        widgets::dialog(dialog, window, cx)
            .w(px(480_f32.min(room)))
            // Enter with nothing focused is the dialog's own OK, which only closes it.
            .on_ok(move |_, window, cx| {
                ok.update(cx, |this, cx| this.import(window, cx));
                false
            })
            .child(view.clone())
    });
}

fn refused(why: Refused) -> String {
    t(match why {
        Refused::Broken => "stats.import.broken",
        Refused::Html => "stats.import.html",
        Refused::Unknown => "stats.import.unknown",
        Refused::NoMusic => "stats.import.no_music",
    })
}

impl Dialog {
    fn pick(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("import.choose_file").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update(cx, |this, cx| this.read(paths.into_iter().next(), cx));
        })
        .detach();
    }

    fn read(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(path) = path.filter(|_| !self.reading) else { return };
        self.reading = true;
        self.error = None;
        cx.notify();
        let st = nav::state(cx);
        let job = async move {
            limusic_core::rt::spawn_blocking(move || takeout::read(&path, &st.db))
                .await
                .unwrap_or(Err(Refused::Broken))
        };
        fetch(cx, job, |this, got, cx| {
            this.reading = false;
            match got {
                Ok(found) => this.found = Some(Arc::new(found)),
                Err(why) => this.error = Some(refused(why)),
            }
            cx.notify();
        });
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.found.clone().filter(|f| !f.plays.is_empty()) else { return };
        window.close_dialog(cx);
        let _ = self.page.update(cx, |p, cx| p.import(found, cx));
    }

    fn guide(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let step = |n: usize, key: &str| {
            div()
                .flex()
                .gap_3()
                .px_4()
                .py(px(10.))
                .text_sm()
                .child(
                    div()
                        .flex_none()
                        .w(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(muted)
                        .child(n.to_string()),
                )
                .child(div().flex_1().min_w_0().child(t(key)))
                .into_any_element()
        };
        let steps = vec![
            step(1, "stats.import.step_pick"),
            step(2, "stats.import.step_json"),
            step(3, "stats.import.step_zip"),
        ];
        let before = (self.before > 0).then(|| {
            let count = self.before.to_string();
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(muted)
                        .child(tf("stats.import.before", &[("count", &count)])),
                )
                .child(
                    button("takeout-remove")
                        .custom(widgets::danger(cx))
                        .flex_none()
                        .icon(Icon::new(Hi("Delete02Icon")))
                        .label(t("stats.import.remove"))
                        .px_3()
                        .on_click(cx.listener(|this, _, window, cx| {
                            window.close_dialog(cx);
                            let _ = this.page.update(cx, |p, cx| p.forget_import(cx));
                        })),
                )
        });
        let reading = self.reading;
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(rows::card(steps, cx))
            .child(note(t("stats.import.note"), cx))
            .children(before)
            .children(self.error.clone().map(|why| {
                div()
                    .flex()
                    .gap_2()
                    .text_sm()
                    .text_color(danger)
                    .child(icon("Alert02Icon").size_4().mt(px(2.)).flex_none().text_color(danger))
                    .child(div().flex_1().min_w_0().child(why))
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("takeout-open")
                            .outline()
                            .h(px(36.))
                            .px_3()
                            .label(t("stats.import.open"))
                            .on_click(|_, _, cx| cx.open_url(TAKEOUT)),
                    )
                    .child(
                        button("takeout-file")
                            .primary()
                            .h(px(36.))
                            .px_3()
                            .label(t(match reading {
                                true => "import.reading",
                                false => "import.choose_file",
                            }))
                            .disabled(reading)
                            .when(reading, |b| b.cursor_default())
                            .on_click(cx.listener(|this, _, _, cx| this.pick(cx))),
                    ),
            )
    }

    fn preview(&self, found: &Import, cx: &mut Context<Self>) -> Div {
        let count = |key: &str, n: usize| {
            let theme = cx.theme();
            let ink = if n == 0 { theme.muted_foreground } else { theme.foreground };
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_4()
                .py(px(10.))
                .text_sm()
                .text_color(ink)
                .child(div().flex_1().min_w_0().child(t(key)))
                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(n.to_string()))
                .into_any_element()
        };
        let mut lines: Vec<AnyElement> = vec![
            count("stats.import.plays", found.plays.len()),
            count("stats.import.songs", found.songs()),
        ];
        for (key, n) in [
            ("stats.import.known", found.known),
            ("stats.import.skipped", found.skipped),
            ("stats.import.gone", found.gone),
        ] {
            if n > 0 {
                lines.push(count(key, n));
            }
        }
        let dates =
            Dates::new(crate::i18n::current(nav::state(cx).db.get_setting("locale").as_deref()));
        let day = |at: i64| {
            let at = DateTime::from_timestamp(at, 0).unwrap_or_default();
            dates.medium(at.with_timezone(&Local).date_naive())
        };
        let span = match (found.plays.first(), found.plays.last()) {
            (Some(a), Some(b)) => {
                tf("stats.import.span", &[("from", &day(a.1)), ("to", &day(b.1))])
            }
            _ => t("stats.import.nothing_new"),
        };
        let foot = if found.plays.is_empty() {
            div().flex().justify_end().child(
                button("takeout-close")
                    .outline()
                    .label(t("common.close"))
                    .h(px(36.))
                    .px_3()
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
        } else {
            let view = cx.entity();
            widgets::dialog_footer(t("stats.import.confirm"), false, move |_, window, cx| {
                view.update(cx, |this, cx| this.import(window, cx));
            })
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(note(span, cx))
            .child(rows::card(lines, cx))
            .when(!found.plays.is_empty(), |d| d.child(note(t("stats.import.estimate"), cx)))
            .child(foot)
    }
}

fn note(text: String, cx: &App) -> Div {
    div().text_xs().line_height(px(18.)).text_color(cx.theme().muted_foreground).child(text)
}

impl Render for Dialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.found.clone() {
            Some(found) => self.preview(&found, cx),
            None => self.guide(cx),
        };
        div()
            .id("takeout")
            .flex()
            .flex_col()
            .gap_4()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                if this.found.is_none() {
                    this.read(paths.paths().first().cloned(), cx);
                }
            }))
            .child(
                div()
                    // Clear of the dialog's close button.
                    .pr_8()
                    .font_family(theme::heading())
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("stats.import.title")),
            )
            .child(body)
    }
}
