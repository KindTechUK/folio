//! SPIKE S8. Removes microphone words that are the call heard through the
//! speakers: the same words, at nearly the same time, on both tracks.
//!
//! Ported from Anarlog's cross-channel bleed filter,
//! `fastrepl/anarlog@2fab7ca5fd75c7e0fc12b638f16df45f3a62c692:
//! crates/listener2-core/src/batch/bleed.rs` (`mark_bleed_words`,
//! `words_time_aligned`, `normalize_bleed_token`), changed only to read Folio's
//! segments: the microphone is the one channel, the call the other.
//! - A microphone word matches a call word with the same normalized text that
//!   starts within 1 s of it and overlaps it within 0.75 s.
//! - The matches are chained as the longest run in order on both sides.
//! - Only runs of 2 or more matched words, with nothing but empty tokens
//!   between them and gaps of at most 1 s, are removed.
//!   So a "yes" both sides say at once stays.
//! - Only microphone words are removed; the call track is never changed.
//!
//! Anarlog's code is MIT-licensed:
//!
//! MIT License
//!
//! Copyright (c) 2023-present Fastrepl, Inc.
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.
//!
//! No Tauri types here: the spike's bench includes this file too.

use engine::{AsrSegment, Word};

const BLEED_MAX_START_DELTA_SECS: f64 = 1.0;
const BLEED_OVERLAP_TOLERANCE_SECS: f64 = 0.75;
const BLEED_MAX_GAP_SECS: f64 = 1.0;
const BLEED_MIN_MATCHED_WORDS: usize = 2;

#[derive(Debug, Default, Clone, Copy, serde::Serialize)]
pub struct Removed {
    pub mic_words: usize,
}

/// Remove from `mic` the words that echo `call`. Both come sorted by start.
pub fn remove_echoes(mic: &mut Vec<AsrSegment>, call: &[AsrSegment]) -> Removed {
    let mic_words: Vec<&Word> = mic.iter().flat_map(|s| s.words.iter()).collect();
    let mut remote_refs: Vec<&Word> = call.iter().flat_map(|s| s.words.iter()).collect();
    let mut mic_refs: Vec<(usize, &Word)> = mic_words.iter().copied().enumerate().collect();
    mic_refs.sort_by(|(_, left), (_, right)| left.start.total_cmp(&right.start));
    remote_refs.sort_by(|left, right| left.start.total_cmp(&right.start));
    let mut suppress = vec![false; mic_words.len()];
    mark_bleed_words(&mic_refs, &remote_refs, &mut suppress);
    Removed { mic_words: apply_suppression(mic, &suppress) }
}

fn normalize_bleed_token(word: &Word) -> String {
    word.word.chars().filter(|ch| ch.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn words_time_aligned(mic: &Word, remote: &Word) -> bool {
    let mic_end = mic.end.max(mic.start);
    let remote_end = remote.end.max(remote.start);
    (mic.start - remote.start).abs() <= BLEED_MAX_START_DELTA_SECS
        && mic.start <= remote_end + BLEED_OVERLAP_TOLERANCE_SECS
        && remote.start <= mic_end + BLEED_OVERLAP_TOLERANCE_SECS
}

fn word_midpoint(word: &Word) -> f64 {
    0.5 * (word.start + word.end.max(word.start))
}

fn word_time_delta(mic: &Word, remote: &Word) -> f64 {
    (word_midpoint(mic) - word_midpoint(remote)).abs()
}

// Anarlog's `mark_bleed_words`, unchanged.
fn mark_bleed_words(mic_refs: &[(usize, &Word)], remote_refs: &[&Word], suppress: &mut [bool]) {
    if mic_refs.len() < BLEED_MIN_MATCHED_WORDS || remote_refs.len() < BLEED_MIN_MATCHED_WORDS {
        return;
    }

    let mic_norm: Vec<String> = mic_refs.iter().map(|(_, word)| normalize_bleed_token(word)).collect();
    let remote_norm: Vec<String> = remote_refs.iter().map(|word| normalize_bleed_token(word)).collect();

    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut prev: Vec<Option<usize>> = Vec::new();
    let mut tails: Vec<usize> = Vec::new();

    let mut remote_lo = 0usize;
    for (mi, &(_, mic_word)) in mic_refs.iter().enumerate() {
        if mic_norm[mi].is_empty() || !mic_word.start.is_finite() {
            continue;
        }
        let window_start = mic_word.start - BLEED_MAX_START_DELTA_SECS;
        while remote_lo < remote_refs.len() && remote_refs[remote_lo].start < window_start {
            remote_lo += 1;
        }
        let mut matching_ris = Vec::new();
        for (ri, remote_word) in remote_refs.iter().enumerate().skip(remote_lo) {
            if !remote_word.start.is_finite() {
                continue;
            }
            if remote_word.start > mic_word.start + BLEED_MAX_START_DELTA_SECS {
                break;
            }
            if !remote_norm[ri].is_empty()
                && mic_norm[mi] == remote_norm[ri]
                && words_time_aligned(mic_word, remote_word)
            {
                matching_ris.push(ri);
            }
        }
        for ri in matching_ris.into_iter().rev() {
            let pos = tails.partition_point(|&pair_idx| pairs[pair_idx].1 < ri);
            if let Some(&existing_idx) = tails.get(pos) {
                let (existing_mi, existing_ri) = pairs[existing_idx];
                let new_delta = word_time_delta(mic_word, remote_refs[ri]);
                let existing_delta = word_time_delta(mic_refs[existing_mi].1, remote_refs[existing_ri]);
                if existing_ri == ri && new_delta.partial_cmp(&existing_delta) != Some(std::cmp::Ordering::Less) {
                    continue;
                }
            }
            let parent = pos.checked_sub(1).map(|idx| tails[idx]);
            let pair_idx = pairs.len();
            pairs.push((mi, ri));
            prev.push(parent);
            if pos == tails.len() {
                tails.push(pair_idx);
            } else {
                tails[pos] = pair_idx;
            }
        }
    }

    if tails.len() < BLEED_MIN_MATCHED_WORDS {
        return;
    }

    let mut matched = Vec::with_capacity(tails.len());
    let mut cursor = tails.last().copied();
    while let Some(pair_idx) = cursor {
        matched.push(pairs[pair_idx]);
        cursor = prev[pair_idx];
    }
    matched.reverse();

    let mut run_start = 0usize;
    while run_start < matched.len() {
        let mut run_end = run_start + 1;
        while run_end < matched.len() {
            let (prev_mi, prev_ri) = matched[run_end - 1];
            let (next_mi, next_ri) = matched[run_end];
            let prev_word = mic_refs[prev_mi].1;
            let next_word = mic_refs[next_mi].1;
            let prev_end = prev_word.end.max(prev_word.start);
            let gap = next_word.start - prev_end;
            let mic_contiguous = ((prev_mi + 1)..next_mi).all(|idx| mic_norm[idx].is_empty());
            let remote_contiguous = ((prev_ri + 1)..next_ri).all(|idx| remote_norm[idx].is_empty());
            if mic_contiguous && remote_contiguous && gap <= BLEED_MAX_GAP_SECS {
                run_end += 1;
            } else {
                break;
            }
        }

        let run = &matched[run_start..run_end];
        if run.len() >= BLEED_MIN_MATCHED_WORDS {
            for &(mi, _) in run {
                suppress[mic_refs[mi].0] = true;
            }
            for pair in run.windows(2) {
                let (prev_mi, _) = pair[0];
                let (next_mi, _) = pair[1];
                for mid_mi in (prev_mi + 1)..next_mi {
                    if mic_norm[mid_mi].is_empty() {
                        suppress[mic_refs[mid_mi].0] = true;
                    }
                }
            }
        }

        run_start = run_end;
    }
}

/// Drop the suppressed words (indexed in segment order), rebuild each changed
/// segment's text, and drop segments left empty. Returns how many went.
fn apply_suppression(segments: &mut Vec<AsrSegment>, suppress: &[bool]) -> usize {
    if !suppress.iter().any(|&flag| flag) {
        return 0;
    }
    let mut index = 0usize;
    let mut removed = 0;
    for seg in segments.iter_mut() {
        let before = seg.words.len();
        seg.words.retain(|_| {
            let keep = !suppress[index];
            index += 1;
            keep
        });
        if seg.words.len() != before {
            removed += before - seg.words.len();
            seg.text = seg
                .words
                .iter()
                .map(|w| w.word.trim())
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
        }
    }
    segments.retain(|s| !s.words.is_empty());
    removed
}
