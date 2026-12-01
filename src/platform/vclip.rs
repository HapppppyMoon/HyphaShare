//! Windows: files that live on another device, put on the clipboard as "virtual files"
//! (FileGroupDescriptor + FileContents, the way Outlook attachments and RDP do it).
//! Explorer asks for each file's contents only when the user pastes, and shows its own
//! copy progress; anything else that pastes gets the text (device: path).
use crate::vfs::{BlockCache, Offer, Reader};
use std::mem::ManuallyDrop;
use std::sync::Mutex;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::UI::Shell::*;
use windows::core::*;

const CF_UNICODETEXT: u16 = 13;
const FD_ATTRIBUTES: u32 = 0x4;
const FD_FILESIZE: u32 = 0x40;
const FD_PROGRESSUI: u32 = 0x4000;

struct Entry {
    name: String,
    size: u64,
    dir: bool,
    file: u32,
}

#[implement(IDataObject)]
struct FilesData {
    entries: Vec<Entry>,
    text: String,
    read: Reader,
    cf_desc: u16,
    cf_contents: u16,
    cf_effect: u16,
}

pub(crate) fn cf(name: &str) -> u16 {
    let w: Vec<u16> = name.encode_utf16().chain([0]).collect();
    unsafe { windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW(w.as_ptr()) as u16 }
}

pub(crate) fn hglobal(bytes: &[u8]) -> Result<HGLOBAL> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
        let p = GlobalLock(h);
        if p.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
        let _ = GlobalUnlock(h);
        Ok(h)
    }
}

pub(crate) fn medium_global(h: HGLOBAL) -> STGMEDIUM {
    STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: h }, pUnkForRelease: ManuallyDrop::new(None) }
}

impl FilesData {
    fn formats(&self) -> Vec<FORMATETC> {
        let f = |cf: u16, tymed: TYMED| FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: tymed.0 as u32 };
        vec![f(self.cf_desc, TYMED_HGLOBAL), f(self.cf_contents, TYMED_ISTREAM), f(CF_UNICODETEXT, TYMED_HGLOBAL), f(self.cf_effect, TYMED_HGLOBAL)]
    }

    fn descriptors(&self) -> Vec<u8> {
        let mut out = (self.entries.len() as u32).to_le_bytes().to_vec();
        for e in &self.entries {
            let mut d = FILEDESCRIPTORW { dwFlags: FD_ATTRIBUTES | FD_FILESIZE | FD_PROGRESSUI, ..Default::default() };
            d.dwFileAttributes = if e.dir { FILE_ATTRIBUTE_DIRECTORY.0 } else { FILE_ATTRIBUTE_NORMAL.0 };
            d.nFileSizeHigh = (e.size >> 32) as u32;
            d.nFileSizeLow = e.size as u32;
            for (i, c) in e.name.encode_utf16().take(259).enumerate() {
                d.cFileName[i] = c;
            }
            let bytes = unsafe { std::slice::from_raw_parts(&d as *const _ as *const u8, std::mem::size_of::<FILEDESCRIPTORW>()) };
            out.extend_from_slice(bytes);
        }
        out
    }
}

#[allow(non_snake_case)]
impl IDataObject_Impl for FilesData_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> Result<STGMEDIUM> {
        let f = unsafe { &*pformatetcin };
        if f.cfFormat == self.cf_desc {
            return Ok(medium_global(hglobal(&self.descriptors())?));
        }
        if f.cfFormat == self.cf_contents {
            let e = self.entries.get(f.lindex as usize).filter(|e| !e.dir).ok_or(Error::from(DV_E_LINDEX))?;
            let s: IStream = NetStream { file: e.file, size: e.size, pos: Mutex::new(0), cache: Mutex::new(BlockCache::new()), read: self.read.clone() }.into();
            return Ok(STGMEDIUM { tymed: TYMED_ISTREAM.0 as u32, u: STGMEDIUM_0 { pstm: ManuallyDrop::new(Some(s)) }, pUnkForRelease: ManuallyDrop::new(None) });
        }
        if f.cfFormat == CF_UNICODETEXT {
            let w: Vec<u8> = self.text.encode_utf16().chain([0]).flat_map(|c| c.to_le_bytes()).collect();
            return Ok(medium_global(hglobal(&w)?));
        }
        if f.cfFormat == self.cf_effect {
            return Ok(medium_global(hglobal(&DROPEFFECT_COPY.0.to_le_bytes())?));
        }
        Err(DV_E_FORMATETC.into())
    }

    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        let f = unsafe { &*pformatetc };
        if self.formats().iter().any(|x| x.cfFormat == f.cfFormat && x.tymed & f.tymed != 0) { S_OK } else { DV_E_FORMATETC }
    }

    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, pformatetcout: *mut FORMATETC) -> HRESULT {
        if !pformatetcout.is_null() {
            unsafe { (*pformatetcout).ptd = std::ptr::null_mut() };
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(&self, _: *const FORMATETC, pmedium: *const STGMEDIUM, frelease: BOOL) -> Result<()> {
        // Explorer reports "Performed DropEffect" / "Paste Succeeded" here; nothing to do
        if frelease.as_bool() && !pmedium.is_null() {
            unsafe { ReleaseStgMedium(pmedium as *mut _) };
        }
        Ok(())
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> Result<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        unsafe { SHCreateStdEnumFmtEtc(&self.formats()) }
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

/// One remote file, read over the network as Explorer copies it.
#[implement(IStream)]
struct NetStream {
    file: u32,
    size: u64,
    pos: Mutex<u64>,
    cache: Mutex<BlockCache>,
    read: Reader,
}

#[allow(non_snake_case)]
impl ISequentialStream_Impl for NetStream_Impl {
    fn Read(&self, pv: *mut core::ffi::c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        let mut pos = self.pos.lock().unwrap();
        let r = self.cache.lock().unwrap().read(&self.read, self.file, self.size, *pos, cb);
        match r {
            Ok(d) => {
                unsafe { std::ptr::copy_nonoverlapping(d.as_ptr(), pv as *mut u8, d.len()) };
                if !pcbread.is_null() {
                    unsafe { *pcbread = d.len() as u32 };
                }
                *pos += d.len() as u64;
                if (d.len() as u32) < cb { S_FALSE } else { S_OK }
            }
            Err(e) => {
                crate::log!("remote file read: {e}");
                STG_E_READFAULT
            }
        }
    }

    fn Write(&self, _: *const core::ffi::c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

#[allow(non_snake_case)]
impl IStream_Impl for NetStream_Impl {
    fn Seek(&self, dlibmove: i64, dworigin: STREAM_SEEK, plibnewposition: *mut u64) -> Result<()> {
        let mut pos = self.pos.lock().unwrap();
        let base = match dworigin {
            STREAM_SEEK_SET => 0i64,
            STREAM_SEEK_CUR => *pos as i64,
            STREAM_SEEK_END => self.size as i64,
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        let new = base.checked_add(dlibmove).filter(|n| *n >= 0).ok_or(Error::from(STG_E_INVALIDFUNCTION))?;
        *pos = new as u64;
        if !plibnewposition.is_null() {
            unsafe { *plibnewposition = *pos };
        }
        Ok(())
    }

    fn SetSize(&self, _: u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn CopyTo(&self, _: Ref<IStream>, _: u64, _: *mut u64, _: *mut u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Commit(&self, _: &STGC) -> Result<()> {
        Ok(())
    }
    fn Revert(&self) -> Result<()> {
        Ok(())
    }
    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }
    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn Stat(&self, pstatstg: *mut STATSTG, _: &STATFLAG) -> Result<()> {
        if pstatstg.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *pstatstg = STATSTG { r#type: STGTY_STREAM.0 as u32, cbSize: self.size, ..Default::default() };
        }
        Ok(())
    }

    fn Clone(&self) -> Result<IStream> {
        Err(E_NOTIMPL.into())
    }
}

/// Build the clipboard object for an offer.
pub(crate) fn data_object(o: &Offer, text: &str, read: Reader) -> IDataObject {
    let mut entries: Vec<Entry> = o.dirs.iter().map(|d| Entry { name: d.replace('/', "\\"), size: 0, dir: true, file: 0 }).collect();
    entries.extend(o.files.iter().enumerate().map(|(i, (f, size))| Entry { name: f.replace('/', "\\"), size: *size, dir: false, file: i as u32 }));
    FilesData { entries, text: text.to_string(), read, cf_desc: cf("FileGroupDescriptorW"), cf_contents: cf("FileContents"), cf_effect: cf("Preferred DropEffect") }.into()
}

type Job = (Offer, String, Reader, crossbeam_channel::Sender<bool>);

/// OLE wants a single-threaded apartment with a message loop that stays alive for as long as
/// our object is on the clipboard (Explorer calls back into it when pasting).
pub struct OleThread {
    tx: crossbeam_channel::Sender<Job>,
    thread_id: u32,
}

impl OleThread {
    pub fn start() -> Option<OleThread> {
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        let (id_tx, id_rx) = crossbeam_channel::bounded(1);
        std::thread::spawn(move || unsafe {
            if let Err(e) = OleInitialize(None) {
                crate::log!("OLE unavailable: {e}");
                let _ = id_tx.send(0);
                return;
            }
            if super::service::agent() {
                // as SYSTEM, COM would refuse Explorer (the user) calling back to paste the files
                if let Err(e) = CoInitializeSecurity(None, -1, None, None, RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IDENTIFY, None, EOAC_NONE, None) {
                    crate::log!("COM security: {e}");
                }
            }
            let _ = id_tx.send(GetCurrentThreadId());
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                while let Ok((o, text, read, done)) = rx.try_recv() {
                    let r = OleSetClipboard(&data_object(&o, &text, read));
                    if let Err(e) = &r {
                        crate::log!("virtual files on clipboard: {e}");
                    }
                    let _ = done.send(r.is_ok());
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
        let thread_id = id_rx.recv().ok().filter(|id| *id != 0)?;
        Some(OleThread { tx, thread_id })
    }

    pub fn set(&self, o: &Offer, text: &str, read: Reader) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_APP};
        let (done_tx, done_rx) = crossbeam_channel::bounded(1);
        if self.tx.send((o.clone(), text.to_string(), read, done_tx)).is_err() {
            return false;
        }
        unsafe { PostThreadMessageW(self.thread_id, WM_APP, 0, 0) };
        done_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap_or(false)
    }
}
