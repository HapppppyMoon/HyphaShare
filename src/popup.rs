//! Clipboard history picker (Win+V / Super+V, or the tray menu).
//! Type to filter, ↑↓ to move, Enter or click to paste, Delete to remove, Esc to close.
use crate::config::Shared;
use crate::history::Item;
use crate::layout::Mon;
use eframe::egui;
use std::collections::HashMap;
use std::sync::Arc;

const ROW_H: f32 = 64.0;
const IMG_ROW_H: f32 = 190.0;
const INK: egui::Color32 = egui::Color32::from_rgb(31, 41, 51);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(255, 107, 61);

/// Fonts with Hangul, tried in order; egui's built-in fonts have none.
const FONTS: &[(&str, u32)] = &[
    ("C:\\Windows\\Fonts\\malgun.ttf", 0),
    ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 1), // index 1 = KR
    ("/usr/share/fonts/truetype/nanum/NanumGothic.ttf", 0),
    ("/System/Library/Fonts/AppleSDGothicNeo.ttc", 0), // every macOS has it; index 0 = Regular
    ("/System/Library/Fonts/Supplemental/AppleGothic.ttf", 0),
];

struct Picker {
    sh: Arc<Shared>,
    items: Vec<Item>,
    query: String,
    sel: usize,
    thumbs: HashMap<u64, Option<egui::TextureHandle>>,
    chosen: Option<u64>,
    frames: u32,
    was_focused: bool,
    unfocused_since: Option<f64>,
    /// cursor and its monitor's usable area when the picker was asked for; None once placed
    place: Option<((i32, i32), Mon)>,
    scroll_y: f32,
    ko: bool,
    icon: Option<egui::TextureHandle>,
    dark: bool,
}

/// The settings page's theme choice, else the system's (GNOME's setting on Ubuntu, where the
/// window toolkit cannot tell).
pub fn is_dark(sh: &Shared, ctx: &egui::Context) -> bool {
    match sh.cfg.lock().unwrap().theme.as_deref() {
        Some(t) => t == "dark",
        None if cfg!(target_os = "linux") => std::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "color-scheme"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("dark")),
        None => ctx.system_theme() == Some(egui::Theme::Dark),
    }
}

/// Small RGBA copy of a PNG for the list (big screenshots would waste GPU memory).
fn thumbnail(png_bytes: &[u8]) -> Option<egui::ColorImage> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(png_bytes));
    dec.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    let ch = info.color_type.samples();
    let (w, h) = (info.width as usize, info.height as usize);
    let s = (300.0 / h.max(1) as f32).min(840.0 / w.max(1) as f32).min(1.0);
    let (tw, th) = (((w as f32 * s) as usize).max(1), ((h as f32 * s) as usize).max(1));
    let mut out = Vec::with_capacity(tw * th * 4);
    for y in 0..th {
        for x in 0..tw {
            let i = ((y * h / th) * w + x * w / tw) * ch;
            let px = &buf[i..i + ch];
            match ch {
                4 => out.extend_from_slice(px),
                2 => out.extend_from_slice(&[px[0], px[0], px[0], px[1]]),
                _ => return None,
            }
        }
    }
    Some(egui::ColorImage::from_rgba_unmultiplied([tw, th], &out))
}

impl Picker {
    fn filtered(&self) -> Vec<usize> {
        let q = self.query.to_lowercase();
        (0..self.items.len()).filter(|&i| q.is_empty() || (!self.items[i].image && self.items[i].preview.to_lowercase().contains(&q))).collect()
    }

    fn thumb(&mut self, ctx: &egui::Context, id: u64) -> Option<egui::TextureHandle> {
        if !self.thumbs.contains_key(&id) {
            let img = self.sh.history.lock().unwrap().png(id).and_then(|b| thumbnail(&b));
            let tex = img.map(|i| ctx.load_texture(format!("h{id}"), i, egui::TextureOptions::LINEAR));
            self.thumbs.insert(id, tex);
        }
        self.thumbs[&id].clone()
    }

    /// Hand the item to the OS drag and drop; a drop somewhere else closes the picker.
    fn drag_out(&self, ctx: &egui::Context, id: u64) {
        let Some(clip) = self.sh.clip.get() else { return };
        let (tx, rx) = crossbeam_channel::bounded(1);
        if clip.send(crate::clip::Cmd::Drag { id, reply: tx }).is_err() {
            return;
        }
        let Ok(Some(d)) = rx.recv_timeout(std::time::Duration::from_secs(2)) else { return };
        let ctx = ctx.clone();
        crate::drag::start(d, move |dropped| {
            if dropped {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx.request_repaint();
            }
        });
    }

    fn close(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

/// Colors for the light and dark look.
struct Pal {
    bg: egui::Color32,
    border: egui::Color32,
    ink: egui::Color32,
    muted: egui::Color32,
    field: egui::Color32,
    hover: egui::Color32,
    sel: egui::Color32,
    chip: egui::Color32,
}

fn pal(dark: bool) -> Pal {
    use egui::Color32 as C;
    if dark {
        Pal { bg: C::from_rgb(24, 27, 31), border: C::from_rgb(46, 52, 59), ink: C::from_rgb(232, 235, 238), muted: C::from_rgb(139, 148, 158), field: C::from_rgb(34, 39, 45), hover: C::from_rgb(33, 38, 44), sel: C::from_rgb(58, 38, 30), chip: C::from_rgb(40, 46, 53) }
    } else {
        Pal { bg: C::WHITE, border: C::from_rgb(226, 229, 233), ink: INK, muted: C::from_rgb(110, 118, 128), field: C::from_rgb(243, 244, 246), hover: C::from_rgb(246, 247, 249), sel: C::from_rgb(255, 241, 235), chip: C::from_rgb(238, 240, 243) }
    }
}

fn ago(ts: u64, ko: bool) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let s = now.saturating_sub(ts);
    let (n, unit) = match s {
        0..60 => return (if ko { "방금" } else { "just now" }).into(),
        60..3600 => (s / 60, if ko { "분 전" } else { "m ago" }),
        3600..86400 => (s / 3600, if ko { "시간 전" } else { "h ago" }),
        _ => (s / 86400, if ko { "일 전" } else { "d ago" }),
    };
    if ko { format!("{n}{unit}") } else { format!("{n}{unit}") }
}

/// Keycap-style hint for the footer.
fn keycap(ui: &mut egui::Ui, p: &Pal, key: &str, what: &str) {
    let font = egui::FontId::proportional(11.0);
    let g = ui.painter().layout_no_wrap(key.to_string(), font.clone(), p.ink);
    let (r, _) = ui.allocate_exact_size(egui::vec2(g.size().x + 10.0, 18.0), egui::Sense::hover());
    ui.painter().rect(r, 4.0, p.chip, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    ui.painter().galley(r.center() - g.size() / 2.0, g, p.ink);
    ui.add_space(2.0);
    ui.label(egui::RichText::new(what).size(11.0).color(p.muted));
    ui.add_space(8.0);
}

impl eframe::App for Picker {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let dark = self.dark;
        let p = pal(dark);
        self.frames += 1;
        if self.frames == 2 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        // clicking elsewhere closes the picker, like CopyQ
        // the window manager may flip focus while the window appears, so only a loss that
        // lasts a moment, after the picker has settled, counts as "clicked elsewhere"
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(true);
        let now = ctx.input(|i| i.time);
        if focused {
            self.was_focused = true;
            self.unfocused_since = None;
        } else if self.was_focused && now > 0.8 {
            let since = *self.unfocused_since.get_or_insert(now);
            if now - since > 0.25 {
                self.close(&ctx);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let list = self.filtered();
        let (up, down, enter, esc, del) = ctx.input(|i| {
            (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape), i.key_pressed(egui::Key::Delete))
        });
        if down {
            self.sel = (self.sel + 1).min(list.len().saturating_sub(1));
        }
        if up {
            self.sel = self.sel.saturating_sub(1);
        }
        self.sel = self.sel.min(list.len().saturating_sub(1));
        if esc {
            self.close(&ctx);
        }
        if enter {
            if let Some(&i) = list.get(self.sel) {
                self.chosen = Some(self.items[i].id);
                self.close(&ctx);
            }
        }
        if del {
            if let Some(&i) = list.get(self.sel) {
                let id = self.items.remove(i).id;
                self.sh.history.lock().unwrap().remove(id);
            }
        }
        let list = self.filtered();

        let card = egui::Frame::new()
            .fill(p.bg)
            .inner_margin(egui::Margin::same(14));
        // open next to the mouse; done here because the window's real size is known only now
        if let (Some((cursor, area)), Some(r)) = (&self.place, ctx.input(|i| i.viewport().outer_rect)) {
            // macOS screen units are points already; elsewhere they are pixels
            let unit = if cfg!(target_os = "macos") { 1.0 } else { ctx.pixels_per_point() };
            let size = ((r.width() * unit) as i32, (r.height() * unit) as i32);
            let (x, y) = place_by_cursor(*cursor, area, size);
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(x as f32 / unit, y as f32 / unit)));
            self.place = None;
        }
        card.show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let head = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if let Some(t) = &self.icon {
                    ui.image((t.id(), egui::vec2(20.0, 20.0)));
                }
                ui.label(egui::RichText::new(if self.ko { "클립보드" } else { "Clipboard" }).size(15.0).strong().color(p.ink));
                ui.label(egui::RichText::new(format!("{}", self.items.len())).size(12.0).color(p.muted));
            });
            let _ = head;
            ui.add_space(10.0);

            // search field with a drawn magnifier
            let (field, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), egui::Sense::hover());
            ui.painter().rect_filled(field, 10.0, p.field);
            let c = field.left_center() + egui::vec2(18.0, -1.0);
            ui.painter().circle_stroke(c, 5.0, egui::Stroke::new(1.6, p.muted));
            ui.painter().line_segment([c + egui::vec2(3.8, 3.8), c + egui::vec2(7.5, 7.5)], egui::Stroke::new(1.6, p.muted));
            let inner = egui::Rect::from_min_max(field.min + egui::vec2(34.0, 0.0), field.max - egui::vec2(10.0, 0.0));
            let hint = if self.ko { "검색" } else { "Search" };
            let edit = egui::TextEdit::singleline(&mut self.query).hint_text(egui::RichText::new(hint).color(p.muted)).frame(egui::Frame::NONE).text_color(p.ink).font(egui::FontId::proportional(14.0)).align(egui::Align2::LEFT_CENTER);
            let search = ui.put(inner, edit);
            if self.frames <= 3 {
                search.request_focus();
            }
            if search.changed() {
                self.sel = 0;
            }
            ui.add_space(10.0);

            let footer_h = 30.0;
            let list_h = ui.available_height() - footer_h;
            ui.allocate_ui(egui::vec2(ui.available_width(), list_h), |ui| {
                if list.is_empty() {
                    ui.centered_and_justified(|ui| {
                        let t = if self.query.is_empty() { if self.ko { "복사하면 여기에 쌓입니다" } else { "Things you copy show up here" } } else if self.ko { "검색 결과 없음" } else { "No matches" };
                        ui.label(egui::RichText::new(t).color(p.muted));
                    });
                    return;
                }
                // images get tall rows with a big preview; only visible rows are drawn
                let heights: Vec<f32> = list.iter().map(|&i| if self.items[i].image { IMG_ROW_H } else { ROW_H }).collect();
                let mut tops = Vec::with_capacity(heights.len());
                let mut y = 0.0;
                for h in &heights {
                    tops.push(y);
                    y += h;
                }
                let total = y;
                let mut scroll = egui::ScrollArea::vertical().auto_shrink(false);
                if (up || down) && !tops.is_empty() {
                    // keep the selected row in view
                    let (t, h) = (tops[self.sel], heights[self.sel]);
                    let view_h = ui.available_height();
                    let cur = self.scroll_y;
                    if t < cur {
                        scroll = scroll.vertical_scroll_offset(t);
                    } else if t + h > cur + view_h {
                        scroll = scroll.vertical_scroll_offset(t + h - view_h);
                    }
                }
                let out = scroll.show_viewport(ui, |ui, view| {
                    ui.set_height(total);
                    let origin = ui.min_rect().min;
                    for row in 0..list.len() {
                        if tops[row] + heights[row] < view.min.y || tops[row] > view.max.y {
                            continue;
                        }
                        let it = self.items[list[row]].clone();
                        let selected = row == self.sel;
                        let rect = egui::Rect::from_min_size(origin + egui::vec2(0.0, tops[row]), egui::vec2(ui.available_width(), heights[row] - 4.0));
                        let resp = ui.interact(rect, ui.scope_id().with(("row", it.id)), egui::Sense::click_and_drag());
                        if resp.drag_started() {
                            self.drag_out(&ctx, it.id);
                        }
                        if resp.hovered() && ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                            self.sel = row;
                        }
                        let bg = if selected { p.sel } else if resp.hovered() { p.hover } else { egui::Color32::TRANSPARENT };
                        ui.painter().rect_filled(rect, 10.0, bg);
                        if selected {
                            let bar = egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 12.0), egui::vec2(3.0, rect.height() - 24.0));
                            ui.painter().rect_filled(bar, 2.0, ACCENT);
                        }
                        let mut meta = Vec::new();
                        if !it.from.is_empty() {
                            meta.push(it.from.clone());
                        }
                        meta.push(ago(it.ts, self.ko));
                        let meta = meta.join("  ·  ");
                        if it.image {
                            // big preview, aspect kept, with the meta line under it
                            let area = egui::Rect::from_min_max(rect.min + egui::vec2(12.0, 8.0), rect.max - egui::vec2(12.0, 26.0));
                            match self.thumb(&ctx, it.id) {
                                Some(t) => {
                                    let sz = t.size_vec2();
                                    let s = (area.width() / sz.x).min(area.height() / sz.y).min(1.0);
                                    let r = egui::Rect::from_min_size(area.min, sz * s);
                                    ui.painter().add(egui::epaint::RectShape::filled(r, 6.0, egui::Color32::WHITE).with_texture(t.id(), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))));
                                    ui.painter().rect_stroke(r, 6.0, egui::Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                                }
                                None => {
                                    ui.painter().rect_filled(area, 6.0, p.chip);
                                }
                            }
                            ui.painter().text(egui::pos2(area.left(), rect.bottom() - 14.0), egui::Align2::LEFT_CENTER, meta, egui::FontId::proportional(11.5), p.muted);
                        } else {
                            let tile = egui::Rect::from_min_size(rect.min + egui::vec2(10.0, (rect.height() - 40.0) / 2.0), egui::vec2(40.0, 40.0));
                            ui.painter().rect_filled(tile, 8.0, if it.files { egui::Color32::from_rgb(255, 236, 228) } else { p.chip });
                            if it.files {
                                // a small folder drawn with shapes (the bundled fonts have no icons)
                                let body = egui::Rect::from_center_size(tile.center() + egui::vec2(0.0, 2.0), egui::vec2(20.0, 14.0));
                                let tab = egui::Rect::from_min_size(body.min - egui::vec2(0.0, 4.0), egui::vec2(9.0, 5.0));
                                ui.painter().rect_filled(tab, 2.0, ACCENT);
                                ui.painter().rect_filled(body, 3.0, ACCENT);
                            } else {
                                ui.painter().text(tile.center(), egui::Align2::CENTER_CENTER, "T", egui::FontId::proportional(16.0), p.muted);
                            }
                            let text_x = tile.right() + 12.0;
                            let width = rect.right() - text_x - 12.0;
                            let title = it.preview.split_whitespace().collect::<Vec<_>>().join(" ");
                            let mut job = egui::text::LayoutJob::single_section(title, egui::TextFormat::simple(egui::FontId::proportional(14.0), p.ink));
                            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
                            let g = ui.painter().layout_job(job);
                            ui.painter().galley(egui::pos2(text_x, rect.center().y - 17.0), g, p.ink);
                            ui.painter().text(egui::pos2(text_x, rect.center().y + 10.0), egui::Align2::LEFT_CENTER, meta, egui::FontId::proportional(11.5), p.muted);
                        }
                        if resp.clicked() {
                            self.chosen = Some(it.id);
                            self.close(&ctx);
                        }
                    }
                });
                self.scroll_y = out.state.clamped_offset().y;
            });

            // footer: key hints
            ui.add_space(4.0);
            let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter().rect_filled(line, 0.0, p.border);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let ko = self.ko;
                keycap(ui, &p, "↑↓", if ko { "이동" } else { "Move" });
                keycap(ui, &p, "Enter", if ko { "붙여넣기" } else { "Paste" });
                keycap(ui, &p, "Del", if ko { "삭제" } else { "Delete" });
                keycap(ui, &p, "Esc", if ko { "닫기" } else { "Close" });
            });
        });
    }
}

pub fn fonts() -> egui::FontDefinitions {
    let mut f = egui::FontDefinitions::default();
    if let Some((data, index)) = FONTS.iter().find_map(|(p, i)| std::fs::read(p).ok().map(|d| (d, *i))) {
        let mut fd = egui::FontData::from_owned(data);
        fd.index = index;
        f.font_data.insert("hangul".into(), Arc::new(fd));
        for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            f.families.entry(fam).or_default().push("hangul".into());
        }
    }
    f
}

/// Blocks until the picker closes; returns the history item the user picked.
#[cfg_attr(target_os = "macos", allow(dead_code))] // macOS shows it from a child process
pub fn pick(sh: &Arc<Shared>, ko: bool) -> Option<u64> {
    show(sh, ko)
}

/// Top-left corner for a window of `size` opened at `cursor`: just below-right of it, flipped to
/// the other side where it would leave `area`, and kept inside `area`.
fn place_by_cursor(cursor: (i32, i32), area: &Mon, size: (i32, i32)) -> (i32, i32) {
    const GAP: i32 = 12;
    let axis = |c: i32, start: i32, len: i32, w: i32| {
        let p = if c + GAP + w <= start + len { c + GAP } else { c - GAP - w };
        p.min(start + len - w).max(start)
    };
    (axis(cursor.0, area.x, area.w, size.0), axis(cursor.1, area.y, area.h, size.1))
}

/// Shows the picker next to the mouse; returns the picked history item.
pub fn show(sh: &Arc<Shared>, ko: bool) -> Option<u64> {
    let place = crate::platform::pointer_area();
    let items = { let mut h = sh.history.lock().unwrap(); h.prune_missing(); h.items.clone() };
    let mut icon = None;
    let mut dec = png::Decoder::new(std::io::Cursor::new(&include_bytes!("../assets/icon.png")[..]));
    dec.set_transformations(png::Transformations::ALPHA);
    if let Ok(mut r) = dec.read_info() {
        let mut buf = vec![0; r.output_buffer_size().unwrap_or(0)];
        if let Ok(info) = r.next_frame(&mut buf) {
            icon = Some(egui::IconData { rgba: buf, width: info.width, height: info.height });
        }
    }
    let mut vp = egui::ViewportBuilder::default()
        .with_inner_size([440.0, 560.0])
        .with_always_on_top()
        .with_title(if ko { "HyphaShare 클립보드" } else { "HyphaShare Clipboard" })
        .with_active(true)
        .with_min_inner_size([320.0, 300.0]);
    if let Some(i) = icon {
        vp = vp.with_icon(i);
    }
    let opts = eframe::NativeOptions { viewport: vp, centered: true, ..Default::default() };
    let result = Arc::new(std::sync::Mutex::new(None));
    let out = result.clone();
    let sh2 = sh.clone();
    let r = eframe::run_native(
        "HyphaShare",
        opts,
        Box::new(move |cc| {
            cc.egui_ctx.set_fonts(fonts());
            let dark = is_dark(&sh2, &cc.egui_ctx);
            cc.egui_ctx.set_theme(if dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
            // labels must not grab the mouse for text selection, or the window cannot be dragged by them
            cc.egui_ctx.all_styles_mut(|s| s.interaction.selectable_labels = false);
            let icon = image_of(include_bytes!("../assets/icon.png")).map(|i| cc.egui_ctx.load_texture("icon", i, egui::TextureOptions::LINEAR));
            struct Wrap(Picker, Arc<std::sync::Mutex<Option<u64>>>);
            impl eframe::App for Wrap {
                fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
                    self.0.ui(ui, frame);
                    *self.1.lock().unwrap() = self.0.chosen;
                }
            }
            let p = Picker { sh: sh2, items, query: String::new(), sel: 0, thumbs: HashMap::new(), chosen: None, frames: 0, was_focused: false, unfocused_since: None, place, scroll_y: 0.0, ko, icon, dark };
            Ok(Box::new(Wrap(p, out)))
        }),
    );
    if let Err(e) = r {
        crate::log!("history window: {e}");
    }
    *result.lock().unwrap()
}

pub fn image_of(png_bytes: &[u8]) -> Option<egui::ColorImage> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(png_bytes));
    dec.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut r = dec.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()?];
    let info = r.next_frame(&mut buf).ok()?;
    Some(egui::ColorImage::from_rgba_unmultiplied([info.width as usize, info.height as usize], &buf[..info.buffer_size()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_opens_next_to_the_cursor_and_stays_on_screen() {
        let area = Mon { name: String::new(), x: 1920, y: 0, w: 1920, h: 1080 };
        let size = (440, 560);
        assert_eq!(place_by_cursor((2000, 100), &area, size), (2012, 112)); // room below-right
        assert_eq!(place_by_cursor((3800, 1000), &area, size), (3348, 428)); // bottom-right corner: flips up-left
        assert_eq!(place_by_cursor((1925, 1075), &area, size), (1937, 503)); // bottom-left: right, flipped up
        assert_eq!(place_by_cursor((2000, 100), &Mon { h: 300, ..area.clone() }, size), (2012, 0)); // taller than the area: top edge
    }
}
