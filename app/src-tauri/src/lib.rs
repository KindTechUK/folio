//! Tauri v2 application shell (hardened, zero-egress).
//!
//! Networking is absent BY CONSTRUCTION: the only plugins registered are
//! `dialog` and `fs`, and, to record without opening Folio on Windows and macOS
//! (src/anywhere/), `global-shortcut`, `autostart`, `notification` (macOS) and
//! `single-instance` (Windows). There is no http/updater/aptabase plugin, and no
//! HTTP client is in the dependency graph (enforced by
//! scripts/check-no-network.sh, for every system Folio runs on).

mod anywhere;
mod cleanup;
mod commands;
mod device;
mod json_file;
mod keep_awake;
mod microphone;
mod library;
mod models;
mod preferences;
mod quit;
mod ready_model;
mod record_log;
mod recorder;
mod search;
mod settings;
mod system;
mod vocab;

#[cfg(test)]
#[path = "../build_support.rs"]
mod build_support;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    use tauri::Manager;
    let context = tauri::generate_context!();
    anywhere::plugins(tauri::Builder::default(), &context.config().identifier)
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .manage(recorder::RecorderState::default())
        .manage(anywhere::Anywhere::default())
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
            // Last: this shows Folio's window.
            anywhere::start(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() != "main" {
                return;
            }
            let app = window.app_handle();
            match event {
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    let stays = match anywhere::main_closing(app) {
                        anywhere::CloseAction::Hide => true,
                        anywhere::CloseAction::Ask => quit::ask_first(app),
                        anywhere::CloseAction::Quit => false,
                    };
                    if stays {
                        api.prevent_close();
                    }
                }
                tauri::WindowEvent::Focused(focused) => anywhere::main_focused(app, *focused),
                _ => {}
            }
        })
        .invoke_handler(anywhere::main_window_only(tauri::generate_handler![
            settings::get_settings,
            settings::set_settings,
            vocab::get_vocabulary,
            vocab::add_vocabulary_fix,
            vocab::remove_vocabulary_fix,
            vocab::import_vocabulary,
            vocab::export_vocabulary,
            settings::choose_shortcut,
            commands::transcribe,
            commands::debug_asr_model_override,
            models::list_model_packs,
            models::import_model_pack,
            library::save_session,
            library::list_sessions,
            search::search_sessions,
            library::load_session,
            library::delete_session,
            library::relink_recording,
            library::show_recording_in_folder,
            system::volume_encryption_status,
            system::pick_recordings,
            system::recording_duration,
            device::device_profile,
            microphone::list_microphones,
            microphone::set_microphone,
            cleanup::get_recording_cleanup,
            cleanup::count_old_recordings,
            cleanup::set_recording_cleanup,
            cleanup::sweep_old_recordings,
            system::delete_transcript,
            recorder::prepare_speech_model,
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
        ]))
        .build(context)
        .expect("error while running tauri application")
        .run(|app, event| match event {
            tauri::RunEvent::ExitRequested { code: None, api, .. } if quit::ask_first(app) => {
                api.prevent_exit();
            }
            // Selecting Folio in the Dock brings back a window that was closed.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => anywhere::open_main(app),
            tauri::RunEvent::Exit => {
                // However Folio ends, a recording still running is kept whole.
                recorder::finish_on_exit(app);
                anywhere::exiting();
            }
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
