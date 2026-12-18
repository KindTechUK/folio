//! The icon in the Windows tray or the Mac menu bar, and its menu.

use tauri::image::Image;
use tauri::menu::{IconMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{include_image, AppHandle, Manager, Wry};

use super::{ask_to_start, send, Desktop};
use crate::anywhere::menu::{clock, tray_menu, MenuEntry, MenuState};
use crate::anywhere::{open_main, quit, Phase, StartedWith};

const MAC: bool = cfg!(target_os = "macos");
/// Menu ids are shared with the app's own menus.
const ID: &str = "tray:";

const RED: [u8; 3] = [0xc4, 0x2b, 0x1c];
const GREY: [u8; 3] = [0x97, 0xa0, 0xb5];

#[derive(Default)]
pub struct State {
    icon: Option<TrayIcon>,
    /// Whether the icon is shown, so that's only set when it changes: this
    /// runs each second while recording.
    visible: Option<bool>,
    /// What the icon and menu show now.
    shown: Option<MenuState>,
    /// The "Recording · 24:03" line, whose time moves on with the menu open.
    status_line: Option<IconMenuItem<Wry>>,
}

fn idle_icon() -> Image<'static> {
    if MAC {
        include_image!("icons/menu-bar.png")
    } else {
        include_image!("icons/32x32.png")
    }
}

/// With a red dot on Windows. The Mac's menu bar colours the icon itself, so
/// there the dot is beside it, with the time.
fn recording_icon() -> Image<'static> {
    if MAC {
        idle_icon()
    } else {
        include_image!("icons/tray-recording.png")
    }
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let icon = TrayIconBuilder::with_id("folio")
        .icon(idle_icon())
        .icon_as_template(MAC)
        .tooltip("Folio")
        .on_menu_event(|app, event| match event.id().as_ref().strip_prefix(ID) {
            Some("start") => ask_to_start(app, StartedWith::Icon),
            Some("open") => open_main(app),
            Some("quit") => quit(app),
            Some(command) => send(app, command),
            None => {}
        })
        .build(app)?;
    app.state::<Desktop>().tray.lock().unwrap().icon = Some(icon);
    Ok(())
}

/// Show `now`. Main thread only.
pub fn update(app: &AppHandle, now: MenuState) {
    let desktop = app.state::<Desktop>();
    let visible = !MAC || desktop.settings.lock().unwrap().show_in_menu_bar;
    let (icon, was_visible, shown, status_line) = {
        let tray = desktop.tray.lock().unwrap();
        let Some(icon) = tray.icon.clone() else { return };
        (icon, tray.visible, tray.shown.clone(), tray.status_line.clone())
    };
    if was_visible != Some(visible) {
        let _ = icon.set_visible(visible);
        desktop.tray.lock().unwrap().visible = Some(visible);
    }
    if !visible {
        // Shown afresh when it comes back.
        desktop.tray.lock().unwrap().shown = None;
        return;
    }
    if shown.as_ref() == Some(&now) {
        return;
    }
    // A new menu closes the one that's open, so when only the time has moved on,
    // change just that line.
    let same_menu = shown
        .as_ref()
        .is_some_and(|s| s.phase == now.phase && s.shortcut == now.shortcut);
    let status_line = if same_menu {
        if let (Some(line), Some(MenuEntry::Status(text))) = (&status_line, tray_menu(&now).first()) {
            let _ = line.set_text(text);
        }
        status_line
    } else {
        let _ = icon.set_icon_with_as_template(
            Some(if now.phase.busy() { recording_icon() } else { idle_icon() }),
            MAC,
        );
        match build_menu(app, &now) {
            Ok((menu, line)) => {
                let _ = icon.set_menu(Some(menu));
                line
            }
            Err(e) => {
                eprintln!("no Folio menu: {e}");
                None
            }
        }
    };
    show_time(&icon, &now);
    let mut tray = desktop.tray.lock().unwrap();
    tray.shown = Some(now);
    tray.status_line = status_line;
}

fn build_menu(
    app: &AppHandle,
    state: &MenuState,
) -> tauri::Result<(Menu<Wry>, Option<IconMenuItem<Wry>>)> {
    let mut status_line = None;
    let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::new();
    for entry in tray_menu(state) {
        items.push(match entry {
            MenuEntry::Status(label) => {
                let colour = if state.phase == Phase::Recording { RED } else { GREY };
                let line =
                    IconMenuItem::new(app, label, false, Some(dot(colour)), None::<&str>)?;
                status_line = Some(line.clone());
                Box::new(line)
            }
            MenuEntry::Command { command, label, shortcut } => {
                // As every Mac menu does. It works while the menu is open.
                let quit = (MAC && command == "quit").then(|| "Cmd+Q".to_string());
                Box::new(MenuItem::with_id(
                    app,
                    format!("{ID}{command}"),
                    label,
                    true,
                    shortcut.or(quit),
                )?)
            }
            MenuEntry::Separator => Box::new(PredefinedMenuItem::separator(app)?),
        });
    }
    let items: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|item| item.as_ref()).collect();
    Ok((Menu::with_items(app, &items)?, status_line))
}

/// A round dot, as beside "Recording" in Folio's window.
fn dot(colour: [u8; 3]) -> Image<'static> {
    const SIZE: i32 = 32;
    const RADIUS: f32 = 8.0;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let centre = SIZE as f32 / 2.0 - 0.5;
            let distance = (x as f32 - centre).hypot(y as f32 - centre);
            let cover = (RADIUS + 0.5 - distance).clamp(0.0, 1.0);
            rgba.extend([colour[0], colour[1], colour[2], (cover * 255.0) as u8]);
        }
    }
    Image::new_owned(rgba, SIZE as u32, SIZE as u32)
}

/// The time, where this system shows it: next to the icon on a Mac, and on
/// pointing at the icon on Windows.
#[cfg(windows)]
fn show_time(icon: &TrayIcon, now: &MenuState) {
    let time = clock(now.elapsed_s);
    let _ = icon.set_tooltip(Some(match now.phase {
        Phase::Idle | Phase::Saved => "Folio".to_string(),
        Phase::Recording => format!("Folio · Recording {time}"),
        Phase::Paused => format!("Folio · Paused {time}"),
        Phase::Finishing => format!("Folio · Finishing {time}"),
    }));
}

/// The title is set as styled text: digits of one width, so the icons beside
/// Folio's don't shuffle each second, and the dot in its own colour.
#[cfg(target_os = "macos")]
fn show_time(icon: &TrayIcon, now: &MenuState) {
    let time = clock(now.elapsed_s);
    let (tooltip, colour) = match now.phase {
        Phase::Idle | Phase::Saved => ("Folio".to_string(), None),
        Phase::Recording => (format!("Folio, recording {time}"), Some(RED)),
        Phase::Paused => (format!("Folio, paused at {time}"), Some(GREY)),
        Phase::Finishing => (format!("Folio, finishing {time}"), Some(GREY)),
    };
    let _ = icon.with_inner_tray_icon(move |inner| {
        inner.set_title(Some(if colour.is_some() { time.as_str() } else { "" }));
        if let Some(item) = inner.ns_status_item() {
            mac_title(&item, &tooltip, colour.map(|colour| (time.as_str(), colour)));
        }
        // Last: this also makes the clickable area as wide as the new title.
        let _ = inner.set_tooltip(Some(&tooltip));
    });
}

#[cfg(target_os = "macos")]
fn mac_title(
    item: &objc2_app_kit::NSStatusItem,
    spoken: &str,
    time: Option<(&str, [u8; 3])>,
) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSAccessibility, NSBaselineOffsetAttributeName, NSColor, NSFont, NSFontAttributeName,
        NSFontWeightRegular, NSForegroundColorAttributeName,
    };
    use objc2_foundation::{NSMutableAttributedString, NSNumber, NSRange, NSString};

    let Some(button) = MainThreadMarker::new().and_then(|main| item.button(main)) else { return };
    // What VoiceOver says, in place of "black circle, 24:03".
    button.setAccessibilityLabel(Some(&NSString::from_str(spoken)));
    let Some((time, colour)) = time else { return };
    let title = NSMutableAttributedString::from_nsstring(&NSString::from_str(&format!("● {time}")));
    let dot = NSRange::new(0, 1);
    let [r, g, b] = colour.map(|part| f64::from(part) / 255.0);
    let size = NSFont::systemFontSize();
    unsafe {
        let all = NSRange::new(0, title.length());
        let digits = NSFont::monospacedDigitSystemFontOfSize_weight(size, NSFontWeightRegular);
        title.addAttribute_value_range(NSFontAttributeName, &digits, all);
        title.addAttribute_value_range(NSFontAttributeName, &NSFont::systemFontOfSize(9.0), dot);
        title.addAttribute_value_range(
            NSForegroundColorAttributeName,
            &NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, 1.0),
            dot,
        );
        // A smaller character sits on the same line as the digits: lift it to
        // their middle.
        title.addAttribute_value_range(NSBaselineOffsetAttributeName, &NSNumber::new_f64(1.5), dot);
    }
    button.setAttributedTitle(&title);
}
