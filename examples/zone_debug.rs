//! Which zone an instrument plays for a key: cargo run --release --example zone_debug -- <instrument> <midi> [velocity]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let sampler = salt::sampler::Sampler::load(std::path::Path::new(&args[1])).expect("loads");
    let midi: i32 = args[2].parse().unwrap();
    let velocity: u8 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(80);
    println!("{} zones", sampler.zones.len());
    for z in sampler.zones.iter().filter(|z| z.lo <= midi && midi <= z.hi) {
        println!(
            "  covers: root {} lo {} hi {} vel {}-{} pitched {} fine {} loop {:?} shape {:?} {:?}",
            z.root, z.lo, z.hi, z.lovel, z.hivel, z.pitched, z.fine_cents, z.looping, z.shape, z.data
        );
    }
    let z = sampler.zone_at(midi, velocity);
    println!("chosen: root {} lo {} hi {} vel {}-{} {:?}", z.root, z.lo, z.hi, z.lovel, z.hivel, z.data);
    let (audio, rate) = z.data.all();
    let raw: Vec<f32> = audio.iter().map(|s| *s as f32 / 32768.0).collect();
    println!("raw zone audio: {} frames at {} Hz, sounds like midi {:.1}", raw.len(), rate, pitch_of(&raw, rate as f64));
    let freq = 440.0 * 2f64.powf((midi as f64 - 69.0) / 12.0);
    let held: f64 = args.get(4).and_then(|v| v.parse().ok()).unwrap_or(1.0);
    let out = sampler.render(freq, held, 1.0, velocity, salt::sampler::Envelope::default(), 44_100);
    println!("rendered midi {}: sounds like midi {:.1}, {:.2}s long", midi, pitch_of(&out, 44_100.0), out.len() as f64 / 44_100.0);
    let levels: Vec<String> = out
        .chunks(22_050)
        .map(|c| format!("{:.0}", 10.0 * (c.iter().map(|v| v * v).sum::<f32>() / c.len() as f32 + 1e-12).log10()))
        .collect();
    println!("level per half second (dB): {}", levels.join(" "));
}

#[allow(dead_code)]
fn pitch_of(x: &[f32], sr: f64) -> f64 {
    let n = 3500.min(x.len() / 2);
    let start = 2205.min(x.len().saturating_sub(n + 2000));
    let seg = &x[start..start + n];
    let e: f32 = seg.iter().map(|v| v * v).sum::<f32>().max(1e-9);
    let (mut best, mut bl) = (f32::MIN, 1usize);
    for lag in (sr / 1200.0) as usize..(sr / 40.0) as usize {
        if start + n + lag >= x.len() {
            break;
        }
        let c: f32 = (0..n).map(|k| seg[k] * x[start + k + lag]).sum::<f32>() / e;
        if c > best {
            best = c;
            bl = lag;
        }
    }
    69.0 + 12.0 * ((sr / bl as f64) / 440.0).log2()
}
