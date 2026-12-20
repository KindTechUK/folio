//! SPIKE S8. Removes the call's sound from the microphone when the call plays
//! on speakers: WebRTC's echo canceller (AEC3) in sonora, a pure-Rust port
//! (BSD-3-Clause, no build script, no network crates).
//!
//! The call track is the reference ("render"); the microphone is cleaned
//! ("capture"), 10 ms at a time at 16 kHz. AEC3 finds the delay between the
//! two itself, but only removes an echo that comes after its reference.
//! `capture_delay` holds the microphone back so the reference always leads,
//! whatever jitter the call track's buffer (`align.rs`) adds: Sokki found an
//! echo 40 ms early lost 11 dB of cancellation, and fixed it with a 150 ms
//! lead (`feynnon/sokki@3b700d1:crates/meeting-core/src/aec.rs#L1-L20`).
//!
//! No Tauri types here: the spike's bench includes this file too.

use std::collections::VecDeque;

use sonora::config::EchoCanceller as Aec3;
use sonora::{AudioProcessing, Config, StreamConfig};

pub const FRAME: usize = 160; // 10 ms at 16 kHz

pub struct EchoCanceller {
    apm: AudioProcessing,
    delay: VecDeque<f32>,
    capture_delay: usize,
    out: Vec<f32>,
    /// Time spent in AEC3, for the CPU figures.
    pub busy: std::time::Duration,
    /// Frames cancelled, and frames passed through (headphones).
    pub frames: u64,
    pub bypassed: u64,
}

impl EchoCanceller {
    /// `noise_suppression`: also run WebRTC's noise suppressor on the microphone.
    pub fn new(capture_delay: usize, noise_suppression: bool) -> Self {
        let config = Config {
            echo_canceller: Some(Aec3::default()),
            noise_suppression: noise_suppression.then(Default::default),
            ..Default::default()
        };
        let stream = StreamConfig::new(16_000, 1);
        let apm = AudioProcessing::builder()
            .config(config)
            .capture_config(stream)
            .render_config(stream)
            .build();
        Self {
            apm,
            delay: std::iter::repeat_n(0.0, capture_delay).collect(),
            capture_delay,
            out: vec![0.0; FRAME],
            busy: Default::default(),
            frames: 0,
            bypassed: 0,
        }
    }

    /// One 10 ms frame of each; returns the microphone frame, held back by
    /// `capture_delay` and, if `cancel`, with the echo removed.
    pub fn process(&mut self, render: &[f32], capture: &[f32], cancel: bool) -> &[f32] {
        debug_assert_eq!(render.len(), FRAME);
        debug_assert_eq!(capture.len(), FRAME);
        self.delay.extend(capture.iter().copied());
        let held: Vec<f32> = self.delay.drain(..FRAME).collect();
        if !cancel {
            self.out.copy_from_slice(&held);
            self.bypassed += 1;
            return &self.out;
        }
        let t = std::time::Instant::now();
        let mut scratch = [0.0f32; FRAME];
        let _ = self.apm.process_render_f32(&[render], &mut [&mut scratch]);
        if self.apm.process_capture_f32(&[&held], &mut [&mut self.out]).is_err() {
            self.out.copy_from_slice(&held);
        }
        self.busy += t.elapsed();
        self.frames += 1;
        &self.out
    }

    /// What is still held back, uncancelled; the delay starts again from silence.
    pub fn drain(&mut self) -> Vec<f32> {
        let held: Vec<f32> = self.delay.drain(..).collect();
        self.delay.extend(std::iter::repeat_n(0.0, self.capture_delay));
        held
    }

    /// Echo return loss enhancement (dB) and the delay AEC3 found (ms).
    pub fn stats(&self) -> (Option<f64>, Option<i32>) {
        let s = self.apm.statistics();
        (s.echo_return_loss_enhancement, s.delay_median_ms.or(s.delay_ms))
    }
}
