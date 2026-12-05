//! Clipboard worker: reads local changes (files > text > image), applies remote ones.
use crate::config;
use crate::platform::Platform;
use std::sync::Arc;
use std::time::{Duration, Instant};
use crate::proto::{Ev, Msg};
use arboard::{Clipboard, ImageData};
use crossbeam_channel::{Receiver, Sender};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

use std::io::{Read, Seek, SeekFrom};

fn hash(m: &Msg) -> [u8; 32] {
    Sha256::digest(postcard::to_stdvec(m).unwrap_or_default()).into()
}

/// macOS writes Hangul (and accents) in file names as separate jamo; other systems then show
/// "ㅎㅏㄴ" instead of "한". Join them back on arrival.
pub fn nfc(m: Msg) -> Msg {
    use unicode_normalization::UnicodeNormalization;
    let n = |s: String| -> String { s.nfc().collect() };
    let all = |v: Vec<String>| -> Vec<String> { v.into_iter().map(n).collect() };
    match m {
        Msg::ClipText(t) => Msg::ClipText(n(t)),
        Msg::ClipFiles { roots, dirs, files } => Msg::ClipFiles { roots: all(roots), dirs: all(dirs), files: files.into_iter().map(|(p, d)| (n(p), d)).collect() },
        Msg::FileOffer { xfer, roots, dirs, files, origin } => {
            Msg::FileOffer { xfer, roots: all(roots), dirs: all(dirs), files: files.into_iter().map(|(p, l)| (n(p), l)).collect(), origin: all(origin) }
        }
        m => m,
    }
}

fn recv_dir() -> PathBuf {
    config::dir(dirs::cache_dir).join("recv")
}

/// Work for the clipboard thread.
pub enum Cmd {
    /// the local clipboard changed: read it and share it
    Local,
    /// a peer (device id) sent its clipboard
    Remote(String, Msg),
    /// put a history item back on the clipboard (and paste it into the focused window)
    Pick { id: u64, paste: bool },
    /// what to hand over when a history item is dragged out of the picker
    Drag { id: u64, reply: crossbeam_channel::Sender<Option<crate::drag::Drag>> },
}

pub fn start(out: Sender<Ev>, plat: Arc<dyn Platform>, sh: Arc<crate::config::Shared>) -> Sender<Cmd> {
    let (tx, rx) = crossbeam_channel::unbounded();
    let _ = std::fs::remove_dir_all(recv_dir()); // files received in earlier runs
    std::thread::spawn(move || {
        let Ok(cb) = Clipboard::new() else {
            crate::log!("clipboard unavailable");
            return;
        };
        worker(cb, rx, out, plat, sh);
    });
    tx
}

fn describe(m: &Msg) -> String {
    match m {
        Msg::ClipText(t) => format!("text {} chars", t.chars().count()),
        Msg::ClipImage(b) => format!("image {} KB", b.len() >> 10),
        Msg::ClipFiles { roots, files, .. } => format!("files {roots:?} ({} files, {} KB)", files.len(), files.iter().map(|f| f.1.len()).sum::<usize>() >> 10),
        Msg::FileOffer { roots, files, .. } => format!("files {roots:?} ({} files, {} MB, sent when pasted)", files.len(), files.iter().map(|f| f.1).sum::<u64>() >> 20),
        _ => String::new(),
    }
}

fn remember(sh: &crate::config::Shared, m: &Msg, from: Option<&str>) {
    let cfg = sh.cfg.lock().unwrap().history.clone();
    let name = match from {
        None => sh.name.clone(),
        Some(id) => sh.cfg.lock().unwrap().trusted.get(id).map(|p| p.name.clone()).unwrap_or_else(|| id.to_string()),
    };
    sh.history.lock().unwrap().add(m, &cfg, &name, from.unwrap_or(""));
}

/// Paste into whatever window has focus. Linux uses Shift+Insert (like CopyQ): terminals take
/// Ctrl+V as a literal ^V, while Shift+Insert pastes everywhere. Windows uses Ctrl+V.
/// Linux text uses Shift+Insert so terminals paste it too; Shift+Insert reads the PRIMARY
/// selection in some apps, which only text sets, so images and files use Ctrl+V.
fn paste(plat: &dyn Platform, text: bool) {
    let (m, k) = if cfg!(target_os = "linux") && text { (0xE1, 0x49) } else { (0xE0, 0x19) }; // Shift+Insert / Ctrl+V
    for (hid, down) in [(m, true), (k, true), (k, false), (m, false)] {
        plat.inject(&Msg::Key { hid, down });
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// A peer asks for part of a file this device offered. Only files in an offer can be read.
pub fn serve_read(sh: &crate::config::Shared, xfer: u64, idx: u32, offset: u64, len: u32) -> Result<Vec<u8>, String> {
    let path = sh.offers.lock().unwrap().get(&xfer).and_then(|v| v.get(idx as usize).cloned()).ok_or("no such file (copied something else since?)")?;
    let mut f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
    f.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
    let mut buf = Vec::with_capacity(len.min(8 << 20) as usize);
    f.take(len.min(8 << 20) as u64).read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Put a peer's offered files on the clipboard; contents are fetched when pasted.
fn show_remote(
    sh: &Arc<crate::config::Shared>,
    cb: &mut Clipboard,
    plat: &dyn Platform,
    peer: &str,
    offer: Msg,
    #[cfg(target_os = "linux")] vfs: Option<&crate::vfs::Vfs>,
) -> bool {
    let Msg::FileOffer { xfer, roots, dirs, files, origin } = offer else { return false };
    let device = sh.cfg.lock().unwrap().trusted.get(peer).map(|p| p.name.clone()).unwrap_or_default();
    let text = files_text(&device, &origin);
    let o = crate::vfs::Offer { xfer, roots, dirs, files };
    let read = remote_reader(sh, peer, xfer);
    #[cfg(target_os = "linux")]
    let ok = vfs.is_some_and(|v| plat.set_files(&v.add(&o, read), &text));
    #[cfg(not(target_os = "linux"))]
    let ok = plat.set_remote_files(&o, &text, read);
    if !ok {
        crate::log!("remote files cannot be shown here; pasting their location as text");
        let _ = cb.set_text(text);
    }
    ok
}

/// Reads the files of a peer's offer over the network.
fn remote_reader(sh: &Arc<crate::config::Shared>, peer: &str, xfer: u64) -> crate::vfs::Reader {
    let net = sh.net.get().cloned();
    let p = peer.to_string();
    let sh2 = sh.clone();
    Arc::new(move |idx, off, len| match &net {
        Some(n) => n.read_remote(&p, xfer, idx, off, len).inspect_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                sh2.history.lock().unwrap().remove_offer(&p, xfer);
            }
        }),
        None => Err(std::io::Error::other("network not ready")),
    })
}

/// A history item as something to drag: text, the image's PNG file, or the copied files.
fn drag_data(sh: &Arc<crate::config::Shared>, id: u64, #[cfg(target_os = "linux")] vfs: Option<&crate::vfs::Vfs>) -> Option<crate::drag::Drag> {
    use crate::drag::Drag;
    let (m, peer) = sh.history.lock().unwrap().get_with_peer(id)?;
    match m {
        Msg::ClipText(t) => Some(Drag::Text(t)),
        Msg::ClipImage(_) => sh.history.lock().unwrap().image_file(id).map(Drag::Image),
        Msg::FileOffer { origin, .. } if peer.is_empty() => {
            let paths: Vec<PathBuf> = origin.iter().map(PathBuf::from).filter(|p| p.exists()).collect();
            (!paths.is_empty()).then_some(Drag::Files(paths))
        }
        Msg::FileOffer { xfer, roots, dirs, files, origin } => {
            if !offer_names_ok(&roots, &dirs, &files) {
                return None;
            }
            let o = crate::vfs::Offer { xfer, roots, dirs, files };
            let read = remote_reader(sh, &peer, xfer);
            #[cfg(target_os = "linux")]
            {
                let _ = origin;
                vfs.map(|v| Drag::Files(v.add(&o, read)))
            }
            #[cfg(not(target_os = "linux"))]
            {
                let device = sh.cfg.lock().unwrap().trusted.get(&peer).map(|p| p.name.clone()).unwrap_or_default();
                Some(Drag::Remote(o, read, files_text(&device, &origin)))
            }
        }
        _ => None,
    }
}

/// What gets pasted outside file managers: where the files are, one per line.
fn files_text(device: &str, origin: &[String]) -> String {
    origin.iter().map(|o| format!("{device}: {o}")).collect::<Vec<_>>().join("\n")
}

fn worker(mut cb: Clipboard, rx: Receiver<Cmd>, out: Sender<Ev>, plat: Arc<dyn Platform>, sh: Arc<crate::config::Shared>) {
    #[cfg(target_os = "linux")]
    let vfs = crate::vfs::Vfs::mount().map_err(|e| crate::log!("remote files folder unavailable: {e}")).ok();
    let mut last = [0u8; 32];
    let mut n = 0u64;
    // after we write a peer's clipboard, the OS reports it as a local change; an image
    // re-encodes to different bytes, so the hash alone would bounce it back forever
    let mut quiet_until = Instant::now();
    while let Ok(m) = rx.recv() {
        match m {
            Cmd::Pick { id, paste: then_paste } => {
                let Some((m, peer)) = sh.history.lock().unwrap().get_with_peer(id) else { continue };
                if let Msg::FileOffer { origin, .. } = &m {
                    let shown = if peer.is_empty() {
                        // copied here: put the original files back (if they still exist)
                        let paths: Vec<PathBuf> = origin.iter().map(PathBuf::from).filter(|p| p.exists()).collect();
                        !paths.is_empty() && (plat.set_files(&paths, &files_text(&sh.name, origin)) || cb.set().file_list(&paths).is_ok())
                    } else {
                        #[cfg(target_os = "linux")]
                        let ok = show_remote(&sh, &mut cb, &*plat, &peer, m.clone(), vfs.as_ref());
                        #[cfg(not(target_os = "linux"))]
                        let ok = show_remote(&sh, &mut cb, &*plat, &peer, m.clone());
                        ok
                    };
                    if shown && then_paste {
                        std::thread::sleep(Duration::from_millis(150));
                        paste(&*plat, false);
                    }
                    continue;
                }
                // terminals paste the PRIMARY selection on Shift+Insert, so put text there too
                #[cfg(target_os = "linux")]
                if let Msg::ClipText(t) = &m {
                    use arboard::{LinuxClipboardKind, SetExtLinux};
                    let _ = cb.set().clipboard(LinuxClipboardKind::Primary).text(t.clone());
                }
                // not marked as "last": the next local read shares it with peers and moves it to the top
                let text = matches!(m, Msg::ClipText(_));
                match apply(&mut cb, &*plat, m, 0) {
                    Ok(()) if then_paste => {
                        std::thread::sleep(Duration::from_millis(150)); // let the picker close and focus return
                        paste(&*plat, text);
                    }
                    Ok(()) => {}
                    Err(e) => crate::log!("clipboard pick: {e}"),
                }
            }
            Cmd::Drag { id, reply } => {
                #[cfg(target_os = "linux")]
                let d = drag_data(&sh, id, vfs.as_ref());
                #[cfg(not(target_os = "linux"))]
                let d = drag_data(&sh, id);
                let _ = reply.send(d);
            }
            Cmd::Local => {
                // Windows/X11 may report the change before the owner finishes; tiny wait helps
                std::thread::sleep(Duration::from_millis(50));
                if Instant::now() < quiet_until {
                    continue;
                }
                let Some((m, sources)) = read(&mut cb) else { continue };
                let h = hash(&m); // offers are hashed before they get a transfer id
                if h != last {
                    last = h;
                    crate::log!("clipboard out: {}", describe(&m));
                    let m = match (m, sources) {
                        (Msg::FileOffer { roots, dirs, files, origin, .. }, Some(src)) => {
                            let xfer = rand::random::<u64>() | 1;
                            let mut offers = sh.offers.lock().unwrap();
                            if offers.len() > 200 {
                                offers.clear(); // shortcut: old offers forgotten wholesale; fine for clipboard use
                            }
                            offers.insert(xfer, src);
                            Msg::FileOffer { xfer, roots, dirs, files, origin }
                        }
                        (m, _) => m,
                    };
                    remember(&sh, &m, None);
                    let _ = out.send(Ev::ClipOut(m));
                }
            }
            Cmd::Remote(from, Msg::FileOffer { roots, dirs, files, .. }) if !offer_names_ok(&roots, &dirs, &files) => {
                crate::log!("clipboard in from {from}: ignored files with unsafe names");
            }
            Cmd::Remote(from, Msg::FileOffer { xfer, roots, dirs, files, origin }) => {
                let offer = Msg::FileOffer { xfer, roots, dirs, files, origin };
                last = hash(&offer);
                crate::log!("clipboard in: {}", describe(&offer));
                remember(&sh, &offer, Some(&from));
                #[cfg(target_os = "linux")]
                let ok = show_remote(&sh, &mut cb, &*plat, &from, offer, vfs.as_ref());
                #[cfg(not(target_os = "linux"))]
                let ok = show_remote(&sh, &mut cb, &*plat, &from, offer);
                if ok {
                    quiet_until = Instant::now() + Duration::from_millis(1500);
                }
            }
            Cmd::Remote(from, m) => {
                last = hash(&m);
                n += 1;
                crate::log!("clipboard in: {}", describe(&m));
                remember(&sh, &m, Some(&from));
                // another app may hold the clipboard for a moment (Windows: "held by another party")
                let mut res = Err(String::new());
                for attempt in 0..10 {
                    res = apply(&mut cb, &*plat, m.clone(), n);
                    if res.is_ok() || !res.as_ref().unwrap_err().contains("held by another") {
                        break;
                    }
                    if attempt == 0 {
                        crate::log!("clipboard busy, retrying");
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                match res {
                    Ok(()) => quiet_until = Instant::now() + Duration::from_millis(1500),
                    Err(e) => crate::log!("clipboard apply: {e}"),
                }
            }
        }
    }
}

/// The clipboard as a message; for copied files also the source paths, in offer order.
fn read(cb: &mut Clipboard) -> Option<(Msg, Option<Vec<PathBuf>>)> {
    if let Ok(paths) = cb.get().file_list() {
        if !paths.is_empty() {
            return read_files(&paths).map(|(m, src)| (m, Some(src)));
        }
    }
    if let Ok(t) = cb.get_text() {
        if !t.is_empty() {
            return Some((Msg::ClipText(t), None));
        }
    }
    let img = cb.get_image().ok()?;
    let mut png_bytes = Vec::new();
    let mut enc = png::Encoder::new(&mut png_bytes, img.width as u32, img.height as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().ok()?.write_image_data(&img.bytes).ok()?;
    Some((Msg::ClipImage(png_bytes), None))
}

/// Walk copied files and folders: the offer (names and sizes, no contents) and where to read them.
fn read_files(paths: &[PathBuf]) -> Option<(Msg, Vec<PathBuf>)> {
    fn walk(p: &Path, rel: String, dirs: &mut Vec<String>, files: &mut Vec<(String, u64)>, src: &mut Vec<PathBuf>) -> std::io::Result<()> {
        let md = std::fs::symlink_metadata(p)?;
        if md.is_dir() {
            dirs.push(rel.clone());
            for e in std::fs::read_dir(p)?.flatten() {
                walk(&e.path(), format!("{rel}/{}", e.file_name().to_string_lossy()), dirs, files, src)?;
            }
        } else if md.is_file() {
            files.push((rel, md.len()));
            src.push(p.to_path_buf());
        }
        Ok(())
    }
    let (mut roots, mut dirs, mut files, mut src) = (vec![], vec![], vec![], vec![]);
    for p in paths {
        let name = p.file_name()?.to_string_lossy().to_string();
        if let Err(e) = walk(p, name.clone(), &mut dirs, &mut files, &mut src) {
            crate::log!("files not shared: {}: {e}", p.display());
            return None;
        }
        roots.push(name);
    }
    let origin = paths.iter().map(|p| p.display().to_string()).collect();
    Some((Msg::FileOffer { xfer: 0, roots, dirs, files, origin }, src))
}

/// A peer's file names must stay inside whatever folder they are pasted into.
fn offer_names_ok(roots: &[String], dirs: &[String], files: &[(String, u64)]) -> bool {
    let base = Path::new("x");
    roots.iter().chain(dirs).chain(files.iter().map(|f| &f.0)).all(|r| safe_join(base, r).is_some())
}

/// Paths come from the network: only plain relative components are allowed.
pub fn safe_join(base: &Path, rel: &str) -> Option<PathBuf> {
    let p = Path::new(rel);
    if rel.is_empty() || !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(base.join(p))
}

fn apply(cb: &mut Clipboard, plat: &dyn Platform, m: Msg, n: u64) -> Result<(), String> {
    match m {
        Msg::ClipText(t) => {
            if plat.set_text(&t) {
                return Ok(());
            }
            cb.set_text(t).map_err(|e| e.to_string())
        }
        Msg::ClipImage(bytes) => {
            let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
            dec.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
            let mut r = dec.read_info().map_err(|e| e.to_string())?;
            let mut buf = vec![0; r.output_buffer_size().ok_or("png too large")?];
            let info = r.next_frame(&mut buf).map_err(|e| e.to_string())?;
            if info.color_type != png::ColorType::Rgba {
                return Err(format!("unexpected png color {:?}", info.color_type));
            }
            buf.truncate(info.buffer_size());
            if plat.set_image(info.width as usize, info.height as usize, &buf) {
                return Ok(());
            }
            let img = ImageData { width: info.width as usize, height: info.height as usize, bytes: Cow::Owned(buf) };
            cb.set_image(img).map_err(|e| e.to_string())
        }
        Msg::ClipFiles { roots, dirs, files } => {
            let base = recv_dir().join(n.to_string());
            for d in dirs.iter().chain([&String::new()]) {
                let p = if d.is_empty() { base.clone() } else { safe_join(&base, d).ok_or("bad path")? };
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            for (rel, data) in files {
                let p = safe_join(&base, &rel).ok_or("bad path")?;
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                std::fs::write(p, data).map_err(|e| e.to_string())?;
            }
            let paths: Vec<PathBuf> = roots.iter().filter_map(|r| safe_join(&base, r)).collect();
            if plat.set_files(&paths, "") {
                return Ok(());
            }
            cb.set().file_list(&paths).map_err(|e| e.to_string())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mac_hangul_joined() {
        let jamo = "\u{1112}\u{1161}\u{11AB}.txt"; // 한.txt as macOS writes it
        match nfc(Msg::FileOffer { xfer: 1, roots: vec![jamo.into()], dirs: vec![], files: vec![(jamo.into(), 3)], origin: vec![] }) {
            Msg::FileOffer { roots, files, .. } => assert!(roots[0] == "한.txt" && files[0].0 == "한.txt"),
            _ => unreachable!(),
        }
    }

    #[test]
    fn offer_and_serving_reads() {
        let root = std::env::temp_dir().join(format!("hs-offer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("folder");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub/a.txt"), b"hello world").unwrap();
        let (offer, sources) = read_files(&[src.clone()]).unwrap();
        let Msg::FileOffer { roots, dirs, files, origin, .. } = offer else { panic!() };
        assert_eq!((roots, dirs, files), (vec!["folder".to_string()], vec!["folder".to_string(), "folder/sub".to_string()], vec![("folder/sub/a.txt".to_string(), 11)]));
        assert_eq!(origin, vec![src.display().to_string()]);
        assert_eq!(files_text("pc", &origin), format!("pc: {}", src.display()));
        let _ = sources;
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_offers_with_escaping_names() {
        let ok = |n: &str| offer_names_ok(&["a".into()], &["a".into()], &[(n.into(), 1)]);
        assert!(ok("a/b.txt"));
        assert!(!ok("../evil.exe") && !ok("/etc/x") && !ok("a/../../x"));
    }

    #[test]
    fn rejects_escaping_paths() {
        let b = Path::new("/base");
        assert!(safe_join(b, "a/b.txt").is_some());
        for bad in ["../x", "/etc/passwd", "a/../../x", "", "C:\\x"] {
            if cfg!(windows) || bad != "C:\\x" {
                assert!(safe_join(b, bad).is_none(), "{bad}");
            }
        }
    }
}
