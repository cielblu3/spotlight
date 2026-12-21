# Spotlight for Windows

A small, native launcher for Windows 11, written in Rust with plain Win32 and Direct2D.

Download `Spotlight-Setup-1.5.0.exe` from the [latest release](https://github.com/cielblu3/spotlight/releases/latest) and run it to install Spotlight for every user of the PC (needs an administrator), or run `Spotlight.exe` from the same release directly without installing. Then press **Alt+Space**. If another app owns that shortcut, Spotlight picks a spare one and tells you.

| Type | Get |
| --- | --- |
| `note`, `vsc` | Apps, by name, initials or .exe name |
| `report` | Files and folders from the Windows Search index |
| `15% of 80`, `sqrt(2)*3` | Calculator (Enter copies the answer) |
| `10 km to mi`, `72 f to c` | Unit conversion |
| `bluetooth` | Windows Settings pages |
| `lock`, `restart` | System commands |
| `github.com`, `C:\Windows`, `~\Documents` | Open an address or folder |
| `> ipconfig` | Run in Command Prompt |

Keys: Enter opens, Ctrl+Enter shows in folder, Ctrl+Shift+Enter runs as admin, Ctrl+C copies the path, right-click shows every action, Ctrl+, opens settings.

**Game mode** (on by default): while a full-screen game or app is in front, Spotlight lets go of its shortcut so the keys reach the game. Turn it off, or list apps where the shortcut should keep working (or always pause, for games in a window), under Settings > Game mode. The tray menu also has a Game mode switch.

**System service** (optional, in Setup or Settings > General): a Windows service starts Spotlight for every user who signs in and restarts it if it closes unexpectedly. Quitting from the tray is respected until the next sign-in. A service can't show windows itself, so it launches Spotlight in each user's own session, with that user's normal rights. Silent install: add `/SERVICE=1` or `/SERVICE=0`.

Settings also lets you hide the shortcut hints under the results, and remember the last search (it reopens selected, so typing replaces it).

Settings live in `%APPDATA%\Spotlight\config.ini`. To use another search engine, set `web_url` there, with `{q}` for the query.

## Build

`cargo test`, then `cargo build --release`, then `installer\build.ps1` for the installer (needs NSIS 3). Build output goes to `target\` and `dist\`, which are not checked in.

Silent install: `Spotlight-Setup-1.5.0.exe /S`. Settings are per user and are kept when you uninstall.

## License

MIT. See [LICENSE](LICENSE).
