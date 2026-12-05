//! Dragging a clipboard-history item out of the picker into another app, like CopyQ.
//! Text goes as text. Images and files go as files, as image data and as their paths, and the
//! drop target takes what it understands: an image field gets the image, a file manager the
//! file, a text editor or terminal the path.
use std::path::PathBuf;

#[cfg_attr(target_os = "macos", allow(dead_code))] // no drag-out on macOS yet
pub enum Drag {
    Text(String),
    Files(Vec<PathBuf>),
    /// a history image, stored as this PNG file
    Image(PathBuf),
    /// files on another device (Windows: virtual files read when dropped)
    #[cfg(not(target_os = "linux"))]
    Remote(crate::vfs::Offer, crate::vfs::Reader, String),
}

/// Runs the drag (Linux: in the background) and reports whether something accepted the drop.
#[cfg(target_os = "linux")]
pub fn start(d: Drag, done: impl FnOnce(bool) + Send + 'static) {
    std::thread::spawn(move || {
        let ok = linux::run(&d).unwrap_or_else(|e| {
            crate::log!("drag: {e}");
            false
        });
        done(ok);
    });
}

/// Runs the drag (Windows: blocks this UI thread until the drop) and reports whether it was accepted.
#[cfg(windows)]
pub fn start(d: Drag, done: impl FnOnce(bool) + Send + 'static) {
    let ok = win::run(d).unwrap_or_else(|e| {
        crate::log!("drag: {e}");
        false
    });
    done(ok);
}

/// shortcut: no dragging out of the history window on macOS yet; add an NSDraggingSource if asked.
#[cfg(target_os = "macos")]
pub fn start(_d: Drag, done: impl FnOnce(bool) + Send + 'static) {
    done(false);
}

/// Editors and terminals open a dropped file instead of inserting its path, so these get
/// text only. Matched against the X11 window class, or the Windows window class / program name.
#[cfg_attr(target_os = "macos", allow(dead_code))]
const TEXT_APPS: &[&str] = &[
    "gedit", "gnome-text-editor", "org.gnome.texteditor", "mousepad", "kate", "kwrite", "xed", "pluma", "code", "code-oss",
    "sublime_text", "gnome-terminal-server", "org.gnome.console", "kgx", "konsole", "xfce4-terminal", "tilix", "terminator",
    "alacritty", "kitty", "wezterm", "notepad", "notepad++", "windowsterminal", "cmd", "powershell", "pwsh", "conhost",
    "openconsole", "edit", "richedit20w", "richedit50w", "richeditd2dpt", "consolewindowclass", "cascadia_hosting_window_class",
];

#[cfg_attr(target_os = "macos", allow(dead_code))]
fn text_app(name: &str) -> bool {
    let n = name.to_lowercase();
    let n = n.strip_suffix(".exe").unwrap_or(&n);
    TEXT_APPS.contains(&n)
}

/// file:// URI, percent-encoding every byte except unreserved characters and '/'.
#[cfg(target_os = "linux")]
fn file_uri(p: &std::path::Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::from("file://");
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s
}

#[cfg(target_os = "linux")]
mod linux {
    //! XDND source. The picker window already holds the mouse (its button is down), so instead
    //! of grabbing we poll the pointer and talk to whatever drop target is under it.
    use super::{Drag, file_uri};
    use std::time::{Duration, Instant};
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::*;
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;
    use x11rb::{CURRENT_TIME, NONE};

    x11rb::atom_manager! {
        Atoms: AtomsCookie {
            XdndAware, XdndSelection, XdndEnter, XdndPosition, XdndStatus, XdndLeave, XdndDrop,
            XdndFinished, XdndActionCopy, TARGETS, UTF8_STRING, _NET_WM_PID,
            XdndTypeList, WM_CLASS,
            URI_LIST: b"text/uri-list",
            IMAGE_PNG: b"image/png",
            TEXT_PLAIN_UTF8: b"text/plain;charset=utf-8",
            TEXT_PLAIN: b"text/plain",
        }
    }

    type Res<T> = Result<T, Box<dyn std::error::Error>>;

    struct Src<'a> {
        c: &'a RustConnection,
        a: Atoms,
        types: Vec<(Atom, Vec<u8>)>,
    }

    impl Src<'_> {
        fn msg(&self, to: Window, kind: Atom, data: [u32; 5]) -> Res<()> {
            self.c.send_event(false, to, EventMask::NO_EVENT, ClientMessageEvent::new(32, to, kind, data))?;
            self.c.flush()?;
            Ok(())
        }

        /// A drop target asks for the data in one of our formats.
        fn serve(&self, r: &SelectionRequestEvent) -> Res<()> {
            let prop = if r.property == NONE { r.target } else { r.property };
            let ok = if r.target == self.a.TARGETS {
                let list: Vec<u32> = self.types.iter().map(|t| t.0).chain([self.a.TARGETS]).collect();
                self.c.change_property32(PropMode::REPLACE, r.requestor, prop, AtomEnum::ATOM, &list)?;
                true
            } else if let Some((_, bytes)) = self.types.iter().find(|t| t.0 == r.target) {
                // shortcut: no INCR transfer, so text larger than the X request limit (~16 MB) fails; add INCR if that matters
                self.c.change_property8(PropMode::REPLACE, r.requestor, prop, r.target, bytes)?;
                true
            } else {
                false
            };
            let ev = SelectionNotifyEvent { response_type: SELECTION_NOTIFY_EVENT, sequence: 0, time: r.time, requestor: r.requestor, selection: r.selection, target: r.target, property: if ok { prop } else { NONE } };
            self.c.send_event(false, r.requestor, EventMask::NO_EVENT, ev)?;
            self.c.flush()?;
            Ok(())
        }

        /// The drop-aware window under the pointer and its XDND version; none over our own windows.
        fn target_at(&self, root: Window) -> Res<Option<(Window, u32)>> {
            let mut w = root;
            for _ in 0..12 {
                let child = self.c.query_pointer(w)?.reply()?.child;
                if child == NONE {
                    return Ok(None);
                }
                let aware = self.c.get_property(false, child, self.a.XdndAware, AtomEnum::ATOM, 0, 1)?.reply()?;
                if let Some(v) = aware.value32().and_then(|mut i| i.next()) {
                    let pid = self.c.get_property(false, child, self.a._NET_WM_PID, AtomEnum::CARDINAL, 0, 1)?.reply()?;
                    let mine = pid.value32().and_then(|mut i| i.next()) == Some(std::process::id());
                    return Ok(if mine { None } else { Some((child, v)) });
                }
                w = child;
            }
            Ok(None)
        }

        /// Handle events until `stop` says so or the time runs out.
        fn pump(&self, until: Instant, mut stop: impl FnMut(&Event) -> bool) -> Res<bool> {
            while Instant::now() < until {
                match self.c.poll_for_event()? {
                    Some(Event::SelectionRequest(r)) => self.serve(&r)?,
                    Some(e) if stop(&e) => return Ok(true),
                    Some(_) => {}
                    None => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            Ok(false)
        }
    }

    pub fn run(d: &Drag) -> Res<bool> {
        let (c, screen) = x11rb::connect(None)?;
        let root = c.setup().roots[screen].root;
        let a = Atoms::new(&c)?.reply()?;
        let win = c.generate_id()?;
        c.create_window(0, win, root, -10, -10, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new())?;
        c.set_selection_owner(win, a.XdndSelection, CURRENT_TIME)?;
        let files = |ps: &[std::path::PathBuf]| {
            let uris: String = ps.iter().map(|p| file_uri(p) + "\r\n").collect();
            let plain = ps.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n");
            vec![(a.URI_LIST, uris.into_bytes()), (a.UTF8_STRING, plain.clone().into_bytes()), (a.TEXT_PLAIN_UTF8, plain.into_bytes())]
        };
        let types = match d {
            Drag::Text(t) => [a.UTF8_STRING, a.TEXT_PLAIN_UTF8, a.TEXT_PLAIN].map(|k| (k, t.clone().into_bytes())).to_vec(),
            Drag::Files(ps) => files(ps),
            Drag::Image(p) => {
                let mut v = files(std::slice::from_ref(p));
                v.insert(1, (a.IMAGE_PNG, std::fs::read(p)?));
                v
            }
        };
        let s = Src { c: &c, a, types };
        // what this target is offered: text only for editors and terminals
        let offer_for = |w: Window| -> Res<Vec<Atom>> {
            let class = c.get_property(false, w, a.WM_CLASS, AtomEnum::STRING, 0, 256)?.reply()?.value;
            let text_only = class.split(|b| *b == 0).any(|n| super::text_app(&String::from_utf8_lossy(n)));
            Ok(s.types.iter().map(|t| t.0).filter(|t| !text_only || (*t != a.URI_LIST && *t != a.IMAGE_PNG)).collect())
        };
        let status = |e: &Event, t: Window| match e {
            Event::ClientMessage(m) if m.type_ == a.XdndStatus && m.data.as_data32()[0] == t => Some(m.data.as_data32()[1] & 1 == 1),
            _ => None,
        };

        let mut target: Option<(Window, u32)> = None;
        let mut accepted = false;
        let mut waiting: Option<Instant> = None; // a position went out, its answer has not come back
        let mut last = (i16::MIN, i16::MIN);
        let give_up = Instant::now() + Duration::from_secs(120);
        loop {
            while let Some(e) = c.poll_for_event()? {
                if let Event::SelectionRequest(r) = &e {
                    s.serve(r)?;
                } else if let Some(ok) = target.and_then(|t| status(&e, t.0)) {
                    accepted = ok;
                    waiting = None;
                }
            }
            let q = c.query_pointer(root)?.reply()?;
            let held = u16::from(q.mask) & u16::from(KeyButMask::BUTTON1) != 0;
            let now = s.target_at(root)?;
            if now.map(|t| t.0) != target.map(|t| t.0) {
                if let Some((w, _)) = target {
                    s.msg(w, a.XdndLeave, [win, 0, 0, 0, 0])?;
                }
                if let Some((w, v)) = now {
                    let o = offer_for(w)?;
                    // more than three types go in a list on our window
                    c.change_property32(PropMode::REPLACE, win, a.XdndTypeList, AtomEnum::ATOM, &o)?;
                    let at = |i: usize| o.get(i).copied().unwrap_or(NONE);
                    s.msg(w, a.XdndEnter, [win, (v.min(5) << 24) | (o.len() > 3) as u32, at(0), at(1), at(2)])?;
                }
                (target, accepted, waiting, last) = (now, false, None, (i16::MIN, i16::MIN));
            }
            if !held || Instant::now() > give_up {
                break;
            }
            if let Some((w, _)) = target {
                let pos = (q.root_x, q.root_y);
                // one position at a time: the next goes out after the target answered (or went quiet)
                if pos != last && waiting.is_none_or(|t| t.elapsed() > Duration::from_millis(300)) {
                    s.msg(w, a.XdndPosition, [win, 0, ((pos.0 as u16 as u32) << 16) | pos.1 as u16 as u32, CURRENT_TIME, a.XdndActionCopy])?;
                    (last, waiting) = (pos, Some(Instant::now()));
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        let Some((w, _)) = target else { return Ok(false) };
        if waiting.is_some() {
            // the button came up right after a move: take the answer to that last position
            s.pump(Instant::now() + Duration::from_millis(300), |e| status(e, w).map(|ok| accepted = ok).is_some())?;
        }
        if !accepted {
            s.msg(w, a.XdndLeave, [win, 0, 0, 0, 0])?;
            return Ok(false);
        }
        s.msg(w, a.XdndDrop, [win, 0, CURRENT_TIME, 0, 0])?;
        // hand the data over until the target says it is done
        s.pump(Instant::now() + Duration::from_secs(10), |e| matches!(e, Event::ClientMessage(m) if m.type_ == a.XdndFinished))?;
        Ok(true)
    }
}

#[cfg(windows)]
mod win {
    use super::Drag;
    use crate::platform::vclip::{data_object, hglobal, medium_global};
    use windows::Win32::Foundation::*;
    use windows::Win32::System::Com::*;
    use windows::Win32::System::Ole::*;
    use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
    use windows::Win32::UI::Shell::{SHCreateDataObject, SHCreateStdEnumFmtEtc};
    use windows::core::*;

    const CF_UNICODETEXT: u16 = 13;
    const CF_HDROP: u16 = 15;

    /// Whether the window under the cursor belongs to a text editor or terminal.
    fn over_text_app() -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, POINT};
        use windows_sys::Win32::System::Threading::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        unsafe {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let mut h = WindowFromPoint(pt);
            let top = GetAncestor(h, GA_ROOT);
            while !h.is_null() {
                let mut buf = [0u16; 128];
                let n = GetClassNameW(h, buf.as_mut_ptr(), 128) as usize;
                if super::text_app(&String::from_utf16_lossy(&buf[..n])) {
                    return true;
                }
                h = GetParent(h);
            }
            let mut pid = 0;
            GetWindowThreadProcessId(top, &mut pid);
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if p.is_null() {
                return false;
            }
            let mut buf = [0u16; 520];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0;
            CloseHandle(p);
            ok && String::from_utf16_lossy(&buf[..len as usize]).rsplit('\\').next().is_some_and(super::text_app)
        }
    }

    /// Hands out everything the inner object holds, except files and image data while the
    /// cursor is over an editor or terminal (they would open the file instead of taking its path).
    #[implement(IDataObject)]
    struct Smart {
        inner: IDataObject,
        png: u16,
    }

    impl Smart {
        fn hidden(&self, cf: u16) -> bool {
            (cf == CF_HDROP || cf == self.png) && over_text_app()
        }
    }

    #[allow(non_snake_case)]
    impl IDataObject_Impl for Smart_Impl {
        fn GetData(&self, f: *const FORMATETC) -> Result<STGMEDIUM> {
            if self.hidden(unsafe { (*f).cfFormat }) {
                return Err(DV_E_FORMATETC.into());
            }
            unsafe { self.inner.GetData(f) }
        }

        fn GetDataHere(&self, f: *const FORMATETC, m: *mut STGMEDIUM) -> Result<()> {
            unsafe { self.inner.GetDataHere(f, m) }
        }

        fn QueryGetData(&self, f: *const FORMATETC) -> HRESULT {
            if self.hidden(unsafe { (*f).cfFormat }) {
                return DV_E_FORMATETC;
            }
            unsafe { self.inner.QueryGetData(f) }
        }

        fn GetCanonicalFormatEtc(&self, i: *const FORMATETC, o: *mut FORMATETC) -> HRESULT {
            unsafe { self.inner.GetCanonicalFormatEtc(i, o) }
        }

        fn SetData(&self, f: *const FORMATETC, m: *const STGMEDIUM, release: BOOL) -> Result<()> {
            unsafe { self.inner.SetData(f, m, release.as_bool()) }
        }

        fn EnumFormatEtc(&self, dir: u32) -> Result<IEnumFORMATETC> {
            let all = unsafe { self.inner.EnumFormatEtc(dir)? };
            if dir != DATADIR_GET.0 as u32 {
                return Ok(all);
            }
            let mut list = Vec::new();
            loop {
                let mut one = [FORMATETC::default()];
                let mut got = 0u32;
                if unsafe { all.Next(&mut one, Some(&mut got)) } != S_OK || got == 0 {
                    break;
                }
                if !self.hidden(one[0].cfFormat) {
                    list.push(one[0]);
                }
            }
            unsafe { SHCreateStdEnumFmtEtc(&list) }
        }

        fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> Result<u32> {
            Err(OLE_E_ADVISENOTSUPPORTED.into())
        }

        fn DUnadvise(&self, _: u32) -> Result<()> {
            Err(OLE_E_ADVISENOTSUPPORTED.into())
        }

        fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
            Err(OLE_E_ADVISENOTSUPPORTED.into())
        }
    }

    fn hdrop(ps: &[std::path::PathBuf]) -> Vec<u8> {
        // DROPFILES header (20 bytes, wide names) then the paths, double-NUL terminated
        let mut b = 20u32.to_le_bytes().to_vec();
        b.extend_from_slice(&[0; 12]);
        b.extend_from_slice(&1u32.to_le_bytes());
        for p in ps {
            b.extend(utf16z(&p.display().to_string()));
        }
        b.extend_from_slice(&[0, 0]);
        b
    }

    #[implement(IDropSource)]
    struct Source;

    #[allow(non_snake_case)]
    impl IDropSource_Impl for Source_Impl {
        fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
            if escape.as_bool() {
                DRAGDROP_S_CANCEL
            } else if keys.0 & MK_LBUTTON.0 == 0 {
                DRAGDROP_S_DROP
            } else {
                S_OK
            }
        }

        fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
            DRAGDROP_S_USEDEFAULTCURSORS
        }
    }

    fn put(o: &IDataObject, cf: u16, bytes: &[u8]) -> Result<()> {
        let f = FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        let m = medium_global(hglobal(bytes)?);
        unsafe { o.SetData(&f, &m, true) }
    }

    fn utf16z(s: &str) -> Vec<u8> {
        s.encode_utf16().chain([0]).flat_map(|c| c.to_le_bytes()).collect()
    }

    pub fn run(d: Drag) -> Result<bool> {
        unsafe {
            let _ = OleInitialize(None); // the window toolkit already did this on this thread
            let png = crate::platform::vclip::cf("PNG");
            let paths = |ps: &[std::path::PathBuf]| ps.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\r\n");
            let obj: IDataObject = match d {
                Drag::Remote(o, read, text) => data_object(&o, &text, read),
                d => {
                    let o: IDataObject = SHCreateDataObject(None, None, None)?;
                    match &d {
                        Drag::Text(t) => put(&o, CF_UNICODETEXT, &utf16z(t))?,
                        Drag::Files(ps) => {
                            put(&o, CF_HDROP, &hdrop(ps))?;
                            put(&o, CF_UNICODETEXT, &utf16z(&paths(ps)))?;
                        }
                        Drag::Image(p) => {
                            put(&o, CF_HDROP, &hdrop(std::slice::from_ref(p)))?;
                            if let Ok(b) = std::fs::read(p) {
                                put(&o, png, &b)?;
                            }
                            put(&o, CF_UNICODETEXT, &utf16z(&p.display().to_string()))?;
                        }
                        Drag::Remote(..) => unreachable!(),
                    }
                    Smart { inner: o, png }.into()
                }
            };
            let mut effect = DROPEFFECT_NONE;
            let hr = DoDragDrop(&obj, &IDropSource::from(Source), DROPEFFECT_COPY, &mut effect);
            Ok(hr == DRAGDROP_S_DROP && effect != DROPEFFECT_NONE)
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn editors_and_terminals_get_text() {
        assert!(super::text_app("Notepad.exe") && super::text_app("gnome-terminal-server") && super::text_app("RichEditD2DPT"));
        assert!(!super::text_app("explorer.exe") && !super::text_app("firefox"));
    }

    #[test]
    fn file_uri_escapes() {
        assert_eq!(super::file_uri(std::path::Path::new("/tmp/a b/한.png")), "file:///tmp/a%20b/%ED%95%9C.png");
    }
}
