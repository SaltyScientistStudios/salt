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
    ChainRun::default().step(buffer, chain, sample_rate, usize::MAX);
}

/// A chain run over a buffer a slice at a time, so a long line can be prepared over many
/// audio blocks. The result is the same, sample for sample, as running it all at once:
/// the amp and the crusher first find the buffer's peak (a scan, in slices), and every
/// pass carries its filters' state from one slice to the next. The SNES chip runs in one go.
#[derive(Debug, Default)]
pub struct ChainRun {
    /// Which effect of the chain, and which of its passes over the buffer.
    effect: usize,
    pass: u8,
    /// How far the pass has come.
    at: usize,
    state: Pass,
}

/// What a pass carries from one slice to the next.
#[derive(Debug, Default)]
enum Pass {
    #[default]
    Start,
    /// Finding the buffer's peak.
    Peak(f32),
    Amp(AmpState),
    Crush(CrushState),
    Biquad(BiquadState),
    /// Scaling by a gain.
    Scale(f32),
}

impl ChainRun {
    /// Work through at most `budget` frames of the chain. Returns whether all of it has run,
    /// and the frames of budget used.
    pub fn step(&mut self, buffer: &mut Vec<f32>, chain: &[Effect], sample_rate: u32, budget: usize) -> (bool, usize) {
        let mut left = budget;
        while let Some(effect) = chain.get(self.effect) {
            if left == 0 {
                return (false, budget);
            }
            let n = buffer.len();
            let take = left.min(n - self.at);
            let slice = &mut buffer[self.at..self.at + take];
            let pass_done = self.at + take >= n;
            left -= take.max(1);
            self.at += take;
            let next = match *effect {
                Effect::Drive(drive) => amp_pass(&mut self.state, self.pass, slice, drive, sample_rate, pass_done),
                Effect::Crush(amount) => crush_pass(&mut self.state, self.pass, slice, amount, sample_rate, pass_done),
                Effect::LowPass(hz) | Effect::HighPass(hz) => {
                    if !matches!(self.state, Pass::Biquad(_)) {
                        self.state = Pass::Biquad(BiquadState::new(hz, sample_rate, matches!(effect, Effect::HighPass(_))));
                    }
                    let Pass::Biquad(state) = &mut self.state else { unreachable!() };
                    state.run(slice);
                    false
                }
                Effect::Snes(amount) => {
                    // The chip resamples the whole buffer: one step, counted as all of it.
                    *buffer = crate::snes::process(buffer, sample_rate, amount);
                    self.at = n;
                    left = left.saturating_sub(n);
                    false
                }
            };
            // `next` says whether the effect has another pass to make.
            if self.at >= n {
                self.at = 0;
                if next {
                    self.pass += 1;
                } else {
                    self.effect += 1;
                    self.pass = 0;
                    self.state = Pass::Start;
                }
            }
        }
        (true, budget - left)
    }
}

/// The peak so far, carried across slices (the first slice starts it).
fn peak_pass(state: &mut Pass, slice: &[f32]) -> f32 {
    let before = if let Pass::Peak(p) = state { *p } else { 0.0 };
    let peak = slice.iter().fold(before, |m, s| m.max(s.abs()));
    *state = Pass::Peak(peak);
    peak
}

/// The amp's three passes: its input peak, the amp itself (and its output peak), then the
/// level that keeps the output as loud as the input. Returns whether another pass follows.
fn amp_pass(state: &mut Pass, pass: u8, slice: &mut [f32], drive: f32, sample_rate: u32, pass_done: bool) -> bool {
    match pass {
        0 => {
            let peak = peak_pass(state, slice);
            if pass_done {
                *state = Pass::Amp(AmpState::new(peak.max(1e-6), drive, sample_rate));
            }
            true
        }
        1 => {
            let Pass::Amp(amp) = state else { unreachable!("the amp's peak comes first") };
            amp.run(slice);
            if pass_done {
                let level = amp.peak_in / amp.peak_out.max(1e-6) * 0.7;
                *state = Pass::Scale(level);
            }
            true
        }
        _ => {
            let Pass::Scale(level) = state else { unreachable!("the amp's level comes last") };
            let level = *level;
            slice.iter_mut().for_each(|s| *s *= level);
            false
        }
    }
}

/// A guitar amp: tighten the lows, clip softly (more `drive`, more gain), then a
/// speaker cabinet's band (no fizz above ~5 kHz, no boom below ~90 Hz). The output
/// level stays close to the input's, so `drive` changes tone, not loudness.
#[derive(Debug)]
struct AmpState {
    peak_in: f32,
    gain: f32,
    pre_hp: f32,
    cab_hp: f32,
    cab_lp: f32,
    low1: f32,
    low2: f32,
    lp1: f32,
    lp2: f32,
    peak_out: f32,
}

impl AmpState {
    fn new(peak_in: f32, drive: f32, sample_rate: u32) -> AmpState {
        let sr = sample_rate as f32;
        let coefficient = |hz: f32| 1.0 - (-2.0 * std::f32::consts::PI * hz / sr).exp();
        AmpState {
            peak_in,
            gain: (1.0 + drive * 24.0) / peak_in,
            pre_hp: coefficient(140.0),
            cab_hp: coefficient(90.0),
            cab_lp: coefficient(4800.0),
            low1: 0.0,
            low2: 0.0,
            lp1: 0.0,
            lp2: 0.0,
            peak_out: 0.0,
        }
    }

    fn run(&mut self, slice: &mut [f32]) {
        for s in slice.iter_mut() {
            // Pre-emphasis: less low end into the clipper keeps chords from going muddy.
            self.low1 += self.pre_hp * (*s - self.low1);
            let x = (*s - 0.7 * self.low1) * self.gain;
            // Asymmetric soft clip (a little even harmonic warmth).
            let y = (x + 0.15 * x * x / (1.0 + x.abs())).tanh();
            // Cabinet: high-pass then two low-pass poles.
            self.low2 += self.cab_hp * (y - self.low2);
            let band = y - self.low2;
            self.lp1 += self.cab_lp * (band - self.lp1);
            self.lp2 += self.cab_lp * (self.lp1 - self.lp2);
            *s = self.lp2;
            self.peak_out = self.peak_out.max(self.lp2.abs());
        }
    }
}

/// The crusher's two passes: the buffer's peak, then the crushing.
fn crush_pass(state: &mut Pass, pass: u8, slice: &mut [f32], amount: f32, sample_rate: u32, pass_done: bool) -> bool {
    let a = amount.clamp(0.0, 1.0);
    if a <= 0.0 {
        return false;
    }
    match pass {
        0 => {
            let peak = peak_pass(state, slice);
            if pass_done {
                *state = Pass::Crush(CrushState::new(peak.max(1e-6), a, sample_rate));
            }
            true
        }
        _ => {
            let Pass::Crush(crush) = state else { unreachable!("the crusher's peak comes first") };
            crush.run(slice);
            false
        }
    }
}

#[derive(Debug)]
struct CrushState {
    step: f32,
    advance: f32,
    phase: f32,
    held: f32,
}

impl CrushState {
    fn new(peak: f32, a: f32, sample_rate: u32) -> CrushState {
        let bits = 16.0 - 12.0 * a;
        let step = peak / 2f32.powf(bits - 1.0);
        // The rate it holds samples at (the same whatever the output rate).
        let rate = 44_100.0 / (1.0 + 15.0 * a * a);
        CrushState { step, advance: (rate / sample_rate as f32).min(1.0), phase: 1.0, held: 0.0 }
    }

    fn run(&mut self, slice: &mut [f32]) {
        for s in slice.iter_mut() {
            if self.phase >= 1.0 {
                self.phase -= 1.0;
                self.held = (*s / self.step).round() * self.step;
            }
            self.phase += self.advance;
            *s = self.held;
        }
    }
}

/// A bit crusher: `amount` 0 is clean; 1 is 4 bits at about 2.8 kHz. Steps are measured
/// against the buffer's peak, so a quiet line crushes as much as a loud one.
pub fn crush(buffer: &mut [f32], amount: f32, sample_rate: u32) {
    if buffer.is_empty() {
        return;
    }
    let mut state = Pass::Start;
    if crush_pass(&mut state, 0, buffer, amount, sample_rate, true) {
        crush_pass(&mut state, 1, buffer, amount, sample_rate, true);
    }
}

/// A 2-pole Butterworth low- or high-pass filter (the RBJ cookbook biquad).
pub fn biquad(buffer: &mut [f32], hz: f32, sample_rate: u32, high: bool) {
    BiquadState::new(hz, sample_rate, high).run(buffer);
}

#[derive(Debug)]
struct BiquadState {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl BiquadState {
    fn new(hz: f32, sample_rate: u32, high: bool) -> BiquadState {
        let sr = sample_rate as f64;
        // (At a rate too low for 10 Hz to sit under the top, the top wins: a filter above
        // half the rate would be unstable.)
        let f = (hz as f64).max(10.0).min(0.45 * sr);
        let w = 2.0 * PI * f / sr;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let (b0, b1) = if high { ((1.0 + cos) / 2.0, -(1.0 + cos)) } else { ((1.0 - cos) / 2.0, 1.0 - cos) };
        let a0 = 1.0 + alpha;
        BiquadState {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b0 / a0,
            a1: -2.0 * cos / a0,
            a2: (1.0 - alpha) / a0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
        }
    }

    fn run(&mut self, slice: &mut [f32]) {
        for s in slice.iter_mut() {
            let x = *s as f64;
            let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
            self.x2 = self.x1;
            self.x1 = x;
            self.y2 = self.y1;
            self.y1 = y;
            *s = y as f32;
        }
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
    fn test_filters_at_very_low_rates_do_not_panic() {
        // 13 Hz puts 500 Hz between the old 0.49 cap and Nyquist, where the filter rang
        // and grew: it must stay bounded, not just finite.
        for sr in [1, 8, 13, 22] {
            for high in [false, true] {
                let mut buffer: Vec<f32> = (0..100).map(|i| (i as f32 * 0.3).sin()).collect();
                biquad(&mut buffer, 500.0, sr, high);
                assert!(buffer.iter().all(|s| s.is_finite() && s.abs() < 10.0), "{} Hz", sr);
            }
        }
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
