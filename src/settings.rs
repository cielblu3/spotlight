//! The settings page, laid out like the Windows 11 Settings app.

use crate::{
    app::{Act, App, View, WIDTH},
    config::{self, ANIMATIONS, BACKDROPS, ENGINES, RESULT_COUNTS, THEMES},
    menu::Entry,
    motion::mix,
    gfx::{Align, Font, Rect, rect},
    sys,
};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::*,
    Shell::{NIM_ADD, NIM_DELETE},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Set {
    Hotkey,
    Autostart,
    Tray,
    Remember,
    Service,
    Apps,
    Files,
    Contents,
    Folders,
    Calc,
    Units,
    Pages,
    Commands,
    Web,
    Engine,
    Theme,
    Backdrop,
    Animations,
    Opening,
    Results,
    Hints,
    Game,
    GameAllow,
    GameBlock,
    File,
}
pub const SET_COUNT: usize = Set::File as usize + 1;

enum Line {
    Group(&'static str),
    Item(Set, char, &'static str, &'static str),
}
use Line::*;

#[rustfmt::skip]
const LINES: &[Line] = &[
    Group("General"),
    Item(Set::Hotkey, '\u{E765}', "Shortcut", "Opens and closes Spotlight from anywhere"),
    Item(Set::Autostart, '\u{E7B5}', "Start with Windows", "Runs quietly in the background after you sign in"),
    Item(Set::Tray, '\u{E75B}', "Show tray icon", "When hidden, use the shortcut or run Spotlight again"),
    Item(Set::Remember, '\u{E81C}', "Remember last search", "Opens with what you typed last time, selected"),
    Item(Set::Service, '\u{E912}', "Run as a system service", "Starts for every user and restarts if it closes. Needs admin"),
    Group("What to search"),
    Item(Set::Apps, '\u{E71D}', "Apps", "Installed programs and Store apps"),
    Item(Set::Files, '\u{E8A5}', "Files and folders", "Uses the Windows Search index"),
    Item(Set::Contents, '\u{E8E4}', "Search inside files", "Also match text within documents"),
    Item(Set::Folders, '\u{E8F4}', "Extra folders", "Search places Windows doesn't index"),
    Item(Set::Calc, '\u{E8EF}', "Calculator", "Type a sum, such as 15% of 80"),
    Item(Set::Units, '\u{E8AB}', "Unit conversion", "Type 10 km to mi or 72 f to c"),
    Item(Set::Pages, '\u{E713}', "Windows Settings", "Jump straight to a settings page"),
    Item(Set::Commands, '\u{E756}', "System commands", "Lock, sleep, restart, empty the Recycle Bin"),
    Item(Set::Web, '\u{E774}', "Web search", "Offer to search the web for what you typed"),
    Item(Set::Engine, '\u{E721}', "Search engine", "Used for web search"),
    Group("Appearance"),
    Item(Set::Theme, '\u{E790}', "Theme", ""),
    Item(Set::Backdrop, '\u{E727}', "Window material", "Acrylic blurs what's behind, Mica tints from your wallpaper"),
    Item(Set::Animations, '\u{E916}', "Animations", "Smooth resizing, scrolling and selection"),
    Item(Set::Opening, '\u{E8A7}', "Opening animation", "Turn off to make Spotlight appear instantly"),
    Item(Set::Results, '\u{E8FD}', "Visible results", "How many rows show before scrolling"),
    Item(Set::Hints, '\u{E92E}', "Shortcut hints", "Show keyboard shortcuts below the results"),
    Group("Game mode"),
    Item(Set::Game, '\u{E7FC}', "Game mode", "Pause the shortcut while a full-screen game or app is in front"),
    Item(Set::GameAllow, '\u{E768}', "Keep the shortcut in", "Full-screen apps where it still opens Spotlight"),
    Item(Set::GameBlock, '\u{E769}', "Always pause in", "Games that run in a window"),
    Group("Advanced"),
    Item(Set::File, '\u{E8E5}', "Settings file", "Open the folder that holds your settings"),
];

const TOP: f32 = 56.0;
const CARD: f32 = 60.0;
const GAP: f32 = 4.0;
const GROUP: f32 = 40.0;
const BACK: Rect = rect(12.0, 10.0, 36.0, 36.0);

fn line_height(l: &Line) -> f32 {
    if matches!(l, Group(_)) { GROUP } else { CARD + GAP }
}
pub fn content_height() -> f32 {
    LINES.iter().map(line_height).sum::<f32>() + 12.0
}
fn entries() -> impl Iterator<Item = (f32, Set)> {
    let mut y = 0.0;
    LINES.iter().filter_map(move |l| {
        let at = y;
        y += line_height(l);
        if let Item(s, ..) = l { Some((at, *s)) } else { None }
    })
}

enum Control {
    Toggle(bool),
    Choice(String),
    Button(String),
}

impl App {
    pub fn settings_view(&self) -> Rect {
        rect(16.0, TOP, WIDTH - 32.0, self.settings_height() - TOP)
    }

    fn flag(&mut self, s: Set) -> Option<&mut bool> {
        Some(match s {
            Set::Tray => &mut self.cfg.tray,
            Set::Opening => &mut self.cfg.opening,
            Set::Hints => &mut self.cfg.hints,
            Set::Remember => &mut self.cfg.remember,
            Set::Apps => &mut self.cfg.apps,
            Set::Files => &mut self.cfg.files,
            Set::Contents => &mut self.cfg.contents,
            Set::Calc => &mut self.cfg.calc,
            Set::Units => &mut self.cfg.units,
            Set::Pages => &mut self.cfg.settings,
            Set::Commands => &mut self.cfg.commands,
            Set::Web => &mut self.cfg.web,
            Set::Game => &mut self.cfg.game_mode,
            _ => return None,
        })
    }

    fn control(&self, s: Set) -> Control {
        let c = &self.cfg;
        match s {
            Set::Hotkey if self.recording => Control::Button("Press keys…".into()),
            Set::Hotkey => Control::Button(c.hotkey.clone()),
            Set::Opening => Control::Toggle(c.opening),
            Set::Tray => Control::Toggle(c.tray),
            Set::Autostart => Control::Toggle(self.autostart),
            Set::Service => Control::Toggle(self.service),
            Set::Hints => Control::Toggle(c.hints),
            Set::Remember => Control::Toggle(c.remember),
            Set::Apps => Control::Toggle(c.apps),
            Set::Files => Control::Toggle(c.files),
            Set::Contents => Control::Toggle(c.contents),
            Set::Calc => Control::Toggle(c.calc),
            Set::Units => Control::Toggle(c.units),
            Set::Pages => Control::Toggle(c.settings),
            Set::Commands => Control::Toggle(c.commands),
            Set::Web => Control::Toggle(c.web),
            Set::Game => Control::Toggle(c.game_mode),
            Set::GameAllow => Control::Choice(count(c.game_allow.len(), "app")),
            Set::GameBlock => Control::Choice(count(c.game_block.len(), "app")),
            Set::Folders => Control::Choice(count(c.folders.len(), "folder")),
            Set::Engine => Control::Choice(c.engine_name().into()),
            Set::Theme => Control::Choice(THEMES[c.theme].into()),
            Set::Backdrop => Control::Choice(BACKDROPS[c.backdrop].into()),
            Set::Animations => Control::Choice(ANIMATIONS[c.animations].into()),
            Set::Results => Control::Choice(c.results.to_string()),
            Set::File => Control::Button("Open".into()),
        }
    }

    /// Where each switch should sit, for the animation.
    pub fn knob_targets(&self) -> [f32; SET_COUNT] {
        let mut k = [0.0; SET_COUNT];
        for (_, s) in entries() {
            if let Control::Toggle(true) = self.control(s) {
                k[s as usize] = 1.0;
            }
        }
        k
    }

    /// Menu labels for a choice, and which one is current.
    pub fn choices(&self, s: Set) -> (Vec<Entry>, Option<usize>) {
        let entry = |label: String, glyph| Entry { label, glyph, hint: "" };
        let own = |v: &[&str]| v.iter().map(|s| entry(s.to_string(), None)).collect();
        match s {
            Set::Engine => {
                (ENGINES.iter().map(|e| entry(e.0.into(), None)).collect(), ENGINES.iter().position(|e| e.1 == self.cfg.engine))
            }
            Set::Theme => (own(THEMES), Some(self.cfg.theme)),
            Set::Backdrop => (own(BACKDROPS), Some(self.cfg.backdrop)),
            Set::Animations => (own(ANIMATIONS), Some(self.cfg.animations)),
            Set::Results => (
                RESULT_COUNTS.iter().map(|n| entry(n.to_string(), None)).collect(),
                RESULT_COUNTS.iter().position(|n| *n == self.cfg.results),
            ),
            Set::Folders => {
                let remove = self.cfg.folders.iter().map(|f| entry(format!("Remove {f}"), Some('\u{E74D}')));
                let add = entry("Add folder…".into(), Some('\u{E710}'));
                (std::iter::once(add).chain(remove).collect(), None)
            }
            Set::GameAllow | Set::GameBlock => {
                let (adds, list) = self.game_adds(s);
                let add = adds.into_iter().map(|a| match a {
                    None => entry("Choose a program…".into(), Some('\u{E710}')),
                    Some(e) => entry(format!("Add {e} (last full-screen app)"), Some('\u{E710}')),
                });
                let remove = list.iter().map(|e| entry(format!("Remove {e}"), Some('\u{E74D}')));
                (add.chain(remove).collect(), None)
            }
            _ => (vec![], None),
        }
    }

    pub fn choose(&mut self, s: Set, i: usize) -> Option<Act> {
        match s {
            Set::Engine => self.cfg.engine = ENGINES[i].1.into(),
            Set::Theme => self.cfg.theme = i,
            Set::Backdrop => self.cfg.backdrop = i,
            Set::Animations => self.cfg.animations = i,
            Set::Results => self.cfg.results = RESULT_COUNTS[i],
            Set::Folders if i == 0 => return Some(Act::PickFolder),
            Set::Folders => {
                self.cfg.folders.remove(i - 1);
            }
            Set::GameAllow | Set::GameBlock => {
                let keep = s == Set::GameAllow;
                let (adds, _) = self.game_adds(s);
                match adds.get(i) {
                    Some(None) => return Some(Act::PickApp(keep)),
                    Some(Some(e)) => self.add_game_app(keep, e.clone()),
                    None => {
                        let list = if keep { &mut self.cfg.game_allow } else { &mut self.cfg.game_block };
                        list.remove(i - adds.len());
                    }
                }
            }
            _ => {}
        }
        self.saved();
        None
    }

    /// The "add" rows of a game mode list: the last program game mode paused
    /// for, when not listed yet, then a file picker (`None`).
    fn game_adds(&self, s: Set) -> (Vec<Option<String>>, &Vec<String>) {
        let list = if s == Set::GameAllow { &self.cfg.game_allow } else { &self.cfg.game_block };
        let mut adds = vec![];
        if let Some(e) = &self.game_seen
            && !list.contains(e)
        {
            adds.push(Some(e.clone()));
        }
        adds.push(None);
        (adds, list)
    }

    /// Adds a program to one game mode list and takes it out of the other.
    pub fn add_game_app(&mut self, keep: bool, exe: String) {
        let c = &mut self.cfg;
        let (to, other) = if keep { (&mut c.game_allow, &mut c.game_block) } else { (&mut c.game_block, &mut c.game_allow) };
        other.retain(|e| *e != exe);
        if !to.contains(&exe) {
            to.push(exe);
        }
    }

    pub fn saved(&mut self) {
        self.cfg.save();
        self.apply_theme();
        self.render();
    }

    fn press(&mut self, s: Set) -> Option<Act> {
        if let Some(f) = self.flag(s) {
            *f = !*f;
            if s == Set::Tray {
                crate::tray(self.hwnd, if self.cfg.tray { NIM_ADD } else { NIM_DELETE }, None);
            }
            if s == Set::Remember && !self.cfg.remember {
                // Turning it off also forgets what was kept.
                self.last.clear();
                config::save_last_search("");
            }
            self.saved();
            return None;
        }
        match s {
            Set::Service => return Some(Act::Service(!self.service)),
            Set::Autostart => {
                sys::set_autostart(!self.autostart);
                // Read it back: the switch shows what Windows actually stored.
                self.autostart = sys::autostart();
                self.render();
            }
            Set::Hotkey => {
                self.recording = true;
                self.hotkey_error = None;
                // Release ours, or pressing it would close the window.
                self.drop_hotkey();
                self.render();
            }
            Set::File => {
                self.cfg.save();
                sys::reveal(config::file().display().to_string());
                self.hide();
            }
            _ => return Some(Act::Menu(s)),
        }
        None
    }

    pub fn stop_recording(&mut self) {
        self.recording = false;
        self.register_hotkey();
        self.render();
    }

    /// A key arrived while the shortcut box is listening.
    pub fn record(&mut self, vk: u16) {
        let key = VIRTUAL_KEY(vk);
        if matches!(key, VK_CONTROL | VK_SHIFT | VK_MENU | VK_LWIN | VK_RWIN) {
            return;
        }
        let keys = sys::held_hotkey(vk);
        if key == VK_ESCAPE && keys.as_deref() == Some("Esc") {
            return self.stop_recording();
        }
        match keys.filter(|k| sys::parse_hotkey(k).is_some()) {
            None => self.hotkey_error = Some("Include Ctrl, Alt or Win".into()),
            Some(k) if self.try_hotkey(&k) => {
                self.cfg.hotkey = k;
                self.cfg.save();
                self.hotkey_error = None;
                self.stop_recording();
            }
            Some(k) => self.hotkey_error = Some(format!("{k} is already used by Windows or another app")),
        }
        self.render();
    }

    pub fn settings_key(&mut self, vk: u16) -> Option<Act> {
        let last = entries().count() - 1;
        match VIRTUAL_KEY(vk) {
            VK_ESCAPE | VK_BACK => self.open_view(View::Search),
            VK_DOWN => self.focus((self.set_sel + 1).min(last)),
            VK_UP => self.focus(self.set_sel.saturating_sub(1)),
            VK_TAB if sys::down(VK_SHIFT) => self.focus(self.set_sel.saturating_sub(1)),
            VK_TAB => self.focus((self.set_sel + 1).min(last)),
            VK_HOME => self.focus(0),
            VK_END => self.focus(last),
            VK_SPACE | VK_RETURN => return entries().nth(self.set_sel).and_then(|e| self.press(e.1)),
            _ => {}
        }
        None
    }

    fn focus(&mut self, i: usize) {
        self.set_sel = i;
        let view = self.settings_view().h;
        if let Some((y, _)) = entries().nth(i) {
            let top = if i == 0 { 0.0 } else { y - GROUP };
            self.set_scroll = self.set_scroll.min(top).max(y + CARD + 12.0 - view).max(0.0);
        }
        self.render();
    }

    pub fn settings_click(&mut self, x: f32, y: f32) -> Option<Act> {
        if self.recording {
            self.stop_recording();
            return None;
        }
        if BACK.has(x, y) {
            self.open_view(View::Search);
            return None;
        }
        let area = self.settings_view();
        if !area.has(x, y) {
            return None;
        }
        let at = y - area.y + self.motion.now.set_scroll;
        let (i, (_, s)) = entries().enumerate().find(|(_, (top, _))| at >= *top && at < top + CARD)?;
        self.set_sel = i;
        self.press(s)
    }

    /// Where a choice's menu should open, in window units.
    pub fn menu_anchor(&self, s: Set) -> (f32, f32) {
        let y = entries().find(|e| e.1 == s).map_or(0.0, |e| e.0);
        (WIDTH - 32.0, TOP + y - self.set_scroll + CARD - 12.0)
    }

    pub fn draw_settings(&self) {
        let (g, t) = (&self.gfx, &self.theme);
        self.icon_button(BACK, '\u{E72B}');
        g.text("Settings", rect(58.0, 10.0, 300.0, 36.0), Font::Title, Align::Left, t.text);
        let version = concat!("Spotlight ", env!("CARGO_PKG_VERSION"));
        g.text(version, rect(WIDTH - 220.0, 10.0, 200.0, 36.0), Font::Caption, Align::Right, t.text3);

        let area = self.settings_view();
        let inside = self.hot(area);
        g.clip(area);
        let mut y = area.y - self.motion.now.set_scroll;
        let mut n = 0;
        for line in LINES {
            match line {
                Group(name) => {
                    let r = rect(area.x + 2.0, y + 12.0, area.w, 24.0);
                    g.text(name, r, Font::Strong, Align::Left, t.text);
                }
                Item(s, glyph, title, about) => {
                    let r = rect(area.x, y, area.w - 8.0, CARD);
                    if r.y < area.y + area.h && r.y + r.h > area.y {
                        self.draw_card(r, *s, *glyph, title, about, n == self.set_sel, inside && self.hot(r));
                    }
                    n += 1;
                }
            }
            y += line_height(line);
        }
        g.unclip();
        self.draw_scrollbar();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_card(&self, r: Rect, s: Set, glyph: char, title: &str, about: &str, focus: bool, hover: bool) {
        let (g, t) = (&self.gfx, &self.theme);
        g.fill(r, 4.0, t.card);
        if hover {
            g.fill(r, 4.0, t.hover);
        }
        g.stroke(r, 4.0, t.card_stroke);
        if focus {
            g.fill(rect(r.x, r.y + r.h / 2.0 - 8.0, 3.0, 16.0), 1.5, t.accent);
        }
        g.icon(glyph, rect(r.x + 14.0, r.y, 28.0, r.h), Font::IconLarge, t.text);
        let error = self.hotkey_error.as_deref().filter(|_| s == Set::Hotkey);
        let about = error.unwrap_or(about);
        let ink = if error.is_none() { t.text2 } else if t.dark { 0xFFFF99A4 } else { 0xFFC42B1C };
        let w = r.w - 60.0 - 200.0;
        if about.is_empty() {
            g.text(title, rect(r.x + 58.0, r.y, w, r.h), Font::Body, Align::Left, t.text);
        } else {
            g.text(title, rect(r.x + 58.0, r.y + 11.0, w, 20.0), Font::Body, Align::Left, t.text);
            g.text(about, rect(r.x + 58.0, r.y + 31.0, w, 17.0), Font::Caption, Align::Left, ink);
        }
        let right = r.x + r.w - 16.0;
        match self.control(s) {
            Control::Toggle(on) => {
                let pill = rect(right - 40.0, r.y + (r.h - 20.0) / 2.0, 40.0, 20.0);
                g.text(if on { "On" } else { "Off" }, rect(pill.x - 52.0, r.y, 40.0, r.h), Font::Body, Align::Right, t.text);
                let at = self.motion.now.knobs[s as usize];
                g.fill(pill, 10.0, mix(t.control, t.accent, at));
                g.stroke(pill, 9.5, mix(t.text3, t.accent, at));
                let knob = rect(pill.x + 4.0 + 20.0 * at, pill.y + 4.0, 12.0, 12.0);
                g.fill(knob, 6.0, mix(t.text2, t.on_accent, at));
            }
            Control::Choice(label) => {
                let w = g.width(&label, Font::Body) + 46.0;
                let b = rect(right - w, r.y + (r.h - 32.0) / 2.0, w, 32.0);
                g.fill(b, 4.0, t.control);
                g.stroke(b, 4.0, t.control_stroke);
                g.text(&label, rect(b.x + 12.0, b.y, w - 40.0, b.h), Font::Body, Align::Left, t.text);
                g.icon('\u{E70D}', rect(b.x + w - 28.0, b.y, 18.0, b.h), Font::IconSmall, t.text2);
            }
            Control::Button(label) => {
                let w = g.width(&label, Font::Body) + 26.0;
                let b = rect(right - w, r.y + (r.h - 32.0) / 2.0, w, 32.0);
                let live = s == Set::Hotkey && self.recording;
                g.fill(b, 4.0, if live { t.accent } else { t.control });
                g.stroke(b, 4.0, t.control_stroke);
                g.text(&label, b, Font::Body, Align::Center, if live { t.on_accent } else { t.text });
            }
        }
    }
}

fn count(n: usize, what: &str) -> String {
    match n {
        0 => "None".into(),
        1 => format!("1 {what}"),
        n => format!("{n} {what}s"),
    }
}
