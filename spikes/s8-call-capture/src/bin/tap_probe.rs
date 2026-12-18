//! Spike S8 macOS probe for the Core Audio process tap the prototype uses.
//!
//! tap_probe permission
//!     The system-audio permission (asked without prompting) and the default output.
//! tap_probe self-test SECONDS WAV OUT_DIR
//!     Silent: this process plays WAV through a tap of itself that keeps the
//!     sound off the speakers, captures it back, and runs it through the call
//!     track's jitter buffer on a 10 ms clock, as the recorder would. Reports
//!     the format, callbacks, zero runs and the lag against what was played.
//!     Needs the permission (the first run may show macOS's prompt).
//! tap_probe global SECONDS OUT_DIR
//!     Records everything the Mac plays except this process: the prototype's
//!     own tap. Not silent if something is playing; it records it.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("macOS only");
}

#[cfg(target_os = "macos")]
#[path = "../../../../app/src-tauri/src/call_capture/macos_tap.rs"]
mod macos_tap;

#[cfg(target_os = "macos")]
fn main() {
    probe::main()
}

#[cfg(target_os = "macos")]
mod probe {
    use super::macos_tap::{self, Tap};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use s8_call_capture::align::Aligner;
    use std::path::PathBuf;
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};

    const SR: u32 = 16_000;

    fn write_wav(path: &std::path::Path, samples: &[f32]) {
        let spec = hound::WavSpec { channels: 1, sample_rate: SR, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for s in samples {
            w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).unwrap();
        }
        w.finalize().unwrap();
    }

    struct Capture {
        _stream: cpal::Stream,
        rx: mpsc::Receiver<(Instant, Vec<f32>)>,
        rate: u32,
        channels: u16,
    }

    fn capture(tap: &Tap) -> Capture {
        let device = tap.device().expect("cpal can't see the tap's aggregate device");
        let supported = device.default_input_config().expect("tap input config");
        eprintln!("tap device format: {:?}", supported);
        let config: cpal::StreamConfig = supported.config();
        let (tx, rx) = mpsc::channel();
        let stream = device
            .build_input_stream::<f32, _, _>(
                config.clone(),
                move |data: &[f32], _| {
                    let _ = tx.send((Instant::now(), data.to_vec()));
                },
                |e| eprintln!("tap stream error: {e}"),
                None,
            )
            .expect("build tap input stream");
        stream.play().expect("start tap");
        Capture { _stream: stream, rx, rate: config.sample_rate, channels: config.channels }
    }

    /// Callbacks for `seconds`, through the resampler and the call track's jitter buffer.
    fn run(cap: &Capture, seconds: f64) -> serde_json::Value {
        let mut resampler = engine::StreamResampler::new(cap.rate, cap.channels).unwrap();
        let aligner = Arc::new(Mutex::new(Aligner::new(0, 640, 32_000)));
        let (mut track, mut raw) = (Vec::new(), Vec::new());
        let start = Instant::now();
        let mut callbacks = 0usize;
        let mut gaps_ms = Vec::new();
        let mut last: Option<Instant> = None;
        let mut ticks = 0u64;
        let mut lags = Vec::new();
        while start.elapsed().as_secs_f64() < seconds {
            while let Ok((at, frames)) = cap.rx.try_recv() {
                callbacks += 1;
                if let Some(l) = last {
                    gaps_ms.push(at.duration_since(l).as_secs_f64() * 1000.0);
                }
                last = Some(at);
                let out = resampler.push(&frames).unwrap();
                raw.extend_from_slice(&out);
                aligner.lock().unwrap().push(&out);
            }
            // The microphone's clock stand-in: 10 ms of track per 10 ms of wall clock.
            let due = (start.elapsed().as_secs_f64() * 100.0) as u64;
            while ticks < due {
                let mut a = aligner.lock().unwrap();
                a.take(160, &mut track);
                lags.push(a.queued());
                ticks += 1;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let a = aligner.lock().unwrap();
        let zeros = raw.iter().filter(|s| **s == 0.0).count();
        let peak = raw.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        gaps_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let pct = |v: &[f64], p: f64| v.get(((v.len() as f64 - 1.0) * p) as usize).copied().unwrap_or(0.0);
        lags.sort();
        serde_json::json!({
            "seconds": seconds,
            "device_rate": cap.rate,
            "device_channels": cap.channels,
            "callbacks": callbacks,
            "callback_gap_ms_p50": pct(&gaps_ms, 0.5),
            "callback_gap_ms_p99": pct(&gaps_ms, 0.99),
            "callback_gap_ms_max": gaps_ms.last().copied().unwrap_or(0.0),
            "received_s": a.received as f64 / SR as f64,
            "track_s": track.len() as f64 / SR as f64,
            "padded_s": a.padded as f64 / SR as f64,
            "dropped_s": a.dropped as f64 / SR as f64,
            "queue_ms_p50": lags.get(lags.len() / 2).map(|q| *q as f64 / 16.0),
            "queue_ms_max": lags.last().map(|q| *q as f64 / 16.0),
            "exact_zero_fraction": zeros as f64 / raw.len().max(1) as f64,
            "peak": peak,
            "_track": track,
            "_raw": raw,
        })
    }

    /// Lag (ms) of `b` behind `a` with the best correlation, within ±`max_ms`.
    fn best_lag(a: &[f32], b: &[f32], max_ms: usize) -> (f64, f64) {
        let max = max_ms * 16;
        let n = a.len().min(b.len());
        let mut best = (0i64, f64::MIN);
        for lag in -(max as i64)..=(max as i64) {
            let mut s = 0.0f64;
            let (mut ea, mut eb) = (0.0f64, 0.0f64);
            for i in (0..n).step_by(4) {
                let j = i as i64 + lag;
                if j < 0 || j as usize >= n {
                    continue;
                }
                let (x, y) = (a[i] as f64, b[j as usize] as f64);
                s += x * y;
                ea += x * x;
                eb += y * y;
            }
            let c = s / (ea.sqrt() * eb.sqrt()).max(1e-12);
            if c > best.1 {
                best = (lag, c);
            }
        }
        (best.0 as f64 / 16.0, best.1)
    }

    fn own_process_object() -> u32 {
        use objc2_core_audio::*;
        let pid = std::process::id() as i32;
        let address = AudioObjectPropertyAddress {
            mSelector: kAudioHardwarePropertyTranslatePIDToProcessObject,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        };
        let mut out: AudioObjectID = 0;
        let mut size = 4u32;
        unsafe {
            AudioObjectGetPropertyData(
                kAudioObjectSystemObject as u32,
                std::ptr::NonNull::from(&address),
                4,
                &pid as *const i32 as *const std::ffi::c_void,
                std::ptr::NonNull::from(&mut size),
                std::ptr::NonNull::from(&mut out).cast(),
            );
        }
        out
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        match args.first().map(String::as_str) {
            Some("permission") => {
                println!("permission: {:?}", macos_tap::permission());
                println!("default output: {:?}", macos_tap::default_output());
            }
            Some("self-test") => {
                let seconds: f64 = args[1].parse().unwrap();
                let (clip, sr) = engine::load_wav_16k_mono(&args[2]).unwrap();
                let out = PathBuf::from(&args[3]);
                std::fs::create_dir_all(&out).unwrap();
                eprintln!("permission before: {:?}", macos_tap::permission());
                // An output stream first, so this process has an audio object to tap.
                let device = cpal::default_host().default_output_device().unwrap();
                let config = device.default_output_config().unwrap();
                let (rate, channels) = (config.sample_rate(), config.channels() as usize);
                let step = sr as f64 / rate as f64;
                let pos = Arc::new(Mutex::new(0.0f64));
                let playing = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let (p, on) = (pos.clone(), playing.clone());
                let clip2 = clip.clone();
                let stream = device
                    .build_output_stream::<f32, _, _>(
                        config.config(),
                        move |data: &mut [f32], _| {
                            let mut p = p.lock().unwrap();
                            for frame in data.chunks_mut(channels) {
                                let s = if on.load(std::sync::atomic::Ordering::Relaxed) {
                                    let i = *p as usize;
                                    *p += step;
                                    // Quiet, in case the mute doesn't hold.
                                    clip2.get(i % clip2.len()).copied().unwrap_or(0.0) * 0.05
                                } else {
                                    0.0
                                };
                                frame.iter_mut().for_each(|f| *f = s);
                            }
                        },
                        |e| eprintln!("output error: {e}"),
                        None,
                    )
                    .unwrap();
                stream.play().unwrap();
                std::thread::sleep(Duration::from_millis(300));
                let me = own_process_object();
                eprintln!("own process object: {me}");
                assert_ne!(me, 0, "no process object yet");
                let tap = Tap::one_process_muted(me).expect("tap");
                let cap = capture(&tap);
                std::thread::sleep(Duration::from_millis(200));
                playing.store(true, std::sync::atomic::Ordering::Relaxed);
                let mut report = run(&cap, seconds);
                playing.store(false, std::sync::atomic::Ordering::Relaxed);
                let raw: Vec<f32> = serde_json::from_value(report["_raw"].take()).unwrap();
                let track: Vec<f32> = serde_json::from_value(report["_track"].take()).unwrap();
                // What was played, at the same scale: does the tap hand it back intact?
                let played: Vec<f32> = clip.iter().map(|s| s * 0.05).collect();
                let first = raw.iter().position(|s| s.abs() > 1e-4).unwrap_or(0);
                let window = &raw[first..raw.len().min(first + 5 * 16_000)];
                let (lag_ms, corr) = best_lag(&played[..window.len().min(played.len())], window, 50);
                report["played_vs_tapped_lag_ms"] = lag_ms.into();
                report["played_vs_tapped_correlation"] = corr.into();
                report["permission_after"] = format!("{:?}", macos_tap::permission()).into();
                write_wav(&out.join("self-test-raw.wav"), &raw);
                write_wav(&out.join("self-test-track.wav"), &track);
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
            }
            Some("global") => {
                let seconds: f64 = args[1].parse().unwrap();
                let out = PathBuf::from(&args[2]);
                std::fs::create_dir_all(&out).unwrap();
                eprintln!("permission: {:?}", macos_tap::permission());
                let tap = Tap::everything_but_us().expect("tap");
                let cap = capture(&tap);
                let mut report = run(&cap, seconds);
                let raw: Vec<f32> = serde_json::from_value(report["_raw"].take()).unwrap();
                let track: Vec<f32> = serde_json::from_value(report["_track"].take()).unwrap();
                write_wav(&out.join("global-raw.wav"), &raw);
                write_wav(&out.join("global-track.wav"), &track);
                println!("{}", serde_json::to_string_pretty(&report).unwrap());
            }
            _ => eprintln!("usage: tap_probe permission | self-test SECONDS WAV OUT_DIR | global SECONDS OUT_DIR"),
        }
    }
}
