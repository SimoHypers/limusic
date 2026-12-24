//! The headphone picker: a search over the bundled corrections, the pair that is plugged in offered
//! first, and a file of one's own for any other.

use std::ops::Range;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, Div, ElementId, Entity, FontWeight,
    PathPromptOptions, ScrollStrategy, Stateful, Subscription, UniformListScrollHandle, WeakEntity,
    Window,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_component::{ActiveTheme as _, Icon};
use limusic_core::equalizer::{parse_filters, Catalogue, Headphones};
use limusic_core::rt;

use super::super::tracks::Hi;
use super::super::widgets::{self, button, ghost, icon};
use super::super::{motion, nav, toast};
use super::Board;
use crate::i18n::{t, tf};
use crate::theme;

pub const PANEL_W: f32 = 340.;
const ROW: f32 = 34.;
const LIST_H: f32 = 238.;
/// Where the corrections come from, credited under the list.
const AUTOEQ: &str = "https://github.com/jaakkopasanen/AutoEq";
/// More than any filter file holds: anything bigger is not one.
const MOST_BYTES: u64 = 256 * 1024;

pub struct Picker {
    board: WeakEntity<Board>,
    input: Entity<InputState>,
    /// Unpacked while the picker is open, and gone with it.
    all: Option<Catalogue>,
    /// The rows of `all` listed: the pair plugged in first while nothing is typed.
    rows: Vec<usize>,
    /// How many of them are plugged in now.
    worn: Vec<usize>,
    /// The row the arrow keys are on.
    at: usize,
    list: UniformListScrollHandle,
    _sub: Subscription,
}

impl Picker {
    pub fn new(board: WeakEntity<Board>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("dialogs.equalizer.headphones_search"))
        });
        let sub = cx.subscribe(&input, |this, _, ev: &InputEvent, cx| match ev {
            InputEvent::Change => this.search(cx),
            InputEvent::PressEnter { .. } => this.pick(this.at, cx),
            _ => {}
        });
        cx.defer_in(window, |this, window, cx| {
            this.input.update(cx, |i, cx| i.focus(window, cx));
        });
        let st = nav::state(cx);
        let job = rt::spawn_blocking(move || {
            let all = Catalogue::new();
            let outputs: Vec<String> =
                st.player.audio_devices().into_iter().map(|d| d.description).collect();
            let worn = all.worn(&outputs);
            (all, worn)
        });
        cx.spawn(async move |this, cx| {
            let Ok((all, worn)) = job.await else { return };
            let _ = this.update(cx, |this, cx| {
                (this.all, this.worn) = (Some(all), worn);
                this.search(cx);
            });
        })
        .detach();
        Picker {
            board,
            input,
            all: None,
            rows: Vec::new(),
            worn: Vec::new(),
            at: 0,
            list: UniformListScrollHandle::new(),
            _sub: sub,
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let Some(all) = &self.all else { return };
        let query = self.input.read(cx).value();
        let found = all.search(&query);
        self.rows = match query.trim().is_empty() {
            true => {
                let rest = found.into_iter().filter(|r| !self.worn.contains(r));
                self.worn.iter().copied().chain(rest).collect()
            }
            false => found,
        };
        self.at = 0;
        self.list.scroll_to_item_strict(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.at = self.at.saturating_add_signed(by).min(self.rows.len().saturating_sub(1));
        self.list.scroll_to_item(self.at, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn pick(&mut self, at: usize, cx: &mut Context<Self>) {
        let pair = self.rows.get(at).and_then(|r| self.all.as_ref()?.get(*r));
        if let Some(pair) = pair {
            let _ = self.board.update(cx, |b, cx| b.wear(Some(pair), cx));
        }
    }

    /// A correction from a file, for a pair that is not listed or one the listener measured.
    fn import(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("dialogs.equalizer.import").into()),
        });
        let board = self.board.clone();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let read = rt::spawn_blocking(move || {
                let small = std::fs::metadata(&path).ok()?.len() <= MOST_BYTES;
                let text = small.then(|| std::fs::read(&path).ok()).flatten()?;
                let bands = parse_filters(&String::from_utf8_lossy(&text))?;
                Some(Headphones { name: name_of(&path.file_stem()?.to_string_lossy()), bands })
            });
            let pair = read.await.ok().flatten();
            let _ = board.update(cx, |b, cx| match pair {
                Some(pair) => b.wear(Some(pair), cx),
                None => toast::error(cx, t("dialogs.equalizer.import_bad")),
            });
        })
        .detach();
    }

    fn row(&self, at: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let row = self.rows[at];
        let name = self.all.as_ref().map(|a| a.name(row).to_owned()).unwrap_or_default();
        let plugged = self.worn.contains(&row);
        let theme = cx.theme();
        let (fg, muted, primary) = (theme.foreground, theme.muted_foreground, theme.primary);
        div()
            .id(ElementId::NamedInteger("eq-pair".into(), row as u64))
            .w_full()
            .h(px(ROW))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(theme::radius_md())
            .cursor_pointer()
            .text_sm()
            .text_color(fg)
            .when(at == self.at, |d| d.bg(theme.accent))
            .hover(|d| d.bg(theme.accent))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(at, cx)))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .when(plugged, |d| {
                d.child(icon("HeadphonesIcon").size(px(14.)).flex_none().text_color(primary)).child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(muted)
                        .child(t("dialogs.equalizer.connected")),
                )
            })
    }

    /// The pair being corrected, and the way out of it.
    fn wearing(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let name = self.board.upgrade()?.read(cx).eq.headphones.as_ref()?.name.clone();
        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .pl(px(10.))
                .pr_1()
                .py_1()
                .rounded(theme::radius_lg())
                .bg(primary.opacity(0.08))
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(icon("Tick02Icon").size_4().flex_none().text_color(primary))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(
                    widgets::icon_button(
                        "eq-pair-off",
                        "Cancel01Icon",
                        14.,
                        t("dialogs.equalizer.headphones_remove"),
                        muted,
                        cx,
                        cx.listener(|this, _, _, cx| {
                            let _ = this.board.update(cx, |b, cx| b.wear(None, cx));
                        }),
                    )
                    .flex_none()
                    .size(px(26.)),
                )
                .into_any_element(),
        )
    }
}

/// The headphones a filter file is for: its name without what every one of them is called.
fn name_of(stem: &str) -> String {
    let name = stem.trim();
    let bare = ["ParametricEQ", "ParametricEq", "Parametric EQ", "Filters", "EQ"]
        .iter()
        .find_map(|end| name.strip_suffix(end))
        .map(|n| n.trim_end_matches([' ', '-', '_', '(']))
        .filter(|n| !n.is_empty());
    bare.unwrap_or(name).chars().take(80).collect()
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wearing = self.wearing(cx);
        let count = self.all.as_ref().map_or(0, Catalogue::len);
        let shown =
            motion::arrive("eq-pairs", count > 0, motion::fast(cx), &motion::enter(cx), window, cx);
        let theme = cx.theme();
        let (muted, border, primary) = (theme.muted_foreground, theme.border, theme.primary);
        let list = if self.all.is_some() && self.rows.is_empty() {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .px_4()
                .text_sm()
                .text_center()
                .text_color(muted)
                .child(div().w_full().child(t("dialogs.equalizer.headphones_none")))
                .into_any_element()
        } else {
            uniform_list(
                "eq-pairs-list",
                self.rows.len(),
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range.map(|i| this.row(i, cx)).collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.list)
            .size_full()
            .into_any_element()
        };
        div()
            .w_full()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(1, cx)))
            .child(div().text_xs().text_color(muted).child(t("dialogs.equalizer.headphones_hint")))
            .children(wearing)
            .child(Input::new(&self.input).rounded(theme::radius_4xl()))
            .child(div().h(px(LIST_H)).opacity(shown).child(list))
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_x_2()
                    .gap_y_1()
                    .child(
                        button("eq-import")
                            .custom(ghost(theme.foreground, cx))
                            .flex_none()
                            .px_2()
                            .icon(Icon::new(Hi("FileImportIcon")))
                            .label(t("dialogs.equalizer.import"))
                            .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
                    )
                    .child(
                        div()
                            .id("eq-autoeq")
                            .min_w_0()
                            .px_1()
                            .text_xs()
                            .text_color(muted)
                            .cursor_pointer()
                            .hover(|d| d.text_color(primary))
                            .on_click(|_, _, cx| cx.open_url(AUTOEQ))
                            .child(tf(
                                "dialogs.equalizer.headphones_credit",
                                &[("name", "AutoEq")],
                            )),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::name_of;

    #[test]
    fn a_file_names_its_headphones() {
        assert_eq!(name_of("Sony WH-1000XM4 ParametricEQ"), "Sony WH-1000XM4");
        assert_eq!(name_of("Moondrop Aria (EQ"), "Moondrop Aria");
        assert_eq!(name_of("my pair"), "my pair");
        // A file called nothing but that keeps its name.
        assert_eq!(name_of("ParametricEQ"), "ParametricEQ");
    }
}
