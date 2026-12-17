//! New release notice: checks GitHub for a newer version at start and every 6 hours (a minute after a failure), then shows
//! a small window (its own process, like the macOS clipboard window) and a tray menu entry.
use crate::config::Shared;
use eframe::egui;
use std::sync::Arc;
use std::time::Duration;

pub const REPO: &str = "https://github.com/HapppppyMoon/HyphaShare";
pub const RELEASES: &str = "https://github.com/HapppppyMoon/HyphaShare/releases/latest";
const API: &str = "https://api.github.com/repos/HapppppyMoon/HyphaShare/releases/latest";

/// "v1.2.0" -> (1, 2, 0)
fn parse(v: &str) -> Option<(u32, u32, u32)> {
    let mut it = v.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u32>().ok());
    Some((it.next()??, it.next()??, it.next()??))
}

/// The newest released version if it is newer than this one.
fn newer(tag: &str) -> Option<String> {
    (parse(tag)? > parse(env!("CARGO_PKG_VERSION"))?).then(|| tag.trim().trim_start_matches('v').to_string())
}

fn latest() -> Result<String, String> {
    // the operating system's own TLS (Windows/macOS built in, OpenSSL on Linux)
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).build();
    let agent = ureq::Agent::config_builder().tls_config(tls).timeout_global(Some(Duration::from_secs(20))).build().new_agent();
    let mut r = agent.get(API).header("User-Agent", concat!("HyphaShare/", env!("CARGO_PKG_VERSION"))).call().map_err(|e| e.to_string())?;
    let v: serde_json::Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    v["tag_name"].as_str().map(String::from).ok_or_else(|| "no tag".into())
}

pub fn start(sh: Arc<Shared>) {
    std::thread::spawn(move || {
        let mut fails = 0u32;
        loop {
            let mut wait = Duration::from_secs(6 * 3600);
            match latest() {
                Ok(tag) => {
                    fails = 0;
                    if let Some(v) = newer(&tag) {
                        let first = sh.new_version.lock().unwrap().replace(v.clone()).as_deref() != Some(v.as_str());
                        let dismissed = sh.cfg.lock().unwrap().update_dismissed.as_deref() == Some(v.as_str());
                        if first && !dismissed {
                            crate::log!("new version {v} released");
                            notify(&sh, &v);
                        }
                    }
                }
                Err(e) => {
                    // right after boot the network is often not up yet: try again in a minute, then
                    // back off (a network that blocks GitHub would otherwise be asked every minute)
                    wait = wait.min(Duration::from_secs(60 << fails.min(8)));
                    fails += 1;
                    crate::log!("update check: {e}; again in {} min", wait.as_secs() / 60);
                }
            }
            std::thread::sleep(wait);
        }
    });
}

/// Show the notice window in its own process; the answer comes back on its output.
fn notify(sh: &Shared, v: &str) {
    let out = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).args(["--notice", v]).stdin(std::process::Stdio::null()).output());
    match out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()) {
        Ok(a) if a == "get" => crate::web::open_url(RELEASES),
        Ok(a) if a == "later" => {
            let mut c = sh.cfg.lock().unwrap();
            c.update_dismissed = Some(v.to_string());
            c.save();
        }
        Ok(_) => {}
        Err(e) => crate::log!("update notice: {e}"),
    }
}

/// `hyphashare --notice <version>`: the window itself. Prints "get", "later" or nothing (closed).
pub fn notice_window(sh: &Arc<Shared>, v: &str, ko: bool) {
    let vp = egui::ViewportBuilder::default()
        .with_inner_size([380.0, 128.0])
        .with_resizable(false)
        .with_always_on_top()
        .with_title("HyphaShare");
    // centered on the screen: a corner position needs the monitor's place on the desktop, which
    // the window cannot learn, and a guess can land in a gap between monitors
    let opts = eframe::NativeOptions { viewport: vp, centered: true, ..Default::default() };
    let answer = Arc::new(std::sync::Mutex::new(""));
    let out = answer.clone();
    let (sh2, v) = (sh.clone(), v.to_string());
    let _ = eframe::run_native(
        "HyphaShare",
        opts,
        Box::new(move |cc| {
            cc.egui_ctx.set_fonts(crate::popup::fonts());
            let dark = crate::popup::is_dark(&sh2, &cc.egui_ctx);
            cc.egui_ctx.set_theme(if dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
            Ok(Box::new(Notice { v, ko, out }))
        }),
    );
    println!("{}", *answer.lock().unwrap());
}

struct Notice {
    v: String,
    ko: bool,
    out: Arc<std::sync::Mutex<&'static str>>,
}

impl eframe::App for Notice {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let (title, body, get, later) = if self.ko {
            (format!("새 버전 {}이 나왔습니다", self.v), "릴리스 페이지에서 받아 설치하세요.", "받기", "나중에")
        } else {
            (format!("HyphaShare {} is out", self.v), "Get it from the releases page.", "Get it", "Later")
        };
        // paint the theme's background: eframe's default is near-black, which hid the dark title text of the light theme
        egui::Frame::new().fill(ui.visuals().panel_fill).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.label(egui::RichText::new(title).strong().size(16.0));
            ui.label(body);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(get).clicked() {
                    *self.out.lock().unwrap() = "get";
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if ui.button(later).clicked() {
                    *self.out.lock().unwrap() = "later";
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore] // needs the internet: cargo test -- --ignored
    fn reads_latest_release() {
        let tag = latest().unwrap();
        assert!(parse(&tag).is_some(), "{tag}");
    }

    #[test]
    fn only_newer_versions() {
        assert_eq!(parse("v1.10.2"), Some((1, 10, 2)));
        assert!(parse("v1.2").is_none() && parse("nightly").is_none());
        assert_eq!(newer("v99.0.0").as_deref(), Some("99.0.0"));
        assert!(newer(concat!("v", env!("CARGO_PKG_VERSION"))).is_none());
        assert!(newer("v0.9.9").is_none());
    }
}
