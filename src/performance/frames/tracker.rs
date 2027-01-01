//! A single selected process can present several independent swap chains.
//! Never sum those rates. Prefer the busiest live chain in the last second.
use super::{Generation, stream::Present};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const STALE: Duration = Duration::from_secs(2);
const RECENT: Duration = Duration::from_secs(1);
const MAX_CHAINS: usize = 16;
const MAX_INTERVALS: usize = 32768;
const LOW_WINDOW: f64 = 30_000.;

#[derive(Clone, Debug)]
pub struct Stats {
    pub fps: f64,
    pub mean_ms: f64,
    pub low: Option<f64>,
    pub point_one_low: Option<f64>,
    pub render_ms: Option<f64>,
    pub display_ms: Option<f64>,
    pub(crate) generation: Option<(Generation, Instant)>,
    pub samples: usize,
    pub recent_ms: Vec<f32>,
    pub received: Instant,
}

impl Stats {
    pub fn fresh(&self) -> bool {
        self.received.elapsed() < STALE
    }

    /// Expire independently of the last FPS reading, including when a game
    /// pauses and the viewer is holding a previously published snapshot.
    pub fn reported_generation(&self) -> Option<Generation> {
        self.generation
            .filter(|(_, received)| received.elapsed() < RECENT)
            .map(|(kind, _)| kind)
    }
}

struct Interval {
    timestamp_ms: f64,
    duration_ms: f64,
    render_ms: Option<f64>,
    display_ms: Option<f64>,
    generation: Option<Generation>,
    received: Instant,
}

struct Chain {
    address: String,
    frames: VecDeque<Interval>,
}

impl Chain {
    fn last(&self) -> &Interval {
        self.frames.back().expect("an active chain has a frame")
    }

    fn recent(&self) -> impl Iterator<Item = &Interval> + '_ {
        let start = self.last().timestamp_ms - RECENT.as_millis() as f64;
        self.frames
            .iter()
            .rev()
            .take_while(move |v| v.timestamp_ms > start)
    }

    fn stats(&self, count: usize, now: Instant) -> Stats {
        let mean_ms = self.recent().map(|v| v.duration_ms).sum::<f64>() / count as f64;
        let mean = |metric: fn(&Interval) -> Option<f64>| {
            let (total, n) = self
                .recent()
                .filter_map(metric)
                .fold((0., 0), |(sum, n), v| (sum + v, n + 1));
            (n > 0).then(|| total / n as f64)
        };
        let samples = self.frames.len();
        let (low, point_one_low) = if samples >= 100 {
            // RustBurner's low averages whole slow frames, then inverts the
            // duration. Partitioning avoids sorting the full 30 second window.
            let mut times: Vec<_> = self.frames.iter().map(|v| v.duration_ms).collect();
            (slowest_fps(&mut times, 100), slowest_fps(&mut times, 1000))
        } else {
            (None, None)
        };
        Stats {
            fps: 1000. / mean_ms,
            mean_ms,
            low,
            point_one_low,
            render_ms: mean(|v| v.render_ms),
            display_ms: mean(|v| v.display_ms),
            generation: self
                .recent()
                .take_while(|v| now.saturating_duration_since(v.received) < RECENT)
                .find_map(|v| Some((v.generation?, v.received))),
            samples,
            recent_ms: self
                .frames
                .iter()
                .skip(samples.saturating_sub(60))
                .map(|v| v.duration_ms as f32)
                .collect(),
            received: self.last().received,
        }
    }
}

pub(super) fn slowest_fps(times: &mut [f64], divisor: usize) -> Option<f64> {
    let count = times.len() / divisor;
    if count == 0 {
        return None;
    }
    let start = times.len() - count;
    times.select_nth_unstable_by(start, f64::total_cmp);
    Some(1000. * count as f64 / times[start..].iter().sum::<f64>())
}

#[derive(Default)]
pub(super) struct Tracker {
    chains: Vec<Chain>,
}

impl Tracker {
    pub(super) fn record(&mut self, row: Present<'_>, now: Instant) {
        self.chains.retain(|c| {
            now.saturating_duration_since(c.last().received) < STALE
                && row.timestamp_ms - c.last().timestamp_ms < STALE.as_millis() as f64
        });
        let index = match self
            .chains
            .iter()
            .position(|c| c.address.eq_ignore_ascii_case(row.swap_chain))
        {
            Some(i) => i,
            None if self.chains.len() >= MAX_CHAINS => return,
            None => {
                self.chains.push(Chain {
                    address: row.swap_chain.to_owned(),
                    frames: VecDeque::new(),
                });
                self.chains.len() - 1
            }
        };
        let frames = &mut self.chains[index].frames;
        if let Some(last) = frames.back_mut()
            && row.timestamp_ms <= last.timestamp_ms
        {
            // One present can have multiple display instances in the default
            // CSV. Preserve an explicit generation label in either order, but
            // don't count the interval twice or renew its original timestamp.
            if row.timestamp_ms == last.timestamp_ms && row.generation.is_some() {
                last.generation = row.generation;
            }
            return;
        }
        while frames.front().is_some_and(|v| {
            row.timestamp_ms - v.timestamp_ms >= LOW_WINDOW
                || now.saturating_duration_since(v.received)
                    >= Duration::from_millis(LOW_WINDOW as u64)
                || frames.len() >= MAX_INTERVALS
        }) {
            frames.pop_front();
        }
        frames.push_back(Interval {
            timestamp_ms: row.timestamp_ms,
            duration_ms: row.duration_ms,
            render_ms: row.render_ms,
            display_ms: row.display_ms,
            generation: row.generation,
            received: now,
        });
    }

    pub(super) fn stats(&self, now: Instant) -> Option<Stats> {
        let (count, chain) = self
            .chains
            .iter()
            .filter(|c| now.saturating_duration_since(c.last().received) < STALE)
            .map(|c| (c.recent().count(), c))
            .filter(|(count, _)| *count >= 2)
            .max_by_key(|(count, c)| (*count, c.frames.len()))?;
        Some(chain.stats(count, now))
    }
}
