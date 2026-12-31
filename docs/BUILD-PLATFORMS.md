# What each platform needs

How to install the tools and build the app is in [native/README.md](../native/README.md#build-it-yourself).
This file is about what is special to each system: what the packages hold, and what breaks when a
step is left out. The packages themselves are made by the scripts in `native/packaging/`, run on every
push by `native.yml` and `native-macos.yml`.

Limusic links **libmpv** dynamically (mpv API 2.x, so mpv 0.35 or newer). Rust does not cross-compile
it for us: each system's build runs on that system.

---

## Linux

- libmpv, WebKitGTK 4.1 (the sign-in window only) and everything else come from the distribution.
  Nothing is bundled, in the AppImage either. Without libmpv the AppImage says which package to
  install (`packaging/linux/AppRun`).
- **The build host's glibc is the floor.** CI builds on `ubuntu-24.04` (glibc 2.39), so the AppImage,
  the `.deb` and the `.rpm` need 2.39 or newer. One built on a rolling distribution starts on almost
  nothing else: never hand one out.
- **ARM (aarch64) is built on an ARM runner** (`ubuntu-24.04-arm`), not cross-compiled: the scripts
  in `packaging/linux` pack for the machine they run on. Karaoke runs on the processor there.
- The `.deb` and `.rpm` take their dependencies from the binaries (`dpkg-shlibdeps`, `rpmbuild`), so a
  new library needs no line anywhere.
- Media keys use **MPRIS** over D-Bus and need a session bus.
- **Karaoke on a graphics card** (x86_64) uses the ONNX Runtime WebGPU plugin over Vulkan (Intel, AMD,
  NVIDIA), opt-in under Settings, Karaoke, Processor. It needs `libvulkan.so.1` and a Vulkan driver;
  on any failure karaoke falls back to the processor. The runtime, the plugin and the model are
  downloaded on first use, after asking.

---

## Windows

- `native/libmpv-windows.ps1` fetches the pinned libmpv and makes the import library MSVC needs: the
  published builds only carry MinGW's `libmpv.dll.a`, which its linker cannot read.
- **Every DLL the exe loads at start is one each user's machine must have**, or the app does not open
  at all. `native.yml` holds the list to `.github/windows-exe-imports.txt`. To check a build of your own:
  `powershell -ExecutionPolicy Bypass -File scripts\check-windows-imports.ps1 -Exe target\release\limusic-native.exe`.
- **Karaoke** loads its runtime (ONNX Runtime with DirectML) from the app's data folder, where it is
  downloaded on first use together with the model. It needs the Visual C++ runtime 14.44 or newer.
- **The portable `.zip`** is the setup's files plus `portable.txt`, which moves the profile to `data`
  beside the exe (`portable_dir` in `native/src/main.rs`).
- **No ARM build:** V8 has no ready-made library for it. The x64 one runs under Windows 11's emulation.
- Media keys use **SMTC**, bound to the main window's handle.

---

## macOS

Apple Silicon, macOS 15 or newer: Homebrew's libraries are built per macOS version, so the CI runner's
is the floor. `native/packaging/macos/bundle.sh` does the steps below. They are written out because each
one, left out, looks the same from the Finder: the icon bounces once and goes away. Run the binary
inside the bundle from a terminal, where dyld says what it could not load.

There is no Intel build. Homebrew stopped making Intel libraries in 2026 (55 of the 80 packages libmpv
needs have none), so libmpv and FFmpeg would have to be built from source for it.

1. **Bundle the dylibs, all of them.** What cargo builds runs on *your* machine
   only: the binary links `libmpv.2.dylib` by its absolute Homebrew path, and libmpv in turn links
   about forty more Homebrew dylibs (all of ffmpeg, libass, libplacebo, uchardet) the same way.
   `install_name_tool` on libmpv alone fixes one edge of that graph and leaves the rest, so use
   `dylibbundler`, which walks the whole thing:
   ```bash
   brew install dylibbundler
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
   whisper.cpp). `lavfilter.sh` therefore rebuilds FFmpeg's `libavfilter` from the same source version
   with rubberband on, and `bundle.sh` points `libmpv` at it. Without that, the app plays fine and then answers `Reverb isn't available:
   Raw(-12)` the moment Reverb meets a Speed or Pitch change (#944), and `cargo test -p player`
   fails the same way on a Mac.
2. **Drop the duplicate rpaths dylibbundler leaves behind.** It rewrites *every* `LC_RPATH` it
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
   `bundle.sh` does both.
3. **Re-sign, and it is mandatory.** arm64 macOS refuses to execute a Mach-O with no valid
   signature, every install-name and rpath rewrite above breaks the linker's, and the app then dies at
   once with `Killed: 9`. Ad-hoc (`codesign --force --sign -`) is enough to run; it is not enough for
   Gatekeeper on a downloaded app, hence the `xattr` line in the README.

- Media keys use **MPNowPlayingInfoCenter** and **MPRemoteCommandCenter**. They work from the `.app`; a
  bare binary does not register.
- **Sign-in never asks WKWebView for a URL's cookies.** Its `cookies_for_url` compares the cookie's
  domain to the host with `==`, so `.youtube.com` cookies never match `music.youtube.com` and the jar
  comes back empty. `crates/login` matches the domains by hand.
- **Karaoke on the graphics card** uses CoreML, opt-in under Settings, Karaoke, Processor. CoreML needs
  the model's batch axis to stay dynamic (`COREML_STATIC_SHAPES` in `crates/karaoke/src/mdx.rs`). There
  is none on Intel Macs.

---

## What to check on a build

1. **Audio plays**: search a song, hear it.
2. **Gapless**: queue 3+ tracks; transitions have no gap.
3. **Loudness**: quiet and loud tracks sound roughly equally loud (attenuation only).
4. **OS media widget**: title/artist/artwork show in the platform widget (MPRIS/`playerctl` on
   Linux, SMTC flyout on Windows, Now Playing on macOS); play/pause/next/previous and the scrubber
   control playback.
5. **Sign-in**: the Google window, or a pasted cookie, fills the library.
6. **Settings persist**: change quality / history / a disabled client, relaunch, values stick.
7. **Queue restore**: play a queue, quit, relaunch: the queue + current track come back paused
   and resume at the saved position when you press play.
8. **Watch history** (signed in, history on): after a track plays ~30s it appears in
   music.youtube.com history.
