//! Background sources: installed apps, the Windows Search index, and icons.

use crate::{
    calc,
    config::Config,
    search::{self, App, Item, Kind},
    sys::{self, wide},
};
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::SIZE,
        Graphics::Gdi::*,
        Storage::EnhancedStorage::PKEY_Link_TargetParsingPath,
        System::{Com::*, Search::*},
        UI::Shell::*,
    },
    core::{GUID, IUnknown, Interface, PCWSTR, Result, w},
};

/// Everything in the Start menu's "All apps", desktop and Store apps alike.
pub fn apps() -> Result<Vec<App>> {
    let mut out: Vec<App> = vec![];
    unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut one = [None];
            let mut n = 0;
            if items.Next(&mut one, Some(&mut n)).is_err() || n == 0 {
                break;
            }
            let Some(item) = one[0].take() else { break };
            let text = |kind| item.GetDisplayName(kind).map(sys::take_pwstr).unwrap_or_default();
            let (name, id) = (text(SIGDN_NORMALDISPLAY), text(SIGDN_PARENTRELATIVEPARSING));
            if name.is_empty() || id.is_empty() {
                continue;
            }
            let exe = item
                .cast::<IShellItem2>()
                .and_then(|i| i.GetString(&PKEY_Link_TargetParsingPath))
                .map(sys::take_pwstr)
                .ok()
                .filter(|p| p.contains(":\\"));
            out.push(App { name, id, exe });
        }
    }
    Ok(out)
}

const DBGUID_DEFAULT: GUID = GUID::from_u128(0xc8b521fb_5cf3_11ce_ade5_00aa0044773d);
const COLS: usize = 2;
const CHARS: usize = 1024;

#[repr(C)]
struct Cell {
    status: u32,
    len: usize,
    text: [u16; CHARS],
}

/// A live connection to the Windows Search index (OLE DB, no extra libraries).
pub struct Index(IDBCreateCommand);

impl Index {
    pub fn open() -> Result<Self> {
        unsafe {
            let init: IDataInitialize = CoCreateInstance(&MSDAINITIALIZE, None, CLSCTX_INPROC_SERVER)?;
            let mut source: Option<IUnknown> = None;
            init.GetDataSource(
                None,
                CLSCTX_INPROC_SERVER.0,
                w!("Provider=Search.CollatorDSO;Extended Properties=\"Application=Windows\""),
                &IDBInitialize::IID,
                &mut source,
            )?;
            let source: IDBInitialize = source.ok_or_else(windows::core::Error::empty)?.cast()?;
            source.Initialize()?;
            let session = source.cast::<IDBCreateSession>()?.CreateSession(None, &IDBCreateCommand::IID)?;
            Ok(Index(session.cast()?))
        }
    }

    /// Runs a query whose columns are (path, item type).
    fn run(&self, sql: &str, max: usize) -> Result<Vec<(String, bool)>> {
        let mut out = vec![];
        unsafe {
            let cmd: ICommandText = self.0.CreateCommand(None, &ICommandText::IID)?.cast()?;
            cmd.SetCommandText(&DBGUID_DEFAULT, PCWSTR(wide(sql).as_ptr()))?;
            let mut rows: Option<IUnknown> = None;
            cmd.Execute(None, &IRowset::IID, None, None, Some(&mut rows))?;
            let Some(rows) = rows else { return Ok(out) };
            let rows: IRowset = rows.cast()?;
            let access: IAccessor = rows.cast()?;
            let bindings: [DBBINDING; COLS] = std::array::from_fn(|i| {
                let base = i * size_of::<Cell>();
                let mut b: DBBINDING = std::mem::zeroed();
                b.iOrdinal = i + 1;
                b.obValue = base + std::mem::offset_of!(Cell, text);
                b.obLength = base + std::mem::offset_of!(Cell, len);
                b.obStatus = base + std::mem::offset_of!(Cell, status);
                b.dwPart = (DBPART_VALUE.0 | DBPART_LENGTH.0 | DBPART_STATUS.0) as u32;
                b.dwMemOwner = DBMEMOWNER_CLIENTOWNED.0 as u32;
                b.cbMaxLen = CHARS * 2;
                b.wType = DBTYPE_WSTR.0 as u16;
                b
            });
            let mut acc = HACCESSOR::default();
            let size = size_of::<[Cell; COLS]>();
            access.CreateAccessor(DBACCESSOR_ROWDATA.0 as u32, COLS, bindings.as_ptr(), size, &mut acc, None)?;
            let mut buf: Box<[Cell; COLS]> = Box::new(std::mem::zeroed());
            let mut fail = None;
            while out.len() < max {
                // The slice length is the number of rows asked for; slot 0 receives
                // a provider-allocated array of row handles.
                let mut handles = [null_mut::<usize>(); 32];
                let mut got = 0usize;
                if let Err(e) = rows.GetNextRows(0, 0, &mut got, &mut handles) {
                    fail = Some(e);
                    break;
                }
                if got == 0 || handles[0].is_null() {
                    break;
                }
                for &row in std::slice::from_raw_parts(handles[0], got) {
                    if rows.GetData(row, acc, &mut *buf as *mut _ as *mut _).is_err() || buf[0].status != 0 {
                        continue;
                    }
                    let read = |c: &Cell| String::from_utf16_lossy(&c.text[..(c.len / 2).min(CHARS - 1)]);
                    let folder = buf[1].status == 0 && read(&buf[1]).eq_ignore_ascii_case("directory");
                    out.push((read(&buf[0]), folder));
                }
                let _ = rows.ReleaseRows(got, handles[0], null_mut(), null_mut(), null_mut());
                CoTaskMemFree(Some(handles[0] as _));
            }
            let _ = access.ReleaseAccessor(acc, None);
            match fail {
                Some(e) if out.is_empty() => Err(e),
                _ => Ok(out),
            }
        }
    }

    fn search(&self, q: &str, contents: bool) -> Result<Vec<(String, bool)>> {
        // Only letters, digits and . _ - survive, so nothing can break out of the SQL.
        let words: Vec<String> = q
            .split(|c: char| !(c.is_alphanumeric() || c == '.' || c == '_' || c == '-'))
            .filter(|w| w.chars().any(char::is_alphanumeric))
            .map(String::from)
            .collect();
        if words.is_empty() {
            return Ok(vec![]);
        }
        let sql = |cond: String| {
            format!(
                "SELECT TOP 60 System.ItemPathDisplay, System.ItemType FROM SystemIndex \
                 WHERE scope='file:' AND {cond} ORDER BY System.DateModified DESC"
            )
        };
        let prefix = words.iter().map(|w| format!("\"{w}*\"")).collect::<Vec<_>>().join(" AND ");
        let mut out = self.run(&sql(format!("CONTAINS(System.FileName, '{prefix}')")), 60)?;
        let long = q.chars().count() >= 3;
        if out.len() < 10 && long {
            // Prefix search misses the middle of words ("port" in "Report").
            // LIKE treats _ as a wildcard, so bracket it.
            let like = |w: &String| format!("System.FileName LIKE '%{}%'", w.replace('_', "[_]"));
            let cond = words.iter().map(like).collect::<Vec<_>>().join(" AND ");
            out.extend(self.run(&sql(cond), 60)?);
        }
        if contents && long {
            out.extend(self.run(&sql(format!("CONTAINS(*, '{prefix}')")), 60)?);
        }
        Ok(out)
    }
}

/// Plain directory walk for folders the index doesn't cover.
fn walk(roots: Vec<PathBuf>, q: &str, budget: Duration, stale: &dyn Fn() -> bool) -> Vec<(String, bool)> {
    let start = Instant::now();
    let mut queue: VecDeque<_> = roots.into();
    let mut out = vec![];
    while let Some(dir) = queue.pop_front() {
        if start.elapsed() > budget || out.len() >= 200 || stale() {
            break;
        }
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(kind) = e.file_type() else { continue };
            if name.starts_with(['.', '$']) || name == "node_modules" || name == "AppData" {
                continue;
            }
            if search::score(q, &name).is_some_and(|s| s >= 500) {
                out.push((e.path().to_string_lossy().into_owned(), kind.is_dir()));
            }
            if kind.is_dir() && !kind.is_symlink() {
                queue.push_back(e.path());
            }
        }
    }
    out
}

/// Finds files and folders, best first. `index` is reopened if the service went away.
pub fn files(index: &mut Option<Index>, raw: &str, cfg: &Config, stale: &dyn Fn() -> bool) -> Vec<Item> {
    let q = raw.trim().to_lowercase();
    if q.chars().count() < 2 {
        return vec![];
    }
    let reused = index.is_some();
    if !reused {
        *index = Index::open().ok();
    }
    let mut hits = index.as_ref().map(|i| i.search(&q, cfg.contents));
    if reused && matches!(hits, Some(Err(_))) {
        *index = Index::open().ok();
        hits = index.as_ref().map(|i| i.search(&q, cfg.contents));
    }
    let mut roots: Vec<PathBuf> = cfg.folders.iter().map(PathBuf::from).collect();
    let mut found = match hits {
        Some(Ok(h)) => h,
        _ => {
            *index = None;
            let home = PathBuf::from(sys::home());
            roots.extend(["Desktop", "Documents", "Downloads", "Pictures", "Music", "Videos"].map(|d| home.join(d)));
            vec![]
        }
    };
    if !roots.is_empty() {
        found.extend(walk(roots, &q, Duration::from_millis(700), stale));
    }
    // For a sum like 2+2 the index matches any name holding a 2; keep real matches only.
    let sum = calc::calc(&q).is_some();
    let mut seen = HashSet::new();
    let mut items: Vec<Item> = found
        .into_iter()
        .enumerate()
        .filter(|(_, (p, _))| {
            let low = p.to_lowercase();
            // Start menu shortcuts are already listed as apps.
            p.contains(":\\") && !low.contains("\\start menu") && !low.contains("\\appdata\\") && seen.insert(low)
        })
        .filter_map(|(i, (path, folder))| {
            let name = Path::new(&path).file_name().unwrap_or_default().to_string_lossy().into_owned();
            let matched = search::score(&q, &name);
            if sum && matched.is_none() {
                return None;
            }
            // The index returns newest first; keep that as a gentle tie-break.
            let s = matched.unwrap_or(200) - (i as i32).min(60);
            Some(search::disk_item(if folder { Kind::Folder } else { Kind::File }, path, s))
        })
        .collect();
    items.sort_by_key(|i| -i.score);
    items.truncate(12);
    items
}

pub struct Icon {
    pub key: String,
    pub size: u32,
    /// Premultiplied BGRA; empty when the shell had nothing.
    pub pixels: Vec<u8>,
}

/// Files of one type share an icon, so cache those by extension.
pub fn icon_key(i: &Item) -> String {
    if i.kind == Kind::Folder {
        return "*folder".into();
    }
    if i.kind == Kind::File {
        let ext = Path::new(&i.target).extension().unwrap_or_default().to_string_lossy().to_lowercase();
        if !matches!(ext.as_str(), "exe" | "lnk" | "ico" | "url" | "msi" | "cur" | "scr") {
            return format!("*.{ext}");
        }
    }
    i.target.clone()
}

pub fn icon(key: String, target: &str, size: u32) -> Icon {
    let pixels = load_icon(target, size).unwrap_or_default();
    Icon { key, size, pixels }
}

fn load_icon(target: &str, size: u32) -> Option<Vec<u8>> {
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(wide(target).as_ptr()), None).ok()?;
        let dim = SIZE { cx: size as i32, cy: size as i32 };
        let bmp = item.GetImage(dim, SIIGBF_ICONONLY).ok()?;
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut px = vec![0u8; (size * size * 4) as usize];
        let mut meta = BITMAP::default();
        GetObjectW(bmp.into(), size_of::<BITMAP>() as i32, Some(&mut meta as *mut _ as _));
        let fits = meta.bmWidth == size as i32 && meta.bmHeight.abs() == size as i32;
        let dc = GetDC(None);
        let rows = if fits { GetDIBits(dc, bmp, 0, size, Some(px.as_mut_ptr() as _), &mut info, DIB_RGB_COLORS) } else { 0 };
        ReleaseDC(None, dc);
        let _ = DeleteObject(bmp.into());
        if rows == 0 {
            return None;
        }
        // Old icons carry no alpha channel at all; treat those as opaque.
        if px.chunks_exact(4).all(|p| p[3] == 0) {
            px.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        }
        // The shell returns straight alpha but Direct2D blends premultiplied;
        // skipping this leaves a pale fringe around every icon.
        for p in px.chunks_exact_mut(4) {
            let a = p[3] as u32;
            p[..3].iter_mut().for_each(|c| *c = ((*c as u32 * a + 127) / 255) as u8);
        }
        Some(px)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installed_apps_and_icons() {
        sys::com_init();
        let list = apps().unwrap();
        assert!(list.len() > 5);
        println!("{} apps, {} with exe", list.len(), list.iter().filter(|a| a.exe.is_some()).count());
        let i = icon("k".into(), &format!("shell:AppsFolder\\{}", list[0].id), 32);
        assert_eq!(i.pixels.len(), 32 * 32 * 4);
    }
    #[test]
    fn icons_are_premultiplied() {
        sys::com_init();
        for a in apps().unwrap().iter().take(25) {
            let i = icon("k".into(), &format!("shell:AppsFolder\\{}", a.id), 42);
            assert!(i.pixels.chunks_exact(4).all(|p| p[..3].iter().all(|c| *c <= p[3])), "{}", a.name);
        }
    }
    #[test]
    fn windows_search_index() {
        sys::com_init();
        let index = Index::open().unwrap();
        for q in ["users", "o'brien \"x", "a_b", "%", "spotl", "port"] {
            let t = Instant::now();
            let r = index.search(q, true).unwrap();
            println!("{q:?}: {} rows in {:?} {:?}", r.len(), t.elapsed(), r.first());
        }
        assert!(!index.search("users", false).unwrap().is_empty());
    }
    #[test]
    fn walk_finds_files() {
        let r = walk(vec!["src".into()], "calc", Duration::from_secs(2), &|| false);
        assert!(r.iter().any(|(p, d)| p.ends_with("calc.rs") && !d));
    }
}
