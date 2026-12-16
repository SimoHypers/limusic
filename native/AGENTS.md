# Rules for AI coding tools working in `native/`

You are working on Limusic's native front-end: a GPUI app (`native/`) over the engine the Tauri
app also uses (`crates/core`). It lives on the `feat/gpui-native` branch until it reaches feature
parity with the Tauri app. Pull requests go into `feat/gpui-native`, one checklist item each.

## Read first, in this order

1. `native/README.md`: build, run, contributing.
2. `native/PARITY.md`: what is built and what is left. Work on one unchecked item.
3. `native/SCREENS.md`, whole, before writing any UI code. It maps each Svelte component to the
   native helper that already draws it and lists the rules every screen follows.
4. `native/DECISIONS.md` only when a rule in SCREENS.md needs its why (the `D` numbers).
5. The Svelte source of the screen you are porting (`ui/src/routes`, `ui/src/lib/components`). It
   is the spec.

## Never

- Invent a GPUI or GPUI Kit API. They are pinned (`gpui-fast` 0.1.15, `gpui-component` 0.9.1
  vendored in `native/vendor/gpui-component`, `gpui-base` 0.9.1) and their online docs and newer
  examples use names that do not exist here. Grep the pinned source for every method you have not
  already seen in `native/src`.
- Bump, add or swap a dependency as part of another change. Ask in the PR first.
- Copy engine logic into `native/`. It belongs in `crates/core` (D1, D2), and the Tauri app must
  behave the same after your change.
- Hardcode a colour, a user-facing string or an icon (D7). Theme tokens read in `render`;
  `t("key")` with the English text added to `ui/src/lib/locales/en.json` only (the other locale
  files belong to Weblate); HugeIcons through `native/icons.mjs`.
- Use `Button::new` (use `widgets::button`), `img(path)` on a file from disk or `img(url)` (use
  `widgets::cover_src` or `covers::net`, D51), `Tab::icon()` (use `widgets::icon_tab`),
  `invisible()` on a control, or `icon(..)` without a colour. SCREENS.md section 6 has the full list.
- Make a cached view inside a page, or animate inside a page (D24, D42). SCREENS.md section 4.
- Let `crates/innertube` know about the UI or the OS, or let the UI talk to YouTube directly.
- Send YouTube requests in loops or over many videos while testing. The user's IP gets flagged.
  If a reply says "Sign in to confirm you're not a bot", stop all live requests.
- Reformat files you did not change, or run `cargo fmt` from a module root that rewrites its
  children (`cargo fmt -- native/src/ui/mod.rs` reformats every screen).
- Add attribution lines for a tool to commits or PR text (`Co-Authored-By` an AI, "Generated
  with ..."). The project's history is kept free of them.

## Before you say it's done

- `cargo fmt --check` and `cargo test`, run inside `native/`, pass. If you touched `crates/`, run
  `cargo test -p limusic-core` from the repo root too.
- You ran the app and looked at what you built next to the same screen in the Tauri app (D21),
  in every layout it appears in (new and classic player, tabbed and untabbed, theater mode).
- Nothing runs out of its box or past the window, at full size and at the 640x620 minimum, in a
  long language as well as English (SCREENS.md rules 18 and 19).
- Hover surfaces and scrolling were checked with `LIMUSIC_FRAME_PROBE=1` and stay under about
  4-5 ms a frame.
- The item is ticked in `native/PARITY.md` with the commit. A new decision that binds later work
  has its entry in `native/DECISIONS.md`; a new trap or cheaper way has its line in SCREENS.md
  section 7.
- The PR says which item, what was checked on which system, and every visible difference from the
  Tauri app with the reason for it.

## Commands

```bash
cargo build -p limusic-login    # the sign-in helper, from the repo root
cd native
cargo run                       # the app
cargo test                      # holds strings to en.json, settings search, keys
cargo fmt                       # rustfmt.toml at the repo root applies
```

Run the native commands inside `native/`, never with `--manifest-path` from the root: only there
does cargo read `native/.cargo/config.toml`, which builds into the repo's `target/` next to
`limusic-login`. From the root the app lands in `native/target/` and sign-in cannot find its
helper.

On Linux, `XDG_DATA_HOME=<empty dir> LIMUSIC_MULTI=1` runs it on a throwaway profile; without it,
the app opens the user's real Limusic profile (D5).
