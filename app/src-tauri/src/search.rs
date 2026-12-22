//! Searching the words said in saved transcripts, and the person's notes, for
//! the Transcripts list. Done here rather than in the page, so listing never
//! sends transcripts' text, which can be over a megabyte each.
//!
//! A transcript's matches are counted as the editor's Find counts them
//! (`countMatches` in `core/src/editor.ts`, with Match case and Whole
//! word off): each sentence's words joined by spaces, any case, matches not
//! overlapping. So the count beside a result is the count Find shows when it
//! opens.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::library::{library_dir, stored, string_or_empty};

/// Characters of context kept on each side of the first match.
const CONTEXT: usize = 48;

/// A saved transcript the query was found in.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub id: String,
    /// Matches in the words said and in the notes together.
    pub count: usize,
    /// Of `count`, the matches in the notes.
    pub notes_count: usize,
    pub first: Snippet,
}

/// The first match with some words either side, cut at a space and marked
/// with "…" where cut.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snippet {
    /// When the word the match starts in was said, in seconds; `None` when
    /// the match is in the notes.
    pub at: Option<f64>,
    pub before: String,
    pub hit: String,
    pub after: String,
}

/// The parts of a saved session a search reads.
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Searchable {
    #[serde(deserialize_with = "string_or_empty")]
    id: String,
    editor_state: Sentences,
    #[serde(deserialize_with = "string_or_empty")]
    notes: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Sentences {
    sentences: Vec<Sentence>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Sentence {
    words: Vec<SpokenWord>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SpokenWord {
    text: String,
    start: f64,
}

/// The saved transcripts in `dir` whose words or notes hold `query`, in no
/// particular order. A blank query finds nothing. Stops early, with only some
/// of them, once `wanted` says no.
pub fn search_sessions_in(dir: &Path, query: &str, wanted: impl Fn() -> bool) -> Vec<SearchHit> {
    let query = query.trim();
    if query.is_empty() {
        return Vec::new();
    }
    let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    stored(dir)
        .take_while(|_| wanted())
        .filter_map(|session: Searchable| search(&session, &needle))
        .collect()
}

fn search(session: &Searchable, needle: &[char]) -> Option<SearchHit> {
    if session.id.is_empty() {
        return None;
    }
    let mut count = 0;
    let mut first = None;
    for sentence in &session.editor_state.sentences {
        let mut joined = String::new();
        let mut word_starts = Vec::new();
        for (i, word) in sentence.words.iter().enumerate() {
            if i > 0 {
                joined.push(' ');
            }
            word_starts.push((joined.len(), word.start));
            joined.push_str(&word.text);
        }
        let found = matches(&joined, needle);
        if let (None, Some(&(start, end))) = (&first, found.first()) {
            let at = word_starts.iter().rev().find(|(offset, _)| *offset <= start).map(|(_, t)| *t);
            first = Some(snippet(&joined, start, end, at));
        }
        count += found.len();
    }
    let in_notes = matches(&session.notes, needle);
    if let (None, Some(&(start, end))) = (&first, in_notes.first()) {
        first = Some(snippet(&session.notes, start, end, None));
    }
    Some(SearchHit {
        id: session.id.clone(),
        count: count + in_notes.len(),
        notes_count: in_notes.len(),
        first: first?,
    })
}

/// The byte ranges in `text` that match `needle` (lowercase), in any case,
/// left to right and not overlapping.
fn matches(text: &str, needle: &[char]) -> Vec<(usize, usize)> {
    // Each lowercase char with the byte range of the char it came from: a
    // few chars lowercase to two.
    let lower: Vec<(char, usize, usize)> = text
        .char_indices()
        .flat_map(|(at, c)| c.to_lowercase().map(move |l| (l, at, at + c.len_utf8())))
        .collect();
    let mut found = Vec::new();
    let mut i = 0;
    while !needle.is_empty() && i + needle.len() <= lower.len() {
        if lower[i..i + needle.len()].iter().map(|(c, _, _)| *c).eq(needle.iter().copied()) {
            found.push((lower[i].1, lower[i + needle.len() - 1].2));
            i += needle.len();
        } else {
            i += 1;
        }
    }
    found
}

/// The match at `start..end` in `text` with up to [`CONTEXT`] characters
/// either side, cut back to a space so no word is split.
fn snippet(text: &str, start: usize, end: usize, at: Option<f64>) -> Snippet {
    let before = &text[..start];
    let after = &text[end..];
    // A cut inside a word moves to the space before or after it.
    let mut before_cut = before.char_indices().rev().nth(CONTEXT - 1).map_or(0, |(i, _)| i);
    if before_cut > 0 && !before[..before_cut].ends_with(' ') {
        before_cut = before[before_cut..].find(' ').map_or(before.len(), |space| before_cut + space + 1);
    }
    let mut after_cut = after.char_indices().nth(CONTEXT).map_or(after.len(), |(i, _)| i);
    if after_cut < after.len() && !after[after_cut..].starts_with(' ') {
        after_cut = after[..after_cut].rfind(' ').unwrap_or(0);
    }
    let ellipsis = |cut: bool| if cut { "…" } else { "" };
    Snippet {
        at,
        before: format!("{}{}", ellipsis(before_cut > 0), &before[before_cut..]),
        hit: text[start..end].to_string(),
        after: format!("{}{}", after[..after_cut].trim_end(), ellipsis(after_cut < after.len())),
    }
}

/// Search the saved transcripts' words and notes for `query`. Reading every
/// transcript touches the disk, so it runs off the main thread, and a search
/// gives up when a newer one starts: the page has no more use for it.
#[tauri::command]
pub async fn search_sessions(app: tauri::AppHandle, query: String) -> Result<Vec<SearchHit>, String> {
    static LATEST: AtomicU64 = AtomicU64::new(0);
    let search = LATEST.fetch_add(1, Ordering::Relaxed) + 1;
    let wanted = move || LATEST.load(Ordering::Relaxed) == search;
    let dir = library_dir(&app)?;
    let hits = tauri::async_runtime::spawn_blocking(move || search_sessions_in(&dir, &query, wanted))
        .await
        .map_err(|error| format!("search task failed: {error}"))?;
    // Never passed off as a whole answer when it may have stopped part way.
    if wanted() { Ok(hits) } else { Err("a newer search replaced this one".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::tests::unique_tmp;
    use serde_json::json;
    use std::fs;

    /// A saved session with one sentence per `(start, words)`, each word a
    /// second after the one before.
    fn save(dir: &Path, id: &str, sentences: &[(f64, &str)], notes: &str) {
        let sentences: Vec<_> = sentences
            .iter()
            .map(|(start, text)| {
                let words: Vec<_> = text
                    .split(' ')
                    .enumerate()
                    .map(|(i, w)| json!({ "text": w, "start": start + i as f64, "end": start + i as f64 + 0.5, "speaker": "SPEAKER_00" }))
                    .collect();
                json!({ "id": format!("sent-{start}"), "words": words })
            })
            .collect();
        let session = json!({ "id": id, "editorState": { "sentences": sentences, "renameMap": {} }, "notes": notes });
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(format!("{id}.json")), serde_json::to_vec(&session).unwrap()).unwrap();
    }

    fn hits(dir: &Path, query: &str) -> Vec<SearchHit> {
        let mut hits = search_sessions_in(dir, query, || true);
        hits.sort_by(|a, b| a.id.cmp(&b.id));
        hits
    }

    #[test]
    fn counts_matches_as_find_does_and_points_at_the_first() {
        let dir = unique_tmp("count");
        save(
            &dir,
            "intake",
            &[
                (0.0, "Thanks for coming in."),
                (7.0, "I paid a Deposit of twelve hundred pounds."),
                (19.0, "Which scheme was the deposit in? The deposit, I mean."),
            ],
            "",
        );

        assert_eq!(
            hits(&dir, " deposit "),
            [SearchHit {
                id: "intake".into(),
                count: 3,
                notes_count: 0,
                first: Snippet {
                    at: Some(10.0),
                    before: "I paid a ".into(),
                    hit: "Deposit".into(),
                    after: " of twelve hundred pounds.".into(),
                },
            }]
        );
    }

    #[test]
    fn a_match_only_in_the_notes_has_no_time() {
        let dir = unique_tmp("notes");
        save(&dir, "call", &[(0.0, "Nothing about it here.")], "Check DPS and TDS. Ask about dps again.");

        assert_eq!(
            hits(&dir, "DPS"),
            [SearchHit {
                id: "call".into(),
                count: 2,
                notes_count: 2,
                first: Snippet { at: None, before: "Check ".into(), hit: "DPS".into(), after: " and TDS. Ask about dps again.".into() },
            }]
        );
    }

    #[test]
    fn long_text_is_cut_at_a_space_either_side() {
        let dir = unique_tmp("cut");
        save(
            &dir,
            "long",
            &[(0.0, "one two three four five six seven eight nine ten eleven twelve thirteen Harding fourteen fifteen sixteen seventeen eighteen nineteen twenty twentyone")],
            "",
        );

        let first = &hits(&dir, "harding")[0].first;
        assert_eq!(first.before, "…six seven eight nine ten eleven twelve thirteen ");
        assert_eq!(first.hit, "Harding");
        assert_eq!(first.after, " fourteen fifteen sixteen seventeen eighteen…");
    }

    #[test]
    fn transcripts_without_the_words_are_left_out() {
        let dir = unique_tmp("none");
        save(&dir, "a", &[(0.0, "The van reversed into the gate.")], "Photos by Friday.");
        save(&dir, "b", &[(0.0, "Billing on the Harding matter.")], "");

        assert_eq!(hits(&dir, "mortgage"), []);
        assert_eq!(hits(&dir, "   "), []);
        assert_eq!(hits(&dir, "harding").iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), ["b"]);
    }
}
