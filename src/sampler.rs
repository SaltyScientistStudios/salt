//! Sampled instruments, from sample libraries people already own.
//!
//! Supported sources:
//! - Logic Pro / EXS24 instruments (`.exs`), including Logic's "consolidated"
//!   sample files where one long `.caf` holds every note of an instrument.
//! - SFZ files (`.sfz`), the open format most free libraries use.
//! - A folder of samples named by note (`Piano C4.wav`, `harp_A#3.aif`, `60.wav`).
//! - A single audio file (pitched from its root, taken from the name or C4).
//!
//! Samples stay where they are; only the slices a song needs are read, at up to
//! three velocity layers (with any sustain pedal up), and loaded instruments are cached
//! so recompiling while editing live does not reload them. WAV, AIFF and
//! uncompressed CAF are read directly, and SoundFont SF3 samples (Ogg Vorbis)
//! are decoded in memory, on every platform. Other compressed formats (ALAC,
//! AAC, MP3, FLAC) need macOS, which decodes them.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

/// Velocities at which layers of multi-velocity instruments are loaded: soft,
/// medium and loud. A note picks the layer nearest its own velocity.
const LAYER_VELOCITIES: [u8; 3] = [40, 80, 115];
/// The velocity of an unmarked note (mf); instruments are levelled at this layer.
pub const DEFAULT_VELOCITY: u8 = 80;

/// Which zones to load from an instrument.
#[derive(Clone)]
struct Selection {
    /// Only zones that play at one of these velocities.
    velocities: Vec<u8>,
    /// Only zones covering one of these keys (None: all).
    keys: Option<Vec<i32>>,
    /// How many zones to keep per key range (more than 1 keeps round robins).
    per_range: usize,
}

impl Selection {
    fn plain() -> Self {
        Selection { velocities: LAYER_VELOCITIES.to_vec(), keys: None, per_range: 1 }
    }
    fn wants(&self, lo: i32, hi: i32) -> bool {
        self.keys.as_ref().is_none_or(|keys| keys.iter().any(|k| lo <= *k && *k <= hi))
    }
    fn plays(&self, lovel: u8, hivel: u8) -> bool {
        self.velocities.iter().any(|v| (lovel..=hivel).contains(v))
    }
}

/// One recorded drum hit: 16-bit audio (at the kit's level) and its rate.
pub type DrumHit = (Arc<Vec<i16>>, u32);

/// Recorded variations of one drum: round robins at three loudnesses.
#[derive(Debug, Clone, Default)]
pub struct DrumLayers {
    pub soft: Vec<DrumHit>,
    pub normal: Vec<DrumHit>,
    pub hard: Vec<DrumHit>,
}

/// Velocities used to pick the soft, normal and hard layers of a drum kit.
const KIT_VELOCITIES: [u8; 3] = [45, 95, 122];
/// Longest drum hit kept, in seconds.
const KIT_MAX_SECONDS: f64 = 4.0;
/// Round robins kept per drum and loudness.
const KIT_ROUND_ROBINS: usize = 4;

/// Load a drum kit: for each key, up to four recorded variations at each of
/// three loudnesses. Levels are normalised once for the whole kit, so the
/// loudnesses stay as recorded.
type KitCache = Mutex<HashMap<(PathBuf, Vec<i32>), (Option<SystemTime>, HashMap<i32, DrumLayers>)>>;
static KITS: OnceLock<KitCache> = OnceLock::new();
static INSTRUMENTS: OnceLock<Mutex<HashMap<PathBuf, (Option<SystemTime>, Arc<Sampler>)>>> = OnceLock::new();

/// Drop loaded instruments and kits that nothing uses any more (a game calls this
/// once its songs are rendered: only the rendered music needs to stay in memory).
/// Instruments still in use keep their audio.
pub fn release_unused() {
    if let Some(cache) = INSTRUMENTS.get() {
        cache.lock().unwrap_or_else(PoisonError::into_inner).retain(|_, (_, sampler)| Arc::strong_count(sampler) > 1);
    }
    if let Some(kits) = KITS.get() {
        kits.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

/// Let go of the audio of every cached instrument (it is read from disk again the
/// next time a note needs it), keeping what is needed to load them quickly.
pub fn unload_cached() {
    if let Some(cache) = INSTRUMENTS.get() {
        for (_, sampler) in cache.lock().unwrap_or_else(PoisonError::into_inner).values() {
            sampler.unload();
        }
    }
    if let Some(kits) = KITS.get() {
        kits.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

pub fn load_kit(path: &Path, keys: &[i32]) -> Result<HashMap<i32, DrumLayers>, String> {
    let cache = KITS.get_or_init(|| Mutex::new(HashMap::new()));
    let modified = std::fs::metadata(crate::soundfont::split(path).0).ok().and_then(|m| m.modified().ok());
    let key = (path.to_path_buf(), keys.to_vec());
    if let Some((stamp, kit)) = cache.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
        if *stamp == modified {
            return Ok(kit.clone());
        }
    }
    let kit = load_kit_uncached(path, keys)?;
    cache.lock().unwrap_or_else(PoisonError::into_inner).insert(key, (modified, kit.clone()));
    Ok(kit)
}

fn load_kit_uncached(path: &Path, keys: &[i32]) -> Result<HashMap<i32, DrumLayers>, String> {
    let ext = crate::soundfont::split(path).0.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    // Built as floats, stored as 16-bit at the end (once the kit's level is known).
    let mut raw: HashMap<i32, [Vec<(Arc<Vec<f32>>, u32)>; 3]> = HashMap::new();
    let mut peak = 0.0f32;
    // The same recording turns up for each nearby velocity and each band: decode it once.
    let mut decoded: HashMap<String, (Vec<f32>, u32)> = HashMap::new();
    if ext != "exs" && ext != "sfz" && ext != "sf2" && ext != "sf3" && !DAW_EXTENSIONS.contains(&ext.as_str()) {
        return Err(format!("'{}' is not a drum kit (.exs, .sfz, .sf2, .sf3, .dspreset, .adv or .adg)", path.display()));
    }
    for (band, velocity) in KIT_VELOCITIES.iter().enumerate() {
        // Variations come from two places: round robins at one velocity (common in
        // SFZ kits) and neighbouring velocity steps (Logic's kits record dozens of
        // slightly different hits per drum). Gather both around the target.
        let mut zones = Vec::new();
        for offset in [0i32, -3, 3, -7, 7] {
            let v = (*velocity as i32 + offset).clamp(1, 127) as u8;
            let selection = Selection { velocities: vec![v], keys: Some(keys.to_vec()), per_range: KIT_ROUND_ROBINS };
            let loaded = match ext.as_str() {
                "exs" => load_exs(path, &selection),
                "sf2" | "sf3" => crate::soundfont::load(path, &selection.velocities, selection.keys.as_deref()),
                "dspreset" | "adv" | "adg" => load_daw(path, &ext, &selection),
                _ => load_sfz(path, &selection),
            };
            if let Ok(found) = loaded {
                zones.extend(found);
            }
        }
        // Samplers scale loudness by velocity (each recording is often normalised);
        // (v/127)^1.7 is close to the SFZ default response.
        let velocity_gain = (*velocity as f32 / 127.0).powf(1.7);
        for zone in zones {
            // A drum hit needs a few seconds at most (a crash's tail fades under the mix).
            let (audio, rate) = match &zone.data.file {
                Some(source) => {
                    // `hit` applies the zone's gain, so zones sharing a recording at
                    // different levels (`volume=`, SF2 attenuation) are decoded apart.
                    let key = format!("{:?}|{:?}|{:?}|{:?}|{}", source, zone.looping, zone.shape, zone.release, zone.gain.to_bits());
                    decoded.entry(key).or_insert_with(|| zone.hit(KIT_MAX_SECONDS)).clone()
                }
                None => zone.hit(KIT_MAX_SECONDS),
            };
            let mut audio: Vec<f32> = audio.iter().map(|s| s * velocity_gain).collect();
            // A hit cut short (a cymbal still ringing) dies away over its last second.
            if audio.len() as f64 >= (KIT_MAX_SECONDS - 0.01) * rate as f64 {
                let fade = (rate as usize).min(audio.len());
                let n = audio.len();
                for k in 0..fade {
                    let x = k as f32 / fade as f32;
                    audio[n - fade + k] *= (1.0 - x) * (1.0 - x);
                }
            }
            if audio.is_empty() {
                continue;
            }
            peak = peak.max(audio.iter().fold(0.0f32, |m, s| m.max(s.abs())));
            let audio = Arc::new(audio);
            for key in keys.iter().filter(|k| zone.lo <= **k && **k <= zone.hi) {
                let list = &mut raw.entry(*key).or_default()[band];
                let duplicate = list.iter().any(|(a, _)| a.len() == audio.len() && a[..a.len().min(256)] == audio[..audio.len().min(256)]);
                if list.len() < KIT_ROUND_ROBINS && !duplicate {
                    list.push((audio.clone(), rate));
                }
            }
        }
    }
    if raw.is_empty() {
        return Err(format!("no drum sounds found in '{}'", path.display()));
    }
    // One gain for the whole kit (drums peak near full scale, like the built-in kit).
    // A recording shared by several keys stays one copy.
    let gain = if peak > 1e-6 { 0.9 / peak } else { 1.0 };
    let mut converted: HashMap<*const Vec<f32>, Arc<Vec<i16>>> = HashMap::new();
    let mut kit: HashMap<i32, DrumLayers> = HashMap::new();
    for (key, bands) in raw {
        let mut layers = DrumLayers::default();
        for (band, list) in bands.into_iter().enumerate() {
            let out = match band {
                0 => &mut layers.soft,
                1 => &mut layers.normal,
                _ => &mut layers.hard,
            };
            for (audio, rate) in list {
                let hit = converted
                    .entry(Arc::as_ptr(&audio))
                    .or_insert_with(|| {
                        Arc::new(audio.iter().map(|s| (s * gain * 32767.0).round().clamp(-32768.0, 32767.0) as i16).collect())
                    })
                    .clone();
                out.push((hit, rate));
            }
        }
        kit.insert(key, layers);
    }
    Ok(kit)
}
/// Longest slice kept per zone; longer samples fade out at this point.
const MAX_ZONE_SECONDS: f64 = 10.0;
/// The longest slice of a looped zone kept: as far as its loop and a little past it
/// (a held note never plays beyond the loop).
const MAX_LOOPED_SECONDS: f64 = 60.0;

/// The longest slice of a zone kept, in seconds: [`MAX_LOOPED_SECONDS`] for a looped one.
fn longest_seconds(looped: bool) -> f64 {
    if looped {
        MAX_LOOPED_SECONDS
    } else {
        MAX_ZONE_SECONDS
    }
}

/// The longest slice of a zone kept, in frames at `rate` (see [`keep_longest`]): ten
/// seconds, or for a looped zone a little past its loop (at most a minute).
fn kept_frames(rate: u32, loop_end: Option<usize>) -> usize {
    let plain = (MAX_ZONE_SECONDS * rate as f64) as usize;
    match loop_end {
        Some(end) => (end + rate as usize / 5 + 16).max(plain).min((MAX_LOOPED_SECONDS * rate as f64) as usize),
        None => plain,
    }
}

/// How much of a zone's recording to read: at most `seconds`, and never past what is
/// kept of it (a loop never plays past its end).
#[derive(Clone, Copy)]
struct Limit {
    seconds: f64,
    loop_end: Option<usize>,
}

impl Limit {
    /// The frame to stop reading at, for a slice from frame `start` at `rate`.
    fn stop(&self, start: u64, rate: u32) -> u64 {
        start + ((self.seconds * rate as f64).ceil() as u64 + 1).min(kept_frames(rate, self.loop_end) as u64)
    }
}

/// The furthest a note is shifted from a zone's root, in semitones.
const MAX_SHIFT: f64 = 128.0;
/// The loudest a zone's own gain may be (+80 dB): beyond any real library.
const MAX_ZONE_GAIN: f32 = 10_000.0;
/// Peak level loaded instruments are normalised to (synth voices peak near 0.28).
const TARGET_PEAK: f32 = 0.4;

/// A zone's audio, read from disk when a note first needs it and only as far as
/// the notes play (a short harp pluck reads a second, not the whole ten-second
/// ring), stored as 16-bit. A longer note later reads further.
pub struct ZoneAudio {
    state: Mutex<Option<LoadedAudio>>,
    file: Option<Source>,
    /// One past the zone's loop, in frames (0: no loop, or not known yet). A looped
    /// zone is kept as far as its loop, past the ten seconds of the others.
    loop_end: std::sync::atomic::AtomicUsize,
}

/// Where a zone's audio lives on disk.
#[derive(Debug, Clone)]
enum Source {
    /// An audio file, from frame `start` to `end` (or its end).
    File(PathBuf, u64, Option<u64>),
    /// Raw 16-bit mono frames inside a container (a SoundFont): the data starts at
    /// byte `offset`; the zone is frames `start..end`, at `rate`.
    Raw16 { path: PathBuf, offset: u64, start: u64, end: u64, rate: u32 },
    /// A compressed sample inside a container (an SF3 SoundFont's Ogg Vorbis stream):
    /// `length` bytes at byte `offset`.
    Ogg { path: PathBuf, offset: u64, length: u64 },
}

impl Source {
    fn path(&self) -> &Path {
        match self {
            Source::File(p, ..) => p,
            Source::Raw16 { path, .. } => path,
            Source::Ogg { path, .. } => path,
        }
    }

    fn read(&self, limit: f64, loop_end: Option<usize>) -> Result<(Vec<f32>, u32, bool), String> {
        match self {
            Source::File(path, start, end) => zone_from_file(path, *start, *end, Some(limit), loop_end),
            Source::Raw16 { path, offset, start, end, rate } => raw16_slice(path, *offset, *start, *end, *rate, limit, loop_end),
            Source::Ogg { path, offset, length } => ogg_vorbis_slice(path, *offset, *length, limit, loop_end),
        }
    }
}

#[derive(Clone)]
struct LoadedAudio {
    audio: Arc<Vec<i16>>,
    rate: u32,
    /// Seconds of the sample read so far.
    seconds: f64,
    /// The whole sample (or the longest slice kept) is in memory.
    complete: bool,
    /// The loop end it was read for (0: none).
    loop_end: usize,
}

fn to_i16(audio: &[f32]) -> Vec<i16> {
    audio.iter().map(|s| (s * 32767.0).round().clamp(-32768.0, 32767.0) as i16).collect()
}

impl ZoneAudio {
    pub fn loaded(audio: Vec<f32>, rate: u32) -> Self {
        let seconds = audio.len() as f64 / rate.max(1) as f64;
        let loaded = LoadedAudio { audio: Arc::new(to_i16(&audio)), rate, seconds, complete: true, loop_end: 0 };
        ZoneAudio { state: Mutex::new(Some(loaded)), file: None, loop_end: Default::default() }
    }

    fn lazy(path: PathBuf, start: u64, end: Option<u64>) -> Self {
        ZoneAudio { state: Mutex::new(None), loop_end: Default::default(), file: Some(Source::File(path, start, end)) }
    }

    /// A compressed (Ogg Vorbis) sample: `length` bytes at byte `offset` of `path`.
    pub fn ogg(path: PathBuf, offset: u64, length: u64) -> Self {
        ZoneAudio { state: Mutex::new(None), loop_end: Default::default(), file: Some(Source::Ogg { path, offset, length }) }
    }

    /// Frames `start..end` of raw 16-bit mono data at byte `offset` of `path`.
    pub fn raw16(path: PathBuf, offset: u64, start: u64, end: u64, rate: u32) -> Self {
        ZoneAudio { state: Mutex::new(None), loop_end: Default::default(), file: Some(Source::Raw16 { path, offset, start, end, rate }) }
    }

    /// At least the first `seconds` of the sample (or all of it), and its rate.
    /// A file that cannot be read (checked to exist when the instrument loaded)
    /// plays as silence.
    pub fn get(&self, seconds: f64) -> (Arc<Vec<i16>>, u32) {
        let loop_end = self.loop_end.load(std::sync::atomic::Ordering::Relaxed);
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(l) = state.as_ref() {
            // (Read whole before its loop was known, it was cut at ten seconds: read again.)
            if (l.complete && l.loop_end == loop_end) || l.seconds >= seconds {
                return (l.audio.clone(), l.rate);
            }
        }
        let Some(source) = &self.file else {
            return (Arc::new(Vec::new()), 44_100);
        };
        // Read a little more than asked, so slightly longer notes need no second read.
        let longest = longest_seconds(loop_end > 0);
        let want = (seconds * 1.25).max(seconds + 0.5).min(longest);
        let loaded = match source.read(want, (loop_end > 0).then_some(loop_end)) {
            Ok((audio, rate, complete)) => LoadedAudio { audio: Arc::new(to_i16(&audio)), rate, seconds: want, complete, loop_end },
            Err(e) => {
                eprintln!("warning: {}", e);
                LoadedAudio { audio: Arc::new(Vec::new()), rate: 44_100, seconds: f64::INFINITY, complete: true, loop_end }
            }
        };
        let out = (loaded.audio.clone(), loaded.rate);
        *state = Some(loaded);
        out
    }

    /// All of the sample (up to the longest slice kept).
    pub fn all(&self) -> (Arc<Vec<i16>>, u32) {
        self.get(MAX_LOOPED_SECONDS)
    }

    /// The zone loops up to `end` (one past its last frame): keep its audio that far.
    pub fn set_loop(&self, end: Option<usize>) {
        self.loop_end.store(end.unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
    }

    /// Bytes held in memory.
    pub fn bytes(&self) -> usize {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map_or(0, |l| l.audio.len() * 2)
    }

    /// Let go of the audio (it is read again if a note needs it).
    pub fn unload(&self) {
        if self.file.is_some() {
            *self.state.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
    }
}

impl std::fmt::Debug for ZoneAudio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.state.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            Some(l) => write!(f, "{} samples at {} Hz", l.audio.len(), l.rate),
            None => write!(f, "not loaded ({:?})", self.file.as_ref().map(|f| f.path())),
        }
    }
}

#[derive(Debug)]
pub struct Zone {
    pub root: i32,
    pub lo: i32,
    pub hi: i32,
    pub fine_cents: f64,
    pub gain: f32,
    pub data: ZoneAudio,
    /// Loop points within the audio, for sustaining instruments.
    pub looping: Option<(usize, usize)>,
    /// False for unpitched one-shots (drums): always play at the root.
    pub pitched: bool,
    /// Velocities this zone plays at.
    pub lovel: u8,
    pub hivel: u8,
    /// Seconds the note takes to fade after it is released (None: the default).
    pub release: Option<f32>,
    /// How the note's level moves while it is held (SoundFont volume envelopes:
    /// a plucked or struck sound that fades even while the key is down).
    pub shape: Option<Shape>,
}

/// A held note's level over time: rise over `attack`, stay for `hold`, then fall
/// (linearly in decibels, 100 dB per `decay` seconds) to `sustain` (a gain, 0-1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub attack: f32,
    pub hold: f32,
    pub decay: f32,
    pub sustain: f32,
}

impl Shape {
    /// Level (0-1) `t` seconds into the note, attack not included.
    pub fn level(&self, t: f64) -> f32 {
        let t = t - (self.attack + self.hold) as f64;
        if t <= 0.0 {
            return 1.0;
        }
        let db = -100.0 * t / self.decay.max(0.001) as f64;
        (10f64.powf(db / 20.0) as f32).max(self.sustain)
    }
}

#[derive(Debug)]
pub struct Sampler {
    pub source: PathBuf,
    pub zones: Vec<Zone>,
}

/// Envelope settings from a line (`attack 0.3`, `release 0.1`); None keeps the
/// instrument's own.
#[derive(Debug, Clone, Copy, Default)]
pub struct Envelope {
    pub attack: Option<f64>,
    pub release: Option<f64>,
    /// Seconds of the recording to skip (a legato note leaves out its attack).
    pub offset: f64,
}

impl Zone {
    /// The zone played once as a hit (a drum), at its own rate and at most
    /// `max_seconds` long. A recording that ends in a loop (SoundFont and SNES-style
    /// cymbals keep only a short noise loop for their tail) plays on through the loop,
    /// fading by its volume envelope, then by its release: not cut off where the
    /// recording ends.
    pub fn hit(&self, max_seconds: f64) -> (Vec<f32>, u32) {
        let Some((loop_start, loop_end)) = self.looping else {
            let (mut audio, rate) = self.to_f32(max_seconds);
            if let Some(shape) = self.shape {
                for (i, s) in audio.iter_mut().enumerate() {
                    *s *= shape.level(i as f64 / rate as f64);
                }
            }
            return (audio, rate);
        };
        let (audio, rate) = self.data.all();
        if loop_end > audio.len() || loop_start >= loop_end {
            return self.to_f32(max_seconds);
        }
        // Held until the envelope has faded by 60 dB (or a second), then released.
        let held = match self.shape {
            Some(s) if s.sustain < 0.001 => (s.attack + s.hold) as f64 + 0.6 * s.decay as f64,
            _ => 1.0,
        }
        .min(max_seconds);
        let release = self.release.map_or(0.35, |r| r as f64).clamp(0.05, 2.0);
        let frames = ((held + release).min(max_seconds) * rate as f64) as usize;
        let mut out = Vec::with_capacity(frames);
        let mut position = 0usize;
        for i in 0..frames {
            if position >= loop_end {
                position = loop_start;
            }
            let t = i as f64 / rate as f64;
            let mut level = self.shape.map_or(1.0, |s| s.level(t)) as f64;
            if t > held {
                level *= (-4.0 * (t - held) / release).exp();
            }
            out.push(audio[position] as f32 / 32768.0 * self.gain * level as f32);
            position += 1;
        }
        // Nothing past the point where it has died away.
        let end = out.iter().rposition(|s| s.abs() > 1e-4).map_or(0, |i| i + 1);
        out.truncate(end);
        (out, rate)
    }

    /// Up to `seconds` of the zone as floats with its gain applied, and the rate.
    pub fn to_f32(&self, seconds: f64) -> (Vec<f32>, u32) {
        let (audio, rate) = self.data.get(seconds);
        let n = ((seconds * rate as f64) as usize).min(audio.len());
        (audio[..n].iter().map(|s| *s as f32 / 32768.0 * self.gain).collect(), rate)
    }
}

/// A shared sampler on a note. Compared by identity.
#[derive(Debug, Clone)]
pub struct SamplerRef(pub Arc<Sampler>, pub f64);

impl SamplerRef {
    /// Render through the sampler, retuned by this instrument's `tune` (cents).
    pub fn render(&self, frequency: f64, seconds: f64, volume: f32, velocity: u8, envelope: Envelope, sample_rate: u32) -> Vec<f32> {
        // A sample tuned +12 cents with `tune -12` must be asked for a slightly lower pitch.
        self.0.render(frequency * 2f64.powf(self.1 / 1200.0), seconds, volume, velocity, envelope, sample_rate)
    }

    /// [`Sampler::read`], retuned the same way.
    pub fn read(&self, frequency: f64, seconds: f64, velocity: u8, envelope: Envelope) -> Reading<'_> {
        self.0.read(frequency * 2f64.powf(self.1 / 1200.0), seconds, velocity, envelope)
    }
}

impl PartialEq for SamplerRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) && self.1 == other.1
    }
}

impl Sampler {
    /// Load (or fetch from the cache) the instrument at `path`.
    pub fn load(path: &Path) -> Result<Arc<Sampler>, String> {
        let cache = INSTRUMENTS.get_or_init(|| Mutex::new(HashMap::new()));
        let modified = std::fs::metadata(crate::soundfont::split(path).0).ok().and_then(|m| m.modified().ok());
        if let Some((stamp, sampler)) = cache.lock().unwrap_or_else(PoisonError::into_inner).get(path) {
            if *stamp == modified {
                return Ok(sampler.clone());
            }
        }
        let sampler = Arc::new(Self::load_uncached(path)?);
        cache.lock().unwrap_or_else(PoisonError::into_inner).insert(path.to_path_buf(), (modified, sampler.clone()));
        Ok(sampler)
    }

    pub(crate) fn load_uncached(path: &Path) -> Result<Sampler, String> {
        let (file, preset) = crate::soundfont::split(path);
        if !file.exists() {
            return Err(format!("'{}' does not exist", file.display()));
        }
        if !file.is_dir() {
            check_regular_file(&file)?;
        }
        let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let mut zones = if path.is_dir() {
            load_folder(path)?
        } else if ext == "sf2" || ext == "sf3" || preset.is_some() {
            crate::soundfont::load(path, &Selection::plain().velocities, None)?
        } else if ext == "exs" {
            load_exs(path, &Selection::plain())?
        } else if ext == "sfz" {
            load_sfz(path, &Selection::plain())?
        } else if DAW_EXTENSIONS.contains(&ext.as_str()) {
            load_daw(path, &ext, &Selection::plain())?
        } else {
            let root = note_in_name(&path.file_stem().unwrap_or_default().to_string_lossy()).unwrap_or(60);
            let (audio, rate) = read_audio(path, 0, None)?;
            vec![Zone {
                root,
                lo: 0,
                hi: 127,
                fine_cents: 0.0,
                gain: 1.0,
                data: ZoneAudio::loaded(audio, rate),
                looping: None,
                pitched: true,
                lovel: 0,
                hivel: 127,
                release: None,
                shape: None,
            }]
        };
        if zones.is_empty() {
            return Err(format!("no playable samples found in '{}'", path.display()));
        }
        // A damaged file can ask for an endless (or not-a-number) gain: keep it to one that is real.
        for z in &mut zones {
            z.gain = if z.gain.is_finite() { z.gain.clamp(-MAX_ZONE_GAIN, MAX_ZONE_GAIN) } else { 0.0 };
        }
        // One level for the whole instrument, so it sits with the synth voices. It is
        // set at the medium layer, so the soft and loud layers keep their recorded levels.
        // Measured on a few medium-layer notes across the range (reading every
        // note would load the whole library).
        let medium: Vec<&Zone> = zones.iter().filter(|z| (z.lovel..=z.hivel).contains(&DEFAULT_VELOCITY)).collect();
        let medium = if medium.is_empty() { zones.iter().collect() } else { medium };
        let mut probes: Vec<&Zone> = Vec::new();
        for key in [43, 55, 67, 79] {
            if let Some(z) = medium.iter().min_by_key(|z| (z.root - key).abs()) {
                if !probes.iter().any(|p| std::ptr::eq(*p, *z)) {
                    probes.push(z);
                }
            }
        }
        // Whole notes (swells and rolls peak late), let go again straight after.
        let peak = probes
            .iter()
            .map(|z| {
                let level = z.data.all().0.iter().fold(0i32, |m, s| m.max((*s as i32).abs())) as f32 / 32768.0 * z.gain;
                z.data.unload();
                level
            })
            .fold(0.0f32, f32::max);
        if peak > 1e-6 {
            for z in &mut zones {
                z.gain *= TARGET_PEAK / peak;
            }
        }
        zones.sort_by_key(|z| (z.lo, z.root, z.lovel));
        Ok(Sampler { source: path.to_path_buf(), zones })
    }

    /// The zone that plays `midi` at the default velocity.
    pub fn zone(&self, midi: i32) -> &Zone {
        self.zone_at(midi, DEFAULT_VELOCITY)
    }

    /// The zone that plays `midi` at `velocity`: one whose key range covers the note
    /// (else the nearest root), from the velocity layer nearest `velocity`.
    pub fn zone_at(&self, midi: i32, velocity: u8) -> &Zone {
        let distance = |z: &Zone| {
            if velocity < z.lovel {
                (z.lovel - velocity) as i32
            } else if velocity > z.hivel {
                (velocity - z.hivel) as i32
            } else {
                0
            }
        };
        let covering = self.zones.iter().filter(|z| z.lo <= midi && midi <= z.hi);
        covering
            .min_by_key(|z| distance(z))
            .unwrap_or_else(|| self.zones.iter().min_by_key(|z| ((z.root - midi).abs(), distance(z))).unwrap())
    }

    /// Bytes of audio held in memory.
    pub fn memory_bytes(&self) -> usize {
        self.zones.iter().map(|z| z.data.bytes()).sum()
    }

    /// Let go of all loaded audio (it is read again when needed).
    pub fn unload(&self) {
        for z in &self.zones {
            z.data.unload();
        }
    }

    /// Whether this instrument has recorded loudness layers.
    pub fn has_layers(&self) -> bool {
        self.zones.iter().any(|z| z.lovel > 0 || z.hivel < 127)
    }

    /// A zone whose range covers `key` exactly (for drum kits).
    pub fn zone_exact(&self, key: i32) -> Option<&Zone> {
        self.zones.iter().find(|z| z.lo <= key && key <= z.hi)
    }

    /// Render a note held for `seconds` at `frequency`, from the layer for `velocity`.
    pub fn render(&self, frequency: f64, seconds: f64, volume: f32, velocity: u8, envelope: Envelope, sample_rate: u32) -> Vec<f32> {
        self.read(frequency, seconds, velocity, envelope).play(volume, sample_rate)
    }

    /// The first half of [`Sampler::render`]: choose the zone and read as much of its
    /// recording as the note needs (loading it if need be). [`Reading::play`] makes the note
    /// from that, and can run on any thread.
    pub fn read(&self, frequency: f64, seconds: f64, velocity: u8, envelope: Envelope) -> Reading<'_> {
        let midi = 69.0 + 12.0 * (frequency / 440.0).log2();
        let zone = self.zone_at(midi.round() as i32, velocity);
        // Never more than a keyboard and a half away (a damaged instrument file can claim a
        // root or tuning far beyond any key, which would read the sample impossibly fast).
        let semitones = if zone.pitched { (midi - zone.root as f64 - zone.fine_cents / 100.0).clamp(-MAX_SHIFT, MAX_SHIFT) } else { 0.0 };
        let semitones = if semitones.is_nan() { 0.0 } else { semitones };
        // The library's own release (string sections ring on for most of a second);
        // otherwise a short one, longer for sustaining (looped) sounds.
        let release = if !zone.pitched {
            0.0
        } else if let Some(r) = envelope.release {
            r.clamp(0.005, 4.0)
        } else {
            zone.release.map(|r| r as f64).unwrap_or(if zone.looping.is_some() { 0.35 } else { 0.25 }).clamp(0.03, 2.0)
        };
        // A line's `attack` wins over the instrument's own.
        let attack_time = envelope.attack.unwrap_or(zone.shape.map_or(0.002, |s| s.attack as f64)).max(0.001);
        // An unpitched hit plays to its end, at most the longest slice kept.
        let total = if zone.pitched { seconds + release } else { MAX_ZONE_SECONDS };
        // Read only as much of the sample as this note plays (a loop needs up to its end).
        let ratio = 2f64.powf(semitones / 12.0);
        let skip = if zone.pitched { envelope.offset.max(0.0) } else { 0.0 };
        if zone.pitched {
            zone.data.set_loop(zone.looping.map(|(_, end)| end));
        }
        let (mut audio, mut rate) = zone.data.get(if total.is_finite() { total * ratio + skip } else { MAX_ZONE_SECONDS });
        if let Some((_, loop_end)) = zone.looping {
            if audio.len() < loop_end && (total * ratio * rate as f64) as usize > audio.len() {
                (audio, rate) = zone.data.get((loop_end + 16) as f64 / rate as f64);
            }
        }
        Reading { zone, audio, rate, seconds, release, attack_time, total, ratio, skip }
    }
}

/// A note's zone and as much of its recording as it plays (see [`Sampler::read`]).
pub struct Reading<'a> {
    zone: &'a Zone,
    audio: Arc<Vec<i16>>,
    rate: u32,
    seconds: f64,
    release: f64,
    attack_time: f64,
    total: f64,
    ratio: f64,
    skip: f64,
}

impl Reading<'_> {
    /// The note at `volume`, at `sample_rate`.
    pub fn play(&self, volume: f32, sample_rate: u32) -> Vec<f32> {
        let Reading { zone, ref audio, rate, seconds, release, attack_time, total, ratio, skip } = *self;
        let sr = sample_rate as f64;
        let step = ratio * rate as f64 / sample_rate as f64;
        // A hit never loops (it would ring for ever).
        // A loop ending at or a few frames past the end of the audio (a compressed sample
        // decodes a little short of its original length) ends one frame before the end,
        // so the frame after it can still be read for interpolation.
        let looping = zone
            .looping
            .map(|(a, b)| (a, if b + 1 > audio.len() && b + 1 - audio.len() <= 256 { audio.len().saturating_sub(1) } else { b }))
            .filter(|(a, b)| zone.pitched && a + 4 < *b && *b < audio.len());
        let gain = zone.gain * volume;
        let mut out = Vec::new();
        // A legato note starts past the recording's attack (never into a loop).
        let mut position = (skip * rate as f64).min(looping.map_or(f64::MAX, |(a, _)| a as f64));
        let mut i = 0usize;
        loop {
            let t = i as f64 / sr;
            if t >= total {
                break;
            }
            if let Some((start, end)) = looping {
                let length = (end - start) as f64;
                // A step many loops long (a very high note) wraps in one go.
                if position - end as f64 >= 64.0 * length {
                    position = start as f64 + (position - start as f64).rem_euclid(length);
                }
                while position >= end as f64 {
                    position -= length;
                }
            }
            // (Also ends a position that is not a number.)
            if position.is_nan() || position >= audio.len() as f64 - 1.0 {
                break;
            }
            let index = position as usize;
            let frac = (position - index as f64) as f32;
            let (a, b) = (audio[index] as f32, audio[index + 1] as f32);
            let value = (a + (b - a) * frac) / 32768.0;
            // (A note let go before its attack is done stays where it got to as it fades.)
            let rising = if zone.pitched { t.min(seconds) } else { t };
            let attack = (rising / attack_time).min(1.0) * zone.shape.map_or(1.0, |s| s.level(t + skip)) as f64;
            // After release: an exponential fade (as a room or a string dies away), cut to 0 at the end.
            let env = if zone.pitched && t > seconds {
                let x = (t - seconds) / release;
                ((-4.0 * x).exp() - (-4.0f64).exp()).max(0.0) / (1.0 - (-4.0f64).exp())
            } else {
                1.0
            };
            out.push(value * gain * (attack * env) as f32);
            position += step;
            i += 1;
        }
        out
    }
}

impl Sampler {
    /// A one-shot copy of the zone at `key` (for drums), at its own sample rate.
    pub fn one_shot(&self, key: i32) -> Option<(Vec<f32>, u32)> {
        let zone = self.zone_exact(key)?;
        Some(zone.to_f32(MAX_ZONE_SECONDS))
    }
}

// ---- note names ----------------------------------------------------------------

/// Parse a note name such as `C4`, `F#2`, `Bb-1` or `db3` (C4 = 60).
pub fn parse_note_name(text: &str) -> Option<i32> {
    let t = text.trim();
    if let Ok(n) = t.parse::<i32>() {
        return (0..=127).contains(&n).then_some(n);
    }
    let mut chars = t.chars();
    let letter = chars.next()?.to_ascii_uppercase();
    let pc = match letter {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest: String = chars.collect();
    let (accidental, octave) = if let Some(r) = rest.strip_prefix('#').or_else(|| rest.strip_prefix('s')) {
        (1, r)
    } else if let Some(r) = rest.strip_prefix('b') {
        (-1, r)
    } else {
        (0, rest.as_str())
    };
    let octave: i32 = octave.parse().ok()?;
    let midi = (octave + 1) * 12 + pc + accidental;
    (0..=127).contains(&midi).then_some(midi)
}

/// Find a note name or MIDI number in a file name, preferring the last one.
fn note_in_name(name: &str) -> Option<i32> {
    let words: Vec<&str> = name.split([' ', '_', '.', '(', ')', ',']).filter(|w| !w.is_empty()).collect();
    for word in words.iter().rev() {
        // `C4`, `F#2`, `Bb3`; also inside a word like `PianoC4` (take the tail)
        for start in 0..word.len() {
            if !word.is_char_boundary(start) {
                continue;
            }
            let tail = &word[start..];
            if tail.chars().next().is_some_and(|c| "ABCDEFGabcdefg".contains(c)) {
                if let Some(n) = parse_note_name(tail) {
                    if tail.chars().last().is_some_and(|c| c.is_ascii_digit()) {
                        return Some(n);
                    }
                }
            }
        }
        if let Ok(n) = word.parse::<i32>() {
            if (21..=108).contains(&n) {
                return Some(n);
            }
        }
    }
    None
}

// ---- audio files ---------------------------------------------------------------

#[derive(Clone, Copy)]
enum Encoding {
    Int { bits: u16, big_endian: bool },
    Float32 { big_endian: bool },
}

struct PcmLayout {
    data_offset: u64,
    frames: u64,
    channels: u16,
    rate: u32,
    encoding: Encoding,
}

impl PcmLayout {
    /// Refuse what no real file has, and trust no frame count beyond the bytes the file holds:
    /// a damaged or hostile header must not crash or exhaust memory.
    fn checked(self, file: &File) -> Result<PcmLayout, String> {
        let bits_ok = match self.encoding {
            Encoding::Int { bits, .. } => (8..=32).contains(&bits),
            Encoding::Float32 { .. } => true,
        };
        if !bits_ok || !(1..=64).contains(&self.channels) || !(1..=768_000).contains(&self.rate) {
            return Err(format!("unsupported audio layout ({} channels at {} Hz)", self.channels, self.rate));
        }
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        let frames = self.frames.min(size.saturating_sub(self.data_offset) / self.bytes_per_frame());
        Ok(PcmLayout { frames, ..self })
    }

    fn bytes_per_frame(&self) -> u64 {
        let bytes = match self.encoding {
            Encoding::Int { bits, .. } => (bits as u64).div_ceil(8),
            Encoding::Float32 { .. } => 4,
        };
        bytes * self.channels as u64
    }
}

// ---- opening files -----------------------------------------------------------------

// Instruments and samples are often downloaded, so every file one names is opened
// through `open_file`: a device (`/dev/zero`, `/dev/stdin`), a FIFO or a socket is
// refused before anything is read from it, and so is a file too large to be what
// it claims.

/// Most bytes of a text or preset file: an .sfz and each file it #includes, a Decent
/// Sampler, EXS or Ableton preset. Real ones are kilobytes (a large orchestral .exs or
/// a generated .sfz is a megabyte or two), so 16 MB leaves plenty of room while
/// keeping a file that is read whole, and parsed, small.
pub(crate) const MAX_PRESET_BYTES: u64 = 16 << 20;
/// Most bytes of an audio file or SoundFont. The largest SoundFonts in use are about
/// 1.5 GB and an hour of 96 kHz 24-bit stereo WAV is about 2 GB; these are mostly
/// read in slices (and decoding stops at [`MAX_DECODED_SAMPLES`]), so the limit only
/// turns away what cannot be an instrument.
pub(crate) const MAX_MEDIA_BYTES: u64 = 2 << 30;

/// Open without waiting for a FIFO's writer (the opened file is checked straight
/// after; on a regular file the flag changes nothing). `O_NONBLOCK`, whose value
/// depends on the system; elsewhere the check before opening has to do.
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly",
    all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "mips",
            target_arch = "mips32r6",
            target_arch = "mips64",
            target_arch = "mips64r6",
            target_arch = "sparc",
            target_arch = "sparc64"
        ))
    )
))]
fn without_waiting(options: &mut std::fs::OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    let flag = if cfg!(any(target_os = "linux", target_os = "android")) { 0o4000 } else { 0x0004 };
    options.custom_flags(flag);
}
#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly",
    all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "mips",
            target_arch = "mips32r6",
            target_arch = "mips64",
            target_arch = "mips64r6",
            target_arch = "sparc",
            target_arch = "sparc64"
        ))
    )
)))]
fn without_waiting(_options: &mut std::fs::OpenOptions) {}

/// `path` if it is a regular file (following links), for decoders that open the file
/// themselves.
pub(crate) fn check_regular_file(path: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot read '{}': {}", path.display(), e))?;
    if !meta.is_file() {
        return Err(format!("'{}' is not a regular file", path.display()));
    }
    Ok(())
}

/// Open `path` for reading if it is a regular file of at most `limit` bytes. The
/// opened file itself is checked (fstat), so a path swapped for a device or FIFO
/// after the first look is still refused, and opening a FIFO does not wait.
pub(crate) fn open_file(path: &Path, limit: u64) -> Result<File, String> {
    check_regular_file(path)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    without_waiting(&mut options);
    let file = options.open(path).map_err(|e| format!("cannot read '{}': {}", path.display(), e))?;
    let meta = file.metadata().map_err(|e| format!("cannot read '{}': {}", path.display(), e))?;
    if !meta.is_file() {
        return Err(format!("'{}' is not a regular file", path.display()));
    }
    if meta.len() > limit {
        return Err(format!("'{}' is larger than {} MB", path.display(), limit >> 20));
    }
    Ok(file)
}

/// The whole of a regular file of at most `limit` bytes (see [`open_file`]). Reads at
/// most `limit` bytes even if the file grows meanwhile.
pub(crate) fn read_file(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let file = open_file(path, limit)?;
    let mut bytes = Vec::with_capacity(file.metadata().map_or(0, |m| m.len()) as usize);
    file.take(limit + 1).read_to_end(&mut bytes).map_err(|e| format!("cannot read '{}': {}", path.display(), e))?;
    if bytes.len() as u64 > limit {
        return Err(format!("'{}' is larger than {} MB", path.display(), limit >> 20));
    }
    Ok(bytes)
}

/// Read frames `start..end` (all of them when `end` is None) as mono f32.
pub fn read_audio(path: &Path, start: u64, end: Option<u64>) -> Result<(Vec<f32>, u32), String> {
    read_audio_limited(path, start, end, None)
}

/// Like [`read_audio`], reading at most as much as `limit` says (from `start`).
fn read_audio_limited(path: &Path, start: u64, end: Option<u64>, limit: Option<Limit>) -> Result<(Vec<f32>, u32), String> {
    let limit_end = |layout: &PcmLayout| match limit {
        Some(limit) => {
            let cap = limit.stop(start, layout.rate);
            Some(end.map_or(cap, |e| e.min(cap)))
        }
        None => end,
    };
    let mut file = open_file(path, MAX_MEDIA_BYTES)?;
    let mut magic = [0u8; 12];
    file.read_exact(&mut magic).map_err(|_| format!("'{}' is too short to be audio", path.display()))?;
    if magic.starts_with(b"version https://git-lfs") {
        return Err(format!("'{}' is a Git LFS pointer, not audio (run `git lfs pull`)", path.display()));
    }
    let layout = match &magic[..4] {
        b"RIFF" => wav_layout(&mut file),
        b"FORM" => aiff_layout(&mut file),
        b"caff" => caf_layout(&mut file),
        _ => Err(String::new()),
    };
    match layout {
        Ok(layout) => {
            let end = limit_end(&layout);
            read_pcm(&mut file, &layout, start, end)
        }
        Err(_) => {
            // FLAC and Ogg Vorbis: decoded by salt itself, on every platform.
            if let Some(decoded) = decode_portable(path, &magic, start, end, limit) {
                let (channels, rate) = decoded?;
                let count = channels.len().max(1) as f32;
                let frames = channels.iter().map(|c| c.len()).min().unwrap_or(0);
                return Ok(((0..frames).map(|i| channels.iter().map(|c| c[i]).sum::<f32>() / count).collect(), rate));
            }
            // Compressed (ALAC, AAC, MP3): on macOS decode just this slice.
            #[cfg(target_os = "macos")]
            if let Ok((channels, rate)) = crate::ext_audio::read_slice(path, start, end, limit.map(|l| l.seconds)) {
                let count = channels.len().max(1) as f32;
                let frames = channels.first().map_or(0, |c| c.len());
                return Ok(((0..frames).map(|i| channels.iter().map(|c| c[i]).sum::<f32>() / count).collect(), rate));
            }
            let converted = convert_with_afconvert(path)?;
            let mut file = open_file(&converted, MAX_MEDIA_BYTES)?;
            file.read_exact(&mut magic).map_err(|e| e.to_string())?;
            let layout = wav_layout(&mut file).map_err(|e| format!("cannot read converted '{}': {}", path.display(), e))?;
            let end = limit_end(&layout);
            read_pcm(&mut file, &layout, start, end)
        }
    }
}

/// Left and right of an audio file (a mono file gives the same on both), for
/// stereo impulse responses.
pub fn read_audio_stereo(path: &Path) -> Result<(Vec<f32>, Vec<f32>, u32), String> {
    let mut file = open_file(path, MAX_MEDIA_BYTES)?;
    let mut magic = [0u8; 12];
    file.read_exact(&mut magic).map_err(|_| format!("'{}' is too short to be audio", path.display()))?;
    let layout = match &magic[..4] {
        b"RIFF" => wav_layout(&mut file),
        b"FORM" => aiff_layout(&mut file),
        b"caff" => caf_layout(&mut file),
        _ => Err(String::new()),
    };
    let (layout, mut file) = match layout {
        Ok(l) => (l, file),
        Err(_) => {
            if let Some(decoded) = decode_portable(path, &magic, 0, None, None) {
                let (channels, rate) = decoded?;
                let mut channels = channels.into_iter();
                let left = channels.next().unwrap_or_default();
                let right = channels.next().unwrap_or_else(|| left.clone());
                return Ok((left, right, rate));
            }
            let converted = convert_with_afconvert(path)?;
            let mut file = open_file(&converted, MAX_MEDIA_BYTES)?;
            file.read_exact(&mut magic).map_err(|e| e.to_string())?;
            (wav_layout(&mut file).map_err(|e| format!("cannot read converted '{}': {}", path.display(), e))?, file)
        }
    };
    let channels = read_pcm_channels(&mut file, &layout, 0, None)?;
    let left = channels[0].clone();
    let right = channels.get(1).cloned().unwrap_or_else(|| left.clone());
    Ok((left, right, layout.rate))
}

fn read_pcm(file: &mut File, layout: &PcmLayout, start: u64, end: Option<u64>) -> Result<(Vec<f32>, u32), String> {
    let channels = read_pcm_channels(file, layout, start, end)?;
    let count = channels.len().max(1) as f32;
    let frames = channels.first().map_or(0, |c| c.len());
    let mono = (0..frames).map(|i| channels.iter().map(|c| c[i]).sum::<f32>() / count).collect();
    Ok((mono, layout.rate))
}

/// Every channel of a slice of a PCM file, separately.
fn read_pcm_channels(file: &mut File, layout: &PcmLayout, start: u64, end: Option<u64>) -> Result<Vec<Vec<f32>>, String> {
    let end = end.unwrap_or(layout.frames).min(layout.frames);
    let channels = layout.channels.max(1) as usize;
    if start >= end {
        return Ok(vec![Vec::new(); channels]);
    }
    let bpf = layout.bytes_per_frame();
    file.seek(SeekFrom::Start(layout.data_offset + start * bpf)).map_err(|e| e.to_string())?;
    let mut raw = vec![0u8; ((end - start) * bpf) as usize];
    let got = read_up_to(file, &mut raw).map_err(|e| e.to_string())?;
    raw.truncate(got - got % bpf as usize);
    let sample_bytes = bpf as usize / channels;
    let decode = |b: &[u8]| -> f32 {
        match layout.encoding {
            Encoding::Int { bits, big_endian } => {
                let mut v: i32 = 0;
                for k in 0..sample_bytes {
                    let byte = if big_endian { b[k] } else { b[sample_bytes - 1 - k] };
                    v = (v << 8) | byte as i32;
                }
                let shift = 32 - 8 * sample_bytes as i32;
                let v = (v << shift) >> shift; // sign-extend
                let _ = bits;
                v as f32 / (1u64 << (8 * sample_bytes - 1)) as f32
            }
            Encoding::Float32 { big_endian } => {
                let a = [b[0], b[1], b[2], b[3]];
                let v = if big_endian { f32::from_be_bytes(a) } else { f32::from_le_bytes(a) };
                // A damaged float file can hold NaN or infinity: one would spread through the
                // whole mix (the reverb and the echo carry it on), so it plays as silence.
                if v.is_finite() {
                    v
                } else {
                    0.0
                }
            }
        }
    };
    let mut out = vec![Vec::with_capacity(raw.len() / bpf as usize); channels];
    for frame in raw.chunks_exact(bpf as usize) {
        for (c, sample) in frame.chunks_exact(sample_bytes).enumerate() {
            out[c].push(decode(sample));
        }
    }
    Ok(out)
}

fn read_up_to(file: &mut File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        let n = file.read(&mut buf[total..])?;
        if n == 0 {
            break;
        }
        total += n;
    }
    Ok(total)
}

/// Where a 16-bit mono PCM WAV keeps its samples, for streaming it:
/// (byte offset of the first sample, frames, sample rate).
pub fn wav_pcm16_mono(path: &Path) -> Result<(u64, u64, u32), String> {
    let mut file = open_file(path, MAX_MEDIA_BYTES)?;
    let mut magic = [0u8; 12];
    file.read_exact(&mut magic).map_err(|_| format!("'{}' is too short to be audio", path.display()))?;
    if &magic[..4] != b"RIFF" {
        return Err(format!("'{}' is not a WAV file", path.display()));
    }
    let layout = wav_layout(&mut file)?;
    match layout.encoding {
        Encoding::Int { bits: 16, big_endian: false } if layout.channels == 1 => Ok((layout.data_offset, layout.frames, layout.rate)),
        _ => Err(format!("'{}' is not 16-bit mono PCM (export the song again with salt-lang export)", path.display())),
    }
}

fn wav_layout(file: &mut File) -> Result<PcmLayout, String> {
    // RIFF header already read (12 bytes)
    let (mut fmt, mut data) = (None, None);
    loop {
        let mut h = [0u8; 8];
        if file.read_exact(&mut h).is_err() {
            break;
        }
        let size = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as u64;
        let pos = file.stream_position().map_err(|e| e.to_string())?;
        match &h[..4] {
            b"fmt " => {
                let mut f = vec![0u8; size.min(64) as usize];
                file.read_exact(&mut f).map_err(|e| e.to_string())?;
                fmt = Some(f);
            }
            b"data" => data = Some((pos, size)),
            _ => {}
        }
        file.seek(SeekFrom::Start(pos + size + size % 2)).map_err(|e| e.to_string())?;
        if fmt.is_some() && data.is_some() {
            break;
        }
    }
    let f = fmt.ok_or("WAV without a fmt chunk")?;
    let (offset, size) = data.ok_or("WAV without a data chunk")?;
    if f.len() < 16 {
        return Err("WAV with a damaged fmt chunk".into());
    }
    let mut tag = u16::from_le_bytes([f[0], f[1]]);
    let channels = u16::from_le_bytes([f[2], f[3]]);
    let rate = u32::from_le_bytes([f[4], f[5], f[6], f[7]]);
    let bits = u16::from_le_bytes([f[14], f[15]]);
    if tag == 0xFFFE && f.len() >= 26 {
        tag = u16::from_le_bytes([f[24], f[25]]); // WAVE_FORMAT_EXTENSIBLE sub-format
    }
    let encoding = match (tag, bits) {
        (1, 8..=32) => Encoding::Int { bits, big_endian: false },
        (3, 32) => Encoding::Float32 { big_endian: false },
        _ => return Err(format!("unsupported WAV encoding (format {}, {} bits)", tag, bits)),
    };
    if bits == 8 {
        return Err("8-bit WAV is not supported".into());
    }
    let layout = PcmLayout { data_offset: offset, frames: 0, channels, rate, encoding };
    let frames = size / layout.bytes_per_frame().max(1);
    PcmLayout { frames, ..layout }.checked(file)
}

fn aiff_layout(file: &mut File) -> Result<PcmLayout, String> {
    let (mut comm, mut ssnd) = (None, None);
    loop {
        let mut h = [0u8; 8];
        if file.read_exact(&mut h).is_err() {
            break;
        }
        let size = u32::from_be_bytes([h[4], h[5], h[6], h[7]]) as u64;
        let pos = file.stream_position().map_err(|e| e.to_string())?;
        match &h[..4] {
            b"COMM" => {
                let mut c = vec![0u8; size.min(64) as usize];
                file.read_exact(&mut c).map_err(|e| e.to_string())?;
                comm = Some(c);
            }
            b"SSND" => {
                let mut o = [0u8; 4];
                file.read_exact(&mut o).map_err(|e| e.to_string())?;
                ssnd = Some(pos + 8 + u32::from_be_bytes(o) as u64);
            }
            _ => {}
        }
        file.seek(SeekFrom::Start(pos + size + size % 2)).map_err(|e| e.to_string())?;
        if comm.is_some() && ssnd.is_some() {
            break;
        }
    }
    let c = comm.ok_or("AIFF without a COMM chunk")?;
    let offset = ssnd.ok_or("AIFF without sound data")?;
    if c.len() < 18 {
        return Err("AIFF with a damaged COMM chunk".into());
    }
    let channels = u16::from_be_bytes([c[0], c[1]]);
    let frames = u32::from_be_bytes([c[2], c[3], c[4], c[5]]) as u64;
    let bits = u16::from_be_bytes([c[6], c[7]]);
    let rate = extended_to_f64(&c[8..18]) as u32;
    let compression = if c.len() >= 22 { &c[18..22] } else { b"NONE" };
    let encoding = match compression {
        b"NONE" | b"twos" => Encoding::Int { bits, big_endian: true },
        b"sowt" => Encoding::Int { bits, big_endian: false },
        b"fl32" | b"FL32" => Encoding::Float32 { big_endian: true },
        _ => return Err("compressed AIFF".into()),
    };
    PcmLayout { data_offset: offset, frames, channels, rate, encoding }.checked(file)
}

/// 80-bit IEEE extended (AIFF sample rates).
fn extended_to_f64(b: &[u8]) -> f64 {
    let exponent = (((b[0] & 0x7f) as i32) << 8 | b[1] as i32) - 16383;
    let mantissa = u64::from_be_bytes([b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9]]);
    let value = mantissa as f64 * 2f64.powi(exponent - 63);
    if b[0] & 0x80 != 0 {
        -value
    } else {
        value
    }
}

fn caf_layout(file: &mut File) -> Result<PcmLayout, String> {
    // 'caff' + version + flags already read (8 bytes) plus 4 more: rewind to 8.
    file.seek(SeekFrom::Start(8)).map_err(|e| e.to_string())?;
    let mut desc = None;
    let mut data = None;
    loop {
        let mut h = [0u8; 12];
        if file.read_exact(&mut h).is_err() {
            break;
        }
        let size = i64::from_be_bytes([h[4], h[5], h[6], h[7], h[8], h[9], h[10], h[11]]);
        let pos = file.stream_position().map_err(|e| e.to_string())?;
        match &h[..4] {
            b"desc" => {
                let mut d = [0u8; 32];
                file.read_exact(&mut d).map_err(|e| e.to_string())?;
                desc = Some(d);
            }
            b"data" => {
                let len = if size < 0 { None } else { Some((size as u64).saturating_sub(4)) };
                data = Some((pos + 4, len));
                break;
            }
            _ => {}
        }
        if size < 0 {
            break;
        }
        file.seek(SeekFrom::Start(pos + size as u64)).map_err(|e| e.to_string())?;
    }
    let d = desc.ok_or("CAF without a desc chunk")?;
    let (offset, len) = data.ok_or("CAF without a data chunk")?;
    let rate = f64::from_be_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]) as u32;
    if &d[8..12] != b"lpcm" {
        return Err("compressed CAF".into());
    }
    let flags = u32::from_be_bytes([d[12], d[13], d[14], d[15]]);
    let channels = u32::from_be_bytes([d[24], d[25], d[26], d[27]]) as u16;
    let bits = u32::from_be_bytes([d[28], d[29], d[30], d[31]]) as u16;
    let (float, little) = (flags & 1 != 0, flags & 2 != 0);
    let encoding = if float && bits == 32 {
        Encoding::Float32 { big_endian: !little }
    } else if !float {
        Encoding::Int { bits, big_endian: !little }
    } else {
        return Err("64-bit float CAF".into());
    };
    let layout = PcmLayout { data_offset: offset, frames: 0, channels, rate, encoding };
    let total = match len {
        Some(l) => l,
        None => file.metadata().map(|m| m.len()).unwrap_or(0).saturating_sub(offset),
    };
    let frames = total / layout.bytes_per_frame().max(1);
    PcmLayout { frames, ..layout }.checked(file)
}

/// FLAC and Ogg Vorbis files, which salt decodes itself on every platform: frames
/// `start..end` (or up to `seconds` of them) of each channel, and the rate. None for
/// any other format.
fn decode_portable(
    path: &Path,
    magic: &[u8],
    start: u64,
    end: Option<u64>,
    limit: Option<Limit>,
) -> Option<Result<(Vec<Vec<f32>>, u32), String>> {
    let slice = |channels: Vec<Vec<f32>>, rate: u32| {
        let cap = limit.map(|l| l.stop(start, rate));
        let stop = match (end, cap) {
            (Some(e), Some(c)) => Some(e.min(c)),
            (e, c) => e.or(c),
        };
        channels
            .into_iter()
            .map(|mut c| {
                // Cut in place: a second copy of a long recording would double the memory.
                let from = (start as usize).min(c.len());
                let to = stop.map_or(c.len(), |s| (s as usize).clamp(from, c.len()));
                c.truncate(to);
                c.drain(..from);
                c
            })
            .collect::<Vec<_>>()
    };
    // A FLAC file may start with an ID3 tag (some taggers write one).
    let tag = flac_after_id3(path, magic);
    if let Some(offset) = tag {
        return Some(read_flac(path, offset, start, end, limit).map(|(c, rate)| (slice(c, rate), rate)));
    }
    match magic.get(..4)? {
        b"fLaC" => Some(read_flac(path, 0, start, end, limit).map(|(c, rate)| (slice(c, rate), rate))),
        b"OggS" => Some(
            read_file(path, MAX_MEDIA_BYTES)
                .and_then(|bytes| decode_ogg_vorbis(&bytes, f64::INFINITY))
                .map(|(mono, rate, _)| (slice(vec![mono], rate), rate))
                .map_err(|e| format!("cannot decode '{}': {}", path.display(), e)),
        ),
        _ => None,
    }
}

/// Where the FLAC stream starts in a file that opens with an ID3 tag (None if it doesn't).
fn flac_after_id3(path: &Path, magic: &[u8]) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    if magic.len() < 10 || &magic[..3] != b"ID3" {
        return None;
    }
    // The tag's size: four 7-bit bytes, plus the 10-byte header (and a footer if flagged).
    let size = magic[6..10].iter().fold(0u64, |n, b| (n << 7) | (*b & 0x7f) as u64);
    let offset = 10 + size + if magic[5] & 0x10 != 0 { 10 } else { 0 };
    let mut file = open_file(path, MAX_MEDIA_BYTES).ok()?;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut head = [0u8; 4];
    file.read_exact(&mut head).ok()?;
    (&head == b"fLaC").then_some(offset)
}

/// The most samples (all channels together) salt decodes from one compressed file: about
/// 11 minutes of 48 kHz stereo (256 MB). A small file can claim far more (silence compresses to almost
/// nothing), so decoding stops here whatever the file says.
pub(crate) const MAX_DECODED_SAMPLES: usize = 1 << 26;

/// Decode a FLAC stream (at `offset` in the file) from its start up to frame `end` (or
/// `start` plus `seconds`), every channel.
fn read_flac(path: &Path, offset: u64, start: u64, end: Option<u64>, limit: Option<Limit>) -> Result<(Vec<Vec<f32>>, u32), String> {
    use std::io::{Seek, SeekFrom};
    let fail = |e: claxon::Error| format!("cannot decode '{}': {}", path.display(), e);
    let mut file = open_file(path, MAX_MEDIA_BYTES)?;
    file.seek(SeekFrom::Start(offset)).map_err(|e| format!("cannot read '{}': {}", path.display(), e))?;
    let mut reader = claxon::FlacReader::new(std::io::BufReader::new(file)).map_err(fail)?;
    let info = reader.streaminfo();
    let (rate, count, bits) = (info.sample_rate, info.channels as usize, info.bits_per_sample);
    if rate == 0 || count == 0 || !(4..=32).contains(&bits) {
        return Err(format!("unsupported FLAC layout in '{}'", path.display()));
    }
    let cap = limit.map(|l| l.stop(start, rate));
    let stop = match (end, cap) {
        (Some(e), Some(c)) => Some(e.min(c)),
        (e, c) => e.or(c),
    };
    let scale = 1.0 / (1u64 << (bits - 1)) as f32;
    // Salt plays at most two channels: more (surround) are folded into left and right as
    // they decode, so a file that claims many channels cannot multiply the memory.
    let kept = count.min(2);
    // Room for the whole stream up front when its length is known: growing a long buffer
    // copies it and briefly holds it twice.
    let frames = info.samples.map_or(0, |n| n.min(stop.unwrap_or(u64::MAX))) as usize;
    let mut channels: Vec<Vec<f32>> = vec![Vec::with_capacity(frames.min(MAX_DECODED_SAMPLES / kept)); kept];
    let mut blocks = reader.blocks();
    let mut buffer = Vec::new();
    while stop.is_none_or(|s| (channels[0].len() as u64) < s) && channels[0].len() * kept < MAX_DECODED_SAMPLES {
        let block = match blocks.read_next_or_eof(buffer) {
            Ok(Some(block)) => block,
            Ok(None) => break,
            // A damaged tail: keep what decoded.
            Err(_) if !channels[0].is_empty() => break,
            Err(e) => return Err(fail(e)),
        };
        for (k, channel) in channels.iter_mut().enumerate() {
            let sources: Vec<&[i32]> = (k..count).step_by(kept).map(|c| block.channel(c as u32)).collect();
            let share = scale / sources.len() as f32;
            let frames = sources.iter().map(|c| c.len()).min().unwrap_or(0);
            channel.extend((0..frames).map(|i| sources.iter().map(|c| c[i] as f32).sum::<f32>() * share));
        }
        buffer = block.into_buffer();
    }
    Ok((channels, rate))
}

/// Most bytes of decoded WAVs kept in the conversion cache: older ones go first.
const AFCONVERT_CACHE_BYTES: u64 = 2 << 30;

/// Decode any format macOS understands to a cached 16-bit WAV.
fn convert_with_afconvert(path: &Path) -> Result<PathBuf, String> {
    if !cfg!(target_os = "macos") {
        return Err(format!(
            "'{}' is in a format salt cannot read on this system: convert it to WAV, AIFF, FLAC or Ogg Vorbis",
            path.display()
        ));
    }
    // afconvert opens the file itself: hand it only a regular file.
    check_regular_file(path)?;
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    if let Ok(m) = std::fs::metadata(path).and_then(|m| m.modified()) {
        m.hash(&mut hasher);
    }
    let dir = std::env::temp_dir().join("salt-sample-cache");
    let out = dir.join(format!("{:016x}.wav", hasher.finish()));
    if out.exists() {
        return Ok(out);
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // Written beside it and moved into place when complete, so a reader never meets half a file.
    let partial = dir.join(format!("{:016x}.{}.part.wav", hasher.finish(), std::process::id()));
    let converted = afconvert(path, &partial, MAX_MEDIA_BYTES);
    if let Err(e) = converted.and_then(|_| std::fs::rename(&partial, &out).map_err(|e| e.to_string())) {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    trim_cache(&dir, &out, AFCONVERT_CACHE_BYTES);
    Ok(out)
}

/// What afconvert is given to read: never a path it could take for an option.
fn afconvert_input(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        Path::new(".").join(path)
    }
}

/// Convert `path` to a 16-bit WAV at `out` with afconvert, stopping it once the WAV grows past
/// `limit` bytes: a few kilobytes of compressed silence can decode to gigabytes.
fn afconvert(path: &Path, out: &Path, limit: u64) -> Result<(), String> {
    let mut child = std::process::Command::new("afconvert")
        .args(["-f", "WAVE", "-d", "LEI16"])
        .arg(afconvert_input(path))
        .arg(out)
        // The MCP server's stdout carries only protocol messages.
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| {
            format!("'{}' is not WAV, AIFF or uncompressed CAF, and afconvert (macOS) is not available to convert it", path.display())
        })?;
    let too_large = || std::fs::metadata(out).is_ok_and(|m| m.len() > limit);
    let error = || format!("'{}' decodes to more than {} MB of audio", path.display(), limit >> 20);
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return match status.success() {
                true if too_large() => Err(error()),
                true => Ok(()),
                false => Err(format!("could not decode '{}'", path.display())),
            };
        }
        if too_large() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Delete the oldest WAVs in the conversion cache `dir` (never `keep`) until it holds at most `most` bytes.
fn trim_cache(dir: &Path, keep: &Path, most: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, path) in files {
        if total <= most {
            break;
        }
        if path != keep && std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

/// Read a zone's slice of a file, at most `limit` seconds of it. Also returns
/// whether that is the whole slice (or the longest kept).
fn zone_from_file(
    path: &Path,
    start: u64,
    end: Option<u64>,
    limit: Option<f64>,
    loop_end: Option<usize>,
) -> Result<(Vec<f32>, u32, bool), String> {
    let longest = longest_seconds(loop_end.is_some());
    let limit = limit.unwrap_or(longest).min(longest);
    let (mut audio, rate) = read_audio_limited(path, start, end, Some(Limit { seconds: limit, loop_end }))?;
    let wanted = (limit * rate as f64) as usize;
    let ended = audio.len() < wanted;
    let cut = keep_longest(&mut audio, rate, loop_end);
    Ok((audio, rate, ended || cut || limit >= longest))
}

/// Cut a zone's audio to the longest slice kept, fading out its last fifth of a second.
/// That is ten seconds, or for a looped zone a little past its loop, so the fade never
/// falls inside the loop (at most a minute). Returns whether it was cut.
fn keep_longest(audio: &mut Vec<f32>, rate: u32, loop_end: Option<usize>) -> bool {
    let fade = rate as usize / 5;
    let max = kept_frames(rate, loop_end);
    if audio.len() < max {
        return false;
    }
    audio.truncate(max);
    let fade = fade.min(audio.len());
    let n = audio.len();
    for k in 0..fade {
        audio[n - fade + k] *= 1.0 - k as f32 / fade as f32;
    }
    true
}

/// Up to `limit` seconds of raw 16-bit mono frames `start..end` at byte `offset`.
fn raw16_slice(
    path: &Path,
    offset: u64,
    start: u64,
    end: u64,
    rate: u32,
    limit: f64,
    loop_end: Option<usize>,
) -> Result<(Vec<f32>, u32, bool), String> {
    use std::io::{Read, Seek, SeekFrom};
    let longest = longest_seconds(loop_end.is_some());
    let limit = limit.min(longest);
    let wanted = ((limit * rate as f64).ceil() as u64).min(kept_frames(rate, loop_end) as u64);
    let frames = (end.saturating_sub(start)).min(wanted);
    let mut file = open_file(path, MAX_MEDIA_BYTES)?;
    file.seek(SeekFrom::Start(offset + start * 2)).map_err(|e| e.to_string())?;
    let mut bytes = vec![0u8; frames as usize * 2];
    file.read_exact(&mut bytes).map_err(|e| format!("cannot read '{}': {}", path.display(), e))?;
    let mut audio: Vec<f32> = bytes.as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
    let cut = keep_longest(&mut audio, rate, loop_end);
    Ok((audio, rate, start + frames >= end || cut || limit >= longest))
}

/// Up to `limit` seconds of an Ogg Vorbis stream (an SF3 sample): `length` bytes
/// at byte `offset` of `path`, decoded in memory.
fn ogg_vorbis_slice(path: &Path, offset: u64, length: u64, limit: f64, loop_end: Option<usize>) -> Result<(Vec<f32>, u32, bool), String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = open_file(path, MAX_MEDIA_BYTES)?;
    file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(length).read_to_end(&mut bytes).map_err(|e| format!("cannot read '{}': {}", path.display(), e))?;
    let longest = longest_seconds(loop_end.is_some());
    let limit = limit.min(longest);
    let (mut audio, rate, ended) = decode_ogg_vorbis_frames(&bytes, |rate| ceil_frames(limit, rate).min(kept_frames(rate, loop_end)))
        .map_err(|e| format!("cannot decode a compressed sample in '{}': {}", path.display(), e))?;
    let cut = keep_longest(&mut audio, rate, loop_end);
    Ok((audio, rate, ended || cut || limit >= longest))
}

/// Decode an Ogg Vorbis stream to mono (channels averaged), stopping once `seconds`
/// are decoded. Returns the audio, its rate, and whether the stream ended.
pub(crate) fn decode_ogg_vorbis(bytes: &[u8], seconds: f64) -> Result<(Vec<f32>, u32, bool), String> {
    decode_ogg_vorbis_frames(bytes, |rate| ceil_frames(seconds, rate))
}

/// Frames in `seconds` at `rate`, rounded up.
fn ceil_frames(seconds: f64, rate: u32) -> usize {
    (seconds.max(0.0) * rate as f64).ceil().min(usize::MAX as f64) as usize
}

/// [`decode_ogg_vorbis`], stopping once `frames(rate)` frames are decoded.
fn decode_ogg_vorbis_frames(bytes: &[u8], frames: impl Fn(u32) -> usize) -> Result<(Vec<f32>, u32, bool), String> {
    if !bytes.starts_with(b"OggS") {
        return Err("not an Ogg Vorbis stream".to_string());
    }
    let mut reader = lewton::inside_ogg::OggStreamReader::new(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let rate = reader.ident_hdr.audio_sample_rate;
    if rate == 0 {
        return Err("the stream has no sample rate".to_string());
    }
    let wanted = frames(rate).min(MAX_DECODED_SAMPLES);
    let mut audio: Vec<f32> = Vec::new();
    loop {
        if audio.len() >= wanted {
            return Ok((audio, rate, false));
        }
        let packet: Vec<Vec<f32>> = match reader.read_dec_packet_generic() {
            Ok(Some(p)) => p,
            Ok(None) => {
                // The last page's granule position is the stream's length (the
                // decoder trims to it only when the stream spans several pages).
                if let Some(total) = ogg_last_granule(bytes) {
                    audio.truncate(total as usize);
                }
                return Ok((audio, rate, true));
            }
            // A damaged tail: keep what decoded.
            Err(_) if !audio.is_empty() => return Ok((audio, rate, true)),
            Err(e) => return Err(e.to_string()),
        };
        let count = packet.len().max(1) as f32;
        let frames = packet.iter().map(|c| c.len()).min().unwrap_or(0);
        audio.extend((0..frames).map(|i| packet.iter().map(|c| c[i]).sum::<f32>() / count));
    }
}

/// The granule position (for Vorbis: frames decoded) of an Ogg stream's last page.
fn ogg_last_granule(bytes: &[u8]) -> Option<u64> {
    let mut at = 0;
    let mut last = None;
    while at + 27 <= bytes.len() && &bytes[at..at + 4] == b"OggS" {
        let segments = bytes[at + 26] as usize;
        let table = bytes.get(at + 27..at + 27 + segments)?;
        let granule = i64::from_le_bytes(bytes[at + 6..at + 14].try_into().ok()?);
        if granule >= 0 {
            last = Some(granule as u64);
        }
        at += 27 + segments + table.iter().map(|&s| s as usize).sum::<usize>();
    }
    last
}

// ---- folders of samples ----------------------------------------------------------

const AUDIO_EXTENSIONS: [&str; 8] = ["wav", "aif", "aiff", "caf", "flac", "ogg", "mp3", "m4a"];

fn load_folder(dir: &Path) -> Result<Vec<Zone>, String> {
    let mut found: Vec<(i32, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if !AUDIO_EXTENSIONS.contains(&ext.as_str()) {
            continue;
        }
        if let Some(root) = note_in_name(&path.file_stem().unwrap_or_default().to_string_lossy()) {
            found.push((root, path));
        }
    }
    found.sort();
    found.dedup_by_key(|(root, _)| *root);
    if found.is_empty() {
        return Err(format!("no samples named by note in '{}' (expected names like 'Piano C4.wav' or '60.wav')", dir.display()));
    }
    let roots: Vec<i32> = found.iter().map(|(r, _)| *r).collect();
    let mut zones = Vec::new();
    for (k, (root, path)) in found.iter().enumerate() {
        let lo = if k == 0 { 0 } else { (roots[k - 1] + root) / 2 + 1 };
        let hi = if k + 1 == roots.len() { 127 } else { (root + roots[k + 1]) / 2 };
        zones.push(Zone {
            root: *root,
            lo,
            hi,
            fine_cents: 0.0,
            gain: 1.0,
            data: ZoneAudio::lazy(path.clone(), 0, None),
            looping: None,
            pitched: true,
            lovel: 0,
            hivel: 127,
            release: None,
            shape: None,
        });
    }
    Ok(zones)
}

// ---- SFZ -------------------------------------------------------------------------

/// Most text an .sfz expands to, with its #includes and #defines (and the most text
/// one #define may hold): real instruments are well under a megabyte.
const MAX_SFZ_TEXT: usize = MAX_PRESET_BYTES as usize;
/// Most bytes read for one .sfz, counting each #include every time it is read.
const MAX_SFZ_READ: u64 = 4 * MAX_PRESET_BYTES;
/// Most #includes in one .sfz (a file that includes itself a few times per line
/// would otherwise be read an exponential number of times).
const MAX_SFZ_INCLUDES: usize = 10_000;

/// What preprocessing an .sfz has gathered and used so far.
#[derive(Default)]
struct SfzText {
    /// The expanded text.
    out: String,
    /// `$NAME` -> value, with the #defines before it already substituted.
    defines: HashMap<String, String>,
    /// Bytes held by `defines`.
    define_bytes: usize,
    /// Bytes read, includes counted each time.
    read: u64,
    includes: usize,
}

impl SfzText {
    /// Append `text` with #defines substituted, and a line break.
    fn push_line(&mut self, text: &str, path: &Path) -> Result<(), String> {
        let expanded = expand_defines(text, &self.defines, MAX_SFZ_TEXT.saturating_sub(self.out.len()), path)?;
        self.out.push_str(&expanded);
        self.out.push('\n');
        if self.out.len() > MAX_SFZ_TEXT {
            return Err(too_much_sfz_text(path));
        }
        Ok(())
    }
}

fn too_much_sfz_text(path: &Path) -> String {
    format!("'{}' expands to more than {} MB of text (check its #define and #include lines)", path.display(), MAX_SFZ_TEXT >> 20)
}

/// Expand `#include "file"` (relative to the top-level file's folder) and
/// `#define $NAME value` (substituted in everything after it).
fn preprocess_sfz(path: &Path, root: &Path, state: &mut SfzText, depth: usize) -> Result<(), String> {
    if depth > 16 {
        return Err(format!("'{}': #include nests too deeply", path.display()));
    }
    let bytes = read_file(path, MAX_PRESET_BYTES)?;
    state.read += bytes.len() as u64;
    if state.read > MAX_SFZ_READ {
        return Err(format!("'{}' reads more than {} MB through its #include lines", path.display(), MAX_SFZ_READ >> 20));
    }
    let text = String::from_utf8_lossy(&bytes).to_string();
    drop(bytes);
    for raw in text.lines() {
        let line = raw.split("//").next().unwrap_or("").trim();
        if let Some(rest) = line.strip_prefix("#define") {
            let mut parts = rest.trim().splitn(2, char::is_whitespace);
            if let (Some(name), Some(value)) = (parts.next(), parts.next()) {
                // Defines in the value are substituted now, so a value never needs
                // expanding again (and a chain of defines cannot multiply).
                let value = expand_defines(value.trim(), &state.defines, MAX_SFZ_TEXT, path)?;
                let old = state.defines.get(name).map_or(0, |v| name.len() + v.len());
                state.define_bytes = state.define_bytes - old + name.len() + value.len();
                if state.define_bytes > MAX_SFZ_TEXT {
                    return Err(too_much_sfz_text(path));
                }
                state.defines.insert(name.to_string(), value);
            }
            continue;
        }
        // `#include "file"` may appear anywhere in a line (Salamander writes
        // `<group> #include "vel_01.txt" lovel=1 hivel=26 #include "region.txt"`);
        // expand them in order so each file's #defines apply to what follows.
        let mut rest = line;
        while let Some(at) = rest.find("#include") {
            let before = &rest[..at];
            if !before.trim().is_empty() {
                state.push_line(before, path)?;
            }
            let after = rest[at + "#include".len()..].trim_start();
            let (file, remainder) = match after.strip_prefix('"').and_then(|a| a.find('"').map(|end| (&a[..end], &a[end + 1..]))) {
                Some(found) => found,
                None => {
                    // unquoted: up to the next space
                    let end = after.find(char::is_whitespace).unwrap_or(after.len());
                    (&after[..end], &after[end..])
                }
            };
            state.includes += 1;
            if state.includes > MAX_SFZ_INCLUDES {
                return Err(format!("'{}' has more than {} #include lines", path.display(), MAX_SFZ_INCLUDES));
            }
            let file = expand_defines(&file.replace('\\', "/"), &state.defines, 4096, path)?;
            preprocess_sfz(&root.join(file.trim()), root, state, depth + 1)?;
            state.out.push('\n');
            rest = remainder;
        }
        if !rest.trim().is_empty() {
            state.push_line(rest, path)?;
        }
    }
    Ok(())
}

/// `text` with each `$NAME` that is defined replaced by its value (the longest name
/// that matches, so `$VEL10` is not read as `$VEL1` + "0"). Names are `$` and
/// letters, digits or underscores. Fails past `limit` bytes.
fn expand_defines(text: &str, defines: &HashMap<String, String>, limit: usize, path: &Path) -> Result<String, String> {
    if defines.is_empty() || !text.contains('$') {
        return Ok(text.to_string());
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut at = 0;
    while let Some(found) = text[at..].find('$') {
        let dollar = at + found;
        let run = bytes[dollar + 1..].iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'_').count();
        // The longest defined name starting here (names are ASCII, so every cut is on a char boundary).
        let matched = (1..=run).rev().find_map(|n| defines.get(&text[dollar..dollar + 1 + n]).map(|value| (n, value)));
        match matched {
            Some((n, value)) => {
                out.push_str(&text[copied..dollar]);
                out.push_str(value);
                copied = dollar + 1 + n;
                at = copied;
                if out.len() > limit {
                    return Err(too_much_sfz_text(path));
                }
            }
            None => at = dollar + 1,
        }
    }
    out.push_str(&text[copied..]);
    if out.len() > limit {
        return Err(too_much_sfz_text(path));
    }
    Ok(out)
}

fn load_sfz(path: &Path, selection: &Selection) -> Result<Vec<Zone>, String> {
    let base = path.parent().unwrap_or(Path::new("."));
    let mut state = SfzText::default();
    preprocess_sfz(path, base, &mut state, 0)?;
    let text = state.out;
    let mut control: HashMap<String, String> = HashMap::new();
    let mut global: HashMap<String, String> = HashMap::new();
    let mut master: HashMap<String, String> = HashMap::new();
    let mut group: HashMap<String, String> = HashMap::new();
    let mut regions: Vec<HashMap<String, String>> = Vec::new();
    let mut current: Option<HashMap<String, String>> = None;
    let mut header = String::new();

    let flush = |current: &mut Option<HashMap<String, String>>, regions: &mut Vec<HashMap<String, String>>| {
        if let Some(r) = current.take() {
            regions.push(r);
        }
    };
    for raw_line in text.lines() {
        let line = raw_line.split("//").next().unwrap_or("");
        let mut rest = line.trim();
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix('<') {
                let close = after.find('>').ok_or("unclosed <header> in SFZ")?;
                header = after[..close].to_string();
                rest = after[close + 1..].trim_start();
                flush(&mut current, &mut regions);
                match header.as_str() {
                    "group" => group.clear(),
                    "master" => {
                        master.clear();
                        group.clear()
                    }
                    "global" => {
                        global.clear();
                        master.clear();
                        group.clear()
                    }
                    "region" => {
                        let mut r = global.clone();
                        r.extend(master.clone());
                        r.extend(group.clone());
                        // default_path can change between <control> headers: keep the one in effect here
                        if let Some(dp) = control.get("default_path") {
                            r.entry("default_path".to_string()).or_insert_with(|| dp.clone());
                        }
                        current = Some(r);
                    }
                    _ => {}
                }
                continue;
            }
            let eq = match rest.find('=') {
                Some(e) => e,
                None => break,
            };
            let key = rest[..eq].trim().to_string();
            let after = &rest[eq + 1..];
            // A value runs to the next `name=` or `<header>`; sample paths may contain spaces.
            let mut end = after.len();
            for (i, _) in after.char_indices() {
                let tail = &after[i..];
                if tail.starts_with('<') && i > 0 {
                    end = i;
                    break;
                }
                if i > 0 && after.as_bytes()[i - 1] == b' ' {
                    let word_end = tail.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(tail.len());
                    if word_end > 0 && tail[word_end..].starts_with('=') {
                        end = i;
                        break;
                    }
                }
            }
            let value = after[..end].trim().to_string();
            rest = after[end..].trim_start();
            match (header.as_str(), current.as_mut()) {
                ("region", Some(r)) => {
                    r.insert(key, value);
                }
                ("control", _) => {
                    control.insert(key, value);
                }
                ("global", _) => {
                    global.insert(key, value);
                }
                ("master", _) => {
                    master.insert(key, value);
                }
                ("group", _) => {
                    group.insert(key, value);
                }
                _ => {}
            }
        }
    }
    flush(&mut current, &mut regions);

    // Many libraries are written on Windows: `Strings\\Violin\\` means `Strings/Violin/`.
    let fallback_path = control.get("default_path").cloned().unwrap_or_default();
    let note = |r: &HashMap<String, String>, k: &str| r.get(k).and_then(|v| parse_note_name(v));
    let number = |r: &HashMap<String, String>, k: &str| r.get(k).and_then(|v| v.trim().parse::<f64>().ok());
    // Layers that only sound with a controller raised (sustain pedal down,
    // string resonance, hammer or pedal noise) are not part of a plain note.
    // If that leaves nothing (an organ whose stops are all controllers that
    // start at 0), take the first layer for each key instead.
    let gated =
        |r: &HashMap<String, String>| r.iter().any(|(k, v)| k.starts_with("locc") && v.trim().parse::<f64>().is_ok_and(|x| x > 0.0));
    let playable = |r: &&HashMap<String, String>| {
        !r.get("trigger").is_some_and(|t| t != "attack" && t != "first")
            && selection.plays(number(r, "lovel").unwrap_or(0.0) as u8, number(r, "hivel").unwrap_or(127.0) as u8)
            && r.contains_key("sample")
    };
    let respect_controllers = regions.iter().filter(playable).any(|r| !gated(r));
    let mut zones = Vec::new();
    let mut seen_ranges = Vec::new();
    for r in &regions {
        if r.get("trigger").is_some_and(|t| t != "attack" && t != "first") {
            continue; // release / legato triggers
        }
        let lovel = number(r, "lovel").unwrap_or(0.0) as u8;
        let hivel = number(r, "hivel").unwrap_or(127.0) as u8;
        if !selection.plays(lovel, hivel) {
            continue;
        }
        if respect_controllers && gated(r) {
            continue;
        }
        let Some(sample) = r.get("sample") else { continue };
        let key = note(r, "key");
        let lo = note(r, "lokey").or(key).unwrap_or(0);
        let hi = note(r, "hikey").or(key).unwrap_or(127);
        if !selection.wants(lo, hi) || seen_ranges.iter().filter(|r| **r == (lo, hi, lovel, hivel)).count() >= selection.per_range {
            continue; // round robins beyond what was asked for
        }
        // `transpose` plays the sample N semitones higher: the same as a lower root.
        let transpose = number(r, "transpose").unwrap_or(0.0).clamp(-127.0, 127.0) as i32;
        let root = note(r, "pitch_keycenter").or(key).unwrap_or(60) - transpose;
        let default_path = r.get("default_path").unwrap_or(&fallback_path).replace('\\', "/");
        let file = base.join(&default_path).join(sample.replace('\\', "/"));
        let start = number(r, "offset").unwrap_or(0.0) as u64;
        let end = number(r, "end").map(|e| e as u64 + 1);
        if !file.exists() {
            return Err(format!("the sample '{}' was not found", file.display()));
        }
        let loop_start = number(r, "loop_start").or_else(|| number(r, "loopstart"));
        let loop_end = number(r, "loop_end").or_else(|| number(r, "loopend"));
        // `loop_end` is the loop's last frame. Without loop points, the WAV file's own loop;
        // with no `loop_mode`, SFZ loops a sample whose file holds a loop and plays the rest once.
        let written = match (loop_start, loop_end) {
            (Some(a), Some(b)) if b >= a && a >= 0.0 => Some((a as u64, b as u64 + 1)),
            _ => None,
        };
        let looping = match r.get("loop_mode").or_else(|| r.get("loopmode")).map(|s| s.as_str()) {
            Some("loop_continuous" | "loop_sustain") => written.or_else(|| crate::daw::wav_loop(&file)),
            None => crate::daw::wav_loop(&file).map(|stored| written.unwrap_or(stored)),
            _ => None,
        }
        // Checked against the audio's length when it is read (render ignores a loop past the end).
        .map(|(a, b)| (a.saturating_sub(start) as usize, b.saturating_sub(start) as usize))
        .filter(|(a, b)| b > a);
        // SFZ allows -144 to +6 dB; a little headroom past that, never an infinite gain.
        let gain = 10f32.powf(number(r, "volume").unwrap_or(0.0).clamp(-144.0, 24.0) as f32 / 20.0);
        let pitched = number(r, "pitch_keytrack") != Some(0.0);
        seen_ranges.push((lo, hi, lovel, hivel));
        zones.push(Zone {
            root,
            lo,
            hi,
            // SFZ allows ±100 cents; ±2 octaves covers every library seen.
            fine_cents: -number(r, "tune").unwrap_or(0.0).clamp(-2400.0, 2400.0),
            gain,
            data: ZoneAudio::lazy(file, start, end),
            looping,
            pitched,
            lovel,
            hivel,
            release: number(r, "ampeg_release").map(|v| v as f32),
            shape: None,
        });
    }
    Ok(zones)
}

// ---- Other samplers (Decent Sampler, Ableton Live) ---------------------------------

/// Instruments of other samplers whose regions [`crate::daw`] reads.
const DAW_EXTENSIONS: [&str; 3] = ["dspreset", "adv", "adg"];

fn load_daw(path: &Path, ext: &str, selection: &Selection) -> Result<Vec<Zone>, String> {
    let regions = if ext == "dspreset" { crate::daw::decent_sampler(path)? } else { crate::daw::ableton(path)? };
    let mut zones = Vec::new();
    let mut seen = Vec::new();
    for r in regions {
        if !selection.plays(r.lovel, r.hivel) || !selection.wants(r.lo, r.hi) {
            continue;
        }
        let range = (r.lo, r.hi, r.lovel, r.hivel);
        if seen.iter().filter(|s| **s == range).count() >= selection.per_range {
            continue; // round robins beyond what was asked for
        }
        seen.push(range);
        let looping = r.looping.map(|(a, b)| (a.saturating_sub(r.start) as usize, b.saturating_sub(r.start) as usize));
        zones.push(Zone {
            root: r.root,
            lo: r.lo,
            hi: r.hi,
            fine_cents: r.cents,
            gain: r.gain,
            data: ZoneAudio::lazy(r.sample, r.start, r.end),
            looping,
            pitched: true,
            lovel: r.lovel,
            hivel: r.hivel,
            release: r.release,
            shape: None,
        });
    }
    Ok(zones)
}

// ---- Logic / EXS24 -----------------------------------------------------------------

struct ExsGroup {
    volume: i8,
    vel_lo: u8,
    vel_hi: u8,
    /// Selected by a controller range (e.g. sustain pedal); usable when the controller is at rest.
    at_rest: bool,
    /// Plays when a key is let go (string and key noises, pedal resonance): not a note.
    release: bool,
    /// A playing technique other than the normal one (tapped, muted, a whole chord,
    /// slides, harmonics, noises), told apart by its name.
    articulation: bool,
}

/// Groups that are not notes but what happens around them: key-off and release
/// noises, pedal noise, sympathetic resonance.
fn is_release_group(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["key off", "keyoff", "release", "note off", "pedal", "sympath", "resonan", "noise"].iter().any(|w| n.contains(w))
}

/// Group names of playing techniques other than the plain note.
fn is_articulation(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["tap", "mute", "chord", "slide", "harmonic", "harm ", "noise", "fx", "scrape", "squeak", "bend", "dead", "ghost", "stroke"]
        .iter()
        .any(|w| n.contains(w))
        || (name.contains('_') && name.split('_').any(|t| LOGIC_TECHNIQUE_CODES.contains(&t)))
}

/// Short codes Logic's Studio instruments use in group names ("PBs_OF_DN_in_NO"):
/// dead notes, harmonics, short and long slides, hammer-ons, pull-offs, release and
/// fret noises, pickup hits. Matched as whole `_`-separated fields, case and all
/// (so a horn group "HO-4L_nA_sus_f" is not a hammer-on).
const LOGIC_TECHNIQUE_CODES: [&str; 13] = ["DN", "DNH", "NH", "SSld", "LSld", "HO", "PO", "RL", "RT", "FN", "PUH", "ON", "Sld"];

/// Parse an EXS instrument. Layout (reverse engineered): a list of chunks,
/// each an 84-byte header (u32 signature whose high byte's low nibble is the
/// kind: 0 instrument, 1 zone, 2 group, 3 sample; u32 size; u32 id; u32;
/// 4-byte magic "TBOS"/"JBOS" (little-endian) or "SOBT" (big-endian); 64-byte
/// name) followed by `size` bytes of data. A set 0x80 bit in the signature's
/// high byte flags a size field with 0x8000 set.
fn load_exs(path: &Path, selection: &Selection) -> Result<Vec<Zone>, String> {
    let b = read_file(path, MAX_PRESET_BYTES)?;
    if b.len() < 84 || !matches!(&b[16..20], b"TBOS" | b"JBOS" | b"SOBT") {
        return Err(format!("'{}' is not an EXS instrument this version understands", path.display()));
    }
    let big = &b[16..20] == b"SOBT";
    let u32_at = |o: usize| -> u32 {
        let a = [b[o], b[o + 1], b[o + 2], b[o + 3]];
        if big {
            u32::from_be_bytes(a)
        } else {
            u32::from_le_bytes(a)
        }
    };
    let c_string = |o: usize, len: usize| -> String {
        let s = &b[o..(o + len).min(b.len())];
        String::from_utf8_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())]).to_string()
    };

    struct RawZone {
        key: i32,
        fine: i8,
        volume: i8,
        lo: i32,
        hi: i32,
        vel_lo: u8,
        vel_hi: u8,
        start: u64,
        end: u64,
        loop_start: u64,
        loop_end: u64,
        loop_on: bool,
        pitched: bool,
        group: i32,
        sample: i32,
    }
    let (mut zones, mut groups, mut samples) = (Vec::new(), Vec::new(), Vec::new());
    let mut i = 0usize;
    while i + 84 <= b.len() {
        let signature = u32_at(i);
        let mut size = u32_at(i + 4) as usize;
        if (signature >> 24) & 0x80 != 0 {
            size &= 0x7fff;
        }
        let kind = (signature >> 24) & 0x0f;
        let d = i + 84;
        if d + size > b.len() {
            break;
        }
        match kind {
            1 if size >= 96 => {
                let opts = b[d];
                let velocity_range = opts & 0x08 != 0;
                zones.push(RawZone {
                    // Byte 80 is a coarse tune in semitones (Logic 11's instruments keep
                    // the root at C4 and tune each zone to its recorded pitch with it).
                    key: b[d + 1] as i32 - if size > 80 { b[d + 80] as i8 as i32 } else { 0 },
                    fine: b[d + 2] as i8,
                    volume: b[d + 4] as i8,
                    lo: b[d + 6] as i32,
                    hi: b[d + 7] as i32,
                    vel_lo: if velocity_range { b[d + 9] } else { 0 },
                    vel_hi: if velocity_range { b[d + 10] } else { 127 },
                    start: u32_at(d + 12) as u64,
                    end: u32_at(d + 16) as u64,
                    loop_start: u32_at(d + 20) as u64,
                    loop_end: u32_at(d + 24) as u64,
                    loop_on: b[d + 33] & 1 != 0,
                    pitched: opts & 0x02 == 0,
                    group: u32_at(d + 88) as i32,
                    sample: u32_at(d + 92) as i32,
                });
            }
            2 => {
                let select = if size >= 88 { [b[d + 84], b[d + 86]] } else { [0, 0] };
                let name = c_string(i + 20, 64);
                groups.push(ExsGroup {
                    articulation: is_articulation(&name),
                    volume: if size > 0 { b[d] as i8 } else { 0 },
                    vel_lo: if size > 6 { b[d + 5] } else { 0 },
                    vel_hi: if size > 6 { b[d + 6] } else { 127 },
                    at_rest: select[0] == 0 || select[1] == 0,
                    release: (size > 3 && b[d + 3] & 0x10 != 0) || is_release_group(&name),
                });
            }
            3 => {
                if samples.len() >= MAX_EXS_SAMPLES {
                    return Err(format!("'{}' names more than {} samples, more than salt loads", path.display(), MAX_EXS_SAMPLES));
                }
                let name = c_string(i + 20, 64);
                let dir = if size >= 80 + 256 { c_string(d + 80, 256) } else { String::new() };
                let long_name = if size > 336 { c_string(d + 336, 256) } else { String::new() };
                samples.push((dir, if long_name.is_empty() { name } else { long_name }));
            }
            _ => {}
        }
        i = d + size;
    }
    if zones.is_empty() {
        return Err(format!("no zones found in '{}'", path.display()));
    }

    // Resolve sample files: each name once, each folder searched walked once.
    let mut finder = SampleFinder::default();
    let mut known: HashMap<(&str, &str), Option<PathBuf>> = HashMap::new();
    let resolved: Vec<Option<PathBuf>> = samples
        .iter()
        .map(|(dir, name)| {
            known.entry((dir.as_str(), name.as_str())).or_insert_with(|| resolve_sample(path, dir, name, &mut finder)).clone()
        })
        .collect();

    // Region boundaries per sample, to cap a zone at the next zone's start.
    let mut starts: HashMap<i32, Vec<u64>> = HashMap::new();
    for z in &zones {
        starts.entry(z.sample).or_default().push(z.start);
    }
    for v in starts.values_mut() {
        v.sort();
        v.dedup();
    }

    let mut out = Vec::new();
    // When an instrument has plain groups, its other playing techniques stay out.
    // Not for drum kits (asked for by key): their ghost notes and muted hats are hits.
    // Only groups that hold zones count (instruments carry empty leftover groups).
    let used: std::collections::HashSet<i32> = zones.iter().map(|z| z.group).collect();
    let plain_groups =
        selection.keys.is_none() && groups.iter().enumerate().any(|(i, g)| used.contains(&(i as i32)) && !g.articulation && !g.release);
    let mut seen: Vec<(i32, i32, u8, u8)> = Vec::new();
    let mut missing = None;
    // Where several zones cover the same keys and velocities, the most complete
    // recording comes first: Logic's Studio instruments keep a short attack layer
    // (played on top by their own engine) beside the whole note.
    let length = |z: &RawZone| z.end.max(if z.loop_on { z.loop_end } else { 0 }).saturating_sub(z.start);
    zones.sort_by_key(|z| std::cmp::Reverse(length(z)));
    let group_plays =
        |g: i32| groups.get(g as usize).filter(|_| g >= 0).is_none_or(|g| g.at_rest && !g.release && !(g.articulation && plain_groups));
    // A group of fragments (a typical recording under a third as long as the whole
    // notes in another group) is a layer that the instrument's engine stacks on the
    // note, not a note: leave it out of melodic instruments.
    let mut lengths: HashMap<i32, Vec<u64>> = HashMap::new();
    for z in zones.iter().filter(|z| group_plays(z.group) && z.pitched) {
        lengths.entry(z.group).or_default().push(length(z));
    }
    let typical: HashMap<i32, u64> = lengths
        .into_iter()
        .map(|(g, mut v)| {
            v.sort();
            (g, v[v.len() / 2])
        })
        .collect();
    let longest = typical.values().copied().max().unwrap_or(0);
    let fragment = |g: i32| selection.keys.is_none() && typical.len() > 1 && typical.get(&g).is_some_and(|t| t * 3 < longest);
    for z in &zones {
        if fragment(z.group) {
            continue;
        }
        let group = groups.get(z.group as usize).filter(|_| z.group >= 0);
        let (g_lo, g_hi, g_vol, g_ok) = group
            .map_or((0, 127, 0, true), |g| (g.vel_lo, g.vel_hi, g.volume, g.at_rest && !g.release && !(g.articulation && plain_groups)));
        // The zone plays where its own and its group's velocity ranges overlap.
        let (lovel, hivel) = (z.vel_lo.max(g_lo), z.vel_hi.min(g_hi));
        if !g_ok || lovel > hivel || !selection.plays(lovel, hivel) {
            continue;
        }
        if !selection.wants(z.lo, z.hi) || seen.iter().filter(|r| **r == (z.lo, z.hi, lovel, hivel)).count() >= selection.per_range {
            continue; // round robins and duplicate layers beyond what was asked for
        }
        let Some(Some(file)) = resolved.get(z.sample as usize) else {
            missing = samples.get(z.sample as usize).map(|(_, n)| n.clone());
            continue;
        };
        // In Logic's consolidated files the sample keeps ringing past `end`, up to
        // the loop end; never run into the next zone's audio.
        let mut end = z.end.max(if z.loop_end > z.start { z.loop_end } else { 0 });
        if let Some(next) = starts.get(&z.sample).and_then(|v| v.iter().find(|s| **s > z.start)) {
            end = end.min(*next);
        }
        if end <= z.start {
            continue;
        }
        let looping = (z.loop_on && z.start <= z.loop_start && z.loop_start + 1000 < z.loop_end && z.loop_end <= end)
            .then(|| ((z.loop_start - z.start) as usize, (z.loop_end - z.start) as usize));
        seen.push((z.lo, z.hi, lovel, hivel));
        // A zone on one key marked "pitch off" holds a recording of that key: play it
        // as a note (with length and release), not as a drum hit. Drum kits load
        // through load_kit and are not affected.
        let (root, pitched) = if z.lo == z.hi && !z.pitched { (z.lo, true) } else { (z.key, z.pitched) };
        // In a melodic instrument, a "pitch off" zone across many keys is a noise
        // (fret squeak, pickup thump), not a note: leave it out when there are notes.
        if !pitched && plain_groups && z.hi - z.lo > 2 {
            continue;
        }
        out.push(Zone {
            root,
            lo: z.lo,
            hi: z.hi,
            fine_cents: -(z.fine as f64),
            gain: 10f32.powf((z.volume as f32 + g_vol as f32) / 20.0),
            data: ZoneAudio::lazy(file.clone(), z.start, Some(end)),
            looping,
            pitched,
            lovel,
            hivel,
            release: None,
            shape: None,
        });
    }
    if out.is_empty() {
        return Err(match missing {
            Some(name) => format!("the sample file '{}' used by '{}' was not found", name, path.display()),
            None => format!("no zones of '{}' play at velocity {:?}", path.display(), selection.velocities),
        });
    }
    if selection.keys.is_none() {
        retune_string_blocks(&mut out);
    }
    Ok(out)
}

/// Logic's Studio Bass (and guitars) lay each string out in its own block of keys,
/// whole octaves away from where the notes sound (its engine picks the string), with
/// gaps between the blocks. Find such blocks and move each to the pitch its
/// recordings actually have, measured on one note per block. Other instruments
/// (one block, or keys already at pitch) are left as they are.
fn retune_string_blocks(zones: &mut [Zone]) {
    let mut ranges: Vec<(i32, i32)> = zones.iter().filter(|z| z.pitched).map(|z| (z.lo, z.hi)).collect();
    ranges.sort();
    ranges.dedup();
    // Blocks: runs of key ranges with gaps of more than four keys between them.
    let mut blocks: Vec<(i32, i32)> = Vec::new();
    for (lo, hi) in ranges {
        match blocks.last_mut() {
            Some(b) if lo - b.1 <= 4 => b.1 = b.1.max(hi),
            _ => blocks.push((lo, hi)),
        }
    }
    if blocks.len() < 2 {
        return;
    }
    for (lo, hi) in blocks {
        let middle = (lo + hi) / 2;
        let probe = zones
            .iter()
            .filter(|z| z.pitched && lo <= z.lo && z.hi <= hi && (z.lovel..=z.hivel).contains(&DEFAULT_VELOCITY))
            .min_by_key(|z| (z.root - middle).abs())
            .or_else(|| zones.iter().filter(|z| z.pitched && lo <= z.lo && z.hi <= hi).min_by_key(|z| (z.root - middle).abs()));
        let Some(probe) = probe else { continue };
        let (audio, rate) = probe.data.get(1.0);
        probe.data.unload();
        let Some(sounding) = measured_midi(&audio, rate) else { continue };
        let octaves = ((sounding - probe.root as f64) / 12.0).round() as i32;
        if octaves == 0 {
            continue;
        }
        for z in zones.iter_mut().filter(|z| lo <= z.lo && z.hi <= hi) {
            z.root += 12 * octaves;
            z.lo += 12 * octaves;
            z.hi += 12 * octaves;
        }
    }
}

/// The pitch of a recording (as a fractional MIDI note), from the autocorrelation of
/// a stretch well into the note (past the attack, and past the quiet start of a
/// recording that is only a note's body). None when it has no clear pitch.
fn measured_midi(audio: &[i16], rate: u32) -> Option<f64> {
    let sr = rate as f64;
    let (min_lag, max_lag) = ((sr / 1500.0) as usize, (sr / 35.0) as usize);
    let n = (0.15 * sr) as usize;
    let start = ((0.3 * sr) as usize).min(audio.len().saturating_sub(n + max_lag + 1));
    if audio.len() < start + n + max_lag + 1 {
        return None;
    }
    // Differences, not samples: rumble and hum below the note weigh much less.
    let x: Vec<f64> = audio[start..start + n + max_lag + 1].windows(2).map(|w| w[1] as f64 - w[0] as f64).collect();
    let energy: f64 = x[..n].iter().map(|v| v * v).sum::<f64>().max(1e-9);
    let corr = |lag: usize| (0..n).map(|k| x[k] * x[k + lag]).sum::<f64>() / energy;
    let values: Vec<f64> = (min_lag..max_lag).map(corr).collect();
    let best = values.iter().cloned().fold(f64::MIN, f64::max);
    if best < 0.5 {
        return None;
    }
    // The first peak close to the best one (not a multiple of the period).
    let index = values
        .iter()
        .enumerate()
        .find(|(i, v)| **v > 0.9 * best && *i > 0 && *i + 1 < values.len() && **v >= values[i - 1] && **v >= values[i + 1])
        .map(|(i, _)| i)?;
    let lag = (min_lag + index) as f64;
    Some(69.0 + 12.0 * (sr / lag / 440.0).log2())
}

/// Most sample records one EXS instrument may name: Logic's largest have a few thousand.
const MAX_EXS_SAMPLES: usize = 65_536;

/// Find an EXS sample: the stored folder, next to the instrument, or in the
/// usual Logic sample folders.
fn resolve_sample(instrument: &Path, dir: &str, name: &str, finder: &mut SampleFinder) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    // An instrument in a Logic library bundle uses that bundle's samples: an older
    // library elsewhere can hold a different file with the same name.
    let (bundles, roots) = finder.places(instrument).clone();
    for bundle in bundles {
        if instrument.starts_with(&bundle) {
            if let Some(found) = finder.find(&bundle.join("Samples"), name) {
                return Some(found);
            }
        }
    }
    let direct = Path::new(dir).join(name);
    if !dir.is_empty() && direct.is_file() {
        return Some(direct);
    }
    let beside = instrument.with_file_name(name);
    if beside.is_file() {
        return Some(beside);
    }
    roots.iter().find_map(|root| finder.find(root, name))
}

/// Finds files by name in folders, walking each folder once (6 folders deep) however many
/// names are looked up: an instrument naming thousands of missing samples must not walk a
/// library thousands of times.
#[derive(Default)]
struct SampleFinder {
    files: HashMap<PathBuf, HashMap<std::ffi::OsString, PathBuf>>,
    /// Logic's library bundles, and the folders to search, found once.
    places: Option<(Vec<PathBuf>, Vec<PathBuf>)>,
}

impl SampleFinder {
    fn places(&mut self, instrument: &Path) -> &(Vec<PathBuf>, Vec<PathBuf>) {
        self.places.get_or_insert_with(|| {
            let mut roots = crate::setup::logic_sample_folders();
            roots.push(crate::setup::home().join("Music/Audio Music Apps/Sampler Instruments"));
            roots.push(instrument.parent().map(Path::to_path_buf).unwrap_or_default());
            (crate::setup::logic_bundles(), roots)
        })
    }

    /// The file called `name` in `root` or below that a depth-first search looking at each
    /// folder's files before its subfolders meets first.
    fn find(&mut self, root: &Path, name: &str) -> Option<PathBuf> {
        let files = self.files.entry(root.to_path_buf()).or_insert_with(|| {
            let mut files = HashMap::new();
            find_file(root, false, 6, &mut crate::setup::Walk::new(), &mut files);
            files
        });
        files.get(std::ffi::OsStr::new(name)).cloned()
    }
}

/// Every file in `dir` and below by name, the first met kept (see [`SampleFinder::find`]).
fn find_file(dir: &Path, linked: bool, depth: usize, walk: &mut crate::setup::Walk, files: &mut HashMap<std::ffi::OsString, PathBuf>) {
    let mut subdirs = Vec::new();
    for (entry, folder, link) in walk.entries(dir, linked) {
        if folder {
            subdirs.push((entry.path(), link));
        } else {
            files.entry(entry.file_name()).or_insert_with(|| entry.path());
        }
    }
    if depth == 0 {
        return;
    }
    for (d, link) in subdirs {
        find_file(&d, link, depth - 1, walk, files);
    }
}

/// Instruments (.exs, .sfz, SoundFont presets, Decent Sampler and Ableton presets) in
/// the usual places, for discovery.
pub fn find_instruments(extra_dirs: &[PathBuf], query: &str) -> Vec<PathBuf> {
    let home = crate::setup::home().to_string_lossy().into_owned();
    let samples_dir = std::env::var("SALT_SAMPLES").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(&home).join("Music/salt-samples"));
    let mut roots = vec![samples_dir];
    roots.extend(crate::setup::logic_folders());
    roots.extend([PathBuf::from("/Library/Application Support/GarageBand/Instrument Library/Sampler/Sampler Instruments")]);
    roots.extend(crate::setup::own_folders());
    roots.extend(crate::setup::ableton_folders());
    roots.extend(crate::setup::decent_sampler_folders());
    let extra: Vec<PathBuf> = extra_dirs.to_vec();
    roots.extend(extra.iter().cloned());
    let query = query.to_ascii_lowercase();
    let mut out = Vec::new();
    // One folder can have several names (a case-insensitive disk: ~/Documents/soundfonts
    // and ~/Documents/SoundFonts): search each folder once.
    let mut seen = std::collections::HashSet::new();
    let mut walk = crate::setup::Walk::new();
    for root in roots {
        if !seen.insert(folder_identity(&root)) {
            continue;
        }
        collect_instruments(&root, false, &query, 6, &mut walk, &mut out);
    }
    // Only the sample sources chosen in setup (folders asked for explicitly always count).
    out.retain(|p| extra.iter().any(|e| p.starts_with(e)) || crate::setup::uses(crate::setup::source_of(p)));
    out.sort();
    out.dedup();
    out
}

/// Every instrument in `folders` (whatever sources are chosen).
pub(crate) fn instruments_in(folders: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut walk = crate::setup::Walk::new();
    for folder in folders {
        collect_instruments(folder, false, "", 8, &mut walk, &mut out);
    }
    out
}

/// What makes two folder paths the same folder: the device and inode on Unix.
pub(crate) fn folder_identity(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata(path) {
            return format!("{}:{}", m.dev(), m.ino());
        }
    }
    path.to_string_lossy().to_ascii_lowercase()
}

/// `linked`: `dir` was reached through a link (see [`crate::setup::Walk`]).
fn collect_instruments(dir: &Path, linked: bool, query: &str, depth: usize, walk: &mut crate::setup::Walk, out: &mut Vec<PathBuf>) {
    for (entry, folder, link) in walk.entries(dir, linked) {
        let p = entry.path();
        if folder {
            // `includes` folders hold fragments that other .sfz files pull in, not instruments
            let fragments = p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("includes"));
            if depth > 0 && !fragments {
                collect_instruments(&p, link, query, depth - 1, walk, out);
            }
        } else if (p
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exs") || e.eq_ignore_ascii_case("sfz") || e.eq_ignore_ascii_case("dspreset"))
            || is_ableton_sampler(&p))
            && (query.is_empty() || p.to_string_lossy().to_ascii_lowercase().contains(query))
        {
            out.push(p);
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sf2") || e.eq_ignore_ascii_case("sf3")) {
            // A SoundFont holds many instruments: one entry per preset, `file.sf2#Preset`.
            for preset in crate::soundfont::presets(&p).unwrap_or_default() {
                let entry = PathBuf::from(format!("{}#{}", p.display(), preset.name));
                if query.is_empty() || entry.to_string_lossy().to_ascii_lowercase().contains(query) {
                    out.push(entry);
                }
            }
        }
        if out.len() >= 5000 {
            return;
        }
    }
}

/// An Ableton Live preset that plays samples: a Sampler or Simpler preset (Live files
/// them in folders of those names), or an Instrument Rack holding one.
fn is_ableton_sampler(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let under = |names: &[&str]| path.components().any(|c| names.iter().any(|n| c.as_os_str().eq_ignore_ascii_case(n)));
    match ext.as_str() {
        "adv" => under(&["Sampler", "Simpler"]),
        "adg" => under(&["Instrument Rack"]) && crate::daw::plays_samples(path),
        _ => false,
    }
}

/// General MIDI drum keys for the built-in drum names (first match wins).
pub const GM_DRUM_KEYS: [(&str, &[i32]); 15] = [
    ("kick", &[36, 35]),
    ("snare", &[38, 40]),
    ("rim", &[37]),
    ("clap", &[39]),
    ("hihat", &[42, 44]),
    ("open_hat", &[46]),
    ("tom_low", &[43, 41, 45]),
    ("tom_mid", &[47, 45]),
    ("tom_high", &[48, 50]),
    ("crash", &[49, 57]),
    ("ride", &[51, 59]),
    ("ride_bell", &[53]),
    ("shaker", &[70, 82]),
    ("tambourine", &[54]),
    ("cowbell", &[56]),
];

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn test_string_blocks_move_to_their_sounding_pitch() {
        // Two blocks of keys with a gap: the first holds recordings an octave below
        // its keys (as Logic's Studio Bass lays out a string), the second is at pitch.
        let sine = |midi: f64| {
            let f = 440.0 * 2f64.powf((midi - 69.0) / 12.0);
            ZoneAudio::loaded(
                (0..44_100).map(|i| (2.0 * std::f64::consts::PI * f * i as f64 / 44_100.0).sin() as f32 * 0.5).collect(),
                44_100,
            )
        };
        let zone = |root: i32, lo: i32, hi: i32, sounds: f64| Zone {
            root,
            lo,
            hi,
            fine_cents: 0.0,
            gain: 1.0,
            data: sine(sounds),
            looping: None,
            pitched: true,
            lovel: 0,
            hivel: 127,
            release: None,
            shape: None,
        };
        let mut zones = vec![zone(42, 40, 44, 30.0), zone(46, 45, 47, 34.0), zone(62, 60, 64, 62.0)];
        retune_string_blocks(&mut zones);
        assert_eq!((zones[0].root, zones[0].lo, zones[0].hi), (30, 28, 32));
        assert_eq!((zones[1].root, zones[1].lo, zones[1].hi), (34, 33, 35));
        assert_eq!((zones[2].root, zones[2].lo, zones[2].hi), (62, 60, 64));
    }

    #[test]
    fn test_note_names() {
        assert_eq!(parse_note_name("C4"), Some(60));
        assert_eq!(parse_note_name("A4"), Some(69));
        assert_eq!(parse_note_name("c#4"), Some(61));
        assert_eq!(parse_note_name("Db4"), Some(61));
        assert_eq!(parse_note_name("C-1"), Some(0));
        assert_eq!(parse_note_name("60"), Some(60));
        assert_eq!(note_in_name("Grand Piano C4 mf"), Some(60));
        assert_eq!(note_in_name("harp_A#3"), Some(58));
        assert_eq!(note_in_name("PianoC4"), Some(60));
        assert_eq!(note_in_name("strings 67"), Some(67));
        assert_eq!(note_in_name("kick"), None);
    }

    fn write_wav(path: &Path, freq: f64, seconds: f64) {
        let spec = hound::WavSpec { channels: 1, sample_rate: 22_050, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..(22_050.0 * seconds) as usize {
            let v = (2.0 * std::f64::consts::PI * freq * i as f64 / 22_050.0).sin() * 0.5;
            w.write_sample((v * 32767.0) as i16).unwrap();
        }
        w.finalize().unwrap();
    }

    /// A mono 16-bit FLAC file (verbatim frames: valid, if not compressed).
    fn write_flac(path: &Path, samples: &[i16], rate: u32) {
        fn crc8(data: &[u8]) -> u8 {
            data.iter().fold(0u8, |mut c, b| {
                c ^= b;
                for _ in 0..8 {
                    c = if c & 0x80 != 0 { (c << 1) ^ 0x07 } else { c << 1 };
                }
                c
            })
        }
        fn crc16(data: &[u8]) -> u16 {
            data.iter().fold(0u16, |mut c, b| {
                c ^= (*b as u16) << 8;
                for _ in 0..8 {
                    c = if c & 0x8000 != 0 { (c << 1) ^ 0x8005 } else { c << 1 };
                }
                c
            })
        }
        const BLOCK: usize = 1024;
        let mut out = b"fLaC".to_vec();
        out.extend([0x80, 0, 0, 34]); // the last metadata block: STREAMINFO, 34 bytes
        out.extend((BLOCK as u16).to_be_bytes());
        out.extend((BLOCK as u16).to_be_bytes());
        out.extend([0; 6]); // frame sizes unknown
                            // 20 bits rate, 3 bits channels-1 (0), 5 bits bits-1 (15), 36 bits total samples
        let packed: u64 = ((rate as u64) << 44) | (15u64 << 36) | samples.len() as u64;
        out.extend(packed.to_be_bytes());
        out.extend([0; 16]); // no MD5
        for (n, block) in samples.chunks(BLOCK).enumerate() {
            let mut frame = vec![0xFF, 0xF8, 0x70, 0x08, n as u8];
            frame.extend(((block.len() - 1) as u16).to_be_bytes());
            frame.push(crc8(&frame));
            frame.push(0x02); // a verbatim subframe
            for s in block {
                frame.extend(s.to_be_bytes());
            }
            frame.extend(crc16(&frame).to_be_bytes());
            out.extend(frame);
        }
        std::fs::write(path, out).unwrap();
    }

    #[test]
    fn test_flac_reads_on_every_platform() {
        let dir = std::env::temp_dir().join(format!("salt_flac_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wave: Vec<i16> = (0..3000).map(|i| ((i as f64 * 0.05).sin() * 16000.0) as i16).collect();
        write_flac(&dir.join("tone.flac"), &wave, 22_050);
        let (audio, rate) = read_audio(&dir.join("tone.flac"), 0, None).unwrap();
        assert_eq!((audio.len(), rate), (3000, 22_050));
        assert!(audio.iter().zip(&wave).all(|(a, w)| (a - *w as f32 / 32768.0).abs() < 1e-6));
        let (part, _) = read_audio(&dir.join("tone.flac"), 1500, Some(2500)).unwrap();
        assert_eq!(part.len(), 1000);
        assert!((part[0] - wave[1500] as f32 / 32768.0).abs() < 1e-6, "frames from the middle, across a block boundary");
        // The same file behind an ID3 tag (20 bytes of tag after its 10-byte header).
        let mut tagged = b"ID3\x04\x00\x00\x00\x00\x00\x14".to_vec();
        tagged.extend([0u8; 20]);
        tagged.extend(std::fs::read(dir.join("tone.flac")).unwrap());
        std::fs::write(dir.join("tagged.flac"), &tagged).unwrap();
        let (audio, _) = read_audio(&dir.join("tagged.flac"), 0, None).unwrap();
        assert_eq!(audio.len(), 3000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_decent_sampler_preset_plays() {
        let dir = std::env::temp_dir().join(format!("salt_dspreset_test_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Samples")).unwrap();
        write_wav(&dir.join("Samples/soft C4.wav"), 261.63, 0.5);
        write_wav(&dir.join("Samples/loud C4.wav"), 261.63, 0.5);
        let wave: Vec<i16> =
            (0..11_025).map(|i| ((i as f64 * 2.0 * std::f64::consts::PI * 440.0 / 22_050.0).sin() * 16000.0) as i16).collect();
        write_flac(&dir.join("Samples/A4.flac"), &wave, 22_050);
        std::fs::write(
            dir.join("Keys.dspreset"),
            r#"<DecentSampler><groups>
  <group loVel="1" hiVel="64"><sample path="Samples/soft C4.wav" rootNote="60" loNote="0" hiNote="64"/></group>
  <group loVel="65" hiVel="127"><sample path="Samples/loud C4.wav" rootNote="60" loNote="0" hiNote="64"/></group>
  <group><sample path="Samples/A4.flac" rootNote="69" loNote="65" hiNote="127"/></group>
</groups></DecentSampler>"#,
        )
        .unwrap();
        let keys = Sampler::load(&dir.join("Keys.dspreset")).unwrap();
        assert_eq!(keys.zones.len(), 3);
        assert_eq!(keys.zone(50).root, 60);
        assert_eq!(keys.zone(80).root, 69);
        let out = keys.render(440.0, 0.3, 1.0, 80, Envelope::default(), 22_050);
        assert!(out.len() > 6000 && out.iter().any(|s| s.abs() > 0.01), "the FLAC sample plays");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_folder_and_sfz_instruments() {
        let dir = std::env::temp_dir().join(format!("salt_sampler_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_wav(&dir.join("tone C4.wav"), 261.63, 0.5);
        write_wav(&dir.join("tone A4.wav"), 440.0, 0.5);
        let folder = Sampler::load(&dir).unwrap();
        assert_eq!(folder.zones.len(), 2);
        assert_eq!(folder.zone(60).root, 60);
        assert_eq!(folder.zone(70).root, 69);
        // Playing D4 from the C4 sample: twice the pitch ratio of a whole tone.
        let out = folder.render(293.66, 0.2, 1.0, 80, Envelope::default(), 22_050);
        assert!(out.len() > 4000 && out.iter().all(|s| s.is_finite()));

        std::fs::write(
            dir.join("test.sfz"),
            "<control> default_path=\n<group> lovel=0 hivel=127\n<region> sample=tone C4.wav lokey=0 hikey=64 pitch_keycenter=c4\n<region> sample=tone A4.wav key=69 lokey=65 hikey=127\n<region> sample=tone A4.wav trigger=release lokey=0 hikey=127\n",
        )
        .unwrap();
        let sfz = Sampler::load(&dir.join("test.sfz")).unwrap();
        assert_eq!(sfz.zones.len(), 2, "release triggers are skipped");

        // #define, #include and <master> as used by the sfzinstruments libraries
        std::fs::write(dir.join("regions.sfzh"), "<region> sample=$TONE lokey=0 hikey=127 pitch_keycenter=$ROOT\n").unwrap();
        std::fs::write(
            dir.join("defs.sfz"),
            "#define $TONE tone A4.wav\n#define $ROOT a4\n<master> lovel=0\n<group> hivel=127 #include \"regions.sfzh\"\n<region> sample=tone C4.wav key=60 locc22=1\n",
        )
        .unwrap();
        let defs = Sampler::load(&dir.join("defs.sfz")).unwrap();
        assert_eq!(defs.zones.len(), 1);
        assert_eq!(defs.zones[0].root, 69);

        // Every layer behind a controller (an organ's stops): play the first per key.
        std::fs::write(dir.join("organ.sfz"), "<region> sample=tone C4.wav key=60 locc16=1\n<region> sample=tone A4.wav key=60 locc17=1\n")
            .unwrap();
        let organ = Sampler::load(&dir.join("organ.sfz")).unwrap();
        assert_eq!(organ.zones.len(), 1);
        assert_eq!(sfz.zone(50).root, 60);
        assert_eq!(sfz.zone(100).root, 69);

        // Velocity layers: soft notes play the soft recording, loud notes the loud one.
        std::fs::write(
            dir.join("layers.sfz"),
            "<region> sample=tone C4.wav key=60 lovel=0 hivel=62 ampeg_release=0.8\n<region> sample=tone A4.wav key=60 lovel=63 hivel=127\n",
        )
        .unwrap();
        let layers = Sampler::load(&dir.join("layers.sfz")).unwrap();
        assert!(layers.has_layers());
        assert_eq!(layers.zones.len(), 2);
        assert_eq!(layers.zone_at(60, 30).hivel, 62);
        assert_eq!(layers.zone_at(60, 110).lovel, 63);
        assert_eq!(layers.zone_at(60, 30).release, Some(0.8));
        // The library's 0.8 s release rings on past the note; `release 0.05` cuts it short.
        let long = layers.render(261.63, 0.1, 1.0, 30, Envelope::default(), 22_050);
        let short = layers.render(261.63, 0.1, 1.0, 30, Envelope { attack: None, release: Some(0.05), ..Envelope::default() }, 22_050);
        assert!(long.len() > short.len() + 5_000, "{} vs {}", long.len(), short.len());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Uses Logic's factory library when it is installed (skips otherwise).
    #[test]
    #[ignore = "needs Logic Pro's sample library"]
    fn test_logic_exs_instruments_load_when_installed() {
        let root = Path::new("/Library/Application Support/Logic/Sampler Instruments");
        let piano = root.join("01 Acoustic Pianos/Steinway Grand Piano 2.exs");
        if !piano.exists() {
            return;
        }
        let sampler = Sampler::load(&piano).unwrap();
        assert!(sampler.zones.len() >= 25, "one zone per sampled key: {}", sampler.zones.len());
        let z = sampler.zone(60);
        let (audio, rate) = z.data.all();
        assert!(z.lo <= 60 && 60 <= z.hi && audio.len() > rate as usize, "a few seconds of C4");
        let strings = root.join("09 Orchestral/09 Strings/String Ensemble.exs");
        if strings.exists() {
            assert!(!Sampler::load(&strings).unwrap().zones.is_empty(), "the JBOS variant loads too");
        }
        let kit = root.join("03 Drums & Percussion/04 Drum Kit Designer/Drum Kit Designer/Stereo/SoCal Kit.exs");
        if kit.exists() {
            let kit = Sampler::load(&kit).unwrap();
            for key in [36, 38, 42, 46, 49, 51] {
                assert!(kit.one_shot(key).is_some(), "kit key {}", key);
            }
        }
    }

    /// Uses Logic's SoCal kit when installed (skips otherwise).
    #[test]
    #[ignore = "needs Logic Pro's sample library"]
    fn test_drum_kit_has_layers_and_round_robins_when_installed() {
        let kit_path = Path::new("/Library/Application Support/Logic/Sampler Instruments/03 Drums & Percussion/04 Drum Kit Designer/Drum Kit Designer/Stereo/SoCal Kit.exs");
        if !kit_path.exists() {
            return;
        }
        let keys: Vec<i32> = GM_DRUM_KEYS.iter().flat_map(|(_, k)| k.iter().copied()).collect();
        let kit = load_kit(kit_path, &keys).unwrap();
        let rms = |a: &[i16]| (a.iter().take(4000).map(|s| (*s as f64 / 32768.0).powi(2)).sum::<f64>() / 4000.0).sqrt();
        for (name, key) in [("kick", 36), ("snare", 38), ("hihat", 42)] {
            let l = &kit[&key];
            eprintln!("{}: soft {} normal {} hard {}", name, l.soft.len(), l.normal.len(), l.hard.len());
            assert!(l.normal.len() >= 2, "{} has round robins", name);
            assert!(
                !Arc::ptr_eq(&l.normal[0].0, &l.normal[1].0) && l.normal[0].0[..2000] != l.normal[1].0[..2000],
                "{} variations differ",
                name
            );
            let (soft, hard) = (rms(&l.soft[0].0), rms(&l.hard[0].0));
            eprintln!("   soft rms {:.4} hard rms {:.4}", soft, hard);
            assert!(hard > soft * 1.5, "{}: hard hits are louder than soft ones", name);
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("salt_sampler_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Run `f` on another thread, failing (instead of hanging the tests) if it takes
    /// longer than `seconds`.
    fn within<T: Send + 'static>(seconds: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(f());
        });
        receive.recv_timeout(std::time::Duration::from_secs(seconds)).expect("finishes quickly")
    }

    #[cfg(unix)]
    #[test]
    fn test_devices_and_fifos_are_not_instruments() {
        for device in ["/dev/zero", "/dev/null", "/dev/stdin"] {
            let device = Path::new(device);
            if !device.exists() {
                continue;
            }
            // /dev/stdin is whatever the test runner's input is (a terminal, a pipe, /dev/null).
            if std::fs::metadata(device).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let error = within(5, move || read_file(device, MAX_PRESET_BYTES).unwrap_err());
            assert!(error.contains("is not a regular file"), "{}", error);
            let error = within(5, move || Sampler::load(device).unwrap_err());
            assert!(error.contains("is not a regular file"), "{}", error);
            assert!(read_audio(device, 0, None).unwrap_err().contains("is not a regular file"));
        }
        // A FIFO with no writer: opening it would wait forever; reading it, until the writer is done.
        let dir = scratch("fifo");
        let fifo = dir.join("piano.sfz");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if !made.is_ok_and(|s| s.success()) {
            eprintln!("mkfifo is not available: skipping the FIFO checks");
            return;
        }
        let path = fifo.clone();
        let error = within(5, move || open_file(&path, MAX_PRESET_BYTES).unwrap_err());
        assert!(error.contains("is not a regular file"), "{}", error);
        let path = fifo.clone();
        let error = within(5, move || Sampler::load(&path).unwrap_err());
        assert!(error.contains("is not a regular file"), "{}", error);
        // ... nor as a sample, an #include or a room.
        std::fs::write(dir.join("include.sfz"), "#include \"piano.sfz\"\n<region> sample=tone.wav key=60\n").unwrap();
        let path = dir.join("include.sfz");
        let error = within(5, move || Sampler::load(&path).unwrap_err());
        assert!(error.contains("is not a regular file"), "{}", error);
        let path = fifo.clone();
        let error = within(5, move || read_audio_stereo(&path).unwrap_err());
        assert!(error.contains("is not a regular file"), "{}", error);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_an_sfz_cannot_include_a_device() {
        let dir = scratch("include_device");
        write_wav(&dir.join("tone.wav"), 440.0, 0.2);
        std::fs::write(dir.join("zero.sfz"), "#include \"/dev/zero\"\n<region> sample=tone.wav key=60\n").unwrap();
        let path = dir.join("zero.sfz");
        let error = within(5, move || Sampler::load(&path).unwrap_err());
        assert!(error.contains("'/dev/zero' is not a regular file"), "{}", error);
        // A region that plays /dev/zero is refused when it is read: no sound, nothing read.
        std::fs::write(dir.join("sample.sfz"), "<region> sample=/dev/zero key=60\n").unwrap();
        let path = dir.join("sample.sfz");
        let loaded = within(5, move || Sampler::load(&path).map(|s| s.zones.iter().map(|z| z.data.all().0.len()).sum::<usize>()));
        assert!(loaded.is_err() || loaded == Ok(0), "{:?}", loaded);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_define_chain_cannot_multiply() {
        let dir = scratch("defines");
        write_wav(&dir.join("tone.wav"), 440.0, 0.2);
        // Each define twice the one before: 2^40 copies if expanded.
        let mut text = String::from("#define $L tone.wav\n");
        let mut name = String::from("$L");
        for _ in 0..40 {
            text.push_str(&format!("#define {}a {}{}\n", name, name, name));
            name.push('a');
        }
        text.push_str(&format!("<region> sample={} key=60\n", name));
        std::fs::write(dir.join("laughs.sfz"), text).unwrap();
        let path = dir.join("laughs.sfz");
        let error = within(10, move || Sampler::load(&path).unwrap_err());
        assert!(error.contains("expands to more than 16 MB"), "{}", error);
        // Many lines, each well inside the limit, add up past it too.
        let line = format!("<region> sample=tone.wav key=60 // {}\n<region> sample=$BIG key=61\n", "x");
        let mut text = format!("#define $BIG {}\n", "y".repeat(1 << 20));
        text.push_str(&line.repeat(20));
        std::fs::write(dir.join("long.sfz"), text).unwrap();
        let path = dir.join("long.sfz");
        let error = within(10, move || Sampler::load(&path).unwrap_err());
        assert!(error.contains("expands to more than 16 MB"), "{}", error);
        // A file that includes itself several times on a line is stopped too.
        std::fs::write(
            dir.join("again.sfz"),
            "#include \"again.sfz\" #include \"again.sfz\" #include \"again.sfz\" #include \"again.sfz\"\n",
        )
        .unwrap();
        let path = dir.join("again.sfz");
        let error = within(10, move || Sampler::load(&path).unwrap_err());
        assert!(error.contains("#include"), "{}", error);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_defines_expand_as_before() {
        let path = Path::new("x.sfz");
        let mut defines = HashMap::new();
        defines.insert("$VEL1".to_string(), "1".to_string());
        defines.insert("$VEL10".to_string(), "10".to_string());
        defines.insert("$NOTE".to_string(), "c4".to_string());
        // The longest name wins; an unknown name and a lone `$` stay as written.
        assert_eq!(
            expand_defines("lovel=$VEL10 hivel=$VEL1 $VEL100 key=$NOTE $OTHER $", &defines, 1000, path).unwrap(),
            "lovel=10 hivel=1 100 key=c4 $OTHER $"
        );
        assert!(expand_defines("$VEL10", &defines, 1, path).is_err());
        // A define may use the ones before it.
        let mut state = SfzText::default();
        let dir = scratch("define_chain");
        std::fs::write(dir.join("a.sfz"), "#define $ROOT c4\n#define $KEYS lokey=$ROOT hikey=$ROOT\n<region> $KEYS\n").unwrap();
        preprocess_sfz(&dir.join("a.sfz"), &dir, &mut state, 0).unwrap();
        assert_eq!(state.out, "<region> lokey=c4 hikey=c4\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_kit_zones_sharing_a_recording_keep_their_own_level() {
        let dir = scratch("kit_gain");
        write_wav(&dir.join("hit.wav"), 200.0, 0.3);
        // One recording for two velocity ranges, the soft one 20 dB down.
        std::fs::write(
            dir.join("kit.sfz"),
            "<region> sample=hit.wav key=36 lovel=1 hivel=80 volume=-20\n<region> sample=hit.wav key=36 lovel=81 hivel=127 volume=0\n",
        )
        .unwrap();
        let kit = load_kit(&dir.join("kit.sfz"), &[36]).unwrap();
        let peak = |hits: &[DrumHit]| hits[0].0.iter().fold(0i32, |m, s| m.max((*s as i32).abs())) as f64;
        let (soft, normal) = (peak(&kit[&36].soft), peak(&kit[&36].normal));
        // The kit's velocity curve ((v/127)^1.7, soft 45, normal 95) on top of the 20 dB.
        let expected = 10.0 * (95.0f64 / 45.0).powf(1.7);
        assert!(
            (normal / soft / expected - 1.0).abs() < 0.05,
            "normal {} soft {}: ratio {} (expected {})",
            normal,
            soft,
            normal / soft,
            expected
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An EXS instrument with one zone and `names` sample records.
    fn exs_naming(names: usize) -> Vec<u8> {
        let record = |kind: u32, name: &str, data: &[u8]| {
            let mut r = Vec::new();
            r.extend(((kind << 24) | 0x0101).to_le_bytes());
            r.extend((data.len() as u32).to_le_bytes());
            r.extend([0u8; 8]);
            r.extend(b"TBOS");
            let mut field = name.as_bytes().to_vec();
            field.resize(64, 0);
            r.extend(field);
            r.extend(data);
            r
        };
        let mut zone = vec![0u8; 96];
        zone[1] = 60;
        zone[7] = 127;
        zone[16..20].copy_from_slice(&1000u32.to_le_bytes());
        zone[88..92].copy_from_slice(&(-1i32).to_le_bytes());
        let mut b = record(0, "inst", &[]);
        b.extend(record(1, "zone", &zone));
        for i in 0..names {
            b.extend(record(3, &format!("missing{:07}.wav", i), &[]));
        }
        b
    }

    #[test]
    fn test_exs_sample_names_are_looked_up_once() {
        // Thousands of missing samples beside thousands of files: each folder is walked once,
        // not once per name.
        let dir = scratch("exs_names");
        for i in 0..3000 {
            let sub = dir.join(format!("d{}", i % 30));
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(sub.join(format!("other{}.wav", i)), b"").unwrap();
        }
        let path = dir.join("Many.exs");
        std::fs::write(&path, exs_naming(3000)).unwrap();
        let p = path.clone();
        assert!(within(20, move || Sampler::load(&p).is_err()));
        // And there is a most.
        std::fs::write(&path, exs_naming(MAX_EXS_SAMPLES + 1)).unwrap();
        let error = within(20, move || Sampler::load(&path).unwrap_err());
        assert!(error.contains("more than 65536 samples"), "{}", error);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn test_links_that_loop_are_walked_once() {
        let dir = scratch("link_loops");
        std::fs::write(dir.join("a.sfz"), "<region> sample=a.wav\n").unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let other = scratch("link_loops_other");
        std::fs::write(other.join("c.sfz"), "<region> sample=c.wav\n").unwrap();
        // Links to the folder itself and to its parent would loop; links to a file, or to a
        // library elsewhere, are followed.
        for (target, link) in
            [(Path::new("."), dir.join("again")), (Path::new(".."), dir.join("sub/up")), (Path::new("a.sfz"), dir.join("b.sfz"))]
        {
            std::os::unix::fs::symlink(target, link).unwrap();
        }
        std::os::unix::fs::symlink(&other, dir.join("elsewhere")).unwrap();
        let d = dir.clone();
        let mut found = within(10, move || instruments_in(&[d]));
        found.sort();
        assert_eq!(found, vec![dir.join("a.sfz"), dir.join("b.sfz"), dir.join("elsewhere/c.sfz")]);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_afconvert_stops_at_its_limit() {
        assert_eq!(afconvert_input(Path::new("-v.m4a")), Path::new("./-v.m4a"), "never read as an option");
        assert_eq!(afconvert_input(Path::new("/x/-v.m4a")), Path::new("/x/-v.m4a"));
        let dir = scratch("afconvert");
        let path = dir.join("one-second.wav");
        let spec = hound::WavSpec { channels: 1, sample_rate: 44_100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..44_100 {
            writer.write_sample((i % 200) as i16).unwrap();
        }
        writer.finalize().unwrap();
        let out = dir.join("out.wav");
        if afconvert(&path, &out, MAX_MEDIA_BYTES).is_err() {
            eprintln!("afconvert is not available: skipping");
            return;
        }
        assert!(std::fs::metadata(&out).unwrap().len() > 80_000);
        let error = afconvert(&path, &dir.join("small.wav"), 1_000).unwrap_err();
        assert!(error.contains("decodes to more than"), "{}", error);
        // The cache keeps the newest files under its size.
        for (i, name) in ["old.wav", "mid.wav", "new.wav"].iter().enumerate() {
            let file = dir.join("cache").join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, vec![0u8; 1000]).unwrap();
            let when = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + i as u64);
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(when).unwrap();
        }
        trim_cache(&dir.join("cache"), &dir.join("cache/old.wav"), 2000);
        assert!(dir.join("cache/old.wav").exists() && !dir.join("cache/mid.wav").exists() && dir.join("cache/new.wav").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// A mono 32-bit float WAV of a 220 Hz tone at 22,050 Hz, with `bad` at sample 100.
    pub fn write_float_wav(path: &Path, bad: f32) {
        let spec = hound::WavSpec { channels: 1, sample_rate: 22_050, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for i in 0..22_050 {
            let v = if i == 100 { bad } else { (2.0 * std::f32::consts::PI * 220.0 * i as f32 / 22_050.0).sin() * 0.5 };
            w.write_sample(v).unwrap();
        }
        w.finalize().unwrap();
    }

    #[test]
    fn test_float_samples_that_are_not_numbers_play_as_silence() {
        let dir = std::env::temp_dir().join(format!("salt_sampler_nan_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (i, bad) in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY].into_iter().enumerate() {
            let folder = dir.join(i.to_string());
            std::fs::create_dir_all(&folder).unwrap();
            write_float_wav(&folder.join("tone A3.wav"), bad);
            // Read as it is (a `sample` or a room recording): the bad number is silence.
            let (audio, _) = read_audio(&folder.join("tone A3.wav"), 0, None).unwrap();
            assert!(audio.iter().all(|s| s.is_finite()) && audio[100] == 0.0, "{}", bad);
            let (left, right, _) = read_audio_stereo(&folder.join("tone A3.wav")).unwrap();
            assert!(left.iter().chain(&right).all(|s| s.is_finite()), "{}", bad);
            let sampler = Sampler::load(&folder).unwrap();
            let out = sampler.render(220.0, 0.3, 1.0, 80, Envelope::default(), 22_050);
            assert!(out.iter().all(|s| s.is_finite()) && out.iter().any(|s| s.abs() > 0.01), "{}", bad);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_sfz_loops_end_on_their_last_frame_and_fall_back_to_the_file() {
        let dir = std::env::temp_dir().join(format!("salt_sampler_sfz_loops_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_wav(&dir.join("plain.wav"), 261.63, 1.0);
        // The same tone with a loop in its `smpl` chunk, frames 1000 to 1999.
        write_wav(&dir.join("looped.wav"), 261.63, 1.0);
        let mut wav = std::fs::read(dir.join("looped.wav")).unwrap();
        let mut smpl = [0u32; 15];
        smpl[7] = 1;
        (smpl[11], smpl[12]) = (1000, 1999);
        wav.extend(b"smpl");
        wav.extend(60u32.to_le_bytes());
        wav.extend(smpl.iter().flat_map(|w| w.to_le_bytes()));
        let riff = (wav.len() - 8) as u32;
        wav[4..8].copy_from_slice(&riff.to_le_bytes());
        std::fs::write(dir.join("looped.wav"), &wav).unwrap();
        let looping = |region: &str| {
            std::fs::write(dir.join("t.sfz"), format!("<region> key=60 {}\n", region)).unwrap();
            Sampler::load(&dir.join("t.sfz")).unwrap().zone(60).looping
        };
        assert_eq!(
            looping("sample=plain.wav loop_mode=loop_continuous loop_start=100 loop_end=199"),
            Some((100, 200)),
            "loop_end is the last frame"
        );
        assert_eq!(looping("sample=plain.wav loop_mode=loop_continuous loop_start=100 loop_end=199 offset=50"), Some((50, 150)));
        assert_eq!(looping("sample=looped.wav loop_mode=loop_continuous"), Some((1000, 2000)), "the file's own loop");
        assert_eq!(looping("sample=looped.wav"), Some((1000, 2000)), "no loop_mode: a file with a loop loops");
        assert_eq!(looping("sample=looped.wav loop_start=10 loop_end=99"), Some((10, 100)), "the written points win");
        assert_eq!(looping("sample=looped.wav loop_mode=one_shot"), None);
        assert_eq!(looping("sample=looped.wav loop_mode=no_loop"), None);
        assert_eq!(looping("sample=plain.wav loop_start=100 loop_end=199"), None, "no loop_mode and no loop in the file: plays once");
        assert_eq!(looping("sample=plain.wav loop_mode=loop_continuous"), None, "nothing to loop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_loop_near_or_past_ten_seconds_holds_a_long_note_steady() {
        let dir = std::env::temp_dir().join(format!("salt_sampler_long_loop_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_wav(&dir.join("long.wav"), 261.63, 11.0);
        // A loop ending in the last fifth of a second before the ten-second cut, and one past it.
        for (from, to) in [(9.9, 9.95), (10.2, 10.9)] {
            let (a, b) = ((from * 22_050.0) as usize, (to * 22_050.0) as usize);
            std::fs::write(
                dir.join("t.sfz"),
                format!("<region> sample=long.wav key=60 loop_mode=loop_continuous loop_start={} loop_end={}\n", a, b),
            )
            .unwrap();
            let sampler = Sampler::load(&dir.join("t.sfz")).unwrap();
            let out = sampler.render(261.63, 16.0, 1.0, 100, Envelope::default(), 22_050);
            let rms = |at: f64| {
                let w = &out[(at * 22_050.0) as usize..((at + 0.05) * 22_050.0) as usize];
                (w.iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / w.len() as f64).sqrt()
            };
            let steady = rms(5.0);
            for k in 0..100 {
                let at = 9.0 + k as f64 * 0.06;
                assert!(rms(at) > 0.8 * steady, "loop {}-{} s: {:.4} at {:.2} s, {:.4} at 5 s", from, to, rms(at), at, steady);
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_note_shorter_than_its_attack_gets_no_louder_after_it_is_let_go() {
        let dir = std::env::temp_dir().join(format!("salt_sampler_short_attack_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_wav(&dir.join("tone.wav"), 261.63, 4.0);
        std::fs::write(dir.join("t.sfz"), "<region> sample=tone.wav key=60\n").unwrap();
        let sampler = Sampler::load(&dir.join("t.sfz")).unwrap();
        // Let go after half a second of a two-second attack, with a three-second release.
        let envelope = Envelope { attack: Some(2.0), release: Some(3.0), ..Envelope::default() };
        let out = sampler.render(261.63, 0.5, 1.0, 100, envelope, 22_050);
        let level = |at: f64| out[(at * 22_050.0) as usize..((at + 0.1) * 22_050.0) as usize].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let let_go = level(0.4);
        assert!(let_go > 0.0);
        for at in [0.6, 0.8, 1.0, 1.5] {
            assert!(level(at) <= let_go, "at {} s: {:.3}, let go at {:.3}", at, level(at), let_go);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_a_looped_zone_reads_no_further_than_it_keeps() {
        let dir = std::env::temp_dir().join(format!("salt_sampler_loop_read_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_wav(&dir.join("long.wav"), 261.63, 40.0);
        let (a, b) = (22_050, 33_075);
        std::fs::write(
            dir.join("t.sfz"),
            format!("<region> sample=long.wav key=60 loop_mode=loop_continuous loop_start={} loop_end={}\n", a, b),
        )
        .unwrap();
        let sampler = Sampler::load(&dir.join("t.sfz")).unwrap();
        let zone = sampler.zone(60);
        sampler.render(261.63, 30.0, 1.0, 100, Envelope::default(), 22_050);
        // The same as reading it all and cutting it to what is kept.
        let (mut whole, rate) = read_audio(&dir.join("long.wav"), 0, None).unwrap();
        let end = zone.looping.unwrap().1;
        keep_longest(&mut whole, rate, Some(end));
        assert_eq!(whole.len(), kept_frames(rate, Some(end)));
        assert_eq!(*zone.data.get(30.0).0, to_i16(&whole));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_sfz_numbers_out_of_range_play_without_hanging() {
        let dir = std::env::temp_dir().join(format!("salt_sampler_extreme_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_wav(&dir.join("tone.wav"), 261.63, 1.0);
        let looped = "loop_mode=loop_continuous loop_start=1000 loop_end=1100";
        for opcodes in [
            "transpose=-2000000000",
            "transpose=2000000000",
            "tune=1e12",
            "tune=-1e12",
            "volume=1000",
            "volume=-1e30",
            "transpose=127 tune=2400",
        ] {
            for looping in ["", looped] {
                let sfz = format!("{}_{}.sfz", opcodes.len(), looping.len());
                std::fs::write(dir.join(&sfz), format!("<region> sample=tone.wav pitch_keycenter=60 {} {}\n", opcodes, looping)).unwrap();
                let sampler = Sampler::load(&dir.join(&sfz)).unwrap();
                let start = std::time::Instant::now();
                let out = sampler.render(261.63, 0.5, 1.0, 80, Envelope::default(), 22_050);
                assert!(out.iter().all(|s| s.is_finite()), "{} {}", opcodes, looping);
                assert!(start.elapsed() < crate::test_limit(5.0), "{} {}: {:?}", opcodes, looping, start.elapsed());
            }
        }
        // Within the ranges real libraries use, nothing changes.
        std::fs::write(
            dir.join("real.sfz"),
            "<region> sample=tone.wav key=60 transpose=-12 tune=-35 volume=6\n<region> sample=tone.wav key=61 pitch_keycenter=61\n",
        )
        .unwrap();
        let real = Sampler::load(&dir.join("real.sfz")).unwrap();
        let (tuned, plain) = (real.zone(60), real.zone(61));
        assert_eq!((tuned.root, tuned.fine_cents, plain.root), (72, 35.0, 61));
        assert!((tuned.gain / plain.gain - 10f32.powf(6.0 / 20.0)).abs() < 1e-4, "{} {}", tuned.gain, plain.gain);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
