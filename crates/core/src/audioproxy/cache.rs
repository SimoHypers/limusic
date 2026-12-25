//! mpv keeps an external track on `vid=no`, but reselecting it can reopen HTTP at the
//! preceding keyframe. Keep the actual byte ranges, including partial pieces from a seek.
//! One open video (16 x 4 MiB) and the opening chunk of the current and next audio files.
//! Anonymous files disappear on drop or process exit.

use std::collections::VecDeque;
use std::io::{self, SeekFrom, Write};

use hyper::body::Bytes;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::Mutex;

const PIECES: usize = 16;

#[derive(Default)]
pub(super) struct Cache(Mutex<VecDeque<Piece>>);

struct Piece {
    start: u64,
    end: u64,
    file: tokio::fs::File,
}

pub(super) enum Lookup {
    Hit(Bytes),
    /// Last byte to fetch before the next cached range, inclusive.
    Miss(u64),
}

impl Cache {
    pub(super) async fn store(&self, start: u64, data: Vec<u8>) {
        let end = start + data.len() as u64 - 1;
        let written = tokio::task::spawn_blocking(move || {
            let mut file = tempfile::tempfile()?;
            file.write_all(&data)?;
            Ok::<_, io::Error>(file)
        })
        .await;
        // A full or unavailable temp directory must never interrupt playback.
        let Ok(Ok(file)) = written else { return };
        let mut pieces = self.0.lock().await;
        pieces.retain(|p| p.start < start || p.end > end);
        if pieces.len() >= PIECES {
            pieces.pop_front();
        }
        pieces.push_back(Piece { start, end, file: tokio::fs::File::from_std(file) });
    }

    pub(super) async fn lookup(&self, pos: u64, last: u64) -> Lookup {
        let mut pieces = self.0.lock().await;
        let Some(index) = pieces.iter().position(|p| p.start <= pos && pos <= p.end) else {
            let next = pieces.iter().filter(|p| p.start > pos).map(|p| p.start - 1).min();
            return Lookup::Miss(next.map_or(last, |end| end.min(last)));
        };
        let p = &mut pieces[index];
        let len = (last.min(p.end) - pos + 1).min(256 * 1024);
        let mut buf = vec![0; len as usize];
        if p.file.seek(SeekFrom::Start(pos - p.start)).await.is_ok()
            && p.file.read_exact(&mut buf).await.is_ok()
        {
            return Lookup::Hit(buf.into());
        }
        pieces.remove(index);
        Lookup::Miss(last)
    }
}
