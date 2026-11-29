#![windows_subsystem = "windows"]
//! Scribble: tray + hotkey mic recorder for humming ideas. Records, cleans up the audio,
//! writes a 48 kHz mono 16-bit WAV and puts the file on the clipboard. No network.

mod dsp;
mod store;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SizedSample;
use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Diagnostics::Debug::Beep;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const OUT_RATE: u32 = 48_000;
const MAX_SECS: u64 = 300;
const WM_TRAY: u32 = WM_APP + 1;
const WM_SHOW_ME: u32 = WM_APP + 2;
const CF_HDROP_FMT: u32 = 15;
const CLIENT_W: i32 = 340;
const CLIENT_H: i32 = 230;

static LEVEL: AtomicU32 = AtomicU32::new(0); // peak of the latest audio blocks, f32 bits

struct Rec {
    stream: cpal::Stream,
    buf: Arc<Mutex<Vec<f32>>>,
    rate: u32,
    started: Instant,
}

struct Config {
    hotkey: String,
    output_dir: PathBuf,
    keep: store::Keep,
    keep_raw: store::Keep,
    clean: bool,
    show_window: bool,
    always_on_top: bool,
}

struct App {
    hwnd: HWND,
    rec: Option<Rec>,
    cfg: Config,
    icon_idle: HICON,
    icon_rec: HICON,
    status: String,
    status_ok: bool,
    level: f32,
    hold: f32,
    hold_age: u32,
}

thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }

fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())).unwrap_or_default()
}

fn log(msg: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(exe_dir().join("scribble.log")) {
        let t = unsafe { GetLocalTime() };
        let _ = writeln!(f, "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, msg);
    }
}

// ---------- config ----------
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
             always_on_top = true\r\n",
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
    };
    if let Ok(txt) = std::fs::read_to_string(&path) {
        for line in txt.lines() {
            let line = line.trim();
            if line.starts_with('#') { continue; }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let val = if v.starts_with('\'') {
                v.trim_matches('\'').to_string()
            } else {
                v.trim_matches('"').replace("\\\\", "\\")
            };
            let b = |s: &str| s.eq_ignore_ascii_case("true");
            match k {
                "hotkey" => c.hotkey = val,
                "output_dir" => if !val.is_empty() { c.output_dir = PathBuf::from(val) },
                "keep" => c.keep = store::parse_keep(&val, c.keep),
                "keep_raw" => c.keep_raw = if val.eq_ignore_ascii_case("none") { store::Keep::Count(0) } else { store::parse_keep(&val, c.keep_raw) },
                "clean" => c.clean = b(&val),
                "show_window" => c.show_window = b(&val),
                "always_on_top" => c.always_on_top = b(&val),
                _ => {}
            }
        }
    }
    c
}

fn parse_hotkey(s: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = MOD_NOREPEAT;
    let mut key = None;
    for part in s.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "super" => mods |= MOD_WIN,
            p if p.len() == 1 => {
                let ch = p.as_bytes()[0].to_ascii_uppercase();
                if ch.is_ascii_alphanumeric() { key = Some(ch as u32); }
            }
            p if p.starts_with('f') => {
                if let Ok(n) = p[1..].parse::<u32>() {
                    if (1..=24).contains(&n) { key = Some(0x70 + n - 1); }
                }
            }
            _ => {}
        }
    }
    key.map(|k| (mods, k))
}

// ---------- audio ----------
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
fn set_clipboard_file(hwnd: HWND, path: &Path) -> Result<(), String> {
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
            if OpenClipboard(Some(hwnd)).is_ok() { opened = true; break; }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if !opened { return Err("OpenClipboard failed".into()); }
        let _ = EmptyClipboard();
        let r1 = SetClipboardData(CF_HDROP_FMT, Some(h_drop));
        let r2 = SetClipboardData(effect_fmt, Some(h_eff));
        let _ = CloseClipboard();
        r1.map_err(|e| e.to_string())?;
        r2.map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ---------- icons / tray ----------
fn load_logo(size: i32) -> HICON {
    unsafe {
        let hi = GetModuleHandleW(None).map(|h| HINSTANCE(h.0)).unwrap_or_default();
        LoadImageW(Some(hi), PCWSTR(1 as *const u16), IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
            .map(|h| HICON(h.0))
            .unwrap_or_default()
    }
}

fn make_rec_icon() -> HICON {
    const N: usize = 32;
    let mut xor = vec![0u8; N * N * 4];
    for y in 0..N {
        for x in 0..N {
            let (dx, dy) = (x as f32 - 15.5, y as f32 - 15.5);
            let d2 = dx * dx + dy * dy;
            if d2 <= 15.0 * 15.0 {
                let i = (y * N + x) * 4;
                let px: [u8; 4] = if d2 <= 6.0 * 6.0 { [255, 255, 255, 255] } else { [70, 52, 235, 255] };
                xor[i..i + 4].copy_from_slice(&px);
            }
        }
    }
    let and = vec![0u8; N * N / 8];
    unsafe {
        let hi = GetModuleHandleW(None).map(|h| HINSTANCE(h.0)).unwrap_or_default();
        CreateIcon(Some(hi), N as i32, N as i32, 1, 32, and.as_ptr(), xor.as_ptr()).unwrap_or_default()
    }
}

fn tray(hwnd: HWND, msg: NOTIFY_ICON_MESSAGE, icon: HICON, tip: &str) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    for (i, c) in tip.encode_utf16().take(127).enumerate() { nid.szTip[i] = c; }
    unsafe { let _ = Shell_NotifyIconW(msg, &nid); }
}

fn beep(freq: u32, ms: u32) { unsafe { let _ = Beep(freq, ms); } }

fn set_icons(app: &App, recording: bool) {
    let icon = if recording { app.icon_rec } else { app.icon_idle };
    unsafe {
        let _ = SendMessageW(app.hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(icon.0 as isize)));
        let _ = SendMessageW(app.hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(icon.0 as isize)));
    }
    tray(app.hwnd, NIM_MODIFY, icon, if recording { "Scribble: RECORDING" } else { "Scribble: idle" });
}

fn redraw(hwnd: HWND) {
    unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
}

// ---------- control ----------
fn toggle() {
    let recording = APP.with(|a| a.borrow().as_ref().map(|a| a.rec.is_some()).unwrap_or(false));
    if recording { stop(); } else { start(); }
}

fn set_status(text: String, ok: bool) {
    APP.with(|a| {
        if let Some(app) = a.borrow_mut().as_mut() {
            app.status = text;
            app.status_ok = ok;
            redraw(app.hwnd);
        }
    });
}

fn start() {
    log("start");
    beep(880, 80); // before the stream opens so the mic doesn't hear it
    LEVEL.store(0, Ordering::Relaxed);
    match start_rec() {
        Ok(rec) => APP.with(|a| {
            if let Some(app) = a.borrow_mut().as_mut() {
                app.rec = Some(rec);
                app.status = "Recording...".into();
                app.status_ok = true;
                app.level = 0.0;
                app.hold = 0.0;
                set_icons(app, true);
                unsafe { SetTimer(Some(app.hwnd), 2, 50, None); }
                redraw(app.hwnd);
            }
        }),
        Err(e) => {
            log(&format!("start failed: {e}"));
            beep(200, 300);
            set_status(format!("Mic error: {e}"), false);
        }
    }
}

struct Settings { dir: PathBuf, keep: store::Keep, keep_raw: store::Keep, clean: bool }

/// Stops, cleans up, writes the WAV, sets the clipboard. Returns the path on success.
fn stop() -> Option<PathBuf> {
    let (rec, hwnd, st) = APP.with(|a| {
        let mut b = a.borrow_mut();
        let app = b.as_mut()?;
        let rec = app.rec.take()?;
        app.level = 0.0;
        app.hold = 0.0;
        set_icons(app, false);
        unsafe { let _ = KillTimer(Some(app.hwnd), 2); }
        Some((rec, app.hwnd, Settings { dir: app.cfg.output_dir.clone(), keep: app.cfg.keep, keep_raw: app.cfg.keep_raw, clean: app.cfg.clean }))
    })?;
    drop(rec.stream);
    beep(440, 80);
    set_status("Cleaning up...".into(), true);
    unsafe { let _ = UpdateWindow(hwnd); }
    let samples = rec.buf.lock().unwrap().clone();
    let raw = resample(&samples, rec.rate);
    match finish(hwnd, &st, &raw) {
        Ok((p, report)) => {
            log(&format!("saved {} | {}", p.display(), report.text()));
            set_status(report.text(), report.is_ok());
            if report.is_ok() { beep(660, 80); } else { for _ in 0..3 { beep(220, 90); } }
            Some(p)
        }
        Err(e) => {
            log(&format!("save failed: {e}"));
            set_status(format!("Save failed: {e}"), false);
            beep(200, 300);
            None
        }
    }
}

fn finish(hwnd: HWND, st: &Settings, raw: &[f32]) -> Result<(PathBuf, dsp::Report), String> {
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
    set_clipboard_file(hwnd, &path)?;
    Ok((path, report))
}

// ---------- window ----------
fn rgb(r: u8, g: u8, b: u8) -> COLORREF { COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16) }

unsafe fn font(h: i32, bold: bool) -> HFONT {
    CreateFontW(h, 0, 0, 0, if bold { 700 } else { 400 }, 0, 0, 0, FONT_CHARSET(0), FONT_OUTPUT_PRECISION(0), FONT_CLIP_PRECISION(0), CLEARTYPE_QUALITY, 0, w!("Segoe UI"))
}

unsafe fn text(dc: HDC, f: HFONT, color: COLORREF, s: &str, mut rc: RECT, flags: DRAW_TEXT_FORMAT) {
    let old = SelectObject(dc, HGDIOBJ(f.0));
    SetTextColor(dc, color);
    let mut w: Vec<u16> = s.encode_utf16().collect();
    DrawTextW(dc, &mut w, &mut rc, flags);
    SelectObject(dc, old);
}

unsafe fn fill(dc: HDC, rc: RECT, color: COLORREF) {
    let b = CreateSolidBrush(color);
    FillRect(dc, &rc, b);
    let _ = DeleteObject(HGDIOBJ(b.0));
}

unsafe fn disc(dc: HDC, cx: i32, cy: i32, r: i32, color: COLORREF) {
    let b = CreateSolidBrush(color);
    let ob = SelectObject(dc, HGDIOBJ(b.0));
    let op = SelectObject(dc, GetStockObject(NULL_PEN));
    let _ = Ellipse(dc, cx - r, cy - r, cx + r, cy + r);
    SelectObject(dc, ob);
    SelectObject(dc, op);
    let _ = DeleteObject(HGDIOBJ(b.0));
}

fn level_to_pos(l: f32) -> f32 {
    ((20.0 * l.max(1e-5).log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}

fn paint(hwnd: HWND) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let mdc = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, CLIENT_W, CLIENT_H);
        let obmp = SelectObject(mdc, HGDIOBJ(bmp.0));
        SetBkMode(mdc, TRANSPARENT);

        fill(mdc, RECT { left: 0, top: 0, right: CLIENT_W, bottom: CLIENT_H }, rgb(26, 18, 56));
        APP.with(|a| {
            let b = a.borrow();
            let Some(app) = b.as_ref() else { return };
            let recording = app.rec.is_some();
            let amber = rgb(255, 196, 84);
            text(mdc, font(22, true), amber, "Scribble", RECT { left: 16, top: 8, right: 200, bottom: 36 }, DT_LEFT | DT_SINGLELINE);
            // record button
            let (cx, cy) = (80, 105);
            disc(mdc, cx, cy, 52, rgb(60, 44, 110));
            disc(mdc, cx, cy, 46, rgb(235, 52, 70));
            if recording {
                fill(mdc, RECT { left: cx - 14, top: cy - 14, right: cx + 14, bottom: cy + 14 }, rgb(255, 255, 255));
            } else {
                disc(mdc, cx, cy, 13, rgb(255, 255, 255));
            }
            // timer + meter
            let secs = app.rec.as_ref().map(|r| r.started.elapsed().as_secs()).unwrap_or(0);
            let t = if recording { format!("{}:{:02}", secs / 60, secs % 60) } else { "Level".to_string() };
            text(mdc, font(16, false), rgb(190, 180, 225), &t, RECT { left: 156, top: 70, right: 330, bottom: 92 }, DT_LEFT | DT_SINGLELINE);
            let (mx, my, mw, mh) = (156, 98, 168, 18);
            fill(mdc, RECT { left: mx, top: my, right: mx + mw, bottom: my + mh }, rgb(44, 34, 88));
            let pos = level_to_pos(app.level);
            let fw = (mw as f32 * pos) as i32;
            let col = if pos > 0.92 { rgb(235, 52, 70) } else if pos > 0.75 { rgb(255, 196, 84) } else { rgb(80, 210, 140) };
            if fw > 0 { fill(mdc, RECT { left: mx, top: my, right: mx + fw, bottom: my + mh }, col); }
            let hx = mx + (mw as f32 * level_to_pos(app.hold)) as i32;
            if app.hold > 0.0 { fill(mdc, RECT { left: hx - 1, top: my, right: hx + 1, bottom: my + mh }, rgb(255, 255, 255)); }
            text(mdc, font(13, false), rgb(130, 120, 170), if recording { "aim for the right half, not red" } else { "meter is live while recording" }, RECT { left: 156, top: 122, right: 336, bottom: 142 }, DT_LEFT | DT_SINGLELINE);
            // status
            let sc = if app.status_ok { rgb(210, 205, 240) } else { rgb(255, 140, 120) };
            let st = if app.status.is_empty() { format!("Ready. Press {} to start", app.cfg.hotkey) } else { app.status.clone() };
            text(mdc, font(16, false), sc, &st, RECT { left: 16, top: 170, right: CLIENT_W - 16, bottom: 196 }, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
            text(mdc, font(13, false), rgb(130, 120, 170), "Hotkey works anywhere. Closing this window keeps Scribble in the tray.", RECT { left: 16, top: 200, right: 270, bottom: CLIENT_H - 4 }, DT_LEFT | DT_WORDBREAK);
            text(mdc, font(14, true), rgb(190, 180, 225), "Quit", RECT { left: 286, top: 204, right: 330, bottom: 224 }, DT_RIGHT | DT_SINGLELINE);
        });
        let _ = BitBlt(hdc, 0, 0, CLIENT_W, CLIENT_H, Some(mdc), 0, 0, SRCCOPY);
        SelectObject(mdc, obmp);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(mdc);
        let _ = EndPaint(hwnd, &ps);
    }
}

fn show_window(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => { toggle(); LRESULT(0) }
        WM_PAINT => { paint(hwnd); LRESULT(0) }
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER => {
            if wp.0 == 1 {
                let over = APP.with(|a| a.borrow().as_ref().and_then(|a| a.rec.as_ref()).map(|r| r.started.elapsed().as_secs() >= MAX_SECS).unwrap_or(false));
                if over { stop(); }
            } else {
                let peak = f32::from_bits(LEVEL.swap(0, Ordering::Relaxed));
                APP.with(|a| {
                    if let Some(app) = a.borrow_mut().as_mut() {
                        app.level = if peak > app.level { peak } else { app.level * 0.8 + peak * 0.2 };
                        if peak >= app.hold { app.hold = peak; app.hold_age = 0; } else { app.hold_age += 1; if app.hold_age > 30 { app.hold *= 0.9; } }
                    }
                });
                redraw(hwnd);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
            let (dx, dy) = (x - 80, y - 105);
            if dx * dx + dy * dy <= 52 * 52 { toggle(); }
            else if x >= 270 && y >= 198 { let _ = DestroyWindow(hwnd); }
            LRESULT(0)
        }
        WM_CLOSE => { let _ = ShowWindow(hwnd, SW_MINIMIZE); LRESULT(0) }
        WM_SHOW_ME => { show_window(hwnd); LRESULT(0) }
        WM_TRAY => {
            match (lp.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP => show_window(hwnd),
                WM_RBUTTONUP => {
                    let m = CreatePopupMenu().unwrap();
                    let _ = AppendMenuW(m, MF_STRING, 1000, w!("Start / stop recording"));
                    let _ = AppendMenuW(m, MF_STRING, 1002, w!("Open Scribble"));
                    let _ = AppendMenuW(m, MF_STRING, 1001, w!("Quit"));
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let _ = SetForegroundWindow(hwnd);
                    let _ = TrackPopupMenu(m, TPM_RIGHTBUTTON, pt.x, pt.y, Some(0), hwnd, None);
                    let _ = DestroyMenu(m);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            match wp.0 & 0xFFFF {
                1000 => toggle(),
                1001 => { let _ = DestroyWindow(hwnd); }
                1002 => show_window(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            tray(hwnd, NIM_DELETE, HICON::default(), "");
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

fn print_out(s: &str) {
    println!("{s}");
    log(s);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| args.iter().position(|a| a == name);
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
    let test_secs: Option<u64> = flag("--test").map(|i| args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(3));
    let cfg = load_config();

    unsafe {
        let hi = GetModuleHandleW(None).map(|h| HINSTANCE(h.0)).unwrap_or_default();
        let class = w!("ScribbleWnd");
        if test_secs.is_none() {
            if let Ok(existing) = FindWindowW(class, PCWSTR::null()) {
                if existing.0 as usize != 0 { let _ = PostMessageW(Some(existing), WM_SHOW_ME, WPARAM(0), LPARAM(0)); return; }
            }
        }
        let icon_idle = load_logo(32);
        let icon_small = load_logo(16);
        let icon_rec = make_rec_icon();
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hi, lpszClassName: class, hIcon: icon_idle, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
        RegisterClassW(&wc);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut rc = RECT { left: 0, top: 0, right: CLIENT_W, bottom: CLIENT_H };
        let _ = AdjustWindowRect(&mut rc, style, false);
        let ex = if cfg.always_on_top { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) };
        let hwnd = CreateWindowExW(ex, class, w!("Scribble"), style, CW_USEDEFAULT, CW_USEDEFAULT, rc.right - rc.left, rc.bottom - rc.top, None, None, Some(hi), None).expect("window");
        let show = cfg.show_window;

        APP.with(|a| *a.borrow_mut() = Some(App { hwnd, rec: None, cfg, icon_idle, icon_rec, status: String::new(), status_ok: true, level: 0.0, hold: 0.0, hold_age: 0 }));
        let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(icon_small.0 as isize)));

        if let Some(secs) = test_secs {
            start();
            std::thread::sleep(std::time::Duration::from_secs(secs));
            match stop() {
                Some(p) => print_out(&format!("OK {}", p.display())),
                None => print_out("FAIL (see scribble.log)"),
            }
            return;
        }

        let (hotkey, out_dir) = APP.with(|a| { let b = a.borrow(); let c = &b.as_ref().unwrap().cfg; (c.hotkey.clone(), c.output_dir.clone()) });
        let Some((mods, vk)) = parse_hotkey(&hotkey) else { log(&format!("bad hotkey '{hotkey}'")); return };
        if RegisterHotKey(Some(hwnd), 1, mods, vk).is_err() {
            log("RegisterHotKey failed (key in use by another program)");
            let msg: Vec<u16> = format!("Scribble could not claim the hotkey {hotkey}: another program is using it.\nChange `hotkey` in scribble.toml (next to scribble.exe) and start Scribble again.\0").encode_utf16().collect();
            MessageBoxW(None, PCWSTR(msg.as_ptr()), w!("Scribble"), MB_OK | MB_ICONWARNING);
            return;
        }
        tray(hwnd, NIM_ADD, icon_small, "Scribble: idle");
        SetTimer(Some(hwnd), 1, 500, None);
        if show { let _ = ShowWindow(hwnd, SW_SHOWNORMAL); let _ = UpdateWindow(hwnd); }
        log(&format!("running, hotkey {}, out {}", hotkey, out_dir.display()));

        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        let _ = UnregisterHotKey(Some(hwnd), 1);
    }
}

