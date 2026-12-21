//! Small Windows helpers: launching, clipboard, hotkey names, autostart, theme.

use windows::{
    Win32::{
        Foundation::*,
        System::{
            Com::*, DataExchange::*, Memory::*, Power::SetSuspendState, Registry::*,
            Shutdown::LockWorkStation,
        },
        UI::{
            Input::KeyboardAndMouse::*,
            Shell::*,
            WindowsAndMessaging::{
                SPI_GETCLIENTAREAANIMATION, SW_HIDE, SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
            },
        },
    },
    core::{BOOL, PCWSTR, PWSTR, w},
};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Copies a COM-allocated string and frees it.
pub fn take_pwstr(p: PWSTR) -> String {
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

pub fn com_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    }
}

/// Shell actions can block, so each runs on its own short-lived thread.
fn background(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        com_init();
        f();
        unsafe { CoUninitialize() };
    });
}

fn execute(file: &str, params: &str, verb: PCWSTR, dir: &str, hidden: bool) -> bool {
    let (f, p, d) = (wide(file), wide(params), wide(dir));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: verb,
        lpFile: PCWSTR(f.as_ptr()),
        lpParameters: PCWSTR(p.as_ptr()),
        lpDirectory: if dir.is_empty() { PCWSTR::null() } else { PCWSTR(d.as_ptr()) },
        nShow: if hidden { SW_HIDE.0 } else { SW_SHOWNORMAL.0 },
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info).is_ok() }
}

pub fn home() -> String {
    std::env::var("USERPROFILE").unwrap_or_default()
}

pub fn open(target: String, admin: bool) {
    background(move || {
        let verb = if admin { w!("runas") } else { PCWSTR::null() };
        execute(&target, "", verb, &home(), false);
    });
}

pub fn reveal(path: String) {
    background(move || {
        execute("explorer.exe", &format!("/select,\"{path}\""), PCWSTR::null(), "", false);
    });
}

pub fn run_line(cmd: String) {
    background(move || {
        execute("cmd.exe", &format!("/k {cmd}"), PCWSTR::null(), &home(), false);
    });
}

pub fn command(id: &str) {
    let id = id.to_string();
    background(move || unsafe {
        let shutdown = |args| {
            execute("shutdown.exe", args, PCWSTR::null(), "", true);
        };
        match id.as_str() {
            "lock" => {
                let _ = LockWorkStation();
            }
            "sleep" => {
                SetSuspendState(false, false, false);
            }
            "signout" => shutdown("/l"),
            "restart" => shutdown("/r /t 0"),
            "shutdown" => shutdown("/s /t 0"),
            // No flags: Windows shows its own confirmation.
            "emptybin" => {
                let _ = SHEmptyRecycleBinW(None, PCWSTR::null(), 0);
            }
            "bin" => {
                execute("shell:RecycleBinFolder", "", PCWSTR::null(), "", false);
            }
            _ => {}
        }
    });
}

const CF_UNICODE: u32 = 13;

pub fn set_clipboard(hwnd: HWND, text: &str) {
    let data = wide(text);
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2) {
            let p = GlobalLock(mem) as *mut u16;
            if !p.is_null() {
                p.copy_from_nonoverlapping(data.as_ptr(), data.len());
                let _ = GlobalUnlock(mem);
                if SetClipboardData(CF_UNICODE, Some(HANDLE(mem.0))).is_err() {
                    let _ = GlobalFree(Some(mem));
                }
            }
        }
        let _ = CloseClipboard();
    }
}

pub fn get_clipboard(hwnd: HWND) -> Option<Vec<u16>> {
    unsafe {
        OpenClipboard(Some(hwnd)).ok()?;
        let text = GetClipboardData(CF_UNICODE).ok().and_then(|h| {
            let mem = HGLOBAL(h.0);
            let p = GlobalLock(mem) as *const u16;
            if p.is_null() {
                return None;
            }
            let max = GlobalSize(mem) / 2;
            let s = std::slice::from_raw_parts(p, max);
            let len = s.iter().position(|c| *c == 0).unwrap_or(max);
            let v = s[..len].to_vec();
            let _ = GlobalUnlock(mem);
            Some(v)
        });
        let _ = CloseClipboard();
        text
    }
}

// ---- Hotkeys ----

#[rustfmt::skip]
const KEYS: &[(&str, u16)] = &[
    ("Space", 0x20), ("Tab", 0x09), ("Enter", 0x0D), ("Esc", 0x1B), ("Backspace", 0x08), ("Insert", 0x2D),
    ("Delete", 0x2E), ("Home", 0x24), ("End", 0x23), ("PageUp", 0x21), ("PageDown", 0x22), ("Left", 0x25),
    ("Up", 0x26), ("Right", 0x27), ("Down", 0x28), ("Pause", 0x13), (";", 0xBA), ("=", 0xBB), (",", 0xBC),
    ("-", 0xBD), (".", 0xBE), ("/", 0xBF), ("`", 0xC0), ("[", 0xDB), ("\\", 0xDC), ("]", 0xDD), ("'", 0xDE),
];

fn key_name(vk: u16) -> Option<String> {
    Some(match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => KEYS.iter().find(|k| k.1 == vk)?.0.to_string(),
    })
}

/// "Ctrl+Alt+K" to modifiers and a virtual key.
pub fn parse_hotkey(s: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut key = None;
    for part in s.split('+').map(str::trim) {
        match part.to_lowercase().as_str() {
            "ctrl" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" => mods |= MOD_WIN,
            p => key = Some((0x08..=0xDEu16).find(|vk| key_name(*vk).is_some_and(|n| n.eq_ignore_ascii_case(p)))?),
        }
    }
    let key = key?;
    // A bare letter would make that key unusable everywhere else.
    let function_key = (0x70..=0x87).contains(&key);
    (function_key || (mods & (MOD_CONTROL | MOD_ALT | MOD_WIN)).0 != 0).then_some((mods, key as u32))
}

pub fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

/// The combination being held, with `vk` as its main key.
pub fn held_hotkey(vk: u16) -> Option<String> {
    let mut s = String::new();
    for (on, name) in [
        (down(VK_LWIN) || down(VK_RWIN), "Win+"),
        (down(VK_CONTROL), "Ctrl+"),
        (down(VK_MENU), "Alt+"),
        (down(VK_SHIFT), "Shift+"),
    ] {
        if on {
            s += name;
        }
    }
    s += &key_name(vk)?;
    Some(s)
}

// ---- Registry ----

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

pub fn autostart() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, w!("Spotlight"), RRF_RT_REG_SZ, None, None, None).is_ok() }
}

pub fn set_autostart(on: bool) {
    unsafe {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let cmd = wide(&format!("\"{}\" --hidden", exe.display()));
            let bytes = cmd.len() as u32 * 2;
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN, w!("Spotlight"), REG_SZ.0, Some(cmd.as_ptr() as _), bytes);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, w!("Spotlight"));
        }
    }
}

pub fn system_dark() -> bool {
    let mut v = 1u32;
    let mut n = 4u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut _ as _),
            Some(&mut n),
        );
    }
    v == 0
}

/// The "Animation effects" switch in Windows accessibility settings.
pub fn system_animations() -> bool {
    let mut on = BOOL(1);
    let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as _), none);
    }
    on.as_bool()
}

/// The user's accent colour in the shade Windows 11 uses for each theme (ARGB).
pub fn accent(dark: bool) -> u32 {
    let mut p = [0u8; 32];
    let mut n = 32u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent"),
            w!("AccentPalette"),
            RRF_RT_REG_BINARY,
            None,
            Some(p.as_mut_ptr() as _),
            Some(&mut n),
        )
    };
    if r.is_err() || n < 32 {
        return if dark { 0xFF4CC2FF } else { 0xFF005FB8 };
    }
    let i = if dark { 4 } else { 16 };
    0xFF000000 | (p[i] as u32) << 16 | (p[i + 1] as u32) << 8 | p[i + 2] as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hotkeys() {
        assert_eq!(parse_hotkey("Alt+Space"), Some((MOD_ALT, 0x20)));
        assert_eq!(parse_hotkey("ctrl + shift + k"), Some((MOD_CONTROL | MOD_SHIFT, 0x4B)));
        assert_eq!(parse_hotkey("Win+F12"), Some((MOD_WIN, 0x7B)));
        assert_eq!(parse_hotkey("F9").unwrap().1, 0x78);
        for bad in ["", "K", "Shift+K", "Ctrl+", "Ctrl+Nope", "Alt"] {
            assert_eq!(parse_hotkey(bad), None, "{bad}");
        }
    }
}
