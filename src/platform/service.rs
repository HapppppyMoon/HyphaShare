//! Windows service mode. A service running as SYSTEM keeps one copy of HyphaShare running in
//! the console session under its own SYSTEM account. Windows lets such a process drive the
//! lock screen, UAC prompts and windows of programs run as administrator, which a normal
//! user process cannot.
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering::SeqCst};
use std::time::Duration;
use windows_sys::Win32::Foundation::*;
use windows_sys::core::PWSTR;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken};
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::System::Threading::*;

const NAME: &str = "HyphaShare";
const NO_SESSION: u32 = 0xFFFF_FFFF;

static AGENT: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static STATUS: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(null_mut());

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// This process was started by the service (runs as SYSTEM in the user's session).
pub fn agent() -> bool {
    AGENT.load(SeqCst)
}

pub fn set_agent() {
    AGENT.store(true, SeqCst);
}

fn set_status(state: SERVICE_STATUS_CURRENT_STATE) {
    let st = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 },
        dwWin32ExitCode: 0,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: if state == SERVICE_RUNNING { 0 } else { 3000 },
    };
    unsafe { SetServiceStatus(STATUS.load(SeqCst), &st) };
}

unsafe extern "system" fn handler(ctrl: u32) {
    if ctrl == SERVICE_CONTROL_STOP || ctrl == SERVICE_CONTROL_SHUTDOWN {
        STOP.store(true, SeqCst);
        set_status(SERVICE_STOP_PENDING);
    }
}

unsafe extern "system" fn service_main(_: u32, _: *mut PWSTR) {
    let name = wide(NAME);
    STATUS.store(unsafe { RegisterServiceCtrlHandlerW(name.as_ptr(), Some(handler)) }, SeqCst);
    set_status(SERVICE_RUNNING);
    supervise();
    set_status(SERVICE_STOPPED);
}

/// `hyphashare --service`: entry point when Windows starts the service.
pub fn run() {
    let mut name = wide(NAME);
    let table = [SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(service_main) }, unsafe { zeroed() }];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        crate::log!("service: not started by Windows (os error {})", unsafe { GetLastError() });
    }
}

/// Keep one copy running in the console session; start a new one when it exits or when the
/// console moves to another session (switching users).
fn supervise() {
    let mut child: Option<(HANDLE, u32)> = None;
    while !STOP.load(SeqCst) {
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        if let Some((p, s)) = child {
            if unsafe { WaitForSingleObject(p, 0) } == WAIT_OBJECT_0 || s != session {
                unsafe {
                    TerminateProcess(p, 0);
                    CloseHandle(p);
                }
                child = None;
            }
        }
        if child.is_none() && session != NO_SESSION {
            match launch(session) {
                Ok(p) => child = Some((p, session)),
                Err(e) => crate::log!("service: start in session {session} failed: os error {e}"),
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    if let Some((p, _)) = child {
        unsafe {
            TerminateProcess(p, 0);
            CloseHandle(p);
        }
    }
}

/// Start `exe --agent` in `session` with a copy of this process's SYSTEM token.
fn launch(session: u32) -> Result<HANDLE, u32> {
    unsafe {
        let mut own = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own) == 0 {
            return Err(GetLastError());
        }
        let mut tok = null_mut();
        let ok = DuplicateTokenEx(own, TOKEN_ALL_ACCESS, null(), SecurityImpersonation, TokenPrimary, &mut tok);
        CloseHandle(own);
        if ok == 0 {
            return Err(GetLastError());
        }
        let r = if SetTokenInformation(tok, TokenSessionId, &session as *const u32 as _, 4) == 0 {
            Err(GetLastError())
        } else {
            let exe = std::env::current_exe().map_err(|e| e.raw_os_error().unwrap_or(0) as u32)?;
            spawn(tok, &format!("\"{}\" --agent", exe.display()), null())
        };
        CloseHandle(tok);
        r
    }
}

fn spawn(tok: HANDLE, cmd: &str, env: *const core::ffi::c_void) -> Result<HANDLE, u32> {
    let mut cmd = wide(cmd);
    let mut desk = wide("winsta0\\default");
    unsafe {
        let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, lpDesktop: desk.as_mut_ptr(), ..zeroed() };
        let mut pi: PROCESS_INFORMATION = zeroed();
        if CreateProcessAsUserW(tok, null(), cmd.as_mut_ptr(), null(), null(), 0, CREATE_UNICODE_ENVIRONMENT, env, null(), &si, &mut pi) == 0 {
            return Err(GetLastError());
        }
        CloseHandle(pi.hThread);
        Ok(pi.hProcess)
    }
}

/// Run `cmd` as the signed-in user (a browser must never run as SYSTEM).
pub fn run_as_user(cmd: &str) -> Result<(), u32> {
    unsafe {
        let mut tok = null_mut();
        if WTSQueryUserToken(WTSGetActiveConsoleSessionId(), &mut tok) == 0 {
            return Err(GetLastError()); // nobody signed in
        }
        let mut env = null_mut();
        let have_env = CreateEnvironmentBlock(&mut env, tok, 0) != 0;
        let r = spawn(tok, cmd, if have_env { env } else { null() });
        if have_env {
            DestroyEnvironmentBlock(env);
        }
        CloseHandle(tok);
        r.map(|p| {
            CloseHandle(p);
        })
    }
}
