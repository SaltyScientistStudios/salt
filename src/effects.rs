//! A line's effects: inserts that run on the line in the order they are written
//! (`drive`, `crush`, `snes`, `lowpass`, `highpass`, `eq`, `compress`), then sends to
//! the song's reverb and echo (`reverb N`, `delay N`).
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
    /// `eq 300 -4` (a bell), `eq low 120 3` or `eq high 8000 -2` (shelves): `db`
    /// louder or softer around `hz`, -24 to 24.
    Equalizer { shape: EqShape, hz: f32, db: f32 },
    /// `compress N`: evens the line out, 0-1 (more, lower threshold and higher ratio),
    /// at the same overall loudness: the loud parts go down and the quiet ones come up.
    Compress(f32),
}

/// Where an `eq` band acts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqShape {
    /// Around its frequency (`eq 300 -4`), about an octave and a half wide.
    Bell,
    /// Everything below it (`eq low 120 3`).
    Low,
    /// Everything above it (`eq high 8000 -2`).
    High,
}

impl EqShape {
    /// The number the bytecode carries.
    pub fn code(self) -> f64 {
        match self {
            EqShape::Bell => 0.0,
            EqShape::Low => 1.0,
            EqShape::High => 2.0,
        }
    }

    pub fn from_code(code: f64) -> EqShape {
        match code.round() as i64 {
            1 => EqShape::Low,
            2 => EqShape::High,
            _ => EqShape::Bell,
        }
    }
}

impl Effect {
    /// Two of a kind replace each other. EQ bands are of a kind when they have the
    /// same shape and frequency, so a line can carry several.
    fn same_kind(&self, other: &Effect) -> bool {
        match (self, other) {
            (Effect::Equalizer { shape: a, hz: x, .. }, Effect::Equalizer { shape: b, hz: y, .. }) => a == b && x == y,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }

    /// Whether it changes the sound (`drive 0` is no amp at all).
    fn active(&self) -> bool {
        match *self {
            Effect::Drive(a) | Effect::Crush(a) | Effect::Snes(a) | Effect::Compress(a) => a > 0.0,
            Effect::LowPass(_) | Effect::HighPass(_) => true,
            Effect::Equalizer { db, .. } => db != 0.0,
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
    /// moves to the end with its new amount (and `drive 0`, `crush 0`, `snes 0`,
    /// `compress 0` and `eq 300 0` take it out).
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

/// A line's ramps as its chain reads them: frame `k` of the buffer is
/// `k * seconds_per_frame` seconds into the line.
#[derive(Debug, Clone, Copy)]
pub struct Moving<'a> {
    pub automation: &'a crate::automation::Automation,
    pub seconds_per_frame: f64,
}

impl<'a> Moving<'a> {
    /// The ramp an effect of the chain follows, if any.
    fn course(&self, effect: &Effect) -> Option<&'a crate::automation::Course> {
        use crate::automation::Setting;
        let setting = match effect {
            Effect::LowPass(_) => Setting::LowPass,
            Effect::HighPass(_) => Setting::HighPass,
            Effect::Drive(_) => Setting::Drive,
            Effect::Crush(_) => Setting::Crush,
            _ => return None,
        };
        self.automation.get(setting)
    }

    /// Seconds into the line at the middle of block `block` (of [`MOVING_BLOCK`] frames).
    fn block_seconds(&self, block: usize) -> f64 {
        (block * MOVING_BLOCK + MOVING_BLOCK / 2) as f64 * self.seconds_per_frame
    }
}

/// Frames a ramped filter or crusher keeps one setting for.
const MOVING_BLOCK: usize = 32;

/// A line's chain with its ramps in it: a ramped effect the line has takes the ramp's value
/// at `seconds` where it stands in the chain; one it does not have goes at the end (filters
/// first, then the amp, then the crusher). With `keep_off`, a drive or crush ramped to 0 stays
/// in the chain (it moves through 0); otherwise it is left out, as `drive 0` is.
pub fn chain_at(chain: &[Effect], automation: &crate::automation::Automation, seconds: f64, keep_off: bool) -> Vec<Effect> {
    use crate::automation::Setting;
    let mut out: Vec<Effect> = chain.to_vec();
    for setting in [Setting::LowPass, Setting::HighPass, Setting::Drive, Setting::Crush] {
        let Some(value) = automation.at(setting, seconds) else { continue };
        let effect = match setting {
            Setting::LowPass => Effect::LowPass(value),
            Setting::HighPass => Effect::HighPass(value),
            Setting::Drive => Effect::Drive(value),
            _ => Effect::Crush(value),
        };
        match out.iter_mut().find(|e| e.same_kind(&effect)) {
            Some(e) => *e = effect,
            None => out.push(effect),
        }
    }
    if !keep_off {
        out.retain(|e| e.active());
    }
    out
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
    /// Finding the buffer's peak and its energy.
    PeakEnergy(f32, f64),
    Amp(AmpState),
    Crush(CrushState),
    Compress(CompressState),
    Biquad(BiquadState),
    /// Scaling by a gain.
    Scale(f32),
    /// A ramped filter, and the block its setting is for.
    MovingBiquad(BiquadState, usize),
    /// A ramped amp's last pass: the amp again, at the level the pass before found, mixed
    /// with the dry line as the drive nears 0.
    AmpMix(AmpState, f32),
    /// A ramped crusher, the line's peak and the block its setting is for.
    MovingCrush(CrushState, f32, usize),
}

impl ChainRun {
    /// Work through at most `budget` frames of the chain. Returns whether all of it has run,
    /// and the frames of budget used.
    pub fn step(&mut self, buffer: &mut Vec<f32>, chain: &[Effect], sample_rate: u32, budget: usize) -> (bool, usize) {
        self.step_moving(buffer, chain, sample_rate, budget, None)
    }

    /// As [`ChainRun::step`], with the line's ramps (`moving`): ramped filters, amps and
    /// crushers follow them, and a ramped volume is applied after the chain.
    pub fn step_moving(
        &mut self,
        buffer: &mut Vec<f32>,
        chain: &[Effect],
        sample_rate: u32,
        budget: usize,
        moving: Option<Moving>,
    ) -> (bool, usize) {
        let mut left = budget;
        let volume = moving.and_then(|m| m.automation.get(crate::automation::Setting::Volume).map(|c| (c, m.seconds_per_frame)));
        loop {
            let effect = match chain.get(self.effect) {
                Some(effect) => effect,
                // After the chain, the volume ramp.
                None if self.effect == chain.len() && volume.is_some() && !buffer.is_empty() => {
                    let Some((course, spf)) = volume else { unreachable!() };
                    if left == 0 {
                        return (false, budget);
                    }
                    let take = left.min(buffer.len() - self.at);
                    for (k, s) in buffer[self.at..self.at + take].iter_mut().enumerate() {
                        *s *= course.at((self.at + k) as f64 * spf);
                    }
                    left -= take.max(1);
                    self.at += take;
                    if self.at >= buffer.len() {
                        self.at = 0;
                        self.effect += 1;
                    }
                    continue;
                }
                None => break,
            };
            if left == 0 {
                return (false, budget);
            }
            let n = buffer.len();
            let take = left.min(n - self.at);
            let from = self.at;
            let course = moving.and_then(|m| m.course(effect).map(|c| (m, c)));
            let pass_done = self.at + take >= n;
            left -= take.max(1);
            self.at += take;
            if let Some((m, course)) = course {
                let slice = &mut buffer[from..from + take];
                let next = moving_pass(&mut self.state, self.pass, slice, from, effect, course, m, sample_rate, pass_done);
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
                continue;
            }
            let slice = &mut buffer[from..from + take];
            let next = match *effect {
                Effect::Drive(drive) => amp_pass(&mut self.state, self.pass, slice, drive, sample_rate, pass_done),
                Effect::Crush(amount) => crush_pass(&mut self.state, self.pass, slice, amount, sample_rate, pass_done),
                // The compressor looks ahead in the buffer, past the slice.
                Effect::Compress(amount) => {
                    compress_pass(&mut self.state, self.pass, buffer, from..from + take, amount, sample_rate, pass_done)
                }
                Effect::LowPass(_) | Effect::HighPass(_) | Effect::Equalizer { .. } => {
                    if !matches!(self.state, Pass::Biquad(_)) {
                        self.state = Pass::Biquad(match *effect {
                            Effect::LowPass(hz) => BiquadState::new(hz, sample_rate, false),
                            Effect::HighPass(hz) => BiquadState::new(hz, sample_rate, true),
                            Effect::Equalizer { shape, hz, db } => BiquadState::band(shape, hz, db, sample_rate),
                            _ => unreachable!(),
                        });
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

/// A pass of a ramped effect over `slice`, which starts `from` frames into the buffer.
/// Returns whether another pass follows.
#[allow(clippy::too_many_arguments)]
fn moving_pass(
    state: &mut Pass,
    pass: u8,
    slice: &mut [f32],
    from: usize,
    effect: &Effect,
    course: &crate::automation::Course,
    moving: Moving,
    sample_rate: u32,
    pass_done: bool,
) -> bool {
    let spf = moving.seconds_per_frame;
    match *effect {
        Effect::LowPass(_) | Effect::HighPass(_) => {
            let high = matches!(effect, Effect::HighPass(_));
            if !matches!(state, Pass::MovingBiquad(..)) {
                let hz = course.at(moving.block_seconds(from / MOVING_BLOCK));
                *state = Pass::MovingBiquad(BiquadState::new(hz, sample_rate, high), from / MOVING_BLOCK);
            }
            let Pass::MovingBiquad(filter, block) = state else { unreachable!() };
            for (k, s) in slice.iter_mut().enumerate() {
                let b = (from + k) / MOVING_BLOCK;
                if b != *block {
                    *block = b;
                    filter.retune(course.at(moving.block_seconds(b)), sample_rate, high);
                }
                filter.run(std::slice::from_mut(s));
            }
            false
        }
        Effect::Drive(_) => match pass {
            0 => {
                let peak = peak_pass(state, slice);
                if pass_done {
                    *state = Pass::Amp(AmpState::new(peak.max(1e-6), 0.0, sample_rate));
                }
                true
            }
            1 => {
                // The amp's output peak, heard but not written (the dry line is mixed in later).
                let Pass::Amp(amp) = state else { unreachable!("the amp's peak comes first") };
                for (k, s) in slice.iter().enumerate() {
                    let drive = course.at((from + k) as f64 * spf);
                    amp.step(*s, (1.0 + drive * 24.0) / amp.peak_in);
                }
                if pass_done {
                    let level = amp.peak_in / amp.peak_out.max(1e-6) * 0.7;
                    *state = Pass::AmpMix(AmpState::new(amp.peak_in, 0.0, sample_rate), level);
                }
                true
            }
            _ => {
                let Pass::AmpMix(amp, level) = state else { unreachable!("the amp's level comes before its mix") };
                for (k, s) in slice.iter_mut().enumerate() {
                    let drive = course.at((from + k) as f64 * spf);
                    let wet = amp.step(*s, (1.0 + drive * 24.0) / amp.peak_in) * *level;
                    // The amp fades out over the last tenth of the way to 0.
                    let mix = (drive / 0.1).clamp(0.0, 1.0);
                    *s = mix * wet + (1.0 - mix) * *s;
                }
                false
            }
        },
        Effect::Crush(_) => match pass {
            0 => {
                let peak = peak_pass(state, slice);
                if pass_done {
                    let peak = peak.max(1e-6);
                    *state = Pass::MovingCrush(CrushState::new(peak, 0.0, sample_rate), peak, usize::MAX);
                }
                true
            }
            _ => {
                let Pass::MovingCrush(crush, peak, block) = state else { unreachable!("the crusher's peak comes first") };
                let mut amount = 0.0;
                for (k, s) in slice.iter_mut().enumerate() {
                    let b = (from + k) / MOVING_BLOCK;
                    if b != *block || k == 0 {
                        if b != *block {
                            *block = b;
                        }
                        amount = course.at(moving.block_seconds(b)).clamp(0.0, 1.0);
                        if amount > 0.0 {
                            crush.set(*peak, amount, sample_rate);
                        }
                    }
                    if amount <= 0.0 {
                        // Clean: the next crushed sample is taken fresh.
                        crush.phase = 1.0;
                    } else {
                        crush.run(std::slice::from_mut(s));
                    }
                }
                false
            }
        },
        // Only filters, the amp and the crusher are ramped.
        _ => false,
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
        let gain = self.gain;
        for s in slice.iter_mut() {
            *s = self.step(*s, gain);
        }
    }

    /// One sample through the amp at `gain` (its output, also counted in `peak_out`).
    fn step(&mut self, s: f32, gain: f32) -> f32 {
        // Pre-emphasis: less low end into the clipper keeps chords from going muddy.
        self.low1 += self.pre_hp * (s - self.low1);
        let x = (s - 0.7 * self.low1) * gain;
        // Asymmetric soft clip (a little even harmonic warmth).
        let y = (x + 0.15 * x * x / (1.0 + x.abs())).tanh();
        // Cabinet: high-pass then two low-pass poles.
        self.low2 += self.cab_hp * (y - self.low2);
        let band = y - self.low2;
        self.lp1 += self.cab_lp * (band - self.lp1);
        self.lp2 += self.cab_lp * (self.lp1 - self.lp2);
        self.peak_out = self.peak_out.max(self.lp2.abs());
        self.lp2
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
        let mut crush = CrushState { step: 0.0, advance: 1.0, phase: 1.0, held: 0.0 };
        crush.set(peak, a, sample_rate);
        crush
    }

    /// Crush by `a` (0-1), for a line whose peak is `peak`.
    fn set(&mut self, peak: f32, a: f32, sample_rate: u32) {
        let bits = 16.0 - 12.0 * a;
        self.step = peak / 2f32.powf(bits - 1.0);
        // The rate it holds samples at (the same whatever the output rate).
        let rate = 44_100.0 / (1.0 + 15.0 * a * a);
        self.advance = (rate / sample_rate as f32).min(1.0);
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

/// The compressor's three passes over `range` of the buffer: the buffer's peak and
/// energy, the compressing (and its energy and peak), then the level that gives the line
/// back its loudness.
fn compress_pass(
    state: &mut Pass,
    pass: u8,
    buffer: &mut [f32],
    range: std::ops::Range<usize>,
    amount: f32,
    sample_rate: u32,
    pass_done: bool,
) -> bool {
    match pass {
        0 => {
            let slice = &buffer[range];
            let (peak, energy) = if let Pass::PeakEnergy(p, e) = state { (*p, *e) } else { (0.0, 0.0) };
            let peak = slice.iter().fold(peak, |m, s| m.max(s.abs()));
            let energy = energy + slice.iter().map(|s| (*s as f64).powi(2)).sum::<f64>();
            *state = if pass_done {
                Pass::Compress(CompressState::new(peak, energy, amount, sample_rate))
            } else {
                Pass::PeakEnergy(peak, energy)
            };
            true
        }
        1 => {
            let Pass::Compress(compressor) = state else { unreachable!("the compressor's peak comes first") };
            compressor.run(buffer, range);
            if pass_done {
                // As loud as before, but never peaking higher than before.
                let loudness =
                    if compressor.energy_out > 1e-18 { (compressor.energy_in / compressor.energy_out).sqrt() as f32 } else { 1.0 };
                let headroom = if compressor.peak_out > 1e-9 { compressor.peak_in / compressor.peak_out } else { 1.0 };
                *state = Pass::Scale(loudness.min(headroom));
            }
            true
        }
        _ => {
            let Pass::Scale(level) = state else { unreachable!("the compressor's level comes last") };
            let level = *level;
            buffer[range].iter_mut().for_each(|s| *s *= level);
            false
        }
    }
}

/// A compressor whose threshold sits below the line's own peak (4 dB at `compress 0`,
/// 24 dB at 1), so a quiet line is evened out as much as a loud one. Its ratio rises
/// from 1.5:1 to 8:1; it reacts in 2 ms and lets go over 120 ms, and it hears 6 ms
/// ahead (salt has the whole line), so it is already turning a loud note down when the
/// note starts instead of letting its first cycles through. Afterwards the line is as loud as before (the same energy) as
/// far as its old peak allows, so `compress` changes how even a line is, not its place
/// in the mix.
#[derive(Debug)]
struct CompressState {
    peak_in: f32,
    peak_out: f32,
    energy_in: f64,
    energy_out: f64,
    threshold: f32,
    slope: f32,
    attack: f32,
    release: f32,
    envelope: f32,
    /// How far ahead it hears, in frames, and the next frame it will hear.
    lookahead: usize,
    heard: usize,
}

impl CompressState {
    fn new(peak_in: f32, energy_in: f64, amount: f32, sample_rate: u32) -> CompressState {
        let a = amount.clamp(0.0, 1.0);
        let sr = sample_rate.max(1) as f32;
        let threshold = peak_in * 10f32.powf(-(4.0 + 20.0 * a) / 20.0);
        let ratio = 1.5 + 6.5 * a;
        CompressState {
            peak_in,
            peak_out: 0.0,
            energy_in,
            energy_out: 0.0,
            threshold,
            slope: 1.0 - 1.0 / ratio,
            attack: (-1.0 / (0.002 * sr)).exp(),
            release: (-1.0 / (0.120 * sr)).exp(),
            envelope: 0.0,
            lookahead: (0.006 * sr).round() as usize,
            heard: 0,
        }
    }

    /// Compress `range` of `buffer`. The frames it hears ahead are past the range, not yet
    /// compressed.
    fn run(&mut self, buffer: &mut [f32], range: std::ops::Range<usize>) {
        for i in range {
            while self.heard <= i + self.lookahead {
                let level = buffer.get(self.heard).map_or(0.0, |s| s.abs());
                let coefficient = if level > self.envelope { self.attack } else { self.release };
                self.envelope = coefficient * self.envelope + (1.0 - coefficient) * level;
                self.heard += 1;
            }
            let s = &mut buffer[i];
            if self.envelope > self.threshold && self.threshold > 0.0 {
                // (threshold / envelope) ^ (1 - 1/ratio): the part over the threshold shrinks by the ratio.
                *s *= (self.threshold / self.envelope).powf(self.slope);
            }
            self.energy_out += (*s as f64).powi(2);
            self.peak_out = self.peak_out.max(s.abs());
        }
    }
}

/// A 2-pole Butterworth low- or high-pass filter (the RBJ cookbook biquad).
pub fn biquad(buffer: &mut [f32], hz: f32, sample_rate: u32, high: bool) {
    BiquadState::new(hz, sample_rate, high).run(buffer);
}

#[derive(Debug)]
pub(crate) struct BiquadState {
    pub(crate) b0: f64,
    pub(crate) b1: f64,
    pub(crate) b2: f64,
    pub(crate) a1: f64,
    pub(crate) a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl BiquadState {
    /// The sine and cosine of `hz` as an angle per sample (10 Hz up to 45% of the rate).
    fn angle(hz: f32, sample_rate: u32) -> (f64, f64) {
        let sr = sample_rate as f64;
        // (At a rate too low for 10 Hz to sit under the top, the top wins: a filter above
        // half the rate would be unstable.)
        let f = (hz as f64).max(10.0).min(0.45 * sr);
        (2.0 * PI * f / sr).sin_cos()
    }

    pub(crate) fn new(hz: f32, sample_rate: u32, high: bool) -> BiquadState {
        let (sin, cos) = BiquadState::angle(hz, sample_rate);
        let alpha = sin / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let (b0, b1) = if high { ((1.0 + cos) / 2.0, -(1.0 + cos)) } else { ((1.0 - cos) / 2.0, 1.0 - cos) };
        BiquadState::cookbook([b0, b1, b0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha])
    }

    /// An EQ band (the RBJ cookbook's peaking filter with Q 1, and its shelves with
    /// slope 1): `db` louder or softer around, below or above `hz`.
    pub(crate) fn band(shape: EqShape, hz: f32, db: f32, sample_rate: u32) -> BiquadState {
        let (sin, cos) = BiquadState::angle(hz, sample_rate);
        let a = 10f64.powf(db.clamp(-24.0, 24.0) as f64 / 40.0);
        match shape {
            EqShape::Bell => {
                let alpha = sin / 2.0;
                BiquadState::cookbook([1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a])
            }
            EqShape::Low | EqShape::High => {
                // Slope 1: alpha = sin/2 * sqrt(2).
                let k = 2.0 * a.sqrt() * sin / 2.0 * std::f64::consts::SQRT_2;
                let (p, m) = (a + 1.0, a - 1.0);
                if shape == EqShape::Low {
                    BiquadState::cookbook([
                        a * (p - m * cos + k),
                        2.0 * a * (m - p * cos),
                        a * (p - m * cos - k),
                        p + m * cos + k,
                        -2.0 * (m + p * cos),
                        p + m * cos - k,
                    ])
                } else {
                    BiquadState::cookbook([
                        a * (p + m * cos + k),
                        -2.0 * a * (m + p * cos),
                        a * (p + m * cos - k),
                        p - m * cos + k,
                        2.0 * (m - p * cos),
                        p - m * cos - k,
                    ])
                }
            }
        }
    }

    /// Move a low- or high-pass to `hz`, keeping what it has heard.
    fn retune(&mut self, hz: f32, sample_rate: u32, high: bool) {
        let tuned = BiquadState::new(hz, sample_rate, high);
        (self.b0, self.b1, self.b2, self.a1, self.a2) = (tuned.b0, tuned.b1, tuned.b2, tuned.a1, tuned.a2);
    }

    /// From the cookbook's b0, b1, b2, a0, a1, a2.
    pub(crate) fn cookbook([b0, b1, b2, a0, a1, a2]: [f64; 6]) -> BiquadState {
        BiquadState { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0, x1: 0.0, x2: 0.0, y1: 0.0, y2: 0.0 }
    }

    fn run(&mut self, slice: &mut [f32]) {
        for s in slice.iter_mut() {
            *s = self.tick(*s as f64) as f32;
        }
    }

    pub(crate) fn tick(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2 - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// The low- and high-pass that game parameters move over a whole mix (one channel):
/// `ramp mix lowpass 20000 to 600 with underwater`. Open (passing everything through)
/// while no parameter moves it.
#[derive(Debug, Default)]
pub struct MixFilter {
    low: Option<BiquadState>,
    high: Option<BiquadState>,
}

impl MixFilter {
    /// Tune it (None: that filter is open), keeping what it has heard.
    pub fn set(&mut self, lowpass: Option<f32>, highpass: Option<f32>, sample_rate: u32) {
        for (slot, hz, high) in [(&mut self.low, lowpass, false), (&mut self.high, highpass, true)] {
            match (hz, slot.as_mut()) {
                (Some(hz), Some(state)) => state.retune(hz, sample_rate, high),
                (Some(hz), None) => *slot = Some(BiquadState::new(hz, sample_rate, high)),
                (None, _) => *slot = None,
            }
        }
    }

    pub fn step(&mut self, x: f32) -> f32 {
        let mut y = x as f64;
        if let Some(low) = self.low.as_mut() {
            y = low.tick(y);
        }
        if let Some(high) = self.high.as_mut() {
            y = high.tick(y);
        }
        y as f32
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

    /// The change in dB a chain makes to a sine at `hz` (measured after it settles).
    fn gain_db(chain: &[Effect], hz: f32) -> f32 {
        let sr = 44_100;
        let tone: Vec<f32> = (0..sr).map(|i| 0.5 * (2.0 * std::f32::consts::PI * hz * i as f32 / sr as f32).sin()).collect();
        let mut out = tone.clone();
        apply_chain(&mut out, chain, sr);
        let energy = |b: &[f32]| b[4000..].iter().map(|s| (*s as f64).powi(2)).sum::<f64>();
        (10.0 * (energy(&out) / energy(&tone)).log10()) as f32
    }

    #[test]
    fn test_eq_bands_change_their_part_of_the_sound() {
        let bell = [Effect::Equalizer { shape: EqShape::Bell, hz: 300.0, db: -4.0 }];
        assert!((gain_db(&bell, 300.0) + 4.0).abs() < 0.2, "{}", gain_db(&bell, 300.0));
        assert!(gain_db(&bell, 4000.0).abs() < 0.3 && gain_db(&bell, 30.0).abs() < 0.3, "the rest stays");
        let boost = [Effect::Equalizer { shape: EqShape::Bell, hz: 2500.0, db: 6.0 }];
        assert!((gain_db(&boost, 2500.0) - 6.0).abs() < 0.2);
        let low = [Effect::Equalizer { shape: EqShape::Low, hz: 120.0, db: 3.0 }];
        assert!((gain_db(&low, 30.0) - 3.0).abs() < 0.3, "{}", gain_db(&low, 30.0));
        assert!(gain_db(&low, 3000.0).abs() < 0.2);
        let high = [Effect::Equalizer { shape: EqShape::High, hz: 6000.0, db: -6.0 }];
        assert!((gain_db(&high, 16_000.0) + 6.0).abs() < 0.4, "{}", gain_db(&high, 16_000.0));
        assert!(gain_db(&high, 300.0).abs() < 0.2);
    }

    #[test]
    fn test_eq_bands_stack_and_replace_by_shape_and_frequency() {
        let band = |shape, hz, db| Effect::Equalizer { shape, hz, db };
        let mut fx = Effects::default();
        fx.add(band(EqShape::Bell, 300.0, -4.0));
        fx.add(band(EqShape::Bell, 3000.0, 2.0));
        fx.add(band(EqShape::Low, 300.0, 3.0));
        assert_eq!(fx.chain.len(), 3, "different bands stack");
        fx.add(band(EqShape::Bell, 300.0, -6.0));
        assert_eq!(fx.chain.last(), Some(&band(EqShape::Bell, 300.0, -6.0)), "the same band again moves to the end");
        assert_eq!(fx.chain.len(), 3);
        fx.add(band(EqShape::Bell, 300.0, 0.0));
        fx.add(Effect::Compress(0.5));
        fx.add(Effect::Compress(0.0));
        assert_eq!(fx.chain, vec![band(EqShape::Bell, 3000.0, 2.0), band(EqShape::Low, 300.0, 3.0)], "0 dB and compress 0 take them out");
    }

    #[test]
    fn test_compress_evens_a_line_out_at_the_same_loudness() {
        let sr = 44_100;
        // A loud second, then a quiet one.
        let mut line: Vec<f32> = (0..2 * sr)
            .map(|i| {
                let level = if i < sr { 0.8 } else { 0.08 };
                level * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / sr as f32).sin()
            })
            .collect();
        let rms = |b: &[f32]| (b.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / b.len() as f64).sqrt();
        let peak = |b: &[f32]| b.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let (before_peak, before_rms) = (peak(&line), rms(&line));
        let before_gap = rms(&line[..sr as usize]) / rms(&line[sr as usize..]);
        apply_chain(&mut line, &[Effect::Compress(0.7)], sr);
        let after_gap = rms(&line[2000..sr as usize]) / rms(&line[sr as usize + 4000..]);
        assert!(peak(&line) <= before_peak * 1.001, "no higher peaks: {} vs {}", peak(&line), before_peak);
        let change = 20.0 * (rms(&line) / before_rms).log10();
        assert!(change.abs() < 3.0, "about as loud as before: {:.1} dB", change);
        assert!(after_gap < before_gap / 2.0, "the loud and the quiet second are closer: {:.1}x apart, was {:.1}x", after_gap, before_gap);
        // Silence stays silent.
        let mut silence = vec![0.0f32; 1000];
        apply_chain(&mut silence, &[Effect::Compress(1.0)], sr);
        assert!(silence.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn test_eq_and_compress_in_slices_match_all_at_once() {
        let sr = 22_050;
        let chain = [
            Effect::Compress(0.6),
            Effect::Equalizer { shape: EqShape::Bell, hz: 500.0, db: -5.0 },
            Effect::Equalizer { shape: EqShape::High, hz: 4000.0, db: 3.0 },
        ];
        let source: Vec<f32> =
            (0..20_000).map(|i| ((i as f32 * 0.07).sin() + 0.3 * (i as f32 * 0.9).sin()) * if i > 9000 { 0.1 } else { 1.0 }).collect();
        let mut whole = source.clone();
        apply_chain(&mut whole, &chain, sr);
        let mut sliced = source.clone();
        let mut run = ChainRun::default();
        while !run.step(&mut sliced, &chain, sr, 777).0 {}
        assert_eq!(sliced, whole);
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
