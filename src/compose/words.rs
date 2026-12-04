//! From a listener's words to the genres of a song: "bossa nova", "thrash metal for coding",
//! or a mix, "bossa nova verses with a rock chorus".
//!
//! A mood song has three moods, and the words for a song's parts map onto them: verses (and
//! an intro) are focus, the chorus (a hook, a drop) is work, the bridge (a breakdown, a solo,
//! the climax) is tension. Genres named without a part fill the moods in order; a mood nobody
//! named takes its neighbour's genre.

use super::genres::{Genre, GENRES};

/// The genre of each mood.
#[derive(Debug, Clone, Copy)]
pub struct Mix {
    pub focus: &'static Genre,
    pub work: &'static Genre,
    pub tension: &'static Genre,
}

impl Mix {
    pub fn single(g: &'static Genre) -> Mix {
        Mix { focus: g, work: g, tension: g }
    }

    pub fn is_single(&self) -> bool {
        self.focus.name == self.work.name && self.work.name == self.tension.name
    }

    /// In words that read back as the same mix: "bossa nova verses with a classic rock chorus".
    pub fn name(&self) -> String {
        let (f, w, t) = (self.focus.name, self.work.name, self.tension.name);
        if self.is_single() {
            f.to_string()
        } else if f == w {
            format!("{} with a {} bridge", f, t)
        } else if w == t {
            format!("{} verses with a {} chorus", f, w)
        } else {
            format!("{} verses, {} chorus, {} bridge", f, w, t)
        }
    }
}

/// Words that point at a genre only when no genre is named outright: "chill jazz" is jazz.
const WEAK: &[&str] = &[
    "chill",
    "study",
    "beats to study",
    "calm",
    "space",
    "drone",
    "sleep",
    "meditation",
    "relaxing",
    "epic",
    "cinematic",
    "trailer",
    "fantasy",
    "soundtrack",
    "score",
    "film",
    "happy",
    "cute",
    "dreamy",
    "lush",
    "game",
    "video game",
    "arcade",
    "retro game",
    "chip",
    "guitar",
    "guitars",
    "heavy",
    "synth",
    "wave",
    "dance",
    "club",
    "radio",
    "acoustic",
    "traditional",
    "campfire",
    "church",
    "choir",
    "funky",
    "western",
    "seventies",
    "sixties",
    "fifties",
    "70s",
    "80s",
    "50s",
    "stomp",
    "banjo",
    "harpsichord",
    "jazzy",
    "contemporary",
    "romantic",
    "minimal",
    "ballad",
    "groove",
    "robot",
    "uplifting",
    "spiritual",
    "devotional",
    "indian",
    "brazilian",
    "portuguese",
    "irish",
    "scottish",
    "jamaican",
    "west african",
    "south african",
    "argentine",
    "edm",
    "electronic",
    "electronica",
];

const FOCUS: &[&str] = &["verse", "verses", "intro", "intros", "opening", "start", "beginning", "focus", "calm part", "quiet part"];
const WORK: &[&str] = &["chorus", "choruses", "hook", "hooks", "drop", "drops", "refrain", "refrains", "work"];
const TENSION: &[&str] = &["bridge", "bridges", "breakdown", "breakdowns", "middle", "middle eight", "solo", "solos", "climax", "tension"];
const SEPARATORS: &[&str] = &[",", ";", ".", " with ", " and ", " then ", " but ", " plus ", " while ", " / ", " into "];

/// Lower case, `-` and other punctuation as spaces (`&` kept, for r&b), padded with a space.
fn normal(text: &str) -> String {
    let mut out = String::from(" ");
    for c in text.to_lowercase().chars() {
        if c.is_alphanumeric() || c == '&' {
            out.push(c);
        } else if c == ',' || c == ';' || c == '.' || c == '/' {
            out.push(' ');
            out.push(c);
            out.push(' ');
        } else {
            out.push(' ');
        }
    }
    out.push(' ');
    // One space between words.
    let mut squashed = String::with_capacity(out.len());
    for c in out.chars() {
        if !(c == ' ' && squashed.ends_with(' ')) {
            squashed.push(c);
        }
    }
    squashed
}

/// A genre named in the words: where, and whether only by a weak word.
#[derive(Debug, Clone, Copy)]
pub struct Mention {
    pub start: usize,
    pub end: usize,
    pub genre: &'static Genre,
    pub weak: bool,
}

/// Every genre the words name, in order, longest names first where they overlap ("death metal"
/// over "metal"). Weak words count only when nothing stronger is named.
pub fn mentions(text: &str) -> Vec<Mention> {
    let t = normal(text);
    let mut found: Vec<Mention> = Vec::new();
    for g in GENRES {
        for w in std::iter::once(&g.name).chain(g.words.iter()) {
            let w = normal(w);
            let w = w.trim();
            if w.is_empty() {
                continue;
            }
            for plural in [format!(" {} ", w), format!(" {}s ", w)] {
                let mut from = 0;
                while let Some(i) = t[from..].find(&plural) {
                    let start = from + i + 1;
                    found.push(Mention { start, end: start + plural.len() - 2, genre: g, weak: WEAK.contains(&w) });
                    from = start;
                }
            }
        }
    }
    found.sort_by_key(|m| (m.start, std::cmp::Reverse(m.end), m.weak));
    let mut kept: Vec<Mention> = Vec::new();
    for m in found {
        if kept.last().is_none_or(|k| m.start >= k.end) {
            kept.push(m);
        }
    }
    if kept.iter().any(|m| !m.weak) {
        kept.retain(|m| !m.weak);
    }
    kept
}

/// The genres a song in these words has, mood by mood; None if the words name no genre.
pub fn read(text: &str) -> Option<Mix> {
    let t = normal(text);
    let found = mentions(text);
    if found.is_empty() {
        return None;
    }
    // Clause edges: separators outside the genres' own names ("drum and bass").
    let inside = |i: usize| found.iter().any(|m| i >= m.start && i < m.end);
    let mut edges: Vec<usize> = vec![0, t.len()];
    for sep in SEPARATORS {
        let mut from = 0;
        while let Some(i) = t[from..].find(sep) {
            let at = from + i;
            if !inside(at + 1) {
                edges.push(at);
                edges.push(at + sep.len());
            }
            from = at + 1;
        }
    }
    edges.sort_unstable();
    let clause = |pos: usize| {
        let start = edges.iter().copied().filter(|e| *e <= pos).max().unwrap_or(0);
        let end = edges.iter().copied().filter(|e| *e > pos).min().unwrap_or(t.len());
        (start, end)
    };
    // Each part word goes to the genre named nearest it in its clause.
    let mut roles: [Option<&'static Genre>; 3] = [None, None, None];
    let mut placed: Vec<&str> = Vec::new();
    for (role, words) in [FOCUS, WORK, TENSION].iter().enumerate() {
        for w in *words {
            let needle = format!(" {} ", w);
            let mut from = 0;
            while let Some(i) = t[from..].find(&needle) {
                let at = from + i + 1;
                from = at;
                if inside(at) {
                    continue;
                }
                let (cs, ce) = clause(at);
                let nearest =
                    found
                        .iter()
                        .filter(|m| m.start >= cs && m.end <= ce)
                        .min_by_key(|m| if m.end <= at { at - m.end } else { m.start - at });
                if let Some(m) = nearest {
                    if roles[role].is_none() {
                        roles[role] = Some(m.genre);
                        placed.push(m.genre.name);
                    }
                }
            }
        }
    }
    // Genres named without a part fill the moods left, in order.
    let mut rest: Vec<&'static Genre> = Vec::new();
    for m in &found {
        if !placed.contains(&m.genre.name) && !rest.iter().any(|g| g.name == m.genre.name) {
            rest.push(m.genre);
        }
    }
    let mut rest = rest.into_iter();
    for slot in roles.iter_mut() {
        if slot.is_none() {
            *slot = rest.next();
        }
    }
    let first = found[0].genre;
    let focus = roles[0].or(roles[1]).or(roles[2]).unwrap_or(first);
    let work = roles[1].unwrap_or(focus);
    let tension = roles[2].unwrap_or(work);
    Some(Mix { focus, work, tension })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mix(words: &str) -> (String, String, String) {
        let m = read(words).unwrap_or_else(|| panic!("no genre in {:?}", words));
        (m.focus.name.into(), m.work.name.into(), m.tension.name.into())
    }

    #[test]
    fn words_name_genres_most_specific_first() {
        for (words, genre) in [
            ("bossa nova", "bossa nova"),
            ("thrash metal", "thrash metal"),
            ("death metal please", "death metal"),
            ("metal music while we bang code out", "heavy metal"),
            ("would like some rock music", "classic rock"),
            ("lo-fi hip-hop", "lo-fi hip-hop"),
            ("lo fi and chill", "lo-fi hip-hop"),
            ("lofi", "lo-fi hip-hop"),
            ("indie folk", "indie folk"),
            ("deep house", "deep house"),
            ("Drum & Bass", "drum and bass"),
            ("drum and bass", "drum and bass"),
            ("film score", "film score"),
            ("orchestral", "film score"),
            ("dream pop", "dream pop"),
            ("K-Pop", "k-pop"),
            ("r&b", "r&b"),
            ("rhythm and blues", "r&b"),
            ("uk garage", "uk garage"),
            ("garage", "garage rock"),
            ("post-punk", "post-punk"),
            ("pop punk", "punk"),
            ("chill jazz", "cool jazz"),
            ("start a jazz song", "cool jazz"),
            ("something calm", "ambient"),
            ("8-bit", "chiptune"),
            ("neo-soul", "neo-soul"),
            ("amapiano", "amapiano"),
            ("delta blues", "delta blues"),
            ("singer-songwriter", "singer-songwriter"),
        ] {
            let (f, w, t) = mix(words);
            assert_eq!((f.as_str(), w.as_str(), t.as_str()), (genre, genre, genre), "{}", words);
        }
        assert!(read("something for the afternoon").is_none());
    }

    #[test]
    fn a_mix_puts_each_genre_in_its_part() {
        assert_eq!(mix("bossa nova verses with a rock chorus"), ("bossa nova".into(), "classic rock".into(), "classic rock".into()));
        assert_eq!(mix("a rock chorus and bossa nova verses"), ("bossa nova".into(), "classic rock".into(), "classic rock".into()));
        assert_eq!(mix("jazz with a metal bridge"), ("cool jazz".into(), "cool jazz".into(), "heavy metal".into()));
        assert_eq!(mix("reggae and dubstep"), ("reggae".into(), "dubstep".into(), "dubstep".into()));
        assert_eq!(mix("folk, techno, opera"), ("folk".into(), "techno".into(), "opera".into()));
        assert_eq!(mix("drum and bass with a tango bridge"), ("drum and bass".into(), "drum and bass".into(), "tango".into()));
        assert_eq!(mix("salsa verses, a k-pop chorus and a death metal breakdown"), ("salsa".into(), "k-pop".into(), "death metal".into()));
        // A mix's name reads back as the same mix.
        for words in ["bossa nova verses with a rock chorus", "jazz with a metal bridge", "folk, techno, opera", "fado"] {
            let m = read(words).unwrap();
            let again = read(&m.name()).unwrap();
            assert_eq!(
                (m.focus.name, m.work.name, m.tension.name),
                (again.focus.name, again.work.name, again.tension.name),
                "{} -> {}",
                words,
                m.name()
            );
        }
    }

    #[test]
    fn every_genre_is_found_by_its_own_name() {
        for g in GENRES {
            let m = read(g.name).unwrap_or_else(|| panic!("{}", g.name));
            assert!(m.is_single() && m.focus.name == g.name, "{} reads as {}", g.name, m.name());
        }
    }
}
