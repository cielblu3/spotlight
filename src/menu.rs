//! Popup menus drawn like the launcher itself: same material, corners and colours.
//!
//! The menu never takes focus, so the launcher stays active behind it. It runs its
//! own message loop until something is picked, as native menus do.

use crate::{
    app::{Look, style_window},
    gfx::{Align, Font, Gfx, rect},
};
use std::{cell::RefCell, time::Instant};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::{
            BeginPaint, EndPaint, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, PAINTSTRUCT,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, Result, w},
};

pub struct Entry {
    pub label: String,
    pub glyph: Option<char>,
    /// Keyboard shortcut shown on the right.
    pub hint: &'static str,
}

/// Which corner of the menu sits at the given point.
#[derive(Clone, Copy, PartialEq)]
pub enum Anchor {
    TopLeft,
    TopRight,
    BottomLeft,
}

struct Menu {
    hwnd: HWND,
    gfx: Gfx,
    look: Look,
    glass: bool,
    entries: Vec<Entry>,
    checked: Option<usize>,
    hot: Option<usize>,
    size: (i32, i32),
    fade: f32,
    last: Instant,
    /// `Some` once finished, holding what was picked.
    done: Option<Option<usize>>,
}

thread_local! {
    static MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
}

const CLASS: PCWSTR = w!("SpotlightMenuWindow");
const ITEM: f32 = 36.0;
const PAD: f32 = 4.0;
const TIMER: usize = 1;

fn with<R>(f: impl FnOnce(&mut Menu) -> R) -> Option<R> {
    MENU.with(|m| m.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Closes the open menu, if any, without picking anything.
pub fn cancel() {
    with(|m| m.finish(None));
}

/// Shows a menu at a screen position and returns the index picked.
pub fn show(owner: HWND, entries: Vec<Entry>, checked: Option<usize>, at: POINT, anchor: Anchor, look: Look) -> Option<usize> {
    if MENU.with(|m| m.borrow().is_some()) {
        return None;
    }
    let hwnd = open(owner, entries, checked, at, anchor, look).ok()?;
    let mut msg = MSG::default();
    let picked = loop {
        if let Some(done) = with(|m| m.done).flatten() {
            break done;
        }
        unsafe {
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                // Quitting: hand the request on to the main loop.
                PostQuitMessage(msg.wParam.0 as i32);
                break None;
            }
            match msg.message {
                // Focus is still on the launcher, so its keys steer the menu.
                WM_KEYDOWN => drop(with(|m| m.key(msg.wParam.0 as u16))),
                WM_SYSKEYDOWN => cancel(),
                WM_CHAR | WM_SYSCHAR => {}
                _ => {
                    DispatchMessageW(&msg);
                }
            }
        }
    };
    MENU.with(|m| m.borrow_mut().take());
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    picked
}

fn open(owner: HWND, entries: Vec<Entry>, checked: Option<usize>, at: POINT, anchor: Anchor, mut look: Look) -> Result<HWND> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        // Registering again after the first time fails harmlessly.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        });
        let gfx = Gfx::new()?;
        let text = entries.iter().map(|e| {
            let hint = if e.hint.is_empty() { 0.0 } else { gfx.width(e.hint, Font::Caption) + 32.0 };
            gfx.width(&e.label, Font::Body) + hint
        });
        let indent = if entries.iter().any(|e| e.glyph.is_some()) { 48.0 } else { 20.0 };
        let width = (text.fold(0.0, f32::max).ceil() + indent + 24.0).clamp(160.0, 460.0);
        let height = entries.len() as f32 * ITEM + PAD * 2.0;
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        look.scale = dx as f32 / 96.0;
        let size = ((width * look.scale).round() as i32, (height * look.scale).round() as i32);

        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let area = info.rcWork;
        let x = if anchor == Anchor::TopRight { at.x - size.0 } else { at.x };
        // Open upwards when there is no room below.
        let up = anchor == Anchor::BottomLeft || at.y + size.1 > area.bottom;
        let y = if up { at.y - size.1 } else { at.y };
        let x = x.min(area.right - size.0).max(area.left);
        let y = y.min(area.bottom - size.1).max(area.top);

        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            CLASS,
            None,
            WS_POPUP | WS_CAPTION | WS_THICKFRAME,
            x,
            y,
            size.0,
            size.1,
            Some(owner),
            None,
            Some(instance),
            None,
        )?;
        let glass = style_window(hwnd, &look.theme, look.backdrop);
        let fade = if look.animate { 0.0 } else { 1.0 };
        let last = Instant::now();
        let menu = Menu { hwnd, gfx, look, glass, entries, checked, hot: None, size, fade, last, done: None };
        MENU.with(|m| *m.borrow_mut() = Some(menu));
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, size.0, size.1, SWP_NOACTIVATE | SWP_FRAMECHANGED);
        // Windows only renders the material for windows it believes are active.
        SendMessageW(hwnd, WM_NCACTIVATE, Some(WPARAM(1)), Some(LPARAM(0)));
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        with(|m| m.draw());
        SetTimer(Some(hwnd), TIMER, USER_TIMER_MINIMUM, None);
        SetCapture(hwnd);
        Ok(hwnd)
    }
}

impl Menu {
    fn finish(&mut self, picked: Option<usize>) {
        if self.done.is_none() {
            self.done = Some(picked);
            // Wake the loop so that it notices.
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn key(&mut self, vk: u16) {
        let last = self.entries.len() - 1;
        let hot = match VIRTUAL_KEY(vk) {
            VK_DOWN | VK_TAB => self.hot.map_or(0, |i| if i == last { 0 } else { i + 1 }),
            VK_UP => self.hot.map_or(last, |i| if i == 0 { last } else { i - 1 }),
            VK_HOME => 0,
            VK_END => last,
            VK_RETURN | VK_SPACE => return self.hot.into_iter().for_each(|i| self.finish(Some(i))),
            VK_ESCAPE | VK_LEFT | VK_APPS => return self.finish(None),
            _ => return,
        };
        self.hot = Some(hot);
        self.draw();
    }

    fn inside(&self, x: i32, y: i32) -> bool {
        (0..self.size.0).contains(&x) && (0..self.size.1).contains(&y)
    }
    fn entry_at(&self, x: i32, y: i32) -> Option<usize> {
        let row = (y as f32 / self.look.scale - PAD) / ITEM;
        (self.inside(x, y) && row >= 0.0 && (row as usize) < self.entries.len()).then_some(row as usize)
    }

    fn frame(&mut self) {
        let ms = self.last.elapsed().as_secs_f32() * 1000.0;
        self.last = Instant::now();
        self.fade += (1.0 - self.fade) * (1.0 - (-ms.min(50.0) / 35.0).exp());
        if self.fade > 0.99 {
            self.fade = 1.0;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER);
            }
        }
        self.draw();
    }

    fn draw(&mut self) {
        let t = &self.look.theme;
        let background = if self.glass { 0 } else { t.solid };
        if self.gfx.begin(self.size.0, self.size.1, self.look.scale, background).is_err() {
            return;
        }
        let g = &self.gfx;
        let width = self.size.0 as f32 / self.look.scale;
        // A slight lift sets the menu apart from the launcher underneath.
        g.fill(rect(0.0, 0.0, width, self.size.1 as f32 / self.look.scale), 0.0, t.card);
        let icons = self.entries.iter().any(|e| e.glyph.is_some());
        let x = if icons { 48.0 } else { 20.0 };
        for (i, e) in self.entries.iter().enumerate() {
            let row = rect(PAD, PAD + i as f32 * ITEM, width - PAD * 2.0, ITEM);
            let (hot, on) = (self.hot == Some(i), self.checked == Some(i));
            if hot || on {
                g.fill(row.inset(0.0, 1.0), 4.0, if hot { t.selected } else { t.hover });
            }
            if on {
                g.fill(rect(row.x, row.y + 10.0, 3.0, 16.0), 1.5, t.accent);
            }
            if let Some(c) = e.glyph {
                g.icon(c, rect(row.x + 10.0, row.y, 24.0, ITEM), Font::Icon, t.text);
            }
            let mut room = width - x - 16.0;
            if !e.hint.is_empty() {
                let w = g.width(e.hint, Font::Caption) + 2.0;
                g.text(e.hint, rect(width - 16.0 - w, row.y, w, ITEM), Font::Caption, Align::Right, t.text3);
                room -= w + 12.0;
            }
            g.text(&e.label, rect(x, row.y, room, ITEM - 1.0), Font::Body, Align::Left, t.text);
        }
        self.gfx.end(self.hwnd, if self.glass { self.fade } else { 1.0 });
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    match msg {
        WM_NCCALCSIZE => {}
        WM_NCACTIVATE => return unsafe { DefWindowProcW(hwnd, msg, WPARAM(1), LPARAM(-1)) },
        WM_NCHITTEST => return LRESULT(HTCLIENT as isize),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            with(|m| m.draw());
            let _ = EndPaint(hwnd, &ps);
        },
        WM_TIMER => drop(with(|m| m.frame())),
        WM_MOUSEMOVE => {
            with(|m| {
                let hot = m.entry_at(x, y);
                if hot != m.hot {
                    m.hot = hot;
                    m.draw();
                }
            });
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            with(|m| {
                if !m.inside(x, y) {
                    m.finish(None);
                }
            });
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            with(|m| {
                if let Some(i) = m.entry_at(x, y) {
                    m.finish(Some(i));
                }
            });
        }
        // Something else took the mouse.
        WM_CAPTURECHANGED => cancel(),
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
    LRESULT(0)
}
