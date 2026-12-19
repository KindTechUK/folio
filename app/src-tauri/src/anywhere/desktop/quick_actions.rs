//! Quick actions on right-clicking Folio's button in the taskbar (Windows) or
//! its icon in the Dock (Mac): what [`quick_actions`] lists, above the system's
//! own items.
//!
//! Windows keeps them as Folio's Jump List, which it shows whether or not Folio
//! is running. Each task starts Folio with an argument ([`task_arg`]): a copy
//! that is already running is passed it by the single-instance plugin, and a new
//! one finds it at launch. The list is written again when what it offers changes.
//!
//! macOS asks Folio for its Dock menu each time it's opened, so it's made then.
//!
//! [`quick_actions`]: crate::anywhere::menu::quick_actions
//! [`task_arg`]: crate::anywhere::task_arg

use tauri::AppHandle;

use crate::anywhere::StartedWith;

#[cfg(target_os = "macos")]
pub use dock::start;
#[cfg(windows)]
pub use jump_list::{set_app_id, start, update};

/// Do what a quick action asks.
pub fn run(app: &AppHandle, command: &str) {
    super::run(app, command, StartedWith::QuickAction);
}

#[cfg(windows)]
mod jump_list {
    use std::sync::Mutex;

    use tauri::{AppHandle, Manager};
    use windows::core::{Interface, Result, HSTRING};
    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Storage::EnhancedStorage::{
        PKEY_AppUserModel_IsDestListSeparator, PKEY_Title,
    };
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::Variant::VT_LPWSTR;
    use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
    use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
    use windows::Win32::UI::Shell::{
        DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW,
        SetCurrentProcessExplicitAppUserModelID, SHStrDupW, ShellLink,
    };

    use super::super::Desktop;
    use crate::anywhere::menu::{quick_actions, MenuEntry};
    use crate::anywhere::{task_arg, task_command, Os, Phase};

    /// The tasks last written, so that they're written only when they change:
    /// [`update`] runs each second while recording.
    static WRITTEN: Mutex<Option<Vec<MenuEntry>>> = Mutex::new(None);

    /// Give Folio's windows the ID the installer gives its shortcuts in the Start
    /// menu and on the desktop: Tauri's installer uses the app's identifier. Then
    /// however Folio was started (at sign-in, or from a task in this list), its
    /// window shares the button Folio is pinned as, and so its Jump List.
    /// Notifications already use the same ID (`notices.rs`). A development build
    /// has no shortcut, so Windows' own ID for its program is left in place.
    ///
    /// Before any window is made, as Windows requires.
    pub fn set_app_id(identifier: &str) {
        if tauri::is_dev() {
            return;
        }
        if let Err(e) = unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(identifier)) }
        {
            eprintln!("Folio's window may not share its pinned taskbar button: {e}");
        }
    }

    /// Folio was started from a task in its Jump List while it wasn't running.
    /// Pause, Resume and Stop are only left there if Folio stopped suddenly:
    /// nothing is recording now, so those just open it. Anything chosen since
    /// (such as another task, passed on while Folio started) is waiting for the
    /// page already, and stands: it's later.
    pub fn start(app: &AppHandle) {
        if let Some(command @ ("start" | "import")) = task_command(std::env::args()) {
            if app.state::<Desktop>().page.lock().unwrap().missed.is_none() {
                super::run(app, command);
            }
        }
    }

    /// Offer what can be done now. Main thread only.
    pub fn update(phase: Phase) {
        let tasks = quick_actions(phase, 0, Os::Windows);
        {
            let mut written = WRITTEN.lock().unwrap();
            if written.as_ref() == Some(&tasks) {
                return;
            }
            // Not tried again until they change, if writing fails.
            *written = Some(tasks.clone());
        }
        if let Err(e) = write(&tasks) {
            eprintln!("no quick actions in the taskbar: {e}");
        }
    }

    fn write(tasks: &[MenuEntry]) -> std::result::Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        // The main thread's COM is set up by the webview already, in this mode;
        // if not, this does it. S_OK and S_FALSE are ours to balance.
        let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        // Into words before COM is let go of: an error can hold a COM object.
        let written = unsafe { write_list(&HSTRING::from(exe.as_os_str()), tasks) }
            .map_err(|e| e.to_string());
        if init.is_ok() {
            unsafe { CoUninitialize() };
        }
        written
    }

    unsafe fn write_list(exe: &HSTRING, tasks: &[MenuEntry]) -> Result<()> {
        unsafe {
            let list: ICustomDestinationList =
                CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
            let mut slots = 0;
            // What the person removed from the list. Tasks can't be removed.
            let _: IObjectArray = list.BeginList(&mut slots)?;
            let written = add_tasks(&list, exe, tasks).and_then(|()| list.CommitList());
            if written.is_err() {
                let _ = list.AbortList();
            }
            written
        }
    }

    unsafe fn add_tasks(list: &ICustomDestinationList, exe: &HSTRING, tasks: &[MenuEntry]) -> Result<()> {
        unsafe {
            // With none, the list is left without Folio's section.
            if tasks.is_empty() {
                return Ok(());
            }
            let collection: IObjectCollection =
                CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
            for entry in tasks {
                match entry {
                    MenuEntry::Command { command, label, .. } => {
                        let Some(arg) = task_arg(command) else { continue };
                        collection.AddObject(&task(exe, arg, label)?)?;
                    }
                    MenuEntry::Separator => collection.AddObject(&separator()?)?,
                    // Windows can't grey a task out, so there are none.
                    MenuEntry::Status(_) => {}
                }
            }
            list.AddUserTasks(&collection.cast::<IObjectArray>()?)
        }
    }

    /// A line between tasks: a link that says it is one.
    unsafe fn separator() -> Result<IShellLinkW> {
        unsafe {
            let link = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            with_property(link, &PKEY_AppUserModel_IsDestListSeparator, &PROPVARIANT::from(true))
        }
    }

    /// A task: Folio itself, started with `arg`, and shown as `title`.
    unsafe fn task(exe: &HSTRING, arg: &str, title: &str) -> Result<IShellLinkW> {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(exe)?;
            link.SetArguments(&HSTRING::from(arg))?;
            link.SetIconLocation(exe, 0)?;
            let mut value = PROPVARIANT::default();
            let inner = &mut value.Anonymous.Anonymous;
            inner.vt = VT_LPWSTR;
            // A copy from COM's allocator: dropping `value` frees it with that
            // allocator (`PropVariantClear`), so it can't point at Rust memory.
            inner.Anonymous.pwszVal = SHStrDupW(&HSTRING::from(title))?;
            with_property(link, &PKEY_Title, &value)
        }
    }

    unsafe fn with_property(
        link: IShellLinkW,
        key: &PROPERTYKEY,
        value: &PROPVARIANT,
    ) -> Result<IShellLinkW> {
        unsafe {
            let store: IPropertyStore = link.cast()?;
            store.SetValue(key, value)?;
            store.Commit()?;
            Ok(link)
        }
    }
}

#[cfg(target_os = "macos")]
mod dock {
    use std::cell::RefCell;
    use std::sync::OnceLock;

    use muda::{ContextMenu, Menu, MenuItem, PredefinedMenuItem};
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::sel;
    use tauri::AppHandle;

    use crate::anywhere::menu::{quick_actions, MenuEntry};
    use crate::anywhere::{status, Os};

    /// Menu ids are shared with the app's other menus.
    const ID: &str = "dock:";

    static APP: OnceLock<AppHandle> = OnceLock::new();

    thread_local! {
        /// The menu last given to the Dock, kept for as long as it may show.
        static SHOWN: RefCell<Option<Menu>> = const { RefCell::new(None) };
    }

    /// Give Folio's Dock icon its menu. Tauri has no way to, so this adds
    /// `applicationDockMenu:` to its app delegate. Main thread, once.
    pub fn start(app: &AppHandle) {
        if APP.set(app.clone()).is_err() {
            return;
        }
        app.on_menu_event(|app, event| {
            if let Some(command) = event.id().as_ref().strip_prefix(ID) {
                super::run(app, command);
            }
        });
        let method: extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> *mut AnyObject =
            dock_menu;
        // SAFETY: on the main thread while the app starts. The method has the
        // signature AppKit calls it with, and the type string says so ("@@:@":
        // an object, from an object, a selector and an object).
        let added = unsafe {
            let imp = std::mem::transmute::<_, Imp>(method);
            crate::quit::add_to_app_delegate(sel!(applicationDockMenu:), imp, c"@@:@")
        };
        if !added {
            eprintln!("no quick actions in the Dock");
        }
    }

    /// Asked by macOS each time Folio's Dock menu opens, on the main thread.
    extern "C-unwind" fn dock_menu(_: &AnyObject, _: Sel, _: *mut AnyObject) -> *mut AnyObject {
        let Some(app) = APP.get() else { return std::ptr::null_mut() };
        let now = status(app);
        match build(&quick_actions(now.phase, now.elapsed_s, Os::Mac)) {
            Ok(menu) => {
                let ns_menu = menu.ns_menu().cast();
                SHOWN.with(|shown| shown.replace(Some(menu)));
                ns_menu
            }
            Err(e) => {
                eprintln!("no quick actions in the Dock: {e}");
                std::ptr::null_mut()
            }
        }
    }

    /// As the menu bar menu shows them, but with no dot beside the time: the
    /// Dock shows no pictures in its menus, and no colours in their text.
    fn build(entries: &[MenuEntry]) -> muda::Result<Menu> {
        let menu = Menu::new();
        for entry in entries {
            match entry {
                MenuEntry::Status(label) => menu.append(&MenuItem::new(label, false, None))?,
                MenuEntry::Command { command, label, .. } => {
                    menu.append(&MenuItem::with_id(format!("{ID}{command}"), label, true, None))?;
                }
                MenuEntry::Separator => menu.append(&PredefinedMenuItem::separator())?,
            }
        }
        Ok(menu)
    }
}
