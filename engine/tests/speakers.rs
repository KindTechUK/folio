//! Regression (#54): speaker labels put the turns of a clear two-voice
//! recording under the wrong speakers, worst with the speaker count given.
//!
//! The recordings are made when the test runs, with macOS's built-in voices
//! (which may not be redistributed, so they aren't in the repo): ten short
//! turns one second apart, Daniel taking turns with Moira, then with Samantha.
//!
//! `#[ignore]`d, and macOS only: needs the speaker models pinned in
//! `scripts/build-model-packs.sh` (it fails with those of v0.2.1's pack):
//!
//!     FOLIO_MODELS_DIR=<dir> cargo test --release --test speakers -- --include-ignored
#![cfg(target_os = "macos")]

use std::collections::BTreeMap;
use std::process::Command;

use engine::decode::TARGET_SAMPLE_RATE;
use engine::{decode_to_16k_mono, Diarizer, SpeakerSpan};

/// What is said, the two voices taking turns.
const TURNS: [&str; 10] = [
    "Thanks for staying on after the session. How did this morning go?",
    "Busier than last week. We had twenty-three people through the door, and six of them were new.",
    "Six new. Do we know how they heard about us?",
    "Mostly from the notice board at the library. Two of them came along with a neighbour.",
    "That is good to hear. Did anything go wrong that we should fix before Thursday?",
    "We ran out of sign-in forms by eleven o'clock, and the kettle keeps tripping the fuse.",
    "I will print more forms tonight. Could you ask the hall about the kettle?",
    "Yes. I will ring them tomorrow morning.",
    "One last thing. Would you be happy to show the new volunteers round next week?",
    "Of course. I would enjoy that.",
];

/// The recording, each turn decoded as an import is, and when each turn starts
/// and ends in it (seconds).
fn recording_of(voices: [&str; 2]) -> (Vec<f32>, Vec<(f64, f64)>) {
    // `say` silently falls back to the default voice when one is missing.
    let installed = Command::new("say").args(["-v", "?"]).output().expect("run say").stdout;
    let installed = String::from_utf8_lossy(&installed);
    for voice in voices {
        assert!(installed.lines().any(|l| l.starts_with(voice)), "install the macOS voice {voice}");
    }

    let wav = std::env::temp_dir().join(format!("folio-two-voices-{}.wav", std::process::id()));
    let seconds = |samples: usize| samples as f64 / f64::from(TARGET_SAMPLE_RATE);
    let (mut samples, mut turns) = (Vec::new(), Vec::new());
    for (text, voice) in TURNS.into_iter().zip(voices.into_iter().cycle()) {
        let said = Command::new("say")
            .args(["-v", voice, "--data-format=LEI16@22050", "-o"])
            .arg(&wav)
            .arg(text)
            .status()
            .expect("run say");
        assert!(said.success(), "say failed for {voice}");
        let start = samples.len();
        samples.extend(decode_to_16k_mono(&wav).unwrap().0);
        turns.push((seconds(start), seconds(samples.len())));
        samples.resize(samples.len() + TARGET_SAMPLE_RATE as usize, 0.0);
    }
    let _ = std::fs::remove_file(&wav);
    (samples, turns)
}

/// The speaker heard longest in each turn, numbered in the order they first speak.
fn speaker_of_each_turn(spans: &[SpeakerSpan], turns: &[(f64, f64)]) -> Vec<usize> {
    let mut seen: Vec<&str> = Vec::new();
    turns
        .iter()
        .map(|&(start, end)| {
            let mut heard: BTreeMap<&str, f64> = BTreeMap::new();
            for s in spans {
                let overlap = (s.end.min(end) - s.start.max(start)).max(0.0);
                *heard.entry(s.speaker.as_str()).or_default() += overlap;
            }
            let (longest, _) = heard
                .into_iter()
                .filter(|&(_, time)| time > 0.0)
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap_or_else(|| panic!("no speaker found between {start:.1} s and {end:.1} s"));
            seen.iter().position(|s| *s == longest).unwrap_or_else(|| {
                seen.push(longest);
                seen.len() - 1
            })
        })
        .collect()
}

#[test]
#[ignore = "requires the speaker models; see module docs"]
fn two_voices_taking_turns_get_a_label_each() {
    let models = std::env::var("FOLIO_MODELS_DIR").expect("set FOLIO_MODELS_DIR");
    let diarizer = Diarizer::new(models, 4).unwrap();
    for voices in [["Daniel", "Moira"], ["Daniel", "Samantha"]] {
        let (samples, turns) = recording_of(voices);
        let labels = |count| {
            let spans = diarizer.diarize(&samples, TARGET_SAMPLE_RATE, count).unwrap();
            speaker_of_each_turn(&spans, &turns)
        };
        let (counted, auto) = (labels(Some(2)), labels(None));
        let taking_turns = [0, 1, 0, 1, 0, 1, 0, 1, 0, 1];
        assert!(
            counted == taking_turns && auto == taking_turns,
            "{voices:?}\nwith the count set to 2: {counted:?}\nworked out by itself: {auto:?}"
        );
    }
}
