//! Standard MIDI files (`.mid`): a song written out as one, and one read in as a salt
//! song to edit.
//!
//! [`to_midi`] writes the song as it is written, not as it is humanized: one track per
//! instrument line, in the order the lines first play, with a General MIDI program
//! guessed from the instrument, the line's `volume` as controller 7 and its `pan` as
//! controller 10; the drums on channel 10 with the General MIDI kit's keys; and each
//! section's tempo, time signature, key and name. Swing is played into the note times,
//! and a slide to a new pitch becomes a new note where it arrives.
//!
//! [`to_salt`] reads format 0 and 1 files. Each track's notes, channel by channel, go
//! on a sixteenth-note grid and become instrument lines of note names, chords and
//! dynamics, with the General MIDI sound of their program (from MuseScore_General, with
//! a built-in fallback). Channel 10 becomes drum patterns. The song is cut into sections
//! of 8 bars, and wherever the tempo or meter changes; a section that repeats is
//! written once and played again.

use crate::music::MusicEngine;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Write as _;

/// Ticks per quarter note in the files salt writes.
const PPQ: u16 = 480;

/// The General MIDI sounds, as salt names them.
const GM: [&str; 128] = [
    "grand_piano",
    "bright_piano",
    "electric_grand",
    "honky_tonk",
    "electric_piano",
    "electric_piano_2",
    "harpsichord",
    "clavinet",
    "celesta",
    "glockenspiel",
    "music_box",
    "vibraphone",
    "marimba",
    "xylophone",
    "tubular_bells",
    "dulcimer",
    "drawbar_organ",
    "percussive_organ",
    "rock_organ",
    "church_organ",
    "reed_organ",
    "accordion",
    "harmonica",
    "bandoneon",
    "nylon_guitar",
    "steel_guitar",
    "jazz_guitar",
    "clean_guitar",
    "muted_guitar",
    "overdriven_guitar",
    "distortion_guitar",
    "guitar_harmonics",
    "acoustic_bass",
    "finger_bass",
    "pick_bass",
    "fretless_bass",
    "slap_bass",
    "slap_bass_2",
    "synth_bass",
    "synth_bass_2",
    "violin",
    "viola",
    "cello",
    "contrabass",
    "tremolo_strings",
    "pizzicato",
    "harp",
    "timpani",
    "strings",
    "slow_strings",
    "synth_strings",
    "synth_strings_2",
    "choir",
    "voice_oohs",
    "synth_voice",
    "orchestra_hit",
    "trumpet",
    "trombone",
    "tuba",
    "muted_trumpet",
    "french_horn",
    "brass",
    "synth_brass",
    "synth_brass_2",
    "soprano_sax",
    "alto_sax",
    "tenor_sax",
    "baritone_sax",
    "oboe",
    "english_horn",
    "bassoon",
    "clarinet",
    "piccolo",
    "flute",
    "recorder",
    "pan_flute",
    "blown_bottle",
    "shakuhachi",
    "whistle",
    "ocarina",
    "square_lead",
    "saw_lead",
    "calliope_lead",
    "chiff_lead",
    "charang_lead",
    "voice_lead",
    "fifths_lead",
    "bass_lead",
    "new_age_pad",
    "warm_pad",
    "polysynth_pad",
    "choir_pad",
    "bowed_pad",
    "metallic_pad",
    "halo_pad",
    "sweep_pad",
    "rain_fx",
    "soundtrack_fx",
    "crystal_fx",
    "atmosphere_fx",
    "brightness_fx",
    "goblins_fx",
    "echoes_fx",
    "scifi_fx",
    "sitar",
    "banjo",
    "shamisen",
    "koto",
    "kalimba",
    "bagpipe",
    "fiddle",
    "shanai",
    "tinkle_bell",
    "agogo",
    "steel_drums",
    "woodblock",
    "taiko",
    "melodic_tom",
    "synth_drum",
    "reverse_cymbal",
    "fret_noise",
    "breath_noise",
    "seashore",
    "bird_tweet",
    "telephone",
    "helicopter",
    "applause",
    "gunshot",
];

/// The built-in sound that stands in for a General MIDI program.
fn fallback(program: u8) -> &'static str {
    match program {
        0..=3 => "piano",
        4 | 5 => "epiano",
        6 | 7 => "harpsichord",
        8..=10 => "celesta",
        11 => "vibes",
        12 | 13 => "marimba",
        14 | 15 => "bell",
        16..=23 => "organ",
        24..=28 | 31 => "guitar",
        29 | 30 => "overdrive",
        32 => "upright",
        33..=39 => "bass",
        40..=44 | 48..=51 => "strings",
        45 => "pluck",
        46 => "harp",
        47 => "bass",
        52..=54 => "choir",
        55..=63 => "brass",
        64..=67 => "sax",
        68..=79 | 109..=111 => "flute",
        80 => "square",
        81 => "saw",
        82..=87 => "lead",
        104..=108 => "pluck",
        112..=119 => "marimba",
        _ => "pad",
    }
}

/// Words in an instrument's name and the General MIDI program they mean, most specific first.
const PROGRAM_WORDS: [(&str, u8); 74] = [
    ("music box", 10),
    ("musicbox", 10),
    ("upright piano", 0),
    ("uprightpiano", 0),
    ("grand piano", 0),
    ("electric piano", 4),
    ("rhodes", 4),
    ("tine", 4),
    ("epiano", 4),
    ("harpsichord", 6),
    ("clav", 7),
    ("pan flute", 75),
    ("panflute", 75),
    ("english horn", 69),
    ("french horn", 60),
    ("horns", 60),
    ("horn", 60),
    ("synth bass", 38),
    ("synthbass", 38),
    ("808", 38),
    ("fingered bass", 33),
    ("finger", 33),
    ("fretless", 35),
    ("acoustic bass", 32),
    ("upright", 32),
    ("contrabass", 43),
    ("double bass", 43),
    ("pizz", 45),
    ("strings slow", 49),
    ("slow strings", 49),
    ("celli", 42),
    ("cello", 42),
    ("viola", 41),
    ("violin", 40),
    ("fiddle", 110),
    ("string", 48),
    ("choir", 52),
    ("voice", 53),
    ("trumpet", 56),
    ("trombone", 57),
    ("tuba", 58),
    ("brass", 61),
    ("sax", 65),
    ("oboe", 68),
    ("bassoon", 70),
    ("clarinet", 71),
    ("piccolo", 72),
    ("flute", 73),
    ("recorder", 74),
    ("ocarina", 79),
    ("celesta", 8),
    ("celeste", 8),
    ("glock", 9),
    ("vibra", 11),
    ("vibes", 11),
    ("marimba", 12),
    ("xylo", 13),
    ("bell", 14),
    ("accordion", 21),
    ("organ", 16),
    ("nylon", 24),
    ("classical", 24),
    ("steel", 25),
    ("overdrive", 29),
    ("distortion", 30),
    ("guitar", 27),
    ("bass", 33),
    ("harp", 46),
    ("timpani", 47),
    ("square", 80),
    ("saw", 81),
    ("lead", 81),
    ("pad", 89),
    ("piano", 0),
];

/// The General MIDI program for a built-in sound.
fn wave_program(wave: crate::music::Wave) -> u8 {
    use crate::music::Wave::*;
    match wave {
        Piano => 0,
        EPiano => 4,
        Harpsichord => 6,
        Celesta => 8,
        Bell => 14,
        Vibes => 11,
        Marimba => 12,
        Organ => 16,
        Guitar => 27,
        Overdrive => 29,
        Upright => 32,
        Bass => 33,
        Sub | Bass808 => 38,
        Strings => 48,
        Pluck => 45,
        Harp => 46,
        Choir => 52,
        Brass => 61,
        Sax => 65,
        Flute => 73,
        Square | Sine | Triangle => 80,
        Saw | Lead => 81,
        Pad => 89,
    }
}

/// The General MIDI program a line's instrument sounds most like: by its sample's name,
/// then the line's name, then its built-in sound.
fn program_of(note: &crate::music::NoteEvent, label: &str) -> u8 {
    let sample = note.sampler.as_ref().and_then(|s| s.0.source.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    let label = label.replace('_', " ").to_lowercase();
    for haystack in sample.iter().chain(std::iter::once(&label)) {
        if let Some((_, program)) = PROGRAM_WORDS.iter().find(|(word, _)| haystack.contains(word)) {
            return *program;
        }
    }
    wave_program(note.wave)
}

/// The General MIDI drum key of each of salt's drums.
const DRUM_KEYS: [(&str, u8); 15] = [
    ("kick", 36),
    ("rim", 37),
    ("snare", 38),
    ("clap", 39),
    ("hihat", 42),
    ("open_hat", 46),
    ("tom_low", 43),
    ("tom_mid", 47),
    ("tom_high", 48),
    ("crash", 49),
    ("ride", 51),
    ("ride_bell", 53),
    ("tambourine", 54),
    ("cowbell", 56),
    ("shaker", 70),
];

/// The salt drum a General MIDI drum key plays.
fn drum_of(key: u8) -> Option<&'static str> {
    Some(match key {
        35 | 36 => "kick",
        37 => "rim",
        38 | 40 => "snare",
        39 => "clap",
        42 | 44 => "hihat",
        46 => "open_hat",
        41 | 43 => "tom_low",
        45 | 47 => "tom_mid",
        48 | 50 => "tom_high",
        49 | 52 | 55 | 57 => "crash",
        51 | 59 => "ride",
        53 => "ride_bell",
        54 => "tambourine",
        56 => "cowbell",
        69 | 70 | 82 => "shaker",
        _ => return None,
    })
}

// ---- the file format ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    On {
        channel: u8,
        key: u8,
        velocity: u8,
    },
    Off {
        channel: u8,
        key: u8,
    },
    Program {
        channel: u8,
        program: u8,
    },
    Control {
        channel: u8,
        control: u8,
        value: u8,
    },
    /// Microseconds per quarter note.
    Tempo(u32),
    /// Numerator and denominator (4/4 is (4, 4)).
    Meter(u8, u8),
    /// Sharps (+) or flats (-), and minor.
    Key(i8, bool),
    Name(String),
    /// A pitch bend away from the middle.
    Bend {
        channel: u8,
    },
}

#[derive(Debug, Clone)]
struct Event {
    tick: u64,
    kind: Kind,
}

struct File {
    /// Ticks per quarter note.
    division: u16,
    tracks: Vec<Vec<Event>>,
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// A variable-length number and how many bytes it took.
fn varlen(data: &[u8]) -> Result<(u32, usize), String> {
    let mut value = 0u32;
    for (i, &b) in data.iter().take(4).enumerate() {
        value = (value << 7) | (b & 0x7F) as u32;
        if b & 0x80 == 0 {
            return Ok((value, i + 1));
        }
    }
    Err("The MIDI file is damaged (a length runs past its end)".into())
}

fn write_varlen(out: &mut Vec<u8>, mut value: u32) {
    let mut bytes = vec![(value & 0x7F) as u8];
    value >>= 7;
    while value > 0 {
        bytes.push((value & 0x7F) as u8 | 0x80);
        value >>= 7;
    }
    out.extend(bytes.iter().rev());
}

fn read(bytes: &[u8]) -> Result<File, String> {
    if bytes.len() < 14 || &bytes[0..4] != b"MThd" {
        return Err("This is not a MIDI file (it does not start with MThd)".into());
    }
    let header = be32(&bytes[4..8]) as usize;
    let format = be16(&bytes[8..10]);
    let count = be16(&bytes[10..12]) as usize;
    let division = be16(&bytes[12..14]);
    if format > 1 {
        return Err("This is a format 2 MIDI file (separate patterns), which salt cannot read: save it as format 1".into());
    }
    if division & 0x8000 != 0 || division == 0 {
        return Err("This MIDI file counts time in SMPTE frames, not beats: save it with ticks per quarter note".into());
    }
    let mut at = 8 + header;
    let mut tracks = Vec::new();
    while at + 8 <= bytes.len() && tracks.len() < count {
        let length = be32(&bytes[at + 4..at + 8]) as usize;
        let start = at + 8;
        let end = start.saturating_add(length).min(bytes.len());
        if &bytes[at..at + 4] == b"MTrk" {
            if tracks.len() == MAX_TRACKS {
                return Err(format!("The MIDI file has more than {} tracks, more than salt reads", MAX_TRACKS));
            }
            tracks.push(read_track(&bytes[start..end])?);
        }
        at = start.saturating_add(length);
    }
    if tracks.is_empty() {
        return Err("The MIDI file has no tracks".into());
    }
    Ok(File { division, tracks })
}

fn read_track(data: &[u8]) -> Result<Vec<Event>, String> {
    let damaged = || "The MIDI file is damaged (a track ends in the middle of an event)".to_string();
    let mut events = Vec::new();
    let (mut i, mut tick, mut running) = (0usize, 0u64, 0u8);
    while i < data.len() {
        let (delta, n) = varlen(&data[i..])?;
        i += n;
        tick += delta as u64;
        let Some(&first) = data.get(i) else { break };
        let status = if first >= 0x80 {
            i += 1;
            first
        } else if running >= 0x80 {
            running
        } else {
            return Err(damaged());
        };
        let kind = match status {
            0xFF => {
                let kind = *data.get(i).ok_or_else(damaged)?;
                let (length, n) = varlen(data.get(i + 1..).ok_or_else(damaged)?)?;
                let body = data.get(i + 1 + n..i + 1 + n + length as usize).ok_or_else(damaged)?;
                i += 1 + n + length as usize;
                match kind {
                    0x2F => break,
                    0x51 if body.len() >= 3 => Kind::Tempo(u32::from_be_bytes([0, body[0], body[1], body[2]])),
                    0x58 if body.len() >= 2 => Kind::Meter(body[0], 1u8 << body[1].min(6)),
                    0x59 if body.len() >= 2 => Kind::Key(body[0] as i8, body[1] == 1),
                    0x03 => Kind::Name(String::from_utf8_lossy(body).trim().to_string()),
                    _ => continue,
                }
            }
            0xF0 | 0xF7 => {
                let (length, n) = varlen(data.get(i..).ok_or_else(damaged)?)?;
                i += n + length as usize;
                continue;
            }
            0xF1..=0xFE => return Err(damaged()),
            _ => {
                running = status;
                let channel = status & 0x0F;
                let size = if matches!(status & 0xF0, 0xC0 | 0xD0) { 1 } else { 2 };
                let d = data.get(i..i + size).ok_or_else(damaged)?;
                if d.iter().any(|b| *b >= 0x80) {
                    return Err("The MIDI file is damaged (a value is over 127)".into());
                }
                i += size;
                match status & 0xF0 {
                    0x90 if d[1] > 0 => Kind::On { channel, key: d[0], velocity: d[1] },
                    0x80 | 0x90 => Kind::Off { channel, key: d[0] },
                    0xB0 => Kind::Control { channel, control: d[0], value: d[1] },
                    0xC0 => Kind::Program { channel, program: d[0] },
                    // The middle is 0x2000: a bend in either direction.
                    0xE0 if (d[0] as u16 | (d[1] as u16) << 7).abs_diff(0x2000) > 64 => Kind::Bend { channel },
                    _ => continue,
                }
            }
        };
        events.push(Event { tick, kind });
    }
    Ok(events)
}

/// A file from tracks of (tick, message bytes), each sorted by tick.
fn write(tracks: &[Vec<(u64, Vec<u8>)>]) -> Vec<u8> {
    let mut out = b"MThd".to_vec();
    out.extend(6u32.to_be_bytes());
    out.extend(1u16.to_be_bytes());
    out.extend((tracks.len() as u16).to_be_bytes());
    out.extend(PPQ.to_be_bytes());
    for track in tracks {
        let mut body = Vec::new();
        let mut last = 0u64;
        for (tick, message) in track {
            write_varlen(&mut body, (tick - last.min(*tick)) as u32);
            body.extend(message);
            last = last.max(*tick);
        }
        body.extend([0x00, 0xFF, 0x2F, 0x00]);
        out.extend(b"MTrk");
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
    }
    out
}

/// The longest song salt reads from a MIDI file, in bars.
const MAX_BARS: usize = 10_000;
/// The most tracks salt reads from a MIDI file.
const MAX_TRACKS: usize = 256;
/// The most parts (a track's notes on one channel) salt makes from a MIDI file.
const MAX_PARTS: usize = 128;
/// The most lines one part plays at once in a section; notes past them are left out.
const MAX_VOICES: usize = 16;

/// A text event in every file salt writes, so salt knows which files it may write over.
pub(crate) const WRITTEN_BY: &[u8] = b"Written by salt";

fn meta(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut m = vec![0xFF, kind];
    write_varlen(&mut m, body.len() as u32);
    m.extend(body);
    m
}

// ---- a song as a MIDI file ----------------------------------------------------------------

/// The song as a Standard MIDI File (format 1), and what did not fit in it.
pub fn to_midi(engine: &MusicEngine, title: &str) -> (Vec<u8>, Vec<String>) {
    struct Track {
        name: String,
        channel: u8,
        program: u8,
        volume: Option<u8>,
        pan: Option<u8>,
        // (tick, order at the same tick: off, control, on), message
        events: Vec<(u64, u8, Vec<u8>)>,
        // (from, to, key, velocity)
        notes: Vec<(u64, u64, u8, u8)>,
    }
    let ppq = PPQ as f64;
    let mut conductor: Vec<(u64, u8, Vec<u8>)> = vec![(0, 0, meta(0x03, title.as_bytes())), (0, 0, meta(0x01, WRITTEN_BY))];
    let mut tracks: Vec<Track> = Vec::new();
    let mut drums: Vec<(u64, u8, Vec<u8>)> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut header: (Option<f64>, Option<(u8, u8)>, Option<i32>) = (None, None, None);
    // The key the song declares, or else the one heard in sections long enough to be
    // in a key of their own (a 4-bar intro ending on the dominant is not in the
    // dominant's key).
    let keys = crate::analysis::written_keys(engine);
    let mut at = 0.0f64;
    for (index, name) in engine.arrangement().into_iter().enumerate() {
        let Some(timing) = engine.section_timing(&name) else { continue };
        let members = engine.section_members(&name);
        let Some(parent) = members.first() else { continue };
        let swing = parent.swing.unwrap_or(engine.swing);
        let per_bar = timing.beats_per_bar;
        let section_beats = timing.bars as f64 * per_bar;
        let fifths = keys.get(index).copied().flatten().map(|(t, m)| (crate::score::fifths_of(t, m), m));
        let meter = (parent.time_signature.0.round().clamp(1.0, 255.0) as u8, parent.time_signature.1.round().clamp(1.0, 64.0) as u8);
        for _ in 0..timing.loops.max(1) {
            let tick = |beat: f64| ((at + beat) * ppq).round().max(0.0) as u64;
            let start = tick(0.0);
            if header.0 != Some(timing.bpm) {
                let micros = (60_000_000.0 / timing.bpm.max(1.0)).round() as u32;
                conductor.push((start, 1, meta(0x51, &micros.to_be_bytes()[1..])));
            }
            if header.1 != Some(meter) {
                conductor.push((start, 1, meta(0x58, &[meter.0, meter.1.max(1).trailing_zeros() as u8, 24, 8])));
            }
            if let Some((f, minor)) = fifths.filter(|(f, _)| header.2 != Some(*f)) {
                conductor.push((start, 1, meta(0x59, &[f as i8 as u8, minor as u8])));
            }
            conductor.push((start, 1, meta(0x06, name.as_bytes())));
            header = (Some(timing.bpm), Some(meter), fifths.map(|f| f.0).or(header.2));

            for member in &members {
                // The line's notes.
                if let Some(first) = member.notes.first() {
                    let label = member.label.clone().unwrap_or_else(|| "melody".to_string());
                    let index = match tracks.iter().position(|t| t.name == label) {
                        Some(i) => i,
                        None => {
                            let channel = [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15][tracks.len() % 15];
                            if tracks.len() == 15 {
                                notes.push("More than 15 instrument lines: some share a MIDI channel.".into());
                            }
                            let program = program_of(first, &label);
                            tracks.push(Track {
                                name: label,
                                channel,
                                program,
                                volume: None,
                                pan: None,
                                events: Vec::new(),
                                notes: Vec::new(),
                            });
                            tracks.len() - 1
                        }
                    };
                    let track = &mut tracks[index];
                    let channel = track.channel;
                    // Volume and pan ramps, as controller curves (every 32nd note where they move).
                    use crate::automation::Setting;
                    let moving = member
                        .label
                        .as_deref()
                        .and_then(|l| crate::automation::Automation::of(&parent.ramps, l, timing.bar_seconds, timing.bars));
                    let ramped = |setting| moving.as_ref().is_some_and(|a| a.get(setting).is_some());
                    let volume = (first.volume * 100.0).round().clamp(0.0, 127.0) as u8;
                    if track.volume != Some(volume) && !ramped(Setting::Volume) {
                        track.events.push((start, 1, vec![0xB0 | channel, 7, volume]));
                        track.volume = Some(volume);
                    }
                    let pan = first.pan.map_or(64, |p| ((p + 1.0) * 63.5).round().clamp(0.0, 127.0) as u8);
                    if track.pan != Some(pan) && !ramped(Setting::Pan) {
                        track.events.push((start, 1, vec![0xB0 | channel, 10, pan]));
                        track.pan = Some(pan);
                    }
                    if let Some(moving) = &moving {
                        let beat_seconds = 60.0 / timing.bpm.max(1.0);
                        for step in 0..=(section_beats * 8.0).round() as usize {
                            let beat = step as f64 / 8.0;
                            let seconds = beat * beat_seconds;
                            if let Some(v) = moving.at(Setting::Volume, seconds) {
                                let v = (v * 100.0).round().clamp(0.0, 127.0) as u8;
                                if track.volume != Some(v) {
                                    track.events.push((tick(beat), 1, vec![0xB0 | channel, 7, v]));
                                    track.volume = Some(v);
                                }
                            }
                            if let Some(p) = moving.at(Setting::Pan, seconds) {
                                let p = ((p + 1.0) * 63.5).round().clamp(0.0, 127.0) as u8;
                                if track.pan != Some(p) {
                                    track.events.push((tick(beat), 1, vec![0xB0 | channel, 10, p]));
                                    track.pan = Some(p);
                                }
                            }
                        }
                    }
                    for n in &member.notes {
                        // A slide to a new pitch is a new note where it arrives; to the same
                        // pitch, the note held on.
                        let mut pieces = vec![(n.start, midi_of(n.frequency))];
                        for (offset, frequency) in &n.glide {
                            let midi = midi_of(*frequency);
                            if pieces.last().is_some_and(|p| p.1 != midi) {
                                pieces.push((n.start + offset, midi));
                            }
                        }
                        let end = n.start + n.duration;
                        let velocity = n.velocity.round().clamp(1.0, 127.0) as u8;
                        for (k, &(s, midi)) in pieces.iter().enumerate() {
                            let e = pieces.get(k + 1).map_or(end, |p| p.0);
                            let (from, to) =
                                (tick(crate::music::swing_in_bar(s, swing, per_bar)), tick(crate::music::swing_in_bar(e, swing, per_bar)));
                            track.notes.push((from, to.max(from + 1), midi.clamp(0, 127) as u8, velocity));
                        }
                    }
                }
                // The drums, as they repeat through the section.
                let mut kinds: Vec<&String> = member.instrument_events.keys().collect();
                kinds.sort();
                for instrument in kinds {
                    let Some(key) = DRUM_KEYS.iter().find(|(n, _)| n == instrument).map(|(_, k)| *k) else {
                        let note = format!("`{}` has no General MIDI drum: left out.", instrument);
                        if !notes.contains(&note) {
                            notes.push(note);
                        }
                        continue;
                    };
                    let periods = crate::music::drum_hit_bars(member, instrument);
                    // A volume ramp on the drum: in its hits' velocities.
                    let moving = crate::automation::Automation::of(&parent.ramps, instrument, timing.bar_seconds, timing.bars);
                    let beat_seconds = 60.0 / timing.bpm.max(1.0);
                    let gains = member.instrument_gains.get(instrument);
                    let lines = member.instrument_lines.get(instrument);
                    for (k, &(beat, division)) in member.instrument_events[instrument].iter().enumerate() {
                        let gain = gains.and_then(|g| g.get(k)).copied().unwrap_or(1.0);
                        let line = lines.and_then(|l| l.get(k)).copied().unwrap_or(0);
                        let level = member.hit_lines.get(&(instrument.clone(), line)).map_or(1.0, |h| h.volume);
                        let offset = (beat - 1.0) * per_bar / division.max(1.0);
                        let pattern = periods.get(k).copied().unwrap_or(1).max(1) as f64 * per_bar;
                        let mut repeat = 0.0;
                        while repeat + offset < section_beats - 1e-9 {
                            let position = crate::music::swing_in_bar(repeat + offset, swing, per_bar);
                            let level = moving
                                .as_ref()
                                .and_then(|a| a.at(crate::automation::Setting::Volume, position * beat_seconds))
                                .unwrap_or(level);
                            let velocity = (90.0 * gain * level).round().clamp(1.0, 127.0) as u8;
                            let from = tick(position);
                            drums.push((from, 2, vec![0x99, key, velocity]));
                            drums.push((from + PPQ as u64 / 8, 0, vec![0x89, key, 0]));
                            repeat += pattern;
                        }
                    }
                }
            }
            at += section_beats;
        }
    }
    let finish = |mut events: Vec<(u64, u8, Vec<u8>)>| -> Vec<(u64, Vec<u8>)> {
        events.sort_by_key(|e| (e.0, e.1));
        events.into_iter().map(|(t, _, m)| (t, m)).collect()
    };
    let mut out = vec![finish(conductor)];
    for mut track in tracks {
        // One key sounds once on a channel: a note struck again while it still sounds
        // ends there, and the new one lasts as long as either would.
        track.notes.sort_by_key(|n| (n.2, n.0, n.1));
        let mut k = 0;
        while k < track.notes.len() {
            let mut note = track.notes[k];
            k += 1;
            while let Some(next) = track.notes.get(k).filter(|n| n.2 == note.2 && n.0 < note.1).copied() {
                if next.0 > note.0 {
                    track.events.push((note.0, 2, vec![0x90 | track.channel, note.2, note.3]));
                    track.events.push((next.0, 0, vec![0x80 | track.channel, note.2, 0]));
                    note = (next.0, next.1.max(note.1), note.2, next.3);
                } else {
                    note = (note.0, next.1.max(note.1), note.2, note.3.max(next.3));
                }
                k += 1;
            }
            track.events.push((note.0, 2, vec![0x90 | track.channel, note.2, note.3]));
            track.events.push((note.1, 0, vec![0x80 | track.channel, note.2, 0]));
        }
        let mut events = track.events;
        events.push((0, 0, meta(0x03, track.name.as_bytes())));
        events.push((0, 0, vec![0xC0 | track.channel, track.program]));
        out.push(finish(events));
    }
    if !drums.is_empty() {
        drums.push((0, 0, meta(0x03, b"drums")));
        out.push(finish(drums));
    }
    (write(&out), notes)
}

fn midi_of(frequency: f64) -> i32 {
    (69.0 + 12.0 * (frequency / 440.0).log2()).round() as i32
}

// ---- a MIDI file as a salt song -----------------------------------------------------------

/// A MIDI file turned into a salt song: the song, and what was done to get there.
pub struct Imported {
    pub salt: String,
    pub report: String,
}

/// A note on the sixteenth-note grid.
#[derive(Clone, Copy)]
struct Placed {
    start: i64,
    end: i64,
    key: u8,
    velocity: u8,
}

struct Part {
    track: usize,
    channel: u8,
    program: Option<u8>,
    track_name: Option<String>,
    notes: Vec<Placed>,
    volume: Option<u8>,
    pan: Option<u8>,
    name: String,
}

/// Lengths a salt note can have, in sixteenths, longest first.
const LENGTHS: [(i64, &str); 9] = [(24, "w."), (16, "w"), (12, "h."), (8, "h"), (6, "q."), (4, "q"), (3, "e."), (2, "e"), (1, "s")];

/// Dynamic marks and the velocity each plays at.
const MARKS: [(&str, f64); 8] =
    [("ppp", 20.0), ("pp", 33.0), ("p", 49.0), ("mp", 64.0), ("mf", 80.0), ("f", 96.0), ("ff", 112.0), ("fff", 124.0)];

/// Where MuseScore_General (in the free shippable set) is when salt fetched it.
const GM_FONT: &str = "~/Music/salt-samples/shippable/MuseScore_General/MuseScore_General.sf3";

/// How a song spells black keys: as flats in a flat key, as sharps otherwise, and a minor
/// key's raised seventh as a sharp either way (F# in G minor, not Gb).
#[derive(Clone, Copy)]
struct Spelling {
    flats: bool,
    leading: Option<u8>,
}

impl Spelling {
    fn of(key: Option<(i8, bool)>) -> Self {
        let leading = key.filter(|k| k.1).map(|(fifths, _)| ((fifths as i32 * 7 + 9 + 11).rem_euclid(12)) as u8);
        Spelling { flats: key.is_some_and(|k| k.0 < 0), leading }
    }
}

fn note_name(key: u8, spelling: Spelling) -> String {
    const SHARPS: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    const FLATS: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"];
    let names = if spelling.flats && spelling.leading != Some(key % 12) { FLATS } else { SHARPS };
    format!("{}{}", names[key as usize % 12], key as i32 / 12 - 1)
}

fn key_name(fifths: i8, minor: bool) -> String {
    const MAJOR: [&str; 15] = ["Cb", "Gb", "Db", "Ab", "Eb", "Bb", "F", "C", "G", "D", "A", "E", "B", "F#", "C#"];
    const MINOR: [&str; 15] = ["Ab", "Eb", "Bb", "F", "C", "G", "D", "A", "E", "B", "F#", "C#", "G#", "D#", "A#"];
    let i = (fifths.clamp(-7, 7) + 7) as usize;
    if minor {
        format!("{} minor", MINOR[i])
    } else {
        format!("{} major", MAJOR[i])
    }
}

fn trim_number(value: f64) -> String {
    let text = format!("{:.2}", value);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Names already given, and the next number to try after each (so a thousand tracks
/// called "Piano" do not each count up from 2).
#[derive(Default)]
struct Names {
    taken: HashSet<String>,
    next: HashMap<String, usize>,
}

/// A name salt accepts for an instrument: lower case, letters, digits and `_`, and not
/// a note, a drum's or a statement's (`E-Piano` reads as the note E, so it becomes
/// `part_e_piano`).
fn identifier(text: &str, names: &mut Names) -> String {
    let mut name: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect::<String>()
        .split('_')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    if name.is_empty() {
        name = "part".into();
    }
    if name.starts_with(|c: char| c.is_ascii_digit()) || !crate::parser::free_name(&name) {
        name = format!("part_{}", name);
    }
    if !crate::parser::free_name(&name) {
        name = "part".into();
    }
    let base = name.clone();
    while !names.taken.insert(name.clone()) {
        let n = names.next.entry(base.clone()).or_insert(2);
        name = format!("{}_{}", base, n);
        *n += 1;
    }
    name
}

/// Writes one line's notes: lengths only where they change, ties with `~`, bar lines.
struct LineWriter<'a> {
    tokens: Vec<String>,
    length: Option<&'static str>,
    mark: f64,
    /// Bar ends, in sixteenths from the section's start.
    bar_ends: &'a [i64],
    spelling: Spelling,
    /// Bar lines written so far: the line goes on in a `then` line every 4 bars.
    bars: usize,
}

impl<'a> LineWriter<'a> {
    fn new(bar_ends: &'a [i64], spelling: Spelling) -> Self {
        LineWriter { tokens: Vec::new(), length: None, mark: 80.0, bar_ends, spelling, bars: 0 }
    }

    /// A bar line; every 4 bars the line goes on in a `then` line (not inside a tie, which
    /// cannot cross lines), which starts again with a length.
    fn bar_line(&mut self) {
        let tied = self.tokens.last().is_some_and(|t| t == "~");
        self.tokens.push("|".into());
        self.bars += 1;
        if self.bars.is_multiple_of(4) && !tied {
            self.tokens.push("\n".into());
            self.length = None;
        }
    }

    /// The line as text: `  name notes`, and `  then notes` for each further 4 bars.
    fn text(mut self, name: &str) -> String {
        while self.tokens.last().is_some_and(|t| t == "\n" || MARKS.iter().any(|m| m.0 == t)) {
            self.tokens.pop();
        }
        let mut out = format!("  {}", name);
        for t in &self.tokens {
            if t == "\n" {
                out.push_str("\n  then");
            } else {
                out.push(' ');
                out.push_str(t);
            }
        }
        out
    }

    fn push(&mut self, length: &'static str, text: &str) {
        if self.length == Some(length) {
            self.tokens.push(text.to_string());
        } else {
            self.tokens.push(format!("{}{}", length, text));
            self.length = Some(length);
        }
    }

    /// The pieces of a span, cut at bar lines: (from, to, ends at a bar line).
    fn pieces(&self, from: i64, to: i64) -> Vec<(i64, i64, bool)> {
        let mut out = Vec::new();
        let mut at = from;
        while at < to {
            let bar_end = self.bar_ends.iter().copied().find(|&e| e > at).unwrap_or(i64::MAX);
            let end = to.min(bar_end);
            out.push((at, end, end == bar_end));
            at = end;
        }
        out
    }

    fn rest(&mut self, from: i64, to: i64) {
        for (a, b, bar) in self.pieces(from, to) {
            let mut left = b - a;
            while left > 0 {
                let (n, code) = LENGTHS.iter().copied().find(|(n, _)| *n <= left).unwrap_or((1, "s"));
                self.push(code, "_");
                left -= n;
            }
            if bar {
                self.bar_line();
            }
        }
    }

    fn dynamic(&mut self, velocity: u8) {
        let v = velocity as f64;
        if (v - self.mark).abs() <= 10.0 {
            return;
        }
        let (name, level) = MARKS.iter().copied().min_by(|a, b| (a.1 - v).abs().total_cmp(&(b.1 - v).abs())).unwrap_or(("mf", 80.0));
        if level != self.mark {
            self.tokens.push(name.into());
            self.mark = level;
        }
    }

    /// A note (tied over bar lines and odd lengths) or a chord (struck again after a bar
    /// line, as a chord cannot be tied; an odd length is the nearest shorter one).
    fn chord(&mut self, from: i64, to: i64, keys: &[u8], velocity: u8) {
        self.dynamic(velocity);
        let names: Vec<String> = keys.iter().map(|k| note_name(*k, self.spelling)).collect();
        // Each piece: its length, whether a bar line follows, whether it starts a bar's stretch.
        let mut pieces: Vec<(&'static str, bool, bool)> = Vec::new();
        for (a, b, bar) in self.pieces(from, to) {
            let mut left = b - a;
            let mut first = true;
            while left > 0 {
                let (n, code) = LENGTHS.iter().copied().find(|(n, _)| *n <= left).unwrap_or((1, "s"));
                left -= n;
                pieces.push((code, bar && left == 0, first));
                first = false;
            }
        }
        let count = pieces.len();
        for (i, (code, bar, first)) in pieces.into_iter().enumerate() {
            if names.len() == 1 {
                self.push(code, &names[0]);
                if i + 1 < count {
                    self.tokens.push("~".into());
                }
            } else if first {
                self.push(code, &names.join(" & "));
            } else {
                self.push(code, "_");
            }
            if bar {
                self.bar_line();
            }
        }
    }
}

/// The key (sharps or flats, minor) a pitch-class weighting fits best, if there are notes.
fn guess_key(classes: &[f64; 12]) -> Option<(i8, bool)> {
    crate::analysis::key_of_classes(classes).map(|(tonic, minor)| (crate::score::fifths_of(tonic, minor) as i8, minor))
}

/// Read a MIDI file into a salt song called `title`.
pub fn to_salt(bytes: &[u8], title: &str) -> Result<Imported, String> {
    let file = read(bytes)?;
    let step = file.division as f64 / 4.0;
    let grid = |tick: u64| (tick as f64 / step).round() as i64;
    let mut tempos: Vec<(i64, f64)> = Vec::new();
    let mut meters: Vec<(i64, (u8, u8))> = Vec::new();
    let mut key: Option<(i8, bool)> = None;
    let mut parts: Vec<Part> = Vec::new();
    let mut drums: Vec<(i64, u8, u8)> = Vec::new();
    let mut drum_program: Option<u8> = None;
    let mut report: Vec<String> = Vec::new();
    // Program, volume and pan belong to a channel, whichever track sets them: a part takes
    // its channel's when its own track sets none.
    let mut channel_sound: [(Option<u8>, Option<u8>, Option<u8>); 16] = [(None, None, None); 16];
    // Which part each track's channel plays: (track, channel) -> index in `parts`.
    let mut part_of: HashMap<(usize, u8), usize> = HashMap::new();
    // Timing salt cannot keep: notes off the sixteenth grid, notes the sustain pedal
    // held on, pitch bends.
    let (mut notes_read, mut off_grid, mut pedalled, mut bends) = (0usize, 0usize, 0usize, 0usize);
    let off = |tick: u64| (tick as f64 / step - grid(tick) as f64).abs() > 0.1;

    for (t, events) in file.tracks.iter().enumerate() {
        let track_name = events.iter().find_map(|e| match &e.kind {
            Kind::Name(n) if !n.is_empty() => Some(n.clone()),
            _ => None,
        });
        let mut open: HashMap<(u8, u8), VecDeque<(u64, u8)>> = HashMap::new();
        // Notes let go while the sustain pedal is down: they sound on to its release,
        // or until their key is struck again.
        let mut pedal = [false; 16];
        let mut held: HashMap<(u8, u8), Vec<(u64, u8)>> = HashMap::new();
        let mut part = |parts: &mut Vec<Part>, channel: u8| -> usize {
            *part_of.entry((t, channel)).or_insert_with(|| {
                parts.push(Part {
                    track: t,
                    channel,
                    program: None,
                    track_name: track_name.clone(),
                    notes: Vec::new(),
                    volume: None,
                    pan: None,
                    name: String::new(),
                });
                parts.len() - 1
            })
        };
        let end = events.last().map_or(0, |e| e.tick);
        for e in events {
            match e.kind {
                Kind::On { channel: 9, key, velocity } => {
                    notes_read += 1;
                    off_grid += off(e.tick) as usize;
                    drums.push((grid(e.tick), key, velocity))
                }
                Kind::On { channel, key, velocity } => {
                    notes_read += 1;
                    off_grid += off(e.tick) as usize;
                    if let Some(rung) = held.remove(&(channel, key)) {
                        let i = part(&mut parts, channel);
                        for (start, velocity) in rung {
                            parts[i].notes.push(Placed { start: grid(start), end: grid(e.tick), key, velocity });
                        }
                    }
                    open.entry((channel, key)).or_default().push_back((e.tick, velocity))
                }
                Kind::Off { channel, key } if channel != 9 => {
                    if let Some((start, velocity)) = open.get_mut(&(channel, key)).and_then(|v| v.pop_front()) {
                        if pedal[channel as usize & 15] {
                            held.entry((channel, key)).or_default().push((start, velocity));
                        } else {
                            let i = part(&mut parts, channel);
                            parts[i].notes.push(Placed { start: grid(start), end: grid(e.tick), key, velocity });
                        }
                    }
                }
                Kind::Control { channel, control: 64, value } if channel != 9 => {
                    let down = value >= 64;
                    if pedal[channel as usize & 15] && !down {
                        let released: Vec<(u8, u8)> = held.keys().filter(|k| k.0 == channel).copied().collect();
                        for k in released {
                            let i = part(&mut parts, channel);
                            for (start, velocity) in held.remove(&k).unwrap_or_default() {
                                pedalled += (grid(e.tick) > grid(start)) as usize;
                                parts[i].notes.push(Placed { start: grid(start), end: grid(e.tick), key: k.1, velocity });
                            }
                        }
                    }
                    pedal[channel as usize & 15] = down;
                }
                Kind::Bend { channel } if channel != 9 => bends += 1,
                Kind::Program { channel: 9, program } => {
                    drum_program.get_or_insert(program);
                }
                Kind::Program { channel, program } => {
                    let i = part(&mut parts, channel);
                    parts[i].program.get_or_insert(program);
                    channel_sound[channel as usize & 15].0.get_or_insert(program);
                }
                Kind::Control { channel, control: 7, value } if channel != 9 => {
                    let i = part(&mut parts, channel);
                    parts[i].volume.get_or_insert(value);
                    channel_sound[channel as usize & 15].1.get_or_insert(value);
                }
                Kind::Control { channel, control: 10, value } if channel != 9 => {
                    let i = part(&mut parts, channel);
                    parts[i].pan.get_or_insert(value);
                    channel_sound[channel as usize & 15].2.get_or_insert(value);
                }
                // Salt plays 10 to 1000 bpm.
                Kind::Tempo(micros) if micros > 0 => tempos.push((grid(e.tick), (60_000_000.0 / micros as f64).clamp(10.0, 1000.0))),
                Kind::Meter(n, d) if n > 0 => meters.push((grid(e.tick), (n, d))),
                Kind::Key(f, minor) => {
                    key.get_or_insert((f, minor));
                }
                _ => {}
            }
        }
        // Notes still sounding (or held by the pedal) when the track ends, end there.
        let rung = held.into_iter().flat_map(|((c, k), notes)| notes.into_iter().map(move |n| ((c, k), n)));
        let open = open.into_iter().flat_map(|((c, k), notes)| notes.into_iter().map(move |n| ((c, k), n)));
        for ((channel, k), (start, velocity)) in rung.chain(open) {
            let i = part(&mut parts, channel);
            parts[i].notes.push(Placed { start: grid(start), end: grid(end), key: k, velocity });
        }
    }
    parts.retain(|p| !p.notes.is_empty());
    if parts.is_empty() && drums.is_empty() {
        return Err("The MIDI file has no notes".into());
    }
    if parts.len() > MAX_PARTS {
        return Err(format!("The MIDI file has {} parts (a track's notes on one channel); salt reads at most {}", parts.len(), MAX_PARTS));
    }
    if pedalled > 0 {
        report.push(format!("The sustain pedal held {} notes on: they are written as long as they sound.", pedalled));
    }
    if bends > 0 {
        report.push(format!("{} pitch bends left out (salt plays the notes unbent).", bends));
    }
    if off_grid > 0 {
        report.push(format!("{} of {} notes moved to the nearest sixteenth (triplets, 32nds or played timing).", off_grid, notes_read));
    }
    for p in &mut parts {
        let (program, volume, pan) = channel_sound[p.channel as usize & 15];
        p.program = p.program.or(program);
        p.volume = p.volume.or(volume);
        p.pan = p.pan.or(pan);
    }
    let mut out_of_range = 0;
    for p in &mut parts {
        for n in &mut p.notes {
            n.end = n.end.max(n.start + 1);
        }
        let before = p.notes.len();
        p.notes.retain(|n| (12..=120).contains(&n.key));
        out_of_range += before - p.notes.len();
        p.notes.sort_by_key(|n| (n.start, n.key, n.end, n.velocity));
    }
    if out_of_range > 0 {
        report.push(format!("{} notes outside C0-C9 left out (salt's range).", out_of_range));
    }
    tempos.sort_by_key(|t| t.0);
    meters.sort_by_key(|m| m.0);

    // Names: the track's name, or the sound's.
    let mut taken = Names::default();
    let mut per_track: HashMap<usize, usize> = HashMap::new();
    for p in &parts {
        *per_track.entry(p.track).or_default() += 1;
    }
    let names: Vec<String> = parts
        .iter()
        .map(|p| {
            let sound = GM[p.program.unwrap_or(0) as usize & 127];
            let wanted = match &p.track_name {
                Some(n) if per_track[&p.track] == 1 => n.clone(),
                Some(n) => format!("{} {}", n, sound),
                None => sound.to_string(),
            };
            identifier(&wanted, &mut taken)
        })
        .collect();
    for (p, n) in parts.iter_mut().zip(names) {
        p.name = n;
    }

    // Bars: (start, length) in sixteenths, under the meter in force.
    let last = parts.iter().flat_map(|p| p.notes.iter().map(|n| n.end)).chain(drums.iter().map(|d| d.0 + 1)).max().unwrap_or(1);
    let meter_at = |at: i64| meters[..meters.partition_point(|m| m.0 <= at)].last().map_or((4, 4), |m| m.1);
    let tempo_at = |at: i64| tempos[..tempos.partition_point(|t| t.0 <= at)].last().map_or(120.0, |t| t.1);
    let mut bars: Vec<(i64, i64, (u8, u8), f64)> = Vec::new();
    let mut at = 0i64;
    let mut odd_meter = false;
    let mut seconds = 0.0;
    while at < last || bars.is_empty() {
        if bars.len() >= MAX_BARS {
            return Err(format!("The MIDI file is longer than {} bars, more than salt reads", MAX_BARS));
        }
        let (mut n, mut d) = meter_at(at);
        // Salt writes N/M with N up to 32; a bar here is whole sixteenths.
        if !(1..=16).contains(&d) || n > 32 || (n as i64 * 16) % d as i64 != 0 {
            odd_meter = true;
            (n, d) = (4, 4);
        }
        let length = n as i64 * 16 / d as i64;
        let bpm = (tempo_at(at) * 100.0).round() / 100.0;
        let bar_seconds = length as f64 / 4.0 * 60.0 / bpm;
        if !bars.is_empty() && seconds + bar_seconds > crate::driver::MAX_SONG_SECONDS {
            report.push(format!(
                "The MIDI file plays longer than salt's limit of {:.0} minutes: it stops after bar {}.",
                crate::driver::MAX_SONG_SECONDS / 60.0,
                bars.len()
            ));
            break;
        }
        seconds += bar_seconds;
        bars.push((at, length, (n, d), bpm));
        at += length;
    }
    if odd_meter {
        report.push("A time signature salt cannot write (over 32 beats, or not whole sixteenths) was read as 4/4.".into());
    }
    // Salt changes tempo where a section starts, at a bar line.
    let mut moved = 0;
    let mut before = 120.0;
    for &(when, bpm) in &tempos {
        if (bpm - before).abs() > 0.005 && bars.binary_search_by_key(&when, |b| b.0).is_err() && when < at {
            moved += 1;
        }
        before = bpm;
    }
    if moved > 0 {
        report.push(format!("{} tempo changes in the middle of a bar start at the next bar line instead.", moved));
    }

    // Sections: every 8 bars, and where the tempo or meter changes.
    let mut sections: Vec<(usize, usize)> = Vec::new();
    for (i, bar) in bars.iter().enumerate() {
        let new = match sections.last() {
            None => true,
            Some(&(first, _)) => {
                let head = bars[first];
                i - first >= 8 || bar.2 != head.2 || (bar.3 - head.3).abs() > 0.5
            }
        };
        if new {
            sections.push((i, i + 1));
        } else if let Some(s) = sections.last_mut() {
            s.1 = i + 1;
        }
    }

    // With no key signature, the key the notes fit best.
    let mut guessed = false;
    if key.is_none() {
        let mut classes = [0f64; 12];
        for n in parts.iter().flat_map(|p| p.notes.iter()) {
            classes[n.key as usize % 12] += (n.end - n.start) as f64;
        }
        key = guess_key(&classes);
        guessed = key.is_some();
    }
    let spelling = Spelling::of(key);
    let (song_meter, song_bpm) = (bars[0].2, bars[0].3);
    let mut bodies: Vec<(String, String)> = Vec::new(); // name, text
    let mut crowded = 0usize;
    let mut order: Vec<String> = Vec::new();
    let letters = "abcdefghijklmnopqrstuvwxyz";
    for &(first, end) in &sections {
        let start = bars[first].0;
        let stop = bars[end - 1].0 + bars[end - 1].1;
        let bar_ends: Vec<i64> = bars[first..end].iter().map(|b| b.0 + b.1 - start).collect();
        let mut text = String::new();
        if bars[first].3 != song_bpm {
            let _ = writeln!(text, "  bpm {}", trim_number(bars[first].3));
        }
        if bars[first].2 != song_meter {
            let _ = writeln!(text, "  time_signature {}/{}", bars[first].2 .0, bars[first].2 .1);
        }
        // Lines, with how far each reaches.
        let mut lines: Vec<(LineWriter, String, i64)> = Vec::new();
        for p in &parts {
            // The notes sounding in this section (one held on from before is struck again).
            let here: Vec<Placed> = p
                .notes
                .iter()
                .filter(|n| n.start < stop && n.end > start)
                .map(|n| Placed { start: n.start.max(start) - start, end: n.end.min(stop) - start, ..*n })
                .collect();
            if here.is_empty() {
                continue;
            }
            // Chords: notes that start and end together. Voices: chords that do not overlap.
            let mut chords: Vec<(i64, i64, Vec<u8>, u8)> = Vec::new();
            let mut chord_at: HashMap<(i64, i64), usize> = HashMap::new();
            for n in here {
                match chord_at.get(&(n.start, n.end)) {
                    Some(&i) => {
                        let c = &mut chords[i];
                        if !c.2.contains(&n.key) {
                            c.2.push(n.key);
                        }
                        c.3 = c.3.max(n.velocity);
                    }
                    None => {
                        chord_at.insert((n.start, n.end), chords.len());
                        chords.push((n.start, n.end, vec![n.key], n.velocity));
                    }
                }
            }
            chords.sort_by_key(|c| (c.0, -(c.1 - c.0)));
            let mut voices: Vec<Vec<(i64, i64, Vec<u8>, u8)>> = Vec::new();
            for mut c in chords {
                c.2.sort();
                match voices.iter().position(|v| v.last().is_none_or(|l| l.1 <= c.0)) {
                    Some(i) => voices[i].push(c),
                    None if voices.len() < MAX_VOICES => voices.push(vec![c]),
                    None => crowded += 1,
                }
            }
            for voice in voices {
                let mut w = LineWriter::new(&bar_ends, spelling);
                let mut at = 0;
                for (s, e, keys, velocity) in &voice {
                    w.rest(at, *s);
                    w.chord(*s, *e, keys, *velocity);
                    at = *e;
                }
                lines.push((w, p.name.clone(), at));
            }
        }
        // The section must last all its bars: the line that reaches furthest rests to the end.
        let length = stop - start;
        if let Some(i) = (0..lines.len()).max_by_key(|&i| lines[i].2) {
            let reach = lines[i].2;
            if reach < length {
                lines[i].0.rest(reach, length);
            }
        }
        let lines: Vec<String> = lines.into_iter().map(|(w, name, _)| w.text(&name)).collect();
        for line in &lines {
            let _ = writeln!(text, "{}", line.trim_end());
        }
        // Drums, one pattern line each, a bar at a time.
        let mut by_drum: Vec<(&str, Vec<char>)> = Vec::new();
        for &(s, k, velocity) in drums.iter().filter(|d| d.0 >= start && d.0 < stop) {
            let Some(drum) = drum_of(k) else { continue };
            let i = match by_drum.iter().position(|d| d.0 == drum) {
                Some(i) => i,
                None => {
                    by_drum.push((drum, vec!['.'; length as usize]));
                    by_drum.len() - 1
                }
            };
            let hit = if velocity >= 110 {
                'X'
            } else if velocity <= 55 {
                'o'
            } else {
                'x'
            };
            let slot = &mut by_drum[i].1[(s - start) as usize];
            if *slot == '.' || hit == 'X' || (hit == 'x' && *slot == 'o') {
                *slot = hit;
            }
        }
        by_drum.sort_by_key(|d| DRUM_KEYS.iter().position(|k| k.0 == d.0));
        for (drum, steps) in by_drum {
            let mut pattern = String::new();
            let mut from = 0usize;
            for e in &bar_ends {
                if from > 0 {
                    pattern.push('|');
                }
                pattern.extend(&steps[from..*e as usize]);
                from = *e as usize;
            }
            let _ = writeln!(text, "  {} \"{}\"", drum, pattern);
        }
        if lines.is_empty() && !text.contains('"') {
            // A silent stretch: a rest as long as it.
            let mut w = LineWriter::new(&bar_ends, spelling);
            w.rest(0, length);
            let who = parts.first().map_or("kick".to_string(), |p| p.name.clone());
            if parts.is_empty() {
                let _ = writeln!(
                    text,
                    "  {} \"{}\"",
                    who,
                    bar_ends
                        .iter()
                        .scan(0, |f, e| {
                            let s = ".".repeat((*e - *f) as usize);
                            *f = *e;
                            Some(s)
                        })
                        .collect::<Vec<_>>()
                        .join("|")
                );
            } else {
                let _ = writeln!(text, "{}", w.text(&who).trim_end());
            }
        }
        let name = match bodies.iter().find(|(_, t)| *t == text) {
            Some((n, _)) => n.clone(),
            None => {
                let i = bodies.len();
                let n = match letters.chars().nth(i % 26) {
                    Some(c) if i < 26 => c.to_string(),
                    Some(c) => format!("{}{}", c, i / 26 + 1),
                    None => format!("s{}", i),
                };
                bodies.push((n.clone(), text));
                n
            }
        };
        order.push(name);
    }

    if crowded > 0 {
        report.push(format!("{} chords left out where one part played more than {} lines at once.", crowded, MAX_VOICES));
    }

    // The song.
    let mut s = String::new();
    s.push_str("@salt 1\n");
    let _ = writeln!(
        s,
        "// {}: read from a MIDI file ({} track{}). Notes are on a sixteenth-note grid; sections are 8 bars,",
        title,
        file.tracks.len(),
        if file.tracks.len() == 1 { "" } else { "s" }
    );
    s.push_str("// cut where the tempo or meter changes, and a section that repeats is written once.\n\n");
    let _ = writeln!(s, "bpm {}", trim_number(song_bpm));
    if song_meter != (4, 4) {
        let _ = writeln!(s, "time_signature {}/{}", song_meter.0, song_meter.1);
    }
    if let Some((f, minor)) = key {
        let _ = writeln!(s, "key {}", key_name(f, minor));
    }
    s.push('\n');
    for p in &parts {
        let program = p.program.unwrap_or(0) & 127;
        let mut line = format!("instrument {} = \"{}#0:{}\" or {}", p.name, GM_FONT, program, fallback(program));
        if let Some(v) = p.volume.filter(|v| *v != 100) {
            let _ = write!(line, " volume {}", trim_number(v as f64 / 100.0));
        }
        let _ = writeln!(s, "{}", line);
        report.push(format!(
            "track {}{} channel {} ({}) -> `{}`",
            p.track + 1,
            p.track_name.as_ref().map(|n| format!(" \"{}\"", n)).unwrap_or_default(),
            p.channel + 1,
            GM[program as usize],
            p.name
        ));
    }
    if !drums.is_empty() {
        let _ = writeln!(s, "drumkit \"{}#128:{}\"", GM_FONT, drum_program.unwrap_or(0));
        let mut missing: Vec<u8> = drums.iter().map(|d| d.1).filter(|k| drum_of(*k).is_none()).collect();
        missing.sort();
        missing.dedup();
        report.push(format!(
            "channel 10 -> drum patterns{}",
            if missing.is_empty() {
                String::new()
            } else {
                format!(" (General MIDI keys {:?} have no salt drum and were left out)", missing)
            }
        ));
    }
    s.push('\n');
    for (name, text) in &bodies {
        let _ = write!(s, "section {}\n{}end_section\n\n", name, text);
    }
    let _ = writeln!(s, "play {}", order.join(", "));
    report.insert(
        0,
        format!(
            "{} bars at {} bpm{}, in {} sections ({} different).",
            bars.len(),
            trim_number(song_bpm),
            key.map(|(f, m)| format!(" in {}{}", key_name(f, m), if guessed { " (guessed from the notes)" } else { "" }))
                .unwrap_or_default(),
            order.len(),
            bodies.len()
        ),
    );
    Ok(Imported { salt: s, report: report.join("\n") })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compile(source: &str) -> crate::driver::Compiled {
        let compiled = crate::driver::compile_with(source, None, false, None, false);
        assert!(compiled.ok(), "{:?}\n{}", compiled.errors, source);
        compiled
    }

    /// Every note the song plays: (beat from the start, length in beats, MIDI note), sorted.
    fn notes_of(engine: &MusicEngine) -> Vec<(i64, i64, i32)> {
        let mut out = Vec::new();
        let mut at = 0.0;
        for name in engine.arrangement() {
            let timing = engine.section_timing(&name).unwrap();
            for _ in 0..timing.loops.max(1) {
                for member in engine.section_members(&name) {
                    for n in &member.notes {
                        out.push((((at + n.start) * 4.0).round() as i64, (n.duration * 4.0).round() as i64, midi_of(n.frequency)));
                    }
                }
                at += timing.bars as f64 * timing.beats_per_bar;
            }
        }
        out.sort();
        out
    }

    #[test]
    fn test_a_song_goes_to_midi_and_back() {
        let source = "bpm 96\nkey G minor\n\
            phrase theme = q.G4 eA4 qBb4 qD5 | hC5 & Eb5 h_ |\n\
            phrase low = hG2 qG2 qD2 | wG1 |\n\
            phrase long = q.D5 ~ hD5 eC5 | wBb4 |\n\
            section a\n  piano theme*4\n  bass low*4\n  kick \"x...x...|x.x.x...\"\n  snare \"....X...|....o...\"\nend_section\n\
            section b\n  strings long*4\nend_section\n\
            play a, b, a\n";
        let song = compile(source);
        let (bytes, notes) = to_midi(&song.song, "Test");
        assert!(notes.is_empty(), "{:?}", notes);
        let file = read(&bytes).unwrap();
        assert_eq!(file.tracks.len(), 1 + 3 + 1, "conductor, piano, bass, strings, drums");
        let back = to_salt(&bytes, "Test").unwrap();
        let again = compile(&back.salt);
        assert_eq!(notes_of(&again.song), notes_of(&song.song), "{}", back.salt);
        assert!(back.salt.contains("key G minor") && back.salt.contains("bpm 96"), "{}", back.salt);
        assert!(back.salt.contains("kick \"x.......x.......|x...x...x.......|"), "{}", back.salt);
        assert!(back.salt.contains("X") && back.salt.contains('o'), "accents and ghosts come back: {}", back.salt);
        assert!(back.salt.contains("play a, b, a"), "a repeated section is written once: {}", back.salt);
    }

    #[test]
    fn test_volume_and_pan_ramps_are_controller_curves() {
        let song = compile("@salt 1\nsection a\n  pad w{Am} | w{F} |\n  hihat \"x.x.x.x.x.x.x.x.|x.x.x.x.x.x.x.x.\"\n  ramp pad volume 0.2 to 1\n  ramp pad pan -1 to 1 bar 2\n  ramp hihat volume 0.2 to 1\nend\n");
        let (bytes, _) = to_midi(&song.song, "Test");
        let file = read(&bytes).unwrap();
        let controls = |number: u8| -> Vec<(u64, u8)> {
            file.tracks[1]
                .iter()
                .filter_map(|e| match e.kind {
                    Kind::Control { control, value, .. } if control == number => Some((e.tick, value)),
                    _ => None,
                })
                .collect()
        };
        let volume = controls(7);
        assert!(volume.len() > 10, "a curve, not a step: {:?}", volume);
        assert!(volume.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1), "rising: {:?}", volume);
        assert_eq!((volume[0].1, volume.last().unwrap().1), (20, 100));
        let pan = controls(10);
        // Left until bar 2 (tick 4 beats in), then across.
        assert_eq!(pan[0], (0, 0));
        assert!(pan[1].0 >= 4 * PPQ as u64 && pan.last().unwrap().1 == 127, "{:?}", pan);
        let hats: Vec<u8> = file
            .tracks
            .last()
            .unwrap()
            .iter()
            .filter_map(|e| match e.kind {
                Kind::On { velocity, .. } => Some(velocity),
                _ => None,
            })
            .collect();
        assert!(hats.first() < hats.last(), "the hi-hat gets louder: {:?}", hats);
    }

    #[test]
    fn test_a_hand_made_file_reads_as_salt() {
        // Format 0, 96 ticks a beat, 3/4 at 90 bpm in D major: a held D4 over a bar line
        // (a tie), a chord, a rest, a hi-hat on channel 10, and running status.
        let mut track = Vec::new();
        let mut ev = |delta: u32, bytes: &[u8]| {
            write_varlen(&mut track, delta);
            track.extend_from_slice(bytes);
        };
        ev(0, &meta(0x03, b"Lead"));
        ev(0, &meta(0x51, &[0x0A, 0x2C, 0x2B])); // 666667 us: 90 bpm
        ev(0, &meta(0x58, &[3, 2, 24, 8]));
        ev(0, &meta(0x59, &[2, 0]));
        ev(0, &[0xC0, 73]); // flute
        ev(0, &[0x99, 42, 100]);
        ev(0, &[0x90, 62, 96]); // D4 for 4 beats: over the bar line
        ev(24, &[0x89, 42, 0]);
        ev(360, &[0x80, 62, 0]);
        ev(0, &[0x90, 66, 50]); // F#4 + A4 for a beat, then off by velocity 0 (running status)
        ev(0, &[69, 50]);
        ev(96, &[66, 0]);
        ev(0, &[69, 0]);
        ev(96, &[0x90, 74, 112]); // a beat's rest, then D5 for an eighth
        ev(48, &[0x80, 74, 0]);
        ev(0, &[0xFF, 0x2F, 0x00]);
        let mut bytes = b"MThd".to_vec();
        bytes.extend(6u32.to_be_bytes());
        bytes.extend([0, 0, 0, 1, 0, 96]);
        bytes.extend(b"MTrk");
        bytes.extend((track.len() as u32).to_be_bytes());
        bytes.extend(track);
        let read = to_salt(&bytes, "Hand made").unwrap();
        let s = &read.salt;
        assert!(s.contains("bpm 90") && s.contains("time_signature 3/4") && s.contains("key D major"), "{}", s);
        assert!(s.contains("instrument lead = ") && s.contains("#0:73\" or flute"), "{}", s);
        assert!(s.contains("lead f h.D4 ~ | qD4 p F#4 & A4 _ | ff eD5 h_ e_ |"), "D4 tied over the bar line, then the chord softer: {}", s);
        assert!(s.contains("hihat \"x...........|"), "{}", s);
        let song = compile(s);
        let notes = notes_of(&song.song);
        assert_eq!(notes, vec![(0, 16, 62), (16, 4, 66), (16, 4, 69), (24, 2, 74)], "{}", s);
    }

    #[test]
    fn test_damaged_files_are_refused() {
        assert!(to_salt(b"RIFF....", "x").is_err());
        let mut bytes = b"MThd".to_vec();
        bytes.extend(6u32.to_be_bytes());
        bytes.extend([0, 1, 0, 1, 0, 96]);
        bytes.extend(b"MTrk");
        bytes.extend(4u32.to_be_bytes());
        bytes.extend([0, 0x90, 60]); // cut short
        assert!(to_salt(&bytes, "x").is_err());
    }

    /// A format 1 file from tracks of (delta, bytes) events, at `division` ticks a beat.
    fn smf(tracks: &[&[(u32, &[u8])]], division: u16) -> Vec<u8> {
        let mut bytes = b"MThd".to_vec();
        bytes.extend(6u32.to_be_bytes());
        bytes.extend([0, 1]);
        bytes.extend((tracks.len() as u16).to_be_bytes());
        bytes.extend(division.to_be_bytes());
        for events in tracks {
            let mut track = Vec::new();
            for (delta, data) in events.iter() {
                write_varlen(&mut track, *delta);
                track.extend_from_slice(data);
            }
            write_varlen(&mut track, 0);
            track.extend_from_slice(&[0xFF, 0x2F, 0x00]);
            bytes.extend(b"MTrk");
            bytes.extend((track.len() as u32).to_be_bytes());
            bytes.extend(track);
        }
        bytes
    }

    #[test]
    fn test_odd_and_hostile_files() {
        // A note held for a quarter of a billion ticks at one tick a beat: refused, not read.
        let long = smf(&[&[(0, &[0x90, 60, 90]), (0x0FFF_FFFF, &[0x80, 60, 0])]], 1);
        assert!(to_salt(&long, "x").is_ok_and(|r| r.report.contains("stops after bar 900")));
        let fast = smf(
            &[&[(0, &meta(0x51, &[0, 0, 1])), (0, &meta(0x58, &[1, 4, 24, 8])), (0, &[0x90, 60, 90]), (0x0FFF_FFFF, &[0x80, 60, 0])]],
            1,
        );
        assert!(to_salt(&fast, "x").err().is_some_and(|e| e.contains("bars")));

        // The program set in another track than the notes (the channel's), a tempo far
        // too fast, and part names that are salt's own words.
        let file = smf(
            &[
                &[(0, &meta(0x51, &[0, 0, 1])), (0, &[0xC0, 73])],
                &[(0, &meta(0x03, b"loop")), (0, &[0x90, 60, 90]), (96, &[0x80, 60, 0])],
                &[(0, &meta(0x03, b"if")), (0, &[0x91, 64, 90]), (96, &[0x81, 64, 0])],
                &[(0, &meta(0x03, b"tempo")), (0, &[0x92, 67, 90]), (96, &[0x82, 67, 0])],
            ],
            96,
        );
        let read = to_salt(&file, "x").unwrap();
        let s = &read.salt;
        assert!(s.contains("bpm 1000\n"), "{}", s);
        assert!(s.contains("instrument part_loop = ") && s.contains("#0:73\" or flute"), "{}", s);
        assert!(s.contains("instrument part_if = ") && s.contains("instrument part_tempo = "), "{}", s);
        assert_eq!(notes_of(&compile(s).song), vec![(0, 4, 60), (0, 4, 64), (0, 4, 67)], "{}", s);

        // A line that stops early in a section, and a silent section: the rests that fill
        // them go on in `then` lines like any other.
        let file =
            smf(&[&[(0, &[0x90, 60, 90]), (96, &[0x80, 60, 0]), (96 * 4 * 16 - 96, &[0x90, 62, 90]), (96 * 4 * 8, &[0x80, 62, 0])]], 96);
        let read = to_salt(&file, "x").unwrap();
        let s = &read.salt;
        assert!(s.contains("section b\n  grand_piano w_ | _ | _ | _ |\n  then w_ |"), "{}", s);
        let song = compile(s);
        let notes = notes_of(&song.song);
        assert_eq!(notes, vec![(0, 4, 60), (256, 128, 62)], "{}", s);
    }

    #[test]
    fn test_imported_files_compile() {
        // Track names that read as notes, a volume over 127 (damaged), a meter salt cannot
        // write, and a song longer than salt's 30 minutes.
        let tracks: Vec<Vec<(u32, Vec<u8>)>> = ["E-Piano", "S-Bass", "H.Organ", "e1", "E", "Q"]
            .iter()
            .enumerate()
            .map(|(i, name)| vec![(0, meta(0x03, name.as_bytes())), (0, vec![0x90, 60 + i as u8, 90]), (96, vec![0x80, 60 + i as u8, 0])])
            .collect();
        let tracks: Vec<Vec<(u32, &[u8])>> = tracks.iter().map(|t| t.iter().map(|(d, b)| (*d, b.as_slice())).collect()).collect();
        let refs: Vec<&[(u32, &[u8])]> = tracks.iter().map(|t| t.as_slice()).collect();
        let read = to_salt(&smf(&refs, 96), "x").unwrap();
        assert!(read.salt.contains("instrument part_e_piano = "), "{}", read.salt);
        compile(&read.salt);

        let loud = smf(&[&[(0, &[0xB0, 7, 0xC8]), (0, &[0x90, 60, 90]), (96, &[0x80, 60, 0])]], 96);
        assert!(to_salt(&loud, "x").err().is_some_and(|e| e.contains("damaged")));

        let wide = smf(&[&[(0, &meta(0x58, &[51, 2, 24, 8])), (0, &[0x90, 60, 90]), (96, &[0x80, 60, 0])]], 96);
        let read = to_salt(&wide, "x").unwrap();
        assert!(read.report.contains("read as 4/4"), "{}", read.report);
        compile(&read.salt);

        // 10 bpm, a note 400 beats in: 40 minutes.
        let long = smf(
            &[&[
                (0, &meta(0x51, &[0x5B, 0x8D, 0x80])),
                (0, &[0x90, 60, 90]),
                (96, &[0x80, 60, 0]),
                (96 * 400, &[0x90, 62, 90]),
                (96, &[0x80, 62, 0]),
            ]],
            96,
        );
        let read = to_salt(&long, "x").unwrap();
        assert!(read.report.contains("stops after bar"), "{}", read.report);
        compile(&read.salt);
    }

    #[test]
    fn test_many_tracks_read_quickly_and_have_a_limit() {
        // Each track sets a program on 15 channels (2,000 such tracks took seconds, and
        // 8,000 a minute): a part for each, kept only where it plays notes.
        let programs: Vec<(u32, Vec<u8>)> = (0..16u8).filter(|c| *c != 9).map(|c| (0, vec![0xC0 | c, 1])).collect();
        let track: Vec<(u32, &[u8])> = programs.iter().map(|(d, b)| (*d, b.as_slice())).collect();
        let notes: Vec<(u32, &[u8])> = vec![(0, &[0x90, 60, 100]), (10, &[0x80, 60, 0])];
        let mut tracks = vec![track.as_slice(); MAX_TRACKS - 1];
        tracks.push(notes.as_slice());
        let started = std::time::Instant::now();
        let read = to_salt(&smf(&tracks, 96), "x").unwrap();
        assert!(started.elapsed() < crate::test_limit(5.0), "{:?}", started.elapsed());
        assert_eq!(read.salt.matches("\ninstrument ").count(), 1, "parts without notes are left out");
        let too_many = smf(&vec![track.as_slice(); MAX_TRACKS + 1], 96);
        assert!(to_salt(&too_many, "x").err().is_some_and(|e| e.contains("more than 256 tracks")));
        // Every track's notes on its own channel: one part each, and a limit.
        let parts: Vec<Vec<(u32, Vec<u8>)>> =
            (0..MAX_PARTS + 1).map(|i| vec![(0, vec![0x90 | (i % 9) as u8, 60, 90]), (96, vec![0x80 | (i % 9) as u8, 60, 0])]).collect();
        let parts: Vec<Vec<(u32, &[u8])>> = parts.iter().map(|t| t.iter().map(|(d, b)| (*d, b.as_slice())).collect()).collect();
        let refs: Vec<&[(u32, &[u8])]> = parts.iter().map(|t| t.as_slice()).collect();
        assert!(to_salt(&smf(&refs, 96), "x").err().is_some_and(|e| e.contains("at most 128")));
        assert!(to_salt(&smf(&refs[..MAX_PARTS], 96), "x").is_ok());
    }

    #[test]
    fn test_pedal_bends_and_timing_are_reported() {
        // Pedal down, C4 for a beat, pedal up on beat 4: C4 sounds 3 beats. A bend, a
        // tempo change on beat 3, and a triplet note.
        let file = smf(
            &[&[
                (0, &[0xB0, 64, 127]),
                (0, &[0x90, 60, 90]),
                (96, &[0x80, 60, 0]),
                (0, &[0xE0, 0, 0x50]),
                (96, &meta(0x51, &[0x0F, 0x42, 0x40])),
                (96, &[0xB0, 64, 0]),
                (32, &[0x90, 64, 90]),
                (32, &[0x80, 64, 0]),
            ]],
            96,
        );
        let read = to_salt(&file, "x").unwrap();
        let r = &read.report;
        assert!(r.contains("sustain pedal held 1 notes"), "{}", r);
        assert!(r.contains("1 pitch bends"), "{}", r);
        assert!(r.contains("1 tempo changes in the middle of a bar"), "{}", r);
        assert!(r.contains("1 of 2 notes moved to the nearest sixteenth"), "{}", r);
        let notes = notes_of(&compile(&read.salt).song);
        assert_eq!(notes[0], (0, 12, 60), "{}", read.salt);
    }

    #[test]
    fn test_a_note_struck_again_keeps_its_length() {
        // A whole C4 with another C4 struck on beat 2: on, on, off, off would pair up
        // first in, first out and change both lengths.
        let song = compile(
            "section a
  piano wC4 |
  piano q_ qC4 h_ |
end_section
play a
",
        );
        let (bytes, _) = to_midi(&song.song, "x");
        let back = to_salt(&bytes, "x").unwrap();
        assert_eq!(notes_of(&compile(&back.salt).song), vec![(0, 4, 60), (4, 12, 60)], "{}", back.salt);
    }

    #[test]
    fn test_the_declared_key_goes_into_the_file() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/songs/chiptune_megabolt_stage.slt");
        let song = compile(&std::fs::read_to_string(path).unwrap());
        let (bytes, _) = to_midi(&song.song, "x");
        let first = read(&bytes).unwrap().tracks[0].iter().find_map(|e| match e.kind {
            Kind::Key(f, m) => Some((f, m)),
            _ => None,
        });
        assert_eq!(first, Some((1, true)), "E minor");
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/songs/jazz_late_train.slt");
        let (bytes, _) = to_midi(&compile(&std::fs::read_to_string(path).unwrap()).song, "x");
        assert!(to_salt(&bytes, "x").unwrap().salt.contains("key F major"));
    }

    #[test]
    fn test_the_key_is_guessed_from_the_notes() {
        // G harmonic minor, the tonic and fifth longest: G minor, with flats and an F#.
        let mut classes = [0f64; 12];
        for (pc, weight) in [(7, 8.0), (9, 2.0), (10, 4.0), (0, 2.0), (2, 6.0), (3, 2.0), (6, 2.0)] {
            classes[pc] = weight;
        }
        assert_eq!(guess_key(&classes), Some((-2, true)));
        let spelling = Spelling::of(Some((-2, true)));
        assert_eq!(note_name(70, spelling), "Bb4");
        assert_eq!(note_name(66, spelling), "F#4");
        // C major's scale: C major, all naturals.
        let mut classes = [0f64; 12];
        for (pc, weight) in [(0, 8.0), (2, 2.0), (4, 5.0), (5, 2.0), (7, 6.0), (9, 2.0), (11, 2.0)] {
            classes[pc] = weight;
        }
        assert_eq!(guess_key(&classes), Some((0, false)));
        assert_eq!(guess_key(&[0.0; 12]), None);
    }

    #[test]
    fn test_names_are_identifiers() {
        let mut names = Names::default();
        assert_eq!(identifier("Sweet Mys", &mut names), "sweet_mys");
        assert_eq!(identifier("Kick", &mut names), "part_kick");
        assert_eq!(identifier("8-bit", &mut names), "part_8_bit");
        assert_eq!(identifier("piano", &mut names), "piano");
        assert_eq!(identifier("piano", &mut names), "piano_2");
        assert_eq!(identifier("Piano", &mut names), "piano_3");
        // Names that read as notes (`E-Piano` is E then `-Piano`) get a word in front.
        for (track, want) in
            [("E-Piano", "part_e_piano"), ("S-Bass", "part_s_bass"), ("H.Organ", "part_h_organ"), ("e1", "part_e1"), ("Q", "part_q")]
        {
            let name = identifier(track, &mut names);
            assert_eq!(name, want);
            assert!(crate::parser::free_name(&name), "{}", name);
        }
    }
}
