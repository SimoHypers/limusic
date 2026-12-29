//! Settings ▸ Playback ▸ Lyrics: translated lyrics (#849, #1031). Off until switched on, the
//! language, and who translates: Google, or an AI service with the listener's own key.

use std::sync::{Arc, LazyLock};

use gpui::{
    div, prelude::*, px, AnyElement, App, Context, Entity, Focusable as _, FontWeight, Image,
    ImageFormat, ImageSource, Window,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _};
use limusic_core::db::Db;
use limusic_core::lyrics::translate::{self, Ai, Error};

use super::super::lyrics::Prefs;
use super::super::{motion, nav, widgets};
use super::rows::{self, Row};
use super::Settings;
use crate::i18n::{self, t, tf};
use crate::theme;

/// Languages lyrics can be read in beside the app's own.
const MORE: [(&str, &str); 15] = [
    ("bn", "বাংলা"),
    ("da", "Dansk"),
    ("el", "Ελληνικά"),
    ("fa", "فارسی"),
    ("fi", "Suomi"),
    ("he", "עברית"),
    ("hi", "हिन्दी"),
    ("hr", "Hrvatski"),
    ("nb", "Norsk bokmål"),
    ("nl", "Nederlands"),
    ("sk", "Slovenčina"),
    ("sr", "Српски"),
    ("sv", "Svenska"),
    ("tl", "Filipino"),
    ("ur", "اردو"),
];

/// Google in the tiles, beside the engine's [`translate::SERVICES`].
const GOOGLE: &str = "google";
/// In full, with its own logo: "Google" and its G are how one signs in with the Google account.
const GOOGLE_NAME: &str = "Google Translate";
/// How many of a service's models show at once: typing narrows them.
const MODELS: usize = 6;

/// The fields of the picked AI service, kept while the dialog is open.
pub(super) struct Form {
    url: Entity<InputState>,
    model: Entity<InputState>,
    key: Entity<InputState>,
    status: Status,
    /// The models the service offers, and what it was asked with (address, key).
    models: Vec<String>,
    asked: Option<(String, String)>,
    /// Something was typed that the song on screen was not asked with yet.
    changed: bool,
}

/// What the service said last to what is in the fields now.
#[derive(Clone, Copy, PartialEq)]
enum Status {
    Unknown,
    Checking,
    Works,
    Failed(Error),
}

impl Form {
    pub fn new(
        db: &Db,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> (Self, Vec<gpui::Subscription>) {
        let ai = translate::with(db).map(|id| translate::ai(db, &id)).unwrap_or_default();
        let mut subs = Vec::new();
        let mut field = |value: String, hint: String, masked: bool| {
            let field = cx.new(|cx| {
                InputState::new(window, cx).masked(masked).placeholder(hint).default_value(value)
            });
            subs.push(cx.subscribe_in(
                &field,
                window,
                |this: &mut Settings, field, ev, window, cx| match ev {
                    InputEvent::Change => this.ai_typed(window, cx),
                    InputEvent::Focus if *field == this.translator.model => this.ask_models(cx),
                    InputEvent::Blur | InputEvent::PressEnter { .. } if this.translator.changed => {
                        this.translator.changed = false;
                        this.ask_models(cx);
                        again(cx);
                    }
                    _ => {}
                },
            ));
            field
        };
        let url = field(ai.url, "https://example.com/v1".into(), false);
        let model = field(ai.model, t("settings.playback.translate_model_example"), false);
        let key = field(ai.key, String::new(), true);
        let form = Form {
            url,
            model,
            key,
            status: Status::Unknown,
            models: Vec::new(),
            asked: None,
            changed: false,
        };
        (form, subs)
    }

    /// Whether one of the fields has the keyboard.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        [&self.url, &self.model, &self.key]
            .iter()
            .any(|s| s.read(cx).focus_handle(cx).is_focused(window))
    }

    fn ai(&self, cx: &App) -> Ai {
        let text = |s: &Entity<InputState>| s.read(cx).value().trim().to_owned();
        Ai { url: text(&self.url), model: text(&self.model), key: text(&self.key) }
    }
}

/// A language's own name.
pub fn name(id: &str) -> String {
    let app = i18n::locales().into_iter().find(|l| l.0 == id).map(|l| l.1);
    let more = MORE.iter().find(|l| l.0 == id).map(|l| l.1);
    app.or(more).unwrap_or(id).to_owned()
}

/// Who the lines are sent to, as the settings have it.
pub fn service(db: &Db) -> String {
    match translate::with(db) {
        None => GOOGLE_NAME.into(),
        Some(id) => match translate::SERVICES.iter().find(|s| s.0 == id) {
            Some(s) => s.1.into(),
            None => {
                let url = translate::ai(db, &id).url;
                let host = url.split("://").last().and_then(|u| u.split('/').next());
                host.unwrap_or_default().to_owned()
            }
        },
    }
}

/// A service's own mark: Google Translate's and Gemini's in their colours, the others in the text's.
fn logo(id: &str, cx: &App) -> AnyElement {
    static TRANSLATE: LazyLock<Arc<Image>> = LazyLock::new(|| {
        let svg = include_bytes!("../../../assets/logos/google-translate.svg");
        Arc::new(Image::from_bytes(ImageFormat::Svg, svg.to_vec()))
    });
    static GEMINI: LazyLock<Arc<Image>> = LazyLock::new(|| {
        let svg = include_bytes!("../../../assets/logos/gemini.svg");
        Arc::new(Image::from_bytes(ImageFormat::Svg, svg.to_vec()))
    });
    let color = |image: &Arc<Image>| gpui::img(ImageSource::Image(image.clone()));
    let name = match id {
        // Two sheets and a letter on each: at the others' size they blur.
        GOOGLE => return color(&TRANSLATE).size_6().into_any_element(),
        "gemini" => return color(&GEMINI).size_5().into_any_element(),
        "openai" => "OpenAiLogo",
        "openrouter" => "OpenRouterLogo",
        "ollama" => "OllamaLogo",
        _ => "ServerStack01Icon",
    };
    widgets::icon(name).size_5().text_color(cx.theme().foreground).into_any_element()
}

/// Where a service hands out its keys, or its app.
fn page(id: &str) -> Option<&'static str> {
    Some(match id {
        "openai" => "https://platform.openai.com/api-keys",
        "gemini" => "https://aistudio.google.com/apikey",
        "openrouter" => "https://openrouter.ai/settings/keys",
        "ollama" => "https://ollama.com/download",
        _ => return None,
    })
}

/// Why it failed, in words.
pub fn why(e: Error) -> &'static str {
    match e {
        Error::Offline => "lyrics.translate_offline",
        Error::Limited => "lyrics.translate_limited",
        Error::Key => "lyrics.translate_key",
        Error::Setup => "lyrics.translate_setup",
        Error::Refused => "lyrics.translate_refused",
    }
}

/// Turn translating on or off: the lyrics on screen follow at once.
pub fn switch(on: bool, cx: &mut App) {
    nav::state(cx).db.set_setting(translate::ON, if on { "1" } else { "0" });
    again(cx);
}

/// The lyrics on screen once more, by what the settings say now.
pub(super) fn again(cx: &mut App) {
    let ui = cx.global::<nav::Ui>();
    let (state, lyrics) = (ui.state.clone(), ui.lyrics.clone());
    let Some(song) = ui.playback.read(cx).now.clone() else { return };
    lyrics.update(cx, |l, cx| l.refresh(&state, &song, cx));
}

impl Settings {
    pub(super) fn translate_rows(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Row> {
        let db = &self.state.db;
        let on = translate::on(db);
        let to = db.get_setting(translate::TO).unwrap_or_default();
        let view = cx.entity().downgrade();
        let toggle = rows::switch("translate-lyrics", on, move |on, _, cx| {
            switch(on, cx);
            super::redraw(&view, cx);
        });
        let mut out = vec![Row::new("settings.playback.translate")
            .hint("settings.playback.translate_hint")
            .tall()
            .control(toggle)];
        if on {
            out.push(
                Row::new("settings.playback.translate_with")
                    .hint("settings.playback.translate_with_hint")
                    .below(self.translators(window, cx)),
            );
            let mut languages = vec![("", t("settings.playback.translate_to_app"))];
            languages.extend(i18n::locales().into_iter().map(|l| (l.0, l.1.to_owned())));
            languages.extend(MORE.iter().map(|l| (l.0, l.1.to_owned())));
            let set_language =
                |this: &mut Settings, id: &'static str, cx: &mut Context<Settings>| {
                    this.state.db.set_setting(translate::TO, id);
                    again(cx);
                    cx.notify();
                };
            let language = self.select("translate-to", languages, &to, set_language, window, cx);
            out.push(Row::new("settings.playback.translate_to").control(language).wraps());
        }
        // While translating is off too: a source's own translation lights up as well.
        let state = self.state.clone();
        let words = Prefs::current(&state.db, cx).translated_words;
        let view = cx.entity().downgrade();
        let words = rows::switch("translate-words", words, move |on, _, cx| {
            let prefs = Prefs { translated_words: on, ..Prefs::current(&state.db, cx) };
            prefs.save(&state.db);
            cx.set_global(prefs);
            super::redraw(&view, cx);
        });
        out.push(
            Row::new("settings.playback.translate_words")
                .hint("settings.playback.translate_words_hint")
                .tall()
                .control(words),
        );
        out
    }

    /// Who translates, a tile each, and under them what the picked one needs.
    fn translators(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let db = &self.state.db;
        let with = translate::with(db);
        let current = with.as_deref().unwrap_or(GOOGLE);
        let mut services =
            vec![(GOOGLE, GOOGLE_NAME.to_owned(), "settings.playback.translate_free")];
        services.extend(translate::SERVICES.iter().map(|&(id, name, _)| {
            let about = match id {
                "ollama" => "settings.playback.translate_local",
                _ if translate::ai(db, id).key.is_empty() => "settings.playback.translate_your_key",
                _ => "settings.playback.translate_key_saved",
            };
            (id, name.to_owned(), about)
        }));
        services.push((
            translate::OTHER,
            t("settings.playback.translate_other"),
            "settings.playback.translate_your_address",
        ));
        let tiles: Vec<AnyElement> = services
            .into_iter()
            .map(|(id, name, about)| {
                let lit = id == current;
                let view = cx.entity().downgrade();
                let id_of = motion::key("translate-by", id);
                motion::hovered(id_of.clone(), move |h, _, cx| {
                    let theme = cx.theme();
                    let edge = match lit {
                        true => theme.primary,
                        false => motion::mix(theme.border, theme.foreground.opacity(0.25), h.t),
                    };
                    let el = div()
                        .id(id_of.clone())
                        .h_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py(px(10.))
                        .rounded(theme::radius_lg())
                        .border_1()
                        .border_color(edge)
                        .when(lit, |d| d.bg(theme.primary.opacity(0.08)))
                        .cursor_pointer()
                        .on_click({
                            let view = view.clone();
                            move |_, window, cx| {
                                let _ =
                                    view.update(cx, |this, cx| this.translate_by(id, window, cx));
                            }
                        })
                        .child(
                            div()
                                .size_6()
                                .flex_none()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(logo(id, cx)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(name.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(t(about)),
                                ),
                        );
                    h.track(el).into_any_element()
                })
                .into_any_element()
            })
            .collect();
        // The dialog narrows with the window: three would leave no room for the names.
        let across = if crate::ui::page_size(window).width < px(800.) { 2 } else { 3 };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().grid().grid_cols(across).gap_2().children(tiles))
            .children(with.map(|id| self.ai_form(&id, cx)))
            .into_any_element()
    }

    /// Another translator, with the key and model it had.
    fn translate_by(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let db = &self.state.db;
        db.set_setting(translate::WITH, id);
        let ai = translate::ai(db, id);
        let form = &mut self.translator;
        (form.status, form.models, form.asked) = (Status::Unknown, Vec::new(), None);
        for (field, value) in [(&form.url, ai.url), (&form.model, ai.model), (&form.key, ai.key)] {
            field.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        self.ask_models(cx);
        again(cx);
        cx.notify();
    }

    /// Keep what the fields say. The key goes when the address turns to another server.
    fn ai_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = translate::with(&self.state.db) else { return };
        let form = &mut self.translator;
        let ai = form.ai(cx);
        let old = translate::ai(&self.state.db, &id);
        if old == ai {
            return;
        }
        if (&old.url, &old.key) != (&ai.url, &ai.key) {
            // The models were another address's or key's, one still on its way too.
            (form.models, form.asked) = (Vec::new(), None);
        }
        (form.status, form.changed) = (Status::Unknown, true);
        let had_key = !ai.key.is_empty();
        if translate::set_ai(&self.state.db, &id, ai).key.is_empty() && had_key {
            form.key.update(cx, |s, cx| s.set_value("", window, cx));
        }
        cx.notify();
    }

    /// The models to pick from, asked once for an address and key.
    fn ask_models(&mut self, cx: &mut Context<Self>) {
        let Some(id) = translate::with(&self.state.db) else { return };
        let ai = self.translator.ai(cx);
        let asked = Some((ai.url.clone(), ai.key.clone()));
        let ready =
            !ai.url.is_empty() && (!ai.key.is_empty() || page(&id).is_none() || id == "ollama");
        if !ready || self.translator.asked == asked {
            return;
        }
        self.translator.asked = asked.clone();
        self.translator.models.clear();
        let job = limusic_core::rt::spawn(async move { translate::models(&ai).await });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or(Err(Error::Refused));
            let _ = this.update(cx, |this, cx| {
                let form = &mut this.translator;
                if form.asked != asked {
                    return;
                }
                match got {
                    Ok(models) => form.models = models,
                    Err(e) => {
                        form.asked = None;
                        // Not every service lists its models: only a refused key and a service
                        // that isn't there say something about the fields.
                        if matches!(e, Error::Key | Error::Offline) {
                            form.status = Status::Failed(e);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ai_form(&mut self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let known = translate::SERVICES.iter().find(|s| s.0 == id);
        let local = id == "ollama";
        let name = known.map_or("", |s| s.1);
        let title = match known {
            Some(_) => tf("settings.playback.translate_set_up", &[("name", name)]),
            None => t("settings.playback.translate_set_up_other"),
        };
        let form = &self.translator;
        let typed = form.model.read(cx).value().trim().to_lowercase();
        let picked = form.models.iter().any(|m| m.to_lowercase() == typed);
        let models: Vec<String> = (form.models.iter())
            .filter(|m| !picked && m.to_lowercase().contains(&typed))
            .take(MODELS)
            .cloned()
            .collect();
        let status = form.status;
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let field = |label: &str, input: Input| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .child(div().text_xs().text_color(muted).child(t(label)))
                .child(input)
        };
        let chips: Vec<AnyElement> = models
            .into_iter()
            .enumerate()
            .map(|(i, model)| {
                let view = cx.entity().downgrade();
                let label = model.clone();
                widgets::button(("translate-model", i))
                    .outline()
                    .xsmall()
                    .h_6()
                    .px_2()
                    .max_w_full()
                    .child(div().min_w_0().truncate().text_xs().child(label))
                    .on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            let field = this.translator.model.clone();
                            field.update(cx, |s, cx| s.set_value(model.clone(), window, cx));
                            this.ai_typed(window, cx);
                            this.translator.changed = false;
                            this.check_ai(cx);
                        });
                    })
                    .into_any_element()
            })
            .collect();
        let link = page(id).map(|url| {
            let label = match local {
                true => tf("settings.playback.translate_get_app", &[("name", name)]),
                false => t("settings.playback.translate_get_key"),
            };
            super::playback::small_ghost(
                "translate-page",
                label,
                Some("LinkSquare02Icon"),
                cx,
                move |cx| cx.open_url(url),
            )
            .flex_none()
        });
        let hint = match (local, known.is_some()) {
            (true, _) => tf("settings.playback.translate_local_hint", &[("name", name)]),
            (_, true) => t("settings.playback.translate_key_hint"),
            _ => t("settings.playback.translate_other_hint"),
        };
        // What the service said, in the hint's place.
        let (mark, color, said) = match status {
            Status::Works => (
                Some("CheckmarkCircle02Icon"),
                fg,
                tf("settings.playback.translate_works", &[("name", &service(&self.state.db))]),
            ),
            Status::Failed(e) => (Some("AlertCircleIcon"), theme.danger, t(why(e))),
            _ => (None, muted, hint),
        };
        let checking = status == Status::Checking;
        let label = match checking {
            true => "settings.playback.translate_checking",
            false => "settings.playback.translate_check",
        };
        let view = cx.entity().downgrade();
        let check = rows::outline("translate-check", t(label), move |_, _, cx| {
            let _ = view.update(cx, |this, cx| this.check_ai(cx));
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded(theme::radius_lg())
            .bg(theme.muted.opacity(0.4))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(div().min_w_0().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                    .children(link),
            )
            .when(known.is_none(), |d| {
                d.child(field("settings.playback.translate_address", Input::new(&form.url)))
            })
            .when(!local, |d| {
                let key = Input::new(&form.key).mask_toggle();
                d.child(field("settings.playback.translate_key", key))
            })
            .child(field("settings.playback.translate_model", Input::new(&form.model)))
            .when(!chips.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(px(6.)).children(chips))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_xs()
                            .text_color(color)
                            .children(mark.map(|m| {
                                widgets::icon(m).size_4().flex_none().text_color(match status {
                                    Status::Works => theme.success,
                                    _ => theme.danger,
                                })
                            }))
                            .child(div().min_w_0().child(said)),
                    )
                    .child(check.flex_none().disabled(checking)),
            )
            .into_any_element()
    }

    /// One line to the service, so a wrong key shows here and not under the next song.
    fn check_ai(&mut self, cx: &mut Context<Self>) {
        self.translator.status = Status::Checking;
        cx.notify();
        let ai = self.translator.ai(cx);
        let sent = ai.clone();
        let job = limusic_core::rt::spawn(async move { translate::check(&sent).await });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or(Err(Error::Refused));
            let _ = this.update(cx, |this, cx| {
                // Another service or key since: this says nothing about it.
                if this.translator.ai(cx) != ai {
                    return;
                }
                this.translator.status = match got {
                    Ok(()) => Status::Works,
                    Err(e) => Status::Failed(e),
                };
                if got.is_ok() {
                    again(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
