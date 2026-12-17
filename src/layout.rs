//! Monitor geometry: dead-edge detection in a device's own pixel space,
//! and routing across devices through the user-arranged canvas.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Mon {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Mon {
    pub fn contains(&self, p: (i32, i32)) -> bool {
        p.0 >= self.x && p.0 < self.x + self.w && p.1 >= self.y && p.1 < self.y + self.h
    }
    pub fn clamp(&self, p: (i32, i32)) -> (i32, i32) {
        (p.0.clamp(self.x, self.x + self.w - 1), p.1.clamp(self.y, self.y + self.h - 1))
    }
    pub fn center(&self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

/// Canvas placement shared by all devices. Key = "device_id/monitor_name", value = [x, y, w, h].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Layout {
    pub version: u64,
    pub rects: HashMap<String, [f64; 4]>,
    pub disabled: Vec<String>,
}

/// How far apart (in canvas units) two box edges may be and still touch. The settings page snaps
/// edges together and draws the orange seam with this same value: where the seam shows, the cursor
/// crosses and the devices share; where it doesn't, they don't.
pub const TOUCH: f64 = 1.0;

pub fn key(dev: &str, mon: &str) -> String {
    format!("{dev}/{mon}")
}

fn in_any(mons: &[Mon], p: (i32, i32)) -> bool {
    mons.iter().any(|m| m.contains(p))
}

/// Monitor containing p, else the nearest one.
pub fn nearest(mons: &[Mon], p: (i32, i32)) -> Option<usize> {
    (0..mons.len()).min_by_key(|&i| {
        let c = mons[i].clamp(p);
        (c.0 - p.0).abs() as i64 + (c.1 - p.1).abs() as i64
    })
}

/// Cursor sits on a dead edge pixel (nothing of this device beyond it) and moved outward.
pub fn exit_side(mons: &[Mon], p: (i32, i32), d: (i32, i32)) -> Option<(usize, Side)> {
    let i = mons.iter().position(|m| m.contains(p))?;
    let m = &mons[i];
    let dead = |q| !in_any(mons, q);
    if d.0 > 0 && p.0 == m.x + m.w - 1 && dead((p.0 + 1, p.1)) {
        return Some((i, Side::Right));
    }
    if d.0 < 0 && p.0 == m.x && dead((p.0 - 1, p.1)) {
        return Some((i, Side::Left));
    }
    if d.1 > 0 && p.1 == m.y + m.h - 1 && dead((p.0, p.1 + 1)) {
        return Some((i, Side::Down));
    }
    if d.1 < 0 && p.1 == m.y && dead((p.0, p.1 - 1)) {
        return Some((i, Side::Up));
    }
    None
}

/// Move a cursor by d inside a device's monitors.
/// Ok(new) if it stays on the device, Err((monitor, side, clamped)) if it pushes through a dead edge.
pub fn step(mons: &[Mon], cur: (i32, i32), d: (i32, i32)) -> Result<(i32, i32), (usize, Side, (i32, i32))> {
    let new = (cur.0 + d.0, cur.1 + d.1);
    if in_any(mons, new) {
        return Ok(new);
    }
    let i = nearest(mons, cur).expect("device has no monitors");
    let m = &mons[i];
    let c = m.clamp(new);
    let (ex, ey) = (new.0 - c.0, new.1 - c.1);
    let side = if ex.abs() >= ey.abs() {
        if ex > 0 { Side::Right } else { Side::Left }
    } else if ey > 0 {
        Side::Down
    } else {
        Side::Up
    };
    // a diagonal push may slide into a neighbouring monitor of the same device
    let beyond = match side {
        Side::Right => (c.0 + 1, c.1),
        Side::Left => (c.0 - 1, c.1),
        Side::Down => (c.0, c.1 + 1),
        Side::Up => (c.0, c.1 - 1),
    };
    if in_any(mons, beyond) {
        return Ok(beyond);
    }
    Err((i, side, c))
}

/// Find where a cursor leaving `from` (on device `from_dev`) through `side` at pixel `p` lands.
/// Picks the nearest placed monitor in that direction; the entry point keeps the relative
/// position along the edge on the canvas and is clamped onto the target, so there are no dead zones.
pub fn route(
    devs: &[(&str, &[Mon])],
    layout: &Layout,
    from_dev: &str,
    from: &Mon,
    side: Side,
    p: (i32, i32),
) -> Option<(String, (i32, i32))> {
    let [cx, cy, cw, ch] = *layout.rects.get(&key(from_dev, &from.name))?;
    let tx = (p.0 - from.x) as f64 + 0.5;
    let ty = (p.1 - from.y) as f64 + 0.5;
    let pt = match side {
        Side::Left => (cx, cy + ty / from.h as f64 * ch),
        Side::Right => (cx + cw, cy + ty / from.h as f64 * ch),
        Side::Up => (cx + tx / from.w as f64 * cw, cy),
        Side::Down => (cx + tx / from.w as f64 * cw, cy + ch),
    };
    let dist = |v: f64, lo: f64, hi: f64| if v < lo { lo - v } else if v > hi { v - hi } else { 0.0 };
    let mut best: Option<(f64, &str, &Mon, (f64, f64), [f64; 4])> = None;
    for &(dev, mons) in devs {
        if layout.disabled.iter().any(|d| d == dev) {
            continue;
        }
        for m in mons {
            if dev == from_dev && m.name == from.name {
                continue;
            }
            let Some(&r @ [rx, ry, rw, rh]) = layout.rects.get(&key(dev, &m.name)) else { continue };
            let (ok, gap, off, entry) = match side {
                Side::Right => {
                    let tol = TOUCH;
                    (rx >= cx + cw - tol, (rx - (cx + cw)).max(0.0), dist(pt.1, ry, ry + rh), (rx, pt.1.clamp(ry, ry + rh)))
                }
                Side::Left => {
                    let tol = TOUCH;
                    (rx + rw <= cx + tol, (cx - (rx + rw)).max(0.0), dist(pt.1, ry, ry + rh), (rx + rw, pt.1.clamp(ry, ry + rh)))
                }
                Side::Down => {
                    let tol = TOUCH;
                    (ry >= cy + ch - tol, (ry - (cy + ch)).max(0.0), dist(pt.0, rx, rx + rw), (pt.0.clamp(rx, rx + rw), ry))
                }
                Side::Up => {
                    let tol = TOUCH;
                    (ry + rh <= cy + tol, (cy - (ry + rh)).max(0.0), dist(pt.0, rx, rx + rw), (pt.0.clamp(rx, rx + rw), ry + rh))
                }
            };
            // only where the boxes touch: the user decides with box size and position which part of
            // an edge leads on and which part is a wall, like real monitors on a desk
            if !ok || gap > TOUCH || off > 0.0 {
                continue;
            }
            let score = gap + off;
            if best.as_ref().is_none_or(|b| score < b.0) {
                best = Some((score, dev, m, entry, r));
            }
        }
    }
    let (_, dev, m, (qx, qy), [rx, ry, rw, rh]) = best?;
    let px = m.x + ((qx - rx) / rw * m.w as f64).floor() as i32;
    let py = m.y + ((qy - ry) / rh * m.h as f64).floor() as i32;
    Some((dev.to_string(), m.clamp((px, py))))
}

/// Devices whose boxes all stand apart from other devices' boxes: nothing is shared with them.
/// Boxes on the very same spot are one machine's operating systems (dual boot), so they don't count.
/// Only `known` devices (this one and the paired ones) count: an unpaired device's boxes stay in the
/// layout but are not drawn, and an invisible box must not keep a device shared.
pub fn apart(l: &Layout, known: &[String]) -> Vec<String> {
    let dev = |k: &str| k.split_once('/').map_or(k, |(d, _)| d).to_string();
    let same = |a: &[f64; 4], b: &[f64; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.5);
    let touch = |a: &[f64; 4], b: &[f64; 4]| {
        let ov = |a0: f64, a1: f64, b0: f64, b1: f64| a0.max(b0) < a1.min(b1);
        let (tx, ty) = (TOUCH, TOUCH);
        !same(a, b)
            && ((ov(a[1], a[1] + a[3], b[1], b[1] + b[3]) && ((b[0] - a[0] - a[2]).abs() <= tx || (a[0] - b[0] - b[2]).abs() <= tx))
                || (ov(a[0], a[0] + a[2], b[0], b[0] + b[2]) && ((b[1] - a[1] - a[3]).abs() <= ty || (a[1] - b[1] - b[3]).abs() <= ty)))
    };
    let rects: Vec<(String, &[f64; 4])> = l.rects.iter().map(|(k, r)| (dev(k), r)).filter(|(d, _)| known.contains(d)).collect();
    let mut out: Vec<String> = rects.iter().map(|(d, _)| d.clone()).collect();
    out.sort();
    out.dedup();
    out.retain(|d| !rects.iter().any(|(da, a)| da == d && rects.iter().any(|(db, b)| db != d && touch(a, b))));
    out
}

/// Add canvas rects for monitors that have none (pixel size / 10, right of everything).
/// Returns true if anything was added.
pub fn autoplace(l: &mut Layout, devs: &[(String, Vec<Mon>)]) -> bool {
    let mut added = false;
    for (dev, mons) in devs {
        let missing: Vec<&Mon> = mons.iter().filter(|m| !l.rects.contains_key(&key(dev, &m.name))).collect();
        if missing.is_empty() {
            continue;
        }
        let right = l.rects.values().map(|r| r[0] + r[2]).fold(f64::NEG_INFINITY, f64::max);
        let top = l.rects.values().map(|r| r[1]).fold(f64::INFINITY, f64::min);
        let (bx, by) = if right.is_finite() { (right, top) } else { (0.0, 0.0) }; // touching, so the cursor can cross
        let mx = missing.iter().map(|m| m.x).min().unwrap();
        let my = missing.iter().map(|m| m.y).min().unwrap();
        for m in missing {
            let r = [bx + (m.x - mx) as f64 / 10.0, by + (m.y - my) as f64 / 10.0, m.w as f64 / 10.0, m.h as f64 / 10.0];
            l.rects.insert(key(dev, &m.name), r);
        }
        added = true;
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(name: &str, x: i32, y: i32, w: i32, h: i32) -> Mon {
        Mon { name: name.into(), x, y, w, h }
    }

    /// The user's real setup: desktop with 3 monitors (top-left slot empty),
    /// laptop2 in that empty slot, laptop1 under monitor2/monitor1.
    fn setup() -> (Vec<Mon>, Vec<Mon>, Vec<Mon>, Layout) {
        let desk = vec![mon("DP-2", 0, 1080, 1920, 1080), mon("DP-0", 1920, 1080, 1920, 1080), mon("HDMI-0", 1920, 0, 1920, 1080)];
        let l2 = vec![mon("L2", 0, 0, 2560, 1600)];
        let l1 = vec![mon("L1", 0, 0, 1920, 1200)];
        let mut lay = Layout::default();
        lay.rects.insert(key("D", "DP-2"), [0.0, 108.0, 192.0, 108.0]);
        lay.rects.insert(key("D", "DP-0"), [192.0, 108.0, 192.0, 108.0]);
        lay.rects.insert(key("D", "HDMI-0"), [192.0, 0.0, 192.0, 108.0]);
        lay.rects.insert(key("L2", "L2"), [52.0, 23.0, 140.0, 85.0]); // smaller, touching DP-2 and HDMI-0
        lay.rects.insert(key("L1", "L1"), [120.0, 216.0, 130.0, 80.0]); // under DP-2's right part and DP-0's left part
        (desk, l2, l1, lay)
    }

    #[test]
    fn user_setup_routes() {
        let (desk, l2, l1, lay) = setup();
        let devs: Vec<(&str, &[Mon])> = vec![("D", &desk), ("L2", &l2), ("L1", &l1)];
        // monitor2 top -> laptop2
        let (i, s) = exit_side(&desk, (900, 1080), (0, -3)).unwrap();
        assert_eq!((desk[i].name.as_str(), s), ("DP-2", Side::Up));
        assert_eq!(route(&devs, &lay, "D", &desk[i], s, (900, 1080)).unwrap().0, "L2");
        // monitor3 left -> laptop2 (enters on its right edge)
        let (i, s) = exit_side(&desk, (1920, 500), (-2, 0)).unwrap();
        let (d, p) = route(&devs, &lay, "D", &desk[i], s, (1920, 500)).unwrap();
        assert_eq!((d.as_str(), p.0), ("L2", 2559));
        // between DP-2 and DP-0 is not a dead edge
        assert!(exit_side(&desk, (1919, 1500), (5, 0)).is_none());
        // laptop2 right -> monitor3, bottom -> monitor2
        assert_eq!(route(&devs, &lay, "L2", &l2[0], Side::Right, (2559, 800)).unwrap().0, "D");
        let (d, p) = route(&devs, &lay, "L2", &l2[0], Side::Down, (1000, 1599)).unwrap();
        assert!(d == "D" && desk[0].contains(p), "{p:?}");
        // monitor1 bottom: laptop1 is only under its left part; the right part is a wall
        assert_eq!(route(&devs, &lay, "D", &desk[1], Side::Down, (2000, 2159)).unwrap().0, "L1");
        assert!(route(&devs, &lay, "D", &desk[1], Side::Down, (3800, 2159)).is_none());
        // monitor3 left above laptop2's top edge: not touching there, a wall (no jump to a far monitor)
        assert!(route(&devs, &lay, "D", &desk[2], Side::Left, (1920, 100)).is_none());
        // monitor3 right: nothing there -> wall
        assert!(route(&devs, &lay, "D", &desk[2], Side::Right, (3839, 500)).is_none());
        // disabled device is a wall: laptop1 is the only thing below monitor2
        assert_eq!(route(&devs, &lay, "D", &desk[0], Side::Down, (1500, 2159)).unwrap().0, "L1");
        let mut off = lay.clone();
        off.disabled.push("L1".into());
        assert!(route(&devs, &off, "D", &desk[0], Side::Down, (1500, 2159)).is_none());
        // with laptop2 off, up from monitor2 is a wall: monitor3 is not above it
        off.disabled.push("L2".into());
        assert!(route(&devs, &off, "D", &desk[0], Side::Up, (900, 1080)).is_none());
    }

    #[test]
    fn autoplace_fills_gaps_once() {
        let (desk, l2, ..) = setup();
        let mut lay = Layout::default();
        lay.rects.insert(key("L2", "L2"), [0.0, 0.0, 256.0, 160.0]);
        let devs = vec![("D".to_string(), desk.clone()), ("L2".to_string(), l2)];
        assert!(autoplace(&mut lay, &devs));
        // desktop keeps its own arrangement, placed right of the laptop
        assert_eq!(lay.rects[&key("D", "DP-2")], [256.0, 108.0, 192.0, 108.0]);
        assert_eq!(lay.rects[&key("D", "HDMI-0")], [448.0, 0.0, 192.0, 108.0]);
        assert!(!autoplace(&mut lay, &devs));
        // and the cursor can now leave the desktop toward the laptop
        let devs2: Vec<(&str, &[Mon])> = devs.iter().map(|(k, m)| (k.as_str(), m.as_slice())).collect();
        assert_eq!(route(&devs2, &lay, "D", &desk[0], Side::Left, (0, 1500)).unwrap().0, "L2");
    }

    #[test]
    fn step_slides_and_stops() {
        let (desk, ..) = setup();
        assert_eq!(step(&desk, (1900, 1500), (50, 0)), Ok((1950, 1500)));
        let e = step(&desk, (100, 1100), (0, -50)).unwrap_err();
        assert_eq!((e.1, e.2), (Side::Up, (100, 1080)));
        // push up from DP-0 goes into HDMI-0 (OS-adjacent)
        assert_eq!(step(&desk, (2000, 1090), (0, -30)), Ok((2000, 1060)));
    }

    #[test]
    fn apart_follows_touching_boxes() {
        let mut l = Layout::default();
        l.rects.insert("desk/A".into(), [0.0, 0.0, 192.0, 108.0]);
        l.rects.insert("lin/eDP".into(), [192.0, 0.0, 192.0, 120.0]); // right of desk
        l.rects.insert("win/D1".into(), [192.0, 0.0, 192.0, 120.0]); // same spot as lin: dual boot
        l.rects.insert("far/D1".into(), [1000.0, 0.0, 192.0, 108.0]);
        let known: Vec<String> = ["desk", "lin", "win", "far"].map(String::from).to_vec();
        assert_eq!(apart(&l, &known), vec!["far".to_string()]);
        // an unpaired device's box (not drawn) does not count as a neighbour
        l.rects.insert("gone/D1".into(), [1000.0, 108.0, 192.0, 108.0]);
        assert_eq!(apart(&l, &known), vec!["far".to_string()]);
        l.rects.remove("gone/D1");
        // close but no seam drawn: apart, like it looks
        l.rects.insert("far/D1".into(), [0.0, 130.0, 192.0, 108.0]); // 22 below desk, as in the report
        assert_eq!(apart(&l, &known), vec!["far".to_string()]);
        // only the dual-boot pair left: on the same spot they don't share with each other
        l.rects.retain(|k, _| k.starts_with("lin") || k.starts_with("win"));
        assert_eq!(apart(&l, &known), vec!["lin".to_string(), "win".to_string()]);
    }
}
