//! `salt-lang score`: a song as MusicXML, to read as sheet music (MuseScore and most
//! notation programs open it).
//!
//! It is written from the compiled song, so it works for any version of the language:
//! one staff per instrument (treble or bass clef by its range), the key each section
//! sounds in, its time signature and tempo, its name as a rehearsal mark, ties across
//! bar lines, chords, and a second voice where a part overlaps itself. Drums are left out.

use crate::music::MusicEngine;
use std::collections::HashMap;
use std::fmt::Write as _;

/// Divisions of a quarter note: sixteenths, 32nds and triplets come out whole.
const DIVISIONS: i64 = 24;

struct Event {
    start: i64,
    length: i64,
    midi: i32,
}

/// One section as it plays: its bars and its notes per part.
struct Played {
    name: String,
    bar: i64,
    bars: usize,
    beats: (i64, i64),
    bpm: f64,
    fifths: i32,
    parts: Vec<(String, Vec<Event>)>,
}

pub(crate) fn fifths_of(tonic: i32, minor: bool) -> i32 {
    let major = if minor { (tonic + 3).rem_euclid(12) } else { tonic.rem_euclid(12) };
    match major {
        0 => 0,
        7 => 1,
        2 => 2,
        9 => 3,
        4 => 4,
        11 => 5,
        6 => 6,
        5 => -1,
        10 => -2,
        3 => -3,
        8 => -4,
        1 => -5,
        _ => 0,
    }
}

fn midi_of(frequency: f64) -> i32 {
    (69.0 + 12.0 * (frequency / 440.0).log2()).round() as i32
}

/// Durations that have a note type: (divisions, type, dotted), longest first.
const TYPED: [(i64, &str, bool); 10] = [
    (96, "whole", false),
    (72, "half", true),
    (48, "half", false),
    (36, "quarter", true),
    (24, "quarter", false),
    (18, "eighth", true),
    (12, "eighth", false),
    (9, "16th", true),
    (6, "16th", false),
    (3, "32nd", false),
];

/// A length as tied pieces with note types (the remainder of an odd length goes on the last).
fn pieces(mut length: i64) -> Vec<(i64, &'static str, bool)> {
    let mut out = Vec::new();
    while length > 0 {
        match TYPED.iter().find(|(d, _, _)| *d <= length) {
            Some(&(d, kind, dot)) => {
                out.push((d, kind, dot));
                length -= d;
            }
            None => {
                match out.last_mut() {
                    Some(last) => last.0 += length,
                    None => out.push((length, "32nd", false)),
                }
                length = 0;
            }
        }
    }
    out
}

fn pitch_xml(midi: i32, flats: bool) -> String {
    const SHARP: [(&str, i32); 12] =
        [("C", 0), ("C", 1), ("D", 0), ("D", 1), ("E", 0), ("F", 0), ("F", 1), ("G", 0), ("G", 1), ("A", 0), ("A", 1), ("B", 0)];
    const FLAT: [(&str, i32); 12] =
        [("C", 0), ("D", -1), ("D", 0), ("E", -1), ("E", 0), ("F", 0), ("G", -1), ("G", 0), ("A", -1), ("A", 0), ("B", -1), ("B", 0)];
    let (step, alter) = if flats { FLAT } else { SHARP }[midi.rem_euclid(12) as usize];
    let octave = midi.div_euclid(12) - 1;
    let alter = if alter != 0 { format!("<alter>{}</alter>", alter) } else { String::new() };
    format!("<pitch><step>{}</step>{}<octave>{}</octave></pitch>", step, alter, octave)
}

/// The song's sections as they play, with every pitched part's notes.
fn played(engine: &MusicEngine) -> Vec<Played> {
    let mut out = Vec::new();
    let keys = crate::analysis::written_keys(engine);
    for (index, name) in engine.arrangement().into_iter().enumerate() {
        let Some(timing) = engine.section_timing(&name) else { continue };
        let Some(section) = engine.sections.get(&name) else { continue };
        let bar = (timing.beats_per_bar * DIVISIONS as f64).round() as i64;
        let (num, den) = section.time_signature;
        let fifths = keys.get(index).copied().flatten().map_or(0, |(t, m)| fifths_of(t, m));
        let mut parts: Vec<(String, Vec<Event>)> = Vec::new();
        for member in engine.section_members(&name) {
            if member.notes.is_empty() {
                continue;
            }
            let label = member.label.clone().unwrap_or_else(|| "melody".to_string());
            let index = match parts.iter().position(|p| p.0 == label) {
                Some(i) => i,
                None => {
                    parts.push((label, Vec::new()));
                    parts.len() - 1
                }
            };
            for n in &member.notes {
                parts[index].1.push(Event {
                    start: (n.start * DIVISIONS as f64).round() as i64,
                    length: ((n.duration * DIVISIONS as f64).round() as i64).max(1),
                    midi: midi_of(n.frequency),
                });
            }
        }
        for _ in 0..timing.loops.max(1) {
            let bars = timing.bars;
            out.push(Played {
                name: name.clone(),
                bar,
                bars,
                beats: (num as i64, den as i64),
                bpm: timing.bpm,
                fifths,
                parts: parts
                    .iter()
                    .map(|(l, e)| (l.clone(), e.iter().map(|x| Event { start: x.start, length: x.length, midi: x.midi }).collect()))
                    .collect(),
            });
        }
    }
    out
}

/// The song as a MusicXML document.
pub fn musicxml(engine: &MusicEngine, title: &str) -> String {
    let sections = played(engine);
    // Parts in the order they first play.
    let mut names: Vec<String> = Vec::new();
    for s in &sections {
        for (label, _) in &s.parts {
            if !names.contains(label) {
                names.push(label.clone());
            }
        }
    }
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\"?>\n");
    out.push_str(
        "<!DOCTYPE score-partwise PUBLIC \"-//Recordare//DTD MusicXML 4.0 Partwise//EN\" \"http://www.musicxml.org/dtds/partwise.dtd\">\n",
    );
    out.push_str("<score-partwise version=\"4.0\">\n");
    let _ = writeln!(out, "  <work><work-title>{}</work-title></work>", escape(title));
    out.push_str("  <identification><encoding><software>salt</software></encoding></identification>\n  <part-list>\n");
    for (i, name) in names.iter().enumerate() {
        let _ = writeln!(out, "    <score-part id=\"P{}\"><part-name>{}</part-name></score-part>", i + 1, escape(name));
    }
    out.push_str("  </part-list>\n");

    for (index, name) in names.iter().enumerate() {
        let all: Vec<i32> =
            sections.iter().flat_map(|s| s.parts.iter().filter(|p| &p.0 == name).flat_map(|p| p.1.iter().map(|e| e.midi))).collect();
        let mut sorted = all.clone();
        sorted.sort();
        let bass_clef = sorted.get(sorted.len() / 2).is_some_and(|m| *m < 57);
        let _ = writeln!(out, "  <part id=\"P{}\">", index + 1);
        let mut measure = 1;
        let mut previous: Option<(i64, i64, i32, f64)> = None;
        for section in &sections {
            let events: Vec<&Event> = section.parts.iter().filter(|p| &p.0 == name).flat_map(|p| p.1.iter()).collect();
            let flats = section.fifths < 0;
            // The voice each note tied over a bar line was in, so it goes on in it.
            let mut tied_voice: HashMap<usize, usize> = HashMap::new();
            for b in 0..section.bars {
                let bar_start = b as i64 * section.bar;
                let bar_end = bar_start + section.bar;
                let _ = writeln!(out, "    <measure number=\"{}\">", measure);
                let header = (section.beats.0, section.beats.1, section.fifths, section.bpm);
                if b == 0 && (previous != Some(header)) {
                    out.push_str("      <attributes>");
                    if measure == 1 {
                        let _ = write!(out, "<divisions>{}</divisions>", DIVISIONS);
                    }
                    let _ = write!(
                        out,
                        "<key><fifths>{}</fifths></key><time><beats>{}</beats><beat-type>{}</beat-type></time>",
                        section.fifths, section.beats.0, section.beats.1
                    );
                    if measure == 1 {
                        out.push_str(if bass_clef {
                            "<clef><sign>F</sign><line>4</line></clef>"
                        } else {
                            "<clef><sign>G</sign><line>2</line></clef>"
                        });
                    }
                    out.push_str("</attributes>\n");
                }
                if b == 0 {
                    let _ = writeln!(
                        out,
                        "      <direction placement=\"above\"><direction-type><rehearsal>{}</rehearsal></direction-type>{}</direction>",
                        escape(&section.name),
                        if previous.is_none_or(|p| p.3 != section.bpm) {
                            format!("<sound tempo=\"{}\"/>", section.bpm)
                        } else {
                            String::new()
                        }
                    );
                    previous = Some(header);
                }
                // This bar's slices of the part's notes (cut at the bar lines).
                // start, end, midi, tied from before, tied on, which event
                let mut slices: Vec<(i64, i64, i32, bool, bool, usize)> = Vec::new();
                for (i, e) in events.iter().enumerate() {
                    let (s, t) = (e.start, e.start + e.length);
                    if t <= bar_start || s >= bar_end {
                        continue;
                    }
                    slices.push((s.max(bar_start) - bar_start, t.min(bar_end) - bar_start, e.midi, s < bar_start, t > bar_end, i));
                }
                slices.sort_by_key(|x| (x.0, x.1, x.2));
                // Chords: slices with the same start, end and voice they go on in. Voices:
                // chords that do not overlap, a tied note first in the voice it began in.
                let mut chords: Vec<(i64, i64, Option<usize>, Vec<(i32, bool, bool)>, Vec<usize>)> = Vec::new();
                for (s, t, m, from, on, i) in slices {
                    let wanted = if from { tied_voice.get(&i).copied() } else { None };
                    match chords.iter_mut().find(|c| c.0 == s && c.1 == t && c.2 == wanted) {
                        Some(c) => {
                            c.3.push((m, from, on));
                            c.4.push(i);
                        }
                        None => chords.push((s, t, wanted, vec![(m, from, on)], vec![i])),
                    }
                }
                let mut voices: Vec<Vec<(i64, i64, Option<usize>, Vec<(i32, bool, bool)>, Vec<usize>)>> = Vec::new();
                let (tied, free): (Vec<_>, Vec<_>) = chords.into_iter().partition(|c| c.2.is_some());
                let mut rest = Vec::new();
                for chord in tied {
                    let v = chord.2.unwrap_or(0);
                    while voices.len() <= v {
                        voices.push(Vec::new());
                    }
                    if voices[v].last().is_none_or(|l| l.1 <= chord.0) {
                        voices[v].push(chord);
                    } else {
                        rest.push(chord);
                    }
                }
                rest.extend(free);
                rest.sort_by_key(|c| (c.0, c.1));
                for chord in rest {
                    match voices.iter_mut().find(|v| v.last().is_none_or(|l| l.1 <= chord.0)) {
                        Some(v) => v.push(chord),
                        None => voices.push(vec![chord]),
                    }
                }
                tied_voice.clear();
                for (v, voice) in voices.iter().enumerate() {
                    for chord in voice {
                        for (k, (_, _, on)) in chord.3.iter().enumerate() {
                            if *on {
                                tied_voice.insert(chord.4[k], v);
                            }
                        }
                    }
                }
                if voices.is_empty() {
                    let _ = writeln!(out, "      <note><rest measure=\"yes\"/><duration>{}</duration><voice>1</voice></note>", section.bar);
                }
                for (v, voice) in voices.iter().enumerate() {
                    if v > 0 {
                        let _ = writeln!(out, "      <backup><duration>{}</duration></backup>", section.bar);
                    }
                    let mut at = 0;
                    for (s, t, _, notes, _) in voice {
                        if *s > at {
                            for (d, kind, dot) in pieces(s - at) {
                                let _ = writeln!(
                                    out,
                                    "      <note><rest/><duration>{}</duration><voice>{}</voice><type>{}</type>{}</note>",
                                    d,
                                    v + 1,
                                    kind,
                                    if dot { "<dot/>" } else { "" }
                                );
                            }
                        }
                        let parts = pieces(t - s);
                        for (k, (d, kind, dot)) in parts.iter().enumerate() {
                            for (c, (m, from, on)) in notes.iter().enumerate() {
                                let tie_before = k > 0 || *from;
                                let tie_after = k + 1 < parts.len() || *on;
                                let mut ties = String::new();
                                let mut tied = String::new();
                                if tie_before {
                                    ties.push_str("<tie type=\"stop\"/>");
                                    tied.push_str("<tied type=\"stop\"/>");
                                }
                                if tie_after {
                                    ties.push_str("<tie type=\"start\"/>");
                                    tied.push_str("<tied type=\"start\"/>");
                                }
                                let _ = writeln!(
                                    out,
                                    "      <note>{}{}<duration>{}</duration>{}<voice>{}</voice><type>{}</type>{}{}</note>",
                                    if c > 0 { "<chord/>" } else { "" },
                                    pitch_xml(*m, flats),
                                    d,
                                    ties,
                                    v + 1,
                                    kind,
                                    if *dot { "<dot/>" } else { "" },
                                    if tied.is_empty() { String::new() } else { format!("<notations>{}</notations>", tied) }
                                );
                            }
                        }
                        at = *t;
                    }
                    if at < section.bar {
                        for (d, kind, dot) in pieces(section.bar - at) {
                            let _ = writeln!(
                                out,
                                "      <note><rest/><duration>{}</duration><voice>{}</voice><type>{}</type>{}</note>",
                                d,
                                v + 1,
                                kind,
                                if dot { "<dot/>" } else { "" }
                            );
                        }
                    }
                }
                out.push_str("    </measure>\n");
                measure += 1;
            }
        }
        out.push_str("  </part>\n");
    }
    out.push_str("</score-partwise>\n");
    out
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_score_has_parts_measures_ties_and_rests() {
        let source = "bpm 100\nscale D_minor\nsection a\n  flute octave 4 h.5 h8 h.10\n  bass octave 2 w1 | w5 |\nend_section\nplay a\n";
        let compiled = crate::driver::compile_with(source, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let xml = musicxml(&compiled.song, "Test");
        assert!(xml.contains("<part-name>flute</part-name>") && xml.contains("<part-name>bass</part-name>"));
        assert_eq!(xml.matches("<measure number=").count(), 4, "2 bars x 2 parts");
        // h8 (beats 4-5) crosses the bar line: tied.
        assert!(xml.contains("<tie type=\"start\"/>") && xml.contains("<tie type=\"stop\"/>"));
        assert!(xml.contains("<key><fifths>-1</fifths></key>"), "D minor has one flat");
        assert!(xml.contains("<clef><sign>F</sign><line>4</line></clef>"), "the bass reads in bass clef");
        assert!(xml.contains("<rehearsal>a</rehearsal>"));
        // Every measure adds up: the durations of each voice fill the bar.
        for measure in xml.split("<measure number=").skip(1) {
            let total: i64 = measure
                .split("<note>")
                .skip(1)
                .filter(|n| !n.starts_with("<chord/>"))
                .map(|n| n.split("<duration>").nth(1).and_then(|d| d.split('<').next()).and_then(|d| d.parse::<i64>().ok()).unwrap_or(0))
                .sum();
            assert_eq!(total, 4 * DIVISIONS, "{}", measure);
        }
    }

    #[test]
    fn test_the_declared_key_is_the_key_signature() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/songs/rock_gravel_road.slt");
        let compiled = crate::driver::compile_with(&std::fs::read_to_string(path).unwrap(), None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let xml = musicxml(&compiled.song, "Rock");
        // E minor (1 sharp), then F# minor (3 sharps) where the song moves up: never the
        // 6 sharps the outro's notes were guessed as.
        let keys: std::collections::BTreeSet<&str> = xml.split("<fifths>").skip(1).filter_map(|k| k.split('<').next()).collect();
        assert_eq!(keys.into_iter().collect::<Vec<_>>(), vec!["1", "3"], "the key signatures");
        // A short section with no key of its own keeps the one before it.
        let source = "scale Bb_major\nsection a\n  flute octave 4 w1 | w5 |\nend_section\nsection b\n  flute octave 4 w5 & 7 |\nend_section\nplay a, b\n";
        let compiled = crate::driver::compile_with(source, None, false, None, false);
        let xml = musicxml(&compiled.song, "Bb");
        assert_eq!(xml.matches("<fifths>-2</fifths>").count(), 1, "{}", xml);
        assert!(!xml.contains("<fifths>-1</fifths>") && !xml.contains("<fifths>1</fifths>"));
    }

    #[test]
    fn test_a_tied_note_stays_in_its_voice() {
        let source = "time_signature 3/4\nsection a\n  piano h.E3 ~ | h.E3\n  piano eC5 hC5 eD5 ~ | h.D5\nend_section\nplay a\n";
        let compiled = crate::driver::compile_with(source, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let xml = musicxml(&compiled.song, "Ties");
        let voice_of = |step: &str, octave: &str, tie: &str| -> Vec<String> {
            xml.lines()
                .filter(|l| l.contains(&format!("<step>{}</step><octave>{}</octave>", step, octave)) && l.contains(tie))
                .filter_map(|l| l.split("<voice>").nth(1).and_then(|v| v.split('<').next()).map(String::from))
                .collect()
        };
        for (step, octave) in [("E", "3"), ("D", "5")] {
            let starts = voice_of(step, octave, "<tie type=\"start\"/>");
            let stops = voice_of(step, octave, "<tie type=\"stop\"/>");
            assert!(!starts.is_empty() && starts == stops, "{}{}: tie starts in voices {:?}, stops in {:?}", step, octave, starts, stops);
        }
    }

    #[test]
    fn test_pieces_split_odd_lengths() {
        assert_eq!(pieces(36), vec![(36, "quarter", true)]);
        assert_eq!(pieces(60).iter().map(|p| p.0).sum::<i64>(), 60);
        assert_eq!(pieces(60)[0], (48, "half", false));
    }
}
