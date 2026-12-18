//! Spike S8 echo bench: how much of the other side gets transcribed twice when
//! a call plays on laptop speakers, and what echo cancellation and text
//! de-duplication do about it. No sound is played: the echo is simulated.
//!
//! A conversation is built from bench clips: "you" are AMI distant-microphone
//! clips (a laptop mic in a room), "the other side" are Earnings-22 clips (call
//! audio). Turns alternate; every fourth one starts a second before the last
//! one ends, so both talk at once. The call track is the other side alone. The
//! microphone track is you, plus (on speakers) the call through a simulated
//! speaker and room: a delay, mild clipping, a sparse decaying echo tail.
//!
//! Each microphone variant is transcribed with Folio's own file pipeline
//! (Parakeet in ~15 s pieces), and every word is placed by its time:
//! - "echo": a microphone word while only the other side talks, i.e. their
//!   words transcribed a second time;
//! - "own WER": word error rate of the microphone track against what you said,
//!   over the stretches where you talk (double talk included).
//!
//! usage: echo_bench [--pack DIR] [--models DIR] [--turns N] [--out DIR]
//!
//! The real (acoustic) test, in two steps around a Folio recording:
//!   echo_bench --export DIR      near.wav (you), far.wav (the call), turns.json
//!   echo_bench --analyse DIR --mic REC.wav --raw REC.mic-raw.wav --call REC.call.wav
//! Play far.wav as the call (tapped) and near.wav as "you" in the room (left
//! out of the tap), record with Folio, then score the recording like the
//! simulation. Offsets are found by cross-correlating level envelopes.

use std::path::{Path, PathBuf};
use std::time::Instant;

use engine::{AsrSegment, EngineConfig, SherpaEngine, TranscriptionEngine};
use s8_call_capture::dedup;
use s8_call_capture::echo::{EchoCanceller, FRAME};
use serde::Serialize;

const SR: usize = 16_000;

struct Clip {
    samples: Vec<f32>,
    text: String,
}

#[derive(Clone)]
struct Turn {
    near: bool,
    start: usize,
    end: usize,
    text: String,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// Uniform in [-1, 1).
    fn f(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    }
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt() as f32
}

fn db(x: f32) -> f32 {
    10f32.powf(x / 20.0)
}

fn clips(pack: &Path, set: &str, want: usize) -> Vec<Clip> {
    let manifest = std::fs::read_to_string(pack.join("manifest.jsonl")).expect("manifest.jsonl");
    let mut out = Vec::new();
    for line in manifest.lines() {
        let v: serde_json::Value = serde_json::from_str(line).unwrap();
        if v["set"] != set {
            continue;
        }
        let (samples, sr) = engine::load_wav_16k_mono(pack.join(v["audio"].as_str().unwrap())).unwrap();
        assert_eq!(sr as usize, SR);
        let secs = samples.len() as f32 / SR as f32;
        let text = v["reference"].as_str().unwrap().to_string();
        // Turns of a few seconds with something to say.
        if !(3.0..=14.0).contains(&secs) || text.split_whitespace().count() < 6 {
            continue;
        }
        let level = rms(&samples).max(1e-6);
        let samples = samples.iter().map(|s| s * db(-26.0) / level).collect();
        out.push(Clip { samples, text });
        if out.len() == want {
            break;
        }
    }
    out
}

/// You and the other side, each alone, on one timeline.
fn conversation(near: &[Clip], far: &[Clip], turns: usize) -> (Vec<f32>, Vec<f32>, Vec<Turn>) {
    let mut placed: Vec<Turn> = Vec::new();
    let (mut a, mut b) = (Vec::new(), Vec::new());
    let mut t = SR / 2;
    for k in 0..turns {
        let is_near = k % 2 == 0;
        let clip = if is_near { &near[k / 2 % near.len()] } else { &far[k / 2 % far.len()] };
        let start = match placed.last() {
            Some(prev) if k % 4 == 3 && prev.end - prev.start > 2 * SR => prev.end - SR,
            Some(prev) => prev.end + SR * 6 / 10,
            None => t,
        };
        let end = start + clip.samples.len();
        let track = if is_near { &mut a } else { &mut b };
        if track.len() < end {
            track.resize(end, 0.0);
        }
        for (i, s) in clip.samples.iter().enumerate() {
            track[start + i] += s;
        }
        placed.push(Turn { near: is_near, start, end, text: clip.text.clone() });
        t = end;
    }
    let len = t + SR;
    a.resize(len, 0.0);
    b.resize(len, 0.0);
    (a, b, placed)
}

/// The call through laptop speakers and a room, at `level_db` relative to your
/// voice at the microphone, arriving `delay_ms` after the call track has it.
fn speaker_echo(far: &[f32], near_level: f32, level_db: f32, delay_ms: usize, rng: &mut Rng) -> Vec<f32> {
    // Small speakers driven hard: mild soft clipping.
    let driven: Vec<f32> = far.iter().map(|s| (3.0 * s).tanh() / 3.0f32.tanh()).collect();
    let mut taps = vec![(delay_ms * SR / 1000, 1.0f32)];
    for _ in 0..120 {
        let ms = 2.0 + (rng.f() + 1.0) * 0.5 * 248.0;
        let amp = 0.5 * (-6.9 * ms / 300.0).exp() * rng.f();
        taps.push(((delay_ms as f32 + ms) as usize * SR / 1000, amp));
    }
    let mut out = vec![0.0f32; far.len()];
    for (d, g) in taps {
        for i in d..far.len() {
            out[i] += g * driven[i - d];
        }
    }
    let active: Vec<f32> = out.iter().copied().filter(|s| s.abs() > 1e-4).collect();
    let gain = near_level * db(level_db) / rms(&active).max(1e-9);
    out.iter().map(|s| s * gain).collect()
}

fn noise(len: usize, dbfs: f32, rng: &mut Rng) -> Vec<f32> {
    (0..len).map(|_| rng.f() * db(dbfs) * 1.7).collect()
}

fn add(a: &[f32], b: &[f32]) -> Vec<f32> {
    a.iter().zip(b).map(|(x, y)| x + y).collect()
}

fn cancel(render: &[f32], capture: &[f32]) -> (Vec<f32>, f64, Option<f64>, Option<i32>) {
    let mut aec = EchoCanceller::new(0, false);
    let mut out = Vec::with_capacity(capture.len());
    for (r, c) in render.chunks_exact(FRAME).zip(capture.chunks_exact(FRAME)) {
        out.extend_from_slice(aec.process(r, c, true));
    }
    out.resize(capture.len(), 0.0);
    let audio_s = capture.len() as f64 / SR as f64;
    let (erle, delay) = aec.stats();
    (out, aec.busy.as_secs_f64() / audio_s, erle, delay)
}

fn transcribe(engine: &SherpaEngine, samples: &[f32]) -> Vec<AsrSegment> {
    engine.transcribe(samples, SR as u32, &|_| {}).expect("transcribe")
}

fn words(segments: &[AsrSegment]) -> Vec<(f64, f64, String)> {
    segments.iter().flat_map(|s| &s.words).map(|w| (w.start, w.end, w.word.clone())).collect()
}

/// Whether `t` (seconds) falls in a turn of this side, widened by `tail` at the end.
fn talking(turns: &[Turn], near: bool, t: f64, tail: f64) -> bool {
    turns.iter().any(|x| {
        x.near == near && t >= x.start as f64 / SR as f64 - 0.2 && t <= x.end as f64 / SR as f64 + tail
    })
}

fn wer(reference: &str, hyp: &str) -> (f64, usize) {
    let n = asr_bench::normalize::english();
    let (r, h) = (n.words(reference), n.words(hyp));
    let e = asr_bench::align::edit_distance(&r, &h);
    (e.total() as f64 / r.len().max(1) as f64, r.len())
}

#[derive(Serialize, Default)]
struct Row {
    condition: String,
    variant: String,
    /// Words of the other side transcribed again from the microphone.
    echo_words: usize,
    /// ... as a share of the other side's words.
    echo_pct: f64,
    /// Microphone words where nobody talks.
    stray_words: usize,
    own_wer_pct: f64,
    /// Your words transcribed again from the call track (own voice returned).
    own_twice: usize,
    removed_mic: usize,
    removed_call: usize,
    aec_cpu_pct: Option<f64>,
    erle_db: Option<f64>,
    aec_delay_ms: Option<i32>,
}

#[allow(clippy::too_many_arguments)]
fn score(
    condition: &str,
    variant: &str,
    mic: &[AsrSegment],
    call: &[AsrSegment],
    turns: &[Turn],
    delay_s: f64,
    return_s: Option<f64>,
) -> Row {
    let near_ref: Vec<&str> = turns.iter().filter(|t| t.near).map(|t| t.text.as_str()).collect();
    let far_words: usize = turns
        .iter()
        .filter(|t| !t.near)
        .map(|t| asr_bench::normalize::english().words(&t.text).len())
        .sum();
    let (mut echo, mut stray, mut own) = (0, 0, Vec::new());
    for (s, e, w) in words(mic) {
        let mid = (s + e) / 2.0;
        if talking(turns, true, mid, 0.3) {
            own.push(w);
        } else if talking(turns, false, mid, delay_s + 0.4) {
            echo += 1;
        } else {
            stray += 1;
        }
    }
    let (own_wer, _) = wer(&near_ref.join(" "), &own.join(" "));
    // Call-track words in your turns (shifted by the return delay) and not in theirs.
    let own_twice = return_s.map_or(0, |lag| {
        words(call)
            .iter()
            .filter(|(s, e, _)| {
                let mid = (s + e) / 2.0;
                talking(turns, true, mid - lag, 0.3) && !talking(turns, false, mid, 0.3)
            })
            .count()
    });
    Row {
        condition: condition.into(),
        variant: variant.into(),
        echo_words: echo,
        echo_pct: 100.0 * echo as f64 / far_words as f64,
        stray_words: stray,
        own_wer_pct: 100.0 * own_wer,
        own_twice,
        ..Default::default()
    }
}

fn write_wav(path: &Path, samples: &[f32]) {
    let spec = hound::WavSpec { channels: 1, sample_rate: SR as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).unwrap();
    }
    w.finalize().unwrap();
}

fn main() {
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let mut pack = home.join("folio-bench-pack");
    let mut models = home.join("folio-bench-models");
    let mut turns = 30;
    let mut out_dir = PathBuf::from("out");
    let (mut export, mut analyse) = (None::<PathBuf>, None::<PathBuf>);
    let (mut mic_path, mut raw_path, mut call_path) = (None::<PathBuf>, None::<PathBuf>, None::<PathBuf>);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--pack" => pack = args.next().unwrap().into(),
            "--models" => models = args.next().unwrap().into(),
            "--turns" => turns = args.next().unwrap().parse().unwrap(),
            "--out" => out_dir = args.next().unwrap().into(),
            "--export" => export = Some(args.next().unwrap().into()),
            "--analyse" => analyse = Some(args.next().unwrap().into()),
            "--mic" => mic_path = Some(args.next().unwrap().into()),
            "--raw" => raw_path = Some(args.next().unwrap().into()),
            "--call" => call_path = Some(args.next().unwrap().into()),
            other => panic!("unknown argument {other}"),
        }
    }
    if let Some(dir) = analyse {
        return analyse_recording(&dir, &models, &mic_path.unwrap(), &raw_path.unwrap(), &call_path.unwrap());
    }
    std::fs::create_dir_all(&out_dir).unwrap();

    let near = clips(&pack, "ami-sdm", turns / 2 + 1);
    let far = clips(&pack, "earnings22", turns / 2 + 1);
    let (you, them, placed) = conversation(&near, &far, turns);
    let near_level = rms(&near.iter().flat_map(|c| c.samples.iter().copied()).collect::<Vec<_>>());
    let secs = you.len() as f64 / SR as f64;
    let far_words: usize = placed.iter().filter(|t| !t.near).map(|t| asr_bench::normalize::english().words(&t.text).len()).sum();
    let near_words: usize = placed.iter().filter(|t| t.near).map(|t| asr_bench::normalize::english().words(&t.text).len()).sum();
    let overlaps = placed.windows(2).filter(|w| w[1].start < w[0].end).count();
    eprintln!("conversation: {secs:.0} s, {turns} turns ({overlaps} overlapping), your words {near_words}, theirs {far_words}");
    if let Some(dir) = export {
        std::fs::create_dir_all(&dir).unwrap();
        let pad = |x: &[f32]| {
            let mut v = vec![0.0; LEAD_S * SR];
            v.extend_from_slice(x);
            v.extend(std::iter::repeat_n(0.0, 3 * SR));
            v
        };
        write_wav(&dir.join("near.wav"), &pad(&you));
        write_wav(&dir.join("far.wav"), &pad(&them));
        let t: Vec<serde_json::Value> = placed
            .iter()
            .map(|t| serde_json::json!({ "near": t.near, "start": t.start + LEAD_S * SR, "end": t.end + LEAD_S * SR, "text": t.text }))
            .collect();
        std::fs::write(dir.join("turns.json"), serde_json::to_string_pretty(&t).unwrap()).unwrap();
        eprintln!("exported to {}", dir.display());
        return;
    }

    let mut cfg = EngineConfig::new(&models);
    cfg.num_threads = 4;
    let engine = SherpaEngine::new(&cfg).expect("engine");

    let mut rng = Rng(0x5eed_1234_abcd_0001);
    let room = noise(you.len(), -60.0, &mut rng);
    let t = Instant::now();
    let call = transcribe(&engine, &them);
    let asr_s = t.elapsed().as_secs_f64();
    let far_ref: Vec<&str> = placed.iter().filter(|t| !t.near).map(|t| t.text.as_str()).collect();
    let call_text: Vec<String> = words(&call).into_iter().map(|w| w.2).collect();
    let (call_wer, _) = wer(&far_ref.join(" "), &call_text.join(" "));
    eprintln!("call track WER {:.1}% (ASR {:.1} s for {secs:.0} s)", 100.0 * call_wer, asr_s);

    // (name, echo level dB or None for headphones, delay ms, own voice returns after s)
    let conditions: [(&str, Option<f32>, usize, Option<f64>); 5] = [
        ("headphones", None, 0, None),
        ("speakers -10 dB, 40 ms", Some(-10.0), 40, None),
        ("speakers 0 dB, 40 ms", Some(0.0), 40, None),
        ("speakers -10 dB, 150 ms", Some(-10.0), 150, None),
        ("speakers -10 dB, 40 ms, own voice returns", Some(-10.0), 40, Some(0.45)),
    ];
    let mut rows = Vec::new();
    for (name, level, delay_ms, returns) in conditions {
        let echo = match level {
            Some(l) => speaker_echo(&them, near_level, l, delay_ms, &mut rng),
            None => vec![0.0; you.len()],
        };
        let mic = add(&add(&you, &echo), &room);
        // The other side's echo canceller let your voice back onto the call track.
        let (call_track, call_segs) = match returns {
            Some(lag) => {
                let shift = (lag * SR as f64) as usize;
                let mut back = vec![0.0; you.len()];
                for i in shift..you.len() {
                    back[i] = you[i - shift] * db(-12.0);
                }
                let track = add(&them, &back);
                let segs = transcribe(&engine, &track);
                (track, segs)
            }
            None => (them.clone(), call.clone()),
        };
        let (cleaned, cpu, erle, aec_delay) = cancel(&call_track, &mic);
        let tag = name.split(',').next().unwrap().replace(' ', "_");
        if rows.is_empty() || name.contains("0 dB") {
            write_wav(&out_dir.join(format!("{tag}-mic.wav")), &mic);
            write_wav(&out_dir.join(format!("{tag}-mic-aec.wav")), &cleaned);
            write_wav(&out_dir.join("call.wav"), &call_track);
        }
        for (variant, audio) in [("raw", &mic), ("aec", &cleaned)] {
            let segs = transcribe(&engine, audio);
            let d = delay_ms as f64 / 1000.0;
            let mut row = score(name, variant, &segs, &call_segs, &placed, d, returns);
            if variant == "aec" {
                row.aec_cpu_pct = Some(100.0 * cpu);
                row.erle_db = erle;
                row.aec_delay_ms = aec_delay;
            }
            eprintln!("{name:44} {variant:10} echo {:4} ({:5.1}%) stray {:3} own WER {:5.1}% own twice {}", row.echo_words, row.echo_pct, row.stray_words, row.own_wer_pct, row.own_twice);
            rows.push(row);
            let (mut m, mut c) = (segs.clone(), call_segs.clone());
            let removed = dedup::remove_echoes(&mut m, &mut c);
            let mut row = score(name, &format!("{variant}+dedup"), &m, &c, &placed, d, returns);
            row.removed_mic = removed.mic_words;
            row.removed_call = removed.call_words;
            eprintln!("{name:44} {:10} echo {:4} ({:5.1}%) stray {:3} own WER {:5.1}% own twice {} (removed mic {}, call {})", format!("{variant}+dedup"), row.echo_words, row.echo_pct, row.stray_words, row.own_wer_pct, row.own_twice, removed.mic_words, removed.call_words);
            rows.push(row);
        }
    }
    let report = serde_json::json!({
        "seconds": secs,
        "turns": turns,
        "overlapping_turns": overlaps,
        "your_words": near_words,
        "their_words": far_words,
        "call_track_wer_pct": 100.0 * call_wer,
        "rows": rows,
    });
    std::fs::write(out_dir.join("echo_bench.json"), serde_json::to_string_pretty(&report).unwrap()).unwrap();
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}

/// Silence before the conversation in the exported files, so recording is
/// running before anyone talks.
const LEAD_S: usize = 6;

/// 10 ms RMS levels.
fn envelope(x: &[f32]) -> Vec<f64> {
    x.chunks(160).map(|c| rms(c) as f64).collect()
}

/// Where `file` starts in `recording` (seconds, `recording` index minus
/// `file` index), searched over -5..`max_s`, and the correlation there.
fn offset(file: &[f32], recording: &[f32], max_s: usize) -> (f64, f64) {
    let (a, b) = (envelope(file), envelope(recording));
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    let (ma, mb) = (mean(&a), mean(&b));
    let mut best = (0i64, f64::MIN);
    // A file may also have started a little before the recording (negative).
    for lag in -500i64..(max_s * 100).min(b.len()) as i64 {
        let (mut s, mut ea, mut eb) = (0.0, 0.0, 0.0);
        for i in 0..a.len() {
            let j = i as i64 + lag;
            if j < 0 {
                continue;
            }
            let Some(y) = b.get(j as usize) else { break };
            let (x, y) = (a[i] - ma, y - mb);
            s += x * y;
            ea += x * x;
            eb += y * y;
        }
        let c = s / (ea.sqrt() * eb.sqrt()).max(1e-12);
        if c > best.1 {
            best = (lag, c);
        }
    }
    (best.0 as f64 / 100.0, best.1)
}

fn level_db(x: &[f32], turns: &[Turn], near: bool, only: bool) -> f64 {
    let mut acc = (0.0f64, 0usize);
    for (i, s) in x.iter().enumerate() {
        let t = i as f64 / SR as f64;
        let mine = talking(turns, near, t, 0.0);
        let other = talking(turns, !near, t, 0.3);
        if mine && (!only || !other) {
            acc.0 += (*s as f64).powi(2);
            acc.1 += 1;
        }
    }
    10.0 * (acc.0 / acc.1.max(1) as f64).max(1e-12).log10()
}

fn analyse_recording(dir: &Path, models: &Path, mic: &Path, raw: &Path, call: &Path) {
    let load = |p: &Path| engine::load_wav_16k_mono(p).expect("16 kHz mono WAV").0;
    let (near, far) = (load(&dir.join("near.wav")), load(&dir.join("far.wav")));
    let (mic, raw, call) = (load(mic), load(raw), load(call));
    let v: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(dir.join("turns.json")).unwrap()).unwrap();
    let (far_at, far_c) = offset(&far, &call, 60);
    let (near_at, near_c) = offset(&near, &raw, 60);
    let (aec_near_at, aec_c) = offset(&near, &mic, 60);
    eprintln!("far.wav starts {far_at:.2} s into the call track (r {far_c:.2}); near.wav {near_at:.2} s into the raw mic (r {near_c:.2}), {aec_near_at:.2} s into the recorded mic (r {aec_c:.2})");
    let shift = |at: f64| (at * SR as f64) as i64;
    let turns_for = |near_shift: i64| -> Vec<Turn> {
        v.iter()
            .map(|t| {
                let near = t["near"].as_bool().unwrap();
                let d = if near { near_shift } else { shift(far_at) };
                Turn {
                    near,
                    start: (t["start"].as_i64().unwrap() + d).max(0) as usize,
                    end: (t["end"].as_i64().unwrap() + d).max(0) as usize,
                    text: t["text"].as_str().unwrap().to_string(),
                }
            })
            .collect()
    };
    let (raw_turns, mic_turns) = (turns_for(shift(near_at)), turns_for(shift(aec_near_at)));
    // How loud the call is at the microphone, against "you", where each is alone.
    let echo_db = level_db(&raw, &raw_turns, false, true) - level_db(&raw, &raw_turns, true, true);
    let after_db = level_db(&mic, &mic_turns, false, true) - level_db(&mic, &mic_turns, true, true);
    eprintln!("call at the mic vs you: {echo_db:.1} dB raw, {after_db:.1} dB as recorded");

    let mut cfg = EngineConfig::new(models);
    cfg.num_threads = 4;
    let engine = SherpaEngine::new(&cfg).expect("engine");
    let call_segs = transcribe(&engine, &call);
    let far_ref: Vec<&str> = raw_turns.iter().filter(|t| !t.near).map(|t| t.text.as_str()).collect();
    let call_text: Vec<String> = words(&call_segs).into_iter().map(|w| w.2).collect();
    let (call_wer, _) = wer(&far_ref.join(" "), &call_text.join(" "));
    eprintln!("call track WER {:.1}%", 100.0 * call_wer);
    let mut rows = Vec::new();
    for (variant, audio, turns) in [("raw", &raw, &raw_turns), ("as recorded", &mic, &mic_turns)] {
        let segs = transcribe(&engine, audio);
        let row = score("acoustic", variant, &segs, &call_segs, turns, 0.2, None);
        eprintln!("{variant:22} echo {:4} ({:5.1}%) stray {:3} own WER {:5.1}%", row.echo_words, row.echo_pct, row.stray_words, row.own_wer_pct);
        rows.push(row);
        let (mut m, mut c) = (segs.clone(), call_segs.clone());
        let removed = dedup::remove_echoes(&mut m, &mut c);
        let mut row = score("acoustic", &format!("{variant}+dedup"), &m, &c, turns, 0.2, None);
        row.removed_mic = removed.mic_words;
        row.removed_call = removed.call_words;
        eprintln!("{:22} echo {:4} ({:5.1}%) stray {:3} own WER {:5.1}% (removed mic {}, call {})", format!("{variant}+dedup"), row.echo_words, row.echo_pct, row.stray_words, row.own_wer_pct, removed.mic_words, removed.call_words);
        rows.push(row);
    }
    let report = serde_json::json!({
        "far_offset_s": far_at, "far_r": far_c, "near_offset_raw_s": near_at, "near_r": near_c,
        "near_offset_recorded_s": aec_near_at, "recorded_r": aec_c,
        "call_vs_you_at_mic_db_raw": echo_db, "call_vs_you_at_mic_db_recorded": after_db,
        "call_track_wer_pct": 100.0 * call_wer, "rows": rows,
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}
