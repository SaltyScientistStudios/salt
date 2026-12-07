//! Composed songs played on the user's own General MIDI SoundFont.
//!
//! compose names its instruments by the shippable set's presets. A General MIDI
//! SoundFont numbers the same instruments the same way (program 0 a grand piano, 24 a
//! nylon guitar, 73 a flute), so a song can move onto one instrument by instrument:
//! each sound the font has comes from it, and the rest stay as they were.

use crate::soundfont::Preset;

/// The General MIDI program (bank 0) of each instrument compose writes.
pub const PROGRAMS: [(&str, u16); 73] = [
    ("piano", 0),
    ("grand", 0),
    ("honkytonk", 3),
    ("rhodes", 4),
    ("fmep", 5),
    ("harpsichord", 6),
    ("clavinet", 7),
    ("celesta", 8),
    ("glock", 9),
    ("musicbox", 10),
    ("vibes", 11),
    ("marimba", 12),
    ("dulcimer", 15),
    ("organ", 18),
    ("churchorgan", 19),
    ("harmonium", 20),
    ("accordion", 21),
    ("harmonica", 22),
    ("melodica", 22),
    ("bandoneon", 23),
    ("guitar", 24),
    ("ukulele", 24),
    ("steelgtr", 25),
    ("mandolin", 25),
    ("slidegtr", 25),
    ("jazzgtr", 26),
    ("cleangtr", 27),
    ("funkgtr", 28),
    ("muted", 28),
    ("overdrive", 29),
    ("dgtr", 30),
    ("upright", 32),
    ("fbass", 33),
    ("pickbass", 34),
    ("fretless", 35),
    ("slapbass", 36),
    ("synthbass", 38),
    ("violin", 40),
    ("cello", 42),
    ("celli", 42),
    ("contrabass", 43),
    ("harp", 46),
    ("timpani", 47),
    ("faststrings", 48),
    ("strings", 49),
    ("choir", 52),
    ("oohs", 53),
    ("solovox", 54),
    ("trumpet", 56),
    ("trombone", 57),
    ("mutetrumpet", 59),
    ("horns", 60),
    ("brass", 61),
    ("sopsax", 64),
    ("altosax", 65),
    ("tenorsax", 66),
    ("oboe", 68),
    ("clarinet", 71),
    ("flute", 73),
    ("recorder", 74),
    ("panflute", 75),
    ("whistle", 78),
    ("ocarina", 79),
    ("square", 80),
    ("warmpad", 89),
    ("polysynth", 90),
    ("sitar", 104),
    ("banjo", 105),
    ("kalimba", 108),
    ("bagpipe", 109),
    ("fiddle", 110),
    ("shenai", 111),
    ("steeldrums", 114),
];

fn gm_program(name: &str) -> Option<u16> {
    PROGRAMS.iter().find(|(n, _)| *n == name).map(|(_, p)| *p)
}

/// The General MIDI drum kit (bank 128) of each kit compose writes.
pub fn gm_kit(name: &str) -> Option<u16> {
    Some(match name {
        "Standard" => 0,
        "Room" => 8,
        "Power" => 16,
        "Electronic" => 24,
        "TR-808" => 25,
        "Jazz" => 32,
        "Brush" => 40,
        "Orchestra Kit" => 48,
        _ => return None,
    })
}

/// Which of compose's instruments a font has, by name, with the preset each plays; and
/// whether it has a drum kit.
pub fn coverage(presets: &[Preset]) -> (Vec<(&'static str, String)>, bool) {
    let found = PROGRAMS
        .iter()
        .filter_map(|(name, program)| {
            presets.iter().find(|p| p.bank == 0 && p.program == *program).map(|p| (*name, p.name.trim().to_string()))
        })
        .collect();
    (found, presets.iter().any(|p| p.bank == 128))
}

fn has(presets: &[Preset], bank: u16, program: u16) -> bool {
    presets.iter().any(|p| p.bank == bank && p.program == program)
}

/// `source`, a composed song, with every instrument and the drum kit that `presets`
/// (the font at `font`) has moved onto the font; and the instruments moved. A font
/// with one drum kit plays it for every kit.
pub fn on_soundfont(source: &str, font: &str, presets: &[Preset]) -> (String, Vec<String>) {
    let mut moved = Vec::new();
    let mut out = String::with_capacity(source.len());
    for line in source.split_inclusive('\n') {
        out.push_str(&moved_line(line, font, presets, &mut moved).unwrap_or_else(|| line.to_string()));
    }
    (out, moved)
}

/// A song line that declares a sound by its path: `instrument NAME = "path"rest` or
/// `drumkit "path"rest`, where `rest` is everything after the path (`or fallback ...`).
/// An instrument's path is not kept: the sound in its place is new.
pub(crate) enum Declared<'a> {
    Instrument { name: &'a str, rest: &'a str },
    Drumkit { path: &'a str, rest: &'a str },
}

/// What `line` declares, if it declares a sound by its path.
pub(crate) fn declared(line: &str) -> Option<Declared<'_>> {
    if let Some(after) = line.strip_prefix("instrument ") {
        let (name, decl) = after.split_once('=')?;
        let rest = decl.trim_start().strip_prefix('"')?.split_once('"')?.1;
        return Some(Declared::Instrument { name: name.trim(), rest });
    }
    let (path, rest) = line.strip_prefix("drumkit \"")?.split_once('"')?;
    Some(Declared::Drumkit { path, rest })
}

fn moved_line(line: &str, font: &str, presets: &[Preset], moved: &mut Vec<String>) -> Option<String> {
    match declared(line)? {
        Declared::Instrument { name, rest } => {
            let program = gm_program(name).filter(|p| has(presets, 0, *p))?;
            moved.push(name.to_string());
            Some(format!("instrument {:<11} = \"{}#0:{}\"{}", name, font, program, rest))
        }
        Declared::Drumkit { path, rest } => {
            let kit = path.rsplit_once('#')?.1;
            let program = gm_kit(kit).filter(|p| has(presets, 128, *p)).or_else(|| has(presets, 128, 0).then_some(0))?;
            moved.push("drums".to_string());
            Some(format!("drumkit \"{}#128:{}\"{}", font, program, rest))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(bank: u16, program: u16) -> Preset {
        Preset { bank, program, name: format!("{}:{}", bank, program) }
    }

    #[test]
    fn instruments_the_font_has_move_onto_it_and_the_rest_stay() {
        let source = "@salt 1\n\
                      instrument rhodes      = \"~/MSG.sf3#Tine Electric Piano\" or epiano\n\
                      instrument flute       = \"~/MSG.sf3#Flute\" or flute volume 0.8\n\
                      instrument piano       = \"~/Upright.sf2\" or piano\n\
                      drumkit \"~/MSG.sf3#Jazz\"\n\
                      track keys\n  instrument rhodes\n";
        let font = [preset(0, 4), preset(0, 0), preset(128, 0)];
        let (out, moved) = on_soundfont(source, "~/GM.sf2", &font);
        assert!(out.contains("instrument rhodes      = \"~/GM.sf2#0:4\" or epiano\n"), "{}", out);
        assert!(out.contains("instrument piano       = \"~/GM.sf2#0:0\" or piano\n"), "{}", out);
        // No flute (73) in the font: it keeps the shippable preset.
        assert!(out.contains("instrument flute       = \"~/MSG.sf3#Flute\" or flute volume 0.8\n"), "{}", out);
        // No jazz kit (128:32): the font's one kit plays.
        assert!(out.contains("drumkit \"~/GM.sf2#128:0\"\n"), "{}", out);
        // A track choosing its instrument is not a declaration.
        assert!(out.ends_with("track keys\n  instrument rhodes\n"));
        assert_eq!(moved, ["rhodes", "piano", "drums"]);
    }

    #[test]
    fn a_font_without_drums_leaves_the_kit() {
        let (out, moved) = on_soundfont("drumkit \"~/MSG.sf3#Standard\"\n", "~/GM.sf2", &[preset(0, 0)]);
        assert_eq!(out, "drumkit \"~/MSG.sf3#Standard\"\n");
        assert!(moved.is_empty());
    }

    #[test]
    fn every_instrument_compose_declares_has_a_program() {
        for (genre, seed) in crate::compose::genre_names().into_iter().flat_map(|g| (0..4).map(move |s| (g, s))) {
            let brief = crate::compose::Brief { style: Some(genre.to_string()), ..Default::default() };
            let song = crate::compose::compose(&brief, seed);
            for line in song.source.lines().filter(|l| l.starts_with("instrument ")) {
                let name = line["instrument ".len()..].split('=').next().unwrap().trim();
                assert!(gm_program(name).is_some(), "{} ({})", name, genre);
            }
            for line in song.source.lines().filter(|l| l.starts_with("drumkit ")) {
                let kit = line.rsplit_once('#').unwrap().1.trim_end_matches('"');
                assert!(gm_kit(kit).is_some(), "{} ({})", kit, genre);
            }
        }
    }
}
