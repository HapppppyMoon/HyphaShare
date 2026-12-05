//! Keys travel as USB HID usages (physical position), so every OS types what is printed on the key.
//! Exception: IME keys (Hangul/Hanja) travel as what the *sender's* OS thinks they are,
//! because users remap them (e.g. Right Alt -> Hangul on Ubuntu).

pub const HANGUL: u16 = 0x90;
pub const HANJA: u16 = 0x91;

/// (hid usage, linux evdev code, windows set-1 scancode with 0xE000 = extended)
const TABLE: &[(u16, u16, u16)] = &[
    // letters a..z
    (0x04, 30, 0x1E), (0x05, 48, 0x30), (0x06, 46, 0x2E), (0x07, 32, 0x20), (0x08, 18, 0x12),
    (0x09, 33, 0x21), (0x0A, 34, 0x22), (0x0B, 35, 0x23), (0x0C, 23, 0x17), (0x0D, 36, 0x24),
    (0x0E, 37, 0x25), (0x0F, 38, 0x26), (0x10, 50, 0x32), (0x11, 49, 0x31), (0x12, 24, 0x18),
    (0x13, 25, 0x19), (0x14, 16, 0x10), (0x15, 19, 0x13), (0x16, 31, 0x1F), (0x17, 20, 0x14),
    (0x18, 22, 0x16), (0x19, 47, 0x2F), (0x1A, 17, 0x11), (0x1B, 45, 0x2D), (0x1C, 21, 0x15),
    (0x1D, 44, 0x2C),
    // 1..0
    (0x1E, 2, 0x02), (0x1F, 3, 0x03), (0x20, 4, 0x04), (0x21, 5, 0x05), (0x22, 6, 0x06),
    (0x23, 7, 0x07), (0x24, 8, 0x08), (0x25, 9, 0x09), (0x26, 10, 0x0A), (0x27, 11, 0x0B),
    (0x28, 28, 0x1C), // Enter
    (0x29, 1, 0x01),  // Esc
    (0x2A, 14, 0x0E), // Backspace
    (0x2B, 15, 0x0F), // Tab
    (0x2C, 57, 0x39), // Space
    (0x2D, 12, 0x0C), (0x2E, 13, 0x0D), (0x2F, 26, 0x1A), (0x30, 27, 0x1B), (0x31, 43, 0x2B),
    (0x33, 39, 0x27), (0x34, 40, 0x28), (0x35, 41, 0x29), (0x36, 51, 0x33), (0x37, 52, 0x34),
    (0x38, 53, 0x35),
    (0x39, 58, 0x3A), // CapsLock
    // F1..F12
    (0x3A, 59, 0x3B), (0x3B, 60, 0x3C), (0x3C, 61, 0x3D), (0x3D, 62, 0x3E), (0x3E, 63, 0x3F),
    (0x3F, 64, 0x40), (0x40, 65, 0x41), (0x41, 66, 0x42), (0x42, 67, 0x43), (0x43, 68, 0x44),
    (0x44, 87, 0x57), (0x45, 88, 0x58),
    (0x46, 99, 0xE037),  // PrintScreen
    (0x47, 70, 0x46),    // ScrollLock
    (0x48, 119, 0xE11D), // Pause (injected as VK on Windows)
    (0x49, 110, 0xE052), (0x4A, 102, 0xE047), (0x4B, 104, 0xE049), // Insert Home PgUp
    (0x4C, 111, 0xE053), (0x4D, 107, 0xE04F), (0x4E, 109, 0xE051), // Delete End PgDn
    (0x4F, 106, 0xE04D), (0x50, 105, 0xE04B), (0x51, 108, 0xE050), (0x52, 103, 0xE048), // arrows R L D U
    (0x53, 69, 0xE045), // NumLock (Windows reports it extended)
    (0x54, 98, 0xE035), (0x55, 55, 0x37), (0x56, 74, 0x4A), (0x57, 78, 0x4E), (0x58, 96, 0xE01C),
    (0x59, 79, 0x4F), (0x5A, 80, 0x50), (0x5B, 81, 0x51), (0x5C, 75, 0x4B), (0x5D, 76, 0x4C),
    (0x5E, 77, 0x4D), (0x5F, 71, 0x47), (0x60, 72, 0x48), (0x61, 73, 0x49), (0x62, 82, 0x52),
    (0x63, 83, 0x53),
    (0x64, 86, 0x56),    // ISO \|
    (0x65, 127, 0xE05D), // Menu
    (0x7F, 113, 0xE020), (0x80, 115, 0xE030), (0x81, 114, 0xE02E), // Mute VolUp VolDown
    (0x87, 89, 0x73),    // Ro
    (0x89, 124, 0x7D),   // Yen
    (HANGUL, 122, 0x72),
    (HANJA, 123, 0x71),
    (0xE0, 29, 0x1D), (0xE1, 42, 0x2A), (0xE2, 56, 0x38), (0xE3, 125, 0xE05B),
    (0xE4, 97, 0xE01D), (0xE5, 54, 0x36), (0xE6, 100, 0xE038), (0xE7, 126, 0xE05C),
    // media keys: not on the HID keyboard page, private numbers
    (0xE8, 164, 0xE022), (0xEA, 165, 0xE010), (0xEB, 163, 0xE019), // Play/Pause Prev Next
];

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn hid_from_evdev(code: u16) -> Option<u16> {
    TABLE.iter().find(|e| e.1 == code).map(|e| e.0)
}
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn evdev_from_hid(hid: u16) -> Option<u16> {
    TABLE.iter().find(|e| e.0 == hid).map(|e| e.1)
}
#[cfg_attr(not(windows), allow(dead_code))]
pub fn hid_from_win(scan: u16) -> Option<u16> {
    TABLE.iter().find(|e| e.2 == scan).map(|e| e.0)
}
#[cfg_attr(not(windows), allow(dead_code))]
pub fn win_from_hid(hid: u16) -> Option<u16> {
    TABLE.iter().find(|e| e.0 == hid).map(|e| e.2)
}

/// One user key mapping: pressing `from` sends `to` (one key or a combination, held in order).
/// `tap` = only a short press is mapped; a long press sends `from` itself (Caps Lock on a Mac).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq)]
pub struct Rule {
    pub from: u16,
    pub to: Vec<u16>,
    #[serde(default)]
    pub tap: bool,
}

const LCTRL: u16 = 0xE0;
const LGUI: u16 = 0xE3;
const RCTRL: u16 = 0xE4;
const RGUI: u16 = 0xE7;
const CAPS: u16 = 0x39;
/// a press shorter than this counts as a tap (macOS switches input language the same way)
pub const TAP_MS: u128 = 500;

/// Mappings used until the user changes them. Shortcuts follow the keyboard in the user's hands:
/// Command+C on a Mac keyboard copies on Windows, Ctrl+C on a PC keyboard copies on a Mac.
pub fn defaults(mine: &str, peer: Option<&str>) -> Vec<Rule> {
    let Some(peer) = peer else { return vec![] }; // an older version that does not say its OS
    if (mine == "macos") == (peer == "macos") {
        return vec![];
    }
    let r = |from, to| Rule { from, to: vec![to], tap: false };
    let mut v = vec![r(LCTRL, LGUI), r(LGUI, LCTRL), r(RCTRL, RGUI), r(RGUI, RCTRL)];
    if mine == "macos" {
        v.push(Rule { from: CAPS, to: vec![HANGUL], tap: true }); // Mac users switch language with Caps Lock
    }
    v
}

/// Turns key presses on this keyboard into the presses sent to the peer.
#[derive(Default)]
pub struct Mapper {
    /// a tap-only key that is down: (key, when, another key pressed since)
    pending: Option<(u16, std::time::Instant, bool)>,
    /// keys whose press was mapped, and what was sent for them
    active: std::collections::HashMap<u16, Vec<u16>>,
}

impl Mapper {
    pub fn key(&mut self, rules: &[Rule], hid: u16, down: bool, now: std::time::Instant) -> Vec<(u16, bool)> {
        let mut out = Vec::new();
        if down {
            if let Some((p, _, used)) = &mut self.pending {
                if *p == hid {
                    return out; // key repeat while deciding
                }
                if !*used {
                    *used = true; // used together with another key: it is a held key, not a tap
                    out.push((*p, true));
                }
            }
            match rules.iter().find(|r| r.from == hid) {
                Some(r) if r.tap => self.pending = Some((hid, now, false)),
                Some(r) => {
                    out.extend(r.to.iter().map(|k| (*k, true)));
                    self.active.insert(hid, r.to.clone());
                }
                None => out.push((hid, true)),
            }
        } else if self.pending.is_some_and(|p| p.0 == hid) {
            let (_, at, used) = self.pending.take().unwrap();
            let to = rules.iter().find(|r| r.from == hid).map(|r| r.to.clone()).unwrap_or_default();
            if used {
                out.push((hid, false));
            } else if now.duration_since(at).as_millis() < TAP_MS && !to.is_empty() {
                out.extend(to.iter().map(|k| (*k, true)));
                out.extend(to.iter().rev().map(|k| (*k, false)));
            } else {
                out.extend([(hid, true), (hid, false)]);
            }
        } else if let Some(to) = self.active.remove(&hid) {
            out.extend(to.iter().rev().map(|k| (*k, false)));
        } else {
            out.push((hid, false));
        }
        out
    }

    /// The keyboard moved to another device: forget half-finished presses.
    pub fn reset(&mut self) {
        *self = Mapper::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn mac_defaults_and_taps() {
        assert!(defaults("windows", Some("linux")).is_empty() && defaults("macos", None).is_empty());
        let rules = defaults("macos", Some("windows"));
        let (mut m, t) = (Mapper::default(), Instant::now());
        // Command+C -> Ctrl+C
        assert_eq!(m.key(&rules, LGUI, true, t), vec![(LCTRL, true)]);
        assert_eq!(m.key(&rules, 0x06, true, t), vec![(0x06, true)]);
        assert_eq!(m.key(&rules, 0x06, false, t), vec![(0x06, false)]);
        assert_eq!(m.key(&rules, LGUI, false, t), vec![(LCTRL, false)]);
        // Caps Lock: short press = Hangul, long press = Caps Lock, with another key = Caps Lock held
        assert!(m.key(&rules, CAPS, true, t).is_empty());
        assert!(m.key(&rules, CAPS, true, t).is_empty()); // repeat
        assert_eq!(m.key(&rules, CAPS, false, t + Duration::from_millis(100)), vec![(HANGUL, true), (HANGUL, false)]);
        m.key(&rules, CAPS, true, t);
        assert_eq!(m.key(&rules, CAPS, false, t + Duration::from_millis(900)), vec![(CAPS, true), (CAPS, false)]);
        m.key(&rules, CAPS, true, t);
        assert_eq!(m.key(&rules, 0x04, true, t), vec![(CAPS, true), (0x04, true)]);
        assert_eq!(m.key(&rules, CAPS, false, t), vec![(CAPS, false)]);
        // combination target
        let combo = vec![Rule { from: 0x3A, to: vec![LCTRL, 0x2C], tap: false }];
        assert_eq!(m.key(&combo, 0x3A, true, t), vec![(LCTRL, true), (0x2C, true)]);
        assert_eq!(m.key(&combo, 0x3A, false, t), vec![(0x2C, false), (LCTRL, false)]);
    }
    #[test]
    fn table_is_bijective() {
        for (i, a) in TABLE.iter().enumerate() {
            for b in &TABLE[i + 1..] {
                assert!(a.0 != b.0 && a.1 != b.1 && a.2 != b.2, "{a:x?} vs {b:x?}");
            }
        }
        assert_eq!(win_from_hid(hid_from_evdev(99).unwrap()), Some(0xE037)); // PrtSc
    }
}
