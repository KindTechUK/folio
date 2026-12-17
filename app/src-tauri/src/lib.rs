//! Tauri v2 application shell (hardened, zero-egress).
//!
//! Networking is absent BY CONSTRUCTION: only `dialog` + `fs` plugins are
//! registered, there is no http/updater/aptabase plugin, and no HTTP client is
//! in the dependency graph (enforced by scripts/check-no-network.sh).

mod commands;
mod device;
mod keep_awake;
mod microphone;
mod library;
mod models;
mod quit;
mod record_log;
mod recorder;
mod system;
mod vocab;

#[cfg(test)]
#[path = "../build_support.rs"]
mod build_support;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    use tauri::Manager;
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .manage(recorder::RecorderState::default())
        .setup(|app| {
            // Before anything reads Folio's data: bring over what earlier
            // versions left in AppData\Roaming (Windows only in practice).
            library::move_data_from_roaming(app.handle());
            // Playback is granted at runtime: the recordings folder, and each
            // recording chosen in the file picker (the static config names
            // neither).
            if let Err(e) = recorder::allow_playback(app.handle()) {
                eprintln!("{e}");
            }
            #[cfg(target_os = "macos")]
            quit::ask_before_terminating(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if quit::ask_first(window.app_handle()) {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::transcribe,
            commands::debug_asr_model_override,
            models::list_model_packs,
            models::import_model_pack,
            library::save_session,
            library::list_sessions,
            library::load_session,
            library::delete_session,
            library::relink_recording,
            library::show_recording_in_folder,
            system::volume_encryption_status,
            system::pick_recordings,
            system::recording_duration,
            device::device_profile,
            system::delete_transcript,
            recorder::start_recording,
            recorder::pause_recording,
            recorder::resume_recording,
            recorder::stop_recording,
            recorder::save_recording_notes,
            recorder::forget_recording_notes,
            recorder::discard_recording,
            recorder::list_interrupted_recordings,
            recorder::recover_recording,
            recorder::open_interrupted_recording,
            recorder::delete_interrupted_recording,
            quit::quit_app,
            quit::quit_now
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|app, event| match event {
            tauri::RunEvent::ExitRequested { code: None, api, .. } if quit::ask_first(app) => {
                api.prevent_exit();
            }
            // However Folio ends, a recording still running is kept whole.
            tauri::RunEvent::Exit => recorder::finish_on_exit(app),
            _ => {}
        });
}

/// What `tests/playback.rs` needs. Its tests build a Tauri app (`mock_app`),
/// and on Windows a program that does needs Common Controls v6 in its manifest
/// (see build.rs), which Cargo can give an integration test but not this
/// library's own unit-test program.
#[doc(hidden)]
pub mod testing {
    pub use crate::library::{list_sessions_in, load_session_in, open_session_in, save_session_in};
    pub use crate::recorder::allow_playback_in;
    pub use crate::system::approve_recording_in;
}

#[cfg(test)]
mod security_config_tests {
    use serde_json::Value;

    #[test]
    fn renderer_cannot_read_or_write_backend_app_data() {
        let capability: Value = serde_json::from_str(include_str!("../capabilities/default.json"))
            .expect("default capability is valid JSON");
        let capability_text = capability.to_string();
        assert!(!capability_text.contains("$APPDATA"));
        assert!(!capability_text.contains("$APPLOCALDATA"));
        assert!(!capability_text.contains("fs:scope"));
        assert!(!capability_text.contains("fs:allow-read"));
        for broad_root in ["$AUDIO", "$DOCUMENT", "$DESKTOP", "$DOWNLOAD"] {
            assert!(!capability_text.contains(broad_root));
        }

        let config: Value = serde_json::from_str(include_str!("../tauri.conf.json"))
            .expect("Tauri config is valid JSON");
        let config_text = config.to_string();
        assert!(!config_text.contains("$APPDATA"));
        assert!(!config_text.contains("$APPLOCALDATA"));
    }
}
