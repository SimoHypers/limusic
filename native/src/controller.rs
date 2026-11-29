//! Playback logic, on its own task so the queue keeps advancing while the window isn't drawing
//! (minimised or covered). The UI sends [`Command`]s and reads [`View`].

use std::sync::{Arc, Mutex};

use eframe::egui;
use innertube::SongItem;
use player::{Player, PlayerEvent};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::engine::{Engine, Stream};
use crate::proxy;
use crate::queue::Queue;

/// Stop skipping after this many tracks in a row fail: the network or YouTube is the problem.
const MAX_FAILURES: u32 = 3;

pub enum Command {
    Search(String),
    /// Queue the search results and play this one.
    PlayResult(usize),
    Enqueue(usize),
    Jump(usize),
    Remove(usize),
    Next,
    Prev,
    Toggle,
    Seek(f64),
    Volume(i64),
}

/// What the UI draws. Cheap to clone: the lists are shared.
#[derive(Clone)]
pub struct View {
    pub results: Arc<Vec<SongItem>>,
    pub queue: Arc<Vec<SongItem>>,
    pub current: Option<usize>,
    pub searching: bool,
    pub loading: bool,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub volume: i64,
    pub error: Option<String>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            results: Arc::default(),
            queue: Arc::default(),
            current: None,
            searching: false,
            loading: false,
            playing: false,
            position: 0.0,
            duration: 0.0,
            volume: 100,
            error: None,
        }
    }
}

/// Answers from the network tasks. The number drops answers to questions since replaced.
enum Reply {
    Search(u64, Result<Vec<SongItem>, String>),
    Stream(u64, Result<Stream, String>),
}

struct Controller {
    runtime: Handle,
    engine: Arc<Engine>,
    player: Player,
    queue: Queue<SongItem>,
    view: View,
    shared: Arc<Mutex<View>>,
    replies: UnboundedSender<Reply>,
    search_id: u64,
    load_id: u64,
    failures: u32,
}

pub fn start(
    runtime: Handle,
    engine: Engine,
    mut player: Player,
    ctx: egui::Context,
) -> Result<(UnboundedSender<Command>, Arc<Mutex<View>>), String> {
    let mut events = player.take_events().ok_or("player events already taken")?;
    let (commands, mut command_rx) = unbounded_channel();
    let (replies, mut reply_rx): (_, UnboundedReceiver<Reply>) = unbounded_channel();
    let shared = Arc::new(Mutex::new(View::default()));
    let mut c = Controller {
        runtime: runtime.clone(),
        engine: Arc::new(engine),
        player,
        queue: Queue::default(),
        view: View::default(),
        shared: shared.clone(),
        replies,
        search_id: 0,
        load_id: 0,
        failures: 0,
    };
    runtime.spawn(async move {
        loop {
            let redraw = tokio::select! {
                command = command_rx.recv() => match command {
                    Some(command) => { c.command(command); true }
                    None => break, // the window is gone
                },
                Some(reply) = reply_rx.recv() => { c.reply(reply); true }
                Some(event) = events.recv() => c.event(event),
            };
            if redraw {
                *c.shared.lock().unwrap() = c.view.clone();
                ctx.request_repaint();
            }
        }
    });
    Ok((commands, shared))
}

impl Controller {
    fn command(&mut self, command: Command) {
        match command {
            Command::Search(query) => {
                self.search_id += 1;
                self.view.searching = true;
                self.view.error = None;
                let (id, engine, replies) =
                    (self.search_id, self.engine.clone(), self.replies.clone());
                self.runtime.spawn(async move {
                    let _ = replies.send(Reply::Search(id, engine.search(&query).await));
                });
            }
            Command::PlayResult(i) => {
                if self.queue.replace(&self.view.results, i) {
                    self.queue_changed();
                    self.restart();
                }
            }
            Command::Enqueue(i) => {
                if let Some(song) = self.view.results.get(i) {
                    self.queue.push(song.clone());
                    self.queue_changed();
                }
            }
            Command::Jump(i) => {
                if self.queue.jump(i) {
                    self.restart();
                }
            }
            Command::Remove(i) => {
                let was_current = self.queue.remove(i);
                self.queue_changed();
                if was_current {
                    self.restart();
                }
            }
            Command::Next => {
                if self.queue.next() {
                    self.restart();
                }
            }
            Command::Prev => {
                // As usual in players: back to the start first, then to the previous track.
                if self.view.position > 3.0 && !self.player.is_idle() {
                    self.seek(0.0);
                } else if self.queue.prev() {
                    self.restart();
                }
            }
            Command::Toggle => {
                if self.view.loading {
                    return;
                }
                if self.player.is_idle() {
                    if self.queue.current().is_none() {
                        self.queue.next();
                    }
                    self.restart();
                } else {
                    let done = self.player.toggle().map_err(|e| e.to_string());
                    self.report(done);
                }
            }
            Command::Seek(to) => self.seek(to),
            Command::Volume(v) => {
                self.view.volume = v;
                let done = self.player.set_volume(v).map_err(|e| e.to_string());
                self.report(done);
            }
        }
    }

    fn reply(&mut self, reply: Reply) {
        match reply {
            Reply::Search(id, result) if id == self.search_id => {
                self.view.searching = false;
                match result {
                    Ok(items) => self.view.results = Arc::new(items),
                    Err(e) => self.view.error = Some(e),
                }
            }
            Reply::Stream(id, result) if id == self.load_id => {
                self.view.loading = false;
                let loaded = result.and_then(|s| {
                    let url = proxy::register(&s.url, &s.headers).unwrap_or(s.url);
                    self.player
                        .load(&url, &s.headers, s.gain_db, None, false)
                        .and_then(|()| self.player.play())
                        .map_err(|e| e.to_string())
                });
                if let Err(e) = loaded {
                    self.track_failed(e);
                }
            }
            _ => {} // stale
        }
    }

    /// Returns whether anything on screen changed.
    fn event(&mut self, event: PlayerEvent) -> bool {
        match event {
            PlayerEvent::Position(p) if !self.view.loading => {
                // The seek bar shows whole seconds, so don't redraw more often than that.
                let changed = p.floor() != self.view.position.floor();
                self.view.position = p;
                if p > 1.0 {
                    self.failures = 0;
                }
                return changed;
            }
            PlayerEvent::Duration(d) if !self.view.loading => self.view.duration = d,
            PlayerEvent::Playing(p) => self.view.playing = p,
            PlayerEvent::TrackEnded if !self.view.loading => {
                if self.queue.next() {
                    self.restart();
                }
            }
            PlayerEvent::TrackFailed(e) if !self.view.loading => self.track_failed(e),
            PlayerEvent::AudioDeviceLost => {
                self.report(Err("The audio device was lost. Press Play to retry.".into()));
                let done = self.player.stop().map_err(|e| e.to_string());
                self.report(done);
            }
            PlayerEvent::Error(e) => self.view.error = Some(e),
            _ => return false,
        }
        true
    }

    /// Stop what is playing and resolve the selected track.
    fn restart(&mut self) {
        self.load_id += 1;
        let done = self.player.stop().map_err(|e| e.to_string());
        self.view.error = None;
        self.report(done);
        self.view.current = self.queue.current_index();
        self.view.position = 0.0;
        self.view.duration = 0.0;
        let Some(video_id) = self.queue.current().map(|s| s.video_id.clone()) else {
            self.view.loading = false;
            return;
        };
        self.view.loading = true;
        let (id, engine, replies) = (self.load_id, self.engine.clone(), self.replies.clone());
        self.runtime.spawn(async move {
            let _ = replies.send(Reply::Stream(id, engine.resolve(&video_id).await));
        });
    }

    fn track_failed(&mut self, error: String) {
        self.failures += 1;
        if self.failures < MAX_FAILURES && self.queue.next() {
            self.restart();
        }
        self.view.error = Some(error);
    }

    fn seek(&mut self, to: f64) {
        let done = self.player.seek(to).map_err(|e| e.to_string());
        if done.is_ok() {
            self.view.position = to;
        }
        self.report(done);
    }

    fn queue_changed(&mut self) {
        self.view.queue = Arc::new(self.queue.items().to_vec());
        self.view.current = self.queue.current_index();
    }

    fn report(&mut self, result: Result<(), String>) {
        if let Err(e) = result {
            self.view.error = Some(e);
        }
    }
}
