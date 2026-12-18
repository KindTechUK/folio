//! What Folio's menus say: the one in the tray or menu bar, and the quick
//! actions on right-clicking Folio in the taskbar or the Dock.
#![cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]

use super::{Os, Phase};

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

/// What right-clicking Folio's button in the taskbar (Windows) or its icon in
/// the Dock (Mac) offers, above the system's own items. Recording and importing
/// are kept apart by a line: Start works with Folio's window closed, and Import
/// brings it up. The Mac's follow the menu bar menu, time included. Windows lists these as tasks, which can't be
/// greyed out and are kept until Folio changes them, so there is no time, and
/// nothing while the transcript is being made: nothing can be started then.
pub fn quick_actions(phase: Phase, elapsed_s: u64, os: Os) -> Vec<MenuEntry> {
    let command = |command: &'static str, label: &str| MenuEntry::Command {
        command,
        label: label.into(),
        shortcut: None,
    };
    let status = |doing: &str| MenuEntry::Status(format!("{doing} · {}", clock(elapsed_s)));
    let stop = || command("stop", "Stop and create transcript");
    match (os, phase) {
        (Os::Linux, _) => vec![],
        (_, Phase::Idle | Phase::Saved) => vec![
            command("start", "Start recording"),
            MenuEntry::Separator,
            command("import", "Import recordings…"),
        ],
        (Os::Windows, Phase::Recording) => vec![command("pause", "Pause recording"), stop()],
        (Os::Windows, Phase::Paused) => vec![command("resume", "Resume recording"), stop()],
        (Os::Windows, Phase::Finishing) => vec![],
        (Os::Mac, Phase::Recording) => vec![status("Recording"), command("pause", "Pause"), stop()],
        (Os::Mac, Phase::Paused) => vec![status("Paused"), command("resume", "Resume"), stop()],
        (Os::Mac, Phase::Finishing) => vec![status("Finishing")],
    }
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

    fn command(command: &'static str, label: &str) -> MenuEntry {
        MenuEntry::Command { command, label: label.into(), shortcut: None }
    }

    fn quick(phase: Phase, os: Os) -> Vec<MenuEntry> {
        quick_actions(phase, 1443, os)
    }

    #[test]
    fn quick_actions_in_the_taskbar() {
        assert_eq!(
            quick(Phase::Idle, Os::Windows),
            [
                command("start", "Start recording"),
                MenuEntry::Separator,
                command("import", "Import recordings…"),
            ]
        );
        assert_eq!(
            quick(Phase::Recording, Os::Windows),
            [command("pause", "Pause recording"), command("stop", "Stop and create transcript")]
        );
        assert_eq!(
            quick(Phase::Paused, Os::Windows),
            [command("resume", "Resume recording"), command("stop", "Stop and create transcript")]
        );
        assert_eq!(quick(Phase::Finishing, Os::Windows), []);
    }

    #[test]
    fn quick_actions_in_the_dock() {
        assert_eq!(
            quick(Phase::Idle, Os::Mac),
            [
                command("start", "Start recording"),
                MenuEntry::Separator,
                command("import", "Import recordings…"),
            ]
        );
        assert_eq!(
            quick(Phase::Recording, Os::Mac),
            [
                MenuEntry::Status("Recording · 24:03".into()),
                command("pause", "Pause"),
                command("stop", "Stop and create transcript"),
            ]
        );
        assert_eq!(
            quick(Phase::Paused, Os::Mac),
            [
                MenuEntry::Status("Paused · 24:03".into()),
                command("resume", "Resume"),
                command("stop", "Stop and create transcript"),
            ]
        );
        assert_eq!(quick(Phase::Finishing, Os::Mac), [MenuEntry::Status("Finishing · 24:03".into())]);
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
