//! SPIKE S8. Removes words that were transcribed twice, once from each track.
//!
//! The two tracks share one timeline, so an echo is the same words at nearly
//! the same time:
//! - the call heard through the laptop's speakers and picked up by the
//!   microphone: the microphone's copy comes a little later (output latency
//!   plus the trip through the air) and goes;
//! - the user's own voice coming back on the call track (the other side's
//!   echo canceller let it through): the call's copy comes later by a network
//!   round trip and goes.
//!
//! A word is only dropped in a run of at least two matching words, so a "yes"
//! said by both sides at once stays. An unmatched word between two dropped
//! ones within a second goes too: echoes are often misheard.
//!
//! No Tauri types here: the spike's bench includes this file too.

use engine::AsrSegment;

/// Microphone copy later than the call's by up to this (seconds), or earlier
/// by up to `MIC_LEAD`: speaker echo. ASR word times are only good to ~0.1 s.
pub const MIC_LAG: f64 = 1.0;
pub const MIC_LEAD: f64 = 0.3;
/// Call copy later than the microphone's by more than `MIC_LEAD` and up to
/// this: the user's own voice coming back.
pub const CALL_LAG: f64 = 2.0;

#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
pub struct Removed {
    pub mic_words: usize,
    pub call_words: usize,
}

pub fn norm(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric() || *c == '\'')
        .flat_map(char::to_lowercase)
        .collect()
}

struct Flat {
    norm: String,
    start: f64,
}

/// Segments come sorted by start, and so do their words.
fn flatten(segments: &[AsrSegment]) -> Vec<Flat> {
    segments
        .iter()
        .flat_map(|s| s.words.iter())
        .map(|w| Flat { norm: norm(&w.word), start: w.start })
        .collect()
}

/// Which of `words` echo one of `others` (sorted by start): `word.start -
/// other.start` in `[lo, hi]`.
fn matches(words: &[Flat], others: &[Flat], lo: f64, hi: f64) -> Vec<bool> {
    words
        .iter()
        .map(|w| {
            let from = others.partition_point(|o| o.start < w.start - hi);
            let to = others.partition_point(|o| o.start <= w.start - lo);
            !w.norm.is_empty() && others[from..to.max(from)].iter().any(|o| o.norm == w.norm)
        })
        .collect()
}

/// Runs of two or more matches, plus single unmatched words between two of them.
fn runs(words: &[Flat], matched: &[bool]) -> Vec<bool> {
    let n = matched.len();
    let mut drop = vec![false; n];
    for i in 0..n {
        let prev = i > 0 && matched[i - 1];
        let next = i + 1 < n && matched[i + 1];
        drop[i] = matched[i] && (prev || next);
    }
    for i in 1..n.saturating_sub(1) {
        if !drop[i] && drop[i - 1] && drop[i + 1] && words[i + 1].start - words[i - 1].start <= 1.0 {
            drop[i] = true;
        }
    }
    drop
}

fn remove(segments: &mut Vec<AsrSegment>, drop: &[bool]) -> usize {
    let mut k = 0;
    let mut removed = 0;
    for seg in segments.iter_mut() {
        let before = seg.words.len();
        seg.words.retain(|_| {
            let keep = !drop[k];
            k += 1;
            keep
        });
        if seg.words.len() != before {
            removed += before - seg.words.len();
            seg.text = seg.words.iter().map(|w| w.word.as_str()).collect::<Vec<_>>().join(" ");
        }
    }
    segments.retain(|s| !s.words.is_empty());
    removed
}

pub fn remove_echoes(mic: &mut Vec<AsrSegment>, call: &mut Vec<AsrSegment>) -> Removed {
    let (m, c) = (flatten(mic), flatten(call));
    let mic_drop = runs(&m, &matches(&m, &c, -MIC_LEAD, MIC_LAG));
    let call_drop = runs(&c, &matches(&c, &m, MIC_LEAD + 1e-9, CALL_LAG));
    Removed { mic_words: remove(mic, &mic_drop), call_words: remove(call, &call_drop) }
}
