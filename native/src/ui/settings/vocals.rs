//! Settings ▸ Playback ▸ Karaoke (`#settings-karaoke` in `SettingsDialog.svelte`): the quality
//! tiers, the cache, where the model runs, why it cannot, and the credit.
//!
//! Every tier is a line of its own with its own state and action: the web's select managed only
//! the tier picked, so removing a model meant switching karaoke to it first, and every delete was
//! locked while karaoke was on. Here only the model karaoke runs on is locked.

use std::time::Duration;

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, Window};
use gpui_component::button::ButtonVariants as _;
use gpui_component::{ActiveTheme as _, Disableable as _, Sizable as _};

use super::super::karaoke::{self as k, Karaoke, TIERS};
use super::super::{motion, widgets};
use super::rows::{self, Row, Section};
use super::Settings;
use crate::i18n::{t, tf};

/// The cache limits offered, in MB.
const LIMITS: [(&str, &str); 4] =
    [("1024", "1 GB"), ("2048", "2 GB"), ("5120", "5 GB"), ("10240", "10 GB")];

/// How long a two-click action waits for its second click.
const CONFIRM: Duration = Duration::from_secs(3);

impl Settings {
    /// Arm `key` for a second click, or say it already was (and disarm it).
    pub(super) fn confirmed(&mut self, key: &'static str, cx: &mut Context<Self>) -> bool {
        if self.confirm == Some(key) {
            self.confirm = None;
            cx.notify();
            return true;
        }
        self.confirm = Some(key);
        self.confirm_gen += 1;
        let gen = self.confirm_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CONFIRM).await;
            let _ = this.update(cx, |this, cx| {
                if this.confirm_gen == gen && this.confirm.is_some() {
                    this.confirm = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
        false
    }

    /// Karaoke's Clear cache, two clicks; `small` in the storage list.
    pub(super) fn karaoke_clear(&self, small: bool, cx: &mut Context<Self>) -> AnyElement {
        let armed = self.confirm == Some("karaoke-clear");
        let view = cx.entity().downgrade();
        widgets::button(if small { "karaoke-clear-small" } else { "karaoke-clear" })
            .map(|b| if armed { b.danger() } else { b.danger().outline() })
            .when(small, |b| b.xsmall().h_5().px_2())
            .when(!small, |b| b.px_3())
            .label(if armed {
                t("karaoke.settings.clear_confirm")
            } else {
                t("karaoke.settings.clear")
            })
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    if this.confirmed("karaoke-clear", cx) {
                        k::model(cx).update(cx, |k, cx| k.clear_cache(cx));
                        // The storage list's sizes, once the files are gone.
                        if small {
                            this.measure(cx);
                        }
                    }
                });
            })
            .into_any_element()
    }

    pub(super) fn karaoke(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Section {
        let model = k::model(cx);
        let kar = model.read(cx);
        let (gpu, auto, device) = (kar.gpu_supported, kar.auto_supported, kar.device.clone());
        let (reason, processor) = (kar.reason.clone(), kar.processor.clone());
        let (cache_bytes, limit) = (kar.cache_bytes, kar.cache_limit_mb);
        let tiers = self.karaoke_tiers(cx);

        let limit_key = limit.to_string();
        let current = match LIMITS.iter().find(|(v, _)| *v == limit_key) {
            Some((v, _)) => (*v).to_owned(),
            // Set by hand in an older build: named, not offered.
            None => tf("karaoke.settings.cache_custom", &[("n", &limit_key)]),
        };
        let limits = LIMITS.iter().map(|(v, l)| (*v, (*l).to_owned())).collect();
        let limit_select = self.select(
            "karaoke-limit",
            limits,
            &current,
            |_, v, cx| {
                if let Ok(mb) = v.parse() {
                    k::model(cx).update(cx, |k, cx| k.set_cache_limit(mb, cx));
                }
            },
            window,
            cx,
        );

        let muted = cx.theme().muted_foreground;
        let used = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().text_xs().text_color(muted).child(super::data::size(cache_bytes)))
            .child(self.karaoke_clear(false, cx));

        let mut rows = vec![
            Row::new(super::KARAOKE)
                .hint("karaoke.settings.model_desc")
                .badge(t("settings.themes.experimental"))
                .tall()
                .below(tiers),
            Row::new("karaoke.settings.cache_limit")
                .hint("karaoke.settings.cache_limit_desc")
                .control(limit_select),
            Row::new("karaoke.settings.cache_used")
                .hint("karaoke.settings.cache_used_desc")
                .control(used),
        ];

        // Only where there is a graphics card path. Auto only where it can judge the card
        // (Windows); elsewhere the card is opt-in and the text says so.
        if gpu {
            let mut items = Vec::new();
            if auto {
                items.push(("auto", t("karaoke.settings.device_auto")));
            }
            items.push(("cpu", t("karaoke.settings.device_cpu")));
            items.push(("gpu", t("karaoke.settings.device_gpu")));
            let current =
                if items.iter().any(|(v, _)| *v == device) { device } else { "cpu".into() };
            let select = self.select(
                "karaoke-device",
                items,
                &current,
                |_, v, cx| k::model(cx).update(cx, |k, cx| k.set_device(v, cx)),
                window,
                cx,
            );
            rows.push(
                Row::new("karaoke.settings.device")
                    .hint(if auto {
                        "karaoke.settings.device_desc"
                    } else {
                        "karaoke.settings.device_desc_opt_in"
                    })
                    .control(select),
            );
        }

        let status = match (&reason, processor.as_deref()) {
            (Some(r), _) => t(&format!("karaoke.unavailable.{r}")),
            (None, Some("gpu")) => t("karaoke.settings.processor_gpu"),
            (None, Some("cpu")) => t("karaoke.settings.processor_cpu"),
            _ => t("karaoke.settings.not_started"),
        };
        rows.push(
            Row::new("karaoke.settings.status").hint("karaoke.settings.status_desc").control(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    // A reason is a sentence: it wraps in its own column, clear of the title.
                    .child(div().max_w(px(220.)).text_xs().text_color(muted).child(status))
                    .when(reason.as_deref() == Some("vc_runtime"), |d| {
                        d.child(rows::outline(
                            "karaoke-vc",
                            t("karaoke.settings.get_vc_redist"),
                            |_, _, cx| cx.open_url(k::VC_REDIST_URL),
                        ))
                    }),
            ),
        );
        rows.push(Row::new("karaoke.settings.credit").hint("karaoke.consent.credit").control(
            rows::outline("karaoke-credit", t("karaoke.consent.credit_link"), |_, _, cx| {
                cx.open_url(k::UVR_URL)
            }),
        ));
        Section::new("karaoke.settings.title", rows)
    }

    /// Every tier on a line: pick it, and fetch, cancel or delete its files.
    fn karaoke_tiers(&self, cx: &mut Context<Self>) -> AnyElement {
        let model = k::model(cx);
        let kar: &Karaoke = model.read(cx);
        let busy = kar.downloading();
        let lines: Vec<_> = TIERS
            .iter()
            .enumerate()
            .map(|(i, &(key, level))| {
                let m = kar.models[i].clone();
                let lit = i == kar.selected;
                let locked = kar.in_use(i);
                let delete_key =
                    ["karaoke-delete-light", "karaoke-delete-balanced", "karaoke-delete-best"][i];
                let armed = self.confirm == Some(delete_key);
                let view = cx.entity().downgrade();
                let action = if m.installed {
                    let tip = locked.then(|| t("karaoke.settings.delete_in_use"));
                    widgets::button(motion::key("karaoke-del", key))
                        .map(|b| if armed { b.danger() } else { b.danger().outline() })
                        .xsmall()
                        .h(px(24.))
                        .px_2()
                        .label(if armed {
                            t("karaoke.settings.delete_confirm")
                        } else {
                            t("karaoke.settings.delete")
                        })
                        .disabled(locked || busy)
                        .when(locked || busy, |b| b.cursor_default())
                        .when_some(tip, |b, tip| b.tooltip(tip))
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                if this.confirmed(delete_key, cx) {
                                    k::model(cx).update(cx, |k, cx| k.delete(i, cx));
                                }
                            });
                        })
                        .into_any_element()
                } else if m.downloading {
                    widgets::button(motion::key("karaoke-cancel", key))
                        .outline()
                        .xsmall()
                        .h(px(24.))
                        .px_2()
                        .label(t("karaoke.cancel"))
                        .on_click(|_, _, cx| k::model(cx).update(cx, |k, cx| k.cancel(cx)))
                        .into_any_element()
                } else {
                    widgets::button(motion::key("karaoke-get", key))
                        .primary()
                        .xsmall()
                        .h(px(24.))
                        .px_2()
                        .label(t("karaoke.download"))
                        // One download at a time: the engine fetches into one place.
                        .disabled(busy)
                        .when(busy, |b| b.cursor_default())
                        .on_click(move |_, _, cx| k::model(cx).update(cx, |k, cx| k.setup(i, cx)))
                        .into_any_element()
                };
                let state = if m.installed {
                    tf("karaoke.settings.model_installed", &[("size", &k::mb(m.total))])
                } else if m.downloading {
                    format!(
                        "{:.1} / {:.1} MB",
                        m.downloaded.min(m.total) as f64 / 1_048_576.,
                        m.total as f64 / 1_048_576.
                    )
                } else {
                    t("karaoke.settings.model_missing")
                };
                motion::hovered(motion::key("karaoke-line", key), move |h, _, cx| {
                    let theme = cx.theme();
                    let edge =
                        if lit { theme.primary } else { theme.foreground.opacity(0.25 * h.t) };
                    let el = rows::inset(cx)
                        .id(motion::key("karaoke-line", key))
                        .border_1()
                        .border_color(edge)
                        .when(lit, |d| d.bg(theme.primary.opacity(0.08)))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| k::model(cx).update(cx, |k, cx| k.choose(i, cx)))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(k::bars(level, 3., lit, cx))
                                .child(
                                    div()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(t(&format!("karaoke.settings.model_{key}"))),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(if m.error.is_some() {
                                                    theme.danger
                                                } else {
                                                    theme.muted_foreground
                                                })
                                                .child(match &m.error {
                                                    Some(code) => {
                                                        t(&format!("karaoke.download_error.{code}"))
                                                    }
                                                    None => state.clone(),
                                                }),
                                        ),
                                ),
                        )
                        .when(m.downloading, |d| {
                            let share =
                                if m.total > 0 { m.downloaded as f64 / m.total as f64 } else { 0. };
                            d.child(
                                div().w(px(64.)).flex_none().child(k::progress_bar(share, 4., cx)),
                            )
                        })
                        // The button keeps its click: the line under it would also take it.
                        .child(
                            div()
                                .id(motion::key("karaoke-act", key))
                                .flex_none()
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .child(action),
                        );
                    h.track(el).into_any_element()
                })
                .into_any_element()
            })
            .collect();
        div().flex().flex_col().gap_2().children(lines).into_any_element()
    }
}
