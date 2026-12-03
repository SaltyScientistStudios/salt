//! A line's effects: inserts that run on the line in the order they are written
//! (`drive`, `crush`, `snes`, `lowpass`, `highpass`), then sends to the song's
//! reverb and echo (`reverb N`, `delay N`).
//!
//! `guitar crush 0.3 drive 0.6 lowpass 3000 reverb 0.2` mixes the guitar's notes,
//! bit-crushes them, puts them through the amp, darkens them, and sends a fifth of
//! the result to the hall. The written order is the signal path: `drive 0.6 crush 0.3`
//! crushes the distorted sound instead.
//!
//! Sends are post-fader: a line's `volume` and `pan` apply to what it sends too. The
//! hall and the echo each run once, over everything sent to them.

use std::f64::consts::PI;

/// One insert effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Effect {
    /// `drive N`: the amp (distortion and speaker cabinet), 0-1.
    Drive(f32),
    /// `crush N`: fewer bits and a lower sample rate, 0-1.
    Crush(f32),
    /// `snes N`: the SNES sound chip, 0-1 (written after another effect; first on a
    /// line it plays on each note, as the chip does).
    Snes(f32),
    /// `lowpass N`: a low-pass filter at N Hz (12 dB per octave).
    LowPass(f32),
    /// `highpass N`: a high-pass filter at N Hz.
    HighPass(f32),
}

impl Effect {
    fn same_kind(&self, other: &Effect) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    /// Whether it changes the sound (`drive 0` is no amp at all).
    fn active(&self) -> bool {
        match *self {
            Effect::Drive(a) | Effect::Crush(a) | Effect::Snes(a) => a > 0.0,
            Effect::LowPass(_) | Effect::HighPass(_) => true,
        }
    }
}

/// How much of a line goes to the song's reverb and echo.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sends {
    /// To the reverb (None: the song's `reverb`).
    pub reverb: Option<f32>,
    /// To the echo (0: none).
    pub delay: f32,
}

/// What a line runs through after its notes or hits are played.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Effects {
    /// Inserts, in the order written.
    pub chain: Vec<Effect>,
    /// How much of the line goes to the reverb (None: the song's `reverb`).
    pub reverb: Option<f32>,
    /// How much of the line goes to the echo (0: none).
    pub delay: f32,
}

impl Effects {
    /// Add an insert at the end of the chain. One of each kind: written again, it
    /// moves to the end with its new amount (and `drive 0`, `crush 0`, `snes 0` take
    /// it out).
    pub fn add(&mut self, effect: Effect) {
        self.chain.retain(|e| !e.same_kind(&effect));
        if effect.active() {
            self.chain.push(effect);
        }
    }

    pub fn sends(&self) -> Sends {
        Sends { reverb: self.reverb, delay: self.delay }
    }

    /// The amp's amount, 0 for none.
    pub fn drive(&self) -> f32 {
        self.chain.iter().find_map(|e| if let Effect::Drive(a) = e { Some(*a) } else { None }).unwrap_or(0.0)
    }
}

/// Run a mono buffer through `chain`, in order.
pub fn apply_chain(buffer: &mut Vec<f32>, chain: &[Effect], sample_rate: u32) {
    for effect in chain {
        match *effect {
            Effect::Drive(amount) => crate::music::amp(buffer, amount, sample_rate),
            Effect::Crush(amount) => crush(buffer, amount, sample_rate),
            Effect::Snes(amount) => *buffer = crate::snes::process(buffer, sample_rate, amount),
            Effect::LowPass(hz) => biquad(buffer, hz, sample_rate, false),
            Effect::HighPass(hz) => biquad(buffer, hz, sample_rate, true),
        }
    }
}

/// A bit crusher: `amount` 0 is clean; 1 is 4 bits at about 2.8 kHz. Steps are measured
/// against the buffer's peak, so a quiet line crushes as much as a loud one.
pub fn crush(buffer: &mut [f32], amount: f32, sample_rate: u32) {
    let a = amount.clamp(0.0, 1.0);
    if a <= 0.0 || buffer.is_empty() {
        return;
    }
    let peak = buffer.iter().fold(0.0f32, |m, s| m.max(s.abs())).max(1e-6);
    let bits = 16.0 - 12.0 * a;
    let step = peak / 2f32.powf(bits - 1.0);
    // The rate it holds samples at (the same whatever the output rate).
    let rate = 44_100.0 / (1.0 + 15.0 * a * a);
    let advance = (rate / sample_rate as f32).min(1.0);
    let mut phase = 1.0f32;
    let mut held = 0.0f32;
    for s in buffer.iter_mut() {
        if phase >= 1.0 {
            phase -= 1.0;
            held = (*s / step).round() * step;
        }
        phase += advance;
        *s = held;
    }
}

/// A 2-pole Butterworth low- or high-pass filter (the RBJ cookbook biquad).
pub fn biquad(buffer: &mut [f32], hz: f32, sample_rate: u32, high: bool) {
    let sr = sample_rate as f64;
    let f = (hz as f64).clamp(10.0, 0.45 * sr);
    let w = 2.0 * PI * f / sr;
    let (sin, cos) = w.sin_cos();
    let alpha = sin / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
    let (b0, b1) = if high { ((1.0 + cos) / 2.0, -(1.0 + cos)) } else { ((1.0 - cos) / 2.0, 1.0 - cos) };
    let a0 = 1.0 + alpha;
    let (b0, b1, b2, a1, a2) = (b0 / a0, b1 / a0, b0 / a0, -2.0 * cos / a0, (1.0 - alpha) / a0);
    let (mut x1, mut x2, mut y1, mut y2) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for s in buffer.iter_mut() {
        let x = *s as f64;
        let y = b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        x2 = x1;
        x1 = x;
        y2 = y1;
        y1 = y;
        *s = y as f32;
    }
}

/// How much of each echo feeds the next.
const ECHO_FEEDBACK: f32 = 0.45;
/// Echoes until they are 60 dB down.
const ECHO_REPEATS: f64 = 9.0;

/// The echo: a ping-pong delay one beat long. What a line sends comes back a beat
/// later on the left, then on the right, then the left again, each repeat softer
/// and darker. Run over a whole song or a block at a time: the result is the same.
pub struct Echo {
    left: Vec<f32>,
    right: Vec<f32>,
    position: usize,
    damp_left: f32,
    damp_right: f32,
    damping: f32,
}

impl Echo {
    pub fn new(beat_seconds: f64, sample_rate: u32) -> Echo {
        let length = ((beat_seconds * sample_rate as f64).round() as usize).max(1);
        let damping = 1.0 - (-2.0 * std::f32::consts::PI * 3500.0 / sample_rate as f32).exp();
        Echo { left: vec![0.0; length], right: vec![0.0; length], position: 0, damp_left: 0.0, damp_right: 0.0, damping }
    }

    /// Seconds the echoes ring past the last sound sent.
    pub fn tail_seconds(beat_seconds: f64) -> f64 {
        beat_seconds * (ECHO_REPEATS + 1.0)
    }

    /// Add the echoes of `send` (mono; as long as `left` and `right`, or shorter) to the mix.
    pub fn process(&mut self, send: &[f32], left: &mut [f32], right: &mut [f32]) {
        for i in 0..left.len().min(right.len()) {
            let x = send.get(i).copied().unwrap_or(0.0);
            let (out_l, out_r) = (self.left[self.position], self.right[self.position]);
            left[i] += out_l;
            right[i] += out_r;
            self.damp_left += self.damping * (out_l - self.damp_left);
            self.damp_right += self.damping * (out_r - self.damp_right);
            self.left[self.position] = x + ECHO_FEEDBACK * self.damp_right;
            self.right[self.position] = ECHO_FEEDBACK * self.damp_left;
            self.position = (self.position + 1) % self.left.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_chain_keeps_one_of_each_in_written_order() {
        let mut fx = Effects::default();
        fx.add(Effect::Drive(0.5));
        fx.add(Effect::Crush(0.3));
        assert_eq!(fx.chain, vec![Effect::Drive(0.5), Effect::Crush(0.3)]);
        fx.add(Effect::Drive(0.8));
        assert_eq!(fx.chain, vec![Effect::Crush(0.3), Effect::Drive(0.8)], "written again, it moves to the end");
        fx.add(Effect::Crush(0.0));
        assert_eq!(fx.chain, vec![Effect::Drive(0.8)], "crush 0 takes it out");
        assert_eq!(fx.drive(), 0.8);
    }

    #[test]
    fn test_crush_steps_and_holds() {
        let sr = 44_100;
        let mut wave: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.01).sin()).collect();
        let clean = wave.clone();
        crush(&mut wave, 1.0, sr);
        let mut levels: Vec<i32> = wave.iter().map(|s| (s * 1000.0).round() as i32).collect();
        levels.dedup();
        assert!(levels.len() < 300, "few distinct steps: {}", levels.len());
        assert!(wave.iter().zip(&clean).map(|(a, b)| (a - b).abs()).sum::<f32>() > 1.0);
        let mut untouched = clean.clone();
        crush(&mut untouched, 0.0, sr);
        assert_eq!(untouched, clean);
    }

    #[test]
    fn test_filters_cut_their_side() {
        let sr = 44_100;
        let tone = |hz: f32| -> Vec<f32> { (0..sr).map(|i| (2.0 * std::f32::consts::PI * hz * i as f32 / sr as f32).sin()).collect() };
        let energy = |b: &[f32]| b[2000..].iter().map(|s| s * s).sum::<f32>();
        let mut high = tone(8000.0);
        biquad(&mut high, 500.0, sr, false);
        assert!(energy(&high) < 0.01 * energy(&tone(8000.0)), "low-pass at 500 Hz removes 8 kHz");
        let mut low = tone(60.0);
        biquad(&mut low, 2000.0, sr, true);
        assert!(energy(&low) < 0.01 * energy(&tone(60.0)), "high-pass at 2 kHz removes 60 Hz");
        let mut kept = tone(200.0);
        biquad(&mut kept, 5000.0, sr, false);
        assert!(energy(&kept) > 0.9 * energy(&tone(200.0)));
    }

    #[test]
    fn test_echo_repeats_left_then_right_and_blocks_match() {
        let sr = 1000;
        let mut send = vec![0.0f32; 3000];
        send[0] = 1.0;
        let (mut left, mut right) = (vec![0.0f32; 3000], vec![0.0f32; 3000]);
        Echo::new(0.5, sr).process(&send, &mut left, &mut right);
        assert!((left[500] - 1.0).abs() < 1e-6 && right[500] == 0.0, "first echo a beat later, on the left");
        let right_peak = right[900..1100].iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(right_peak > 0.3 && right_peak < 0.46, "then softer on the right");
        // A block at a time gives the same.
        let mut echo = Echo::new(0.5, sr);
        let (mut bl, mut br) = (vec![0.0f32; 3000], vec![0.0f32; 3000]);
        for start in (0..3000).step_by(256) {
            let end = (start + 256).min(3000);
            echo.process(&send[start..end], &mut bl[start..end], &mut br[start..end]);
        }
        assert_eq!(bl, left);
        assert_eq!(br, right);
    }
}
