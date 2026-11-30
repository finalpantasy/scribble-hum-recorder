//! Frosted-glass UI drawing with tiny-skia and fontdue (Open Sans).

use crate::theme::{Palette, Rgb};
use fontdue::{Font, FontSettings};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Transform};

pub const W: f32 = 580.0;
pub const H: f32 = 200.0;
pub const LW: f32 = 320.0; // width of the left (record) panel
pub const ROW_H: f32 = 38.0;
pub const ROWS_VIS: usize = 4;
pub const ROW_Y0: f32 = 38.0;

pub fn load_font() -> Font {
    Font::from_bytes(include_bytes!("../assets/font.ttf") as &[u8], FontSettings::default()).expect("font")
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    Record,
    Folder,
    Quit,
    Auto,
    Mic,
    Row(usize),  // visible row 0..ROWS_VIS
    Play(usize), // visible row
}

pub const REC_CENTER: (f32, f32) = (58.0, 64.0);
pub const REC_HIT_R: f32 = 40.0;
pub const FOLDER_BTN: (f32, f32, f32, f32) = (14.0, 160.0, 100.0, 28.0);
pub const AUTO_ROW: (f32, f32, f32, f32) = (14.0, 122.0, 292.0, 26.0);
pub const QUIT_BTN: (f32, f32, f32, f32) = (246.0, 160.0, 60.0, 28.0);
pub const MIC_BTN: (f32, f32, f32, f32) = (120.0, 160.0, 120.0, 28.0);

pub fn hit_test(x: f32, y: f32) -> Option<Hit> {
    let (dx, dy) = (x - REC_CENTER.0, y - REC_CENTER.1);
    if dx * dx + dy * dy <= REC_HIT_R * REC_HIT_R { return Some(Hit::Record); }
    let inside = |r: (f32, f32, f32, f32)| x >= r.0 && x <= r.0 + r.2 && y >= r.1 && y <= r.1 + r.3;
    if inside(FOLDER_BTN) { return Some(Hit::Folder); }
    if inside(QUIT_BTN) { return Some(Hit::Quit); }
    if inside(MIC_BTN) { return Some(Hit::Mic); }
    if inside(AUTO_ROW) { return Some(Hit::Auto); }
    if x >= LW + 6.0 && x <= W - 6.0 && y >= ROW_Y0 {
        let i = ((y - ROW_Y0) / ROW_H) as usize;
        if i < ROWS_VIS {
            let (px, py) = (W - 28.0, ROW_Y0 + i as f32 * ROW_H + ROW_H / 2.0 - 1.0);
            let (dx, dy) = (x - px, y - py);
            return Some(if dx * dx + dy * dy <= 14.0 * 14.0 { Hit::Play(i) } else { Hit::Row(i) });
        }
    }
    None
}

pub struct Row {
    pub title: String,
    pub sub: String,
    pub good: Option<bool>,
}

pub struct View<'a> {
    pub recording: bool,
    pub title: &'a str,
    pub detail: &'a str,
    pub warn: bool,
    pub level: f32,
    pub hold: f32,
    pub hover: Option<Hit>,
    pub meter_hint: &'a str,
    pub auto_stop: bool,
    pub mic: &'a str,
    pub rows: &'a [Row],
    pub total: usize,
    pub scroll: usize,
    pub playing: Option<usize>, // visible row
}

fn color(c: Rgb, a: u8) -> Color { Color::from_rgba8(c.0, c.1, c.2, a) }

/// Rasterized glyphs, keyed by character and pixel size: text is redrawn 20 times a second while recording.
#[derive(Default)]
pub struct Glyphs {
    map: std::collections::HashMap<(char, u32), (fontdue::Metrics, Vec<u8>)>,
}

impl Glyphs {
    fn get(&mut self, font: &Font, ch: char, px: f32) -> &(fontdue::Metrics, Vec<u8>) {
        if self.map.len() > 2048 { self.map.clear(); }
        self.map.entry((ch, px.to_bits())).or_insert_with(|| font.rasterize(ch, px))
    }
}

pub struct Canvas<'a> {
    pub pm: &'a mut Pixmap,
    pub s: f32,
    pub font: &'a Font,
    pub g: &'a mut Glyphs,
}

impl Canvas<'_> {
    fn fill(&mut self, path: &tiny_skia::Path, c: Color) {
        let mut p = Paint::default();
        p.set_color(c);
        p.anti_alias = true;
        self.pm.fill_path(path, &p, FillRule::Winding, Transform::identity(), None);
    }

    fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color) {
        let (x, y, w, h, r) = (x * self.s, y * self.s, w * self.s, h * self.s, (r * self.s).min(h / 2.0).min(w / 2.0));
        let k = 0.5523 * r;
        let mut pb = PathBuilder::new();
        pb.move_to(x + r, y);
        pb.line_to(x + w - r, y);
        pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
        pb.line_to(x + w, y + h - r);
        pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
        pb.line_to(x + r, y + h);
        pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
        pb.line_to(x, y + r);
        pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
        pb.close();
        if let Some(p) = pb.finish() { self.fill(&p, c); }
    }

    fn circle(&mut self, cx: f32, cy: f32, r: f32, c: Color) {
        if let Some(p) = PathBuilder::from_circle(cx * self.s, cy * self.s, r * self.s) { self.fill(&p, c); }
    }

    fn text_width(&mut self, s: &str, px: f32) -> f32 {
        let fpx = px * self.s;
        s.chars().map(|ch| self.g.get(self.font, ch, fpx).0.advance_width).sum::<f32>() / self.s
    }

    /// Draws `s` with its top at `y`; returns the logical width. Truncates with an ellipsis past `max_w`.
    fn text(&mut self, s: &str, x: f32, y: f32, px: f32, col: Rgb, alpha: u8, max_w: f32) -> f32 {
        let mut text = s.to_string();
        if self.text_width(&text, px) > max_w {
            while !text.is_empty() && self.text_width(&format!("{text}..."), px) > max_w { text.pop(); }
            text.push_str("...");
        }
        let fpx = px * self.s;
        let asc = self.font.horizontal_line_metrics(fpx).map(|m| m.ascent).unwrap_or(fpx * 0.9);
        let base = y * self.s + asc;
        let mut cx = x * self.s;
        let (pw, ph) = (self.pm.width() as i32, self.pm.height() as i32);
        for ch in text.chars() {
            let (m, bmp) = self.g.get(self.font, ch, fpx);
            let (m, bmp) = (*m, bmp.as_slice());
            let gx = (cx + m.xmin as f32).round() as i32;
            let gy = (base - m.height as f32 - m.ymin as f32).round() as i32;
            let data = self.pm.data_mut();
            for row in 0..m.height as i32 {
                for colm in 0..m.width as i32 {
                    let (px_, py_) = (gx + colm, gy + row);
                    if px_ < 0 || py_ < 0 || px_ >= pw || py_ >= ph { continue; }
                    let cov = bmp[(row as usize) * m.width + colm as usize] as u32;
                    if cov == 0 { continue; }
                    let a = cov * alpha as u32 / 255;
                    let i = ((py_ * pw + px_) * 4) as usize;
                    let inv = 255 - a;
                    data[i] = ((col.0 as u32 * a + data[i] as u32 * inv) / 255) as u8;
                    data[i + 1] = ((col.1 as u32 * a + data[i + 1] as u32 * inv) / 255) as u8;
                    data[i + 2] = ((col.2 as u32 * a + data[i + 2] as u32 * inv) / 255) as u8;
                    data[i + 3] = (a + data[i + 3] as u32 * inv / 255).min(255) as u8;
                }
            }
            cx += m.advance_width;
        }
        (cx / self.s) - x
    }

    fn button(&mut self, r: (f32, f32, f32, f32), label: &str, pal: &Palette, hover: bool) {
        let bg = if hover { color(pal.raised, 235) } else { color(pal.raised, 150) };
        self.rrect(r.0, r.1, r.2, r.3, 6.0, bg);
        let w = self.text_width(label, 12.0);
        self.text(label, r.0 + (r.2 - w) / 2.0, r.1 + 6.0, 12.0, pal.text, 255, r.2);
    }

    /// Left-aligned, smaller text that truncates (long device names).
    fn small_button(&mut self, r: (f32, f32, f32, f32), label: &str, pal: &Palette, hover: bool) {
        let bg = if hover { color(pal.raised, 235) } else { color(pal.raised, 150) };
        self.rrect(r.0, r.1, r.2, r.3, 6.0, bg);
        let w = self.text_width(label, 11.0).min(r.2 - 16.0);
        self.text(label, r.0 + (r.2 - w) / 2.0, r.1 + 7.0, 11.0, pal.text, 255, r.2 - 16.0);
    }
}

pub fn draw(pm: &mut Pixmap, scale: f32, font: &Font, g: &mut Glyphs, pal: &Palette, v: &View) {
    pm.fill(Color::TRANSPARENT);
    let mut c = Canvas { pm, s: scale, font, g };
    // body tint over the acrylic backdrop
    c.rrect(0.0, 0.0, W, H, 0.0, color(pal.base, pal.tint));
    c.rrect(LW, 10.0, 1.0, H - 20.0, 0.5, color(pal.border, 110));

    // record button
    let (cx, cy) = REC_CENTER;
    let hover = v.hover == Some(Hit::Record);
    c.circle(cx, cy, 38.0, color(pal.border, if hover { 150 } else { 90 }));
    let disc = if v.recording { pal.red } else { pal.accent };
    c.circle(cx, cy, 33.0, color(disc, 255));
    if v.recording {
        c.rrect(cx - 11.0, cy - 11.0, 22.0, 22.0, 4.0, color(pal.on_accent, 255));
    } else {
        c.circle(cx, cy, 11.0, color(pal.on_accent, 255));
    }

    // status
    let tx = 112.0;
    let tw = LW - tx - 14.0;
    let title_col = if v.warn { pal.warm } else { pal.text };
    c.text(v.title, tx, 20.0, 17.0, title_col, 255, tw);
    c.text(v.detail, tx, 44.0, 12.0, pal.faint, 255, tw);

    // level meter
    let (mx, my, mw, mh) = (tx, 74.0, tw, 8.0);
    c.rrect(mx, my, mw, mh, 4.0, color(pal.raised, 170));
    let pos = level_pos(v.level);
    if pos > 0.0 {
        let col = if pos > 0.92 { pal.red } else if pos > 0.78 { pal.warm } else { pal.accent_alt };
        c.rrect(mx, my, (mw * pos).max(mh), mh, 4.0, color(col, 255));
    }
    if v.hold > 0.0 {
        let hx = mx + mw * level_pos(v.hold);
        c.rrect(hx - 1.0, my - 2.0, 2.0, mh + 4.0, 1.0, color(pal.text, 230));
    }
    c.text(v.meter_hint, tx, 90.0, 11.0, pal.faint, 255, tw);

    // auto-stop switch
    let ar = AUTO_ROW;
    if v.hover == Some(Hit::Auto) { c.rrect(ar.0, ar.1, ar.2, ar.3, 6.0, color(pal.raised, 120)); }
    c.text("Stop when I go quiet", ar.0 + 8.0, ar.1 + 5.0, 12.0, pal.text, 255, 200.0);
    let (sx, sy) = (ar.0 + ar.2 - 44.0, ar.1 + 4.0);
    c.rrect(sx, sy, 36.0, 18.0, 9.0, color(if v.auto_stop { pal.accent } else { pal.raised }, if v.auto_stop { 255 } else { 200 }));
    c.circle(if v.auto_stop { sx + 27.0 } else { sx + 9.0 }, sy + 9.0, 6.5, color(pal.on_accent, 255));

    // bottom row
    c.button(FOLDER_BTN, "Open folder", pal, v.hover == Some(Hit::Folder));
    c.button(QUIT_BTN, "Quit", pal, v.hover == Some(Hit::Quit));
    c.small_button(MIC_BTN, v.mic, pal, v.hover == Some(Hit::Mic));
    draw_list(&mut c, pal, v);
}

fn draw_list(c: &mut Canvas, pal: &Palette, v: &View) {
    let lx = LW + 16.0;
    c.text("Scribbles", lx, 11.0, 14.0, pal.text, 255, 140.0);
    let cnt = format!("{}", v.total);
    let cw = c.text_width(&cnt, 12.0);
    c.text(&cnt, W - 16.0 - cw, 13.0, 12.0, pal.faint, 255, 60.0);
    if v.rows.is_empty() {
        c.text("Nothing yet. Record one,", lx, 70.0, 12.0, pal.faint, 255, W - lx - 12.0);
        c.text("then drag it out of here.", lx, 88.0, 12.0, pal.faint, 255, W - lx - 12.0);
        return;
    }
    for (i, r) in v.rows.iter().enumerate() {
        let y = ROW_Y0 + i as f32 * ROW_H;
        let hover_row = v.hover == Some(Hit::Row(i)) || v.hover == Some(Hit::Play(i));
        if hover_row { c.rrect(LW + 6.0, y, W - LW - 12.0, ROW_H - 2.0, 7.0, color(pal.raised, 130)); }
        let dot = match r.good { Some(true) => pal.accent_alt, Some(false) => pal.warm, None => pal.faint };
        c.circle(LW + 20.0, y + ROW_H / 2.0 - 1.0, 4.0, color(dot, 255));
        c.text(&r.title, LW + 32.0, y + 4.0, 12.5, pal.text, 255, W - LW - 32.0 - 52.0);
        c.text(&r.sub, LW + 32.0, y + 20.0, 10.5, pal.faint, 255, W - LW - 32.0 - 52.0);
        let (px, py) = (W - 28.0, y + ROW_H / 2.0 - 1.0);
        let hp = v.hover == Some(Hit::Play(i));
        let playing = v.playing == Some(i);
        c.circle(px, py, 12.0, color(if playing { pal.accent } else { pal.raised }, if hp || playing { 255 } else { 190 }));
        if playing {
            c.rrect(px - 4.0, py - 4.0, 8.0, 8.0, 1.5, color(pal.on_accent, 255));
        } else {
            let s = c.s;
            let mut pb = PathBuilder::new();
            pb.move_to((px - 3.0) * s, (py - 5.0) * s);
            pb.line_to((px + 5.0) * s, py * s);
            pb.line_to((px - 3.0) * s, (py + 5.0) * s);
            pb.close();
            if let Some(p) = pb.finish() { c.fill(&p, color(pal.text, 255)); }
        }
    }
    if v.total > ROWS_VIS {
        let track = ROWS_VIS as f32 * ROW_H;
        let th = (track * ROWS_VIS as f32 / v.total as f32).max(16.0);
        let ty = ROW_Y0 + (track - th) * v.scroll as f32 / (v.total - ROWS_VIS) as f32;
        c.rrect(W - 5.0, ty, 3.0, th, 1.5, color(pal.border, 160));
    }
}

pub fn level_pos(l: f32) -> f32 {
    ((20.0 * l.max(1e-5).log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}
