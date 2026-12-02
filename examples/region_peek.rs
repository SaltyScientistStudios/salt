//! Loudness of an audio file over time from a frame offset (for inspecting
//! consolidated sample files): cargo run --release --example region_peek -- <file> <start frame> [seconds]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = std::path::Path::new(&args[1]);
    let start: u64 = args[2].parse().unwrap();
    let seconds: f64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(2.0);
    let (audio, rate) = salt::sampler::read_audio(path, start, Some(start + (seconds * 44_100.0) as u64)).expect("read");
    let step = rate as usize / 20;
    for (k, chunk) in audio.chunks(step).enumerate() {
        let rms = (chunk.iter().map(|x| x * x).sum::<f32>() / chunk.len() as f32).sqrt();
        println!(
            "{:5.2}s {:6.1} dB {}",
            k as f64 * 0.05,
            20.0 * rms.max(1e-9).log10(),
            "#".repeat(((rms.max(1e-9).log10() * 20.0 + 70.0).max(0.0) / 2.0) as usize)
        );
    }
}
