//! Writes songs from a short brief: a genre (or a mix of genres), a key, a tempo, how bright
//! and how busy, and optionally the instruments. `salt-lang mood` plays them while you work,
//! the MCP server's `compose_song` writes one to start from, and a game can write its own.
//!
//! A song's sections are moods with `layer N` parts, and a `done` stinger: focus is calm
//! (chords and a pad, a sparse tune from layer 1), work adds the genre's groove (bass and drums,
//! a busier tune), tension turns to a minor key over a pulse. The moods share one key, tempo and
//! tonic, so a player can move between them at a section end without a jolt.
//!
//! Genres come in families ([`genres`]): a family is a way of making music (grooves, harmony,
//! bass lines, instruments, effect chains), a genre changes a few of those. Each mood can be in
//! its own genre ([`words::read`]: "bossa nova verses with a rock chorus").
//!
//! Every song uses salt's shippable sounds only: FreePats and MuseScore_General samples, each
//! with a built-in fallback, and salt's own synth patches, so it always compiles and plays.
//! The tunes are new in every song; nothing is taken from existing music.

pub mod fonts;
pub mod genres;
pub mod words;

use genres::{Bass, Cell, Family, Genre, Groove, Harmony, Mode};
use serde_json::Value;
pub use words::Mix;

/// What a song should be. Every field is optional; what is missing is chosen at random.
#[derive(Debug, Clone, Default)]
pub struct Brief {
    pub title: Option<String>,
    /// A genre, a mix ("bossa nova verses with a rock chorus") or any words naming one.
    pub style: Option<String>,
    /// The tonic: "C", "Eb", "F#".
    pub key: Option<String>,
    pub tempo: Option<u32>,
    /// 0 calm .. 1 busy: denser patterns.
    pub energy: Option<f64>,
    /// 0 dark .. 1 bright: the harmony and the tune's register.
    pub brightness: Option<f64>,
    pub keys: Option<String>,
    pub pad: Option<String>,
    pub lead: Option<String>,
    pub bass: Option<String>,
    /// Instruments not to pick unless asked for: a "next song" avoids the last song's.
    pub avoid: Vec<String>,
    /// The listener chose this style: variations keep to it instead of drifting.
    pub hold: bool,
}

impl Brief {
    pub fn from_json(v: &Value) -> Brief {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(|x| x.trim().to_string()).filter(|x| !x.is_empty());
        let f = |k: &str| v.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite());
        Brief {
            title: s("title").map(|t| t.chars().filter(|c| !c.is_control()).take(60).collect()),
            style: s("style").map(|x| x.chars().take(200).collect::<String>().to_lowercase()),
            key: s("key"),
            // Kept as asked: the song moves it into its genre's range, and says so.
            tempo: f("tempo").map(|t| t.round().clamp(0.0, 100_000.0) as u32),
            energy: f("energy").map(|x| x.clamp(0.0, 1.0)),
            brightness: f("brightness").map(|x| x.clamp(0.0, 1.0)),
            keys: s("keys").map(|x| x.to_lowercase()),
            pad: s("pad").map(|x| x.to_lowercase()),
            lead: s("lead").map(|x| x.to_lowercase()),
            bass: s("bass").map(|x| x.to_lowercase()),
            avoid: Vec::new(),
            hold: v.get("hold").and_then(|x| x.as_bool()).unwrap_or(false),
        }
    }

    /// Whether the brief can be written as asked: an error for a key that is not one,
    /// else what the song will change (a tempo outside its genre's range).
    pub fn check(&self) -> Result<Vec<String>, String> {
        if let Some(key) = &self.key {
            parse_key(key)?;
        }
        Ok(self.tempo.and_then(|t| asked_tempo(t, focus_genre(self)).1).into_iter().collect())
    }
}

/// The genre a brief's song is focused on (lo-fi hip-hop when it names none).
fn focus_genre(brief: &Brief) -> &'static Genre {
    let default = genres::genre("lo-fi hip-hop").unwrap_or(&genres::GENRES[0]);
    brief.style.as_deref().and_then(words::read).map_or(default, |m| m.focus)
}

/// A tempo asked for, in `g`'s range: it may leave the range by a quarter (a song on
/// the way between two genres blends their tempos). With a note when it moved.
fn asked_tempo(t: u32, g: &Genre) -> (u32, Option<String>) {
    let range = g.tempo.unwrap_or(genres::family(g.family).tempo);
    let (low, high) = ((range.0 * 3 / 4).max(40), range.1 * 5 / 4);
    let tempo = t.clamp(low, high);
    let note = (tempo != t).then(|| {
        format!(
            "{} bpm is outside what {} plays ({} to {} bpm, or a little past), so the song is {} bpm.",
            t, g.name, range.0, range.1, tempo
        )
    });
    (tempo, note)
}

/// What was written.
#[derive(Debug, Clone)]
pub struct Song {
    pub source: String,
    /// The choices that shape how it sounds (genres, key, tempo, harmony, instruments, rhythms):
    /// two songs with the same fingerprint differ only in their tunes.
    pub fingerprint: String,
    pub title: String,
    /// The genre, or the mix in words that read back as the same mix.
    pub style: String,
    /// The family of the focus mood's genre.
    pub family: String,
    /// The genre of each mood: focus, work, tension.
    pub genres: [String; 3],
    /// "E♭ major, 82 bpm, rhodes and kalimba"
    pub summary: String,
    /// The feel it was written with, 0..1 each, and its instruments: what a "next song" moves away from.
    pub energy: f64,
    pub brightness: f64,
    pub instruments: Vec<String>,
    pub tempo: u32,
    /// The tonic: "Eb".
    pub tonic: String,
    /// The focus mood's lead and pad, which a transition carries into its first songs.
    pub lead: String,
    pub pad: String,
    /// What was not written as the brief asked, and why: a tempo outside the genre's
    /// range, a key that is not one.
    pub notes: Vec<String>,
}

/// The genre a song's words name, or None.
pub fn find_genre(words: &str) -> Option<&'static Genre> {
    words::read(words).map(|m| m.focus)
}

/// Every genre's name, family by family.
pub fn genre_names() -> Vec<&'static str> {
    genres::GENRES.iter().map(|g| g.name).collect()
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

/// How an instrument of the song is declared: a sample with its built-in fallback.
fn declaration(name: &str) -> Option<String> {
    let msg = |preset: &str, fallback: &str| Some(format!("\"{}#{}\" or {}", MSG, preset, fallback));
    let freepats = |path: &str, fallback: &str| Some(format!("\"~/Music/salt-samples/shippable/{}\" or {}", path, fallback));
    match name {
        "rhodes" => msg("Tine Electric Piano", "epiano"),
        "fmep" => msg("FM Electric Piano", "epiano"),
        "piano" => freepats("UprightPianoKW/UprightPianoKW-SF2-20220221/UprightPianoKW-20220221.sf2", "piano"),
        "grand" => msg("Grand Piano", "piano"),
        "honkytonk" => msg("Honky-Tonk Piano", "piano"),
        "harpsichord" => msg("Harpsichord", "harpsichord"),
        "clavinet" => msg("Clavinet", "epiano"),
        "harp" => freepats("ConcertHarp/ConcertHarp-SF2-20200702/ConcertHarp-20200702.sf2", "harp"),
        "guitar" => freepats("SpanishClassicalGuitar/SpanishClassicalGuitar-SF2-20190618/SpanishClassicalGuitar-20190618.sf2", "guitar"),
        "steelgtr" => msg("Steel String Guitar", "guitar"),
        "cleangtr" => msg("Clean Guitar", "guitar"),
        "jazzgtr" => msg("Jazz Guitar", "guitar"),
        "funkgtr" => msg("Funk Guitar", "guitar"),
        "slidegtr" => msg("Hawaiian Guitar", "guitar"),
        "muted" => msg("Palm Muted Guitar", "overdrive"),
        "overdrive" => msg("Overdrive Guitar", "overdrive"),
        "dgtr" => msg("Distortion Guitar", "overdrive"),
        "banjo" => msg("Banjo", "pluck"),
        "mandolin" => msg("Mandolin", "pluck"),
        "ukulele" => msg("Ukulele", "guitar"),
        "sitar" => msg("Sitar", "pluck"),
        "dulcimer" => msg("Dulcimer", "harp"),
        "vibes" => msg("Vibraphone", "vibes"),
        "marimba" => msg("Marimba", "marimba"),
        "kalimba" => msg("Kalimba", "pluck"),
        "celesta" => msg("Celesta", "celesta"),
        "musicbox" => msg("Music Box", "celesta"),
        "glock" => msg("Glockenspiel", "celesta"),
        "steeldrums" => msg("Steel Drums", "marimba"),
        "flute" => msg("Flute", "flute"),
        "recorder" => msg("Recorder", "flute"),
        "whistle" => msg("Whistle", "flute"),
        "panflute" => msg("Pan Flute", "flute"),
        "clarinet" => freepats("Clarinet/Clarinet-SF2-20190818/Clarinet-20190818.sf2", "flute"),
        "oboe" => msg("Oboe", "flute"),
        "shenai" => msg("Shenai", "flute"),
        "bagpipe" => msg("Bagpipe", "organ"),
        "ocarina" => msg("Ocarina", "flute"),
        "harmonica" => msg("Harmonica", "flute"),
        "melodica" => msg("Harmonica", "flute"),
        "altosax" => msg("Alto Sax", "sax"),
        "tenorsax" => msg("Tenor Sax", "sax"),
        "sopsax" => msg("Soprano Sax", "sax"),
        "trumpet" => msg("Trumpet", "brass"),
        "mutetrumpet" => msg("Harmon Mute Trumpet", "brass"),
        "trombone" => msg("Trombone", "brass"),
        "brass" => msg("Brass Section", "brass"),
        "horns" => msg("French Horns", "brass"),
        "accordion" => msg("Accordion", "organ"),
        "bandoneon" => msg("Bandoneon", "organ"),
        "harmonium" => msg("Reed Organ", "organ"),
        "organ" => msg("Rock Organ", "organ"),
        "churchorgan" => msg("Church Organ", "organ"),
        "warmpad" => msg("Warm Pad", "pad"),
        "polysynth" => msg("Polysynth", "saw"),
        "strings" => msg("Strings Slow", "strings"),
        "faststrings" => msg("Strings Fast", "strings"),
        "violin" => msg("Violin", "strings"),
        "fiddle" => msg("Fiddle", "strings"),
        "cello" => msg("Cello", "strings"),
        "celli" => msg("Celli Slow", "strings"),
        "contrabass" => msg("Contrabass", "upright"),
        "choir" => msg("Choir Aahs", "choir"),
        "oohs" => msg("Voice Oohs", "choir"),
        "solovox" => msg("Solo Vox", "choir"),
        "fbass" => msg("Fingered Bass", "bass"),
        "pickbass" => msg("Picked Bass", "bass"),
        "slapbass" => msg("Slap Bass", "bass"),
        "fretless" => msg("Fretless Bass", "bass"),
        "upright" => msg("Acoustic Bass", "upright"),
        "synthbass" => msg("Synth Bass 1", "bass"),
        "square" => msg("Square Lead", "square"),
        "timpani" => msg("Timpani", "bass"),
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
        "synthpluck" => "  osc saw level 4\n  osc square cents -6 level 1.6\n  filter lowpass 900 resonance 0.3 slope 24\n  \
                    filter_envelope amount 3000 decay 0.2 sustain 0.12\n  envelope attack 0 decay 0.45 sustain 0.35 release 0.2\n",
        // A short chord stab for house and garage.
        "stab" => "  osc saw level 4\n  osc square cents 5 level 3\n  filter lowpass 1500 resonance 0.2 slope 24\n  \
                   filter_envelope amount 2500 decay 0.15 sustain 0.2\n  envelope attack 0 decay 0.3 sustain 0.3 release 0.15\n",
        // A sine with a twelfth and an octave over it, ringing out.
        "glassbell" => "  osc sine\n  osc sine semitones 19 level 0.35\n  osc triangle octave 1 level 0.2\n  \
                   envelope attack 0.001 decay 1.2 sustain 0 release 1.0\n",
        // Saw and square an octave down, a resonant filter that bites on each note.
        "moogbass" => "  osc saw\n  osc square octave -1 level 0.6\n  filter lowpass 350 resonance 0.45 slope 24 keytrack 0.2\n  \
                       filter_envelope amount 900 decay 0.12 sustain 0.15\n  envelope attack 0.002 decay 0.25 sustain 0.7 release 0.08\n  drive 0.25\n",
        "subbass" => "  osc sine\n  osc triangle level 0.3\n  filter lowpass 400\n  envelope attack 0.005 decay 0.2 sustain 0.9 release 0.12\n",
        // A long sine that falls into each note, a little driven: trap and drill.
        "boom808" => "  osc sine\n  osc triangle level 0.25\n  pitch_envelope semitones 5 decay 0.05\n  \
                      envelope attack 0.002 decay 1.2 sustain 0.6 release 0.25\n  drive 0.3\n",
        // Two detuned saws growling low: drum and bass.
        "reese" => "  osc saw\n  osc saw cents 14 level 0.9\n  unison 3 detune 25\n  filter lowpass 700 resonance 0.2 slope 24\n  \
                    envelope attack 0.01 decay 0.3 sustain 0.9 release 0.15\n  drive 0.2\n",
        // A filter swept by an lfo: dubstep.
        "wobble" => "  osc saw\n  osc square octave -1 level 0.6\n  filter lowpass 300 resonance 0.5 slope 24\n  \
                     lfo cutoff rate 3 depth 1500 shape sine\n  envelope attack 0.005 decay 0.2 sustain 0.9 release 0.1\n  drive 0.4\n",
        // A short, knocking sine that drops into the note: amapiano's log drum.
        "logdrum" => "  osc sine\n  osc triangle level 0.3\n  pitch_envelope semitones 12 decay 0.03\n  filter lowpass 900\n  \
                      envelope attack 0.001 decay 0.35 sustain 0 release 0.2\n  drive 0.2\n",
        // A squelching resonant filter: acid and techno.
        "acid" => "  osc saw\n  filter lowpass 400 resonance 0.75 slope 24\n  filter_envelope amount 2500 decay 0.15 sustain 0\n  \
                   envelope attack 0.002 decay 0.25 sustain 0.4 release 0.08\n",
        // Wide, driven saws: hardstyle's lead.
        "hoover" => "  osc saw\n  unison 7 detune 50\n  filter lowpass 3500 resonance 0.2\n  \
                     envelope attack 0.005 decay 0.3 sustain 0.8 release 0.2\n  drive 0.35\n",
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

/// Names a brief may use for an instrument, mapped to the ones above.
fn alias(name: &str) -> &str {
    match name {
        "electric piano" | "epiano" | "rhodes" => "rhodes",
        "fm piano" | "dx piano" | "fmep" => "fmep",
        "upright piano" | "piano" => "piano",
        "grand piano" | "grand" => "piano",
        "nylon" | "nylon guitar" | "guitar" | "classical guitar" | "spanish guitar" => "guitar",
        "acoustic guitar" | "steel guitar" | "steelgtr" => "steelgtr",
        "clean guitar" | "cleangtr" => "cleangtr",
        "jazz guitar" | "jazzgtr" => "jazzgtr",
        "vibraphone" | "vibes" => "vibes",
        "music box" | "musicbox" => "musicbox",
        "glockenspiel" | "glock" => "glock",
        "steel drums" | "steel pan" | "steeldrums" => "steeldrums",
        "pad" | "warm pad" | "warmpad" | "synth pad" => "warmpad",
        "strings" | "string section" => "strings",
        "cello" => "cello",
        "celli" => "celli",
        "bass" | "electric bass" | "fingered bass" | "fbass" => "fbass",
        "upright bass" | "double bass" | "acoustic bass" | "upright" => "upright",
        "slap bass" | "slapbass" => "slapbass",
        "fretless" | "fretless bass" => "fretless",
        "synth bass" | "synthbass" => "synthbass",
        "square" | "square lead" | "chip" => "square",
        "super saw" | "supersaw" | "saws" => "supersaw",
        "analog pad" | "analogpad" => "analogpad",
        "glass pad" | "glasspad" => "glasspad",
        "bell" | "bells" | "synth bell" | "glassbell" => "glassbell",
        "synth pluck" | "synthpluck" => "synthpluck",
        "moog" | "moog bass" | "analog bass" | "moogbass" => "moogbass",
        "sub" | "sub bass" | "subbass" => "subbass",
        "808" | "808 bass" | "boom808" => "boom808",
        "saw lead" | "synth lead" | "lead" | "leadsaw" => "leadsaw",
        "distortion guitar" | "electric guitar" | "rock guitar" | "guitars" | "dgtr" => "dgtr",
        "synth guitar" | "rockgtr" => "rockgtr",
        "picked bass" | "pickbass" => "pickbass",
        "organ" | "rock organ" | "hammond" => "organ",
        "church organ" => "churchorgan",
        "sax" | "saxophone" | "tenor sax" | "tenorsax" => "tenorsax",
        "alto sax" | "altosax" => "altosax",
        "soprano sax" | "sopsax" => "sopsax",
        "horn" | "french horn" | "horns" => "horns",
        "voice" | "vocals" | "vox" | "solovox" | "choir" => "choir",
        "oohs" | "voices" => "oohs",
        "harmonium" => "harmonium",
        other => other,
    }
}

/// How loud an instrument plays against a typical sample at the same `volume`, measured with
/// `salt-lang levels` on the calibration song (see the `calibration` test): a line's volume is
/// multiplied by this so every instrument sits where its part should. Plucks and short synth
/// notes measure quiet; the measured difference is followed four fifths of the way.
fn gain(name: &str) -> f64 {
    match name {
        // Measured on long notes; on chugged eighths it is much louder.
        "muted" => 1.1,
        // Strummed and held chords: a little under the tunes they back.
        "guitar" => 0.8,
        "square" => 0.33,
        "synthbass" => 0.35,
        "clarinet" => 0.52,
        "rhodes" => 0.58,
        "trombone" => 0.62,
        "harmonium" => 0.64,
        "recorder" => 0.67,
        "flute" => 0.68,
        "panflute" => 0.71,
        "whistle" => 0.72,
        "polysynth" => 0.74,
        "overdrive" => 0.79,
        "oboe" => 0.8,
        "dgtr" => 0.82,
        "fiddle" => 0.83,
        "bagpipe" | "contrabass" | "oohs" => 0.86,
        "faststrings" | "strings" | "violin" => 0.87,
        "mutetrumpet" => 0.89,
        "warmpad" => 1.11,
        "trumpet" => 1.13,
        "honkytonk" => 1.14,
        "harmonica" | "melodica" | "subbass" => 1.15,
        "bandoneon" => 1.16,
        "celesta" | "marimba" => 1.17,
        "jazzgtr" | "slidegtr" => 1.18,
        "choir" | "piano" => 1.19,
        "brass" => 1.2,
        "timpani" | "wobble" => 1.21,
        "reese" => 1.22,
        "accordion" | "musicbox" => 1.25,
        "clavinet" => 1.1,
        "fretless" => 1.29,
        "cello" => 1.34,
        "cleangtr" => 1.36,
        "steeldrums" => 1.38,
        "sitar" => 1.39,
        "moogbass" | "supersaw" => 1.41,
        "harpsichord" | "slapbass" | "ukulele" => 1.45,
        "mandolin" => 1.46,
        "glock" | "steelgtr" => 1.47,
        "banjo" | "glasspad" => 1.6,
        "dulcimer" => 1.7,
        "vibes" => 1.8,
        "kalimba" => 2.0,
        "glassbell" | "leadsaw" => 2.3,
        "analogpad" => 2.4,
        "logdrum" => 2.6,
        "funkgtr" => 2.7,
        "acid" | "fmep" | "pulse" | "solovox" | "stab" | "synthpluck" => 3.0,
        _ => 1.0,
    }
}

/// The same for pads, measured on held chords (slow attacks measure quiet on short notes).
fn pad_gain(name: &str) -> f64 {
    match name {
        "analogpad" => 2.1,
        "supersaw" | "glasspad" => 1.35,
        "brass" => 1.2,
        "polysynth" => 0.62,
        "harmonium" => 0.64,
        "churchorgan" => 0.88,
        "organ" => 0.9,
        _ => 1.0,
    }
}

/// Guitars that play power chords.
fn power_guitar(name: &str) -> bool {
    ["dgtr", "rockgtr", "overdrive", "muted"].contains(&name)
}

/// Keys that sound best broken into arpeggios.
fn plucked(name: &str) -> bool {
    ["harp", "guitar", "synthpluck", "banjo", "mandolin", "dulcimer", "steelgtr", "marimba", "kalimba", "sitar", "ukulele"].contains(&name)
}

/// Drum lines' volume for each kit, measured like `gain` (Room, Jazz, Brush and Standard alike):
/// some kits are much louder than others.
fn kit_level(kit: &str) -> f64 {
    match kit {
        "Power" | "Electronic" => 0.55,
        "TR-808" => 0.37,
        "Orchestra Kit" => 0.13,
        _ => 0.7,
    }
}

/// Pick the brief's instrument when it names a known one, else one of the genre's.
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

fn parse_tonic(name: &str) -> Option<i32> {
    parse_key(name).ok().map(|k| k.0)
}

/// A mode named in words: `minor`, `m`, `dorian`, `harmonic minor`... Some(None) for no
/// words (the genre picks), None for words that are not a mode.
fn mode_in(words: &str) -> Option<Option<Mode>> {
    Some(Some(match words {
        "" => return Some(None),
        "m" | "min" | "minor" | "aeolian" | "naturalminor" | "harmonicminor" | "melodicminor" | "minorpentatonic" | "blues" => Mode::Minor,
        "maj" | "major" | "ionian" | "pentatonic" | "majorpentatonic" => Mode::Major,
        "dorian" => Mode::Dorian,
        "mixolydian" => Mode::Mixolydian,
        "phrygian" => Mode::Phrygian,
        "lydian" => Mode::Lydian,
        _ => return None,
    }))
}

/// A brief's key: the tonic (a pitch class, C = 0) and the mode it names, if any.
/// "A minor", "Am", "Eb", "F# dorian", "B flat major", "E blues".
pub fn parse_key(name: &str) -> Result<(i32, Option<Mode>), String> {
    let bad = || {
        format!(
            "`key` is a note and, if you like, a mode: \"A minor\", \"Eb\", \"F# dorian\" (modes: major, minor, dorian, mixolydian, phrygian, lydian), not \"{}\"",
            name
        )
    };
    let text = name.trim().to_lowercase();
    let mut chars = text.chars();
    let base: i32 = match chars.next() {
        Some('c') => 0,
        Some('d') => 2,
        Some('e') => 4,
        Some('f') => 5,
        Some('g') => 7,
        Some('a') => 9,
        Some('b') => 11,
        _ => return Err(bad()),
    };
    let rest = chars.as_str();
    let mut words: Vec<String> =
        rest.split(|c: char| c.is_whitespace() || c == '_' || c == '-').filter(|w| !w.is_empty()).map(String::from).collect();
    let mut shift = 0;
    // A sign right after the letter (`F#`, `Bb`, `Fs`, `F♯`, `Ebm`), or a word after it
    // (`F sharp`, `B flat`). `b` or `s` before more letters is a word (`E blues`).
    if let Some(first) = words.first_mut().filter(|w| rest.starts_with(w.as_str())) {
        let mut letters = first.chars();
        let sign = match letters.next() {
            Some('#' | '♯') => 1,
            Some('♭') => -1,
            Some('b') if mode_in(letters.as_str()).is_some() => -1,
            Some('s') if mode_in(letters.as_str()).is_some() => 1,
            _ => 0,
        };
        if sign != 0 {
            shift = sign;
            *first = letters.as_str().to_string();
        }
    }
    words.retain(|w| !w.is_empty());
    if shift == 0 {
        match words.first().map(String::as_str) {
            Some("sharp") => shift = 1,
            Some("flat") => shift = -1,
            _ => {}
        }
        if shift != 0 {
            words.remove(0);
        }
    }
    let mode = mode_in(&words.concat()).ok_or_else(bad)?;
    Ok(((base + shift).rem_euclid(12), mode))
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

/// The chord on scale degree `d` (0-based) of the harmony's mode from `tonic`.
fn chord_on(tonic: i32, hm: &Harmony, d: usize) -> Chord {
    let scale = hm.mode.steps();
    let pc = |i: usize| (tonic + scale[(d + i) % 7]).rem_euclid(12);
    let mut scale_pcs: Vec<i32> = scale.iter().map(|s| (tonic + s).rem_euclid(12)).collect();
    if hm.dominant {
        // The blues: a dominant seventh on every root, the tune in its mixolydian.
        let r = pc(0);
        let tones = vec![r, (r + 4) % 12, (r + 7) % 12, (r + 10) % 12];
        let scale = Mode::Mixolydian.steps().iter().map(|s| (r + s).rem_euclid(12)).collect();
        return Chord { root: r, tones, scale };
    }
    let mut tones = vec![pc(0), pc(2), pc(4)];
    if hm.raised_v && hm.mode.minorish() && d == 4 {
        // The dominant of a minor key: a major third (the raised seventh of the scale).
        let leading = (tonic + 11).rem_euclid(12);
        tones[1] = leading;
        scale_pcs[6] = leading;
    }
    if hm.sevenths {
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
        // Lengths salt has no single sign for are tied from ones it has.
        if !matches!(eighths, 1 | 2 | 3 | 4 | 6 | 8) {
            let take = [8, 6, 4, 3, 2, 1].into_iter().find(|l| *l <= eighths).unwrap_or(1);
            self.note(key, take, pitches);
            self.rest(eighths - take);
            return;
        }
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

#[derive(Clone, Copy, PartialEq, Debug)]
enum Comp {
    Block,
    Arp,
    Power,
}

/// Chords played to a rhythm (Block), broken into eighths (Arp), or as power chords low on a
/// guitar (root, fifth, octave).
fn comp(key: &Key, chords: &[Chord], low: i32, how: Comp, rhythm: Cell, arp: &[usize]) -> String {
    let mut line = Line::new();
    let mut prev: Vec<i32> = Vec::new();
    for chord in chords {
        let v = voice(chord, &prev, low);
        match how {
            Comp::Block | Comp::Power => {
                let notes = if how == Comp::Power {
                    let r = 40 + (chord.root - 40).rem_euclid(12);
                    vec![r, r + 7, r + 12]
                } else {
                    v.clone()
                };
                for &len in rhythm {
                    if len < 0 {
                        line.rest(-len as i32);
                    } else {
                        line.note(key, len as i32, &notes);
                    }
                }
            }
            Comp::Arp => {
                // The root just below the chord.
                let below = (v[0] - chord.root).rem_euclid(12);
                let root = v[0] - if below == 0 { 12 } else { below };
                let mut notes = vec![root];
                notes.extend(v.iter().copied());
                notes.push(v[0] + 12);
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

/// A bass line from a pattern (see [`genres::Bass`]).
fn bass(key: &Key, chords: &[Chord], low: i32, pattern: Bass) -> String {
    let mut line = Line::new();
    for (i, chord) in chords.iter().enumerate() {
        let root = low + (chord.root - low).rem_euclid(12);
        let next = chords.get(i + 1).unwrap_or(&chords[0]);
        let next_root = low + (next.root - low).rem_euclid(12);
        for (n, &(len, what)) in pattern.iter().enumerate() {
            let len = len as i32;
            let p = match what {
                'f' => root + 7,
                'F' => root - 5,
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
            line.note(key, len, &[p.max(low - 5)]);
        }
        line.bar();
    }
    line.text()
}

/// Eight bars of a drum: a groove, and a fill in bars 4 and 8. A pattern of several bars
/// (written with `|`) repeats whole.
fn drum(groove: &str, fill: &str) -> String {
    let bars = groove.split('|').count();
    if bars > 1 {
        return format!("\"{}\"", vec![groove; 8 / bars].join("|"));
    }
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

/// One genre's way of playing the song: its instruments, harmony and patterns. A song has one
/// per genre in its mix.
struct Voice {
    genre: &'static Genre,
    fam: &'static Family,
    harmony: Harmony,
    degrees: Vec<usize>,
    keys: String,
    pad: String,
    lead_focus: String,
    lead_work: String,
    bass: String,
    sting: String,
    comp: Comp,
    swing: f64,
    kit: Option<&'static str>,
    focus_rhythm: Cell,
    work_rhythm: Cell,
    arp_focus: &'static [usize],
    arp_work: &'static [usize],
    focus_bass: Bass,
    work_bass: Bass,
    groove: Groove,
    fx_keys: String,
    fx_pad: String,
    fx_lead: String,
    fx_lead_work: String,
    fx_bass: String,
    fx_hat: String,
}

fn chain(options: &[&str], rng: &mut Rng) -> String {
    let c = *rng.pick(options);
    if c.is_empty() {
        String::new()
    } else {
        format!("{} ", c)
    }
}

/// A progression for eight bars: four chords answered by four more (or the same, often turning
/// round on the fifth), or a whole eight.
fn progression(rng: &mut Rng, hm: &Harmony) -> Vec<usize> {
    let prog = *rng.pick(hm.progs);
    if prog.len() >= 8 {
        return prog[..8].to_vec();
    }
    let second = if rng.chance(0.45) { *rng.pick(hm.progs) } else { prog };
    let mut degrees: Vec<usize> = prog.iter().chain(second.iter()).copied().take(8).collect();
    while degrees.len() < 8 {
        degrees.push(0);
    }
    if second == prog && rng.chance(0.5) && !hm.dominant {
        degrees[7] = 4;
    }
    degrees
}

/// Busier choices for more energy: one from the part of `items` (calm first) that fits.
fn by_energy<'a, T>(rng: &mut Rng, items: &'a [T], energy: f64) -> &'a T {
    let at = ((energy * items.len() as f64) as usize + rng.below(3)).saturating_sub(1).min(items.len() - 1);
    &items[at]
}

fn make_voice(rng: &mut Rng, g: &'static Genre, brief: &Brief, energy: f64, bright: f64) -> Voice {
    let fam = genres::family(g.family);
    let avoid = &brief.avoid;
    let harmonies = g.harmony.unwrap_or(fam.harmony);
    let want_bright = rng.unit() < bright;
    // A mode the brief's key names: the genre's harmony in it, or else one moved into it.
    let mode = brief.key.as_deref().and_then(|k| parse_key(k).ok()).and_then(|k| k.1);
    let in_mode: Vec<Harmony> = harmonies.iter().copied().filter(|h| mode.is_none_or(|m| h.mode == m)).collect();
    let harmonies: &[Harmony] = if in_mode.is_empty() { harmonies } else { &in_mode };
    let fitting: Vec<&Harmony> = harmonies.iter().filter(|h| h.bright == want_bright).collect();
    let mut harmony = if fitting.is_empty() { *rng.pick(harmonies) } else { **rng.pick(&fitting) };
    if let Some(m) = mode.filter(|m| *m != harmony.mode) {
        harmony = Harmony { mode: m, raised_v: harmony.raised_v && m == Mode::Minor, ..harmony };
    }
    let degrees = progression(rng, &harmony);
    let leads = g.leads;
    let keys = choose(rng, &brief.keys, g.keys.unwrap_or(fam.keys), avoid);
    let pad = choose(rng, &brief.pad, g.pads.unwrap_or(fam.pads), avoid);
    let lead_focus = choose(rng, &brief.lead, leads.unwrap_or(fam.leads_focus), avoid);
    let lead_work = if brief.lead.is_some() { lead_focus.clone() } else { choose(rng, &None, leads.unwrap_or(fam.leads_work), avoid) };
    let bass = choose(rng, &brief.bass, g.basses.unwrap_or(fam.basses), avoid);
    let sting = rng.pick(fam.sting).to_string();
    let comp = if power_guitar(&keys) {
        Comp::Power
    } else if g.arp.unwrap_or(fam.arp) || (g.arp.is_none() && plucked(&keys)) {
        Comp::Arp
    } else {
        Comp::Block
    };
    let kit = g.kit.unwrap_or(fam.kit);
    let grooves = g.grooves.unwrap_or(fam.grooves);
    let groove: Groove = if grooves.is_empty() || kit.is_none() { &[] } else { *by_energy(rng, grooves, energy) };
    let comp_work = g.comp_work.unwrap_or(fam.comp_work);
    let work_rhythm = if g.heavy && comp == Comp::Power { &[1, 1, 1, 1, 1, 1, 1, 1][..] } else { *by_energy(rng, comp_work, energy) };
    let fx = g.fx.unwrap_or(fam.fx);
    let fx_keys = if comp == Comp::Power && g.fx.is_none() {
        let drive = if g.heavy || fam.name == "metal" { 0.7 } else { 0.55 };
        format!("drive {} highpass 90 lowpass {} ", drive, if g.heavy { 5500 } else { 6500 })
    } else {
        chain(fx.keys, rng)
    };
    let arps = g.arps.unwrap_or(fam.arps);
    Voice {
        genre: g,
        fam,
        harmony,
        degrees,
        keys,
        pad,
        lead_focus,
        lead_work,
        bass,
        sting,
        comp,
        swing: g.swing.or(fam.swing).unwrap_or(0.5),
        kit,
        focus_rhythm: rng.pick::<Cell>(fam.comp_focus),
        work_rhythm,
        arp_focus: rng.pick::<&[usize]>(arps),
        arp_work: rng.pick::<&[usize]>(arps),
        focus_bass: rng.pick::<Bass>(fam.bass_focus),
        work_bass: by_energy::<Bass>(rng, g.bass_work.unwrap_or(fam.bass_work), energy),
        groove,
        fx_keys,
        fx_pad: chain(fx.pad, rng),
        fx_lead: chain(fx.lead, rng),
        fx_lead_work: chain(fx.lead, rng),
        fx_bass: chain(fx.bass, rng),
        fx_hat: chain(fx.hat, rng),
    }
}

/// Where a composed song's sounds come from on this machine.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalSounds {
    /// The palette the song took from the sound map, or the linked SoundFont's name.
    pub palette: Option<String>,
    /// Instruments (and "drums") the palette plays.
    pub from_palette: Vec<String>,
    /// Instruments the user pinned to a sound in the map.
    pub pinned: Vec<String>,
    /// Instruments other fonts of the map play.
    pub from_others: Vec<String>,
    /// The sounds come from the sound map, not the linked SoundFont.
    pub mapped: bool,
}

impl LocalSounds {
    /// Whether any of the song plays on the user's own fonts.
    pub fn any(&self) -> bool {
        !self.from_palette.is_empty() || !self.pinned.is_empty() || !self.from_others.is_empty()
    }

    /// In words: "KH2 for harp and drums; your pinned sounds for flute; your other fonts
    /// for strings". Empty when none of the song plays on them.
    pub fn describe(&self) -> String {
        let list = |names: &[String]| match names {
            [] => String::new(),
            [one] => one.clone(),
            [rest @ .., last] => format!("{} and {}", rest.join(", "), last),
        };
        let mut parts = Vec::new();
        if !self.from_palette.is_empty() {
            let palette = self.palette.as_deref().unwrap_or("your SoundFont");
            parts.push(format!("{} for {}", palette, list(&self.from_palette)));
        }
        if !self.pinned.is_empty() {
            parts.push(format!("your pinned sounds for {}", list(&self.pinned)));
        }
        if !self.from_others.is_empty() {
            parts.push(format!("your other fonts for {}", list(&self.from_others)));
        }
        parts.join("; ")
    }
}

/// The song on this machine's own sounds: the sound map (`salt-lang setup map`), one
/// palette per song chosen by `seed`, or else the SoundFont linked in setup. A song
/// that uses either plays only on this machine: never put it inside a game.
pub fn on_local_sounds(mut song: Song, seed: u64) -> (Song, LocalSounds) {
    let (source, sounds) = source_on_local_sounds(&song.source, seed);
    song.source = source;
    (song, sounds)
}

/// [`on_local_sounds`] for any song's source whose instruments are named as compose
/// names them.
pub fn source_on_local_sounds(source: &str, seed: u64) -> (String, LocalSounds) {
    if let Some(map) = crate::soundmap::load() {
        let dressed = crate::soundmap::dress(source, &map, seed);
        let palette = dressed.palette.as_deref().map(crate::soundmap::display_name);
        let sounds = LocalSounds {
            palette,
            from_palette: dressed.from_palette,
            pinned: dressed.pinned,
            from_others: dressed.from_others,
            mapped: true,
        };
        return (dressed.source, sounds);
    }
    let Some(font) = crate::setup::soundfont() else { return (source.to_string(), LocalSounds::default()) };
    let Ok(presets) = crate::soundfont::presets(&font) else { return (source.to_string(), LocalSounds::default()) };
    let (source, moved) = fonts::on_soundfont(source, &crate::setup::tilde(&font), &presets);
    let palette = Some(crate::soundmap::stem(&font));
    (source, LocalSounds { palette, from_palette: moved, ..LocalSounds::default() })
}

/// Write a song from a brief; `seed` decides everything the brief leaves open.
pub fn compose(brief: &Brief, seed: u64) -> Song {
    let mut rng = Rng::new(seed);
    let default = genres::genre("lo-fi hip-hop").unwrap_or(&genres::GENRES[0]);
    let mix = brief.style.as_deref().and_then(words::read).unwrap_or_else(|| Mix::single(default));
    let primary = mix.focus;
    let pfam = genres::family(primary.family);
    let clamp = |x: f64, g: &Genre| x.clamp(g.energy.0, g.energy.1);
    let energy = clamp(brief.energy.unwrap_or_else(|| 0.3 + 0.4 * rng.unit()), primary);
    let bright = brief.brightness.unwrap_or_else(|| 0.3 + 0.5 * rng.unit());
    let range = primary.tempo.unwrap_or(pfam.tempo);
    // A tempo asked for may leave the genre's range by a quarter (a song on the way between two
    // genres blends their tempos); one chosen here stays near it.
    let mut notes = Vec::new();
    let tempo = match brief.tempo {
        Some(t) => {
            let (tempo, note) = asked_tempo(t, primary);
            notes.extend(note);
            tempo
        }
        None => (range.0 + ((range.1 - range.0) as f64 * (0.25 + 0.5 * energy)).round() as u32)
            .clamp(range.0.saturating_sub(10).max(40), range.1 + 10),
    };
    let asked = brief.key.as_deref().map(parse_key);
    if let Some(Err(e)) = &asked {
        notes.push(format!("{}: the key is the composer's choice.", e));
    }
    let tonic = match asked {
        Some(Ok((tonic, _))) => tonic,
        _ => *rng.pick(&[0, 2, 3, 5, 7, 8, 9, 10, 4]),
    };
    let key = Key { flats: [1, 3, 5, 8, 10].contains(&tonic) };

    // One voice per genre; moods in the same genre share it (and its progression).
    let order = [mix.focus, mix.work, mix.tension];
    let mut voices: Vec<Voice> = Vec::new();
    let mut of_mood = [0usize; 3];
    for (m, g) in order.iter().enumerate() {
        if let Some(i) = voices.iter().position(|v| v.genre.name == g.name) {
            of_mood[m] = i;
        } else {
            voices.push(make_voice(&mut rng, g, brief, clamp(energy, g), bright));
            of_mood[m] = voices.len() - 1;
        }
    }
    let vf = &voices[of_mood[0]];
    let vw = &voices[of_mood[1]];
    let vt = &voices[of_mood[2]];
    let chords_of = |v: &Voice| -> Vec<Chord> { v.degrees.iter().map(|&d| chord_on(tonic, &v.harmony, d)).collect() };
    let fchords = chords_of(vf);
    let wchords = chords_of(vw);

    // Tension: a minor key on the tonic when the song is already minor, else its relative minor.
    let t_tonic = if vf.harmony.mode.minorish() { tonic } else { (tonic + 9).rem_euclid(12) };
    let minor_harmonies: Vec<&Harmony> =
        vt.genre.harmony.unwrap_or(vt.fam.harmony).iter().filter(|h| h.mode.minorish() && !h.dominant).collect();
    const TENSION: &[&[usize]] = &[
        &[0, 5, 3, 4],
        &[0, 6, 5, 4],
        &[0, 3, 6, 2],
        &[0, 5, 6, 4],
        &[0, 3, 0, 4],
        &[0, 0, 5, 4],
        &[0, 3, 4, 0],
        &[0, 6, 3, 4],
        &[0, 2, 3, 4],
        &[0, 5, 2, 4],
    ];
    let generic = Harmony { mode: Mode::Minor, progs: TENSION, sevenths: false, dominant: false, raised_v: true, bright: false };
    let th =
        if minor_harmonies.is_empty() || rng.chance(0.4) { generic } else { Harmony { sevenths: false, ..**rng.pick(&minor_harmonies) } };
    let tdeg = progression(&mut rng, &th);
    let tchords: Vec<Chord> = tdeg.iter().map(|&d| chord_on(t_tonic, &th, d)).collect();

    // ---- registers ----
    let lead_low = 64 + (bright * 5.0) as i32;
    let lead_high = lead_low + 17;
    let keys_low = |v: &Voice| if v.comp == Comp::Arp { 55 } else { 52 };
    let bass_low = |inst: &str| if ["celli", "cello", "contrabass"].contains(&inst) { 38 } else { 31 };

    let title = brief.title.clone().unwrap_or_else(|| {
        let a = rng.pick(&["Quiet", "Late", "Slow", "Paper", "Glass", "Warm", "Blue", "Small", "Open", "Long", "Bright", "Far"]);
        let b = rng
            .pick(&["Commit", "Window", "Branch", "Compiler", "Lantern", "Harbour", "Loop", "Garden", "Signal", "Draft", "Bridge", "Tide"]);
        format!("{} {}", a, b)
    });
    let style = mix.name();
    let mode_name = vf.harmony.mode.name();
    let summary = format!(
        "{} {}, {} bpm, {} and {}",
        key.pc_name(tonic).replace('b', "♭").replace('#', "♯"),
        mode_name,
        tempo,
        vf.keys,
        vf.lead_focus
    );

    // ---- the head: tempo, key, instruments, patches ----
    let mut s = String::new();
    s.push_str("@salt 1\n");
    s.push_str(&format!("// {} ({}): written by salt's composer. {}.\n", title, style, summary));
    s.push_str("// Sections are moods: focus (calm), work (a groove), tension (minor); done is a stinger.\n\n");
    let reverb = vf.genre.reverb.unwrap_or(vf.fam.reverb);
    s.push_str(&format!("bpm {}\ntime_signature 4/4\nkey {} {}\nreverb {}\nhumanize 0.3\n", tempo, key.pc_name(tonic), mode_name, reverb));
    if vf.swing != 0.5 {
        s.push_str(&format!("swing {}\n", vf.swing));
    }
    s.push('\n');
    let mut used: Vec<String> = Vec::new();
    let mut use_inst = |name: &str| {
        if !used.iter().any(|u| u == name) {
            used.push(name.to_string());
        }
    };
    for v in &voices {
        for inst in [&v.keys, &v.pad, &v.lead_focus, &v.lead_work, &v.bass, &v.sting] {
            use_inst(inst);
        }
    }
    let lifts = |v: &Voice| v.fam.lift == "strings";
    if lifts(vw) {
        use_inst("strings");
    }
    use_inst("strings");
    use_inst("faststrings");
    use_inst("timpani");
    use_inst(vt.fam.tension_lead);
    use_inst(vt.fam.tension_ost);
    if vf.fam.name == "classical" {
        use_inst("faststrings");
    }
    for inst in &used {
        if patch_body(inst).is_none() {
            if let Some(decl) = declaration(inst) {
                s.push_str(&format!("instrument {:<11} = {}\n", inst, decl));
            }
        }
    }
    // One kit for the song: the work mood's, else another mood's.
    let kit = vw.kit.or(vf.kit).or(vt.kit);
    if let Some(kit) = kit {
        s.push_str(&format!("drumkit \"{}#{}\"\n", MSG, kit));
    }
    for inst in &used {
        if let Some(body) = patch_body(inst) {
            s.push_str(&format!("\npatch {}\n{}end_patch\n", inst, body));
        }
    }
    s.push('\n');
    // Metal's double kicks and crashes fill more of the bar: a little under other rock.
    let dense = [vf, vw, vt].iter().any(|v| v.genre.heavy && v.kit.is_some());
    let dv = kit.map(kit_level).unwrap_or(1.0) * if dense { 0.75 } else { 1.0 };
    let dvol = |v: &Voice| if v.kit.is_some() && dv != 1.0 { format!("volume {:.2} ", dv) } else { String::new() };
    let is_hat = |d: &str| ["hihat", "shaker", "open_hat", "ride", "tambourine"].contains(&d);
    // What a section says when its genre differs from the song's head.
    let local = |v: &Voice, s: &mut String| {
        if v.harmony.mode != vf.harmony.mode {
            s.push_str(&format!("  key {} {}\n", key.pc_name(tonic), v.harmony.mode.name()));
        }
        if v.swing != vf.swing {
            s.push_str(&format!("  swing {}\n", v.swing));
        }
    };
    // Power chords are dense: a little under other chords.
    let keys_vol = |inst: &str| (if power_guitar(inst) { 0.3 } else { 0.35 } * gain(inst)).min(1.8);
    // Broken chords run on: a little under block chords.
    let kv = |v: &Voice| keys_vol(&v.keys) * if v.comp == Comp::Arp { 0.8 } else { 1.0 };
    let pad_vol = |inst: &str| 0.3 * pad_gain(inst);
    let lead_vol = |inst: &str| (0.9 * gain(inst)).min(2.0);
    // Past the top of `volume`, a quiet lead plays a step louder instead.
    let lead_dyn = |inst: &str, soft: &'static str, loud: &'static str| if gain(inst) > 2.0 { loud } else { soft };
    let bass_vol = |inst: &str| (0.8 * gain(inst)).min(2.0);

    // ---- focus ----
    s.push_str("section focus\n");
    local(vf, &mut s);
    let focus_cell = if vf.comp == Comp::Power { *rng.pick(vf.fam.comp_focus) } else { vf.focus_rhythm };
    s.push_str(&format!(
        "  {} {}volume {:.2} p {}\n",
        vf.keys,
        vf.fx_keys,
        kv(vf),
        comp(&key, &fchords, keys_low(vf), vf.comp, focus_cell, vf.arp_focus)
    ));
    s.push_str(&format!("  {} {}volume {:.2} pp {}\n", vf.pad, vf.fx_pad, pad_vol(&vf.pad), pad(&key, &fchords, 62)));
    s.push_str(&format!(
        "  {} layer 1 {}volume {:.2} {} {}\n",
        vf.lead_focus,
        vf.fx_lead,
        lead_vol(&vf.lead_focus),
        lead_dyn(&vf.lead_focus, "mp", "mf"),
        tune(&mut rng, &key, &fchords, FOCUS_CALLS, FOCUS_ANSWERS, lead_low, lead_high)
    ));
    s.push_str(&format!(
        "  {} layer 2 {}volume {:.2} p {}\n",
        vf.bass,
        vf.fx_bass,
        0.6 * bass_vol(&vf.bass),
        bass(&key, &fchords, bass_low(&vf.bass), vf.focus_bass)
    ));
    if vf.kit.is_some() {
        let fg = vf.genre.focus_groove.unwrap_or(vf.fam.focus_groove);
        for (d, pattern, fill) in fg {
            let hat = if is_hat(d) { vf.fx_hat.as_str() } else { "" };
            s.push_str(&format!("  {} layer 2 {}{}{}\n", d, hat, dvol(vf), drum(pattern, fill)));
        }
    }
    if vf.fam.name == "classical" && vf.kit.is_none() {
        s.push_str(&format!("  faststrings layer 2 volume 0.35 p {}\n", comp(&key, &fchords, 60, Comp::Arp, &[], vf.arp_work)));
    }
    s.push_str("end_section\n\n");

    // ---- work ----
    s.push_str("section work\n");
    local(vw, &mut s);
    s.push_str(&format!(
        "  {} {}volume {:.2} mp {}\n",
        vw.keys,
        vw.fx_keys,
        kv(vw),
        comp(&key, &wchords, keys_low(vw), vw.comp, vw.work_rhythm, vw.arp_work)
    ));
    s.push_str(&format!(
        "  {} {}volume {:.2} mp {}\n",
        vw.bass,
        vw.fx_bass,
        bass_vol(&vw.bass),
        bass(&key, &wchords, bass_low(&vw.bass), vw.work_bass)
    ));
    if vw.kit.is_some() {
        for (d, pattern, fill) in vw.groove {
            // A crash keeps its pattern: no ghost notes or fills.
            let line = if *d == "crash" { drum(&[*pattern; 2].join("|"), "") } else { drum(pattern, fill) };
            let hat = if is_hat(d) { vw.fx_hat.as_str() } else { "" };
            s.push_str(&format!("  {} layer 1 {}{}{}\n", d, hat, dvol(vw), line));
        }
    }
    if vw.groove.is_empty() || ["classical", "electronic"].contains(&vw.fam.name) && vw.kit.is_none() {
        s.push_str(&format!("  faststrings layer 1 volume 0.4 p {}\n", comp(&key, &wchords, 60, Comp::Arp, &[], vw.arp_focus)));
    }
    s.push_str(&format!(
        "  {} layer 2 {}volume {:.2} {} {}\n",
        vw.lead_work,
        vw.fx_lead_work,
        lead_vol(&vw.lead_work) * 0.8,
        lead_dyn(&vw.lead_work, "mf", "f"),
        tune(&mut rng, &key, &wchords, WORK_CALLS, WORK_ANSWERS, lead_low, lead_high)
    ));
    if lifts(vw) {
        s.push_str(&format!("  strings layer 3 volume 0.4 pp {}\n", pad(&key, &wchords, 62)));
    } else {
        s.push_str(&format!("  {} layer 3 {}volume {:.2} p {}\n", vw.pad, vw.fx_pad, pad_vol(&vw.pad), pad(&key, &wchords, 67)));
    }
    s.push_str("end_section\n\n");

    // ---- tension, in a minor key ----
    s.push_str("section tension\n");
    s.push_str(&format!("  key {} {}\n", key.pc_name(t_tonic), th.mode.name()));
    if vt.swing != vf.swing {
        s.push_str(&format!("  swing {}\n", vt.swing));
    }
    let ost: Bass = rng.pick::<Bass>(&[
        &[(1, 'r'), (1, 'r'), (1, 'o'), (1, 'r'), (1, 'f'), (1, 'r'), (1, 'o'), (1, 'r')][..],
        &[(1, 'r'), (1, 'o'), (1, 'r'), (1, 'o'), (1, 'r'), (1, 'o'), (1, 'f'), (1, 'o')],
        &[(1, 'r'), (1, 'r'), (1, 'f'), (1, 'r'), (1, 'r'), (1, 'r'), (1, 'o'), (1, 'f')],
    ]);
    if vt.fam.tension_ost == "pulse" {
        s.push_str(&format!("  pulse volume 0.6 mp {}\n", bass(&key, &tchords, 31, ost)));
    } else {
        s.push_str(&format!("  celli volume 0.6 release 0.1 mp {}\n", bass(&key, &tchords, 38, ost)));
    }
    s.push_str(&format!("  strings volume 0.4 pp {}\n", pad(&key, &tchords, 52)));
    let tdrums = if vt.kit.is_some() { dv } else { 0.0 };
    if vt.kit.is_some() {
        for (i, (d, pattern, fill)) in vt.fam.tension_groove.iter().enumerate() {
            let layer = if i == 0 { String::new() } else { "layer 2 ".to_string() };
            s.push_str(&format!("  {} {}volume {:.2} {}\n", d, layer, 0.6 * tdrums, drum(pattern, fill)));
        }
    }
    s.push_str(&format!(
        "  faststrings layer 1 volume 0.35 p {}\n",
        comp(&key, &tchords, 55, Comp::Arp, &[], rng.pick::<&[usize]>(genres_arps()))
    ));
    let mut timp = Line::new();
    for c in &tchords {
        timp.note(&key, 8, &[40 + (c.root - 40).rem_euclid(12)]);
        timp.bar();
    }
    s.push_str(&format!("  timpani layer 2 volume 0.45 mf {}\n", timp.text()));
    let tl = vt.fam.tension_lead;
    s.push_str(&format!(
        "  {} layer 3 volume {:.2} {} {}\n",
        tl,
        gain(tl).min(2.0),
        lead_dyn(tl, "mp", "mf"),
        tune(&mut rng, &key, &tchords, CALL_CELLS, CALL_ANSWERS, lead_low, lead_high)
    ));
    s.push_str("end_section\n\n");

    // ---- done: the tonic chord, arpeggiated up, on top of whatever plays ----
    let home = Harmony { sevenths: false, dominant: false, ..vf.harmony };
    let triad = chord_on(tonic, &home, 0);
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
    let low_chord = voice(&triad, &[], 55);
    if vf.comp == Comp::Power {
        sting_chord.note(&key, 4, &[low_chord[0] - 12, low_chord[0] - 5, low_chord[0]]);
    } else {
        sting_chord.note(&key, 4, &low_chord);
    }
    sting_chord.bar();
    sting_chord.rest(8);
    s.push_str("section done\n");
    s.push_str(&format!("  {} mf {}\n", vf.sting, sting.text()));
    s.push_str(&format!("  {} {}volume {:.2} p {}\n", vf.keys, vf.fx_keys, keys_vol(&vf.keys) * 1.1, sting_chord.text()));
    s.push_str("end_section\n\nplay focus, work, tension\n");

    let fingerprint = format!(
        "{}|{}|{}|{:?}|{:?}|{:?}|{}",
        style,
        tonic,
        tempo,
        tdeg,
        th.mode,
        vf.focus_rhythm,
        voices
            .iter()
            .map(|v| format!(
                "{:?}{:?}{}{}{}{}{}{:?}{:?}{:?}{:?}",
                v.degrees,
                v.harmony.mode,
                v.keys,
                v.pad,
                v.lead_focus,
                v.lead_work,
                v.bass,
                v.work_rhythm,
                v.focus_bass,
                v.work_bass,
                v.groove
            ))
            .collect::<Vec<_>>()
            .join("/")
    );
    let mut instruments: Vec<String> = Vec::new();
    for v in &voices {
        for inst in [&v.keys, &v.pad, &v.lead_focus, &v.lead_work, &v.bass] {
            if !instruments.contains(inst) {
                instruments.push(inst.clone());
            }
        }
    }
    Song {
        source: s,
        fingerprint,
        title,
        style,
        family: primary.family.to_string(),
        genres: [mix.focus.name.to_string(), mix.work.name.to_string(), mix.tension.name.to_string()],
        summary,
        energy,
        brightness: bright,
        instruments,
        tempo,
        tonic: key.pc_name(tonic).to_string(),
        lead: vf.lead_focus.clone(),
        pad: vf.pad.clone(),
        notes,
    }
}

fn genres_arps() -> &'static [&'static [usize]] {
    &[&[0, 1, 2, 3, 2, 1, 2, 3], &[0, 2, 1, 3, 1, 2, 1, 3], &[0, 1, 2, 1, 3, 1, 2, 1], &[0, 3, 2, 1, 2, 3, 2, 1]]
}

/// A brief for a song unlike `last`: the opposite feel, other instruments, and a genre from
/// another family unless `keep_style` (the listener asked for this one).
pub fn contrast(last: &Song, keep_style: bool, seed: u64) -> Brief {
    let mut rng = Rng::new(seed);
    let away = |x: f64, rng: &mut Rng| if x < 0.5 { 0.6 + 0.35 * rng.unit() } else { 0.05 + 0.3 * rng.unit() };
    let style = if keep_style {
        last.style.clone()
    } else {
        let others: Vec<&'static Genre> = genres::GENRES.iter().filter(|g| g.family != last.family).collect();
        rng.pick(&others).name.to_string()
    };
    Brief {
        style: Some(style),
        energy: Some(away(last.energy, &mut rng)),
        brightness: Some(away(last.brightness, &mut rng)),
        avoid: last.instruments.clone(),
        hold: keep_style,
        ..Brief::default()
    }
}

/// The next variation of a song: a little more or less energy and brightness, and now and
/// then a step to a neighbouring genre (bossa nova to cool jazz, house to deep house), unless
/// the brief holds its style. A long run of variations wanders slowly between genres.
pub fn drift(brief: &Brief, last: &Song, seed: u64) -> Brief {
    let mut rng = Rng::new(seed);
    let nudge = |x: f64, rng: &mut Rng| (x + (rng.unit() - 0.5) * 0.24).clamp(0.05, 0.95);
    // The key and tempo the brief asked for stay (None: each song picks its own).
    let mut next = Brief {
        title: None,
        energy: Some(nudge(last.energy, &mut rng)),
        brightness: Some(nudge(last.brightness, &mut rng)),
        avoid: Vec::new(),
        ..brief.clone()
    };
    if next.style.is_none() {
        next.style = Some(last.style.clone());
    }
    if !brief.hold && rng.chance(0.3) {
        let here = genres::genre(&last.genres[0]).or_else(|| find_genre(&last.style));
        if let Some(g) = here {
            let near = genres::neighbours(g);
            if !near.is_empty() {
                next.style = Some(rng.pick(&near).name.to_string());
                // The new genre plays its own instruments.
                next.keys = None;
                next.pad = None;
                next.lead = None;
                next.bass = None;
            }
        }
    }
    next
}

/// Whether moving from `last` to a song in `target` is a change of style that should morph
/// ([`transition`]): the genre `mood` will hear is neither the one playing nor next to it.
pub fn is_far(last: &Song, target: &Brief, mood: usize) -> bool {
    let Some(from) = genres::genre(&last.genres[mood.min(2)]).or_else(|| find_genre(&last.style)) else {
        return false;
    };
    let Some(mix) = target.style.as_deref().and_then(words::read) else {
        return false;
    };
    let to = [mix.focus, mix.work, mix.tension][mood.min(2)];
    to.name != from.name && !genres::neighbours(from).iter().any(|n| n.name == to.name)
}

/// The songs on the way from `last` to a song in the `target` brief, so a change of style
/// morphs instead of cutting: celtic, then folk, then classic rock, then heavy metal. The
/// genres come from the way between the two in the genre graph (families in order, plus each
/// genre's `near`) that goes by genres whose tempo and energy lie between the two ends, at most
/// `most` songs between; when the two are neighbours, one song in the new genre that still has
/// the last one's pad. Each step moves tempo, energy, brightness and key (along the circle of
/// fifths) part of the way, never back and never past what its genre plays, and the first ones
/// keep the last song's lead and pad. The last brief is the target itself, at the energy the
/// way was heading for and in the last key when it names neither. `mood` (0 focus, 1 work,
/// 2 tension) picks which of a mix's genres the path leads to: the one that will be heard.
/// Empty when the target's genre is the one already playing.
pub fn transition(last: &Song, target: &Brief, mood: usize, most: usize) -> Vec<Brief> {
    let mood = mood.min(2);
    let Some(from) = genres::genre(&last.genres[mood]).or_else(|| find_genre(&last.style)) else {
        return Vec::new();
    };
    let Some(mix) = target.style.as_deref().and_then(words::read) else {
        return Vec::new();
    };
    let to = [mix.focus, mix.work, mix.tension][mood];
    if from.name == to.name || most == 0 {
        return Vec::new();
    }
    let fam = genres::family(to.family);
    let range = to.tempo.unwrap_or(fam.tempo);
    let energy = target.energy.unwrap_or((to.energy.0 + to.energy.1) / 2.0).clamp(to.energy.0, to.energy.1);
    let tempo = target.tempo.unwrap_or(range.0 + ((range.1 - range.0) as f64 * (0.25 + 0.5 * energy)).round() as u32) as f64;
    let bright = target.brightness.unwrap_or(0.5);
    // The way goes by genres that can play a tempo and an energy between the two ends.
    let (t0, t1) = (last.tempo as f64, tempo);
    let (e0, e1) = (last.energy, energy);
    let gap = |low: f64, high: f64, a: f64, b: f64| (low - a.max(b)).max(a.min(b) - high).max(0.0);
    let misfit = |g: &Genre| {
        let r = g.tempo.unwrap_or(genres::family(g.family).tempo);
        gap(r.0 as f64, r.1 as f64, t0, t1) / 5.0 + gap(g.energy.0, g.energy.1, e0, e1) / 0.05
    };
    let between = genres::path_by(from, to, misfit);
    let mut via: Vec<&'static Genre> = if between.len() > most {
        // Evenly spaced along the way, keeping the genres next to both ends.
        let last = between.len() - 1;
        if most == 1 {
            vec![between[last / 2]]
        } else {
            (0..most).map(|k| between[(k * last + (most - 1) / 2) / (most - 1)]).collect()
        }
    } else {
        between
    };
    via.dedup_by(|a, b| a.name == b.name);
    match via.len() {
        // Neighbours: one song in the new genre, halfway there.
        0 => via = vec![to],
        1 if most >= 2 => via.push(to),
        _ => {}
    }
    // Tonics by fifths: C=0, G=1, D=2 ... F=11; the way round that is shorter.
    let fifths = |pc: i32| (pc * 7).rem_euclid(12);
    let start = parse_tonic(&last.tonic).map(fifths).unwrap_or(0);
    let end = target.key.as_deref().and_then(parse_tonic).map(fifths).unwrap_or(start);
    let turn = (end - start + 6).rem_euclid(12) - 6;
    let names = ["C", "G", "D", "A", "E", "B", "F#", "Db", "Ab", "Eb", "Bb", "F"];
    let n = via.len();
    let rising_tempo = t1 >= t0;
    let rising_energy = e1 >= e0;
    let (mut prev_tempo, mut prev_energy) = (t0.round() as u32, e0);
    // Songs whose genre cannot go on the way (it would turn the tempo back, or leap in energy)
    // are left out, unless none would be left.
    let mut out: Vec<Brief> = Vec::new();
    let mut all: Vec<Brief> = Vec::new();
    for (i, g) in via.iter().enumerate() {
        let t = (i + 1) as f64 / (n + 1) as f64;
        let lerp = |a: f64, b: f64| a + (b - a) * t;
        let pos = (start + (turn as f64 * t).round() as i32).rem_euclid(12);
        let late = t >= 0.6;
        // What this genre can play (see `asked_tempo`), and no step back on the way.
        let r = g.tempo.unwrap_or(genres::family(g.family).tempo);
        let (low, high) = ((r.0 * 3 / 4).max(40), r.1 * 5 / 4);
        let mut step_tempo = (lerp(t0, t1).round() as u32).clamp(low, high);
        step_tempo = if rising_tempo { step_tempo.max(prev_tempo.min(high)) } else { step_tempo.min(prev_tempo.max(low)) };
        let mut step_energy = lerp(e0, e1).clamp(g.energy.0, g.energy.1);
        step_energy =
            if rising_energy { step_energy.max(prev_energy.min(g.energy.1)) } else { step_energy.min(prev_energy.max(g.energy.0)) };
        let back = if rising_tempo { step_tempo + 8 < prev_tempo } else { step_tempo > prev_tempo + 8 };
        let fits = !back && (step_energy - prev_energy).abs() <= 0.2;
        let brief = Brief {
            title: None,
            style: Some(g.name.to_string()),
            key: Some(names[pos as usize].to_string()),
            tempo: Some(step_tempo),
            energy: Some(step_energy),
            brightness: Some(lerp(last.brightness, bright)),
            keys: if late { target.keys.clone() } else { None },
            pad: if t < 0.6 { Some(last.pad.clone()) } else { target.pad.clone() },
            lead: if t < 0.4 {
                Some(last.lead.clone())
            } else if late {
                target.lead.clone()
            } else {
                None
            },
            bass: if late { target.bass.clone() } else { None },
            avoid: Vec::new(),
            hold: target.hold,
        };
        all.push(brief.clone());
        if fits {
            prev_tempo = step_tempo;
            prev_energy = step_energy;
            out.push(brief);
        }
    }
    if out.is_empty() {
        out = all;
    }
    let mut last_brief = target.clone();
    if last_brief.key.is_none() {
        last_brief.key = Some(names[end as usize].to_string());
    }
    if last_brief.energy.is_none() {
        last_brief.energy = Some(energy);
    }
    out.push(last_brief);
    out
}

#[cfg(test)]
mod tests;
