use crate::layout::{Layout, Mon};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

pub const NOISE: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
pub const NOISE_PAIR: &str = "Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s";
pub const TCP_PORT: u16 = 47821;
pub const UDP_PORT: u16 = 47820;
pub const UI_PORT: u16 = 47822;

#[derive(Serialize, Deserialize, Clone)]
pub struct Peer {
    pub pk: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Config {
    pub private_key: String,
    pub public_key: String,
    pub trusted: BTreeMap<String, Peer>,
    /// devices the user removed: never trusted again through another device's list, only by pairing anew
    #[serde(default)]
    pub forgotten: BTreeSet<String>,
    pub layout: Layout,
    /// start-at-login was switched on once on first run; after that it is the user's choice
    #[serde(default)]
    pub autostart_init: bool,
    #[serde(default)]
    pub history: crate::history::HistCfg,
    /// Ubuntu: Super+V was registered as a GNOME shortcut once (then it is the user's)
    #[serde(default)]
    pub gnome_hotkey: bool,
    /// "dark" or "light" picked on the settings page; none = follow the system
    #[serde(default)]
    pub theme: Option<String>,
    /// key mappings used while this device's keyboard drives a peer (peer id -> rules);
    /// no entry = the defaults for the two operating systems
    #[serde(default)]
    pub keymaps: HashMap<String, Vec<crate::keymap::Rule>>,
    /// the user said "later" to this release: no notice window for it again
    #[serde(default)]
    pub update_dismissed: Option<String>,
    /// the emergency escape combination (HID usages)
    #[serde(default = "default_escape")]
    pub escape_keys: Vec<u16>,
}

fn default_escape() -> Vec<u16> {
    crate::escape::DEFAULT_KEYS.to_vec()
}

pub fn dir(kind: fn() -> Option<PathBuf>) -> PathBuf {
    kind().unwrap_or_else(std::env::temp_dir).join("hyphashare")
}

fn path() -> PathBuf {
    dir(dirs::config_dir).join("config.json")
}

/// Device id = first 6 bytes of the static public key.
pub fn id_of(pk: &[u8]) -> String {
    hex::encode(&pk[..6])
}

impl Config {
    pub fn load() -> Config {
        let mut c: Config = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if c.private_key.is_empty() {
            let kp = snow::Builder::new(NOISE.parse().unwrap()).generate_keypair().unwrap();
            c.private_key = hex::encode(kp.private);
            c.public_key = hex::encode(kp.public);
            c.escape_keys = default_escape(); // a fresh config is not read through serde's defaults
            c.save();
        }
        // boxes of unpaired devices left behind by versions before 1.4.0
        let forgotten = c.forgotten.clone();
        c.layout.rects.retain(|k, _| !forgotten.contains(k.split_once('/').map_or(k.as_str(), |(d, _)| d)));
        // a list switched by hand before 1.4.0 gives way to the boxes
        let me = hex::decode(&c.public_key).map(|pk| id_of(&pk)).unwrap_or_default();
        let known: Vec<String> = c.trusted.keys().cloned().chain([me]).collect();
        c.layout.disabled = crate::layout::apart(&c.layout, &known);
        c
    }

    pub fn save(&self) {
        let p = path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap()).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)); // holds the private key
            }
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

#[derive(Serialize, Clone)]
pub struct Nearby {
    pub name: String,
    pub ip: IpAddr,
    /// every address this device was heard from (the same device can arrive via more than one);
    /// `ip` is the one that last worked, tried first
    #[serde(skip)]
    pub ips: Vec<IpAddr>,
    #[serde(skip)]
    pub seen: Option<Instant>,
    /// heard over a private overlay network (Tailscale) rather than the local network
    #[serde(skip)]
    pub overlay: bool,
}

impl Nearby {
    /// The address that last worked first, then the others.
    pub fn addrs(&self) -> Vec<IpAddr> {
        std::iter::once(self.ip).chain(self.ips.iter().copied().filter(|i| *i != self.ip)).collect()
    }
}

#[derive(Serialize, Clone)]
pub struct Online {
    pub name: String,
    pub ip: IpAddr,
    pub mons: Vec<Mon>,
    /// None until the device says (versions before 1.1.0 never do)
    pub os: Option<String>,
}

/// State shared between core, network, clipboard and the settings page.
pub struct Shared {
    pub me: String,
    pub name: String,
    pub token: String,
    pub cfg: Mutex<Config>,
    pub my_mons: Mutex<Vec<Mon>>,
    pub nearby: Mutex<HashMap<String, Nearby>>,
    pub online: Mutex<HashMap<String, Online>>,
    /// code this device shows while someone pairs with it
    pub pair_code: Mutex<Option<String>>,
    /// we started pairing with this device id and wait for the user to type its code
    pub pair_wait: Mutex<Option<(String, crossbeam_channel::Sender<String>)>>,
    /// last pairing status for the settings page: {k: enter_code|paired|failed, name?, why?}
    pub pair_msg: Mutex<serde_json::Value>,
    pub history: Mutex<crate::history::History>,
    /// requests to open the history picker, served by the main thread
    pub show_history: (crossbeam_channel::Sender<()>, crossbeam_channel::Receiver<()>),
    pub clip: std::sync::OnceLock<crossbeam_channel::Sender<crate::clip::Cmd>>,
    /// files this device offered: transfer id -> source file paths (in offer order)
    pub offers: Mutex<HashMap<u64, Vec<std::path::PathBuf>>>,
    pub net: std::sync::OnceLock<std::sync::Arc<crate::net::Net>>,
    /// a newer release on GitHub, once found
    pub new_version: Mutex<Option<String>>,
}

impl Shared {
    pub fn private_key(&self) -> Vec<u8> {
        hex::decode(&self.cfg.lock().unwrap().private_key).unwrap()
    }
    pub fn is_disabled(&self, id: &str) -> bool {
        self.cfg.lock().unwrap().layout.disabled.iter().any(|d| d == id)
    }
}
