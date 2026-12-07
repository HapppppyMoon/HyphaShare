//! Emergency escape. A key combination the user picks gives this device its own cursor and keyboard
//! back and drops every connection (they come back on their own); if the core loop is stuck it
//! restarts HyphaShare. A watchdog does the same by itself when the core stops for 3 seconds.
//! Runs from the input hooks and its own threads, never through the core loop, so it works
//! even when the core is what hangs.
use crate::platform::Platform;
use crate::proto::Ev;
use crossbeam_channel::Sender;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Ctrl+Alt+Shift+Esc (Control+Option+Shift+Esc on a Mac)
pub const DEFAULT_KEYS: [u16; 4] = [0xE0, 0xE2, 0xE1, 0x29];

static KEYS: Mutex<Vec<u16>> = Mutex::new(Vec::new());
static HELD: Mutex<Option<HashSet<u16>>> = Mutex::new(None);
static FIRED: AtomicBool = AtomicBool::new(false);
static CTX: OnceLock<(Arc<dyn Platform>, Sender<Ev>)> = OnceLock::new();

/// When the core loop started handling its current event (ms since the epoch; 0 = idle), and what it was.
pub static BUSY_SINCE: AtomicU64 = AtomicU64::new(0);
pub static BUSY_WITH: Mutex<&'static str> = Mutex::new("");
/// set by the core when it handled an escape
static CORE_ACK: AtomicBool = AtomicBool::new(false);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

/// Right-hand modifiers count as the left ones.
fn norm(h: u16) -> u16 {
    if (0xE4..=0xE7).contains(&h) { h - 4 } else { h }
}

pub fn set_keys(keys: &[u16]) {
    *KEYS.lock().unwrap() = keys.iter().map(|k| norm(*k)).collect();
}

pub fn start(plat: Arc<dyn Platform>, tx: Sender<Ev>) {
    let _ = CTX.set((plat, tx));
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(1));
        let since = BUSY_SINCE.load(SeqCst);
        if since != 0 && now_ms().saturating_sub(since) > 3000 {
            crate::log!("core stuck for 3 s while handling {}; escaping", *BUSY_WITH.lock().unwrap());
            rescue(true);
            return;
        }
    });
}

/// A physical key on this device's keyboard. True = it completed the escape combination
/// (the hook should swallow it).
pub fn key(hid: u16, down: bool) -> bool {
    let h = norm(hid);
    let keys = KEYS.lock().unwrap().clone();
    let mut held = HELD.lock().unwrap();
    let held = held.get_or_insert_with(HashSet::new);
    if down { held.insert(h) } else { held.remove(&h) };
    if held.is_empty() {
        FIRED.store(false, SeqCst);
    }
    if down && keys.contains(&h) {
        // diagnostics: only the escape keys are counted, never which other keys are typed
        crate::log!("escape: {} of {} keys held", keys.iter().filter(|k| held.contains(k)).count(), keys.len());
    }
    if !down || keys.is_empty() || !keys.iter().all(|k| held.contains(k)) || FIRED.swap(true, SeqCst) {
        return false;
    }
    crate::log!("escape keys pressed");
    std::thread::spawn(|| rescue(false));
    true
}

/// Take the cursor back here and drop all connections; restart if the core does not respond.
fn rescue(stuck: bool) {
    let Some((plat, tx)) = CTX.get() else { return };
    let home = plat.monitors().first().map(|m| m.center()).unwrap_or((0, 0));
    plat.ungrab(home);
    if !stuck {
        CORE_ACK.store(false, SeqCst);
        let _ = tx.send(Ev::Escape);
        std::thread::sleep(Duration::from_millis(1500));
        if CORE_ACK.load(SeqCst) {
            return;
        }
        crate::log!("core did not answer the escape (stuck while handling {})", *BUSY_WITH.lock().unwrap());
    }
    crate::restart();
}

/// The core handled Ev::Escape.
pub fn acked() {
    CORE_ACK.store(true, SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combination_fires_once_and_right_keys_count() {
        set_keys(&DEFAULT_KEYS);
        // no CTX here: firing only logs and the spawned rescue returns at once
        assert!(!key(0xE4, true)); // right Ctrl
        assert!(!key(0xE2, true));
        assert!(!key(0xE5, true)); // right Shift
        assert!(key(0x29, true)); // Esc completes it
        assert!(!key(0x29, true)); // key repeat: not again
        for k in [0x29, 0xE5, 0xE2, 0xE4] {
            assert!(!key(k, false));
        }
        assert!(!key(0x29, true)); // Esc alone does nothing
        assert!(!key(0x29, false));
    }
}
