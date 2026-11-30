//! Hum to notes: YIN pitch tracking at 12 kHz, note segmentation, tempo guess, and a tiny
//! Standard MIDI File writer. Works on the cleaned take (normalized, denoised).

use crate::dsp::Biquad;

const FS: f32 = 12_000.0; // analysis rate (hummed fundamentals sit well below 1 kHz)
const W: usize = 480; // 40 ms window
const HOP: usize = 120; // 10 ms
const TAU_MIN: usize = 12; // 1000 Hz
const TAU_MAX: usize = 172; // ~70 Hz

#[derive(Clone, Debug)]
pub struct Note {
    pub midi: u8,
    pub start: f32, // seconds
    pub dur: f32,
    pub vel: u8,
}

#[derive(Clone, Debug, Default)]
pub struct Melody {
    pub notes: Vec<Note>,
    pub bpm: Option<f32>,
}

const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

pub fn name(midi: u8) -> String { format!("{}{}", NAMES[midi as usize % 12], midi as i32 / 12 - 1) }

impl Melody {
    /// "E4:0.42 G4:0.40 ..." (note name and length in seconds).
    pub fn text(&self) -> String {
        self.notes.iter().map(|n| format!("{}:{:.2}", name(n.midi), n.dur)).collect::<Vec<_>>().join(" ")
    }
    /// Just the names, for the window and the index file.
    pub fn names(&self) -> String { self.notes.iter().map(|n| name(n.midi)).collect::<Vec<_>>().join(" ") }
}

/// Decimates 48 kHz (or any rate) to 12 kHz behind a 4th-order 1.8 kHz low-pass.
fn decimate(x: &[f32], fs: u32) -> Vec<f32> {
    let step = (fs as f32 / FS).round().max(1.0) as usize;
    let (mut a, mut b) = (Biquad::lowpass(fs as f64, 1800.0, 0.5412), Biquad::lowpass(fs as f64, 1800.0, 1.3066));
    let mut out = Vec::with_capacity(x.len() / step + 1);
    for (i, &s) in x.iter().enumerate() {
        let y = b.run(a.run(s as f64)) as f32;
        if i % step == 0 { out.push(y); }
    }
    out
}

/// YIN on one frame: (fractional lag, aperiodicity) or None.
fn yin(x: &[f32], d: &mut [f32]) -> Option<(f32, f32)> {
    for tau in 1..=TAU_MAX {
        let mut s = 0.0f32;
        for j in 0..W { let v = x[j] - x[j + tau]; s += v * v; }
        d[tau] = s;
    }
    // cumulative mean normalized difference
    let mut run = 0.0f32;
    d[0] = 1.0;
    for tau in 1..=TAU_MAX {
        run += d[tau];
        d[tau] = if run > 0.0 { d[tau] * tau as f32 / run } else { 1.0 };
    }
    let mut best = None;
    let mut tau = TAU_MIN;
    while tau < TAU_MAX {
        if d[tau] < 0.15 {
            while tau + 1 < TAU_MAX && d[tau + 1] < d[tau] { tau += 1; }
            best = Some(tau);
            break;
        }
        tau += 1;
    }
    let tau = best.unwrap_or_else(|| (TAU_MIN..TAU_MAX).min_by(|a, b| d[*a].total_cmp(&d[*b])).unwrap_or(TAU_MIN));
    let ap = d[tau];
    if ap > 0.3 { return None; }
    // parabolic interpolation
    let (a, b, c) = (d[tau - 1], d[tau], d[tau + 1]);
    let den = a - 2.0 * b + c;
    let shift = if den.abs() > 1e-9 { (0.5 * (a - c) / den).clamp(-0.5, 0.5) } else { 0.0 };
    Some((tau as f32 + shift, ap))
}

/// Power of one frequency over the whole signal (Goertzel).
fn tone_power(y: &[f32], hz: f32) -> f32 {
    let w = 2.0 * std::f32::consts::PI * hz / FS;
    let c = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f32, 0.0f32);
    for &v in y { let s = v + c * s1 - s2; s2 = s1; s1 = s; }
    (s1 * s1 + s2 * s2 - c * s1 * s2) / (y.len() as f32).powi(2)
}

/// Electrical hum (50 or 60 Hz wall power and its harmonics) is perfectly steady, so over a
/// whole take it piles into a needle-thin spectral line that a wavering voice never makes.
/// Returns the mains frequency when its harmonics stand well above their neighbours.
fn mains(y: &[f32]) -> Option<f32> {
    if y.len() < FS as usize / 2 { return None; }
    let score = |base: f32| -> f32 {
        (1..=6)
            .map(|k| {
                let f = base * k as f32;
                let side = (tone_power(y, f - 2.5) + tone_power(y, f + 2.5) + tone_power(y, f - 4.0) + tone_power(y, f + 4.0)) / 4.0;
                tone_power(y, f) / side.max(1e-12)
            })
            .fold(0.0, f32::max)
    };
    let (s50, s60) = (score(50.0), score(60.0));
    let (base, s) = if s60 >= s50 { (60.0, s60) } else { (50.0, s50) };
    (s > 8.0).then_some(base)
}

/// Narrow notches on every mains harmonic up to 1 kHz (about 3 Hz wide each).
fn notch_mains(y: &mut [f32], base: f32) {
    let mut k = 1.0;
    while base * k < 1000.0 {
        let mut a = Biquad::notch(FS as f64, (base * k) as f64, (base * k / 3.0) as f64);
        for v in y.iter_mut() { *v = a.run(*v as f64) as f32; }
        // and back again: the backward pass removes the forward pass's start-up ringing
        let mut b = Biquad::notch(FS as f64, (base * k) as f64, (base * k / 3.0) as f64);
        for v in y.iter_mut().rev() { *v = b.run(*v as f64) as f32; }
        k += 1.0;
    }
}

fn median(v: &mut [f32]) -> f32 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

/// Finds the notes in a take. `fs` is the sample rate of `x`.
pub fn analyze(x: &[f32], fs: u32) -> Melody {
    let mut y = decimate(x, fs);
    // loudness of the take before any hum is removed: what is left after the notch must still be
    // a real part of the take, not the faint remains of the hum itself
    let level_before = { let mut r: Vec<f32> = y.chunks(W).map(|c| (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt()).collect(); r.sort_by(|a, b| a.total_cmp(b)); r.get((r.len().max(1) - 1) * 95 / 100).copied().unwrap_or(0.0) };
    if let Some(base) = mains(&y) { notch_mains(&mut y, base); }
    if y.len() < W + TAU_MAX + 1 { return Melody::default(); }
    let nf = (y.len() - W - TAU_MAX - 1) / HOP + 1;
    let mut d = vec![0f32; TAU_MAX + 1];
    let mut rms = Vec::with_capacity(nf);
    let mut raw: Vec<Option<f32>> = Vec::with_capacity(nf); // fractional MIDI pitch per frame
    for f in 0..nf {
        let fr = &y[f * HOP..f * HOP + W + TAU_MAX + 1];
        rms.push((fr[..W].iter().map(|v| v * v).sum::<f32>() / W as f32).sqrt());
        raw.push(yin(fr, &mut d).map(|(tau, _)| 69.0 + 12.0 * (FS / tau / 440.0).log2()));
    }
    // loudness gate relative to the loud part of the take
    let mut sorted = rms.clone();
    let loud = median(&mut sorted[..].to_vec()).max(1e-6);
    sorted.sort_by(|a, b| a.total_cmp(b));
    let p95 = sorted[(sorted.len() - 1) * 95 / 100].max(loud);
    let gate = (p95 * 0.12).max(level_before * 0.05);
    let pitch: Vec<Option<f32>> = raw.iter().zip(&rms).map(|(p, r)| if *r > gate { *p } else { None }).collect();

    // smooth: median of voiced neighbours (+-3 frames), then fold octave errors toward it
    let mut fixed: Vec<Option<f32>> = vec![None; nf];
    for i in 0..nf {
        let Some(p) = pitch[i] else { continue };
        let mut nb: Vec<f32> = pitch[i.saturating_sub(3)..(i + 4).min(nf)].iter().flatten().copied().collect();
        let m = median(&mut nb);
        let mut q = p;
        if (q - m).abs() > 9.0 { q += 12.0 * ((m - q) / 12.0).round(); }
        fixed[i] = Some(q);
    }
    // people rarely hum at A=440: find the take's own tuning (circular mean of the cents offset)
    let (mut cs, mut sn) = (0.0f32, 0.0f32);
    for p in fixed.iter().flatten() {
        let a = 2.0 * std::f32::consts::PI * (p - p.round());
        cs += a.cos();
        sn += a.sin();
    }
    let tune = if cs.hypot(sn) > 1e-6 { sn.atan2(cs) / (2.0 * std::f32::consts::PI) } else { 0.0 };
    // label with hysteresis: a held note keeps its name until the voice moves 0.75 semitone away,
    // so vibrato and drift around a note boundary do not chop it into pieces
    let mut lab: Vec<Option<i32>> = vec![None; nf];
    let mut cur: Option<i32> = None;
    for i in 0..nf {
        if fixed[i].is_none() { cur = None; continue; }
        let mut nb: Vec<f32> = fixed[i.saturating_sub(2)..(i + 3).min(nf)].iter().flatten().copied().collect();
        let p = median(&mut nb) - tune;
        let c = match cur { Some(c) if (p - c as f32).abs() < 0.75 => c, _ => p.round() as i32 };
        cur = Some(c);
        lab[i] = Some(c);
    }

    // runs of equal labels
    let mut runs: Vec<(Option<i32>, usize, usize)> = Vec::new(); // label, start, end (excl)
    for (i, l) in lab.iter().enumerate() {
        match runs.last_mut() {
            Some(r) if r.0 == *l => r.2 = i + 1,
            _ => runs.push((*l, i, i + 1)),
        }
    }
    // fill short silent gaps (<= 30 ms) between the same note
    let mut i = 1;
    while i + 1 < runs.len() {
        if runs[i].0.is_none() && runs[i].2 - runs[i].1 <= 3 && runs[i - 1].0 == runs[i + 1].0 {
            runs[i - 1].2 = runs[i + 1].2;
            runs.drain(i..=i + 1);
        } else {
            i += 1;
        }
    }
    // absorb blips under 50 ms (glides, glitches) into the previous voiced run
    let mut merged: Vec<(Option<i32>, usize, usize)> = Vec::new();
    for r in runs {
        let short = r.0.is_some() && r.2 - r.1 < 5;
        match merged.last_mut() {
            Some(prev) if short && prev.0.is_some() && prev.2 == r.1 => prev.2 = r.2,
            Some(prev) if prev.0 == r.0 && prev.2 == r.1 => prev.2 = r.2,
            _ => merged.push(r),
        }
    }

    let hop_s = HOP as f32 / FS;
    let mut notes = Vec::new();
    for (l, s, e) in merged {
        if l.is_none() || e - s < 8 { continue; } // under 80 ms: not a note
        let Some(l) = l else { continue };

        let midi = l.clamp(0, 127) as u8;
        let level = rms[s..e].iter().sum::<f32>() / (e - s) as f32;
        let db = 20.0 * level.max(1e-6).log10();
        let vel = (40.0 + (db + 30.0) / 24.0 * 70.0).clamp(30.0, 115.0) as u8;
        // the analysis window is centred W/2 after the frame start
        notes.push(Note { midi, start: s as f32 * hop_s + W as f32 / FS / 2.0, dur: (e - s) as f32 * hop_s, vel });
    }

    // a few stray blips (a cough, leftover hum) are not a melody
    if notes.iter().map(|n| n.dur).sum::<f32>() < 0.4 { notes.clear(); }

    // tempo guess from the time between note starts
    let mut ioi: Vec<f32> = notes.windows(2).map(|w| w[1].start - w[0].start).filter(|v| (0.15..2.0).contains(v)).collect();
    let bpm = if ioi.len() >= 3 {
        let mut b = 60.0 / median(&mut ioi);
        while b < 70.0 { b *= 2.0; }
        while b > 160.0 { b /= 2.0; }
        Some(b.round())
    } else {
        None
    };
    Melody { notes, bpm }
}

fn varlen(out: &mut Vec<u8>, mut v: u32) {
    let mut bytes = vec![(v & 0x7f) as u8];
    v >>= 7;
    while v > 0 { bytes.push((v & 0x7f) as u8 | 0x80); v >>= 7; }
    out.extend(bytes.iter().rev());
}

/// Standard MIDI File, format 0, 480 ticks per beat, at the guessed tempo (120 if none).
pub fn midi_bytes(m: &Melody) -> Vec<u8> {
    let bpm = m.bpm.unwrap_or(120.0);
    let tick = |s: f32| (s * bpm / 60.0 * 480.0).round().max(0.0) as u32;
    let mut ev: Vec<(u32, u8, u8, u8)> = Vec::new(); // tick, order (0 = off first), key, vel
    for n in &m.notes {
        let (a, b) = (tick(n.start), tick(n.start + n.dur).max(tick(n.start) + 1));
        ev.push((a, 1, n.midi, n.vel));
        ev.push((b, 0, n.midi, 0));
    }
    ev.sort_by_key(|e| (e.0, e.1));
    let mut trk = Vec::new();
    let us = (60_000_000.0 / bpm) as u32;
    trk.extend([0x00, 0xFF, 0x51, 0x03, (us >> 16) as u8, (us >> 8) as u8, us as u8]);
    let mut now = 0;
    for (t, on, key, vel) in ev {
        varlen(&mut trk, t - now);
        now = t;
        trk.extend(if on == 1 { [0x90, key, vel] } else { [0x80, key, 0x40] });
    }
    trk.extend([0x00, 0xFF, 0x2F, 0x00]);
    let mut out = b"MThd".to_vec();
    out.extend(6u32.to_be_bytes());
    out.extend([0, 0, 0, 1, 0x01, 0xE0]);
    out.extend(b"MTrk");
    out.extend((trk.len() as u32).to_be_bytes());
    out.extend(trk);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(seq: &[(f32, f32)], fs: u32) -> Vec<f32> {
        let mut out = Vec::new();
        let mut ph = 0.0f32;
        for &(hz, secs) in seq {
            for _ in 0..(secs * fs as f32) as usize {
                ph = (ph + 2.0 * std::f32::consts::PI * hz / fs as f32) % (2.0 * std::f32::consts::PI);
                out.push(if hz > 0.0 { 0.4 * ph.sin() + 0.25 * (2.0 * ph).sin() + 0.1 * (3.0 * ph).sin() } else { 0.0 });
            }
        }
        out
    }

    #[test]
    fn finds_a_hummed_scale_with_strong_harmonics() {
        let hz = |m: f32| 440.0 * 2f32.powf((m - 69.0) / 12.0);
        let seq: Vec<(f32, f32)> = [57.0, 59.0, 60.0, 62.0, 64.0, 62.0, 60.0]
            .iter()
            .flat_map(|&m| [(hz(m), 0.4), (0.0, 0.1)])
            .collect();
        let m = analyze(&tone(&seq, 48_000), 48_000);
        assert_eq!(m.names(), "A3 B3 C4 D4 E4 D4 C4");
        assert_eq!(m.bpm, Some(120.0));
        let bytes = midi_bytes(&m);
        assert_eq!(&bytes[..4], b"MThd");
    }

    #[test]
    fn a_wobbly_detuned_held_note_stays_one_note() {
        // 120 Hz sits between A#2 and B2; +-30 cents of 5 Hz vibrato for 2 s
        let fs = 48_000;
        let mut ph = 0.0f32;
        let x: Vec<f32> = (0..fs * 2)
            .map(|i| {
                let t = i as f32 / fs as f32;
                let hz = 120.0 * 2f32.powf(0.3 / 12.0 * (2.0 * std::f32::consts::PI * 5.0 * t).sin());
                ph = (ph + 2.0 * std::f32::consts::PI * hz / fs as f32) % (2.0 * std::f32::consts::PI);
                0.4 * ph.sin() + 0.2 * (2.0 * ph).sin()
            })
            .collect();
        assert_eq!(analyze(&x, fs as u32).notes.len(), 1);
    }

    #[test]
    fn mains_hum_is_not_a_note() {
        // steady 120 Hz (US wall power, doubled) with harmonics: no notes
        let x = tone(&[(120.0, 2.0)], 48_000);
        assert!(analyze(&x, 48_000).notes.is_empty());
        // the same pitch sung (with 5 Hz vibrato) is a note: see a_wobbly_detuned_held_note_stays_one_note
    }

    #[test]
    fn silence_has_no_notes() {
        assert!(analyze(&vec![0.0; 48_000], 48_000).notes.is_empty());
    }
}
