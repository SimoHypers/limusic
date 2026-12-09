//! Home (`routes/+page.svelte`, `HomeHero.svelte`): the greeting on the playing cover's light, the
//! mood chips, pinned to the top once the header has scrolled away, and YouTube Music's shelves,
//! more of them loaded as the page nears its end.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Timelike as _;
use gpui::{
    canvas, div, img, linear_color_stop, linear_gradient, list, point, prelude::*, px, relative,
    size, AnyElement, Bounds, Context, Div, Entity, EventEmitter, FontWeight, ListAlignment,
    ListOffset, ListState, Pixels, RenderImage, Rgba, ScrollHandle, SharedString, Window,
};
use gpui_base::Easing;
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::skeleton::Skeleton;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _};
use image::imageops::FilterType;
use image::RgbaImage;
use innertube::models::browse::{HomeChip, Section};
use innertube::SongItem;
use limusic_core::state::AppState;

use super::nav::{self, fetch, Page};
use super::tracks::Hi;
use super::widgets::{button, cover_src, error_state, icon, thumb};
use super::{cards, hover, motion, room};
use crate::i18n::t;
use crate::model::Playback;
use crate::theme;

enum Status {
    Loading,
    Ready,
    Failed(String),
}

/// A search typed into the header, for the shell to run on the search page.
pub struct Search(pub String);

pub struct HomePage {
    state: Arc<AppState>,
    greeting: String,
    avatar: Option<String>,
    input: Entity<InputState>,
    chips: Vec<HomeChip>,
    chip_scroll: ScrollHandle,
    /// The chip the feed is for; none is "All".
    selected: Option<String>,
    /// Bumped by every load, so a reply to an earlier one (chip A, B, then A again) is dropped.
    gen: u64,
    sections: Vec<Section>,
    continuation: Option<String>,
    status: Status,
    loading_more: bool,
    more_since: Instant,
    more_failed: bool,
    list: ListState,
    /// Each shelf's sideways scroll, by its place in `sections`.
    shelf_scroll: Vec<ScrollHandle>,
    /// The playing song: the header's light, and the row a song shelf lights.
    song: Option<SongItem>,
    /// The header's canvas, under the key of what it was baked from, and the one before it (the
    /// hover layer may still draw it this frame).
    hero: Option<(u64, Arc<RenderImage>)>,
    spent: Option<Arc<RenderImage>>,
    /// The header's and the chip row's heights, last laid out: the row pins once the header is
    /// scrolled past, and leaves its room behind.
    head_h: Pixels,
    chips_h: Pixels,
    /// This frame's: the chip row is pinned, and how far its background has faded in.
    stuck: bool,
    fill: f32,
    pub(super) up: Entity<BackToTop>,
}

/// Rows before the shelves: the header, the chips.
const HEAD: usize = 2;
/// The header's canvas (`h-[30rem]`) and the part the picture fills (`bottom-16`).
const HERO_H: f32 = 480.;
const HERO_ART: f32 = 416.;
/// The sidebar, which the page's width leaves out.
const SIDEBAR: f32 = 240.;

impl EventEmitter<Search> for HomePage {}

impl HomePage {
    pub(super) fn new(
        state: Arc<AppState>,
        playback: Entity<Playback>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Fixed when the page is made: a greeting that flips mid-session is uncanny.
        let hour = chrono::Local::now().hour();
        let key = match hour {
            0..5 => "home.good_night",
            5..12 => "home.good_morning",
            12..18 => "home.good_afternoon",
            _ => "home.good_evening",
        };
        let account = state.account_snapshot();
        let first =
            account["name"].as_str().and_then(|n| n.split(' ').next()).filter(|n| !n.is_empty());
        let greeting = match first {
            Some(name) => format!("{}, {name}", t(key)),
            None => t(key),
        };
        let avatar = account["thumbnail"]
            .as_str()
            .filter(|u| !u.is_empty() && account["signedIn"].as_bool() != Some(false))
            .map(|u| thumb(u, 128));
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("common.search")));
        cx.subscribe_in(&input, window, |_, input, ev: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                let query = input.read(cx).value().trim().to_owned();
                if !query.is_empty() {
                    cx.emit(Search(query));
                }
            }
        })
        .detach();
        cx.observe(&playback, |this, pb, cx| {
            let song = pb.read(cx).now.clone();
            let key = |s: &Option<SongItem>| {
                s.as_ref().map(|s| (s.video_id.clone(), s.thumbnail.clone()))
            };
            if key(&song) != key(&this.song) {
                this.song = song;
                cx.notify();
            }
        })
        .detach();
        let song = playback.read(cx).now.clone();
        let list = ListState::new(HEAD + 1, ListAlignment::Top, px(600.));
        let this = cx.entity().downgrade();
        list.set_scroll_handler(move |ev, _, cx| {
            // Near the end: the next page of shelves, as the web UI's sentinel asks for it.
            if ev.visible_range.end + 2 >= ev.count {
                let _ = this.update(cx, |this, cx| this.load_more(cx));
            }
        });
        let page = cx.entity().downgrade();
        let up = cx.new(|_| BackToTop { list: list.clone(), page, on: false });
        let mut page = HomePage {
            state,
            greeting,
            avatar,
            input,
            chips: Vec::new(),
            chip_scroll: ScrollHandle::new(),
            selected: None,
            gen: 0,
            sections: Vec::new(),
            continuation: None,
            status: Status::Loading,
            loading_more: false,
            more_since: Instant::now(),
            more_failed: false,
            list,
            shelf_scroll: Vec::new(),
            song,
            hero: None,
            spent: None,
            head_h: px(0.),
            chips_h: px(52.),
            stuck: false,
            fill: 0.,
            up,
        };
        page.load(None, cx);
        page
    }

    fn rows(&self) -> usize {
        HEAD + self.sections.len() + 1
    }

    /// The shelves again, under the same chip (F5).
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.load(self.selected.clone(), cx);
    }

    fn load(&mut self, params: Option<String>, cx: &mut Context<Self>) {
        self.selected = params.clone();
        self.status = Status::Loading;
        self.loading_more = false;
        self.more_failed = false;
        self.gen += 1;
        let gen = self.gen;
        cx.notify();
        let st = self.state.clone();
        let want = params.clone();
        fetch(
            cx,
            async move {
                let client = limusic_core::pages::metadata_client(&st)?;
                st.it.home(client, params.as_deref()).await.map_err(|e| e.to_string())
            },
            move |this, got, cx| {
                // A newer load started while this one ran.
                if this.gen != gen {
                    return;
                }
                match got {
                    Ok(home) => {
                        // The chips come with the plain feed; a chip's own feed repeats or drops them.
                        if want.is_none() || this.chips.is_empty() {
                            this.chips = home.chips;
                        }
                        this.sections = home.sections;
                        this.shelf_scroll.clear();
                        this.continuation = home.continuation;
                        this.status = Status::Ready;
                    }
                    Err(e) => this.status = Status::Failed(e),
                }
                this.list.reset(this.rows());
                cx.notify();
            },
        );
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(token) = self.continuation.clone() else { return };
        if self.loading_more || self.more_failed || !matches!(self.status, Status::Ready) {
            return;
        }
        self.loading_more = true;
        self.more_since = Instant::now();
        let st = self.state.clone();
        let gen = self.gen;
        fetch(
            cx,
            async move {
                let client = limusic_core::pages::metadata_client(&st)?;
                st.it.home_continuation(client, &token).await.map_err(|e| e.to_string())
            },
            move |this, got, cx| {
                if this.gen != gen {
                    return;
                }
                this.loading_more = false;
                match got {
                    Ok(more) => {
                        let at = HEAD + this.sections.len();
                        let n = more.sections.len();
                        this.sections.extend(more.sections);
                        // An empty page would leave the end in view with nothing to show: the end.
                        this.continuation = if n > 0 { more.continuation } else { None };
                        this.list.splice(at..at, n);
                    }
                    Err(e) => {
                        tracing::warn!("home: more shelves failed: {e}");
                        this.more_failed = true;
                        super::toast::error(cx, t("toasts.could_not_load_more"));
                    }
                }
                cx.notify();
            },
        );
    }

    /// The header (`HomeHero.svelte`): the avatar and the greeting, the search box at the right.
    fn header(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let avatar = self.avatar.clone().map(|url| {
            img(super::covers::net(url))
                .size_12()
                .flex_none()
                .rounded_full()
                .shadow_md()
                .into_any_element()
        });
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_6()
            .px_6()
            .pt_10()
            .pb_4()
            .child(
                div().flex().min_w_0().items_center().gap_4().children(avatar).child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(theme::heading())
                        .text_size(px(36.))
                        .line_height(px(40.))
                        .font_weight(FontWeight::BOLD)
                        .child(self.greeting.clone()),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    // History is the page you reach for from here (`HomeHero.svelte`).
                    .child(
                        button("home-history")
                            .outline()
                            .icon(Icon::new(Hi("HistoryIcon")))
                            .with_size(px(20. / 0.75))
                            .size(px(36.))
                            .rounded_full()
                            .tooltip(t("nav.history"))
                            .on_click(|_, _, cx| nav::go(Page::History, cx)),
                    )
                    .child(
                        div().w(px(320.)).child(
                            Input::new(&self.input)
                                .rounded_full()
                                .prefix(icon("Search01Icon").size_4().text_color(muted)),
                        ),
                    ),
            )
    }

    /// The mood chips, tinted at rest and the primary when on (`chipClass`), or their skeletons
    /// while the first feed loads.
    fn chips(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.chips.is_empty() {
            if !matches!(self.status, Status::Loading) {
                return div().into_any_element();
            }
            return div()
                .flex()
                .gap_2()
                .overflow_hidden()
                .children(
                    [40., 64., 80., 56., 96., 64.]
                        .map(|w| Skeleton::new().h_8().w(px(w)).flex_none().rounded_full()),
                )
                .into_any_element();
        }
        let chip = |key: SharedString, label: String, on: bool, params: Option<String>| {
            super::widgets::chip(key, label, on, cx).on_click(cx.listener(move |this, _, _, cx| {
                if this.selected != params {
                    this.load(params.clone(), cx);
                }
            }))
        };
        div()
            .id("chips")
            .flex()
            .gap_2()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&self.chip_scroll)
            .child(chip("chip-all".into(), t("common.all"), self.selected.is_none(), None))
            .children(self.chips.iter().enumerate().map(|(i, c)| {
                let on = self.selected.as_deref() == Some(c.params.as_str());
                // Clicking the chip that is on clears it, as the web's does.
                let params = (!on).then(|| c.params.clone());
                chip(SharedString::from(format!("chip-{i}")), c.title.clone(), on, params)
            }))
            .into_any_element()
    }

    /// The chip row, its background `fill` of the page's (opaque once pinned, over the header's
    /// canvas at rest).
    fn chip_row(&self, cx: &mut Context<Self>) -> Div {
        let bg = cx.theme().background;
        div()
            .px_6()
            .py(px(10.))
            .when(self.fill > 0., |d| d.bg(bg.opacity(self.fill)))
            .child(self.chips(cx))
    }

    /// The end of the feed: its skeletons, its error, the loader while the next page comes, or
    /// what to do about an empty feed.
    fn tail(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
        let this = cx.entity().downgrade();
        let reload = move |_: &mut Window, cx: &mut gpui::App| {
            let _ = this.update(cx, |h, cx| h.load(h.selected.clone(), cx));
        };
        match &self.status {
            Status::Loading => div()
                .px_6()
                .when(self.sections.is_empty(), |d| d.pt_4())
                .child(super::skeleton::shelves(3))
                .into_any_element(),
            Status::Failed(e) => {
                div().px_6().child(error_state("home-error", e, cx, reload)).into_any_element()
            }
            Status::Ready if self.sections.is_empty() => {
                // A dead end needs a way out: signed in, an empty feed is a bad reply that a retry
                // usually fixes.
                let signed_in = self.state.it.is_logged_in();
                div()
                    .px_6()
                    .py_20()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .child(icon("MusicNote01Icon").size_8().text_color(muted.opacity(0.4)))
                    .child(div().max_w(px(384.)).text_sm().text_center().text_color(muted).child(
                        t(if signed_in { "home.feed_empty" } else { "home.signed_out_hint" }),
                    ))
                    .child(if signed_in {
                        button("home-retry")
                            .outline()
                            .small()
                            .label(t("common.try_again"))
                            .on_click(move |_, window, cx| reload(window, cx))
                    } else {
                        button("home-sign-in")
                            .primary()
                            .small()
                            .label(t("common.sign_in_google"))
                            .on_click(|_, window, cx| super::account::sign_in(false, window, cx))
                    })
                    .into_any_element()
            }
            Status::Ready if self.more_failed => div()
                .p_3()
                .flex()
                .justify_center()
                .child(button("home-more").outline().small().label(t("common.try_again")).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.more_failed = false;
                        this.load_more(cx);
                    }),
                ))
                .into_any_element(),
            Status::Ready if self.loading_more => {
                window.request_animation_frame();
                div()
                    .py_10()
                    .flex()
                    .justify_center()
                    .child(div().size_12().child(motion::loader(
                        self.more_since,
                        48.,
                        primary,
                        motion::still(cx),
                    )))
                    .into_any_element()
            }
            Status::Ready => div().h(px(24.)).into_any_element(),
        }
    }

    fn row(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match ix {
            0 => self.header(cx).into_any_element(),
            // Pinned: the overlay draws it, and this keeps its room.
            1 if self.stuck => div().h(self.chips_h).into_any_element(),
            1 => self.chip_row(cx).into_any_element(),
            ix if ix < HEAD + self.sections.len() => {
                let scroll = cards::shelf_scroll(&mut self.shelf_scroll, ix - HEAD);
                let s = &self.sections[ix - HEAD];
                // Our name for it, as Edit home's: YouTube calls it "Song mixes". Not on a mood feed.
                let title = if s.kind.as_deref() == Some("quick_picks") && self.selected.is_none() {
                    t("home.kinds.quick_picks")
                } else {
                    s.title.clone()
                };
                let mark =
                    (s.kind.as_deref() == Some("listen_again")).then_some("IterationCcwIcon");
                let more =
                    cards::see_more(s.more_browse_id.clone(), s.more_params.clone(), &s.title);
                // Nothing but space between shelves (#319): any closer than 48px and a heading
                // reads as the caption of the row above it.
                div()
                    .px_6()
                    .pb_12()
                    .when(ix == HEAD, |d| d.pt_4())
                    .child(cards::shelf(
                        &format!("home-{ix}"),
                        &title,
                        mark,
                        &s.items,
                        self.song.as_ref().map(|s| s.video_id.as_str()),
                        more,
                        &scroll,
                        window,
                        cx,
                    ))
                    .into_any_element()
            }
            _ => self.tail(window, cx),
        }
    }

    /// The header's canvas for what is playing, the theme and the page's width, baked when one of
    /// them changed and the bar's cover has loaded (until then, the last one stays).
    fn canvas_art(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let theme = cx.theme();
        let (bg, primary) = (theme.background.to_rgb(), theme.primary.to_rgb());
        // In steps: it is stretched over the page, and its blur hides the rest.
        let width =
            ((f32::from(window.viewport_size().width) - SIDEBAR) / 128.).round().max(4.) * 128.;
        let id = self.song.as_ref().map(|s| (s.video_id.clone(), s.thumbnail.clone()));
        let colours = [bg.r, bg.g, bg.b, primary.r, primary.g, primary.b].map(f32::to_bits);
        let key = motion::hash((&id, width as u32, colours));
        if self.hero.as_ref().is_none_or(|(k, _)| *k != key) {
            let cover = match &self.song {
                Some(s) => motion::resolve(&cover_src(s, 120), window, cx),
                None => Some(None),
            };
            if let Some(cover) = cover {
                let art = hero(cover.and_then(|c| room::rgba(&c)).as_ref(), bg, primary, width);
                if let Some((_, old)) = self.hero.replace((key, art)) {
                    if let Some(older) = self.spent.replace(old) {
                        let _ = window.drop_image(older);
                    }
                }
            }
        }
        self.hero.as_ref().map(|(_, a)| a.clone())
    }
}

impl Render for HomePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().background;
        // The shelves drawn below say where their fades are; the pinned header says what it covers.
        hover::FADES.take();
        hover::uncover();
        if let Some(b) = self.list.bounds_for_item(0) {
            self.head_h = b.size.height;
        }
        if let Some(b) = self.list.bounds_for_item(1).filter(|_| !self.stuck) {
            self.chips_h = b.size.height;
        }
        let off = -self.list.scroll_px_offset_for_scrollbar().y;
        self.stuck = self.head_h > px(0.) && off >= self.head_h;
        // Its background fades in as it pins and out as it lets go (`transition-colors`).
        let ease = motion::hover_curve();
        let ms = Duration::from_millis;
        self.fill = motion::follow("home-pin", self.stuck, ms(200), ease, false, window, cx);
        // Past the first 400px: the way back up shows (drawn by the shell, above the hovers).
        let far = off > px(400.);
        if self.up.read(cx).on != far {
            let up = self.up.clone();
            cx.defer(move |cx| {
                up.update(cx, |u, cx| {
                    u.on = far;
                    cx.notify();
                })
            });
        }

        let art = self.canvas_art(window, cx);
        let at_top = self.list.clone();
        // Behind the list, scrolled with it: the list builds only what shows, and the canvas runs on
        // under the chips and the first shelf after the header has gone.
        let backdrop = canvas(
            |_, _, _| {},
            move |b, _, window, _| {
                let top = b.origin.y + at_top.scroll_px_offset_for_scrollbar().y;
                let at = Bounds::new(point(b.origin.x, top), size(b.size.width, px(HERO_H)));
                let art = art.filter(|_| at.bottom() > b.origin.y);
                if let Some(art) = &art {
                    // Clipped to the art's box, not the page: `room::stretch` draws a texel past
                    // the box on every side to cut the picture's own edges off, and over the page
                    // that margin showed as a line of the atlas's next picture under the header.
                    room::stretch(window, at.intersect(&b), at, art.clone());
                }
                hover::BACKDROP.set(art.map(|a| (a, at)).into_iter().collect());
            },
        )
        .absolute()
        .size_full();

        let pinned = self.stuck.then(|| {
            // Under it, a short fade instead of a rule.
            let fade = linear_gradient(
                180.,
                linear_color_stop(bg, 0.),
                linear_color_stop(bg.opacity(0.), 1.),
            );
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .child(
                    // Says where the list runs under the header, so no copy is drawn over it.
                    canvas(|b, _, _| hover::cover(b), |_, _, _, _| {})
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                )
                .child(self.chip_row(cx))
                .child(div().absolute().left_0().right_0().top(relative(1.)).h_5().bg(fade))
        });
        div()
            .size_full()
            .relative()
            .child(backdrop)
            .child(
                list(
                    self.list.clone(),
                    cx.processor(|this, ix, window, cx| this.row(ix, window, cx)),
                )
                .size_full(),
            )
            .children(pinned)
    }
}

/// Home's way back to the top, a primary circle at the page's bottom right that fades in once the
/// page is 400px down. Its own view, drawn by the shell above the hover layer: in the page, a lit
/// card's copy covered it.
pub struct BackToTop {
    list: ListState,
    page: gpui::WeakEntity<HomePage>,
    on: bool,
}

impl Render for BackToTop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = motion::follow(
            "home-up",
            self.on,
            Duration::from_millis(150),
            Easing::Linear,
            false,
            window,
            cx,
        );
        let (list, page) = (self.list.clone(), self.page.clone());
        div().absolute().right_6().bottom_6().when(shown > 0., |d| {
            d.occlude().opacity(shown).child(
                button("home-up")
                    .primary()
                    .icon(Icon::new(Hi("ArrowUpBigIcon")))
                    .with_size(px(20. / 0.75))
                    .size(px(44.))
                    .rounded_full()
                    .shadow_lg()
                    .tooltip(t("a11y.back_to_top"))
                    .on_click(move |_, _, cx| {
                        // shortcut: jumps; the web scrolls there smoothly. Animate the list's
                        // offset if it reads as abrupt.
                        list.scroll_to(ListOffset::default());
                        let _ = page.update(cx, |_, cx| cx.notify());
                    }),
            )
        })
    }
}

/// `HomeHero.svelte`'s canvas as one opaque picture over `bg` for a page `width` wide: the cover at
/// 70%, blurred as `blur-2xl` blurs it at that width (with none, the primary as a 20% wash from the
/// top left), under the fades back to the background, downwards and from the left. Stretched over
/// the page; small, since nothing in it is sharp.
fn hero(cover: Option<&RgbaImage>, bg: Rgba, primary: Rgba, width: f32) -> Arc<RenderImage> {
    const W: u32 = 192;
    const SIDE: u32 = 96;
    let h = ((W as f32 * HERO_H / width).round() as u32).clamp(24, 192);
    let n = SIDE as usize;
    // object-cover at 110%: the cover is drawn this many px across.
    let shown = 1.1 * width.max(HERO_ART);
    let art = cover.map(|c| {
        let mut px = room::floats(&image::imageops::resize(c, SIDE, SIDE, FilterType::Triangle));
        room::blur(&mut px, n, (40. * n as f32 / shown).round().max(1.) as usize);
        px
    });
    let rgb = |c: Rgba| [c.r * 255., c.g * 255., c.b * 255.];
    let (back, prim) = (rgb(bg), rgb(primary));
    let over = room::over;
    room::render(W, h, |i| {
        let x = ((i as u32 % W) as f32 + 0.5) / W as f32 * width;
        let y = ((i as u32 / W) as f32 + 0.5) / h as f32 * HERO_H;
        let mut c = back;
        if y < HERO_ART {
            match &art {
                Some(px) => {
                    let to = |d: f32, mid: f32| ((d - mid) / shown + 0.5) * n as f32 - 0.5;
                    over(&mut c, room::sample(px, n, to(x, width / 2.), to(y, HERO_ART / 2.)), 0.7);
                }
                None => {
                    // radial-gradient(90% 75% at 10% 0%, primary 0%, transparent 70%), at 20%
                    let t = ((x - 0.1 * width) / (0.9 * width)).hypot(y / (0.75 * HERO_ART));
                    over(&mut c, prim, 0.2 * (1. - t / 0.7).max(0.));
                }
            }
        }
        // from-background/25 via-background/70 to-background to-85%
        let v = y / HERO_H;
        let down = if v < 0.5 { 0.25 + 0.9 * v } else { (0.7 + 0.3 * (v - 0.5) / 0.35).min(1.) };
        over(&mut c, back, down);
        // from-background/60 via-background/15 to-transparent, left to right
        let u = x / width;
        let left = if u < 0.5 { 0.6 - 0.9 * u } else { 0.3 * (1. - u) };
        over(&mut c, back, left);
        [c[0], c[1], c[2], 255.]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(img: &RenderImage, x: u32, y: u32) -> [u8; 4] {
        let w = img.size(0).width.0 as u32;
        let b = img.as_bytes(0).unwrap();
        let i = ((y * w + x) * 4) as usize;
        [b[i], b[i + 1], b[i + 2], b[i + 3]]
    }

    #[test]
    fn the_header_canvas_fades_to_the_background() {
        let bg = Rgba { r: 0.1, g: 0.1, b: 0.1, a: 1. };
        let red = Rgba { r: 1., g: 0., b: 0., a: 1. };
        let cover = RgbaImage::from_pixel(32, 32, image::Rgba([0, 0, 255, 255]));
        for cover in [None, Some(&cover)] {
            let art = hero(cover, bg, red, 1280.);
            let h = art.size(0).height.0 as u32;
            // Its last rows are the page's own colour, so it ends without a line (BGRA).
            assert_eq!(px(&art, 100, h - 1), [26, 26, 26, 255]);
            // Near the top it carries the light: the cover's blue, or the primary's red.
            let top = px(&art, 40, 1);
            assert!(if cover.is_some() { top[0] > 60 } else { top[2] > 34 }, "{top:?}");
        }
    }
}
