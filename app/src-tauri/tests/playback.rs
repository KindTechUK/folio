//! A separate test program, so on Windows it can carry the Common Controls v6
//! manifest that a Tauri app needs (see build.rs).

use std::path::{Path, PathBuf};

use kindtech_transcribe_app_lib::testing::{
    allow_playback_in, approve_recording_in, list_sessions_in, load_session_in, save_session_in,
};
use tauri::Manager;

/// A fresh folder under the system temp dir, unique to this test run.
fn unique_tmp(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("folio-{tag}-{}-{nanos}", std::process::id()))
}

#[test]
fn an_imported_recording_outside_the_library_can_be_played() {
    let root = unique_tmp("playback");
    let library = root.join("library");
    let downloads = root.join("Downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::write(downloads.join("test-speech.mp3"), b"audio").unwrap();
    std::fs::write(downloads.join("not-chosen.mp3"), b"audio").unwrap();
    let chosen = approve_recording_in(&library, &downloads.join("test-speech.mp3")).unwrap();

    let app = tauri::test::mock_app();
    let scope = app.asset_protocol_scope();
    allow_playback_in(&scope, &library).unwrap();

    assert!(scope.is_allowed(&chosen), "the chosen recording can't be played");
    assert!(
        !scope.is_allowed(downloads.join("not-chosen.mp3")),
        "a file that wasn't chosen can be played"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// A transcript saved before Folio approved recordings, whose recording is in
/// a folder the asset protocol has always served (`$AUDIO/*` in
/// tauri.conf.json): it played then, so it still plays.
#[test]
fn a_recording_the_asset_protocol_already_serves_is_playable() {
    let root = unique_tmp("served");
    let library = root.join("library");
    let music = root.join("Music");
    std::fs::create_dir_all(&music).unwrap();
    let audio = music.join("interview.mp3");
    std::fs::write(&audio, b"ID3").unwrap();
    let session = serde_json::json!({
        "id": "older", "updatedAt": "2026-06-01T10:00:00Z",
        "audioPath": audio.to_string_lossy(), "audioFilename": "interview.mp3"
    });
    save_session_in(&library, &session).unwrap();
    let app = tauri::test::mock_app();
    let scope = app.asset_protocol_scope();
    scope.allow_directory(&music, false).unwrap();
    let served = |path: &Path| scope.is_allowed(path);

    assert!(list_sessions_in(&library, &served).unwrap()[0].audio_available);
    assert!(load_session_in(&library, "older", &served).unwrap().audio_available);
    let _ = std::fs::remove_dir_all(&root);
}
