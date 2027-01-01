# Building a native (GPUI) screen

Most screens were carried over from the Tauri app, whose Svelte source is only in the history now
(`git show v1.6.0-rc.5:ui/src/...`), so this file still maps its parts to the helpers that draw them
here. Most of the cost of a screen has been rediscovering what this file says. Read it whole; it replaces reading
[DECISIONS.md](DECISIONS.md) front to back. Open a D entry there only when a rule below needs its
why.

## 1. Read, in this order

1. For something the Tauri app had and this one lacks: its Svelte source, from the history (above).
   Spacing, type, states and transitions start there. Note what to copy and what to improve (D39).
2. The nearest finished native screen. Search (`ui/search.rs`) is the model page: a `list` of a
   `Row` enum, a skeleton, an error state, shelves, grids, a pinned field, and its parts in files of their own (`search/`).
   Detail pages (`ui/detail.rs`) for headers, Library (`ui/library.rs`) for tabs and grids.
3. The helpers in section 4 below. Use them; do not rebuild a cover, a button or a row.

## 2. Never invent an API: check the pinned source

| Crate | Version | Source to grep |
|---|---|---|
| GPUI | `gpui-fast` 0.1.15 (D81), vendored (`LIMUSIC`, D103, D132) | `native/vendor/gpui-fast/src` |
| GPUI Kit | `gpui-component` 0.9.1, vendored, tabs patched (`LIMUSIC`) | `native/vendor/gpui-component/src` |
| gpui-base | 0.9.1 (motion, transitions, unstyled slider, text fields), vendored (`LIMUSIC`, D132) | `native/vendor/gpui-base/src` |

gpui-kit.com and Longbridge's skills describe gpui-kit 0.12 (`gpui_kit::*`, `open_dialog`,
`push_notification` on newer types). Names moved. Grep every method you have not seen in
`native/src` before writing it. For how GPUI itself works, read its source and the examples in
the pinned crate.

## 3. Svelte to native

| Web | Native |
|---|---|
| `bg-background`, `text-foreground`, `text-muted-foreground`, `border-border`, `bg-primary`, `bg-muted` | `cx.theme().background`, `.foreground`, `.muted_foreground`, `.border`, `.primary`, `.muted`. Read in `render`, never kept in a field (D13) |
| `bg-card` | `theme::extra(cx).card` |
| `.theme-material ...` (a preset's own shapes) | A branch on `theme::extra(cx).material` in the shell or the control that draws the thing, never the preset's name in a page; a kit control reads `cx.theme().material` (the M3 outline colour, `None` off). Its press morph is the kit's `material::Press` and `material::ease`; `widgets::button` squeezes its corners while held, and a button that keeps its own shape passes `.squeeze(None)` (D130) |
| `bg-accent/10` (row and menu hover wash) | `cx.theme().accent` (already the 10% wash) |
| `/50`, `/80` opacity on a colour | `.opacity(0.5)` on the `Hsla` |
| `rounded-sm/md/lg/xl/2xl/4xl` | `theme::radius_sm()` / `radius_md()` / `radius_lg()` / `radius_xl()` / `radius_2xl()` / `radius_4xl()`: they follow the roundness setting. `rounded-4xl` is every web button and input, a pill at the default |
| `rounded-full` | `.rounded_full()`, only for a true circle (an avatar, a dot, a slider thumb, a track) |
| `text-xs/sm/base/lg/xl/2xl` | `.text_xs()` ... same names |
| `font-medium/semibold/bold` | `.font_weight(FontWeight::MEDIUM / SEMIBOLD / BOLD)` |
| `font-heading` | `.font_family(theme::heading())` |
| Text on a page (the web lets any be marked and copied) | A name, a fact, prose: `widgets::selectable(id, text)`, in the style around it; inside a link add `.cursor_pointer()` to it and return early from the click when `widgets::dragged(ev)`. A text drawn by an element of its own: `widgets::copyable` over `SelectableText::over`. Labels, headings, rows and cards stay plain: those are copied from their menu (`share::copy_names`) (D154) |
| `uppercase`, `text-[10px]` (a badge) | `.text_size(px(10.))` + `.to_uppercase()`, as `settings::rows::badge`. GPUI has no letter spacing: `tracking-wide` is dropped. At 10px a chip needs the strongest ink the kind has (`foreground`, or `primary`), never `muted_foreground`, and its wash a 6-16% tint: a chip has to read over the row it highlights too |
| `gap-4`, `p-3`, `px-3`, `h-9` | Same-named GPUI helpers, same 4px scale. Odd sizes: `.h(px(36.))` |
| `<Button>` | `widgets::button(id)` (never `Button::new`: no pointer, D31), already `radius_4xl()`; an `Input` takes `.rounded(theme::radius_4xl())`. shadcn `sm` = kit default size + `.px_3()` (32px); shadcn default = `.h(px(36.)).px_3()`; kit `.small()` is neither (D33) |
| A filled pill in an arbitrary colour | Transparent `ButtonCustomVariant` + `.bg(fill)`: the kit draws a custom `color` at a fifth (D32) |
| Ghost icon button (`size="icon-sm"`) | `widgets::icon_button(id, "XIcon", icon_px, label, colour, cx, on_click)` |
| `<Tabs>` / `variant="line"` / the segmented picker | `TabBar::segmented()` / `.underline()` / `.segmented().small()` (D37). Tab with an icon: `widgets::icon_tab`, never `Tab::icon()` (D20) |
| Filter chip (`chipClass`) | `widgets::chip` |
| `<Input>` | Kit `Input` over an `Entity<InputState>`, one line sized `min_h`, never `h` (D41) |
| Dialog, dropdown, switch, select, tooltip | `widgets::dialog` (centred fade-slide, every dialog, D49; the Ctrl+K palette alone sits a third of the way down, as the web's, `palette::toggle`), its Cancel and action as `widgets::dialog_footer`, `PopupMenu`, `Switch`, `.tooltip()` (D8). A dropdown or picker in a Settings row is a kit `Popover` (`Settings::select`). Look in the vendored kit before building anything |
| Settings row | `settings::rows::Row` in a `Section`, plus its entry in `settings/search.rs` (a test enforces it, D49). State that outlives a draw (slider, field) is made in `Settings::new`. A block drawn in place of a card reports its place with `rows::place` so search can land on it; something over a card goes in `Section::above`. A control wider than a toggle (keys and buttons) adds `.wraps()`: it drops under the text once the text would get under 180 px (rule 18) |
| Range input (seek, volume) | `widgets::range`; over a picture `range_in` with the colour it fills with there, white where the accent could match the picture; under Material You the bar, mini player and theater draw the seek as `ui::wave`, a cached view of its own (D130) |
| A seek bar of the playing track | `chapters::seek` cuts it at each chapter and `chapters::titled` puts the title under the pointer; a track without any draws as before (D177) |
| A `?jct=` invite link | `invite::open(id, token, window, cx)`: asks before it joins |
| Colours from a file (a wallpaper palette) | `theme::set_paper(..)`, then `theme::apply`: they go over the preset, the accent and the cover's (D176) |
| shadcn `<Slider>` (Settings, effects, the editor's speed) | `widgets::slider`: the same as `range` until Material You draws its thicker track and pill thumb (D130) |
| A setting of the native app's own (a `native_` key) | Named in core's `backup::NATIVE_KEYS` when it is a preference a backup should carry, `NATIVE_INTERNAL_KEYS` when it is where the app got to or a cache; a test fails on one in neither (D97) |
| Lyrics anywhere new | `LyricsView`, made for its `Place` (`new`, `preview`, `mini`), never a second list of lines (D186) |
| When a lyric is sung | `late(ly, pb, cx)` in `ui/lyrics.rs` off the song's time: the song's own nudge and the one for every song (D187) |
| Which lines are being sung | `voices::sung_at`: more than one when singers overlap, each until its last word ends (D215) |
| Translated lyrics | `NowLyrics::translate` asks, `LyricLine::translation` is drawn; lit with the singing by `spread`; settings in `settings/translate.rs`, and `translate::again(cx)` after changing one (D185) |
| A lyric setting (`LyricsSourcesSettings`, whole lines, the cover line's reading) | How lyrics draw: a field of `lyrics::Prefs`, set with `cx.set_global` so every lyrics view and the cover line follow, its control a row of `lyrics::Look`, the one panel the footer's display popover and Settings › Playback both show (D151); the player's layout (the cover line on or off): `Panels`. The sources list is `settings/sources.rs`. `EnhancedLyricsSettings` is `Look` too |
| Something the listener should learn of later (a release, an update, a reviewer's note) | A notice in the bell (`bell.rs`): an `Item` kept on disk, or an `Entry` drawn from state another module keeps; never a YouTube request of its own (D88) |
| `Changelog.svelte`, a release's notes | `changelog::open(Some(version), window, cx)`, or `changelog::show` with no window at hand; never the release page in a browser (D116) |
| A system notification (`notify.rs` in the Tauri app) | `crate::notify`, over notify-rust, never GPUI's `show_system_notification` (D116) |
| Toast | `toast::error` / `success` / `info`, never a kit `Notification` of its own (D76); it shows over an open dialog, so an action in one can toast; an action that can fail runs through `nav::try_run` (D16). One that can be taken back: `toast::success_with(cx, text, label, go)` |
| A friend's face, or what one sent | `friends::face(face, name, side, cx)`, `friends::told(item, side, cx)`, with how they are on it `status::worn(friend, side, base, cx)`, `base` being the opaque colour it stands on (D205); an engine call with its errors in words: `friends::act` (D204) |
| `<Skeleton>` | A shape in `ui/skeleton.rs` (`card`, `grid`, `shelves`, `detail`, `band`, `row`); a new screen adds its own. Never a spinner (D15) |
| ErrorState | `widgets::error_state(id, msg, cx, retry)` (D19), with the error as it came: it and `toast::error` put a dead connection and an error status from YouTube into the listener's words (`toast::words`) |
| `MediaCard` | `cards::card(item, id, cx)` |
| `PortraitCard` (a shelf picks its card from `mode`) | `cards::portrait`, the photograph clear at rest, the web's scrim coming in with the hover, the name on a soft shadow (D71); a shelf of music videos draws 16:9 cards (`mode` "video"). A playlist and a song are plain `cards::card`s: no sheet stack, no columns of rows in a shelf (D57; Home's Quick picks grid of song tiles is the maintainer's one exception, D61) |
| A list of cards as rows (Library's list view) | `cards::list_row(item, id, note, cx)`, `cards::LIST_H` tall: a row's hover, the cover plays and the rest opens, `note` before the ⋯. A list a user keeps carries the tools row: filter, sort, grid or list (D84) |
| `.card-grid` | One list row per row of cards: `cards::grid_row(key, items, r, cols, width, cx)`, `cols = cards::columns(width)`, gap 16, `width` from `detail::page_width` less the padding. The leftover past the last whole card spreads over the cards (`cards::fill`), the last row cut alike; its skeleton is `skeleton::grid(n, width)` (D82) |
| Horizontal shelf | `cards::shelf(..)` with its own `ScrollHandle` (`cards::shelf_scroll`), in a row with no side padding: it runs to the page's edge and keeps its own margin (D57). Its `cards::Shape` draws it: `Cards` everywhere but Home; `Picks(labels)` is Home's Top picks (`cards::pick`): two from each shelf of albums or playlists, never the mixes (D63) |
| A Home shelf (Trending, New releases, Quick picks, any other) | `home::shapes(sections)` picks each one's `cards::Shape`: by kind where D60 names it (`Ranked`, `Lead`, `Large`, `Grid`, the mixes `Mixes` leading the shelves, the stations `Stations`), else by what it holds (albums `Lead`, playlists `Banner`, `Large` or `Tiles`, songs `Cards`), the least drawn so far and never the shape of the shelf above (D60 to D63). Built with `cards::FILL` set, a row too short for the page grows its cards to reach the right edge (D68) |
| A wide card in its cover's colours (`Lead`, `Tiles`) | The aura card (`cards::lead_face`): `lit_of(url, aspect)` gives the decoded cover and its `aura`, baked at the card's shape, richer and dimmed by brightness, never HSL lightness; the cover floats on it inset, and both drift closer on hover. Never a flat panel beside the cover (D68, D69) |
| A word on a card's picture (STATION, a play count) | A `cards::Tag` at the picture's bottom right, fading out as the ⋯ fades in over that corner (D63) |
| A Home row from this device (Jump back in, Your artists, Heavy rotation, Latest from your artists, Around this hour) | A fixed row after Top picks (`JUMP`, `ARTISTS`, `ROTATION`, `LATEST`, `HOUR`), filled from SQLite or a `native_` setting, empty below its floor and on a mood's feed, re-measured with `splice` when it lands (D61). The only YouTube requests are the artists' pages, kept between sessions by `artists::refresh` (D68) |
| An artist picture on Home (the lineup, an editorial card) | `cards::lineup` (the artist's photograph as it is, no filter at rest) and `Shape::Feature` with a `cards::Story` per item; the editorial cover plays with a bare white mark, no accent disc (D69). A banner is sized with `spotlight::wide`, never `thumb`, which squares it (D68) |
| The face of a card's maker (a community playlist's owner, `BrowseItem::avatar`) | `cards::owner`, a 16 px circle before the byline, drawn by `sub_line` and `caption`; never on the cover (D69) |
| A new card shape | One face function `(item, id, look, live, on, cx)` through `cards::surface`, which reports it to the hover layer and draws the lit copy from the same function (D24, D60); its slot width goes in `seeded_shelf` |
| SectionHeading with See all | `cards::heading(title, mark, more, cx)`: with `more`, the title and its chevron are the See all (D57) |
| A shelf YouTube seeds ("Similar to" + a picture) | `cards::seeded_shelf(.., Some(&cards::Seed { strapline, picture, round }), ..)`: the picture before the title, the strapline over it (D59) |
| `SearchSuggest` (a search field's typeahead) | The page implements `suggest::Host`, wraps the field's box in `suggest::keys`, calls `suggest::typed` on a change and draws `suggest::panel(&typeahead, width, right, cx)` in the box (D65). A typed or pasted link takes the panel by itself; `suggest::focused` also offers one from the clipboard, which only the titlebar's field asks for (D155) |
| `pushLook`, `applyLinkedLook`, `pushSearches` (what linked devices share) | `ui/linked.rs`: the look goes out by itself when a setting it is made of changes, and a control that keeps a copy of one follows `linked::Arrived`. Recent searches are `recent::model(cx)`, changed with `recent::change` (D158) |
| `DevicePicker.svelte`, `DevicesSettings.svelte`, `LinkSharePrompt.svelte` (device link) | `ui/devices.rs`: the `Link` model of `link-state`, `bar_button` in the player bar, `DevicesPage` drawn in Settings › Devices (D99); this computer's sound outputs are rows of the same picker, `ui/output.rs` (D109) |
| `SpeedPicker.svelte`, a podcast episode's skips (`SKIP_SECS`, `skipBy`) | `ui/episode.rs`: `speed_chip` in shuffle's place when `speed_here`, the skips from `skip_now` with `length_menu` on a right-click, `skip` to seek; never a fixed 15 seconds (D109) |
| `Titlebar.svelte`, `LinkDialog.svelte` | `topbar.rs`: an icon of the bar is an `Item` of `topbar/layout.rs` drawn in `Shell::bar_item`, and Customize layout lists it by itself (D157): a button is `plain`, a status with a menu `status_button` + `status_menu`, shown while its feature is on (`topbar::Status`) or always, as the listener chose. A card hangs by `under(side)`: any icon can be on either side. The middle field is `topbar::TopSearch`, a `suggest::Host`; it steps aside on the Search page, whose own field is the one (D155). A link opens through `palette::Offer` / `open_link` (core's `ytlink::parse`), never a dialog of its own; one from outside through `palette::hand_in`. A song's link never replaces a queue unasked: `Offer::hows` lists what can be done with it, a row each (D153). A badge on a kit `Button`'s child sits inside the child's box: the button clips to it (D77) |
| Refresh (`refreshView`) | The titlebar's button and F5, both `Shell::refresh` for the page on screen (`nav::refresh`); never a page's own button (D65) |
| Home's header light | `sky::Sky`, a view the shell lays under the Home page: the cover's colours as pools that drift while music plays (D59). Never inside the page |
| Edit Home (`HomeLayoutDialog`), a new Home row | `home::Own` with its key and its strip in `home/edit.rs`; the page's rows come from `layout_rows` in the listener's order (`limusic_core::home_layout`) and change through `relayout` (D110). Its switches for the cover's light reach `sky::Sky::set_cover_light` |
| The card of what plays | Automatic on every page: the shell keeps `cards::NOW` (the song, its album, the playlist the queue plays from) through `cards::set_now`, which redraws the windows when it changes; a page sets nothing (D59, D112). Its Play button is `cards::toggle_or_play` with `cards::play_icon`, never `play_item`: Pause while the queue plays from that playlist or album. An album is marked when any of its songs plays, its button is Pause only when the queue is that album |
| An album's or playlist's header (`routes/album`, `routes/playlist`), or a header like one (a folder's) | `detail::hero` for `page_width`, under the cover's wash (`detail::wash`): the cover at `art_side` in `art_frame` (a shadow all round and a foreground hairline over its edge), the title at `title_size` of its measured `title_width`, the maker as `byline`, each fact a `badge` in `badge_row`, the filter and sort in the tools row under it (D66) |
| An artist's header (`routes/artist`) | `DetailPage::artist_header`: the banner over `hero_height`, cropped by `cover_at` under a content mask, the name at `name_size`, D66's `badge`s, round Play, heart, ⋯ (D71) |
| One aura card outside a shelf (an artist's latest release) | `cards::lead_card(item, w, id, window, cx)`, `cards::LEAD_H` tall; the newest release is `artists::newest(page)` (D71) |
| A grid of cards, a row per list item | `cards::grid_row` (`columns`), `poster_row` for artists, `video_row` for 16:9 cards (`wide_columns`), `banner_row` for playlists by their four covers (`banner_columns`), each with `skeleton::wide` or its own; rows that rise in over their skeleton through `grid::arriving`. A video over its caption at any size is `cards::video_tile` |
| A card whose picture is several covers | `covers::collage(urls)`: the first beside the next two as one picture, joined off the main thread; draw it with `cards::layer`, which zooms it (D155) |
| A list YouTube pages | `search::Feed`: `add` drops repeats and ends on a page with nothing new, the last row (`Row::More`) asks for the next page as it is drawn, shows a skeleton meanwhile and a Try again on a failure, and `layout` splices from the first changed row so the scroll stays put (D155) |
| Panels of different shapes on one page (Search's All) | `search/board.rs`: `split` for a card beside a list, `mosaic` for one large among small, each a pure function of the width with a test (D155) |
| `TrackRow` | `tracks::track_row(id, song, RowOpts, From, cx, on_play)`; `compact` only where the web passes it (D33); `album` on an artist's own page names the album under the title (D71); under a column header the row shows like and dislike while the pointer is on it (D137) |
| `PlaylistSuggestions` (a row with its own trailing action, a list's dates) | `detail/picks.rs`; a row's trailing pill is `RowOpts.add` with `tracks::pick_row` (`row_face_with` in a panel drawn in place, `in_place`), a row on a tinted card sets `RowOpts.card`. A date in a list reads in words for a week (`tracks::added_label`), the full date and time in its tooltip (D113) |
| `TrackColumns` and a row's `columns` | `RowOpts.columns: Some(tracks::Cells)`: the row lays out as the header does (`tracks::share` for the title's 4 parts and the album's 3, fixed cells by `Col::width`, `tracks::END_W` for the length and ⋯, both always shown). The choice is `columns::chosen(cx)`, one `Set` for every list; a page shows `columns::fit(available.and(chosen), list width)` (`DetailPage::columns_header`). Such a row is the table: bold title, the saved and liked marks after it, artist and album links (D67) |
| `SavedInPlaylists` (the saved mark) | `rating::saved_in(song, cx)` from the index `Ratings` loads; a write to a playlist calls `rating::reindex` (D67) |
| A card the engine names in English (On Repeat, a playlist on this machine: "12 songs") | `model::relabel` as it enters `Library` (`apply_playlists`, `set_local`), the way the web's `api.ts` rewords it; never at draw time (D108) |
| Another scrobbler's export (`importScrobbleFile`) | Core's `scrobble_import` (`read_file`, `Import::merge`); `settings::scrobble_dropped` for a drop on the window, which hands on what is not one (D163) |
| Plays from elsewhere (a Google Takeout) | Core's `takeout` (`read`, `save`), its dialog `ui/takeout.rs`, opened from the stats page; the rows keep an origin of their own (D179) |
| A playlist file (`.m3u`, `.m3u8`) | `playlists::pick_file` / `import_file` (offline, the engine's `m3u`), `is_playlist_file` for a drop; export from the page's ⋮ (`playlists::owner_items`) (D108) |
| A list's sort (`$lib/sort`) | `ui/sort.rs`: `sort::order` for what is ordered here, `persisted`/`stored_exactly` for what YouTube keeps; rows are `Row::Track(place in the list)` built in `order()`, so ticks and removes keep working under a sort |
| Track selection (`trackSelection`, `TrackSelectButton`, `TrackSelectionBar`) | The page is `select::Picking`: that gives it the toggle (`select::toggle_button`), the bar (`select::SelectBar`, drawn by the shell) and Escape (`Shell::stop_selecting`). It keeps a `select::Selection` (by the song's place in the page's list); rows draw their box from `RowOpts.select`, and `on_play` asks `select::ticks` whether the click plays or ticks. Songs drawn as cards get a layer over each card (`search/pick.rs`, `pickable`) (D160). In a narrow column (the queue, `QueueList::select_tools`) the actions take the place of the column's own row of buttons, never `select::bar`: at 320 px that one wraps into three rows over the list. A list that changes under its ticks moves them with `Selection::remap`, fades included. A row takes `Selection::tick(row, above, below, shown)`, which joins ticked neighbours into one shape. Remove is `select::remove_button` (the icon grows into its question), a row of buttons that comes and goes is `select::unfold` |
| Cover `<img>` | `widgets::cover` / `cover_src(song, want_px)` (square art), `thumb(url, px)` for Google sizes, `covers::net_at(url, w, h)` for any other picture off the network (rule 13). Never `img(path)` or `img(url)` (D18, D51) |
| The artist and album under a big cover (`ArtistLine`, `Marquee`) | A `Scroll` of the view's own each: `artists(id, song, px, ..)` and `album(id, name, album_id, px, ..)`. Cut short at rest, a name too long for its box scrolls while the pointer is over it (#957); the player bar's lines scroll by themselves (`Scroll::line`) |
| A cover that changes with the song | `motion::crossfade`, never a bare `img` (D27) |
| Picture filling a box | `detail::backdrop_img` (private to detail.rs: make it `pub(super)` to reuse) or a `room::wash` bake. Never `img().size_full()` with a percentage height (D40) |
| Three-stop gradient | Two two-stop `linear_gradient`s (`detail::fade`); GPUI takes two stops |
| `{#each}` over many items | `list(ListState, ..)` or `uniform_list`; every row's root sets `w_full()` (D20) |
| `<SomeIcon />` (HugeIcons) | `widgets::icon("SomeIcon").size(px(16.)).text_color(c)`; always a colour, an svg inherits none (D40). In kit widgets: `Icon::new(Hi("SomeIcon"))`. Missing: `cd native && node icons.mjs SomeIcon` (after `pnpm install` there), add the name to `icons!` in `front.rs`, commit the svg. `PlayIcon` is drawn 1.2 units right of HugeIcons' own (`nudge` in `icons.mjs`), so it looks centered in a round button: never offset it again at a call site. A name used but never exported draws an empty box with no error; `cargo test` (`every_named_icon_is_exported`) now fails on it. YouTube's explicit mark is not a HugeIcon: `widgets::explicit_mark(px, colour)` draws `icons/ExplicitIcon.svg`, the web's own `ExplicitIcon.svelte`; `DiscordIcon.svg` is the web's filled `DiscordIcon.svelte` too, never re-exported by `icons.mjs` (D77) |
| `focus-visible:ring-*` (a focus ring) | The kit's controls tint a field's border and show a 1 px line on keyboard focus; no halo, ever (D74). A row of a list: `RowOpts.ring` on the one the cursor is on (rule 24) |
| `tabindex`, `onkeydown` on a row, a list walked with the keyboard | `rows::Cursor` in the page and its `stop` drawn beside the list; `detail/cursor.rs` is the example (rule 24, D210) |
| A keyboard shortcut | A `Shortcut` variant in `ui/keys.rs` and its row in the list, never another key listener (D46). The listener may have changed its keys: show `keys::current(..)` or `keys::caps`, never a literal (D175) |
| A system-wide key (`hotkeys.svelte.ts`, `GlobalHotkeysSettings.svelte`) | A `ui::hotkeys::Action`: `fire` runs it through the in-app shortcut's code and the card (`osd.rs`) says what it did; its key lives in `native_hotkeys` unless core's `HotkeyAction` already names it, which never grows (D104) |
| The app's own logo in the app, or a new window | `img(crate::appicon::logo())`, never the bundled picture: the listener may have picked their own (D147). A window that opens calls `crate::appicon::dress(window)` and takes `crate::APP_ID` as its `app_id` |
| `t('key')` | `use crate::i18n::t;` `t("key")` (`tf` for arguments). New keys go in `locales/en.json`; a test holds native to it. A word the kit draws by itself (a field's right-click menu) is an arm in `i18n::KitWords`, not a patch; a sentence the engine writes is listed in en.json's `engine` and goes through `toast::words` where it is drawn (D169); a name the engine stores in English is reworded where it is drawn (`Queue::source_label`) |
| The app's name where it says which app this is (a window title, About, the tray, a notification) | `crate::APP_NAME`; never a literal, never `t()`. The sidebar's wordmark is the brand and stays Limusic (D121) |
| `Intl.DateTimeFormat`, `toLocaleDateString` | `stats::Dates`: chrono's `format_localized` in the app's language, each language's order from a table (D53) |
| `transition-colors` hover on a card or row | The hover layer (rule 3): a card through `cards::surface` (`hover::report_card`, 320 ms light, 700 ms zoom, D69), a row through `hover::report` (150 ms) |
| Hover on something above the page (panel, dialog, tabs) | `motion::hovered(id, \|hover, window, cx\| ..)` fading in place (D26) |
| `in:fade`, `in:fly` (something arriving) | `motion::arrive(id, key, dur, &easing, window, cx)` driving opacity |
| Toggle transitions | `motion::follow(id, on, dur, easing, moves, window, cx)` (0..1, reverses midway) |
| Durations, curves | `motion::fast/normal/slow(cx)` (150/220/320), `motion::HOVER`, `CARD_HOVER`, `CARD_ZOOM`, `CROSSFADE`, `SETTLE`, `POP`, `RISE`; `motion::enter(cx)`, `moving(cx)`, `hover_curve()`, `card_curve()`; colour fades `motion::mix` |
| Settings opened on one row from elsewhere (`openKaraokeSettings`, a storage row's Manage) | `ui::open_settings_on(tab, Some(row title key), ..)` from outside the dialog, or `tab` and `land` set on `Settings` from inside it: it scrolls there and lights the row as a search hit does |
| Fullscreen, or a view that covers the whole window | `theater::set_open`; never `window.toggle_fullscreen()` from a screen (D48) |
| Svelte's `goto`, history | `nav::go(Page::..., cx)`, `nav::back`. A route that carries state in its URL, like `/search?q=..&cat=..`, is an entry of its own: `nav::push_search(SearchRoute { query, cat }, cx)`, whose `SearchPage::restore` runs when Back lands on it |
| `goto('/list?id=..&params=..&title=..')` (a browse grid, See all) | `nav::go(Page::Grid { id, params, title }, cx)` (`cards::see_more` for a shelf), drawn by `ui/grid.rs`: count, filter, sort, grid or list, kept for reopening (D45, D112) |
| `goto('/lyrics-editor')`, a draft opened | `editor::open(Song, cx)` (`Song::playing(&playback)` for the song playing); drafts through `editor::drafts`, `draft_of`, `delete_draft` (D89) |
| `goto('/review')`, a fix before approving | `nav::go(Page::Review, cx)`; the editor on someone else's submission through `editor::open_to_fix(song, Some(review::Fix), cx)`, no draft read or written (D93) |
| Settings opened on Contributing from a notice | `ui::open_contributing(cx)`, deferred so it runs outside the click's update |
| Fetch on mount | `nav::fetch(cx, job, \|this, result, cx\| ..)` from the page's `new` |
| Card or row play | `cards::play_item`, `cards::play_song`, `cards::open_item`; menus `cards::item_menu`, `tracks::track_menu` |
| Starting or queueing songs from a page with a picture | `queue::remember_art(name, picture, cx)` beside `play_tracks`, `play_next` or `add_to_queue`, with the name it passes as `source_name` or `from` (D64) |
| A repeat button | `bar::repeat_step(&repeat)`: icon, next mode, label (D64) |
| A player bar control | Grouped by kind (D72): a mode that stays on is `bar::mode` (primary + dot), a view it opens is `bar::view_chip` in the views' well, anything with an app-wide key wraps in `bar::hint(id, label, Some(keys), el)` (the kit's key chip in the tooltip) |
| A person in a Listen Together room | `face::face(&face, name, side)`, a circle at any size; who added a queued song is `together::adder(song, cx)`, None outside a room (D213) |
| A bundled picture drawn small (128 px in a 14 px box) | Shrink it to the box once and keep it with `covers::bake` under a `Key::Baked` of its own (`face::pic`): the GPU's own shrinking is rough past half the size |
| A setting of the sound the listener shapes by hand (the equalizer) | A dialog from the ⋮ menu, ticked while on, like the effects (D72). Its graph is `equalizer/graph.rs` for the sums (tested without a window) and one canvas in `equalizer.rs` that takes the mouse, the wheel and a finger; the change is heard while it is made: `AppState::set_equalizer(eq, false)` during a drag, one call in flight at a time, `true` at its end (D150) |
| Something that runs for a while and ends by itself (the sleep timer) | Its entry is in the ⋮ menu, ticked while it runs, and the bar shows a pill only then (`sleep::pill`), over the song's length and out of the flow; its panel is one view (`sleep::Panel`), in a dialog from the menu and in a popover from the pill (D145) |
| The sidebar's width in a page's sums (240 before D73) | `sidebar::width(window)`, or `sidebar::width_in(w)` from a window width: 64 on the rail (D73) |
| A list in the sidebar the listener can put in order | A key in `sidebar/own.rs`, sorted by `arrange`, its rows named by `spot` (D200) |
| Something new that keeps or sends what plays | `Db::private_session()` first (D202) |
| Something new in the sidebar: a link, a section, a button | A `Link` or a row of `TOOLS` in `sidebar/layout.rs`, or a `Part`, drawn only while `arranged.shows(key)`: Customize layout lists it by itself (D138) |
| Things in a row or a column that glide when their order changes | `customize::Glide`: `start` before the change, `step` once a frame, `place(key, to, e)` for each (D157) |
| A dialog whose changes show in the window behind it | `Dialog::overlay_dim(0.35)` (a kit patch): the usual dim is 80% black (D138) |
| Songs dragged somewhere (`draggable` rows) | `tracks::track_row` is a drag source of `sidebar::Dragged`; a target takes that type with `drag_over` and `on_drop` (D73); read `Dragged::songs`, which is every ticked song when a ticked row is dragged (D137) |
| Rows dragged into another order in a `list` (`lib/reorder.ts`) | `detail/reorder.rs`: `Held` names the rows and the slot, `slot_at` reads it off the list, `pull_list` scrolls at the edges on a timer, `touch_layer` takes a pen's or a finger's drag (D137) |
| The Now playing pill, a scroll that glides to a row | `queue::now_pill` for the pill; `glide_to` in `detail/playing.rs` for a `list`, `glide_from` in `queue.rs` for where it starts (D47, D137) |
| Something that needs every page of a long playlist first (`loadAll`) | `DetailPage::once_loaded` with a `Then` (D137) |
| A card filed in a folder, a folder's page | `folders::menu_entry` in a card's menu (cards' and the sidebar's carry it), `folders::move_to`, `nav::go(Page::Folder(id))` (D124). A folder is drawn by `folders::art` (its own picture, else its glyph, never a cover from inside, D127); songs filed in one are a `tracks::track_row` part; a page's card that drags into folders is `cards::grid_card` or `cards::list_row` in a wrapper with `on_drag(sidebar::Moved)`, as `folders::dragged` (D126) |
| Add to shortcuts (`addPick`, `ShortcutPicker`) | `shortcuts::menu_entry(menu, item, cx)` (cards' and tracks' menus carry it); `shortcuts::open_picker` (D100) |
| A song or card from an AI artist ("Hide AI-generated music", native only) | `ai::badge` beside the explicit mark; a list that folds them (search, another's playlist) checks `ai::stale` in `render`, drops rows with `ai::fold` and ends on `ai::fold_line`. The listener's own lists only badge (D128) |
| A menu (`TrackMenu`, `ItemMenu`) | `tracks::track_menu(menu, song, From, window, cx)`, `cards::item_menu(menu, item, window, cx)`: a strip of quick actions on top, then groups (D58). Quick actions in a new menu are a `PopupMenuItem::Strip` of `StripButton`s, never a row of kit buttons in an element item |

## 4. Rules that bite every screen

1. **A page is one view; nothing inside it is cached** (D42). It is a `list` of a `Row` enum built
   in `layout()`, so it builds only the rows on screen (D26). Scroll cost is what each visible row
   builds: cut elements per row, never add a cached sub-view. A region worth caching is a sibling
   the shell draws.
2. **An animation redraws every view above it** (D23). So nothing in a page animates on the
   pointer, and anything that animates continuously is its own small view the shell draws beside
   or above the page, never inside it (D30, D44). Every frame repaints the whole window on the
   GPU, so a slow, long motion (a marquee, a drift) asks for its next frame when it has moved a
   layout pixel or at a fixed tick, never `request_animation_frame` for as long as it runs (D102).
   What moves while a song plays steps on `model::Beat`, in the seek bar's frames, with no timer of
   its own (D199).
3. **Card and row hovers go through the hover layer** (D24, D25): the surface calls
   `hover::report(el, key, draw)` and draws its face at rest from the same function that draws the
   lit copy. The resting surface holds no kit control and no `.hover()` style. Its margin goes on
   the page's face only, never in that function: the copy fills the face's bounds, which leave the
   margin out, so it would land offset by the margin (Stats, 2026-12-09). Its border is an
   absolute `inset_0().border_1()` overlay drawn last, never on its root: the bounds the layer reads
   sit inside a root border, and the copy landed a pixel in on every side, jumping as it came and
   went (an artist's radio row, D71). A ⋯ on it is
   `hover::menu_spot`. A surface that must stay lit while something loads uses `hover::hold`.
   The lit copy follows the page's newest draw of its surface a frame after the page redraws
   it (a row ticked under the pointer), so a surface whose look changes needs nothing of its own.
   The view holding the `list` calls `hover::follow_list(&self.list)` in its `render` (D85), or
   gpui-fast moves the scrolled rows without laying them out and the lit copy stays behind (or
   blinks and zooms in again on every wheel step).
4. **A page painting a picture under hover surfaces pushes it to `hover::BACKDROP`** in paint, as
   `(picture, where it is stretched, the clip it is drawn in)`, and
   copied faces honour `hover::under()` (D32, D41).
   A page whose sticky header runs over an unclipped list reports the band with `hover::cover`.
5. **Hover motion is fade, colour or in-picture zoom only** (D25). GPUI snaps every quad to whole
   pixels, so travel under about 8px steps visibly. Zoom a picture inside its frame with
   `widgets::zoomed_cover`; scale an icon with a soft raster (`soft/icons/X.svg`, D28).
6. **Something revealed on hover fades by opacity**; an interactive one is never `invisible()`,
   which kills its listeners (D29). `motion::reveal` is for non-interactive things only. An element
   styled by `group_hover` has an `.id()`.
7. **A view notifies only when what it draws changed** (D27). An observer that notifies on every
   playback tick redraws its view four times a second. A text field that stays on screen outside a
   page goes in a cached view (`AnyView::cached`): it changes its own state as it draws, so uncached
   it is built again on every frame anything moves. Nothing `render` calls parses a file or a
   stylesheet: read it once and keep it (D144).
8. **No literal colours, strings or other icon sets** (D7). Tokens from the theme, words from
   `t()`, icons from HugeIcons through `icons.mjs`. A kit control that looks off is fixed once in
   `theme::apply`'s config, never per screen (D11).
9. **A sideways row sizes from the window** (`detail::page_width`), not its last bounds (D32, D73).
   What is placed against the window itself takes `page_size(window)`, never `viewport_size()`: where
   the app draws its own frame (KDE, GNOME) that counts the 20 px of shadow around it too (#1075).
   The shell keeps a page clear of the open side panels, so a page never counts a panel's width itself,
   and can be as little as 440 px wide (D206).
10. **An absolutely placed canvas that is not its parent's first child sets `top_0().left_0()`**,
    or it lands below the content (D32).
11. **Every web layout of the same thing is a question**: the new and classic player layouts,
    tabbed and untabbed, theater mode, the mini player. Say in the PR what each got.
12. **A control floating over content is a solid `div` in an `.occlude()`** (D47): opaque
    `Hsla { a: 1., ..theme.popover }` fill, the accent wash blended over it, never a kit Button's
    custom `hover`/`active` (they replace the fill, and the accent is see-through).
   Over a page with hover surfaces it is its own small view the shell draws above the hover
   layer (`home::BackToTop`, `select::SelectBar`): inside the page, a lit copy under it covers it.
13. **Every picture loads through the cover cache, for the box it is drawn in** (D51, D136):
    `cover`, `cover_for(song, want, w, h)`, `covers::net_at(url, w, h)`, or `motion::resolve` on one
    of those for one painted in a canvas, called in each render that paints it. It is decoded no
    bigger than that box needs, so pass the size drawn, and twice it for a picture that zooms.
    `cover_src` and `covers::net` keep the whole picture, 1.2 MB of RAM and as much video memory
    for a 544 px cover: only for one drawn at about its own size. The cache
    frees the texture and the decoded picture of what no frame drew, so a cover kept from an
    earlier render and painted again is either kept as an `Arc` on purpose (a crossfade) or a bug.
    A picture that is missing (404) is asked for once more at 400 px and then given up; any other failure is
    tried again once (`covers::missing`, #729).
14. **A load that mixes a network half with local data catches that error where it happens.**
    `?` on the network half throws the local half away with it (`pages::library`'s playlists and
    the SQLite playlists in the same call), and a failed refresh never replaces what is on screen:
    the last good lists and their own `error` field stay, with a retry (`Library::load_extras`).
15. **Every screen you build or change gets subtle motion wherever it earns a place** (D70).
    Look at each moment: something arriving or leaving, a state flipping, a number or picture
    changing, a press. Where one would feel better moving, animate it with the `motion` helpers at
    their existing durations and curves (section 3), never a new timing. Subtle always: one quiet
    effect per moment, nothing that bounces, loops for attention or makes the user wait. Rules 2,
    5, 6 and 7 and the frame probe still win: an effect they rule out is reshaped (a fade instead
    of travel, its own small view the shell draws) before it is dropped, and its cost goes in the
    lessons. The PR lists what was animated and what was left still on purpose.
16. **The player bar's card floats over the page** (D72), clear of a right-hand column when
    there is room (D80), or sits docked under it (D201): use the functions below and both are
    right. A scrolling page or view leaves
    `super::bar_h()` under its last row (`.pb(px(super::bar_h()))` on its `list`; a `uniform_list`
    takes an empty last row instead), and anything floating at the page's foot sits
    `super::foot(cx)` higher, which is 0 while nothing plays; what is placed against the window
    itself, `super::window_foot(cx)`. A panel or column at the window's
    side runs to its foot, under the card, and pads its content by `bar::under_card(x0, x1, ..)`,
    which is `bar_h()` only where the card is over it. A new column at the window's right goes in
    `now::beside` so the card keeps clear of it.
17. **State a view draws changes through `update`, never in place behind `read`** (D81). The
    engine is gpui-fast: a view whose inputs did not change is drawn from the last frame, and it
    sees an entity change only through `entity.update(..)` with a notify. A `RefCell` or `Cell`
    reached through `read(cx)` and changed in place leaves the screen showing the old state until
    a hover or scroll redraws it. gpui-fast's scroll layers are off (D144); `GPUI_SCROLL_LAYERS=1`
    turns them on for a run.
18. **Every translated word has somewhere to go when it runs long.** GPUI takes a text's minimum
    width as its whole line, not the web's longest word (`fast/layout.rs` measures min-content
    unwrapped), so text beside anything in a flex row never shrinks: it runs under the control
    next to it or out of its box. Give the text's div `min_w_0()`, then decide: it wraps (a
    title or a sentence: `min_w_0()` alone, or `flex_1().min_w_0()` to take the room left),
    it is cut (a one-line label: `truncate()`), or the row wraps (chips, buttons side by side:
    `flex_wrap()`). A centred column (`items_center`) sizes children to their line: give long
    text `w_full()`. Check a new screen in a long language: Portuguese and Ukrainian run about
    twice the English (`Listas de reprodução`, `Списки відтворення`), and the app ships 27.
    The same row has three more traps, each seen in a shipped screen:
    - A button, toggle or badge beside text gets `flex_none()`, or the text squeezes it and its
      label runs out of the button.
    - A field in a row (an `Input` and its Save) sits in a `flex_1().min_w_0()` div: the input's
      own width does not give way.
    - Cards that should match go in `grid().grid_cols(n)`, never in a row of `flex_1()` children
      with different text: each grows by its content, so the one with the longest line comes out
      wider than the others. Their buttons align with a `flex_1()` spacer above them.
19. **A page fits the smallest window, 640 by 620.** Read the room from the window
    (`detail::page_width`) and drop what can go first: labels from icon buttons
    (the label becomes the tooltip), a side panel, a progress figure. A page whose parts share its
    height (a stage that grows, panels under it) scrolls instead of cutting off the bottom one: the
    column `overflow_y_scroll()`, the group inside it `flex_auto().flex_shrink_0()`, the part that
    grows `flex_1()` with a `min_h`. Check both ends: the window full size and at its minimum.
20. **A pen or a finger is a touch, not a mouse** (D94). On Windows a pen or finger drag scrolls
    whatever is under it, and a tap clicks. GPUI's `on_drag` and `on_mouse_move` never see that
    drag: one that must also work by pen or finger listens for `TouchDragEvent` and claims it at
    `Started` with `window.prevent_default()`, as gpui-base's slider does. A wheel handler that
    is not a scroll (the volume) returns early on `ScrollSource::Touch`, which a touchpad's flick
    running on carries too (D196). Every drag must work by pen or finger too (D107): a new drag is not done until it does.
21. **The window has a zoom; lay out in its own pixels** (D103). `page_size(window)`, positions and
    `resize` are already zoomed: never size a layout from `window.bounds().size`, which is the
    window on screen. A new window grows its `WindowOptions` size by `zoom::drawn` and calls
    `set_zoom` when it opens (the mini player does). Check a new screen at a zoom above and below
    100% too: a fixed `px` height that relied on the window's real size shows it first. Things that
    fill a width exactly go in `grid().grid_cols(n)`, never `flex_wrap()`: at 90% their sizes round to
    a pixel more than the width and the last one drops to a row of its own (#1025).
22. **A list of the library's playlists, the recents or Home's feed drops what `model::hidden`
    names** (D123): Liked Music and On Repeat once Settings hides them. `home::recents` already
    does; a list read once and kept compares `model::hiding()` in its library observer and reads
    again when it flips (the Library page's `read_heard`).
23. **Delete, remove and clear look like it, quietly** (D125). A menu entry that deletes, takes
    something out of its list or clears the listener's work is `PopupMenuItem::danger(true)`; a
    labelled button is `.custom(widgets::danger(cx))` (among outline buttons, `.danger().outline()`);
    a bin or cross on every row is `.custom(widgets::danger_icon(muted, cx))`, red only under the
    pointer. The step that commits stays the filled `.danger()`. The off half of a toggle (unlike,
    Remove from shortcuts), Remove from queue in a song's menu and clearing a field or the selection
    stay as they are. A song's menu has one red entry at most: the one that loses something kept.

24. **A list is one tab stop, and the keyboard moves a cursor in it** (D210). The page keeps a
    `rows::Cursor` and draws its `stop` beside the list, never in it; no row gets a focus handle, or a
    long list would keep the focused row built wherever it scrolls. Only a playlist's page has it so
    far (`detail/cursor.rs`); the look is agreed there before the next page takes it.
    - **What takes focus:** the kit's buttons, fields and selects by themselves, and each list once. Not
      a hover-only control (a row's thumbs, its ⋯, its links): the row's menu has them all. Tab goes
      in the order things are drawn. With nothing focused, Tab starts at the page's list, and Shift+Tab
      from there goes to the page's buttons.
    - **Where it lands:** the row it left, if that still shows, else the first whole row in view. Never
      a scroll to somewhere else.
    - **The ring** is the kit's focus line: 1 px of `theme.ring` inside the row's edge, no halo, no
      fill. Only while the last input was a key, so a click or a moved mouse shows none. It is drawn by
      the row's face, so the lit copy has it too.
    - **Keys in a list:** Up and Down a row, Page Up and Page Down a view of rows, Home and End the first
      and the last (Home shows the page's header too). They stop at the ends. An arrow scrolls at once
      and only as far as shows the whole row; the others glide. Enter does what a click does (in select
      mode it ticks), once however long it is held. The menu key or Shift+F10 opens the row's menu.
      Esc closes what is open first (a panel, select mode), then lets go of the list.
    - **What is not the list's:** Space plays and pauses and Left and Right seek wherever the focus is.
      Up and Down are the volume again once the list lets go, and while the player view covers it.
      In a text field none of this happens: a field has its own focus and the list's keys are bound to
      the list's `key_context`.
    - **A menu** opens with nothing picked: Down takes the first entry, Up the last, and they go round.
      Left and Right walk the strip on top. Enter runs an entry or goes into a submenu, as does the
      arrow that points at it; the other arrow comes back out. Esc closes all of it. **A dropdown**
      opens with Enter on its button and is walked the same way.
    - **Where focus goes after:** back to what had it when the menu, dropdown or dialog opened, a dialog
      opened from a menu included. The cursor goes with its row through a sort or a filter; when the row
      is taken out, or moved by its menu, the cursor stays in place on the next one. When what had the
      focus is gone, the shell has it (`on_focus_lost`), never nothing.

## 5. Recipe: porting a page

1. Read the Svelte route and its components; list the regions, their states (loading, empty,
   error, signed out), every hover and transition, and what you will improve.
2. Add the strings to `en.json`, the icons through `icons.mjs`, a skeleton shape if new.
3. Page struct: `state`, data `Option`s, `loading`, `error`, `rows: Vec<Row>`, `list: ListState`,
   a `ScrollHandle` per shelf, `_subs`. `layout()` rebuilds `rows` from the data and the column
   count; `render` recomputes `cols` from the window and calls it on a change (Search does).
4. `row(ix)` matches the `Row` and builds that one row, `w_full()`, with section-3 helpers.
5. Wire the route: a `Page` variant in `ui/nav.rs`, the view in `Shell` (`ui/mod.rs`), its list
   in `page_list` there for the scrollbar (D148).
6. Build: `cd native && cargo build 2>&1 | tail -20`. Look at it yourself: one cropped capture of
   the screen and the Tauri one (D21), not the whole window.
7. Probe every hover surface and the scroll: run with `LIMUSIC_FRAME_PROBE=1` and read the frame
   times it logs. A page past about 4-5 ms a frame needs fewer elements per row.

## 6. Done means

- Compared side by side with the Tauri screen: spacing, type, hover and press states,
  transitions, loading, empty and error states. Every visible difference named in the PR,
  each either fixed or argued as an improvement (D14, D39).
- No hardcoded colour, string, `Button::new`, `img(path)`, `img(url)`, `Tab::icon()`, `invisible()`
  on a control, or uncoloured `icon(..)`.
- Hover surfaces and scroll probed, numbers in the PR.
- Motion looked at moment by moment (rule 15): what was added, and what was left still and why.
- Section 7 is done: anything you learned is written down before you stop.

## 7. Write down what you learned (in the same PR)

The next person starts with only these files. Whatever cost you a wrong turn, they pay again
unless it is written here. Before you open the PR, ask: did I find a cheaper way, a trap, a number, or a
place where this file was wrong? If yes, write it in the same session, where it belongs:

| What you found | Where it goes |
|---|---|
| This file was wrong or missing a helper | Fix section 3 or 4 directly |
| A decision that binds every later screen (a convention, an architecture rule, a maintainer's call) | A D entry in DECISIONS.md **and** its line in section 3 or 4 |
| A smaller finding: a cheaper way to draw something, less CPU or memory, a GPUI or kit trap in our pinned version, what an effect measured | One entry in the lessons below |

A lesson is one to three lines: what to do, why, the number if measured, and where it came from
(D entry or log date). Say what to do, not the story. When a lesson turns out to bind every
screen, move it into section 4 and delete it here. A lesson proved wrong is deleted, not kept.
Keep this list under about 40 entries: past that, fold the related ones into rules.

The PR says what was written down; "nothing new" is a valid answer only when it is true.

### Lessons

- **`line_clamp` on text that can hold a line break needs `text_ellipsis()` with it.** Alone,
  the pinned clamp counts wraps across the whole text, so every paragraph after the first is drawn
  unwrapped past its box, and the wrap cache ignores the clamp, so lifting it shows the same cut
  lines. With the ellipsis the text is cut to the lines first (comments' Show more, 2026-12-20).
- **A list whose rows can reorder or arrive mid-page diffs its rows, never resets.** Keep the rows
  as an enum with an identity (`home::Row`), build the new list, and splice only the run between
  the first and the last row that differ: the rest keep their measured heights, and gpui-fast's
  splice keeps the reader's row in place when rows land above it (D110, Home).
- **The first native build is cold: about 30 minutes and 7 GB.** `native/.cargo/config.toml`
  builds into `../target`, the same folder as the Tauri app. Start it early.
- **Probe frame times: skip the first 3-4 frames after the pointer rests.** They run 2-3x slower
  while the CPU clocks up from idle; judge steady frames or a continuous sweep (D26).
- **Every window sets `inactive_frame_interval: None`.** GPUI caps unfocused windows at 30 fps,
  which reads as dropped frames in the lyrics, the video and the mini player (D25, D101).
- **Resource numbers run with `LIMUSIC_FRAME_PROBE` unset.** Its watchdog costs about 2.4% of a
  core at all times (D35). Any new timer loop gets the same look: idle CPU is where it shows.
- **To attribute draw cost, use GPUI's `profiler` feature, not ablation.** Run-to-run noise
  (about 0.5 ms p50) defeats removing parts one at a time (D42).
- **Compare CPU cost in instructions, never in "% of a core".** The clock this box runs a light
  load at swings 0.9-3.8 GHz with whatever else is busy: one music video read 14%, 25% and 39%
  with the same 295 M instructions/s. Count with `perf stat -e instructions:u` (D44 correction).
- **`window.refresh()` makes every view draw again next frame, `AnyView::cached` ones too**, and an
  `on_next_frame` callback runs at the start of the next frame, before it draws. A callback
  registered inside another one therefore runs after that frame has drawn (the cover sweep, D51).
- **What scrolls or slides by itself steps in `motion::each_frame`, never on a timer of a few ms**
  (D198): Windows rounds timers up to 15.6 ms, so an 8 ms loop runs at 64 a second there whatever the
  screen does.
- **After freeing big buffers (frames, GL contexts), call `malloc_trim(0)` on glibc.** Without it
  the process grew about 40 MB per video and never shrank (D44).
- **A menu entry with an icon never draws its tick on the left**, the kit's default side: the icon
  takes the tick's place. A menu mixing the two calls `menu.check_side(Side::Right)` (the player's ⋮
  menu, D145).
- **`.dropdown_menu_with_anchor(..)` returns `DropdownMenuPopover<Button>`**, not `Button`: a
  helper returning it says `impl IntoElement` (2026-12-04).
- **A dialog's title or footer that changes is a small view of its own, observing the dialog's**
  (`equalizer::Part`). The kit builds both only with the window, and `window.refresh()` to get there
  draws every view again, for each step of a drag (D150).
- **Arrow keys on something of ours are key bindings in its `key_context`**, never `on_key_down`: the
  app's shortcuts run ahead of every key handler and leave alone only what a focused control binds
  (`equalizer::init`, `keys::init`).
- **A field's `Blur` comes after the draw that follows it.** A field that shows a value from elsewhere
  while nobody types in it was overwritten by that draw, and what was typed was lost: leave it alone
  from its `Focus` to its `Blur` (`Board::typing`, 2026-12-24).
- **Settings keys are `native_snake_case`, never `a.b`.** A `"search.recent"` literal looks like a
  translation key to `every_key_used_is_in_en_json` and fails it (2026-12-04).
- **Arrows, Enter and Escape in a kit `Input` are its key bindings (`MoveUp`, `MoveDown`, `Enter`,
  `Escape` from `gpui_component::input`), dispatched as actions before any `on_key_down`.** Take
  them first with `capture_action` on a wrapper and `cx.stop_propagation()`. `set_value` emits no
  `InputEvent::Change`, so code that fills the field never reopens a typeahead (2026-12-04).
- **A panel under a field in a list row:** an `absolute().top_full()` child holding
  `deferred(anchored().child(panel))`; deferred draws are not clipped to the list. Its rows act on
  `on_mouse_down`, ahead of the field's blur (2026-12-04, Search typeahead).
- **A tile clips its children to a plain box, not its rounded corners.** Art at a rounded edge is
  either an `img` with its own `rounded_tr/br`, or a baked picture painted with
  `room::stretch_round` at the live radius. Never bake the corner into the picture: it goes stale
  when the roundness setting moves (2026-12-04, mood tiles; paint-time clip 2026-12-14).
- **GPUI cannot turn a picture** (`paint_image` has no transform; only monochrome svgs take a
  `Transformation`). A turning or tilting cover has to be baked on the CPU for every frame it moves,
  about 1 ms for 120 px in the dev build (the mood tiles' records did, until D155).
- **A kit `Popover` trigger must be `Selectable`, so it is a `Button`; its content closure builds
  the view's elements through a `WeakEntity::update`** (Settings selects and the colour picker,
  2026-12-04).
- **A `Popover` whose content must follow a value that changes while it is open builds its rows in
  the closure itself, reading the entity through an `Entity` clone it captured** (`WeakEntity::update`
  renders from a snapshot of the view, fine for a static menu). Clicking a row closes it by clearing
  the view's own `open` field and notifying; nothing in the kit does that for you (2026-12-05, a
  bar popover over a value that moves).
- **A gradient slider (hue, tint) is gpui-base `BaseSlider`/`SliderTrack`/`SliderThumb` over a strip
  baked once with `room::render` into a thread_local `Arc`.** GPUI gradients take two stops;
  `SliderState::set_value` emits no event, so code moving it never loops (`appearance::strip_slider`).
- **A debounced save is a detached `cx.spawn` checking a generation counter, never a stored `Task`**:
  the stored one dropped with the dialog and lost the last edit (Settings fonts, Discord name).
- **Flex children shrink by default.** A heading or pill row in a short column clipped; give fixed
  content `flex_none()` (Appearance preview, 2026-12-04).
- **Scroll-to-row: each row records its bounds in `on_prepaint`, then the view scrolls to it next
  frame, and gives up when the row is not drawn** (it redrew forever otherwise; settings search).
- **A dialog's Escape arrives as `gpui_base::actions::Cancel`, or `gpui_component::input::Escape`
  inside a field**: `capture_action` both to close a popup before the dialog (Settings `escape`).
- **A handler that needs the `Window` subscribes with `cx.subscribe_in(&entity, window, ..)`**; plain
  `subscribe` gives none (Settings sliders and fields).
- **Search marks are `StyledText::with_highlights`** over the row title, never a split into spans.
- **A web icon built in `shuffleIcons.ts` (dynamic shuffle, suggested) is not in the
  package, so `icons.mjs` cannot export it**: rebuild it from the same HugeIcons paths with the
  script's attribute rules (`DynamicShuffleIcon.svg`, 2026-12-04).
- **`Keystroke::parse` takes a `&'static str`**: a test building keys with `format!` leaks them
  (`keys.rs` tests).
- **A second window is not wrapped in the kit's `Root`** (D54): on Linux `Root` frames a
  client-decorated window with a shadow and resize edges, which eat a small card. Without it the
  window sets its own rem size (`window.set_rem_size(theme.font_size)`) and font, and has no
  `push_notification` or `open_dialog`: toasts go to the main window. Tooltips need no `Root`.
- **What draws over what is the `deferred` priority**, lowest first: the page (not deferred), a plain
  `deferred` (0), dialogs (10, the newest last), toasts while a dialog is up (99), menus and popovers
  (100), tooltips (200). Something not deferred is under every dialog wherever it sits in the tree:
  toasts were, until 2026-12-23. Defer only while it is needed, a deferred draw makes gpui-fast
  rebuild the views around it.
- **On Wayland a GPUI window is fixed-size only when `is_resizable` is false** (the vendored Linux
  backend, D92): the published one sends the GPU's texture limit as every window's max size, so
  Hyprland and sway tile a small window across half the screen. A fixed-size window floats there
  and drags with `start_window_move`. A layer surface (`WindowKind::LayerShell`) cannot be dragged
  smoothly: Hyprland slides it on every margin change (mini player, 2026-12-09, 2026-12-16).
- **Windows 11 outlines every top-level window in a one-pixel border**, a `PopUp` included, which
  frames the transparent corners around a card that rounds itself. Set `DWMWA_BORDER_COLOR` to
  `DWMWA_COLOR_NONE` on the window (`no_border` in the mini player, 2026-12-16).
- **An `img` sized on both sides still takes its file's aspect ratio** when none is set, and the
  layout's automatic minimum grows the box from it: a 4:3 cover in a 314x180 box was 235px tall,
  its bottom corners below the window and drawn square. Give a picture whose box is not its file's
  shape `.aspect_ratio(w / h)` of the box (mini player, 2026-12-09).
- **Maintainer, 2026-12-04: a web hover animation is carried over, not dropped under D25.** Find where
  it can move without the page redrawing (the hover copy, a baked picture) before naming it as
  not copied.
- **GPUI places an absolute child from its parent's outer edge (border included) and paints the
  parent's border under its children.** A picture at a bordered tile's edge covers the border:
  draw the border last as its own absolute `size_full().rounded(r).border_1()` overlay, and give
  edge pictures the tile's outer radius (mood tiles, maintainer's recording 2026-12-04).
- **A first load that replaces a page's only row resets the list, never splices.** `splice` keeps
  the item at the top in view; when that was the lone skeleton row, it is now the last row and the
  page opens at its end (History, 2026-12-04). Keep a row above it (Library's Head) or reset.
- **A sticky heading over a `list`:** clip the list below it without moving it: a wrapper
  `absolute().top(h).bottom_0().overflow_hidden()` holding the list at `absolute().top(-h).bottom_0()`,
  the heading drawn over the top `h`. Hitboxes honour the content mask, so rows and hover copies stay
  out of it; forward `on_scroll` on the heading to `ListState::scroll_by`. The list notifies its view
  on scroll, so `render` reads `logical_scroll_top()` (`history.rs`, 2026-12-04).
- **A page whose own sticky header paints over its list that is not clipped below it reports the
  band with `hover::cover` (prepaint of the overlay), and calls `hover::uncover` in render.** The
  list's content mask reaches under the header (the list is `size_full`), so a lit copy of a card
  scrolling up under it drew over the header: the hover layer draws above the page (`hover.rs`,
  Home and Search, 2026-12-05).
- **A surface's resting face and its hover copy draw a picture the same way.** An `img` at rest
  and a canvas `paint_image` in the copy cropped a non-square cover differently, a visible jump on
  every hover; both now paint through one canvas at zoom 1 and 1.06 (`search::tile`, 2026-12-04).
- **`percentage()` panics outside 0..=1 in a debug build** (a `debug_assert`): a turn backwards
  (a chevron folding to the left) is `Transformation::rotate(radians(-x))` (sidebar, D73).
- **A row with `on_drag` loses a click that moves more than 2 px.** GPUI starts the drag at
  `DRAG_THRESHOLD` (2 px) and drops the pending click; every track row is draggable since D73,
  so a sloppy click on one starts a drag instead of playing. Raise it only by owning the gesture.
- **Drag and drop: one `on_drag_move::<T>` on the list's wrapper, not one per row.** GPUI calls
  every `on_drag_move` listener for the dragged type in the capture phase, hovered or not, with that
  element's bounds; compute the slot from the pointer and the scroll offset. `on_drop` fires on the
  wrapper; `on_mouse_up_out` clears a drag let go elsewhere (queue reorder, 2026-12-04).
- **A view that takes some dropped files passes the rest to `files_dropped` (`ui/mod.rs`).** GPUI takes the
  drag away at the first `on_drop` of its type under the pointer, before it asks `can_drop`: refused
  there, a drop never reaches the window's own handler (a CSV on the lyrics, D159). `drag_over` gets the
  paths, so the wash can show for the files the view takes and no others.
- **A drag view is drawn at the dragged element's corner, kept where the pointer took it.** GPUI
  places it at pointer minus the grab offset (`on_drag`'s second argument), so a small card from a
  wide row hung far left of the pointer when the row was taken past its title. Root the view in an
  empty `div` and place the card `absolute()` at the grab offset (`queue::Ghost`, 2026-12-14).
- **An effect across a drop (a cover flying into a target) is a `canvas` on the target that paints
  in window coordinates.** `on_drop` gives no bounds; keep `window.mouse_position()` from it and let
  the canvas read its own bounds in paint (`sidebar::Landing`, 2026-12-14).
- **A sideways row of hover surfaces is never an `overflow_x_scroll` div.** gpui-fast makes a div
  scrolled two frames running a scroll layer: inside it the content mask is the strip it paints
  (two viewports past each side), so a lit copy ran over the sidebar, and frames that moved its
  last paint showed slots a row built only for its viewport as blank. Use `overflow_x_hidden()`,
  `track_scroll` and an `on_scroll` that calls `set_offset` and notifies the page (`cards::shelf`,
  tester report 2026-12-16).
- **Scrolling a list notifies the view that owns it, cached or not**, so scroll-derived state (a
  "Now playing" pill) can be computed in `render` from the scroll handle (queue, 2026-12-04).
- **A `list` does take bottom padding, as room after its last row.** It renders rows through
  its whole box and adds `padding.bottom` to the scroll height, so `.pb(..)` leaves no empty band
  while scrolling, unlike `uniform_list` below (pages under the floating bar, D72).
- **No bottom padding on a `uniform_list`.** It draws rows only down to its padded bounds, so
  `pb_*` leaves an empty band at the bottom while scrolling. Room at the end is one extra empty row
  (queue pill, 2026-12-04).
- **`scroll_to_item` lands at the next layout**, so a render right after it still sees the old
  offset (the queue pill stayed after its click). To act on the new position in the same frame,
  set `base_handle.set_offset` yourself (`QueueList::to_playing`, 2026-12-04).
- **`scroll_to_item` is non-strict: a row already anywhere on screen does not move.** Re-placing a
  reopened panel that way kept its stale offset. `scroll_to_item_strict(ix, ScrollStrategy::Top)`
  always lands it, at the next prepaint, so a `render` that sets it this frame scrolls this frame
  and a cached view needs a `cx.notify()` (queue, 2026-12-05).
- **A scroll glide in a cached view: step it from `render`.** Set the offset on the scroll handle
  before the list lays out and call `window.request_animation_frame()`; end it when the handle's
  offset is no longer what the last frame set (the wheel took over). `QueueList::step_glide`
  (2026-12-04).
- **GPUI here cannot hide the pointer on a timer.** `CursorStyle` has no `None` and
  `hide_cursor_until_mouse_moves` is platform-private (only typing triggers it). Say so where the
  web hides it (theater's calm, 2026-12-04).
- **`cx.notify()` on a `Context<T>` takes no id; to notify another view by `EntityId`, call
  `gpui::App::notify(cx, id)`** (deref coercion does the rest). `room::Room` notifies the stage
  that draws its glow this way (D48).
- **`cargo fmt -- <file>` follows that file's `mod` lines.** Formatting `ui/mod.rs` rewrites every
  child module: `git checkout` what you did not touch before committing (2026-12-04).
- **A text effect GPUI lacks (a sweep, a letter that grows, a text shadow) is painted over one
  `StyledText`, never built from split spans.** Lay the text out once; a canvas reads its
  `TextLayout` (`line_layouts()`, glyph positions) and calls `paint_glyph` at the same pen
  positions inside `with_content_mask` columns. Quantize any animated font size to 1/20 px: the
  glyph atlas never drops a size (`lyrics/sweep.rs`, 2026-12-04).
- **A face that has no glyph draws no outline: cut a crest, a halo or any other outline from the
  bundled face that has the character.** Oxanium, Outfit, DM Sans and Google Sans carry no
  Cyrillic, so a heading set to one of them left every cresting Cyrillic letter clear with nothing
  painted over it, though the text itself drew it from a fallback: the line read "лы" alone under
  it. `theme::outline_face` takes the letter and falls back to a face that draws it, and
  `paint_over` paints the glyph itself when no outline is found (`lyrics/sweep.rs`, 2026-12-05).
  A font the listener loaded, or a system one, has no bundled outline at all: `outline_face` says None
  and the text's own glyph is moved instead. Cut from a bundled face, every held note changed font
  while it was sung (2026-12-26).
- **What sits beside a panel with round corners runs on under it.** Ending where the panel starts leaves the
  page's plain colour in each corner: the player's light goes a corner's width under Material You's side
  panel and only its content stops before it (`np_under`, #1001).
- **A layer over the whole window ends at the window's frame, not at `viewport_size()`.** On a Wayland
  desktop that lets the app draw its own frame (GNOME) the surface has a clear margin around the window for
  the shadow, so a dim over the surface grays the desktop beside the window (#1048). Inset it by
  `gpui_component::window_paddings`, round it by `window_corner_radii`. Hyprland, X11, Windows and macOS have
  no such margin and never show the mistake.
- **To leave a span of a `StyledText` blank, highlight it with `fade_out: Some(1.)`, never a
  transparent colour.** `TextStyle::highlight` blends the highlight's colour over the text's, and a
  fully transparent one blends to no change: the span drew in the text's colour under whatever
  was painted over it (a lit copy of every cresting letter, the lyrics' third rejection).
- **Text that moves is `Window::paint_glyph_moved`** (vendored, D151): the atlas' own glyph with a scale
  and a shift in device pixels, placed by the GPU at fractions of a pixel. It costs what a glyph at rest
  costs and works in every font and script. Leave the word clear in its `StyledText` and paint it over.
- **Text that moves (a letter lifting, growing) is its outline as an SVG through `paint_svg` with a
  `TransformationMatrix`** (`unit().translate(t).scale(s)` maps a device point p to t + s p).
  The GPU places it by fractions of a pixel; a glyph's baseline snaps to whole pixels, so a lift
  steps. The piece's box at rest must already cover where it moves: GPUI culls it on its
  untransformed bounds against the clip.
- **A glow or text shadow is a picture, not a mask.** Monochrome sprites (glyphs, `paint_svg`) get
  GPUI's text contrast and gamma boost, which roughly doubles a soft edge: a blurred-outline mask
  glowed twice as strong as the web's `text-shadow`. Bake it with resvg (`feFlood` +
  `feComposite in` over the blurred alpha) via `svg_renderer().render_single_frame(svg, sf /
  SMOOTH_SVG_SCALE_FACTOR)`, draw it with `paint_image`, cache the `Arc` for good.
- **A soft text shadow without a bake: a `BoxShadow` on the block the words take.** GPUI's shadow
  fills under its box as well as round it, so a 14 px blur on a transparent text block, sized to
  its words (`items_start` on the parent), is a dark halo under them; a glyph-shaped glow still
  needs the bake above (artist cards, D71).
- **A halo is made once at one size and scaled.** A blurred glyph has no detail to lose, so one picture at
  20 px serves the lyrics, the cover line and every screen scale (`sweep::halo_image`). Blur the glyph's
  own coverage (`Window::glyph_coverage`), not an SVG of its outline: a fallback font's glyph has no
  outline to find. Key pictures by a colour's end value, never the one fading there, or each step of the
  fade bakes a set (D151).
- **`.opacity()` multiplies each primitive's alpha; it is not a group.** Each layer that fades on
  its own (a halo per letter) is its own `div().opacity(t)` holding its canvas.
- **Following a row in a scroller: never move the rows.** `ScrollHandle::bounds_for_item` excludes
  the scroll offset. Set the offset to the target at once and glide each row's inner box back
  from the shift. Moving rows with `top` and correcting for a guessed offset overlapped lines and
  lagged then jumped (lyrics, 6240a71b vs da3359eb).
- **A shelf's row runs in one pitch per unit, and a unit may be more than a card.** A `Grid` runs
  in columns of `GRID_ROWS` songs: its units, spacers and arrows count columns, not items (D61).
  A wider first card broke the pitch and needed its own offset; every `Lead` card is now one
  width (D63).
- **A list row never reads its own `ListState`** (`bounds_for_item`, `logical_scroll_top`): the
  list holds its state mutably borrowed while it builds rows, and the app panics with "RefCell
  already mutably borrowed" on opening the page. A row's size comes from the window (D32;
  `detail::page_width`, D66), never from the list.
- **A `ListState` scroll handler runs while the list holds its state**: a `splice` or `reset`
  from inside it panics the same way. Load the next page from `cx.defer` there (comments,
  2026-12-13; Library's handler only fetches, so it is safe).
- **A list row that fills after the list measured it is re-measured with `splice(ix..ix + 1, 1)`.**
  `ListState` keeps the height it measured: Home's Heavy rotation, read from the database after the
  feed's rows were laid out empty, stayed 0 px tall until spliced (D57).
- **A Settings field that lives as long as the dialog is subscribed in `Settings::new`, never in
  `subscribe_inputs`.** A change of language runs `subscribe_inputs` again over fresh fields; a
  field it does not remake would be subscribed twice and commit twice (backup interval, D97).
- **A field focused in a dialog view's constructor loses the focus to the dialog as it opens.**
  Focus it from `cx.defer_in(window, ..)` instead (Ctrl+K palette, save picker, 2026-12-10).
  In a dialog over a dialog it costs more: the focus goes back to that dead field on closing, and the dialog
  underneath no longer answers Escape (editing a Friends profile, 2026-12-28).
- **With nothing focused inside it, a dialog answers `enter` as its own `Confirm`, which closes it.**
  A dialog whose field is only sometimes there keeps the focus itself when it is not (a
  `track_focus` root, focused from `cx.defer_in` in the constructor so it lands after the dialog
  opens) and captures `gpui_base::actions::Confirm` beside `Enter` (save picker, 2026-12-05).
  With a one-line field focused it closes just the same, after the field's own `PressEnter`: a dialog that asks a server
  first says `.on_ok(|_, _, _| false)` and closes itself on a yes, or a failed answer takes what was typed with it (`friends/profile.rs`, 2026-12-31).
  A step that drops the field it was focused in takes the focus itself, and a capture that routes
  Enter returns without it when a button in the subtree has it: Tab-then-Enter must reach the
  button, not whatever the row above it does (the save picker's duplicates step, 2026-12-05).
- **A queue row flag that changes without moving the row needs its own line in
  `queue_fingerprint`.** `emit_queue` sends `queue-index` with no rows when the fingerprint
  matches, so a flag the panel draws and the fingerprint ignores never reaches it (queue,
  2026-12-05).
- **A switch's key is where the Tauri app keeps it.** One it keeps in the shared SQLite settings
  (`ambient_light`, `music_videos`) is read here under the same name and written the same way
  ("true"/"false"); one it keeps in the webview's localStorage (`appearance.playerAlbum`) is a
  `native_` key of our own (D5). Both are read once into `Panels` (defaults: album and empty click
  on, ambient light off), which every view that honours them observes (2026-12-05).
- **A view that draws a lyrics setting reads the footer's global `lyrics::Prefs` and observes it
  with `observe_global`** (the lyrics tab and the cover line). Read per view from the DB, they
  disagree the moment one footer switch flips; `Prefs` is `Copy`, so `render` reads a snapshot
  (2026-12-05).
- **GPUI draws no scrollbar of its own.** `overflow_y_scroll` only makes the node scrollable and
  reserves `scrollbar_width` (0 by default); a visible bar is the kit's `Scrollbar`, drawn only
  where a `Scrollable` attaches one (`vertical_scrollbar`, `overflow_y_scrollbar`, as Settings
  does). A page's list gets its bar from the shell, named in its `page_list`; a list in a view of
  its own takes `Scrollbar::vertical(&self.list)` as a sibling, which finds its own place (D148). A
  scroller that must show none attaches none, and sets `scrollbar_width(px(0.))` when
  its column should not reserve the gutter either (theater's lyrics, 2026-12-05).
- **`vertical_scrollbar` goes on a box that does not scroll.** Its bar sizes itself to its own layout
  bounds, so hung on the `overflow_y_scroll` box it rides up with the rows and its track ends short
  of the view. Hang it on the still `relative` wrapper around the scroller, or use
  `overflow_y_scrollbar`, which builds that wrapper (Settings, 2026-12-16).
- **`App::write_to_clipboard` reports nothing.** A copy that must say it failed reads the
  clipboard back and compares (`share::copy`): a value that differs means it never landed, and a
  read that returns `None` is not a failure (some platforms never read back).
- **A menu entry that changes what the page on screen lists fetches it again the way F5 does**
  (`nav::block_artist`), deferred: the refresh replaces the page whose menu is still running. The
  shell reaches a menu through `Ui.shell` (block artist, 2026-12-05).
- **A popover trigger that fills its slot sets `trigger_style`, never flex on the trigger.** The
  kit lays the trigger out in a container of its own and anchors the popup to that container, so a
  `Button` stretched with `.flex_1()` inside a row leaves the container at its natural width; pass
  `trigger_style(StyleRefinement::default().flex_1().min_w_0())` (2026-12-05).
- **`room::stretch` draws a texel past each edge of the picture and needs a clip inside it.** Pass
  `page.intersect(&at)`, not the page: otherwise that texel, and its atlas neighbour, shows as a
  line under a header that has scrolled up (Stats, 2026-12-09).
- **Crop a picture with a content mask, never by `paint_image`'s bounds.** Bounds that cut a
  picture off round to whole texels, so a stretched, cropped picture shifts as it moves. Wrap
  `room::stretch(window, at, at, art)` in `with_content_mask` at the crop instead (Home's light,
  2026-12-10).
- **`#[derive(Deserialize)]` borrows any field spelled `&str` or `Option<&str>`,** even with
  `deserialize_with`, which then asks for `'de: 'static` and fails to compile. Spell the type
  through an alias (`type Kind = &'static str;`) and serde leaves it alone (saved Home feed,
  2026-12-10). The `native` crate has no `serde` of its own: read and write with `serde_json::Value`.
- **A refreshed list replaces rows from below the one on screen.** `ListState::splice` moves the
  scroll top to the range's start when the top item falls inside it, so a whole-list swap under a
  reader jumps them; `splice(top + 1..old, new - top - 1)` keeps their row (saved Home feed,
  2026-12-10).
- **An animation that runs only while the window has focus restarts by itself.** A change of
  activation calls `window.refresh()`, so a view that reads `window.is_window_active()` in render
  and stops scheduling ticks when it is false needs no focus listener. A probe window never has
  focus, so a probe that measures such an animation forces it on (Home's light, 2026-12-10).
- **Resume video on window visibility, even without focus.** A Wayland workspace can come back
  without activating the window. Bind the observers on each main window, since the picture
  survives a trip to the tray (`video::watch_window`).
- **A view that ticks under the page costs the shell's redraw per tick, not its own paint.** Home's
  light at ten ticks a second measured about 42M user instructions a second over a still page,
  about 4M a tick, nearly all of it the shell re-rendering above it (D23). Keep such ticks rare and
  gate them on being seen (2026-12-10).
- **A kit `Dialog` draws no buttons from `button_props`** (an `AlertDialog` does). The dialog's view
  draws `widgets::dialog_footer` as its last child and closes with `window.close_dialog` once its
  job answers, through `cx.spawn_in(window, ..)` (New playlist, 2026-12-09).
- **An alert that stays up while its action runs:** `on_ok` returns `false`, and a shared
  `Rc<Cell<bool>>` turns its ok text to Loading; the builder runs again on every draw, so
  `window.refresh()` shows it. `on_cancel` returning `false` refuses Escape meanwhile
  (`playlists::confirm_delete`, 2026-12-09).
- **`prompt_for_paths` takes no file-type filter.** A picker for one kind of file offers every file;
  the engine refuses the wrong kind with its own message (playlist cover, 2026-12-09).
- **An app global that an engine event writes is made with `cx.default_global`, never assumed.**
  `update_global` on a global nobody set panics, and an event (ListenBrainz refusing listens) can
  arrive before the view that would have made it ever opened (`scrobbling::on_event`).
- **A grid of many small cells: `grid().grid_cols(n)` with `aspect_ratio`, and tooltips only on
  cells with something to say.** In a flex row, `flex_1` plus `aspect_ratio` is 0 px tall. Each
  `.id().tooltip()` cell costs prepaint whenever its row draws (the heatmap's 168: 1.5 ms a scroll
  frame), and a tooltip showing or hiding redraws the whole page (8 to 12 ms once on Stats).
- **GPUI text has no letter spacing.** For a spaced-out code (`tracking-[0.3em]`), put each
  character in its own child of a flex row with `gap` at the em fraction (Listen Together's room
  code, 2026-12-09).
- **Reaching the main window from outside it: `AnyWindowHandle`, never the typed
  `WindowHandle<Root>`.** A typed handle's `update` holds the kit `Root` for the whole closure, and
  every kit call that opens a dialog or a notification reads that `Root`: the app panics with
  "cannot read Root while it is already being updated". `AnyWindowHandle::from(handle).update(..)`
  hands over the window without holding it (every toast crashed for a day, 2026-12-09).
- **No crate may turn on zbus's `tokio` feature.** Feature unification switches every zbus user,
  GPUI's portal calls included, onto tokio, and those run on the main thread with no runtime: the
  app panicked a second after launch. Take a D-Bus crate's async-io or blocking feature, and check
  zbus's entry in `Cargo.lock` lists no `tokio` (the tray, D55).
- **Controls on a view that animates every frame are a child view drawn with
  `AnyView::cached`.** The lyrics redraw each frame of a sweep; their footer (two popovers, two
  text fields) is its own entity, so it builds only when it notifies. State several views follow
  (the lyric switches) is a `Global` written by one and watched with `observe_global` (lyrics
  footer, 2026-12-10).
- **A letter drawn a pixel off its neighbours is the font file, not the size.** "WORD bY WORD" at
  10 px and "bLACK" in song titles at 112% scaling were one fault: the per-script subsets
  `fonts.py` merges repeat a few letters, and fontTools' merge swapped each for its unhinted,
  unkerned copy through a `locl` feature. The script now keeps the first subset's letter, and a
  test in `theme.rs` holds the bundled files to it. Any size is even again (2026-12-25).
- **A dialog's `title` and `footer` are built by the `open_dialog` closure, which runs only when
  the window draws.** A footer button that follows the dialog's state (Reset all, off at the
  original sound) stays stale after the view notifies: call `window.refresh()` when what it shows
  changes, never on every tick (`effects.rs`, 2026-12-10).
- **A `motion::follow` or `arrive` id is the window's, not the view's.** A fixed id in a page is
  shared by the next page that draws it: a page opened from one in select mode faded out a bar it
  never had. Put the entity in the id (`select::SelectBar`, 2026-12-10).
- **A dropdown never hangs off `widgets::icon_button`.** It stops the left mouse-down, and the kit
  popover opens on the mouse-down reaching its wrapper: the menu never opened and the click did
  nothing. Build the trigger from `widgets::button` with the same ghost, size and tooltip, and
  `.on_click(|_, _, cx| cx.stop_propagation())`, as the now-playing ⋮ does (queue Clear menu,
  2026-12-10).
- **A link inside a hover surface (an artist in a row) lights in the copy, not on the page.** The
  copy covers the page's element, so a `.hover()` style there never shows, and would redraw the
  page. The live element's `on_hover` records its key and notifies the hover layer; the copy's
  face reads the key and underlines that link (`tracks::link`). Clear the key on click: the page
  goes before the pointer leaves (2026-12-11).
- **A card that opens on a mark in a row is a `hoverable_tooltip` holding a small view.** It stays
  open while the pointer is on it, its links take clicks, and it vanishes with its row. The
  default show delay is 500 ms; set `tooltip_show_delay` (the saved card, 2026-12-11).
- **Darken a cover's colour by scaling its RGB, never by lowering HSL lightness**: a yellow
  taken down in lightness turns olive, and a whole card of it reads as mud. Bake a blur at the
  shape it is drawn at: a square stretched across a wide card smears sideways (D69).
- **Something that must move by less than a pixel a frame (a seek fill) paints the pixel it ends
  in at the share it covers.** GPUI snaps a quad to whole pixels, so a fill sized by layout hops a
  pixel at a time (a 4-minute song on a 300 px bar: once every 0.8 s). In a canvas, paint the
  quad to the next whole pixel at that share's opacity, then the whole pixels over it at full
  (`widgets::range`). A clock that moves it redraws its view by quarter pixels, and at least ten times
  a second (slower, the part pixel steps), at most 30, only while it moves (`bar::coast`, D72).
- **A kit `Button` given `.child(..)` is padded as a labelled button** (10 px a side at the default
  size), even when `.size(px(..))` makes it a square: a 32 px button left its child 12 px, and the
  20 px pause glyph inside drew squashed. Add `.p_0()` (the instance style wins) and `flex_none()`
  on the child; an icon-only button (`.icon(..)`) is not padded (player bar's play, D72).
- **✕ on the main window goes through `close_main`; the tray, a second launch and an MPRIS Raise
  bring it back through `show_main`** (`ui/mod.rs`). Both keep the `Main` global right, which the
  mini player reads too. The app quits only through `cx.quit()` (`QuitMode::Explicit`, D55).
- **A row in a `list`/`uniform_list` page is only as wide as its content** unless it says
  `.w_full()`: the Library header's `justify_between` left New Playlist beside the tabs instead of
  at the right edge.
- **A bake keyed on a theme colour runs again on every song change** while Adapt colors to
  artwork is on (D75): the cover's colour retints the background, card and primary. Keep such a
  bake cheap or on a background thread, and never animate the theme's colours.
- **A field in a tight bar is our own frame around `Input::appearance(false)`** with `h`,
  `line_height` and `text_size` set, the icon and the end controls as flex siblings. The kit's
  sized `Input` forces its own height, padding and a 1.25 rem line under the frame, and the icon
  and text sat off one another in a 28 px pill (titlebar, D77).
- **Something placed from where its neighbours end (a field centred on the window between two
  sides of varying width) measures its slot with `gpui_base::ElementExt::on_prepaint` into a
  `Cell`, and redraws only when the slot moved.** Fold to a smaller form from the slot, never
  from the window width: the sides change with what is switched on (D77). The redraw goes through
  `cx.defer` and the view's own `notify`: during prepaint `window.refresh()` and `notify` schedule
  no frame (gpui-fast ignores both while drawing), and a cached view skips a bare refresh anyway
  (the lyrics footer folds its Translation and Romanized pills this way, D83).
- **A kit `Button` filling a shrinking slot needs `flex_shrink(1.)` and `min_w_0()` on itself as
  well as `trigger_style(.. min_w_0())` on its popover:** our pills are `flex_none`, and the source
  name drew under the pills beside it until both gave way (lyrics footer, D83).
- **`every_key_used_is_in_en_json` reads any string literal shaped like `section.word` as a key,**
  file names too: `include_str!("karaoke.rs")` failed it because `karaoke` is an en.json section.
  Name such a file outside the sections (`settings/vocals.rs`, karaoke, D83). The icon test does
  the same with any literal like `SomethingIcon`: a registry value name (`"DisplayIcon"`) or a
  bundle name (`"limusic.app"`, `limusic` is a section) is built from pieces instead
  (`concat!("Display", "Icon")`, `Path::new("limusic").with_extension("app")`) (D119).
- **A dialog an engine event opens (no window at hand) goes through `Main`'s window as an
  `AnyWindowHandle`, from `cx.defer`; its content view's `on_release` is the one place that sees
  every way it closes** (a button, Esc, a click outside, the job it waited on finishing). A dialog
  that must not close meanwhile reads its state in the `open_dialog` builder (`keyboard`,
  `overlay_closable`, `close_button`) and calls `window.refresh()` when that changes (karaoke
  setup, D83).
- **`theme::alpha` scales a token's own alpha, like Tailwind's `/60`.** Dark `--border` is white
  at 10%; replacing that alpha with 60% drew the title bar rule as a bright grey line.
- **gpui-fast moves a scrolled `list` without prepainting its rows (D81) unless the view that
  holds it read the list's offset in `render`** (D85). Anything that learns where it is in
  prepaint (a `canvas`, `on_prepaint`) then keeps its place from before the scroll: a lit hover
  copy hung about 100 px off its card on Library and Stats, never on Home, whose way back to the
  top reads the offset. Hiding copies on every scroll (`hover::WHEELS`) traded that for a blink and
  a replayed zoom. The fix is the read, `hover::follow_list`; when one page misbehaves and its
  twin does not, compare what their `render` reads before touching the shared code.
- **A synthetic wheel step reaches every scroller: dispatch a `ScrollDelta::Pixels` `ScrollEvent`
  at the pointer from a clock of its own** (`motion::smooth_wheel`, `autoscroll`). Never send one
  with no vertical part: a scroller that only goes up and down and lacks `restrict_scroll_to_axis`
  reads a sideways step as a vertical one. A window-wide gesture listens in the capture phase from a
  `canvas` in a small view the shell draws (middle-click autoscroll, 2026-12-15). A step sent
  somewhere else moves GPUI's idea of the pointer there until the mouse moves: harmless only after
  a key press, whose keyboard modality hides every hover (Page Up and Page Down step at the page's
  middle, `motion::scroll_at`), and never during a drag, whose ghost follows it.
- **`window.start_window_move()` does nothing on Windows** in the pinned GPUI: only macOS and
  Linux implement it. Windows moves a window only from a `WindowControlArea::Drag` hitbox, and its
  hit test counts every hitbox under the pointer, so one over a whole card also takes the presses of
  the controls on it. The mini player posts `WM_SYSCOMMAND` `SC_MOVE | HTCAPTION` itself
  (`mini::start_move`); anything else that moves a window from a press does the same.
- **The keystroke interceptor has no `is_held`:** a held key's repeats arrive as presses. A key that
  must count once per press (the editor's F/J) is armed there and acted on in the shell root's
  `capture_key_down`, which has `is_held`. Never count on a key-up: gpui-fast-windows drops a
  `WM_KEYUP` that arrives while its input callback is busy (D89, 2026-12-18).
- **Dragging part of an element:** `on_drag(value, ..)` on the grip, `on_drag_move::<T>` on the
  container, whose `DragMoveEvent::bounds` are the container's own; `occlude()` on the grips keeps
  the container's `on_mouse_down` (a seek) from firing under them (editor word track, 2026-12-16).
- **A drag that changes what it is measured against feeds back on itself.** The word track's scale
  came from the line's own word times, so pulling an edge rescaled the track under the pointer and
  the word ran away from it. Freeze everything at the press in one struct (`track::Hold`: the
  words as they were, the track's range, the grab offset, the snap distance) and compute every
  step from it, never from the last step; the track refits on release. Take the grab offset in
  `on_mouse_down`: `on_drag`'s constructor runs only after the pointer has gone 2 px
  (`DRAG_THRESHOLD`), so an offset taken there is 2 px off and the word jumps when it lifts.
- **Something that moves every frame on a page** (a playhead) is a small view the shell draws above
  the page, painting at bounds a canvas in the page writes in prepaint (`editor::Playhead`, D89).
- **Follow an engine job through its event's payload, not a status read.** The Spotify update pass
  clears its job right after its last `import-progress` event, so a `status()` call in the handler
  finds nothing; the native side deserializes the `Snapshot` the event carries (2026-12-16).
- **A file drop goes to one `on_drop` only.** The first listener under the pointer takes the drag
  and stops it, and a dialog's overlay hides the shell root beneath it: a dialog that takes drops
  needs its own `on_drop` (2026-12-16, Spotify import).
- **An icon-only `button(..)` with `px_3()` squeezes its icon to a sliver.** Use `icon_button` for
  an icon alone, as rows do for Play and Remove (2026-12-16, Spotify import).
- **A cached view is drawn from last frame around a dirty nested view only if that view is cached
  too.** An uncached child that animates rebuilds every cached view around it, every frame. Give
  it a fixed size and draw it with `AnyView::cached`, or draw the views around it uncached (D95).
  Count renders before trusting a split: a view of its own that still rebuilds its parent saves
  nothing (2026-12-17, frame cost pass).
- **`Playback` is not notified for the position.** Follow the clock with `model::on_tick`; a
  notify there rebuilt the whole window four times a second (D95, 2026-12-17). So a view that
  asks for frames only while the clock is inside a span has to wake itself with a timer at the
  span's start: nothing else draws it then. Background vocals that start after their line sat
  unlit until the next line (`moves::Clock`, 2026-12-20). `Clock` also sleeps between the words of a
  line; its `stale` on each tick catches a seek.
- **Shift turns the wheel into a sideways scroll in GPUI's Windows, X11 and Wayland backends:**
  the travel arrives in `delta.x` and `delta.y` is 0, so a wheel handler that reads only `y` does
  nothing while Shift is held. AppKit keeps it vertical. Read the axis the travel is on, as
  `bar::wheel_travel` does (2026-12-17, fine volume step).
- **Children that change places glide when the layout is yours: place them `absolute()` from the
  grid's own sums and keep last frame's positions in a `thread_local`.** On a change, copy them as
  each child's start and lerp to the new place over `motion::normal` (the web's `animate:flip`);
  a child with no start fades in. GPUI has no layout transition, and a measured flex grid gives no
  start to glide from (`shortcuts::glide_now`, D100).
- **A typed `WindowHandle<V>`'s `update` holds its root view `V` for the whole closure**, not only
  the kit `Root`: updating that view's entity inside it panics with "already being updated". Ask
  whether the window is alive through `AnyWindowHandle::from(h).update(..)`, then update the entity
  outside (`osd::show`, a second hotkey press while the card was up, D104).
- **A portal call from outside a sandbox needs its own zbus connection when the portal must know
  the app.** GlobalShortcuts answered "An app id is required": the host registry names the app only
  on the first call on a connection, and GPUI has long since used the shared one. Open
  `zbus::Connection::session()`, call `ashpd::register_host_app_with_connection` on it, then build
  the portal `with_connection` (`hotkeys::portal`, D104).
- **`flex_wrap` breaks a line by flex basis, not by minimum width.** A text with `flex_1()` has a
  basis of 0, so its row never wraps and the text is squeezed to a letter a line beside a wide
  control (the hotkey rows at 640 px). Give the text a basis (`flex_basis(px(180.))`) and the
  control `ml_auto()` so it stays right when it drops (`rows::Row::wraps`, D104).
- **A row in a popover that should close it takes the popover's own state:** the `content`
  closure gets `&mut Context<PopoverState>`; capture `cx.entity()` and call `dismiss(window, cx)`
  on it from the row's click. No open flag of the view's own is needed (`episode::panel`, D109).
- **A setting several windows draw (the skip lengths in the bar, theater and the mini player) is a
  `Global` set on change, then `cx.refresh_windows()`:** cached views and popovers draw again from
  it, with no observer in each view (`episode::set_length`, D109).
- **Whether a list row is on screen: ask the list after it lays out, not in its scroll handler.**
  The handler never runs as the page opens, so a dock waiting on it showed only after the first
  scroll. A `canvas` drawn after the list calls `bounds_for_item(row)` in prepaint (`None`: never
  measured, so off screen) and hands the answer over in `cx.defer`; start from "on screen" so
  nothing flashes (`detail::watch_picks`, D113).
- **A feature that adds rows to a page's list lives in a child module of the page** (`detail/picks.rs`
  beside `detail.rs`): it reaches the page's private `Row`, data and fields, so the rows, their
  state and the methods that change them sit together, and the page file grows by a match arm
  (suggestions, D113).
- **Fade a colour toward an accent in Oklab (`lyrics::sweep::oklab_mix`), never `motion::mix`.**
  `motion::mix` takes the short way round the HSL hue, and white or grey has a hue of 0 with no
  saturation: a fade from the foreground to a blue primary goes through magenta (lyrics accent,
  D115). `motion::mix` stays right between two greys or two shades of one colour.
- **Markdown from outside (release notes) is the kit's `TextView::markdown`, with its pictures taken
  out first.** It draws a picture with a bare `img(url)`, around the cover cache (D51), unless given
  an `image_source`; GitHub's editor also leaves raw `<img>` and `<p>` tags (`changelog::prepare`,
  D116).
- **GPUI on Windows reports server decorations whatever the caption.** A window made with
  `appears_transparent: false` still gets the kit's window buttons from `TitleBar`; pass
  `TitleBar::window_controls(false)` there. Linux needs nothing: the kit reads what the compositor
  granted (D118).
- **A menu row's key goes in its own slot, never in the label.** `PopupMenuItem::new` only draws
  a key for an action's binding; a digit appended to the label read as a doubled number
  ("Singer 3  3"). Build the row with `PopupMenuItem::element`: the label, then a `kbd` at the
  right edge (the editor's `keyed`). From a tester, 2026-12-18.
- **Let go of a field with `focus_shell`, never `window.blur`.** With nothing focused, GPUI sends a
  key only to the kit's root, not the shell's key-down: the lyric editor's F/J tap died after Enter
  in its line field until a click (Windows tester, 2026-12-19).
- **Rows under a pill that moves in fixed steps are `flex_none()`, in a list that scrolls.** In a
  column too short for them flex rows shrink, and the pill drifts further off each row down: the
  Settings rail on a 768 px high screen (Windows tester, 2026-12-19).
- **A row's status that a later answer changes fades in with `motion::arrive` keyed by the row's
  identity (the video id), never its index.** Keyed by index, deleting one row shifts the rest and
  every row below it fades in again (lyric drafts, 2026-12-20).
- **A `list` row that grows or shrinks clips itself to a height that follows the motion, and the
  view calls `ListState::remeasure_items` over the moving rows each frame, then once more when they
  stop.** The list keeps the height it measured last: a row left at 98% stays 51 px. A row that
  folds away stays in the list until its fold ends (`sidebar/tree.rs`, D124).
- **Rows of a `uniform_list` that change places: the ones that kept their order glide, the rest fade
  in where they land** (`queue::in_order`, `Shift`). Every row gliding makes the ones that went past
  others cross them, text over text. Set the scroll to where the new list ends before measuring how
  far a row travels, or a shorter list jumps under the glide (queue, 2026-12-23).
- **Look at a transition ten times slower before calling it done.** At speed, a tint fading on the
  wrong row and icons cut in half as they slid open both passed for fine (queue, 2026-12-23).
- **`motion::crossfade` only fades the new layer in, over the old one at full strength.** A
  picture switched off (`None`) drawn as an empty `div` leaves the old one up for the whole fade,
  then gone at once; draw the background colour there instead and it fades out (the player's
  Artwork background, 2026-12-20).
- **GPUI keeps a failed picture until the app quits.** `covers::load` gives a failure other than
  an HTTP status (a dropped connection) one retry after 5 s; a 404 stays failed. A link that
  lapses (a podcast's signed `pl_c` cover, dead within a day) has to be read again from its page:
  `recents::refresh_lapsing` (2026-12-19).
- **A wave or any line with round ends is a path, never quads.** GPUI quads snap to whole pixels
  and a 2 px stroke steps; `PathBuilder` draws sub-pixel but has no round cap here (only
  `StrokeOptions` is re-exported), so each end and the thumb are filled polygons (`wave::capsule`).
  The seek wave costs about 1.1 ms of its own view a frame (0.3 ms of it the path) at 24 fps,
  about 50 M instructions a second over the plain seek bar on a quiet box (2026-12-21).
- **A cached view's frames do not reach `LIMUSIC_FRAME_PROBE`.** The probe counts the root's
  renders; a cached view drawn alone (the seek wave) never shows there. Time it inside its own
  render and paint, and compare the process's instructions a second (2026-12-21).
- **A ramp toward a target needs its rest case.** `if target > x { up } else { down }` takes the
  down branch once `x` reaches the target: the wave's height pulsed between 85 and 100% and its
  clock ran at 60 fps instead of 24 until `wave::swell` clamped each side to the target
  (2026-12-21).
- **An absolute child is placed from inside its parent's border.** `top(px(0.))` in a `border_2()`
  box starts 2 px in, so an offset worked out from the outer edge lands that much too low and too
  far right (Material You's switch thumb, 2026-12-22). A round thumb centred in an even box also
  takes an even size: quads snap to whole pixels, and an odd one sits off centre.
- **A glyph's place in a line is not its letter's place in the text.** In Arabic and Hebrew the next
  glyph can be the letter before, or a dot over the same one. Painting text by hand (the lyric
  sweep), go by `glyph.index` and give a letter the room up to the next glyph with another index
  (D132, 2026-12-22).
- **Which way a text reads is the text's own, not the interface's:** `gpui::reads_right_to_left`
  (its first letter). Never set a direction or an alignment on a title because of the language of
  the app (D132, 2026-12-22).
- **Arabic and Hebrew over several rows go to the right edge by themselves**, and so do text fields;
  one row stays where the layout put it, beside its cover. Give text no alignment for it (lyric lines
  are the one place that does). Painting text by hand, take each line's alignment from
  `TextLayout::line_aligns` (D134, 2026-12-22).
- **A translated string can open with U+200F**, which draws nothing: `i18n::init` puts it before
  Arabic that opens with a Latin word or a `{placeholder}`. Comparing, sorting or searching what
  `t()` returns, trim it (D134, 2026-12-22).
- **Arabic writes days and months whole.** A label that counts on "Mon" or "Nov" being short needs
  room for it: `whole_names` in `stats.rs` (2026-12-22).
- **Look at a screen in a language the picker does not offer yet:** a debug build started with
  `LIMUSIC_CATALOG=../locales/he.json` draws that file's strings. Dates and what YouTube
  sends keep following the language in Settings (2026-12-22).
- **A test that shapes text asks the text system itself, not a headless platform** (`Shaper::new` in
  `src/bidi_tests.rs`). `current_platform(true)` panics off the main thread on macOS, where no test
  runs, and on Windows its text system shapes nothing. On Linux it works, so a test written here
  passes and then fails in CI (2026-12-22).
- **Never keep a baked picture in a table of your own.** GPUI's atlas holds an image until
  `drop_image`, so emptying the table frees the heap half and leaks the GPU half. Bake through
  `covers::bake` (made from a cover) or hand it to `covers::release` when its view goes (D133).
- **The first number to read for GPU memory is what the allocator reserved, not what is in use.** 28
  MB of textures sat in 64 MB of blocks after a scroll: one cover keeps a 1024 texture and one texture
  keeps its block. So fewer, smaller pictures only pay once what stays is packed again (D136,
  2026-12-22).
- **A window-sized texture for one small thing is the thing to look for in the GPU layer.** A
  waving seek bar cost 21 MiB at 1254x774 through the path textures (20 bytes a pixel of window);
  packed to the size of the paths it costs under one (D136, 2026-12-22).
- **Shrinking a picture with a cheap filter at a ratio under 2 aliases** (`imageops::thumbnail`
  averages whole pixels only): `Triangle` is what covers use (2026-12-22).
- **A `list` knows the heights only of rows it has drawn.** `scroll_by` over ones it has not counts
  them as nothing, and `bounds_for_item` past a gap of them lands too high. To reach a far row,
  `scroll_to` an item and offset worked out from the rows' own height (`show_at` in
  `detail/playing.rs`), and use `scroll_by` only among drawn rows (2026-12-22).
- **A list's scroll handler runs inside the list.** It is called with the list's state borrowed, so
  reading or scrolling the same `ListState` there panics: change the view's own fields and let the
  next `render` act on them (2026-12-22).
- **`on_drag`'s value is made each time the row draws**, not when the drag starts. Anything dear (every
  ticked song) goes in from the `on_drag` closure, which runs once, through a cell in the value
  (`Dragged::take`, 2026-12-22).
- **A touch drag is offered before the tap is known.** Claiming `TouchDragEvent` at `Started` takes the
  tap too: on `Ended` with no travel, run the row's click yourself (`touch_layer` in
  `detail/reorder.rs`, 2026-12-22).
- **What a Wayland window sets on its toplevel waits for the next commit.** An icon is
  double buffered: after `Window::set_icon` outside a draw, call `cx.refresh_windows()`, or nothing
  shows until something else redraws (D147, 2026-12-23).
- **A picture scaled with its alpha apart gets a dark outline**: clear pixels are mostly black, and
  the filter mixes them in. `appicon::fit` multiplies the colour by its alpha first (2026-12-23).
- **`ListState::reset` is for a list that starts over.** It goes back to the top, so a queue reset for
  each row that left threw its reader there on every decision. Tell the list what changed with
  `splice`. When rows leave and come in at several places at once (a poll), splice each one: one
  splice across all of them moves the reader to its start (`relist` in `review/model.rs`),
  and a row put in at the very top needs a `scroll_to` back to 0 to be seen (2026-12-23).
- **Time a start with nothing cached.** The second start of the day hid 2.5 s of font reading. Drop the
  files from the page cache first (`posix_fadvise` with `DONTNEED` on the binary, its libraries and
  the fonts), keep the binary off a RAM disk, and read `window up ms=` in the log (D149, 2026-12-24).
- **A text with `truncate` or `line_clamp` is a clipping box of its own.** Whatever asks for the content
  mask gets that line, not the page: the kit's drag-to-scroll took a two-line title for a small
  viewport and moved the page under the drag (D154, 2026-12-25).
- **A parent that stops the mouse press hides it from the window's own listeners.** The kit's selection
  layer hears a press last, so inside the player view, which keeps its presses, nothing could be marked
  until each text told the layer itself (`press_on_text`, 2026-12-25).
- **From one character's place to another's is not a box in Arabic or Hebrew**: the end is on the left.
  Paint a range with the kit's `text::paint_selected`, or by glyph (2026-12-25).
- **A row that takes its skeleton's exact place does not fade in.** The skeleton goes in the frame the
  row comes, so a fade from nothing blinks dark between the two. Draw the row's box at once and fade in
  what fills it (Search's top result), and keep the rise for the rows under it (2026-12-25).
- **Buttons on a surface that is itself one click:** the click and the right-click go on an empty
  `absolute` layer under the words and the buttons, not on their parent, and each button stops its
  mouse press. Then no button's click opens the surface as well (Search's top result, 2026-12-25).
- **What lies pinned over a scrolling list needs `block_mouse_except_scroll()`.** A click on Search's chips
  also reached the card scrolled under them and played it; `occlude()` stops that but the wheel as well
  (2026-12-25).
- **A grid that evens out its last row must never fold to one column:** one a row always comes out even, so five
  posters at the window minimum took a page each (`browse::tile_grid`, 2026-12-25).
- **Several pictures on one card zoom as one picture, or they stutter.** Three covers each zoomed in their own
  frame drift apart and step by a texel at three different moments; join them first (`covers::collage`).
  Joining three on the main thread took frames of 100 ms and more in the dev build: do it in an `Asset`
  (2026-12-25).
- **A zoom inside a frame takes its bounds from `widgets::zoomed`.** `paint_image` rounds the visible part's
  start and its width to whole texels apart from each other, so a picture grown about its middle by hand
  sways back and forth by half a texel; `zoomed` cuts the same whole number off both sides (2026-12-25).
- **A look that arrives from outside can land while Settings is open.** Its sliders and fields hold their own values: put them
  back from the saved ones (`Settings::follow_look`), or the next touch of a slider starts from the old place (D158).
- **What counts as "did it change" is a counter, not the data.** Settings' scrobbling preview wrote the whole config to JSON on
  each draw to hash it; with an import's thousands of edits that is megabytes a frame. `scrob_set` counts instead, and the edits
  list borrows them (2026-12-26).
- **After a key press nothing is hovered, a drop target included.** GPUI's `is_hovered` is false in keyboard modality, and
  `on_drop` asks it: a file dropped right after Enter did nothing, with no error. The vendored `window.rs` counts a dragged file
  as the pointer now; code of your own that must work after a key asks the bounds, not `is_hovered` (D163, 2026-12-26).
- **`Keystroke::parse("secondary-k")` fails in the pinned GPUI without saying which system it is for.** Every tooltip's key chip had
  been missing for it, with no error. `Keystroke::parse_with_os(.., OS)` reads it (`keys.rs`, D175, 2026-12-27).
- **What stands beside a Settings tab's rows is gone in a narrow window** (`settings::narrow`, under 1024 px). Edit scrobble opened the
  tab and there was no editor to see. Something the listener was sent to goes above the rows there (`Section::bare`) (2026-12-27).
- **A list's own thousands of rows go into SQLite in batches of 1,000**, letting go of the database between them: one transaction
  over a big import holds the lock the window reads its settings through (`takeout::save`, D179, 2026-12-27).
- **Do not cross-fade text by drawing it twice.** The old look at a falling opacity over the new one makes every soft edge both
  share bolder for the first frames, and two half-clear copies dip by a quarter in the middle: either reads as a flash. Mix the
  colours and draw once (`sweep::blend`, D186, 2026-12-27).
- **A `Scroll` measures in the interface font.** A line set in the heading font starts scrolling too late, or not at all, unless it
  is made with `Scroll::heading()` (the mini player's title, 2026-12-27).
- **GPUI orders a shadow by its box, not by its blur.** Where the blur falls on something painted earlier that the box does not touch,
  a fill there can come out over the shadow, in patches. An empty `window.paint_layer(bounds, |_| ())` over the blur's reach, just
  before the shadow, puts it on top (the side panels, D206, 2026-12-29).
- **A menu opened by a key is not a faked right-click.** `hover::menu_spot`'s press moves GPUI's pointer there and turns the
  keyboard modality off, so the ring goes and the row under it lights. Build the `PopupMenu` with `action_context(focus)`, draw it in
  a `deferred(anchored())` and it hands the focus back itself (`rows::Cursor`, D210, 2026-12-30).
- **Reading an entity in a page's `render` ties the page to it.** The playlist's page asks `Panels` whether the player view covers it only
  while the list has the focus: read every time, each panel opening would draw the page again (D210, 2026-12-30).
- **A key that closes a dialog goes on to the shell's key-down**, and by then the focus is back where it was. Something the shell does with
  Esc asks where the key was pressed (`DetailPage::leaving`), not where the focus is now, or one press does two things (D210, 2026-12-30).
- **A list that changes by itself keeps everyone's place.** Sorted by the newest song, the Friends cards traded places under the
  pointer and a click landed on somebody else. New ones come in front, the rest stay where they were (`friends::in_order`, 2026-12-28).
- **A name inside a translated sentence is one `StyledText` with a highlight** (`friends::named`), never three divs in a row: those cannot
  wrap together, and each of them was cut short on its own (2026-12-28).
- **Space from one scale: 4, 8, 12, 16, 24, and one left edge.** The first Friends dialogs had 16 px round them, rows with paddings of their
  own and five different gaps, and read as cramped and crooked. Now a dialog is 24 round and 24 between its groups, 8 to 12 inside one;
  everything starts at the title's left edge, and a row whose wash needs room takes it outside (`mx(px(-8.))`). (2026-12-28)
- **One value, one control.** A code with Show, Copy and Save to a file under it was three buttons for one job: now it is one box, a click
  uncovers it and its one button copies (`settings/friends.rs`). Ask what each button is for before adding the second. (2026-12-28)
- **Rows of one list share one height and one shape.** Songs that waited stood above the people as blocks of 130 px, and three of them pushed
  everybody out of sight. As rows like the rest (a small picture, two lines, icons at the end, a click for the first thing you would do) the same
  list fits without scrolling (`friends/panel.rs`, `Row`). (2026-12-28)
- **A popover opens on the press, not the click.** Anything inside its trigger that stops a mouse down keeps it shut, with nothing in the log. The
  kit's popover stops the press itself, so a trigger in the title bar needs no guard against moving the window; a `HoverCard`'s does.
  (2026-12-28)
- **Every other control in the title bar stops its own left mouse down**, the kit's `Button` too: it lets the press through, Windows then
  drags the window and `on_click` never comes, while Linux and macOS click as usual. 2.1.0-beta.3 shipped a Friends button that did nothing on
  Windows. The guard sits on the row round the controls (`friends/bar.rs`, `row`). (2027-01-01)
- **The kit clips a `HoverCard` at its box**, and the edge of `popover_style` is a shadow outside it: with a frame of your own the card has no edge
  in a light theme until its `overflow` is visible (`friends/bar.rs`). (2026-12-28)
- **`.text_size()` on a kit `Button` or `Input` changes nothing**: the kit sets the size on the label inside, from the control's own size. Smaller
  words take `.xsmall()` (12 px), with `.h()` and `.px()` after it. A compact panel kept 14 px in every button that way. (2026-12-28)
- **A sign under 12 px needs its parts apart.** A filled bell at 10 px is a blob: the clapper has to stand a pixel off the body to read. Look at it
  at 1x, scaled up without smoothing. (2026-12-28)
- **An action stands at the end of the row it is about**, over the words and only while the pointer is there (`friends/panel.rs`, `Row::tools`: a
  fade from clear to the row's own colour under them, so a long title is cut only then). Where a card has room for buttons, they run from edge to
  edge with words on them. Four icon buttons of four widths in one row were the part of the Friends card nobody could read. (2026-12-29)
- **A side panel is 95% of its colour**, so a row that paints its full background shows as a patch on it, plainly in a light theme. Paint the hover
  wash alone, and keep the opaque colour for what is cut out of it (a status mark's edge). (2026-12-29)
- **`hover::menu_spot` works in any row with a `context_menu`**, not only in the hover layer: the ⋯ and the right-click are then one menu, and it
  stays open when the row's own hover is gone. A `dropdown_menu` on a button that fades out with the row goes with it. (2026-12-29)
- **A field in a dialog is focused after the dialog is open**: `cx.defer_in(window, ...)` around `focus`. `open_dialog` takes the focus for itself,
  so a field focused before it gets no letters. Three dialogs shipped that way. (2026-12-31)
- **A button that goes to the next of something asks the engine for the next, never "the one after what I drew"**: two quick presses then land on
  the same value. The repeat button counted a double press once (`cycle_repeat` now). (2026-12-31)
- **An id in a list is unique across its groups.** Two rows with one id share their state, so a press on the second does nothing (Settings search,
  #1095). (2026-12-31)
- **What is loaded for an account asks, when it lands, whether that account is still the one** (`Library::turn`): the first channel's albums turned
  up in the second one's library when a switch overtook the load. (2026-12-31)
