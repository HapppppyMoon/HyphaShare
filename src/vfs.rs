//! Files copied on another device, shown as if they were here. Contents are fetched over the
//! network only when something reads them (a file manager pasting them).
//! Linux: a read-only FUSE folder under $XDG_RUNTIME_DIR. Windows: see platform/windows.rs.
use std::sync::Arc;

/// What a peer offered: top-level names, folders, files with sizes (all paths relative, '/').
#[derive(Clone, Debug)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))] // Windows names files from dirs/files only
pub struct Offer {
    pub xfer: u64,
    pub roots: Vec<String>,
    pub dirs: Vec<String>,
    pub files: Vec<(String, u64)>,
}

/// Reads (file index, offset, length) of the offered files.
pub type Reader = Arc<dyn Fn(u32, u64, u32) -> std::io::Result<Vec<u8>> + Send + Sync>;

/// Sequential reads come in small pieces; fetch bigger blocks and keep the last one per file.
#[cfg_attr(target_os = "macos", allow(dead_code))] // macOS downloads whole files
pub const BLOCK: u64 = 4 << 20;

#[cfg_attr(target_os = "macos", allow(dead_code))] // macOS downloads whole files
pub struct BlockCache {
    last: Option<(u32, u64, Arc<Vec<u8>>)>,
}

#[cfg_attr(target_os = "macos", allow(dead_code))] // macOS downloads whole files
impl BlockCache {
    pub fn new() -> Self {
        BlockCache { last: None }
    }

    pub fn read(&mut self, read: &Reader, idx: u32, size: u64, offset: u64, len: u32) -> std::io::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(len as usize);
        let end = (offset + len as u64).min(size);
        let mut pos = offset;
        while pos < end {
            let start = pos / BLOCK * BLOCK;
            let block = match &self.last {
                Some((i, s, b)) if *i == idx && *s == start => b.clone(),
                _ => {
                    let want = BLOCK.min(size - start) as u32;
                    let b = Arc::new(read(idx, start, want)?);
                    if b.is_empty() {
                        break; // file shrank on the other side
                    }
                    self.last = Some((idx, start, b.clone()));
                    b
                }
            };
            let from = (pos - start) as usize;
            let to = ((end - start) as usize).min(block.len());
            if from >= to {
                break;
            }
            out.extend_from_slice(&block[from..to]);
            pos = start + to as u64;
        }
        Ok(out)
    }
}

#[cfg(target_os = "linux")]
pub use linux::Vfs;

#[cfg(target_os = "linux")]
mod linux {
    use super::{BlockCache, Offer, Reader};
    use fuser::*;
    use std::collections::HashMap;
    use std::ffi::OsStr;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::{Duration, SystemTime};

    const TTL: Duration = Duration::from_secs(1);

    struct Node {
        kind: FileType,
        size: u64,
        children: Vec<(String, u64)>,
        /// (file index, reader) for regular files
        file: Option<(u32, Reader)>,
    }

    struct Tree {
        nodes: HashMap<u64, Node>,
        next: u64,
        cache: HashMap<u64, BlockCache>,
    }

    struct Fs(std::sync::Arc<Mutex<Tree>>);

    pub struct Vfs {
        tree: std::sync::Arc<Mutex<Tree>>,
        pub root: PathBuf,
        _session: BackgroundSession,
    }

    fn attr(ino: u64, n: &Node) -> FileAttr {
        let dir = n.kind == FileType::Directory;
        FileAttr {
            ino: INodeNo(ino),
            size: n.size,
            blocks: n.size.div_ceil(512),
            atime: SystemTime::now(),
            mtime: SystemTime::now(),
            ctime: SystemTime::now(),
            crtime: SystemTime::now(),
            kind: n.kind,
            perm: if dir { 0o555 } else { 0o444 },
            nlink: if dir { 2 } else { 1 },
            uid: unsafe { libc_getuid() },
            gid: unsafe { libc_getgid() },
            rdev: 0,
            blksize: 1 << 20,
            flags: 0,
        }
    }

    unsafe extern "C" {
        #[link_name = "getuid"]
        fn libc_getuid() -> u32;
        #[link_name = "getgid"]
        fn libc_getgid() -> u32;
    }

    impl Filesystem for Fs {
        fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
            let t = self.0.lock().unwrap();
            let found = t.nodes.get(&u64::from(parent)).and_then(|p| p.children.iter().find(|c| OsStr::new(&c.0) == name)).map(|c| c.1);
            match found.and_then(|ino| t.nodes.get(&ino).map(|n| attr(ino, n))) {
                Some(a) => reply.entry(&TTL, &a, Generation(0)),
                None => reply.error(Errno::ENOENT),
            }
        }

        fn getattr(&self, _req: &Request, ino: INodeNo, _fh: Option<FileHandle>, reply: ReplyAttr) {
            let t = self.0.lock().unwrap();
            match t.nodes.get(&u64::from(ino)) {
                Some(n) => reply.attr(&TTL, &attr(u64::from(ino), n)),
                None => reply.error(Errno::ENOENT),
            }
        }

        fn readdir(&self, _req: &Request, ino: INodeNo, _fh: FileHandle, offset: u64, mut reply: ReplyDirectory) {
            let t = self.0.lock().unwrap();
            let Some(n) = t.nodes.get(&u64::from(ino)) else { return reply.error(Errno::ENOENT) };
            let mut entries = vec![(u64::from(ino), FileType::Directory, ".".to_string()), (1, FileType::Directory, "..".to_string())];
            entries.extend(n.children.iter().map(|(name, c)| (*c, t.nodes[c].kind, name.clone())));
            for (i, (ino, kind, name)) in entries.into_iter().enumerate().skip(offset as usize) {
                if reply.add(INodeNo(ino), (i + 1) as u64, kind, name) {
                    break;
                }
            }
            reply.ok();
        }

        fn read(&self, _req: &Request, ino: INodeNo, _fh: FileHandle, offset: u64, size: u32, _flags: OpenFlags, _lock: Option<LockOwner>, reply: ReplyData) {
            let ino = u64::from(ino);
            let (file, fsize) = {
                let t = self.0.lock().unwrap();
                match t.nodes.get(&ino) {
                    Some(Node { file: Some((idx, r)), size, .. }) => ((*idx, r.clone()), *size),
                    _ => return reply.error(Errno::EISDIR),
                }
            };
            // take this file's cache out so the network read does not hold the tree lock
            let mut cache = self.0.lock().unwrap().cache.remove(&ino).unwrap_or_else(BlockCache::new);
            let r = cache.read(&file.1, file.0, fsize, offset, size);
            self.0.lock().unwrap().cache.insert(ino, cache);
            match r {
                Ok(d) => reply.data(&d),
                Err(e) => {
                    crate::log!("remote file read: {e}");
                    reply.error(Errno::EIO)
                }
            }
        }
    }

    impl Vfs {
        pub fn mount() -> std::io::Result<Vfs> {
            let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
            let root = base.join("hyphashare");
            // a crash leaves a dead mount behind; clear it first
            let _ = std::process::Command::new("fusermount3").args(["-u", "-z"]).arg(&root).output();
            std::fs::create_dir_all(&root)?;
            let mut nodes = HashMap::new();
            nodes.insert(1, Node { kind: FileType::Directory, size: 0, children: vec![], file: None });
            let tree = std::sync::Arc::new(Mutex::new(Tree { nodes, next: 2, cache: HashMap::new() }));
            let mut cfg = Config::default();
            cfg.mount_options = vec![MountOption::RO, MountOption::FSName("hyphashare".into()), MountOption::NoExec];
            let session = spawn_mount(Fs(tree.clone()), &root, &cfg)?;
            Ok(Vfs { tree, root, _session: session })
        }

        /// Show an offer under <root>/<transfer id>/ and return the paths of its top-level items.
        pub fn add(&self, o: &Offer, read: Reader) -> Vec<PathBuf> {
            let mut t = self.tree.lock().unwrap();
            let mut ino_of: HashMap<String, u64> = HashMap::new();
            let new = |t: &mut Tree, parent: u64, name: &str, n: Node| -> u64 {
                let ino = t.next;
                t.next += 1;
                t.nodes.insert(ino, n);
                t.nodes.get_mut(&parent).unwrap().children.push((name.to_string(), ino));
                ino
            };
            let top = new(&mut t, 1, &format!("{:016x}", o.xfer), Node { kind: FileType::Directory, size: 0, children: vec![], file: None });
            let parent_of = |rel: &str, ino_of: &HashMap<String, u64>| rel.rsplit_once('/').map(|(p, _)| ino_of.get(p).copied().unwrap_or(top)).unwrap_or(top);
            for d in &o.dirs {
                let p = parent_of(d, &ino_of);
                let name = d.rsplit('/').next().unwrap_or(d);
                let ino = new(&mut t, p, name, Node { kind: FileType::Directory, size: 0, children: vec![], file: None });
                ino_of.insert(d.clone(), ino);
            }
            for (i, (f, size)) in o.files.iter().enumerate() {
                let p = parent_of(f, &ino_of);
                let name = f.rsplit('/').next().unwrap_or(f);
                new(&mut t, p, name, Node { kind: FileType::RegularFile, size: *size, children: vec![], file: Some((i as u32, read.clone())) });
            }
            let dir = self.root.join(format!("{:016x}", o.xfer));
            o.roots.iter().map(|r| dir.join(r)).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn block_cache_reads_across_blocks_and_eof() {
        let data: Arc<Vec<u8>> = Arc::new((0..(BLOCK as usize * 2 + 1000)).map(|i| (i % 253) as u8).collect());
        let calls = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (d, c) = (data.clone(), calls.clone());
        let read: Reader = Arc::new(move |_, off, len| {
            c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(d[off as usize..(off as usize + len as usize).min(d.len())].to_vec())
        });
        let mut cache = BlockCache::new();
        let size = data.len() as u64;
        let mut got = Vec::new();
        let mut off = 0;
        while off < size {
            let piece = cache.read(&read, 0, size, off, 131072).unwrap();
            assert!(!piece.is_empty());
            off += piece.len() as u64;
            got.extend(piece);
        }
        assert_eq!(&got, &*data);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3); // one fetch per 4 MB block
        let straddle = cache.read(&read, 0, size, BLOCK - 10, 20).unwrap();
        assert_eq!(straddle, data[BLOCK as usize - 10..BLOCK as usize + 10]);
        assert!(cache.read(&read, 0, size, size, 10).unwrap().is_empty());
    }
}
