//! X11: XInput2 raw motion to spot edge pushes, pointer/keyboard grab while the cursor is away,
//! XTest to replay peer input, XFixes for clipboard-owner changes.
use super::Platform;
use crate::keymap;
use crate::layout::Mon;
use crate::proto::{Ev, Msg};
use crossbeam_channel::Sender;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::CURRENT_TIME;
use x11rb::NONE;

pub fn pointer_area() -> Option<((i32, i32), Mon)> {
    let (c, screen) = x11rb::connect(None).ok()?;
    let root = c.setup().roots[screen].root;
    let p = c.query_pointer(root).ok()?.reply().ok()?;
    let (x, y) = (p.root_x as i32, p.root_y as i32);
    let ms = c.randr_get_monitors(root, true).ok()?.reply().ok()?.monitors;
    let m = ms.iter().find(|m| x >= m.x as i32 && y >= m.y as i32 && x < m.x as i32 + m.width as i32 && y < m.y as i32 + m.height as i32)?;
    // shortcut: whole monitor, panels not subtracted; read _NET_WORKAREA if a panel gets covered
    Some(((x, y), Mon { name: String::new(), x: m.x as i32, y: m.y as i32, w: m.width as i32, h: m.height as i32 }))
}

pub struct X {
    c: RustConnection,
    root: Window,
    grabbed: AtomicBool,
    center: Mutex<(i32, i32)>,
    /// keycodes the user mapped to Hangul/Hanja
    ime: HashMap<u8, u16>,
    wheel: Mutex<(i32, i32)>,
    /// our own clipboard owner for files (arboard cannot offer Nautilus' format)
    win: Window,
    atoms: Atoms,
    /// file URIs and the text pasted outside file managers
    files: Mutex<Option<(Vec<String>, String)>>,
    /// keycode of "v", for the Super+V history hotkey
    v_key: u8,
}

#[derive(Clone, Copy)]
struct Atoms {
    clipboard: Atom,
    targets: Atom,
    gnome: Atom,
    uri: Atom,
    utf8: Atom,
}

/// file:// URI with everything outside the unreserved set percent-encoded (spaces, Hangul, ...)
fn file_uri(p: &std::path::Path) -> String {
    let mut s = String::from("file://");
    for b in p.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

impl X {
    pub fn start(tx: Sender<Ev>) -> Result<Arc<dyn Platform>, String> {
        let (c, screen) = x11rb::connect(None).map_err(|e| format!("cannot connect to X11 (Wayland sessions are not supported): {e}"))?;
        let root = c.setup().roots[screen].root;
        let e = |e: &dyn std::fmt::Display| e.to_string();
        c.xinput_xi_query_version(2, 2).map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?;
        c.xfixes_query_version(5, 0).map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?;
        let mask = xinput::EventMask { deviceid: 1, mask: vec![xinput::XIEventMask::RAW_MOTION] }; // 1 = all master devices
        c.xinput_xi_select_events(root, &[mask]).map_err(|x| e(&x))?;
        let atom = |n: &[u8]| -> Result<Atom, String> { Ok(c.intern_atom(false, n).map_err(|x| e(&x))?.reply().map_err(|x| e(&x))?.atom) };
        let atoms = Atoms {
            clipboard: atom(b"CLIPBOARD")?,
            targets: atom(b"TARGETS")?,
            gnome: atom(b"x-special/gnome-copied-files")?,
            uri: atom(b"text/uri-list")?,
            utf8: atom(b"UTF8_STRING")?,
        };
        let clipboard = atoms.clipboard;
        let win = c.generate_id().map_err(|x| e(&x))?;
        c.create_window(0, win, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new()).map_err(|x| e(&x))?;
        c.xfixes_select_selection_input(root, clipboard, SelectionEventMask::SET_SELECTION_OWNER).map_err(|x| e(&x))?;

        // our own XTest injections must not count as the user pushing an edge
        let xtest_dev: Vec<u16> = c
            .xinput_xi_query_device(0u16)
            .ok()
            .and_then(|r| r.reply().ok())
            .map(|r| r.infos.iter().filter(|d| String::from_utf8_lossy(&d.name).contains("XTEST")).map(|d| d.deviceid).collect())
            .unwrap_or_default();

        let mut ime = HashMap::new();
        let mut v_key = 0u8;
        let (min, max) = (c.setup().min_keycode, c.setup().max_keycode);
        if let Ok(m) = c.get_keyboard_mapping(min, max - min + 1).map_err(|x| e(&x))?.reply() {
            let per = m.keysyms_per_keycode as usize;
            for (i, syms) in m.keysyms.chunks(per.max(1)).enumerate() {
                let kc = min + i as u8;
                if syms.first() == Some(&0x76) {
                    v_key = kc;
                }
                if syms.contains(&0xff31) {
                    ime.insert(kc, keymap::HANGUL);
                } else if syms.contains(&0xff34) {
                    ime.insert(kc, keymap::HANJA);
                }
            }
        }
        c.flush().map_err(|x| e(&x))?;
        let x = Arc::new(X { c, root, grabbed: AtomicBool::new(false), center: Mutex::new((0, 0)), ime, wheel: Mutex::new((0, 0)), win, atoms, files: Mutex::new(None), v_key });
        // Super+V opens the clipboard history; with Caps/Num Lock on too
        if v_key != 0 {
            let super_ = u16::from(ModMask::M4);
            let mut ok = true;
            for extra in [0u16, u16::from(ModMask::LOCK), u16::from(ModMask::M2), u16::from(ModMask::LOCK) | u16::from(ModMask::M2)] {
                let r = x.c.grab_key(true, root, ModMask::from(super_ | extra), v_key, GrabMode::ASYNC, GrabMode::ASYNC);
                ok &= r.map(|c| c.check().is_ok()).unwrap_or(false);
            }
            if !ok {
                crate::log!("Super+V is taken by another program; use the tray menu for clipboard history");
            } else {
                crate::log!("Super+V hotkey ready (keycode {v_key})");
            }
        }
        let xx = x.clone();
        std::thread::spawn(move || xx.events(tx, xtest_dev));
        Ok(x)
    }

    fn hid_of(&self, kc: u8) -> Option<u16> {
        self.ime.get(&kc).copied().or_else(|| keymap::hid_from_evdev(kc as u16 - 8))
    }

    fn events(&self, tx: Sender<Ev>, xtest_dev: Vec<u16>) {
        while let Ok(ev) = self.c.wait_for_event() {
            let grabbed = self.grabbed.load(SeqCst);
            let send = |e| {
                let _ = tx.send(e);
            };
            match ev {
                Event::XinputRawMotion(r) if !grabbed && !xtest_dev.contains(&r.sourceid) => {
                    // sign of the raw deltas for axes 0 (x) and 1 (y)
                    let (mut d, mut k) = ((0, 0), 0);
                    for bit in 0..2 {
                        if r.valuator_mask.first().is_some_and(|m| m & (1 << bit) != 0) {
                            let v = &r.axisvalues_raw[k];
                            let s = if v.integral < 0 { -1 } else if v.integral > 0 || v.frac > 0 { 1 } else { 0 };
                            if bit == 0 { d.0 = s } else { d.1 = s }
                            k += 1;
                        }
                    }
                    if let Ok(Ok(p)) = self.c.query_pointer(self.root).map(|c| c.reply()) {
                        let held = u16::from(p.mask) & (u16::from(KeyButMask::BUTTON1) | u16::from(KeyButMask::BUTTON2) | u16::from(KeyButMask::BUTTON3)) != 0;
                        send(Ev::LocalMotion { pos: (p.root_x as i32, p.root_y as i32), d, held });
                    }
                }
                Event::MotionNotify(m) if grabbed => {
                    let c = *self.center.lock().unwrap();
                    let (x, y) = (m.root_x as i32, m.root_y as i32);
                    if (x, y) != c {
                        send(Ev::Delta(x - c.0, y - c.1));
                        self.warp(c);
                    }
                }
                Event::ButtonPress(b) if grabbed => match b.detail {
                    4 => send(Ev::Wheel(0, 120)),
                    5 => send(Ev::Wheel(0, -120)),
                    6 => send(Ev::Wheel(-120, 0)),
                    7 => send(Ev::Wheel(120, 0)),
                    n => send(Ev::Button(n, true)),
                },
                Event::ButtonRelease(b) if grabbed && !(4..=7).contains(&b.detail) => send(Ev::Button(b.detail, false)),
                Event::KeyPress(k) if !grabbed && k.detail == self.v_key && u16::from(k.state) & u16::from(ModMask::M4) != 0 => send(Ev::ShowHistory),
                // keys reach us only while grabbed, which is when the escape keys matter
                Event::KeyPress(k) if grabbed => {
                    if let Some(h) = self.hid_of(k.detail).filter(|h| !crate::escape::key(*h, true)) {
                        send(Ev::Key(h, true))
                    }
                }
                Event::KeyRelease(k) if grabbed => {
                    if let Some(h) = self.hid_of(k.detail) {
                        crate::escape::key(h, false);
                        send(Ev::Key(h, false))
                    }
                }
                Event::XfixesSelectionNotify(_) => send(Ev::ClipChanged),
                Event::SelectionClear(_) => *self.files.lock().unwrap() = None,
                Event::SelectionRequest(req) => self.answer(req),
                _ => {}
            }
        }
        crate::log!("X11 connection closed");
    }
}

impl X {
    fn answer(&self, req: SelectionRequestEvent) {
        let a = self.atoms;
        let files = self.files.lock().unwrap().clone();
        let mut prop = req.property;
        match files {
            Some(_) if req.target == a.targets => {
                let t = [a.targets, a.gnome, a.uri, a.utf8];
                let _ = self.c.change_property32(PropMode::REPLACE, req.requestor, req.property, AtomEnum::ATOM, &t);
            }
            Some((u, _)) if req.target == a.gnome => {
                let body = format!("copy\n{}", u.join("\n"));
                let _ = self.c.change_property8(PropMode::REPLACE, req.requestor, req.property, a.gnome, body.as_bytes());
            }
            Some((u, _)) if req.target == a.uri => {
                let body = u.join("\r\n");
                let _ = self.c.change_property8(PropMode::REPLACE, req.requestor, req.property, req.target, body.as_bytes());
            }
            Some((_, text)) if req.target == a.utf8 => {
                let _ = self.c.change_property8(PropMode::REPLACE, req.requestor, req.property, req.target, text.as_bytes());
            }
            _ => prop = x11rb::NONE,
        }
        let ev = SelectionNotifyEvent { response_type: SELECTION_NOTIFY_EVENT, sequence: 0, time: req.time, requestor: req.requestor, selection: req.selection, target: req.target, property: prop };
        let _ = self.c.send_event(false, req.requestor, EventMask::NO_EVENT, ev);
        let _ = self.c.flush();
    }
}

impl Platform for X {
    fn set_files(&self, paths: &[std::path::PathBuf], text: &str) -> bool {
        *self.files.lock().unwrap() = Some((paths.iter().map(|p| file_uri(p)).collect(), text.to_string()));
        let _ = self.c.set_selection_owner(self.win, self.atoms.clipboard, CURRENT_TIME);
        let _ = self.c.flush();
        true
    }

    fn monitors(&self) -> Vec<Mon> {
        let Ok(Ok(r)) = self.c.randr_get_monitors(self.root, true).map(|c| c.reply()) else { return vec![] };
        r.monitors
            .iter()
            .map(|m| {
                let name = self.c.get_atom_name(m.name).ok().and_then(|c| c.reply().ok()).map(|a| String::from_utf8_lossy(&a.name).to_string()).unwrap_or_default();
                Mon { name, x: m.x as i32, y: m.y as i32, w: m.width as i32, h: m.height as i32 }
            })
            .collect()
    }

    fn grab(&self, park: (i32, i32)) -> bool {
        let mask = EventMask::POINTER_MOTION | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE;
        // another client (an open menu, a drag) may hold a grab for a moment; retry each until it holds
        let (mut p, mut k) = (None, None);
        for _ in 0..40 {
            if p != Some(GrabStatus::SUCCESS) {
                p = self.c.grab_pointer(false, self.root, mask, GrabMode::ASYNC, GrabMode::ASYNC, NONE, NONE, CURRENT_TIME).ok().and_then(|c| c.reply().ok()).map(|r| r.status);
            }
            if k != Some(GrabStatus::SUCCESS) {
                k = self.c.grab_keyboard(false, self.root, CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC).ok().and_then(|c| c.reply().ok()).map(|r| r.status);
            }
            if p == Some(GrabStatus::SUCCESS) && k == Some(GrabStatus::SUCCESS) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        if p != Some(GrabStatus::SUCCESS) || k != Some(GrabStatus::SUCCESS) {
            crate::log!("grab incomplete: pointer {p:?}, keyboard {k:?}");
        }
        if p != Some(GrabStatus::SUCCESS) {
            // without the mouse the cursor would vanish while still moving here
            let _ = self.c.ungrab_keyboard(CURRENT_TIME);
            let _ = self.c.flush();
            return false;
        }
        *self.center.lock().unwrap() = park;
        self.warp(park);
        let _ = self.c.xfixes_hide_cursor(self.root);
        self.grabbed.store(true, SeqCst);
        let _ = self.c.flush();
        true
    }

    fn ungrab(&self, to: (i32, i32)) {
        self.grabbed.store(false, SeqCst);
        let _ = self.c.ungrab_pointer(CURRENT_TIME);
        let _ = self.c.ungrab_keyboard(CURRENT_TIME);
        let _ = self.c.xfixes_show_cursor(self.root);
        self.warp(to);
    }

    fn warp(&self, to: (i32, i32)) {
        let _ = self.c.warp_pointer(NONE, self.root, 0, 0, 0, 0, to.0 as i16, to.1 as i16);
        let _ = self.c.flush();
    }

    fn inject(&self, m: &Msg) {
        let fake = |t: u8, detail: u8, x: i16, y: i16| {
            let _ = self.c.xtest_fake_input(t, detail, CURRENT_TIME, self.root, x, y, 0);
        };
        match *m {
            Msg::Move { x, y } => fake(MOTION_NOTIFY_EVENT, 0, x as i16, y as i16),
            Msg::Button { b, down } => fake(if down { BUTTON_PRESS_EVENT } else { BUTTON_RELEASE_EVENT }, b, 0, 0),
            Msg::Wheel { dx, dy } => {
                let mut w = self.wheel.lock().unwrap();
                w.0 += dx;
                w.1 += dy;
                let click = |acc: &mut i32, pos: u8, neg: u8| {
                    while acc.abs() >= 120 {
                        let b = if *acc > 0 { pos } else { neg };
                        fake(BUTTON_PRESS_EVENT, b, 0, 0);
                        fake(BUTTON_RELEASE_EVENT, b, 0, 0);
                        *acc -= 120 * acc.signum();
                    }
                };
                click(&mut w.1, 4, 5);
                click(&mut w.0, 7, 6);
            }
            Msg::Key { hid, down } => {
                if let Some(ev) = keymap::evdev_from_hid(hid) {
                    fake(if down { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT }, (ev + 8) as u8, 0, 0);
                }
            }
            _ => {}
        }
        let _ = self.c.flush();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn uri_escapes_spaces_and_hangul() {
        assert_eq!(super::file_uri(std::path::Path::new("/a b/한.txt")), "file:///a%20b/%ED%95%9C.txt");
    }
}
