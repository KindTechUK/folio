//! On Auto, a four-person meeting on a room microphone got a dozen speaker
//! labels or more: one person's voice split across several.
//!
//! The meetings are the bench pack's whole AMI meetings (`ami-sdm-long`), with
//! who spoke when from its `ami-sdm-long-speakers` set.
//!
//! `#[ignore]`d: needs the speaker models pinned in
//! `scripts/build-model-packs.sh` and the bench pack:
//!
//!     FOLIO_MODELS_DIR=<dir> FOLIO_BENCH_PACK=<pack> \
//!         cargo test --release --test meetings -- --include-ignored

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use engine::{load_wav_16k_mono, Diarizer};

#[test]
#[ignore = "requires the speaker models and the bench pack; see module docs"]
fn four_people_in_a_meeting_get_a_label_each_not_a_dozen() {
    let env = |k| PathBuf::from(std::env::var(k).unwrap_or_else(|_| panic!("set {k}")));
    let diarizer = Diarizer::new(env("FOLIO_MODELS_DIR"), 4).unwrap();
    let pack = env("FOLIO_BENCH_PACK").join("audio/ami-sdm-long");
    for meeting in ["ES2004a", "IS1009a"] {
        let who_spoke = std::fs::read_to_string(pack.join(format!("{meeting}.speakers.tsv")))
            .expect("build the bench pack's ami-sdm-long-speakers set");
        let people: Vec<(f64, f64, &str)> = who_spoke
            .lines()
            .map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                (f[0].parse().unwrap(), f[1].parse().unwrap(), f[2])
            })
            .collect();
        let (samples, rate) = load_wav_16k_mono(pack.join(format!("{meeting}.wav"))).unwrap();
        let spans = diarizer.diarize(&samples, rate, None).unwrap();

        // Seconds of each person's speech under each label.
        let mut heard: BTreeMap<(&str, &str), f64> = BTreeMap::new();
        for &(start, end, person) in &people {
            for s in &spans {
                let both = s.end.min(end) - s.start.max(start);
                if both > 0.0 {
                    *heard.entry((person, s.speaker.as_str())).or_default() += both;
                }
            }
        }
        let names: BTreeSet<&str> = people.iter().map(|p| p.2).collect();
        let labels: BTreeSet<&str> = spans.iter().map(|s| s.speaker.as_str()).collect();
        assert_eq!(names.len(), 4, "{meeting} has four people");
        let under = |person: &str, label: &str| heard.get(&(person, label)).copied().unwrap_or(0.0);
        // A person's own label: more than half of the speech heard under it is theirs.
        let without_a_label: Vec<&str> = names
            .iter()
            .copied()
            .filter(|&p| {
                !labels.iter().any(|&l| under(p, l) > names.iter().map(|&q| under(q, l)).sum::<f64>() / 2.0)
            })
            .collect();
        assert!(
            labels.len() <= 8 && without_a_label.is_empty(),
            "{meeting}: {} labels for 4 people; people without a label of their own: {without_a_label:?}",
            labels.len()
        );
    }
}
