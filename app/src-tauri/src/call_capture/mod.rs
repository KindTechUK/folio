//! SPIKE S8 (docs/spikes/s8-call-capture.md): record the other side of an
//! online call as well as the microphone. Compiled only with the dev-only
//! Cargo feature `call-capture-spike`; without it this module doesn't exist
//! and recording is exactly as before. With it, every recording captures the
//! call too, unless `FOLIO_CALL_CAPTURE=0`.
//!
//! - **Two tracks.** The microphone stays `<recording>.wav`. The call goes to
//!   `<recording>.call.wav` (16 kHz mono). The microphone is the clock: each
//!   microphone sample written has one call sample beside it ([`align`]), so
//!   the tracks stay in step through silence, pauses and device gaps.
//! - **Where the call comes from.** macOS: a process tap of everything the Mac
//!   plays except Folio ([`macos_tap`]). Windows: loopback of the output other
//!   apps are playing on ([`windows_loopback`]). Both follow Anarlog's
//!   capture code: which output, when to switch or rebuild, the watchdog.
//! - **Echo.** When the output isn't headphones (Anarlog's test), the
//!   microphone is cleaned with WebRTC's AEC3, the call track as reference
//!   ([`echo`]), before it is written. The raw microphone is kept beside it
//!   (`.mic-raw.wav`) for the spike's measurements. At Stop, microphone words
//!   that repeat the call are removed (Anarlog's bleed filter, [`dedup`]).
//! - **Who said what.** The microphone is "You"; the call is "Other side", or
//!   "Other side 1", "Other side 2"… when speakers were asked for. These are
//!   the transcript's speaker ids, so the app shows them without a change.
//!
//! What the spike measured goes to `<recording>.call.json`.

pub mod align;
pub mod dedup;
pub mod echo;
#[cfg(target_os = "macos")]
pub mod macos_tap;
#[cfg(windows)]
pub mod windows_loopback;

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, StreamTrait};
use engine::{AsrSegment, EngineConfig, SherpaEngine, TranscriptionEngine};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use align::Aligner;
use echo::{EchoCanceller, FRAME};

const SR: usize = 16_000;
/// The microphone is held back this long for the echo canceller, which only
/// cancels an echo that comes after its reference. The tracks stay within
/// 40 ms of each other (`align.rs`); the rest is room for the output's own
/// latency. AEC3 measured 136 ms in the acoustic run, so the echo came after.
const LEAD_MS: usize = 100;
/// The call track's jitter buffer (`align.rs`): play at once; keep the lag
/// under 40 ms, well inside the canceller's lead; bound it at 2 s.
const ALIGN_TARGET: usize = 0;
const ALIGN_DRIFT: usize = 40 * SR / 1000;
const ALIGN_MAX: usize = 2 * SR;
/// How often the source checks the output and its health.
const CHECK_EVERY: Duration = Duration::from_secs(2);

type Writer = hound::WavWriter<BufWriter<File>>;

static TRACK: Mutex<Option<CallTrack>> = Mutex::new(None);

/// Off with `FOLIO_CALL_CAPTURE=0`.
pub fn enabled() -> bool {
    std::env::var("FOLIO_CALL_CAPTURE").map_or(true, |v| v != "0")
}

pub fn call_path(recording: &Path) -> PathBuf {
    recording.with_extension("call.wav")
}

fn raw_path(recording: &Path) -> PathBuf {
    recording.with_extension("mic-raw.wav")
}

fn report_path(recording: &Path) -> PathBuf {
    recording.with_extension("call.json")
}

/// What the call source saw, for the spike's report.
#[derive(Serialize, Default, Clone)]
pub struct SourceLog {
    /// Each output in use, from when (seconds into this recording).
    outputs: Vec<(f64, String, bool)>,
    /// Each time the capture was opened, and why.
    opens: Vec<(f64, String)>,
    errors: Vec<String>,
    device_rate: u32,
    device_channels: u16,
    callbacks: u64,
    /// Callbacks holding nothing but exact zeros.
    zero_callbacks: u64,
    /// Arrival rate measured over the whole capture (Hz), against `device_rate`.
    measured_rate: Option<f64>,
}

struct Shared {
    aligner: Mutex<Aligner>,
    headphones: AtomicBool,
    stop: AtomicBool,
    log: Mutex<SourceLog>,
    t0: Instant,
}

impl Shared {
    fn at(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }
}

pub struct CallTrack {
    path: PathBuf,
    call: Writer,
    raw: Writer,
    shared: Arc<Shared>,
    source: Option<JoinHandle<()>>,
    aec: EchoCanceller,
    /// AEC allowed at all (`FOLIO_CALL_AEC=0` turns it off, for comparison).
    aec_on: bool,
    pending: Vec<f32>,
    since_flush: usize,
    /// Call samples written, and how many of them were padding.
    written: u64,
}

/// The finished call track, for Stop.
pub struct CallRecording {
    pub path: PathBuf,
    recording: PathBuf,
    report: serde_json::Value,
}

impl CallRecording {
    /// Remove the call track and what the spike wrote beside the recording.
    pub fn remove_files(&self, recording: &Path) {
        for p in [call_path(recording), raw_path(recording), report_path(recording)] {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn writer(path: &Path, pad_to: usize) -> Result<Writer, String> {
    let spec = hound::WavSpec { channels: 1, sample_rate: SR as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let (mut w, have) = if path.exists() {
        let have = hound::WavReader::open(path).map(|r| r.duration() as usize).unwrap_or(0);
        (hound::WavWriter::append(path).map_err(|e| e.to_string())?, have)
    } else {
        (hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?, 0)
    };
    // Picking up a recording: silence for the part recorded without the call.
    for _ in have..pad_to {
        w.write_sample(0i16).map_err(|e| e.to_string())?;
    }
    Ok(w)
}

fn write(w: &mut Writer, samples: &[f32]) {
    for s in samples {
        let _ = w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16);
    }
}

/// Start the call track beside `recording`, which already holds `written`
/// samples (a recording picked up again).
pub fn start(app: &AppHandle, recording: &Path, written: usize) {
    if !enabled() {
        return;
    }
    let started = (|| -> Result<CallTrack, String> {
        let shared = Arc::new(Shared {
            aligner: Mutex::new(Aligner::new(ALIGN_TARGET, ALIGN_DRIFT, ALIGN_MAX)),
            headphones: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            log: Mutex::new(SourceLog::default()),
            t0: Instant::now(),
        });
        let source = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("call-capture".into())
                .spawn(move || source_thread(shared))
                .map_err(|e| e.to_string())?
        };
        Ok(CallTrack {
            path: recording.to_path_buf(),
            call: writer(&call_path(recording), written)?,
            raw: writer(&raw_path(recording), written)?,
            shared,
            source: Some(source),
            aec: EchoCanceller::new(LEAD_MS * SR / 1000, false),
            aec_on: std::env::var("FOLIO_CALL_AEC").map_or(true, |v| v != "0"),
            pending: Vec::new(),
            since_flush: 0,
            written: 0,
        })
    })();
    match started {
        Ok(track) => {
            eprintln!("call capture: on, into {}", call_path(recording).display());
            *TRACK.lock().unwrap() = Some(track);
        }
        Err(e) => {
            eprintln!("call capture: couldn't start: {e}");
            let _ = app.emit("record-status", serde_json::json!({ "message": format!("Call audio isn't being recorded: {e}"), "transient": true }));
        }
    }
}

impl CallTrack {
    fn take_call(&mut self, n: usize) -> Vec<f32> {
        let mut call = Vec::with_capacity(n);
        self.shared.aligner.lock().unwrap().take(n, &mut call);
        write(&mut self.call, &call);
        self.written += n as u64;
        self.since_flush += n;
        if self.since_flush >= 5 * SR {
            // Keep both headers valid, as the recording's own is.
            let _ = self.call.flush();
            let _ = self.raw.flush();
            self.since_flush = 0;
        }
        call
    }

    fn mic(&mut self, samples: Vec<f32>) -> Vec<f32> {
        write(&mut self.raw, &samples);
        self.pending.extend(samples);
        let cancel = self.aec_on && !self.shared.headphones.load(Ordering::Relaxed);
        let mut out = Vec::with_capacity(self.pending.len());
        let frames = self.pending.len() / FRAME;
        for k in 0..frames {
            let call = self.take_call(FRAME);
            let mic = &self.pending[k * FRAME..(k + 1) * FRAME];
            out.extend_from_slice(self.aec.process(&call, mic, cancel));
        }
        self.pending.drain(..frames * FRAME);
        out
    }

    fn flush(&mut self) -> Vec<f32> {
        let mut out = std::mem::take(&mut self.pending);
        // What the canceller holds back comes first: it is older.
        let mut held = self.aec.drain();
        held.append(&mut out);
        let _ = self.take_call(held.len());
        held
    }
}

fn with_track<T>(f: impl FnOnce(&mut CallTrack) -> T) -> Option<T> {
    TRACK.lock().unwrap().as_mut().map(f)
}

/// Microphone samples on their way into the recording: the call track keeps
/// step, and on speakers the echo is removed. Returns what to write.
pub fn mic(samples: Vec<f32>) -> Vec<f32> {
    let mut guard = TRACK.lock().unwrap();
    match guard.as_mut() {
        Some(track) => track.mic(samples),
        None => samples,
    }
}

/// Before a pause, a device gap or the end: what is still held back, to write now.
pub fn flush() -> Vec<f32> {
    with_track(CallTrack::flush).unwrap_or_default()
}

/// The microphone was away `seconds` and the recording got silence for it.
pub fn gap(seconds: f64) {
    let n = (seconds.max(0.0) * SR as f64).round() as usize;
    with_track(|t| {
        write(&mut t.raw, &vec![0.0; n]);
        let _ = t.take_call(n);
    });
}

/// Recording again after a pause: forget the call audio from meanwhile.
pub fn resumed() {
    with_track(|t| t.shared.aligner.lock().unwrap().clear());
}

/// Stop the call track (the recording's own file is finished).
pub fn stop() -> Option<CallRecording> {
    let mut track = TRACK.lock().unwrap().take()?;
    track.shared.stop.store(true, Ordering::Relaxed);
    if let Some(source) = track.source.take() {
        let _ = source.join();
    }
    let _ = track.call.flush();
    let _ = track.raw.flush();
    let CallTrack { path, call, raw, shared, aec, written, .. } = track;
    let _ = call.finalize();
    let _ = raw.finalize();
    let a = shared.aligner.lock().unwrap();
    let audio_s = written as f64 / SR as f64;
    let (erle, delay) = aec.stats();
    let report = serde_json::json!({
        "call_track_s": audio_s,
        "received_s": a.received as f64 / SR as f64,
        "padded_s": a.padded as f64 / SR as f64,
        "dropped_s": a.dropped as f64 / SR as f64,
        "aec": {
            "lead_ms": LEAD_MS,
            "frames_cancelled": aec.frames,
            "frames_passed_through": aec.bypassed,
            "cpu_ms_per_audio_s": if aec.frames > 0 { aec.busy.as_secs_f64() * 1000.0 / (aec.frames as f64 * FRAME as f64 / SR as f64) } else { 0.0 },
            "erle_db": erle,
            "delay_ms": delay,
        },
        "source": &*shared.log.lock().unwrap(),
    });
    drop(a);
    let _ = std::fs::write(report_path(&path), serde_json::to_string_pretty(&report).unwrap_or_default());
    Some(CallRecording { path: call_path(&path), recording: path, report })
}

// ---------------------------------------------------------------------------
// The source: opens the loopback, resamples to 16 kHz, feeds the aligner.
// ---------------------------------------------------------------------------

/// Anarlog's tap watchdog (`fastrepl/anarlog@2fab7ca:tools/meeting-capture/
/// Sources/CaptureCore/CallAudio.swift`): a tap that had delivered since it
/// opened, quiet this long while something else plays, has stalled.
#[cfg(target_os = "macos")]
const STALL: Duration = Duration::from_secs(3);
/// After closing a tap, let a device that is switching settle (Anarlog).
#[cfg(target_os = "macos")]
const SETTLE: Duration = Duration::from_millis(250);
/// While no capture can be opened, try again this often (Anarlog).
const RETRY_EVERY: Duration = Duration::from_secs(1);

/// What reads the capture: (macOS) an IO proc on the tap, or a cpal stream.
#[allow(dead_code)]
enum Reader {
    Cpal(cpal::Stream),
    #[cfg(target_os = "macos")]
    Io(macos_tap::IoProc),
}

struct Open {
    // Dropped in this order: the reader before the tap it reads.
    _reader: Reader,
    rx: mpsc::Receiver<Vec<f32>>,
    resampler: engine::StreamResampler,
    rate: u32,
    channels: u16,
    #[cfg(target_os = "macos")]
    tap: macos_tap::Tap,
    /// The tap's format when it opened: a change means a rebuild (Anarlog).
    #[cfg(target_os = "macos")]
    format: (f64, u32),
}

/// Read a tap with an IO proc, as Anarlog, Sokki and OpenWhispr do; through
/// cpal only with `FOLIO_CALL_TAP_CPAL=1`. Returns the rate and channels.
#[cfg(target_os = "macos")]
fn read_tap(tap: &macos_tap::Tap, shared: Option<&Shared>) -> Result<(Reader, mpsc::Receiver<Vec<f32>>, u32, u16, &'static str), String> {
    if std::env::var("FOLIO_CALL_TAP_CPAL").is_ok_and(|v| v == "1") {
        let device = tap.device().ok_or("cpal can't see the tap's device")?;
        let config = device.default_input_config().map_err(|e| e.to_string())?;
        let (stream, rx, rate, channels) = open_device(&device, config, shared)?;
        return Ok((Reader::Cpal(stream), rx, rate, channels, "cpal"));
    }
    let (rate, channels) = tap.format().ok_or("the tap doesn't deliver 32-bit float PCM")?;
    let (tx, rx) = mpsc::channel();
    let io = tap.start_ioproc(tx)?;
    if let Some(shared) = shared {
        let mut log = shared.log.lock().unwrap();
        log.device_rate = rate as u32;
        log.device_channels = channels as u16;
    }
    Ok((Reader::Io(io), rx, rate as u32, channels as u16, "io proc"))
}

fn open_device(device: &cpal::Device, config: cpal::SupportedStreamConfig, shared: Option<&Shared>) -> Result<(cpal::Stream, mpsc::Receiver<Vec<f32>>, u32, u16), String> {
    let (tx, rx) = mpsc::channel();
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    let on_error = |e: cpal::Error| eprintln!("call capture: stream error: {e}");
    macro_rules! build {
        ($t:ty) => {{
            let tx = tx.clone();
            device.build_input_stream::<$t, _, _>(
                config.clone(),
                move |data: &[$t], _| {
                    let _ = tx.send(data.iter().map(|s| cpal::Sample::to_sample::<f32>(*s)).collect());
                },
                on_error,
                None,
            )
        }};
    }
    let stream = match format {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::I32 => build!(i32),
        other => return Err(format!("unsupported loopback format {other:?}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    if let Some(shared) = shared {
        let mut log = shared.log.lock().unwrap();
        log.device_rate = config.sample_rate;
        log.device_channels = config.channels;
    }
    Ok((stream, rx, config.sample_rate, config.channels))
}

#[cfg(target_os = "macos")]
fn open(shared: &Shared, why: &str) -> Result<Open, String> {
    let tap = macos_tap::Tap::everything_but_us()?;
    let format = tap.format().ok_or("the tap doesn't deliver 32-bit float PCM")?;
    let (reader, rx, rate, channels, how) = read_tap(&tap, Some(shared))?;
    shared.log.lock().unwrap().opens.push((shared.at(), format!("tap via {how}, {rate} Hz x{channels}: {why}")));
    let resampler = engine::StreamResampler::new(rate, channels).map_err(|e| e.to_string())?;
    Ok(Open { _reader: reader, rx, resampler, rate, channels, tap, format })
}

#[cfg(windows)]
fn open_endpoint(shared: &Shared, endpoint: &windows_loopback::Endpoint, why: &str) -> Result<Open, String> {
    use cpal::traits::HostTrait;
    let id = cpal::DeviceId::new(cpal::platform::HostId::Wasapi, &endpoint.id);
    let device = cpal::default_host().device_by_id(&id).ok_or("the output went away")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let (stream, rx, rate, channels) = open_device(&device, config, Some(shared))?;
    shared.log.lock().unwrap().opens.push((shared.at(), format!("{}, {rate} Hz x{channels}: {why}", endpoint.name)));
    let resampler = engine::StreamResampler::new(rate, channels).map_err(|e| e.to_string())?;
    Ok(Open { _reader: Reader::Cpal(stream), rx, resampler, rate, channels })
}

/// What the source checks every [`CHECK_EVERY`]: the output in use, and
/// whether it is headphones.
struct Check {
    output: String,
    headphones: bool,
    /// macOS: the default output's UID; a change means a rebuild (Anarlog).
    #[cfg(target_os = "macos")]
    output_id: String,
    #[cfg(windows)]
    endpoint: Option<windows_loopback::Endpoint>,
}

#[cfg(target_os = "macos")]
fn check() -> Check {
    let out = macos_tap::default_output();
    Check {
        output: out.as_ref().map_or("none".into(), |o| format!("{} ({})", o.name, o.transport)),
        headphones: out.as_ref().is_some_and(|o| o.headphones),
        output_id: out.map(|o| o.uid).unwrap_or_default(),
    }
}

#[cfg(windows)]
fn check() -> Check {
    let endpoint = windows_loopback::pick();
    Check {
        output: endpoint
            .as_ref()
            .map_or("none".into(), |e| format!("{} ({}) [{}; {}]", e.name, e.transport, e.why, e.apps.join(", "))),
        headphones: endpoint.as_ref().is_some_and(|e| e.headphones),
        endpoint,
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn check() -> Check {
    Check { output: "unsupported".into(), headphones: true }
}

#[cfg(target_os = "macos")]
fn open_now(shared: &Shared, _check: &Check, why: &str) -> Result<Open, String> {
    open(shared, why)
}

#[cfg(windows)]
fn open_now(shared: &Shared, check: &Check, why: &str) -> Result<Open, String> {
    match &check.endpoint {
        Some(e) => open_endpoint(shared, e, why),
        None => Err("no output".into()),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn open_now(_shared: &Shared, _check: &Check, _why: &str) -> Result<Open, String> {
    Err("unsupported".into())
}

fn source_thread(shared: Arc<Shared>) {
    let log_error = |what: String| shared.log.lock().unwrap().errors.push(format!("{:.1}s {what}", shared.at()));
    let first = check();
    shared.headphones.store(first.headphones, Ordering::Relaxed);
    shared.log.lock().unwrap().outputs.push((0.0, first.output.clone(), first.headphones));
    let mut capture = open_now(&shared, &first, "start");
    if let Err(e) = &capture {
        log_error(format!("open: {e}"));
    }
    #[cfg(windows)]
    let mut follower = windows_loopback::EndpointFollower::new(
        first.endpoint.as_ref().filter(|_| capture.is_ok()).map(|e| e.id.clone()).unwrap_or_default(),
    );
    let mut last = first;
    let mut next_check = Instant::now() + CHECK_EVERY;
    let mut next_retry = Instant::now() + RETRY_EVERY;
    // The last buffer since the capture opened, for the stall watchdog.
    #[cfg(target_os = "macos")]
    let mut last_buffer: Option<Instant> = None;
    #[cfg(target_os = "macos")]
    let mut next_stall_check = Instant::now();
    // Report only: the arrival rate while buffers come steadily (gaps under
    // 100 ms). Sokki saw a tap deliver 16 kHz while it said 48 kHz with a
    // Bluetooth headset in call mode; Anarlog rebuilds on a format change
    // instead, as this does. The report shows whether that is enough.
    let (mut frames_in, mut rate_since) = (0u64, Instant::now());
    let (mut steady_frames, mut steady_s, mut last_cb, mut rate_noted) = (0u64, 0.0f64, None::<Instant>, false);
    while !shared.stop.load(Ordering::Relaxed) {
        let mut rebuild: Option<String> = None;
        match &mut capture {
            Ok(o) => match o.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(frames) => {
                    let channels = o.channels.max(1) as u64;
                    frames_in += frames.len() as u64 / channels;
                    let now_cb = Instant::now();
                    if let Some(prev) = last_cb {
                        let gap = now_cb.duration_since(prev).as_secs_f64();
                        if gap < 0.1 {
                            steady_s += gap;
                            steady_frames += frames.len() as u64 / channels;
                        }
                    }
                    last_cb = Some(now_cb);
                    #[cfg(target_os = "macos")]
                    {
                        last_buffer = Some(now_cb);
                    }
                    {
                        let mut log = shared.log.lock().unwrap();
                        log.callbacks += 1;
                        log.zero_callbacks += frames.iter().all(|s| *s == 0.0) as u64;
                    }
                    if let Ok(out) = o.resampler.push(&frames) {
                        shared.aligner.lock().unwrap().push(&out);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => rebuild = Some("stream ended".into()),
            },
            Err(_) => {
                std::thread::sleep(Duration::from_millis(100));
                if Instant::now() >= next_retry {
                    rebuild = Some("retrying".into());
                }
            }
        }
        // Anarlog's watchdog, every 500 ms.
        #[cfg(target_os = "macos")]
        if rebuild.is_none() && capture.is_ok() && Instant::now() >= next_stall_check {
            next_stall_check = Instant::now() + Duration::from_millis(500);
            if last_buffer.is_some_and(|t| t.elapsed() > STALL) && !macos_tap::others_playing().is_empty() {
                rebuild = Some(format!("stalled: no sound for {} s while something plays", STALL.as_secs()));
            }
        }
        #[cfg(windows)]
        let mut switch_to: Option<windows_loopback::Endpoint> = None;
        if Instant::now() >= next_check {
            next_check = Instant::now() + CHECK_EVERY;
            let now = check();
            if now.output != last.output || now.headphones != last.headphones {
                shared.headphones.store(now.headphones, Ordering::Relaxed);
                shared.log.lock().unwrap().outputs.push((shared.at(), now.output.clone(), now.headphones));
            }
            // Anarlog rebuilds the tap when the default output or the tap's
            // format changes (a Bluetooth headset switching profiles keeps the
            // output but changes its rate).
            #[cfg(target_os = "macos")]
            if rebuild.is_none() {
                if let Ok(o) = &capture {
                    if now.output_id != last.output_id {
                        rebuild = Some(format!("default output now {}", now.output));
                    } else if o.tap.format() != Some(o.format) {
                        rebuild = Some(format!("the tap's format changed from {:?} to {:?}", o.format, o.tap.format()));
                    }
                }
            }
            // Anarlog's endpoint follower: switch after two polls agree.
            #[cfg(windows)]
            match &now.endpoint {
                Some(e) if capture.is_ok() => {
                    if follower.observe(e.id.clone()).is_some() {
                        switch_to = Some(e.clone());
                    }
                }
                Some(_) => {}
                None => follower.reset(),
            }
            if let Ok(o) = &capture {
                let secs = rate_since.elapsed().as_secs_f64();
                if secs > 0.0 {
                    shared.log.lock().unwrap().measured_rate = Some(frames_in as f64 / secs);
                }
                if steady_s >= 4.0 && !rate_noted {
                    let measured = steady_frames as f64 / steady_s;
                    if (measured / o.rate as f64 - 1.0).abs() > 0.15 {
                        log_error(format!("arrives at {measured:.0} Hz, not the {} Hz it reports", o.rate));
                        rate_noted = true;
                    }
                    steady_frames = 0;
                    steady_s = 0.0;
                }
            }
            last = now;
        }
        // Windows: open the new endpoint before letting go of the old one,
        // and keep the old one if the new one fails (Anarlog).
        #[cfg(windows)]
        if let Some(e) = switch_to {
            match open_endpoint(&shared, &e, &format!("output now {}", last.output)) {
                Ok(next) => {
                    capture = Ok(next);
                    follower = windows_loopback::EndpointFollower::new(e.id.clone());
                    (frames_in, rate_since, steady_frames, steady_s, last_cb) = (0, Instant::now(), 0, 0.0, None);
                }
                Err(err) => log_error(format!("switching to {} failed, keeping the current output: {err}", e.name)),
            }
        }
        if let Some(why) = rebuild {
            if why != "retrying" {
                log_error(format!("rebuild: {why}"));
            }
            // Let go of the old capture first (the tap, or the endpoint).
            drop(std::mem::replace(&mut capture, Err("closed".into())));
            #[cfg(target_os = "macos")]
            std::thread::sleep(SETTLE);
            capture = open_now(&shared, &last, &why);
            #[cfg(windows)]
            {
                follower = windows_loopback::EndpointFollower::new(
                    last.endpoint.as_ref().filter(|_| capture.is_ok()).map(|e| e.id.clone()).unwrap_or_default(),
                );
            }
            match &capture {
                Ok(_) => {}
                Err(e) if why != "retrying" => log_error(format!("open: {e}; retrying every {} s", RETRY_EVERY.as_secs())),
                Err(_) => {}
            }
            next_retry = Instant::now() + RETRY_EVERY;
            #[cfg(target_os = "macos")]
            {
                last_buffer = None;
            }
            (frames_in, rate_since, steady_frames, steady_s, last_cb) = (0, Instant::now(), 0, 0.0, None);
        }
    }
}

// ---------------------------------------------------------------------------
// At Stop: transcribe the call track, remove echoes, label and interleave.
// ---------------------------------------------------------------------------

fn turns(segments: Vec<engine::Segment>) -> Vec<engine::Segment> {
    // Pieces are ~15 s; split them where the talk pauses, so the two sides interleave.
    let mut out = Vec::new();
    for seg in segments {
        let mut current: Vec<engine::Word> = Vec::new();
        let close = |words: &mut Vec<engine::Word>, out: &mut Vec<engine::Segment>, speaker: &Option<String>| {
            if words.is_empty() {
                return;
            }
            let words = std::mem::take(words);
            out.push(engine::Segment {
                start: words[0].start,
                end: words[words.len() - 1].end,
                text: words.iter().map(|w| w.word.as_str()).collect::<Vec<_>>().join(" "),
                speaker: speaker.clone(),
                words,
            });
        };
        for w in seg.words {
            let gap = current.last().map_or(0.0, |p| w.start - p.end);
            let new_speaker = current.last().is_some_and(|p| p.speaker != w.speaker);
            if gap >= 0.8 || new_speaker {
                let speaker = current.last().and_then(|p| p.speaker.clone());
                close(&mut current, &mut out, &speaker);
            }
            current.push(w);
        }
        let speaker = current.last().and_then(|p| p.speaker.clone());
        close(&mut current, &mut out, &speaker);
    }
    out
}

fn label(mut t: engine::Transcript, name: impl Fn(Option<&str>) -> String) -> Vec<engine::Segment> {
    for seg in &mut t.segments {
        for w in &mut seg.words {
            w.speaker = Some(name(w.speaker.as_deref()));
        }
        seg.speaker = seg.words.first().and_then(|w| w.speaker.clone());
    }
    turns(t.segments)
}

/// The two-track transcript: the microphone's record (`mic`), and the call
/// track transcribed now. `diarize`: tell the other side's voices apart.
#[allow(clippy::too_many_arguments)]
pub fn transcript(
    app: &AppHandle,
    call: CallRecording,
    mic: &[AsrSegment],
    cfg: &EngineConfig,
    diarize: bool,
    num_speakers: Option<u32>,
) -> anyhow::Result<engine::Transcript> {
    let t = Instant::now();
    let (samples, sr) = engine::load_wav_16k_mono(&call.path)?;
    let progress_app = app.clone();
    let progress = move |p: engine::Progress| {
        let _ = progress_app.emit("transcribe-progress", p);
    };
    let call_segs = SherpaEngine::new(cfg)?.transcribe(&samples, sr, &progress)?;
    let asr_s = t.elapsed().as_secs_f64();
    let mut mic_segs = mic.to_vec();
    let (mic_words, call_words) =
        (mic_segs.iter().map(|s| s.words.len()).sum::<usize>(), call_segs.iter().map(|s| s.words.len()).sum::<usize>());
    let removed = dedup::remove_echoes(&mut mic_segs, &call_segs);

    // The other side's voices, from the call track alone.
    let mut voices: Option<usize> = None;
    let theirs = if diarize {
        match crate::commands::speaker_diarizer(app, cfg.num_threads)
            .and_then(|d| d.diarize(&samples, sr, num_speakers.map(|n| n.saturating_sub(1).max(1))))
        {
            Ok(spans) if !spans.is_empty() => {
                let mut ids: Vec<String> = spans.iter().map(|s| s.speaker.clone()).collect();
                ids.sort();
                ids.dedup();
                voices = Some(ids.len());
                let merged = engine::merge::merge(&call_segs, &spans);
                label(merged, |s| match s.and_then(|s| ids.iter().position(|i| i == s)) {
                    Some(k) => format!("Other side {}", k + 1),
                    None => "Other side".into(),
                })
            }
            _ => label(engine::merge::from_asr(&call_segs), |_| "Other side".into()),
        }
    } else {
        label(engine::merge::from_asr(&call_segs), |_| "Other side".into())
    };
    let mine = label(engine::merge::from_asr(&mic_segs), |_| "You".into());
    let mut segments: Vec<engine::Segment> = mine.into_iter().chain(theirs).collect();
    segments.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));

    // Add what Stop measured to the spike's report.
    let mut report = call.report;
    report["at_stop"] = serde_json::json!({
        "call_asr_s": asr_s,
        "mic_words": mic_words,
        "call_words": call_words,
        "removed_mic_words": removed.mic_words,
        "other_side_voices": voices,
    });
    let _ = std::fs::write(report_path(&call.recording), serde_json::to_string_pretty(&report).unwrap_or_default());
    eprintln!("call capture: {}", report);
    Ok(engine::Transcript { segments })
}

// ---------------------------------------------------------------------------
// Spike test hooks, from the environment at launch (macOS). They let the
// spike get macOS's permission prompts and test the tap without recording.
// ---------------------------------------------------------------------------

/// `FOLIO_CALL_CAPTURE_ASK=<out.json>`: open the microphone and the call tap
/// for 3 s, keeping nothing, so macOS asks for both permissions; write what
/// opened to `out.json`.
/// `FOLIO_CALL_CAPTURE_SELFTEST=<speech.wav>,<out dir>`: play the WAV inside
/// Folio through a tap of Folio itself that keeps the sound off the speakers,
/// and report what came back (silence if the permission was refused).
pub fn at_launch(app: &AppHandle) {
    if let Ok(dir) = std::env::var("FOLIO_CALL_CAPTURE_CONTROL") {
        let app = app.clone();
        std::thread::spawn(move || control(app, PathBuf::from(dir)));
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = std::env::var("FOLIO_CALL_CAPTURE_ASK") {
            std::thread::spawn(move || ask(PathBuf::from(out)));
        }
        if let Ok(arg) = std::env::var("FOLIO_CALL_CAPTURE_SELFTEST") {
            if let Some((wav, out)) = arg.split_once(',') {
                let (wav, out) = (PathBuf::from(wav), PathBuf::from(out));
                std::thread::spawn(move || {
                    let report = selftest(&wav, &out).unwrap_or_else(|e| serde_json::json!({ "error": e }));
                    let _ = std::fs::create_dir_all(&out);
                    let _ = std::fs::write(out.join("selftest.json"), serde_json::to_string_pretty(&report).unwrap_or_default());
                });
            }
        }
    }
}

/// `FOLIO_CALL_CAPTURE_CONTROL=<dir>`: the spike's echo test starts and stops
/// recordings by writing `start`, `stop` or `discard` to `<dir>/command`, so it
/// needs neither keystrokes nor Accessibility (which a locked screen hides).
/// The same backend commands the Record page calls; results go to `<dir>/`.
fn control(app: AppHandle, dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    let command = dir.join("command");
    let say = |what: &str| {
        let line = format!("{:.1} {what}\n", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs_f64());
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("status")) {
            let _ = f.write_all(line.as_bytes());
        }
    };
    say("ready");
    loop {
        std::thread::sleep(Duration::from_millis(300));
        let Ok(what) = std::fs::read_to_string(&command) else { continue };
        let _ = std::fs::remove_file(&command);
        match what.trim() {
            "start" => match tauri::async_runtime::block_on(crate::recorder::start_recording(app.clone(), None, None, None)) {
                Ok(r) => say(&format!("started {}", serde_json::to_string(&r).unwrap_or_default())),
                Err(e) => say(&format!("start failed: {e}")),
            },
            "stop" => {
                say("stopping");
                let stopped = tauri::async_runtime::block_on(crate::recorder::stop_recording(app.clone(), Some(false), None, None));
                // The page never sees this transcript, so it never saves it,
                // and only a save (`save_session`) takes the edge tab out of
                // "Finishing". The test keeps it out of the library: say so.
                crate::anywhere::discarded(&app);
                match stopped {
                    Ok(t) => {
                        let _ = std::fs::write(dir.join("transcript.json"), serde_json::to_string_pretty(&t).unwrap_or_default());
                        say("stopped");
                    }
                    Err(e) => say(&format!("stop failed: {e}")),
                }
            }
            "discard" => match tauri::async_runtime::block_on(crate::recorder::discard_recording(app.clone())) {
                Ok(()) => say("discarded"),
                Err(e) => say(&format!("discard failed: {e}")),
            },
            other => say(&format!("unknown command {other}")),
        }
    }
}

#[cfg(target_os = "macos")]
fn ask(out: PathBuf) {
    use cpal::traits::HostTrait;
    let mut notes = Vec::new();
    // The microphone: opened and dropped, nothing written anywhere.
    if let Some(mic) = cpal::default_host().default_input_device() {
        match mic.default_input_config() {
            Ok(config) => match mic.build_input_stream::<f32, _, _>(config.into(), |_: &[f32], _| {}, |_| {}, None) {
                Ok(s) => {
                    let _ = s.play();
                    std::thread::sleep(Duration::from_secs(3));
                    notes.push("microphone opened for 3 s".to_string());
                }
                Err(e) => notes.push(format!("microphone: {e}")),
            },
            Err(e) => notes.push(format!("microphone: {e}")),
        }
    }
    // The call tap: the same as recording opens, for 3 s, nothing kept.
    match macos_tap::Tap::everything_but_us() {
        Ok(tap) => match read_tap(&tap, None) {
            Ok((reader, rx, rate, channels, how)) => {
                std::thread::sleep(Duration::from_secs(3));
                let got: Vec<Vec<f32>> = rx.try_iter().collect();
                notes.push(format!(
                    "tap opened for 3 s via {how}, {rate} Hz x{channels}: {} callbacks, {} non-zero",
                    got.len(),
                    got.iter().filter(|c| c.iter().any(|s| *s != 0.0)).count()
                ));
                drop(reader);
            }
            Err(e) => notes.push(format!("tap read: {e}")),
        },
        Err(e) => notes.push(format!("tap: {e}")),
    }
    let report = serde_json::json!({ "notes": notes });
    let _ = std::fs::write(&out, serde_json::to_string_pretty(&report).unwrap_or_default());
}

/// The process object of this process, once it has used audio.
#[cfg(target_os = "macos")]
fn own_process_object() -> Option<u32> {
    use objc2_core_audio::*;
    let pid = std::process::id() as i32;
    let address = AudioObjectPropertyAddress {
        mSelector: kAudioHardwarePropertyTranslatePIDToProcessObject,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut out: AudioObjectID = 0;
    let mut size = 4u32;
    let status = unsafe {
        AudioObjectGetPropertyData(
            kAudioObjectSystemObject as u32,
            std::ptr::NonNull::from(&address),
            4,
            &pid as *const i32 as *const std::ffi::c_void,
            std::ptr::NonNull::from(&mut size),
            std::ptr::NonNull::from(&mut out).cast(),
        )
    };
    (status == 0 && out != 0).then_some(out)
}

/// Play `wav` (16 kHz mono) inside Folio, quietly, through a muted tap of
/// Folio itself, for its length; run what comes back through the resampler
/// and the jitter buffer on a 10 ms clock, as a recording would.
#[cfg(target_os = "macos")]
fn selftest(wav: &Path, out: &Path) -> Result<serde_json::Value, String> {
    use cpal::traits::HostTrait;
    let (clip, sr) = engine::load_wav_16k_mono(wav).map_err(|e| e.to_string())?;
    let seconds = clip.len() as f64 / sr as f64;
    let device = cpal::default_host().default_output_device().ok_or("no output")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let (rate, channels) = (config.sample_rate(), config.channels() as usize);
    let step = sr as f64 / rate as f64;
    let playing = Arc::new(AtomicBool::new(false));
    let on = playing.clone();
    let mut pos = 0.0f64;
    let samples = clip.clone();
    let stream = device
        .build_output_stream::<f32, _, _>(
            config.config(),
            move |data: &mut [f32], _| {
                for frame in data.chunks_mut(channels) {
                    let s = if on.load(Ordering::Relaxed) {
                        let i = pos as usize;
                        pos += step;
                        // Quiet, in case the mute didn't hold.
                        samples.get(i).copied().unwrap_or(0.0) * 0.05
                    } else {
                        0.0
                    };
                    frame.iter_mut().for_each(|f| *f = s);
                }
            },
            |_| {},
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    std::thread::sleep(Duration::from_millis(500));
    let me = own_process_object().ok_or("Folio has no audio process object yet")?;
    let tap = macos_tap::Tap::one_process_muted(me)?;
    let (input, frames_rx, trate, tch, how) = read_tap(&tap, None)?;
    // Stamp arrivals on a thread of our own, as the call source does.
    let (tx, rx) = mpsc::channel::<(Instant, Vec<f32>)>();
    std::thread::spawn(move || {
        while let Ok(f) = frames_rx.recv() {
            if tx.send((Instant::now(), f)).is_err() {
                break;
            }
        }
    });
    std::thread::sleep(Duration::from_millis(300));
    playing.store(true, Ordering::Relaxed);
    let mut resampler = engine::StreamResampler::new(trate, tch).map_err(|e| e.to_string())?;
    let mut aligner = Aligner::new(ALIGN_TARGET, ALIGN_DRIFT, ALIGN_MAX);
    let (mut raw, mut track, mut gaps, mut queue) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (start, mut last, mut ticks, mut callbacks) = (Instant::now(), None::<Instant>, 0u64, 0u64);
    while start.elapsed().as_secs_f64() < seconds + 0.5 {
        while let Ok((at, frames)) = rx.try_recv() {
            callbacks += 1;
            if let Some(l) = last {
                gaps.push(at.duration_since(l).as_secs_f64() * 1000.0);
            }
            last = Some(at);
            let o = resampler.push(&frames).map_err(|e| e.to_string())?;
            raw.extend_from_slice(&o);
            aligner.push(&o);
        }
        let due = (start.elapsed().as_secs_f64() * 100.0) as u64;
        while ticks < due {
            aligner.take(160, &mut track);
            queue.push(aligner.queued());
            ticks += 1;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    playing.store(false, Ordering::Relaxed);
    drop(input);
    drop(stream);
    let _ = std::fs::create_dir_all(out);
    for (name, s) in [("selftest-raw.wav", &raw), ("selftest-track.wav", &track)] {
        if let Ok(mut w) = writer(&out.join(name), 0) {
            write(&mut w, s);
            let _ = w.finalize();
        }
    }
    // Does the tap give back what was played (after the 0.05 gain)?
    let first = raw.iter().position(|s| s.abs() > 1e-4).unwrap_or(0);
    let n = 5 * SR;
    let a: Vec<f32> = clip.iter().take(n).map(|s| s * 0.05).collect();
    let b = &raw[first..raw.len().min(first + n)];
    let mut best = (0i64, f64::MIN);
    for lag in -800i64..=800 {
        let (mut s, mut ea, mut eb) = (0.0f64, 0.0f64, 0.0f64);
        for i in (0..a.len().min(b.len())).step_by(2) {
            let j = i as i64 + lag;
            if j < 0 || j as usize >= b.len() {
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
    gaps.sort_by(|x, y| x.partial_cmp(y).unwrap());
    queue.sort();
    let pct = |v: &[f64], p: f64| v.get(((v.len().max(1) - 1) as f64 * p) as usize).copied().unwrap_or(0.0);
    let gain = rms(b) / rms(&a).max(1e-9);
    Ok(serde_json::json!({
        "played_s": seconds,
        "tap_format": format!("{trate} Hz, {tch} ch, via {how}"),
        "callbacks": callbacks,
        "callback_gap_ms_p50": pct(&gaps, 0.5),
        "callback_gap_ms_p99": pct(&gaps, 0.99),
        "callback_gap_ms_max": gaps.last().copied().unwrap_or(0.0),
        "received_s": aligner.received as f64 / SR as f64,
        "track_s": track.len() as f64 / SR as f64,
        "padded_s": aligner.padded as f64 / SR as f64,
        "dropped_s": aligner.dropped as f64 / SR as f64,
        "queue_ms_p50": queue.get(queue.len() / 2).map(|q| *q as f64 / 16.0),
        "queue_ms_max": queue.last().map(|q| *q as f64 / 16.0),
        "exact_zero_fraction": raw.iter().filter(|s| **s == 0.0).count() as f64 / raw.len().max(1) as f64,
        "first_sound_s": first as f64 / SR as f64,
        "lag_ms": best.0 as f64 / 16.0,
        "correlation": best.1,
        "level_ratio": gain,
    }))
}

#[cfg(target_os = "macos")]
fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt() as f32
}
