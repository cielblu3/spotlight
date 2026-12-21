//! Result model, fuzzy matching, and the instant (in-memory) sources.

use crate::{
    calc,
    config::{Config, Usage},
};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    App,
    File,
    Folder,
    Setting,
    Command,
    Answer,
    Web,
    Link,
    Run,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub kind: Kind,
    pub title: String,
    pub sub: String,
    /// What opening acts on: shell path, URI, command id or text to copy.
    pub target: String,
    /// A real file on disk, when there is one to reveal.
    pub path: Option<String>,
    /// Fluent icon glyph; `None` means ask the shell for the real icon.
    pub glyph: Option<char>,
    pub score: i32,
}

impl Item {
    /// Whether "Run as administrator" means anything for this result.
    pub fn can_elevate(&self) -> bool {
        let program = |p: &str| {
            let ext = std::path::Path::new(p).extension().unwrap_or_default().to_string_lossy().to_lowercase();
            matches!(ext.as_str(), "exe" | "bat" | "cmd")
        };
        match self.kind {
            // Shortcuts to documents and web pages can't be elevated; Store apps have no path.
            Kind::App => self.path.as_deref().is_none_or(|p| program(p) || p.to_lowercase().ends_with(".msc")),
            Kind::File => program(&self.target),
            _ => false,
        }
    }
}

pub struct App {
    pub name: String,
    pub id: String,
    /// Executable behind the shortcut.
    pub exe: Option<String>,
}

/// Higher is better; `None` is no match. `q` must be lower case.
pub fn score(q: &str, name: &str) -> Option<i32> {
    let n = name.to_lowercase();
    let (ql, nl) = (q.chars().count() as i32, n.chars().count() as i32);
    if ql == 0 {
        return None;
    }
    let short = (nl - ql).min(60); // prefer tighter matches
    if n == q {
        return Some(1000);
    }
    if n.starts_with(q) {
        return Some(900 - short);
    }
    let boundary = |c: char| !c.is_alphanumeric();
    if n.match_indices(q).any(|(i, _)| n[..i].ends_with(boundary)) {
        return Some(800 - short);
    }
    let words: Vec<&str> = n.split(boundary).filter(|w| !w.is_empty()).collect();
    if q.contains(' ') && q.split_whitespace().all(|t| words.iter().any(|w| w.starts_with(t))) {
        return Some(760 - short);
    }
    if ql >= 2 {
        let initials: String = words.iter().filter_map(|w| w.chars().next()).collect();
        // Also treat capitals as word starts: "PowerPoint" answers to "pp".
        let caps: String = name.chars().filter(|c| c.is_uppercase()).flat_map(char::to_lowercase).collect();
        if initials.starts_with(q) || caps.starts_with(q) {
            return Some(740 - short);
        }
    }
    if n.contains(q) {
        return Some(600 - short);
    }
    if q.contains(' ') && q.split_whitespace().all(|t| n.contains(t)) {
        return Some(560 - short);
    }
    if ql >= 3 {
        // Letters in order, but only when they sit close together.
        let chars: Vec<char> = n.chars().collect();
        let mut best = None;
        for s in (0..chars.len()).filter(|&s| q.starts_with(chars[s])) {
            let mut i = s;
            let ok = q.chars().all(|c| match chars[i..].iter().position(|x| *x == c) {
                Some(p) => {
                    i += p + 1;
                    true
                }
                None => false,
            });
            let span = (i - s) as i32;
            if ok && span <= ql + ql / 2 + 1 {
                best = best.max(Some(400 - (span - ql) * 20 - short));
            }
        }
        return best;
    }
    None
}

/// (title, ms-settings page, extra search words)
#[rustfmt::skip]
const PAGES: &[(&str, &str, &str)] = &[
    ("Display", "display", "screen resolution brightness scale monitor hdr"),
    ("Night light", "nightlight", "blue light"),
    ("Sound", "sound", "audio volume speaker microphone"),
    ("Notifications", "notifications", "alerts do not disturb"),
    ("Focus", "quiethours", "do not disturb"),
    ("Power & battery", "powersleep", "sleep energy"),
    ("Storage", "storagesense", "disk space cleanup"),
    ("Multitasking", "multitasking", "snap windows virtual desktops"),
    ("Activation", "activation", "license product key"),
    ("Troubleshoot", "troubleshoot", "fix problem"),
    ("Recovery", "recovery", "reset pc"),
    ("Clipboard", "clipboard", "history paste"),
    ("Remote Desktop", "remotedesktop", "rdp"),
    ("About this PC", "about", "system info specs version rename computer"),
    ("Bluetooth & devices", "bluetooth", "pair wireless"),
    ("Printers & scanners", "printers", "print"),
    ("Mouse", "mousetouchpad", "pointer cursor scroll"),
    ("Touchpad", "devices-touchpad", "gestures"),
    ("Typing", "typing", "keyboard autocorrect"),
    ("AutoPlay", "autoplay", "usb"),
    ("Network & internet", "network-status", "connection"),
    ("Wi-Fi", "network-wifi", "wifi wireless internet"),
    ("Ethernet", "network-ethernet", "lan cable"),
    ("VPN", "network-vpn", "private network"),
    ("Proxy", "network-proxy", ""),
    ("Mobile hotspot", "network-mobilehotspot", "tethering share"),
    ("Airplane mode", "network-airplanemode", "flight"),
    ("Background", "personalization-background", "wallpaper desktop"),
    ("Colors", "colors", "dark mode light mode accent transparency theme"),
    ("Lock screen", "lockscreen", ""),
    ("Themes", "themes", "desktop icons"),
    ("Fonts", "fonts", "typeface"),
    ("Start menu", "personalization-start", ""),
    ("Taskbar", "taskbar", "tray"),
    ("Installed apps", "appsfeatures", "uninstall remove programs"),
    ("Default apps", "defaultapps", "browser file association"),
    ("Optional features", "optionalfeatures", ""),
    ("Startup apps", "startupapps", "boot autostart"),
    ("Your info", "yourinfo", "account picture"),
    ("Email & accounts", "emailandaccounts", ""),
    ("Sign-in options", "signinoptions", "password pin fingerprint windows hello"),
    ("Family & other users", "otherusers", "add user"),
    ("Date & time", "dateandtime", "clock timezone"),
    ("Language & region", "regionlanguage", "locale input"),
    ("Gaming: Game Mode", "gaming-gamemode", ""),
    ("Accessibility: Text size", "easeofaccess-display", "bigger font"),
    ("Accessibility: Magnifier", "easeofaccess-magnifier", "zoom"),
    ("Accessibility: Contrast themes", "easeofaccess-highcontrast", "high contrast"),
    ("Accessibility: Keyboard", "easeofaccess-keyboard", "sticky keys"),
    ("Privacy & security", "privacy", "permissions"),
    ("Camera privacy", "privacy-webcam", "webcam"),
    ("Microphone privacy", "privacy-microphone", ""),
    ("Location privacy", "privacy-location", "gps"),
    ("Windows Security", "windowsdefender", "antivirus firewall defender virus"),
    ("Windows Update", "windowsupdate", "check for updates patch"),
    ("For developers", "developers", "developer mode"),
];

/// (title, command id, description, glyph, extra search words)
#[rustfmt::skip]
const COMMANDS: &[(&str, &str, &str, char, &str)] = &[
    ("Lock", "lock", "Lock this PC", '\u{E72E}', "screen"),
    ("Sleep", "sleep", "Put this PC to sleep", '\u{E708}', "suspend standby"),
    ("Sign out", "signout", "Sign out of Windows", '\u{F3B1}', "log out logoff"),
    ("Restart", "restart", "Restart this PC", '\u{E777}', "reboot"),
    ("Shut down", "shutdown", "Turn off this PC", '\u{E7E8}', "power off shutdown"),
    ("Empty Recycle Bin", "emptybin", "Windows will ask you to confirm", '\u{E74D}', "trash delete"),
    ("Open Recycle Bin", "bin", "Show deleted files", '\u{E74D}', "trash"),
    ("Spotlight settings", "prefs", "Change the shortcut, sources and appearance", '\u{E713}', "preferences options"),
    ("Quit Spotlight", "quit", "Close Spotlight completely", '\u{E7E8}', "exit"),
];

/// Commands that would end the session need a second Enter.
pub fn needs_confirm(id: &str) -> bool {
    matches!(id, "signout" | "restart" | "shutdown")
}

/// Title match, or a weaker match on the extra words.
fn with_words(q: &str, title: &str, words: &str) -> Option<i32> {
    let hit = || q.len() >= 3 && words.split(' ').any(|w| w.starts_with(q)) || q.len() >= 4 && words.contains(q);
    score(q, title).filter(|s| *s >= 500).or_else(|| hit().then_some(640))
}

pub fn disk_item(kind: Kind, path: String, score: i32) -> Item {
    let p = std::path::Path::new(&path);
    let title = p.file_name().map_or(path.clone(), |n| n.to_string_lossy().into_owned());
    let sub = p.parent().map_or(String::new(), |d| d.to_string_lossy().into_owned());
    Item { kind, title, sub, target: path.clone(), path: Some(path), glyph: None, score }
}

fn glyph_item(kind: Kind, title: &str, sub: &str, target: String, glyph: char, score: i32) -> Item {
    Item { kind, title: title.into(), sub: sub.into(), target, path: None, glyph: Some(glyph), score }
}

/// Everything that can be answered without touching the disk index.
pub fn instant(raw: &str, cfg: &Config, apps: &[App], usage: &Usage) -> Vec<Item> {
    let raw = raw.trim();
    let q = raw.to_lowercase();
    let mut out = vec![];
    if q.is_empty() {
        return out;
    }
    if let Some(cmd) = raw.strip_prefix('>') {
        let cmd = cmd.trim();
        if !cmd.is_empty() {
            out.push(glyph_item(Kind::Run, cmd, "Run in Command Prompt", cmd.into(), '\u{E756}', 2000));
        }
        return out;
    }
    let answer = cfg.units.then(|| calc::convert(raw)).flatten();
    if let Some(a) = answer.or_else(|| cfg.calc.then(|| calc::calc(raw)).flatten()) {
        out.push(glyph_item(Kind::Answer, &a.shown, &format!("{} =", a.expr), a.copy, '\u{E8EF}', 3000));
    }
    if let Some(i) = typed_path(raw) {
        out.push(i);
    } else if let Some(url) = typed_url(&q, raw) {
        out.push(glyph_item(Kind::Link, raw, "Open in your browser", url, '\u{E774}', 1500));
    }
    if cfg.apps {
        let mut found: Vec<Item> = apps
            .iter()
            .filter_map(|a| {
                let stem = a.exe.as_deref().and_then(|e| std::path::Path::new(e).file_stem()?.to_str());
                let by_exe = stem.and_then(|s| score(&q, s)).filter(|s| *s > 800).map(|s| s - 60);
                let target = format!("shell:AppsFolder\\{}", a.id);
                let mut s = score(&q, &a.name).max(by_exe)? + usage.boost(&target);
                if a.name.to_lowercase().contains("uninstall") && !q.starts_with("unin") {
                    s -= 400;
                }
                let (title, path) = (a.name.clone(), a.exe.clone());
                Some(Item { kind: Kind::App, title, sub: "App".into(), target, path, glyph: None, score: s })
            })
            .collect();
        found.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
        found.truncate(6);
        out.extend(found);
    }
    let mut add = |mut found: Vec<Item>| {
        found.sort_by_key(|i| -i.score);
        found.truncate(3);
        out.extend(found);
    };
    if cfg.settings {
        let pages = PAGES.iter().filter_map(|(title, page, words)| {
            let target = format!("ms-settings:{page}");
            let s = with_words(&q, title, words)? - 30 + usage.boost(&target);
            Some(glyph_item(Kind::Setting, title, "Windows Settings", target, '\u{E713}', s))
        });
        add(pages.collect());
    }
    // Settings and Quit stay reachable even with commands switched off.
    let commands = COMMANDS.iter().filter(|c| cfg.commands || matches!(c.1, "prefs" | "quit"));
    let commands = commands.filter_map(|(title, id, sub, glyph, words)| {
        Some(glyph_item(Kind::Command, title, sub, id.to_string(), *glyph, with_words(&q, title, words)? - 20))
    });
    add(commands.collect());
    if cfg.web {
        let url = cfg.engine.replace("{q}", &encode(raw));
        out.push(glyph_item(Kind::Web, raw, &format!("Search with {}", cfg.engine_name()), url, '\u{E721}', 0));
    }
    out
}

fn typed_path(raw: &str) -> Option<Item> {
    let b = raw.as_bytes();
    let drive = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/');
    // UNC paths are left out: checking one could stall on a slow network.
    let full = if drive {
        raw.replace('/', "\\")
    } else if let Some(rest) = raw.strip_prefix('~') {
        format!("{}{}", std::env::var("USERPROFILE").ok()?, rest.replace('/', "\\"))
    } else {
        return None;
    };
    let meta = std::fs::metadata(&full).ok()?;
    let kind = if meta.is_dir() { Kind::Folder } else { Kind::File };
    Some(disk_item(kind, full, 2000))
}

fn typed_url(q: &str, raw: &str) -> Option<String> {
    if q.contains(char::is_whitespace) {
        return None;
    }
    if q.starts_with("https://") || q.starts_with("http://") {
        return (q.len() > 8).then(|| raw.into());
    }
    let host = q.split(['/', '?', '#']).next()?;
    let host = host.split(':').next()?;
    let (name, tld) = host.rsplit_once('.')?;
    const TLDS: &[&str] = &[
        "com", "org", "net", "io", "dev", "app", "ai", "co", "gov", "edu", "uk", "de", "fr", "eu", "me", "tv", "info",
        "jp", "ca", "au", "us", "nl", "ch", "in", "br", "xyz", "gg",
    ];
    let valid = |c: char| c.is_alphanumeric() || c == '-' || c == '.';
    (!name.is_empty() && name.chars().all(valid) && TLDS.contains(&tld)).then(|| format!("https://{raw}"))
}

pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranking() {
        let order = ["code", "Code Writer", "Visual Studio Code", "Barcode", "unrelated"];
        let s: Vec<_> = order.iter().map(|n| score("code", n)).collect();
        assert!(s[0] > s[1] && s[1] > s[2] && s[2] > s[3] && s[3] > s[4], "{s:?}");
        assert_eq!(s[4], None);
        for (q, n) in [("vsc", "Visual Studio Code"), ("pp", "PowerPoint"), ("stud vis", "Visual Studio"), ("ntpad", "Notepad"), ("é", "Élan Café")] {
            assert!(score(q, n).is_some(), "{q}");
        }
        assert!(score("zzz", "Notepad").is_none());
    }
    #[test]
    fn elevation() {
        for (kind, path, want) in [
            (Kind::App, "C:\\a\\Tool.EXE", true),
            (Kind::App, "C:\\a\\services.msc", true),
            (Kind::App, "C:\\a\\manual.chm", false),
            (Kind::File, "C:\\a\\setup.exe", true),
            (Kind::File, "C:\\a\\run.bat", true),
            (Kind::File, "C:\\a\\notes.txt", false),
            (Kind::Folder, "C:\\a.exe", false),
        ] {
            assert_eq!(disk_item(kind, path.into(), 0).can_elevate(), want, "{path}");
        }
    }
    #[test]
    fn urls() {
        assert_eq!(typed_url("github.com/a", "github.com/a").unwrap(), "https://github.com/a");
        for q in ["notes.txt", "hello", ".com", "a b.com", "1.5", "https://"] {
            assert_eq!(typed_url(q, q), None, "{q}");
        }
        assert_eq!(encode("a b&c=é"), "a%20b%26c%3D%C3%A9");
    }
    #[test]
    fn toggles_are_respected() {
        let apps = [App { name: "Sound Recorder".into(), id: "x".into(), exe: None }];
        let mut c = Config::default();
        let kinds = |c: &Config, q: &str| {
            instant(q, c, &apps, &Usage::default()).iter().map(|i| i.kind).collect::<Vec<_>>()
        };
        assert_eq!(kinds(&c, "sound"), [Kind::App, Kind::Setting, Kind::Web]);
        c.apps = false;
        c.settings = false;
        c.web = false;
        assert!(kinds(&c, "sound").is_empty());
        assert_eq!(kinds(&c, "1+1"), [Kind::Answer]);
        c.calc = false;
        assert!(kinds(&c, "1+1").is_empty());
        assert_eq!(kinds(&c, "5 km to mi"), [Kind::Answer]);
        assert_eq!(kinds(&c, "> dir"), [Kind::Run]);
        assert_eq!(kinds(&c, "C:\\Windows"), [Kind::Folder]);
        c.commands = false;
        assert!(kinds(&c, "restart").is_empty());
        assert_eq!(kinds(&c, "quit"), [Kind::Command]);
    }
}
