//! Clipboard history (CopyQ-style): newest first, kept on disk, limits set by the user.
use crate::proto::Msg;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
pub struct HistCfg {
    pub enabled: bool,
    pub images: bool,
    /// 0 = unlimited
    pub max_items: u32,
}

impl Default for HistCfg {
    fn default() -> Self {
        HistCfg { enabled: true, images: true, max_items: 0 }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub image: bool,
    pub ts: u64,
    /// first line(s) of text, or "W×H" for images
    pub preview: String,
    pub w: u32,
    pub h: u32,
    hash: String,
    /// name of the device it was copied on
    #[serde(default)]
    pub from: String,
    /// copied files (contents stay where they were copied)
    #[serde(default)]
    pub files: bool,
    /// device id that holds the files ("" = this device)
    #[serde(default)]
    pub peer: String,
}

pub struct History {
    dir: PathBuf,
    pub items: Vec<Item>,
    next: u64,
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// Something that changes on every boot of this computer.
#[cfg(target_os = "linux")]
fn boot_mark() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default().trim().to_string()
}
#[cfg(target_os = "linux")]
fn same_boot(saved: &str) -> bool {
    saved == boot_mark()
}

/// Boot time in seconds; computed from uptime, so it wobbles by a second or two.
#[cfg(windows)]
fn boot_mark() -> String {
    let up = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() } / 1000;
    (now() - up).to_string()
}
#[cfg(windows)]
fn same_boot(saved: &str) -> bool {
    // tolerance covers clock corrections after startup; two boots are never this close
    matches!((saved.parse::<u64>(), boot_mark().parse::<u64>()), (Ok(a), Ok(b)) if a.abs_diff(b) < 120)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn boot_mark() -> String {
    String::new()
}
#[cfg(not(any(target_os = "linux", windows)))]
fn same_boot(_: &str) -> bool {
    true
}

/// Where history lives: the system temp folder, private to this user.
fn temp_home() -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        // /tmp is shared: the folder must be ours and not a link someone planted
        let me = std::fs::metadata(crate::config::dir(dirs::config_dir)).map(|m| m.uid()).ok();
        let user = std::env::var("USER").unwrap_or_default();
        let d = std::env::temp_dir().join(format!("hyphashare-{user}"));
        let _ = std::fs::DirBuilder::new().mode(0o700).create(&d);
        match std::fs::symlink_metadata(&d) {
            Ok(m) if m.is_dir() && Some(m.uid()) == me => d.join("history"),
            _ => crate::config::dir(dirs::data_dir).join("history-tmp"), // not ours: never write there
        }
    }
    #[cfg(not(unix))]
    {
        // per-user temp folder; Windows does not empty it on reboot, the boot check does
        std::env::temp_dir().join("hyphashare").join("history")
    }
}

fn png_size(b: &[u8]) -> (u32, u32) {
    png::Decoder::new(std::io::Cursor::new(b)).read_info().map(|r| (r.info().width, r.info().height)).unwrap_or((0, 0))
}

impl History {
    pub fn load() -> History {
        // history used to live in the data folder; it is temporary now, so the old copy goes
        let _ = std::fs::remove_dir_all(crate::config::dir(dirs::data_dir).join("history"));
        History::at(temp_home())
    }

    pub(crate) fn at(dir: PathBuf) -> History {
        // history lives until reboot only, so it cannot pile up on disk
        let mark = dir.join("boot");
        if !same_boot(&std::fs::read_to_string(&mark).unwrap_or_default()) {
            let _ = std::fs::remove_dir_all(&dir);
        }
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&mark, boot_mark());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt; // copied passwords end up here
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        let items: Vec<Item> = std::fs::read(dir.join("index.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let next = items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        History { dir, items, next }
    }

    fn file(&self, id: u64, image: bool) -> PathBuf {
        self.dir.join(format!("{id}.{}", if image { "png" } else { "txt" }))
    }

    /// The stored PNG of an image item, handed out as a file when dragged.
    pub fn image_file(&self, id: u64) -> Option<PathBuf> {
        self.items.iter().any(|i| i.id == id && i.image).then(|| self.file(id, true)).filter(|p| p.exists())
    }

    fn path_of(&self, it: &Item) -> PathBuf {
        if it.files { self.dir.join(format!("{}.files", it.id)) } else { self.file(it.id, it.image) }
    }

    fn save(&self) {
        let tmp = self.dir.join("index.tmp");
        if std::fs::write(&tmp, serde_json::to_vec(&self.items).unwrap()).is_ok() {
            let _ = std::fs::rename(tmp, self.dir.join("index.json"));
        }
    }

    /// Record a clipboard payload. The same content again moves to the top instead of duplicating.
    pub fn add(&mut self, m: &Msg, cfg: &HistCfg, from: &str, peer: &str) {
        if !cfg.enabled {
            return;
        }
        let offer_bytes;
        let (image, files, data): (bool, bool, &[u8]) = match m {
            Msg::ClipText(t) if !t.trim().is_empty() => (false, false, t.as_bytes()),
            Msg::ClipImage(b) if cfg.images => (true, false, b),
            Msg::FileOffer { origin, .. } => {
                offer_bytes = postcard::to_stdvec(m).unwrap_or_default();
                // the same files copied again count as the same entry
                let key = format!("{peer}|{}", origin.join("|"));
                let hash = hex::encode(Sha256::digest(key.as_bytes()));
                if let Some(pos) = self.items.iter().position(|i| i.hash == hash) {
                    let old = self.items.remove(pos);
                    let _ = std::fs::remove_file(self.path_of(&old));
                }
                let id = self.next;
                self.next += 1;
                if std::fs::write(self.dir.join(format!("{id}.files")), &offer_bytes).is_err() {
                    return;
                }
                let names: Vec<String> = origin.iter().map(|o| o.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(o).to_string()).collect();
                let preview = match names.len() {
                    0 => String::new(),
                    1 => names[0].clone(),
                    n => format!("{} +{}", names[0], n - 1),
                };
                self.items.insert(0, Item { id, image: false, ts: now(), preview, w: 0, h: 0, hash, from: from.to_string(), files: true, peer: peer.to_string() });
                self.trim(cfg.max_items);
                self.save();
                return;
            }
            _ => return,
        };
        let _ = files;
        let hash = hex::encode(Sha256::digest(data));
        if let Some(pos) = self.items.iter().position(|i| i.hash == hash) {
            let mut it = self.items.remove(pos);
            it.ts = now();
            it.from = from.to_string();
            self.items.insert(0, it);
            self.save();
            return;
        }
        let id = self.next;
        self.next += 1;
        if std::fs::write(self.file(id, image), data).is_err() {
            return;
        }
        let (w, h) = if image { png_size(data) } else { (0, 0) };
        let preview = if image {
            format!("{w}×{h}")
        } else {
            let t = String::from_utf8_lossy(data);
            t.trim().chars().take(300).collect()
        };
        self.items.insert(0, Item { id, image, ts: now(), preview, w, h, hash, from: from.to_string(), files: false, peer: peer.to_string() });
        self.trim(cfg.max_items);
        self.save();
    }

    pub fn trim(&mut self, max: u32) {
        if max > 0 {
            while self.items.len() > max as usize {
                let it = self.items.pop().unwrap();
                let _ = std::fs::remove_file(self.path_of(&it));
            }
        }
    }

    /// The item and the device holding it ("" = here; only differs for copied files).
    pub fn get_with_peer(&self, id: u64) -> Option<(Msg, String)> {
        let it = self.items.iter().find(|i| i.id == id)?;
        if it.files {
            let b = std::fs::read(self.path_of(it)).ok()?;
            return Some((postcard::from_bytes(&b).ok()?, it.peer.clone()));
        }
        Some((self.get(id)?, it.peer.clone()))
    }

    pub fn get(&self, id: u64) -> Option<Msg> {
        let it = self.items.iter().find(|i| i.id == id && !i.files)?;
        let b = std::fs::read(self.file(id, it.image)).ok()?;
        Some(if it.image { Msg::ClipImage(b) } else { Msg::ClipText(String::from_utf8_lossy(&b).into_owned()) })
    }

    pub fn png(&self, id: u64) -> Option<Vec<u8>> {
        self.items.iter().find(|i| i.id == id && i.image)?;
        std::fs::read(self.file(id, true)).ok()
    }

    pub fn remove(&mut self, id: u64) {
        if let Some(pos) = self.items.iter().position(|i| i.id == id) {
            let it = self.items.remove(pos);
            let _ = std::fs::remove_file(self.path_of(&it));
            self.save();
        }
    }

    fn offer(&self, it: &Item) -> Option<Msg> {
        postcard::from_bytes(&std::fs::read(self.path_of(it)).ok()?).ok()
    }

    /// Drop files copied on this device whose originals are all gone.
    pub fn prune_missing(&mut self) {
        let dead: Vec<u64> = (self.items.iter())
            .filter(|i| i.files && i.peer.is_empty())
            .filter(|i| matches!(self.offer(i), Some(Msg::FileOffer { origin, .. }) if !origin.iter().any(|p| std::path::Path::new(p).exists())))
            .map(|i| i.id)
            .collect();
        for id in dead {
            self.remove(id);
        }
    }

    /// Drop a peer's files entry once that peer says the files are gone.
    pub fn remove_offer(&mut self, peer: &str, xfer: u64) {
        let dead: Vec<u64> = (self.items.iter())
            .filter(|i| i.files && i.peer == peer)
            .filter(|i| matches!(self.offer(i), Some(Msg::FileOffer { xfer: x, .. }) if x == xfer))
            .map(|i| i.id)
            .collect();
        for id in dead {
            self.remove(id);
        }
    }

    pub fn clear(&mut self) {
        for it in std::mem::take(&mut self.items) {
            let _ = std::fs::remove_file(self.path_of(&it));
        }
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dedup_trim_and_reload() {
        let dir = std::env::temp_dir().join(format!("hs-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = HistCfg { max_items: 2, ..HistCfg::default() };
        let mut h = History::at(dir.clone());
        h.add(&Msg::ClipText("a".into()), &cfg, "pc", "");
        h.add(&Msg::ClipText("b".into()), &cfg, "pc", "");
        h.add(&Msg::ClipText("a".into()), &cfg, "pc", ""); // moves to top, no duplicate
        assert_eq!(h.items.iter().map(|i| i.preview.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        h.add(&Msg::ClipText("c".into()), &cfg, "pc", ""); // over the limit: oldest goes
        assert_eq!(h.items.iter().map(|i| i.preview.as_str()).collect::<Vec<_>>(), ["c", "a"]);
        let h2 = History::at(dir.clone());
        assert_eq!(h2.items.len(), 2);
        assert!(matches!(h2.get(h2.items[1].id), Some(Msg::ClipText(t)) if t == "a"));
        h.add(&Msg::ClipImage(vec![1, 2]), &HistCfg { images: false, ..cfg.clone() }, "pc", "");
        assert_eq!(h.items.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gone_files_and_reboot() {
        let dir = std::env::temp_dir().join(format!("hs-hist2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = HistCfg::default();
        let real = std::env::current_exe().unwrap().display().to_string();
        let offer = |xfer, o: &str| Msg::FileOffer { xfer, roots: vec![], dirs: vec![], files: vec![], origin: vec![o.into()] };
        let mut h = History::at(dir.clone());
        h.add(&offer(1, &real), &cfg, "pc", "");
        h.add(&offer(2, "/no/such/file"), &cfg, "pc", "");
        h.add(&offer(3, "/no/such/file"), &cfg, "other", "peer");
        h.add(&offer(4, "/x"), &cfg, "other", "peer");
        h.prune_missing(); // local gone file goes; peer's entries are not checked here
        assert_eq!(h.items.len(), 3);
        h.remove_offer("peer", 3);
        assert_eq!(h.items.iter().map(|i| i.preview.as_str()).collect::<Vec<_>>(), ["x", real.rsplit('/').next().unwrap()]);
        std::fs::write(dir.join("boot"), "earlier boot").unwrap();
        assert!(History::at(dir.clone()).items.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
