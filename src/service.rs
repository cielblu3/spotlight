//! Optional Windows service. A service runs in session 0, where it can't show
//! windows or own shortcuts, so instead it starts Spotlight as each signed-in
//! user, in that user's session, and starts it again if it stops unexpectedly.
//! Quitting from the tray (exit code 0) is respected until the next sign-in.

use crate::sys::wide;
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicIsize, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        System::{
            Diagnostics::ToolHelp::*,
            Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
            RemoteDesktop::*,
            Services::*,
            Threading::*,
        },
        UI::WindowsAndMessaging::WTS_SESSION_LOGON,
    },
    core::{PCWSTR, PWSTR, w},
};

pub const NAME: PCWSTR = w!("SpotlightLauncher");
const DISPLAY: PCWSTR = w!("Spotlight Launcher");
const ABOUT: &str = "Starts Spotlight for every user who signs in, and restarts it if it closes unexpectedly.";
/// Launches allowed per session in `CRASH_WINDOW` before giving up until the next sign-in.
const MAX_LAUNCHES: usize = 5;
const CRASH_WINDOW: Duration = Duration::from_secs(120);

static STATUS: AtomicIsize = AtomicIsize::new(0);
static STOP: AtomicIsize = AtomicIsize::new(0);
static WAKE: AtomicIsize = AtomicIsize::new(0);
static LOGONS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

// ---- Install and remove (run elevated, by the installer or the settings page) ----

struct Sc(SC_HANDLE);
impl Drop for Sc {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn manager(access: u32) -> Option<Sc> {
    unsafe { OpenSCManagerW(None, None, access).ok().map(Sc) }
}

/// Whether the service is installed. Needs no special rights.
pub fn installed() -> bool {
    let Some(m) = manager(SC_MANAGER_CONNECT) else { return false };
    unsafe { OpenServiceW(m.0, NAME, SERVICE_QUERY_STATUS).ok().map(Sc).is_some() }
}

pub fn install() -> bool {
    let Some(m) = manager(SC_MANAGER_ALL_ACCESS) else { return false };
    let exe = std::env::current_exe().unwrap_or_default();
    let cmd = wide(&format!("\"{}\" --service", exe.display()));
    unsafe {
        let s = match OpenServiceW(m.0, NAME, SERVICE_ALL_ACCESS) {
            Ok(s) => Sc(s),
            Err(_) => match CreateServiceW(
                m.0,
                NAME,
                DISPLAY,
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                PCWSTR(cmd.as_ptr()),
                None,
                None,
                None,
                None,
                None,
            ) {
                Ok(s) => Sc(s),
                Err(_) => return false,
            },
        };
        let mut about = wide(ABOUT);
        let desc = SERVICE_DESCRIPTIONW { lpDescription: PWSTR(about.as_mut_ptr()) };
        let _ = ChangeServiceConfig2W(s.0, SERVICE_CONFIG_DESCRIPTION, Some(&desc as *const _ as _));
        // If the service itself fails, Windows starts it again.
        let mut actions = [SC_ACTION { Type: SC_ACTION_RESTART, Delay: 5000 }; 3];
        let fail = SERVICE_FAILURE_ACTIONSW {
            dwResetPeriod: 86400,
            cActions: actions.len() as u32,
            lpsaActions: actions.as_mut_ptr(),
            ..Default::default()
        };
        let _ = ChangeServiceConfig2W(s.0, SERVICE_CONFIG_FAILURE_ACTIONS, Some(&fail as *const _ as _));
        let started = StartServiceW(s.0, None);
        started.is_ok() || GetLastError() == ERROR_SERVICE_ALREADY_RUNNING
    }
}

pub fn uninstall() -> bool {
    let Some(m) = manager(SC_MANAGER_ALL_ACCESS) else { return false };
    unsafe {
        let Ok(s) = OpenServiceW(m.0, NAME, SERVICE_ALL_ACCESS).map(Sc) else { return true };
        let mut st = SERVICE_STATUS::default();
        let _ = ControlService(s.0, SERVICE_CONTROL_STOP, &mut st);
        for _ in 0..50 {
            if QueryServiceStatus(s.0, &mut st).is_err() || st.dwCurrentState == SERVICE_STOPPED {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        DeleteService(s.0).is_ok()
    }
}

/// Runs `Spotlight.exe --install-service` (or `--uninstall-service`) as
/// administrator, pumping messages while the prompt is up. Returns whether
/// the service is installed afterwards.
pub fn set_elevated(on: bool) -> bool {
    use windows::Win32::UI::{Shell::*, WindowsAndMessaging::*};
    let exe = wide(&std::env::current_exe().unwrap_or_default().display().to_string());
    let args = wide(if on { "--install-service" } else { "--uninstall-service" });
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut info).is_ok() && !info.hProcess.is_invalid() {
            let deadline = Instant::now() + Duration::from_secs(30);
            while Instant::now() < deadline {
                let r = MsgWaitForMultipleObjects(Some(&[info.hProcess]), false, 200, QS_ALLINPUT);
                if r == WAIT_OBJECT_0 {
                    break;
                }
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            let _ = CloseHandle(info.hProcess);
        }
    }
    installed()
}

// ---- Running as the service ----

/// Hands the process to the service control manager. Returns when the service stops.
pub fn run() {
    let mut name = wide("SpotlightLauncher");
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_mut_ptr()), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    unsafe {
        let _ = StartServiceCtrlDispatcherW(table.as_ptr());
    }
}

fn report(state: SERVICE_STATUS_CURRENT_STATE) {
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_SESSIONCHANGE
        } else {
            0
        },
        dwWaitHint: 3000,
        ..Default::default()
    };
    unsafe {
        let _ = SetServiceStatus(SERVICE_STATUS_HANDLE(STATUS.load(Ordering::SeqCst) as _), &status);
    }
}

fn signal(event: &AtomicIsize) {
    unsafe {
        let _ = SetEvent(HANDLE(event.load(Ordering::SeqCst) as _));
    }
}

unsafe extern "system" fn handler(control: u32, event: u32, data: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            report(SERVICE_STOP_PENDING);
            signal(&STOP);
        }
        SERVICE_CONTROL_SESSIONCHANGE => {
            if event == WTS_SESSION_LOGON && !data.is_null() {
                let id = unsafe { (*(data as *const WTSSESSION_NOTIFICATION)).dwSessionId };
                if let Ok(mut l) = LOGONS.lock() {
                    l.push(id);
                }
            }
            signal(&WAKE);
        }
        _ => {}
    }
    NO_ERROR.0
}

unsafe extern "system" fn service_main(_: u32, _: *mut PWSTR) {
    unsafe {
        let Ok(h) = RegisterServiceCtrlHandlerExW(NAME, Some(handler), None) else { return };
        STATUS.store(h.0 as isize, Ordering::SeqCst);
        let (Ok(stop), Ok(wake)) = (CreateEventW(None, true, false, None), CreateEventW(None, false, false, None)) else {
            report(SERVICE_STOPPED);
            return;
        };
        STOP.store(stop.0 as isize, Ordering::SeqCst);
        WAKE.store(wake.0 as isize, Ordering::SeqCst);
        report(SERVICE_RUNNING);
        let mut watch: HashMap<u32, Watch> = HashMap::new();
        loop {
            if let Ok(mut l) = LOGONS.lock() {
                for id in l.drain(..) {
                    // A new sign-in starts fresh, even after the user quit last time.
                    watch.remove(&id);
                }
            }
            tick(&mut watch);
            if WaitForMultipleObjects(&[stop, wake], false, 3000) == WAIT_OBJECT_0 {
                break;
            }
        }
        for w in watch.values() {
            if let Some(p) = w.process {
                let _ = CloseHandle(p);
            }
        }
        report(SERVICE_STOPPED);
    }
}

#[derive(Default)]
struct Watch {
    process: Option<HANDLE>,
    /// The user quit Spotlight, or it kept failing: leave this session alone.
    resting: bool,
    launches: Vec<Instant>,
}

fn tick(watch: &mut HashMap<u32, Watch>) {
    let active = active_sessions();
    // Forget sessions that have ended.
    watch.retain(|id, w| {
        let keep = active.contains(id);
        if !keep && let Some(p) = w.process {
            unsafe {
                let _ = CloseHandle(p);
            }
        }
        keep
    });
    for id in active {
        let w = watch.entry(id).or_default();
        if w.resting {
            continue;
        }
        if let Some(p) = w.process {
            unsafe {
                if WaitForSingleObject(p, 0) != WAIT_OBJECT_0 {
                    continue; // Still running.
                }
                let mut code = 1;
                let _ = GetExitCodeProcess(p, &mut code);
                let _ = CloseHandle(p);
                w.process = None;
                if code == 0 {
                    // Quit on purpose, or found another copy already running.
                    w.process = find(id);
                    w.resting = w.process.is_none();
                    continue;
                }
            }
        }
        if w.process.is_none() {
            w.process = find(id);
        }
        if w.process.is_none() {
            w.launches.retain(|t| t.elapsed() < CRASH_WINDOW);
            if w.launches.len() >= MAX_LAUNCHES {
                w.resting = true;
                continue;
            }
            w.launches.push(Instant::now());
            w.process = launch(id);
        }
    }
}

fn active_sessions() -> Vec<u32> {
    let mut out = vec![];
    unsafe {
        let mut info: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
        let mut n = 0;
        if WTSEnumerateSessionsW(Some(WTS_CURRENT_SERVER_HANDLE), 0, 1, &mut info, &mut n).is_ok() {
            for s in std::slice::from_raw_parts(info, n as usize) {
                if s.State == WTSActive && s.SessionId != 0 {
                    out.push(s.SessionId);
                }
            }
            WTSFreeMemory(info as _);
        }
    }
    out
}

/// A Spotlight already running in the session, from any start-up route.
fn find(session: u32) -> Option<HANDLE> {
    let me = unsafe { GetCurrentProcessId() };
    let exe = std::env::current_exe().ok()?;
    let name = exe.file_name()?.to_string_lossy().to_lowercase();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut found = None;
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let this = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
            let mut sid = u32::MAX;
            if this == name
                && e.th32ProcessID != me
                && ProcessIdToSessionId(e.th32ProcessID, &mut sid).is_ok()
                && sid == session
                && let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID)
            {
                found = Some(h);
                break;
            }
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

/// Starts Spotlight as the session's user, on their desktop, with their own
/// (unelevated) rights and environment.
fn launch(session: u32) -> Option<HANDLE> {
    let exe = std::env::current_exe().ok()?;
    let dir = wide(&exe.parent()?.display().to_string());
    let mut cmd = wide(&format!("\"{}\" --hidden", exe.display()));
    let mut desktop = wide("winsta0\\default");
    unsafe {
        let mut token = HANDLE::default();
        WTSQueryUserToken(session, &mut token).ok()?;
        let mut env = std::ptr::null_mut();
        let have_env = CreateEnvironmentBlock(&mut env, Some(token), false).is_ok();
        let si = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_mut_ptr()),
            ..Default::default()
        };
        let mut pi = PROCESS_INFORMATION::default();
        let ok = CreateProcessAsUserW(
            Some(token),
            None,
            Some(PWSTR(cmd.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_UNICODE_ENVIRONMENT,
            have_env.then_some(env as *const _),
            PCWSTR(dir.as_ptr()),
            &si,
            &mut pi,
        )
        .is_ok();
        if have_env {
            let _ = DestroyEnvironmentBlock(env);
        }
        let _ = CloseHandle(token);
        if !ok {
            return None;
        }
        let _ = CloseHandle(pi.hThread);
        Some(pi.hProcess)
    }
}
