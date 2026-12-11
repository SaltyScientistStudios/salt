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
use crate::rules::{self, Cause, Effect, RuleSet};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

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
    /// Its place in the song's sections (as its rules number them).
    index: u16,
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
    /// What the song does as the game reports what happens.
    rules: Option<Arc<RuleSet>>,
    /// The song's master bus (`master ...`) and its gain after the chain.
    master: Option<(crate::master::Master, f32)>,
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
    /// The events the game can report ([`GameMusic::trigger`]), the song's counters and
    /// the cues it can send ([`GameMusic::take_cues`]).
    pub events: Vec<String>,
    pub counters: Vec<String>,
    pub cues: Vec<String>,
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
    /// The playing song's counters.
    pub counters: Vec<(String, i32)>,
    /// Whether the playing song's rules are running (false when it has none, after
    /// `set_rules(false)`, after a stop until the next play or go_to, or after its rules
    /// failed: see `rules_error`).
    pub rules: bool,
    pub rules_error: Option<String>,
    /// Game calls dropped (the queue was full, or an event no playing song listens for).
    pub dropped_inputs: u64,
    /// Cues dropped because the game did not take them ([`GameMusic::take_cues`]).
    pub dropped_cues: u64,
}

/// A signal the song sent the game (`cue drop`), with where the music was.
#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub name: String,
    pub song: String,
    pub section: Option<String>,
    /// Bar and beat within the section, from 1.
    pub bar: usize,
    pub beat: usize,
    /// When it is heard, on the player's clock ([`GameMusic::clock`]), in seconds.
    pub at: f64,
}

/// One thing the rules did, for finding out why the music did what it did.
#[derive(Debug, Clone, PartialEq)]
pub struct TraceEntry {
    /// On the player's clock, in seconds.
    pub at: f64,
    pub song: String,
    pub section: Option<String>,
    pub bar: usize,
    /// The rule's line in the song.
    pub line: u32,
    /// What set it off: `event hit`, `bar 3`, `enter combat`, `a game call`, `time`.
    pub cause: String,
    /// What it did: `line 12 fires`, `go combat at bar`, `phase = 3`, `cue drop`.
    pub what: String,
    /// What came of it: `done`, `nothing to do: combat is playing`, `replaces line 14's switch`...
    pub outcome: String,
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
    /// The bar and beat it is in (from 1). Its last sample is the next section's start, so
    /// that, and the tail after it, still count as its last beat.
    fn place(&self) -> (usize, usize) {
        let pos = self.pos.min(self.section.body.saturating_sub(1));
        let bar = self.section.bar.max(1);
        (pos / bar + 1, (pos % bar) / self.section.beat.max(1) + 1)
    }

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
    /// The rule's line that asked for it (None: the game did).
    rule: Option<u32>,
}

/// A game call, waiting for its time on the player's clock.
enum Input {
    Play { song: String, first: String },
    GoTo { song: String, section: String, when: When, fade: usize },
    Then { song: String, section: String },
    Intensity { value: f32, seconds: f32 },
    Param { name: String, value: f32, seconds: f32, params: Vec<Param> },
    Stinger { song: String, section: String, when: When },
    Stop { seconds: f32 },
    Event(String),
    Rules(bool),
    ResetRules,
    Counter(String, i32),
    Seed(u32),
}

impl Input {
    /// The song and section it names, if any.
    fn section(&self) -> Option<(&str, &str)> {
        match self {
            Input::Play { song, first: section }
            | Input::GoTo { song, section, .. }
            | Input::Then { song, section }
            | Input::Stinger { song, section, .. } => Some((song, section)),
            _ => None,
        }
    }

    fn song(&self) -> Option<&str> {
        match self {
            Input::Play { song, .. } | Input::GoTo { song, .. } | Input::Then { song, .. } | Input::Stinger { song, .. } => Some(song),
            _ => None,
        }
    }
}

/// Game calls waiting at most at once (more are dropped and counted).
const MAX_INPUTS: usize = 1024;
/// Cues the game has not taken yet, at most.
const MAX_CUES: usize = 64;
/// Stingers waiting, and sounding, at most.
const MAX_STINGERS: usize = 8;
/// Things the rules did, kept for [`GameMusic::take_trace`].
const MAX_TRACE: usize = 256;

/// The running rules of the playing song.
struct Active {
    song: Arc<str>,
    engine: rules::Engine,
}

/// What came of an effect, for the trace.
#[derive(Debug, Clone, Copy)]
enum Outcome {
    Done,
    Nothing(&'static str),
    Refused(&'static str),
    Replaces(u32),
    Dropped(&'static str),
}

struct TraceRecord {
    at: u64,
    set: Arc<RuleSet>,
    song: Arc<str>,
    section: Option<u16>,
    bar: usize,
    cause: Cause,
    effect: Effect,
    outcome: Outcome,
}

struct CueRecord {
    set: Arc<RuleSet>,
    song: Arc<str>,
    cue: u16,
    section: Option<u16>,
    bar: usize,
    beat: usize,
    at: u64,
}

/// The player's clock as the game's thread sees it, without the lock: what `fill` had made
/// when it last returned, and when.
struct Clock {
    epoch: Instant,
    /// Samples made by the end of the last `fill`, the size of that fill, and when it ended
    /// (nanoseconds from `epoch`).
    made: AtomicU64,
    last_fill: AtomicU64,
    at: AtomicU64,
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
    /// The master bus of the song playing (which song: its data's address), if it has one.
    master_bus: Option<(usize, crate::master::MasterBus)>,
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
    /// Samples made so far: the clock inputs are stamped on.
    clock: u64,
    /// Game calls waiting for their time, in stamp order.
    inputs: VecDeque<(u64, Input)>,
    last_stamp: u64,
    /// Seconds from a game call to when it takes effect (0: the start of the next `fill`).
    latency: f64,
    dropped_inputs: u64,
    /// The rules: on or off (`set_rules`), paused by a stop, or turned off by a failure.
    rules_on: bool,
    stopped: bool,
    rules_error: Option<String>,
    active: Option<Active>,
    /// Engines of songs not playing (their counters live in `counters`).
    engines: HashMap<String, rules::Engine>,
    /// Counters by name, shared by the songs that declare them.
    counters: HashMap<String, i32>,
    seed: Option<u32>,
    effects: Vec<Effect>,
    cues: VecDeque<CueRecord>,
    dropped_cues: u64,
    trace: VecDeque<TraceRecord>,
    /// Bar lines and beats since the music started (what `at most once per` counts).
    bars_passed: u64,
    beats_passed: u64,
    /// The sample the last switch landed on: one switch per moment.
    switched_at: Option<u64>,
    /// The sample of the last bar line counted in `bars_passed`.
    counted_at: Option<u64>,
    /// A stop waiting for its moment, and its fade (per-sample level change).
    pending_stop: Option<(When, f64)>,
}

/// The game-side music player. Cheap to clone: clones share one player, so one
/// can live on the audio thread and another in game logic.
#[derive(Clone)]
pub struct GameMusic {
    state: Arc<Mutex<State>>,
    ready: Arc<Condvar>,
    clock: Arc<Clock>,
}

/// Samples of fade when switching at a bar line without a fade given.
const DEFAULT_SWITCH_FADE: f64 = 0.08;
/// Seconds the level takes to come back when music is asked for during a stop's fade.
const RESUME_SECONDS: f32 = 0.02;
/// Sections still ringing out at most at once (more fade out quickly, oldest first).
const MAX_TAILS: usize = 64;
/// Seconds from a game call to when it takes effect, by default.
pub const DEFAULT_INPUT_LATENCY: f64 = 0.05;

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
                master_bus: None,
                volume: 1.0,
                master: 1.0,
                master_step: 0.0,
                generation: 0,
                streams: Arc::new(StreamRegistry::default()),
                streamer_running: false,
                underruns: Arc::new(AtomicU64::new(0)),
                failed: HashMap::new(),
                retired: Vec::new(),
                clock: 0,
                inputs: VecDeque::new(),
                last_stamp: 0,
                latency: DEFAULT_INPUT_LATENCY,
                dropped_inputs: 0,
                rules_on: true,
                stopped: false,
                rules_error: None,
                active: None,
                engines: HashMap::new(),
                counters: HashMap::new(),
                seed: None,
                effects: Vec::with_capacity(64),
                cues: VecDeque::with_capacity(MAX_CUES),
                dropped_cues: 0,
                trace: VecDeque::with_capacity(MAX_TRACE),
                bars_passed: 0,
                beats_passed: 0,
                switched_at: None,
                counted_at: None,
                pending_stop: None,
            })),
            ready: Arc::new(Condvar::new()),
            clock: Arc::new(Clock { epoch: Instant::now(), made: AtomicU64::new(0), last_fill: AtomicU64::new(0), at: AtomicU64::new(0) }),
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
        // At most 4 MB, looked at before it is parsed.
        let bytes = crate::sampler::read_file(&manifest_path, MAX_MANIFEST_BYTES)
            .map_err(|e| format!("Cannot read {}: {}", manifest_path.display(), e))?;
        let text = String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8 text", manifest_path.display()))?;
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
        let listed = manifest["sections"].as_array().ok_or("song.json has no sections")?;
        if listed.len() >= u16::MAX as usize {
            return Err("song.json has too many sections".to_string());
        }
        for (index, s) in listed.iter().enumerate() {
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
            let index = index as u16;
            let rendered = RenderedSection {
                name: section_name.clone(),
                index,
                body: at("body"),
                bar: at("bar"),
                beat: at("beat"),
                stems,
                length,
                level,
            };
            if sections.contains_key(&section_name) {
                return Err(format!("song.json has two sections called '{}'", section_name));
            }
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
        let master = match &manifest["master"] {
            serde_json::Value::Null => None,
            m => Some(crate::master::Master::from_json(m).ok_or_else(|| format!("song.json has a master bus salt does not know: {}", m))?),
        };
        // The rules, checked against this song as the compiler checks them.
        let rules = match &manifest["rules"] {
            serde_json::Value::Null => None,
            r => {
                let problem = |p: Vec<rules::Problem>| p.into_iter().map(|(_, m, _)| m).collect::<Vec<_>>().join("; ");
                let parsed = rules::from_json(r).map_err(problem)?;
                let specs: Vec<rules::SectionSpec> =
                    infos.iter().map(|i| rules::SectionSpec { name: i.name.clone(), bars: i.bars.min(u32::MAX as usize) as u32 }).collect();
                let set = rules::link(&parsed, &specs, &params).map_err(|p| format!("song.json's rules: {}", problem(p)))?;
                // Moments closer than this would run the rules on almost every sample.
                if infos.iter().zip(listed).any(|(_, s)| {
                    s["bar"].as_f64().unwrap_or(0.0) / (rate as f64) < 0.1 || s["beat"].as_f64().unwrap_or(0.0) / (rate as f64) < 0.05
                }) {
                    return Err("a song with rules needs bars of at least 100 ms and beats of at least 50 ms".to_string());
                }
                Some(Arc::new(set))
            }
        };
        let (events, counters, cues) = rule_names(rules.as_deref());
        let info = SongInfo {
            name: name.to_string(),
            sections: infos,
            order: order.clone(),
            warnings: Vec::new(),
            params: params.clone(),
            events,
            counters,
            cues,
        };
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let state = &mut *guard;
        state.loading.remove(name);
        state.failed.remove(name);
        state.infos.insert(name.to_string(), info.clone());
        let old = state
            .songs
            .insert(name.to_string(), Arc::new(SongData { sections, order, gain, params, controls, rules, master }))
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
        state.inputs.retain(|(_, i)| i.song() != Some(song));
        state.engines.remove(song);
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
        self.send(&mut state, Input::Play { song: song.to_string(), first });
        Ok(())
    }

    /// Queue a game call for its time: the player's clock now (as heard) plus the input
    /// latency, never before what is already made or the call before it.
    fn send(&self, state: &mut State, input: Input) {
        if state.inputs.len() >= MAX_INPUTS {
            state.dropped_inputs += 1;
            return;
        }
        let head = state.clock;
        // Before the audio starts, a call takes effect when it starts.
        let started = self.clock.made.load(Ordering::Acquire) > 0;
        let at = if state.latency <= 0.0 || !started {
            head
        } else {
            self.heard(state.sample_rate) + (state.latency * state.sample_rate as f64) as u64
        };
        let at = at.max(head).max(state.last_stamp);
        state.last_stamp = at;
        state.inputs.push_back((at, input));
    }

    /// The sample being heard now, as far as the game's thread can tell: the start of the
    /// last buffer made, plus the time since it was handed over (at most a second).
    fn heard(&self, sample_rate: u32) -> u64 {
        let made = self.clock.made.load(Ordering::Acquire);
        let last = self.clock.last_fill.load(Ordering::Relaxed);
        if made == 0 {
            return 0;
        }
        let since = (self.clock.epoch.elapsed().as_nanos() as u64).saturating_sub(self.clock.at.load(Ordering::Relaxed));
        let since = (since as f64 / 1e9).min(1.0);
        made.saturating_sub(last) + (since * sample_rate as f64) as u64
    }

    /// The player's clock: seconds of music heard since the player was made, as far as the
    /// game's thread can tell. A cue's `at` is on this clock.
    pub fn clock(&self) -> f64 {
        let rate = self.sample_rate();
        self.heard(rate) as f64 / rate as f64
    }

    /// Seconds from a game call to when it takes effect (50 ms by default, so the music
    /// does not depend on the audio buffer size; at least one buffer is best). 0 makes each
    /// call take effect at the start of the next `fill`. A game that ships on the web too
    /// sets the web player's (0.25 s) for the same music on both.
    pub fn set_input_latency(&self, seconds: f64) {
        if seconds.is_finite() {
            self.state.lock().unwrap_or_else(PoisonError::into_inner).latency = seconds.clamp(0.0, 2.0);
        }
    }

    /// Report an event the song declares (`event hit`): its `on hit` rules run, at the
    /// input latency. An error names the events loaded songs declare when none declares
    /// this one; an event only other songs listen for is dropped (and counted in
    /// [`Status::dropped_inputs`]), as is one sent while nothing plays or rules are off.
    pub fn trigger(&self, event: &str) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.infos.values().any(|i| i.events.iter().any(|e| e == event)) {
            let mut known: Vec<&str> = state.infos.values().flat_map(|i| i.events.iter().map(|e| e.as_str())).collect();
            known.sort_unstable();
            known.dedup();
            return Err(if known.is_empty() {
                format!("No loaded song declares event '{}' (a song declares one with: event {})", event, event)
            } else {
                format!("No loaded song declares event '{}'; they declare: {}", event, known.join(", "))
            });
        }
        // As things will stand when the calls queued before it have been made.
        let playing = state.current.is_some() || state.pending.is_some() || state.inputs.iter().any(|(_, i)| i.song().is_some());
        let rules_on = state.inputs.iter().rev().find_map(|(_, i)| if let Input::Rules(on) = i { Some(*on) } else { None });
        if !rules_on.unwrap_or(state.rules_on) || !playing {
            state.dropped_inputs += 1;
            return Ok(());
        }
        self.send(&mut state, Input::Event(event.to_string()));
        Ok(())
    }

    /// Turn the rules on or off (they are on). Off, the music does only what the game asks;
    /// back on, the rules take in where things stand without firing, and `choose` applies.
    pub fn set_rules(&self, on: bool) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.send(&mut state, Input::Rules(on));
    }

    /// Start the rules over: counters back to where they start, and timers, rate limits,
    /// picks and waiting cues cleared.
    pub fn reset_rules(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.cues.clear();
        self.send(&mut state, Input::ResetRules);
    }

    /// A counter's value (`counter phase 1`), or None if no loaded song declares it.
    pub fn counter(&self, name: &str) -> Option<i32> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.counter_value(name)
    }

    /// Set a counter (to restore a checkpoint, say), at the input latency.
    pub fn set_counter(&self, name: &str, value: i32) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if !state.infos.values().any(|i| i.counters.iter().any(|c| c == name)) {
            return Err(format!("No loaded song declares counter '{}'", name));
        }
        let value = value.clamp(-rules::COUNTER_LIMIT, rules::COUNTER_LIMIT);
        self.send(&mut state, Input::Counter(name.to_string(), value));
        Ok(())
    }

    /// The seed of the rules' random choices (`pick`, `chance`), for every song. By default
    /// each song's own `seed`, or one made from its name: the same calls at the same times
    /// make the same music.
    pub fn set_seed(&self, seed: u32) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.send(&mut state, Input::Seed(seed));
    }

    /// The cues the song sent since the last call (`cue drop`), oldest first.
    pub fn take_cues(&self) -> Vec<Cue> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let records: Vec<CueRecord> = state.cues.drain(..).collect();
        let rate = state.sample_rate as f64;
        drop(state);
        records
            .into_iter()
            .map(|r| Cue {
                name: r.set.cues.get(r.cue as usize).cloned().unwrap_or_default(),
                song: r.song.to_string(),
                section: r.section.and_then(|i| r.set.sections.get(i as usize).cloned()),
                bar: r.bar,
                beat: r.beat,
                at: r.at as f64 / rate,
            })
            .collect()
    }

    /// The last things the rules did (up to 256), oldest first; taking them clears them.
    pub fn take_trace(&self) -> Vec<TraceEntry> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let records: Vec<TraceRecord> = state.trace.drain(..).collect();
        let rate = state.sample_rate as f64;
        drop(state);
        records.iter().map(|r| trace_entry(r, rate)).collect()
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
        self.send(&mut state, Input::GoTo { song, section, when, fade });
        Ok(())
    }

    /// After the current (or pending) section ends, play `section` next. Queued
    /// sections play in turn; the last one repeats.
    pub fn then(&self, section: &str) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (song, section) = state.resolve(section)?;
        self.send(&mut state, Input::Then { song, section });
        Ok(())
    }

    /// Set the intensity (0-9; fractions blend a layer in part way). Parts with
    /// `layer N` play when the intensity is N or more. The change takes `seconds`.
    /// An intensity that is not a finite number is ignored.
    pub fn set_intensity(&self, intensity: f32, seconds: f32) {
        if !intensity.is_finite() {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.send(&mut state, Input::Intensity { value: intensity, seconds });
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
            self.send(state, Input::Param { name: name.to_string(), value, seconds, params });
        }
        Ok(())
    }

    /// Play a section once on top of the music (a fanfare, a sting), starting at the
    /// given moment of the playing section.
    pub fn stinger(&self, section: &str, when: When) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (song, section) = state.resolve(section)?;
        self.send(&mut state, Input::Stinger { song, section, when });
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
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        self.send(&mut state, Input::Stop { seconds });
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
            status.counters = info.counters.iter().map(|c| (c.clone(), state.counter_value(c).unwrap_or(0))).collect();
        }
        status.rules = state.active.is_some();
        status.rules_error = state.rules_error.clone();
        status.dropped_inputs = state.dropped_inputs;
        status.dropped_cues = state.dropped_cues;
        drop(state);
        drop(swept);
        status
    }

    fn status_of(state: &State) -> Status {
        match &state.current {
            Some(i) => Status {
                song: Some(i.song.clone()),
                section: Some(i.section.name.clone()),
                bar: i.place().0,
                beat: i.place().1,
                intensity: state.intensity,
                playing: true,
                ..Status::default()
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
                    ..Status::default()
                },
                // A play or go_to still waiting for its time.
                None => match state.inputs.iter().rev().find_map(|(_, i)| match i {
                    Input::Play { song, first } => Some((song, first)),
                    Input::GoTo { song, section, .. } => Some((song, section)),
                    _ => None,
                }) {
                    Some((song, section)) => Status {
                        song: Some(song.clone()),
                        section: Some(section.clone()),
                        bar: 1,
                        beat: 1,
                        intensity: state.intensity,
                        playing: true,
                        ..Status::default()
                    },
                    None => Status { intensity: state.intensity, ..Status::default() },
                },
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
        // Where the clock is, for stamping the game's calls without the lock.
        let made = state.clock;
        drop(state);
        self.clock.last_fill.store((out.len() / channels) as u64, Ordering::Relaxed);
        self.clock.at.store(self.clock.epoch.elapsed().as_nanos() as u64, Ordering::Relaxed);
        self.clock.made.store(made, Ordering::Release);
    }
}

impl State {
    /// Carry out a game call whose time has come, then run the rules.
    fn apply(&mut self, input: Input) {
        let rate = self.sample_rate as f64;
        let cause = match input {
            Input::Play { song, first } => {
                let when = if self.current.is_some() { When::NextBar } else { When::Now };
                let fade = (DEFAULT_SWITCH_FADE * rate) as usize;
                self.queue.clear();
                self.pending = Some(Pending { song, section: first, when, fade, flow: Flow::Song, rule: None });
                self.resume();
                Cause::Input
            }
            Input::GoTo { song, section, when, fade } => {
                self.queue.clear();
                self.pending = Some(Pending { song, section, when, fade, flow: Flow::Loop, rule: None });
                self.resume();
                Cause::Input
            }
            Input::Then { song, section } => {
                self.queue.push_back((song, section));
                self.flow = Flow::Loop;
                // A switch still waiting would set the flow when it starts: make it loop too,
                // or `play` then `then` would go on through the song's order after the queue.
                if let Some(p) = self.pending.as_mut() {
                    p.flow = Flow::Loop;
                }
                Cause::Input
            }
            Input::Intensity { value, seconds } => {
                self.set_intensity(value, seconds);
                Cause::Input
            }
            Input::Param { name, value, seconds, params } => {
                self.params.set(&name, value, seconds, &params);
                Cause::Input
            }
            Input::Stinger { song, section, when } => {
                self.add_stinger(song, section, when);
                Cause::Input
            }
            Input::Stop { seconds } => {
                let seconds = if seconds.is_finite() { seconds.max(0.005) } else { 0.005 };
                self.begin_stop((seconds as f64 * rate).max(1.0));
                Cause::Input
            }
            Input::Event(name) => {
                self.sync_active();
                match self.active.as_ref().and_then(|a| a.engine.event_index(&name)) {
                    Some(e) => Cause::Event(e),
                    None => {
                        self.dropped_inputs += 1;
                        return;
                    }
                }
            }
            Input::Rules(on) => {
                self.rules_on = on;
                if on {
                    self.rules_error = None;
                }
                Cause::Input
            }
            Input::ResetRules => {
                self.active = None;
                self.engines.clear();
                self.counters.clear();
                Cause::Input
            }
            Input::Counter(name, value) => {
                self.counters.insert(name.clone(), value);
                if let Some(active) = self.active.as_mut() {
                    if let Some(i) = active.engine.counter_index(&name) {
                        active.engine.counters[i] = value;
                    }
                }
                Cause::Input
            }
            Input::Seed(seed) => {
                self.seed = Some(seed);
                self.engines.clear();
                if let Some(active) = self.active.as_mut() {
                    active.engine.seed = seed;
                }
                Cause::Input
            }
        };
        self.rule_step(cause);
    }

    /// The game asked for music: a stop's fade is taken back, and the rules run again.
    fn resume(&mut self) {
        self.stopped = false;
        self.pending_stop = None;
        self.wake();
    }

    fn set_intensity(&mut self, value: f32, seconds: f32) {
        if !value.is_finite() {
            return;
        }
        let seconds = if seconds.is_finite() { seconds.max(0.005) } else { 0.005 };
        self.intensity = value.clamp(0.0, 9.0);
        self.layer_rate = 1.0 / (seconds as f64 * self.sample_rate as f64);
    }

    /// Fade everything out over `samples` and stop; the rules wait for the next play or go_to.
    fn begin_stop(&mut self, samples: f64) {
        self.master_step = -1.0 / samples.max(1.0);
        self.pending = None;
        self.pending_stop = None;
        self.queue.clear();
        self.stopped = true;
    }

    /// A stinger to play at its moment: at most [`MAX_STINGERS`] wait, and the same one
    /// twice for one moment counts once.
    fn add_stinger(&mut self, song: String, section: String, when: When) -> Outcome {
        if self.pending_stingers.iter().any(|(a, b, w)| *a == song && *b == section && *w == when) {
            return Outcome::Nothing("the same stinger is waiting for that moment");
        }
        if self.pending_stingers.len() >= MAX_STINGERS {
            self.dropped_inputs += 1;
            return Outcome::Dropped("8 stingers are waiting");
        }
        self.pending_stingers.push((song, section, when));
        Outcome::Done
    }

    /// A counter's value: the playing song's, else as the songs left it, else where it starts.
    fn counter_value(&self, name: &str) -> Option<i32> {
        if let Some(active) = &self.active {
            if let Some(i) = active.engine.counter_index(name) {
                return Some(active.engine.counters[i]);
            }
        }
        if let Some(v) = self.counters.get(name) {
            return Some(*v);
        }
        self.songs.values().filter_map(|s| s.rules.as_ref()).find_map(|r| r.counters.iter().find(|c| c.0 == name).map(|c| c.1))
    }

    /// Where the music is, for a step of `song`'s rules.
    fn ctx(&self, song: &str) -> rules::Ctx {
        let rate = self.sample_rate as f64;
        let (section, bar, beat) = match &self.current {
            Some(i) => {
                let mine = i.song == song && i.section.index != u16::MAX;
                (mine.then_some(i.section.index), i.section.bar.max(1) as u64, i.section.beat.max(1) as u64)
            }
            None => (None, (2.0 * rate) as u64, (0.5 * rate) as u64),
        };
        rules::Ctx { now: self.clock, rate, section, bar, beat, bars: self.bars_passed, beats: self.beats_passed }
    }

    /// The song whose rules run: that of the section sounding, else of the switch waiting;
    /// none while rules are off or after a stop. Rules that come in take in where things
    /// stand without firing.
    fn sync_active(&mut self) {
        let want = if !self.rules_on || self.stopped {
            None
        } else {
            self.current.as_ref().map(|c| c.song.as_str()).or(self.pending.as_ref().map(|p| p.song.as_str()))
        };
        let set = want.and_then(|w| self.songs.get(w)).and_then(|d| d.rules.clone());
        let same = match (&self.active, want, &set) {
            (Some(a), Some(w), Some(set)) => &*a.song == w && Arc::ptr_eq(&a.engine.set, set),
            (None, _, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        if let Some(old) = self.active.take() {
            for (i, (name, _)) in old.engine.set.counters.iter().enumerate() {
                self.counters.insert(name.clone(), old.engine.counters[i]);
            }
            self.engines.insert(old.song.to_string(), old.engine);
        }
        let (Some(song), Some(set)) = (want.map(str::to_string), set) else { return };
        let seed = self.seed.or(set.seed).unwrap_or_else(|| rules::fnv1a(&song));
        let mut engine = match self.engines.remove(&song) {
            Some(e) if Arc::ptr_eq(&e.set, &set) => e,
            _ => rules::Engine::new(set.clone(), seed),
        };
        engine.seed = seed;
        for (i, (name, _)) in set.counters.iter().enumerate() {
            if let Some(v) = self.counters.get(name) {
                engine.counters[i] = *v;
            }
        }
        self.refresh(&mut engine);
        let ctx = self.ctx(&song);
        engine.activate(&ctx);
        self.active = Some(Active { song: Arc::from(song.as_str()), engine });
    }

    /// The engine sees the parameters as the game asked for them, and the intensity.
    fn refresh(&self, engine: &mut rules::Engine) {
        let set = engine.set.clone();
        for (i, (name, default)) in set.params.iter().enumerate() {
            engine.params[i] = self.params.target(name).unwrap_or(*default);
        }
        engine.intensity = self.intensity;
    }

    /// A step of the playing song's rules, and what they ask of the music.
    fn rule_step(&mut self, cause: Cause) {
        // Leaving a song is its rules' last step: the song whose rules run is not looked
        // for again until it is done.
        if !matches!(cause, Cause::Leave { .. }) {
            self.sync_active();
        }
        let Some(mut active) = self.active.take() else { return };
        self.refresh(&mut active.engine);
        let ctx = self.ctx(&active.song);
        let mut effects = std::mem::take(&mut self.effects);
        effects.clear();
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| active.engine.step(cause, &ctx, &mut effects)));
        if ran.is_err() {
            // A fault in the rules turns them off; the music plays on.
            self.rules_on = false;
            self.rules_error = Some(format!("The rules of song '{}' failed and were turned off", active.song));
            self.effects = effects;
            return;
        }
        let set = active.engine.set.clone();
        let song = active.song.clone();
        self.active = Some(active);
        for &effect in effects.iter() {
            let outcome = self.carry_out(&set, &song, effect);
            self.record(&set, &song, cause, effect, outcome);
        }
        self.effects = effects;
    }

    fn record(&mut self, set: &Arc<RuleSet>, song: &Arc<str>, cause: Cause, effect: Effect, outcome: Outcome) {
        if self.trace.len() >= MAX_TRACE {
            self.trace.pop_front();
        }
        let (section, bar) = match &self.current {
            Some(i) if *i.song == **song => (Some(i.section.index), i.place().0),
            _ => (None, 0),
        };
        self.trace.push_back(TraceRecord { at: self.clock, set: set.clone(), song: song.clone(), section, bar, cause, effect, outcome });
    }

    /// Do what a rule asks.
    fn carry_out(&mut self, set: &Arc<RuleSet>, song: &Arc<str>, effect: Effect) -> Outcome {
        let rate = self.sample_rate as f64;
        let section = |i: u16| set.sections.get(i as usize).cloned().unwrap_or_default();
        let when = |at: rules::At| match at {
            rules::At::Now => When::Now,
            rules::At::Beat => When::NextBeat,
            rules::At::Bar => When::NextBar,
            rules::At::End => When::SectionEnd,
        };
        match effect {
            Effect::Fired { .. } | Effect::Counter { .. } => Outcome::Done,
            Effect::Go { target, at, fade, then, restart, line, choose } => {
                let name = section(target);
                let outcome = self.rule_go(song, &name, when(at), fade, restart, line);
                if choose && matches!(outcome, Outcome::Refused(_) | Outcome::Dropped(_)) {
                    if let Some(a) = self.active.as_mut() {
                        a.engine.forget_chosen();
                    }
                }
                if let Some(then) = then {
                    if !matches!(outcome, Outcome::Refused(_) | Outcome::Dropped(_)) {
                        self.rule_then(song, section(then));
                    }
                }
                outcome
            }
            Effect::Then { target, .. } => self.rule_then(song, section(target)),
            Effect::Stinger { target, at, .. } => {
                if self.section(song, &section(target)).is_none() {
                    return Outcome::Dropped("its section is not loaded");
                }
                self.add_stinger(song.to_string(), section(target), when(at))
            }
            Effect::Intensity { value, seconds, .. } => {
                self.set_intensity(value, seconds as f32);
                Outcome::Done
            }
            Effect::Stop { at, seconds, .. } => {
                let samples = (seconds * rate).max(1.0);
                if at == rules::At::Now {
                    self.begin_stop(samples);
                } else {
                    self.pending_stop = Some((when(at), -1.0 / samples));
                    self.stopped = true;
                }
                Outcome::Done
            }
            Effect::Cue { cue, .. } => {
                if self.cues.len() >= MAX_CUES {
                    self.dropped_cues += 1;
                    return Outcome::Dropped("the game has not taken 64 cues");
                }
                let (section, bar, beat) = match &self.current {
                    Some(i) if *i.song == **song => {
                        let (bar, beat) = i.place();
                        (Some(i.section.index), bar, beat)
                    }
                    _ => (None, 1, 1),
                };
                self.cues.push_back(CueRecord { set: set.clone(), song: song.clone(), cue, section, bar, beat, at: self.clock });
                Outcome::Done
            }
        }
    }

    /// A rule's `go`: never a restart by accident, and never over the game's own switch to
    /// another song.
    fn rule_go(&mut self, song: &str, section: &str, when: When, fade: Option<f64>, restart: bool, line: u32) -> Outcome {
        if self.section(song, section).is_none() {
            return Outcome::Dropped("its section is not loaded");
        }
        if let Some(p) = &self.pending {
            if p.rule.is_none() && p.song != song {
                return Outcome::Refused("the game's switch to another song is waiting");
            }
        }
        let sounding = self.current.as_ref().is_some_and(|c| c.song == song && c.section.name == section && !c.ended);
        if !restart {
            // Either way the section now repeats (a rule's go stops the song's play order).
            if let Some(p) = self.pending.as_mut().filter(|p| p.song == song && p.section == section) {
                p.flow = Flow::Loop;
                return Outcome::Nothing("it is on its way already");
            }
            if sounding {
                if self.queue.is_empty() {
                    self.flow = Flow::Loop;
                }
                if self.pending.take().is_some() {
                    return Outcome::Nothing("it is playing: the switch waiting is called off");
                }
                return Outcome::Nothing("it is playing");
            }
        }
        let rate = self.sample_rate as f64;
        let seconds = match fade {
            Some(f) if f > 0.0 => f.min(rules::MAX_FADE_SECONDS),
            _ if when == When::Now => 0.5,
            _ => DEFAULT_SWITCH_FADE,
        };
        let replaces = self.pending.as_ref().and_then(|p| p.rule);
        self.pending = Some(Pending {
            song: song.to_string(),
            section: section.to_string(),
            when,
            fade: (seconds * rate) as usize,
            flow: Flow::Loop,
            rule: Some(line),
        });
        match replaces {
            Some(other) if other != line => Outcome::Replaces(other),
            _ => Outcome::Done,
        }
    }

    /// A rule's `then`: queued after what plays, unless it is last in the queue already.
    fn rule_then(&mut self, song: &str, section: String) -> Outcome {
        if self.section(song, &section).is_none() {
            return Outcome::Dropped("its section is not loaded");
        }
        if self.queue.len() >= 16 {
            return Outcome::Dropped("16 sections are queued");
        }
        if self.queue.back().is_some_and(|(a, b)| a == song && *b == section) {
            return Outcome::Nothing("it is queued last already");
        }
        self.queue.push_back((song.to_string(), section));
        self.flow = Flow::Loop;
        if let Some(p) = self.pending.as_mut() {
            p.flow = Flow::Loop;
        }
        Outcome::Done
    }

    /// A section started (after `prev`, the instance that sounded before, if any): the
    /// outgoing song's `on leave`, then the incoming one's `on enter`, `on bar 1`, `every`.
    fn started(&mut self, prev: Option<(String, u16)>) {
        // A start on a bar line was counted with it; one between them is a bar line of its own.
        if self.counted_at != Some(self.clock) {
            self.bars_passed += 1;
            self.beats_passed += 1;
        }
        self.switched_at = Some(self.clock);
        let Some(new) = self.current.as_ref().map(|c| (c.song.clone(), c.section.index)) else { return };
        if self.active.is_none() && self.songs.get(&new.0).is_none_or(|s| s.rules.is_none()) {
            return;
        }
        let prev = match prev {
            Some((song, index)) if song != new.0 => {
                // Leaving another song: its rules see the section go.
                if self.active.as_ref().is_some_and(|a| *a.song == *song) && index != u16::MAX {
                    self.rule_step(Cause::Leave { section: index });
                }
                None
            }
            Some((_, index)) if index != u16::MAX => Some(index),
            _ => None,
        };
        if new.1 == u16::MAX {
            return;
        }
        let pass = prev == Some(new.1);
        self.rule_step(Cause::Start { prev, section: new.1, pass });
    }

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
        // Calls made before the reload, naming a section it left out.
        self.inputs.retain(|(_, i)| !i.section().is_some_and(|(s, section)| gone(s, section)));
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

    /// Whether the switch waiting can land on this sample.
    fn switch_lands(&self) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            self.switched_at != Some(self.clock)
                && self.songs.get(&p.song).is_some_and(|s| s.sections.contains_key(&p.section))
                && self.at_switch_point(p.when)
        })
    }

    /// The bar line or beat on this sample, inside the section (its start is seen when it
    /// starts): (bar number if a bar line, whether a beat). Counted here, before the calls
    /// stamped on this sample, so `at most once per beat` puts them in the beat that starts.
    fn grid(&mut self) -> Option<(Option<u32>, bool)> {
        let grid = match &self.current {
            Some(c) if !c.ended && c.pos > 0 && c.pos <= c.section.body => {
                let bar = c.section.bar.max(1);
                // The section's end is a bar line too (the next one starts there).
                let on_bar = c.pos % bar == 0 || c.pos == c.section.body;
                let on_beat = on_bar || (c.pos % bar) % c.section.beat.max(1) == 0;
                (on_bar || on_beat).then_some((on_bar.then_some((c.pos / bar + 1) as u32), on_beat))
            }
            _ => None,
        };
        let (bar, beat) = grid?;
        self.bars_passed += bar.is_some() as u64;
        self.beats_passed += beat as u64;
        if bar.is_some() {
            self.counted_at = Some(self.clock);
        }
        // At the end, the next section's start is the moment the rules see.
        let end = self.current.as_ref().is_some_and(|c| c.pos == c.section.body);
        (!end).then_some((bar, beat))
    }

    /// The moments on this sample the rules see: the bar line or beat, and held or within
    /// times running out.
    fn moments(&mut self, grid: Option<(Option<u32>, bool)>) {
        if self.active.is_none() {
            return;
        }
        match grid {
            // A switch landing here makes this moment the next section's start.
            Some((bar, beat)) if !self.switch_lands() => self.rule_step(Cause::Grid { bar, beat }),
            _ if self.active.as_ref().is_some_and(|a| a.engine.deadline <= self.clock) => self.rule_step(Cause::Timer),
            _ => {}
        }
    }

    fn next_sample(&mut self) -> f32 {
        // Game calls whose time has come, in order; then the moments here.
        let grid = self.grid();
        while self.inputs.front().is_some_and(|(at, _)| *at <= self.clock) {
            let (_, input) = self.inputs.pop_front().unwrap();
            self.apply(input);
        }
        self.moments(grid);
        // A stop waiting for its moment.
        if let Some((when, step)) = self.pending_stop {
            if self.at_switch_point(when) {
                self.pending_stop = None;
                self.master_step = step;
                self.pending = None;
                self.queue.clear();
            }
        }
        // Pending switch.
        if self.switch_lands() {
            let p = self.pending.take().unwrap();
            let order_index = (p.flow == Flow::Song)
                .then(|| self.infos.get(&p.song).and_then(|i| i.order.iter().position(|s| *s == p.section)).unwrap_or(0));
            self.flow = p.flow;
            let prev = self.current.as_ref().map(|c| (c.song.clone(), c.section.index));
            if self.start(&p.song, &p.section, p.fade, p.when == When::Now, order_index) {
                self.started(prev);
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
                    // At most MAX_STINGERS sound (fading ones too): the oldest makes way over 10 ms.
                    if self.stingers.len() >= MAX_STINGERS {
                        let fade = (0.01 * self.sample_rate as f64) as usize;
                        let excess = self.stingers.len() + 1 - MAX_STINGERS;
                        for old in self.stingers.iter_mut().filter(|s| s.fade_step >= 0.0).take(excess) {
                            old.fade_out(fade);
                        }
                    }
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
                let prev = self.current.as_mut().map(|c| {
                    c.ended = true;
                    (c.song.clone(), c.section.index)
                });
                if self.start(&song, &section, 0, false, index) {
                    self.started(prev);
                } else if let Some(old) = self.current.take() {
                    // Not rendered (cannot happen for a loaded song): stop cleanly.
                    self.tails.push(old);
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
            // The playing song's master bus (a new song's takes over what the old one holds).
            if let Some(data) = self.current.as_ref().and_then(|c| self.songs.get(&c.song)) {
                let id = Arc::as_ptr(data) as usize;
                if self.master_bus.as_ref().map(|(i, _)| *i) != Some(id) {
                    let mut next = match &data.master {
                        Some((m, post)) => Some((id, crate::master::MasterBus::new(m, *post, self.sample_rate))),
                        None if self.master_bus.as_ref().is_some_and(|(_, b)| b.latency() > 0) => {
                            Some((id, crate::master::MasterBus::passthrough(self.sample_rate)))
                        }
                        None => None,
                    };
                    if let (Some((_, bus)), Some((_, old))) = (next.as_mut(), self.master_bus.as_mut()) {
                        bus.take_state(old);
                    }
                    self.master_bus = next;
                }
            }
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
        let mut sum = sum / 32768.0;
        if let Some((_, bus)) = self.master_bus.as_mut() {
            sum = bus.frame(sum, sum).0;
        }
        let sum = self.mix.filter.step(sum);
        self.clock += 1;
        soft_clip(sum * mix_volume * self.volume * self.master as f32)
    }
}

fn trace_entry(r: &TraceRecord, rate: f64) -> TraceEntry {
    let set = &r.set;
    let section_name = |i: u16| set.sections.get(i as usize).cloned().unwrap_or_default();
    let cause = match r.cause {
        Cause::Input => "a game call".to_string(),
        Cause::Event(e) => format!("event {}", set.events.get(e as usize).map_or("?", |s| s.as_str())),
        Cause::Start { section, pass: true, .. } => format!("{} starts again", section_name(section)),
        Cause::Start { section, .. } => format!("enter {}", section_name(section)),
        Cause::Leave { section } => format!("leave {}", section_name(section)),
        Cause::Grid { bar: Some(b), .. } => format!("bar {}", b),
        Cause::Grid { .. } => "beat".to_string(),
        Cause::Timer => "time".to_string(),
    };
    let line = match r.effect {
        Effect::Fired { rule } => set.rules.get(rule as usize).map_or(0, |x| x.line),
        Effect::Go { line, .. }
        | Effect::Then { line, .. }
        | Effect::Stinger { line, .. }
        | Effect::Intensity { line, .. }
        | Effect::Stop { line, .. }
        | Effect::Counter { line, .. }
        | Effect::Cue { line, .. } => line,
    };
    let outcome = match r.outcome {
        Outcome::Done => "done".to_string(),
        Outcome::Nothing(why) => format!("nothing to do: {}", why),
        Outcome::Refused(why) => format!("refused: {}", why),
        Outcome::Replaces(other) => format!("replaces line {}'s switch", other),
        Outcome::Dropped(why) => format!("dropped: {}", why),
    };
    TraceEntry {
        at: r.at as f64 / rate,
        song: r.song.to_string(),
        section: r.section.filter(|i| *i != u16::MAX).map(section_name),
        bar: r.bar,
        line,
        cause,
        what: rules::describe(set, &r.effect),
        outcome,
    }
}

/// The most a song.json may be.
const MAX_MANIFEST_BYTES: u64 = 4 << 20;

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
    let (events, counters, cues) = rule_names(engine.rules.as_deref());
    SongInfo { name: name.to_string(), sections, order, warnings, params: engine.params.clone(), events, counters, cues }
}

/// The events, counters and cues of a song's rules.
fn rule_names(rules: Option<&RuleSet>) -> (Vec<String>, Vec<String>, Vec<String>) {
    match rules {
        Some(r) => (r.events.clone(), r.counters.iter().map(|c| c.0.clone()).collect(), r.cues.clone()),
        None => Default::default(),
    }
}

fn top_sections(engine: &MusicEngine) -> Vec<String> {
    engine.section_order.iter().filter(|n| engine.sections.get(*n).is_some_and(|s| s.parent.is_none())).cloned().collect()
}

/// A dry run of a song's rules: the calls in `timeline` made at their times, and what the
/// music and the rules did, as text. One call per line, after its time in seconds:
///
/// ```text
/// 0     play
/// 1.5   param danger 0.8
/// 4     event hit
/// 6     intensity 2
/// 8     go combat bar        // now, beat, bar or end
/// 9     then outro
/// 9.5   stinger roar beat
/// 10    counter phase 3
/// 11    rules off            // or on
/// 12    reset
/// 14    stop 1
/// ```
///
/// The song plays with salt's built-in sounds at 8 kHz (only the timing matters here), for
/// `seconds` (by default until 8 s after the last call). With no `play` or `go`, it plays
/// from the start.
pub fn dry_run(source: &str, base_dir: Option<PathBuf>, timeline: &str, seconds: Option<f64>) -> Result<String, String> {
    const RATE: u32 = 8_000;
    let mut calls: Vec<(f64, usize, Vec<String>)> = Vec::new();
    for (i, raw) in timeline.lines().enumerate() {
        let text = raw.split("//").next().unwrap_or("").trim();
        if text.is_empty() {
            continue;
        }
        let mut words = text.split_whitespace();
        let at =
            words.next().and_then(|w| w.trim_end_matches('s').parse::<f64>().ok()).filter(|t| t.is_finite() && *t >= 0.0 && *t <= 3600.0);
        let Some(at) = at else {
            return Err(format!("line {}: start with the time in seconds, like: 4 event hit", i + 1));
        };
        let words: Vec<String> = words.map(str::to_string).collect();
        if words.is_empty() {
            return Err(format!("line {}: what happens at {} s?", i + 1, at));
        }
        calls.push((at, i + 1, words));
    }
    calls.sort_by(|a, b| a.0.total_cmp(&b.0));
    let music = GameMusic::new(RATE);
    music.set_input_latency(0.0);
    let info = music.load_song_with("song", source, base_dir, false)?;
    if !music.wait_until_ready("song", Duration::from_secs(300)) {
        return Err(music.load_error("song").unwrap_or_else(|| "The song did not finish rendering".to_string()));
    }
    if !calls.iter().any(|c| matches!(c.2[0].as_str(), "play" | "go")) {
        calls.insert(0, (0.0, 0, vec!["play".to_string()]));
    }
    let end = seconds.unwrap_or_else(|| calls.last().map_or(0.0, |c| c.0) + 8.0).clamp(0.0, 3600.0);
    let mut out = String::new();
    let mut made = 0u64;
    let mut heard: Option<String> = None;
    let mut buffer = vec![0.0f32; 400];
    let report = |music: &GameMusic, out: &mut String, heard: &mut Option<String>| {
        for t in music.take_trace() {
            // A section that started within this buffer, before what its rules did.
            if t.section.is_some() && t.section != *heard {
                out.push_str(&format!("          -- {} --\n", t.section.as_deref().unwrap_or_default()));
                *heard = t.section.clone();
            }
            let place = match &t.section {
                Some(s) => format!("{} bar {}", s, t.bar),
                None => "-".to_string(),
            };
            let outcome = if t.outcome == "done" { String::new() } else { format!("  ({})", t.outcome) };
            out.push_str(&format!("{:8.3}  {:<20} {:<28} [{}, line {}]{}\n", t.at, place, t.what, t.cause, t.line, outcome));
        }
        for c in music.take_cues() {
            out.push_str(&format!(
                "{:8.3}  cue {} to the game ({} bar {} beat {})\n",
                c.at,
                c.name,
                c.section.unwrap_or_default(),
                c.bar,
                c.beat
            ));
        }
        let status = music.status();
        let now = if status.playing { status.section.clone() } else { None };
        if now != *heard {
            out.push_str(&format!("          -- {} --\n", now.as_deref().unwrap_or("silence")));
            *heard = now;
        }
    };
    let mut fill_to = |music: &GameMusic, until: f64, out: &mut String, heard: &mut Option<String>| {
        let target = (until * RATE as f64).round() as u64;
        while made < target {
            let n = ((target - made) as usize).min(buffer.len());
            music.fill(&mut buffer[..n], 1);
            made += n as u64;
            report(music, out, heard);
        }
    };
    let when = |w: Option<&String>, default: When| -> Result<When, String> {
        match w.map(String::as_str) {
            None => Ok(default),
            Some("now") => Ok(When::Now),
            Some("beat") => Ok(When::NextBeat),
            Some("bar") => Ok(When::NextBar),
            Some("end") => Ok(When::SectionEnd),
            Some(other) => Err(format!("'{}' is not now, beat, bar or end", other)),
        }
    };
    let number = |w: Option<&String>| -> Result<f64, String> {
        w.and_then(|n| n.parse::<f64>().ok()).filter(|n| n.is_finite()).ok_or_else(|| "expected a number".to_string())
    };
    for (at, line, words) in calls {
        fill_to(&music, at.min(end), &mut out, &mut heard);
        if at > end {
            break;
        }
        let w = |i: usize| words.get(i);
        let result: Result<(), String> = (|| match words[0].as_str() {
            "play" => music.play(w(1).map_or("song", |s| s.as_str())).map(|_| ()),
            "go" => music.go_to(w(1).ok_or("go needs a section")?, when(w(2), When::NextBar)?, 0.0),
            "then" => music.then(w(1).ok_or("then needs a section")?),
            "stinger" => music.stinger(w(1).ok_or("stinger needs a section")?, when(w(2), When::NextBeat)?),
            "intensity" => {
                music.set_intensity(number(w(1))? as f32, 2.0);
                Ok(())
            }
            "param" => music.set_param(w(1).ok_or("param needs a name and a value")?, number(w(2))? as f32, 0.0),
            "event" => music.trigger(w(1).ok_or("event needs a name")?),
            "counter" => music.set_counter(w(1).ok_or("counter needs a name and a value")?, number(w(2))? as i32),
            "rules" => {
                music.set_rules(w(1).map(String::as_str) != Some("off"));
                Ok(())
            }
            "reset" => {
                music.reset_rules();
                Ok(())
            }
            "seed" => {
                music.set_seed(number(w(1))? as u32);
                Ok(())
            }
            "stop" => {
                music.stop(w(1).map_or(Ok(1.0), |_| number(w(1)))? as f32);
                Ok(())
            }
            other => Err(format!(
                "'{}' is not a call: play, go, then, stinger, intensity, param, event, counter, rules, reset, seed or stop",
                other
            )),
        })();
        if line > 0 {
            out.push_str(&format!("{:8.3}  > {}\n", at, words.join(" ")));
        }
        if let Err(e) = result {
            return Err(format!("line {}: {}", line, e.replace("Song 'song' has", "The song has")));
        }
    }
    fill_to(&music, end, &mut out, &mut heard);
    if info.events.is_empty() && music.song_info("song").is_some_and(|i| i.counters.is_empty()) && !out.contains("fires") {
        out.push_str("(The song has no rules.)\n");
    }
    Ok(out)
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
    if let Some(r) = &data.rules {
        manifest["rules"] = rules::to_json(r);
    }
    if let Some((master, post)) = &data.master {
        manifest["master"] = master.to_json(*post);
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
    // With a master bus: each section's mix, to measure it by.
    let mastering = !engine.master.is_empty();
    let mut mixes: Vec<Vec<f32>> = Vec::new();
    for (index, name) in top_sections(engine).into_iter().enumerate() {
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
        let mut mix = Vec::with_capacity(if mastering { length } else { 0 });
        for i in 0..length {
            let v: f32 = stems.iter().map(|(_, s)| s.get(i).copied().unwrap_or(0.0)).sum();
            section_peak = section_peak.max(v.abs());
            if mastering {
                mix.push(v);
            }
        }
        mixes.push(mix);
        peak = peak.max(section_peak);
        let scale = if section_peak > 1e-6 { 0.99 / section_peak } else { 1.0 };
        let stems = stems.into_iter().map(|(layer, audio)| (layer, Stem::Memory(Arc::new(to_i16(&audio, scale))))).collect();
        let bar = (timing.bar_seconds * sr).round() as usize;
        // A beat of the time signature: a quarter in 4/4, an eighth in 6/8 and 7/8.
        let beats = engine.sections.get(&name).map_or(4.0, |s| s.time_signature.0).max(1.0);
        let beat = (timing.bar_seconds / beats * sr).round() as usize;
        let body = (timing.seconds() * sr).round() as usize;
        let index = index.min(u16::MAX as usize - 1) as u16;
        rendered_sections.push((RenderedSection { name, index, body, bar, beat, stems, length, level: 1.0 }, section_peak));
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
    // The master bus runs as the game plays: its gain after the chain is measured here, over
    // the sections one after another at the level they play at.
    let master = mastering.then(|| {
        let gain = if peak > 1e-6 { crate::master::CEILING / peak } else { 1.0 };
        let mut left: Vec<f32> = mixes.into_iter().flatten().map(|v| v * gain).collect();
        let mut right = left.clone();
        let report = crate::master::master_offline(&engine.master, &mut left, &mut right, sample_rate, false);
        (engine.master.clone(), report.post)
    });
    SongData {
        sections,
        order,
        gain,
        params: engine.params.clone(),
        controls: engine.controls.clone(),
        rules: engine.rules.clone(),
        master,
    }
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

    const RULE_SONG: &str = "bpm 120
param danger
event hit
event win
counter hits
cue third_hit
cue fight_starts
choose at bar
  fight if danger above 0.5
  calm
end
on hit at most once per beat: stinger sting, add hits 1
when hits at least 3: cue third_hit
on win: go victory at beat then calm
on enter fight: cue fight_starts
section calm
  piano q1 q3 q5 q8 |
end_section
section fight
  square q8 q8 q5 q5 |
end_section
section sting
  bell q12 q_ h_ |
end_section
section victory
  bell e8 e8 h12 q_ |
end_section
";

    fn rule_player() -> GameMusic {
        let music = GameMusic::new(8_000);
        let info = music.load_song_with("rules", RULE_SONG, None, false).unwrap();
        assert_eq!(info.events, vec!["hit", "win"]);
        assert_eq!(info.cues, vec!["third_hit", "fight_starts"]);
        assert!(music.wait_until_ready("rules", crate::TEST_WAIT), "{:?}", music.load_error("rules"));
        music
    }

    #[test]
    fn test_rules_choose_the_state_and_answer_events() {
        let music = rule_player();
        music.play("rules").unwrap();
        run(&music, 0.5);
        let status = music.status();
        assert_eq!(status.section.as_deref(), Some("calm"), "choose picks calm: danger is 0");
        assert!(status.rules);
        // Danger rises: fight comes in at the next bar line, not before.
        music.set_param("danger", 0.8, 0.0).unwrap();
        run(&music, 1.0);
        assert_eq!(music.status().section.as_deref(), Some("calm"));
        run(&music, 0.6);
        assert_eq!(music.status().section.as_deref(), Some("fight"));
        let cues = music.take_cues();
        assert_eq!(cues.len(), 1, "{:?}", cues);
        assert_eq!((cues[0].name.as_str(), cues[0].section.as_deref(), cues[0].bar), ("fight_starts", Some("fight"), 1));
        assert!((cues[0].at - 2.0).abs() < 0.01, "on the bar line at 2 s: {}", cues[0].at);
        // Hits: two within a beat count once; the third counted one sends a cue.
        for gap in [0.1, 0.6, 0.6, 0.6] {
            music.trigger("hit").unwrap();
            run(&music, gap);
        }
        assert_eq!(music.counter("hits"), Some(3));
        assert_eq!(music.status().counters, vec![("hits".to_string(), 3)]);
        assert_eq!(music.take_cues().iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["third_hit"]);
        // A win: victory on the next beat, then calm; the state choose wants did not change.
        music.trigger("win").unwrap();
        run(&music, 0.6);
        assert_eq!(music.status().section.as_deref(), Some("victory"));
        run(&music, 2.0);
        assert_eq!(music.status().section.as_deref(), Some("calm"));
        // Unknown events are errors; the trace says what the rules did, and why.
        assert!(music.trigger("hot").unwrap_err().contains("hit, win"));
        let trace = music.take_trace();
        let fired = |line: u32| trace.iter().any(|t| t.line == line && t.what.contains("fires"));
        assert!(fired(12) && fired(13) && fired(14) && fired(15), "{:#?}", trace);
        let go = trace.iter().find(|t| t.what.starts_with("go fight")).unwrap();
        assert_eq!((go.cause.as_str(), go.outcome.as_str()), ("a game call", "done"));
    }

    #[test]
    fn test_rules_pause_after_a_stop_and_when_turned_off() {
        let music = rule_player();
        music.play("rules").unwrap();
        run(&music, 0.5);
        music.set_rules(false);
        run(&music, 0.1);
        assert!(!music.status().rules);
        music.trigger("hit").unwrap();
        run(&music, 0.5);
        assert_eq!(music.counter("hits"), Some(0), "rules off: the event is dropped");
        assert_eq!(music.status().dropped_inputs, 1);
        music.set_rules(true);
        music.trigger("hit").unwrap();
        run(&music, 0.5);
        assert_eq!(music.counter("hits"), Some(1));
        // A stop pauses the rules until the game asks for music again.
        music.stop(0.05);
        run(&music, 0.2);
        music.set_param("danger", 0.9, 0.0).unwrap();
        run(&music, 3.0);
        assert!(!music.status().playing, "the rules cannot undo a stop");
        music.play("rules").unwrap();
        run(&music, 0.1);
        assert_eq!(music.status().section.as_deref(), Some("fight"), "choose applies again");
        music.set_counter("hits", 7).unwrap();
        run(&music, 0.1);
        assert_eq!(music.counter("hits"), Some(7));
        music.reset_rules();
        run(&music, 0.1);
        assert_eq!(music.counter("hits"), Some(0));
    }

    /// The shared rule fixtures (tests/rules): each song's dry run with its calls matches the
    /// expected output, and its song.json (without stems) is what the web player's check
    /// (examples/web_rules_check.mjs) runs the same calls on. `SALT_BLESS=1` rewrites them.
    #[test]
    fn test_rule_fixtures_match_their_dry_runs() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rules");
        let bless = std::env::var_os("SALT_BLESS").is_some();
        let mut songs: Vec<PathBuf> =
            std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "slt")).collect();
        songs.sort();
        assert!(!songs.is_empty());
        for song in songs {
            let source = std::fs::read_to_string(&song).unwrap();
            let calls = std::fs::read_to_string(song.with_extension("calls")).unwrap();
            let out = dry_run(&source, Some(dir.clone()), &calls, None).unwrap();
            let compiled = driver::compile_with(&source, Some(dir.clone()), false, None, false);
            assert!(compiled.ok(), "{:?}", compiled.errors);
            let (mut manifest, _) = export_data(&compiled.song, 8_000);
            for section in manifest["sections"].as_array_mut().unwrap() {
                section.as_object_mut().unwrap().remove("stems");
            }
            let json = serde_json::to_string_pretty(&manifest).unwrap() + "\n";
            let (out_path, json_path) = (song.with_extension("out"), song.with_extension("json"));
            if bless {
                std::fs::write(&out_path, &out).unwrap();
                std::fs::write(&json_path, &json).unwrap();
                continue;
            }
            // A Windows checkout may turn the file's line ends into CRLF.
            let expected = std::fs::read_to_string(&out_path).unwrap_or_default().replace("\r\n", "\n");
            assert!(out == expected, "{} has changed (SALT_BLESS=1 to accept):\n{}", out_path.display(), out);
            let expected: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&json_path).unwrap()).unwrap();
            assert_eq!(manifest, expected, "{} has changed (SALT_BLESS=1 to accept)", json_path.display());
        }
    }

    #[test]
    fn test_a_dry_run_shows_what_the_rules_do() {
        let timeline = "0 play\n0.5 param danger 0.8\n3 event hit\n3.2 event hit // within the beat: skipped\n";
        let text = dry_run(RULE_SONG, None, timeline, Some(4.0)).unwrap();
        assert!(text.contains("-- calm --") && text.contains("-- fight --"), "{}", text);
        assert!(text.contains("cue fight_starts to the game (fight bar 1 beat 1)"), "{}", text);
        assert!(text.contains("hits = 1") && !text.contains("hits = 2"), "{}", text);
        assert!(text.contains("> event hit"), "{}", text);
        assert!(dry_run(RULE_SONG, None, "x play", None).unwrap_err().contains("line 1"));
        assert!(dry_run(RULE_SONG, None, "1 event hot", None).unwrap_err().contains("hit, win"));
    }

    #[test]
    fn test_rules_survive_export() {
        let compiled = driver::compile_with(RULE_SONG, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let dir = std::env::temp_dir().join(format!("salt_export_rules_{}", std::process::id()));
        export_song(&compiled.song, 8_000, &dir).unwrap();
        let music = GameMusic::new(8_000);
        let info = music.load_rendered("rules", &dir).unwrap();
        assert_eq!(info.events, vec!["hit", "win"]);
        music.set_param("danger", 0.8, 0.0).unwrap();
        music.play("rules").unwrap();
        run(&music, 0.5);
        assert_eq!(music.status().section.as_deref(), Some("fight"));
        assert_eq!(music.take_cues().len(), 1);

        let good = std::fs::read_to_string(dir.join("song.json")).unwrap();
        let manifest: serde_json::Value = serde_json::from_str(&good).unwrap();
        let broken = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut m = manifest.clone();
            change(&mut m);
            std::fs::write(dir.join("song.json"), m.to_string()).unwrap();
            GameMusic::new(8_000).load_rendered("bad", &dir).unwrap_err()
        };
        assert!(broken(&|m| m["rules"]["rules"][0]["trigger"]["on"] = "nobody".into()).contains("No event 'nobody'"));
        assert!(broken(&|m| m["rules"]["counters"][0]["start"] = 5.5.into()).contains("whole number"));
        assert!(broken(&|m| m["rules"]["rules"][2]["do"][0]["go"] = "nowhere".into()).contains("No section 'nowhere'"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_the_master_bus_survives_export_and_plays() {
        let base = std::env::temp_dir().join(format!("salt_export_master_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let export = |source: &str, name: &str| {
            let compiled = driver::compile_with(source, None, false, None, false);
            assert!(compiled.ok(), "{:?}", compiled.errors);
            export_song(&compiled.song, 8_000, &base.join(name)).unwrap();
        };
        export(SONG, "plain");
        export(&format!("master compress 0.5 limit 9\n{}", SONG), "loud");
        let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(base.join("loud/song.json")).unwrap()).unwrap();
        assert_eq!(manifest["master"]["limiter"], true);
        assert!(manifest["master"]["post"].as_f64().unwrap() > 1.0, "{}", manifest["master"]);
        let heard = |name: &str| {
            let music = GameMusic::new(8_000);
            music.load_rendered(name, base.join(name)).unwrap();
            music.set_intensity(2.0, 0.01);
            music.play(name).unwrap();
            run(&music, 3.0)
        };
        let (plain, loud) = (heard("plain"), heard("loud"));
        assert!(energy(&loud) > energy(&plain) * 3.0, "9 dB into the limiter is much louder");
        let peak = loud.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak <= crate::master::CEILING + 1e-3, "peak {}", peak);
        // A master bus salt does not know is refused.
        let mut bad = manifest.clone();
        bad["master"]["steps"] = serde_json::json!([{ "eq": "loud", "hz": 100, "db": 0 }]);
        std::fs::write(base.join("loud/song.json"), bad.to_string()).unwrap();
        assert!(GameMusic::new(8_000).load_rendered("bad", base.join("loud")).unwrap_err().contains("master bus"));
        let _ = std::fs::remove_dir_all(&base);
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
        // About 0.13 s optimized and 0.2 s unoptimized here. An unoptimized build on a busy CI
        // runner, with every core rendering other tests, has taken 16 s: what matters there is
        // that it stays well ahead of the minute it plays.
        let limit = if cfg!(debug_assertions) { 30.0 } else { 2.0 };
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
        // This fills far faster than real time: with no input latency each call lands at the
        // start of the next fill, the same on both (the wall clock plays no part).
        memory.set_input_latency(0.0);
        streamed.set_input_latency(0.0);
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
        music.state.lock().unwrap().pending = Some(Pending {
            song: "still_rendering".into(),
            section: "x".into(),
            when: When::NextBar,
            fade: 100,
            flow: Flow::Loop,
            rule: None,
        });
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
            Some(Pending { song: "school".into(), section: "duel".into(), when: When::SectionEnd, fade: 0, flow: Flow::Loop, rule: None });
        // The song loaded again with `duel` renamed `fight`.
        music.load_song_with("school", &SONG.replace("duel", "fight"), None, false).unwrap();
        music.then("school/fight").unwrap();
        assert!(music.wait_until_ready("school", crate::TEST_WAIT));
        run(&music, 0.001);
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
