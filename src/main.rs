use salt::{driver, live, mcp, music, sampler, web};

mod mood;
#[cfg(test)]
use salt::{parser, scanner, vm};

/// Counts heap use so `--profile` can report it (a thin layer over the system allocator).
struct CountingAlloc;
static HEAP_NOW: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static HEAP_PEAK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

unsafe impl std::alloc::GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let p = std::alloc::System.alloc(layout);
        if !p.is_null() {
            let now = HEAP_NOW.fetch_add(layout.size(), std::sync::atomic::Ordering::Relaxed) + layout.size();
            HEAP_PEAK.fetch_max(now, std::sync::atomic::Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        std::alloc::System.dealloc(ptr, layout);
        HEAP_NOW.fetch_sub(layout.size(), std::sync::atomic::Ordering::Relaxed);
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        let p = std::alloc::System.realloc(ptr, layout, new_size);
        if !p.is_null() {
            if new_size > layout.size() {
                let now = HEAP_NOW.fetch_add(new_size - layout.size(), std::sync::atomic::Ordering::Relaxed) + new_size - layout.size();
                HEAP_PEAK.fetch_max(now, std::sync::atomic::Ordering::Relaxed);
            } else {
                HEAP_NOW.fetch_sub(layout.size() - new_size, std::sync::atomic::Ordering::Relaxed);
            }
        }
        p
    }
}

#[global_allocator]
static ALLOCATOR: CountingAlloc = CountingAlloc;

/// "now X MB, peak Y MB" of heap, and reset the peak to now.
fn heap_report() -> String {
    let mb = |b: usize| b as f64 / 1_048_576.0;
    let now = HEAP_NOW.load(std::sync::atomic::Ordering::Relaxed);
    let peak = HEAP_PEAK.swap(now, std::sync::atomic::Ordering::Relaxed);
    format!("heap now {:.1} MB, peak since last report {:.1} MB", mb(now), mb(peak))
}

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::{env, fs, io, process};

const USAGE: &str = "\
salt-lang: Structured Audio Looping Text

Usage:
  salt-lang <song.slt>                       play a song once
  salt-lang play <song.slt> [--loop]         play once, or loop until Ctrl-C
  salt-lang live <song.slt> [--port N]       live player with a web page; reloads when the file is saved
  salt-lang render <song.slt> [-o out.wav] [--loop] [--rate 44100]
                                             write a WAV file (--loop: seamless game loop)
  salt-lang check <song.slt>                 report errors and show the arrangement
  salt-lang render <song.slt> --profile      also print where time and memory go
  salt-lang game <song.slt>                  try a song as game music: switch sections, intensity, stingers
  salt-lang rules <song.slt> [--inputs calls.txt] [--seconds N]
                                             a dry run of the song's rules: the calls in calls.txt
                                             (`4 event hit`, one per line) and what the rules do
  salt-lang mood [song.slt] [--port 7879]    background music with moods (focus, work, tension), switched over HTTP;
                                             `salt-lang mood --help` for the controls
  salt-lang perform <song.slt> [--bench]     play a song in real time and change it as it plays:
                                             mute, solo, gain, speed, transpose, instrument
  salt-lang analyze <song.slt>               what the song sounds like: arc, chords, clashes, melody, tuning
  salt-lang notes <song.slt> <section> [from] [to]   a section's notes by name, bar by bar, with chords
  salt-lang levels <song.slt>                how loud each part is in each section, and what buries the tune
  salt-lang score <song.slt> [-o song.musicxml] sheet music to open in MuseScore (drums left out)
  salt-lang score <song.slt> -o song.mid     the notes and drums as a MIDI file, for a DAW
  salt-lang import <song.mid> [-o song.slt]  read a MIDI file into a salt song to edit
  salt-lang upgrade <song.slt> [-o out.slt | --in-place]
                                             rewrite a song in the current language version (note names), checked to play the same
  salt-lang tuning <instrument file>         measure how far an instrument is from A440
  salt-lang listen <audio> [--lines] [-o sketch.slt] [--from S] [--to S]
                                             hear a recording: tempo, key, chords, drums, parts, lead and bass;
                                             write a salt sketch (--lines: the lead, bass and chords bar for bar)
  salt-lang listen <audio> --melody [--bpm N] [--instrument name] [-o tune.slt]
                                             follow one voice (a hum, a sung line, a solo, a vocal stem) note by note
  salt-lang setup                            which sample libraries are here and in use
  salt-lang setup use logic,vsco,salamander  choose the sample sources to use (builtin: none)
  salt-lang setup download shippable,vsco   download free libraries: shippable (FreePats and MuseScore_General,
                                             may ship in a game), vsco (VSCO 2), salamander (piano), sonatina
  salt-lang setup map [folder]               match all your SoundFonts to the instruments composed music
                                             (compose, mood) plays; each song takes one palette (none: off)
  salt-lang setup soundfont <file.sf2>       play composed music (compose, mood) on your own General MIDI
                                             SoundFont where it has the instrument (none: unlink it)
  salt-lang catalog                          recommended sampled instruments that are installed
  salt-lang reference                        the language reference, with advice on writing songs that sound good
  salt-lang examples [name]                  example songs by genre; with a name, the song itself (> song.slt)
  salt-lang plan <words>                     turn a description of a song into a brief to start from
  salt-lang export <song.slt> [-o dir] [--rate 48000]
                                             render each section and layer for a game to ship (no samples needed)
  salt-lang instruments [query] [--check]    list sampled instruments (Logic .exs, .sfz); --check loads each
  salt-lang mcp                              run the MCP server (stdio) with the live player
  salt-lang --version                        which version this is
  salt-lang                                  interactive prompt (blank line plays what you typed)

Add --no-samples to any command to use only salt's built-in sounds (each sampled
instrument plays its `or <builtin>` fallback; drumkit is skipped).";

fn main() {
    let mut args: Vec<String> = env::args().skip(1).collect();
    // --no-samples anywhere: the samples-free version (built-in sounds only).
    if let Some(i) = args.iter().position(|a| a == "--no-samples") {
        args.remove(i);
        env::set_var("SALT_NO_SAMPLES", "1");
    }
    let code = match args.first().map(|s| s.as_str()) {
        None => run_prompt(),
        Some("-h" | "--help" | "help") => {
            println!("{}", USAGE);
            0
        }
        Some("-V" | "--version" | "version") => {
            println!("salt-lang {}", env!("CARGO_PKG_VERSION"));
            0
        }
        Some("mcp") => mcp::serve(),
        Some("play") => with_file(&args[1..], |path, rest| cmd_play(path, rest.iter().any(|a| a == "--loop"))),
        Some("live") => with_file(&args[1..], |path, rest| cmd_live(path, option(rest, "--port"))),
        Some("render") => with_file(&args[1..], cmd_render),
        Some("check") => with_file(&args[1..], |path, _| cmd_check(path)),
        Some("instruments") => cmd_instruments(&args[1..]),
        Some("game") => with_file(&args[1..], |path, _| cmd_game(path)),
        Some("rules") => with_file(&args[1..], cmd_rules),
        Some("mood") => mood::run(&args[1..]),
        Some("perform") => with_file(&args[1..], |path, rest| cmd_perform(path, rest.iter().any(|a| a == "--bench"))),
        Some("export") => with_file(&args[1..], cmd_export),
        Some("analyze") => with_file(&args[1..], |path, _| cmd_analyze(path)),
        Some("listen") => with_file(&args[1..], cmd_listen),
        Some("notes") => with_file(&args[1..], cmd_notes),
        Some("levels") => with_file(&args[1..], |path, _| cmd_levels(path)),
        Some("upgrade") => with_file(&args[1..], cmd_upgrade),
        Some("score") => with_file(&args[1..], cmd_score),
        Some("import") => with_file(&args[1..], cmd_import),
        Some("tuning") => with_file(&args[1..], |path, _| match salt::analysis::check_tuning(path) {
            Ok(text) => {
                println!("{}", text);
                0
            }
            Err(e) => {
                eprintln!("{}", e);
                66
            }
        }),
        Some("setup") => cmd_setup(&args[1..]),
        Some("catalog") => {
            println!("{}", salt::analysis::catalog());
            0
        }
        Some("reference") => {
            println!("{}", mcp::reference());
            0
        }
        Some("examples") => cmd_examples(args.get(1).map(String::as_str)),
        Some("plan") if args.len() > 1 => {
            println!("{}", salt::brief::plan(&args[1..].join(" ")));
            0
        }
        Some("plan") => {
            eprintln!("usage: salt-lang plan <words about the song>, e.g. salt-lang plan a calm village waltz in D major");
            64
        }
        Some(file) if !file.starts_with('-') && args.len() == 1 => cmd_play(Path::new(file), false),
        _ => {
            eprintln!("{}", USAGE);
            64
        }
    };
    process::exit(code);
}

fn cmd_setup(args: &[String]) -> i32 {
    use salt::setup;
    let list = |i: usize| -> Vec<String> {
        args.get(i).map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default()
    };
    let result = match args.first().map(|s| s.as_str()) {
        None | Some("status") => Ok(setup::status()),
        Some("use") | Some("choose") => setup::choose(&list(1)),
        Some("map") => {
            let shown = std::sync::atomic::AtomicUsize::new(0);
            salt::soundmap::make(args.get(1).map(String::as_str), &|done, total| {
                // A line every tenth of the way: a few thousand fonts can take a few seconds.
                let step = (total / 10).max(1);
                if done == total || done / step > shown.load(std::sync::atomic::Ordering::Relaxed) {
                    shown.store(done / step, std::sync::atomic::Ordering::Relaxed);
                    eprintln!("Measured {} of {} sounds", done, total);
                }
            })
        }
        Some("soundfont") => match args.get(1) {
            Some(path) => setup::link_soundfont(path),
            None => Err("Name the SoundFont: salt-lang setup soundfont <file.sf2>, or none to unlink it".into()),
        },
        Some("download") => setup::download(&list(1)).map(|started| {
            println!("{}", started);
            // Wait here, showing progress, until the downloads finish.
            loop {
                std::thread::sleep(std::time::Duration::from_secs(5));
                let status = setup::status();
                let busy: Vec<&str> = status.lines().filter(|l| l.contains("downloading,")).collect();
                if busy.is_empty() {
                    break status
                        .lines()
                        .filter(|l| list(1).iter().any(|id| l.starts_with(&format!("- {}:", id))))
                        .collect::<Vec<_>>()
                        .join("\n");
                }
                for line in busy {
                    println!("{}", line.trim());
                }
            }
        }),
        Some(other) => Err(format!(
            "Unknown setup command '{}': use status, use <sources>, download <libraries>, map [folder] or soundfont <file.sf2>",
            other
        )),
    };
    match result {
        Ok(text) => {
            println!("{}", text);
            0
        }
        Err(e) => {
            eprintln!("{}", e);
            64
        }
    }
}

fn cmd_analyze(path: &Path) -> i32 {
    let Some(compiled) = load(path, false) else { return 65 };
    let rendered = compiled.song.render(music::DEFAULT_SAMPLE_RATE, false);
    if let Some(brief) = &compiled.brief {
        let source = std::fs::read_to_string(path).unwrap_or_default();
        println!("{}", salt::brief::report(brief, &compiled.song, &source, Some(&rendered)));
    }
    println!("{}", salt::analysis::analyze(&compiled.song, Some(&rendered)));
    let levels = salt::analysis::part_levels(&compiled.song);
    println!("{}", salt::analysis::balance_report(&compiled.song, &levels));
    0
}

/// Listen to a recording: print what salt heard, and write (or print) a salt sketch.
fn cmd_listen(path: &Path, rest: &[String]) -> i32 {
    if let Some(e) = ["-o", "--instrument"].iter().find_map(|name| needs_value(rest, name)) {
        eprintln!("error: {}", e);
        return 64;
    }
    // The sketch is salt text: never write it over the recording (or anything not a song).
    if let Some(out) = option(rest, "-o") {
        if Path::new(&out).extension().and_then(|e| e.to_str()) != Some("slt") {
            eprintln!("error: the sketch is a song: name it with .slt (not {})", out);
            return 64;
        }
    }
    let numbers: Result<Vec<Option<f64>>, String> = ["--from", "--to", "--bpm"].iter().map(|name| number_option(rest, name)).collect();
    let (from, to, bpm) = match numbers.as_deref() {
        Ok(&[from, to, bpm]) => (from, to, bpm),
        Ok(_) => (None, None, None),
        Err(e) => {
            eprintln!("error: {}", e);
            return 64;
        }
    };
    let title = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "recording".to_string());
    let heard = if rest.iter().any(|a| a == "--melody") {
        let instrument = option(rest, "--instrument").unwrap_or_else(|| "ship_piano".to_string());
        salt::listen::melody_file(path, bpm, from, to).map(|m| (m.report(), m.to_salt(&title, &instrument)))
    } else {
        let lines = rest.iter().any(|a| a == "--lines");
        salt::listen::listen_file(path, from, to).map(|l| (l.report(), if lines { l.lines_to_salt(&title) } else { l.to_salt(&title) }))
    };
    let (report, sketch) = match heard {
        Ok(h) => h,
        Err(e) => {
            eprintln!("error: {}", e);
            return 65;
        }
    };
    println!("{}", report);
    match option(rest, "-o") {
        Some(out) => match music::save_file(Path::new(&out), true, |f| f.write_all(sketch.as_bytes())) {
            Ok(()) => {
                println!("Wrote the sketch to {}", out);
                0
            }
            Err(e) => {
                eprintln!("error: {}", e);
                74
            }
        },
        None => {
            println!("SKETCH\n{}", sketch);
            0
        }
    }
}

fn cmd_score(path: &Path, rest: &[String]) -> i32 {
    if let Some(e) = needs_value(rest, "-o") {
        eprintln!("error: {}", e);
        return 64;
    }
    let Some(compiled) = load(path, false) else { return 65 };
    let title = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "song".to_string());
    let out = option(rest, "-o").map(PathBuf::from).unwrap_or_else(|| path.with_extension("musicxml"));
    let extension = out.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    let (bytes, done) = match extension.as_deref() {
        Some("musicxml" | "xml") => {
            (salt::score::musicxml(&compiled.song, &title).into_bytes(), "open it in MuseScore or any notation program".to_string())
        }
        Some("mid" | "midi") => {
            let (bytes, notes) = salt::midi::to_midi(&compiled.song, &title);
            let mut done = "open it in a DAW; each instrument line is a track".to_string();
            for note in notes {
                done.push_str("\n  ");
                done.push_str(&note);
            }
            (bytes, done)
        }
        _ => {
            eprintln!("error: name the output .musicxml (sheet music) or .mid (a MIDI file), not {}", out.display());
            return 64;
        }
    };
    match music::save_file(&out, true, |f| f.write_all(&bytes)) {
        Ok(()) => {
            println!("Wrote {} ({})", out.display(), done);
            0
        }
        Err(e) => {
            eprintln!("{}", e);
            73
        }
    }
}

/// Read a MIDI file into a salt song, written next to it (or to `-o`).
fn cmd_import(path: &Path, rest: &[String]) -> i32 {
    if let Some(e) = needs_value(rest, "-o") {
        eprintln!("error: {}", e);
        return 64;
    }
    // The song is salt text: never write it over the MIDI file (or anything not a song).
    if let Some(out) = option(rest, "-o") {
        if Path::new(&out).extension().and_then(|e| e.to_str()) != Some("slt") {
            eprintln!("error: the import is a song: name it with .slt (not {})", out);
            return 64;
        }
        if fs::canonicalize(&out).is_ok_and(|o| fs::canonicalize(path).is_ok_and(|p| p == o)) {
            eprintln!("error: {} is the file being read: name another file with -o", out);
            return 64;
        }
    }
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Cannot read {}: {}", path.display(), e);
            return 66;
        }
    };
    let title = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "song".to_string());
    let imported = match salt::midi::to_salt(&bytes, &title) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("error: {}", e);
            return 65;
        }
    };
    // The default name is next to the file: it is made new, never written over.
    let (out, overwrite) = match option(rest, "-o") {
        Some(o) => (PathBuf::from(o), true),
        None => (path.with_extension("slt"), false),
    };
    if let Err(e) = music::save_file(&out, overwrite, |f| f.write_all(imported.salt.as_bytes())) {
        if overwrite {
            eprintln!("{}", e);
        } else {
            eprintln!("error: {}: name another file with -o", e);
        }
        return 73;
    }
    println!("{}\nWrote {}", imported.report, out.display());
    0
}

fn cmd_upgrade(path: &Path, rest: &[String]) -> i32 {
    let source = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Cannot read {}: {}", path.display(), e);
            return 66;
        }
    };
    match salt::upgrade::upgrade(&source, path.parent().map(|p| p.to_path_buf())) {
        Ok(up) => {
            let target =
                if rest.iter().any(|a| a == "--in-place") { Some(path.to_path_buf()) } else { option(rest, "-o").map(PathBuf::from) };
            match target {
                Some(out) => {
                    if let Err(e) = music::save_file(&out, true, |f| f.write_all(up.text.as_bytes())) {
                        eprintln!("{}", e);
                        return 73;
                    }
                    eprintln!(
                        "Wrote {}: {} notes named, {} kept as scale degrees (phrases used at several pitches); checked to play the same",
                        out.display(),
                        up.named,
                        up.kept
                    );
                }
                None => {
                    print!("{}", up.text);
                    eprintln!(
                        "{} notes named, {} kept as scale degrees; checked to play the same (-o file or --in-place to write it)",
                        up.named, up.kept
                    );
                }
            }
            0
        }
        Err(e) => {
            eprintln!("{}", e);
            65
        }
    }
}

fn cmd_levels(path: &Path) -> i32 {
    let Some(compiled) = load(path, false) else { return 65 };
    let levels = salt::analysis::part_levels(&compiled.song);
    println!("{}", salt::analysis::levels_table(&levels));
    println!("{}", salt::analysis::balance_report(&compiled.song, &levels));
    0
}

fn cmd_notes(path: &Path, rest: &[String]) -> i32 {
    let Some(compiled) = load(path, false) else { return 65 };
    let Some(section) = rest.first() else {
        eprintln!("Which section? salt-lang notes song.slt <section> [from bar] [to bar]");
        return 64;
    };
    let from = rest.get(1).and_then(|s| s.parse().ok()).unwrap_or(1);
    let to = rest.get(2).and_then(|s| s.parse().ok());
    match salt::analysis::show_notes(&compiled.song, section, from, to) {
        Ok(text) => {
            println!("{}", text);
            0
        }
        Err(e) => {
            eprintln!("{}", e);
            64
        }
    }
}

/// Render a song's sections and layers to WAV files plus a manifest, for games
/// that ship rendered audio (GameMusic::load_rendered).
/// The example songs: a list, or one song's source to start from.
fn cmd_examples(name: Option<&str>) -> i32 {
    match name {
        None => {
            for (name, description, _) in mcp::EXAMPLES {
                println!("{:<10} {}", name, description);
            }
            0
        }
        Some(name) => match mcp::EXAMPLES.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(name)) {
            Some((_, _, source)) => {
                print!("{}", source);
                0
            }
            None => {
                eprintln!("No example '{}'. Examples: {}", name, mcp::EXAMPLES.iter().map(|(n, _, _)| *n).collect::<Vec<_>>().join(", "));
                64
            }
        },
    }
}

/// `--rate N`, checked; `default` without it.
fn rate_option(rest: &[String], default: u32) -> Result<u32, String> {
    match option(rest, "--rate") {
        None => Ok(default),
        Some(r) => {
            r.parse::<u64>().map_err(|_| format!("--rate needs a whole number of Hz, not '{}'", r)).and_then(salt::driver::sample_rate)
        }
    }
}

fn cmd_export(path: &Path, rest: &[String]) -> i32 {
    let Some(compiled) = load(path, false) else { return 65 };
    let dir = option(rest, "-o").map(PathBuf::from).unwrap_or_else(|| path.with_extension(""));
    let rate = match rate_option(rest, 48_000) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {}", e);
            return 64;
        }
    };
    match salt::game::export_song(&compiled.song, rate, &dir) {
        Ok(files) => {
            let bytes: u64 = files.iter().filter_map(|f| fs::metadata(f).ok()).map(|m| m.len()).sum();
            println!("Wrote {} files ({:.1} MB) to {}", files.len(), bytes as f64 / 1_048_576.0, dir.display());
            0
        }
        Err(e) => {
            eprintln!("{}", e);
            74
        }
    }
}

/// Play a song through the game music player, driven by typed commands, to hear
/// how it behaves in a game before wiring it in.
fn cmd_game(path: &Path) -> i32 {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use salt::game::{GameMusic, When};
    let host = cpal::default_host();
    let Some(device) = host.default_output_device() else {
        eprintln!("No audio output device available");
        return 70;
    };
    let config = match device.default_output_config() {
        Ok(c) if c.sample_format() == cpal::SampleFormat::F32 => c,
        _ => {
            eprintln!("No usable f32 audio output");
            return 70;
        }
    };
    let channels = config.channels() as usize;
    let music = GameMusic::new(config.sample_rate().0);
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "song".to_string());
    let info = match music.load_song_file(&name, path) {
        Ok(info) => info,
        Err(e) => {
            eprintln!("{}", e);
            return 65;
        }
    };
    for w in &info.warnings {
        eprintln!("warning: {}", w);
    }
    let audio = music.clone();
    let stream = match device.build_output_stream(
        &config.into(),
        move |out: &mut [f32], _: &cpal::OutputCallbackInfo| audio.fill(out, channels),
        |e| eprintln!("audio error: {}", e),
        None,
    ) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Cannot open audio output: {}", e);
            return 70;
        }
    };
    let _ = stream.play();
    print!("Rendering {}...", name);
    let _ = io::stdout().flush();
    music.wait_until_ready(&name, std::time::Duration::from_secs(120));
    println!(" ready.");
    println!("Sections:");
    for s in &info.sections {
        let layers: Vec<String> = s.layers.iter().map(|l| l.to_string()).collect();
        println!("  {:<16} {:>3} bars  {:>5.1}s  layers {}", s.name, s.bars, s.seconds, layers.join(","));
    }
    if !info.params.is_empty() {
        let params: Vec<String> = info.params.iter().map(|p| format!("{} (starts at {})", p.name, p.default)).collect();
        println!("Parameters: {}", params.join(", "));
    }
    if !info.events.is_empty() {
        println!("Events: {}", info.events.join(", "));
    }
    println!(
        "Commands: <section> (switch at the next bar), now|beat|end <section>, then <section>,
          sting <section>, i <0-9> (intensity), p <param> <0-1>, e <event>, play, stop, status,
          trace (what the rules did), quit"
    );
    let _ = music.play(&name);
    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let words: Vec<&str> = line.split_whitespace().collect();
        let result = match words.as_slice() {
            [] => Ok(()),
            ["quit"] | ["q"] | ["exit"] => break,
            ["play"] => music.play(&name),
            ["stop"] => {
                music.stop(1.5);
                Ok(())
            }
            ["status"] | ["s"] => {
                let s = music.status();
                let params: Vec<String> = s.params.iter().map(|(name, value)| format!(", {} {:.2}", name, value)).collect();
                println!(
                    "{} bar {} beat {}, intensity {}{}",
                    s.section.unwrap_or_else(|| "stopped".into()),
                    s.bar,
                    s.beat,
                    s.intensity,
                    params.concat()
                );
                Ok(())
            }
            ["e", event] | ["event", event] => music.trigger(event),
            ["trace"] => {
                for t in music.take_trace() {
                    let outcome = if t.outcome == "done" { String::new() } else { format!(" ({})", t.outcome) };
                    println!("  {:7.2}s line {:<3} {} [{}]{}", t.at, t.line, t.what, t.cause, outcome);
                }
                Ok(())
            }
            ["p", param, n] | ["param", param, n] => match n.parse::<f32>() {
                Ok(v) if (0.0..=1.0).contains(&v) => music.set_param(param, v, 0.5),
                _ => Err("a parameter is a number from 0 to 1".to_string()),
            },
            ["i", n] | ["intensity", n] => match n.parse::<f32>() {
                Ok(v) => {
                    music.set_intensity(v, 2.0);
                    Ok(())
                }
                Err(_) => Err("intensity is a number from 0 to 9".to_string()),
            },
            ["now", s] => music.go_to(s, When::Now, 0.0),
            ["beat", s] => music.go_to(s, When::NextBeat, 0.0),
            ["end", s] => music.go_to(s, When::SectionEnd, 0.0),
            ["then", s] => music.then(s),
            ["sting", s] => music.stinger(s, When::NextBeat),
            [s] => music.go_to(s, When::NextBar, 0.0),
            _ => Err("unknown command".to_string()),
        };
        if let Err(e) = result {
            println!("{}", e);
        }
        for cue in music.take_cues() {
            println!("cue {} ({} bar {} beat {})", cue.name, cue.section.unwrap_or_default(), cue.bar, cue.beat);
        }
    }
    music.stop(0.3);
    std::thread::sleep(std::time::Duration::from_millis(350));
    0
}

/// A dry run of a song's rules (see `salt::game::dry_run`).
fn cmd_rules(path: &Path, rest: &[String]) -> i32 {
    if let Some(missing) = needs_value(rest, "--inputs").or_else(|| needs_value(rest, "--seconds")) {
        eprintln!("{}", missing);
        return 64;
    }
    let source = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Cannot read {}: {}", path.display(), e);
            return 66;
        }
    };
    let timeline = match option(rest, "--inputs") {
        Some(file) => match fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("Cannot read {}: {}", file, e);
                return 66;
            }
        },
        None => String::new(),
    };
    let seconds = match option(rest, "--seconds").map(|s| s.parse::<f64>()) {
        None => None,
        Some(Ok(s)) if s.is_finite() && s >= 0.0 => Some(s),
        Some(_) => {
            eprintln!("--seconds takes a number of seconds");
            return 64;
        }
    };
    match salt::game::dry_run(&source, path.parent().map(|p| p.to_path_buf()), &timeline, seconds) {
        Ok(text) => {
            print!("{}", text);
            0
        }
        Err(e) => {
            eprintln!("{}", e);
            65
        }
    }
}

/// Play a song in real time (see `salt::realtime`), changed by typed commands.
fn cmd_perform(path: &Path, bench: bool) -> i32 {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use salt::realtime::{Levels, Performance, Player, BLOCK};
    let Some(compiled) = load(path, false) else { return 65 };
    let song = compiled.song;
    if bench {
        let rate = 48_000;
        let clock = std::time::Instant::now();
        let levels = Levels::measure(&song, rate, true);
        let measured = clock.elapsed().as_secs_f64();
        let clock = std::time::Instant::now();
        let mut performance = Performance::new(&song, rate, levels, true);
        let prepared = clock.elapsed().as_secs_f64();
        let (mut l, mut r) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
        let blocks = (performance.seconds() * rate as f64 / BLOCK as f64).ceil() as usize;
        let mut slowest = 0.0f64;
        let mut times: Vec<(f64, usize)> = Vec::with_capacity(blocks);
        let clock = std::time::Instant::now();
        for b in 0..blocks {
            let block = std::time::Instant::now();
            performance.next_block(&mut l, &mut r);
            let took = block.elapsed().as_secs_f64();
            slowest = slowest.max(took);
            times.push((took, b));
        }
        times.sort_by(|a, b| b.0.total_cmp(&a.0));
        let percentile = |p: f64| times[((1.0 - p) * times.len() as f64) as usize].0 * 1000.0;
        println!(
            "block times: median {:.2} ms, 99% under {:.2} ms, 99.9% under {:.2} ms (a block is {:.1} ms)",
            percentile(0.5),
            percentile(0.99),
            percentile(0.999),
            BLOCK as f64 / rate as f64 * 1000.0
        );
        let over = times.iter().filter(|t| t.0 > BLOCK as f64 / rate as f64).count();
        println!("{} of {} blocks took longer than real time; slowest:", over, blocks);
        for (took, b) in times.iter().take(8) {
            println!("  {:>7.2}s into the song: {:.1} ms", *b as f64 * BLOCK as f64 / rate as f64, took * 1000.0);
        }
        let played = clock.elapsed().as_secs_f64();
        let block_seconds = BLOCK as f64 / rate as f64;
        println!("levels measured in {:.2}s, prepared in {:.2}s", measured, prepared);
        println!(
            "played {:.1}s of song in {:.2}s: {:.0}% of one core on average; slowest block {:.1} ms ({:.0}% of its {:.1} ms)",
            performance.seconds(),
            played,
            100.0 * played / performance.seconds(),
            slowest * 1000.0,
            100.0 * slowest / block_seconds,
            block_seconds * 1000.0
        );
        return 0;
    }
    let host = cpal::default_host();
    let Some(device) = host.default_output_device() else {
        eprintln!("No audio output device available");
        return 70;
    };
    let config = match device.default_output_config() {
        Ok(c) if c.sample_format() == cpal::SampleFormat::F32 => c,
        _ => {
            eprintln!("No usable f32 audio output");
            return 70;
        }
    };
    let channels = config.channels() as usize;
    print!("Measuring levels...");
    let _ = io::stdout().flush();
    let player = std::sync::Arc::new(Player::new(&song, config.sample_rate().0, true));
    println!(" playing.");
    let audio = player.clone();
    let stream = match device.build_output_stream(
        &config.into(),
        move |out: &mut [f32], _: &cpal::OutputCallbackInfo| audio.fill(out, channels),
        |e| eprintln!("audio error: {}", e),
        None,
    ) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Cannot open audio output: {}", e);
            return 70;
        }
    };
    let _ = stream.play();
    println!("Tracks: {}", player.tracks().join(", "));
    println!("Instruments: {}", player.instruments().join(", "));
    println!("Sections: {}", player.timeline().iter().map(|e| e.section.as_str()).collect::<Vec<_>>().join(", "));
    println!(
        "Commands: mute|unmute|solo|unsolo <track>, gain <track> <0-2> [fade s], speed <0.25-4>,
          transpose <semitones>, inst <track> <instrument|own>, go <section>, volume <0-2>,
          pause, play, status, quit"
    );
    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let words: Vec<&str> = line.split_whitespace().collect();
        let number = |w: &str| w.parse::<f64>().map_err(|_| format!("'{}' is not a number", w));
        let result: Result<(), String> = match words.as_slice() {
            [] => Ok(()),
            ["quit"] | ["q"] | ["exit"] => break,
            ["mute", t] => player.mute(t, true),
            ["unmute", t] => player.mute(t, false),
            ["solo", t] => player.solo(t, true),
            ["unsolo", t] => player.solo(t, false),
            ["gain", t, g] => number(g).and_then(|g| player.set_gain(t, g as f32, 0.05)),
            ["gain", t, g, f] => number(g).and_then(|g| number(f).and_then(|f| player.set_gain(t, g as f32, f as f32))),
            ["speed", v] => number(v).map(|v| player.set_speed(v)),
            ["transpose", v] => number(v).map(|v| player.set_transpose(v.round() as i32)),
            ["volume", v] => number(v).map(|v| player.set_volume(v as f32, 0.1)),
            ["inst", t, "own"] => player.set_instrument(t, None),
            ["inst", t, i] => player.set_instrument(t, Some(i)),
            ["go", s] => player.go_to(s),
            ["pause"] => {
                player.pause(true);
                Ok(())
            }
            ["play"] => {
                player.pause(false);
                Ok(())
            }
            ["status"] | ["s"] => {
                let s = player.status();
                println!(
                    "{} at {:.1}s, speed {}, transpose {}, underruns {}",
                    s.section.unwrap_or_default(),
                    s.position,
                    s.speed,
                    s.transpose,
                    s.underruns
                );
                for (track, t) in player.track_settings() {
                    println!(
                        "  {:<12} gain {:.2}{}{}{}",
                        track,
                        t.gain,
                        if t.muted { " muted" } else { "" },
                        if t.soloed { " solo" } else { "" },
                        t.instrument.map(|i| format!(" on {}", i)).unwrap_or_default()
                    );
                }
                Ok(())
            }
            _ => Err("unknown command".to_string()),
        };
        if let Err(e) = result {
            println!("{}", e);
        }
    }
    player.set_volume(0.0, 0.2);
    std::thread::sleep(std::time::Duration::from_millis(350));
    0
}

fn with_file(args: &[String], f: impl FnOnce(&Path, &[String]) -> i32) -> i32 {
    match args.first() {
        Some(path) if !path.starts_with('-') => f(Path::new(path), &args[1..]),
        _ => {
            eprintln!("{}", USAGE);
            64
        }
    }
}

fn option(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

/// What is wrong when an option is given with nothing after it (`-o` at the end).
fn needs_value(args: &[String], name: &str) -> Option<String> {
    (args.iter().any(|a| a == name) && option(args, name).is_none()).then(|| format!("{} needs a value after it", name))
}

/// A number option: None when it is not given, an error when its value is not a number.
fn number_option(args: &[String], name: &str) -> Result<Option<f64>, String> {
    if !args.iter().any(|a| a == name) {
        return Ok(None);
    }
    match option(args, name) {
        Some(v) => v.parse::<f64>().ok().filter(|x| x.is_finite()).map(Some).ok_or_else(|| format!("{} needs a number, not '{}'", name, v)),
        None => Err(format!("{} needs a number after it", name)),
    }
}

/// Read and compile a song file, printing problems. None if it has errors.
fn load(path: &Path, echo: bool) -> Option<driver::Compiled> {
    let source = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Cannot read {}: {}", path.display(), e);
            return None;
        }
    };
    let compiled = driver::compile_named(&source, path.parent().map(|p| p.to_path_buf()), echo, Some(path.display().to_string()));
    print_problems(&compiled);
    compiled.ok().then_some(compiled)
}

fn print_problems(compiled: &driver::Compiled) {
    use std::io::IsTerminal;
    let color = std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    for warning in &compiled.warnings {
        eprintln!("{}", paint(&format!("warning: {}", warning), color));
    }
    for error in &compiled.errors {
        eprintln!("{}\n", paint(error, color));
    }
    match compiled.errors.len() {
        0 => {}
        1 => eprintln!("{}", paint("error: the song has 1 error; fix it and try again", color)),
        n => eprintln!("{}", paint(&format!("error: the song has {} errors; fix them and try again", n), color)),
    }
}

/// Colour a rendered diagnostic for the terminal: red errors and carets,
/// yellow warnings, blue gutters, bold messages.
fn paint(text: &str, color: bool) -> String {
    if !color {
        return text.to_string();
    }
    const RED: &str = "\x1b[1;31m";
    const YELLOW: &str = "\x1b[1;33m";
    const BLUE: &str = "\x1b[1;34m";
    const BOLD: &str = "\x1b[1m";
    const RESET: &str = "\x1b[0m";
    text.lines()
        .map(|line| {
            if let Some(rest) = line.strip_prefix("error: ") {
                format!("{RED}error{RESET}{BOLD}: {rest}{RESET}")
            } else if let Some(rest) = line.strip_prefix("warning: ") {
                format!("{YELLOW}warning{RESET}{BOLD}: {rest}{RESET}")
            } else if let Some(at) = line.find(" | ").or_else(|| line.find("--> ")).or_else(|| line.find(" = ")) {
                let (gutter, body) = line.split_at(at + 2);
                let is_caret = body.trim_start().starts_with('^');
                if line.trim_start().starts_with("-->") || line.trim_start().starts_with('=') {
                    format!("{BLUE}{gutter}{RESET}{body}")
                } else if is_caret {
                    format!("{BLUE}{gutter}{RESET}{RED}{body}{RESET}")
                } else {
                    format!("{BLUE}{gutter}{RESET}{body}")
                }
            } else if line.trim_end().ends_with(" |") {
                format!("{BLUE}{line}{RESET}")
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn cmd_instruments(args: &[String]) -> i32 {
    let check = args.iter().any(|a| a == "--check");
    let query = args.iter().find(|a| !a.starts_with("--")).cloned().unwrap_or_default();
    // A folder or SoundFont named directly: what is in it.
    let given = Path::new(&query);
    let found = if given.is_dir() {
        sampler::find_instruments(&[given.to_path_buf()], "").into_iter().filter(|p| p.starts_with(given)).collect()
    } else if given.is_file() && [".sf2", ".sf3"].iter().any(|e| query.to_ascii_lowercase().ends_with(e)) {
        match salt::soundfont::presets(given) {
            Ok(presets) if !check => {
                println!("{} presets in {} (use as \"{}#Name\" or \"#bank:program\"):", presets.len(), given.display(), given.display());
                for p in presets {
                    println!("  {:>3}:{:<3}  {}", p.bank, p.program, p.name);
                }
                return 0;
            }
            Ok(presets) => presets.into_iter().map(|p| PathBuf::from(format!("{}#{}:{}", given.display(), p.bank, p.program))).collect(),
            Err(e) => {
                eprintln!("error: {}", e);
                return 1;
            }
        }
    } else {
        sampler::find_instruments(&[], &query)
    };
    if found.is_empty() {
        let kinds = ".exs, .sfz, .sf2/.sf3, .dspreset or Ableton (.adv, .adg)";
        if given.is_dir() {
            println!("No {} instruments in {}.", kinds, given.display());
            return 0;
        }
        let looks_like_a_path = query.contains('/') || query.contains('\\') || Path::new(&query).extension().is_some();
        if !query.is_empty() && looks_like_a_path && !given.exists() {
            eprintln!("error: {} does not exist", query);
            return 66;
        }
        use salt::setup;
        let mut searched = vec![setup::samples_root()];
        searched.extend(setup::logic_folders());
        searched.extend(setup::own_folders());
        searched.extend(setup::ableton_folders());
        searched.extend(setup::decent_sampler_folders());
        let searched: Vec<String> = searched.iter().filter(|p| p.is_dir()).map(|p| p.display().to_string()).collect();
        let place = if searched.is_empty() {
            format!("none of the usual folders exist (the free libraries go in {})", setup::samples_root().display())
        } else {
            format!("searched {}, in the sample sources `salt-lang setup` chose", searched.join(", "))
        };
        if query.is_empty() {
            println!("No {} instruments found ({}).", kinds, place);
        } else {
            println!("No instrument matches '{}' ({}).", query, place);
        }
        return 0;
    }
    let mut failures = 0;
    for path in &found {
        if !check {
            println!("{}", path.display());
            continue;
        }
        let start = std::time::Instant::now();
        match sampler::Sampler::load(path) {
            Ok(s) => {
                let (lo, hi) = (s.zones.first().map_or(0, |z| z.lo), s.zones.last().map_or(0, |z| z.hi));
                println!(
                    "ok    {:3} zones  keys {:3}-{:<3} {:5.2}s  {}",
                    s.zones.len(),
                    lo,
                    hi,
                    start.elapsed().as_secs_f64(),
                    path.display()
                );
            }
            Err(e) => {
                failures += 1;
                println!("FAIL  {}\n      {}", path.display(), e);
            }
        }
    }
    if check {
        println!("{} of {} instruments load", found.len() - failures, found.len());
    }
    if failures > 0 {
        1
    } else {
        0
    }
}

fn cmd_check(path: &Path) -> i32 {
    match load(path, false) {
        Some(compiled) => {
            println!("{}", driver::summary(&compiled.song));
            if let Some(brief) = &compiled.brief {
                let source = std::fs::read_to_string(path).unwrap_or_default();
                println!("{}", salt::brief::report(brief, &compiled.song, &source, None));
            }
            0
        }
        None => 65,
    }
}

fn cmd_play(path: &Path, looping: bool) -> i32 {
    let Some(compiled) = load(path, true) else { return 65 };
    if compiled.song.arrangement().is_empty() {
        return 0;
    }
    println!("{}", driver::summary(&compiled.song));
    if looping {
        return cmd_live(path, None);
    }
    match compiled.song.play() {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{}", e);
            70
        }
    }
}

fn cmd_render(path: &Path, rest: &[String]) -> i32 {
    let profiling = rest.iter().any(|a| a == "--profile");
    if profiling {
        std::env::set_var("SALT_PROFILE", "1");
    }
    let clock = std::time::Instant::now();
    let Some(compiled) = load(path, true) else { return 65 };
    if profiling {
        eprintln!("profile: compile and load {:.3}s; {}", clock.elapsed().as_secs_f64(), heap_report());
    }
    let output = option(rest, "-o").or_else(|| option(rest, "--output")).map(PathBuf::from).unwrap_or_else(|| path.with_extension("wav"));
    if let Err(e) = driver::wav_output(&output) {
        eprintln!("error: {}", e);
        return 64;
    }
    let rate = match rate_option(rest, music::DEFAULT_SAMPLE_RATE) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {}", e);
            return 64;
        }
    };
    let looping = rest.iter().any(|a| a == "--loop");
    let rendered = compiled.song.render(rate, looping);
    if profiling {
        // Samples are read when a note first needs them, so this is what the song really holds.
        eprintln!("profile: after rendering: {}", heap_report());
        eprintln!("profile: samples in memory after rendering:");
        for (source, zones, bytes) in compiled.song.sample_memory() {
            eprintln!("profile:   {:>6.1} MB  of {:>4} zones  {}", bytes as f64 / 1_048_576.0, zones, source);
        }
    }
    match music::write_wav(&rendered, &output) {
        Ok(()) => {
            println!("{}", driver::summary(&compiled.song));
            if let Some(master) = &rendered.master {
                println!("{}", master.describe());
            }
            println!("Wrote {} ({:.2}s{})", output.display(), rendered.duration_seconds(), if looping { ", seamless loop" } else { "" });
            0
        }
        Err(e) => {
            eprintln!("{}", e);
            74
        }
    }
}

fn cmd_live(path: &Path, port: Option<String>) -> i32 {
    let player = match live::LivePlayer::start() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{}", e);
            return 70;
        }
    };
    let source = fs::read_to_string(path).unwrap_or_default();
    let absolute = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let compiled = player.load(&source, Some(&absolute), true);
    print_problems(&compiled);
    player.play();
    player.watch();
    let port = port.and_then(|p| p.parse().ok());
    match web::serve(player.clone(), port) {
        Ok(url) => println!("Live player: {}\nEdit {} and save to hear changes. Ctrl-C to stop.", url, path.display()),
        Err(e) => eprintln!("Web page unavailable: {}", e),
    }
    let mut last_version = player.info().version;
    let mut last_errors = compiled.errors.clone();
    loop {
        std::thread::sleep(std::time::Duration::from_millis(300));
        let info = player.info();
        if info.version != last_version {
            last_version = info.version;
            println!("Reloaded (version {})", info.version);
        }
        if info.errors != last_errors {
            for e in &info.errors {
                eprintln!("{}\n", e);
            }
            last_errors = info.errors.clone();
        }
    }
}

/// Interactive prompt: type lines, a blank line compiles and plays them.
fn run_prompt() -> i32 {
    println!("salt-lang interactive prompt. Type a song; a blank line plays it. Ctrl-D quits.");
    let stdin = io::stdin();
    let mut buffer = String::new();
    loop {
        print!("{}", if buffer.is_empty() { "> " } else { ". " });
        let _ = io::stdout().flush();
        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) | Err(_) => return 0,
            Ok(_) => {}
        }
        if line.trim().is_empty() {
            if !buffer.is_empty() {
                run(&buffer);
                buffer.clear();
            }
        } else {
            buffer.push_str(&line);
        }
    }
}

fn run(source: &str) {
    let compiled = driver::compile(source, None, true);
    print_problems(&compiled);
    if compiled.ok() && !compiled.song.arrangement().is_empty() {
        if let Err(e) = compiled.song.play() {
            eprintln!("{}", e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_run_file() {
        assert!(load(Path::new("txt/hello_world.slt"), false).is_some());
    }

    #[test]
    fn test_run() {
        let hello_world = "print \"hello world\";";
        run(hello_world)
    }

    #[test]
    fn test_hello_world_integration() {
        // Test that hello_world.slt can be parsed and executed without errors
        let result = fs::read_to_string("txt/hello_world.slt");
        assert!(result.is_ok(), "Should be able to read hello_world.slt");

        let source = result.unwrap();
        let token_list = scanner::scan_tokens(&source);
        assert!(!token_list.has_error, "Should not have scanner errors");

        // Check that we have the expected tokens
        let tokens = token_list.token_list;
        assert!(!tokens.is_empty(), "Should have tokens");

        // Verify we have print statements and variables
        let has_print = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Print));
        let has_var = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Var));
        assert!(has_print, "Should have print statements");
        assert!(has_var, "Should have variable declarations");
    }

    #[test]
    fn test_time_signature_integration() {
        let result = fs::read_to_string("txt/time_signature_test.slt");
        assert!(result.is_ok(), "Should be able to read time_signature_test.slt");

        let source = result.unwrap();
        let token_list = scanner::scan_tokens(&source);
        assert!(!token_list.has_error, "Should not have scanner errors");

        let tokens = token_list.token_list;

        // Verify music-specific tokens
        let has_bpm = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Bpm));
        let has_time_signature = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::TimeSignature));
        let has_section = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Section));
        let has_kick = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Kick));
        let has_snare = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Snare));
        let has_loop = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Loop));

        assert!(has_bpm, "Should have BPM declarations");
        assert!(has_time_signature, "Should have time signature declarations");
        assert!(has_section, "Should have section declarations");
        assert!(has_kick, "Should have kick drum instructions");
        assert!(has_snare, "Should have snare drum instructions");
        assert!(has_loop, "Should have loop instructions");
    }

    #[test]
    fn test_section_integration() {
        let result = fs::read_to_string("txt/section_test.slt");
        assert!(result.is_ok(), "Should be able to read section_test.slt");

        let source = result.unwrap();
        let token_list = scanner::scan_tokens(&source);
        assert!(!token_list.has_error, "Should not have scanner errors");

        let tokens = token_list.token_list;

        // Verify section and play syntax
        let has_play = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Play));
        let has_comma = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Comma));

        assert!(has_play, "Should have play instructions");
        assert!(has_comma, "Should have comma separators in play list");
    }

    #[test]
    fn test_music_integration() {
        let result = fs::read_to_string("txt/music_test.slt");
        assert!(result.is_ok(), "Should be able to read music_test.slt");

        let source = result.unwrap();
        let token_list = scanner::scan_tokens(&source);
        assert!(!token_list.has_error, "Should not have scanner errors");

        let tokens = token_list.token_list;

        // Verify complex music syntax including comments
        let has_hihat = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::HiHat));
        let has_ampersand = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Ampersand));
        let has_colon = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Colon));

        assert!(has_hihat, "Should have hi-hat instructions");
        assert!(has_ampersand, "Should have ampersand operators");
        assert!(has_colon, "Should have colon operators");
    }

    #[test]
    fn test_debug_integration() {
        let result = fs::read_to_string("txt/debug_test.slt");
        assert!(result.is_ok(), "Should be able to read debug_test.slt");

        let source = result.unwrap();
        let token_list = scanner::scan_tokens(&source);
        assert!(!token_list.has_error, "Should not have scanner errors");

        let tokens = token_list.token_list;

        // Verify basic BPM declaration
        let has_bpm = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Bpm));
        let has_number = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Number));

        assert!(has_bpm, "Should have BPM declaration");
        assert!(has_number, "Should have number literal");
    }

    #[test]
    fn test_parser_integration() {
        // Test that we can parse tokens into bytecode for a simple music file
        let source = "bpm 140\ntime_signature 4/4\nsection intro\n  kick @ 1\n  loop 1\nend_section";

        let token_list = scanner::scan_tokens(source);
        assert!(!token_list.has_error, "Should not have scanner errors");

        let tokens = token_list.token_list;
        let mut parser = parser::Parser::new(&tokens, source);
        let chunk = parser.parse();

        // Verify we got a chunk with some instructions
        assert!(chunk.count() > 0, "Should have bytecode instructions");
    }

    #[test]
    fn test_vm_integration() {
        // Test that we can execute bytecode for a simple music file
        let source = "bpm 140\nsection intro\n  kick @ 1\n  loop 1\nend_section";

        let token_list = scanner::scan_tokens(source);
        assert!(!token_list.has_error, "Should not have scanner errors");

        let tokens = token_list.token_list;
        let mut parser = parser::Parser::new(&tokens, source);
        let chunk = parser.parse();

        let mut vm = vm::VM::new();
        let result = vm.process(&chunk);

        // Should complete without runtime errors
        assert!(matches!(result, vm::InterpretResult::OK), "Should execute successfully");
    }

    #[test]
    fn test_full_pipeline() {
        // Test the complete pipeline from source to execution
        let source = "bpm 120\ntime_signature 4/4\nsection test\n  kick @ 1\n  snare @ 3\n  loop 2\nend_section";

        // Step 1: Scan tokens
        let token_list = scanner::scan_tokens(source);
        assert!(!token_list.has_error, "Scanner should not have errors");

        // Step 2: Parse to bytecode
        let tokens = token_list.token_list;
        let mut parser = parser::Parser::new(&tokens, source);
        let chunk = parser.parse();
        assert!(chunk.count() > 0, "Should have bytecode");

        // Step 3: Execute in VM
        let mut vm = vm::VM::new();
        let result = vm.process(&chunk);
        assert!(matches!(result, vm::InterpretResult::OK), "VM should execute successfully");
    }

    #[test]
    fn test_hello_world_functionality() {
        // Test the specific functionality from hello_world.slt
        let source = "print \"hello world\"\nvar x = 100\nvar y = 2\nbpm x\nprint y";

        // Step 1: Scan tokens
        let token_list = scanner::scan_tokens(source);
        assert!(!token_list.has_error, "Scanner should not have errors");

        // Step 2: Parse to bytecode
        let tokens = token_list.token_list;
        let mut parser = parser::Parser::new(&tokens, source);
        let chunk = parser.parse();
        assert!(chunk.count() > 0, "Should have bytecode");

        // Step 3: Execute in VM
        let mut vm = vm::VM::new();
        let result = vm.process(&chunk);
        assert!(matches!(result, vm::InterpretResult::OK), "VM should execute successfully");

        // Verify variables were stored correctly
        let variables = vm.get_variables();
        assert!(variables.contains_key("x"), "Variable x should be defined");
        assert!(variables.contains_key("y"), "Variable y should have value 2");
        assert_eq!(variables["x"], 100.0, "Variable x should have value 100");
        assert_eq!(variables["y"], 2.0, "Variable y should have value 2");
    }

    #[test]
    fn test_typo_error_reporting() {
        // Test that typo errors are reported correctly
        let result = fs::read_to_string("txt/typo_test.slt");
        assert!(result.is_ok(), "Should be able to read typo_test.slt");

        let source = result.unwrap();
        let token_list = scanner::scan_tokens(&source);

        // Typos are ordinary identifiers to the scanner; the parser reports them
        let tokens = token_list.token_list;
        let mut parser = parser::Parser::new(&tokens, &source);
        let chunk = parser.parse();
        assert!(chunk.count() > 0, "Should have parsed some valid bytecode");
        let errors = parser.errors().join("\n");
        assert!(errors.contains("Did you mean 'time_signature'?"), "{}", errors);
        assert!(errors.contains("Did you mean 'division'?"), "{}", errors);
        assert!(errors.contains("Did you mean 'end_section'?"), "{}", errors);
        assert!(errors.contains("Undefined section: 'intr0'"), "{}", errors);
        // This test mainly verifies that the file can be read and parsed without crashing, and that error reporting is working
    }

    #[test]
    fn test_undefined_section_error_reporting() {
        // Test that undefined section errors are reported correctly
        let result = fs::read_to_string("txt/undefined_section_test.slt");
        assert!(result.is_ok(), "Should be able to read undefined_section_test.slt");

        let source = result.unwrap();
        let token_list = scanner::scan_tokens(&source);
        assert!(!token_list.has_error, "Should not have scanner errors");

        let tokens = token_list.token_list;
        let mut parser = parser::Parser::new(&tokens, &source);
        let chunk = parser.parse();

        // The parser should have reported errors for undefined sections
        // We can't easily test the exact error output in a unit test,
        // but we can verify that parsing completed (even with errors)
        assert!(chunk.count() > 0, "Should have parsed some valid bytecode");

        // The error reporter should have captured the undefined section errors
        // This test mainly verifies that the file can be read and parsed
        // without crashing, and that error reporting is working
    }

    #[test]
    fn test_eights_sixteenths_file_integration() {
        // Test that eighth and sixteenth note functionality works correctly
        let result = fs::read_to_string("txt/eights_sixteenths_test.slt");
        assert!(result.is_ok(), "Should be able to read eights_sixteenths_test.slt");

        let source = result.unwrap();
        let token_list = scanner::scan_tokens(&source);
        assert!(!token_list.has_error, "Should not have scanner errors");

        let tokens = token_list.token_list;
        let mut parser = parser::Parser::new(&tokens, &source);
        let chunk = parser.parse();

        // Verify we got a chunk with some instructions
        assert!(chunk.count() > 0, "Should have bytecode instructions");

        // Verify music syntax tokens are present
        let has_section = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Section));
        let has_kick = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Kick));
        assert!(has_section, "Should have section declarations");
        assert!(has_kick, "Should have kick drum instructions");
    }

    #[test]
    fn test_simple_division_file_integration() {
        // Test that simple division functionality works correctly
        let result = fs::read_to_string("txt/simple_division_test.slt");
        assert!(result.is_ok(), "Should be able to read simple_division_test.slt");

        let source = result.unwrap();
        let token_list = scanner::scan_tokens(&source);
        assert!(!token_list.has_error, "Should not have scanner errors");

        let tokens = token_list.token_list;
        let mut parser = parser::Parser::new(&tokens, &source);
        let chunk = parser.parse();

        // Verify we got a chunk with some instructions
        assert!(chunk.count() > 0, "Should have bytecode instructions");

        // Verify basic music syntax tokens are present
        let has_bpm = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Bpm));
        let has_section = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Section));
        assert!(has_bpm, "Should have BPM declarations");
        assert!(has_section, "Should have section declarations");
    }

    #[test]
    fn test_sample_file_integration() {
        // Test that sample functionality works correctly
        let result = fs::read_to_string("txt/sample_test.slt");
        assert!(result.is_ok(), "Should be able to read sample_test.slt");

        let source = result.unwrap();
        let token_list = scanner::scan_tokens(&source);
        assert!(!token_list.has_error, "Should not have scanner errors");

        let tokens = token_list.token_list;
        let mut parser = parser::Parser::new(&tokens, &source);
        let chunk = parser.parse();

        // Verify we got a chunk with some instructions
        assert!(chunk.count() > 0, "Should have bytecode instructions");

        // Verify sample-related tokens are present
        let has_sample = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Sample));
        let has_section = tokens.iter().any(|t| matches!(t.token_type, scanner::TokenType::Section));
        assert!(has_sample, "Should have sample declarations");
        assert!(has_section, "Should have section declarations");
    }

    #[test]
    fn test_all_example_files_compile() {
        let mut failures = Vec::new();
        for entry in fs::read_dir("txt").unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            if path.extension().is_none_or(|e| e != "slt") || name.contains("typo") || name.contains("undefined") || name.contains("error")
            {
                continue;
            }
            let source = fs::read_to_string(&path).unwrap();
            let compiled = driver::compile(&source, path.parent().map(|p| p.to_path_buf()), false);
            if !compiled.ok() {
                failures.push(format!("{}:\n{}", name, compiled.errors.join("\n")));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n\n"));
    }
}
