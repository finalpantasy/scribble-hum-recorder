//! Settings the window changes: saved back into scribble.toml, the "Start with Windows" Run key,
//! and the list of microphones.

use cpal::traits::{DeviceTrait, HostTrait};
use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::*;

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("Scribble");

/// Sets `key = value` in scribble.toml, keeping comments and other lines. `value` is already quoted.
pub fn save(key: &str, value: &str) {
    let path = crate::exe_dir().join("scribble.toml");
    let txt = std::fs::read_to_string(&path).unwrap_or_default();
    let line = format!("{key} = {value}");
    let mut found = false;
    let mut out: Vec<String> = txt
        .lines()
        .map(|l| {
            let is_key = !l.trim_start().starts_with('#') && l.split_once('=').map(|(k, _)| k.trim() == key).unwrap_or(false);
            if is_key && !found { found = true; line.clone() } else { l.to_string() }
        })
        .collect();
    if !found { out.push(line); }
    let _ = std::fs::write(&path, out.join("\r\n") + "\r\n");
}

/// TOML literal string (single quotes keep backslashes as they are); falls back to a basic string.
pub fn quote(s: &str) -> String {
    if s.contains('\'') { format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")) } else { format!("'{s}'") }
}

fn exe_cmd() -> String {
    std::env::current_exe().map(|p| format!("\"{}\"", p.display())).unwrap_or_default()
}

fn run_value() -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len))
    };
    if r.is_err() { return None; }
    let n = (len as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..n.min(buf.len())]))
}

pub fn startup_enabled() -> bool { run_value().is_some() }

pub fn set_startup(on: bool) -> Result<(), String> {
    let r = unsafe {
        if on {
            let v: Vec<u16> = exe_cmd().encode_utf16().chain(std::iter::once(0)).collect();
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(v.as_ptr() as *const _), (v.len() * 2) as u32)
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME)
        }
    };
    if r.is_ok() || (!on && r == windows::Win32::Foundation::ERROR_FILE_NOT_FOUND) { Ok(()) } else { Err(format!("registry error {}", r.0)) }
}

/// If Scribble starts with Windows but the exe has moved, point the Run key at this copy.
pub fn refresh_startup() {
    if let Some(v) = run_value() {
        if v != exe_cmd() { let _ = set_startup(true); }
    }
}

#[cfg(test)]
mod tests {
    /// Writes and removes the real HKCU Run value, so it only runs when asked: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn run_key_round_trip() {
        let before = super::run_value();
        super::set_startup(true).unwrap();
        assert_eq!(super::run_value(), Some(super::exe_cmd()));
        super::set_startup(false).unwrap();
        assert!(!super::startup_enabled());
        super::set_startup(false).unwrap(); // already off is fine
        if before.is_some() { super::set_startup(true).unwrap(); }
    }
}

/// Input device names, as cpal reports them.
pub fn input_devices() -> Vec<String> {
    let host = cpal::default_host();
    host.input_devices().map(|it| it.filter_map(|d| d.name().ok()).collect()).unwrap_or_default()
}
