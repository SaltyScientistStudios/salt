//! The compile pipeline shared by the CLI and the MCP server:
//! source text -> tokens -> bytecode -> song.

use crate::error::{Error, ErrorReporter};
use crate::music::MusicEngine;
use crate::parser::Parser;
use crate::scanner;
use crate::vm::VM;
use std::path::PathBuf;

/// The result of compiling a song: the song itself, and what the compiler had to
/// say about it. Check [`Compiled::ok`] before playing or rendering `song`.
pub struct Compiled {
    /// The compiled song (empty when there are errors).
    pub song: MusicEngine,
    /// Problems that stop the song from being played or rendered.
    pub errors: Vec<String>,
    /// Things worth knowing that do not stop the song.
    pub warnings: Vec<String>,
    /// Output of `print` statements.
    pub output: Vec<String>,
    /// Which (pitch, phrase shift) each written note produced, by source token (for `upgrade`).
    pub pitches: std::collections::HashMap<usize, std::collections::BTreeSet<(i32, i32)>>,
    /// What the song was asked to be (its `brief ... end_brief` block), to check it against.
    pub brief: Option<crate::brief::Brief>,
}

impl Compiled {
    /// Whether the song compiled without errors.
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Compile `source`. `base_dir` is where relative sample paths are looked up
/// (normally the directory of the .slt file). With `echo`, `print` output goes
/// to stdout as it runs.
pub fn compile(source: &str, base_dir: Option<PathBuf>, echo: bool) -> Compiled {
    compile_named(source, base_dir, echo, None)
}

/// Like `compile`, naming the file in error locations (`song.slt:3:5`).
/// Sample libraries are used unless `SALT_NO_SAMPLES` is set.
pub fn compile_named(source: &str, base_dir: Option<PathBuf>, echo: bool, file: Option<String>) -> Compiled {
    compile_with(source, base_dir, echo, file, samples_enabled())
}

/// Whether sample libraries are used by default (`SALT_NO_SAMPLES` turns them off).
pub fn samples_enabled() -> bool {
    std::env::var_os("SALT_NO_SAMPLES").is_none_or(|v| v.is_empty() || v == "0") && crate::setup::samples_wanted()
}

/// Compile with every option. With `use_samples` false the song uses no sample
/// libraries: instruments play their built-in fallbacks and `drumkit` is ignored.
pub fn compile_with(source: &str, base_dir: Option<PathBuf>, echo: bool, file: Option<String>, use_samples: bool) -> Compiled {
    let tokens = scanner::scan_tokens(source);
    let mut parser = Parser::new(&tokens.token_list, source);
    parser.set_file(file.clone());
    let chunk = parser.parse();
    let mut errors = parser.errors();
    let brief = match crate::brief::parse(source) {
        Ok(brief) => brief,
        Err(problems) => {
            let mut reporter = ErrorReporter::new(source);
            reporter.set_file(file.clone());
            let found: Vec<Error> = problems
                .into_iter()
                .map(|(line, message, suggestion)| {
                    let error = Error::new(line, message);
                    match suggestion {
                        Some(s) => error.with_suggestion(s),
                        None => error,
                    }
                })
                .collect();
            errors.extend(reporter.render(&found));
            None
        }
    };
    if !errors.is_empty() {
        return Compiled { song: MusicEngine::new(), errors, warnings: Vec::new(), output: Vec::new(), pitches: Default::default(), brief };
    }

    let mut vm = VM::new().with_base_dir(base_dir).with_echo(echo).with_samples(use_samples);
    vm.process(&chunk);
    let song = vm.song();
    let mut runtime = std::mem::take(&mut vm.errors);
    let mut warnings = std::mem::take(&mut vm.warnings);

    let length = song.duration_seconds();
    if length > MAX_SONG_SECONDS {
        runtime.push(
            Error::new(1, format!("The song is {:.0} minutes long; the limit is {:.0} minutes", length / 60.0, MAX_SONG_SECONDS / 60.0))
                .with_suggestion("Use fewer repeats (loop N, play name*N)".to_string()),
        );
    }
    let work = synth_work(&song);
    if work > MAX_SYNTH_VOICE_SECONDS {
        runtime.push(
            Error::new(1, format!("The synth patches would play {:.0} voice-seconds; the limit is {:.0}", work, MAX_SYNTH_VOICE_SECONDS))
                .with_suggestion("Use fewer unison voices or oscillators, shorter notes or releases, or fewer notes".to_string()),
        );
    }
    if runtime.is_empty() {
        warnings.extend(arrangement_notes(&song));
    }
    let mut reporter = ErrorReporter::new(source);
    reporter.set_file(file);
    let errors = reporter.render(&runtime);
    for name in &song.section_order {
        let section = &song.sections[name];
        let has_children = song.sections.values().any(|s| s.parent.as_deref() == Some(name.as_str()));
        if section.parent.is_none() && section.instrument_events.is_empty() && section.notes.is_empty() && !has_children {
            warnings.push(format!("Section '{}' is empty, so it plays a bar of silence", name));
        }
    }

    Compiled { song, errors, warnings, output: std::mem::take(&mut vm.output), pitches: std::mem::take(&mut vm.pitch_origins), brief }
}

/// Notes on the arrangement, to keep room in the mix: too many parts at
/// once, parts crowding the bass or the same register, melodies that never
/// rest, and sections that all use the same instruments. Advice, not errors.
pub fn arrangement_notes(song: &MusicEngine) -> Vec<String> {
    let mut notes: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut instrument_sets: Vec<Vec<String>> = Vec::new();
    for name in song.arrangement() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some((members, beats)) = song.group(&name) else { continue };
        if beats <= 0.0 {
            continue;
        }
        // Each melodic line: its name and notes (start, end, midi).
        let lines: Vec<(String, Vec<(f64, f64, f64)>)> = members
            .iter()
            .filter(|m| !m.notes.is_empty())
            .map(|m| {
                let label = m.label.clone().unwrap_or_else(|| if m.parent.is_none() { "melody".into() } else { "synth".into() });
                let ns = m.notes.iter().map(|n| (n.start, n.start + n.duration, 69.0 + 12.0 * (n.frequency / 440.0).log2())).collect();
                (label, ns)
            })
            .collect();
        let mut set: Vec<String> = lines.iter().map(|(l, _)| l.clone()).collect();
        let mut drums: Vec<String> = members.iter().flat_map(|m| m.instrument_events.keys().cloned()).collect();
        set.append(&mut drums);
        set.sort();
        set.dedup();
        instrument_sets.push(set);

        // Sample the section every eighth note.
        let steps = (beats * 2.0).ceil() as usize;
        let sounding =
            |ns: &Vec<(f64, f64, f64)>, t: f64| ns.iter().filter(|(a, b, _)| *a <= t && t < *b).map(|(_, _, m)| *m).collect::<Vec<f64>>();
        let mut crowded = 0;
        let mut muddy = 0;
        let mut busiest = 0;
        let mut low_parts: Vec<String> = Vec::new();
        for k in 0..steps {
            let t = k as f64 * 0.5 + 0.01;
            let active: Vec<(&String, Vec<f64>)> =
                lines.iter().map(|(l, ns)| (l, sounding(ns, t))).filter(|(_, m)| !m.is_empty()).collect();
            busiest = busiest.max(active.len());
            if active.len() >= 6 {
                crowded += 1;
            }
            let low: Vec<&String> = active.iter().filter(|(_, m)| m.iter().any(|x| *x < 48.0)).map(|(l, _)| *l).collect();
            if low.len() >= 2 {
                muddy += 1;
                for l in low {
                    if !low_parts.contains(l) {
                        low_parts.push(l.clone());
                    }
                }
            }
        }
        if crowded * 2 > steps {
            notes.push(format!(
                "Arrangement: section '{}' has {} instrument lines playing at once for most of it; leave some out or let them take turns, so each part has room",
                name, busiest
            ));
        }
        if muddy * 4 > steps {
            notes.push(format!(
                "Arrangement: in section '{}', {} play below C3 at the same time, which muddies the bass; keep one part down there and move the others up an octave",
                name,
                low_parts.join(" and ")
            ));
        }
        // Two lines in the same register most of the time.
        for i in 0..lines.len() {
            for j in i + 1..lines.len() {
                let (mut both, mut close) = (0, 0);
                for k in 0..steps {
                    let t = k as f64 * 0.5 + 0.01;
                    let (a, b) = (sounding(&lines[i].1, t), sounding(&lines[j].1, t));
                    if a.is_empty() || b.is_empty() {
                        continue;
                    }
                    both += 1;
                    let mean = |v: &Vec<f64>| v.iter().sum::<f64>() / v.len() as f64;
                    if (mean(&a) - mean(&b)).abs() < 3.0 {
                        close += 1;
                    }
                }
                if both * 2 > steps && close * 3 > both * 2 && lines[i].0 != lines[j].0 {
                    notes.push(format!(
                        "Arrangement: in section '{}', {} and {} play in the same register most of the time and will blur together; move one an octave or give them turns",
                        name, lines[i].0, lines[j].0
                    ));
                }
            }
        }
        // A tune that never breathes: a high, moving line with no rest of a beat or more over 8+ bars.
        let bars = beats / song.sections[&name].time_signature.0.max(1.0);
        // Only the tune itself must breathe: the highest line that is not
        // playing chords (accompaniment patterns may keep moving).
        let chordal = |ns: &Vec<(f64, f64, f64)>| {
            let shared = ns.iter().filter(|(a, _, _)| ns.iter().filter(|(b, _, _)| (a - b).abs() < 1e-9).count() > 1).count();
            shared * 10 > ns.len() * 3
        };
        let average = |ns: &Vec<(f64, f64, f64)>| ns.iter().map(|(_, _, m)| m).sum::<f64>() / ns.len() as f64;
        let melody = lines.iter().filter(|(_, ns)| !chordal(ns)).max_by(|a, b| average(&a.1).partial_cmp(&average(&b.1)).unwrap());
        for (label, ns) in melody.into_iter() {
            let mut sorted = ns.clone();
            sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
            let average_length = sorted.iter().map(|(a, b, _)| b - a).sum::<f64>() / sorted.len() as f64;
            let average_pitch = average(ns);
            if bars < 8.0 || average_pitch < 60.0 || average_length >= 2.0 {
                continue; // short sections, bass lines and sustained pads are fine
            }
            let mut longest_gap: f64 = sorted.first().map_or(beats, |n| n.0);
            let mut reach: f64 = 0.0;
            for (a, b, _) in &sorted {
                longest_gap = longest_gap.max(a - reach);
                reach = reach.max(*b);
            }
            longest_gap = longest_gap.max(beats - reach);
            if longest_gap < 1.0 {
                notes.push(format!(
                    "Arrangement: the {} in section '{}' never rests for a whole beat in {} bars; leave gaps between phrases so the melody can breathe",
                    label, name, bars
                ));
            }
        }
    }
    if instrument_sets.len() >= 3 && instrument_sets.windows(2).all(|w| w[0] == w[1]) {
        notes.push(
            "Arrangement: every section uses the same instruments; vary them (fewer in verses and intros, more in choruses) so the song builds"
                .to_string(),
        );
    }
    notes.truncate(8);
    notes
}

/// The most synth sound a song may ask for: each note of a patch counts its voices (unison
/// times oscillators) times the seconds it sounds. About ten seconds of work for a computer.
pub const MAX_SYNTH_VOICE_SECONDS: f64 = 100_000.0;

/// How much synth sound the song asks for, in voice-seconds (see [`MAX_SYNTH_VOICE_SECONDS`]).
fn synth_work(song: &crate::music::MusicEngine) -> f64 {
    let mut work = 0.0;
    for name in song.arrangement() {
        let Some(timing) = song.section_timing(&name) else { continue };
        let seconds_per_beat = 60.0 / timing.bpm.max(1.0);
        for member in song.section_members(&name) {
            for note in &member.notes {
                let Some(patch) = &note.synth else { continue };
                let voices: usize =
                    patch.oscillators.iter().map(|o| if o.shape == crate::synth::Shape::Noise { 1 } else { patch.unison }).sum();
                let release = note.release.map_or(patch.envelope.release, |r| r as f64).min(10.0);
                work += voices as f64 * (note.duration * seconds_per_beat + release) * timing.loops.max(1) as f64;
            }
        }
    }
    work
}

/// Longest song `compile` accepts.
pub const MAX_SONG_SECONDS: f64 = 30.0 * 60.0;

/// The sample rates salt renders at.
pub const SAMPLE_RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;

/// A sample rate someone asked for, refused when out of range.
pub fn sample_rate(rate: u64) -> Result<u32, String> {
    u32::try_from(rate).ok().filter(|r| SAMPLE_RATES.contains(r)).ok_or_else(|| {
        format!(
            "A sample rate of {} Hz is out of range: use {} to {} (44100 or 48000 for most uses)",
            rate,
            SAMPLE_RATES.start(),
            SAMPLE_RATES.end()
        )
    })
}

/// Where a render may be written: only a `.wav` file, so a slip (the song's own path, a
/// picture, an `.mp3` name) never overwrites something else with WAV data.
pub fn wav_output(path: &std::path::Path) -> Result<(), String> {
    match path.extension().and_then(|e| e.to_str()) {
        Some(e) if e.eq_ignore_ascii_case("wav") => Ok(()),
        _ => Err(format!("salt writes WAV files: name the output with .wav (not {})", path.display())),
    }
}

/// A human readable overview: tempo, arrangement and length.
pub fn summary(song: &MusicEngine) -> String {
    let mut out = String::new();
    let arrangement = song.arrangement();
    if arrangement.is_empty() {
        return "No sections, so there is nothing to play.".to_string();
    }

    let mut t = 0.0;
    let mut lengths: std::collections::HashMap<&String, f64> = std::collections::HashMap::new();
    out.push_str("Arrangement:\n");
    if arrangement.len() > 40 {
        out.push_str(&format!("  ({} sections played; showing the first 40)\n", arrangement.len()));
    }
    for name in arrangement.iter().take(40) {
        let section = &song.sections[name];
        let length = *lengths.entry(name).or_insert_with(|| {
            let mut single = MusicEngine::new();
            single.sections = song.sections.clone();
            single.section_order = song.section_order.clone();
            single.play_order = vec![name.clone()];
            single.duration_seconds()
        });
        let voices = song.sections.values().filter(|s| s.parent.as_deref() == Some(name.as_str())).count();
        let mut drums: Vec<&String> = section.instrument_events.keys().collect();
        drums.sort();
        let notes = section.notes.len()
            + song.sections.values().filter(|s| s.parent.as_deref() == Some(name.as_str())).map(|s| s.notes.len()).sum::<usize>();
        out.push_str(&format!(
            "  {:>6.2}s  {:<16} {:>5} bpm  {}/{}  x{}  {:.2}s  drums: [{}]  synth voices: {}  notes: {}\n",
            t,
            name,
            section.bpm,
            section.time_signature.0,
            section.time_signature.1,
            section.loop_amount.max(1),
            length,
            drums.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
            voices,
            notes
        ));
        t += length;
    }
    out.push_str(&format!("Total length: {:.2}s", song.duration_seconds()));
    if song.reverb > 0.0 {
        out.push_str(&format!(" (reverb {:.2})", song.reverb));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_renders_are_written_only_to_wav_files() {
        for ok in ["song.wav", "/tmp/Song.WAV", "out/loop.Wav"] {
            assert!(wav_output(std::path::Path::new(ok)).is_ok(), "{}", ok);
        }
        for refused in ["song.slt", "song.mp3", "song", "/tmp/wav", "notes.wav.txt"] {
            assert!(wav_output(std::path::Path::new(refused)).is_err(), "{}", refused);
        }
    }
}
