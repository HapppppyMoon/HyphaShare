#![cfg_attr(windows, windows_subsystem = "windows")]
mod autostart;
mod clip;
mod config;
mod core;
mod drag;
mod escape;
mod history;
mod popup;
mod keymap;
mod layout;
mod net;
mod platform;
mod proto;
mod update;
mod vfs;
mod web;

use config::*;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[macro_export]
macro_rules! log {
    ($($a:tt)*) => { $crate::logline(format!($($a)*)) };
}

static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

pub fn logline(s: String) {
    eprintln!("{s}");
    if let Some(f) = LOG.lock().unwrap().as_mut() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let _ = writeln!(f, "{t} {s}");
        let _ = f.sync_data(); // on disk at once: a device switched off after a hang keeps its last lines
    }
}

/// Start a fresh copy of HyphaShare and end this one (escape from a hang).
pub fn restart() {
    #[cfg(windows)]
    if platform::service::agent() {
        log!("restarting (the service starts a new copy)");
        std::process::exit(1);
    }
    match std::env::current_exe() {
        Ok(exe) => restart_with(&exe),
        Err(e) => log!("restart failed: {e}"),
    }
}

pub fn restart_with(exe: &std::path::Path) {
    log!("restarting");
    let mut c = std::process::Command::new(exe);
    c.args(std::env::args_os().skip(1)).env("HYPHASHARE_RESTART", "1"); // the new copy waits for our ports
    // a new process, not exec: the tray icon is keyed by process id, and reusing the
    // same id leaves a duplicate icon behind
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    match c.spawn() {
        Ok(_) => std::process::exit(0),
        Err(e) => log!("restart failed: {e}"),
    }
}

fn open_log() {
    let d = dir(dirs::cache_dir);
    let _ = std::fs::create_dir_all(&d);
    let p = d.join("log.txt");
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::remove_file(&p);
    }
    *LOG.lock().unwrap() = std::fs::OpenOptions::new().create(true).append(true).open(p).ok();
}

fn main() {
    open_log();
    #[cfg(windows)]
    if std::env::args().any(|a| a == "--service") {
        platform::service::run();
        return;
    }
    #[cfg(windows)]
    if std::env::args().any(|a| a == "--agent") {
        platform::service::set_agent();
    }
    let mut cfg = Config::load();
    if agent() {
        // the service starts this copy: no login entry
    } else if !cfg.autostart_init {
        cfg.autostart_init = true;
        cfg.save();
        if let Err(e) = autostart::set(true) {
            log!("autostart: {e}");
        }
    } else if autostart::is_on() {
        let _ = autostart::set(true); // refresh the path in case the program moved
    }
    if std::env::args().any(|a| a == "--history") {
        std::process::exit(if web::ask_running("/api/show_history") { 0 } else { 1 });
    }
    #[cfg(target_os = "linux")]
    if !cfg.gnome_hotkey {
        cfg.gnome_hotkey = true;
        cfg.save();
        gnome_super_v();
    } else {
        gnome_shortcut_path(); // follow the program if it was installed somewhere else
    }
    let me = id_of(&hex::decode(&cfg.public_key).unwrap());
    let first_run = cfg.trusted.is_empty();
    let name = hostname::get().map(|h| h.to_string_lossy().to_string()).unwrap_or_else(|_| "device".into());
    let sh = Arc::new(Shared {
        me,
        name,
        token: hex::encode(rand::random::<[u8; 16]>()),
        cfg: Mutex::new(cfg),
        my_mons: Mutex::default(),
        nearby: Mutex::default(),
        online: Mutex::default(),
        pair_code: Mutex::default(),
        pair_wait: Mutex::default(),
        pair_msg: Mutex::default(),
        history: Mutex::new(history::History::load()),
        show_history: crossbeam_channel::unbounded(),
        clip: Default::default(),
        offers: Default::default(),
        net: Default::default(),
        new_version: Default::default(),
    });
    #[cfg(all(debug_assertions, target_os = "linux"))] // dev only: mount the remote-files folder with fake data
    if std::env::args().any(|a| a == "--vfs-selftest") {
        let v = vfs::Vfs::mount().expect("mount");
        let data: Arc<Vec<u8>> = Arc::new((0..9_000_000u32).map(|i| (i % 251) as u8).collect());
        let d = data.clone();
        let read: vfs::Reader = Arc::new(move |idx, off, len| {
            let src: &[u8] = if idx == 0 { &d } else { b"hi" };
            Ok(src[(off as usize).min(src.len())..(off as usize + len as usize).min(src.len())].to_vec())
        });
        let o = vfs::Offer { xfer: 0xabc, roots: vec!["dir".into()], dirs: vec!["dir".into(), "dir/sub".into()], files: vec![("dir/big.bin".into(), data.len() as u64), ("dir/sub/한글.txt".into(), 2)] };
        let roots = v.add(&o, read);
        let out = std::env::temp_dir().join("hs-vfs-out");
        let _ = std::fs::remove_dir_all(&out);
        let ok = std::process::Command::new("cp").arg("-r").arg(&roots[0]).arg(&out).status().unwrap().success();
        let same = std::fs::read(out.join("big.bin")).unwrap() == *data && std::fs::read(out.join("sub/한글.txt")).unwrap() == b"hi";
        println!("cp ok={ok} contents match={same} root={}", roots[0].display());
        return;
    }
    // macOS: the clipboard window runs as its own process. A window's event loop can be made only
    // once per process there, and after it ends the menu bar icon no longer responds.
    if let Some(i) = std::env::args().position(|a| a == "--notice") {
        update::notice_window(&sh, &std::env::args().nth(i + 1).unwrap_or_default(), is_korean());
        return;
    }
    if std::env::args().any(|a| a == "--picker") {
        let id = popup::show(&sh, is_korean());
        println!("{}", serde_json::json!({ "id": id }));
        return;
    }
    #[cfg(all(debug_assertions, target_os = "linux"))] // dev only: grab for 4 s and see whether the escape keys fire
    if std::env::args().any(|a| a == "--escape-selftest") {
        let (tx, _rx) = crossbeam_channel::unbounded();
        let plat = platform::start(tx).expect("platform");
        escape::set_keys(&sh.cfg.lock().unwrap().escape_keys);
        let c = plat.monitors()[0].center();
        println!("grab: {}", plat.grab(c));
        std::thread::sleep(Duration::from_secs(4));
        plat.ungrab(c);
        return;
    }
    #[cfg(debug_assertions)] // dev only: look at the picker without the network side
    if std::env::args().any(|a| a == "--picker-preview") {
        popup::pick(&sh, is_korean());
        return;
    }
    let (tx, rx) = crossbeam_channel::unbounded();
    // after a self-restart the old process may still hold the ports for a moment
    let tries = if std::env::var_os("HYPHASHARE_RESTART").is_some() { 50 } else { 1 };
    let mut started = Err(std::io::Error::other("not started"));
    for _ in 0..tries {
        started = net::Net::start(sh.clone(), tx.clone());
        if started.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let net = match started {
        Ok(n) => n,
        Err(e) => {
            log!("already running, or port {TCP_PORT}/{UDP_PORT} is in use: {e}");
            std::process::exit(1);
        }
    };
    let _ = sh.net.set(net.clone());
    let plat = match platform::start(tx.clone()) {
        Ok(p) => p,
        Err(e) => {
            log!("{e}");
            std::process::exit(1);
        }
    };
    *sh.my_mons.lock().unwrap() = plat.monitors();
    log!("HyphaShare {} ({}) monitors {:?}", sh.name, sh.me, sh.my_mons.lock().unwrap());
    escape::set_keys(&sh.cfg.lock().unwrap().escape_keys);
    escape::start(plat.clone(), tx.clone());
    let clip = clip::start(tx.clone(), plat.clone(), sh.clone());
    let _ = sh.clip.set(clip.clone());
    if let Err(e) = web::start(sh.clone(), net.clone(), tx.clone()) {
        log!("settings page: {e}");
    }
    let t = tx.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(3));
        let _ = t.send(proto::Ev::Tick);
    });
    let c = core::Core::new(sh.clone(), net, plat, clip);
    std::thread::spawn(move || c.run(rx));
    if first_run {
        web::open_ui(&sh);
    }
    update::start(sh.clone());
    tray(sh);
}

/// GNOME grabs the Super key itself, so programs cannot catch Super+V directly. Like CopyQ,
/// register a GNOME custom shortcut that runs `hyphashare --history`. Only done once.
#[cfg(target_os = "linux")]
fn gnome_super_v() {
    let gs = |args: &[&str]| std::process::Command::new("gsettings").args(args).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let (list_schema, list_key) = ("org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings");
    let path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/hyphashare/";
    let Some(cur) = gs(&["get", list_schema, list_key]) else { return };
    let mut paths: Vec<String> = cur.trim_start_matches("@as").trim().trim_matches(|c| c == '[' || c == ']').split(',').map(|s| s.trim().trim_matches('\'').to_string()).filter(|s| !s.is_empty()).collect();
    if !paths.iter().any(|p| p == path) {
        paths.push(path.into());
    }
    let list = format!("[{}]", paths.iter().map(|p| format!("'{p}'")).collect::<Vec<_>>().join(", "));
    let schema = format!("org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:{path}");
    let ok = gs(&["set", list_schema, list_key, &list]).is_some()
        && gs(&["set", &schema, "name", "HyphaShare clipboard history"]).is_some()
        && gs(&["set", &schema, "command", "hyphashare --history"]).is_some()
        && gs(&["set", &schema, "binding", "<Super>v"]).is_some();
    log!("GNOME shortcut Super+V -> clipboard history: {ok}");
    free_super_v();
}

/// Point our Super+V shortcut at this program file (only if the user still has it).
#[cfg(target_os = "linux")]
fn gnome_shortcut_path() {
    let path = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/hyphashare/";
    let schema = format!("org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:{path}");
    let Ok(exe) = std::env::current_exe() else { return };
    let listed = std::process::Command::new("gsettings").args(["get", "org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings"]).output().is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(path));
    if listed {
        // gsettings takes a GVariant: the whole command is one single-quoted string
        let cmd = format!("\"{}\" --history", exe.display()).replace('\\', "\\\\").replace('\'', "\\'");
        let _ = std::process::Command::new("gsettings").args(["set", &schema, "command", &format!("'{cmd}'")]).status();
    }
}

/// GNOME binds Super+V to the notification list by default; hand it to the clipboard history.
#[cfg(target_os = "linux")]
fn free_super_v() {
    let (schema, key) = ("org.gnome.shell.keybindings", "toggle-message-tray");
    let Ok(out) = std::process::Command::new("gsettings").args(["get", schema, key]).output() else { return };
    let cur = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !cur.to_lowercase().contains("<super>v") {
        return;
    }
    let keep: Vec<&str> = cur.trim_matches(|c| c == '[' || c == ']').split(',').map(|s| s.trim()).filter(|s| !s.is_empty() && !s.to_lowercase().contains("<super>v")).collect();
    let new = format!("[{}]", keep.join(", "));
    let ok = std::process::Command::new("gsettings").args(["set", schema, key, &new]).status().is_ok_and(|s| s.success());
    log!("Super+V freed from the GNOME notification list ({cur} -> {new}): {ok}");
}

/// Started by the Windows service (service mode).
fn agent() -> bool {
    #[cfg(windows)]
    return platform::service::agent();
    #[cfg(not(windows))]
    false
}

/// Runs the clipboard window as a child process (macOS) and applies what the user picked there.
#[cfg(target_os = "macos")]
fn picker_process(sh: &Arc<Shared>) {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    static OPEN: AtomicBool = AtomicBool::new(false);
    if OPEN.swap(true, SeqCst) {
        return; // already showing
    }
    let sh = sh.clone();
    std::thread::spawn(move || {
        let out = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--picker").stdin(std::process::Stdio::null()).output());
        OPEN.store(false, SeqCst);
        let out = match out {
            Ok(o) => o,
            Err(e) => return log!("history window: {e}"),
        };
        // shortcut: the window saves deletions itself, so reload; something copied while it was
        // open can be lost from history then. Pass deletions back instead if that shows up.
        *sh.history.lock().unwrap() = history::History::load();
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
        if let (Some(id), Some(c)) = (v["id"].as_u64(), sh.clip.get()) {
            let _ = c.send(clip::Cmd::Pick { id, paste: true });
        }
    });
}

/// Tray menu follows the OS language; the settings page follows the browser language.
pub fn is_korean() -> bool {
    #[cfg(windows)]
    {
        let lang = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
        lang & 0x3ff == 0x12 // LANG_KOREAN
    }
    #[cfg(target_os = "macos")]
    {
        // apps started from Finder get no LANG; ask for the preferred languages instead
        let out = std::process::Command::new("defaults").args(["read", "-g", "AppleLanguages"]).output();
        out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).split(['(', ',', '"', '\n', ' ']).find(|s| !s.is_empty()).is_some_and(|s| s.starts_with("ko")))
    }
    #[cfg(target_os = "linux")]
    {
        ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| !v.is_empty()).is_some_and(|v| v.starts_with("ko"))
    }
}

fn tray(sh: Arc<Shared>) {
    use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, MouseButton, TrayIconBuilder, TrayIconEvent};
    let menu = Menu::new();
    let ko = is_korean();
    let open = MenuItem::new(if ko { "배치·연결 설정 열기" } else { "Open layout & devices" }, true, None);
    let keys = if cfg!(windows) { " (Win+V)" } else if cfg!(target_os = "linux") { " (Super+V)" } else { "" };
    let hist = MenuItem::new(if ko { format!("클립보드 기록{keys}") } else { format!("Clipboard history{keys}") }, true, None);
    let gh = MenuItem::new(if ko { "GitHub 페이지 열기" } else { "Open GitHub page" }, true, None);
    let auto = CheckMenuItem::new(if ko { "로그인 시 자동 실행" } else { "Start at login" }, true, autostart::is_on(), None);
    let quit = MenuItem::new(if ko { "종료" } else { "Quit" }, true, None);
    // in service mode Windows keeps it running: no login entry, and quitting would only restart it
    let _ = if agent() { menu.append_items(&[&open, &hist, &gh]) } else { menu.append_items(&[&open, &hist, &gh, &auto, &quit]) };
    let mut dec = png::Decoder::new(std::io::Cursor::new(&include_bytes!("../assets/tray.png")[..]));
    dec.set_transformations(png::Transformations::ALPHA);
    let icon = dec.read_info().ok().and_then(|mut r| {
        let mut buf = vec![0; r.output_buffer_size()?];
        let info = r.next_frame(&mut buf).ok()?;
        Icon::from_rgba(buf, info.width, info.height).ok()
    });
    let mut b = TrayIconBuilder::new().with_menu(Box::new(menu.clone())).with_tooltip("HyphaShare");
    if let Some(i) = icon {
        b = b.with_icon(i);
    }
    #[cfg(target_os = "macos")]
    let mtm = objc2::MainThreadMarker::new().expect("tray runs on the main thread");
    #[cfg(target_os = "macos")]
    {
        // a menu-bar app: no Dock icon
        let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(objc2_app_kit::NSApplicationActivationPolicy::Accessory);
    }
    let _tray = b.build().map_err(|e| log!("tray icon unavailable: {e}"));
    let get = MenuItem::new("", true, None); // put on top of the menu once a newer release is found
    let mut get_shown = false;
    loop {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::*;
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        #[cfg(target_os = "macos")]
        {
            // the menu bar icon only reacts while the app's events are processed
            let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
            let mode = unsafe { objc2_foundation::NSDefaultRunLoopMode };
            while let Some(ev) = app.nextEventMatchingMask_untilDate_inMode_dequeue(objc2_app_kit::NSEventMask::Any, Some(&objc2_foundation::NSDate::distantPast()), mode, true) {
                app.sendEvent(&ev);
            }
            platform::mac::main_thread_work();
        }
        if !get_shown {
            if let Some(v) = sh.new_version.lock().unwrap().clone() {
                get.set_text(if ko { format!("새 버전 {v} 받기") } else { format!("Get version {v}") });
                let _ = menu.insert(&get, 0);
                get_shown = true;
            }
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == *get.id() {
                web::open_url(update::RELEASES);
            } else if ev.id == *open.id() {
                web::open_ui(&sh);
            } else if ev.id == *gh.id() {
                web::open_url(update::REPO);
            } else if ev.id == *hist.id() {
                let _ = sh.show_history.0.send(());
            } else if ev.id == *auto.id() {
                if let Err(e) = autostart::set(auto.is_checked()) {
                    log!("autostart: {e}");
                }
                auto.set_checked(autostart::is_on());
            } else if ev.id == *quit.id() {
                std::process::exit(0);
            }
        }
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } = ev {
                web::open_ui(&sh);
            }
        }
        if sh.show_history.1.try_recv().is_ok() {
            while sh.show_history.1.try_recv().is_ok() {} // presses queued while it was open
            log!("history picker opening");
            #[cfg(not(target_os = "macos"))]
            if let Some(id) = popup::pick(&sh, ko) {
                if let Some(c) = sh.clip.get() {
                    let _ = c.send(clip::Cmd::Pick { id, paste: true });
                }
            }
            #[cfg(target_os = "macos")]
            picker_process(&sh);
            while sh.show_history.1.try_recv().is_ok() {}
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}
