//! The vocabulary applied to every finished transcript (see `engine::vocab`
//! for the format and how it matches). It comes from two files in Folio's
//! data folder:
//!
//! - `my-vocabulary.json`: the person's own fixes, added on the Vocabulary
//!   page or from Find & replace, each with where it came from and when.
//! - `vocabulary.txt`: the organisation's, which IT can push with the
//!   installer. Folio never writes it.
//!
//! The parser can't keep a fix's origin or date, so the person's fixes are kept
//! as JSON and written out as `heard => written` lines when loading.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

const MINE: &str = "my-vocabulary.json";
const ORGANISATION: &str = "vocabulary.txt";

/// One of the person's own fixes: when Folio hears `heard`, it writes
/// `written`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fix {
    pub heard: String,
    pub written: String,
    /// Where it was added, as people read it.
    pub source: String,
    /// When it was added (RFC 3339).
    pub added_at: String,
}

/// One of the organisation's fixes.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganisationFix {
    pub heard: String,
    pub written: String,
}

/// What the Vocabulary page shows.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VocabularyView {
    mine: Vec<Fix>,
    organisation: Vec<OrganisationFix>,
    /// Lines in `vocabulary.txt` that name a word without saying how to write
    /// it. Folio's speech model can't use them.
    organisation_terms: usize,
}

/// What an import added and left out.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    pub added: usize,
    /// Fixes for words the person already has a fix for.
    pub duplicates: usize,
    /// Lines naming a word without saying how to write it.
    pub terms: usize,
    /// Lines Folio couldn't read.
    pub unusable: usize,
}

/// Held while `my-vocabulary.json` is read, changed and written.
fn lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The heard words as the engine compares them: lowercase, single spaces.
fn key(heard: &str) -> String {
    heard.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>().join(" ")
}

/// The person's own fixes, oldest first; missing is none. A file that can't be
/// read is an error, so nothing writes over the fixes in it.
fn read_mine_in(data: &Path) -> Result<Vec<Fix>, String> {
    let path = data.join(MINE);
    let fail = |e: String| {
        format!(
            "Folio can’t read your vocabulary file, so it won’t change it, and new transcripts don’t get your fixes. Restore the file from a backup, or move it away to start again: {} ({e})",
            path.display()
        )
    };
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| fail(e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(fail(e.to_string())),
    }
}

/// [`read_mine_in`] for transcribing: a file that can't be read is logged and
/// treated as empty, never failing a transcript.
fn mine_in(data: &Path) -> Vec<Fix> {
    read_mine_in(data).unwrap_or_else(|e| {
        eprintln!("vocabulary: {e}");
        Vec::new()
    })
}

fn save_mine_in(data: &Path, mine: &[Fix]) -> Result<(), String> {
    let save = || -> std::io::Result<()> {
        std::fs::create_dir_all(data)?;
        let tmp = data.join(format!("{MINE}.tmp"));
        std::fs::write(&tmp, serde_json::to_vec_pretty(mine)?)?;
        std::fs::rename(&tmp, data.join(MINE))
    };
    save().map_err(|e| format!("cannot save your vocabulary: {e}"))
}

/// One fix as a line of a vocabulary file.
fn line(heard: &str, written: &str) -> String {
    format!("{heard} => {written}\n")
}

/// The person's fix for the same heard words, if they have one.
fn same<'a>(mine: &'a [Fix], heard: &str) -> Option<&'a Fix> {
    mine.iter().find(|fix| key(&fix.heard) == key(heard))
}

/// The organisation's file, parsed. Fail-soft: missing is empty, and an
/// unreadable file is logged and treated as empty, never failing a transcript.
fn organisation_in(data: &Path) -> engine::Vocabulary {
    let path = data.join(ORGANISATION);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return engine::Vocabulary::default(),
        Err(e) => {
            eprintln!("vocabulary: can't read {}: {e}", path.display());
            return engine::Vocabulary::default();
        }
    };
    let (vocab, skipped) = engine::Vocabulary::parse(&text);
    for s in skipped {
        eprintln!("vocabulary: skipped line {} of {ORGANISATION}: {}", s.line, s.text);
    }
    vocab
}

/// Both lists as one vocabulary. The person's fixes come first, since each
/// rule sees what earlier ones wrote, and an organisation fix for the same
/// heard words is left out, so a fix of their own always wins.
pub(crate) fn load_in(data: &Path) -> engine::Vocabulary {
    let mine = mine_in(data);
    let theirs = organisation_in(data);
    let mut text = String::new();
    for fix in &mine {
        text.push_str(&line(&fix.heard, &fix.written));
    }
    for (heard, written) in theirs.replacements() {
        if same(&mine, heard).is_none() {
            text.push_str(&line(heard, written));
        }
    }
    for term in theirs.terms() {
        text.push_str(term);
        text.push('\n');
    }
    engine::Vocabulary::parse(&text).0
}

/// Apply the vocabulary to a finished transcript.
pub(crate) fn apply(app: &AppHandle, transcript: &mut engine::Transcript) {
    if let Ok(dir) = crate::library::data_dir(app) {
        load_in(&dir).apply(transcript);
    }
}

/// Check a fix before adding it: both sides filled in, and a line the engine
/// reads as exactly this fix.
fn checked(heard: &str, written: &str) -> Result<(String, String), String> {
    let (heard, written) = (heard.trim(), written.trim());
    if heard.is_empty() || written.is_empty() {
        return Err("Fill in both: how Folio hears it, and how to write it.".into());
    }
    // The parser reads "=>" in `written`, or a lone carriage return, as part
    // of the fix, so they're refused here; anything else it can't read back
    // as exactly this fix is caught by the round trip.
    let one_line = |s: &str| !s.contains("=>") && !s.contains(['\n', '\r']);
    let (vocab, _) = engine::Vocabulary::parse(&line(heard, written));
    let read: Vec<_> = vocab.replacements().collect();
    if !one_line(heard) || !one_line(written) || read != [(heard, written)] {
        return Err(format!("Folio can’t use “{heard} → {written}” as a fix. Use words, without “=>”."));
    }
    Ok((key(heard), written.to_string()))
}

/// Add one of the person's own fixes. Refuses one for heard words they
/// already have a fix for, naming it.
pub(crate) fn add_fix_in(
    data: &Path,
    heard: &str,
    written: &str,
    source: &str,
    now: &str,
) -> Result<Fix, String> {
    let (heard, written) = checked(heard, written)?;
    let _held = lock();
    let mut mine = read_mine_in(data)?;
    if let Some(fix) = same(&mine, &heard) {
        return Err(format!(
            "Folio already writes “{}” when it hears “{}”. Remove that fix first to change it.",
            fix.written, fix.heard
        ));
    }
    let fix = Fix { heard, written, source: source.to_string(), added_at: now.to_string() };
    mine.push(fix.clone());
    save_mine_in(data, &mine)?;
    Ok(fix)
}

pub(crate) fn remove_fix_in(data: &Path, heard: &str) -> Result<(), String> {
    let _held = lock();
    let mut mine = read_mine_in(data)?;
    mine.retain(|fix| key(&fix.heard) != key(heard));
    save_mine_in(data, &mine)
}

/// Add the fixes in a vocabulary file (`heard => written` lines, as IT or
/// another tool writes them). Terms, lines that can't be read, and fixes for
/// heard words already there are counted and left out.
pub(crate) fn import_from(data: &Path, file: &Path, source: &str, now: &str) -> Result<Imported, String> {
    let text = std::fs::read_to_string(file)
        .map_err(|e| format!("Couldn't read {}: {e}", file.display()))?;
    let (vocab, skipped) = engine::Vocabulary::parse(&text);
    let mut report =
        Imported { added: 0, duplicates: 0, terms: vocab.terms().len(), unusable: skipped.len() };
    let _held = lock();
    let mut mine = read_mine_in(data)?;
    for (heard, written) in vocab.replacements() {
        match checked(heard, written) {
            Err(_) => report.unusable += 1,
            Ok((heard, _)) if same(&mine, &heard).is_some() => report.duplicates += 1,
            Ok((heard, written)) => {
                mine.push(Fix { heard, written, source: source.to_string(), added_at: now.to_string() });
                report.added += 1;
            }
        }
    }
    if report.added > 0 {
        save_mine_in(data, &mine)?;
    }
    Ok(report)
}

/// Write the person's own fixes as a vocabulary file IT can install.
pub(crate) fn export_to(data: &Path, file: &Path) -> Result<usize, String> {
    let mine = read_mine_in(data)?;
    let mut text = String::from(
        "# Folio vocabulary: fixes applied to every new transcript.\n# Each line: how Folio hears it => how to write it.\n",
    );
    for fix in &mine {
        text.push_str(&line(&fix.heard, &fix.written));
    }
    std::fs::write(file, text).map_err(|e| format!("Couldn't save {}: {e}", file.display()))?;
    Ok(mine.len())
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[tauri::command]
pub async fn get_vocabulary(app: AppHandle) -> Result<VocabularyView, String> {
    let data = crate::library::data_dir(&app)?;
    let theirs = organisation_in(&data);
    Ok(VocabularyView {
        mine: read_mine_in(&data)?,
        organisation: theirs
            .replacements()
            .map(|(heard, written)| OrganisationFix { heard: heard.into(), written: written.into() })
            .collect(),
        organisation_terms: theirs.terms().len(),
    })
}

/// `source`: where it was added, such as “Added here” or the transcript's name.
#[tauri::command]
pub async fn add_vocabulary_fix(
    app: AppHandle,
    heard: String,
    written: String,
    source: String,
) -> Result<Fix, String> {
    add_fix_in(&crate::library::data_dir(&app)?, &heard, &written, &source, &now())
}

#[tauri::command]
pub async fn remove_vocabulary_fix(app: AppHandle, heard: String) -> Result<(), String> {
    remove_fix_in(&crate::library::data_dir(&app)?, &heard)
}

/// Choose a vocabulary file in a native panel and add its fixes. `None` when
/// the person cancelled.
#[tauri::command]
pub async fn import_vocabulary(app: AppHandle) -> Result<Option<Imported>, String> {
    let data = crate::library::data_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some(chosen) = app.dialog().file().add_filter("Vocabulary", &["txt"]).blocking_pick_file()
        else {
            return Ok(None);
        };
        let file = chosen.into_path().map_err(|e| format!("That file isn't on this computer: {e}"))?;
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        import_from(&data, &file, &format!("Imported from {name}"), &now()).map(Some)
    })
    .await
    .map_err(|e| format!("import task failed: {e}"))?
}

/// Choose where to save the person's fixes in a native panel. Returns how many
/// were written, or `None` when the person cancelled.
#[tauri::command]
pub async fn export_vocabulary(app: AppHandle) -> Result<Option<usize>, String> {
    let data = crate::library::data_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some(chosen) = app
            .dialog()
            .file()
            .add_filter("Vocabulary", &["txt"])
            .set_file_name("vocabulary.txt")
            .blocking_save_file()
        else {
            return Ok(None);
        };
        let file = chosen.into_path().map_err(|e| format!("That place isn't on this computer: {e}"))?;
        export_to(&data, &file).map(Some)
    })
    .await
    .map_err(|e| format!("export task failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = crate::models::tests::unique_tmp(&format!("vocab-{name}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn said(text: &str) -> engine::Transcript {
        let words = text
            .split(' ')
            .enumerate()
            .map(|(i, w)| engine::Word {
                word: w.into(),
                start: i as f64,
                end: i as f64 + 0.5,
                speaker: None,
                original: None,
            })
            .collect::<Vec<_>>();
        engine::Transcript {
            segments: vec![engine::Segment {
                start: 0.0,
                end: words.len() as f64,
                text: text.into(),
                speaker: None,
                words,
            }],
        }
    }

    fn words(t: &engine::Transcript) -> String {
        t.segments[0].words.iter().map(|w| w.word.as_str()).collect::<Vec<_>>().join(" ")
    }

    const NOW: &str = "2026-12-18T10:00:00Z";

    #[test]
    fn a_second_fix_for_the_same_words_or_an_empty_one_is_refused() {
        let dir = folder("refuse");
        add_fix_in(&dir, "ocafor", "Okafor", "Added here", NOW).unwrap();

        let again = add_fix_in(&dir, "OCAFOR", "O'Kafor", "Added here", NOW).unwrap_err();
        assert_eq!(
            again,
            "Folio already writes “Okafor” when it hears “ocafor”. Remove that fix first to change it."
        );
        assert!(add_fix_in(&dir, "  ", "Okafor", "Added here", NOW).is_err());
        assert!(add_fix_in(&dir, "ocafor", "", "Added here", NOW).is_err());

        let mine = mine_in(&dir);
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].written, "Okafor");
    }

    #[test]
    fn a_vocabulary_file_folio_cannot_read_is_never_overwritten() {
        let dir = folder("unreadable");
        let damaged = "[{\"heard\": \"ocafor\", \"written\": \"Okafor\"";
        std::fs::write(dir.join("my-vocabulary.json"), damaged).unwrap();

        let refused = add_fix_in(&dir, "kind tech", "KindTech", "Added here", NOW).unwrap_err();
        assert!(remove_fix_in(&dir, "ocafor").is_err());

        // It says what happened, what to do, and where the file is.
        assert!(refused.starts_with(&format!(
            "Folio can’t read your vocabulary file, so it won’t change it, and new transcripts don’t get your fixes. Restore the file from a backup, or move it away to start again: {} (",
            dir.join("my-vocabulary.json").display()
        )));

        assert_eq!(std::fs::read_to_string(dir.join("my-vocabulary.json")).unwrap(), damaged);
    }

    #[test]
    fn a_fix_of_your_own_wins_over_the_organisations() {
        let dir = folder("wins");
        std::fs::write(dir.join("vocabulary.txt"), "kind tech => Kindtech\n").unwrap();
        add_fix_in(&dir, "kind tech", "KindTech", "Added here", NOW).unwrap();

        let mut transcript = said("welcome to kind tech today");
        load_in(&dir).apply(&mut transcript);

        assert_eq!(words(&transcript), "welcome to KindTech today");
    }

    #[test]
    fn exported_fixes_import_as_the_same_pairs_and_terms_are_skipped() {
        let from = folder("export");
        add_fix_in(&from, "ocafor", "Okafor", "Added here", NOW).unwrap();
        add_fix_in(&from, "kind tech", "KindTech", "Added here", NOW).unwrap();
        let file = from.join("shared.txt");
        assert_eq!(export_to(&from, &file).unwrap(), 2);
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str("Kubernetes\n");
        std::fs::write(&file, text).unwrap();

        let to = folder("import");
        let report = import_from(&to, &file, "Imported from shared.txt", NOW).unwrap();

        assert_eq!(report, Imported { added: 2, duplicates: 0, terms: 1, unusable: 0 });
        let pairs: Vec<_> =
            mine_in(&to).into_iter().map(|fix| (fix.heard, fix.written)).collect();
        assert_eq!(
            pairs,
            [("ocafor".to_string(), "Okafor".to_string()), ("kind tech".into(), "KindTech".into())]
        );
    }
}
