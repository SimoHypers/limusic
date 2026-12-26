//! Limusic's engine: transport, player, database, orchestrator, queue, accounts, lyrics, local
//! files and the integrations, with no window in it. A front-end implements [`host::Frontend`] and
//! hands the engine an [`host::App`]; everything the engine wants from a window goes through that.

pub mod aifilter;
pub mod audioproxy;
pub mod auto_backup;
pub mod autopause;
pub mod backup;
pub mod blocked;
pub mod boot;
pub mod cipher;
pub mod comments;
pub mod db;
pub mod devicelink;
pub mod diagnostics;
pub mod discord;
pub mod equalizer;
pub mod folders;
pub mod home_layout;
pub mod host;
pub mod hotkeys;
pub mod http;
pub mod import;
#[cfg(target_os = "linux")]
pub mod inhibit;
#[cfg(windows)]
#[path = "inhibit_windows.rs"]
pub mod inhibit;
pub mod karaoke;
pub mod karaoke_ctl;
pub mod karaoke_model;
pub mod karaoke_runtime;
pub mod lastfm;
pub mod limusic;
pub mod listenbrainz;
pub mod listentogether;
pub mod local;
pub mod lyrics;
pub mod m3u;
pub mod media;
pub mod orchestrator;
pub mod pages;
pub mod potoken;
pub mod recents;
pub mod romanize;
pub mod rt;
pub mod saved;
pub mod scrobble_import;
pub mod shortcuts;
pub mod spotify;
pub mod state;
pub mod stats;
pub mod v8thread;
pub mod videoproxy;
pub mod watchtime;
pub mod writes;
pub mod ytlink;
