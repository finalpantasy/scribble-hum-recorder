//! Automatic cleanup for a hum: high-pass, spectral noise subtraction (noise profile is
//! learned from the quietest part of the take), trim silence, normalize.

use std::f64::consts::PI;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verdict {
    Good,
    Noisy,
    TooQuiet,
    NoVoice,
}

pub struct Report {
    pub verdict: Verdict,
    pub snr_db: f32,
    pub voice_db: f32,
    pub gain_db: f32,
    pub secs: f32,
}

impl Report {
    pub fn text(&self) -> String {
        match self.verdict {
            Verdict::Good => format!("Good take ({:.1}s, {:.0} dB clear of noise)", self.secs, self.snr_db),
            Verdict::Noisy => format!("Noisy ({:.0} dB over noise): move closer", self.snr_db),
            Verdict::TooQuiet => "Too quiet: hum louder or raise mic boost".to_string(),
            Verdict::NoVoice => "No clear voice heard: try again".to_string(),
        }
    }
    pub fn title(&self) -> &'static str {
        match self.verdict {
            Verdict::Good => "Good take",
            Verdict::Noisy => "A bit noisy",
            Verdict::TooQuiet => "Too quiet",
            Verdict::NoVoice => "No voice heard",
        }
    }
    pub fn hint(&self) -> &'static str {
        match self.verdict {
            Verdict::Good => "Copied to clipboard",
            Verdict::Noisy => "Saved and copied. Move closer to the mic",
            Verdict::TooQuiet => "Hum louder or raise the mic boost",
            Verdict::NoVoice => "Nothing clear above the room noise",
        }
    }
    pub fn is_ok(&self) -> bool {
        matches!(self.verdict, Verdict::Good)
    }
}

pub(crate) struct Biquad {
    b0: f64, b1: f64, b2: f64, a1: f64, a2: f64,
    x1: f64, x2: f64, y1: f64, y2: f64,
}

impl Biquad {
    pub(crate) fn lowpass(fs: f64, f0: f64, q: f64) -> Self {
        let w = 2.0 * PI * f0 / fs;
        let (s, c) = (w.sin(), w.cos());
        let a0 = 1.0 + s / (2.0 * q);
        Biquad {
            b0: (1.0 - c) / 2.0 / a0,
            b1: (1.0 - c) / a0,
            b2: (1.0 - c) / 2.0 / a0,
            a1: -2.0 * c / a0,
            a2: (1.0 - s / (2.0 * q)) / a0,
            x1: 0.0, x2: 0.0, y1: 0.0, y2: 0.0,
        }
    }

    pub(crate) fn notch(fs: f64, f0: f64, q: f64) -> Self {
        let w = 2.0 * PI * f0 / fs;
        let (s, c) = (w.sin(), w.cos());
        let a0 = 1.0 + s / (2.0 * q);
        Biquad {
            b0: 1.0 / a0,
            b1: -2.0 * c / a0,
            b2: 1.0 / a0,
            a1: -2.0 * c / a0,
            a2: (1.0 - s / (2.0 * q)) / a0,
            x1: 0.0, x2: 0.0, y1: 0.0, y2: 0.0,
        }
    }

    fn highpass(fs: f64, f0: f64, q: f64) -> Self {
        let w = 2.0 * PI * f0 / fs;
        let (s, c) = (w.sin(), w.cos());
        let alpha = s / (2.0 * q);
        let a0 = 1.0 + alpha;
        Biquad {
            b0: (1.0 + c) / 2.0 / a0,
            b1: -(1.0 + c) / a0,
            b2: (1.0 + c) / 2.0 / a0,
            a1: -2.0 * c / a0,
            a2: (1.0 - alpha) / a0,
            x1: 0.0, x2: 0.0, y1: 0.0, y2: 0.0,
        }
    }
    pub(crate) fn run(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1; self.x1 = x; self.y2 = self.y1; self.y1 = y;
        y
    }
}

const N: usize = 2048;
const HOP: usize = N / 4;

/// Radix-2 FFT of size N with a precomputed twiddle table (exact angles, no drifting recurrence).
struct Fft {
    cos: Vec<f32>,
    sin: Vec<f32>,
}

impl Fft {
    fn new() -> Self {
        let a = |k: usize| 2.0 * PI * k as f64 / N as f64;
        Fft { cos: (0..N / 2).map(|k| a(k).cos() as f32).collect(), sin: (0..N / 2).map(|k| a(k).sin() as f32).collect() }
    }

    /// In place. `inverse` does not scale.
    fn run(&self, re: &mut [f32], im: &mut [f32], inverse: bool) {
        let mut j = 0usize;
        for i in 1..N {
            let mut bit = N >> 1;
            while j & bit != 0 { j ^= bit; bit >>= 1; }
            j ^= bit;
            if i < j { re.swap(i, j); im.swap(i, j); }
        }
        let sign = if inverse { 1.0 } else { -1.0 };
        let mut len = 2;
        while len <= N {
            let (half, step) = (len / 2, N / len);
            for start in (0..N).step_by(len) {
                for k in 0..half {
                    let (cr, ci) = (self.cos[k * step], sign * self.sin[k * step]);
                    let (a, b) = (start + k, start + k + half);
                    let tr = re[b] * cr - im[b] * ci;
                    let ti = re[b] * ci + im[b] * cr;
                    re[b] = re[a] - tr; im[b] = im[a] - ti;
                    re[a] += tr; im[a] += ti;
                }
            }
            len <<= 1;
        }
    }
}

fn hann() -> Vec<f32> {
    (0..N).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / N as f64).cos()) as f32).collect()
}

/// Spectral subtraction; noise spectrum = mean of the quietest frames.
/// Memory stays at a few frames: frame energy comes from the time domain (Parseval), the noise
/// profile from re-transforming only the quiet frames, then one streaming pass applies it.
fn denoise(x: Vec<f32>) -> Vec<f32> {
    if x.len() < N * 3 { return x; }
    let (fft, win) = (Fft::new(), hann());
    let nframes = (x.len() + N) / HOP + 1;
    let mut padded = vec![0f32; N + x.len() + N * 2];
    padded[N..N + x.len()].copy_from_slice(&x);
    let len = x.len();
    drop(x);
    let (mut re, mut im) = (vec![0f32; N], vec![0f32; N]);
    let load = |f: usize, re: &mut Vec<f32>, im: &mut Vec<f32>| {
        let off = f * HOP;
        for i in 0..N { re[i] = padded[off + i] * win[i]; im[i] = 0.0; }
        fft.run(re, im, false);
    };
    // pass 1: windowed frame energy (proportional to spectral energy)
    let energy: Vec<f32> = (0..nframes)
        .map(|f| { let off = f * HOP; (0..N).map(|i| { let v = padded[off + i] * win[i]; v * v }).sum() })
        .collect();
    // pass 2: noise profile from the quietest ~10% of frames that lie inside the real signal
    let lo = N / HOP;
    let hi = nframes.saturating_sub(N / HOP);
    let mut idx: Vec<usize> = (lo..hi.max(lo + 1)).collect();
    idx.sort_by(|a, b| energy[*a].total_cmp(&energy[*b]));
    let take = (idx.len() / 10).max(4).min(idx.len());
    let mut noise = vec![0f32; N / 2 + 1];
    for &f in &idx[..take] {
        load(f, &mut re, &mut im);
        for (k, n) in noise.iter_mut().enumerate() { *n += (re[k] * re[k] + im[k] * im[k]).sqrt() / take as f32; }
    }
    // smooth across bins
    let src = noise.clone();
    for k in 2..noise.len() - 2 { noise[k] = (src[k - 2] + src[k - 1] + src[k] + src[k + 1] + src[k + 2]) / 5.0; }

    // pass 3: subtract and overlap-add
    let mut out = vec![0f32; N + len + N * 2];
    let scale = 1.0 / (N as f32 * 1.5); // 1/N for the inverse FFT, 1.5 = Hann^2 overlap sum at 75%
    for f in 0..nframes {
        load(f, &mut re, &mut im);
        for k in 0..=N / 2 {
            let m = (re[k] * re[k] + im[k] * im[k]).sqrt();
            let g = if m > 1e-9 { (m - 1.6 * noise[k]).max(0.08 * m) / m } else { 1.0 };
            re[k] *= g; im[k] *= g;
            if k > 0 && k < N / 2 { re[N - k] *= g; im[N - k] *= g; }
        }
        fft.run(&mut re, &mut im, true);
        let off = f * HOP;
        for i in 0..N { out[off + i] += re[i] * win[i] * scale; }
    }
    out.truncate(N + len);
    out.drain(..N);
    out
}

/// 10 ms block RMS values.
fn block_rms(x: &[f32], block: usize) -> Vec<f32> {
    x.chunks(block).map(|c| (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32).sqrt()).collect()
}

fn quantile(v: &[f32], q: f32) -> f32 {
    if v.is_empty() { return 0.0; }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    s[((s.len() - 1) as f32 * q) as usize]
}

fn db(x: f32) -> f32 { 20.0 * x.max(1e-9).log10() }

/// Consumes the take so long recordings are filtered in place instead of copied.
pub fn clean(mut hp: Vec<f32>, fs: u32) -> (Vec<f32>, Report) {
    let block = (fs / 100) as usize;
    // remove DC, then 4th-order high-pass at 80 Hz (fans, desk thumps)
    let (mut h1, mut h2) = (Biquad::highpass(fs as f64, 80.0, 0.5412), Biquad::highpass(fs as f64, 80.0, 1.3066));
    // a glitching driver can hand over NaN or inf: treat those samples as silence
    for s in hp.iter_mut() { if !s.is_finite() { *s = 0.0; } }
    let mean = hp.iter().sum::<f32>() / hp.len().max(1) as f32;
    for s in hp.iter_mut() { *s = h2.run(h1.run((*s - mean) as f64)) as f32; }

    // judge the take before denoising
    let rms = block_rms(&hp, block);
    let noise_rms = quantile(&rms, 0.1);
    let voice_rms = quantile(&rms, 0.9);
    let voice_db = db(voice_rms);
    let snr = db(voice_rms) - db(noise_rms);

    let mut dn = denoise(hp);

    // trim to the active region
    let rms2 = block_rms(&dn, block);
    let thr = (quantile(&rms2, 0.1) * 4.0).max(0.0015);
    let first = rms2.iter().position(|&r| r > thr);
    let last = rms2.iter().rposition(|&r| r > thr);
    let (s, e) = match (first, last) {
        (Some(a), Some(b)) if b > a => {
            let pad_s = 15; // 150 ms
            let pad_e = 25;
            ((a.saturating_sub(pad_s)) * block, ((b + pad_e) * block).min(dn.len()))
        }
        _ => (0, dn.len()),
    };
    dn.truncate(e);
    dn.drain(..s);
    let mut out = dn;

    // fades and normalize
    let fade = (fs / 100) as usize;
    let n = out.len();
    for i in 0..fade.min(n / 2) {
        let g = i as f32 / fade as f32;
        out[i] *= g;
        out[n - 1 - i] *= g;
    }
    let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
    let target = 0.708; // -3 dBFS
    let gain = if peak > 1e-6 { (target / peak).min(31.6) } else { 1.0 };
    for v in out.iter_mut() { *v = (*v * gain).clamp(-1.0, 1.0); }

    let verdict = if voice_db < -62.0 {
        Verdict::TooQuiet
    } else if snr < 6.0 || first.is_none() {
        Verdict::NoVoice
    } else if snr < 14.0 {
        Verdict::Noisy
    } else {
        Verdict::Good
    };
    let secs = out.len() as f32 / fs as f32;
    (out, Report { verdict, snr_db: snr, voice_db, gain_db: db(gain), secs })
}
