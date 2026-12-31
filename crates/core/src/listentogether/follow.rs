//! Staying in step with a room: where it is right now ([`RoomClock`]), and what this player does
//! about not being there ([`Follow`]). No I/O and no clock of its own, so a test can run both.
//! The phone has the same two, `RoomFollow.kt` and `ServerClock.kt`: a change goes in both.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The least time off, in ms, that a jump mends. A nudge takes this back in 6 s, and two players
/// further apart in one room sound like an echo.
pub const JUMP: f64 = 60.0;
/// The least time off that is mended at all: two rooms apart nobody hears less.
const NUDGE: f64 = 15.0;
/// How much faster or slower a nudge plays. A sixth of a semitone, the pitch moves with it.
const RATE: f64 = 0.01;
/// Up to this far off, a jump waits for the audio it goes to: that is on its way already, and asking
/// for it again takes longer than the wait.
const SOON: f64 = 5_000.0;
/// How far two reads of a player may be from the time between them for it to count as running.
const STEADY: f64 = 30.0;
/// And for the reads to be exact, this many in a row; or this many at all, from one that never is.
const EXACT: f64 = 8.0;
const SURE: u32 = 3;
const SURE_ANYWAY: u32 = 12;
/// This far off, in ms, needs no exact read.
const FAR: f64 = 500.0;
/// Between a jump and the next one, doubled each time until the player stays in step for [`CALM`]: a
/// connection that cannot keep up, or a sound card that is vague about where it is, would otherwise
/// skip all the time.
const WAIT: Duration = Duration::from_millis(1500);
const WAIT_MAX: Duration = Duration::from_secs(60);
const CALM: Duration = Duration::from_secs(5);

/// Something this player does that takes a while before it is heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    /// Open the song, or ask for another part of it.
    Load,
    /// To audio that is here.
    Seek,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    Stay,
    /// Jump here (ms). [`Follow`] takes it as done.
    Seek(f64),
}

/// How a guest's player keeps to the room: far off it jumps, close by it plays a touch faster or
/// slower, which nobody hears. A jump aims past the room by what the last one took to be heard.
#[derive(Debug)]
pub struct Follow {
    /// The last read, to tell a player that runs from one that waits for data.
    last: Option<(Instant, f64)>,
    /// Reads since it started, and how many of the last ones in a row ran with the clock.
    reads: u32,
    exact: u32,
    /// Asked for and not heard yet.
    pending: Option<Move>,
    load: Cost,
    seek: Cost,
    rate: f64,
    wait: Duration,
    next: Option<Instant>,
    /// Since when it is close enough to need no jump.
    calm: Option<Instant>,
}

/// What a [`Move`] takes to be heard, in ms.
#[derive(Debug)]
struct Cost {
    ms: f64,
    /// Told by one, and not a guess.
    known: bool,
}

impl Cost {
    /// The last one took `off` longer than it was given. No two take the same, so once there is one
    /// to go by the next ones only pull it their way.
    fn learn(&mut self, off: f64) {
        let off = if self.known { off / 2.0 } else { off };
        *self = Cost { ms: (self.ms + off).clamp(0.0, 3000.0), known: true };
    }
}

impl Default for Follow {
    fn default() -> Self {
        Follow {
            last: None,
            reads: 0,
            exact: 0,
            pending: None,
            load: Cost { ms: 300.0, known: false },
            seek: Cost { ms: 100.0, known: false },
            rate: 1.0,
            wait: WAIT,
            next: None,
            calm: None,
        }
    }
}

impl Follow {
    /// The speed to play at now.
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// Where to aim so that the player is at `target` by the time it is heard.
    pub fn aim(&mut self, how: Move, target: f64) -> f64 {
        self.pending = Some(how);
        self.rest();
        target + if how == Move::Load { self.load.ms } else { self.seek.ms }
    }

    /// Paused, stopped, or not following: nothing read before counts any more.
    pub fn rest(&mut self) {
        self.last = None;
        self.reads = 0;
        self.exact = 0;
        self.rate = 1.0;
    }

    /// The host moved: the next jump need not wait for the last ones to settle.
    pub fn moved(&mut self) {
        self.next = None;
        self.wait = WAIT;
    }

    /// One look, several a second: the player is at `here` with the audio up to `ready`, the room
    /// at `target`, all in ms.
    pub fn tick(&mut self, now: Instant, here: f64, ready: f64, target: f64) -> Act {
        let last = self.last.replace((now, here));
        let Some((at, was)) = last else { return Act::Stay };
        let slip = (here - was - now.duration_since(at).as_secs_f64() * 1000.0 * self.rate).abs();
        self.reads += 1;
        self.exact = if slip < EXACT { self.exact + 1 } else { 0 };
        if slip >= STEADY {
            return Act::Stay;
        }
        let off = target - here;
        // Just started, a player says roughly where it is and gets it right within a second.
        if self.exact < SURE && self.reads < SURE_ANYWAY && off.abs() < FAR {
            return Act::Stay;
        }
        // What is left over is what the last jump took longer, or shorter, than it was given.
        match self.pending.take() {
            Some(Move::Load) => self.load.learn(off),
            Some(Move::Seek) => self.seek.learn(off),
            None => {}
        }
        if off.abs() >= JUMP {
            self.calm = None;
            let there = target + self.seek.ms < ready;
            if self.next.map_or(true, |at| now >= at) && (there || off > SOON) {
                self.next = Some(now + self.wait);
                self.wait = (self.wait * 2).min(WAIT_MAX);
                let how = if there { Move::Seek } else { Move::Load };
                return Act::Seek(self.aim(how, target));
            }
        } else if now.duration_since(*self.calm.get_or_insert(now)) >= CALM {
            self.wait = WAIT;
        }
        // Once started, on until it is there: stopping at the edge would start it again and again.
        let near = if self.rate == 1.0 { NUDGE } else { 4.0 };
        self.rate = if off.abs() < near || (self.rate - 1.0) * off < 0.0 {
            1.0
        } else {
            1.0 + RATE.copysign(off)
        };
        Act::Stay
    }
}

/// A place in the song and when it was there.
#[derive(Debug, Clone, Copy)]
struct Spot {
    position_ms: i64,
    at: At,
    playing: bool,
}

/// A time in ms.
#[derive(Debug, Clone, Copy)]
enum At {
    Server(f64),
    /// Ours, by [`RoomClock::mono`].
    Here(f64),
}

/// Where the room is. The server's time is read off what it stamps, this computer's own wall clock
/// is never asked: people's clocks are wrong by seconds.
#[derive(Debug)]
pub struct RoomClock {
    start: Instant,
    asked: VecDeque<Instant>,
    /// The last few pings: the round trip, and the server's time less ours by it. The quickest one
    /// is the one to believe, since nothing held it up.
    trips: VecDeque<(f64, Option<f64>)>,
    /// The server's time less ours as a message of its own got here, by the quickest of those. For
    /// a server that does not stamp its pings.
    ahead_ms: Option<f64>,
    /// A new connection: the next stamp counts whatever the last one said.
    renew: bool,
    spot: Option<Spot>,
}

impl Default for RoomClock {
    fn default() -> Self {
        RoomClock {
            start: Instant::now(),
            asked: VecDeque::new(),
            trips: VecDeque::new(),
            ahead_ms: None,
            renew: false,
            spot: None,
        }
    }
}

impl RoomClock {
    pub fn asked(&mut self, now: Instant) {
        self.asked.push_back(now);
    }

    /// A ping came back. `stamp_ms`: the server's time as it answered, 0 from one that doesn't say.
    pub fn answered(&mut self, stamp_ms: i64, now: Instant) {
        let Some(at) = self.asked.pop_front() else { return };
        let trip = now.duration_since(at).as_secs_f64() * 1000.0;
        let ahead = (stamp_ms > 0).then(|| stamp_ms as f64 + trip / 2.0 - self.mono(now));
        self.trips.push_back((trip, ahead));
        if self.trips.len() > 6 {
            self.trips.pop_front();
        }
    }

    fn quickest(&self) -> Option<(f64, Option<f64>)> {
        self.trips.iter().copied().min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// What a message takes one way, in ms.
    pub fn one_way(&self) -> f64 {
        // More than a second is not the way there: a server that was busy, a computer that slept.
        self.quickest().map_or(0.0, |(trip, _)| trip.min(1000.0) / 2.0)
    }

    fn mono(&self, now: Instant) -> f64 {
        now.duration_since(self.start).as_secs_f64() * 1000.0
    }

    /// The server's time, once anything told.
    fn server(&self, now: Instant) -> Option<f64> {
        let ahead = self.quickest().and_then(|(_, ahead)| ahead);
        let ahead = ahead.or_else(|| self.ahead_ms.map(|a| a + self.one_way()))?;
        Some(self.mono(now) + ahead)
    }

    /// The server read its own clock as it sent a message that is here now.
    pub fn sent_at(&mut self, stamp_ms: i64, now: Instant) {
        if stamp_ms > 0 {
            let ahead = stamp_ms as f64 - self.mono(now);
            let known = self.ahead_ms.filter(|_| !std::mem::take(&mut self.renew));
            self.ahead_ms = Some(known.map_or(ahead, |a| a.max(ahead)));
        }
    }

    /// Host: the server's time as a message sent now gets there, 0 while it isn't known.
    pub fn arrival(&self, now: Instant) -> i64 {
        self.server(now).map_or(0, |t| (t + self.one_way()) as i64)
    }

    /// The room is at `position_ms`. `stamp_ms`: when it was, 0 for a message that does not say,
    /// which is then taken as sent just now.
    pub fn heard(&mut self, position_ms: i64, stamp_ms: i64, playing: bool, now: Instant) {
        let at = if stamp_ms > 0 && self.server(now).is_some() {
            At::Server(stamp_ms as f64)
        } else {
            At::Here(self.mono(now) - self.one_way())
        };
        self.spot = Some(Spot { position_ms, at, playing });
    }

    /// The room goes by this from now on.
    pub fn said(&mut self, position_ms: i64, playing: bool, now: Instant) {
        self.spot = Some(Spot { position_ms, at: At::Here(self.mono(now)), playing });
    }

    /// Where the room is, in ms, and whether it plays. `None` before it said anything.
    pub fn room_at(&self, now: Instant) -> Option<(f64, bool)> {
        let s = self.spot?;
        let since = match s.at {
            _ if !s.playing => 0.0,
            At::Server(at) => self.server(now).map_or(0.0, |t| t - at),
            At::Here(at) => self.mono(now) - at,
        };
        Some((s.position_ms as f64 + since.max(0.0), s.playing))
    }

    /// Whether the room plays, for a message that does not say.
    pub fn plays(&self) -> bool {
        self.spot.is_some_and(|s| s.playing)
    }

    /// The connection is a new one: the way there may be another.
    pub fn reconnected(&mut self) {
        self.asked.clear();
        self.trips.clear();
        self.renew = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A player that takes a while over everything, as a real one does.
    struct Sim {
        pos: f64,
        /// Silent until here, ms from the start.
        silent_to: f64,
        /// The audio it has, coming in at four times the speed it plays.
        ready: f64,
        load: f64,
        seek: f64,
    }

    /// Runs `follow` for `secs` against a room that plays from `room`. Returns how far off it is
    /// every quarter second, and how often it jumped.
    fn run(f: &mut Follow, s: &mut Sim, room: f64, secs: u32) -> (Vec<f64>, usize) {
        let t0 = Instant::now();
        let (mut offs, mut jumps) = (Vec::new(), 0);
        for i in 0..secs * 4 {
            let t = f64::from(i) * 250.0;
            let target = room + t;
            match f.tick(t0 + Duration::from_millis(u64::from(i) * 250), s.pos, s.ready, target) {
                Act::Seek(to) => {
                    jumps += 1;
                    // Past what it has, it opens the song again there.
                    let past = to > s.ready;
                    s.silent_to = t + if past { s.load } else { s.seek };
                    s.ready = if past { to } else { s.ready };
                    s.pos = to;
                }
                Act::Stay => {}
            }
            offs.push(target - s.pos);
            let heard = (t + 250.0 - s.silent_to).clamp(0.0, 250.0);
            s.pos += heard * f.rate();
            s.ready += heard * 4.0;
        }
        (offs, jumps)
    }

    #[test]
    fn a_joiner_is_in_step_within_seconds_and_stays() {
        for (load, seek) in [(300.0, 100.0), (2400.0, 350.0), (60.0, 20.0)] {
            let mut f = Follow::default();
            let mut s = Sim { pos: 0.0, silent_to: load, ready: 0.0, load, seek };
            s.pos = f.aim(Move::Load, 60_000.0);
            s.ready = s.pos;
            let (offs, jumps) = run(&mut f, &mut s, 60_000.0, 40);
            assert!(jumps <= 2, "{jumps} jumps, load {load}");
            assert!(offs[24..].iter().all(|o| o.abs() < JUMP), "in step after 6 s: {offs:?}");
            assert!(offs[48..].iter().all(|o| o.abs() < NUDGE), "and exactly so: {offs:?}");
            assert_eq!(f.rate(), 1.0, "at the song's own speed");

            // It knows its player by now: the next song starts in step.
            s.silent_to = s.load;
            s.pos = f.aim(Move::Load, 0.0);
            s.ready = s.pos;
            let (offs, jumps) = run(&mut f, &mut s, 0.0, 10);
            assert_eq!(jumps, 0, "load {load}");
            assert!(offs[20..].iter().all(|o| o.abs() < NUDGE), "{offs:?}");
        }
    }

    #[test]
    fn a_connection_that_cannot_keep_up_is_not_skipped_all_the_time() {
        let mut f = Follow::default();
        let (t0, mut jumps, mut target, mut pos) = (Instant::now(), 0, 0.0, 0.0);
        for i in 0..1200u64 {
            // It loses a second in every five.
            let runs = i % 20 < 16;
            let at = t0 + Duration::from_millis(i * 250);
            if let Act::Seek(to) = f.tick(at, pos, f64::INFINITY, target) {
                jumps += 1;
                pos = to;
            }
            pos += if runs { 250.0 * f.rate() } else { 0.0 };
            target += 250.0;
        }
        assert!((5..=12).contains(&jumps), "{jumps} jumps in five minutes");
    }

    #[test]
    fn a_sound_card_that_is_vague_about_where_it_is_does_not_make_it_skip() {
        let mut f = Follow::default();
        let (t0, mut jumps, mut target, mut pos) = (Instant::now(), 0, 0.0, 0.0);
        for i in 0..1200u64 {
            // What it says runs slow for a second and a half, then catches up at once.
            let said = pos + 100.0 - (i % 6) as f64 * 25.0;
            if let Act::Seek(to) =
                f.tick(t0 + Duration::from_millis(i * 250), said, f64::INFINITY, target)
            {
                jumps += 1;
                pos = to - 100.0;
            }
            pos += 250.0 * f.rate();
            target += 250.0;
        }
        assert!(jumps <= 9, "{jumps} jumps in five minutes");
    }

    #[test]
    fn a_player_that_waits_for_data_is_left_alone() {
        let mut f = Follow::default();
        let t0 = Instant::now();
        for i in 0..40u64 {
            let act = f.tick(t0 + Duration::from_millis(i * 250), 5_000.0, 9_500.0, 9_000.0);
            assert_eq!(act, Act::Stay);
        }
    }

    #[test]
    fn the_room_is_where_the_server_says_whatever_the_way_there_took() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut c = RoomClock { start: t0, ..Default::default() };
        assert_eq!(c.room_at(at(0)), None);
        assert_eq!(c.one_way(), 0.0);
        c.asked(at(0));
        c.answered(0, at(80));
        assert_eq!(c.one_way(), 40.0);

        // The server's clock reads 1,000,000 at our 0. Stamped at 100, here 40 ms later.
        c.sent_at(1_000_100, at(140));
        c.heard(5_000, 1_000_100, true, at(140));
        let (pos, plays) = c.room_at(at(140)).unwrap();
        assert!(plays && (pos - 5_040.0).abs() < 0.5, "{pos}");
        // A second on, and a message held up for 700 ms changes nothing.
        c.sent_at(1_001_100, at(1_840));
        c.heard(6_000, 1_001_100, true, at(1_840));
        assert!((c.room_at(at(1_840)).unwrap().0 - 6_740.0).abs() < 0.5);
        // One without a stamp is from just now.
        c.heard(30_000, 0, true, at(2_000));
        assert!((c.room_at(at(2_000)).unwrap().0 - 30_040.0).abs() < 0.5);
        // Paused stands still.
        c.heard(31_000, 0, false, at(3_000));
        assert_eq!(c.room_at(at(9_000)), Some((31_000.0, false)));
        assert_eq!(c.arrival(at(9_000)), 1_009_040);

        // Pings that say the server's time need no other message, and a slow one is passed over.
        let mut c = RoomClock { start: t0, ..Default::default() };
        c.said(1_000, true, at(0));
        for (sent, back, stamp) in [(0, 900, 1_000_850), (1_000, 1_040, 1_001_020)] {
            c.asked(at(sent));
            c.answered(stamp, at(back));
        }
        assert_eq!(c.arrival(at(2_000)), 1_002_020);
        assert_eq!(c.room_at(at(2_000)), Some((3_000.0, true)), "what was said before stands");
        c.heard(50_000, 1_001_500, true, at(2_000));
        assert!((c.room_at(at(2_000)).unwrap().0 - 50_500.0).abs() < 0.5);
    }

    #[test]
    fn what_a_host_says_reads_back_as_said() {
        let t0 = Instant::now();
        let mut c = RoomClock { start: t0, ..Default::default() };
        c.asked(t0);
        c.answered(0, t0 + Duration::from_millis(60));
        let now = t0 + Duration::from_secs(1);
        c.said(12_000, true, now);
        assert_eq!(c.room_at(now), Some((12_000.0, true)));
        let later = c.room_at(now + Duration::from_millis(500)).unwrap().0;
        assert!((later - 12_500.0).abs() < 0.5);
    }
}
