use crate::layout::Mon;
use crate::proto::{Ev, Msg};
use crossbeam_channel::Sender;
use std::sync::Arc;

pub trait Platform: Send + Sync {
    fn monitors(&self) -> Vec<Mon>;
    /// Start capturing all mouse/keyboard input; hide the cursor parked at `park`.
    /// False when the mouse could not be captured (nothing changed then).
    fn grab(&self, park: (i32, i32)) -> bool;
    fn ungrab(&self, to: (i32, i32));
    fn warp(&self, to: (i32, i32));
    /// Replay Move/Button/Wheel/Key from a peer.
    fn inject(&self, m: &Msg);
    /// Put files on the clipboard: file managers paste the files, everything else pastes `text`.
    /// false = not handled here.
    fn set_files(&self, _paths: &[std::path::PathBuf], _text: &str) -> bool {
        false
    }
    /// Put files that live on another device on the clipboard; their contents are read with
    /// `read(file index, offset, length)` only when pasted into a file manager.
    #[cfg_attr(target_os = "linux", allow(dead_code))] // Linux shows remote files through vfs instead
    fn set_remote_files(&self, _offer: &crate::vfs::Offer, _text: &str, _read: crate::vfs::Reader) -> bool {
        false
    }
    /// Platform-specific clipboard writes; false = let arboard do it.
    fn set_text(&self, _t: &str) -> bool {
        false
    }
    fn set_image(&self, _w: usize, _h: usize, _rgba: &[u8]) -> bool {
        false
    }
}

/// Where the mouse cursor is, and the usable area of the monitor it is on, in this OS's screen
/// units (pixels on Windows and Linux, points on macOS).
#[cfg(target_os = "linux")]
pub use x11::pointer_area;
#[cfg(target_os = "macos")]
pub use mac::pointer_area;
#[cfg(windows)]
pub use windows::pointer_area;

#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
pub fn start(tx: Sender<Ev>) -> Result<Arc<dyn Platform>, String> {
    x11::X::start(tx)
}

#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(target_os = "macos")]
pub fn start(tx: Sender<Ev>) -> Result<Arc<dyn Platform>, String> {
    mac::Mac::start(tx)
}

#[cfg(windows)]
pub(crate) mod vclip;
#[cfg(windows)]
pub mod service;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub fn start(tx: Sender<Ev>) -> Result<Arc<dyn Platform>, String> {
    windows::Win::start(tx)
}
