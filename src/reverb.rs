//! A concert-hall reverb: the dry mix convolved with a generated hall response.
//!
//! The response has a short pre-delay, a handful of early reflections (the walls
//! nearest the players), then a dense tail that decays exponentially and gets
//! darker as it fades (air and walls absorb high frequencies first). Left and right
//! use different reflections and noise, so the hall surrounds the listener instead
//! of sitting in the middle. Convolution runs block by block through an FFT.

/// Room size for a `reverb` amount (0-1): (reverb time in seconds, wet level).
fn room(amount: f32) -> (f64, f32) {
    let a = amount.clamp(0.0, 1.0) as f64;
    (0.7 + 2.3 * a, 0.75 * a as f32)
}

/// Seconds the tail rings past the end of the music.
pub fn tail_seconds(amount: f32) -> f64 {
    room(amount).0 * 1.05 + 0.05
}

/// Small deterministic random numbers (the same song always sounds the same).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

/// One channel's hall response.
fn hall_response(amount: f32, sample_rate: u32, seed: u64) -> Vec<f32> {
    let sr = sample_rate as f64;
    let (rt60, _) = room(amount);
    let length = (tail_seconds(amount) * sr) as usize;
    let mut ir = vec![0.0f64; length];
    let mut rng = Rng(seed);
    let pre_delay = 0.012;
    // Early reflections: sparse, between 8 and 70 ms, getting softer.
    for k in 0..10 {
        let t = pre_delay + 0.006 + 0.064 * (k as f64 + 0.5 + 0.4 * rng.next()) / 10.0;
        let i = (t * sr) as usize;
        if i < length {
            ir[i] += 0.55 * (1.0 - t / 0.1).max(0.15) * if rng.next() > 0.0 { 1.0 } else { -1.0 };
        }
    }
    // The tail: noise that builds over 40 ms, decays to -60 dB over rt60, and darkens.
    let (mut low, mut low2) = (0.0f64, 0.0f64);
    let start = ((pre_delay + 0.01) * sr) as usize;
    for (i, sample) in ir.iter_mut().enumerate().skip(start) {
        let t = (i - start) as f64 / sr;
        let build = (t / 0.04).min(1.0);
        let decay = (-6.91 * t / rt60).exp();
        let cutoff = 1200.0 + 7800.0 * (-t / (0.45 * rt60)).exp();
        let k = 1.0 - (-2.0 * std::f64::consts::PI * cutoff / sr).exp();
        let noise = rng.next();
        low += k * (noise - low);
        low2 += k * (low - low2);
        *sample += low2 * build * decay * 0.9;
    }
    // Unit energy: the wet level alone sets how much hall is heard.
    let energy: f64 = ir.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-12);
    ir.iter().map(|x| (x / energy) as f32).collect()
}

/// A recorded space: a stereo impulse response (a hall, church or plate).
#[derive(Debug)]
pub struct Room {
    pub name: String,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub sample_rate: u32,
}

impl Room {
    pub fn seconds(&self) -> f64 {
        self.left.len() as f64 / self.sample_rate.max(1) as f64
    }

    /// Both channels at `rate`, scaled to unit energy (so `reverb` alone sets the level).
    fn responses(&self, rate: u32) -> (Vec<f32>, Vec<f32>) {
        let resample = |x: &[f32]| if self.sample_rate == rate { x.to_vec() } else { crate::music::resample(x, self.sample_rate, rate) };
        let (mut l, mut r) = (resample(&self.left), resample(&self.right));
        // A damaged file's NaN or infinity would ring through the whole song: silence it.
        for x in l.iter_mut().chain(r.iter_mut()).filter(|x| !x.is_finite()) {
            *x = 0.0;
        }
        // Recorded responses start with the direct sound; the dry mix already has it.
        let peak_at = l
            .iter()
            .zip(r.iter())
            .enumerate()
            .max_by(|a, b| (a.1 .0.abs() + a.1 .1.abs()).total_cmp(&(b.1 .0.abs() + b.1 .1.abs())))
            .map(|(i, _)| i)
            .unwrap_or(0);
        let gap = (rate as usize / 500).min(l.len());
        for k in 0..(peak_at + gap).min(l.len()) {
            l[k] = 0.0;
            r[k] = 0.0;
        }
        let energy = (l.iter().chain(r.iter()).map(|x| (*x as f64).powi(2)).sum::<f64>() / 2.0).sqrt().max(1e-12) as f32;
        (l.iter().map(|x| x / energy).collect(), r.iter().map(|x| x / energy).collect())
    }
}

/// The two impulse responses (left, right; unit energy) and the wet level a reverb
/// `amount` uses, for the generated hall or a recorded room (for streaming playback).
pub fn responses(amount: f32, room_ir: Option<&Room>, sample_rate: u32) -> (Vec<f32>, Vec<f32>, f32) {
    let (_, wet) = room(amount);
    match room_ir {
        Some(r) => {
            let (l, r) = r.responses(sample_rate);
            (l, r, wet)
        }
        None => (hall_response(amount, sample_rate, 0x9E37_79B9_7F4A_7C15), hall_response(amount, sample_rate, 0xD1B5_4A32_D192_ED03), wet),
    }
}

/// Seconds a room (or the generated hall) rings past the end of the music.
pub fn tail_for(amount: f32, room: Option<&Room>) -> f64 {
    match room {
        Some(r) => r.seconds() + 0.05,
        None => tail_seconds(amount),
    }
}

/// Add a recorded room to a stereo mix: each side of the room on its own side.
pub fn room_reverb(left: &mut [f32], right: &mut [f32], amount: f32, room_ir: &Room, sample_rate: u32) {
    if left.is_empty() {
        return;
    }
    let mid: Vec<f32> = left.iter().zip(right.iter()).map(|(l, r)| 0.5 * (l + r)).collect();
    room_from(&mid, left, right, amount, room_ir, sample_rate);
}

/// Add a recorded room fed by `send` (a mono bus) to a stereo mix.
pub fn room_from(send: &[f32], left: &mut [f32], right: &mut [f32], amount: f32, room_ir: &Room, sample_rate: u32) {
    if left.is_empty() {
        return;
    }
    let (_, wet) = self::room(amount);
    let (ir_left, ir_right) = room_ir.responses(sample_rate);
    both(|| convolve_add(send, &ir_left, left, wet), || convolve_add(send, &ir_right, right, wet));
}

/// Add the hall to a stereo mix (both channels the same length). The middle of
/// the mix feeds the hall; each side hears its own reflections.
pub fn hall(left: &mut [f32], right: &mut [f32], amount: f32, sample_rate: u32) {
    if amount <= 0.0 || left.is_empty() {
        return;
    }
    let mid: Vec<f32> = left.iter().zip(right.iter()).map(|(l, r)| 0.5 * (l + r)).collect();
    hall_from(&mid, left, right, amount, sample_rate);
}

/// Add the hall fed by `send` (a mono bus: what each line sends to it) to a stereo mix.
pub fn hall_from(send: &[f32], left: &mut [f32], right: &mut [f32], amount: f32, sample_rate: u32) {
    if amount <= 0.0 || left.is_empty() {
        return;
    }
    let (_, wet) = room(amount);
    let spectra = hall_spectra(amount, sample_rate);
    convolve_add_pair(send, &spectra, left, right, wet);
}

type Spectrum = Vec<(f64, f64)>;

/// The hall's two responses as spectra, made once per amount and rate. Only a few
/// are kept (a long-running player meets many amounts), and the lock is held while
/// one is made, so layers rendering side by side make it once between them.
fn hall_spectra(amount: f32, sample_rate: u32) -> std::sync::Arc<(Spectrum, Spectrum)> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};
    const KEPT: usize = 4;
    static CACHE: OnceLock<Mutex<HashMap<(u32, u32), Arc<(Spectrum, Spectrum)>>>> = OnceLock::new();
    let key = (amount.to_bits(), sample_rate);
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = cache.get(&key) {
        return found.clone();
    }
    let spectrum = |ir: &[f32]| {
        let block = ir.len().next_power_of_two().max(1024);
        let mut sp = vec![(0.0f64, 0.0f64); block * 2];
        for (i, h) in ir.iter().enumerate() {
            sp[i].0 = *h as f64;
        }
        fft(&mut sp, false);
        sp
    };
    let made = Arc::new((
        spectrum(&hall_response(amount, sample_rate, 0x9E37_79B9_7F4A_7C15)),
        spectrum(&hall_response(amount, sample_rate, 0xD1B5_4A32_D192_ED03)),
    ));
    if cache.len() >= KEPT {
        cache.clear();
    }
    cache.insert(key, made.clone());
    made
}

/// Both sides at once: one forward FFT per block shared by the two responses, and one
/// inverse FFT giving left (real part) and right (imaginary part), both being real.
fn convolve_add_pair(input: &[f32], spectra: &(Spectrum, Spectrum), left: &mut [f32], right: &mut [f32], gain: f32) {
    let (hl, hr) = (&spectra.0, &spectra.1);
    let size = hl.len();
    let block = size / 2;
    let (forward, backward) = (Twiddles::new(size, false), Twiddles::new(size, true));
    // One block: its share of both sides (left in .0, right in .1).
    let one = |start: usize| -> Vec<(f64, f64)> {
        let end = (start + block).min(input.len());
        let mut buffer = vec![(0.0f64, 0.0f64); size];
        for (i, x) in input[start..end].iter().enumerate() {
            buffer[i].0 = *x as f64;
        }
        fft_with(&mut buffer, &forward);
        for ((b, l), r) in buffer.iter_mut().zip(hl.iter()).zip(hr.iter()) {
            let yl = (b.0 * l.0 - b.1 * l.1, b.0 * l.1 + b.1 * l.0);
            let yr = (b.0 * r.0 - b.1 * r.1, b.0 * r.1 + b.1 * r.0);
            *b = (yl.0 - yr.1, yl.1 + yr.0);
        }
        fft_with(&mut buffer, &backward);
        buffer
    };
    let starts: Vec<usize> = (0..input.len()).step_by(block).collect();
    let threads = 4;
    for group in starts.chunks(threads) {
        // Blocks side by side; added in order, so the sums are the same as one at a time.
        let done: Vec<Vec<(f64, f64)>> = side_by_side(group, |&s| one(s));
        for (&start, buffer) in group.iter().zip(done) {
            let n = size.min(left.len().saturating_sub(start));
            for i in 0..n {
                left[start + i] += gain * buffer[i].0 as f32;
                right[start + i] += gain * buffer[i].1 as f32;
            }
        }
    }
}

/// `work` on each item, side by side on threads (at most four at once, which bounds
/// the memory of whole-song renders; one after the other in a browser, which has no
/// threads here), the results in the items' order.
pub(crate) fn side_by_side<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let work = &work;
        let mut results = Vec::with_capacity(items.len());
        for group in items.chunks(4) {
            std::thread::scope(|scope| {
                let handles: Vec<_> = group.iter().map(|item| scope.spawn(move || work(item))).collect();
                // A worker's panic goes on with its own message (a game reports why a song failed).
                results.extend(handles.into_iter().map(|h| h.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))));
            });
        }
        results
    }
    #[cfg(target_arch = "wasm32")]
    {
        items.iter().map(work).collect()
    }
}

/// Run `a` and `b` side by side (one after the other in a browser, which has no threads here).
fn both(a: impl FnOnce() + Send, b: impl FnOnce()) {
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::scope(|scope| {
        scope.spawn(a);
        b();
    });
    #[cfg(target_arch = "wasm32")]
    {
        a();
        b();
    }
}

/// `out[n] += gain * (input * ir)[n]` for `n < out.len()`, by FFT overlap-add.
pub fn convolve_add(input: &[f32], ir: &[f32], out: &mut [f32], gain: f32) {
    if input.is_empty() || ir.is_empty() {
        return;
    }
    let block = ir.len().next_power_of_two().max(1024);
    let size = block * 2;
    let mut ir_spectrum = vec![(0.0f64, 0.0f64); size];
    for (i, h) in ir.iter().enumerate() {
        ir_spectrum[i].0 = *h as f64;
    }
    let (forward, backward) = (Twiddles::new(size, false), Twiddles::new(size, true));
    fft_with(&mut ir_spectrum, &forward);
    let mut buffer = vec![(0.0f64, 0.0f64); size];
    let mut start = 0;
    while start < input.len() {
        let end = (start + block).min(input.len());
        for v in buffer.iter_mut() {
            *v = (0.0, 0.0);
        }
        for (i, x) in input[start..end].iter().enumerate() {
            buffer[i].0 = *x as f64;
        }
        fft_with(&mut buffer, &forward);
        for (b, h) in buffer.iter_mut().zip(ir_spectrum.iter()) {
            *b = (b.0 * h.0 - b.1 * h.1, b.0 * h.1 + b.1 * h.0);
        }
        fft_with(&mut buffer, &backward);
        for (i, v) in buffer.iter().enumerate() {
            let at = start + i;
            if at >= out.len() {
                break;
            }
            out[at] += gain * v.0 as f32;
        }
        start = end;
    }
}

/// In-place radix-2 FFT of complex (re, im) pairs; `inverse` also divides by n.
pub(crate) fn fft(data: &mut [(f64, f64)], inverse: bool) {
    fft_with(data, &Twiddles::new(data.len(), inverse));
}

/// Every stage's twiddle factors for an `n`-point FFT one way, for transforms of many
/// blocks of one size (they are the same for each).
pub(crate) struct Twiddles {
    n: usize,
    inverse: bool,
    /// Stage by stage: the stage of length `2h` holds `h` factors, from index `h - 1`.
    factors: Vec<(f64, f64)>,
}

impl Twiddles {
    pub(crate) fn new(n: usize, inverse: bool) -> Twiddles {
        let mut factors = Vec::with_capacity(n.saturating_sub(1));
        let mut length = 2;
        while length <= n {
            let angle = 2.0 * std::f64::consts::PI / length as f64 * if inverse { 1.0 } else { -1.0 };
            let (wr, wi) = (angle.cos(), angle.sin());
            let (mut cr, mut ci) = (1.0f64, 0.0f64);
            for _ in 0..length / 2 {
                factors.push((cr, ci));
                let next = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = next;
            }
            length <<= 1;
        }
        Twiddles { n, inverse, factors }
    }
}

/// [`fft`] with its twiddle factors made already (`twiddles` for `data.len()` points).
pub(crate) fn fft_with(data: &mut [(f64, f64)], twiddles: &Twiddles) {
    let n = data.len();
    debug_assert!(n.is_power_of_two());
    assert_eq!(n, twiddles.n, "twiddles for another size");
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            data.swap(i, j);
        }
    }
    let mut length = 2;
    while length <= n {
        let half = length / 2;
        let stage = &twiddles.factors[half - 1..length - 1];
        for chunk in data.chunks_exact_mut(length) {
            let (lo, hi) = chunk.split_at_mut(half);
            for ((a, b), &(cr, ci)) in lo.iter_mut().zip(hi.iter_mut()).zip(stage.iter()) {
                let t = (b.0 * cr - b.1 * ci, b.0 * ci + b.1 * cr);
                let a0 = *a;
                *a = (a0.0 + t.0, a0.1 + t.1);
                *b = (a0.0 - t.0, a0.1 - t.1);
            }
        }
        length <<= 1;
    }
    if twiddles.inverse {
        let scale = 1.0 / n as f64;
        for v in data.iter_mut() {
            v.0 *= scale;
            v.1 *= scale;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_convolution_matches_direct() {
        let input: Vec<f32> = (0..3000).map(|i| ((i * 37 % 101) as f32 - 50.0) / 50.0).collect();
        let ir: Vec<f32> = (0..700).map(|i| (-(i as f32) / 120.0).exp() * if i % 3 == 0 { 1.0 } else { -0.5 }).collect();
        let mut fast = vec![0.0f32; input.len()];
        convolve_add(&input, &ir, &mut fast, 1.0);
        for n in [0usize, 1, 699, 700, 1500, 2999] {
            let direct: f32 = (0..=n.min(ir.len() - 1)).map(|k| input[n - k] * ir[k]).sum();
            assert!((fast[n] - direct).abs() < 1e-3, "{} {} {}", n, fast[n], direct);
        }
    }

    #[test]
    fn test_hall_rings_and_is_wide() {
        let sr = 22_050;
        let mut left = vec![0.0f32; sr as usize * 3];
        let mut right = left.clone();
        left[100] = 1.0;
        right[100] = 1.0;
        hall(&mut left, &mut right, 0.5, sr);
        // Still ringing a second later, quieter than at 100 ms.
        let level = |b: &[f32], t: f64| b[(t * sr as f64) as usize..(t * sr as f64) as usize + 2000].iter().map(|x| x * x).sum::<f32>();
        assert!(level(&left, 1.0) > 0.0 && level(&left, 1.0) < level(&left, 0.1));
        // Left and right differ (a wide hall, not a mono echo).
        let diff: f32 = left.iter().zip(&right).skip(500).map(|(l, r)| (l - r).abs()).sum();
        assert!(diff > 0.1);
    }

    #[test]
    fn test_a_room_recording_with_bad_numbers_still_rings() {
        for bad in [f32::NAN, f32::INFINITY] {
            let mut left: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.37).sin() * (-(i as f32) / 1000.0).exp()).collect();
            left[100] = bad;
            let room = Room { name: "damaged".into(), right: left.clone(), left, sample_rate: 44_100 };
            let (ir_left, ir_right) = room.responses(22_050);
            assert!(ir_left.iter().chain(&ir_right).all(|s| s.is_finite()) && ir_left.iter().any(|s| *s != 0.0));
            let mut left = vec![0.0f32; 22_050];
            let mut right = left.clone();
            left[10] = 1.0;
            room_reverb(&mut left, &mut right, 0.5, &room, 22_050);
            assert!(left.iter().chain(&right).all(|s| s.is_finite()), "{}", bad);
        }
    }
}
