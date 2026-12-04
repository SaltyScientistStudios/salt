//! `snes N`: the sound of the Super Nintendo's sound chip (the S-DSP) on any instrument.
//!
//! Most of what makes SNES music sound the way it does is the chip, not the recordings:
//! - every voice is played at **32 kHz**, so nothing reaches above 16 kHz;
//! - samples are stored as **BRR**: blocks of 16 samples, each a 4-bit step times a
//!   power of two, predicted from the two samples before (one of four filters). That
//!   leaves a gritty, slightly noisy edge, most audible on quiet tails;
//! - the chip reads samples through a **4-point gaussian interpolation**, which rolls off
//!   the highs: the soft, rounded tone.
//!
//! [`process`] runs a rendered note through all three at 32 kHz and brings it back to the
//! output rate. `amount` blends it with the original (1 is the full effect). The audio is
//! made fresh from whatever plays it, so a free (CC0) sample comes out sounding like a
//! cartridge without any game's recordings involved.

/// The chip's output rate.
pub const RATE: u32 = 32_000;

/// The gaussian interpolation's weights at a whole-sample position (the S-DSP's table at
/// offset 0, scaled to sum to 1): a gentle low-pass, about -4 dB at 8 kHz and -11 dB at 16 kHz.
const GAUSSIAN: [f32; 3] = [0.1814, 0.6372, 0.1814];

/// Run a mono buffer at `sample_rate` through the SNES voice path, blended by `amount` (0-1).
pub fn process(input: &[f32], sample_rate: u32, amount: f32) -> Vec<f32> {
    let amount = amount.clamp(0.0, 1.0);
    if amount <= 0.0 || input.is_empty() {
        return input.to_vec();
    }
    // Down to 32 kHz (low-passed first, so nothing above 16 kHz folds back down).
    let filtered = if sample_rate > RATE { low_pass(input, 15_000.0 / sample_rate as f32) } else { input.to_vec() };
    let chip = resample(&filtered, sample_rate, RATE);
    // Stored as BRR, read back through the gaussian interpolation.
    let decoded = brr_round_trip(&chip);
    let smooth = convolve3(&decoded, &GAUSSIAN);
    // Back to the output rate.
    let mut out = resample(&smooth, RATE, sample_rate);
    out.resize(input.len(), 0.0);
    if amount < 1.0 {
        for (o, i) in out.iter_mut().zip(input) {
            *o = *i + (*o - *i) * amount;
        }
    }
    out
}

/// Notes that sound the same before the chip sound the same after it, and game music repeats
/// itself (ostinatos, riffs, drum fills): a render keeps what the chip made of each note and
/// reuses it. Notes are told apart by their length and two independent 64-bit hashes of every
/// sample, so a mix-up would take a 128-bit collision. Up to `CACHE_BYTES` of results are kept.
#[derive(Default)]
pub struct Cache {
    done: std::collections::HashMap<(usize, u32, u32, u64, u64), std::sync::Arc<Vec<f32>>>,
    bytes: usize,
}

const CACHE_BYTES: usize = 256 << 20;

impl Cache {
    /// [`process`], or what it gave for the same note earlier in this render.
    pub fn process(&mut self, input: &[f32], sample_rate: u32, amount: f32) -> std::sync::Arc<Vec<f32>> {
        let key = Self::key(input, sample_rate, amount);
        if let Some(out) = self.done.get(&key) {
            return out.clone();
        }
        let out = std::sync::Arc::new(process(input, sample_rate, amount));
        self.keep(key, &out);
        out
    }

    /// [`Cache::process`] on a cache shared by threads (the chip runs outside the lock; two
    /// threads on the same note make the same result).
    pub fn process_shared(cache: &std::sync::Mutex<Cache>, input: &[f32], sample_rate: u32, amount: f32) -> std::sync::Arc<Vec<f32>> {
        let lock = || cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = Self::key(input, sample_rate, amount);
        if let Some(out) = lock().done.get(&key) {
            return out.clone();
        }
        let out = std::sync::Arc::new(process(input, sample_rate, amount));
        lock().keep(key, &out);
        out
    }

    fn key(input: &[f32], sample_rate: u32, amount: f32) -> (usize, u32, u32, u64, u64) {
        use std::hash::{Hash, Hasher};
        // The samples' bytes in one go (a write per sample costs several times more).
        let bytes: Vec<u8> = input.iter().flat_map(|s| s.to_bits().to_le_bytes()).collect();
        let hash = |seed: u8| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            seed.hash(&mut h);
            h.write(&bytes);
            h.finish()
        };
        (input.len(), sample_rate, amount.to_bits(), hash(0), hash(1))
    }

    fn keep(&mut self, key: (usize, u32, u32, u64, u64), out: &std::sync::Arc<Vec<f32>>) {
        if self.bytes + out.len() * 4 <= CACHE_BYTES && !self.done.contains_key(&key) {
            self.bytes += out.len() * 4;
            self.done.insert(key, out.clone());
        }
    }
}

/// Linear-interpolation resampler (the low-pass before it does the anti-aliasing).
fn resample(data: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to {
        return data.to_vec();
    }
    let step = from as f64 / to as f64;
    let frames = ((data.len().saturating_sub(1)) as f64 / step) as usize + 1;
    (0..frames)
        .map(|i| {
            let position = i as f64 * step;
            let index = position as usize;
            let frac = (position - index as f64) as f32;
            let a = data[index.min(data.len() - 1)];
            let b = data[(index + 1).min(data.len() - 1)];
            a + (b - a) * frac
        })
        .collect()
}

/// A windowed-sinc low-pass at `cutoff` (a fraction of the sample rate), no delay.
fn low_pass(data: &[f32], cutoff: f32) -> Vec<f32> {
    const HALF: isize = 16;
    let taps: Vec<f32> = (-HALF..=HALF)
        .map(|k| {
            let x = k as f32;
            let sinc = if k == 0 { 2.0 * cutoff } else { (2.0 * std::f32::consts::PI * cutoff * x).sin() / (std::f32::consts::PI * x) };
            let window =
                0.42 + 0.5 * (std::f32::consts::PI * x / HALF as f32).cos() + 0.08 * (2.0 * std::f32::consts::PI * x / HALF as f32).cos();
            sinc * window
        })
        .collect();
    let sum: f32 = taps.iter().sum();
    let n = data.len() as isize;
    let edge = |i: isize| {
        let mut acc = 0.0f32;
        for (j, t) in taps.iter().enumerate() {
            let k = i + j as isize - HALF;
            if k >= 0 && k < n {
                acc += data[k as usize] * t;
            }
        }
        acc / sum
    };
    // Away from the ends every tap lands inside the buffer: the same sums, in the same order,
    // without a bounds check per tap (this runs on every sample of every note under `snes`).
    let width = taps.len();
    let mut out = Vec::with_capacity(data.len());
    out.extend((0..HALF.min(n)).map(edge));
    if data.len() >= width {
        out.extend(data.windows(width).map(|w| w.iter().zip(&taps).fold(0.0f32, |acc, (x, t)| acc + x * t) / sum));
    }
    out.extend((out.len() as isize..n).map(edge));
    out
}

fn convolve3(data: &[f32], kernel: &[f32; 3]) -> Vec<f32> {
    let at = |i: isize| if i >= 0 && (i as usize) < data.len() { data[i as usize] } else { 0.0 };
    (0..data.len() as isize).map(|i| kernel[0] * at(i - 1) + kernel[1] * at(i) + kernel[2] * at(i + 1)).collect()
}

/// The prediction each BRR filter makes from the last two decoded samples (as the chip does it).
fn predict(filter: u8, p1: i32, p2: i32) -> i32 {
    match filter {
        0 => 0,
        1 => p1 + ((-p1) >> 4),
        2 => (p1 << 1) + ((-(p1 * 3)) >> 5) - p2 + (p2 >> 4),
        _ => (p1 << 1) + ((-(p1 * 13)) >> 6) - p2 + ((p2 * 3) >> 4),
    }
}

/// Decode one 4-bit step as the chip does: shift it, add the prediction, clamp to 16 bits,
/// keep 15 (the chip stores samples doubled, dropping the lowest bit).
fn decode_step(nibble: i32, shift: u32, filter: u8, p1: i32, p2: i32) -> i32 {
    let base = if shift <= 12 { (nibble << shift) >> 1 } else { (nibble >> 3) << 11 };
    let value = (base + predict(filter, p1, p2)).clamp(-32_768, 32_767);
    // The 15-bit wrap: the chip keeps 15 bits, so it holds a doubled value.
    ((value as i16 as i32) << 1) >> 1
}

/// Encode as BRR (each block of 16 with the filter and shift that fit it best) and decode
/// it again: the sample as the chip would hold it.
fn brr_round_trip(data: &[f32]) -> Vec<f32> {
    let mut out = Vec::with_capacity(data.len());
    let (mut p1, mut p2) = (0i32, 0i32);
    let target: Vec<i32> = data.iter().map(|s| ((s * 16_384.0).round() as i32).clamp(-16_384, 16_383)).collect();
    for block in target.chunks(16) {
        // A block holds at most 16 samples, so each trial encoding fits in an array.
        let mut best: Option<(i64, [i32; 16], i32, i32)> = None;
        for filter in 0..4u8 {
            // The scale the block needs: steps of 2^(shift-1) up to 7 of them cover its
            // largest difference from the prediction (judged from the last two decoded
            // samples, so only the nearest scales are worth trying).
            let (mut r1, mut r2, mut largest) = (p1, p2, 0i32);
            for &want in block {
                largest = largest.max((want - predict(filter, r1, r2)).abs());
                r2 = r1;
                r1 = want;
            }
            let mut needed = 0u32;
            while needed < 12 && 7 * ((1i32 << needed) >> 1).max(1) < largest {
                needed += 1;
            }
            for shift in needed.saturating_sub(1)..=(needed + 1).min(12) {
                let (mut q1, mut q2) = (p1, p2);
                let mut error = 0i64;
                let mut decoded = [0i32; 16];
                for (slot, &want) in decoded.iter_mut().zip(block) {
                    let predicted = predict(filter, q1, q2);
                    // The step that lands nearest the wanted value.
                    let scale = (1i32 << shift) >> 1;
                    let difference = want - predicted;
                    let nibble = if scale == 0 {
                        (difference * 2).clamp(-8, 7)
                    } else {
                        // Rounded to the nearest step. `scale` is a power of two, so the division
                        // (which rounds toward zero) is a shift of the magnitude.
                        let x = difference + difference.signum() * (scale >> 1);
                        let steps = if x >= 0 { x >> (shift - 1) } else { -((-x) >> (shift - 1)) };
                        steps.clamp(-8, 7)
                    };
                    let value = decode_step(nibble, shift, filter, q1, q2);
                    let e = (value - want) as i64;
                    error += e * e;
                    *slot = value;
                    q2 = q1;
                    q1 = value;
                }
                if best.as_ref().is_none_or(|b| error < b.0) {
                    best = Some((error, decoded, q1, q2));
                }
            }
        }
        let (_, decoded, q1, q2) = best.expect("a block has a best encoding");
        out.extend(decoded[..block.len()].iter().map(|v| *v as f32 / 16_384.0));
        p1 = q1;
        p2 = q2;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(hz: f32, rate: u32, seconds: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize).map(|i| 0.5 * (2.0 * std::f32::consts::PI * hz * i as f32 / rate as f32).sin()).collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    #[test]
    fn test_brr_keeps_a_tone_close_but_not_exact() {
        let tone = sine(440.0, RATE, 0.2);
        let back = brr_round_trip(&tone);
        assert_eq!(back.len(), tone.len());
        let error: Vec<f32> = tone.iter().zip(&back).map(|(a, b)| a - b).collect();
        let snr = 20.0 * (rms(&tone) / rms(&error).max(1e-9)).log10();
        assert!(snr > 25.0 && snr < 90.0, "BRR is lossy but close: {} dB", snr);
    }

    #[test]
    fn test_the_chip_rolls_off_the_highs() {
        let rate = 48_000;
        let low = process(&sine(500.0, rate, 0.2), rate, 1.0);
        let high = process(&sine(12_000.0, rate, 0.2), rate, 1.0);
        let above = process(&sine(18_000.0, rate, 0.2), rate, 1.0);
        let mid = |x: &[f32]| rms(&x[x.len() / 4..x.len() * 3 / 4]);
        assert!(mid(&low) > 0.3, "{}", mid(&low));
        assert!(mid(&high) < mid(&low) * 0.6, "12 kHz is softened: {} vs {}", mid(&high), mid(&low));
        assert!(mid(&above) < mid(&low) * 0.1, "nothing above 16 kHz: {}", mid(&above));
    }

    #[test]
    fn test_the_cache_gives_what_process_gives_and_reuses_it() {
        let tone = sine(330.0, 44_100, 0.3);
        let mut cache = Cache::default();
        let first = cache.process(&tone, 44_100, 1.0);
        assert_eq!(*first, process(&tone, 44_100, 1.0));
        assert!(std::sync::Arc::ptr_eq(&first, &cache.process(&tone, 44_100, 1.0)), "a repeated note is reused");
        let other = cache.process(&sine(331.0, 44_100, 0.3), 44_100, 1.0);
        assert!(!std::sync::Arc::ptr_eq(&first, &other), "a different note is not");
        assert_eq!(*cache.process(&tone, 44_100, 0.5), process(&tone, 44_100, 0.5), "the amount is part of the key");
    }

    #[test]
    fn test_the_low_pass_handles_short_buffers() {
        for len in [0, 1, 5, 16, 32, 33, 34, 100] {
            let x: Vec<f32> = (0..len).map(|i| (i as f32 * 0.37).sin()).collect();
            assert_eq!(low_pass(&x, 0.3).len(), len);
        }
    }

    #[test]
    fn test_amount_blends_and_keeps_the_length() {
        let tone = sine(440.0, 44_100, 0.1);
        assert_eq!(process(&tone, 44_100, 0.0), tone);
        let half = process(&tone, 44_100, 0.5);
        assert_eq!(half.len(), tone.len());
    }
}
