//! The scribble list: newest first, built from the files in the output folder.

use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub secs: f32,
    pub good: Option<bool>,
    pub verdict: String,
    pub notes: String, // "E4 G4 A4" when the take had a melody
    pub stamp: (u16, u8, u8, u8, u8), // year, month, day, hour, minute
}

pub fn is_scribble(name: &str) -> bool {
    name.len() == 28 && name.starts_with("scribble_") && name.ends_with(".wav")
}

fn parse_stamp(name: &str) -> Option<(u16, u8, u8, u8, u8)> {
    let d = name.get(9..17)?;
    let t = name.get(18..24)?;
    Some((d[0..4].parse().ok()?, d[4..6].parse().ok()?, d[6..8].parse().ok()?, t[0..2].parse().ok()?, t[2..4].parse().ok()?))
}

/// Newest first (file names sort by time).
pub fn load(dir: &Path) -> Vec<Entry> {
    let idx = std::fs::read_to_string(dir.join("scribbles.txt")).unwrap_or_default();
    // name | 4.2s | verdict | notes (the notes field is new in 0.4 and may be missing)
    let meta: Vec<(&str, f32, &str, &str)> = idx
        .lines()
        .filter_map(|l| {
            let mut p = l.splitn(4, " | ");
            let name = p.next()?;
            let secs = p.next()?.trim_end_matches('s').trim().parse::<f32>().ok()?;
            Some((name, secs, p.next().unwrap_or(""), p.next().unwrap_or("")))
        })
        .collect();
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<Entry> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            if !is_scribble(&name) { return None; }
            let stamp = parse_stamp(&name)?;
            let m = meta.iter().find(|m| m.0 == name);
            let secs = m.map(|m| m.1).unwrap_or_else(|| {
                // 48 kHz mono 16-bit: 96,000 bytes a second plus a 44 byte header
                e.metadata().map(|md| md.len().saturating_sub(44) as f32 / 96_000.0).unwrap_or(0.0)
            });
            let verdict = m.map(|m| m.2.to_string()).unwrap_or_default();
            let good = if verdict.is_empty() { None } else { Some(verdict.starts_with("Good")) };
            let notes = m.map(|m| m.3.trim().to_string()).unwrap_or_default();
            Some(Entry { path: e.path(), name, secs, good, verdict, notes, stamp })
        })
        .collect();
    out.sort_by(|a, b| b.name.cmp(&a.name));
    out
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn clock(h: u8, m: u8) -> String {
    let (h12, ap) = (if h % 12 == 0 { 12 } else { h % 12 }, if h < 12 { "AM" } else { "PM" });
    format!("{h12}:{m:02} {ap}")
}

/// "Today 6:42 PM", "Yesterday 9:05 AM", "Nov 27, 3:10 PM".
pub fn when(stamp: (u16, u8, u8, u8, u8), today: (u16, u8, u8)) -> String {
    let (y, mo, d, h, mi) = stamp;
    if (y, mo, d) == today { return format!("Today {}", clock(h, mi)); }
    if is_yesterday((y, mo, d), today) { return format!("Yesterday {}", clock(h, mi)); }
    format!("{} {}, {}", MONTHS[(mo as usize).clamp(1, 12) - 1], d, clock(h, mi))
}

fn is_yesterday(a: (u16, u8, u8), today: (u16, u8, u8)) -> bool {
    let dim = |y: u16, m: u8| match m { 2 => if y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) { 29 } else { 28 }, 4 | 6 | 9 | 11 => 30, _ => 31 };
    let (y, m, d) = today;
    let prev = if d > 1 { (y, m, d - 1) } else if m > 1 { (y, m - 1, dim(y, m - 1)) } else { (y - 1, 12, 31) };
    a == prev
}

pub fn dur(secs: f32) -> String {
    if secs >= 60.0 { format!("{}:{:02}", (secs / 60.0) as u32, (secs % 60.0) as u32) } else { format!("{secs:.1} s") }
}
