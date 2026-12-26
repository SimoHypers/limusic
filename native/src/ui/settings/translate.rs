//! Settings ▸ Playback ▸ Lyrics: translated lyrics (#849, #1031). Off until switched on, the
//! language, and who translates: Google, or an AI service with the listener's own key.

use gpui::{div, prelude::*, px, AnyElement, App, Context, Entity, Focusable as _, Window};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _};
use limusic_core::db::Db;
use limusic_core::lyrics::translate::{self, Error};

use super::super::{nav, toast};
use super::rows::{self, Row};
use super::Settings;
use crate::i18n::{self, t, tf};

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

/// Services that speak OpenAI's chat API, by name and address.
const SERVICES: [(&str, &str); 4] = [
    ("OpenAI", "https://api.openai.com/v1"),
    ("Gemini", "https://generativelanguage.googleapis.com/v1beta/openai"),
    ("OpenRouter", "https://openrouter.ai/api/v1"),
    ("Ollama", "http://localhost:11434/v1"),
];
const OTHER: &str = "other";

/// The fields of the AI service, kept while the dialog is open.
pub(super) struct Form {
    url: Entity<InputState>,
    model: Entity<InputState>,
    key: Entity<InputState>,
    /// "Another service" was picked, whatever its address says so far.
    other: bool,
    checking: bool,
    /// Something was typed that the song on screen was not asked with yet.
    changed: bool,
}

impl Form {
    pub fn new(
        db: &Db,
        window: &mut Window,
        cx: &mut Context<Settings>,
    ) -> (Self, Vec<gpui::Subscription>) {
        let mut subs = Vec::new();
        let mut field = |setting: &'static str, hint: String, masked: bool| {
            let value = db.get_setting(setting).unwrap_or_default();
            let field = cx.new(|cx| {
                InputState::new(window, cx).masked(masked).placeholder(hint).default_value(value)
            });
            subs.push(cx.subscribe(&field, move |this: &mut Settings, field, ev, cx| match ev {
                InputEvent::Change => {
                    let value = field.read(cx).value().trim().to_owned();
                    this.state.db.set_setting(setting, &value);
                    this.translator.changed = true;
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } if this.translator.changed => {
                    this.translator.changed = false;
                    again(cx);
                }
                _ => {}
            }));
            field
        };
        let url = field(translate::AI_URL, "https://example.com/v1".into(), false);
        let model = field(translate::AI_MODEL, t("settings.playback.translate_model"), false);
        let key = field(translate::AI_KEY, t("settings.playback.translate_key"), true);
        (Form { url, model, key, other: false, checking: false, changed: false }, subs)
    }

    /// Whether one of the fields has the keyboard.
    pub fn typing(&self, window: &Window, cx: &App) -> bool {
        [&self.url, &self.model, &self.key]
            .iter()
            .any(|s| s.read(cx).focus_handle(cx).is_focused(window))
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
    if db.get_setting(translate::WITH).as_deref() != Some("ai") {
        return "Google".into();
    }
    let url = db.get_setting(translate::AI_URL).unwrap_or_default();
    match SERVICES.iter().find(|s| s.1 == url) {
        Some(s) => s.0.into(),
        None => url.split("://").last().and_then(|u| u.split('/').next()).unwrap_or("").to_owned(),
    }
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
        let (on, ai) = (translate::on(db), db.get_setting(translate::WITH));
        let ai = ai.as_deref() == Some("ai");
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
        if !on {
            return out;
        }
        let mut languages = vec![("", t("settings.playback.translate_to_app"))];
        languages.extend(i18n::locales().into_iter().map(|l| (l.0, l.1.to_owned())));
        languages.extend(MORE.iter().map(|l| (l.0, l.1.to_owned())));
        let set_language = |this: &mut Settings, id: &'static str, cx: &mut Context<Settings>| {
            this.state.db.set_setting(translate::TO, id);
            again(cx);
            cx.notify();
        };
        let language = self.select("translate-to", languages, &to, set_language, window, cx);
        out.push(Row::new("settings.playback.translate_to").control(language).wraps());

        let view = cx.entity().downgrade();
        let with = rows::picker(
            "translate-with",
            vec![
                ("google", "Google".into(), None),
                ("ai", t("settings.playback.translate_own_ai"), None),
            ],
            if ai { "ai" } else { "google" },
            move |with, window, cx| {
                let _ = view.update(cx, |this, cx| this.translate_with(with, window, cx));
            },
        );
        let mut by = Row::new("settings.playback.translate_with")
            .hint("settings.playback.translate_with_hint")
            .control(with)
            .wraps();
        if ai {
            by = by.below(self.ai_form(window, cx));
        }
        out.push(by);
        out
    }

    fn translate_with(&mut self, with: &str, window: &mut Window, cx: &mut Context<Self>) {
        let db = &self.state.db;
        db.set_setting(translate::WITH, with);
        if with == "ai" && db.get_setting(translate::AI_URL).unwrap_or_default().is_empty() {
            self.pick_service(SERVICES[0].1, window, cx);
        }
        again(cx);
        cx.notify();
    }

    /// Another service at `url`. The key and the model were the last one's: a key never goes to an
    /// address it was not typed for.
    fn pick_service(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.translator.other = url.is_empty();
        let form = &self.translator;
        for (field, setting, value) in [
            (&form.url, translate::AI_URL, url),
            (&form.model, translate::AI_MODEL, ""),
            (&form.key, translate::AI_KEY, ""),
        ] {
            self.state.db.set_setting(setting, value);
            field.update(cx, |s, cx| s.set_value(value.to_owned(), window, cx));
        }
        cx.notify();
    }

    fn ai_form(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let url = self.state.db.get_setting(translate::AI_URL).unwrap_or_default();
        let known = SERVICES.iter().find(|s| s.1 == url && !self.translator.other);
        let mut services: Vec<(&'static str, String)> =
            SERVICES.iter().map(|s| (s.1, s.0.to_owned())).collect();
        services.push((OTHER, t("settings.playback.translate_other")));
        let current = known.map_or(OTHER, |s| s.1);
        let handle = window.window_handle();
        let pick = move |_: &mut Settings, id: &'static str, cx: &mut Context<Settings>| {
            // The fields are set again, which takes the window.
            let view = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let url = if id == OTHER { "" } else { id };
                    let _ = view.update(cx, |this, cx| this.pick_service(url, window, cx));
                });
            });
        };
        let service = self.select("translate-service", services, current, pick, window, cx);
        let form = &self.translator;
        let checking = form.checking;
        let muted = cx.theme().muted_foreground;
        let field = |state: &Entity<InputState>| {
            div().flex_1().flex_basis(px(180.)).min_w_0().child(Input::new(state))
        };
        let label = if checking {
            "settings.playback.translate_checking"
        } else {
            "settings.playback.translate_check"
        };
        let view = cx.entity().downgrade();
        let check = rows::outline("translate-check", t(label), move |_, _, cx| {
            let _ = view.update(cx, |this, cx| this.check_ai(cx));
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(service)
                    .when(known.is_none(), |d| d.child(field(&form.url))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(field(&form.model))
                    .child(field(&form.key))
                    .child(check.flex_none().disabled(checking)),
            )
            .child(
                div().text_xs().text_color(muted).child(t("settings.playback.translate_ai_hint")),
            )
            .into_any_element()
    }

    /// One line to the service, so a wrong key shows here and not under the next song.
    fn check_ai(&mut self, cx: &mut Context<Self>) {
        self.translator.checking = true;
        cx.notify();
        let st = self.state.clone();
        let job = limusic_core::rt::spawn(async move { translate::check_ai(&st.db).await });
        cx.spawn(async move |this, cx| {
            let got = job.await.unwrap_or(Err(Error::Refused));
            let _ = this.update(cx, |this, cx| {
                this.translator.checking = false;
                match got {
                    Ok(()) => {
                        let service = service(&this.state.db);
                        let done = tf("settings.playback.translate_works", &[("name", &service)]);
                        toast::success(cx, done);
                        again(cx);
                    }
                    Err(e) => toast::error(cx, t(why(e))),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
