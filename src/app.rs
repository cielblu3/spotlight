//! Launcher state: what is shown, how input changes it, and the search view.

use crate::{
    config::{Config, Usage},
    edit::Edit,
    gfx::{Align, Font, Gfx, Rect, rect},
    game, index,
    motion::{Motion, Pose},
    search::{self, App as Installed, Item, Kind},
    settings::{self, Set},
    sys,
};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::*,
    Graphics::{
        Direct2D::ID2D1Bitmap,
        Dwm::*,
        Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    },
    System::{ProcessStatus::EmptyWorkingSet, Threading::GetCurrentProcess},
    UI::{
        Controls::MARGINS,
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::*,
        WindowsAndMessaging::*,
    },
};

pub const WIDTH: f32 = 700.0;
const BAR: f32 = 60.0;
const HEAD: f32 = 30.0;
const ROW: f32 = 48.0;
const ANSWER: f32 = 78.0;
const FOOT: f32 = 40.0;
const NOTICE: f32 = 40.0;
const PAD: f32 = 6.0;
const TEXT_X: f32 = 56.0;
const ICON: f32 = 28.0;
const GEAR: Rect = rect(WIDTH - 50.0, 12.0, 36.0, 36.0);

pub const WM_WAKE: u32 = WM_APP + 1;
pub const WM_SHOW: u32 = WM_APP + 2;
pub const WM_TRAY: u32 = WM_APP + 3;
pub const CARET_TIMER: usize = 1;
pub const FRAME_TIMER: usize = 2;
/// Width of the strip that grabs the scrollbar; the bar itself is thinner.
const GRAB: f32 = 14.0;
const HOTKEY: i32 = 1;
/// Tried in order when the chosen shortcut belongs to another app.
const FALLBACK_HOTKEYS: &[&str] = &["Ctrl+Alt+Space", "Ctrl+Shift+Space", "Ctrl+Alt+S", "Ctrl+Alt+F12"];

/// Work that pumps messages, so the window procedure runs it with no borrow held.
pub enum Act {
    Menu(Set),
    /// The right-click menu for a result, at a point in window units.
    Context(Item, f32, f32),
    PickFolder,
    /// Choose a program for a game mode list: true for "keep", false for "always pause".
    PickApp(bool),
    /// Install (true) or remove the system service, as administrator.
    Service(bool),
    Quit,
}

/// What can be done with a result.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    Open,
    Admin,
    Reveal,
    Copy,
}

pub struct Action {
    pub how: Do,
    pub label: &'static str,
    pub glyph: char,
    pub keys: &'static str,
}

/// The actions that make sense for a result, as shown in its menu.
pub fn actions(i: &Item) -> Vec<Action> {
    let action = |how, label, glyph, keys| Action { how, label, glyph, keys };
    let copy = |label, keys| action(Do::Copy, label, '\u{E8C8}', keys);
    let mut list = vec![match i.kind {
        Kind::Answer => return vec![copy("Copy", "Enter")],
        Kind::Command | Kind::Run => action(Do::Open, "Run", '\u{E768}', "Enter"),
        Kind::Web => action(Do::Open, "Search", '\u{E721}', "Enter"),
        _ => action(Do::Open, "Open", '\u{E8A7}', "Enter"),
    }];
    if i.can_elevate() {
        list.push(action(Do::Admin, "Run as administrator", '\u{E7EF}', "Ctrl+Shift+Enter"));
    }
    if i.path.is_some() {
        list.push(action(Do::Reveal, "Show in folder", '\u{E838}', "Ctrl+Enter"));
        list.push(copy("Copy path", "Ctrl+C"));
    } else if matches!(i.kind, Kind::Link | Kind::Web) {
        list.push(copy("Copy link", "Ctrl+C"));
    }
    list
}

#[derive(PartialEq, Clone, Copy)]
pub enum View {
    Search,
    Settings,
}

enum Row {
    Head(&'static str),
    Item(usize),
}

pub struct Look {
    pub theme: Theme,
    pub backdrop: usize,
    pub animate: bool,
    pub scale: f32,
}

/// Gives a window the native material, corners and theme. Returns whether the
/// material is in use, in which case unpainted areas show it.
pub fn style_window(hwnd: HWND, theme: &Theme, backdrop: usize) -> bool {
    let set = |attr: DWMWINDOWATTRIBUTE, v: i32| unsafe {
        DwmSetWindowAttribute(hwnd, attr, &v as *const _ as _, 4).is_ok()
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, theme.dark as i32);
    // Windows' own open effect would play on top of ours, or when ours is off.
    set(DWMWA_TRANSITIONS_FORCEDISABLED, 1);
    set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
    let kind = match backdrop {
        0 => DWMSBT_MAINWINDOW,
        1 => DWMSBT_TABBEDWINDOW,
        2 => DWMSBT_TRANSIENTWINDOW,
        _ => DWMSBT_NONE,
    };
    let all = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(hwnd, &all);
    }
    // Before Windows 11 22H2 there is no system backdrop; paint a solid one.
    set(DWMWA_SYSTEMBACKDROP_TYPE, kind.0) && backdrop != 3
}

/// WinUI 3 colour tokens as ARGB.
#[derive(Clone)]
pub struct Theme {
    pub dark: bool,
    pub text: u32,
    pub text2: u32,
    pub text3: u32,
    pub hover: u32,
    pub selected: u32,
    pub divider: u32,
    pub card: u32,
    pub card_stroke: u32,
    pub control: u32,
    pub control_stroke: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub solid: u32,
}

impl Theme {
    fn new(choice: usize) -> Self {
        let dark = if choice == 0 { sys::system_dark() } else { choice == 2 };
        let accent = sys::accent(dark);
        if dark {
            Theme {
                dark,
                text: 0xFFFFFFFF,
                text2: 0xC5FFFFFF,
                text3: 0x8BFFFFFF,
                hover: 0x0BFFFFFF,
                selected: 0x14FFFFFF,
                divider: 0x15FFFFFF,
                card: 0x0DFFFFFF,
                card_stroke: 0x19000000,
                control: 0x0FFFFFFF,
                control_stroke: 0x18FFFFFF,
                accent,
                on_accent: 0xFF000000,
                solid: 0xFF202020,
            }
        } else {
            Theme {
                dark,
                text: 0xE4000000,
                text2: 0x9E000000,
                text3: 0x78000000,
                hover: 0x08000000,
                selected: 0x0F000000,
                divider: 0x14000000,
                card: 0xB3FFFFFF,
                card_stroke: 0x0F000000,
                control: 0xB3FFFFFF,
                control_stroke: 0x1A000000,
                accent,
                on_accent: 0xFFFFFFFF,
                solid: 0xFFF3F3F3,
            }
        }
    }
}

enum Job {
    Apps,
    Icon(String, String, u32),
}
enum Event {
    Apps(Vec<Installed>),
    Files(u64, Vec<Item>),
    Icon(index::Icon),
}

pub struct App {
    pub hwnd: HWND,
    pub cfg: Config,
    pub gfx: Gfx,
    pub theme: Theme,
    pub scale: f32,
    pub view: View,
    pub visible: bool,
    /// A dialog of ours is open, so losing focus must not hide the window.
    pub modal: bool,
    hidden_at: Instant,
    glass: bool,
    origin: (i32, i32),
    work: RECT,
    size: (i32, i32),
    y: i32,

    pub edit: Edit,
    edit_scroll: f32,
    selecting: bool,
    /// The button went down on us, so its release counts as a click.
    pressed: bool,
    /// Dragging the scrollbar: how far below the thumb's top it was grabbed.
    dragging: Option<f32>,
    pub motion: Motion,
    animate: bool,
    caret_on: bool,
    items: Vec<Item>,
    rows: Vec<(f32, f32, Row)>,
    list_h: f32,
    sel: usize,
    scroll: f32,
    confirm: bool,
    pub notice: Option<String>,
    pub mouse: (f32, f32),

    pub set_sel: usize,
    pub set_scroll: f32,
    pub recording: bool,
    pub hotkey_error: Option<String>,
    pub autostart: bool,
    /// The system service is installed.
    pub service: bool,
    /// What was typed when the window last closed, for "Remember last search".
    pub last: String,
    /// The shortcut that is registered when not paused.
    active_keys: String,
    /// Game mode has released the shortcut for this program.
    pub paused_for: Option<String>,
    /// The last program game mode paused for, offered in the lists.
    pub game_seen: Option<String>,

    apps: Vec<Installed>,
    apps_at: Option<Instant>,
    file_items: Vec<Item>,
    usage: Usage,
    icons: HashMap<String, Option<ID2D1Bitmap>>,
    icon_px: u32,
    generation: Arc<AtomicU64>,
    files_tx: Sender<(u64, String, Config)>,
    jobs_tx: Sender<Job>,
    events: Receiver<Event>,
}

/// Background threads block on their channel, so they cost nothing when idle.
fn start_workers(hwnd: HWND, latest: Arc<AtomicU64>) -> (Sender<(u64, String, Config)>, Sender<Job>, Receiver<Event>) {
    let (files_tx, files_rx) = channel::<(u64, String, Config)>();
    let (jobs_tx, jobs_rx) = channel::<Job>();
    let (tx, events) = channel();
    let raw = hwnd.0 as isize;
    let send = move |tx: &Sender<Event>, e| {
        let _ = tx.send(e);
        unsafe {
            let _ = PostMessageW(Some(HWND(raw as _)), WM_WAKE, WPARAM(0), LPARAM(0));
        }
    };
    let files_out = tx.clone();
    std::thread::spawn(move || {
        sys::com_init();
        let mut index = None;
        while let Ok(mut job) = files_rx.recv() {
            // Let quick typing settle, then answer only the newest query.
            std::thread::sleep(Duration::from_millis(35));
            while let Ok(next) = files_rx.try_recv() {
                job = next;
            }
            let (id, query, cfg) = job;
            let stale = || latest.load(Ordering::Relaxed) != id;
            let found = index::files(&mut index, &query, &cfg, &stale);
            send(&files_out, Event::Files(id, found));
        }
    });
    std::thread::spawn(move || {
        sys::com_init();
        while let Ok(job) = jobs_rx.recv() {
            match job {
                Job::Apps => {
                    if let Ok(a) = index::apps() {
                        send(&tx, Event::Apps(a));
                    }
                }
                Job::Icon(key, target, size) => send(&tx, Event::Icon(index::icon(key, &target, size))),
            }
        }
    });
    (files_tx, jobs_tx, events)
}

impl App {
    pub fn new(hwnd: HWND) -> windows::core::Result<Self> {
        let cfg = Config::load();
        let last = if cfg.remember { crate::config::last_search() } else { String::new() };
        let generation = Arc::new(AtomicU64::new(0));
        let (files_tx, jobs_tx, events) = start_workers(hwnd, generation.clone());
        let mut app = App {
            hwnd,
            gfx: Gfx::new()?,
            theme: Theme::new(cfg.theme),
            cfg,
            scale: 1.0,
            view: View::Search,
            visible: false,
            modal: false,
            hidden_at: Instant::now() - Duration::from_secs(1),
            glass: true,
            origin: (0, 0),
            work: RECT::default(),
            size: (0, 0),
            y: 0,
            edit: Edit::default(),
            edit_scroll: 0.0,
            selecting: false,
            pressed: false,
            dragging: None,
            motion: Motion::new(),
            animate: true,
            caret_on: true,
            items: vec![],
            rows: vec![],
            list_h: 0.0,
            sel: 0,
            scroll: 0.0,
            confirm: false,
            notice: None,
            mouse: (-1.0, -1.0),
            set_sel: 0,
            set_scroll: 0.0,
            recording: false,
            hotkey_error: None,
            autostart: false,
            service: false,
            last: String::new(),
            active_keys: String::new(),
            paused_for: None,
            game_seen: None,
            apps: vec![],
            apps_at: None,
            file_items: vec![],
            usage: Usage::load(),
            icons: HashMap::new(),
            icon_px: 0,
            generation,
            files_tx,
            jobs_tx,
            events,
        };
        app.last = last;
        app.apply_theme();
        app.refresh_apps();
        app.register_hotkey();
        game::watch(hwnd);
        app.game_check();
        Ok(app)
    }

    // ---- Window ----

    pub fn apply_theme(&mut self) {
        self.theme = Theme::new(self.cfg.theme);
        self.animate = match self.cfg.animations {
            0 => true,
            1 => sys::system_animations(),
            _ => false,
        };
        self.glass = style_window(self.hwnd, &self.theme, self.cfg.backdrop);
    }

    /// How menus should look to match the launcher.
    pub fn look(&self) -> Look {
        Look { theme: self.theme.clone(), backdrop: self.cfg.backdrop, animate: self.animate, scale: self.scale }
    }

    /// Registers the saved shortcut, or a stand-in when another app owns it.
    pub fn register_hotkey(&mut self) -> bool {
        self.notice = None;
        self.paused_for = None;
        if self.try_hotkey(&self.cfg.hotkey) {
            self.active_keys = self.cfg.hotkey.clone();
            return true;
        }
        let fallback = FALLBACK_HOTKEYS.iter().find(|k| self.try_hotkey(k));
        self.active_keys = fallback.map(|k| k.to_string()).unwrap_or_default();
        self.notice = Some(if let Some(keys) = fallback {
            format!("{} is used by another app, so {keys} opens Spotlight for now", self.cfg.hotkey)
        } else {
            format!("{} is used by another app. Choose another shortcut", self.cfg.hotkey)
        });
        false
    }

    pub fn try_hotkey(&self, keys: &str) -> bool {
        let Some((mods, vk)) = sys::parse_hotkey(keys) else { return false };
        unsafe {
            let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY);
            RegisterHotKey(Some(self.hwnd), HOTKEY, mods | MOD_NOREPEAT, vk).is_ok()
        }
    }
    pub fn drop_hotkey(&self) {
        unsafe {
            let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY);
        }
    }

    /// Releases the shortcut while a full-screen game is in front, so the game
    /// gets the keys, and takes it back afterwards.
    pub fn game_check(&mut self) {
        if self.recording || self.modal {
            return;
        }
        let pause = if self.visible { None } else { game::pause_for(&self.cfg) };
        match (&self.paused_for, &pause) {
            (None, Some(exe)) => {
                self.drop_hotkey();
                self.game_seen = Some(exe.clone());
            }
            (Some(_), None) if self.active_keys.is_empty() || !self.try_hotkey(&self.active_keys) => {
                self.register_hotkey();
            }
            _ => {}
        }
        self.paused_for = pause;
    }

    pub fn toggle(&mut self) {
        if self.visible {
            self.hide();
        } else {
            self.show(View::Search);
        }
    }

    /// Clicking the tray icon first takes focus away, which already hid us;
    /// without this check the same click would open the window again.
    pub fn tray_click(&mut self) {
        if self.visible || self.hidden_at.elapsed() > Duration::from_millis(250) {
            self.toggle();
        }
    }

    pub fn show(&mut self, view: View) {
        self.open_view(view);
        if self.apps_at.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
            self.refresh_apps();
        }
        unsafe {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (mut dx, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            self.scale = dx as f32 / 96.0;
            self.work = info.rcWork;
            let w = &self.work;
            self.origin = (
                w.left + (w.right - w.left - (WIDTH * self.scale) as i32) / 2,
                w.top + (w.bottom - w.top) / 5,
            );
            // Draw the first frame while cloaked so nothing flashes.
            self.cloak(true);
            self.visible = true;
            if view == View::Search && self.cfg.remember && self.edit.text.is_empty() && !self.last.is_empty() {
                // Selected, so typing starts a new search.
                self.edit.insert(&self.last.encode_utf16().collect::<Vec<_>>());
                self.edit.select_all();
                self.update_query();
            }
            self.size = (0, 0);
            self.motion.now = self.target();
            if self.animate && self.cfg.opening {
                self.motion.now.fade = 0.0;
                self.motion.now.slide = -14.0;
            }
            self.resize();
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
            self.render();
            self.cloak(false);
            self.restart_caret();
        }
    }

    fn cloak(&self, on: bool) {
        let v = on as i32;
        unsafe {
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_CLOAK, &v as *const _ as _, 4);
        }
    }

    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        if self.recording {
            self.stop_recording();
        }
        self.visible = false;
        self.motion.running = false;
        self.dragging = None;
        self.selecting = false;
        self.pressed = false;
        self.hidden_at = Instant::now();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), CARET_TIMER);
            let _ = KillTimer(Some(self.hwnd), FRAME_TIMER);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        if self.cfg.remember {
            self.last = self.edit.string();
            crate::config::save_last_search(&self.last);
        }
        self.edit.clear();
        self.update_query();
        // Give memory back while idle.
        self.gfx.release();
        if self.icons.len() > 100 {
            self.icons.clear();
        }
        unsafe {
            let _ = EmptyWorkingSet(GetCurrentProcess());
        }
    }

    pub fn open_view(&mut self, view: View) {
        let changed = self.view != view;
        self.view = view;
        self.mouse = (-1.0, -1.0);
        self.confirm = false;
        if view == View::Settings {
            self.autostart = sys::autostart();
            self.service = crate::service::installed();
            self.set_sel = 0;
            self.set_scroll = 0.0;
            self.hotkey_error = None;
            self.motion.now.set_scroll = 0.0;
            self.motion.now.knobs = self.knob_targets();
        }
        if changed && self.animate {
            self.motion.now.fade = 0.0;
        }
        self.render();
    }

    /// Where every animated value should come to rest.
    fn target(&self) -> Pose {
        let height = if self.view == View::Settings { self.settings_height() } else { self.search_height() };
        let selected = self.rows.iter().find(|r| matches!(r.2, Row::Item(i) if i == self.sel));
        Pose {
            height,
            scroll: self.scroll,
            set_scroll: self.set_scroll,
            sel_y: selected.map_or(0.0, |r| r.0),
            fade: 1.0,
            slide: 0.0,
            knobs: self.knob_targets(),
        }
    }

    /// One animation frame. The timer stops as soon as everything has settled.
    pub fn frame(&mut self) {
        let ms = self.motion.last.elapsed().as_secs_f32() * 1000.0;
        self.motion.last = Instant::now();
        let to = self.target();
        self.motion.step(&to, ms.min(50.0));
        self.render();
    }

    fn resize(&mut self) {
        let h = self.motion.now.height;
        let size = ((WIDTH * self.scale).round() as i32, (h * self.scale).round() as i32);
        let y = self.origin.1.min(self.work.bottom - size.1 - 8).max(self.work.top);
        let y = y + (self.motion.now.slide * self.scale).round() as i32;
        if (size, y) == (self.size, self.y) || !self.visible {
            return;
        }
        self.size = size;
        self.y = y;
        unsafe {
            let flags = SWP_NOACTIVATE | SWP_NOCOPYBITS | SWP_FRAMECHANGED;
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), self.origin.0, y, size.0, size.1, flags);
        }
    }

    pub fn settings_height(&self) -> f32 {
        let room = (self.work.bottom - self.work.top) as f32 / self.scale;
        (room * 0.75).clamp(300.0, 640.0)
    }

    fn search_height(&self) -> f32 {
        let notice = if self.notice.is_some() { NOTICE } else { 0.0 };
        if self.rows.is_empty() {
            return BAR + notice + if self.notice.is_some() { PAD } else { 0.0 };
        }
        BAR + notice + PAD * 2.0 + self.view_h() + self.foot()
    }

    /// The shortcut hint bar, unless turned off.
    fn foot(&self) -> f32 {
        if self.cfg.hints { FOOT } else { 0.0 }
    }

    /// Visible part of the result list.
    fn view_h(&self) -> f32 {
        let room = (self.work.bottom - self.work.top) as f32 / self.scale * 0.75 - BAR - self.foot() - NOTICE;
        self.list_h.min(self.cfg.results as f32 * ROW + HEAD).min(room.max(ROW * 2.0))
    }
    fn list_top(&self) -> f32 {
        BAR + PAD + if self.notice.is_some() { NOTICE } else { 0.0 }
    }

    /// Draws the current state and keeps frames coming until it has settled.
    pub fn render(&mut self) {
        if !self.visible {
            return;
        }
        let to = self.target();
        let full = (to.height * self.scale).round() as i32;
        if !self.animate {
            self.motion.now = to;
        } else if self.motion.now != to && !self.motion.running {
            self.motion.running = true;
            self.motion.last = Instant::now();
            unsafe { SetTimer(Some(self.hwnd), FRAME_TIMER, USER_TIMER_MINIMUM, None) };
        } else if self.motion.now == to && self.motion.running {
            self.motion.running = false;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), FRAME_TIMER);
            }
        }
        // The frame is drawn at its final height and the moving window edge reveals it.
        self.resize();
        let background = if self.glass { 0 } else { self.theme.solid };
        if self.gfx.begin(self.size.0, self.size.1.max(full), self.scale, background).is_err() {
            return;
        }
        if self.view == View::Settings {
            self.draw_settings();
        } else {
            self.draw_search();
        }
        // A solid window has no backdrop to fade in from.
        self.gfx.end(self.hwnd, if self.glass { self.motion.now.fade } else { 1.0 });
    }

    pub fn restart_caret(&mut self) {
        self.caret_on = true;
        unsafe {
            let ms = GetCaretBlinkTime();
            if ms != 0 && ms != u32::MAX {
                SetTimer(Some(self.hwnd), CARET_TIMER, ms, None);
            }
        }
    }
    pub fn blink(&mut self) {
        self.caret_on = !self.caret_on;
        if self.view == View::Search {
            self.render();
        }
    }

    // ---- Results ----

    fn refresh_apps(&mut self) {
        self.apps_at = Some(Instant::now());
        let _ = self.jobs_tx.send(Job::Apps);
    }

    pub fn drain_events(&mut self) {
        let mut rebuild = false;
        let mut repaint = false;
        while let Ok(e) = self.events.try_recv() {
            match e {
                Event::Apps(a) => {
                    self.apps = a;
                    rebuild = true;
                }
                Event::Files(id, found) => {
                    if id == self.generation.load(Ordering::Relaxed) {
                        self.file_items = found;
                        rebuild = true;
                    }
                }
                Event::Icon(i) => {
                    if i.size == self.icon_px {
                        let b = if i.pixels.is_empty() { None } else { self.gfx.bitmap(&i.pixels, i.size) };
                        self.icons.insert(i.key, b);
                        repaint = true;
                    }
                }
            }
        }
        if rebuild && self.visible {
            self.rebuild(true);
            self.render();
        } else if repaint {
            self.render();
        }
    }

    /// The text changed: answer instantly, and ask the index in the background.
    pub fn update_query(&mut self) {
        let text = self.edit.string();
        let id = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let q = text.trim().to_lowercase();
        if self.cfg.files && self.visible && q.chars().count() >= 2 && !q.starts_with('>') {
            // Keep earlier hits that still match, so the list doesn't flicker.
            self.file_items.retain(|i| search::score(&q, &i.title).is_some());
            let _ = self.files_tx.send((id, text, self.cfg.clone()));
        } else {
            self.file_items.clear();
        }
        self.confirm = false;
        self.rebuild(false);
    }

    fn rebuild(&mut self, keep: bool) {
        let chosen = (keep && self.sel > 0).then(|| self.items.get(self.sel).map(|i| i.target.clone())).flatten();
        let mut found = search::instant(&self.edit.string(), &self.cfg, &self.apps, &self.usage);
        let known: Vec<String> = found.iter().filter_map(|i| i.path.clone()).collect();
        let files = self.file_items.iter().filter(|f| !known.contains(&f.target)).cloned();
        let files: Vec<Item> = files.collect();

        // Direct answers first, then one top hit, then everything by group.
        let mut groups: Vec<(&'static str, Vec<Item>)> = vec![];
        let (direct, rest) = found.drain(..).partition(|i: &Item| i.score >= 1500);
        found = rest;
        groups.push(("", direct));
        let best = found.iter().enumerate().max_by_key(|(i, x)| (x.score, usize::MAX - i));
        if let Some(i) = best.filter(|(_, x)| x.kind != Kind::Web && x.score >= 500).map(|(i, _)| i) {
            groups.push(("Top hit", vec![found.remove(i)]));
        }
        let mut take = |k: Kind| -> Vec<Item> { found.extract_if(.., |i| i.kind == k).collect() };
        groups.push(("Apps", take(Kind::App)));
        groups.push(("Windows Settings", take(Kind::Setting)));
        groups.push(("Commands", take(Kind::Command)));
        groups.push(("Files", files));
        groups.push(("Web", take(Kind::Web)));

        self.items.clear();
        self.rows.clear();
        let mut y = 0.0;
        for (name, items) in groups.into_iter().filter(|g| !g.1.is_empty()) {
            if !name.is_empty() {
                self.rows.push((y, HEAD, Row::Head(name)));
                y += HEAD;
            }
            for i in items {
                let h = if i.kind == Kind::Answer { ANSWER } else { ROW };
                self.rows.push((y, h, Row::Item(self.items.len())));
                self.items.push(i);
                y += h;
            }
        }
        self.list_h = y;
        self.sel = chosen.and_then(|t| self.items.iter().position(|i| i.target == t)).unwrap_or(0);
        if !keep {
            self.scroll = 0.0;
            self.motion.now.scroll = 0.0;
        }
        self.reveal_selection();
        // New results: the highlight belongs to a new row, so don't slide it there.
        self.motion.now.sel_y = self.target().sel_y;
    }

    fn reveal_selection(&mut self) {
        let view = self.view_h();
        let first = self.sel == 0;
        if let Some((y, h, _)) = self.rows.iter().find(|r| matches!(r.2, Row::Item(i) if i == self.sel)) {
            // Show the header too when the first item is selected.
            let top = if first { 0.0 } else { *y };
            self.scroll = self.scroll.min(top).max(y + h - view);
        }
        self.scroll = self.scroll.clamp(0.0, (self.list_h - view).max(0.0));
    }

    fn activate(&mut self, how: Do) -> Option<Act> {
        let item = self.items.get(self.sel)?.clone();
        self.act(item, how)
    }

    pub fn act(&mut self, item: Item, how: Do) -> Option<Act> {
        match how {
            Do::Reveal => {
                let path = item.path?;
                self.hide();
                sys::reveal(path);
                return None;
            }
            Do::Copy => {
                sys::set_clipboard(self.hwnd, item.path.as_ref().unwrap_or(&item.target));
                if item.kind == Kind::Answer {
                    self.hide();
                }
                return None;
            }
            Do::Open | Do::Admin => {}
        }
        if item.kind == Kind::Command && search::needs_confirm(&item.target) && !self.confirm {
            self.confirm = true;
            self.render();
            return None;
        }
        if matches!(item.kind, Kind::App | Kind::Setting) {
            self.usage.bump(&item.target);
        }
        match (item.kind, item.target.as_str()) {
            (Kind::Command, "prefs") => {
                self.open_view(View::Settings);
                return None;
            }
            (Kind::Command, "quit") => return Some(Act::Quit),
            _ => {}
        }
        // Start the launch before hiding, while we still own the foreground.
        match item.kind {
            Kind::Answer => sys::set_clipboard(self.hwnd, &item.target),
            Kind::Command => sys::command(&item.target),
            Kind::Run => sys::run_line(item.target),
            _ => {
                let admin = how == Do::Admin && item.can_elevate();
                sys::open(item.target, admin)
            }
        }
        self.hide();
        None
    }

    // ---- Input ----

    fn edited(&mut self) {
        self.restart_caret();
        self.update_query();
        self.render();
    }

    pub fn char(&mut self, c: u16) {
        if self.view == View::Search && c >= 32 && c != 127 {
            self.edit.insert(&[c]);
            self.edited();
        }
    }

    fn select(&mut self, by: isize) {
        let n = self.items.len() as isize;
        if n == 0 {
            return;
        }
        let at = self.sel as isize + by;
        // Single steps wrap around; page jumps stop at the ends.
        self.sel = if by.abs() == 1 { at.rem_euclid(n) } else { at.clamp(0, n - 1) } as usize;
        self.confirm = false;
        self.reveal_selection();
        self.render();
    }

    pub fn key(&mut self, vk: u16) -> Option<Act> {
        if self.view == View::Settings {
            return self.settings_key(vk);
        }
        let (ctrl, shift) = (sys::down(VK_CONTROL), sys::down(VK_SHIFT));
        let key = VIRTUAL_KEY(vk);
        match key {
            VK_ESCAPE if self.edit.text.is_empty() => self.hide(),
            VK_ESCAPE => {
                self.edit.clear();
                self.edited();
            }
            VK_RETURN => {
                return self.activate(match (ctrl, shift) {
                    (true, true) => Do::Admin,
                    (true, false) => Do::Reveal,
                    _ => Do::Open,
                });
            }
            VK_APPS => {
                let row = self.rows.iter().find(|r| matches!(r.2, Row::Item(i) if i == self.sel))?;
                let y = self.list_top() + row.0 + row.1 - self.scroll;
                return Some(Act::Context(self.items.get(self.sel)?.clone(), 60.0, y));
            }
            VK_DOWN => self.select(1),
            VK_UP => self.select(-1),
            VK_TAB => self.select(if shift { -1 } else { 1 }),
            VK_NEXT => self.select(5),
            VK_PRIOR => self.select(-5),
            VK_BACK | VK_DELETE => {
                self.edit.delete(key == VK_DELETE, ctrl);
                self.edited();
            }
            VK_LEFT | VK_RIGHT | VK_HOME | VK_END => {
                match key {
                    VK_HOME => self.edit.move_to(0, shift),
                    VK_END => self.edit.move_to(usize::MAX, shift),
                    _ => self.edit.arrow(key == VK_RIGHT, ctrl, shift),
                }
                self.restart_caret();
                self.render();
            }
            VK_A if ctrl => {
                self.edit.select_all();
                self.render();
            }
            VK_C | VK_X if ctrl => {
                let picked = self.edit.selected();
                if !picked.is_empty() {
                    sys::set_clipboard(self.hwnd, &picked);
                    if key == VK_X {
                        self.edit.delete(true, false);
                        self.edited();
                    }
                } else if let Some(i) = self.items.get(self.sel).filter(|_| key == VK_C) {
                    sys::set_clipboard(self.hwnd, i.path.as_ref().unwrap_or(&i.target));
                }
            }
            VK_V if ctrl => {
                if let Some(t) = sys::get_clipboard(self.hwnd) {
                    self.edit.insert(&t);
                    self.edited();
                }
            }
            VK_OEM_COMMA if ctrl => self.open_view(View::Settings),
            _ => {}
        }
        None
    }

    fn text_rect(&self) -> Rect {
        rect(TEXT_X, 0.0, GEAR.x - TEXT_X - 12.0, BAR)
    }
    fn notice_rect(&self) -> Option<Rect> {
        self.notice.as_ref().map(|_| rect(PAD, BAR, WIDTH - PAD * 2.0, NOTICE))
    }
    pub fn over_text(&self) -> bool {
        self.view == View::Search && self.text_rect().has(self.mouse.0, self.mouse.1)
    }

    fn item_at(&self, x: f32, y: f32) -> Option<usize> {
        let area = rect(PAD, self.list_top(), WIDTH - PAD * 2.0, self.view_h());
        if !area.has(x, y) || self.over_bar(x, y) {
            return None;
        }
        let y = y - area.y + self.motion.now.scroll;
        self.rows.iter().find_map(|(top, h, r)| match r {
            Row::Item(i) if y >= *top && y < top + h => Some(*i),
            _ => None,
        })
    }

    fn text_index(&self, x: f32) -> usize {
        self.gfx.index_at(&self.edit.text, x - TEXT_X + self.edit_scroll, Font::Input)
    }

    pub fn mouse_move(&mut self, x: f32, y: f32) {
        self.mouse = (x, y);
        if let Some(grab) = self.dragging {
            self.drag_to(y - grab);
        } else if self.selecting {
            let at = self.text_index(x);
            self.edit.move_to(at, true);
        }
        self.render();
    }

    pub fn mouse_leave(&mut self) {
        // A drag carries on outside the window.
        if self.dragging.is_none() && !self.selecting {
            self.mouse_move(-1.0, -1.0);
        }
    }

    /// The scrollbar in view: its track, and the content and thumb heights.
    fn bar(&self) -> Option<(Rect, f32, f32)> {
        let (area, content) = if self.view == View::Settings {
            let a = self.settings_view();
            (rect(WIDTH - GRAB, a.y, GRAB, a.h), settings::content_height())
        } else {
            (rect(WIDTH - GRAB, self.list_top(), GRAB, self.view_h()), self.list_h)
        };
        (content > area.h + 1.0).then(|| (area, content, (area.h * area.h / content).max(28.0)))
    }
    fn over_bar(&self, x: f32, y: f32) -> bool {
        self.bar().is_some_and(|b| b.0.has(x, y))
    }
    fn thumb(&self) -> Option<Rect> {
        let (track, content, h) = self.bar()?;
        let at = if self.view == View::Settings { self.motion.now.set_scroll } else { self.motion.now.scroll };
        let y = track.y + (track.h - h) * (at / (content - track.h)).clamp(0.0, 1.0);
        Some(rect(track.x, y, track.w, h))
    }

    /// Scrolls so the thumb's top sits at `top`, following the pointer exactly.
    fn drag_to(&mut self, top: f32) {
        let Some((track, content, h)) = self.bar() else { return };
        let at = ((top - track.y) / (track.h - h)).clamp(0.0, 1.0) * (content - track.h);
        if self.view == View::Settings {
            self.set_scroll = at;
            self.motion.now.set_scroll = at;
        } else {
            self.scroll = at;
            self.motion.now.scroll = at;
        }
    }

    pub fn capture_lost(&mut self) {
        self.selecting = false;
        self.dragging = None;
        self.render();
    }

    pub fn mouse_down(&mut self, x: f32, y: f32) {
        self.mouse = (x, y);
        self.pressed = true;
        if self.over_bar(x, y) {
            let Some(thumb) = self.thumb() else { return };
            // Pressing the track jumps there, then drags from the middle.
            let grab = if thumb.has(x, y) { y - thumb.y } else { thumb.h / 2.0 };
            self.dragging = Some(grab);
            self.drag_to(y - grab);
            unsafe { SetCapture(self.hwnd) };
            self.render();
            return;
        }
        if self.view == View::Search && self.text_rect().has(x, y) {
            let at = self.text_index(x);
            self.edit.move_to(at, sys::down(VK_SHIFT));
            self.selecting = true;
            unsafe { SetCapture(self.hwnd) };
            self.restart_caret();
            self.render();
        }
    }

    pub fn mouse_up(&mut self, x: f32, y: f32) -> Option<Act> {
        // A press that closed a menu must not also open what was underneath.
        if !std::mem::take(&mut self.pressed) {
            return None;
        }
        if self.selecting || self.dragging.is_some() {
            self.selecting = false;
            self.dragging = None;
            unsafe {
                let _ = ReleaseCapture();
            }
            self.render();
            return None;
        }
        if self.view == View::Settings {
            return self.settings_click(x, y);
        }
        if GEAR.has(x, y) || self.notice_rect().is_some_and(|r| r.has(x, y)) {
            self.open_view(View::Settings);
        } else if let Some(i) = self.item_at(x, y) {
            if i != self.sel {
                self.confirm = false;
                self.sel = i;
            }
            return self.activate(Do::Open);
        }
        None
    }

    pub fn right_click(&mut self, x: f32, y: f32) -> Option<Act> {
        if self.view != View::Search || self.selecting || self.dragging.is_some() {
            return None;
        }
        let i = self.item_at(x, y)?;
        self.confirm = false;
        self.sel = i;
        self.render();
        Some(Act::Context(self.items[i].clone(), x, y))
    }

    pub fn wheel(&mut self, delta: f32) {
        let move_by = -delta / 120.0 * ROW * 1.5;
        if self.view == View::Settings {
            let max = (settings::content_height() - self.settings_view().h).max(0.0);
            self.set_scroll = (self.set_scroll + move_by).clamp(0.0, max);
        } else {
            self.scroll = (self.scroll + move_by).clamp(0.0, (self.list_h - self.view_h()).max(0.0));
        }
        self.render();
    }

    /// Caret position in window pixels, for input-method popups.
    pub fn caret_point(&self) -> POINT {
        let x = TEXT_X + self.gfx.caret_x(&self.edit.text, self.edit.caret, Font::Input) - self.edit_scroll;
        POINT { x: (x * self.scale) as i32, y: (17.0 * self.scale) as i32 }
    }

    // ---- Drawing ----

    pub fn hot(&self, r: Rect) -> bool {
        r.has(self.mouse.0, self.mouse.1)
    }

    pub fn icon_button(&self, r: Rect, glyph: char) {
        if self.hot(r) {
            self.gfx.fill(r, 4.0, self.theme.selected);
        }
        self.gfx.icon(glyph, r, Font::Icon, self.theme.text2);
    }

    /// Thin at rest, wider under the pointer, like Windows 11's own.
    pub fn draw_scrollbar(&self) {
        if let Some(t) = self.thumb() {
            let live = self.dragging.is_some() || self.over_bar(self.mouse.0, self.mouse.1);
            let w = if live { 6.0 } else { 3.0 };
            let ink = if live { self.theme.text2 } else { self.theme.text3 };
            self.gfx.fill(rect(WIDTH - 4.0 - w, t.y + 2.0, w, t.h - 4.0), w / 2.0, ink);
        }
    }

    fn draw_search(&mut self) {
        let box_r = self.text_rect();
        let caret = self.gfx.caret_x(&self.edit.text, self.edit.caret, Font::Input);
        // Keep the caret in sight when the text is longer than the box.
        self.edit_scroll = self.edit_scroll.min(caret).max(caret - box_r.w + 2.0).max(0.0);

        let (g, t) = (&self.gfx, &self.theme);
        g.icon('\u{E721}', rect(18.0, 0.0, 24.0, BAR), Font::IconLarge, t.text2);
        self.icon_button(GEAR, '\u{E713}');
        if self.edit.text.is_empty() {
            g.text("Spotlight Search", box_r, Font::Input, Align::Left, t.text3);
        }
        g.clip(box_r);
        let x0 = box_r.x - self.edit_scroll;
        let sel = self.edit.selection();
        if !sel.is_empty() {
            let a = g.caret_x(&self.edit.text, sel.start, Font::Input);
            let b = g.caret_x(&self.edit.text, sel.end, Font::Input);
            g.fill(rect(x0 + a, 17.0, b - a, 26.0), 2.0, t.accent & 0x00FFFFFF | 0x60000000);
        }
        g.text16(&self.edit.text, rect(x0, 0.0, 1e5, BAR - 1.0), Font::Input, Align::Left, t.text);
        if self.caret_on {
            let x = ((x0 + caret) * self.scale).round() / self.scale;
            g.fill(rect(x, 18.0, 1.5, 24.0), 0.0, t.text);
        }
        g.unclip();

        if let (Some(r), Some(text)) = (self.notice_rect(), &self.notice) {
            let r = r.inset(2.0, 2.0);
            g.fill(r, 4.0, if self.hot(r) { t.selected } else { t.card });
            g.stroke(r, 4.0, t.control_stroke);
            g.icon('\u{E946}', rect(r.x + 8.0, r.y, 24.0, r.h), Font::Icon, t.accent);
            g.text(text, rect(r.x + 40.0, r.y, r.w - 130.0, r.h), Font::Body, Align::Left, t.text);
            g.text("Change", rect(r.x + r.w - 90.0, r.y, 78.0, r.h), Font::Body, Align::Right, t.accent);
        }
        if self.rows.is_empty() {
            return;
        }

        g.fill(rect(0.0, self.list_top() - PAD, WIDTH, 1.0), 0.0, t.divider);
        let area = rect(PAD, self.list_top(), WIDTH - PAD * 2.0, self.view_h());
        let hover = self.item_at(self.mouse.0, self.mouse.1);
        let mut wanted = vec![];
        g.clip(area);
        let chosen = self.rows.iter().find(|r| matches!(r.2, Row::Item(i) if i == self.sel));
        if let Some((_, h, _)) = chosen {
            let r = rect(area.x, area.y + self.motion.now.sel_y - self.motion.now.scroll, area.w, *h);
            g.fill(r.inset(0.0, 1.0), 4.0, t.selected);
            g.fill(rect(r.x, r.y + r.h / 2.0 - 8.0, 3.0, 16.0), 1.5, t.accent);
        }
        for (y, h, row) in &self.rows {
            let r = rect(area.x, area.y + y - self.motion.now.scroll, area.w, *h);
            if r.y + r.h < area.y || r.y > area.y + area.h {
                continue;
            }
            match row {
                Row::Head(s) => {
                    let r = rect(r.x + 12.0, r.y + 3.0, r.w - 24.0, r.h - 3.0);
                    g.text(s, r, Font::CaptionStrong, Align::Left, t.text2);
                }
                Row::Item(i) => wanted.extend(self.draw_item(*i, r, hover == Some(*i))),
            }
        }
        g.unclip();
        self.draw_scrollbar();
        if self.cfg.hints {
            self.draw_footer(area.y + area.h + PAD);
        }

        let px = (ICON * self.scale).round() as u32;
        if px != self.icon_px {
            self.icon_px = px;
            self.icons.clear();
        }
        for (key, target) in wanted {
            // Marks the icon as on its way, so it is requested only once.
            self.icons.insert(key.clone(), None);
            let _ = self.jobs_tx.send(Job::Icon(key, target, px));
        }
    }

    /// Draws one result; returns the icon it still needs, if any.
    fn draw_item(&self, i: usize, r: Rect, hover: bool) -> Option<(String, String)> {
        let (g, t, item) = (&self.gfx, &self.theme, &self.items[i]);
        let selected = i == self.sel;
        let mut wanted = None;
        if hover && !selected {
            g.fill(r.inset(0.0, 1.0), 4.0, t.hover);
        }
        let icon = rect(r.x + 14.0, r.y + (r.h - ICON) / 2.0, ICON, ICON);
        match item.glyph {
            Some(c) => {
                g.fill(icon, 4.0, t.control);
                g.icon(c, icon, Font::Icon, t.text);
            }
            None => {
                let key = index::icon_key(item);
                match self.icons.get(&key) {
                    Some(Some(b)) => g.image(b, icon, self.scale),
                    Some(None) => {}
                    None => {
                        let target = if item.kind == Kind::Folder {
                            std::env::var("SystemRoot").unwrap_or_default()
                        } else {
                            item.target.clone()
                        };
                        wanted = Some((key, target));
                    }
                }
            }
        }
        let x = icon.x + ICON + 14.0;
        let w = r.x + r.w - x - 14.0;
        if item.kind == Kind::Answer {
            g.text(&item.sub, rect(x, r.y + 10.0, w, 18.0), Font::Caption, Align::Left, t.text2);
            g.text(&item.title, rect(x, r.y + 28.0, w, 38.0), Font::Answer, Align::Left, t.text);
            return wanted;
        }
        let warn = selected && self.confirm;
        let sub = if warn { "Unsaved work may be lost. Press Enter again to continue" } else { &item.sub };
        g.text(&item.title, rect(x, r.y + 5.0, w, 20.0), Font::Body, Align::Left, t.text);
        let ink = if !warn { t.text2 } else if t.dark { 0xFFFF99A4 } else { 0xFFC42B1C };
        g.text(sub, rect(x, r.y + 24.0, w, 17.0), Font::Caption, Align::Left, ink);
        wanted
    }

    fn draw_footer(&self, y: f32) {
        let (g, t) = (&self.gfx, &self.theme);
        g.fill(rect(0.0, y, WIDTH, FOOT), 0.0, if t.dark { 0x18000000 } else { 0x08000000 });
        g.fill(rect(0.0, y, WIDTH, 1.0), 0.0, t.divider);
        let Some(item) = self.items.get(self.sel) else { return };
        let main = match item.kind {
            Kind::Answer => "Copy",
            Kind::Command | Kind::Run => "Run",
            Kind::Web => "Search",
            _ => "Open",
        };
        let mut hints = vec![(main, "Enter")];
        if item.path.is_some() {
            hints.push(("Show in folder", "Ctrl+Enter"));
            hints.push(("Copy path", "Ctrl+C"));
        }
        if item.can_elevate() {
            hints.push(("Run as admin", "Ctrl+Shift+Enter"));
        }
        let mut x = 18.0;
        for (label, keys) in hints {
            let w = g.width(label, Font::Caption) + 1.0;
            g.text(label, rect(x, y, w, FOOT), Font::Caption, Align::Left, t.text2);
            x += w + 8.0;
            let w = g.width(keys, Font::Caption) + 12.0;
            let cap = rect(x, y + 10.0, w, 20.0);
            g.fill(cap, 3.0, t.control);
            g.stroke(cap, 3.0, t.control_stroke);
            g.text(keys, cap, Font::Caption, Align::Center, t.text2);
            x += w + 20.0;
        }
    }
}
