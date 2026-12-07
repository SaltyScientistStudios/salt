//! `salt-lang mood`: background music that follows what you are doing.
//!
//! Plays mood songs through salt's game music player: each section of a song is a mood
//! (focus, work, tension) that loops until another is chosen, `layer N` parts come in as the
//! intensity rises, and short sections (`done`) are stingers. Moods change at the end of a
//! section and intensity fades over seconds, so the music moves slowly but surely.
//!
//! Every few minutes it writes a variation ([`compose::drift`]): a little more or less energy
//! and brightness, and now and then a step to a neighbouring genre, so over an afternoon the
//! music wanders slowly between genres (unless the listener named a style, or asked to keep the
//! song). It moves to the new song at a section end. A change of style morphs instead of cutting:
//! the player walks there through two or three songs in the genres between
//! ([`compose::transition`]), each heard for a section or two, blending tempo, key, feel and
//! instruments. A big change of intensity comes a layer every two bars. A brief (`POST /api/song`, JSON: style, key, tempo, energy, brightness,
//! instruments, title) asks for a particular one, for example from an agent that knows what is
//! being worked on. `keep` holds the current song. `rest` winds the music down, a layer at a
//! time and then softer, until the next request.
//!
//! An editor or an agent's hooks drive it over HTTP on 127.0.0.1; a small page at `/` has a
//! pause button and a save button (`POST /api/save` writes the playing song to `~/Music/salt`).
//! Without a song or a style it starts with `examples/songs/work_moods.slt`.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use salt::compose::{self, Brief, Song};
use salt::game::{GameMusic, When};
use salt::web::{Connections, Deadline, FRAME_HEADERS, REQUEST_DEADLINE};
use serde_json::json;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_PORT: u16 = 7879;
const DEFAULT_SONG: &str = include_str!("../../examples/songs/work_moods.slt");
const MOODS: [&str; 3] = ["focus", "work", "tension"];
const MAX_BODY_BYTES: usize = 64 * 1024;
/// Connections served at once: the page and a few sessions need a handful; more are turned away.
const MAX_CONNECTIONS: usize = 16;
/// While resting: how often it steps down a layer, then a little softer.
const REST_STEP: Duration = Duration::from_secs(12);
/// The first step comes this soon, so waiting is heard at once.
const REST_FIRST: Duration = Duration::from_secs(3);
/// Resting goes no softer than this share of the chosen volume.
const REST_FLOOR: f32 = 0.35;
const TICK: Duration = Duration::from_millis(250);
/// A change of style walks through at most this many songs on the way (a skip, fewer).
const STEPS: usize = 3;
/// A song on the way plays this many bars before the next is written, so it moves on at the
/// end of its second pass through a section (a mood is eight bars): each is heard for a while.
const STEP_BARS: f32 = 8.0;
const STEPS_ON_SKIP: usize = 2;

pub const USAGE: &str = "\
salt-lang mood [song.slt] [--style WORDS] [--port N]
               [--mood NAME] [--intensity N] [--volume V] [--stopped] [--vary MINUTES] [--keepalive S] [--save-dir DIR] [--print [--seed N]]
  Background music with moods. Each section is a mood (focus, work, tension) that loops until
  another is asked for; it changes at the end of a section. `layer N` parts come in as the
  intensity rises. Every few minutes (--vary, default 4; 0 never) salt writes a variation and
  moves to it: a little more or less energy, now and then a neighbouring genre (never with
  --style, which holds the style). With a song file it plays that song and writes no new ones.
  A new style (a brief, or next) is reached through two or three songs in the genres between,
  a section or two each (celtic, folk, rock, metal); intensity climbs a layer every two bars.
  --style takes a genre or a mix in words: \"bossa nova\", \"thrash metal\", \"jazz verses with a
  rock chorus\" (genres from rock, metal, pop, hip-hop, electronic, jazz and blues, soul, country
  and folk, classical, latin, caribbean and african, flamenco, fado, filmi and qawwali).
  Controls: http://127.0.0.1:7879/ (a page), or POST with the header `X-Salt: 1`:
    /api/mood?name=work[&intensity=2][&when=end|bar|now]   /api/intensity?value=2
    /api/song (a JSON brief: style, key, tempo, energy, brightness, keys, pad, lead, bass, title;
               \"hold\": true when the listener chose the style, so variations keep to it)
    /api/keep?on=1   /api/rest   /api/volume?value=0.8   /api/sting?name=done
    /api/next[?style=same] (skips to a different kind of song at the next bar; same: in the same style)
    /api/save (writes the playing song to --save-dir, default ~/Music/salt, as title.slt)
    /api/play   /api/stop   /api/quit
  GET /api/state answers what is playing (intensity: asked for; layers: playing now; towards:
  the style it is on the way to). --keepalive S quits after S seconds without a request from
  the page or a client that sends X-Salt: 1.
  --print writes one song in the style and prints it instead of playing (--seed N: the same one again).";

/// One loaded song.
#[derive(Clone)]
struct Loaded {
    /// Its name in the game player.
    name: String,
    number: u32,
    title: String,
    style: String,
    summary: String,
    /// The song as salt source, for saving.
    source: Arc<str>,
    /// Where it was saved, once it was.
    saved: Option<PathBuf>,
    /// How salt wrote it (feel, instruments), for a next song to move away from.
    made: Option<Arc<Song>>,
    /// Which of the user's own fonts it plays on.
    local: compose::LocalSounds,
}

struct Wish {
    mood: String,
    /// The layers playing now; they step towards `target` one at a time.
    intensity: f32,
    /// The intensity asked for.
    target: f32,
    last_layer_step: Instant,
    /// The volume chosen; resting lowers the playing volume below it.
    volume: f32,
    playing_volume: f32,
    playing: bool,
    reason: String,
    keep: bool,
    resting: Option<Instant>,
    last_rest_step: Instant,
    song: Loaded,
    /// The title of a song being written or rendered.
    next: Option<String>,
    /// Its name in the game player, to drop it when a newer one replaces it.
    next_name: Option<String>,
    /// The style new songs keep to; the last brief, for variations.
    brief: Brief,
    /// What the last brief asked that the songs do otherwise (a tempo outside the genre).
    brief_notes: Vec<String>,
    last_song_at: Instant,
    songs_made: u32,
    /// Fingerprints of recent songs, so a variation never repeats one.
    recent: Vec<String>,
    /// The songs still to come on the way to a new style (the last is the style itself).
    path: VecDeque<Brief>,
    /// The song on the way that is playing, and since when.
    step_heard: Option<(String, Instant)>,
}

struct Shared {
    music: GameMusic,
    wish: Mutex<Wish>,
    vary: Option<Duration>,
    /// Milliseconds since `started` of the last request.
    last_request: AtomicU64,
    started: Instant,
    /// Where `/api/save` writes songs.
    save_dir: PathBuf,
}

impl Shared {
    fn wish(&self) -> std::sync::MutexGuard<'_, Wish> {
        self.wish.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn option(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn seed() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1)
}

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", USAGE);
        return 0;
    }
    let path = args.first().filter(|a| !a.starts_with('-')).map(PathBuf::from);
    let number = |name: &str| {
        option(args, name)
            .map(|v| v.parse::<f64>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{} needs a number, not '{}'", name, v)))
    };
    let parsed = (|| -> Result<_, String> {
        let port = match option(args, "--port") {
            Some(p) => p
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or_else(|| format!("--port needs a port number from 1 to 65535, not '{}'", p))?,
            None => DEFAULT_PORT,
        };
        if let Some(s) = option(args, "--seed").filter(|s| s.parse::<u64>().is_err()) {
            return Err(format!("--seed needs a whole number, not '{}'", s));
        }
        Ok((
            port,
            number("--intensity").transpose()?,
            number("--volume").transpose()?,
            number("--keepalive").transpose()?,
            number("--vary").transpose()?,
        ))
    })();
    let (port, intensity, volume, keepalive, vary) = match parsed {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{}\n\n{}", e, USAGE);
            return 64;
        }
    };
    let style = option(args, "--style");
    if args.iter().any(|a| a == "--print") {
        // Write one song and show it, to read, keep or edit.
        let seed = option(args, "--seed").and_then(|s| s.parse::<u64>().ok()).unwrap_or_else(seed);
        print!("{}", compose::on_local_sounds(compose::compose(&Brief { style, ..Brief::default() }, seed), seed).0.source);
        return 0;
    }

    // Bind first: a second player on the same port would only fight the first.
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Port {} is taken ({}): is a mood player already running at http://127.0.0.1:{}/ ?", port, e, port);
            return 75;
        }
    };

    let brief = Brief { style: style.clone(), hold: style.is_some(), ..Brief::default() };
    let (source, base_dir, first) = match (&path, &style) {
        (Some(p), _) => match std::fs::read_to_string(p) {
            Ok(s) => {
                let title = p.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                (
                    s.clone(),
                    p.parent().map(|d| d.to_path_buf()),
                    Loaded {
                        name: "song1".into(),
                        number: 1,
                        title,
                        style: "your song".into(),
                        summary: p.display().to_string(),
                        source: Arc::from(s.as_str()),
                        saved: Some(p.clone()),
                        made: None,
                        local: compose::LocalSounds::default(),
                    },
                )
            }
            Err(e) => {
                eprintln!("Cannot read {}: {}", p.display(), e);
                return 66;
            }
        },
        (None, Some(_)) => {
            let seed = seed();
            let (song, local) = compose::on_local_sounds(compose::compose(&brief, seed), seed);
            (song.source.clone(), None, loaded(1, &song, &local))
        }
        (None, None) => {
            let (source, local) = compose::source_on_local_sounds(DEFAULT_SONG, seed());
            (
                source.clone(),
                None,
                Loaded {
                    name: "song1".into(),
                    number: 1,
                    title: "Work Moods".into(),
                    style: "lo-fi hip-hop".into(),
                    summary: "D major, 80 bpm, rhodes and kalimba".into(),
                    source: Arc::from(source.as_str()),
                    saved: None,
                    made: None,
                    local,
                },
            )
        }
    };
    // A song of your own plays as it is; salt's own vary.
    let vary = if path.is_some() && vary.is_none() { None } else { Some(vary.unwrap_or(4.0)) }
        .filter(|m| *m > 0.0)
        .map(|m| Duration::from_secs_f64(m * 60.0));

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
    let info = match music.load_song(&first.name, &source, base_dir) {
        Ok(info) => info,
        Err(e) => {
            eprintln!("{}", e);
            return 65;
        }
    };
    for w in info.warnings.iter().filter(|w| !w.starts_with("Arrangement")) {
        eprintln!("warning: {}", w);
    }
    if let Some(missing) = MOODS.iter().find(|m| !info.sections.iter().any(|s| s.name == **m)) {
        eprintln!("The song has no section '{}': a mood song needs focus, work and tension.", missing);
        return 65;
    }
    let mood = match option(args, "--mood") {
        Some(m) if MOODS.contains(&m.as_str()) => m,
        Some(m) => {
            eprintln!("No mood called '{}'. The moods: {}", m, MOODS.join(", "));
            return 64;
        }
        None => "focus".to_string(),
    };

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

    eprintln!("Rendering the moods...");
    if !music.wait_until_ready(&first.name, Duration::from_secs(300)) {
        eprintln!("The song is still rendering after 5 minutes");
        return 70;
    }
    let intensity = intensity.unwrap_or(1.0).clamp(0.0, 9.0) as f32;
    let volume = volume.unwrap_or(0.8).clamp(0.0, 2.0) as f32;
    music.set_intensity(intensity, 0.005);
    music.set_volume(volume);
    let playing = !args.iter().any(|a| a == "--stopped");
    let now = Instant::now();
    let shared = Arc::new(Shared {
        music: music.clone(),
        wish: Mutex::new(Wish {
            mood: mood.clone(),
            intensity,
            target: intensity,
            last_layer_step: now,
            volume,
            playing_volume: volume,
            playing,
            reason: "started".into(),
            keep: false,
            resting: None,
            last_rest_step: now,
            song: first.clone(),
            next: None,
            next_name: None,
            brief,
            brief_notes: Vec::new(),
            last_song_at: now,
            songs_made: 1,
            recent: Vec::new(),
            path: VecDeque::new(),
            step_heard: None,
        }),
        vary,
        last_request: AtomicU64::new(0),
        started: now,
        save_dir: option(args, "--save-dir").map(PathBuf::from).unwrap_or_else(default_save_dir),
    });
    if playing {
        let _ = music.go_to(&format!("{}/{}", first.name, mood), When::Now, 0.3);
    }

    // The clock: winding down while resting, a new song now and then, and the keepalive.
    let ticking = shared.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(TICK);
        tick(&ticking);
        if let Some(seconds) = keepalive.filter(|s| *s > 0.0) {
            // A request may land between the two reads, so the last one can be later than "now".
            let idle = (ticking.started.elapsed().as_millis() as u64).saturating_sub(ticking.last_request.load(Ordering::Relaxed));
            if idle as f64 > seconds * 1000.0 {
                eprintln!("No request for {:.0} seconds: stopping.", seconds);
                ticking.music.stop(1.5);
                std::thread::sleep(Duration::from_millis(1600));
                std::process::exit(0);
            }
        }
    });

    // The line a launcher waits for.
    println!("salt mood player: http://127.0.0.1:{}/ playing {} ({})", port, mood, first.title);
    let _ = std::io::stdout().flush();

    let connections = Connections::new(MAX_CONNECTIONS);
    for mut stream in listener.incoming().flatten() {
        let Some(slot) = connections.take() else {
            let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
            let _ = respond(&mut stream, "503 Service Unavailable", "text/plain", "busy");
            continue;
        };
        let shared = shared.clone();
        let spawned = std::thread::Builder::new().name("salt-mood-request".into()).spawn(move || {
            let _slot = slot;
            if let Ok(Reply::Quit) = handle(stream, &shared, port) {
                shared.music.stop(0.8);
                std::thread::sleep(Duration::from_millis(900));
                std::process::exit(0);
            }
        });
        // No thread for it: the connection closes and the next one tries again.
        if let Err(e) = spawned {
            eprintln!("Cannot answer a request: {}", e);
        }
    }
    0
}

/// What the playing song plays on (`on`), and the next step to a better sound (`tip`,
/// or empty).
fn sounds(local: &compose::LocalSounds) -> serde_json::Value {
    let shippable = salt::setup::samples_root().join("shippable/MuseScore_General/MuseScore_General.sf3");
    let rest = if shippable.is_file() { "MuseScore_General" } else { "salt's built-in synths" };
    let mapped = sound_map_loads();
    let (on, tip) = if !salt::driver::samples_enabled() {
        ("salt's built-in synths: samples are turned off".to_string(), "salt-lang setup turns them on".to_string())
    } else if local.any() {
        (format!("your SoundFonts: {}; {} for the rest", local.describe(), rest), String::new())
    } else if mapped || salt::setup::soundfont().is_some() {
        (format!("{}: none of your fonts plays its instruments", rest), String::new())
    } else if shippable.is_file() {
        (
            "the shippable set (MuseScore_General)".to_string(),
            "your own SoundFonts can play them: salt-lang setup map matches them to instruments".to_string(),
        )
    } else {
        ("salt's built-in synths".to_string(), "real instruments sound far better: salt-lang setup download shippable (140 MB)".to_string())
    };
    json!({ "on": on, "tip": tip, "palette": local.palette })
}

/// Whether the sound map is used: it loads (a sounds.json that does not parse is not).
/// Read again only when the file changes, as this runs on every poll.
fn sound_map_loads() -> bool {
    static SEEN: Mutex<Option<((SystemTime, u64), bool)>> = Mutex::new(None);
    let Ok(meta) = std::fs::metadata(salt::soundmap::map_path()) else { return false };
    let Some(stamp) = meta.modified().ok().map(|at| (at, meta.len())) else { return salt::soundmap::load().is_some() };
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    match *seen {
        Some((at, loads)) if at == stamp => loads,
        _ => {
            let loads = salt::soundmap::load().is_some();
            *seen = Some((stamp, loads));
            loads
        }
    }
}

/// Keep this song, or let the songs change again.
fn set_keep(wish: &mut Wish, music: &GameMusic, on: bool) {
    wish.keep = on;
    if on {
        // Hold this song: the way to a new style stops here, and so does a song still
        // being written to follow it (its render thread sees it is no longer next).
        wish.path.clear();
        wish.next = None;
        if let Some(name) = wish.next_name.take() {
            music.unload_song(&name);
        }
    } else {
        wish.last_song_at = Instant::now();
    }
}

/// Whether `song` is the one being written to play next. By its name in the player,
/// which is new for every song: two briefs can give songs the same title.
fn is_next(next_name: Option<&str>, song: &Loaded) -> bool {
    next_name == Some(song.name.as_str())
}

fn loaded(number: u32, song: &Song, local: &compose::LocalSounds) -> Loaded {
    Loaded {
        name: format!("song{}", number),
        number,
        title: song.title.clone(),
        style: song.style.clone(),
        summary: song.summary.clone(),
        source: Arc::from(song.source.as_str()),
        saved: None,
        made: Some(Arc::new(song.clone())),
        local: local.clone(),
    }
}

/// Skip to a song unlike the playing one, at the next bar.
fn next_song(shared: &Arc<Shared>, keep_style: bool) {
    let last = {
        let mut wish = shared.wish();
        wake(shared, &mut wish);
        made(&wish)
    };
    let keep_style = keep_style && compose::find_genre(&last.style).is_some();
    let brief = compose::contrast(&last, keep_style, seed());
    walk_to(shared, brief, When::NextBar, STEPS_ON_SKIP);
}

/// Move to a song in a new style: through a few songs on the way when the style changes
/// (see [`compose::transition`]), each heard for a section or two; straight there otherwise.
fn walk_to(shared: &Arc<Shared>, target: Brief, when: When, most: usize) {
    let mut briefs: VecDeque<Brief> = {
        let mut wish = shared.wish();
        let mood = MOODS.iter().position(|m| *m == wish.mood).unwrap_or(0);
        let steps = compose::transition(&made(&wish), &target, mood, most);
        if target.style.is_some() {
            // Where it is going: variations follow it even if the way is cut short.
            wish.brief = target.clone();
        }
        steps.into()
    };
    if briefs.is_empty() {
        briefs.push_back(target);
    }
    let first = briefs.pop_front().unwrap_or_default();
    shared.wish().path = briefs;
    // A step: the brief variations follow is the target, set above, not the songs on the way,
    // nor the key and energy the last of them was given to arrive in.
    new_song_at(shared, first, when, true);
}

/// One layer at a time: the next intensity on the way from `now` to `target`.
fn layer_toward(now: f32, target: f32) -> f32 {
    if (target - now).abs() <= 1.0 {
        target
    } else if target > now {
        now.floor() + 1.0
    } else {
        now.ceil() - 1.0
    }
}

/// Ask for an intensity: a step of a layer or less is taken at once, a bigger one a layer
/// every two bars (see [`tick`]).
fn set_target(shared: &Shared, wish: &mut Wish, target: f32, fade: f32) {
    wish.target = target;
    let next = layer_toward(wish.intensity, target);
    let bar = bar_seconds(wish);
    shared.music.set_intensity(next, if next == target { fade } else { fade.min(bar) });
    wish.intensity = next;
    wish.last_layer_step = Instant::now();
}

/// How long a bar of the playing song lasts.
fn bar_seconds(wish: &Wish) -> f32 {
    let tempo = wish.song.made.as_deref().map(|s| s.tempo).unwrap_or(80).max(40);
    240.0 / tempo as f32
}

/// How the playing song was written; for the built-in song (or yours), what it is like:
/// lo-fi, calm, Rhodes and kalimba.
fn made(wish: &Wish) -> Song {
    wish.song.made.as_deref().cloned().unwrap_or_else(|| {
        let style = wish.brief.style.clone().unwrap_or_else(|| "lo-fi hip-hop".into());
        let genre = compose::find_genre(&style).map(|g| g.name).unwrap_or("lo-fi hip-hop").to_string();
        Song {
            family: compose::genres::genre(&genre).map(|g| g.family).unwrap_or("hiphop").to_string(),
            genres: [genre.clone(), genre.clone(), genre],
            style,
            energy: 0.4,
            brightness: 0.5,
            instruments: vec!["rhodes".into(), "kalimba".into(), "warmpad".into(), "fbass".into()],
            tempo: 80,
            tonic: "D".into(),
            lead: "kalimba".into(),
            pad: "warmpad".into(),
            source: String::new(),
            fingerprint: String::new(),
            title: String::new(),
            summary: String::new(),
            notes: Vec::new(),
        }
    })
}

/// Once a second: rest a step further, or start a new song when it is time.
fn tick(shared: &Arc<Shared>) {
    let mut wish = shared.wish();
    if !wish.playing {
        return;
    }
    if wish.intensity != wish.target && wish.last_layer_step.elapsed().as_secs_f32() >= 2.0 * bar_seconds(&wish) {
        // A big change of intensity: the next layer, two bars after the last.
        let next = layer_toward(wish.intensity, wish.target);
        shared.music.set_intensity(next, bar_seconds(&wish));
        wish.intensity = next;
        wish.last_layer_step = Instant::now();
    }
    if wish.resting.is_some() && wish.last_rest_step.elapsed() >= REST_STEP {
        wish.last_rest_step = Instant::now();
        if wish.intensity > 0.0 {
            wish.intensity = (wish.intensity - 1.0).max(0.0);
            wish.target = wish.intensity;
            shared.music.set_intensity(wish.intensity, 8.0);
        } else if wish.playing_volume > wish.volume * REST_FLOOR {
            wish.playing_volume = (wish.playing_volume - wish.volume * 0.1).max(wish.volume * REST_FLOOR);
            shared.music.set_volume(wish.playing_volume);
        }
    }
    // On the way to a new style: the next song once this one has begun (it moves at the end of
    // a section, so each is heard for a section or two).
    let begun = shared.music.status().song.as_deref() == Some(wish.song.name.as_str());
    if !wish.path.is_empty() && !wish.keep && wish.next.is_none() && begun {
        // (heard for a pass first: the next is written then, and comes in at a section end)
        let since = match &wish.step_heard {
            Some((name, since)) if *name == wish.song.name => *since,
            _ => {
                let now = Instant::now();
                wish.step_heard = Some((wish.song.name.clone(), now));
                now
            }
        };
        if since.elapsed().as_secs_f32() >= STEP_BARS * bar_seconds(&wish) {
            let brief = wish.path.pop_front().unwrap_or_default();
            drop(wish);
            // (the brief variations follow was set when the way began)
            new_song_at(shared, brief, When::SectionEnd, true);
        }
        return;
    }
    let due = shared.vary.is_some_and(|every| wish.last_song_at.elapsed() >= every);
    if due && !wish.keep && wish.next.is_none() && wish.resting.is_none() && wish.path.is_empty() {
        // A variation: a little more or less energy and brightness, now and then a
        // neighbouring genre (unless the listener chose this style). One far from the song
        // playing (a style asked for while the song was kept) is walked to, not cut to.
        let last = made(&wish);
        let brief = compose::drift(&wish.brief, &last, seed());
        let mood = MOODS.iter().position(|m| *m == wish.mood).unwrap_or(0);
        drop(wish);
        if compose::is_far(&last, &brief, mood) {
            walk_to(shared, brief, When::SectionEnd, STEPS);
        } else {
            new_song(shared, brief);
        }
    }
}

/// Write a song from a brief, render it in the background and move to it at a section end.
fn new_song(shared: &Arc<Shared>, brief: Brief) {
    new_song_at(shared, brief, When::SectionEnd, false)
}

/// A `step` is a song on the way to a new style: it does not become the brief variations follow.
fn new_song_at(shared: &Arc<Shared>, brief: Brief, when: When, step: bool) {
    let mut wish = shared.wish();
    wish.songs_made += 1;
    let number = wish.songs_made;
    let mut song = compose::compose(&brief, seed() ^ number as u64);
    for attempt in 0..8u64 {
        if !wish.recent.contains(&song.fingerprint) {
            break;
        }
        song = compose::compose(&brief, seed() ^ (number as u64) << 8 ^ attempt);
    }
    wish.recent.push(song.fingerprint.clone());
    if wish.recent.len() > 200 {
        wish.recent.remove(0);
    }
    // On the user's own SoundFonts: the sound map's palette for this song, or the linked font.
    let (song, local) = compose::on_local_sounds(song, seed() ^ number as u64);
    let next = loaded(number, &song, &local);
    // A newer song replaces one still being written: stop rendering that one.
    if let Some(old) = wish.next_name.take() {
        shared.music.unload_song(&old);
    }
    wish.next = Some(next.title.clone());
    wish.next_name = Some(next.name.clone());
    wish.last_song_at = Instant::now();
    if brief.style.is_some() && !step {
        wish.brief = brief;
    }
    drop(wish);
    let shared = shared.clone();
    std::thread::spawn(move || {
        let ok = shared.music.load_song(&next.name, &song.source, None).is_ok()
            && shared.music.wait_until_ready(&next.name, Duration::from_secs(300));
        let mut wish = shared.wish();
        if !is_next(wish.next_name.as_deref(), &next) || !ok {
            // A newer brief replaced this one, or it failed: forget it.
            if is_next(wish.next_name.as_deref(), &next) {
                wish.next = None;
                wish.next_name = None;
            }
            drop(wish);
            shared.music.unload_song(&next.name);
            return;
        }
        wish.next = None;
        wish.next_name = None;
        let old = std::mem::replace(&mut wish.song, next.clone());
        if wish.playing {
            let _ = shared.music.go_to(&format!("{}/{}", next.name, wish.mood), when, 3.0);
        }
        drop(wish);
        // Unload the old song once it no longer plays and its tails have rung out. A
        // newer song taking over first does not end the wait: the old one is no
        // one's to unload but this thread's, and while paused it may play for a while.
        loop {
            while shared.music.status().song.as_deref() == Some(old.name.as_str()) {
                std::thread::sleep(Duration::from_secs(1));
            }
            std::thread::sleep(Duration::from_secs(20));
            if shared.music.status().song.as_deref() != Some(old.name.as_str()) {
                shared.music.unload_song(&old.name);
                break;
            }
        }
    });
}

enum Reply {
    Done,
    Quit,
}

/// What a request says about where it comes from.
#[derive(Default)]
struct Caller {
    host: Option<String>,
    origin: Option<String>,
    /// The browser's `Sec-Fetch-Site`: same-origin, same-site, cross-site or none.
    site: Option<String>,
    /// `X-Salt: 1`: sent by the player's own page and the salt-music plugin.
    x_salt: bool,
    /// Whether a `Referer` came with it (browsers send one; the plugin does not).
    referer: bool,
    /// Whether the User-Agent is a browser's (`Mozilla/...`). A page cannot change it, so an
    /// older browser that sends no Origin, Sec-Fetch-Site or Referer still shows itself.
    browser_agent: bool,
}

impl Caller {
    /// Whether this request may keep the player alive: the page and the plugin say so with
    /// `X-Salt`, and a client that is not a browser (no Origin, Sec-Fetch-Site or Referer, and
    /// no browser User-Agent, like the salt-music plugin before 1.5.1) asking for `/api/` counts
    /// too. A page on another site polling the player cannot keep it alive: its requests are
    /// refused, or show they come from a browser, however old.
    fn keeps_alive(&self, path: &str) -> bool {
        let browser = self.origin.is_some() || self.site.is_some() || self.referer || self.browser_agent;
        self.x_salt || (!browser && path.starts_with("/api/"))
    }
}

/// Only this machine's own clients: the Host must be this server (no DNS rebinding), and a POST
/// must carry `X-Salt: 1` (another site's page cannot send it without a preflight this server
/// never answers) and no foreign Origin. Another site's page may not read `/api/` either: its
/// Origin, or the browser's Sec-Fetch-Site, gives it away. The page at `/` opens from anywhere.
fn allowed(method: &str, path: &str, from: &Caller, port: u16) -> bool {
    let ours = |h: &str| h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}");
    let host_ok = from.host.as_deref().is_some_and(ours);
    let origin_ok = from.origin.as_deref().is_none_or(|o| o.strip_prefix("http://").is_some_and(ours));
    let site_ok = from.site.as_deref().is_none_or(|s| s != "cross-site" && s != "same-site");
    let api = path.starts_with("/api/");
    host_ok
        && match method {
            "GET" => !api || (origin_ok && site_ok),
            _ => from.x_salt && origin_ok && site_ok,
        }
}

fn handle(stream: TcpStream, shared: &Arc<Shared>, port: u16) -> std::io::Result<Reply> {
    stream.set_write_timeout(Some(REQUEST_DEADLINE))?;
    let mut reader = BufReader::new(Deadline::new(stream.try_clone()?, REQUEST_DEADLINE)).take(16 * 1024);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let (mut from, mut length) = (Caller::default(), 0usize);
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header == "\r\n" || header == "\n" {
            break;
        }
        let lower = header.to_ascii_lowercase();
        let (name, value) = lower.split_once(':').map(|(n, v)| (n.trim(), v.trim())).unwrap_or(("", ""));
        match name {
            "host" => from.host = Some(value.to_string()),
            "origin" => from.origin = Some(value.to_string()),
            "sec-fetch-site" => from.site = Some(value.to_string()),
            "x-salt" => from.x_salt = value == "1",
            "referer" => from.referer = true,
            "user-agent" => from.browser_agent = value.starts_with("mozilla/"),
            "content-length" => length = value.parse().unwrap_or(0),
            _ => {}
        }
    }
    let mut out = stream;
    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    if !allowed(&method, path, &from, port) {
        respond(&mut out, "403 Forbidden", "text/plain", "forbidden")?;
        return Ok(Reply::Done);
    }
    if length > MAX_BODY_BYTES {
        respond(&mut out, "413 Payload Too Large", "text/plain", "too large")?;
        return Ok(Reply::Done);
    }
    let mut body = vec![0u8; length];
    reader.into_inner().read_exact(&mut body)?;
    // Only the page and the plugin keep the player alive: a page somewhere else that polls it
    // cannot keep music playing after the last session has gone.
    if from.keeps_alive(path) {
        shared.last_request.store(shared.started.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    let pairs: Vec<(String, String)> =
        query.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), percent_decode(v))).collect();
    let get = |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    let reason = get("reason").unwrap_or_else(|| "you".into());
    let fade = |default: f32| get("fade").and_then(|f| f.parse::<f32>().ok()).filter(|f| f.is_finite()).unwrap_or(default);

    let result: Result<Reply, String> = match (method.as_str(), path) {
        ("GET", "/") => {
            respond(&mut out, "200 OK", "text/html; charset=utf-8", PAGE)?;
            return Ok(Reply::Done);
        }
        ("GET", "/api/state") => Ok(Reply::Done),
        ("POST", "/api/mood") => set_mood(shared, &get, &reason, fade(6.0)).map(|_| Reply::Done),
        ("POST", "/api/intensity") => number(get("value"), 0.0, 9.0).map(|v| {
            let mut wish = shared.wish();
            wake(shared, &mut wish);
            set_target(shared, &mut wish, v, fade(6.0));
            wish.reason = reason;
            Reply::Done
        }),
        ("POST", "/api/volume") => number(get("value"), 0.0, 2.0).map(|v| {
            shared.music.set_volume(v);
            let mut wish = shared.wish();
            wish.volume = v;
            wish.playing_volume = v;
            Reply::Done
        }),
        ("POST", "/api/rest") => {
            let mut wish = shared.wish();
            if wish.resting.is_none() {
                wish.resting = Some(Instant::now());
                wish.last_rest_step = Instant::now().checked_sub(REST_STEP - REST_FIRST).unwrap_or_else(Instant::now);
            }
            wish.reason = reason;
            Ok(Reply::Done)
        }
        ("POST", "/api/keep") => {
            set_keep(&mut shared.wish(), &shared.music, get("on").as_deref() != Some("0"));
            Ok(Reply::Done)
        }
        ("POST", "/api/song") => match serde_json::from_slice::<serde_json::Value>(&body) {
            Ok(v) if v.is_object() => {
                let brief = Brief::from_json(&v);
                // A key that is not one is refused; a tempo outside the genre is moved, and said.
                let notes = brief.check();
                if let Err(e) = notes {
                    respond(&mut out, "400 Bad Request", "text/plain", &e)?;
                    return Ok(Reply::Done);
                }
                shared.wish().brief_notes = notes.unwrap_or_default();
                if !shared.wish().keep || get("force").as_deref() == Some("1") {
                    walk_to(shared, brief, When::SectionEnd, STEPS);
                } else {
                    // Keep the song, but later variations follow the brief's style.
                    let mut wish = shared.wish();
                    if brief.style.is_some() {
                        wish.brief = brief;
                    }
                }
                Ok(Reply::Done)
            }
            _ => Err("The body must be a JSON brief: {\"style\": \"lofi\", \"key\": \"Eb\", \"tempo\": 80, ...}".into()),
        },
        ("POST", "/api/sting") => {
            let name = get("name").unwrap_or_else(|| "done".into());
            let wish = shared.wish();
            if wish.playing {
                shared.music.stinger(&format!("{}/{}", wish.song.name, name), When::NextBeat).map(|_| Reply::Done)
            } else {
                Ok(Reply::Done)
            }
        }
        ("POST", "/api/play") => {
            let mut wish = shared.wish();
            wake(shared, &mut wish);
            let target = format!("{}/{}", wish.song.name, wish.mood);
            shared.music.go_to(&target, When::Now, 0.5).map(|_| {
                wish.playing = true;
                wish.reason = reason;
                Reply::Done
            })
        }
        ("POST", "/api/stop") => {
            shared.music.stop(fade(1.5));
            let mut wish = shared.wish();
            wish.playing = false;
            wish.reason = reason;
            Ok(Reply::Done)
        }
        ("POST", "/api/save") => save(shared).map(|_| Reply::Done),
        ("POST", "/api/next") => {
            next_song(shared, get("style").as_deref() == Some("same"));
            Ok(Reply::Done)
        }
        ("POST", "/api/quit") => Ok(Reply::Quit),
        _ => {
            respond(&mut out, "404 Not Found", "text/plain", "not found")?;
            return Ok(Reply::Done);
        }
    };
    match result {
        Ok(reply) => {
            respond(&mut out, "200 OK", "application/json", &state_json(shared))?;
            Ok(reply)
        }
        Err(e) => {
            respond(&mut out, "400 Bad Request", "text/plain", &e)?;
            Ok(Reply::Done)
        }
    }
}

/// Stop resting: the volume comes back.
fn wake(shared: &Shared, wish: &mut Wish) {
    if wish.resting.take().is_some() || wish.playing_volume != wish.volume {
        wish.playing_volume = wish.volume;
        shared.music.set_volume(wish.volume);
    }
}

fn number(value: Option<String>, low: f32, high: f32) -> Result<f32, String> {
    let v = value.ok_or("needs a `value`")?;
    v.parse::<f32>()
        .ok()
        .filter(|x| x.is_finite() && (low..=high).contains(x))
        .ok_or(format!("value is a number from {} to {}, not '{}'", low, high, v))
}

fn set_mood(shared: &Shared, get: &dyn Fn(&str) -> Option<String>, reason: &str, fade: f32) -> Result<(), String> {
    let name = get("name").ok_or("needs a `name`")?;
    if !MOODS.contains(&name.as_str()) {
        return Err(format!("No mood called '{}'. The moods: {}", name, MOODS.join(", ")));
    }
    let when = match get("when").as_deref() {
        None | Some("end") => When::SectionEnd,
        Some("bar") => When::NextBar,
        Some("now") => When::Now,
        Some("beat") => When::NextBeat,
        Some(other) => return Err(format!("`when` is end, bar, beat or now, not '{}'", other)),
    };
    let mut wish = shared.wish();
    wake(shared, &mut wish);
    if let Some(v) = get("intensity") {
        let v = number(Some(v), 0.0, 9.0)?;
        set_target(shared, &mut wish, v, fade);
    }
    let target = format!("{}/{}", wish.song.name, name);
    if wish.playing && wish.mood != name {
        shared.music.go_to(&target, when, 2.0)?;
    } else if !wish.playing && get("play").as_deref() == Some("1") {
        shared.music.go_to(&target, When::Now, 0.5)?;
        wish.playing = true;
    }
    wish.mood = name;
    wish.reason = reason.to_string();
    Ok(())
}

/// `~/Music/salt`: where saved songs go unless `--save-dir` says otherwise.
fn default_save_dir() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    home.join("Music").join("salt")
}

/// Write the playing song to the save folder as `<title>.slt`, never over another file.
fn save(shared: &Shared) -> Result<(), String> {
    let (name, title, source) = {
        let wish = shared.wish();
        if wish.song.saved.is_some() {
            return Ok(());
        }
        (wish.song.name.clone(), wish.song.title.clone(), wish.song.source.clone())
    };
    let path = save_song(&shared.save_dir, &title, &source)?;
    eprintln!("Saved {}", path.display());
    let mut wish = shared.wish();
    if wish.song.name == name {
        wish.song.saved = Some(path);
    }
    Ok(())
}

fn save_song(dir: &std::path::Path, title: &str, source: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot make {}: {}", dir.display(), e))?;
    let mut stem: String = title
        .chars()
        .map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
        .collect::<String>()
        .split('_')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    if stem.is_empty() {
        stem = "song".into();
    }
    for n in 1..1000 {
        let name = if n == 1 { format!("{}.slt", stem) } else { format!("{}_{}.slt", stem, n) };
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(source.as_bytes()).map_err(|e| format!("Cannot write {}: {}", path.display(), e))?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Cannot write {}: {}", path.display(), e)),
        }
    }
    Err(format!("{} has too many songs called {}", dir.display(), stem))
}

fn state_json(shared: &Shared) -> String {
    let s = shared.music.status();
    // (What it plays on reads the setup's files: not while holding the wish.)
    let local = shared.wish().song.local.clone();
    let sounds = sounds(&local);
    let wish = shared.wish();
    json!({
        "playing": wish.playing,
        "mood": wish.mood,
        "section": s.section,
        "intensity": wish.target,
        "layers": wish.intensity,
        "towards": wish.path.back().and_then(|b| b.style.clone()),
        "volume": wish.volume,
        "reason": wish.reason,
        "resting": wish.resting.is_some(),
        "keep": wish.keep,
        "sounds": sounds,
        "hold": wish.brief.hold,
        "bar": s.bar,
        "moods": MOODS,
        "song": {"number": wish.song.number, "title": wish.song.title, "style": wish.song.style, "summary": wish.song.summary},
        "saved": wish.song.saved.as_ref().map(|p| p.display().to_string()),
        "next": wish.next,
        "notes": wish.brief_notes,
        "style": wish.brief.style.clone().unwrap_or_else(|| wish.song.style.clone()),
        "version": env!("CARGO_PKG_VERSION"),
        // How a client knows it reached salt's mood player and not something else on the port.
        "player": "salt-mood",
    })
    .to_string()
}

fn respond(out: &mut TcpStream, status: &str, content_type: &str, body: &str) -> std::io::Result<()> {
    write!(
        out,
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{}Connection: close\r\n\r\n{}",
        status,
        content_type,
        body.len(),
        FRAME_HEADERS,
        body
    )?;
    out.flush()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

const PAGE: &str = r#"<!doctype html>
<html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>salt mood player</title>
<style>
  :root { color-scheme: light dark; }
  body { font: 14px/1.4 system-ui, sans-serif; margin: 16px; max-width: 420px; }
  h1 { font-size: 16px; margin: 0 0 2px; }
  .dim { opacity: .65; font-size: 12px; }
  .row { display: flex; gap: 6px; margin: 12px 0; }
  button { font: inherit; padding: 6px 14px; border-radius: 8px; border: 1px solid #8884; background: transparent; cursor: pointer; }
  button.main { background: #111; color: #fff; border-color: #111; }
</style></head><body>
<h1 id="title">salt mood player</h1>
<div class="dim" id="status">connecting...</div>
<div class="row"><button class="main" id="toggle">Pause</button><button id="next">Next song</button><button id="keep">Keep this song</button><button id="save">Save song</button></div>
<div class="dim" id="song"></div>
<script>
const $ = id => document.getElementById(id);
let state = null;
const post = path => fetch(path, { method: "POST", headers: { "X-Salt": "1" } }).then(r => r.json()).then(render);
function render(s) {
  state = s;
  $("title").textContent = "♪ " + s.song.title;
  $("status").textContent = s.playing ? `${s.mood}${s.resting ? " · winding down" : ""} · ${s.reason}` : "paused";
  $("toggle").textContent = s.playing ? "Pause" : "Play";
  $("keep").textContent = s.keep ? "Keep changing" : "Keep this song";
  $("save").textContent = s.saved ? "Saved" : "Save song";
  $("save").disabled = !!s.saved;
  $("save").title = s.saved || "Save this song as a .slt file";
  $("song").textContent = `${s.song.style} · ${s.song.summary}${s.next ? " · next: " + s.next : ""} · salt ${s.version}`;
}
$("toggle").onclick = () => post(state && state.playing ? "/api/stop" : "/api/play");
$("keep").onclick = () => post("/api/keep?on=" + (state && state.keep ? 0 : 1));
$("save").onclick = () => post("/api/save");
$("next").onclick = () => post("/api/next");
const poll = () => fetch("/api/state", { headers: { "X-Salt": "1" } }).then(r => r.json()).then(render).catch(() => { $("status").textContent = "the mood player is not running"; });
setInterval(poll, 1000); poll();
</script></body></html>"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_numbers_on_the_command_line_are_refused() {
        // Each stops at the arguments, before a port is bound or a song made.
        for args in [["--port", "0"], ["--port", "-1"], ["--port", "70000"], ["--seed", "abc"], ["--volume", "NaN"], ["--intensity", "inf"]]
        {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            assert_eq!(run(&args), 64, "{:?}", args);
        }
    }

    #[test]
    fn a_song_on_the_way_is_known_by_its_name_not_its_title() {
        let song = compose::compose(&Brief::default(), 7);
        let none = compose::LocalSounds::default();
        let (first, second) = (loaded(1, &song, &none), loaded(2, &song, &none));
        assert_eq!(first.title, second.title);
        // The first render finishing must not take the place of the second, asked later.
        assert!(!is_next(Some(second.name.as_str()), &first));
        assert!(is_next(Some(second.name.as_str()), &second));
    }

    fn wish_for(song: Loaded) -> Wish {
        let now = Instant::now();
        Wish {
            mood: "focus".into(),
            intensity: 1.0,
            target: 1.0,
            last_layer_step: now,
            volume: 0.8,
            playing_volume: 0.8,
            playing: true,
            reason: String::new(),
            keep: false,
            resting: None,
            last_rest_step: now,
            songs_made: song.number,
            song,
            next: None,
            next_name: None,
            brief: Brief::default(),
            brief_notes: Vec::new(),
            last_song_at: now,
            recent: Vec::new(),
            path: VecDeque::new(),
            step_heard: None,
        }
    }

    /// Walking to a style asked for without a key leaves the songs after it free to pick
    /// theirs: the key the way arrived in is not kept for every variation to come.
    #[test]
    fn a_walk_to_a_new_style_does_not_fix_the_key_of_the_songs_after_it() {
        let song = compose::compose(&Brief { style: Some("celtic".into()), ..Brief::default() }, 3);
        let shared = Arc::new(Shared {
            music: GameMusic::new(48_000),
            wish: Mutex::new(wish_for(loaded(1, &song, &compose::LocalSounds::default()))),
            vary: None,
            last_request: AtomicU64::new(0),
            started: Instant::now(),
            save_dir: std::env::temp_dir(),
        });
        let target = Brief { style: Some("heavy metal".into()), ..Brief::default() };
        walk_to(&shared, target, When::SectionEnd, STEPS);
        let way: Vec<Brief> = shared.wish().path.iter().cloned().collect();
        assert!(!way.is_empty() && way.last().unwrap().key.is_some(), "the last song arrives in a key");
        // Every song on the way, the last too, is written as a step.
        for brief in way {
            new_song_at(&shared, brief, When::SectionEnd, true);
        }
        let wish = shared.wish();
        assert_eq!(wish.brief.style.as_deref(), Some("heavy metal"));
        assert!(wish.brief.key.is_none() && wish.brief.energy.is_none(), "{:?}", wish.brief.key);
        let next = compose::drift(&wish.brief, &made(&wish), 9);
        assert!(next.key.is_none(), "a variation picks its own key");
    }

    #[test]
    fn keeping_a_song_drops_the_one_being_written_to_follow_it() {
        let music = GameMusic::new(48_000);
        let song = compose::compose(&Brief::default(), 7);
        let none = compose::LocalSounds::default();
        let (playing, next) = (loaded(1, &song, &none), loaded(2, &song, &none));
        music.load_song_with(&next.name, DEFAULT_SONG, None, false).unwrap();
        let mut wish = wish_for(playing);
        wish.next = Some(next.title.clone());
        wish.next_name = Some(next.name.clone());
        set_keep(&mut wish, &music, true);
        assert!(wish.keep);
        assert!(wish.next.is_none() && wish.next_name.is_none());
        assert!(music.song_info(&next.name).is_none(), "the song on the way is unloaded");
        // Its render finishing now does not switch to it.
        assert!(!is_next(wish.next_name.as_deref(), &next));
        set_keep(&mut wish, &music, false);
        assert!(!wish.keep);
    }

    fn from(host: &str, origin: Option<&str>, site: Option<&str>, x_salt: bool) -> Caller {
        Caller {
            host: Some(host.into()),
            origin: origin.map(String::from),
            site: site.map(String::from),
            x_salt,
            referer: false,
            browser_agent: false,
        }
    }

    #[test]
    fn only_the_page_the_plugin_and_old_plugins_keep_the_player_alive() {
        let ours = "127.0.0.1:7879";
        assert!(from(ours, None, Some("same-origin"), true).keeps_alive("/api/state"));
        assert!(from(ours, None, None, true).keeps_alive("/api/state"));
        // The 1.5.0 plugin: no X-Salt on its polls, and nothing that says browser.
        assert!(from(ours, None, None, false).keeps_alive("/api/state"));
        // An older browser on another site, with no Origin, Sec-Fetch-Site or Referer: its
        // User-Agent still gives it away.
        let old_browser = Caller { browser_agent: true, ..from(ours, None, None, false) };
        assert!(!old_browser.keeps_alive("/api/state"));
        let with_referer = Caller { referer: true, ..from(ours, None, None, false) };
        assert!(!with_referer.keeps_alive("/api/state"));
        assert!(!from(ours, None, None, false).keeps_alive("/"));
    }

    #[test]
    fn only_local_clients_may_change_the_music() {
        let ours = "127.0.0.1:7879";
        assert!(allowed("GET", "/api/state", &from(ours, None, None, false), 7879));
        assert!(allowed("POST", "/api/play", &from(ours, None, None, true), 7879));
        assert!(!allowed("POST", "/api/play", &from(ours, None, None, false), 7879));
        assert!(!allowed("POST", "/api/play", &from("evil.example:7879", None, None, true), 7879));
        assert!(!allowed("POST", "/api/play", &from(ours, Some("http://evil.example"), None, true), 7879));
    }

    #[test]
    fn another_site_may_not_read_the_player() {
        let ours = "127.0.0.1:7879";
        // The page itself, and the plugin (no Origin, no Sec-Fetch-Site).
        assert!(allowed("GET", "/api/state", &from(ours, None, Some("same-origin"), true), 7879));
        assert!(allowed("GET", "/api/state", &from(ours, Some("http://127.0.0.1:7879"), None, true), 7879));
        assert!(allowed("GET", "/api/state", &from(ours, None, None, true), 7879));
        // Another site's page polling the state.
        assert!(!allowed("GET", "/api/state", &from(ours, Some("https://evil.example"), None, false), 7879));
        assert!(!allowed("GET", "/api/state", &from(ours, Some("null"), None, false), 7879));
        assert!(!allowed("GET", "/api/state", &from(ours, None, Some("cross-site"), false), 7879));
        assert!(!allowed("GET", "/api/state", &from(ours, None, Some("same-site"), false), 7879));
        // The page opens from a link anywhere.
        assert!(allowed("GET", "/", &from(ours, None, Some("cross-site"), false), 7879));
        assert!(allowed("GET", "/", &from(ours, None, Some("none"), false), 7879));
    }

    #[test]
    fn answers_may_not_be_framed() {
        assert!(FRAME_HEADERS.contains("X-Frame-Options: DENY"));
        assert!(FRAME_HEADERS.contains("frame-ancestors 'none'"));
        // The page keeps the player alive.
        assert!(PAGE.contains(r#"fetch("/api/state", { headers: { "X-Salt": "1" } })"#));
    }

    #[test]
    fn saving_writes_the_song_and_never_over_another() {
        let dir = std::env::temp_dir().join(format!("salt-mood-save-{}", seed()));
        let a = save_song(&dir, "Parser Night Shift", "@salt 1\n").unwrap();
        let b = save_song(&dir, "Parser Night Shift", "@salt 1\n").unwrap();
        assert_eq!(a.file_name().unwrap(), "parser_night_shift.slt");
        assert_eq!(b.file_name().unwrap(), "parser_night_shift_2.slt");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "@salt 1\n");
        assert_eq!(save_song(&dir, "?!", "x").unwrap().file_name().unwrap(), "song.slt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_built_in_song_has_the_moods_with_layers_and_a_stinger() {
        let music = GameMusic::new(48_000);
        let info = music.load_song_with("s", DEFAULT_SONG, None, false).unwrap();
        for mood in MOODS {
            let s = info.sections.iter().find(|s| s.name == mood).unwrap();
            assert!(s.layers.len() >= 3, "{} has layers {:?}", mood, s.layers);
        }
        assert!(info.sections.iter().any(|s| s.name == "done" && s.bars <= 2));
    }

    #[test]
    fn intensity_climbs_and_falls_a_layer_at_a_time() {
        let walk = |mut now: f32, target: f32| {
            let mut way = Vec::new();
            while now != target {
                now = layer_toward(now, target);
                way.push(now);
            }
            way
        };
        assert_eq!(walk(1.0, 3.0), vec![2.0, 3.0]);
        assert_eq!(walk(0.0, 5.0), vec![1.0, 2.0, 3.0, 4.0, 5.0]);
        assert_eq!(walk(3.0, 0.0), vec![2.0, 1.0, 0.0]);
        // A step of a layer or less, and fractions, go at once.
        assert_eq!(walk(1.0, 2.0), vec![2.0]);
        assert_eq!(walk(0.5, 3.0), vec![1.0, 2.0, 3.0]);
    }
}
