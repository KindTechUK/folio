//! A separate test program, so on Windows it can carry the Common Controls v6
//! manifest that a Tauri app needs (see build.rs).

use kindtech_transcribe_app_lib::testing::{allow_playback_in, approve_recording_in};
use tauri::Manager;

#[test]
fn an_imported_recording_outside_the_library_can_be_played() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("folio-playback-{}-{nanos}", std::process::id()));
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
