//! Tidying the speaker labels that sherpa-onnx works out on Auto (no speaker
//! count given). Its grouping splits one person's voice into several labels in
//! a group meeting on a room microphone: four people in a 17-minute AMI meeting
//! got 15. These rules join labels by each label's average voiceprint. They
//! adapt Sokki's `merge_similar` (feynnon/sokki, MIT), and don't use its
//! "ghost" rule (a tiny label goes to the nearest speaker), which removed the
//! own label of a quiet person.
//!
//! Chosen on four 5-minute AMI excerpts (ES2011a, IB4001, IS1008a, TS3004a),
//! then checked on three others and two whole meetings, where right labelling
//! went from 64% to 73% and from 54% to 73%, with 7 labels in each, down from
//! 15 and 11. The two-voice recordings of #54 were unchanged.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::{merge, AsrSegment, SpeakerSpan, Transcript, UNKNOWN_SPEAKER};

/// Two labels whose voiceprints match at least this well (cosine) are one
/// person. One person's labels in the IS1009a meeting matched 0.76–0.89, and
/// different people's labels never more than 0.68. 0.65 did as well on the
/// tuning excerpts; 0.7 is less eager to join two people.
const SAME_VOICE: f32 = 0.7;

/// A label with less than this share of the labelled speech is small.
const SMALL_SHARE: f64 = 0.05;

/// A small label joins the label it sounds most like only at this match or
/// better; otherwise it may be a quiet person and keeps its own label. A quiet
/// person's label in ES2011a (7 s of speech) matched others at most 0.35, and
/// below 0.4 it was lost; 0.45 leaves a margin.
const SMALL_MATCH: f32 = 0.45;

/// `spans` with labels that sound alike joined (see [`SAME_VOICE`] and
/// [`SMALL_MATCH`]): a joined label takes the name of the one it joins, so the
/// names that are left may have gaps ([`number_by_first_word`] closes them).
/// `spans` are in order of start, as [`crate::Diarizer::diarize`] gives them.
/// `voiceprints` holds each label's average voiceprint; a label without one is
/// left as it is.
pub fn tidy_labels(spans: &[SpeakerSpan], voiceprints: &BTreeMap<String, Vec<f32>>) -> Vec<SpeakerSpan> {
    // Only labels heard in `spans` take part, and `join` keeps that true, so
    // the labels that can be joined are the keys of `prints`.
    let heard: BTreeSet<&str> = spans.iter().map(|s| s.speaker.as_str()).collect();
    let mut prints: BTreeMap<String, Vec<f32>> = voiceprints
        .iter()
        .filter(|(l, _)| heard.contains(l.as_str()))
        .map(|(l, v)| (l.clone(), unit(v).unwrap_or_else(|| v.clone())))
        .collect();
    let mut spans = spans.to_vec();

    // One voice split in two: join the closest pair, smaller into larger.
    loop {
        let labels: Vec<String> = prints.keys().cloned().collect();
        let closest = labels
            .iter()
            .enumerate()
            .flat_map(|(i, a)| labels[i + 1..].iter().map(move |b| (a, b)))
            .map(|(a, b)| (cosine(&prints[a], &prints[b]), a.clone(), b.clone()))
            .max_by(|x, y| x.0.total_cmp(&y.0));
        match closest {
            Some((similarity, a, b)) if similarity >= SAME_VOICE => {
                let (from, into) = if talk(&spans, &a) < talk(&spans, &b) { (a, b) } else { (b, a) };
                join(&mut spans, &mut prints, &from, &into);
            }
            _ => break,
        }
    }

    // Small labels, smallest first, into the label they sound most like.
    let total: f64 = spans.iter().map(|s| s.end - s.start).sum();
    let mut kept: BTreeSet<String> = BTreeSet::new();
    loop {
        let labels: Vec<String> = prints.keys().cloned().collect();
        let smallest = labels
            .iter()
            .filter(|l| !kept.contains(*l))
            .map(|l| (talk(&spans, l), l))
            .filter(|(seconds, _)| *seconds < SMALL_SHARE * total)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, l)| l.clone());
        let Some(small) = smallest else { break };
        let closest = labels
            .iter()
            .filter(|l| **l != small)
            .map(|l| (cosine(&prints[&small], &prints[l]), l.clone()))
            .max_by(|x, y| x.0.total_cmp(&y.0));
        match closest {
            Some((similarity, into)) if similarity >= SMALL_MATCH => join(&mut spans, &mut prints, &small, &into),
            _ => {
                kept.insert(small);
            }
        }
    }

    spans
}

/// The transcript of `asr` with each word's speaker from `spans` (see
/// [`merge::merge`]), numbered by first word ([`number_by_first_word`]).
pub fn attach(asr: &[AsrSegment], spans: &[SpeakerSpan]) -> Transcript {
    let mut transcript = merge::merge(asr, spans);
    number_by_first_word(&mut transcript);
    transcript
}

/// Renames the speakers in `transcript` `SPEAKER_00`, `SPEAKER_01`… in the
/// order their first word is said, so the labels read in order, with no gaps.
/// This is done on the words rather than the spans: a word goes to the span it
/// overlaps most, so a speaker whose first span lies inside someone else's is
/// first heard later. `UNKNOWN` stays as it is.
pub fn number_by_first_word(transcript: &mut Transcript) {
    let mut first_words: Vec<(f64, String)> = transcript
        .segments
        .iter()
        .flat_map(|segment| &segment.words)
        .filter_map(|word| word.speaker.clone().map(|speaker| (word.start, speaker)))
        .filter(|(_, speaker)| speaker != UNKNOWN_SPEAKER)
        .collect();
    first_words.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut names: HashMap<String, String> = HashMap::new();
    for (_, speaker) in first_words {
        let next = names.len();
        names.entry(speaker).or_insert_with(|| format!("SPEAKER_{next:02}"));
    }
    let rename = |speaker: &mut Option<String>| {
        if let Some(name) = speaker.as_ref().and_then(|s| names.get(s)) {
            *speaker = Some(name.clone());
        }
    };
    for segment in &mut transcript.segments {
        segment.words.iter_mut().for_each(|word| rename(&mut word.speaker));
        rename(&mut segment.speaker);
    }
}

/// Seconds of speech under `label`.
fn talk(spans: &[SpeakerSpan], label: &str) -> f64 {
    spans.iter().filter(|s| s.speaker == label).map(|s| s.end - s.start).sum()
}

/// Relabel `from` as `into`; `into`'s voiceprint becomes the two weighted by speech.
/// Where `from` and `into` were heard at once, their spans become one, so that
/// speech counts once (in [`talk`], and when a continued recording matches its
/// voices to the earlier speakers). `spans` stay in order of start.
fn join(spans: &mut Vec<SpeakerSpan>, prints: &mut BTreeMap<String, Vec<f32>>, from: &str, into: &str) {
    let (wf, wi) = (talk(spans, from) as f32, talk(spans, into) as f32);
    if let (Some(pf), Some(pi)) = (prints.remove(from), prints.get(into)) {
        let mixed: Vec<f32> = pf.iter().zip(pi).map(|(f, i)| wf * f + wi * i).collect();
        prints.insert(into.to_string(), unit(&mixed).unwrap_or(mixed));
    }
    let mut joined: Vec<SpeakerSpan> = Vec::with_capacity(spans.len());
    let mut last: Option<usize> = None;
    for mut s in spans.drain(..) {
        if s.speaker == from {
            s.speaker = into.to_string();
        }
        if s.speaker == into {
            if let Some(i) = last.filter(|&i| s.start < joined[i].end) {
                joined[i].end = joined[i].end.max(s.end);
                continue;
            }
            last = Some(joined.len());
        }
        joined.push(s);
    }
    *spans = joined;
}

/// `v` scaled to length 1, or `None` if it has no length.
pub(crate) fn unit(v: &[f32]) -> Option<Vec<f32>> {
    let length = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    (length > 0.0).then(|| v.iter().map(|x| x / length).collect())
}

/// Cosine of two unit vectors.
fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Segment, Word};

    fn span(speaker: &str, start: f64, end: f64) -> SpeakerSpan {
        SpeakerSpan { speaker: speaker.into(), start, end }
    }

    fn prints(of: &[(&str, [f32; 3])]) -> BTreeMap<String, Vec<f32>> {
        of.iter().map(|(l, v)| (l.to_string(), v.to_vec())).collect()
    }

    /// One person split in two (their voiceprints match 0.8), and someone else.
    #[test]
    fn two_labels_that_sound_alike_become_one() {
        let spans = [span("SPEAKER_00", 0.0, 10.0), span("SPEAKER_01", 10.0, 14.0), span("SPEAKER_02", 14.0, 24.0)];
        let voices = prints(&[
            ("SPEAKER_00", [1.0, 0.0, 0.0]),
            ("SPEAKER_01", [0.8, 0.6, 0.0]),
            ("SPEAKER_02", [0.0, 0.0, 1.0]),
        ]);
        assert_eq!(
            tidy_labels(&spans, &voices),
            vec![span("SPEAKER_00", 0.0, 10.0), span("SPEAKER_00", 10.0, 14.0), span("SPEAKER_02", 14.0, 24.0)]
        );
    }

    /// One person split in two, both heard from 4 to 10 s: once joined, those
    /// six seconds are one person's speech once, not twice.
    #[test]
    fn speech_heard_under_both_joined_labels_counts_once() {
        let spans = [span("SPEAKER_00", 0.0, 10.0), span("SPEAKER_01", 4.0, 12.0), span("SPEAKER_02", 14.0, 24.0)];
        let voices = prints(&[
            ("SPEAKER_00", [1.0, 0.0, 0.0]),
            ("SPEAKER_01", [0.8, 0.6, 0.0]),
            ("SPEAKER_02", [0.0, 0.0, 1.0]),
        ]);
        assert_eq!(
            tidy_labels(&spans, &voices),
            vec![span("SPEAKER_00", 0.0, 12.0), span("SPEAKER_02", 14.0, 24.0)]
        );
    }

    /// Someone says two seconds in all, in a voice like no one else's.
    #[test]
    fn a_small_label_that_sounds_like_no_one_keeps_its_own_label() {
        let spans = [span("SPEAKER_00", 0.0, 60.0), span("SPEAKER_01", 60.0, 120.0), span("SPEAKER_02", 120.0, 122.0)];
        let voices = prints(&[
            ("SPEAKER_00", [1.0, 0.0, 0.0]),
            ("SPEAKER_01", [0.0, 1.0, 0.0]),
            ("SPEAKER_02", [0.0, 0.0, 1.0]),
        ]);
        assert_eq!(tidy_labels(&spans, &voices), spans.to_vec());
    }

    /// Two seconds that match SPEAKER_00's voice 0.6: too little to be one
    /// person split in two, enough to be part of them.
    #[test]
    fn a_small_label_that_sounds_like_a_bigger_one_joins_it() {
        let spans = [span("SPEAKER_00", 0.0, 60.0), span("SPEAKER_01", 60.0, 120.0), span("SPEAKER_02", 120.0, 122.0)];
        let voices = prints(&[
            ("SPEAKER_00", [1.0, 0.0, 0.0]),
            ("SPEAKER_01", [0.0, 1.0, 0.0]),
            ("SPEAKER_02", [0.6, 0.0, 0.8]),
        ]);
        assert_eq!(
            tidy_labels(&spans, &voices),
            vec![span("SPEAKER_00", 0.0, 60.0), span("SPEAKER_01", 60.0, 120.0), span("SPEAKER_00", 120.0, 122.0)]
        );
    }

    /// A segment of `(speaker, start)` words, each a second long, whose own
    /// speaker is its first word's.
    fn segment(words: &[(&str, f64)]) -> Segment {
        Segment {
            start: words[0].1,
            end: words[words.len() - 1].1 + 1.0,
            text: String::new(),
            speaker: Some(words[0].0.into()),
            words: words
                .iter()
                .map(|(speaker, start)| Word {
                    word: "w".into(),
                    start: *start,
                    end: start + 1.0,
                    speaker: Some(speaker.to_string()),
                    original: None,
                })
                .collect(),
        }
    }

    /// Who said each word, and each segment's speaker.
    fn speakers(transcript: &Transcript) -> Vec<String> {
        let mut out = Vec::new();
        for segment in &transcript.segments {
            out.extend(segment.words.iter().map(|word| word.speaker.clone().unwrap()));
            out.push(format!("segment: {}", segment.speaker.clone().unwrap()));
        }
        out
    }

    /// SPEAKER_07 says the first word, and SPEAKER_02 isn't heard until later,
    /// as in a meeting where SPEAKER_02's first span lay inside SPEAKER_07's.
    #[test]
    fn speakers_are_numbered_by_first_word_without_gaps() {
        let mut transcript = Transcript {
            segments: vec![
                segment(&[("SPEAKER_07", 0.0), ("UNKNOWN", 1.0), ("SPEAKER_07", 2.0)]),
                segment(&[("SPEAKER_02", 3.0), ("SPEAKER_07", 4.0)]),
            ],
        };
        number_by_first_word(&mut transcript);
        assert_eq!(
            speakers(&transcript),
            [
                "SPEAKER_00",
                "UNKNOWN",
                "SPEAKER_00",
                "segment: SPEAKER_00",
                "SPEAKER_01",
                "SPEAKER_00",
                "segment: SPEAKER_01",
            ]
        );
    }
}
