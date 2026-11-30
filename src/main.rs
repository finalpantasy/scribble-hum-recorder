#![windows_subsystem = "windows"]
//! Scribble: tray + hotkey mic recorder for humming ideas. Records, cleans up the audio,
//! writes a 48 kHz mono 16-bit WAV and puts the file on the clipboard. No network.

mod ctl;
mod dsp;
mod list;
mod pitch;
mod prefs;
mod store;
mod surface;
mod theme;
mod ui;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SizedSample;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Diagnostics::Debug::Beep;
use windows::Win32::System::Memory::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::*;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton as WMouse, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Icon as WinIcon, Window, WindowId, WindowLevel};

const OUT_RATE: u32 = 48_000;
const MAX_SECS: u64 = 300;
const CF_HDROP_FMT: u32 = 15;

static LEVEL: AtomicU32 = AtomicU32::new(0); // peak of the latest audio blocks, f32 bits

fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())).unwrap_or_default()
}

pub fn log(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(exe_dir().join("scribble.log")) {
        let t = unsafe { GetLocalTime() };
        let _ = writeln!(f, "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, msg);
    }
}

// ---------- config ----------
#[derive(Clone)]
struct Config {
    hotkey: String,
    output_dir: PathBuf,
    keep: store::Keep,
    keep_raw: store::Keep,
    clean: bool,
    show_window: bool,
    always_on_top: bool,
    theme: String,
    auto_stop: bool,
    midi: bool,
    mic: String,
}

fn default_out_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Documents").join("Scribble")
}

fn load_config() -> Config {
    let path = exe_dir().join("scribble.toml");
    if !path.exists() {
        let _ = std::fs::write(
            &path,
            "# Scribble settings (restart Scribble after editing)\r\n\
             hotkey = \"Ctrl+Alt+S\"\r\n\
             # Where recordings go. Empty = Documents\\Scribble\r\n\
             output_dir = ''\r\n\
             # How long to keep cleaned recordings: forever, 1d, 7d, 30d, last 10, last 20, last 50\r\n\
             keep = \"last 50\"\r\n\
             # Same for the untouched originals saved in the raw\\ subfolder (none = do not save them)\r\n\
             keep_raw = \"7d\"\r\n\
             # Automatic cleanup (rumble filter, noise removal, trim, volume)\r\n\
             clean = true\r\n\
             show_window = true\r\n\
             always_on_top = true\r\n\
             # auto (follow Windows), dark or light\r\n\
             theme = \"auto\"\r\n\
             # Stop recording by itself when you go quiet (also a switch in the window)\r\n\
             auto_stop = false\r\n\
             # Find the hummed notes and save a .mid file next to each take\r\n\
             midi = true\r\n\
             # Microphone by name (pick it in the window). Empty = the Windows default\r\n\
             mic = ''\r\n\
             # Short beeps when a take starts and when something goes wrong\r\n\
             sounds = true\r\n",
        );
    }
    let mut c = Config {
        hotkey: "Ctrl+Alt+S".into(),
        output_dir: default_out_dir(),
        keep: store::Keep::Count(50),
        keep_raw: store::Keep::Days(7),
        clean: true,
        show_window: true,
        always_on_top: true,
        theme: "auto".into(),
        auto_stop: false,
        midi: true,
        mic: String::new(),
    };
    if let Ok(txt) = std::fs::read_to_string(&path) {
        for line in txt.lines() {
            let line = line.trim();
            if line.starts_with('#') { continue; }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let val = if v.starts_with('\'') { v.trim_matches('\'').to_string() } else { v.trim_matches('"').replace("\\\\", "\\") };
            let b = |s: &str| s.eq_ignore_ascii_case("true");
            match k {
                "hotkey" => c.hotkey = val,
                "output_dir" => if !val.is_empty() { c.output_dir = PathBuf::from(val) },
                "keep" => c.keep = store::parse_keep(&val, c.keep),
                "keep_raw" => c.keep_raw = if val.eq_ignore_ascii_case("none") { store::Keep::Count(0) } else { store::parse_keep(&val, c.keep_raw) },
                "clean" => c.clean = b(&val),
                "show_window" => c.show_window = b(&val),
                "always_on_top" => c.always_on_top = b(&val),
                "theme" => c.theme = val.to_ascii_lowercase(),
                "auto_stop" => c.auto_stop = b(&val),
                "midi" => c.midi = b(&val),
                "mic" => c.mic = val,
                "sounds" => SOUNDS.store(b(&val), std::sync::atomic::Ordering::Relaxed),
                _ => {}
            }
        }
    }
    c
}

fn parse_hotkey(s: &str) -> Option<HotKey> {
    let mut mods = Modifiers::empty();
    let mut code = None;
    for part in s.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "ctrl" | "control" => mods |= Modifiers::CONTROL,
            "alt" => mods |= Modifiers::ALT,
            "shift" => mods |= Modifiers::SHIFT,
            "win" | "super" => mods |= Modifiers::SUPER,
            p if p.len() == 1 && p.as_bytes()[0].is_ascii_alphabetic() => code = format!("Key{}", p.to_ascii_uppercase()).parse::<Code>().ok(),
            p if p.len() == 1 && p.as_bytes()[0].is_ascii_digit() => code = format!("Digit{p}").parse::<Code>().ok(),
            p if p.starts_with('f') => code = p.to_ascii_uppercase().parse::<Code>().ok(),
            _ => {}
        }
    }
    code.map(|c| HotKey::new(if mods.is_empty() { None } else { Some(mods) }, c))
}

// ---------- audio ----------
struct Rec {
    stream: cpal::Stream,
    buf: Arc<Mutex<Vec<f32>>>,
    rate: u32,
    started: Instant,
}

fn build<T>(dev: &cpal::Device, cfg: &cpal::StreamConfig, buf: Arc<Mutex<Vec<f32>>>, cap: usize) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: cpal::FromSample<T>,
{
    let ch = cfg.channels as usize;
    dev.build_input_stream(
        cfg,
        move |data: &[T], _| {
            let mut b = buf.lock().unwrap();
            let mut peak = 0f32;
            for frame in data.chunks(ch) {
                if b.len() >= cap { break; }
                let s: f32 = frame.iter().map(|x| x.to_sample::<f32>()).sum::<f32>() / ch as f32;
                peak = peak.max(s.abs());
                b.push(s);
            }
            LEVEL.fetch_max(peak.to_bits(), Ordering::Relaxed);
        },
        |e| log(&format!("stream error: {e}")),
        None,
    )
    .map_err(|e| e.to_string())
}

/// `mic` is a device name from the picker; empty, or a mic that is gone, means the Windows default.
fn start_rec(mic: &str) -> Result<Rec, String> {
    let host = cpal::default_host();
    let chosen = if mic.is_empty() {
        None
    } else {
        let d = host.input_devices().ok().and_then(|mut it| it.find(|d| d.name().map(|n| n == mic).unwrap_or(false)));
        if d.is_none() { log(&format!("mic '{mic}' not found, using the default")); }
        d
    };
    let dev = match chosen { Some(d) => d, None => host.default_input_device().ok_or("no default input device")? };
    let sc = dev.default_input_config().map_err(|e| e.to_string())?;
    let rate = sc.sample_rate().0;
    let fmt = sc.sample_format();
    let cfg: cpal::StreamConfig = sc.into();
    let buf = Arc::new(Mutex::new(Vec::with_capacity(rate as usize * 10)));
    let cap = rate as usize * MAX_SECS as usize;
    let stream = match fmt {
        cpal::SampleFormat::F32 => build::<f32>(&dev, &cfg, buf.clone(), cap)?,
        cpal::SampleFormat::I16 => build::<i16>(&dev, &cfg, buf.clone(), cap)?,
        cpal::SampleFormat::U16 => build::<u16>(&dev, &cfg, buf.clone(), cap)?,
        cpal::SampleFormat::I32 => build::<i32>(&dev, &cfg, buf.clone(), cap)?,
        other => return Err(format!("unsupported sample format {other:?}")),
    };
    stream.play().map_err(|e| e.to_string())?;
    Ok(Rec { stream, buf, rate, started: Instant::now() })
}

fn resample(inp: Vec<f32>, from: u32) -> Vec<f32> {
    if from == OUT_RATE || inp.is_empty() { return inp; }
    let ratio = from as f64 / OUT_RATE as f64;
    let n = (inp.len() as f64 / ratio) as usize;
    (0..n)
        .map(|i| {
            let p = i as f64 * ratio;
            let i0 = p as usize;
            let f = (p - i0 as f64) as f32;
            let a = inp[i0];
            let b = *inp.get(i0 + 1).unwrap_or(&a);
            a + (b - a) * f
        })
        .collect()
}

fn stamp_name() -> String {
    let t = unsafe { GetLocalTime() };
    format!("scribble_{:04}{:02}{:02}_{:02}{:02}{:02}.wav", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

fn write_wav(path: &Path, samples: &[f32]) -> Result<(), String> {
    if let Some(d) = path.parent() { std::fs::create_dir_all(d).map_err(|e| e.to_string())?; }
    let spec = hound::WavSpec { channels: 1, sample_rate: OUT_RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
    for s in samples { w.write_sample((s.clamp(-1.0, 1.0) * 32767.0) as i16).map_err(|e| e.to_string())?; }
    w.finalize().map_err(|e| e.to_string())
}

fn read_wav_mono(path: &str) -> Result<(Vec<f32>, u32), String> {
    let mut r = hound::WavReader::open(path).map_err(|e| e.to_string())?;
    let spec = r.spec();
    let ch = spec.channels as usize;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().filter_map(|s| s.ok()).collect(),
        hound::SampleFormat::Int => {
            let scale = (1i64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().filter_map(|s| s.ok()).map(|v| v as f32 / scale).collect()
        }
    };
    Ok((raw.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect(), spec.sample_rate))
}

// ---------- clipboard ----------
/// Puts the file on the clipboard as a file drop (CF_HDROP) with Preferred DropEffect = copy.
fn set_clipboard_file(path: &Path) -> Result<(), String> {
    let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain([0, 0]).collect();
    // DROPFILES: pFiles(u32=20), pt(i32,i32), fNC(i32), fWide(i32)
    let mut bytes: Vec<u8> = Vec::new();
    for v in [20u32, 0, 0, 0, 1] { bytes.extend_from_slice(&v.to_le_bytes()); }
    for u in &wide { bytes.extend_from_slice(&u.to_le_bytes()); }
    unsafe {
        let effect_fmt = RegisterClipboardFormatW(w!("Preferred DropEffect"));
        let mk = |data: &[u8]| -> Result<HANDLE, String> {
            let h = GlobalAlloc(GMEM_MOVEABLE, data.len()).map_err(|e| e.to_string())?;
            let p = GlobalLock(h) as *mut u8;
            if p.is_null() { return Err("GlobalLock failed".into()); }
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            let _ = GlobalUnlock(h);
            Ok(HANDLE(h.0))
        };
        let h_drop = mk(&bytes)?;
        let h_eff = mk(&1u32.to_le_bytes())?;
        let mut opened = false;
        for _ in 0..20 {
            if OpenClipboard(HWND::default()).is_ok() { opened = true; break; }
            std::thread::sleep(Duration::from_millis(50));
        }
        if !opened { return Err("OpenClipboard failed".into()); }
        let _ = EmptyClipboard();
        let r1 = SetClipboardData(CF_HDROP_FMT, h_drop);
        let r2 = SetClipboardData(effect_fmt, h_eff);
        let _ = CloseClipboard();
        r1.map_err(|e| e.to_string())?;
        r2.map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The `sounds` setting; off silences every beep.
static SOUNDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn beep(freq: u32, ms: u32) {
    if !SOUNDS.load(std::sync::atomic::Ordering::Relaxed) { return; }
    unsafe { let _ = Beep(freq, ms); } }

struct Settings { dir: PathBuf, keep: store::Keep, keep_raw: store::Keep, clean: bool, midi: bool }

fn settings(c: &Config) -> Settings {
    Settings { dir: c.output_dir.clone(), keep: c.keep, keep_raw: c.keep_raw, clean: c.clean, midi: c.midi }
}

/// A saved take.
struct Take {
    path: PathBuf,
    report: dsp::Report,
    melody: pitch::Melody,
    midi: Option<PathBuf>,
}

/// JSON fields describing the melody (shared by the save reply and the notes tool).
fn melody_json(m: &pitch::Melody, midi: Option<&Path>) -> serde_json::Value {
    serde_json::json!({
        "notes": m.notes.iter().map(|n| serde_json::json!({
            "note": pitch::name(n.midi), "midi": n.midi,
            "start": (n.start * 100.0).round() / 100.0, "seconds": (n.dur * 100.0).round() / 100.0,
        })).collect::<Vec<_>>(),
        "melody": m.text(),
        "bpm": m.bpm,
        "midi": midi.map(|p| p.to_string_lossy().to_string()),
    })
}

/// Notes in any WAV file (the MCP notes tool and `--notes`). Writes a MIDI file only to `out`.
pub(crate) fn notes_for(wav: &Path, out: Option<PathBuf>) -> Result<serde_json::Value, String> {
    let (x, sr) = read_wav_mono(&wav.to_string_lossy())?;
    let m = pitch::analyze(&resample(x, sr), OUT_RATE);
    let mut midi = out;
    if let Some(p) = &midi {
        if m.notes.is_empty() { midi = None; } else { std::fs::write(p, pitch::midi_bytes(&m)).map_err(|e| e.to_string())?; }
    } else {
        midi = Some(wav.with_extension("mid")).filter(|p| p.exists());
    }
    let mut v = melody_json(&m, midi.as_deref());
    v["ok"] = true.into();
    v["path"] = wav.to_string_lossy().to_string().into();
    Ok(v)
}

/// Cleans up, writes the WAV(s) and MIDI, prunes old files, sets the clipboard.
fn finish(st: &Settings, raw: Vec<f32>) -> Result<Take, String> {
    // a double-tap of the hotkey records nothing useful: don't litter the folder or the clipboard
    if raw.len() < OUT_RATE as usize / 4 { return Err("Too short (under a quarter second)".into()); }
    // names have one-second resolution: never overwrite a take from the same second
    let mut name = stamp_name();
    for _ in 0..12 {
        if !st.dir.join(&name).exists() { break; }
        std::thread::sleep(Duration::from_millis(100));
        name = stamp_name();
    }
    // the untouched original goes first, so the cleanup can then work on the buffer in place
    if st.clean && !matches!(st.keep_raw, store::Keep::Count(0)) {
        let raw_dir = st.dir.join("raw");
        let _ = write_wav(&raw_dir.join(&name), &raw);
        store::prune(&raw_dir, st.keep_raw);
    }
    let (clean, report) = if st.clean {
        dsp::clean(raw, OUT_RATE)
    } else {
        let secs = raw.len() as f32 / OUT_RATE as f32;
        (raw, dsp::Report { verdict: dsp::Verdict::Good, snr_db: 0.0, voice_db: 0.0, gain_db: 0.0, secs })
    };
    let path = st.dir.join(&name);
    write_wav(&path, &clean)?;
    let melody = if st.midi { pitch::analyze(&clean, OUT_RATE) } else { pitch::Melody::default() };
    let midi = if melody.notes.is_empty() {
        None
    } else {
        let mp = path.with_extension("mid");
        std::fs::write(&mp, pitch::midi_bytes(&melody)).ok().map(|_| mp)
    };
    store::prune(&st.dir, st.keep);
    store::update_index(&st.dir, &format!("{} | {:.1}s | {} | {}", name, report.secs, report.text(), melody.names()));
    set_clipboard_file(&path)?;
    Ok(Take { path, report, melody, midi })
}

// ---------- app ----------
enum UserEvent {
    Hotkey(bool), // true = pressed, false = released
    Tray(TrayIconEvent),
    Menu(MenuEvent),
    Cmd(serde_json::Value, std::sync::mpsc::Sender<serde_json::Value>),
    Saved(Result<Take, String>, bool, bool),
}

enum Status {
    Idle,
    Cleaning,
    Done { title: String, detail: String, warn: bool },
}

/// Stop-when-quiet settings for one take.
struct Auto {
    silence: f32,
    wait: f32,
    max: f32,
    paste: bool,
    hist: [u32; 100], // 1 dB bins of block peaks, -100..0 dBFS
    n: u32,
    run: u32,
    last_voice: Option<Instant>,
}

impl Auto {
    fn new(silence: f32, wait: f32, max: f32, paste: bool) -> Self {
        Auto { silence, wait, max, paste, hist: [0; 100], n: 0, run: 0, last_voice: None }
    }

    /// Adds one 50 ms peak; returns true while the speaker is heard.
    fn feed(&mut self, peak: f32) -> bool {
        let bin = (20.0 * peak.max(1e-5).log10() + 100.0).clamp(0.0, 99.0) as usize;
        self.hist[bin] += 1;
        self.n += 1;
        // room-noise floor = 20th percentile of all peaks so far; voice must clear 3x (+9.5 dB)
        let (mut acc, mut floor_bin) = (0, 0);
        for (i, c) in self.hist.iter().enumerate() {
            acc += c;
            if acc * 5 >= self.n { floor_bin = i; break; }
        }
        let floor = 10f32.powf((floor_bin as f32 + 1.0 - 100.0) / 20.0);
        let voiced = peak > (floor * 3.0).clamp(0.02, 0.06);
        if voiced { self.run += 1; if self.run >= 3 { self.last_voice = Some(Instant::now()); } } else { self.run = 0; }
        voiced
    }
}

struct App {
    cfg: Config,
    pal: theme::Palette,
    font: fontdue::Font,
    window: Option<Arc<Window>>,
    surface: Option<surface::Surface>,
    pm: Option<tiny_skia::Pixmap>,
    rec: Option<Rec>,
    status: Status,
    level: f32,
    hold: f32,
    hold_age: u32,
    last_tick: Instant,
    hover: Option<ui::Hit>,
    tray: Option<TrayIcon>,
    ids: Option<[MenuId; 4]>,
    win_icons: (WinIcon, WinIcon),
    tray_icons: (tray_icon::Icon, tray_icon::Icon),
    hotkey_ok: bool,
    auto_ui: bool,
    auto: Option<Auto>,
    pending: Vec<std::sync::mpsc::Sender<serde_json::Value>>,
    proxy: EventLoopProxy<UserEvent>,
    saving: bool,
    quit_after_save: bool,
    glyphs: ui::Glyphs,
    wheel: f32,
    entries: Vec<list::Entry>,
    scroll: usize,
    playing: Option<(String, Instant)>,
    mouse: (f32, f32),
    left_down: bool,
    press: Option<(ui::Hit, (f32, f32))>,
    /// When the hotkey went down, and whether that press started the take (hold-to-talk)
    key_down: Option<(Instant, bool)>,
    /// Items of the open settings menu: (id, mic name; empty = Windows default), and the startup switch
    mic_ids: Vec<(MenuId, String)>,
    startup_id: Option<MenuId>,
}

/// Holding the hotkey longer than this records only while held; a quick tap toggles.
const HOLD_SECS: f32 = 0.45;

/// Recording variant of an icon: a red dot with a white ring in the lower-right corner.
fn with_badge(rgba: &[u8], n: u32) -> Vec<u8> {
    let mut out = rgba.to_vec();
    let nf = n as f32;
    let r = nf * 0.22;
    let (cx, cy) = (nf - r - nf * 0.03, nf - r - nf * 0.03);
    let ring = r + nf * 0.04;
    for y in 0..n {
        for x in 0..n {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let (col, edge) = if d <= r { ([235u8, 52, 70], r) } else if d <= ring { ([255, 255, 255], ring) } else { continue };
            let a = (edge - d + 0.5).clamp(0.0, 1.0); // soft edge
            let i = ((y * n + x) * 4) as usize;
            for c in 0..3 { out[i + c] = (col[c] as f32 * a + out[i + c] as f32 * (1.0 - a)) as u8; }
            out[i + 3] = out[i + 3].max((a * 255.0) as u8);
        }
    }
    out
}

fn icons<T>(bytes: &[u8], n: u32, make: impl Fn(Vec<u8>, u32) -> T) -> (T, T) {
    (make(bytes.to_vec(), n), make(with_badge(bytes, n), n))
}

fn beep_async(freq: u32, ms: u32, times: u32) {
    std::thread::spawn(move || for i in 0..times {
        if i > 0 { std::thread::sleep(Duration::from_millis(40)); }
        beep(freq, ms);
    });
}

fn send_ctrl_v() {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let key = |vk: VIRTUAL_KEY, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
    };
    let seq = [key(VK_CONTROL, false), key(VIRTUAL_KEY(0x56), false), key(VIRTUAL_KEY(0x56), true), key(VK_CONTROL, true)];
    unsafe { SendInput(&seq, std::mem::size_of::<INPUT>() as i32); }
}

fn play_file(path: Option<&Path>) {
    use windows::Win32::Media::Audio::*;
    unsafe {
        match path {
            Some(p) => {
                let w: Vec<u16> = p.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
                let _ = PlaySoundW(PCWSTR(w.as_ptr()), None, SND_FILENAME | SND_ASYNC);
            }
            None => { let _ = PlaySoundW(PCWSTR::null(), None, SND_PURGE); }
        }
    }
}

fn drag_file(path: &Path) -> Result<bool, String> {
    use windows::Win32::System::Com::IDataObject;
    use windows::Win32::System::Ole::{OleInitialize, DROPEFFECT_COPY, DROPEFFECT_NONE};
    use windows::Win32::UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop};
    let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    unsafe {
        let _ = OleInitialize(None);
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).map_err(|e| e.to_string())?;
        let data: IDataObject = item.BindToHandler(None, &BHID_DataObject).map_err(|e| e.to_string())?;
        let effect = SHDoDragDrop(None, &data, None, DROPEFFECT_COPY).map_err(|e| e.to_string())?;
        Ok(effect != DROPEFFECT_NONE)
    }
}

fn short_verdict(v: &str) -> String {
    let end = v.find(" (").or_else(|| v.find(':')).unwrap_or(v.len());
    v[..end].to_string()
}

impl App {
    fn new(cfg: Config, hotkey_ok: bool, proxy: EventLoopProxy<UserEvent>) -> Self {
        let dark = match cfg.theme.as_str() { "dark" => true, "light" => false, _ => theme::system_dark() };
        let entries = list::load(&cfg.output_dir);
        App {
            pal: theme::palette(dark),
            font: ui::load_font(),
            window: None,
            surface: None,
            pm: None,
            rec: None,
            status: Status::Idle,
            level: 0.0,
            hold: 0.0,
            hold_age: 0,
            last_tick: Instant::now(),
            hover: None,
            tray: None,
            ids: None,
            win_icons: icons(include_bytes!("../assets/icon_idle.rgba"), 64, |b, n| WinIcon::from_rgba(b, n, n).expect("icon")),
            tray_icons: icons(include_bytes!("../assets/tray_idle.rgba"), 32, |b, n| tray_icon::Icon::from_rgba(b, n, n).expect("tray icon")),
            hotkey_ok,
            auto_ui: cfg.auto_stop,
            auto: None,
            pending: Vec::new(),
            proxy,
            saving: false,
            quit_after_save: false,
            glyphs: ui::Glyphs::default(),
            wheel: 0.0,
            entries,
            scroll: 0,
            playing: None,
            mouse: (0.0, 0.0),
            left_down: false,
            press: None,
            key_down: None,
            mic_ids: Vec::new(),
            startup_id: None,
            cfg,
        }
    }

    fn redraw(&self) { if let Some(w) = &self.window { w.request_redraw(); } }

    fn refresh_list(&mut self) {
        self.entries = list::load(&self.cfg.output_dir);
        let max = self.entries.len().saturating_sub(ui::ROWS_VIS);
        if self.scroll > max { self.scroll = max; }
    }

    fn set_recording_icons(&self, recording: bool) {
        if let Some(w) = &self.window { w.set_window_icon(Some(if recording { self.win_icons.1.clone() } else { self.win_icons.0.clone() })); }
        if let Some(t) = &self.tray {
            let _ = t.set_icon(Some(if recording { self.tray_icons.1.clone() } else { self.tray_icons.0.clone() }));
            let _ = t.set_tooltip(Some(if recording { "Scribble: RECORDING" } else { "Scribble: idle" }));
        }
    }

    fn toggle(&mut self) {
        if self.rec.is_some() {
            self.stop();
        } else if !self.saving {
            let a = if self.auto_ui { Some(Auto::new(2.0, 8.0, MAX_SECS as f32, false)) } else { None };
            self.start(a);
        }
    }

    /// Hotkey down: same as a tap. Remember whether this press started a take.
    fn key_pressed(&mut self) {
        if self.key_down.is_some() { return; } // auto-repeat
        let was = self.rec.is_some();
        self.toggle();
        self.key_down = Some((Instant::now(), !was && self.rec.is_some()));
    }

    /// Hotkey up: after a long press that started the take, stop (hold-to-talk).
    fn key_released(&mut self) {
        if let Some((t, started)) = self.key_down.take() {
            if started && self.rec.is_some() && t.elapsed().as_secs_f32() >= HOLD_SECS { self.stop(); }
        }
    }

    fn mic_label(&self) -> String {
        if self.cfg.mic.is_empty() { "Mic: default".into() } else { format!("Mic: {}", self.cfg.mic) }
    }

    /// The small settings menu under the mic button: pick a microphone, start with Windows.
    fn settings_menu(&mut self) {
        use tray_icon::menu::{CheckMenuItem, ContextMenu};
        let Some(w) = &self.window else { return };
        let Ok(hwnd) = surface::hwnd(w) else { return };
        let menu = Menu::new();
        self.mic_ids.clear();
        let mut names = vec![String::new()];
        names.extend(prefs::input_devices());
        let mut seen_current = self.cfg.mic.is_empty();
        for n in &names {
            let label = if n.is_empty() { "Windows default microphone".to_string() } else { n.clone() };
            let on = *n == self.cfg.mic;
            seen_current |= on;
            let item = CheckMenuItem::new(label, true, on, None);
            let _ = menu.append(&item);
            self.mic_ids.push((item.id().clone(), n.clone()));
        }
        if !seen_current {
            let item = CheckMenuItem::new(format!("{} (not connected)", self.cfg.mic), false, true, None);
            let _ = menu.append(&item);
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
        let startup = CheckMenuItem::new("Start with Windows", true, prefs::startup_enabled(), None);
        let _ = menu.append(&startup);
        self.startup_id = Some(startup.id().clone());
        let b = ui::MIC_BTN;
        let s = w.scale_factor();
        let pos = winit::dpi::PhysicalPosition::new((b.0 as f64 * s) as i32, ((b.1 + b.3) as f64 * s) as i32);
        unsafe { menu.show_context_menu_for_hwnd(hwnd.0 as isize, Some(tray_icon::dpi::Position::Physical(tray_icon::dpi::PhysicalPosition::new(pos.x, pos.y)))); }
    }

    /// Handles a click in the settings menu; true if the id was one of its items.
    fn settings_pick(&mut self, id: &MenuId) -> bool {
        if let Some((_, name)) = self.mic_ids.iter().find(|(i, _)| i == id).cloned() {
            self.cfg.mic = name.clone();
            prefs::save("mic", &prefs::quote(&name));
            self.status = Status::Done {
                title: "Microphone set".into(),
                detail: if name.is_empty() { "Using the Windows default".into() } else { format!("Next take uses {name}") },
                warn: false,
            };
            self.redraw();
            return true;
        }
        if self.startup_id.as_ref() == Some(id) {
            let on = !prefs::startup_enabled();
            let r = prefs::set_startup(on);
            let (title, detail, warn) = match r {
                Ok(()) if on => ("Starts with Windows", "Scribble opens in the tray when you sign in".to_string(), false),
                Ok(()) => ("Won't start with Windows", "Removed from startup".to_string(), false),
                Err(e) => ("Startup not changed", e, true),
            };
            self.status = Status::Done { title: title.into(), detail, warn };
            self.redraw();
            return true;
        }
        false
    }

    fn start(&mut self, auto: Option<Auto>) {
        log("start");
        beep(880, 80); // before the stream opens so the mic doesn't hear it
        LEVEL.store(0, Ordering::Relaxed);
        match start_rec(&self.cfg.mic) {
            Ok(rec) => {
                self.rec = Some(rec);
                self.auto = auto;
                self.level = 0.0;
                self.hold = 0.0;
                self.set_recording_icons(true);
            }
            Err(e) => {
                log(&format!("start failed: {e}"));
                beep(200, 300);
                self.status = Status::Done { title: "Mic problem".into(), detail: e, warn: true };
            }
        }
        self.redraw();
    }

    /// Ends the take. Cleanup and saving run on a worker thread so the window stays live;
    /// `saved` finishes up and answers any waiting remote callers.
    fn stop(&mut self) {
        use serde_json::json;
        let Some(rec) = self.rec.take() else {
            // while the last take is still saving, its result answers this caller too
            if !self.saving { self.reply_all(json!({"ok": false, "error": "not recording"})); }
            return;
        };
        let auto = self.auto.take();
        drop(rec.stream);
        self.level = 0.0;
        self.hold = 0.0;
        beep_async(440, 80, 1);
        self.set_recording_icons(false);
        self.status = Status::Cleaning;
        self.saving = true;
        self.redraw();
        let samples = std::mem::take(&mut *rec.buf.lock().unwrap());
        let (st, proxy, rate) = (settings(&self.cfg), self.proxy.clone(), rec.rate);
        let paste = auto.as_ref().map(|a| a.paste).unwrap_or(false);
        let heard = auto.as_ref().map(|a| a.last_voice.is_some()).unwrap_or(true);
        std::thread::spawn(move || {
            let raw = resample(samples, rate);
            let r = finish(&st, raw);
            if paste && r.is_ok() {
                std::thread::sleep(Duration::from_millis(250));
                send_ctrl_v();
            }
            let _ = proxy.send_event(UserEvent::Saved(r, paste, heard));
        });
    }

    /// Quit, but never mid-take: a running take is saved first.
    fn quit(&mut self, el: &ActiveEventLoop) {
        if self.rec.is_some() { self.stop(); }
        if self.saving { self.quit_after_save = true; } else { el.exit(); }
    }

    fn reply_all(&mut self, v: serde_json::Value) {
        for tx in self.pending.drain(..) { let _ = tx.send(v.clone()); }
    }

    fn saved(&mut self, el: &ActiveEventLoop, r: Result<Take, String>, pasted: bool, heard: bool) {
        use serde_json::json;
        self.saving = false;
        let result = match r {
            Ok(Take { path: p, report, melody, midi }) => {
                log(&format!("saved {} | {}", p.display(), report.text()));
                self.status = Status::Done {
                    title: report.title().into(),
                    detail: if report.is_ok() { "Copied to clipboard".into() } else { report.hint().into() },
                    warn: !report.is_ok(),
                };
                if report.is_ok() { beep_async(660, 80, 1); } else { beep_async(220, 90, 3); }
                let mut v = json!({
                    "ok": true,
                    "path": p.to_string_lossy(),
                    "name": p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                    "seconds": (report.secs * 10.0).round() / 10.0,
                    "verdict": report.title(),
                    "detail": report.text(),
                    "snr_db": report.snr_db.round(),
                    "voice_db": report.voice_db.round(),
                    "clipboard": true,
                    "pasted": pasted,
                    "heard_voice": heard,
                });
                if let (Some(o), serde_json::Value::Object(m)) = (v.as_object_mut(), melody_json(&melody, midi.as_deref())) { o.extend(m); }
                v
            }
            Err(e) => {
                log(&format!("save failed: {e}"));
                self.status = Status::Done { title: "Not saved".into(), detail: e.clone(), warn: true };
                beep_async(200, 300, 1);
                json!({"ok": false, "error": e})
            }
        };
        self.refresh_list();
        self.scroll = 0;
        self.reply_all(result);
        self.redraw();
        if self.quit_after_save { el.exit(); }
    }

    fn open_folder(&self) {
        let _ = std::fs::create_dir_all(&self.cfg.output_dir);
        let _ = std::process::Command::new("explorer").arg(&self.cfg.output_dir).spawn();
    }

    fn show(&self) {
        if let Some(w) = &self.window {
            w.set_visible(true);
            w.set_minimized(false);
            w.focus_window();
        }
    }

    fn tick(&mut self) {
        let Some(rec) = &self.rec else { return };
        let elapsed = rec.started.elapsed();
        if elapsed.as_secs() >= MAX_SECS { self.stop(); return; }
        let peak = f32::from_bits(LEVEL.swap(0, Ordering::Relaxed));
        self.level = if peak > self.level { peak } else { self.level * 0.8 + peak * 0.2 };
        if peak >= self.hold { self.hold = peak; self.hold_age = 0; } else { self.hold_age += 1; if self.hold_age > 30 { self.hold *= 0.9; } }
        let mut stop_now = false;
        if let Some(a) = &mut self.auto {
            a.feed(peak);
            stop_now = match a.last_voice {
                Some(lv) => lv.elapsed().as_secs_f32() >= a.silence,
                None => elapsed.as_secs_f32() >= a.wait,
            } || elapsed.as_secs_f32() >= a.max;
        }
        if stop_now { self.stop(); return; }
        self.redraw();
    }

    fn rows(&self) -> Vec<ui::Row> {
        let t = unsafe { GetLocalTime() };
        let today = (t.wYear, t.wMonth as u8, t.wDay as u8);
        self.entries
            .iter()
            .skip(self.scroll)
            .take(ui::ROWS_VIS)
            .map(|e| ui::Row {
                title: list::when(e.stamp, today),
                sub: {
                    let mut s = list::dur(e.secs);
                    if !e.verdict.is_empty() { s += &format!("  ·  {}", short_verdict(&e.verdict)); }
                    match e.notes.split_whitespace().count() {
                        0 => {}
                        1 => s += "  ·  1 note",
                        n => s += &format!("  ·  {n} notes"),
                    }
                    s
                },
                good: e.good,
            })
            .collect()
    }

    fn draw(&mut self) {
        let (Some(window), Some(_)) = (self.window.clone(), self.surface.as_ref()) else { return };
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 { return; }
        if self.pm.as_ref().map(|p| (p.width(), p.height())) != Some((size.width, size.height)) {
            self.pm = tiny_skia::Pixmap::new(size.width, size.height);
        }
        let rows = self.rows();
        let playing_row = self.playing.as_ref().and_then(|(n, _)| {
            self.entries.iter().skip(self.scroll).take(ui::ROWS_VIS).position(|e| &e.name == n)
        });
        let mic = self.mic_label();
        let Some(pm) = self.pm.as_mut() else { return };
        let recording = self.rec.is_some();
        let secs = self.rec.as_ref().map(|r| r.started.elapsed().as_secs()).unwrap_or(0);
        let rec_title = format!("Recording  {}:{:02}", secs / 60, secs % 60);
        let held = self.key_down.map(|(t, started)| started && t.elapsed().as_secs_f32() >= HOLD_SECS).unwrap_or(false);
        let stop_hint = if held {
            "Let go of the keys to stop".to_string()
        } else if self.auto.is_some() {
            "Stops when you go quiet".to_string()
        } else {
            format!("{} or click to stop", self.cfg.hotkey)
        };
        let idle_hint = if self.hotkey_ok { format!("Tap or hold {} anywhere", self.cfg.hotkey) } else { "Hotkey busy: use the button".to_string() };
        let (title, detail, warn): (&str, &str, bool) = if recording {
            (&rec_title, &stop_hint, false)
        } else {
            match &self.status {
                Status::Idle => ("Ready", &idle_hint, false),
                Status::Cleaning => ("Cleaning up...", "Removing noise and trimming", false),
                Status::Done { title, detail, warn } => (title, detail, *warn),
            }
        };
        let view = ui::View {
            recording,
            title,
            detail,
            warn,
            level: self.level,
            hold: self.hold,
            hover: self.hover,
            meter_hint: if recording { "Aim for the middle, avoid the red end" } else { "Level meter (live while recording)" },
            auto_stop: self.auto_ui,
            mic: &mic,
            rows: &rows,
            total: self.entries.len(),
            scroll: self.scroll,
            playing: playing_row,
        };
        ui::draw(pm, window.scale_factor() as f32, &self.font, &mut self.glyphs, &self.pal, &view);
        if let Some(surface) = self.surface.as_mut() {
            if let Err(e) = surface.present(pm) { log(&format!("present failed: {e}")); }
        }
    }

    /// The entry in a visible row, if its file still exists (otherwise the list is refreshed).
    fn entry_at(&mut self, visible: usize) -> Option<list::Entry> {
        let e = self.entries.get(self.scroll + visible)?.clone();
        if e.path.exists() { return Some(e); }
        self.refresh_list();
        self.status = Status::Done { title: "File is gone".into(), detail: format!("{} was moved or deleted", e.name), warn: true };
        self.redraw();
        None
    }

    fn copy_entry(&mut self, visible: usize) {
        let Some(e) = self.entry_at(visible) else { return };
        self.status = match set_clipboard_file(&e.path) {
            Ok(()) => Status::Done { title: "Copied".into(), detail: format!("{}  (paste with Ctrl+V)", e.name), warn: false },
            Err(err) => Status::Done { title: "Copy failed".into(), detail: err, warn: true },
        };
    }

    fn toggle_play(&mut self, visible: usize) {
        let Some(e) = self.entry_at(visible) else { return };
        let now_playing = self.playing.as_ref().map(|(n, until)| n == &e.name && Instant::now() < *until).unwrap_or(false);
        if now_playing {
            play_file(None);
            self.playing = None;
        } else {
            play_file(Some(&e.path));
            self.playing = Some((e.name, Instant::now() + Duration::from_secs_f32(e.secs + 0.3)));
        }
    }

    fn start_drag(&mut self, visible: usize) {
        let Some(e) = self.entry_at(visible) else { return };
        self.press = None;
        self.left_down = false;
        let r = drag_file(&e.path);
        log(&format!("drag {} -> {:?}", e.name, r));
        self.hover = None;
        self.redraw();
    }

    fn command(&mut self, req: serde_json::Value, tx: std::sync::mpsc::Sender<serde_json::Value>) {
        use serde_json::json;
        let cmd = req["cmd"].as_str().unwrap_or("").to_string();
        let num = |k: &str, d: f64, lo: f64, hi: f64| req[k].as_f64().unwrap_or(d).clamp(lo, hi) as f32;
        match cmd.as_str() {
            "status" => {
                let _ = tx.send(json!({
                    "ok": true,
                    "recording": self.rec.is_some(),
                    "seconds": self.rec.as_ref().map(|r| r.started.elapsed().as_secs_f32()).unwrap_or(0.0),
                    "level": self.level,
                    "hotkey": if self.hotkey_ok { self.cfg.hotkey.clone() } else { String::new() },
                    "output_dir": self.cfg.output_dir.to_string_lossy(),
                    "scribbles": self.entries.len(),
                }));
            }
            "start" | "record" => {
                if self.rec.is_some() || self.saving {
                    let _ = tx.send(json!({"ok": false, "error": if self.saving { "still saving the last take" } else { "already recording" }}));
                    return;
                }
                let auto = if cmd == "record" || req["auto_stop"].as_bool() == Some(true) {
                    Some(Auto::new(
                        num("silence_seconds", 2.5, 0.8, 10.0),
                        num("wait_seconds", 10.0, 2.0, 60.0),
                        num("max_seconds", 120.0, 5.0, MAX_SECS as f64),
                        req["paste"].as_bool() == Some(true),
                    ))
                } else {
                    None
                };
                self.start(auto);
                if self.rec.is_none() {
                    let detail = match &self.status { Status::Done { detail, .. } => detail.clone(), _ => "could not start".into() };
                    let _ = tx.send(json!({"ok": false, "error": format!("microphone problem: {detail}")}));
                } else if cmd == "record" {
                    self.pending.push(tx); // answered when the take ends
                } else {
                    let _ = tx.send(json!({"ok": true, "recording": true}));
                }
            }
            "stop" => { self.pending.push(tx); self.stop(); }
            "show" => { self.show(); let _ = tx.send(json!({"ok": true})); }
            "list" => {
                self.refresh_list();
                let n = req["count"].as_u64().unwrap_or(10).min(100) as usize;
                let items: Vec<_> = self.entries.iter().take(n).map(|e| json!({
                    "path": e.path.to_string_lossy(),
                    "name": e.name,
                    "seconds": (e.secs * 10.0).round() / 10.0,
                    "recorded": format!("{:04}-{:02}-{:02} {:02}:{:02}", e.stamp.0, e.stamp.1, e.stamp.2, e.stamp.3, e.stamp.4),
                    "verdict": e.verdict,
                    "notes": e.notes,
                    "midi": Some(e.path.with_extension("mid")).filter(|p| p.exists()).map(|p| p.to_string_lossy().to_string()),
                })).collect();
                let _ = tx.send(json!({"ok": true, "scribbles": items, "output_dir": self.cfg.output_dir.to_string_lossy()}));
                self.redraw();
            }
            _ => { let _ = tx.send(json!({"ok": false, "error": format!("unknown command '{cmd}'")})); }
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() { return; }
        let mut attrs = Window::default_attributes()
            .with_title("Scribble")
            .with_inner_size(LogicalSize::new(ui::W as f64, ui::H as f64))
            .with_resizable(false)
            .with_transparent(true)
            .with_visible(false)
            .with_window_icon(Some(self.win_icons.0.clone()));
        if self.cfg.always_on_top { attrs = attrs.with_window_level(WindowLevel::AlwaysOnTop); }
        let window = Arc::new(el.create_window(attrs).expect("window"));
        surface::style_window(&window, self.pal.dark, self.pal.base, self.pal.text);
        self.surface = surface::Surface::new(window.clone(), self.pal.base).ok();
        if self.cfg.show_window { window.set_visible(true); }
        self.window = Some(window);

        // tray icon and menu
        let toggle = MenuItem::new("Start / stop recording", true, None);
        let open = MenuItem::new("Open Scribble", true, None);
        let folder = MenuItem::new("Open folder", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::new();
        let _ = menu.append_items(&[&toggle, &open, &folder, &PredefinedMenuItem::separator(), &quit]);
        self.ids = Some([toggle.id().clone(), open.id().clone(), folder.id().clone(), quit.id().clone()]);
        self.tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Scribble: idle")
            .with_icon(self.tray_icons.0.clone())
            .build()
            .ok();
        self.redraw();
    }

    fn user_event(&mut self, el: &ActiveEventLoop, ev: UserEvent) {
        match ev {
            UserEvent::Hotkey(true) => self.key_pressed(),
            UserEvent::Hotkey(false) => self.key_released(),
            UserEvent::Cmd(req, tx) => self.command(req, tx),
            UserEvent::Saved(r, pasted, heard) => self.saved(el, r, pasted, heard),
            UserEvent::Tray(TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }) => self.show(),
            UserEvent::Tray(_) => {}
            UserEvent::Menu(e) => {
                if let Some(ids) = &self.ids {
                    if e.id == ids[0] { self.toggle(); }
                    else if e.id == ids[1] { self.show(); }
                    else if e.id == ids[2] { self.open_folder(); }
                    else if e.id == ids[3] { self.quit(el); }
                    else { self.settings_pick(&e.id); }
                } else {
                    self.settings_pick(&e.id);
                }
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, ev: WindowEvent) {
        match ev {
            WindowEvent::CloseRequested => { if let Some(w) = &self.window { w.set_minimized(true); } }
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.redraw(),
            WindowEvent::Focused(true) => { self.refresh_list(); self.redraw(); }
            WindowEvent::CursorLeft { .. } => { if self.hover.take().is_some() { self.redraw(); } }
            WindowEvent::CursorMoved { position, .. } => {
                let s = self.window.as_ref().map(|w| w.scale_factor()).unwrap_or(1.0);
                let (x, y) = ((position.x / s) as f32, (position.y / s) as f32);
                self.mouse = (x, y);
                let hit = ui::hit_test(x, y);
                if hit != self.hover { self.hover = hit; self.redraw(); }
                if self.left_down {
                    if let Some((ui::Hit::Row(i), (px, py))) = self.press {
                        if (x - px).abs() + (y - py).abs() > 8.0 { self.start_drag(i); }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.mouse.0 > ui::LW {
                    let dy = match delta {
                        winit::event::MouseScrollDelta::LineDelta(_, y) => y,
                        winit::event::MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                    };
                    let max = self.entries.len().saturating_sub(ui::ROWS_VIS) as i64;
                    self.wheel += dy; // trackpads send fractions of a line
                    let steps = self.wheel.trunc();
                    self.wheel -= steps;
                    let next = (self.scroll as i64 - steps.clamp(-3.0, 3.0) as i64).clamp(0, max);
                    if next as usize != self.scroll { self.scroll = next as usize; self.redraw(); }
                }
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: WMouse::Left, .. } => {
                self.left_down = true;
                // hit-test here too: after a popup menu closes there is no hover until the mouse moves
                self.hover = ui::hit_test(self.mouse.0, self.mouse.1);
                match self.hover {
                    Some(ui::Hit::Record) => self.toggle(),
                    Some(ui::Hit::Folder) => self.open_folder(),
                    Some(ui::Hit::Quit) => self.quit(el),
                    Some(ui::Hit::Auto) => {
                        self.auto_ui = !self.auto_ui;
                        prefs::save("auto_stop", if self.auto_ui { "true" } else { "false" });
                        self.redraw();
                    }
                    Some(ui::Hit::Mic) => self.press = Some((ui::Hit::Mic, self.mouse)),
                    Some(h @ (ui::Hit::Row(_) | ui::Hit::Play(_))) => self.press = Some((h, self.mouse)),
                    None => {}
                }
            }
            WindowEvent::MouseInput { state: ElementState::Released, button: WMouse::Left, .. } => {
                self.left_down = false;
                if let Some((h, _)) = self.press.take() {
                    if self.hover == Some(h) {
                        match h {
                            ui::Hit::Row(i) => self.copy_entry(i),
                            ui::Hit::Play(i) => self.toggle_play(i),
                            ui::Hit::Mic => self.settings_menu(),
                            _ => {}
                        }
                        self.redraw();
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if let Some((_, until)) = &self.playing {
            if Instant::now() >= *until { self.playing = None; self.redraw(); }
        }
        if self.rec.is_some() {
            if self.last_tick.elapsed() >= Duration::from_millis(50) {
                self.last_tick = Instant::now();
                self.tick();
            }
            el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50)));
        } else if let Some((_, until)) = &self.playing {
            el.set_control_flow(ControlFlow::WaitUntil(*until));
        } else {
            el.set_control_flow(ControlFlow::Wait);
        }
    }
}

fn print_out(s: &str) {
    println!("{s}");
    log(s);
}

fn main() {
    std::panic::set_hook(Box::new(|info| log(&format!("panic: {info}"))));
    let args: Vec<String> = std::env::args().collect();
    let flag =|name: &str| args.iter().position(|a| a == name);
    // MCP stdio server: scribble.exe --mcp (forwards to the running Scribble, starting it if needed)
    if flag("--mcp").is_some() {
        ctl::run_mcp();
        return;
    }
    if flag("--test").is_some() || flag("--process").is_some() || flag("--call").is_some() || flag("--notes").is_some() {
        unsafe { let _ = AttachConsole(ATTACH_PARENT_PROCESS); }
    }
    // scribble.exe --preview out.png [dark|light] [recording]: draw the window offscreen, for docs and checks
    if let Some(i) = flag("--preview") {
        let Some(out) = args.get(i + 1) else { return };
        let dark = args.iter().any(|a| a == "dark");
        let recording = args.iter().any(|a| a == "recording");
        let pal = theme::palette(dark);
        let scale = 1.5;
        let (w, h) = ((ui::W * scale) as u32, (ui::H * scale) as u32);
        let mut pm = tiny_skia::Pixmap::new(w, h).expect("pixmap");
        let rows: Vec<ui::Row> = [("scribble_20261129_182422.wav", "6.2s · Good · 9 notes", true), ("scribble_20261129_182352.wav", "4.8s · Good · 6 notes", true), ("scribble_20261129_181907.wav", "3.1s · A bit noisy · 4 notes", false)]
            .iter().map(|(t, s, g)| ui::Row { title: t.to_string(), sub: s.to_string(), good: Some(*g) }).collect();
        let view = ui::View {
            recording,
            title: if recording { "Recording  0:04" } else { "Good take" },
            detail: if recording { "Tap Ctrl+Alt+S again to stop" } else { "Copied to clipboard · 9 notes" },
            warn: false,
            level: if recording { 0.55 } else { 0.0 },
            hold: if recording { 0.62 } else { 0.0 },
            hover: None,
            meter_hint: if recording { "Aim for the middle, avoid the red end" } else { "Level meter (live while recording)" },
            auto_stop: false,
            mic: "Mic: default",
            rows: &rows,
            total: rows.len(),
            scroll: 0,
            playing: None,
        };
        ui::draw(&mut pm, scale, &ui::load_font(), &mut ui::Glyphs::default(), &pal, &view);
        let mut bg = tiny_skia::Pixmap::new(w, h).expect("pixmap");
        bg.fill(if dark { tiny_skia::Color::from_rgba8(32, 32, 32, 255) } else { tiny_skia::Color::from_rgba8(228, 228, 228, 255) });
        bg.draw_pixmap(0, 0, pm.as_ref(), &tiny_skia::PixmapPaint::default(), tiny_skia::Transform::identity(), None);
        if let Err(e) = bg.save_png(out) { eprintln!("{e}"); }
        return;
    }
    // scribble.exe --notes in.wav [out.mid]: find the notes in any WAV
    if let Some(i) = flag("--notes") {
        let Some(inp) = args.get(i + 1) else { return };
        match notes_for(Path::new(inp), args.get(i + 2).map(PathBuf::from)) {
            Ok(v) => println!("{v}"),
            Err(e) => println!("error: {e}"),
        }
        return;
    }
    // scribble.exe --call '{"cmd":"status"}': talk to the running Scribble from a shell
    if let Some(i) = flag("--call") {
        let req = args.get(i + 1).and_then(|s| serde_json::from_str(s).ok()).unwrap_or(serde_json::json!({"cmd": "status"}));
        match ctl::call(&req) {
            Ok(v) => println!("{v}"),
            Err(e) => println!("error: {e}"),
        }
        return;
    }
    // offline check of the cleanup: scribble --process in.wav out.wav
    if let Some(i) = flag("--process") {
        let (Some(inp), Some(out)) = (args.get(i + 1), args.get(i + 2)) else { return };
        match read_wav_mono(inp) {
            Ok((x, sr)) => {
                let (y, rep) = dsp::clean(resample(x, sr), OUT_RATE);
                let _ = write_wav(Path::new(out), &y);
                print_out(&format!("{:?} snr={:.1}dB voice={:.1}dBFS gain={:.1}dB secs={:.2} | {}", rep.verdict, rep.snr_db, rep.voice_db, rep.gain_db, rep.secs, rep.text()));
            }
            Err(e) => print_out(&format!("read failed: {e}")),
        }
        return;
    }
    let cfg = load_config();
    prefs::refresh_startup();
    // headless path: scribble --test 3
    if let Some(i) = flag("--test") {
        let secs: u64 = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(3);
        match start_rec(&cfg.mic) {
            Ok(rec) => {
                std::thread::sleep(Duration::from_secs(secs));
                drop(rec.stream);
                let raw = resample(std::mem::take(&mut *rec.buf.lock().unwrap()), rec.rate);
                match finish(&settings(&cfg), raw) {
                    Ok(t) => print_out(&format!("OK {} | {} | {}", t.path.display(), t.report.text(), t.melody.text())),
                    Err(e) => print_out(&format!("FAIL {e}")),
                }
            }
            Err(e) => print_out(&format!("FAIL {e}")),
        }
        return;
    }

    // one instance only: a second launch just shows the first window
    unsafe {
        let _ = CreateMutexW(None, true, w!("ScribbleSingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // ask the running copy over the control pipe (a folder window can also be titled "Scribble")
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = ctl::call_with(&serde_json::json!({"cmd": "show"}), false);
            return;
        }
    }

    let event_loop = EventLoop::<UserEvent>::with_user_event().build().expect("event loop");
    let proxy = event_loop.create_proxy();

    // A busy hotkey is not fatal: the window, tray and remote control still work.
    let manager = GlobalHotKeyManager::new().ok();
    let hotkey_ok = match (parse_hotkey(&cfg.hotkey), &manager) {
        (Some(hk), Some(m)) => m.register(hk).is_ok(),
        _ => false,
    };
    if !hotkey_ok { log(&format!("hotkey '{}' unavailable (bad value or used by another program)", cfg.hotkey)); }
    let p = proxy.clone();
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        let _ = p.send_event(UserEvent::Hotkey(e.state == HotKeyState::Pressed));
    }));
    let p = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |e| { let _ = p.send_event(UserEvent::Tray(e)); }));
    let p = proxy.clone();
    MenuEvent::set_event_handler(Some(move |e| { let _ = p.send_event(UserEvent::Menu(e)); }));
    let p = proxy.clone();
    ctl::serve(move |req| {
        let (tx, rx) = std::sync::mpsc::channel();
        if p.send_event(UserEvent::Cmd(req, tx)).is_err() { return serde_json::json!({"ok": false, "error": "Scribble is shutting down"}); }
        rx.recv_timeout(Duration::from_secs(MAX_SECS + 60)).unwrap_or_else(|_| serde_json::json!({"ok": false, "error": "timed out"}))
    });

    log(&format!("running, hotkey {} ({}), out {}", cfg.hotkey, if hotkey_ok { "ok" } else { "unavailable" }, cfg.output_dir.display()));
    let mut app = App::new(cfg, hotkey_ok, proxy);
    let _ = event_loop.run_app(&mut app);
    drop(manager);
}
