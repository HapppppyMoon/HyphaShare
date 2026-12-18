//! Windows: low-level hooks to spot edge pushes and capture input, SendInput to replay peer input.
use super::Platform;
use crate::keymap;
use crate::layout::Mon;
use crate::proto::{Ev, Msg};
use crossbeam_channel::Sender;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, OnceLock};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static TX: OnceLock<Sender<Ev>> = OnceLock::new();
static GRABBED: AtomicBool = AtomicBool::new(false);
static PARK_X: AtomicI32 = AtomicI32::new(0);
static PARK_Y: AtomicI32 = AtomicI32::new(0);
static HIDER: AtomicIsize = AtomicIsize::new(0);
const MAGIC: usize = 0x4859_5048; // marks our own SendInput events

pub struct Win {
    ole: Option<super::vclip::OleThread>,
}

fn send(e: Ev) {
    if let Some(t) = TX.get() {
        let _ = t.send(e);
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let i = unsafe { &*(lp as *const MSLLHOOKSTRUCT) };
    if code < 0 || i.flags & LLMHF_INJECTED != 0 {
        return unsafe { CallNextHookEx(null_mut(), code, wp, lp) };
    }
    let wheel = (i.mouseData >> 16) as i16 as i32;
    let xb = if (i.mouseData >> 16) == 1 { 8 } else { 9 };
    if !GRABBED.load(SeqCst) {
        if wp as u32 == WM_MOUSEMOVE {
            let mut cur: POINT = unsafe { zeroed() };
            unsafe { GetCursorPos(&mut cur) };
            let down = |v: u16| unsafe { GetAsyncKeyState(v as i32) } as u16 & 0x8000 != 0;
            let held = down(VK_LBUTTON) || down(VK_RBUTTON) || down(VK_MBUTTON);
            send(Ev::LocalMotion { pos: (i.pt.x, i.pt.y), d: (i.pt.x - cur.x, i.pt.y - cur.y), held });
        }
        return unsafe { CallNextHookEx(null_mut(), code, wp, lp) };
    }
    match wp as u32 {
        WM_MOUSEMOVE => {
            // Measured from where the cursor really is, not from where it was parked: if the two
            // ever differ (a move that raced the park, a park Windows ignored), a fixed offset was
            // added to every later move and the cursor on the other device stuck at an edge.
            let mut cur: POINT = unsafe { zeroed() };
            unsafe { GetCursorPos(&mut cur) };
            let (dx, dy) = (i.pt.x - cur.x, i.pt.y - cur.y);
            if dx != 0 || dy != 0 {
                send(Ev::Delta(dx, dy));
            }
            // back to the park spot, so moves never pile up against a screen edge (like X11 does)
            let (px, py) = (PARK_X.load(SeqCst), PARK_Y.load(SeqCst));
            if (cur.x, cur.y) != (px, py) {
                unsafe { SetCursorPos(px, py) };
            }
        }
        WM_LBUTTONDOWN => send(Ev::Button(1, true)),
        WM_LBUTTONUP => send(Ev::Button(1, false)),
        WM_MBUTTONDOWN => send(Ev::Button(2, true)),
        WM_MBUTTONUP => send(Ev::Button(2, false)),
        WM_RBUTTONDOWN => send(Ev::Button(3, true)),
        WM_RBUTTONUP => send(Ev::Button(3, false)),
        WM_XBUTTONDOWN => send(Ev::Button(xb, true)),
        WM_XBUTTONUP => send(Ev::Button(xb, false)),
        WM_MOUSEWHEEL => send(Ev::Wheel(0, wheel)),
        WM_MOUSEHWHEEL => send(Ev::Wheel(wheel, 0)),
        _ => {}
    }
    1 // swallow: the cursor is on another device
}

fn hid_from_vk(vk: u32, scan: u32, flags: u32) -> Option<u16> {
    match vk as u16 {
        VK_HANGUL => Some(keymap::HANGUL),
        VK_HANJA => Some(keymap::HANJA),
        VK_PAUSE => Some(0x48),
        VK_NUMLOCK => Some(0x53),
        VK_SNAPSHOT => Some(0x46),
        _ => keymap::hid_from_win(scan as u16 | if flags & LLKHF_EXTENDED != 0 { 0xE000 } else { 0 })
            // the hook marks some keys extended that are not (Right Shift); ask Windows for the real scancode
            .or_else(|| keymap::hid_from_win(unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC_EX) } as u16)),
    }
}

static WIN_DOWN: AtomicBool = AtomicBool::new(false);

/// Win+V opens HyphaShare's clipboard history instead of Windows'. Keys a peer typed
/// through HyphaShare count too, so the desktop keyboard can open it on the laptop.
fn history_hotkey(k: &KBDLLHOOKSTRUCT, down: bool) -> bool {
    let vk = k.vkCode as u16;
    if vk == VK_LWIN || vk == VK_RWIN {
        WIN_DOWN.store(down, SeqCst);
        return false;
    }
    if vk != b'V' as u16 || !WIN_DOWN.load(SeqCst) {
        return false;
    }
    let held = |v: u16| unsafe { GetAsyncKeyState(v as i32) } as u16 & 0x8000 != 0;
    if held(VK_CONTROL) || held(VK_MENU) || held(VK_SHIFT) {
        return false;
    }
    if down {
        send(Ev::ShowHistory);
        // an unassigned key between Win down and up stops the Start menu from opening
        send_input(&[key(0xE8, 0, 0), key(0xE8, 0, KEYEVENTF_KEYUP)]);
    }
    true
}

unsafe extern "system" fn kbd_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let k = unsafe { &*(lp as *const KBDLLHOOKSTRUCT) };
    if code >= 0 && k.flags & LLKHF_INJECTED == 0 {
        let down = matches!(wp as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if hid_from_vk(k.vkCode, k.scanCode, k.flags).is_some_and(|h| crate::escape::key(h, down)) {
            return 1;
        }
    }
    let ours = k.flags & LLKHF_INJECTED == 0 || k.dwExtraInfo == MAGIC;
    if code >= 0 && ours && !GRABBED.load(SeqCst) && k.vkCode != 0xE8 && history_hotkey(k, matches!(wp as u32, WM_KEYDOWN | WM_SYSKEYDOWN)) {
        return 1;
    }
    if code < 0 || k.flags & LLKHF_INJECTED != 0 || !GRABBED.load(SeqCst) {
        return unsafe { CallNextHookEx(null_mut(), code, wp, lp) };
    }
    let down = matches!(wp as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
    if let Some(h) = hid_from_vk(k.vkCode, k.scanCode, k.flags) {
        send(Ev::Key(h, down));
    }
    1
}

unsafe extern "system" fn hider_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_SETCURSOR {
        unsafe { SetCursor(null_mut()) };
        return 1;
    }
    unsafe { DefWindowProcW(h, msg, wp, lp) }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Bumped when the desktop receiving input changes (lock screen, UAC prompt and back).
/// Only watched in service mode: a normal user process cannot open those desktops.
static DESK_GEN: AtomicU32 = AtomicU32::new(0);

fn input_desktop_name() -> Option<Vec<u16>> {
    use windows_sys::Win32::System::StationsAndDesktops::*;
    unsafe {
        let h = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 64];
        let mut n = 0;
        let ok = GetUserObjectInformationW(h, UOI_NAME, buf.as_mut_ptr().cast(), size_of_val(&buf) as u32, &mut n);
        CloseDesktop(h);
        (ok != 0).then(|| buf.to_vec())
    }
}

fn watch_desktop() {
    let mut last = input_desktop_name();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let now = input_desktop_name();
        if now.is_some() && now != last {
            last = now;
            DESK_GEN.fetch_add(1, SeqCst);
        }
    }
}

thread_local! {
    static ON_DESK: std::cell::Cell<(u32, isize)> = const { std::cell::Cell::new((u32::MAX, 0)) };
}

/// Move the calling thread to the desktop that receives input, if it changed since last time.
/// SendInput and the cursor calls only work there. The thread must own no windows or hooks.
fn follow_desktop() {
    use windows_sys::Win32::System::StationsAndDesktops::*;
    if !super::service::agent() {
        return;
    }
    let g = DESK_GEN.load(SeqCst);
    ON_DESK.with(|c| {
        let (had, old) = c.get();
        if had == g {
            return;
        }
        unsafe {
            let h = OpenInputDesktop(0, 0, GENERIC_ALL);
            if h.is_null() {
                return;
            }
            if SetThreadDesktop(h) == 0 {
                crate::log!("switch desktop: os error {}", GetLastError());
                CloseDesktop(h);
                return;
            }
            if old != 0 {
                CloseDesktop(old as HDESK);
            }
            c.set((g, h as isize));
        }
    });
}

/// Hooks and the cursor-hiding window belong to one desktop. In service mode a fresh thread
/// takes over on every desktop switch, since a thread that had windows cannot change desktop.
fn hook_threads() {
    loop {
        let _ = std::thread::spawn(hook_thread).join();
        if !super::service::agent() {
            return;
        }
    }
}

/// Hooks need a message loop on the thread that installed them.
fn hook_thread() {
    follow_desktop();
    let my_gen = DESK_GEN.load(SeqCst);
    unsafe {
        let inst = GetModuleHandleW(null());
        let class = wide("HyphaShareHider");
        let wc = WNDCLASSW { lpfnWndProc: Some(hider_proc), hInstance: inst, lpszClassName: class.as_ptr(), ..zeroed() };
        RegisterClassW(&wc);
        // a tiny almost-transparent window under the parked cursor hides it
        let h = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            0,
            0,
            8,
            8,
            null_mut(),
            null_mut(),
            inst,
            null(),
        );
        SetLayeredWindowAttributes(h, 0, 1, LWA_ALPHA);
        HIDER.store(h as isize, SeqCst);
        let hm = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), inst, 0);
        let hk = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_proc), inst, 0);
        let agent = super::service::agent();
        if agent {
            SetTimer(null_mut(), 0, 200, None);
        }
        let mut msg: MSG = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if agent && msg.message == WM_TIMER && DESK_GEN.load(SeqCst) != my_gen {
                break; // input moved to another desktop: hand over to a new thread there
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        UnhookWindowsHookEx(hm);
        UnhookWindowsHookEx(hk);
        if GRABBED.load(SeqCst) {
            ShowWindow(h, SW_HIDE);
        }
        DestroyWindow(h);
    }
}

/// Needs this process to be per-monitor DPI aware (set at start), so both come in real pixels.
pub fn pointer_area() -> Option<((i32, i32), Mon)> {
    unsafe {
        let mut p: POINT = zeroed();
        if GetCursorPos(&mut p) == 0 {
            return None;
        }
        let mut mi: MONITORINFO = zeroed();
        mi.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut mi) == 0 {
            return None;
        }
        let r = mi.rcWork; // without the taskbar
        Some(((p.x, p.y), Mon { name: String::new(), x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }))
    }
}

unsafe extern "system" fn monitor_cb(hm: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> windows_sys::core::BOOL {
    let v = unsafe { &mut *(lp as *mut Vec<Mon>) };
    let mut mi: MONITORINFOEXW = unsafe { zeroed() };
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if unsafe { GetMonitorInfoW(hm, &mut mi as *mut _ as *mut MONITORINFO) } != 0 {
        let r = mi.monitorInfo.rcMonitor;
        let n = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(mi.szDevice.len());
        let name = String::from_utf16_lossy(&mi.szDevice[..n]).trim_start_matches("\\\\.\\").to_string();
        v.push(Mon { name, x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top });
    }
    1
}

fn send_input(inputs: &[INPUT]) {
    follow_desktop();
    if unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) } == 0 {
        // typically: the focused window runs as administrator and Windows blocks our input
        crate::log!("SendInput blocked: os error {}", unsafe { GetLastError() });
    }
}

fn mouse(flags: u32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: MAGIC } },
    }
}

fn key(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: MAGIC } },
    }
}

impl Win {
    pub fn start(tx: Sender<Ev>) -> Result<Arc<dyn Platform>, String> {
        // physical pixels everywhere, so laptop scaling (125%, 150%) does not skew positions
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        TX.set(tx.clone()).map_err(|_| "already started")?;
        if super::service::agent() {
            std::thread::spawn(watch_desktop);
        }
        std::thread::spawn(hook_threads);
        std::thread::spawn(move || {
            let mut last = unsafe { GetClipboardSequenceNumber() };
            loop {
                std::thread::sleep(std::time::Duration::from_millis(300));
                let s = unsafe { GetClipboardSequenceNumber() };
                if s != last {
                    last = s;
                    let _ = tx.send(Ev::ClipChanged);
                }
            }
        });
        Ok(Arc::new(Win { ole: super::vclip::OleThread::start() }))
    }
}

/// Clipboard writes owned by our window: Windows clipboard history (Win+V)
/// skips data placed with no owner window, which is what arboard does.
fn put_clipboard(items: &[(u32, Vec<u8>)]) -> bool {
    use windows_sys::Win32::System::DataExchange::*;
    use windows_sys::Win32::System::Memory::*;
    let h = HIDER.load(SeqCst) as HWND;
    if h.is_null() {
        return false;
    }
    unsafe {
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(h) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !opened {
            return false;
        }
        EmptyClipboard();
        let mut ok = true;
        for (fmt, data) in items {
            let g = GlobalAlloc(GMEM_MOVEABLE, data.len());
            let p = GlobalLock(g);
            if g.is_null() || p.is_null() {
                ok = false;
                continue;
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), p as *mut u8, data.len());
            GlobalUnlock(g);
            if SetClipboardData(*fmt, g).is_null() {
                GlobalFree(g); // ownership passes to the system only on success
                ok = false;
            }
        }
        CloseClipboard();
        ok
    }
}

fn dib(w: usize, h: usize, rgba: &[u8]) -> Vec<u8> {
    // BITMAPINFOHEADER, 32-bit, bottom-up, BGRA
    let mut v = Vec::with_capacity(40 + w * h * 4);
    for x in [40u32, w as u32, h as u32] {
        v.extend_from_slice(&x.to_le_bytes());
    }
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&32u16.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    v.extend_from_slice(&((w * h * 4) as u32).to_le_bytes());
    v.extend_from_slice(&[0u8; 16]);
    for row in rgba.chunks_exact(w * 4).rev() {
        for px in row.chunks_exact(4) {
            v.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    v
}

impl Platform for Win {
    fn set_remote_files(&self, offer: &crate::vfs::Offer, text: &str, read: crate::vfs::Reader) -> bool {
        self.ole.as_ref().is_some_and(|o| o.set(offer, text, read))
    }

    fn set_text(&self, t: &str) -> bool {
        let wide: Vec<u8> = t.encode_utf16().chain([0]).flat_map(|c| c.to_le_bytes()).collect();
        put_clipboard(&[(13 /* CF_UNICODETEXT */, wide)])
    }

    fn set_image(&self, w: usize, h: usize, rgba: &[u8]) -> bool {
        let mut png_bytes = Vec::new();
        let mut enc = png::Encoder::new(&mut png_bytes, w as u32, h as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        if enc.write_header().and_then(|mut wr| wr.write_image_data(rgba)).is_err() {
            return false;
        }
        let png_fmt = unsafe { windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW(wide("PNG").as_ptr()) };
        // DIB for every app and clipboard history; PNG keeps transparency for apps that read it
        put_clipboard(&[(8 /* CF_DIB */, dib(w, h, rgba)), (png_fmt, png_bytes)])
    }

    fn monitors(&self) -> Vec<Mon> {
        let mut v: Vec<Mon> = Vec::new();
        unsafe { EnumDisplayMonitors(null_mut(), null(), Some(monitor_cb), &mut v as *mut _ as LPARAM) };
        v
    }

    fn grab(&self, park: (i32, i32)) -> bool {
        follow_desktop();
        PARK_X.store(park.0, SeqCst);
        PARK_Y.store(park.1, SeqCst);
        unsafe {
            SetCursorPos(park.0, park.1);
            let h = HIDER.load(SeqCst) as HWND;
            SetWindowPos(h, HWND_TOPMOST, park.0 - 4, park.1 - 4, 8, 8, SWP_SHOWWINDOW | SWP_NOACTIVATE);
        }
        GRABBED.store(true, SeqCst);
        true
    }

    fn ungrab(&self, to: (i32, i32)) {
        follow_desktop();
        GRABBED.store(false, SeqCst);
        unsafe {
            ShowWindow(HIDER.load(SeqCst) as HWND, SW_HIDE);
            SetCursorPos(to.0, to.1);
        }
    }

    fn warp(&self, to: (i32, i32)) {
        follow_desktop();
        unsafe { SetCursorPos(to.0, to.1) };
    }

    fn inject(&self, m: &Msg) {
        match *m {
            Msg::Move { x, y } => {
                // a real mouse event, not SetCursorPos: drag selections (Snipping Tool, games,
                // anything reading raw input) only follow genuine mouse movement
                let m = |i| unsafe { GetSystemMetrics(i) };
                let (vx, vy, vw, vh) = (m(SM_XVIRTUALSCREEN), m(SM_YVIRTUALSCREEN), m(SM_CXVIRTUALSCREEN).max(2), m(SM_CYVIRTUALSCREEN).max(2));
                let nx = (((x - vx) as i64 * 65535 + (vw as i64 - 1) / 2) / (vw as i64 - 1)) as i32;
                let ny = (((y - vy) as i64 * 65535 + (vh as i64 - 1) / 2) / (vh as i64 - 1)) as i32;
                let mut mv = mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, 0);
                mv.Anonymous.mi.dx = nx;
                mv.Anonymous.mi.dy = ny;
                send_input(&[mv]);
            }
            Msg::Button { b, down } => {
                let (f, data) = match (b, down) {
                    (1, true) => (MOUSEEVENTF_LEFTDOWN, 0),
                    (1, false) => (MOUSEEVENTF_LEFTUP, 0),
                    (2, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
                    (2, false) => (MOUSEEVENTF_MIDDLEUP, 0),
                    (3, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
                    (3, false) => (MOUSEEVENTF_RIGHTUP, 0),
                    (8 | 9, true) => (MOUSEEVENTF_XDOWN, if b == 8 { 1 } else { 2 }),
                    (8 | 9, false) => (MOUSEEVENTF_XUP, if b == 8 { 1 } else { 2 }),
                    _ => return,
                };
                send_input(&[mouse(f, data)]);
            }
            Msg::Wheel { dx, dy } => {
                if dy != 0 {
                    send_input(&[mouse(MOUSEEVENTF_WHEEL, dy)]);
                }
                if dx != 0 {
                    send_input(&[mouse(MOUSEEVENTF_HWHEEL, dx)]);
                }
            }
            Msg::Key { hid, down } => {
                let up = if down { 0 } else { KEYEVENTF_KEYUP };
                // keys Windows will not accept as bare scancodes go as virtual keys
                let vk = match hid {
                    keymap::HANGUL => Some((VK_HANGUL, 0)),
                    keymap::HANJA => Some((VK_HANJA, 0)),
                    0x48 => Some((VK_PAUSE, 0)),
                    0x53 => Some((VK_NUMLOCK, KEYEVENTF_EXTENDEDKEY)),
                    0x46 => Some((VK_SNAPSHOT, KEYEVENTF_EXTENDEDKEY)),
                    _ => None,
                };
                if let Some((vk, ext)) = vk {
                    send_input(&[key(vk, 0, up | ext)]);
                } else if let Some(sc) = keymap::win_from_hid(hid) {
                    let ext = if sc >> 8 == 0xE0 { KEYEVENTF_EXTENDEDKEY } else { 0 };
                    send_input(&[key(0, sc & 0xFF, KEYEVENTF_SCANCODE | ext | up)]);
                }
            }
            _ => {}
        }
    }
}
