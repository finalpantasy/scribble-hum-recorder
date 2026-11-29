#![windows_subsystem = "windows"]
//! Scribble: tray + hotkey mic recorder for humming ideas. Records, cleans up the audio,
//! writes a 48 kHz mono 16-bit WAV and puts the file on the clipboard. No network.

mod dsp;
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
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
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
             theme = \"auto\"\r\n",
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

fn start_rec() -> Result<Rec, String> {
    let host = cpal::default_host();
    let dev = host.default_input_device().ok_or("no default input device")?;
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

fn resample(inp: &[f32], from: u32) -> Vec<f32> {
    if from == OUT_RATE || inp.is_empty() { return inp.to_vec(); }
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

fn beep(freq: u32, ms: u32) { unsafe { let _ = Beep(freq, ms); } }

struct Settings { dir: PathBuf, keep: store::Keep, keep_raw: store::Keep, clean: bool }

fn settings(c: &Config) -> Settings {
    Settings { dir: c.output_dir.clone(), keep: c.keep, keep_raw: c.keep_raw, clean: c.clean }
}

/// Cleans up, writes the WAV(s), prunes old files, sets the clipboard.
fn finish(st: &Settings, raw: &[f32]) -> Result<(PathBuf, dsp::Report), String> {
    let name = stamp_name();
    let (clean, report) = if st.clean {
        dsp::clean(raw, OUT_RATE)
    } else {
        (raw.to_vec(), dsp::Report { verdict: dsp::Verdict::Good, snr_db: 0.0, voice_db: 0.0, gain_db: 0.0, secs: raw.len() as f32 / OUT_RATE as f32 })
    };
    let path = st.dir.join(&name);
    write_wav(&path, &clean)?;
    if st.clean && !matches!(st.keep_raw, store::Keep::Count(0)) {
        let raw_dir = st.dir.join("raw");
        let _ = write_wav(&raw_dir.join(&name), raw);
        store::prune(&raw_dir, st.keep_raw);
    }
    store::prune(&st.dir, st.keep);
    store::update_index(&st.dir, &format!("{} | {:.1}s | {}", name, report.secs, report.text()));
    set_clipboard_file(&path)?;
    Ok((path, report))
}

// ---------- app ----------
#[derive(Debug)]
enum UserEvent {
    Hotkey,
    Tray(TrayIconEvent),
    Menu(MenuEvent),
}

enum Status {
    Idle,
    Cleaning,
    Done { title: String, detail: String, warn: bool },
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
}

fn rgba_win(bytes: &[u8], n: u32) -> WinIcon { WinIcon::from_rgba(bytes.to_vec(), n, n).expect("icon") }
fn rgba_tray(bytes: &[u8], n: u32) -> tray_icon::Icon { tray_icon::Icon::from_rgba(bytes.to_vec(), n, n).expect("tray icon") }

impl App {
    fn new(cfg: Config) -> Self {
        let dark = match cfg.theme.as_str() { "dark" => true, "light" => false, _ => theme::system_dark() };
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
            win_icons: (rgba_win(include_bytes!("../assets/icon_idle.rgba"), 64), rgba_win(include_bytes!("../assets/icon_rec.rgba"), 64)),
            tray_icons: (rgba_tray(include_bytes!("../assets/tray_idle.rgba"), 32), rgba_tray(include_bytes!("../assets/tray_rec.rgba"), 32)),
            cfg,
        }
    }

    fn redraw(&self) { if let Some(w) = &self.window { w.request_redraw(); } }

    fn set_recording_icons(&self, recording: bool) {
        if let Some(w) = &self.window { w.set_window_icon(Some(if recording { self.win_icons.1.clone() } else { self.win_icons.0.clone() })); }
        if let Some(t) = &self.tray {
            let _ = t.set_icon(Some(if recording { self.tray_icons.1.clone() } else { self.tray_icons.0.clone() }));
            let _ = t.set_tooltip(Some(if recording { "Scribble: RECORDING" } else { "Scribble: idle" }));
        }
    }

    fn toggle(&mut self) {
        if self.rec.is_some() { self.stop(); } else { self.start(); }
    }

    fn start(&mut self) {
        log("start");
        beep(880, 80); // before the stream opens so the mic doesn't hear it
        LEVEL.store(0, Ordering::Relaxed);
        match start_rec() {
            Ok(rec) => {
                self.rec = Some(rec);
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

    fn stop(&mut self) {
        let Some(rec) = self.rec.take() else { return };
        drop(rec.stream);
        self.level = 0.0;
        self.hold = 0.0;
        beep(440, 80);
        self.set_recording_icons(false);
        self.status = Status::Cleaning;
        self.draw();
        let samples = rec.buf.lock().unwrap().clone();
        let raw = resample(&samples, rec.rate);
        match finish(&settings(&self.cfg), &raw) {
            Ok((p, report)) => {
                log(&format!("saved {} | {}", p.display(), report.text()));
                self.status = Status::Done {
                    title: report.title().into(),
                    detail: if report.is_ok() { "Copied to clipboard".into() } else { report.hint().into() },
                    warn: !report.is_ok(),
                };
                if report.is_ok() { beep(660, 80); } else { for _ in 0..3 { beep(220, 90); } }
            }
            Err(e) => {
                log(&format!("save failed: {e}"));
                self.status = Status::Done { title: "Save failed".into(), detail: e, warn: true };
                beep(200, 300);
            }
        }
        self.redraw();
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
        if rec.started.elapsed().as_secs() >= MAX_SECS { self.stop(); return; }
        let peak = f32::from_bits(LEVEL.swap(0, Ordering::Relaxed));
        self.level = if peak > self.level { peak } else { self.level * 0.8 + peak * 0.2 };
        if peak >= self.hold { self.hold = peak; self.hold_age = 0; } else { self.hold_age += 1; if self.hold_age > 30 { self.hold *= 0.9; } }
        self.redraw();
    }

    fn draw(&mut self) {
        let (Some(window), Some(surface)) = (self.window.clone(), self.surface.as_mut()) else { return };
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 { return; }
        if self.pm.as_ref().map(|p| (p.width(), p.height())) != Some((size.width, size.height)) {
            self.pm = tiny_skia::Pixmap::new(size.width, size.height);
        }
        let Some(pm) = self.pm.as_mut() else { return };
        let recording = self.rec.is_some();
        let secs = self.rec.as_ref().map(|r| r.started.elapsed().as_secs()).unwrap_or(0);
        let rec_title = format!("Recording  {}:{:02}", secs / 60, secs % 60);
        let stop_hint = format!("{} or click to stop", self.cfg.hotkey);
        let idle_hint = format!("Press {} anywhere", self.cfg.hotkey);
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
        };
        ui::draw(pm, window.scale_factor() as f32, &self.font, &self.pal, &view);
        if let Err(e) = surface.present(pm) { log(&format!("present failed: {e}")); }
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
            UserEvent::Hotkey => self.toggle(),
            UserEvent::Tray(TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }) => self.show(),
            UserEvent::Tray(_) => {}
            UserEvent::Menu(e) => {
                if let Some(ids) = &self.ids {
                    if e.id == ids[0] { self.toggle(); }
                    else if e.id == ids[1] { self.show(); }
                    else if e.id == ids[2] { self.open_folder(); }
                    else if e.id == ids[3] { el.exit(); }
                }
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, ev: WindowEvent) {
        match ev {
            WindowEvent::CloseRequested => { if let Some(w) = &self.window { w.set_minimized(true); } }
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.redraw(),
            WindowEvent::CursorLeft { .. } => { if self.hover.take().is_some() { self.redraw(); } }
            WindowEvent::CursorMoved { position, .. } => {
                let s = self.window.as_ref().map(|w| w.scale_factor()).unwrap_or(1.0);
                let hit = ui::hit_test((position.x / s) as f32, (position.y / s) as f32);
                if hit != self.hover { self.hover = hit; self.redraw(); }
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: WMouse::Left, .. } => match self.hover {
                Some(ui::Hit::Record) => self.toggle(),
                Some(ui::Hit::Folder) => self.open_folder(),
                Some(ui::Hit::Quit) => el.exit(),
                None => {}
            },
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.rec.is_some() {
            if self.last_tick.elapsed() >= Duration::from_millis(50) {
                self.last_tick = Instant::now();
                self.tick();
            }
            el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(50)));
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
    if flag("--test").is_some() || flag("--process").is_some() {
        unsafe { let _ = AttachConsole(ATTACH_PARENT_PROCESS); }
    }
    // offline check of the cleanup: scribble --process in.wav out.wav
    if let Some(i) = flag("--process") {
        let (Some(inp), Some(out)) = (args.get(i + 1), args.get(i + 2)) else { return };
        match read_wav_mono(inp) {
            Ok((x, sr)) => {
                let (y, rep) = dsp::clean(&resample(&x, sr), OUT_RATE);
                let _ = write_wav(Path::new(out), &y);
                print_out(&format!("{:?} snr={:.1}dB voice={:.1}dBFS gain={:.1}dB secs={:.2} | {}", rep.verdict, rep.snr_db, rep.voice_db, rep.gain_db, rep.secs, rep.text()));
            }
            Err(e) => print_out(&format!("read failed: {e}")),
        }
        return;
    }
    let cfg = load_config();
    // headless path: scribble --test 3
    if let Some(i) = flag("--test") {
        let secs: u64 = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(3);
        match start_rec() {
            Ok(rec) => {
                std::thread::sleep(Duration::from_secs(secs));
                drop(rec.stream);
                let raw = resample(&rec.buf.lock().unwrap().clone(), rec.rate);
                match finish(&settings(&cfg), &raw) {
                    Ok((p, r)) => print_out(&format!("OK {} | {}", p.display(), r.text())),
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
            if let Ok(h) = FindWindowW(PCWSTR::null(), w!("Scribble")) {
                let _ = ShowWindow(h, SW_RESTORE);
                let _ = SetForegroundWindow(h);
            }
            return;
        }
    }

    let event_loop = EventLoop::<UserEvent>::with_user_event().build().expect("event loop");
    let proxy = event_loop.create_proxy();

    let Some(hotkey) = parse_hotkey(&cfg.hotkey) else {
        log(&format!("bad hotkey '{}'", cfg.hotkey));
        return;
    };
    let manager = GlobalHotKeyManager::new().expect("hotkey manager");
    if manager.register(hotkey).is_err() {
        log("hotkey registration failed (key in use by another program)");
        let msg: Vec<u16> = format!("Scribble could not claim the hotkey {}: another program is using it.\nChange `hotkey` in scribble.toml (next to scribble.exe) and start Scribble again.\0", cfg.hotkey).encode_utf16().collect();
        unsafe { MessageBoxW(HWND::default(), PCWSTR(msg.as_ptr()), w!("Scribble"), MB_OK | MB_ICONWARNING); }
        return;
    }
    let p = proxy.clone();
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.state == HotKeyState::Pressed { let _ = p.send_event(UserEvent::Hotkey); }
    }));
    let p = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |e| { let _ = p.send_event(UserEvent::Tray(e)); }));
    let p = proxy;
    MenuEvent::set_event_handler(Some(move |e| { let _ = p.send_event(UserEvent::Menu(e)); }));

    log(&format!("running, hotkey {}, out {}", cfg.hotkey, cfg.output_dir.display()));
    let mut app = App::new(cfg);
    let _ = event_loop.run_app(&mut app);
    drop(manager);
}
