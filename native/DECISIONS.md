# The native app's decisions

The native app (`native/`, package `limusic-native`) and the shared
engine (`crates/core`) under it. This file is the decision record: what was chosen, why, and what
it binds. What is built and what is left is [PARITY.md](PARITY.md); the rules a screen follows,
with the helpers to use, are [SCREENS.md](SCREENS.md). Read that one first: it points back here
only when a rule needs its why.

Some entries cite measurements taken with a probe harness that is not in the repo yet (a headless
Hyprland output and a frame-time probe). The numbers stand as recorded; `LIMUSIC_FRAME_PROBE=1`
(D6) is the part anyone can run.

Milestone names come from the original plan: M1 was search and playback, M2 the player bar, now
playing, lyrics and queue, M3 Home, Library, the detail pages and Settings. "Step 5" was the last
step of moving onto GPUI Kit's controls (M3's gaps), Phase 4 the first resource comparison, and
Phase 5 a beta, which waits for parity (D36); preview releases that update themselves came before
it (D86).

## Adding a decision

Add one when a later contributor would build the wrong thing without knowing it:

- a library, crate, version pin or dependency picked or dropped;
- an architecture rule (how views are split, cached, themed, animated, how state flows);
- a convention every screen follows (where a kind of component comes from, how strings, icons,
  colours, fonts, motion are done);
- a scope call by the maintainer (in or out of a milestone, rejected ideas);
- anything that reverses an earlier entry here.

Not here: one screen's padding, a bug fix, a refactor inside one file. Those go in the PR.

A decision that binds every screen (a convention, a helper to use, a trap) also gets its line in
SCREENS.md, in the same PR.

Format: a numbered entry, newest at the bottom, dated, with **Decision**, **Why** and **Binds**
(what it means for the next piece of work). Never delete an entry: an overturned one gets
`Superseded by D<n> (date)` under its title, and the new entry says what changed. Keep each one
short. When the maintainer made the call, say so. Two PRs that both add an entry at the bottom
conflict: keep both and renumber the later one.

## Decisions

### D1. A second app on GPUI over a shared engine, not a piece-by-piece swap (2026-11-21, maintainer 2026-12-01)
The Tauri app ended with 1.6.0 and this is the only app (D139, 2026-12-23).
**Decision:** build a native GPUI front-end next to the Tauri app, on one engine crate. It ships as
an opt-in beta and grows until the Tauri window can go.
**Why:** measured against the Tauri app: about 2.5x less memory (the WebKit web process is most of
it) and 2-4x less CPU on scroll, hover and idle. GPUI cannot live inside the Tauri window on Linux
(WebKitGTK needs a GTK window) and the two cannot share a process (both own the main event loop).
The maintainer adds: per-webview inconsistencies, animation limits, WebView2 shown as a separate group
in Windows Task Manager (#678).
**Binds:** the Tauri app keeps behaving identically at every commit on the branch. Engine logic
belongs in `crates/core`, never copied into `native/`.

### D2. One engine crate with a `Frontend` trait (2026-11-21)
**Decision:** `crates/core` (`limusic-core`) holds the orchestrator, state and queue, db, session,
lyrics, local files, integrations, media keys, the startup sequence (`boot.rs`). A front-end
implements `host::Frontend` (events as name + JSON, plus a few hooks); Tauri forwards to
`app.emit` with byte-identical payloads.
**Why:** the smallest change that keeps the Svelte UI untouched while a second UI listens to the
same events.
**Binds:** logic a Tauri command holds that both apps need moves into core and the command calls it
(`pages.rs` is the pattern: library, playlist, album builders). The native app reads the same
events the web UI does.

### D3. The cipher runs on V8 in-process; the native app has no webview (2026-12-02)
**Decision:** signature and `n` deciphering run in a deno_core isolate on its own thread
(`cipher/v8js.rs`), started under the `v8-root` thread that initialised V8. The Tauri app keeps the
webview path selectable (`LIMUSIC_CIPHER=v8`); the native app uses V8 only.
**Why:** no GPUI build can play YouTube otherwise, and on Windows a webview would bring WebView2
back (#678). Isolates must live on descendants of the V8 init thread (#133, PKU CPUs).
**Binds:** never start a V8 isolate on another thread; flip the Tauri default only after the
maintainer's say.

### D4. `native/` is its own workspace and lockfile, GPUI pinned exactly (2026-12-02)
Engine amended by D81 (2026-12-14).
**Decision:** `gpui-pre =0.3.12` (wayland + x11 on Linux), `gpui-component =0.9.1`,
`gpui-base =0.9.1`. Own `[workspace]`, lockfile seeded from the app's, builds into `../target`.
**Why:** in the app's workspace GPUI moved about 35 packages the Tauri app also builds. GPUI breaks
between releases.
**Binds:** bump on purpose, never as a side effect. Without the wayland/x11 features Linux runs
headless with no window and no error.

### D5. Same profile as the Tauri app, never both at once (2026-12-02)
**Decision:** same data dir (`com.limusic.desktop`), SQLite, accounts; the native app claims the
Tauri app's single-instance name, so a second launch of either raises the running one.
`LIMUSIC_MULTI` lifts it for testing.
**Why:** a user switches apps and keeps library, queue and sign-in.
**Binds:** a setting both apps should share lives in SQLite. A setting the web UI keeps in the
webview's localStorage (theme, appearance switches) cannot be read here: the native app keeps its
own under a `native_` key (`native_theme`, `native_mode`). MPRIS name collides too.

### D6. How views are built: cached regions, animation in small views (2026-11-21, measured)
**Decision:** every stable region (sidebar, page, queue, side panels, bar) is its own entity drawn
through `AnyView::cached`, notified only when its own state changes, its root `size_full()`.
Anything that animates is its own small view. Long lists use `uniform_list` or `list`.
**Why:** any animation re-renders its whole view every frame; one equalizer over an uncached grid
cost 55% of a core. A cached view lays out as its own root, so 100% heights need a sized root.
**Binds:** every new screen and every new effect. Measure an effect before keeping it (the M2 frame
probe: frame gap p50/p95 and render time).

### D7. Look and strings come from the web UI's own files (2026-12-02)
The files moved into this app's own folders: `theme.css`, `locales/` (D139, 2026-12-23).
Its last "Binds" sentence (theme change rebuilds every view) is superseded by D13 (2026-12-02).
**Decision:** colors, radius and fonts are read out of `ui/src/routes/layout.css` at build time
(presets in cascade order: `:root`, `.dark`, `.theme-X`, `.dark.theme-X`); fonts are static TTFs
cut from the `@fontsource` packages (`native/fonts.py`); strings go through `t()` over the same
catalogs (`ui/src/lib/locales`), language names from `locales/index.ts`; icons are HugeIcons
exported to SVG (`native/icons.mjs`), and gpui-component's own icon paths alias to HugeIcons.
In the native theme, `colors.accent` is the web UI's 10% hover wash (`bg-accent/10`).
**Why:** the Tauri app is the design spec and one place to change a color or a word. Tests hold the
catalog list to index.ts and every key the native code names to en.json.
**Binds:** never a color literal, a hardcoded string or another icon set in `native/`. A language or
theme change rebuilds every view (`replace_root`), since cached views keep what they drew.

### D8. GPUI Kit for every standard control; the app's own surfaces on gpui-base (2026-12-02, maintainer)
**Decision:** `gpui-component` is GPUI Kit (gpui-kit.com, longbridge/gpui-kit), the
shadcn/ui-based component layer, already the pinned dependency. Every standard control comes from
it: buttons and their variants, tabs, dialogs, settings pages (`setting`), switches, radios,
selects, menus, popovers, toasts (`notification`), tooltips, sliders, skeletons, spinners, the
titlebar. They are styled once through the kit's theme, never per screen. The app's own surfaces
(cards, shelves, song rows, the player bar, the now-playing view, lyrics) are built in `native/`
on `gpui-base` primitives, with the Tauri components as the spec; the Tauri app builds those
itself too.
**Why:** M3 hand-built tabs, pills, pickers and the Settings dialog, and they came out
inconsistent. Hand-built controls cost tokens to make and more to make look right, and still
trail the Tauri app. The kit is maintained upstream and ships in Longbridge's commercial app.
**Binds:** before building any control, look for it in the kit (`gpui-component/src/*`, docs at
gpui-kit.com/component). A kit control that looks off is fixed in the theme, once. Small
differences from shadcn-svelte's sizes are accepted; effort goes to the app's own surfaces.

### D9. One motion module, and the effects WebKit cost us come back (2026-12-02, maintainer direction)
**Decision:** durations, easing curves and the few named transitions (hover fade, crossfade, slide,
lyric line scale) live in one module every view uses. The aim is to look better than the Tauri
app: effects cut there for WebKitGTK's cost (hover fades, cover crossfades, smooth scrolling,
lyric scaling, a blurred-cover room, artwork palettes) are back on the table here.
**Why:** GPUI draws on the GPU; WebKitGTK spends about 6x Chromium's time on style and layout
(`docs/UI-PERFORMANCE.md` in the history). The maintainer wants the freedom used.
**Binds:** D6 still holds for each effect: its own small view, measured before it stays. Order of
work proposed (maintainer to confirm): swap hand-built controls for the kit's, fill M3's gaps, add the
motion module and do a motion pass, then the effects the Tauri app cannot afford.

### D10. Settings on the kit's Settings; the sidebar and the player bar's ranges stay ours (2026-12-02, maintainer; Settings part overturned by D49)
**Decision:** Settings becomes the kit's `setting::Settings` (a page list with its own search, the
kit's group look) inside a kit `Dialog`. The sidebar's nav items (the web UI's lit left bar) and
the seek and volume ranges (`widgets::range` on gpui-base) stay hand-built.
**Why:** the kit's Settings matches the web dialog's tabs and brings search (#624) for free. The
sidebar item and the range are the app's own design, not a standard control.
**Binds:** new settings rows are kit `SettingItem`s, never hand-built rows. Order of work, maintainer
confirmed: theme, buttons, tabs (done), then Settings, M3's gaps on the kit, motion, titlebar.

### D11. The theme reaches the kit through its theme file; one ghost button (2026-12-02)
**Decision:** `theme::apply` builds a `ThemeConfig` from layout.css and calls
`Theme::apply_config`; it never sets `theme.colors` fields one by one. shadcn's mappings (tab
track `muted`, switch `input`, overlay black/80, `primary/80` and `secondary/80` hovers) are set
there. Every ghost icon button is `widgets::ghost` (no fill, `muted` hover), and every icon button
goes through `widgets::icon_button` (a kit `Button`).
**Why:** kit controls read a second, derived color layer (`theme.tokens`, button hovers, tab bars,
switches). Setting `theme.colors` moved only the base colors, so every kit control kept the kit's
grey defaults: the root of M3's off-looking controls. The kit's own ghost hovers with `accent`,
which here is the rows' and menus' tinted wash (`bg-accent/10`), far fainter than shadcn's ghost.
**Binds:** a kit control that looks off gets its color in `theme::apply`'s config list, once. The
kit draws a button's icon at 3/4 of the button's size: `icon_button` asks for `icon_px / 0.75`
and sets the box back, so use it rather than sizing a kit `Button` icon by hand.

### D12. Motion is the kit's motion tokens plus our named transitions (2026-12-02, refines D9)
**Decision:** D9's "one motion module" is the kit's `theme.motion` (`MotionTokens`: durations,
enter/exit/move easings, springs) set from the web UI's values in `theme::apply`, plus a small
module for the app's own named transitions (lyric glide, cover crossfade, hover fade) on
gpui-base's `transition` / `spring` / `animate_keyframes`, reading those tokens. No motion system of
our own.
**Why:** the kit already animates its controls from those tokens (the TabBar's sliding indicator,
dialog entrance, switch), and gpui-base handles reduced motion. A parallel system would drift.
**Binds:** the motion pass (after Settings and the gaps) starts by setting `theme.motion`.

### D13. A theme repaints; only a language rebuilds, in place (2026-12-02, maintainer report)
**Decision:** a theme or light/dark change only calls `theme::apply`: the kit's `Theme::update`
refreshes every window, and a refresh makes `AnyView::cached` views draw again. A language change
rebuilds the Shell in place (`*self = Shell::new(..)`), never `replace_root`.
**Why:** the maintainer saw Home reload behind Settings on a theme change: the rebuild made Home anew and
it fetched its shelves again. A language still needs the rebuild (placeholders stored at creation,
and YouTube answers in the new language, so reloading Home is right). Replacing the root would
close the kit's dialogs.
**Binds:** no view keeps a color in its fields; read the theme in `render`. Subscriptions a Shell
makes are held in its `_subs`, so the old ones drop with it.

### D14. Design, motion and UX are the native app's weak side; the bar is the Tauri app or better (2026-12-02, maintainer)
**Decision:** the maintainer's verdict after step 5's second check: features work, but the design,
the animations and the UX in general are far behind the Tauri app and need a lot of attention.
Parity in what the app does is not the finish line; the native app has to look and feel at least
as good as the Tauri one, and better where GPUI allows it (D9).
**Why:** a user switching apps judges by feel first. So far the work went to function (M1 to M3,
the kit swap, the gaps), and the look got the leftovers: kit defaults (toasts the maintainer will
redesign), no hover fades, no cover crossfades, no page or panel transitions, no smooth scroll,
no LimusicLoader, no custom titlebar.
**Binds:** design and motion get their own passes with real time, not a line at the end of a
feature. A screen or control is not done when it works: compare it with the Tauri app's (spacing,
type, hover and press states, transitions, empty and loading states) and name every visible
difference in the report. After step 5, the next work is the motion pass (D12) and a design pass
over every screen, before new features, unless the maintainer reorders it.

### D15. Loading is a skeleton of the page, never a spinner (2026-12-02, maintainer)
**Decision:** a page or list that is loading shows the kit's `Skeleton` in its own shape
(`ui/skeleton.rs`: shelves, grid, rows, a detail header with rows). A generic spinner was tried on
the album page and rejected by the maintainer ("does not make any sense").
**Why:** the shape tells the user what is coming and the page does not jump when it lands.
**Binds:** new screens add their skeleton shape to `skeleton.rs`. If a loader is ever wanted, it is
the Limusic logo loader (the web's LimusicLoader), not the kit's spinner.

### D16. Errors and confirmations are kit toasts, through one runner (2026-12-02)
**Decision:** toasts go through `ui/toast.rs` (`error` / `success` / `info` over the kit's
`push_notification`, deferred out of the window update; `error` turns network failures into the
web's one offline sentence). An action that can fail runs through `nav::try_run`: its job returns
`Ok(Some(msg))` for a success toast, `Err` for an error toast.
**Why:** one place for the web UI's toast behaviour; click handlers cannot push a notification on
the window they are updating.
**Binds:** never a hand-built toast or a silent failure; a new action uses `try_run`. The look is
the kit's default for now; the maintainer will redesign it (D14).

### D17. YouTube writes live in core `writes.rs`; native likes read the index, never crawl (2026-12-02)
**Decision:** rate, add to playlist (YouTube and local), the login and editable checks moved from
the Tauri commands into `crates/core/src/writes.rs`, bodies unchanged; both apps call them. The
native rating is: now-playing rating, then this window's override, then the row's, then the
Liked Music index already in SQLite (read only).
**Why:** D2. Crawling Liked Music from the native app would add YouTube traffic the Tauri app
already pays for.
**Binds:** the next write (dislike, follow, edit playlist) moves into `writes.rs` the same way. The
native app never starts a playlist-index crawl of its own.

### D18. Covers from disk are decoded at the size they are drawn (2026-12-02)
Extended by D51 (2026-12-04): web art no longer keeps GPUI's own loader as is, every picture loads
through `ui/covers.rs`.
**Decision:** a thumbnail that is an absolute path (local music art) loads through
`widgets::DiskCover`, a GPUI `Asset` that decodes the file and crops it to the size the caller
asks for; web art keeps GPUI's own loader with Google's sized URLs. Every cover goes through
`widgets::cover` / `cover_src`.
**Why:** the scan keeps local art as the full-size picture (often 1000 to 3000 px, megabytes once
decoded), and GPUI's image cache never lets go of what it loads: a local albums grid at full size
would hold hundreds of MB.
**Binds:** never `img(path)` a file from disk directly; ask `cover_src` with the drawn size.

### D19. A page that fails to load shows the error state, never a bare line (2026-12-02)
**Decision:** a page or tab whose load failed shows `widgets::error_state` (the web's
ErrorState: offline vs generic title, the message, Try again). Actions keep D16's toasts.
**Why:** a bare grey line gave the user no way out but leaving and coming back.
**Binds:** new pages use it; Home and the detail pages still show plain text and move over in the
design pass (D14).

### D20. List rows take the list's width; tabs with icons go through `icon_tab` (2026-12-02, maintainer report)
**Decision:** the root of every row a `uniform_list` or `list` draws sets `w_full()`. A kit tab
that shows an icon is `widgets::icon_tab` (icon and label as the tab's children), never
`Tab::icon()`.
**Why:** a list lays each row out as its own root, and a flex row with no width shrinks to its
text: the queue's long titles ran past the panel and hid the ⋯. The kit's `Tab::icon()` makes an
icon-only tab and silently drops the label, which left the Library and player tabs as bare icons.
**Binds:** every new list row and every tab bar.

### D21. Whoever builds a screen looks at it next to the Tauri one (2026-12-02, maintainer)
**Decision:** before a screen is called done, its builder launches the native app on a throwaway
profile, drives it to the exact screen and state, and captures it; the Tauri app's screen is
captured the same way when the Svelte source does not settle a question.
**Why:** built without seeing what it drew, a screen comes out generic, and that is how the first
screens looked.
**Binds:** one cropped capture per screen or state, only the region in question, in the PR. Never
on your everyday profile (D5); stop test instances by their PID. The maintainer gives the final
look in the app.

### D22. The motion foundation: the web's timings, named transitions, what GPUI can and cannot move (2026-12-02, maintainer: "whatever you recommend goes in")
**Decision:** `theme::apply` sets the kit's motion tokens from the web: fast 150 / normal 220 /
slow 320 ms, `cubicOut` (0.33, 1, 0.68, 1) for enter and exit both (Svelte runs an outro as
`1 - cubicOut(t)`, so leaving decelerates too), move (0.2, 0, 0, 1); the kit's springs stay.
`ui/motion.rs` holds the app's transitions: `Hover` / `hovered` (150 ms, Tailwind's 0.4-0-0.2-1),
`follow` (0..1 toward a bool, CSS-like reversal), `arrive` (0..1 since a key changed; the first
sample is done), `crossfade` (starts once the next cover has decoded), `smooth_wheel` (one capture
listener for the window: a wheel notch becomes pixel steps, one a frame (D198), about 180 ms,
touchpads untouched), `mix` for colour fades, `reveal` for things that show on hover. The maintainer
took every recommendation: page switch = fade plus 8px rise, the card cover zoom comes back, kit
buttons keep their instant hover.
**Why:** one source of timing; GPUI draws on the GPU, so effects WebKit could not afford come back.
**Binds:** GPUI moves only layout and opacity; transforms exist for SVG only (icons, the heart
pop) and the content mask is a rectangle, so nothing can be zoomed inside a rounded clip: the card
"zoom" grows the whole cover (shadow with it) into the card's padding. Kit buttons own their
pressed and hover styles (they overwrite `.active()` in render), so no 1px press nudge on them.
The titlebar is the kit's `TitleBar` (36px, `title_bar` = background, border at 60%), showing
"Limusic" in the middle as the web does, the kit's window buttons only under client decorations.
Reduced motion: `follow(.., moves: true)` and `motion::still` jump spatial movement, fades keep
their timing.

### D23. An animation re-renders every view above it; measure with the frame probe (2026-12-02, measured)
Its remedy (cached sub-views inside a page) corrected by D42 (2026-12-03).
**Decision:** GPUI marks every ancestor of a dirty view dirty, and a view also redraws when any
entity it read during its last render notifies. So a hover fade on a card redraws the page it sits
in, and that page's non-cached content, on every frame of the fade. Measured with
`LIMUSIC_FRAME_PROBE=1` (dev and release about the same): the Shell alone draws in 1.6 ms; the
Library Local page redraws in about 7 ms of prepaint (cached views render and lay out in
prepaint), kit controls (tabs, input, buttons) being the dearest elements. Accepted for now: it
holds 60 fps on the dev machine.
**Why:** D6's "animation in small views" only helps when the views above are cheap; GPUI has no
paint-only animation and no way to redraw without dirtying a view.
**Binds:** before calling a screen done, sweep its hover surfaces with the probe. If a page goes
past about 4 ms, move its fixed-height regions (a shelf, a header row) into cached sub-views
(their size must be known: a cached view lays out as its own root) and notify them explicitly
on real state changes; hover frames then redraw only the page shell and one region. Measuring
harness: a headless Hyprland output, so nobody's screens are touched (not in the repo yet; its
frames come every 40-50 ms on GLES, so read draw costs from it, never frame gaps).

### D24. Hovers are drawn by a layer above the page; pages never animate inside themselves (2026-12-02, measured, maintainer's report)
Refines D6 and D23.
**Decision:** a cached view that misses its cache redraws its whole subtree, cached children
included (GPUI 0.3.12 sets `refreshing` under it), and an animation redraws every view above it.
So nothing that animates on a pointer lives inside a page. `ui/hover.rs` is a layer between the
page and the panels: a card reports its bounds and clip on hover, and the layer draws an opaque,
inert copy of it (`cards::face` with a `Look`) that fades, leans and shows its buttons, then drops
it once it has faded back to rest. The real buttons stay in the page's card at opacity 0 (still
hit-testable), so clicks, tooltips and the ⋯ menu belong to the page and outlive the hover. The
sidebar is its own cached view for the same reason (the shell is above every animation).
**Why:** the maintainer found the card hover choppy; Home measured 11-15 ms per hover frame inside the
page, 3.4 ms through the layer. Making each card a cached view did nothing (see D23's mechanism).
**Binds:** every repeated hover surface goes through the layer (`hover::report` with a `Draw`),
its face drawn by one function for rest and lit; cards and song rows do (2026-12-02). The resting
surface holds no kit control and no `.hover()` style (either redraws the page when crossed): its
buttons are bare hit areas, a ⋯ is `hover::menu_spot` (opens the surface's own context menu). A
page never reads the layer's entity while it draws (`SHOWN` thread local instead). Still redrawing
their page when crossed: kit widgets placed in pages (Home chips, tab bars, Play/Shuffle pills,
filter inputs), once per crossing; queue rows animate inside the small QueueList view, which is
fine. The copy is
opaque on `background`, so a surface whose page has another colour behind it (a hero wash) needs
that colour in its face. A view that sits above animations and costs more than about 0.5 ms (the
sidebar, a long titlebar) is its own cached view. Probe every hover surface before calling it done.

### D25. Hover motion is fades and in-picture zoom only; copies are pinned in the frame (2026-12-02, measured on the maintainer's recording; corrects D22, D23, D24)
**Decision:** nothing on a hover moves or resizes as an element. GPUI rounds every quad, image and
SVG to whole device pixels (`Window::snap_bounds`), so a few pixels of travel is a few visible
jumps: the maintainer's third recording shows the 4% cover lean's edge stepping 9, 8, 7, 6 px, each
held 3 to 6 frames at 75 Hz, while the app presented about 75 fps (3% of mid-fade frames
repeated). That stepping, not frame rate, is why three rounds of cutting draw cost did not help.
The card's picture zooms 105% inside its fixed rounded frame by painting it with
`window.paint_image(frame, grown_bounds, ..)` (`widgets::zoomed_cover`): the visible sub-tile is
picked in texels, about a third of a pixel at 400 px drawn at 144, so it reads as smooth. The
frame's shadow fades (300 ms), the play button only fades (200 ms), as the web's MediaCard does.
The hover layer is no longer a cached view; each copy is a `Pinned` element that moves at prepaint
to where its surface was laid out in the same frame (the page prepaints first and writes `PINS`),
so a lit card no longer trails its row by a frame on every scroll step (seen in burst captures).
**Corrections:** D22's "nothing can be zoomed inside a rounded clip" is wrong: an image painted
larger than its bounds is clipped and rounded by `paint_image` itself. D23/D24's harness note is
wrong about why its frames came every 40-50 ms: the probe window sits unfocused on a silent
workspace, and GPUI throttles inactive windows to 30 fps (`WindowOptions::inactive_frame_interval`).
A trivial GPUI app there runs at 27 fps unfocused and 75 fps with that limit off; vkcube runs at
the output's rate. With the limit off for the probe (a temporary option) the headless output at
1920x1080@75 paces like the maintainer's monitor: card sweeps held 150 frames per 2 s, gaps under
18 ms, also with 700 Hz synthetic pointer moves (each dispatch 145-190 us).
**Binds:** hover and other short effects move by opacity, colour or in-picture zoom; travel under
about 8 px is not done as layout. A probe run that judges frame pacing sets
`inactive_frame_interval: None` on its window first.

### D26. Above the page, hovers fade in place; a page builds only what shows (2026-12-02, measured)
Refines D24.
**Decision:** surfaces drawn above the page (the queue and lyrics panels, the now-playing tabs,
dialogs such as the playlist picker) fade their hovers in place in their own small view
(`motion::hovered`), since the hover layer sits under them. Queue rows are `tracks::row_face`
faded in place, the same face as a page's song row. Side panels `occlude()` the page under them.
A page builds only what is on screen: a card grid is one list item per row of cards
(`cards::grid_row`, columns from the window's width), a shelf builds the cards its scroll shows
plus one each side (`cards::shelf` with a `ScrollHandle` per shelf), and a long list in a small
view is a `uniform_list` (the picker).
**Why:** measured at 75 Hz on the probe: queue rows about 3 ms per hover frame, lyric lines
4.3/5.0 ms, the picker 9.5 ms p95 with every row built and 5.5 ms windowed; Library Local scrolls
at 4-5 ms a frame with 606 albums as with 66. GPUI counts every hitbox under the pointer as hovered
unless one blocks, so cards under a panel were lit unseen. Every scroll step re-renders the page
(a scroller notifies its view), so what each list item builds is what scrolling costs.
**Binds:** a new grid uses `grid_row`, a new shelf passes its `ScrollHandle`, a new surface above
the page fades in place and is probed, a new floating panel occludes. When reading the probe, the
first 3-4 frames after the pointer rests run 2-3x slower (the CPU clocking up from idle under
`powersave`): judge the steady frames or a continuous sweep.

### D27. A cover never goes blank: crossfade, prefetch, and a settle inside the frame (2026-12-02, maintainer report)
**Decision:** every cover that changes with the song (the bar, the now-playing stage) goes through
`motion::crossfade`: the old picture stays until the new one has decoded, then the new one fades
over it (bar 250 ms, stage the web's 360 ms cubicOut). It takes the cover's sizes sharpest first,
so the stage shows the bar's 120 until its 720 lands (or when Google has no 720), and local art
through `cover_src`. The next song's cover is prefetched (`motion::prefetch`): the 120 always, the
720 only while the now-playing view is open. The stage's settle is the web's `in:scale` from 96%
turned inside out: the picture zooms from 104% to 100% inside its fixed frame as it fades in.
**Why:** the maintainer saw the next cover blank for one or two seconds on every song change: a plain
`img` shows nothing until its download ends. A picture smaller than its frame would have its edges
snapped to whole pixels and step (D25); zoomed inside the frame it moves by a fraction of a pixel
(checked frame by frame at 8x slow: frame edge fixed, picture settles).
**Binds:** never draw a cover that changes in place with a bare `img`; use `crossfade`. A view's
observer notifies only when what that view draws changed: the sidebar notified on every position
tick and redrew 4 times a second at 12 ms (40 playlists); it now notifies when playback starts or
stops, and a tick redraws only the bar (about 1 ms).

### D28. A scaled SVG gets soft edges; effects over a cached view draw above it; held copies (2026-12-02, measured)
Refines D24, D25.
**Decision:** a transform on an SVG (`Svg::with_transformation`, the kit's `Icon::transform`,
`window.paint_svg` with a matrix) is the only way GPUI scales without snapping, but GPUI rasterizes
an SVG at twice its size and the GPU samples it at pixel centres, so its edges, a third of a pixel
wide, cross each pixel in a jump: at 8x slow the flash plate's edge held 10 frames on a pixel, then
moved in 3 or 4. So anything that scales is drawn soft while it scales: `soft/icons/<Name>.svg`
(front.rs `soften`, a 0.4-unit blur) for icons, a one-pixel gradient edge for shapes (the flash's
plate). Measured after: the edge moves on every captured frame. The bar's heart pops through
`Icon::transform` on the soft icon (crisp again at rest), counted by `Ratings::pops`, which only a
like set in this window bumps (never YouTube's reported rating). The stage click's play/pause flash
is `now::Flash`, a small view the shell draws over the now-playing view (the stage writes the
cover's bounds into a cell at prepaint; reading the flash's entity in NowPlaying's render would
redraw it every frame). A card's play loader is its hover-layer copy held past the pointer
(`hover::hold`, `Look::busy`): the copy stays (at rest but for the button) until the playlist has
started, and `play_item` opens the player after the fetch, as the web does. A copy whose surface
the page laid out again without (scrolled past what the list builds) is not drawn until the
surface comes back (`Pin::gone`). The loader is paths (`motion::loader`, note read from
LogoMark.svelte), which GPUI places to a fraction of a pixel.
**Why:** the maintainer's bar (D25) is no visible step; draw cost stays off the page: heart pop 1.3 ms
a frame, flash 2.2 to 2.5 ms, loader 1.0 to 3.5 ms, all at 75 fps on the headless output.
**Binds:** a new scale effect uses a soft raster (or a path), and is checked frame by frame at
slow speed by edge position, not by total ink (ink hid the steps). An effect over a cached view
is drawn above it by its own view. A surface that must stay lit past the pointer goes through
`hover::hold`.

### D29. Something shown on hover fades by opacity, never `invisible()`; a group-hovered element has an id (2026-12-02, maintainer report)
**Decision:** an element that a hover reveals is drawn at opacity 0 and lit by `hover` or
`group_hover`, never hidden with `invisible()` / `visible()`. An element styled through
`group_hover` carries an `.id()`.
**Why:** GPUI skips the listeners of a `Visibility::Hidden` element (div.rs paint returns before
registering them) and drops group-hover styles while any drag is on. The slider thumbs were
`invisible()` until hovered, so a drag started on a thumb hid it at once and its drag-move
listener vanished: the maintainer could move the seek bar and the volume only from the track. And an
element without an id keeps no hover state, so its view is never notified when the group's hover
changes (the bar's volume level never showed).
**Binds:** every hover-revealed control or label. A revealed control that is dragged also stays
shown while held (`widgets::range`'s `held`).

### D30. The now-playing view is three sibling views; stretched pictures lose their edge texel; a press that closes a menu closes nothing else (2026-12-02, measured)
Refines D24 and D28.
**Decision:** the shell lays out the now-playing view (`now::view`) from three cached views side
by side: the room (`room::Room`, the cover's light, baked on a background thread into one 160 px
opaque picture per song and theme and crossfaded over 700 ms), the picture (`NowPlaying`: the new
layout's stage or the classic cover) and the tabs (`NpColumn`). The glow behind the stage's cover
comes out of the room's bake and reaches the stage through a cell plus an explicit notify, never a
read of the room's entity. A picture drawn larger than its texture is painted with its outermost
texel cut off (`room::stretch`). A click on the view's empty space closes it only when the focus at
the release is the one at the press: a kit menu holds the focus while open and hands it back when
dismissed, and it dismisses in the capture phase, so the press still reaches the view. The two
layout switches live in `Panels` (`classic`, `untabbed`), saved as `native_classic_player` and
`native_tabbed_player`, set from Settings, Appearance.
**Why:** a cached view that misses its cache refreshes every cached view under it (D24): with the
tabs inside NowPlaying, every stage hover, heart pop, lyric line and cover settle redrew the queue
(12 ms a lyric line). Split, a stage hover costs 4.5 ms and a song change 2.8 ms a frame. GPUI
samples stretched pictures linearly and its atlas has no padding, so a picture's edge pulls in a
line of its atlas neighbour (two vertical lines down the glow's sides).
**Binds:** a region above the page that hovers or animates sits beside, never inside, a view
holding a list. A new stretched picture goes through `room::stretch`. A new "click outside closes"
surface uses the same focus check. A setting the Shell lays out by goes in `Panels`.

### D31. Every kit button shows the pointer; so does every tab (2026-12-02, maintainer report)
**Decision:** kit buttons are made with `widgets::button(id)` (a `Button` with `cursor_pointer()`),
never `Button::new`; a disabled one adds `.when(off, |b| b.cursor_default())`. Kit tabs set
`cursor_pointer()` (`icon_tab`, the settings picker, Library's views).
**Why:** the kit keeps the arrow over every button but links (`cursor_default` in its render, the
caller's style applied after it); the web gives every enabled button the pointer in one base rule
(#257). The maintainer saw the arrow over the stage's heart and menu.
**Binds:** every new button and tab bar.

### D32. Copies over a page's backdrop are painted on it; floating controls sit above the hovers; the kit's custom button colour is a fifth of itself (2026-12-02, Home)
Refines D24.
**Decision:** Home's header canvas (`HomeHero.svelte`'s blurred cover or primary wash under two
fades, baked by `home::hero` into one small opaque picture per song, theme and width step) is
drawn behind the page's list at the list's scroll offset, and the page writes where it drew it
into `hover::BACKDROP`. A hover copy that overlaps it is drawn with no opaque base of its own
(`hover::under()` in the face) over a base the layer paints: `background`, then the canvas
clipped to the copy. A control that floats over a page (Home's back to top) is its own small view
the shell draws above the hover layer, with `occlude()`. A pinned row in a `list` (Home's chips) is
an overlay outside the list plus a spacer of its height in the list, switched by the list's scroll
offset. The kit draws a `ButtonCustomVariant`'s `color` at a fifth of itself (`mix_oklab` with
transparent, 0.2), so a tinted resting fill is `.bg(..)` on the button over a transparent
variant; its `hover` and `active` are drawn as given.
**Why:** an opaque copy on `background` showed as a box on the header's light; a page's own
floating button was covered by a lit card's copy; the chips' 5% tint came out at 1%.
Shelves (maintainer's report on the first build): a row builds its cards for the window's width, never
its own last laid-out width, which after a maximize left cards out until the page redrew. A row
end's fade is painted by `hover::paint_fade` in the colour under it (4px bands sampled from the
header canvas where that runs, `background` elsewhere), and registered in `hover::FADES` (cleared
when a page draws), so the layer paints the same fade over a lit copy there. Paging is two
bordered arrow buttons at the heading's right (where YouTube Music puts them: always there, the
left one disabled at the start), gliding the row 90% of its width over 450 ms on the move curve;
the web's hover-revealed arrows over the row's ends would animate inside the page (D24).
**Binds:** a new page backdrop writes `BACKDROP` the same way and a new copied surface honours
`hover::under()`. A sideways row sizes what it builds from the window, not from its last bounds;
a fade over content goes through `paint_fade` and `FADES`. An absolutely placed canvas that is not
its parent's first child sets `top_0().left_0()`, or it sits at its static place below the
content. Measured on the headless output (release, 75 Hz): a card hover on the header
light 2.8 to 3.3 ms a frame; Home's own redraw about 2.3 ms (full-window refresh 6.7 ms against 4.5
with Home emptied: header 0.3, chips 0.8, shelves 1.2, canvas about 0); scroll 4 ms p50, so no
region of Home is cached.

### D33. Song rows are TrackRow's full form off shelves; buttons are pills; grids gap 16 (2026-12-03, Library)
**Decision:** `RowOpts.compact` is on only where the web passes `compact` (Home's song shelves;
TopResult and Forgotten favourites if built). There the length follows the artists; everywhere
else (Library, Local, search, the queue, detail pages until their columns land) the second line is
the artists only and the length has its own right-aligned slot (`min-w-[5ch]`, 34px) before the ⋯.
Every web button is `rounded-4xl`, a pill at any height: a kit button standing for one sets
`rounded_full()`; shadcn `sm` is the kit's default size plus `px_3()` (32px), shadcn's default is
`.h(px(36.)).px_3()`, and the kit's `small()` (24px) stands for neither. `.card-grid` is 16px
both ways (`cards::GRID_GAP`, the grid skeleton too); a shelf keeps 8. A band the web tints with a
blurred cover bakes it like Home's header (`library::wash` on `room::over` / `sample` / `blur`)
and paints it inside its border with `room::stretch_round` (the clip's corners, radius minus the
border).
**Why:** the native rows were the compact shelf row everywhere, the kit's `small()` buttons came out
24px rectangles beside the web's 32px pills, and the grid was a shelf's spacing.
**Binds:** new rows say `compact` only where the web does; new kit buttons follow the size map
above; a new grid uses `grid_row` and `columns`. Not decided, the maintainer's call: the kit's
segmented tabs stay a 7px rounded rectangle (the kit takes the radius from the theme's
`radius_lg`, shared with dialogs and toasts) where the web's default tabs are pills.
Settled by D34 (maintainer: patch the kit). Measured on the headless output (release, 75 Hz), Library: card and row hovers 2.2 to 2.4 ms a
frame (the page does not redraw: counted), Local scroll 3.7 to 4.3 ms p50 (p95 6 to 8 as rows
come in), a full-window redraw 5.5 ms (Local) and 5.2 (Songs), a crossing of the band's kit
controls 6.3 ms once; no region cached.

### D34. Tabs look like the web's through a patched kit; Edit home waits for the design pass (2026-12-03, maintainer)
Settles D33's open tab question.
**Decision:** the maintainer chose to patch GPUI Kit rather than accept its tabs or draw our own: the
segmented tabs become the web's default tabs (a pill bar on `muted`, pill triggers, the active one
lighter with a thin border in dark) and the underline tabs the web's `line` variant (a 2px
`foreground` line under the active tab, no full-width rule). The kit is vendored with the change
and pinned through `[patch.crates-io]`, so kit updates carry the patch over. Edit home, its dialog
and Home's own sections (Shortcuts, Jump back in, Familiar artists, Live now, Forgotten favourites)
are built after the design pass, as features, on a native store for Home's layout.
**Why:** the maintainer's bar is the Tauri app or better (D14); the kit has no per-bar radius or
underline colour (its tab radius is the theme radius dialogs and toasts use).
**Binds:** the tab patch is its own task; until it lands, tab bars stay as they are. Kit updates
check the vendored patch first. No Edit home work before every screen has had its pass.

### D35. Resource numbers come from the headless harness, frame probe off (2026-12-03, Phase 4)
**Decision:** comparisons of CPU, memory and GPU against the Tauri app run both release builds on
the headless output with the benchmark harness (not in the repo yet; same scenario, same clock, two runs
each, real GDK input into WebKit, never the maintainer's pointer). Native runs for resource numbers
leave `LIMUSIC_FRAME_PROBE` unset; frame times come from separate runs with it on.
**Why:** the frame probe's 10 ms watchdog costs about 2.4 points of a core at all times (idle read
3.3% with it, 0.9% without). Phase 4 numbers are summed up in D36.
**Binds:** any later "is native still cheaper" check reuses this harness and says which runs had
the probe on. A new timer loop in native gets the same scrutiny: idle CPU is where it shows.

### D36. No beta yet: feature parity first, then a second comparison, then the beta (2026-12-03, maintainer)
Its ban on release, updater and packaging work is superseded by D86 (2026-12-15).
Its gate (full parity, then a second comparison) is superseded by D105 (2026-12-18).
Settles the Phase 4 exit question.
**Decision:** the maintainer read the Phase 4 numbers (2026-12-03: native about half the memory,
a third of the CPU on scroll and hover at a steady 70 fps, a third while playing; only idle is
level) and called them good news, but too early for a beta. No beta packaging (Phase 5).
The work carries on in the native app itself, feature by feature, until it does everything the
Tauri app does. Then the comparison runs again, before any beta.
**Why:** the first run measured a native app still missing Home's own sections, Edit home, hover
rating, artist links and more, so it flatters native; a beta has to match the Tauri app first.
**Binds:** do not start Phase 5 or any release-workflow, updater or packaging work for native.
Pick the next feature from the Tauri app's list, as the design pass and D34 order it. At parity,
rerun the benchmark (D35: both release builds, same scenario, two runs each,
frame probe off for resources), extend the scenario to the new screens, and put both runs side by
side with the 2026-12-03 numbers. The maintainer decides on the beta after that run.

### D37. The kit's tabs are patched to the web's: default segmented = Tabs, small segmented = the segmented picker (2026-12-03)
Carries out D34.
**Decision:** GPUI Kit 0.9.1 lives in `native/vendor/gpui-component`, pinned by
`[patch.crates-io]` in native/Cargo.toml (outside the workspace's members). Changes are confined
to `src/tab/` and each is marked `LIMUSIC`. `TabBar::segmented()` at the default size draws the
web's default Tabs (pill bar, pill triggers, no shadow, dark active `input/30` + `border-input`);
`.segmented().small()` draws the web's segmented picker (`qualityPicker`: rounded-lg, rounded-md
active with shadow-sm, text-xs), which is what Settings' pickers use; `.underline()` draws the
web's `line` tabs (foreground underline, no rule). Two builders were added: `TabBar::tab_gap` and
`Tab::inner_px`, for a caller's `gap-*` and `px-*` on triggers. The kit's spring slide stays.
**Why:** the web has two segmented looks, its Tabs and its hand-made segmented picker; mapping them
to the kit's sizes keeps one widget and matches both.
**Binds:** a web `Tabs.List` is a default-size segmented (or underline for `variant="line"`), a
web segmented picker is `small()`. A kit bump re-vendors the new version and re-applies every
`LIMUSIC` change (grep it), then re-checks Library, both player layouts and Settings.

### D38. Detail pages draw each web header; backdrops are pictures in an inset box under split fades (2026-12-03)
Backdrop sizing superseded by D40 (2026-12-03).
**Decision:** `DetailPage` has one header per kind (`album_header`, `playlist_header`,
`artist_header`), each copied from its route, no shared layout. A blurred wash is baked with
`room::wash` (cover, background, box size, alpha, fade) and stretched with `room::stretch`; Library's
band uses the same bake. A sharp backdrop is an `img` with `size_full` and `ObjectFit::Cover`
inside an `absolute inset_0` div (`detail::backdrop_img`), and a web three-stop gradient is two
two-stop halves (`detail::fade`). A header's filled pill in an arbitrary pair of colours is a
transparent custom variant plus `.bg(fill)` (D32), a header ⋮ opens `cards::item_menu`.
**Why:** the three web pages differ in every part of the header; a shared one matched none. GPUI's
gradients take two stops; an absolute percentage-sized `img` in a min-height box and a list row
without `w_full` both drew narrower than the box.
**Binds:** a new page header copies its own route's markup. Page-wide pictures go through
`backdrop_img` or a `room::wash` bake; a list row that paints a background sets `w_full`. The album
page scrolls at 5.0 ms p50: its header is the next region to cache (D23), which needs a header
view with its own data and a measured height.

### D39. Match the Tauri app by default, beat it wherever it can be better; never copy its flaws (2026-12-03, maintainer)
Sharpens D14.
**Decision:** the rewrite is not a one-to-one copy of the Tauri app. Looking like it is the
default; where something can clearly be better (a design detail, a UX flow, an interaction, the
architecture, a performance trade-off), the native app does the better thing. A flaw in the Tauri
app is never carried over because "the web does it": the maintainer's example is the album page's
Play pill, foreground text on primary, which reads dark on red in light themes; native uses the
theme's primary-foreground pair.
**Why:** the point of the move is an app that is better than the one it replaces, not one that
reproduces its mistakes in another toolkit.
**Binds:** when comparing a screen with its Svelte component, list what to copy and what to
improve, and build the improvement. Do not park a clear improvement under "Owner to check": make
it, and say in the PR what differs from the Tauri app and why. Only a matter of
taste with no clear better answer still goes to the maintainer. This applies to every screen, every
control and every architecture choice on the GPUI branch.

### D40. An `img` that fills a box grows into a flex column; an icon always gets its own colour; banners are fetched uncropped (2026-12-03, maintainer report)
Supersedes D38's backdrop sizing.
**Decision:** GPUI's `img` gives itself its picture's aspect ratio for any size that is not fixed
in px (a percentage height counts), so `size_full` inside an absolute box drew a full-width,
picture-proportioned box pinned to the top: only the top of the backdrop showed on a wide window.
`detail::backdrop_img` is now an `absolute inset_0` flex column whose `img` is
`w_full().flex_1().min_h_0()` with `ObjectFit::Cover`, which centres it as CSS `object-cover`.
An svg (`widgets::icon`) paints only with its own `text_color` (a parent's is not inherited), so
every `icon(..)` sets one, and a hover-lit icon uses `group`/`group_hover`. A wide picture (the
artist banner) is loaded from its URL as YouTube sends it: `thumb()` rewrites `=w..-h..` to a
square and Google crops to it.
**Why:** the maintainer saw the artist and playlist headers show hair instead of a face at full
screen, and the "On this device" badge with no icon. Probed with a striped test picture
(`LIMUSIC_PROBE_PIC`): the top stripe showed before, the middle one after.
**Binds:** any picture that fills a box goes through `backdrop_img` or a baked image at a known
px size; never `img(..).size_full()` with a percentage height. Never call `icon(..)` without a
colour. `thumb()` and `cover_src` are for square art only.

### D41. Headings take a See all; lit copies are painted on every backdrop under them (2026-12-03, Search)
**Decision:** a section heading is `cards::heading(title, mark, more, cx)`: with `more` its title
opens the same place as the `cards::see_all` at its end (SectionHeading's `onMore`); `cards::shelf`
takes `more` and puts See all after its arrows. Filter chips are `widgets::chip` (Home and Search).
`hover::BACKDROP` is a list of (picture, bounds), bottom first: a page pushes each baked picture it
paints under hover surfaces (Search's wash, then its top result's light), and the layer paints a
lit copy's base from all of them, each clipped to its bounds. Search runs the web's three searches
at once (search_all records history; songs and videos do not).
**Why:** the web's search page has See all on every section and a top result with its own light;
one backdrop slot drew the top result's rows as page-wash boxes when lit.
**Binds:** a page that paints a picture under hover surfaces pushes it to `BACKDROP` in paint
(Home and Search `set` theirs first, the shell clears it each frame). New headings with a
destination pass `more`. A one-line kit Input is sized with `min_h`, never `h`.

### D42. Nothing inside a page is a cached view; scroll cost is what visible rows build (2026-12-03, measured; corrects D23's remedy)
**Decision:** no cached sub-view inside a page. GPUI 0.3.12 keys a cached view on its bounds, so a
view that scrolls misses on every frame it moves, and a cached view that misses re-renders its
whole subtree with `refreshing` set, so no cached child of a redrawing page can hit (the page is
cached in the shell and misses on every scroll step). D24 saw the second half with cards. Measured
(release, headless 1920x1080@75, 5 runs each, p50 noise about 0.5 ms run to run): removing the
album header outright, 3.77 against 3.85 ms median scroll p50 on a 48-song album with a description
and two shelves; removing Search's field block, 4.82 against 5.05; removing Search's three card
shelves, 3.0 against 4.7-5.1, with no single part of a shelf accounting for it (card menu wrapper,
hover report, cover, text, arrows, fades each within noise; every card emptied, about 0.6 ms).
**Why:** an earlier plan had cached album-header and Search-field views from D23's remedy;
GPUI's source and the numbers both say they cannot pay.
**Binds:** cut scroll cost by building fewer elements per visible row, not by caching inside a
page. A region worth caching lives outside the page view, as a sibling the shell draws, and pays
only while it stays put as the page scrolls. Search's shelves are the next place to look
(about 2 ms of its 5); attribute with GPUI's `profiler` feature (per-view phase timings) rather than
more ablation, which this noise defeats.

### D43. Sign-in is a program of its own, `limusic-login`, on the Tauri app's browser profile (2026-12-03, maintainer's go)
**Decision:** the native app never loads a webview. Google sign-in runs `limusic-login`
(`crates/login`, wry + tao at the Tauri app's versions) from the folder the app's own binary is in:
it opens accounts.google.com, prints the youtube.com `Cookie` header on stdout once
music.youtube.com is reached signed in, and exits. The app hands that to the engine's
`AppState::sign_in`, the path the Tauri login webview feeds. Session healing (`heal_session`) runs
it with `--refresh` in a hidden window. The browser profile is the Tauri app's
(`LocalData/com.limusic.desktop` on Linux and Windows, the bundle's store on macOS), so a user
moving between the apps keeps one Google session. Cookie paste is the fallback when the window
cannot open. The titlebar account menu, saved accounts and the channel picker are the web's
(`ui/account.rs`), plus a busy state and Cancel while the window is open.
**Why:** WebKitGTK needs GTK's main loop, which GPUI on Linux does not run; linking WebKit would
stop the whole app starting on a machine without it, and keep 100+ MB of webview alive for one
screen (#678). Rejected: Google's device-code OAuth (shut to third parties), reading the user's
browser cookies (Chrome encrypts them on Windows, Safari needs Full Disk Access, a shared session
goes stale like a pasted one), bundling CEF (150+ MB), Servo (Google refuses unknown browsers).
**Binds:** every native bundle ships `limusic-login` next to the app binary (inside
`Contents/MacOS` on macOS), built from the root workspace (`cargo build -p limusic-login`), and on
Linux the package depends on (or recommends) webkit2gtk-4.1; nothing does this yet, since no
native release workflow exists. A webview fix in `src-tauri/src/session.rs` or the Tauri app's
`run()` (user agent, WebGL off, the NVIDIA variables) is a question for `crates/login` too. Only
one helper runs at a time (one profile); a sign-in the user starts stops a heal. The helper exits
when its stdin closes, so the app keeps that pipe open for as long as it wants the window.
**Update (2026-12-25):** on Windows the helper does not exit with the jar. It hides and stays 35 s,
because WebView2 writes cookies every 30 s and drops the rest when it closes: the profile kept the
session before the sign-in, and every heal failed until the user signed in again. The app takes the
jar from the first line of stdout, never from the exit, and the helper keeps its turn on the profile
until it ends or the user opens the window. A jar without a plain `SAPISID` is not a session: YouTube
clears a dead one down to its `__Secure-3P*` cookies.

### D44. Music videos: mpv renders off screen, the window draws one picture per frame, capped at 1280x720 (2026-12-03, maintainer's pick)
**Decision:** `crates/player/src/frames.rs` (`Player::video_frames`) runs a thread of its own with an
offscreen GL context (EGL: Mesa's surfaceless platform, the default display otherwise, libEGL loaded
at run time; CGL on macOS; WGL on a hidden STATIC window on Windows, since the shipped libmpv
304426c39 is 435 commits before mpv's D3D11 render API, 4255130d), and the software render API
(`bgra`, accepted by mpv 0.42) when no context can be made. It renders the deck being heard
unflipped into an FBO at the smallest of the drawn box, the video's own size and 1280x720, in the
box's shape (mpv letterboxes), sets alpha to 1 with a masked clear, reads back through a pack
buffer whose fence is polled with a 1 ms sleep, and hands BGRA frames top row first. The glow's
halving blits (nativevideo.rs's chain) run every 250 ms and are read a frame later. Hidden, mpv
decodes nothing; 5 s later the GL and mpv contexts go (60 s until D78). Native draws the frames with
`ui/video.rs`: `Picture`, a small view the shell draws above the now-playing view (or in the
fullscreen layer), never inside the stage; it paints at the box NowPlaying writes at prepaint,
through `room::stretch_round`. The stage's box is 16:9 whenever the track is a video the user
wants (`Videos::on_stage`), the cover in its middle until the first frame fades in (360 ms), a new
song's frame fading back out over its cover; `video-failed` (new engine event) gives the track the
cover's layout back. The room bakes its wash from the glow frames four times a second, blended 1:1
with the last, the mesh keeping the cover's hue; a bake shows with the next video frame, never in
a frame of its own. Fullscreen makes the window fullscreen and covers it above the player bar.
No new library: `raw-window-handle` (the Wayland display for VA-API) and `player` were in native's
tree, the player crate gets `windows` features at the engine's version.
**Why:** measured on this box (GTX 1060, 720p30 VP9, release, headless output, frame probe off):
14-15% of a core for the whole process with the video on the stage (4.5% with the same view and no
video), 14% fullscreen from a 1080p source; 34 frames a second drawn at 0.8 ms each (p95 1.2).
The first build drew 42 frames a second at 35%: each glow notified the room twice, so it drew
frames of its own. Picture against sound: 10 ms behind mpv's own window on the same capture
(-3/-4 ms against -12/-14 ms), under a frame, so no compensation. GPU memory: about 300 MiB
while shown, all of it back a minute after the view closes. Process memory (2026-12-03, offline
probe, 720p): idle 273 MB, about 580 MB while shown (170 MB of it NVIDIA device mappings), 362 MB a
minute after the view closes. The release ends with `malloc_trim(0)` (glibc only): without it glibc
kept the freed frames and contexts in its arenas and the process grew about 40 MB with every video
(409, 457, 500, 541, 549 MB after five), with it 364 to 377 MB flat. What stays after the first
video, about 50 MB in use, is bounded: about 38 MB comes with the GL path (gone in software
rendering; not NVDEC, not freed by `eglTerminate`, which wgpu's EGL probing shares anyway), 6 MB
is mpv's open file (freed with the next one).
**Correction (2026-12-04):** the 14-15% was read with the CPU clocked high. On a quiet box the
same video reads 37-39% of a core: the shared clock idles at about 0.9-1.1 GHz under this bursty
load (balanced profile), and 25% when a build lifts it to 3.8 GHz. The work is unchanged and
the same in D44's build and later ones: 295 M user instructions/s (62 M on the Song side), main
thread 93 M, mpv-frames 28 M. Per frame the window's draw is about 3M cycles (0.8 ms then, 2.7 ms
at 1.1 GHz). Not a regression. CPU costs are compared in instructions (`perf stat -e
instructions:u`), not in percent of a core.
**Correction (2026-12-23):** the picture went black after a seek in a video paused for over a second,
and on coming back to the player with one paused, until playback went on. "Nothing painted for a
second" is every pause, so the frame a seek brought turned the decoding off and on again, and a video
track selected while paused brings no frame: mpv only asks for its last picture again, which it does
not have. The second is counted from the first frame nobody painted now (`video::overdue`), a deck
shown while paused seeks to where it stands (`set_visible`), and a redraw is no frame while none has
gone out (`take_redraw`).
**Binds:** anything over the picture is drawn by `Picture` (the wheel's level, the classic corner's
buttons) or by a later sibling (the flash, fullscreen's way out); a per-frame update never
notifies a view in a page or the stage. A room or glow change during a video rides a video frame.
Theater mode, when it comes, hosts the picture through `full_at` (the shell decides which box).
Unverified: VA-API zero-copy on Intel/AMD (only NVDEC here), Windows and macOS beyond a
cross-target `cargo check` of the player crate, a minimized window on X11, Windows and macOS,
crossfade decks with two videos.
**Refined (2026-12-30, #1038):** the window's visibility drives the decoding (`video::watch_window`):
hidden stops it at once, visible starts it without waiting for a paint, focus alone changes nothing. A
frame arriving with nothing painted for a second still stops it, for a compositor that never says hidden.

### D45. A browse grid is one route, `Page::Grid { id, params, title }`; mood tiles move in their hover copy (2026-12-04, Search typeahead, recents, Moods & Genres)

The web's `/list` (a title over whatever cards a browse id answers with) is `Page::Grid` in
`nav.rs`, drawn by `ui/grid.rs`. A Moods & Genres tile opens it; Home's See all and any other
"more" that is a plain browse grid should open it too, not a page of its own. Native-only
settings keys are `native_snake_case` (`native_recent_searches`, `native_mood_art`); the web keeps
the same data in its webview storage, so the two apps do not share recent searches or tile covers.
Mood tiles move as the web's do, in their hover layer copy (maintainer, 2026-12-04: "each one should
have the animation the Tauri app has"): the record turns once in 5 s while the pointer stays,
the sleeve goes from 16 to 6 degrees as it rises 6 px, For you's cover grows to 106% inside its
frame, the border lights in the tile's colour. GPUI cannot turn a picture, so the record and the
sleeve are baked on the CPU (`search::disc`, `search::sleeve`, at the tile's right edge, no rebake
on resize) and the copy bakes them again each frame they move, one tile at a time: about 1 ms a
frame at scale 1, 4-5 ms at scale 2 in the dev build. `hover::Look::since` (when the pointer came)
is what lets a copy keep moving while it stays. Not copied: the press scale to 98% (an element
scaled a few px steps, D25). (The tiles are posters since D155: no record, no sleeve.)
**Binds:** a new "see more" that is a browse grid uses `Page::Grid`.

### D46. App-wide keys are one keystroke interceptor, `ui/keys.rs` (2026-12-04, keyboard shortcuts)

The web's `shortcuts.ts` is `keys::init`: `cx.intercept_keystrokes`, which runs before any focused
control. Reason: a kit button takes focus when clicked and presses itself on Space, so a shell
`on_key_down` would replay the last button instead of pausing (the web's #551). The interceptor
leaves a key alone when the focus path holds an `Input` (plain keys only; Ctrl keys work from a
field, as on the web) or when a binding in the focus path claims it (`bindings_for_input`: a
select's Space, a menu's arrows). F, Esc and Alt+arrows stay in the shell's `on_key_down`, because
they depend on what the window shows. Not carried over: the zoom keys (no zoom natively yet;
Ctrl+K came with the palette), and the list's "SPACE or ;", an English word in every language, is "Space / ;".
**Binds:** a new app-wide key is a `Shortcut` variant in `keys::shortcut` plus its row in the
list (`playback_rows` / `general_rows`), never a second listener.

### D47. A control floating over content is a solid `div`, never a kit Button with custom states (2026-12-04, queue editing; maintainer's report)

**Decision:** anything drawn over rows or pictures (the queue's Now playing pill, a drag preview)
is a plain `div` with an opaque fill, `Hsla { a: 1., ..theme.popover }`, its hover wash blended
over that fill (`fill.blend(theme.accent.opacity(t))`, faded through `motion::hovered`), inside an
`.occlude()` so a click never reaches the row under it. Its scroll glide (the pill's way back to
the playing row) is stepped from the view's `render`: set the offset on the handle, then
`window.request_animation_frame()`, ending when the wheel moves the list.
**Why:** the first pill was a kit Button with a custom variant. `theme.accent` is a see-through
wash and the kit's `hover`/`active` replace the fill, so the pill went transparent under the
pointer and on press, and without `occlude` its click also played the row beneath. The maintainer
reported all three. `scroll_to_item` lands a layout late, which left the pill up after its click.
**Binds:** the "Now playing" pill the playlist page still owes, and any floating action button,
toast-like chip or overlay control over a list: build it this way. SCREENS.md section 4
carries the rule.

### D48. Theater mode owns fullscreen video; it is three views over a room of its own (2026-12-04, theater mode)

**Decision:** theater (`ui/theater.rs`) replaces the whole window, titlebar and bar included, and
goes fullscreen as it opens (`theater::set_open`, back only if it made it so). Fullscreen video is
no longer the shell's own box over the window above the bar (D44): it is theater's cinema, as on
the web, so the player view's fullscreen button and F open theater straight into it, and Esc
closes theater from either layout. Theater is three views the shell draws: `Stage` (cached:
picture, title, the lyrics and queue columns as the existing `LyricsView`/`QueueList` entities),
`Chrome` (strip, clock, dock, Up next, calm's hairline; redraws on position ticks like the bar,
and borrows the bar's two `SliderState`s, since only one of them is on screen), and `Calm`, the
idle state, which notifies only when calm comes or goes. Theater has its own `room::Room`
(`theater: true`, always the new layout's look); the shell points the video's room bakes at the
room on screen each frame. A room notifies its stage by `EntityId`, so one type serves both.
**Why:** one fullscreen path instead of two, and it is the web's. Separate entities so the
playing song's room and lyrics are never drawn twice in one frame (the player view and theater
are never both drawn, which is also why there is no cross fade: the fullscreen switch is the
transition).
**Not copied:** the hidden pointer in calm (the pinned GPUI hides it only on typing), the ambient
light, episode speed and skips, the M3 wave scrubber (the plain range stands in).
**Binds:** a new control for the playing song that theater should have goes in `Chrome`'s dock;
anything else that wants fullscreen goes through theater, not `toggle_fullscreen`.

### D49. Settings is our own view in the web's shapes; every dialog opens centred with a fade (2026-12-04, overturns D10)

**Decision:** Settings (`ui/settings/`) is one view of our own, not the kit's `setting::Settings`:
a rail (title, search, a pill that glides between tabs, the version), a header, and a scrolling
pane of sections, each an uppercase label over a card of `rows::Row`s (title, hint, control, an
optional block under). Kit controls inside it (Switch, Input, Popover, gpui-base sliders); the
shapes are `rows.rs`. Appearance and Discord add a preview aside beside the pane. Every row is
listed in `search.rs`'s table, which the tests hold to en.json and to the tabs' `Row::new` keys.
Every app dialog goes through `widgets::dialog`: centred, `DialogEntrance::FadeSlide` (6px of
`distance_short`, 220ms), `bg-popover` with the faint edge. The kit's default slid down from the
window's top.
**Why:** the maintainer called the kit dialog's look and motion "not good" and asked for the web's or
better. The kit's Settings could not take the web's rail, header, cards, preview asides or search
landing; hand-built rows cost about as much as `SettingItem`s did.
**Binds:** a new setting is a `Row` in its tab and an entry in `search.rs` (the test fails
otherwise); a row whose state outlives a draw (a slider, a field) is made in `Settings::new`; a
dropdown in a row is `Settings::select` (a kit Popover), never the kit Select. A new dialog
anywhere starts from `widgets::dialog`. Not copied, each waiting on its native feature: tray,
notifications, autostart, system titlebar, updater, Contributing, Hotkeys, Devices, Scrobbling,
karaoke, ambient light, lyric sources, matugen, artwork accent, app icon, zoom, diagnostics.

### D50. The port is open for testing and contributions; its test builds are not a beta (2026-12-04, maintainer)
The branch was merged into `dev`, where pull requests go now (D139, 2026-12-23).
"No signing, updater, `latest.json` or release" is superseded by D86 (2026-12-15).
**Decision:** `feat/gpui-native` is public, with a draft PR into `dev` that tracks it and carries
PARITY.md as its body. It is never merged piece by piece. Contributions are PRs into the branch,
one checklist item each, with no issue (`pr-gate.yml` exempts that base; the open-PR cap still
holds). `native.yml` builds unsigned Linux, Windows and macOS binaries on every push and PR into
the branch and keeps them as 14-day Actions artifacts.
**Why:** the app had only ever run on Linux, and testers on Windows and macOS need something to run.
The checklist is already the agreed list of work, so an issue per item would only repeat it.
**Binds:** D36 still holds. The artifacts are test builds: no signing, installer, updater,
`latest.json` or release, and nobody announces them as a beta. Every PR that finishes or finds an
item updates PARITY.md in the same PR. The branch is long-lived and shared: never force-push it.

### D51. Every picture loads through one cover cache that lets go of what the window no longer draws (2026-12-04, memory growth)
**Decision:** covers, banners, backdrops and avatars, from the network or from disk, load only
through `ui/covers.rs` (`cover_src`, `covers::net`, `motion::resolve`). It counts what each holds.
Every 8 MB of new covers, once none has landed for a second (or after five, for a list scrolled
without a pause), it sweeps: `window.refresh()` makes
every view draw again, cached ones included, so each cover on screen passes through it in that
frame; the frame after, every cover that did not gives up its GPU texture, and the decoded ones
past the newest 16 MB are dropped from GPUI's cache, then `malloc_trim`. A cover something else
still holds (a crossfade's last song) counts as drawn. The HTTP client keeps the last 24 MB of
pictures as downloaded, so a cover let go decodes again without a download.
**Why:** GPUI's asset cache keeps every picture it decodes, in RAM and as a texture, until the app
quits: about 11 MB of RAM and 16 MiB of GPU memory per new page of covers, never returned
(measured, 20 pages: RAM 102 to 322 MB, GPU 96 to 416 MiB). With the cache, the same run levels at
150 to 185 MB and 160 MiB with nothing downloaded twice. A texture can only be freed when no frame
can replay it: a cached view repaints its last frame's primitives, so the sweep trusts only a frame
where everything drew again. A texture dropped from a cover still held is uploaded again in the
frame that draws it (no blank; going back measured no slower frame than a first visit). Only a page
past the newest 16 MB shows its covers once they have decoded again from the kept downloads.
**Binds:** never `img(url)` or `img(path)`: go through `cover_src` or `covers::net`. Never keep a
cover's `Arc<RenderImage>` across renders to paint it later; resolve it in each render
(`motion::resolve`). Something that must (a crossfade) keeps the `Arc` itself and is safe.

### D52. Memory budget: 250 to 450 MB in normal use, and back to the baseline when done (2026-12-05, maintainer)
**Decision:** playing songs and browsing, the native app stays between 250 and 450 MB resident
(Mission Center's number: resident memory minus file pages). Anything above that without a music
video playing is a bug. Memory and GPU memory used by something (a page, a long list, a video, a
song's lyrics) go back to the baseline once it is done, within about a minute; nothing grows with how
long the app has run.
**Why:** the port exists to be lighter than the Tauri app (about 520 MB in the same use); a native
app that keeps growing loses its reason to exist. After D51 a real session still reached
600 to 700 MB and 379 MiB of GPU memory at idle.
**Binds:** every cache has a bound and a way to let go, and says both in a comment. A feature that
holds memory (a list, a player, a bake, a texture) is measured before it merges: the peak while used
and the level a minute after. A video may go above the budget only while it plays.

### D53. Dates and hours read in the app's language through chrono's locale tables (2026-12-09, maintainer)
**Decision:** a date or an hour shown in words goes through chrono's `format_localized` (feature
`unstable-locales`: glibc's tables, compiled in by `pure-rust-locales`) with the locale mapped from
the app's language (`stats::Dates`). The order of day, month and year comes from a table per
language: month first in English; `22. November` in German, Czech and Estonian; `22 de noviembre`
in Spanish and Portuguese; year first in Hungarian; `2026年11月22日` in Chinese and Japanese, and
Korean in its own order; day first everywhere else. Hours read `3 PM` in English and `15:00` in
the other languages.
**Why:** the Tauri app gets all of this from `Intl.DateTimeFormat`, and native has no ICU. The
tables give month and weekday names in all 26 languages for one small dependency. Reading the
order off each locale's `%x` instead put a stray dot after the day in Russian, Ukrainian,
Bulgarian, Romanian, Albanian and Polish, dropped the Spanish and Portuguese `de`, and failed on
Thai. Left as known gaps: a Slavic month name stands alone in its genitive form ("ноября 2026"
where Intl writes "ноябрь 2026"), and numbers are not grouped.
**Binds:** dates in words use `Dates`; move it out of `stats.rs` into its own module when a second
screen needs it. A new language adds its locale, its row in the order table and its case in the
`dates_read_in_every_language` test.

### D54. The mini player is a second window, and a layer surface on Wayland (2026-12-09)
**Decision:** the mini player opens its own GPUI window and closes the main one, as the Tauri app
hides it; its restore button, closing it, or anything that raises the app builds the main window
again (same models, same page, its old size) and closes the widget. Per platform: Windows and macOS get `WindowKind::PopUp` (a topmost tool
window, a non-activating panel). Wayland gets a layer surface on the Top layer, anchored to the
bottom-right corner with a 24px margin, and a plain window where the compositor has no layer shell
(GNOME). X11 gets a plain window. Its title stays "Limusic Mini Player", untranslated, as in the
Tauri app. The window has no kit `Root`. Its size, full or compact, is the Tauri app's
`mini_compact` setting; its spot is saved as logical `x,y` except on Wayland.
**Why:** GPUI 0.3.12 has no hide, and Hyprland and sway ignore a minimize, so a minimized main
window stayed on screen beside the widget. GPUI 0.3.12 cannot ask Wayland for a fixed size, which is what makes Hyprland and sway float
the Tauri widget; as a plain window it was tiled to half the screen. A layer surface sits above the
windows with no compositor rule and keeps its corner when it resizes, which no Wayland window can
do; the price was that it could not be dragged. D92 replaced it with a fixed-size window. X11's `PopUp` is override-redirect, which no window
manager moves. `Root` frames a client-decorated window with a shadow and resize edges.
**Binds:** the main window is opened only through `main_window` in `ui/mod.rs`, and found through
the `Main` global (`None` while the widget stands in for it), never `cx.windows().first()`: toasts
go there and are dropped while it is closed. Anything that must outlive the main window (the
video, the models, where the app is) lives in an app-level entity or global, not in a view. Another
small window (picture-in-picture) takes the same split per platform and draws its own background,
rem size and font.
**Windows, later (2026-12-29):** the mini player is no longer a tool window there: OBS and Streamlabs
leave those out of their window list. `taskbar::capturable` takes the style off after GPUI opened it
and deletes the taskbar button each time the shell makes one. A hidden owner window would also keep
the button away, but Discord and browsers leave owned windows out of theirs. It is in Alt+Tab, as the
Tauri widget was. The hotkey card stays a tool window.

### D55. The tray is ksni on async-io, and closing to it closes the window (2026-12-09)
Refined by D118 (2026-12-19): Windows and macOS have a tray too, and start minimized came with
autostart (D117).
**Decision:** on Linux the tray is a StatusNotifierItem through `ksni` 0.3.6, the crate the Tauri
app's Linux tray uses, with `default-features = false, features = ["async-io"]`. Its menu is the
Tauri tray's (Show, play or pause, next, previous, restart, quit), translated; a click on the icon
shows the window. ✕ (the titlebar's or the desktop's) closes the main window into the tray while
an icon is showing and `close_to_tray` is not `"false"`, otherwise quits; the app runs with
`QuitMode::Explicit` and quits only through `cx.quit()`. In the tray the shell and its pages are
dropped; `show_main` builds the window again from `Main`'s models and saved bounds. Restart is
GPUI's `cx.restart()`. Windows and macOS have no tray yet, so ✕ quits there and Settings shows no
row for it. Start minimized waits for autostart.
**Why:** ksni's default tokio feature switches zbus onto tokio for every crate in the build, and
GPUI's own portal calls, made on the main thread, then panic ("there is no reactor running") a
second after launch. GPUI cannot hide a window (D54), and GPUI's default quit mode ends the app
when its last window closes. Nothing can type into a window that is not there, so its pages are
only memory. `cx.restart()` relaunches once this process has exited, so the new one finds the
single-instance name free.
**Binds:** never enable zbus's `tokio` feature in `native/`, through any crate (check
`Cargo.lock`'s zbus dependencies after adding one that uses D-Bus). Every way to bring the app back
(tray, second launch, MPRIS Raise) goes through `show_main` in `ui/mod.rs`; every close of the main
window through `close_main`. The Windows and macOS tray, when it comes, keeps these two entry
points and the same menu.

### D56. A copy is clipped below a page's own sticky header, which the page reports (2026-12-05, from a report)
Refines D24, D25.
**Decision:** the hover layer draws above the page, and a page's sticky header (Home's chips,
Search's field) is painted by the page over a list that runs on under it, so nothing in the list's
content mask keeps a card out of that band. A page whose header is pinned over its list records the
header's bounds with `hover::cover` in the header's own prepaint and clears it with
`hover::uncover` in its render; the copy is clipped below that band, at the header's bottom edge,
where the page paints its background opaquely.
**Why:** a cover was drawn over the pinned header for a moment when scrolling Home or Search
fast: the copy of a card the pointer had left was still drawn at the card's new bounds, under the
header, and its clip was the whole page.
**Binds:** a new page that paints its own header over an unclipped list reports its band the same
way (`history.rs` clips its list instead, and needs none). A copy is cut only by this band: a
floating control over the page occludes the surface, it does not clip the copy.

### D57. Home redrawn: Top picks, shelves to the edge, a quieter card hover (2026-12-10, maintainer)
Refines D24, D34, D56.
**Decision:** Home keeps its greeting on the playing cover's light and loses the search box and
the avatar; History and Refresh sit at the header's right. The mood chips scroll away with the page
instead of pinning. The first row is Top picks: tall cards (`cards::pick`), the cover over a panel
in the colour of its foot, darkened until white reads on it, each labelled with the shelf it came
from. They are taken out of the feed's first page (`home::take_picks`): the account's mixes, then
up to four each of Daily discover and New releases; with none of those, the first shelf of cards
leads. Every shelf (`cards::shelf`: Home, Search, the detail pages) runs to the page's right edge
with no end fades, its heading and first card keeping the 24px margin. Its heading is smaller and
has no icon, and its title with a chevron after it is its See all (the separate See all link is
gone, from Search's song lists too). Its arrows keep their room when one is hidden, with a line
between them that shows where the row is, and 16px between its cards. A card is plain: the cover
at the card's full width, under a hairline in the ink at a tenth (so it takes the cover's own
colour), the caption below, no padding. A playlist is a card like any other (no sheet stack), a
shelf of songs draws song cards (no columns of rows), and a shelf of music videos draws 16:9 cards.
A card's hover dims its picture and fades in play at the bottom left and the ⋯ at the bottom right;
nothing zooms or lifts, and the card takes no wash. After Top picks, Heavy rotation: the albums
this device played three times or more in 30 days, with their counts, from the Stats query.
**Why:** the maintainer found Home the weakest page, crowded and cheap-looking, and took another
player's home as the model: one row of a different shape gives the page a lead, uniform shelves around it
read calm, and a card cut by the window's edge says the row goes on better than a fade. The search
box was a third way to search, after the sidebar and Ctrl+K. The maintainer rejected the song
shelves' columns of rows and the playlist stack outright after the first pass. YouTube sends each
account a different home, which is what kept breaking Edit home; Top picks needs no particular
shelf, and Heavy rotation needs no YouTube at all.
**Binds:** nothing on Home depends on a given YouTube shelf being in the feed. A shelf's caller
gives it no side padding. Edit home (D34) comes after this pass, on the same rule.

### D58. Menus open on a strip of quick actions and read in groups (2026-12-10, maintainer)
Improves on the web's `TrackMenu.svelte` and `ItemMenu.svelte` (D39).
**Decision:** a song's menu opens on a row of icon buttons: like, dislike (each lit in the primary
colour when given), save to playlist (the picker) and share. Under it: "Add to" the playlist last
added to, in one click, then "Add to playlist" as a submenu of every playlist the song can go in,
ending in New playlist; then play next, add to queue, radio; then go to artist (a submenu naming
each, with their picture, when several are credited with a page), go to album, copy link; then block artist and remove
together. An album's or playlist's menu names it ("Play "Name"", "Shuffle
"Name"", clipped to 32 characters) and, signed in, carries its library button and Share in the
strip; with only Share to offer there is no strip and Share is the last row. An album's menu goes
to its artist, and every menu with a link copies it in one click. The lit row is a solid pill (the
foreground at 16% over the popover), not the page's faint hover wash. A calmer rhythm: 28px rows,
16px icons 10px from the label, groups parted by a hairline with 3px either side, strip buttons
32px with hairlines between them, the popover rounded at `radius_lg`, fading in over 120 ms.
**Why:** the actions people reach for most were rows among a dozen, and saving to the usual
playlist took a dialog every time. No frosted background: GPUI cannot blur what lies behind an
element, and a baked blur of the page would redraw with it (#341's lesson). A see-through menu without the
blur was tried and dropped: sharp art behind the text is noise, not glass. After launch (the
maintainer's call, 2026-12-10): a backdrop-blur step patched into GPUI's renderers (core scene,
wgpu, DirectX, Metal), which the wgpu renderer can take where it already ends its pass for paths;
menus first, then the bar, dialogs and panels.
**Binds:** every menu builds through `tracks::track_menu` or `cards::item_menu(_then)`, which take
the `Window` and the menu's `Context` (a submenu is an entity). The strip is the kit's
`PopupMenuItem::Strip(vec![StripButton::new(icon, label, lit, on_click)])`, a vendored patch marked
`LIMUSIC`: arrows reach it as a row, Left and Right move along it, Enter presses. A one-click
playlist add goes through `picker::add` with `Mode::Skip`, which also records the playlist as the
last used (`picker::LAST_PLAYLIST`). An artist's picture in a menu comes from the library, else from their
page, fetched only when the submenu shows them, once a session per artist (`tracks::face`).

### D59. Home's light moves, Home opens on its last feed, and what plays marks its card (2026-12-10, maintainer)
Refines D23, D42, D57.
**Decision:** Home's header light is a view of its own (`sky::Sky`) that the shell lays under the
Home page, never inside it. It paints the playing cover's main colours (k-means, at most five, each
weighted by its share) as soft pools over a wash of their mean, and the pools drift slowly while
music plays, the window has focus, the header is on screen and motion is on, at ten ticks a second.
Anything else stands it still, and a still header costs nothing. A new cover crossfades in over
1.2 s, and the light scrolls at half the page's speed. Its pools go to `hover::BACKDROP`, whose
entries now carry a clip as well as a place.
Home's first page is saved, keyed by account and language, and Home opens on it at once while the
fresh feed loads behind. The fresh feed replaces only the rows below the one on screen, or the
whole list while the reader is still at the top or Top picks are unchanged above them; a refresh
that fails keeps the saved feed. A feed that arrives from the network fades and rises in over its
skeleton (320 ms, 12px, 45 ms apart for up to six rows); a saved one shows at once.
The card of the song playing, or of the album it plays from, takes a 2px ring in the primary
colour, a speaker badge at its top left and its title in primary. The mark is still, holds no
control and no text.
A shelf YouTube sends with a strapline and a seed picture ("Similar to" over an artist or a cover)
draws the picture before its title, round for an artist, with the strapline over the title.
**Why:** the maintainer asked for a Home that feels alive and opens without a wait. YouTube's home
takes one to three seconds to answer, and a skeleton on every launch read as slow. The drift was
measured at about 42M more user instructions a second than a still page (about 4M a tick, the
shell's redraw, D23), which is why it runs at ten ticks and only while seen. A moving equaliser on
the playing card would cost either a stepped look at that rate or the shell's redraw every frame,
so the mark is still. A saved feed that swapped wholesale under a reader who had scrolled would
move the row they were reading.
**Binds:** a moving backdrop is a view the shell owns beside the page; the page itself still
animates nothing (D42). A cached page shows at once and refreshes behind without moving what is on
screen. A "this is playing" mark is still and carries no transport (the player bar keeps those).

### D60. Home's known shelves each take a shape of their own (2026-12-10, maintainer)
Refines D57.
**Decision:** a shelf is drawn in a `cards::Shape`, and Home picks it by the shelf's kind
(`home::shape_of`). Trending songs is `Ranked`: each card after its place in the row as big type in
the heading face. New releases and Fresh finds are `Lead`: the first item a wide card, its cover
beside a panel in its own colour (Top picks' tint), the release kind YouTube names ("Single", "EP")
as a small label over the title, then plain cards. Featured playlists and From the community are
`Tiles`: two card slots wide and lower than a card, the cover inset at the left of a card-coloured
panel with the title over two lines and the subtitle. Listen again is `Large`: 200px cards, fewer
to a screen. Heavy rotation is `Counts`: the play count leads each caption as big type. Every other
kind, every shelf on another page, and any kind Home does not know stay `Cards`. Artist shelves
keep their poster, already a shape of its own. Quick picks stays plain cards until the maintainer
decides on a paged grid of song tiles, which sits close to the rejected columns of rows.
Every card shape draws its rest and its lit copy from one face function through `cards::surface`.
**Why:** with every shelf the same row of square cards, nothing told one section from another and
the page had no rhythm after Top picks. A shape per known section lets a glance say what it is, and
the type carries the data (a chart's place, a play count) instead of an illustration. The release
kind comes from the subtitle only where the item links an artist and the first part is none of
them, so an unlinked artist's name is never shown as a kind.
**Binds:** a shape is chosen by kind and falls back to `Cards`, so nothing depends on a shelf being
in the feed (D57). A new shape is one face function through `cards::surface`, theme tokens only,
and its slot width in `seeded_shelf`; a shape whose first item is wider shifts the windowed run
after it (`Lead`), it never breaks the one-pitch run of the rest.

### D61. Home shapes a shelf by what it holds, leads with the mixes, and has rows of its own (2026-12-10, maintainer)
Refines D57, D60.
**Decision:** a Home shelf whose kind D60 does not name takes its shape from what it holds:
albums `Lead`, playlists `Tiles`, songs `Cards`, videos and artists their own cards. When the shelf
above already looks that way it takes the next one along (albums `Cards`, playlists and songs
`Large`), so no two shelves running look alike. Quick picks is `Grid`: songs as small tiles, a
48px cover beside the title and artist, four to a column, a hairline between them, the columns
paged sideways like any shelf. YouTube shelves with fewer than four cards are dropped; a shelf Top
picks takes four from gives all it has when four would leave a scrap. When the feed's first page
has no Mixed for you, Home loads up to two more pages before it draws, so Top picks leads with the
mixes; a page that fails stays for scrolling to ask again. Under Top picks come three rows of
Home's own, from this device and never from YouTube, each shown only with enough to fill it and
never on a mood's feed: Jump back in (the albums and playlists plays last started from, wide
tiles, from four), Heavy rotation, and Around this hour (the songs played most from an hour before
now to two after over 60 days, large covers, from six). Jump back in is kept under the native
setting `native_recents` (twenty, newest first), noted where a card's play button or a detail
page's play starts an album or a playlist, and read again each time Home is opened, never while it
is on screen.
**Why:** YouTube names each account's shelves its own way and changes them by the day; on the
maintainer's feed D60's kinds reshaped three of eleven shelves and the rest were the same row. What
a shelf holds is in every feed. That account's first page held three shelves, with the mixes two
pages on, so Top picks fell back to Listen again; the extra pages are the ones scrolling would
load, at most two more requests per Home load. Rows of one to three cards read as scraps (the
maintainer's call), and so was the grid, after the columns of rows were rejected (D57): tiles
with covers in pages, not track rows. Home's own rows are the only sections every listener is sure
to have. Your artists waits: Stats keeps artist photos only while the window lives, and a request
per artist on each Home load is not acceptable. Recently added has no local record to come from.
**Binds:** a Home shape comes from the kind when D60 names it, else from what the shelf holds,
and never repeats the shelf above unless the kind insists. Home's own rows send nothing to YouTube.
The extra pages are fetched only for the plain feed, only while the mixes are missing, at most two.
A list that changes under the reader waits until the page is opened again.

### D62. Playlist shelves take banners, coloured tiles or large cards, the least drawn first (2026-12-10, maintainer)
Refines D60, D61.
**Decision:** a tile is a small lead card: each in its own cover's colour (Top picks' tint), the
cover flush at its left and running into the panel, the title in the heading face in white, one
face with the lead card at another size. A banner is a new shape: the cover filling a 16:9 card
(320 wide), its colour running down from the top where the title sits, play and the ⋯ over the
picture's foot. A Home shelf of playlists takes whichever of banner, large cards and tiles the page
has drawn least so far, never the look of the shelf above; From the community and Featured
playlists no longer pin tiles by kind. Jump back in keeps the tiles. A song tile in Quick picks'
grid shows a plain play mark on its dimmed cover, no disc, and has no button of its own: the whole
tile plays.
**Why:** the maintainer found the card-coloured tile (the cover inset in a grey panel) bland, and
on the maintainer's feed it drew four rows (Jump back in, From your library, From the community, a mood
playlist shelf). Colour from each cover makes a row of tiles lively without an illustration, and
a third playlist shape plus the least-drawn rule spreads the looks down the page. The disc on a
48px cover read as heavy.
**Binds:** no shape takes over Home: a content-picked shape is the least drawn of its options. A
card coloured by its cover reads its tint in the render that draws it (`tint_of`, D51), and its
words over the colour are white, as Top picks' and the lead's are.

### D63. Mixes get a row and a card of their own, Top picks samples the shelves, stations are tagged (2026-12-10, maintainer)
Refines D57, D60, D61, D62.
**Decision:** the account's mixes leave Top picks. Their shelf leads YouTube's shelves (the extra
pages of D61 still fetch it) and is drawn as `Mixes`: each mix's art cropped to its middle at
16:9 over a panel in its own colour, the mix's name in big type in the heading face, the artists
under it on two lines. Top picks takes two items from each shelf of albums or playlists that keeps
four after it, in the feed's order, up to ten, each under its shelf's title; what Jump back in
shows is passed over, and fewer than two such shelves give no Top picks at all. YouTube's
"Listen together" shelf of artists' 24/7 streams is headed "Stations" alone (no strapline, no Play
all), and each card carries a STATION tag in the danger red at its picture's bottom right. Every
`Lead` shelf draws all its items as lead cards, not only the first. A tile or lead card shows the
item's own kind (Playlist, Album) when its subtitle names none. Heavy rotation's count is a small
"50 plays" tag, white on black at the cover's bottom right, and the caption is a card's own. A tag
fades out as the ⋯ fades in over the same corner.
**Why:** the maintainer did not want Top picks to be a mixes section, and the mixes' art clashed
with it: YouTube bakes "My Mix 03" into the foot of the square, where the pick's panel fades in. The
16:9 crop drops that band and keeps the artists' photo, so the name is set once, by us. Sampling
the shelves gives Top picks a reason on any feed, with varied labels. "Listen together" is also our
own feature's name, its strapline read as clutter, and playing all of a row of live streams means
nothing. The first lead card was the one the maintainer liked, and a playlist tile beside an
album's with no label read as inconsistent. The big count beside the caption was crammed.
**Binds:** mixes are never Top picks. Top picks depends on no particular shelf (D57). A word on a
picture is a tag at its bottom right that yields to the ⋯ (`cards::Tag`).

### D64. The queue header goes past the Tauri app's, and the UI remembers its source's cover (2026-12-10, from the maintainer)
Refines D39.
**Decision:** the queue header shows the source's picture beside
"Playing from", the time left with the clock time it runs out ("until 5:00 PM", only while
playing and not on repeat), and one row of icon buttons: shuffle, repeat and autoplay, lit in the
primary colour when on, then Save queue to playlist (without autoplay's rows) and a Clear menu:
Clear added songs (Play next and Add to queue, off when there are none) or Clear entire queue
(`AppState::clear_queue`: playback stops, nothing is current, and the cleared queue becomes the
one Back to restores, so the empty panel offers it as an undo). The Autoplay switch is gone. The
playing row sits on a `muted` card at 60%. "Playing from" and its picture follow the playing row's
block: an album or playlist added with Play next or Add to queue (`queued_from`) names itself
while it plays. Upcoming rows get a heading where their block changes ("Continue
playing"): "Up next / From X" over an added album, "Up next / Added by you" over songs added one
at a time, "Continue playing / From <source>" when the queue's own list resumes, and autoplay's in
the same shape; none while shuffled, when the blocks are mixed into one list (the maintainer
found a shuffled queue cut into many one-song sections); each a 56px list row, so the list stays uniform. The engine keeps only the source's name, so the picture comes from
the page: whatever starts a queue from a page calls `queue::remember_art(name, picture)`, which
keeps the last eight names in the `native_queue_art` setting; a queue with no picture remembered
shows its first song's art (an album's cover, a radio's seed).
**Why:** the maintainer asked for the queue's buttons and the source's cover. Shuffle and repeat
repeat the player bar's on purpose: here they act on the list being read. Carrying the picture
through the engine would change `play_tracks`, the saved queue and the phone link for something
only this header draws.
**Binds:** a new way to start or queue songs from something with a picture calls `remember_art`
with the name it passes as `source_name` or `from`. Every repeat button takes `bar::repeat_step`.

### D65. Home's header gets its avatar and search box back; Refresh moves to the titlebar (2026-12-10, from the maintainer)
Overturns D57's header.
**Decision:** Home's header is `HomeHero.svelte`'s again: the account's picture before the
greeting (signed in only), History and a 320px search box at the right, Enter running the search
on the Search page. The box has the Search page's typeahead (`suggest`), its panel 416px wide and
hanging off the field's right edge, as `HomeHero.svelte`'s. Refresh leaves Home for the titlebar, third after back and forward as in
`Titlebar.svelte` (`Refresh03Icon` at 16px, never off), and fetches whatever page is on screen as
F5 does (`nav::refresh`).
**Why:** the maintainer found the header without them worse than before: the picture says whose
home it is, and the box is where people go to type. Refresh acts on any page, so it belongs to the
window, not to Home.
**Binds:** no page adds a Refresh of its own for the whole page; F5 and the titlebar cover every
page (a retry on an error state stays). A search field with suggestions implements `suggest::Host`
and draws `suggest::keys` and `suggest::panel`; no page keeps a typeahead of its own.

### D66. Album and playlist headers: a big cover, a title sized to fit, the facts as badges (2026-12-11, from the maintainer)
Refines D39.
**Decision:** the album and playlist pages share one header shape (`detail::hero`), sized from
the window less the sidebar and any side panel beside the page (`page_width`), never from the
list's last layout. From 1000 px of page the cover (18% of it, 220 to 248 px) sits beside a
column of the title, who made it, the badges and the buttons; the column ends level with the
cover and never rises above its top. Under 1000 px a 152 px cover (120 under 560) sits beside the
title and maker alone, the badges and buttons running the page's width under both. The title is
the heading face, bold, measured with the text system at 64 px and set at the largest of 64, 56,
48, 44 or 40 that fits one line (44 at most on a compact page), else 40 or 34 over two, else 28,
cut after two (`title_size`). Who made it: an album's artists, a playlist's owner (the header's
facepile, or an older header's strapline), with their picture, linking to their channel. Badges,
each one fact with its icon: an album's kind (YouTube's word: Album, EP, Single), year, song
count, length, Explicit; a playlist's privacy (your own), On this device, Collab, views, song
count, length, "Updated <date>" (the newest song's day, once every row is in); on both "Played N
times" (this device's plays of its songs, each song once). Buttons: Play and Shuffle as pills,
select and the ⋮ as bordered circles. Under all of it, at the page's width, the description, then
a row with the song filter at the start and a playlist's sort at the end. The kicker line above
the title is gone: an album's first badge says what it is. The album keeps its wash and the
playlist its picture backdrop. The playlist's cover is asked for at the backdrop's size, so the
two share one download.
**Why:** the maintainer asked for a bigger cover, a more prominent title and badges built from
what YouTube sends. YouTube sends no genre, so none is shown; the counts and length were already
in the subtitles, and the plays and the update date are this device's own. The first build
failed on a narrower window (maintainer's recording, 2026-12-11): a guessed title width broke
short titles over two lines, the description and the filter grew the column above the cover, and
a size read from the list's last layout stayed small after the window grew until something
redrew. A playlist with every fact as a badge was too much: its kind and year were dropped.
**Binds:** a new fact about an album or playlist is a `badge` in that row, not another line of
text, and earns its place against the ones there. An artist or mood header that takes this shape
is a question first.

### D67. Album and playlist rows: marks after the title, links, the length and ⋯ always shown (2026-12-11, from the maintainer)
"The like is a mark, not a button" is amended by D137 (2026-12-22).

**Decision:** a row under the column header (`RowOpts.columns`) sets its title bold and follows it
with the saved mark (CheckmarkCircle03 in `primary`: your playlists holding the song, the
playlist on screen left out, a card naming them on hover, each a link) and, when the song is
liked, a filled thumb in `primary`. Each artist with a channel and the album cell are links,
underlined in the hover copy. The ⋯ always shows, muted at rest. The length is no longer a column
the picker can hide: every row ends on it. Plays, Your plays and the length sit centred under
their labels; the album stays at the start of its column (centred, it was tried and turned down).
**Why:** the maintainer wanted the marks where the eye reads the title, not at the row's end where
the web keeps them, and every row on your own playlist saying "saved in this playlist" told
nothing. The like is a mark, not a button: the track menu likes and unlikes.
**Binds:** other lists (Search, Library, History, the queue) keep the plain row until the
maintainer asks for the same there. A new mark about a song goes after the title, in `primary`.

### D68. Home's rows fill the page; aura cards; the artists' lineup and editorial cards (2026-12-11, from the maintainer)
Refines D57, D61, D62, D63.
**Decision:** every Home row reaches the page's right edge. A row whose cards stop short of it
grows them, all alike, until the last ends on the margin (up to 1.6 times; ranked shelves, the
song grid, posters and video cards keep their size), and then has nothing to page. The rows Home
fills itself ask for enough first: Top picks deals one item at a time from each shelf of albums or
playlists, round after round, up to three from a shelf and ten in all, each shelf keeping four;
Heavy rotation takes the albums played three times or more these 30 days, then those played twice,
up to twelve (`stats::top_albums`, past the Stats page's six). The lead card and the tile are one
"aura" card: the cover blurred into a small picture of its own colours, deepened so white reads
anywhere on it and stretched over the whole card, lit from the top, with the sharp cover floating
on it inset at the left, zooming inside its frame on hover. Two rows are new, after Jump back in
and Heavy rotation, and never on a mood's feed. Your artists this week (the month's when the week
has fewer than three): up to eight posters ranked from the left, each the artist's photograph
printed in two tones of the colour of the song of theirs heard most, the rank in big type, the
name and "42 plays · 2 hr 10 min" at the foot; #1 is a headliner on their banner, two posters
wide, taking what the others leave past 250 px; a poster that would come out under 150 px is left
out. Under the pointer the photograph's own colours come up through the print. The heading opens
Stats. Latest from your artists: an editorial card for the newest release of each of the month's
eight artists (newest first, from two up), the artist's banner filling a wide card, the release's
cover on its bottom right corner as its play button, "New release · 2025" or "Latest release ·
2023", the title and the artist at its bottom left. Both read the artists' pages kept in
`native-artists.json` (`ui/artists.rs`): a page is read again after three days, at most twelve a
visit, one after another, and the first failure ends the run.
**Why:** the maintainer found rows of six cards that stopped two thirds across the page empty, and
would not drop the rows to fix it. The tile's flat panel of the cover's mean colour, with the cover
fading into it, read as a grey box with a smear down its edge, and cost the cover its right
third. A lineup of the week's artists was held back by D61 because Stats kept their photographs
only while its window lived, and a request per artist on every visit was not acceptable; the kept
pages cost about twelve requests on the first visit and a few every three days after. The print
sets the row apart from every cover on the page and ties each artist to their own music; the
editorial card was the maintainer's reference.
**Binds:** a Home row is drawn to the page's width, never stopping short when it has cards to
grow (`cards::FILL`, set by Home around its rows). Home sends YouTube nothing for its own rows
except the artists' pages, and those only through `artists::refresh`. A wide card in a cover's
colours is an aura card, not a panel beside the cover.

### D69. Cards hover slower; the aura is baked to the card; the lineup is photographs (2026-12-11, from the maintainer)
Refines D25, D68.
**Decision:** a card's hover (everything drawn through `cards::surface`) lights in 320 ms and its
picture drifts closer over 700 ms, both on CSS's `ease` (`motion::CARD_HOVER`, `CARD_ZOOM`,
`card_curve`, reported with `hover::report_card`); rows, buttons and folders keep the web's 150 ms.
The aura card's light is baked at the card's own shape (a 64 px cover blurred by about a tenth of
its side, laid across the card as `object-fit: cover` lays it, 160 px wide), half again as
saturated, dimmed by brightness to a luma of at most 0.4 and deeper toward the words; no sheen
from the top, and under the pointer the light drifts closer with the cover. The lineup's posters
show the artist's own photograph at rest: no two-tone print. The editorial card's cover shows a
bare white play mark on its dimmed cover under the pointer, as Quick picks' tiles do, never an
accent disc. A card YouTube Music marks with its maker's face (`thumbnailCornerOverlay`, a
community playlist's owner, now `BrowseItem::avatar`) shows it as a 16 px circle before the
byline, which names that person first, in every card shape; never on the cover's corner.
**Why:** the maintainer found the hovers too fast on Home, the first aura weird (a 24 px square
stretched across a card twice as wide, dimmed by HSL lightness, which turns yellows olive and
every cover a shade of mud), and did not want the print. A row is crossed on the way down a list,
so it keeps the quick hover; a card is looked at. The maintainer wanted the owners' faces but not
as YouTube Music places them: on the corner the face covers the art and reads as a badge, beside
the name it says who made the playlist.
**Binds:** a card surface reports with `hover::report_card`; a row or control with `hover::report`.
Darken a cover's colour by brightness (scale its RGB), never by HSL lightness. A Home picture of
an artist is their photograph as it is: no filter at rest.

### D70. Every screen gets subtle motion wherever it earns a place (2026-12-12, from the maintainer)
Builds on D14.
**Decision:** motion is part of the polish bar, not an extra. Whoever builds or changes a screen
looks for the moments that should move (something arriving or leaving, a state flipping, a value
or picture changing, a press) and animates them with the `motion` helpers at their existing
durations and curves. Always subtle: one quiet effect per moment, no bounce, no loop for
attention, nothing the user waits on. Screens built before this rule get motion passes of their
own.
**Why:** the maintainer judges the app by feel first and wants it very polished. Animation is a
large part of that, and overdoing it hurts as much as leaving it out.
**Binds:** SCREENS.md section 4, rule 15, and its line under "Done means". The performance rules
still win: an effect stays inside D23, D25, D26, D27, D29 and the frame probe's budget. When they
rule an effect out, reshape it (a fade instead of travel, a view the shell draws) before dropping
it, and write its cost down as a lesson.

### D71. The artist page: a photograph hero, Play, the heart and the ⋯; top songs beside the latest release (2026-12-12, from the maintainer)
Refines D39 and D66's last line.
**Decision:** the artist header does not take the album's shape. The banner runs across a hero a
little over half the window tall (340 to 600 px, `hero_height`), cropped as `object-fit: cover`
with its spare height cut mostly from the foot (`cover_at`: faces sit high), clear at the top and
fading into the page over its lower three quarters only. It fades in once it lands. At its foot:
the name in the heading face at 96, 88, 80 or 72 px when one line fits a wide page, else the
album title's sizes (`name_size`); YouTube's facts as D66's badges (subscribers, monthly
audience, the channel's total views from the About shelf) and "Played N times" (this device's
plays of the artist, counted as Stats counts them); then a 56 px primary Play (the artist's
songs playlist in order), the heart and the ⋯ as 40 px bordered circles. The heart is the
channel subscription, shown signed in only. The ⋯ holds Shuffle, Start radio, Share and Block.
The top songs are one row: ranked rows, the album under each title where the song is theirs
alone, beside a column of the newest release as a lead card (`cards::lead_card`, picked as Home
picks it, `artists::newest`) and the artist's radio as a quiet row under it; under 860 px of
page the column follows the songs. The description leaves the hero for an About block at the end
of the page, with the artist's picture and four lines before More. An artist's card in a shelf
(`cards::portrait`) keeps its photograph clear at rest: the web's scrim comes in with the hover,
and the name and audience hold on a soft shadow under the words.
**Why:** the maintainer asked for a header in the spirit of a desktop player's artist page: the
photograph and the name first, three round buttons, radio kept but apart from them, and the top
songs made to use their room (five rows across the page left the plays far off). The facts are
what YouTube's reply holds that we had dropped (the views) or already had. The cards' scrim
dimmed every face at rest, and its port ran to solid black at the top where the web's runs clear;
the maintainer asked for the photographs clear and a shadow on the words instead.
**Binds:** a new artist fact is a badge in that row; a new artist action goes in the ⋯ unless the
maintainer asks for a button.

### D72. The player bar is a floating card, its buttons grouped by what they do (2026-12-13, from the maintainer)
Refines D39 and D64.
**Decision:** the bar keeps the web's three columns and the seek row under the transport, with
the times at the row's ends, inside a card that floats over the page: 68 px tall, 12 px above the
window's foot, rounded at `radius_2xl`, a border and a soft two-layer shadow, on the solid card
colour, holding the pointer (`occlude`). The page runs on under it and shows round it: the card
takes no row of the window. It is centred in the window, so the play button sits at its middle
(`bar::card_box`): as wide as it can be up to 1120 px while 16 px clear of the sidebar on both
sides, and where that leaves under 640 px it spans the window 12 px in, over the sidebar's foot.
The side panels and the player view's column run to the window's foot under it; where the card is
over one, its content stops `BAR_H` above the foot (`bar::under_card`) while its background goes
on under the card. Centring in the room between the panels was the first version: the maintainer
read it as off-centre, and the panels stopping above it left a strip of page showing under them.
Every scrolling page, the sidebar's playlists and the now-playing stage leave `BAR_H` (the card,
its margin and 8 px of air) under their last row, and what floats at the page's foot itself (the
selection bar, Home's way up) sits `foot(cx)` higher while the card is up. No cover colours
behind it, and none on its edge: the border is the accent at 30% over the card. The cover's own
colour was tried there first and dropped: a bright red or pink cover made a neon line however far
it was toned down. The cover is 44 px and, like the title, opens the song's album, dimming a
little under the pointer. By the
card's width, the heart leaves for the ⋮ menu under 700 px (860 at first: half a 1920 px screen lost it), the volume's slider under 900 (the
speaker still takes the wheel and shows the level; D80 narrows it before it goes) and save under 1000; the transport takes a
quarter again each side's share. The buttons are grouped and each kind speaks one way:
- Transport: prev and next as foreground icons, a 32 px primary play whose 20 px play and pause
  glyphs cross over (at 18 px the pause bars fell on half pixels and blurred). The transport and the seek track span the cover's height (6 px over the play button
  matching the seek row's air under its track), so the play button never rides up to the card's
  top edge.
- Modes that stay on (shuffle, repeat): `bar::mode`, muted while off, the primary colour and a
  dot under the icon while on, fading in.
- The sound: the speaker (its icon follows the level in three steps; a click mutes) and the
  level, read out beside it while hovered or dragged. Tempo, pitch and reverb have no button: they
  are in the ⋮ menu, ticked while one is on.
- The views (lyrics, queue, the player view): 28 px `bar::view_chip`s close together in one
  rounded well; an open one fills with a primary wash and takes the colour (in the tabbed player,
  lyrics and queue are its tabs). Two open chips keep 2 px between them, or their washes touch.
- The song: the heart, save and the ⋮, 28 px each, close together. A song already in one of your
  playlists carries the table rows' saved mark right of its title (D67), naming them on hover;
  save keeps its plus.
- Every control with an app-wide key shows it in its tooltip as the kit's key chip
  (`bar::hint`): Space, Ctrl+D/F/S/R/L/M/E, ⌘ on macOS.
The title and artist fade in with each new song. Under the pointer the title fades to the primary
colour and an artist from muted to the foreground; nothing is underlined. The seek fill glides:
`bar::coasted` runs mpv's position on between its ticks (about four a second), holding after
750 ms without one; the bar sets the seek every quarter pixel of travel and at least ten times
a second (a slow fill's part pixel stepped visibly at 4 to 5), at most 30, only while playing; and `widgets::range` paints the pixel the fill ends in at the
share it covers (quads snap to whole pixels).
**Why:** the maintainer found the old bar flat and every button the same basic ghost circle. Two
takes were rejected first: a top-edge seek line with a time bubble and the times beside the
transport, then the classic bar on the cover blurred across it; the maintainer dropped the cover
colours and asked to try the floating card, then for the page to show round it ("it just feels
like a normal div") and for it to be narrower than the window, though not as small as a compact
pill. Grouping says what a control is before it is read: a mode you switch, a place you open,
the sound. The key chips teach the shortcuts where they are used. On the third take the
maintainer asked for a lower card, the effects out of the bar, the saved mark by the title with
save kept as it is, tighter clusters, a fill that moves smoothly rather than hopping, a better
hover than an underline, and the cover's colour on the card's edge.
**Binds:** a bar control that stays on is a `bar::mode`; a view it opens is a `bar::view_chip` in
the well; a control with an app-wide key goes through `bar::hint` with that key. The card's room
is `BAR_H` (`CARD_H` and its margins): a new scrolling page or view leaves it under its last row
(`.pb(px(super::BAR_H))` on its `list`), and something floating at the page's foot adds
`foot(cx)`. The seek row stays under the transport. Theater's dock and the mini player keep their
own rows.

### D73. The sidebar: the nav, then the library in sections that fold, and a rail of icons (2026-12-13, from the maintainer)
Refines D10.
**Decision:** the web's labelled nav stays (Home, Search, Library, Stats, Settings, lit by the bar
at its edge), under the name and three buttons: Discord, light or dark, fold. Under a rule comes
"Your library": Find (Ctrl+Shift+F) and New Playlist as icons, the find field while it is open
(Enter opens the first match, Escape closes it; it grows open and folds away), and kind chips
(Playlists, Albums, Artists, sharing the row; any of them at once, each click toggles one, none on
lists every kind; signed in only; maintainer, 2026-12-13). The library is a `list` of sections that
fold, each remembered (`native_sidebar_shut`):
- Pinned: up to six, in the order pinned (`native_sidebar_pins`), from Pin to top and Unpin in a
  row's menu. A pin the library no longer has goes once its list has loaded without it.
- Recently played: five from Jump back in's list (`home::recents`), none pinned, no count.
- Playlists: library order, recently played or A to Z from the heading's sort
  (`native_sidebar_sort`); On Repeat and Liked Music lead the two sorts of ours.
- Albums and Artists: shut until opened; opening one (or its chip) asks YouTube once a run.

A row is a 40 px cover, the name and the count (a playlist's owner dropped, as `rowSubtitle`), and
a ⋯ that fades in. The cover plays on hover, or pauses and resumes the playlist the queue plays
from, which has its name in the primary and a still speaker (#646). The page open is lit with the
hover wash. A song row dragged onto a playlist adds it as Save to playlist does, and onto Liked
Music likes it; a row that takes it lights while a song is over it. The dragged song is a card of
its cover and title, the cover under the pointer wherever the row was taken (`queue::Ghost`, the
queue's reorder too). Let go on a row, the cover shrinks from the pointer into the row's art over
220 ms, then the art pops to 110% and back (the heart's pop, a quarter as big) and the row flashes
(maintainer, 2026-12-14). The
sidebar folds to a 64 px rail (its button, Ctrl+B, remembered in `native_sidebar_folded`, and
always under 1024 px, the web's `lg`): the nav as icons, New Playlist, then the pins and the
playlists as covers, names in tooltips, the playing one ringed. Folding fades the content in;
a part opening fades its rows in.
**Why:** the maintainer asked for a complete redesign of the sidebar, as friendly as it can be,
with another desktop player's sidebar as a reference to take ideas from and not to copy, and picked this
direction over an icon rail beside a library panel and over the old list with additions. A long
library needs structure (pins, recents, kinds), a way to find a name and an order of the user's
choosing; a narrow window needs its room back. The maintainer took every extra offered: find,
the rail, the sort, and dropping songs on a playlist.
**Binds:** the sidebar's width is `sidebar::width(window)` (`width_in(w)` from a window width),
never a constant: every page sizes itself from the window less that, and a change of width calls
`window.refresh()` so cached pages measure again. A track row is a drag source of
`sidebar::Dragged`; anything else that takes songs by drop takes that type.

### D74. No focus halo: a field tints its border, a control shows its line on keyboard focus only (2026-12-13, from the maintainer)
The kit's 3 px halo round a focused control is off (`theme.focus_ring = false` in `theme::apply`).
A focused text field (or anything else with a border) draws its border in the ring colour; a
borderless control (a button, a switch) draws the kit's 1 px focus line only when the last input
was the keyboard (a `LIMUSIC` patch in the kit's `styled::focus_style`), so a click leaves nothing.
**Why:** the maintainer found the halo round every clicked button and focused field annoying,
everywhere in the app. Tab still shows where focus is.
**Binds:** never turn the halo back on for one control; a new focus mark goes through
`focus_style`.

### D75. Adapt colors to artwork: the theme takes the cover's colour in one step, never a fade (2026-12-13)
**Decision:** "Adapt colors to artwork" (Settings, Appearance, Colors; `native_artwork_accent`,
off by default) works as the Tauri app's: the playing cover's colour, picked as `pickAccent` does
(`room::cover_colour`, read off the bar's 120 px cover, so it costs no request), becomes the
accent and the hover wash, banded for light or dark (`theme::to_accent`, AMOLED always dark), and
tints the fills `.art-tint` in layout.css names (background, card, popover, secondary, muted,
sidebar), read out of that file. Text, borders and rings keep the preset's. A grey cover, or none,
gives the theme its own back. The shell reads the colour in its render (`Shell::follow_art`) and
applies the theme after the frame; a light or dark flip, or a new preset, bands it again.
**Why:** the Tauri app's hint promises a fade between tracks, but it has changed in one step since
#217. A fade here would cost more than a restyle: every bake keyed on a theme colour (the lit room,
Home's light, the album, playlist and library washes, Search's mood tiles) would run again on every
frame of it, several on the main thread. In one step each runs once per song, and the room and
Home's light already crossfade between their bakes, so the parts that carry the cover move anyway.
**Binds:** never animate the theme's colours. A bake keyed on a theme colour runs again on every song
change while this is on: keep it cheap or off the main thread.

### D76. Toasts: a face of our own over the kit's stack, just above the player bar (2026-12-13, from the maintainer)
A toast keeps the kit's notification stack (sonner stacking, pause on hover, the slide) and draws
its own face: the kind's icon (HugeIcons, the web's three) on a tinted 32 px disc, the message in
medium weight up to three lines, and the card lit from the icon's side in the kind's colour, an
opaque gradient over the popover colour with a border tinted the same. It sits centred 12 px above
the player bar's card, or 12 px from the window's foot when nothing plays, at 400 px wide.
**Why:** the maintainer found the kit's plain card lackluster, and it floated 160 px up, the web's
`bottom-40` carried over from a bar that no longer exists (D72), leaving a gap under it.
**Binds:** every toast goes through `toast::error`, `success` or `info`, never `push_notification`
with a kit `Notification` of its own; a new kind adds its icon and colour in `toast.rs`.
**Later (2026-12-23):** a toast shows over an open dialog and its dimmed backdrop, as the web's does
(it was drawn under both, unreadable while Settings was open), and under menus. Patched in the
vendored kit's `root.rs` and gpui-base's `dialog.rs` (`LIMUSIC`): a kit bump carries both over.

### D77. The titlebar: a search field in the middle, status only for what is on (2026-12-13, from the maintainer)
The bar keeps back, forward and refresh at the left. The middle, where the web prints the app's
name, is a real search field with Home's typeahead under it (`suggest`), Enter on the search page.
It is centred on the window, up to 520 px, measured from where the bar's two sides end each frame
(`topbar::place`); where centring would leave it under 320 px it centres in the free space, and
under 220 px of space it folds to a search button that opens the palette. At its right, Ctrl and K
as two keycaps (Cmd K on macOS) name the palette and open it; once something is typed, a clear
button takes their place. Its own frame (28 px, the accent ring when focused) holds a bare kit
`Input`, so the icon and the text share one centre line. The field and the
palette both open links: a pasted YouTube Music or Listen Together room link turns the panel into
one row that opens it, and focusing the empty field (or opening the palette) offers a link already
on the clipboard. The web's Open link button and dialog are not carried over. Discord's mark is
the web's filled `DiscordIcon.svelte`, not the HugeIcons outline, everywhere. At the right, Discord and Last.fm each show only while switched on (presence on, an account
connected): Discord's dot says whether the Discord app is listening (green) or not (amber), Last.fm
carries a tick, and each opens a card with its status, its Settings tab and a way to turn it off.
Then Listen Together, theater and the mini player, a hairline, and the account: a filled Sign in
pill while signed out, a round chip with the picture when signed in.
**Why:** the maintainer asked for a redesign with link pasting, Discord and Last.fm status that
stay out of the way for people who use neither, and sign-in up front, and picked this of three
directions; after the first look, a field that only opened the palette was turned down for one
that searches in place. The web's bar showed both integrations to everyone and spent a button on a dialog the
palette can host.
**Binds:** a new integration in the bar shows only while it is on, as `topbar::Status`; a new way to
open something by link goes through `palette::link_of`, not a dialog of its own.

### D78. Memory, second pass: Vulkan alone, a smaller cover cache, a video let go in seconds (2026-12-13, maintainer)
The vendored wgpu layer is `vendor/gpui-fast-wgpu` since D81 (2026-12-14).
**Decision:** four changes. GPUI's wgpu layer is vendored (`vendor/gpui-pre-wgpu`, edits marked
`LIMUSIC`) so the instance starts with Vulkan alone; GL (EGL) is added only when no hardware Vulkan
adapter can drive the window, and on a lost device. The cover cache (D51) keeps 16 MB of decoded
covers past what is on screen, swept every 8 MB of new ones (was 64 and 16). A music video's GL and
mpv render contexts go 5 s after the picture leaves the screen (was 60 s, D44). mpv starts without
its built-in Lua scripts (stats, console, select, commands, positioning, context menu).
**Why:** the maintainer's test build read about 400 MB at start, 650 to 750 MB while playing and
870 MB with a video, held for a minute or two after it (btop, which shows resident memory with file
pages, so about 200 MB above Mission Center's number for the same process). Measured on the same
machine (GTX 1060, Wayland) with a copy of a real profile, release builds, swap off:
- At start, EGL's adapter probe loaded Mesa's EGL, its gallium driver and LLVM next to NVIDIA's EGL
  libraries: 50 MB resident (248 to 198 MB at idle, offline, repeated), never drawn with.
- A heap profile of a real session (Home, Liked Music scrolled, shuffle, the player view, three
  skips, back Home) held 186 MB live at the end; 87 MB of it was decoded covers, the most the cache
  allowed, then 9 MB of kept downloads, 9 MB of the Japanese dictionary, 8 MB of shaping tables.
- A 720p video took the process from 202 to 555 MB (NVIDIA mappings +187, heap +70, EGL and Mesa
  libraries +46) and held it all for the 60 s grace. Software decoding saved nothing (the GL context
  is most of it). After the release, about 100 MB stays: the EGL and Mesa libraries, which stay
  loaded once mpv has used them, and the driver's own pages.
- The Lua scripts: six threads, 2 to 5 MB.
Together, same scenario on the real profile (that run also capped glibc at 4 arenas, which is not
shipped: it cut held-but-free memory by about 5 MB, too little for the lock contention it risks): idle Home 291 MB resident (was 389 to 406), malloc in use
89 MB (was 126); playing, back on Home a minute later, 417 MB (191 MB anonymous, was 272), malloc in
use 116 MB (was 190). A page more than about one back shows its covers again from the kept downloads,
decoded once more; nothing is downloaded twice.
**Binds:** a GPUI bump re-vendors `gpui-pre-wgpu` and carries the `LIMUSIC` edits over, as with the
kit (D34). Measure memory with resident and anonymous memory both, swap off, and say which one a
number is: btop shows resident memory, Mission Center leaves file pages out.

### D79. Comments are a tab of the player view, and nowhere else (2026-12-13, from the maintainer)
Its open question (comments with the player's tabs turned off) is settled by D106 (2026-12-18).
**Decision:** the playing track's comments are the player view's third tab, after Queue and
Lyrics, in the new and classic layouts. The player bar has no comments button and there is no
comments side panel, unlike the Tauri app. The requests and the session that remembers who each
token was issued to live in core (`comments.rs`, moved out of the Tauri commands, D2). The tab
fetches only while it is drawn and follows the playing track from `render`, so it never asks
again for a track whose comments it holds or failed on: only Retry and Reload do.
**Why:** the maintainer wants the bar kept to what plays; comments are something you read with
the view open.
**Binds:** no comments control in the player bar, the mini player or theater mode. With the
player's tabs turned off (Settings, Appearance) the native app shows no comments; that is open
until the maintainer settles it.

## Open questions (the maintainer's to settle; move to a decision once answered)

- (none open; Phase 4's exit settled by D36)

### D80. The bar's card keeps clear of the right-hand column when it has room (2026-12-13, from the maintainer)
Amends D72.
**Decision:** with a column open at the window's right (the player view's tabs beside the new
layout's stage, or the side panels that take their width from `lg` up), the card stays out of it
while the room between the sidebar and that column holds its least (640 px): it is centred in that
room, up to its 1120 px cap, and the column runs uncovered to the window's foot. With less room
than that, it floats over the column as D72 has it, and the column's content stops above it. The
classic layout's tabs (in its padded row), enlarged lyrics and the panels that float behind a scrim
under `lg` keep the card over them. The card narrows into the room and widens back over `normal`
as the column comes and goes (`now::beside`, `bar::card_box`). The volume's slider shrinks with the
card's right side, from 100 px down to 48, before it leaves for the speaker alone (`bar::slider_w`):
at 900 px it went while there was room for most of it.
**Why:** the maintainer did not want the card over the queue, and wanted the list to reach the
window's foot. D72's first version, centred between the panels, was turned down for leaving a strip
of page under panels that stopped above the card; here the column itself runs to the foot, so no
page shows under it. On a small window the overlap is accepted.

### D81. GPUI is gpui-fast, upstream GPUI with frame work retained (2026-12-14, maintainer)
Amends D4 (the engine) and D78 (which crate holds the `LIMUSIC` wgpu edits).
**Decision:** `gpui-fast =0.1.15` and `gpui-fast-platform =0.1.15` replace `gpui-pre` and
`gpui-pre-platform` 0.3.12, through the kit's own `gpui-fast` feature on `gpui-component` and
`gpui-base`. The dependency keeps the name `gpui`, so no app code changed. GPUI's wgpu layer is
vendored as `vendor/gpui-fast-wgpu`, with D78's `LIMUSIC` edits carried over and its headless
instance (`fast/rounded_clip.rs`) given GL as before.
**Why:** gpui-fast (Longbridge, who also make the kit) keeps upstream's API and draws a frame from
the last one: a view whose inputs did not change is not rendered, laid out or painted again, and
scrolled content is reused at its new offset. Its own measurement on the kit's gallery: scrolling
CPU down 37% on average. The maintainer compared both builds by hand and saw CPU and memory both
fall. Going back is the same manifest change. 0.1.15 is the newest the kit 0.9.1 builds against
(0.1.16 adds a blanket `IntoElement` impl the kit's own impls conflict with), and it sits on the
same gpui-pre 0.3.12 crates, so nothing else moved.
**Binds:**
- State a view draws changes through `update`, never in place behind `read` (SCREENS.md section 4).
- Kit 0.9.1 still builds `gpui-pre`, unused (a required dependency there): build time and binary
  size are not comparable with builds before this. gpui-fast's later work (Zed's renderer rewrite,
  presses without redrawing every view) needs kit 1.0, a bump of its own that re-vendors D34's tabs.

### D82. A card grid fills its row (2026-12-14, maintainer)
Amends D33 (the grid follows `.card-grid`).
**Decision:** a card grid's columns still come from `cards::columns` (160px cards, 16px gaps), but
the room left after the last whole card spreads alike over the cards (`cards::fill`) instead of
sitting at the row's right. Every row is cut the same, the last included, so its cards stay under
the columns above; the grid skeleton is cut the same. The width is `detail::page_width` less the
page's padding, so an open side panel narrows it. Stats' Top albums keeps its 6, 3 and 2 columns
and fills them, as the Tauri page's `grid-cols-*` does.
**Why:** the web's `repeat(auto-fill, 10rem)` left up to a card's width of dead space at the right
at every width between two column counts, and it showed while resizing. Home's shelves already grow
to the edge (D68) and the mood tiles already fill (`repeat(auto-fill, minmax(...))`), so the
grids were the one surface that did not.
**Binds:** a new grid passes its width to `grid_row` and its skeleton. Its list needs no re-measure
on resize: a list forgets its rows' heights when its own width changes.

### D83. A port goes past the Tauri app, never stops at a copy (2026-12-14, maintainer)
Sharpens D39.
**Decision:** porting a feature means doing it better than the Tauri app does. Before building,
list what the Svelte version does badly or could do better (the flow, the design, speed, memory,
edge cases, error states, the architecture) and build every improvement found, without waiting to
be asked. A faithful copy that works is not finished. Only a pure matter of taste with no clearly
better answer goes to the maintainer first.
**Why:** D39 made matching the default and improving the exception. The maintainer wants the
reverse: the move to GPUI is the chance to fix what the Tauri app got wrong, screen by screen.
**Binds:** every port lists its improvements over the Tauri app in its PR. Karaoke is the first:
the command glue the Tauri app kept in its commands moved into `limusic_core::karaoke_ctl`, which
both apps call; Settings lists every quality tier with its own download, cancel and delete (the
web managed only the tier picked, and locked every delete while karaoke was on); both two-click
actions fall back after three seconds (the web's delete never did); the lyrics button's dot turns
destructive when the song playing could not be prepared; Download answers at once instead of
waiting for the first progress event.

### D84. Library opens on an overview; its lists of cards sort and show as a grid or a list (2026-12-14, maintainer)
**Decision:** Library's All tab is no longer every card in one grid. It is an overview: Liked
Music, On Repeat, the most played saved albums, then the newest saved albums and playlists, up to
ten past what Recently played shows, as Home's Top picks cards at their size, each under why it is
there (`Shape::Picks`; three cards grew to fill the row and read far too big), then Recently played
(where plays last started, Home's Jump back in list, as Latest from your artists' editorial cards:
the artist's kept photograph, matched by channel or by name, else the cover itself, sharp; never the
blurred aura, which read as mud on every editorial card; the kind and when it was last played over
the title, `Shape::Feature`; the maintainer's pick over the first build's wide cards and tiles,
2026-12-14), Playlists,
Albums and Artists as shelves whose headings open their tab. The cards under the lead leave the
lead's out. Every other list of cards (Playlists, Albums, Artists, Subscriptions, uploaded albums)
has a tools row: its own filter, a sort kept per list (`native_library_sort_<list>`), and a grid or
list view kept for all of them (`native_library_view`). The list view draws `cards::list_row`.
Recently played and Most played read this device's listens per album and artist
(`limusic_core::stats::Heard`); a playlist's plays are not counted, so it sorts by where plays
started from it and offers no Most played.
**Why:** the maintainer picked this over a refined grid and a list-first page. One grid of
hundreds of mixed cards said nothing about what you play; the overview leads with it, and a long
list needs a way to find and order things that YouTube's order alone does not give.
**Binds:** a new list of cards a user keeps (saved, uploaded, subscribed) gets the same tools row
and both views. Library cards mark what plays (`cards::NOW`), as Home's do.

### D85. A page's list holding hover surfaces reads its offset in render (2026-12-14, maintainer's report)
Amends D81 (gpui-fast) for the hover layer (D24, D25).
**Decision:** every view whose `list` holds hover surfaces (`hover::report`, `cards::surface`)
calls `hover::follow_list(&self.list)` in its `render`: Home, Search, Library, Grid, Stats, Detail
and History. The read costs nothing; what it buys is that gpui-fast lays the rows out again on
every scroll step instead of moving their last frame.
**Why:** gpui-fast composites a list that only scrolled from its last frame, without laying its
rows out, unless the view that holds it read the list's offset while rendering (it then takes the
content to depend on the offset). A hover surface tells the layer where it is only when laid out,
so on a composited list the lit copy hung where its card had been. Home, Search, Detail and History
read the offset for their own reasons (the way back up, the pinned field, the pinned header), which
is why only Library and Stats showed it. The first fix, `hover::WHEELS`, hid every copy on a scroll
until its card was laid out again; on a composited list that meant a blink and the zoom playing
again on each wheel step. Library now scrolls the way Home always has, at Home's cost.
**Binds:**
- A new page, or a list of surfaces inside a panel, calls `hover::follow_list` in its render.
  Removing a page's own offset read never removes this call.
- `hover::WHEELS` stays only as the fallback for a list that misses the rule: there a copy blinks
  instead of hanging. A blink on scroll means a missing `follow_list`, not a hover layer bug.

### D86. Preview releases on the releases page, updating themselves on a channel of their own (2026-12-15, maintainer)
Its archives, the folder swap and the bare platform keys are superseded by D87 (2026-12-15).
Supersedes D36's and D50's ban on release, updater and packaging work. D36's beta call stands:
parity and a second comparison still come before the app is called a beta or offered to Tauri
users.
**Decision:** the maintainer moves the native app from 14-day CI artifacts to preview releases,
because testers on Windows 10 and 11, Linux and macOS report it runs everywhere, with only rare
UI bugs. Versions run `2.0.0-alpha.N` (the maintainer's pick: the next major, above every 1.x).
`native-release.yml` builds through `native.yml` and leaves a draft prerelease `native-v<version>`
holding one signed archive per system (the test builds' formats: tar.gz on Linux and macOS, a zip
on Windows, each a `limusic-native/` folder) and a `latest.json` in the Tauri updater's format,
signed with the Tauri app's updater key. The maintainer checks the draft, publishes it and copies
its `latest.json` onto the permanent `native` prerelease, which is the only manifest the app reads.
The app asks 10 s after launch and every 6 h (skipped with the shared `update_banner` switch off),
shows a banner at the window's foot and the result in Settings, About, and on Install downloads
with its progress, checks the signature (`minisign-verify`, Tauri's own check), swaps every file of
the folder in beside the running binary (the old ones kept as `*.limusic-old` until the next launch,
all put back on a failure), starts the new copy and quits. The new copy waits for the old one to
exit, through a pipe on its stdin, before it claims the single-instance name. A cargo build, or a
copy in a folder the user cannot write, gets the download page instead.
**Why:** a build that updates itself reaches more testers than an artifact behind a GitHub login
that expires. One workflow builds every system, so the manifest is written once and never merged
from three runs, the Tauri flow's race. The signing runs in a job that compiles nothing, away from
third-party build scripts. Prereleases with `--latest=false` under their own tag prefix and
manifest never reach the Tauri app's updater, its beta channel or the website's links. The
maintainer picked shipping the test builds' formats first over waiting for proper bundles.
**Binds:**
- The app only takes a newer version than its own: there is no rollback, a broken preview is fixed
  by the next one. Dev builds and test builds ahead of the channel are never offered an older one.
- `native/Cargo.toml`'s version is the release's; bump it before running the workflow, which
  refuses a mismatch or a version already published.
- Any new file a build needs goes in the `limusic-native/` folder of each archive: the updater
  swaps that folder's entries and nothing else, and refuses an archive without the binary.
- A proper bundle (a macOS `.app` with libmpv inside, a Windows installer, a Linux AppImage) changes
  what is swapped: the `.app` must be swapped whole, never file by file inside it (its signature
  covers the bundle). That work is PARITY's packaging item.

### D87. Previews ship as installers, and update in the shape they were installed in (2026-12-15, maintainer)
Supersedes D86's archives (a tar.gz or zip of a `limusic-native/` folder) before any was published.
**Decision:** a tester downloads one file and runs it. Windows gets a per-user setup (NSIS, no admin
prompt, into `%LOCALAPPDATA%\Programs\Limusic Native`, a Start menu entry and an uninstaller),
macOS a `Limusic Native.app` in a .dmg with libmpv and everything it links inside, Linux one
AppImage holding the app and its sign-in helper and no library. An installed copy updates in that
same shape: on Linux the new AppImage is written beside `$APPIMAGE` and renamed over it; on macOS
a `.app.tar.gz` unpacks beside the bundle, which is swapped whole and kept as `.limusic-old` until
the next launch; on Windows the new setup runs with `/S /UPDATE` once the app has quit, waits up to
30 s for the exe to be free, installs over it and starts it. A copy not installed that way (a cargo
build, a loose folder) gets the download page. `latest.json` carries only the installers' keys, by
the Tauri updater's names: `linux-x86_64-appimage`, `windows-x86_64-nsis`, `darwin-aarch64-app`.
The packaging is hand-rolled in `native/packaging/` and run by `native.yml` on every push, so test
builds come in the same shapes.
**Why:** archives meant unpacking, `brew install mpv` on a Mac, and a folder kept somewhere
writable: too much for testers. The Windows setup, rather than a zip swapped file by file, keeps the
uninstall entry's version right, lets the installer alone decide what is on disk, and drops the two
Windows paths that had never run (renaming the running exe and DLL, the stdin pipe on a GUI exe).
cargo-packager was turned down: its AppImage bundles libraries through linuxdeploy (the Tauri app's
KI-8 and KI-9), its `.app` still needs dylibbundler and a re-sign after it, and its NSIS template
has no wait-then-install-then-start mode. The first public preview is 2.0.0-alpha.2: every copy
that says alpha.1 is a folder build, so a version alone tells which shape a report came from.
**Binds:**
- Test builds before alpha.2 read the bare `linux-x86_64`, `windows-x86_64` and `darwin-aarch64`
  keys and can only unpack a tar.gz or zip. Those keys never come back: such a copy reports no
  build for its system rather than download a file it cannot install.
- A file a build gains goes into each package: the AppImage script, the setup's file list and its
  uninstaller's (both in `installer.nsi`), the .app through `bundle.sh`.
- The AppImage bundles no library. The app runs on the system's libmpv 2, WebKitGTK 4.1 and glibc
  2.39 or newer.
- The macOS bundle follows `macos-release.yml` step for step (dylibbundler, the libavfilter with
  rubberband for #944, rpath dedupe, ad-hoc signing inside out, the guards). A change to one is a
  question about the other. Its floor is the runner's macOS, in `LSMinimumSystemVersion`.
- Both Windows exes import the Visual C++ runtime (`vcruntime140.dll`, `vcruntime140_1.dll`), which
  the setup ships beside them. The exe carries its icon (`build.rs`): GPUI loads icon 1.
- Uninstalling never touches the profile, which the regular app shares. The two apps keep separate
  install folders, uninstall entries, `.app` names and bundle ids (`com.limusic.native`).

### D88. Notifications: one bell, notices kept on disk, no YouTube request of their own (2026-12-15, from the maintainer)
**Decision:** what comes in for the listener goes to the bell, a button in Home's header beside
History (the maintainer's place for now), whose card lists the notices newest first: the update on
offer with its install button, the update that just installed with its notes, new releases from
the artists the account subscribes to, and what reviewers decided about the listener's Limusic
Lyrics. A count over the bell says how many are unread; opening the card reads them all, and their
dots stay while it is open. A release is new when a subscribed artist's page, read again, lists a
release card dated this year or last that it did not list before; the first read of an artist only
learns what is there, and a release once known is never new again. Reviewers' notes are Limusic
Lyrics' own (`/v1/me/notes`), which keeps what is read for both apps.
**Why:** the web has no inbox: the update is a banner, a reviewer's note a toast and a Settings
section, and a release from an artist you follow is never told at all. YouTube Music's own inbox
has no endpoint we can rely on, and asking for every subscribed artist's page on every look would
be bulk traffic on the listener's address. The pages Home already keeps (`artists::refresh`, read
again after three days, at most twelve a look, one look 90 s after launch and every six hours,
the first failure ending the run) cost nothing new.
**Binds:**
- A new kind of notice is an `Item` kept in `native-notifications.json` (something that happened
  once) or an `Entry` drawn from state another module keeps (something that holds until it
  changes, like the update on offer). It never polls YouTube on its own.
- `artists::refresh` is the only reader of artists' pages for Home and the bell, one run at a time:
  two at once would each rewrite the file without the other's pages.
- The view that draws the bell observes `bell::model`, so the bell moves without its logic.
- The update banner stays (D86): the bell lists the update whether or not the banner's ✕ was
  pressed, and the `update_banner` switch still turns off the check behind both.

### D89. The lyric editor: drafts as files, its keys through the interceptor, its playhead above the page (2026-12-16, maintainer's brief)
**Decision:** the editor (`ui/editor.rs`, `Page::Editor(video id)`) is one page view over
`editor/model.rs`, which holds every timing rule as plain functions with tests. A draft is a JSON
file per song in `lyric-drafts/` beside the database, in the web's `packDraft` shape, written
400 ms after a change and moved into place whole; leaving the page writes it at once. While the
editor is the page its keys come first in `keys.rs`'s interceptor (F/J tap, ↑/↓ lines, R, L, B,
V, E, digits, Ctrl+Z/Y, Ctrl+C/V for timing, Alt+↑/↓ to move a line); the interceptor has no
`is_held`, so it only arms an F/J tap and lets the key on to the shell root's capture key-down,
which taps unless `is_held`: a held key is one tap. (Until 2026-12-18 a key-up freed the key;
Windows can drop a `WM_KEYUP`, which left F or J dead for a tester.) The word track's playhead is `editor::Playhead`, a small view the shell draws above
the page at the bounds the track's canvas writes in prepaint, as `Picture` does for video (D44):
a playing song redraws that view every frame and the page only when the lit word changes (a 25 ms
tick looks). The tempo the editor sets and its crossfade hold are given back when the page is
left. Beyond the web: undo and redo, timing kept through text edits, copied timing for a line or
a Shift-picked section, word blocks that move whole, each word's length, a filter over the lines,
lines and breaks added above, a line moved with its neighbour, a line's timing cleared, 0.25x, more
singers with names, and the "every line is timed" moment as a note, not a screen.
**Why:** the maintainer asked for the editor ported, redesigned and improved, with the requests in
Discussions #864, #896, #959, #924, #966, #897, #895, #874, #909 and a Discord request to swap
lines. A file per draft survives a crash and needs no schema; the web's shape lets a later import
read a web draft as it is.
**Binds:**
- New timing rules go in `editor/model.rs` with a test, never in the drawing.
- Anything else that must move every frame on a page follows the playhead: its own view above the
  page, fed bounds through a cell.
- The reviewer's "Fix before approving" comes with the review page and starts the editor from the
  submission, never from a draft.

### D90. Limusic Lyrics counts views with a beacon, once a day per listener (2026-12-16, maintainer's brief)
**Decision:** core's `get_lyrics` tells the service when it showed a community lyric (`POST
/v1/lyrics/{id}/views` with the revision), at most once a day per song per running app, from both
apps. The service counts a revision once per client (the same pseudonym its rate limits use) per
UTC day and keeps only today's marks. `/v1/me` carries the account's total; `/v1/me/lyrics` lists
each lyric it sent with its own count. Plain approvals reach `/v1/me/notes` only when the app asks
with `?approvals=1`, which native does and 1.4.x does not, since that one reads every approval
without a reason as a fix.
**Why:** the maintainer asked contributors to see how many listened. Lyrics answers are cached at
Cloudflare for an hour and in the app for a week, so counting requests at the origin counts almost
nothing; a beacon counts listeners. Listeners behind one shared address count as one.
**Binds:** the phone app owes the same beacon. A new count on the service is read through
`MyLyric` or `Account`, never by counting requests.


### D91. The lyric editor is a studio, a held word freezes its track, and the team has its own page (2026-12-16, maintainer)
**Decision:** the editor reads as one studio: a header with the song, the progress and the
actions; the line being timed large on a stage between its neighbours; the word track under it as
a timeline with a song map; the transport and options in a dock; the line list as a side sheet
that hides on narrow pages. Its preview fills the room the editor had, at the expanded lyric size.
The start screen is one column: the song, three steps, a radio list of what each source found with
the sources that found nothing folded into one line, then three equal tiles (paste, open a file,
mark instrumental). While a word or an edge is held, the track keeps the scale it had at the press
and every step is computed from the words as they were then (`track::Hold`); edges snap to a
neighbour within 7 px. A word dragged by its body comes away from its neighbours whole: one it
leaves keeps its time, one it runs into is pushed along with its length kept, never past the
song's ends. Settings › Contributing opens the lyrics team as `Page::Team`, for admins and review
leads: staff and top contributors with their review record, role changes and bans, a name search.
**Why:** the maintainer found the first editor hard to read, its word drag jumpy (the track
rescaled under the pointer as an edge moved) and its start screen misaligned, and asked for the
team panel the Tauri app has, redesigned. A team list with review records needs a page's width,
not a Settings tab.
**Binds:**
- Anything else dragged against a scale that the drag itself changes freezes that scale at the
  press (SCREENS.md section 7).
- Moving a word never shrinks or deletes another one; a new timing rule that would goes back to
  the maintainer.
- The review page, when built, is a page of its own beside `Page::Team`, reached the same way.

### D92. On Wayland the mini player is a fixed-size floating window, through a vendored GPUI Linux backend (2026-12-16, maintainer)
**Decision:** D54's layer surface is gone: on Wayland the mini player is a plain window, as on X11
and GNOME. GPUI's Linux backend is vendored (`vendor/gpui-fast-linux`, edits marked `LIMUSIC`) so
that a window opened with `is_resizable: false` sends its size as both its minimum and its maximum,
on open and on every `resize`, as GTK does. Hyprland, sway and niri float such a window, and the
card's press moves it through `start_window_move`, the compositor's own drag. Wayland still lets no
client place a window: the compositor picks the spot (Hyprland centres it) and none keeps it above
other floating windows; a rule for its title ("Limusic Mini Player", #362) does both, as for the
Tauri widget.
**Why:** the maintainer found the GPUI widget pinned while the Tauri one drags. A layer surface was
made draggable first, by moving its margins under the pointer: Hyprland runs its `layersIn` slide
on every change of a layer surface's position (`setBox` in 0.57.2), so the widget chased the cursor
in half-second slides and juddered. Only a `noanim` layer rule in the user's own config stops it.
No GPUI release (0.1.15 to 0.1.23) can ask for a fixed size or move a layer surface.
**Binds:** a GPUI bump re-vendors `gpui-fast-linux` and carries the `LIMUSIC` edits over, as for
the wgpu layer (D78). A small window that should float on a tiling compositor (picture-in-picture)
is opened with `is_resizable: false`. A layer surface is for what stays put: it cannot be dragged
smoothly on Hyprland.

### D93. The review page is a split, decisions wait five seconds, and a fix is approved from the editor (2026-12-16, maintainer's brief)
**Decision:** `Page::Review`, reached from Settings › Contributing (a card with the waiting count)
like `Page::Team`. From 860 px of content the queue (320 px) and the open submission share the
page from the start; below that one of them shows at a time. The queue filters by kind with
counts. An open one has four views: Lines (numbered, an edit's changes marked in place, removed
lines where they were), the player's lyric view, Changes (each row jumps to its line and plays
it), and the live lyric. A "Worth a look" card lists what the reviewer should check (a late first
line with no break, a long silence, a word with no length, a line past the song's end), each
jumping to its line. A decision leaves the queue at once and opens the next unclaimed one, but is
only sent after five seconds, with Undo and Ctrl/Cmd+Z meanwhile; leaving the page sends it at
once. Reject reasons are presets that each add or take back their sentence. "Fix before
approving" opens the editor on the submission (`editor::open_to_fix`): no draft is read or
written, the send button approves with the fixes under the author's name, and the page opens the
next one when it comes back. Keys: A approve, R reject, E fix, arrows step through the queue.
**Why:** the maintainer reviews every day and asked for the reviewer's side to move from the Tauri
app, better than it. The web page jumps from a table to a split when one opens, numbers no line
(#878), shows an edit's changes only in a separate tab, and sends a stray A at once. Reviewers
asked to see a missing opening break (#895 discussion). The checks are hints computed on the
client from the lines alone; the service still decides.
**Binds:**
- A one-key review decision that publishes or removes something for listeners waits out an undo
  window before it is sent, and is sent at once when the page is left or goes with its window.
  One confirmed in a dialog (approving with fixes) goes at once: a refusal shows in that dialog,
  where the fixes still are.
- Anything the editor opens for someone else's work (a fix, later a team member's draft) goes
  through `open_to_fix`'s path: no local draft, the send button names what it does.
- New "Worth a look" checks go in `review/model.rs` with a test, capped so the card stays three
  rows tall before it scrolls.

### D94. A pen or a finger on Windows is a GPUI touch, through a vendored GPUI Windows backend (2026-12-16, tester report)
Its "until then" (drags that pan by pen or finger) is closed by D107 (2026-12-18).
**Decision:** GPUI's Windows backend is vendored (`vendor/gpui-fast-windows`, edits marked
`LIMUSIC`) so that a pen tip or a finger on a resizable window reaches GPUI as
`PlatformInput::Touch`, the events the web platform sends for a finger. GPUI's recognizer does the
rest: a tap is a click, a drag scrolls the scroller under it and coasts after the release, a long
press opens the kit's context menu, and gpui-base's slider, scrollbar and text field claim their
own drags. A hovering pen, a press with the pen's barrel button (Windows makes it a right click)
and a fixed-size window (the mini player: nothing to scroll, and a press on its card moves it)
stay mouse input. A wheel handler that is not a scroll (the volume over the player bar, the cover
and theater mode) ignores `ScrollSource::Touch`, as the web sends no wheel for a touch pan.
**Why:** a tester with a pen tablet (Windows Ink) could scroll nothing in the native app, and could
in the Tauri app, where WebView2 pans on a pen or finger drag. The backend handed only touchpad
contacts to DirectManipulation and left pen and touch to `DefWindowProc`, which turns them into
mouse messages, so a drag was a held left button. No GPUI release up to 0.1.23 feeds touch on
Windows.
**Binds:** a GPUI bump re-vendors `gpui-fast-windows` and carries the `LIMUSIC` edits over (as D78,
D92). GPUI's `on_drag` is mouse-only: a drag that must work by pen or finger claims
`TouchDragEvent` at `Started` with `window.prevent_default()`, as gpui-base's slider does. Until
then the queue's reorder, a track dragged to a playlist, the colour square and the lyric editor's
grips pan instead when dragged by pen or finger.

### D95. What redraws many times a second is a cached view of a fixed size, and position ticks notify nobody (2026-12-17, measured, maintainer's brief)
**Decision:** mpv's position event (about four a second) emits `model::Tick` on `Playback` instead
of notifying it; a view that shows the position subscribes with `model::on_tick`. The seek row
(`bar::SeekRow`) and the lyric under the cover (`CoverLyric`) are views of their own, drawn with
`AnyView::cached` at a height given by their parent (`SEEK_ROW_H`, `lyrics::cover_lyric_size`).
The sung lyric line is a view of its own (`lyrics::Run`), and the lyrics view is drawn uncached in
the player view and theater mode, because a line's height comes from its text. The wgpu renderer
allocates its path textures only while a frame draws a path and frees them after 120 frames
without one (`LIMUSIC` in `vendor/gpui-fast-wgpu`).
**Why:** gpui-fast draws a view around a dirty nested view from last frame (a splice) only when
nothing the outer view read changed, and a cached view only when every dirty view in it is cached
too. A notify on `Playback` rebuilt every view that read it, the whole window included, four times
a second; the seek fill's clock rebuilt the whole player bar up to 30 times a second; the cover
lyric's sweep rebuilt the whole player view, and the sung line the whole lyrics panel, every frame.
Measured on the release build, offline, 1080p: playing on Home went from 14.4 to 10.5 frames a
second and from about 60 to 27 million instructions a second; the lyrics tab from 383 to 224
million; the window's video memory from 88-152 MiB to 56 MiB.
**Binds:** a view that changes several times a second (a clock, a sweep, a meter) is its own
view, cached at a size its parent knows, or every view around it is uncached up to the nearest
one that can be rebuilt cheaply. Never notify `Playback` for the position: emit `Tick`. A view
that reads another view's entity while rendering (`.read(cx)`) is rebuilt whenever that view is
notified: share what it needs through an `Rc<Cell<..>>` instead, as the flash and the picture do.
A GPUI bump carries the path-texture edit over (as D78).

### D96. The Recap is not ported (2026-12-17, maintainer)
**Decision:** the native app has no Recap: no slideshow, no banner over Stats or Home. The Stats
page stays.
**Why:** the maintainer does not want it in the native app.
**Binds:** do not propose, list or build the Recap for `native/`. PARITY.md carries no Recap item.
The engine's Recap helpers in `crates/core` stay, since the Tauri app uses them.

### D97. Backups are the engine's, and carry each front-end's own preferences as a map of its own (2026-12-17, maintainer's brief)
**Decision:** backup, restore and the automatic backups live in `crates/core` (`backup`,
`auto_backup`) and both apps run them over the one profile: one schedule, one folder, one set of
files. A backup's Settings section carries, beside the shared preferences, `web` (the Tauri app's
localStorage, handed in by its webview) and `native` (the native app's `native_` rows), each
absent from a file made where that front-end never ran. An absent map leaves that front-end's
preferences alone on restore. The native app backs up without waiting for a webview and carries
the webview's last copy (`AutoBackup::web`). Which `native_` rows a backup carries is an allow list
in core: `NATIVE_KEYS` (preferences) and `NATIVE_INTERNAL_KEYS` (where the app got to, caches).
A failing schedule is a bell notice (D88) until a backup succeeds.
**Why:** a copy made in one app has to restore in the other, and an older file, or one from the
other app, must not reset a look it knows nothing about. An allow list keeps a secret or a cache
out of a copy by default, as the shared settings already did. The web's failure toast is gone
before someone back from the tray sees it.
**Binds:** every new `native_` setting is named in `NATIVE_KEYS` or `NATIVE_INTERNAL_KEYS`
(`every_native_setting_is_sorted_for_backups` fails otherwise). A file is written at version 1
whenever an older build reads it right; one whose Settings lack `web` is a 2, which builds from
before the optional maps refuse instead of wiping the webview's look. A later change to the shape
does the same: the lowest version that every reader of it understands. A restore restarts the app: most of
what it lands is read once, at startup.

### D98. The pointer is hidden by calm, through the system's own call (2026-12-17, maintainer's brief)
**Decision:** theater mode's calm (`theater::Still`, the rule behind `Calm`) owns the pointer:
`pointer::Pointer` remembers what the platform took, and `Calm::settle` is the only place that tells
it, so "the interface is hidden" has one answer and the strip, the dock and the pointer never
disagree. Only in theater: the idle timer outlives the view and must hide nothing in the rest of the
app. macOS hides with Quartz's `CGDisplayHideCursor`/`CGDisplayShowCursor`; Windows with
`ShowCursor`; Linux keeps GPUI's behaviour (typing only) because neither an X11 nor a Wayland crate
is one the app depends on. Calm also requires the window to be active: on Windows the cursor count
is the process's, so a hide that outlived the window would take the pointer from other apps. And it
waits while a dialog is open, and hears the pointer for the whole window, not on the view's root,
which a dialog or a menu covers (`theater::watch`, #1102).
**Why:** the web app puts `cursor-none` on the theater root while calm (`TheaterMode.svelte`), and
the native app left the pointer on screen over a picture with no controls. GPUI 0.1.15 and 0.1.20
have no public hide: `CursorStyle` has no hidden variant, `App::set_cursor_hide_mode` hides on
typing only, and `Platform::hide_cursor_until_mouse_moves` sits behind a `pub(crate)` field. The
Quartz pair is documented as a balanced count (`CGDirectDisplay.h`: the display argument is
ignored, and only the foreground app hides), so a quit or a crash puts the cursor back.
**Binds:** only a change of the interface's state makes the call, never a frame: both systems count
calls and an unmatched one leaves the pointer invisible. A call the system refuses (Quartz answers
for the app in front only) is not recorded, so the next wake of the interface asks again. Every wake
of the chrome (pointer, key, click, dock hover, play, leaving the window, window activation, leaving
theater) passes through `Calm`, and the pointer comes back with it. A GPUI release with a public
cursor hide replaces `pointer::set_hidden` and this decision's platform half.

### D99. Linked devices are a player-bar button and a Settings tab, and every computer can join a link (2026-12-18, maintainer)
**Decision:** device link's entry point is a button in the player bar, right of the volume, shown
before anything is linked (`devices::bar_button`), whose popover opens centred above it and moves
the music to any device; its home is Settings › Devices (`devices::DevicesPage`, drawn in the tab
as Contributing is). A page of its own was tried first and the maintainer moved it into Settings. A computer can enter a pairing code as well
as show one (`LinkSession::join_with_code`, the `pair_claim` a phone already sends), so several
computers and phones share one link, up to the server's eight devices. One device plays at a time
across the whole link: starting music anywhere moves it there and every other device becomes its
remote. A computer that joins another link leaves its old one, and the devices on that one stay
linked to each other. While the bar shows another device, it hides this computer's volume.
**Why:** the maintainer asked for a full redesign of the feature and for more than one computer per
link. The server and the protocol already allowed it (link rooms are keyed by a secret and hold any
eight devices); only the desktop could not claim a code. A feature that is only in Settings is not
found unless it has its own tab, and a button that appears only after linking hides how to link.
**Binds:** nothing on the wire changes in this pass. Telling a phone from a computer (an icon and a
"Play on phone" label per kind), renaming a device while the others are connected, "Play on..." in
the song menus and a QR code all need the protocol, the sync server and the phone app, and go on a
branch of their own. Until then every other device draws the same `MonitorSmartphoneIcon` and is
named by what it calls itself.

### D100. Home's Shortcuts are the listener's launchpad under the chips, in their covers' colours (2026-12-18, maintainer's brief)

Refines D57, D61.
**Decision:** Shortcuts is a row of Home's own between the chips and Top picks, hidden on a mood's
feed like the others. Each tile has its cover flush at the left (an artist's round and inset) and
the cover's colour, brought halfway to the page's lightness, running into the tile behind the
words; the hover layer deepens it, dims the cover under its play mark and fades the ⋯ in. The
cover plays, the tile opens, the tile of what plays carries the speaker and the primary title. The
grid is laid out by hand (columns from the page's width, 220 px at least, six at most), so a drag
parts the tiles where it would land and every change of order glides (`motion::normal`, the
`moving` curve); something new fades in where it lands. An empty grid offers a row of the
listener's own music (Liked Music, what played lately, On Repeat, their playlists) as dashed tiles
that pin with a click, kept for the session once the first is pinned; with nothing to offer it is
one line that opens the picker. The picker lists playlists, recents, albums and artists, and a row
pins or unpins at once. Every card, page and track menu adds or removes one. The list is the
engine's (`limusic_core::shortcuts`, setting `native_shortcuts`), 18 at most: a full grid refuses
with a toast instead of dropping the stalest tile as the web does. A deleted playlist leaves it in
the same write as its recents card. Jump back in skips what the grid holds.
**Why:** most listeners have Shortcuts on and empty, so the empty grid is what most see: an
offer of their own music does the job the web's dashed box only described. Grey tiles were most of
what made the web's top of Home feel boxed in (#319); the covers' colours are the language of the
new Home (D68). A drop bar teaches nothing about where tiles go; parting them shows it. Every tile
is one the listener chose, so none goes without them saying so.
**Binds:** a new place that can pin something calls `shortcuts::menu_entry`. Home's own rows still
send nothing to YouTube; the picker asks for the library's albums and artists only as the Library
page would.

### D101. No window of the app is held to 30 fps when it loses focus (2026-12-18, tester report)
**Decision:** the main window and the mini player open with `inactive_frame_interval: None`.
**Why:** GPUI's `WindowOptions` default caps an unfocused window at 30 fps (D25 found it in the
probe, but only the probe turned it off). A tester on Windows 11 saw the lyrics and theater mode
drop frames as soon as another app took focus or the window sat on a second monitor, which is how a
music player is mostly watched. The mini player is almost never the focused window, so it ran at
30 fps nearly all the time. The cap only slows frames something already asked for: an idle window
draws nothing either way, and the sky's drift already stops when the window is inactive. GPUI's
other two caps stay (30 fps in the system's low power mode, 60 under thermal pressure).
**Cost:** a window covered by another but not minimized keeps drawing what moves at the display's
rate on Windows, where GPUI has no occlusion signal (a Wayland compositor stops asking for frames of
a hidden surface). Before, that was 30 fps.
**Binds:** every window the app opens sets `inactive_frame_interval: None`. Something that animates
for no one while the window is inactive stops itself, as the sky does (`is_window_active`).

### D102. A slow motion steps when it has moved a screen pixel, and its clock stands still while hidden (2026-12-18, a tester's report)
**Decision:** the scrolling title and artist in the player bar (`widgets::Scroll`) ask for their
next frame with a timer, when the line will have moved one screen pixel (30 px a second: 30 frames
a second at 1x, 45 at 1.5x), and draw it on whole screen pixels. Their clock counts only the time
the window draws them (a gap over 250 ms counts as 250 ms), so a hidden window that comes back
resumes the passes instead of starting them over: a title scrolls its three passes once a track.
**Why:** every frame repaints the whole window on the GPU; only scroll layers keep tiles. A long
title asked for a frame at the refresh rate and started its 30 seconds of passes over each time the
window showed, and a tester's Windows laptop (Intel graphics) sat at about 70% GPU busy while
looking at the app, playing or paused, and dropped when it hid. The web's CSS marquee runs on the
wall clock and never restarted on show either. Since D101 an unfocused window draws at the display
rate too, so a marquee behind another app cost the same.
**Binds:** a motion slow enough to count in pixels a second (a marquee, a drift, a fill) asks for
frames at the rate it moves a pixel or at a fixed tick (Home's light, D58), never through
`request_animation_frame` for as long as it runs. A clock that must not leap after the window
hid caps the gap it counts, as here and in `sky`.


### D103. Zoom is GPUI's own scale, and a size counts only where the window's floor fits the screen (2026-12-18, the maintainer asked for zoom far beyond the web's)
**Decision:** the app zooms by multiplying the screen's scale factor inside GPUI. GPUI itself is
vendored (`vendor/gpui-fast`, marked `LIMUSIC`) with `Window::set_zoom`: the window lays out in its
own larger or smaller pixels and paints them at the screen's resolution, so text, icons, covers and
video stay sharp at every size. Everything inside the window is in those pixels:
`viewport_size`, pointer and touch positions, scroll distances in pixels, `resize`, the minimum size
given at open, IME boxes, the client inset and input region of a client-drawn frame, macOS's window
buttons. `bounds`, `window_bounds` and displays stay in the screen's pixels, which is what restoring
and placing windows needs. The platform's events are converted once, where they enter the window
(`on_input`), because GPUI sends the gestures it recognizes through `dispatch_event` again. The
window's minimum moves with the zoom through a new `PlatformWindow::set_minimum_size` (Wayland,
X11 and Windows; macOS keeps its first minimum until its backend is vendored). `ui/zoom.rs` owns the
setting (`native_zoom`, carried by backups): thirteen steps, the web's ten plus 200, 250 and 300%. A
step counts only when the floor (640 by 620, #703) grown by it fits the screen the window is on; a
smaller screen draws the largest size that fits and the chosen one comes back on a bigger screen.
Ctrl+plus, minus and 0, Ctrl and the wheel, and a touchpad's pinch zoom; a bubble under the titlebar
shows the size with a step either way and the reset; Settings › Appearance has the web's stepper,
its plus greyed out with the reason where the screen has no room. The mini player keeps its card's
size and grows on screen with the zoom.
**Why:** the web zooms the page, and GPUI has nothing like it: about 1,560 sizes are `px()` and
only two are `rems`, so a rem size would scale almost nothing. A scale factor scales everything at
once and costs nothing per frame. The web's ceiling of 175% was a guess at where the layout broke;
tying the steps to the floor fitting the screen removes the guess, so a 4K screen left at 100%
(#243) can go to 300% and a 1366 by 768 laptop stops at 110%.
**Binds:** layout reads `page_size(window)` (since 2026-12-29: `viewport_size()` less the clear margin the
shadow takes where the app draws its own frame, #1075), never `window.bounds().size` (the kit's eight reads of it
are patched); window sizes handed to `resize` are the window's own pixels, while `WindowOptions`
bounds are the screen's, so a new window grows its size by `zoom::drawn` at open and calls
`set_zoom` in its build callback, as the mini player does. A new app-drawn floating thing that
must sit on screen (not in the window) converts with `window.zoom()`.

### D104. Global hotkeys reach the app on every desktop, and a press says what it did (2026-12-18, maintainer's brief: better than the Tauri app, not a copy)
**Decision:** the bindings stay where the Tauri app keeps them (core's `global_hotkeys`, shared, its
action names frozen); an action only this app has (Like song) keeps its key in `native_hotkeys`. Keys
reach the app two ways (`hotkeys.rs`): Windows, macOS and X11 register each combination with the
system through `global-hotkey`, the crate under the Tauri app's plugin, so both read a combination
the same way; a Wayland session goes through the desktop's GlobalShortcuts portal (ashpd on its own
zbus connection, registered as `com.limusic.desktop` through the host registry), where KDE and GNOME
assign the keys in their own dialog and Hyprland lists them for a `global` bind, which Settings
copies as hyprland.lua lines. A desktop with no portal falls back to `--hotkey <action>`, which a
second launch hands to the running app without raising it. Every press runs through the same code as
the in-app shortcut (`ui/hotkeys.rs`); while no Limusic window has focus a card at the bottom of the
screen says what changed (`ui/osd.rs`: a layer surface on Wayland, a popup that never takes focus
elsewhere), and while Settings is open the row of the key lights. Recording goes through the one key
listener (`keys.rs`) with every key let go meanwhile; a combination on another action moves with a
word under the row, and a clash with an in-app shortcut or a Ctrl+Alt letter (AltGr on Windows) is
named under it.
**Why:** the Tauri app's X11 grab fired on Wayland only while its own window had focus, which is
when nobody needs a global key, and a press answered with nothing (a volume step, a skip, a like
landed blind). One unknown action name in `global_hotkeys` makes the released Tauri app throw away
every binding, so the shared key cannot grow.
**Binds:** never add an action to core's `HotkeyAction` or a name to `global_hotkeys`; a new
action is a `ui::hotkeys::Action` with its key in `native_hotkeys`. A new action runs through the
in-app shortcut's code, and says what it did on the card. Anything that must not steal the keyboard
from another app opens with `focus: false` and, on Wayland, `KeyboardInteractivity::None`.

### D105. The beta ships once the beta work and the platform checks are done, not at full parity (2026-12-18, maintainer)
Keyboard focus moved from stable's gate to 2.1 (D139, 2026-12-23).
Supersedes D36's gate.
**Decision:** what was left of the parity list on 2026-12-18 was split into a beta part and a later
part. The beta part: Home's own sections, See all and Edit Home; the detail pages' Suggestions,
Appears on and explicit mark; local playlists; the output device picker and skips; the lyric
settings; the changelog and song notifications; autostart, start minimized, the system titlebar and
the tray on Windows and macOS; memory that comes back down after videos and long lists. The beta
ships once all of it has merged and the app passes a full check on Windows and on macOS. Everything
else in `PARITY.md` keeps landing during the beta.
**Why:** the maintainer wants beta users on the native app soon. The later part is polish most
users never reach (theater and mini player extras, row actions, keyboard focus, imports), and the
beta's testers find more than a checklist does.
**Binds:** a newly found gap goes into the beta part only if a user who moves over from the Tauri
app would lose something they had (data, a setting they rely on, a screen they use daily). Keyboard
focus is not needed for the beta but is for the stable release.

### D106. With the player's tabs turned off, comments show nowhere (2026-12-18, maintainer)
Settles D79's open question.
**Decision:** turning the player's tabs off (Settings, Appearance) also hides comments. No side
panel, no other way in.
**Why:** the maintainer: someone who turns the panels off does not need comments.
**Binds:** do not add a comments entry point outside the player view's tab.

### D107. Drags work by pen and by finger (2026-12-18, maintainer)
Closes D94's "until then".
**Decision:** every drag in the app works by pen and by finger, as on the web: the queue's reorder,
a track dragged onto a playlist, the colour square, the lyric editor's grips, and any reorder built
later.
**Why:** the maintainer wants it; a tablet user who can scroll but not reorder is left halfway.
**Binds:** as D94 says: a drag claims `TouchDragEvent` at `Started` with `window.prevent_default()`,
as gpui-base's slider does. A new drag is not done until it works by pen or finger as well.

### D108. A playlist on this machine travels as a playlist file, read without the network (2026-12-18, packet C1: local playlists past the Tauri app)
**Decision:** a playlist kept on this machine exports as M3U8 (its ⋮, Export as file) and any
playlist file imports as a new one here (New playlist's Import a file, an empty Playlists tab, or a
file dropped on the window). Each entry carries `#EXTINF` (length, "Artists - Title"), so any
player lists it; a YouTube entry is `https://music.youtube.com/watch?v=<id>` with a
`#EXTLIMUSIC:<row JSON>` line before it, so another Limusic gets the cover, album and artist links
back; a file on this disk is its path. The engine half is `limusic_core::m3u`. The engine's own
English labels for these playlists and On Repeat ("12 songs") are reworded in `model::relabel` as
they enter the library, as the web's `api.ts` does.
**Why:** the Tauri app left export and import out (#251), so a playlist made on one computer stayed
there unless the whole profile moved with a backup. M3U is what every player reads, and the
`#EXTLIMUSIC` line costs other players nothing.
**Binds:** an import sends nothing to YouTube: an entry is a video id, a row, or a file the Local
tab's scan already knows (its title and cover come from the scan, never the file). A row from a
file is trusted only as far as it must be: it is taken only when it names the same video as its
link, only the song's own fields are kept (never a place in a playlist, a queue mark, a rating, a
library token or a collaborator), and a picture only from Google's image hosts, so a passed-around
file cannot make the app fetch from anywhere else. Anything that later writes or reads playlist
files (a YouTube playlist's export, the phone app) keeps this format.

### D109. This computer's sound outputs live in the devices picker; an episode's controls are shared (2026-12-18, maintainer's brief: better than the Tauri app, not a copy)
**Decision:** the player bar's devices picker (D99) lists this computer's sound outputs under its
"This computer" row: the system's default first, then each output of the sound system in use, with
a glyph for its kind (`ui/output.rs`). A pick plays through that output and is remembered; while it
is unplugged the sound goes to the system's default and comes back when it is plugged in again, and
the picker lists it greyed as not connected. Picking an output while another device plays brings the
music here. The engine's player does the listing and the following (`Player::audio_devices`,
`set_audio_device`): it lists the outputs of the driver mpv plays through, and touches mpv's output
only once a front-end has picked one, so the Tauri app, which never does, plays as before. A podcast
episode's speed chip and skips are one module the bar, theater and the mini player draw
(`ui/episode.rs`): each speed in the chip's panel says how long the rest takes at it, and the skips'
lengths (5 to 60 seconds, back and forward each on its own) are set in that panel or from a
right-click on a skip. While the bar controls another device the chip stays shuffle, since tempo
is this computer's player's.
**Why:** the Tauri app has no output choice, so moving to headphones or a USB DAC meant the
system's settings, and a pick that named a missing output would leave mpv with nothing to play
through. One place for "where it plays" beats a second button in a full bar. Podcast apps let the
listener set the skips; the icon set draws 5, 10, 15, 30 and 60.
**Binds:** the output pick is `native_audio_device`, in `NATIVE_INTERNAL_KEYS`: it names this
computer's hardware, so a backup does not carry it. The skip lengths are `native_skip_back` and
`native_skip_forward` (backed up). Anything that seeks an episode by a step reads
`episode::skip_now`; nothing hardcodes 15 seconds. A new player surface that shows an episode draws
`episode::speed_chip` and the skips from there.

### D110. Edit Home folds Home into its sections, and a moved shelf holds its place from a kept copy (2026-12-18, maintainer's brief: far beyond the Tauri app)
Settles D34's Edit home.
**Decision:** Edit Home is a mode of the page, not a side panel. Home folds into one strip per
section (a fan of its own covers, its name, where it comes from, a switch), about one screen for
all of it. A drag parts the strips and every change of order glides (D100's mechanics), a held
strip near the page's edge scrolls the page, and a pen or a finger drags too (D107). A switched-off
strip stays in its place, dimmed. Every change is kept at once; the bar at the page's foot counts
what shows, turns all on or off, undoes one step at a time, resets, and Done unfolds the page on the
section last touched. The look switches are the mood chips and the cover's light behind the
greeting; the web's card size is dropped, since Home picks each shelf's shape itself (D60 to D63).
Edit Home opens from an icon in Home's header beside the bell (filled while editing, a click there
finishes too); History moved out of that spot to Library's header, a labelled button beside Import
(maintainer's call). On the page, a right-click on a section (not on a card) moves it up or down,
switches it off with a toast, or opens Edit Home. Home's own rows are sections like YouTube's (`@shortcuts`, `@picks`,
`@recent`, `@familiar`, `@rotation`, `@latest`, `@hour`); a YouTube shelf is keyed by its kind,
else its title. The arrangement is `limusic_core::home_layout` (setting `native_home`, carried by
backups). Every shelf a feed sends is kept for seven days, per account and language: a shelf the
listener ranked that today's feed has not sent yet stands in from its kept copy, and while one
ranked above the shelves that came is missing, the feed is read up to three pages ahead. A shelf
only kept from an earlier feed is ranked once the listener moves it, never because a strip moved
past it. A mood's feed keeps YouTube's order and none of Home's own rows.
**Why:** the web's panel listed names beside a page too long to see, so each name had to be matched
to a shelf somewhere below. And a section moved up showed nothing in its new place until the reader
had scrolled to wherever YouTube sent it, which read as a move that failed; the maintainer asked
for that never to happen.
**Binds:** a new Home row is an `Own` with its key, and a strip (title, about line, mark) in
`home/edit.rs`; empty, it draws nothing but stays in the list. Home's rows change through
`relayout`, which measures again only the rows that differ, never a list reset unless the page
starts over. Keyboard reordering waits for the keyboard focus work (packet I1).

### D111. The web's remaining Home sections are not ported (2026-12-18, maintainer's scope call)
**Decision:** From your library, Forgotten favourites and the web's other Home sections not already
rebuilt (D110's own rows) are not ported to the native app.
**Why:** the maintainer's scope call; no further reason recorded.
**Binds:** do not add them back to PARITY or build them without a new decision. See all list pages
and the playing mark on cards stay.

### D112. See all is a page of its own tools, and every card marks what plays (2026-12-18, packet A1: better than the Tauri app)
**Decision:** See all (`ui/grid.rs`) says how many cards it holds, plays or shuffles a grid of
songs from its header (in the order on screen), and carries a filter, a sort and the grid or list
view. The sort offers YouTube's order and A to Z, plus newest and oldest first only where most
cards name a year (`artists::year`), so a discography sorts by year and a mood's playlists never
offer a sort that does nothing. The view and the sort are See all's own settings
(`native_see_all_view`, `native_see_all_sort`), not Library's. The last eight grids are kept in
memory: a grid opened again (Back, F5, the same See all twice) shows at once and is read again
underneath, and a failed refresh keeps what shows; F5 keeps the filter, the sort and the place.
Cards rise in over the skeleton with Home's timing. The playing mark is one value the shell
keeps (`cards::set_now`: the song, its album, the playlist the queue plays from until autoplay
passes its end), read by every card on every page; it replaces Home's and Library's own copies.
**Why:** the web's grid was a title over cards: a discography of forty releases could not be put
in order or searched, a grid of songs could not be played, and every reopen showed the skeleton
again. The mark only showed on Home and Library, and never on a playlist being played.
**Binds:** a new card face reads `cards::playing` and sets nothing; a page never sets `NOW`. A new
browse grid opens `Page::Grid` (D45) and gets these tools with it.

### D113. Recent dates read in words, and a suggestion's place passes to the next one (2026-12-18, packet B1: better than the Tauri app)
**Decision:** a list's Date added reads "Today", "Yesterday", then the weekday for the rest of the
week, then the date ("Aug 17, 2025"); pointing at it gives the full date and time
(`tracks::added_label`, `columns.added_at`). The suggestions under a playlist you own
(`detail/picks.rs`) keep ten rows: a picked row shows Added for 450 ms, then the next suggestion
already fetched takes its place, and YouTube is asked again only when that supply runs out or on
Refresh; the song lands in the list above, lit for a moment. A refused pick goes back to its own
place. The dock for a long playlist is a view the shell draws above the hover layer, gone while
selecting. An artist's "Appears on" sits with the releases, ahead of the related artists, and is
kept for the session per artist. Rows' explicit mark says "Explicit" on hover; "Added by" names who.
**Why:** the web wrote every date the same way, so what went in this week did not stand out; its
shelf shrank under the pointer with each pick until it refetched; its Appears on came after the
related artists, and cost a second browse on every visit.
**Binds:** a new date column in a list follows `added_label` and puts the full date and time in its
tooltip. A row with a trailing action of its own uses `RowOpts.add` with `tracks::pick_row` (or
`row_face_with` in a panel drawn in place), and a row on a tinted card sets `RowOpts.card` so its lit
copy is painted on the card's tint.

### D114. Enhanced Lyrics is redesigned, not ported; the lyric switches live with the lyrics' own (2026-12-18, maintainer's scope call, packet E1)
**Decision:** The Tauri app's Enhanced Lyrics card (#591: its on/off, Word animation, Highlight
style, Animation intensity, Glow intensity, Also animate synced lyrics) is not ported. Its switch
swaps the normal sweep for a different drawing, so even the on/off alone would carry that look
over. How sung lyrics look, and what a listener can change about it, gets a design of its own
later, starting from the native sweep. Meanwhile the lyric switches that are ported keep to two
places: whole-line highlighting and the cover line's romanized reading sit in `lyrics::Prefs`
beside the footer's switches (`native_lyrics_whole_line`, `native_cover_lyric_romanized`); the
cover line's own on/off is a player layout switch in `Panels` (`native_cover_lyric`), since the
stage's layout and the lyrics fetch follow it.
**Why:** the maintainer's call: the card came from a rushed outside PR. `Prefs` is the one global
every lyrics view already observes, so a switch there reaches the tab, the panel, theater and the
cover line at once.
**Binds:** do not port `EnhancedLyricsSettings.svelte` or its keys (`lyrics_anim*`,
`lyrics_style*`, `lyrics_glow*`, `enhanced_lyrics*`); the redesign is its own PARITY item. A new
switch for how lyrics draw goes in `Prefs`; one that changes the player's layout goes in `Panels`.
Superseded by D151 (2026-12-24): what the card could do is back, drawn on the native sweep.

### D115. Lyric styling is the footer's display popover: a Highlight of three, the accent, guessed timing (2026-12-19, maintainer's pick of three directions, packet E3)
**Decision:** How the line being sung looks is set in the lyrics footer's display popover (the text
size popover grown), not in Settings. Text size; Highlight, one of Sweep (the sweep, held notes
cresting and glowing), Word (each word lights whole over `fast` from when it is reached, no crest
or halo) and Line (the whole line at once: #825's switch, which leaves Settings › Playback); Accent
color (the line being sung and its lit words take the theme's primary a fifth of the way to the
foreground, fading over `normal` when switched); Guess word timing (a lyric timed only by line
lights word by word, about 80 ms a letter from the cue, never past 7/8 of the gap to the next line,
kana and Han a character at a time, always as whole words over `slow`, never swept). No word moves
per frame, no glow or intensity slider. Keys `native_lyrics_fill` (`sweep`, `word`, `line`),
`native_lyrics_accent`, `native_lyrics_guess`, all in `lyrics::Prefs`.
**Why:** the Tauri card's flaws, listed before building: its Enhanced switch dropped the held
notes; it brought back the per-word lift and glow the web had measured and cut (UI-PERFORMANCE.md);
its six animations differed by a few pixels; its highlight styles overlapped the whole-line switch
on another card; its glow ignored light themes; it was tuned blind in Settings; and its guessed
timing sat behind its look and swept as if it were real. The lyrics behind the popover are the
preview. The maintainer chose this over three named looks and over two switches in Settings.
**Binds:** a new way for lyrics to draw is a field of `Prefs` with its control in the display
popover, never a Settings row; a guessed timing always draws as whole words; a word that moves per
frame is measured under the frame probe before it ships. Overturns D114's whole-line switch in
Settings.
Its ban on moving words, glow and a Settings row is superseded by D151 (2026-12-24).

### D116. Release notes open in the app, and system notifications go through notify-rust (2026-12-19, packet F1: better than the Tauri app)
**Decision:** The changelog is one dialog (`ui/changelog.rs`), every native release's GitHub
description newest first, the asked-for version unfolded. It opens from Settings › About's What's
new, the bell's "Updated" notice and the update banner's What's new (all three opened the release
page in the browser before), and once by itself on the first launch after an update, once that
version's notes are read. Its markdown is the kit's `TextView`, after pictures and raw HTML are
taken out. Song notifications use notify-rust, as the Tauri app does, not GPUI's
`show_system_notification`; on Windows the app registers its own AppUserModelID
(`com.limusic.native`) under HKCU instead of setting the process's.
**Why:** the web shows its changelog only folded away in About, so a tester who updates never sees
what changed unless they go looking. GPUI's Linux notifications are never closed or replaced (a
run of skips stacks them, the bug #94 fixed in the Tauri app), and its Windows path calls
`SetCurrentProcessExplicitAppUserModelID`, which splits the running window from a pinned taskbar
button whose shortcut names no id. A picture in the notes would load around the cover cache (D51).
**Binds:** anything that names a release opens `changelog::open` or `changelog::show`, never the
browser; the release page stays only for the manual download. A new system notification goes
through notify-rust with the same app id and Linux icon (`notify.rs`), never through GPUI's.

### D117. One login entry for both apps, and a login start waits in the tray (2026-12-19, packet F2: better than the Tauri app)
**Decision:** Settings › General › Launch on startup writes the login entry through `auto-launch`
0.6.1 (`autostart.rs`): an XDG autostart file, an HKCU `Run` value, a LaunchAgent. It carries the
Tauri app's name, `limusic`, and `--autostart`, so the two apps own one entry. Only an installed
copy (the AppImage, the setup's folder, the `.app`, as `update::installed`) can have one; any other
build greys the switch out and says why. At launch an installed copy repoints an existing entry at
itself and sets the switch to what the system holds. A launch is a login start only when it
carries `--autostart`, was not started by an update and is not a restart; then, with Launch to tray
on startup on, no window opens: `Main` starts as if ✕ had closed the window into the tray, keeping
the first window's setup (the video output) for the first `show_main`. Without a tray icon 10 s
later the window opens anyway; macOS needs none, the Dock brings it back.
**Why:** two entries for one profile start both apps at login, and the second hands its launch to
the first, which then shows its window. The Tauri app's pinned 0.5.0 writes the path unquoted, so a
folder with a space breaks the entry on Linux and leans on CreateProcess guessing on Windows. The
Tauri app reads its switch from the database alone, so a login item turned off in Task Manager
still reads on; it refuses only its dev build, and only after the click; it decides about the tray
once, which on Linux can come before the bar's watcher is up at login.
**Binds:** anything that starts the app at login uses `autostart::ARG` and the name `limusic`; a
new launch path that replays argv sets `LIMUSIC_RELAUNCH` or passes no arguments, or it reads as a
login start. The path in the entry is `current_exe` as it comes, never canonicalized (Windows'
`\\?\` form does not start at login). Code that runs once on the first main window goes in its
`First` setup, not after `ui::open`, since the window may not exist then.

### D118. The tray off Linux is tray-icon on the main thread; the system title bar is a per-platform switch (2026-12-19, packet F2)
Refines D55.
**Decision:** Windows and macOS get the tray through `tray-icon` 0.28 without default features
(the crate under the Tauri app's tray; Linux keeps ksni). It is made inside `app.run`, on the main
thread, and kept there in a thread local; a change from another thread (the play state) reaches
its menu as `Msg::TrayMenu`. A left click shows the window and the menu opens on a right click, on
both systems; the Windows icon is resampled to `SM_CXSMICON`, macOS draws it at 16 pt. Closing goes
into the tray on Windows as on Linux; macOS keeps closing into the Dock and shows no Close to tray
row. Use system title bar (not on macOS, where the traffic lights are the frame) opens the main
window with server decorations and, on Windows, `appears_transparent: false`. Linux switches in
place through `request_decorations`; Windows fixes its caption at creation, so the window closes
and opens again where it was, Settings back on General. The kit's `TitleBar::window_controls(false)`
(a vendored edit) leaves out the bar's own buttons under Windows' caption; on Linux the kit reads
what the compositor granted, and where it refuses (GNOME) the app keeps its own frame and the row
says so.
**Why:** tray-icon needs a turning event loop on the creating thread on Windows and the main
thread on macOS, and its menus are not `Send`. 0.25.1 and later fix the macOS 27 left-click bug the
Tauri app patches by hand. GPUI on Windows reports server decorations whatever the caption, so the
bar cannot tell for itself. The Tauri app restores on a double click on Windows; a single click is
what the notification area's other players do.
**Binds:** never call tray-icon off the main thread. A new tray item goes in both backends'
menus, labelled through `tray::sync`. A window drawing the kit's `TitleBar` under a system caption
passes `window_controls(false)` on Windows.

### D119. The beta reaches classic users as a switch inside the classic app, undone from this one (2026-12-19, maintainer)
**Decision:** the beta is offered, never pushed. The classic (Tauri) app gets a Try the new Limusic
row in Settings › About and a one-time banner; one click has its own updater install the native
build from the `native` channel, which it accepts as is: the same signing key, and the
installer keys (`linux-x86_64-appimage`, `windows-x86_64-nsis`, `darwin-aarch64-app`) are the
ones that updater tries first. On Linux (AppImage) and macOS the native build takes the classic
app's place, the same file and the same `.app` path, so every launcher, Dock icon and login item
keeps working; on Windows its setup installs beside the classic app. Settings › About here has
Back to the classic app: where the classic app is installed apart from this copy (its Windows
uninstall entry, `limusic.app` in an Applications folder, a Linux package's binary) it opens once
this app has quit; otherwise the classic app's newest release is downloaded from its own
channel, checked with the same key, put in this copy's place (on Windows its setup runs, passive)
and started. Users see the beta as Limusic Beta; the ids stay. The pieces share a contract:
- `limusic-native --self-check` prints the version and exits before the profile, the
  single-instance claim or any window. The classic app runs a download with it before replacing
  anything: a missing library stops the binary before `main`.
- `native_front`, a shared row: written `native` by the classic app's switch, deleted by Back.
  `native_exe`: what starts this copy (the AppImage, the `.app`, the exe), written at every launch
  of an installed copy. Both are internal rows, never in a backup.
- `LIMUSIC_SWITCH=<pid>`: set by the classic app on the copy it starts on its way out. This copy
  waits for that pid to exit, up to 20 s, before claiming the single-instance name and the
  profile, then drops the variable.
- The classic app, at its start and before its window and single-instance guard, hands the launch
  to `native_exe` when `native_front` says `native`, and starts as usual if that copy exits with an
  error within a few seconds. Old taskbar pins and package launchers then open the native app.
- Back starts the classic app through a waiter that outlives this process: `/bin/sh` on Linux and
  macOS (outside the mount or bundle the swap replaced, and deleting the `.limusic-old` bundle),
  this exe with `--start-after <pid>` on Windows (no shell, no console).
**Why:** pushing a beta to every install has no rollback, the classic Beta versions switch is for
classic release candidates, and a separate download is the friction the alphas had. In place keeps
whatever the user launches Limusic from. The waiter exists because the classic app has no wait of
its own: started while this copy still held the single-instance name, it would hand its launch
back to a process on its way out. The self-check exists because the classic AppImage bundles libmpv
and WebKitGTK and this one bundles neither: swapped onto a system without them, it would leave the
user with no working app. The Svelte UI takes the classic half as an exception to bug fixes only.
**Binds:** the contract changes in both apps at once. `--self-check` and `--start-after` stay the
first thing `main` reads. Anything that starts the classic app from here goes through
`update::start_after_exit`. At 2.0 the same switch becomes the default; the Windows setup then has
to take the classic install over, which this beta does not do.

### D120. The Tauri app's look, pins and saved library come over once; the saved library is a row of the engine (2026-12-19, packet S1)
Recent searches come over too since D158 (2026-12-26).
**Decision:** the first start that finds the Tauri app's copy of its webview preferences
(`auto_backup_web_prefs`, written at every start since 1.6) writes each value this app
understands into its own `native_` row, never over one already set here, logs what it leaves out
and marks the profile (`native_classic_carried`, internal); with no copy yet it looks again at the
next start. `ui/carry.rs` holds the mapping, checked against a scrubbed 1.6 copy. Material You
becomes Default; a loaded font file is copied into the fonts folder and named by its own family;
the whole-line switch becomes Highlight's Line (D115); Duration is left out of the track columns
(always shown here); Edit Home's `backdrop` is the header's light, and this app's own rows go
where Home puts them; pins (playlist ids there) take their card from the saved library or the
Shortcuts, else wait hidden until the library names them. Not carried: light or dark (the Tauri
app does not copy `mode-watcher-mode`; read once it does), recents and recent searches, the
enhanced lyrics' animation, style and glow, and switches with no counterpart. The saved library
is `limusic_core::saved` (`native_saved`, a card each, newest first, in backups), kept in the
Library's lists by `Library::merge_saved`. Save while signed out keeps a card there; signed in,
Save goes to the account as before; taking out a card saved here removes its row as well (and the
account's copy, signed in), and leaving an artist removes theirs. No `synced` flag and no sync
button: a card saved here stays here.
**Why:** the Tauri app keeps all of this in its webview, out of this app's reach, and someone moving
over through the switch (D119) would otherwise land in a default-looking app, and signed out, an
empty library. Never over a row set here: a tester's choices win. Once: after that the two apps
keep their own settings (D5). A row of cards like the Shortcuts rather than a table: small, read
whole, drawn offline.
**Binds:** a new `native_` preference with a Tauri counterpart gets its mapping in `ui/carry.rs`
with a test. Nothing flows back: Back to the classic app finds its own storage as it left it. A
library list is read through `Library`, which holds the saved cards; a write that changes
`native_saved` refreshes `Library::saved`. `native_shortcuts` was missing from backups and now is
in `NATIVE_KEYS`; the backup key test reads the engine's sources as well.

### D121. Limusic Beta is a display name over the alphas' ids; the AppImage explains a refused start (2026-12-19, packet S3)
The names went back to Limusic with D141 (2026-12-23).
Refines D87 and D119.
**Decision:** what a user reads says Limusic Beta: `APP_NAME` in `main.rs` for the window title,
About, the tray, notifications and the macOS app menu; in packaging the `.desktop` Name, the Start
menu entry, the uninstall entry's DisplayName, the exe's FileDescription (Task Manager, the volume
mixer, the startup list), `CFBundleName`, `CFBundleDisplayName` and the DMG's volume. The ids keep
the alphas' names: the binaries, the Windows folder and uninstall key, the bundle id,
`Limusic Native.app`, the `.desktop` file, the Wayland app id. The setup deletes the alphas' Start
menu entry when it makes the new one. The sidebar's wordmark is the brand and stays Limusic.
The AppImage's AppRun is a script. It starts the app with its arguments and, only when the loader
refused it (exit 127, which the app never returns: its own codes are 0, 1 and 101), runs
`--self-check` to read the loader's message and says what to do: a glibc older than the newest
symbol version the binary asks for (appimage.sh reads it from the binary when packing), else the
missing library and the install line for the system's package manager, read from `os-release`
(apt; dnf, or `rpm-ostree` on an ostree system; pacman; zypper; RPM managers take any library by
its soname; a plain sentence otherwise). It shows that through kdialog in a KDE session, else
zenity, kdialog or notify-send, left open in the background, and exits 127 at once.
`--self-check` as the first argument goes straight to the binary: no dialog, so the classic app's
test of a download stays quiet.
**Why:** the packet asked for the self-check before every start. Measured on the dev machine, the
app loads 209 libraries (libmpv's tree), about 250 million cycles in the loader, about 70 ms;
checking first pays that twice on every launch, for a failure that happens once per broken system.
Starting first costs nothing when it works; an idle shell stays as the app's parent. The dialog in
the background lets the classic app's hand-over, which waits 3 s for an error exit, start the
classic app while the user still reads why. Display names can change; the folder, the key and the
bundle are what an installed alpha's updater and the classic app's hand-over look for.
**Binds:** the app never exits 127 itself. A new place that shows the app's name uses `APP_NAME`
(packaging writes Limusic Beta); an id never changes with it. At 2.0 `APP_NAME` and the packaging
names go back to Limusic in one change. The AppRun's text is English: it cannot read the app's
catalogs.
**Since 2026-12-26 (#1044):** refused, it tries once more with a Homebrew libmpv when there is one: systems without a
package manager of their own (Bluefin on GNOME OS) have it there, where the loader does not look. The image holds a link to
that one file, in a folder of its own, never Homebrew's whole `lib` on the search path: that would put its X11, GTK and
OpenSSL before the system's. With no Homebrew mpv there, the line to install it is `brew install mpv`.
**Since 2026-12-28 (#1063):** it first drops every folder of another AppImage from `LD_LIBRARY_PATH`. An update restarts the
app from inside the copy it replaced, whose mount stays open, so 1.5.0's own libmpv passed the check on SteamOS, which has
none: the classic app was replaced and nothing started after that. SteamOS is told to take mpv from Homebrew, not pacman: its
system is read-only, and the next update drops what was added to it.

### D122. The beta ships without the Windows and macOS check; its users are the check (2026-12-20, maintainer)
Refines D105.
**Decision:** 2.0.0-beta.1 went to the `native` channel, and the classic 1.6.0-rc.5 offers it,
without the full Windows and macOS pass D105 asked for. The switch both ways was checked on Linux
(an AppImage, through AppImageLauncher); everything else off Linux is reported by beta users and
fixed in the next beta.
**Why:** the maintainer wants it in users' hands. The exposure is small and has a way out: the
switch is opt-in and reaches only the classic beta channel, a native build that fails to start
leaves classic starting as usual (D119's three seconds), and uninstalling Limusic Beta on Windows
removes the program `native_exe` names, so classic stops handing launches over.
**Binds:** D105's Windows and macOS list stays the stable release's gate, not the beta's. A report
from a beta user off Linux is fixed in a beta before anything else on that platform.

### D123. Liked Music and On Repeat can be hidden everywhere the library is listed (2026-12-20, maintainer)

**Decision:** Settings › Appearance › Interface has Hide Liked Music and Hide On Repeat
(`native_hide_liked`, `native_hide_on_repeat`, off by default, kept in backups). On, the list
leaves the sidebar (pins included), the Library page (Quick access, Playlists, Recently played) and
Home (Shortcuts and their suggestions, Jump back in, the feed's cards). The flags are read once at
launch into `model::hidden`, and a switch notifies the library entity so every list drawn from it
lays out again. The playlist itself stays: liking a song still adds to Liked Music, and its page
opens from a link.
**Why:** an unused Liked Music sat on top of the sidebar and the Library with nothing in it. A
check in the sidebar's sort menu came first; the maintainer moved it to Settings so one switch
covers every screen.
**Binds:** a new surface that lists the library's playlists, Jump back in or Home's feed filters
its cards through `model::hidden` (SCREENS.md rule 22).

### D124. Folders group the library's lists in the sidebar and on a page, kept on this machine (2026-12-20, maintainer's brief, picks from three choices)
**Decision:** the listener files playlists, albums and artists into folders, and folders into
folders; songs stay in playlists (overturned by D127: songs go in too). The engine keeps them (`limusic_core::folders`, `native_folders`,
a card each, in backups); YouTube has no folders, so they never leave this machine. A card sits in
one folder at most and still shows in its kind's part of the sidebar (maintainer: a folder
groups, it does not take the card away). Deleting a folder
deletes nothing in it: what it held moves up to where it was, and it asks first only when it holds
something. The sidebar shows them as a part of their own between Recently played and Playlists:
folders first, A to Z, then cards in the playlists' sort, each level stepped in 14 px with a line
down its gutter. A folder's row opens and shuts it (remembered, `native_sidebar_folders_open`): its
rows grow in one after another, 18 ms apart, as a drawer unfolds, and fold away together at the
fast duration as it shuts; the chevron turns and the glyph opens with it. A folder made inside a
shut one opens the way to it and grows in. The tile's arrow, a double click or the menu opens the
folder's page: a mosaic of four covers (its first cover with fewer, the glyph when empty), the
folders it sits in as links, the name, its size, Rename and the ⋯, the folders inside as chips, its
cards as a grid. A card or a folder dragged onto a folder goes in, its cover flying into the tile
as a song does onto a playlist (D73); a drag resting on a shut folder lifts the lid, then springs
it open after 650 ms, songs too, so a playlist inside stays a drop target. A heading takes a drag
back out. Every card's menu has Move to folder (a new folder, the tree, out of folders); a folder's
has Open, New folder inside, Rename, Move to folder and Delete. The rail shows the top folders as
tiles that open their page. No Play on a folder: it would ask YouTube for every list in it at once.
**Why:** the maintainer asked for folders like Spotify's or Apple Music's, perfect to use, with
motion as they open and close; and picked lists plus folders over loose songs (a folder of songs
is a playlist with no order and no play), the sidebar and a page over folder cards in the Library
page too, and no folder Play for now.
**Binds:** a tree row that changes height does it through `Sidebar::reveal`, which the list measures
again each frame it moves. These drags do not work by pen or finger yet (D107): a finger drag in
the sidebar scrolls it, and the menus do the job until a long press starts a drag.

### D125. What deletes, removes or clears is red, quietly (2026-12-20, maintainer)
An action that deletes something, takes it out of the list it sits in, or clears what the listener
made or kept reads as one before it is pressed. A menu entry (`PopupMenuItem::danger(true)`, a kit
patch) has its text and icon in `danger`, and its wash under the pointer is a faint red instead of
the accent. A labelled button (`widgets::danger`) has red text and icon on no fill and the same
faint wash; one among outline buttons is the kit's outline danger. An icon alone
(`widgets::danger_icon`), such as the bin on every row of a list, stays muted at rest and turns red
under the pointer, so a column of them is not a column of red. The step that commits (a dialog's
OK, an armed second click) is the kit's filled `danger()`, and the dialog's icon is red. Red: Delete
playlist, folder, comment, preset, voice model, lyric line; Remove from playlist, library
(where the library lists it), folder; Remove several from the queue; Clear the queue, a line's timing, listening stats; Remove
cover; kick a listener. Not red: the off half of a toggle that sits in the same place (Remove from
library on a card or page, unlike, Remove from shortcuts, unpin, unblock), sign out, leave, and
clearing what is only a field, the selection, the cache, notifications or recent searches.
Remove from queue in a song's menu is not red either, and sits with Play next and Add to queue
(2026-12-26, maintainer): nothing kept is lost, and with Remove from this playlist under it (#1049)
two red entries said the same thing about two very different actions.
Removing an account from the switcher keeps its muted dialog: red there reads as "delete your
Google account".
**Why:** the maintainer noticed Delete and Remove looked like every other entry and asked for
something subtle that still says deletion. Red text is what people know from every menu; a filled
red button anywhere but the confirm step shouts.
**Binds:** every new destructive entry or button takes one of these three, never a red element
built by hand.

### D126. A folder wears a picture of its own, and its page is an album's header over its parts (2026-12-20, maintainer's brief)
**Decision:** a folder may wear a picture the listener chose, as a playlist does: picked from its
header's picture or the Edit folder dialog, or dropped on the header from the file manager, it
applies at once. The engine copies it into the covers folder (`covers/folders`,
`folders::set_cover`), JPEG, PNG or WebP up to 8 MB (it is only drawn here, so WebP is fine), and
keeps the path on the folder. A backup carries the path; a path the machine no longer has draws
the glyph again. Replacing the picture or deleting the folder deletes the copy. The picture
stands in for the glyph wherever a folder is drawn: its page, its card on its parent's page, the
Edit folder dialog, the sidebar's tree and rail. (Revised by D127: no mosaic of covers from inside
any more.)
The page takes D66's header: the picture at `art_side` in `art_frame` over a wash of its colours
(`detail::wash`), the folders it sits in as links over the name sized to fit, what it holds as
badges (folders, playlists, albums, artists), then Add from library (filled), New folder, Edit
folder and the ⋮. Under it, once it holds two things: a chip per kind it holds with its count, a
filter (Escape empties it), the sort (Recently added, Recently played, Title, Creator; its folders
stay A to Z) and grid or list, both kept for every folder's page (`native_folder_sort`,
`native_folder_view`). Below, one part per kind, folders first, each under its name and count when
more than one shows; a filter that leaves nothing offers Clear filters, an empty folder its two
ways to fill it. A folder inside is a card of its own (its picture with a folder mark on it, its
size) that opens its page, takes drops and drags; the library's cards drag into any folder, on the
page or in the sidebar. Add from library lists what the library holds that is not in the folder,
by kind, with a filter and Select all, and puts the ticked ones in with one write; one already in
another folder says which, since adding moves it. F5 on a folder's page reads the library again.
Still no folder Play (D124).
**Why:** the maintainer asked for a folder picture like a playlist's, filters for big folders and a
redesign of the page. Filling a big folder one card menu at a time was the slowest part of using
folders, hence the picker.
**Binds:** a page listing cards a folder can hold drags them as `sidebar::Moved`; how a folder is
drawn is D127's.

### D127. Folders hold songs too, anything can be filed, and a folder without a picture shows its glyph (2026-12-20, maintainer, overturns part of D124 and D126)
**Decision:** a folder holds songs and videos as well as playlists, albums and artists
(`folders::holds` takes `song`). Move to folder is in every menu of something a folder can hold,
saved in the library or not: cards, a song's menu (not a selection's, which would file only one
row), the album, playlist and artist pages' ⋮. Songs dragged onto a folder in the sidebar or onto
a folder's card on a page go in, the first one's cover flying into the tile. A folder keeps its
own copy of each card: one the library has is drawn as the library has it now, one it lacks (a
song, a list never saved, or one saved and then removed) as it was filed. A playlist deleted for
good leaves its folder (the engine's `forget_playlist`). On a folder's page the songs are the last
part, always as track rows under a heading with Play all and Shuffle all; a row plays the folder's
songs in the page's order from it, the filter aside, as Library's Songs. Lists still have no
folder Play (D124). A folder without a picture of its own draws its glyph everywhere: page,
parent's card and row, Edit folder dialog, sidebar, never a cover from inside it, and its header
gets no wash.
**Why:** the maintainer found a folder without a picture wearing its first playlist's cover, which
read as that playlist, and asked for songs and videos in folders and for Move to folder on the
artist page's ⋮ and every other page. A folder of songs was turned down in D124 as a playlist with
no order; next to the lists it groups it is a shelf of favourites the listener can still play.
**Binds:** a folder is drawn by `folders::art` (its own picture, else `folders::glyph`); a new menu
for something a folder can hold carries `folders::menu_entry`, which decides for itself what it
shows.

### D128. Hide AI-generated music: native only, off by default, lists from our server (2026-12-20, maintainer)

The most requested idea in Discussions (#875). One switch, off by default (the maintainer's call),
and only in the native app: its settings are `native_` keys and the native app starts it itself
(`limusic_core::aifilter::apply` and `spawn` in `main.rs`), because the classic app shares the
engine's startup and must not filter with no switch to turn it off.

- **What counts as AI:** two community lists, rebuilt daily by the Limusic lyrics server
  (`/v1/ai/channels.bin`, `/v1/ai/names.bin`; format in that server's README). AiSList's channel
  ids (about 88,000) match by id, so a renamed channel still matches and a real artist with the
  same name never does. SoundProof's verified AI artists (about 1,400) match by name; names of 5
  characters or fewer are only marked, never hidden, and a name SoundProof verified as human is
  never listed. The apps never read the upstream files: a renamed file or a bad batch is fixed on
  the server the same day, and the server refuses a day that moves a list by more than a
  twentieth. No guessing from upload volume: it needs a YouTube request per artist and catches
  prolific real artists.
- **Where it hides:** what YouTube picks (Home, radio, autoplay, mixes, Explore, moods, an
  artist's related shelves) loses AI rows at the fetch, beside blocked artists. Search and other
  people's playlists fold them on screen behind a "N songs from AI artists hidden, show" line.
  The listener's own library, playlists, liked songs, history and local files never hide a row:
  they badge it. A song the listener picked (a radio's seed, the one playing) is never removed.
- **Corrections:** "Not AI" on an artist beats every list for that artist; "Mark as AI" hides one
  the lists missed. Both are the listener's, kept in `native_ai_allowed` and `native_ai_marked`.
- **Licences:** the two lists stay two files (CC BY-NC 4.0 and ODbL 1.0 must not be merged), and
  Settings credits both, and Soul Over AI (CC BY 4.0), whose artists make up part of SoundProof's:
  each licence on its list's link, so the switch keeps one line under it.
- **Screens:** an AI row or card that still shows carries a 10 px "AI" chip in the strongest ink
  beside the explicit mark (rows, cards, the player bar, Now Playing, theater, the mini player's
  card). A folded list ends with one line, "N songs from AI artists hidden" and Show, which shows
  them badged until the next search or visit. Play on a folded playlist plays what is on screen:
  it waits for every page first, shuffled or not, since the engine would walk later pages in
  unfolded. The listener's own playlists, Liked Music, On Repeat, those on this machine and
  albums never fold. An AI artist's page opens on a banner with Not AI and the list's own form
  for a mistake (AiSList's for a channel, SoundProof's for a name). Mark as AI sits beside Block
  artist while the filter is on and takes the artist out of the queue the way a block does,
  skipping the song playing if it is theirs (the listener asked), but by channel id only: a name
  would take a different artist of the same name with it, so a row that links no channel leaves
  the queue alone. A change of the filter folds
  open pages again without fetching them; the switch and Mark as AI fetch the page on screen
  again, as a block does.

### D129. Every beta also ships a .deb and an .rpm, which do not update themselves (2026-12-21, maintainer)
Refines D87.
**Decision:** each native release carries `limusic-native-<version>-linux-x86_64.deb` and `.rpm`
beside the AppImage, packed by `native/packaging/linux/packages.sh` from the same two binaries in
the Linux leg of `native.yml`, so every push proves them. Package `limusic-native`, version with
semver's hyphen as a tilde (`2.0.0~beta.1`, which both formats sort before `2.0.0`). The binaries
go in `/usr/lib/limusic-native/`, where the app finds `limusic-login` beside itself through
`/proc/self/exe`, with `/usr/bin/limusic-native` linked to it; the .desktop file and the hicolor
icons keep the AppImage's ids. Dependencies are read from the binaries, never written by hand:
`dpkg-shlibdeps` on the Ubuntu 24.04 runner for the .deb (so `libc6 (>= 2.39)` and the t64 names
Debian 13 shares), sonames for the .rpm (`libmpv.so.2()(64bit)`, `libc.so.6(GLIBC_2.39)(64bit)`),
plus the Vulkan loader as a recommendation, which wgpu opens at run time and falls back to GL
without. A package copy is not `update::installed`: the bell and banner offer the release page and
`native_exe` is never written, so the classic app's hand-over (D119) skips it. Back to the classic
app finds a classic package through `classic_beside`, else opens the classic downloads.
**Why:** the classic app's .deb has been downloaded about 22,500 times against 31,700 for its
AppImage, and those users were offered only an AppImage, which needs FUSE, a writable folder and
libraries it does not bring. A package brings libmpv and WebKitGTK through the package manager.
Checked from bare Ubuntu 24.04, Debian 13 and Fedora 44 containers: each installs every library,
`limusic-native --self-check` passes, and removal leaves nothing.
**Binds:**
- A file a build gains goes into `packages.sh` too (with D87's three).
- Packages do not update themselves until there is an apt/dnf repository or a polkit install; the
  AppImage stays the Linux download that does.
- Not signed and not in `latest.json`: no updater takes them. Nothing reads a
  `linux-x86_64-deb` or `-rpm` key until one does.
- At 2.0 the package name moves with the ids: taking over the classic `limusic` package is part of
  that change.

### D130. Material You is a preset like the others; its shapes are the shell's, behind `Extra::material` (2026-12-21, maintainer)
Overturns D120's "Material You becomes Default".
**Decision:** `material` joins `theme::PRESETS`, read out of layout.css like every preset. Its
values use `var()` with fallbacks and `calc()`, so `theme.rs` evaluates them (`Vars`: a number,
`var(--x)` and its fallback, `calc(a op b)`, a colour token that names another). The custom
accent, or the cover's colour while Adapt colors to artwork is on, seeds it as the web's `m3Seed`
does (the OKLCH hue and a chroma scale); it never replaces the primary, and the artwork lays no
tint fills over it. The tint row shows for it as for Default. Its shapes (the `.theme-material`
rules in layout.css) are drawn where the shell already draws each thing, behind
`theme::extra(cx).material`: the titlebar and sidebar in the sidebar's colour with no rule
between them and the page; the page a sheet whose top-left corner is rounded off (24 px,
`sheet_corner`: a path in the frame's colour over the page, because a GPUI corner radius clips
nothing under it); the side panels solid and rounded on their open side; the sidebar's page item a
secondary pill with no bar; the play button a circle that squares off while playing. The Tauri
app's choice now comes over (D120).
**Why:** the maintainer asked for the Tauri app's Material theme. Its palette is a fixed violet
the accent or the cover reseeds; only the separate Matugen switch follows the wallpaper, so the
preset never needed the watcher the old note in theme.rs assumed.
**Binds:** a preset's own shape is a branch on `Extra` in the shell or the control that draws it,
never a check of the preset's name in a page. The kit's controls (switch, button, input, dialog,
popover) read the same switch as `Theme::material`, the M3 outline colour when it is on, so a
kit patch never asks the app. The seek line is `ui::wave`, a cached view of its own on a 24 fps
clock (D102); the sliders are `widgets::range` (seek, volume) and `widgets::slider` (the web's
shadcn `<Slider>`); a button's press morph is `Button::squeeze`, which a button that keeps its
own shape turns off. Not built yet: Matugen (listed in PARITY.md).

### D131. Right-to-left text on Windows is laid out from the right, in the vendored Windows backend (2026-12-21, #1018)
Where its runs go, its "Still wrong" and its test are superseded by D132 (2026-12-22).
**Decision:** the vendored `gpui-fast-windows` (D94) places each glyph run DirectWrite draws at
the origin DirectWrite gives it. A run with an odd bidi level (Arabic, Hebrew) starts at its right
edge and its glyphs, which DirectWrite hands in text order, go leftwards from there; they are then
stored left to right, and a line holding such a run has its runs sorted by position, as
cosmic-text and CoreText already hand them. Left-to-right runs land where they did before.
**Why:** GPUI laid every run left to right from a running width and ignored the bidi level, so on
Windows an Arabic title showed its letters joined but in reverse order, and a number or a Latin
tag beside it could land on the wrong side. Linux and macOS were
never affected.
**Still wrong:** right-to-left text that wraps. GPUI (`compute_wrap_boundaries`) breaks lines by
walking glyphs left to right, so a wrapped Arabic paragraph starts with its last words on its first
line, and on Linux a line that opens in Arabic does not wrap at all. It needs breaks in text order
and each line reordered on its own (UAX #9, L2).
**Binds:** a GPUI bump carries these `LIMUSIC` edits over with D94's. The test
`right_to_left_text_reads_from_the_right` in `theme.rs` runs on Windows CI and fails if they are
lost.

### D132. Text with Arabic or Hebrew in it is placed by us, on every platform, in the direction of its first letter (2026-12-22, #1018)
**Decision:** GPUI treats the order of glyphs on screen as the order of the text. A line with a
right-to-left character in it now goes through `vendor/gpui-fast/src/text_system/bidi.rs`
(`PlacedLine`, marked `LIMUSIC`): it takes the glyphs the platform shaped, in whatever order they
come, breaks the text into rows in the order it is read, and puts each row in reading order by
itself (UAX #9, L1 and L2, from the `unicode-bidi` crate the Linux backend already had). Carets,
clicks, selections, link areas, underlines and "..." read their places from there. A line without
such a character is found out once, as it is shaped, and keeps GPUI's own path untouched.
- **A paragraph reads in the direction of its first strong letter, left to right without one**
  (UAX #9 P2 and P3), on all three platforms. `gpui::reads_right_to_left` is the rule. It was
  Linux's already and is CoreText's documented default; DirectWrite is told (`SetReadingDirection`).
- Text fields: `gpui-base` 0.9.1 is vendored too (`vendor/gpui-base`). A selection is one piece per
  stretch of text that reads one way, every row of a wrapped line keeps the line's direction, and
  the Left and Right keys go the way they point in a right-to-left line, words and Shift included.
  Home is where the line starts, its right edge.
- Linux: the dots and vowel marks some fonts draw as glyphs of their own go where the font puts
  them (they sat at the letter's left edge), and a number that opens a right-to-left line is drawn
  (cosmic-text 0.19 left it out: "3 دقات" showed "دقات").
**Why:** titles, comments and lyrics are data, in another language than the interface as often as
not, so the interface's language says nothing about them; the first letter does, and it is what
Android and the web's `dir="auto"` go by. Forcing left to right, as Windows did, put the "(Remix)"
of an Arabic title at the wrong end. Placing the glyphs in one shared step, instead of patching each
backend's order, is what makes the three agree.
**Cost:** nothing that can be measured for left-to-right text (release build, i5-8400, best of 12
runs, before and after): shaping a 60-letter English label for the first time 47.7 and 47.0 µs,
one already shaped 0.76 and 0.75 µs, wrapping a 700-letter paragraph at a new width 39.5 and
39.3 µs, a frame that lays out and paints 500 labels 1.23 and 1.23 ms (0.6% more instructions).
An Arabic label costs 118 µs the first time (it was 81) and a 600-letter Arabic paragraph 226 µs
per new width (48, for rows that were wrong).
**Not done:** which edge rows and fields sit against is D134. Selecting right-to-left text in the
kit's `TextView` (release notes only) still follows GPUI's order. Looked at on Linux only: Windows
and macOS have the tests.
**Binds:**
- Never read a line's glyphs as text order, and never take "the next glyph" as the next letter:
  ask `x_for_index`, `stretches`, `index_for_x`, or go by each glyph's `index`.
- A translated string that opens with a Latin word or a name reads left to right in an Arabic
  interface; `i18n::init` puts U+200F in front of those (D134).
- A GPUI bump carries `bidi.rs` and the edits in `line.rs`, `line_layout.rs`, `elements/text.rs`,
  `fast/text.rs`, `fast/truncation.rs`, the Linux and the Windows shaper; a kit bump re-vendors
  `gpui-base` with `gpui-component`. `native/src/bidi_tests.rs` runs on all three in CI and fails
  if any of it is lost; the tests of fields, "..." and link styles sit in the vendored crates and
  run only when those are tested by themselves.

### D133. A sweep follows every page, GPU blocks stay small, and only the running driver's EGL loads (2026-12-22, memory)
Refines D51 and D78 (which swept every 8 MB of new covers).
**Decision:** four changes. The cover cache sweeps once the covers of any page settle, not after
8 MB of new ones. A picture made for a view that is gone (a header's wash) goes to
`covers::release`, and a light baked from a cover is a `Key::Baked` in the same cache, so both
leave GPUI's atlas with the next sweep. The vendored wgpu layer asks its allocator for GPU blocks of
8 to 16 MiB instead of up to 64. The first music video's EGL loads NVIDIA's vendor alone when its
driver runs, not Mesa's next to it.
**Why:** measured on a GTX 1060, release builds, swap off, offline library of 1346 songs, resident
memory without file pages (what Mission Center shows):
- Home, an artist and six album pages, Home again 30 s later: 126 MB before, 108 now. The new build
  with the old sweep rule read 124, and 107 after a forced sweep, so the sweep is the difference.
- GPU after the same pages: 48 MiB at start, 80 before, 64 now. The allocator had 64 MiB reserved for
  32 in use. Drawing every cover again to pack them closer was tried and freed nothing more.
- A video costs the same: 145 and 210 M instructions/s with the small blocks, 167 and 201 with the
  old ones, two runs each. Fixed blocks of 8 and 4 MiB did cost more (a texture per frame).
- 90 s after a video, Mesa's and LLVM's 28 MB of resident pages are gone. Without file pages it stays
  25 MB above the song before it (28 before): NVIDIA's GL keeps 12 to 18 MB in a bare C program too,
  after its context and display are destroyed.
**Still open:** 15 MB stays after a long list; `malloc_trim` gives 13 of it back, and a sweep only
trims when a cover left the cache. The lights have not been counted in a live session.
**Binds:** a picture baked by a view goes through the cover cache or `covers::release`, never a
table of its own: GPUI keeps an image in its atlas until `drop_image`. A GPUI bump carries the
`LIMUSIC` block sizes over with D78's edits.

### D134. Arabic is a language of the app, the layout is not mirrored, and Arabic text goes to the right edge by itself (2026-12-22, maintainer)
**Decision:** Arabic is in the language picker, half translated as it is (English fills the rest).
Hebrew is not. The layout stays as it is in every other language: sidebar, sliders, arrows and
paddings do not swap sides. What goes to the right is text, by its own direction
(`gpui::reads_right_to_left`, D132), whatever the interface's language:
- **Text over several rows sits against the right edge** when its paragraph reads right to left:
  descriptions, comments, lyrics. **Text on one row stays where the layout put it**, a title beside
  its cover, a one-line comment under its name. GPUI's text element does it
  (`TextLayoutInner::align_of`), only where no alignment is given; the links in the text move with
  it. Lyric lines ask for the right edge themselves, one row or more.
- **A text field goes by what is in it, one row or many**, placeholder included. A line longer than a
  one-line field shows its start and scrolls to the caret; an empty line follows the text above it.
- **An Arabic string that opens with a Latin word or a `{placeholder}` gets U+200F in front**, once,
  as `i18n::init` loads the catalog ("Last.fm غير متصل"). English the catalog falls back to is left
  alone: its full stop would jump to the left.
- Dates are day first with whole names, glibc's `ar_EG` ("22 نوفمبر 2026"), digits as in English.
**Why:** a mirrored layout is a second layout to build and look at on every screen, for one language
that is half done. Without the mirror a title on the right edge would sit away from its cover, and a
paragraph on the left has its ragged side where the reader starts each row. One rule in the text
element covers both, where a rule on each screen would be forgotten on the next one.
**Cost:** none that shows for left-to-right text (release build, i5-8400, before and after, best of
12 on a busy machine): a frame of 500 one-line labels 1.89 and 1.91 ms, of 500 twelve-row paragraphs
8.24 and 7.78 ms, of the same with an underlined link in each 11.71 and 11.64 ms. In instructions,
0.1%, 0.4% and 1% more.
**Not done:** the Tauri app shares the list and the setting, so it offers Arabic too, and picks it by
itself on an Arabic system. It keeps its paragraphs on the left, and a sentence that opens with a
Latin word in the order of an English one. YouTube's Home sections are told apart by their titles
(`home_shelves.rs` in `crates/innertube`): ten kinds are known in Arabic, the ones the feed carried
on 2026-12-22 (albums for you, featured playlists, fresh finds and music videos were not in it). Not
looked at on Windows and macOS.
**Binds:**
- No `text_right()` because a text is Arabic, and none because the app is: the text element knows.
  Painting text by hand, take the alignment from `TextLayout::line_aligns`.
- What `t()` returns can open with U+200F: trim it before comparing or sorting.
- Right-aligned or centred text over several rows has its underline, strikethrough and background
  under every row now (`line.rs`; upstream drew them from the left edge from the second row on).
- A GPUI bump carries, beside D132's files, `fast/interactive_text.rs`; a kit bump the edits in
  `gpui-base`'s `input/base` and `text_wrapper.rs`. Their tests run only with those crates.

### D135. A job that needs a Mac is a workflow of its own (2026-12-22, maintainer)
**Decision:** the macOS build leaves `native.yml` for `native-macos.yml`. `mac-retry.yml`, on
`master` with the Tauri app's workflows, re-runs a Mac job that GitHub dropped, up to seven times,
by the workflow's name, and never one that ran and failed. The repository variable `MAC_RUNNER`
picks the machine for every Mac job; unset, it is GitHub's `macos-15`.
**Why:** from 2026-12-10 to 12-22 GitHub had no Mac for 22 of the 76 macOS builds of this app and the
Tauri app's releases, and dropped each after 15 min. A run can be re-run only once all of it has finished, so inside
`native.yml` a dropped Mac waited for Windows, and marked green Linux and Windows builds as failed.
**Binds:**
- A new job on a Mac goes in its own workflow, takes `runs-on` the way `native-macos.yml` does, and
  its workflow's name goes in `mac-retry.yml`'s list. Renaming one renames it there.
- A change to how the app is built goes in both `native.yml` and `native-macos.yml`.
- `native-release.yml` takes its files from two runs, one for each workflow.

### D136. GPU memory follows what is on screen: covers decoded for their box, textures packed, two window buffers (2026-12-22, memory)
Refines D51, D78, D90 and D133 (whose 8 to 16 MiB blocks are now 4). Its commits say D135, the number
it had before the merge.
**Decision:** a cover is decoded no bigger than the box it is drawn in needs on that screen
(`covers::net_at`, `cover_for`), on a ladder of 19 sizes that tile a 1024 texture without a rest.
A sweep also gives up the textures of the covers on screen, so the next frame packs them side by
side; it follows every page and player view change, not only new covers, and ends with a
`malloc_trim` off the main thread (Linux) and the two frames the GPU layer frees textures in. In the
vendored wgpu layer (`LIMUSIC` edits): memory blocks of 4 MiB, the smallest the allocator makes; the
first atlas texture of a kind is 512, the rest 1024; paths are rasterized packed side by side into
textures of their size, not the window's, and those go a second after the last path; the window has
two buffers where the driver allows it, not three; one emptied atlas texture waits a second for the
next of its size.
**Why:** measured on a GTX 1060, release builds, swap off, offline, two runs each, against the
integration branch without D133 or this. GPU MiB from the driver, RAM without file pages in MB:

| | GPU 1254x774 | GPU 1080p | RAM 1254x774 |
|---|---|---|---|
| Home at rest | 54 to 32 | 98-106 to 44 | 132-137 to 94 |
| Home, 7 s after a scroll | 86 to 32 | 162-170 to 44 | 130-136 to 103 |
| Home again after a list of 1346 songs and albums | 86 to 32 | 162-170 to 44 | 132-139 to 114 |
| A music video | 305 to 259 | | 217-233 to 205 |
| Home, 10 s after it | 86 to 40 | | 171-184 to 163 |

- Scrolling Home costs the same at 1254x774 (495 and 502 M instructions a second) and 41% less at
  1080p (1181 and 697), where the old cache decoded covers again on every pass. The first pass after a
  start decodes and shrinks each cover once: 534 to 795 before, 618 to 677 now, six and four runs, so
  no difference that shows. Frame pace and draw times are the same (about 13.4 and 26.7 ms, 4.2 and 7.5,
  median and p95), and a video costs the same (138 and 136).
- One change off at a time in one build, one or two runs, 7 s after the scroll, GPU: whole covers +12
  (and +20 MB of RAM), blocks of 8 to 16 MiB +16, no packing +12 to 16, a third window buffer +6 (+10
  at 1080p). No trim: +25 MB of RAM. Window-sized path textures: +21 while a path is on screen
  (Material You's wave), nothing without one.
- After a sweep the last textures wait for two more frames, which an idle window does not draw: 12 MiB
  at 1080p until the pointer moved. The sweep draws them now, then nothing.
- `load` is the one place that makes a sweep due, a cover standing in at another size included: a
  sweep marked due that nobody starts blocks every later one until a restart (caught in review).
**Dropped, measured:**
- Scroll layer tiles (64 MiB budget): no screen makes one. `list` replays its rows, and Home,
  Library, album, artist, player, lyrics and Settings draw none.
- 512 textures for the whole atlas, and a cover cache of 4 or 8 MB: no change past the noise. The
  16 MB cache now holds about 140 cards' covers instead of 14.
- `gpu-dumb-mode` in mpv (40 MiB): thin lines break up when the video is drawn small.
  `hwdec-extra-frames` at 1 or 2 (28 MiB): it is the slack some codecs need not to stall.
- Handing the decoder's texture to wgpu without a copy: it could save our three copies of a frame,
  under 10 MiB of a video's 220.
**Still there, and why:** an empty window of this app takes 23 MiB at 1254x774 and 31 at 1080p: the
driver's own, the two buffers and 8 of ours. Home adds the glyphs and the 16 covers it shows. Glyph
textures never shrink, and 5300 Chinese characters at list size take 4 MiB: left alone. About 20 MB
of RAM stays after a long list, most likely GPUI's layout table, which keeps the size of the longest
page. A music video adds about 220 on NVIDIA: 64 for the CUDA context mpv's decoder makes, about 155
for its surfaces and mpv's textures, 4 of ours. Only decoding on the processor avoids those; that is
a choice between memory and power, not made here.
**Windows:** the covers, the packing and the sweeps reach it. Its GPUI layer (`gpui-fast-windows`)
still holds the two window-sized path textures all the time, 20 bytes a pixel (40 MB at 1080p), and
three window buffers: the same edits apply, unmeasured. macOS gets the covers and the sweeps.
**Binds:**
- A new picture asks for its box: `cover_for` or `net_at`, never `net` unless it is drawn at its own
  size. One that zooms asks for twice its box, a zoom moves by whole texels (`zoomed_cover`).
- A GPUI bump carries these edits over with D78's: `wgpu_context.rs`, `wgpu_atlas.rs`,
  `wgpu_renderer.rs`, `fast/frame.rs` and `fast/globals.rs` with both shader files. The pixel tests
  in that crate cover the paths and the atlas and run only there.

### D137. Rows act where they are: thumbs under the pointer, moves that never wait, bulk unlikes at a walking pace (2026-12-22, packet B2: row actions and the pill)
Amends D67's "the like is a mark, not a button"; builds D47's pill and D107's drag for the playlist page.
**Decision:**
- An album's or playlist's row shows like and dislike at the end of its title while the pointer is on
  it. The hover copy draws them over a fade into the row's own colour; the page's row under it holds
  bare hit spots that act only once the row has been lit for 100 ms (`hover::settled`), so a tap by
  finger or a click on the way past still plays the song. The liked mark after the title stays.
- Songs move within a playlist of yours in its own order: dragged, or with Move to the top and Move to
  the bottom in the row's menu. Ticked rows move together. Every move shows at once and none waits:
  moves made while a request is out go as one request after it (`writes::move_in_playlist` takes a
  list, all or nothing), and a refusal puts back the order YouTube last took. The page closing does
  not stop them. A pen or a finger holds a row by its number; anywhere else on it the list scrolls.
- Remove on Liked Music takes likes back one request a song through the import's gate
  (`writes::unlike_many`): seconds apart, none during a cooldown, fifty at most, stopping at the first
  refusal, or when the account changes, with the rest back in the list. Several songs dropped on
  Liked Music at once are refused.
- What needs a whole long playlist (Scroll to bottom, Play next, Move to the bottom, a sorted queue)
  waits in one list, `DetailPage::then`, and runs when the last page is in. That walk asks for four
  pages at a time (`InnerTube::playlist_pages`), as the Tauri app's does.
**Why:** rating from the list was two clicks through a menu, where the web has it on the row. The web
locks its rows while a move is saved, moves one row at a time, and not under a filter: putting forty
songs in order was forty waits. Liked Music has no bulk edit, and fifty ratings in a second is what
gets an account or an address flagged.
**Dropped:** an Undo on the toast (toasts carry only links), and a separate grip on every row for touch:
the number is one without another column.
**Binds:** a control that shows on a row's hover checks `hover::settled` before it acts. A bulk write
YouTube takes one item at a time goes through `import::paced_write`, never a loop of its own. A page
that waits for the rest of a playlist adds a `Then`. `Dragged::songs` is every song a drag carries.

### D138. Customize sidebar: links, sections and buttons switched and ordered in a dialog the sidebar previews (2026-12-22, maintainer's ask, discussion #1017)
**Decision:** Customize sidebar is a dialog with two lists, the links (Home, Search, Library, History,
Stats, Settings) and the library's sections (D73's parts and Folders). A row is dragged into place, by
mouse anywhere on it and by pen or finger from its grip, or moved from its right-click menu, and has a
switch. Under them, a switch for each button (Customize itself, Discord, light or dark, Find, New
folder, New playlist, the kind chips), and the cards hidden one by one, each with Show. Every change is
kept and drawn at once: the dialog dims the window to about a third of the usual
(`Dialog::overlay_dim`, a kit patch), so the sidebar behind it is the preview. It opens from the
sidebar's header, a right-click anywhere on the sidebar, and Settings › Appearance › Interface. A
right-click on a link or a section's heading also hides it at once, and a card's menu in the sidebar
has Hide from sidebar; each says in a toast where it went.
- History is new as a link and comes switched off: Library's header has it already.
- Settings can be moved but not hidden, and the fold button is not on the list: each is a way back.
- A hidden card leaves the whole sidebar (its pin too), and nothing else: Library and Home still list
  it. Hiding Liked Music and On Repeat everywhere stays in Settings (D123).
- Find still reaches everything in the library that is switched off or hidden, and a card found that
  way offers Show in sidebar. A hidden card that was only in Recently played comes back from the
  dialog: the library does not hold it, and it may be a playlist deleted since. A chip whose section is off goes, and one kind left has no chips. With every section off
  the library's header goes too.
- Reset puts the order and the switches back and leaves the hidden cards alone: they were picked one
  by one.
**Why:** people asked to hide the artists, On Repeat and playlists they never play (#1017, #851, #511,
#224), and each of those as its own Settings switch would have been a page of switches with no order.
Artists and albums switched off are not asked of YouTube either.
**Binds:** the arrangement is `sidebar/layout.rs` (`native_sidebar_order`, `native_sidebar_shown`,
only what was changed from how it comes) and the hidden cards `native_sidebar_hidden`. A new link is a
`Link`, a new section a `Part`, a new button a row of `TOOLS` drawn behind `arranged.shows(key)`.

### D139. One app: the Tauri app ends, this is Limusic (2026-12-23, maintainer)
Refines D105 and D122 (what stable waits for) and D119 (the switch); D1's "the Tauri app behaves the
same at every commit" ends with it, and so does D50's branch.
**Decision:** the Tauri app's code (`ui/`, `src-tauri/`) leaves `dev`, and this app lives there. The
Tauri app's last release is 1.6.0, cut from the `classic` branch. 2.0.0 is that app's next normal
update, offered to a growing share of its users, and support for the Tauri app ends two weeks after
the last of them is offered it.
- What 2.0 waits for is short: it starts, plays, signs in, and a moved profile keeps its library,
  settings and look. Keyboard focus, which D105 asked of a stable release, is the first item of 2.1;
  the rest of PARITY.md follows.
- What the app read out of the Tauri app's folders is its own now: `locales/` (the languages, listed
  once in `i18n.rs`), `native/src/theme.css` (only the rules `theme.rs` reads), `assets/icons/`,
  `crates/core/cipher_configs.json` and `crates/core/lastfm.keys`.
- `src-tauri/icons/128x128.png` stays, alone. Every released copy, the phone app's included, loads it
  from `master` for Discord.
- The root `Cargo.toml`'s version is the app's: the engine tells it to lyrics and scrobbling services
  and writes it into backups. `native-release.yml` refuses to release when the two files differ.
- The three Tauri release workflows stay until support ends: they build the tag they are given, so a
  fix to the last 1.6 can still ship.
**Why:** two apps meant every bug, pull request and translation twice, and most of the reports were
about web engines this app does not have. Beta users on all three systems report good performance and
stable playback.
**Dropped:** a second installer offered from a banner as the way to move people (D119's Try row stays
for who wants it now): people who just waited for an update do not want another one.
**Binds:** a change to the engine answers to this app only. The profile's format still has to open what
1.6.0 wrote. Nobody may go from 1.5.0 straight here: only 1.6.0 writes `auto_backup_web_prefs`, where
the theme, pins and signed-out library come from (D120).

### D140. On Windows the new app uninstalls the classic one, on its second good start (2026-12-23)
`takeover.rs`. The setup installs beside the classic app, so people would keep two Limusics.
- The app does it, not the setup, and only once an earlier start kept its window up for 20 s
  (`native_ran`). A copy that cannot start leaves the classic app working. Back to the classic app
  clears the mark.
- A beta does it only where the classic app already hands its launches over (`native_front`, D119): a
  beta installed by hand beside a classic app still in use is somebody trying it. A stable build
  always does.
- Every shortcut to the classic exe on the desktop and the taskbar is written anew, found by where it
  points, before the uninstaller runs. That one gets `/S /UPDATE`: without `/UPDATE` it deletes the
  shortcuts, the taskbar pin and the login entry.
- An install for all users (needs admin) and an `.msi` stay. Their launches still come to us.
- `limusic-native --take-over` does it with no window, for the test in `native.yml`
  (`packaging/windows/test-takeover.ps1`), which installs the real 1.5.0 first.
**Why:** nobody on the project can sit at Windows for this, and a silent uninstall has to be proved on
every push rather than once by hand.
**Binds:** the profile is one folder for both apps, so nothing here may delete it.

### D141. Limusic again, and the packages upgrade the classic ones (2026-12-23)
Ends D121's Limusic Beta; refines D129.
- What a user reads says Limusic everywhere: `APP_NAME`, the `.desktop` file, the Windows setup, the
  exe's description, the `.app` and the DMG. The ids still keep the alphas' names (D121).
- Two of those names are the classic app's own on purpose. The Start menu entry `Limusic.lnk` replaces
  its `limusic.lnk`, so a pinned tile opens this app; `Limusic.app` replaces its `limusic.app` when
  dragged to Applications. So "is this the classic app?" is never asked of a path alone:
  `classic_beside` reads the bundle's binary, and the uninstaller gives a classic app that is still
  there its Start menu entry back.
- The `.deb` and `.rpm` are package `limusic`: installing one upgrades the classic package in place
  and takes the place of the betas' `limusic-native`. They keep `limusic.desktop` (pinned launchers)
  and `/usr/bin/limusic-app` (the classic login entry) as ways into this app, plus a hidden
  `limusic-native.desktop` for what looks an app up by its window's id.
- A package copy can start at login now: its binary under `/usr` is what the entry names.
- `--self-check` in an AppImage that cannot start answers with the same words as the dialog, on one
  line. The classic app shows that line when a switch fails.
**Why:** 2.0 is the classic app's next version, not a second app beside it.
**Binds:** a file the classic package installed under a name users point at stays in ours.

### D142. A stable release is GitHub's Latest and still hands the classic app its own manifest (2026-12-23)
Refines D86.
- One workflow for both kinds (`native-release.yml`), told apart by the version: `2.0.0-beta.4` is a
  prerelease tagged `native-v…`, `2.0.0` is tagged `v2.0.0` and becomes Latest. `update.rs` builds
  release links the same way, and What's new lists this app's versions, 2.0 and up.
- The channel stays the `native` prerelease, for both. Its manifest is attached to a release as
  `native.json`. Every stable release also carries the last classic release's `latest.json`: that is
  the address every classic install asks, and one from before 1.6.0 has to be offered 1.6.0 (D139).
  The workflow and `channel.sh` both refuse a stable release without it.
- `scripts/channel.sh` publishes a draft and moves the channel, and sets the rollout: the percent of
  classic installs, per system, that are offered this app. It carries the rollout over to each new
  version, so publishing 2.0.1 at 25% does not put it back to nobody or open it to everybody.
- Files are named as the classic releases named theirs (`limusic_2.0.0_amd64.deb`): the AUR package
  and AppImage managers build their links from those names, so 2.0 reaches them like any update.
- The builds carry the player-cipher registry of the day (`scripts/bake-cipher.sh`), as the classic
  ones did: a first start on a network that blocks GitHub's raw files still plays.
**Binds:** Latest's `latest.json` is never this app's manifest.

### D143. A profile that never saw 1.6 is read from WebKit's own file (2026-12-23)
Refines D120 and D139.
The updater takes everyone through 1.6.0, which copies the web app's theme, pins and signed-out
library into the database. A `.deb`, an `.rpm`, the AUR package or a download from the website does
not: 1.5.0 is replaced by 2.0 directly. When the copy is missing, `ui/carry.rs` reads the same keys
from the webview's localStorage file, read only: one SQLite table on Linux and macOS.
Windows' webview keeps a LevelDB, which is not read, so someone there who downloads the setup over
1.5.0 gets the default look, no pins, and signed out not the albums and playlists they saved. Their
files stay, and the carry is not marked done. Accounts, listening history, local playlists and the
engine's settings are in the database and always come over. So what we tell people on 1.x is to
update inside the app, which goes through 1.6.0.
**Binds:** the key list is the Tauri app's last (`WEB_PREF_KEYS`), and 1.6.0 was its last release.

### D144. Nothing runs that nobody sees: media keys wait, the search box and the themes are built once, no scroll layers (2026-12-23, performance)
Refines D78 and D133. Numbers D139 to D143 belong to the move to one codebase.
**Decision:**
- souvlaki is vendored (`native/vendor/souvlaki`, 0.8.3) for one edit: its MPRIS thread sleeps until
  there is something to say, where it woke every 10 ms.
- The title bar's search box is drawn as a cached view.
- theme.css is parsed once (`theme::RULES`), not once per rule each time a palette is asked for.
- gpui-fast's scroll layers are off (`GPUI_SCROLL_LAYERS=1` turns them on). Holding hover still while
  the wheel turns is a part of its own and stays.
**Why:** measured offline at 1080p, release builds, and in one process switching back and forth where
the two ways could live side by side:

| | Before | After |
|---|---|---|
| Wakeups a second at rest | 267 | 169, the NVIDIA driver's and the probe's own |
| Playing on Home, main thread, M instructions a second | 43.9 | 36.9 |
| Player view with word-synced lyrics, the same | 240 | 205 |
| Scrolling Settings › Appearance, M cycles a frame | 47.3 | 16.1 |
| The same, frames a second on a 75 Hz screen | 66 | 75 |
| Scrolling Home, M cycles a frame | 21.3 | 16.8 |
| Scrolling a list of songs, the same | 11.6 | 9.5 |
| Scrolling an album, the same | 17.5 | 14.4 |
| Scrolling the queue, the same | 18.5 | 16.1 |

- A text field writes to its own state as it draws. A view that is not cached counts any change to what
  it read as a reason to draw again, so the search box was built anew on every frame anything moved.
- The Appearance page asks for eight palettes a frame, for its chips. Each read the whole stylesheet
  four times over and made a new string for every line of it: more than half the page's time.
- D136 found that no screen of ours is ever drawn from the layers' tiles. Keeping track of them was
  the 13 to 21% above. Lyrics and Settings cost the same either way.
**Dropped, measured:**
- wgpu's check of indirect draws, which we never make: 0.4 MB and 1 to 2 ms at start, not worth
  another vendored edit.
- Drawing with the window hidden: nothing to win, 0 frames and 1.2% of one core while playing.
- 14 MB of the RAM read at start in the tables of D133 and D136 is the NVIDIA driver's shader
  compiler, loaded only while its cache on disk is empty. An installed app has it for its first
  launch, a probe with a new profile had it every time. Home at rest reads 86 to 88 MB without it.
**Binds:**
- A text field that stays on screen outside a page goes in a cached view.
- What a view asks for on every frame is parsed or read once, not in `render`.
- A GPUI bump carries `fast/layers/mod.rs` over. Try the layers again when a page turns out to use
  them. souvlaki 0.9 still polls and brings new Windows and macOS code, so it is a change of its own.

### D145. The sleep timer lives in the ⋮ menu and shows in the bar only while it runs (2026-12-23, #1023)
Refines D72.
- **Where:** Sleep timer is an entry of the player's ⋮ menus (the bar, the player view, theater),
  ticked while one runs, as the tempo dialog is. A moon always in the bar was the first version: a
  button used once a night, taking its room from the volume all day. Running, a pill with the
  minutes left sits at the end of the transport's row, over the song's length, out of the flow so
  nothing moves as it comes and goes. Its fill drains with the time. A card too narrow for its words
  shows the moon alone, then a dot on the ⋮ button (`bar::pill_words`): a timer that will stop the
  music is never out of sight, and the menu ticks it and opens it.
- **The panel** (`sleep::Panel`) is one view, in a dialog from a menu and in a popover from the pill:
  the time left in big type over the playing cover's light (`cards::lit_of`), the hour the music
  stops, a slider to two hours in steps of five minutes, four lengths a click each, and the end of
  the song with its cover. A choice takes at once: there is no Start. Running, the lengths give
  way to ten minutes more and Turn off.
- **The end is a fade.** The engine brings the sound down over the timer's last ten seconds
  (`Player::duck`, which holds the sound under the listener's level without changing it), then
  pauses and lets go. Put off or turned off meanwhile, the sound comes back up at once.
**Binds:** what scales the sound for a while goes through `Player::duck`, never `set_volume`, which
is the listener's own level and is saved.

### D146. A video's frames go into one GPU texture (2026-12-23, performance, from #1026)
Refines D44, which made a new picture of every frame. D145 belongs to the sleep timer (#1023).
**Decision:** `Picture` keeps one of gpui-fast's dynamic textures per video and writes each frame into
it: a new one when the size changes, on a new song (the last one fades out over it) and after a lost GPU
device; none while nobody sees the picture. gpui-fast had this for DirectX and Metal, its wgpu layer has it
now (`fast/dynamic_textures.rs`, marked `LIMUSIC`).
**Why:** measured offline, 720p on the stage at 1080p, GTX 1060; the cycles in one process, switching back and
forth, the memory in two launches each:

| | A picture a frame | One texture |
|---|---|---|
| H.264 at 30 fps, main thread, M cycles a second | 249 | 227 |
| The same, whole app | 334 | 313 |
| VP9 at 24 fps, main thread | 229 | 208 |
| The same, whole app | 301 | 277 |
| RAM while it plays, MB | 143 to 147 | 133 to 136 |
| GPU memory while it plays, MB | 291 | 281 |

What is on screen is the same picture, paused on one frame and compared.
- wgpu's uploads follow the device of the last window made or recovered (`upload_to`), not the first
  device made: where Vulkan is only software, that first one is thrown away for GL, and a texture on it
  ended the app at the first frame. A window still on another device skips the sprite. Compare devices
  by address: wgpu's `==` takes the first ones of two instances for the same.
- `paint_dynamic_texture_rounded` cuts the outermost texels off, as `room::stretch_round` does. The
  DirectX sampler wraps around, so without that each edge blends in the opposite one: seen with
  gpui-fast's own Windows backend under Wine.
**Dropped, measured:**
- A second pack buffer for the readback: every picture a frame late (33 ms at 30 fps), and the frame
  thread costs the same.
- Reusing the frames' buffers: no page faults and the same cycles without it, on Linux. Windows was not
  measured.
**Binds:** a picture that changes many times a second goes in a dynamic texture, not in a new
`RenderImage` each time. A GPUI bump carries both `dynamic_textures.rs` over. A new renderer calls
`upload_to` for each window.

### D147. A picked app icon is worn everywhere the system shows one, and what starts the app wears it too (2026-12-23, maintainer's ask, #173)
**Decision:** the icon is the Tauri app's file, `<data dir>/app-icon.png`, and its being there is the
whole setting: a picture picked in either app is worn by both, with nothing to import. The first
launch here gives it to the places below. `appicon.rs` owns all of it:
- **In the app and the tray**, everywhere, at once.
- **Every window** (`appicon::dress`): the taskbar and Alt-Tab on Windows, `_NET_WM_ICON` on X11,
  `xdg-toplevel-icon-v1` on Wayland where the compositor has it. GPUI had no call for a window's
  icon: `Window::set_icon` is ours, in the vendored `gpui-fast` and `gpui-fast-linux`.
- **What starts the app** (`appicon::sync`, at launch and on a change), so the icon stays once it
  quits. Windows 11 draws a taskbar button, Start and the desktop from the shortcut and not from
  the window, which is why the Tauri app's icon never reached that taskbar (#299): the listener's
  shortcuts to this exe get an `.ico`. On Linux the icon goes in the user's own icon theme folder,
  over the package's, and an AppImage's launcher entry gets its `Icon=` line pointed at it, the old
  one kept in `X-Limusic-Icon=`.
- **macOS:** the Dock while the app runs, inset as the Dock's own icons are. The bundle on disk is
  not touched: its signature covers the icon, and a broken one stops the app from opening.

Reset puts every one of them back. A shortcut the listener gave an icon of its own in Windows, and a
launcher entry that is a link, are left alone. Any format the app can read is taken (the Tauri app:
PNG only), of any shape, kept at 512 px at the most; a file that is no picture changes nothing.
**Why:** the icon was one of the most loved settings of the Tauri app and is among the most asked for
here. A window's icon alone is half the feature: most people see the app through its launcher.
**Dropped:** an icon for the exe itself, which every update replaces, and for the `.app` on disk; the
Discord card and the installers keep Limusic's own.
**Binds:** a new window calls `appicon::dress(window)` as it opens and sets `crate::APP_ID`. The app's
logo in the app is `appicon::logo()`, never the bundled file. The systems cache an icon by its path,
so a file one of them points at has the picture's stamp in its name.

### D148. Every page's list has a scrollbar, drawn by the shell (2026-12-24, a tester's report)
**Decision:** the shell draws one bar over the page on screen (`scrollbar::over`), from the page's
`ListState`, above the hover layer; the sidebar, the queue and the comments draw their own. It ends
where a side panel or the player bar's card starts. When it shows (while scrolling, under the
pointer) is the system's setting, as the kit reads it. The thumb is the Tauri app's: the muted text
colour at 35%, 55% under the pointer, on no track.
Two edits in the vendored `gpui-fast` list (`LIMUSIC`) make it tell the truth:
- A row not laid out yet counts as tall as the middle one of those that were, where it counted as
  nothing: the thumb of a long playlist shrank as it was scrolled, and a drag stopped at the last row
  drawn. Measuring every row instead (`measure_all`) lays out thousands of them at once.
- A drag calls the list's scroll handler, as the wheel does: the next page of a long list loads.
**Why:** only Settings had a bar, and the kit's own thumb colour is our hover wash, unseen on the
page. Inside the page a lit card's copy would cover the bar, and its fade would draw the page again.
**Binds:** a new page with a `list` adds it to `page_list` in the shell's `render`.

### D149. The system's font list is kept on disk on Linux, in a vendored cosmic-text (2026-12-24, maintainer's ask)
**Decision:** `cosmic-text` 0.19.0, which GPUI draws text with on Linux, is vendored in
`native/vendor/cosmic-text`, its edits marked `LIMUSIC`:
- **`font/list.rs`:** the names, styles and weight axes of the installed fonts are written to
  `<data dir>/system-fonts.list` and read back at the next start, on a thread `main` starts first. The
  list holds while no font folder changed (inode and change time of each); a new font makes it again.
- **`font/system.rs`:** a font's weight axis is read once, not once per family, weight and style.
- **`font/fallback`, `shape.rs`:** a script's own font, and the emoji font, are taken in the nearest
  weight when they lack the text's, and a lone "ー" is known as Japanese. Each of those opened about 100
  fonts to end up at the same one.
- **`font/fallback/unix.rs`:** Chinese, Japanese and Korean also take the fonts of one region ("Noto Sans
  JP"), not only "Noto Sans CJK" (2026-12-27). The order is "Noto Sans CJK" of the text's region, then
  that region's own font, then those of other regions. Kana is Japanese and Hangul is Korean; Han
  characters take the region of the system's language, or Simplified Chinese. With "Noto Sans CJK" alone,
  20 titles took 196 ms among 1490 fonts and take 5 ms now.
- **`shape.rs`:** the wide marks of that text ("（Cover）", "Go！") take the Japanese fonts too
  (2026-12-27). They name no script, so every font was searched, and Medium text got them from a serif.
- **`font/fallback/mod.rs`:** the search of every font runs once per character, weight and style
  (2026-12-27). It keeps the font it found, or that no font has the character. 10,495 symbols and
  titles in Medium took 11.8 s each time, and take 0.4 s from the second time on.

**Why:** the window took 3 to 5 s to open. cosmic-text opened every installed font (933 files here) before
the first frame, then all of them again for each weight on screen. That hides in the page cache on a
second start and shows on the first one of the day. From exec to the first frame, release build, SATA
SSD, medians:

| | before | now |
|---|---|---|
| nothing cached (first start of the day) | 3990 ms | 1450 ms |
| all cached | 460 ms | 340 ms |

**Dropped:** drawing the views after the background reads to spare a wait on the database (7 ms), and
building the GPU pipelines once instead of twice when the compositor draws the frame (20 ms): not
worth a patch to the renderer. About 0.8 s of the first start is the system loading 209 libraries, most
of them libmpv's, before `main`: loading libmpv later is the next step, if anyone wants one.
**Not covered:** Windows and macOS ask the system for fonts and never had this scan. Their start has not
been measured; every log has a `window up ms=` line now, counted from `main`.
**Binds:** a GPUI or cosmic-text bump carries the `LIMUSIC` edits over. A change to the fallback is
compared with the original for every symbol and emoji at 400, 500, 600 and 700: taking DejaVu Sans in the
nearest weight too turned 😍 black and white. Nothing slow goes before the window in `main` without
its number here.

### D150. The equalizer: what the graph shows is what is heard, and a boost never distorts (2026-12-24, maintainer's ask, #692)
**Decision:** one equalizer for everything the player plays, in a dialog from the player's ⋮ menus and
Settings › Playback (D72: no bar button). Ten sliders or up to twelve free points, over an optional
correction for the listener's headphones (AutoEq's 6,032, bundled: 340 KB), under one level.
- **The sums are in `limusic_core::equalizer`,** the same ones mpv's filters do, so the curve on screen
  is the sound: measured through FFmpeg, 0.001 dB apart at the most. A slider is heard at the value it
  shows: neighbouring filters overlap, so their gains are solved for, where setting each filter to its
  slider lets the sum land elsewhere (ten one-octave filters at +6 make nearly 9).
- **The level is worked out** from the highest point of everything together, so nothing clips and
  nothing is turned down for no reason. By hand it may go over; the dialog then says so, and a
  limiter catches the peaks. The sums agree with the levels AutoEq publishes to 0.1 dB (median) and
  0.2 (p99).
- **A change is never a click** (`player::eq`). mpv rebuilds a filter whose text changes, which is one.
  Values go to the running filters as commands, 1.5 dB a step at the most, and to a file the chain reads
  at its head, since mpv builds it again from its text on a seek. Filters are only ever added, flat,
  and a filter graph's own text never changes with its values.
- **"Hear the original" keeps the level** and drops only the filters: of two sounds the louder one
  always seems better.
- The spectrum behind the graph is measured in the same chain (`aspectralstats` on 24 bands riding
  as extra channels, 2% of a core) and only while the dialog is open; the song's own channels pass
  bit for bit.

**Dropped:** FFmpeg's ready-made equalizers: `superequalizer` has 18 fixed bands that cannot change while
it runs, `anequalizer` has no shelves, which headphone corrections need, and `firequalizer` delays the
sound. One profile per sound output or per song, and sharing presets: later, if asked for.
**Binds:** a new effect in the player's chain has its own labelled entry, whose text stays the same
while its values move. Anything that can raise the level goes before `@eqlevel` and into
`Equalizer::level`. A stored equalizer that does not read whole is dropped for the default, never
half applied; the two settings (`equalizer`, `equalizer_presets`) travel in a backup.

### D151. Word animations, glow and colors are back in the lyrics, drawn on the GPU only while a word moves (2026-12-24, many listeners' ask)
**Decision:** What the Tauri app's Enhanced Lyrics card offered is in this app, on top of the native
sweep instead of in place of it. Everything is off by default.
- **Highlight** gains Crisp (the sweep with a hard edge). Sweep, Word and Line stay as D115 has them.
- **Word animation:** None, Bounce, Float, Wave, Pop, Slide, with an intensity from 25 to 200%. The
  moves are larger than the Tauri app's, where the six could hardly be told apart. A held note (a
  second or more, on Sweep and Crisp) keeps its crest and halo and takes no animation, a script whose
  letters join moves in one piece, and reduced motion turns it off.
- **Glow intensity,** 0 to 100%, on every word. At 0 only held notes glow, as before. A light theme's
  text would glow as a smudge, so the accent glows there.
- **Color:** the theme's text, its accent, or one of the eight accent picks, each brought to the
  brightness the light or dark mode needs. It reuses `native_lyrics_accent` ("0", "1", "#rrggbb").
  (The mini player drew whole lines in this color and nothing else until D186.)
- **One panel, two places** (`lyrics/look.rs`): the lyrics footer's popover and Settings › Playback ›
  Lyrics display. A sample line at its top sings each pick, so Settings is no longer tuned blind, and a
  reset appears once anything is off its default.
- **Carried over:** whoever had Enhanced Lyrics on in the Tauri app gets it back at the next start,
  also on a profile that came over before this existed (`carry.rs`, `native_classic_lyrics_carried`).

**How it stays cheap:**
- A moving word is left clear in the laid-out text and its glyphs are painted over it by
  `Window::paint_glyph_moved` (vendored): the atlas' own glyph, moved and scaled by the GPU at fractions
  of a pixel. Nothing is laid out, shaped or rasterized again, and every font and script works.
- A run of words asks for frames only while one of its words changes and sleeps until the next one
  (`moves::Clock`). Before this a sung line drew every frame from its first word to its last, so a line
  with a pause in it, and every line on Word, got cheaper with no animation too.
- A halo is one small picture per glyph and colour (`sweep::halo_image`), blurred once at 20 px from
  the glyph itself and scaled to any size. It replaced a resvg filter per letter, size and screen. Past
  240 of them, those not drawn for 5 s go.

**Measured** (main thread CPU time of one line a frame, development build): the words take 0.03 ms at the
defaults and 0.02 to 0.05 ms with Wave at 150%, the halos another 0.01 to 0.05 ms at a glow of 70%. The
first time a letter glows costs 0.2 to 0.5 ms, once.

**Why:** D114 and D115 dropped the card because it came from a rushed pull request, cost a lot in the
web app and was tuned blind. Many listeners missed it after 2.0. The cost and the blind tuning were
faults of how it was built, and both have an answer here. The panel is in Settings too because a small
button in a footer is where people did not find it.
**Binds:** a new way for lyrics to draw is a field of `Prefs`, a row of `Look` and, when it changes a word
over time, part of `Ink::lasts`, or the run sleeps through it. Text that moves goes through
`paint_glyph_moved`. Overturns D114's "not ported" and D115's "no word moves per frame, no glow or
intensity slider" and "never a Settings row"; a guessed timing still draws as whole words.

### D154. Text that says something can be marked and copied; what a drag moves copies from its menu (2026-12-25, users' reports)
**Decision:** three ways to the same clipboard, by what the pointer already does there:
- **Marked with the mouse** (`widgets::selectable`): the headers of albums, playlists, artists and
  folders (title, artist, badges, description), the player view's and theater's title, artists, album
  and year, comments, lyrics with no timing, the text of an error. A drag, a double click or a triple
  click marks, Ctrl+C or the right-click's Copy copies; Copy with nothing marked takes the whole text.
- **Copy name** in every song's and card's menu (`share::copy_names`): the title, the artists, each
  artist, the album. A row and a card are drag sources and one big button, so their words cannot be
  marked. The player bar goes with them: its lines scroll and its right-click is the song's menu.
- **Copy line and Copy all lyrics** on a right-click in timed lyrics, whose lines seek on a click and
  move by themselves.

A link stays a link: a click opens it, a drag over it marks it (`widgets::dragged`).
The marking is the kit's `SelectableText`, patched in the vendored `gpui-base` (`LIMUSIC`): it starts only
on text (it started anywhere, so a slider or a Shift+click on a song marked what it passed), a
release a link swallowed still ends it, texts side by side copy as one line and a drag let go past them
takes them all, text cut with an ellipsis copies whole, right-to-left text shows what is marked, and
`SelectableText::over` marks a text drawn by another element (a comment's timecodes).
**Why:** a webview gives this for free and GPUI draws text as a picture: nothing in the app could be
copied but a link.
**Binds:** a new screen's names, facts and prose go through `widgets::selectable`; its rows and cards get
Copy name from `tracks::track_menu` and `cards::item_menu`. Button labels, section headings and menus stay
plain.

### D153. A song's link never replaces the queue unasked (2026-12-25, maintainer's ask)
**Decision:** while there is a queue, a link to a song (YouTube or Spotify) shows a row for each thing
to do with it, in the panel under the titlebar's field and in the Ctrl+K palette: **Play now**, **Play
next**, **Add to queue**, **Start radio**. Play now is first and lit, so paste and Enter still plays at
once, and it is new (`AppState::play_now`): the song goes in right behind the playing one, ahead of every
Play next, and is jumped to; the queue carries on after it and Previous goes back. Start radio is what a
link did before, and its row says that it replaces the queue. A link from outside, which has no field to
show rows under, opens the palette on them. With nothing in the queue a link opens as it did, with its
radio.
- A Listen Together guest gets Play next and Add to queue, both a suggestion to the host. While the bar
  shows another device there is no Play now: the device link has no action for it.
- Links to albums, playlists and artists open their page, which never touched the queue.
**Why:** listeners asked for it: opening a link threw away what they had lined up, and Play next or Add
to queue took a search for the same song.
**Dropped:** a dialog of its own (D77 rules it out, and it is a step more for a pasted link); the song's
name and cover in place of the link, which costs a YouTube request each time a link is looked at; a
setting that remembers the answer, until someone asks.
**Binds:** a new way in for a link builds a `palette::Offer` and shows its `hows`; nothing calls
`start_radio` from a link by itself.

### D155. Search is one field over a board of results, and every tab keeps loading (2026-12-25, maintainer's picks)
**Decision:** the Search page redrawn, no longer after the Tauri app's.
- **One field.** The page's own is the field: the titlebar's steps aside while the page shows (it is
  back when the player view covers it), and the page has no title. It stays pinned, with the category
  chips beside it, or under it on a narrow page. It takes the cursor when the page opens empty and when
  Search is picked in the sidebar, with an earlier search selected so typing replaces it; never on
  Back. It takes links too, as the titlebar's does.
- **All is a board, not an artist's page** (`search/board.rs`): the top result as a photo card about a
  third of the page wide beside the songs (ten in two columns, five in one, under it when narrow), those
  YouTube puts with it first; the first video large among small ones; albums and artists side by side; playlists
  by their four covers. What the top result shows is not repeated below it.
- **The top result's card** (`search/top.rs`) shows the artist behind it: their photograph, with the album or
  song found, or for an artist their newest release, as a cover on its corner. Play, then radio (artist,
  song) or shuffle (album, playlist), then the ⋯.
- **Related searches**, YouTube's own completions of the query, are pills in a line over every tab.
- **Every tab but All goes on as it scrolls**, 20 at a time (`Feed`, one a category; `more_songs` and
  `more_cards` in `endpoints.rs`). A page that brings nothing new ends the list; one that fails says so
  with a Try again and is not asked for again by itself. Videos name their channel and views.
- **Recent searches are pills**, two lines at most, with the picture of what they found
  (`native_recent_faces`, this computer's own, kept out of backups like the searches). A link opened from the field is not
  kept as one.
- **A mood is a poster**: three covers from inside it, joined into one picture (`covers::collage`) that fades
  into its colour and leans in as one under the pointer, its name, and on the larger ones what is in it. This drops D45's records and sleeves, their hover animations and the code that baked
  them, and `hover::Look::since` with it.
**Cost:** a search sends three requests as before, then its completions when the field has not already asked for
them, the artist's page when the top result has one (what Home keeps in `native-artists.json` is used while
fresh), and the first page of albums, artists or playlists when their row on the board is drawn and the search
found too few to fill it. The artist's page is never stored: the bell reads a kept artist as one to watch
(`artists::one`). The tabs' next pages are asked for signed out, as their first ones are.
**Why:** the page still had the Tauri app's layout, and stopped at 20 of anything. A first redraw, an artist's
banner across the page with large recent cards and moods as aura cards, was turned down: it read as an artist page,
and the aura card is Home's weakest.
**Dropped:** that banner; the primary's wash behind the title.
**Binds:** a page with a search field as its subject hides the titlebar's (`topbar.rs`, `on_page`). Nothing
stores an artist only searched for. A list YouTube pages keeps loading as it scrolls; it does not stop at the first page.

### D156. A cover someone else sends loads from Google's image hosts or not at all (2026-12-25)
**Decision:** a `Track` read off the wire (Listen Together, a linked device) keeps its `thumbnail` only when
`listen_protocol::google_image` says so: https, on googleusercontent.com, ggpht.com or ytimg.com. The check is
in the type's own `Deserialize`, so every message that carries a track has it, in the app and in the sync
server both. A playlist file (`m3u.rs`) and a phone's play history go through the same function. The row then
shows YouTube's cover for the song once it plays, or the placeholder.
**Why:** a room's next cover is loaded without a click. An address from someone else could make the app fetch
anything it can reach, and a cover that is a path is opened from disk (`widgets::cover_src`), which local files
need. The song ids had this rule already (`listentogether::shareable`), the covers did not.
**Binds:** a new field or message that carries a picture, a path or a link from another person's app is checked
where it is read, not where it is drawn. A cover from another host needs that host added here first.

### D157. Customize layout: the top bar is the listener's too, arranged on a copy of it (2026-12-26, maintainer's ask)
Adds to D77 and D138.
**Decision:** Customize sidebar is now Customize layout, with a tab for the sidebar (D138, unchanged) and one for the
top bar. The top bar's tab shows a copy of the bar: an icon is dragged along it, across the search field to the other
side, or off it to take it away, and what is not on it waits underneath, put in by a click or a drag. A click on an icon
shows its options in one line under the copy: a step to the left or the right, take off, and for Discord, Last.fm and
ListenBrainz whether it always shows. The bar itself, behind the dialog, changes with every step. A right-click on an
icon of the bar hides it or opens the tab; Settings › Appearance › Interface opens the dialog.
- **ListenBrainz has a mark of its own**, beside Last.fm's: each shows while its account is connected, so a listener with
  one of them sees that one. Its card says why when ListenBrainz refuses listens. Always shown and off, a service's mark
  is faint and its card turns it on or leads to where it is connected. For Discord, "Always show" is on by itself once
  presence has been used: turned off from the bar it went away, and people looked for the button to turn it on again
  (#1079). Switched off, the icon goes with presence.
- **What can be added:** the sidebar's links, the bell, the command menu, tempo and pitch, the equalizer, the sleep timer,
  light or dark, and up to four dividers. An icon whose thing is on, or whose page is open, is in the primary.
- **The account can be moved, not taken off:** it is the only way to sign in. The search field is on or off, always in
  the middle.
- **A narrow window** drops the icons nearest the middle first, from the wider side, and keeps the account and room to
  drag the window by (`Bar::fit`). A divider is drawn only between two icons.
- Home keeps its bell when the bar has one: two buttons on one card, open under the one that was pressed.
**Why:** people asked both for fewer icons up there and for more, and for Discord and scrobbling to stay in view. A page
of switches would not show an order that runs sideways; a copy of the bar is how browsers and macOS do it.
**Binds:** the bar is `topbar/layout.rs` (`native_topbar`). It keeps what was taken off by name, so an icon the bar gains
later shows by itself. A new icon is an `Item`, drawn in `Shell::bar_item`; one that reports something shows only while it
is on (`Item::is_service`) unless the listener wants it always. The top bar comes as D77 left it: a new `Item` that is not
part of that starts under Add to the bar.

### D158. Linked devices share the look and the recent searches, as Limusic 1.6 does (2026-12-26)
Adds to D99, refines D120.
**Decision:** Settings › Appearance has "Match my other devices" while a link exists, and recent searches go both ways
with a device both sides share with (the switch D99 has on each device). The messages are 1.6's and the phone's, unchanged:
`sync_theme` and `sync_searches` (`limusic_core::devicelink`), read and written in `ui/linked.rs` and `search/recent.rs`.
- **What the look is:** the preset, the accent, the tint, the roundness and the two bundled faces; null is the preset's
  own, so matching a device that set none of them clears the ones here. **Light or dark is not on the wire**, nor are a
  song's colours: each device keeps its own. A face only this computer has goes out as null, and a look that names no
  face leaves that one where it is; 1.6 dropped it.
- **No echo:** what is drawn is held against the wire's look as last sent or taken (`linked::Sent`), after every
  `theme::apply`. Only a difference counts as a change by the listener. So a look put on, light or dark, a cover's colours
  and the same theme picked again send nothing, and a new way to change the look is covered without calling anything.
- **Several devices:** the newest look wins on its own time and is passed on under it. From when the engine takes a look
  until the window has it on, a device that asks gets nothing: it used to get the old look under the new time, and kept it.
  A change made here is always stamped past the look it replaces, so a device with a fast clock cannot turn it down.
- **Searches** keep when each was made, the last 50 removals and the last clear, in the row they had
  (`native_recent_searches`; a plain list from before gets its times once). Per search the latest time wins; a merge that
  changes nothing sends nothing. Twelve are kept here, 50 on the phone, 10 in 1.6: that settles too. They come over from
  1.6 with their removals (D120 left them there), or a phone that was away would bring back a list cleared before the move.
**Why:** 1.6.0 announced it, and someone moving to 2.0 lost it.
**Binds:** the field names are a contract with installed phones and 1.6 desktops: add a field, never change one. A new part
of the look that a phone has too goes in `linked::wire` and `linked::taken` together. Something that shows the look's
values and keeps a copy (a slider) follows `linked::Arrived`. The recent searches are read through `recent::model` and
changed through `recent::change`, never by the row.

### D159. Limusic's lyrics are rated and reported in the source picker; a lyric file is a source of its own (2026-12-26)
**Decision:**
- **Rating is a row of the source picker** (`lyrics/footer/rate.rs`), under Timing: a pill with a thumb up, a thumb
  down and a flag, each count beside its thumb. It shows only when the lyrics on screen are the revision Limusic has
  live: a vote on a newer one would land on words the listener has not seen. Unison's row still leads to its own site,
  which takes the votes, and the other providers take none.
- **Nobody signs in for it.** The engine makes an anonymous account with the first vote or report.
- **A vote shows at once** and goes back when the service refuses it. A click while one is on its way is sent after it.
  Votes belong to a revision: another song, source or revision on screen asks again and drops the late answer.
- **The author sees the counts** with nothing to press: the service takes no vote or report on one's own lyric.
- **A report asks for one of four reasons and an optional note**, in the picker, which hides its lower rows meanwhile so
  the form fits a short window. After it the row says a reviewer will look at it and the flag is gone, for that
  revision, until the app is restarted.
- **In a short window the rows under the sources scroll with them** (`SHORT_PX`), or at the smallest one they left no
  provider in sight. A new row of the picker goes in that group, never pinned.
- **"From a file" is a row of the picker** (`lyrics/footer/file.rs`), under Automatic: an LRC, enhanced LRC or TTML from
  this computer, also by dropping it on the lyrics. It is kept for the song like a source picked by hand (provider
  `file`, pinned), named in the footer by the file's name, and Automatic takes it away. The file's `[offset:]` becomes the
  Timing nudge. A file that is too large, not UTF-8 or has no timing says which, and the lyrics stay as they were.
- **Only the listener's own lyrics are saved** as an LRC: their work on Limusic, or a file they loaded. This is the
  maintainer's rule from the Tauri app (#772): the app hands out no provider's lyrics and no other contributor's. The button
  is an icon in the footer that is there only then. The file has word times where the lyrics do, and the nudge is in
  the times, since most players skip the `[offset:]` tag.

**Why:** the Tauri app asked the service twice for the same thing (the picker and the save button), dropped a second
click on a thumb, hid the counts from the author, offered to report again as soon as the picker was opened anew, saved a
nudged lyric with its old times, and could load a file only into the editor.
**Layouts:** the player view, the side panel and theater mode draw the same footer, so all three have both. The mini player
has no footer: its column is for reading along, and it is too narrow for the picker.
**Binds:** a view that takes dropped files of its own passes every other file to `files_dropped` (`ui/mod.rs`). Saving
lyrics that are not the listener's own is the maintainer's call, not a missing feature.

### D160. Search picks songs and videos together, with the playlist's select mode (2026-12-26)
Builds on D137 and D155.
**Decision:** the Search page has the select mode albums and playlists have, the same toggle, boxes, bar and keys.
- **What can be ticked:** what plays as one song, which is the songs' rows and the videos' cards, on All and on their own
  tabs. Not the top result (a card with its own Play, radio and ⋯; when it is a song, the Songs tab lists it), nor albums,
  artists and playlists, which open. One selection holds songs and videos, and the bar's actions fit both: Play next, Add to
  queue, Add to playlist, Play only these on repeat. No like in it, as in a playlist: YouTube takes likes one at a time
  (D137).
- **Select all is what is loaded**, and says how many. A search has no end, so it never asks for the next page. On All it is
  the songs listed there, never videos further down the page.
- **It ends with its results:** a new search, another tab, another page. More results at the end, and songs from AI
  artists shown or folded away, move the ticks with their songs. A narrower window that draws fewer songs on All keeps
  the others ticked, and the bar says how many are hidden.
- **The toggle sits beside the category chips**, pinned with them, and is off, not gone, on a tab with nothing to pick.
- **In playlists too:** Ctrl (⌘) or Shift on a song starts select mode with it, Escape leaves it before it does anything
  else on the page, and Play next and Add to queue in a ticked row's menu take every ticked song (the queue's rows too), as Save did. Rating,
  sharing, blocking and Remove in that menu stay the row's own.
**Why:** the Tauri app kept two selections here, one bar over the other, because its Select all would have ticked videos
nobody looked at; stopping Select all at the songs does the same with one. Its ticks also could not be started without
the toggle, which is a trip away from the row on a long list.
**Dropped:** ticks kept across tabs or searches: a selection nobody can see gets queued by surprise.
**Binds:** a page with songs to pick is `select::Picking`, never a bar or an Escape of its own. A bulk action is added to
the trait, so every such page gets it, and never one that sends a request a song.

### D163. An import from another scrobbler means the same here, or stays behind with its reason (2026-12-26)
**Decision:** Settings › Scrobbling imports Pano Scrobbler's export (today's and the older `edits` / `regex_edits` one) and
Web Scrobbler's three (edited tracks, regex edits, blocked tags). `crates/core/src/scrobble_import.rs` reads them, from the
two projects' source as the format; the window only shows what it says.
- **Nothing is bent.** Patterns go through `translate`, from Java's or JavaScript's syntax to Rust's: what compiles in both but
  means something else (`a++`, `\w` in JavaScript, a `[` in a class, `\<`) is rewritten or refused. What this app has no word
  for (a rule on several fields, for other apps only, one that blocks or stops the rules after it, the album artist, emptying an
  album) is left out and listed with its name under the reason.
- **Asked first.** The dialog's counts come from the merge that will write (`Import::merge`), run on a copy. What came from the
  file goes after the listener's own; where both have an edit for one song, theirs stays unless they turn the switch on.
- **Limits:** 8 MB, 300 rules (Pano's own), 10,000 edits, 1,000 characters an entry, 1 MB a compiled pattern. The regex crate
  matches in linear time, so no pattern can hang; the last limit is for the time one takes to build.
- **Dropped on the window**, a `.json` is read before the Spotify import sees it: nothing but its contents tells the two apart.
  Any drop right after a key press was lost (GPUI, keyboard modality); the vendored `gpui-fast` has a line for it, marked LIMUSIC.
**Known difference:** an edit is final here, so rules do not run on an edited song, as Pano's do. An extraction that names no
album keeps YouTube's, where Pano drops the player's.
**Why:** a rule that quietly does something else writes wrong names into a public profile, which Last.fm has no way to undo. The
Tauri app's import wrote at once and gave one count for all it had left out.
**Binds:** a new kind of entry is imported when it does here what it did there, and otherwise gets a `Why` and its words. A new
field in the scrobbling config is changed through `Settings::scrob_set`: the preview is worked out again only when it counts a
change.

### D164. One song whose audio server is silent is skipped, a second in a row stops the queue (2026-12-26, maintainer's call)
**Decision:** a song that got stream URLs and no answer from any of the hosts behind them is skipped like an unavailable
one. When the next song meets the same silence, the queue stays where it is and says that YouTube's audio servers did not
answer. Pressing play then tries that song again and does not skip, until some stream host answers or half an hour has
passed.
**Why:** one song can sit on a dead server while the rest play, and holding the queue on it stops the music for nothing. A
firewall or a VPN that blocks every server looks the same on the first song, and skipping on silence alone walked the
whole queue and emptied it (#561).
**Binds:** `Orchestrator::resolve` tells the two apart (`StreamSilent`, `StreamsUnreachable`), so a caller only asks
`affects_every_track()`. Dropping a row ahead of time also needs an answer for the song after it
(`streams_answer_after`). A local file, a cached URL or a playlist (its host is not the segments') is no answer.

### D165. Turning shuffle on partway shuffles the whole playlist (2026-12-26, maintainer's call)
**Decision:** shuffle turned on while a playlist plays also takes in its songs before the playing one, unless this queue has
played them. A playlist started at song 55 and then shuffled covers songs 1 to 54 too. What was played stays in front
as history, and so do a song added by hand and autoplay's. Turning shuffle off puts the playlist back in its order.
**Why:** starting a playlist with shuffle already on covered all of it, and turning it on a moment later only what was left
below the clicked song, so the same two clicks in another order gave another result (asked for twice on Discord).
**Known limits:** what was played is remembered for as long as the queue and the app live, not across a restart: after one,
every song before the playing one counts as unplayed. A radio is left alone, nothing in it was skipped by accident.
**Binds:** `QueueState::seek_to` is the one place the pointer moves within a queue, and notes the row it leaves; a new way to
move it goes through there.

### D166. The system's media controls count the song on by themselves, and carry shuffle and repeat (2026-12-27, maintainer's call on the vendored crate)
Refines D144.
**Decision:** our copy of souvlaki answers a D-Bus question for the position with where the song is at that moment, counted
from the last update, and says so (`Seeked`) when it jumps. The engine sends a position only when that count would be wrong: play,
pause, a seek, a stall, a new song (`MediaPush::due`). The same copy carries shuffle and repeat both ways, on Linux and
Windows (#871).
**Why:** as published it answered with the last update and never announced a seek. GNOME's seek bar stood still for 2 to 3 seconds
at a time, and for as long as a linked phone played, which sends an update only when something changes (#1002). Every update wakes each
media widget on the desktop, so sending more of them was the wrong way out: playing now sends none.
**Known limits:** Windows and macOS still hear the position every 3 seconds, nobody has checked what their controls count to
alone. macOS shows no shuffle or repeat. The system has one shuffle: on keeps dynamic shuffle as it is, off ends both.
**Binds:** both workspaces patch souvlaki to `native/vendor/souvlaki` (root `Cargo.toml` too, or the engine's own tests do not
build). A new thing the controls should show goes to them only when it changes.

### D167. An empty Home or a refused song asks once whether YouTube Music is offered here (2026-12-27)
**Decision:** when Home comes back with nothing, or no client will play a song, the engine opens YouTube Music's front page, at most once
a minute. Visitors from a country without it, or behind a VPN that ends in one, are sent to `/coming-soon`, and only then
does the app say that the country or a VPN is the likely reason. No connection, a bot check and a sign-in keep their own words.
**Why:** a listener's Home stayed empty with no reason given, and the reason was where their VPN came out. The replies themselves do
not say: a refused song reads "Video unavailable", the same as a deleted one (#564).
**Binds:** `InnerTube::music_offered`. The words say "most likely": the redirect is a fact, why it happened is not. Songs are
still skipped one by one there, since the clients that are not YouTube Music's own play most of them.

### D168. A song prepared for karaoke keeps its vocals, and the player mixes them in (2026-12-27)
**Decision:** what karaoke prepares is four channels: the music's left and right, then the vocals', which add up to the original. One
entry of mpv's filter chain (`crates/player/src/vocals.rs`) mixes them to stereo with the vocals at the level the panel's slider sets, 0 to
100%, kept across launches. The slider moves the running filter, so nothing reloads and no song is prepared again.
**Why:** a level could also be reached by playing the original beside the instrumental, but two files on two clocks drift, and mpv's own
way to mix two files (`lavfi-complex`) starts the song over at each change. One file has one clock.
**Cost:** a prepared song takes twice the disk, and the first copy of each one made before this is not used again: it goes when the cache
makes room.
**Known limit:** a listener's own 5.1 file played while karaoke is on has its back channels at the vocals' level.
**Binds:** nothing may hand mpv a prepared song before `Player::set_vocals`: without the filter its vocals play in full. The filter's text
never holds the level (D150's rule). It comes before the track's gain, whose limiter has to see the peaks of music and vocals together.

### D169. The engine writes English, and the sentence itself is its key (2026-12-27)
**Decision:** a message from the engine or the Listen Together server stays the English sentence it is. The window looks it up in
en.json's `engine` section (`i18n::engine`), where the same sentence stands with `{name}` for what changes, and shows the listener's
language. A sentence that is not there is shown in English, as before. `toast::words` and `toast::notice` do it, so every toast and
error page has it.
**Why:** the engine hands its messages on as plain text (`Err(String)`, an event's `message`) in some 70 places, and the server sends
sentences, so a key beside each would have meant another type through all of them and a change of the server's contract.
**Binds:** a new sentence the listener can see goes into `engine` too. A test fails when one of the two is changed and the other is not.
Text shown outside a toast or an error page goes through `toast::words`.

### D170. A list YouTube made plays the song, not the music video it holds (2026-12-27)
**Decision:** in a queue started from a mix or a playlist YouTube made (`RD…`), a row that holds a music video becomes the song it
is of just before it is played or lined up. The song is found by a search and taken only on a sure match; the video stays as
the row's other version. Nothing changes with "Play the video first" on, for a row the listener added, or in a playlist a person made: a
video there was put there.
**Why:** those lists hold the video wherever a song has one (46 of 52 rows in the list looked at), so they played intros, sketches and
other cuts. YouTube's own pairing of the two reaches only some accounts, so it cannot be asked.
**Cost:** one search per song, kept in `import_matches` under `video:<id>`, so a list played again asks nothing. The song on its way waits up
to 2 seconds for it, then the video plays.
**Binds:** never look a whole list up at once: 100 searches in a row are what gets an address flagged. The playing row of a page is found
with `DetailPage::is_now`, which knows both versions.

### D171. A song is heard once half of it played in one go (2026-12-27)
**Decision:** "Shuffle songs you haven't heard" on an artist's page leaves out a song when this device's listening history holds one play of at
least half of it. The same title by the same artist is the same song, and so is its music video. A play of unknown length counts.
**Why:** a play is stored after 30 seconds, so a song skipped at 40 would never come up again if every play counted; and a single and its
album hold one song under two ids.
**Known limits:** plays from before Limusic, on Last.fm for example, are not known. A live version or a remix is a song of its own.
**Binds:** ask `stats::unheard` wherever a screen speaks of songs not heard yet.

### D175. The in-app shortcuts can be changed, in the list that shows them (#876, 2026-12-27)
**Decision:** a click on a shortcut's keys in the Ctrl+H list records new ones. The app's own keys stay a table in `ui/keys.rs`;
what the listener changed is kept beside it (`native_app_keys`, action to key, empty for none), so a default we change later
reaches everyone who left it alone. A key moved to one action leaves the one that had it, and that one says so. Escape and
Enter cannot be given away: they close and confirm. A key in use as a global hotkey is refused, by name.
**Why:** asked for by listeners whose hands know another player's keys (arrows to change songs, not to seek). One list that shows
and changes them is easier to find than a second page in Settings, which only links to it.
**Binds:** a new shortcut is an `Entry` in the tables, with a stable id. What a tooltip or a chip shows comes from
`keys::current` / `keys::caps`, never a literal: the literal is wrong for whoever changed it.

### D176. The wallpaper palette reads the classic app's file, and is followed by looking at it (#631, 2026-12-27)
**Decision:** with the switch on, `limusic/matugen.css` in the config folder draws the whole app over the theme preset, the accent
and the cover's colours, light or dark by its own background. The file is the one the classic app read, CSS variables
and all, so nobody's Matugen, wallust or pywal template changes. The app looks at the file's time every 2 seconds, only
while the switch is on.
**Why:** a folder watch sees nothing when the file is a link into another tool's cache, which is how pywal is set up, and costs a
dependency. One `stat` every 2 seconds is not measurable.
**Known limit:** hex, `rgb()`, `oklch()`, `color-mix()` and `var()` are read, no other CSS. A colour missing from the file keeps the preset's.
**Binds:** `theme::apply` is the one place that decides which palette draws; anything that paints from the preset directly would
miss it. The guide is `docs/MATUGEN.md`.

### D177. Chapters come from the uploader's description, one request per long track (#852, 2026-12-27, maintainer's call)
**Decision:** a track of 10 minutes or more asks YouTube for its description once per run and reads the first timestamp list in it, by
YouTube's own rule: it starts at 0:00, only goes up, and has three lines or more. Never a comment's. A bar too short for its
chapters (under 12 px each on average) is drawn whole; their titles still show under the pointer.
**Why:** no reply the player already gets carries the description. A song has no chapters, so asking for every track would double
the requests for nothing. A list in a comment costs more requests and can be wrong or a joke.
**Binds:** every seek bar draws its gaps and titles through `ui/chapters.rs` (`chapters::seek`, `titled`): a new seek bar does too.

### D178. Ctrl+K answers from this computer first (#834, 2026-12-27)
**Decision:** what the listener has (playlists, albums, artists, followed channels, songs heard, local files) shows above YouTube's
answers at once, matched as the library page's own search does. A song lists there only when it is on record here.
**Why:** it is what most searches are for, and it needs no request and no network.
**Known limit:** a liked song never played on this computer is found by YouTube's half only. The likes are pages on YouTube's side.
**Binds:** the search page's typeahead is unchanged: it stands for a search of YouTube Music.

### D179. A Google Takeout becomes plays with an origin of their own (#867, 2026-12-27)
**Decision:** the YouTube Music entries of a Takeout's watch history become `listens` rows with the origin `takeout`. They count in
the stats, the Recap and On Repeat, are never sent to a linked device, and can be taken out again by themselves. JSON
only; the web page Google makes by default is refused with the words that fix it.
**Why:** the export says when, not how long. The time is the gap to the next thing watched, at most the song's length (3:30 when no
play of it is on record), and a gap too short to have counted here is left out as a skip. Limusic reports its own plays to YouTube, so
a play within 5 minutes of one already counted is the same one. The page is not read because it writes its dates in the
account's language.
**Binds:** `Db::save_received_listens` is the one way in for plays from elsewhere, in batches, so the window never waits on
the database. The words around a title ("Watched ...") are read off the file, never listed per language.

### D185. Lyrics are translated by Google or by the listener's own AI, off until switched on (2026-12-27, maintainer's pick, #849, #1031)
**Decision:** when the source brings no translation in the listener's language, the engine gets one
(`limusic_core::lyrics::translate`).
- **Two translators, one switch.** Google's free endpoint, which needs no account, or any service that speaks OpenAI's chat
  API with the listener's own address, model and key: OpenAI, Gemini, OpenRouter, a model on their own computer.
- **Off until switched on**, because the lines leave the computer. The Translation pill in the footer then opens a card that says
  what goes to whom, with the button that turns it on. Once on, the pill only shows and hides translations; hidden, nothing
  is sent.
- **One request a song, for a song whose lyrics are on screen**: a view asks (`NowLyrics::untranslated`), after 800 ms, so a song
  skipped past is never sent. Plain English is not sent for a reader of English.
- **Google is asked under three client names, in turn** (2026-12-30): `gtx`, the Chrome dictionary's `dict-chrome-ex` and
  `at`, starting from the one that answered last. Google limits each on its own and answers one with "too many" for minutes
  at a time, however little the app sent, so a refusal moves on to the next at once. Only when all three refuse do songs
  wait 15 minutes; Try again does not. A translation service of the project's own, with one cache for everyone, is the
  next step if listeners still see the limit.
- **Kept by its words, not by its song**: the key is a hash of the lines, the language and the translator, so another source or
  another upload with the same lyrics costs nothing, and corrected lyrics are translated again.
- **A source's own translation wins when it is in the language** (Netease, simplified Chinese only), else ours replaces it.
- **The lyrics never wait for it.** They show at once, the translation fades in under them, and a failure is one line over their
  foot that moves nothing.
- **The key and everything about where it goes stay on this computer** (`NATIVE_INTERNAL_KEYS`): a backup that could change the
  address would have the key sent somewhere else. Each service keeps its own key and model, so trying another loses nothing,
  and turning "Other" to another server drops its key.
- **It lights up with the singing** in songs timed by the word, a switch of its own, on by default. Nobody timed it, and which
  word means which is not known: a word as far into the line by length as one the singer is on lights with that one, so it
  waits and runs where the singer does (`spread`, which untimed readings use too). Only the light moves: a held note's letters
  cresting and glowing at 14 px read as a flicker, and nobody sings the letters of a translation.
- **One tile a service, with its maker's own logo**: a logo is a name here, not one of the app's icons, so it is the one place
  that takes no HugeIcon and, for Google Translate and Gemini, no theme colour. Google Translate is named in full, under its own
  logo: "Google" with the G reads as the Google account the listener signs in with. A service's models are read from the service, never listed in the
  app: they change every few months.

**Why:** #849 asked for the listener's own AI key, which few people have; Google answers for everyone, and the key is there for
better words and for the day Google closes that door, which it may without notice: the endpoint is not a public API. A model
shipped with the app (Firefox's) was turned down: 15 to 85 MB for each language and an engine to build on three systems.
**Layouts:** the side panel, the now playing view and theater mode draw the same view and footer, so all three have it. The mini
player draws the translations without the footer (D186).
**Binds:** a new view of the lyrics draws `LyricLine::translation` and never asks for one itself. A new setting that says where
lyrics are sent goes in `NATIVE_INTERNAL_KEYS`.

### D186. One lyrics view for every place, and a new highlight turns into place (2026-12-27)
**Decision:** the mini player's column is `LyricsView` too, instead of a smaller copy that lit whole lines. A view is made for
one of three places (`Place`): the player's (`new`: the tab, the side panel, theater), a page's preview (`preview`: the lyric
editor, the review page) and the mini player (`mini`). A place only says what comes around the lines and how big they start:
the footer with its source picker and display popover, a menu, a scrollbar, padding. How a line lights, moves, glows, reads and
translates is the same code for all, and the listener's text size scales each from its own start (20 px in a panel, 30 px
enlarged, 14 px in the mini player).
- **The mini player has no footer and no menu:** its window has no kit root to open either in, and the card is 180 px tall. What
  the footer switches in the app holds there. A failed translation says so in the app only.
- **A pick that changes how words light up** (Highlight, guessed word timing) turns one look into the other over `normal`, on the
  lines being sung (`Looks`, `sweep::blend`). It mixes the two looks' colours inside one drawing. Two drawings over each other
  were tried first: letters both light alike came out bolder at every soft edge, a flash at the moment of the click.

**Why:** the column had its own copy of the line search, the scrolling and the glide, and was missing word timing, readings,
translations and the text size, each of which would have been written a second time.
**Layouts:** the side panel, the now playing view, theater, the line under the cover, the mini player, the lyric editor's preview
and the review page's player.
**Binds:** a new thing the lyrics can show goes in `LyricsView` and reaches every place at once; ask `Place` only for what is
around the lines. A new way for words to light up gets a `sweep::Show` for each moment, so `blend` can mix it.

### D187. Lateness is the song's own, plus this computer's (2026-12-27)
**Decision:** lyrics show later or earlier by two amounts added up: the nudge saved with a song's lyrics, which is about those
lyrics, and one for every song, which is about how far the headphones or speakers lag (#974). `late` in `ui/lyrics.rs` is the
sum and the only place a view asks. The one for every song grows with the playback speed, since a lag is real time.
- **It stays on this computer** (`NATIVE_INTERNAL_KEYS`): another one has other speakers. Resetting the look leaves it.
- **A click on a line plays from where the line is sung**, so only the song's own nudge counts there. A saved lyric file, the
  lyric editor's taps (which have their own tap offset) and karaoke's mix know nothing of it either.
- **One control for both** (`lyrics/timing.rs`): a tenth of a second a step, and the value is a field for anything finer.
**Layouts:** every one that shows lyrics; set from the footer's display popover and Settings, Playback.
**Binds:** anything new that follows the singing takes its time from `late`, never from `offset_ms` alone, and keeps it in what it
compares before a redraw: it moves when only the speed does.

### D188. The first of two versions to go live wins, and the other's author is told (2026-12-27)
**Decision:** when two people send the same new song, approving one still closes the other, with no penalty. What changed is that
nobody finds out by accident: the reviewer sees "2 versions waiting" on both rows and a line above the lyrics before deciding,
and the author whose version was closed is told in the editor, with their own version one click away, to send as an edit of the
live one. The service names it (`my_stale` in a song's state, `stale` in the account's list, `versions` in the queue).
- **Every field may be missing:** an older service sends none of them, and the app then counts what it has in the queue and says
  nothing it does not know.
- **Nothing merges two versions by itself:** whose timing is right is a reviewer's call, and an edit is how to improve a live one.
**Binds:** a closed revision is "turned down" only when a reviewer turned it down. Ask `stale` first, in any new list of them.

### D195. Betas have a list of their own, for who switched them on (2026-12-27, maintainer)
Refines D86 and D142, whose one channel gave every copy every version.
**Decision:** a beta goes to `beta.json` on the `native` prerelease, a stable release to `latest.json` as before. Settings, About has
Beta versions, off by default: a copy with it on reads both files and takes the newer version, so the stable release a beta led to
replaces it by itself. Turned off, it keeps the version it has until a stable one passes it. A list of betas that can't be read never
holds a stable release back.
**Why:** since 2.0.0 this is everyone's app, so a beta on the one list would have reached every user with no way back. 2.0.0 knows
`latest.json` alone, which is why that file is the one that stays free of betas. The switch keeps the Tauri app's key (`update_channel`), so
whoever wanted betas there gets them here.
**Binds:** `scripts/channel.sh` picks the file from the version. Nothing else writes either.

### D196. A touchpad's page runs on after a flick on Linux, with GTK's numbers (2026-12-27, a tester's report)
**Decision:** Windows and macOS keep sending scroll steps after two fingers leave the touchpad; Linux only says that they left. The Wayland
client passes that on as a scroll of nothing (`Ended`; `Started` for fingers put down and resting), X11 already sends a zero scroll for it,
and `motion::smooth_wheel` makes the steps: the speed of the last 150 ms, slowing with GTK's friction of 4. Any scroll, press, key, resting
fingers or pointer move past 10 px stops it, and a left press that stops a page still moving is spent on that. None of it under reduced motion.
**Why there:** it is the wheel's own glide with a longer time constant (a page slowing by friction covers its speed over the friction), so it
needs no second clock and every scroller takes it unchanged.
**Speed:** Wayland's touchpad distance stays at GPUI's three times. GTK itself uses 2.5 and WebKitGTK, the Tauri app's, about 4.
**Binds:** the steps carry `ScrollSource::Touch`, so whatever uses the wheel for something other than scrolling (the volume, the
equalizer's band width) must ignore that source, or a flick runs the volume up.
**Left out:** flicks one after another do not add up as they do in GTK.

### D197. The main window opens where it was, from one saved place (2026-12-27, #1055)
**Decision:** `ui/place.rs` keeps the main window's size, spot, screen and whether it was maximized in the `native_window` setting: half
a second after it last moved, when it closes into the tray or gives way to the mini player, and on quit. Every way the window opens reads
that one row (`place::opening`), so nothing passes bounds around.
**The screen goes with the spot:** macOS counts a window's spot from its own screen's corner and Windows needs to be told the screen, or the
window falls back to the main one. Without it a window on a second screen also came back from the tray on the first.
**When it can't:** a window whose middle is on no screen any more opens centered on the main one (#459); one too big for its screen is shrunk to it
(#984). One whose own screen moved opens in the middle of that screen. A fullscreen window comes back as it was before. Wayland tells no window its
spot, so there it is the size and the maximized state.
**Without the shadow (Wayland):** the size kept is the window's own (`inner_window_bounds`), and the vendored Linux backend puts the shadow the app
draws on top of the size a window opens at (`LIMUSIC` in `wayland/window.rs`). With the shadow counted, the window grew by 40 px a launch on one
desktop or shrank by it on the other.
**X11 has to be told:** a window manager puts a window where it likes unless the spot is marked as chosen. The vendored Linux backend marks it for a
window opened with a `display_id`, so pass one only for a spot the user picked (the mini player does too). A maximized window is asked for again
once it is up: X11 passes over the first one. The spot is asked of the server when it reports a change itself: that one counts from the frame's corner.
**Machine-local:** a backup leaves it out (`NATIVE_INTERNAL_KEYS`). The Tauri app's `.window-state.json` is not read: its numbers are in other units, and it
is one drag to set again.

### D198. What moves by itself steps once a frame, never on a short timer (2026-12-27, #1057)
**Decision:** the wheel's glide, a touchpad's flick on Linux, middle-click autoscroll, a dragged row pulling the list at its edge and the
sleep timer's slider all step in `motion::each_frame`: a callback at the start of every frame of their window, before it draws, with the
seconds since the last one.
**Why:** they ran on timers of 8 and 16 ms. Windows rounds a timer up to its own tick of 15.6 ms, so there the wheel moved the page 64
times a second on any screen, and at 120 Hz every other frame showed nothing new (a user measured it: 16 ms between moves, 8.3 ms with
steps on the frame). Elsewhere an 8 ms clock beside a 60, 144 or 165 Hz screen gives one frame two steps and the next one none.
**At a list's end** nothing is drawn, and a glide still has to run out. `on_next_frame` asks the system for a frame by itself, drawn or
not, so the timer that was there for this is not needed.
**A window that closes** takes its callbacks along: state kept outside it (the wheel's `GLIDE`) starts over when another window's comes, under a new number, so a callback still waiting in the first window stops instead of stepping twice.
**Still on timers:** what is slower than a frame on purpose (the seek fill, Home's light, the wave, the marquee: D58, D102).

### D199. What moves while a song plays shares the seek bar's frames (2026-12-27, #1056)
**Decision:** the seek bar's clock is the only one that asks for frames while a song plays and nothing is touched. At each step it emits
`model::Beat`; Home's light moves on that, and mpv's position tick takes a step's place where it used to add a frame. Material You's wave
does the same with its own 24 a second. Distances that decide when the next frame is due (the seek fill, the scrolling title) count in the
layout's pixels, not the screen's. The window's background is painted once: the shell paints its own only where it differs from the kit's root.
**Why:** every frame repaints the whole window on the GPU. Three clocks that knew nothing of each other (the fill 10 a second, the light 10, the
ticks 4) drew at different moments. A user's Intel HD 620 at 2x sat at 65% busy, one frame taking it about 26 ms. At 2x a quarter of a *screen*
pixel also came twice as soon, for frames four times the size. Measured offline on the window's own commits, playing on Home, nothing touched:

| Frames a second | 2.0.1 | Now |
|---|---|---|
| Default theme, 1x and 2x | 23.0 | 11.1 |
| Material You, 2x | 36.9 | 24.6 |
| Player view, 2x, a long title scrolling in the bar | 39.8 | 26.3 |
| Nothing playing | 0 | 0 |

One of those frames took the GPU 3.8 ms at 2800x1920 and takes 3.0 with the second background gone, which was 1.0 of the 3.6 windows' worth of
pixels it painted.
**Refines** D72 (the fill's step), D58 (the light's own tick) and D102 (a marquee steps by a layout pixel).
**Binds:** something new that moves slowly while music plays subscribes to `Beat` and starts no timer of its own. A page or panel that covers the
window paints no background the root has already painted.
**Left:** a frame still repaints everything. Redrawing only what changed would take a change to the renderer.

### D200. The sidebar keeps an order of the listener's own, one per list (2026-12-27, D#1059, D#1003)
**Decision:** a playlist, a folder, a card in a folder or a pin is dragged between two rows and stays there. It is a sort like the
others, My order, and the first drag switches to it by itself, starting from what was on screen. Picking another sort keeps the order for
later. Each list has its own (`native_sidebar_own`: the playlists, the pins, each folder's cards, the folders in each folder), so
moving one thing never disturbs another list. What is new since leads its list.
- **A folder's row takes two things:** its middle files the card in it, its top and bottom quarter put a folder beside it. An open folder
  only has its top end, since what is under it is its own first row.
- **Move up and Move down** are in the menus while My order is on (always for a pin): there is no dragging by pen or finger, nor by keyboard.
- **Left out:** the albums and artists, which are what YouTube says is in the library, and the Library page, whose grid is sorted by kind.
**Binds:** a new list in the sidebar that can be ordered takes a key in `own.rs` and goes through `arrange`, `spot` and `put`.

### D201. The player bar docks, if the listener wants it (2026-12-27, D#1046)
Beside D72 and D80, which stay the default.
**Decision:** Docked player bar in Settings, Appearance: the bar is the window's last row, edge to edge, with a rule over it in place of the
round corners and the shadow, and the page, the sidebar and the panels end above it. It is the same view with the same controls: only where it
sits and its outline change. Asked for since the move from the Tauri app by people who want nothing over the page.
- **One flag, read where the layout is** (`bar::docked`, like the folded sidebar's): `bar_h()` is the room under a page's last row, `foot(cx)`
  what floats on a page rises by, `under_card` what a column keeps free. Docked they are a little air, 0 and 0. `window_foot(cx)` is for what
  is placed against the window (toasts, the update banner), where the docked bar still counts, and `bar::docked_h()` for a height worked out from
  the window's.
- **Theater and the mini player** have rows of their own and are the same either way.
**Binds:** nothing measures the bar by hand. A page takes `bar_h()`, never a number.

### D202. A private session is one switch over everything that remembers a song (2026-12-27, D#1052)
**Decision:** while it is on, what plays is kept nowhere and told to no one: YouTube's history and its watch time, the listens on this computer
(Stats, On Repeat, what linked devices share), Recently played, recent searches, Last.fm, ListenBrainz and Discord. One switch rather than
one per service, in the account menu and Settings, General. It stays on until it is turned off, across restarts, so an icon in the top bar says
so the whole time, outside what Customize layout can remove, and turns it off.
- **The song playing as it starts or ends stays out whole.** Part of it was private, and half a play is still a play.
- **Not in a backup** (`private_session` is in neither list): a restore could turn it on unseen.
- **Listen Together is not part of it:** a room is joined to be heard.
**Binds:** anything new that writes down or sends what plays asks `Db::private_session` first.

### D206. What a page holds stops where the side panels start (2026-12-29, #1071)
Refines the panels floating over the page, which stays: they still cover the page's background, and nothing under them moves when one opens
except what would end up out of reach.
**Decision:** the shell keeps the page's content, and what floats at its edges (the way up, the select bar, the now playing pill, the search
suggestions), clear of the open panels. Before, a page had to leave that room itself, and most forgot: search filters, a playlist's sort and
row buttons and the Library's own buttons all sat under the lyrics.
- **`detail::page_width` is the room a page has**, `detail::window_width` that plus the sidebar, for a layout step that is named after a
  window's width. Never under 440 px: with less left (both panels open in a window under about 1320 px) they cover the rest of the page. Under
  1024 px they float over it as before, and a click beside them closes them.
- **Home's light and a cover's wash** are backgrounds, and the first goes on under the panels.
- **A shadow is ordered by its box, not its blur,** in the pinned GPUI. With no page fill under the panels any more, the page painted over the
  shadow beside them, so an empty layer as wide as the blur comes first.
**Binds:** a page never adds or subtracts a panel's width. It fills what it is given and takes its steps from those two.

### D207. What everyone sings is in the middle, and a group is told by its type (2026-12-29, a listener's idea)
**Decision:** in a lyric that says who sings, singers take turns on the two sides as before, and a line everyone sings (`v1000`,
"Everyone" in the lyric editor) is centred, with its name, background vocals, reading and translation. One singer and a chorus
is enough for it; a song everyone sings from start to end stays on the near side.
- **Unison, Boidu, LyricsPlus and lyric files say who sings too**, so their duets are laid out like Limusic's own. Their group is
  as often `v3` as `v1000`: `lyrics::Agents` goes by the type the source declares and gives the lines our ids.
- **Enlarged, a duet gets a wider column than a solo song** (40 em against 768 px), and each line a box of its own up to 28 em at its
  side: in 768 px the three places overlap and the lines read as a zigzag.
- **No kinds of singer beyond that** (character, organization, other): they say nothing a listener would see.
**Layouts:** all that `LyricsView` draws (D186): the side panel, the now playing view, theater, the mini player, the editor's preview,
the review page. The line under the cover shows one line at a time and stays beside its cover.
**Binds:** a new lyrics source that names singers fills `LyricLine::agent` through `Agents`. Where a line sits is `voices::Side`.

### D211. The task that renews the sign-in never waits for a renewal (2026-12-30)
A keep-alive turned down after a night of sleep waited 90 s for a renewal that only its own task could do, and a page opened meanwhile
said the session had expired.
**Decision:** `renew_session` (`crates/core/src/boot.rs`) only renews and saves rotated cookies. The keep-alive is a task of its own and is
renewed like any other request. `docs/SIGN-IN-SESSIONS.md` has the order of events after waking up.
- **Half-hourly is a `sleep`, not an `interval`:** Windows' clock counts the time asleep, and an interval sends everything it missed at once.
**Binds:** a request made in that loop goes through `innertube::without_healing`. Anything on a timer that asks a server sleeps between
requests.

### D208. A track's loudness is the absolute one, never YouTube's `loudnessDb` (2026-12-30)
**Decision:** "Same volume for every song" reads the loudness in LUFS (`trackAbsoluteLoudnessLkfs` of the format that plays, else
`perceptualLoudnessDb`), and `PlaybackData::loudness_db` is that over -7 LUFS, whichever client answered. The target stays -7 LUFS, YouTube
Music's own, and the lift at most 3 dB with the limiter behind it.
- **Why:** `loudnessDb` counts from a reference that belongs to the client. In August it was read off VISIONOS, ANDROID_VR and IOS replies as
  -14 LUFS, which is right for those. WEB_REMIX, which serves nearly every song, counts from -7: a saved reply of it says
  `loudnessDb -6.58, trackAbsoluteLoudnessLkfs -13.58, loudnessTargetLkfs -7`. So every song was taken for 7 dB quieter than it is: in a sample
  of 64 all got the full 3 dB lift and the limiter, the loud ones too, and none was levelled.
- **Now:** a song at -2 LUFS goes down 5 dB (was up 2), one at -7 is left alone (was up 3), one at -15 goes up 3 (as before).
- **rustypipe** hands on only the raw value. It asks as IOS or TV, so it still counts from -14.
**Binds:** nothing reads `loudnessDb` of a client without its reference. A change of target is a change of `loudness_gain` alone.

### D210. A list is one tab stop with a cursor in it, and a playlist's page is the first (2026-12-30)
The app could not be used without a mouse: rows and their menus took no focus. The Tauri app made every row a tab stop
(`tabindex="0"`), so what came after a list was as many presses away as it had songs.
**Decision:** a page's list has one focus handle, on an empty element beside it, and a cursor (`ui/rows.rs`) that names a row by its place and
what it holds. The rule for all of it (order, ring, keys, menus, where focus returns) is rule 24 in SCREENS.md.
- **No focus handle per row.** GPUI's `list` builds a focused row wherever it is scrolled to, and one that is not built loses the focus. A
  cursor costs neither, and goes with its song through a sort.
- **With nothing focused, Tab starts at the list,** ahead of the top bar's and the header's buttons: the songs are what the page is for, and
  they were about 20 presses away. Everywhere else Tab keeps the order things are drawn in.
- **Space, Left and Right stay the player's** inside a list. Up, Down, Page Up, Page Down, Home and End are the list's while it has the focus,
  bound in its key context, which is what makes the app's shortcuts leave them alone (D46). Without focus nothing changes.
- **An entry of a menu runs with the focus already handed back** (a patch in the kit's `popup_menu.rs`): a dialog remembers what to return to as
  it opens, and that was the closing menu.
- **Focus is never on nothing:** when what had it leaves the window, what held it takes it, else the shell. Before, the shell's own keys (Esc,
  Alt+Left) were dead until a click.
**Why one page:** the look of the ring and the feel are the maintainer's call, and the other lists follow it.
**Binds:** a list that takes the keyboard uses `rows::Cursor`, never a focus handle on a row or a key listener of its own.

### D209. Parts of a music video that are not music are skipped from SponsorBlock's marks, off by default (2026-12-30, maintainer's call)
**Decision:** a switch in Settings, Playback jumps over the talk, scenes and credits in a music video, where SponsorBlock's listeners marked
them. The earlier no to SponsorBlock stands for everything else it marks.
- **Music videos only:** the row's `is_video`, which `/player`'s `musicVideoType` settles before it plays, and not an episode, an upload, a
  file or a broadcast. Whether the picture shows does not matter: the talk is in the sound.
- **Only `music_offtopic`, only read.** No other category, no votes, no submissions, no counting of skips.
- **What is sent** is the first five characters of the SHA-256 of the video's id, the service's own private way, and the answer is searched
  here. One request per video and run, sent when the video is lined up or starts, three seconds at most, never waited for. In a private session
  none (D202).
- **Once per play.** Going into a part by hand plays it, Previous included: were the intro skipped again, a second Previous would never reach
  the track before. A new play, each round of repeat one too, skips again.
- **A part that runs to the end** stops half a second before it, so the track ends by itself: gapless, crossfade, repeat, the sleep timer and
  autoplay need to know nothing.
- **A fade into a video goes on over the skip** (`Player::seek_on`); a seek by hand still cuts it.
- **In a Listen Together room the host skips and the room follows**, as with any seek of the host's: the host is the room's clock, and one who
  skipped alone would leave it. A guest never does. Linked devices hear of it the same way.
- **Marks that do not fit are left alone:** made on a cut more than two seconds longer or shorter, or leaving under 30 seconds of music.
- **Jumped time is not heard:** a play counts after 30 seconds of the music, and a scrobble after half of the music, not half of the video.
**Licence:** the data is CC BY-NC-SA 4.0 and asks for credit, which the setting's text gives with name and address. Limusic is free; anything
sold with it would need the service's permission first.
**Binds:** what decides is `limusic_core::offtopic`, tested without a player; `AppState::skip_offtopic` only moves it. A seek by the listener
goes through `user_seek`, which is how it knows one.

### D213. A room shows who is in it and who added what, and a face is never uploaded (2026-12-30, maintainer's ask)
**Decision:** everyone in a Listen Together room has a face, drawn by `face::face`: a cover from their own music, or one of 23 bundled
pictures, or their first letter, the last two on one of eight colours. In the queue it sits on the cover of each song they added, with their
name before the artist.
- **No picture is uploaded.** A face is a few words in the room's messages (`listen_protocol::Face`): a colour's number, a bundled picture's
  name, or the address of a cover on Google's image hosts, the rule song covers already have. So the server stores nothing and there is nothing
  to moderate that a song could not already show. A name this build does not have draws as the letter.
- **The pictures are Fluent Emoji** (MIT): animals, and things of music. Characters out of anime, films or games belong to somebody, and an
  app people install cannot carry them.
- **Nobody has to pick:** without a choice the letter takes its colour from the name, so a room is not a column of grey circles. Picking is a
  page of the room's own dialog, from the face beside the name, before or during a room, and is worn at once.
- **The name is on the row, the face on the cover.** The queue's column has about 115 px for text: a pill after the title, as in the Tauri app,
  took the title's place. The songs of the list the host started with have nobody. Outside a room nothing of it shows.
- **A song keeps the face of who added it after they left**, for as long as the room lasts.
- **The list is who is here.** Leaving, closing the app included, takes a name out at once; a dropped connection reads "Reconnecting…" and is
  not counted, until the server gives the place up after two minutes and says so. Two of the same name are told apart by the server ("Ann 2"),
  since songs name who added them.
**Binds:** whatever shows a person of a room uses `face::face` and `together::adder`. A bundled picture is never renamed: other people's apps
know it by its name.

### D203. Friends: what it may know, and what it never does (2026-12-28)
**Decision:** a Friends profile of its own (a nickname, a face, a random id), on a server of its own (`crates/friends-server`), with nothing in it
from the Google account. The engine (`crates/core/src/friends.rs`) decides what leaves the computer; the window draws its `View`.
- **People come in through a link they were sent.** No search, no suggestions, no requests from strangers, no contacts.
- **What plays is passed on, never written down.** Sent after 3 seconds heard (20 at first: friends looked stuck on the last song), only while there is a friend to see it and sharing is on, and
  never in a private session (D202). Friends see the song or the last one, and never when somebody was last here. (Whether they are here
  now is D205, which took the place of "never online" on the same day.)
  It ends 10 seconds after a pause (60 at first: a paused song looked like one still playing). Of a profile on two devices friends see the
  song that started last, and the other device's again when that one ends (2027-01-01).
- **Only songs go between people.** No messages, no reactions and no counts: there is nothing to moderate but a name, a picture and the one
  line under a name, and a reported person loses all three until they change them.
- **A picture is made again here** from its pixels (256 px, JPEG, 48 KB at most), so a photo's place and camera never leave with it.
- **No request to YouTube for any of it.** A song is its id, title, artist and cover, as the friend's app had them.
- **Nothing happens twice for one yes.** "Listen with" asks; the friend's "Let in" is the only answer, and it brings the asker in by itself.
**Binds:** a new Friends feature keeps to these. Anything it stores on the server also goes on the site's privacy page (`website/src/privacy`).

### D204. A person is drawn by `friends::face`, and told by `friends::told` (2026-12-28)
**Decision:** one circle everywhere (title bar, panel, toasts, bell, menus, Share): the picture, else the cover they picked, else their first letter
on one of eight colours. Those eight are fixed and not from the theme: they are the person's, and have to look the same on every friend's
screen. What a friend sent is one line in one place (`told`), so the toast and the bell never say it differently.
- **A click on a name sends at once**, with Undo in the toast; the window with ticks is for several friends.
- **Clearing the bell does not lose a song.** It leaves the bell and waits in the panel until it is played, queued or dismissed there.
**Binds:** anything that shows a friend uses both.

### D205. Friends live in the title bar and a side panel, and each has a status (2026-12-28, 2026-12-29, maintainer)
**Decision:** there is no Friends page. One item of the title bar (`topbar::Item::Friends`) holds your own face, the faces of who is here, and the
button of a side panel with everyone (`friends/panel.rs`). A status is online, idle, do not disturb or invisible, as a mark on the face, with one
line of text of the person's own (80 characters). A page of cards was built first and dropped: it took a whole window to say what five faces say,
and nobody goes to a page to see who is around. A dropdown list came next: it shut at every click elsewhere, and unfolded cards inside itself.
- **The panel stands beside the queue and the lyrics** (`Panels::friends`) and works like them, with three differences. It has no tab in the
  player view, so it stays over the view and takes its width off it (`now::inset`); under 300 px left for the stage, the tabs take the view.
  Never three panels at once: the queue and the lyrics take turns beside it (opening it keeps the queue), and where a panel covers the page it
  stands alone. It stands to the left of the others, which stay where they are.
- **In it, who is listening gets a card of two rows:** the person, then their song. What is about the person (listen along, the ⋯) is at the end
  of the upper row, what is about the song (play next, add to queue) at the end of the lower one, both while the pointer is on the card, and a
  click on the song plays it. At rest it is who and what, nothing to press. The ⋯ and a right-click open one menu, in words; a right-click on the
  song opens the menu every song has. Everybody else is one row, with the cover of their last song at its end.
- **The marks:** a dot, a moon, a dot with a bar, a ring, and a note in the same colour while they listen (level bars read as a chart). The words
  and shapes are the usual ones of messengers, so nobody has to learn them (signs of our own, a pause and a stop, were tried and taken back). We
  draw them ourselves, from theme colours. Who is not here has a faded face and no mark; the ring shows on your own face only.
  `status::worn` draws a friend, `status::own` you, both on the colour they stand on, which the mark is cut out of.
- **A small bell on a face: they left something** (a song, a question), and it goes once it is dealt with. It is there for somebody offline too,
  and on the last button when their face has no room. A new friend is told by a toast and Home's bell only.
- **The card under a face** (`card::card`) reads from the top: who, their song in a box that plays it, then buttons from edge to edge with words on
  them, all one height: Play next and Add to queue as two halves of one, Listen along under them as the one filled button. Icons of four widths in
  one row (play, two arrows, a word) had to be guessed. It has no ⋯: a menu over a hover card closes the card under it, and the panel has it.
- **No reactions.** Five emoji under every song were built and taken out (2026-12-29): they filled the card for something few would press.
- **All of it is as small as the app's menus**: 13 px words, 11 px under them (`friends::body`, `friends::fine`), rows of 44 px with a 32 px face,
  28 px buttons, a 280 px card.
- **Idle comes by itself** after ten minutes with nothing played and the app untouched; it is never told how long. A person who picked a status
  keeps it.
- **Invisible is offline to everyone else**: no song leaves the computer, and nothing says it was picked. **Do not disturb** keeps friends'
  toasts away; the bells and the panel still have what they sent. A private session hides the song and leaves the status.
- **The item stands at the left, after Refresh and a divider**, where faces that come and go push nothing along. None to six by the window's width.
  It can be moved or taken off like any item (D157), and like the account it is never dropped in a narrow window: there is no other way in.
- **What is about you hangs on your own face**, and the account in Settings, Friends.
- **Privacy is said as what it does, in three short lines**, and in full on the site. A table of what the server keeps, in the app, made a
  nickname sound like a secret.
**Binds:** a new Friends surface goes in the panel or the card, shows a person through `status::worn`, and puts a setting in the tab.

### D212. What hides holds here first, and the way back into a profile is never taken (2026-12-30)
**Decision:** two rules for what the friends engine does when the server is away, or is wrong.
- **Off needs nobody's yes.** Sharing off, Invisible and one friend off are a `Wish` that holds on this computer from the click on, is written down,
  lies over whatever the server says, and is told again until the server has heard (after `state`, then every five minutes). Only what shows more goes
  back when it did not arrive. While one friend's off is unheard, no song leaves for anybody: the server is who passes them on.
- **`signed_out` takes the key, never the recovery code.** It can be a mistake, or another device's doing. The screens offer "Sign in again"
  (`come_back`), and only the user's own Sign out and Delete forget the code. The server's half: it says `signed_out` only about a key nobody has,
  never when it is full, switched off or in trouble, and it does not start without its database.
- **A key belongs to one device.** A restored backup asks for one of its own first. Signing a device out offers a new recovery code in the same
  step, for the code on a lost one still works.
**Why:** both used to go back on by themselves or wipe the profile on one bad answer, and nobody would have seen why.
**Binds:** a new switch about being seen goes through `FriendsSession::switch`; an action on one field puts only that field back.

### D214. What a friend sends is read strictly, and hiding looks like leaving (2026-12-31)
**Decision:** what the second look at Friends before its first release settled, for both apps and the server.
- **A cover comes from `lh`, `yt` or `i` and digits, right before one of Google's three picture domains** (`listen_protocol::google_image`, Listen
  Together too), not from any name under those.
- **A picture is a plain JPEG of 512 px at most or nothing** (`friends_protocol::is_photo`), looked at by the server and again by the app before it
  is decoded or kept. A name or a title with hidden characters or piles of marks is refused or cleaned (`clean_words`).
- **One bad entry is left out, never the list** (`ServerMessage::State`): an app must stay usable when a newer one adds something.
- **Invisible leaves the last song where it is**, as closing the app does. When it vanished at once, a friend could tell the two apart. Turning
  sharing off, or a private session, still takes the last song away.
- **Signing out works without the server** and says that the other devices still list this one. The question before it offers the recovery code.
- **A new profile asks once to keep its recovery code** (`View::keep_code`), when there is a first friend to lose: there is no email behind a
  profile, so that code is the only way back, and nobody finds it in Settings by themselves.
- **In a room a person wears their Friends name and face** unless they gave others for rooms (`Friends::room_face`,
  `LtSession::wear_unless_picked`), in the Listen Together window too, and `ui/face.rs` draws both.
- **What a friend sends is a system notification while no Limusic window has the keyboard** (`notify::told`, a switch in the tab, on). A toast in a
  hidden window told nobody, and "can I listen along" waits five minutes. Do not disturb keeps it away.
- **A click on somebody's row opens their menu**, where a row has no song to play; a row that answered only a right-click looked dead. What plays
  here is sent with one click at the end of the row. Asking to listen along is taken back with a second click. A report asks first.
- **What waits folds after four**, questions before songs: who listens now is what the panel is opened for.
- **A room opened for a friend starts with shared controls** (`create_room_for_friends`): the host picked who comes in, and somebody let in who
  cannot even pause thinks it is broken. The host's switch works there as everywhere, and is remembered apart (`lt_friends_control`) from the one for
  rooms shared by code, where anybody may turn up. Inviting a friend into a room that is already open changes nothing in it.
- **50 friends at most** (`friends_protocol::FRIENDS_MAX`, the server checks both sides). Every change of song goes to each friend who is there, so
  the cap bounds that. Raising it later is one number; lowering it would find people over it.
**Binds:** a new field somebody else fills in is checked on the server and read by these; a new kind of row in the panel does something on a click.

### D215. Every line being sung is lit, however many there are (2026-12-31, #926)
**Decision:** a line stays lit, sweeping, until its last word ends, whoever sings it and whatever started meanwhile. The last line to start
also stays lit until the next one does, as before. Before, only the newest line was: the first of two singers went dark the moment the
second came in, unless the overlap was written as background vocals.
- **The words' own times decide**, not the singer: many lyrics name nobody, and about one line in twenty of the word-timed songs measured
  runs over the start of the next by more than 0.2 s. A line timed only as a whole has nothing that says when it ends, so it still ends at the next one.
- **The view still moves to the newest line,** and what is sung over it is a line or two above, in sight. Where it would not be (the mini
  player shows three lines), the newest one rests lower, a little past the middle at most (`rest_at`). Holding the view back until the first
  singer is done would make it late for every line whose last word runs over by a moment.
- **In the lyric editor the loop plays on through the next singer's line** while a line they answer is tapped, or it would start over, and
  drop the take, 0.6 s after they come in. Once the line is timed the loop is its own again.
- **The service needed no change:** it asks that lines start in order and says nothing about where they end.
**Layouts:** all that `LyricsView` draws (D186). The line under the cover has room for one line and shows the newest.
**Binds:** what is sung now is `voices::sung_at`, a list. Nothing new asks for "the" line being sung, except to place the view.

### D216. A guest is kept in step all the time, and a friend is called in from anywhere they are shown (2026-12-31, maintainer's ask)
**Decision:** a room is heard at the same moment by everyone in it, not started at about the same moment. `listentogether/follow.rs`, and the phone
has the same two parts (`RoomFollow.kt`, `ServerClock.kt`): a change goes in both.
- **Where the room is goes by the server's clock** (`RoomClock`): the server stamps its answer to a ping, the quickest of the last six says how far it
  is, and nobody's own wall clock is asked. A host's word carries the time it gets there.
- **A guest's player is looked at four times a second** (`Follow`): 60 ms off or more, one jump, aimed past the room by what the last ones took to be
  heard; from 15 ms, 1% faster or slower until it is there, which nobody hears. It is judged after three exact reads in a row: a player just started
  is wrong about where it is for up to a second.
- **A jump that keeps being needed waits longer each time**, up to a minute, until the player stayed in step for 5 s. Skipping all the time is worse
  than being late.
- **The host's player leads.** A song takes a moment to be heard, so the host says where it really is once that settles, and only then. Nobody
  arriving makes it send the song again.
- **In a room everyone plays at the song's own speed.** The listener's own speed comes back after it.
- **Calling a friend in** is `friends::invite`, and `friends::call` says whether it can be offered: on their card, their row and their menu, and in
  the Listen Together window. It opens a room when there is none. "Invited" stands for ten minutes, until they come in or the room ends, everywhere
  at once. In a room it takes the place of Listen along, which would mean leaving it.
**Why:** a joiner worked out where to start before the song had loaded, up to 2 s off was let be, and only a pause and a play put it right.
**Measured:** two real players in one room, on made-up networks: within 10 ms on a usual one, 25 ms on a very poor one, a second or two after a join,
a pause, a seek or a song change. A server from before this one does not stamp its answers: 25 ms and 90 ms, 150 ms at worst.
**Binds:** whatever moves a guest's player goes through `Follow`, so it learns what that cost. Bluetooth adds its own delay after all of this, and no
app is told how much.

### D217. A Friends profile is a part of a backup by itself, on by default (2026-12-31, maintainer's pick)
**Decision:** `friends` is the sixth of `backup::KINDS`, ticked in the export window and in every automatic backup. It holds the key to the profile
and its recovery code, never who the friends are: that list is the server's. The sign-ins stay opt-in and out of automatic backups, as in D97.
- **A restore leaves it unticked where there is a profile already,** since that key may be the only one. Ticked, it takes the profile's place.
- **The same profile keeps what is here** (`friends::restored`): the file's recovery code may have been replaced since. A copy that signs in to
  nothing never replaces one that does.
- **Without a profile** the export window does not mention it, and the file has no such part.
**Why:** it was among the credentials, off in the export window and never in an automatic backup, so somebody who had backups all along would still
have lost their friends with the machine. The key opens that profile and nothing else, unlike a Google cookie. The window and Settings say to keep
the file to yourself.
**Binds:** the file's version did not change: builds from before this skip the part they do not know.

### D218. ARM Linux gets the same three files, and Windows a portable .zip (2026-12-31, maintainer's ask)
Refines D87 and D129.
**Decision:** each release gains `limusic_<version>_aarch64.AppImage`, `limusic_<version>_arm64.deb`,
`limusic-<version>-1.aarch64.rpm` and `limusic_<version>_x64-portable.zip`.
- **ARM** is a second leg of `native.yml`'s Linux job, on GitHub's ARM runner: the same tests, scripts and self-checks. Its AppImage updates itself
  through a key of its own, `linux-aarch64-appimage`. Karaoke has Microsoft's ARM library, on the processor only.
- **A portable copy is one with `portable.txt` beside the exe**, which the .zip carries. Its whole profile is `data` in that folder, the sign-in
  window's browser data included (`LIMUSIC_LOGIN_PROFILE`). It writes nothing to the registry, so it cannot start at login or open `limusic://`, and
  it has no uninstaller, which is what `update::installed` looks for: it never updates itself nor removes the classic app.
- **winget** gets each stable release through `scripts/winget.sh`, by hand after publishing. It points at the setup, so nothing new is built.
**Not made:** macOS on Intel (Homebrew ended its Intel libraries in 2026, so libmpv and FFmpeg would be ours to build, for Macs Apple has stopped
updating), Windows on ARM (V8 has no ready-made library for it), a Linux tar.gz (the AppImage bundles nothing either), an Arch package (the AUR has one).
**Why:** the AppImage bundles no library since D87, so an ARM build costs a runner and no upkeep, and the .zip is the setup's own files.
**Binds:**
- Whatever picks a file of a release picks it by machine (`_amd64.AppImage`), never by extension: the ARM one comes first in the list.
- A new folder the app writes to goes under `data_dir()`, or a portable copy leaves things behind on the PC.

### D219. A video's own subtitles come before any translator, and are its lyrics when nothing else has them (2026-12-31, a listener's ask)
**Decision:** the `/player` reply a song is played from lists the subtitles its uploader wrote (`innertube::Subtitles`). They are kept in the stream
cache's row, beside the URL they expire with, so a replay has them too.
- **As a translation** (`lyrics::translate::subtitled`): the track in the listener's language, before Google or the listener's AI. Behind the same
  switch as D185, though nothing is sent for it. Kept by the lines like any translation, so the song has it too once its video was played.
- **Only where they fit.** A line gets the subtitle on screen as it starts, row by row where the subtitle has a row for each of its lines
  (`on_lines`). Three in four have to start within half a second of a line, and three in four lines have to get one, else the translator is asked.
- **As lyrics** (`subtitles_get`): the last timed answer of the YouTube Music source, and for a video whose song has no lyrics. Only the track in the
  language sung, which is the one YouTube's speech recognition names. Without that track nobody can tell lyrics from a translation, so there are none.
- **Never** what speech recognition made of the song, YouTube's own machine translation (`tlang`), or a request to find out whether there are any.
- A track that wants a PoToken of its own (`exp=xpe`, `xpv`) counts as not there.
- **Lyrics can be looked for before the video is resolved**: a queue brought back paused is not, until it is played. So a resolve that brings
  subtitles drops a kept "no lyrics" and says `lyrics-updated`, for lyrics and a translation already on screen.
**Why:** somebody wrote these for the song, they cost one small request, and Google refuses songs for minutes at a time. Other players use them as
lyrics in the app's language, which shows an English listener the translation in place of the words.
**Measured:** one video, signed out: five written tracks, no token needed, and 31 subtitles whose 48 rows match the 48 lines of its lyric one to one.
**Binds:** `PlayerResponse` keeps `captions` as plain JSON: no shape of it may fail the reply a song plays from. A subtitle's address holds the
listener's IP: never in a log, an error or the window.
