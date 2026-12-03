//! How hard the live player works: compiles each song, plays it block by block as a game's
//! audio thread would, and reports the share of real time it needs and its slowest block.
//!   cargo run --release --example realtime_bench -- examples/songs/*.slt
//! `--blocks N` sets the block size (default 512 frames at 48 kHz, about 10.7 ms).
use salt::realtime::{Levels, Performance};
use std::time::Instant;

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut block = 512usize;
    if let Some(i) = args.iter().position(|a| a == "--blocks") {
        block = args[i + 1].parse().expect("--blocks N");
        args.drain(i..i + 2);
    }
    let rate = 48_000u32;
    println!("{:<28} {:>7} {:>9} {:>8} {:>9} {:>9}", "song", "audio s", "setup ms", "% of rt", "worst ms", "budget ms");
    for path in &args {
        let source = std::fs::read_to_string(path).expect("read song");
        let dir = std::path::Path::new(path).parent().map(|p| p.to_path_buf());
        let compiled = salt::driver::compile(&source, dir, false);
        if !compiled.ok() {
            eprintln!("{}: {}", path, compiled.errors.join("\n"));
            continue;
        }
        let setup = Instant::now();
        let levels = Levels::measure(&compiled.song, rate, true);
        let mut performance = Performance::new(&compiled.song, rate, levels, true);
        let setup_ms = setup.elapsed().as_secs_f64() * 1000.0;
        // One pass of the song (and the start of the next, where a loop wraps).
        let frames = ((performance.seconds() + 2.0) * rate as f64) as usize;
        let (mut left, mut right) = (vec![0.0f32; block], vec![0.0f32; block]);
        let mut worst = 0.0f64;
        let start = Instant::now();
        let mut done = 0;
        let mut slow = Vec::new();
        let budget = block as f64 / rate as f64;
        while done < frames {
            let t = Instant::now();
            performance.next_block(&mut left, &mut right);
            let took = t.elapsed().as_secs_f64();
            worst = worst.max(took);
            if took > budget / 2.0 {
                slow.push((done as f64 / rate as f64, took * 1000.0));
            }
            done += block;
        }
        let used = start.elapsed().as_secs_f64();
        let audio = done as f64 / rate as f64;
        let name = std::path::Path::new(path).file_stem().unwrap().to_string_lossy().into_owned();
        println!(
            "{:<28} {:>7.1} {:>9.0} {:>7.2}% {:>9.3} {:>9.2}",
            name,
            audio,
            setup_ms,
            100.0 * used / audio,
            worst * 1000.0,
            block as f64 / rate as f64 * 1000.0
        );
        // Blocks that took more than half their time: where a game could stutter.
        if std::env::var_os("SALT_BENCH_SLOW").is_some() {
            for (at, ms) in &slow {
                println!("    slow block at {:>6.2} s: {:.2} ms", at, ms);
            }
        } else if !slow.is_empty() {
            println!("    {} blocks over half the budget (SALT_BENCH_SLOW=1 lists them)", slow.len());
        }
    }
}
