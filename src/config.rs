//! Settings and usage counts, kept as plain text in %APPDATA%\Spotlight.

use std::{collections::HashMap, fs, path::PathBuf};

pub const ENGINES: &[(&str, &str)] = &[
    ("Google", "https://www.google.com/search?q={q}"),
    ("Bing", "https://www.bing.com/search?q={q}"),
    ("DuckDuckGo", "https://duckduckgo.com/?q={q}"),
    ("Brave", "https://search.brave.com/search?q={q}"),
];
pub const THEMES: &[&str] = &["Use system setting", "Light", "Dark"];
pub const BACKDROPS: &[&str] = &["Mica", "Mica Alt", "Acrylic", "Solid"];
pub const ANIMATIONS: &[&str] = &["On", "Use system setting", "Off"];
pub const RESULT_COUNTS: &[usize] = &[5, 6, 7, 8, 9, 10];

#[derive(Clone)]
pub struct Config {
    pub hotkey: String,
    pub apps: bool,
    pub files: bool,
    pub contents: bool,
    pub calc: bool,
    pub units: bool,
    pub settings: bool,
    pub commands: bool,
    pub web: bool,
    /// Search address; `{q}` is replaced by the query.
    pub engine: String,
    pub theme: usize,
    pub backdrop: usize,
    pub animations: usize,
    pub results: usize,
    pub tray: bool,
    pub opening: bool,
    pub folders: Vec<String>,
    /// Pause the shortcut while a full-screen game or app is in front.
    pub game_mode: bool,
    /// Full-screen programs (file names) where the shortcut still works.
    pub game_allow: Vec<String>,
    /// Programs where the shortcut is always paused, even in a window.
    pub game_block: Vec<String>,
    /// Show the shortcut hints along the bottom of the results.
    pub hints: bool,
    /// Bring back the last search when Spotlight opens.
    pub remember: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            hotkey: "Alt+Space".into(),
            apps: true,
            files: true,
            contents: false,
            calc: true,
            units: true,
            settings: true,
            commands: true,
            web: true,
            engine: ENGINES[0].1.into(),
            theme: 0,
            backdrop: 0,
            animations: 0,
            results: 7,
            tray: true,
            opening: true,
            folders: vec![],
            game_mode: true,
            game_allow: vec![],
            game_block: vec![],
            hints: true,
            remember: false,
        }
    }
}

pub fn dir() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_else(|| ".".into())).join("Spotlight")
}
pub fn file() -> PathBuf {
    dir().join("config.ini")
}

impl Config {
    pub fn load() -> Self {
        Self::parse(&fs::read_to_string(file()).unwrap_or_default())
    }

    fn parse(text: &str) -> Self {
        let mut c = Config::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let flag = v.eq_ignore_ascii_case("true") || v == "1";
            let index = |names: &[&str]| names.iter().position(|n| n.eq_ignore_ascii_case(v)).unwrap_or(0);
            match k {
                "hotkey" => c.hotkey = v.into(),
                "apps" => c.apps = flag,
                "files" => c.files = flag,
                "file_contents" => c.contents = flag,
                "calculator" => c.calc = flag,
                "units" => c.units = flag,
                "windows_settings" => c.settings = flag,
                "commands" => c.commands = flag,
                "web" => c.web = flag,
                "web_url" if v.contains("{q}") => c.engine = v.into(),
                "theme" => c.theme = index(THEMES),
                "backdrop" => c.backdrop = index(BACKDROPS),
                "animations" => c.animations = index(ANIMATIONS),
                "results" => c.results = v.parse().unwrap_or(7).clamp(3, 12),
                "tray_icon" => c.tray = flag,
                "opening_animation" => c.opening = flag,
                "folder" if !v.is_empty() => c.folders.push(v.into()),
                "game_mode" => c.game_mode = flag,
                "shortcut_hints" => c.hints = flag,
                "remember_search" => c.remember = flag,
                "game_mode_allow" if !v.is_empty() => c.game_allow.push(v.to_lowercase()),
                "game_mode_always" if !v.is_empty() => c.game_block.push(v.to_lowercase()),
                _ => {}
            }
        }
        c
    }

    fn to_text(&self) -> String {
        let mut s = format!(
            "# Spotlight settings. Quit Spotlight before editing by hand.\nhotkey={}\napps={}\nfiles={}\nfile_contents={}\ncalculator={}\nunits={}\nwindows_settings={}\ncommands={}\nweb={}\nweb_url={}\ntheme={}\nbackdrop={}\nanimations={}\nresults={}\ntray_icon={}\nopening_animation={}\ngame_mode={}\nshortcut_hints={}\nremember_search={}\n",
            self.hotkey, self.apps, self.files, self.contents, self.calc, self.units, self.settings,
            self.commands, self.web, self.engine, THEMES[self.theme], BACKDROPS[self.backdrop], ANIMATIONS[self.animations], self.results, self.tray, self.opening, self.game_mode,
            self.hints, self.remember
        );
        for f in &self.folders {
            s += &format!("folder={f}\n");
        }
        for e in &self.game_allow {
            s += &format!("game_mode_allow={e}\n");
        }
        for e in &self.game_block {
            s += &format!("game_mode_always={e}\n");
        }
        s
    }

    pub fn save(&self) {
        write(&file(), &self.to_text());
    }

    pub fn engine_name(&self) -> &str {
        ENGINES.iter().find(|e| e.1 == self.engine).map_or("Custom", |e| e.0)
    }
}

/// Replace in one step so a crash can't leave a half-written file.
fn write(path: &PathBuf, text: &str) {
    let _ = fs::create_dir_all(dir());
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, text).is_ok() {
        let _ = fs::rename(tmp, path);
    }
}

/// The last search, kept for "Remember last search".
pub fn last_search() -> String {
    fs::read_to_string(dir().join("last_search.txt")).unwrap_or_default().trim_end_matches(['\r', '\n']).to_string()
}
pub fn save_last_search(text: &str) {
    if last_search() != text {
        write(&dir().join("last_search.txt"), text);
    }
}

/// How often each result was opened; used to rank favourites first.
#[derive(Default)]
pub struct Usage(HashMap<String, u32>);

impl Usage {
    pub fn load() -> Self {
        let text = fs::read_to_string(dir().join("usage.txt")).unwrap_or_default();
        Usage(
            text.lines()
                .filter_map(|l| l.split_once('\t'))
                .filter_map(|(n, k)| Some((k.to_string(), n.parse().ok()?)))
                .collect(),
        )
    }
    pub fn boost(&self, key: &str) -> i32 {
        let n = self.0.get(key).copied().unwrap_or(0);
        // Grows quickly at first, then levels off.
        (n.saturating_add(1).ilog2() as i32).min(6) * 20
    }
    pub fn bump(&mut self, key: &str) {
        let n = self.0.entry(key.into()).or_default();
        *n = n.saturating_add(1);
        if self.0.len() > 500 {
            self.0.retain(|_, n| *n > 1);
        }
        let text: String = self.0.iter().map(|(k, n)| format!("{n}\t{k}\n")).collect();
        write(&dir().join("usage.txt"), &text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        let c = Config {
            hotkey: "Ctrl+Shift+K".into(),
            files: false,
            contents: true,
            theme: 2,
            backdrop: 1,
            animations: 2,
            results: 9,
            tray: false,
            opening: false,
            folders: vec!["D:\\a=b".into(), "E:\\".into()],
            game_mode: false,
            game_allow: vec!["chrome.exe".into()],
            game_block: vec!["steam.exe".into(), "game.exe".into()],
            hints: false,
            remember: true,
            ..Default::default()
        };
        let d = Config::parse(&c.to_text());
        assert_eq!(c.to_text(), d.to_text());
        assert_eq!(d.folders, c.folders);
        assert_eq!((d.game_mode, d.game_allow, d.game_block), (c.game_mode, c.game_allow, c.game_block));
        assert_eq!((d.hints, d.remember), (false, true));
    }
    #[test]
    fn bad_input_keeps_defaults() {
        let c = Config::parse("junk\nresults=999\ntheme=purple\nweb_url=nope\n=\n");
        assert_eq!((c.results, c.theme, c.engine_name()), (12, 0, "Google"));
        // Settings saved by older versions turn game mode on.
        assert!(c.game_mode);
        assert!(c.hints && !c.remember);
    }
}
