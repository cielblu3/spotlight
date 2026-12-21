//! Game mode: notices when a full-screen game or app is in front, so the
//! shortcut can be released and reach the game instead of opening Spotlight.

use crate::config::Config;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow},
        System::Threading::{GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook},
            Shell::{QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState},
            WindowsAndMessaging::*,
        },
    },
    core::PWSTR,
};

/// Sent to the launcher window when the app in front changes.
pub const WM_GAME: u32 = WM_APP + 4;
/// Also checked on a slow timer, because a game can go full screen without
/// another window taking the foreground.
pub const GAME_TIMER: usize = 3;
pub const GAME_POLL_MS: u32 = 1500;

static OWNER: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn on_foreground(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    let owner = HWND(OWNER.load(Ordering::Relaxed) as _);
    unsafe {
        let _ = PostMessageW(Some(owner), WM_GAME, WPARAM(0), LPARAM(0));
    }
}

/// Starts watching the foreground window. Events arrive through our own message loop.
pub fn watch(owner: HWND) {
    OWNER.store(owner.0 as isize, Ordering::Relaxed);
    unsafe {
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT);
        SetTimer(Some(owner), GAME_TIMER, GAME_POLL_MS, None);
    }
}

/// The program in front, as a lower-case file name such as `game.exe`.
fn exe_of(hwnd: HWND) -> Option<(u32, String)> {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(process);
        ok.then(|| (pid, exe_name(&String::from_utf16_lossy(&buf[..len as usize]))))
    }
}

/// `C:\Games\Foo.EXE` → `foo.exe`.
pub fn exe_name(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).trim().to_lowercase()
}

/// The desktop and taskbar cover the screen too, but they are not apps.
fn is_shell(hwnd: HWND) -> bool {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    let class = String::from_utf16_lossy(&buf[..n]);
    matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
        || unsafe { hwnd == GetShellWindow() || hwnd == GetDesktopWindow() }
}

/// A window fills its monitor. A maximised window with a title bar does not
/// count: with an auto-hiding taskbar it covers the screen but is no game.
pub fn covers(win: RECT, monitor: RECT, maximised_with_title: bool) -> bool {
    !maximised_with_title
        && win.left <= monitor.left
        && win.top <= monitor.top
        && win.right >= monitor.right
        && win.bottom >= monitor.bottom
}

fn full_screen(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || is_shell(hwnd) {
            return false;
        }
        let mut win = RECT::default();
        if GetWindowRect(hwnd, &mut win).is_err() {
            return false;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if monitor.is_invalid() || !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return false;
        }
        let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
        let titled = IsZoomed(hwnd).as_bool() && style.contains(WS_CAPTION);
        covers(win, info.rcMonitor, titled)
    }
}

/// Whether the shortcut should be paused, given what is in front.
pub fn decide(cfg: &Config, exe: &str, full: bool) -> bool {
    if !cfg.game_mode {
        return false;
    }
    let listed = |list: &[String]| list.iter().any(|e| e.eq_ignore_ascii_case(exe));
    listed(&cfg.game_block) || (full && !listed(&cfg.game_allow))
}

/// The program the shortcut should be paused for, if any.
pub fn pause_for(cfg: &Config) -> Option<String> {
    if !cfg.game_mode {
        return None;
    }
    unsafe {
        let front = GetForegroundWindow();
        if front.is_invalid() {
            return None;
        }
        let (pid, exe) = exe_of(front)?;
        if pid == GetCurrentProcessId() {
            return None;
        }
        // Exclusive full-screen Direct3D games may not show a normal window at all.
        let state = SHQueryUserNotificationState().unwrap_or_default();
        let exclusive = state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE;
        decide(cfg, &exe, exclusive || full_screen(front)).then_some(exe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SCREEN: RECT = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };

    #[test]
    fn coverage() {
        assert!(covers(SCREEN, SCREEN, false));
        // Borderless windows often overhang the screen by a few pixels.
        assert!(covers(RECT { left: -8, top: -8, right: 1928, bottom: 1088 }, SCREEN, false));
        assert!(!covers(RECT { left: 0, top: 0, right: 1920, bottom: 1032 }, SCREEN, false));
        assert!(!covers(RECT { left: -8, top: -8, right: 1928, bottom: 1088 }, SCREEN, true));
        let second = RECT { left: 1920, top: 0, right: 4480, bottom: 1440 };
        assert!(!covers(SCREEN, second, false));
    }

    #[test]
    fn rules() {
        let mut c = Config { game_allow: vec!["chrome.exe".into()], game_block: vec!["Steam.exe".into()], ..Default::default() };
        assert!(decide(&c, "game.exe", true));
        assert!(!decide(&c, "game.exe", false));
        assert!(!decide(&c, "chrome.exe", true));
        assert!(decide(&c, "steam.exe", false));
        c.game_mode = false;
        assert!(!decide(&c, "game.exe", true));
        assert!(!decide(&c, "steam.exe", false));
    }

    #[test]
    fn names() {
        assert_eq!(exe_name("C:\\Games\\My Game\\Foo.EXE"), "foo.exe");
        assert_eq!(exe_name("bar.exe"), "bar.exe");
    }
}
