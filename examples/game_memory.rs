//! How much memory the game player holds: loads songs, renders them, plays a bit.
//!   cargo run --release --no-default-features --example game_memory -- songs/r4_great_hall_theme.slt ...
use salt::game::{GameMusic, When};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

struct Counting;
static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(l);
        if !p.is_null() {
            PEAK.fetch_max(NOW.fetch_add(l.size(), Relaxed) + l.size(), Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l);
        NOW.fetch_sub(l.size(), Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let q = System.realloc(p, l, n);
        if !q.is_null() {
            if n > l.size() {
                PEAK.fetch_max(NOW.fetch_add(n - l.size(), Relaxed) + n - l.size(), Relaxed);
            } else {
                NOW.fetch_sub(l.size() - n, Relaxed);
            }
        }
        q
    }
}
#[global_allocator]
static A: Counting = Counting;

fn mb(b: usize) -> f64 {
    b as f64 / 1_048_576.0
}

fn main() {
    let music = GameMusic::new(48_000);
    let args: Vec<String> = std::env::args().skip(1).collect();
    // --stream: export each song first (as a game would ship it), then stream it from disk.
    let stream = args.iter().any(|a| a == "--stream");
    let mut names = Vec::new();
    for path in args.iter().filter(|a| !a.starts_with("--")) {
        let name = std::path::Path::new(&path).file_stem().unwrap().to_string_lossy().to_string();
        let info = if stream {
            let dir = std::env::temp_dir().join(format!("salt_game_memory_{}", name));
            let source = std::fs::read_to_string(path).unwrap();
            let compiled =
                salt::driver::compile_with(&source, std::path::Path::new(path).parent().map(|p| p.to_path_buf()), false, None, true);
            salt::game::export_song(&compiled.song, 48_000, &dir).unwrap();
            drop(compiled);
            salt::sampler::release_unused();
            NOW.load(Relaxed);
            PEAK.swap(NOW.load(Relaxed), Relaxed);
            let clock = Instant::now();
            let info = music.load_streamed(&name, &dir).expect("exported song loads");
            println!("{:<28} streamed, ready in {:.3}s: heap {:.1} MB", name, clock.elapsed().as_secs_f64(), mb(NOW.load(Relaxed)));
            names.push(name);
            let _ = info;
            continue;
        } else {
            None::<()>
        };
        let _ = info;
        let clock = Instant::now();
        let info = music.load_song_file(&name, path).expect("song loads");
        music.wait_until_ready(&name, Duration::from_secs(120));
        let seconds: f64 = info.sections.iter().map(|s| s.seconds).sum();
        println!(
            "{:<28} {:>5.0}s of sections, ready in {:.2}s: heap {:.1} MB (peak while rendering {:.1} MB)",
            name,
            seconds,
            clock.elapsed().as_secs_f64(),
            mb(NOW.load(Relaxed)),
            mb(PEAK.swap(NOW.load(Relaxed), Relaxed))
        );
        names.push(name);
    }
    music.play(&names[0]).unwrap();
    music.set_intensity(2.0, 1.0);
    let mut buffer = vec![0.0f32; 512 * 2];
    let clock = Instant::now();
    for block in 0..(48_000 * 60 / 512) {
        if block == 2000 {
            let _ = music.go_to(&format!("{}/{}", names[0], music.song_info(&names[0]).unwrap().order[1]), When::NextBar, 0.0);
        }
        music.fill(&mut buffer, 2);
        if stream {
            // Real time would be 10.7 ms per block; this runs ~5x faster than that.
            std::thread::sleep(Duration::from_micros(2000));
        }
    }
    println!(
        "played 60 s (48 kHz stereo) in {:.1} ms; heap {:.1} MB, peak while playing {:.1} MB, underruns {}",
        clock.elapsed().as_secs_f64() * 1000.0,
        mb(NOW.load(Relaxed)),
        mb(PEAK.load(Relaxed)),
        music.underruns()
    );
}
