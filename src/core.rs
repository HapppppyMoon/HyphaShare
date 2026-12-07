//! The single loop that owns cursor focus: decides when the cursor leaves this device,
//! tracks it on remote devices, and applies what peers send us.
use crate::config::Shared;
use crate::layout::{self, Layout, Mon};
use crate::net::Net;
use crate::platform::Platform;
use crate::proto::{Ev, Msg};
use crossbeam_channel::{Receiver, Sender};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Focus {
    dev: String,
    pos: (i32, i32),
}

pub struct Core {
    sh: Arc<Shared>,
    net: Arc<Net>,
    plat: Arc<dyn Platform>,
    clip: Sender<crate::clip::Cmd>,
    focus: Option<Focus>,
    /// where the cursor left this device, used if the remote vanishes
    home: (i32, i32),
    keys: HashSet<u16>,
    buttons: HashSet<u8>,
    /// last time a peer moved our cursor; our own replayed moves must not look like edge pushes
    injected: Instant,
    /// one log line per cursor hand-over saying where keys go (diagnostics)
    key_logged: bool,
    mapper: crate::keymap::Mapper,
    /// keys and buttons a peer holds down here, released if it goes away mid-press
    remote_held: HashSet<(String, u16, bool)>,
    /// diagnostics: the device whose cursor input was last applied or ignored here, and when
    last_in: Option<(String, Instant, bool)>,
}

/// The .deb replaces the program file while the old one keeps running. When that happens,
/// start the new version in place, so installing a .deb is all a reinstall takes.
#[cfg(target_os = "linux")]
fn restart_if_updated() {
    let Ok(target) = std::fs::read_link("/proc/self/exe") else { return };
    let Some(path) = target.to_str().and_then(|p| p.strip_suffix(" (deleted)")) else { return };
    if std::path::Path::new(path).exists() {
        crate::log!("new version installed, restarting");
        crate::restart_with(std::path::Path::new(path));
    }
}

#[cfg(not(target_os = "linux"))]
fn restart_if_updated() {} // the Windows installer stops and restarts the program itself

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

impl Core {
    pub fn new(sh: Arc<Shared>, net: Arc<Net>, plat: Arc<dyn Platform>, clip: Sender<crate::clip::Cmd>) -> Core {
        Core { sh, net, plat, clip, focus: None, home: (0, 0), keys: HashSet::new(), buttons: HashSet::new(), injected: Instant::now(), key_logged: false, mapper: Default::default(), remote_held: HashSet::new(), last_in: None }
    }

    pub fn run(mut self, rx: Receiver<Ev>) {
        while let Ok(ev) = rx.recv() {
            // the escape watchdog sees what the loop is busy with and for how long
            *crate::escape::BUSY_WITH.lock().unwrap() = ev.name();
            crate::escape::BUSY_SINCE.store(now_ms().max(1), std::sync::atomic::Ordering::SeqCst);
            self.handle(ev);
            crate::escape::BUSY_SINCE.store(0, std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn mons_of(&self, dev: &str) -> Vec<Mon> {
        if dev == self.sh.me {
            return self.sh.my_mons.lock().unwrap().clone();
        }
        self.sh.online.lock().unwrap().get(dev).map(|o| o.mons.clone()).unwrap_or_default()
    }

    /// Where does leaving `mon` of `dev` through `side` at `p` go?
    fn route(&self, dev: &str, mon: &Mon, side: layout::Side, p: (i32, i32)) -> Option<(String, (i32, i32))> {
        let me = self.sh.me.clone();
        let mut all: Vec<(String, Vec<Mon>)> = vec![(me, self.sh.my_mons.lock().unwrap().clone())];
        all.extend(self.sh.online.lock().unwrap().iter().map(|(k, o)| (k.clone(), o.mons.clone())));
        let devs: Vec<(&str, &[Mon])> = all.iter().map(|(k, m)| (k.as_str(), m.as_slice())).collect();
        let lay = self.sh.cfg.lock().unwrap().layout.clone();
        layout::route(&devs, &lay, dev, mon, side, p)
    }

    fn release_remote(&mut self) {
        self.mapper.reset();
        if let Some(f) = &self.focus {
            for k in self.keys.drain() {
                self.net.send(&f.dev, Msg::Key { hid: k, down: false });
            }
            for b in self.buttons.drain() {
                self.net.send(&f.dev, Msg::Button { b, down: false });
            }
        }
    }

    fn go(&mut self, dev: String, p: (i32, i32)) {
        if self.focus.as_ref().map(|f| &f.dev) != Some(&dev) {
            self.key_logged = false;
        }
        if dev == self.sh.me {
            self.release_remote();
            if self.focus.take().is_some() {
                self.plat.ungrab(p);
            } else {
                self.plat.warp(p); // jump across a dead zone between this device's own monitors
            }
            return;
        }
        if self.focus.as_ref().is_some_and(|f| f.dev != dev) {
            self.release_remote();
        }
        if self.focus.is_none() {
            let mons = self.mons_of(&self.sh.me);
            let park = layout::nearest(&mons, self.home).map(|i| mons[i].center()).unwrap_or(self.home);
            if !self.plat.grab(park) {
                return; // another app holds the mouse; stay here rather than lose the cursor
            }
        }
        if self.focus.as_ref().map(|f| &f.dev) != Some(&dev) {
            crate::log!("cursor -> {dev} at {p:?} (its monitors {:?})", self.mons_of(&dev));
        }
        self.net.send(&dev, Msg::Move { x: p.0, y: p.1 });
        self.focus = Some(Focus { dev, pos: p });
    }

    fn handle(&mut self, ev: Ev) {
        match ev {
            Ev::LocalMotion { pos, d, held } => {
                // dragging (a screenshot selection, a window) must stay where it is
                if held || self.focus.is_some() || self.injected.elapsed() < Duration::from_millis(300) {
                    return;
                }
                let mons = self.mons_of(&self.sh.me);
                let Some(i) = layout::nearest(&mons, pos) else { return };
                let p = mons[i].clamp(pos); // Windows hooks can report a point past the edge
                if let Some((i, side)) = layout::exit_side(&mons, p, d) {
                    if let Some((dev, q)) = self.route(&self.sh.me.clone(), &mons[i], side, p) {
                        self.home = p;
                        self.go(dev, q);
                    }
                }
            }
            Ev::Delta(dx, dy) => {
                let Some(f) = &self.focus else { return };
                let (dev, cur) = (f.dev.clone(), f.pos);
                let mons = self.mons_of(&dev);
                if mons.is_empty() {
                    // diagnostics: the cursor is on a device whose screens we do not know; motion goes nowhere
                    if self.last_in.as_ref().is_none_or(|l| l.0 != "?mons") {
                        self.last_in = Some(("?mons".into(), Instant::now(), false));
                        crate::log!("cursor on {dev} but its monitors are unknown: mouse motion dropped");
                    }
                    return;
                }
                match layout::step(&mons, cur, (dx, dy)) {
                    Ok(p) => self.go(dev, p),
                    // dragging on the other device: stay on it, like on this one
                    Err((_, _, c)) if !self.buttons.is_empty() => {
                        if c != cur {
                            self.go(dev, c);
                        }
                    }
                    Err((i, side, c)) => match self.route(&dev, &mons[i], side, c) {
                        Some((to, q)) => self.go(to, q),
                        None if c != cur => self.go(dev, c),
                        None => {}
                    },
                }
            }
            Ev::Button(b, down) => {
                if let Some(f) = &self.focus {
                    self.net.send(&f.dev, Msg::Button { b, down });
                    if down { self.buttons.insert(b) } else { self.buttons.remove(&b) };
                }
            }
            Ev::Wheel(dx, dy) => {
                if let Some(f) = &self.focus {
                    self.net.send(&f.dev, Msg::Wheel { dx, dy });
                }
            }
            Ev::Key(hid, down) => {
                // which key is never logged: the log must not become a keylogger
                if down && !self.key_logged {
                    self.key_logged = true;
                    crate::log!("keyboard -> {}", self.focus.as_ref().map_or("this device", |f| f.dev.as_str()));
                }
                if let Some(f) = &self.focus {
                    let dev = f.dev.clone();
                    let rules = self.rules_for(&dev);
                    for (hid, down) in self.mapper.key(&rules, hid, down, Instant::now()) {
                        self.net.send(&dev, Msg::Key { hid, down });
                        if down { self.keys.insert(hid) } else { self.keys.remove(&hid) };
                    }
                }
            }
            Ev::ShowHistory => {
                if self.sh.cfg.lock().unwrap().history.enabled {
                    let _ = self.sh.show_history.0.send(());
                }
            }
            Ev::ClipChanged => {
                let _ = self.clip.send(crate::clip::Cmd::Local);
            }
            Ev::ClipOut(m) => {
                let ids: Vec<String> = self.sh.online.lock().unwrap().keys().cloned().collect();
                for id in ids.iter().filter(|i| !self.sh.is_disabled(i)) {
                    match &m {
                        Msg::ClipText(_) | Msg::FileOffer { .. } => self.net.send(id, m.clone()),
                        _ => self.net.send_bulk(id, m.clone()),
                    }
                }
            }
            Ev::PeerUp(id) => {
                self.net.send(&id, Msg::Monitors(self.mons_of(&self.sh.me)));
                let lay = self.sh.cfg.lock().unwrap().layout.clone();
                self.net.send(&id, Msg::Layout(lay));
                self.net.send(&id, self.net.peers_for(&id));
                self.net.send(&id, Msg::Os(std::env::consts::OS.into()));
            }
            Ev::Escape => {
                self.release_remote();
                self.keys.clear();
                self.buttons.clear();
                self.focus = None;
                self.net.drop_all();
                crate::escape::acked();
            }
            Ev::PeerDown(id) => {
                // a device that was typing here vanished: let go of what it held down
                for (dev, k, key) in std::mem::take(&mut self.remote_held) {
                    if dev != id {
                        self.remote_held.insert((dev, k, key));
                    } else if key {
                        self.plat.inject(&Msg::Key { hid: k, down: false });
                    } else {
                        self.plat.inject(&Msg::Button { b: k as u8, down: false });
                    }
                }
                if self.focus.as_ref().is_some_and(|f| f.dev == id) {
                    self.mapper.reset();
                    self.keys.clear();
                    self.buttons.clear();
                    self.focus = None;
                    self.plat.ungrab(self.home);
                }
            }
            Ev::Net(id, m) => self.on_net(id, m),
            Ev::SetLayout(l) => self.publish(l),
            Ev::Tick => {
                restart_if_updated();
                let mons = self.plat.monitors();
                let changed = {
                    let mut mine = self.sh.my_mons.lock().unwrap();
                    let c = *mine != mons && !mons.is_empty();
                    if c {
                        *mine = mons.clone();
                    }
                    c
                };
                if changed {
                    self.net.broadcast(&Msg::Monitors(mons));
                }
                self.autoplace();
            }
        }
    }

    /// Version is a counter that also follows the clock, so a device whose clock runs
    /// behind still wins when it holds the newest edit.
    fn publish(&self, mut l: Layout) {
        let cur = self.sh.cfg.lock().unwrap().layout.version;
        l.version = now_ms().max(cur + 1);
        self.save_layout(l.clone());
        self.net.broadcast(&Msg::Layout(l));
    }

    /// Every known monitor gets a spot: devices without one go to the right of the
    /// arrangement, keeping their own monitor arrangement, so the cursor can always cross.
    fn autoplace(&self) {
        let mut all: Vec<(String, Vec<Mon>)> = vec![(self.sh.me.clone(), self.sh.my_mons.lock().unwrap().clone())];
        let mut peers: Vec<(String, Vec<Mon>)> = self.sh.online.lock().unwrap().iter().map(|(k, o)| (k.clone(), o.mons.clone())).collect();
        peers.sort_by(|a, b| a.0.cmp(&b.0));
        all.extend(peers);
        let mut l = self.sh.cfg.lock().unwrap().layout.clone();
        if layout::autoplace(&mut l, &all) {
            self.publish(l);
        }
    }

    /// The user's mappings for driving `dev`, or the defaults for the two operating systems.
    fn rules_for(&self, dev: &str) -> Vec<crate::keymap::Rule> {
        if let Some(r) = self.sh.cfg.lock().unwrap().keymaps.get(dev) {
            return r.clone();
        }
        let os = self.sh.online.lock().unwrap().get(dev).and_then(|o| o.os.clone());
        crate::keymap::defaults(std::env::consts::OS, os.as_deref())
    }

    fn save_layout(&self, l: Layout) {
        let mut c = self.sh.cfg.lock().unwrap();
        c.layout = l;
        c.save();
    }

    fn on_net(&mut self, id: String, m: Msg) {
        // disabled devices may not drive this one or push clipboard into it
        let disabled = self.sh.is_disabled(&id) || self.sh.is_disabled(&self.sh.me);
        match m {
            Msg::Monitors(v) => {
                if let Some(o) = self.sh.online.lock().unwrap().get_mut(&id) {
                    o.mons = v;
                }
                self.autoplace();
            }
            Msg::Layout(l) => {
                let mine = self.sh.cfg.lock().unwrap().layout.clone();
                if l.version > mine.version {
                    self.save_layout(l);
                    self.autoplace();
                } else if l.version < mine.version {
                    self.net.send(&id, Msg::Layout(mine)); // sender is behind: catch it up
                }
            }
            Msg::Move { .. } | Msg::Button { .. } | Msg::Wheel { .. } | Msg::Key { .. } if !disabled => {
                // Someone is using another device's mouse or keyboard to drive this one, while this
                // device still thinks its own cursor is away. Only one set is used at a time, so the
                // one in use wins: take the cursor back and follow it. Without this both devices hide
                // their cursors and drop each other's input until the escape keys are pressed.
                if let Some(f) = &self.focus {
                    crate::log!("{id} drives this device while its cursor was on {}: taking the cursor back", f.dev);
                    self.release_remote();
                    self.focus = None;
                    let to = if let Msg::Move { x, y } = m { (x, y) } else { self.home };
                    self.plat.ungrab(to);
                }
                if matches!(m, Msg::Key { down: true, .. }) && !self.key_logged {
                    self.key_logged = true;
                    crate::log!("keyboard <- {id}");
                }
                if let Msg::Move { x, y } = m {
                    if self.last_in.as_ref().is_none_or(|(d, t, _)| *d != id || t.elapsed() > Duration::from_secs(2)) {
                        crate::log!("cursor <- {id} at ({x}, {y})");
                    }
                    self.last_in = Some((id.clone(), Instant::now(), true));
                }
                self.injected = Instant::now();
                self.plat.inject(&m);
                match m {
                    Msg::Key { hid, down } => {
                        if down { self.remote_held.insert((id.clone(), hid, true)) } else { self.remote_held.remove(&(id.clone(), hid, true)) };
                    }
                    Msg::Button { b, down } => {
                        if down { self.remote_held.insert((id.clone(), b as u16, false)) } else { self.remote_held.remove(&(id.clone(), b as u16, false)) };
                    }
                    _ => {}
                }
            }
            Msg::Move { .. } | Msg::Button { .. } | Msg::Wheel { .. } | Msg::Key { .. } => {
                if self.last_in.as_ref().is_none_or(|(d, t, _)| *d != id || t.elapsed() > Duration::from_secs(2)) {
                    crate::log!("input from {id} ignored: sharing is off for one of the two devices");
                }
                self.last_in = Some((id.clone(), Instant::now(), false));
            }
            Msg::FileRead { req, xfer, idx, offset, len } if !disabled => {
                let (net, sh) = (self.net.clone(), self.sh.clone());
                std::thread::spawn(move || net.send(&id, Msg::FileData { req, data: crate::clip::serve_read(&sh, xfer, idx, offset, len) }));
            }
            Msg::FileData { req, data } => self.net.answer(req, data),
            Msg::Peers(v) => self.net.learn(v),
            Msg::Os(os) => {
                if let Some(o) = self.sh.online.lock().unwrap().get_mut(&id) {
                    o.os = Some(os.chars().take(16).collect());
                }
            }
            Msg::Forget(f) => self.net.forget(if f == self.sh.me { &id } else { &f }), // about me: the sender unpaired me
            Msg::ClipText(_) | Msg::ClipImage(_) | Msg::ClipFiles { .. } | Msg::FileOffer { .. } if !disabled => {
                let _ = self.clip.send(crate::clip::Cmd::Remote(id, crate::clip::nfc(m)));
            }
            _ => {}
        }
    }
}
