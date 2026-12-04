//! Listening to recordings: what salt hears in audio, written down as a salt sketch.
//!
//! [`listen`] measures a mixed song: the tempo and beat grid, the key, the chord in each
//! half bar, the kick, snare and hi-hats on a 16th-note grid, each bar's loudness, and
//! where the sections change. [`Listening::to_salt`] turns that into a song to start from.
//!
//! [`melody`] follows one voice note by note: a hum, a sung line, a solo instrument or a
//! vocal stem. [`Melody::to_salt`] writes it as a melody line.
//!
//! What they cannot hear: the melody of a full mix (the loudest pitched line there is
//! usually the chords, so give [`melody`] a vocal stem or a hum instead), the bass under
//! a pitched 808 (the sketch plays the chord roots with the kick), sounds and effects.

use crate::reverb::fft;
use std::fmt::Write as _;
use std::path::Path;

/// Analysis runs at about this rate: 44.1 and 48 kHz audio is halved.
const ANALYSIS_RATE: f64 = 22_050.0;

const SHARPS: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
const FLATS: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"];

/// Krumhansl-Kessler key profiles, from C.
const MAJOR_PROFILE: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR_PROFILE: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

/// Chord kinds salt can write, with their tones above the root.
const KINDS: [(&str, &[usize]); 12] = [
    ("", &[0, 4, 7]),
    ("m", &[0, 3, 7]),
    ("7", &[0, 4, 7, 10]),
    ("maj7", &[0, 4, 7, 11]),
    ("m7", &[0, 3, 7, 10]),
    ("sus2", &[0, 2, 7]),
    ("sus4", &[0, 5, 7]),
    ("add9", &[0, 2, 4, 7]),
    ("madd9", &[0, 2, 3, 7]),
    ("9", &[0, 2, 4, 7, 10]),
    ("maj9", &[0, 2, 4, 7, 11]),
    ("m9", &[0, 2, 3, 7, 10]),
];

/// Note lengths salt writes, longest first (beats, letter).
const LENGTHS: [(f64, &str); 9] =
    [(4.0, "w"), (3.0, "h."), (2.0, "h"), (1.5, "q."), (1.0, "q"), (0.75, "e."), (0.5, "e"), (0.375, "s."), (0.25, "s")];

// ---- keys and chords ---------------------------------------------------------------------

/// A key: the tonic's pitch class (0 = C) and major or minor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub root: usize,
    pub minor: bool,
}

impl Key {
    /// Flat keys are spelled with flats (F minor: Ab, Bb, Db, Eb), the rest with sharps.
    fn names(&self) -> &'static [&'static str; 12] {
        let major_root = if self.minor { (self.root + 3) % 12 } else { self.root };
        if matches!(major_root, 1 | 3 | 5 | 6 | 8 | 10) {
            &FLATS
        } else {
            &SHARPS
        }
    }

    /// "F minor".
    pub fn name(&self) -> String {
        format!("{} {}", self.names()[self.root], if self.minor { "minor" } else { "major" })
    }

    /// The key's notes; a minor key also counts its raised 7th (harmonic minor), for V7.
    fn tones(&self) -> Vec<usize> {
        let steps: &[usize] = if self.minor { &[0, 2, 3, 5, 7, 8, 10, 11] } else { &[0, 2, 4, 5, 7, 9, 11] };
        steps.iter().map(|s| (self.root + s) % 12).collect()
    }

    /// Whether a chord's triad is one of the key's own: its root on a scale note and its
    /// third the key's third above that root (in minor, V may be major).
    fn fits(&self, chord: Chord) -> bool {
        let tones = self.tones();
        if !tones.contains(&chord.root) {
            return false;
        }
        match chord.third() {
            None => true,
            Some(third) => tones.contains(&((chord.root + third) % 12)),
        }
    }

    /// The tonic triad.
    fn is_tonic(&self, chord: Chord) -> bool {
        chord.root == self.root && chord.third().is_none_or(|t| (t == 3) == self.minor)
    }
}

/// A chord: root pitch class and one of the kinds salt writes (`m9`, `add9`, ...).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub root: usize,
    pub kind: &'static str,
}

impl Chord {
    fn tones(&self) -> &'static [usize] {
        KINDS.iter().find(|(k, _)| *k == self.kind).map(|(_, t)| *t).unwrap_or(&[0, 4, 7])
    }

    /// The third above the root (3 or 4), or None for sus chords.
    fn third(&self) -> Option<usize> {
        let tones = self.tones();
        if tones.contains(&3) {
            Some(3)
        } else if tones.contains(&4) {
            Some(4)
        } else {
            None
        }
    }

    /// "Bbm9", spelled for `key`.
    pub fn name(&self, key: Key) -> String {
        format!("{}{}", key.names()[self.root], self.kind)
    }
}

/// The chord whose tones best cover a chroma vector, or None in near silence. With a
/// key, its own chords get a small head start (Fm(add9) over F(add9) in F minor).
fn best_chord(chroma: &[f32; 12], key: Option<Key>) -> Option<Chord> {
    scored_chord(chroma, key).map(|(c, _)| c)
}

/// [`best_chord`] with how well it fits (about 0 to 1).
fn scored_chord(chroma: &[f32; 12], key: Option<Key>) -> Option<(Chord, f32)> {
    let norm = chroma.iter().map(|c| c * c).sum::<f32>().sqrt();
    if norm <= 1e-9 {
        return None;
    }
    let mut best: Option<(Chord, f32)> = None;
    for root in 0..12 {
        for (kind, tones) in KINDS {
            let chord = Chord { root, kind };
            let covered: f32 = tones.iter().map(|t| chroma[(root + t) % 12]).sum();
            let mut score = covered / norm / (tones.len() as f32).sqrt();
            // Bigger chords cover more by chance: they have to earn their extra notes.
            score -= 0.035 * (tones.len() as f32 - 3.0);
            if let Some(key) = key {
                let tones_in_key = tones.iter().all(|t| key.tones().contains(&((root + t) % 12)));
                if tones_in_key {
                    score += 0.03;
                }
            }
            if best.is_none_or(|(_, s)| score > s) {
                best = Some((chord, score));
            }
        }
    }
    best
}

fn correlation(a: &[f64; 12], b: &[f64; 12]) -> f64 {
    let ma = a.iter().sum::<f64>() / 12.0;
    let mb = b.iter().sum::<f64>() / 12.0;
    let (mut n, mut da, mut db) = (0.0, 0.0, 0.0);
    for i in 0..12 {
        n += (a[i] - ma) * (b[i] - mb);
        da += (a[i] - ma).powi(2);
        db += (b[i] - mb).powi(2);
    }
    if da <= 0.0 || db <= 0.0 {
        0.0
    } else {
        n / (da * db).sqrt()
    }
}

/// Keys ranked best first, with scores: how well the pitch classes match each key's
/// profile, plus (given chords) how many of them are the key's own chords and how often
/// its tonic chord sounds, which tells a minor key from its relative major.
fn rank_keys(pitch_classes: &[f64; 12], chords: &[Chord]) -> Vec<(Key, f64)> {
    let mut ranked = Vec::new();
    for root in 0..12 {
        for minor in [false, true] {
            let key = Key { root, minor };
            let profile = if minor { &MINOR_PROFILE } else { &MAJOR_PROFILE };
            let rotated: [f64; 12] = std::array::from_fn(|i| pitch_classes[(i + root) % 12]);
            let mut score = correlation(&rotated, profile);
            if !chords.is_empty() {
                let n = chords.len() as f64;
                score += chords.iter().filter(|c| key.fits(**c)).count() as f64 / n;
                score += 0.6 * chords.iter().filter(|c| key.is_tonic(**c)).count() as f64 / n;
            }
            ranked.push((key, score));
        }
    }
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    ranked
}

// ---- spectra -------------------------------------------------------------------------------

/// Mono audio at about [`ANALYSIS_RATE`], averaging neighbouring samples.
fn decimate(audio: &[f32], rate: u32) -> (Vec<f32>, f64) {
    let factor = ((rate as f64 / ANALYSIS_RATE).round() as usize).max(1);
    let out = audio.chunks(factor).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    (out, rate as f64 / factor as f64)
}

/// Magnitude spectra of Hann-windowed frames, `hop` apart, scaled so a sine of
/// amplitude A peaks near A. Calls `each(frame, magnitudes)`.
fn spectra(x: &[f32], n: usize, hop: usize, mut each: impl FnMut(usize, &[f32])) {
    let window: Vec<f64> = (0..n).map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()).collect();
    let scale = 4.0 / n as f64;
    let mut buf = vec![(0.0f64, 0.0f64); n];
    let mut mags = vec![0f32; n / 2];
    let (mut start, mut frame) = (0, 0);
    while start + n <= x.len() {
        for i in 0..n {
            buf[i] = (x[start + i] as f64 * window[i], 0.0);
        }
        fft(&mut buf, false);
        for k in 1..n / 2 {
            mags[k] = (buf[k].0.hypot(buf[k].1) * scale) as f32;
        }
        mags[0] = 0.0;
        each(frame, &mags);
        start += hop;
        frame += 1;
    }
}

/// The drums of magnitude spectra: a hit is short and spread over many bins, a held
/// note long and in a few. Each bin keeps the share p² / (p² + h²), where p is the
/// median of its frame's 17 nearest bins and h of its bin's 17 nearest frames
/// (Fitzgerald's median filtering), so a synth's attack no longer counts as a drum.
fn drums_only(mags: &[Vec<f32>]) -> Vec<Vec<f32>> {
    const HALF: usize = 8;
    let median = |values: &mut Vec<f32>| -> f32 {
        let middle = values.len() / 2;
        *values.select_nth_unstable_by(middle, f32::total_cmp).1
    };
    let mut out: Vec<Vec<f32>> = mags.to_vec();
    let mut held = vec![0f32; mags.len()];
    let mut values = Vec::with_capacity(2 * HALF + 1);
    let bins = mags.first().map_or(0, |m| m.len());
    for k in 0..bins {
        for (t, h) in held.iter_mut().enumerate() {
            values.clear();
            values.extend(mags[t.saturating_sub(HALF)..(t + HALF + 1).min(mags.len())].iter().map(|m| m[k]));
            *h = median(&mut values);
        }
        for (t, m) in mags.iter().enumerate() {
            values.clear();
            values.extend_from_slice(&m[k.saturating_sub(HALF)..(k + HALF + 1).min(bins)]);
            let p = median(&mut values);
            let (p2, h2) = (p * p, held[t] * held[t]);
            out[t][k] = if p2 + h2 > 0.0 { m[k] * p2 / (p2 + h2) } else { 0.0 };
        }
    }
    out
}

/// Positive changes only, measured against the running average around each point.
fn detrend(a: &[f32], half_width: usize) -> Vec<f32> {
    let mut prefix = vec![0f32; a.len() + 1];
    for (i, v) in a.iter().enumerate() {
        prefix[i + 1] = prefix[i] + v;
    }
    (0..a.len())
        .map(|i| {
            let lo = i.saturating_sub(half_width);
            let hi = (i + half_width + 1).min(a.len());
            (a[i] - (prefix[hi] - prefix[lo]) / (hi - lo) as f32).max(0.0)
        })
        .collect()
}

fn db(ratio: f64) -> f64 {
    10.0 * (ratio.max(1e-12)).log10()
}

// ---- a song --------------------------------------------------------------------------------

/// One bar as heard.
#[derive(Clone, Debug)]
pub struct BarHeard {
    /// Seconds from the start of the audio.
    pub start: f64,
    /// Loudness in dB against the loudest bar.
    pub loudness: f64,
    /// Hi-hat and cymbal level (above 7 kHz) in dB against the brightest bar.
    pub hats: f64,
    /// The chord in each half of the bar.
    pub chords: [Option<Chord>; 2],
    /// How strongly the kick, snare and hats start on each 16th (0-1, per bar).
    pub kick: [f32; 16],
    pub snare: [f32; 16],
    pub hat: [f32; 16],
    /// How loud the drums are in the kick, snare and hat bands, in dB against the bar
    /// where each is loudest (held notes taken out).
    pub drum_levels: [f64; 3],
    chroma: [f32; 12],
}

/// A stretch of bars that belong together; parts with the same `label` sound alike.
#[derive(Clone, Debug)]
pub struct Part {
    /// Index into [`Listening::bars`] of its first bar.
    pub first: usize,
    pub bars: usize,
    /// 0 for the first kind of part heard, 1 for the next new one, ...
    pub label: usize,
    /// The first part fades in, or the last one out.
    pub fade: Option<Fade>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fade {
    In,
    Out,
}

/// What salt heard in a song.
#[derive(Clone, Debug)]
pub struct Listening {
    pub bpm: f64,
    /// When bar 1 starts, in seconds (anything before it is a pickup).
    pub first_downbeat: f64,
    pub seconds: f64,
    pub key: Key,
    /// The next most likely keys.
    pub other_keys: Vec<Key>,
    pub bars: Vec<BarHeard>,
    pub parts: Vec<Part>,
    /// The lead line (the vocal or lead synth), on the song's own grid: beats from bar 1.
    pub melody: Option<Melody>,
    /// The bass line (a bass, or a pitched 808), the same way.
    pub bass: Option<Melody>,
}

/// Measure a song in an audio file (WAV, AIFF, FLAC, Ogg; MP3 and AAC on macOS), and
/// follow its lead line. `from` and `to` (seconds) listen to part of it.
pub fn listen_file(path: &Path, from: Option<f64>, to: Option<f64>) -> Result<Listening, String> {
    let (left, right, rate) = crate::sampler::read_audio_stereo(path)?;
    let (start, end) = span(left.len(), rate, from, to)?;
    let cut = |mut x: Vec<f32>| -> Result<Vec<f32>, String> {
        x.truncate(end);
        x.drain(..start);
        Ok(x)
    };
    listen_stereo(&cut(left)?, &cut(right)?, rate)
}

/// Measure a stereo song and follow its lead line.
pub fn listen_stereo(left: &[f32], right: &[f32], rate: u32) -> Result<Listening, String> {
    let mono: Vec<f32> = left.iter().zip(right).map(|(l, r)| 0.5 * (l + r)).collect();
    let mut heard = listen(&mono, rate)?;
    let (melody, bass) = lead_and_bass(left, right, rate, Some((heard.bpm, heard.first_downbeat)));
    (heard.melody, heard.bass) = (melody.ok(), bass.ok());
    Ok(heard)
}

fn read_part(path: &Path, from: Option<f64>, to: Option<f64>) -> Result<(Vec<f32>, u32), String> {
    let (audio, rate) = crate::sampler::read_audio(path, 0, None)?;
    let (start, end) = span(audio.len(), rate, from, to)?;
    Ok((audio[start..end].to_vec(), rate))
}

/// The samples from `from` to `to` seconds of a recording `len` samples long, or why
/// there is nothing there.
fn span(len: usize, rate: u32, from: Option<f64>, to: Option<f64>) -> Result<(usize, usize), String> {
    for (name, value) in [("from", from), ("to", to)] {
        if let Some(v) = value.filter(|v| !v.is_finite() || *v < 0.0) {
            return Err(format!("`{}` is a time in seconds from 0, not {}", name, v));
        }
    }
    if len == 0 || rate == 0 {
        return Err("The recording is empty: it holds no audio".into());
    }
    let seconds = len as f64 / rate as f64;
    let start = ((from.unwrap_or(0.0) * rate as f64) as usize).min(len);
    let end = to.map_or(len, |t| ((t * rate as f64) as usize).min(len));
    if start >= end {
        return Err(format!(
            "Nothing to listen to from {:.2} s to {:.2} s: the recording is {:.2} s long",
            from.unwrap_or(0.0),
            to.unwrap_or(seconds),
            seconds
        ));
    }
    Ok((start, end))
}

/// Measure a song: mono `audio` at `rate` (without its lead line: see [`listen_stereo`]).
pub fn listen(audio: &[f32], rate: u32) -> Result<Listening, String> {
    usable(rate, None, 0.0)?;
    if audio.iter().all(|v| v.abs() < 1e-6) {
        return Err("Silence: there is nothing to hear in the recording".into());
    }
    let (x, sr) = decimate(audio, rate);
    let seconds = x.len() as f64 / sr;
    if seconds < 4.0 {
        return Err("Too short to hear a tempo: give salt at least a few bars".into());
    }

    // Onsets in four bands: everything (for the tempo), lows (kick), mids (snare and
    // claps) and highs (hats).
    const ON_N: usize = 1024;
    const ON_HOP: usize = 256;
    let fps = sr / ON_HOP as f64;
    let bin = |hz: f64| (hz / sr * ON_N as f64) as usize;
    let (low_top, mid_lo, mid_hi, high_lo) = (bin(150.0), bin(1000.0), bin(5000.0), bin(7000.0));
    let (mut all, mut low, mut mid, mut high, mut high_energy) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut drum_energy: Vec<[f32; 3]> = Vec::new();
    let mut mags: Vec<Vec<f32>> = Vec::new();
    spectra(&x, ON_N, ON_HOP, |_, m| mags.push(m.to_vec()));
    let drums = drums_only(&mags);
    let (mut previous, mut previous_drums) = (vec![0f32; ON_N / 2], vec![0f32; ON_N / 2]);
    for (m, p) in mags.iter().zip(&drums) {
        let (mut a, mut l, mut md, mut h, mut he) = (0f32, 0f32, 0f32, 0f32, 0f32);
        let mut bands = [0f32; 3];
        for k in 1..ON_N / 2 {
            let v = (1.0 + 1000.0 * m[k]).ln();
            let d = v - previous[k];
            previous[k] = v;
            if k >= high_lo {
                he += m[k] * m[k];
            }
            if d > 0.0 {
                a += d;
            }
            let band = if k <= low_top {
                Some(0)
            } else if k >= high_lo {
                Some(2)
            } else {
                (mid_lo..=mid_hi).contains(&k).then_some(1)
            };
            if let Some(b) = band {
                bands[b] += p[k] * p[k];
            }
            let v = (1.0 + 1000.0 * p[k]).ln();
            let d = v - previous_drums[k];
            previous_drums[k] = v;
            if d <= 0.0 {
                continue;
            }
            if k <= low_top {
                l += d;
            } else if k >= high_lo {
                h += d;
            } else if (mid_lo..=mid_hi).contains(&k) {
                md += d;
            }
        }
        all.push(a);
        low.push(l);
        mid.push(md);
        high.push(h);
        high_energy.push(he);
        drum_energy.push(bands);
    }
    drop((mags, drums));
    let (onset, kick, snare, hat) = (detrend(&all, 16), detrend(&low, 16), detrend(&mid, 16), detrend(&high, 16));
    let at = |a: &[f32], t: f64| -> f32 {
        let i = (t * fps).round();
        if i < 0.0 || i as usize >= a.len() {
            0.0
        } else {
            a[i as usize]
        }
    };
    let peak = |a: &[f32], t: f64| -> f32 { (-2..=2).map(|d| at(a, t + d as f64 / fps)).fold(0.0, f32::max) };

    // Tempo: the strongest repetition in the onsets between 60 and 200 bpm (weighted
    // toward 110, where most songs are), then a fine fit of a steady beat grid.
    // The onsets' repetition at a lag in frames, between whole frames by interpolation
    // (a whole-frame lag is up to 2 bpm off, and differs with the rate).
    // Lags up to four beats at 60 bpm.
    let lag_sums: Vec<f64> = (0..=fps.ceil() as usize * 4 + 2)
        .map(|lag| (0..onset.len().saturating_sub(lag)).map(|i| (onset[i] * onset[i + lag]) as f64).sum())
        .collect();
    let repetition = |lag: f64| -> f64 {
        let (whole, part) = (lag.floor() as usize, lag.fract());
        match (lag_sums.get(whole), lag_sums.get(whole + 1)) {
            (Some(a), Some(b)) => a * (1.0 - part) + b * part,
            _ => 0.0,
        }
    };
    let mut candidates: Vec<(f64, f64)> = (600..=2000)
        .map(|tenths| {
            let bpm = tenths as f64 / 10.0;
            let lag = 60.0 / bpm * fps;
            // The beat repeats over two and four beats too; an off-beat lag does not.
            let sum = repetition(lag) + 0.5 * repetition(2.0 * lag) + 0.25 * repetition(4.0 * lag);
            let weight = (-0.5 * (bpm / 110.0).log2().powi(2) / 0.8).exp();
            (bpm, sum * weight)
        })
        .collect();
    candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
    let rough = candidates[0].0;
    let grid_score = |a: &[f32], bpm: f64, phase: f64| -> f32 {
        let beat = 60.0 / bpm;
        let mut t = phase;
        let mut sum = 0.0;
        while t < seconds {
            sum += at(a, t);
            t += beat;
        }
        sum
    };
    let (mut bpm, mut phase, mut best) = (rough, 0.0, f32::MIN);
    let mut b = rough * 0.97;
    while b <= rough * 1.03 {
        let beat = 60.0 / b;
        let mut p = 0.0;
        while p < beat {
            let s = grid_score(&onset, b, p);
            if s > best {
                (bpm, phase, best) = (b, p, s);
            }
            p += 0.005;
        }
        b += 0.01;
    }
    // Parts that move in 8ths start notes on and off the beat alike, so the onsets can
    // settle half a beat off. The kick lands on the beat: let it choose between the two.
    let other = (phase + 30.0 / bpm) % (60.0 / bpm);
    if grid_score(&kick, bpm, other) > 1.25 * grid_score(&kick, bpm, phase) {
        phase = other;
    }
    // A tempo within a hair of a whole number is that number (songs come from a grid).
    if (bpm - bpm.round()).abs() < 0.06 {
        bpm = bpm.round();
    }
    let beat = 60.0 / bpm;
    // Start the grid at the first beat, even a hair before 0 s.
    let mut beats = Vec::new();
    let mut t = phase;
    if t - beat > -0.12 * beat {
        t -= beat;
    }
    while t < seconds {
        beats.push(t);
        t += beat;
    }

    // Pitch classes over time (for chords and the key) and loudness.
    const CH_N: usize = 8192;
    const CH_HOP: usize = 1024;
    let class: Vec<Option<usize>> = (0..CH_N / 2)
        .map(|k| {
            let hz = k as f64 * sr / CH_N as f64;
            if !(55.0..=2100.0).contains(&hz) {
                return None;
            }
            let midi = 69.0 + 12.0 * (hz / 440.0).log2();
            Some((midi.round() as i64).rem_euclid(12) as usize)
        })
        .collect();
    let (mut chroma, mut energy) = (Vec::new(), Vec::new());
    spectra(&x, CH_N, CH_HOP, |_, m| {
        let mut c = [0f32; 12];
        let mut e = 0f32;
        for k in 1..CH_N / 2 {
            e += m[k] * m[k];
            if let Some(pc) = class[k] {
                c[pc] += m[k];
            }
        }
        chroma.push(c);
        energy.push(e);
    });
    let frames = |t0: f64, t1: f64| -> std::ops::Range<usize> {
        // A frame's centre is (i * hop + n / 2) / sr.
        let first = ((t0 * sr - (CH_N / 2) as f64) / CH_HOP as f64).ceil().max(0.0) as usize;
        let last = (((t1 * sr - (CH_N / 2) as f64) / CH_HOP as f64).ceil().max(0.0) as usize).min(chroma.len());
        first.min(last)..last
    };
    let chroma_in = |t0: f64, t1: f64| -> [f32; 12] {
        let mut c = [0f32; 12];
        for i in frames(t0, t1) {
            for j in 0..12 {
                c[j] += chroma[i][j];
            }
        }
        c
    };

    // Bar lines: the count of four where single chords fill the half bars and whole bars
    // best (chords change on bar lines, and often halfway), with the kick deciding close
    // calls (a kick on 1 and 3 alone cannot tell the bar line from the middle of the bar).
    let mut kick_at = [0f64; 4];
    for (i, b) in beats.iter().enumerate() {
        kick_at[i % 4] += at(&kick, *b) as f64;
    }
    let fit_from = |offset: usize, span: usize| -> f64 {
        let mut sum = 0.0;
        let mut count = 0;
        let mut i = offset;
        while i + span < beats.len() {
            if let Some((_, f)) = scored_chord(&chroma_in(beats[i], beats[i + span]), None) {
                sum += f as f64;
                count += 1;
            }
            i += span;
        }
        if count == 0 {
            0.0
        } else {
            sum / count as f64
        }
    };
    let kick_total = kick_at.iter().sum::<f64>().max(1e-12);
    // Chords change on bar lines: how far each beat's pitch classes move from the beat
    // before's. Chords a third apart blend into a fuller chord across a bar line (Gm and
    // Eb read as Ebmaj7), so the fit alone cannot always tell the bar line from the
    // beats around it; the change can.
    let mut change_at = [0f64; 4];
    let unit = |c: [f32; 12]| -> [f64; 12] {
        let norm = c.iter().map(|v| (*v as f64).powi(2)).sum::<f64>().sqrt().max(1e-12);
        c.map(|v| v as f64 / norm)
    };
    for i in 1..beats.len().saturating_sub(1) {
        let (before, here) = (unit(chroma_in(beats[i - 1], beats[i])), unit(chroma_in(beats[i], beats[i + 1])));
        change_at[i % 4] += 1.0 - before.iter().zip(&here).map(|(a, b)| a * b).sum::<f64>();
    }
    let change_total = change_at.iter().sum::<f64>().max(1e-12);
    let down_score = |p: usize| fit_from(p, 2) + fit_from(p, 4) + 0.5 * kick_at[p] / kick_total + change_at[p] / change_total;
    let down = (0..4).max_by(|a, b| down_score(*a).total_cmp(&down_score(*b))).unwrap_or(0);

    // The bars.
    let mut raw = Vec::new();
    let mut i = down;
    while i + 4 <= beats.len() {
        let start = beats[i];
        let end = beats.get(i + 4).copied().unwrap_or(start + 4.0 * beat);
        let middle = beats[i + 2];
        let range = frames(start, end);
        let loud = if range.is_empty() { 0.0 } else { range.clone().map(|f| energy[f] as f64).sum::<f64>() / range.len() as f64 };
        let (h0, h1) = (((start * fps) as usize).min(high_energy.len()), ((end * fps) as usize).min(high_energy.len()));
        let bright = if h1 > h0 { high_energy[h0..h1].iter().map(|v| *v as f64).sum::<f64>() / (h1 - h0) as f64 } else { 0.0 };
        let drums: [f64; 3] = std::array::from_fn(|b| {
            if h1 > h0 {
                drum_energy[h0..h1].iter().map(|e| e[b] as f64).sum::<f64>() / (h1 - h0) as f64
            } else {
                0.0
            }
        });
        let grid = |a: &[f32]| -> [f32; 16] { std::array::from_fn(|s| peak(a, start + s as f64 * beat / 4.0)) };
        raw.push((start, loud, bright, [chroma_in(start, middle), chroma_in(middle, end)], grid(&kick), grid(&snare), grid(&hat), drums));
        i += 4;
    }
    if raw.len() < 2 {
        return Err("Too short: salt needs at least two bars to hear a song".into());
    }
    let loudest = raw.iter().map(|r| r.1).fold(0.0, f64::max);
    let brightest = raw.iter().map(|r| r.2).fold(0.0, f64::max);
    let drums_top: [f64; 3] = std::array::from_fn(|b| raw.iter().map(|r| r.7[b]).fold(0.0, f64::max).max(1e-12));

    // The key, from the pitch classes and a first guess at the chords, then the chords
    // again, now leaning toward the key's own.
    let mut total = [0f64; 12];
    for c in &chroma {
        for j in 0..12 {
            total[j] += c[j] as f64;
        }
    }
    let first_guess: Vec<Chord> = raw.iter().flat_map(|r| r.3.iter().filter_map(|c| best_chord(c, None))).collect();
    let ranked = rank_keys(&total, &first_guess);
    let key = ranked[0].0;
    let other_keys = ranked.iter().skip(1).take(2).map(|(k, _)| *k).collect();

    let bars: Vec<BarHeard> = raw
        .into_iter()
        .map(|(start, loud, bright, halves, k, s, h, drums)| {
            let mut chroma = [0f32; 12];
            for j in 0..12 {
                chroma[j] = halves[0][j] + halves[1][j];
            }
            BarHeard {
                start,
                loudness: db(loud / loudest.max(1e-12)),
                hats: db(bright / brightest.max(1e-12)),
                chords: [best_chord(&halves[0], Some(key)), best_chord(&halves[1], Some(key))],
                kick: k,
                snare: s,
                hat: h,
                drum_levels: std::array::from_fn(|b| db(drums[b] / drums_top[b])),
                chroma,
            }
        })
        .collect();
    let parts = find_parts(&bars);
    Ok(Listening { bpm, first_downbeat: beats[down], seconds, key, other_keys, bars, parts, melody: None, bass: None })
}

/// How different two stretches of bars sound: loudness, brightness and harmony.
fn difference(a: &[BarHeard], b: &[BarHeard]) -> f64 {
    let mean = |bars: &[BarHeard]| -> (f64, f64, [f64; 12]) {
        let n = bars.len().max(1) as f64;
        let mut c = [0f64; 12];
        for bar in bars {
            let sum: f32 = bar.chroma.iter().sum::<f32>().max(1e-9);
            for (total, v) in c.iter_mut().zip(&bar.chroma) {
                *total += (v / sum) as f64 / n;
            }
        }
        (bars.iter().map(|b| b.loudness).sum::<f64>() / n, bars.iter().map(|b| b.hats.max(-40.0)).sum::<f64>() / n, c)
    };
    let (la, ha, ca) = mean(a);
    let (lb, hb, cb) = mean(b);
    let harmony: f64 = (0..12).map(|j| (ca[j] - cb[j]).abs()).sum();
    (la - lb).abs() / 5.0 + (ha - hb).abs() / 5.0 + harmony * 4.0
}

/// Split the bars where the sound changes, and label the parts that sound alike.
fn find_parts(bars: &[BarHeard]) -> Vec<Part> {
    let n = bars.len();
    // Novelty at each bar line: the four bars before against the four after.
    let novelty: Vec<f64> = (0..=n)
        .map(|i| {
            if i == 0 || i == n {
                return 0.0;
            }
            let before = &bars[i.saturating_sub(4)..i];
            let after = &bars[i..(i + 4).min(n)];
            difference(before, after)
        })
        .collect();
    let mut cuts = vec![0];
    // A fade in: the first bar well under the next.
    let fade_in = n > 2 && bars[0].loudness < bars[1].loudness - 4.0;
    if fade_in {
        cuts.push(1);
    }
    let fade_out = n > 3 && bars[n - 1].loudness < bars[n - 2].loudness - 6.0;
    let mean = novelty.iter().sum::<f64>() / novelty.len() as f64;
    let threshold = (mean * 0.9).max(0.8);
    for i in 2..n.saturating_sub(1) {
        let local_max = (i.saturating_sub(2)..=(i + 2).min(n)).all(|j| novelty[j] <= novelty[i]);
        if local_max && novelty[i] > threshold && i - cuts.last().copied().unwrap_or(0) >= 2 {
            cuts.push(i);
        }
    }
    if fade_out && cuts.last().copied() != Some(n - 1) && n - 1 - cuts.last().copied().unwrap_or(0) >= 1 {
        cuts.push(n - 1);
    }
    cuts.push(n);
    cuts.dedup();

    // Label: a part sounds like an earlier one if they differ little.
    let mut parts: Vec<Part> = Vec::new();
    let mut labels: Vec<(usize, usize)> = Vec::new(); // (first bar, bars) of each label's first part
    for w in cuts.windows(2) {
        let (first, count) = (w[0], w[1] - w[0]);
        let this = &bars[first..first + count];
        let fade = if fade_in && first == 0 {
            Some(Fade::In)
        } else if fade_out && first + count == n && count == 1 {
            Some(Fade::Out)
        } else {
            None
        };
        let same = if fade.is_some() {
            None
        } else {
            labels
                .iter()
                .enumerate()
                .map(|(label, (f, c))| (label, difference(this, &bars[*f..*f + *c])))
                .filter(|(_, d)| *d < 0.9)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(label, _)| label)
        };
        let label = same.unwrap_or_else(|| {
            labels.push((first, count));
            labels.len() - 1
        });
        parts.push(Part { first, bars: count, label, fade });
    }
    parts
}

fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0);
    format!("{}:{:04.1}", (seconds / 60.0) as u32, seconds % 60.0)
}

fn part_name(label: usize) -> String {
    let letters = "abcdefghijklmnopqrstuvwxyz";
    letters.chars().nth(label % 26).map(|c| format!("part_{}", c)).unwrap_or_else(|| format!("part_{}", label))
}

/// A drum row as a pattern: hits where the onsets are strong against the row's own peak.
/// For the snare, `other` is the kick and `hats` the hats: their attacks leak into the
/// snare's band, so it needs a clear hit of its own where they play.
fn pattern(row: &[f32; 16], other: Option<&[f32; 16]>) -> Option<String> {
    pattern_with(row, other, None)
}

fn pattern_with(row: &[f32; 16], other: Option<&[f32; 16]>, hats: Option<&[f32; 16]>) -> Option<String> {
    let top = row.iter().copied().fold(0.0, f32::max);
    if top <= 1e-6 {
        return None;
    }
    let mut out = String::new();
    let mut hits = 0;
    for s in 0..16 {
        let v = row[s] / top;
        // A snare row also catches the kick's attack: skip steps the kick owns.
        let shadowed = other.is_some_and(|o| {
            let otop = o.iter().copied().fold(0.0, f32::max).max(1e-9);
            o[s] / otop > 0.7
        });
        let hat_shadow = hats.is_some_and(|h| {
            let htop = h.iter().copied().fold(0.0, f32::max).max(1e-9);
            h[s] / htop > 0.6 && v < 0.75
        });
        let floor = if other.is_some() { 0.55 } else { 0.45 };
        let c = if shadowed || hat_shadow || v < floor {
            '.'
        } else if v > 0.85 && other.is_some() {
            'X'
        } else {
            hits += 1;
            'x'
        };
        if c == 'X' {
            hits += 1;
        }
        out.push(c);
    }
    (hits > 0).then_some(out)
}

impl Listening {
    /// The kick, snare and hat patterns of each kind of part. A part gets a kick or hats
    /// only when they are within 8 dB of the part where they are loudest (so a synth's
    /// attacks in a part without drums are not taken for them), and a snare only next to
    /// a kick or hats (synths fill the snare's band, so its level alone cannot tell).
    fn drum_patterns(&self, label: usize) -> [Option<String>; 3] {
        let level = |label: usize, band: usize| -> f64 {
            let bars: Vec<&BarHeard> =
                self.parts.iter().filter(|p| p.label == label).flat_map(|p| &self.bars[p.first..p.first + p.bars]).collect();
            bars.iter().map(|b| b.drum_levels[band]).sum::<f64>() / bars.len().max(1) as f64
        };
        let labels = self.parts.iter().map(|p| p.label).max().map_or(0, |m| m + 1);
        let sounds = |band: usize| level(label, band) >= (0..labels).map(|l| level(l, band)).fold(f64::MIN, f64::max) - 8.0;
        let (kick, snare, hat) = (self.average(label, |b| b.kick), self.average(label, |b| b.snare), self.average(label, |b| b.hat));
        let (has_kick, has_hats) = (sounds(0), sounds(2));
        [
            pattern(&kick, None).filter(|_| has_kick),
            pattern_with(&snare, Some(&kick), Some(&hat)).filter(|_| has_kick || has_hats),
            pattern(&hat, None).filter(|_| has_hats),
        ]
    }

    fn average(&self, label: usize, row: impl Fn(&BarHeard) -> [f32; 16]) -> [f32; 16] {
        let mut sum = [0f32; 16];
        for part in self.parts.iter().filter(|p| p.label == label) {
            for bar in &self.bars[part.first..part.first + part.bars] {
                let r = row(bar);
                let top = r.iter().copied().fold(0.0, f32::max).max(1e-9);
                for s in 0..16 {
                    sum[s] += r[s] / top;
                }
            }
        }
        sum
    }

    fn chord_text(&self, bar: &BarHeard) -> String {
        let name = |c: &Option<Chord>| c.map(|c| c.name(self.key)).unwrap_or_else(|| "-".into());
        format!("{:<7} | {:<7}", name(&bar.chords[0]), name(&bar.chords[1]))
    }

    /// What salt heard, for a reader who cannot listen: tempo, key, parts, every bar's
    /// loudness and chords, and the drum pattern of each kind of part.
    pub fn report(&self) -> String {
        let mut r = String::new();
        let _ = writeln!(
            r,
            "{} long. Tempo {} bpm (4/4 assumed), bar 1 starts at {:.2} s. Key {} (next likely: {}).",
            clock(self.seconds),
            trim(self.bpm),
            self.first_downbeat,
            self.key.name(),
            self.other_keys.iter().map(|k| k.name()).collect::<Vec<_>>().join(", ")
        );
        let _ = writeln!(r, "\nPARTS (parts with the same name sound alike)");
        for p in &self.parts {
            let bar = &self.bars[p.first];
            let loud = self.bars[p.first..p.first + p.bars].iter().map(|b| b.loudness).sum::<f64>() / p.bars as f64;
            let hats = self.bars[p.first..p.first + p.bars].iter().map(|b| b.hats).sum::<f64>() / p.bars as f64;
            let fade = match p.fade {
                Some(Fade::In) => "  fades in",
                Some(Fade::Out) => "  fades out",
                None => "",
            };
            let _ = writeln!(
                r,
                "  bars {:>3}-{:<3} {}  {:<7} {:>2} bars  {:>5.1} dB  hats {:>5.1} dB{}",
                p.first + 1,
                p.first + p.bars,
                clock(bar.start),
                part_name(p.label),
                p.bars,
                loud,
                hats,
                fade
            );
        }
        let _ = writeln!(r, "\nDRUMS (16ths, averaged over each kind of part)");
        let labels = self.parts.iter().map(|p| p.label).max().map_or(0, |m| m + 1);
        for label in 0..labels {
            let [kick, snare, hat] = self.drum_patterns(label).map(|p| p.unwrap_or_else(|| "-".into()));
            let _ = writeln!(r, "  {:<7} kick {}  snare {}  hats {}", part_name(label), kick, snare, hat);
        }
        let _ = writeln!(r, "\nBARS (time, loudness and hats in dB, chord in each half)");
        for (i, bar) in self.bars.iter().enumerate() {
            let _ = writeln!(r, "  {:>3}  {}  {:>5.1}  {:>5.1}  {}", i + 1, clock(bar.start), bar.loudness, bar.hats, self.chord_text(bar));
        }
        if let Some(m) = &self.melody {
            let _ = writeln!(
                r,
                "\nLEAD (the line salt took for the vocal or lead synth, in 16ths from bar 1; {} notes, tuned {:+.0} cents)",
                m.notes.len(),
                m.tuning_cents
            );
            for (i, _) in self.bars.iter().enumerate() {
                let line: Vec<String> = m
                    .notes
                    .iter()
                    .filter(|n| (n.start / 4.0).floor() as usize == i)
                    .map(|n| format!("{}@{}", note_name(n.midi, self.key), trim_beat(n.start % 4.0 + 1.0)))
                    .collect();
                if !line.is_empty() {
                    let _ = writeln!(r, "  {:>3}  {}", i + 1, line.join(" "));
                }
            }
        }
        r.push_str(
            "\nNot heard: the bass under a pitched 808 (the sketch plays chord roots with the kick), and the sounds themselves. The lead is the strongest steady line in the middle of the mix: where another part is louder, salt follows that part instead, and harmonies and ad-libs are not separated.\n",
        );
        r
    }

    /// A salt song to start from: each kind of part becomes a section with its chords
    /// (Rhodes), a bass on the chord roots with the kick, and its drum pattern, played in
    /// the order heard.
    pub fn to_salt(&self, title: &str) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "// {}: a sketch from listening to the recording ({}).", title, clock(self.seconds));
        let _ = writeln!(s, "// Heard: the tempo, key, chords, drums, the lead line and where the parts change.");
        let _ = writeln!(s, "// Not heard: the real bass line under the 808, the sounds. Check the lead by ear.");
        let _ = writeln!(s, "bpm {}\nkey {}\nreverb 0.25\n", trim(self.bpm), self.key.name());
        s.push_str("instrument keys = ship_rhodes or epiano\ninstrument low  = ship_bass or bass\n\n");
        let loudest_part = self
            .parts
            .iter()
            .map(|p| self.bars[p.first..p.first + p.bars].iter().map(|b| b.loudness).sum::<f64>() / p.bars as f64)
            .fold(f64::MIN, f64::max);
        let labels = self.parts.iter().map(|p| p.label).max().map_or(0, |m| m + 1);
        let mut sections = Vec::new();
        for label in 0..labels {
            let Some(first) = self.parts.iter().find(|p| p.label == label) else { continue };
            let name = part_name(label);
            let bars = &self.bars[first.first..first.first + first.bars];
            let [kick_pattern, snare_pattern, hat_pattern] = self.drum_patterns(label);
            let loud = bars.iter().map(|b| b.loudness).sum::<f64>() / bars.len() as f64;
            let mark = match loudest_part - loud {
                d if d < 3.0 => "f",
                d if d < 7.0 => "mf",
                d if d < 11.0 => "mp",
                _ => "p",
            };
            // Chords and bass, four bars to a phrase.
            let mut chord_phrases = Vec::new();
            let mut bass_phrases = Vec::new();
            let mut lead_phrases = Vec::new();
            let lead = self.melody.as_ref().filter(|m| m.has_notes_in(first.first..first.first + first.bars));
            for (n, chunk) in bars.chunks(4).enumerate() {
                let mut chords = String::new();
                let mut bass = String::new();
                for bar in chunk {
                    chords.push_str(&self.chord_bar(bar));
                    chords.push_str(" | ");
                    bass.push_str(&self.bass_bar(bar, kick_pattern.as_deref()));
                    bass.push_str(" | ");
                }
                let (cn, bn) = (format!("{}_chords{}", name, n + 1), format!("{}_bass{}", name, n + 1));
                let _ = writeln!(s, "phrase {} = {}", cn, chords.trim_end());
                let _ = writeln!(s, "phrase {} = {}", bn, compact(bass.trim_end()));
                chord_phrases.push(cn);
                bass_phrases.push(bn);
                if let Some(m) = lead {
                    let at = first.first + n * 4;
                    let text: Vec<String> = (at..at + chunk.len()).map(|b| m.bar_text(b, self.key)).collect();
                    let ln = format!("{}_lead{}", name, n + 1);
                    let _ = writeln!(s, "phrase {} = {} |", ln, compact(&text.join(" | ")));
                    lead_phrases.push(ln);
                }
            }
            let (open, close) = match first.fade {
                Some(Fade::In) => ("pp < ".to_string(), format!(" {}", mark)),
                Some(Fade::Out) => (format!("{} > ", mark), " pp".to_string()),
                None => (format!("{} ", mark), String::new()),
            };
            let mut section = format!("section {}\n", name);
            let _ = writeln!(section, "  keys  octave 3 volume 0.6 {}{}{}", open, chord_phrases.join(" "), close);
            let _ = writeln!(section, "  low   volume 0.9 {}{}{}", open, bass_phrases.join(" "), close);
            if !lead_phrases.is_empty() {
                let _ = writeln!(section, "  saw   volume 0.5 {}{}{}", open, lead_phrases.join(" "), close);
            }
            if first.fade.is_none() {
                if let Some(p) = &kick_pattern {
                    let _ = writeln!(section, "  kick  \"{}\"", p);
                }
                if let Some(p) = &snare_pattern {
                    let _ = writeln!(section, "  snare \"{}\"", p);
                }
            }
            if let Some(p) = &hat_pattern {
                let _ = writeln!(section, "  hihat \"{}\"", p);
            }
            section.push_str("end_section\n");
            sections.push(section);
        }
        s.push('\n');
        for section in sections {
            s.push_str(&section);
            s.push('\n');
        }
        let order: Vec<String> = self.parts.iter().map(|p| part_name(p.label)).collect();
        let _ = writeln!(s, "play {}", order.join(" "));
        s
    }

    /// The whole song as heard, bar for bar (not part by part): the lead and bass lines
    /// and the chords, for checking against the recording or as a transcription.
    pub fn lines_to_salt(&self, title: &str) -> String {
        let mut s = String::new();
        let _ = writeln!(
            s,
            "// {}: the lines salt heard, bar for bar ({}). Bar 1 is {:.2} s into the recording.",
            title,
            clock(self.seconds),
            self.first_downbeat
        );
        let _ = writeln!(s, "bpm {}\nkey {}\nreverb 0.2\n", trim(self.bpm), self.key.name());
        s.push_str("instrument keys = ship_rhodes or epiano\n\n");
        let bars = self.bars.len();
        let mut lines: Vec<(String, String)> = Vec::new();
        for (name, line) in [("lead", self.melody.as_ref()), ("bass", self.bass.as_ref())] {
            let Some(m) = line else { continue };
            let mut phrases = Vec::new();
            for at in (0..bars).step_by(4) {
                let text: Vec<String> = (at..(at + 4).min(bars)).map(|b| m.bar_text(b, self.key)).collect();
                let pn = format!("{}{}", name, at / 4 + 1);
                let _ = writeln!(s, "phrase {} = {} |", pn, compact(&text.join(" | ")));
                phrases.push(pn);
            }
            lines.push((name.to_string(), phrases.join(" ")));
        }
        let mut chords = Vec::new();
        for at in (0..bars).step_by(4) {
            let text: Vec<String> = self.bars[at..(at + 4).min(bars)].iter().map(|b| self.chord_bar(b)).collect();
            let pn = format!("chords{}", at / 4 + 1);
            let _ = writeln!(s, "phrase {} = {} |", pn, text.join(" | "));
            chords.push(pn);
        }
        let _ = writeln!(s, "\nsection song");
        for (name, phrases) in &lines {
            let sound = if name == "lead" { "saw   volume 0.6" } else { "bass  octave 2 volume 0.8" };
            let _ = writeln!(s, "  {} {}", sound, phrases);
        }
        let _ = writeln!(s, "  keys  octave 3 volume 0.4 {}", chords.join(" "));
        s.push_str("end_section\n");
        s
    }

    /// One bar of chords: a whole note, or two halves when the chord changes.
    fn chord_bar(&self, bar: &BarHeard) -> String {
        match bar.chords {
            [Some(a), Some(b)] if a == b => format!("w{{{}}}", a.name(self.key)),
            [Some(a), Some(b)] => format!("h{{{}}} h{{{}}}", a.name(self.key), b.name(self.key)),
            [Some(a), None] | [None, Some(a)] => format!("w{{{}}}", a.name(self.key)),
            [None, None] => "w_".to_string(),
        }
    }

    /// One bar of bass: the chord's root (C2 to B2) on every kick, held to the next one.
    fn bass_bar(&self, bar: &BarHeard, kick: Option<&str>) -> String {
        let mut starts: Vec<usize> =
            kick.map(|k| k.char_indices().filter(|(_, c)| *c != '.').map(|(i, _)| i).collect()).unwrap_or_default();
        if starts.is_empty() || starts[0] != 0 {
            starts.insert(0, 0);
        }
        let mut events = Vec::new();
        for (n, &step) in starts.iter().enumerate() {
            let end = starts.get(n + 1).copied().unwrap_or(16);
            let chord = bar.chords[if step < 8 { 0 } else { 1 }].or(bar.chords[0]).or(bar.chords[1]);
            let pitch = chord.map(|c| 36 + c.root as i32);
            events.push((pitch, (end - step) as f64 / 4.0));
        }
        write_bar(&events, self.key)
    }
}

/// Notes and rests (None) with lengths in beats, as salt text. A length salt cannot
/// write in one note becomes the longest that fits, then rests.
fn write_bar(events: &[(Option<i32>, f64)], key: Key) -> String {
    let mut out = Vec::new();
    for (pitch, beats) in events {
        let mut left = *beats;
        let mut first = true;
        while left > 0.124 {
            let Some((len, letter)) = LENGTHS.iter().find(|(l, _)| *l <= left + 1e-6) else { break };
            let name = match (pitch, first) {
                (Some(p), true) => note_name(*p, key),
                _ => "_".to_string(),
            };
            out.push(format!("{}{}", letter, name));
            left -= len;
            first = false;
        }
    }
    out.join(" ")
}

/// Notes written with a length only where it changes: `eC5 eD5 qE5` becomes `eC5 D5 qE5`.
fn compact(phrase: &str) -> String {
    let mut last = String::new();
    let mut out = Vec::new();
    for token in phrase.split_whitespace() {
        let length_end = token.find(|c: char| !matches!(c, 'w' | 'h' | 'q' | 'e' | 's' | '.')).unwrap_or(token.len());
        let (length, rest) = token.split_at(length_end);
        if length.is_empty() || rest.is_empty() || rest.starts_with('{') {
            out.push(token.to_string());
            continue;
        }
        if length == last {
            out.push(rest.to_string());
        } else {
            last = length.to_string();
            out.push(token.to_string());
        }
    }
    out.join(" ")
}

fn note_name(midi: i32, key: Key) -> String {
    format!("{}{}", key.names()[midi.rem_euclid(12) as usize], midi.div_euclid(12) - 1)
}

/// 104 for 104.0, else one decimal.
fn trim(bpm: f64) -> String {
    if (bpm - bpm.round()).abs() < 1e-9 {
        format!("{}", bpm.round() as i64)
    } else {
        format!("{:.1}", bpm)
    }
}

// ---- one voice -----------------------------------------------------------------------------

/// One note of a melody.
#[derive(Clone, Debug, PartialEq)]
pub struct MelodyNote {
    /// MIDI note number (60 = C4).
    pub midi: i32,
    /// Beats from the start of bar 1, on the 16th-note grid.
    pub start: f64,
    /// Length in beats, on the 16th-note grid.
    pub beats: f64,
    /// Where it was heard, in seconds.
    pub seconds: (f64, f64),
}

/// A melody salt followed in a recording of one voice.
#[derive(Clone, Debug)]
pub struct Melody {
    pub bpm: f64,
    /// Whether the tempo was given (else guessed from the notes).
    pub bpm_given: bool,
    pub key: Key,
    /// How far the voice sat from A440, in cents (a hum is rarely exactly in tune);
    /// the notes are named after taking this out.
    pub tuning_cents: f64,
    pub notes: Vec<MelodyNote>,
}

/// Follow one voice in an audio file. `bpm` sets the tempo (else salt guesses it).
pub fn melody_file(path: &Path, bpm: Option<f64>, from: Option<f64>, to: Option<f64>) -> Result<Melody, String> {
    let (audio, rate) = read_part(path, from, to)?;
    melody(&audio, rate, bpm)
}

/// The fundamental of one frame by YIN (de Cheveigné and Kawahara), between 60 and
/// 1100 Hz, with how clearly it is pitched (0 = clean, 1 = noise).
fn yin(x: &[f32], start: usize, window: usize, min_lag: usize, max_lag: usize) -> (f64, f64) {
    let mut d = vec![0f64; max_lag + 2];
    for lag in 1..=max_lag + 1 {
        let mut sum = 0.0;
        for i in start..start + window {
            let diff = (x[i] - x[i + lag]) as f64;
            sum += diff * diff;
        }
        d[lag] = sum;
    }
    // Cumulative mean normalised difference.
    let mut cmnd = vec![1.0f64; max_lag + 2];
    let mut running = 0.0;
    for lag in 1..=max_lag + 1 {
        running += d[lag];
        cmnd[lag] = if running > 0.0 { d[lag] * lag as f64 / running } else { 1.0 };
    }
    let mut chosen = None;
    for lag in min_lag..=max_lag {
        if cmnd[lag] < 0.15 {
            let mut l = lag;
            while l < max_lag && cmnd[l + 1] < cmnd[l] {
                l += 1;
            }
            chosen = Some(l);
            break;
        }
    }
    let lag = chosen.unwrap_or_else(|| (min_lag..=max_lag).min_by(|a, b| cmnd[*a].total_cmp(&cmnd[*b])).unwrap_or(min_lag));
    let (a, b, c) = (cmnd[lag - 1], cmnd[lag], cmnd[lag + 1]);
    let denom = a - 2.0 * b + c;
    // A parabola through a minimum moves it less than a lag either way; anywhere else (a
    // lag at the edge of the range) it could throw the pitch anywhere, even past zero.
    let shift = if b <= a && b <= c && denom > 1e-12 { (0.5 * (a - c) / denom).clamp(-1.0, 1.0) } else { 0.0 };
    let refined = lag as f64 + shift;
    (refined, cmnd[lag])
}

/// Follow one voice: mono `audio` at `rate`. `bpm` sets the tempo (else salt guesses
/// it from where the notes start, preferring tempos near 100).
pub fn melody(audio: &[f32], rate: u32, bpm: Option<f64>) -> Result<Melody, String> {
    usable(rate, bpm, 0.0)?;
    let (pitch, level, fps) = voice_frames(audio, rate);
    let (merged, offset) = notes_from_frames(pitch, &level, fps, SOLO)?;
    // Tempo: the given one, or the one whose 8th-note grid the starts fit best.
    let starts: Vec<f64> = merged.iter().map(|n| n.0 - merged[0].0).collect();
    let (bpm, bpm_given) = match bpm {
        Some(b) => (b, true),
        None => (guess_tempo(&starts), false),
    };
    Ok(place(&merged, bpm, bpm_given, merged[0].0, offset))
}

/// Follow one voice sung along with a song: `bar_one` is where the song's bar 1 falls in
/// the recording, in seconds (negative when the recording started later in the song), so
/// the notes land on the song's own bars.
pub fn melody_on_grid(audio: &[f32], rate: u32, bpm: f64, bar_one: f64) -> Result<Melody, String> {
    usable(rate, Some(bpm), bar_one)?;
    let (pitch, level, fps) = voice_frames(audio, rate);
    let (merged, offset) = notes_from_frames(pitch, &level, fps, SOLO)?;
    Ok(place(&merged, bpm, true, bar_one, offset))
}

/// Refuse what the listening cannot work with: rates too low to hold a voice (or absurdly
/// high), and tempos or starting points that would spread the notes over millions of bars.
fn usable(rate: u32, bpm: Option<f64>, bar_one: f64) -> Result<(), String> {
    if !(4_000..=768_000).contains(&rate) {
        return Err(format!("A recording at {} Hz is not something salt can listen to (4000 Hz or more)", rate));
    }
    if let Some(b) = bpm.filter(|b| !(20.0..=400.0).contains(b)) {
        return Err(format!("A tempo of {} bpm is out of range: give one between 20 and 400", b));
    }
    if !(-86_400.0..=86_400.0).contains(&bar_one) {
        return Err(format!("Bar 1 at {} s is out of range", bar_one));
    }
    Ok(())
}

/// The one pitch a recording holds (fractional MIDI, 60 Hz to 1.1 kHz): the median of
/// its loud voiced frames, when most of them agree. None for drums, noise and chords.
pub(crate) fn steady_pitch(audio: &[f32], rate: u32) -> Option<f64> {
    let (pitch, level, _) = voice_frames(audio, rate);
    let loudest = level.iter().copied().fold(0.0, f64::max);
    let mut heard: Vec<f64> = pitch.iter().zip(&level).filter(|(_, l)| **l >= loudest * 0.1).filter_map(|(p, _)| *p).collect();
    if heard.len() < 5 {
        return None;
    }
    heard.sort_by(f64::total_cmp);
    let middle = heard[heard.len() / 2];
    let agree = heard.iter().filter(|p| (*p - middle).abs() < 0.5).count();
    (agree * 2 >= heard.len()).then_some(middle)
}

/// The pitch (fractional MIDI, by YIN) and loudness of one voice, frame by frame.
fn voice_frames(audio: &[f32], rate: u32) -> (Vec<Option<f64>>, Vec<f64>, f64) {
    let (x, sr) = decimate(audio, rate);
    const HOP: usize = 256;
    const WINDOW: usize = 512;
    let (min_lag, max_lag) = ((sr / 1100.0).floor() as usize, (sr / 60.0).ceil() as usize);
    let fps = sr / HOP as f64;
    let mut pitch: Vec<Option<f64>> = Vec::new();
    let mut level: Vec<f64> = Vec::new();
    let mut start = 0;
    while start + WINDOW + max_lag + 2 < x.len() {
        let rms = (x[start..start + WINDOW].iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / WINDOW as f64).sqrt();
        let (lag, aperiodic) = yin(&x, start, WINDOW, min_lag.max(2), max_lag);
        level.push(rms);
        pitch.push(Some(69.0 + 12.0 * (sr / lag / 440.0).log2()).filter(|p| aperiodic < 0.3 && p.is_finite()));
        start += HOP;
    }
    (pitch, level, fps)
}

/// How notes are told apart in a line of pitches.
#[derive(Clone, Copy)]
struct NoteRules {
    /// Frames quieter than this share of the loudest are silence.
    gate: f64,
    /// A held pitch starts again when the level dips below `dip` of the note's peak and
    /// rises `rise` times over the dip.
    dip: f64,
    rise: f64,
    /// The shortest note, in seconds.
    shortest: f64,
}

/// One voice alone: every dip and rise is the singer.
const SOLO: NoteRules = NoteRules { gate: 0.05, dip: 0.5, rise: 2.0, shortest: 0.06 };
/// A lead in a mix: the other parts make its level waver, so only a deep dip starts a
/// held note again, and blips under 90 ms are other parts showing through.
const IN_A_MIX: NoteRules = NoteRules { gate: 0.02, dip: 0.3, rise: 3.0, shortest: 0.09 };

/// Notes from a pitch (fractional MIDI) and a level per frame, `fps` frames a second:
/// (start, end in seconds, MIDI note) and the tuning offset in semitones. Frames quieter
/// than `rules.gate` of the loudest are not a voice.
fn notes_from_frames(
    mut pitch: Vec<Option<f64>>,
    level: &[f64],
    fps: f64,
    rules: NoteRules,
) -> Result<(Vec<(f64, f64, i32)>, f64), String> {
    let loudest = level.iter().copied().fold(0.0, f64::max);
    if loudest <= 1e-6 {
        return Err("Silence: no voice to follow".into());
    }
    // Quiet frames are breaths and room noise.
    for (p, l) in pitch.iter_mut().zip(level) {
        if *l < loudest * rules.gate {
            *p = None;
        }
    }
    // Smooth over single-frame octave slips and glitches: a median of five.
    let smooth: Vec<Option<f64>> = (0..pitch.len())
        .map(|i| {
            pitch[i]?;
            let mut around: Vec<f64> = (i.saturating_sub(2)..(i + 3).min(pitch.len())).filter_map(|j| pitch[j]).collect();
            around.sort_by(f64::total_cmp);
            Some(around[around.len() / 2])
        })
        .collect();
    // Tuning: the voice's average offset from the equal-tempered grid, weighted by level.
    let (mut sx, mut sy) = (0.0, 0.0);
    for (p, l) in smooth.iter().zip(level) {
        if let Some(m) = p {
            let angle = 2.0 * std::f64::consts::PI * (m - m.round());
            sx += l * angle.cos();
            sy += l * angle.sin();
        }
    }
    let offset = sy.atan2(sx) / (2.0 * std::f64::consts::PI);
    let offset = if offset.is_finite() { offset } else { 0.0 };

    // Notes: runs of steady pitch, split where the pitch moves or the voice starts again.
    struct Run {
        first: usize,
        last: usize,
        pitches: Vec<f64>,
        /// Begun because the voice started again on a held pitch.
        restart: bool,
    }
    let median = |v: &[f64]| -> f64 {
        let mut s = v.to_vec();
        s.sort_by(f64::total_cmp);
        s[s.len() / 2]
    };
    let mut runs: Vec<Run> = Vec::new();
    let mut current: Option<Run> = None;
    let mut away = 0;
    for i in 0..smooth.len() {
        let Some(m) = smooth[i].map(|m| m - offset) else {
            if let Some(run) = current.take() {
                runs.push(run);
            }
            away = 0;
            continue;
        };
        let restart = i >= 4 && {
            let dip = (i - 4..i).map(|j| level[j]).fold(f64::MAX, f64::min);
            // The voice dipped and came back on a held pitch: a new note.
            level[i] > dip * rules.rise
                && current
                    .as_ref()
                    .is_some_and(|r| r.last + 1 == i && dip < level[r.first..=r.last].iter().copied().fold(0.0, f64::max) * rules.dip)
        };
        match current.as_mut() {
            Some(run) if !restart => {
                let centre = median(&run.pitches);
                if (m - centre).abs() > 0.6 {
                    away += 1;
                    if away >= 3 {
                        // The pitch has moved: the new note began where it left.
                        let split = i + 1 - away;
                        let mut old = current.take().unwrap();
                        let moved: Vec<f64> = old.pitches.split_off(old.pitches.len() - (away - 1));
                        old.last = split - 1;
                        runs.push(old);
                        let mut pitches = moved;
                        pitches.push(m);
                        current = Some(Run { first: split, last: i, pitches, restart: false });
                        away = 0;
                        continue;
                    }
                } else {
                    away = 0;
                }
                run.last = i;
                run.pitches.push(m);
            }
            _ => {
                if let Some(run) = current.take() {
                    runs.push(run);
                }
                current = Some(Run { first: i, last: i, pitches: vec![m], restart });
                away = 0;
            }
        }
    }
    if let Some(run) = current.take() {
        runs.push(run);
    }
    let min_frames = (rules.shortest * fps).ceil() as usize;
    let heard: Vec<(f64, f64, i32, bool)> = runs
        .into_iter()
        .filter(|r| r.last + 1 - r.first >= min_frames && !r.pitches.is_empty())
        .map(|r| (r.first as f64 / fps, (r.last + 1) as f64 / fps, median(&r.pitches).round() as i32, r.restart))
        // Only notes salt can write (C0 to C9).
        .filter(|n| (12..=120).contains(&n.2))
        .collect();
    // Two runs of one pitch with no gap between are one note, unless the voice started
    // it again ("da da da").
    let mut merged: Vec<(f64, f64, i32)> = Vec::new();
    for (start, end, midi, restart) in heard {
        if let Some(last) = merged.last_mut() {
            if last.2 == midi && start - last.1 < 0.03 && !restart {
                last.1 = end;
                continue;
            }
        }
        merged.push((start, end, midi));
    }
    // A glide: a short note joined to both neighbours, on the way from one to the other
    // (G5 to E5 through F5). It is the start of the note it lands on.
    let mut i = 1;
    while i + 1 < merged.len() {
        let (prev, this, next) = (merged[i - 1], merged[i], merged[i + 1]);
        let between = (prev.2.min(next.2) < this.2) && (this.2 < prev.2.max(next.2));
        if between && this.1 - this.0 < 0.16 && this.0 - prev.1 < 0.04 && next.0 - this.1 < 0.04 {
            merged[i + 1].0 = this.0;
            merged.remove(i);
        } else {
            i += 1;
        }
    }
    if merged.is_empty() {
        return Err("No steady notes heard: is it one voice, and loud enough?".into());
    }

    Ok((merged, offset))
}

/// Heard notes on the 16th grid of `bpm`, counted in beats from `origin` (seconds).
/// Notes before `origin` are a pickup and left out.
fn place(merged: &[(f64, f64, i32)], bpm: f64, bpm_given: bool, origin: f64, tuning: f64) -> Melody {
    let beat = 60.0 / bpm;
    let grid = |t: f64| ((t - origin) / beat * 4.0).round() / 4.0;
    let mut notes: Vec<MelodyNote> = merged
        .iter()
        .map(|(s, e, m)| {
            let start = grid(*s);
            MelodyNote { midi: *m, start, beats: (grid(*e) - start).max(0.25), seconds: (*s, *e) }
        })
        .filter(|n: &MelodyNote| n.start >= 0.0)
        .collect();
    for i in 0..notes.len().saturating_sub(1) {
        let next = notes[i + 1].start;
        if notes[i].start + notes[i].beats > next {
            notes[i].beats = (next - notes[i].start).max(0.25);
        }
    }
    notes.dedup_by(|b, a| b.start <= a.start); // two notes on one 16th: keep the first
                                               // A note that stops a 16th short of the next one (or of the bar line) was held to it:
                                               // voices and instruments fade a little before they move on.
    for i in 0..notes.len() {
        let end = notes[i].start + notes[i].beats;
        let next = notes.get(i + 1).map_or_else(|| (end / 4.0).ceil() * 4.0, |n| n.start);
        if next > end && next - end <= 0.25 + 1e-9 {
            notes[i].beats = next - notes[i].start;
        }
    }

    let mut classes = [0f64; 12];
    for n in &notes {
        classes[n.midi.rem_euclid(12) as usize] += n.beats;
    }
    let key = rank_keys(&classes, &[])[0].0;
    Melody { bpm, bpm_given, key, tuning_cents: tuning * 100.0, notes }
}

// ---- the lead in a mix ---------------------------------------------------------------------
//
// After Salamon and Gómez ("Melody extraction from polyphonic music signals using pitch
// contour characteristics", 2012): the pitches each frame's harmonics point at, linked into
// contours, the contours a lead would not sing left out, and in each frame the strongest
// contour that is left. Before that, sound panned to the middle counts more: a vocal sits
// there, pads and doubled guitars spread wide.

/// The pitch grid: from [`GRID_LOW`] (so a bass or 808 is heard as itself, and the
/// lines its harmonics add up to above it can be told from a lead) to the highest lead
/// pitch, in Hz, in steps of [`LEAD_CENTS`].
const GRID_LOW: f64 = 40.0;
const LEAD_HIGH: f64 = 1100.0;
const LEAD_CENTS: f64 = 10.0;
const LEAD_HOP: usize = 256;

/// A pitch line through the frames.
#[derive(Clone)]
struct Contour {
    first: usize,
    /// Pitch in grid steps above [`GRID_LOW`] and salience, per frame from `first`
    /// (a gap holds the last pitch at zero salience).
    pitch: Vec<f64>,
    salience: Vec<f64>,
    /// The part of the salience from the pitch's own fundamental, not its overtones.
    own: Vec<f64>,
    vibrato: bool,
}

impl Contour {
    fn last(&self) -> usize {
        self.first + self.pitch.len() - 1
    }
    fn total(&self) -> f64 {
        self.salience.iter().sum()
    }
    fn mean_salience(&self) -> f64 {
        self.total() / self.pitch.len() as f64
    }
    fn mean_pitch(&self) -> f64 {
        self.pitch.iter().sum::<f64>() / self.pitch.len() as f64
    }
    /// The line cut where it is silent for more than `gap` frames, silence trimmed.
    fn pieces(self, gap: usize) -> Vec<Contour> {
        let mut out = Vec::new();
        let (mut start, mut quiet) = (None, 0);
        for i in 0..=self.pitch.len() {
            let sounding = i < self.pitch.len() && self.salience[i] > 0.0;
            if sounding {
                start.get_or_insert(i);
                quiet = 0;
                continue;
            }
            quiet += 1;
            if let Some(s) = start.filter(|_| quiet > gap || i == self.pitch.len()) {
                let end = i + 1 - quiet; // one past the last sounding frame
                out.push(Contour {
                    first: self.first + s,
                    pitch: self.pitch[s..end].to_vec(),
                    salience: self.salience[s..end].to_vec(),
                    own: self.own[s..end].to_vec(),
                    vibrato: self.vibrato,
                });
                start = None;
            }
        }
        out
    }
}

fn steps_to_midi(steps: f64) -> f64 {
    69.0 + 12.0 * (GRID_LOW / 440.0).log2() + steps * LEAD_CENTS / 100.0
}

/// The pitch lines of a mix, harmonic ghosts taken out.
struct Lines {
    contours: Vec<Contour>,
    /// Each frame's strongest salience peaks: (grid step, salience, own fundamental's share).
    peaks: Vec<Vec<(f64, f64, f64)>>,
    /// Frames, and frames a second.
    count: usize,
    fps: f64,
}

/// For tuning: `SALT_LEAD_DEBUG=from-to` (seconds) prints the contours that start then.
fn show(stage: &str, contours: &[Contour], fps: f64) {
    let Some((from, to)) = std::env::var("SALT_LEAD_DEBUG").ok().and_then(|v| {
        let (a, b) = v.split_once('-')?;
        Some((a.parse::<f64>().ok()?, b.parse::<f64>().ok()?))
    }) else {
        return;
    };
    for c in contours.iter().filter(|c| (c.first as f64 / fps) >= from && (c.first as f64 / fps) < to) {
        eprintln!(
            "{stage}: {:.2}-{:.2}s midi {:.1} mean {:.4} total {:.3} vib {}",
            c.first as f64 / fps,
            c.last() as f64 / fps,
            steps_to_midi(c.mean_pitch()),
            c.mean_salience(),
            c.total(),
            c.vibrato
        );
    }
}

/// The pitch lines of a stereo mix (a mono one works too, without the help of the
/// stereo field).
fn lines_of(left: &[f32], right: &[f32], rate: u32) -> Lines {
    let (l, sr) = decimate(left, rate);
    let (r, _) = decimate(right, rate);
    let len = l.len().min(r.len());
    const N: usize = 2048;
    let fps = sr / LEAD_HOP as f64;
    let window: Vec<f64> = (0..N).map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / N as f64).cos()).collect();
    let bin_hz = sr / N as f64;
    let top_bin = ((5000.0 / bin_hz) as usize).min(N / 2 - 2);
    let low_bin = (30.0 / bin_hz) as usize;
    let steps = (1200.0 * (LEAD_HIGH / GRID_LOW).log2() / LEAD_CENTS).ceil() as usize + 1;
    let spread = (100.0 / LEAD_CENTS) as i64; // a harmonic counts for pitches a semitone either side
    let bass_step = (1200.0 * (BASS_TOP / GRID_LOW).log2() / LEAD_CENTS) as usize;
    let mut buf = vec![(0.0f64, 0.0f64); N];
    // Magnitudes weighted by how centred each bin is, and plain.
    let mut mag = vec![0f64; N / 2];
    let mut plain = vec![0f64; N / 2];
    // Each frame's salience peaks: (grid step, salience, from the fundamental alone).
    let mut frames: Vec<Vec<(f64, f64, f64)>> = Vec::new();
    let mut start = 0;
    while start + N <= len {
        // Left and right in one transform: z = l + i r.
        for i in 0..N {
            buf[i] = (l[start + i] as f64 * window[i], r[start + i] as f64 * window[i]);
        }
        fft(&mut buf, false);
        for k in 1..=top_bin {
            let (z, w) = (buf[k], buf[N - k]);
            let (lr, li) = ((z.0 + w.0) / 2.0, (z.1 - w.1) / 2.0);
            let (rr, ri) = ((z.1 + w.1) / 2.0, -(z.0 - w.0) / 2.0);
            let (sr_, si) = (lr + rr, li + ri);
            let both = sr_ * sr_ + si * si;
            let apart = 2.0 * (lr * lr + li * li + rr * rr + ri * ri);
            // 1 in the middle, 0.5 for one side alone or sound unlike on each side.
            let centre = if apart > 1e-20 { both / apart } else { 1.0 };
            let weight = 0.25 + 0.75 * ((centre - 0.5) * 2.0).clamp(0.0, 1.0);
            plain[k] = both.sqrt() / 2.0;
            mag[k] = plain[k] * weight;
        }
        start += LEAD_HOP;
        let mut salience = vec![0f64; steps];
        let mut own = vec![0f64; steps];
        // The bass and 808 sit in the middle, and wide pads are not the bass: the bass
        // register is heard from the centred sound. A lead is often a wide synth, and
        // notes overlapping in a stereo effect sound wide too: the lead register is heard
        // from all of it.
        for (mag, register) in [(&mag, 0..bass_step as i64), (&plain, bass_step as i64..steps as i64)] {
            let loudest = mag[low_bin..=top_bin].iter().copied().fold(0.0, f64::max);
            if loudest > 1e-9 {
                for k in low_bin.max(2)..top_bin {
                    let (a, b, c) = (mag[k - 1], mag[k], mag[k + 1]);
                    if b <= a || b < c || b < loudest * 0.01 {
                        continue;
                    }
                    // The peak's true frequency, between bins. (Neighbours 40 dB down or less
                    // count as 40 dB down: a lone bin must not throw the estimate.)
                    let (la, lb, lc) = (a.max(b * 0.01).ln(), b.ln(), c.max(b * 0.01).ln());
                    let d = la - 2.0 * lb + lc;
                    let shift = if d.abs() > 1e-12 { (0.5 * (la - lc) / d).clamp(-0.5, 0.5) } else { 0.0 };
                    let hz = (k as f64 + shift) * bin_hz;
                    let amp = (lb - 0.25 * (la - lc) * shift).exp();
                    for h in 1..=10 {
                        let f0 = hz / h as f64;
                        if f0 < GRID_LOW * 0.94 {
                            break;
                        }
                        if f0 > LEAD_HIGH * 1.06 {
                            continue;
                        }
                        let at = 1200.0 * (f0 / GRID_LOW).log2() / LEAD_CENTS;
                        let centre_step = at.round() as i64;
                        let gain = amp * 0.8f64.powi(h - 1);
                        for s in centre_step - spread..=centre_step + spread {
                            if !register.contains(&s) {
                                continue;
                            }
                            let dist = (s as f64 - at).abs() / spread as f64;
                            if dist < 1.0 {
                                let add = gain * (dist * std::f64::consts::FRAC_PI_2).cos().powi(2);
                                salience[s as usize] += add;
                                if h == 1 {
                                    own[s as usize] += add;
                                }
                            }
                        }
                    }
                }
            }
        }
        // The strongest peaks of each register: the bass and 808 are far louder than a
        // lead, and must not crowd it out.
        let mut peaks: Vec<(f64, f64, f64)> = Vec::new();
        for range in [1..bass_step, bass_step..steps.saturating_sub(1)] {
            let top = salience[range.clone()].iter().copied().fold(0.0, f64::max);
            let mut here: Vec<(f64, f64, f64)> = Vec::new();
            for s in range {
                let (a, b, c) = (salience[s - 1], salience[s], salience[s + 1]);
                if b > a && b >= c && b >= top * 0.15 && b > 0.0 {
                    let d = a - 2.0 * b + c;
                    let shift = if d.abs() > 1e-12 { (0.5 * (a - c) / d).clamp(-0.5, 0.5) } else { 0.0 };
                    here.push((s as f64 + shift, b, own[s]));
                }
            }
            here.sort_by(|a, b| b.1.total_cmp(&a.1));
            here.truncate(8);
            peaks.extend(here);
        }
        frames.push(peaks);
    }
    let count = frames.len();
    if let Some((from, to)) = std::env::var("SALT_PEAKS_DEBUG").ok().and_then(|v| {
        let (a, b) = v.split_once('-')?;
        Some((a.parse::<f64>().ok()?, b.parse::<f64>().ok()?))
    }) {
        for (f, peaks) in frames.iter().enumerate().step_by(4) {
            let t = f as f64 / fps;
            if t < from || t >= to {
                continue;
            }
            let mut p = peaks.clone();
            p.sort_by(|a, b| b.1.total_cmp(&a.1));
            let names = ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"];
            let row: Vec<String> = p
                .iter()
                .take(10)
                .map(|(s, sal, own)| {
                    let m = steps_to_midi(*s).round() as i32;
                    format!("{}{}:{:.0}/{:.0}", names[m.rem_euclid(12) as usize], m / 12 - 1, sal, own)
                })
                .collect();
            eprintln!("peaks {t:.2} {}", row.join(" "));
        }
    }
    // Peaks well below their register's usual peak are noise and reverb tails.
    let floor_of = |bass: bool| -> f64 {
        let all: Vec<f64> = frames.iter().flatten().filter(|p| (p.0 < bass_step as f64) == bass).map(|p| p.1).collect();
        if all.is_empty() {
            return 0.0;
        }
        let mean = all.iter().sum::<f64>() / all.len() as f64;
        let sd = (all.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / all.len() as f64).sqrt();
        (mean - 0.9 * sd).max(0.0)
    };
    let floors = [floor_of(false), floor_of(true)];

    // Contours: link peaks a little under a semitone apart, across gaps up to 100 ms.
    let link = 80.0 / LEAD_CENTS;
    let gap = (0.1 * fps).round() as usize;
    let mut open: Vec<Contour> = Vec::new();
    let mut done: Vec<Contour> = Vec::new();
    for (f, peaks) in frames.iter().enumerate() {
        let mut taken = vec![false; open.len()];
        for &(step, sal, fund) in peaks.iter().filter(|p| p.1 >= floors[(p.0 < bass_step as f64) as usize]) {
            let best = open
                .iter()
                .enumerate()
                .filter(|(i, c)| !taken[*i] && (c.pitch.last().unwrap() - step).abs() <= link)
                .min_by(|a, b| (a.1.pitch.last().unwrap() - step).abs().total_cmp(&(b.1.pitch.last().unwrap() - step).abs()))
                .map(|(i, _)| i);
            match best {
                Some(i) => {
                    let c = &mut open[i];
                    let held = *c.pitch.last().unwrap();
                    while c.last() + 1 < f {
                        c.pitch.push(held);
                        c.salience.push(0.0);
                        c.own.push(0.0);
                    }
                    c.pitch.push(step);
                    c.salience.push(sal);
                    c.own.push(fund);
                    taken[i] = true;
                }
                None => {
                    open.push(Contour { first: f, pitch: vec![step], salience: vec![sal], own: vec![fund], vibrato: false });
                    taken.push(true);
                }
            }
        }
        let (still, ended): (Vec<Contour>, Vec<Contour>) = open.drain(..).partition(|c| f - c.last() <= gap);
        open = still;
        done.extend(ended);
    }
    done.extend(open);
    let shortest = (0.1 * fps).round() as usize;
    let mut contours: Vec<Contour> = done.into_iter().filter(|c| c.pitch.len() >= shortest).collect();

    show("linked", &contours, fps);

    // Harmonic ghosts: a line at 2, 3 or 4 times a much stronger line under it is that
    // line's harmonics adding up (a pitched 808 makes a whole ladder of them). Of two
    // lines an octave apart, one may be the other's ghost: a note shows an octave below
    // through its second harmonic and an octave above through its even ones. The ghost
    // is the one with less sound at its own fundamental, and a ghost has next to none of
    // its own: a line with more is a part playing in octaves with another, and stays.
    // A line's own fundamental around a frame, and its share of the line's strength there.
    let around = 2;
    let near_frame = |c: &Contour, f: usize| {
        let (lo, hi) = (f.saturating_sub(around).max(c.first), (f + around).min(c.last()));
        (lo..=hi).fold((0.0, 0.0), |(o, s), g| (o + c.own[g - c.first], s + c.salience[g - c.first]))
    };
    let share = |c: &Contour, f: usize| {
        let (own, sal) = near_frame(c, f);
        if sal > 0.0 {
            own / sal
        } else {
            0.0
        }
    };
    let mut order: Vec<usize> = (0..contours.len()).collect();
    order.sort_by_key(|&i| contours[i].first);
    // (line, first and last frame) where a line is a ghost.
    let mut ghost: Vec<(usize, usize, usize)> = Vec::new();
    for (n, &a) in order.iter().enumerate() {
        for &b in &order[n + 1..] {
            let (ca, cb) = (&contours[a], &contours[b]);
            if cb.first > ca.last() {
                break;
            }
            let (lo, hi) = (cb.first, ca.last().min(cb.last()));
            if (hi + 1 - lo) * 2 < ca.pitch.len().min(cb.pitch.len()) {
                continue;
            }
            let distance = (lo..=hi).map(|f| cb.pitch[f - cb.first] - ca.pitch[f - ca.first]).sum::<f64>() / (hi + 1 - lo) as f64;
            let (low, high) = if distance > 0.0 { (a, b) } else { (b, a) };
            let distance = distance.abs() * LEAD_CENTS;
            let strength = |c: &Contour| (lo..=hi).map(|f| c.salience[f - c.first]).sum::<f64>();
            let ratio = strength(&contours[low]) / strength(&contours[high]).max(1e-12);
            let near = |cents: f64| (distance - cents).abs() < 50.0;
            let fundamental = |c: &Contour| (lo..=hi).map(|f| c.own[f - c.first]).sum::<f64>();
            let own = |c: &Contour| fundamental(c) / strength(c).max(1e-12);
            // A low line has less of its own: a bright bass's fundamental is a small part
            // of all the harmonics it adds up.
            let low_own = if contours[low].mean_pitch() < bass_step as f64 { GHOST_OWN_LOW } else { GHOST_OWN };
            if near(1200.0) {
                if fundamental(&contours[low]) > fundamental(&contours[high]) {
                    if own(&contours[high]) < GHOST_OWN {
                        // Not where the low line is the ghost: a bass jumping up an octave
                        // for a note links into the line its harmonics make there, and
                        // that note is in the line above, with the line under it empty.
                        let (cl, ch) = (&contours[low], &contours[high]);
                        for f in lo..=hi {
                            let low_ghost = near_frame(ch, f).0 > near_frame(cl, f).0 && share(cl, f) < low_own;
                            if !low_ghost {
                                ghost.push((high, f, f));
                            }
                        }
                    }
                } else if own(&contours[low]) < low_own {
                    ghost.push((low, lo, hi));
                }
            } else if (near(1902.0) || near(2400.0)) && ratio > 1.4 && own(&contours[high]) < GHOST_OWN {
                ghost.push((high, lo, hi));
            } else if (near(702.0) || (3..=8).any(|n| near(1200.0 * (n as f64).log2())))
                && own(&contours[low]) < low_own
                && own(&contours[high]) >= GHOST_OWN
            {
                // Below a note, its harmonics also add up at a third, quarter ... eighth of
                // its frequency (and at two thirds), as they are harmonics of those pitches
                // too: a line there with next to no fundamental of its own is that ghost.
                ghost.push((low, lo, hi));
            }
        }
    }
    // Frame by frame too: a note jumping up an octave leaves a ghost under it at the
    // pitch it left, which links on from the real note and so passes as one line above.
    // Where a line has next to none of its own fundamental while a line an octave (or a
    // third ... eighth) above it has plenty, those frames are that line's ghost.
    for (n, &a) in order.iter().enumerate() {
        for &b in &order[n + 1..] {
            let (ca, cb) = (&contours[a], &contours[b]);
            if cb.first > ca.last() {
                break;
            }
            for f in cb.first..=ca.last().min(cb.last()) {
                let (pa, pb) = (ca.pitch[f - ca.first], cb.pitch[f - cb.first]);
                let (low, high) = if pb > pa { (ca, cb) } else { (cb, ca) };
                if low.salience[f - low.first] <= 0.0 || high.salience[f - high.first] <= 0.0 {
                    continue;
                }
                let distance = (pb - pa).abs() * LEAD_CENTS;
                let under = (2..=8).any(|n| (distance - 1200.0 * (n as f64).log2()).abs() < 50.0) || (distance - 702.0).abs() < 50.0;
                let low_own = if low.pitch[f - low.first] < bass_step as f64 { GHOST_OWN_LOW } else { GHOST_OWN };
                if under && share(low, f) < low_own && share(high, f) >= GHOST_OWN {
                    ghost.push((if pb > pa { a } else { b }, f, f));
                }
            }
        }
    }
    // With no sound at its own fundamental at all, a line is the root a chord's notes
    // add up to, not a note: none of it is played.
    for (c, line) in contours.iter().enumerate() {
        for f in line.first..=line.last() {
            if line.salience[f - line.first] > 0.0 && share(line, f) < PHANTOM_OWN {
                ghost.push((c, f, f));
            }
        }
    }
    // A line is a ghost while the note it comes from sounds: take out those frames
    // alone and split the line there, as linking can run a ghost on into a real note
    // near its pitch (or a note into a ghost), and the real part must stay.
    for &(c, lo, hi) in &ghost {
        let c = &mut contours[c];
        for f in lo..=hi {
            c.salience[f - c.first] = 0.0;
            c.own[f - c.first] = 0.0;
        }
    }
    let mut contours: Vec<Contour> = contours.into_iter().flat_map(|c| c.pieces(gap)).filter(|c| c.pitch.len() >= shortest).collect();
    show("unghosted", &contours, fps);
    // Vibrato: the pitch swings 5-8 times a second around its own slow line, by 20-150 cents.
    let half = (0.06 * fps).round() as usize;
    for c in contours.iter_mut() {
        if c.pitch.len() < (0.35 * fps) as usize {
            continue;
        }
        let n = c.pitch.len();
        let wobble: Vec<f64> = (0..n)
            .map(|i| {
                let (lo, hi) = (i.saturating_sub(half), (i + half + 1).min(n));
                c.pitch[i] - c.pitch[lo..hi].iter().sum::<f64>() / (hi - lo) as f64
            })
            .collect();
        let crossings = wobble.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count() as f64;
        let rate_hz = crossings / 2.0 / (n as f64 / fps);
        let depth = (wobble.iter().map(|w| w * w).sum::<f64>() / n as f64).sqrt() * LEAD_CENTS * 2.0f64.sqrt();
        c.vibrato = (4.5..=8.5).contains(&rate_hz) && (20.0..=150.0).contains(&depth);
    }
    Lines { contours, peaks: frames, count, fps }
}

/// The line through `lines` between `low` and `high` Hz: pitch (fractional MIDI) and
/// strength in each frame.
fn follow(lines: &Lines, low: f64, high: f64) -> (Vec<Option<f64>>, Vec<f64>) {
    let (count, fps) = (lines.count, lines.fps);
    let (lowest, highest) = (1200.0 * (low / GRID_LOW).log2() / LEAD_CENTS, 1200.0 * (high / GRID_LOW).log2() / LEAD_CENTS);
    let mut contours: Vec<Contour> = lines.contours.iter().filter(|c| (lowest..highest).contains(&c.mean_pitch())).cloned().collect();

    // Voicing: lines much weaker than the usual one are accompaniment, unless they sing.
    // The usual strength is weighted by strength, so it is that of the lines that carry
    // the music, not of how many faint ones there happen to be.
    if !contours.is_empty() {
        let (sum, weight) = contours.iter().fold((0.0, 0.0), |(a, b), c| (a + c.mean_salience() * c.total(), b + c.total()));
        let floor = VOICED * sum / weight.max(1e-12);
        contours.retain(|c| c.vibrato || c.mean_salience() >= floor);
    }

    show("voiced", &contours, fps);
    // How strong each contour is around each of its frames (50 ms either side): a lead
    // holds its level while a chord tone fades, so the lead wins frame by frame.
    let around = (0.05 * fps).round() as usize;
    let local = |c: &Contour| -> Vec<f64> {
        let n = c.salience.len();
        let mut prefix = vec![0f64; n + 1];
        for (i, s) in c.salience.iter().enumerate() {
            prefix[i + 1] = prefix[i] + s;
        }
        let boost = if c.vibrato { 1.3 } else { 1.0 };
        (0..n)
            .map(|i| {
                let (lo, hi) = (i.saturating_sub(around), (i + around + 1).min(n));
                boost * (prefix[hi] - prefix[lo]) / (hi - lo) as f64
            })
            .collect()
    };
    // In each frame, the contour (index, frame within it) that is strongest there: its
    // strength around the frame, steadied by its strength over the next moment (not over
    // all of it: a note ringing on after its loud start must give way to the next one),
    // and a head start for the line already chosen, so a moment of another part showing
    // through does not break a held note.
    let octave = 1200.0 / LEAD_CENTS;
    let bass = high <= BASS_TOP;
    let choose = |contours: &[Contour]| -> Vec<Option<(usize, usize)>> {
        let mut candidates: Vec<Vec<(usize, usize, f64)>> = vec![Vec::new(); count];
        let ahead = (AHEAD * fps).round() as usize;
        for (ci, c) in contours.iter().enumerate() {
            let n = c.salience.len();
            let mut suffix = vec![0f64; n + 1];
            for i in (0..n).rev() {
                suffix[i] = suffix[i + 1] + c.salience[i];
            }
            for (i, v) in local(c).into_iter().enumerate() {
                if c.salience[i] > 0.0 {
                    let end = (i + ahead).min(n);
                    let coming = (suffix[i] - suffix[end]) / (end - i) as f64;
                    candidates[c.first + i].push((ci, i, (v * coming).sqrt()));
                }
            }
        }
        let mut previous: Option<usize> = None;
        candidates
            .into_iter()
            .map(|here| {
                let scored: Vec<(usize, usize, f64)> =
                    here.into_iter().map(|(ci, i, v)| (ci, i, if previous == Some(ci) { v * 1.2 } else { v })).collect();
                let mut best = scored.iter().copied().max_by(|a, b| a.2.total_cmp(&b.2));
                // A bright bass shows its second harmonic as a line an octave up, which can
                // outweigh the note itself: a line an octave under the strongest, nearly
                // as strong, is the note.
                if let Some((bc, bi, bv)) = best.filter(|_| bass) {
                    let bp = contours[bc].pitch[bi];
                    let under = |(c, i, v): &(usize, usize, f64)| {
                        (contours[*c].pitch[*i] - (bp - octave)).abs() < 70.0 / LEAD_CENTS && *v >= OCTAVE_UNDER * bv
                    };
                    if let Some(lower) = scored.iter().copied().filter(under).max_by(|a, b| a.2.total_cmp(&b.2)) {
                        best = Some(lower);
                    }
                }
                let best = best.map(|(ci, i, _)| (ci, i));
                previous = best.map(|b| b.0);
                best
            })
            .collect()
    };
    // Where the melody has been lately (5 s), from the chosen pitch of each frame.
    let trend = |contours: &[Contour]| -> Vec<f64> {
        let chosen: Vec<Option<f64>> = choose(contours).into_iter().map(|w| w.map(|(c, i)| contours[c].pitch[i])).collect();
        let half = (2.5 * fps) as usize;
        let mut prefix = vec![(0.0, 0usize); count + 1];
        for (i, v) in chosen.iter().enumerate() {
            prefix[i + 1] = (prefix[i].0 + v.unwrap_or(0.0), prefix[i].1 + v.is_some() as usize);
        }
        let overall = prefix[count].0 / prefix[count].1.max(1) as f64;
        (0..count)
            .map(|i| {
                let (lo, hi) = (i.saturating_sub(half), (i + half + 1).min(count));
                let n = prefix[hi].1 - prefix[lo].1;
                if n == 0 {
                    overall
                } else {
                    (prefix[hi].0 - prefix[lo].0) / n as f64
                }
            })
            .collect()
    };
    let away = |c: &Contour, trend: &[f64]| -> f64 {
        c.pitch.iter().enumerate().map(|(i, p)| (p - trend[c.first + i]).abs()).sum::<f64>() / c.pitch.len() as f64
    };
    // Strays: contours over an octave from where the melody has been.
    for _ in 0..2 {
        let t = trend(&contours);
        contours.retain(|c| away(c, &t) < octave);
    }
    show("final", &contours, fps);

    // The lead: the strongest contour in each frame.
    let mut pitch = vec![None; count];
    let mut level = vec![0f64; count];
    for (f, w) in choose(&contours).into_iter().enumerate() {
        if let Some((c, i)) = w {
            pitch[f] = Some(steps_to_midi(contours[c].pitch[i]));
            level[f] = contours[c].salience[i];
        }
    }
    (pitch, level)
}

/// A line whose own fundamental makes less than this share of its strength, beside a
/// line it could be the overtones of, is taken for those overtones. Measured on a dense
/// mix against its MIDI: real lines dropped as ghosts had 0.23-0.58, ghosts 0.02-0.24.
const GHOST_OWN: f64 = 0.3;
/// The same for a line in the bass register, as the ghost under a note above: real bass
/// lines dropped as ghosts had a median of 0.35 there, ghosts 0.02.
const GHOST_OWN_LOW: f64 = 0.1;

/// How far ahead, in seconds, a line's strength steadies the choice of line.
const AHEAD: f64 = 0.3;

/// A line with less than this share of its strength from its own fundamental, around a
/// frame, is a phantom there: the root a chord's notes add up to (measured: 0.00 for
/// those, 0.28 and up for nine in ten real bass notes in a dense mix).
const PHANTOM_OWN: f64 = 0.05;

/// A line is voiced when it is at least this strong against the usual line (measured
/// on a dense mix and on a synth bass on its own: 99% of the real lines are above it).
const VOICED: f64 = 0.5;

/// In the bass, a line an octave under the strongest is taken for the note when it is at
/// least this strong against it (measured against a bright synth bass's own stem).
const OCTAVE_UNDER: f64 = 0.6;

/// Where the lead's range starts, in Hz (F#3): below it the line is the bass.
const BASS_TOP: f64 = 185.0;

/// The lead and bass lines of a stereo mix (a mono one works too, without the help of
/// the stereo field). `grid` is (bpm, seconds of bar 1) when the song's tempo is known.
pub fn lead_and_bass(left: &[f32], right: &[f32], rate: u32, grid: Option<(f64, f64)>) -> (Result<Melody, String>, Result<Melody, String>) {
    if let Err(e) = usable(rate, grid.map(|g| g.0), grid.map_or(0.0, |g| g.1)) {
        return (Err(e.clone()), Err(e));
    }
    let lines = lines_of(left, right, rate);
    let line = |lines: &Lines, low: f64, high: f64| -> Result<Melody, String> {
        let (pitch, level) = follow(lines, low, high);
        let (merged, offset) = notes_from_frames(pitch, &level, lines.fps, IN_A_MIX)?;
        Ok(match grid {
            Some((bpm, origin)) => place(&merged, bpm, true, origin, offset),
            None => {
                let starts: Vec<f64> = merged.iter().map(|n| n.0 - merged[0].0).collect();
                place(&merged, guess_tempo(&starts), false, merged[0].0, offset)
            }
        })
    };
    (line(&lines, BASS_TOP, LEAD_HIGH), line(&lines, GRID_LOW, BASS_TOP))
}

/// The lead melody of a stereo mix: see [`lead_and_bass`].
pub fn lead(left: &[f32], right: &[f32], rate: u32, grid: Option<(f64, f64)>) -> Result<Melody, String> {
    lead_and_bass(left, right, rate, grid).0
}

/// How a melody sung along to a mix sits against it.
#[derive(Clone, Copy, Debug)]
pub struct Fit {
    /// Semitones to move the melody onto the mix's pitches.
    pub shift: i32,
    /// Seconds to add to the melody's times to land on the mix's beats.
    pub lag: f64,
    /// How strong the mix is at the moved notes (0-1), and the same for the next best shift.
    pub score: f64,
    pub runner_up: f64,
}

impl Fit {
    /// Whether the best shift clearly beats every other.
    pub fn sure(&self) -> bool {
        self.score >= 0.2 && self.score >= 1.15 * self.runner_up
    }
}

/// Fit a melody sung along to a mix: people hum in whatever key and octave suits their
/// voice, a little ahead of or behind the beat, and a recording starts a little off.
/// `at` is where the melody's `seconds` 0 falls in the mix. Every shift from two
/// octaves down to two up and every lag up to 0.6 s either way is tried, scored by how
/// strong the mix is at each moved note's pitch against the strongest pitch in the
/// same register and frame. None with fewer than three notes or none inside the mix.
pub fn fit_to_mix(melody: &Melody, at: f64, left: &[f32], right: &[f32], rate: u32) -> Option<Fit> {
    if melody.notes.len() < 3 {
        return None;
    }
    let lines = lines_of(left, right, rate);
    // The best lag and score for each shift.
    let mut best: Vec<(i32, f64, f64)> = Vec::new();
    for step in -12..=12 {
        let lag = step as f64 * 0.05;
        for (shift, score) in shift_in(&lines, melody, at + lag)? {
            match best.iter_mut().find(|b| b.0 == shift) {
                Some(b) if score > b.2 => *b = (shift, lag, score),
                Some(_) => {}
                None => best.push((shift, lag, score)),
            }
        }
    }
    best.sort_by(|a, b| b.2.total_cmp(&a.2));
    Some(Fit { shift: best[0].0, lag: best[0].1, score: best[0].2, runner_up: best.get(1).map_or(0.0, |b| b.2) })
}

/// The score of every shift with the melody's `seconds` 0 at `at` in the mix.
fn shift_in(lines: &Lines, melody: &Melody, at: f64) -> Option<Vec<(i32, f64)>> {
    let bass_step = 1200.0 * (BASS_TOP / GRID_LOW).log2() / LEAD_CENTS;
    let step_of = |midi: f64| (midi - steps_to_midi(0.0)) * 100.0 / LEAD_CENTS;
    let near = 70.0 / LEAD_CENTS;
    let mut scores = Vec::new();
    for shift in -24..=24 {
        let (mut sum, mut frames) = (0.0, 0usize);
        for n in &melody.notes {
            let target = step_of((n.midi + shift) as f64);
            let from = ((n.seconds.0 + at) * lines.fps).max(0.0) as usize;
            let to = (((n.seconds.1 + at) * lines.fps).max(0.0) as usize).min(lines.count);
            for peaks in lines.peaks.get(from..to).unwrap_or(&[]) {
                let register = |s: f64| s < bass_step;
                let top = peaks.iter().filter(|p| register(p.0) == register(target)).map(|p| p.1).fold(0.0, f64::max);
                if top <= 0.0 {
                    continue;
                }
                let here = peaks.iter().filter(|p| (p.0 - target).abs() <= near).map(|p| p.1).fold(0.0, f64::max);
                sum += here / top;
                frames += 1;
            }
        }
        if frames == 0 {
            return None;
        }
        scores.push((shift, sum / frames as f64));
    }
    Some(scores)
}

/// The tempo (70-160 bpm) whose 8th-note grid the note starts fit best; among tempos
/// that fit about as well (half and double), the one nearest 100.
fn guess_tempo(starts: &[f64]) -> f64 {
    if starts.len() < 3 {
        return 100.0;
    }
    let fit = |bpm: f64| -> f64 {
        let step = 30.0 / bpm; // an 8th
        starts
            .iter()
            .map(|t| {
                let err = (t / step - (t / step).round()).abs() * step;
                (-(err / 0.035).powi(2) / 2.0).exp()
            })
            .sum::<f64>()
            / starts.len() as f64
    };
    let scored: Vec<(f64, f64)> = (140..=320).map(|half| half as f64 / 2.0).map(|b| (b, fit(b))).collect();
    let best = scored.iter().map(|s| s.1).fold(0.0, f64::max);
    scored
        .iter()
        .filter(|(_, f)| *f >= best * 0.97)
        .min_by(|a, b| (a.0 - 100.0).abs().total_cmp(&(b.0 - 100.0).abs()))
        .map(|s| s.0)
        .unwrap_or(100.0)
}

impl Melody {
    /// The melody moved by `semitones`, key and all.
    pub fn shifted(&self, semitones: i32) -> Melody {
        let mut m = self.clone();
        for n in &mut m.notes {
            n.midi += semitones;
        }
        m.key.root = (m.key.root as i32 + semitones).rem_euclid(12) as usize;
        m
    }

    /// The notes, as a reader checks them: "C5@1x0.5 D5@1.5x0.5 ..." per bar.
    pub fn report(&self) -> String {
        let mut r = String::new();
        let _ = writeln!(
            r,
            "{} notes, {} bpm ({}), key {}, the voice sat {:+.0} cents from A440 (the names allow for it).",
            self.notes.len(),
            trim(self.bpm),
            if self.bpm_given { "given" } else { "guessed from the notes: pass bpm if it is wrong" },
            self.key.name(),
            self.tuning_cents
        );
        let bars = self.notes.last().map_or(0, |n| ((n.start + n.beats) / 4.0).ceil() as usize);
        for bar in 0..bars {
            let line: Vec<String> = self
                .notes
                .iter()
                .filter(|n| (n.start / 4.0).floor() as usize == bar)
                .map(|n| format!("{}@{}x{}", note_name(n.midi, self.key), trim_beat(n.start % 4.0 + 1.0), trim_beat(n.beats)))
                .collect();
            let _ = writeln!(r, "  bar {:>2}: {}", bar + 1, if line.is_empty() { "(rest)".into() } else { line.join(" ") });
        }
        r
    }

    /// The melody as a salt song: one line, four bars to a phrase. Notes that would run
    /// over a bar line stop at it.
    pub fn to_salt(&self, title: &str, instrument: &str) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "// {}: a melody salt followed in the recording ({} notes).", title, self.notes.len());
        if !self.bpm_given {
            let _ = writeln!(s, "// The tempo is a guess from where the notes start: set bpm if the rhythm reads oddly.");
        }
        let _ = writeln!(s, "bpm {}\nkey {}\nreverb 0.2\n", trim(self.bpm), self.key.name());
        // A built-in sound plays on the line itself; a catalog instrument gets a name.
        let line = if crate::music::Wave::parse(instrument).is_some() {
            instrument.to_string()
        } else {
            let fallback = if instrument.contains(" or ") { String::new() } else { " or piano".to_string() };
            let _ = writeln!(s, "instrument lead = {}{}\n", instrument, fallback);
            "lead".to_string()
        };
        let bars = self.notes.last().map_or(1, |n| ((n.start + n.beats) / 4.0).ceil().max(1.0) as usize);
        let mut phrases = Vec::new();
        let mut text = String::new();
        for bar in 0..bars {
            text.push_str(&self.bar_text(bar, self.key));
            text.push_str(" | ");
            if bar % 4 == 3 || bar + 1 == bars {
                let name = format!("tune{}", phrases.len() + 1);
                let _ = writeln!(s, "phrase {} = {}", name, compact(text.trim_end()));
                phrases.push(name);
                text.clear();
            }
        }
        let _ = writeln!(s, "\nsection melody\n  {} mf {}\nend_section", line, phrases.join(" "));
        s
    }
}

impl Melody {
    /// Bar `bar` (from 0) as salt notes named in `key`; a note that would run over the
    /// bar line stops at it.
    fn bar_text(&self, bar: usize, key: Key) -> String {
        let (lo, hi) = (bar as f64 * 4.0, bar as f64 * 4.0 + 4.0);
        let mut events: Vec<(Option<i32>, f64)> = Vec::new();
        let mut at = lo;
        for n in self.notes.iter().filter(|n| n.start >= lo - 1e-9 && n.start < hi - 1e-9) {
            if n.start > at + 1e-9 {
                events.push((None, n.start - at));
            }
            let end = (n.start + n.beats).min(hi);
            events.push((Some(n.midi), end - n.start));
            at = end;
        }
        if at < hi - 1e-9 {
            events.push((None, hi - at));
        }
        write_bar(&events, key)
    }

    fn has_notes_in(&self, bars: std::ops::Range<usize>) -> bool {
        self.notes.iter().any(|n| bars.contains(&((n.start / 4.0).floor() as usize)))
    }
}

fn trim_beat(b: f64) -> String {
    let s = format!("{:.2}", b);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    /// For tuning: SALT_FIT_HUM=hum.wav,mix.wav,bpm,seconds into the mix the hum began.
    #[test]
    #[ignore]
    fn fit_a_hum() {
        let v = std::env::var("SALT_FIT_HUM").unwrap();
        let a: Vec<&str> = v.split(',').collect();
        let (hum, hum_rate) = crate::sampler::read_audio(std::path::Path::new(a[0]), 0, None).unwrap();
        let bpm: f64 = a[2].parse().unwrap();
        let at: f64 = a[3].parse().unwrap();
        let m = melody_on_grid(&hum, hum_rate, bpm, 0.0).unwrap();
        eprintln!("AS SUNG\n{}", m.report());
        for n in &m.notes {
            eprintln!("note {} {:.2}-{:.2}", n.midi, n.seconds.0, n.seconds.1);
        }
        let (l, r, rate) = crate::sampler::read_audio_stereo(std::path::Path::new(a[1])).unwrap();
        let fit = fit_to_mix(&m, at, &l, &r, rate).unwrap();
        eprintln!("{fit:?} sure {}", fit.sure());
        let sung = melody_on_grid(&hum, hum_rate, bpm, -(at + fit.lag)).unwrap().shifted(fit.shift);
        eprintln!("SUNG\n{}", sung.report());
        let (lead, bass) = lead_and_bass(&l, &r, rate, Some((bpm, 0.0)));
        let (lead, bass) = (lead.unwrap(), bass.unwrap());
        let last = sung.notes.iter().map(|n| n.start + n.beats).fold(0.0, f64::max);
        for (name, m) in [("lead", &lead), ("bass", &bass)] {
            let notes: Vec<String> = m.notes.iter().filter(|n| n.start < last + 1.0).map(|n| format!("{}@{}", n.midi, n.start)).collect();
            eprintln!("{name}: {}", notes.join(" "));
        }
        // A sung note is found when the line plays its pitch (any octave) while it sounds.
        let found = |m: &Melody, octave_free: bool| {
            sung.notes
                .iter()
                .filter(|s| {
                    m.notes.iter().any(|n| {
                        let same = if octave_free { (n.midi - s.midi).rem_euclid(12) == 0 } else { n.midi == s.midi };
                        same && n.start < s.start + s.beats && n.start + n.beats > s.start
                    })
                })
                .count()
        };
        eprintln!(
            "found {} of {} sung notes in the lead ({} any octave), {} in the bass any octave",
            found(&lead, false),
            sung.notes.len(),
            found(&lead, true),
            found(&bass, true)
        );
    }

    /// For tuning: SALT_DUMP=song.wav prints what salt hears, one fact per line, to score
    /// against the song's own MIDI.
    #[test]
    #[ignore]
    fn dump_a_song() {
        let path = std::env::var("SALT_DUMP").unwrap();
        let heard = listen_file(std::path::Path::new(&path), None, None).unwrap();
        println!("bpm {} downbeat {:.3} key {}", heard.bpm, heard.first_downbeat, heard.key.name());
        for bar in &heard.bars {
            let chords: Vec<String> = bar.chords.iter().map(|c| c.map_or("-".into(), |c| c.name(heard.key))).collect();
            let row = |r: &[f32; 16]| r.iter().map(|v| format!("{:.2}", v)).collect::<Vec<_>>().join(",");
            let levels = bar.drum_levels.map(|l| format!("{l:.1}")).join(",");
            println!(
                "bar {:.3} {} {} kick {} snare {} hat {} levels {levels}",
                bar.start,
                chords[0],
                chords[1],
                row(&bar.kick),
                row(&bar.snare),
                row(&bar.hat)
            );
        }
        for p in &heard.parts {
            let [kick, snare, hat] = heard.drum_patterns(p.label).map(|p| p.unwrap_or_else(|| "................".into()));
            println!("part {} {} {} kick {kick} snare {snare} hat {hat}", p.first, p.bars, p.label);
        }
        for (name, line) in [("lead", &heard.melody), ("bass", &heard.bass)] {
            for n in line.iter().flat_map(|m| &m.notes) {
                println!("{name} {:.3} {:.3} {}", n.seconds.0, n.seconds.1, n.midi);
            }
        }
    }

    /// For tuning: SALT_LINES=stem.wav,bpm prints the lead and bass salt finds in one
    /// part on its own (bar 1 at 0 s), lines like `dump_a_song`'s, to score a stem.
    #[test]
    #[ignore]
    fn dump_lines() {
        let v = std::env::var("SALT_LINES").unwrap();
        let (path, bpm) = v.split_once(',').unwrap();
        let (l, r, rate) = crate::sampler::read_audio_stereo(std::path::Path::new(path)).unwrap();
        let (lead, bass) = lead_and_bass(&l, &r, rate, Some((bpm.parse().unwrap(), 0.0)));
        for (name, line) in [("lead", lead), ("bass", bass)] {
            for n in line.iter().flat_map(|m| &m.notes) {
                println!("{name} {:.3} {:.3} {}", n.seconds.0, n.seconds.1, n.midi);
            }
        }
    }

    /// For tuning: SALT_VOICE=stem.wav,bpm prints one voice's notes ("voice start end
    /// midi", in seconds), to score a mix's lines against a part's own stem.
    #[test]
    #[ignore]
    fn dump_a_voice() {
        let v = std::env::var("SALT_VOICE").unwrap();
        let (path, bpm) = v.split_once(',').unwrap();
        let (audio, rate) = crate::sampler::read_audio(std::path::Path::new(path), 0, None).unwrap();
        let m = melody_on_grid(&audio, rate, bpm.parse().unwrap(), 0.0).unwrap();
        for n in &m.notes {
            println!("voice {:.3} {:.3} {}", n.seconds.0, n.seconds.1, n.midi);
        }
    }

    /// For tuning: SALT_CONTOURS=mix.wav,out.txt writes every pitch line salt found in
    /// the mix, one per line: first frame, frames a second, vibrato, then pitch:salience:own
    /// per frame (pitch as fractional MIDI).
    #[test]
    #[ignore]
    fn dump_contours() {
        let v = std::env::var("SALT_CONTOURS").unwrap();
        let (mix, out) = v.split_once(',').unwrap();
        let (l, r, rate) = crate::sampler::read_audio_stereo(std::path::Path::new(mix)).unwrap();
        let lines = lines_of(&l, &r, rate);
        let mut text = String::new();
        for c in &lines.contours {
            let frames: Vec<String> =
                (0..c.pitch.len()).map(|i| format!("{:.2}:{:.1}:{:.1}", steps_to_midi(c.pitch[i]), c.salience[i], c.own[i])).collect();
            text.push_str(&format!("{} {:.4} {} {}\n", c.first, lines.fps, c.vibrato, frames.join(" ")));
        }
        std::fs::write(out, text).unwrap();
    }

    /// For tuning: SALT_PRESENCE=mix.wav,notes.txt (lines of "part start end midi", in
    /// seconds) prints how strongly each part sounds in the mix: its pitch's salience
    /// against the strongest in the frame, and how often it is the strongest.
    #[test]
    #[ignore]
    fn presence_of_parts() {
        let v = std::env::var("SALT_PRESENCE").unwrap();
        let (mix, notes) = v.split_once(',').unwrap();
        let (l, r, rate) = crate::sampler::read_audio_stereo(std::path::Path::new(mix)).unwrap();
        let lines = lines_of(&l, &r, rate);
        let step_of = |midi: f64| (midi - steps_to_midi(0.0)) * 100.0 / LEAD_CENTS;
        let near = 70.0 / LEAD_CENTS;
        // Per part: frames, salience share, strongest, a peak at its pitch, rank of that peak.
        let mut parts: std::collections::BTreeMap<String, [f64; 5]> = Default::default();
        for line in std::fs::read_to_string(notes).unwrap().lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (s, e, midi): (f64, f64, f64) = (f[1].parse().unwrap(), f[2].parse().unwrap(), f[3].parse().unwrap());
            let target = step_of(midi);
            let part = parts.entry(f[0].to_string()).or_default();
            for peaks in lines.peaks.get((s * lines.fps) as usize..((e * lines.fps) as usize).min(lines.count)).unwrap_or(&[]) {
                let top = peaks.iter().map(|p| p.1).fold(0.0, f64::max);
                if top <= 0.0 {
                    continue;
                }
                let here = peaks.iter().filter(|p| (p.0 - target).abs() <= near).map(|p| p.1).fold(0.0, f64::max);
                part[0] += 1.0;
                part[1] += here / top;
                part[2] += if here >= top { 1.0 } else { 0.0 };
                if here > 0.0 {
                    part[3] += 1.0;
                    part[4] +=
                        peaks.iter().filter(|p| p.1 > here && (p.0 >= step_of(54.0)) == (target >= step_of(54.0))).count() as f64 + 1.0;
                }
            }
        }
        for (name, [n, share, strongest, found, rank]) in parts {
            println!(
                "{name}: salience {:.2} of the strongest, strongest in {:.0}%, a peak at its pitch in {:.0}% of frames, ranked {:.1} in its register",
                share / n,
                100.0 * strongest / n,
                100.0 * found / n,
                rank / found.max(1.0)
            );
        }
    }

    use super::*;
    use crate::driver;

    fn render(source: &str) -> (Vec<f32>, u32) {
        let compiled = driver::compile_with(source, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let rendered = compiled.song.render(44_100, false);
        (rendered.mono(), rendered.sample_rate)
    }

    #[test]
    fn hears_a_songs_tempo_at_any_rate() {
        // Funk at 104 was heard as 83.2 at 22,050 Hz and 86.7 at 8,000 (whole-frame lags,
        // and a syncopated line repeating every five sixteenths).
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/songs/funk_slick_shoes.slt");
        let compiled = driver::compile_with(&std::fs::read_to_string(path).unwrap(), None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let options = crate::music::RenderOptions { sections: Some(vec!["groove".into(), "horns".into()]), ..Default::default() };
        for rate in [8_000, 22_050] {
            let rendered = compiled.song.render_with(rate, &options);
            let heard = listen(&rendered.mono(), rate).unwrap();
            assert!((heard.bpm - 104.0).abs() < 0.3, "{} Hz: bpm {}", rate, heard.bpm);
        }
    }

    #[test]
    fn hears_tempo_key_chords_and_drums() {
        let (audio, rate) = render(
            "bpm 96\nkey A minor\n\
             section a\n  epiano octave 3 w{Am} | w{Dm} | w{E7} | w{Am} | w{Am} | w{Dm} | w{E7} | w{Am} |\n\
             \x20 bass hA1 hA1 | hD2 hD2 | hE2 hE2 | hA1 hA1 | hA1 hA1 | hD2 hD2 | hE2 hE2 | hA1 hA1 |\n\
             \x20 kick \"x.......x.......\"\n  snare \"....x.......x...\"\n  hihat \"x.x.x.x.x.x.x.x.\"\nend_section\n",
        );
        let heard = listen(&audio, rate).unwrap();
        assert!((heard.bpm - 96.0).abs() < 0.3, "bpm {}", heard.bpm);
        assert_eq!(heard.key, Key { root: 9, minor: true }, "{}", heard.report());
        let roots: Vec<usize> = heard.bars.iter().take(8).filter_map(|b| b.chords[0].map(|c| c.root)).collect();
        assert_eq!(&roots[..4], &[9, 2, 4, 9], "{}", heard.report());
        let kick = heard.average(0, |b| b.kick);
        assert_eq!(pattern(&kick, None).unwrap(), "x.......x.......", "{}", heard.report());
        let snare = pattern_with(&heard.average(0, |b| b.snare), Some(&kick), Some(&heard.average(0, |b| b.hat))).unwrap();
        assert_eq!(snare, "....X.......X...", "{}", heard.report());
        assert_eq!(snare.find(|c| c != '.'), Some(4), "{}", heard.report());
        // The sketch is a song salt can play.
        let sketch = heard.to_salt("test");
        let compiled = driver::compile_with(&sketch, None, false, None, false);
        assert!(compiled.ok(), "{}\n{:?}", sketch, compiled.errors);
    }

    #[test]
    fn keeps_the_beat_and_hears_no_drums_where_there_are_none() {
        // Chords struck on every 8th start notes off the beat as often as on it; only
        // the kick says where the beat is. The intro has no drums at all.
        let stabs = "e{Gm} {Gm} {Gm} {Gm} {Gm} {Gm} {Gm} {Gm} | e{Eb} {Eb} {Eb} {Eb} {Eb} {Eb} {Eb} {Eb} | e{Bb} {Bb} {Bb} {Bb} {Bb} {Bb} {Bb} {Bb} | e{F} {F} {F} {F} {F} {F} {F} {F} |";
        let (audio, rate) = render(&format!(
            "bpm 106\nkey G minor\n\
             section intro\n  epiano octave 4 {stabs}\nend_section\n\
             section drop\n  epiano octave 4 {stabs} {stabs}\n  kick \"x...x...x...x...\"\n  snare \"....x.......x...\"\n  hihat \"x.x.x.x.x.x.x.x.\"\nend_section\n\
             play intro drop\n"
        ));
        let heard = listen(&audio, rate).unwrap();
        assert!((heard.bpm - 106.0).abs() < 0.3, "bpm {}", heard.bpm);
        assert!(heard.first_downbeat.abs() < 0.06, "bar 1 at {:.3} s\n{}", heard.first_downbeat, heard.report());
        let part_at = |bar: usize| heard.parts.iter().find(|p| (p.first..p.first + p.bars).contains(&bar)).unwrap().label;
        assert_eq!(heard.drum_patterns(part_at(0)), [None, None, None], "{}", heard.report());
        let [kick, _, hats] = heard.drum_patterns(part_at(8));
        assert_eq!(kick.as_deref(), Some("x...x...x...x..."), "{}", heard.report());
        assert!(hats.is_some(), "{}", heard.report());
    }

    #[test]
    fn finds_bar_one_under_plucked_8ths() {
        // Bright plucks on every 8th, chords a third apart (Gm and Eb blend into Ebmaj7
        // across a bar line), a kick on every beat and a snare on 2 and 4.
        let stabs = "e{Gm} {Gm} {Gm} {Gm} {Gm} {Gm} {Gm} {Gm} | e{Eb} {Eb} {Eb} {Eb} {Eb} {Eb} {Eb} {Eb} | e{Bb} {Bb} {Bb} {Bb} {Bb} {Bb} {Bb} {Bb} | e{F} {F} {F} {F} {F} {F} {F} {F} |";
        let (audio, rate) = render(&format!(
            "bpm 106\nkey G minor\nsection a\n  pluck octave 4 {stabs} {stabs}\n  kick \"x...x...x...x...\"\n  snare \"....x.......x...\"\nend_section\n"
        ));
        let heard = listen(&audio, rate).unwrap();
        assert!(heard.first_downbeat.abs() < 0.06, "bar 1 at {:.3} s\n{}", heard.first_downbeat, heard.report());
    }

    #[test]
    fn puts_the_beat_on_the_kick_not_the_offbeat_claps() {
        let (audio, rate) = render(
            "bpm 106\nkey G minor\nsection a\n  epiano octave 3 w{Gm} | w{Eb} | w{Bb} | w{F} | w{Gm} | w{Eb} | w{Bb} | w{F} |\n\
             \x20 kick \"x...x...x...x...\"\n  clap \"..X...X...X...X.\"\n  open_hat \"..x...x...x...x.\"\nend_section\n",
        );
        let heard = listen(&audio, rate).unwrap();
        assert!(heard.first_downbeat.abs() < 0.06, "bar 1 at {:.3} s\n{}", heard.first_downbeat, heard.report());
        let [kick, ..] = heard.drum_patterns(0);
        assert_eq!(kick.as_deref(), Some("x...x...x...x..."), "{}", heard.report());
    }

    #[test]
    fn follows_a_melody() {
        let tune = "eC5 D5 qE5 eG5 E5 qD5 | hC5 qE5 G5 | q.A5 eG5 qE5 D5 | wC5 |";
        let (audio, rate) = render(&format!("bpm 100\nsection a\n  flute {}\nend_section\n", tune));
        let heard = melody(&audio, rate, Some(100.0)).unwrap();
        let names: Vec<String> = heard.notes.iter().map(|n| note_name(n.midi, Key { root: 0, minor: false })).collect();
        assert_eq!(names, ["C5", "D5", "E5", "G5", "E5", "D5", "C5", "E5", "G5", "A5", "G5", "E5", "D5", "C5"], "{}", heard.report());
        let starts: Vec<f64> = heard.notes.iter().map(|n| n.start).collect();
        assert_eq!(starts[..6], [0.0, 0.5, 1.0, 2.0, 2.5, 3.0], "{}", heard.report());
        // Without the tempo, the notes still come out, on a grid of their own.
        let guessed = melody(&audio, rate, None).unwrap();
        assert_eq!(guessed.notes.len(), 14, "{}", guessed.report());
        let sketch = heard.to_salt("tune", "flute");
        let compiled = driver::compile_with(&sketch, None, false, None, false);
        assert!(compiled.ok(), "{}\n{:?}", sketch, compiled.errors);
    }

    /// Notes of `tune` (salt lengths and pitches, bars marked) as (MIDI, beat).
    fn notes_of(tune: &str) -> Vec<(i32, f64)> {
        let (audio, rate) = render(&format!("bpm 100\nsection a\n  flute {}\nend_section\n", tune));
        melody(&audio, rate, Some(100.0)).unwrap().notes.iter().map(|n| (n.midi, n.start)).collect()
    }

    /// How many of the true notes were heard (right pitch, within a 16th), and how many
    /// heard notes are true.
    fn score(heard: &Melody, truth: &[(i32, f64)]) -> (f64, f64) {
        let near = |m: i32, t: f64, list: &[(i32, f64)]| list.iter().any(|(m2, t2)| m == *m2 && (t - t2).abs() <= 0.26);
        let heard: Vec<(i32, f64)> = heard.notes.iter().map(|n| (n.midi, n.start)).collect();
        let found = truth.iter().filter(|(m, t)| near(*m, *t, &heard)).count();
        let right = heard.iter().filter(|(m, t)| near(*m, *t, truth)).count();
        (found as f64 / truth.len() as f64, right as f64 / heard.len().max(1) as f64)
    }

    fn render_stereo(source: &str) -> (Vec<f32>, Vec<f32>, u32) {
        let compiled = driver::compile_with(source, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let r = compiled.song.render(44_100, false);
        if r.left.is_empty() {
            (r.samples.clone(), r.samples, r.sample_rate)
        } else {
            (r.left, r.right, r.sample_rate)
        }
    }

    #[test]
    fn hears_the_lead_in_a_mix() {
        let tune =
            "eC5 D5 qE5 eG5 E5 qD5 | hC5 qE5 G5 | q.A5 eG5 qE5 D5 | wC5 | eE5 F5 qG5 eA5 G5 qE5 | hD5 qC5 D5 | q.E5 eD5 qC5 A4 | wG4 |";
        let truth = notes_of(tune);
        for (label, lead_line, chords) in [
            ("flute, chords in the middle", "flute volume 1.0", "epiano octave 3 volume 0.8"),
            ("flute, chords spread wide", "flute volume 1.0", "epiano octave 3 volume 0.8 pan -0.7"),
            ("saw, a pad as loud", "saw volume 1.0", "pad octave 3 volume 0.75"),
            ("lead, strings as loud around it", "lead volume 0.7", "strings octave 4 volume 0.6 pan 0.5"),
        ] {
            let (l, r, rate) = render_stereo(&format!(
                "bpm 100\nkey C major\nsection a\n  {lead_line} {tune}\n  {chords} w{{C}} | w{{Am}} | w{{F}} | w{{G}} | w{{C}} | w{{Am}} | w{{F}} | w{{G}} |\n\
                 \x20 bass hC2 C2 | hA1 A1 | hF1 F1 | hG1 G1 | hC2 C2 | hA1 A1 | hF1 F1 | hG1 G1 |\n\
                 \x20 kick \"x.......x.......\"\n  snare \"....x.......x...\"\n  hihat \"x.x.x.x.x.x.x.x.\"\nend_section\n"
            ));
            let heard = lead(&l, &r, rate, Some((100.0, 0.0))).unwrap();
            let (found, right) = score(&heard, &truth);
            eprintln!("{label}: found {:.0}%, right {:.0}%\n{}", found * 100.0, right * 100.0, heard.report());
            assert!(found >= 0.8 && right >= 0.8, "{label}: found {found:.2}, right {right:.2}\n{}", heard.report());
        }
    }

    #[test]
    fn a_hum_along_lands_on_the_songs_bars() {
        // The song is at bar 2 (2.4 s at 100 bpm) when the recording starts, and the
        // voice comes in half a second later, on beat 2 of bar 2.
        let (audio, rate) = render("bpm 100\nsection a\n  flute w_ | q_ eC5 e_ eE5 e_ eG5 e_ |\nend_section\n");
        let take = &audio[(2.4 * rate as f64) as usize..];
        let heard = melody_on_grid(take, rate, 100.0, -2.4).unwrap();
        let placed: Vec<(i32, f64)> = heard.notes.iter().map(|n| (n.midi, n.start)).collect();
        assert_eq!(placed, [(72, 5.0), (76, 6.0), (79, 7.0)], "{}", heard.report());
    }

    #[test]
    fn a_hum_along_is_fitted_to_the_song() {
        // The song's lead starts on C5; the hum sings it a fourth and an octave lower
        // (from G3), and the take starts 0.15 s late, so the hum looks early.
        let song = "bpm 100\nsection a\n  saw volume 0.6 w_ | qC5 D5 E5 G5 | qE5 D5 hC5 | qA4 C5 D5 E5 | wD5 |\n  \
                    bass w_ | hC2 G2 | hA1 F1 | hF1 C2 | wG1 |\nend_section\n";
        let (l, r, rate) = render_stereo(song);
        let (hum, hum_rate) = render("bpm 100\nsection a\n  flute w_ | qG3 A3 B3 D4 | qB3 A3 hG3 | qE3 G3 A3 B3 | wA3 |\nend_section\n");
        let take = &hum[(0.15 * hum_rate as f64) as usize..];
        let heard = melody_on_grid(take, hum_rate, 100.0, 0.0).unwrap();
        let fit = fit_to_mix(&heard, 0.0, &l, &r, rate).unwrap();
        assert!(fit.sure(), "{fit:?}");
        assert_eq!(fit.shift, 17, "{fit:?}");
        assert!((fit.lag - 0.15).abs() <= 0.1, "{fit:?}");
        let moved = melody_on_grid(take, hum_rate, 100.0, -fit.lag).unwrap().shifted(fit.shift);
        let first: Vec<(i32, f64)> = moved.notes.iter().take(4).map(|n| (n.midi, n.start)).collect();
        assert_eq!(first, [(72, 4.0), (74, 5.0), (76, 6.0), (79, 7.0)], "{}", moved.report());
    }

    #[test]
    fn a_detuned_voice_is_named_by_its_own_tuning() {
        // A sine sung 30 cents flat: still C5, E5, G5.
        let rate = 22_050u32;
        let mut audio = Vec::new();
        for midi in [72.0, 76.0, 79.0] {
            let hz = 440.0 * 2f64.powf((midi - 0.3 - 69.0) / 12.0);
            for i in 0..(rate as usize / 2) {
                let t = i as f64 / rate as f64;
                let env = (t * 40.0).min(1.0) * ((0.5 - t) * 40.0).min(1.0);
                audio.push((0.4 * env * (2.0 * std::f64::consts::PI * hz * t).sin()) as f32);
            }
        }
        let heard = melody(&audio, rate, Some(120.0)).unwrap();
        let midis: Vec<i32> = heard.notes.iter().map(|n| n.midi).collect();
        assert_eq!(midis, [72, 76, 79], "{}", heard.report());
        assert!((heard.tuning_cents + 30.0).abs() < 8.0, "{}", heard.tuning_cents);
    }

    #[test]
    fn writes_lengths_salt_has() {
        let key = Key { root: 0, minor: false };
        assert_eq!(write_bar(&[(Some(60), 1.25), (None, 0.75), (Some(62), 2.0)], key), "qC4 s_ e._ hD4");
        assert_eq!(compact("eC5 eD5 qE5 qG5 | e_ eA5 h.C5"), "eC5 D5 qE5 G5 | e_ A5 h.C5");
    }

    #[test]
    fn listening_refuses_what_it_cannot_work_with() {
        let quiet = vec![0.0f32; 20_000];
        assert!(listen(&quiet, 2_000).unwrap_err().contains("Hz"));
        assert!(melody(&quiet, 1_000, None).unwrap_err().contains("Hz"));
        assert!(melody(&quiet, 22_050, Some(0.001)).unwrap_err().contains("tempo"));
        assert!(melody_on_grid(&quiet, 22_050, 120.0, 1e12).unwrap_err().contains("Bar 1"));
        let (lead, bass) = lead_and_bass(&quiet, &quiet, 22_050, Some((f64::INFINITY, 0.0)));
        assert!(lead.is_err() && bass.is_err());
        // Silence is silence, not "too short".
        assert!(listen(&vec![0.0f32; 44_100 * 6], 44_100).unwrap_err().contains("Silence"));
    }

    #[test]
    fn a_time_range_says_what_is_wrong_in_words() {
        assert!(span(0, 44_100, None, None).unwrap_err().contains("empty"));
        let backwards = span(44_100 * 10, 44_100, Some(5.0), Some(2.0)).unwrap_err();
        assert!(backwards.contains("from 5.00 s to 2.00 s") && !backwards.contains("Some"), "{}", backwards);
        assert!(span(44_100, 44_100, Some(f64::NAN), None).unwrap_err().contains("`from`"));
        assert!(span(44_100, 44_100, None, Some(-1.0)).unwrap_err().contains("`to`"));
        assert_eq!(span(44_100 * 10, 44_100, Some(1.0), None), Ok((44_100, 441_000)));
    }

    #[test]
    fn a_pitch_is_never_thrown_past_the_lag_range() {
        // Tones below, inside and above what YIN looks for: the lag it answers stays next
        // to the range it searched, so the pitch is a finite note (a lag thrown to zero or
        // below made every note of a melody NaN, written as C-1).
        let sr = 22_050.0;
        let (min_lag, max_lag) = ((sr / 1100.0f64).floor() as usize, (sr / 60.0f64).ceil() as usize);
        for hz in [20.0, 31.0, 45.0, 59.0, 61.0, 220.0, 1050.0, 1200.0, 1500.0, 2500.0, 4000.0] {
            for phase in [0.0, 0.3, 1.1] {
                let x: Vec<f32> = (0..4096).map(|i| (2.0 * std::f64::consts::PI * hz * i as f64 / sr + phase).sin() as f32).collect();
                let (lag, _) = yin(&x, 100, 512, min_lag.max(2), max_lag);
                assert!(lag.is_finite() && lag >= min_lag as f64 - 1.0 && lag <= max_lag as f64 + 1.0, "{} Hz: lag {}", hz, lag);
            }
        }
        // A frame with no usable pitch does not poison the tuning of the rest.
        let mut pitch = vec![Some(60.0); 40];
        pitch.extend(vec![Some(f64::NAN); 3]);
        pitch.extend(vec![Some(64.0); 40]);
        let (notes, offset) = notes_from_frames(pitch, &[0.5; 83], 86.0, SOLO).unwrap();
        assert!(offset.is_finite() && notes.iter().all(|n| (12..=120).contains(&n.2)), "{:?} {}", notes, offset);
    }
}
