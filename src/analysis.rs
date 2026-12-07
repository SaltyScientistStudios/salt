//! What a song sounds like, in words: for writing music without hearing it.
//!
//! - [`analyze`]: the arc (loudness by section), the chords that actually sound,
//!   clashes between parts, the melody (range, steps and leaps, rests, recurring
//!   motifs), registers, low end and brightness, timbres listening tests disliked,
//!   and sampled instruments that are out of tune.
//! - [`show_notes`]: one section bar by bar, as note names per part, with the chord.
//! - [`check_tuning`]: how far an instrument is from A440, and the `tune` to fix it.
//! - [`catalog`]: recommended sampled instruments that are installed.

use crate::music::{MusicEngine, NoteEvent, RenderedSong, Section, Wave};
use crate::sampler::{Envelope, Sampler, SamplerRef};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const SHARPS: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
const FLATS: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"];

thread_local! {
    /// Spell notes with flats (in flat keys) rather than sharps.
    static USE_FLATS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn pitch_name(pc: i32) -> &'static str {
    if USE_FLATS.with(|f| f.get()) {
        FLATS[pc.rem_euclid(12) as usize]
    } else {
        SHARPS[pc.rem_euclid(12) as usize]
    }
}

pub fn note_name(midi: i32) -> String {
    format!("{}{}", pitch_name(midi), midi.div_euclid(12) - 1)
}

/// The key the notes sound in (Krumhansl-Kessler profiles, weighted by length):
/// (tonic pitch class, minor?).
/// The key a section sounds in: (tonic pitch class, minor), from its notes.
pub fn section_key(engine: &MusicEngine, name: &str) -> Option<(i32, bool)> {
    detect_key(&parts_of(&engine.section_members(name)))
}

/// The key a section is declared in (`key` or `scale`), as the major or minor key
/// with the same key signature (D dorian is written as A minor, G mixolydian as C
/// major). None when the song declares no key for it.
pub fn declared_key(engine: &MusicEngine, name: &str) -> Option<(i32, bool)> {
    let scale = engine.declared_keys.get(name)?;
    let (shift, minor) = match scale.intervals.as_slice() {
        [0, 2, 4, 5, 7, 9, 11] | [0, 2, 4, 7, 9] => (0, false),
        [0, 2, 3, 5, 7, 8, 10] | [0, 2, 3, 5, 7, 8, 11] | [0, 3, 5, 7, 10] | [0, 3, 5, 6, 7, 10] => (0, true),
        [0, 2, 3, 5, 7, 9, 10] => (7, true),  // dorian
        [0, 1, 3, 5, 7, 8, 10] => (5, true),  // phrygian
        [0, 1, 3, 5, 6, 8, 10] => (10, true), // locrian
        [0, 2, 4, 6, 7, 9, 11] => (7, false), // lydian
        [0, 2, 4, 5, 7, 9, 10] => (5, false), // mixolydian
        _ => return None,
    };
    Some(((scale.root + shift).rem_euclid(12), minor))
}

/// The key signature of each section as the song plays (one per entry of
/// [`MusicEngine::arrangement`]): the key the song declares for it; else, for a
/// section long enough to be in a key of its own (8 bars or more), the key its notes
/// sound in; else the key before it. The song starts in the key of its first section
/// that is declared or long, or the key of all its notes.
pub fn written_keys(engine: &MusicEngine) -> Vec<Option<(i32, bool)>> {
    let arrangement = engine.arrangement();
    let long = |name: &str| engine.section_timing(name).is_some_and(|t| t.bars * t.loops.max(1) >= 8);
    let own = |name: &str| declared_key(engine, name).or_else(|| if long(name) { section_key(engine, name) } else { None });
    let mut key = arrangement.iter().find_map(|name| own(name)).or_else(|| song_key(engine));
    arrangement
        .iter()
        .map(|name| {
            key = own(name).or(key);
            key
        })
        .collect()
}

/// The key the whole song sounds in, each section counted as often as it plays.
pub fn song_key(engine: &MusicEngine) -> Option<(i32, bool)> {
    let mut hist = [0.0f64; 12];
    for name in engine.arrangement() {
        let loops = engine.section_timing(&name).map_or(1, |t| t.loops.max(1)) as f64;
        for p in parts_of(&engine.section_members(&name)) {
            for n in &p.notes {
                hist[n.midi.rem_euclid(12) as usize] += (n.end - n.start) * loops;
            }
        }
    }
    key_of_classes(&hist)
}

fn detect_key(parts: &[Part]) -> Option<(i32, bool)> {
    let mut hist = [0.0f64; 12];
    for p in parts {
        for n in &p.notes {
            hist[n.midi.rem_euclid(12) as usize] += n.end - n.start;
        }
    }
    key_of_classes(&hist)
}

/// The key a weighting of the 12 pitch classes (C first) fits best: (tonic, minor).
pub(crate) fn key_of_classes(hist: &[f64; 12]) -> Option<(i32, bool)> {
    const MAJOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
    const MINOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];
    if hist.iter().sum::<f64>() < 1e-6 {
        return None;
    }
    let correlate = |profile: &[f64; 12], tonic: usize| {
        let mean_h = hist.iter().sum::<f64>() / 12.0;
        let mean_p = profile.iter().sum::<f64>() / 12.0;
        let (mut num, mut dh, mut dp) = (0.0, 0.0, 0.0);
        for i in 0..12 {
            let h = hist[(i + tonic) % 12] - mean_h;
            let q = profile[i] - mean_p;
            num += h * q;
            dh += h * h;
            dp += q * q;
        }
        num / (dh * dp).sqrt().max(1e-12)
    };
    let mut best = (f64::MIN, 0i32, false);
    for tonic in 0..12 {
        for (minor, profile) in [(false, &MAJOR), (true, &MINOR)] {
            let r = correlate(profile, tonic);
            if r > best.0 {
                best = (r, tonic as i32, minor);
            }
        }
    }
    Some((best.1, best.2))
}

/// Flat keys: F Bb Eb Ab Db Gb major, D G C F Bb Eb minor.
fn key_uses_flats(tonic: i32, minor: bool) -> bool {
    let major_tonic = if minor { (tonic + 3) % 12 } else { tonic };
    matches!(major_tonic, 5 | 10 | 3 | 8 | 1 | 6)
}

fn key_name(tonic: i32, minor: bool) -> String {
    format!("{} {}", pitch_name(tonic), if minor { "minor" } else { "major" })
}

fn midi_of(frequency: f64) -> i32 {
    (69.0 + 12.0 * (frequency / 440.0).log2()).round() as i32
}

/// One note of one part, in beats from the section start.
#[derive(Clone)]
struct Note {
    start: f64,
    end: f64,
    midi: i32,
    velocity: f32,
}

struct Part {
    label: String,
    notes: Vec<Note>,
    /// Plays one note at a time (a melody or bass line) rather than chords.
    single: bool,
    sound: String,
    builtin: Option<Wave>,
    /// The sampled instrument it plays (None for built-in sounds).
    source: Option<PathBuf>,
}

fn parts_of(members: &[&Section]) -> Vec<Part> {
    let mut parts = Vec::new();
    for member in members {
        if member.notes.is_empty() {
            continue;
        }
        let mut notes: Vec<Note> = member
            .notes
            .iter()
            .map(|n: &NoteEvent| Note { start: n.start, end: n.start + n.duration, midi: midi_of(n.frequency), velocity: n.velocity })
            .collect();
        notes.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap());
        let together = notes.windows(2).filter(|w| (w[0].start - w[1].start).abs() < 1e-6).count();
        let first = &member.notes[0];
        let sound = match &first.sampler {
            Some(s) => match crate::soundfont::split(&s.0.source) {
                (file, Some(preset)) => {
                    format!("{}#{}", file.file_stem().map(|f| f.to_string_lossy().to_string()).unwrap_or_default(), preset)
                }
                _ => s.0.source.file_stem().map(|f| f.to_string_lossy().to_string()).unwrap_or_default(),
            },
            None => format!("built-in {}", first.wave.name()),
        };
        parts.push(Part {
            label: member.label.clone().unwrap_or_else(|| "notes".to_string()),
            single: (together as f64) < 0.1 * notes.len() as f64,
            notes,
            sound,
            builtin: if first.sampler.is_none() { Some(first.wave) } else { None },
            source: first.sampler.as_ref().map(|s| s.0.source.clone()),
        });
    }
    parts
}

/// The melody: the highest part that plays one note at a time.
/// The part carrying the tune: a single line that sounds through a good part of the
/// section, scored by register (tunes sit high), marked loudness (writers mark the
/// tune up) and note length (tunes hold notes; arpeggios and ostinatos move in
/// short ones).
fn melody_index(parts: &[Part]) -> Option<usize> {
    let score = |p: &Part| {
        let mut m: Vec<i32> = p.notes.iter().map(|n| n.midi).collect();
        m.sort();
        let median = m[m.len() / 2] as f64;
        let velocity = p.notes.iter().map(|n| n.velocity as f64).sum::<f64>() / p.notes.len() as f64;
        let length = p.notes.iter().map(|n| n.end - n.start).sum::<f64>() / p.notes.len() as f64;
        0.6 * median + 0.5 * velocity + 4.0 * length.max(0.125).log2()
    };
    // A tune sounds for a good part of the section; a few answering notes do not count.
    let span = parts.iter().flat_map(|p| p.notes.iter().map(|n| n.end)).fold(0.0f64, f64::max).max(1e-9);
    let coverage = |p: &Part| p.notes.iter().map(|n| n.end - n.start).sum::<f64>() / span;
    parts
        .iter()
        .enumerate()
        .filter(|(_, p)| p.single && p.notes.len() >= 4 && coverage(p) >= 0.25)
        .max_by(|a, b| score(a.1).partial_cmp(&score(b.1)).unwrap())
        .map(|(i, _)| i)
}

// ---- balance -------------------------------------------------------------------

/// How loud each part is in each section, so a mix can be balanced by numbers.
pub struct PartLevels {
    /// The sections as they play (a section played twice appears twice).
    pub sections: Vec<String>,
    /// Each part (an instrument line's instrument, or "drums") and its level in each
    /// section as it plays: RMS dB relative to the loudest part anywhere (0), None
    /// when it is silent there.
    pub parts: Vec<(String, Vec<Option<f64>>)>,
}

/// Render the song once per part with every other part silent (no normalising,
/// reverb or ducking, so the parts compare), four parts at a time.
pub fn part_levels(engine: &MusicEngine) -> PartLevels {
    let mut names: Vec<String> =
        engine.sections.values().filter_map(|s| s.label.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    if engine.sections.values().any(|s| !s.instrument_events.is_empty()) {
        names.push("drums".to_string());
    }
    let rate = 22_050;
    let options = crate::music::RenderOptions { seamless_loop: false, normalize: false, sections: None, layer: None, stereo: false };
    let measure = |part: &str| -> (Vec<String>, Vec<Option<f64>>) {
        let mut song = engine.clone();
        song.reverb = 0.0;
        song.room = None;
        song.sidechain = 0.0;
        for s in song.sections.values_mut() {
            if part == "drums" || s.label.as_deref() != Some(part) {
                for n in s.notes.iter_mut() {
                    n.volume = 0.0;
                }
            }
            if part != "drums" {
                s.instrument_events.clear();
            }
        }
        let rendered = song.render_with(rate, &options);
        let mono = rendered.mono();
        // A part that does not play in a section is silent there, even while the
        // previous section's last notes ring on into it.
        let plays = |section: &str| {
            engine.section_members(section).iter().any(|m| {
                if part == "drums" {
                    !m.instrument_events.is_empty()
                } else {
                    m.label.as_deref() == Some(part) && m.notes.iter().any(|n| n.volume > 0.0)
                }
            })
        };
        rendered
            .timeline
            .iter()
            .map(|t| {
                let a = ((t.start * rate as f64) as usize).min(mono.len());
                let b = ((t.end * rate as f64) as usize).min(mono.len());
                let rms = (mono[a..b].iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / (b - a).max(1) as f64).sqrt();
                (t.section.clone(), (rms > 1e-6 && plays(&t.section)).then(|| 20.0 * rms.log10()))
            })
            .unzip()
    };
    let mut results: Vec<(Vec<String>, Vec<Option<f64>>)> = Vec::new();
    for chunk in names.chunks(4) {
        let done: Vec<_> = std::thread::scope(|scope| {
            let handles: Vec<_> = chunk.iter().map(|part| scope.spawn(|| measure(part))).collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        results.extend(done);
    }
    let top = results.iter().flat_map(|r| r.1.iter().flatten().copied()).fold(f64::MIN, f64::max);
    let sections = results.first().map(|r| r.0.clone()).unwrap_or_default();
    let parts = names
        .into_iter()
        .zip(results)
        .map(|(name, (_, levels))| (name, levels.into_iter().map(|l| l.map(|db| db - top)).collect()))
        .collect();
    PartLevels { sections, parts }
}

/// The levels as a table: parts down, sections across.
pub fn levels_table(levels: &PartLevels) -> String {
    let mut out = String::from("MIX LEVELS (dB, 0 = the loudest part anywhere; - = silent)\n");
    let _ = write!(out, "{:<12}", "");
    for s in &levels.sections {
        let _ = write!(out, "{:>11}", s.chars().take(10).collect::<String>());
    }
    out.push('\n');
    for (name, row) in &levels.parts {
        let _ = write!(out, "{:<12}", name.chars().take(11).collect::<String>());
        for l in row {
            match l {
                Some(db) => {
                    let _ = write!(out, "{:>11.1}", db);
                }
                None => {
                    let _ = write!(out, "{:>11}", "-");
                }
            }
        }
        out.push('\n');
    }
    out
}

/// What the levels say about the mix, measured against each section's melody: parts
/// that bury the tune, parts too quiet to hear, an ending louder than the climax.
pub fn balance_notes(engine: &MusicEngine, levels: &PartLevels) -> Vec<String> {
    let mut notes = Vec::new();
    let level = |part: &str, index: usize| levels.parts.iter().find(|p| p.0 == part).and_then(|p| p.1[index]);
    let mut done = std::collections::HashSet::new();
    for (index, name) in levels.sections.iter().enumerate() {
        if !done.insert(name.clone()) {
            continue;
        }
        let parts = parts_of(&engine.section_members(name));
        let Some(melody) = melody_index(&parts).map(|i| &parts[i]) else { continue };
        // Parts that double the tune (the same notes at the same times, in any octave)
        // are the tune too; together they are as loud as their summed power.
        let doubles = |p: &Part| {
            let hits = melody
                .notes
                .iter()
                .filter(|m| p.notes.iter().any(|n| (n.start - m.start).abs() < 1e-3 && (n.midi - m.midi).rem_euclid(12) == 0))
                .count();
            hits as f64 >= 0.6 * melody.notes.len() as f64
        };
        let tune_parts: Vec<String> = parts
            .iter()
            .filter(|p| p.label == melody.label || (p.single && doubles(p)))
            .map(|p| p.label.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let power: f64 = tune_parts.iter().filter_map(|l| level(l, index)).map(|db| 10f64.powf(db / 10.0)).sum();
        let tune_name = tune_parts.join(" + ");
        if power <= 0.0 {
            if levels.parts.iter().any(|p| p.1[index].is_some()) {
                notes.push(format!("{}: the melody ({}) makes no sound here: check its `volume` and its instrument", name, tune_name));
            }
            continue;
        }
        let tune = 10.0 * power.log10();
        // The bass: the lowest part that plays a line (not a few timpani strokes).
        let median = |p: &Part| {
            let mut m: Vec<i32> = p.notes.iter().map(|n| n.midi).collect();
            m.sort();
            m[m.len() / 2]
        };
        let bass = parts
            .iter()
            .filter(|p| p.single && p.notes.len() >= 8 && !tune_parts.contains(&p.label))
            .min_by_key(|p| median(p))
            .filter(|p| median(p) < 50)
            .map(|p| p.label.clone());
        let mut seen_labels = std::collections::HashSet::new();
        for p in parts.iter().filter(|p| !tune_parts.contains(&p.label)) {
            if !seen_labels.insert(p.label.clone()) {
                continue;
            }
            let Some(db) = level(&p.label, index) else { continue };
            let is_bass = bass.as_deref() == Some(p.label.as_str());
            let (limit, advice) = if is_bass {
                (5.0, "a bass sits best no more than about 5 dB over the tune")
            } else if p.single {
                (1.0, "a counter-line sits best under the tune")
            } else {
                (-2.0, "chords and pads sit best a few dB under the tune")
            };
            if db > tune + limit {
                let gap = db - tune;
                notes.push(format!(
                    "{}: {} is {} the melody ({}); {}: lower its `volume`",
                    name,
                    p.label,
                    if gap > 0.5 {
                        format!("{:.0} dB above", gap)
                    } else if gap < -0.5 {
                        format!("only {:.0} dB under", -gap)
                    } else {
                        "as loud as".to_string()
                    },
                    tune_name,
                    advice
                ));
            }
        }
        if let Some(drums) = level("drums", index) {
            if drums > tune + 3.0 {
                notes.push(format!(
                    "{}: the drums are {:.0} dB above the melody ({}): raise the tune's `volume` or thin the drums",
                    name,
                    drums - tune,
                    tune_name
                ));
            }
        }
        // Parts so far under the loudest that nobody will hear them.
        let loudest = levels.parts.iter().filter_map(|p| p.1[index]).fold(f64::MIN, f64::max);
        for (part, row) in &levels.parts {
            if let Some(db) = row[index] {
                if db < loudest - 25.0 && db > -150.0 && parts.iter().any(|p| &p.label == part) {
                    notes.push(format!(
                        "{}: {} is {:.0} dB under the loudest part and will barely be heard: raise its `volume` or leave it out",
                        name,
                        part,
                        loudest - db
                    ));
                }
            }
        }
    }
    notes
}

/// The BALANCE block of a report: what the levels say, or that the mix is balanced.
pub fn balance_report(engine: &MusicEngine, levels: &PartLevels) -> String {
    let notes = balance_notes(engine, levels);
    let mut out = String::from("BALANCE (each part measured on its own, against the section's melody)\n");
    if notes.is_empty() {
        out.push_str("  the melody leads in every section; no part is buried\n");
    }
    for n in notes {
        let _ = writeln!(out, "  ! {}", n);
    }
    out
}

// ---- groove --------------------------------------------------------------------

/// Every drum hit of a section, as (drum, position in beats from the section's
/// start), patterns repeated to fill the section as they play.
fn drum_hits(members: &[&Section], beats_per_bar: f64, bars: usize) -> Vec<(String, f64, f32)> {
    let section_beats = bars as f64 * beats_per_bar;
    let mut hits = Vec::new();
    for member in members {
        for (drum, events) in &member.instrument_events {
            let gains = member.instrument_gains.get(drum);
            // Each drum line repeats over its own written bars, as it plays.
            let periods = crate::music::drum_hit_bars(member, drum);
            for (k, &(beat, division)) in events.iter().enumerate() {
                let offset = (beat - 1.0) * beats_per_bar / division.max(1.0);
                let gain = gains.and_then(|g| g.get(k)).copied().unwrap_or(1.0);
                let pattern_beats = periods.get(k).copied().unwrap_or(1) as f64 * beats_per_bar;
                let mut start = 0.0;
                while start + offset < section_beats - 1e-9 {
                    hits.push((drum.clone(), start + offset, gain));
                    start += pattern_beats.max(beats_per_bar);
                }
            }
        }
    }
    hits
}

/// Groove numbers for a section: how many different grooves its drums play (bars
/// other than each 4-bar phrase's last, which holds the fill), and what
/// share of the kicks have a bass note starting with them. None when it has no
/// drums (or no kick and bass for the share).
fn groove_numbers(members: &[&Section], parts: &[Part], beats_per_bar: f64, bars: usize) -> (Option<usize>, Option<(f64, usize)>) {
    let hits = drum_hits(members, beats_per_bar, bars);
    if hits.is_empty() {
        return (None, None);
    }
    let mut patterns: Vec<Vec<(String, i64, i64)>> = vec![Vec::new(); bars];
    for (drum, at, gain) in &hits {
        let bar = ((at / beats_per_bar).floor() as usize).min(bars.saturating_sub(1));
        let within = ((at - bar as f64 * beats_per_bar) * 12.0).round() as i64;
        patterns[bar].push((drum.clone(), within, (gain * 4.0).round() as i64));
    }
    for p in patterns.iter_mut() {
        p.sort();
    }
    // Grooves: the bars that are not the last of a 4-bar phrase (those hold the fills).
    let distinct =
        patterns.iter().enumerate().filter(|(i, _)| bars < 4 || i % 4 != 3).map(|(_, p)| p).collect::<std::collections::HashSet<_>>().len();
    let median = |p: &Part| {
        let mut m: Vec<i32> = p.notes.iter().map(|n| n.midi).collect();
        m.sort();
        m[m.len() / 2]
    };
    let bass = parts.iter().filter(|p| p.single && p.notes.len() >= 8).min_by_key(|p| median(p)).filter(|p| median(p) < 50);
    let kicks: Vec<f64> = hits.iter().filter(|h| h.0 == "kick").map(|h| h.1).collect();
    let lock = bass.filter(|_| kicks.len() >= 8).map(|b| {
        let with_bass = kicks.iter().filter(|k| b.notes.iter().any(|n| (n.start - **k).abs() < 0.13)).count();
        (with_bass as f64 / kicks.len() as f64, kicks.len())
    });
    (Some(distinct), lock)
}

// ---- chords --------------------------------------------------------------------

const CHORDS: [(&str, &[i32]); 14] = [
    ("", &[0, 4, 7]),
    ("m", &[0, 3, 7]),
    ("7", &[0, 4, 7, 10]),
    ("maj7", &[0, 4, 7, 11]),
    ("m7", &[0, 3, 7, 10]),
    ("dim", &[0, 3, 6]),
    ("m7b5", &[0, 3, 6, 10]),
    ("aug", &[0, 4, 8]),
    ("sus4", &[0, 5, 7]),
    ("sus2", &[0, 2, 7]),
    ("6", &[0, 4, 7, 9]),
    ("m6", &[0, 3, 7, 9]),
    ("add9", &[0, 2, 4, 7]),
    ("5", &[0, 7]),
];

/// The chord sounding between beats `from` and `to`: pitch classes weighted by how
/// long they sound (the melody counts half, since it carries passing notes).
fn chord_at(parts: &[Part], melody: Option<usize>, from: f64, to: f64) -> Option<(String, Vec<i32>)> {
    let mut weight = [0.0f64; 12];
    let mut bass: Option<(i32, f64)> = None;
    let span = to - from;
    for (i, part) in parts.iter().enumerate() {
        let factor = if Some(i) == melody { 0.5 } else { 1.0 };
        for n in &part.notes {
            let overlap = n.end.min(to) - n.start.max(from);
            if overlap <= 0.05 {
                continue;
            }
            weight[n.midi.rem_euclid(12) as usize] += overlap * factor;
            // The bass: the lowest note that holds for a good part of the window.
            if overlap >= 0.4 * span && bass.is_none_or(|(m, _)| n.midi < m) {
                bass = Some((n.midi, overlap));
            }
        }
    }
    let total: f64 = weight.iter().sum();
    if total < 0.1 {
        return None;
    }
    let bass_pc = bass.map(|(m, _)| m.rem_euclid(12));
    let present = weight.iter().filter(|w| **w > 0.05 * total).count();
    let mut best = (f64::MIN, 0i32, 0usize);
    for root in 0..12 {
        for (k, (kind, intervals)) in CHORDS.iter().enumerate() {
            // A bare fifth only when nothing else is sounding.
            if *kind == "5" && present > 2 {
                continue;
            }
            let tones: Vec<usize> = intervals.iter().map(|i| ((root + i) % 12) as usize).collect();
            let inside: f64 = tones.iter().map(|t| weight[*t]).sum();
            let outside = total - inside;
            let mut score = inside - 0.7 * outside;
            // Every tone of the chord should actually be there (thirds above all).
            let missing = tones.iter().filter(|t| weight[**t] < 0.05 * total).count();
            score -= missing as f64 * 0.25 * total;
            if bass_pc == Some(root) {
                score += 0.25 * total;
            }
            score -= (intervals.len() as f64 - 3.0).max(0.0) * 0.06 * total;
            if score > best.0 {
                best = (score, root, k);
            }
        }
    }
    let (_, root, k) = best;
    let mut name = format!("{}{}", pitch_name(root), CHORDS[k].0);
    if let Some(b) = bass_pc {
        if b != root {
            name = format!("{}/{}", name, pitch_name(b));
        }
    }
    Some((name, CHORDS[k].1.iter().map(|i| (root + i) % 12).collect()))
}

/// Chord changes per bar, read per half bar (whole bars in 3/4): "Dm" or "Gm C(3)"
/// (the beat a change happens on).
fn bar_chords(parts: &[Part], melody: Option<usize>, bar: usize, beats_per_bar: f64) -> String {
    let start = bar as f64 * beats_per_bar;
    let halves = (beats_per_bar - 3.0).abs() > 1e-6 && beats_per_bar >= 2.0;
    let windows: Vec<(f64, f64)> = if halves {
        let half = beats_per_bar / 2.0;
        vec![(0.0, half), (half, beats_per_bar)]
    } else {
        vec![(0.0, beats_per_bar)]
    };
    let mut out: Vec<String> = Vec::new();
    let mut last = String::new();
    for (a, b) in windows {
        let name = chord_at(parts, melody, start + a, start + b).map(|c| c.0).unwrap_or_else(|| "-".to_string());
        if name != last {
            out.push(if a == 0.0 { name.clone() } else { format!("{}({})", name, fmt_beat(a + 1.0)) });
            last = name;
        }
    }
    out.join(" ")
}

fn place(beat: f64, beats_per_bar: f64) -> String {
    let bar = (beat / beats_per_bar + 1e-9).floor();
    let within = beat - bar * beats_per_bar + 1.0;
    if (within - within.round()).abs() < 1e-6 {
        format!("bar {} beat {}", bar as usize + 1, within.round() as usize)
    } else {
        format!("bar {} beat {:.2}", bar as usize + 1, within)
    }
}

// ---- melody ----------------------------------------------------------------------

struct MelodyStats {
    lo: i32,
    hi: i32,
    steps: f64,
    largest_leap: i32,
    longest_rest: f64,
    motif: Option<(Vec<i32>, usize, f64)>,
}

fn melody_stats(notes: &[Note]) -> MelodyStats {
    let lo = notes.iter().map(|n| n.midi).min().unwrap_or(0);
    let hi = notes.iter().map(|n| n.midi).max().unwrap_or(0);
    let intervals: Vec<i32> = notes.windows(2).map(|w| w[1].midi - w[0].midi).collect();
    let steps = intervals.iter().filter(|i| i.abs() <= 2).count() as f64 / intervals.len().max(1) as f64;
    let largest_leap = intervals.iter().map(|i| i.abs()).max().unwrap_or(0);
    let longest_rest = notes.windows(2).map(|w| w[1].start - w[0].end).fold(0.0f64, f64::max);
    // The most frequent 4-note shape (three intervals), counted where it starts.
    let mut shapes: HashMap<Vec<i32>, (usize, f64)> = HashMap::new();
    for (i, w) in intervals.windows(3).enumerate() {
        if w.iter().all(|x| *x == 0) {
            continue;
        }
        let entry = shapes.entry(w.to_vec()).or_insert((0, notes[i].start));
        entry.0 += 1;
    }
    // Ties go to the shape heard first (then the smaller shape), so every run says the same.
    let motif = shapes
        .into_iter()
        .filter(|(_, (n, _))| *n >= 2)
        .max_by(|(ka, (na, ta)), (kb, (nb, tb))| na.cmp(nb).then(tb.total_cmp(ta)).then(kb.cmp(ka)))
        .map(|(k, (n, at))| (k, n, at));
    MelodyStats { lo, hi, steps, largest_leap, longest_rest, motif }
}

// ---- audio measures -----------------------------------------------------------------

/// (loudness dB, share of energy below 150 Hz, share above 5 kHz) of a slice.
fn measures(samples: &[f32], sample_rate: u32) -> (f64, f64, f64) {
    if samples.is_empty() {
        return (-120.0, 0.0, 0.0);
    }
    let sr = sample_rate as f64;
    let low_k = 1.0 - (-2.0 * std::f64::consts::PI * 150.0 / sr).exp();
    let high_k = (-2.0 * std::f64::consts::PI * 5000.0 / sr).exp();
    let (mut low, mut px, mut py, mut qx, mut qy) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut total, mut low_e, mut high_e) = (0.0f64, 0.0f64, 0.0f64);
    for s in samples {
        let x = *s as f64;
        total += x * x;
        low += low_k * (x - low);
        low_e += low * low;
        // Two one-pole high-passes at 5 kHz.
        let h1 = high_k * (py + x - px);
        px = x;
        py = h1;
        let h2 = high_k * (qy + h1 - qx);
        qx = h1;
        qy = h2;
        high_e += h2 * h2;
    }
    let rms = (total / samples.len() as f64).sqrt();
    let db = if rms > 1e-9 { 20.0 * rms.log10() } else { -120.0 };
    (db, 100.0 * low_e / total.max(1e-12), 100.0 * high_e / total.max(1e-12))
}

// ---- tuning --------------------------------------------------------------------------

/// Cents away from the written pitch when `sampler` plays `midi` (positive: sharp).
fn measure_cents(sampler: &SamplerRef, midi: i32) -> Option<f64> {
    let sr = 48_000u32;
    let expected = 440.0 * 2f64.powf((midi as f64 - 69.0) / 12.0);
    let audio = sampler.render(expected, 1.3, 1.0, 80, Envelope::default(), sr);
    let period = sr as f64 / expected;
    let window = (0.08 * sr as f64).max(period * 4.0) as usize;
    let mut estimates = Vec::new();
    // Early windows too: plucked notes (guitar, bass, harp) fade quickly.
    for t in [0.08, 0.16, 0.25, 0.45, 0.65, 0.85] {
        let start = (t * sr as f64) as usize;
        if start + window + (period * 1.1) as usize >= audio.len() {
            continue;
        }
        let seg = &audio[start..start + window];
        let energy: f64 = seg.iter().map(|s| (*s as f64).powi(2)).sum();
        if energy < 1e-6 {
            continue;
        }
        let ac = |lag: usize| -> f64 { (0..window).map(|i| seg[i] as f64 * audio[start + i + lag] as f64).sum::<f64>() / energy };
        let (lo, hi) = ((period * 0.94) as usize, (period * 1.06).ceil() as usize);
        let (mut best_lag, mut best) = (lo, f64::MIN);
        for lag in lo..=hi {
            let v = ac(lag);
            if v > best {
                best = v;
                best_lag = lag;
            }
        }
        if best < 0.5 || best_lag <= lo || best_lag >= hi {
            continue;
        }
        let (y0, y1, y2) = (ac(best_lag - 1), best, ac(best_lag + 1));
        let denom = y0 - 2.0 * y1 + y2;
        let lag = best_lag as f64 + if denom.abs() > 1e-12 { 0.5 * (y0 - y2) / denom } else { 0.0 };
        estimates.push(1200.0 * ((sr as f64 / lag) / expected).log2());
    }
    if estimates.is_empty() {
        return None;
    }
    estimates.sort_by(|a, b| a.partial_cmp(b).unwrap());
    Some(estimates[estimates.len() / 2])
}

/// A few A's across the instrument's range.
fn test_notes(sampler: &Sampler) -> Vec<i32> {
    let lo = sampler.zones.iter().map(|z| z.lo.max(z.root - 12)).min().unwrap_or(48).max(24);
    let hi = sampler.zones.iter().map(|z| z.hi.min(z.root + 12)).max().unwrap_or(84).min(108);
    let mut notes: Vec<i32> = (lo..=hi).filter(|m| m.rem_euclid(12) == 9).collect();
    if notes.len() > 3 {
        let mid = notes.len() / 2;
        notes = vec![notes[mid - 1], notes[mid], notes[mid + 1]];
    }
    if notes.is_empty() {
        notes.push(((lo + hi) / 2).max(lo));
    }
    notes
}

/// Median cents off over a few notes. None when there is no clear pitch
/// (percussion, bells) or the notes disagree too much to trust a single `tune`.
fn instrument_cents(sampler: &SamplerRef) -> Option<f64> {
    let mut found: Vec<f64> = test_notes(&sampler.0).into_iter().filter_map(|m| measure_cents(sampler, m)).collect();
    if found.is_empty() {
        return None;
    }
    found.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let spread = found.last().unwrap() - found[0];
    if found.len() < 2 || spread > 15.0 {
        return None;
    }
    Some(found[found.len() / 2])
}

/// What a measurement of an instrument found: the keys it covers, how many notes it
/// was sampled at, and how far off it plays (cents, None when it has no clear pitch).
#[derive(Debug, Clone, PartialEq)]
pub struct Measured {
    pub lo: i32,
    pub hi: i32,
    pub roots: usize,
    pub cents: Option<f64>,
}

/// Measure an instrument without keeping it loaded: for scanning many at once.
pub fn measure_instrument(path: &Path) -> Result<Measured, String> {
    let sampler = Arc::new(Sampler::load_uncached(path)?);
    if sampler.zones.is_empty() {
        return Err(format!("{} has no zones", path.display()));
    }
    let lo = sampler.zones.iter().map(|z| z.lo).min().unwrap_or(0);
    let hi = sampler.zones.iter().map(|z| z.hi).max().unwrap_or(0);
    let mut roots: Vec<i32> = sampler.zones.iter().map(|z| z.root).collect();
    roots.sort_unstable();
    roots.dedup();
    let cents = instrument_cents(&SamplerRef(sampler, 0.0));
    Ok(Measured { lo, hi, roots: roots.len(), cents })
}

/// Measure an instrument file's tuning and say what `tune` fixes it.
pub fn check_tuning(path: &Path) -> Result<String, String> {
    let sampler = Sampler::load(path)?;
    let plain = SamplerRef(sampler.clone(), 0.0);
    // A single sound file covers every key from its root: C4, unless its name says
    // its note. Hear the note it really holds, so a misnamed file is told to rename.
    if let [zone] = sampler.zones.as_slice() {
        if zone.lo == 0 && zone.hi == 127 {
            let rate = 48_000;
            let at_root = 440.0 * 2f64.powf((zone.root as f64 - 69.0) / 12.0);
            let audio = plain.render(at_root, 1.3, 1.0, 80, Envelope::default(), rate);
            if let Some(heard) = crate::listen::steady_pitch(&audio, rate) {
                if (heard - zone.root as f64).abs() >= 0.5 {
                    let note = heard.round() as i32;
                    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                    return Ok(format!(
                        "{}\n  salt plays this file as {} (a single sound file is taken as C4 unless its name says its note), but it sounds as {} ({:+.0} cents).\nRename it by the note it holds, e.g. {}_{}{}, and every key plays in tune; then check it again for any `tune`.",
                        path.display(),
                        note_name(zone.root),
                        note_name(note),
                        (heard - note as f64) * 100.0,
                        stem,
                        note_name(note),
                        ext
                    ));
                }
            }
        }
    }
    let mut lines = Vec::new();
    for midi in test_notes(&sampler) {
        match measure_cents(&plain, midi) {
            Some(c) => lines.push(format!("  {}: {:+.0} cents", note_name(midi), c)),
            None => lines.push(format!("  {}: no clear pitch", note_name(midi))),
        }
    }
    let verdict = match instrument_cents(&plain) {
        Some(c) if c.abs() < 6.0 => format!("In tune ({:+.0} cents): no `tune` needed.", c),
        Some(c) => format!("{:+.0} cents off: add `tune {:+.0}` to its instrument line.", c, -c),
        None => "No single answer: the notes disagree, or the sound has no clear pitch (drums, bells, noise). Leave `tune` off unless one register sounds wrong.".to_string(),
    };
    Ok(format!("{}\n{}\n{}", path.display(), lines.join("\n"), verdict))
}

// ---- the report ------------------------------------------------------------------------

fn top_sections(engine: &MusicEngine) -> Vec<String> {
    let mut seen = Vec::new();
    for name in engine.arrangement() {
        if !seen.contains(&name) {
            seen.push(name);
        }
    }
    seen
}

/// Each section's loudness as it plays (a section played twice appears twice), in dB.
pub fn section_loudness(song: &RenderedSong) -> Vec<(String, f64)> {
    let sr = song.sample_rate as f64;
    let mono = song.mono();
    song.timeline
        .iter()
        .map(|entry| {
            let a = ((entry.start * sr) as usize).min(mono.len());
            let b = ((entry.end * sr) as usize).min(mono.len());
            (entry.section.clone(), measures(&mono[a..b], song.sample_rate).0)
        })
        .collect()
}

/// For each section, the part that carries its tune (None when no part does).
pub fn tune_parts(engine: &MusicEngine) -> Vec<(String, Option<String>)> {
    top_sections(engine)
        .into_iter()
        .map(|name| {
            let members = engine.section_members(&name);
            let parts = parts_of(&members);
            let tune = melody_index(&parts).map(|i| parts[i].label.clone());
            (name, tune)
        })
        .collect()
}

/// Built-in sounds listening tests found grating, with what to use instead.
fn timbre_warning(wave: Wave, short_notes: bool) -> Option<&'static str> {
    match wave {
        Wave::Overdrive => {
            Some("built-in overdrive was rated grating: use a sampled clean guitar (Logic's Vintage Strat) with `drive 0.4-0.7`")
        }
        Wave::Vibes => Some("built-in vibes were rated grating: try a sampled celesta, glockenspiel or marimba"),
        Wave::Bell => Some("built-in bell was rated grating: try a sampled glockenspiel, celesta or tubular bells"),
        Wave::Guitar => Some("built-in guitar was rated awful: use a sampled guitar (Logic's Vintage Strat or Acoustic Guitar)"),
        Wave::Brass if short_notes => {
            Some("short built-in brass notes (stabs) were rated grating: use sampled horns or trumpets, with longer notes")
        }
        _ => None,
    }
}

pub fn analyze(engine: &MusicEngine, rendered: Option<&RenderedSong>) -> String {
    let mut out = String::new();
    let sections = top_sections(engine);

    // The arc.
    if let Some(song) = rendered {
        let sr = song.sample_rate as f64;
        let mono = song.mono();
        let mut rows = Vec::new();
        for entry in &song.timeline {
            let a = ((entry.start * sr) as usize).min(mono.len());
            let b = ((entry.end * sr) as usize).min(mono.len());
            let (db, low, high) = measures(&mono[a..b], song.sample_rate);
            rows.push((entry.section.clone(), entry.start, db, low, high));
        }
        let _ = writeln!(out, "ARC (loudness of each section as it plays; the whole song is normalised)");
        for (name, start, db, low, high) in &rows {
            let bar = "#".repeat(((db + 45.0).max(0.0) / 1.5) as usize);
            let _ = writeln!(
                out,
                "  {:>5}  {:<18} {:>6.1} dB  low {:>3.0}%  bright {:>4.2}%  {}",
                format!("{}:{:02}", (*start as usize) / 60, (*start as usize) % 60),
                name,
                db,
                low,
                high,
                bar
            );
        }
        if rows.len() >= 3 {
            let loudest = rows.iter().enumerate().max_by(|a, b| a.1 .2.partial_cmp(&b.1 .2).unwrap()).map(|(i, _)| i).unwrap();
            let max = rows[loudest].2;
            let min = rows.iter().map(|r| r.2).fold(f64::MAX, f64::min);
            let mut notes = Vec::new();
            if (loudest as f64) < 0.45 * rows.len() as f64 {
                notes.push(format!(
                    "the loudest section ('{}') comes early: songs that build towards a late climax scored better",
                    rows[loudest].0
                ));
            }
            if max - min < 4.0 {
                notes
                    .push(format!("only {:.1} dB between the quietest and loudest sections: the song barely changes in energy", max - min));
            }
            if rows[0].2 > rows.get(1).map_or(f64::MIN, |r| r.2) + 1.0 {
                notes.push("the intro is louder than what follows it".to_string());
            }
            let mut sorted: Vec<f64> = rows.iter().map(|r| r.2).collect();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let median = sorted[sorted.len() / 2];
            if max - median > 6.0 {
                notes.push(format!(
                    "the climax ('{}') is {:.0} dB over the song's typical level: in listening tests climaxes that jump out like that sounded too loud; keep it within about 6 dB (lower the big parts' `volume`, or build the sections before it up)",
                    rows[loudest].0,
                    max - median
                ));
            }
            if loudest + 1 == rows.len() {
                notes.push(format!("the song ends at its loudest ('{}'): in listening tests endings that stay loud sounded too much; follow the climax with a quieter ending", rows[loudest].0));
            }
            if let (Some(first), Some(second)) = (rows.first(), rows.get(1)) {
                if second.2 - first.2 > 9.0 {
                    notes.push(format!(
                        "the intro is {:.0} dB quieter than the next section: it may sound like nothing is happening",
                        second.2 - first.2
                    ));
                }
            }
            if notes.is_empty() {
                let _ = writeln!(out, "  arc: builds to '{}' ({:.1} dB range)", rows[loudest].0, max - min);
            } else {
                for n in notes {
                    let _ = writeln!(out, "  ! {}", n);
                }
            }
        }
        let _ = writeln!(out);
    }

    // Sections.
    let mut tuning_checked: HashMap<(usize, i64), Option<f64>> = HashMap::new();
    let mut tuning_notes: Vec<String> = Vec::new();
    let mut timbre_notes: Vec<String> = Vec::new();
    let avoided = avoided_sounds();
    // Ordered, so the recurring figures come out the same way every run.
    let mut song_motifs: std::collections::BTreeMap<Vec<i32>, Vec<String>> = std::collections::BTreeMap::new();
    for name in &sections {
        let Some(timing) = engine.section_timing(name) else { continue };
        let members = engine.section_members(name);
        let parts = parts_of(&members);
        let bpb = timing.beats_per_bar;
        let bars = timing.bars;
        let drums: Vec<String> = members
            .iter()
            .flat_map(|m| m.instrument_events.keys().cloned())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let _ = writeln!(
            out,
            "SECTION {} ({} bars, {:.0} bpm{}{})",
            name,
            bars,
            timing.bpm,
            if drums.is_empty() { String::new() } else { format!(", drums: {}", drums.join(" ")) },
            if parts.is_empty() { ", no pitched parts" } else { "" }
        );
        if parts.is_empty() {
            let _ = writeln!(out);
            continue;
        }
        let melody = melody_index(&parts);
        let key = detect_key(&parts);
        let (drum_bars, kick_lock) = groove_numbers(&members, &parts, bpb, bars);
        if let Some(distinct) = drum_bars {
            let _ = writeln!(
                out,
                "  groove: {} drum groove{} (fill bars aside){}",
                distinct,
                if distinct == 1 { "" } else { "s" },
                kick_lock.map_or(String::new(), |(share, kicks)| format!(
                    "; {:.0}% of the {} kicks have a bass note with them",
                    share * 100.0,
                    kicks
                ))
            );
            if bars >= 8 && distinct * 8 <= bars {
                let _ = writeln!(
                    out,
                    "  ! the drums play {} groove{} in {} bars (fills aside): that sounds static; vary them inside the section (busier or open hats in the second half, a kick variation in bar 3 of a phrase, ghost notes on the snare)",
                    distinct,
                    if distinct == 1 { "" } else { "s" },
                    bars
                );
            }
            if let Some((share, _)) = kick_lock {
                if share < 0.35 {
                    let _ = writeln!(
                        out,
                        "  ! only {:.0}% of the kicks have a bass note with them: bass and drums are not playing together; put bass notes on the kicks (or move the kicks under the bass)",
                        share * 100.0
                    );
                }
            }
        }
        if let Some((tonic, minor)) = key {
            USE_FLATS.with(|f| f.set(key_uses_flats(tonic, minor)));
            let _ = writeln!(out, "  sounds in {}", key_name(tonic, minor));
        }

        // Parts and registers.
        for (i, p) in parts.iter().enumerate() {
            let mut midis: Vec<i32> = p.notes.iter().map(|n| n.midi).collect();
            midis.sort();
            let sounding: f64 = p.notes.iter().map(|n| n.end - n.start).sum::<f64>()
                / if p.single {
                    1.0
                } else {
                    p.notes.len() as f64
                        / (p.notes.len() as f64 - (p.notes.windows(2).filter(|w| (w[0].start - w[1].start).abs() < 1e-6).count() as f64))
                            .max(1.0)
                };
            let vel_lo = p.notes.iter().map(|n| n.velocity).fold(f32::MAX, f32::min);
            let vel_hi = p.notes.iter().map(|n| n.velocity).fold(f32::MIN, f32::max);
            let _ = writeln!(
                out,
                "  {:<10} {:<26} {}-{} (mostly {})  {:.1} notes/bar  {}  velocity {:.0}-{:.0}{}",
                p.label,
                p.sound,
                note_name(midis[0]),
                note_name(*midis.last().unwrap()),
                note_name(midis[midis.len() / 2]),
                p.notes.len() as f64 / bars.max(1) as f64,
                if p.single { "line" } else { "chords" },
                vel_lo,
                vel_hi,
                if Some(i) == melody { "  <- melody" } else { "" }
            );
            let _ = sounding;
            if let Some(source) = &p.source {
                for (avoid, reason, lead_only) in &avoided {
                    if avoid == source && (!lead_only || Some(i) == melody) {
                        let note = format!("{} ({}): {}", p.label, name, reason);
                        if !timbre_notes.iter().any(|t| t.starts_with(&format!("{} (", p.label))) {
                            timbre_notes.push(note);
                        }
                    }
                }
            }
            if let Some(w) = p.builtin {
                let short = p.notes.iter().map(|n| n.end - n.start).sum::<f64>() / (p.notes.len() as f64) < 0.75;
                if let Some(warn) = timbre_warning(w, short) {
                    let note = format!("{} ({}): {}", p.label, name, warn);
                    if !timbre_notes.iter().any(|t| t.starts_with(&format!("{} (", p.label))) {
                        timbre_notes.push(note);
                    }
                }
            }
            for m in &members {
                for n in m.notes.iter().take(1) {
                    if let Some(s) = &n.sampler {
                        let key = (Arc::as_ptr(&s.0) as usize, (s.1 * 100.0) as i64);
                        if let std::collections::hash_map::Entry::Vacant(e) = tuning_checked.entry(key) {
                            let cents = instrument_cents(s);
                            e.insert(cents);
                            if let Some(c) = cents {
                                if c.abs() >= 8.0 {
                                    let label = m.label.clone().unwrap_or_default();
                                    tuning_notes.push(format!(
                                        "{} plays {:.0} cents {}: change its instrument line to `tune {:+.0}`",
                                        label,
                                        c.abs(),
                                        if c > 0.0 { "sharp" } else { "flat" },
                                        s.1 - c
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }

        // Chords per bar.
        let shown = bars.min(16);
        let chords: Vec<String> = (0..shown).map(|b| bar_chords(&parts, melody, b, bpb)).collect();
        let _ = writeln!(out, "  chords: {}{}", chords.join(" | "), if bars > shown { " | ..." } else { "" });

        // Melody.
        if let Some(mi) = melody {
            let notes = &parts[mi].notes;
            let s = melody_stats(notes);
            let mut line = format!(
                "  melody ({}): {}-{} ({} semitones), {:.0}% steps, largest leap {} semitones, longest rest {:.1} beats",
                parts[mi].label,
                note_name(s.lo),
                note_name(s.hi),
                s.hi - s.lo,
                s.steps * 100.0,
                s.largest_leap,
                s.longest_rest
            );
            if let Some((shape, count, at)) = &s.motif {
                let _ = write!(line, "; its figure {:?} (from {}) comes {} times", shape, place(*at, bpb), count);
                song_motifs.entry(shape.clone()).or_default().push(name.clone());
            } else {
                line.push_str("; no figure repeats (hard to remember)");
            }
            let _ = writeln!(out, "{}", line);
            let mut advice = Vec::new();
            if s.longest_rest < 1.0 && bars >= 8 {
                advice.push("it never rests a full beat: give phrases a breath");
            }
            if s.hi - s.lo > 19 {
                advice.push("the range is wide for a tune people hum (over an octave and a half)");
            }
            if s.steps < 0.35 {
                advice.push("mostly leaps: memorable tunes move mainly by step, with a few leaps");
            }
            for a in advice {
                let _ = writeln!(out, "  ! melody: {}", a);
            }
        }

        // Clashes: semitones (or minor ninths) held together in different parts.
        let mut clashes = Vec::new();
        for (i, a) in parts.iter().enumerate() {
            for b in parts.iter().skip(i + 1) {
                for x in &a.notes {
                    for y in &b.notes {
                        let overlap = x.end.min(y.end) - x.start.max(y.start);
                        let interval = (x.midi - y.midi).abs();
                        if overlap >= 0.75
                            && interval <= 25
                            && (interval % 12 == 1 || interval % 12 == 11)
                            && interval != 11
                            && interval != 23
                        {
                            clashes.push((
                                x.start.max(y.start),
                                format!("{} {} vs {} {}", a.label, note_name(x.midi), b.label, note_name(y.midi)),
                            ));
                        }
                    }
                }
            }
        }
        clashes.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        clashes.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6);
        if !clashes.is_empty() {
            let list: Vec<String> = clashes.iter().take(5).map(|(at, what)| format!("{}: {}", place(*at, bpb), what)).collect();
            let _ = writeln!(
                out,
                "  ! {} semitone clash{} held for a beat or more (sounds sour unless meant): {}{}",
                clashes.len(),
                if clashes.len() == 1 { "" } else { "es" },
                list.join("; "),
                if clashes.len() > 5 { "; ..." } else { "" }
            );
        }

        // Avoid notes: a long melody note a semitone above a note of the chord under
        // it (F over C major, Ab over G) sounds sour. Sevenths, ninths and sixths
        // are fine and not reported.
        if let Some(mi) = melody {
            let others: Vec<Part> = parts
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != mi)
                .map(|(_, p)| Part {
                    label: p.label.clone(),
                    notes: p.notes.clone(),
                    single: p.single,
                    sound: String::new(),
                    builtin: None,
                    source: None,
                })
                .collect();
            let mut sour = Vec::new();
            let beat_seconds = 60.0 / timing.bpm.max(1.0);
            let window = if (bpb - 3.0).abs() > 1e-6 && bpb >= 2.0 { bpb / 2.0 } else { bpb };
            for n in &parts[mi].notes {
                // Held long enough to be heard as a sustained note (not a passing one).
                if n.end - n.start < 1.0 || (n.end - n.start) * beat_seconds < 0.6 {
                    continue;
                }
                let from = (n.start / window + 1e-9).floor() * window;
                if let Some((chord, tones)) = chord_at(&others, None, from, from + window) {
                    let pc = n.midi.rem_euclid(12);
                    if !tones.contains(&pc) && tones.iter().any(|t| (t + 1) % 12 == pc) {
                        sour.push(format!("{}: {} over {}", place(n.start, bpb), note_name(n.midi), chord));
                    }
                }
            }
            if !sour.is_empty() {
                let _ = writeln!(
                    out,
                    "  ! {} long melody note{} a semitone above a chord tone (sounds sour unless it resolves straight away): {}{}",
                    sour.len(),
                    if sour.len() == 1 { "" } else { "s" },
                    sour.iter().take(5).cloned().collect::<Vec<_>>().join("; "),
                    if sour.len() > 5 { "; ..." } else { "" }
                );
            }
        }
        let _ = writeln!(out);
    }

    // Song-wide notes.
    let recurring: Vec<String> = song_motifs
        .iter()
        .filter(|(_, places)| places.len() >= 2)
        .map(|(shape, places)| format!("{:?} in {}", shape, places.join(", ")))
        .collect();
    let _ = writeln!(out, "SONG");
    if recurring.is_empty() {
        let _ = writeln!(out, "  ! no melodic figure returns across sections: a theme that comes back (varied) makes a song memorable");
    } else {
        let _ = writeln!(out, "  recurring melodic figures (interval shapes): {}", recurring.join("; "));
    }
    for t in &tuning_notes {
        let _ = writeln!(out, "  ! tuning: {}", t);
    }
    for t in &timbre_notes {
        let _ = writeln!(out, "  ! timbre: {}", t);
    }
    if tuning_notes.is_empty() && tuning_checked.values().any(|c| c.is_some()) {
        let _ = writeln!(out, "  sampled instruments measured in tune");
    }
    out
}

/// One section, bar by bar: every part's notes by name, with the chord under each bar.
pub fn show_notes(engine: &MusicEngine, section: &str, from_bar: usize, to_bar: Option<usize>) -> Result<String, String> {
    let names = top_sections(engine);
    if !engine.sections.contains_key(section) || engine.sections[section].parent.is_some() {
        return Err(format!("No section '{}'. Sections: {}", section, names.join(", ")));
    }
    let timing = engine.section_timing(section).ok_or("The section is empty")?;
    let members = engine.section_members(section);
    let parts = parts_of(&members);
    let melody = melody_index(&parts);
    let bpb = timing.beats_per_bar;
    if from_bar > timing.bars {
        return Err(format!("'{}' has {} bars, so there is no bar {} to start from", section, timing.bars, from_bar));
    }
    if let Some(to) = to_bar.filter(|&to| to < from_bar.max(1)) {
        return Err(format!("to_bar {} comes before from_bar {}: bars count from 1", to, from_bar.max(1)));
    }
    let last = to_bar.unwrap_or(timing.bars).min(timing.bars).max(from_bar);
    let mut out = String::new();
    if let Some((tonic, minor)) = detect_key(&parts) {
        USE_FLATS.with(|f| f.set(key_uses_flats(tonic, minor)));
        let _ = writeln!(out, "Sounds in {}.", key_name(tonic, minor));
    }
    let _ = writeln!(out, "SECTION {} ({} bars of {} beats, {:.0} bpm). Lengths in beats.", section, timing.bars, bpb, timing.bpm);
    for bar in from_bar.max(1)..=last {
        let start = (bar - 1) as f64 * bpb;
        let end = start + bpb;
        let _ = writeln!(out, "bar {:<3} chord: {}", bar, bar_chords(&parts, melody, bar - 1, bpb));
        for p in &parts {
            let mut items: Vec<(f64, Vec<i32>, f64)> = Vec::new();
            for n in p.notes.iter().filter(|n| n.start >= start - 1e-9 && n.start < end - 1e-9) {
                match items.last_mut() {
                    Some(last) if (last.0 - n.start).abs() < 1e-6 => last.1.push(n.midi),
                    _ => items.push((n.start, vec![n.midi], n.end - n.start)),
                }
            }
            if items.is_empty() {
                continue;
            }
            let text: Vec<String> = items
                .iter()
                .map(|(at, midis, len)| {
                    let mut m = midis.clone();
                    m.sort();
                    let names: Vec<String> = m.iter().map(|x| note_name(*x)).collect();
                    let beat = at - start + 1.0;
                    format!(
                        "{}@{}{}",
                        names.join("+"),
                        fmt_beat(beat),
                        if (*len - 1.0).abs() > 1e-6 { format!("x{}", fmt_beat(*len)) } else { String::new() }
                    )
                })
                .collect();
            let _ = writeln!(out, "  {:<10} {}", p.label, text.join("  "));
        }
    }
    Ok(out)
}

fn fmt_beat(x: f64) -> String {
    if (x - x.round()).abs() < 1e-6 {
        format!("{}", x.round() as i64)
    } else {
        format!("{}", (x * 100.0).round() / 100.0)
    }
}

// ---- the catalog -----------------------------------------------------------------------------

/// The catalog's instrument names with their role and built-in fallback, e.g.
/// ("ship_flute", "flute: light melodies", "flute"): the names `instrument x = name` takes.
pub fn catalog_entries() -> Vec<(&'static str, &'static str, &'static str)> {
    CATALOG.iter().filter(|e| !e.2.is_empty()).map(|e| (e.2, e.3, e.5)).collect()
}

/// (library, relative path, name, role, tune, fallback, notes). Libraries:
/// "samples" (~/Music/salt-samples), "logic" (Logic's older Sampler Instruments
/// folder) and "bundle" (Logic 11's library bundle, Plug-In Settings/Sampler).
const CATALOG: &[(&str, &str, &str, &str, i32, &str, &str)] = &[
    // The shippable set (setup source "shippable"): free to put inside a game.
    ("samples", "shippable/UprightPianoKW/UprightPianoKW-SF2-20220221/UprightPianoKW-20220221.sf2", "ship_piano", "upright piano (FreePats): warm and close", 0, "piano", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Grand Piano", "ship_grand", "grand piano: brighter, for chords and melodies", 0, "piano", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Tine Electric Piano", "ship_rhodes", "Rhodes-style electric piano: city-pop and lo-fi chords", 0, "epiano", ""),
    ("samples", "shippable/ConcertHarp/ConcertHarp-SF2-20200702/ConcertHarp-20200702.sf2", "ship_harp", "concert harp (FreePats): arpeggios, magic", 0, "harp", ""),
    ("samples", "shippable/SpanishClassicalGuitar/SpanishClassicalGuitar-SF2-20190618/SpanishClassicalGuitar-20190618.sf2", "ship_nylon", "nylon-string guitar (FreePats): folk, villages, campfires", 0, "guitar", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Steel String Guitar", "ship_acoustic", "steel-string acoustic guitar: strumming", 0, "guitar", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Flute", "ship_flute", "flute: light melodies", 0, "flute", ""),
    ("samples", "shippable/Clarinet/Clarinet-SF2-20190818/Clarinet-20190818.sf2", "ship_clarinet", "clarinet (FreePats): warm melodies and counter-lines", 0, "flute", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Oboe", "ship_oboe", "oboe: plaintive, pastoral", 0, "flute", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Bassoon", "ship_bassoon", "bassoon: low woodwind lines, comic staccato", 7, "brass", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Ocarina", "ship_ocarina", "ocarina: a fantasy-adventure lead", 0, "flute", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Pan Flute", "ship_panflute", "pan flute: airy, rustic", 0, "flute", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#French Horns", "ship_horns", "French horns: noble themes, warm pads", 0, "brass", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Trumpet", "ship_trumpet", "trumpet: fanfares, heroic answers", 0, "brass", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Trombone", "ship_trombone", "trombone: weight under the brass", 0, "brass", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Tuba", "ship_tuba", "tuba: brass bass, comic bounce", 0, "bass", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Strings Slow", "ship_strings", "string section, slow attack: pads and long themes", 0, "strings", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Strings Fast", "ship_strings_fast", "string section, quick attack: moving lines, ostinatos", 0, "strings", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Celli Slow", "ship_celli", "cello section: warm counter-melodies and bass lines", 0, "strings", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Strings Pizzicato", "ship_pizz", "pizzicato strings: light, sneaky, playful", -10, "pluck", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Choir Aahs", "ship_choir", "choir 'ah': wonder, distant voices", 0, "choir", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Warm Pad", "ship_pad", "warm synth pad: soft beds under a tune", 0, "pad", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Celesta", "ship_celesta", "celesta: sparkle, a quiet hook", 0, "celesta", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Music Box", "ship_musicbox", "music box: intros, endings, memories", 0, "celesta", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Glockenspiel", "ship_glock", "glockenspiel: sparkle on top (sparingly)", 0, "celesta", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Vibraphone", "ship_vibes", "vibraphone: dreamy chords and answers", 0, "vibes", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Marimba", "ship_marimba", "marimba: soft ostinatos", 0, "marimba", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Kalimba", "ship_kalimba", "kalimba: gentle plucked patterns", 0, "pluck", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Accordion", "ship_accordion", "accordion: taverns, markets", -6, "organ", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Fingered Bass", "ship_bass", "fingerstyle electric bass: the theme's bass; write it at octave 1-2", 0, "bass", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Acoustic Bass", "ship_upright", "upright bass: jazz walking lines", 0, "upright", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Synth Bass 1", "ship_synthbass", "synth bass: chiptune and electronic", 0, "bass", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Square Lead", "ship_square", "square-wave lead: chiptune melodies", 0, "square", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Timpani", "ship_timpani", "timpani: downbeats and rolls (write sixteenths)", 0, "bass", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Standard", "", "DRUMKIT: General MIDI standard kit: pop, rock (use with `drumkit`)", 0, "", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Brush", "", "DRUMKIT: brush kit: soft jazz, gentle grooves (use with `drumkit`)", 0, "", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Jazz", "", "DRUMKIT: jazz kit (use with `drumkit`)", 0, "", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Room", "", "DRUMKIT: room kit: a natural, live sound (use with `drumkit`)", 0, "", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Power", "", "DRUMKIT: power kit: rock, battles (use with `drumkit`)", 0, "", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#TR-808", "", "DRUMKIT: 808 kit: trap and hip hop (use with `drumkit`)", 0, "", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Electronic", "", "DRUMKIT: electronic kit (use with `drumkit`)", 0, "", ""),
    ("samples", "shippable/MuseScore_General/MuseScore_General.sf3#Orchestra Kit", "", "DRUMKIT: orchestral percussion: bass drum, snare, cymbals (use with `drumkit`)", 0, "", ""),
    ("bundle", "z_Internal/Studio Piano/Studio Grand Piano (One Mic).exs", "studio_piano", "Logic's Studio Grand Piano: the best piano here (concert grand, deep velocity layers)", 0, "piano", ""),
    ("bundle", "Keyboard/Acoustic Piano/Processed/Mellow Vibe Piano.exs", "mellow_piano", "mellow, muted piano: lo-fi and study music", -7, "piano", ""),
    ("bundle", "Keyboard/Acoustic Piano/Processed/Worn Tape Piano.exs", "tape_piano", "worn tape piano: lo-fi, nostalgic", 0, "piano", ""),
    ("bundle", "Keyboard/Acoustic Piano/Processed/Old-Time Recording Keys.exs", "oldtime_keys", "old-time recording piano: tavern, ragtime, memories", 0, "piano", ""),
    ("bundle", "Mallet/Vibraphone.exs", "vibraphone", "real vibraphone: jazz, dreamy (use this, not the built-in vibes)", 0, "vibes", ""),
    ("bundle", "Mallet/African Marimba.exs", "marimba_wood", "wooden marimba: warm ostinatos", -14, "marimba", ""),
    ("bundle", "Guitar/Classical Acoustic Guitar.exs", "nylon", "nylon-string classical guitar: bossa, folk, intimate", 0, "guitar", ""),
    ("bundle", "Guitar/Acoustic Guitar.exs", "acoustic_gtr", "steel-string acoustic guitar: folk, pop strumming", 0, "guitar", ""),
    ("bundle", "Guitar/Vintage Strat.exs", "strat", "electric guitar (clean): with `drive 0.4-0.7` for rock", 0, "guitar", "use `drive` for crunch; the built-in overdrive is harsh"),
    ("bundle", "Bass/Muted Electric Bass.exs", "muted_bass", "muted electric bass: funk, pop, lo-fi", 0, "bass", ""),
    ("bundle", "z_Internal/Studio Bass/Classic Bass Finger.exs", "finger_bass", "Logic's Studio Bass, fingerstyle: the best bass here (round-robins, velocity layers, real sustain); city pop, funk, anime openings", 0, "bass", "write it at octave 1-2"),
    ("bundle", "z_Legacy/Orchestral/01 Woodwinds/Flute Solo Legato.exs", "flute_solo", "solo flute, legato: melodies (C4 up)", 0, "flute", ""),
    ("bundle", "z_Legacy/Orchestral/01 Woodwinds/Flute Solo Staccato.exs", "flute_stac", "solo flute, short notes", -6, "flute", ""),
    ("bundle", "z_Legacy/Orchestral/01 Woodwinds/Clarinet Solo Legato.exs", "clarinet_solo", "solo clarinet, legato: warm melodies and counter-lines, swing", 0, "flute", ""),
    ("bundle", "z_Legacy/Orchestral/01 Woodwinds/Clarinet Solo Staccato.exs", "clarinet_stac", "solo clarinet, short notes: sneaky, playful", 0, "flute", ""),
    ("bundle", "z_Legacy/Orchestral/01 Woodwinds/Alto Sax.exs", "alto_sax", "alto saxophone: jazz, city pop", 0, "flute", ""),
    ("bundle", "z_Legacy/Orchestral/02 Brass/French Horns Legato.exs", "horns_ens", "French horn section, legato: noble themes, warm pads, counter-lines", 0, "brass", ""),
    ("bundle", "z_Legacy/Orchestral/02 Brass/French Horn Solo Legato.exs", "horn_solo", "solo French horn: a lyrical, heroic tune", 0, "brass", ""),
    ("bundle", "z_Legacy/Orchestral/02 Brass/Trumpets Legato.exs", "trumpets_ens", "trumpet section, legato: themes at the climax (octave 3-4)", 0, "brass", ""),
    ("bundle", "z_Legacy/Orchestral/02 Brass/Trombones Legato.exs", "trombones_ens", "trombone section: weight under the brass", 0, "brass", ""),
    ("bundle", "z_Legacy/Orchestral/02 Brass/Tuba Solo Legato.exs", "tuba_solo", "tuba: the brass bass", 0, "bass", ""),
    ("bundle", "z_Legacy/Orchestral/02 Brass/Tuba Solo Staccato.exs", "tuba_stac", "tuba, short notes: comic, sneaky bass", 0, "bass", ""),
    ("bundle", "z_Legacy/Orchestral/02 Brass/Full Brass Legato.exs", "full_brass", "full brass section: big unison moments", 0, "brass", ""),
    ("bundle", "Drums & Percussion/Electronic Drums/Old School 8-Bit.exs", "", "DRUMKIT: 8-bit chiptune kit (use with `drumkit`)", 0, "", ""),
    ("bundle", "Drums & Percussion/Electronic Drums/Vintage Arcade.exs", "", "DRUMKIT: vintage arcade kit (use with `drumkit`)", 0, "", ""),
    ("samples", "SalamanderGrandPiano/Salamander Grand Piano V3.sfz", "piano", "grand piano: melodies, chords, lo-fi keys", -7, "piano", ""),
    ("samples", "VSCO-2-CE/ViolinEnsSusVib.sfz", "violins", "violin section, sustained: themes, pads (G3 up)", 0, "strings", ""),
    ("samples", "VSCO-2-CE/ViolinEnsSusVib-Quiet.sfz", "violins_soft", "violin section, soft: quiet pads", 0, "strings", ""),
    ("samples", "VSCO-2-CE/ViolaEnsSusVib.sfz", "violas", "viola section: inner harmony (C3 up)", 0, "strings", ""),
    ("samples", "VSCO-2-CE/CelloEnsSusVib.sfz", "celli", "cello section: bass lines, warm counter-melodies (C2 up)", 0, "strings", ""),
    ("samples", "VSCO-2-CE/ContrabassSusVB.sfz", "basses", "double basses: the orchestral low end", 0, "strings", ""),
    ("samples", "VSCO-2-CE/ViolinEnsSpic.sfz", "violins_spic", "violins, short and bouncing: ostinatos, action", 0, "strings", ""),
    ("samples", "VSCO-2-CE/CelloEnsSpic.sfz", "celli_spic", "cellos, short: driving gallops for battle music", 0, "strings", ""),
    ("samples", "VSCO-2-CE/CelloEnsTrem.sfz", "celli_trem", "cello tremolo: tension, suspense", 0, "strings", ""),
    ("samples", "VSCO-2-CE/ViolinEnsPizz.sfz", "violins_pizz", "violin pizzicato: light, playful", 0, "pluck", ""),
    ("samples", "VSCO-2-CE/CelloEnsPizz.sfz", "celli_pizz", "cello pizzicato: bouncy bass", 0, "upright", ""),
    ("samples", "VSCO-2-CE/ContrabassPizz.sfz", "bass_pizz", "double bass pizzicato: jazz/lo-fi bass", -8, "upright", ""),
    ("samples", "Sonatina/Sonatina Symphonic Orchestra/Strings - Performance/Violin Solo 1 Sustain.sfz", "solo_violin", "solo violin: intimate, expressive lines", 0, "strings", ""),
    ("samples", "Sonatina/Sonatina Symphonic Orchestra/Strings - Performance/Viola Solo Sustain.sfz", "solo_viola", "solo viola: warm, melancholic", 0, "strings", ""),
    ("samples", "Sonatina/Sonatina Symphonic Orchestra/Strings - Performance/Cello Solo Sustain.sfz", "solo_cello", "solo cello: singing melodies (sounds best G3-A4)", 0, "strings", ""),
    ("samples", "VSCO-2-CE/FluteSusVib.sfz", "flute_", "flute: light melodies (C4 up)", 0, "flute", ""),
    ("samples", "VSCO-2-CE/FluteStac.sfz", "flute_stac", "flute, short", 0, "flute", ""),
    ("samples", "Sonatina/Sonatina Symphonic Orchestra/Woodwinds - Performance/Alto Flute Solo Sustain.sfz", "alto_flute", "alto flute: dark, breathy, gentle", 0, "flute", ""),
    ("samples", "VSCO-2-CE/OboeSusVib.sfz", "oboe", "oboe: plaintive, pastoral melodies", 0, "flute", ""),
    ("samples", "VSCO-2-CE/ClarinetSus.sfz", "clarinet", "clarinet: warm melodies and counter-lines", 0, "flute", ""),
    ("samples", "VSCO-2-CE/ClarinetStac.sfz", "clarinet_stac", "clarinet, short: sneaky, playful", 16, "flute", ""),
    ("samples", "VSCO-2-CE/BassoonSus.sfz", "bassoon", "bassoon: low woodwind lines", 0, "brass", ""),
    ("samples", "VSCO-2-CE/BassoonStac.sfz", "bassoon_stac", "bassoon, short: comic, sneaky", 0, "brass", ""),
    ("samples", "VSCO-2-CE/FHornSus.sfz", "horns", "French horns: noble themes, warm pads (long notes, not stabs)", 0, "brass", ""),
    ("samples", "VSCO-2-CE/TrumpetSus.sfz", "trumpet", "trumpet: heroic answers, fanfares (long notes)", 0, "brass", ""),
    ("samples", "VSCO-2-CE/TromboneSus.sfz", "trombone", "trombone: weight under the brass", 0, "brass", ""),
    ("samples", "VSCO-2-CE/TubaSus.sfz", "tuba", "tuba: brass bass", 0, "brass", ""),
    ("samples", "VSCO-2-CE/Harp.sfz", "harp_", "harp: arpeggios, gentle accompaniment", 13, "harp", ""),
    ("samples", "Sonatina/Sonatina Symphonic Orchestra/Percussion/Celeste.sfz", "celeste", "celesta: music box, magic", 0, "celesta", ""),
    ("samples", "VSCO-2-CE/Glockenspiel.sfz", "glock", "glockenspiel: sparkle on top (sparingly)", 0, "celesta", ""),
    ("samples", "VSCO-2-CE/Marimba.sfz", "marimba_", "marimba: soft mallets, ostinatos", -6, "marimba", ""),
    ("samples", "VSCO-2-CE/Xylophone.sfz", "xylophone", "xylophone: bright, comic accents", 0, "marimba", ""),
    ("samples", "VSCO-2-CE/TubularBells.sfz", "chimes", "tubular bells: chimes, ceremony (not a melody instrument)", 0, "celesta", ""),
    ("samples", "Sonatina/Sonatina Symphonic Orchestra/Chorus - Performance/Mixed Chorus.sfz", "choir_", "choir 'ah': wonder, climaxes, distant voices", 0, "choir", ""),
    ("samples", "VSCO-2-CE/Timpani.sfz", "timpani", "timpani hits: downbeats, accents (keep above other bass parts or alone)", 0, "bass", ""),
    ("samples", "VSCO-2-CE/TimpaniRolls.sfz", "timpani_roll", "timpani rolls: builds with a crescendo", 0, "bass", ""),
    ("samples", "VSCO-2-CE/OrganQuiet.sfz", "organ_", "pipe organ, soft: chapel, ceremony", 0, "organ", ""),
    ("samples", "VSCO-2-CE/UprightPiano.sfz", "upright_piano", "upright piano: tavern, homely", 0, "piano", ""),
    ("logic", "02 Bass/02 Electric Bass/Fingerstyle Electric Bass.exs", "ebass", "electric bass: rock, funk, pop", 0, "bass", ""),
    ("logic", "08 Guitars/Vintage Strat.exs", "strat", "electric guitar (clean): with `drive 0.4-0.7` for rock", 0, "guitar", "use `drive` for crunch; the built-in overdrive is harsh"),
    ("logic", "08 Guitars/Acoustic Guitar.exs", "acoustic", "acoustic guitar: folk strumming and picking", 0, "guitar", ""),
    ("logic", "01 Acoustic Pianos/Steinway Grand Piano 2.exs", "steinway", "Steinway piano", -12, "piano", ""),
    ("samples", "VSCO-2-CE/GM-StylePerc.sfz", "", "DRUMKIT: orchestral bass drum, snare, cymbals (use with `drumkit`)", 0, "", ""),
    ("logic", "03 Drums & Percussion/04 Drum Kit Designer/Drum Kit Designer/Stereo/SoCal Kit.exs", "", "DRUMKIT: pop/rock/lo-fi kit with real accents and ghost notes (use with `drumkit`)", 0, "", ""),
];

/// Where a catalog entry's library lives.
fn catalog_path(library: &str, rel: &str, samples: &Path, logic: &Path) -> Option<PathBuf> {
    match library {
        "logic" => Some(logic.join(rel)),
        "bundle" => crate::setup::logic_bundles().into_iter().map(|b| b.join("Plug-In Settings/Sampler").join(rel)).find(|p| p.exists()),
        _ => Some(samples.join(rel)),
    }
}

/// The user's own catalog: instruments from their own libraries (SoundFont
/// presets, sample folders) with role, tuning and notes, kept in `catalog.json`
/// next to salt's config:
/// `[{"name": "eb_strings", "path": "~/x.sf2#Strings Ensemble", "role": "...", "tune": 0, "fallback": "strings", "note": "..."}]`.
/// Entries whose file is missing are left out.
/// A catalog path with a leading `~/` taken as the home folder (a `~` elsewhere in
/// the path is part of a name).
fn home_path(path: &str, home: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => format!("{}/{}", home.trim_end_matches('/'), rest),
        None => path.to_string(),
    }
}

fn personal_catalog() -> String {
    let path = crate::setup::catalog_path();
    let Ok(text) = std::fs::read_to_string(&path) else { return String::new() };
    let Ok(serde_json::Value::Array(entries)) = serde_json::from_str::<serde_json::Value>(&text) else {
        return format!("\n(Your catalog at {} could not be read as a JSON list.)\n", path.display());
    };
    let home = crate::setup::home().to_string_lossy().into_owned();
    let mut out = String::new();
    let mut group = String::new();
    for e in &entries {
        let get = |k: &str| e.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let (name, file, role) = (get("name"), get("path"), get("role"));
        if file.is_empty() {
            continue;
        }
        let full = PathBuf::from(home_path(&file, &home));
        if !crate::soundfont::split(&full).0.exists() {
            continue;
        }
        let library = get("group");
        if library != group {
            let _ = writeln!(out, "\n{}:", if library.is_empty() { "Your own instruments" } else { &library });
            group = library;
        }
        let tune = e.get("tune").and_then(|v| v.as_i64()).unwrap_or(0);
        let fallback = Some(get("fallback")).filter(|f| !f.is_empty()).unwrap_or_else(|| "piano".to_string());
        let note = get("note");
        let declaration = if role.starts_with("DRUMKIT") {
            format!("drumkit \"{}\"", file)
        } else if role.starts_with("DRUM ") {
            format!("sample {} = \"{}\"", name, file)
        } else {
            format!(
                "instrument {} = \"{}\" or {}{}",
                name,
                file,
                fallback,
                if tune != 0 { format!(" tune {:+}", tune) } else { String::new() }
            )
        };
        let avoid = get("avoid");
        let role = if avoid.is_empty() {
            role
        } else {
            format!("AVOID{}: {} ({})", if get("avoid_as") == "lead" { " AS A LEAD" } else { "" }, role, avoid)
        };
        let ships = if crate::setup::ships(&crate::soundfont::split(&full).0) { "[ships] " } else { "" };
        let _ = writeln!(
            out,
            "- {}{}{}\n    {}",
            ships,
            role,
            if note.is_empty() { String::new() } else { format!(" ({})", note) },
            declaration
        );
    }
    if out.is_empty() {
        out
    } else {
        format!("\nFrom your own catalog ({}):{}", path.to_string_lossy().replacen(&home, "~", 1), out)
    }
}

/// Sounds the user's catalog marks to avoid: (instrument path, why, only as the lead).
/// A catalog entry with `"avoid": "why"` (and `"avoid_as": "lead"` to allow it elsewhere).
fn avoided_sounds() -> Vec<(PathBuf, String, bool)> {
    let Ok(text) = std::fs::read_to_string(crate::setup::catalog_path()) else { return Vec::new() };
    let Ok(serde_json::Value::Array(entries)) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    let home = crate::setup::home().to_string_lossy().into_owned();
    entries
        .iter()
        .filter_map(|e| {
            let why = e.get("avoid")?.as_str()?.to_string();
            let path = home_path(e.get("path")?.as_str()?, &home);
            Some((PathBuf::from(path), why, e.get("avoid_as").and_then(|v| v.as_str()) == Some("lead")))
        })
        .collect()
}

/// An instrument by its catalog name (`flute_solo`, `finger_bass`, or a name from the
/// user's own `catalog.json`): its path, built-in fallback and tune, when installed.
pub fn catalog_lookup(name: &str) -> Option<(String, String, i32)> {
    let samples = samples_root();
    let logic = PathBuf::from("/Library/Application Support/Logic/Sampler Instruments");
    for (library, rel, short, role, tune, fallback, _) in CATALOG.iter() {
        if *short != name || role.starts_with("DRUMKIT") {
            continue;
        }
        if let Some(path) = catalog_path(library, rel, &samples, &logic).filter(|p| crate::soundfont::split(p).0.exists()) {
            return Some((path.to_string_lossy().to_string(), fallback.to_string(), *tune));
        }
    }
    let home = crate::setup::home().to_string_lossy().into_owned();
    let text = std::fs::read_to_string(crate::setup::catalog_path()).ok()?;
    let entries: Vec<serde_json::Value> = serde_json::from_str(&text).ok()?;
    entries.iter().find_map(|e| {
        let get = |k: &str| e.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        if get("name") != name || get("role").starts_with("DRUM") {
            return None;
        }
        let path = home_path(&get("path"), &home);
        crate::soundfont::split(std::path::Path::new(&path)).0.exists().then(|| {
            let fallback = Some(get("fallback")).filter(|f| !f.is_empty()).unwrap_or_else(|| "piano".to_string());
            (path, fallback, e.get("tune").and_then(|v| v.as_i64()).unwrap_or(0) as i32)
        })
    })
}

/// A catalog instrument that is not installed here: where it would be, its built-in
/// fallback and its tuning, so a song that names it still plays (on the fallback).
pub fn catalog_entry(name: &str) -> Option<(String, String, i32)> {
    CATALOG
        .iter()
        .find(|(_, _, short, role, ..)| *short == name && !role.starts_with("DRUMKIT"))
        .map(|(_, rel, _, _, tune, fallback, _)| (rel.to_string(), fallback.to_string(), *tune))
}

/// Every catalog name, for suggestions.
pub fn catalog_names() -> Vec<String> {
    let mut names: Vec<String> = CATALOG.iter().filter(|e| !e.2.is_empty()).map(|e| e.2.to_string()).collect();
    if let Ok(text) = std::fs::read_to_string(crate::setup::catalog_path()) {
        if let Ok(entries) = serde_json::from_str::<Vec<serde_json::Value>>(&text) {
            names.extend(entries.iter().filter_map(|e| e.get("name").and_then(|v| v.as_str()).filter(|n| !n.is_empty()).map(String::from)));
        }
    }
    names.sort();
    names.dedup();
    names
}

fn samples_root() -> PathBuf {
    crate::setup::samples_root()
}

/// Recommended instruments that are installed, with how to declare each.
pub fn catalog() -> String {
    let samples = samples_root();
    let logic = PathBuf::from("/Library/Application Support/Logic/Sampler Instruments");
    let mut out = String::from(
        "Recommended sampled instruments that are installed (tuning measured; copy the declaration).\n\
         Built-in sounds listening tests rated grating: overdrive, vibes, bell, guitar, brass stabs. Avoid them.\n\
         [ships] marks instruments whose license lets them go inside a game. Music the game plays live\n\
         (salt::realtime::Player) must use only those (the ship_* set first: small, and in listening tests as\n\
         good as Logic's library) or built-in sounds; the rest is for music rendered to WAV, like a menu theme.\n\n",
    );
    let mut missing = 0;
    let mut not_chosen = 0;
    if crate::setup::config().is_none() {
        out.insert_str(0, "Samples are not set up yet: call setup_samples, ask the user which sources to use, and choose them.\n\n");
    }
    let mut seen_names: Vec<&str> = Vec::new();
    for (library, rel, short, role, tune, fallback, note) in CATALOG.iter() {
        let Some(path) = catalog_path(library, rel, &samples, &logic) else {
            missing += 1;
            continue;
        };
        // Logic 11's version of an instrument replaces the older one of the same name.
        if !short.is_empty() && seen_names.contains(short) {
            continue;
        }
        let file = crate::soundfont::split(&path).0;
        if !file.exists() {
            missing += 1;
            continue;
        }
        if !crate::setup::uses(crate::setup::source_of(&file)) {
            not_chosen += 1;
            continue;
        }
        if !short.is_empty() {
            seen_names.push(short);
        }
        let shown = crate::setup::tilde(&path);
        let declaration = if role.starts_with("DRUMKIT") {
            format!("drumkit \"{}\"", shown)
        } else {
            format!(
                "instrument {} = \"{}\" or {}{}",
                short,
                shown,
                fallback,
                if *tune != 0 { format!(" tune {:+}", tune) } else { String::new() }
            )
        };
        let ships = if crate::setup::ships(&file) { "[ships] " } else { "" };
        let _ = writeln!(
            out,
            "- {}{}{}\n    {}",
            ships,
            role,
            if note.is_empty() { String::new() } else { format!(" ({})", note) },
            declaration
        );
    }
    if not_chosen > 0 {
        let _ = writeln!(out, "\n({} more are installed but their source is not in use: see setup_samples.)", not_chosen);
    }
    out.push_str(&personal_catalog());
    // Recorded spaces for `room` (from Logic's library).
    if crate::setup::uses("logic") {
        let rooms = crate::setup::logic_rooms();
        if !rooms.is_empty() {
            let pick = |words: &[&str]| -> Vec<String> {
                rooms
                    .iter()
                    .filter(|p| words.iter().any(|w| p.to_string_lossy().contains(w)))
                    .filter_map(|p| p.file_stem().map(|s| format!("\"{}\"", crate::vm::room_label(&s.to_string_lossy()))))
                    .take(8)
                    .collect()
            };
            let _ = writeln!(
                out,
                "\nRecorded rooms for `room \"name\"` (Logic's library, {} in all; the name can be part of one):\n  halls and churches: {}\n  rooms and chambers: {}\n  plates (vocals, snare): {}",
                rooms.len(),
                pick(&["Halls/", "Church", "Nave", "Cathedral"]).join(", "),
                pick(&["Rooms/"]).join(", "),
                pick(&["Plate"]).join(", ")
            );
        }
    }
    // Everything else from Logic and GarageBand (new packs appear here as soon as
    // they are downloaded), grouped the way they are filed.
    let curated: Vec<PathBuf> = CATALOG.iter().filter_map(|(library, rel, ..)| catalog_path(library, rel, &samples, &logic)).collect();
    let roots: Vec<(&str, PathBuf)> = crate::setup::logic_folders()
        .into_iter()
        .map(|f| ("logic", f))
        .chain(crate::setup::garageband_folders().into_iter().map(|f| ("garageband", f)))
        .filter(|(source, f)| f.exists() && crate::setup::uses(source))
        .collect();
    let mut groups: std::collections::BTreeMap<String, (PathBuf, Vec<String>)> = std::collections::BTreeMap::new();
    for (_, root) in &roots {
        for path in crate::sampler::find_instruments(std::slice::from_ref(root), ".exs") {
            if !path.starts_with(root) || curated.contains(&path) {
                continue;
            }
            let parts: Vec<String> = path
                .strip_prefix(root)
                .map(|p| p.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect())
                .unwrap_or_default();
            // Drum Kit Designer's single-drum pieces and mono copies: the full kits cover them.
            if parts.iter().any(|c| c.starts_with("Drum Kit Designer ") || c == "Mono" || c == "z_Internal") {
                continue;
            }
            let folder = path.parent().unwrap_or(root).to_path_buf();
            let label: String = folder
                .strip_prefix(root)
                .map(|p| {
                    p.components()
                        .map(|c| {
                            c.as_os_str().to_string_lossy().trim_start_matches(|ch: char| ch.is_ascii_digit() || ch == ' ').to_string()
                        })
                        .filter(|c| c != "Stereo" && c != "Drum Kit Designer")
                        .collect::<Vec<_>>()
                        .join(" / ")
                })
                .map(|l| if l.contains("Drum") { format!("{} (whole kits: use with drumkit)", l) } else { l })
                .unwrap_or_default();
            let name = path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            groups
                .entry(if label.is_empty() { "Other".to_string() } else { label })
                .or_insert_with(|| (folder.clone(), Vec::new()))
                .1
                .push(name);
        }
    }
    if !groups.is_empty() {
        let _ = writeln!(
            out,
            "\nAlso installed (Logic/GarageBand), by category. Path = folder + name + .exs; tuning not measured yet (use check_tuning):"
        );
        for (label, (folder, mut names)) in groups {
            names.sort();
            let shown: Vec<&String> = names.iter().take(14).collect();
            let more = names.len().saturating_sub(shown.len());
            let folder = crate::setup::tilde(&folder);
            let _ = writeln!(
                out,
                "- {} ({}): {}{}\n    folder: {}/",
                label,
                names.len(),
                shown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
                if more > 0 { format!(", +{} more", more) } else { String::new() },
                folder
            );
        }
    }
    if missing > 0 {
        let _ =
            writeln!(out, "\n({} more are recommended but not installed: run scripts/fetch-samples.sh for the free libraries.)", missing);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(source: &str) -> MusicEngine {
        let compiled = crate::driver::compile_with(source, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        compiled.song
    }

    #[test]
    fn test_levels_take_names_in_any_alphabet_and_skip_tails() {
        // A long section name and instrument name with accents: the table cut them by
        // bytes and panicked mid-character.
        let song = engine(
            "instrument flûteéééééé = \"/nonexistent/x.sfz\" or flute\nsection héhéhéhéhé\n  flûteéééééé octave 4 w1 |\n  strings octave 3 w1 & 3 & 5 |\nend_section\nsection b\n  strings octave 3 w1 & 3 & 5 |\nend_section\nplay héhéhéhéhé b",
        );
        let levels = part_levels(&song);
        let table = levels_table(&levels);
        assert!(table.contains("flûteééééé") && table.contains("héhéhéhéhé"), "{}", table);
        // The flute rings on into b, but it does not play there.
        let flute = levels.parts.iter().find(|p| p.0.starts_with("flût")).unwrap();
        assert!(flute.1[0].is_some() && flute.1[1].is_none(), "{:?}", flute.1);
    }

    #[test]
    fn test_a_single_file_is_measured_at_the_note_it_holds() {
        let dir = std::env::temp_dir().join(format!("salt-tuning-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str| {
            let path = dir.join(name);
            let spec = hound::WavSpec { channels: 1, sample_rate: 44_100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
            let mut w = hound::WavWriter::create(&path, spec).unwrap();
            for i in 0..44_100 * 2 {
                let s = (i as f64 * 440.0 * std::f64::consts::TAU / 44_100.0).sin() * 0.5;
                w.write_sample((s * 32767.0) as i16).unwrap();
            }
            w.finalize().unwrap();
            path
        };
        // An A4 tone with no note in its name plays as C4: it used to read "no clear pitch".
        let text = check_tuning(&write("tone.wav")).unwrap();
        assert!(text.contains("sounds as A4") && text.contains("tone_A4.wav"), "{}", text);
        let text = check_tuning(&write("tone_A4.wav")).unwrap();
        assert!(text.contains("In tune"), "{}", text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_show_notes_refuses_bars_outside_the_section() {
        let song = engine("scale C_major\nsection a\n  flute octave 4 w1 | w2 |\nend_section\nplay a");
        assert!(show_notes(&song, "a", 3, None).unwrap_err().contains("has 2 bars"));
        assert!(show_notes(&song, "a", 1, Some(0)).unwrap_err().contains("comes before"));
        assert!(show_notes(&song, "a", 2, Some(2)).is_ok());
    }

    #[test]
    fn test_catalog_paths_expand_only_a_leading_tilde() {
        assert_eq!(home_path("~/Music/a.sfz", "/Users/x"), "/Users/x/Music/a.sfz");
        assert_eq!(home_path("/Volumes/Lib~2/a.sfz", "/Users/x"), "/Volumes/Lib~2/a.sfz");
    }

    #[test]
    fn test_a_silent_melody_is_named() {
        let song = engine("scale C_major\nsection a\n  flute octave 5 volume 0 q1 q2 q3 q4 | q5 q4 q3 q2 |\n  strings octave 3 w1 & 3 & 5 | w5 & 7 & 9 |\nend_section\nplay a");
        let levels = part_levels(&song);
        let notes = balance_notes(&song, &levels);
        assert!(notes.iter().any(|n| n.contains("melody (flute) makes no sound")), "{:?}", notes);
    }

    #[test]
    fn test_chords_are_recognised() {
        let song = engine("scale C_major\nsection a\n  strings octave 3 w1 & 3 & 5 | w6 & 8 & 10 | w4 & 6 & 8 | w5 & 7 & 9 & 11 |\n  bass octave 2 w1 | w6 | w4 | w5 |\nend_section\nplay a");
        let report = analyze(&song, None);
        assert!(report.contains("chords: C | Am | F | G7"), "{}", report);
    }

    #[test]
    fn test_clashes_and_melody_notes() {
        let song = engine("scale C_major\nsection a\n  flute octave 5 h1 h2 | w3 | h4 h_ | w1 |\n  strings octave 4 w1 & 3 & 5 | w0 & 3 & 5 | w4 & 6 & 8 | w1 & 3 & 5 |\nend_section\nplay a");
        let report = analyze(&song, None);
        assert!(report.contains("melody (flute)"), "{}", report);
        // Bar 2: B4 under the flute's E6 is fine; the strings' B3 against C... check the semitone finder:
        let clash = engine("scale C_major\nsection a\n  flute octave 4 w1 |\n  strings octave 4 w0 & 3 |\nend_section\nplay a");
        let report = analyze(&clash, None);
        assert!(report.contains("semitone clash"), "{}", report);
    }

    #[test]
    fn test_show_notes_names_every_note() {
        let song = engine("scale D_major\nsection a\n  flute octave 4 q5 q8 h10 |\n  strings octave 3 w5 & 8 & 10 |\nend_section\nplay a");
        let text = show_notes(&song, "a", 1, None).unwrap();
        assert!(text.contains("A4@1  D5@2  F#5@3x2"), "{}", text);
        assert!(text.contains("A3+D4+F#4@1x4"), "{}", text);
        assert!(text.contains("chord: D"), "{}", text);
        assert!(show_notes(&song, "b", 1, None).unwrap_err().contains("Sections: a"));
    }

    #[test]
    fn test_arc_from_a_render() {
        let song = engine("section quiet\n  piano pp w1 |\nend_section\nsection loud\n  piano ff w1 & 3 & 5 |\nend_section\nsection end\n  piano p w1 |\nend_section\nplay quiet, loud, end");
        let rendered = song.render(22_050, false);
        let report = analyze(&song, Some(&rendered));
        assert!(report.contains("ARC"), "{}", report);
        assert!(report.contains("builds to 'loud'") || report.contains("comes early"), "{}", report);
    }

    /// Logic 11's library (when installed): instruments whose zones use coarse tune,
    /// release groups and articulation groups play the right notes.
    #[test]
    #[ignore = "needs Logic Pro's sample library"]
    fn test_logic_11_instruments_play_in_tune_when_installed() {
        let Some(bundle) = crate::setup::logic_bundles().into_iter().next() else { return };
        for rel in ["Guitar/Classical Acoustic Guitar.exs", "Guitar/Vintage Strat.exs", "Guitar/Acoustic Guitar.exs"] {
            let path = bundle.join("Plug-In Settings/Sampler").join(rel);
            if !path.exists() {
                continue;
            }
            let report = check_tuning(&path).unwrap();
            assert!(report.contains("In tune"), "{}", report);
        }
    }
}
