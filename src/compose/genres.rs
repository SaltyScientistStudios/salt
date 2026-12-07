//! Genre families and the genres in them.
//!
//! A family is a way of making music: its grooves, harmony, bass lines, instruments and effect
//! chains. A genre is a family with a few things changed: its tempo, swing and feel, part of its
//! palette, a groove or a harmony of its own, its effects. Genres in a family are listed in the
//! order they shade into each other, so the genres next to one are its nearest; `near` adds a few
//! from other families (bossa nova and cool jazz, dub and dub techno's neighbours).
//!
//! Every instrument is one salt can ship: a FreePats or MuseScore_General sample with a built-in
//! fallback, or one of salt's own synth patches (see `super::declaration` and `super::patch_body`).

/// A rhythm in eighths of a 4/4 bar: positive lengths are notes, negative rests; they add up to 8.
pub type Cell = &'static [i8];
/// A bass line for one bar: (eighths, what): r root, f fifth, F the fifth below, o octave,
/// t third, a a step into the next root, w a walking scale step, _ a rest.
pub type Bass = &'static [(i8, char)];
/// Drums for one bar: (drum, pattern, fill for bars 4 and 8). 16 steps are sixteenths, 12 are
/// triplet eighths (a shuffle), 8 are eighths; a pattern with `|` spans that many bars.
pub type Groove = &'static [(&'static str, &'static str, &'static str)];

/// Which scale chords are built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Major,
    Minor,
    Dorian,
    Mixolydian,
    Phrygian,
    Lydian,
}

impl Mode {
    pub fn steps(self) -> [i32; 7] {
        match self {
            Mode::Major => [0, 2, 4, 5, 7, 9, 11],
            Mode::Minor => [0, 2, 3, 5, 7, 8, 10],
            Mode::Dorian => [0, 2, 3, 5, 7, 9, 10],
            Mode::Mixolydian => [0, 2, 4, 5, 7, 9, 10],
            Mode::Phrygian => [0, 1, 3, 5, 7, 8, 10],
            Mode::Lydian => [0, 2, 4, 6, 7, 9, 11],
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Mode::Major => "major",
            Mode::Minor => "minor",
            Mode::Dorian => "dorian",
            Mode::Mixolydian => "mixolydian",
            Mode::Phrygian => "phrygian",
            Mode::Lydian => "lydian",
        }
    }
    /// A minor third over the tonic: a tension section stays on this tonic.
    pub fn minorish(self) -> bool {
        matches!(self, Mode::Minor | Mode::Dorian | Mode::Phrygian)
    }
}

/// A harmonic idiom: a mode and progressions in it (scale degrees from 0). Four chords are a
/// half to answer with another; eight are the whole loop.
#[derive(Debug, Clone, Copy)]
pub struct Harmony {
    pub mode: Mode,
    pub progs: &'static [&'static [usize]],
    pub sevenths: bool,
    /// Every chord a dominant seventh (the blues).
    pub dominant: bool,
    /// The fifth chord major in a minor mode (harmonic minor's leading tone).
    pub raised_v: bool,
    /// Chosen when the brief asks for a bright song, else for a dark one.
    pub bright: bool,
}

const fn h(mode: Mode, progs: &'static [&'static [usize]], sevenths: bool, bright: bool) -> Harmony {
    Harmony { mode, progs, sevenths, dominant: false, raised_v: false, bright }
}
const fn hv(mode: Mode, progs: &'static [&'static [usize]], sevenths: bool, bright: bool) -> Harmony {
    Harmony { mode, progs, sevenths, dominant: false, raised_v: true, bright }
}

// ---- progressions ----

const POP_BRIGHT: &[&[usize]] = &[
    &[0, 5, 3, 4],
    &[0, 4, 5, 3],
    &[0, 3, 5, 4],
    &[3, 4, 2, 5],
    &[0, 2, 3, 4],
    &[3, 0, 4, 5],
    &[0, 3, 0, 4],
    &[0, 4, 3, 4],
    &[0, 1, 3, 4],
    &[3, 4, 0, 0],
    &[0, 5, 1, 4],
    &[0, 3, 1, 4],
    &[3, 0, 1, 4],
    &[0, 2, 5, 4],
];
const POP_DARK: &[&[usize]] = &[
    &[5, 3, 0, 4],
    &[1, 4, 0, 5],
    &[5, 1, 3, 4],
    &[3, 4, 5, 5],
    &[5, 2, 3, 0],
    &[5, 4, 3, 4],
    &[1, 2, 3, 4],
    &[5, 3, 4, 0],
    &[2, 5, 3, 4],
    &[5, 0, 3, 4],
    &[1, 3, 4, 5],
];
const JAZZ: &[&[usize]] =
    &[&[1, 4, 0, 5], &[0, 5, 1, 4], &[2, 5, 1, 4], &[3, 2, 1, 4], &[0, 3, 1, 4], &[2, 1, 4, 0], &[3, 4, 2, 5], &[5, 1, 4, 0]];
const BLUES: &[&[usize]] = &[&[0, 3, 0, 0, 3, 3, 0, 4], &[0, 3, 0, 4, 3, 3, 0, 4], &[0, 0, 3, 3, 0, 4, 0, 4], &[0, 3, 0, 0, 4, 3, 0, 4]];
const ROCK_MAJOR: &[&[usize]] = &[&[0, 3, 4, 3], &[0, 4, 3, 3], &[3, 0, 4, 4], &[0, 5, 3, 4], &[0, 3, 0, 4], &[0, 4, 5, 3]];
const MIXO: &[&[usize]] = &[&[0, 6, 3, 0], &[0, 6, 3, 3], &[0, 3, 6, 3], &[0, 4, 6, 3], &[6, 3, 0, 0]];
const MINOR_ROCK: &[&[usize]] = &[&[0, 5, 6, 0], &[0, 6, 5, 6], &[0, 3, 6, 5], &[0, 2, 6, 3], &[0, 5, 2, 6], &[5, 6, 0, 0]];
const MINOR_DARK: &[&[usize]] = &[&[0, 5, 0, 5], &[0, 5, 6, 4], &[0, 3, 0, 3], &[0, 0, 5, 5], &[0, 6, 5, 6], &[0, 3, 5, 4]];
const PHRYGIAN: &[&[usize]] = &[&[0, 1, 0, 6], &[0, 1, 6, 5], &[0, 0, 1, 0], &[0, 5, 1, 0], &[0, 6, 1, 0]];
const MINOR_V: &[&[usize]] = &[&[0, 3, 4, 0], &[0, 5, 3, 4], &[0, 6, 5, 4], &[0, 3, 6, 4], &[0, 5, 1, 4], &[0, 2, 3, 4]];
const DORIAN: &[&[usize]] = &[&[0, 3, 0, 3], &[0, 4, 3, 0], &[0, 1, 0, 1], &[0, 3, 4, 3], &[1, 0, 3, 0]];
const VAMP_MINOR: &[&[usize]] = &[&[0, 3, 0, 3], &[0, 6, 0, 6], &[0, 5, 0, 5], &[0, 0, 3, 3]];
const VAMP_MAJOR: &[&[usize]] = &[&[0, 3, 0, 3], &[0, 4, 0, 4], &[0, 3, 0, 4], &[0, 3, 4, 3]];
const CLASSICAL: &[&[usize]] = &[&[0, 3, 4, 0], &[0, 5, 1, 4], &[0, 3, 1, 4], &[0, 4, 5, 3], &[0, 1, 4, 0], &[0, 5, 3, 4]];
const CIRCLE: &[&[usize]] = &[&[0, 3, 6, 2, 5, 1, 4, 0], &[0, 4, 5, 2, 3, 0, 3, 4], &[0, 3, 6, 2, 5, 1, 4, 4]];
const GOSPEL: &[&[usize]] = &[&[3, 4, 2, 5], &[0, 3, 0, 4], &[0, 2, 3, 4], &[3, 0, 1, 4], &[0, 3, 2, 5]];
const DOOWOP: &[&[usize]] = &[&[0, 5, 3, 4], &[0, 5, 1, 4]];
const ROYAL: &[&[usize]] = &[&[3, 4, 2, 5], &[3, 4, 2, 5, 1, 4, 0, 0], &[0, 4, 5, 2, 3, 0, 3, 4]];
const ANDALUSIAN: &[&[usize]] = &[&[0, 6, 5, 4], &[0, 6, 5, 4, 0, 6, 5, 4], &[5, 4, 0, 0], &[0, 3, 4, 0]];
const LYDIAN: &[&[usize]] = &[&[0, 1, 0, 1], &[0, 1, 4, 0], &[0, 3, 0, 1]];

const H_POP: &[Harmony] = &[h(Mode::Major, POP_BRIGHT, false, true), h(Mode::Major, POP_DARK, false, false)];
const H_POP7: &[Harmony] = &[h(Mode::Major, POP_BRIGHT, true, true), h(Mode::Major, POP_DARK, true, false)];
const H_JAZZ: &[Harmony] = &[h(Mode::Major, JAZZ, true, true), hv(Mode::Minor, MINOR_V, true, false)];
const H_BLUES: &[Harmony] =
    &[Harmony { mode: Mode::Mixolydian, progs: BLUES, sevenths: true, dominant: true, raised_v: false, bright: true }];
const H_ROCK: &[Harmony] =
    &[h(Mode::Major, ROCK_MAJOR, false, true), h(Mode::Mixolydian, MIXO, false, true), h(Mode::Minor, MINOR_ROCK, false, false)];
const H_DARKROCK: &[Harmony] = &[h(Mode::Minor, MINOR_ROCK, false, false), h(Mode::Dorian, DORIAN, false, false)];
const H_METAL: &[Harmony] =
    &[h(Mode::Minor, MINOR_ROCK, false, true), h(Mode::Phrygian, PHRYGIAN, false, false), hv(Mode::Minor, MINOR_V, false, false)];
const H_EPIC_METAL: &[Harmony] = &[hv(Mode::Minor, MINOR_V, false, true), h(Mode::Minor, MINOR_ROCK, false, false)];
const H_DARK: &[Harmony] = &[h(Mode::Minor, MINOR_DARK, false, false), h(Mode::Phrygian, PHRYGIAN, false, false)];
const H_DARK7: &[Harmony] = &[h(Mode::Dorian, DORIAN, true, true), h(Mode::Minor, MINOR_DARK, true, false)];
const H_SOUL: &[Harmony] = &[h(Mode::Major, GOSPEL, true, true), h(Mode::Dorian, DORIAN, true, false)];
const H_FUNK: &[Harmony] = &[h(Mode::Dorian, VAMP_MINOR, true, false), h(Mode::Mixolydian, VAMP_MAJOR, true, true)];
const H_FOLK: &[Harmony] = &[h(Mode::Major, ROCK_MAJOR, false, true), h(Mode::Major, POP_DARK, false, false)];
const H_CELTIC: &[Harmony] = &[h(Mode::Mixolydian, MIXO, false, true), h(Mode::Dorian, DORIAN, false, false)];
const H_CLASSICAL: &[Harmony] = &[h(Mode::Major, CLASSICAL, false, true), hv(Mode::Minor, MINOR_V, false, false)];
const H_BAROQUE: &[Harmony] = &[h(Mode::Major, CIRCLE, false, true), hv(Mode::Minor, MINOR_V, false, false)];
const H_LATIN: &[Harmony] = &[hv(Mode::Minor, MINOR_V, true, false), h(Mode::Major, JAZZ, true, true)];
const H_FLAMENCO: &[Harmony] = &[hv(Mode::Minor, ANDALUSIAN, false, false), h(Mode::Phrygian, PHRYGIAN, false, false)];
const H_REGGAE: &[Harmony] = &[h(Mode::Major, VAMP_MAJOR, false, true), h(Mode::Minor, VAMP_MINOR, false, false)];
const H_AMBIENT: &[Harmony] = &[h(Mode::Lydian, LYDIAN, true, true), h(Mode::Major, POP_DARK, true, false)];
const H_GOSPEL: &[Harmony] = &[h(Mode::Major, GOSPEL, true, true), h(Mode::Major, POP_DARK, true, false)];
const H_DOOWOP: &[Harmony] = &[h(Mode::Major, DOOWOP, false, true)];
const H_ROYAL: &[Harmony] = &[h(Mode::Major, ROYAL, true, true), h(Mode::Major, POP_DARK, true, false)];
const H_MINIMAL: &[Harmony] = &[h(Mode::Major, VAMP_MAJOR, false, true), h(Mode::Minor, VAMP_MINOR, false, false)];

// ---- comping rhythms ----

const SUSTAIN: &[Cell] = &[&[8], &[4, 4], &[6, 2], &[-2, 6], &[3, 4, 1], &[-4, 4], &[2, 6]];
const POP_COMP: &[Cell] =
    &[&[-1, 3, 1, 3], &[3, 3, 2], &[-2, 2, -2, 2], &[4, -1, 1, 2], &[2, 2, 2, 2], &[3, 1, 2, 2], &[-1, 1, 2, -1, 1, 2], &[2, 1, 1, 3, 1]];
const JAZZ_COMP: &[Cell] = &[&[-1, 3, -1, 3], &[3, 1, -4], &[-2, 1, -1, 3, -1], &[-3, 1, -1, 3], &[-1, 1, -2, 3, 1], &[2, -1, 1, -2, 2]];
const POWER_HOLD: &[Cell] = &[&[8], &[4, 4], &[6, 2], &[3, 3, 2]];
const POWER_DRIVE: &[Cell] =
    &[&[2, 2, 2, 2], &[3, 3, 2], &[2, 1, 1, 2, 1, 1], &[1, 1, 2, 1, 1, 2], &[2, 2, 1, 1, 2], &[1, 1, 1, 1, 1, 1, 1, 1]];
const CHUG: &[Cell] = &[&[1, 1, 1, 1, 1, 1, 1, 1], &[1, 1, 2, 1, 1, 2], &[2, 1, 1, 1, 1, 2]];
const STABS: &[Cell] = &[&[-1, 1, -1, 1, -1, 1, -1, 1], &[-2, 1, -1, -2, 1, -1], &[1, -2, 1, -2, 1, -1], &[-1, 2, -1, -1, 2, -1]];
const SKANK: &[Cell] = &[&[-2, 1, -3, 1, -1], &[-2, 1, -1, -2, 1, -1]];
const UPSTROKE: &[Cell] = &[&[-1, 1, -1, 1, -1, 1, -1, 1]];
const FUNK_COMP: &[Cell] = &[&[1, -1, 1, 1, -2, 1, -1], &[-1, 1, 1, -1, 1, -1, 1, 1], &[2, -1, 1, -1, 1, 1, -1], &[1, 1, -1, 1, -1, 1, -2]];
const STRUM: &[Cell] = &[&[2, 1, 1, 2, 2], &[2, 2, 1, 1, 2], &[3, 1, 2, 2], &[2, 2, 2, 2]];
const TANGO: &[Cell] = &[&[2, 2, 2, 2], &[3, 3, 2], &[1, 1, 2, 2, 2]];
const BOSSA: &[Cell] = &[&[3, 3, 2], &[-1, 2, 2, 3], &[2, 1, 2, 3], &[3, 2, 1, 2]];
const RASGUEADO: &[Cell] = &[&[3, 3, 2], &[1, 1, 1, 2, 1, 2], &[2, 1, 1, 2, 2]];
const HALF: &[Cell] = &[&[4, 4], &[8], &[6, 2]];

// ---- broken chords: indices into (root below, then the voicing upward) ----

const ARPS: &[&[usize]] = &[&[0, 1, 2, 3, 2, 1, 2, 3], &[0, 2, 1, 3, 1, 2, 1, 3], &[0, 1, 2, 1, 3, 1, 2, 1], &[0, 3, 2, 1, 2, 3, 2, 1]];
const ALBERTI: &[&[usize]] = &[&[0, 3, 2, 3, 0, 3, 2, 3], &[1, 3, 2, 3, 1, 3, 2, 3], &[0, 2, 1, 2, 0, 2, 1, 2]];
const UPWARD: &[&[usize]] = &[&[0, 1, 2, 3, 1, 2, 3, 4], &[1, 2, 3, 1, 2, 3, 1, 2], &[0, 1, 2, 3, 4, 3, 2, 1]];
const MONTUNO: &[&[usize]] = &[&[1, 3, 2, 3, 1, 3, 2, 3], &[3, 1, 3, 2, 3, 1, 2, 3], &[1, 2, 3, 1, 3, 2, 1, 3]];
const PICKING: &[&[usize]] = &[&[0, 2, 1, 3, 0, 2, 1, 3], &[0, 3, 1, 3, 0, 3, 1, 3], &[0, 2, 3, 2, 1, 2, 3, 2]];

// ---- bass lines ----

const B_HOLD: &[Bass] = &[&[(6, 'r'), (2, 'f')], &[(4, 'r'), (4, 'f')], &[(8, 'r')], &[(4, 'r'), (2, 'f'), (2, 'o')]];
const B_POP: &[Bass] =
    &[&[(3, 'r'), (1, 'r'), (2, 'f'), (2, 'o')], &[(3, 'r'), (3, 'r'), (2, 'a')], &[(2, 'r'), (1, 'r'), (1, 'r'), (2, 'f'), (2, 'a')]];
const B_EIGHTHS: &[Bass] = &[
    &[(1, 'r'), (1, 'r'), (1, 'r'), (1, 'r'), (1, 'r'), (1, 'r'), (1, 'r'), (1, 'r')],
    &[(1, 'r'), (1, 'r'), (1, 'r'), (1, 'r'), (1, 'r'), (1, 'r'), (1, 'f'), (1, 'a')],
];
const B_WALK: &[Bass] = &[&[(2, 'r'), (2, 'w'), (2, 't'), (2, 'a')], &[(2, 'r'), (2, 't'), (2, 'f'), (2, 'a')]];
const B_BOOGIE: &[Bass] = &[&[(2, 'r'), (2, 't'), (2, 'f'), (2, 't')], &[(2, 'r'), (2, 'f'), (2, 'o'), (2, 'f')]];
const B_OCTAVES: &[Bass] = &[
    &[(1, 'r'), (1, 'o'), (1, 'r'), (1, 'o'), (1, 'r'), (1, 'o'), (1, 'r'), (1, 'o')],
    &[(1, 'r'), (1, 'o'), (1, 'r'), (1, 'o'), (1, 'r'), (1, 'o'), (1, 'f'), (1, 'o')],
];
const B_OFFBEAT: &[Bass] = &[
    &[(1, '_'), (1, 'r'), (1, '_'), (1, 'r'), (1, '_'), (1, 'r'), (1, '_'), (1, 'r')],
    &[(1, '_'), (1, 'r'), (1, '_'), (1, 'r'), (1, '_'), (1, 'f'), (1, '_'), (1, 'o')],
];
const B_808: &[Bass] =
    &[&[(3, 'r'), (3, 'r'), (2, 'o')], &[(6, 'r'), (2, 'f')], &[(3, 'r'), (1, '_'), (2, 'r'), (2, 'F')], &[(4, 'r'), (3, 'r'), (1, 'o')]];
const B_FUNK: &[Bass] = &[
    &[(1, 'r'), (1, '_'), (1, 'o'), (1, 'r'), (1, '_'), (1, 'r'), (1, 'f'), (1, 'o')],
    &[(2, 'r'), (1, 'o'), (1, '_'), (1, 'r'), (1, 'f'), (1, 'a'), (1, '_')],
];
const B_BOOMCHICK: &[Bass] =
    &[&[(2, 'r'), (2, '_'), (2, 'F'), (2, '_')], &[(2, 'r'), (2, '_'), (2, 'f'), (2, '_')], &[(2, 'r'), (2, 'F'), (2, 'f'), (2, 'F')]];
const B_TUMBAO: &[Bass] = &[&[(3, '_'), (3, 'f'), (2, 'r')], &[(3, 'r'), (3, 'f'), (2, 'o')]];
const B_REGGAE: &[Bass] = &[
    &[(2, '_'), (1, 'r'), (1, 'r'), (2, 'f'), (2, 'o')],
    &[(3, 'r'), (1, '_'), (1, 'f'), (1, 'r'), (2, 'a')],
    &[(2, '_'), (2, 'r'), (3, 't'), (1, 'f')],
];
const B_ROOTFIFTH: &[Bass] = &[&[(2, 'r'), (2, 'f'), (2, 'r'), (2, 'f')], &[(3, 'r'), (1, 'r'), (2, 'f'), (2, 'f')]];
const B_SLOW: &[Bass] = &[&[(8, 'r')], &[(4, 'r'), (4, 'F')], &[(6, 'r'), (2, 'f')]];
const B_HALFTIME: &[Bass] = &[&[(8, 'r')], &[(6, 'r'), (2, 'o')], &[(4, 'r'), (2, '_'), (2, 'r')]];

// ---- grooves (work: busier toward the end of each list) ----

const G_ROCK: &[Groove] = &[
    &[
        ("kick", "x.......x.x.....", "x.......x.x.x.x."),
        ("snare", "....X.......X...", "....X.......XXXX"),
        ("hihat", "x.x.x.x.x.x.x.x.", ""),
    ],
    &[("kick", "x.x.....x.x.....", ""), ("snare", "....X.......X...", "....X...X.X.XXXX"), ("ride", "x.x.x.x.x.x.x.x.", "")],
    &[("kick", "x..x..x.x.......", "x..x..x.x..x.xxx"), ("snare", "....X.......X...", ""), ("open_hat", "x.x.x.x.x.x.x.x.", "")],
];
const G_PUNK: &[Groove] = &[
    &[("kick", "x.x.x.x.x.x.x.x.", ""), ("snare", "..X...X...X...X.", "..X...X.X.XXXXXX"), ("hihat", "x.x.x.x.x.x.x.x.", "")],
    &[("kick", "x...x...x...x...", ""), ("snare", "....X.......X...", "....X...XXXXXXXX"), ("crash", "x.x.x.x.x.x.x.x.", "")],
];
const G_DRIVING: &[Groove] = &[
    &[("kick", "x...x...x...x...", ""), ("snare", "....X.......X...", "....X.......X.XX"), ("hihat", "xxxxxxxxxxxxxxxx", "")],
    &[("kick", "x.....x.x.......", ""), ("tom_low", "x.x.x.x.x.x.x.x.", "x.x.x.x.x.x.xxxx"), ("snare", "....X.......X...", "")],
];
const G_DANCEROCK: &[Groove] = &[
    &[("kick", "x...x...x...x...", ""), ("snare", "....X.......X...", "....X.......XXXX"), ("open_hat", "..x...x...x...x.", "")],
    &[
        ("kick", "x...x...x...x...", ""),
        ("snare", "....X.......X...", ""),
        ("hihat", "x.x.x.x.x.x.x.x.", ""),
        ("tambourine", "....x.......x...", ""),
    ],
];
const G_PROG: &[Groove] = &[
    &[
        ("kick", "x..x....x..x....", ""),
        ("snare", "....X.......X...", "..X.X.X.XXX.XXXX"),
        ("ride", "x.x.x.x.x.x.x.x.", ""),
        ("tom_mid", "..............x.", "x.x.x.x.x.x.x.x."),
    ],
    &[("kick", "x.....x...x.....", ""), ("snare", "...X......X..X..", ""), ("hihat", "x.x.x.x.x.x.x.x.", "")],
];
const G_WASH: &[Groove] = &[&[
    ("kick", "x.......x.......", ""),
    ("snare", "....X.......X...", ""),
    ("ride", "x.x.x.x.x.x.x.x.", ""),
    ("crash", "x...............", ""),
]];
const G_METAL: &[Groove] = &[
    &[("kick", "x.x.x.x.x.x.x.x.", ""), ("snare", "....X.......X...", "....X...X.X.XXXX"), ("crash", "x.......x.......", "")],
    &[("kick", "xxxxxxxxxxxxxxxx", ""), ("snare", "....X.......X...", "....X...X.X.XXXX"), ("crash", "x.......x.......", "")],
    &[("kick", "x.xxx.xxx.xxx.xx", ""), ("snare", "....X.......X...", "....X.......XXXX"), ("ride", "x.x.x.x.x.x.x.x.", "")],
];
const G_THRASH: &[Groove] = &[
    &[("kick", "x.x.x.x.x.x.x.x.", ""), ("snare", "..X...X...X...X.", "..X...X.X.XXXXXX"), ("ride", "x.x.x.x.x.x.x.x.", "")],
    &[("kick", "xxxxxxxxxxxxxxxx", ""), ("snare", "..X...X...X...X.", ""), ("crash", "x...x...x...x...", "")],
];
const G_BLAST: &[Groove] = &[
    &[("kick", "x.x.x.x.x.x.x.x.", ""), ("snare", ".x.x.x.x.x.x.x.x", ""), ("crash", "x...x...x...x...", "")],
    &[("kick", "xxxxxxxxxxxxxxxx", ""), ("snare", "x.x.x.x.x.x.x.x.", ""), ("ride", "x.x.x.x.x.x.x.x.", "")],
];
const G_DOOM: &[Groove] = &[
    &[
        ("kick", "x...............", "x.......x.x....."),
        ("snare", "........X.......", "........X...X.XX"),
        ("crash", "x.......x.......", ""),
    ],
    &[("kick", "x.....x.........", ""), ("snare", "........X.......", ""), ("ride", "x...x...x...x...", "")],
];
const G_NU: &[Groove] = &[
    &[("kick", "x.....x...x..x..", ""), ("snare", "....X.......X...", "....X.......X.XX"), ("hihat", "x.x.x.x.x.x.x.x.", "")],
    &[("kick", "x..x......x.....", ""), ("snare", "....X.......X...", ""), ("open_hat", "x...x...x...x...", "")],
];
const G_BREAKDOWN: &[Groove] = &[
    &[("kick", "x..x..x.........", "x..x..x...x.x.x."), ("snare", "........X.......", ""), ("crash", "x.......x.......", "")],
    &[("kick", "xxxxxxxxxxxxxxxx", ""), ("snare", "....X.......X...", ""), ("crash", "x...x...x...x...", "")],
];
const G_POP: &[Groove] = &[
    &[("kick", "x.......x.......", ""), ("clap", "....X.......X...", ""), ("hihat", "x.x.x.x.x.x.x.x.", "x.x.x.x.x.x.xxxx")],
    &[("kick", "x...x...x...x...", ""), ("clap", "....X.......X...", ""), ("open_hat", "..x...x...x...x.", "")],
    &[
        ("kick", "x.....x.x.......", ""),
        ("snare", "....X.......X...", "....X.......X.XX"),
        ("hihat", "x.x.x.x.x.x.x.x.", ""),
        ("shaker", "xxxxxxxxxxxxxxxx", ""),
    ],
];
const G_HALFTIME: &[Groove] = &[
    &[("kick", "x.........x.....", ""), ("snare", "........X.......", "........X.....XX"), ("hihat", "x.x.x.x.x.x.x.x.", "")],
    &[("kick", "x.....x...x.....", ""), ("clap", "........X.......", ""), ("hihat", "xxxxxxxxxxxxxxxx", "xxxxxxxxxxxxx.xx")],
];
const G_HYPER: &[Groove] = &[
    &[("kick", "x..x..x...x..x..", ""), ("clap", "....X.......X...", "....X...XXXXXXXX"), ("hihat", "xxxxxxxxxxxxxxxx", "")],
    &[("kick", "x.x...x.x.x.....", ""), ("snare", "....X..X....X...", "XXXXXXXXXXXXXXXX"), ("hihat", "x.xxx.xxx.xxx.xx", "")],
];
const G_BOOMBAP: &[Groove] = &[
    &[
        ("kick", "x......x..x.....", "x......x..x..x.."),
        ("snare", "....X.......X...", "....X.......X.o."),
        ("hihat", "x.o.x.o.x.o.x.o.", ""),
    ],
    &[("kick", "x.....x...x.....", "x.....x...x..x.."), ("snare", "....X.......X...", ""), ("hihat", "x.x.x.x.x.x.x.x.", "")],
    &[("kick", "x..x......x.....", ""), ("rim", "....x.......x...", "....x.......x.x."), ("hihat", "..x...x...x...x.", "")],
];
const G_LOFI: &[Groove] = &[
    &[
        ("kick", "x......x..x.....", "x......x..x..x.."),
        ("snare", "........X.......", "........X.....o."),
        ("hihat", "x.o.x.o.x.o.x.o.", "x.o.x.o.x.o.xxo."),
    ],
    &[
        ("kick", "x.....x...x.....", "x.....x...x..x.."),
        ("snare", "....X.......X...", "....X.......X.o."),
        ("hihat", "x.x.x.x.x.x.x.x.", ""),
    ],
    &[("kick", "x..x......x.....", "x..x......x..x.x"), ("rim", "....x.......x...", "....x.......x.x."), ("hihat", "..x...x...x...x.", "")],
    &[("kick", "x.......x..x....", ""), ("snare", "....X..o....X...", "....X..o....X.oo"), ("shaker", "x.o.x.o.x.o.x.o.", "")],
];
const G_TRAP: &[Groove] = &[
    &[
        ("kick", "x.........x.....", "x.........x..x.."),
        ("clap", "........X.......", ""),
        ("hihat", "x.x.x.x.x.x.x.x.", "x.x.x.x.xxxxxxxx"),
    ],
    &[("kick", "x......x..x.....", ""), ("snare", "........X.......", ""), ("hihat", "xxxxxxxxxxxxxxxx", "x.x.xxxx.x.xxxxx")],
];
const G_DRILL: &[Groove] = &[
    &[("kick", "x.........x..x..", ""), ("snare", "......X........X", ""), ("hihat", "x..x..x.x.x..x..", "x..x..x.xxxx.x..")],
    &[("kick", "x.....x...x.....", ""), ("snare", "......X.....X...", ""), ("hihat", "x.x..x.xx.x..x.x", "")],
];
const G_GRIME: &[Groove] = &[
    &[("kick", "x.........x.....", ""), ("snare", "........X.......", "........X..X.X.X"), ("hihat", "x...x...x...x...", "")],
    &[("kick", "x..x......x.....", ""), ("clap", "........X.......", ""), ("rim", "..x...x...x...x.", "")],
];
const G_GFUNK: &[Groove] = &[
    &[
        ("kick", "x.....x...x.....", ""),
        ("clap", "....X.......X...", ""),
        ("hihat", "x.x.x.x.x.x.x.x.", ""),
        ("shaker", "..x...x...x...x.", ""),
    ],
    &[("kick", "x......x..x.....", ""), ("snare", "....X.......X...", "....X.......X.X."), ("hihat", "x.xxx.xxx.xxx.xx", "")],
];
const G_RNB: &[Groove] = &[
    &[
        ("kick", "x......x..x.....", ""),
        ("snare", "....X.......X...", ""),
        ("hihat", "x.x.x.xxx.x.x.x.", ""),
        ("rim", "..............x.", ""),
    ],
    &[("kick", "x.........x..x..", ""), ("clap", "....X.......X...", ""), ("hihat", "xxxxxxxxxxxxxxxx", "")],
];
const G_HOUSE: &[Groove] = &[
    &[
        ("kick", "x...x...x...x...", ""),
        ("clap", "....X.......X...", ""),
        ("open_hat", "..x...x...x...x.", ""),
        ("hihat", "xxxxxxxxxxxxxxxx", ""),
    ],
    &[
        ("kick", "x...x...x...x...", ""),
        ("clap", "....X.......X...", "....X.......X.XX"),
        ("open_hat", "..x...x...x...x.", ""),
        ("shaker", "x.x.x.x.x.x.x.x.", ""),
    ],
];
const G_TECHNO: &[Groove] = &[
    &[("kick", "x...x...x...x...", ""), ("hihat", "..x...x...x...x.", ""), ("rim", "......x.......x.", "")],
    &[
        ("kick", "x...x...x...x...", ""),
        ("clap", "....x.......x...", ""),
        ("hihat", "xxxxxxxxxxxxxxxx", ""),
        ("open_hat", "..x...x...x...x.", ""),
    ],
];
const G_DNB: &[Groove] = &[
    &[("kick", "x.........x.....", ""), ("snare", "....X.......X...", "....X..X.X..X.XX"), ("hihat", "x.x.x.x.x.x.x.x.", "")],
    &[("kick", "x.........x..x..", ""), ("snare", "....X..o.o..X...", ""), ("ride", "x.x.x.x.x.x.x.x.", "")],
];
const G_DUBSTEP: &[Groove] = &[
    &[("kick", "x.........x.....", ""), ("snare", "........X.......", "........X.X.XXXX"), ("hihat", "x.x.x.x.x.x.x.x.", "")],
    &[("kick", "x..x......x.....", ""), ("snare", "........X.......", ""), ("hihat", "..x...x...x...x.", "")],
];
const G_IDM: &[Groove] = &[
    &[("kick", "x..x...x..x...x.", ""), ("snare", "....x..x.....x..", ""), ("hihat", "xx.x.xx.x.xxx.x.", "x.x.x.xxxxxxxxxx")],
    &[("kick", "x.....x..x......", ""), ("rim", "...x.x.....x.x..", ""), ("shaker", "x.xx.x.xx.x.xx.x", "")],
];
const G_SYNTHWAVE: &[Groove] = &[
    &[
        ("kick", "x...x...x...x...", "x...x...x...x.xx"),
        ("clap", "....X.......X...", ""),
        ("hihat", "..x...x...x...x.", "..x...x...x.xxx."),
    ],
    &[("kick", "x.......x.x.....", ""), ("snare", "....X.......X...", "....X.......X.XX"), ("hihat", "x.x.x.x.x.x.x.x.", "")],
    &[("kick", "x...x...x...x...", ""), ("snare", "....X.......X...", "....X...X...XXXX"), ("open_hat", "..x...x...x...x.", "")],
];
const G_ELECTRO: &[Groove] = &[
    &[
        ("kick", "x.....x...x.....", ""),
        ("clap", "....X.......X...", ""),
        ("hihat", "x.x.x.x.x.x.x.x.", ""),
        ("cowbell", "..x.....x.....x.", ""),
    ],
    &[("kick", "x..x..x...x.....", ""), ("snare", "....X.......X...", ""), ("hihat", "xxxxxxxxxxxxxxxx", "")],
];
const G_BREAKS: &[Groove] = &[
    &[("kick", "x.........x.x...", ""), ("snare", "....X..x.X..X...", "....X..x.X..XXXX"), ("hihat", "x.x.x.x.x.x.x.x.", "")],
    &[("kick", "x.x.......x.....", ""), ("snare", "....X.......X..x", ""), ("ride", "x.x.x.x.x.x.x.x.", "")],
];
const G_2STEP: &[Groove] = &[
    &[
        ("kick", "x.........x.....", "x.........x..x.."),
        ("snare", "....X.......X...", ""),
        ("hihat", "..x...x...x...x.", ""),
        ("shaker", "x.xxx.xxx.xxx.xx", ""),
    ],
    &[("kick", "x......x..x.....", ""), ("rim", "....x.......x...", ""), ("open_hat", "..x...x...x...x.", "")],
];
const G_HARDSTYLE: &[Groove] = &[
    &[("kick", "x...x...x...x...", ""), ("clap", "....X.......X...", ""), ("open_hat", "..x...x...x...x.", "")],
    &[("kick", "x...x...x...x...", "xxxxxxxxxxxxxxxx"), ("snare", "....X.......X...", ""), ("hihat", "xxxxxxxxxxxxxxxx", "")],
];
const G_DOWNTEMPO: &[Groove] = &[
    &[("kick", "x......x..x.....", ""), ("snare", "........X.......", ""), ("shaker", "x.xxx.xxx.xxx.xx", "")],
    &[("kick", "x.....x...x.....", ""), ("rim", "....x.......x...", ""), ("hihat", "x.x.x.x.x.x.x.x.", "")],
];
const G_CHIP: &[Groove] = &[
    &[
        ("kick", "x...x...x...x...", "x...x...x.x.x.x."),
        ("snare", "....X.......X...", "....X.......XXXX"),
        ("hihat", "x.x.x.x.x.x.x.x.", ""),
    ],
    &[("kick", "x..x..x...x.....", ""), ("snare", "....X.......X...", "....X...X...XXXX"), ("hihat", "xxxxxxxxxxxxxxxx", "")],
    &[("kick", "x.......x.x.....", ""), ("clap", "....X.......X...", "....X.......X.XX"), ("open_hat", "..x...x...x...x.", "")],
];
const G_JAZZ: &[Groove] = &[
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
];
const G_FREE: &[Groove] = &[
    &[
        ("ride", "x..x.x...xx.x..x", "x.x.xx.x.xxxxx.x"),
        ("snare", "..o....o.....o..", ""),
        ("tom_mid", ".......x.......x", "x.x.x.x.x.x.x.x."),
    ],
    &[("ride", "x.x..x.xx..x.x..", ""), ("kick", "x......x...x....", ""), ("snare", "...o..o.....o..o", "")],
];
const G_FUSION: &[Groove] = &[
    &[("kick", "x.....x...x..x..", ""), ("snare", "....X..o.o..X...", "....X..o.o..XXXX"), ("hihat", "xxxxxxxxxxxxxxxx", "")],
    &[("kick", "x..x......x.....", ""), ("snare", "....X.......X..o", ""), ("ride", "x.x.x.x.x.x.x.x.", "")],
];
const G_SMOOTH: &[Groove] = &[
    &[("kick", "x......x..x.....", ""), ("rim", "....x.......x...", ""), ("hihat", "x.x.x.x.x.x.x.x.", "")],
    &[("kick", "x.....x...x.....", ""), ("snare", "....X.......X...", ""), ("hihat", "x.xxx.xxx.xxx.xx", "")],
];
const G_SHUFFLE: &[Groove] = &[
    &[("kick", "x.....x.....", "x.....x..x.x"), ("snare", "...X.....X..", "...X.....XXX"), ("hihat", "x.xx.xx.xx.x", "")],
    &[("kick", "x..x..x..x..", ""), ("snare", "...X.....X..", ""), ("ride", "x.xx.xx.xx.x", "")],
];
const G_STOMP: &[Groove] = &[&[("kick", "x...x...x...x...", ""), ("tambourine", "....x.......x...", "")]];
const G_SOUL: &[Groove] = &[
    &[
        ("kick", "x.......x.x.....", ""),
        ("snare", "....X.......X...", "....X.......X.XX"),
        ("hihat", "x.x.x.x.x.x.x.x.", ""),
        ("tambourine", "....x.......x...", ""),
    ],
    &[("kick", "x..x....x.......", ""), ("snare", "....X.......X...", ""), ("hihat", "x.x.x.x.x.x.x.x.", "")],
];
const G_MOTOWN: &[Groove] = &[
    &[("kick", "x.x.....x.x.....", ""), ("snare", "X...X...X...X...", ""), ("tambourine", "x...x...x...x...", "")],
    &[("kick", "x...x...x...x...", ""), ("snare", "....X.......X...", ""), ("tambourine", "x.x.x.x.x.x.x.x.", "")],
];
const G_FUNK: &[Groove] = &[
    &[("kick", "x..x..x...x.x...", ""), ("snare", "....X..o.o..X..o", "....X..o.o..X.XX"), ("hihat", "xxxxxxxxxxxxxxxx", "")],
    &[
        ("kick", "x.x....x..x.....", ""),
        ("snare", "....X.o.....X.o.", ""),
        ("hihat", "x.x.x.x.x.x.x.x.", ""),
        ("open_hat", "..............x.", ""),
    ],
];
const G_DISCO: &[Groove] = &[
    &[
        ("kick", "x...x...x...x...", ""),
        ("snare", "....X.......X...", ""),
        ("open_hat", "..x...x...x...x.", ""),
        ("hihat", "x.x.x.x.x.x.x.x.", ""),
    ],
    &[
        ("kick", "x...x...x...x...", ""),
        ("clap", "....X.......X...", ""),
        ("open_hat", "..x...x...x...x.", ""),
        ("tambourine", "xxxxxxxxxxxxxxxx", ""),
    ],
];
const G_GOSPEL: &[Groove] = &[
    &[("kick", "x.....x.....", ""), ("snare", "...X.....X..", "...X.....XXX"), ("hihat", "x.xx.xx.xx.x", ""), ("clap", "...x.....x..", "")],
    &[
        ("kick", "x.......x.x.....", ""),
        ("clap", "....X.......X...", ""),
        ("hihat", "x.x.x.x.x.x.x.x.", ""),
        ("tambourine", "....x.......x...", ""),
    ],
];
const G_DOOWOP: &[Groove] = &[&[("kick", "x.....x.....", ""), ("snare", "...X.....X..", ""), ("hihat", "x.xx.xx.xx.x", "")]];
const G_TRAIN: &[Groove] = &[
    &[("kick", "x.......x.......", ""), ("snare", "oooXoooXoooXoooX", ""), ("hihat", "....x.......x...", "")],
    &[("kick", "x.......x.......", ""), ("snare", "....X.......X...", ""), ("hihat", "x.x.x.x.x.x.x.x.", "")],
];
const G_BLUEGRASS: &[Groove] = &[&[("snare", "....o.......o...", ""), ("shaker", "..x...x...x...x.", "")]];
const G_FOLK: &[Groove] = &[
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
];
const G_CELTIC: &[Groove] = &[
    &[("tom_low", "x..x..x.x..x..x.", ""), ("shaker", "x.x.x.x.x.x.x.x.", "")],
    &[("tom_low", "x.......x.......", ""), ("tom_mid", "...x..x....x..x.", ""), ("tambourine", "....x.......x...", "")],
];
const G_ORCH: &[Groove] = &[&[("tom_low", "x.......x.......", "x.......x.x.x.x."), ("crash", "x...............", "")]];
const G_SALSA: &[Groove] = &[
    &[("rim", "x..x..x.|..x.x...", ""), ("cowbell", "x.x.x.x.", ""), ("tom_high", "..x...xx", ""), ("tom_low", ".......x", "")],
    &[("rim", "..x.x...|x..x..x.", ""), ("cowbell", "x.xxx.xx", ""), ("tom_high", "...x..xx", ""), ("shaker", "xxxxxxxx", "")],
];
const G_BACHATA: &[Groove] =
    &[&[("tom_high", "x.x.x.xx", ""), ("tom_mid", ".......x", ""), ("shaker", "x.xxx.xxx.xxx.xx", ""), ("kick", "x.......x.......", "")]];
const G_DEMBOW: &[Groove] = &[
    &[("kick", "x...x...x...x...", ""), ("snare", "...x..x....x..x.", ""), ("hihat", "x.x.x.x.x.x.x.x.", "")],
    &[("kick", "x...x...x...x...", ""), ("clap", "...x..x....x..x.", ""), ("shaker", "xxxxxxxxxxxxxxxx", "")],
];
const G_CUMBIA: &[Groove] = &[&[
    ("shaker", "x.xxx.xxx.xxx.xx", ""),
    ("kick", "x.......x.......", ""),
    ("tom_high", "..x...x...x...x.", ""),
    ("cowbell", "....x.......x...", ""),
]];
const G_TANGO: &[Groove] = &[&[("tom_low", "x...x...x...x...", ""), ("rim", "........x.x.....", "")]];
const G_BOSSA: &[Groove] = &[
    &[("rim", "x..x..x...x..x..", ""), ("kick", "x..x....x..x....", ""), ("shaker", "xxxxxxxxxxxxxxxx", "")],
    &[("rim", "x..x...x..x..x..", ""), ("kick", "x......xx......x", ""), ("hihat", "x.x.x.x.x.x.x.x.", "")],
];
const G_SAMBA: &[Groove] = &[&[
    ("kick", "....x.......x...", ""),
    ("tom_low", "x.......x.......", ""),
    ("rim", "x.xx.x.xx.x.x.x.", ""),
    ("shaker", "xxxxxxxxxxxxxxxx", ""),
    ("tambourine", "x..xx..xx..xx..x", ""),
]];
const G_MERENGUE: &[Groove] = &[&[
    ("shaker", "x.xxx.xxx.xxx.xx", ""),
    ("tom_high", "x...x...x...xx.x", ""),
    ("kick", "x...x...x...x...", ""),
    ("rim", "....x.......x...", ""),
]];
const G_ONEDROP: &[Groove] = &[
    &[("kick", "........x.......", ""), ("rim", "........x.......", "....x...x.x.x.x."), ("hihat", "x.x.x.x.x.x.x.x.", "")],
    &[
        ("kick", "x.......x.......", ""),
        ("snare", "........X.......", ""),
        ("hihat", "x.x.x.x.x.x.x.x.", ""),
        ("open_hat", "..............x.", ""),
    ],
];
const G_SKA: &[Groove] = &[
    &[("kick", "x.......x.......", ""), ("snare", "....X.......X...", "....X.......XXXX"), ("hihat", "..x...x...x...x.", "")],
    &[("kick", "x...x...x...x...", ""), ("snare", "....X.......X...", ""), ("open_hat", "..x...x...x...x.", "")],
];
const G_AFRO: &[Groove] = &[
    &[
        ("kick", "x..x..x...x..x..", ""),
        ("rim", "...x..x....x..x.", ""),
        ("shaker", "xxxxxxxxxxxxxxxx", ""),
        ("tom_high", "......x.......x.", ""),
    ],
    &[
        ("kick", "x.....x.x.......", ""),
        ("clap", "....X.......X...", ""),
        ("shaker", "x.xxx.xxx.xxx.xx", ""),
        ("cowbell", "x..x..x...x..x..", ""),
    ],
];
const G_HIGHLIFE: &[Groove] =
    &[&[("cowbell", "x.x.xx.x.x.x", ""), ("kick", "x.....x.....", ""), ("shaker", "xxxxxxxxxxxx", ""), ("tom_high", "...x.....x.x", "")]];
const G_AMAPIANO: &[Groove] = &[
    &[
        ("kick", "x...x...x...x...", ""),
        ("shaker", "xxxxxxxxxxxxxxxx", ""),
        ("rim", "..x....x..x....x", ""),
        ("clap", "....X.......X...", ""),
    ],
    &[("kick", "x...x...x...x...", ""), ("shaker", "x.xxx.xxx.xxx.xx", ""), ("rim", "...x..x...x..x..", "")],
];
const G_PALMAS: &[Groove] =
    &[&[("clap", "x..x..x..x.x", ""), ("rim", "..x..x..x...", "")], &[("clap", "..x...x.x.x.x...", ""), ("rim", "x...x.......x...", "")]];
const G_TABLA: &[Groove] = &[
    &[("tom_high", "x.xx..x.x.xx..x.", ""), ("tom_low", "x.....x...x.....", ""), ("shaker", "x.x.x.x.x.x.x.x.", "")],
    &[("tom_high", "x..x..x.x.xx.x..", ""), ("tom_mid", "..x.....x.......", ""), ("tambourine", "....x.......x...", "")],
];
const G_QAWWALI: &[Groove] = &[
    &[("clap", "x...x.x.x...x.x.", ""), ("tom_high", "x.xx..x.x.xx..x.", ""), ("tom_low", "x.......x.......", "")],
    &[("clap", "x.x.x.x.x.x.x.x.", ""), ("tom_high", "xx.xx.x.xx.xx.x.", ""), ("tom_low", "x..x....x..x....", "")],
];

// Calm grooves for the focus section (layer 2), by family feel.
const F_HAT: Groove = &[("hihat", "..x...x...x...x.", "..x...x...x.x.x."), ("kick", "x.........x.....", "")];
const F_FOUR: Groove = &[("hihat", "..x...x...x...x.", "..x...x...x.xxx."), ("kick", "x.......x.......", "")];
const F_RIDE: Groove = &[("ride", "x...x...x...x...", "x...x...x...x.x.")];
const F_SHAKER: Groove = &[("shaker", "x.x.x.x.x.x.x.x.", ""), ("kick", "x.......x.......", "")];
const F_TRIPLET: Groove = &[("ride", "x.xx.xx.xx.x", ""), ("kick", "x.....x.....", "")];
const F_RIM: Groove = &[("rim", "x..x..x...x..x..", ""), ("shaker", "x.x.x.x.x.x.x.x.", "")];
const F_TOMS: Groove = &[("tom_high", "x.x...x.x.x...x.", ""), ("shaker", "..x...x...x...x.", "")];
const F_NONE: Groove = &[];

// Tension: a pulse under the strings (layer 0) and a beat that comes in (layer 2).
const T_ROCK: Groove = &[
    ("hihat", "x.x.x.x.x.x.x.x.", "x.x.x.x.x.xxx.x."),
    ("kick", "x.......x.x.....", "x.......x.x.x.x."),
    ("snare", "....X.......X...", "....X.......XXXX"),
];
const T_METAL: Groove =
    &[("ride", "x.x.x.x.x.x.x.x.", ""), ("kick", "x.x.x.x.x.x.x.x.", ""), ("snare", "....X.......X...", "....X...X.X.XXXX")];
const T_TRAP: Groove =
    &[("hihat", "xxxxxxxxxxxxxxxx", "x.x.xxxxxxxxxxxx"), ("kick", "x.........x.....", ""), ("snare", "........X.......", "")];
const T_FOUR: Groove = &[("hihat", "x.x.x.x.x.x.x.x.", ""), ("kick", "x...x...x...x...", ""), ("clap", "....X.......X...", "")];
const T_JAZZ: Groove =
    &[("ride", "x.x.x.x.x.x.x.x.", ""), ("kick", "x.......x.......", ""), ("snare", "......o.......o.", "..o...o...o.o.o.")];
const T_LATIN: Groove = &[("shaker", "xxxxxxxxxxxxxxxx", ""), ("tom_low", "x.......x.x.....", ""), ("tom_high", "...x..x....x..x.", "")];
const T_ORCH: Groove = &[("tom_low", "x.......x.x.....", "x.......x.x.x.x.")];

/// Effects each part plays through (salt's per-line chains); one is picked per song.
#[derive(Debug, Clone, Copy)]
pub struct Fx {
    pub keys: &'static [&'static str],
    pub pad: &'static [&'static str],
    pub lead: &'static [&'static str],
    pub bass: &'static [&'static str],
    pub hat: &'static [&'static str],
}

const NOFX: &[&str] = &[""];

/// A way of making music. See the module documentation.
#[derive(Debug, Clone, Copy)]
pub struct Family {
    pub name: &'static str,
    pub tempo: (u32, u32),
    pub swing: Option<f64>,
    pub reverb: f64,
    pub harmony: &'static [Harmony],
    pub keys: &'static [&'static str],
    pub pads: &'static [&'static str],
    pub leads_focus: &'static [&'static str],
    pub leads_work: &'static [&'static str],
    pub basses: &'static [&'static str],
    pub kit: Option<&'static str>,
    pub sting: &'static [&'static str],
    pub comp_focus: &'static [Cell],
    pub comp_work: &'static [Cell],
    /// Broken chords for plucked keys (or always, with `arp`).
    pub arps: &'static [&'static [usize]],
    pub arp: bool,
    pub bass_focus: &'static [Bass],
    pub bass_work: &'static [Bass],
    pub grooves: &'static [Groove],
    pub focus_groove: Groove,
    pub tension_groove: Groove,
    pub tension_lead: &'static str,
    /// The ostinato under tension: `pulse` (a synth) or `celli`.
    pub tension_ost: &'static str,
    /// What comes in at work's layer 3: `strings`, or `pad` (the song's pad an octave up).
    pub lift: &'static str,
    pub fx: Fx,
    /// Families a genre of this one may drift to.
    pub near: &'static [&'static str],
}

/// A genre: its family with a few things changed. See the module documentation.
#[derive(Debug, Clone, Copy)]
pub struct Genre {
    pub name: &'static str,
    pub family: &'static str,
    /// Other words for it, matched whole: "dnb", "lo fi".
    pub words: &'static [&'static str],
    pub tempo: Option<(u32, u32)>,
    /// Some(0.5) is straight.
    pub swing: Option<f64>,
    /// The range energy is kept in (0 calm .. 1 busy).
    pub energy: (f64, f64),
    pub reverb: Option<f64>,
    pub harmony: Option<&'static [Harmony]>,
    pub keys: Option<&'static [&'static str]>,
    pub pads: Option<&'static [&'static str]>,
    pub leads: Option<&'static [&'static str]>,
    pub basses: Option<&'static [&'static str]>,
    /// Some(None): no drums.
    pub kit: Option<Option<&'static str>>,
    pub grooves: Option<&'static [Groove]>,
    pub focus_groove: Option<Groove>,
    pub comp_work: Option<&'static [Cell]>,
    pub arps: Option<&'static [&'static [usize]]>,
    pub arp: Option<bool>,
    pub bass_work: Option<&'static [Bass]>,
    pub fx: Option<Fx>,
    /// Chug power chords on eighths and a double kick.
    pub heavy: bool,
    /// Genres in other families it may drift to.
    pub near: &'static [&'static str],
}

const G: Genre = Genre {
    name: "",
    family: "",
    words: &[],
    tempo: None,
    swing: None,
    energy: (0.0, 1.0),
    reverb: None,
    harmony: None,
    keys: None,
    pads: None,
    leads: None,
    basses: None,
    kit: None,
    grooves: None,
    focus_groove: None,
    comp_work: None,
    arps: None,
    arp: None,
    bass_work: None,
    fx: None,
    heavy: false,
    near: &[],
};

const ROCK_FX: Fx = Fx {
    keys: &["highpass 90 lowpass 6000"],
    pad: &["drive 0.15 highpass 200"],
    lead: &["drive 0.35 delay 0.2", "drive 0.45 reverb 0.35"],
    bass: &["drive 0.2 lowpass 2500"],
    hat: NOFX,
};
const ELECTRONIC_FX: Fx = Fx {
    keys: &["delay 0.25", "delay 0.3 highpass 150"],
    pad: &["highpass 220"],
    lead: &["delay 0.3 reverb 0.45", "delay 0.35"],
    bass: &["lowpass 1100"],
    hat: &["highpass 7000"],
};

pub static FAMILIES: &[Family] = &[
    Family {
        name: "rock",
        tempo: (104, 150),
        swing: None,
        reverb: 0.2,
        harmony: H_ROCK,
        keys: &["dgtr", "rockgtr", "overdrive"],
        pads: &["organ", "analogpad"],
        leads_focus: &["leadsaw", "dgtr"],
        leads_work: &["leadsaw", "dgtr"],
        basses: &["pickbass", "fbass"],
        kit: Some("Power"),
        sting: &["dgtr", "leadsaw"],
        comp_focus: POWER_HOLD,
        comp_work: POWER_DRIVE,
        arps: ARPS,
        arp: false,
        bass_focus: &[&[(8, 'r')], &[(4, 'r'), (4, 'f')]],
        bass_work: B_EIGHTHS,
        grooves: G_ROCK,
        focus_groove: F_HAT,
        tension_groove: T_ROCK,
        tension_lead: "leadsaw",
        tension_ost: "pulse",
        lift: "pad",
        fx: ROCK_FX,
        near: &["metal", "pop", "country"],
    },
    Family {
        name: "metal",
        tempo: (130, 180),
        swing: None,
        reverb: 0.2,
        harmony: H_METAL,
        keys: &["dgtr", "muted"],
        pads: &["organ", "analogpad", "choir"],
        leads_focus: &["leadsaw", "dgtr"],
        leads_work: &["leadsaw", "dgtr"],
        basses: &["pickbass"],
        kit: Some("Power"),
        sting: &["dgtr", "leadsaw"],
        comp_focus: POWER_HOLD,
        comp_work: CHUG,
        arps: ARPS,
        arp: false,
        bass_focus: &[&[(8, 'r')], &[(4, 'r'), (4, 'r')]],
        bass_work: B_EIGHTHS,
        grooves: G_METAL,
        focus_groove: F_HAT,
        tension_groove: T_METAL,
        tension_lead: "leadsaw",
        tension_ost: "pulse",
        lift: "pad",
        fx: Fx { keys: &["highpass 100 lowpass 5500"], ..ROCK_FX },
        near: &["rock"],
    },
    Family {
        name: "pop",
        tempo: (96, 126),
        swing: None,
        reverb: 0.3,
        harmony: H_POP,
        keys: &["piano", "synthpluck", "polysynth", "cleangtr"],
        pads: &["warmpad", "analogpad", "glasspad", "strings"],
        leads_focus: &["glassbell", "kalimba", "vibes", "flute"],
        leads_work: &["leadsaw", "glassbell", "vibes", "oohs"],
        basses: &["synthbass", "fbass", "moogbass"],
        kit: Some("Standard"),
        sting: &["glassbell", "glock"],
        comp_focus: SUSTAIN,
        comp_work: POP_COMP,
        arps: ARPS,
        arp: false,
        bass_focus: B_HOLD,
        bass_work: B_POP,
        grooves: G_POP,
        focus_groove: F_FOUR,
        tension_groove: T_FOUR,
        tension_lead: "leadsaw",
        tension_ost: "pulse",
        lift: "pad",
        fx: Fx { keys: &["delay 0.2", "highpass 120"], ..ELECTRONIC_FX },
        near: &["electronic", "rock", "hiphop"],
    },
    Family {
        name: "hiphop",
        tempo: (80, 98),
        swing: Some(0.56),
        reverb: 0.3,
        harmony: H_DARK7,
        keys: &["rhodes", "piano", "fmep"],
        pads: &["warmpad", "strings", "glasspad"],
        leads_focus: &["glassbell", "flute", "vibes", "kalimba"],
        leads_work: &["glassbell", "flute", "vibes", "kalimba"],
        basses: &["boom808", "subbass", "fbass"],
        kit: Some("TR-808"),
        sting: &["glassbell", "vibes"],
        comp_focus: SUSTAIN,
        comp_work: &[&[-1, 3, 1, 3], &[4, -1, 1, 2], &[3, 3, 2], &[-2, 2, -2, 2]],
        arps: ARPS,
        arp: false,
        bass_focus: B_HOLD,
        bass_work: B_808,
        grooves: G_BOOMBAP,
        focus_groove: F_HAT,
        tension_groove: T_TRAP,
        tension_lead: "leadsaw",
        tension_ost: "pulse",
        lift: "pad",
        fx: Fx {
            keys: &["lowpass 3200 crush 0.08", "lowpass 2600", "crush 0.12 lowpass 3600"],
            pad: &["highpass 220"],
            lead: &["delay 0.2", "lowpass 5000 delay 0.25", "reverb 0.45"],
            bass: &["lowpass 1100"],
            hat: &["highpass 6500 crush 0.1"],
        },
        near: &["soul", "electronic", "pop"],
    },
    Family {
        name: "electronic",
        tempo: (118, 132),
        swing: None,
        reverb: 0.35,
        harmony: H_DARK7,
        keys: &["synthpluck", "supersaw", "stab"],
        pads: &["analogpad", "supersaw", "glasspad"],
        leads_focus: &["glassbell", "leadsaw", "kalimba"],
        leads_work: &["leadsaw", "glassbell"],
        basses: &["moogbass", "subbass", "acid"],
        kit: Some("Electronic"),
        sting: &["glassbell", "glock"],
        comp_focus: SUSTAIN,
        comp_work: STABS,
        arps: UPWARD,
        arp: false,
        bass_focus: B_HOLD,
        bass_work: B_OFFBEAT,
        grooves: G_HOUSE,
        focus_groove: F_FOUR,
        tension_groove: T_FOUR,
        tension_lead: "leadsaw",
        tension_ost: "pulse",
        lift: "pad",
        fx: ELECTRONIC_FX,
        near: &["pop", "hiphop"],
    },
    Family {
        name: "jazz",
        tempo: (96, 132),
        swing: Some(0.64),
        reverb: 0.3,
        harmony: H_JAZZ,
        keys: &["piano", "rhodes", "jazzgtr"],
        pads: &["strings", "warmpad"],
        leads_focus: &["vibes", "clarinet", "flute", "tenorsax"],
        leads_work: &["vibes", "clarinet", "altosax", "tenorsax", "mutetrumpet"],
        basses: &["upright"],
        kit: Some("Jazz"),
        sting: &["vibes", "celesta"],
        comp_focus: SUSTAIN,
        comp_work: JAZZ_COMP,
        arps: ARPS,
        arp: false,
        bass_focus: B_HOLD,
        bass_work: B_WALK,
        grooves: G_JAZZ,
        focus_groove: F_RIDE,
        tension_groove: T_JAZZ,
        tension_lead: "horns",
        tension_ost: "celli",
        lift: "strings",
        fx: Fx { keys: NOFX, pad: NOFX, lead: &["reverb 0.4", "delay 0.12"], bass: &["lowpass 1600"], hat: NOFX },
        near: &["soul", "latin", "hiphop"],
    },
    Family {
        name: "soul",
        tempo: (92, 118),
        swing: None,
        reverb: 0.3,
        harmony: H_SOUL,
        keys: &["organ", "piano", "rhodes", "cleangtr"],
        pads: &["strings", "brass", "oohs"],
        leads_focus: &["tenorsax", "vibes", "flute", "trumpet"],
        leads_work: &["trumpet", "tenorsax", "altosax", "brass"],
        basses: &["fbass", "pickbass"],
        kit: Some("Standard"),
        sting: &["brass", "vibes"],
        comp_focus: SUSTAIN,
        comp_work: &[&[-2, 2, -2, 2], &[2, 2, 2, 2], &[-1, 3, 1, 3], &[3, 1, 2, 2]],
        arps: ARPS,
        arp: false,
        bass_focus: B_HOLD,
        bass_work: &[&[(3, 'r'), (1, 'o'), (2, 'f'), (1, 't'), (1, 'a')], &[(2, 'r'), (1, 'r'), (1, 'f'), (2, 'o'), (2, 'a')]],
        grooves: G_SOUL,
        focus_groove: F_HAT,
        tension_groove: T_ROCK,
        tension_lead: "brass",
        tension_ost: "celli",
        lift: "strings",
        fx: Fx {
            keys: &["", "drive 0.1"],
            pad: &["highpass 200"],
            lead: &["reverb 0.4", "delay 0.15"],
            bass: &["lowpass 1800"],
            hat: NOFX,
        },
        near: &["jazz", "hiphop", "pop"],
    },
    Family {
        name: "country",
        tempo: (88, 124),
        swing: None,
        reverb: 0.3,
        harmony: H_FOLK,
        keys: &["steelgtr", "guitar", "piano"],
        pads: &["strings", "warmpad", "organ"],
        leads_focus: &["fiddle", "harmonica", "flute", "mandolin"],
        leads_work: &["fiddle", "harmonica", "mandolin", "banjo"],
        basses: &["upright", "fbass"],
        kit: Some("Room"),
        sting: &["glock", "harp"],
        comp_focus: SUSTAIN,
        comp_work: STRUM,
        arps: PICKING,
        arp: false,
        bass_focus: B_HOLD,
        bass_work: B_BOOMCHICK,
        grooves: G_FOLK,
        focus_groove: F_SHAKER,
        tension_groove: T_ROCK,
        tension_lead: "fiddle",
        tension_ost: "celli",
        lift: "strings",
        fx: Fx { keys: NOFX, pad: &["highpass 220"], lead: &["reverb 0.4"], bass: NOFX, hat: NOFX },
        near: &["rock", "soul", "classical"],
    },
    Family {
        name: "classical",
        tempo: (72, 112),
        swing: None,
        reverb: 0.45,
        harmony: H_CLASSICAL,
        keys: &["piano", "harp"],
        pads: &["strings", "choir"],
        leads_focus: &["flute", "oboe", "clarinet", "violin"],
        leads_work: &["flute", "oboe", "violin", "horns"],
        basses: &["celli", "contrabass"],
        kit: None,
        sting: &["glock", "celesta", "harp"],
        comp_focus: SUSTAIN,
        comp_work: &[&[2, 2, 2, 2], &[4, 4], &[3, 1, 4]],
        arps: ALBERTI,
        arp: true,
        bass_focus: B_SLOW,
        bass_work: &[&[(2, 'r'), (2, 'f'), (2, 'o'), (2, 'f')], &[(4, 'r'), (4, 'F')], &[(2, 'r'), (2, 'r'), (2, 'f'), (2, 'a')]],
        grooves: &[],
        focus_groove: F_NONE,
        tension_groove: T_ORCH,
        tension_lead: "horns",
        tension_ost: "celli",
        lift: "strings",
        fx: Fx { keys: NOFX, pad: &["reverb 0.55"], lead: &["reverb 0.5"], bass: NOFX, hat: NOFX },
        near: &["country", "jazz"],
    },
    Family {
        name: "latin",
        tempo: (96, 130),
        swing: None,
        reverb: 0.3,
        harmony: H_LATIN,
        keys: &["piano", "guitar"],
        pads: &["strings", "brass"],
        leads_focus: &["flute", "trumpet", "violin", "altosax"],
        leads_work: &["trumpet", "brass", "flute", "altosax"],
        basses: &["upright", "fbass"],
        kit: Some("Standard"),
        sting: &["brass", "vibes"],
        comp_focus: SUSTAIN,
        comp_work: BOSSA,
        arps: MONTUNO,
        arp: false,
        bass_focus: B_HOLD,
        bass_work: B_TUMBAO,
        grooves: G_SALSA,
        focus_groove: F_RIM,
        tension_groove: T_LATIN,
        tension_lead: "brass",
        tension_ost: "celli",
        lift: "strings",
        fx: Fx { keys: NOFX, pad: &["highpass 200"], lead: &["reverb 0.35", "delay 0.12"], bass: &["lowpass 1800"], hat: NOFX },
        near: &["jazz", "caribbean", "world"],
    },
    Family {
        name: "caribbean",
        tempo: (70, 110),
        swing: Some(0.56),
        reverb: 0.35,
        harmony: H_REGGAE,
        keys: &["organ", "cleangtr", "piano"],
        pads: &["organ", "warmpad", "brass"],
        leads_focus: &["melodica", "steeldrums", "flute", "trumpet"],
        leads_work: &["trumpet", "melodica", "steeldrums", "brass"],
        basses: &["fbass", "subbass"],
        kit: Some("Standard"),
        sting: &["steeldrums", "brass"],
        comp_focus: SKANK,
        comp_work: SKANK,
        arps: PICKING,
        arp: false,
        bass_focus: B_HOLD,
        bass_work: B_REGGAE,
        grooves: G_ONEDROP,
        focus_groove: F_HAT,
        tension_groove: T_LATIN,
        tension_lead: "brass",
        tension_ost: "pulse",
        lift: "pad",
        fx: Fx {
            keys: &["highpass 300 delay 0.2", "highpass 250"],
            pad: &["highpass 220"],
            lead: &["delay 0.3", "reverb 0.4"],
            bass: &["lowpass 900"],
            hat: NOFX,
        },
        near: &["latin", "hiphop", "electronic"],
    },
    Family {
        name: "world",
        tempo: (90, 126),
        swing: None,
        reverb: 0.35,
        harmony: H_FLAMENCO,
        keys: &["guitar", "harp"],
        pads: &["strings", "oohs"],
        leads_focus: &["violin", "flute", "clarinet"],
        leads_work: &["violin", "flute", "accordion"],
        basses: &["upright", "fbass"],
        kit: Some("Room"),
        sting: &["harp", "celesta"],
        comp_focus: SUSTAIN,
        comp_work: RASGUEADO,
        arps: PICKING,
        arp: false,
        bass_focus: B_SLOW,
        bass_work: B_ROOTFIFTH,
        grooves: G_PALMAS,
        focus_groove: F_TOMS,
        tension_groove: T_LATIN,
        tension_lead: "violin",
        tension_ost: "celli",
        lift: "strings",
        fx: Fx { keys: NOFX, pad: &["highpass 200 reverb 0.5"], lead: &["reverb 0.45"], bass: NOFX, hat: NOFX },
        near: &["latin", "classical"],
    },
];

const SQUARE_FX: Fx = Fx { keys: &["snes 0.4"], pad: NOFX, lead: &["snes 0.6"], bass: &["crush 0.2"], hat: NOFX };
const DUB_FX: Fx = Fx {
    keys: &["highpass 300 delay 0.55", "highpass 280 delay 0.5 reverb 0.6"],
    pad: &["highpass 220 delay 0.4"],
    lead: &["delay 0.6 reverb 0.6"],
    bass: &["lowpass 700"],
    hat: &["delay 0.4"],
};
const SHOEGAZE_FX: Fx = Fx {
    keys: &["highpass 120 lowpass 5000 reverb 0.8 delay 0.3"],
    pad: &["reverb 0.8"],
    lead: &["drive 0.3 reverb 0.8 delay 0.35"],
    bass: &["drive 0.2 lowpass 2000"],
    hat: NOFX,
};
const LOFI_FX: Fx = Fx {
    keys: &["lowpass 3200 crush 0.08", "lowpass 2600", "crush 0.12 lowpass 3600"],
    pad: &["highpass 220"],
    lead: &["delay 0.2", "lowpass 5000 delay 0.25", "reverb 0.45"],
    bass: &["lowpass 1100"],
    hat: &["highpass 6500 crush 0.1"],
};
const HYPER_FX: Fx = Fx {
    keys: &["crush 0.25 drive 0.3", "drive 0.4 highpass 200"],
    pad: &["crush 0.15"],
    lead: &["crush 0.2 delay 0.25", "drive 0.3 delay 0.2"],
    bass: &["drive 0.5"],
    hat: &["crush 0.3"],
};
const AMBIENT_FX: Fx = Fx {
    keys: &["delay 0.3"],
    pad: &["highpass 180 reverb 0.7"],
    lead: &["delay 0.4 reverb 0.7", "highpass 400 delay 0.45"],
    bass: NOFX,
    hat: NOFX,
};
const GARAGE_FX: Fx = Fx {
    keys: &["crush 0.15 highpass 120", "drive 0.3 crush 0.1"],
    pad: &["crush 0.1"],
    lead: &["drive 0.4 crush 0.1"],
    bass: &["drive 0.3 lowpass 2200"],
    hat: &["crush 0.15"],
};

// Groove sets picked from the families' (named, so older compilers keep them static).
const POP_HALFTIME_HOUSE: &[Groove] = &[G_POP[1], G_HALFTIME[1], G_HOUSE[0]];
const JAZZ_THIRD: &[Groove] = &[G_JAZZ[2]];
const STOMP_FOLK: &[Groove] = &[G_STOMP[0], G_FOLK[0]];
const FOLK_FIRST: &[Groove] = &[G_FOLK[0]];
const ORCH_FIRST: &[Groove] = &[G_ORCH[0]];

/// Every genre, family by family, neighbours next to each other.
pub static GENRES: &[Genre] = &[
    // ---- rock ----
    Genre {
        name: "classic rock",
        family: "rock",
        words: &["rock", "rock and roll", "rock n roll", "guitar", "guitars"],
        near: &["blues", "hard rock"],
        ..G
    },
    Genre {
        name: "hard rock",
        family: "rock",
        words: &["hard rock"],
        tempo: Some((112, 150)),
        energy: (0.6, 1.0),
        keys: Some(&["dgtr", "overdrive"]),
        harmony: Some(H_DARKROCK),
        near: &["heavy metal"],
        ..G
    },
    Genre {
        name: "garage rock",
        family: "rock",
        words: &["garage"],
        tempo: Some((130, 165)),
        energy: (0.5, 1.0),
        keys: Some(&["overdrive", "organ"]),
        fx: Some(GARAGE_FX),
        reverb: Some(0.15),
        near: &["punk"],
        ..G
    },
    Genre {
        name: "punk",
        family: "rock",
        words: &["punk rock", "pop punk", "hardcore"],
        tempo: Some((165, 195)),
        energy: (0.75, 1.0),
        grooves: Some(G_PUNK),
        keys: Some(&["dgtr", "overdrive"]),
        heavy: true,
        near: &["ska"],
        ..G
    },
    Genre {
        name: "post-punk",
        family: "rock",
        words: &["post punk", "new wave", "goth"],
        tempo: Some((130, 160)),
        harmony: Some(H_DARKROCK),
        keys: Some(&["cleangtr", "polysynth"]),
        basses: Some(&["pickbass"]),
        grooves: Some(G_DRIVING),
        comp_work: Some(POP_COMP),
        fx: Some(Fx { keys: &["delay 0.35 reverb 0.5", "highpass 200 delay 0.3"], lead: &["delay 0.35 reverb 0.5"], ..ROCK_FX }),
        near: &["synth-pop"],
        ..G
    },
    Genre {
        name: "indie rock",
        family: "rock",
        words: &["indie"],
        tempo: Some((112, 140)),
        keys: Some(&["cleangtr", "rockgtr"]),
        grooves: Some(G_DANCEROCK),
        comp_work: Some(POP_COMP),
        leads: Some(&["glock", "leadsaw", "vibes"]),
        near: &["indie folk"],
        ..G
    },
    Genre {
        name: "alternative rock",
        family: "rock",
        words: &["alternative", "alt rock", "alt-rock"],
        tempo: Some((100, 135)),
        harmony: Some(H_DARKROCK),
        keys: Some(&["rockgtr", "dgtr", "cleangtr"]),
        near: &["grunge"],
        ..G
    },
    Genre {
        name: "grunge",
        family: "rock",
        words: &["grunge"],
        tempo: Some((90, 120)),
        harmony: Some(H_DARKROCK),
        energy: (0.5, 1.0),
        keys: Some(&["dgtr", "overdrive"]),
        fx: Some(Fx { keys: &["drive 0.75 highpass 80 lowpass 5000"], ..ROCK_FX }),
        near: &["nu metal"],
        ..G
    },
    Genre {
        name: "shoegaze",
        family: "rock",
        words: &["shoegaze", "noise pop"],
        tempo: Some((90, 120)),
        energy: (0.3, 0.8),
        reverb: Some(0.55),
        keys: Some(&["rockgtr"]),
        pads: Some(&["supersaw", "glasspad"]),
        leads: Some(&["leadsaw", "glassbell"]),
        grooves: Some(G_WASH),
        fx: Some(SHOEGAZE_FX),
        near: &["dream pop"],
        ..G
    },
    Genre {
        name: "psychedelic rock",
        family: "rock",
        words: &["psychedelic", "psych", "acid rock"],
        tempo: Some((96, 124)),
        harmony: Some(&[h(Mode::Mixolydian, MIXO, false, true), h(Mode::Dorian, DORIAN, false, false)]),
        keys: Some(&["organ", "rockgtr"]),
        leads: Some(&["sitar", "leadsaw", "flute"]),
        reverb: Some(0.4),
        fx: Some(Fx { keys: &["delay 0.35", "drive 0.3 delay 0.3"], lead: &["delay 0.4 reverb 0.5"], ..ROCK_FX }),
        near: &["filmi"],
        ..G
    },
    Genre {
        name: "progressive rock",
        family: "rock",
        words: &["prog", "prog rock", "progressive"],
        tempo: Some((96, 140)),
        harmony: Some(&[h(Mode::Dorian, DORIAN, true, false), h(Mode::Major, JAZZ, true, true)]),
        keys: Some(&["organ", "rockgtr", "piano"]),
        leads: Some(&["leadsaw", "flute", "organ"]),
        grooves: Some(G_PROG),
        near: &["fusion"],
        ..G
    },
    // ---- metal ----
    Genre { name: "heavy metal", family: "metal", words: &["metal", "heavy"], heavy: true, near: &["hard rock"], ..G },
    Genre {
        name: "power metal",
        family: "metal",
        words: &["power metal", "symphonic metal"],
        tempo: Some((150, 180)),
        harmony: Some(H_EPIC_METAL),
        pads: Some(&["choir", "strings"]),
        heavy: true,
        near: &["film score", "opera"],
        ..G
    },
    Genre {
        name: "thrash metal",
        family: "metal",
        words: &["thrash"],
        tempo: Some((170, 200)),
        energy: (0.8, 1.0),
        grooves: Some(G_THRASH),
        heavy: true,
        ..G
    },
    Genre {
        name: "death metal",
        family: "metal",
        words: &["death metal"],
        tempo: Some((160, 200)),
        energy: (0.85, 1.0),
        harmony: Some(&[h(Mode::Phrygian, PHRYGIAN, false, false)]),
        grooves: Some(G_BLAST),
        heavy: true,
        ..G
    },
    Genre {
        name: "black metal",
        family: "metal",
        words: &["black metal"],
        tempo: Some((160, 200)),
        energy: (0.8, 1.0),
        harmony: Some(&[h(Mode::Minor, MINOR_DARK, false, false)]),
        pads: Some(&["supersaw", "choir"]),
        grooves: Some(G_BLAST),
        reverb: Some(0.45),
        heavy: true,
        near: &["shoegaze"],
        ..G
    },
    Genre {
        name: "doom metal",
        family: "metal",
        words: &["doom", "sludge", "stoner"],
        tempo: Some((60, 80)),
        energy: (0.5, 0.9),
        harmony: Some(H_DARK),
        comp_work: Some(HALF),
        grooves: Some(G_DOOM),
        bass_work: Some(B_HALFTIME),
        fx: Some(Fx { keys: &["drive 0.8 highpass 70 lowpass 4000"], ..ROCK_FX }),
        ..G
    },
    Genre {
        name: "nu metal",
        family: "metal",
        words: &["nu metal", "nu-metal"],
        tempo: Some((90, 110)),
        keys: Some(&["muted", "dgtr"]),
        grooves: Some(G_NU),
        comp_work: Some(POWER_DRIVE),
        near: &["grunge", "trap"],
        ..G
    },
    Genre {
        name: "metalcore",
        family: "metal",
        words: &["metalcore", "deathcore", "djent"],
        tempo: Some((130, 160)),
        grooves: Some(G_BREAKDOWN),
        heavy: true,
        near: &["punk"],
        ..G
    },
    // ---- pop ----
    Genre { name: "pop", family: "pop", words: &["pop", "pop music", "radio"], near: &["indie rock"], ..G },
    Genre {
        name: "bubblegum pop",
        family: "pop",
        words: &["bubblegum", "cute", "happy"],
        tempo: Some((118, 140)),
        energy: (0.5, 0.9),
        harmony: Some(&[h(Mode::Major, POP_BRIGHT, false, true)]),
        leads: Some(&["glock", "glassbell", "musicbox"]),
        ..G
    },
    Genre {
        name: "j-pop",
        family: "pop",
        words: &["jpop", "j pop", "anime"],
        tempo: Some((128, 152)),
        harmony: Some(H_ROYAL),
        keys: Some(&["piano", "cleangtr"]),
        pads: Some(&["strings"]),
        near: &["chiptune"],
        ..G
    },
    Genre {
        name: "k-pop",
        family: "pop",
        words: &["kpop", "k pop"],
        tempo: Some((110, 130)),
        energy: (0.5, 1.0),
        kit: Some(Some("TR-808")),
        basses: Some(&["boom808", "synthbass"]),
        grooves: Some(POP_HALFTIME_HOUSE),
        near: &["trap"],
        ..G
    },
    Genre {
        name: "electropop",
        family: "pop",
        words: &["electro pop", "electro-pop", "dance pop", "edm pop"],
        tempo: Some((118, 128)),
        kit: Some(Some("Electronic")),
        keys: Some(&["supersaw", "synthpluck"]),
        grooves: Some(G_HOUSE),
        near: &["house"],
        ..G
    },
    Genre {
        name: "synth-pop",
        family: "pop",
        words: &["synthpop", "synth pop", "80s pop", "80s"],
        tempo: Some((108, 128)),
        kit: Some(Some("Electronic")),
        keys: Some(&["polysynth", "synthpluck"]),
        pads: Some(&["analogpad", "polysynth"]),
        basses: Some(&["moogbass", "synthbass"]),
        grooves: Some(G_SYNTHWAVE),
        near: &["synthwave", "post-punk"],
        ..G
    },
    Genre {
        name: "dream pop",
        family: "pop",
        words: &["dreampop", "dreamy"],
        tempo: Some((78, 100)),
        energy: (0.1, 0.6),
        reverb: Some(0.6),
        keys: Some(&["rockgtr", "glasspad", "rhodes"]),
        pads: Some(&["glasspad", "analogpad"]),
        leads: Some(&["glassbell", "celesta", "oohs"]),
        grooves: Some(G_WASH),
        fx: Some(SHOEGAZE_FX),
        near: &["shoegaze", "ambient"],
        ..G
    },
    Genre {
        name: "hyperpop",
        family: "pop",
        words: &["hyper pop", "glitchcore"],
        tempo: Some((150, 175)),
        energy: (0.7, 1.0),
        kit: Some(Some("TR-808")),
        keys: Some(&["supersaw", "synthpluck"]),
        leads: Some(&["glassbell", "leadsaw", "square"]),
        basses: Some(&["boom808"]),
        grooves: Some(G_HYPER),
        fx: Some(HYPER_FX),
        near: &["idm"],
        ..G
    },
    // ---- hip-hop & r&b ----
    Genre {
        name: "lo-fi hip-hop",
        family: "hiphop",
        words: &["lofi", "lo-fi", "lo fi", "chill", "chillhop", "study", "beats to study"],
        tempo: Some((70, 88)),
        swing: Some(0.58),
        kit: Some(Some("Room")),
        harmony: Some(H_POP7),
        basses: Some(&["fbass", "upright", "subbass"]),
        leads: Some(&["kalimba", "vibes", "flute", "celesta", "glassbell"]),
        pads: Some(&["warmpad", "strings", "glasspad", "analogpad"]),
        grooves: Some(G_LOFI),
        bass_work: Some(B_POP),
        fx: Some(LOFI_FX),
        near: &["neo-soul", "downtempo"],
        ..G
    },
    Genre {
        name: "boom bap",
        family: "hiphop",
        words: &["hip-hop", "hip hop", "hiphop", "rap", "boom-bap", "90s hip hop"],
        tempo: Some((84, 96)),
        swing: Some(0.58),
        kit: Some(Some("Room")),
        keys: Some(&["piano", "rhodes", "vibes"]),
        basses: Some(&["upright", "fbass"]),
        bass_work: Some(B_POP),
        near: &["cool jazz"],
        ..G
    },
    Genre {
        name: "g-funk",
        family: "hiphop",
        words: &["gfunk", "west coast"],
        tempo: Some((88, 100)),
        swing: Some(0.54),
        harmony: Some(H_FUNK),
        keys: Some(&["rhodes", "polysynth"]),
        leads: Some(&["whistle", "leadsaw"]),
        basses: Some(&["moogbass"]),
        grooves: Some(G_GFUNK),
        bass_work: Some(B_FUNK),
        near: &["funk"],
        ..G
    },
    Genre {
        name: "trap",
        family: "hiphop",
        words: &["trap", "808s"],
        tempo: Some((130, 150)),
        swing: Some(0.5),
        harmony: Some(H_DARK),
        keys: Some(&["synthpluck", "piano", "glassbell"]),
        basses: Some(&["boom808"]),
        grooves: Some(G_TRAP),
        focus_groove: Some(F_HAT),
        near: &["k-pop", "dubstep"],
        ..G
    },
    Genre {
        name: "drill",
        family: "hiphop",
        words: &["uk drill", "drill"],
        tempo: Some((138, 146)),
        swing: Some(0.5),
        harmony: Some(H_DARK),
        keys: Some(&["piano", "strings"]),
        leads: Some(&["glassbell", "choir", "violin"]),
        basses: Some(&["boom808"]),
        grooves: Some(G_DRILL),
        ..G
    },
    Genre {
        name: "grime",
        family: "hiphop",
        words: &["grime"],
        tempo: Some((138, 142)),
        swing: Some(0.5),
        harmony: Some(H_DARK),
        keys: Some(&["square", "stab"]),
        leads: Some(&["square", "leadsaw"]),
        basses: Some(&["subbass", "wobble"]),
        kit: Some(Some("Electronic")),
        grooves: Some(G_GRIME),
        near: &["uk garage"],
        ..G
    },
    Genre {
        name: "r&b",
        family: "hiphop",
        words: &["rnb", "r and b", "rhythm and blues", "slow jam"],
        tempo: Some((66, 90)),
        swing: Some(0.54),
        harmony: Some(H_POP7),
        keys: Some(&["rhodes", "piano", "fmep"]),
        leads: Some(&["glassbell", "oohs", "vibes"]),
        grooves: Some(G_RNB),
        near: &["soul"],
        ..G
    },
    Genre {
        name: "neo-soul",
        family: "hiphop",
        words: &["neo soul", "neosoul"],
        tempo: Some((74, 94)),
        swing: Some(0.6),
        kit: Some(Some("Room")),
        harmony: Some(&[h(Mode::Dorian, DORIAN, true, false), h(Mode::Major, JAZZ, true, true)]),
        keys: Some(&["rhodes"]),
        basses: Some(&["fretless", "fbass"]),
        leads: Some(&["vibes", "flute", "tenorsax"]),
        grooves: Some(G_LOFI),
        bass_work: Some(B_POP),
        near: &["soul", "cool jazz"],
        ..G
    },
    // ---- electronic ----
    Genre {
        name: "house",
        family: "electronic",
        words: &["house music", "edm", "dance", "club"],
        tempo: Some((120, 126)),
        keys: Some(&["organ", "piano", "stab"]),
        harmony: Some(H_POP7),
        near: &["disco", "electropop"],
        ..G
    },
    Genre {
        name: "deep house",
        family: "electronic",
        words: &["deep house"],
        tempo: Some((116, 124)),
        keys: Some(&["rhodes", "stab"]),
        basses: Some(&["subbass", "moogbass"]),
        leads: Some(&["glassbell", "oohs"]),
        near: &["neo-soul"],
        ..G
    },
    Genre {
        name: "uk garage",
        family: "electronic",
        words: &["2-step", "2 step", "two step", "speed garage"],
        tempo: Some((130, 136)),
        swing: Some(0.57),
        keys: Some(&["organ", "rhodes", "stab"]),
        grooves: Some(G_2STEP),
        bass_work: Some(B_808),
        near: &["grime"],
        ..G
    },
    Genre {
        name: "techno",
        family: "electronic",
        words: &["techno", "minimal", "warehouse"],
        tempo: Some((126, 136)),
        harmony: Some(H_DARK),
        keys: Some(&["pulse", "stab"]),
        basses: Some(&["acid", "subbass"]),
        leads: Some(&["glassbell", "leadsaw"]),
        grooves: Some(G_TECHNO),
        ..G
    },
    Genre {
        name: "trance",
        family: "electronic",
        words: &["trance", "uplifting"],
        tempo: Some((134, 140)),
        harmony: Some(&[h(Mode::Minor, MINOR_ROCK, false, true), h(Mode::Minor, MINOR_DARK, false, false)]),
        keys: Some(&["synthpluck", "supersaw"]),
        pads: Some(&["supersaw"]),
        arp: Some(true),
        arps: Some(UPWARD),
        grooves: Some(G_HOUSE),
        near: &["hardstyle", "film score"],
        ..G
    },
    Genre {
        name: "hardstyle",
        family: "electronic",
        words: &["hardstyle", "hardcore techno", "gabber"],
        tempo: Some((148, 155)),
        energy: (0.75, 1.0),
        harmony: Some(H_EPIC_METAL),
        keys: Some(&["supersaw", "hoover"]),
        leads: Some(&["hoover", "leadsaw"]),
        grooves: Some(G_HARDSTYLE),
        fx: Some(Fx { keys: &["drive 0.3"], bass: &["drive 0.5"], ..ELECTRONIC_FX }),
        near: &["metalcore"],
        ..G
    },
    Genre {
        name: "drum and bass",
        family: "electronic",
        words: &["dnb", "d&b", "drum & bass", "drum n bass", "jungle", "liquid"],
        tempo: Some((170, 176)),
        basses: Some(&["reese", "subbass"]),
        keys: Some(&["rhodes", "glasspad", "stab"]),
        grooves: Some(G_DNB),
        bass_work: Some(B_HALFTIME),
        ..G
    },
    Genre {
        name: "dubstep",
        family: "electronic",
        words: &["dubstep", "brostep", "riddim"],
        tempo: Some((138, 142)),
        harmony: Some(H_DARK),
        basses: Some(&["wobble"]),
        grooves: Some(G_DUBSTEP),
        bass_work: Some(B_808),
        near: &["trap"],
        ..G
    },
    Genre {
        name: "breakbeat",
        family: "electronic",
        words: &["breakbeat", "breaks", "big beat"],
        tempo: Some((126, 140)),
        grooves: Some(G_BREAKS),
        keys: Some(&["stab", "organ"]),
        ..G
    },
    Genre {
        name: "electro",
        family: "electronic",
        words: &["electro", "electro funk", "robot"],
        tempo: Some((110, 126)),
        kit: Some(Some("TR-808")),
        keys: Some(&["stab", "polysynth"]),
        basses: Some(&["moogbass", "acid"]),
        grooves: Some(G_ELECTRO),
        bass_work: Some(B_FUNK),
        ..G
    },
    Genre {
        name: "synthwave",
        family: "electronic",
        words: &["synthwave", "outrun", "retrowave", "synth", "wave"],
        tempo: Some((90, 118)),
        harmony: Some(H_POP),
        keys: Some(&["synthpluck", "supersaw"]),
        basses: Some(&["moogbass", "subbass"]),
        grooves: Some(G_SYNTHWAVE),
        bass_work: Some(B_POP),
        near: &["synth-pop"],
        ..G
    },
    Genre {
        name: "chiptune",
        family: "electronic",
        words: &["chiptune", "8-bit", "8 bit", "chip", "nes", "retro game", "arcade", "video game", "game"],
        tempo: Some((112, 140)),
        harmony: Some(H_POP),
        keys: Some(&["square"]),
        pads: Some(&["warmpad"]),
        leads: Some(&["square"]),
        basses: Some(&["synthbass"]),
        arp: Some(true),
        arps: Some(ARPS),
        grooves: Some(G_CHIP),
        bass_work: Some(B_OCTAVES),
        fx: Some(SQUARE_FX),
        near: &["j-pop"],
        ..G
    },
    Genre {
        name: "idm",
        family: "electronic",
        words: &["intelligent dance", "glitch", "braindance"],
        tempo: Some((100, 130)),
        harmony: Some(H_AMBIENT),
        keys: Some(&["glassbell", "synthpluck", "marimba"]),
        basses: Some(&["subbass"]),
        grooves: Some(G_IDM),
        fx: Some(Fx { keys: &["crush 0.2 delay 0.3", "delay 0.3"], ..ELECTRONIC_FX }),
        near: &["hyperpop", "minimalism"],
        ..G
    },
    Genre {
        name: "downtempo",
        family: "electronic",
        words: &["downtempo", "trip hop", "trip-hop", "chillout", "lounge"],
        tempo: Some((84, 100)),
        swing: Some(0.54),
        harmony: Some(H_DARK7),
        keys: Some(&["rhodes", "glasspad"]),
        basses: Some(&["subbass", "fbass"]),
        leads: Some(&["flute", "glassbell", "vibes"]),
        grooves: Some(G_DOWNTEMPO),
        bass_work: Some(B_POP),
        near: &["lo-fi hip-hop", "dub"],
        ..G
    },
    Genre {
        name: "ambient",
        family: "electronic",
        words: &["ambient", "calm", "space", "drone", "sleep", "meditation", "relaxing"],
        tempo: Some((60, 74)),
        energy: (0.0, 0.45),
        harmony: Some(H_AMBIENT),
        reverb: Some(0.55),
        kit: Some(None),
        keys: Some(&["harp", "rhodes", "piano"]),
        pads: Some(&["warmpad", "choir", "strings", "analogpad", "glasspad"]),
        leads: Some(&["celesta", "musicbox", "glock", "kalimba", "glassbell"]),
        basses: Some(&["fbass", "subbass"]),
        bass_work: Some(&[&[(6, 'r'), (2, 'f')]]),
        fx: Some(AMBIENT_FX),
        near: &["minimalism", "dream pop"],
        ..G
    },
    // ---- jazz & blues ----
    Genre {
        name: "cool jazz",
        family: "jazz",
        words: &["jazz", "jazzy", "west coast jazz"],
        tempo: Some((100, 130)),
        kit: Some(Some("Brush")),
        near: &["bossa nova", "neo-soul"],
        ..G
    },
    Genre {
        name: "swing",
        family: "jazz",
        words: &["swing", "big band", "jazz standard"],
        tempo: Some((130, 170)),
        swing: Some(0.66),
        pads: Some(&["brass", "horns"]),
        leads: Some(&["trumpet", "altosax", "clarinet"]),
        near: &["ska"],
        ..G
    },
    Genre {
        name: "bebop",
        family: "jazz",
        words: &["bebop", "bop", "hard bop"],
        tempo: Some((170, 220)),
        energy: (0.6, 1.0),
        keys: Some(&["piano"]),
        leads: Some(&["altosax", "trumpet", "tenorsax"]),
        grooves: Some(JAZZ_THIRD),
        ..G
    },
    Genre {
        name: "free jazz",
        family: "jazz",
        words: &["avant-garde", "avant garde"],
        tempo: Some((90, 160)),
        grooves: Some(G_FREE),
        comp_work: Some(&[&[-3, 1, -1, 1, -2], &[1, -2, 1, -1, 2, -1], &[-1, 1, 1, -3, 2]]),
        harmony: Some(&[h(Mode::Phrygian, PHRYGIAN, true, false), h(Mode::Lydian, LYDIAN, true, true)]),
        leads: Some(&["tenorsax", "altosax", "clarinet"]),
        ..G
    },
    Genre {
        name: "fusion",
        family: "jazz",
        words: &["jazz fusion", "jazz rock", "jazz-funk"],
        tempo: Some((100, 132)),
        swing: Some(0.5),
        kit: Some(Some("Standard")),
        keys: Some(&["rhodes", "polysynth", "cleangtr"]),
        basses: Some(&["fretless", "slapbass"]),
        leads: Some(&["leadsaw", "sopsax", "rhodes"]),
        grooves: Some(G_FUSION),
        bass_work: Some(B_FUNK),
        comp_work: Some(FUNK_COMP),
        near: &["progressive rock", "funk"],
        ..G
    },
    Genre {
        name: "smooth jazz",
        family: "jazz",
        words: &["smooth", "elevator", "quiet storm"],
        tempo: Some((84, 100)),
        swing: Some(0.5),
        kit: Some(Some("Standard")),
        keys: Some(&["rhodes", "fmep", "piano"]),
        basses: Some(&["fbass", "fretless"]),
        leads: Some(&["sopsax", "altosax", "flute"]),
        grooves: Some(G_SMOOTH),
        bass_work: Some(B_POP),
        near: &["r&b"],
        ..G
    },
    Genre {
        name: "blues",
        family: "jazz",
        words: &["blues", "chicago blues", "electric blues", "shuffle", "boogie"],
        tempo: Some((80, 120)),
        swing: Some(0.5),
        harmony: Some(H_BLUES),
        kit: Some(Some("Standard")),
        keys: Some(&["organ", "piano", "cleangtr"]),
        leads: Some(&["harmonica", "overdrive", "tenorsax"]),
        basses: Some(&["fbass"]),
        grooves: Some(G_SHUFFLE),
        focus_groove: Some(F_TRIPLET),
        bass_work: Some(B_BOOGIE),
        near: &["classic rock", "soul"],
        ..G
    },
    Genre {
        name: "delta blues",
        family: "jazz",
        words: &["delta", "acoustic blues", "country blues", "slide guitar"],
        tempo: Some((70, 96)),
        swing: Some(0.5),
        harmony: Some(H_BLUES),
        kit: Some(Some("Room")),
        keys: Some(&["steelgtr", "guitar"]),
        pads: Some(&["oohs"]),
        leads: Some(&["harmonica", "slidegtr"]),
        basses: Some(&["upright"]),
        arp: Some(true),
        arps: Some(PICKING),
        grooves: Some(G_STOMP),
        focus_groove: Some(F_NONE),
        bass_work: Some(B_BOOGIE),
        near: &["americana"],
        ..G
    },
    // ---- soul, funk & gospel ----
    Genre { name: "soul", family: "soul", words: &["soul", "southern soul", "classic soul"], near: &["r&b", "neo-soul"], ..G },
    Genre {
        name: "motown",
        family: "soul",
        words: &["motown", "northern soul", "sixties"],
        tempo: Some((116, 132)),
        harmony: Some(H_POP),
        grooves: Some(G_MOTOWN),
        keys: Some(&["piano", "cleangtr"]),
        leads: Some(&["vibes", "tenorsax", "brass"]),
        ..G
    },
    Genre {
        name: "doo-wop",
        family: "soul",
        words: &["doo wop", "doowop", "fifties", "50s"],
        tempo: Some((66, 86)),
        harmony: Some(H_DOOWOP),
        keys: Some(&["piano"]),
        pads: Some(&["oohs"]),
        leads: Some(&["tenorsax", "oohs"]),
        basses: Some(&["upright"]),
        arp: Some(true),
        arps: Some(&[&[1, 2, 3, 2, 1, 2, 3, 2]]),
        grooves: Some(G_DOOWOP),
        focus_groove: Some(F_TRIPLET),
        bass_work: Some(&[&[(2, 'r'), (2, 't'), (2, 'f'), (2, 'o')]]),
        near: &["gospel"],
        ..G
    },
    Genre {
        name: "gospel",
        family: "soul",
        words: &["gospel", "church", "choir", "spiritual"],
        tempo: Some((70, 100)),
        harmony: Some(H_GOSPEL),
        keys: Some(&["churchorgan", "organ", "piano"]),
        pads: Some(&["choir", "oohs"]),
        leads: Some(&["choir", "organ"]),
        grooves: Some(G_GOSPEL),
        focus_groove: Some(F_TRIPLET),
        near: &["qawwali"],
        ..G
    },
    Genre {
        name: "funk",
        family: "soul",
        words: &["funk", "funky"],
        tempo: Some((96, 116)),
        harmony: Some(H_FUNK),
        keys: Some(&["clavinet", "funkgtr"]),
        basses: Some(&["slapbass", "fbass"]),
        leads: Some(&["brass", "trumpet", "tenorsax"]),
        comp_work: Some(FUNK_COMP),
        grooves: Some(G_FUNK),
        bass_work: Some(B_FUNK),
        near: &["g-funk", "fusion"],
        ..G
    },
    Genre {
        name: "disco",
        family: "soul",
        words: &["disco", "nu disco", "seventies", "70s"],
        tempo: Some((114, 126)),
        harmony: Some(H_POP7),
        keys: Some(&["funkgtr", "piano", "rhodes"]),
        pads: Some(&["strings", "brass"]),
        leads: Some(&["strings", "brass", "glassbell"]),
        basses: Some(&["fbass", "synthbass"]),
        comp_work: Some(STABS),
        grooves: Some(G_DISCO),
        bass_work: Some(B_OCTAVES),
        near: &["house"],
        ..G
    },
    // ---- country & folk ----
    Genre {
        name: "country",
        family: "country",
        words: &["country", "honky tonk", "nashville", "western"],
        keys: Some(&["steelgtr", "honkytonk"]),
        grooves: Some(G_TRAIN),
        near: &["classic rock"],
        ..G
    },
    Genre {
        name: "outlaw country",
        family: "country",
        words: &["outlaw"],
        tempo: Some((92, 120)),
        harmony: Some(&[h(Mode::Mixolydian, MIXO, false, true), h(Mode::Minor, MINOR_ROCK, false, false)]),
        keys: Some(&["cleangtr", "overdrive", "steelgtr"]),
        leads: Some(&["harmonica", "slidegtr", "fiddle"]),
        grooves: Some(G_TRAIN),
        ..G
    },
    Genre {
        name: "bluegrass",
        family: "country",
        words: &["bluegrass", "banjo", "hoedown"],
        tempo: Some((130, 165)),
        energy: (0.5, 1.0),
        keys: Some(&["banjo", "steelgtr"]),
        leads: Some(&["fiddle", "mandolin", "banjo"]),
        basses: Some(&["upright"]),
        arp: Some(true),
        arps: Some(PICKING),
        grooves: Some(G_BLUEGRASS),
        focus_groove: Some(F_NONE),
        near: &["celtic"],
        ..G
    },
    Genre {
        name: "americana",
        family: "country",
        words: &["americana", "roots", "alt-country", "alt country"],
        tempo: Some((84, 110)),
        keys: Some(&["steelgtr", "organ", "piano"]),
        leads: Some(&["harmonica", "slidegtr", "mandolin"]),
        near: &["delta blues", "indie folk"],
        ..G
    },
    Genre {
        name: "folk",
        family: "country",
        words: &["folk", "acoustic", "campfire", "traditional"],
        tempo: Some((80, 104)),
        keys: Some(&["guitar", "steelgtr", "harp"]),
        leads: Some(&["flute", "recorder", "clarinet", "oboe"]),
        arp: Some(true),
        grooves: Some(G_FOLK),
        ..G
    },
    Genre {
        name: "indie folk",
        family: "country",
        words: &["indie folk", "folk pop", "stomp"],
        tempo: Some((92, 116)),
        keys: Some(&["steelgtr", "banjo", "ukulele"]),
        leads: Some(&["glock", "oohs", "whistle"]),
        pads: Some(&["oohs", "strings"]),
        grooves: Some(STOMP_FOLK),
        near: &["indie rock"],
        ..G
    },
    Genre {
        name: "singer-songwriter",
        family: "country",
        words: &["singer songwriter", "songwriter", "ballad", "piano ballad"],
        tempo: Some((68, 92)),
        energy: (0.0, 0.6),
        keys: Some(&["piano", "steelgtr"]),
        leads: Some(&["oohs", "cello", "flute"]),
        grooves: Some(FOLK_FIRST),
        near: &["romantic"],
        ..G
    },
    Genre {
        name: "celtic",
        family: "country",
        words: &["celtic", "irish", "scottish", "reel", "jig"],
        tempo: Some((100, 132)),
        harmony: Some(H_CELTIC),
        keys: Some(&["harp", "guitar", "dulcimer"]),
        leads: Some(&["whistle", "fiddle", "recorder", "bagpipe"]),
        basses: Some(&["upright", "celli"]),
        arp: Some(true),
        grooves: Some(G_CELTIC),
        focus_groove: Some(F_NONE),
        near: &["bluegrass", "baroque"],
        ..G
    },
    // ---- classical ----
    Genre {
        name: "baroque",
        family: "classical",
        words: &["baroque", "bach", "harpsichord", "fugue"],
        tempo: Some((88, 120)),
        harmony: Some(H_BAROQUE),
        keys: Some(&["harpsichord"]),
        leads: Some(&["violin", "recorder", "oboe"]),
        basses: Some(&["celli"]),
        arps: Some(UPWARD),
        bass_work: Some(&[
            &[(1, 'r'), (1, 'o'), (1, 'f'), (1, 'o'), (1, 'r'), (1, 'o'), (1, 'f'), (1, 'o')],
            &[(2, 'r'), (2, 'w'), (2, 'f'), (2, 'a')],
        ]),
        near: &["celtic"],
        ..G
    },
    Genre {
        name: "classical",
        family: "classical",
        words: &["classical", "classical music", "mozart", "sonata", "chamber"],
        tempo: Some((96, 126)),
        keys: Some(&["piano"]),
        ..G
    },
    Genre {
        name: "romantic",
        family: "classical",
        words: &["romantic", "chopin", "nocturne", "lush"],
        tempo: Some((60, 84)),
        energy: (0.1, 0.7),
        keys: Some(&["piano"]),
        leads: Some(&["cello", "violin", "horns", "clarinet"]),
        arps: Some(UPWARD),
        near: &["singer-songwriter"],
        ..G
    },
    Genre {
        name: "opera",
        family: "classical",
        words: &["opera", "aria", "operatic"],
        tempo: Some((66, 92)),
        keys: Some(&["piano", "harp"]),
        pads: Some(&["strings", "choir"]),
        leads: Some(&["choir", "violin"]),
        kit: Some(Some("Orchestra Kit")),
        grooves: Some(ORCH_FIRST),
        near: &["power metal"],
        ..G
    },
    Genre {
        name: "film score",
        family: "classical",
        words: &["orchestral", "orchestra", "film", "score", "soundtrack", "epic", "cinematic", "trailer", "fantasy"],
        tempo: Some((72, 100)),
        kit: Some(Some("Orchestra Kit")),
        keys: Some(&["harp", "piano"]),
        leads: Some(&["flute", "oboe", "clarinet", "horns"]),
        grooves: Some(ORCH_FIRST),
        focus_groove: Some(F_NONE),
        near: &["trance", "power metal"],
        ..G
    },
    Genre {
        name: "minimalism",
        family: "classical",
        words: &["minimalist", "minimal classical"],
        tempo: Some((104, 132)),
        harmony: Some(H_MINIMAL),
        keys: Some(&["marimba", "piano", "vibes"]),
        pads: Some(&["strings", "oohs"]),
        leads: Some(&["flute", "clarinet", "glock"]),
        arps: Some(PICKING),
        near: &["ambient", "idm"],
        ..G
    },
    Genre {
        name: "contemporary classical",
        family: "classical",
        words: &["contemporary", "modern classical", "neoclassical", "neo-classical"],
        tempo: Some((60, 84)),
        energy: (0.0, 0.6),
        harmony: Some(&[h(Mode::Lydian, LYDIAN, true, true), h(Mode::Minor, MINOR_DARK, true, false)]),
        keys: Some(&["piano", "celesta"]),
        leads: Some(&["cello", "violin", "celesta"]),
        pads: Some(&["strings"]),
        near: &["ambient"],
        ..G
    },
    // ---- latin ----
    Genre {
        name: "salsa",
        family: "latin",
        words: &["salsa", "mambo", "son cubano", "latin", "afro-cuban"],
        tempo: Some((170, 195)),
        keys: Some(&["piano"]),
        arp: Some(true),
        leads: Some(&["trumpet", "brass", "trombone"]),
        ..G
    },
    Genre {
        name: "bossa nova",
        family: "latin",
        words: &["bossa", "bossa nova", "brazilian jazz"],
        tempo: Some((120, 144)),
        harmony: Some(&[h(Mode::Major, JAZZ, true, true), h(Mode::Dorian, DORIAN, true, false)]),
        keys: Some(&["guitar"]),
        arp: Some(false),
        leads: Some(&["flute", "tenorsax", "vibes"]),
        basses: Some(&["upright"]),
        pads: Some(&["strings"]),
        comp_work: Some(BOSSA),
        grooves: Some(G_BOSSA),
        focus_groove: Some(F_RIM),
        bass_work: Some(&[&[(3, 'r'), (1, 'f'), (3, 'f'), (1, 'r')], &[(4, 'r'), (4, 'f')]]),
        near: &["cool jazz", "samba"],
        ..G
    },
    Genre {
        name: "samba",
        family: "latin",
        words: &["samba", "carnival", "batucada", "brazilian"],
        tempo: Some((96, 108)),
        harmony: Some(&[h(Mode::Major, POP_BRIGHT, true, true), h(Mode::Minor, MINOR_V, true, false)]),
        keys: Some(&["ukulele", "guitar"]),
        leads: Some(&["flute", "trumpet", "whistle"]),
        comp_work: Some(FUNK_COMP),
        grooves: Some(G_SAMBA),
        bass_work: Some(&[&[(3, 'r'), (1, 'f'), (3, 'r'), (1, 'f')]]),
        ..G
    },
    Genre {
        name: "tango",
        family: "latin",
        words: &["tango", "milonga", "argentine"],
        tempo: Some((112, 128)),
        harmony: Some(&[hv(Mode::Minor, MINOR_V, false, false)]),
        keys: Some(&["bandoneon", "piano"]),
        leads: Some(&["violin", "bandoneon"]),
        basses: Some(&["contrabass", "upright"]),
        comp_work: Some(TANGO),
        grooves: Some(G_TANGO),
        focus_groove: Some(F_NONE),
        kit: Some(Some("Orchestra Kit")),
        bass_work: Some(&[&[(2, 'r'), (2, 'r'), (2, 'f'), (2, 'r')], &[(3, 'r'), (3, 'f'), (2, 'a')]]),
        near: &["flamenco", "fado"],
        ..G
    },
    Genre {
        name: "bachata",
        family: "latin",
        words: &["bachata", "requinto"],
        tempo: Some((120, 136)),
        harmony: Some(&[hv(Mode::Minor, MINOR_V, false, false), h(Mode::Major, POP_BRIGHT, false, true)]),
        keys: Some(&["guitar", "steelgtr"]),
        arp: Some(true),
        arps: Some(PICKING),
        leads: Some(&["guitar", "violin"]),
        basses: Some(&["fbass"]),
        grooves: Some(G_BACHATA),
        bass_work: Some(&[&[(3, 'r'), (1, 'f'), (2, 'r'), (2, 'f')]]),
        ..G
    },
    Genre {
        name: "merengue",
        family: "latin",
        words: &["merengue", "perico ripiao"],
        tempo: Some((128, 156)),
        energy: (0.5, 1.0),
        harmony: Some(&[h(Mode::Major, VAMP_MAJOR, false, true), hv(Mode::Minor, MINOR_V, false, false)]),
        keys: Some(&["accordion", "piano"]),
        leads: Some(&["accordion", "altosax", "trumpet"]),
        grooves: Some(G_MERENGUE),
        comp_work: Some(UPSTROKE),
        bass_work: Some(&[&[(1, 'r'), (1, '_'), (1, 'f'), (1, '_'), (1, 'r'), (1, '_'), (1, 'f'), (1, 'a')]]),
        ..G
    },
    Genre {
        name: "cumbia",
        family: "latin",
        words: &["cumbia", "vallenato"],
        tempo: Some((84, 100)),
        harmony: Some(&[h(Mode::Major, VAMP_MAJOR, false, true), h(Mode::Minor, VAMP_MINOR, false, false)]),
        keys: Some(&["accordion", "guitar"]),
        leads: Some(&["accordion", "flute", "panflute"]),
        grooves: Some(G_CUMBIA),
        comp_work: Some(UPSTROKE),
        bass_work: Some(&[&[(2, 'r'), (2, 'f'), (2, 'r'), (2, 'f')]]),
        near: &["reggaeton"],
        ..G
    },
    Genre {
        name: "reggaeton",
        family: "latin",
        words: &["reggaeton", "dembow", "latin trap", "perreo"],
        tempo: Some((88, 98)),
        harmony: Some(&[h(Mode::Minor, VAMP_MINOR, false, false), h(Mode::Minor, MINOR_ROCK, false, true)]),
        kit: Some(Some("TR-808")),
        keys: Some(&["synthpluck", "guitar", "piano"]),
        leads: Some(&["glassbell", "leadsaw", "steeldrums"]),
        basses: Some(&["boom808"]),
        grooves: Some(G_DEMBOW),
        comp_work: Some(STABS),
        bass_work: Some(&[&[(3, 'r'), (3, 'r'), (2, 'r')], &[(3, 'r'), (3, 'f'), (2, 'r')]]),
        near: &["dancehall", "trap"],
        ..G
    },
    // ---- caribbean & african ----
    Genre { name: "reggae", family: "caribbean", words: &["reggae", "roots reggae", "one drop", "jamaican"], ..G },
    Genre {
        name: "dub",
        family: "caribbean",
        words: &["dub", "dub reggae"],
        tempo: Some((66, 80)),
        reverb: Some(0.5),
        energy: (0.2, 0.7),
        fx: Some(DUB_FX),
        basses: Some(&["subbass", "fbass"]),
        near: &["downtempo", "techno"],
        ..G
    },
    Genre {
        name: "ska",
        family: "caribbean",
        words: &["ska", "two tone", "2 tone", "rocksteady"],
        tempo: Some((140, 175)),
        swing: Some(0.5),
        energy: (0.5, 1.0),
        comp_work: Some(UPSTROKE),
        keys: Some(&["cleangtr", "organ", "piano"]),
        leads: Some(&["trumpet", "trombone", "altosax"]),
        grooves: Some(G_SKA),
        bass_work: Some(B_WALK),
        near: &["punk", "swing"],
        ..G
    },
    Genre {
        name: "dancehall",
        family: "caribbean",
        words: &["dancehall", "ragga", "riddim dancehall"],
        tempo: Some((90, 104)),
        swing: Some(0.5),
        kit: Some(Some("TR-808")),
        harmony: Some(&[h(Mode::Minor, VAMP_MINOR, false, false), h(Mode::Major, VAMP_MAJOR, false, true)]),
        keys: Some(&["synthpluck", "stab", "organ"]),
        basses: Some(&["boom808", "subbass"]),
        leads: Some(&["steeldrums", "leadsaw", "glassbell"]),
        grooves: Some(G_DEMBOW),
        comp_work: Some(STABS),
        bass_work: Some(B_808),
        near: &["reggaeton", "afrobeats"],
        ..G
    },
    Genre {
        name: "afrobeats",
        family: "caribbean",
        words: &["afrobeats", "afrobeat", "afro", "afropop", "afro pop", "naija"],
        tempo: Some((100, 116)),
        swing: Some(0.54),
        harmony: Some(&[h(Mode::Major, POP_BRIGHT, true, true), h(Mode::Dorian, DORIAN, true, false)]),
        kit: Some(Some("Standard")),
        keys: Some(&["cleangtr", "rhodes", "synthpluck"]),
        leads: Some(&["glassbell", "flute", "kalimba", "marimba"]),
        basses: Some(&["subbass", "fbass"]),
        arp: Some(true),
        arps: Some(PICKING),
        grooves: Some(G_AFRO),
        bass_work: Some(B_808),
        near: &["dancehall", "amapiano"],
        ..G
    },
    Genre {
        name: "highlife",
        family: "caribbean",
        words: &["highlife", "palm wine", "palmwine", "west african"],
        tempo: Some((116, 136)),
        swing: Some(0.5),
        harmony: Some(&[h(Mode::Major, VAMP_MAJOR, false, true), h(Mode::Major, POP_BRIGHT, false, true)]),
        keys: Some(&["cleangtr", "steelgtr"]),
        arp: Some(true),
        arps: Some(PICKING),
        leads: Some(&["trumpet", "cleangtr", "brass"]),
        grooves: Some(G_HIGHLIFE),
        focus_groove: Some(F_TRIPLET),
        bass_work: Some(&[&[(2, 'r'), (1, 'f'), (1, 'o'), (2, 'r'), (2, 'f')]]),
        near: &["afrobeats"],
        ..G
    },
    Genre {
        name: "amapiano",
        family: "caribbean",
        words: &["amapiano", "log drum", "south african"],
        tempo: Some((108, 116)),
        swing: Some(0.55),
        harmony: Some(&[h(Mode::Dorian, DORIAN, true, false), h(Mode::Major, JAZZ, true, true)]),
        kit: Some(Some("Electronic")),
        keys: Some(&["piano", "rhodes"]),
        pads: Some(&["warmpad", "glasspad"]),
        leads: Some(&["glassbell", "flute", "oohs"]),
        basses: Some(&["logdrum"]),
        comp_work: Some(JAZZ_COMP),
        grooves: Some(G_AMAPIANO),
        bass_work: Some(&[&[(3, 'r'), (1, '_'), (2, 'r'), (1, 'o'), (1, '_')], &[(1, '_'), (2, 'r'), (1, 'r'), (2, '_'), (2, 'f')]]),
        near: &["deep house"],
        ..G
    },
    // ---- the rest of the world ----
    Genre {
        name: "flamenco",
        family: "world",
        words: &["flamenco", "rumba flamenca", "spanish guitar", "andalusian"],
        tempo: Some((100, 132)),
        keys: Some(&["guitar"]),
        leads: Some(&["guitar", "violin"]),
        pads: Some(&["oohs", "strings"]),
        near: &["tango", "fado"],
        ..G
    },
    Genre {
        name: "fado",
        family: "world",
        words: &["fado", "portuguese", "saudade"],
        tempo: Some((60, 80)),
        energy: (0.0, 0.6),
        harmony: Some(&[hv(Mode::Minor, MINOR_V, false, false), h(Mode::Major, CLASSICAL, false, true)]),
        keys: Some(&["mandolin", "guitar"]),
        arp: Some(true),
        leads: Some(&["clarinet", "violin", "accordion"]),
        basses: Some(&["upright"]),
        kit: Some(None),
        near: &["tango", "romantic"],
        ..G
    },
    Genre {
        name: "filmi",
        family: "world",
        words: &["bollywood", "filmi", "indian film", "indian"],
        tempo: Some((92, 120)),
        harmony: Some(&[hv(Mode::Minor, MINOR_V, false, false), h(Mode::Major, POP_BRIGHT, false, true)]),
        keys: Some(&["sitar", "harp", "strings"]),
        pads: Some(&["strings"]),
        leads: Some(&["shenai", "sitar", "flute", "violin"]),
        grooves: Some(G_TABLA),
        comp_work: Some(POP_COMP),
        bass_work: Some(B_POP),
        near: &["psychedelic rock"],
        ..G
    },
    Genre {
        name: "qawwali",
        family: "world",
        words: &["qawwali", "sufi", "devotional"],
        tempo: Some((90, 130)),
        harmony: Some(&[h(Mode::Phrygian, PHRYGIAN, false, false), hv(Mode::Minor, MINOR_V, false, false)]),
        keys: Some(&["harmonium"]),
        pads: Some(&["oohs", "choir"]),
        leads: Some(&["harmonium", "shenai"]),
        basses: Some(&["upright"]),
        grooves: Some(G_QAWWALI),
        comp_work: Some(STRUM),
        near: &["gospel"],
        ..G
    },
];

pub fn family(name: &str) -> &'static Family {
    FAMILIES.iter().find(|f| f.name == name).unwrap_or(&FAMILIES[0])
}

pub fn genre(name: &str) -> Option<&'static Genre> {
    GENRES.iter().find(|g| g.name == name)
}

/// The genres between `from` and `to` on the shortest way through [`neighbours`], without the two.
pub fn path(from: &Genre, to: &Genre) -> Vec<&'static Genre> {
    path_by(from, to, |_| 0.0)
}

/// The genres between `from` and `to` on the cheapest way through [`neighbours`], without the
/// two: each genre on the way costs 1 and what `misfit` says of it, so a way a step or two longer
/// is taken when it goes by genres that fit better (a tempo between the two ends, say).
pub fn path_by(from: &Genre, to: &Genre, misfit: impl Fn(&Genre) -> f64) -> Vec<&'static Genre> {
    let index = |g: &Genre| GENRES.iter().position(|o| o.name == g.name);
    let (Some(a), Some(b)) = (index(from), index(to)) else {
        return Vec::new();
    };
    // Dijkstra over a hundred genres: a plain scan for the nearest is quick enough.
    let mut cost = vec![f64::INFINITY; GENRES.len()];
    let mut came: Vec<Option<usize>> = vec![None; GENRES.len()];
    let mut done = vec![false; GENRES.len()];
    cost[a] = 0.0;
    came[a] = Some(a);
    let nearest = |done: &[bool], cost: &[f64]| {
        (0..GENRES.len()).filter(|&i| !done[i] && cost[i].is_finite()).min_by(|&x, &y| cost[x].total_cmp(&cost[y]))
    };
    while let Some(i) = nearest(&done, &cost) {
        if i == b {
            break;
        }
        done[i] = true;
        for n in neighbours(&GENRES[i]) {
            if let Some(j) = index(n) {
                // Reaching the end costs nothing more: only the genres on the way are weighed.
                let step = if j == b { 0.0 } else { 1.0 + misfit(&GENRES[j]).max(0.0) };
                if !done[j] && cost[i] + step < cost[j] {
                    cost[j] = cost[i] + step;
                    came[j] = Some(i);
                }
            }
        }
    }
    if came[b].is_none() {
        return Vec::new();
    }
    let mut way = Vec::new();
    let mut i = b;
    while let Some(p) = came[i] {
        if p == i {
            break;
        }
        if i != b {
            way.push(&GENRES[i]);
        }
        i = p;
    }
    way.reverse();
    way
}

/// The genres next to `g`: its family's neighbours in the list, and its `near` ones.
pub fn neighbours(g: &Genre) -> Vec<&'static Genre> {
    let same: Vec<&'static Genre> = GENRES.iter().filter(|o| o.family == g.family).collect();
    let i = same.iter().position(|o| o.name == g.name).unwrap_or(0);
    let mut out: Vec<&'static Genre> = Vec::new();
    if i > 0 {
        out.push(same[i - 1]);
    }
    if i + 1 < same.len() {
        out.push(same[i + 1]);
    }
    out.extend(g.near.iter().filter_map(|n| genre(n)));
    out
}
