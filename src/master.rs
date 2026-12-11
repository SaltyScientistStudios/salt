//! The master bus: `master eq high 8000 2 compress 0.3 limit 3` runs over the whole mix,
//! after every line, the hall and the echo, as a mastering chain does.
//!
//! The mix comes in with its peak at -1 dBFS ([`CEILING`], where every render is normalised).
//! The EQ bands, filters and glue compressor run in the order written. Then the mix is set to
//! its level: its peak back at -1 dBFS, `limit N` dB above that, or whatever gain brings it to
//! `loudness N` LUFS. Last, a look-ahead limiter keeps its peaks at -1 dBFS.
//!
//! The render measures that level once ([`master_offline`]); the real-time player and the
//! game player run the same [`MasterBus`] with it, and the web player builds the chain from
//! Web Audio's own filters and compressors.

use crate::effects::{BiquadState, EqShape};
use std::collections::VecDeque;

/// Where the mix peaks going in, and the most the limiter lets out: -1 dBFS.
pub const CEILING: f32 = 0.89;
/// The most `limit` (or `loudness`) may push the mix into the limiter, in dB.
pub const MAX_DRIVE_DB: f32 = 24.0;
/// The loudness `loudness` may aim at, in LUFS.
pub const LOUDNESS_RANGE: (f32, f32) = (-40.0, -5.0);

/// How far ahead the limiter hears, and how fast it lets go.
const LOOKAHEAD_SECONDS: f64 = 0.005;
const LIMITER_RELEASE_SECONDS: f64 = 0.08;
/// The glue compressor's knee, attack and release.
const KNEE_DB: f32 = 6.0;
const GLUE_ATTACK_SECONDS: f32 = 0.010;
const GLUE_RELEASE_SECONDS: f32 = 0.150;

/// One step of the chain, in the order written.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MasterStep {
    Eq {
        shape: EqShape,
        hz: f32,
        db: f32,
    },
    LowPass(f32),
    HighPass(f32),
    /// `compress N` (0-1): the glue compressor.
    Compress(f32),
}

/// A song's `master` line: its chain and its level.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Master {
    pub steps: Vec<MasterStep>,
    /// `limit N`: how many dB the mix is pushed into the limiter.
    pub limit: Option<f32>,
    /// `loudness N`: the integrated loudness to reach, in LUFS.
    pub loudness: Option<f32>,
}

impl Master {
    /// Whether the song has no `master` line (its mix is only normalised).
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty() && self.limit.is_none() && self.loudness.is_none()
    }

    /// Whether the limiter runs.
    pub fn limits(&self) -> bool {
        self.limit.is_some() || self.loudness.is_some()
    }

    /// Add what one bytecode instruction says: its kind (0 `eq`, 1 `lowpass`, 2 `highpass`,
    /// 3 `compress`, 4 `limit`, 5 `loudness`), then up to three values.
    pub(crate) fn add_code(&mut self, [kind, a, b, c]: [f64; 4]) {
        match kind.round() as i64 {
            0 => self.steps.push(MasterStep::Eq {
                shape: EqShape::from_code(a),
                hz: b.clamp(20.0, 20_000.0) as f32,
                db: c.clamp(-24.0, 24.0) as f32,
            }),
            1 => self.steps.push(MasterStep::LowPass(a.clamp(20.0, 20_000.0) as f32)),
            2 => self.steps.push(MasterStep::HighPass(a.clamp(20.0, 20_000.0) as f32)),
            3 => self.steps.push(MasterStep::Compress(a.clamp(0.0, 1.0) as f32)),
            4 => self.limit = Some(a.clamp(0.0, MAX_DRIVE_DB as f64) as f32),
            5 => self.loudness = Some(a.clamp(LOUDNESS_RANGE.0 as f64, LOUDNESS_RANGE.1 as f64) as f32),
            _ => {}
        }
    }

    /// What a song.json carries: the chain, whether the limiter runs, and the gain after the
    /// chain that the render measured.
    pub fn to_json(&self, post: f32) -> serde_json::Value {
        let steps: Vec<serde_json::Value> = self
            .steps
            .iter()
            .map(|step| match *step {
                MasterStep::Eq { shape, hz, db } => serde_json::json!({
                    "eq": match shape { EqShape::Bell => "bell", EqShape::Low => "low", EqShape::High => "high" },
                    "hz": hz,
                    "db": db,
                }),
                MasterStep::LowPass(hz) => serde_json::json!({ "lowpass": hz }),
                MasterStep::HighPass(hz) => serde_json::json!({ "highpass": hz }),
                MasterStep::Compress(amount) => serde_json::json!({ "compress": amount }),
            })
            .collect();
        serde_json::json!({ "steps": steps, "limiter": self.limits(), "post": post })
    }

    /// Read back from a song.json: the master and its gain after the chain (None if it is
    /// not one salt writes). The limiter runs at the level written, so `limit` stands for it.
    pub fn from_json(value: &serde_json::Value) -> Option<(Master, f32)> {
        let number = |v: &serde_json::Value, low: f64, high: f64| v.as_f64().filter(|x| x.is_finite() && (low..=high).contains(x));
        let mut master = Master::default();
        for step in value["steps"].as_array()?.iter().take(64) {
            let step = if let Some(shape) = step["eq"].as_str() {
                let shape = match shape {
                    "bell" => EqShape::Bell,
                    "low" => EqShape::Low,
                    "high" => EqShape::High,
                    _ => return None,
                };
                MasterStep::Eq { shape, hz: number(&step["hz"], 20.0, 20_000.0)? as f32, db: number(&step["db"], -24.0, 24.0)? as f32 }
            } else if !step["lowpass"].is_null() {
                MasterStep::LowPass(number(&step["lowpass"], 20.0, 20_000.0)? as f32)
            } else if !step["highpass"].is_null() {
                MasterStep::HighPass(number(&step["highpass"], 20.0, 20_000.0)? as f32)
            } else {
                MasterStep::Compress(number(&step["compress"], 0.0, 1.0)? as f32)
            };
            master.steps.push(step);
        }
        if value["limiter"].as_bool()? {
            master.limit = Some(0.0);
        }
        let post = number(&value["post"], 0.0, 1e6)? as f32;
        Some((master, post))
    }
}

/// What mastering did to a render.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MasterReport {
    /// The gain after the chain (the other players use it to play at the render's level).
    pub post: f32,
    /// The integrated loudness of the result, in LUFS.
    pub loudness: f32,
    /// The most the limiter turned the mix down, in dB (0 without a limiter).
    pub limited_db: f32,
}

impl MasterReport {
    /// One line for a render's report: `Master bus: -14.0 LUFS, peaks at -1 dBFS, limiter up to 3.2 dB`.
    pub fn describe(&self) -> String {
        let level = if self.loudness.is_finite() { format!("{:.1} LUFS", self.loudness) } else { "silent".to_string() };
        if self.limited_db > 0.05 {
            format!("Master bus: {}, peaks at -1 dBFS, limiter up to {:.1} dB", level, self.limited_db)
        } else {
            format!("Master bus: {}, peaks at -1 dBFS", level)
        }
    }
}

fn to_db(gain: f32) -> f32 {
    20.0 * gain.max(1e-9).log10()
}

fn from_db(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// The share a one-pole smoother moves per sample to settle in about `seconds`.
fn smoothing(seconds: f64, sample_rate: u32) -> f64 {
    1.0 - (-1.0 / (seconds * sample_rate.max(1) as f64)).exp()
}

/// The glue compressor: both channels turned down together (the stereo image stays put),
/// from a threshold below the -1 dBFS the mix peaks at (2 dB at `compress 0`, 16 dB at 1),
/// at a ratio from 1.5:1 to 4:1, with a soft knee. It lets the first 10 ms of a hit through
/// and recovers over 150 ms, so it holds the mix together without dulling its attacks.
#[derive(Debug, Clone)]
struct Glue {
    threshold_db: f32,
    /// How much of what is over the threshold comes off: 1 - 1/ratio.
    slope: f32,
    attack: f32,
    release: f32,
    reduction_db: f32,
}

impl Glue {
    fn new(amount: f32, sample_rate: u32) -> Glue {
        let a = amount.clamp(0.0, 1.0);
        Glue {
            threshold_db: to_db(CEILING) - (2.0 + 14.0 * a),
            slope: 1.0 - 1.0 / (1.5 + 2.5 * a),
            attack: smoothing(GLUE_ATTACK_SECONDS as f64, sample_rate) as f32,
            release: smoothing(GLUE_RELEASE_SECONDS as f64, sample_rate) as f32,
            reduction_db: 0.0,
        }
    }

    /// The reduction the curve asks for at a level, in dB.
    fn curve(&self, level_db: f32) -> f32 {
        let over = level_db - self.threshold_db;
        if over <= -KNEE_DB / 2.0 {
            0.0
        } else if over >= KNEE_DB / 2.0 {
            over * self.slope
        } else {
            self.slope * (over + KNEE_DB / 2.0).powi(2) / (2.0 * KNEE_DB)
        }
    }

    fn gain(&mut self, peak: f32) -> f32 {
        let target = self.curve(to_db(peak));
        let k = if target > self.reduction_db { self.attack } else { self.release };
        self.reduction_db += (target - self.reduction_db) * k;
        from_db(-self.reduction_db)
    }
}

/// A look-ahead peak limiter: it hears 5 ms ahead and turns the mix down along a ramp that
/// reaches the needed gain just as a peak arrives, so no sample leaves above [`CEILING`]
/// and nothing clips. It lets go over 80 ms. Both channels move together. Its output is
/// 5 ms late.
#[derive(Debug, Clone)]
struct Limiter {
    length: usize,
    /// The input waiting to come out, and the gains the ramp averages.
    delay: Vec<[f32; 2]>,
    ramp: Vec<f32>,
    ramp_sum: f64,
    /// The smallest gain needed over the window ahead (frame number, gain), rising.
    needs: VecDeque<(u64, f32)>,
    held: f32,
    release: f32,
    frame: u64,
    /// The lowest gain it has used.
    deepest: f32,
}

impl Limiter {
    fn new(sample_rate: u32) -> Limiter {
        let length = ((sample_rate as f64 * LOOKAHEAD_SECONDS).round() as usize).max(1);
        Limiter {
            length,
            delay: vec![[0.0; 2]; length],
            ramp: vec![1.0; length],
            ramp_sum: length as f64,
            needs: VecDeque::with_capacity(length + 1),
            held: 1.0,
            release: smoothing(LIMITER_RELEASE_SECONDS, sample_rate) as f32,
            frame: 0,
            deepest: 1.0,
        }
    }

    fn frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        let peak = left.abs().max(right.abs());
        let need = if peak > CEILING { CEILING / peak } else { 1.0 };
        let n = self.frame;
        self.frame += 1;
        // The smallest need over this frame and the `length` before it: every frame the
        // ramp averages for the frame now leaving has seen it.
        while self.needs.back().is_some_and(|&(_, v)| v >= need) {
            self.needs.pop_back();
        }
        self.needs.push_back((n, need));
        while self.needs.front().is_some_and(|&(i, _)| i + (self.length as u64) < n) {
            self.needs.pop_front();
        }
        let lowest = self.needs.front().map_or(1.0, |&(_, v)| v);
        // Down at once, back up slowly; then averaged into a ramp `length` long.
        self.held = if lowest < self.held { lowest } else { self.held + (lowest - self.held) * self.release };
        let slot = (n % self.length as u64) as usize;
        self.ramp_sum += (self.held - self.ramp[slot]) as f64;
        self.ramp[slot] = self.held;
        let gain = ((self.ramp_sum / self.length as f64) as f32).min(1.0);
        self.deepest = self.deepest.min(gain);
        let [l, r] = std::mem::replace(&mut self.delay[slot], [left, right]);
        (l * gain, r * gain)
    }
}

/// One stage of the chain, with its state for both channels.
#[derive(Debug)]
enum Stage {
    Filter(Box<[BiquadState; 2]>),
    Glue(Glue),
}

impl Stage {
    fn new(step: &MasterStep, sample_rate: u32) -> Stage {
        let pair = |make: &dyn Fn() -> BiquadState| Stage::Filter(Box::new([make(), make()]));
        match *step {
            MasterStep::Eq { shape, hz, db } => pair(&|| BiquadState::band(shape, hz, db, sample_rate)),
            MasterStep::LowPass(hz) => pair(&|| BiquadState::new(hz, sample_rate, false)),
            MasterStep::HighPass(hz) => pair(&|| BiquadState::new(hz, sample_rate, true)),
            MasterStep::Compress(amount) => Stage::Glue(Glue::new(amount, sample_rate)),
        }
    }
}

/// A song's master bus running: the chain, the gain after it, and the limiter. Feed it the
/// mix at the render's level (its peak at [`CEILING`] over the whole song) a frame or a
/// block at a time.
#[derive(Debug)]
pub struct MasterBus {
    steps: Vec<MasterStep>,
    stages: Vec<Stage>,
    post: f32,
    limiter: Option<Limiter>,
}

impl MasterBus {
    /// `post` is the gain after the chain, as the render measured it ([`MasterReport::post`]).
    pub fn new(master: &Master, post: f32, sample_rate: u32) -> MasterBus {
        MasterBus {
            steps: master.steps.clone(),
            stages: master.steps.iter().map(|s| Stage::new(s, sample_rate)).collect(),
            post: if post.is_finite() && post >= 0.0 { post } else { 1.0 },
            limiter: master.limits().then(|| Limiter::new(sample_rate)),
        }
    }

    /// A bus with only a limiter at -1 dBFS: for a song without a `master` line that takes over
    /// from one with a limiter while it plays, so what that limiter holds back still comes out.
    pub fn passthrough(sample_rate: u32) -> MasterBus {
        MasterBus::new(&Master { limit: Some(0.0), ..Master::default() }, 1.0, sample_rate)
    }

    /// How many frames late the output is (the limiter's look-ahead).
    pub fn latency(&self) -> usize {
        self.limiter.as_ref().map_or(0, |l| l.length)
    }

    fn chain(&mut self, mut left: f32, mut right: f32) -> (f32, f32) {
        for stage in self.stages.iter_mut() {
            match stage {
                Stage::Filter(pair) => {
                    left = pair[0].tick(left as f64) as f32;
                    right = pair[1].tick(right as f64) as f32;
                }
                Stage::Glue(glue) => {
                    let gain = glue.gain(left.abs().max(right.abs()));
                    left *= gain;
                    right *= gain;
                }
            }
        }
        (left, right)
    }

    /// One stereo frame.
    pub fn frame(&mut self, left: f32, right: f32) -> (f32, f32) {
        let (left, right) = self.chain(left, right);
        let (left, right) = (left * self.post, right * self.post);
        match self.limiter.as_mut() {
            Some(limiter) => limiter.frame(left, right),
            None => (left, right),
        }
    }

    /// A block of stereo frames, in place.
    pub fn run(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            (*l, *r) = self.frame(*l, *r);
        }
    }

    /// Carry on from `old` (the song changed while playing): the limiter keeps what it is
    /// holding back, so nothing is lost, and stages that are the same keep what they have heard.
    /// (It swaps, so nothing is freed here: the game player calls it on the audio thread.)
    pub fn take_state(&mut self, old: &mut MasterBus) {
        if self.limiter.is_some() && old.limiter.is_some() {
            std::mem::swap(&mut self.limiter, &mut old.limiter);
        }
        if self.steps == old.steps {
            std::mem::swap(&mut self.stages, &mut old.stages);
        }
    }
}

/// Master a whole mix in place. `left` and `right` come in with their peak at [`CEILING`];
/// a loop is mastered as if it had been playing already (the filters, the compressor and the
/// limiter hear its end before its start), and the limiter's delay is taken out.
pub fn master_offline(master: &Master, left: &mut [f32], right: &mut [f32], sample_rate: u32, looping: bool) -> MasterReport {
    let n = left.len().min(right.len());
    let mut bus = MasterBus::new(&Master { steps: master.steps.clone(), limit: None, loudness: None }, 1.0, sample_rate);
    if looping {
        for i in 0..n {
            bus.chain(left[i], right[i]);
        }
    }
    for i in 0..n {
        (left[i], right[i]) = bus.chain(left[i], right[i]);
    }
    let peak = left.iter().chain(right.iter()).fold(0.0f32, |m, s| m.max(s.abs()));
    if peak < 1e-9 {
        return MasterReport { post: 1.0, loudness: f32::NEG_INFINITY, limited_db: 0.0 };
    }
    let normal = CEILING / peak;
    if !master.limits() {
        left.iter_mut().chain(right.iter_mut()).for_each(|s| *s *= normal);
        return MasterReport { post: normal, loudness: loudness(left, right, sample_rate), limited_db: 0.0 };
    }
    let most = normal * from_db(MAX_DRIVE_DB);
    let mut post = (normal * from_db(master.limit.unwrap_or(0.0))).min(most);
    if let Some(target) = master.loudness {
        // The limiter takes some of each step back, so walk up to the target.
        post = normal;
        for _ in 0..8 {
            let (l, r, _) = limit_offline(left, right, post, sample_rate, looping);
            let got = loudness(&l, &r, sample_rate);
            if !got.is_finite() {
                break;
            }
            let step = target - got;
            post = (post * from_db(step)).min(most);
            if step.abs() < 0.05 {
                break;
            }
        }
    }
    let (l, r, deepest) = limit_offline(left, right, post, sample_rate, looping);
    left[..n].copy_from_slice(&l);
    right[..n].copy_from_slice(&r);
    MasterReport { post, loudness: loudness(left, right, sample_rate), limited_db: (-to_db(deepest)).max(0.0) }
}

/// The limiter over a whole mix times `gain`, its delay taken out.
fn limit_offline(left: &[f32], right: &[f32], gain: f32, sample_rate: u32, looping: bool) -> (Vec<f32>, Vec<f32>, f32) {
    let n = left.len().min(right.len());
    let mut limiter = Limiter::new(sample_rate);
    let late = limiter.length;
    let input = |i: usize| (left[i] * gain, right[i] * gain);
    if looping && n > 0 {
        for i in 0..n {
            let (l, r) = input(i);
            limiter.frame(l, r);
        }
        limiter.deepest = 1.0;
    }
    let (mut out_left, mut out_right) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for j in 0..n + late {
        let (l, r) = if j < n {
            input(j)
        } else if looping && n > 0 {
            input((j - n) % n)
        } else {
            (0.0, 0.0)
        };
        let (l, r) = limiter.frame(l, r);
        if j >= late {
            out_left.push(l);
            out_right.push(r);
        }
    }
    (out_left, out_right, limiter.deepest)
}

/// The K-weighting of ITU-R BS.1770: a high shelf (+4 dB above about 1.5 kHz, the head) and
/// a high-pass at 38 Hz, designed for any sample rate as libebur128 does.
fn k_weighting(sample_rate: u32) -> [BiquadState; 2] {
    let sr = sample_rate.max(1) as f64;
    let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
    let k = (std::f64::consts::PI * f0 / sr).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let shelf = BiquadState::cookbook([
        vh + vb * k / q + k * k,
        2.0 * (k * k - vh),
        vh - vb * k / q + k * k,
        1.0 + k / q + k * k,
        2.0 * (k * k - 1.0),
        1.0 - k / q + k * k,
    ]);
    let (f0, q) = (38.13547087602444, 0.5003270373238773);
    let k = (std::f64::consts::PI * f0 / sr).tan();
    let a0 = 1.0 + k / q + k * k;
    // The standard's high-pass keeps b = 1, -2, 1 and normalises only its poles.
    let high = BiquadState::cookbook([a0, -2.0 * a0, a0, a0, 2.0 * (k * k - 1.0), 1.0 - k / q + k * k]);
    [shelf, high]
}

/// The integrated loudness of a stereo mix in LUFS (ITU-R BS.1770-4, EBU R128): K-weighted,
/// in 400 ms blocks that overlap by 75%, gated at -70 LUFS and then 10 LU under the
/// ungated level. Minus infinity for silence.
pub fn loudness(left: &[f32], right: &[f32], sample_rate: u32) -> f32 {
    let n = left.len().min(right.len());
    let hop = ((sample_rate as f64 * 0.1).round() as usize).max(1);
    let mut filters = [k_weighting(sample_rate), k_weighting(sample_rate)];
    let mut hops = Vec::with_capacity(n / hop + 1);
    let (mut energy, mut count, mut total) = (0.0f64, 0usize, 0.0f64);
    for i in 0..n {
        for (c, x) in [left[i], right[i]].into_iter().enumerate() {
            let [shelf, high] = &mut filters[c];
            let y = high.tick(shelf.tick(x as f64));
            energy += y * y;
        }
        count += 1;
        if count == hop {
            hops.push(energy);
            total += energy;
            (energy, count) = (0.0, 0);
        }
    }
    let lufs = |z: f64| (-0.691 + 10.0 * z.log10()) as f32;
    let blocks: Vec<f64> = hops.windows(4).map(|w| w.iter().sum::<f64>() / (4 * hop) as f64).collect();
    if blocks.is_empty() {
        // Shorter than a block: the whole of it.
        return if n == 0 { f32::NEG_INFINITY } else { lufs((total + energy) / n as f64) };
    }
    let mean = |z: &[f64]| z.iter().sum::<f64>() / z.len().max(1) as f64;
    let heard: Vec<f64> = blocks.into_iter().filter(|&z| lufs(z) > -70.0).collect();
    if heard.is_empty() {
        return f32::NEG_INFINITY;
    }
    let gate = lufs(mean(&heard)) - 10.0;
    let gated: Vec<f64> = heard.into_iter().filter(|&z| lufs(z) > gate).collect();
    lufs(mean(&gated))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn sine(hz: f32, amplitude: f32, seconds: f32) -> Vec<f32> {
        (0..(seconds * RATE as f32) as usize).map(|i| amplitude * (std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin()).collect()
    }

    /// The share of a signal's energy above `hz`, from a plain DFT of a few frames.
    fn energy_above(signal: &[f32], hz: f32) -> f64 {
        let n = 2048;
        let (mut above, mut all) = (0.0, 0.0);
        for start in (0..signal.len().saturating_sub(n)).step_by(n * 4) {
            for k in 1..n / 2 {
                let (mut re, mut im) = (0.0f64, 0.0f64);
                for (i, s) in signal[start..start + n].iter().enumerate() {
                    let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos();
                    let a = std::f64::consts::TAU * (k * i) as f64 / n as f64;
                    re += *s as f64 * w * a.cos();
                    im -= *s as f64 * w * a.sin();
                }
                let p = re * re + im * im;
                all += p;
                if k as f32 * RATE as f32 / n as f32 > hz {
                    above += p;
                }
            }
        }
        above / all.max(1e-30)
    }

    #[test]
    fn test_k_weighting_matches_the_standard_at_48k() {
        // ITU-R BS.1770-4, table 1 and table 2.
        let [shelf, high] = k_weighting(48_000);
        let close = |a: f64, b: f64| (a - b).abs() < 1e-8;
        assert!(close(shelf.b0, 1.53512485958697), "{}", shelf.b0);
        assert!(close(shelf.b1, -2.69169618940638), "{}", shelf.b1);
        assert!(close(shelf.b2, 1.19839281085285), "{}", shelf.b2);
        assert!(close(shelf.a1, -1.69065929318241), "{}", shelf.a1);
        assert!(close(shelf.a2, 0.73248077421585), "{}", shelf.a2);
        assert!(close(high.b0, 1.0) && close(high.b1, -2.0) && close(high.b2, 1.0));
        assert!(close(high.a1, -1.99004745483398), "{}", high.a1);
        assert!(close(high.a2, 0.99007225036621), "{}", high.a2);
    }

    #[test]
    fn test_a_sine_at_minus_23_dbfs_is_minus_23_lufs() {
        // EBU Tech 3341, case 1: a 1 kHz sine at -23 dBFS in both channels.
        let s = sine(1000.0, from_db(-23.0), 20.0);
        let l = loudness(&s, &s, RATE);
        assert!((l + 23.0).abs() < 0.1, "{} LUFS", l);
        // Case 2's level, and silence.
        let s = sine(1000.0, from_db(-33.0), 20.0);
        assert!((loudness(&s, &s, RATE) + 33.0).abs() < 0.1);
        assert_eq!(loudness(&[0.0; 48_000], &[0.0; 48_000], RATE), f32::NEG_INFINITY);
    }

    #[test]
    fn test_the_gate_ignores_quiet_stretches() {
        // EBU Tech 3341, case 3: -36, -23 and -36 dBFS for 10, 60 and 10 seconds: -23 LUFS.
        let mut s = sine(1000.0, from_db(-36.0), 10.0);
        s.extend(sine(1000.0, from_db(-23.0), 60.0));
        s.extend(sine(1000.0, from_db(-36.0), 10.0));
        let l = loudness(&s, &s, RATE);
        assert!((l + 23.0).abs() < 0.1, "{} LUFS", l);
    }

    #[test]
    fn test_the_limiter_never_lets_a_peak_past_the_ceiling() {
        // Loud bursts over a quiet bed, pushed 12 dB into the limiter.
        let mut s = sine(220.0, 0.2, 3.0);
        for (i, x) in s.iter_mut().enumerate() {
            if (i / 4800) % 5 == 0 {
                *x *= 4.4;
            }
        }
        let (l, r, deepest) = limit_offline(&s, &s, from_db(12.0), RATE, false);
        let peak = l.iter().chain(r.iter()).fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak <= CEILING + 1e-4, "peak {}", peak);
        assert!(to_db(deepest) < -10.0, "{} dB", to_db(deepest));
        // The quiet bed comes through louder, untouched once the limiter lets go.
        let bed = l[4800 * 3..4800 * 4].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!((bed - 0.2 * from_db(12.0)).abs() < 0.02, "bed {}", bed);
        assert_eq!(l.len(), s.len());
    }

    #[test]
    fn test_master_reaches_a_loudness() {
        // A quiet bed with a short loud hit every second: louder means limiting the hits.
        let mut left = sine(440.0, 0.1, 10.0);
        for (i, x) in left.iter_mut().enumerate() {
            if i % (RATE as usize) < 480 {
                *x *= 8.9;
            }
        }
        let mut right = left.clone();
        let master = Master { loudness: Some(-10.0), ..Master::default() };
        let report = master_offline(&master, &mut left, &mut right, RATE, false);
        assert!((report.loudness + 10.0).abs() < 0.2, "{:?}", report);
        assert!((loudness(&left, &right, RATE) - report.loudness).abs() < 1e-3);
        let peak = left.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak <= CEILING + 1e-4, "peak {}", peak);
        assert!(report.limited_db > 0.5, "{:?}", report);
    }

    #[test]
    fn test_master_without_a_limiter_normalises_after_the_chain() {
        let mut left = sine(440.0, 0.89, 2.0);
        left.iter_mut().zip(sine(9000.0, 0.05, 2.0)).for_each(|(a, b)| *a += b);
        let before = energy_above(&left, 6000.0);
        let mut right = left.clone();
        let master = Master { steps: vec![MasterStep::Eq { shape: EqShape::High, hz: 6000.0, db: 12.0 }], ..Master::default() };
        let report = master_offline(&master, &mut left, &mut right, RATE, false);
        let peak = left.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!((peak - CEILING).abs() < 1e-4, "peak {}", peak);
        assert_eq!(report.limited_db, 0.0);
        let after = energy_above(&left, 6000.0);
        assert!(after > before * 10.0, "{} -> {}", before, after);
    }

    #[test]
    fn test_the_glue_compressor_evens_the_mix() {
        // A loud and a quiet stretch: compressed, they are closer.
        let mut left = sine(200.0, 0.89, 2.0);
        left.extend(sine(200.0, 0.1, 2.0));
        let mut right = left.clone();
        let spread = |s: &[f32]| {
            let rms = |p: &[f32]| (p.iter().map(|x| x * x).sum::<f32>() / p.len() as f32).sqrt();
            to_db(rms(&s[24_000..72_000])) - to_db(rms(&s[120_000..168_000]))
        };
        let before = spread(&left);
        master_offline(&Master { steps: vec![MasterStep::Compress(0.5)], ..Master::default() }, &mut left, &mut right, RATE, false);
        let after = spread(&left);
        assert!(after < before - 3.0, "{} dB -> {} dB", before, after);
    }

    #[test]
    fn test_the_bus_plays_as_the_render_masters() {
        // A real-time bus with the render's gain makes the same sound, 5 ms late.
        let mut left = sine(330.0, 0.89, 1.0);
        for (i, x) in left.iter_mut().enumerate() {
            *x *= if (i / 6000) % 2 == 0 { 1.0 } else { 0.25 };
        }
        let input = left.clone();
        let mut right = left.clone();
        let master = Master { steps: vec![MasterStep::Compress(0.4)], limit: Some(6.0), loudness: None };
        let report = master_offline(&master, &mut left, &mut right, RATE, false);
        let mut bus = MasterBus::new(&master, report.post, RATE);
        let late = bus.latency();
        let live: Vec<f32> = input.iter().map(|&x| bus.frame(x, x).0).collect();
        let worst = live[late..].iter().zip(&left).fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(worst < 1e-5, "{}", worst);
    }

    #[test]
    fn test_master_round_trips_through_song_json() {
        let master = Master {
            steps: vec![MasterStep::Eq { shape: EqShape::Low, hz: 40.0, db: -6.0 }, MasterStep::HighPass(25.0), MasterStep::Compress(0.3)],
            limit: Some(3.0),
            loudness: None,
        };
        let (back, post) = Master::from_json(&master.to_json(1.5)).unwrap();
        assert_eq!(back.steps, master.steps);
        assert!(back.limits());
        assert_eq!(post, 1.5);
        assert!(
            Master::from_json(&serde_json::json!({ "steps": [{ "eq": "loud", "hz": 1, "db": 0 }], "limiter": false, "post": 1 })).is_none()
        );
    }
}
