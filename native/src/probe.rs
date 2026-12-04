//! `LIMUSIC_FRAME_PROBE=1`: what drawing costs, for measuring an effect before it stays (D6).
//! Every 2 s that drew anything, the log gets the frames drawn, the gap between frames while they
//! came back to back, the CPU time each took to build, lay out and paint the window (p50 / p95 /
//! max, ms), and the process's CPU over those 2 s. Off, it costs one relaxed load per frame.

use std::cell::RefCell;
use std::sync::LazyLock;
use std::time::Instant;

use gpui::{canvas, prelude::*};

static ON: LazyLock<bool> = LazyLock::new(|| std::env::var_os("LIMUSIC_FRAME_PROBE").is_some());

struct Probe {
    began: Option<Instant>,
    /// When layout was done, and when prepaint was: the frame's three phases.
    laid: Option<Instant>,
    prepainted: Option<Instant>,
    phases: Vec<[f32; 3]>,
    last: Option<Instant>,
    gaps: Vec<f32>,
    draws: Vec<f32>,
    since: Instant,
    cpu: Option<f64>,
}

thread_local! {
    static PROBE: RefCell<Probe> = RefCell::new(Probe {
        began: None,
        laid: None,
        prepainted: None,
        phases: Vec::new(),
        last: None,
        gaps: Vec::new(),
        draws: Vec::new(),
        since: Instant::now(),
        cpu: cpu_secs(),
    });
}

/// At the top of the window's root render: a frame starts.
pub fn begin() {
    if !*ON {
        return;
    }
    let now = Instant::now();
    PROBE.with_borrow_mut(|p| {
        // Back to back only: an idle window draws once in a while, which says nothing.
        if let Some(gap) = p.last.map(|l| ms(now - l)).filter(|g| *g < 100.) {
            p.gaps.push(gap);
        }
        p.last = Some(now);
        p.began = Some(now);
        if p.since.elapsed().as_secs_f32() >= 2. {
            report(p);
        }
    });
}

/// The root's first child: its prepaint comes once layout is done, its paint once prepaint is.
pub fn mark() -> impl IntoElement {
    canvas(
        |_, _, _| {
            if *ON {
                PROBE.with_borrow_mut(|p| p.laid = Some(Instant::now()));
            }
        },
        |_, _, _, _| {
            if *ON {
                PROBE.with_borrow_mut(|p| p.prepainted = Some(Instant::now()));
            }
        },
    )
    .absolute()
    .size_0()
}

/// The root's last child: painted after everything else in it, so the frame's work is done.
pub fn end() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, _, _| {
            if !*ON {
                return;
            }
            PROBE.with_borrow_mut(|p| {
                if let Some(b) = p.began.take() {
                    let now = Instant::now();
                    p.draws.push(ms(now - b));
                    if let (Some(l), Some(pp)) = (p.laid.take(), p.prepainted.take()) {
                        let phase = [ms(l - b), ms(pp - l), ms(now - pp)];
                        // One slow frame is the hitch someone sees: name it on the spot.
                        if ms(now - b) > 30. {
                            tracing::info!(
                                "probe: slow frame {:.0} ms (layout {:.0} / prepaint {:.0} / paint {:.0})",
                                ms(now - b),
                                phase[0],
                                phase[1],
                                phase[2]
                            );
                        }
                        p.phases.push(phase);
                    }
                }
            })
        },
    )
    .absolute()
    .size_0()
}

/// Logs whenever the main thread was busy for more than 50 ms outside a frame too (an event handler,
/// a decode, a lock): a 10 ms timer that wakes late by that much was blocked.
pub fn watch(cx: &mut gpui::App) {
    if !*ON {
        return;
    }
    cx.spawn(async move |cx| loop {
        let t = Instant::now();
        cx.background_executor().timer(std::time::Duration::from_millis(10)).await;
        let late = ms(t.elapsed()) - 10.;
        if late > 50. {
            tracing::info!("probe: main thread blocked {late:.0} ms");
        }
    })
    .detach();
}

fn report(p: &mut Probe) {
    let wall = p.since.elapsed().as_secs_f64();
    let cpu = cpu_secs();
    if !p.draws.is_empty() {
        let pct = cpu.zip(p.cpu).map_or(-1., |(now, then)| (now - then) / wall * 100.);
        let (g, d) = (stats(&mut p.gaps), stats(&mut p.draws));
        tracing::info!(
            "probe: {} frames in {wall:.1}s, gap {:.1}/{:.1}/{:.1} ms, draw {:.2}/{:.2}/{:.2} ms, cpu {pct:.0}%",
            p.draws.len(),
            g.0,
            g.1,
            g.2,
            d.0,
            d.1,
            d.2
        );
    }
    if !p.phases.is_empty() {
        let n = p.phases.len() as f32;
        let avg = |i: usize| p.phases.iter().map(|x| x[i]).sum::<f32>() / n;
        tracing::info!(
            "probe: mean layout {:.2} / prepaint {:.2} / paint {:.2} ms",
            avg(0),
            avg(1),
            avg(2)
        );
    }
    p.gaps.clear();
    p.draws.clear();
    p.phases.clear();
    p.since = Instant::now();
    p.cpu = cpu;
}

fn stats(v: &mut [f32]) -> (f32, f32, f32) {
    if v.is_empty() {
        return (0., 0., 0.);
    }
    v.sort_by(f32::total_cmp);
    let at = |q: f32| v[((v.len() - 1) as f32 * q).round() as usize];
    (at(0.5), at(0.95), v[v.len() - 1])
}

fn ms(d: std::time::Duration) -> f32 {
    d.as_secs_f32() * 1000.
}

/// User + system CPU seconds of this process (Linux; elsewhere the log says -1%).
fn cpu_secs() -> Option<f64> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // Fields after the command name, which sits in parentheses and may hold spaces.
    let rest = &stat[stat.rfind(')')? + 2..];
    let f: Vec<&str> = rest.split(' ').collect();
    let ticks = f.get(11)?.parse::<f64>().ok()? + f.get(12)?.parse::<f64>().ok()?;
    Some(ticks / 100.)
}

#[cfg(test)]
mod tests {
    #[test]
    fn stats_are_p50_p95_max() {
        let mut v: Vec<f32> = (1..=100).map(|i| i as f32).rev().collect();
        assert_eq!(super::stats(&mut v), (51., 95., 100.));
        // `/proc` is Linux only; elsewhere the probe logs -1% for CPU.
        assert_eq!(super::cpu_secs().is_some(), cfg!(target_os = "linux"));
    }
}
