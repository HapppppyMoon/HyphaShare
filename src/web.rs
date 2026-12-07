//! Settings page served on localhost. API calls need a per-run token in a custom header,
//! so other web pages in the browser cannot drive pairing or layout (no CORS preflight answer).
use crate::config::{Shared, UI_PORT};
use crate::layout::Layout;
use crate::net::Net;
use crate::proto::Ev;
use crossbeam_channel::Sender;
use serde_json::{json, Value};
use std::sync::Arc;
use tiny_http::{Header, Method, Request, Response, Server};

const PAGE: &str = include_str!("../assets/ui.html");
const ICON: &[u8] = include_bytes!("../assets/icon.png");

pub fn open_ui(sh: &Shared) {
    open_url(&format!("http://127.0.0.1:{UI_PORT}/#t={}", sh.token));
}

/// Open a page in the user's browser.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    if crate::platform::service::agent() {
        if let Err(e) = crate::platform::service::run_as_user(&format!("rundll32 url.dll,FileProtocolHandler {url}")) {
            crate::log!("open browser as the signed-in user: os error {e}");
        }
        return;
    }
    #[cfg(windows)]
    let r = std::process::Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn();
    #[cfg(target_os = "macos")]
    let r = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let r = std::process::Command::new("xdg-open").arg(url).spawn();
    if let Err(e) = r {
        crate::log!("open browser: {e} ({url})");
    }
}

fn token_file() -> std::path::PathBuf {
    crate::config::dir(dirs::config_dir).join("ui-token")
}

/// `hyphashare --history`: ask the running instance to do something (GNOME shortcut entry point).
pub fn ask_running(path: &str) -> bool {
    use std::io::Write;
    let Ok(token) = std::fs::read_to_string(token_file()) else { return false };
    let Ok(mut s) = std::net::TcpStream::connect(("127.0.0.1", UI_PORT)) else { return false };
    let req = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Token: {}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}", token.trim());
    s.write_all(req.as_bytes()).is_ok() && s.read_to_end(&mut Vec::new()).is_ok()
}

pub fn start(sh: Arc<Shared>, net: Arc<Net>, tx: Sender<Ev>) -> Result<(), String> {
    let server = Server::http(("127.0.0.1", UI_PORT)).map_err(|e| e.to_string())?;
    let tf = token_file();
    let _ = std::fs::create_dir_all(tf.parent().unwrap());
    let _ = std::fs::write(&tf, &sh.token);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tf, std::fs::Permissions::from_mode(0o600));
    }
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            handle(req, &sh, &net, &tx);
        }
    });
    Ok(())
}

fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap()
}

fn handle(mut req: Request, sh: &Arc<Shared>, net: &Arc<Net>, tx: &Sender<Ev>) {
    let url = req.url().to_string();
    // <img> cannot send headers, so history thumbnails carry the token in the query
    if let Some(q) = url.strip_prefix("/hist_img?") {
        let arg = |k: &str| q.split('&').find_map(|kv| kv.strip_prefix(k)).unwrap_or("");
        let png = (arg("t=") == sh.token).then(|| arg("id=").parse().ok()).flatten().and_then(|id| sh.history.lock().unwrap().png(id));
        let r = match png {
            Some(b) => Response::from_data(b).with_header(header("Content-Type", "image/png")),
            None => Response::from_data(Vec::new()).with_status_code(404),
        };
        let _ = req.respond(r);
        return;
    }
    if !url.starts_with("/api/") {
        let r = match url.as_str() {
            "/" => Response::from_string(PAGE).with_header(header("Content-Type", "text/html; charset=utf-8")),
            "/icon.png" => Response::from_data(ICON).with_header(header("Content-Type", "image/png")),
            _ => Response::from_string("not found").with_status_code(404),
        };
        let _ = req.respond(r);
        return;
    }
    let authed = req.headers().iter().any(|h| h.field.equiv("X-Token") && h.value.as_str() == sh.token);
    if !authed {
        let _ = req.respond(Response::from_string("forbidden").with_status_code(403));
        return;
    }
    let mut body = String::new();
    if *req.method() == Method::Post {
        let _ = req.as_reader().take(1 << 20).read_to_string(&mut body);
    }
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let out = match url.as_str() {
        "/api/state" => state(sh),
        "/api/layout" => match serde_json::from_value::<Layout>(v) {
            Ok(l) => {
                let _ = tx.send(Ev::SetLayout(l));
                json!({"ok": true})
            }
            Err(e) => json!({"error": e.to_string()}),
        },
        "/api/pair" => {
            let id = v["id"].as_str().unwrap_or_default().to_string();
            let ips = sh.nearby.lock().unwrap().get(&id).map(|n| n.addrs()).or_else(|| v["ip"].as_str().and_then(|s| s.parse().ok()).map(|ip| vec![ip]));
            match ips {
                Some(ips) => {
                    net.pair_start(id, ips);
                    json!({"ok": true})
                }
                None => json!({"error": "device_not_found"}),
            }
        }
        "/api/pair_code" => {
            if let Some((_, s)) = sh.pair_wait.lock().unwrap().as_ref() {
                let _ = s.send(v["code"].as_str().unwrap_or_default().to_string());
            }
            json!({"ok": true})
        }
        "/api/keymap" => {
            // {id, rules} sets the mappings used when this keyboard drives `id`; {id} alone = back to the defaults
            let id = v["id"].as_str().unwrap_or_default().to_string();
            let mut c = sh.cfg.lock().unwrap();
            if !c.trusted.contains_key(&id) {
                json!({"error": "device_not_found"})
            } else {
                match serde_json::from_value::<Vec<crate::keymap::Rule>>(v["rules"].clone()) {
                    Ok(r) if r.len() <= 64 && r.iter().all(|r| r.to.len() <= 4) => {
                        c.keymaps.insert(id, r);
                        c.save();
                        json!({"ok": true})
                    }
                    _ if v["rules"].is_null() => {
                        c.keymaps.remove(&id);
                        c.save();
                        json!({"ok": true})
                    }
                    _ => json!({"error": "bad_rules"}),
                }
            }
        }
        "/api/escape_keys" => {
            // {keys: [...]} sets the escape combination; {} = back to the default
            let keys = match v["keys"].as_array() {
                Some(a) => a.iter().filter_map(|k| k.as_u64().map(|k| k as u16)).collect::<Vec<u16>>(),
                None => crate::escape::DEFAULT_KEYS.to_vec(),
            };
            if keys.is_empty() || keys.len() > 4 {
                json!({"error": "bad_rules"})
            } else {
                crate::escape::set_keys(&keys);
                let mut c = sh.cfg.lock().unwrap();
                c.escape_keys = keys;
                c.save();
                json!({"ok": true})
            }
        }
        "/api/forget" => {
            net.forget_all(v["id"].as_str().unwrap_or_default());
            json!({"ok": true})
        }
        "/api/show_history" => {
            let _ = tx.send(Ev::ShowHistory);
            json!({"ok": true})
        }
        "/api/hist_copy" => {
            if let (Some(id), Some(c)) = (v["id"].as_u64(), sh.clip.get()) {
                let _ = c.send(crate::clip::Cmd::Pick { id, paste: false });
            }
            json!({"ok": true})
        }
        "/api/hist_clear" => {
            sh.history.lock().unwrap().clear();
            json!({"ok": true})
        }
        "/api/theme" => {
            let mut c = sh.cfg.lock().unwrap();
            c.theme = v["theme"].as_str().filter(|t| ["dark", "light"].contains(t)).map(String::from);
            c.save();
            json!({"ok": true})
        }
        "/api/hist_cfg" => match serde_json::from_value::<crate::history::HistCfg>(v) {
            Ok(h) => {
                sh.history.lock().unwrap().trim(h.max_items);
                let mut c = sh.cfg.lock().unwrap();
                c.history = h;
                c.save();
                json!({"ok": true})
            }
            Err(e) => json!({"error": e.to_string()}),
        },
        _ => json!({"error": "unknown"}),
    };
    let _ = req.respond(Response::from_string(out.to_string()).with_header(header("Content-Type", "application/json")));
}

pub(crate) fn state(sh: &Shared) -> Value {
    let c = sh.cfg.lock().unwrap();
    let online = sh.online.lock().unwrap();
    let mut devices = vec![json!({"id": sh.me, "name": sh.name, "me": true, "online": true, "os": std::env::consts::OS, "mons": *sh.my_mons.lock().unwrap()})];
    for (id, p) in &c.trusted {
        let o = online.get(id);
        let os = o.and_then(|o| o.os.clone());
        let user = c.keymaps.get(id);
        let keymap = user.cloned().unwrap_or_else(|| crate::keymap::defaults(std::env::consts::OS, os.as_deref()));
        devices.push(json!({"id": id, "name": p.name, "me": false, "online": o.is_some(), "ip": o.map(|o| o.ip.to_string()), "os": os, "keymap": keymap, "keymap_default": user.is_none(), "mons": o.map(|o| o.mons.clone()).unwrap_or_default()}));
    }
    let nearby: Vec<Value> = sh
        .nearby
        .lock()
        .unwrap()
        .iter()
        .filter(|(id, _)| !c.trusted.contains_key(*id))
        .map(|(id, n)| json!({"id": id, "name": n.name, "ip": n.ip.to_string()}))
        .collect();
    json!({
        "me": sh.me,
        "devices": devices,
        "nearby": nearby,
        "layout": c.layout,
        "theme": c.theme,
        "pair_code": *sh.pair_code.lock().unwrap(),
        "pair_waiting": sh.pair_wait.lock().unwrap().is_some(),
        "pair_msg": sh.pair_msg.lock().unwrap().clone(),
        "hist_cfg": c.history,
        "escape_keys": c.escape_keys,
        "hist_total": sh.history.lock().unwrap().items.len(),
        "history": sh.history.lock().unwrap().items.iter().take(5).cloned().collect::<Vec<_>>(),
    })
}

use std::io::Read as _;
