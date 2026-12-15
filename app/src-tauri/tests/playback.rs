//! A separate test program, so on Windows it can carry the Common Controls v6
//! manifest that a Tauri app needs (see build.rs).

use std::path::{Path, PathBuf};

use kindtech_transcribe_app_lib::testing::{
    allow_playback_in, approve_recording_in, list_sessions_in, load_session_in, open_session_in,
    save_session_in,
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

/// An approved recording replaced by a symlink since it was chosen: the file
/// the symlink leads to was never chosen, so it isn't served.
#[cfg(unix)]
#[test]
fn an_approved_recording_replaced_by_a_symlink_is_not_played() {
    let root = unique_tmp("swapped");
    let library = root.join("library");
    let downloads = root.join("Downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::write(downloads.join("test-speech.mp3"), b"audio").unwrap();
    std::fs::write(root.join("secret.txt"), b"not audio").unwrap();
    let chosen = approve_recording_in(&library, &downloads.join("test-speech.mp3")).unwrap();
    std::fs::remove_file(&chosen).unwrap();
    std::os::unix::fs::symlink(root.join("secret.txt"), &chosen).unwrap();

    let app = tauri::test::mock_app();
    let scope = app.asset_protocol_scope();
    allow_playback_in(&scope, &library).unwrap();

    let secret = root.join("secret.txt").canonicalize().unwrap();
    assert!(!scope.is_allowed(&secret), "a file that wasn't chosen can be played");
    let _ = std::fs::remove_dir_all(&root);
}

/// A recording on a drive that wasn't plugged in when Folio started: opening
/// its transcript once the drive is back lets the player load it.
#[test]
fn a_recording_on_a_drive_plugged_in_after_launch_can_be_played() {
    let root = unique_tmp("plugged-in");
    let library = root.join("library");
    let drive = root.join("USB");
    std::fs::create_dir_all(&drive).unwrap();
    std::fs::write(drive.join("interview.mp3"), b"ID3").unwrap();
    let chosen = approve_recording_in(&library, &drive.join("interview.mp3")).unwrap();
    let session = serde_json::json!({
        "id": "usb", "updatedAt": "2026-12-01T10:00:00Z",
        "audioPath": chosen.to_string_lossy(), "audioFilename": "interview.mp3"
    });
    save_session_in(&library, &session).unwrap();
    let app = tauri::test::mock_app();
    let scope = app.asset_protocol_scope();
    std::fs::rename(&drive, root.join("unplugged")).unwrap();
    allow_playback_in(&scope, &library).unwrap();
    std::fs::rename(root.join("unplugged"), &drive).unwrap();

    let opened = open_session_in(&scope, &library, "usb").unwrap();

    assert!(opened.audio_available);
    assert!(scope.is_allowed(&chosen), "the recording can't be played");
    let _ = std::fs::remove_dir_all(&root);
}
