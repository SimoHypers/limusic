# Sign-in sessions: where the data lives

Everything below is under the app's data folder, which keeps the name the Tauri app gave it:

| OS | Directory |
|---|---|
| Windows | `%APPDATA%\com.limusic.desktop\` |
| Linux | `~/.local/share/com.limusic.desktop/` |
| macOS | `~/Library/Application Support/com.limusic.desktop/` |

## 1. SQLite: `limusic.sqlite`

The canonical store of your saved Google accounts and the active session. Schema: `crates/core/src/db.rs`.

### `accounts` table

One row per saved Google account.

| Column | Contents |
|---|---|
| `id` | Opaque account key: `ga-<md5>` over the cookie's long-lived `SAPISID` value (`db::account_key`). Stable across Rust releases, and the SAPISID itself is not recoverable from it. |
| `session_cookie` | The full `Cookie:` header captured at sign-in (SAPISID, SID, `__Secure-*`, ...): the actual login credential. |
| `data_sync_id` | Server-issued delegated identity of the selected YouTube channel within this Google account. |
| `selected_identity_json` | Canonical account model: name, handle, email, thumbnail, channelId, data_sync_id, and google_id, the Google account's own id. `NULL` means the login authenticated but a multi-channel pick is still pending. |
| `account_json` | The JSON shape the UI consumes (`signedIn`, `name`, ...). |
| `visitor_data` | Login-bound visitorData for this account. |
| `added_at` | Unix seconds; the account menu lists oldest first (re-logins do not reorder). |

### `settings` rows: active-account projections

The active account is projected into these keys for the startup bootstrap,
`AppState::account_snapshot` and the channel switcher:

| Key | Contents |
|---|---|
| `active_account` | `id` of the active account; absent means signed out (guest). |
| `session_cookie` | Cookie of the active account only. |
| `selected_identity_json`, `data_sync_id`, `account_json` | Active account's identity, written together (`Db::set_auth_identity`). |
| `account_selection_pending` | `"true"` while a multi-channel login awaits a pick. |
| `visitor_data` | Active session's visitorData (anonymous bootstrap id until first login). |

Databases from before multi-account are migrated once on open (`Db::open`): the legacy
`session_cookie` row becomes an `accounts` row and `active_account` is set.

## 2. Webview cookie store: the login window's own Google session

The sign-in window (`crates/login`) is persistent (non-incognito) on purpose. Its
cookies live in the OS webview profile data *next to* the app data dir, not in the SQLite file:

- **Windows (WebView2):** user-data folder under `%LOCALAPPDATA%\com.limusic.desktop\EBWebView\`
- **Linux (WebKitGTK):** `~/.local/share/com.limusic.desktop/` webkit data (or XDG cache)
- **macOS (WKWebView):** inside `~/Library/Application Support/com.limusic.desktop/` WebKit data

This is why a re-login is one click with no password/paste, and why deleting `limusic.sqlite`
alone does not sign the webview out of Google. Limusic never reads this store as state:
the app copies the youtube-domain cookies out of it into a `Cookie` header and stores that
copy in SQLite.

The app has no webview of its own. It signs in through `limusic-login`
(`crates/login`), a small program next to the app binary that opens the sign-in window on
this profile, prints the youtube.com cookies to the app over a pipe and exits. On Windows it stays another
35 seconds, hidden: WebView2 writes cookies to disk every 30 seconds and drops the unwritten ones
when it closes, which left this profile on the session before the sign-in. If the window
cannot open (no WebKitGTK or WebView2), the app offers to sign in with a pasted `Cookie` header
instead.

It holds **one** Google session at a time, and **Add account** replaces it: that flow deletes every
google.com/youtube.com cookie from the store first (webview-side only, the SQLite rows are
untouched) so the fresh sign-in lands on the account the user actually entered. Two consequences:
a later plain "Sign in with Google" returns to whichever account the store now holds (the one
just added), so use Add account when you want a different one, and the automatic session healing
below can only re-mint that same account.

On Linux and macOS the webview identifies itself as **Safari on a Mac** (`LOGIN_UA` in `crates/login`),
because Google refuses sign-ins from embedded browsers it doesn't recognise and WebKitGTK is the
same engine as Safari. Google's "new sign-in" email repeats that user agent, so a Linux sign-in
shows up as macOS / Safari (#382). The IP and location in the alert are still yours. Windows sends
WebView2's own Edge user agent (#152).

## 3. What never leaves the engine

Auth material (`session_cookie`, `selected_identity_json`, `data_sync_id`, `account_json`,
`visitor_data`, `account_selection_pending`, `active_account`) is never drawn, logged or written into
a backup. The window only gets display fields plus opaque selectors (`id`, `selectionKey`).

## One row per Google account

Google mints a new SAPISID on every fresh sign-in, so signing back into an expired account comes in
under a new `id`. `Db::upsert_account` then replaces the account's older rows. It knows them by the
email, or, since YouTube leaves the email out for some accounts, by a `data_sync_id` equal to the new
session's `google_id`: on an account's own channel the two are the same. Two rows' `data_sync_id` are
never compared with each other, because on a brand channel it is the page's id, and two Google
accounts can manage one page.

## Flow summary

- **Sign in** (`login_webview`): ServiceLogin webview, redirect to music.youtube.com, cookies
  captured, validated via `account_menu`, `accounts` row upserted (keyed on SAPISID, so a new
  Google account adds a row and a known one refreshes its own), `active_account` set,
  `auth-changed` emitted.
- **Session freshness** (#165 / KI-2): Google rotates its short-lived tokens
  (`__Secure-*SIDTS`) on authenticated responses. The innertube transport merges every
  `Set-Cookie` into its jar and raises `cookie_changed`; the app writes the rotated jar back to
  the `session_cookie` projection *and* the account's own row, so a switch away and back, or a
  restart, never revives a dead cookie. A half-hourly `account_menu` ping keeps the jar rolling
  while the app is idle, since rotation only happens on requests the app actually makes. If
  YouTube rejects the session outright, or the ping comes back signed out, `heal_session` re-mints
  it from the login webview, but only when that webview still holds the same Google account, so
  healing can never move the app to a different account behind the user's back.
  Renewing and the ping are two tasks (`renew_session` and `keep_session_alive` in
  `crates/core/src/boot.rs`): a ping that is turned down waits for the renewal like any other request.
- **Add account** (`login_webview` with `add_account: true`): webview signed out of Google, then
  Google's `accounts.google.com/AddSession` screen. If the cookie store cannot be cleared the flow
  stops with a `login-error` rather than signing in as the account already there.
- **Switch account** (`switch_google_account`): stored cookie validated with `account_menu` first,
  then projections and `active_account` swap atomically, playlist index forgotten, `auth-changed`
  emitted. A row saved mid multi-channel sign-in reopens the required channel picker.
- **Sign out** (`sign_out`): drops to guest. The account stays in the saved list, one click from
  coming back.
- **Remove account** (`remove_google_account`): deletes the account's row, and drops to guest if it
  was the active one. Other saved accounts stay listed and switchable.
- **Channel switch** (`switch_account`): unchanged, picks a YouTube channel *within* the active
  Google account.

## After the computer slept

The short-lived tokens die in a few hours without a request, so the first signed-in request after a
night is turned down (401). In order:

1. **The ping is due.** Windows counts the time asleep, so it goes out within half a minute of waking,
   once however long the night was: the task sleeps for half an hour after each ping, it does not
   catch up. Linux and macOS do not count it, so there it comes up to half an hour later.
2. **No network yet:** three attempts to connect in about two seconds, then the ping gives up until the
   next half hour. A failed connection says nothing about the session, so it does not start a renewal
   or use up the one allowed per five minutes. A connection that died while asleep can take up to three
   minutes to give up, and holds up nothing but the ping.
3. **The first request to reach YouTube**, the ping or a page the user opened, is turned down, raises
   `session_rejected` and waits. The renewing task is free, so `heal_session` starts at once. Requests
   turned down meanwhile wait for the same renewal.
4. **The renewal ends**, usually after 5 to 10 seconds. Everything that waited is sent once more, with
   the new cookies if there are any. Turned down again, it says the session has expired.
5. **The ping saves** the session it was answered with, unless a sign-in or an account switch holds the
   `auth` lock: that one saves its own.
