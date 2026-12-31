//! Pure-Rust InnerTube transport + client identities + models + endpoints + rustypipe fallback.
//!
//! The boundary rule (context/11): this crate knows nothing about the window, webviews, mpv, or
//! the OS. It is unit-testable against JSON fixtures with no network. The cipher and the PoToken live
//! in `crates/core`.

pub mod ailist;
pub mod blocklist;
pub mod clients;
pub mod comments_session;
pub mod ctoken;
pub mod endpoints;
pub mod models;
pub mod rustypipe_fallback;
#[cfg(test)]
mod test_server;
pub mod transport;

pub use ailist::{Ai, AiFile, AiList};
pub use blocklist::BlockList;
pub use clients::{
    stand_in, Clients, YouTubeClient, LYRICS_TIMED_CLIENT, MAIN_CLIENT, METADATA_CLIENT,
    STREAM_FALLBACK_ORDER, UPLOAD_FALLBACK_ORDER,
};
pub use comments_session::{ActionError, CommentsSession, Provenance};
pub use endpoints::player_refused;
pub use models::browse::{
    AlbumPage, ArtistCarousel, ArtistPage, BrowseItem, HistoryGroup, HomePage, LiveVideo, Mood,
    MoodSection, PlaylistContinuation, PlaylistPage, PlaylistSort, PlaylistSuggestions,
    QuerySuggestion, SearchResults, SearchSuggestions, Section, SortMenu,
};
pub use models::comment_write::{CommentWrite, WriteCommand};
pub use models::comments::{
    parse_written_comment, Comment, CommentAction, CommentReplies, CommentSortKey, CommentThread,
    CommentsPage, CommentsState, VoteState,
};
pub use models::context::Locale;
pub use models::lyrics::{PlainLyrics, TimedLyricLine};
pub use models::metadata::{
    AccountIdentity, AccountInfo, LibraryToggle, NextResult, Rating, SearchResult, Segment,
    SongItem,
};
pub use models::player::{
    find_format, find_video_format, hls_audio_rendition, pick_hls_variant, AudioQuality, Format,
    Live, PlaybackTracking, PlayerResponse, StreamingData,
};
pub use models::subtitles::{Cue, SubtitleTrack, Subtitles};
pub use rustypipe_fallback::{FallbackError, StreamCandidate};
pub use transport::{
    cookie_sapisid, generate_cpn, same_jar, without_healing, youtube_cookie_header, Error, Healing,
    InnerTube, Session, Watchtime,
};
