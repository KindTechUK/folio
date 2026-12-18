//! SPIKE S8. Keeps the call track in step with the microphone track.
//!
//! The microphone is the clock: every time the recorder writes `n` microphone
//! samples, the call track writes `n` samples too, taken from what the
//! loopback delivered, or silence when it delivered nothing. Loopback sends no
//! packets while nothing plays (WASAPI, Vibe #1592), and its clock drifts
//! against the microphone's, so the call track can't simply be written as it
//! arrives.
//!
//! What waits here is how far the call track lags the microphone, and the
//! echo canceller needs the call to lead (`echo.rs`). So the lag is kept small:
//! - after an underrun it plays again once `target` samples are waiting;
//! - if, over a window of [`WINDOW`] samples taken, there was never less than
//!   `drift` waiting (the call's clock runs fast, or capture started early), the
//!   excess is dropped. The lowest level, not the current one, so a recorder
//!   that stalled for a moment and then catches up loses nothing;
//! - past `max` (a long stall) the oldest is dropped back to `target`.
//!
//! No Tauri types here: the spike's bench (`spikes/s8-call-capture`) includes
//! this file too.

use std::collections::VecDeque;

/// Samples taken between drift checks: 2 s at 16 kHz.
pub const WINDOW: usize = 32_000;

pub struct Aligner {
    fifo: VecDeque<f32>,
    target: usize,
    drift: usize,
    max: usize,
    buffering: bool,
    taken: usize,
    lowest: usize,
    /// Samples of silence written because the loopback had nothing.
    pub padded: u64,
    /// Samples dropped to keep the lag down.
    pub dropped: u64,
    /// Samples the loopback delivered.
    pub received: u64,
}

impl Aligner {
    /// In samples (at 16 kHz, 160 = 10 ms).
    pub fn new(target: usize, drift: usize, max: usize) -> Self {
        assert!(max > drift && drift >= target);
        Self {
            fifo: VecDeque::with_capacity(max * 2),
            target,
            drift,
            max,
            buffering: true,
            taken: 0,
            lowest: usize::MAX,
            padded: 0,
            dropped: 0,
            received: 0,
        }
    }

    /// Call audio, already at 16 kHz mono.
    pub fn push(&mut self, samples: &[f32]) {
        self.received += samples.len() as u64;
        self.fifo.extend(samples.iter().copied());
        if self.fifo.len() > self.max {
            self.drop_to(self.target);
        }
    }

    fn drop_to(&mut self, keep: usize) {
        let excess = self.fifo.len().saturating_sub(keep);
        self.fifo.drain(..excess);
        self.dropped += excess as u64;
    }

    /// The microphone wrote `n` samples: append the call track's `n`.
    pub fn take(&mut self, n: usize, out: &mut Vec<f32>) {
        self.lowest = self.lowest.min(self.fifo.len());
        self.taken += n;
        if self.taken >= WINDOW {
            if self.lowest != usize::MAX && self.lowest > self.drift {
                let keep = self.fifo.len() - (self.lowest - self.target);
                self.drop_to(keep);
            }
            self.taken = 0;
            self.lowest = usize::MAX;
        }
        if self.buffering && self.fifo.len() < self.target.max(1) {
            out.extend(std::iter::repeat_n(0.0, n));
            self.padded += n as u64;
            return;
        }
        self.buffering = false;
        let have = n.min(self.fifo.len());
        out.extend(self.fifo.drain(..have));
        if have < n {
            out.extend(std::iter::repeat_n(0.0, n - have));
            self.padded += (n - have) as u64;
            self.buffering = true;
        }
    }

    /// Forget what arrived while the recording was paused.
    pub fn clear(&mut self) {
        self.fifo.clear();
        self.buffering = true;
        self.taken = 0;
        self.lowest = usize::MAX;
    }

    /// Samples waiting: the call track's current lag behind the microphone.
    #[allow(dead_code)] // The spike's probe reads it.
    pub fn queued(&self) -> usize {
        self.fifo.len()
    }
}
