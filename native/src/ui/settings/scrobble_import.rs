//! Import in Settings ▸ Scrobbling: a Pano Scrobbler or Web Scrobbler export, picked or dropped,
//! read by core (`scrobble_import`) and shown as counts before anything is written.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    div, list, prelude::*, px, AnyElement, App, Context, Div, Entity, ExternalPaths, FontWeight,
    ListAlignment, ListState, PathPromptOptions, WeakEntity, Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::scroll::Scrollbar;
use gpui_component::{ActiveTheme as _, Icon, WindowExt as _};
use limusic_core::lastfm::ScrobbleConfig;
use limusic_core::scrobble_import::{read_file, Counts, Import, Refused, Why};

use super::super::tracks::Hi;
use super::super::{toast, widgets};
use super::{rows, Settings, Tab};
use crate::i18n::{t, tf};
use crate::theme;

fn refused(why: Refused) -> String {
    t(match why {
        Refused::Empty => "settings.scrobbling.import_empty",
        Refused::TooBig => "settings.scrobbling.import_too_big",
        Refused::Broken => "settings.scrobbling.import_broken",
        Refused::Unknown => "settings.scrobbling.import_unknown",
        Refused::Nothing => "settings.scrobbling.import_nothing",
    })
}

async fn read(path: PathBuf) -> Result<Import, Refused> {
    limusic_core::rt::spawn_blocking(move || read_file(&path)).await.unwrap_or(Err(Refused::Broken))
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// The window's drop: a scrobbler's export opens Settings ▸ Scrobbling on it. Only its contents
/// tell it from a Spotify export, also a `.json`, so it is read first; anything else goes to
/// `other`, as it was dropped.
pub(in crate::ui) fn dropped(
    paths: &ExternalPaths,
    window: &mut Window,
    cx: &mut App,
    other: fn(&ExternalPaths, &mut Window, &mut App),
) {
    let json = |p: &&PathBuf| {
        p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("json"))
    };
    let Some(path) = paths.paths().iter().find(json).cloned() else {
        return other(paths, window, cx);
    };
    let (paths, name) = (paths.clone(), file_name(&path));
    window
        .spawn(cx, async move |cx| {
            let got = read(path).await;
            let _ = cx.update(|window, cx| match got {
                Ok(import) => {
                    // A drop reaches the window only with no dialog over it.
                    if let Some(s) =
                        super::super::open_settings_on(Tab::Scrobbling, None, window, cx)
                    {
                        s.update(cx, |s, cx| s.confirm_import(import, name, window, cx));
                    }
                }
                Err(Refused::Nothing) => toast::error(cx, refused(Refused::Nothing)),
                Err(_) => other(&paths, window, cx),
            });
        })
        .detach();
}

impl Settings {
    pub(super) fn import_button(&self, cx: &mut Context<Self>) -> AnyElement {
        widgets::button("scrob-import")
            .secondary()
            .px_3()
            .icon(Icon::new(Hi("FileImportIcon")))
            .label(t("settings.scrobbling.import"))
            .tooltip(t("settings.scrobbling.import_hint"))
            .on_click(cx.listener(|this, _, window, cx| this.pick_import(window, cx)))
            .into_any_element()
    }

    fn pick_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("settings.scrobbling.import_pick").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| this.read_import(path, window, cx));
        })
        .detach();
    }

    /// Read a file and ask about what is in it, or say why not.
    pub(super) fn read_import(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = file_name(&path);
        cx.spawn_in(window, async move |this, cx| {
            let got = read(path).await;
            let _ = this.update_in(cx, |this, window, cx| match got {
                Ok(import) => this.confirm_import(import, name, window, cx),
                Err(why) => toast::error(cx, refused(why)),
            });
        })
        .detach();
    }

    /// The config being edited, typed. `None` rather than the defaults: they would be saved over it.
    fn typed_config(&self) -> Option<ScrobbleConfig> {
        serde_json::from_value(self.scrob.cfg.clone()).ok()
    }

    fn confirm_import(
        &mut self,
        import: Import,
        file: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut cfg) = self.typed_config() else { return };
        // The same merge that will write, on a copy: the counts cannot promise anything else.
        let counts = import.merge(&mut cfg, false);
        let left = grouped(&import);
        let settings = cx.entity().downgrade();
        let view = cx.new(|_| Preview {
            settings,
            list: ListState::new(left.len(), ListAlignment::Top, px(200.)),
            import: Arc::new(import),
            file,
            counts,
            left,
            replace: false,
        });
        window.open_dialog(cx, move |dialog, window, cx| {
            let room = f32::from(crate::ui::page_size(window).width) - 32.;
            let ok = view.clone();
            widgets::dialog(dialog, window, cx)
                .w(px(480_f32.min(room)))
                // Enter with nothing focused is the dialog's own OK, which only closes it.
                .on_ok(move |_, window, cx| {
                    Preview::apply(&ok, window, cx);
                    true
                })
                .child(view.clone())
        });
    }

    fn import(&mut self, i: &Import, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut cfg) = self.typed_config() else { return };
        let n = i.merge(&mut cfg, replace);
        let Ok(cfg) = serde_json::to_value(cfg) else { return };
        self.scrob_set(|c| *c = cfg, true, cx);
        self.scrob.rules.clear();
        self.scrob_opened(window, cx);
        let count = |n: usize| n.to_string();
        let (rules, edits) = (count(n.rules), count(n.edits));
        let mut said = Vec::new();
        if n.rules + n.edits > 0 {
            said.push(tf("settings.scrobbling.imported", &[("rules", &rules), ("edits", &edits)]));
        }
        if replace && n.differ > 0 {
            said.push(tf("settings.scrobbling.import_replaced", &[("count", &count(n.differ))]));
        }
        toast::success(cx, said.join(" "));
    }
}

/// A line of the list of what stays behind: a reason, or one entry under it.
enum Line {
    Why(Why, usize),
    What(String),
}

fn grouped(import: &Import) -> Vec<Line> {
    import
        .left
        .chunk_by(|a, b| a.why == b.why)
        .flat_map(|g| {
            std::iter::once(Line::Why(g[0].why, g.len()))
                .chain(g.iter().map(|l| Line::What(l.what.clone())))
        })
        .collect()
}

/// What a file would bring, and the yes.
struct Preview {
    settings: WeakEntity<Settings>,
    import: Arc<Import>,
    file: String,
    counts: Counts,
    left: Vec<Line>,
    list: ListState,
    /// The file's edits over the listener's own, for the songs both have one for.
    replace: bool,
}

impl Preview {
    fn adds(&self) -> bool {
        let n = &self.counts;
        n.rules + n.edits > 0 || (self.replace && n.differ > 0)
    }

    fn apply(this: &Entity<Self>, window: &mut Window, cx: &mut App) {
        let v = this.read(cx);
        if !v.adds() {
            return;
        }
        let (import, replace) = (v.import.clone(), v.replace);
        let _ = v.settings.clone().update(cx, |s, cx| s.import(&import, replace, window, cx));
    }

    fn count(&self, key: &str, n: usize, cx: &App) -> Div {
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
    }

    fn line(&self, ix: usize, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        match &self.left[ix] {
            Line::Why(why, n) => div()
                .w_full()
                .flex()
                .gap_3()
                .px_4()
                .pt(px(if ix == 0 { 10. } else { 12. }))
                .pb(px(2.))
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(t(&format!("settings.scrobbling.import_why_{}", why.id()))),
                )
                .child(div().flex_none().text_color(muted).child(n.to_string()))
                .into_any_element(),
            Line::What(what) => div()
                .w_full()
                .px_4()
                .py(px(2.))
                .when(ix + 1 == self.left.len(), |d| d.pb(px(10.)))
                .child(div().truncate().text_xs().text_color(muted).child(what.clone()))
                .into_any_element(),
        }
    }
}

impl Render for Preview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.counts;
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let app = self.import.source.name();
        let head = div()
            .flex()
            .flex_col()
            .gap_1()
            // Clear of the dialog's close button.
            .pr_8()
            .child(
                div()
                    .font_family(theme::heading())
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tf("settings.scrobbling.import_title", &[("app", app)])),
            )
            .child(div().truncate().text_xs().text_color(muted).child(self.file.clone()));

        let mut counts = vec![
            self.count("settings.scrobbling.import_new_rules", n.rules, cx).into_any_element(),
            self.count("settings.scrobbling.import_new_edits", n.edits, cx).into_any_element(),
        ];
        if n.known > 0 {
            counts.push(
                self.count("settings.scrobbling.import_known", n.known, cx).into_any_element(),
            );
        }
        if n.differ > 0 {
            let view = cx.entity().downgrade();
            let switch = rows::switch("scrob-import-replace", self.replace, move |on, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.replace = on;
                    cx.notify();
                });
            });
            let text = div()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().child(t("settings.scrobbling.import_replace")))
                .child(
                    div()
                        .mt_1()
                        .text_xs()
                        .line_height(px(18.))
                        .text_color(muted)
                        .child(t("settings.scrobbling.import_replace_hint")),
                );
            counts.push(
                self.count("settings.scrobbling.import_differ", n.differ, cx).into_any_element(),
            );
            counts.push(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py(px(10.))
                    .child(text)
                    .child(div().flex_none().child(switch))
                    .into_any_element(),
            );
        }
        if !self.left.is_empty() {
            let total = self.import.left.len();
            counts
                .push(self.count("settings.scrobbling.import_left", total, cx).into_any_element());
            let rows = cx.entity();
            // What a reason and a name are tall; one that wraps scrolls. Cut inside a line, so a
            // longer list shows that it goes on.
            let tall: f32 = self
                .left
                .iter()
                .take(12)
                .map(|l| if matches!(l, Line::Why(..)) { 32. } else { 20. })
                .sum::<f32>()
                + 10.;
            counts.push(
                div()
                    .relative()
                    .h(px(tall.min(182.)))
                    .child(
                        list(self.list.clone(), move |ix, _, cx| rows.read(cx).line(ix, cx))
                            .size_full(),
                    )
                    .child(Scrollbar::vertical(&self.list))
                    .into_any_element(),
            );
        }

        let adds = self.adds();
        let note = t(if n.rules + n.edits + n.differ > 0 {
            "settings.scrobbling.import_desc"
        } else if n.known > 0 {
            "settings.scrobbling.import_all_known"
        } else {
            "settings.scrobbling.import_none_fit"
        });
        let foot = if n.rules + n.edits + n.differ > 0 {
            let view = cx.entity();
            widgets::dialog_footer(t("settings.scrobbling.import"), !adds, move |_, window, cx| {
                Preview::apply(&view, window, cx);
                window.close_dialog(cx);
            })
        } else {
            div().flex().justify_end().child(
                widgets::button("scrob-import-close")
                    .outline()
                    .label(t("common.close"))
                    .h(px(36.))
                    .px_3()
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
        };
        let room = f32::from(crate::ui::page_size(window).height) * 0.85;
        div()
            .max_h(px(room))
            .flex()
            .flex_col()
            .gap_4()
            .child(head)
            .child(
                div()
                    .id("scrob-import-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(rows::card(counts, cx)),
            )
            .child(div().text_xs().line_height(px(18.)).text_color(muted).child(note))
            .child(foot)
    }
}
