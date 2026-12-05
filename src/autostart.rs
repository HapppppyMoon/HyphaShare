//! Start at login, per user, switchable from the tray menu.
use std::io;

#[cfg(target_os = "linux")]
fn entry() -> std::path::PathBuf {
    crate::config::dir(dirs::config_dir).with_file_name("autostart").join("hyphashare.desktop")
}

#[cfg(target_os = "linux")]
pub fn is_on() -> bool {
    entry().exists()
}

#[cfg(target_os = "linux")]
pub fn set(on: bool) -> io::Result<()> {
    let p = entry();
    if !on {
        return std::fs::remove_file(&p).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
    }
    let exe = std::env::current_exe()?;
    std::fs::create_dir_all(p.parent().unwrap())?;
    let body = format!("[Desktop Entry]\nType=Application\nName=HyphaShare\nExec=\"{}\"\nIcon=hyphashare\nTerminal=false\nX-GNOME-Autostart-enabled=true\n", exe.display());
    std::fs::write(p, body)
}

#[cfg(windows)]
mod reg {
    use windows_sys::Win32::System::Registry::*;
    pub fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    pub const KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    pub const NAME: &str = "HyphaShare";
    pub fn exists() -> bool {
        unsafe { RegGetValueW(HKEY_CURRENT_USER, w(KEY).as_ptr(), w(NAME).as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) == 0 }
    }
    pub fn set(cmd: &str) -> u32 {
        let v = w(cmd);
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, w(KEY).as_ptr(), w(NAME).as_ptr(), REG_SZ, v.as_ptr().cast(), (v.len() * 2) as u32) }
    }
    pub fn delete() -> u32 {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, w(KEY).as_ptr(), w(NAME).as_ptr()) }
    }
}

#[cfg(windows)]
pub fn is_on() -> bool {
    reg::exists()
}

#[cfg(windows)]
pub fn set(on: bool) -> io::Result<()> {
    let rc = if on { reg::set(&format!("\"{}\"", std::env::current_exe()?.display())) } else { reg::delete() };
    if rc == 0 || (!on && rc == 2) { Ok(()) } else { Err(io::Error::from_raw_os_error(rc as i32)) }
}

/// macOS: a LaunchAgent that starts the program at login.
#[cfg(target_os = "macos")]
fn agent() -> std::path::PathBuf {
    dirs::home_dir().unwrap_or_default().join("Library/LaunchAgents/com.hyphashare.plist")
}

#[cfg(target_os = "macos")]
pub fn is_on() -> bool {
    agent().exists()
}

#[cfg(target_os = "macos")]
pub fn set(on: bool) -> io::Result<()> {
    let p = agent();
    if !on {
        return std::fs::remove_file(&p).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
    }
    let exe = std::env::current_exe()?.display().to_string().replace('&', "&amp;").replace('<', "&lt;");
    std::fs::create_dir_all(p.parent().unwrap())?;
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>com.hyphashare</string><key>ProgramArguments</key><array><string>{exe}</string></array><key>RunAtLoad</key><true/></dict></plist>\n"
    );
    std::fs::write(p, body)
}
