//! Writes mood songs: salt songs whose sections are moods (focus, work, tension) with
//! `layer N` parts, and a `done` stinger, from a short brief ([`Brief`]): a style (lofi, jazz,
//! ambient, ...), a key, a tempo, how bright and how busy, and optionally the instruments.
//! Every song uses salt's shippable sounds only (FreePats, MuseScore_General, built-ins and a
//! synth patch), each sampled instrument with a built-in fallback, so it always compiles and plays.
//!
//! The three moods share one key, tempo and chord progression family, so the player can move
//! between them at a section end without a jolt: focus is calm (chords and a pad, a sparse tune
//! from layer 1), work adds a groove (bass and drums, a busier tune), tension turns to the
//! relative minor over a pulse.

use serde_json::Value;

/// What a song should be. Every field is optional; what is missing is chosen at random.
#[derive(Debug, Clone, Default)]
pub struct Brief {
    pub title: Option<String>,
    pub style: Option<String>,
    /// The tonic of the major key: "C", "Eb", "F#".
    pub key: Option<String>,
    pub tempo: Option<u32>,
    /// 0 calm .. 1 busy: denser patterns.
    pub energy: Option<f64>,
    /// 0 dark .. 1 bright: the progression and the tune's register.
    pub brightness: Option<f64>,
    pub keys: Option<String>,
    pub pad: Option<String>,
    pub lead: Option<String>,
    pub bass: Option<String>,
    /// Instruments not to pick unless asked for: a "next song" avoids the last song's.
    pub avoid: Vec<String>,
}

pub const STYLES: [&str; 8] = ["lofi", "jazz", "ambient", "acoustic", "orchestral", "chiptune", "synthwave", "rock"];

impl Brief {
    pub fn from_json(v: &Value) -> Brief {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
        let f = |k: &str| v.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite());
        Brief {
            title: s("title").map(|t| t.chars().filter(|c| !c.is_control()).take(60).collect()),
            style: s("style").map(|x| x.to_lowercase()),
            key: s("key"),
            tempo: f("tempo").map(|t| t.round().clamp(40.0, 200.0) as u32),
            energy: f("energy").map(|x| x.clamp(0.0, 1.0)),
            brightness: f("brightness").map(|x| x.clamp(0.0, 1.0)),
            keys: s("keys").map(|x| x.to_lowercase()),
            pad: s("pad").map(|x| x.to_lowercase()),
            lead: s("lead").map(|x| x.to_lowercase()),
            bass: s("bass").map(|x| x.to_lowercase()),
            avoid: Vec::new(),
        }
    }
}

/// What was written, for the player to show.
#[derive(Debug, Clone)]
pub struct Song {
    pub source: String,
    /// The choices that shape how it sounds (style, key, tempo, harmony, instruments, rhythms):
    /// two songs with the same fingerprint differ only in their tunes.
    pub fingerprint: String,
    pub title: String,
    pub style: String,
    /// "E♭ major, 82 bpm, rhodes and kalimba"
    pub summary: String,
    /// The feel it was written with, 0..1 each, and its instruments: what a "next song" moves away from.
    pub energy: f64,
    pub brightness: f64,
    pub instruments: Vec<String>,
}

// ---------- randomness (no dependencies) ----------

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
    fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }
}

// ---------- instruments ----------

const MSG: &str = "~/Music/salt-samples/shippable/MuseScore_General/MuseScore_General.sf3";

/// (name in the song, what it is declared as)
fn declaration(name: &str) -> Option<String> {
    let msg = |preset: &str, fallback: &str| Some(format!("\"{}#{}\" or {}", MSG, preset, fallback));
    match name {
        "rhodes" => msg("Tine Electric Piano", "epiano"),
        "piano" => Some("\"~/Music/salt-samples/shippable/UprightPianoKW/UprightPianoKW-SF2-20220221/UprightPianoKW-20220221.sf2\" or piano".into()),
        "grand" => msg("Grand Piano", "piano"),
        "harp" => Some("\"~/Music/salt-samples/shippable/ConcertHarp/ConcertHarp-SF2-20200702/ConcertHarp-20200702.sf2\" or harp".into()),
        "guitar" => Some("\"~/Music/salt-samples/shippable/SpanishClassicalGuitar/SpanishClassicalGuitar-SF2-20190618/SpanishClassicalGuitar-20190618.sf2\" or harp".into()),
        "vibes" => msg("Vibraphone", "marimba"),
        "marimba" => msg("Marimba", "marimba"),
        "kalimba" => msg("Kalimba", "pluck"),
        "celesta" => msg("Celesta", "celesta"),
        "musicbox" => msg("Music Box", "celesta"),
        "glock" => msg("Glockenspiel", "celesta"),
        "flute" => msg("Flute", "flute"),
        "clarinet" => Some("\"~/Music/salt-samples/shippable/Clarinet/Clarinet-SF2-20190818/Clarinet-20190818.sf2\" or flute".into()),
        "oboe" => msg("Oboe", "flute"),
        "ocarina" => msg("Ocarina", "flute"),
        "warmpad" => msg("Warm Pad", "pad"),
        "strings" => msg("Strings Slow", "strings"),
        "faststrings" => msg("Strings Fast", "strings"),
        "choir" => msg("Choir Aahs", "choir"),
        "celli" => msg("Celli Slow", "strings"),
        "horns" => msg("French Horns", "brass"),
        "fbass" => msg("Fingered Bass", "bass"),
        "upright" => msg("Acoustic Bass", "upright"),
        "synthbass" => msg("Synth Bass 1", "bass"),
        "square" => msg("Square Lead", "square"),
        "timpani" => msg("Timpani", "bass"),
        "dgtr" => msg("Distortion Guitar", "pluck"),
        "pickbass" => msg("Picked Bass", "bass"),
        "organ" => msg("Rock Organ", "pad"),
        _ => None,
    }
}

/// salt's own synth patches: no samples, so they always ship. Played by name like an instrument.
fn patch_body(name: &str) -> Option<&'static str> {
    Some(match name {
        // A dark, plucky pulse for the tension section.
        "pulse" => "  osc saw\n  osc square octave -1 level 0.5\n  filter lowpass 450 resonance 0.4 slope 24\n  \
                    filter_envelope amount 1400 decay 0.12 sustain 0.1\n  envelope attack 0.003 decay 0.2 sustain 0.5 release 0.08\n",
        // Seven detuned saws, opening slowly: big and wide.
        "supersaw" => "  osc saw\n  unison 7 detune 35\n  filter lowpass 2500 resonance 0.1\n  \
                       envelope attack 0.15 decay 0.3 sustain 0.85 release 0.6\n",
        // Two saws a few cents apart through a slowly breathing filter.
        "analogpad" => "  osc saw\n  osc saw cents 7 level 0.8\n  unison 3 detune 18\n  \
                        filter lowpass 1200 resonance 0.2 slope 24 keytrack 0.3\n  lfo cutoff rate 0.15 depth 500 shape triangle\n  \
                        envelope attack 0.6 decay 0.5 sustain 0.8 release 1.2\n",
        // Soft and shimmering: a triangle with a sine an octave up, its level swaying.
        "glasspad" => "  osc triangle\n  osc sine octave 1 level 0.5\n  unison 3 detune 12\n  filter lowpass 3000\n  \
                       lfo volume rate 0.2 depth 0.15 shape sine\n  envelope attack 0.8 decay 0.4 sustain 0.9 release 1.5\n",
        // A filter that snaps shut: arpeggios and stabs.
        "synthpluck" => "  osc saw\n  osc square cents -6 level 0.4\n  filter lowpass 600 resonance 0.3 slope 24\n  \
                    filter_envelope amount 3000 decay 0.15 sustain 0\n  envelope attack 0 decay 0.35 sustain 0.12 release 0.2\n",
        // A sine with a twelfth and an octave over it, ringing out.
        "glassbell" => "  osc sine\n  osc sine semitones 19 level 0.35\n  osc triangle octave 1 level 0.2\n  \
                   envelope attack 0.001 decay 1.2 sustain 0 release 1.0\n",
        // Saw and square an octave down, a resonant filter that bites on each note.
        "moogbass" => "  osc saw\n  osc square octave -1 level 0.6\n  filter lowpass 350 resonance 0.45 slope 24 keytrack 0.2\n  \
                       filter_envelope amount 900 decay 0.12 sustain 0.15\n  envelope attack 0.002 decay 0.25 sustain 0.7 release 0.08\n  drive 0.25\n",
        "subbass" => "  osc sine\n  osc triangle level 0.3\n  filter lowpass 400\n  envelope attack 0.005 decay 0.2 sustain 0.9 release 0.12\n",
        // Two saws with a slow vibrato that comes in late.
        "leadsaw" => "  osc saw\n  osc saw cents 9 level 0.7\n  unison 3 detune 14\n  filter lowpass 2800 resonance 0.25\n  \
                      envelope attack 0.01 decay 0.2 sustain 0.8 release 0.2\n  lfo pitch rate 5 depth 12 shape sine delay 0.3\n",
        // A synth rhythm guitar: saws into an amp.
        "rockgtr" => "  osc saw\n  osc square octave -1 level 0.5\n  unison 3 detune 10\n  filter lowpass 3200 slope 12\n  \
                      envelope attack 0.003 decay 0.4 sustain 0.65 release 0.1\n  drive 0.7\n",
        _ => return None,
    })
}

fn known(name: &str) -> bool {
    declaration(name).is_some() || patch_body(name).is_some()
}

/// Names the brief may use for each role, mapped to the instrument above.
fn alias(name: &str) -> &str {
    match name {
        "electric piano" | "epiano" | "rhodes" => "rhodes",
        "upright piano" | "piano" => "piano",
        "grand piano" | "grand" => "grand",
        "nylon" | "nylon guitar" | "guitar" | "acoustic guitar" => "guitar",
        "vibraphone" | "vibes" => "vibes",
        "music box" | "musicbox" => "musicbox",
        "glockenspiel" | "glock" => "glock",
        "pad" | "warm pad" | "warmpad" | "synth pad" => "warmpad",
        "strings" | "string section" => "strings",
        "cello" | "celli" => "celli",
        "bass" | "electric bass" | "fingered bass" | "fbass" => "fbass",
        "upright bass" | "double bass" | "acoustic bass" | "upright" => "upright",
        "synth bass" | "synthbass" => "synthbass",
        "square" | "square lead" | "chip" => "square",
        "super saw" | "supersaw" | "saws" => "supersaw",
        "analog pad" | "analogpad" => "analogpad",
        "glass pad" | "glasspad" => "glasspad",
        "bell" | "bells" | "synth bell" | "glassbell" => "glassbell",
        "synth pluck" | "synthpluck" => "synthpluck",
        "moog" | "moog bass" | "analog bass" | "moogbass" => "moogbass",
        "sub" | "sub bass" | "subbass" | "808" => "subbass",
        "saw lead" | "synth lead" | "lead" | "leadsaw" => "leadsaw",
        "distortion guitar" | "electric guitar" | "rock guitar" | "guitars" | "dgtr" => "dgtr",
        "synth guitar" | "rockgtr" => "rockgtr",
        "picked bass" | "pickbass" => "pickbass",
        "organ" | "rock organ" | "hammond" => "organ",
        other => other,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Comp {
    Block,
    Arp,
}

struct Style {
    name: &'static str,
    tempo: (u32, u32),
    swing: Option<f64>,
    reverb: f64,
    sevenths: bool,
    keys: &'static [&'static str],
    pads: &'static [&'static str],
    leads_focus: &'static [&'static str],
    leads_work: &'static [&'static str],
    basses: &'static [&'static str],
    kit: Option<&'static str>,
    sting: &'static [&'static str],
}

fn style(name: &str) -> Style {
    match name {
        "jazz" => Style {
            name: "jazz",
            tempo: (96, 132),
            swing: Some(0.64),
            reverb: 0.3,
            sevenths: true,
            keys: &["piano", "rhodes", "grand"],
            pads: &["strings", "warmpad"],
            leads_focus: &["vibes", "clarinet", "flute"],
            leads_work: &["vibes", "clarinet", "flute"],
            basses: &["upright"],
            kit: Some("Jazz"),
            sting: &["vibes", "celesta"],
        },
        "ambient" => Style {
            name: "ambient",
            tempo: (60, 74),
            swing: None,
            reverb: 0.55,
            sevenths: true,
            keys: &["harp", "rhodes", "piano"],
            pads: &["warmpad", "choir", "strings", "analogpad", "glasspad"],
            leads_focus: &["celesta", "musicbox", "glock", "kalimba", "glassbell"],
            leads_work: &["kalimba", "marimba", "celesta", "glassbell", "synthpluck"],
            basses: &["fbass", "subbass"],
            kit: None,
            sting: &["musicbox", "celesta", "glock"],
        },
        "acoustic" => Style {
            name: "acoustic",
            tempo: (80, 104),
            swing: None,
            reverb: 0.35,
            sevenths: false,
            keys: &["guitar", "piano", "harp"],
            pads: &["strings", "warmpad"],
            leads_focus: &["flute", "oboe", "clarinet", "kalimba"],
            leads_work: &["flute", "clarinet", "oboe", "ocarina"],
            basses: &["upright", "fbass"],
            kit: Some("Room"),
            sting: &["glock", "celesta", "harp"],
        },
        "orchestral" => Style {
            name: "orchestral",
            tempo: (72, 100),
            swing: None,
            reverb: 0.45,
            sevenths: false,
            keys: &["harp", "grand"],
            pads: &["strings", "choir"],
            leads_focus: &["flute", "oboe", "clarinet", "celesta"],
            leads_work: &["flute", "oboe", "clarinet", "horns"],
            basses: &["celli"],
            kit: Some("Orchestra Kit"),
            sting: &["glock", "celesta", "harp"],
        },
        "chiptune" => Style {
            name: "chiptune",
            tempo: (112, 140),
            swing: None,
            reverb: 0.2,
            sevenths: false,
            keys: &["square"],
            pads: &["warmpad"],
            leads_focus: &["square"],
            leads_work: &["square"],
            basses: &["synthbass"],
            kit: Some("Electronic"),
            sting: &["square"],
        },
        "synthwave" => Style {
            name: "synthwave",
            tempo: (90, 118),
            swing: None,
            reverb: 0.35,
            sevenths: false,
            keys: &["synthpluck", "supersaw"],
            pads: &["analogpad", "supersaw", "glasspad"],
            leads_focus: &["glassbell", "synthpluck", "leadsaw"],
            leads_work: &["leadsaw", "glassbell", "synthpluck"],
            basses: &["moogbass", "subbass"],
            kit: Some("Electronic"),
            sting: &["glassbell", "synthpluck"],
        },
        "rock" => Style {
            name: "rock",
            tempo: (104, 150),
            swing: None,
            reverb: 0.2,
            sevenths: false,
            keys: &["dgtr", "rockgtr"],
            pads: &["organ", "analogpad"],
            leads_focus: &["leadsaw", "dgtr"],
            leads_work: &["leadsaw", "dgtr"],
            basses: &["pickbass", "fbass"],
            kit: Some("Power"),
            sting: &["dgtr", "leadsaw"],
        },
        _ => Style {
            name: "lofi",
            tempo: (70, 88),
            swing: Some(0.58),
            reverb: 0.3,
            sevenths: true,
            keys: &["rhodes", "piano"],
            pads: &["warmpad", "strings", "glasspad", "analogpad"],
            leads_focus: &["kalimba", "vibes", "flute", "celesta", "glassbell"],
            leads_work: &["vibes", "marimba", "flute", "kalimba", "synthpluck"],
            basses: &["fbass", "upright", "subbass"],
            kit: Some("Room"),
            sting: &["musicbox", "celesta", "vibes"],
        },
    }
}

/// Pick the brief's instrument when it names a known one, else one of the style's.
fn choose(rng: &mut Rng, asked: &Option<String>, options: &[&'static str], avoid: &[String]) -> String {
    if let Some(a) = asked {
        let a = alias(a);
        if known(a) {
            return a.to_string();
        }
    }
    let fresh: Vec<&'static str> = options.iter().copied().filter(|o| !avoid.iter().any(|a| a == o)).collect();
    rng.pick(if fresh.is_empty() { options } else { &fresh }).to_string()
}

// ---------- pitch ----------

const NAMES_SHARP: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
const NAMES_FLAT: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"];
const MAJOR: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];
const MINOR: [i32; 7] = [0, 2, 3, 5, 7, 8, 10];

fn parse_tonic(name: &str) -> Option<i32> {
    let mut chars = name.trim().chars();
    let letter = chars.next()?.to_ascii_uppercase();
    let base: i32 = match letter {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest: String = chars.collect::<String>().to_lowercase();
    let shift = if rest.starts_with('#') || rest.starts_with("sharp") || rest.starts_with('♯') {
        1
    } else if rest.starts_with('b') || rest.starts_with("flat") || rest.starts_with('♭') {
        -1
    } else {
        0
    };
    Some((base + shift).rem_euclid(12))
}

struct Key {
    flats: bool,
}

impl Key {
    fn name(&self, midi: i32) -> String {
        let names = if self.flats { NAMES_FLAT } else { NAMES_SHARP };
        format!("{}{}", names[midi.rem_euclid(12) as usize], midi.div_euclid(12) - 1)
    }
    fn pc_name(&self, pc: i32) -> &'static str {
        let names = if self.flats { NAMES_FLAT } else { NAMES_SHARP };
        names[pc.rem_euclid(12) as usize]
    }
}

/// A chord: its root and tones as pitch classes, and the scale the tune moves in over it.
#[derive(Clone)]
struct Chord {
    root: i32,
    tones: Vec<i32>,
    scale: Vec<i32>,
}

/// The chord on scale degree `d` (0-based) of `scale` from `tonic`.
fn chord_on(tonic: i32, scale: &[i32; 7], d: usize, seventh: bool, harmonic_v: bool) -> Chord {
    let pc = |i: usize| (tonic + scale[(d + i) % 7] + if d + i >= 7 { 12 } else { 0 }).rem_euclid(12);
    let mut tones = vec![pc(0), pc(2), pc(4)];
    let mut scale_pcs: Vec<i32> = scale.iter().map(|s| (tonic + s).rem_euclid(12)).collect();
    if harmonic_v && d == 4 {
        // The dominant of a minor key: a major third (the raised seventh of the scale).
        let leading = (tonic + 11).rem_euclid(12);
        tones[1] = leading;
        scale_pcs[6] = leading;
    }
    if seventh {
        tones.push(pc(6));
    }
    Chord { root: tones[0], tones, scale: scale_pcs }
}

/// The note of pitch class `pc` nearest `near`.
fn nearest(pc: i32, near: i32) -> i32 {
    let base = near - (near - pc).rem_euclid(12);
    if near - base > 6 {
        base + 12
    } else {
        base
    }
}

/// A close voicing of the chord with its lowest note in [low, low+12), nearest the previous one.
fn voice(chord: &Chord, prev: &[i32], low: i32) -> Vec<i32> {
    let mut best: Option<(i32, Vec<i32>)> = None;
    for start in 0..chord.tones.len() {
        let mut notes = Vec::new();
        let mut last = low - 1;
        for i in 0..chord.tones.len() {
            let pc = chord.tones[(start + i) % chord.tones.len()];
            let mut n = last + 1 + (pc - (last + 1)).rem_euclid(12);
            if notes.is_empty() {
                while n < low {
                    n += 12;
                }
            }
            notes.push(n);
            last = n;
        }
        let cost = if prev.is_empty() {
            (notes[0] - low - 4).abs()
        } else {
            notes.iter().zip(prev.iter().cycle()).map(|(a, b)| (a - b).abs()).sum()
        };
        if best.as_ref().is_none_or(|(c, _)| cost < *c) {
            best = Some((cost, notes));
        }
    }
    best.map(|(_, n)| n).unwrap_or_default()
}

/// Move `steps` scale steps from `pitch` (snapped into the scale first).
fn step(pitch: i32, steps: i32, scale: &[i32]) -> i32 {
    let mut p = pitch;
    while !scale.contains(&p.rem_euclid(12)) {
        p -= 1;
    }
    let dir = steps.signum();
    for _ in 0..steps.abs() {
        p += dir;
        while !scale.contains(&p.rem_euclid(12)) {
            p += dir;
        }
    }
    p
}

// ---------- writing lines ----------

fn length(eighths: i32) -> &'static str {
    match eighths {
        1 => "e",
        2 => "q",
        3 => "q.",
        4 => "h",
        6 => "h.",
        8 => "w",
        _ => "e",
    }
}

/// A line of notes, bar by bar.
struct Line {
    out: String,
}

impl Line {
    fn new() -> Line {
        Line { out: String::new() }
    }
    fn note(&mut self, key: &Key, eighths: i32, pitches: &[i32]) {
        let len = length(eighths);
        match pitches {
            [] => self.rest(eighths),
            [p] => self.out.push_str(&format!("{}{} ", len, key.name(*p))),
            many => {
                let names: Vec<String> = many.iter().map(|p| key.name(*p)).collect();
                self.out.push_str(&format!("{}[{}] ", len, names.join(" ")));
            }
        }
    }
    fn rest(&mut self, mut eighths: i32) {
        while eighths > 0 {
            let take = [8, 6, 4, 3, 2, 1].into_iter().find(|l| *l <= eighths).unwrap_or(1);
            self.out.push_str(&format!("{}_ ", length(take)));
            eighths -= take;
        }
    }
    fn bar(&mut self) {
        self.out.push_str("| ");
    }
    fn text(self) -> String {
        self.out.trim_end().to_string()
    }
}

/// A rhythm: positive lengths are notes, negative are rests (eighths, summing to 8).
type Cell = &'static [i8];

const FOCUS_CALLS: &[Cell] =
    &[&[-4, 1, 1, 1, 1], &[-2, 1, 1, 2, -2], &[3, 1, 4], &[-1, 1, 1, 1, 4], &[2, 2, 4], &[-4, 3, 1], &[-2, 2, 2, 2]];
const FOCUS_ANSWERS: &[Cell] = &[&[8], &[-8], &[4, -4], &[-4, 4], &[6, -2]];
const WORK_CALLS: &[Cell] =
    &[&[1, 1, 1, 1, 2, -2], &[3, 1, 2, 2], &[-1, 1, 1, 1, 1, 1, 2], &[2, 1, 1, 3, 1], &[1, 1, 2, -2, 1, 1], &[-2, 1, 1, 1, 1, 2]];
const WORK_ANSWERS: &[Cell] = &[&[4, -4], &[2, 2, -4], &[3, 1, -4], &[6, -2], &[2, -2, 2, -2]];
const CALL_CELLS: &[Cell] = &[&[4, 2, 2], &[6, -2], &[2, 2, 4], &[8]];
const CALL_ANSWERS: &[Cell] = &[&[6, -2], &[8], &[4, -4]];

/// A tune over eight bars of chords: a call cell and a contour that come back (moved to fit
/// each chord), answered by a second cell; the last bar lands on a chord tone.
#[allow(clippy::too_many_arguments)]
fn tune(rng: &mut Rng, key: &Key, chords: &[Chord], calls: &[Cell], answers: &[Cell], low: i32, high: i32) -> String {
    let call = *rng.pick(calls);
    let answer = *rng.pick(answers);
    let alt = *rng.pick(answers);
    let contour: Vec<i32> = (0..8).map(|_| *rng.pick(&[-2, -1, -1, 1, 1, 2, 2, 3, -3])).collect();
    let mut pitch = (low + high) / 2;
    let mut line = Line::new();
    for (bar, chord) in chords.iter().enumerate() {
        let cell = match bar % 2 {
            0 => call,
            _ if bar == chords.len() - 1 => &[6, -2][..],
            _ if bar == 3 => alt,
            _ => answer,
        };
        let mut pos = 0;
        let mut first = true;
        for (i, &len) in cell.iter().enumerate() {
            let len = len as i32;
            if len < 0 {
                line.rest(-len);
                pos += -len;
                continue;
            }
            if first {
                // Start each bar on the chord tone nearest where the tune was.
                pitch = chord.tones.iter().map(|pc| nearest(*pc, pitch)).min_by_key(|n| (n - pitch).abs()).unwrap_or(pitch);
                first = false;
            } else {
                let mut moved = step(pitch, contour[i % contour.len()], &chord.scale);
                if moved > high || moved < low {
                    moved = step(pitch, -contour[i % contour.len()], &chord.scale);
                }
                pitch = moved;
                if pos % 2 == 0 && len >= 2 {
                    pitch = chord.tones.iter().map(|pc| nearest(*pc, pitch)).min_by_key(|n| (n - pitch).abs()).unwrap_or(pitch);
                }
            }
            while pitch < low {
                pitch += 12;
            }
            while pitch > high {
                pitch -= 12;
            }
            line.note(key, len, &[pitch]);
            pos += len;
        }
        line.bar();
    }
    line.text()
}

/// Chords played to a rhythm (Block) or broken into eighths (Arp).
fn comp(key: &Key, chords: &[Chord], low: i32, comp: Comp, rhythm: Cell, arp: &[usize]) -> String {
    let mut line = Line::new();
    let mut prev: Vec<i32> = Vec::new();
    for chord in chords {
        let v = voice(chord, &prev, low);
        match comp {
            Comp::Block => {
                for &len in rhythm {
                    if len < 0 {
                        line.rest(-len as i32);
                    } else {
                        line.note(key, len as i32, &v);
                    }
                }
            }
            Comp::Arp => {
                // The root just below the chord.
                let below = (v[0] - chord.root).rem_euclid(12);
                let root = v[0] - if below == 0 { 12 } else { below };
                let mut notes = vec![root];
                notes.extend(v.iter().copied());
                for &i in arp {
                    line.note(key, 1, &[notes[i % notes.len()]]);
                }
            }
        }
        line.bar();
        prev = v;
    }
    line.text()
}

/// Genre words, most specific first, and the style of ours that comes nearest.
const GENRES: &[(&str, &str)] = &[
    ("lo-fi", "lofi"),
    ("lo fi", "lofi"),
    ("chill", "lofi"),
    ("hip-hop", "lofi"),
    ("hip hop", "lofi"),
    ("hop", "lofi"),
    ("trap", "lofi"),
    ("boom bap", "lofi"),
    ("drill", "lofi"),
    ("grime", "lofi"),
    ("g-funk", "lofi"),
    ("r&b", "lofi"),
    ("neo-soul", "lofi"),
    ("soul", "lofi"),
    ("motown", "lofi"),
    ("funk", "lofi"),
    ("downtempo", "lofi"),
    ("study", "lofi"),
    ("dream pop", "ambient"),
    ("calm", "ambient"),
    ("space", "ambient"),
    ("drone", "ambient"),
    ("sleep", "ambient"),
    ("uk garage", "synthwave"),
    ("synth", "synthwave"),
    ("pop", "synthwave"),
    ("house", "synthwave"),
    ("techno", "synthwave"),
    ("trance", "synthwave"),
    ("drum and bass", "synthwave"),
    ("dnb", "synthwave"),
    ("dubstep", "synthwave"),
    ("idm", "synthwave"),
    ("electro", "synthwave"),
    ("breakbeat", "synthwave"),
    ("hardstyle", "synthwave"),
    ("edm", "synthwave"),
    ("disco", "synthwave"),
    ("80s", "synthwave"),
    ("outrun", "synthwave"),
    ("wave", "synthwave"),
    ("dancehall", "acoustic"),
    ("dance", "synthwave"),
    ("bebop", "jazz"),
    ("swing", "jazz"),
    ("cool", "jazz"),
    ("fusion", "jazz"),
    ("smooth", "jazz"),
    ("blues", "jazz"),
    ("bossa", "jazz"),
    ("samba", "jazz"),
    ("salsa", "jazz"),
    ("tango", "jazz"),
    ("latin", "jazz"),
    ("gospel", "jazz"),
    ("doo-wop", "jazz"),
    ("lounge", "jazz"),
    ("folk", "acoustic"),
    ("country", "acoustic"),
    ("bluegrass", "acoustic"),
    ("americana", "acoustic"),
    ("celtic", "acoustic"),
    ("singer", "acoustic"),
    ("flamenco", "acoustic"),
    ("fado", "acoustic"),
    ("bachata", "acoustic"),
    ("cumbia", "acoustic"),
    ("merengue", "acoustic"),
    ("reggae", "acoustic"),
    ("ska", "acoustic"),
    ("dub", "acoustic"),
    ("dancehall", "acoustic"),
    ("afro", "acoustic"),
    ("highlife", "acoustic"),
    ("amapiano", "acoustic"),
    ("reggaeton", "acoustic"),
    ("piano", "acoustic"),
    ("baroque", "orchestral"),
    ("classical", "orchestral"),
    ("romantic", "orchestral"),
    ("opera", "orchestral"),
    ("minimalism", "orchestral"),
    ("film", "orchestral"),
    ("score", "orchestral"),
    ("epic", "orchestral"),
    ("bollywood", "orchestral"),
    ("filmi", "orchestral"),
    ("qawwali", "orchestral"),
    ("cinematic", "orchestral"),
    ("metal", "rock"),
    ("punk", "rock"),
    ("grunge", "rock"),
    ("indie", "rock"),
    ("alternative", "rock"),
    ("psychedelic", "rock"),
    ("prog", "rock"),
    ("garage", "rock"),
    ("shoegaze", "rock"),
    ("guitar", "rock"),
    ("heavy", "rock"),
    ("8-bit", "chiptune"),
    ("8 bit", "chiptune"),
    ("retro", "chiptune"),
    ("game", "chiptune"),
    ("arcade", "chiptune"),
];

/// Words that make rock metal: faster, louder, a double kick.
const HEAVY: &[&str] = &["metal", "thrash", "death", "doom", "heavy", "hard rock", "hardcore"];

/// The style of ours nearest to free words: "bossa nova" is jazz, "thrash metal" rock.
fn nearest_style(words: &str) -> &'static str {
    GENRES.iter().find(|(w, _)| words.contains(w)).map(|(_, s)| *s).unwrap_or("lofi")
}

/// Power chords (root, fifth, octave) low on a guitar, in a rhythm of eighths (negative: rests).
fn power(key: &Key, chords: &[Chord], rhythm: &[i8]) -> String {
    let mut line = Line::new();
    for chord in chords {
        let r = 40 + (chord.root - 40).rem_euclid(12);
        for &len in rhythm {
            if len < 0 {
                line.rest(-len as i32);
            } else {
                line.note(key, len as i32, &[r, r + 7, r + 12]);
            }
        }
        line.bar();
    }
    line.text()
}

/// The effects a part plays through by default (salt's per-line chains), with a trailing space:
/// a little depth and air for each style.
fn fx(style: &str, role: &str, inst: &str, rng: &mut Rng) -> String {
    let chain: &str = match (style, role) {
        ("lofi", "keys") => rng.pick(&["lowpass 3200 crush 0.08", "lowpass 2600", "crush 0.12 lowpass 3600"]),
        ("lofi", "lead") => rng.pick(&["delay 0.2", "lowpass 5000 delay 0.25", "reverb 0.45"]),
        ("lofi", "pad") | ("acoustic", "pad") | ("synthwave", "pad") => "highpass 220",
        ("lofi", "bass") | ("synthwave", "bass") => "lowpass 1100",
        ("lofi", "hat") => "highpass 6500 crush 0.1",
        ("jazz", "lead") => rng.pick(&["reverb 0.4", "delay 0.12"]),
        ("jazz", "bass") => "lowpass 1600",
        ("ambient", "keys") => "delay 0.3",
        ("ambient", "lead") => rng.pick(&["delay 0.4 reverb 0.7", "highpass 400 delay 0.45"]),
        ("ambient", "pad") => "highpass 180 reverb 0.7",
        ("acoustic", "lead") => "reverb 0.4",
        ("orchestral", "pad") => "reverb 0.55",
        ("chiptune", "lead") => "snes 0.6",
        ("chiptune", "keys") => "snes 0.4",
        ("chiptune", "bass") => "crush 0.2",
        ("synthwave", "keys") => rng.pick(&["delay 0.25", "delay 0.3 highpass 150"]),
        ("synthwave", "lead") => rng.pick(&["delay 0.3 reverb 0.45", "delay 0.35"]),
        ("synthwave", "hat") => "highpass 7000",
        ("rock", "keys") if inst == "dgtr" => rng.pick(&["drive 0.55 highpass 90 lowpass 6500", "drive 0.7 highpass 100 lowpass 5500"]),
        ("rock", "keys") => "highpass 90 lowpass 6000",
        ("rock", "lead") => rng.pick(&["drive 0.35 delay 0.2", "drive 0.45 reverb 0.35"]),
        ("rock", "bass") => "drive 0.2 lowpass 2500",
        ("rock", "pad") => "drive 0.15 highpass 200",
        _ => "",
    };
    if chain.is_empty() {
        String::new()
    } else {
        format!("{} ", chain)
    }
}

/// A pad: two upper chord tones held for the bar.
fn pad(key: &Key, chords: &[Chord], low: i32) -> String {
    let mut line = Line::new();
    let mut prev = Vec::new();
    for chord in chords {
        let v = voice(chord, &prev, low);
        let top: Vec<i32> = v.iter().rev().take(2).rev().copied().collect();
        line.note(key, 8, &top);
        line.bar();
        prev = v;
    }
    line.text()
}

/// A bass line from a pattern of (length, what): r root, f fifth, o octave, a approach to the
/// next root (a semitone below it), w a walking step (scale tone between).
fn bass(key: &Key, chords: &[Chord], low: i32, pattern: &[(i32, char)]) -> String {
    let mut line = Line::new();
    for (i, chord) in chords.iter().enumerate() {
        let root = low + (chord.root - low).rem_euclid(12);
        let next = chords.get(i + 1).unwrap_or(&chords[0]);
        let next_root = low + (next.root - low).rem_euclid(12);
        for (n, &(len, what)) in pattern.iter().enumerate() {
            let p = match what {
                'f' => root + 7,
                'o' => root + 12,
                't' => nearest(chord.tones[1], root + 4),
                'a' => {
                    if next_root > root {
                        next_root - 1
                    } else {
                        next_root + 1
                    }
                }
                'w' => step(root, n as i32, &chord.scale),
                '_' => {
                    line.rest(len);
                    continue;
                }
                _ => root,
            };
            line.note(key, len, &[p]);
        }
        line.bar();
    }
    line.text()
}

/// Eight bars of a drum: a groove, and a fill in bars 4 and 8.
fn drum(groove: &str, fill: &str) -> String {
    let fill = if fill.is_empty() { groove } else { fill };
    // The second half moves a little: a ghost note before the next bar.
    let mut second: Vec<char> = groove.chars().collect();
    if second.len() == 16 && second[14] == '.' {
        second[14] = 'o';
    }
    let second: String = second.into_iter().collect();
    format!("\"{g}|{g}|{g}|{f}|{s}|{s}|{s}|{f}\"", g = groove, s = second, f = fill)
}

// ---------- the song ----------

/// Write a mood song from a brief; `seed` decides everything the brief leaves open.
pub fn compose(brief: &Brief, seed: u64) -> Song {
    let mut rng = Rng::new(seed);
    let style_name = brief.style.clone().filter(|s| STYLES.contains(&s.as_str())).unwrap_or_else(|| {
        // A free-form style: the nearest of ours by a word in it.
        let s = brief.style.clone().unwrap_or_default();
        STYLES.iter().find(|n| s.contains(*n)).map(|n| n.to_string()).unwrap_or_else(|| nearest_style(&s).to_string())
    });
    let st = style(&style_name);
    // Metal: rock, louder and faster, with a double kick.
    let heavy = st.name == "rock" && brief.style.as_deref().is_some_and(|s| HEAVY.iter().any(|w| s.contains(w)));
    let energy = brief.energy.unwrap_or_else(|| 0.3 + 0.4 * rng.unit());
    let energy = if heavy { energy.max(0.8) } else { energy };
    let bright = brief.brightness.unwrap_or_else(|| 0.3 + 0.5 * rng.unit());
    let tempo = brief
        .tempo
        .unwrap_or_else(|| st.tempo.0 + ((st.tempo.1 - st.tempo.0) as f64 * (0.25 + 0.5 * energy)).round() as u32)
        .clamp(st.tempo.0 - 10, st.tempo.1 + 10);
    let tonic = brief.key.as_deref().and_then(parse_tonic).unwrap_or_else(|| *rng.pick(&[0, 2, 3, 5, 7, 8, 9, 10, 4]));
    let key = Key { flats: [1, 3, 5, 8, 10].contains(&tonic) };

    let avoid = &brief.avoid;
    let keys_inst = choose(&mut rng, &brief.keys, st.keys, avoid);
    let pad_inst = choose(&mut rng, &brief.pad, st.pads, avoid);
    let lead_focus = choose(&mut rng, &brief.lead, st.leads_focus, avoid);
    let lead_work = if brief.lead.is_some() { lead_focus.clone() } else { choose(&mut rng, &None, st.leads_work, avoid) };
    let bass_inst = choose(&mut rng, &brief.bass, st.basses, avoid);
    let sting_inst = rng.pick(st.sting).to_string();
    let comp_kind =
        if ["harp", "guitar", "synthpluck"].contains(&keys_inst.as_str()) || st.name == "chiptune" { Comp::Arp } else { Comp::Block };
    let guitars = ["dgtr", "rockgtr"].contains(&keys_inst.as_str());

    // ---- harmony: one progression for focus and work, one for tension ----
    let bright_progs: &[[usize; 4]] = &[
        [0, 5, 3, 4],
        [0, 4, 5, 3],
        [0, 3, 5, 4],
        [3, 4, 2, 5],
        [0, 2, 3, 4],
        [3, 0, 4, 5],
        [0, 3, 0, 4],
        [0, 4, 3, 4],
        [0, 1, 3, 4],
        [3, 4, 0, 0],
        [0, 5, 1, 4],
        [0, 3, 1, 4],
        [3, 0, 1, 4],
        [0, 2, 5, 4],
    ];
    let dark_progs: &[[usize; 4]] = &[
        [5, 3, 0, 4],
        [1, 4, 0, 5],
        [5, 1, 3, 4],
        [3, 4, 5, 5],
        [5, 2, 3, 0],
        [5, 4, 3, 4],
        [1, 2, 3, 4],
        [5, 3, 4, 0],
        [2, 5, 3, 4],
        [5, 0, 3, 4],
        [1, 3, 4, 5],
    ];
    let jazz_progs: &[[usize; 4]] =
        &[[1, 4, 0, 5], [0, 5, 1, 4], [2, 5, 1, 4], [3, 2, 1, 4], [0, 3, 1, 4], [2, 1, 4, 0], [3, 4, 2, 5], [5, 1, 4, 0]];
    let bank = |rng: &mut Rng| -> [usize; 4] {
        if st.name == "jazz" {
            *rng.pick(jazz_progs)
        } else if rng.unit() < bright {
            *rng.pick(bright_progs)
        } else {
            *rng.pick(dark_progs)
        }
    };
    let prog = bank(&mut rng);
    // Half the songs answer the first four bars with another progression (A B), the rest repeat
    // them (A A), often with a turnaround on V.
    let second = if rng.chance(0.45) { bank(&mut rng) } else { prog };
    let mut degrees: Vec<usize> = prog.iter().chain(second.iter()).copied().collect();
    if second == prog && rng.chance(0.5) {
        degrees[7] = 4;
    }
    let chords: Vec<Chord> = degrees.iter().map(|&d| chord_on(tonic, &MAJOR, d, st.sevenths, false)).collect();
    let minor_tonic = (tonic + 9).rem_euclid(12);
    let tension_progs: &[[usize; 4]] = &[
        [0, 5, 3, 4],
        [0, 6, 5, 4],
        [0, 3, 6, 2],
        [0, 5, 6, 4],
        [0, 3, 0, 4],
        [0, 0, 5, 4],
        [0, 3, 4, 0],
        [0, 6, 3, 4],
        [0, 2, 3, 4],
        [0, 5, 2, 4],
    ];
    let tprog = *rng.pick(tension_progs);
    let tsecond = if rng.chance(0.4) { *rng.pick(tension_progs) } else { tprog };
    let tdeg: Vec<usize> = tprog.iter().chain(tsecond.iter()).copied().collect();
    let tchords: Vec<Chord> = tdeg.iter().map(|&d| chord_on(minor_tonic, &MINOR, d, false, true)).collect();

    // ---- patterns ----
    let focus_rhythms: &[Cell] = &[&[8], &[4, 4], &[6, 2], &[-2, 6], &[3, 4, 1], &[-4, 4], &[2, 6]];
    let work_rhythms: &[Cell] = if st.name == "jazz" {
        &[&[-1, 3, -1, 3], &[3, 1, -4], &[-2, 1, -1, 3, -1], &[-3, 1, -1, 3], &[-1, 1, -2, 3, 1], &[2, -1, 1, -2, 2]]
    } else {
        &[
            &[-1, 3, 1, 3],
            &[3, 3, 2],
            &[-2, 2, -2, 2],
            &[4, -1, 1, 2],
            &[2, 2, 2, 2],
            &[3, 1, 2, 2],
            &[-1, 1, 2, -1, 1, 2],
            &[2, 1, 1, 3, 1],
        ]
    };
    let arps: &[&[usize]] = &[&[0, 1, 2, 3, 2, 1, 2, 3], &[0, 2, 1, 3, 1, 2, 1, 3], &[0, 1, 2, 1, 3, 1, 2, 1], &[0, 3, 2, 1, 2, 3, 2, 1]];
    let focus_rhythm = *rng.pick(focus_rhythms);
    // Busier comping with more energy: a pick from the part of the list that fits.
    let at = ((energy * work_rhythms.len() as f64) as usize + rng.below(3)).saturating_sub(1).min(work_rhythms.len() - 1);
    let work_rhythm = work_rhythms[at];
    let arp_focus = *rng.pick(arps);
    let arp_work = *rng.pick(arps);
    let focus_bass: &[(i32, char)] =
        rng.pick(&[&[(6, 'r'), (2, 'f')][..], &[(4, 'r'), (4, 'f')], &[(8, 'r')], &[(4, 'r'), (2, 'f'), (2, 'o')]]);
    let work_bass: &[(i32, char)] = match st.name {
        "jazz" => &[(2, 'r'), (2, 'w'), (2, 't'), (2, 'a')],
        "chiptune" => &[(1, 'r'), (1, 'o'), (1, 'r'), (1, 'o'), (1, 'r'), (1, 'o'), (1, 'f'), (1, 'o')],
        "ambient" => &[(6, 'r'), (2, 'f')],
        _ => rng.pick(&[
            &[(3, 'r'), (1, 'r'), (2, 'f'), (2, 'o')][..],
            &[(3, 'r'), (3, 'r'), (2, 'a')],
            &[(2, 'r'), (1, 'r'), (1, 'r'), (2, 'f'), (2, 'a')],
        ]),
    };

    // ---- registers ----
    let lead_low = 64 + (bright * 5.0) as i32;
    let lead_high = lead_low + 17;
    let keys_low = if comp_kind == Comp::Arp { 55 } else { 52 };
    let bass_low = if bass_inst == "celli" { 38 } else { 31 };

    let title = brief.title.clone().unwrap_or_else(|| {
        let a = rng.pick(&["Quiet", "Late", "Slow", "Paper", "Glass", "Warm", "Blue", "Small", "Open", "Long"]);
        let b = rng.pick(&["Commit", "Window", "Branch", "Compiler", "Lantern", "Harbour", "Loop", "Garden", "Signal", "Draft"]);
        format!("{} {}", a, b)
    });
    let summary =
        format!("{} major, {} bpm, {} and {}", key.pc_name(tonic).replace('b', "♭").replace('#', "♯"), tempo, keys_inst, lead_focus);

    // ---- write it ----
    let mut s = String::new();
    s.push_str("@salt 1\n");
    s.push_str(&format!("// {} ({}): written by salt's mood composer. {}.\n", title, style_name, summary));
    s.push_str("// Sections are moods: focus (calm), work (a groove), tension (relative minor); done is a stinger.\n\n");
    s.push_str(&format!("bpm {}\ntime_signature 4/4\nkey {} major\nreverb {}\nhumanize 0.3\n", tempo, key.pc_name(tonic), st.reverb));
    if let Some(sw) = st.swing {
        s.push_str(&format!("swing {}\n", sw));
    }
    s.push('\n');
    let mut declared: Vec<String> = Vec::new();
    let tension_lead = match st.name {
        "chiptune" => "square",
        "rock" | "synthwave" => "leadsaw",
        _ => "horns",
    };
    let tension_ost = if ["orchestral", "acoustic", "jazz"].contains(&st.name) { "celli" } else { "pulse" };
    for inst in [&keys_inst, &pad_inst, &lead_focus, &lead_work, &bass_inst, &sting_inst].into_iter().map(|s| s.as_str()).chain([
        "strings",
        "faststrings",
        "timpani",
        tension_lead,
        tension_ost,
    ]) {
        if declared.iter().any(|d| d == inst) || patch_body(inst).is_some() {
            continue;
        }
        if let Some(decl) = declaration(inst) {
            s.push_str(&format!("instrument {:<11} = {}\n", inst, decl));
            declared.push(inst.to_string());
        }
    }
    if let Some(kit) = st.kit {
        s.push_str(&format!("drumkit \"{}#{}\"\n", MSG, kit));
    }
    // salt's own synth patches for the parts that use them; pulse always, for tension.
    let mut patched: Vec<&str> = Vec::new();
    for inst in [&keys_inst, &pad_inst, &lead_focus, &lead_work, &bass_inst, &sting_inst]
        .into_iter()
        .map(|s| s.as_str())
        .chain([tension_lead, "pulse"])
    {
        if let Some(body) = patch_body(inst).filter(|_| !patched.contains(&inst)) {
            s.push_str(&format!("\npatch {}\n{}end_patch\n", inst, body));
            patched.push(inst);
        }
    }
    s.push('\n');

    let keys_vol = match keys_inst.as_str() {
        "square" => 0.25,
        "supersaw" => 0.17,
        "synthpluck" => 0.9,
        "dgtr" | "rockgtr" => 0.4,
        _ => 0.45,
    };
    let pad_vol = match pad_inst.as_str() {
        "supersaw" => 0.2,
        "analogpad" => 0.35,
        "organ" => 0.25,
        _ => 0.3,
    };
    let lead_vol = |inst: &str| match inst {
        "square" => 0.45,
        "leadsaw" => 0.6,
        "glassbell" => 0.7,
        "synthpluck" => 1.4,
        "dgtr" => 0.5,
        "kalimba" | "celesta" | "musicbox" | "glock" => 1.2,
        _ => 0.9,
    };

    // Synth basses and the electronic and rock kits are loud: these bring them under the tune.
    let bass_scale = if bass_inst == "moogbass" { 0.6 } else { 1.0 };
    let dv = match st.name {
        "rock" => "volume 0.45 ",
        "synthwave" => "volume 0.3 ",
        _ => "",
    };
    // Each part's effect chain (salt's per-line effects): depth and air for the style.
    let fx_keys = fx(st.name, "keys", &keys_inst, &mut rng);
    let fx_pad = fx(st.name, "pad", &pad_inst, &mut rng);
    let fx_lead = fx(st.name, "lead", &lead_focus, &mut rng);
    let fx_lead_work = fx(st.name, "lead", &lead_work, &mut rng);
    let fx_bass = fx(st.name, "bass", &bass_inst, &mut rng);
    let fx_hat = fx(st.name, "hat", "", &mut rng);
    let hat = |name: &str| if ["hihat", "shaker", "open_hat", "ride"].contains(&name) { fx_hat.as_str() } else { "" };
    // Guitars play power chords: held while focusing, chugging at work.
    let focus_power: &[i8] = rng.pick(&[&[8][..], &[4, 4], &[6, 2], &[3, 3, 2]]);
    let work_power: &[i8] = if heavy {
        &[1, 1, 1, 1, 1, 1, 1, 1]
    } else {
        rng.pick(&[&[1, 1, 1, 1, 1, 1, 1, 1][..], &[2, 1, 1, 2, 1, 1], &[1, 1, 2, 1, 1, 2], &[3, 3, 2], &[2, 2, 1, 1, 2]])
    };

    // focus
    s.push_str("section focus\n");
    let focus_keys =
        if guitars { power(&key, &chords, focus_power) } else { comp(&key, &chords, keys_low, comp_kind, focus_rhythm, arp_focus) };
    s.push_str(&format!("  {} {}volume {} p {}\n", keys_inst, fx_keys, keys_vol, focus_keys));
    s.push_str(&format!("  {} {}volume {} pp {}\n", pad_inst, fx_pad, pad_vol, pad(&key, &chords, 62)));
    s.push_str(&format!(
        "  {} layer 1 {}volume {} mp {}\n",
        lead_focus,
        fx_lead,
        lead_vol(&lead_focus),
        tune(&mut rng, &key, &chords, FOCUS_CALLS, FOCUS_ANSWERS, lead_low, lead_high)
    ));
    s.push_str(&format!(
        "  {} layer 2 {}volume {:.2} p {}\n",
        bass_inst,
        fx_bass,
        0.5 * bass_scale,
        bass(&key, &chords, bass_low, focus_bass)
    ));
    match st.name {
        "lofi" | "acoustic" | "rock" => {
            s.push_str(&format!("  hihat layer 2 {}{}{}\n", fx_hat, dv, drum("..x...x...x...x.", "..x...x...x.x.x.")));
            s.push_str(&format!("  kick layer 2 {}{}\n", dv, drum("x.........x.....", "")));
        }
        "synthwave" => {
            s.push_str(&format!("  hihat layer 2 {}{}{}\n", fx_hat, dv, drum("..x...x...x...x.", "..x...x...x.xxx.")));
            s.push_str(&format!("  kick layer 2 {}{}\n", dv, drum("x.......x.......", "")));
        }
        "jazz" => s.push_str(&format!("  ride layer 2 {}\n", drum("x...x...x...x...", "x...x...x...x.x."))),
        "chiptune" => s.push_str(&format!("  hihat layer 2 {}\n", drum("..x...x...x...x.", "..x...x...x.xxx."))),
        "orchestral" => s.push_str(&format!("  faststrings layer 2 volume 0.35 p {}\n", comp(&key, &chords, 60, Comp::Arp, &[], arp_work))),
        _ => {}
    }
    s.push_str("end_section\n\n");

    // work
    s.push_str("section work\n");
    let work_keys =
        if guitars { power(&key, &chords, work_power) } else { comp(&key, &chords, keys_low, comp_kind, work_rhythm, arp_work) };
    s.push_str(&format!("  {} {}volume {} mp {}\n", keys_inst, fx_keys, keys_vol, work_keys));
    s.push_str(&format!("  {} {}volume {:.2} mp {}\n", bass_inst, fx_bass, 0.8 * bass_scale, bass(&key, &chords, bass_low, work_bass)));
    // Grooves: (drum, pattern, fill in bars 4 and 8), a few to a style.
    type Groove = &'static [(&'static str, &'static str, &'static str)];
    let grooves: &[Groove] = match st.name {
        "lofi" => &[
            &[
                ("kick", "x......x..x.....", "x......x..x..x.."),
                ("snare", "........X.......", "........X.....o."),
                ("hihat", "x.o.x.o.x.o.x.o.", "x.o.x.o.x.o.xxo."),
            ],
            &[
                ("kick", "x.....x...x.....", "x.....x...x..x.."),
                ("snare", "....X.......X...", "....X.......X.o."),
                ("hihat", "x.x.x.x.x.x.x.x.", "x.x.x.x.x.x.xxx."),
            ],
            &[
                ("kick", "x..x......x.....", "x..x......x..x.x"),
                ("rim", "....x.......x...", "....x.......x.x."),
                ("hihat", "..x...x...x...x.", "..x...x...x.x.x."),
            ],
            &[("kick", "x.......x..x....", ""), ("snare", "....X..o....X...", "....X..o....X.oo"), ("shaker", "x.o.x.o.x.o.x.o.", "")],
        ],
        "jazz" => &[
            &[
                ("ride", "x...x.x.x...x.x.", "x...x.x.x...x.xx"),
                ("hihat", "....x.......x...", ""),
                ("snare", "..........o.....", "..o.......o.o.o."),
            ],
            &[
                ("ride", "x...x.x.x...x.x.", ""),
                ("hihat", "....x.......x...", ""),
                ("kick", "x.......o.......", ""),
                ("snare", "......o.......o.", "..o...o...o.o.o."),
            ],
            &[("ride", "x.x.x.x.x.x.x.x.", "x.x.x.x.x.x.xxxx"), ("hihat", "....x.......x...", ""), ("snare", "............o...", "")],
        ],
        "acoustic" => &[
            &[
                ("shaker", "x.o.x.o.x.o.x.o.", "x.o.x.o.x.o.xxxx"),
                ("kick", "x.......x.......", "x.......x...x..."),
                ("tambourine", "....x.......x...", ""),
            ],
            &[("kick", "x.....x.x.......", ""), ("rim", "....x.......x...", "....x.......x.xx"), ("shaker", "xoxoxoxoxoxoxoxo", "")],
            &[
                ("kick", "x.......x.x.....", "x.......x.x..x.."),
                ("snare", "....o.......X...", "....o.......X.oo"),
                ("hihat", "x.x.x.x.x.x.x.x.", ""),
            ],
        ],
        "chiptune" => &[
            &[
                ("kick", "x...x...x...x...", "x...x...x.x.x.x."),
                ("snare", "....X.......X...", "....X.......XXXX"),
                ("hihat", "x.x.x.x.x.x.x.x.", ""),
            ],
            &[("kick", "x..x..x...x.....", ""), ("snare", "....X.......X...", "....X...X...XXXX"), ("hihat", "xxxxxxxxxxxxxxxx", "")],
            &[("kick", "x.......x.x.....", ""), ("clap", "....X.......X...", "....X.......X.XX"), ("open_hat", "..x...x...x...x.", "")],
        ],
        "synthwave" => &[
            &[
                ("kick", "x...x...x...x...", "x...x...x...x.xx"),
                ("clap", "....X.......X...", ""),
                ("hihat", "..x...x...x...x.", "..x...x...x.xxx."),
            ],
            &[("kick", "x.......x.x.....", ""), ("snare", "....X.......X...", "....X.......X.XX"), ("hihat", "x.x.x.x.x.x.x.x.", "")],
            &[("kick", "x...x...x...x...", ""), ("snare", "....X.......X...", "....X...X...XXXX"), ("open_hat", "..x...x...x...x.", "")],
        ],
        "rock" if heavy => &[
            &[("kick", "xxxxxxxxxxxxxxxx", ""), ("snare", "....X.......X...", "....X...X.X.XXXX"), ("crash", "x.......x.......", "")],
            &[("kick", "x.xxx.xxx.xxx.xx", ""), ("snare", "....X.......X...", "....X.......XXXX"), ("ride", "x.x.x.x.x.x.x.x.", "")],
        ],
        "rock" => &[
            &[
                ("kick", "x.......x.x.....", "x.......x.x.x.x."),
                ("snare", "....X.......X...", "....X.......XXXX"),
                ("hihat", "x.x.x.x.x.x.x.x.", ""),
            ],
            &[("kick", "x.x.....x.x.....", ""), ("snare", "....X.......X...", "....X...X.X.XXXX"), ("ride", "x.x.x.x.x.x.x.x.", "")],
            &[("kick", "x..x..x.x.......", "x..x..x.x..x.xxx"), ("snare", "....X.......X...", ""), ("open_hat", "x.x.x.x.x.x.x.x.", "")],
        ],
        _ => &[],
    };
    let groove: Groove = if grooves.is_empty() { &[] } else { *rng.pick(grooves) };
    for (drum_name, pattern, fill) in groove {
        // A crash keeps its pattern: no ghost notes or fills.
        let line = if *drum_name == "crash" { format!("\"{}\"", [*pattern; 8].join("|")) } else { drum(pattern, fill) };
        s.push_str(&format!("  {} layer 1 {}{}{}\n", drum_name, hat(drum_name), dv, line));
    }
    match st.name {
        "orchestral" | "ambient" => {
            s.push_str(&format!("  faststrings layer 1 volume 0.4 p {}\n", comp(&key, &chords, 60, Comp::Arp, &[], arp_focus)));
        }
        "rock" | "synthwave" => {
            // A second part comes in at layer 3: the pad an octave up, or a pluck arpeggio.
            s.push_str(&format!("  {} layer 3 {}volume {} p {}\n", pad_inst, fx_pad, pad_vol, pad(&key, &chords, 67)));
        }
        _ => {}
    }
    s.push_str(&format!(
        "  {} layer 2 {}volume {:.2} mf {}\n",
        lead_work,
        fx_lead_work,
        lead_vol(&lead_work) * 0.8,
        tune(&mut rng, &key, &chords, WORK_CALLS, WORK_ANSWERS, lead_low, lead_high)
    ));
    s.push_str(&format!("  strings layer 3 volume 0.3 pp {}\n", pad(&key, &chords, 62)));
    s.push_str("end_section\n\n");

    // tension, in the relative minor
    s.push_str("section tension\n");
    s.push_str(&format!("  key {} minor\n", key.pc_name(minor_tonic)));
    let ost: &[(i32, char)] = rng.pick(&[
        &[(1, 'r'), (1, 'r'), (1, 'o'), (1, 'r'), (1, 'f'), (1, 'r'), (1, 'o'), (1, 'r')][..],
        &[(1, 'r'), (1, 'o'), (1, 'r'), (1, 'o'), (1, 'r'), (1, 'o'), (1, 'f'), (1, 'o')],
        &[(1, 'r'), (1, 'r'), (1, 'f'), (1, 'r'), (1, 'r'), (1, 'r'), (1, 'o'), (1, 'f')],
    ]);
    if tension_ost == "pulse" {
        s.push_str(&format!("  pulse volume 0.6 mp {}\n", bass(&key, &tchords, 31, ost)));
    } else {
        s.push_str(&format!("  celli volume 0.6 release 0.1 mp {}\n", bass(&key, &tchords, 38, ost)));
    }
    s.push_str(&format!("  strings volume 0.4 pp {}\n", pad(&key, &tchords, 52)));
    if st.kit.is_some() && st.name != "orchestral" {
        s.push_str(&format!("  hihat {}{}\n", dv, drum("x.x.x.x.x.x.x.x.", "x.x.x.x.x.xxx.x.")));
    }
    s.push_str(&format!("  faststrings layer 1 volume 0.45 p {}\n", comp(&key, &tchords, 62, Comp::Arp, &[], rng.pick(arps))));
    if st.kit.is_some() {
        s.push_str(&format!("  kick layer 2 {}{}\n", dv, drum("x.......x.x.....", "x.......x.x.x.x.")));
        s.push_str(&format!("  snare layer 2 {}{}\n", dv, drum("....X.......X...", "....X.......XXXX")));
    }
    let mut timp = Line::new();
    for c in &tchords {
        timp.note(&key, 8, &[40 + (c.root - 40).rem_euclid(12)]);
        timp.bar();
    }
    s.push_str(&format!("  timpani layer 2 volume 0.6 mf {}\n", timp.text()));
    s.push_str(&format!(
        "  {} layer 3 volume {} mp {}\n",
        tension_lead,
        if tension_lead == "square" { 0.35 } else { 0.7 },
        tune(&mut rng, &key, &tchords, CALL_CELLS, CALL_ANSWERS, 60, 72)
    ));
    s.push_str("end_section\n\n");

    // done: the tonic chord, arpeggiated up, on top of whatever plays
    let triad = chord_on(tonic, &MAJOR, 0, false, false);
    let v = voice(&triad, &[], 72);
    let mut sting = Line::new();
    for n in v.iter().chain(std::iter::once(&(v[0] + 12))) {
        sting.note(&key, 1, &[*n]);
    }
    // Land on the tonic.
    sting.note(&key, 4, &[nearest(tonic, v[0] + 12)]);
    sting.bar();
    sting.rest(8);
    let mut sting_chord = Line::new();
    sting_chord.rest(4);
    sting_chord.note(&key, 4, &voice(&triad, &[], 55));
    sting_chord.bar();
    sting_chord.rest(8);
    s.push_str("section done\n");
    s.push_str(&format!("  {} mf {}\n", sting_inst, sting.text()));
    s.push_str(&format!("  {} volume 0.5 p {}\n", keys_inst, sting_chord.text()));
    s.push_str("end_section\n\nplay focus, work, tension\n");

    let fingerprint = format!(
        "{}|{}|{}|{:?}|{:?}|{}|{}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}",
        style_name,
        tonic,
        tempo,
        degrees,
        tdeg,
        keys_inst,
        pad_inst,
        lead_focus,
        lead_work,
        bass_inst,
        focus_rhythm,
        work_rhythm,
        focus_bass,
        groove
    );
    let instruments = vec![keys_inst, pad_inst, lead_focus, lead_work, bass_inst];
    Song { source: s, fingerprint, title, style: style_name, summary, energy, brightness: bright, instruments }
}

/// A brief for a song unlike `last`: the opposite feel, other instruments, and another style
/// unless `keep_style` (the listener asked for this one).
pub fn contrast(last: &Song, keep_style: bool, seed: u64) -> Brief {
    let mut rng = Rng::new(seed);
    let away = |x: f64, rng: &mut Rng| if x < 0.5 { 0.6 + 0.35 * rng.unit() } else { 0.05 + 0.3 * rng.unit() };
    let style = if keep_style {
        last.style.clone()
    } else {
        let others: Vec<&'static str> = STYLES.iter().copied().filter(|s| *s != last.style).collect();
        rng.pick(&others).to_string()
    };
    Brief {
        style: Some(style),
        energy: Some(away(last.energy, &mut rng)),
        brightness: Some(away(last.brightness, &mut rng)),
        avoid: last.instruments.clone(),
        ..Brief::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hundreds_of_songs_in_every_style_compile_and_differ() {
        let mut fingerprints = std::collections::HashSet::new();
        let per_style = 200u64;
        for (i, style) in STYLES.iter().enumerate() {
            for n in 0..per_style {
                let brief = Brief { style: Some(style.to_string()), ..Brief::default() };
                let song = compose(&brief, n * 7919 + i as u64 * 104_729 + 1);
                let compiled = salt::driver::compile_with(&song.source, None, false, Some("composed.slt".into()), false);
                assert!(compiled.ok(), "{} song {}: {:?}\n{}", style, n, compiled.errors, song.source);
                let top: Vec<&str> = compiled.song.section_order.iter().map(|s| s.as_str()).filter(|s| !s.contains('~')).collect();
                assert_eq!(top, ["focus", "work", "tension", "done"], "{}", song.source);
                if n % 25 == 0 {
                    // Every section a whole loop of 8 bars, the stinger 2.
                    let music = salt::game::GameMusic::new(48_000);
                    let info = music.load_song_with("s", &song.source, None, false).unwrap();
                    let bars: Vec<usize> = info.sections.iter().map(|s| s.bars).collect();
                    assert_eq!(bars, [8, 8, 8, 2], "{}", song.source);
                    assert!(info.sections[0].layers.len() >= 2 && info.sections[1].layers.len() >= 3, "{}", song.source);
                }
                fingerprints.insert(song.fingerprint);
            }
        }
        // Beyond the tunes (new in every song), at least five in six differ in key, tempo,
        // harmony, instruments or rhythm.
        let all = per_style as usize * STYLES.len();
        assert!(fingerprints.len() * 6 >= all * 5, "only {} distinct songs of {}", fingerprints.len(), all);
    }

    #[test]
    fn genre_words_find_the_nearest_style() {
        for (words, style) in [
            ("bossa nova", "jazz"),
            ("thrash metal", "rock"),
            ("lo-fi hip-hop", "lofi"),
            ("indie folk", "acoustic"),
            ("deep house", "synthwave"),
            ("film score", "orchestral"),
            ("dream pop", "ambient"),
            ("k-pop", "synthwave"),
            ("metal music while we bang code out", "rock"),
            ("would like some rock music", "rock"),
            ("lo fi and chill", "lofi"),
        ] {
            let song = compose(&Brief { style: Some(words.into()), ..Brief::default() }, 3);
            assert_eq!(song.style, style, "{}", words);
        }
        let metal = compose(&Brief { style: Some("death metal".into()), ..Brief::default() }, 3);
        assert!(metal.energy >= 0.8);
    }

    #[test]
    fn a_next_song_is_a_different_kind_of_song() {
        for seed in 1..60u64 {
            let last = compose(&Brief { style: Some("jazz".into()), ..Brief::default() }, seed);
            let other = compose(&contrast(&last, false, seed), seed + 1000);
            assert_ne!(other.style, last.style);
            assert!((other.energy - last.energy).abs() > 0.1 || (other.brightness - last.brightness).abs() > 0.1);
            let same = compose(&contrast(&last, true, seed), seed + 2000);
            assert_eq!(same.style, "jazz");
            assert_ne!(same.instruments[0], last.instruments[0], "the keys should change");
        }
    }

    #[test]
    fn a_brief_picks_the_style_key_and_instruments() {
        let brief = Brief::from_json(&serde_json::json!({
            "title": "Night Shift", "style": "lofi and chill", "key": "Eb", "tempo": 78, "lead": "kalimba", "keys": "electric piano"
        }));
        let song = compose(&brief, 7);
        assert_eq!(song.style, "lofi");
        assert_eq!(song.title, "Night Shift");
        assert!(song.source.contains("key Eb major"));
        assert!(song.source.contains("bpm 78"));
        assert!(song.source.contains("instrument kalimba"));
        assert!(song.source.contains("instrument rhodes"));
        assert!(song.summary.starts_with("E♭ major"));
        assert_eq!(compose(&Brief { style: Some("start a jazz song".into()), ..Brief::default() }, 1).style, "jazz");
    }
}
