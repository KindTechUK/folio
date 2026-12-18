//! SPIKE S8. Keeps the call track in step with the microphone track.
//!
//! The microphone is the clock: every time the recorder writes `n` microphone
//! samples, the call track writes `n` samples too, taken from what the
//! loopback delivered, or silence when it delivered nothing. Loopback sends no
//! packets while nothing plays (WASAPI, Vibe #1592), and its clock drifts
//! against the microphone's, so the call track can't simply be written as it
//! arrives.
//!
//! After an underrun it waits for `target` samples before playing again, so
//! jitter between the two devices' callbacks doesn't chop speech into pieces.
//! If more than `max` piles up (the loopback clock runs fast, or the recorder
//! stalled), the oldest is dropped back to `target`.
//!
//! No Tauri types here: the spike's bench (`spikes/s8-call-capture`) includes
//! this file too.

use std::collections::VecDeque;

pub struct Aligner {
    fifo: VecDeque<f32>,
    target: usize,
    max: usize,
    buffering: bool,
    /// Samples of silence written because the loopback had nothing.
    pub padded: u64,
    /// Samples dropped because too much piled up.
    pub dropped: u64,
    /// Samples the loopback delivered.
    pub received: u64,
}

impl Aligner {
    /// `target` and `max` in samples (at 16 kHz: 960 = 60 ms).
    pub fn new(target: usize, max: usize) -> Self {
        assert!(max > target);
        Self {
            fifo: VecDeque::with_capacity(max * 2),
            target,
            max,
            buffering: true,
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
            let excess = self.fifo.len() - self.target;
            self.fifo.drain(..excess);
            self.dropped += excess as u64;
        }
    }

    /// The microphone wrote `n` samples: append the call track's `n`.
    pub fn take(&mut self, n: usize, out: &mut Vec<f32>) {
        if self.buffering && self.fifo.len() < self.target {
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
    }

    /// Samples waiting: the call track's current lag behind the microphone.
    #[allow(dead_code)] // The spike's probe reads it.
    pub fn queued(&self) -> usize {
        self.fifo.len()
    }
}
