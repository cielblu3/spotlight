//! Spotlight: a small, native launcher for Windows 11.
#![windows_subsystem = "windows"]

mod app;
mod calc;
mod config;
mod edit;
mod game;
mod gfx;
mod index;
mod menu;
mod motion;
mod search;
mod service;
mod settings;
mod sys;

use app::{Act, App, CARET_TIMER, FRAME_TIMER, View, WM_SHOW, WM_TRAY, WM_WAKE};
use menu::{Anchor, Entry};
use settings::Set;
use std::cell::RefCell;
use sys::wide;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::{BeginPaint, ClientToScreen, EndPaint, PAINTSTRUCT},
        System::{Com::*, LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{
            Controls::WM_MOUSELEAVE,
            Input::{Ime::*, KeyboardAndMouse::*},
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, Result, w},
};

const CLASS: PCWSTR = w!("SpotlightLauncherWindow");

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app. Windows can call back into us while the app is already
/// in use (focus changes, for instance); those nested calls are skipped.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok()?.as_mut().map(f))
}

fn main() -> Result<()> {
    let arg = |name: &str| std::env::args().any(|a| a == name);
    // Service management, used by the installer and by Settings (elevated).
    if arg("--service") {
        service::run();
        return Ok(());
    }
    if arg("--install-service") || arg("--uninstall-service") {
        let ok = if arg("--install-service") { service::install() } else { service::uninstall() };
        std::process::exit(if ok { 0 } else { 1 });
    }
    let hidden = arg("--hidden");
    unsafe {
        let _mutex = CreateMutexW(None, false, w!("Local\\SpotlightLauncher"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Already running: ask that copy to open instead.
            if let Ok(other) = FindWindowW(CLASS, None) {
                let mut pid = 0;
                GetWindowThreadProcessId(other, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                PostMessageW(Some(other), WM_SHOW, WPARAM(0), LPARAM(0))?;
            }
            return Ok(());
        }
        sys::com_init();
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as _))?,
            ..Default::default()
        };
        RegisterClassW(&class);
        // A framed style gives the native shadow and rounded corners; WM_NCCALCSIZE
        // then hands the whole window to us.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            w!("Spotlight"),
            WS_POPUP | WS_CAPTION | WS_THICKFRAME,
            0,
            0,
            700,
            60,
            None,
            None,
            Some(instance),
            None,
        )?;
        let app = App::new(hwnd)?;
        let (notice, icon) = (app.notice.clone(), app.cfg.tray);
        APP.with(|a| *a.borrow_mut() = Some(app));
        if icon {
            tray(hwnd, NIM_ADD, None);
        }
        // With no tray icon to carry the warning, open the window to show it.
        if hidden && (icon || notice.is_none()) {
            if let Some(n) = notice {
                tray(hwnd, NIM_MODIFY, Some(&n));
            }
        } else {
            with(|a| a.show(View::Search));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        tray(hwnd, NIM_DELETE, None);
    }
    Ok(())
}

fn tray(hwnd: HWND, op: NOTIFY_ICON_MESSAGE, balloon: Option<&str>) {
    fn put(to: &mut [u16], s: &str) {
        for (d, c) in to.iter_mut().zip(wide(s)) {
            *d = c;
        }
        to[to.len() - 1] = 0;
    }
    unsafe {
        let mut n = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            ..Default::default()
        };
        if let Ok(m) = GetModuleHandleW(None) {
            let (w, h) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
            let icon = LoadImageW(Some(m.into()), PCWSTR(1 as _), IMAGE_ICON, w, h, LR_SHARED);
            n.hIcon = HICON(icon.unwrap_or_default().0);
        }
        put(&mut n.szTip, "Spotlight");
        if let Some(b) = balloon {
            n.uFlags |= NIF_INFO;
            put(&mut n.szInfoTitle, "Spotlight");
            put(&mut n.szInfo, b);
        }
        let _ = Shell_NotifyIconW(op, &n);
    }
}

fn pick_folder(hwnd: HWND) -> Result<String> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        dialog.SetTitle(w!("Choose a folder to search"))?;
        dialog.Show(Some(hwnd))?;
        Ok(sys::take_pwstr(dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?))
    }
}

fn pick_app(hwnd: HWND) -> Result<String> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let types = [Common::COMDLG_FILTERSPEC { pszName: w!("Programs"), pszSpec: w!("*.exe") }];
        dialog.SetFileTypes(&types)?;
        dialog.SetOptions(FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST)?;
        dialog.SetTitle(w!("Choose the game or app's .exe file"))?;
        dialog.Show(Some(hwnd))?;
        Ok(game::exe_name(&sys::take_pwstr(dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?)))
    }
}

/// Performs follow-up work with the app free, because menus and dialogs run
/// their own message loop.
fn perform(hwnd: HWND, act: Option<Act>) {
    match act {
        None => {}
        Some(Act::Quit) => unsafe { PostQuitMessage(0) },
        Some(Act::Menu(s)) => menu_for(hwnd, s),
        Some(Act::Context(item, x, y)) => {
            let actions = app::actions(&item);
            let entry = |a: &app::Action| Entry { label: a.label.into(), glyph: Some(a.glyph), hint: a.keys };
            let entries = actions.iter().map(entry).collect();
            let Some(look) = with(|a| a.look()) else { return };
            let picked = menu::show(hwnd, entries, None, to_screen(hwnd, x, y), Anchor::TopLeft, look);
            if let Some(chosen) = picked.and_then(|i| actions.get(i)) {
                perform(hwnd, with(|a| a.act(item, chosen.how)).flatten());
            }
        }
        Some(Act::PickFolder) => {
            with(|a| a.modal = true);
            let folder = pick_folder(hwnd);
            with(|a| {
                a.modal = false;
                if let Ok(f) = folder
                    && !a.cfg.folders.contains(&f)
                {
                    a.cfg.folders.push(f);
                }
                a.saved();
            });
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
        }
        Some(Act::Service(on)) => {
            // The administrator prompt takes focus; keep the window open meanwhile.
            with(|a| a.modal = true);
            let now = service::set_elevated(on);
            with(|a| {
                a.modal = false;
                a.service = now;
                a.render();
            });
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
        }
        Some(Act::PickApp(keep)) => {
            with(|a| a.modal = true);
            let exe = pick_app(hwnd);
            with(|a| {
                a.modal = false;
                if let Ok(e) = exe {
                    a.add_game_app(keep, e);
                }
                a.saved();
            });
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }
}

fn to_screen(hwnd: HWND, x: f32, y: f32) -> POINT {
    let scale = with(|a| a.scale).unwrap_or(1.0);
    let mut at = POINT { x: (x * scale) as i32, y: (y * scale) as i32 };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut at);
    }
    at
}

fn menu_for(hwnd: HWND, s: Set) {
    let Some(((entries, checked), (x, y), look)) = with(|a| (a.choices(s), a.menu_anchor(s), a.look())) else { return };
    if let Some(i) = menu::show(hwnd, entries, checked, to_screen(hwnd, x, y), Anchor::TopRight, look) {
        perform(hwnd, with(|a| a.choose(s, i)).flatten());
    }
}

fn tray_menu(hwnd: HWND) {
    let mut at = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut at);
        // Needed for the menu to close when the user clicks elsewhere.
        let _ = SetForegroundWindow(hwnd);
    }
    let Some((look, on, paused)) = with(|a| (a.look(), a.cfg.game_mode, a.paused_for.is_some())) else { return };
    let entries = [
        ("Open Spotlight", '\u{E721}', ""),
        ("Settings", '\u{E713}', ""),
        ("Game mode", '\u{E7FC}', match (on, paused) {
            (false, _) => "Off",
            (true, false) => "On",
            (true, true) => "On, pausing now",
        }),
        ("Quit", '\u{E7E8}', ""),
    ];
    let entries = entries.map(|(l, g, hint)| Entry { label: l.into(), glyph: Some(g), hint }).into();
    match menu::show(hwnd, entries, None, at, Anchor::BottomLeft, look) {
        Some(0) => drop(with(|a| a.show(View::Search))),
        Some(1) => drop(with(|a| a.show(View::Settings))),
        Some(2) => drop(with(|a| {
            a.cfg.game_mode = !a.cfg.game_mode;
            a.cfg.save();
            a.game_check();
        })),
        Some(3) => perform(hwnd, Some(Act::Quit)),
        _ => {}
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let default = || unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    let pixels = || (lp.0 as i16 as f32, (lp.0 >> 16) as i16 as f32);
    let vk = wp.0 as u16;
    match msg {
        // Both forms matter: the first call, at creation, has wParam 0.
        WM_NCCALCSIZE => return LRESULT(0),
        // -1 keeps Windows from painting a classic title bar over our content.
        WM_NCACTIVATE => return unsafe { DefWindowProcW(hwnd, msg, wp, LPARAM(-1)) },
        WM_NCHITTEST => return LRESULT(HTCLIENT as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            with(|a| a.render());
            let _ = EndPaint(hwnd, &ps);
        },
        WM_ACTIVATE if wp.0 & 0xFFFF == WA_INACTIVE as usize => {
            menu::cancel();
            with(|a| {
                if !a.modal {
                    a.hide()
                }
            });
        }
        WM_HOTKEY | WM_SHOW => {
            menu::cancel();
            with(|a| match msg {
                _ if a.modal => {}
                WM_HOTKEY => {
                    // The game may have only just gone full screen.
                    a.game_check();
                    if a.paused_for.is_none() {
                        a.toggle();
                    }
                }
                _ => a.show(View::Search),
            });
        }
        WM_WAKE => drop(with(|a| a.drain_events())),
        WM_TRAY => match lp.0 as u32 {
            WM_LBUTTONUP => drop(with(|a| if !a.modal { a.tray_click() })),
            WM_RBUTTONUP => tray_menu(hwnd),
            _ => {}
        },
        WM_TIMER if wp.0 == CARET_TIMER => drop(with(|a| a.blink())),
        WM_TIMER if wp.0 == FRAME_TIMER => drop(with(|a| a.frame())),
        WM_TIMER if wp.0 == game::GAME_TIMER => drop(with(|a| a.game_check())),
        game::WM_GAME => drop(with(|a| a.game_check())),
        WM_CAPTURECHANGED => drop(with(|a| a.capture_lost())),
        WM_CHAR => drop(with(|a| if !a.recording { a.char(vk) })),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let recorded = with(|a| {
                if a.recording {
                    a.record(vk);
                }
                a.recording || msg == WM_SYSKEYDOWN && a.view == View::Settings && VIRTUAL_KEY(vk) == VK_MENU
            });
            if recorded == Some(true) {
                return LRESULT(0);
            }
            if msg == WM_SYSKEYDOWN {
                return default();
            }
            perform(hwnd, with(|a| a.key(vk)).flatten());
        }
        // Alt on its own must not open a system menu.
        WM_SYSCOMMAND if wp.0 & 0xFFF0 == SC_KEYMENU as usize => {}
        WM_MOUSEMOVE => {
            let (x, y) = pixels();
            unsafe {
                let mut t = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut t);
            }
            with(|a| a.mouse_move(x / a.scale, y / a.scale));
        }
        WM_MOUSELEAVE => drop(with(|a| a.mouse_leave())),
        WM_LBUTTONDOWN => {
            let (x, y) = pixels();
            with(|a| a.mouse_down(x / a.scale, y / a.scale));
        }
        WM_LBUTTONUP => {
            let (x, y) = pixels();
            perform(hwnd, with(|a| a.mouse_up(x / a.scale, y / a.scale)).flatten());
        }
        WM_RBUTTONUP => {
            let (x, y) = pixels();
            perform(hwnd, with(|a| a.right_click(x / a.scale, y / a.scale)).flatten());
        }
        WM_MOUSEWHEEL => drop(with(|a| a.wheel((wp.0 >> 16) as i16 as f32))),
        WM_SETCURSOR if with(|a| a.over_text()) == Some(true) => unsafe {
            SetCursor(LoadCursorW(None, IDC_IBEAM).ok());
            return LRESULT(1);
        },
        WM_IME_STARTCOMPOSITION => {
            if let Some(p) = with(|a| a.caret_point()) {
                unsafe {
                    let ime = ImmGetContext(hwnd);
                    let form = COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: p, ..Default::default() };
                    let _ = ImmSetCompositionWindow(ime, &form);
                    let _ = ImmReleaseContext(hwnd, ime);
                }
            }
            return default();
        }
        WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
            with(|a| {
                a.apply_theme();
                a.render();
            });
        }
        WM_CLOSE => drop(with(|a| a.hide())),
        WM_ENDSESSION if wp.0 != 0 => unsafe { PostQuitMessage(0) },
        _ if msg == taskbar_created() => {
            if with(|a| a.cfg.tray) == Some(true) {
                tray(hwnd, NIM_ADD, None);
            }
        }
        _ => return default(),
    }
    LRESULT(0)
}

/// Explorer broadcasts this after a restart, when tray icons must be re-added.
fn taskbar_created() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}
