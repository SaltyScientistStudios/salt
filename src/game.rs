//! Dynamic music for games.
//!
//! A [`GameMusic`] holds songs (compiled `.slt` scripts) and plays them as the
//! game asks. The game pulls audio from it with [`GameMusic::fill`] from its own
//! audio callback (Bevy, Unity's `OnAudioFilterRead`, Godot's
//! `AudioStreamGenerator`, or anything else), so salt never opens the sound card.
//!
//! - **Sections are states.** [`GameMusic::go_to`] switches to a section at the next
//!   bar line, at the end of the current section, or straight away with a crossfade.
//!   A section loops until the game moves on; notes and reverb still ring into the next one.
//! - **Intensity layers.** Parts tagged `layer N` in the script come in when the
//!   intensity reaches N ([`GameMusic::set_intensity`]), in sync with the rest.
//! - **Stingers.** [`GameMusic::stinger`] plays a short section once, on top, from the next beat.
//!
//! Each section is rendered once per layer when the song loads (on a background
//! thread), so playing costs little more than mixing a few buffers.
//!
//! ```no_run
//! use salt::game::{GameMusic, When};
//! let music = GameMusic::new(48_000);
//! music.load_song_file("school", "music/school.slt").unwrap();
//! music.wait_until_ready("school", std::time::Duration::from_secs(10));
//! music.play("school");
//! // later, from game logic:
//! music.go_to("duel", When::NextBar, 0.1).unwrap();
//! music.set_intensity(2.0, 2.0);
//! // and in the audio callback:
//! let mut buffer = vec![0.0f32; 1024 * 2];
//! music.fill(&mut buffer, 2);
//! ```

use crate::automation::{Control, MixState, Param, ParamValues};
use crate::driver;
use crate::music::{MusicEngine, RenderOptions, SectionTiming};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::Duration;

/// Where a switch happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// Straight away, crossfading over the fade time.
    Now,
    /// On the next beat of the current section.
    NextBeat,
    /// On the next bar line of the current section.
    NextBar,
    /// When the current section reaches its end (the most musical; may take a while).
    SectionEnd,
}

impl When {
    pub fn from_index(i: i32) -> When {
        match i {
            0 => When::Now,
            1 => When::NextBeat,
            3 => When::SectionEnd,
            _ => When::NextBar,
        }
    }
}

/// A section, rendered: one buffer per intensity layer. Buffers run past
/// `body` with the notes and reverb still ringing.
struct RenderedSection {
    name: String,
    /// Samples until the section ends (where the next one starts).
    body: usize,
    bar: usize,
    beat: usize,
    /// 16-bit, each section at its own full scale ...
    stems: Vec<(u8, Stem)>,
    length: usize,
    /// ... and this brings it to the song's level (sections keep their relative loudness).
    level: f32,
}

/// One layer of a section: in memory, or streamed from a WAV file on disk.
enum Stem {
    Memory(Arc<Vec<i16>>),
    Stream(Arc<StreamSource>),
}

impl Stem {
    fn len(&self) -> usize {
        match self {
            Stem::Memory(a) => a.len(),
            Stem::Stream(s) => s.frames,
        }
    }
}

/// A streamed layer: the file, and its first second kept in memory so the
/// section can start on the beat while the rest is read.
struct StreamSource {
    path: PathBuf,
    data_offset: u64,
    frames: usize,
    head: Vec<i16>,
}

/// Seconds of every streamed layer kept in memory, and read ahead while playing.
const STREAM_HEAD_SECONDS: f64 = 1.0;
const STREAM_AHEAD_SECONDS: f64 = 1.0;
/// Frames read from disk at a time.
const STREAM_CHUNK: usize = 4096;

/// The disk reader's side of one playing streamed layer.
struct Feed {
    source: Arc<StreamSource>,
    queue: Mutex<FeedQueue>,
    /// Next frame to read from the file.
    next: AtomicUsize,
    /// The instance stopped: the reader can drop this feed.
    done: AtomicBool,
    ahead: usize,
}

#[derive(Default)]
struct FeedQueue {
    chunks: VecDeque<Vec<i16>>,
    queued: usize,
    /// Played chunks handed back for reuse (the audio thread never frees memory).
    spare: Vec<Vec<i16>>,
}

/// The audio thread's side: where it is in the stream.
struct StemCursor {
    feed: Arc<Feed>,
    chunk: Vec<i16>,
    chunk_start: usize,
}

impl StemCursor {
    /// The sample at `pos` (positions only move forward). Counts an underrun when
    /// the reader has not caught up: that sample plays as silence, and playback
    /// stays in time.
    fn sample(&mut self, pos: usize, underruns: &mut u64) -> i16 {
        let source = &self.feed.source;
        if pos < source.head.len() {
            return source.head[pos];
        }
        if pos >= source.frames {
            return 0;
        }
        while pos >= self.chunk_start + self.chunk.len() {
            // The reader holds this lock only to hand over a chunk (never while it reads the
            // disk): waiting for it is short, and a missed `try_lock` would drop a sample.
            let mut queue = self.feed.queue.lock().unwrap_or_else(PoisonError::into_inner);
            match queue.chunks.pop_front() {
                Some(next) => {
                    queue.queued -= next.len();
                    let old = std::mem::replace(&mut self.chunk, next);
                    self.chunk_start += old.len();
                    if old.capacity() > 0 {
                        queue.spare.push(old);
                    }
                }
                None => {
                    *underruns += 1;
                    return 0;
                }
            }
        }
        self.chunk.get(pos.wrapping_sub(self.chunk_start)).copied().unwrap_or(0)
    }
}

impl Drop for StemCursor {
    fn drop(&mut self) {
        self.feed.done.store(true, Ordering::Relaxed);
    }
}

/// The feeds the disk reader keeps filled.
#[derive(Default)]
struct StreamRegistry {
    feeds: Mutex<Vec<Arc<Feed>>>,
}

impl StreamRegistry {
    fn open(&self, source: &Arc<StreamSource>, sample_rate: u32) -> StemCursor {
        let feed = Arc::new(Feed {
            source: source.clone(),
            queue: Mutex::new(FeedQueue::default()),
            next: AtomicUsize::new(source.head.len()),
            done: AtomicBool::new(false),
            ahead: (STREAM_AHEAD_SECONDS * sample_rate as f64) as usize,
        });
        self.feeds.lock().unwrap_or_else(PoisonError::into_inner).push(feed.clone());
        StemCursor { feed, chunk: Vec::new(), chunk_start: source.head.len() }
    }
}

/// The disk reader: keeps every playing streamed layer about a second ahead.
/// Ends when the player is dropped.
fn run_streamer(registry: Weak<StreamRegistry>) {
    let mut files: HashMap<usize, std::fs::File> = HashMap::new();
    loop {
        let Some(registry) = registry.upgrade() else { return };
        let feeds: Vec<Arc<Feed>> = {
            let mut list = registry.feeds.lock().unwrap_or_else(PoisonError::into_inner);
            list.retain(|f| !f.done.load(Ordering::Relaxed));
            list.clone()
        };
        drop(registry);
        let live: Vec<usize> = feeds.iter().map(|f| Arc::as_ptr(f) as usize).collect();
        files.retain(|k, _| live.contains(k));
        for feed in &feeds {
            fill_feed(feed, &mut files);
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

fn fill_feed(feed: &Arc<Feed>, files: &mut HashMap<usize, std::fs::File>) {
    let source = &feed.source;
    loop {
        let next = feed.next.load(Ordering::Relaxed);
        let (queued, spare) = {
            let mut q = feed.queue.lock().unwrap_or_else(PoisonError::into_inner);
            (q.queued, q.spare.pop())
        };
        if queued >= feed.ahead || next >= source.frames || feed.done.load(Ordering::Relaxed) {
            if let Some(spare) = spare {
                feed.queue.lock().unwrap_or_else(PoisonError::into_inner).spare.push(spare);
            }
            return;
        }
        let key = Arc::as_ptr(feed) as usize;
        if let std::collections::hash_map::Entry::Vacant(e) = files.entry(key) {
            match std::fs::File::open(&source.path) {
                Ok(f) => {
                    e.insert(f);
                }
                Err(_) => {
                    // Gone from disk: give up on this feed (it plays its head, then silence).
                    feed.next.store(source.frames, Ordering::Relaxed);
                    return;
                }
            }
        }
        let file = files.get_mut(&key).unwrap();
        let frames = STREAM_CHUNK.min(source.frames - next);
        let mut bytes = vec![0u8; frames * 2];
        let read = file.seek(SeekFrom::Start(source.data_offset + next as u64 * 2)).and_then(|_| file.read_exact(&mut bytes));
        if read.is_err() {
            feed.next.store(source.frames, Ordering::Relaxed);
            return;
        }
        let mut chunk = spare.unwrap_or_default();
        chunk.clear();
        chunk.extend(bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]])));
        feed.next.store(next + frames, Ordering::Relaxed);
        let mut q = feed.queue.lock().unwrap_or_else(PoisonError::into_inner);
        q.queued += chunk.len();
        q.chunks.push_back(chunk);
    }
}

struct SongData {
    sections: HashMap<String, Arc<RenderedSection>>,
    /// The song's `play` order.
    order: Vec<String>,
    /// One level for the whole song (rendering is not normalised per section).
    gain: f32,
    /// The parameters the game sets (`param danger`), and what they move.
    params: Vec<Param>,
    controls: Vec<Control>,
}

/// What a loaded song contains.
#[derive(Debug, Clone)]
pub struct SongInfo {
    pub name: String,
    /// Sections in the order the script defines them, with their layers and timing.
    pub sections: Vec<SectionInfo>,
    /// The `play` order.
    pub order: Vec<String>,
    /// Warnings from the compiler (missing samples, arrangement notes).
    pub warnings: Vec<String>,
    /// The parameters the game can set ([`GameMusic::set_param`]), with where each starts.
    pub params: Vec<Param>,
}

/// One section of a loaded song.
#[derive(Debug, Clone)]
pub struct SectionInfo {
    pub name: String,
    /// The intensity layers its parts use (`layer N`).
    pub layers: Vec<u8>,
    pub bpm: f64,
    pub bars: usize,
    /// Length of one pass through the section.
    pub seconds: f64,
}

/// What is playing now.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub song: Option<String>,
    pub section: Option<String>,
    /// Bar within the section, from 1.
    pub bar: usize,
    /// Beat within the bar, from 1.
    pub beat: usize,
    pub intensity: f32,
    pub playing: bool,
    /// The song's parameters and where each is now (on its way to what the game set).
    pub params: Vec<(String, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Flow {
    /// Follow the song's `play` order (and start over at the end).
    Song,
    /// Repeat the current section until told otherwise.
    Loop,
}

/// One playing copy of a section.
struct Instance {
    song: String,
    section: Arc<RenderedSection>,
    pos: usize,
    /// (Gains and their steps are f64: a fade minutes long steps by less than an f32 can
    /// add to 0.5, and would stop halfway.)
    gain: f64,
    /// Per-sample gain change (negative: fading out).
    fade_step: f64,
    /// Past its end or replaced: only its tail is still heard.
    ended: bool,
    /// Position in the song's `play` order (Flow::Song).
    order_index: Option<usize>,
    /// The song's level.
    level: f32,
    /// Reading positions of streamed layers (None for layers in memory).
    cursors: Vec<Option<StemCursor>>,
}

impl Instance {
    fn new(
        song: &str,
        section: Arc<RenderedSection>,
        order_index: Option<usize>,
        fade_in: usize,
        level: f32,
        streams: &StreamRegistry,
        sample_rate: u32,
    ) -> Instance {
        let (gain, fade_step) = if fade_in > 0 { (0.0, 1.0 / fade_in as f64) } else { (1.0, 0.0) };
        let cursors = section
            .stems
            .iter()
            .map(|(_, stem)| match stem {
                Stem::Stream(source) => Some(streams.open(source, sample_rate)),
                Stem::Memory(_) => None,
            })
            .collect();
        Instance { song: song.to_string(), section, pos: 0, gain, fade_step, ended: false, order_index, level, cursors }
    }

    /// This instance's output at its position, with the layers' gains.
    fn sample(&mut self, layer_gains: &[f32; 10], all_layers: bool, underruns: &mut u64) -> f32 {
        let mut sum = 0.0f32;
        let pos = self.pos;
        for ((layer, stem), cursor) in self.section.stems.iter().zip(self.cursors.iter_mut()) {
            let value = match (stem, cursor) {
                (Stem::Memory(audio), _) => audio.get(pos).copied().unwrap_or(0),
                (Stem::Stream(_), Some(cursor)) => cursor.sample(pos, underruns),
                (Stem::Stream(_), None) => 0,
            };
            // (A layer above 9, from a song built in code, plays with layer 9.)
            sum += value as f32 * if all_layers { 1.0 } else { layer_gains[(*layer as usize).min(9)] };
        }
        sum
    }

    fn finished(&self) -> bool {
        self.pos >= self.section.length || (self.gain <= 0.0 && self.fade_step < 0.0)
    }

    fn fade_out(&mut self, samples: usize) {
        self.fade_step = -1.0 / samples.max(1) as f64;
    }
}

struct Pending {
    song: String,
    section: String,
    when: When,
    fade: usize,
    flow: Flow,
}

struct State {
    sample_rate: u32,
    songs: HashMap<String, Arc<SongData>>,
    infos: HashMap<String, SongInfo>,
    loading: HashMap<String, u64>,
    current: Option<Instance>,
    tails: Vec<Instance>,
    stingers: Vec<Instance>,
    pending: Option<Pending>,
    pending_stingers: Vec<(String, String, When)>,
    /// Sections to play next: (song, section).
    queue: VecDeque<(String, String)>,
    flow: Flow,
    intensity: f32,
    layer_gains: [f64; 10],
    /// Per-sample change of the layer gains towards the intensity.
    layer_rate: f64,
    /// The parameters the game set, and the mix they make (see [`MixRun`]).
    params: ParamValues,
    mix: MixRun,
    volume: f32,
    master: f64,
    master_step: f64,
    generation: u64,
    streams: Arc<StreamRegistry>,
    streamer_running: bool,
    underruns: Arc<AtomicU64>,
    /// Why a song's latest version could not be rendered (until it is loaded again).
    failed: HashMap<String, String>,
    /// Songs unloaded or replaced while some of their sections still sound: kept here
    /// so the audio thread never frees them, and let go by a later call from the game.
    retired: Vec<Arc<SongData>>,
}

/// The game-side music player. Cheap to clone: clones share one player, so one
/// can live on the audio thread and another in game logic.
#[derive(Clone)]
pub struct GameMusic {
    state: Arc<Mutex<State>>,
    ready: Arc<Condvar>,
}

/// Samples of fade when switching at a bar line without a fade given.
const DEFAULT_SWITCH_FADE: f64 = 0.08;
/// Seconds the level takes to come back when music is asked for during a stop's fade.
const RESUME_SECONDS: f32 = 0.02;
/// Sections still ringing out at most at once (more fade out quickly, oldest first).
const MAX_TAILS: usize = 64;

impl GameMusic {
    /// A player producing audio at `sample_rate` (the game's mixer rate), from 8000
    /// to 192000 Hz ([`crate::driver::SAMPLE_RATES`]): a rate outside that range is
    /// taken as the nearest one in it (see [`GameMusic::sample_rate`]).
    pub fn new(sample_rate: u32) -> GameMusic {
        let sample_rate = sample_rate.clamp(*driver::SAMPLE_RATES.start(), *driver::SAMPLE_RATES.end());
        GameMusic {
            state: Arc::new(Mutex::new(State {
                sample_rate,
                songs: HashMap::new(),
                infos: HashMap::new(),
                loading: HashMap::new(),
                current: None,
                tails: Vec::new(),
                stingers: Vec::new(),
                pending: None,
                pending_stingers: Vec::new(),
                queue: VecDeque::new(),
                flow: Flow::Song,
                intensity: 0.0,
                layer_gains: {
                    let mut g = [0.0; 10];
                    g[0] = 1.0;
                    g
                },
                layer_rate: 1.0,
                params: ParamValues::default(),
                mix: MixRun::default(),
                volume: 1.0,
                master: 1.0,
                master_step: 0.0,
                generation: 0,
                streams: Arc::new(StreamRegistry::default()),
                streamer_running: false,
                underruns: Arc::new(AtomicU64::new(0)),
                failed: HashMap::new(),
                retired: Vec::new(),
            })),
            ready: Arc::new(Condvar::new()),
        }
    }

    /// The rate the music is produced at (the one asked for, within 8000-192000 Hz).
    pub fn sample_rate(&self) -> u32 {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).sample_rate
    }

    /// Load a song from a file. Sample paths in it are relative to the file.
    pub fn load_song_file(&self, name: &str, path: impl AsRef<Path>) -> Result<SongInfo, String> {
        let path = path.as_ref();
        let source = std::fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {}", path.display(), e))?;
        self.load_song_from(name, &source, path.parent().map(|p| p.to_path_buf()), Some(path.display().to_string()), true)
    }

    /// Load (or replace) a song from source text. It compiles now (errors come back
    /// here, with line numbers) and renders on a background thread; it can be asked
    /// to play straight away and starts as soon as it is ready.
    pub fn load_song(&self, name: &str, source: &str, base_dir: Option<PathBuf>) -> Result<SongInfo, String> {
        self.load_song_from(name, source, base_dir, None, true)
    }

    /// Like [`GameMusic::load_song`], with salt's built-in sounds only (`use_samples`
    /// false), e.g. for a build that ships without sample libraries.
    pub fn load_song_with(&self, name: &str, source: &str, base_dir: Option<PathBuf>, use_samples: bool) -> Result<SongInfo, String> {
        self.load_song_from(name, source, base_dir, None, use_samples)
    }

    fn load_song_from(
        &self,
        name: &str,
        source: &str,
        base_dir: Option<PathBuf>,
        file: Option<String>,
        use_samples: bool,
    ) -> Result<SongInfo, String> {
        let compiled = driver::compile_with(source, base_dir, false, file, use_samples);
        if !compiled.ok() {
            return Err(compiled.errors.join("\n\n"));
        }
        let engine = compiled.song;
        let info = song_info(name, &engine, compiled.warnings);
        // The samples are let go with `engine` once the sections are rendered.
        self.render_in_background(name, info.clone(), move |sample_rate| render_song(&engine, sample_rate));
        Ok(info)
    }

    /// Mark `name` as loading (with `info`) and run `render` on a thread; the song can
    /// play once it returns. A panic in it fails the load (see [`GameMusic::load_error`]).
    /// Load `name` (as a copy of `like`'s sections) with a render that fails with `why`.
    #[cfg(test)]
    pub(crate) fn load_failing(&self, name: &str, like: &str, why: &'static str) {
        let info = SongInfo { name: name.to_string(), ..self.song_info(like).unwrap() };
        self.render_in_background(name, info, move |_| panic!("{}", why));
    }

    fn render_in_background(&self, name: &str, info: SongInfo, render: impl FnOnce(u32) -> SongData + Send + 'static) {
        let sample_rate;
        let generation;
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.generation += 1;
            generation = state.generation;
            state.loading.insert(name.to_string(), generation);
            state.infos.insert(name.to_string(), info);
            state.failed.remove(name);
            sample_rate = state.sample_rate;
        }
        let state = self.state.clone();
        let ready = self.ready.clone();
        let name = name.to_string();
        std::thread::spawn(move || {
            // A panic (a damaged sample file, say) leaves the song unloaded instead of loading
            // forever, and says why (see `GameMusic::load_error`).
            let data = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render(sample_rate)));
            // Only the rendered sections are needed from here: let the samples go.
            crate::sampler::release_unused();
            let mut guard = state.lock().unwrap_or_else(PoisonError::into_inner);
            let state = &mut *guard;
            let mut old = None;
            // A newer version of this song may have been loaded meanwhile.
            if state.loading.get(&name) == Some(&generation) {
                state.loading.remove(&name);
                match data {
                    Ok(data) => {
                        old = state.songs.insert(name.clone(), Arc::new(data));
                        state.forget_missing(&name);
                    }
                    Err(panic) => {
                        let why = panic
                            .downcast_ref::<&str>()
                            .map(|s| s.to_string())
                            .or_else(|| panic.downcast_ref::<String>().cloned())
                            .unwrap_or_else(|| "an internal error".to_string());
                        state.failed.insert(name.clone(), format!("Song '{}' could not be rendered: {}", name, why));
                        // Nothing of it will play: forget what was waiting for it.
                        if !state.songs.contains_key(&name) {
                            state.forget_waiting(&name);
                        }
                    }
                }
            }
            let old = old.map(|old| state.retire(old));
            drop(guard);
            drop(old);
            ready.notify_all();
        });
    }

    /// Load a song exported with `salt-lang export` (or [`export_song`]) into
    /// memory: its sections as rendered audio, so a game can ship without sample
    /// libraries or scripts. Audio at another sample rate is resampled.
    pub fn load_rendered(&self, name: &str, dir: impl AsRef<Path>) -> Result<SongInfo, String> {
        self.load_exported(name, dir.as_ref(), false)
    }

    /// Like [`GameMusic::load_rendered`], but the audio stays on disk and is read
    /// as it plays: only the first second of each section is kept in memory (so
    /// any section can start on the beat), about 100 KB per section and layer at
    /// 48 kHz. The export must be at the player's sample rate.
    pub fn load_streamed(&self, name: &str, dir: impl AsRef<Path>) -> Result<SongInfo, String> {
        let info = self.load_exported(name, dir.as_ref(), true)?;
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.streamer_running {
            state.streamer_running = true;
            let registry = Arc::downgrade(&state.streams);
            std::thread::Builder::new()
                .name("salt-streamer".to_string())
                .spawn(move || run_streamer(registry))
                .map_err(|e| format!("Cannot start the streaming thread: {}", e))?;
        }
        Ok(info)
    }

    /// Samples that played as silence because the disk could not keep up with
    /// streaming (0 when all is well).
    pub fn underruns(&self) -> u64 {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).underruns.load(Ordering::Relaxed)
    }

    fn load_exported(&self, name: &str, dir: &Path, stream: bool) -> Result<SongInfo, String> {
        let manifest_path = dir.join("song.json");
        let text = std::fs::read_to_string(&manifest_path).map_err(|e| format!("Cannot read {}: {}", manifest_path.display(), e))?;
        let manifest: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("{} is not valid: {}", manifest_path.display(), e))?;
        let rates = crate::driver::SAMPLE_RATES;
        let rate = manifest["sample_rate"]
            .as_u64()
            .filter(|r| *r <= u32::MAX as u64 && rates.contains(&(*r as u32)))
            .ok_or_else(|| format!("song.json needs a sample_rate from {} to {}", rates.start(), rates.end()))? as u32;
        let target = self.sample_rate();
        if stream && rate != target {
            return Err(format!(
                "{} was exported at {} Hz but the player runs at {} Hz: export it again with --rate {}, or use load_rendered (which resamples in memory)",
                dir.display(),
                rate,
                target,
                target
            ));
        }
        let scale = target as f64 / rate as f64;
        let order: Vec<String> = manifest["order"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
        let gain = non_negative(&manifest["gain"], 1.0).ok_or("song.json has a gain that is not a number of 0 or more")? as f32;
        let head = (STREAM_HEAD_SECONDS * target as f64) as usize;
        let mut sections = HashMap::new();
        let mut infos = Vec::new();
        for s in manifest["sections"].as_array().ok_or("song.json has no sections")? {
            let section_name = s["name"].as_str().ok_or("a section in song.json has no name")?.to_string();
            let bad = |what: &str| format!("section '{}' in song.json needs {}", section_name, what);
            for key in ["body", "bar", "beat"] {
                if !s[key].as_f64().is_some_and(|v| v.is_finite() && v > 0.0) {
                    return Err(bad(&format!("a positive \"{}\" length", key)));
                }
            }
            // A section far shorter than any bar would start again on almost every sample.
            let seconds = |key: &str| s[key].as_f64().unwrap_or(0.0) / rate as f64;
            if seconds("body") < 0.01 || seconds("bar") < 0.001 || seconds("beat") < 0.001 {
                return Err(bad("a \"body\" of at least 10 ms, and a \"bar\" and \"beat\" of at least 1 ms (in samples)"));
            }
            let bpm = positive(&s["bpm"], 120.0).ok_or_else(|| bad("a positive bpm"))?;
            let bars = match &s["bars"] {
                serde_json::Value::Null => 1,
                v => v.as_u64().filter(|b| *b > 0).ok_or_else(|| bad("a whole number of bars, 1 or more"))? as usize,
            };
            let level = non_negative(&s["level"], 1.0).ok_or_else(|| bad("a level of 0 or more"))? as f32;
            let mut stems = Vec::new();
            let mut layers = Vec::new();
            for stem in s["stems"].as_array().into_iter().flatten() {
                let layer = stem["layer"].as_u64().unwrap_or(0).min(9) as u8;
                let file = stem["file"].as_str().ok_or("a stem in song.json has no file")?;
                // Stems live in the export's folder: no absolute paths, no `..`.
                if file.is_empty()
                    || !Path::new(file).components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir))
                {
                    return Err(format!("song.json names a stem outside its folder: '{}'", file));
                }
                let file = dir.join(file);
                let loaded = if stream {
                    let (data_offset, frames, file_rate) = crate::sampler::wav_pcm16_mono(&file)?;
                    if file_rate != rate {
                        return Err(format!("{} is at {} Hz but song.json says {} Hz", file.display(), file_rate, rate));
                    }
                    let frames = frames as usize;
                    let mut head_bytes = vec![0u8; head.min(frames) * 2];
                    let mut f = std::fs::File::open(&file).map_err(|e| format!("Cannot read {}: {}", file.display(), e))?;
                    f.seek(SeekFrom::Start(data_offset))
                        .and_then(|_| f.read_exact(&mut head_bytes))
                        .map_err(|e| format!("Cannot read {}: {}", file.display(), e))?;
                    let head = head_bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
                    Stem::Stream(Arc::new(StreamSource { path: file, data_offset, frames, head }))
                } else {
                    Stem::Memory(Arc::new(read_wav_i16(&file, target)?))
                };
                layers.push(layer);
                stems.push((layer, loaded));
            }
            let at = |key: &str| (s[key].as_f64().unwrap_or(0.0) * scale).round() as usize;
            let length = stems.iter().map(|(_, a)| a.len()).max().unwrap_or(0);
            let rendered =
                RenderedSection { name: section_name.clone(), body: at("body"), bar: at("bar"), beat: at("beat"), stems, length, level };
            infos.push(SectionInfo {
                name: section_name.clone(),
                layers,
                bpm,
                bars,
                seconds: s["body"].as_f64().unwrap_or(0.0) / rate as f64,
            });
            sections.insert(section_name, Arc::new(rendered));
        }
        // The order plays sections the song has; with none given, each in turn.
        if let Some(missing) = order.iter().find(|n| !sections.contains_key(*n)) {
            return Err(format!("song.json plays '{}' in its order, but has no section of that name", missing));
        }
        let order = if order.is_empty() { infos.iter().map(|i| i.name.clone()).collect() } else { order };
        let params: Vec<Param> = manifest["params"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| {
                let name = p["name"].as_str().filter(|n| !n.is_empty() && n.len() <= 64);
                let default = p["default"].as_f64().filter(|d| (0.0..=1.0).contains(d)).or(p["default"].is_null().then_some(0.0));
                match (name, default) {
                    (Some(name), Some(default)) => Ok(Param { name: name.to_string(), default: default as f32 }),
                    _ => Err("song.json has a parameter without a name, or with a default outside 0 to 1".to_string()),
                }
            })
            .collect::<Result<_, _>>()?;
        let controls: Vec<Control> = manifest["controls"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| Control::from_json(c).ok_or_else(|| format!("song.json has a control salt does not know: {}", c)))
            .collect::<Result<_, _>>()?;
        if let Some(c) = controls.iter().find(|c| !params.iter().any(|p| p.name == c.param)) {
            return Err(format!("song.json has a control following parameter '{}', which it does not declare", c.param));
        }
        let info = SongInfo { name: name.to_string(), sections: infos, order: order.clone(), warnings: Vec::new(), params: params.clone() };
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let state = &mut *guard;
        state.loading.remove(name);
        state.failed.remove(name);
        state.infos.insert(name.to_string(), info.clone());
        let old = state
            .songs
            .insert(name.to_string(), Arc::new(SongData { sections, order, gain, params, controls }))
            .and_then(|old| state.retire(old));
        state.forget_missing(name);
        let swept = state.sweep();
        drop(guard);
        // The audio of a version replaced is freed here, not while the audio thread waits.
        drop((old, swept));
        self.ready.notify_all();
        Ok(info)
    }

    /// Free a song's rendered audio. If it is playing, it fades out quickly.
    /// Load it again to play it again.
    pub fn unload_song(&self, song: &str) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let removed = state.songs.remove(song);
        state.infos.remove(song);
        state.loading.remove(song);
        state.failed.remove(song);
        state.forget_waiting(song);
        let fade = (0.05 * state.sample_rate as f64) as usize;
        if state.current.as_ref().is_some_and(|c| c.song == song) {
            let mut current = state.current.take().unwrap();
            current.ended = true;
            current.fade_out(fade);
            state.tails.push(current);
        }
        let mut guard = state;
        let state = &mut *guard;
        for instance in state.tails.iter_mut().chain(state.stingers.iter_mut()).filter(|i| i.song == song) {
            instance.fade_out(fade);
        }
        // Its audio is freed here (or by a later call, once it has faded out), never while
        // the audio thread waits for the lock or by the audio thread itself.
        let removed = removed.and_then(|old| state.retire(old));
        let swept = state.sweep();
        drop(guard);
        drop((removed, swept));
    }

    /// Whether a song has finished rendering and can play without delay.
    pub fn is_ready(&self, song: &str) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.songs.contains_key(song) && !state.loading.contains_key(song)
    }

    /// Why the latest version of a song could not be rendered (a damaged sample file,
    /// say), or None. While it is set, a song that has no earlier version loaded cannot
    /// play: [`GameMusic::play`] says why. Loading the song again clears it.
    pub fn load_error(&self, song: &str) -> Option<String> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).failed.get(song).cloned()
    }

    /// Wait (up to `timeout`) for a song to finish rendering. False if it did not
    /// (still rendering, or it failed: see [`GameMusic::load_error`]).
    pub fn wait_until_ready(&self, song: &str, timeout: Duration) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let ready = |s: &State| s.songs.contains_key(song) && !s.loading.contains_key(song);
        let (state, _) = self
            .ready
            .wait_timeout_while(state, timeout, |s| !ready(s) && !(s.failed.contains_key(song) && !s.loading.contains_key(song)))
            .unwrap_or_else(PoisonError::into_inner);
        ready(&state)
    }

    /// What a loaded song contains: its sections, their intensity layers and
    /// timing, and its play order. None if no song of that name is loaded.
    pub fn song_info(&self, song: &str) -> Option<SongInfo> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).infos.get(song).cloned()
    }

    /// Play a song from its first section, following its `play` order (and starting
    /// over at the end). If music is playing, the song comes in at the next bar line.
    pub fn play(&self, song: &str) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let info = state.infos.get(song).ok_or_else(|| format!("No song called '{}' is loaded", song))?;
        if let Some(why) = state.unplayable(song) {
            return Err(why);
        }
        let first = info.order.first().cloned().ok_or_else(|| format!("Song '{}' has no sections", song))?;
        let when = if state.current.is_some() { When::NextBar } else { When::Now };
        let fade = (DEFAULT_SWITCH_FADE * state.sample_rate as f64) as usize;
        state.queue.clear();
        state.pending = Some(Pending { song: song.to_string(), section: first, when, fade, flow: Flow::Song });
        state.wake();
        Ok(())
    }

    /// Switch to a section (of the playing song, or `"song/section"` for another
    /// song) and repeat it until told otherwise. `fade` is in seconds: the crossfade
    /// for `When::Now`, and how quickly the old section fades at a bar or beat
    /// (0 uses a short default).
    pub fn go_to(&self, section: &str, when: When, fade: f32) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (song, section) = state.resolve(section)?;
        let seconds = if fade.is_finite() && fade > 0.0 {
            fade as f64
        } else if when == When::Now {
            0.5
        } else {
            DEFAULT_SWITCH_FADE
        };
        let fade = (seconds * state.sample_rate as f64) as usize;
        state.queue.clear();
        state.pending = Some(Pending { song, section, when, fade, flow: Flow::Loop });
        state.wake();
        Ok(())
    }

    /// After the current (or pending) section ends, play `section` next. Queued
    /// sections play in turn; the last one repeats.
    pub fn then(&self, section: &str) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let target = state.resolve(section)?;
        state.queue.push_back(target);
        state.flow = Flow::Loop;
        // A switch still waiting would set the flow when it starts: make it loop too,
        // or `play` then `then` would go on through the song's order after the queue.
        if let Some(p) = state.pending.as_mut() {
            p.flow = Flow::Loop;
        }
        Ok(())
    }

    /// Set the intensity (0-9; fractions blend a layer in part way). Parts with
    /// `layer N` play when the intensity is N or more. The change takes `seconds`.
    /// An intensity that is not a finite number is ignored.
    pub fn set_intensity(&self, intensity: f32, seconds: f32) {
        if !intensity.is_finite() {
            return;
        }
        let seconds = if seconds.is_finite() { seconds.max(0.005) } else { 0.005 };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.intensity = intensity.clamp(0.0, 9.0);
        state.layer_rate = 1.0 / (seconds as f64 * state.sample_rate as f64);
    }

    /// Move a parameter the song declares (`param danger`) to `value` (0-1) over `seconds`;
    /// what follows it (`ramp layer 2 volume 0 to 1 with danger`, `ramp mix lowpass 20000
    /// to 600 with underwater`) follows. A value stays when the song changes: songs that
    /// declare the same parameter share it. An error names the parameters loaded songs
    /// declare when none declares this one; a value that is not a finite number is ignored.
    pub fn set_param(&self, name: &str, value: f32, seconds: f32) -> Result<(), String> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let state = &mut *guard;
        // The default it glides from: the playing song's, else any loaded song's.
        let playing = state.current.as_ref().map(|c| c.song.clone()).or_else(|| state.pending.as_ref().map(|p| p.song.clone()));
        let declared = playing
            .and_then(|song| state.infos.get(&song))
            .filter(|info| info.params.iter().any(|p| p.name == name))
            .or_else(|| state.infos.values().find(|info| info.params.iter().any(|p| p.name == name)));
        let Some(info) = declared else {
            let mut known: Vec<&str> = state.infos.values().flat_map(|i| i.params.iter().map(|p| p.name.as_str())).collect();
            known.sort_unstable();
            known.dedup();
            return Err(if known.is_empty() {
                format!("No loaded song declares parameter '{}' (a song declares one with: param {})", name, name)
            } else {
                format!("No loaded song declares parameter '{}'; they declare: {}", name, known.join(", "))
            });
        };
        if value.is_finite() {
            let params = info.params.clone();
            state.params.set(name, value, seconds, &params);
        }
        Ok(())
    }

    /// Play a section once on top of the music (a fanfare, a sting), starting at the
    /// given moment of the playing section.
    pub fn stinger(&self, section: &str, when: When) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (song, section) = state.resolve(section)?;
        state.pending_stingers.push((song, section, when));
        Ok(())
    }

    /// Overall volume (0-1 and up). A volume that is not a finite number is ignored.
    pub fn set_volume(&self, volume: f32) {
        if !volume.is_finite() {
            return;
        }
        self.state.lock().unwrap_or_else(PoisonError::into_inner).volume = volume.max(0.0);
    }

    /// Fade everything out over `seconds` and stop (at once if `seconds` is not a
    /// finite number).
    pub fn stop(&self, seconds: f32) {
        let seconds = if seconds.is_finite() { seconds.max(0.005) } else { 0.005 };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let samples = (seconds as f64 * state.sample_rate as f64).max(1.0);
        state.master_step = -1.0 / samples;
        state.pending = None;
        state.queue.clear();
    }

    /// What is playing: song, section, bar and beat, and the intensity. While a
    /// requested song waits for its first audio (or to finish rendering), this
    /// already names it.
    pub fn status(&self) -> Status {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // Songs unloaded while they still rang out are freed here, on the game's thread.
        let swept = state.sweep();
        let mut status = Self::status_of(&state);
        if let Some(info) = status.song.as_ref().and_then(|song| state.infos.get(song)) {
            status.params = info.params.iter().map(|p| (p.name.clone(), state.params.value(&p.name, &info.params))).collect();
        }
        drop(state);
        drop(swept);
        status
    }

    fn status_of(state: &State) -> Status {
        match &state.current {
            Some(i) => Status {
                song: Some(i.song.clone()),
                section: Some(i.section.name.clone()),
                bar: i.pos / i.section.bar.max(1) + 1,
                beat: (i.pos % i.section.bar.max(1)) / i.section.beat.max(1) + 1,
                intensity: state.intensity,
                playing: true,
                params: Vec::new(),
            },
            // Asked to play, waiting for the audio callback (or for rendering to finish).
            None => match &state.pending {
                Some(p) => Status {
                    song: Some(p.song.clone()),
                    section: Some(p.section.clone()),
                    bar: 1,
                    beat: 1,
                    intensity: state.intensity,
                    playing: true,
                    params: Vec::new(),
                },
                None => Status { intensity: state.intensity, ..Status::default() },
            },
        }
    }

    /// Produce the next `out.len() / channels` frames of music (interleaved; every
    /// channel gets the same signal). Call it from the game's audio callback.
    pub fn fill(&self, out: &mut [f32], channels: usize) {
        let channels = channels.max(1);
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        for frame in out.chunks_mut(channels) {
            let value = state.next_sample();
            for s in frame.iter_mut() {
                *s = value;
            }
        }
    }
}

impl State {
    /// `section` or `song/section` → (song, section), checked to exist.
    fn resolve(&self, target: &str) -> Result<(String, String), String> {
        let (song, section) = match target.split_once('/') {
            Some((song, section)) => (song.to_string(), section.to_string()),
            None => {
                let song = self
                    .current
                    .as_ref()
                    .map(|i| i.song.clone())
                    .or_else(|| self.pending.as_ref().map(|p| p.song.clone()))
                    .or_else(|| (self.infos.len() == 1).then(|| self.infos.keys().next().unwrap().clone()))
                    .ok_or_else(|| format!("Which song is '{}' in? Write it as song/{}", target, target))?;
                (song, target.to_string())
            }
        };
        let info = self.infos.get(&song).ok_or_else(|| format!("No song called '{}' is loaded", song))?;
        if let Some(why) = self.unplayable(&song) {
            return Err(why);
        }
        if !info.sections.iter().any(|s| s.name == section) {
            let names: Vec<&str> = info.sections.iter().map(|s| s.name.as_str()).collect();
            return Err(format!("Song '{}' has no section '{}'. Sections: {}", song, section, names.join(", ")));
        }
        Ok((song, section))
    }

    /// Why a song cannot play: its rendering failed and no earlier version is loaded.
    fn unplayable(&self, song: &str) -> Option<String> {
        let failed = self.failed.get(song)?;
        (!self.songs.contains_key(song) && !self.loading.contains_key(song)).then(|| failed.clone())
    }

    /// Forget every switch, queued section and stinger waiting for `song`.
    fn forget_waiting(&mut self, song: &str) {
        if self.pending.as_ref().is_some_and(|p| p.song == song) {
            self.pending = None;
        }
        self.pending_stingers.retain(|(s, _, _)| s != song);
        self.queue.retain(|(s, _)| s != song);
    }

    /// Forget the switch, queued sections and stingers naming a section `song` no
    /// longer has (its new version, just loaded, left it out).
    fn forget_missing(&mut self, song: &str) {
        let Some(data) = self.songs.get(song) else { return };
        let gone = |s: &str, section: &str| s == song && !data.sections.contains_key(section);
        if self.pending.as_ref().is_some_and(|p| gone(&p.song, &p.section)) {
            self.pending = None;
        }
        self.pending_stingers.retain(|(s, section, _)| !gone(s, section));
        self.queue.retain(|(s, section)| !gone(s, section));
    }

    /// Music asked for after a stop that is still fading: the level comes back up
    /// (quickly, without a click).
    fn wake(&mut self) {
        if self.master_step < 0.0 {
            self.master_step = 1.0 / (RESUME_SECONDS as f64 * self.sample_rate as f64).max(1.0);
        }
    }

    /// Whether any playing copy uses a section of `song`.
    fn sounding(&self, song: &SongData) -> bool {
        let instances = self.current.iter().chain(self.tails.iter()).chain(self.stingers.iter());
        instances.into_iter().any(|i| song.sections.values().any(|s| Arc::ptr_eq(s, &i.section)))
    }

    /// A song version taken out of `songs`: back to the caller to free (after the lock
    /// is let go) unless some of it still sounds, when it waits in `retired`.
    fn retire(&mut self, song: Arc<SongData>) -> Option<Arc<SongData>> {
        if self.sounding(&song) {
            self.retired.push(song);
            None
        } else {
            Some(song)
        }
    }

    /// Retired songs that no longer sound, for the caller to free after the lock is let go.
    fn sweep(&mut self) -> Vec<Arc<SongData>> {
        let (done, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.retired).into_iter().partition(|s| !self.sounding(s));
        self.retired = kept;
        done
    }

    fn section(&self, song: &str, section: &str) -> Option<Arc<RenderedSection>> {
        self.songs.get(song)?.sections.get(section).cloned()
    }

    /// Start `section` now, sending the current one to the tails (faded over
    /// `fade` samples, or left to ring out if it already ended).
    fn start(&mut self, song: &str, section: &str, fade: usize, crossfade: bool, order_index: Option<usize>) -> bool {
        let Some(rendered) = self.section(song, section) else { return false };
        if let Some(mut old) = self.current.take() {
            if !old.ended {
                old.fade_out(fade);
            }
            old.ended = true;
            self.tails.push(old);
            self.limit_tails();
        }
        let fade_in = if crossfade { fade } else { 0 };
        let level = self.songs.get(song).map_or(1.0, |s| s.gain) * rendered.level;
        self.current = Some(Instance::new(song, rendered, order_index, fade_in, level, &self.streams, self.sample_rate));
        true
    }

    /// Keep the sections ringing out to [`MAX_TAILS`]: the oldest beyond it fade out
    /// over 10 ms (only sections far shorter than their own ring get here).
    fn limit_tails(&mut self) {
        let fading = self.tails.iter().filter(|t| t.fade_step < 0.0).count();
        let excess = (self.tails.len() - fading).saturating_sub(MAX_TAILS);
        if excess > 0 {
            let fade = (0.01 * self.sample_rate as f64) as usize;
            for tail in self.tails.iter_mut().filter(|t| t.fade_step >= 0.0).take(excess) {
                tail.fade_out(fade);
            }
        }
    }

    /// Whether the current section is at a point where a `when` switch may happen.
    fn at_switch_point(&self, when: When) -> bool {
        match (&self.current, when) {
            (None, _) | (_, When::Now) => true,
            // The section's end is a bar line too (bar lengths are rounded to samples).
            (Some(i), When::NextBeat) => (i.pos % i.section.bar.max(1)) % i.section.beat.max(1) == 0 || i.pos == i.section.body,
            (Some(i), When::NextBar) => i.pos % i.section.bar.max(1) == 0 || i.pos == i.section.body,
            (Some(i), When::SectionEnd) => i.pos >= i.section.body,
        }
    }

    fn next_sample(&mut self) -> f32 {
        // Pending switch.
        if let Some(p) = &self.pending {
            let ready = self.songs.get(&p.song).is_some_and(|s| s.sections.contains_key(&p.section));
            if ready && self.at_switch_point(p.when) {
                let p = self.pending.take().unwrap();
                let order_index = (p.flow == Flow::Song)
                    .then(|| self.infos.get(&p.song).and_then(|i| i.order.iter().position(|s| *s == p.section)).unwrap_or(0));
                self.flow = p.flow;
                self.start(&p.song, &p.section, p.fade, p.when == When::Now, order_index);
            }
        }
        // Stingers waiting for their moment.
        if !self.pending_stingers.is_empty() {
            let mut i = 0;
            while i < self.pending_stingers.len() {
                // Looked at in place: this runs every sample while a stinger waits.
                let (song, section, when) = &self.pending_stingers[i];
                let ready = if self.at_switch_point(*when) { self.section(song, section) } else { None };
                if let Some(ready) = ready {
                    let (song, _, _) = self.pending_stingers.remove(i);
                    let level = self.songs.get(&song).map_or(1.0, |s| s.gain) * ready.level;
                    let instance = Instance::new(&song, ready, None, 0, level, &self.streams, self.sample_rate);
                    self.stingers.push(instance);
                } else {
                    i += 1;
                }
            }
        }
        // The current section reached its end: what comes next. A switch still waiting
        // (for its moment, or for its song to finish rendering) leaves the music going.
        let reached_end = self.current.as_ref().is_some_and(|c| c.pos >= c.section.body && !c.ended);
        if reached_end {
            // A queued section that is not there and is not coming (its song is not
            // loading) is dropped, not waited for.
            while self
                .queue
                .front()
                .is_some_and(|(song, section)| self.section(song, section).is_none() && !self.loading.contains_key(song))
            {
                self.queue.pop_front();
            }
            let current = self.current.as_ref().unwrap();
            let queued = self.queue.front().cloned();
            let next = if let Some((song, section)) = queued.clone() {
                Some((song, section, None))
            } else if self.flow == Flow::Song {
                let order = self.infos.get(&current.song).map(|i| i.order.clone()).unwrap_or_default();
                let index = current.order_index.map_or(0, |i| (i + 1) % order.len().max(1));
                order.get(index).cloned().map(|s| (current.song.clone(), s, Some(index)))
            } else {
                Some((current.song.clone(), current.section.name.clone(), None))
            };
            // A section still rendering (a song loading, or reloaded with a new order) is
            // not there yet: play this one again and try once more at its end.
            let next = match next {
                Some((song, section, index)) if self.section(&song, &section).is_some() => {
                    if queued.is_some() {
                        self.queue.pop_front();
                    }
                    Some((song, section, index))
                }
                Some(_) => Some((current.song.clone(), current.section.name.clone(), current.order_index)),
                None => None,
            };
            if let Some((song, section, index)) = next {
                // Not a cut: the old copy rings on as a tail.
                if let Some(c) = self.current.as_mut() {
                    c.ended = true;
                }
                if !self.start(&song, &section, 0, false, index) {
                    // Not rendered (cannot happen for a loaded song): stop cleanly.
                    if let Some(old) = self.current.take() {
                        self.tails.push(old);
                    }
                }
            }
        }

        // Intensity: each layer's gain moves towards its target.
        for (layer, gain) in self.layer_gains.iter_mut().enumerate() {
            let target = if layer == 0 { 1.0 } else { (self.intensity as f64 - layer as f64 + 1.0).clamp(0.0, 1.0) };
            if *gain < target {
                *gain = (*gain + self.layer_rate).min(target);
            } else if *gain > target {
                *gain = (*gain - self.layer_rate).max(target);
            }
        }

        // The mix the parameters make: every MIX_BLOCK samples, gliding in between.
        if self.mix.count == 0 {
            let seconds = MIX_BLOCK as f32 / self.sample_rate as f32;
            self.params.advance(seconds);
            let song = self.current.as_ref().and_then(|c| self.songs.get(&c.song));
            let target = match song {
                Some(song) if !song.controls.is_empty() => self.params.mix(&song.controls, &song.params),
                _ => MixState::default(),
            };
            self.mix.from = self.mix.to;
            self.mix.to = target;
            self.mix.filter.set(target.lowpass, target.highpass, self.sample_rate);
        }
        self.mix.count = (self.mix.count + 1) % MIX_BLOCK;
        let t = if self.mix.count == 0 { 1.0 } else { self.mix.count as f32 / MIX_BLOCK as f32 };
        let (from, to) = (&self.mix.from, &self.mix.to);
        let mut layer_gains = [0.0f32; 10];
        for (i, g) in layer_gains.iter_mut().enumerate() {
            *g = self.layer_gains[i] as f32 * (from.layers[i] + (to.layers[i] - from.layers[i]) * t);
        }
        let mix_volume = from.volume + (to.volume - from.volume) * t;
        let mut sum = 0.0f32;
        let mut underruns = 0u64;
        for instance in self.current.iter_mut().chain(self.tails.iter_mut()) {
            let g = instance.gain as f32 * instance.level;
            sum += instance.sample(&layer_gains, false, &mut underruns) * g;
        }
        for instance in self.stingers.iter_mut() {
            let g = instance.level;
            sum += instance.sample(&layer_gains, true, &mut underruns) * g;
        }
        if underruns > 0 {
            self.underruns.fetch_add(underruns, Ordering::Relaxed);
        }

        // Advance everything.
        for instance in self.current.iter_mut().chain(self.tails.iter_mut()).chain(self.stingers.iter_mut()) {
            instance.pos += 1;
            instance.gain = (instance.gain + instance.fade_step).clamp(0.0, 1.0);
            if instance.fade_step > 0.0 && instance.gain >= 1.0 {
                instance.fade_step = 0.0;
            }
        }
        self.tails.retain(|i| !i.finished());
        self.stingers.retain(|i| !i.finished());
        if self.master_step != 0.0 {
            self.master = (self.master + self.master_step).clamp(0.0, 1.0);
            if self.master_step > 0.0 && self.master >= 1.0 {
                // Back at full level after a stop was taken back.
                self.master_step = 0.0;
            } else if self.master <= 0.0 {
                self.current = None;
                self.tails.clear();
                self.stingers.clear();
                self.pending_stingers.clear();
                self.master_step = 0.0;
                self.master = 1.0;
            }
        }
        let sum = self.mix.filter.step(sum);
        soft_clip(sum / 32768.0 * mix_volume * self.volume * self.master as f32)
    }
}

/// Samples between two looks at the parameters (the mix's volumes glide in between).
const MIX_BLOCK: usize = 32;

/// The mix the game's parameters make, as the player runs it.
#[derive(Default)]
struct MixRun {
    /// The mix at the start and end of this block.
    from: MixState,
    to: MixState,
    filter: crate::effects::MixFilter,
    /// Samples into the block.
    count: usize,
}

/// A WAV file as 16-bit samples at `target` Hz.
/// The file's own rate counts (song.json's is for the timing); it must be mono, as exported.
fn read_wav_i16(file: &Path, target: u32) -> Result<Vec<i16>, String> {
    let mut reader = hound::WavReader::open(file).map_err(|e| format!("Cannot read {}: {}", file.display(), e))?;
    let spec = reader.spec();
    // It plays at its own rate, resampled: a rate salt plays, so a header claiming 1 Hz
    // cannot make it grow 48000 times.
    let (rate, rates) = (spec.sample_rate, crate::driver::SAMPLE_RATES);
    if !rates.contains(&rate) {
        return Err(format!("{} is at {} Hz: stems run from {} to {} Hz", file.display(), rate, rates.start(), rates.end()));
    }
    if spec.channels != 1 {
        return Err(format!("{} has {} channels; exported stems are mono", file.display(), spec.channels));
    }
    Ok(match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Int, 16) if rate == target => reader.samples::<i16>().filter_map(Result::ok).collect(),
        (format, bits) => {
            let floats: Vec<f32> = match format {
                hound::SampleFormat::Float => reader.samples::<f32>().filter_map(Result::ok).collect(),
                hound::SampleFormat::Int => {
                    let full = (1i64 << (bits - 1)) as f32;
                    reader.samples::<i32>().filter_map(Result::ok).map(|v| v as f32 / full).collect()
                }
            };
            let floats = if rate == target { floats } else { crate::music::resample(&floats, rate, target) };
            to_i16(&floats, 1.0)
        }
    })
}

fn to_i16(audio: &[f32], gain: f32) -> Vec<i16> {
    audio.iter().map(|s| (s * gain * 32767.0).round().clamp(-32768.0, 32767.0) as i16).collect()
}

/// Keep overlapping sections and stingers from clipping: unchanged below 0.9,
/// then a gentle knee towards 1.
fn soft_clip(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.9 {
        x
    } else if a.is_nan() {
        0.0
    } else {
        x.signum() * (0.9 + 0.1 * ((a - 0.9) / 0.1).tanh())
    }
}

fn song_info(name: &str, engine: &MusicEngine, warnings: Vec<String>) -> SongInfo {
    let sections = top_sections(engine)
        .into_iter()
        .filter_map(|s| {
            let timing: SectionTiming = engine.section_timing(&s)?;
            Some(SectionInfo {
                layers: engine.section_layers(&s),
                bpm: timing.bpm,
                bars: timing.bars * timing.loops.max(1),
                seconds: timing.seconds(),
                name: s,
            })
        })
        .collect();
    let mut order = engine.play_order.clone();
    if order.is_empty() {
        order = top_sections(engine);
    }
    SongInfo { name: name.to_string(), sections, order, warnings, params: engine.params.clone() }
}

fn top_sections(engine: &MusicEngine) -> Vec<String> {
    engine.section_order.iter().filter(|n| engine.sections.get(*n).is_some_and(|s| s.parent.is_none())).cloned().collect()
}

/// Render a song's sections (one WAV per section and layer) into `dir` with a
/// `song.json` manifest, for [`GameMusic::load_rendered`]. Returns the files written.
pub fn export_song(engine: &MusicEngine, sample_rate: u32, dir: &Path) -> Result<Vec<PathBuf>, String> {
    // Never through a symbolic link: the folder and each file in it must be plain.
    if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{} is a symbolic link; salt writes only to plain files", dir.display()));
    }
    // Stems are named after their sections, and macOS and Windows see `Boss-layer0.wav` and
    // `boss-layer0.wav` as one file: the second would overwrite the first.
    let mut names: HashMap<String, String> = HashMap::new();
    for name in top_sections(engine) {
        if let Some(other) = names.insert(name.to_lowercase(), name.clone()) {
            return Err(format!(
                "sections '{}' and '{}' differ only in case, so their stems would be one file on macOS and Windows: rename one",
                other, name
            ));
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {}", dir.display(), e))?;
    let (manifest, stems) = export_data(engine, sample_rate);
    let mut written = Vec::new();
    let files = || manifest["sections"].as_array().into_iter().flatten().flat_map(|s| s["stems"].as_array().into_iter().flatten());
    // Write over an earlier export, never over WAV files salt did not write: a folder
    // with stems in it is salt's only if its song.json is.
    if !salt_wrote_manifest(&dir.join("song.json")) {
        if let Some(theirs) = files().map(|stem| dir.join(stem["file"].as_str().unwrap_or_default())).find(|p| p.exists()) {
            return Err(format!(
                "{} exists and salt did not write it (the folder has no song.json from salt); choose another folder",
                theirs.display()
            ));
        }
    }
    for (stem, audio) in files().zip(&stems) {
        let path = dir.join(stem["file"].as_str().unwrap_or_default());
        // 16-bit at the section's full scale; "level" in the manifest sets the song's balance.
        let spec = hound::WavSpec { channels: 1, sample_rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        crate::music::save_file(&path, true, |file| {
            let mut writer = hound::WavWriter::new(file, spec).map_err(std::io::Error::other)?;
            crate::music::write_i16(&mut writer, audio.iter().copied(), audio.len())?;
            writer.finalize().map_err(std::io::Error::other)
        })?;
        written.push(path);
    }
    let path = dir.join("song.json");
    let text = serde_json::to_string_pretty(&manifest).unwrap();
    crate::music::save_file(&path, true, |file| std::io::Write::write_all(file, text.as_bytes()))?;
    written.push(path);
    Ok(written)
}

/// Whether `path` is a song.json that salt's [`export_song`] wrote: a regular file of
/// at most 1 MB naming the format.
pub(crate) fn salt_wrote_manifest(path: &Path) -> bool {
    crate::sampler::read_file(path, 1 << 20)
        .is_ok_and(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).is_ok_and(|v| v["format"] == "salt-rendered-song"))
}

/// A song as a game plays it: the song.json manifest and every stem's audio (16-bit mono),
/// in the order the manifest's sections list their stems. [`export_song`] writes these as
/// files; a web page gets them from salt.wasm.
pub(crate) fn export_data(engine: &MusicEngine, sample_rate: u32) -> (serde_json::Value, Vec<Arc<Vec<i16>>>) {
    let data = render_song(engine, sample_rate);
    let mut audio = Vec::new();
    let mut sections_json = Vec::new();
    for name in top_sections(engine) {
        let Some(section) = data.sections.get(&name) else { continue };
        let timing = engine.section_timing(&name);
        let mut stems = Vec::new();
        for (layer, stem) in &section.stems {
            let Stem::Memory(samples) = stem else { continue };
            stems.push(serde_json::json!({ "layer": layer, "file": format!("{}-layer{}.wav", name, layer) }));
            audio.push(samples.clone());
        }
        sections_json.push(serde_json::json!({
            "name": name,
            "body": section.body,
            "bar": section.bar,
            "beat": section.beat,
            "level": section.level,
            "bpm": timing.map(|t| t.bpm).unwrap_or(120.0),
            "bars": timing.map(|t| t.bars * t.loops.max(1)).unwrap_or(1),
            "stems": stems,
        }));
    }
    let manifest = serde_json::json!({
        "format": "salt-rendered-song",
        "version": 1,
        "sample_rate": sample_rate,
        "gain": data.gain,
        "order": data.order,
        "sections": sections_json,
    });
    let mut manifest = manifest;
    if !data.params.is_empty() {
        manifest["params"] = data.params.iter().map(|p| serde_json::json!({ "name": p.name, "default": p.default })).collect();
        manifest["controls"] = data.controls.iter().map(Control::to_json).collect();
    }
    (manifest, audio)
}

/// A song.json number that must be finite and above 0 (`default` when absent).
fn positive(value: &serde_json::Value, default: f64) -> Option<f64> {
    match value {
        serde_json::Value::Null => Some(default),
        v => v.as_f64().filter(|x| x.is_finite() && *x > 0.0),
    }
}

/// A song.json number that must be finite and 0 or more (`default` when absent).
fn non_negative(value: &serde_json::Value, default: f64) -> Option<f64> {
    match value {
        serde_json::Value::Null => Some(default),
        v => v.as_f64().filter(|x| x.is_finite() && *x >= 0.0),
    }
}

/// Render every section of a song, one buffer per intensity layer, at one level.
fn render_song(engine: &MusicEngine, sample_rate: u32) -> SongData {
    let sr = sample_rate as f64;
    let mut sections = HashMap::new();
    let mut rendered_sections: Vec<(RenderedSection, f32)> = Vec::new();
    let mut peak = 0.0f32;
    for name in top_sections(engine) {
        let Some(timing) = engine.section_timing(&name) else { continue };
        // A section's layers render side by side (each is independent).
        let stems: Vec<(u8, Vec<f32>)> = crate::reverb::side_by_side(&engine.section_layers(&name), |&layer| {
            let options = RenderOptions {
                seamless_loop: false,
                normalize: false,
                sections: Some(vec![name.clone()]),
                layer: Some(layer),
                stereo: false,
            };
            (layer, engine.render_with(sample_rate, &options).samples)
        });
        // The section's loudest moment with every layer playing: it is stored at
        // full scale straight away (only one section is ever held as floats).
        let length = stems.iter().map(|(_, s): &(u8, Vec<f32>)| s.len()).max().unwrap_or(0);
        let mut section_peak = 0.0f32;
        for i in 0..length {
            let v: f32 = stems.iter().map(|(_, s)| s.get(i).copied().unwrap_or(0.0)).sum();
            section_peak = section_peak.max(v.abs());
        }
        peak = peak.max(section_peak);
        let scale = if section_peak > 1e-6 { 0.99 / section_peak } else { 1.0 };
        let stems = stems.into_iter().map(|(layer, audio)| (layer, Stem::Memory(Arc::new(to_i16(&audio, scale))))).collect();
        let bar = (timing.bar_seconds * sr).round() as usize;
        // A beat of the time signature: a quarter in 4/4, an eighth in 6/8 and 7/8.
        let beats = engine.sections.get(&name).map_or(4.0, |s| s.time_signature.0).max(1.0);
        let beat = (timing.bar_seconds / beats * sr).round() as usize;
        let body = (timing.seconds() * sr).round() as usize;
        rendered_sections.push((RenderedSection { name, body, bar, beat, stems, length, level: 1.0 }, section_peak));
    }
    // The song's loudest section plays at 0.89; the others keep their place below it.
    for (mut section, section_peak) in rendered_sections {
        section.level = if peak > 1e-6 { 0.89 * section_peak / (0.99 * peak) } else { 1.0 };
        sections.insert(section.name.clone(), Arc::new(section));
    }
    let gain = 1.0;
    let mut order = engine.play_order.clone();
    if order.is_empty() {
        order = top_sections(engine);
    }
    SongData { sections, order, gain, params: engine.params.clone(), controls: engine.controls.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SONG: &str = "bpm 120
section calm
  piano q1 q3 q5 q8 |
  kick layer 1 \"x.x.\"
  strings layer 2 w1 & 3 & 5 |
end_section
section duel
  square q8 q8 q5 q5 |
  snare \"..x.\"
end_section
section fanfare
  bell e8 e8 h12 q_ |
end_section
play calm, duel
";

    fn player() -> GameMusic {
        let music = GameMusic::new(8_000);
        let info = music.load_song_with("school", SONG, None, false).unwrap();
        assert_eq!(info.order, vec!["calm", "duel"]);
        assert_eq!(info.sections.iter().find(|s| s.name == "calm").unwrap().layers, vec![0, 1, 2]);
        assert!(music.wait_until_ready("school", crate::TEST_WAIT), "{:?}", music.load_error("school"));
        music
    }

    fn run(music: &GameMusic, seconds: f64) -> Vec<f32> {
        let mut out = vec![0.0f32; (seconds * 8_000.0) as usize];
        music.fill(&mut out, 1);
        out
    }

    #[test]
    fn test_plays_sections_in_order_and_loops() {
        let music = player();
        music.play("school").unwrap();
        let audio = run(&music, 0.5);
        assert!(audio.iter().any(|s| s.abs() > 0.01), "sound starts at once");
        assert_eq!(music.status().section.as_deref(), Some("calm"));
        run(&music, 2.0); // one 4/4 bar at 120 bpm is 2 s
        assert_eq!(music.status().section.as_deref(), Some("duel"));
        run(&music, 2.0);
        assert_eq!(music.status().section.as_deref(), Some("calm"), "the play order starts over");
    }

    #[test]
    fn test_go_to_waits_for_the_bar_line() {
        let music = player();
        music.go_to("school/calm", When::Now, 0.0).unwrap();
        run(&music, 0.5);
        music.go_to("fanfare", When::NextBar, 0.0).unwrap();
        run(&music, 1.0);
        assert_eq!(music.status().section.as_deref(), Some("calm"), "still in the bar");
        run(&music, 0.6);
        assert_eq!(music.status().section.as_deref(), Some("fanfare"));
        // A section reached with go_to repeats.
        run(&music, 4.0);
        assert_eq!(music.status().section.as_deref(), Some("fanfare"));
    }

    #[test]
    fn test_intensity_brings_in_layers() {
        let loudness = |intensity: f32| {
            let music = player();
            music.set_intensity(intensity, 0.01);
            music.go_to("school/calm", When::Now, 0.01).unwrap();
            let audio = run(&music, 1.5);
            audio.iter().map(|s| (*s as f64).powi(2)).sum::<f64>()
        };
        let (calm, kick, full) = (loudness(0.0), loudness(1.0), loudness(2.0));
        assert!(kick > calm * 1.05 && full > kick * 1.05, "{} {} {}", calm, kick, full);
    }

    const PARAM_SONG: &str = "bpm 120
param danger
param underwater 0.25
ramp layer 1 volume 0 to 1 with danger
ramp mix lowpass 20000 to 300 with underwater
section calm
  piano q1 q3 q5 q8 |
  hihat \"xxxxxxxx\"
  strings layer 1 w1 & 3 & 5 |
end_section
";

    fn param_player() -> GameMusic {
        let music = GameMusic::new(8_000);
        let info = music.load_song_with("school", PARAM_SONG, None, false).unwrap();
        assert_eq!(info.params, vec![Param { name: "danger".into(), default: 0.0 }, Param { name: "underwater".into(), default: 0.25 }]);
        assert!(music.wait_until_ready("school", crate::TEST_WAIT), "{:?}", music.load_error("school"));
        music.set_intensity(1.0, 0.01);
        music.go_to("school/calm", When::Now, 0.01).unwrap();
        music
    }

    fn energy(audio: &[f32]) -> f64 {
        audio.iter().map(|s| (*s as f64).powi(2)).sum()
    }

    /// The share of the energy above about 1 kHz at 8 kHz (in the change from sample to sample).
    fn brightness(audio: &[f32]) -> f64 {
        let changes: Vec<f32> = audio.windows(2).map(|w| w[1] - w[0]).collect();
        energy(&changes) / energy(audio).max(1e-12)
    }

    #[test]
    fn test_params_move_layers_and_the_mix() {
        // Danger at 0 holds the hi-hat's layer down, whatever the intensity.
        let music = param_player();
        let quiet = energy(&run(&music, 1.0));
        music.set_param("danger", 1.0, 0.01).unwrap();
        run(&music, 0.1);
        let loud = energy(&run(&music, 1.0));
        assert!(loud > quiet * 1.2, "{} {}", quiet, loud);
        let status = music.status();
        assert_eq!(status.params, vec![("danger".to_string(), 1.0), ("underwater".to_string(), 0.25)]);

        // Underwater closes a low-pass over the whole mix.
        let music = param_player();
        music.set_param("danger", 1.0, 0.01).unwrap();
        run(&music, 0.1);
        let open = brightness(&run(&music, 1.0));
        music.set_param("underwater", 1.0, 0.05).unwrap();
        run(&music, 0.1);
        let closed = brightness(&run(&music, 1.0));
        assert!(closed < open * 0.5, "{} {}", open, closed);

        // A parameter glides: halfway through a 1-second move it is about halfway.
        music.set_param("underwater", 0.0, 1.0).unwrap();
        run(&music, 0.5);
        let halfway = music.status().params[1].1;
        assert!((halfway - 0.5).abs() < 0.05, "{}", halfway);

        // Names no song declares are refused, saying which there are.
        let error = music.set_param("dangr", 1.0, 0.0).unwrap_err();
        assert!(error.contains("danger") && error.contains("underwater"), "{}", error);
        assert!(music.set_param("danger", f32::NAN, 0.0).is_ok());
        assert_eq!(music.status().params[0].1, 1.0);
    }

    #[test]
    fn test_params_survive_export() {
        let compiled = driver::compile_with(PARAM_SONG, None, false, None, false);
        assert!(compiled.ok());
        let dir = std::env::temp_dir().join(format!("salt_export_params_{}", std::process::id()));
        export_song(&compiled.song, 8_000, &dir).unwrap();
        let music = GameMusic::new(8_000);
        let info = music.load_rendered("school", &dir).unwrap();
        assert_eq!(info.params.len(), 2);
        music.set_intensity(1.0, 0.01);
        music.play("school").unwrap();
        let quiet = energy(&run(&music, 1.0));
        music.set_param("danger", 1.0, 0.01).unwrap();
        run(&music, 0.1);
        assert!(energy(&run(&music, 0.9)) > quiet * 1.2);

        let good = std::fs::read_to_string(dir.join("song.json")).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(&good).unwrap();
        assert_eq!(manifest["controls"][0]["target"], "layer");
        let broken = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut m = manifest.clone();
            change(&mut m);
            std::fs::write(dir.join("song.json"), m.to_string()).unwrap();
            GameMusic::new(8_000).load_rendered("bad", &dir).unwrap_err()
        };
        assert!(broken(&|m| m["params"][0]["default"] = 2.0.into()).contains("parameter"));
        assert!(broken(&|m| m["controls"][0]["setting"] = "pan".into()).contains("control"));
        assert!(broken(&|m| m["controls"][0]["param"] = "nobody".into()).contains("nobody"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_unknown_names_and_errors_explain_themselves() {
        let music = player();
        let error = music.go_to("school/boss", When::Now, 0.0).unwrap_err();
        assert!(error.contains("no section 'boss'") && error.contains("calm"), "{}", error);
        assert!(music.play("forest").unwrap_err().contains("No song"));
        let error = music.load_song("broken", "section a\n  piano q1 q9q\nend_section", None).unwrap_err();
        assert!(error.contains("line 2"), "{}", error);
    }

    #[test]
    fn test_stinger_and_stop() {
        let music = player();
        music.go_to("school/calm", When::Now, 0.01).unwrap();
        run(&music, 0.3);
        music.stinger("fanfare", When::NextBeat).unwrap();
        run(&music, 0.5);
        assert_eq!(music.status().section.as_deref(), Some("calm"), "a stinger plays on top");
        music.stop(0.1);
        run(&music, 0.2);
        assert!(!music.status().playing);
        assert!(run(&music, 0.2).iter().all(|s| *s == 0.0));
    }

    #[test]
    fn test_fill_is_cheap() {
        let music = player();
        music.set_intensity(2.0, 0.5);
        music.play("school").unwrap();
        let mut buffer = vec![0.0f32; 512 * 2];
        // A minute of stereo audio, three times; the fastest counts. Other tests render
        // songs on every core meanwhile, and a busy moment says nothing about what fill costs.
        let blocks = 8_000 * 60 / 512;
        let seconds = (0..3)
            .map(|_| {
                let clock = std::time::Instant::now();
                for _ in 0..blocks {
                    music.fill(&mut buffer, 2);
                }
                clock.elapsed().as_secs_f64()
            })
            .fold(f64::INFINITY, f64::min);
        eprintln!("fill: a minute of audio in {:.1} ms", seconds * 1000.0);
        // About 0.13 s optimized. An unoptimized build on a shared CI runner can take 15 times
        // that, which is still far faster than the minute it plays.
        let limit = if cfg!(debug_assertions) { 10.0 } else { 2.0 };
        assert!(seconds < limit, "{:.3}s", seconds);
    }

    #[cfg(unix)]
    #[test]
    fn test_export_never_writes_through_a_symbolic_link() {
        let compiled = driver::compile_with(SONG, None, false, None, false);
        let base = std::env::temp_dir().join(format!("salt_export_link_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("out")).unwrap();
        std::fs::write(base.join("victim.txt"), "keep").unwrap();
        std::os::unix::fs::symlink(base.join("victim.txt"), base.join("out/song.json")).unwrap();
        let err = export_song(&compiled.song, 8_000, &base.join("out")).unwrap_err();
        assert!(err.contains("symbolic link"), "{}", err);
        assert_eq!(std::fs::read_to_string(base.join("victim.txt")).unwrap(), "keep");
        std::os::unix::fs::symlink(base.join("out"), base.join("linked")).unwrap();
        assert!(export_song(&compiled.song, 8_000, &base.join("linked")).unwrap_err().contains("symbolic link"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_export_and_load_rendered() {
        let compiled = driver::compile_with(SONG, None, false, None, false);
        assert!(compiled.ok());
        let dir = std::env::temp_dir().join(format!("salt_export_test_{}", std::process::id()));
        let files = export_song(&compiled.song, 8_000, &dir).unwrap();
        assert!(files.iter().any(|f| f.ends_with("calm-layer2.wav")) && files.iter().any(|f| f.ends_with("song.json")));

        // Load at another rate: positions scale with it.
        let music = GameMusic::new(16_000);
        let info = music.load_rendered("school", &dir).unwrap();
        assert_eq!(info.order, vec!["calm", "duel"]);
        assert!(music.is_ready("school"));
        music.play("school").unwrap();
        let mut out = vec![0.0f32; 16_000 * 3];
        music.fill(&mut out, 1);
        assert!(out.iter().any(|s| s.abs() > 0.01));
        assert_eq!(music.status().section.as_deref(), Some("duel"), "2 s per section at 120 bpm");

        // A damaged or hostile song.json is refused.
        let good = std::fs::read_to_string(dir.join("song.json")).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(&good).unwrap();
        let broken = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut m = manifest.clone();
            change(&mut m);
            std::fs::write(dir.join("song.json"), m.to_string()).unwrap();
            GameMusic::new(16_000).load_rendered("bad", &dir).unwrap_err()
        };
        assert!(broken(&|m| m["sample_rate"] = 0.into()).contains("sample_rate"));
        assert!(broken(&|m| m["sections"][0]["bars"] = 0.into()).contains("bars"));
        assert!(broken(&|m| m["sections"][0]["bpm"] = (-120.0).into()).contains("bpm"));
        assert!(broken(&|m| m["sections"][0]["bar"] = 0.into()).contains("\"bar\""));
        assert!(broken(&|m| m["sections"][0]["stems"][0]["file"] = "../../etc/passwd".into()).contains("outside its folder"));
        assert!(broken(&|m| m["sections"][0]["stems"][0]["file"] = "/etc/passwd".into()).contains("outside its folder"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_unload_frees_and_stops() {
        let music = player();
        music.play("school").unwrap();
        run(&music, 0.5);
        music.unload_song("school");
        run(&music, 0.2);
        assert!(!music.status().playing);
        assert!(run(&music, 0.2).iter().all(|s| *s == 0.0));
        assert!(music.play("school").unwrap_err().contains("No song"));
    }

    #[test]
    fn test_streaming_matches_memory() {
        let compiled = driver::compile_with(SONG, None, false, None, false);
        let dir = std::env::temp_dir().join(format!("salt_stream_test_{}", std::process::id()));
        export_song(&compiled.song, 8_000, &dir).unwrap();

        let script = |music: &GameMusic| -> Vec<f32> {
            music.play("school").unwrap();
            let mut out = Vec::new();
            let mut block = vec![0.0f32; 256];
            for i in 0..(8_000 * 7 / 256) {
                match i {
                    20 => music.set_intensity(2.0, 0.2),
                    40 => music.go_to("fanfare", When::NextBar, 0.0).unwrap(),
                    120 => music.stinger("calm", When::NextBeat).unwrap(),
                    160 => music.go_to("duel", When::Now, 0.3).unwrap(),
                    _ => {}
                }
                music.fill(&mut block, 1);
                out.extend_from_slice(&block);
                // A little slower than the test could go, still ~15x real time.
                std::thread::sleep(Duration::from_millis(2));
            }
            out
        };
        let memory = GameMusic::new(8_000);
        memory.load_rendered("school", &dir).unwrap();
        let streamed = GameMusic::new(8_000);
        streamed.load_streamed("school", &dir).unwrap();
        let (a, b) = (script(&memory), script(&streamed));
        assert_eq!(streamed.underruns(), 0);
        assert!(a.iter().any(|s| s.abs() > 0.01));
        assert_eq!(a, b, "streaming plays exactly what memory plays");

        let other_rate = GameMusic::new(16_000);
        let error = other_rate.load_streamed("school", &dir).unwrap_err();
        assert!(error.contains("--rate 16000"), "{}", error);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_switch_waiting_for_its_song_keeps_the_music_going() {
        let music = player();
        music.go_to("school/calm", When::Now, 0.01).unwrap();
        run(&music, 0.5);
        // Asked for a song that is still rendering: calm keeps looping meanwhile.
        music.state.lock().unwrap().pending =
            Some(Pending { song: "still_rendering".into(), section: "x".into(), when: When::NextBar, fade: 100, flow: Flow::Loop });
        let audio = run(&music, 4.0);
        let late = &audio[8_000 * 2..];
        assert!(late.iter().any(|s| s.abs() > 0.01), "calm plays on after its end");
        assert_eq!(music.status().section.as_deref(), Some("calm"));
    }

    #[test]
    fn test_then_plays_a_section_of_another_song() {
        let music = player();
        music.load_song_with("other", "@salt 1\nsection boss\n  square wC5 |\nend\n", None, false).unwrap();
        assert!(music.wait_until_ready("other", crate::TEST_WAIT), "{:?}", music.load_error("other"));
        music.go_to("school/calm", When::Now, 0.01).unwrap();
        run(&music, 0.5);
        music.then("other/boss").unwrap();
        run(&music, 2.0);
        let status = music.status();
        assert_eq!((status.song.as_deref(), status.section.as_deref()), (Some("other"), Some("boss")));
    }

    #[test]
    fn test_then_right_after_play_repeats_the_queued_section() {
        let music = player();
        music.play("school").unwrap();
        music.then("fanfare").unwrap();
        // calm (2 s), then fanfare (2 s) over and over, not back to the song's order.
        run(&music, 7.0);
        assert_eq!(music.status().section.as_deref(), Some("fanfare"));
    }

    #[test]
    fn test_next_beat_follows_the_beats_of_each_bar() {
        // 7/8 at 120 bpm: a bar is 1.75 s of seven eighth-note beats (0.25 s each).
        let music = GameMusic::new(8_000);
        let song = "@salt 1\ntime_signature 7/8\nsection calm\n  sine eC4 _ _ _ _ _ _ | e_ _ _ _ _ _ eC4 |\nend\nsection hit\n  square sC6 _ _ _ _ _ _ _ _ _ _ _ _ _ |\nend\n";
        music.load_song_with("s", song, None, false).unwrap();
        assert!(music.wait_until_ready("s", crate::TEST_WAIT), "{:?}", music.load_error("s"));
        music.go_to("s/calm", When::Now, 0.0001).unwrap();
        run(&music, 1.7);
        music.stinger("hit", When::NextBeat).unwrap();
        let audio = run(&music, 0.5);
        let first = audio.iter().position(|s| s.abs() > 0.02).unwrap();
        // The next beat is bar 2's downbeat at 1.75 s (not 2.0 s, a quarter-note grid from the start).
        assert!((1.7 + first as f64 / 8_000.0 - 1.75).abs() < 0.002, "{}", first);
        assert_eq!(music.status().beat, 2, "2.2 s is the second eighth of bar 2");
    }

    #[test]
    fn test_a_render_that_fails_says_why() {
        let music = player();
        let info = music.song_info("school").unwrap();
        // A song with no earlier version: it cannot play, and every way of asking says why.
        let fresh = SongInfo { name: "fresh".into(), ..info.clone() };
        music.play("school").unwrap();
        run(&music, 0.1);
        music.render_in_background("fresh", fresh, |_| panic!("a damaged sample file"));
        music.go_to("fresh/duel", When::NextBar, 0.0).unwrap();
        let start = std::time::Instant::now();
        assert!(!music.wait_until_ready("fresh", crate::TEST_WAIT));
        assert!(start.elapsed() < crate::test_limit(10.0), "the wait ends when the render fails");
        assert!(music.load_error("fresh").unwrap().contains("a damaged sample file"));
        assert!(music.play("fresh").unwrap_err().contains("a damaged sample file"));
        assert!(music.go_to("fresh/calm", When::Now, 0.0).unwrap_err().contains("a damaged sample file"));
        run(&music, 2.5);
        assert_eq!(music.status().song.as_deref(), Some("school"), "the switch waiting for it was dropped");
        // A version that fails to replace a loaded one leaves that one playing.
        music.render_in_background("school", info, |_| panic!("out of samples"));
        assert!(music.wait_until_ready("school", crate::TEST_WAIT));
        assert!(music.load_error("school").unwrap().contains("out of samples"));
        music.play("school").unwrap();
        // Loading again clears the error.
        music.load_song_with("school", SONG, None, false).unwrap();
        assert!(music.load_error("school").is_none());
    }

    #[test]
    fn test_a_rate_out_of_range_is_clamped() {
        assert_eq!(GameMusic::new(0).sample_rate(), 8_000);
        assert_eq!(GameMusic::new(u32::MAX).sample_rate(), 192_000);
        assert_eq!(GameMusic::new(44_100).sample_rate(), 44_100);
    }

    #[test]
    fn test_music_after_a_stop_comes_back_without_a_jump() {
        let music = player();
        music.go_to("school/calm", When::Now, 0.01).unwrap();
        run(&music, 0.5);
        music.stop(1.0);
        run(&music, 0.5);
        let level = |m: &GameMusic| m.state.lock().unwrap().master;
        let halfway = level(&music);
        assert!((0.4..0.6).contains(&halfway), "{}", halfway);
        music.go_to("school/duel", When::Now, 0.01).unwrap();
        run(&music, 0.001);
        assert!(level(&music) < halfway + 0.1, "the level rises from where the stop left it, not at once");
        run(&music, 0.1);
        assert_eq!(level(&music), 1.0);
        assert!(music.status().playing);
    }

    /// An export of one section (`body` samples long) whose stem rings for `ring` samples.
    fn export_dir(tag: &str, body: u64, ring: usize, stem_rate: u32, channels: u16) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("salt_game_{}_{}", tag, std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let spec = hound::WavSpec { channels, sample_rate: stem_rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(dir.join("a.wav"), spec).unwrap();
        for i in 0..ring * channels as usize {
            w.write_sample(((i as f32 * 0.05).sin() * 8_000.0) as i16).unwrap();
        }
        w.finalize().unwrap();
        let manifest = serde_json::json!({
            "sample_rate": 8_000,
            "order": ["a"],
            "sections": [{ "name": "a", "body": body, "bar": body, "beat": body, "stems": [{ "layer": 0, "file": "a.wav" }] }],
        });
        std::fs::write(dir.join("song.json"), manifest.to_string()).unwrap();
        dir
    }

    #[test]
    fn test_exports_that_cannot_play_are_refused() {
        // A section shorter than 10 ms would start again on almost every sample.
        let dir = export_dir("short", 79, 800, 8_000, 1);
        let error = GameMusic::new(8_000).load_rendered("s", &dir).unwrap_err();
        assert!(error.contains("at least 10 ms"), "{}", error);
        let _ = std::fs::remove_dir_all(&dir);
        // Stems are mono, at their own rate when loaded into memory, at the song's when streamed.
        let dir = export_dir("stereo", 800, 800, 8_000, 2);
        assert!(GameMusic::new(8_000).load_rendered("s", &dir).unwrap_err().contains("channels"));
        let _ = std::fs::remove_dir_all(&dir);
        let dir = export_dir("rate", 800, 1600, 16_000, 1);
        let music = GameMusic::new(8_000);
        music.load_rendered("s", &dir).unwrap();
        assert_eq!(music.state.lock().unwrap().songs["s"].sections["a"].length, 800, "resampled from 16 kHz");
        let error = GameMusic::new(8_000).load_streamed("s", &dir).unwrap_err();
        assert!(error.contains("16000 Hz but song.json says 8000"), "{}", error);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_stem_rate_or_order_that_cannot_play_is_refused() {
        // A header claiming 1 Hz would be resampled to 8000 times its length.
        let dir = export_dir("tiny_rate", 800, 2_000, 1, 1);
        let error = GameMusic::new(8_000).load_rendered("s", &dir).unwrap_err();
        assert!(error.contains("stems run from"), "{}", error);
        let _ = std::fs::remove_dir_all(&dir);
        // An order naming a section the song does not have would play silence for ever.
        let dir = export_dir("order", 800, 800, 8_000, 1);
        let manifest = |order: serde_json::Value| {
            let mut m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("song.json")).unwrap()).unwrap();
            m["order"] = order;
            std::fs::write(dir.join("song.json"), m.to_string()).unwrap();
        };
        manifest(serde_json::json!(["intro", "a"]));
        let error = GameMusic::new(8_000).load_rendered("s", &dir).unwrap_err();
        assert!(error.contains("'intro'"), "{}", error);
        manifest(serde_json::json!([]));
        assert_eq!(GameMusic::new(8_000).load_rendered("s", &dir).unwrap().order, vec!["a"], "no order: each section in turn");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_queued_section_still_rendering_keeps_the_music_going() {
        let music = player();
        music.go_to("school/calm", When::Now, 0.01).unwrap();
        run(&music, 0.5);
        // A song that takes its time to render, queued to come next.
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let info = SongInfo { name: "slow".into(), ..music.song_info("school").unwrap() };
        music.render_in_background("slow", info, move |_| {
            let _ = wait.recv();
            panic!("not needed")
        });
        music.then("slow/duel").unwrap();
        let audio = run(&music, 4.0);
        assert!(audio[8_000 * 3..].iter().any(|s| s.abs() > 0.01), "calm plays on past its end");
        assert_eq!(music.status().section.as_deref(), Some("calm"));
        assert!(music.status().playing);
        assert_eq!(music.state.lock().unwrap().queue.len(), 1, "the queued section still waits its turn");
        let _ = go.send(());
    }

    #[test]
    fn test_a_reload_that_drops_a_queued_section_lets_the_music_move_on() {
        let music = player();
        music.go_to("school/calm", When::Now, 0.01).unwrap();
        run(&music, 0.5);
        music.then("school/duel").unwrap();
        music.stinger("school/duel", When::SectionEnd).unwrap();
        music.state.lock().unwrap().pending =
            Some(Pending { song: "school".into(), section: "duel".into(), when: When::SectionEnd, fade: 0, flow: Flow::Loop });
        // The song loaded again with `duel` renamed `fight`.
        music.load_song_with("school", &SONG.replace("duel", "fight"), None, false).unwrap();
        music.then("school/fight").unwrap();
        assert!(music.wait_until_ready("school", crate::TEST_WAIT));
        {
            let state = music.state.lock().unwrap();
            assert!(state.pending.is_none(), "the switch to a section that is gone is dropped");
            assert!(state.pending_stingers.is_empty(), "and so is the stinger");
            assert_eq!(state.queue, [("school".to_string(), "fight".to_string())]);
        }
        run(&music, 4.0);
        assert_eq!(music.status().section.as_deref(), Some("fight"));

        // A queued section that is not there, of a song not loading, is not waited for.
        music.state.lock().unwrap().queue.extend([("school".to_string(), "gone".to_string()), ("school".to_string(), "calm".to_string())]);
        run(&music, 4.0);
        assert_eq!(music.status().section.as_deref(), Some("calm"));
        assert!(music.state.lock().unwrap().queue.is_empty());
    }

    #[test]
    fn test_a_long_stop_fades_all_the_way() {
        let music = player();
        music.play("school").unwrap();
        run(&music, 0.5);
        // Over 5000 s each sample's step is 2.5e-8: less than an f32 can take from 1.0.
        music.stop(5_000.0);
        run(&music, 10.0);
        let master = music.state.lock().unwrap().master;
        assert!(master < 0.9995 && master > 0.99, "{}", master);
    }

    #[test]
    fn test_sections_named_alike_but_for_case_are_not_exported_over_each_other() {
        let compiled =
            driver::compile_with("@salt 1\nsection Boss\n  square wC5 |\nend\nsection boss\n  sine wC4 |\nend\n", None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let dir = std::env::temp_dir().join(format!("salt_export_case_{}", std::process::id()));
        let error = export_song(&compiled.song, 8_000, &dir).unwrap_err();
        assert!(error.contains("'Boss' and 'boss'"), "{}", error);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_sections_far_shorter_than_their_ring_keep_few_tails() {
        // 10 ms sections that ring for 1 s: a hundred copies a second would ring at once.
        let dir = export_dir("tails", 80, 8_000, 8_000, 1);
        let music = GameMusic::new(8_000);
        music.load_rendered("s", &dir).unwrap();
        music.play("s").unwrap();
        for _ in 0..50 {
            run(&music, 0.02);
            let tails = music.state.lock().unwrap().tails.len();
            assert!(tails <= MAX_TAILS + 8, "{} tails", tails);
        }
        assert!(run(&music, 0.1).iter().all(|s| s.is_finite()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
