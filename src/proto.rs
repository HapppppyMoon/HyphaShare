use crate::layout::{Layout, Mon};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Msg {
    /// First message on every connection. bulk = one-shot connection for big clipboard payloads.
    Hello { name: String, bulk: bool },
    Ping,
    Monitors(Vec<Mon>),
    Layout(Layout),
    /// absolute position in the receiver's own pixel space
    Move { x: i32, y: i32 },
    /// 1 left, 2 middle, 3 right, 8 back, 9 forward
    Button { b: u8, down: bool },
    /// 120 = one notch; dy > 0 = up, dx > 0 = right
    Wheel { dx: i32, dy: i32 },
    Key { hid: u16, down: bool },
    ClipText(String),
    ClipImage(Vec<u8>),
    /// relative paths; roots = top-level entries to put on the clipboard
    ClipFiles { roots: Vec<String>, dirs: Vec<String>, files: Vec<(String, Vec<u8>)> },
    /// files were copied: names and sizes only. Contents are fetched with FileRead when pasted.
    /// origin = full paths of the copied items on the sending device (pasted as text elsewhere)
    FileOffer { xfer: u64, roots: Vec<String>, dirs: Vec<String>, files: Vec<(String, u64)>, origin: Vec<String> },
    FileRead { req: u64, xfer: u64, idx: u32, offset: u64, len: u32 },
    FileData { req: u64, data: Result<Vec<u8>, String> },
    /// the sender's other paired devices (public key, name, address if connected), so joining one joins all
    Peers(Vec<(String, String, Option<std::net::IpAddr>)>),
    /// the user removed this device id: everyone drops it
    Forget(String),
    /// the sender's operating system ("windows", "linux", "macos"); picks default key mappings.
    /// New variants go at the end: older versions skip what they cannot decode.
    Os(String),
}

/// Events into the core loop.
pub enum Ev {
    /// cursor moved while not captured: OS position (may be unclamped on Windows) and direction
    /// held = a mouse button is down (dragging): never cross an edge then
    LocalMotion { pos: (i32, i32), d: (i32, i32), held: bool },
    /// captured: relative motion / buttons / keys
    Delta(i32, i32),
    Button(u8, bool),
    Wheel(i32, i32),
    Key(u16, bool),
    ClipChanged,
    /// the history hotkey (Win+V / Super+V) was pressed on this device
    ShowHistory,
    /// clipboard worker produced something to broadcast
    ClipOut(Msg),
    PeerUp(String),
    PeerDown(String),
    Net(String, Msg),
    SetLayout(Layout),
    Tick,
    /// the escape keys were pressed: take the cursor back and drop every connection
    Escape,
}

impl Ev {
    /// For the log when the core loop hangs on one.
    pub fn name(&self) -> &'static str {
        match self {
            Ev::LocalMotion { .. } => "LocalMotion",
            Ev::Delta(..) => "Delta",
            Ev::Button(..) => "Button",
            Ev::Wheel(..) => "Wheel",
            Ev::Key(..) => "Key",
            Ev::ClipChanged => "ClipChanged",
            Ev::ShowHistory => "ShowHistory",
            Ev::ClipOut(_) => "ClipOut",
            Ev::PeerUp(_) => "PeerUp",
            Ev::PeerDown(_) => "PeerDown",
            Ev::Net(..) => "Net",
            Ev::SetLayout(_) => "SetLayout",
            Ev::Tick => "Tick",
            Ev::Escape => "Escape",
        }
    }
}
