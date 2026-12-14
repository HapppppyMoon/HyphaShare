//! macOS: an event tap to spot edge pushes and capture input, CGEventPost to replay peer input.
//! Needs Accessibility and Input Monitoring permission (System Settings → Privacy & Security).
use super::Platform;
use crate::keymap;
use crate::layout::Mon;
use crate::proto::{Ev, Msg};
use core_foundation::runloop::{kCFRunLoopCommonModes, CFRunLoop};
use core_graphics::display::CGDisplay;
use core_graphics::event::*;
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use core_graphics::geometry::CGPoint;
use crossbeam_channel::Sender;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub fn pointer_area() -> Option<((i32, i32), Mon)> {
    let at = CGEvent::new(CGEventSource::new(CGEventSourceStateID::HIDSystemState).ok()?).ok()?.location();
    let (ids, n) = CGDisplay::displays_with_point(at, 1).ok()?;
    let b = CGDisplay::new(*ids.first().filter(|_| n > 0)?).bounds();
    // shortcut: whole display, menu bar and Dock not subtracted; use NSScreen.visibleFrame if they get covered
    Some(((at.x as i32, at.y as i32), Mon { name: String::new(), x: b.origin.x as i32, y: b.origin.y as i32, w: b.size.width as i32, h: b.size.height as i32 }))
}

static TX: OnceLock<Sender<Ev>> = OnceLock::new();
static GRABBED: AtomicBool = AtomicBool::new(false);
/// the tap's mach port, to switch it back on when macOS disables it for being slow
static TAP_PORT: AtomicUsize = AtomicUsize::new(0);
/// Caps Lock held (it only reports "flags changed", so its state is tracked here)
static CAPS_DOWN: AtomicBool = AtomicBool::new(false);
/// peer-driven mouse buttons currently down (bit per button), for drag events and click counts
static BUTTONS: AtomicU8 = AtomicU8::new(0);
static LAST_X: AtomicI32 = AtomicI32::new(0);
static LAST_Y: AtomicI32 = AtomicI32::new(0);
/// the peer pressed Hangul: switch the input language on the main thread
pub static SWITCH_LANG: AtomicBool = AtomicBool::new(false);
const MAGIC: i64 = 0x4859_5048; // marks our own posted events

/// (HID usage, macOS virtual key code)
const KEYS: &[(u16, u16)] = &[
    (0x04, 0x00), (0x05, 0x0B), (0x06, 0x08), (0x07, 0x02), (0x08, 0x0E), (0x09, 0x03), (0x0A, 0x05),
    (0x0B, 0x04), (0x0C, 0x22), (0x0D, 0x26), (0x0E, 0x28), (0x0F, 0x25), (0x10, 0x2E), (0x11, 0x2D),
    (0x12, 0x1F), (0x13, 0x23), (0x14, 0x0C), (0x15, 0x0F), (0x16, 0x01), (0x17, 0x11), (0x18, 0x20),
    (0x19, 0x09), (0x1A, 0x0D), (0x1B, 0x07), (0x1C, 0x10), (0x1D, 0x06),
    (0x1E, 0x12), (0x1F, 0x13), (0x20, 0x14), (0x21, 0x15), (0x22, 0x17), (0x23, 0x16), (0x24, 0x1A),
    (0x25, 0x1C), (0x26, 0x19), (0x27, 0x1D),
    (0x28, 0x24), (0x29, 0x35), (0x2A, 0x33), (0x2B, 0x30), (0x2C, 0x31), (0x2D, 0x1B), (0x2E, 0x18),
    (0x2F, 0x21), (0x30, 0x1E), (0x31, 0x2A), (0x33, 0x29), (0x34, 0x27), (0x35, 0x32), (0x36, 0x2B),
    (0x37, 0x2F), (0x38, 0x2C), (0x39, 0x39),
    (0x3A, 0x7A), (0x3B, 0x78), (0x3C, 0x63), (0x3D, 0x76), (0x3E, 0x60), (0x3F, 0x61), (0x40, 0x62),
    (0x41, 0x64), (0x42, 0x65), (0x43, 0x6D), (0x44, 0x67), (0x45, 0x6F),
    (0x46, 0x69), (0x47, 0x6B), (0x48, 0x71), // PrintScreen ScrollLock Pause = F13 F14 F15, as Apple keyboards label them
    (0x49, 0x72), (0x4A, 0x73), (0x4B, 0x74), (0x4C, 0x75), (0x4D, 0x77), (0x4E, 0x79),
    (0x4F, 0x7C), (0x50, 0x7B), (0x51, 0x7D), (0x52, 0x7E),
    (0x53, 0x47), (0x54, 0x4B), (0x55, 0x43), (0x56, 0x4E), (0x57, 0x45), (0x58, 0x4C), (0x59, 0x53),
    (0x5A, 0x54), (0x5B, 0x55), (0x5C, 0x56), (0x5D, 0x57), (0x5E, 0x58), (0x5F, 0x59), (0x60, 0x5B),
    (0x61, 0x5C), (0x62, 0x52), (0x63, 0x41),
    (0x64, 0x0A), (0x65, 0x6E), (0x7F, 0x4A), (0x80, 0x48), (0x81, 0x49), (0x87, 0x5E), (0x89, 0x5D),
    (0xE0, 0x3B), (0xE1, 0x38), (0xE2, 0x3A), (0xE3, 0x37), (0xE4, 0x3E), (0xE5, 0x3C), (0xE6, 0x3D), (0xE7, 0x36),
];

fn hid_of(code: u16) -> Option<u16> {
    KEYS.iter().find(|k| k.1 == code).map(|k| k.0)
}

fn code_of(hid: u16) -> Option<u16> {
    KEYS.iter().find(|k| k.0 == hid).map(|k| k.1)
}

/// The device-specific flag bit of each modifier key: tells a press from a release.
fn modifier_bit(code: u16) -> Option<u64> {
    Some(match code {
        0x3B => 0x0001, // left control
        0x38 => 0x0002, // left shift
        0x3C => 0x0004, // right shift
        0x37 => 0x0008, // left command
        0x36 => 0x0010, // right command
        0x3A => 0x0020, // left option
        0x3D => 0x0040, // right option
        0x3E => 0x2000, // right control
        _ => return None,
    })
}

fn send(e: Ev) {
    if let Some(t) = TX.get() {
        let _ = t.send(e);
    }
}

unsafe extern "C" {
    fn CGEventTapEnable(tap: *const std::ffi::c_void, enable: bool);
}

fn on_event(ty: CGEventType, e: &CGEvent) -> CallbackResult {
    use CGEventType::*;
    if matches!(ty, TapDisabledByTimeout | TapDisabledByUserInput) {
        let p = TAP_PORT.load(SeqCst);
        if p != 0 {
            unsafe { CGEventTapEnable(p as *const _, true) };
        }
        return CallbackResult::Keep;
    }
    if e.get_integer_value_field(EventField::EVENT_SOURCE_USER_DATA) == MAGIC {
        return CallbackResult::Keep; // our own replay of a peer's input
    }
    if let Some((h, down)) = key_of(ty, e) {
        if crate::escape::key(h, down) {
            return CallbackResult::Drop;
        }
    }
    let grabbed = GRABBED.load(SeqCst);
    let dx = e.get_integer_value_field(EventField::MOUSE_EVENT_DELTA_X) as i32;
    let dy = e.get_integer_value_field(EventField::MOUSE_EVENT_DELTA_Y) as i32;
    if !grabbed {
        if matches!(ty, MouseMoved | LeftMouseDragged | RightMouseDragged | OtherMouseDragged) {
            let p = e.location();
            send(Ev::LocalMotion { pos: (p.x as i32, p.y as i32), d: (dx, dy), held: !matches!(ty, MouseMoved) });
        }
        return CallbackResult::Keep;
    }
    match ty {
        MouseMoved | LeftMouseDragged | RightMouseDragged | OtherMouseDragged => {
            if dx != 0 || dy != 0 {
                send(Ev::Delta(dx, dy));
            }
        }
        LeftMouseDown => send(Ev::Button(1, true)),
        LeftMouseUp => send(Ev::Button(1, false)),
        RightMouseDown => send(Ev::Button(3, true)),
        RightMouseUp => send(Ev::Button(3, false)),
        OtherMouseDown | OtherMouseUp => {
            let b = match e.get_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER) {
                2 => 2,
                3 => 8,
                4 => 9,
                _ => return CallbackResult::Drop,
            };
            send(Ev::Button(b, matches!(ty, OtherMouseDown)));
        }
        ScrollWheel => {
            // pixels: trackpads scroll in small steps that whole lines would lose; ~10 px per notch
            let y = e.get_integer_value_field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_1) as i32;
            let x = e.get_integer_value_field(EventField::SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS_2) as i32;
            if x != 0 || y != 0 {
                send(Ev::Wheel(-x * 12, y * 12));
            }
        }
        KeyDown | KeyUp | FlagsChanged => {
            if let Some((h, down)) = key_of(ty, e) {
                send(Ev::Key(h, down));
            }
        }
        _ => return CallbackResult::Keep,
    }
    CallbackResult::Drop // the cursor is on another device
}

/// A key event as (HID usage, pressed). Read once per event: Caps Lock state is tracked here.
fn key_of(ty: CGEventType, e: &CGEvent) -> Option<(u16, bool)> {
    use CGEventType::*;
    let code = e.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u16;
    match ty {
        KeyDown | KeyUp => hid_of(code).map(|h| (h, matches!(ty, KeyDown))),
        // shortcut: Caps Lock is reported once per state change; press/release is inferred
        // by alternating. Check on a Mac whether release events arrive.
        FlagsChanged if code == 0x39 => Some((0x39, !CAPS_DOWN.fetch_xor(true, SeqCst))),
        FlagsChanged => Some((hid_of(code)?, e.get_flags().bits() & modifier_bit(code)? != 0)),
        _ => None,
    }
}

fn tap_thread() {
    use CGEventType::*;
    let types = vec![
        MouseMoved, LeftMouseDown, LeftMouseUp, RightMouseDown, RightMouseUp, OtherMouseDown, OtherMouseUp,
        LeftMouseDragged, RightMouseDragged, OtherMouseDragged, ScrollWheel, KeyDown, KeyUp, FlagsChanged,
    ];
    let tap = CGEventTap::new(CGEventTapLocation::HID, CGEventTapPlacement::HeadInsertEventTap, CGEventTapOptions::Default, types, |_, ty, e| on_event(ty, e));
    let Ok(tap) = tap else {
        crate::log!("macOS: no event tap. Allow HyphaShare in System Settings → Privacy & Security → Accessibility and Input Monitoring, then restart it");
        return;
    };
    TAP_PORT.store(core_foundation::base::TCFType::as_concrete_TypeRef(tap.mach_port()) as usize, SeqCst);
    let Ok(src) = tap.mach_port().create_runloop_source(0) else { return };
    CFRunLoop::get_current().add_source(&src, unsafe { kCFRunLoopCommonModes });
    tap.enable();
    CFRunLoop::run_current();
}

fn source() -> Option<CGEventSource> {
    CGEventSource::new(CGEventSourceStateID::HIDSystemState).ok()
}

fn post(e: CGEvent) {
    e.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, MAGIC);
    e.post(CGEventTapLocation::HID);
}

pub struct Mac {
    /// last click (button, when, count): macOS only counts double-clicks it is told about
    click: Mutex<(u8, Instant, i64)>,
}

impl Mac {
    pub fn start(tx: Sender<Ev>) -> Result<Arc<dyn Platform>, String> {
        TX.set(tx.clone()).map_err(|_| "already started")?;
        std::thread::spawn(tap_thread);
        std::thread::spawn(move || {
            let mut last = pasteboard_count();
            loop {
                std::thread::sleep(Duration::from_millis(300));
                let n = pasteboard_count();
                if n != last {
                    last = n;
                    let _ = tx.send(Ev::ClipChanged);
                }
            }
        });
        Ok(Arc::new(Mac { click: Mutex::new((0, Instant::now(), 0)) }))
    }
}

fn pasteboard_count() -> isize {
    objc2_app_kit::NSPasteboard::generalPasteboard().changeCount()
}

fn mouse_point() -> CGPoint {
    CGPoint::new(LAST_X.load(SeqCst) as f64, LAST_Y.load(SeqCst) as f64)
}

impl Platform for Mac {
    fn monitors(&self) -> Vec<Mon> {
        let ids = CGDisplay::active_displays().unwrap_or_default();
        ids.into_iter()
            .map(|id| {
                let d = CGDisplay::new(id);
                let b = d.bounds();
                let name = if d.is_builtin() { "Built-in".to_string() } else { format!("Display {id}") };
                Mon { name, x: b.origin.x as i32, y: b.origin.y as i32, w: b.size.width as i32, h: b.size.height as i32 }
            })
            .collect()
    }

    fn grab(&self, park: (i32, i32)) -> bool {
        let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(park.0 as f64, park.1 as f64));
        // the cursor stays put while motion still arrives as deltas
        let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(false);
        // shortcut: macOS may refuse to hide the cursor for an app in the background; then it stays visible, parked
        let _ = CGDisplay::main().hide_cursor();
        GRABBED.store(true, SeqCst);
        true
    }

    fn ungrab(&self, to: (i32, i32)) {
        GRABBED.store(false, SeqCst);
        let _ = CGDisplay::associate_mouse_and_mouse_cursor_position(true);
        let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(to.0 as f64, to.1 as f64));
        let _ = CGDisplay::main().show_cursor();
    }

    fn warp(&self, to: (i32, i32)) {
        let _ = CGDisplay::warp_mouse_cursor_position(CGPoint::new(to.0 as f64, to.1 as f64));
    }

    fn inject(&self, m: &Msg) {
        let Some(src) = source() else { return };
        match *m {
            Msg::Move { x, y } => {
                let (px, py) = (LAST_X.swap(x, SeqCst), LAST_Y.swap(y, SeqCst));
                let held = BUTTONS.load(SeqCst);
                let (ty, btn) = if held & 1 != 0 {
                    (CGEventType::LeftMouseDragged, CGMouseButton::Left)
                } else if held & 4 != 0 {
                    (CGEventType::RightMouseDragged, CGMouseButton::Right)
                } else if held != 0 {
                    (CGEventType::OtherMouseDragged, CGMouseButton::Center)
                } else {
                    (CGEventType::MouseMoved, CGMouseButton::Left)
                };
                if let Ok(e) = CGEvent::new_mouse_event(src, ty, CGPoint::new(x as f64, y as f64), btn) {
                    e.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_X, (x - px) as i64);
                    e.set_integer_value_field(EventField::MOUSE_EVENT_DELTA_Y, (y - py) as i64);
                    post(e);
                }
            }
            Msg::Button { b, down } => {
                let (ty, btn, num, bit) = match (b, down) {
                    (1, true) => (CGEventType::LeftMouseDown, CGMouseButton::Left, 0, 1),
                    (1, false) => (CGEventType::LeftMouseUp, CGMouseButton::Left, 0, 1),
                    (3, true) => (CGEventType::RightMouseDown, CGMouseButton::Right, 1, 4),
                    (3, false) => (CGEventType::RightMouseUp, CGMouseButton::Right, 1, 4),
                    (2 | 8 | 9, d) => {
                        let num = match b {
                            2 => 2,
                            8 => 3,
                            _ => 4,
                        };
                        (if d { CGEventType::OtherMouseDown } else { CGEventType::OtherMouseUp }, CGMouseButton::Center, num, 2)
                    }
                    _ => return,
                };
                if down { BUTTONS.fetch_or(bit, SeqCst) } else { BUTTONS.fetch_and(!bit, SeqCst) };
                let count = {
                    let mut c = self.click.lock().unwrap();
                    if down {
                        let again = c.0 == b && c.1.elapsed() < Duration::from_millis(500);
                        *c = (b, Instant::now(), if again { c.2 + 1 } else { 1 });
                    }
                    c.2
                };
                if let Ok(e) = CGEvent::new_mouse_event(src, ty, mouse_point(), btn) {
                    e.set_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER, num);
                    e.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, count);
                    post(e);
                }
            }
            Msg::Wheel { dx, dy } => {
                // 120 = one notch = one line
                if let Ok(e) = CGEvent::new_scroll_event(src, ScrollEventUnit::LINE, 2, dy / 120, -dx / 120, 0) {
                    post(e);
                }
            }
            Msg::Key { hid, down } => {
                if hid == keymap::HANGUL {
                    if down {
                        SWITCH_LANG.store(true, SeqCst);
                    }
                    return;
                }
                let Some(code) = code_of(hid) else { return };
                if let Ok(e) = CGEvent::new_keyboard_event(src, code, down) {
                    post(e);
                }
            }
            _ => {}
        }
    }

    /// shortcut: remote files are downloaded whole before they reach the clipboard (no paste-time
    /// fetching like Windows/Linux); upgrade with a File Provider if big copies feel slow.
    fn set_remote_files(&self, offer: &crate::vfs::Offer, _text: &str, read: crate::vfs::Reader) -> bool {
        let o = offer.clone();
        std::thread::spawn(move || match download(&o, &read) {
            Ok(paths) => {
                if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set().file_list(&paths)) {
                    crate::log!("files on clipboard: {e}");
                }
            }
            Err(e) => crate::log!("fetching files: {e}"),
        });
        true
    }
}

fn download(o: &crate::vfs::Offer, read: &crate::vfs::Reader) -> std::io::Result<Vec<std::path::PathBuf>> {
    let base = crate::config::dir(dirs::cache_dir).join("recv").join(format!("{:x}", o.xfer));
    let join = |rel: &str| crate::clip::safe_join(&base, rel).ok_or_else(|| std::io::Error::other("bad path"));
    for d in &o.dirs {
        std::fs::create_dir_all(join(d)?)?;
    }
    for (idx, (rel, size)) in o.files.iter().enumerate() {
        let p = join(rel)?;
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut f = std::fs::File::create(&p)?;
        let mut off = 0u64;
        while off < *size {
            let chunk = read(idx as u32, off, (*size - off).min(4 << 20) as u32)?;
            if chunk.is_empty() {
                break;
            }
            std::io::Write::write_all(&mut f, &chunk)?;
            off += chunk.len() as u64;
        }
    }
    o.roots.iter().map(|r| join(r)).collect()
}

/// Work that macOS wants on the main thread; called from the tray loop.
pub fn main_thread_work() {
    if SWITCH_LANG.swap(false, SeqCst) {
        next_input_source();
    }
}

/// Switch to the next enabled keyboard input source (what Caps Lock / Ctrl+Space do).
fn next_input_source() {
    use core_foundation::array::{CFArray, CFArrayRef};
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::string::{CFString, CFStringRef};
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        static kTISPropertyInputSourceCategory: CFStringRef;
        static kTISCategoryKeyboardInputSource: CFStringRef;
        static kTISPropertyInputSourceIsSelectCapable: CFStringRef;
        static kTISPropertyInputSourceID: CFStringRef;
        fn TISCreateInputSourceList(props: CFDictionaryRef, include_all: bool) -> CFArrayRef;
        fn TISCopyCurrentKeyboardInputSource() -> *const std::ffi::c_void;
        fn TISGetInputSourceProperty(src: *const std::ffi::c_void, key: CFStringRef) -> *const std::ffi::c_void;
        fn TISSelectInputSource(src: *const std::ffi::c_void) -> i32;
    }
    unsafe {
        let filter = CFDictionary::<CFString, CFType>::from_CFType_pairs(&[
            (CFString::wrap_under_get_rule(kTISPropertyInputSourceCategory), CFString::wrap_under_get_rule(kTISCategoryKeyboardInputSource).as_CFType()),
            (CFString::wrap_under_get_rule(kTISPropertyInputSourceIsSelectCapable), CFBoolean::true_value().as_CFType()),
        ]);
        let list = TISCreateInputSourceList(filter.as_concrete_TypeRef(), false);
        if list.is_null() {
            return;
        }
        let list: CFArray<CFType> = CFArray::wrap_under_create_rule(list);
        let id = |s: *const std::ffi::c_void| {
            let p = TISGetInputSourceProperty(s, kTISPropertyInputSourceID);
            if p.is_null() { String::new() } else { CFString::wrap_under_get_rule(p as CFStringRef).to_string() }
        };
        let cur = TISCopyCurrentKeyboardInputSource();
        let cur_id = if cur.is_null() { String::new() } else { id(cur) };
        if !cur.is_null() {
            core_foundation::base::CFRelease(cur);
        }
        let ids: Vec<String> = list.iter().map(|s| id(s.as_CFTypeRef())).collect();
        if ids.len() < 2 {
            return;
        }
        let next = ids.iter().position(|i| *i == cur_id).map_or(0, |i| (i + 1) % ids.len());
        if let Some(s) = list.get(next as isize) {
            TISSelectInputSource(s.as_CFTypeRef());
        }
    }
}
