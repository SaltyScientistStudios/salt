//! `salt-lang upgrade`: bring a song up to date with the current language, with the
//! same music.
//!
//! Today that means two things. Pitches written as scale degrees (relative to a
//! line's octave and the section's scale) become note names (`A4`, `Bb3`) wherever
//! that is safe, and the song gets an `@salt N` line saying which version of the
//! language it is written in. The upgrade compiles the song, which records the pitches
//! each written note produced (by source token), and names every note that always
//! produced the same pitch and was never moved by a phrase's `+N`; a note in a phrase
//! used at several pitches keeps its degree, which the language still reads. The
//! result is compiled again and compared, note for note, with the original: an
//! upgrade that would change a single note is refused.

use crate::driver;
use crate::music::{MusicEngine, Scale};
use crate::parser::key_scale_name;
use crate::scanner::{scan_tokens, source_version, TokenType, LANGUAGE_VERSION};
use std::path::PathBuf;

pub struct Upgraded {
    /// The upgraded song.
    pub text: String,
    /// Notes (and chord tones) now written as note names.
    pub named: usize,
    /// Notes that keep their scale degree (in phrases used at several pitches).
    pub kept: usize,
}

const SHARPS: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
const FLATS: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"];

/// A MIDI note's name, spelled with flats or sharps.
pub fn note_name(midi: i32, flats: bool) -> String {
    let names = if flats { FLATS } else { SHARPS };
    format!("{}{}", names[midi.rem_euclid(12) as usize], midi.div_euclid(12) - 1)
}

/// Whether a scale reads better with flats: it has Bb or Eb and no F#.
fn prefers_flats(scale_name: &str) -> bool {
    let Some(scale) = Scale::parse(scale_name) else { return false };
    let classes: Vec<i32> = (1..=7).map(|d| scale.degree_to_midi(d, 4).rem_euclid(12)).collect();
    (classes.contains(&10) || classes.contains(&3)) && !classes.contains(&6)
}

pub fn upgrade(source: &str, base_dir: Option<PathBuf>) -> Result<Upgraded, String> {
    if source_version(source) > LANGUAGE_VERSION {
        return Err(format!(
            "This song is written for salt version {}, newer than this salt (version {})",
            source_version(source),
            LANGUAGE_VERSION
        ));
    }
    let before = driver::compile_with(source, base_dir.clone(), false, None, false);
    if !before.ok() {
        return Err(format!("The song has errors; fix them first:\n{}", before.errors.join("\n")));
    }
    let tokens = scan_tokens(source).token_list;
    let base = source.as_ptr() as usize;
    let offset = |lexeme: &str| lexeme.as_ptr() as usize - base;

    // The scale in force at each token, in source order (for flats or sharps).
    let mut scale_at: Vec<Option<String>> = Vec::with_capacity(tokens.len());
    let mut current: Option<String> = None;
    for (i, token) in tokens.iter().enumerate() {
        if token.token_type == TokenType::Scale {
            if let Some(next) = tokens.get(i + 1) {
                current = Some(next.lexeme.to_string());
            }
        } else if token.token_type == TokenType::Identifier && token.lexeme == "key" {
            // `key Bb major` sets the scale too.
            let words: Vec<String> = tokens[i + 1..]
                .iter()
                .take_while(|t| !matches!(t.token_type, TokenType::NewLine | TokenType::EOF))
                .filter(|t| !matches!(t.token_type, TokenType::Whitespace | TokenType::Tab))
                .map(|t| t.lexeme.to_string())
                .collect();
            let name = key_scale_name(&words);
            if Scale::parse(&name).is_some() {
                current = Some(name);
            }
        }
        scale_at.push(current.clone());
    }
    let first_scale = scale_at.iter().flatten().next().cloned();

    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let (mut named, mut kept) = (0, 0);
    for (index, token) in tokens.iter().enumerate() {
        let is_note =
            token.token_type == TokenType::Note && token.note_info.as_ref().is_some_and(|n| !n.is_rest && n.scale_degree.is_some());
        let is_chord_tone = token.token_type == TokenType::Number
            && index > 0
            && tokens[..index]
                .iter()
                .rev()
                .find(|t| t.token_type != TokenType::Whitespace)
                .is_some_and(|t| t.token_type == TokenType::Ampersand);
        if !is_note && !is_chord_tone {
            continue;
        }
        let Some(pitches) = before.pitches.get(&index) else {
            // Never played (a phrase nobody uses): keep it as written.
            kept += 1;
            continue;
        };
        // One pitch, never played moved by a phrase's +N (a named note would be moved again).
        let (midi, shift) = *pitches.iter().next().unwrap();
        // A pitch no note name reaches (the written note is moved into range by
        // `transpose`) keeps its degree too.
        if pitches.len() != 1 || shift != 0 || !(12..=120).contains(&midi) {
            kept += 1;
            continue;
        }
        // A note written sharp (`7s`) is spelled sharp and one written flat flat;
        // otherwise as the key prefers.
        let written = if is_note {
            token.note_info.as_ref().map_or(0, |n| n.accidental)
        } else {
            match tokens.get(index + 1) {
                Some(next) if next.lexeme == "s" && offset(next.lexeme) == offset(token.lexeme) + token.lexeme.len() => 1,
                Some(next) if next.lexeme == "b" && offset(next.lexeme) == offset(token.lexeme) + token.lexeme.len() => -1,
                _ => 0,
            }
        };
        let flats = match written {
            1 => false,
            -1 => true,
            _ => scale_at[index].as_deref().or(first_scale.as_deref()).is_some_and(prefers_flats),
        };
        let name = note_name(midi, flats);
        let start = offset(token.lexeme);
        if is_note {
            let prefix_len = if token.lexeme[1..].starts_with('.') { 2 } else { 1 };
            edits.push((start, start + token.lexeme.len(), format!("{}{}", &token.lexeme[..prefix_len], name)));
        } else {
            // A chord tone: the number, and an `s` or `b` written against it.
            let mut end = start + token.lexeme.len();
            if let Some(next) = tokens.get(index + 1) {
                if (next.lexeme == "s" || next.lexeme == "b") && offset(next.lexeme) == end {
                    end += 1;
                }
            }
            edits.push((start, end, name));
        }
        named += 1;
    }

    let mut text = source.to_string();
    edits.sort_by_key(|e| std::cmp::Reverse(e.0));
    for (start, end, replacement) in edits {
        text.replace_range(start..end, &replacement);
    }
    let has_version_line =
        text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("//")).is_some_and(|l| l.starts_with("@salt"));
    if !has_version_line {
        text.insert_str(0, &format!("@salt {}\n", LANGUAGE_VERSION));
    }

    let after = driver::compile_with(&text, base_dir, false, None, false);
    if !after.ok() {
        return Err(format!(
            "The upgraded song does not compile (a name in it may now read as a note name, like A1):\n{}",
            after.errors.join("\n")
        ));
    }
    if let Some(difference) = first_difference(&before.song, &after.song) {
        return Err(format!("The upgraded song would sound different ({}); nothing was changed", difference));
    }
    Ok(Upgraded { text, named, kept })
}

/// The first way two compiled songs differ in what they play, or None if they are the same.
pub fn first_difference(a: &MusicEngine, b: &MusicEngine) -> Option<String> {
    if a.arrangement() != b.arrangement() {
        return Some("the sections play in a different order".to_string());
    }
    let mut names: Vec<&String> = a.sections.keys().collect();
    names.sort();
    for name in names {
        let Some(other) = b.sections.get(name) else { return Some(format!("section '{}' is missing", name)) };
        let mine = &a.sections[name];
        if mine.notes.len() != other.notes.len() {
            return Some(format!("'{}' has {} notes instead of {}", name, other.notes.len(), mine.notes.len()));
        }
        for (x, y) in mine.notes.iter().zip(&other.notes) {
            let same = (x.start - y.start).abs() < 1e-9
                && (x.duration - y.duration).abs() < 1e-9
                && (x.frequency - y.frequency).abs() < 1e-6
                && x.velocity == y.velocity
                && x.volume == y.volume;
            if !same {
                return Some(format!("in '{}' a note at beat {} changed", name, x.start + 1.0));
            }
        }
        if mine.instrument_events != other.instrument_events {
            return Some(format!("the drums in '{}' changed", name));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_upgrade_names_notes_and_keeps_the_music() {
        let source = "bpm 100\nscale D_minor\nphrase hook = q.5 e8 e_ e10 q9 |\nsection a\n  piano octave 4 hook q8 & 10 & 12 h.7s |\n  bass octave 2 hook\nend_section\nplay a\n";
        let up = upgrade(source, None).unwrap();
        assert!(up.text.starts_with("@salt 1\n"));
        // The hook plays in two octaves, so it keeps its degrees; the inline notes are named.
        assert!(up.text.contains("phrase hook = q.5 e8 e_ e10 q9 |"), "{}", up.text);
        assert!(up.text.contains("qD5 & F5 & A5 h.C#5"), "{}", up.text);
        assert_eq!(up.named, 4);
        assert!(up.kept >= 4);
    }

    #[test]
    fn test_upgrade_keeps_degrees_in_a_phrase_only_played_transposed() {
        // `roll` is used once, moved up 4: naming its notes would move them twice.
        let source = "scale D_minor\nphrase roll = s1 s1 s1 s1\nsection a\n  bass octave 3 q_ h_ roll+4 |\nend_section\nplay a\n";
        let up = upgrade(source, None).unwrap();
        assert!(up.text.contains("phrase roll = s1 s1 s1 s1\n"), "{}", up.text);
    }

    #[test]
    fn test_upgrade_refuses_a_song_for_a_newer_salt() {
        assert!(upgrade("@salt 99\nsection a\n  piano qC4\nend\n", None).is_err());
    }

    #[test]
    fn test_upgrade_twice_changes_nothing_more() {
        let source = "scale C_major\nsection a\n  piano octave 4 q1 q3 h5 |\nend_section\nplay a\n";
        let once = upgrade(source, None).unwrap();
        let twice = upgrade(&once.text, None).unwrap();
        assert_eq!(once.text, twice.text);
        assert!(once.text.contains("qC4 qE4 hG4"), "{}", once.text);
    }

    #[test]
    fn test_upgrade_names_transposed_notes_as_written() {
        for source in [
            "scale C_major\ntranspose 3\nsection a\n  piano octave 4 q1 q3 h5 |\nend\n",
            "scale C_major\nsection a\n  piano transpose 2 octave 4 q1 q3 h5 |\nend\n",
        ] {
            let up = upgrade(source, None).unwrap();
            assert!(up.text.contains("qC4 qE4 hG4"), "{}", up.text);
        }
        // A written note below C0 that transpose brings into range keeps its degree.
        let up = upgrade("scale C_major\ntranspose 12\nsection a\n  piano octave 0 q1b q1 h5 |\nend\n", None).unwrap();
        assert!(up.text.contains("q1b qC0 hG0"), "{}", up.text);
    }

    #[test]
    fn test_upgrade_spells_by_the_key_line() {
        let up = upgrade("key Bb major\nsection a\n  piano octave 4 q1 q3 h5 |\nend\n", None).unwrap();
        assert!(up.text.contains("qBb4 qD5 hF5"), "{}", up.text);
    }

    #[test]
    fn test_note_names_spell_by_key() {
        assert_eq!(note_name(70, true), "Bb4");
        assert_eq!(note_name(70, false), "A#4");
        assert_eq!(note_name(60, false), "C4");
        assert!(prefers_flats("D_minor") && !prefers_flats("E_minor"));
    }
}
