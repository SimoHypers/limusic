# UI performance: why it is hard

`UI-PERFORMANCE.md` holds the rules. This file holds what it was like to follow them: what we
wanted to build, what the engine charged for it, what we settled for, and what wasted time on the
way. The rules say what to do; this says why a change that looks finished in an hour takes a day,
so the next person budgets for it instead of being surprised.

Add an entry whenever UI work runs into the engines: an effect cut or reshaped because of what it
cost, a measurement that contradicted the theory, a tool that lied or broke. Newest at the bottom
of the log, dated, with the numbers.

## Why we can't skip it

- **The app is open all day and something is always moving.** Music plays for hours with the
  player bar ticking four times a second and lyrics sweeping every frame. An effect is never paid
  once, it is paid for every frame of every song, on a laptop's battery and fans. A lyrics tab that
  costs 70% of a core instead of 40% is a hot laptop, not a dropped frame.
- **The people who report lag are not on our hardware.** Development happens on a desktop where
  WebKitGTK at full speed hides most costs. Reports come from integrated graphics, old CPUs and the
  distros people keep alive on old machines. 1.0.0 shipped hover zooms that were free here and made
  the app unusable on Windows (#341). A root custom property write froze the window for 200 ms a
  time (#217).
- **A bad release installs itself.** The updater puts a regression on tens of thousands of machines
  before the first report, so a slow effect has to be caught before the tag, not after.
- **Three engines price the same CSS differently.** WebKitGTK on Linux, WebView2 (Chromium) on
  Windows, WKWebView on macOS. Cheap on one is the lag report on another, and only two of the three
  can be measured on the development machine.

## Why it is hard

- **WebKitGTK is the slowest engine we ship and the one we develop on.** It does style and layout
  about six times slower than Chromium on our DOM, and it does more of its work on the main thread.
  Most motion that reads as polished elsewhere was designed for Chromium. Better Lyrics, the
  reference for lyrics, is a Chromium extension.
- **The effects that make motion feel premium are the expensive ones.** Moving or filtering
  something that also repaints every frame is what WebKitGTK charges most for, and a karaoke sweep
  repaints every frame by design. A glow or a lift on each sung word is exactly that.
- **Intuition is wrong about as often as it is right.** Moving ten whole lines with a `translate`
  animation measured as free; moving one word two pixels cost ten points of a core. The obvious
  fixes for that (write it per frame instead of as a transition, give the words their layers up
  front) changed nothing. Only switching things off and measuring again settles anything, and each
  of those runs costs minutes.
- **Looking at it doesn't show the problem.** A WebKitGTK snapshot is a software repaint, so a
  glitch between composited layers never appears in one. Playwright's WebKit is not the system
  WebKitGTK. Absolute numbers from any harness are not the app's; only before and after on the
  same machine in the same session compare.
- **Correct in theory, wrong on screen.** An effect can be valid CSS, cheap, and still render
  differently per engine, like a filter over clipped text glowing as a box.
- **Linux adds a cost no page can remove.** GTK3 presents the whole window on the UI process's
  main thread, so anything animating at sixty frames a second costs 7 to 20% of a core before the
  page does any work. There is no free animation on Linux, only cheaper ones.
- **The measurements drift.** Builds, the owner's own app, a browser or a shader compile in the
  background move the baseline by 15 to 25%. A comparison only counts when before and after run
  interleaved, in the same round.

## Log

### 2026-11-14, lyrics motion (`feat/lyrics-motion`)

**Wanted:** Better Lyrics' feel in every lyrics view: lines gliding in a cascade, the active line
growing, a soft sweep, every sung word lifting and glowing, held notes cresting letter by letter.

**What it cost** (system WebKitGTK 2.52.1, `framecost.py`, lyrics tab open, web process as % of
one core):

- Glow on every word, as a `drop-shadow` filter: 56% to 70%, frames over 20 ms 3% to 11%. Each
  sung word repaints under its filter every frame of the sweep. Cut; only held notes glow.
- Lifting each word two pixels as it is sung: 40% to 49% as a CSS transition, 46% to 57% written
  per frame, and creating the words' layers up front first changed nothing. The motion itself is
  the cost. Cut for normal words; held notes still crest.
- The cascade (a `translate` animation on every line on screen), the line scale, the soft sweep and
  the cover line's blur handoff: each within noise.
- The held-note glow as a filter drew a box around the letters, the whole background the sweep is
  clipped from, not the glyphs. Rebuilt as a clear copy of the letters under a fixed `text-shadow`,
  faded by opacity: letter-shaped, and 45% to 49% on a lyric where every line ends on a held note.
- End result against `dev`: 37% to 49% on that worst case, frame times unchanged.

**What wasted time:**

- The old active line had `scale-[1.04]` with `transition-[color,opacity,transform]`. In Tailwind
  v4 `scale` is its own property, so it never animated, it snapped. Nothing looked broken in the
  code.
- zsh does not split `$args`, so three ablation runs got one malformed argument and printed
  nothing. It read like the harness had failed.
- The same baseline build measured 43% in the first round and 37% later, because the builds had
  just finished. Every comparison had to be rerun interleaved.
- A GTK `OffscreenWindow` has no GL context on this machine, so a quick WebKitGTK render check
  dumped core; it needs a real window.
- The fake lyrics in the harness had no held notes, so the most expensive path had to be fed in
  through a `--js` override before it could be measured at all.

### 2026-11-15, the AppImage on NVIDIA paints without the GPU

**Wanted:** the AppImage to feel the way `cargo tauri dev` does. Every animation was tuned in dev,
and the AppImage, which most Linux users run, felt clearly worse, transitions most of all.

**What we found:** the AppImage bundles Ubuntu's WebKitGTK, and Ubuntu builds it with Debian's
`disable-nvidia-dmabuf.patch` (WebKit bug 262607, Debian #1039720; openSUSE and Gentoo carry it
too). When the GL vendor is NVIDIA it turns the DMABUF renderer off, and hardware acceleration with
it: `webkit://gpu` reports `Policy: never`, and the web process has no compositor thread. The
renderer defaults in `run()` for NVIDIA (`WEBKIT_DMABUF_RENDERER_FORCE_SHM`,
`WEBKIT_SKIA_ENABLE_CPU_RENDERING`) never take effect there; the comments and the table in
`UI-PERFORMANCE.md` had assumed the AppImage was on the SHM path. `WEBKIT_FORCE_DMABUF_RENDERER=1`
switches acceleration back on. Fedora's and Arch's WebKitGTK don't carry the patch, which is why
dev never showed any of this. 1.4.0-rc.7 and the current `dev` bundle the same WebKitGTK, GTK and
hook byte for byte.

**What it costs** (`framecost.py`, the same production build of the SPA in every leg, GTX 1060 on
driver 580.178.04, KDE Plasma on Wayland, a 1300x720 transparent window on a 75 Hz screen, which
WebKit paces at 60 in every leg; system WebKitGTK 2.52.1 against the bundled 2.52.6; median of two
runs; CPU is UI process plus web process plus Xwayland as % of one core):

| | navigation p95 | opening the player, frames over 20 ms | lyrics | hover | scroll |
|---|---|---|---|---|---|
| dev, Wayland, CPU painting (current `dev`) | 34 ms | 6% | 41% | 42% | 35% |
| dev, Wayland, GPU painting (before CPU painting) | 21 ms | 4% | 40% | 42% | 35% |
| system libraries on X11 + SHM, CPU painting | 28 ms | 6% | 54% | 56% | 49% |
| AppImage as shipped (software) | 40 ms | 14% | 36% | 31% | 26% |
| AppImage, `LIMUSIC_GDK_BACKEND=wayland` (software) | 39 ms | 14% | 45% | 43% | 36% |
| AppImage, acceleration forced, X11 + SHM, CPU painting | 38 ms | 6% | 55% | 57% | 50% |
| AppImage, acceleration forced, Wayland, CPU painting | 36 ms | 6% | 42% | 43% | 35% |
| AppImage, acceleration forced, Wayland, GPU painting | 23 ms | 5% | 41% | 42% | 35% |

Taken one factor at a time:

- **Software painting costs the transitions.** Navigation p95 goes from 21-25 ms to 39-40 ms and
  the window presents 13-15 frames a second instead of 19-20 while it does; opening the player
  goes from 5-6% of frames over 20 ms to 14%; the lyrics sweep from 2% to 6%, p95 18 to 21 ms. A
  steady animation is cheaper in software, because nothing is composited or uploaded: hovering a
  shelf 31% of a core against 42-43%, scrolling 26% against 35%. Hence a build that measures
  cheaper and feels worse.
- **X11 with SHM, once accelerated, costs every steady animation 14-17 points:** hover 42% to
  57-59%, scroll 35% to 50-52%, lyrics 41% to 55-58%, 12-15 points of it in Xwayland. Frame times
  don't move.
- **CPU painting costs navigation**, on both builds: p95 21 to 34 ms on the system one, 23 to 36
  ms on the bundled one, with single runs reaching 41-42 ms; opening the player costs 6-7 points
  more. Hover, scroll and lyrics are unchanged. Twice the painting threads
  (`WEBKIT_SKIA_CPU_PAINTING_THREADS=6` on a six-core CPU, default three) bought nothing: navigation
  p95 38 against 34 ms on the bundled build, 29 against 32 on the system one, three runs each with
  ranges that overlap. It stays on, because the freeze it fixes came six times in two days.
- **The bundled build costs nothing of its own.** In the same mode it measures within 1-3 points
  and 2 ms of the system one. An earlier probe that put the AppImage at twice the web process CPU of
  dev was measuring the software path.
- **The Wayland backend alone buys nothing on NVIDIA.** The page is still painted in software, and
  presenting the transparent window costs the UI process 15 points more: hover 31% to 43%.

**What we settled for:** acceleration forced on Wayland, and the AppImage running on Wayland
wherever the session is Wayland (the GTK hook's `GDK_BACKEND=x11` is deleted when the AppImage is
built). That matches dev within 2 points and 3 ms in every scenario, and on the development
machine it felt clearly smoother. CPU painting stays on, so page changes keep the 34-36 ms p95 that
dev has now rather than the 21-23 ms it had before. An X11 session keeps the software path: forcing
acceleration there would cost every steady animation 25 points of a core.

**Revisited 2026-12 (#936):** X11 is forced too now. Painted in software, a music video flickers
wherever the page repaints over it (the command palette, a hover), and forcing acceleration made it
stop on the reporter's machine (RTX 4090, Zorin on X11). Why software painting breaks the mpv surface
under the webview was not pinned down. The 25 points were measured through XWayland, where 12-15 of
them are Xwayland's own; on Xorg the price is unmeasured.

**What wasted time:**

- The renderer had been assumed, not checked, since August. One look at `webkit://gpu` inside the
  bundled stack settled it; earlier AppImage measurements had explained the gap
  with the bundled build and with X11.
- zsh doesn't split `$var` into words, so the first loops over the legs passed one malformed
  argument each, and the inspection scripts quietly read nothing.
- A browser playing video during the first two of four rounds raised every number by about 10%;
  the table uses the two clean rounds, and the noisy ones keep the same order.
- A probe window opens on whichever screen holds the pointer, 60 Hz or 75 Hz. A KWin script
  loaded for the session only, and unloaded afterwards, pinned it to one place.
- With GPU painting, the web process segfaulted inside the NVIDIA driver as it shut down at the
  end of a run, destroying Skia's GL context: thirteen core dumps and crash notifications across
  both builds, every one at a run's last second, none with CPU painting, and none during a
  measurement. It reads like a new failure until the crash times are set against the legs.

### 2026-11-21, a song change hitched a game on the other monitor

**Wanted:** a song change that a game running at the same time doesn't feel. Several Linux users
reported a frame hitch in a game at most song changes, with Limusic open on a second monitor.

**What it cost:** per-thread CPU from `/proc/<pid>/task/*/schedstat` every 20 ms, around five skips
and three roll-overs, on the 1.4.1 AppImage (i5-8400, GTX 1060, Plasma on Wayland) with the player
view open and a 192-song queue. Each change cost 1.0-1.3 s of CPU across processes within 3 s, 2-4
cores in its busiest 100 ms. The largest piece was the web process main thread: about 400 ms solid
right after the change with "Adapt colors to artwork" on, about 100 ms with it off, then a 50 ms
paint and about a second of frames while the queue glides to the next row. The Discord client
(Vesktop) added 100-800 ms of its own whenever the presence card's cover changed. The same changes
on local files with the window on an empty Home cost under 0.1 s.

**What we settled for:** the page under the player view and theater mode goes out of rendering
(rule in `UI-PERFORMANCE.md`), which roughly halves what our main thread spends per change. The
accent restyle that remains is the price of the feature: every element inherits the colours.

**What wasted time:**

- A stand-in game (vkcube, uncapped, logged by MangoHud) never showed the hitch, accent on or off.
  It runs one light thread, and the hitch is CPU taken from a game that wants every core.
- The first measurements ran on local files and an empty Home, and found almost nothing. The cost
  lives in a real profile: a big page under the player view, a queue under the windowing
  threshold, the accent on, Discord running.
- `content-visibility: hidden` looked like the cheaper switch, with no rebuild on the way back.
  WebKitGTK resolves style under it anyway.

### 2026-12-02, card hovers in the GPUI front-end were choppy (`feat/gpui-native`)

**Wanted:** the card hover the web UI had before #341: the wash fading in, the cover leaning in
with its shadow, the play button rising into place. GPUI draws on the GPU, so it looked free.

**What it cost:** frames on Home missed at 75 Hz while the pointer crossed a shelf, with stalls of
150-350 ms in a screen recording. Measured with the native app's frame probe
(`LIMUSIC_FRAME_PROBE=1`, GPUI 0.3.12, i5-8400, GTX 1060): 11-15 ms per frame of build, layout and
paint, 80-96 ms at worst. Release and dev builds cost about the same.

**What we settled for:** the page draws its cards at rest and is never redrawn for the pointer. A
hover layer over the page draws a lit copy of the one card under the pointer; the real buttons
stay in the page's card, see-through, so clicks and menus are unchanged. The sidebar became its
own cached view. Home, same sweep: 3.4 ms per frame, the same as hovering the sidebar.

**What wasted time:**

- Each card as its own cached view, the textbook fix, changed nothing. On a cache miss GPUI marks
  everything under the redrawn view for refresh, so every cached view inside a page redraws with
  the page, and a hover redraws its page because the page is above it. Counting card redraws per
  frame showed it at once (20 per frame on Home, all 6 on the Library grid); the timings alone
  did not.
- Taking pieces out of the Library page one at a time while sweeping moved the cards out from under
  the pointer, so those runs measured nothing. Forced full redraws with no pointer gave the steady
  numbers.
- The probe window runs on a headless output, where GPUI falls back to GLES and frames arrive every
  40-50 ms. Its draw costs hold; its frame gaps say nothing about a real monitor.
- The first version of the layer still froze for 240-400 ms on a large library. The resting cards
  kept their buttons, see-through, and a kit button carries a hover style: crossing one redrew the
  page that holds it. The card's position report also read the layer while the page drew, which
  GPUI counts as the page depending on the layer. A frame probe that only printed 2 s averages hid
  both; naming every frame over 30 ms and every main-thread block over 50 ms found them in one run.
  The resting surfaces now hold bare hit areas and no hover style at all: 66 albums, sweeping over
  cards or song rows, no frame over 3.5 ms.

### 2026-12-02: GPUI hover still choppy after the frame cost was fixed

- Wanted: the card hover from the web (wash, 4% cover lift, play button rising 4px) in the GPUI
  front-end at the monitor's 75 Hz.
- Cost: none in frame time. A frame-by-frame read of the owner's screen recording showed the app
  presenting at about 75 fps, but GPUI rounds every element to whole pixels, so the growing cover's
  edge moved 9, 8, 7, 6 px, one jump every 3 to 6 frames, and the 4px rise was four jumps. A lit
  copy also trailed its card by a frame on every scroll step.
- Settled for: the picture zooms 105% inside its fixed frame, painted with `paint_image` so the
  crop moves by a texel (about a third of a pixel); shadow and play button fade only; copies are
  placed in the same frame as the page.
- Wasted time: three rounds of cutting draw cost (13 ms to 3 ms a frame) that could not help, and
  a probe that reported 30 fps frame gaps because GPUI throttles unfocused windows to 30 fps, which
  read as "the test output is slow" instead of as a setting.

### 2026-12-02: GPUI hovers above the page, and pages that grow with the library

- Wanted: the 150 ms hover fade on queue rows, playlist picker rows and the Library folder row, the
  web's 500 ms fade on lyric lines, and scrolling that costs the same however big the library is.
- Cost: the hover layer sits under the side panels and dialogs, so queue rows, lyric lines and
  the picker fade inside their own small views. Measured on the headless output at 75 Hz: queue
  rows about 3 ms a frame, lyric lines 4.3 ms (5.0 ms p95), the folder row through the layer 3.0
  to 3.6 ms. The picker built all 40 rows every frame, 9.5 ms p95, mostly layout. Library Local
  built every card on every scroll step: 5 ms a frame at 66 albums, growing with the library.
- Settled for: the picker builds only the rows on screen (5.5 ms p95). A card grid is one list
  item per row of cards and a shelf builds only the cards its scroll shows, one spare each side:
  Library Local scrolls at 4 to 5 ms a frame with 606 albums, the same as with 66, and a shelf
  scrolls sideways at 3.6 to 3.9 ms.
- Wasted time: queue rows read 9 ms at p95, twice a card hover, and looked like a reason to give
  the panels their own hover layer. Logging which views drew in each slow frame showed the same
  views as in the fast ones, every phase (layout, prepaint, paint) about 2.5 times slower, and
  only in the first 3 or 4 frames after the pointer stopped on a row. That is the CPU coming back
  up from idle under the `powersave` governor, not the rows. A sweep that pauses on each row hits
  it every time; a continuous sweep does not. Before that, a guess that cards under the panel were
  being lit through it led to the right fix (GPUI counts every hitbox under the pointer as hovered
  unless one blocks, so the panels now occlude the page) but changed nothing in the numbers.

### 2026-12-02: GPUI cover change, and a sidebar that redrew on every tick

- Wanted: a new song's cover to replace the old one without a blank, with the web's settle on the
  now-playing stage.
- Cost: nothing measurable. The crossfade frames on the stage cost 3 to 6 ms at 75 Hz; the frame
  where the song changes costs 21 ms, as it did before (queue, title and lyrics all update).
- Settled for: the web's settle from 96% runs inside out, from 104% to 100% inside the cover's
  fixed frame. A picture smaller than its frame has its edges snapped to whole pixels and steps.
- Wasted time: the first probe of the stage read 11 to 13 ms frames and gaps up to 88 ms, which
  looked like the crossfade dropping frames. Logging which views drew in each frame showed the
  crossfade at 3 to 4 ms; the dear frames were the position ticks, four a second, each redrawing
  the sidebar because its playback observer notified on every tick. It now notifies only when
  playback starts or stops, and a tick costs about 1 ms.

### 2026-12-02: GPUI heart pop, play/pause flash and card loader

- Wanted: the web's heart pop on a like, the play/pause flash over the now-playing cover (in from
  70%, out to 130%), and the logo loader on a card's play button while its playlist starts.
- Cost: nothing that misses a frame at 75 Hz on the headless output. Heart pop 1.3 ms a frame,
  flash 2.2 to 2.5 ms, loader 1.0 to 3.5 ms (the higher figure with the CPU at idle clocks). The
  first flash frame costs 32 to 40 ms, but toggling play from the bar's own button costs 22 to
  25 ms too: that is the toggle, not the flash.
- Settled for: scaled icons and the flash's plate are drawn with edges blurred to about a pixel
  while they scale. GPUI rasterizes an SVG at twice its size and the GPU samples it at pixel
  centres, so a scaled SVG's edges are about a third of a pixel wide and move in near steps: at
  8x slow the plate's edge sat on a pixel for 10 frames, then crossed to the next in 3 or 4. With
  soft edges it moves on every frame. The flash is its own small view drawn over the now-playing
  view, and the loader is the card's copy in the hover layer, so neither redraws the view under it.
- Wasted time: the first check summed the brightness of each frame, which changed on every frame
  and read as smooth. Measuring where one edge sat, to a fraction of a pixel, showed the steps. A
  copy kept past the pointer also hung where its card had been once the list scrolled it away and
  the page stopped redrawing; it now stays hidden until its card is laid out again.

### 2026-12-02: GPUI now-playing room, and the stage split from its tabs

- Wanted: the web's lit room behind the now-playing view (the cover blurred into a wash, three
  soft blobs off its colour, a vignette back to the background, a glow behind the cover), the
  classic layout's blurred cover, and a stage with links, a heart and a menu that hover.
- Cost: the room is baked once per song and theme on a background thread into a 160 px opaque
  picture, painted stretched over the view: one image per frame, nothing measurable. Hovering the
  stage's title, artists, heart and menu costs 4.5 ms a crossing (p95 4.8), a lyric line change
  2 ms a frame (p95 5.6), a song change with the room's 700 ms fade and the cover's settle 2.8 ms
  (p95 5.3), all at 75 Hz on the headless output. The frame where the song changes is 17 ms.
- Settled for: the stage, the tabs column and the room are three views side by side rather than
  one view holding the others. In GPUI a cached view that redraws makes every cached view under
  it redraw too, so with the queue inside the stage's view every hover, heart pop, lyric line and
  cover settle redrew the queue (12 ms a lyric line before).
- Wasted time: the first room showed two thin vertical lines down the sides of the glow. GPUI
  samples a stretched picture linearly and its texture atlas has no padding between pictures, so
  the outermost pixels of a picture drawn several times its size pull in a line of whatever sits
  next to it in the atlas. Painting it with its outermost texel cut off removed them.
