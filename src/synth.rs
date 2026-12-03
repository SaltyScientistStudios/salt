//! Salt's own synthesizer: a patch of oscillators (with detuned unison), a filter with its
//! own envelope, an amplitude envelope, a pitch envelope and LFOs. It needs no samples, so
//! it plays the same everywhere salt runs, games included.
//!
//! ```text
//! patch acid
//!   osc saw
//!   osc square octave -1 level 0.5
//!   unison 5 detune 20
//!   filter lowpass 600 resonance 0.7 slope 24 keytrack 0.5
//!   filter_envelope amount 3000 decay 0.25 sustain 0.1
//!   envelope attack 0.005 decay 0.3 sustain 0.7 release 0.2
//!   lfo cutoff rate 0.5 depth 400
//! end_patch
//! ```

use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Sine,
    Triangle,
    Saw,
    Square,
    /// A square whose high part is `width` of the cycle (0.5 is a square).
    Pulse,
    Noise,
}

impl Shape {
    const NAMES: [(&'static str, Shape); 6] = [
        ("sine", Shape::Sine),
        ("triangle", Shape::Triangle),
        ("saw", Shape::Saw),
        ("square", Shape::Square),
        ("pulse", Shape::Pulse),
        ("noise", Shape::Noise),
    ];

    fn parse(word: &str) -> Option<Shape> {
        Self::NAMES.iter().find(|(n, _)| *n == word).map(|(_, s)| *s)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Oscillator {
    pub shape: Shape,
    /// Octaves, semitones and cents above the note.
    pub octave: f64,
    pub semitones: f64,
    pub cents: f64,
    pub level: f64,
    /// A pulse's high part, 0.05 to 0.95.
    pub width: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FilterKind {
    Lowpass,
    Highpass,
    Bandpass,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Filter {
    pub kind: FilterKind,
    /// Hz, at middle C when it follows the keys.
    pub cutoff: f64,
    /// 0 (none) to 1 (close to ringing).
    pub resonance: f64,
    /// 12 or 24 dB per octave.
    pub slope: u8,
    /// How far the cutoff follows the note: 0 stays put, 1 moves with the pitch.
    pub keytrack: f64,
}

/// Attack, decay and release in seconds; sustain is a level from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Envelope {
    pub attack: f64,
    pub decay: f64,
    pub sustain: f64,
    pub release: f64,
}

impl Envelope {
    /// The level `t` seconds in while the key is held.
    fn held(&self, t: f64) -> f64 {
        if t < self.attack {
            return t / self.attack;
        }
        let d = (t - self.attack) / self.decay.max(1e-4);
        self.sustain + (1.0 - self.sustain) * (-4.6 * d).exp()
    }

    /// The level `t` seconds in for a key released after `hold` seconds.
    fn at(&self, t: f64, hold: f64) -> f64 {
        if t <= hold {
            return self.held(t);
        }
        let x = ((t - hold) / self.release.max(1e-4)).min(1.0);
        self.held(hold) * (1.0 - x) * (1.0 - x)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FilterEnvelope {
    /// Hz the envelope opens the filter by at its peak (negative closes it).
    pub amount: f64,
    pub envelope: Envelope,
    /// How much a softer note opens it less: 0 not at all, 1 in proportion.
    pub velocity: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    /// Cents.
    Pitch,
    /// Hz.
    Cutoff,
    /// 0 to 1: how far the level dips.
    Volume,
    /// A pulse's width, 0 to 0.45.
    Width,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LfoShape {
    Sine,
    Triangle,
    Square,
    Saw,
    /// A new random value each cycle (sample and hold).
    Random,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lfo {
    pub target: Target,
    /// Cycles a second.
    pub rate: f64,
    pub depth: f64,
    pub shape: LfoShape,
    /// Seconds before it starts; it then fades in over a fifth of a second.
    pub delay: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    pub name: String,
    pub oscillators: Vec<Oscillator>,
    /// Voices per oscillator, and the cents between the outermost two.
    pub unison: usize,
    pub detune: f64,
    pub filter: Option<Filter>,
    pub filter_envelope: Option<FilterEnvelope>,
    pub envelope: Envelope,
    /// Semitones the pitch starts away from the note, and the seconds it takes to arrive.
    pub pitch_envelope: Option<(f64, f64)>,
    pub lfos: Vec<Lfo>,
    /// Saturation after the filter, 0 (clean) to 1.
    pub drive: f64,
}

/// Every word a patch line can start with, for errors and the reference.
pub const LINES: [&str; 8] = ["osc", "unison", "filter", "filter_envelope", "envelope", "pitch_envelope", "lfo", "drive"];

impl Patch {
    /// Read a patch from its lines (source line number, text), as written between
    /// `patch name` and `end_patch`. Errors name the line they are on.
    pub fn parse(name: &str, lines: &[(u64, String)]) -> Result<Patch, Vec<(u64, String)>> {
        let mut patch = Patch {
            name: name.to_string(),
            oscillators: Vec::new(),
            unison: 1,
            detune: 0.0,
            filter: None,
            filter_envelope: None,
            envelope: Envelope { attack: 0.005, decay: 0.3, sustain: 1.0, release: 0.15 },
            pitch_envelope: None,
            lfos: Vec::new(),
            drive: 0.0,
        };
        let mut errors = Vec::new();
        for (line, text) in lines {
            let words: Vec<&str> = text.split_whitespace().collect();
            if words.is_empty() {
                continue;
            }
            if let Err(e) = patch.read_line(&words) {
                errors.push((*line, e));
            }
        }
        if patch.oscillators.is_empty() && errors.is_empty() {
            let line = lines.first().map_or(0, |l| l.0);
            errors.push((line, format!("Patch '{}' has no oscillator: add one, like: osc saw", name)));
        }
        if errors.is_empty() {
            Ok(patch)
        } else {
            Err(errors)
        }
    }

    fn read_line(&mut self, words: &[&str]) -> Result<(), String> {
        let (head, rest) = (words[0], &words[1..]);
        match head {
            "osc" => {
                let shape_word = rest.first().ok_or("Expected a shape after 'osc', like: osc saw")?;
                let shape = Shape::parse(shape_word)
                    .ok_or_else(|| format!("Unknown oscillator shape '{}': use {}", shape_word, Shape::NAMES.map(|n| n.0).join(", ")))?;
                let mut osc = Oscillator { shape, octave: 0.0, semitones: 0.0, cents: 0.0, level: 1.0, width: 0.5 };
                for (key, value) in pairs(&rest[1..], "osc")? {
                    match key {
                        "octave" => osc.octave = within(key, value, -4.0, 4.0)?,
                        "semitones" => osc.semitones = within(key, value, -48.0, 48.0)?,
                        "cents" => osc.cents = within(key, value, -100.0, 100.0)?,
                        "level" => osc.level = within(key, value, 0.0, 4.0)?,
                        "width" => osc.width = within(key, value, 0.05, 0.95)?,
                        _ => return Err(unknown(key, "osc", "octave, semitones, cents, level, width")),
                    }
                }
                if self.oscillators.len() == 4 {
                    return Err("A patch has at most 4 oscillators".into());
                }
                self.oscillators.push(osc);
            }
            "unison" => {
                let voices = rest.first().ok_or("Expected a number of voices after 'unison', like: unison 5 detune 20")?;
                self.unison = within("unison", voices, 1.0, 9.0)? as usize;
                for (key, value) in pairs(&rest[1..], "unison")? {
                    match key {
                        "detune" => self.detune = within(key, value, 0.0, 100.0)?,
                        _ => return Err(unknown(key, "unison", "detune")),
                    }
                }
            }
            "filter" => {
                let kind_word = rest.first().ok_or("Expected lowpass, highpass or bandpass after 'filter', like: filter lowpass 800")?;
                let kind = match *kind_word {
                    "lowpass" => FilterKind::Lowpass,
                    "highpass" => FilterKind::Highpass,
                    "bandpass" => FilterKind::Bandpass,
                    other => return Err(format!("Unknown filter '{}': use lowpass, highpass or bandpass", other)),
                };
                let cutoff = rest.get(1).ok_or("Expected a cutoff in Hz, like: filter lowpass 800")?;
                let mut filter =
                    Filter { kind, cutoff: within("cutoff", cutoff, 20.0, 20_000.0)?, resonance: 0.0, slope: 12, keytrack: 0.0 };
                for (key, value) in pairs(&rest[2..], "filter")? {
                    match key {
                        "resonance" => filter.resonance = within(key, value, 0.0, 1.0)?,
                        "keytrack" => filter.keytrack = within(key, value, 0.0, 1.0)?,
                        "slope" => {
                            filter.slope = match value {
                                "12" => 12,
                                "24" => 24,
                                _ => return Err("A filter's slope is 12 or 24 (dB per octave)".into()),
                            }
                        }
                        _ => return Err(unknown(key, "filter", "resonance, slope, keytrack")),
                    }
                }
                self.filter = Some(filter);
            }
            "filter_envelope" => {
                let mut env = FilterEnvelope {
                    amount: 0.0,
                    envelope: Envelope { attack: 0.0, decay: 0.3, sustain: 0.0, release: 0.2 },
                    velocity: 0.0,
                };
                for (key, value) in pairs(rest, "filter_envelope")? {
                    match key {
                        "amount" => env.amount = within(key, value, -20_000.0, 20_000.0)?,
                        "velocity" => env.velocity = within(key, value, 0.0, 1.0)?,
                        _ => read_envelope(&mut env.envelope, key, value, "filter_envelope", "amount, velocity, ")?,
                    }
                }
                self.filter_envelope = Some(env);
            }
            "envelope" => {
                for (key, value) in pairs(rest, "envelope")? {
                    read_envelope(&mut self.envelope, key, value, "envelope", "")?;
                }
            }
            "pitch_envelope" => {
                let mut env = (0.0, 0.05);
                for (key, value) in pairs(rest, "pitch_envelope")? {
                    match key {
                        "semitones" => env.0 = within(key, value, -48.0, 48.0)?,
                        "decay" => env.1 = within(key, value, 0.001, 10.0)?,
                        _ => return Err(unknown(key, "pitch_envelope", "semitones, decay")),
                    }
                }
                self.pitch_envelope = Some(env);
            }
            "lfo" => {
                let target_word = rest.first().ok_or("Expected what the lfo moves, like: lfo cutoff rate 2 depth 400")?;
                let target = match *target_word {
                    "pitch" => Target::Pitch,
                    "cutoff" => Target::Cutoff,
                    "volume" => Target::Volume,
                    "width" => Target::Width,
                    other => return Err(format!("An lfo moves pitch, cutoff, volume or width, not '{}'", other)),
                };
                let mut lfo = Lfo { target, rate: 5.0, depth: 0.0, shape: LfoShape::Sine, delay: 0.0 };
                for (key, value) in pairs(&rest[1..], "lfo")? {
                    match key {
                        "rate" => lfo.rate = within(key, value, 0.01, 100.0)?,
                        "depth" => {
                            let (low, high) = match target {
                                Target::Pitch => (0.0, 2400.0),
                                Target::Cutoff => (0.0, 20_000.0),
                                Target::Volume => (0.0, 1.0),
                                Target::Width => (0.0, 0.45),
                            };
                            lfo.depth = within(key, value, low, high)?
                        }
                        "delay" => lfo.delay = within(key, value, 0.0, 30.0)?,
                        "shape" => {
                            lfo.shape = match value {
                                "sine" => LfoShape::Sine,
                                "triangle" => LfoShape::Triangle,
                                "square" => LfoShape::Square,
                                "saw" => LfoShape::Saw,
                                "random" => LfoShape::Random,
                                other => return Err(format!("An lfo's shape is sine, triangle, square, saw or random, not '{}'", other)),
                            }
                        }
                        _ => return Err(unknown(key, "lfo", "rate, depth, shape, delay")),
                    }
                }
                if self.lfos.len() == 4 {
                    return Err("A patch has at most 4 lfos".into());
                }
                self.lfos.push(lfo);
            }
            "drive" => {
                let amount = rest.first().ok_or("Expected an amount from 0 to 1 after 'drive', like: drive 0.4")?;
                self.drive = within("drive", amount, 0.0, 1.0)?;
                if rest.len() > 1 {
                    return Err(format!("Unexpected '{}' after drive's amount", rest[1]));
                }
            }
            other => return Err(format!("A patch line starts with {}, not '{}'", LINES.join(", "), other)),
        }
        Ok(())
    }

    /// Whether notes hold their level (pads, leads) rather than fade (plucks, keys): those
    /// play legato.
    pub fn sustains(&self) -> bool {
        false
    }

    /// The built-in wave closest to it, for what needs one (placement, MIDI export).
    pub fn wave(&self) -> crate::music::Wave {
        use crate::music::Wave;
        match self.oscillators.first().map(|o| o.shape) {
            Some(Shape::Sine) => Wave::Sine,
            Some(Shape::Triangle) => Wave::Triangle,
            Some(Shape::Square | Shape::Pulse) => Wave::Square,
            _ => Wave::Saw,
        }
    }
}

fn pairs<'a>(words: &[&'a str], line: &str) -> Result<Vec<(&'a str, &'a str)>, String> {
    if words.len() % 2 == 1 {
        let last = words[words.len() - 1];
        return Err(format!("'{}' in the {} line needs a value after it, like: {} 0.5", last, line, last));
    }
    Ok(words.chunks(2).map(|p| (p[0], p[1])).collect())
}

fn within(key: &str, value: &str, low: f64, high: f64) -> Result<f64, String> {
    match value.parse::<f64>() {
        Ok(v) if (low..=high).contains(&v) => Ok(v),
        Ok(_) => Err(format!("{} goes from {} to {}, not {}", key, low, high, value)),
        Err(_) => Err(format!("Expected a number after '{}', not '{}'", key, value)),
    }
}

fn unknown(key: &str, line: &str, known: &str) -> String {
    format!("Unknown setting '{}' in the {} line: it takes {}", key, line, known)
}

fn read_envelope(env: &mut Envelope, key: &str, value: &str, line: &str, others: &str) -> Result<(), String> {
    match key {
        "attack" => env.attack = within(key, value, 0.0, 30.0)?,
        "decay" => env.decay = within(key, value, 0.001, 30.0)?,
        "sustain" => env.sustain = within(key, value, 0.0, 1.0)?,
        "release" => env.release = within(key, value, 0.001, 30.0)?,
        _ => return Err(unknown(key, line, &format!("{}attack, decay, sustain, release", others))),
    }
    Ok(())
}

/// A band-limited step correction (polyBLEP): rounds off a saw's or square's jump so it
/// does not alias into tones that are not in the note.
fn blep(t: f64, dt: f64) -> f64 {
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

/// One of the voices of an oscillator, its phase in cycles (0..1).
struct Voice {
    phase: f64,
    /// Pitch ratio over the note (octave, semitones, cents and its unison detune).
    ratio: f64,
}

/// A small, repeatable noise source (the same note sounds the same each render).
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f64 / u32::MAX as f64) * 2.0 - 1.0
    }
}

/// The two-integrator state-variable filter (Simper's), stable under fast changes.
#[derive(Default, Clone, Copy)]
struct Svf {
    ic1: f64,
    ic2: f64,
}

impl Svf {
    fn run(&mut self, x: f64, g: f64, k: f64, kind: FilterKind) -> f64 {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        match kind {
            FilterKind::Lowpass => v2,
            FilterKind::Bandpass => v1,
            FilterKind::Highpass => x - k * v1 - v2,
        }
    }
}

/// One note for [`render`] to play.
pub struct Note<'a> {
    pub frequency: f64,
    /// Seconds the key is held.
    pub held: f64,
    /// The line's volume and the velocity's loudness together.
    pub volume: f32,
    /// 1-127: also shapes the filter envelope.
    pub velocity: f32,
    /// The line's own `attack` and `release`, which win over the patch's.
    pub attack: Option<f32>,
    pub release: Option<f32>,
    /// Slides: (seconds after the start, frequency) for each note it glides into.
    pub glide: &'a [(f64, f64)],
}

/// The most a note's release rings for: longer releases are cut here (and they are inaudible
/// long before, under the rest of the song).
const LONGEST_RING: f64 = 10.0;

/// Play one note of `patch`.
pub fn render(patch: &Patch, note: &Note, sample_rate: u32) -> Vec<f32> {
    let Note { frequency, held, volume, velocity, attack, release, glide } = *note;
    let sr = sample_rate as f64;
    let mut envelope = patch.envelope;
    if let Some(a) = attack {
        envelope.attack = a as f64;
    }
    if let Some(r) = release {
        envelope.release = (r as f64).max(0.005);
    }
    envelope.release = envelope.release.min(LONGEST_RING);
    let hold = (held * 0.95).max(0.01);
    let n = ((hold + envelope.release) * sr) as usize + 1;

    // Each oscillator's voices, spread evenly across the detune and started at scattered
    // phases (a single voice starts at 0, so its attack is the same every time).
    let mut noise = Noise(0x9e37_79b9 ^ (frequency.to_bits() as u32) | 1);
    let mut oscillators: Vec<(&Oscillator, Vec<Voice>)> = Vec::new();
    for osc in &patch.oscillators {
        let base = (osc.octave + (osc.semitones + osc.cents / 100.0) / 12.0).exp2();
        let count = if osc.shape == Shape::Noise { 1 } else { patch.unison };
        let voices = (0..count)
            .map(|v| {
                let spread = if count > 1 { v as f64 / (count - 1) as f64 - 0.5 } else { 0.0 };
                let phase = if count > 1 { (noise.next() + 1.0) / 2.0 } else { 0.0 };
                Voice { phase, ratio: base * (spread * patch.detune / 1200.0).exp2() }
            })
            .collect();
        oscillators.push((osc, voices));
    }
    let total_level: f64 = patch.oscillators.iter().map(|o| o.level).sum::<f64>().max(1.0);
    let unison_gain = 1.0 / (patch.unison as f64).sqrt();

    let filter = patch.filter.as_ref();
    // Resonance lifts the cutoff by about 1/k; the input is turned down as it rises, so a
    // resonant sweep stays near the level of the open filter. A 24 dB filter is a plain
    // (Butterworth) stage then the resonant one: two resonant stages would multiply it.
    let k = filter.map_or(2.0, |f| 2.0 - 1.96 * f.resonance);
    let input_gain = filter.map_or(1.0, |f| 1.0 / (1.0 + 2.0 * f.resonance));
    let tracked = filter.map_or(0.0, |f| f.cutoff * (frequency / 261.63).powf(f.keytrack));
    let velocity_scale =
        patch.filter_envelope.as_ref().map_or(1.0, |e| 1.0 - e.velocity + e.velocity * (velocity as f64 / 127.0).clamp(0.0, 1.0));
    let mut stages = [Svf::default(); 2];
    let mut g = 0.0;

    // Each lfo's value now, and its random one for the current cycle.
    let mut held_random: Vec<(f64, i64)> = patch.lfos.iter().map(|_| (0.0, -1)).collect();
    let drive = 1.0 + patch.drive * 6.0;
    let drive_norm = drive.tanh();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 / sr;
        let (mut cents, mut cutoff_shift, mut dip, mut width_shift) = (0.0, 0.0, 0.0, 0.0);
        for (j, lfo) in patch.lfos.iter().enumerate() {
            if t < lfo.delay {
                continue;
            }
            let amount = ((t - lfo.delay) / 0.2).min(1.0) * lfo.depth;
            let cycle = (t - lfo.delay) * lfo.rate;
            let x = cycle.fract();
            let value = match lfo.shape {
                LfoShape::Sine => (2.0 * PI * x).sin(),
                LfoShape::Triangle => 1.0 - 4.0 * (x - 0.5).abs(),
                LfoShape::Square => {
                    if x < 0.5 {
                        1.0
                    } else {
                        -1.0
                    }
                }
                LfoShape::Saw => 1.0 - 2.0 * x,
                LfoShape::Random => {
                    let index = cycle.floor() as i64;
                    if held_random[j].1 != index {
                        held_random[j] = (noise.next(), index);
                    }
                    held_random[j].0
                }
            };
            match lfo.target {
                Target::Pitch => cents += value * amount,
                Target::Cutoff => cutoff_shift += value * amount,
                // A tremolo dips from full level, never above it.
                Target::Volume => dip += (1.0 - value) / 2.0 * amount,
                Target::Width => width_shift += value * amount,
            }
        }
        if let Some((semitones, decay)) = patch.pitch_envelope {
            cents += semitones * 100.0 * (-4.6 * t / decay).exp();
        }
        let mut bend = if cents == 0.0 { 1.0 } else { (cents / 1200.0).exp2() };
        if !glide.is_empty() {
            bend *= crate::music::glide_ratio(t.min(hold), frequency, glide);
        }

        let mut mix = 0.0;
        for (osc, voices) in oscillators.iter_mut() {
            let mut sum = 0.0;
            for voice in voices.iter_mut() {
                let dt = (frequency * voice.ratio * bend / sr).min(0.5);
                let p = voice.phase;
                let width = (osc.width + width_shift).clamp(0.05, 0.95);
                sum += match osc.shape {
                    Shape::Sine => (2.0 * PI * p).sin(),
                    Shape::Saw => 2.0 * p - 1.0 - blep(p, dt),
                    Shape::Square | Shape::Pulse => {
                        let w = if osc.shape == Shape::Square { 0.5 } else { width };
                        let high = if p < w { 1.0 } else { -1.0 };
                        high + blep(p, dt) - blep((p - w).rem_euclid(1.0), dt) - (2.0 * w - 1.0)
                    }
                    // a triangle's overtones are faint enough not to need the correction
                    Shape::Triangle => 4.0 * (p - 0.5).abs() - 1.0,
                    Shape::Noise => noise.next() * 0.7,
                };
                voice.phase = (p + dt).fract();
            }
            mix += sum * osc.level * if osc.shape == Shape::Noise { 1.0 } else { unison_gain };
        }
        let mut x = mix / total_level;

        if let Some(f) = filter {
            if i % 8 == 0 {
                let opened = patch.filter_envelope.as_ref().map_or(0.0, |e| e.amount * velocity_scale * e.envelope.at(t, hold));
                let cutoff = (tracked + opened + cutoff_shift).clamp(20.0, 0.45 * sr);
                g = (PI * cutoff / sr).tan();
            }
            x *= input_gain;
            if f.slope == 24 {
                x = stages[0].run(x, g, std::f64::consts::SQRT_2, f.kind);
            }
            x = stages[1].run(x, g, k, f.kind);
        }
        if patch.drive > 0.0 {
            x = (x * drive).tanh() / drive_norm;
        }
        let shape = envelope.at(t, hold);
        // Silent for good: a pluck that has died away, or the end of the release.
        if shape < 1e-5 && t > envelope.attack && (t > hold || envelope.sustain < 1e-5) {
            break;
        }
        let level = shape * (1.0 - dip.min(1.0));
        out.push((x * level * 0.6 * 0.28 * volume as f64) as f32);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn patch(text: &str) -> Result<Patch, Vec<(u64, String)>> {
        let lines: Vec<(u64, String)> = text.lines().enumerate().map(|(i, l)| (i as u64 + 2, l.trim().to_string())).collect();
        Patch::parse("test", &lines)
    }

    /// The strongest frequency between `low` and `high` Hz, by a plain DFT.
    fn peak(samples: &[f32], sr: f64, low: f64, high: f64) -> f64 {
        let mut best = (0.0, 0.0);
        let mut f = low;
        while f <= high {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, s) in samples.iter().enumerate() {
                let a = 2.0 * PI * f * i as f64 / sr;
                re += *s as f64 * a.cos();
                im += *s as f64 * a.sin();
            }
            let m = re * re + im * im;
            if m > best.0 {
                best = (m, f);
            }
            f += 0.5;
        }
        best.1
    }

    fn rms(samples: &[f32]) -> f64 {
        (samples.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / samples.len().max(1) as f64).sqrt()
    }

    #[test]
    fn test_a_patch_reads_and_refuses_mistakes() {
        let p = patch(
            "osc saw\nosc square octave -1 level 0.5\nunison 5 detune 20\nfilter lowpass 600 resonance 0.7 slope 24 keytrack 0.5\n\
             filter_envelope amount 3000 decay 0.25 sustain 0.1\nenvelope attack 0.005 decay 0.3 sustain 0.7 release 0.2\n\
             lfo cutoff rate 0.5 depth 400 shape triangle\npitch_envelope semitones 12 decay 0.03\ndrive 0.3",
        )
        .unwrap();
        assert_eq!(p.oscillators.len(), 2);
        assert_eq!(p.oscillators[1].octave, -1.0);
        assert_eq!((p.unison, p.detune), (5, 20.0));
        assert_eq!(p.filter.as_ref().unwrap().slope, 24);
        assert_eq!(p.lfos[0].shape, LfoShape::Triangle);

        for (text, wanted) in [
            ("osc wobble", "Unknown oscillator shape"),
            ("osc saw level", "needs a value"),
            ("osc saw octave 9", "goes from -4 to 4"),
            ("osc saw\nfilter notch 300", "Unknown filter"),
            ("osc saw\nlfo cutoff speed 3", "Unknown setting 'speed'"),
            ("osc saw\nunison 12", "goes from 1 to 9"),
            ("filter lowpass 300", "no oscillator"),
            ("osc saw\nwobble 3", "A patch line starts with"),
        ] {
            let errors = patch(text).unwrap_err();
            assert!(errors[0].1.contains(wanted), "{}: {:?}", text, errors);
        }
        // Errors carry their line.
        assert_eq!(patch("osc saw\n\nosc buzz").unwrap_err()[0].0, 4);
    }

    #[test]
    fn test_notes_are_in_tune_and_end_on_time() {
        let sr = 22_050.0;
        for shape in ["sine", "saw", "square", "triangle", "pulse"] {
            let p = patch(&format!("osc {}\nenvelope release 0.1", shape)).unwrap();
            let out = render(
                &p,
                &Note { frequency: 220.0, held: 1.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] },
                sr as u32,
            );
            // It ends with its release, a few samples early where the release is silent.
            let full = ((0.95 + 0.1) * sr) as usize + 1;
            assert!(out.len() <= full && out.len() > full - 100, "{}: {} of {}", shape, out.len(), full);
            let found = peak(&out[2000..10000], sr, 200.0, 240.0);
            assert!((found - 220.0).abs() <= 0.5, "{}: {} Hz", shape, found);
            assert!(out.iter().all(|s| s.is_finite() && s.abs() < 1.0), "{}", shape);
            assert!(out.last().unwrap().abs() < 1e-3, "{} ends silent", shape);
        }
        // An octave down sounds an octave down.
        let p = patch("osc sine octave -1").unwrap();
        let out = render(
            &p,
            &Note { frequency: 440.0, held: 1.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] },
            sr as u32,
        );
        assert!((peak(&out[2000..10000], sr, 200.0, 240.0) - 220.0).abs() <= 0.5);
    }

    #[test]
    fn test_the_filter_and_its_envelope_shape_the_tone() {
        let sr = 22_050u32;
        let bright = patch("osc saw").unwrap();
        let dark = patch("osc saw\nfilter lowpass 300 slope 24").unwrap();
        let swept = patch("osc saw\nfilter lowpass 300 slope 24\nfilter_envelope amount 6000 decay 0.2").unwrap();
        // How much of the sound is above 2 kHz: three one-pole highpasses, then its level.
        let highs = |s: &[f32]| {
            let a = (-2.0 * PI * 2000.0 / sr as f64).exp();
            let mut signal: Vec<f64> = s.iter().map(|x| *x as f64).collect();
            for _ in 0..3 {
                let mut lp = 0.0;
                for x in signal.iter_mut() {
                    lp = a * lp + (1.0 - a) * *x;
                    *x -= lp;
                }
            }
            rms(&signal.iter().map(|x| *x as f32).collect::<Vec<f32>>())
        };
        let render_of = |p: &Patch| {
            render(p, &Note { frequency: 110.0, held: 1.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] }, sr)
        };
        let (b, d, s) = (render_of(&bright), render_of(&dark), render_of(&swept));
        assert!(highs(&d[..]) < highs(&b[..]) * 0.1, "the filter takes the highs out: {} vs {}", highs(&d[..]), highs(&b[..]));
        // The envelope opens it at the start and closes it again.
        assert!(highs(&s[200..2000]) > highs(&s[15000..18000]) * 4.0);
        // Resonance lifts the cutoff: ringing at 1 kHz.
        let ringing = patch("osc noise\nfilter bandpass 1000 resonance 0.9").unwrap();
        let out = render(
            &ringing,
            &Note { frequency: 100.0, held: 1.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] },
            sr,
        );
        let found = peak(&out[2000..8000], sr as f64, 600.0, 1400.0);
        assert!((found - 1000.0).abs() < 60.0, "{}", found);
    }

    #[test]
    fn test_unison_lfo_and_envelopes() {
        let sr = 22_050u32;
        // Unison: about as loud as one voice, and the voices beat against each other.
        let one = render(
            &patch("osc saw").unwrap(),
            &Note { frequency: 220.0, held: 1.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] },
            sr,
        );
        let five = render(
            &patch("osc saw\nunison 5 detune 30").unwrap(),
            &Note { frequency: 220.0, held: 1.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] },
            sr,
        );
        let (a, b) = (rms(&one[2000..15000]), rms(&five[2000..15000]));
        assert!(b > a * 0.6 && b < a * 1.6, "{} vs {}", a, b);
        assert_ne!(one, five);
        // The same note renders the same each time.
        assert_eq!(
            five,
            render(
                &patch("osc saw\nunison 5 detune 30").unwrap(),
                &Note { frequency: 220.0, held: 1.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] },
                sr
            )
        );
        // A tremolo makes the level rise and fall 4 times a second.
        let trem = render(
            &patch("osc sine\nlfo volume rate 4 depth 0.8").unwrap(),
            &Note { frequency: 440.0, held: 2.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] },
            sr,
        );
        let windows: Vec<f64> = trem[..sr as usize].chunks(sr as usize / 40).map(rms).collect();
        let (low, high) = windows.iter().fold((f64::MAX, 0.0f64), |(l, h), w| (l.min(*w), h.max(*w)));
        assert!(low < high * 0.4, "{} {}", low, high);
        // A short decay and no sustain: a pluck, quiet long before the key is let go.
        let pluck = render(
            &patch("osc saw\nenvelope attack 0 decay 0.1 sustain 0").unwrap(),
            &Note { frequency: 220.0, held: 2.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] },
            sr,
        );
        // It stops rendering once it has died away, long before the key is let go.
        assert!(pluck.len() < sr as usize / 2, "{}", pluck.len());
        assert!(rms(&pluck[pluck.len() - 500..]) < rms(&pluck[100..2000]) * 0.01);
        // A line's release wins over the patch's.
        let short = render(
            &patch("osc saw\nenvelope release 2").unwrap(),
            &Note { frequency: 220.0, held: 1.0, volume: 1.0, velocity: 80.0, attack: None, release: Some(0.1), glide: &[] },
            sr,
        );
        assert!(short.len() <= ((0.95 + 0.1) * sr as f64) as usize + 1 && short.len() > sr as usize);
        // A pitch envelope starts high and falls into the note.
        let zap = render(
            &patch("osc sine\npitch_envelope semitones 12 decay 0.5").unwrap(),
            &Note { frequency: 220.0, held: 1.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] },
            sr,
        );
        assert!(peak(&zap[0..2000], sr as f64, 200.0, 480.0) > 300.0);
    }

    #[test]
    fn test_songs_play_patches_by_name() {
        let song = "bpm 120\npatch buzz\n  osc saw // the main tone\n\n  filter lowpass 900\nend_patch\n\
                    section a\n  buzz octave 3 q1 q2 h3 |\n  then w1 |\n  piano q1 q2 h3 |\nend_section\nplay a";
        let compiled = crate::driver::compile_with(song, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let lines = compiled.song.section_members("a");
        let buzz = lines.iter().find(|l| l.label.as_deref() == Some("buzz")).unwrap();
        assert_eq!(buzz.notes.len(), 4, "the then line plays the patch too");
        assert!(buzz.notes.iter().all(|n| n.synth.as_ref().is_some_and(|p| p.name == "buzz" && p.filter.is_some())));
        let piano = lines.iter().find(|l| l.label.as_deref() == Some("piano")).unwrap();
        assert!(piano.notes[0].synth.is_none());
        let rendered = compiled.song.render(22_050, false);
        assert!(rendered.mono().iter().any(|s| s.abs() > 0.01));

        for (source, wanted, line) in [
            ("patch p\n  osc saw\n  filter lowpass 90000\nend_patch", "cutoff goes from 20 to 20000", 3),
            ("patch p\n  osc saw\n  wobble 3\nend_patch", "A patch line starts with", 3),
            ("patch kick\n  osc saw\nend_patch", "already a drum", 1),
            ("patch saw\n  osc saw\nend_patch", "already a drum, built-in sound or keyword", 1),
            ("patch p\nend_patch", "has no oscillator", 1),
            ("patch p", "has no end_patch", 1),
            ("patch p\n  osc saw\nend_patch\npatch p\n  osc sine\nend_patch", "already a patch called 'p'", 4),
            ("patch p\n  osc saw\nend_patch\ninstrument p = \"x.wav\" or piano", "already a synth patch", 4),
            ("section a\n  p q1\nend_section\npatch p\n  osc saw\nend_patch", "declared further down", 2),
            ("patch p\n  osc saw\n", "has no end_patch", 1),
            ("patch p\n  osc saw\nsection a\n  p q1\nend_section\nplay a", "needs end_patch", 3),
            ("section a\npatch p\n  osc saw\nend_patch\nend_section", "outside a section", 2),
        ] {
            let compiled = crate::driver::compile_with(source, None, false, None, false);
            let all = compiled.errors.join("\n");
            if source.contains("section a\n  p q1\nend_section\nplay a") {
                // only the one error: the section after it is read as it is
                assert_eq!(compiled.errors.len(), 1, "{}", all);
            }
            assert!(all.contains(wanted), "{}: {}", source, all);
            assert!(all.contains(&format!("{} |", line)) || all.contains(&format!(":{}:", line)), "line {} in {}", line, all);
        }
    }

    #[test]
    fn test_a_plain_patch_is_as_loud_as_the_built_in_wave() {
        use crate::music::{render_note, NoteEvent, Wave};
        let note = NoteEvent {
            start: 0.0,
            duration: 1.0,
            frequency: 220.0,
            wave: Wave::Saw,
            volume: 1.0,
            sampler: None,
            synth: None,
            glide: Vec::new(),
            velocity: 80.0,
            velocity_end: 80.0,
            attack: None,
            release: None,
            layer: 0,
            effects: Default::default(),
            snes: 0.0,
            pan: None,
        };
        let built_in = render_note(&note, 1.0, 22_050);
        let own = render(
            &patch("osc saw").unwrap(),
            &Note { frequency: 220.0, held: 1.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] },
            22_050,
        );
        let (a, b) = (rms(&built_in[2000..15000]), rms(&own[2000..15000]));
        assert!(b > a * 0.7 && b < a * 1.6, "built-in {} patch {}", a, b);
    }

    #[test]
    fn test_resonance_stays_near_the_open_level() {
        let sr = 22_050u32;
        let note = Note { frequency: 110.0, held: 1.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] };
        let peak_of = |text: &str| render(&patch(text).unwrap(), &note, sr).iter().fold(0f32, |m, s| m.max(s.abs()));
        let open = peak_of("osc saw");
        for text in [
            "osc saw\nfilter lowpass 300 resonance 1 slope 24\nfilter_envelope amount 20000 decay 0.5",
            "osc saw\nfilter lowpass 300 resonance 1\nfilter_envelope amount 20000 decay 0.5",
            "osc saw\nfilter bandpass 800 resonance 1 slope 24",
            "osc noise\nfilter bandpass 800 resonance 1 slope 24",
        ] {
            let loudest = peak_of(text);
            assert!(loudest < open * 4.0, "{}: {} against {}", text, loudest, open);
        }
    }

    #[test]
    fn test_a_slide_keeps_the_lfo_in_time_and_rings_no_longer_than_ten_seconds() {
        let sr = 22_050u32;
        let p = patch("osc sine\nlfo volume rate 4 depth 0.9").unwrap();
        // An octave up halfway through: the tremolo still dips 4 times a second after it.
        let glide = [(1.0, 440.0)];
        let out =
            render(&p, &Note { frequency: 220.0, held: 2.0, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &glide }, sr);
        let windows: Vec<f64> = out[sr as usize + 2205..2 * sr as usize - 1000].chunks(sr as usize / 100).map(rms).collect();
        let dips =
            windows.windows(3).filter(|w| w[1] < w[0] && w[1] <= w[2] && w[1] < 0.5 * windows.iter().cloned().fold(0.0, f64::max)).count();
        assert!((3..=5).contains(&dips), "{} dips in 0.85 s", dips);
        // And it plays an octave up there.
        assert!((peak(&out[(1.5 * sr as f64) as usize..(1.5 * sr as f64) as usize + 4000], sr as f64, 400.0, 480.0) - 440.0).abs() < 2.0);
        // A 30-second release rings for at most 10.
        let long = render(
            &patch("osc sine\nenvelope release 30").unwrap(),
            &Note { frequency: 220.0, held: 0.5, volume: 1.0, velocity: 80.0, attack: None, release: None, glide: &[] },
            sr,
        );
        assert!(long.len() <= ((0.475 + 10.0) * sr as f64) as usize + 1);
    }

    #[test]
    fn test_a_song_cannot_ask_for_hours_of_synth_work() {
        // 512 notes of a 36-voice patch with a long release: refused before any is rendered.
        let mut song = String::from("bpm 240\npatch big\n  osc saw\n  osc saw octave 1\n  osc square\n  osc triangle\n  unison 9 detune 30\n  envelope release 30\nend_patch\nsection a\n");
        for _ in 0..4 {
            song.push_str("  big ");
            song.push_str(&"s1 ".repeat(128));
            song.push('\n');
        }
        song.push_str("end_section\nplay a");
        let compiled = crate::driver::compile_with(&song, None, false, None, false);
        assert!(compiled.errors.join("\n").contains("voice-seconds"), "{:?}", compiled.errors);
        // An ordinary synth song is far under the limit.
        let fine = "patch wash\n  osc saw\n  unison 7 detune 30\n  envelope attack 0.3 release 1\nend_patch\nsection a\n  wash w1 & 3 & 5 | w1 & 3 & 5 |\nend_section\nplay a*20";
        assert!(crate::driver::compile_with(fine, None, false, None, false).ok());
    }
}
