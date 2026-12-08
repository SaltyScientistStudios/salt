//! Rules: the game reports what happens, and the song decides what the music does.
//!
//! ```text
//! param danger
//! event hit
//! event boss_killed
//! counter phase 1
//! cue drop
//! group calm = day, day_b
//!
//! choose at bar
//!   combat  if danger at least 0.6 held 1 bar
//!   pick day, day_b
//! end
//!
//! on hit at most once per beat: stinger pick thud_a, thud_b at beat
//! on boss_killed: go victory at beat then outro
//! when phase at least 3: stinger roar at bar, intensity 2 over 2 bars
//! on bar 9 in buildup: cue drop
//! every 8 bars in calm if chance 0.25: stinger bird at bar
//! ```
//!
//! Everything here is written outside sections. [`parse`] reads the statements from the
//! song's text, [`link`] checks them against the song (its sections and parameters) and
//! gives a [`RuleSet`], and an [`Engine`] runs a rule set as a player plays the song.
//!
//! The engine is a pure function of the song and the stamped inputs it is given. A player
//! feeds it one step at a time, in clock order: a game input, or a musical moment (a
//! section starting, a bar line, a beat, a `held` or `within` time running out). An input
//! stamped at a moment's time comes first. A step:
//!
//! 1. the input or moment itself (`on` rules for an event, `on enter`/`on leave`, `on bar`,
//!    `every`), in written order;
//! 2. `when` rules, in rounds: each round tests every condition against the state the round
//!    starts with, fires the ones that turned true, and the rounds repeat until none fires
//!    (each rule fires at most once a step);
//! 3. `choose`.
//!
//! What the rules ask of the music comes back as [`Effect`]s for the player to carry out.

use std::sync::Arc;

/// The words that start a rule statement (outside sections).
pub const STATEMENT_WORDS: [&str; 9] = ["event", "counter", "cue", "group", "choose", "when", "on", "every", "seed"];

pub const MAX_RULES: usize = 256;
pub const MAX_EVENTS: usize = 64;
pub const MAX_COUNTERS: usize = 64;
pub const MAX_CUES: usize = 32;
pub const MAX_GROUPS: usize = 32;
pub const MAX_CHOOSE_LINES: usize = 16;
pub const MAX_PARTS: usize = 8;
pub const MAX_ACTIONS: usize = 16;
/// Sections in one `pick` or group.
pub const MAX_LIST: usize = 64;
pub const MAX_NAME: usize = 32;
/// Counters stay within ± this.
pub const COUNTER_LIMIT: i32 = 1_000_000;
/// Bars or beats in a time, `on bar n` and `every n`.
pub const MAX_BARS: f64 = 1024.0;
/// Seconds in a time.
pub const MAX_SECONDS: f64 = 600.0;
/// A fade lasts at most this long.
pub const MAX_FADE_SECONDS: f64 = 30.0;

/// A problem with a line: (line, message, suggestion).
pub type Problem = (usize, String, Option<String>);

// ---- what the statements say ------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unit {
    Bars,
    Beats,
    Seconds,
}

/// A span of time: `2 bars`, `1 beat`, `1.5 s` (a bare number is seconds).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Time {
    pub amount: f64,
    pub unit: Unit,
}

impl Time {
    fn describe(&self) -> String {
        let n = trim_number(self.amount);
        match self.unit {
            Unit::Bars => format!("{} bar{}", n, if self.amount == 1.0 { "" } else { "s" }),
            Unit::Beats => format!("{} beat{}", n, if self.amount == 1.0 { "" } else { "s" }),
            Unit::Seconds => format!("{} s", n),
        }
    }
}

/// When a switch, stinger or stop happens: `at now`, `at beat`, `at bar` (on a bar line,
/// this one if the music is on it) or `at end` (of the section playing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    Now,
    Beat,
    Bar,
    End,
}

impl At {
    pub fn name(self) -> &'static str {
        match self {
            At::Now => "now",
            At::Beat => "beat",
            At::Bar => "bar",
            At::End => "end",
        }
    }

    fn parse(word: &str) -> Option<At> {
        [At::Now, At::Beat, At::Bar, At::End].into_iter().find(|a| a.name() == word)
    }
}

/// A name the song uses, and (once linked) its place in the rule set's list of that kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    pub name: String,
    pub index: u16,
}

impl Ref {
    fn new(name: &str) -> Ref {
        Ref { name: name.to_string(), index: u16::MAX }
    }
}

/// A section, or a group of them (`in calm`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub name: Ref,
    pub group: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmp {
    Above,
    Below,
    AtLeast,
    AtMost,
    Is,
}

impl Cmp {
    fn name(self) -> &'static str {
        match self {
            Cmp::Above => "above",
            Cmp::Below => "below",
            Cmp::AtLeast => "at least",
            Cmp::AtMost => "at most",
            Cmp::Is => "is",
        }
    }

    fn test(self, value: f64, against: f64) -> bool {
        match self {
            Cmp::Above => value > against,
            Cmp::Below => value < against,
            Cmp::AtLeast => value >= against,
            Cmp::AtMost => value <= against,
            Cmp::Is => value == against,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// `danger above 0.5`, `phase at least 3`: a parameter or a counter (until linked).
    Compare {
        name: Ref,
        cmp: Cmp,
        value: f64,
    },
    Param {
        param: Ref,
        cmp: Cmp,
        value: f64,
    },
    Counter {
        counter: Ref,
        cmp: Cmp,
        value: f64,
    },
    /// `in combat`: the section sounding.
    In(Scope),
    Intensity {
        cmp: Cmp,
        value: f64,
    },
    /// `spotted within 8 bars`: the event came in that span. `slot` numbers the window.
    Within {
        event: Ref,
        span: Time,
        slot: u16,
    },
    /// `chance 0.25`
    Chance(f64),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Term {
    pub not: bool,
    pub part: Part,
}

/// Parts joined by `and`, and how long they must have held (`held 1 bar`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Cond {
    pub terms: Vec<Term>,
    pub held: Option<Time>,
}

/// A section, or `pick a, b, c`: one of them at random.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    One(Ref),
    Pick(Vec<Ref>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Go { target: Target, at: At, fade: Option<Time>, then: Option<Target>, restart: bool },
    Then(Target),
    Stinger { target: Target, at: At },
    Intensity { value: f64, over: Option<Time> },
    Stop { at: At, over: Option<Time> },
    Set { counter: Ref, value: i32 },
    Add { counter: Ref, value: i32 },
    Cue(Ref),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Trigger {
    /// `when <condition>`: the condition turns true.
    When,
    /// `on <event>`
    On(Ref),
    /// `on enter <section or group>`
    Enter(Scope),
    /// `on leave <section or group>`
    Leave(Scope),
    /// `on bar <n> in <section or group>`
    Bar { bar: u32, scope: Scope },
    /// `every <n> bars|beats [in <section or group>]`
    Every { n: u32, beats: bool, scope: Option<Scope> },
}

/// `at most once per beat`, `... per bar`, `... per 4 bars`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Beat,
    Bars(u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub trigger: Trigger,
    /// For `when`, the condition that turns true; for the others, the `if`.
    pub cond: Cond,
    pub limit: Option<Limit>,
    pub actions: Vec<Action>,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChooseLine {
    pub target: Target,
    pub cond: Cond,
    pub line: u32,
}

/// The state the music is in: the first line that holds wins.
#[derive(Debug, Clone, PartialEq)]
pub struct Choose {
    pub at: At,
    pub fade: Option<Time>,
    pub lines: Vec<ChooseLine>,
    pub line: u32,
}

/// The statements of a song, as written (names not checked yet).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parsed {
    pub events: Vec<(String, u32)>,
    pub counters: Vec<(String, i32, u32)>,
    pub cues: Vec<(String, u32)>,
    pub groups: Vec<(String, Vec<String>, u32)>,
    pub seed: Option<u32>,
    pub choose: Option<Choose>,
    pub rules: Vec<Rule>,
}

impl Parsed {
    pub fn is_empty(&self) -> bool {
        *self == Parsed::default()
    }
}

// ---- reading the text -------------------------------------------------------------

fn strip_comment(line: &str) -> &str {
    match line.find("//") {
        Some(i) => &line[..i],
        None => line,
    }
}

fn first_word(line: &str) -> &str {
    strip_comment(line).split_whitespace().next().unwrap_or("")
}

/// Whether a line (outside sections) starts a rule statement.
pub fn starts_statement(line: &str) -> bool {
    STATEMENT_WORDS.contains(&first_word(line))
}

/// The last line (0-based) of the statement starting on line `start`: the same line, or
/// the `end` closing a block (`choose`, or a rule with its actions on the lines below).
pub fn statement_end(lines: &[&str], start: usize) -> usize {
    let text = strip_comment(lines[start]).trim();
    let block = match first_word(text) {
        "choose" => true,
        "when" | "on" | "every" => text.find(':').is_none_or(|i| text[i + 1..].trim().is_empty()),
        _ => false,
    };
    if !block {
        return start;
    }
    (start + 1..lines.len()).find(|&i| strip_comment(lines[i]).trim() == "end").unwrap_or(lines.len().saturating_sub(1))
}

/// The statements' lines (0-based, first and last) in `source`, outside sections. The
/// compiler's parser finds the same ones and leaves them to [`parse`].
pub fn statement_ranges(source: &str) -> Vec<(usize, usize)> {
    let lines: Vec<&str> = source.lines().collect();
    let mut ranges = Vec::new();
    let mut in_section = false;
    let mut in_brief = false;
    let mut i = 0;
    while i < lines.len() {
        let word = first_word(lines[i]);
        match word {
            "brief" if !in_section => in_brief = true,
            "end_brief" => in_brief = false,
            "section" if !in_brief => in_section = true,
            "end_section" | "end" if in_section => in_section = false,
            _ if !in_section && !in_brief && starts_statement(lines[i]) => {
                let end = statement_end(&lines, i);
                ranges.push((i, end));
                i = end;
            }
            _ => {}
        }
        i += 1;
    }
    ranges
}

#[derive(Debug, Clone, Copy)]
struct Tok<'a> {
    text: &'a str,
}

/// One line's words, `:`, `,` and `=` apart.
fn words(line: &str) -> Vec<Tok<'_>> {
    let text = strip_comment(line);
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        let punct = matches!(c, ':' | ',' | '=');
        if c.is_whitespace() || punct {
            if let Some(s) = start.take() {
                out.push(Tok { text: &text[s..i] });
            }
            if punct {
                out.push(Tok { text: &text[i..i + 1] });
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        out.push(Tok { text: &text[s..] });
    }
    out
}

const ACTION_WORDS: [&str; 8] = ["go", "then", "stinger", "intensity", "stop", "set", "add", "cue"];

struct Words<'a> {
    toks: Vec<Tok<'a>>,
    i: usize,
    line: usize,
}

type Parse<T> = Result<T, Problem>;

impl<'a> Words<'a> {
    fn new(text: &'a str, line: usize) -> Words<'a> {
        Words { toks: words(text), i: 0, line }
    }

    fn peek(&self) -> Option<&'a str> {
        self.toks.get(self.i).map(|t| t.text)
    }

    fn peek_at(&self, ahead: usize) -> Option<&'a str> {
        self.toks.get(self.i + ahead).map(|t| t.text)
    }

    fn next(&mut self) -> Option<&'a str> {
        let t = self.peek();
        if t.is_some() {
            self.i += 1;
        }
        t
    }

    fn eat(&mut self, word: &str) -> bool {
        if self.peek() == Some(word) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn done(&self) -> bool {
        self.i >= self.toks.len()
    }

    fn problem<T>(&self, message: impl Into<String>, suggestion: Option<&str>) -> Parse<T> {
        Err((self.line, message.into(), suggestion.map(str::to_string)))
    }

    fn name(&mut self, what: &str, example: &str) -> Parse<String> {
        match self.peek() {
            Some(w) if !matches!(w, ":" | "," | "=") => {
                self.i += 1;
                Ok(w.to_string())
            }
            Some(w) => self.problem(format!("Expected {} before '{}'", what, w), Some(example)),
            None => self.problem(format!("Expected {}", what), Some(example)),
        }
    }

    fn number(&mut self, what: &str, example: &str) -> Parse<f64> {
        match self.peek() {
            Some(w) => match w.parse::<f64>() {
                Ok(v) if v.is_finite() => {
                    self.i += 1;
                    Ok(v)
                }
                _ => self.problem(format!("Expected {}, not '{}'", what, w), Some(example)),
            },
            None => self.problem(format!("Expected {}", what), Some(example)),
        }
    }

    fn whole(&mut self, what: &str, example: &str, range: std::ops::RangeInclusive<f64>) -> Parse<f64> {
        let v = self.number(what, example)?;
        if v.fract() != 0.0 || !range.contains(&v) {
            return self.problem(
                format!("Expected {}: a whole number from {} to {}, not {}", what, range.start(), range.end(), trim_number(v)),
                Some(example),
            );
        }
        Ok(v)
    }

    /// `2 bars`, `1 beat`, `1.5 s`, `3` (seconds).
    fn time(&mut self, example: &str) -> Parse<Time> {
        let amount = self.number("a time, like 2 bars, 1 beat or 1.5 s", example)?;
        let unit = match self.peek() {
            Some("bar" | "bars") => Unit::Bars,
            Some("beat" | "beats") => Unit::Beats,
            Some("s" | "sec" | "second" | "seconds") => Unit::Seconds,
            _ => {
                return check_time(Time { amount, unit: Unit::Seconds }, self.line);
            }
        };
        self.i += 1;
        check_time(Time { amount, unit }, self.line)
    }

    fn at(&mut self) -> Parse<At> {
        let word = self.next().unwrap_or("");
        At::parse(word).map_or_else(|| self.problem(format!("Expected now, beat, bar or end after 'at', not '{}'", word), None), Ok)
    }

    /// `above`, `below`, `is`, `at least`, `at most`.
    fn cmp(&mut self, example: &str) -> Parse<Cmp> {
        let word = self.peek().unwrap_or("");
        let cmp = match word {
            "above" => Cmp::Above,
            "below" => Cmp::Below,
            "is" => Cmp::Is,
            "at" if self.peek_at(1) == Some("least") => Cmp::AtLeast,
            "at" if self.peek_at(1) == Some("most") => Cmp::AtMost,
            _ => {
                return self.problem(
                    if word.is_empty() {
                        "Expected above, below, at least, at most or is".to_string()
                    } else {
                        format!("Expected above, below, at least, at most or is, not '{}'", word)
                    },
                    Some(example),
                )
            }
        };
        self.i += if matches!(cmp, Cmp::AtLeast | Cmp::AtMost) { 2 } else { 1 };
        Ok(cmp)
    }
}

fn check_time(time: Time, line: usize) -> Parse<Time> {
    let (limit, what) = match time.unit {
        Unit::Seconds => (MAX_SECONDS, "seconds"),
        Unit::Bars => (MAX_BARS, "bars"),
        Unit::Beats => (MAX_BARS, "beats"),
    };
    if time.amount < 0.0 || time.amount > limit {
        return Err((line, format!("A time runs from 0 to {} {}, not {}", limit, what, trim_number(time.amount)), None));
    }
    Ok(time)
}

fn trim_number(v: f64) -> String {
    let s = format!("{}", v);
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

const COND_EXAMPLE: &str = "like: danger above 0.5, phase at least 3, in combat, not spotted within 8 bars, chance 0.25";

/// Parts joined by `and`, then `held <time>`; stops before `:`, `at most once` and the end.
fn parse_cond(w: &mut Words) -> Parse<Cond> {
    let mut cond = Cond::default();
    loop {
        let not = w.eat("not");
        let part = match w.peek() {
            Some("in") => {
                w.next();
                Part::In(Scope { name: Ref::new(&w.name("a section or group after 'in'", "in combat")?), group: false })
            }
            Some("intensity") => {
                w.next();
                let cmp = w.cmp("intensity above 1")?;
                Part::Intensity { cmp, value: w.number("an intensity from 0 to 9", "intensity above 1")? }
            }
            Some("chance") => {
                w.next();
                let p = w.number("a chance from 0 to 1", "chance 0.25")?;
                if !(0.0..=1.0).contains(&p) {
                    return w.problem(format!("A chance runs from 0 to 1, not {}", trim_number(p)), Some("chance 0.25"));
                }
                Part::Chance(p)
            }
            Some(":") | None => return w.problem("Expected a condition", Some(COND_EXAMPLE)),
            Some(_) => {
                let name = w.name("a condition", COND_EXAMPLE)?;
                if w.eat("within") {
                    Part::Within { event: Ref::new(&name), span: w.time("spotted within 8 bars")?, slot: 0 }
                } else {
                    let cmp = w.cmp(COND_EXAMPLE)?;
                    Part::Compare { name: Ref::new(&name), cmp, value: w.number("a number", COND_EXAMPLE)? }
                }
            }
        };
        cond.terms.push(Term { not, part });
        if !w.eat("and") {
            break;
        }
    }
    if w.peek() == Some("or") {
        return w.problem("Conditions join with 'and'; for 'or', write two rules (or two lines in choose)", None);
    }
    if w.eat("held") {
        cond.held = Some(w.time("held 1 bar")?);
    }
    Ok(cond)
}

fn parse_target(w: &mut Words, example: &str) -> Parse<Target> {
    if !w.eat("pick") {
        return Ok(Target::One(Ref::new(&w.name("a section", example)?)));
    }
    let mut names = vec![Ref::new(&w.name("the sections to pick from", "pick day, day_b")?)];
    // `pick a, b` runs on while a comma is followed by a name that is not the next action.
    while w.peek() == Some(",") && w.peek_at(1).is_some_and(|n| !ACTION_WORDS.contains(&n) && !matches!(n, ":" | "," | "=")) {
        w.next();
        names.push(Ref::new(w.next().unwrap_or_default()));
    }
    Ok(Target::Pick(names))
}

fn parse_action(w: &mut Words) -> Parse<Action> {
    let word = w.next().unwrap_or("");
    let action = match word {
        "go" => {
            let target = parse_target(w, "go combat at bar")?;
            let (mut at, mut fade, mut then, mut restart) = (At::Bar, None, None, false);
            loop {
                match w.peek() {
                    Some("at") => {
                        w.next();
                        at = w.at()?;
                    }
                    Some("fade") => {
                        w.next();
                        fade = Some(w.time("fade 2 s")?);
                    }
                    Some("then") => {
                        w.next();
                        then = Some(parse_target(w, "go victory then outro")?);
                    }
                    Some("restart") => {
                        w.next();
                        restart = true;
                    }
                    _ => break,
                }
            }
            Action::Go { target, at, fade, then, restart }
        }
        "then" => Action::Then(parse_target(w, "then outro")?),
        "stinger" => {
            let target = parse_target(w, "stinger roar at bar")?;
            let at = if w.eat("at") { w.at()? } else { At::Beat };
            Action::Stinger { target, at }
        }
        "intensity" => {
            let value = w.number("an intensity from 0 to 9", "intensity 2 over 2 bars")?;
            if !(0.0..=9.0).contains(&value) {
                return w.problem(format!("An intensity runs from 0 to 9, not {}", trim_number(value)), None);
            }
            let over = if w.eat("over") { Some(w.time("intensity 2 over 2 bars")?) } else { None };
            Action::Intensity { value, over }
        }
        "stop" => {
            let (mut at, mut over) = (At::Now, None);
            loop {
                if w.eat("at") {
                    at = w.at()?;
                } else if w.eat("over") {
                    over = Some(w.time("stop at end over 2 s")?);
                } else {
                    break;
                }
            }
            Action::Stop { at, over }
        }
        "set" | "add" => {
            let counter = Ref::new(&w.name("a counter", "add phase 1")?);
            let limit = COUNTER_LIMIT as f64;
            let value = w.whole("a whole number", if word == "set" { "set phase 2" } else { "add phase -1" }, -limit..=limit)? as i32;
            if word == "set" {
                Action::Set { counter, value }
            } else {
                Action::Add { counter, value }
            }
        }
        "cue" => Action::Cue(Ref::new(&w.name("the cue's name", "cue drop")?)),
        "" => return w.problem("Expected an action", Some("go, then, stinger, intensity, stop, set, add or cue")),
        other => return w.problem(format!("'{}' is not an action", other), Some("go, then, stinger, intensity, stop, set, add or cue")),
    };
    Ok(action)
}

/// Actions separated by `,`, to the end of the words.
fn parse_actions(w: &mut Words, into: &mut Vec<Action>) -> Result<(), Problem> {
    loop {
        into.push(parse_action(w)?);
        if w.done() {
            return Ok(());
        }
        if !w.eat(",") {
            let word = w.peek().unwrap_or("");
            return w.problem(format!("Unexpected '{}': separate actions with ','", word), None);
        }
    }
}

/// The scope of `on enter`, `on bar n in`, `every n bars in`.
fn scope(w: &mut Words, example: &str) -> Parse<Scope> {
    Ok(Scope { name: Ref::new(&w.name("a section or group", example)?), group: false })
}

fn parse_rule(lines: &[&str], start: usize, end: usize) -> Result<Rule, Vec<Problem>> {
    let mut w = Words::new(lines[start], start + 1);
    let one = |p: Problem| vec![p];
    let kind = w.next().unwrap_or("");
    let mut cond = Cond::default();
    let trigger = match kind {
        "when" => {
            cond = parse_cond(&mut w).map_err(one)?;
            Trigger::When
        }
        "on" => match w.peek() {
            Some("enter") => {
                w.next();
                Trigger::Enter(scope(&mut w, "on enter combat: ...").map_err(one)?)
            }
            Some("leave") => {
                w.next();
                Trigger::Leave(scope(&mut w, "on leave combat: ...").map_err(one)?)
            }
            Some("bar") => {
                w.next();
                let bar = w.whole("the bar", "on bar 9 in buildup: cue drop", 1.0..=MAX_BARS).map_err(one)? as u32;
                if !w.eat("in") {
                    return Err(one((start + 1, "Expected 'in' and a section: on bar 9 in buildup".to_string(), None)));
                }
                Trigger::Bar { bar, scope: scope(&mut w, "on bar 9 in buildup: cue drop").map_err(one)? }
            }
            _ => Trigger::On(Ref::new(&w.name("an event", "on hit: stinger thud").map_err(one)?)),
        },
        _ => {
            let n = w.whole("how often", "every 8 bars in calm: ...", 1.0..=MAX_BARS).map_err(one)? as u32;
            let beats = match w.next() {
                Some("bar" | "bars") => false,
                Some("beat" | "beats") => true,
                other => {
                    let after = other.map(|o| format!(", not '{}'", o)).unwrap_or_default();
                    return Err(one((
                        start + 1,
                        format!("Expected bars or beats after the number{}", after),
                        Some("every 8 bars: ...".into()),
                    )));
                }
            };
            let scope = if w.eat("in") { Some(scope(&mut w, "every 8 bars in calm: ...").map_err(one)?) } else { None };
            Trigger::Every { n, beats, scope }
        }
    };
    // The shared tail: [if <condition>] [at most once per beat|bar|<n> bars].
    if w.eat("if") {
        let more = parse_cond(&mut w).map_err(one)?;
        if more.held.is_some() && kind != "when" {
            return Err(one((start + 1, "'held' is for 'when' rules and 'choose' lines: an event happens at a moment".into(), None)));
        }
        cond.terms.extend(more.terms);
        cond.held = cond.held.or(more.held);
    }
    let mut limit = None;
    if w.peek() == Some("at") && w.peek_at(1) == Some("most") {
        w.next();
        w.next();
        let example = Some("at most once per beat (or per bar, or per 4 bars)");
        if !(w.eat("once") && w.eat("per")) {
            return Err(one((start + 1, "Expected 'once per' after 'at most'".into(), example.map(str::to_string))));
        }
        limit = Some(match w.next() {
            Some("beat") => Limit::Beat,
            Some("bar") => Limit::Bars(1),
            Some(n) => match n.parse::<f64>() {
                Ok(v) if v.fract() == 0.0 && (1.0..=MAX_BARS).contains(&v) && matches!(w.next(), Some("bars" | "bar")) => {
                    Limit::Bars(v as u32)
                }
                _ => return Err(one((start + 1, format!("Expected beat, bar or a number of bars after 'per', not '{}'", n), None))),
            },
            None => return Err(one((start + 1, "Expected beat, bar or a number of bars after 'per'".into(), None))),
        });
    }
    let mut rule = Rule { trigger, cond, limit, actions: Vec::new(), line: (start + 1) as u32 };
    let mut problems = Vec::new();
    if w.eat(":") {
        if !w.done() {
            if let Err(p) = parse_actions(&mut w, &mut rule.actions) {
                problems.push(p);
            }
            return if problems.is_empty() { Ok(rule) } else { Err(problems) };
        }
    } else if let Some(word) = w.peek() {
        let hint = match kind {
            "when" => "when phase at least 3: stinger roar",
            "every" => "every 8 bars in calm: stinger bird",
            _ => "on hit: stinger thud",
        };
        return Err(one((start + 1, format!("Unexpected '{}': end the trigger with ':' and the actions", word), Some(hint.into()))));
    }
    // A block: actions on the lines below, closed by `end`.
    if end == start || strip_comment(lines[end]).trim() != "end" {
        return Err(one((start + 1, "This rule has no actions: write them after ':' or on the lines below, closed by end".into(), None)));
    }
    for (i, line) in lines.iter().enumerate().take(end).skip(start + 1) {
        let mut w = Words::new(line, i + 1);
        if w.done() {
            continue;
        }
        if let Err(p) = parse_actions(&mut w, &mut rule.actions) {
            problems.push(p);
        }
    }
    if rule.actions.is_empty() && problems.is_empty() {
        problems.push((start + 1, "This rule has no actions".into(), None));
    }
    if problems.is_empty() {
        Ok(rule)
    } else {
        Err(problems)
    }
}

fn parse_choose(lines: &[&str], start: usize, end: usize) -> Result<Choose, Vec<Problem>> {
    let mut w = Words::new(lines[start], start + 1);
    w.next();
    let one = |p: Problem| vec![p];
    let mut choose = Choose { at: At::Bar, fade: None, lines: Vec::new(), line: (start + 1) as u32 };
    loop {
        if w.eat("at") {
            choose.at = w.at().map_err(one)?;
        } else if w.eat("fade") {
            choose.fade = Some(w.time("choose at bar fade 2 s").map_err(one)?);
        } else if let Some(word) = w.peek() {
            return Err(one((start + 1, format!("Unexpected '{}' after choose", word), Some("choose at bar fade 1 s".into()))));
        } else {
            break;
        }
    }
    if end == start || strip_comment(lines[end]).trim() != "end" {
        return Err(one((start + 1, "This choose has no end".into(), Some("Close it with end on its own line".into()))));
    }
    let mut problems = Vec::new();
    for (i, line) in lines.iter().enumerate().take(end).skip(start + 1) {
        let mut w = Words::new(line, i + 1);
        if w.done() {
            continue;
        }
        let parsed = (|| {
            let target = parse_target(&mut w, "combat if danger above 0.6")?;
            let cond = if w.eat("if") { parse_cond(&mut w)? } else { Cond::default() };
            if let Some(word) = w.peek() {
                return w.problem(format!("Unexpected '{}'", word), Some("combat if danger above 0.6 held 1 bar"));
            }
            Ok(ChooseLine { target, cond, line: (i + 1) as u32 })
        })();
        match parsed {
            Ok(l) => choose.lines.push(l),
            Err(p) => problems.push(p),
        }
    }
    if choose.lines.is_empty() && problems.is_empty() {
        problems.push((start + 1, "This choose has no lines".into(), Some("A line per state: combat if danger above 0.6".into())));
    }
    if problems.is_empty() {
        Ok(choose)
    } else {
        Err(problems)
    }
}

/// Read the rule statements in `source` (see [`statement_ranges`]).
pub fn parse(source: &str) -> Result<Parsed, Vec<Problem>> {
    parse_ranges(source, &statement_ranges(source))
}

/// Read the rule statements on the given lines (0-based, first and last of each): the
/// ones the compiler's parser found outside sections.
pub fn parse_ranges(source: &str, ranges: &[(usize, usize)]) -> Result<Parsed, Vec<Problem>> {
    let lines: Vec<&str> = source.lines().collect();
    let mut parsed = Parsed::default();
    let mut problems = Vec::new();
    for &(start, end) in ranges {
        if start >= lines.len() || end >= lines.len() {
            continue;
        }
        let line = (start + 1) as u32;
        let mut w = Words::new(lines[start], start + 1);
        let word = w.next().unwrap_or("");
        let result: Result<(), Vec<Problem>> = match word {
            "event" | "cue" => (|| {
                loop {
                    let name = w.name(if word == "event" { "the event's name" } else { "the cue's name" }, "event hit")?;
                    if word == "event" {
                        parsed.events.push((name, line));
                    } else {
                        parsed.cues.push((name, line));
                    }
                    if !w.eat(",") {
                        break;
                    }
                }
                if let Some(extra) = w.peek() {
                    return w.problem(format!("Unexpected '{}'", extra), Some("event hit, spotted"));
                }
                Ok(())
            })()
            .map_err(|p| vec![p]),
            "counter" => (|| {
                let name = w.name("the counter's name", "counter phase 1")?;
                let limit = COUNTER_LIMIT as f64;
                let start = if w.done() { 0 } else { w.whole("where it starts", "counter phase 1", -limit..=limit)? as i32 };
                if let Some(extra) = w.peek() {
                    return w.problem(format!("Unexpected '{}'", extra), Some("counter phase 1"));
                }
                parsed.counters.push((name, start, line));
                Ok(())
            })()
            .map_err(|p| vec![p]),
            "group" => (|| {
                let name = w.name("the group's name", "group calm = day, night")?;
                if !w.eat("=") {
                    return w.problem("Expected '=' and the group's sections", Some("group calm = day, night"));
                }
                let mut members = vec![w.name("a section", "group calm = day, night")?];
                while w.eat(",") {
                    members.push(w.name("a section", "group calm = day, night")?);
                }
                if let Some(extra) = w.peek() {
                    return w.problem(format!("Unexpected '{}': separate sections with ','", extra), None);
                }
                parsed.groups.push((name, members, line));
                Ok(())
            })()
            .map_err(|p| vec![p]),
            "seed" => (|| {
                let seed = w.whole("a seed", "seed 42", 0.0..=u32::MAX as f64)? as u32;
                if parsed.seed.replace(seed).is_some() {
                    return w.problem("The song has a seed already", None);
                }
                Ok(())
            })()
            .map_err(|p| vec![p]),
            "choose" => parse_choose(&lines, start, end).and_then(|c| {
                if parsed.choose.is_some() {
                    return Err(vec![(start + 1, "A song has one choose; put every state in it".into(), None)]);
                }
                parsed.choose = Some(c);
                Ok(())
            }),
            _ => parse_rule(&lines, start, end).map(|r| parsed.rules.push(r)),
        };
        if let Err(p) = result {
            problems.extend(p);
        }
    }
    if problems.is_empty() {
        Ok(parsed)
    } else {
        Err(problems)
    }
}

// ---- checking against the song --------------------------------------------------

/// A song section the rules may name: its name and bars.
#[derive(Debug, Clone)]
pub struct SectionSpec {
    pub name: String,
    pub bars: u32,
}

/// Rules checked against their song: every name found, every limit kept.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RuleSet {
    /// The song's sections (the index space of section references).
    pub sections: Vec<String>,
    pub params: Vec<(String, f32)>,
    pub events: Vec<String>,
    pub counters: Vec<(String, i32)>,
    pub cues: Vec<String>,
    /// Each group's sections.
    pub groups: Vec<(String, Vec<u16>)>,
    pub seed: Option<u32>,
    pub choose: Option<Choose>,
    pub rules: Vec<Rule>,
    /// Each `within` window: its event and span.
    pub windows: Vec<(u16, Time)>,
}

impl RuleSet {
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty() && self.choose.is_none()
    }

    /// Whether `scope` holds the section numbered `section`.
    pub fn contains(&self, scope: &Scope, section: Option<u16>) -> bool {
        let Some(section) = section else { return false };
        if scope.group {
            self.groups.get(scope.name.index as usize).is_some_and(|(_, members)| members.contains(&section))
        } else {
            scope.name.index == section
        }
    }

    fn section_index(&self, name: &str) -> Option<u16> {
        self.sections.iter().position(|s| s == name).map(|i| i as u16)
    }
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic()) && chars.all(|c| c.is_ascii_alphanumeric() || c == '_') && name.len() <= MAX_NAME
}

struct Linker<'a> {
    set: RuleSet,
    problems: Vec<Problem>,
    bars: &'a [SectionSpec],
}

impl Linker<'_> {
    fn problem(&mut self, line: u32, message: String, suggestion: Option<String>) {
        self.problems.push((line as usize, message, suggestion));
    }

    fn missing(&mut self, line: u32, what: &str, name: &str, known: &[&str], declare: Option<String>) {
        let suggestion = crate::error::closest_match(name, known.iter().copied())
            .map(|g| format!("Did you mean '{}'?", g))
            .or(declare)
            .or_else(|| (!known.is_empty()).then(|| format!("The song has: {}", known.join(", "))));
        self.problem(line, format!("No {} '{}'", what, name), suggestion);
    }

    fn section(&mut self, r: &mut Ref, line: u32) {
        match self.set.section_index(&r.name) {
            Some(i) => r.index = i,
            None => {
                let known: Vec<String> = self.set.sections.clone();
                let known: Vec<&str> = known.iter().map(String::as_str).collect();
                self.missing(line, "section", &r.name, &known, None);
            }
        }
    }

    fn target(&mut self, t: &mut Target, line: u32) {
        match t {
            Target::One(r) => self.section(r, line),
            Target::Pick(list) => {
                if list.len() > MAX_LIST {
                    self.problem(line, format!("A pick chooses from at most {} sections", MAX_LIST), None);
                }
                for r in list.iter_mut() {
                    self.section(r, line);
                }
                // Repeated names count once.
                let mut seen = Vec::new();
                list.retain(|r| {
                    let new = !seen.contains(&r.name);
                    seen.push(r.name.clone());
                    new
                });
            }
        }
    }

    fn scope(&mut self, s: &mut Scope, line: u32) {
        if let Some(i) = self.set.groups.iter().position(|(g, _)| *g == s.name.name) {
            s.group = true;
            s.name.index = i as u16;
        } else {
            s.group = false;
            self.section(&mut s.name, line);
        }
    }

    fn named(list: &[String], name: &str) -> Option<u16> {
        list.iter().position(|n| n == name).map(|i| i as u16)
    }

    fn counter(&mut self, r: &mut Ref, line: u32) {
        match self.set.counters.iter().position(|(n, _)| *n == r.name) {
            Some(i) => r.index = i as u16,
            None => {
                let known: Vec<String> = self.set.counters.iter().map(|(n, _)| n.clone()).collect();
                let known: Vec<&str> = known.iter().map(String::as_str).collect();
                let declare = format!("Declare it outside the sections: counter {} (it starts at 0)", r.name);
                self.missing(line, "counter", &r.name.clone(), &known, Some(declare));
            }
        }
    }

    fn event(&mut self, r: &mut Ref, line: u32) {
        match Self::named(&self.set.events, &r.name) {
            Some(i) => r.index = i,
            None => {
                let known: Vec<String> = self.set.events.clone();
                let known: Vec<&str> = known.iter().map(String::as_str).collect();
                let declare = format!("Declare it outside the sections: event {}", r.name);
                self.missing(line, "event", &r.name.clone(), &known, Some(declare));
            }
        }
    }

    fn time(&mut self, t: Option<Time>, line: u32, fade: bool) {
        if let Some(t) = t {
            if fade && t.unit == Unit::Seconds && t.amount > MAX_FADE_SECONDS {
                self.problem(line, format!("A fade lasts at most {} s", MAX_FADE_SECONDS), None);
            }
        }
    }

    fn cond(&mut self, cond: &mut Cond, line: u32, allow_chance: bool, allow_held: bool) {
        if cond.terms.len() > MAX_PARTS {
            self.problem(line, format!("A condition has at most {} parts", MAX_PARTS), Some("Split it into two rules".into()));
        }
        if cond.held.is_some() && !allow_held {
            self.problem(line, "'held' is for 'when' rules and 'choose' lines".into(), None);
        }
        for term in cond.terms.iter_mut() {
            match &mut term.part {
                Part::Compare { name, cmp, value } => {
                    let (name, cmp, value) = (name.clone(), *cmp, *value);
                    if let Some(i) = self.set.params.iter().position(|(p, _)| *p == name.name) {
                        if cmp == Cmp::Is {
                            self.problem(
                                line,
                                format!("'{}' is a parameter: compare it with above, below, at least or at most", name.name),
                                None,
                            );
                        }
                        if !(0.0..=1.0).contains(&value) {
                            self.problem(line, format!("Parameter '{}' runs from 0 to 1, not {}", name.name, trim_number(value)), None);
                        }
                        term.part = Part::Param { param: Ref { name: name.name, index: i as u16 }, cmp, value };
                    } else if let Some(i) = self.set.counters.iter().position(|(c, _)| *c == name.name) {
                        if value.fract() != 0.0 || value.abs() > COUNTER_LIMIT as f64 {
                            self.problem(line, format!("Counter '{}' holds whole numbers, not {}", name.name, trim_number(value)), None);
                        }
                        term.part = Part::Counter { counter: Ref { name: name.name, index: i as u16 }, cmp, value };
                    } else {
                        let mut known: Vec<String> = self.set.params.iter().map(|(p, _)| p.clone()).collect();
                        known.extend(self.set.counters.iter().map(|(c, _)| c.clone()));
                        let known: Vec<&str> = known.iter().map(String::as_str).collect();
                        let declare = format!(
                            "Declare it outside the sections: param {} (0 to 1, set by the game) or counter {}",
                            name.name, name.name
                        );
                        self.missing(line, "parameter or counter", &name.name, &known, Some(declare));
                    }
                }
                Part::In(scope) => self.scope(scope, line),
                Part::Intensity { value, .. } => {
                    if !(0.0..=9.0).contains(value) {
                        self.problem(line, format!("An intensity runs from 0 to 9, not {}", trim_number(*value)), None);
                    }
                }
                Part::Within { event, span, slot } => {
                    self.event(event, line);
                    *slot = self.set.windows.len() as u16;
                    self.set.windows.push((event.index, *span));
                }
                Part::Chance(_) if !allow_chance => {
                    self.problem(
                        line,
                        "'chance' is for rules that happen at a moment (on, every, on bar), not 'when' or 'choose'".into(),
                        Some("Roll it when something happens: every 4 bars if chance 0.5: ...".into()),
                    );
                }
                Part::Chance(_) | Part::Param { .. } | Part::Counter { .. } => {}
            }
        }
    }

    fn actions(&mut self, actions: &mut [Action], line: u32, limited: bool) {
        if actions.len() > MAX_ACTIONS {
            self.problem(line, format!("A rule has at most {} actions", MAX_ACTIONS), None);
        }
        for action in actions.iter_mut() {
            match action {
                Action::Go { target, fade, then, .. } => {
                    self.target(target, line);
                    if let Some(then) = then {
                        self.target(then, line);
                    }
                    self.time(*fade, line, true);
                }
                Action::Then(t) => self.target(t, line),
                Action::Stinger { target, .. } => self.target(target, line),
                Action::Intensity { over, .. } => self.time(*over, line, true),
                Action::Stop { over, .. } => self.time(*over, line, true),
                Action::Set { counter, .. } | Action::Add { counter, .. } => {
                    self.counter(counter, line);
                    let _ = limited;
                }
                Action::Cue(r) => match Self::named(&self.set.cues, &r.name) {
                    Some(i) => r.index = i,
                    None => {
                        let known: Vec<String> = self.set.cues.clone();
                        let known: Vec<&str> = known.iter().map(String::as_str).collect();
                        let declare = format!("Declare it outside the sections: cue {}", r.name);
                        self.missing(line, "cue", &r.name.clone(), &known, Some(declare));
                    }
                },
            }
        }
    }
}

/// Check `parsed` against the song: its sections (in order, with their bars) and its
/// parameters. Errors name the line.
pub fn link(parsed: &Parsed, sections: &[SectionSpec], params: &[crate::automation::Param]) -> Result<RuleSet, Vec<Problem>> {
    let mut l = Linker {
        set: RuleSet {
            sections: sections.iter().map(|s| s.name.clone()).collect(),
            params: params.iter().map(|p| (p.name.clone(), p.default)).collect(),
            seed: parsed.seed,
            ..RuleSet::default()
        },
        problems: Vec::new(),
        bars: sections,
    };
    // Names: one namespace for parameters, events, counters, cues, groups and sections.
    let mut taken: Vec<(String, &str)> = Vec::new();
    for s in sections {
        taken.push((s.name.clone(), "a section"));
    }
    for p in params {
        taken.push((p.name.clone(), "a parameter"));
    }
    let mut declare = |l: &mut Linker, name: &str, what: &'static str, line: u32| {
        if !valid_name(name) {
            l.problem(
                line,
                format!("'{}' cannot name {}: use a letter, then letters, digits or _ (at most {} characters)", name, what, MAX_NAME),
                None,
            );
        } else if let Some((_, other)) = taken.iter().find(|(n, _)| n == name) {
            l.problem(line, format!("'{}' is {} already: {} needs a name of its own", name, other, what), None);
        }
        taken.push((name.to_string(), what));
    };
    for (name, line) in &parsed.events {
        declare(&mut l, name, "an event", *line);
        l.set.events.push(name.clone());
    }
    for (name, start, line) in &parsed.counters {
        declare(&mut l, name, "a counter", *line);
        l.set.counters.push((name.clone(), *start));
    }
    for (name, line) in &parsed.cues {
        declare(&mut l, name, "a cue", *line);
        l.set.cues.push(name.clone());
    }
    for (name, members, line) in &parsed.groups {
        declare(&mut l, name, "a group", *line);
        if members.len() > MAX_LIST {
            l.problem(*line, format!("A group has at most {} sections", MAX_LIST), None);
        }
        let mut indices = Vec::new();
        for m in members {
            let mut r = Ref::new(m);
            l.section(&mut r, *line);
            if r.index != u16::MAX && !indices.contains(&r.index) {
                indices.push(r.index);
            }
        }
        l.set.groups.push((name.clone(), indices));
    }
    let counts = [
        (l.set.events.len(), MAX_EVENTS, "events"),
        (l.set.counters.len(), MAX_COUNTERS, "counters"),
        (l.set.cues.len(), MAX_CUES, "cues"),
        (l.set.groups.len(), MAX_GROUPS, "groups"),
        (parsed.rules.len(), MAX_RULES, "rules"),
    ];
    for (n, max, what) in counts {
        if n > max {
            l.problem(1, format!("A song has at most {} {}; this one has {}", max, what, n), None);
        }
    }
    if let Some(choose) = &parsed.choose {
        let mut choose = choose.clone();
        if choose.lines.len() > MAX_CHOOSE_LINES {
            l.problem(choose.line, format!("A choose has at most {} lines", MAX_CHOOSE_LINES), None);
        }
        l.time(choose.fade, choose.line, true);
        let last = choose.lines.len().saturating_sub(1);
        for (i, line) in choose.lines.iter_mut().enumerate() {
            l.target(&mut line.target, line.line);
            l.cond(&mut line.cond, line.line, false, true);
            if line.cond.terms.is_empty() && i < last {
                l.problem(
                    line.line,
                    "Only the last line of choose goes without 'if': the lines below this one could never win".into(),
                    None,
                );
            }
        }
        l.set.choose = Some(choose);
    }
    for rule in &parsed.rules {
        let mut rule = rule.clone();
        let line = rule.line;
        let mut allow_chance = true;
        match &mut rule.trigger {
            Trigger::When => {
                allow_chance = false;
                if rule.limit.is_some() && rule.actions.iter().any(|a| matches!(a, Action::Set { .. } | Action::Add { .. })) {}
            }
            Trigger::On(event) => l.event(event, line),
            Trigger::Enter(s) | Trigger::Leave(s) => l.scope(s, line),
            Trigger::Bar { bar, scope } => {
                l.scope(scope, line);
                let longest = if scope.group {
                    l.set
                        .groups
                        .get(scope.name.index as usize)
                        .map_or(0, |(_, m)| m.iter().map(|&i| l.bars.get(i as usize).map_or(0, |s| s.bars)).max().unwrap_or(0))
                } else {
                    l.bars.get(scope.name.index as usize).map_or(u32::MAX, |s| s.bars)
                };
                if scope.name.index != u16::MAX && *bar > longest {
                    l.problem(
                        line,
                        format!(
                            "'{}' has {} bar{}, so bar {} never comes",
                            scope.name.name,
                            longest,
                            if longest == 1 { "" } else { "s" },
                            bar
                        ),
                        None,
                    );
                }
            }
            Trigger::Every { scope, .. } => {
                if let Some(s) = scope {
                    l.scope(s, line);
                }
            }
        }
        let held = rule.trigger == Trigger::When;
        l.cond(&mut rule.cond, line, allow_chance, held);
        let limited = rule.limit.is_some();
        l.actions(&mut rule.actions, line, limited);
        l.set.rules.push(rule);
    }
    if l.problems.is_empty() {
        Ok(l.set)
    } else {
        l.problems.sort_by_key(|p| p.0);
        Err(l.problems)
    }
}

/// Things `check` points out about rules that are allowed but may surprise: two rules
/// that can switch the music (or set one counter) in one step, where the later one wins;
/// a rate-limited rule that changes a counter (a skipped firing skips the change too).
pub fn warnings(set: &RuleSet) -> Vec<String> {
    let mut out = Vec::new();
    let switches = |r: &Rule| r.actions.iter().any(|a| matches!(a, Action::Go { .. }));
    let sets = |r: &Rule| -> Vec<u16> {
        r.actions.iter().filter_map(|a| if let Action::Set { counter, .. } = a { Some(counter.index) } else { None }).collect()
    };
    for (i, a) in set.rules.iter().enumerate() {
        for b in set.rules.iter().skip(i + 1) {
            if a.trigger != b.trigger || a.trigger == Trigger::When {
                continue;
            }
            if switches(a) && switches(b) {
                out.push(format!("Lines {} and {} can both switch the music at once; line {} wins", a.line, b.line, b.line));
            }
            let (sa, sb) = (sets(a), sets(b));
            if let Some(c) = sa.iter().find(|c| sb.contains(c)) {
                let name = &set.counters[*c as usize].0;
                out.push(format!("Lines {} and {} can both set counter '{}' at once; line {} wins", a.line, b.line, name, b.line));
            }
        }
        if a.limit.is_some() && a.actions.iter().any(|x| matches!(x, Action::Set { .. } | Action::Add { .. })) {
            out.push(format!("Line {} is limited ('at most once per'): when it is skipped, its counter does not change either", a.line));
        }
    }
    out
}

// ---- as data (song.json) --------------------------------------------------------

fn time_json(t: &Time) -> serde_json::Value {
    let unit = match t.unit {
        Unit::Bars => "bars",
        Unit::Beats => "beats",
        Unit::Seconds => "s",
    };
    serde_json::json!([t.amount, unit])
}

fn target_json(t: &Target) -> serde_json::Value {
    match t {
        Target::One(r) => serde_json::json!(r.name),
        Target::Pick(list) => serde_json::json!({ "pick": list.iter().map(|r| r.name.clone()).collect::<Vec<_>>() }),
    }
}

fn scope_json(s: &Scope) -> serde_json::Value {
    serde_json::json!(s.name.name)
}

fn cond_json(c: &Cond) -> serde_json::Value {
    let terms: Vec<serde_json::Value> = c
        .terms
        .iter()
        .map(|t| {
            let mut v = match &t.part {
                Part::Compare { name, cmp, value }
                | Part::Param { param: name, cmp, value }
                | Part::Counter { counter: name, cmp, value } => {
                    serde_json::json!({ "name": name.name, "cmp": cmp.name(), "value": value })
                }
                Part::In(s) => serde_json::json!({ "in": scope_json(s) }),
                Part::Intensity { cmp, value } => serde_json::json!({ "intensity": cmp.name(), "value": value }),
                Part::Within { event, span, .. } => serde_json::json!({ "event": event.name, "within": time_json(span) }),
                Part::Chance(p) => serde_json::json!({ "chance": p }),
            };
            if t.not {
                v["not"] = serde_json::json!(true);
            }
            v
        })
        .collect();
    let mut v = serde_json::json!({ "all": terms });
    if let Some(h) = &c.held {
        v["held"] = time_json(h);
    }
    v
}

fn action_json(a: &Action) -> serde_json::Value {
    match a {
        Action::Go { target, at, fade, then, restart } => {
            let mut v = serde_json::json!({ "go": target_json(target), "at": at.name() });
            if let Some(f) = fade {
                v["fade"] = time_json(f);
            }
            if let Some(t) = then {
                v["then"] = target_json(t);
            }
            if *restart {
                v["restart"] = serde_json::json!(true);
            }
            v
        }
        Action::Then(t) => serde_json::json!({ "then": target_json(t) }),
        Action::Stinger { target, at } => serde_json::json!({ "stinger": target_json(target), "at": at.name() }),
        Action::Intensity { value, over } => {
            let mut v = serde_json::json!({ "intensity": value });
            if let Some(o) = over {
                v["over"] = time_json(o);
            }
            v
        }
        Action::Stop { at, over } => {
            let mut v = serde_json::json!({ "stop": at.name() });
            if let Some(o) = over {
                v["over"] = time_json(o);
            }
            v
        }
        Action::Set { counter, value } => serde_json::json!({ "set": counter.name, "value": value }),
        Action::Add { counter, value } => serde_json::json!({ "add": counter.name, "value": value }),
        Action::Cue(r) => serde_json::json!({ "cue": r.name }),
    }
}

/// The rules as song.json carries them: names, not indices (a player links them against
/// the song it loads, with the same checks as the compiler).
pub fn to_json(set: &RuleSet) -> serde_json::Value {
    let rules: Vec<serde_json::Value> = set
        .rules
        .iter()
        .map(|r| {
            let trigger = match &r.trigger {
                Trigger::When => serde_json::json!({ "when": true }),
                Trigger::On(e) => serde_json::json!({ "on": e.name }),
                Trigger::Enter(s) => serde_json::json!({ "enter": scope_json(s) }),
                Trigger::Leave(s) => serde_json::json!({ "leave": scope_json(s) }),
                Trigger::Bar { bar, scope } => serde_json::json!({ "bar": bar, "in": scope_json(scope) }),
                Trigger::Every { n, beats, scope } => {
                    let mut v = serde_json::json!({ "every": n, "unit": if *beats { "beats" } else { "bars" } });
                    if let Some(s) = scope {
                        v["in"] = scope_json(s);
                    }
                    v
                }
            };
            let mut v = serde_json::json!({
                "trigger": trigger,
                "if": cond_json(&r.cond),
                "do": r.actions.iter().map(action_json).collect::<Vec<_>>(),
                "line": r.line,
            });
            if let Some(limit) = r.limit {
                v["limit"] = match limit {
                    Limit::Beat => serde_json::json!("beat"),
                    Limit::Bars(n) => serde_json::json!(n),
                };
            }
            v
        })
        .collect();
    let mut v = serde_json::json!({
        "events": set.events,
        "counters": set.counters.iter().map(|(n, s)| serde_json::json!({ "name": n, "start": s })).collect::<Vec<_>>(),
        "cues": set.cues,
        "groups": set.groups.iter().map(|(n, m)| serde_json::json!({
            "name": n,
            "sections": m.iter().map(|&i| set.sections[i as usize].clone()).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "rules": rules,
    });
    if let Some(seed) = set.seed {
        v["seed"] = serde_json::json!(seed);
    }
    if let Some(c) = &set.choose {
        let mut cj = serde_json::json!({
            "at": c.at.name(),
            "lines": c.lines.iter().map(|l| serde_json::json!({ "target": target_json(&l.target), "if": cond_json(&l.cond), "line": l.line })).collect::<Vec<_>>(),
            "line": c.line,
        });
        if let Some(f) = &c.fade {
            cj["fade"] = time_json(f);
        }
        v["choose"] = cj;
    }
    v
}

fn bad(what: impl Into<String>) -> Vec<Problem> {
    vec![(0, format!("song.json's rules: {}", what.into()), None)]
}

fn j_str<'v>(v: &'v serde_json::Value, what: &str) -> Result<&'v str, Vec<Problem>> {
    v.as_str().ok_or_else(|| bad(format!("{} should be a name", what)))
}

/// A whole number in `range`: its f64 value integral (so 5 and 5.0 agree).
fn j_whole(v: &serde_json::Value, what: &str, range: std::ops::RangeInclusive<f64>) -> Result<f64, Vec<Problem>> {
    v.as_f64()
        .filter(|x| x.is_finite() && x.fract() == 0.0 && range.contains(x))
        .ok_or_else(|| bad(format!("{} should be a whole number from {} to {}", what, range.start(), range.end())))
}

fn j_num(v: &serde_json::Value, what: &str, range: std::ops::RangeInclusive<f64>) -> Result<f64, Vec<Problem>> {
    v.as_f64()
        .filter(|x| x.is_finite() && range.contains(x))
        .ok_or_else(|| bad(format!("{} should be a number from {} to {}", what, range.start(), range.end())))
}

fn j_time(v: &serde_json::Value) -> Result<Time, Vec<Problem>> {
    let amount = v[0].as_f64().filter(|a| a.is_finite()).ok_or_else(|| bad("a time should be [amount, unit]"))?;
    let unit = match v[1].as_str() {
        Some("bars") => Unit::Bars,
        Some("beats") => Unit::Beats,
        Some("s") => Unit::Seconds,
        _ => return Err(bad("a time's unit should be bars, beats or s")),
    };
    check_time(Time { amount, unit }, 0).map_err(|(_, m, _)| bad(m))
}

fn j_opt_time(v: &serde_json::Value) -> Result<Option<Time>, Vec<Problem>> {
    if v.is_null() {
        Ok(None)
    } else {
        j_time(v).map(Some)
    }
}

fn j_target(v: &serde_json::Value) -> Result<Target, Vec<Problem>> {
    match v {
        serde_json::Value::String(s) => Ok(Target::One(Ref::new(s))),
        serde_json::Value::Object(o) => {
            let list = o.get("pick").and_then(|p| p.as_array()).ok_or_else(|| bad("a target should be a section or {\"pick\": [...]}"))?;
            if list.is_empty() || list.len() > MAX_LIST {
                return Err(bad(format!("a pick needs 1 to {} sections", MAX_LIST)));
            }
            Ok(Target::Pick(list.iter().map(|s| j_str(s, "a picked section").map(Ref::new)).collect::<Result<_, _>>()?))
        }
        _ => Err(bad("a target should be a section or {\"pick\": [...]}")),
    }
}

fn j_at(v: &serde_json::Value) -> Result<At, Vec<Problem>> {
    v.as_str().and_then(At::parse).ok_or_else(|| bad("'at' should be now, beat, bar or end"))
}

fn j_cmp(v: &serde_json::Value) -> Result<Cmp, Vec<Problem>> {
    [Cmp::Above, Cmp::Below, Cmp::AtLeast, Cmp::AtMost, Cmp::Is]
        .into_iter()
        .find(|c| v.as_str() == Some(c.name()))
        .ok_or_else(|| bad("a comparison should be above, below, at least, at most or is"))
}

fn j_scope(v: &serde_json::Value) -> Result<Scope, Vec<Problem>> {
    Ok(Scope { name: Ref::new(j_str(v, "a section or group")?), group: false })
}

fn j_cond(v: &serde_json::Value) -> Result<Cond, Vec<Problem>> {
    let terms = v["all"].as_array().ok_or_else(|| bad("a condition should have \"all\""))?;
    if terms.len() > MAX_PARTS {
        return Err(bad(format!("a condition has at most {} parts", MAX_PARTS)));
    }
    let mut cond = Cond { terms: Vec::new(), held: j_opt_time(&v["held"])? };
    for t in terms {
        let part = if !t["in"].is_null() {
            Part::In(j_scope(&t["in"])?)
        } else if !t["intensity"].is_null() {
            Part::Intensity { cmp: j_cmp(&t["intensity"])?, value: j_num(&t["value"], "an intensity", 0.0..=9.0)? }
        } else if !t["within"].is_null() {
            Part::Within { event: Ref::new(j_str(&t["event"], "an event")?), span: j_time(&t["within"])?, slot: 0 }
        } else if !t["chance"].is_null() {
            Part::Chance(j_num(&t["chance"], "a chance", 0.0..=1.0)?)
        } else {
            let limit = COUNTER_LIMIT as f64;
            Part::Compare {
                name: Ref::new(j_str(&t["name"], "a parameter or counter")?),
                cmp: j_cmp(&t["cmp"])?,
                value: j_num(&t["value"], "a compared value", -limit..=limit)?,
            }
        };
        cond.terms.push(Term { not: t["not"].as_bool().unwrap_or(false), part });
    }
    Ok(cond)
}

fn j_action(v: &serde_json::Value) -> Result<Action, Vec<Problem>> {
    let limit = COUNTER_LIMIT as f64;
    Ok(if !v["go"].is_null() {
        Action::Go {
            target: j_target(&v["go"])?,
            at: j_at(&v["at"])?,
            fade: j_opt_time(&v["fade"])?,
            then: if v["then"].is_null() { None } else { Some(j_target(&v["then"])?) },
            restart: v["restart"].as_bool().unwrap_or(false),
        }
    } else if !v["then"].is_null() {
        Action::Then(j_target(&v["then"])?)
    } else if !v["stinger"].is_null() {
        Action::Stinger { target: j_target(&v["stinger"])?, at: j_at(&v["at"])? }
    } else if !v["intensity"].is_null() {
        Action::Intensity { value: j_num(&v["intensity"], "an intensity", 0.0..=9.0)?, over: j_opt_time(&v["over"])? }
    } else if !v["stop"].is_null() {
        Action::Stop { at: j_at(&v["stop"])?, over: j_opt_time(&v["over"])? }
    } else if !v["set"].is_null() {
        Action::Set {
            counter: Ref::new(j_str(&v["set"], "a counter")?),
            value: j_whole(&v["value"], "a counter's value", -limit..=limit)? as i32,
        }
    } else if !v["add"].is_null() {
        Action::Add {
            counter: Ref::new(j_str(&v["add"], "a counter")?),
            value: j_whole(&v["value"], "a counter's step", -limit..=limit)? as i32,
        }
    } else if !v["cue"].is_null() {
        Action::Cue(Ref::new(j_str(&v["cue"], "a cue")?))
    } else {
        return Err(bad(format!("an action salt does not know: {}", v)));
    })
}

fn j_line(v: &serde_json::Value) -> u32 {
    v.as_u64().map_or(0, |l| l.min(u32::MAX as u64) as u32)
}

/// Rules read back from song.json, as written (link them against the song next).
pub fn from_json(v: &serde_json::Value) -> Result<Parsed, Vec<Problem>> {
    let list = |key: &str, max: usize| -> Result<&Vec<serde_json::Value>, Vec<Problem>> {
        static EMPTY: Vec<serde_json::Value> = Vec::new();
        match &v[key] {
            serde_json::Value::Null => Ok(&EMPTY),
            serde_json::Value::Array(a) if a.len() <= max => Ok(a),
            _ => Err(bad(format!("\"{}\" should be a list of at most {}", key, max))),
        }
    };
    let mut p = Parsed::default();
    for e in list("events", MAX_EVENTS)? {
        p.events.push((j_str(e, "an event")?.to_string(), 0));
    }
    for c in list("counters", MAX_COUNTERS)? {
        let limit = COUNTER_LIMIT as f64;
        let start = if c["start"].is_null() { 0.0 } else { j_whole(&c["start"], "a counter's start", -limit..=limit)? };
        p.counters.push((j_str(&c["name"], "a counter")?.to_string(), start as i32, 0));
    }
    for c in list("cues", MAX_CUES)? {
        p.cues.push((j_str(c, "a cue")?.to_string(), 0));
    }
    for g in list("groups", MAX_GROUPS)? {
        let members = g["sections"].as_array().filter(|m| m.len() <= MAX_LIST).ok_or_else(|| bad("a group's sections should be a list"))?;
        let members = members.iter().map(|m| j_str(m, "a group's section").map(str::to_string)).collect::<Result<_, _>>()?;
        p.groups.push((j_str(&g["name"], "a group")?.to_string(), members, 0));
    }
    if !v["seed"].is_null() {
        p.seed = Some(j_whole(&v["seed"], "the seed", 0.0..=u32::MAX as f64)? as u32);
    }
    if !v["choose"].is_null() {
        let c = &v["choose"];
        let lines = c["lines"].as_array().filter(|l| !l.is_empty() && l.len() <= MAX_CHOOSE_LINES);
        let lines = lines.ok_or_else(|| bad(format!("choose needs 1 to {} lines", MAX_CHOOSE_LINES)))?;
        p.choose = Some(Choose {
            at: j_at(&c["at"])?,
            fade: j_opt_time(&c["fade"])?,
            lines: lines
                .iter()
                .map(|l| Ok(ChooseLine { target: j_target(&l["target"])?, cond: j_cond(&l["if"])?, line: j_line(&l["line"]) }))
                .collect::<Result<_, Vec<Problem>>>()?,
            line: j_line(&c["line"]),
        });
    }
    for r in list("rules", MAX_RULES)? {
        let t = &r["trigger"];
        let trigger = if t["when"].as_bool() == Some(true) {
            Trigger::When
        } else if !t["on"].is_null() {
            Trigger::On(Ref::new(j_str(&t["on"], "an event")?))
        } else if !t["enter"].is_null() {
            Trigger::Enter(j_scope(&t["enter"])?)
        } else if !t["leave"].is_null() {
            Trigger::Leave(j_scope(&t["leave"])?)
        } else if !t["bar"].is_null() {
            Trigger::Bar { bar: j_whole(&t["bar"], "a bar", 1.0..=MAX_BARS)? as u32, scope: j_scope(&t["in"])? }
        } else if !t["every"].is_null() {
            let beats = match t["unit"].as_str() {
                Some("beats") => true,
                Some("bars") => false,
                _ => return Err(bad("every's unit should be bars or beats")),
            };
            let scope = if t["in"].is_null() { None } else { Some(j_scope(&t["in"])?) };
            Trigger::Every { n: j_whole(&t["every"], "every", 1.0..=MAX_BARS)? as u32, beats, scope }
        } else {
            return Err(bad(format!("a trigger salt does not know: {}", t)));
        };
        let limit = match &r["limit"] {
            serde_json::Value::Null => None,
            serde_json::Value::String(s) if s == "beat" => Some(Limit::Beat),
            n => Some(Limit::Bars(j_whole(n, "a limit", 1.0..=MAX_BARS)? as u32)),
        };
        let actions = r["do"].as_array().filter(|a| !a.is_empty() && a.len() <= MAX_ACTIONS);
        let actions = actions.ok_or_else(|| bad(format!("a rule needs 1 to {} actions", MAX_ACTIONS)))?;
        let cond = if r["if"].is_null() { Cond::default() } else { j_cond(&r["if"])? };
        if trigger == Trigger::When && cond.terms.is_empty() {
            return Err(bad("a 'when' rule needs a condition"));
        }
        p.rules.push(Rule {
            trigger,
            cond,
            limit,
            actions: actions.iter().map(j_action).collect::<Result<_, _>>()?,
            line: j_line(&r["line"]),
        });
    }
    Ok(p)
}

// ---- running them ---------------------------------------------------------------

/// murmur3's finaliser.
pub fn fmix32(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    h
}

/// The `n`-th draw of a rule's `count`-th try: a pure function of these four, so one
/// difference between two runs stays with one rule.
pub fn draw(seed: u32, rule: u32, count: u32, n: u32) -> u32 {
    let mut h = fmix32(seed ^ 0x9e37_79b9);
    for w in [rule, count, n] {
        h = fmix32(h ^ w.wrapping_mul(0x85eb_ca77).wrapping_add(0x27d4_eb2f));
    }
    h
}

/// A draw below `k` (no modulo bias: draws in the uneven top are thrown back), from draw
/// number `*n` on; `*n` moves past the draws used.
pub fn draw_below(seed: u32, rule: u32, count: u32, n: &mut u32, k: u32) -> u32 {
    let k = k.max(1) as u64;
    let zone = (1u64 << 32) / k * k;
    loop {
        let x = draw(seed, rule, count, *n) as u64;
        *n = n.wrapping_add(1);
        if x < zone {
            return (x % k) as u32;
        }
    }
}

/// FNV-1a, 32-bit: the seed of a song that names none, from its name.
pub fn fnv1a(text: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in text.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// Where the music is, as the engine needs it for a step.
#[derive(Debug, Clone, Copy)]
pub struct Ctx {
    /// The player's clock, in samples.
    pub now: u64,
    pub rate: f64,
    /// The section sounding (of this song), on the committed timeline.
    pub section: Option<u16>,
    /// Its bar and beat, in samples (bars and beats in times are measured with these).
    pub bar: u64,
    pub beat: u64,
    /// Bar lines and beats since the music started (the grid `at most once per` counts on).
    pub bars: u64,
    pub beats: u64,
}

impl Ctx {
    fn samples(&self, t: Time) -> u64 {
        let per = match t.unit {
            Unit::Bars => self.bar as f64,
            Unit::Beats => self.beat as f64,
            Unit::Seconds => self.rate,
        };
        (t.amount * per).round().max(0.0) as u64
    }

    fn seconds(&self, t: Time) -> f64 {
        self.samples(t) as f64 / self.rate
    }
}

/// What a step is about.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Cause {
    /// A game call that is not an event (a parameter, the intensity, a switch).
    Input,
    Event(u16),
    /// A section starts: `prev` is the section of this song that sounded before (None
    /// after silence or another song), `pass` is true when it is the same section again.
    Start {
        prev: Option<u16>,
        section: u16,
        pass: bool,
    },
    /// The music moves on to another song: this song's `section` stops sounding. Only its
    /// `on leave` rules run (the song's rules stop here).
    Leave {
        section: u16,
    },
    /// A bar line (bar n of the section, from 2) or a beat, inside a section.
    Grid {
        bar: Option<u32>,
        beat: bool,
    },
    /// A `held` or `within` time ran out.
    Timer,
}

/// What a rule asks of the player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Effect {
    /// Rule `rule` fired (for the trace).
    Fired {
        rule: u16,
    },
    Go {
        target: u16,
        at: At,
        fade: Option<f64>,
        then: Option<u16>,
        restart: bool,
        line: u32,
        choose: bool,
    },
    Then {
        target: u16,
        line: u32,
    },
    Stinger {
        target: u16,
        at: At,
        line: u32,
    },
    Intensity {
        value: f32,
        seconds: f64,
        line: u32,
    },
    Stop {
        at: At,
        seconds: f64,
        line: u32,
    },
    Counter {
        counter: u16,
        value: i32,
        line: u32,
    },
    Cue {
        cue: u16,
        line: u32,
    },
}

/// One song's rules, running.
#[derive(Debug, Clone)]
pub struct Engine {
    pub set: Arc<RuleSet>,
    pub seed: u32,
    /// The parameters as the game asked for them (not their glides), by the set's order.
    pub params: Vec<f32>,
    pub counters: Vec<i32>,
    pub intensity: f32,
    /// Each `when` rule's truth at its last check.
    last: Vec<bool>,
    /// When each held condition (rules, then choose lines) will have held long enough.
    held: Vec<Option<u64>>,
    /// The grid slot each rate-limited rule last fired in.
    slots: Vec<u64>,
    /// Tries of each rule (then choose lines): the draws' counter.
    tries: Vec<u32>,
    /// The section each rule (then choose line) picked last.
    picked: Vec<u16>,
    /// Until when each `within` window is open.
    windows: Vec<u64>,
    /// Bar lines or beats each `every` rule has counted.
    every: Vec<u64>,
    /// When the last bar line or beat was counted: a section that starts at that moment (a
    /// rule's switch made there) starts on that beat, and does not count it again.
    grid_at: Option<u64>,
    chosen: Option<u16>,
    /// The earliest time a held or within time runs out (u64::MAX for none).
    pub deadline: u64,
    done: Vec<bool>,
    fire: Vec<u16>,
}

impl Engine {
    pub fn new(set: Arc<RuleSet>, seed: u32) -> Engine {
        let rules = set.rules.len();
        let lines = set.choose.as_ref().map_or(0, |c| c.lines.len());
        Engine {
            params: set.params.iter().map(|(_, d)| *d).collect(),
            counters: set.counters.iter().map(|(_, s)| *s).collect(),
            intensity: 0.0,
            last: vec![false; rules],
            held: vec![None; rules + lines],
            slots: vec![u64::MAX; rules],
            tries: vec![0; rules + lines],
            picked: vec![u16::MAX; rules + lines],
            windows: vec![0; set.windows.len()],
            every: vec![0; rules],
            grid_at: None,
            chosen: None,
            deadline: u64::MAX,
            done: vec![false; rules],
            fire: Vec::with_capacity(rules),
            seed,
            set,
        }
    }

    /// Back to where it started: counters, timers, edge memory, rate limits, picks.
    pub fn reset(&mut self) {
        *self = Engine { params: self.params.clone(), intensity: self.intensity, ..Engine::new(self.set.clone(), self.seed) };
    }

    pub fn param_index(&self, name: &str) -> Option<usize> {
        self.set.params.iter().position(|(n, _)| n == name)
    }

    pub fn counter_index(&self, name: &str) -> Option<usize> {
        self.set.counters.iter().position(|(n, _)| n == name)
    }

    pub fn event_index(&self, name: &str) -> Option<u16> {
        self.set.events.iter().position(|n| n == name).map(|i| i as u16)
    }

    /// The rules (re)start, silently: each `when` rule takes in where things stand without
    /// firing (a held condition that holds counts as held), windows close, and `choose`
    /// will apply at the end of the next step.
    pub fn activate(&mut self, ctx: &Ctx) {
        self.windows.iter_mut().for_each(|w| *w = 0);
        let set = self.set.clone();
        for (i, rule) in set.rules.iter().enumerate() {
            if rule.trigger == Trigger::When {
                let raw = self.holds(&rule.cond, ctx, i);
                self.last[i] = raw;
                self.held[i] = (raw && rule.cond.held.is_some()).then_some(ctx.now);
            }
        }
        if let Some(choose) = &set.choose {
            let base = set.rules.len();
            for (k, line) in choose.lines.iter().enumerate() {
                let raw = self.holds(&line.cond, ctx, base + k);
                self.held[base + k] = (raw && line.cond.held.is_some()).then_some(ctx.now);
            }
        }
        self.chosen = None;
        self.deadline = self.next_deadline(ctx.now);
    }

    /// The `choose` line chosen last, if any.
    pub fn chosen(&self) -> Option<u16> {
        self.chosen
    }

    /// The player could not make the switch `choose` asked for: ask again next step.
    pub fn forget_chosen(&mut self) {
        self.chosen = None;
    }

    fn holds(&self, cond: &Cond, ctx: &Ctx, slot: usize) -> bool {
        cond.terms.iter().all(|t| {
            let v = match &t.part {
                Part::Param { param, cmp, value } => cmp.test(self.params[param.index as usize] as f64, *value),
                Part::Counter { counter, cmp, value } => cmp.test(self.counters[counter.index as usize] as f64, *value),
                Part::In(scope) => self.set.contains(scope, ctx.section),
                Part::Intensity { cmp, value } => cmp.test(self.intensity as f64, *value),
                Part::Within { slot, .. } => ctx.now < self.windows[*slot as usize],
                Part::Chance(p) => {
                    (draw(self.seed, slot as u32, self.tries.get(slot).copied().unwrap_or(0), 0) as f64 / 4_294_967_296.0) < *p
                }
                Part::Compare { .. } => false,
            };
            v != t.not
        })
    }

    /// A condition with its `held` time: true once it has held that long.
    fn holds_held(&mut self, cond: &Cond, ctx: &Ctx, slot: usize) -> bool {
        let raw = self.holds(cond, ctx, slot);
        match cond.held {
            None => raw,
            Some(_) if !raw => {
                self.held[slot] = None;
                false
            }
            Some(t) => {
                let until = *self.held[slot].get_or_insert(ctx.now + ctx.samples(t));
                ctx.now >= until
            }
        }
    }

    fn next_deadline(&self, now: u64) -> u64 {
        let held = self.held.iter().flatten().copied().filter(|&t| t > now);
        let windows = self.windows.iter().copied().filter(|&t| t > now);
        held.chain(windows).min().unwrap_or(u64::MAX)
    }

    fn pick(&mut self, target: &Target, slot: usize, ctx: &Ctx, n: &mut u32) -> u16 {
        let chosen = match target {
            Target::One(r) => r.index,
            Target::Pick(list) => {
                let last = self.picked[slot];
                let sounding = ctx.section.unwrap_or(u16::MAX);
                let fresh = |i: &&Ref| i.index != last && i.index != sounding;
                let mut options: Vec<u16> = list.iter().filter(fresh).map(|r| r.index).collect();
                if options.is_empty() {
                    options = list.iter().filter(|r| r.index != last).map(|r| r.index).collect();
                }
                if options.is_empty() {
                    options = list.iter().map(|r| r.index).collect();
                }
                let k = draw_below(self.seed, slot as u32, self.tries[slot], n, options.len() as u32);
                options[k as usize]
            }
        };
        self.picked[slot] = chosen;
        chosen
    }

    fn run(&mut self, i: usize, ctx: &Ctx, out: &mut Vec<Effect>) {
        let set = self.set.clone();
        let rule = &set.rules[i];
        out.push(Effect::Fired { rule: i as u16 });
        let line = rule.line;
        let mut n = 1;
        for action in &rule.actions {
            match action {
                Action::Go { target, at, fade, then, restart } => {
                    let target = self.pick(target, i, ctx, &mut n);
                    let then = then.as_ref().map(|t| self.pick(t, i, ctx, &mut n));
                    let fade = fade.map(|f| ctx.seconds(f).min(MAX_FADE_SECONDS));
                    out.push(Effect::Go { target, at: *at, fade, then, restart: *restart, line, choose: false });
                }
                Action::Then(t) => {
                    let target = self.pick(t, i, ctx, &mut n);
                    out.push(Effect::Then { target, line });
                }
                Action::Stinger { target, at } => {
                    let target = self.pick(target, i, ctx, &mut n);
                    out.push(Effect::Stinger { target, at: *at, line });
                }
                Action::Intensity { value, over } => {
                    self.intensity = *value as f32;
                    let seconds = over.map_or(0.0, |o| ctx.seconds(o).min(MAX_FADE_SECONDS));
                    out.push(Effect::Intensity { value: *value as f32, seconds, line });
                }
                Action::Stop { at, over } => {
                    let seconds = over.map_or(1.0, |o| ctx.seconds(o).min(MAX_FADE_SECONDS));
                    out.push(Effect::Stop { at: *at, seconds, line });
                }
                Action::Set { counter, value } | Action::Add { counter, value } => {
                    let c = &mut self.counters[counter.index as usize];
                    *c = if matches!(action, Action::Set { .. }) { *value } else { c.saturating_add(*value) };
                    *c = (*c).clamp(-COUNTER_LIMIT, COUNTER_LIMIT);
                    out.push(Effect::Counter { counter: counter.index, value: *c, line });
                }
                Action::Cue(r) => out.push(Effect::Cue { cue: r.index, line }),
            }
        }
    }

    /// A rule's trigger happened: it fires if its condition holds and its limit allows.
    fn consider(&mut self, i: usize, ctx: &Ctx, out: &mut Vec<Effect>) {
        self.tries[i] = self.tries[i].wrapping_add(1);
        let set = self.set.clone();
        let rule = &set.rules[i];
        if !self.holds(&rule.cond, ctx, i) || !self.allowed(i, rule.limit, ctx) {
            return;
        }
        self.run(i, ctx, out);
    }

    fn allowed(&mut self, i: usize, limit: Option<Limit>, ctx: &Ctx) -> bool {
        let slot = match limit {
            None => return true,
            Some(Limit::Beat) => ctx.beats,
            Some(Limit::Bars(n)) => ctx.bars / n.max(1) as u64,
        };
        if self.slots[i] == slot {
            return false;
        }
        self.slots[i] = slot;
        true
    }

    /// Count a bar line or beat for an `every` rule; true when it fires.
    fn count(&mut self, i: usize, n: u32, reset: bool) -> bool {
        if reset {
            self.every[i] = 0;
            return false;
        }
        self.every[i] += 1;
        self.every[i].is_multiple_of(n.max(1) as u64)
    }

    /// One step: the cause, then `when` rounds, then `choose`. The effects go to `out`.
    pub fn step(&mut self, cause: Cause, ctx: &Ctx, out: &mut Vec<Effect>) {
        let set = self.set.clone();
        match cause {
            Cause::Input | Cause::Timer => {}
            Cause::Leave { section } => {
                for (i, rule) in set.rules.iter().enumerate() {
                    if matches!(&rule.trigger, Trigger::Leave(scope) if set.contains(scope, Some(section))) {
                        self.consider(i, ctx, out);
                    }
                }
                return;
            }
            Cause::Event(e) => {
                for (slot, (event, span)) in set.windows.iter().enumerate() {
                    if *event == e {
                        self.windows[slot] = ctx.now + ctx.samples(*span);
                    }
                }
                for (i, rule) in set.rules.iter().enumerate() {
                    if matches!(&rule.trigger, Trigger::On(r) if r.index == e) {
                        self.consider(i, ctx, out);
                    }
                }
            }
            Cause::Start { prev, section, pass } => {
                let new = Some(section);
                for (i, rule) in set.rules.iter().enumerate() {
                    if let Trigger::Leave(scope) = &rule.trigger {
                        if !pass && set.contains(scope, prev) && !set.contains(scope, new) {
                            self.consider(i, ctx, out);
                        }
                    }
                }
                let counted = self.grid_at == Some(ctx.now);
                for (i, rule) in set.rules.iter().enumerate() {
                    let fire = match &rule.trigger {
                        Trigger::Enter(scope) => !pass && set.contains(scope, new) && !set.contains(scope, prev),
                        Trigger::Bar { bar, scope } => *bar == 1 && set.contains(scope, new),
                        Trigger::Every { n, scope, .. } => {
                            // From silence (or another song) the count starts again.
                            let reset = match scope {
                                None => Some(prev.is_none() && !pass),
                                Some(s) if set.contains(s, new) => Some(!pass && !set.contains(s, prev)),
                                Some(_) => None,
                            };
                            match reset {
                                Some(reset) if reset || !counted => self.count(i, *n, reset),
                                _ => false,
                            }
                        }
                        _ => false,
                    };
                    if fire {
                        self.consider(i, ctx, out);
                    }
                }
            }
            Cause::Grid { bar, beat } => {
                self.grid_at = Some(ctx.now);
                for (i, rule) in set.rules.iter().enumerate() {
                    let fire = match &rule.trigger {
                        Trigger::Bar { bar: n, scope } => bar == Some(*n) && set.contains(scope, ctx.section),
                        Trigger::Every { n, beats, scope } => {
                            let counts = if *beats { beat } else { bar.is_some() };
                            let here = scope.as_ref().is_none_or(|s| set.contains(s, ctx.section));
                            counts && here && self.count(i, *n, false)
                        }
                        _ => false,
                    };
                    if fire {
                        self.consider(i, ctx, out);
                    }
                }
            }
        }
        self.rounds(ctx, out);
        self.choose(ctx, out);
        self.deadline = self.next_deadline(ctx.now);
    }

    /// `when` rules: each round against the state it starts with; until none fires.
    fn rounds(&mut self, ctx: &Ctx, out: &mut Vec<Effect>) {
        let set = self.set.clone();
        self.done.iter_mut().for_each(|d| *d = false);
        loop {
            self.fire.clear();
            for (i, rule) in set.rules.iter().enumerate() {
                if rule.trigger != Trigger::When {
                    continue;
                }
                let truth = self.holds_held(&rule.cond, ctx, i);
                if truth && !self.last[i] && !self.done[i] {
                    self.fire.push(i as u16);
                }
                self.last[i] = truth;
            }
            if self.fire.is_empty() {
                break;
            }
            let fire = std::mem::take(&mut self.fire);
            for &i in &fire {
                let i = i as usize;
                self.done[i] = true;
                self.tries[i] = self.tries[i].wrapping_add(1);
                if self.allowed(i, set.rules[i].limit, ctx) {
                    self.run(i, ctx, out);
                }
            }
            self.fire = fire;
        }
    }

    fn choose(&mut self, ctx: &Ctx, out: &mut Vec<Effect>) {
        let set = self.set.clone();
        let Some(choose) = &set.choose else { return };
        let base = set.rules.len();
        let mut winner = None;
        for (k, line) in choose.lines.iter().enumerate() {
            if self.holds_held(&line.cond, ctx, base + k) && winner.is_none() {
                winner = Some(k);
            }
        }
        let Some(k) = winner else {
            self.chosen = None;
            return;
        };
        if self.chosen == Some(k as u16) {
            return;
        }
        self.chosen = Some(k as u16);
        let slot = base + k;
        self.tries[slot] = self.tries[slot].wrapping_add(1);
        let mut n = 1;
        let target = self.pick(&choose.lines[k].target, slot, ctx, &mut n);
        let fade = choose.fade.map(|f| ctx.seconds(f).min(MAX_FADE_SECONDS));
        out.push(Effect::Go { target, at: choose.at, fade, then: None, restart: false, line: choose.lines[k].line, choose: true });
    }
}

/// How an effect is written in a trace.
pub fn describe(set: &RuleSet, effect: &Effect) -> String {
    let section = |i: u16| set.sections.get(i as usize).cloned().unwrap_or_else(|| "?".into());
    match *effect {
        Effect::Fired { rule } => format!("line {} fires", set.rules.get(rule as usize).map_or(0, |r| r.line)),
        Effect::Go { target, at, fade, then, restart, .. } => {
            let mut s = format!("go {} at {}", section(target), at.name());
            if let Some(f) = fade {
                s += &format!(" fade {} s", trim_number((f * 1000.0).round() / 1000.0));
            }
            if let Some(t) = then {
                s += &format!(" then {}", section(t));
            }
            if restart {
                s += " restart";
            }
            s
        }
        Effect::Then { target, .. } => format!("then {}", section(target)),
        Effect::Stinger { target, at, .. } => format!("stinger {} at {}", section(target), at.name()),
        Effect::Intensity { value, seconds, .. } => {
            format!("intensity {} over {} s", trim_number(value as f64), trim_number((seconds * 1000.0).round() / 1000.0))
        }
        Effect::Stop { at, seconds, .. } => format!("stop at {} over {} s", at.name(), trim_number((seconds * 1000.0).round() / 1000.0)),
        Effect::Counter { counter, value, .. } => {
            format!("{} = {}", set.counters.get(counter as usize).map_or("?", |c| c.0.as_str()), value)
        }
        Effect::Cue { cue, .. } => format!("cue {}", set.cues.get(cue as usize).map_or("?", |c| c.as_str())),
    }
}

/// A short summary for `check`: `Rules: 6 (events hit, spotted; counters phase; cues drop; choose: 3 states)`.
pub fn summary(set: &RuleSet) -> String {
    let mut parts = Vec::new();
    if !set.events.is_empty() {
        parts.push(format!("events {}", set.events.join(", ")));
    }
    if !set.counters.is_empty() {
        parts.push(format!("counters {}", set.counters.iter().map(|c| c.0.as_str()).collect::<Vec<_>>().join(", ")));
    }
    if !set.cues.is_empty() {
        parts.push(format!("cues {}", set.cues.join(", ")));
    }
    if let Some(c) = &set.choose {
        parts.push(format!("choose: {} states", c.lines.len()));
    }
    let n = set.rules.len();
    format!(
        "Rules: {} rule{}{}",
        n,
        if n == 1 { "" } else { "s" },
        if parts.is_empty() { String::new() } else { format!(" ({})", parts.join("; ")) }
    )
}

/// Describe a time for messages.
pub fn time_text(t: &Time) -> String {
    t.describe()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SONG: &str = "param danger
param night
event hit
event spotted
event boss_killed
counter phase 1
cue drop
group calm = day, day_b, night_walk

choose at bar
  combat      if danger at least 0.6 held 1 bar
  night_walk  if night above 0.5
  pick day, day_b
end

on hit at most once per beat: stinger pick thud_a, thud_b at beat
on boss_killed: go victory at beat then outro
when phase at least 3: stinger roar at bar, intensity 2 over 2 bars
on bar 3 in buildup: cue drop
every 8 bars in calm if chance 0.25: stinger pick thud_a, thud_b at bar
when not spotted within 8 bars and in combat: go searching at end
on enter combat
  add phase 1
  cue drop
end
";

    fn sections() -> Vec<SectionSpec> {
        ["day", "day_b", "night_walk", "combat", "searching", "victory", "outro", "buildup", "thud_a", "thud_b", "roar"]
            .iter()
            .map(|n| SectionSpec { name: n.to_string(), bars: 4 })
            .collect()
    }

    fn params() -> Vec<crate::automation::Param> {
        vec![
            crate::automation::Param { name: "danger".into(), default: 0.0 },
            crate::automation::Param { name: "night".into(), default: 0.0 },
        ]
    }

    fn set() -> Arc<RuleSet> {
        Arc::new(link(&parse(SONG).unwrap(), &sections(), &params()).unwrap())
    }

    #[test]
    fn statements_are_found_outside_sections_only() {
        let src = "section a\n  kick x...\nend_section\nevent hit\nchoose\n  a\nend\non hit: go a\non hit\n  go a\nend\n";
        assert_eq!(statement_ranges(src), vec![(3, 3), (4, 6), (7, 7), (8, 10)]);
    }

    #[test]
    fn the_example_parses_and_links() {
        let set = set();
        assert_eq!(set.events, vec!["hit", "spotted", "boss_killed"]);
        assert_eq!(set.counters, vec![("phase".to_string(), 1)]);
        assert_eq!(set.rules.len(), 7);
        assert_eq!(set.choose.as_ref().unwrap().lines.len(), 3);
        assert_eq!(set.windows.len(), 1);
        let Action::Stinger { target: Target::Pick(list), at } = &set.rules[0].actions[0] else { panic!() };
        assert_eq!((list.len(), *at), (2, At::Beat));
        assert_eq!(set.rules[0].limit, Some(Limit::Beat));
        let Action::Go { then: Some(Target::One(outro)), at: At::Beat, .. } = &set.rules[1].actions[0] else { panic!() };
        assert_eq!(outro.name, "outro");
        assert_eq!(set.rules[6].actions.len(), 2);
    }

    #[test]
    fn json_round_trips() {
        let set = set();
        let json = to_json(&set);
        let back = link(&from_json(&json).unwrap(), &sections(), &params()).unwrap();
        // Lines and names survive; declarations' lines do not (they are not in the json).
        assert_eq!(to_json(&back), json);
        assert_eq!(back.rules, set.rules);
        assert_eq!(back.choose, set.choose);
    }

    #[test]
    fn mistakes_name_their_line() {
        let check = |src: &str| -> String {
            match parse(src) {
                Err(p) => format!("{}: {}", p[0].0, p[0].1),
                Ok(parsed) => match link(&parsed, &sections(), &params()) {
                    Err(p) => format!("{}: {}{}", p[0].0, p[0].1, p[0].2.as_ref().map(|s| format!(" ({})", s)).unwrap_or_default()),
                    Ok(_) => "ok".into(),
                },
            }
        };
        assert_eq!(check("event spotted\non spoted: go combat"), "2: No event 'spoted' (Did you mean 'spotted'?)");
        assert_eq!(check("on hit: go combat"), "1: No event 'hit' (Declare it outside the sections: event hit)");
        assert!(check("event hit\non hit: go comabt").contains("Did you mean 'combat'?"));
        assert!(check("when danger above 0.5 or night above 0.5: go combat").contains("'and'"));
        assert!(check("when chance 0.5: go combat").contains("'chance' is for rules"));
        assert!(check("event hit\non hit if danger above 0.5 held 1 bar: go combat").contains("'held'"));
        assert!(check("on bar 9 in combat: go day").contains("has 4 bars"));
        assert!(check("event day").contains("is a section already"));
        assert!(check("counter phase 2000000").contains("whole number from"));
        assert!(check("event hit\non hit: go combat fade 40 s").contains("at most 30 s"));
        assert!(check("choose\n  day\n  combat if danger above 0.5\nend").contains("Only the last line"));
        assert!(check("event hit\non hit\n  go combat\n").contains("no actions"));
        assert!(check("event hit\non hit go combat").contains("':'"));
        assert_eq!(check("event hit\non hit: go combat, stinger pick thud_a, thud_b at bar, add phase 1\ncounter phase"), "ok");
    }

    fn ctx(now: u64, section: Option<u16>) -> Ctx {
        Ctx { now, rate: 1000.0, section, bar: 2000, beat: 500, bars: now / 2000, beats: now / 500 }
    }

    #[test]
    fn choose_holds_a_state_with_hysteresis() {
        let set = set();
        let combat = set.section_index("combat").unwrap();
        let mut e = Engine::new(set.clone(), 7);
        let mut out = Vec::new();
        e.activate(&ctx(0, None));
        e.step(Cause::Input, &ctx(0, None), &mut out);
        // Nothing holds but the last line: a pick of day or day_b.
        let Some(Effect::Go { target, choose: true, .. }) = out.last().copied() else { panic!("{:?}", out) };
        assert!(set.sections[target as usize].starts_with("day"));
        out.clear();
        e.params[0] = 0.7;
        e.step(Cause::Input, &ctx(100, Some(target)), &mut out);
        assert!(out.is_empty(), "danger must hold a bar first");
        assert_eq!(e.deadline, 2100);
        e.step(Cause::Timer, &ctx(2100, Some(target)), &mut out);
        assert!(matches!(out[..], [Effect::Go { target: t, .. }] if t == combat), "{:?}", out);
        out.clear();
        e.step(Cause::Input, &ctx(2200, Some(combat)), &mut out);
        assert!(!out.iter().any(|x| matches!(x, Effect::Go { choose: true, .. })), "the same line again switches nothing");
    }

    #[test]
    fn when_rules_fire_on_the_edge_and_rounds_settle() {
        let src = "counter a\ncounter b\nwhen a at least 1: add b 1\nwhen b at least 1: add a 5\n";
        let set = Arc::new(link(&parse(src).unwrap(), &sections(), &[]).unwrap());
        let mut e = Engine::new(set, 1);
        e.activate(&ctx(0, None));
        let mut out = Vec::new();
        e.counters[0] = 1;
        e.step(Cause::Input, &ctx(1, None), &mut out);
        // Rule 1 fires (a turned true), then rule 2 in the next round (b turned true); each once.
        assert_eq!(e.counters, vec![6, 1]);
        out.clear();
        e.step(Cause::Input, &ctx(2, None), &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn written_order_does_not_decide_what_fires() {
        let a = "counter c\nparam p\nwhen p above 0.5: add c 1\nwhen c at least 1: add c 10\n";
        let b = "counter c\nparam p\nwhen c at least 1: add c 10\nwhen p above 0.5: add c 1\n";
        let params = vec![crate::automation::Param { name: "p".into(), default: 0.0 }];
        let run = |src: &str| {
            let set = Arc::new(link(&parse(src).unwrap(), &sections(), &params).unwrap());
            let mut e = Engine::new(set, 1);
            e.activate(&ctx(0, None));
            e.params[0] = 1.0;
            e.step(Cause::Input, &ctx(1, None), &mut Vec::new());
            e.counters[0]
        };
        assert_eq!(run(a), 11);
        assert_eq!(run(b), 11);
    }

    #[test]
    fn coming_back_fires_nothing_by_itself() {
        let src = "param p\nwhen p above 0.5: cue x\ncue x\n";
        let params = vec![crate::automation::Param { name: "p".into(), default: 0.0 }];
        let set = Arc::new(link(&parse(src).unwrap(), &sections(), &params).unwrap());
        let mut e = Engine::new(set, 1);
        e.params[0] = 1.0;
        e.activate(&ctx(0, None));
        let mut out = Vec::new();
        e.step(Cause::Input, &ctx(1, None), &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn events_limits_windows_and_every() {
        let set = set();
        let mut e = Engine::new(set.clone(), 3);
        let combat = set.section_index("combat").unwrap();
        let hit = e.event_index("hit").unwrap();
        e.activate(&ctx(0, Some(combat)));
        let mut out = Vec::new();
        e.step(Cause::Event(hit), &ctx(10, Some(combat)), &mut out);
        e.step(Cause::Event(hit), &ctx(20, Some(combat)), &mut out);
        let stingers = out.iter().filter(|x| matches!(x, Effect::Stinger { .. })).count();
        assert_eq!(stingers, 1, "at most once per beat");
        e.step(Cause::Event(hit), &ctx(600, Some(combat)), &mut out);
        assert_eq!(out.iter().filter(|x| matches!(x, Effect::Stinger { .. })).count(), 2);
        // Not spotted within 8 bars, in combat: go searching when the window... never opened:
        // that was true from the start (activation), so it waits for the next edge.
        out.clear();
        let spotted = e.event_index("spotted").unwrap();
        e.step(Cause::Event(spotted), &ctx(1000, Some(combat)), &mut out);
        assert_eq!(e.deadline, 1000 + 16000);
        e.step(Cause::Timer, &ctx(17000, Some(combat)), &mut out);
        let searching = set.section_index("searching").unwrap();
        assert!(out.iter().any(|x| matches!(x, Effect::Go { target, at: At::End, .. } if *target == searching)), "{:?}", out);
    }

    #[test]
    fn draws_are_reproducible_and_unbiased() {
        assert_eq!(draw(1, 2, 3, 4), draw(1, 2, 3, 4));
        assert_ne!(draw(1, 2, 3, 4), draw(1, 2, 3, 5));
        let mut counts = [0u32; 3];
        for c in 0..30000 {
            let mut n = 0;
            counts[draw_below(9, 0, c, &mut n, 3) as usize] += 1;
        }
        assert!(counts.iter().all(|&c| (9500..10500).contains(&c)), "{:?}", counts);
        assert_eq!(fnv1a("a"), 0xe40c292c);
        assert_eq!(fmix32(1), 0x514e28b7);
    }

    #[test]
    fn enter_bar_and_every_follow_the_sections() {
        let set = set();
        let mut e = Engine::new(set.clone(), 3);
        let [day, combat, buildup] = ["day", "combat", "buildup"].map(|n| set.section_index(n).unwrap());
        e.activate(&ctx(0, None));
        let mut out = Vec::new();
        e.step(Cause::Start { prev: None, section: combat, pass: false }, &ctx(0, Some(combat)), &mut out);
        assert_eq!(e.counters[0], 2, "on enter combat adds 1");
        assert!(out.iter().any(|x| matches!(x, Effect::Cue { .. })));
        out.clear();
        e.step(Cause::Start { prev: Some(combat), section: combat, pass: true }, &ctx(8000, Some(combat)), &mut out);
        assert_eq!(e.counters[0], 2, "a new pass is not an entry");
        e.step(Cause::Start { prev: Some(combat), section: buildup, pass: false }, &ctx(16000, Some(buildup)), &mut out);
        e.step(Cause::Grid { bar: Some(3), beat: true }, &ctx(20000, Some(buildup)), &mut out);
        assert!(out.iter().any(|x| matches!(x, Effect::Cue { .. })), "on bar 3 in buildup");
        // every 8 bars in calm (a 0.25 chance): counted from entering the group.
        out.clear();
        e.step(Cause::Start { prev: Some(buildup), section: day, pass: false }, &ctx(24000, Some(day)), &mut out);
        let mut fired = 0;
        for k in 1..=64u64 {
            let bar = (k % 4) as u32 + 1;
            if bar == 1 {
                e.step(Cause::Start { prev: Some(day), section: day, pass: true }, &ctx(24000 + k * 2000, Some(day)), &mut out);
            } else {
                e.step(Cause::Grid { bar: Some(bar), beat: true }, &ctx(24000 + k * 2000, Some(day)), &mut out);
            }
        }
        fired += out.iter().filter(|x| matches!(x, Effect::Fired { .. })).count();
        assert!(fired <= 8, "at most once each 8 bars: {}", fired);
    }
}
