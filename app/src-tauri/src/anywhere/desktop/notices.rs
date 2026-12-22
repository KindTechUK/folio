//! Notifications, for what happens while someone is in another app. If they're
//! refused or turned off, Folio carries on as normal.

use tauri::{AppHandle, Manager};

use super::{settings, shortcut, Desktop};
use crate::anywhere::{status, Notice, StartedWith};

struct Words {
    title: &'static str,
    body: String,
    /// A button that opens Folio's window. Windows only: Mac notifications
    /// open Folio when they're selected.
    #[cfg_attr(not(windows), allow(dead_code))]
    button: Option<&'static str>,
}

const MAC: bool = cfg!(target_os = "macos");

fn words(app: &AppHandle, notice: &Notice) -> Words {
    let shortcut = shortcut_words(app);
    match notice {
        Notice::Started(with) => {
            // Only ways to stop that work now are mentioned.
            let stop = match (with, shortcut) {
                (StartedWith::Icon, Some(keys)) if !MAC => {
                    format!(" Stop from this icon, or press {keys}.")
                }
                (StartedWith::Icon, None) if !MAC => " Stop from this icon.".into(),
                // The taskbar button and the tray icon both offer Stop now.
                (StartedWith::QuickAction, Some(keys)) if !MAC => {
                    format!(" Stop from the Folio icon, or press {keys}.")
                }
                (StartedWith::QuickAction, None) if !MAC => " Stop from the Folio icon.".into(),
                (_, Some(keys)) => format!(" Press {keys} again to stop."),
                (_, None) => String::new(),
            };
            Words {
                title: "Recording started",
                body: format!("Tell everyone present that you are recording.{stop}"),
                button: (*with != StartedWith::Shortcut).then_some("Open Folio"),
            }
        }
        Notice::StillRecording => {
            let stop = if !MAC {
                " Select the Folio icon in the taskbar corner to stop."
            } else if settings(app).show_in_menu_bar {
                " Stop it from the menu bar."
            } else {
                ""
            };
            Words {
                title: "Folio is still recording",
                body: format!("Its window is closed, but the recording carries on.{stop}"),
                button: Some("Open Folio"),
            }
        }
        Notice::Saved { .. } => {
            let status = status(app);
            let minutes = ((status.elapsed_s as f64 / 60.0).round() as u64).max(1);
            Words {
                title: "Transcript saved",
                body: format!("{} ({minutes} min) is in Transcripts.", status.name()),
                button: Some("Open transcript"),
            }
        }
    }
}

/// The shortcut in force, as people on this system write it.
fn shortcut_words(app: &AppHandle) -> Option<String> {
    app.state::<Desktop>().shortcut.lock().unwrap().active.as_deref().map(shortcut::words)
}

pub fn notify(app: &AppHandle, notice: Notice) {
    let words = words(app, &notice);
    let transcript = match notice {
        Notice::Saved { session } => Some(session),
        _ => None,
    };
    if let Err(e) = post(app, words, transcript) {
        eprintln!("no notification: {e}");
    }
}

#[cfg(target_os = "macos")]
fn post(app: &AppHandle, words: Words, _transcript: Option<String>) -> Result<(), String> {
    use tauri_plugin_notification::NotificationExt;
    app.notification()
        .builder()
        .title(words.title)
        .body(words.body)
        .show()
        .map_err(|e| e.to_string())
}

/// `transcript`: the saved transcript it's about, which selecting it opens.
#[cfg(windows)]
fn post(app: &AppHandle, words: Words, transcript: Option<String>) -> Result<(), String> {
    use tauri::Emitter;
    use tauri_winrt_notification::Toast;
    // Windows shows notifications only from an app in the Start menu, which a
    // development build isn't: that borrows PowerShell's name.
    let id = if tauri::is_dev() { Toast::POWERSHELL_APP_ID } else { &app.config().identifier };
    // Silent: the microphone may be on.
    let mut toast = Toast::new(id).title(words.title).text1(&words.body).sound(None);
    if let Some(button) = words.button {
        toast = toast.add_button(button, "open").add_button("Dismiss", "dismiss");
    }
    let app = app.clone();
    toast
        .on_activated(move |chosen| {
            if chosen.as_deref() != Some("dismiss") {
                crate::anywhere::open_main(&app);
                // Folio may show another one by now.
                if let Some(session) = &transcript {
                    let _ = app.emit_to("main", "open-transcript", session);
                }
            }
            Ok(())
        })
        .show()
        .map_err(|e| e.to_string())
}
