//! What Folio's menu in the tray or menu bar says.
#![cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]

use super::Phase;

/// What the menu depends on.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuState {
    pub phase: Phase,
    pub elapsed_s: u64,
    /// The shortcut that starts and stops recording, if Folio has one.
    pub shortcut: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MenuEntry {
    /// What the recording is doing. Greyed out: it isn't a choice.
    Status(String),
    /// Sent as a `tray-command` when chosen.
    Command { command: &'static str, label: String, shortcut: Option<String> },
    Separator,
}

/// Seconds as m:ss, as the rest of Folio writes them.
pub fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub fn tray_menu(state: &MenuState) -> Vec<MenuEntry> {
    let command = |command: &'static str, label: &str| MenuEntry::Command {
        command,
        label: label.into(),
        shortcut: matches!(command, "start" | "stop").then(|| state.shortcut.clone()).flatten(),
    };
    let status = |doing: &str| MenuEntry::Status(format!("{doing} · {}", clock(state.elapsed_s)));
    let mut menu = match state.phase {
        Phase::Idle | Phase::Saved => vec![command("start", "Start recording")],
        Phase::Recording => vec![
            status("Recording"),
            command("pause", "Pause"),
            command("stop", "Stop and create transcript"),
        ],
        Phase::Paused => vec![
            status("Paused"),
            command("resume", "Resume"),
            command("stop", "Stop and create transcript"),
        ],
        Phase::Finishing => vec![status("Finishing")],
    };
    menu.push(command("open", "Open Folio"));
    menu.push(MenuEntry::Separator);
    // The dots say a question comes first.
    menu.push(command("quit", if state.phase.busy() { "Quit Folio…" } else { "Quit Folio" }));
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The menu as it reads, with a line for the separator.
    fn labels(phase: Phase) -> Vec<String> {
        let state = MenuState { phase, elapsed_s: 1443, shortcut: Some("Ctrl+Alt+R".into()) };
        tray_menu(&state)
            .into_iter()
            .map(|entry| match entry {
                MenuEntry::Status(label) | MenuEntry::Command { label, .. } => label,
                MenuEntry::Separator => "-".into(),
            })
            .collect()
    }

    #[test]
    fn not_recording() {
        assert_eq!(labels(Phase::Idle), ["Start recording", "Open Folio", "-", "Quit Folio"]);
    }

    #[test]
    fn recording() {
        assert_eq!(
            labels(Phase::Recording),
            [
                "Recording · 24:03",
                "Pause",
                "Stop and create transcript",
                "Open Folio",
                "-",
                "Quit Folio…"
            ]
        );
    }

    #[test]
    fn a_paused_recording_can_be_resumed() {
        assert_eq!(
            labels(Phase::Paused),
            [
                "Paused · 24:03",
                "Resume",
                "Stop and create transcript",
                "Open Folio",
                "-",
                "Quit Folio…"
            ]
        );
    }
}
