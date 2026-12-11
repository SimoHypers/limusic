# Building Limusic on each platform

Limusic is a Tauri 2 app (Rust core + SvelteKit SPA) that dynamically links **libmpv** (mpv API
2.x, i.e. mpv ≥ 0.35). Tauri does **not** cross-compile — build each OS on that OS. The Rust link
step just emits `cargo:rustc-link-lib=mpv` (via `libmpv2-sys`), so "getting it to build" is really
"putting libmpv's import library on the linker's search path"; "getting it to run" is "shipping the
matching shared library next to the app."

Bundle targets are set per platform: `tauri.conf.json` → `deb` + `rpm` + `appimage` (Linux),
`tauri.windows.conf.json` → `nsis` + `msi`, `tauri.macos.conf.json` → `app` + `dmg`. Tauri
auto-merges the platform file over the base for the current OS.

## Common prerequisites (all platforms)

- **Rust** (stable, via rustup) and the Tauri CLI: `cargo install tauri-cli --version "^2"`.
- **Node + pnpm**, then install the UI deps once: `cd ui && pnpm install`.
- Build command everywhere: `cd ui && pnpm build` then `cargo tauri build` (the config's
  `beforeBuildCommand` also runs `pnpm build`, but running it first makes failures obvious).

---

## Linux (Fedora / Debian / Ubuntu)

### Fedora / RHEL
```bash
sudo dnf install mpv-libs mpv-libs-devel webkit2gtk4.1-devel \
  gcc gcc-c++ make openssl-devel librsvg2-devel   # + standard Tauri build deps
cd ui && pnpm install && pnpm build
cargo tauri build            # → target/release/bundle/rpm/limusic-*.rpm (plus a test-only .deb)
```

### Ubuntu / Debian
```bash
sudo apt install libmpv-dev libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev \
  libssl-dev libdbus-1-dev
cd ui && pnpm install && pnpm build
cargo tauri build --bundles deb   # → target/release/bundle/deb/limusic_*.deb
```

- libmpv is system-provided (`mpv-libs`), found on the default linker path — no bundling needed.
- Media keys use **MPRIS** over D-Bus (needs a running session bus — normal on a desktop session).
- **Neither the release AppImage nor the release .deb is built here.** Both inherit their build
  host's glibc floor, and Fedora's is the newest that exists, so one built on this machine starts on
  almost nothing else. `.github/workflows/linux-release.yml` builds both on a pinned `ubuntu-24.04`
  runner (glibc 2.39) and fails the build if anything bundled needs newer. A local
  `cargo tauri build` still emits them into `target/release/bundle/` for testing; never upload those
  to a release.
- **A .deb declares only what `bundle.linux.deb.depends` in `tauri.conf.json` says it does.** Tauri
  copies that list verbatim and never runs `dpkg-shlibdeps`, so nothing about the package is derived
  from the binary: not the libraries it links, not its glibc floor. That is why the list is
  `libwebkit2gtk-4.1-0` (which drags in gtk3, glib, cairo, libsoup and JavaScriptCore), `libmpv2`,
  and a hand-written `libc6 (>= 2.39)` matching the CI runner. If a future build links something
  new, add it there by hand. A forgotten entry produces a package that installs cleanly and then
  refuses to start, so the workflow's `Verify the .deb installs and resolves its libraries` step
  installs it on a clean Ubuntu 24.04 and fails on the first unresolved `ldd` line.
- A freshly bundled AppDir is **not portable** until `scripts/fix-appdir-tls.sh` has run over it —
  linuxdeploy bundles the host's TLS trust stack (whose CA anchors live outside the bundle) and
  writes a `GIO_EXTRA_MODULES` containing a literal newline and a path into your own `target/` dir,
  which leaves the webview with `GDummyTlsBackend` and no HTTPS anywhere but this machine. CI runs
  the script automatically; run it by hand if you're testing a local AppImage elsewhere.
- **Karaoke loads ONNX Runtime dynamically.** It is downloaded on first use together
  with the WebGPU plugin (about 7 MB) and the model (only when the user agrees), so source builds need NO network access
  and the bundle ships nothing extra.
- **Karaoke GPU on Linux (x86_64 and aarch64):** uses the ONNX Runtime WebGPU plugin over Vulkan (Intel, AMD, NVIDIA), opt-in through Settings > Karaoke > Processor > Graphics card. It needs `libvulkan.so.1`, a Vulkan driver (Mesa or the NVIDIA proprietary one) and glibc 2.28 or newer; on any failure karaoke falls back to the CPU. Both architectures download their own pinned runtime (the `linux-x64` / `linux-arm64` entry of the same ONNX Runtime NuGet package, plus the matching `manylinux_2_28` WebGPU wheel — 0.5.0 ships both).
- **Linux ARM64 builds** run on the same Ubuntu 24.04 pin as x86_64, just on the `ubuntu-24.04-arm` runner (glibc 2.39 floor unchanged); `scripts/fix-appdir-tls.sh` searches the `aarch64-linux-gnu` library dirs alongside the x86_64 ones. The release `.rpm` is still built only by `scripts/release.sh` on the (x86_64) Fedora host — ARM64 Linux ships as AppImage + `.deb` from CI.

---

## Windows

> **You normally don't need to do any of this.** Windows installers are built in CI —
> `.github/workflows/windows-release.yml` runs these exact steps on a `windows-latest` runner
> (x86_64) and a `windows-11-arm` runner (ARM64) when a release is published (and can be re-run
> by hand against any tag). This section is for debugging a Windows-specific problem locally.
> For an ARM64 build, take the shinchiro `mpv-dev-aarch64-*.7z` package instead, `/machine:ARM64`
> in step 3, the `ARM64` folder of the VC++ redistributable for the bundled runtime in the
> installer, and the `aarch64-pc-windows-msvc` Rust target throughout.

1. **Toolchain:** Rust with the **MSVC** toolchain (`rustup default stable-msvc`), the VS Build
   Tools (C++), Node/pnpm. WebView2 ships with Windows 10/11 (else install the Evergreen runtime).
2. **libmpv dev files:** download a prebuilt **libmpv dev** package — the shinchiro
   `mpv-dev-x86_64-*.7z` builds ([releases](https://github.com/shinchiro/mpv-winbuild-cmake/releases);
   take the plain `x86_64`, **not** `-v3-`, which requires AVX2). It contains `libmpv-2.dll`, a
   MinGW import lib (`libmpv.dll.a`), and headers — **no `.def` and no `mpv.lib`**.
3. **Build an MSVC import library.** The MSVC linker cannot consume MinGW's `libmpv.dll.a`, so
   synthesise a `.def` from the DLL's export table and turn it into `mpv.lib` (from a *Developer*
   PowerShell, so `dumpbin`/`lib` are on PATH):
   ```powershell
   $names = dumpbin /exports libmpv-2.dll |
     Select-String -Pattern '^\s+\d+\s+[0-9A-Fa-f]+\s+[0-9A-Fa-f]+\s+(\w+)' |
     ForEach-Object { $_.Matches[0].Groups[1].Value }
   @("EXPORTS") + ($names | ForEach-Object { "    $_" }) | Set-Content mpv.def -Encoding ascii
   lib /def:mpv.def /name:libmpv-2.dll /out:mpv.lib /machine:x64
   ```
   (The Rust side only emits `cargo:rustc-link-lib=mpv` — pregenerated bindings, so the headers
   aren't needed at build time.)
4. **Point the linker at it:** `$env:RUSTFLAGS = "-L native=C:\path\to\libmpv"` (or, to keep it
   set for every build, `%USERPROFILE%\.cargo\config.toml` →
   `[build] rustflags = ["-L", "C:\\path\\to\\libmpv"]`). This config is machine-specific, so it
   lives in the user-level Cargo config, never in the repo.
5. **Bundle the DLL:** copy `libmpv-2.dll` into `src-tauri/` (it is listed under
   `tauri.windows.conf.json` → `bundle.resources`, so the installer places it next to the exe).
   It's ~117 MB — gitignored, never commit it.
6. **Build:**
   ```powershell
   cd ui; pnpm build; cd ..
   cargo tauri build          # → target/release/bundle/{msi,nsis}/limusic_*.{msi,exe}
   ```
7. **Check the import table:** `powershell -ExecutionPolicy Bypass -File scripts\check-windows-imports.ps1 -Exe target\release\limusic-app.exe`.
   Every load-time import is a DLL each user needs just to *start* the app (and auto-update ships
   the exe to everyone), so it must match `.github/windows-exe-imports.txt` exactly. CI checks the
   same thing in `checks.yml` and `windows-release.yml`. Compare a build linked the way releases
   are: `cargo tauri build` sets `STATIC_VCRUNTIME=true` (static VC runtime). A plain `cargo build`
   does not, and adds `vcruntime140*.dll`, so export `STATIC_VCRUNTIME=true` for a debug build you
   want to check. tauri-build does not re-run when that variable changes, so touch
   `src-tauri/build.rs` after changing it.
- **Karaoke on Windows:** the runtime (onnxruntime.dll from the official DirectML
  NuGet package, DirectML.dll from the Microsoft.AI.DirectML package, both with
  pinned SHA-256) is downloaded on first use together with the model, into
  `<app data dir>\runtime\onnxruntime-1.24.4\`; DirectML.dll is taken from the
  202 MB package with HTTP Range requests, so only about 9 MB are downloaded;
  the four VC++ runtime DLLs (vcruntime140, vcruntime140_1, msvcp140, msvcp140_1,
  under 1 MB) are bundled in the installer in the `vcruntime` resource folder and
  are loaded only when karaoke is turned on; the loader checks that they are at
  least 14.44 and falls back to the system ones if the folder is absent; the
  release workflow copies them from the Visual Studio redistributable folder in
  the step "VC++ runtime (bundled)"; the folder `src-tauri/vcruntime` is in the
  repository with a placeholder, so local builds work as they are and, with the
  folder empty, karaoke uses the system VC++ runtime; to bundle the DLLs in a
  local build, copy the four DLLs from
  `<Visual Studio>\VC\Redist\MSVC\<version>\x64\Microsoft.VC*.CRT` into it
  (they are gitignored); to run the karaoke examples set `ORT_DYLIB_PATH` to the
  `onnxruntime.dll` inside that downloaded folder.
- Media keys use **SMTC** (the volume-flyout media card). souvlaki binds it to the main window
  handle — see the validation checklist below.

---

## macOS

> **You normally don't need to do any of this.** The `.dmg` and the updater bundle are built in CI,
> `.github/workflows/macos-release.yml`, on a pinned `macos-15` (Apple Silicon) runner, dispatched
> by `scripts/release.sh`. This section is for debugging a macOS problem locally.

1. **Toolchain:** Rust, Xcode Command Line Tools (`xcode-select --install`), Node/pnpm.
2. **libmpv:** `brew install mpv` (installs `libmpv.2.dylib` under `$(brew --prefix)/lib`).
3. **Point the linker at it** (Homebrew's lib dir isn't on the default search path, especially on
   Apple Silicon `/opt/homebrew`):
   ```bash
   export LIBRARY_PATH="$(brew --prefix)/lib:$LIBRARY_PATH"
   # or ~/.cargo/config.toml → [build] rustflags = ["-L", "<brew --prefix>/lib"]
   ```
4. **Build:**
   ```bash
   cd ui && pnpm build && cd ..
   cargo tauri build          # → target/release/bundle/{macos,dmg}/limusic.{app,dmg}
   ```
5. **Bundle the dylibs, all of them.** What comes out of step 4 runs on *your* machine
   only: the binary links `libmpv.2.dylib` by its absolute Homebrew path, and libmpv in turn links
   about forty more Homebrew dylibs (all of ffmpeg, libass, libplacebo, uchardet) the same way.
   `install_name_tool` on libmpv alone fixes one edge of that graph and leaves the rest, so use
   `dylibbundler`, which walks the whole thing:
   ```bash
   brew install dylibbundler
   APP=target/release/bundle/macos/limusic.app
   # The executable is NOT named after the bundle: productName names the .app, the cargo package
   # names the binary (limusic-app). Ask the bundle rather than guessing.
   BIN="$APP/Contents/MacOS/$(plutil -extract CFBundleExecutable raw "$APP/Contents/Info.plist")"
   dylibbundler -cd -of -b -x "$BIN" \
     -d "$APP/Contents/Frameworks" -p "@executable_path/../Frameworks" -s "$(brew --prefix)/lib"
   ```
   Check the result with `find "$APP" -type f -exec otool -L {} + | grep /opt/homebrew`. Anything
   it prints is a library the app will fail to find on someone else's Mac; CI runs exactly that as
   a build guard.

   **The bundled `libavfilter` is not the one Homebrew ships.** Reverb stretches the song with
   FFmpeg's `rubberband` filter, and Homebrew's `ffmpeg` bottle is built without `librubberband`
   (`--enable-librubberband` lives in `ffmpeg-full`, whose libavfilter links tesseract and
   whisper.cpp). CI therefore rebuilds FFmpeg's `libavfilter` from the same source version with
   rubberband on and points `libmpv` at it before bundling (see the two steps after "libmpv +
   dylibbundler"). Without that, the app plays fine and then answers `Reverb isn't available:
   Raw(-12)` the moment Reverb meets a Speed or Pitch change (#944), and `cargo test -p player`
   fails the same way on a Mac.
6. **Drop the duplicate rpaths dylibbundler leaves behind.** It rewrites *every* `LC_RPATH` it
   finds to the `-p` prefix, and Homebrew's libmpv ships two of them (the Xcode Swift toolchain and
   `/usr/lib/swift`). Both come out as `@executable_path/../Frameworks/`, and dyld refuses to load
   a Mach-O that lists one rpath twice, so the app dies the moment it starts:
   ```
   Library not loaded: @executable_path/../Frameworks/libmpv.2.dylib
   Reason: tried: '.../Contents/Frameworks/libmpv.2.dylib'
           (duplicate LC_RPATH '@executable_path/../Frameworks/')
   ```
   `otool -L` and `codesign --verify` both stay clean through this, so the Homebrew guard above
   will not catch it. `-delete_rpath` removes one entry per call:
   ```bash
   install_name_tool -delete_rpath '@executable_path/../Frameworks/' \
     "$APP/Contents/Frameworks/libmpv.2.dylib"
   ```
   To find every offender rather than just libmpv, and to check the fix afterwards:
   ```bash
   find "$APP" -type f -print0 | while IFS= read -r -d '' f; do
     otool -l "$f" 2>/dev/null \
       | awk '/LC_RPATH/{g=1} g&&/^[[:space:]]*path /{sub(/^[[:space:]]*path /, ""); sub(/ \(offset [0-9]+\)$/, ""); print; g=0}' \
       | sort | uniq -d | sed "s|^|${f#$APP/} <- |"
   done
   ```
   CI does both, in `Drop the duplicate rpaths dylibbundler leaves behind` and
   `Check no Mach-O lists a duplicate rpath`.
7. **Re-sign, and it is mandatory on Apple Silicon.**
   ```bash
   codesign --force --deep --sign - "$APP"
   codesign --verify --deep --strict "$APP"
   ```
   arm64 macOS refuses to execute a Mach-O with no valid signature, the linker's ad-hoc one is
   invalidated by every install-name and rpath rewrite above, and the symptom is the app dying
   instantly with `Killed: 9`. Ad-hoc (`--sign -`) is enough to run; it is not enough to satisfy
   Gatekeeper on a downloaded app (see `RELEASING.md` §6).
8. **Smoke-test the bundle before believing it.** Every failure above looks identical from the
   Finder (the icon bounces once and goes away), so run the binary in a terminal, where dyld says
   what it could not load:
   ```bash
   "$APP/Contents/MacOS/$(plutil -extract CFBundleExecutable raw "$APP/Contents/Info.plist")"
   ```
- `bundle.macOS.minimumSystemVersion` is **15.0** because Homebrew bottles are built per macOS
  version, so whatever the CI runner ships is the floor. It tracks `runs-on` in the workflow.
- Media keys use **MPNowPlayingInfoCenter / MPRemoteCommandCenter** (Control Center + the Now
  Playing widget). Works from the `.app` bundle; a bare binary run won't register.
- **`src-tauri/tauri.macos.conf.json` is a full copy of the window config, not a patch.** Tauri
  merges the platform config with RFC 7386 JSON Merge Patch, and that **replaces arrays wholesale**,
  so the `windows` entry there has to repeat every key from `tauri.conf.json` (size, minimums,
  `visible: false`, `dragDropEnabled`) on top of the macOS overrides: `decorations: true`,
  `transparent: false`, `titleBarStyle: "Overlay"`, `hiddenTitle: true`. That is what puts the
  traffic lights over the app's own titlebar (issue #65). **Change the window geometry in
  `tauri.conf.json` and you must mirror it here**, or macOS silently keeps the old numbers.
- **Login works, but not via `cookies_for_url`.** WKWebView's implementation compares the cookie's
  domain to the URL's host with `==`, so YouTube's `.youtube.com` cookies never match
  `music.youtube.com` and the jar came back empty (no SAPISID, so sign-in gave up silently).
  `session.rs::youtube_cookie_header` therefore domain-matches by hand. WebKitGTK matches properly,
  which is why Linux never saw this. Fixed in d18ed4a; don't reintroduce `cookies_for_url` here.

---

## Karaoke GPU support

- **Windows (x86_64 and ARM64):** uses DirectML. Auto picks a graphics card with enough dedicated
  memory (DXGI reports it), the processor otherwise. Auto exists only here: nothing else says which
  card beats the processor, so on macOS and Linux the card is opt-in. ARM64 downloads the
  `win-arm64` ONNX Runtime and the `arm64-win` DirectML.dll from the same packages x86_64 uses.
- **Apple Silicon Macs:** uses CoreML (ML Program, CPU+GPU), opt-in through Settings > Karaoke > Processor > Graphics card (default is CPU). CoreML requires the model's batch axis to stay dynamic (see `COREML_STATIC_SHAPES` in `crates/karaoke/src/mdx.rs`).
- **Intel Macs:** no GPU support.
- **Linux (x86_64 and aarch64):** the ONNX Runtime WebGPU plugin over Vulkan, opt-in (see the Linux section).
  A GTX 1060 ran the Light model 8x faster than an i5-8400 with the same output.

---

## Validation checklist (run on each platform)

Bare unsigned bundles (no code signing / notarization — deferred to Phase 5), so expect an
"unidentified developer" / SmartScreen prompt on first launch.

1. **Audio plays** — search a song, hear it.
2. **Gapless** — queue 3+ tracks; transitions have no gap.
3. **Loudness** — quiet and loud tracks sound roughly equally loud (attenuation only).
4. **OS media widget** — title/artist/artwork show in the platform widget (MPRIS/`playerctl` on
   Linux, SMTC flyout on Windows, Now Playing on macOS); play/pause/next/previous and the scrubber
   control playback.
5. **Login** — cookie-paste and/or the Google sign-in webview populate the library.
6. **Settings persist** — change quality / history / a disabled client, relaunch, values stick.
7. **Queue restore** — play a queue, quit, relaunch → the queue + current track come back paused
   and resume at the saved position when you press play.
8. **Watch history** (signed in, history on) — after a track plays ~30s it appears in
   music.youtube.com history.

If OS media integration is rough on Windows or macOS, shipping **MPRIS-only** (Linux) for v1 is the
blessed fallback — don't let one platform's rough edge block the milestone.
