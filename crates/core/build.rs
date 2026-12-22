fn main() {
    // Last.fm API credentials live in a gitignored `lastfm.keys` beside this file (the repo is public, they
    // must never be tracked; the release workflows write the file there from secrets). Format:
    // `LIMUSIC_LASTFM_API_KEY=…` and `LIMUSIC_LASTFM_API_SECRET=…`, one per line. Exported as
    // compile-time env for `option_env!` in lastfm.rs; a missing file just means the scrobbler
    // reports "not configured".
    const KEYS: &str = "lastfm.keys";
    println!("cargo:rerun-if-changed={KEYS}");
    if let Ok(keys) = std::fs::read_to_string(KEYS) {
        for line in keys.lines() {
            if let Some((k, v)) = line.split_once('=') {
                let (k, v) = (k.trim(), v.trim());
                if k == "LIMUSIC_LASTFM_API_KEY" || k == "LIMUSIC_LASTFM_API_SECRET" {
                    println!("cargo:rustc-env={k}={v}");
                }
            }
        }
    }
}
