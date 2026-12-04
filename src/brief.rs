//! A song's brief: what the song was asked to be, kept at the top of its own file, so salt
//! can check the song against it.
//!
//! A brief turns a description in plain words ("rainy study hall at night, lo-fi, a melody
//! that goes somewhere") into things salt can measure: tempo, key, form, which section is
//! the climax, which parts play and which must not. The music itself never reads it.
//!
//! ```salt
//! brief "rainy study hall at night, lo-fi, a melody that goes somewhere"
//!   mood calm, wistful
//!   for track
//!   tempo 72-84          // chosen
//!   key minor
//!   form intro a b a outro
//!   climax b
//!   quiet intro outro
//!   lead rhodes
//!   parts rhodes bass kick snare hihat
//!   avoid bell
//! end_brief
//! ```
//!
//! A line ending in `// chosen` is a choice made for the user rather than something they
//! asked for; reports mark it, so they can see which is which.

use crate::music::{MusicEngine, RenderedSong};
use std::collections::BTreeSet;

/// What a game or a track needs from the song.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// Music a game plays: sections loop as states, and every sound must be allowed to ship.
    Game,
    /// A piece with a beginning and an end.
    Track,
}

/// One line of a brief, with where it is and whether it was chosen rather than asked for.
#[derive(Debug, Clone)]
pub struct Field<T> {
    pub value: T,
    pub line: usize,
    pub chosen: bool,
}

/// A song's brief (see the module documentation).
#[derive(Debug, Clone, Default)]
pub struct Brief {
    /// The line `brief` is on.
    pub line: usize,
    /// The description as the user gave it.
    pub says: Option<String>,
    pub mood: Option<Field<Vec<String>>>,
    pub uses: Option<Field<Use>>,
    /// Beats per minute, lowest and highest.
    pub tempo: Option<Field<(f64, f64)>>,
    /// `minor`, `dorian`, or a root and mode like `A minor`.
    pub key: Option<Field<String>>,
    pub time: Option<Field<(u32, u32)>>,
    /// Seconds, shortest and longest.
    pub length: Option<Field<(f64, f64)>>,
    /// The sections in the order they play.
    pub form: Option<Field<Vec<String>>>,
    /// The section that should be the loudest.
    pub climax: Option<Field<String>>,
    /// Sections that should be quieter than most.
    pub quiet: Option<Field<Vec<String>>>,
    /// The part that carries the tune.
    pub lead: Option<Field<String>>,
    /// Parts (instruments, patches or drums) that must play.
    pub parts: Option<Field<Vec<String>>>,
    /// Parts or sounds that must not play.
    pub avoid: Option<Field<Vec<String>>>,
    /// The highest intensity layer a game can bring in.
    pub layers: Option<Field<u8>>,
    /// What makes this song itself: deliberate choices, in words (not measured).
    pub character: Vec<Field<String>>,
}

/// A brief line's problem: its line number and what is wrong.
pub type Problem = (usize, String, Option<String>);

const FIELDS: &str = "mood, for, tempo, key, time, length, form, climax, quiet, lead, parts, avoid, layers, character";
const MODES: [&str; 9] = ["major", "minor", "dorian", "phrygian", "lydian", "mixolydian", "locrian", "pentatonic", "blues"];

/// The brief in `source`, if it has one. Problems carry the line they are on.
pub fn parse(source: &str) -> Result<Option<Brief>, Vec<Problem>> {
    let lines: Vec<&str> = source.lines().collect();
    let Some(start) = lines.iter().position(|l| first_word(l) == Some("brief")) else { return Ok(None) };
    let mut problems = Vec::new();
    let mut brief = Brief { line: start + 1, ..Brief::default() };
    let (head, _) = split_comment(lines[start]);
    let rest = head.trim_start().strip_prefix("brief").unwrap_or("").trim();
    if !rest.is_empty() {
        match quoted(rest) {
            Some(text) => brief.says = Some(text),
            None => problems.push((start + 1, "Put the description in quotes: brief \"what the song should be\"".to_string(), None)),
        }
    }
    let Some(end) = lines.iter().skip(start + 1).position(|l| first_word(l) == Some("end_brief")).map(|i| i + start + 1) else {
        problems.push((start + 1, "This brief has no end_brief".to_string(), Some("Close it with end_brief on its own line".to_string())));
        return Err(problems);
    };
    for (i, raw) in lines.iter().enumerate().take(end).skip(start + 1) {
        let line = i + 1;
        let (text, comment) = split_comment(raw);
        let chosen = comment.is_some_and(|c| c.trim().to_lowercase().starts_with("chosen"));
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let (word, value) = text.split_once(char::is_whitespace).map_or((text, ""), |(w, v)| (w, v.trim()));
        let words =
            || value.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).map(str::to_string).collect::<Vec<_>>();
        match word {
            "brief" => problems.push((line, "A song has one brief; this one has no end_brief before the next".to_string(), None)),
            "mood" => brief.mood = field(line, chosen, words()),
            "for" => match value {
                "game" => brief.uses = field(line, chosen, Use::Game),
                "track" => brief.uses = field(line, chosen, Use::Track),
                _ => problems.push((line, format!("Expected `for game` or `for track`, not `for {}`", value), None)),
            },
            "tempo" => match range(value, |s| s.parse::<f64>().ok().filter(|b| (20.0..=400.0).contains(b))) {
                Some(r) => brief.tempo = field(line, chosen, r),
                None => problems.push((line, format!("Expected a tempo from 20 to 400 or a range like 72-84, not `{}`", value), None)),
            },
            "key" => {
                let mode = value.split_whitespace().last().unwrap_or("").to_lowercase();
                let parts: Vec<&str> = value.split_whitespace().collect();
                let root_ok = parts.len() == 1 || (parts.len() == 2 && pitch_class(parts[0]).is_some());
                if MODES.contains(&mode.as_str()) && root_ok {
                    brief.key = field(line, chosen, value.to_string());
                } else {
                    problems.push((line, format!("Expected a mode ({}) or a key like `A minor`, not `{}`", MODES.join(", "), value), None));
                }
            }
            "time" => match value.split_once('/').and_then(|(a, b)| Some((a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?))) {
                Some((a, b)) if a > 0 && [1, 2, 4, 8, 16].contains(&b) => brief.time = field(line, chosen, (a, b)),
                _ => problems.push((line, format!("Expected a time signature like 3/4, not `{}`", value), None)),
            },
            "length" => match range(value, seconds) {
                Some((a, b)) if b <= 3600.0 => brief.length = field(line, chosen, (a, b)),
                _ => problems.push((line, format!("Expected a length like 2:30 or a range like 1:30-2:30, not `{}`", value), None)),
            },
            "form" => brief.form = field(line, chosen, words()),
            "climax" => brief.climax = field(line, chosen, value.to_string()),
            "quiet" => brief.quiet = field(line, chosen, words()),
            "lead" => brief.lead = field(line, chosen, value.to_string()),
            "parts" => brief.parts = field(line, chosen, words()),
            "avoid" => brief.avoid = field(line, chosen, words()),
            "layers" => match value.parse::<u8>() {
                Ok(n) if n <= 9 => brief.layers = field(line, chosen, n),
                _ => problems.push((line, format!("Expected the highest layer, 0 to 9, not `{}`", value), None)),
            },
            "character" => match quoted(value) {
                Some(text) => brief.character.push(Field { value: text, line, chosen }),
                None => problems.push((
                    line,
                    "Put the character in quotes: character \"the bass carries the tune in the breakdown\"".to_string(),
                    None,
                )),
            },
            other => {
                problems.push((line, format!("A brief has no `{}`", other), Some(format!("A brief line starts with one of: {}", FIELDS))))
            }
        }
        let empty = matches!(word, "mood" | "form" | "climax" | "quiet" | "lead" | "parts" | "avoid") && value.is_empty();
        if empty {
            problems.push((line, format!("`{}` needs a value", word), None));
        }
    }
    if lines.iter().skip(end + 1).any(|l| first_word(l) == Some("brief")) {
        problems.push((start + 1, "A song has one brief".to_string(), None));
    }
    if problems.is_empty() {
        Ok(Some(brief))
    } else {
        Err(problems)
    }
}

fn field<T>(line: usize, chosen: bool, value: T) -> Option<Field<T>> {
    Some(Field { value, line, chosen })
}

/// The first word of a line, ignoring indentation.
fn first_word(line: &str) -> Option<&str> {
    line.split_whitespace().next()
}

/// A line's text and its `//` comment, if any (not inside quotes).
fn split_comment(line: &str) -> (&str, Option<&str>) {
    let mut quoted = false;
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        match bytes[i] {
            b'"' => quoted = !quoted,
            b'/' if !quoted && bytes.get(i + 1) == Some(&b'/') => return (&line[..i], Some(&line[i + 2..])),
            _ => {}
        }
    }
    (line, None)
}

fn quoted(text: &str) -> Option<String> {
    let t = text.trim();
    (t.len() >= 2 && t.starts_with('"') && t.ends_with('"')).then(|| t[1..t.len() - 1].to_string())
}

/// `72` or `72-84`, read by `one`.
fn range(text: &str, one: impl Fn(&str) -> Option<f64>) -> Option<(f64, f64)> {
    let (a, b) = match text.split_once('-') {
        Some((a, b)) => (one(a.trim())?, one(b.trim())?),
        None => {
            let v = one(text.trim())?;
            (v, v)
        }
    };
    (a <= b).then_some((a, b))
}

/// `2:30` or `150` (seconds).
fn seconds(text: &str) -> Option<f64> {
    let v = match text.split_once(':') {
        Some((m, s)) => m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok().filter(|s| *s < 60.0)?,
        None => text.parse::<f64>().ok()?,
    };
    (v > 0.0).then_some(v)
}

fn pitch_class(name: &str) -> Option<i32> {
    let mut chars = name.chars();
    let base: i32 = match chars.next()?.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let shift = match chars.as_str() {
        "" => 0,
        "#" => 1,
        "b" => -1,
        _ => return None,
    };
    Some((base + shift).rem_euclid(12))
}

/// How a brief line came out: met, missed, or something salt cannot measure.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Met(String),
    Missed(String),
    /// Not measurable: for the writer (and the listener) to judge.
    Listen(String),
}

/// The song's own key line, like `A minor`.
fn key_line(source: &str) -> Option<String> {
    let mut in_brief = false;
    let outside = source.lines().filter(|l| match first_word(l) {
        Some("brief") => {
            in_brief = true;
            false
        }
        Some("end_brief") => {
            in_brief = false;
            false
        }
        _ => !in_brief,
    });
    outside.take_while(|l| first_word(l) != Some("section")).find_map(|l| {
        let (text, _) = split_comment(l);
        let mut words = text.split_whitespace();
        (words.next() == Some("key")).then(|| words.collect::<Vec<_>>().join(" "))
    })
}

/// Every part that plays: instrument and patch names, built-in sounds, drums.
fn parts_playing(song: &MusicEngine) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for section in song.sections.values() {
        for note in &section.notes {
            names.insert(note.wave.name().to_string());
            if let Some(patch) = &note.synth {
                names.insert(patch.name.clone());
            }
        }
        if !section.notes.is_empty() {
            if let Some(label) = &section.label {
                names.insert(label.clone());
            }
        }
        names.extend(section.instrument_events.keys().cloned());
    }
    names
}

fn fmt_time(s: f64) -> String {
    format!("{}:{:02}", (s / 60.0) as usize, (s % 60.0).round() as usize)
}

fn fmt_range(a: f64, b: f64, show: impl Fn(f64) -> String) -> String {
    if a == b {
        show(a)
    } else {
        format!("{}-{}", show(a), show(b))
    }
}

/// The brief's lines, checked against the song. `rendered` adds the loudness checks
/// (`climax`, `quiet`) and which part carries the tune (`lead`).
pub fn check(brief: &Brief, song: &MusicEngine, source: &str, rendered: Option<&RenderedSong>) -> Vec<(usize, bool, Verdict)> {
    let mut out: Vec<(usize, bool, Verdict)> = Vec::new();
    let mut push = |line: usize, chosen: bool, v: Verdict| out.push((line, chosen, v));
    let playing = parts_playing(song);
    let order = song.arrangement();

    if let Some(f) = &brief.mood {
        push(
            f.line,
            f.chosen,
            Verdict::Listen(format!(
                "mood {}: not measured; analyze_song's arc, chords and register say how close it is",
                f.value.join(", ")
            )),
        );
    }
    if let Some(f) = &brief.uses {
        match f.value {
            Use::Game => {
                let mut not_shipping: BTreeSet<String> = BTreeSet::new();
                for section in song.sections.values() {
                    for note in &section.notes {
                        if let Some(sampler) = &note.sampler {
                            let file = crate::soundfont::split(&sampler.0.source).0;
                            if !crate::setup::ships(&file) {
                                not_shipping.insert(section.label.clone().unwrap_or_else(|| file.display().to_string()));
                            }
                        }
                    }
                }
                if not_shipping.is_empty() {
                    push(f.line, f.chosen, Verdict::Met("for game: every sound may ship inside a game".into()));
                } else {
                    let list = not_shipping.into_iter().collect::<Vec<_>>().join(", ");
                    push(
                        f.line,
                        f.chosen,
                        Verdict::Missed(format!("for game: {} may not ship inside a game; use instruments instrument_catalog marks [ships], built-in sounds or a patch", list)),
                    );
                }
            }
            Use::Track => push(f.line, f.chosen, Verdict::Listen("for track: give it a real ending (render_song with loop: false)".into())),
        }
    }
    if let Some(f) = &brief.tempo {
        let (a, b) = f.value;
        let bpm = song.bpm;
        let asked = fmt_range(a, b, |v| format!("{}", v));
        if bpm >= a - 0.5 && bpm <= b + 0.5 {
            push(f.line, f.chosen, Verdict::Met(format!("tempo {:.0} bpm (brief: {})", bpm, asked)));
        } else {
            push(f.line, f.chosen, Verdict::Missed(format!("tempo is {:.0} bpm; the brief says {}", bpm, asked)));
        }
    }
    if let Some(f) = &brief.key {
        let wanted: Vec<String> = f.value.split_whitespace().map(str::to_lowercase).collect();
        match key_line(source) {
            None => push(f.line, f.chosen, Verdict::Missed(format!("the song has no `key` line; the brief says {}", f.value))),
            Some(key) => {
                let have: Vec<String> = key.split_whitespace().map(str::to_lowercase).collect();
                let mode_ok = have.last() == wanted.last();
                let root_ok = wanted.len() < 2 || (have.len() >= 2 && pitch_class(&have[0]) == pitch_class(&wanted[0]));
                if mode_ok && root_ok {
                    push(f.line, f.chosen, Verdict::Met(format!("key {} (brief: {})", key, f.value)));
                } else {
                    push(f.line, f.chosen, Verdict::Missed(format!("the song is in {}; the brief says {}", key, f.value)));
                }
            }
        }
    }
    if let Some(f) = &brief.time {
        let (a, b) = (song.time_signature.0 as u32, song.time_signature.1 as u32);
        if (a, b) == f.value {
            push(f.line, f.chosen, Verdict::Met(format!("time {}/{}", a, b)));
        } else {
            push(f.line, f.chosen, Verdict::Missed(format!("the song is in {}/{}; the brief says {}/{}", a, b, f.value.0, f.value.1)));
        }
    }
    if let Some(f) = &brief.length {
        let (a, b) = f.value;
        // One length is a target: within a tenth either way.
        let (lo, hi) = if a == b { (a * 0.9, a * 1.1) } else { (a, b) };
        let seconds = song.duration_seconds();
        let asked = fmt_range(a, b, fmt_time);
        if seconds >= lo - 0.5 && seconds <= hi + 0.5 {
            push(f.line, f.chosen, Verdict::Met(format!("length {} (brief: {})", fmt_time(seconds), asked)));
        } else {
            push(f.line, f.chosen, Verdict::Missed(format!("the song is {} long; the brief says {}", fmt_time(seconds), asked)));
        }
    }
    if let Some(f) = &brief.form {
        let missing: Vec<&String> = f.value.iter().filter(|s| !song.sections.contains_key(*s)).collect();
        if !missing.is_empty() {
            let list = missing.iter().map(|s| format!("'{}'", s)).collect::<Vec<_>>().join(", ");
            push(f.line, f.chosen, Verdict::Missed(format!("form: no section {}", list)));
        } else if order == f.value {
            push(f.line, f.chosen, Verdict::Met(format!("form {}", order.join(" "))));
        } else {
            push(
                f.line,
                f.chosen,
                Verdict::Missed(format!("the song plays {}; the brief's form is {}", order.join(" "), f.value.join(" "))),
            );
        }
    }
    if let Some(f) = &brief.parts {
        let missing: Vec<&String> = f.value.iter().filter(|p| !playing.contains(*p)).collect();
        if missing.is_empty() {
            push(f.line, f.chosen, Verdict::Met(format!("parts {}", f.value.join(" "))));
        } else {
            let list = missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
            push(f.line, f.chosen, Verdict::Missed(format!("not playing: {}", list)));
        }
    }
    if let Some(f) = &brief.avoid {
        let used: Vec<&String> = f.value.iter().filter(|p| playing.contains(*p)).collect();
        if used.is_empty() {
            push(f.line, f.chosen, Verdict::Met(format!("avoids {}", f.value.join(", "))));
        } else {
            let list = used.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
            push(f.line, f.chosen, Verdict::Missed(format!("plays {}, which the brief avoids", list)));
        }
    }
    if let Some(f) = &brief.layers {
        let highest = song
            .sections
            .values()
            .flat_map(|s| s.notes.iter().map(|n| n.layer).chain(s.instrument_layers.values().flatten().copied()))
            .max()
            .unwrap_or(0);
        if highest == f.value {
            push(f.line, f.chosen, Verdict::Met(format!("layers up to {}", highest)));
        } else {
            push(f.line, f.chosen, Verdict::Missed(format!("the highest layer is {}; the brief says {}", highest, f.value)));
        }
    }
    if let Some(f) = &brief.lead {
        if !playing.contains(&f.value) {
            push(f.line, f.chosen, Verdict::Missed(format!("the lead, {}, does not play", f.value)));
        } else {
            let tunes = crate::analysis::tune_parts(song);
            let led = tunes.iter().filter(|(_, part)| part.as_deref() == Some(f.value.as_str())).count();
            let with_tune: Vec<&(String, Option<String>)> = tunes.iter().filter(|(_, p)| p.is_some()).collect();
            if with_tune.is_empty() || led * 2 >= with_tune.len() {
                push(f.line, f.chosen, Verdict::Met(format!("lead {} carries the tune in {} of {} sections", f.value, led, tunes.len())));
            } else {
                let others: BTreeSet<&str> =
                    with_tune.iter().filter_map(|(_, p)| p.as_deref()).filter(|p| *p != f.value.as_str()).collect();
                push(
                    f.line,
                    f.chosen,
                    Verdict::Missed(format!(
                        "{} carries the tune in only {} of {} sections; {} sounds like the tune elsewhere",
                        f.value,
                        led,
                        with_tune.len(),
                        others.into_iter().collect::<Vec<_>>().join(", ")
                    )),
                );
            }
        }
    }
    let loudness = rendered.map(crate::analysis::section_loudness);
    if let Some(f) = &brief.climax {
        match &loudness {
            None => push(f.line, f.chosen, Verdict::Listen(format!("climax {}: analyze_song measures it", f.value))),
            Some(rows) if !rows.iter().any(|(n, _)| *n == f.value) => {
                push(f.line, f.chosen, Verdict::Missed(format!("climax: section '{}' does not play", f.value)))
            }
            Some(rows) => {
                let (loudest, db) = rows.iter().fold((String::new(), f64::MIN), |m, (n, d)| if *d > m.1 { (n.clone(), *d) } else { m });
                let here = rows.iter().filter(|(n, _)| *n == f.value).map(|(_, d)| *d).fold(f64::MIN, f64::max);
                if loudest == f.value || db - here < 0.5 {
                    push(f.line, f.chosen, Verdict::Met(format!("climax {} is the loudest section ({:.1} dB)", f.value, here)));
                } else {
                    push(
                        f.line,
                        f.chosen,
                        Verdict::Missed(format!(
                            "'{}' is the loudest section ({:.1} dB), not the climax '{}' ({:.1} dB)",
                            loudest, db, f.value, here
                        )),
                    );
                }
            }
        }
    }
    if let Some(f) = &brief.quiet {
        match &loudness {
            None => push(f.line, f.chosen, Verdict::Listen(format!("quiet {}: analyze_song measures it", f.value.join(" ")))),
            Some(rows) => {
                let mut levels: Vec<f64> = rows.iter().map(|(_, d)| *d).collect();
                levels.sort_by(|a, b| a.total_cmp(b));
                let median = levels.get(levels.len() / 2).copied().unwrap_or(0.0);
                let loud: Vec<String> = f
                    .value
                    .iter()
                    .filter_map(|name| {
                        let level = rows.iter().filter(|(n, _)| n == name).map(|(_, d)| *d).fold(f64::MIN, f64::max);
                        if level == f64::MIN {
                            Some(format!("'{}' does not play", name))
                        } else if level > median - 1.0 {
                            Some(format!("'{}' ({:.1} dB, the song's middle is {:.1})", name, level, median))
                        } else {
                            None
                        }
                    })
                    .collect();
                if loud.is_empty() {
                    push(f.line, f.chosen, Verdict::Met(format!("quiet {}", f.value.join(" "))));
                } else {
                    push(f.line, f.chosen, Verdict::Missed(format!("not quiet: {}", loud.join(", "))));
                }
            }
        }
    }
    for f in &brief.character {
        push(f.line, f.chosen, Verdict::Listen(format!("character \"{}\": not measured; check it is there", f.value)));
    }
    out.sort_by_key(|(line, _, _)| *line);
    out
}

/// The brief's verdicts as a report section.
pub fn report(brief: &Brief, song: &MusicEngine, source: &str, rendered: Option<&RenderedSong>) -> String {
    use std::fmt::Write;
    let verdicts = check(brief, song, source, rendered);
    let mut out = String::new();
    match &brief.says {
        Some(says) => {
            let _ = writeln!(out, "BRIEF \"{}\"", says);
        }
        None => {
            let _ = writeln!(out, "BRIEF");
        }
    }
    for (line, chosen, verdict) in &verdicts {
        let (mark, text) = match verdict {
            Verdict::Met(t) => ("ok", t),
            Verdict::Missed(t) => ("!", t),
            Verdict::Listen(t) => ("?", t),
        };
        let _ = writeln!(out, "  {:<2} {}{}  (line {})", mark, text, if *chosen { " [chosen]" } else { "" }, line);
    }
    let missed = verdicts.iter().filter(|(_, _, v)| matches!(v, Verdict::Missed(_))).count();
    if missed > 0 {
        let _ = writeln!(out, "  {} brief line(s) not met: change the song, or the brief if the user agrees", missed);
    }
    out
}

// ---- planning: from the user's words to a brief ----------------------------------------

/// Genre words and the `song_examples` genre that fits them.
const GENRES: [(&str, &str); 22] = [
    ("lofi", "lofi"),
    ("lo-fi", "lofi"),
    ("chill", "lofi"),
    ("rock", "rock"),
    ("guitar", "rock"),
    ("orchestral", "orchestral"),
    ("orchestra", "orchestral"),
    ("epic", "orchestral"),
    ("cinematic", "orchestral"),
    ("chiptune", "chiptune"),
    ("8-bit", "chiptune"),
    ("nes", "chiptune"),
    ("retro", "chiptune"),
    ("trap", "trap"),
    ("hip-hop", "trap"),
    ("funk", "funk"),
    ("jazz", "jazz"),
    ("swing", "jazz"),
    ("boss", "battle"),
    ("battle", "battle"),
    ("village", "village"),
    ("adventure", "adventure"),
];

/// What can be read straight from the words: numbers with units, game or track, instruments
/// and drums salt knows, genres with an example song. The rest is for the writer to read.
pub fn found_in(words: &str) -> Vec<String> {
    let lower = words.to_lowercase();
    let tokens: Vec<String> = lower
        .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == ':' || c == '.'))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let mut found = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        let next = tokens.get(i + 1).map(String::as_str).unwrap_or("");
        if let Ok(n) = t.parse::<f64>() {
            if next.starts_with("bpm") {
                found.push(format!("tempo {}", n));
            } else if next.starts_with("min") {
                found.push(format!("length {}", fmt_time(n * 60.0)));
            } else if next.starts_with("sec") {
                found.push(format!("length {}", fmt_time(n)));
            }
        } else if let Some(rest) = t.strip_suffix("bpm") {
            if let Ok(n) = rest.parse::<f64>() {
                found.push(format!("tempo {}", n));
            }
        } else if t.contains(':') && seconds(t).is_some() {
            found.push(format!("length {}", t));
        }
    }
    let has = |w: &str| tokens.iter().any(|t| t == w);
    if ["game", "level", "menu", "loop", "looping", "background"].iter().any(|w| has(w)) {
        found.push("for game (the words mention a game or a loop)".to_string());
    } else if ["track", "single", "album", "ending", "listen"].iter().any(|w| has(w)) {
        found.push("for track".to_string());
    }
    for (time, words) in [("3/4", ["waltz", "3/4"]), ("6/8", ["jig", "6/8"]), ("4/4", ["march", "4/4"])] {
        if words.iter().any(|w| has(w)) {
            found.push(format!("time {}", time));
        }
    }
    let sounds: Vec<&String> =
        tokens.iter().filter(|t| crate::music::Wave::parse(t).is_some() || crate::music::drum_name(t).is_some()).collect();
    if !sounds.is_empty() {
        let mut list: Vec<&str> = Vec::new();
        for s in sounds {
            if !list.contains(&s.as_str()) {
                list.push(s);
            }
        }
        found.push(format!("parts {} (named in the words)", list.join(" ")));
    }
    let mut genres: Vec<&str> = GENRES.iter().filter(|(w, _)| has(w) || lower.contains(&format!("{} ", w))).map(|(_, g)| *g).collect();
    genres.sort();
    genres.dedup();
    for g in genres {
        found.push(format!("genre: song_examples {} is a complete example to learn from (not to copy)", g));
    }
    if let Some(line) = composer_genres(words) {
        found.push(line);
    }
    found
}

/// The composer's genres in the words, part by part: "bossa nova (latin, 120-150 bpm) for the
/// verses; classic rock (rock, ...) for the chorus and bridge".
fn composer_genres(words: &str) -> Option<String> {
    use crate::compose::{genres, words::read};
    let mix = read(words)?;
    let about = |g: &genres::Genre| {
        let (lo, hi) = g.tempo.unwrap_or(genres::family(g.family).tempo);
        format!("{} ({}, {}-{} bpm)", g.name, g.family, lo, hi)
    };
    let text = if mix.is_single() {
        format!("genre {}", about(mix.focus))
    } else {
        let (f, w, t) = (mix.focus, mix.work, mix.tension);
        let parts = if f.name == w.name {
            format!("{} for the verses and chorus; {} for the bridge", about(f), about(t))
        } else if w.name == t.name {
            format!("{} for the verses; {} for the chorus and bridge", about(f), about(w))
        } else {
            format!("{} for the verses; {} for the chorus; {} for the bridge", about(f), about(w), about(t))
        };
        format!("genres {}", parts)
    };
    Some(format!("{}: compose_song writes a starting point in it (its own grooves, harmony and sounds)", text))
}

/// The guide `plan_song` gives: how to read the user's words into a brief, what salt found
/// in them, and a draft to fill.
pub fn plan(words: &str) -> String {
    let found = found_in(words);
    let found_text = if found.is_empty() {
        "  (nothing salt reads on its own: every line is yours to read from the words)".to_string()
    } else {
        found.iter().map(|f| format!("  {}", f)).collect::<Vec<_>>().join("\n")
    };
    let says = words.replace('"', "'");
    format!(
        r#"PLAN THE SONG FROM THE USER'S WORDS

They said: "{says}"

Before writing notes, turn this into a brief: a block at the top of the song file that the
music ignores and that check_song and analyze_song check the song against (BRIEF: `ok` met,
`!` missed, `?` not measurable, judge it yourself).

Found in the words by salt:
{found_text}

1. Keep their words: `brief "..."` holds them exactly.
2. Read what they asked for into lines, and no more:
   - speed (slow, laid back, driving, frantic, a number) -> tempo
   - feeling -> mood, and usually the mode (dark, sad, eerie -> minor, dorian, phrygian;
     bright, hopeful -> major, lydian, mixolydian)
   - where it plays -> for game (sections loop; every sound must ship) or for track (it ends)
   - shape (builds, explodes at the end, stays calm, a quiet middle) -> form, climax, quiet
   - instruments they name -> parts, and lead for the one with the tune; sounds they dislike -> avoid
   - length -> length
   - a reference to other music or a game -> its traits, in character lines; never its melodies,
     chords or sounds
3. Choose the rest on purpose and end those lines with `// chosen`, so the user sees what they
   asked for and what you decided. Choose for this song, not the default: vary tempo, mode, meter,
   form and the lead from song to song, and give one or two `character` lines saying what makes this
   song itself (an unusual lead, an odd meter, a bar of silence, the bass carrying the tune, a section
   without drums). In listening tests songs sounded alike when every motif was a dotted push and a
   leap, every ending a key change up a step, every form intro-build-climax.
4. Ask at most one question, and only if the answer changes the whole song (usually game or track,
   or a length that matters). Otherwise choose and say so.
5. Show the user the brief, chosen lines marked, and get their OK or changes before writing notes:
   changing a brief is cheap, rewriting a song is not.
6. Write the song under the brief. check_song, then analyze_song, until BRIEF shows no `!`, or the
   user agrees to change the brief.

A brief's lines (all optional; one each, except character):
brief "their words"
  mood calm, wistful             // words, not measured
  for game                       // or: for track
  tempo 72-84                    // or one number
  key minor                      // a mode, or a key like A minor (the song's key line must match)
  time 3/4
  length 1:30-2:30               // or one target, met within a tenth
  form intro a b a outro         // the sections in the order they play
  climax b                       // the loudest section (measured)
  quiet intro outro              // quieter than most of the song (measured)
  lead flute                     // the part that carries the tune (measured)
  parts flute harp bass kick     // instruments, patches, built-in sounds or drums that must play
  avoid bell                     // ones that must not
  layers 2                       // for game: the highest intensity layer
  character "the bass carries the tune in the breakdown"   // not measured
end_brief

Draft (fill every line from the words or mark it chosen; delete what this song does not need):
brief "{says}"
  mood
  for
  tempo
  key
  form
  climax
  lead
  parts
  character ""
end_brief
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SONG: &str = r#"brief "a calm piece for the study hall"
  mood calm, wistful
  for game
  tempo 72-84   // chosen
  key A minor
  time 4/4
  form a b
  climax b
  lead flute
  parts flute bass kick
  avoid bell
  layers 1
  character "the bass answers the flute"
end_brief
bpm 80
key A minor

section a
  flute p q1 q3 q5 q3 |
  bass octave 2 mp w1 |
end_section

section b
  flute f q5 q8 q5 q3 |
  bass octave 2 f w1 |
  kick layer 1 "x...x..."
end_section

play a, b
"#;

    #[test]
    fn a_brief_is_read_and_its_lines_kept_apart_from_the_music() {
        let brief = parse(SONG).unwrap().unwrap();
        assert_eq!(brief.says.as_deref(), Some("a calm piece for the study hall"));
        assert_eq!(brief.tempo.as_ref().map(|f| (f.value, f.chosen)), Some(((72.0, 84.0), true)));
        assert_eq!(brief.form.as_ref().unwrap().value, vec!["a", "b"]);
        assert_eq!(brief.uses.as_ref().unwrap().value, Use::Game);
        assert_eq!(brief.character.len(), 1);
        let compiled = crate::driver::compile(SONG, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        assert!(compiled.brief.is_some());
    }

    #[test]
    fn a_song_is_checked_against_its_brief() {
        let compiled = crate::driver::compile(SONG, None, false);
        let brief = compiled.brief.clone().unwrap();
        let rendered = compiled.song.render(22_050, false);
        let verdicts = check(&brief, &compiled.song, SONG, Some(&rendered));
        let missed: Vec<String> =
            verdicts.iter().filter_map(|(_, _, v)| if let Verdict::Missed(t) = v { Some(t.clone()) } else { None }).collect();
        assert!(missed.is_empty(), "{:?}", missed);
        assert!(verdicts.iter().any(|(_, _, v)| matches!(v, Verdict::Met(t) if t.starts_with("climax b"))));

        // The same brief over a different song: what it misses is named.
        let other =
            SONG.replace("bpm 80", "bpm 120").replace("key A minor\n\nsection", "key C major\n\nsection").replace("play a, b", "play b, a");
        let compiled = crate::driver::compile(&other, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let report = report(&compiled.brief.clone().unwrap(), &compiled.song, &other, None);
        assert!(report.contains("tempo is 120 bpm; the brief says 72-84 [chosen]"), "{}", report);
        assert!(report.contains("the song is in C major; the brief says A minor"), "{}", report);
        assert!(report.contains("the song plays b a; the brief's form is a b"), "{}", report);
        assert!(report.contains("? "), "{}", report);
    }

    #[test]
    fn a_wrong_brief_line_is_an_error_on_its_line() {
        let source = "brief \"x\"\n  tempo fast\n  colour blue\nend_brief\nsection a\n  piano w1 |\nend_section";
        let compiled = crate::driver::compile(source, None, false);
        assert_eq!(compiled.errors.len(), 2, "{:?}", compiled.errors);
        assert!(compiled.errors[0].contains("tempo from 20 to 400"), "{}", compiled.errors[0]);
        assert!(compiled.errors[0].contains("line 2"), "{}", compiled.errors[0]);
        assert!(compiled.errors[1].contains("A brief has no `colour`"), "{}", compiled.errors[1]);

        let open = crate::driver::compile("brief \"x\"\n  tempo 90\nsection a\n  piano w1 |\nend_section", None, false);
        assert!(open.errors.iter().any(|e| e.contains("no end_brief")), "{:?}", open.errors);
    }
    #[test]
    fn planning_reads_what_it_can_from_the_words() {
        let found = found_in("A 2:30 lo-fi loop for the study hall menu at 80 bpm, with piano and a soft kick");
        assert!(found.contains(&"tempo 80".to_string()), "{:?}", found);
        assert!(found.contains(&"length 2:30".to_string()), "{:?}", found);
        assert!(found.iter().any(|f| f.starts_with("for game")), "{:?}", found);
        assert!(found.iter().any(|f| f.starts_with("parts piano kick")), "{:?}", found);
        assert!(found.iter().any(|f| f.contains("song_examples lofi")), "{:?}", found);
        let found = found_in("bossa nova verses with a rock chorus for a menu");
        assert!(found.iter().any(|f| f.starts_with("genres bossa nova (latin") && f.contains("classic rock (rock")), "{:?}", found);
        let found = found_in("thrash metal at 180 bpm");
        assert!(found.iter().any(|f| f.starts_with("genre thrash metal (metal")), "{:?}", found);
        assert!(found_in("a tune for the afternoon").iter().all(|f| !f.starts_with("genre")));
        let guide = plan("a \"quiet\" waltz");
        assert!(guide.contains("brief \"a 'quiet' waltz\""), "{}", guide);
        assert!(guide.contains("time 3/4"), "{}", guide);
    }
}
