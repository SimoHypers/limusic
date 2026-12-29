//! What's new (`Changelog.svelte`): every native release's notes, newest first, in a dialog. The
//! text is the GitHub release description (`update::release_notes`), so the changelog has one
//! source. The web shows it only in Settings ▸ About; here the same dialog also opens from the
//! bell's "Updated" notice and the update banner, and once by itself on the first launch after an
//! update, unfolded at the version that just arrived.
//!
//! The markdown goes through the kit's `TextView`, after `prepare` takes out what it should not
//! draw: pictures (they would load around the cover cache, D51), and the raw HTML GitHub's editor
//! leaves; @mentions become links to the profile, as the web's do.

use std::collections::HashSet;

use gpui::{div, prelude::*, px, App, Context, FontWeight, Radians, Transformation, Window};
use gpui_component::skeleton::Skeleton;
use gpui_component::text::TextView;
use gpui_component::{ActiveTheme as _, WindowExt as _};

use super::{motion, nav, stats::Dates, widgets};
use crate::i18n::{t, tf};
use crate::theme;
use crate::update::{self, Notes};

pub(super) struct Changelog {
    notes: Option<Result<Vec<Notes>, String>>,
    /// The versions unfolded.
    open: HashSet<String>,
    /// Unfolded once the notes land: the version asked for, or the newest.
    focus: Option<String>,
}

/// The dialog over whatever is open. `focus` unfolds that version; `None`, the newest.
pub(super) fn open(focus: Option<String>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let mut c = Changelog { notes: None, open: HashSet::new(), focus };
        c.load(cx);
        c
    });
    window.open_dialog(cx, move |dialog, window, cx| {
        let room = f32::from(super::page_size(window).width) - 32.;
        widgets::dialog(dialog, window, cx)
            .w(px(576_f32.min(room)))
            .title(t("settings.sections.whats_new"))
            .child(view.clone())
    });
}

/// The dialog over the main window, from a place that has none at hand (a bell notice). Deferred:
/// the click that asks is still inside the window's own update.
pub(super) fn show(focus: Option<String>, cx: &mut App) {
    cx.defer(move |cx| {
        let Some(w) = cx.try_global::<super::Main>().and_then(|m| m.window) else { return };
        let _ = gpui::AnyWindowHandle::from(w).update(cx, |_, window, cx| open(focus, window, cx));
    });
}

/// The first launch after an update: the notes of the version that arrived, once they are read.
/// Nothing when they cannot be (offline, a dev build ahead of the channel): the bell still says so.
pub(super) fn after_update(version: String, cx: &mut App) {
    cx.spawn(async move |cx| {
        let Ok(Ok(notes)) =
            limusic_core::rt::spawn(update::release_notes(Some(version.clone()))).await
        else {
            return;
        };
        if notes.iter().any(|n| n.version == version) {
            cx.update(|cx| show(Some(version), cx));
        }
    })
    .detach();
}

impl Changelog {
    fn load(&mut self, cx: &mut Context<Self>) {
        self.notes = None;
        let focus = self.focus.clone();
        cx.spawn(async move |this, cx| {
            let got = limusic_core::rt::spawn(update::release_notes(focus))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            let _ = this.update(cx, |this, cx| {
                if let Ok(notes) = &got {
                    let first = notes.first().map(|n| n.version.clone());
                    if let Some(v) = this.focus.take().or(first) {
                        this.open.insert(v);
                    }
                }
                this.notes = Some(got);
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle(&mut self, version: &str, cx: &mut Context<Self>) {
        if !self.open.remove(version) {
            self.open.insert(version.to_owned());
        }
        cx.notify();
    }

    /// One release: its header, which folds it, and its notes while unfolded.
    fn release(
        &self,
        ix: usize,
        n: &Notes,
        dates: &Dates,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let unfolded = self.open.contains(&n.version);
        let turn = motion::follow(
            ("changelog-turn", ix),
            unfolded,
            motion::normal(cx),
            motion::moving(cx),
            true,
            window,
            cx,
        );
        let date = chrono::NaiveDate::parse_from_str(&n.date, "%Y-%m-%d")
            .map(|d| dates.medium(d))
            .unwrap_or_default();
        let installed = n.version == env!("CARGO_PKG_VERSION");
        let (version, view) = (n.version.clone(), cx.entity().downgrade());
        let title = tf("changelog.version", &[("version", &n.version)]);
        let head = motion::hovered(("changelog-head", ix), move |h, _, cx| {
            let theme = cx.theme();
            let (primary, muted) = (theme.primary, theme.muted_foreground);
            let el = div()
                .id(("changelog-head", ix))
                .flex()
                .items_center()
                .gap_2()
                .py_2()
                .px_2()
                .rounded(theme::radius_md())
                .bg(theme.accent.opacity(h.t))
                .cursor_pointer()
                .text_sm()
                .child(
                    widgets::icon("ArrowRight01Icon")
                        .size_4()
                        .flex_none()
                        .text_color(muted)
                        .with_transformation(Transformation::rotate(Radians(
                            std::f32::consts::FRAC_PI_2 * turn,
                        ))),
                )
                .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(title))
                .when(installed, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .py_0p5()
                            .rounded(theme::radius_sm())
                            .bg(primary.opacity(0.15))
                            .text_xs()
                            .text_color(primary)
                            .child(t("changelog.installed")),
                    )
                })
                .child(div().ml_auto().flex_none().text_xs().text_color(muted).child(date))
                .on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| this.toggle(&version, cx));
                });
            h.track(el).into_any_element()
        });
        // The notes fade in as they unfold; folding takes them away at once.
        let shown = motion::follow(
            ("changelog-shown", ix),
            unfolded,
            motion::normal(cx),
            motion::enter(cx),
            false,
            window,
            cx,
        );
        let border = cx.theme().border;
        div().flex().flex_col().border_b_1().border_color(border).child(head).when(unfolded, |d| {
            d.child(div().opacity(shown).px_2().pb_3().text_sm().child(
                TextView::markdown(("changelog-notes", ix), prepare(&n.body)).selectable(true),
            ))
        })
    }
}

impl Render for Changelog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = f32::from(super::page_size(window).height) * 0.7;
        let muted = cx.theme().muted_foreground;
        let body = match &self.notes {
            None => loading().into_any_element(),
            Some(Err(e)) => {
                let view = cx.entity().downgrade();
                let msg = tf("changelog.load_failed", &[("error", e)]);
                widgets::error_state("changelog-error", &msg, cx, move |_, cx| {
                    let _ = view.update(cx, |this, cx| this.load(cx));
                })
                .into_any_element()
            }
            Some(Ok(notes)) if notes.is_empty() => div()
                .py_2()
                .text_sm()
                .text_color(muted)
                .child(t("changelog.no_releases"))
                .into_any_element(),
            Some(Ok(notes)) => {
                let lang = nav::state(cx).db.get_setting("locale");
                let dates = Dates::new(crate::i18n::current(lang.as_deref()));
                let notes = notes.clone();
                let rows: Vec<_> = notes
                    .iter()
                    .enumerate()
                    .map(|(ix, n)| self.release(ix, n, &dates, window, cx).into_any_element())
                    .collect();
                div().flex().flex_col().children(rows).into_any_element()
            }
        };
        div().id("changelog-body").max_h(px(room)).overflow_y_scroll().child(body)
    }
}

/// Two releases' worth of lines while the list is read (D15: never a spinner).
fn loading() -> impl IntoElement {
    let line = |w: f32| Skeleton::new().h_3().w(gpui::relative(w)).rounded(theme::radius_md());
    div().flex().flex_col().gap_3().py_2().children((0..2).map(move |_| {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(Skeleton::new().h(px(14.)).w(px(140.)).rounded(theme::radius_md()))
            .child(line(0.9))
            .child(line(0.75))
            .child(line(0.6))
    }))
}

/// The release text as the dialog draws it: no pictures and no raw HTML (GitHub's editor writes
/// `<img>` and `<p align="center">`), every @mention outside code a link to the profile.
fn prepare(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut fenced = false;
    for line in body.replace('\r', "").lines() {
        let fence = line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~");
        if fence {
            fenced = !fenced;
        }
        if fenced || fence {
            out.push_str(line);
        } else {
            // Between backticks is code: every other piece stays as written.
            for (i, piece) in line.split('`').enumerate() {
                if i > 0 {
                    out.push('`');
                }
                if i % 2 == 0 {
                    out.push_str(&mentions(&strip_tags(&strip_images(piece))));
                } else {
                    out.push_str(piece);
                }
            }
        }
        out.push('\n');
    }
    out
}

/// `![alt](src)` out.
fn strip_images(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find("![") {
        let close =
            rest[at..].find("](").and_then(|b| rest[at + b..].find(')').map(|e| at + b + e));
        let Some(end) = close else { break };
        out.push_str(&rest[..at]);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// `<tag ...>` and `</tag>` out, `<img>` with them. A `<` not opening a tag stays: `<3`, and an
/// autolink (`<https://..>`, `<a@b.c>`), whose name runs into a `:` or `@`.
fn strip_tags(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find('<') {
        let after = &rest[at + 1..];
        let name = after.trim_start_matches('/');
        let len = name.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(name.len());
        let tag = name.starts_with(|c: char| c.is_ascii_alphabetic())
            && name[len..].starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/');
        match after.find('>') {
            Some(end) if tag => {
                out.push_str(&rest[..at]);
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str(&rest[..=at]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `@name` to `[@name](https://github.com/name)`, not inside a word (an email).
fn mentions(line: &str) -> String {
    let mut out = String::new();
    let mut prev = ' ';
    let mut chars = line.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '@' && !prev.is_alphanumeric() && prev != '[' {
            let name: String = line[i + 1..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect();
            if !name.is_empty() {
                out.push_str(&format!("[@{name}](https://github.com/{name})"));
                for _ in 0..name.chars().count() {
                    chars.next();
                }
                prev = 'a';
                continue;
            }
        }
        out.push(c);
        prev = c;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::prepare;

    #[test]
    fn prepare_keeps_text_and_drops_pictures_and_html() {
        let body = "<p align=\"center\"><img src=\"https://x/y.png\" width=\"300\"></p>\r\n\
                    **New**\r\n\
                    - Zoom ![shot](https://x/z.png) works\r\n\
                    Thanks to @ifritov-dev for five, mail me@host.com <3\r\n\
                    Run `xattr @not-a-mention <path>` or ``a ` @b``, see <https://x/g> <a@b.cc>\r\n\
                    ```\r\n<keep> @raw\r\n```";
        assert_eq!(
            prepare(body),
            "\n**New**\n- Zoom  works\n\
             Thanks to [@ifritov-dev](https://github.com/ifritov-dev) for five, mail me@host.com <3\n\
             Run `xattr @not-a-mention <path>` or ``a ` @b``, see <https://x/g> <a@b.cc>\n```\n<keep> @raw\n```\n"
        );
    }
}
