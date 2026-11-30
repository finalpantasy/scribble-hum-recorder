//! Retention ("keep") policy and the small file list.

use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Debug)]
pub enum Keep {
    Forever,
    Days(u64),
    Count(usize),
}

/// Accepts: forever | 1d | 7d | 30d | last 20 | 20
pub fn parse_keep(s: &str, default: Keep) -> Keep {
    let t = s.trim().to_ascii_lowercase();
    if t == "forever" || t == "all" { return Keep::Forever; }
    if let Some(n) = t.strip_suffix('d').and_then(|n| n.trim().parse::<u64>().ok()) { return Keep::Days(n); }
    let n = t.strip_prefix("last").unwrap_or(&t).trim();
    n.parse::<usize>().map(Keep::Count).unwrap_or(default)
}

fn is_scribble(name: &str) -> bool {
    // scribble_YYYYMMDD_HHMMSS.wav
    name.len() == 28 && name.starts_with("scribble_") && name.ends_with(".wav")
}

/// Deletes old scribble_*.wav files in `dir` per policy. Never touches other files.
pub fn prune(dir: &Path, keep: Keep) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut files: Vec<_> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_str().map(is_scribble).unwrap_or(false))
        .collect();
    files.sort_by_key(|e| e.file_name());
    match keep {
        Keep::Forever => {}
        Keep::Count(n) => {
            let extra = files.len().saturating_sub(n);
            for e in files.iter().take(extra) { remove(&e.path()); }
        }
        Keep::Days(d) => {
            let cutoff = SystemTime::now() - Duration::from_secs(d * 86_400);
            for e in &files {
                let old = e.metadata().and_then(|m| m.modified()).map(|t| t < cutoff).unwrap_or(false);
                if old { remove(&e.path()); }
            }
        }
    }
}

/// A take and the MIDI file made from it go together.
fn remove(wav: &Path) {
    let _ = fs::remove_file(wav);
    let _ = fs::remove_file(wav.with_extension("mid"));
}

/// Appends one line to scribbles.txt and drops lines whose file no longer exists.
pub fn update_index(dir: &Path, new_line: &str) {
    let idx = dir.join("scribbles.txt");
    let mut lines: Vec<String> = fs::read_to_string(&idx)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.split(" | ").next().map(|n| dir.join(n).exists()).unwrap_or(false))
        .map(|l| l.to_string())
        .collect();
    lines.push(new_line.to_string());
    let _ = fs::write(&idx, lines.join("\r\n") + "\r\n");
}
