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
    let mut song = vm.song();
    let mut runtime = std::mem::take(&mut vm.errors);
    let mut warnings = std::mem::take(&mut vm.warnings);
    let rule_problem = |(line, message, suggestion): crate::rules::Problem| {
        let error = Error::new(line.max(1), message);
        match suggestion {
            Some(s) => error.with_suggestion(s),
            None => error,
        }
    };
    match crate::rules::parse_ranges(source, parser.rule_ranges()) {
        Ok(parsed) if parsed.is_empty() => {}
        Ok(parsed) => match crate::rules::link(&parsed, &rule_sections(&song), &song.params) {
            Ok(set) => {
                warnings.extend(crate::rules::warnings(&set));
                song.rules = Some(std::sync::Arc::new(set));
            }
            Err(problems) => runtime.extend(problems.into_iter().map(rule_problem)),
        },
        Err(problems) => runtime.extend(problems.into_iter().map(rule_problem)),
    }

    runtime.extend(song.ramp_problems());
    let length = song.duration_seconds();
    if length > MAX_SONG_SECONDS {
        runtime.push(
            Error::new(1, format!("The song is {:.0} minutes long; the limit is {:.0} minutes", length / 60.0, MAX_SONG_SECONDS / 60.0))
                .with_suggestion("Use fewer repeats (loop N, play name*N)".to_string()),
        );
    }
    // A song over the length limit is refused already: no need to weigh its synths.
    let work = if length > MAX_SONG_SECONDS { 0.0 } else { synth_work(&song) };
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
    let parents: std::collections::HashSet<&str> = song.sections.values().filter_map(|s| s.parent.as_deref()).collect();
    for name in &song.section_order {
        let section = &song.sections[name];
        let has_children = parents.contains(name.as_str());
        if section.parent.is_none() && section.instrument_events.is_empty() && section.notes.is_empty() && !has_children {
            warnings.push(format!("Section '{}' is empty, so it plays a bar of silence", name));
        }
    }

    Compiled { song, errors, warnings, output: std::mem::take(&mut vm.output), pitches: std::mem::take(&mut vm.pitch_origins), brief }
}

/// The sections rules can name: the song's top-level sections in order, with their bars.
pub fn rule_sections(song: &MusicEngine) -> Vec<crate::rules::SectionSpec> {
    song.section_order
        .iter()
        .filter(|n| song.sections.get(*n).is_some_and(|s| s.parent.is_none()))
        .map(|n| crate::rules::SectionSpec {
            name: n.clone(),
            bars: song.section_timing(n).map_or(1, |t| (t.bars * t.loops.max(1)).min(u32::MAX as usize) as u32),
        })
        .collect()
}

/// The most instrument lines in a section [`arrangement_notes`] compares pair by pair.
const MAX_COMPARED_LINES: usize = 64;
/// The most steps [`arrangement_notes`] walks to compare lines' registers.
const MAX_COMPARE_WORK: usize = 50_000_000;

/// Notes on the arrangement, to keep room in the mix: too many parts at
/// once, parts crowding the bass or the same register, melodies that never
/// rest, and sections that all use the same instruments. Advice, not errors.
pub fn arrangement_notes(song: &MusicEngine) -> Vec<String> {
    let mut notes: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut instrument_sets: Vec<Vec<String>> = Vec::new();
    let once = song.arrangement_once();
    let layouts = song.layouts(&once);
    for name in &once {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(layout) = layouts.get(name.as_str()) else { continue };
        let (members, beats) = (&layout.members, layout.bars as f64 * layout.beats_per_bar);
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

        // Sample the section every eighth note: a note sounds at step k when it
        // covers the time k * 0.5 + 0.01 (in beats).
        let steps = (beats * 2.0).ceil() as usize;
        let step_time = |k: usize| k as f64 * 0.5 + 0.01;
        // The first step at or after time x.
        let first_step = |x: f64| -> usize {
            let guess = ((x - 0.01) / 0.5).ceil();
            let mut k = if guess >= steps as f64 { steps } else { guess.max(0.0) as usize };
            while k > 0 && step_time(k - 1) >= x {
                k -= 1;
            }
            while k < steps && step_time(k) < x {
                k += 1;
            }
            k
        };
        // The steps each note sounds at, per line, in the notes' order.
        let ranges: Vec<Vec<(usize, usize, f64)>> = lines
            .iter()
            .map(|(_, ns)| {
                ns.iter()
                    .filter(|(a, b, _)| !a.is_nan() && !b.is_nan())
                    .map(|&(a, b, m)| (first_step(a), first_step(b), m))
                    .filter(|(from, to, _)| from < to)
                    .collect()
            })
            .collect();
        // The stretches (merged) of steps where a line plays (any note, or a low one).
        let spans = |rs: &[(usize, usize, f64)], low: bool| -> Vec<(usize, usize)> {
            let mut parts: Vec<(usize, usize)> = rs.iter().filter(|r| !low || r.2 < 48.0).map(|r| (r.0, r.1)).collect();
            parts.sort_unstable();
            let mut merged: Vec<(usize, usize)> = Vec::new();
            for (from, to) in parts {
                match merged.last_mut() {
                    Some(last) if from <= last.1 => last.1 = last.1.max(to),
                    _ => merged.push((from, to)),
                }
            }
            merged
        };
        // How many lines play (and play low) at each step.
        let count = |all: &[Vec<(usize, usize)>]| -> Vec<usize> {
            let mut change = vec![0isize; steps + 1];
            for (from, to) in all.iter().flatten() {
                change[*from] += 1;
                change[*to] -= 1;
            }
            let mut running = 0isize;
            change[..steps]
                .iter()
                .map(|c| {
                    running += c;
                    running as usize
                })
                .collect()
        };
        let playing: Vec<Vec<(usize, usize)>> = ranges.iter().map(|rs| spans(rs, false)).collect();
        let playing_low: Vec<Vec<(usize, usize)>> = ranges.iter().map(|rs| spans(rs, true)).collect();
        let active = count(&playing);
        let low = count(&playing_low);
        let busiest = active.iter().copied().max().unwrap_or(0);
        let crowded = active.iter().filter(|&&n| n >= 6).count();
        let muddy = low.iter().filter(|&&n| n >= 2).count();
        // The low lines, in the order they first play low alongside another.
        let mut next_muddy = vec![steps; steps + 1];
        for k in (0..steps).rev() {
            next_muddy[k] = if low[k] >= 2 { k } else { next_muddy[k + 1] };
        }
        let mut first_muddy: Vec<(usize, usize)> = playing_low
            .iter()
            .enumerate()
            .filter_map(|(i, parts)| parts.iter().map(|&(from, to)| (next_muddy[from], to)).find(|&(k, to)| k < to).map(|(k, _)| (k, i)))
            .collect();
        first_muddy.sort_unstable();
        let mut low_parts: Vec<String> = Vec::new();
        for (_, i) in first_muddy {
            if !low_parts.contains(&lines[i].0) {
                low_parts.push(lines[i].0.clone());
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
        // Two lines in the same register most of the time. Pair by pair this is slow
        // for a great many lines or notes: such a song goes without this advice.
        let sounding_steps: usize = ranges.iter().flatten().map(|(from, to, _)| to - from).sum();
        let pairs = lines.len() * lines.len().saturating_sub(1) / 2;
        let compare = lines.len() <= MAX_COMPARED_LINES && sounding_steps.saturating_add(pairs * steps) <= MAX_COMPARE_WORK;
        // Each line's mean pitch at each step it plays (None where it is silent).
        let means: Vec<Vec<Option<f64>>> = if compare {
            ranges
                .iter()
                .map(|rs| {
                    let (mut sum, mut sounding) = (vec![0.0f64; steps], vec![0usize; steps]);
                    for &(from, to, m) in rs {
                        for k in from..to {
                            sum[k] += m;
                            sounding[k] += 1;
                        }
                    }
                    sum.iter().zip(&sounding).map(|(s, &n)| (n > 0).then(|| s / n as f64)).collect()
                })
                .collect()
        } else {
            Vec::new()
        };
        for i in 0..means.len() {
            for j in i + 1..means.len() {
                let (mut both, mut close) = (0, 0);
                for (a, b) in means[i].iter().zip(&means[j]) {
                    let (Some(a), Some(b)) = (a, b) else { continue };
                    both += 1;
                    if (a - b).abs() < 3.0 {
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
        let bars = beats / song.sections[name].time_signature.0.max(1.0);
        // Only the tune itself must breathe: the highest line that is not
        // playing chords (accompaniment patterns may keep moving).
        let chordal = |ns: &Vec<(f64, f64, f64)>| {
            // Notes that start with another: in start order, one starts with a neighbour.
            let mut starts: Vec<f64> = ns.iter().map(|n| n.0).collect();
            starts.sort_by(|a, b| a.total_cmp(b));
            let near = |i: usize, j: Option<usize>| j.and_then(|j| starts.get(j)).is_some_and(|b| (starts[i] - b).abs() < 1e-9);
            let shared = (0..starts.len()).filter(|&i| near(i, i.checked_sub(1)) || near(i, Some(i + 1))).count();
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
    // Each section's work once, then counted every time it plays.
    let once = song.arrangement_once();
    let layouts = song.layouts(&once);
    let mut per_section: std::collections::HashMap<&str, f64> = std::collections::HashMap::new();
    for (&name, layout) in &layouts {
        let seconds_per_beat = 60.0 / layout.bpm.max(1.0);
        let mut work = 0.0;
        for member in &layout.members {
            for note in &member.notes {
                let Some(patch) = &note.synth else { continue };
                let voices: usize =
                    patch.oscillators.iter().map(|o| if o.shape == crate::synth::Shape::Noise { 1 } else { patch.unison }).sum();
                let release = note.release.map_or(patch.envelope.release, |r| r as f64).min(10.0);
                work += voices as f64 * (note.duration * seconds_per_beat + release) * layout.loops.max(1) as f64;
            }
        }
        per_section.insert(name, work);
    }
    let mut work = 0.0;
    for _ in 0..song.loop_amount.max(1) {
        work += once.iter().filter_map(|name| per_section.get(name.as_str())).sum::<f64>();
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
        if !section.ramps.is_empty() {
            // Which lines move, and what: `ramps: pad lowpass, pad pan (bars 5-8), hihat volume (bars 1-4)`.
            let ramps: Vec<String> = section
                .ramps
                .iter()
                .map(|r| match r.bars {
                    Some((a, b)) if b - a > 1.0 => format!("{} {} (bars {}-{})", r.track, r.setting.name(), a + 1.0, b),
                    Some((_, b)) => format!("{} {} (bar {})", r.track, r.setting.name(), b),
                    None => format!("{} {}", r.track, r.setting.name()),
                })
                .collect();
            out.push_str(&format!("            ramps: {}\n", ramps.join(", ")));
        }
        t += length;
    }
    out.push_str(&format!("Total length: {:.2}s", song.duration_seconds()));
    if song.reverb > 0.0 {
        out.push_str(&format!(" (reverb {:.2})", song.reverb));
    }
    // What the game's parameters move: `Parameters: danger (from 0): layer 2 volume; underwater (from 0.2): mix lowpass`.
    if !song.params.is_empty() {
        let params: Vec<String> = song
            .params
            .iter()
            .map(|p| {
                let moves: Vec<String> = song
                    .controls
                    .iter()
                    .filter(|c| c.param == p.name)
                    .map(|c| match c.target {
                        crate::automation::ControlTarget::Mix => format!("mix {}", c.setting.name()),
                        crate::automation::ControlTarget::Layer(l) => format!("layer {} {}", l, c.setting.name()),
                    })
                    .collect();
                let moves = if moves.is_empty() { "nothing follows it".to_string() } else { moves.join(", ") };
                format!("{} (from {}): {}", p.name, p.default, moves)
            })
            .collect();
        out.push_str(&format!("\nParameters: {}", params.join("; ")));
    }
    if let Some(rules) = &song.rules {
        out.push_str(&format!("\n{}", crate::rules::summary(rules)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors_of(source: &str) -> Vec<String> {
        compile_with(source, None, false, None, false).errors
    }

    #[test]
    fn test_parameters_and_what_follows_them() {
        use crate::automation::{Control, ControlTarget, Param, Setting};
        let song = compile_with(
            "param danger\nparam underwater 0.2\nramp layer 2 volume 0 to 1 with danger\nramp mix lowpass 20000 to 600 with underwater\nsection a\n  piano wC4 |\nend\n",
            None,
            false,
            None,
            false,
        );
        assert!(song.ok(), "{:?}", song.errors);
        assert_eq!(
            song.song.params,
            vec![Param { name: "danger".into(), default: 0.0 }, Param { name: "underwater".into(), default: 0.2 }]
        );
        assert_eq!(
            song.song.controls[1],
            Control {
                param: "underwater".into(),
                target: ControlTarget::Mix,
                setting: Setting::LowPass,
                from: 20000.0,
                to: 600.0,
                line: 4
            }
        );
        assert_eq!(song.song.controls[0].target, ControlTarget::Layer(2));
        let section = "section a\n  piano wC4 |\nend\n";
        for (source, expected) in [
            ("param danger\nparam danger\n", "declared twice"),
            ("param danger 2\n", "from 0 to 1"),
            ("ramp mix lowpass 20000 to 600\n", "Expected 'with'"),
            ("param danger\nramp mix pan 0 to 1 with danger\n", "volume, lowpass or highpass"),
            ("param danger\nramp layer 12 volume 0 to 1 with danger\n", "layer from 0 to 9"),
            ("param danger\nramp layer 1 lowpass 300 to 900 with danger\n", "moves its volume"),
            ("param danger\nramp mix volume 1 to 0 with dangr\n", "Did you mean 'danger'"),
            ("ramp mix volume 1 to 0 with nobody\n", "param nobody"),
            ("param danger\nramp mix volume 1 to 0 bars 1-2\n", "not bars"),
            ("param danger\nramp mix lowpass 5 to 600 with danger\n", "goes from 20 to 20000"),
        ] {
            let errors = errors_of(&format!("{}{}", source, section));
            assert!(errors.len() == 1 && errors[0].contains(expected), "{}: {:?}", source, errors);
        }
        for (inside, expected) in [
            ("  param inner\n", "outside section 'a'"),
            ("  ramp mix volume 0 to 1 with danger\n", "outside section 'a'"),
            ("  ramp piano volume 0 to 1 with danger\n", "not with a parameter"),
        ] {
            let errors = errors_of(&format!("param danger\nsection a\n  piano wC4 |\n{}end\n", inside));
            assert!(errors.len() == 1 && errors[0].contains(expected), "{}: {:?}", inside, errors);
        }
        // A line named `mix` is still a line.
        let errors = errors_of("sample mix = \"x.wav\"\nsection a\n  mix \"x...\"\n  ramp mix volume 0 to 1\nend\n");
        assert!(errors.iter().all(|e| !e.contains("parameter") && !e.contains("outside")), "{:?}", errors);
    }

    #[test]
    fn test_a_tempo_from_a_variable_is_checked_like_a_written_one() {
        for (value, shown) in [("1e300", "Invalid BPM 1e300"), ("0", "Invalid BPM 0"), ("-5", "Invalid BPM -5")] {
            for at in ["bpm s\nsection a\n", "section a\n  bpm s\n"] {
                let errors = errors_of(&format!("var s = {}\n{}  piano wC4 |\nend\n", value, at));
                assert!(errors.len() == 1 && errors[0].contains(shown), "{:?}", errors);
            }
        }
        let song = compile_with("var s = 90\nbpm s\nsection a\n  piano wC4 |\nend\n", None, false, None, false);
        assert!(song.ok() && song.song.bpm == 90.0);
    }

    #[test]
    fn test_a_phrase_out_of_range_is_reported_where_it_is_used() {
        let errors = errors_of("key C major\nphrase hook = q5 q8 h3 |\n\nsection a\n  flute octave 5 hook\n  piano octave 8 hook+9\nend\n");
        assert!(!errors.is_empty());
        for error in &errors {
            assert!(error.contains("(in phrase 'hook')") && error.contains("line 6"), "{}", error);
        }
    }

    #[test]
    fn test_arrangement_advice_on_a_small_song() {
        // Two low lines (muddy), two lines in one register, a tune that never rests.
        let tune = "e5 e6 e7 e6 e5 e6 e7 e6 |".repeat(8);
        let song = format!(
            "scale C_major\nsection a\n  bass octave 2 {w}\n  strings octave 2 {w}\n  flute octave 5 {t}\n  organ octave 5 {t}\nend\n",
            w = "w1 |".repeat(8),
            t = tune
        );
        let compiled = compile_with(&song, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        let advice = compiled.warnings.join("\n");
        assert!(advice.contains("bass and strings play below C3"), "{}", advice);
        assert!(advice.contains("flute and organ play in the same register"), "{}", advice);
        assert!(advice.contains("never rests"), "{}", advice);
    }

    #[test]
    fn test_arrangement_advice_stays_quick_with_many_lines() {
        // 400 lines holding one long chord each: the pair-by-pair check is skipped.
        let lines = "  piano octave 4 w1 & 3 & 5 |\n".repeat(400);
        let song = format!("section a\n{}end\n", lines);
        let started = std::time::Instant::now();
        let compiled = compile_with(&song, None, false, None, false);
        assert!(compiled.ok(), "{:?}", compiled.errors);
        assert!(compiled.warnings.iter().any(|w| w.contains("400 instrument lines")), "{:?}", compiled.warnings);
        assert!(started.elapsed() < crate::test_limit(20.0), "{:?}", started.elapsed());
    }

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
