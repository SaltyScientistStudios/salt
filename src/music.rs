//! Song model and audio rendering.
//!
//! Compiling a song ([`crate::driver`]) builds a [`MusicEngine`]: its sections,
//! drum hits, notes and instruments. [`MusicEngine::render`] renders the whole
//! arrangement offline, sample-accurately, into a [`RenderedSong`] (stereo by
//! default), which [`write_wav`] saves. For playback that responds while it
//! plays, see [`crate::realtime`] and [`crate::game`].

use crate::automation::Setting;
#[cfg(feature = "playback")]
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::HashMap;
use std::f64::consts::PI;
#[cfg(feature = "playback")]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
#[cfg(feature = "playback")]
use std::time::Duration;

pub const DEFAULT_SAMPLE_RATE: u32 = 44_100;
/// Built-in drum kit: canonical names and accepted aliases.
const DRUMS: [(&str, &[&str]); 15] = [
    ("kick", &["bass_drum", "bd"]),
    ("snare", &["sd"]),
    ("rim", &["rimshot", "sidestick", "side_stick"]),
    ("clap", &["handclap"]),
    ("hihat", &["hi_hat", "closed_hat", "closed_hihat", "hh"]),
    ("open_hat", &["openhat", "open_hihat", "oh"]),
    ("tom_high", &["tom1", "high_tom", "hi_tom"]),
    ("tom_mid", &["tom2", "mid_tom", "tom"]),
    ("tom_low", &["tom3", "low_tom", "floor_tom"]),
    ("crash", &["crash_cymbal", "cymbal"]),
    ("ride", &["ride_cymbal"]),
    ("ride_bell", &["bell_ride"]),
    ("shaker", &["shake"]),
    ("tambourine", &["tamb", "tambo"]),
    ("cowbell", &["cow_bell"]),
];

/// The canonical name of a built-in drum (resolving aliases), if it is one.
pub fn drum_name(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    DRUMS.iter().find(|(canonical, aliases)| *canonical == lower || aliases.contains(&lower.as_str())).map(|(canonical, _)| *canonical)
}

pub fn drum_names() -> Vec<&'static str> {
    DRUMS.iter().map(|(n, _)| *n).collect()
}

// ---- notes, scales and waves ------------------------------------------------

/// Melodic instruments (all synthesized).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wave {
    Piano,
    Sine,
    Square,
    Saw,
    Triangle,
    Pluck,
    Bell,
    Pad,
    Organ,
    Bass,
    Sub,
    Lead,
    Strings,
    Brass,
    Flute,
    Harp,
    Celesta,
    Choir,
    Guitar,
    Overdrive,
    EPiano,
    Upright,
    Sax,
    Harpsichord,
    Vibes,
    Marimba,
    Bass808,
}

impl Wave {
    const ALL: [(&'static str, Wave); 27] = [
        ("piano", Wave::Piano),
        ("808", Wave::Bass808),
        ("epiano", Wave::EPiano),
        ("guitar", Wave::Guitar),
        ("overdrive", Wave::Overdrive),
        ("upright", Wave::Upright),
        ("sax", Wave::Sax),
        ("harpsichord", Wave::Harpsichord),
        ("vibes", Wave::Vibes),
        ("marimba", Wave::Marimba),
        ("bass", Wave::Bass),
        ("sub", Wave::Sub),
        ("lead", Wave::Lead),
        ("pad", Wave::Pad),
        ("strings", Wave::Strings),
        ("brass", Wave::Brass),
        ("flute", Wave::Flute),
        ("harp", Wave::Harp),
        ("pluck", Wave::Pluck),
        ("celesta", Wave::Celesta),
        ("bell", Wave::Bell),
        ("organ", Wave::Organ),
        ("choir", Wave::Choir),
        ("saw", Wave::Saw),
        ("square", Wave::Square),
        ("sine", Wave::Sine),
        ("triangle", Wave::Triangle),
    ];

    pub fn parse(name: &str) -> Option<Wave> {
        let lower = name.to_ascii_lowercase();
        Self::ALL.iter().find(|(n, _)| *n == lower).map(|(_, w)| *w)
    }

    pub fn names() -> Vec<&'static str> {
        Self::ALL.iter().map(|(n, _)| *n).collect()
    }

    pub fn name(&self) -> &'static str {
        Self::ALL.iter().find(|(_, w)| w == self).map(|(n, _)| *n).unwrap_or("piano")
    }

    /// The octave degree 1 sits in when no `octave` is given.
    pub fn default_octave(&self) -> i32 {
        match self {
            Wave::Bass | Wave::Sub | Wave::Upright => 2,
            Wave::Bass808 => 1,
            Wave::Guitar | Wave::Overdrive => 3,
            Wave::Celesta | Wave::Bell | Wave::Flute | Wave::Vibes => 5,
            Wave::Strings | Wave::Brass | Wave::Pad | Wave::Choir | Wave::Organ | Wave::Harp => 4,
            _ => 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scale {
    /// Semitones above C.
    pub root: i32,
    /// Semitone offsets of each degree within one octave.
    pub intervals: Vec<i32>,
    pub name: String,
}

const MODES: [(&str, &[i32]); 13] = [
    ("major", &[0, 2, 4, 5, 7, 9, 11]),
    ("ionian", &[0, 2, 4, 5, 7, 9, 11]),
    ("minor", &[0, 2, 3, 5, 7, 8, 10]),
    ("aeolian", &[0, 2, 3, 5, 7, 8, 10]),
    ("harmonic_minor", &[0, 2, 3, 5, 7, 8, 11]),
    ("dorian", &[0, 2, 3, 5, 7, 9, 10]),
    ("phrygian", &[0, 1, 3, 5, 7, 8, 10]),
    ("lydian", &[0, 2, 4, 6, 7, 9, 11]),
    ("mixolydian", &[0, 2, 4, 5, 7, 9, 10]),
    ("locrian", &[0, 1, 3, 5, 6, 8, 10]),
    ("pentatonic", &[0, 2, 4, 7, 9]),
    ("minor_pentatonic", &[0, 3, 5, 7, 10]),
    ("blues", &[0, 3, 5, 6, 7, 10]),
];

impl Scale {
    pub fn c_major() -> Scale {
        Scale::parse("CMajor").unwrap()
    }

    pub fn mode_names() -> Vec<&'static str> {
        MODES.iter().map(|(n, _)| *n).collect()
    }

    /// Parses names like `CMajor`, `AMinor`, `Bb_dorian`, `Fs_harmonic_minor`
    /// or `DHarmonicMinor`. `b` after the root is flat, `s` is sharp.
    pub fn parse(name: &str) -> Option<Scale> {
        let mut chars = name.chars();
        let root: i32 = match chars.next()?.to_ascii_uppercase() {
            'C' => 0,
            'D' => 2,
            'E' => 4,
            'F' => 5,
            'G' => 7,
            'A' => 9,
            'B' => 11,
            _ => return None,
        };
        let rest = chars.as_str();
        let candidates = [(0, rest), (-1, rest.strip_prefix('b').unwrap_or("\0")), (1, rest.strip_prefix('s').unwrap_or("\0"))];
        for (accidental, mode_text) in candidates {
            if let Some(intervals) = Self::find_mode(mode_text) {
                return Some(Scale { root: (root + accidental).rem_euclid(12), intervals: intervals.to_vec(), name: name.to_string() });
            }
        }
        None
    }

    fn find_mode(text: &str) -> Option<&'static [i32]> {
        // Normalise "HarmonicMinor", "_harmonic_minor" and "harmonicminor" alike.
        let squashed: String = text.chars().filter(|c| *c != '_').collect::<String>().to_ascii_lowercase();
        if squashed.is_empty() {
            return None;
        }
        MODES.iter().find(|(n, _)| n.replace('_', "") == squashed).map(|(_, i)| *i)
    }

    /// The closest valid scale name to a misspelt one: `D_harmonic_minr` ->
    /// `D_harmonic_minor`.
    pub fn suggest(name: &str) -> Option<String> {
        let mut chars = name.chars();
        let root = chars.next()?.to_ascii_uppercase();
        if !"ABCDEFG".contains(root) {
            return None;
        }
        let rest = chars.as_str();
        for (accidental, mode_text) in
            [("", rest), ("b", rest.strip_prefix('b').unwrap_or("")), ("s", rest.strip_prefix('s').unwrap_or(""))]
        {
            let wanted: String = mode_text.chars().filter(|c| *c != '_').collect::<String>().to_ascii_lowercase();
            if wanted.is_empty() {
                continue;
            }
            let modes: Vec<(String, &str)> = MODES.iter().map(|(n, _)| (n.replace('_', ""), *n)).collect();
            if let Some(m) = crate::error::closest_match(&wanted, modes.iter().map(|(s, _)| s.as_str())) {
                let mode = modes.iter().find(|(s, _)| *s == m).map(|(_, n)| *n)?;
                return Some(format!("{}{}_{}", root, accidental, mode));
            }
        }
        None
    }

    /// MIDI note number for a 1-based scale degree in the given octave
    /// (octave 4 puts degree 1 of C major on middle C). Degree 8 is the root an
    /// octave up; degree 0 is the step just below the root.
    pub fn degree_to_midi(&self, degree: i32, octave: i32) -> i32 {
        let len = self.intervals.len() as i32;
        let index = degree - 1;
        let octave_shift = index.div_euclid(len);
        let step = index.rem_euclid(len) as usize;
        12 * (octave + 1) + self.root + 12 * octave_shift + self.intervals[step]
    }
}

pub fn midi_to_frequency(midi: i32) -> f64 {
    440.0 * 2f64.powf((midi as f64 - 69.0) / 12.0)
}

#[derive(Debug, Clone, PartialEq)]
pub struct NoteEvent {
    /// Start, in beats from the start of the section (0-based).
    pub start: f64,
    /// Length in beats.
    pub duration: f64,
    pub frequency: f64,
    pub wave: Wave,
    pub volume: f32,
    /// A sampled instrument; when set it plays instead of `wave`.
    pub sampler: Option<crate::sampler::SamplerRef>,
    /// A synth patch (`patch name ... end_patch`); when set it plays instead of `wave`.
    pub synth: Option<Arc<crate::synth::Patch>>,
    /// Slides: (beats after `start`, frequency) for each note this one glides into.
    pub glide: Vec<(f64, f64)>,
    /// How hard the note is played (MIDI velocity, 1-127; 80 is mf). Picks the
    /// sampled layer and sets the loudness.
    pub velocity: f32,
    /// Velocity reached at the end of the note (a swell inside a hairpin).
    pub velocity_end: f32,
    /// Attack and release in seconds from the line's `attack`/`release` settings
    /// (None: the instrument's own).
    pub attack: Option<f32>,
    pub release: Option<f32>,
    /// Intensity layer (`layer N`): 0 always plays; a game brings in higher layers.
    pub layer: u8,
    /// The line's effects: inserts in the order written (`drive`, `crush`, `lowpass`...)
    /// run on the line's notes mixed together, then its sends (`reverb`, `delay`).
    pub effects: Arc<crate::effects::Effects>,
    /// The SNES sound chip's character on each note (`snes N` first on a line, or for
    /// the whole song), 0 for none, 1 for all of it.
    pub snes: f32,
    /// Stereo position, -1 (left) to 1 (right); None places the instrument
    /// where it sits in an orchestra or band.
    pub pan: Option<f32>,
}

/// Seconds of a legato note's recording to skip (its attack), and how long the
/// note before it keeps sounding underneath.
const LEGATO_SKIP: f64 = 0.06;
const LEGATO_OVERLAP: f64 = 0.05;

/// Whether an instrument sustains (bowed, blown, sung): those play legato.
/// Plucked and struck sounds (piano, harp, pizzicato, guitar, mallets) do not.
fn sustains(note: &NoteEvent) -> bool {
    match &note.sampler {
        Some(s) => {
            let name = s.0.source.to_string_lossy().to_ascii_lowercase();
            let short = [
                "pizz",
                "stac",
                "spic",
                "harp",
                "piano",
                "celest",
                "glock",
                "marimba",
                "xylo",
                "guitar",
                "strat",
                "timpani",
                "perc",
                "kit",
                "bell",
                "trem",
                "col legno",
                "marcato",
                "pluck",
            ];
            let long = [
                "sus", "legato", "vib", "choir", "chorus", "organ", "ens", "solo", "horn", "flute", "oboe", "clarinet", "bassoon",
                "trumpet", "trombone", "tuba", "sax", "string",
            ];
            !short.iter().any(|w| name.contains(w)) && long.iter().any(|w| name.contains(w))
        }
        None => match &note.synth {
            Some(patch) => patch.sustains(),
            None => matches!(
                note.wave,
                Wave::Strings | Wave::Pad | Wave::Choir | Wave::Brass | Wave::Flute | Wave::Sax | Wave::Organ | Wave::Lead
            ),
        },
    }
}

/// For a line of single notes on a sustaining instrument: which notes are joined
/// to the one before (legato in) and to the one after (legato out).
fn legato_links(notes: &[NoteEvent]) -> (Vec<bool>, Vec<bool>) {
    let n = notes.len();
    let (mut into, mut out) = (vec![false; n], vec![false; n]);
    if n < 2 || !sustains(&notes[0]) {
        return (into, out);
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|a, b| notes[*a].start.partial_cmp(&notes[*b].start).unwrap());
    // Chords are not legato lines.
    if order.windows(2).any(|w| (notes[w[0]].start - notes[w[1]].start).abs() < 1e-6) {
        return (into, out);
    }
    for w in order.windows(2) {
        let (a, b) = (&notes[w[0]], &notes[w[1]]);
        let gap = b.start - (a.start + a.duration);
        if gap.abs() < 0.02 && a.glide.is_empty() && b.attack.is_none() {
            out[w[0]] = true;
            into[w[1]] = true;
        }
    }
    (into, out)
}

/// Equal-power gains (left, right) for a pan position.
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let angle = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    (angle.cos(), angle.sin())
}

/// Where an instrument sits when the song does not say: orchestral seating
/// (violins left, cellos and basses right, harp left, brass behind), a band's
/// usual spread, everything else in the middle.
pub fn auto_pan(note: &NoteEvent, label: Option<&str>) -> f32 {
    let mut name = label.unwrap_or("").to_ascii_lowercase();
    match &note.sampler {
        Some(s) => {
            name.push(' ');
            name.push_str(&s.0.source.to_string_lossy().to_ascii_lowercase());
        }
        None => {
            name.push(' ');
            name.push_str(note.wave.name());
        }
    }
    let has = |w: &str| name.contains(w);
    let solo = has("solo");
    if has("contrabass") || has("double bass") || has("basses") || has("bass solo") {
        0.5
    } else if has("cello") {
        if solo {
            0.2
        } else {
            0.35
        }
    } else if has("viola") {
        if solo {
            0.1
        } else {
            0.15
        }
    } else if has("violin") {
        if solo {
            -0.25
        } else {
            -0.45
        }
    } else if has("harp") {
        -0.55
    } else if has("horn") {
        -0.2
    } else if has("trumpet") {
        0.2
    } else if has("trombone") {
        0.35
    } else if has("tuba") {
        0.45
    } else if has("piccolo") || has("flute") {
        -0.15
    } else if has("oboe") {
        0.05
    } else if has("clarinet") {
        -0.1
    } else if has("bassoon") {
        0.15
    } else if has("timpani") {
        0.1
    } else if has("celest") || has("glock") || has("xylo") || has("marimba") || has("bells") || has("chime") || has("vibes") {
        0.35
    } else if has("guitar") || has("strat") || has("overdrive") {
        -0.3
    } else if has("strings") {
        -0.2
    } else {
        0.0
    }
}

/// Where each drum sits (from the audience): hats and ride right, crash left.
fn drum_pan(drum: &str) -> f32 {
    match drum {
        "hihat" | "open_hat" => 0.3,
        "ride" | "ride_bell" => 0.35,
        "crash" => -0.35,
        "tom_high" => 0.25,
        "tom_low" => -0.3,
        "shaker" => 0.4,
        "tambourine" => -0.4,
        "cowbell" => 0.2,
        _ => 0.0,
    }
}

/// Loudness for a velocity, relative to an unmarked (mf) note. Instruments with
/// recorded loudness layers already get softer and darker in their soft layers,
/// so they need less of a curve on top.
pub fn velocity_gain(velocity: f32, layered: bool) -> f32 {
    let v = velocity.clamp(1.0, 127.0) / crate::sampler::DEFAULT_VELOCITY as f32;
    // pp to ff spans about 17 dB on top of the recorded layers' own change,
    // about 21 dB for built-in voices.
    v.powf(if layered { 1.6 } else { 2.0 })
}

/// A repeatable pseudo-random number in -1..1 for `seed` (for humanize).
fn jitter(seed: u64) -> f64 {
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
}

fn seed_of(parts: &[&[u8]]) -> u64 {
    // FNV-1a: stable across runs and platforms.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for b in *part {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

// ---- song model -----------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Section {
    pub name: String,
    pub instrument_events: HashMap<String, Vec<(f64, f64)>>, // (beat, division)
    /// Loudness of each entry in `instrument_events` (same order); missing means 1.0.
    pub instrument_gains: HashMap<String, Vec<f32>>,
    /// Intensity layer of each hit (parallel to `instrument_events`).
    pub instrument_layers: HashMap<String, Vec<u8>>,
    /// Source line of each hit (parallel to `instrument_events`): the hits of one
    /// drum line repeat together, whatever the other drums do.
    pub instrument_lines: HashMap<String, Vec<u64>>,
    /// Bars a drum pattern was written over (silent bars included), by instrument and line.
    pub pattern_bars: HashMap<(String, u64), usize>,
    /// A drum line's own settings (`snare volume 0.8 reverb 0.5 "..."`), by instrument and line.
    pub hit_lines: HashMap<(String, u64), HitLine>,
    /// Beats the notes and rests of this line were written over.
    pub written_beats: f64,
    pub notes: Vec<NoteEvent>,
    pub loop_amount: usize,
    pub time_signature: (f64, f64), // numerator, denominator
    pub bpm: f64,
    /// Drum steps per bar for `@` beats. None means one step per beat of the
    /// time signature (4 in 4/4, 3 in 3/4, 6 in 6/8).
    pub division: Option<f64>,
    /// Set for synth voices, which play alongside their parent section.
    pub parent: Option<String>,
    /// Swing for this section (overrides the song's).
    pub swing: Option<f64>,
    /// Humanize for this section (overrides the song's).
    pub humanize: Option<f64>,
    /// The instrument an instrument line plays (for messages).
    pub label: Option<String>,
    /// Ramps written in the section (`ramp pad lowpass 400 to 8000`), on its lines.
    pub ramps: Vec<crate::automation::RampSpec>,
}

impl Section {
    pub fn new(name: String, time_signature: (f64, f64), bpm: f64) -> Self {
        Self {
            name,
            instrument_events: HashMap::new(),
            instrument_gains: HashMap::new(),
            instrument_layers: HashMap::new(),
            instrument_lines: HashMap::new(),
            pattern_bars: HashMap::new(),
            hit_lines: HashMap::new(),
            written_beats: 0.0,
            notes: Vec::new(),
            loop_amount: 1,
            time_signature,
            bpm,
            division: None,
            parent: None,
            swing: None,
            humanize: None,
            label: None,
            ramps: Vec::new(),
        }
    }
}

/// A compiled song: tempo, sections, their notes and drum hits, and the
/// instruments they play. [`crate::driver::compile`] makes one (its `song`); render it with
/// [`MusicEngine::render`] or [`MusicEngine::render_with`].
#[derive(Clone)]
pub struct MusicEngine {
    /// The sampled instruments the song declares, by name (so a player can swap a
    /// track to another of them).
    pub instruments: HashMap<String, crate::sampler::SamplerRef>,
    pub bpm: f64,
    pub time_signature: (f64, f64), // numerator, denominator
    /// Default drum steps per bar (None: one per beat of the time signature).
    pub division: Option<f64>,
    pub sections: HashMap<String, Section>,
    /// Section names in definition order.
    pub section_order: Vec<String>,
    pub current_section: Option<String>,
    /// How many times the whole arrangement repeats (`loop N` outside a section).
    pub loop_amount: usize,
    pub play_order: Vec<String>,
    pub samples: HashMap<String, Vec<f32>>,
    pub sample_rates: HashMap<String, u32>,
    /// Recorded drum variations (round robins at three loudnesses), from `drumkit`.
    pub drum_layers: HashMap<String, crate::sampler::DrumLayers>,
    /// Reverb amount, 0 (dry) to 1.
    pub reverb: f32,
    /// A recorded room (`room "..."`) used instead of the generated hall.
    pub room: Option<Arc<crate::reverb::Room>>,
    /// How far the music dips under each kick (0 = not at all, 1 = a lot).
    pub sidechain: f32,
    /// The SNES sound chip on the drums (`snes N` set for the whole song).
    pub snes: f32,
    /// Where the off-beat eighth falls within a beat: 0.5 is straight,
    /// 0.667 is triplet swing.
    pub swing: f64,
    /// How far notes and hits drift from the grid and from their marked loudness,
    /// as a player would: 0 is exact, 1 is a loose live feel.
    pub humanize: f64,
    /// The key each top-level section is written in, when the song declares one
    /// (`key` or `scale`): the one in force where the section starts, or the first
    /// one written inside it. Scores and MIDI files take their key signatures from it.
    pub declared_keys: HashMap<String, Scale>,
    /// Values the game sets while the music plays (`param danger`), in the order declared.
    pub params: Vec<crate::automation::Param>,
    /// Ramps that follow them (`ramp mix lowpass 20000 to 600 with underwater`).
    pub controls: Vec<crate::automation::Control>,
    /// The master bus over the whole mix (`master eq high 8000 2 compress 0.3 limit 3`).
    pub master: crate::master::Master,
    /// What the song does as the game reports what happens (`on hit: stinger thud`).
    pub rules: Option<Arc<crate::rules::RuleSet>>,
}

/// A drum hit's sound: a recorded hit (16-bit, at its own rate) or one already at the
/// render rate (a built-in or `sample` drum).
#[derive(Clone)]
pub enum HitSound {
    Recorded(Arc<Vec<i16>>, u32),
    Rendered(Arc<Vec<f32>>),
}

impl HitSound {
    /// Which recording or rendered sound this is (the same for every hit of it).
    fn identity(&self) -> usize {
        match self {
            HitSound::Recorded(audio, _) => Arc::as_ptr(audio) as usize,
            HitSound::Rendered(audio) => Arc::as_ptr(audio) as usize,
        }
    }

    /// The sound at `sample_rate`.
    fn render(&self, sample_rate: u32) -> Vec<f32> {
        match self {
            HitSound::Recorded(audio, rate) => {
                let mut hit = Vec::new();
                mix_hit(&mut hit, 0, audio, *rate, sample_rate, 1.0);
                hit
            }
            HitSound::Rendered(audio) => audio.to_vec(),
        }
    }
}

/// One sound a song plays (see [`MusicEngine::plan`]). Times are seconds from the start
/// of the arrangement; `track` is the instrument line's name or the drum's.
#[derive(Clone)]
pub enum Played {
    /// A drum hit (already through its line's effects), with what it sends to the
    /// reverb and echo.
    Hit { at: f64, track: String, sound: HitSound, gain: f32, left: f32, right: f32, sends: crate::effects::Sends, layer: u8 },
    /// A note held `held` seconds, skipping `offset` seconds of its attack (legato),
    /// sliding through `glide` (seconds from its start, frequency), swelling from one
    /// gain to another; on a `line` with effects (id, line start) it is mixed with the
    /// line's other notes and put through the effects at the line's end.
    Note {
        at: f64,
        held: f64,
        offset: f64,
        note: NoteEvent,
        glide: Vec<(f64, f64)>,
        swell: Option<(f32, f32)>,
        line: Option<(usize, f64)>,
        left: f32,
        right: f32,
        track: String,
        /// Its intensity layer (`layer N`).
        layer: u8,
    },
    /// The end of a line with effects or ramps: its notes, mixed, go through `effects`,
    /// following the line's ramps (`automation`, by time from `start`).
    Line {
        id: usize,
        start: f64,
        effects: Arc<crate::effects::Effects>,
        left: f32,
        right: f32,
        track: String,
        automation: Option<Arc<crate::automation::Automation>>,
        layer: u8,
    },
}

impl Played {
    /// What it sends to the reverb and the echo.
    pub fn sends(&self) -> crate::effects::Sends {
        match self {
            Played::Hit { sends, .. } => *sends,
            Played::Note { note, .. } => note.effects.sends(),
            Played::Line { effects, .. } => effects.sends(),
        }
    }
}

/// A drum line's own settings: `snare volume 0.7 pan 0.2 crush 0.4 reverb 0.5 "..."`.
#[derive(Debug, Clone, PartialEq)]
pub struct HitLine {
    pub volume: f32,
    /// None: where the drum usually sits.
    pub pan: Option<f32>,
    pub effects: Arc<crate::effects::Effects>,
    /// The line sets its own `snes` (in its chain, or `snes 0` for none): the song-wide chip
    /// leaves it alone.
    pub own_snes: bool,
}

impl Default for HitLine {
    fn default() -> Self {
        HitLine { volume: 1.0, pan: None, effects: Default::default(), own_snes: false }
    }
}

/// Where a song's sends go: one hall (or recorded room) and one echo, each fed by what
/// every line sends it.
#[derive(Debug, Clone, Copy)]
pub struct Routing {
    /// The hall's (or room's) amount, 0 for none.
    pub hall: f32,
    /// What a line without its own `reverb` sends.
    pub default: f32,
    /// Some line sends its own amount. If not, the hall runs over the whole mix, as it
    /// always has.
    pub custom: bool,
    /// The echo's length (one beat at the song's opening tempo), when a line uses `delay`.
    pub echo_beat: Option<f64>,
}

impl Routing {
    /// How much of a line to put on the hall's bus (the hall then plays it at its own level).
    pub fn reverb_gain(&self, sends: crate::effects::Sends) -> f32 {
        if self.hall > 0.0 {
            sends.reverb.unwrap_or(self.default) / self.hall
        } else {
            0.0
        }
    }
}

/// What a song plays, in order, and where its kicks fall (for ducking).
pub struct Plan {
    pub played: Vec<Played>,
    pub kicks: Vec<f64>,
    pub timeline: Vec<TimelineEntry>,
    /// Length of the arrangement.
    pub seconds: f64,
}

#[derive(Debug, Clone)]
pub struct TimelineEntry {
    pub section: String,
    pub start: f64,
    pub end: f64,
    pub bpm: f64,
    pub bars: usize,
    pub loops: usize,
}

/// A song rendered to audio: the stereo mix (and/or a mono one), its sample
/// rate, and when each section plays. Save it with [`write_wav`].
pub struct RenderedSong {
    /// The mix in mono. Empty for a stereo render: use [`RenderedSong::mono`].
    pub samples: Vec<f32>,
    /// The stereo mix (empty when rendered without `stereo`).
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub sample_rate: u32,
    pub timeline: Vec<TimelineEntry>,
    /// Length of the arrangement itself, without the release/reverb tail.
    pub arrangement_seconds: f64,
    /// The mix's peak before it was brought to its level (by normalising, or by the master bus).
    pub peak_before_normalize: f32,
    /// The drum-bus compressor's threshold and make-up gain (for the real-time player).
    pub drum_bus: (f32, f32),
    /// What the song's `master` line did, if it has one and the render is a finished mix.
    pub master: Option<crate::master::MasterReport>,
}

impl RenderedSong {
    /// 2 when the song has a stereo mix, else 1 (as [`write_wav`] writes it).
    pub fn channels(&self) -> u16 {
        if !self.left.is_empty() && self.left.len() == self.right.len() {
            2
        } else {
            1
        }
    }

    pub fn duration_seconds(&self) -> f64 {
        self.samples.len().max(self.left.len()) as f64 / self.sample_rate as f64
    }

    /// The mix in mono (left and right averaged for a stereo render).
    pub fn mono(&self) -> Vec<f32> {
        if !self.samples.is_empty() || self.left.is_empty() {
            return self.samples.clone();
        }
        self.left.iter().zip(self.right.iter()).map(|(l, r)| 0.5 * (l + r)).collect()
    }
}

/// How to render: see [`MusicEngine::render_with`].
/// The render's profiling clock (`SALT_PROFILE`). A browser build has no clock here, so it times nothing.
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant as Clock;
#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy)]
struct Clock;
#[cfg(target_arch = "wasm32")]
impl Clock {
    fn now() -> Clock {
        Clock
    }
    fn elapsed(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }
}

#[derive(Debug, Clone)]
pub struct RenderOptions {
    /// Fold the tail back onto the start, for a seamless loop.
    pub seamless_loop: bool,
    /// Scale the result to a standard peak level.
    pub normalize: bool,
    /// Sections to render, in order (None: the song's `play` order).
    pub sections: Option<Vec<String>>,
    /// Only the parts in this intensity layer, as they are (None: every part, mixed as the
    /// song's parameters have it where they start: `param` and `ramp ... with`).
    pub layer: Option<u8>,
    /// Keep the stereo mix as well as the mono one.
    pub stereo: bool,
}

impl Default for RenderOptions {
    fn default() -> Self {
        RenderOptions { seamless_loop: false, normalize: true, sections: None, layer: None, stereo: true }
    }
}

/// When a section's bars fall.
#[derive(Debug, Clone, Copy)]
pub struct SectionTiming {
    pub bpm: f64,
    pub beats_per_bar: f64,
    pub bar_seconds: f64,
    pub bars: usize,
    /// `loop N` inside the section: how many times it repeats when played.
    pub loops: usize,
}

impl SectionTiming {
    /// Seconds the section lasts (all its repeats).
    pub fn seconds(&self) -> f64 {
        self.bar_seconds * (self.bars * self.loops.max(1)) as f64
    }
}

pub(crate) struct GroupLayout<'a> {
    pub(crate) members: Vec<&'a Section>,
    pub(crate) bpm: f64,
    pub(crate) beats_per_bar: f64,
    swing: f64,
    humanize: f64,
    pub(crate) bar_seconds: f64,
    pub(crate) bars: usize,
    pub(crate) loops: usize,
}

impl MusicEngine {
    pub fn new() -> Self {
        Self {
            instruments: HashMap::new(),
            snes: 0.0,
            bpm: 120.0,
            time_signature: (4.0, 4.0),
            division: None,
            sections: HashMap::new(),
            section_order: Vec::new(),
            current_section: None,
            loop_amount: 1,
            play_order: Vec::new(),
            samples: HashMap::new(),
            sample_rates: HashMap::new(),
            drum_layers: HashMap::new(),
            reverb: 0.0,
            room: None,
            sidechain: 0.0,
            swing: 0.5,
            humanize: 0.0,
            declared_keys: HashMap::new(),
            params: Vec::new(),
            controls: Vec::new(),
            master: crate::master::Master::default(),
            rules: None,
        }
    }

    /// Memory held by the sampled instruments and drum kits this song uses:
    /// (source, zones, bytes), largest first.
    pub fn sample_memory(&self) -> Vec<(String, usize, usize)> {
        let mut seen: Vec<*const crate::sampler::Sampler> = Vec::new();
        let mut out = Vec::new();
        for section in self.sections.values() {
            for note in &section.notes {
                if let Some(s) = &note.sampler {
                    let ptr = std::sync::Arc::as_ptr(&s.0);
                    if !seen.contains(&ptr) {
                        seen.push(ptr);
                        out.push((s.0.source.display().to_string(), s.0.zones.len(), s.0.memory_bytes()));
                    }
                }
            }
        }
        let kit: usize = self
            .drum_layers
            .values()
            .flat_map(|l| l.soft.iter().chain(&l.normal).chain(&l.hard))
            .map(|(a, _)| (Arc::as_ptr(a) as usize, a.len() * 2))
            .collect::<HashMap<usize, usize>>()
            .values()
            .sum();
        if kit > 0 {
            out.push(("drum kit".to_string(), self.drum_layers.len(), kit));
        }
        out.sort_by_key(|o| std::cmp::Reverse(o.2));
        out
    }

    /// Humanize for the current section, or the whole song outside sections.
    pub fn set_humanize(&mut self, amount: f64) {
        let amount = amount.clamp(0.0, 1.0);
        match self.current_mut() {
            Some(section) => section.humanize = Some(amount),
            None => self.humanize = amount,
        }
    }

    /// Swing for the current section, or the whole song outside sections.
    pub fn set_swing(&mut self, swing: f64) {
        match self.current_mut() {
            Some(section) => section.swing = Some(swing),
            None => self.swing = swing,
        }
    }

    pub fn set_bpm(&mut self, bpm: f64) {
        self.bpm = bpm;
    }

    pub fn set_time_signature(&mut self, numerator: f64, denominator: f64) {
        self.time_signature = (numerator, denominator);
    }

    pub fn set_loop_amount(&mut self, amount: f64) {
        self.loop_amount = amount as usize;
    }

    fn current_mut(&mut self) -> Option<&mut Section> {
        let name = self.current_section.as_ref()?;
        self.sections.get_mut(name)
    }

    pub fn set_current_section_loop(&mut self, amount: f64) {
        if let Some(section) = self.current_mut() {
            section.loop_amount = amount as usize;
        }
    }

    pub fn set_current_section_time_signature(&mut self, numerator: f64, denominator: f64) {
        if let Some(section) = self.current_mut() {
            section.time_signature = (numerator, denominator);
        }
    }

    pub fn set_current_section_bpm(&mut self, bpm: f64) {
        if let Some(section) = self.current_mut() {
            section.bpm = bpm;
        }
    }

    pub fn set_division(&mut self, division: f64) {
        self.division = Some(division);
    }

    pub fn set_current_section_division(&mut self, division: f64) {
        if let Some(section) = self.current_mut() {
            section.division = Some(division);
        }
    }

    pub fn add_section(&mut self, name: String) {
        let mut section = Section::new(name.clone(), self.time_signature, self.bpm);
        section.division = self.division;
        if self.sections.insert(name.clone(), section).is_none() {
            self.section_order.push(name.clone());
        }
        self.current_section = Some(name);
    }

    /// A synth voice that plays alongside `parent`.
    pub fn add_child_section(&mut self, name: String, parent: &str) {
        self.add_section(name.clone());
        if let Some(section) = self.sections.get_mut(&name) {
            section.parent = Some(parent.to_string());
        }
    }

    pub fn end_section(&mut self) {
        self.current_section = None;
    }

    pub fn add_instrument_event(&mut self, instrument: &str, beat: f64) {
        self.add_hit(instrument, beat, None, 1.0);
    }

    /// A drum hit. `division` is steps per bar; None uses the section's.
    pub fn add_hit(&mut self, instrument: &str, beat: f64, division: Option<f64>, gain: f32) {
        self.add_hit_in_layer(instrument, beat, division, gain, 0, 0);
    }

    /// A drum hit written on source `line` (hits of one line repeat together).
    pub fn add_hit_in_layer(&mut self, instrument: &str, beat: f64, division: Option<f64>, gain: f32, layer: u8, line: u64) {
        if let Some(section) = self.current_mut() {
            let division = division.or(section.division).unwrap_or(section.time_signature.0);
            section.instrument_events.entry(instrument.to_string()).or_default().push((beat, division));
            section.instrument_gains.entry(instrument.to_string()).or_default().push(gain);
            section.instrument_layers.entry(instrument.to_string()).or_default().push(layer);
            section.instrument_lines.entry(instrument.to_string()).or_default().push(line);
        }
    }

    /// The settings of the drum line on source `line` (its volume, pan and effects).
    pub fn set_hit_line(&mut self, instrument: &str, line: u64, settings: &HitLine) {
        if let Some(section) = self.current_mut() {
            section.hit_lines.entry((instrument.to_string(), line)).or_insert_with(|| settings.clone());
        }
    }

    /// A drum pattern on source `line` was written over `bars` bars.
    pub fn set_pattern_bars(&mut self, instrument: &str, line: u64, bars: usize) {
        if let Some(section) = self.current_mut() {
            let entry = section.pattern_bars.entry((instrument.to_string(), line)).or_default();
            *entry = (*entry).max(bars);
        }
    }

    /// The current line has been written up to `beats` (notes and rests).
    pub fn extend_written(&mut self, beats: f64) {
        if let Some(section) = self.current_mut() {
            section.written_beats = section.written_beats.max(beats);
        }
    }

    pub fn add_note(&mut self, note: NoteEvent) {
        if let Some(section) = self.current_mut() {
            section.notes.push(note);
        }
    }

    pub fn play_section(&mut self, section_name: &str) {
        if let Some(section) = self.sections.get(section_name) {
            self.play_order.push(section.name.to_string());
        }
    }

    pub fn set_sample(&mut self, name: &str, sample_data: Vec<f32>) {
        self.set_sample_with_rate(name, sample_data, DEFAULT_SAMPLE_RATE);
    }

    pub fn set_sample_with_rate(&mut self, name: &str, sample_data: Vec<f32>, rate: u32) {
        self.samples.insert(name.to_string(), sample_data);
        self.sample_rates.insert(name.to_string(), rate);
    }

    pub fn get_sample(&self, name: &str) -> Option<&Vec<f32>> {
        self.samples.get(name)
    }

    // ---- arrangement ------------------------------------------------------

    /// The sections that will be played, in order. Without a `play`
    /// statement every section plays once, in the order it was written.
    pub fn arrangement(&self) -> Vec<String> {
        let base = self.arrangement_once();
        let mut out = Vec::new();
        for _ in 0..self.loop_amount.max(1) {
            out.extend(base.iter().cloned());
        }
        out
    }

    /// One pass of the arrangement (without the song's `loop`).
    pub(crate) fn arrangement_once(&self) -> Vec<String> {
        if !self.play_order.is_empty() {
            self.play_order.clone()
        } else {
            self.section_order.iter().filter(|name| self.sections.get(*name).is_some_and(|s| s.parent.is_none())).cloned().collect()
        }
    }

    fn layout(&self, name: &str) -> Option<GroupLayout<'_>> {
        let children: Vec<&Section> =
            self.section_order.iter().filter_map(|c| self.sections.get(c)).filter(|c| c.parent.as_deref() == Some(name)).collect();
        self.layout_with(name, &children)
    }

    /// The layout of each of `names`, each worked out once, with one pass over the
    /// song to find every section's lines (for work that visits the whole arrangement).
    pub(crate) fn layouts<'a, 'b>(&'a self, names: &'b [String]) -> HashMap<&'b str, GroupLayout<'a>> {
        let mut children: HashMap<&str, Vec<&Section>> = HashMap::new();
        for child_name in &self.section_order {
            if let Some(child) = self.sections.get(child_name) {
                if let Some(parent) = child.parent.as_deref() {
                    children.entry(parent).or_default().push(child);
                }
            }
        }
        let mut layouts = HashMap::new();
        for name in names {
            if !layouts.contains_key(name.as_str()) {
                let lines = children.get(name.as_str()).map_or(&[][..], |c| c.as_slice());
                if let Some(layout) = self.layout_with(name, lines) {
                    layouts.insert(name.as_str(), layout);
                }
            }
        }
        layouts
    }

    /// A section's layout, given its instrument lines in the order they were written.
    fn layout_with<'a>(&'a self, name: &str, children: &[&'a Section]) -> Option<GroupLayout<'a>> {
        let parent = self.sections.get(name)?;
        let mut members = vec![parent];
        members.extend_from_slice(children);

        let bpm = if parent.bpm > 0.0 { parent.bpm } else { 120.0 };
        let beats_per_bar = quarters_per_bar(parent.time_signature);
        let beat_seconds = 60.0 / bpm;
        let bar_seconds = beats_per_bar * beat_seconds;

        let mut bars = 1usize;
        for member in &members {
            bars = bars.max(drum_pattern_bars(member));
            let written = member.notes.iter().map(|n| n.start + n.duration).fold(member.written_beats, f64::max);
            bars = bars.max((written / beats_per_bar - 1e-9).ceil().max(1.0) as usize);
        }

        Some(GroupLayout {
            members,
            bpm,
            beats_per_bar,
            swing: parent.swing.unwrap_or(self.swing),
            humanize: parent.humanize.unwrap_or(self.humanize),
            bar_seconds,
            bars,
            loops: parent.loop_amount.max(1),
        })
    }

    /// A played section with its instrument lines, and its length in beats
    /// (quarter notes) for one pass.
    pub fn group(&self, name: &str) -> Option<(Vec<&Section>, f64)> {
        let layout = self.layout(name)?;
        let beats = layout.bars as f64 * layout.beats_per_bar;
        Some((layout.members, beats))
    }

    /// Length of the arrangement in seconds (without release tails).
    pub fn duration_seconds(&self) -> f64 {
        // Each section's length once, summed in play order (as the arrangement plays).
        let once = self.arrangement_once();
        let layouts = self.layouts(&once);
        let seconds = |name: &String| layouts.get(name.as_str()).map(|l| l.bar_seconds * l.bars as f64 * l.loops as f64);
        (0..self.loop_amount.max(1)).flat_map(|_| once.iter()).filter_map(seconds).sum()
    }

    // ---- rendering --------------------------------------------------------

    /// Render the song in stereo (see [`RenderOptions`] for the other choices),
    /// normalised to a standard peak. With `seamless_loop`, the output is
    /// exactly as long as the arrangement and every tail (note releases,
    /// cymbal decays, reverb) wraps around to the start, so the file loops
    /// without a click or a gap: ideal for game background music.
    pub fn render(&self, sample_rate: u32, seamless_loop: bool) -> RenderedSong {
        self.render_with(sample_rate, &RenderOptions { seamless_loop, ..RenderOptions::default() })
    }

    /// A section and its instrument lines.
    pub fn section_members(&self, name: &str) -> Vec<&Section> {
        self.layout(name).map(|l| l.members).unwrap_or_default()
    }

    /// The song's space: its recorded room if it has one, else the generated hall. Fed
    /// by `send` (what the lines send it), or by the whole mix when that is None.
    fn add_space(&self, send: Option<&[f32]>, left: &mut [f32], right: &mut [f32], amount: f32, sample_rate: u32) {
        match (&self.room, send) {
            (Some(room), None) => crate::reverb::room_reverb(left, right, amount, room, sample_rate),
            (None, None) => crate::reverb::hall(left, right, amount, sample_rate),
            (Some(room), Some(send)) => crate::reverb::room_from(send, left, right, amount, room, sample_rate),
            (None, Some(send)) => crate::reverb::hall_from(send, left, right, amount, sample_rate),
        }
    }

    /// What a line without its own `reverb` sends to the hall: the song's `reverb`
    /// (a `room` with no amount gets a natural 0.4).
    pub fn default_reverb(&self) -> f32 {
        if self.reverb > 0.0 {
            self.reverb
        } else if self.room.is_some() {
            0.4
        } else {
            0.0
        }
    }

    /// Where the song's sends go (see [`Routing`]). The whole song decides it, so a part
    /// rendered alone (a game's stem) uses the same hall and echo as the full mix.
    pub fn routing(&self) -> Routing {
        let default = self.default_reverb();
        let mut hall = default;
        let (mut custom, mut echo) = (false, false);
        let lines = self.sections.values().flat_map(|section| {
            section.notes.iter().map(|n| n.effects.sends()).chain(section.hit_lines.values().map(|h| h.effects.sends()))
        });
        // Ramps send too: a reverb ramp sends its own amounts, up to the most it reaches.
        let ramped = self.sections.values().flat_map(|section| &section.ramps).filter_map(|ramp| match ramp.setting {
            Setting::Reverb => Some(crate::effects::Sends { reverb: Some(ramp.from.max(ramp.to)), delay: 0.0 }),
            Setting::Delay => Some(crate::effects::Sends { reverb: None, delay: ramp.from.max(ramp.to) }),
            _ => None,
        });
        let ramps_own = self.sections.values().any(|section| section.ramps.iter().any(|r| r.setting == Setting::Reverb));
        for sends in lines.chain(ramped) {
            if let Some(r) = sends.reverb {
                custom |= r != default;
                // With no song-wide reverb, the hall is as big as the most any line sends.
                if default <= 0.0 {
                    hall = hall.max(r);
                }
            }
            echo |= sends.delay > 0.0;
        }
        // A line whose reverb moves sends its own amount, even where it matches the song's.
        custom |= ramps_own;
        // The echo keeps the tempo the song opens with.
        let bpm = self.arrangement().first().and_then(|name| self.layout(name)).map_or(self.bpm, |l| l.bpm);
        Routing { hall, default, custom: custom && hall > 0.0, echo_beat: echo.then(|| 60.0 / bpm.max(1.0)) }
    }

    /// Ramps whose bars reach past the end of their section.
    pub(crate) fn ramp_problems(&self) -> Vec<crate::error::Error> {
        let mut problems = Vec::new();
        for name in &self.section_order {
            let Some(section) = self.sections.get(name).filter(|s| s.parent.is_none() && !s.ramps.is_empty()) else { continue };
            let Some(layout) = self.layout(name) else { continue };
            for ramp in &section.ramps {
                let Some((first, last)) = ramp.bars.filter(|(_, last)| *last > layout.bars as f64) else { continue };
                let bars = if last - first > 1.0 { format!("bars {}-{}", first + 1.0, last) } else { format!("bar {}", last) };
                let fit = if layout.bars > 1 { format!("bars 1-{}", layout.bars) } else { "bar 1".to_string() };
                problems.push(
                    crate::error::Error::new(
                        ramp.line as usize,
                        format!(
                            "The ramp's {} reach past the end of section '{}', which is {} bar{} long",
                            bars,
                            name,
                            layout.bars,
                            if layout.bars == 1 { "" } else { "s" }
                        ),
                    )
                    .with_suggestion(format!("Keep it within {}, or leave out 'bars' to ramp over the whole section", fit)),
                );
            }
        }
        problems
    }

    /// Timing of a section as it plays (with its instrument lines).
    pub fn section_timing(&self, name: &str) -> Option<SectionTiming> {
        let layout = self.layout(name)?;
        Some(SectionTiming {
            bpm: layout.bpm,
            beats_per_bar: layout.beats_per_bar,
            bar_seconds: layout.bar_seconds,
            bars: layout.bars,
            loops: layout.loops,
        })
    }

    /// The intensity layers a section's parts use, lowest first (always includes 0).
    pub fn section_layers(&self, name: &str) -> Vec<u8> {
        let mut layers = vec![0u8];
        if let Some(layout) = self.layout(name) {
            for member in &layout.members {
                layers.extend(member.notes.iter().map(|n| n.layer));
                layers.extend(member.instrument_layers.values().flatten().copied());
            }
        }
        layers.sort();
        layers.dedup();
        layers
    }

    /// Render with options: a chosen list of sections, one intensity layer, and
    /// with or without the final level normalisation.
    /// Everything the song plays, in order: every drum hit and every note with its time,
    /// feel (swing, humanize, legato), loudness, place in the stereo field and line. The
    /// offline render mixes this; the real-time engine (`realtime`) schedules it.
    pub fn plan(&self, sample_rate: u32, options: &RenderOptions) -> Plan {
        let wants = |layer: u8| options.layer.is_none_or(|l| l == layer);
        let mut played: Vec<Played> = Vec::new();
        let mut kicks: Vec<f64> = Vec::new();
        let mut hit_counter: HashMap<(String, usize), usize> = HashMap::new();
        let mut timeline = Vec::new();
        let mut drum_cache: HashMap<String, (Option<Arc<Vec<f32>>>, Option<Arc<Vec<f32>>>)> = HashMap::new();
        let mut snes_hits: HashMap<usize, Arc<Vec<f32>>> = HashMap::new();
        // Drum hits through their line's chain: by sound, line and the ramped effects' values.
        let mut chained_hits: HashMap<(usize, usize, [u32; 4]), Arc<Vec<f32>>> = HashMap::new();
        let mut lines = 0usize;
        let mut t = 0.0;

        let arrangement = options.sections.clone().unwrap_or_else(|| self.arrangement());
        let layouts = self.layouts(&arrangement);
        for name in &arrangement {
            let layout = match layouts.get(name.as_str()) {
                Some(l) => l,
                None => continue,
            };
            let beat_seconds = 60.0 / layout.bpm;
            let iteration = layout.bar_seconds * layout.bars as f64;

            for loop_index in 0..layout.loops {
                let iteration_start = t + loop_index as f64 * iteration;
                for member in &layout.members {
                    // Drums: the pattern repeats every `pattern_bars` bars.
                    // Positions are in quarter-note beats so swing can bend them.
                    let section_beats = layout.bars as f64 * layout.beats_per_bar;
                    let mut instruments: Vec<&String> = member.instrument_events.keys().collect();
                    instruments.sort();
                    for instrument in instruments {
                        // The drum's sound, and the same through the song-wide chip.
                        let (dry, sound) = drum_cache
                            .entry(instrument.clone())
                            .or_insert_with(|| {
                                let dry = self.instrument_sound(instrument, sample_rate).map(Arc::new);
                                let chipped = match &dry {
                                    Some(hit) if self.snes > 0.0 => Some(Arc::new(crate::snes::process(hit, sample_rate, self.snes))),
                                    _ => dry.clone(),
                                };
                                (dry, chipped)
                            })
                            .clone();
                        let layers = self.drum_layers.get(instrument.as_str());
                        if sound.is_none() && layers.is_none() {
                            continue;
                        }
                        let gains = member.instrument_gains.get(instrument);
                        let hit_layers = member.instrument_layers.get(instrument);
                        // The drum line's own settings (volume, pan, effects), if it has any.
                        let source_lines = member.instrument_lines.get(instrument);
                        let line_settings = |k: usize| {
                            if member.hit_lines.is_empty() {
                                return None;
                            }
                            let line = *source_lines?.get(k)?;
                            member.hit_lines.get(&(instrument.clone(), line))
                        };
                        let periods = drum_hit_bars(member, instrument);
                        // The drum's ramps in this section: read at each hit.
                        let moving =
                            crate::automation::Automation::of(&layout.members[0].ramps, instrument, layout.bar_seconds, layout.bars);
                        for (k, &(beat, division)) in member.instrument_events[instrument].iter().enumerate() {
                            let pattern_beats = periods[k] as f64 * layout.beats_per_bar;
                            let gain = gains.and_then(|g| g.get(k)).copied().unwrap_or(1.0);
                            let hit_layer = hit_layers.and_then(|l| l.get(k)).copied().unwrap_or(0);
                            let audible = wants(hit_layer);
                            // A stem ducks under the kicks of its own and lower layers.
                            let ducks = options.layer.is_none_or(|l| hit_layer <= l);
                            let offset = (beat - 1.0) * layout.beats_per_bar / division.max(1.0);
                            let mut repeat_start = 0.0;
                            while repeat_start + offset < section_beats - 1e-9 {
                                let position = swing_in_bar(repeat_start + offset, layout.swing, layout.beats_per_bar);
                                let mut at = iteration_start + position * beat_seconds;
                                let mut feel = 1.0f32;
                                if layout.humanize > 0.0 {
                                    // A drummer drifts a few milliseconds and never hits twice the same.
                                    let seed = seed_of(&[
                                        name.as_bytes(),
                                        instrument.as_bytes(),
                                        &(loop_index as u64).to_le_bytes(),
                                        &k.to_le_bytes(),
                                        &repeat_start.to_bits().to_le_bytes(),
                                    ]);
                                    at = (at + layout.humanize * 0.006 * jitter(seed)).max(0.0);
                                    feel = (1.0 + layout.humanize * 0.12 * jitter(seed ^ 0x5555)) as f32;
                                }
                                // Recorded kits: an accent is a harder hit and a ghost a softer
                                // one, cycling through the recorded variations (no "machine gun").
                                let chosen = layers.and_then(|l| pick_drum_layer(l, gain, instrument, &mut hit_counter));
                                let settings = line_settings(k);
                                let seconds = position * beat_seconds;
                                let ramped = |setting| moving.as_ref().and_then(|a| a.at(setting, seconds));
                                let pan = ramped(Setting::Pan).or(settings.and_then(|s| s.pan)).unwrap_or_else(|| drum_pan(instrument));
                                let (gl, gr) = pan_gains(pan);
                                // A line with its own `snes` is not put through the song's chip.
                                let own_snes = settings.is_some_and(|s| s.own_snes);
                                let sound = if own_snes { &dry } else { &sound };
                                let hit = match (chosen, sound) {
                                    _ if !audible => None,
                                    (Some((audio, rate, layer_gain)), _) if self.snes > 0.0 && !own_snes => {
                                        // Through the SNES chip once per recorded hit, then reused.
                                        let key = Arc::as_ptr(&audio) as usize;
                                        let chip = snes_hits
                                            .entry(key)
                                            .or_insert_with(|| {
                                                let mut hit = Vec::new();
                                                mix_hit(&mut hit, 0, &audio, rate, sample_rate, 1.0);
                                                Arc::new(crate::snes::process(&hit, sample_rate, self.snes))
                                            })
                                            .clone();
                                        Some((HitSound::Rendered(chip), layer_gain * feel))
                                    }
                                    (Some((audio, rate, layer_gain)), _) => Some((HitSound::Recorded(audio, rate), layer_gain * feel)),
                                    (None, Some(sound)) => Some((HitSound::Rendered(sound.clone()), gain * feel)),
                                    (None, None) => None,
                                };
                                if let Some((sound, hit_gain)) = hit {
                                    // The line's effects (as its ramps have them at this hit), once
                                    // per recorded sound and chain, and reused.
                                    let written: &[crate::effects::Effect] = settings.map_or(&[], |s| &s.effects.chain);
                                    let chain = match &moving {
                                        Some(a) => std::borrow::Cow::Owned(crate::effects::chain_at(written, a, seconds, false)),
                                        None => std::borrow::Cow::Borrowed(written),
                                    };
                                    let sound = if chain.is_empty() {
                                        sound
                                    } else {
                                        let ramp_values = [Setting::LowPass, Setting::HighPass, Setting::Drive, Setting::Crush]
                                            .map(|setting| ramped(setting).map_or(u32::MAX, f32::to_bits));
                                        let line = settings.map_or(0, |s| Arc::as_ptr(&s.effects) as usize);
                                        let key = (sound.identity(), line, ramp_values);
                                        let done = chained_hits.entry(key).or_insert_with(|| {
                                            let mut hit = sound.render(sample_rate);
                                            crate::effects::apply_chain(&mut hit, &chain, sample_rate);
                                            Arc::new(hit)
                                        });
                                        HitSound::Rendered(done.clone())
                                    };
                                    let mut sends = settings.map(|s| s.effects.sends()).unwrap_or_default();
                                    if let Some(reverb) = ramped(Setting::Reverb) {
                                        sends.reverb = Some(reverb);
                                    }
                                    if let Some(delay) = ramped(Setting::Delay) {
                                        sends.delay = delay;
                                    }
                                    let volume = ramped(Setting::Volume).unwrap_or_else(|| settings.map_or(1.0, |s| s.volume));
                                    played.push(Played::Hit {
                                        at,
                                        track: instrument.clone(),
                                        sound,
                                        gain: hit_gain * volume,
                                        left: gl,
                                        right: gr,
                                        sends,
                                        layer: hit_layer,
                                    });
                                }
                                if instrument == "kick" && ducks {
                                    kicks.push(at);
                                }
                                repeat_start += pattern_beats;
                            }
                        }
                    }
                    // Notes. A line with effects (`drive`, `crush`, `lowpass`...) is mixed on its
                    // own first, then put through them as a whole (chords distort together, as
                    // on a guitar).
                    let track = member.label.clone().unwrap_or_else(|| "notes".to_string());
                    let moving = match member.label {
                        Some(_) => crate::automation::Automation::of(&layout.members[0].ramps, &track, layout.bar_seconds, layout.bars)
                            .map(Arc::new),
                        None => None,
                    };
                    let effects = member.notes.iter().find(|n| !n.effects.chain.is_empty()).map(|n| n.effects.clone());
                    // A line with ramps is mixed on its own too, and its ramped effects join its chain.
                    let effects = match (&moving, member.notes.first()) {
                        (Some(a), Some(first)) => {
                            let base = effects.unwrap_or_else(|| first.effects.clone());
                            let chain = crate::effects::chain_at(&base.chain, a, 0.0, true);
                            Some(Arc::new(crate::effects::Effects { chain, ..(*base).clone() }))
                        }
                        _ => effects,
                    };
                    let ramped_volume = moving.as_ref().is_some_and(|a| a.get(Setting::Volume).is_some());
                    let line = effects.is_some().then(|| {
                        lines += 1;
                        (lines, iteration_start)
                    });
                    let (legato_in, legato_out) = legato_links(&member.notes);
                    for (index, note) in member.notes.iter().enumerate() {
                        if !wants(note.layer) {
                            continue;
                        }
                        let start = swing_in_bar(note.start, layout.swing, layout.beats_per_bar);
                        let end = swing_in_bar(note.start + note.duration, layout.swing, layout.beats_per_bar);
                        let mut at = iteration_start + start * beat_seconds;
                        let mut held = (end - start) * beat_seconds;
                        let mut note = note.clone();
                        // A ramped volume replaces the line's (a part muted to measure the others stays muted).
                        if ramped_volume && note.volume > 0.0 {
                            note.volume = 1.0;
                        }
                        if layout.humanize > 0.0 {
                            // Players land a little early or late and vary their touch;
                            // chord tones spread slightly instead of striking as one.
                            let seed = seed_of(&[member.name.as_bytes(), &(loop_index as u64).to_le_bytes(), &index.to_le_bytes()]);
                            at = (at + layout.humanize * 0.012 * jitter(seed)).max(0.0);
                            let factor = (1.0 + layout.humanize * 0.08 * jitter(seed ^ 0xaaaa)) as f32;
                            note.velocity *= factor;
                            note.velocity_end *= factor;
                        }
                        // Legato: the note before overlaps a little and lets go quickly;
                        // this one skips its attack and fades in, so the line connects.
                        let mut offset = 0.0;
                        if legato_in[index] {
                            note.attack = Some(note.attack.unwrap_or(0.07));
                            offset = LEGATO_SKIP;
                        }
                        if legato_out[index] {
                            note.release = Some(note.release.unwrap_or(0.2).min(0.2));
                            held += LEGATO_OVERLAP;
                        }
                        // Slide points in seconds from the note's start (swing applies).
                        let glide: Vec<(f64, f64)> = note
                            .glide
                            .iter()
                            .map(|(beats, f)| {
                                ((swing_in_bar(note.start + beats, layout.swing, layout.beats_per_bar) - start) * beat_seconds, *f)
                            })
                            .collect();
                        let swell = ((note.velocity_end - note.velocity).abs() > 0.5).then(|| {
                            // A swell or fade across the note (a hairpin over a long note).
                            let layered = note.sampler.as_ref().is_some_and(|s| s.0.has_layers());
                            (velocity_gain(note.velocity, layered), velocity_gain(note.velocity_end, layered))
                        });
                        let (left, right) = pan_gains(note.pan.unwrap_or_else(|| auto_pan(&note, member.label.as_deref())));
                        let layer = note.layer;
                        played.push(Played::Note { at, held, offset, note, glide, swell, line, left, right, track: track.clone(), layer });
                    }
                    if let (Some((id, start)), Some(effects)) = (line, effects) {
                        let first = &member.notes[0];
                        let (left, right) = pan_gains(first.pan.unwrap_or_else(|| auto_pan(first, member.label.as_deref())));
                        let layer = first.layer;
                        played.push(Played::Line {
                            id,
                            start,
                            effects,
                            left,
                            right,
                            track: track.clone(),
                            automation: moving.clone(),
                            layer,
                        });
                    }
                }
            }

            let length = iteration * layout.loops as f64;
            timeline.push(TimelineEntry {
                section: name.clone(),
                start: t,
                end: t + length,
                bpm: layout.bpm,
                bars: layout.bars,
                loops: layout.loops,
            });
            t += length;
        }
        Plan { played, kicks, timeline, seconds: t }
    }

    pub fn render_with(&self, sample_rate: u32, options: &RenderOptions) -> RenderedSong {
        let seamless_loop = options.seamless_loop;
        let sr = sample_rate as f64;
        let profiling = profiling();
        let clock = Clock::now();
        let mut drum_time = std::time::Duration::ZERO;
        let mut note_time = std::time::Duration::ZERO;
        // Drums and everything else are mixed apart, so the drums can be
        // compressed together and the music can duck under the kick.
        // Left and right: `drums` and `music` are the left channels.
        let mut drums: Vec<f32> = Vec::new();
        let mut music: Vec<f32> = Vec::new();
        let mut drums_r: Vec<f32> = Vec::new();
        let mut music_r: Vec<f32> = Vec::new();
        let Plan { played, kicks: kick_times, timeline, seconds: t } = self.plan(sample_rate, options);
        // The mix the song's parameters make where they start (a single layer plays as it is).
        let mix = match options.layer {
            None => crate::automation::ParamValues::default().mix(&self.controls, &self.params),
            Some(_) => crate::automation::MixState::default(),
        };
        let layer_gain = |layer: &u8| mix.layers[(*layer as usize).min(9)];
        let note_count = played.iter().filter(|p| matches!(p, Played::Note { .. })).count();
        let routing = self.routing();
        // What the lines send to the hall and the echo (mono; the drums and the music
        // apart, so each can follow its bus's compressor or duck). Empty when unused.
        let (mut drums_hall, mut music_hall, mut drums_echo, mut music_echo): (Vec<f32>, Vec<f32>, Vec<f32>, Vec<f32>) = Default::default();
        let send = |item: &Played, hall: &mut Vec<f32>, echo: &mut Vec<f32>, index: usize, audio: &[f32], gain: f32| {
            let sends = item.sends();
            let reverb = if routing.custom { routing.reverb_gain(sends) } else { 0.0 };
            if reverb > 0.0 {
                mix_into(hall, index, audio, gain * reverb);
            }
            if sends.delay > 0.0 && routing.echo_beat.is_some() {
                mix_into(echo, index, audio, gain * sends.delay);
            }
        };
        let mut line_buffers: HashMap<usize, Vec<f32>> = HashMap::new();
        let chip = std::sync::Mutex::new(crate::snes::Cache::default());
        // The voices of the next few notes, made side by side: played[ahead_from..]'s.
        // Everything is still mixed in order, so the sums are the same as one at a time.
        let (mut ahead, mut ahead_from): (Vec<Option<Arc<Vec<f32>>>>, usize) = (Vec::new(), 0);
        for (position, item) in played.iter().enumerate() {
            if position >= ahead_from + ahead.len() {
                let note_clock = Clock::now();
                ahead = voices_ahead(&played[position..], sample_rate, &chip);
                ahead_from = position;
                note_time += note_clock.elapsed();
            }
            match item {
                Played::Hit { at, sound, gain, left, right, layer, .. } => {
                    let gain = &(gain * layer_gain(layer));
                    let drum_clock = Clock::now();
                    let index = (at * sr).round() as usize;
                    match sound {
                        HitSound::Recorded(audio, rate) => {
                            mix_hit(&mut drums, index, audio, *rate, sample_rate, gain * left);
                            mix_hit(&mut drums_r, index, audio, *rate, sample_rate, gain * right);
                            if routing.custom || routing.echo_beat.is_some() {
                                let hit = sound.render(sample_rate);
                                send(item, &mut drums_hall, &mut drums_echo, index, &hit, gain * 0.5 * (left + right));
                            }
                        }
                        HitSound::Rendered(audio) => {
                            mix_into(&mut drums, index, audio, gain * left);
                            mix_into(&mut drums_r, index, audio, gain * right);
                            send(item, &mut drums_hall, &mut drums_echo, index, audio, gain * 0.5 * (left + right));
                        }
                    }
                    drum_time += drum_clock.elapsed();
                }
                Played::Note { at, line, left, right, layer, .. } => {
                    let (left, right) = (&(left * layer_gain(layer)), &(right * layer_gain(layer)));
                    // None: silent (a part muted to measure the others), nothing to mix.
                    let Some(voice) = ahead[position - ahead_from].take() else { continue };
                    let voice: &[f32] = &voice;
                    let note_clock = Clock::now();
                    match line {
                        Some((id, line_start)) => {
                            let line_start = (line_start * sr).round() as usize;
                            let offset = ((at * sr).round() as usize).saturating_sub(line_start);
                            mix_into(line_buffers.entry(*id).or_default(), offset, voice, 1.0);
                        }
                        None => {
                            let index = (at * sr).round() as usize;
                            mix_into(&mut music, index, voice, *left);
                            mix_into(&mut music_r, index, voice, *right);
                            send(item, &mut music_hall, &mut music_echo, index, voice, 0.5 * (left + right));
                        }
                    }
                    note_time += note_clock.elapsed();
                }
                Played::Line { id, start, effects, left, right, automation, layer, .. } => {
                    if let Some(mut line_buffer) = line_buffers.remove(id).filter(|b| !b.is_empty()) {
                        let gain = layer_gain(layer);
                        let moving = automation.as_deref().map(|a| crate::effects::Moving { automation: a, seconds_per_frame: 1.0 / sr });
                        crate::effects::ChainRun::default().step_moving(&mut line_buffer, &effects.chain, sample_rate, usize::MAX, moving);
                        let line_start = (start * sr).round() as usize;
                        match automation.as_deref().filter(|a| a.places()) {
                            Some(a) => {
                                // Its place and sends move: worked out sample by sample.
                                let sends = item.sends();
                                let base = (
                                    if routing.custom { routing.reverb_gain(sends) } else { 0.0 },
                                    if routing.echo_beat.is_some() { sends.delay } else { 0.0 },
                                );
                                let end = line_start + line_buffer.len();
                                for bus in [&mut music, &mut music_r] {
                                    if bus.len() < end {
                                        bus.resize(end, 0.0);
                                    }
                                }
                                for (k, s) in line_buffer.iter().enumerate() {
                                    let s = &(s * gain);
                                    let (l, r, hall, echo) = a.placement(k as f64 / sr, *left, *right, base, &routing);
                                    let i = line_start + k;
                                    music[i] += s * l;
                                    music_r[i] += s * r;
                                    let mid = s * 0.5 * (l + r);
                                    if hall > 0.0 {
                                        mix_into(&mut music_hall, i, &[mid], hall);
                                    }
                                    if echo > 0.0 {
                                        mix_into(&mut music_echo, i, &[mid], echo);
                                    }
                                }
                            }
                            None => {
                                mix_into(&mut music, line_start, &line_buffer, left * gain);
                                mix_into(&mut music_r, line_start, &line_buffer, right * gain);
                                send(item, &mut music_hall, &mut music_echo, line_start, &line_buffer, gain * 0.5 * (left + right));
                            }
                        }
                    }
                }
            }
        }

        let mix_clock = Clock::now();
        // Glue the kit together (both sides as one), then let the music duck under each kick.
        // What the drums and the music send follows their bus.
        let drum_bus = compress_stereo(&mut drums, &mut drums_r, &mut [&mut drums_hall, &mut drums_echo], sample_rate);
        if self.sidechain > 0.0 {
            duck(&mut music, &kick_times, self.sidechain, sample_rate);
            duck(&mut music_r, &kick_times, self.sidechain, sample_rate);
            duck(&mut music_hall, &kick_times, self.sidechain, sample_rate);
            duck(&mut music_echo, &kick_times, self.sidechain, sample_rate);
        }
        let sum = |mut a: Vec<f32>, b: Vec<f32>| {
            if a.len() < b.len() {
                a.resize(b.len(), 0.0);
            }
            a.iter_mut().zip(b.iter()).for_each(|(x, y)| *x += y);
            a
        };
        // Sent to the hall: None runs it over the whole mix (every line sends the same).
        let hall_send = routing.custom.then(|| sum(music_hall, drums_hall));
        let echo_send = routing.echo_beat.map(|beat| (beat, sum(music_echo, drums_echo)));
        let length = music.len().max(music_r.len()).max(drums.len()).max(drums_r.len());
        let mut left = music;
        let mut right = music_r;
        left.resize(length, 0.0);
        right.resize(length, 0.0);
        for (i, s) in drums.iter().enumerate() {
            left[i] += s;
        }
        for (i, s) in drums_r.iter().enumerate() {
            right[i] += s;
        }
        let drum_bytes = (drums.len() + drums_r.len()) * 4;
        drop(drums);
        drop(drums_r);

        // A `room` with no `reverb` amount gets a natural one.
        let reverb = routing.hall;
        let arrangement_len = (t * sr).round() as usize;
        // The echoes (stereo, ringing past the end), added after the hall: they stay dry.
        let echoes = echo_send.map(|(beat, send)| {
            let length = left.len().max(arrangement_len) + (sr * crate::effects::Echo::tail_seconds(beat)) as usize;
            let (mut l, mut r) = (vec![0.0f32; length], vec![0.0f32; length]);
            crate::effects::Echo::new(beat, sample_rate).process(&send, &mut l, &mut r);
            (l, r)
        });
        let (mut out_left, mut out_right) = if seamless_loop && arrangement_len > 0 {
            // Fold everything past the end back onto the start.
            let wrap = |channel: &[f32]| {
                let mut wrapped = vec![0.0f32; arrangement_len];
                for (i, s) in channel.iter().enumerate() {
                    wrapped[i % arrangement_len] += *s;
                }
                wrapped
            };
            let (wl, wr) = (wrap(&left), wrap(&right));
            let (mut out_l, mut out_r) = if reverb > 0.0 {
                // Run the hall over two copies and keep the second, so the
                // tail of the end is already present at the start.
                // Only the end of the first copy can ring into the second: skip whole
                // convolution blocks before it (the blocks stay where they were).
                let ir = (crate::reverb::tail_for(reverb, self.room.as_deref()) * sr) as usize + 1;
                let block = ir.next_power_of_two().max(1024);
                let skip = (arrangement_len.saturating_sub(ir) / block) * block;
                let twice = |w: &[f32]| [&w[skip..], w].concat();
                let (mut twice_l, mut twice_r) = (twice(&wl), twice(&wr));
                let send = hall_send.as_deref().map(|s| twice(&wrap(s)));
                self.add_space(send.as_deref(), &mut twice_l, &mut twice_r, reverb, sample_rate);
                let keep = arrangement_len - skip;
                (twice_l[keep..].to_vec(), twice_r[keep..].to_vec())
            } else {
                (wl, wr)
            };
            if let Some((l, r)) = &echoes {
                out_l.iter_mut().zip(wrap(l)).for_each(|(o, e)| *o += e);
                out_r.iter_mut().zip(wrap(r)).for_each(|(o, e)| *o += e);
            }
            (out_l, out_r)
        } else {
            let mut length = left.len().max(arrangement_len);
            if reverb > 0.0 {
                length += (sr * crate::reverb::tail_for(reverb, self.room.as_deref())) as usize;
            }
            if let Some((l, _)) = &echoes {
                length = length.max(l.len());
            }
            left.resize(length, 0.0);
            right.resize(length, 0.0);
            if reverb > 0.0 {
                let send = hall_send.map(|mut s| {
                    s.resize(length, 0.0);
                    s
                });
                self.add_space(send.as_deref(), &mut left, &mut right, reverb, sample_rate);
            }
            if let Some((l, r)) = &echoes {
                left.iter_mut().zip(l).for_each(|(o, e)| *o += e);
                right.iter_mut().zip(r).for_each(|(o, e)| *o += e);
            }
            // Trim both sides to where the last sound in either fades out.
            let last = left.iter().zip(right.iter()).rposition(|(l, r)| l.abs() > 1e-4 || r.abs() > 1e-4).unwrap_or(0);
            let keep = (last + 1).max(arrangement_len).min(left.len());
            left.truncate(keep);
            right.truncate(keep);
            fade_out(&mut left, arrangement_len, (sr * 0.05) as usize);
            fade_out(&mut right, arrangement_len, (sr * 0.05) as usize);
            (left, right)
        };
        // The master bus over the finished mix: it brings the mix to its level itself. (Game
        // stems are not finished mixes: the game player runs it over them as it plays.)
        let raw_peak = out_left.iter().chain(out_right.iter()).fold(0.0f32, |m, s| m.max(s.abs()));
        let mastering = options.normalize && !self.master.is_empty() && raw_peak > 1e-6;
        let master_report = mastering.then(|| {
            let gain = crate::master::CEILING / raw_peak;
            out_left.iter_mut().chain(out_right.iter_mut()).for_each(|s| *s *= gain);
            crate::master::master_offline(&self.master, &mut out_left, &mut out_right, sample_rate, seamless_loop)
        });
        // The parameters' filters and volume over the whole mix (on a loop, from where its end
        // leaves them).
        if mix.volume != 1.0 || mix.lowpass.is_some() || mix.highpass.is_some() {
            for channel in [&mut out_left, &mut out_right] {
                let mut filter = crate::effects::MixFilter::default();
                filter.set(mix.lowpass, mix.highpass, sample_rate);
                if seamless_loop {
                    channel.iter().for_each(|s| {
                        filter.step(*s);
                    });
                }
                channel.iter_mut().for_each(|s| *s = filter.step(*s) * mix.volume);
            }
        }
        // A mono copy only when mono is asked for (a stereo render keeps just left and right).
        let out: Vec<f32> =
            if options.stereo { Vec::new() } else { out_left.iter().zip(out_right.iter()).map(|(l, r)| 0.5 * (l + r)).collect() };

        if profiling {
            let total = clock.elapsed().as_secs_f64();
            let seconds = out.len().max(out_left.len()) as f64 / sr;
            eprintln!(
                "profile: render {:.3}s for {:.1}s of audio ({:.0}x real time): drums {:.3}s, {} notes {:.3}s, mix and hall {:.3}s; output {} MB",
                total,
                seconds,
                seconds / total.max(1e-9),
                drum_time.as_secs_f64(),
                note_count,
                note_time.as_secs_f64(),
                mix_clock.elapsed().as_secs_f64(),
                (drum_bytes + (out.len() + out_left.len() * 2) * 4) / 1_048_576,
            );
        }

        // Normalize every song to the same peak, so tracks sit at a consistent
        // level next to each other (in a game, or a playlist).
        let mut out = out;
        let peak = if mastering { raw_peak } else { out_left.iter().chain(out_right.iter()).fold(0.0f32, |m, s| m.max(s.abs())) };
        if peak > 1e-6 && options.normalize && !mastering {
            let gain = 0.89 / peak;
            for channel in [&mut out, &mut out_left, &mut out_right] {
                channel.iter_mut().for_each(|s| *s *= gain);
            }
        }
        if !options.stereo {
            out_left = Vec::new();
            out_right = Vec::new();
        }

        RenderedSong {
            samples: out,
            left: out_left,
            right: out_right,
            sample_rate,
            timeline,
            arrangement_seconds: t,
            peak_before_normalize: peak,
            drum_bus,
            master: master_report,
        }
    }

    /// The sound for a drum/sample instrument at `sample_rate`: a loaded
    /// sample if there is one, else a synthesized built-in drum.
    fn instrument_sound(&self, instrument: &str, sample_rate: u32) -> Option<Vec<f32>> {
        if let Some(data) = self.samples.get(instrument) {
            let rate = self.sample_rates.get(instrument).copied().unwrap_or(DEFAULT_SAMPLE_RATE);
            return Some(resample(data, rate, sample_rate));
        }
        if let Some(drum) = drum_name(instrument) {
            return Some(synthesize_drum(drum, sample_rate));
        }
        None
    }

    /// Render and play through the default output device; blocks until done.
    #[cfg(feature = "playback")]
    pub fn play(&self) -> Result<(), String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("No audio output device available")?;
        let config = device.default_output_config().map_err(|e| format!("No usable audio output config: {}", e))?;
        if config.sample_format() != cpal::SampleFormat::F32 {
            return Err(format!(
                "Audio device uses {:?} samples; only f32 output is supported. Use `render` to write a WAV instead.",
                config.sample_format()
            ));
        }
        let channels = config.channels() as usize;
        let rendered = self.render(config.sample_rate().0, false);
        let duration = rendered.duration_seconds();
        let samples = Arc::new(rendered.mono());
        let position = Arc::new(AtomicUsize::new(0));

        let (data, pos) = (samples.clone(), position.clone());
        let stream = device
            .build_output_stream(
                &config.into(),
                move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    for frame in out.chunks_mut(channels) {
                        let i = pos.fetch_add(1, Ordering::Relaxed);
                        let value = data.get(i).copied().unwrap_or(0.0);
                        frame.iter_mut().for_each(|s| *s = value);
                    }
                },
                |err| eprintln!("Audio error: {}", err),
                None,
            )
            .map_err(|e| format!("Failed to open audio stream: {}", e))?;
        stream.play().map_err(|e| format!("Failed to start audio: {}", e))?;
        std::thread::sleep(Duration::from_secs_f64(duration + 0.25));
        Ok(())
    }
}

impl Default for MusicEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// Bend a position (in quarter-note beats) for swing: the off-beat eighth
/// moves from halfway through the beat to `swing` of the way through, and
/// everything in between stretches or squeezes to match.
pub fn swing_beat(beat: f64, swing: f64) -> f64 {
    if (swing - 0.5).abs() < 1e-9 {
        return beat;
    }
    let whole = beat.floor();
    let f = beat - whole;
    let bent = if f <= 0.5 { f / 0.5 * swing } else { swing + (f - 0.5) / 0.5 * (1.0 - swing) };
    whole + bent
}

/// [`swing_beat`] counted from the bar line, so a bar that starts between beats
/// (the second bar of 7/8) starts on time.
pub(crate) fn swing_in_bar(beat: f64, swing: f64, beats_per_bar: f64) -> f64 {
    let bar = ((beat + 1e-9) / beats_per_bar).floor() * beats_per_bar;
    bar + swing_beat(beat - bar, swing)
}

/// Length of one bar in quarter notes: 4 in 4/4, 3 in 3/4 and 6/8, 3.5 in 7/8.
/// (BPM always counts quarter notes.)
pub fn quarters_per_bar(time_signature: (f64, f64)) -> f64 {
    let (numerator, denominator) = time_signature;
    if numerator > 0.0 && denominator > 0.0 {
        numerator * 4.0 / denominator
    } else {
        4.0
    }
}

/// How many bars a section's drum pattern spans (at least 1).
pub(crate) fn drum_pattern_bars(section: &Section) -> usize {
    let written = section.pattern_bars.values().copied();
    section
        .instrument_events
        .values()
        .flatten()
        .map(|&(beat, division)| (((beat - 1.0) / division.max(1.0)).floor() as usize).saturating_add(1))
        .chain(written)
        .max()
        .unwrap_or(1)
}

/// The bars each hit of `instrument` repeats over: its line's written pattern length,
/// or (for a beat list) the bar of the line's last hit.
pub(crate) fn drum_hit_bars(section: &Section, instrument: &str) -> Vec<usize> {
    let Some(events) = section.instrument_events.get(instrument) else { return Vec::new() };
    let lines = section.instrument_lines.get(instrument);
    let line_of = |k: usize| lines.and_then(|l| l.get(k)).copied().unwrap_or(0);
    let mut per_line: HashMap<u64, usize> = HashMap::new();
    for (k, &(beat, division)) in events.iter().enumerate() {
        let bar = (((beat - 1.0) / division.max(1.0)).floor() as usize).saturating_add(1);
        let entry = per_line.entry(line_of(k)).or_insert(1);
        *entry = (*entry).max(bar);
    }
    for ((name, line), bars) in &section.pattern_bars {
        if name == instrument {
            if let Some(entry) = per_line.get_mut(line) {
                *entry = (*entry).max(*bars);
            }
        }
    }
    (0..events.len()).map(|k| per_line[&line_of(k)]).collect()
}

// ---- WAV output -------------------------------------------------------------

/// Write a rendered song as a 16-bit WAV file: stereo when it has a stereo mix,
/// otherwise mono. Creates the folder if needed, and never writes through a
/// symbolic link (see [`save_file`]).
pub fn write_wav(song: &RenderedSong, path: &std::path::Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).map_err(|e| format!("Cannot create {}: {}", dir.display(), e))?;
        }
    }
    let stereo = song.channels() == 2;
    let spec = hound::WavSpec {
        channels: song.channels(),
        sample_rate: song.sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    save_file(path, true, |file| {
        let mut writer = hound::WavWriter::new(file, spec).map_err(std::io::Error::other)?;
        let to_i16 = |s: f32| (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        if stereo {
            let samples = song.left.iter().zip(song.right.iter()).flat_map(|(l, r)| [to_i16(*l), to_i16(*r)]);
            write_i16(&mut writer, samples, song.left.len().min(song.right.len()) * 2)?;
        } else {
            let mono = song.mono();
            write_i16(&mut writer, mono.iter().map(|s| to_i16(*s)), mono.len())?;
        }
        writer.finalize().map_err(std::io::Error::other)
    })
}

/// Write `count` 16-bit samples a stretch at a time (a call per sample costs more than the
/// rest of writing the file); the bytes are the same.
pub(crate) fn write_i16<W: std::io::Write + std::io::Seek>(
    writer: &mut hound::WavWriter<W>,
    mut samples: impl Iterator<Item = i16>,
    count: usize,
) -> std::io::Result<()> {
    const STRETCH: usize = 1 << 16;
    let mut left = count;
    while left > 0 {
        let n = left.min(STRETCH);
        let mut stretch = writer.get_i16_writer(n as u32);
        for s in samples.by_ref().take(n) {
            stretch.write_sample(s);
        }
        stretch.flush().map_err(std::io::Error::other)?;
        left -= n;
    }
    Ok(())
}

/// Write a file salt was asked to write, never through a symbolic link: a link named
/// like the output (in a folder someone else made, say) could point at any file.
/// Without `overwrite` only a new file is made, and nothing there is replaced (a
/// dangling link included). With it, the file is written beside the target under a
/// fresh name and renamed over it, which replaces a link itself, never what it points to.
#[doc(hidden)]
pub fn save_file(
    path: &std::path::Path,
    overwrite: bool,
    write: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> std::io::Result<()>,
) -> Result<(), String> {
    use std::io::Write;
    let shown = || path.display().to_string();
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{} is a symbolic link; salt writes only to plain files", shown()));
    }
    let fill = |file: std::fs::File| -> std::io::Result<()> {
        let mut out = std::io::BufWriter::new(file);
        write(&mut out)?;
        out.flush()?;
        out.into_inner().map_err(|e| e.into_error())?.sync_all()
    };
    if !overwrite {
        let file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => format!("{} exists already; salt does not write over it", shown()),
            _ => format!("Cannot write {}: {}", shown(), e),
        })?;
        return fill(file).map_err(|e| format!("Cannot write {}: {}", shown(), e));
    }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    #[cfg(not(target_arch = "wasm32"))]
    let process = std::process::id();
    #[cfg(target_arch = "wasm32")]
    let process = 0;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let partial = path.with_file_name(format!(".{}.{}-{}.part", name, process, NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let file =
        std::fs::OpenOptions::new().write(true).create_new(true).open(&partial).map_err(|e| format!("Cannot write {}: {}", shown(), e))?;
    let done = fill(file).and_then(|_| std::fs::rename(&partial, path));
    if let Err(e) = done {
        let _ = std::fs::remove_file(&partial);
        return Err(format!("Cannot write {}: {}", shown(), e));
    }
    Ok(())
}

// ---- DSP helpers ------------------------------------------------------------

/// Mix a 16-bit recorded hit in, resampling on the fly (no copy).
pub(crate) fn mix_hit(buffer: &mut Vec<f32>, start: usize, source: &[i16], from: u32, to: u32, gain: f32) {
    if source.is_empty() {
        return;
    }
    let step = from as f64 / to as f64;
    let frames = ((source.len() - 1) as f64 / step) as usize;
    if buffer.len() < start + frames {
        buffer.resize(start + frames, 0.0);
    }
    let gain = gain / 32768.0;
    for i in 0..frames {
        let position = i as f64 * step;
        let index = position as usize;
        let frac = (position - index as f64) as f32;
        let (a, b) = (source[index] as f32, source[(index + 1).min(source.len() - 1)] as f32);
        buffer[start + i] += (a + (b - a) * frac) * gain;
    }
}

pub(crate) fn mix_into(buffer: &mut Vec<f32>, start: usize, source: &[f32], gain: f32) {
    let end = start + source.len();
    if buffer.len() < end {
        buffer.resize(end, 0.0);
    }
    for (i, s) in source.iter().enumerate() {
        buffer[start + i] += s * gain;
    }
}

/// Linear-interpolation resampler.
pub fn resample(data: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || data.is_empty() {
        return data.to_vec();
    }
    let ratio = from as f64 / to as f64;
    let len = ((data.len() as f64) / ratio).floor() as usize;
    (0..len)
        .map(|i| {
            let pos = i as f64 * ratio;
            let idx = pos.floor() as usize;
            let frac = (pos - idx as f64) as f32;
            let a = data[idx];
            let b = *data.get(idx + 1).unwrap_or(&a);
            a + (b - a) * frac
        })
        .collect()
}

fn fade_out(buffer: &mut [f32], not_before: usize, length: usize) {
    let len = buffer.len();
    if len <= not_before {
        return;
    }
    let start = len.saturating_sub(length).max(not_before);
    let n = (len - start).max(1);
    for (k, s) in buffer[start..].iter_mut().enumerate() {
        *s *= 1.0 - k as f32 / n as f32;
    }
}

/// Whether `SALT_PROFILE` is set: renders then report where their time goes, and
/// the live player reports slow notes. Read once.
pub(crate) fn profiling() -> bool {
    static PROFILING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PROFILING.get_or_init(|| std::env::var_os("SALT_PROFILE").is_some())
}

/// Small deterministic noise source so renders are reproducible.
struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0
    }
}

/// Metallic tone: six square waves at inharmonic ratios (the classic analog
/// cymbal recipe), high-passed.
fn metallic(t: f64, base: f64) -> f64 {
    const RATIOS: [f64; 6] = [1.0, 1.4826, 1.8005, 2.5463, 2.6303, 3.8971];
    RATIOS.iter().map(|r| if (2.0 * PI * base * r * t).sin() >= 0.0 { 1.0 } else { -1.0 }).sum::<f64>() / 6.0
}

/// Synthesized drum kit. `kind` must be a canonical drum name.
pub fn synthesize_drum(kind: &str, sample_rate: u32) -> Vec<f32> {
    let sr = sample_rate as f64;
    let mut noise = Noise(0x9E37_79B9);
    // Each drum ends with a 10 ms fade, so one still ringing at its end (the kick, the
    // toms) does not stop with a click.
    let render = |seconds: f64, f: &mut dyn FnMut(f64) -> f64| -> Vec<f32> {
        let n = (sr * seconds) as usize;
        let fade = ((sr * 0.01) as usize).clamp(1, n.max(1));
        (0..n).map(|i| (f(i as f64 / sr) * ((n - i) as f64 / fade as f64).min(1.0)) as f32).collect()
    };
    // Simple high-pass by differencing successive values.
    let mut previous = 0.0f64;
    let mut high_pass = move |x: f64| {
        let y = x - previous;
        previous = x;
        y
    };

    match kind {
        "kick" => {
            let mut phase = 0.0;
            render(0.45, &mut |t| {
                let freq = 45.0 + 115.0 * (-t * 28.0).exp();
                phase += 2.0 * PI * freq / sr;
                let body = phase.sin() * (-t * 6.5).exp();
                let click = if t < 0.003 { noise.next() as f64 * 0.25 } else { 0.0 };
                (body + click) * 0.95
            })
        }
        "snare" => render(0.25, &mut |t| {
            let rattle = high_pass(noise.next() as f64) * (-t * 16.0).exp() * 0.45;
            let tone = (2.0 * PI * 185.0 * t).sin() * (-t * 22.0).exp() * 0.45;
            rattle + tone
        }),
        "rim" => render(0.07, &mut |t| {
            let tone = (2.0 * PI * 1700.0 * t).sin() * 0.5 + (2.0 * PI * 820.0 * t).sin() * 0.35;
            tone * (-t * 70.0).exp() * 0.7
        }),
        "clap" => render(0.3, &mut |t| {
            // three quick bursts, then a short tail
            let burst =
                [0.0, 0.011, 0.022, 0.033].iter().map(|s| if t >= *s { (-(t - s) * 120.0).exp() } else { 0.0 }).fold(0.0f64, f64::max);
            let tail = if t > 0.033 { (-(t - 0.033) * 14.0).exp() * 0.6 } else { 0.0 };
            high_pass(noise.next() as f64) * burst.max(tail) * 0.55
        }),
        "hihat" => render(0.09, &mut |t| {
            let metal = metallic(t, 400.0) * 0.5 + noise.next() as f64 * 0.5;
            high_pass(metal) * (-t * 55.0).exp() * 0.28
        }),
        "open_hat" => render(0.45, &mut |t| {
            let metal = metallic(t, 400.0) * 0.5 + noise.next() as f64 * 0.5;
            high_pass(metal) * (-t * 7.0).exp() * 0.24
        }),
        "tom_high" | "tom_mid" | "tom_low" => {
            let (pitch, decay) = match kind {
                "tom_high" => (210.0, 9.0),
                "tom_mid" => (150.0, 7.5),
                _ => (100.0, 6.0),
            };
            let mut phase = 0.0;
            render(0.6, &mut |t| {
                let freq = pitch * (1.0 + 0.6 * (-t * 25.0).exp());
                phase += 2.0 * PI * freq / sr;
                let skin = noise.next() as f64 * (-t * 60.0).exp() * 0.15;
                (phase.sin() * (-t * decay).exp() + skin) * 0.85
            })
        }
        "crash" => render(2.2, &mut |t| {
            let metal = metallic(t, 340.0) * 0.4 + noise.next() as f64 * 0.6;
            let attack = (t / 0.004).min(1.0);
            high_pass(metal) * attack * (-t * 1.9).exp() * 0.34
        }),
        "ride" => render(1.6, &mut |t| {
            let ping = metallic(t, 560.0) * (-t * 9.0).exp() * 0.5;
            let wash = (metallic(t, 330.0) * 0.5 + noise.next() as f64 * 0.3) * (-t * 2.6).exp();
            high_pass(ping + wash) * 0.2
        }),
        "ride_bell" => render(1.2, &mut |t| {
            let bell = (2.0 * PI * 760.0 * t).sin() + 0.6 * (2.0 * PI * 1130.0 * t).sin() + 0.4 * (2.0 * PI * 1720.0 * t).sin();
            let shimmer = high_pass(metallic(t, 560.0)) * 0.4;
            (bell * 0.25 + shimmer) * (-t * 3.5).exp() * 0.4
        }),
        "shaker" => render(0.14, &mut |t| {
            let shape = (t / 0.03).min(1.0) * (-t * 30.0).exp();
            let once = high_pass(noise.next() as f64);
            (once - noise.next() as f64 * 0.3) * shape * 0.22
        }),
        "tambourine" => render(0.3, &mut |t| {
            let jingle = metallic(t, 1150.0) * 0.6 + noise.next() as f64 * 0.4;
            high_pass(jingle) * (-t * 12.0).exp() * 0.25
        }),
        "cowbell" => render(0.35, &mut |t| {
            let a = if (2.0 * PI * 540.0 * t).sin() >= 0.0 { 1.0 } else { -1.0 };
            let b = if (2.0 * PI * 800.0 * t).sin() >= 0.0 { 1.0 } else { -1.0 };
            high_pass((a + b) * 0.5) * (-t * 11.0).exp() * 0.7
        }),
        _ => Vec::new(),
    }
}

/// Render a note with whatever plays it (a sampled instrument or a built-in voice).
/// Render a planned note (see [`Played::Note`]): steady or sliding, then swelled.
pub fn render_played_note(
    note: &NoteEvent,
    held: f64,
    offset: f64,
    glide: &[(f64, f64)],
    swell: Option<(f32, f32)>,
    sample_rate: u32,
) -> Vec<f32> {
    let voice = render_played_note_dry(note, held, offset, glide, swell, sample_rate);
    if note.snes > 0.0 {
        return crate::snes::process(&voice, sample_rate, note.snes);
    }
    voice
}

/// The voices (through the SNES chip where a line asks for it) of the next few notes in
/// `items`, rendered side by side: one for each item up to the last of those notes (`None`
/// for drum hits, line ends and silent notes; never empty). Sampled notes' recordings are read first, one
/// after the other in the order they play: they load as they are first needed, and the order
/// they are asked for decides how much is read. One note at a time in a browser, which has no
/// threads here. Each voice comes out the same as made on its own.
fn voices_ahead<'a>(items: &'a [Played], sample_rate: u32, chip: &std::sync::Mutex<crate::snes::Cache>) -> Vec<Option<Arc<Vec<f32>>>> {
    #[cfg(not(target_arch = "wasm32"))]
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
    #[cfg(target_arch = "wasm32")]
    let threads = 1;
    // A few notes per thread, so few voices are held at once.
    let (mut covered, mut jobs) = (0, Vec::new());
    for (i, item) in items.iter().enumerate() {
        if jobs.len() == threads * 4 {
            break;
        }
        covered = i + 1;
        if matches!(item, Played::Note { note, .. } if note.volume != 0.0) {
            jobs.push(i);
        }
    }
    let render = |i: usize, reading: Option<crate::sampler::Reading<'a>>| match &items[i] {
        Played::Note { held, offset, note, glide, swell, .. } => {
            render_played_note_read(note, *held, *offset, glide, *swell, sample_rate, reading)
        }
        _ => Vec::new(),
    };
    // (item, what was read for it)
    let jobs: Vec<(usize, std::sync::Mutex<Option<crate::sampler::Reading<'a>>>)> = jobs
        .into_iter()
        .map(|i| {
            let reading = match &items[i] {
                Played::Note { held, offset, note, glide, .. } => read_played_note(note, *held, *offset, glide),
                _ => None,
            };
            (i, std::sync::Mutex::new(reading))
        })
        .collect();
    let finish = |(i, reading): &(usize, std::sync::Mutex<Option<crate::sampler::Reading<'a>>>)| {
        let reading = reading.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        let dry = render(*i, reading);
        let voice = match &items[*i] {
            Played::Note { note, .. } if note.snes > 0.0 => crate::snes::Cache::process_shared(chip, &dry, sample_rate, note.snes),
            _ => Arc::new(dry),
        };
        (*i, voice)
    };
    let mut voices: Vec<Option<Arc<Vec<f32>>>> = vec![None; covered];
    let done: Vec<(usize, Arc<Vec<f32>>)> =
        if threads < 2 || jobs.len() < 2 { jobs.iter().map(finish).collect() } else { side_by_side_pull(&jobs, threads, &finish) };
    for (i, voice) in done {
        voices[i] = Some(voice);
    }
    voices
}

/// `work` on every item, on up to `threads` threads that each take the next item left (the
/// results in no particular order).
#[cfg(not(target_arch = "wasm32"))]
fn side_by_side_pull<T: Sync, R: Send>(items: &[T], threads: usize, work: &(impl Fn(&T) -> R + Sync)) -> Vec<R> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let next = AtomicUsize::new(0);
    let pull = || {
        let mut done = Vec::new();
        while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
            done.push(work(item));
        }
        done
    };
    std::thread::scope(|scope| {
        let helpers: Vec<_> = (1..threads.min(items.len())).map(|_| scope.spawn(pull)).collect();
        let mut done = pull();
        for helper in helpers {
            done.extend(helper.join().expect("a render thread failed"));
        }
        done
    })
}

#[cfg(target_arch = "wasm32")]
fn side_by_side_pull<T: Sync, R: Send>(items: &[T], _threads: usize, work: &(impl Fn(&T) -> R + Sync)) -> Vec<R> {
    items.iter().map(work).collect()
}

/// [`render_played_note`] before the SNES chip (`snes N`), for callers that run the chip
/// themselves (through a [`crate::snes::Cache`]).
fn render_played_note_dry(
    note: &NoteEvent,
    held: f64,
    offset: f64,
    glide: &[(f64, f64)],
    swell: Option<(f32, f32)>,
    sample_rate: u32,
) -> Vec<f32> {
    render_played_note_read(note, held, offset, glide, swell, sample_rate, None)
}

/// What [`render_played_note_dry`] reads from a sampled note's recording (None for a synth
/// voice). Reading loads the recording as far as the note needs, so notes are read in the
/// order they play; the rest of the note can then be made on any thread.
fn read_played_note<'a>(note: &'a NoteEvent, held: f64, offset: f64, glide: &[(f64, f64)]) -> Option<crate::sampler::Reading<'a>> {
    let sampler = note.sampler.as_ref()?;
    let held = if glide.is_empty() { held } else { glide_source_held(note, held, glide) };
    let envelope = crate::sampler::Envelope { attack: note.attack.map(f64::from), release: note.release.map(f64::from), offset };
    Some(sampler.read(note.frequency, held, note.velocity.round().clamp(1.0, 127.0) as u8, envelope))
}

/// [`render_played_note_dry`], from what [`read_played_note`] read (or reading it now).
fn render_played_note_read(
    note: &NoteEvent,
    held: f64,
    offset: f64,
    glide: &[(f64, f64)],
    swell: Option<(f32, f32)>,
    sample_rate: u32,
    reading: Option<crate::sampler::Reading>,
) -> Vec<f32> {
    let sr = sample_rate as f64;
    let mut voice = match (&note.synth, &note.sampler) {
        // A synth patch bends its own pitch, so its LFOs and envelopes keep their time.
        (Some(patch), None) if !glide.is_empty() => {
            let volume = note.volume * velocity_gain(note.velocity, false);
            let played = crate::synth::Note {
                frequency: note.frequency,
                held,
                volume,
                velocity: note.velocity,
                attack: note.attack,
                release: note.release,
                glide,
            };
            crate::synth::render(patch, &played, sample_rate)
        }
        _ if glide.is_empty() => render_any_from(note, note.frequency, held, offset, sample_rate, reading),
        _ => render_gliding_from(note, held, glide, offset, sample_rate, reading),
    };
    if let Some((from, to)) = swell {
        let samples = (held * sr).max(1.0);
        for (i, s) in voice.iter_mut().enumerate() {
            let x = (i as f64 / samples).min(1.0) as f32;
            *s *= (from + (to - from) * x) / from;
        }
    }
    voice
}

/// Render one note at `frequency`, from a sampler or a synth voice, skipping
/// `offset` seconds of a sampled note's start.
/// A sampled note plays from `reading` when given (what [`read_played_note`] read for it).
fn render_any_from(
    note: &NoteEvent,
    frequency: f64,
    held: f64,
    offset: f64,
    sample_rate: u32,
    reading: Option<crate::sampler::Reading>,
) -> Vec<f32> {
    match &note.sampler {
        Some(sampler) => {
            let gain = velocity_gain(note.velocity, sampler.0.has_layers());
            let envelope = crate::sampler::Envelope { attack: note.attack.map(f64::from), release: note.release.map(f64::from), offset };
            let reading = reading.unwrap_or_else(|| sampler.read(frequency, held, note.velocity.round().clamp(1.0, 127.0) as u8, envelope));
            reading.play(note.volume * gain, sample_rate)
        }
        None => match &note.synth {
            Some(patch) => {
                let volume = note.volume * velocity_gain(note.velocity, false);
                let played = crate::synth::Note {
                    frequency,
                    held,
                    volume,
                    velocity: note.velocity,
                    attack: note.attack,
                    release: note.release,
                    glide: &[],
                };
                crate::synth::render(patch, &played, sample_rate)
            }
            None => {
                let steady = NoteEvent { frequency, volume: note.volume * velocity_gain(note.velocity, false), ..note.clone() };
                render_note(&steady, held, sample_rate)
            }
        },
    }
}

/// Longest time a slide takes to reach the next pitch.
const GLIDE_SECONDS: f64 = 0.15;

/// Pitch ratio (relative to `start_frequency`) at time `t` of a sliding note:
/// it holds each pitch and glides into the next over the last moments before
/// that note's start, so slides land on the beat.
pub(crate) fn glide_ratio(t: f64, start_frequency: f64, points: &[(f64, f64)]) -> f64 {
    let (mut from_time, mut from_freq) = (0.0, start_frequency);
    for &(at, to_freq) in points {
        if t >= at {
            from_time = at;
            from_freq = to_freq;
            continue;
        }
        let glide = (0.5 * (at - from_time)).clamp(0.005, GLIDE_SECONDS);
        if t > at - glide {
            let x = (t - (at - glide)) / glide;
            let eased = x * x * (3.0 - 2.0 * x);
            return (from_freq.ln() + (to_freq.ln() - from_freq.ln()) * eased).exp() / start_frequency;
        }
        return from_freq / start_frequency;
    }
    from_freq / start_frequency
}

/// Render a note that slides through `points` (seconds, frequency): render it
/// steady at its first pitch, then read that back at a smoothly changing speed.
/// Works the same for every voice: synths, plucked strings and samples.
fn render_gliding_from(
    note: &NoteEvent,
    held: f64,
    points: &[(f64, f64)],
    offset: f64,
    sample_rate: u32,
    reading: Option<crate::sampler::Reading>,
) -> Vec<f32> {
    let sr = sample_rate as f64;
    let ratio = |t: f64| glide_ratio(t.min(held), note.frequency, points);
    let source_held = glide_source_held(note, held, points);
    let source = render_any_from(note, note.frequency, source_held, offset, sample_rate, reading);
    let mut out = Vec::with_capacity(source.len());
    let mut position = 0.0f64;
    let mut i = 0usize;
    while position + 1.0 < source.len() as f64 && out.len() < source.len() * 4 {
        let index = position as usize;
        let frac = (position - index as f64) as f32;
        out.push(source[index] + (source[index + 1] - source[index]) * frac);
        i += 1;
        position += ratio(i as f64 / sr);
    }
    out
}

/// How much of the steady note a slide uses up while the key is held, so the release
/// still comes when the last note ends (see [`render_gliding_from`]).
fn glide_source_held(note: &NoteEvent, held: f64, points: &[(f64, f64)]) -> f64 {
    let ratio = |t: f64| glide_ratio(t.min(held), note.frequency, points);
    let step: f64 = 0.001;
    let mut source_held = 0.0;
    let mut t = 0.0;
    while t < held {
        source_held += ratio(t) * step.min(held - t);
        t += step;
    }
    source_held
}

/// Render one note: `seconds` is how long the key is held.
pub fn render_note(note: &NoteEvent, seconds: f64, sample_rate: u32) -> Vec<f32> {
    let sr = sample_rate as f64;
    let f = note.frequency;
    let hold = (seconds * 0.95).max(0.01);
    // (attack, release, extra ring after release for percussive voices)
    let (attack, release, ring): (f64, f64, f64) = match note.wave {
        Wave::Piano => (0.004, 0.2, 0.0),
        Wave::Pluck => (0.0, 0.08, 0.6),
        Wave::Harp => (0.0, 0.1, 1.4),
        Wave::Bell => (0.002, 0.3, 1.6),
        Wave::Celesta => (0.002, 0.2, 1.0),
        Wave::Pad => (0.35, 0.9, 0.0),
        Wave::Strings => (0.22, 0.45, 0.0),
        Wave::Choir => (0.3, 0.6, 0.0),
        Wave::Brass => (0.04, 0.15, 0.0),
        Wave::Flute => (0.07, 0.12, 0.0),
        Wave::Organ => (0.02, 0.1, 0.0),
        Wave::Bass => (0.005, 0.08, 0.0),
        Wave::Sub => (0.005, 0.06, 0.0),
        Wave::Guitar => (0.0, 0.08, 0.7),
        Wave::Overdrive => (0.0, 0.09, 0.15),
        Wave::Upright => (0.0, 0.07, 0.35),
        Wave::Harpsichord => (0.0, 0.05, 0.9),
        Wave::EPiano => (0.003, 0.2, 0.6),
        Wave::Vibes => (0.002, 0.3, 1.6),
        Wave::Marimba => (0.001, 0.08, 0.45),
        Wave::Sax => (0.03, 0.1, 0.0),
        Wave::Bass808 => (0.002, 0.12, 0.0),
        _ => (0.01, 0.08, 0.0),
    };
    // Slow-swelling voices speak quickly on short notes (spiccato strings,
    // brass stabs) and still swell on long ones.
    let (attack, release) = match note.wave {
        Wave::Strings | Wave::Pad | Wave::Choir | Wave::Brass | Wave::Sax | Wave::Flute => {
            (attack.min(hold * 0.25).max(0.004), release.min(0.08 + hold * 0.5))
        }
        _ => (attack, release),
    };
    // The line's own `attack` / `release` win; a set release also ends the ring
    // of plucked and struck voices (a damped note).
    let attack = note.attack.map_or(attack, |a| (a as f64).max(0.001));
    let (release, ring) = match note.release {
        Some(r) => ((r as f64).max(0.005), 0.0),
        None => (release, ring),
    };
    let total = hold + release + ring;
    let n = (total * sr) as usize;
    let mut out = Vec::with_capacity(n);
    let mut noise = Noise(0x1234_5678 ^ (f as u32));

    // Karplus-Strong strings: a burst of noise in a delay line, smoothed each pass.
    let is_string = matches!(note.wave, Wave::Pluck | Wave::Harp | Wave::Guitar | Wave::Overdrive | Wave::Upright | Wave::Harpsichord);
    // The loop's averaging filter adds half a sample of delay; a first-order
    // allpass supplies the fractional rest, so the string is exactly in tune
    // (whole-sample delay lines are audibly sharp or flat, worse up high).
    let mut string: Vec<f32> = Vec::new();
    let mut allpass_c = 0.0f32;
    if is_string {
        let exact = (sr / f - 0.5).max(2.0);
        let mut period = exact.floor() as usize;
        let mut fraction = exact - period as f64;
        if fraction < 0.1 && period > 2 {
            // keep the allpass coefficient well-behaved
            period -= 1;
            fraction += 1.0;
        }
        allpass_c = ((1.0 - fraction) / (1.0 + fraction)) as f32;
        let raw: Vec<f32> = (0..period).map(|_| noise.next()).collect();
        // Pluck position: subtracting a shifted copy removes some harmonics,
        // like plucking away from the bridge (rounder, less buzzy).
        let pluck_at = match note.wave {
            Wave::Guitar | Wave::Overdrive => period / 5,
            Wave::Harp | Wave::Upright => period / 3,
            _ => 0,
        };
        string = (0..period).map(|k| if pluck_at > 0 { 0.6 * (raw[k] - raw[(k + pluck_at) % period]) } else { raw[k] }).collect();
        // softer instruments start from smoother noise
        let smoothing = match note.wave {
            Wave::Harp => 2,
            Wave::Guitar => 2,
            Wave::Overdrive => 1,
            Wave::Upright => 5,
            _ => 0,
        };
        for _ in 0..smoothing {
            let copy = string.clone();
            for k in 0..period {
                string[k] = 0.5 * (copy[k] + copy[(k + 1) % period]);
            }
        }
    }
    let mut string_index = 0usize;
    let mut string_last = 0.0f32;
    let (mut allpass_x, mut allpass_y) = (0.0f32, 0.0f32);
    let string_decay: f32 = match note.wave {
        Wave::Harp => 0.9985,
        Wave::Guitar => 0.998,
        Wave::Overdrive => 0.9997,
        Wave::Upright => 0.997,
        Wave::Harpsichord => 0.9975,
        _ => 0.996,
    };
    let mut tone_filter = 0.0f64;
    let mut tone_filter2 = 0.0f64;
    let drive_alpha = 1.0 - (-2.0 * PI * 2800.0 / sr).exp();

    // Choir: harmonic amplitudes shaped by "aah" vowel formants
    let choir_harmonics: Vec<(f64, f64)> = if note.wave == Wave::Choir {
        let formants = [(700.0, 130.0, 1.0), (1220.0, 150.0, 0.5), (2600.0, 250.0, 0.25)];
        let mut h = Vec::new();
        let mut k = 1.0;
        while k * f < 6000.0 && k <= 40.0 {
            let freq = k * f;
            let amp: f64 = formants.iter().map(|(fc, bw, g)| g * (-((freq - fc) / bw).powi(2) / 2.0).exp()).sum::<f64>() + 0.02 / k;
            h.push((k, amp));
            k += 1.0;
        }
        let total: f64 = h.iter().map(|(_, a)| a).sum::<f64>().max(1e-6);
        h.into_iter().map(|(k, a)| (k, a / total)).collect()
    } else {
        Vec::new()
    };

    let mut lowpass = 0.0f64;
    let mut breath = 0.0f64;
    let base_cutoff = match note.wave {
        Wave::Strings => (f * 5.0).min(6000.0),
        Wave::Lead => (f * 8.0).min(9000.0),
        _ => (f * 6.0).min(9000.0),
    };
    let mut alpha = 1.0 - (-2.0 * PI * base_cutoff / sr).exp();
    let saw = |p: f64| 2.0 * (p / (2.0 * PI)).fract() - 1.0;
    let square = |p: f64| if p.sin() >= 0.0 { 1.0 } else { -1.0 };

    let mut phase = 0.0f64;
    for i in 0..n {
        let t = i as f64 / sr;
        // Gentle vibrato that only arrives on held notes (about ±4 cents).
        // The frequency wobbles and the phase integrates it: multiplying the
        // accumulated phase instead makes the pitch drift further over time.
        let vibrato_depth = match note.wave {
            Wave::Strings | Wave::Flute | Wave::Choir | Wave::Sax => 0.0023 * ((t - 0.35) / 0.5).clamp(0.0, 1.0),
            Wave::Lead => 0.0018 * ((t - 0.3) / 0.4).clamp(0.0, 1.0),
            _ => 0.0,
        };
        // No vibrato (most voices, and every voice's first moments): the wobble term
        // is 0 * sin(..) = 0, so leave the sine out (same frequency, bit for bit).
        let instantaneous = if vibrato_depth == 0.0 { f } else { f * (1.0 + vibrato_depth * (2.0 * PI * 5.0 * t).sin()) };
        if i > 0 {
            phase += 2.0 * PI * instantaneous / sr;
        }

        let raw = match note.wave {
            Wave::Sine | Wave::Sub => phase.sin(),
            Wave::Bass808 => {
                // a sine whose pitch drops into place (the punch), a long decay, and
                // a little saturation so it is heard on small speakers too
                let drop = 0.35 * (-t * 40.0).exp();
                let body = (phase + drop * (2.0 * PI * 30.0 * t).sin() * 4.0).sin();
                let click = if t < 0.004 { noise.next() as f64 * 0.3 * (1.0 - t / 0.004) } else { 0.0 };
                ((body * 1.8).tanh() * 0.85 + click) * (0.35 + 0.65 * (-t * 0.9).exp())
            }
            Wave::Triangle => 2.0 * saw(phase).abs() - 1.0,
            Wave::Square => square(phase) * 0.6,
            Wave::Saw => saw(phase) * 0.6,
            Wave::Lead => (0.5 * saw(phase) + 0.5 * square(phase * 1.003)) * 0.55,
            Wave::Piano => {
                (phase.sin() + 0.45 * (2.0 * phase).sin() * (-t * 3.0).exp() + 0.2 * (3.0 * phase).sin() * (-t * 5.0).exp())
                    * (-t * 1.8).exp()
                    * 0.75
            }
            Wave::Organ => 0.6 * phase.sin() + 0.3 * (2.0 * phase).sin() + 0.15 * (3.0 * phase).sin() + 0.08 * (4.0 * phase).sin(),
            Wave::Bass => {
                let body = phase.sin() + 0.35 * (2.0 * phase).sin();
                (body * 1.4).tanh() * (0.6 + 0.4 * (-t * 6.0).exp())
            }
            Wave::Bell => {
                let index = 2.2 * (-t * 2.5).exp();
                (phase + (3.5 * phase).sin() * index).sin() * (-t * 1.4).exp()
            }
            Wave::Celesta => {
                let body = phase.sin() + 0.35 * (4.0 * phase).sin() * (-t * 9.0).exp() + 0.15 * (2.76 * phase).sin() * (-t * 6.0).exp();
                body * (-t * 2.6).exp() * 0.8
            }
            Wave::Pad => {
                let detune = |cents: f64| saw(phase * 2f64.powf(cents / 1200.0));
                (detune(-6.0) + detune(0.0) + detune(6.0)) / 3.0 * 0.8
            }
            Wave::Strings => {
                let detune = |cents: f64| saw(phase * 2f64.powf(cents / 1200.0));
                (detune(-7.0) + detune(-2.5) + detune(2.5) + detune(7.0)) / 4.0 * 0.85
            }
            Wave::Brass => {
                // the filter blooms as the note is blown, then settles
                let bloom = (t / 0.03).min(1.0) * (0.7 + 0.3 * (-t * 8.0).exp());
                let cutoff = (f * (1.2 + 4.5 * bloom)).min(7000.0);
                alpha = 1.0 - (-2.0 * PI * cutoff / sr).exp();
                let scoop = 1.0 - 0.012 * (-t * 40.0).exp();
                (saw(phase * scoop) + saw(phase * scoop * 1.0035)) * 0.4
            }
            Wave::Flute => {
                breath += 0.05 * (noise.next() as f64 - breath);
                phase.sin() + 0.12 * (2.0 * phase).sin() + breath * 0.6 * (-t * 4.0).exp().max(0.25)
            }
            Wave::Choir => choir_harmonics.iter().map(|(k, a)| a * (k * phase).sin()).sum::<f64>() * 1.6,
            Wave::EPiano => {
                // FM tine: bright attack that mellows, with a gentle tremolo
                let index = 1.4 * (-t * 3.0).exp() + 0.2;
                let tine = (phase + index * phase.sin()).sin();
                let bark = 0.15 * (14.0 * phase).sin() * (-t * 25.0).exp();
                let tremolo = 1.0 - 0.04 * (1.0 - (2.0 * PI * 4.5 * t).cos()) / 2.0;
                (tine + bark) * (-t * 1.1).exp() * tremolo * 0.8
            }
            Wave::Vibes => {
                let body = phase.sin() + 0.25 * (4.0 * phase).sin() * (-t * 4.0).exp();
                let tremolo = 1.0 - 0.08 * (1.0 - (2.0 * PI * 4.0 * t).cos()) / 2.0;
                body * (-t * 1.1).exp() * tremolo * 0.8
            }
            Wave::Marimba => {
                let body = phase.sin() + 0.3 * (4.0 * phase).sin() * (-t * 22.0).exp() + 0.1 * (10.0 * phase).sin() * (-t * 40.0).exp();
                body * (-t * 6.0).exp()
            }
            Wave::Sax => {
                breath += 0.08 * (noise.next() as f64 - breath);
                let reed = 0.7 * saw(phase) + 0.3 * square(phase);
                let cutoff = (f * (1.8 + 1.4 * (t / 0.08).min(1.0))).min(4200.0);
                alpha = 1.0 - (-2.0 * PI * cutoff / sr).exp();
                reed * 0.7 + breath * 0.25
            }
            Wave::Pluck | Wave::Harp | Wave::Guitar | Wave::Overdrive | Wave::Upright | Wave::Harpsichord => {
                let len = string.len();
                let value = string[string_index];
                // two-point average (the string's damping), then the tuning allpass
                let averaged = 0.5 * (value + string_last) * string_decay;
                string_last = value;
                let tuned = allpass_c * averaged + allpass_x - allpass_c * allpass_y;
                allpass_x = averaged;
                allpass_y = tuned;
                string[string_index] = tuned;
                string_index = (string_index + 1) % len;
                let v = value as f64;
                match note.wave {
                    Wave::Harp => v * 1.4,
                    Wave::Upright => {
                        // woody low end: string plus a little sine body
                        v * 1.6 + 0.4 * phase.sin() * (-t * 5.0).exp()
                    }
                    Wave::Overdrive => {
                        // driven into soft clipping, then a two-pole "cabinet"
                        // rolls off the fizz; a little clean string keeps the pick
                        let driven = (v * 4.5).tanh() * 0.8 + v * 0.2;
                        tone_filter += drive_alpha * (driven - tone_filter);
                        tone_filter2 += drive_alpha * (tone_filter - tone_filter2);
                        tone_filter2 * 0.75
                    }
                    Wave::Harpsichord => v * 0.9,
                    _ => v,
                }
            }
        };
        let filtered = match note.wave {
            Wave::Saw | Wave::Square | Wave::Pad | Wave::Strings | Wave::Brass | Wave::Lead | Wave::Sax => {
                lowpass += alpha * (raw - lowpass);
                lowpass
            }
            _ => raw,
        };
        // The rise and the fall multiply, so a note shorter than its `attack` still fades
        // out from wherever it got to instead of being cut off mid-rise (or rising on).
        let rise = (t.min(hold) / attack).min(1.0);
        let fall = if t < hold {
            1.0
        } else if t < hold + release + ring {
            let rel = if ring > 0.0 { release + ring } else { release };
            (1.0 - (t - hold) / rel).max(0.0)
        } else {
            0.0
        };
        let env = rise * fall;
        out.push((filtered * env * 0.28 * note.volume as f64) as f32);
    }
    out
}

/// Choose a recorded drum hit for a hit of loudness `gain` (x = 1, X = 1.35,
/// o = 0.45): the hard layer for accents, the soft one for ghost notes,
/// cycling through each layer's recordings. Returns the audio and the gain to
/// apply (layers carry their own loudness, so they need little scaling).
fn pick_drum_layer(
    layers: &crate::sampler::DrumLayers,
    gain: f32,
    instrument: &str,
    counter: &mut HashMap<(String, usize), usize>,
) -> Option<(Arc<Vec<i16>>, u32, f32)> {
    let wanted = if gain >= 1.2 {
        2
    } else if gain <= 0.6 {
        0
    } else {
        1
    };
    let lists = [&layers.soft, &layers.normal, &layers.hard];
    let (band, scale) = if !lists[wanted].is_empty() {
        (wanted, 1.0)
    } else if !layers.normal.is_empty() {
        (1, gain)
    } else {
        let band = (0..3).find(|b| !lists[*b].is_empty())?;
        (band, gain)
    };
    let list = lists[band];
    let n = counter.entry((instrument.to_string(), band)).or_insert(0);
    let choice = list[*n % list.len()].clone();
    *n += 1;
    Some((choice.0, choice.1, scale))
}

/// Gentle bus compression: evens out the hits and glues the kit together.
/// Threshold sits 12 dB under the bus peak, ratio 3:1, fast attack, short release,
/// with make-up gain so the peak level is kept.
/// The drum-bus compressor on both channels at once (one gain for both, so the
/// kit does not lean left or right when it compresses).
/// `follow` (what the drums send to the hall and the echo) gets the same gain.
pub(crate) fn compress_stereo(left: &mut [f32], right: &mut [f32], follow: &mut [&mut Vec<f32>], sample_rate: u32) -> (f32, f32) {
    let n = left.len().max(right.len());
    let at = |b: &[f32], i: usize| b.get(i).copied().unwrap_or(0.0);
    let peak = (0..n).fold(0.0f32, |m, i| m.max(at(left, i).abs()).max(at(right, i).abs()));
    if peak < 1e-6 {
        return (0.0, 1.0);
    }
    let threshold = peak * 0.25;
    let ratio = 3.0f32;
    let sr = sample_rate as f32;
    let attack = (-1.0 / (0.002 * sr)).exp();
    let release = (-1.0 / (0.08 * sr)).exp();
    let mut envelope = 0.0f32;
    let mut out_peak = 0.0f32;
    for i in 0..n {
        let level = at(left, i).abs().max(at(right, i).abs());
        let coeff = if level > envelope { attack } else { release };
        envelope = coeff * envelope + (1.0 - coeff) * level;
        let gain = if envelope > threshold { threshold * (envelope / threshold).powf(1.0 / ratio) / envelope } else { 1.0 };
        if let Some(s) = left.get_mut(i) {
            *s *= gain;
            out_peak = out_peak.max(s.abs());
        }
        if let Some(s) = right.get_mut(i) {
            *s *= gain;
            out_peak = out_peak.max(s.abs());
        }
        for f in follow.iter_mut() {
            if let Some(s) = f.get_mut(i) {
                *s *= gain;
            }
        }
    }
    let makeup = if out_peak > 1e-6 { peak / out_peak } else { 1.0 };
    left.iter_mut().chain(right.iter_mut()).for_each(|s| *s *= makeup);
    follow.iter_mut().for_each(|f| f.iter_mut().for_each(|s| *s *= makeup));
    (threshold, makeup)
}

#[allow(dead_code)]
fn compress(buffer: &mut [f32], sample_rate: u32) {
    let peak = buffer.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak < 1e-6 {
        return;
    }
    let threshold = peak * 0.25;
    let ratio = 3.0f32;
    let sr = sample_rate as f32;
    let attack = (-1.0 / (0.002 * sr)).exp();
    let release = (-1.0 / (0.08 * sr)).exp();
    let mut envelope = 0.0f32;
    let mut out_peak = 0.0f32;
    for s in buffer.iter_mut() {
        let level = s.abs();
        let coeff = if level > envelope { attack } else { release };
        envelope = coeff * envelope + (1.0 - coeff) * level;
        if envelope > threshold {
            let over = envelope / threshold;
            let reduced = threshold * over.powf(1.0 / ratio);
            *s *= reduced / envelope;
        }
        out_peak = out_peak.max(s.abs());
    }
    if out_peak > 1e-6 {
        let makeup = peak / out_peak;
        buffer.iter_mut().for_each(|s| *s *= makeup);
    }
}

/// Sidechain ducking: on each kick the music dips by up to `amount` (1 = -12 dB)
/// within 5 ms and comes back over about 150 ms.
fn duck(buffer: &mut [f32], kicks: &[f64], amount: f32, sample_rate: u32) {
    let sr = sample_rate as f64;
    let depth = amount.clamp(0.0, 1.0) * 0.75;
    let mut kicks: Vec<f64> = kicks.to_vec();
    kicks.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut next = 0;
    let mut last: Option<f64> = None;
    for (i, s) in buffer.iter_mut().enumerate() {
        let t = i as f64 / sr;
        while next < kicks.len() && kicks[next] <= t {
            last = Some(kicks[next]);
            next += 1;
        }
        let since = match last {
            Some(k) => t - k,
            None => continue,
        };
        let shape = if since < 0.005 { since / 0.005 } else { (-(since - 0.005) / 0.05).exp() };
        *s *= 1.0 - depth * shape as f32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn test_save_file_never_writes_through_a_link() {
        use std::io::Write;
        let base = std::env::temp_dir().join(format!("salt_save_file_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let victim = base.join("victim.txt");
        std::fs::write(&victim, "keep").unwrap();
        let link = base.join("song.wav");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        for overwrite in [true, false] {
            assert!(save_file(&link, overwrite, |f| f.write_all(b"new")).unwrap_err().contains("symbolic link"));
        }
        // A dangling link is not a free name either.
        let dangling = base.join("new.slt");
        std::os::unix::fs::symlink(base.join("nowhere.txt"), &dangling).unwrap();
        assert!(save_file(&dangling, false, |f| f.write_all(b"new")).is_err());
        assert!(!base.join("nowhere.txt").exists());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
        // A plain file is replaced whole, and no partial file is left behind.
        let plain = base.join("plain.txt");
        std::fs::write(&plain, "old text that is longer").unwrap();
        save_file(&plain, true, |f| f.write_all(b"new")).unwrap();
        assert_eq!(std::fs::read_to_string(&plain).unwrap(), "new");
        assert!(save_file(&plain, false, |f| f.write_all(b"x")).unwrap_err().contains("exists already"));
        assert!(save_file(&plain, true, |_| Err(std::io::Error::other("full disk"))).is_err());
        assert_eq!(std::fs::read_to_string(&plain).unwrap(), "new");
        let left: Vec<_> =
            std::fs::read_dir(&base).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".part")).collect();
        assert!(left.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_section_new() {
        let section = Section::new("test".to_string(), (4.0, 4.0), 120.0);
        assert_eq!(section.name, "test");
        assert_eq!(section.time_signature, (4.0, 4.0));
        assert_eq!(section.bpm, 120.0);
        assert_eq!(section.loop_amount, 1);
        assert!(section.instrument_events.is_empty());
    }

    #[test]
    fn test_music_engine_new() {
        let engine = MusicEngine::new();
        assert_eq!(engine.bpm, 120.0);
        assert_eq!(engine.time_signature, (4.0, 4.0));
        assert_eq!(engine.loop_amount, 1);
        assert!(engine.sections.is_empty());
        assert!(engine.current_section.is_none());
        assert!(engine.play_order.is_empty());
        assert!(engine.samples.is_empty());
    }

    #[test]
    fn test_music_engine_set_bpm() {
        let mut engine = MusicEngine::new();
        engine.set_bpm(140.0);
        assert_eq!(engine.bpm, 140.0);
    }

    #[test]
    fn test_music_engine_set_time_signature() {
        let mut engine = MusicEngine::new();
        engine.set_time_signature(3.0, 4.0);
        assert_eq!(engine.time_signature, (3.0, 4.0));
    }

    #[test]
    fn test_music_engine_set_loop_amount() {
        let mut engine = MusicEngine::new();
        engine.set_loop_amount(5.0);
        assert_eq!(engine.loop_amount, 5);
    }

    #[test]
    fn test_music_engine_add_section() {
        let mut engine = MusicEngine::new();
        engine.add_section("intro".to_string());

        assert!(engine.sections.contains_key("intro"));
        assert_eq!(engine.current_section, Some("intro".to_string()));

        let section = &engine.sections["intro"];
        assert_eq!(section.name, "intro");
        assert_eq!(section.time_signature, (4.0, 4.0));
        assert_eq!(section.bpm, 120.0);
    }

    #[test]
    fn test_music_engine_end_section() {
        let mut engine = MusicEngine::new();
        engine.add_section("intro".to_string());
        assert_eq!(engine.current_section, Some("intro".to_string()));

        engine.end_section();
        assert!(engine.current_section.is_none());
    }

    #[test]
    fn test_music_engine_add_instrument_event() {
        let mut engine = MusicEngine::new();
        engine.add_section("intro".to_string());
        engine.add_instrument_event("kick", 1.0);
        engine.add_instrument_event("kick", 3.0);
        engine.add_instrument_event("snare", 2.0);

        let section = &engine.sections["intro"];
        assert_eq!(section.instrument_events.get("kick").unwrap(), &vec![(1.0, 4.0), (3.0, 4.0)]);
        assert_eq!(section.instrument_events.get("snare").unwrap(), &vec![(2.0, 4.0)]);
    }

    #[test]
    fn test_music_engine_add_instrument_event_no_current_section() {
        let mut engine = MusicEngine::new();
        engine.add_instrument_event("kick", 1.0);
        assert!(engine.sections.is_empty());
    }

    #[test]
    fn test_music_engine_play_section() {
        let mut engine = MusicEngine::new();
        engine.add_section("intro".to_string());
        engine.end_section();

        engine.play_section("intro");
        assert_eq!(engine.play_order, vec!["intro"]);

        engine.play_section("intro"); // Should add duplicate
        assert_eq!(engine.play_order, vec!["intro", "intro"]);
    }

    #[test]
    fn test_music_engine_play_nonexistent_section() {
        let mut engine = MusicEngine::new();
        engine.play_section("nonexistent");
        assert!(engine.play_order.is_empty());
    }

    #[test]
    fn test_music_engine_set_sample() {
        let mut engine = MusicEngine::new();
        let sample_data = vec![0.1, 0.2, 0.3];
        engine.set_sample("kick", sample_data.clone());

        assert_eq!(engine.samples.get("kick").unwrap(), &sample_data);
    }

    #[test]
    fn test_music_engine_get_sample() {
        let mut engine = MusicEngine::new();
        let sample_data = vec![0.1, 0.2, 0.3];
        engine.set_sample("kick", sample_data.clone());

        assert_eq!(engine.get_sample("kick"), Some(&sample_data));
        assert_eq!(engine.get_sample("nonexistent"), None);
    }

    #[test]
    fn test_music_engine_set_current_section_loop() {
        let mut engine = MusicEngine::new();
        engine.add_section("intro".to_string());
        engine.set_current_section_loop(3.0);

        let section = &engine.sections["intro"];
        assert_eq!(section.loop_amount, 3);
    }

    #[test]
    fn test_music_engine_set_current_section_loop_no_current_section() {
        let mut engine = MusicEngine::new();
        engine.set_current_section_loop(3.0);
    }

    #[test]
    fn test_music_engine_set_current_section_time_signature() {
        let mut engine = MusicEngine::new();
        engine.add_section("intro".to_string());
        engine.set_current_section_time_signature(6.0, 8.0);

        let section = &engine.sections["intro"];
        assert_eq!(section.time_signature, (6.0, 8.0));
    }

    #[test]
    fn test_music_engine_set_current_section_bpm() {
        let mut engine = MusicEngine::new();
        engine.add_section("intro".to_string());
        engine.set_current_section_bpm(160.0);

        let section = &engine.sections["intro"];
        assert_eq!(section.bpm, 160.0);
    }

    #[test]
    fn test_music_engine_multiple_sections() {
        let mut engine = MusicEngine::new();

        engine.add_section("intro".to_string());
        engine.add_instrument_event("kick", 1.0);
        engine.add_instrument_event("snare", 3.0);
        engine.end_section();

        engine.add_section("verse".to_string());
        for beat in 1..=4 {
            engine.add_instrument_event("hihat", beat as f64);
        }
        engine.end_section();

        engine.play_section("intro");
        engine.play_section("verse");

        assert_eq!(engine.sections.len(), 2);
        assert_eq!(engine.play_order, vec!["intro", "verse"]);

        let intro = &engine.sections["intro"];
        let verse = &engine.sections["verse"];

        assert_eq!(intro.instrument_events.get("kick").unwrap(), &vec![(1.0, 4.0)]);
        assert_eq!(intro.instrument_events.get("snare").unwrap(), &vec![(3.0, 4.0)]);
        assert_eq!(verse.instrument_events.get("hihat").unwrap(), &vec![(1.0, 4.0), (2.0, 4.0), (3.0, 4.0), (4.0, 4.0)]);
    }

    #[test]
    fn test_section_clone() {
        let section = Section::new("test".to_string(), (4.0, 4.0), 120.0);
        let cloned = section.clone();

        assert_eq!(section.name, cloned.name);
        assert_eq!(section.time_signature, cloned.time_signature);
        assert_eq!(section.bpm, cloned.bpm);
        assert_eq!(section.loop_amount, cloned.loop_amount);
        assert_eq!(section.instrument_events, cloned.instrument_events);
    }

    #[test]
    fn test_instrument_events_with_mixed_divisions() {
        let mut engine = MusicEngine::new();
        engine.set_division(8.0);
        engine.add_section("intro".to_string());
        engine.add_instrument_event("snare", 1.0);
        engine.add_instrument_event("snare", 3.0);
        engine.set_current_section_division(16.0);
        engine.add_instrument_event("kick", 2.0);
        engine.add_instrument_event("kick", 4.0);
        let section = &engine.sections["intro"];
        assert_eq!(section.instrument_events.get("snare").unwrap(), &vec![(1.0, 8.0), (3.0, 8.0)]);
        assert_eq!(section.instrument_events.get("kick").unwrap(), &vec![(2.0, 16.0), (4.0, 16.0)]);
    }

    // ---- rendering ----------------------------------------------------------

    fn onsets(samples: &[f32], sample_rate: u32) -> Vec<f64> {
        // Times where the signal jumps from near-silence to audible.
        let mut out = Vec::new();
        let mut quiet_for = usize::MAX;
        for (i, s) in samples.iter().enumerate() {
            if s.abs() > 0.05 {
                if quiet_for > (sample_rate as usize / 20) {
                    out.push(i as f64 / sample_rate as f64);
                }
                quiet_for = 0;
            } else {
                quiet_for = quiet_for.saturating_add(1);
            }
        }
        out
    }

    #[test]
    fn test_every_beat_is_rendered_on_time() {
        // Regression: the old callback only fired beats that landed within 1µs
        // of an audio frame, so beats 2-4 were usually silent.
        let mut engine = MusicEngine::new();
        engine.set_bpm(60.0);
        engine.add_section("a".to_string());
        for beat in 1..=4 {
            engine.add_instrument_event("kick", beat as f64);
        }
        engine.end_section();
        let song = engine.render(8000, false);
        let found = onsets(&song.mono(), 8000);
        assert_eq!(found.len(), 4, "{:?}", found);
        for (i, t) in found.iter().enumerate() {
            assert!((t - i as f64).abs() < 0.01, "beat {} at {}", i + 1, t);
        }
    }

    #[test]
    fn test_play_order_is_respected_and_repeats_work() {
        let mut engine = MusicEngine::new();
        engine.set_bpm(120.0);
        for name in ["b", "a"] {
            engine.add_section(name.to_string());
            engine.add_instrument_event("kick", 1.0);
            engine.end_section();
        }
        for name in ["a", "b", "a"] {
            engine.play_section(name);
        }
        let song = engine.render(8000, false);
        let order: Vec<&str> = song.timeline.iter().map(|e| e.section.as_str()).collect();
        assert_eq!(order, vec!["a", "b", "a"]);
        assert!((song.arrangement_seconds - 6.0).abs() < 1e-9);
    }

    #[test]
    fn test_melody_extends_section_length() {
        let mut engine = MusicEngine::new();
        engine.set_bpm(120.0);
        engine.add_section("m".to_string());
        // 10 beats of notes = 3 bars of 4/4
        engine.add_note(NoteEvent {
            start: 0.0,
            duration: 10.0,
            frequency: 440.0,
            wave: Wave::Sine,
            volume: 1.0,
            sampler: None,
            synth: None,
            glide: Vec::new(),
            velocity: 80.0,
            velocity_end: 80.0,
            attack: None,
            release: None,
            layer: 0,
            effects: Default::default(),
            snes: 0.0,
            pan: None,
        });
        engine.end_section();
        assert!((engine.duration_seconds() - 6.0).abs() < 1e-9);
    }

    #[test]
    fn test_seamless_loop_has_exact_length() {
        let mut engine = MusicEngine::new();
        engine.set_bpm(120.0);
        engine.reverb = 0.5;
        engine.add_section("m".to_string());
        engine.add_note(NoteEvent {
            start: 3.5,
            duration: 0.5,
            frequency: 440.0,
            wave: Wave::Bell,
            volume: 1.0,
            sampler: None,
            synth: None,
            glide: Vec::new(),
            velocity: 80.0,
            velocity_end: 80.0,
            attack: None,
            release: None,
            layer: 0,
            effects: Default::default(),
            snes: 0.0,
            pan: None,
        });
        engine.end_section();
        let song = engine.render(8000, true);
        assert_eq!(song.mono().len(), 2 * 8000);
        // The bell rings past the end of the bar, so the start must hear its tail.
        assert!(song.mono()[..400].iter().any(|s| s.abs() > 1e-3));
    }

    #[test]
    fn test_scale_degrees() {
        let c = Scale::c_major();
        assert_eq!(c.degree_to_midi(1, 4), 60);
        assert_eq!(c.degree_to_midi(3, 4), 64);
        assert_eq!(c.degree_to_midi(8, 4), 72);
        assert_eq!(c.degree_to_midi(0, 4), 59);
        let a_minor = Scale::parse("AMinor").unwrap();
        assert_eq!(a_minor.degree_to_midi(1, 4), 69);
        assert_eq!(Scale::parse("Bb_dorian").unwrap().root, 10);
        assert_eq!(Scale::parse("Fs_harmonic_minor").unwrap().root, 6);
        assert_eq!(Scale::parse("DHarmonicMinor").unwrap().intervals[6], 11);
        assert!(Scale::parse("HMajor").is_none());
    }

    #[test]
    fn test_bar_length_follows_time_signature() {
        assert_eq!(quarters_per_bar((4.0, 4.0)), 4.0);
        assert_eq!(quarters_per_bar((3.0, 4.0)), 3.0);
        assert_eq!(quarters_per_bar((6.0, 8.0)), 3.0);
        assert_eq!(quarters_per_bar((7.0, 8.0)), 3.5);
        assert_eq!(quarters_per_bar((5.0, 4.0)), 5.0);
        let mut engine = MusicEngine::new();
        engine.set_bpm(60.0);
        engine.set_time_signature(6.0, 8.0);
        engine.add_section("jig".to_string());
        engine.add_instrument_event("kick", 1.0);
        engine.end_section();
        // One bar of 6/8 at 60 quarter-note bpm is 3 seconds.
        assert!((engine.duration_seconds() - 3.0).abs() < 1e-9);
    }

    #[test]
    fn test_default_drum_steps_follow_time_signature() {
        // Regression: beats were always quarters of the bar, so in 3/4 beat 2
        // landed at 1/4 of the bar instead of 1/3.
        let mut engine = MusicEngine::new();
        engine.set_bpm(60.0);
        engine.set_time_signature(3.0, 4.0);
        engine.add_section("waltz".to_string());
        for beat in 1..=3 {
            engine.add_instrument_event("kick", beat as f64);
        }
        engine.end_section();
        let song = engine.render(8000, false);
        let found = onsets(&song.mono(), 8000);
        assert_eq!(found.len(), 3, "{:?}", found);
        for (i, t) in found.iter().enumerate() {
            assert!((t - i as f64).abs() < 0.01, "beat {} at {}", i + 1, t);
        }
        // 6/8: six eighth-note steps per bar
        let mut engine = MusicEngine::new();
        engine.set_time_signature(6.0, 8.0);
        engine.add_section("jig".to_string());
        engine.add_instrument_event("kick", 4.0);
        assert_eq!(engine.sections["jig"].instrument_events["kick"], vec![(4.0, 6.0)]);
    }

    #[test]
    fn test_swing_moves_offbeat_eighths() {
        assert_eq!(swing_beat(1.0, 0.66), 1.0);
        assert!((swing_beat(1.5, 0.66) - 1.66).abs() < 1e-9);
        assert!((swing_beat(2.25, 0.66) - 2.33).abs() < 1e-9);
        assert_eq!(swing_beat(1.5, 0.5), 1.5);
        let mut engine = MusicEngine::new();
        engine.set_bpm(60.0);
        engine.swing = 0.75;
        engine.add_section("s".to_string());
        engine.set_current_section_division(8.0);
        engine.add_instrument_event("kick", 1.0);
        engine.add_instrument_event("kick", 2.0);
        engine.end_section();
        let song = engine.render(8000, false);
        let found = onsets(&song.mono(), 8000);
        assert!((found[1] - 0.75).abs() < 0.01, "{:?}", found);
    }

    #[test]
    fn test_every_instrument_makes_sound() {
        for name in Wave::names() {
            let wave = Wave::parse(name).unwrap();
            let note = NoteEvent {
                start: 0.0,
                duration: 1.0,
                frequency: 220.0,
                wave,
                volume: 1.0,
                sampler: None,
                synth: None,
                glide: Vec::new(),
                velocity: 80.0,
                velocity_end: 80.0,
                attack: None,
                release: None,
                layer: 0,
                effects: Default::default(),
                snes: 0.0,
                pan: None,
            };
            let samples = render_note(&note, 0.5, 22_050);
            let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!(samples.iter().all(|s| s.is_finite()), "{} produced NaN", name);
            assert!(peak > 0.02 && peak < 1.0, "{} peak {}", name, peak);
        }
        for drum in drum_names() {
            let samples = synthesize_drum(drum, 22_050);
            let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!(samples.iter().all(|s| s.is_finite()), "{} produced NaN", drum);
            assert!(peak > 0.02 && peak < 1.5, "{} peak {}", drum, peak);
        }
    }

    /// Estimated pitch (in cents relative to `reference` Hz) of a window, by autocorrelation.
    fn cents_at(samples: &[f32], sample_rate: f64, start: f64, reference: f64) -> f64 {
        let a = (start * sample_rate) as usize;
        let seg = &samples[a..a + (0.08 * sample_rate) as usize];
        let ac = |lag: usize| -> f64 { (0..seg.len() - lag).map(|i| seg[i] as f64 * seg[i + lag] as f64).sum() };
        let (lo, hi) = ((sample_rate / (reference * 1.5)) as usize, (sample_rate / (reference / 1.5)) as usize);
        let best = (lo..hi).max_by(|x, y| ac(*x).partial_cmp(&ac(*y)).unwrap()).unwrap();
        let (y0, y1, y2) = (ac(best - 1), ac(best), ac(best + 1));
        let lag = best as f64 + 0.5 * (y0 - y2) / (y0 - 2.0 * y1 + y2);
        1200.0 * (sample_rate / lag / reference).log2()
    }

    #[test]
    fn test_held_notes_stay_in_tune() {
        // Regression: vibrato multiplied the accumulated phase, so a held note
        // drifted by several semitones; and string models were up to 17 cents off.
        let sr = 22_050.0;
        for wave in [Wave::Strings, Wave::Flute, Wave::Choir, Wave::Guitar, Wave::Harp, Wave::Upright, Wave::Harpsichord] {
            let note = NoteEvent {
                start: 0.0,
                duration: 4.0,
                frequency: 440.0,
                wave,
                volume: 1.0,
                sampler: None,
                synth: None,
                glide: Vec::new(),
                velocity: 80.0,
                velocity_end: 80.0,
                attack: None,
                release: None,
                layer: 0,
                effects: Default::default(),
                snes: 0.0,
                pan: None,
            };
            let samples = render_note(&note, 3.0, sr as u32);
            for t in [0.1, 1.0, 2.5] {
                let a = (t * sr) as usize;
                let peak = samples[a..a + 2000].iter().fold(0.0f32, |m, s| m.max(s.abs()));
                if peak < 0.01 {
                    continue; // decayed to near silence: nothing to measure
                }
                let cents = cents_at(&samples, sr, t, 440.0);
                assert!(cents.abs() < 8.0, "{:?} is {:.1} cents off at {}s", wave, cents, t);
            }
        }
    }

    #[test]
    fn test_slides_reach_the_next_pitch_on_time() {
        // A4 for one beat, sliding into E5 (a fifth up) for one beat, at 60 bpm.
        let mut engine = MusicEngine::new();
        engine.set_bpm(60.0);
        engine.add_section("s".to_string());
        engine.add_note(NoteEvent {
            start: 0.0,
            duration: 2.0,
            frequency: 440.0,
            wave: Wave::Sine,
            volume: 1.0,
            sampler: None,
            synth: None,
            glide: vec![(1.0, 659.26)],
            velocity: 80.0,
            velocity_end: 80.0,
            attack: None,
            release: None,
            layer: 0,
            effects: Default::default(),
            snes: 0.0,
            pan: None,
        });
        engine.end_section();
        let song = engine.render(22_050, false);
        let sr = 22_050.0;
        let before = cents_at(&song.mono(), sr, 0.5, 440.0);
        let after = cents_at(&song.mono(), sr, 1.4, 659.26);
        assert!(before.abs() < 10.0, "holds A4 first: {:.1} cents", before);
        assert!(after.abs() < 10.0, "arrives at E5: {:.1} cents", after);
        // one continuous voice: no new attack, so no gap in level at the slide
        let level = |t: f64| {
            let a = (t * sr) as usize;
            song.mono()[a..a + 400].iter().fold(0.0f32, |m, s| m.max(s.abs()))
        };
        assert!(level(1.0) > 0.5 * level(0.8), "the note keeps sounding through the slide");
        assert!((glide_ratio(0.5, 440.0, &[(1.0, 880.0)]) - 1.0).abs() < 1e-9);
        assert!((glide_ratio(1.2, 440.0, &[(1.0, 880.0)]) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn test_humanize_is_repeatable_and_changes_timing() {
        let song = |h: f64| {
            let mut engine = MusicEngine::new();
            engine.humanize = h;
            engine.add_section("a".to_string());
            for i in 0..8 {
                engine.add_note(NoteEvent {
                    start: i as f64 * 0.5,
                    duration: 0.25,
                    frequency: 440.0,
                    wave: Wave::Pluck,
                    volume: 1.0,
                    sampler: None,
                    synth: None,
                    glide: Vec::new(),
                    velocity: 80.0,
                    velocity_end: 80.0,
                    attack: None,
                    release: None,
                    layer: 0,
                    effects: Default::default(),
                    snes: 0.0,
                    pan: None,
                });
            }
            engine.end_section();
            engine.render(22_050, false).mono()
        };
        assert_eq!(song(0.5), song(0.5));
        assert_ne!(song(0.0), song(0.5));
    }

    #[test]
    fn test_velocity_changes_loudness() {
        let peak = |v: f32| {
            let mut engine = MusicEngine::new();
            engine.add_section("a".to_string());
            engine.add_note(NoteEvent {
                start: 0.0,
                duration: 1.0,
                frequency: 440.0,
                wave: Wave::Sine,
                volume: 1.0,
                sampler: None,
                synth: None,
                glide: Vec::new(),
                velocity: v,
                velocity_end: v,
                attack: None,
                release: None,
                layer: 0,
                effects: Default::default(),
                snes: 0.0,
                pan: None,
            });
            engine.add_note(NoteEvent {
                start: 0.0,
                duration: 1.0,
                frequency: 220.0,
                wave: Wave::Sine,
                volume: 1.0,
                sampler: None,
                synth: None,
                glide: Vec::new(),
                velocity: 80.0,
                velocity_end: 80.0,
                attack: None,
                release: None,
                layer: 0,
                effects: Default::default(),
                snes: 0.0,
                pan: None,
            });
            engine.end_section();
            let samples = engine.render(22_050, false).mono();
            // Loudness of the 440 Hz note relative to the steady 220 Hz one.
            let n = 11_025;
            let (mut a, mut b) = (0.0f64, 0.0f64);
            for (i, s) in samples[2000..2000 + n].iter().enumerate() {
                let t = (i + 2000) as f64 / 22_050.0;
                a += *s as f64 * (2.0 * PI * 440.0 * t).sin();
                b += *s as f64 * (2.0 * PI * 220.0 * t).sin();
            }
            (a.abs() / b.abs()) as f32
        };
        assert!(peak(33.0) < peak(80.0) * 0.4);
        assert!(peak(112.0) > peak(80.0) * 1.4);
    }

    #[test]
    fn test_a_master_line_brings_the_render_to_its_level() {
        const SONG: &str = "@salt 1\ntempo 110\nsection a\n  piano mf q1 q3 q5 q8 | ff h5 h3 | p q1 q3 q5 q3 | w1 |\n  kick \"x...x...x...x...\"\nend\nplay a\n";
        let rms = |s: &RenderedSong| (s.left.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / s.left.len() as f64).sqrt();
        let peak = |s: &RenderedSong| s.left.iter().chain(s.right.iter()).fold(0.0f32, |m, x| m.max(x.abs()));
        let plain = stereo_render(SONG);
        assert!(plain.master.is_none());
        // `limit 6`: 6 dB into the limiter, its peaks held at -1 dBFS.
        let limited = stereo_render(&SONG.replace("tempo 110\n", "tempo 110\nmaster limit 6\n"));
        let report = limited.master.expect("a master report");
        assert!(peak(&limited) <= crate::master::CEILING + 1e-4, "peak {}", peak(&limited));
        assert!(rms(&limited) > rms(&plain) * 1.4, "{} -> {}", rms(&plain), rms(&limited));
        assert!(report.limited_db > 1.0, "{:?}", report);
        assert_eq!(limited.left.len(), plain.left.len(), "the limiter's look-ahead is taken out");
        // `loudness -16`: the render lands there.
        let loud = stereo_render(&SONG.replace("tempo 110\n", "tempo 110\nmaster compress 0.3 loudness -16\n"));
        let report = loud.master.unwrap();
        assert!((report.loudness + 16.0).abs() < 0.2, "{:?}", report);
        assert!((crate::master::loudness(&loud.left, &loud.right, loud.sample_rate) - report.loudness).abs() < 0.01);
        // Game stems (not normalised) are left as they are: the game player masters them.
        let compiled = crate::driver::compile_with(&SONG.replace("tempo 110\n", "tempo 110\nmaster limit 6\n"), None, false, None, false);
        let stem = compiled.song.render_with(22_050, &RenderOptions { normalize: false, ..RenderOptions::default() });
        assert!(stem.master.is_none());
    }

    fn stereo_render(source: &str) -> RenderedSong {
        let compiled = crate::driver::compile_with(source, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        compiled.song.render(22_050, false)
    }

    #[test]
    fn test_seating_puts_instruments_left_and_right() {
        let energy = |b: &[f32]| b.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
        let song = stereo_render("section a\n  strings pan -0.8 w1 |\nend_section\nplay a");
        assert_eq!(song.left.len(), song.right.len());
        assert!(energy(&song.left) > 4.0 * energy(&song.right), "pan -0.8 sits left");
        let middle = stereo_render("section a\n  piano w1 |\nend_section\nplay a");
        let (l, r) = (energy(&middle.left), energy(&middle.right));
        assert!((l / r - 1.0).abs() < 0.2, "a piano sits in the middle: {} {}", l, r);
    }

    #[test]
    fn test_pan_setting_errors_explain() {
        let compiled = crate::driver::compile_with("section a\n  strings pan 3 w1 |\nend_section", None, false, None, false);
        assert!(compiled.errors.iter().any(|e| e.contains("-1 (left) to 1 (right)")), "{:?}", compiled.errors);
    }

    #[test]
    fn test_legato_joins_sustained_lines_only() {
        let note = |start: f64, wave: Wave| NoteEvent {
            start,
            duration: 1.0,
            frequency: 440.0,
            wave,
            volume: 1.0,
            sampler: None,
            synth: None,
            glide: Vec::new(),
            velocity: 80.0,
            velocity_end: 80.0,
            attack: None,
            release: None,
            layer: 0,
            effects: Default::default(),
            snes: 0.0,
            pan: None,
        };
        let line = vec![note(0.0, Wave::Strings), note(1.0, Wave::Strings), note(3.0, Wave::Strings)];
        let (into, out) = legato_links(&line);
        assert_eq!(into, vec![false, true, false], "the third note follows a rest");
        assert_eq!(out, vec![true, false, false]);
        let plucked = vec![note(0.0, Wave::Harp), note(1.0, Wave::Harp)];
        assert_eq!(legato_links(&plucked).0, vec![false, false], "plucked notes are not joined");
        let chord = vec![note(0.0, Wave::Strings), note(0.0, Wave::Strings), note(1.0, Wave::Strings)];
        assert_eq!(legato_links(&chord).0, vec![false, false, false], "chords are not legato lines");
    }

    fn compiled(source: &str) -> MusicEngine {
        let compiled = crate::driver::compile_with(source, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        compiled.song
    }

    /// When `track` plays (hits and notes), in seconds to the millisecond.
    fn times_of(engine: &MusicEngine, track: &str) -> Vec<f64> {
        let plan = engine.plan(22_050, &RenderOptions::default());
        let mut times: Vec<f64> = plan
            .played
            .iter()
            .filter_map(|p| match p {
                Played::Hit { at, track: t, .. } | Played::Note { at, track: t, .. } if t == track => Some((at * 1000.0).round() / 1000.0),
                _ => None,
            })
            .collect();
        times.sort_by(f64::total_cmp);
        times
    }

    #[test]
    fn test_each_drum_line_repeats_over_its_own_written_bars() {
        // 120 bpm: a bar is 2 s. The kick fills every bar; the crash, written over four
        // bars with three silent ones, plays once.
        let engine = compiled("@salt 1\nsection a\n  kick \"x...\"\n  crash \"....|....|....|x...\"\n  ride \"x...|....\"\nend\n");
        assert_eq!(engine.section_timing("a").unwrap().bars, 4);
        assert_eq!(times_of(&engine, "kick"), vec![0.0, 2.0, 4.0, 6.0]);
        assert_eq!(times_of(&engine, "crash"), vec![6.0]);
        assert_eq!(times_of(&engine, "ride"), vec![0.0, 4.0]);
    }

    #[test]
    fn test_trailing_rests_count_toward_the_section() {
        let engine = compiled("@salt 1\nsection a\n  piano wC4 | w_ |\nend\nsection b\n  kick \"x...|....|....\"\nend\n");
        assert_eq!(engine.section_timing("a").unwrap().bars, 2);
        assert_eq!(engine.section_timing("b").unwrap().bars, 3);
    }

    #[test]
    fn test_swing_keeps_every_bar_line_in_odd_meters() {
        // 7/8 at 120 bpm: bars start at 0, 1.75 and 3.5 s.
        let engine = compiled(
            "@salt 1\nswing 0.66\ntime_signature 7/8\nsection a\n  piano qC4 qE4 qG4 eC5 | qC4 qE4 qG4 eC5 |\n  kick \"x......\"\nend\n",
        );
        assert_eq!(times_of(&engine, "kick"), vec![0.0, 1.75]);
        assert_eq!(times_of(&engine, "piano"), vec![0.0, 0.5, 1.0, 1.5, 1.75, 2.25, 2.75, 3.25]);
    }

    /// Energy from `from` seconds on (both sides).
    fn tail_energy(song: &RenderedSong, from: f64) -> f64 {
        let start = ((from * song.sample_rate as f64) as usize).min(song.left.len());
        song.left[start..].iter().chain(&song.right[start..]).map(|x| (*x as f64).powi(2)).sum()
    }

    fn raw_render(source: &str) -> RenderedSong {
        let compiled = crate::driver::compile_with(source, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        compiled.song.render_with(22_050, &RenderOptions { normalize: false, ..RenderOptions::default() })
    }

    #[test]
    fn test_a_dry_line_stays_dry_in_a_wet_song() {
        // One short note; the hall rings on after it unless the line sends nothing.
        let wet = raw_render("@salt 1\nreverb 0.6\nsection a\n  sine sA4 s_ s_ s_ q_ h_ |\nend\nplay a\n");
        let dry = raw_render("@salt 1\nreverb 0.6\nsection a\n  sine reverb 0 sA4 s_ s_ s_ q_ h_ |\nend\nplay a\n");
        // A sixteenth at 120 bpm lasts 0.125 s; by 0.6 s its release is over.
        let (wet_tail, dry_tail) = (tail_energy(&wet, 0.6), tail_energy(&dry, 0.6));
        assert!(wet_tail > 1e-3, "the hall rings: {}", wet_tail);
        assert!(dry_tail < wet_tail * 1e-3, "the dry line has no tail: {} vs {}", dry_tail, wet_tail);
        // Two lines, one wet and one dry, in a song with no reverb of its own: only the
        // wet one reaches the hall. Its pitch is all there is after the notes stop.
        let mixed = raw_render("@salt 1\nsection a\n  sine reverb 0.7 sA5 s_ s_ s_ q_ h_ |\n  bass sA1 s_ s_ s_ q_ h_ |\nend\nplay a\n");
        let alone = raw_render("@salt 1\nsection a\n  sine reverb 0.7 sA5 s_ s_ s_ q_ h_ |\nend\nplay a\n");
        let from = (0.6 * 22_050.0) as usize;
        let worst = mixed.left[from..].iter().zip(&alone.left[from..]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(tail_energy(&alone, 0.6) > 1e-4, "the wet line rings");
        assert!(worst < 1e-3, "the bass adds nothing to the hall: {}", worst);
    }

    #[test]
    fn test_the_chain_order_changes_the_sound_and_the_echo_repeats() {
        let render =
            |settings: &str| raw_render(&format!("@salt 1\nsection a\n  guitar {} e1 & 5 e1 & 5 q_ h_ |\nend\nplay a\n", settings));
        let (a, b) = (render("crush 0.6 drive 0.7"), render("drive 0.7 crush 0.6"));
        let difference: f64 = a.left.iter().zip(&b.left).map(|(x, y)| ((x - y) as f64).powi(2)).sum();
        assert!(difference > 1e-3, "crush then drive is not drive then crush: {}", difference);
        let filtered = render("lowpass 300");
        let plain = render("");
        assert!(tail_energy(&filtered, 0.0) < tail_energy(&plain, 0.0), "a low-pass takes energy away");
        // An echo: one beat (0.5 s) after a short note, the note comes back.
        let echo = raw_render("@salt 1\nsection a\n  sine delay 0.5 sA4 s_ s_ s_ q_ h_ | w_ |\nend\nplay a\n");
        let none = raw_render("@salt 1\nsection a\n  sine sA4 s_ s_ s_ q_ h_ | w_ |\nend\nplay a\n");
        let window = |song: &RenderedSong| {
            let (from, to) = ((0.5 * 22_050.0) as usize, (0.6 * 22_050.0) as usize);
            song.left[from..to].iter().chain(&song.right[from..to]).map(|x| (*x as f64).powi(2)).sum::<f64>()
        };
        assert!(window(&echo) > 100.0 * window(&none).max(1e-9), "{} vs {}", window(&echo), window(&none));
    }

    #[test]
    fn test_a_note_shorter_than_its_attack_fades_out_instead_of_stopping_mid_rise() {
        // An eighth note (0.25 s) with a half-second attack, then silence.
        let song = raw_render("@salt 1\ntempo 120\nsection a\n  sine attack 0.5 eA4 e_ q_ h_ |\nend\nplay a\n");
        let peak = song.left.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        let last = song.left.iter().rposition(|x| x.abs() > 1e-4 * peak).unwrap();
        let before_end = song.left[last.saturating_sub(110)..=last].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(before_end < 0.1 * peak, "the last 5 ms are at {:.2} of the peak: a cut, not a fade", before_end / peak);
    }

    #[test]
    fn test_a_note_shorter_than_its_attack_gets_no_louder_after_it_is_let_go() {
        // A quarter note (0.5 s) with a 2 s attack and a 3 s release.
        let song = raw_render("@salt 1\ntempo 120\nsection a\n  sine attack 2 release 3 qA4 q_ q_ q_ | w_ |\nend\nplay a\n");
        let level = |at: f64| {
            let from = (at * 22_050.0) as usize;
            song.left[from..from + 2205].iter().fold(0.0f32, |m, x| m.max(x.abs()))
        };
        let let_go = level(0.4);
        assert!(let_go > 0.0);
        for at in [0.8, 1.3, 1.8, 2.5] {
            assert!(level(at) <= 1.05 * let_go, "at {} s: {:.3}, let go at {:.3}", at, level(at), let_go);
        }
    }

    #[test]
    fn test_built_in_drums_end_at_silence() {
        for drum in drum_names() {
            let hit = synthesize_drum(drum, 44_100);
            let peak = hit.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            let end = hit.last().copied().unwrap_or(0.0).abs();
            assert!(end < 1e-3 * peak.max(1e-6), "{}: ends at {:.4} of its peak", drum, end / peak);
        }
    }

    #[test]
    fn test_a_drum_line_takes_its_own_volume_and_send() {
        let render = |settings: &str| {
            raw_render(&format!("@salt 1\nreverb 0.6\nsection a\n  snare {} \"x...............\"\nend\nplay a\n", settings))
        };
        let full = render("");
        let half = render("volume 0.5");
        let peak = |song: &RenderedSong| song.left.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!(peak(&half) < 0.8 * peak(&full), "{} vs {}", peak(&half), peak(&full));
        // A second into a two-second bar the snare is long gone: only the hall is left.
        let dry = render("reverb 0");
        assert!(tail_energy(&full, 1.0) > 1e-4);
        assert!(tail_energy(&dry, 1.0) < tail_energy(&full, 1.0) * 1e-3, "{} vs {}", tail_energy(&dry, 1.0), tail_energy(&full, 1.0));
        let crushed = render("crush 0.8");
        let difference: f64 = crushed.left.iter().zip(&full.left).map(|(x, y)| ((x - y) as f64).powi(2)).sum();
        assert!(difference > 1e-4);
    }

    #[test]
    fn test_a_drum_line_snes_replaces_the_song_wide_chip() {
        let render = |song: &str, line: &str| {
            raw_render(&format!("@salt 1\n{}\nsection a\n  snare {} \"x...............\"\nend\nplay a\n", song, line))
        };
        let differ = |a: &RenderedSong, b: &RenderedSong| a.left.iter().zip(&b.left).map(|(x, y)| (x - y).abs()).fold(0.0f32, f32::max);
        // `snes 0` takes the song's chip out of this line; `snes 1` plays it once, not twice.
        assert_eq!(differ(&render("snes 1", "snes 0"), &render("", "")), 0.0);
        assert_eq!(differ(&render("snes 1", "snes 1"), &render("", "snes 1")), 0.0);
        assert!(differ(&render("snes 1", ""), &render("", "")) > 1e-3);
    }

    /// Largest difference between two renders, both sides.
    fn largest_difference(a: &RenderedSong, b: &RenderedSong) -> f32 {
        let n = a.left.len().min(b.left.len());
        a.left[..n]
            .iter()
            .zip(&b.left[..n])
            .chain(a.right[..n].iter().zip(&b.right[..n]))
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max)
    }

    /// Energy of both sides from `from` to `to` seconds.
    fn energy(song: &RenderedSong, from: f64, to: f64) -> (f64, f64) {
        let at = |t: f64| ((t * song.sample_rate as f64) as usize).min(song.left.len());
        let sum = |side: &[f32]| side[at(from)..at(to)].iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
        (sum(&song.left), sum(&song.right))
    }

    #[test]
    fn test_a_ramp_that_stays_put_plays_as_the_setting() {
        // A line with `lowpass 800` and one with a ramp from 800 to 800 sound the same.
        let line = "saw octave 3 q1 & 3 & 5 q5 h1 | w4 & 6 |";
        let song = |settings: &str, ramp: &str| {
            raw_render(&format!(
                "@salt 1\nreverb 0.3\nsection a\n  {} \n  kick \"x...x...x...x...\"\n{}\nend\nplay a\n",
                line.replacen("saw ", &format!("saw {} ", settings), 1),
                ramp
            ))
        };
        for (setting, value) in [
            ("lowpass", "800"),
            ("highpass", "400"),
            ("drive", "0.5"),
            ("crush", "0.4"),
            ("pan", "-0.6"),
            ("reverb", "0.7"),
            ("delay", "0.4"),
        ] {
            let written = song(&format!("{} {}", setting, value), "");
            let ramped = song("", &format!("  ramp saw {} {} to {}", setting, value, value));
            let worst = largest_difference(&written, &ramped);
            assert!(worst < 1e-5, "{} {}: largest difference {}", setting, value, worst);
        }
        // Volume goes another way (after the chain, not into the notes): the same to rounding.
        let worst = largest_difference(&song("volume 0.5", ""), &song("", "  ramp saw volume 0.5 to 0.5"));
        assert!(worst < 1e-4, "volume: largest difference {}", worst);
        // A drum line too: its ramps are read at each hit.
        let drums = |settings: &str, ramp: &str| {
            raw_render(&format!("@salt 1\nsection a\n  hihat {} \"x.x.x.x.x.x.x.x.\"\n{}\nend\nplay a\n", settings, ramp))
        };
        let worst = largest_difference(
            &drums("volume 0.6 lowpass 3000", ""),
            &drums("", "  ramp hihat volume 0.6 to 0.6\n  ramp hihat lowpass 3000 to 3000"),
        );
        assert!(worst < 1e-5, "drums: largest difference {}", worst);
    }

    #[test]
    fn test_ramps_move_a_line_over_its_section() {
        let bar = 2.0; // 4/4 at 120 bpm
        let held = "@salt 1\nsection a\n  saw octave 3 w1 & 5 | w1 & 5 | w1 & 5 | w1 & 5 |\n{}\nend\nplay a\n";
        let render = |ramp: &str| raw_render(&held.replace("{}", ramp));
        // A fade in: the first bar is far quieter than the last.
        let faded = render("  ramp saw volume 0 to 1");
        let (first, last) = (energy(&faded, 0.1, bar), energy(&faded, 3.0 * bar, 4.0 * bar - 0.1));
        assert!(first.0 * 4.0 < last.0, "fades in: {:?} then {:?}", first, last);
        // Over bars 3-4 only: the first two bars play at the ramp's start, silence.
        let late = render("  ramp saw volume 0 to 1 bars 3-4");
        assert!(energy(&late, 0.0, 2.0 * bar - 0.05).0 < 1e-9, "silent until the ramp starts");
        // Left to right.
        let panned = render("  ramp saw pan -1 to 1");
        let (early, end) = (energy(&panned, 0.1, bar), energy(&panned, 3.0 * bar, 4.0 * bar - 0.1));
        assert!(early.0 > 10.0 * early.1 && end.1 > 10.0 * end.0, "moves across: {:?} then {:?}", early, end);
        // A filter opening: the share of high frequencies grows.
        let opening = render("  ramp saw lowpass 200 to 12000");
        let bright = |song: &RenderedSong, from: f64, to: f64| {
            let range = (from * 22_050.0) as usize..(to * 22_050.0) as usize;
            let side = &song.left[range];
            let edges: f64 = side.windows(2).map(|w| ((w[1] - w[0]) as f64).powi(2)).sum();
            edges / side.iter().map(|x| (*x as f64).powi(2)).sum::<f64>().max(1e-12)
        };
        let (closed, open) = (bright(&opening, 0.1, bar), bright(&opening, 3.0 * bar, 4.0 * bar - 0.1));
        assert!(open > 4.0 * closed, "the filter opens: {} then {}", closed, open);
        // The amp comes in from nothing: until its ramp starts the line is as it was.
        let driven = render("  ramp saw drive 0 to 1 bars 3-4");
        let plain = render("");
        let start = (2.0 * bar * 22_050.0) as usize;
        let worst = driven.left[..start].iter().zip(&plain.left[..start]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(worst < 1e-5, "clean before the ramp: {}", worst);
        assert!(largest_difference(&driven, &plain) > 0.05, "driven by the end");
    }

    #[test]
    fn test_a_drum_ramp_and_a_repeated_section() {
        // The hi-hat fades in each time the section plays.
        let song = raw_render(
            "@salt 1\nsection a\n  hihat \"x.x.x.x.x.x.x.x.|x.x.x.x.x.x.x.x.\"\n  ramp hihat volume 0.05 to 1\nend\nplay a, a\n",
        );
        let bar = 2.0;
        for pass in 0..2 {
            let start = pass as f64 * 2.0 * bar;
            let (first, second) = (energy(&song, start, start + bar), energy(&song, start + bar, start + 2.0 * bar));
            assert!(first.0 * 2.0 < second.0, "pass {}: {:?} then {:?}", pass, first, second);
        }
        // The two passes are the same.
        let half = (2.0 * bar * 22_050.0) as usize;
        let worst = song.left[..half].iter().zip(&song.left[half..2 * half]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(worst < 1e-6, "both passes ramp alike: {}", worst);
    }

    #[test]
    fn test_ramp_mistakes_are_reported_where_they_are_written() {
        let errors = |source: &str| crate::driver::compile_with(source, None, false, None, false).errors.join("\n");
        let song = |ramp: &str| format!("@salt 1\nsection a\n  pad w{{Am}} | w{{F}} |\n  hihat \"x.x.x.x.\"\n  {}\nend\n", ramp);
        assert!(errors(&song("ramp pad lowpass 400 to 8000")).is_empty());
        assert!(errors(&song("ramp hi_hat volume 0 to 1 bars 1-2")).is_empty(), "drum names by any of their names");
        assert!(errors(&song("ramp pad volume 0 to 1 bars 1 to 2")).is_empty());
        assert!(errors(&song("ramp pad pan -1 to 1 bar 2")).is_empty());
        let past = errors(&song("ramp pad volume 0 to 1 bars 2-4"));
        assert!(past.contains("past the end of section 'a', which is 2 bars long"), "{}", past);
        let unknown = errors(&song("ramp pads lowpass 400 to 8000"));
        assert!(unknown.contains("No line in section 'a' plays 'pads'") && unknown.contains("Did you mean 'pad'?"), "{}", unknown);
        let setting = errors(&song("ramp pad lowpas 400 to 8000"));
        assert!(setting.contains("Expected what to ramp") && setting.contains("Did you mean 'lowpass'?"), "{}", setting);
        let range = errors(&song("ramp pad lowpass 4 to 8000"));
        assert!(range.contains("A lowpass ramp goes from 20 to 20000"), "{}", range);
        let to = errors(&song("ramp pad lowpass 400 8000"));
        assert!(to.contains("Expected a value, 'to' and another value"), "{}", to);
        let bars = errors(&song("ramp pad volume 0 to 1 bars 0-2"));
        assert!(bars.contains("the first bar is 1"), "{}", bars);
        let both = errors(&format!(
            "{}  ramp pad volume 1 to 0 bars 2-2\nend\n",
            song("ramp pad volume 0 to 1 bars 1-2").trim_end_matches("end\n")
        ));
        assert!(both.contains("Two ramps move the volume of 'pad' over the same bars"), "{}", both);
        let after =
            errors(&format!("{}  ramp pad volume 1 to 0 bar 2\nend\n", song("ramp pad volume 0 to 1 bar 1").trim_end_matches("end\n")));
        assert!(after.is_empty(), "one after the other: {}", after);
        let outside = errors("@salt 1\nramp pad volume 0 to 1\nsection a\n  pad w1 |\nend\n");
        assert!(outside.contains("'ramp' must be inside a section"), "{}", outside);
    }
}
