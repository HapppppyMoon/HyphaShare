//! LAN discovery (UDP broadcast), Noise-encrypted TCP sessions, pairing with a 6-digit code.
use crate::config::*;
use crate::proto::{Ev, Msg};
use crossbeam_channel::{unbounded, Receiver, RecvTimeoutError, Sender};
use sha2::{Digest, Sha256};
use snow::TransportState;
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const MAX_MSG: usize = 1 << 30; // reject anything bigger from the wire

struct Session {
    out: Sender<Msg>,
    stream: TcpStream,
    epoch: u64,
    /// session dialed by the smaller id; used to pick one when both sides dial at once
    canonical: bool,
}

pub struct Net {
    sh: Arc<Shared>,
    tx: Sender<Ev>,
    peers: Mutex<HashMap<String, Session>>,
    dialing: Mutex<HashSet<String>>,
    epoch: Mutex<u64>,
    /// per-peer connections used to fetch file contents
    data_links: Mutex<HashMap<String, (TcpStream, Mutex<TransportState>)>>,
    /// file reads waiting for an answer over the main session
    pending: Mutex<HashMap<u64, Sender<Result<Vec<u8>, String>>>>,
    /// failed pairing attempts in a row, and when the last one failed
    pair_fails: Mutex<(u32, Option<Instant>)>,
    /// addresses of paired devices, heard from other devices (reaches them off the local network)
    heard: Mutex<HashMap<String, IpAddr>>,
}

/// After this many wrong codes in a row, pairing requests are refused for PAIR_LOCK.
const PAIR_TRIES: u32 = 3;
const PAIR_LOCK: Duration = Duration::from_secs(600);

fn pair_locked(f: (u32, Option<Instant>), now: Instant) -> bool {
    f.0 >= PAIR_TRIES && f.1.is_some_and(|t| now.duration_since(t) < PAIR_LOCK)
}

/// The peer answered that it cannot give the file (deleted, or forgotten after a restart).
fn gone(e: String) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, e)
}

fn err<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::other(e.to_string())
}

fn write_frame(s: &mut TcpStream, data: &[u8]) -> io::Result<()> {
    let mut f = (data.len() as u16).to_be_bytes().to_vec();
    f.extend_from_slice(data);
    s.write_all(&f)
}

fn read_frame(s: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut l = [0u8; 2];
    s.read_exact(&mut l)?;
    let mut b = vec![0u8; u16::from_be_bytes(l) as usize];
    s.read_exact(&mut b)?;
    Ok(b)
}

fn send_msg(s: &mut TcpStream, ts: &Mutex<TransportState>, m: &Msg) -> io::Result<()> {
    let body = postcard::to_stdvec(m).map_err(err)?;
    let mut plain = (body.len() as u32).to_be_bytes().to_vec();
    plain.extend(body);
    let mut buf = vec![0u8; 65535];
    for chunk in plain.chunks(65535 - 16) {
        let n = ts.lock().unwrap().write_message(chunk, &mut buf).map_err(err)?;
        write_frame(s, &buf[..n])?;
    }
    Ok(())
}

fn recv_msg(s: &mut TcpStream, ts: &Mutex<TransportState>) -> io::Result<Msg> {
    let mut buf = vec![0u8; 65535];
    let mut data = Vec::new();
    let mut want = usize::MAX;
    while data.len() < want {
        let f = read_frame(s)?;
        let n = ts.lock().unwrap().read_message(&f, &mut buf).map_err(err)?;
        data.extend_from_slice(&buf[..n]);
        if want == usize::MAX && data.len() >= 4 {
            want = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize + 4;
            if want > MAX_MSG {
                return Err(err("message too large"));
            }
        }
    }
    postcard::from_bytes(&data[4..]).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn handshake(s: &mut TcpStream, init: bool, key: &[u8], psk: Option<&[u8; 32]>) -> io::Result<(TransportState, Vec<u8>)> {
    let params = if psk.is_some() { NOISE_PAIR } else { NOISE };
    let mut b = snow::Builder::new(params.parse().unwrap()).local_private_key(key).map_err(err)?;
    if let Some(p) = psk {
        b = b.psk(3, p).map_err(err)?;
    }
    let mut hs = if init { b.build_initiator() } else { b.build_responder() }.map_err(err)?;
    let mut buf = vec![0u8; 65535];
    for i in 0..3 {
        if (i % 2 == 0) == init {
            let n = hs.write_message(&[], &mut buf).map_err(err)?;
            write_frame(s, &buf[..n])?;
        } else {
            let f = read_frame(s)?;
            hs.read_message(&f, &mut buf).map_err(err)?;
        }
    }
    let rs = hs.get_remote_static().ok_or_else(|| err("no remote key"))?.to_vec();
    Ok((hs.into_transport_mode().map_err(err)?, rs))
}

/// Online devices of the Tailscale network this device is on (empty if Tailscale isn't installed).
fn overlay_peers() -> Vec<IpAddr> {
    let mut cmds = vec![std::process::Command::new("tailscale")];
    if cfg!(windows) {
        cmds.push(std::process::Command::new(r"C:\Program Files\Tailscale\tailscale.exe"));
    }
    for mut c in cmds {
        c.args(["status", "--json"]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW: no console flashing every few seconds
        if let Ok(out) = c.output() {
            if out.status.success() {
                return parse_overlay_peers(&out.stdout);
            }
        }
    }
    Vec::new()
}

fn parse_overlay_peers(json: &[u8]) -> Vec<IpAddr> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(json) else { return Vec::new() };
    let peers = v["Peer"].as_object().into_iter().flat_map(|m| m.values());
    peers
        .filter(|p| p["Online"].as_bool() == Some(true))
        .filter_map(|p| p["TailscaleIPs"].as_array()?.iter().filter_map(|a| a.as_str()?.parse::<IpAddr>().ok()).find(|ip| ip.is_ipv4()))
        .collect()
}

/// Connect to the first address that answers.
fn open(ips: &[IpAddr], timeout: Duration) -> io::Result<TcpStream> {
    let mut last = err("no address");
    for ip in ips {
        match TcpStream::connect_timeout(&SocketAddr::new(*ip, TCP_PORT), timeout) {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn psk_of(code: &str) -> [u8; 32] {
    Sha256::digest(format!("hyphashare-pair:{code}").as_bytes()).into()
}

impl Net {
    pub fn start(sh: Arc<Shared>, tx: Sender<Ev>) -> io::Result<Arc<Net>> {
        let listener = TcpListener::bind(("0.0.0.0", TCP_PORT))?;
        let udp = UdpSocket::bind(("0.0.0.0", UDP_PORT))?;
        udp.set_broadcast(true)?;
        let net = Arc::new(Net { sh, tx, peers: Mutex::default(), dialing: Mutex::default(), epoch: Mutex::new(0), data_links: Mutex::default(), pending: Mutex::default(), pair_fails: Mutex::default(), heard: Mutex::default() });
        let n = net.clone();
        thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let n = n.clone();
                thread::spawn(move || {
                    let peer = s.peer_addr().ok();
                    if let Err(e) = n.incoming(s) {
                        crate::log!("incoming {peer:?}: {e}");
                    }
                });
            }
        });
        let n = net.clone();
        let u = udp.try_clone()?;
        thread::spawn(move || n.discovery_rx(u));
        let n = net.clone();
        let u = udp.try_clone()?;
        thread::spawn(move || n.overlay_hello(u));
        let n = net.clone();
        thread::spawn(move || n.dial_loop(udp));
        Ok(net)
    }

    fn discovery_rx(&self, u: UdpSocket) {
        let mut buf = [0u8; 512];
        loop {
            // Windows reports "port unreachable" from devices without HyphaShare as a receive error: skip it, keep listening
            let Ok((n, from)) = u.recv_from(&mut buf) else {
                thread::sleep(Duration::from_millis(10));
                continue;
            };
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&buf[..n]) else { continue };
            let (Some(id), Some(name)) = (v["hs"].as_str(), v["name"].as_str()) else { continue };
            if id != self.sh.me {
                let overlay = v["via"].as_str() == Some("overlay");
                let mut near = self.sh.nearby.lock().unwrap();
                // the local network wins while it is still heard: it is faster than the overlay
                if overlay && near.get(id).is_some_and(|n| !n.overlay && n.seen.is_some_and(|t| t.elapsed() < Duration::from_secs(10))) {
                    continue;
                }
                let name: String = name.chars().take(64).collect();
                match near.get_mut(id) {
                    // same device heard on another address of the same kind: remember both, keep the working one first
                    Some(n) if n.overlay == overlay => {
                        if !n.ips.contains(&from.ip()) {
                            n.ips.push(from.ip());
                            if n.ips.len() > 4 {
                                n.ips.remove(0);
                            }
                        }
                        n.name = name;
                        n.seen = Some(Instant::now());
                    }
                    _ => {
                        near.insert(id.to_string(), Nearby { name, ip: from.ip(), ips: vec![from.ip()], seen: Some(Instant::now()), overlay });
                    }
                }
            }
        }
    }

    /// Broadcasts don't cross Tailscale, so say hello to each of its online devices directly.
    fn overlay_hello(&self, udp: UdpSocket) {
        let hello = serde_json::json!({"hs": self.sh.me, "name": self.sh.name, "via": "overlay"}).to_string();
        loop {
            for ip in overlay_peers() {
                let _ = udp.send_to(hello.as_bytes(), (ip, UDP_PORT));
            }
            thread::sleep(Duration::from_secs(3));
        }
    }

    fn dial_loop(self: Arc<Self>, udp: UdpSocket) {
        let hello = serde_json::json!({"hs": self.sh.me, "name": self.sh.name}).to_string();
        loop {
            let _ = udp.send_to(hello.as_bytes(), ("255.255.255.255", UDP_PORT));
            self.sh.nearby.lock().unwrap().retain(|_, n| n.seen.is_some_and(|t| t.elapsed() < Duration::from_secs(10)));
            let trusted: Vec<String> = self.sh.cfg.lock().unwrap().trusted.keys().cloned().collect();
            let connected: HashSet<String> = self.peers.lock().unwrap().keys().cloned().collect();
            let mut targets: Vec<(String, Vec<IpAddr>)> = Vec::new();
            for id in trusted.iter().filter(|i| !connected.contains(*i)) {
                if let Some(nb) = self.sh.nearby.lock().unwrap().get(id) {
                    targets.push((id.clone(), nb.addrs()));
                } else if let Some(ip) = self.heard.lock().unwrap().get(id) {
                    targets.push((format!("addr:{id}"), vec![*ip])); // may be unreachable from here: retried quietly
                }
            }
            // A working session is never swapped for a faster path (Tailscale -> local network): both
            // devices decided the swap on their own, could disagree, and the cursor froze meanwhile.
            // The local network is still preferred when connecting, because discovery lists it first.
            for (tag, ips) in targets {
                if !self.dialing.lock().unwrap().insert(tag.clone()) {
                    continue;
                }
                let n = self.clone();
                thread::spawn(move || {
                    if let Err(e) = n.dial(&ips) {
                        if !tag.starts_with("addr:") {
                            crate::log!("dial {ips:?}: {e}");
                        }
                    }
                    n.dialing.lock().unwrap().remove(&tag);
                });
            }
            thread::sleep(Duration::from_secs(2));
        }
    }

    fn connect(&self, ips: &[IpAddr]) -> io::Result<(TcpStream, TransportState, String)> {
        let mut s = open(ips, Duration::from_secs(2))?;
        s.set_read_timeout(Some(Duration::from_secs(10)))?;
        s.write_all(b"N")?;
        let (ts, rpk) = handshake(&mut s, true, &self.sh.private_key(), None)?;
        let id = self.check_trusted(&rpk)?;
        Ok((s, ts, id))
    }

    fn check_trusted(&self, rpk: &[u8]) -> io::Result<String> {
        let id = id_of(rpk);
        match self.sh.cfg.lock().unwrap().trusted.get(&id) {
            Some(p) if p.pk == hex::encode(rpk) => Ok(id),
            _ => Err(err("device not paired")),
        }
    }

    fn dial(self: &Arc<Self>, ips: &[IpAddr]) -> io::Result<()> {
        let (mut s, ts, id) = self.connect(ips)?;
        let ts = Mutex::new(ts);
        send_msg(&mut s, &ts, &Msg::Hello { name: self.sh.name.clone(), bulk: false })?;
        self.run_session(s, ts, id, true)
    }

    fn incoming(self: &Arc<Self>, mut s: TcpStream) -> io::Result<()> {
        s.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut b = [0u8; 1];
        s.read_exact(&mut b)?;
        match b[0] {
            b'N' => {
                let (ts, rpk) = handshake(&mut s, false, &self.sh.private_key(), None)?;
                let id = self.check_trusted(&rpk)?;
                let ts = Mutex::new(ts);
                match recv_msg(&mut s, &ts)? {
                    Msg::Hello { bulk: true, .. } => {
                        s.set_read_timeout(Some(Duration::from_secs(60)))?;
                        s.set_read_timeout(None)?; // a file-read link idles between pastes
                        while let Ok(m) = recv_msg(&mut s, &ts) {
                            match m {
                                // answered right here: reading files must not wait for the core loop
                                Msg::FileRead { req, xfer, idx, offset, len } => {
                                    let data = crate::clip::serve_read(&self.sh, xfer, idx, offset, len);
                                    send_msg(&mut s, &ts, &Msg::FileData { req, data })?;
                                }
                                m => {
                                    let _ = self.tx.send(Ev::Net(id.clone(), m));
                                }
                            }
                        }
                        Ok(())
                    }
                    Msg::Hello { .. } => self.run_session(s, ts, id, false),
                    _ => Err(err("expected hello")),
                }
            }
            b'P' => self.pair_responder(s),
            _ => Err(err("bad opener")),
        }
    }

    fn run_session(self: &Arc<Self>, mut s: TcpStream, ts: Mutex<TransportState>, id: String, dialed: bool) -> io::Result<()> {
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(Duration::from_secs(7)))?;
        let ip = s.peer_addr()?.ip();
        let canonical = if dialed { self.sh.me < id } else { id < self.sh.me };
        let (out, orx): (Sender<Msg>, Receiver<Msg>) = unbounded();
        let epoch = {
            let mut g = self.epoch.lock().unwrap();
            *g += 1;
            *g
        };
        {
            let mut peers = self.peers.lock().unwrap();
            if let Some(old) = peers.get(&id) {
                // both devices dialed at once: both keep the one dialed by the smaller id
                if old.canonical || !canonical {
                    return Ok(()); // keep the existing session
                }
                let _ = old.stream.shutdown(Shutdown::Both);
            }
            peers.insert(id.clone(), Session { out, stream: s.try_clone()?, epoch, canonical });
        }
        let name = self.sh.cfg.lock().unwrap().trusted.get(&id).map(|p| p.name.clone()).unwrap_or_default();
        {
            // a session replacing another keeps what the device already told us (monitors, OS):
            // it may not send them again, and without its monitors the cursor cannot move there
            let mut online = self.sh.online.lock().unwrap();
            let (mons, os) = online.remove(&id).map(|o| (o.mons, o.os)).unwrap_or_default();
            online.insert(id.clone(), Online { name, ip, mons, os });
        }
        self.worked(&id, ip);
        crate::log!("connected {id} {ip}");
        let _ = self.tx.send(Ev::PeerUp(id.clone()));
        let ts = Arc::new(ts);
        let (mut ws, wts) = (s.try_clone()?, ts.clone());
        thread::spawn(move || {
            loop {
                let m = match orx.recv_timeout(Duration::from_secs(2)) {
                    Ok(m) => m,
                    Err(RecvTimeoutError::Timeout) => Msg::Ping,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                if send_msg(&mut ws, &wts, &m).is_err() {
                    break;
                }
            }
            let _ = ws.shutdown(Shutdown::Both);
        });
        let res = loop {
            match recv_msg(&mut s, &ts) {
                Ok(Msg::Ping | Msg::Hello { .. }) => {}
                Ok(m) => {
                    let _ = self.tx.send(Ev::Net(id.clone(), m));
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {} // a message from a newer version: skip it, keep the session
                Err(e) => break e,
            }
        };
        let _ = s.shutdown(Shutdown::Both);
        let mine = {
            let mut peers = self.peers.lock().unwrap();
            let mine = peers.get(&id).is_some_and(|p| p.epoch == epoch);
            if mine {
                peers.remove(&id);
            }
            mine
        };
        if mine {
            self.sh.online.lock().unwrap().remove(&id);
            crate::log!("disconnected {id}: {res}");
            let _ = self.tx.send(Ev::PeerDown(id));
        }
        Ok(())
    }

    /// Close every session (the escape keys). Devices reconnect by themselves within seconds.
    pub fn drop_all(&self) {
        for p in self.peers.lock().unwrap().values() {
            let _ = p.stream.shutdown(Shutdown::Both);
        }
    }

    pub fn send(&self, id: &str, m: Msg) {
        if let Some(p) = self.peers.lock().unwrap().get(id) {
            let _ = p.out.send(m);
        }
    }

    pub fn broadcast(&self, m: &Msg) {
        for p in self.peers.lock().unwrap().values() {
            let _ = p.out.send(m.clone());
        }
    }

    /// Big payloads go over their own connection so mouse/keyboard traffic never waits behind them.
    pub fn send_bulk(self: &Arc<Self>, id: &str, m: Msg) {
        let Some(ip) = self.sh.online.lock().unwrap().get(id).map(|o| o.ip) else { return };
        let (n, id) = (self.clone(), id.to_string());
        thread::spawn(move || {
            let r = (|| {
                let (mut s, ts, _) = n.connect(&[ip])?;
                let ts = Mutex::new(ts);
                send_msg(&mut s, &ts, &Msg::Hello { name: n.sh.name.clone(), bulk: true })?;
                send_msg(&mut s, &ts, &m)?;
                s.shutdown(Shutdown::Write)
            })();
            if let Err(e) = r {
                // the peer's firewall may block incoming connections; the session it dialed still works
                crate::log!("bulk dial to {ip} failed ({e}), sending over the main session");
                n.send(&id, m);
            }
        });
    }

    /// Read part of a file a peer offered (blocking). Uses a separate connection per peer so
    /// mouse and keyboard never wait behind file data; falls back to the main session.
    pub fn read_remote(self: &Arc<Self>, peer: &str, xfer: u64, idx: u32, offset: u64, len: u32) -> io::Result<Vec<u8>> {
        let req = rand::random::<u64>();
        let ask = Msg::FileRead { req, xfer, idx, offset, len };
        let mut links = self.data_links.lock().unwrap();
        if !links.contains_key(peer) {
            let ip = self.sh.online.lock().unwrap().get(peer).map(|o| o.ip).ok_or_else(|| err("device offline"))?;
            if let Ok((mut s, ts, _)) = self.connect(&[ip]) {
                let ts = Mutex::new(ts);
                if send_msg(&mut s, &ts, &Msg::Hello { name: self.sh.name.clone(), bulk: true }).is_ok() {
                    s.set_read_timeout(Some(Duration::from_secs(30)))?;
                    links.insert(peer.to_string(), (s, ts));
                }
            }
        }
        if let Some((s, ts)) = links.get_mut(peer) {
            let r = send_msg(s, ts, &ask).and_then(|_| recv_msg(s, ts));
            match r {
                Ok(Msg::FileData { req: r2, data }) if r2 == req => return data.map_err(gone),
                _ => {
                    links.remove(peer); // broken link: retry once over the main session
                }
            }
        }
        drop(links);
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.pending.lock().unwrap().insert(req, tx);
        self.send(peer, ask);
        let r = rx.recv_timeout(Duration::from_secs(30)).map_err(|_| err("no answer"));
        self.pending.lock().unwrap().remove(&req);
        r?.map_err(gone)
    }

    /// An answer to read_remote that came over the main session.
    pub fn answer(&self, req: u64, data: Result<Vec<u8>, String>) {
        if let Some(tx) = self.pending.lock().unwrap().remove(&req) {
            let _ = tx.send(data);
        }
    }

    /// Initiator side: connect, wait for the user to type the code shown on the other device.
    pub fn pair_start(self: &Arc<Self>, target: String, ips: Vec<IpAddr>) {
        let n = self.clone();
        thread::spawn(move || {
            let (ctx, crx) = unbounded();
            *n.sh.pair_wait.lock().unwrap() = Some((target.clone(), ctx));
            *n.sh.pair_msg.lock().unwrap() = serde_json::json!({"k": "enter_code"});
            let r = (|| -> io::Result<String> {
                let mut s = open(&ips, Duration::from_secs(3))?;
                n.worked(&target, s.peer_addr()?.ip());
                s.set_read_timeout(Some(Duration::from_secs(15)))?;
                s.write_all(b"P")?;
                let code: String = crx.recv_timeout(Duration::from_secs(120)).map_err(|_| err("timeout"))?;
                let (ts, rpk) = handshake(&mut s, true, &n.sh.private_key(), Some(&psk_of(code.trim())))?;
                let ts = Mutex::new(ts);
                send_msg(&mut s, &ts, &Msg::Hello { name: n.sh.name.clone(), bulk: false })?;
                // the responder only answers if the code matched
                let Msg::Hello { name, .. } = recv_msg(&mut s, &ts).map_err(|_| err("wrong_code"))? else {
                    return Err(err("unexpected reply"));
                };
                n.trust(&rpk, &name);
                Ok(name)
            })();
            *n.sh.pair_wait.lock().unwrap() = None;
            *n.sh.pair_msg.lock().unwrap() = match r {
                Ok(name) => serde_json::json!({"k": "paired", "name": name}),
                Err(e) => serde_json::json!({"k": "failed", "why": e.to_string()}),
            };
        });
    }

    fn pair_responder(self: &Arc<Self>, mut s: TcpStream) -> io::Result<()> {
        // someone guessing codes gets a few tries, then a long wait
        if pair_locked(*self.pair_fails.lock().unwrap(), Instant::now()) {
            return Err(err("too many wrong pairing codes; pairing paused"));
        }
        let code = {
            let mut pc = self.sh.pair_code.lock().unwrap();
            if pc.is_some() {
                return Err(err("pairing already in progress"));
            }
            let code = format!("{:06}", rand::random_range(0..1_000_000u32));
            *pc = Some(code.clone());
            code
        };
        crate::web::open_ui(&self.sh);
        s.set_read_timeout(Some(Duration::from_secs(130)))?;
        let r = (|| -> io::Result<String> {
            let (ts, rpk) = handshake(&mut s, false, &self.sh.private_key(), Some(&psk_of(&code)))?;
            let ts = Mutex::new(ts);
            let Msg::Hello { name, .. } = recv_msg(&mut s, &ts)? else { return Err(err("expected hello")) };
            send_msg(&mut s, &ts, &Msg::Hello { name: self.sh.name.clone(), bulk: false })?;
            self.trust(&rpk, &name);
            Ok(name)
        })();
        *self.sh.pair_code.lock().unwrap() = None;
        {
            let mut f = self.pair_fails.lock().unwrap();
            let now = Instant::now();
            // once a pause has run out, counting starts over
            let n = if f.0 >= PAIR_TRIES && !pair_locked(*f, now) { 1 } else { f.0 + 1 };
            *f = if r.is_ok() { (0, None) } else { (n, Some(now)) };
        }
        *self.sh.pair_msg.lock().unwrap() = match &r {
            Ok(name) => serde_json::json!({"k": "paired", "name": name}),
            Err(_) => serde_json::json!({"k": "failed", "why": "wrong_code_or_timeout"}),
        };
        r.map(|_| ())
    }

    fn trust(&self, rpk: &[u8], name: &str) {
        let mut c = self.sh.cfg.lock().unwrap();
        let name: String = name.chars().take(64).collect();
        let id = id_of(rpk);
        c.forgotten.remove(&id); // paired again on purpose
        c.trusted.insert(id, Peer { pk: hex::encode(rpk), name });
        c.save();
    }

    /// What to tell a newly connected device: every other paired device.
    pub fn peers_for(&self, to: &str) -> Msg {
        // settings before online, like everywhere else: the opposite order deadlocked against the settings page
        let c = self.sh.cfg.lock().unwrap();
        let online = self.sh.online.lock().unwrap();
        Msg::Peers(c.trusted.iter().filter(|(id, _)| *id != to).map(|(id, p)| (p.pk.clone(), p.name.clone(), online.get(id).map(|o| o.ip))).collect())
    }

    /// What else to tell a newly connected device: the devices removed here, so it drops them too
    /// (it may have been off when they were removed).
    pub fn forgets_for(&self, to: &str) -> Vec<Msg> {
        self.sh.cfg.lock().unwrap().forgotten.iter().filter(|id| *id != to).map(|id| Msg::Forget(id.clone())).collect()
    }

    /// A paired device told us about its other paired devices: trust them too, except ones removed here.
    pub fn learn(&self, list: Vec<(String, String, Option<IpAddr>)>) {
        for (pk, name, ip) in list {
            let Ok(rpk) = hex::decode(&pk) else { continue };
            if rpk.len() != 32 {
                continue;
            }
            let id = id_of(&rpk);
            if id == self.sh.me {
                continue;
            }
            let known = {
                let c = self.sh.cfg.lock().unwrap();
                if c.forgotten.contains(&id) {
                    continue;
                }
                c.trusted.get(&id).map(|p| p.pk.clone())
            };
            match known {
                Some(k) if k != pk => continue, // same id, different key: keep what the user paired
                Some(_) => {}
                None => {
                    crate::log!("paired through another device: {id}");
                    self.trust(&rpk, &name);
                }
            }
            if let Some(ip) = ip {
                self.heard.lock().unwrap().insert(id, ip);
            }
        }
    }

    /// Forget a device here and on every connected device.
    pub fn forget_all(&self, id: &str) {
        self.broadcast(&Msg::Forget(id.to_string()));
        self.forget(id);
    }

    pub fn forget(&self, id: &str) {
        self.heard.lock().unwrap().remove(id);
        {
            let mut c = self.sh.cfg.lock().unwrap();
            c.trusted.remove(id);
            c.forgotten.insert(id.to_string());
            c.save();
        }
        // dropping the session's sender lets its writer send what is queued (the Forget itself), then close
        let gone = self.peers.lock().unwrap().remove(id);
        if gone.is_some() {
            self.sh.online.lock().unwrap().remove(id);
            crate::log!("disconnected {id}: unpaired");
            let _ = self.tx.send(Ev::PeerDown(id.to_string()));
        }
        let _ = self.tx.send(Ev::Forgot);
    }

    /// This address reached the device: try it first next time.
    fn worked(&self, id: &str, ip: IpAddr) {
        if let Some(n) = self.sh.nearby.lock().unwrap().get_mut(id) {
            if n.ips.contains(&ip) {
                n.ip = ip;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keypair() -> snow::Keypair {
        snow::Builder::new(NOISE.parse().unwrap()).generate_keypair().unwrap()
    }

    /// A Net over `cfg` with one device "peer" online; history lives in a temp dir named `tag`.
    fn test_net(cfg: Config, tag: &str) -> (Arc<Shared>, Arc<Net>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("hs-{tag}-{}", std::process::id()));
        let sh = Arc::new(Shared {
            me: "me".into(),
            name: "me".into(),
            token: String::new(),
            cfg: Mutex::new(cfg),
            my_mons: Mutex::default(),
            nearby: Mutex::default(),
            online: Mutex::new(HashMap::from([("peer".to_string(), Online { name: "peer".into(), ip: "127.0.0.1".parse().unwrap(), mons: vec![], os: None })])),
            pair_code: Mutex::default(),
            pair_wait: Mutex::default(),
            pair_msg: Mutex::default(),
            history: Mutex::new(crate::history::History::at(dir.clone())),
            show_history: unbounded(),
            clip: Default::default(),
            offers: Default::default(),
            net: Default::default(),
            new_version: Default::default(),
        });
        let (tx, _rx) = unbounded();
        let net = Arc::new(Net { sh: sh.clone(), tx, peers: Mutex::default(), dialing: Mutex::default(), epoch: Mutex::new(0), data_links: Mutex::default(), pending: Mutex::default(), pair_fails: Mutex::default(), heard: Mutex::default() });
        (sh, net, dir)
    }

    /// The settings page refreshing while a device connects must not lock up the app
    /// (it did once: each side waited for the lock the other held).
    #[test]
    fn settings_page_and_new_connection_do_not_deadlock() {
        let mut cfg = Config::default();
        cfg.trusted.insert("peer".into(), Peer { pk: "00".repeat(32), name: "peer".into() });
        let (sh, net, dir) = test_net(cfg, "deadlock");
        let (done, finished) = unbounded();
        let (d1, s1) = (done.clone(), sh.clone());
        thread::spawn(move || {
            for _ in 0..20_000 {
                crate::web::state(&s1); // the settings page asks every second
            }
            let _ = d1.send(());
        });
        thread::spawn(move || {
            for _ in 0..20_000 {
                net.peers_for("x"); // what the app tells a device that just connected
            }
            let _ = done.send(());
        });
        let both = finished.recv_timeout(Duration::from_secs(20)).is_ok() && finished.recv_timeout(Duration::from_secs(20)).is_ok();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(both, "deadlock: the settings page and a new connection waited for each other");
    }

    /// A device removed here stays removed when another device still lists it,
    /// and every newly connected device is told to drop it too.
    #[test]
    fn removed_device_does_not_come_back() {
        let pk = "11".repeat(32);
        let id = id_of(&hex::decode(&pk).unwrap());
        let mut cfg = Config::default();
        cfg.forgotten.insert(id.clone());
        let (sh, net, dir) = test_net(cfg, "forgotten");
        net.learn(vec![(pk, "removed".into(), Some("127.0.0.1".parse().unwrap()))]);
        assert!(sh.cfg.lock().unwrap().trusted.is_empty());
        assert!(net.heard.lock().unwrap().is_empty());
        assert!(matches!(net.forgets_for("peer").as_slice(), [Msg::Forget(f)] if *f == id));
        assert!(net.forgets_for(&id).is_empty()); // never "forget yourself" to the device itself
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overlay_peer_list() {
        let j = br#"{"Self":{"TailscaleIPs":["100.0.0.1"]},"Peer":{
            "a":{"Online":true,"TailscaleIPs":["100.0.0.2","fd7a::2"]},
            "b":{"Online":false,"TailscaleIPs":["100.0.0.3"]},
            "c":{"Online":true,"TailscaleIPs":["fd7a::4"]}}}"#;
        assert_eq!(parse_overlay_peers(j), vec!["100.0.0.2".parse::<IpAddr>().unwrap()]);
        assert!(parse_overlay_peers(b"not json").is_empty());
    }

    #[test]
    fn pairing_pauses_after_wrong_codes() {
        let t = Instant::now();
        assert!(!pair_locked((2, Some(t)), t));
        assert!(pair_locked((3, Some(t)), t + Duration::from_secs(60)));
        assert!(!pair_locked((3, Some(t)), t + PAIR_LOCK));
    }

    #[test]
    fn noise_roundtrip_and_wrong_code() {
        // matching code: big message survives chunking
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let (ka, kb) = (keypair(), keypair());
        let (pka, pkb) = (ka.public.clone(), kb.public.clone());
        let srv = thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let (ts, rpk) = handshake(&mut s, false, &kb.private, Some(&psk_of("123456"))).unwrap();
            assert_eq!(rpk, pka);
            let ts = Mutex::new(ts);
            let m = recv_msg(&mut s, &ts).unwrap();
            send_msg(&mut s, &ts, &m).unwrap();
            // wrong code on the next connection must fail on the responder
            let (mut s2, _) = l.accept().unwrap();
            handshake(&mut s2, false, &kb.private, Some(&psk_of("123456"))).is_err()
        });
        let mut a = TcpStream::connect(addr).unwrap();
        let (ts, rpk) = handshake(&mut a, true, &ka.private, Some(&psk_of("123456"))).unwrap();
        assert_eq!(rpk, pkb);
        let ts = Mutex::new(ts);
        let big = Msg::ClipImage(vec![7u8; 300_000]);
        send_msg(&mut a, &ts, &big).unwrap();
        match recv_msg(&mut a, &ts).unwrap() {
            Msg::ClipImage(v) => assert!(v.len() == 300_000 && v.iter().all(|&b| b == 7)),
            m => panic!("{m:?}"),
        }
        let mut a2 = TcpStream::connect(addr).unwrap();
        let _ = handshake(&mut a2, true, &ka.private, Some(&psk_of("654321")));
        assert!(srv.join().unwrap(), "wrong code accepted");
    }
}
