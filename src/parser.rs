use crate::chunk::Chunk;
use crate::error::{closest_match, Error, ErrorReporter};
use crate::music::{drum_name, quarters_per_bar, Scale, Wave};
use crate::scanner::{NoteType, Token, TokenType};
use std::collections::{HashMap, HashSet};

/// Statement words that are not reserved by the scanner but mean something
/// at the start of a line.
/// Settings an instrument's declaration may carry.
const INSTRUMENT_SETTINGS: &[&str] = &[
    "octave",
    "volume",
    "attack",
    "release",
    "layer",
    "drive",
    "pan",
    "transpose",
    "snes",
    "crush",
    "lowpass",
    "highpass",
    "eq",
    "compress",
    "reverb",
    "delay",
];

/// What an `eq` takes, for its error messages.
const EQ_USAGE: &str = "Expected a frequency in Hz (20 to 20000) and a change in dB (-24 to 24) after 'eq', like: eq 300 -4 (less mud around 300 Hz), eq low 120 3 (more weight below 120 Hz) or eq high 8000 -2 (softer highs)";

/// Settings an instrument line may carry after the instrument (`piano reverb 0.4 ...`).
const LINE_SETTINGS: &[&str] = INSTRUMENT_SETTINGS;

/// Settings a drum line may carry (`snare volume 0.8 crush 0.3 reverb 0.5 "..."`).
const DRUM_LINE_SETTINGS: &[&str] =
    &["layer", "volume", "pan", "drive", "crush", "snes", "lowpass", "highpass", "eq", "compress", "reverb", "delay"];

const CONTEXTUAL_KEYWORDS: &[&str] = &[
    "octave",
    "wave",
    "volume",
    "reverb",
    "swing",
    "sidechain",
    "humanize",
    "attack",
    "release",
    "layer",
    "drive",
    "pan",
    "room",
    "transpose",
    "snes",
    "crush",
    "lowpass",
    "highpass",
    "eq",
    "compress",
    "delay",
];

/// Dynamic marks in note lines and the velocity each one plays at.
pub const DYNAMICS: [(&str, f64); 8] =
    [("ppp", 20.0), ("pp", 33.0), ("p", 49.0), ("mp", 64.0), ("mf", 80.0), ("f", 96.0), ("ff", 112.0), ("fff", 124.0)];

pub fn dynamic_velocity(mark: &str) -> Option<f64> {
    DYNAMICS.iter().find(|(m, _)| *m == mark).map(|(_, v)| *v)
}

/// The scale a `key` line names, from the words after `key`: `Bb major` is `Bb_major`.
pub(crate) fn key_scale_name(words: &[String]) -> String {
    match words {
        [root, mode @ ..] if !mode.is_empty() => format!("{}_{}", root.replace('#', "s"), mode.join("_")),
        [root] => format!("{}_major", root.replace('#', "s")),
        _ => String::new(),
    }
}

pub(crate) const MIN_BPM: f64 = 10.0;
pub(crate) const MAX_BPM: f64 = 1000.0;
/// Upper bound for `loop N` and `play name*N`.
const MAX_REPEATS: f64 = 1000.0;
const MAX_BEATS_PER_LINE: f64 = 4096.0;
/// How many note items phrases may expand to in a whole song (phrases inside phrases,
/// repeated, multiply): far more than any real song, small enough to stay quick.
const MAX_PHRASE_WORK: usize = 500_000;
/// How many drum steps (pattern characters and `@` beats) a song may write out, repeats
/// included: far more than any real song (a 30-minute song of sixteenths is 120,000 a drum).
const MAX_DRUM_STEPS: usize = 1_000_000;
/// The furthest `@` beat a drum line may name.
const MAX_HIT_BEAT: f64 = 1_000_000.0;
/// How many sections a song may play in all (its play list, or its sections, times `loop`).
pub(crate) const MAX_SECTION_PLAYS: usize = 10_000;

pub struct Parser<'a> {
    tokens: &'a [Token<'a>],
    current: usize,
    /// The length a note without one carries over (length code, dotted).
    last_length: Option<(u8, bool)>,
    /// Settings given on an instrument's declaration (token range), applied
    /// at the start of each of its lines.
    instrument_defaults: HashMap<String, (usize, usize)>,
    current_section: Option<String>,
    section_start_line: usize,
    error_reporter: ErrorReporter,
    /// Sections in definition order.
    defined_sections: Vec<String>,
    /// Number of synth lines seen per section, used to name synth voices.
    synth_counts: HashMap<String, usize>,
    /// The most recent instrument line in the current section (for `then`).
    last_voice: Option<String>,
    /// Where the latest instrument line ended (token index) and the column its name starts at:
    /// a line of notes right after it, indented further, carries it on like `then`.
    wrap_from: Option<(usize, usize)>,
    /// Named phrases: token ranges of notes, or drum pattern strings.
    phrases: HashMap<String, Phrase>,
    /// Tokens read so far by phrase expansion, against MAX_PHRASE_WORK (and whether that
    /// was reported).
    phrase_work: usize,
    phrase_work_reported: bool,
    /// Drum steps written out so far, against MAX_DRUM_STEPS (and whether that was reported).
    drum_steps: usize,
    drum_steps_reported: bool,
    /// The phrase being expanded where it is used: its name, the token naming it and the
    /// line, so mistakes inside it are reported where it is used.
    phrase_use: Option<(String, usize, usize)>,
    /// Sections played by `play` lines, and the song's `loop N` (for MAX_SECTION_PLAYS).
    play_entries: usize,
    song_loops: usize,
    /// A `~` was written: the next note is slid into.
    glide_pending: bool,
    /// An open hairpin in this note line: (direction, line, velocity it starts from).
    hairpin: Option<(i32, usize, f64)>,
    /// The last dynamic mark in this note line.
    line_dynamic: f64,
    /// A drum line set its own `layer`, to be reset when the line ends.
    hit_layer_open: bool,
    /// A drum line with its own settings is open (closed at the end of the line).
    hit_line_open: bool,
    /// Reading the settings of one instrument or drum line (where `reverb` is that line's send).
    line_settings: bool,
    /// Parsing the notes of a `phrase` definition.
    defining_phrase: bool,
    /// Lines of phrase definitions that had errors: using the phrase does not repeat them.
    faulty_phrase_lines: std::collections::HashSet<usize>,
    /// Beats in the bar being written, and its number, for `|` checks.
    bar_length: f64,
    bar_number: usize,
    /// Token where the bar being written starts (for underlining it).
    bar_start: Option<usize>,
    /// The bar being written contains an error, so its length is unknown.
    bar_poisoned: bool,
    /// Token of the `section` keyword that opened the current section.
    section_token: usize,
    /// The source and where each line starts, to turn tokens into columns.
    source: String,
    source_address: usize,
    line_starts: Vec<usize>,
    /// Names declared with `sample name = "file.wav"`; usable as instruments.
    sample_names: HashSet<String>,
    /// Names declared with `instrument name = "path"`: sampled melodic instruments.
    instrument_names: HashSet<String>,
    /// Patches declared so far (`patch name ... end_patch`).
    patch_names: HashSet<String>,
    /// Time signature outside sections, and the current section's override.
    global_time_signature: (f64, f64),
    section_time_signature: Option<(f64, f64)>,
    /// The lines the current section plays, by name (`pad`, `hihat`), for its ramps.
    section_lines: HashSet<String>,
    /// The current section's ramps and the token naming each one's line.
    section_ramps: Vec<(crate::automation::RampSpec, usize)>,
    /// Parameters declared (`param danger`), and those ramps follow (name, line, token).
    params: HashSet<String>,
    /// Where the song's `master` set its level (`limit` or `loudness`): it sets it once.
    master_level: Option<u64>,
    followed: Vec<(String, u64, usize)>,
    /// Rule statements outside sections (0-based first and last line), for [`crate::rules`].
    rule_ranges: Vec<(usize, usize)>,
}

impl<'a> Parser<'a> {
    pub fn new(tokens: &'a [Token<'a>], source: &str) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
        Self {
            bar_start: None,
            bar_poisoned: false,
            glide_pending: false,
            hairpin: None,
            line_dynamic: 80.0,
            hit_layer_open: false,
            hit_line_open: false,
            line_settings: false,
            defining_phrase: false,
            faulty_phrase_lines: std::collections::HashSet::new(),
            section_token: 0,
            source: source.to_string(),
            source_address: source.as_ptr() as usize,
            line_starts,
            tokens,
            current: 0,
            last_length: None,
            instrument_defaults: HashMap::new(),
            current_section: None,
            section_start_line: 0,
            error_reporter: ErrorReporter::new(source),
            defined_sections: Vec::new(),
            synth_counts: HashMap::new(),
            last_voice: None,
            wrap_from: None,
            phrases: HashMap::new(),
            phrase_work: 0,
            phrase_work_reported: false,
            drum_steps: 0,
            drum_steps_reported: false,
            phrase_use: None,
            play_entries: 0,
            song_loops: 1,
            bar_length: 0.0,
            bar_number: 1,
            sample_names: HashSet::new(),
            instrument_names: HashSet::new(),
            patch_names: HashSet::new(),
            global_time_signature: (4.0, 4.0),
            section_time_signature: None,
            section_lines: HashSet::new(),
            section_ramps: Vec::new(),
            params: HashSet::new(),
            master_level: None,
            followed: Vec::new(),
            rule_ranges: Vec::new(),
        }
    }

    fn time_signature(&self) -> (f64, f64) {
        self.section_time_signature.unwrap_or(self.global_time_signature)
    }

    /// Parse the whole token stream into bytecode. Errors are collected, not
    /// printed: check `has_errors()` / `errors()` afterwards.
    pub fn parse(&mut self) -> Chunk {
        let mut chunk = Chunk::new();

        // A song too large to run stops here: its error is reported below.
        while !self.is_at_end() && !chunk.too_large {
            self.parse_statement(&mut chunk);
        }

        if let Some(section) = self.current_section.take() {
            let line = self.section_start_line;
            let mut error = Error::new(line, format!("Section '{}' is never closed", section))
                .with_suggestion("Add 'end_section' after the section's last line".to_string());
            if let Some((column, length)) = self.span_between(self.section_token, self.section_token + 1) {
                error = error.at(column, length).with_label("opened here");
            }
            self.report(error);
            chunk.add_end_section(line as u64);
        }
        for (name, line, token) in std::mem::take(&mut self.followed) {
            if self.params.contains(&name) {
                continue;
            }
            let mut error = Error::new(line as usize, format!("No parameter '{}' is declared", name));
            error = match closest_match(&name, self.params.iter().map(|s| s.as_str())) {
                Some(guess) => error.with_suggestion(format!("Did you mean '{}'?", guess)),
                None => error.with_suggestion(format!(
                    "Declare it outside the sections: param {} (it starts at 0; param {} 0.5 starts halfway)",
                    name, name
                )),
            };
            if let Some((column, length)) = self.tokens.get(token).and_then(|t| self.span_of(t)) {
                error = error.at(column, length);
            }
            self.report(error);
        }
        if chunk.too_large {
            self.error_at(1, "This song is too large to compile (more than 16 million values): make it shorter".to_string());
        } else {
            // The sections it plays in all: the play list (or every section), times `loop`.
            let listed = if self.play_entries > 0 { self.play_entries } else { self.defined_sections.len() };
            let plays = listed.saturating_mul(self.song_loops);
            if plays > MAX_SECTION_PLAYS {
                self.report(
                    Error::new(
                        1,
                        format!(
                            "The song plays {} sections in all (its play list times 'loop'); the limit is {}",
                            plays, MAX_SECTION_PLAYS
                        ),
                    )
                    .with_suggestion("Repeat inside a section with 'loop N', or use fewer repeats in 'play' and 'loop'".to_string()),
                );
            }
        }

        chunk
    }

    pub fn has_errors(&self) -> bool {
        self.error_reporter.has_errors()
    }

    /// Name the file in error locations (`song.slt:3:5`).
    pub fn set_file(&mut self, file: Option<String>) {
        self.error_reporter.set_file(file);
    }

    /// Formatted error messages, including the offending source line.
    pub fn errors(&self) -> Vec<String> {
        self.error_reporter.messages()
    }

    pub fn report_errors(&self) {
        self.error_reporter.report_all();
    }

    /// The rule statements (`event hit`, `on hit: ...`, `choose ... end`) found outside
    /// sections: 0-based first and last lines, for [`crate::rules::parse_ranges`].
    pub fn rule_ranges(&self) -> &[(usize, usize)] {
        &self.rule_ranges
    }

    /// Sections defined in the source, in order.
    pub fn sections(&self) -> &[String] {
        &self.defined_sections
    }

    // ---- statements ---------------------------------------------------------

    fn parse_statement(&mut self, chunk: &mut Chunk) {
        match self.peek().token_type {
            TokenType::NewLine | TokenType::Whitespace | TokenType::Tab | TokenType::Semicolon => {
                self.advance();
            }
            // A wrapped line (indented under an instrument line) carries that line on, whatever
            // note item it starts with.
            _ if self.current_section.is_some() && self.starts_note_item() && self.wrapped_voice().is_some() => {
                let voice = self.wrapped_voice().unwrap_or_default();
                let line = self.peek().line;
                self.continue_voice(chunk, &voice, line, "Expected notes");
            }
            TokenType::AtSymbol if self.peek_next_lexeme() == Some("salt") => self.parse_version_line(),
            TokenType::Identifier if self.peek().lexeme == "tempo" => self.parse_bpm(chunk),
            TokenType::Identifier if self.peek().lexeme == "end" => self.parse_end_section(chunk),
            TokenType::Identifier if self.peek().lexeme == "key" => self.parse_key(chunk),
            TokenType::Print => self.parse_print_statement(chunk),
            TokenType::Var => self.parse_var_declaration(chunk),
            TokenType::Sample => self.parse_sample_declaration(chunk),
            TokenType::Bpm => self.parse_bpm(chunk),
            TokenType::Beat => self.parse_beat_assignment(chunk),
            TokenType::TimeSignature => self.parse_time_signature(chunk),
            TokenType::Division => self.parse_division(chunk),
            TokenType::Loop => self.parse_loop_statement(chunk),
            TokenType::Section => self.parse_section_declaration(chunk),
            TokenType::EndSection => self.parse_end_section(chunk),
            TokenType::Play => self.parse_play_section(chunk),
            TokenType::Kick => self.parse_instrument_notes(chunk, "kick"),
            TokenType::Snare => self.parse_instrument_notes(chunk, "snare"),
            TokenType::HiHat => self.parse_instrument_notes(chunk, "hihat"),
            TokenType::Synth => self.parse_synth_notes(chunk),
            TokenType::Identifier if self.peek().lexeme == "instrument" => self.parse_instrument_declaration(chunk),
            TokenType::Identifier if self.peek().lexeme == "patch" => self.parse_patch(chunk),
            TokenType::Identifier if self.peek().lexeme == "phrase" => self.parse_phrase_definition(),
            TokenType::Identifier if self.peek().lexeme == "drumkit" => self.parse_drumkit(chunk),
            TokenType::Identifier if self.peek().lexeme == "brief" => self.skip_brief(),
            TokenType::Identifier
                if self.peek().lexeme == "ramp" && !self.instrument_names.contains("ramp") && !self.sample_names.contains("ramp") =>
            {
                self.parse_ramp(chunk)
            }
            TokenType::Identifier
                if self.peek().lexeme == "param" && !self.instrument_names.contains("param") && !self.sample_names.contains("param") =>
            {
                self.parse_param(chunk)
            }
            TokenType::Identifier
                if self.peek().lexeme == "master" && !self.instrument_names.contains("master") && !self.sample_names.contains("master") =>
            {
                self.parse_master(chunk)
            }
            TokenType::Identifier
                if crate::rules::STATEMENT_WORDS.contains(&self.peek().lexeme)
                    && !self.instrument_names.contains(self.peek().lexeme)
                    && !self.sample_names.contains(self.peek().lexeme) =>
            {
                self.skip_rule_statement()
            }
            TokenType::Identifier if self.instrument_names.contains(self.peek().lexeme) => self.parse_synth_notes(chunk),
            TokenType::Identifier if self.sample_names.contains(self.peek().lexeme) => {
                let name = self.peek().lexeme.to_string();
                self.parse_instrument_notes(chunk, &name);
            }
            TokenType::Identifier if drum_name(self.peek().lexeme).is_some() => {
                let name = drum_name(self.peek().lexeme).unwrap();
                self.parse_instrument_notes(chunk, name);
            }
            TokenType::Identifier if Wave::parse(self.peek().lexeme).is_some() => self.parse_synth_notes(chunk),
            // `808` scans as a number but names the 808 bass instrument.
            TokenType::Number if self.peek().lexeme == "808" => self.parse_synth_notes(chunk),
            TokenType::Identifier if self.peek().lexeme == "then" => self.parse_then(chunk),
            TokenType::Scale => self.parse_scale_declaration(chunk),
            TokenType::Note | TokenType::Pipe => self.parse_melody_line(chunk),
            TokenType::Identifier => {
                let lexeme = self.peek().lexeme;
                if CONTEXTUAL_KEYWORDS.contains(&lexeme) {
                    let errors_before = self.error_reporter.count();
                    self.parse_voice_setting(chunk, lexeme);
                    if self.error_reporter.count() == errors_before {
                        self.end_statement(&format!("'{}'", lexeme));
                    } else {
                        self.skip_to_end_of_line();
                    }
                } else {
                    let line = self.peek().line;
                    let mut error = Error::new(line, format!("Unknown identifier: '{}'", lexeme));
                    let names: Vec<String> = drum_name_list()
                        .into_iter()
                        .chain(Wave::names())
                        .map(String::from)
                        .chain(self.instrument_names.iter().cloned())
                        .collect();
                    let guess = self.suggest_keyword(lexeme).or_else(|| closest_match(lexeme, names.iter().map(|s| s.as_str())));
                    // A patch declared further down: patches come before the lines that play them.
                    let later = self.source.lines().any(|l| {
                        let mut words = l.split_whitespace();
                        words.next() == Some("patch") && words.next() == Some(lexeme)
                    });
                    if later {
                        error = error.with_suggestion(format!(
                            "Patch '{}' is declared further down: move it above the sections that play it",
                            lexeme
                        ));
                    }
                    match &guess {
                        Some(s) => error = error.with_suggestion(format!("Did you mean '{}'?", s)),
                        None if self.peek_next_is(TokenType::AtSymbol) || self.peek_next_is(TokenType::String) => {
                            error = error.with_suggestion(format!(
                                "Drums: {}. To use your own sound, declare it first: sample {} = \"file.wav\"",
                                drum_name_list().join(", "),
                                lexeme
                            ));
                        }
                        None => {}
                    }
                    self.report(error);
                    // Carry on as if the suggestion had been written, so one typo
                    // does not cause a string of follow-on errors.
                    if !guess.is_some_and(|s| self.recover_as(chunk, &s)) {
                        self.skip_to_end_of_line();
                    }
                }
            }
            TokenType::Error if self.peek().lexeme == "#" => {
                let line = self.peek().line;
                self.report(
                    Error::new(line, "'#' does not start a comment in salt".to_string()).with_suggestion("Use // for comments".to_string()),
                );
                self.skip_to_end_of_line();
            }
            TokenType::Error if self.peek().lexeme.starts_with('"') => {
                let line = self.peek().line;
                self.report(Error::new(line, "Unterminated string: a closing \" is missing on this line".to_string()));
                self.skip_to_end_of_line();
            }
            TokenType::Error => {
                let token = self.peek();
                let (line, lexeme) = (token.line, token.lexeme);
                let mut error = if looks_like_note(lexeme) {
                    Error::new(line, format!("Invalid note: '{}'", lexeme)).with_suggestion(
                        "Notes are a length (s, e, q, h, w), an optional '.' for dotted, then a scale degree or '_' for a rest: q1, h.3, e_"
                            .to_string(),
                    )
                } else {
                    Error::new(line, format!("Unexpected character(s): '{}'", lexeme))
                };
                if let Some(s) = self.suggest_keyword(lexeme) {
                    error = error.with_suggestion(format!("Did you mean '{}'?", s));
                }
                self.report(error);
                self.advance();
            }
            _ => {
                let token = self.peek();
                let line = token.line;
                let mut error = Error::new(line, format!("Unexpected token: '{}'", token.lexeme));
                if let Some(s) = self.suggest_keyword(token.lexeme) {
                    error = error.with_suggestion(format!("Did you mean '{}'?", s));
                }
                self.report(error);
                self.skip_to_end_of_line();
            }
        }
    }

    /// `@salt 1`: the language version the song is written in, checked against the
    /// version this salt reads.
    fn parse_version_line(&mut self) {
        let line = self.advance().line as u64; // '@'
        self.advance(); // 'salt'
        let version = if self.check(TokenType::Number) { self.advance().lexeme.parse::<f64>().ok() } else { None };
        let current = crate::scanner::LANGUAGE_VERSION as f64;
        match version {
            Some(v) if v == current => {}
            Some(v) if v > current => self.error_at(
                line,
                format!("This song is written for salt version {}, but this salt reads version {}: update salt", v, current),
            ),
            _ => self.error_at(line, format!("Unknown salt version: the first line should be '@salt {}'", current)),
        }
        self.end_statement("the version line");
    }

    fn peek_next_lexeme(&self) -> Option<&str> {
        self.tokens.get(self.current + 1).map(|t| t.lexeme)
    }

    /// `key D minor`, `key F# dorian`, `key Bb major` (the same as `scale`).
    fn parse_key(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // 'key'
        let mut words = Vec::new();
        while !self.is_at_end() && !self.check(TokenType::NewLine) {
            words.push(self.advance().lexeme.to_string());
        }
        let name = key_scale_name(&words);
        if Scale::parse(&name).is_some() {
            chunk.add_scale(&name, line);
        } else {
            self.error_at(
                line,
                format!("Unknown key '{}': write a root and a mode, like: key D minor, key F# dorian, key Bb major", words.join(" ")),
            );
        }
    }

    fn parse_bpm(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'bpm'
        self.match_token(TokenType::Equal);
        let in_section = self.current_section.is_some();
        match self.peek().token_type {
            TokenType::Number => {
                let lexeme = self.advance().lexeme;
                match lexeme.parse::<f64>() {
                    Ok(bpm) if (MIN_BPM..=MAX_BPM).contains(&bpm) => {
                        if in_section {
                            chunk.add_section_bpm(bpm, line);
                        } else {
                            chunk.add_bpm(bpm, line);
                        }
                        self.end_statement("bpm");
                    }
                    _ => self.error_at(line, format!("Invalid BPM '{}': use a number from {} to {}", lexeme, MIN_BPM, MAX_BPM)),
                }
            }
            TokenType::Identifier => {
                let name = self.advance().lexeme;
                chunk.add_get_global(name, line);
                if in_section {
                    chunk.add_section_bpm_from_stack(line);
                } else {
                    chunk.add_bpm_from_stack(line);
                }
                self.end_statement("bpm");
            }
            _ => self.error_at(line, "Expected a number or variable after 'bpm', like: bpm 120".to_string()),
        }
    }

    fn parse_beat_assignment(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'beat'
        self.match_token(TokenType::Equal);
        if let Some(ts) = self.parse_fraction() {
            self.global_time_signature = fraction_values(&ts);
            chunk.add_beat(&ts, line);
            self.end_statement("the time signature");
        } else {
            self.error_at(line, "Expected a time signature after 'beat', like: beat = 4/4".to_string());
        }
    }

    fn parse_time_signature(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'time_signature'
        self.match_token(TokenType::Equal);
        match self.parse_fraction() {
            Some(ts) => {
                if self.current_section.is_some() {
                    self.section_time_signature = Some(fraction_values(&ts));
                    chunk.add_section_time_signature(&ts, line);
                } else {
                    self.global_time_signature = fraction_values(&ts);
                    chunk.add_time_signature(&ts, line);
                }
                self.end_statement("the time signature");
            }
            None => self.error_at(
                line,
                "Expected a time signature after 'time_signature': whole numbers N/M with M = 1, 2, 4, 8, 16 or 32, like: time_signature 3/4".to_string(),
            ),
        }
    }

    /// Parses `N/M` and returns it as a string, or None.
    fn parse_fraction(&mut self) -> Option<String> {
        if !self.check(TokenType::Number) {
            return None;
        }
        let numerator = self.advance().lexeme;
        if !self.match_token(TokenType::Slash) || !self.check(TokenType::Number) {
            return None;
        }
        let denominator = self.advance().lexeme;
        let (n, d) = (numerator.parse::<f64>().ok()?, denominator.parse::<f64>().ok()?);
        let valid_denominator = [1.0, 2.0, 4.0, 8.0, 16.0, 32.0].contains(&d);
        if n.fract() != 0.0 || !(1.0..=32.0).contains(&n) || !valid_denominator {
            return None;
        }
        Some(format!("{}/{}", numerator, denominator))
    }

    fn parse_division(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'division'
        self.match_token(TokenType::Equal);
        match self.parse_whole_number(1.0, 256.0) {
            Some(division) => {
                if self.current_section.is_some() {
                    chunk.add_section_division(division, line);
                } else {
                    chunk.add_division(division, line);
                }
                self.end_statement("division");
            }
            None => self.error_at(line, "Expected a whole number of steps per bar (1-256) after 'division', like: division 8".to_string()),
        }
    }

    fn parse_loop_statement(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'loop'
        match self.parse_whole_number(1.0, MAX_REPEATS) {
            Some(amount) => {
                if self.current_section.is_some() {
                    chunk.add_loop(amount, line);
                } else {
                    // Outside a section, `loop N` repeats the whole song.
                    self.song_loops = amount as usize;
                    chunk.add_loop_amount(amount, line);
                }
                self.end_statement("loop");
            }
            None => self.error_at(line, format!("Expected a whole number from 1 to {} after 'loop', like: loop 4", MAX_REPEATS)),
        }
    }

    /// A whole number in `min..=max`, or None (the token is consumed either way).
    fn parse_whole_number(&mut self, min: f64, max: f64) -> Option<f64> {
        if !self.check(TokenType::Number) {
            return None;
        }
        let value = self.advance().lexeme.parse::<f64>().ok()?;
        (value.fract() == 0.0 && (min..=max).contains(&value)).then_some(value)
    }

    fn parse_section_declaration(&mut self, chunk: &mut Chunk) {
        self.section_token = self.current;
        let line = self.advance().line; // consume 'section'
        let Some(name) = self.take_name() else {
            let found = self.peek().lexeme.trim().to_string();
            let found = if found.is_empty() { "nothing".to_string() } else { format!("'{}'", found) };
            self.error_at(line as u64, format!("Expected a section name after 'section' (letters, digits and _), found {}", found));
            self.skip_to_end_of_line();
            // Still parse the body as a section, so its lines are not misreported.
            self.current_section = Some(format!("<unnamed section on line {}>", line));
            self.section_start_line = line;
            self.section_time_signature = None;
            self.last_voice = None;
            return;
        };

        if let Some(open) = self.current_section.clone() {
            self.check_ramps();
            self.current_section = None;
            self.report(
                Error::new(line, format!("Section '{}' starts before section '{}' was closed", name, open))
                    .with_suggestion("Add 'end_section' before starting a new section".to_string()),
            );
            chunk.add_end_section(line as u64);
        }
        self.section_lines.clear();
        self.section_ramps.clear();
        if self.defined_sections.contains(&name) {
            self.error_at(line as u64, format!("Section '{}' is defined twice", name));
        } else {
            self.defined_sections.push(name.clone());
        }

        chunk.add_section(&name, line as u64);
        self.current_section = Some(name);
        self.section_start_line = line;
        self.section_time_signature = None;
        self.last_voice = None;
        self.end_statement("the section name");
    }

    fn parse_end_section(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line; // consume 'end_section'
        if self.current_section.is_some() {
            self.check_ramps();
        }
        if self.current_section.take().is_none() {
            self.error_at(line as u64, "'end_section' without a matching 'section'".to_string());
            return;
        }
        self.section_time_signature = None;
        // A closed section's lines cannot be carried on (`then` or a wrapped line after it).
        self.last_voice = None;
        self.wrap_from = None;
        chunk.add_end_section(line as u64);
        self.end_statement("'end_section'");
    }

    fn parse_play_section(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line; // consume 'play'
        if let Some(open) = &self.current_section {
            let message = format!("'play' inside section '{}'; close the section with 'end_section' first", open);
            self.error_at(line as u64, message);
        }
        let mut saw_name = false;
        while !self.is_at_end() && !self.check(TokenType::NewLine) {
            match self.peek().token_type {
                _ if is_name(self.peek()) => {
                    let name = self.advance().lexeme.to_string();
                    saw_name = true;
                    let mut times = 1usize;
                    if self.match_token(TokenType::Star) {
                        match self.parse_whole_number(1.0, MAX_REPEATS) {
                            Some(n) => times = n as usize,
                            None => self.error_at(
                                line as u64,
                                format!("Expected a whole repeat count from 1 to {} after '{}*', like: {}*2", MAX_REPEATS, name, name),
                            ),
                        }
                    }
                    if self.defined_sections.contains(&name) {
                        // Past the limit the song is refused (see `parse`): stop writing them out.
                        for _ in 0..times.min((MAX_SECTION_PLAYS + 1).saturating_sub(self.play_entries)) {
                            chunk.add_play_section(&name, line as u64);
                        }
                        self.play_entries = self.play_entries.saturating_add(times);
                    } else {
                        let mut error = Error::new(line, format!("Undefined section: '{}'", name));
                        if let Some(s) = closest_match(&name, self.defined_sections.iter().map(|s| s.as_str())) {
                            error = error.with_suggestion(format!("Did you mean '{}'?", s));
                        } else if self.defined_sections.is_empty() {
                            error = error.with_suggestion("Define it first: section name ... end_section".to_string());
                        }
                        self.report(error);
                    }
                }
                TokenType::Comma => {
                    self.advance();
                }
                _ => {
                    let lexeme = self.advance().lexeme;
                    self.error_at(line as u64, format!("Unexpected '{}' in play list", lexeme));
                }
            }
        }
        if !saw_name {
            self.error_at(line as u64, "Expected section names after 'play', like: play intro, verse".to_string());
        }
    }

    fn parse_instrument_notes(&mut self, chunk: &mut Chunk, instrument: &str) {
        self.hit_layer_open = false;
        self.hit_line_open = false;
        self.parse_instrument_notes_inner(chunk, instrument);
        self.line_settings = false;
        if self.hit_layer_open {
            self.hit_layer_open = false;
            chunk.add_hit_layer(-1.0, self.previous().line as u64);
        }
        if self.hit_line_open {
            self.hit_line_open = false;
            chunk.add_hit_line(false, self.previous().line as u64);
        }
    }

    fn parse_instrument_notes_inner(&mut self, chunk: &mut Chunk, instrument: &str) {
        let line = self.advance().line; // consume instrument name
        if self.current_section.is_none() {
            self.error_at(line as u64, format!("'{}' must be inside a section (section name ... end_section)", instrument));
            self.skip_to_end_of_line();
            return;
        }
        self.section_lines.insert(instrument.to_string());
        if !self.parse_drum_line_settings(chunk, line as u64) {
            return;
        }
        // `kick layer 2 "x..."`: this line's hits belong to intensity layer 2.
        if self.peek().lexeme == "layer" {
            self.advance();
            let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>().ok()).flatten();
            match value {
                Some(layer) if (0.0..=9.0).contains(&layer) && layer.fract() == 0.0 => {
                    chunk.add_hit_layer(layer, line as u64);
                    self.hit_layer_open = true;
                }
                _ => {
                    self.error_at(
                        line as u64,
                        format!(
                            "Expected an intensity layer from 0 to 9 after '{} layer', like: {} layer 2 \"x...\"",
                            instrument, instrument
                        ),
                    );
                    self.skip_to_end_of_line();
                    return;
                }
            }
        }
        if !self.parse_drum_line_settings(chunk, line as u64) {
            return;
        }
        let starts_pattern = self.check(TokenType::String)
            || (is_name(self.peek()) && matches!(self.phrases.get(self.peek().lexeme), Some(Phrase::Drums(_))));
        if starts_pattern {
            // Patterns and pattern phrases chain bar after bar: kick verse*3 fill
            let mut bars: Vec<String> = Vec::new();
            let first_pattern_token = self.current;
            let mut pattern_tokens = 0;
            loop {
                if self.check(TokenType::String) {
                    pattern_tokens += 1;
                    let bar = self.advance().lexeme.trim_matches('"').to_string();
                    if !self.drum_budget(line as u64, bar.len()) {
                        self.skip_to_end_of_line();
                        return;
                    }
                    bars.push(bar);
                } else if is_name(self.peek()) && !self.check(TokenType::NewLine) {
                    let name = self.peek().lexeme.to_string();
                    match self.phrases.get(&name).cloned() {
                        Some(Phrase::Drums(p)) => {
                            self.advance();
                            let (_, times) = self.phrase_modifiers(line as u64, &name);
                            if !self.drum_budget(line as u64, p.len().max(1).saturating_mul(times)) {
                                self.skip_to_end_of_line();
                                return;
                            }
                            for _ in 0..times {
                                bars.push(p.clone());
                            }
                        }
                        Some(Phrase::Notes(..)) => {
                            self.error_at(line as u64, format!("'{}' is a melody phrase, not a drum pattern", name));
                            self.skip_to_end_of_line();
                            return;
                        }
                        None => break,
                    }
                } else if self.check(TokenType::Star) {
                    // repeat the pattern just before: "x..." * 3
                    self.advance();
                    match (self.parse_whole_number(1.0, 64.0), bars.last().cloned()) {
                        (Some(n), Some(last)) => {
                            if !self.drum_budget(line as u64, last.len().max(1).saturating_mul(n as usize - 1)) {
                                self.skip_to_end_of_line();
                                return;
                            }
                            for _ in 1..n as usize {
                                bars.push(last.clone());
                            }
                        }
                        _ => self.error_at(line as u64, "Expected a repeat count after '*', like: \"x...\"*4".to_string()),
                    }
                } else {
                    break;
                }
            }
            let pattern = bars.join("|");
            // When the pattern is one literal string, errors can point at the bad step.
            let origin = (pattern_tokens == 1 && bars.len() == 1)
                .then(|| self.span_of(&self.tokens[first_pattern_token]))
                .flatten()
                .map(|(c, _)| c + 1);
            self.emit_drum_pattern(chunk, instrument, &pattern, line, origin);
            self.end_statement("the drum pattern");
            return;
        }

        if !self.match_token(TokenType::AtSymbol) {
            self.error_at(
                line as u64,
                format!("Expected '@' or a pattern after '{}', like: {} @ 1, 3  or  {} \"x...x...\"", instrument, instrument, instrument),
            );
            self.skip_to_end_of_line();
            return;
        }

        let mut beats: Vec<f64> = Vec::new();
        loop {
            if !self.check(TokenType::Number) {
                let found = self.peek().lexeme.trim().to_string();
                let what = if found.is_empty() { "end of line".to_string() } else { format!("'{}'", found) };
                self.error_at(line as u64, format!("Expected a beat number after '{} @', found {}", instrument, what));
                self.skip_to_end_of_line();
                return;
            }
            let start = self.advance().lexeme.parse::<f64>().unwrap_or(0.0);
            if self.match_token(TokenType::Colon) {
                match self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>()) {
                    Some(Ok(end)) if end >= start && end - start <= MAX_BEATS_PER_LINE && end > MAX_HIT_BEAT => {
                        // Far out, adding 1 no longer moves the beat: refuse before counting.
                        self.error_at(
                            line as u64,
                            format!("Beat {} is too far: beats go up to {}", fmt_number(end), fmt_number(MAX_HIT_BEAT)),
                        );
                        self.skip_to_end_of_line();
                        return;
                    }
                    Some(Ok(end)) if end >= start && end - start <= MAX_BEATS_PER_LINE => {
                        if !self.drum_budget(line as u64, (end - start) as usize + 1) {
                            self.skip_to_end_of_line();
                            return;
                        }
                        let mut beat = start;
                        while beat <= end + 1e-9 {
                            beats.push(beat);
                            beat += 1.0;
                        }
                    }
                    Some(Ok(end)) if end >= start => {
                        self.error_at(line as u64, format!("Range {}:{} is too long (at most {} beats)", start, end, MAX_BEATS_PER_LINE));
                        self.skip_to_end_of_line();
                        return;
                    }
                    _ => {
                        self.error_at(line as u64, "Expected a range like 1:4 (start must not be after end)".to_string());
                        self.skip_to_end_of_line();
                        return;
                    }
                }
            } else {
                if !self.drum_budget(line as u64, 1) {
                    self.skip_to_end_of_line();
                    return;
                }
                beats.push(start);
            }
            if !(self.match_token(TokenType::Comma) || self.match_token(TokenType::Ampersand)) {
                break;
            }
        }
        if self.check(TokenType::Number) {
            let next = self.peek().lexeme;
            let message = format!("Missing comma before '{}'", next);
            let mut error =
                Error::new(line, message).with_suggestion(format!("Separate beats with commas, like: {} @ 1, {}", instrument, next));
            if let Some((column, length)) = self.span_of(self.peek()) {
                error = error.at(column, length).with_label("add a comma before this");
            }
            self.report(error);
            self.skip_to_end_of_line();
            return;
        }
        self.end_statement("the beat list");

        for beat in beats {
            if beat < 1.0 {
                self.error_at(line as u64, format!("Beat {} is invalid: beats start at 1", beat));
                continue;
            }
            if beat > MAX_HIT_BEAT {
                self.error_at(line as u64, format!("Beat {} is too far: beats go up to {}", fmt_number(beat), fmt_number(MAX_HIT_BEAT)));
                continue;
            }
            match instrument {
                "kick" => {
                    chunk.add_kick(beat, line as u64);
                }
                "snare" => {
                    chunk.add_snare(beat, line as u64);
                }
                "hihat" => {
                    chunk.add_hihat(beat, line as u64);
                }
                other => {
                    chunk.add_hit(other, beat, line as u64);
                }
            }
        }
    }

    /// Drum pattern string: one character per step, `|` between bars.
    /// x = hit, X = accent, o = ghost note, . or - = rest.
    fn emit_drum_pattern(&mut self, chunk: &mut Chunk, instrument: &str, pattern: &str, line: usize, origin: Option<usize>) {
        let bars: Vec<&str> = pattern.split('|').map(str::trim).filter(|b| !b.is_empty()).collect();
        if bars.is_empty() {
            self.error_at(line as u64, format!("Empty drum pattern for '{}'", instrument));
            return;
        }
        for (bar_index, bar) in bars.iter().enumerate() {
            let steps: Vec<char> = bar.chars().filter(|c| !c.is_whitespace()).collect();
            let division = steps.len() as f64;
            for (step, c) in steps.iter().enumerate() {
                let gain = match c {
                    'x' => 1.0,
                    'X' => 1.35,
                    'o' => 0.45,
                    '.' | '-' | '_' => continue,
                    other => {
                        let mut error = Error::new(line, format!("Unknown step '{}' in a drum pattern", other))
                            .with_suggestion("Steps are x (hit), X (accent), o (ghost note) and . (rest); | separates bars".to_string());
                        if let (Some(start), Some(k)) = (origin, pattern.chars().position(|c| c == *other)) {
                            error = error.at(start + k, 1).with_label("not a drum step");
                        }
                        self.report(error);
                        return;
                    }
                };
                let beat = bar_index as f64 * division + step as f64 + 1.0;
                chunk.add_hit_full(instrument, beat, Some(division), gain, line as u64);
            }
        }
        chunk.add_pattern_bars(instrument, bars.len(), line as u64);
    }

    /// A drum line's own settings, before its pattern: `snare volume 0.8 pan 0.2 crush 0.3
    /// reverb 0.5 "..."` (`layer` is read apart). False after an error (the line is skipped).
    fn parse_drum_line_settings(&mut self, chunk: &mut Chunk, line: u64) -> bool {
        while self.check(TokenType::Identifier) && DRUM_LINE_SETTINGS.contains(&self.peek().lexeme) && self.peek().lexeme != "layer" {
            if !self.hit_line_open {
                chunk.add_hit_line(true, line);
                self.hit_line_open = true;
            }
            let word = self.peek().lexeme;
            self.line_settings = true;
            let errors_before = self.error_reporter.count();
            self.parse_voice_setting(chunk, word);
            self.line_settings = false;
            if self.error_reporter.count() > errors_before {
                self.skip_to_end_of_line();
                return false;
            }
        }
        true
    }

    /// `synth [@] notes...`: one melodic voice. Each synth line starts at the
    /// beginning of the section, so several synth lines play together.
    fn parse_synth_notes(&mut self, chunk: &mut Chunk) {
        let indent = self.indent_of(self.peek()).unwrap_or(1);
        let first = self.advance(); // 'synth' or an instrument name like 'bass'
        let line = first.line;
        let first_lexeme = first.lexeme;
        let instrument = (first.token_type == TokenType::Identifier || first.lexeme == "808").then_some(first.lexeme);
        let parent = match &self.current_section {
            Some(p) => p.clone(),
            None => {
                let message = format!("'{}' must be inside a section (section name ... end_section)", first_lexeme);
                self.error_at(line as u64, message);
                self.skip_to_end_of_line();
                return;
            }
        };
        if let Some(name) = instrument {
            self.section_lines.insert(name.to_string());
        }
        let count = self.synth_counts.entry(parent.clone()).or_insert(0);
        *count += 1;
        // '~' cannot appear in a section name, so this never collides with one.
        let voice = format!("{}~{}", parent, count);
        chunk.add_section(&voice, line as u64);
        self.last_voice = Some(voice.clone());
        // Settings read from here to the notes belong to this line (`reverb` is its send).
        self.line_settings = true;
        if let Some(wave) = instrument {
            chunk.add_wave(wave, line as u64);
            self.apply_instrument_defaults(chunk, wave);
        }

        // Optional per-voice settings: synth bell octave 5 volume 0.6 @ ...
        // Anything else is left for the note reader (notes, phrases, or an error there).
        while self.check(TokenType::Identifier) || (self.check(TokenType::Number) && self.peek().lexeme == "808") {
            let word = self.peek().lexeme;
            // A phrase named like a setting is the setting when a value follows it
            // (`piano volume 0.5`), and the phrase otherwise (`piano volume`).
            let value_follows = self.tokens.get(self.current + 1).is_some_and(|t| {
                t.token_type == TokenType::Number || (t.lexeme.starts_with('-') && t.lexeme[1..].starts_with(|c: char| c.is_ascii_digit()))
            });
            if self.phrases.contains_key(word) && !(LINE_SETTINGS.contains(&word) && value_follows) {
                break;
            } else if Wave::parse(word).is_some() || self.instrument_names.contains(word) {
                self.advance();
                chunk.add_wave(word, line as u64);
                self.apply_instrument_defaults(chunk, word);
            } else if LINE_SETTINGS.contains(&word) {
                self.parse_voice_setting(chunk, word);
            } else {
                break;
            }
        }
        self.line_settings = false;
        if !self.match_token(TokenType::AtSymbol) {
            self.match_token(TokenType::Colon);
        }

        let errors_before = self.error_reporter.count();
        let notes = self.parse_notes_until_end_of_line(chunk);
        if notes == 0 && self.error_reporter.count() == errors_before {
            let name = instrument.unwrap_or("synth");
            self.error_at(line as u64, format!("Expected notes after '{}', like: {} q1 q3 h5", name, name));
        }
        chunk.add_end_section(line as u64);
        self.wrap_from = Some((self.current, indent));
    }

    /// `brief ... end_brief`: what the song was asked to be. The music does not read it
    /// (`crate::brief` does), so it is skipped here.
    fn skip_brief(&mut self) {
        let line = self.advance().line; // 'brief'
        if self.current_section.is_some() {
            self.error_at(line as u64, "A brief goes at the top of the song, outside sections".to_string());
        }
        while !self.is_at_end() {
            let token = self.advance();
            if token.token_type == TokenType::Identifier && token.lexeme == "end_brief" {
                return;
            }
        }
    }

    /// A rule statement (`on hit: stinger thud`, `choose ... end`): left for
    /// [`crate::rules`], which reads it from the source. Inside a section it is an error.
    fn skip_rule_statement(&mut self) {
        let (line, word) = (self.peek().line, self.peek().lexeme.to_string());
        let lines: Vec<&str> = self.source.lines().collect();
        let start = line.saturating_sub(1).min(lines.len().saturating_sub(1));
        let end = if lines.is_empty() { 0 } else { crate::rules::statement_end(&lines, start) };
        if let Some(section) = self.current_section.clone() {
            let mut error = Error::new(line, format!("'{}' belongs to the whole song: write it outside section '{}'", word, section));
            if let Some((column, length)) = self.span_of(self.peek()) {
                error = error.at(column, length);
            }
            self.report(error);
        } else {
            self.rule_ranges.push((start, end));
        }
        while !self.is_at_end() && self.peek().line <= end + 1 {
            self.advance();
        }
    }

    /// `then notes...`: continue the previous instrument line where it stopped.
    fn parse_then(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line; // consume 'then'
        if self.current_section.is_none() {
            self.error_at(line as u64, "'then' must be inside a section, after the instrument line it continues".to_string());
            self.skip_to_end_of_line();
            return;
        }
        let Some(voice) = self.last_voice.clone() else {
            self.error_at(line as u64, "'then' continues an instrument line, but there is none before it in this section".to_string());
            self.skip_to_end_of_line();
            return;
        };
        self.continue_voice(chunk, &voice, line, "Expected notes after 'then'");
    }

    /// The notes of a `then` line, or of a wrapped line, added to instrument line `voice`.
    fn continue_voice(&mut self, chunk: &mut Chunk, voice: &str, line: usize, nothing: &str) {
        chunk.add_section(voice, line as u64);
        let errors_before = self.error_reporter.count();
        if self.continue_notes_to_end_of_line(chunk) == 0 && self.error_reporter.count() == errors_before {
            self.error_at(line as u64, nothing.to_string());
        }
        chunk.add_end_section(line as u64);
        if let Some((_, indent)) = self.wrap_from {
            self.wrap_from = Some((self.current, indent));
        }
    }

    /// A line of notes straight after an instrument line (or its `then` and wrapped lines),
    /// indented further than the instrument's name: it carries that line on.
    fn wrapped_voice(&self) -> Option<String> {
        let (after, indent) = self.wrap_from?;
        let voice = self.last_voice.clone()?;
        let between = self.tokens.get(after..self.current)?;
        if !between.iter().all(|t| matches!(t.token_type, TokenType::NewLine | TokenType::Whitespace | TokenType::Tab)) {
            return None;
        }
        let column = self.indent_of(self.peek())?;
        (column > indent && self.peek().line > self.tokens.get(after.checked_sub(1)?)?.line).then_some(voice)
    }

    /// Count a phrase expansion (`times` copies of tokens `from..to`) against the song's budget.
    /// False, with one error, once phrases have expanded too far.
    fn phrase_budget(&mut self, line: u64, from: usize, to: usize, times: usize) -> bool {
        self.phrase_work = self.phrase_work.saturating_add(to.saturating_sub(from).max(1).saturating_mul(times));
        if self.phrase_work <= MAX_PHRASE_WORK {
            return true;
        }
        if !self.phrase_work_reported {
            self.phrase_work_reported = true;
            self.error_at(line, "Phrases expand to too many notes (phrases inside phrases multiply): write fewer repeats".to_string());
        }
        false
    }

    /// Count `steps` drum steps written out (pattern characters, `@` beats) against the song's
    /// budget. False, with one error, once patterns have been repeated too far.
    fn drum_budget(&mut self, line: u64, steps: usize) -> bool {
        self.drum_steps = self.drum_steps.saturating_add(steps);
        if self.drum_steps <= MAX_DRUM_STEPS {
            return true;
        }
        if !self.drum_steps_reported {
            self.drum_steps_reported = true;
            self.error_at(line, format!("Drum patterns repeat to more than {} steps: write fewer repeats", MAX_DRUM_STEPS));
        }
        false
    }

    /// Whether the next token can start a line of notes: a note, a bar line, a slide, a
    /// hairpin, a dynamic mark or a phrase name (not one named like a setting or a statement,
    /// which an indented line may also start with).
    fn starts_note_item(&self) -> bool {
        match self.peek().token_type {
            TokenType::Note
            | TokenType::Pipe
            | TokenType::Tilde
            | TokenType::Less
            | TokenType::Greater
            | TokenType::BraceLeft
            | TokenType::BracketLeft => true,
            TokenType::Identifier => {
                let word = self.peek().lexeme.trim_end_matches(':');
                let other = CONTEXTUAL_KEYWORDS.contains(&word)
                    || LINE_SETTINGS.contains(&word)
                    || matches!(word, "then" | "end" | "section" | "play" | "phrase")
                    || self.instrument_names.contains(word)
                    || self.sample_names.contains(word);
                DYNAMICS.iter().any(|(d, _)| *d == word) || (self.phrases.contains_key(word) && !other)
            }
            _ => false,
        }
    }

    /// The column a token starts at, counting a tab as reaching the next multiple of four
    /// (so a line indented with tabs wraps like one indented with spaces).
    fn indent_of(&self, token: &Token) -> Option<usize> {
        let (column, _) = self.span_of(token)?;
        let line_start = *self.line_starts.get(token.line.checked_sub(1)?)?;
        let before: String = self.source[line_start..].chars().take(column - 1).collect();
        Some(before.chars().fold(0, |at, c| if c == '\t' { at / 4 * 4 + 4 } else { at + 1 }) + 1)
    }

    /// A line of bare notes inside a section: they continue where the previous
    /// melody line left off.
    fn parse_melody_line(&mut self, chunk: &mut Chunk) {
        if let Some(voice) = self.wrapped_voice() {
            let line = self.peek().line;
            self.continue_voice(chunk, &voice, line, "Expected notes");
            return;
        }
        if self.current_section.is_none() {
            let line = self.peek().line;
            self.error_at(line as u64, "Notes must be inside a section".to_string());
            self.skip_to_end_of_line();
            return;
        }
        self.parse_notes_until_end_of_line(chunk);
    }

    /// Parses notes (with optional `& degree` chord tones and phrase names)
    /// up to the end of the line. Returns how many notes were read.
    fn parse_notes_until_end_of_line(&mut self, chunk: &mut Chunk) -> usize {
        self.bar_length = 0.0;
        self.bar_number = 1;
        self.bar_start = None;
        self.bar_poisoned = false;
        // The dynamic a hairpin starts from carries on into `then` and wrapped lines,
        // as the voice's loudness does.
        self.line_dynamic = 80.0;
        self.continue_notes_to_end_of_line(chunk)
    }

    /// Like [`Self::parse_notes_until_end_of_line`], for a `then` line: a bar the line
    /// before left open carries on into this one.
    fn continue_notes_to_end_of_line(&mut self, chunk: &mut Chunk) -> usize {
        self.glide_pending = false;
        self.hairpin = None;
        self.last_length = None;
        let count = self.parse_note_items(chunk, None, 0, 0);
        if let Some((direction, line, _)) = self.hairpin.take() {
            let (mark, example) = if direction > 0 { ("<", "p < q1 q3 q5 h8 f") } else { (">", "f > q8 q5 q3 h1 p") };
            self.report(
                Error::new(line, format!("The hairpin '{}' needs a dynamic mark after its notes to say where it ends", mark))
                    .with_suggestion(format!("End it on the same line, like: {}", example)),
            );
        }
        if self.glide_pending && self.defining_phrase {
            // A phrase may end in '~': it slides into whatever follows where it is used.
            self.glide_pending = false;
        } else if self.glide_pending {
            self.glide_pending = false;
            let line = self.previous().line;
            self.report(
                Error::new(line, "'~' slides into the next note, but no note follows on this line".to_string())
                    .with_suggestion("Put the note to slide to right after it, like: q1 ~ q5".to_string()),
            );
        }
        count
    }

    /// Note items until the end of the line, or until token `end` when
    /// expanding a phrase. `transpose` moves every degree.
    fn parse_note_items(&mut self, chunk: &mut Chunk, end: Option<usize>, transpose: i32, depth: usize) -> usize {
        let mut count = 0;
        loop {
            let done = match end {
                Some(e) => self.current >= e,
                None => self.is_at_end() || self.check(TokenType::NewLine),
            };
            if done {
                break;
            }
            match self.peek().token_type {
                TokenType::Pipe => {
                    let pipe = self.current;
                    let line = self.advance().line as u64;
                    self.check_bar(line, pipe);
                }
                TokenType::BraceLeft | TokenType::BracketLeft => {
                    if self.bar_length == 0.0 && self.bar_start.is_none() {
                        self.bar_start = Some(self.current);
                    }
                    let line = self.peek().line as u64;
                    match self.last_length {
                        Some((code, dotted)) => {
                            self.bar_length += length_beats(code, dotted);
                            self.parse_chord_group(chunk, code, dotted, transpose, line);
                            count += 1;
                        }
                        None => {
                            self.error_at(
                                line,
                                "This chord has no length, and no note before it on the line gives one: write it like q{Dm7}".to_string(),
                            );
                            self.skip_chord_group();
                        }
                    }
                }
                TokenType::Note if self.peek().note_info.as_ref().is_some_and(|n| n.chord_follows) => {
                    if self.bar_length == 0.0 && self.bar_start.is_none() {
                        self.bar_start = Some(self.current);
                    }
                    let token = self.advance();
                    let line = token.line as u64;
                    let info = token.note_info.clone().unwrap();
                    let code = length_code(&info.note_type);
                    self.last_length = Some((code, info.is_dotted));
                    self.bar_length += length_beats(code, info.is_dotted);
                    self.parse_chord_group(chunk, code, info.is_dotted, transpose, line);
                    count += 1;
                }
                TokenType::Note => {
                    if self.bar_length == 0.0 && self.bar_start.is_none() {
                        self.bar_start = Some(self.current);
                    }
                    let is_rest = self.peek().note_info.as_ref().is_some_and(|n| n.is_rest);
                    let carried = self.peek().note_info.as_ref().is_some_and(|n| n.carried);
                    let (code, dotted) = if carried {
                        match self.last_length {
                            Some(length) => length,
                            None => {
                                let line = self.peek().line as u64;
                                let lexeme = self.peek().lexeme.to_string();
                                self.bar_poisoned = true;
                                self.error_at(line, format!("'{}' has no length, and no note before it on the line gives one: write the first note's length, like q{}", lexeme, lexeme));
                                self.advance();
                                continue;
                            }
                        }
                    } else {
                        let info = self.peek().note_info.as_ref().unwrap();
                        (length_code(&info.note_type), info.is_dotted)
                    };
                    self.last_length = Some((code, dotted));
                    self.bar_length += length_beats(code, dotted);
                    self.parse_note_with_length(chunk, transpose, code, dotted);
                    count += 1;
                    while self.check(TokenType::Ampersand) {
                        let line = self.advance().line as u64;
                        if is_rest {
                            self.error_at(line, "A rest cannot be part of a chord".to_string());
                        }
                        let note_name =
                            self.check(TokenType::Note) && self.peek().note_info.as_ref().is_some_and(|n| n.carried && n.midi.is_some());
                        if note_name {
                            let origin = self.current + 1;
                            let midi = self.advance().note_info.as_ref().and_then(|n| n.midi).unwrap();
                            chunk.add_chord_note_ex(midi, 0, 1, transpose, origin, line);
                            continue;
                        }
                        let next_is_note = self.check(TokenType::Note);
                        let degree_token = self.current;
                        match self.parse_chord_degree() {
                            Some((degree, accidental)) => match transposed(degree as i32, transpose) {
                                Some(d) => {
                                    chunk.add_chord_note_ex(d, accidental, 0, transpose, degree_token + 1, line);
                                }
                                None => self.error_at(line, format!("Chord tone {} moved by {} leaves the range -120 to 120", degree, transpose)),
                            },
                            None if next_is_note => {
                                self.bar_poisoned = true;
                                let span = self.span_of(self.peek());
                                let lexeme = self.advance().lexeme;
                                let degree: String = lexeme.chars().skip(1).filter(|c| *c != '.').collect();
                                let mut error = Error::new(line as usize, "Chord tones are scale degrees without a length".to_string())
                                    .with_suggestion(format!("Write '& {}' instead of '& {}': the chord tone takes the note's length", degree, lexeme));
                                if let Some((column, length)) = span {
                                    error = error.at(column, length).with_label(format!("write {} here", degree));
                                }
                                self.report(error);
                            }
                            None => self.error_at(
                                line,
                                "Expected a scale degree (a whole number 0-120) after '&', like: q1 & 3 & 5 (add s or b for sharp/flat: & 7b)".to_string(),
                            ),
                        }
                    }
                }
                TokenType::Tilde => {
                    let line = self.advance().line;
                    if self.glide_pending {
                        self.report(Error::new(line, "Two '~' in a row: a slide goes from one note to the next".to_string()));
                    } else if count == 0 && end.is_none() {
                        self.report(
                            Error::new(line, "'~' needs a note before it to slide from".to_string())
                                .with_suggestion("Write it between two notes, like: q1 ~ q5".to_string()),
                        );
                    } else {
                        self.glide_pending = true;
                    }
                }
                TokenType::Comma | TokenType::Whitespace | TokenType::Tab => {
                    self.advance();
                }
                TokenType::Less | TokenType::Greater => {
                    let direction = if self.check(TokenType::Less) { 1 } else { -1 };
                    let span = self.span_of(self.peek());
                    let line = self.advance().line;
                    if self.hairpin.is_some() {
                        let mut error =
                            Error::new(line, "A hairpin is already open: end it with a dynamic mark before starting another".to_string())
                                .with_suggestion("Like: p < q1 q3 f > q5 q1 p".to_string());
                        if let Some((column, length)) = span {
                            error = error.at(column, length);
                        }
                        self.report(error);
                    } else {
                        self.hairpin = Some((direction, line, self.line_dynamic));
                        chunk.add_hairpin(direction as f64, line as u64);
                    }
                }
                _ if is_name(self.peek()) && dynamic_velocity(self.peek().lexeme).is_some() => {
                    let span = self.span_of(self.peek());
                    let token = self.advance();
                    let (line, mark) = (token.line, token.lexeme.to_string());
                    let velocity = dynamic_velocity(&mark).unwrap();
                    if let Some((direction, _, from)) = self.hairpin.take() {
                        let wrong = (direction > 0 && velocity <= from) || (direction < 0 && velocity >= from);
                        if wrong {
                            let (what, fix) = if direction > 0 {
                                ("'<' (getting louder)", "a louder mark, or use '>' to get softer")
                            } else {
                                ("'>' (getting softer)", "a softer mark, or use '<' to get louder")
                            };
                            let mut error = Error::new(
                                line,
                                format!(
                                    "The hairpin {} ends at '{}', which is not {}",
                                    what,
                                    mark,
                                    if direction > 0 { "louder" } else { "softer" }
                                ),
                            )
                            .with_suggestion(format!("End it with {}", fix));
                            if let Some((column, length)) = span {
                                error = error.at(column, length).with_label("hairpin ends here".to_string());
                            }
                            self.report(error);
                        }
                    }
                    self.line_dynamic = velocity;
                    chunk.add_dynamic(velocity, line as u64);
                    // A mark may be written as a label: `mf: call answer`.
                    self.match_token(TokenType::Colon);
                }
                _ if is_name(self.peek()) && self.phrases.contains_key(self.peek().lexeme) => {
                    if self.bar_length == 0.0 && self.bar_start.is_none() {
                        self.bar_start = Some(self.current);
                    }
                    let line = self.peek().line as u64;
                    let use_token = self.current;
                    let name = self.advance().lexeme.to_string();
                    let (shift, times) = self.phrase_modifiers(line, &name);
                    match self.phrases.get(&name).cloned() {
                        Some(Phrase::Notes(from, to)) if depth < 8 && !self.phrase_budget(line, from, to, times) => {}
                        Some(Phrase::Notes(from, to)) if depth < 8 => {
                            let outer_length = self.last_length;
                            // Mistakes the phrase's notes make here are this line's.
                            let outermost = self.phrase_use.is_none();
                            let code_start = chunk.get_code_length();
                            if outermost {
                                self.phrase_use = Some((name.clone(), use_token, line as usize));
                            }
                            for _ in 0..times {
                                let resume = self.current;
                                self.current = from;
                                self.last_length = None;
                                count += self.parse_note_items(chunk, Some(to), transpose + shift, depth + 1);
                                self.current = resume;
                            }
                            if outermost {
                                self.phrase_use = None;
                                chunk.mark_phrase_use(code_start, line, &name);
                            }
                            self.last_length = outer_length;
                        }
                        Some(Phrase::Notes(..)) => {
                            self.error_at(line, format!("Phrase '{}' uses itself (or phrases nest too deeply)", name));
                        }
                        Some(Phrase::Drums(_)) => {
                            self.error_at(line, format!("'{}' is a drum pattern; use it on a drum line, like: kick {}", name, name));
                        }
                        None => {}
                    }
                }
                TokenType::Error => {
                    // Let the statement parser report it with a helpful message.
                    self.bar_poisoned = true;
                    self.parse_statement(chunk);
                    // It skips past the end of the line: the next line is not part of this one.
                    if self.current > 0 && self.previous().token_type == TokenType::NewLine {
                        self.current -= 1;
                    }
                }
                _ => {
                    self.bar_poisoned = true;
                    let token = self.advance();
                    let (line, lexeme) = (token.line, token.lexeme);
                    let phrase_names: Vec<String> = self.phrases.keys().cloned().collect();
                    let close_phrase = closest_match(lexeme, phrase_names.iter().map(|s| s.as_str()));
                    let hint = if let Some(p) = close_phrase {
                        Some(format!("Did you mean the phrase '{}'?", p))
                    } else if CONTEXTUAL_KEYWORDS.contains(&lexeme) {
                        Some(format!(
                            "Settings go right after the instrument, before the notes: violins {} ... q1 q3. To change it partway, continue on a new line with the instrument again",
                            if lexeme == "octave" { "octave 4" } else if lexeme == "volume" { "volume 0.8" } else if lexeme == "attack" { "attack 0.3" } else { "release 0.1" }
                        ))
                    } else if lexeme == "b" || lexeme == "s" {
                        Some(format!(
                            "To make a chord tone {}, attach it to the number: & 3{}",
                            if lexeme == "s" { "sharp" } else { "flat" },
                            lexeme
                        ))
                    } else if Wave::parse(lexeme).is_some() || drum_name(lexeme).is_some() {
                        Some(format!("Each instrument goes on its own line: start a new line with '{}'", lexeme))
                    } else if lexeme.chars().all(|c| c.is_alphanumeric() || c == '_')
                        && lexeme.chars().next().is_some_and(|c| c.is_alphabetic())
                    {
                        Some(format!("To reuse a melody, define it first: phrase {} = q1 q3 q5 |", lexeme))
                    } else {
                        Some(
                            "Notes are a length (s, e, q, h, w), an optional '.', then a scale degree or '_' for a rest: q1, h.3, e_"
                                .to_string(),
                        )
                    };
                    let mut error = Error::new(line, format!("Unexpected '{}' in a note line", lexeme));
                    if let Some(h) = hint {
                        error = error.with_suggestion(h);
                    }
                    self.current -= 1; // point at the word itself
                    self.report(error);
                    self.current += 1;
                }
            }
        }
        count
    }

    /// Check the bar that a `|` just closed against the time signature.
    fn check_bar(&mut self, line: u64, pipe: usize) {
        if self.bar_length > 0.0 {
            let (n, d) = self.time_signature();
            let expected = quarters_per_bar((n, d));
            // A bar with an error in it has an unknown length: don't pile on.
            if (self.bar_length - expected).abs() > 1e-6 && !self.bar_poisoned {
                let difference = self.bar_length - expected;
                let plural = |x: f64| if x == 1.0 { "" } else { "s" };
                let fix = if difference > 0.0 {
                    format!("Remove {} beat{} from this bar", fmt_number(difference), plural(difference))
                } else {
                    format!("Add {} beat{} to this bar", fmt_number(-difference), plural(-difference))
                };
                let mut error = Error::new(
                    line as usize,
                    format!(
                        "Bar {} is {} beats long, but a {}/{} bar is {} beats (counting quarter notes)",
                        self.bar_number,
                        fmt_number(self.bar_length),
                        fmt_number(n),
                        fmt_number(d),
                        fmt_number(expected)
                    ),
                )
                .with_suggestion(format!("{}. Lengths: w=4, h=2, q=1, e=0.5, s=0.25 beats; a '.' adds half", fix));
                let span = self.bar_start.and_then(|start| self.span_between(start, pipe)).or_else(|| self.span_of(&self.tokens[pipe]));
                if let Some((column, length)) = span {
                    error = error.at(column, length).with_label(format!("{} beats", fmt_number(self.bar_length)));
                }
                self.report(error);
            }
            self.bar_number += 1;
        }
        self.bar_length = 0.0;
        self.bar_start = None;
        self.bar_poisoned = false;
    }

    /// After a phrase name: optional `+N` / `-N` (move by N scale degrees) and `*N` (repeat).
    fn phrase_modifiers(&mut self, line: u64, name: &str) -> (i32, usize) {
        let mut shift = 0;
        let mut times = 1;
        loop {
            if self.check(TokenType::Plus) {
                self.advance();
                match self.parse_whole_number(0.0, 120.0) {
                    Some(n) => shift += n as i32,
                    None => self.error_at(line, format!("Expected a number after '{}+', like: {}+2", name, name)),
                }
            } else if self.check(TokenType::Number) && self.peek().lexeme.starts_with('-') {
                match self.peek().lexeme[1..].parse::<i32>() {
                    Ok(n) if n <= 120 => {
                        self.advance();
                        shift -= n;
                    }
                    _ => break,
                }
            } else if self.check(TokenType::Star) {
                self.advance();
                match self.parse_whole_number(1.0, 64.0) {
                    Some(n) => times = n as usize,
                    None => self.error_at(line, format!("Expected a repeat count from 1 to 64 after '{}*', like: {}*2", name, name)),
                }
            } else {
                break;
            }
        }
        (shift, times)
    }

    /// A chord tone after `&`: a whole number 0-120, optionally followed
    /// directly by `s` (sharp) or `b` (flat), which the scanner reads as a
    /// separate identifier.
    fn parse_chord_degree(&mut self) -> Option<(f64, i8)> {
        if !self.check(TokenType::Number) {
            return None;
        }
        let token = self.advance();
        let (lexeme, end) = (token.lexeme, token.lexeme.as_ptr() as usize + token.lexeme.len());
        let degree = lexeme.parse::<f64>().ok().filter(|d| *d >= 0.0 && *d <= 120.0 && d.fract() == 0.0)?;
        let mut accidental = 0;
        if self.check(TokenType::Identifier) {
            let next = self.peek().lexeme;
            // Only when written directly against the number ("7b", not "7 b").
            if next.as_ptr() as usize == end && (next == "s" || next == "b") {
                accidental = if next == "s" { 1 } else { -1 };
                self.advance();
            }
        }
        Some((degree, accidental))
    }

    /// A note whose length is already known (written, or carried over).
    fn parse_note_with_length(&mut self, chunk: &mut Chunk, transpose: i32, code: u8, dotted: bool) {
        let origin = self.current + 1;
        let token = self.advance();
        let line = token.line as u64;
        let Some(info) = token.note_info.clone() else {
            let message = format!("Invalid note token: '{}'", token.lexeme);
            self.error_at(line, message);
            return;
        };
        let glide = std::mem::take(&mut self.glide_pending);
        if glide && info.is_rest {
            self.report(
                Error::new(line as usize, "Cannot slide into a rest".to_string())
                    .with_suggestion("Slide into a note, or drop the '~'".to_string()),
            );
        }
        let glide = glide && !info.is_rest;
        if info.is_rest {
            chunk.add_note_ex(code, dotted, true, 0, 0, false, 0, 0, origin, line);
        } else if let Some(midi) = info.midi {
            chunk.add_note_ex(code, dotted, false, midi, 0, glide, 1, transpose, origin, line);
        } else if let Some(d) = info.scale_degree {
            match transposed(d as i32, transpose) {
                Some(t) => {
                    // The shift is already in the degree; it is passed along only so a
                    // tool can tell a transposed use (the VM ignores it for degrees).
                    chunk.add_note_ex(code, dotted, false, t, info.accidental, glide, 0, transpose, origin, line);
                }
                None => self.error_at(line, format!("Degree {} moved by {} leaves the range -120 to 120", d, transpose)),
            }
        }
    }

    /// `{Dm7}` (a chord symbol, voiced in the line's octave) or `[F3 A3 C4]`
    /// (the notes themselves), played for the given length.
    fn parse_chord_group(&mut self, chunk: &mut Chunk, code: u8, dotted: bool, transpose: i32, line: u64) {
        let glide = std::mem::take(&mut self.glide_pending);
        if self.match_token(TokenType::BraceLeft) {
            let mut text = String::new();
            while !self.is_at_end() && !self.check(TokenType::BraceRight) && !self.check(TokenType::NewLine) {
                text.push_str(self.advance().lexeme);
            }
            if !self.match_token(TokenType::BraceRight) {
                self.error_at(line, format!("The chord '{{{}' is missing its closing '}}'", text));
                return;
            }
            match chord_symbol(&text) {
                Some(tones) => {
                    let (first, rest) = tones.split_first().unwrap();
                    chunk.add_note_ex(code, dotted, false, *first, 0, glide, 2, transpose, 0, line);
                    for tone in rest {
                        chunk.add_chord_note_ex(*tone, 0, 2, transpose, 0, line);
                    }
                }
                None => self.report(
                    Error::new(line as usize, format!("Unknown chord '{}'", text)).with_suggestion(
                        "Chords are a root (C, F#, Bb) and a kind: m, 7, maj7, m7, m7b5, dim, dim7, aug, sus2, sus4, 6, m6, 6/9, add9, 9, m9, maj9, 11, 13, 7b9, 7#9; a bass note after '/': {C/E}"
                            .to_string(),
                    ),
                ),
            }
        } else if self.match_token(TokenType::BracketLeft) {
            let mut notes = Vec::new();
            while !self.is_at_end() && !self.check(TokenType::BracketRight) && !self.check(TokenType::NewLine) {
                let token = self.advance();
                match token.note_info.as_ref().and_then(|n| n.midi.filter(|_| n.carried)) {
                    Some(midi) => notes.push(midi),
                    None => {
                        let lexeme = token.lexeme.to_string();
                        self.error_at(line, format!("'{}' is not a note name: inside [ ] write notes like [F3 A3 C4 E4]", lexeme));
                    }
                }
            }
            if !self.match_token(TokenType::BracketRight) {
                self.error_at(line, "The chord '[' is missing its closing ']'".to_string());
                return;
            }
            match notes.split_first() {
                Some((first, rest)) => {
                    chunk.add_note_ex(code, dotted, false, *first, 0, glide, 1, transpose, 0, line);
                    for midi in rest {
                        chunk.add_chord_note_ex(*midi, 0, 1, transpose, 0, line);
                    }
                }
                None => self.error_at(line, "An empty chord '[ ]': write its notes, like [F3 A3 C4]".to_string()),
            }
        }
    }

    fn skip_chord_group(&mut self) {
        let close = if self.check(TokenType::BraceLeft) { TokenType::BraceRight } else { TokenType::BracketRight };
        while !self.is_at_end() && !self.check(TokenType::NewLine) {
            if self.advance().token_type == close {
                break;
            }
        }
    }

    /// `phrase name = notes...` or `phrase name = "drum pattern"`.
    fn parse_phrase_definition(&mut self) {
        let line = self.advance().line as u64; // consume 'phrase'
        let Some(name) = self.take_name() else {
            self.error_at(line, "Expected a name after 'phrase', like: phrase hook = q1 q3 h5 |".to_string());
            self.skip_to_end_of_line();
            return;
        };
        if Wave::parse(&name).is_some() || drum_name(&name).is_some() || self.instrument_names.contains(&name) {
            self.error_at(line, format!("'{}' is an instrument; pick another name for the phrase", name));
            self.skip_to_end_of_line();
            return;
        }
        if dynamic_velocity(&name).is_some() {
            self.error_at(line, format!("'{}' is a dynamic mark (pp, p, mp, mf, f, ff); pick another name for the phrase", name));
            self.skip_to_end_of_line();
            return;
        }
        if self.previous().token_type == TokenType::Note {
            self.error_at(line, format!("'{}' reads as a note; pick another name for the phrase", name));
            self.skip_to_end_of_line();
            return;
        }
        if !self.match_token(TokenType::Equal) {
            self.error_at(line, format!("Expected '=' after 'phrase {}'", name));
            self.skip_to_end_of_line();
            return;
        }
        if self.check(TokenType::String) {
            let pattern = self.advance().lexeme.trim_matches('"').to_string();
            self.phrases.insert(name, Phrase::Drums(pattern));
            self.end_statement("the drum pattern");
            return;
        }
        // Check the notes now (into a scratch chunk) so mistakes point at the definition.
        let from = self.current;
        let errors_before = self.error_reporter.count();
        let mut scratch = Chunk::new();
        self.defining_phrase = true;
        let notes = self.parse_notes_until_end_of_line(&mut scratch);
        self.defining_phrase = false;
        if self.error_reporter.count() > errors_before {
            self.faulty_phrase_lines.insert(line as usize);
        }
        let to = self.current;
        if notes == 0 && self.error_reporter.count() == errors_before {
            self.error_at(line, format!("Expected notes after 'phrase {} =', like: q1 q3 h5 |", name));
            return;
        }
        self.phrases.insert(name, Phrase::Notes(from, to));
    }

    fn parse_scale_declaration(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'scale'
        if self.check(TokenType::Identifier) {
            let name = self.advance().lexeme;
            if Scale::parse(name).is_some() {
                chunk.add_scale(name, line);
                self.end_statement("the scale");
            } else {
                let help = match Scale::suggest(name) {
                    Some(s) => format!("Did you mean '{}'?", s),
                    None => format!(
                        "Use a root note and a mode, like CMajor, AMinor, Bb_dorian or Fs_minor_pentatonic. Modes: {}",
                        Scale::mode_names().into_iter().filter(|m| !matches!(*m, "ionian" | "aeolian")).collect::<Vec<_>>().join(", ")
                    ),
                };
                self.report(Error::new(line as usize, format!("Unknown scale: '{}'", name)).with_suggestion(help));
            }
        } else {
            self.error_at(line, "Expected a scale name after 'scale', like: scale AMinor".to_string());
        }
    }

    /// `octave N`, `wave name`, `volume N`, `reverb N`, and the line effects (`drive`,
    /// `crush`, `snes`, `lowpass`, `highpass`, `delay`).
    /// A number, with its sign: `-0.8` scans as one number, `- 0.8` as a minus and a number.
    fn signed_number(&mut self) -> Option<f64> {
        let negative = self.match_token(TokenType::Minus);
        let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>().ok()).flatten()?;
        Some(if negative { -value } else { value })
    }

    /// After `eq`: a band's shape, frequency and change (`eq 300 -4`, `eq low 120 3`, `eq high
    /// 8000 -2`), or None if they are not there or out of range.
    fn eq_band(&mut self) -> Option<(crate::effects::EqShape, f64, f64)> {
        use crate::effects::EqShape;
        let shape = match self.peek().lexeme {
            "low" if self.check(TokenType::Identifier) => {
                self.advance();
                EqShape::Low
            }
            "high" if self.check(TokenType::Identifier) => {
                self.advance();
                EqShape::High
            }
            _ => EqShape::Bell,
        };
        let hz = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
        // `eq 300 -4` scans the change as one number; `eq 300 - 4` and `eq 300 +4` as a sign and a number.
        let negative = self.match_token(TokenType::Minus);
        let signed = negative || self.match_token(TokenType::Plus);
        // One sign only: `eq 300 +-4` and `eq 300 - -4` are mistakes.
        let db = (self.check(TokenType::Number) && !(signed && self.peek().lexeme.starts_with('-')))
            .then(|| self.advance().lexeme.parse::<f64>());
        match (hz, db) {
            (Some(Ok(hz)), Some(Ok(db))) if (20.0..=20_000.0).contains(&hz) && (-24.0..=24.0).contains(&db) => {
                Some((shape, hz, if negative { -db } else { db }))
            }
            _ => None,
        }
    }

    /// `master eq high 8000 2 compress 0.3 limit 3`, or `master loudness -14`: the chain over the
    /// whole mix, in the order written, then its level (see [`crate::master`]).
    fn parse_master(&mut self, chunk: &mut Chunk) {
        use crate::master::{LOUDNESS_RANGE, MAX_DRIVE_DB};
        let line = self.advance().line as u64; // consume 'master'
        let usage = "master eq high 8000 2 compress 0.3 limit 3, or master loudness -14";
        if let Some(section) = self.current_section.clone() {
            self.report(
                Error::new(line as usize, format!("'master' runs over the whole song: put it outside section '{}'", section))
                    .with_suggestion(format!("Write it with the song's settings, like: {}", usage)),
            );
            self.skip_to_end_of_line();
            return;
        }
        let mut steps = 0;
        while !self.is_at_end() && !self.check(TokenType::NewLine) && !self.check(TokenType::Semicolon) {
            let word = self.advance().lexeme.to_string();
            let number = |parser: &mut Self, signed: bool| {
                if signed {
                    parser.signed_number()
                } else {
                    parser.check(TokenType::Number).then(|| parser.advance().lexeme.parse::<f64>().ok()).flatten()
                }
            };
            let code = match word.as_str() {
                "eq" => self.eq_band().map(|(shape, hz, db)| [0.0, shape.code(), hz, db]).ok_or_else(|| EQ_USAGE.to_string()),
                "lowpass" | "highpass" => number(self, false)
                    .filter(|hz| (20.0..=20_000.0).contains(hz))
                    .map(|hz| [if word == "lowpass" { 1.0 } else { 2.0 }, hz, 0.0, 0.0])
                    .ok_or_else(|| format!("Expected a frequency in Hz from 20 to 20000 after '{}', like: master {} 30", word, word)),
                "compress" => number(self, false)
                    .filter(|a| (0.0..=1.0).contains(a))
                    .map(|a| [3.0, a, 0.0, 0.0])
                    .ok_or_else(|| "Expected an amount from 0 to 1 after 'compress', like: master compress 0.3 (glues the mix: 0 is gentle, 1 squeezes it)".to_string()),
                "limit" => number(self, false)
                    .filter(|db| (0.0..=MAX_DRIVE_DB as f64).contains(db))
                    .map(|db| [4.0, db, 0.0, 0.0])
                    .ok_or_else(|| format!("Expected dB from 0 to {} after 'limit', like: master limit 3 (3 dB louder, its peaks held at -1 dBFS)", MAX_DRIVE_DB)),
                "loudness" => number(self, true)
                    .filter(|lufs| (LOUDNESS_RANGE.0 as f64..=LOUDNESS_RANGE.1 as f64).contains(lufs))
                    .map(|lufs| [5.0, lufs, 0.0, 0.0])
                    .ok_or_else(|| {
                        format!(
                            "Expected a loudness in LUFS from {} to {} after 'loudness', like: master loudness -14 (streaming level) or master loudness -18 (quieter, for a game)",
                            LOUDNESS_RANGE.0, LOUDNESS_RANGE.1
                        )
                    }),
                _ => Err(format!(
                    "'{}' is not a master setting: a master line takes eq, lowpass, highpass, compress, limit and loudness, like: {}",
                    word, usage
                )),
            };
            let code = match code {
                Ok(code) => code,
                Err(message) => {
                    self.error_at(line, message);
                    self.skip_to_end_of_line();
                    return;
                }
            };
            if code[0] >= 4.0 {
                if let Some(first) = self.master_level.replace(line) {
                    self.error_at(
                        line,
                        format!(
                            "The master's level is set once, and line {} sets it: use 'limit' (dB into the limiter) or 'loudness' (a level to reach), not both",
                            first
                        ),
                    );
                    self.skip_to_end_of_line();
                    return;
                }
            }
            chunk.add_master(code, line);
            steps += 1;
        }
        if steps == 0 {
            self.error_at(line, format!("Expected settings after 'master', like: {}", usage));
        }
    }

    /// `ramp pad lowpass 400 to 8000 [bars 5-8 | bar 5]`: a line's setting moving over
    /// bars of the section (see [`crate::automation`]).
    fn parse_ramp(&mut self, chunk: &mut Chunk) {
        use crate::automation::{RampSpec, Setting};
        let line = self.advance().line as u64; // consume 'ramp'
        let names: Vec<&str> = Setting::ALL.iter().map(|s| s.name()).collect();
        let usage = "ramp pad lowpass 400 to 8000 (over the section), or ramp pad volume 0 to 1 bars 1-4".to_string();
        let word = self.peek().lexeme;
        let named_line = self.instrument_names.contains(word) || self.sample_names.contains(word);
        if (word == "mix" || word == "layer") && !named_line {
            self.parse_control(chunk, line);
            return;
        }
        if self.current_section.is_none() {
            self.report(
                Error::new(line as usize, "'ramp' must be inside a section".to_string())
                    .with_suggestion(format!("Write it among the section's lines: {}", usage)),
            );
            self.skip_to_end_of_line();
            return;
        }
        // The line it moves.
        let name_token = self.current;
        let track = match self.peek() {
            t if is_name(t) || t.lexeme == "808" => {
                let word = self.advance().lexeme;
                drum_name(word).unwrap_or(word).to_string()
            }
            _ => {
                self.report(Error::new(line as usize, format!("Expected the line to ramp after 'ramp', like: {}", usage)));
                self.skip_to_end_of_line();
                return;
            }
        };
        // What it moves.
        let word = self.peek().lexeme;
        let Some(setting) = is_name(self.peek()).then(|| Setting::parse(word)).flatten() else {
            let mut error = Error::new(line as usize, format!("Expected what to ramp after 'ramp {}': {}", track, names.join(", ")));
            if let Some(guess) = closest_match(word, names.iter().copied()) {
                error = error.with_suggestion(format!("Did you mean '{}'?", guess));
            } else {
                error = error.with_suggestion(format!("Like: ramp {} lowpass 400 to 8000", track));
            }
            self.report(error);
            self.skip_to_end_of_line();
            return;
        };
        self.advance();
        let (low, high) = setting.range();
        let example = format!("ramp {} {}", track, setting.example());
        let out_of_range = |value: f64| !(low..=high).contains(&value);
        let from = self.signed_number();
        let to = if self.peek().lexeme == "to" {
            self.advance();
            self.signed_number()
        } else {
            None
        };
        let (Some(from), Some(to)) = (from, to) else {
            self.report(Error::new(
                line as usize,
                format!("Expected a value, 'to' and another value after '{}', like: {}", setting.name(), example),
            ));
            self.skip_to_end_of_line();
            return;
        };
        if out_of_range(from) || out_of_range(to) {
            let bad = if out_of_range(from) { from } else { to };
            self.report(Error::new(
                line as usize,
                format!(
                    "A {} ramp goes from {} to {}, not {}: like {}",
                    setting.name(),
                    fmt_number(low),
                    fmt_number(high),
                    fmt_number(bad),
                    example
                ),
            ));
            self.skip_to_end_of_line();
            return;
        }
        if self.peek().lexeme == "with" {
            self.report(
                Error::new(line as usize, format!("A line's ramp moves over bars, not with a parameter: {}", example)).with_suggestion(
                    "A parameter moves the mix or a layer, outside the sections: ramp mix lowpass 20000 to 600 with underwater, ramp layer 2 volume 0 to 1 with danger".to_string(),
                ),
            );
            self.skip_to_end_of_line();
            return;
        }
        // Over which bars: `bars 5-8`, `bars 5 to 8`, `bar 5`, or the whole section.
        let mut bars = None;
        if matches!(self.peek().lexeme, "bars" | "bar") {
            let one = self.advance().lexeme == "bar";
            let first = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>().ok()).flatten();
            let last = if one {
                first
            } else if self.check(TokenType::Minus) || self.peek().lexeme == "to" {
                self.advance();
                self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>().ok()).flatten()
            } else if self.check(TokenType::Number) && self.peek().lexeme.starts_with('-') {
                // `5-8` can scan as 5 and -8.
                self.advance().lexeme[1..].parse::<f64>().ok()
            } else {
                None
            };
            match (first, last) {
                (Some(a), Some(b)) if a >= 1.0 && b >= a && a.fract() == 0.0 && b.fract() == 0.0 && b <= MAX_BEATS_PER_LINE => {
                    bars = Some((a - 1.0, b));
                }
                _ => {
                    let message = if one {
                        format!("Expected a bar number after 'bar' (the first bar is 1), like: {} bar 4", example)
                    } else {
                        format!("Expected the first and last bar after 'bars' (the first bar is 1), like: {} bars 1-4", example)
                    };
                    self.report(Error::new(line as usize, message));
                    self.skip_to_end_of_line();
                    return;
                }
            }
        }
        let ramp = RampSpec { track, setting, from: from as f32, to: to as f32, bars, line };
        // One course per setting: ramps on it follow each other.
        let overlaps = self.section_ramps.iter().any(|(other, _)| {
            other.track == ramp.track
                && other.setting == ramp.setting
                && match (other.bars, ramp.bars) {
                    (Some((a, b)), Some((c, d))) => a < d && c < b,
                    _ => true,
                }
        });
        if overlaps {
            let mut error =
                Error::new(line as usize, format!("Two ramps move the {} of '{}' over the same bars", setting.name(), ramp.track))
                    .with_suggestion("Give each ramp bars of its own, like: bars 1-4 and bars 5-8".to_string());
            if let Some((column, length)) = self.tokens.get(name_token).and_then(|t| self.span_of(t)) {
                error = error.at(column, length);
            }
            self.report(error);
            self.skip_to_end_of_line();
            return;
        }
        chunk.add_ramp(&ramp, line);
        self.section_ramps.push((ramp, name_token));
        self.end_statement("the ramp");
    }

    /// `ramp mix lowpass 20000 to 600 with underwater` or `ramp layer 2 volume 0 to 1 with danger`
    /// (after `ramp`): the mix or a layer following a parameter the game sets.
    fn parse_control(&mut self, chunk: &mut Chunk, line: u64) {
        use crate::automation::{Control, ControlTarget, Setting};
        let usage = "ramp mix lowpass 20000 to 600 with underwater, or ramp layer 2 volume 0 to 1 with danger";
        let mix = self.advance().lexeme == "mix";
        if let Some(section) = self.current_section.clone() {
            self.report(
                Error::new(
                    line as usize,
                    format!(
                        "A ramp of the {} follows a parameter through the whole song: write it outside section '{}'",
                        if mix { "mix" } else { "layer" },
                        section
                    ),
                )
                .with_suggestion(format!("Put it with the song's settings, like: {}", usage)),
            );
            self.skip_to_end_of_line();
            return;
        }
        let target = if mix {
            ControlTarget::Mix
        } else {
            match self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>().ok()).flatten() {
                Some(layer) if (0.0..=9.0).contains(&layer) && layer.fract() == 0.0 => ControlTarget::Layer(layer as u8),
                _ => {
                    self.report(Error::new(
                        line as usize,
                        "Expected a layer from 0 to 9 after 'ramp layer', like: ramp layer 2 volume 0 to 1 with danger".to_string(),
                    ));
                    self.skip_to_end_of_line();
                    return;
                }
            }
        };
        let allowed: &[Setting] = if mix { &[Setting::Volume, Setting::LowPass, Setting::HighPass] } else { &[Setting::Volume] };
        let what = if mix { "the mix" } else { "a layer" };
        let word = self.peek().lexeme;
        let setting = is_name(self.peek()).then(|| Setting::parse(word)).flatten().filter(|s| allowed.contains(s));
        let Some(setting) = setting else {
            let names: Vec<&str> = allowed.iter().map(|s| s.name()).collect();
            let list = if mix { "volume, lowpass or highpass".to_string() } else { "volume".to_string() };
            let mut error = Error::new(line as usize, format!("A ramp of {} moves its {}", what, list));
            error = match closest_match(word, names.iter().copied()) {
                Some(guess) => error.with_suggestion(format!("Did you mean '{}'?", guess)),
                None => error.with_suggestion(format!("Like: {}", usage)),
            };
            self.report(error);
            self.skip_to_end_of_line();
            return;
        };
        self.advance();
        let (low, high) = setting.range();
        let example = match target {
            ControlTarget::Mix => format!("ramp mix {} with underwater", setting.example()),
            ControlTarget::Layer(layer) => format!("ramp layer {} volume 0 to 1 with danger", layer),
        };
        let from = self.signed_number();
        let to = if self.peek().lexeme == "to" {
            self.advance();
            self.signed_number()
        } else {
            None
        };
        let (Some(from), Some(to)) = (from, to) else {
            self.report(Error::new(
                line as usize,
                format!("Expected a value, 'to' and another value after '{}', like: {}", setting.name(), example),
            ));
            self.skip_to_end_of_line();
            return;
        };
        if !(low..=high).contains(&from) || !(low..=high).contains(&to) {
            let bad = if (low..=high).contains(&from) { to } else { from };
            self.report(Error::new(
                line as usize,
                format!(
                    "A {} ramp goes from {} to {}, not {}: like {}",
                    setting.name(),
                    fmt_number(low),
                    fmt_number(high),
                    fmt_number(bad),
                    example
                ),
            ));
            self.skip_to_end_of_line();
            return;
        }
        if self.peek().lexeme != "with" {
            let message = if matches!(self.peek().lexeme, "bars" | "bar") {
                format!("A ramp of {} follows a parameter the game sets, not bars: {}", what, example)
            } else {
                format!("Expected 'with' and the parameter it follows, like: {}", example)
            };
            self.report(Error::new(line as usize, message));
            self.skip_to_end_of_line();
            return;
        }
        self.advance();
        let token = self.current;
        if !is_name(self.peek()) {
            self.report(Error::new(line as usize, format!("Expected the parameter's name after 'with', like: {}", example)));
            self.skip_to_end_of_line();
            return;
        }
        let param = self.advance().lexeme.to_string();
        self.followed.push((param.clone(), line, token));
        chunk.add_control(&Control { param, target, setting, from: from as f32, to: to as f32, line }, line);
        self.end_statement("the ramp");
    }

    /// `param danger` or `param danger 0.3`: a value from 0 to 1 the game sets while the music
    /// plays, and where it starts.
    fn parse_param(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'param'
        let usage = "param danger (from 0 to 1, starting at 0), or param danger 0.3";
        if let Some(section) = self.current_section.clone() {
            self.report(
                Error::new(line as usize, format!("A parameter belongs to the whole song: declare it outside section '{}'", section))
                    .with_suggestion(format!("Put it with the song's settings, like: {}", usage)),
            );
            self.skip_to_end_of_line();
            return;
        }
        if !is_name(self.peek()) {
            self.report(Error::new(line as usize, format!("Expected the parameter's name after 'param', like: {}", usage)));
            self.skip_to_end_of_line();
            return;
        }
        let token = self.current;
        let name = self.advance().lexeme.to_string();
        if name.len() > 64 {
            self.report(Error::new(line as usize, "A parameter's name is at most 64 characters".to_string()));
            self.skip_to_end_of_line();
            return;
        }
        let default = if self.check(TokenType::Number) || self.check(TokenType::Minus) {
            match self.signed_number() {
                Some(v) if (0.0..=1.0).contains(&v) => v,
                _ => {
                    self.report(Error::new(line as usize, format!("A parameter starts somewhere from 0 to 1, like: param {} 0.3", name)));
                    self.skip_to_end_of_line();
                    return;
                }
            }
        } else {
            0.0
        };
        if !self.params.insert(name.clone()) {
            let mut error = Error::new(line as usize, format!("Parameter '{}' is declared twice", name));
            if let Some((column, length)) = self.tokens.get(token).and_then(|t| self.span_of(t)) {
                error = error.at(column, length);
            }
            self.report(error);
            self.skip_to_end_of_line();
            return;
        }
        chunk.add_param(&crate::automation::Param { name, default: default as f32 }, line);
        self.end_statement("the parameter");
    }

    /// At the end of a section: every ramp moves a line the section plays.
    fn check_ramps(&mut self) {
        let ramps = std::mem::take(&mut self.section_ramps);
        let section = self.current_section.clone().unwrap_or_default();
        for (ramp, token) in &ramps {
            if self.section_lines.contains(&ramp.track) {
                continue;
            }
            let mut error = Error::new(ramp.line as usize, format!("No line in section '{}' plays '{}' to ramp", section, ramp.track));
            let mut lines: Vec<&str> = self.section_lines.iter().map(|s| s.as_str()).collect();
            lines.sort();
            error = match closest_match(&ramp.track, lines.iter().copied()) {
                Some(guess) => error.with_suggestion(format!("Did you mean '{}'?", guess)),
                None if lines.is_empty() => {
                    error.with_suggestion("A ramp moves one of the section's lines: write the line too".to_string())
                }
                None => error.with_suggestion(format!("The section's lines: {}", lines.join(", "))),
            };
            if let Some((column, length)) = self.tokens.get(*token).and_then(|t| self.span_of(t)) {
                error = error.at(column, length);
            }
            self.report(error);
        }
    }

    fn parse_voice_setting(&mut self, chunk: &mut Chunk, keyword: &str) {
        let line = self.advance().line as u64;
        self.match_token(TokenType::Equal);
        match keyword {
            "octave" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(octave)) if (0.0..=8.0).contains(&octave) => {
                        chunk.add_octave(octave.round(), line);
                    }
                    _ => self.error_at(line, "Expected an octave from 0 to 8, like: octave 3".to_string()),
                }
            }
            "wave" => {
                let name = self.peek().lexeme;
                let word_like = self.check(TokenType::Identifier) || name == "808";
                if word_like && (Wave::parse(name).is_some() || self.instrument_names.contains(name)) {
                    self.advance();
                    chunk.add_wave(name, line);
                } else {
                    let mut message = format!("Expected an instrument after 'wave': {}", Wave::names().join(", "));
                    if self.check(TokenType::Identifier) {
                        let bad = self.advance().lexeme;
                        message = format!("Unknown instrument '{}' after 'wave'. Instruments: {}", bad, Wave::names().join(", "));
                        if let Some(s) = closest_match(bad, Wave::names().into_iter()) {
                            message.push_str(&format!(". Did you mean '{}'?", s));
                        }
                    }
                    self.error_at(line, message);
                }
            }
            "volume" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(volume)) if (0.0..=2.0).contains(&volume) => {
                        chunk.add_volume(volume, line);
                    }
                    _ => self.error_at(line, "Expected a volume from 0 to 2 (1 is normal), like: volume 0.5".to_string()),
                }
            }
            "swing" => {
                // 0.5-0.8, or as a percentage: swing 66
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(v)) if (0.5..=0.8).contains(&v) || (50.0..=80.0).contains(&v) => {
                        let swing = if v > 1.0 { v / 100.0 } else { v };
                        chunk.add_swing(swing, line);
                    }
                    _ => self.error_at(
                        line,
                        "Expected a swing amount from 0.5 (straight) to 0.8, like: swing 0.66 (triplet swing) or swing 60".to_string(),
                    ),
                }
            }
            "transpose" => {
                // `transpose -3` scans as one number; `transpose - 3` as a minus and a number.
                let negative = self.match_token(TokenType::Minus);
                let plus = self.match_token(TokenType::Plus);
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                let _ = plus;
                match value {
                    Some(Ok(v)) if v.fract() == 0.0 && (-48.0..=48.0).contains(&v) => {
                        chunk.add_transpose(if negative { -v } else { v }, line);
                    }
                    _ => self.error_at(
                        line,
                        "Expected whole semitones from -48 to 48 after 'transpose', like: transpose 3 (D minor to F minor) or transpose -12 (an octave down)".to_string(),
                    ),
                }
            }
            "pan" => {
                // `pan -0.5` scans as one number; `pan - 0.5` as a minus and a number.
                let negative = self.match_token(TokenType::Minus);
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(v)) if (-1.0..=1.0).contains(&v) => {
                        chunk.add_pan(if negative { -v } else { v }, line);
                    }
                    _ => self.error_at(
                        line,
                        "Expected a place from -1 (left) to 1 (right) after 'pan', like: pan -0.4 (0 is the middle)".to_string(),
                    ),
                }
            }
            "snes" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(amount)) if (0.0..=1.0).contains(&amount) => {
                        chunk.add_snes(amount, line);
                    }
                    _ => self.error_at(
                        line,
                        "Expected an amount from 0 to 1 after 'snes', like: snes 1 (the Super Nintendo's sound chip: 32 kHz, BRR samples, soft highs) or snes 0.5 (a touch of it)".to_string(),
                    ),
                }
            }
            "drive" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(amount)) if (0.0..=1.0).contains(&amount) => {
                        chunk.add_drive(amount, line);
                    }
                    _ => self.error_at(
                        line,
                        "Expected an amount from 0 to 1 after 'drive', like: drive 0.4 (crunch) or drive 0.8 (heavy)".to_string(),
                    ),
                }
            }
            "layer" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(layer)) if (0.0..=9.0).contains(&layer) && layer.fract() == 0.0 => {
                        chunk.add_layer(layer, line);
                    }
                    _ => self.error_at(
                        line,
                        "Expected an intensity layer from 0 to 9, like: layer 2 (0 always plays; a game brings in higher layers as the action builds)".to_string(),
                    ),
                }
            }
            "attack" | "release" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(seconds)) if (0.0..=4.0).contains(&seconds) => {
                        if keyword == "attack" {
                            chunk.add_attack(seconds, line);
                        } else {
                            chunk.add_release(seconds, line);
                        }
                    }
                    _ => self.error_at(
                        line,
                        format!(
                            "Expected a time in seconds from 0 to 4 after '{}', like: {} {}",
                            keyword,
                            keyword,
                            if keyword == "attack" { "0.3 (a slow swell)" } else { "0.1 (short, clipped notes)" }
                        ),
                    ),
                }
            }
            "humanize" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(amount)) if (0.0..=1.0).contains(&amount) => {
                        chunk.add_humanize(amount, line);
                    }
                    _ => self.error_at(line, "Expected a humanize amount from 0 (exact) to 1 (loose), like: humanize 0.3".to_string()),
                }
            }
            "sidechain" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(amount)) if (0.0..=1.0).contains(&amount) => {
                        if self.current_section.is_some() {
                            self.error_at(line, "'sidechain' applies to the whole song; put it outside sections".to_string());
                        } else {
                            chunk.add_sidechain(amount, line);
                        }
                    }
                    _ => self.error_at(line, "Expected a sidechain amount from 0 to 1, like: sidechain 0.4".to_string()),
                }
            }
            "room" => {
                if self.check(TokenType::String) {
                    let name = self.advance().lexeme.trim_matches('"').to_string();
                    if self.current_section.is_some() {
                        self.error_at(line, "'room' applies to the whole song; put it outside sections".to_string());
                    } else {
                        chunk.add_room(&name, line);
                    }
                } else {
                    self.error_at(
                        line,
                        "Expected a room in quotes: a name from Logic's library like room \"Prince Hall\", or the path of an impulse response (.wav, .aif, .SDIR)".to_string(),
                    );
                }
            }
            "reverb" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(amount)) if (0.0..=1.0).contains(&amount) => {
                        // Outside sections: the song's hall. After an instrument or a drum:
                        // how much of that line goes to it.
                        if self.current_section.is_some() && !self.line_settings {
                            self.error_at(
                                line,
                                "'reverb' goes outside sections (the whole song) or right after an instrument or drum, like: piano reverb 0.5 q1 q3"
                                    .to_string(),
                            );
                        } else {
                            chunk.add_reverb(amount, line);
                        }
                    }
                    _ => self.error_at(line, "Expected a reverb amount from 0 to 1, like: reverb 0.3".to_string()),
                }
            }
            "delay" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(amount)) if (0.0..=1.0).contains(&amount) => {
                        chunk.add_delay(amount, line);
                    }
                    _ => self.error_at(
                        line,
                        "Expected an amount from 0 to 1 after 'delay', like: delay 0.3 (an echo a beat later, then softer ones left and right)"
                            .to_string(),
                    ),
                }
            }
            "crush" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(amount)) if (0.0..=1.0).contains(&amount) => {
                        chunk.add_crush(amount, line);
                    }
                    _ => self.error_at(
                        line,
                        "Expected an amount from 0 to 1 after 'crush', like: crush 0.4 (a bit crusher: fewer bits, a lower sample rate)"
                            .to_string(),
                    ),
                }
            }
            "compress" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(amount)) if (0.0..=1.0).contains(&amount) => {
                        chunk.add_compress(amount, line);
                    }
                    _ => self.error_at(
                        line,
                        "Expected an amount from 0 to 1 after 'compress', like: compress 0.4 (evens the line out: its quiet notes come up, its loud ones stay put)"
                            .to_string(),
                    ),
                }
            }
            "eq" => match self.eq_band() {
                Some((shape, hz, db)) => {
                    chunk.add_eq(shape, hz, db, line);
                }
                None => self.error_at(line, EQ_USAGE.to_string()),
            },
            "lowpass" | "highpass" => {
                let value = self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>());
                match value {
                    Some(Ok(hz)) if (20.0..=20_000.0).contains(&hz) => {
                        if keyword == "lowpass" {
                            chunk.add_lowpass(hz, line);
                        } else {
                            chunk.add_highpass(hz, line);
                        }
                    }
                    _ => self.error_at(
                        line,
                        format!(
                            "Expected a frequency in Hz from 20 to 20000 after '{}', like: {}",
                            keyword,
                            if keyword == "lowpass" {
                                "lowpass 800 (darker: cuts what is above)"
                            } else {
                                "highpass 300 (thinner: cuts what is below)"
                            }
                        ),
                    ),
                }
            }
            _ => unreachable!(),
        }
    }

    /// `instrument name = "path"`: a sampled instrument (Logic .exs, .sfz,
    /// a folder of samples named by note, or one audio file).
    fn parse_instrument_declaration(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'instrument'
        let Some(name) = self.take_name() else {
            self.error_at(line, "Expected a name after 'instrument', like: instrument grand = \"/path/to/Piano.exs\"".to_string());
            self.skip_to_end_of_line();
            return;
        };
        if self.patch_names.contains(&name) {
            self.error_at(line, format!("'{}' is already a synth patch; pick another name for the instrument", name));
            self.skip_to_end_of_line();
            return;
        }
        if self.previous().token_type == TokenType::Note {
            self.error_at(line, format!("'{}' reads as a note; pick another name for the instrument", name));
            self.skip_to_end_of_line();
            return;
        }
        if drum_name(&name).is_some() || CONTEXTUAL_KEYWORDS.contains(&name.as_str()) || name == "then" {
            self.error_at(line, format!("'{}' is a drum or keyword; pick another name for the instrument", name));
            self.skip_to_end_of_line();
            return;
        }
        let has_equal = self.match_token(TokenType::Equal);
        // A catalog name instead of a path (`instrument flute = flute_solo`).
        let mut catalog_fallback = String::new();
        let mut catalog_tune = 0.0;
        let path = if has_equal && self.check(TokenType::Identifier) {
            let word = self.advance().lexeme.to_string();
            match crate::analysis::catalog_lookup(&word) {
                Some((path, fallback, tune)) => {
                    catalog_fallback = fallback;
                    catalog_tune = tune as f64;
                    path
                }
                // A catalog instrument that is not installed here: its fallback plays.
                None if crate::analysis::catalog_entry(&word).is_some() => {
                    let (rel, fallback, tune) = crate::analysis::catalog_entry(&word).unwrap_or_default();
                    catalog_fallback = fallback;
                    catalog_tune = tune as f64;
                    rel
                }
                None => {
                    let names = crate::analysis::catalog_names();
                    let mut error = Error::new(line as usize, format!("'{}' is not an installed instrument in the catalog", word));
                    error = match closest_match(&word, names.iter().map(|s| s.as_str())) {
                        Some(guess) => error.with_suggestion(format!("Did you mean '{}'? (instrument_catalog lists them)", guess)),
                        None => error.with_suggestion("instrument_catalog lists the names; or give a path in quotes".to_string()),
                    };
                    self.report(error);
                    self.skip_to_end_of_line();
                    self.instrument_names.insert(name);
                    return;
                }
            }
        } else if has_equal && self.check(TokenType::String) {
            self.advance().lexeme.trim_matches('"').to_string()
        } else {
            self.error_at(line, format!("Expected a path in quotes, like: instrument {} = \"/path/to/instrument.exs\"", name));
            self.skip_to_end_of_line();
            return;
        };
        if path.trim().is_empty() {
            self.error_at(line, format!("Empty path for instrument '{}'", name));
            return;
        }
        // Optional built-in fallback, used when the samples are missing or turned off.
        let mut fallback = String::new();
        if self.match_token(TokenType::Or) {
            let word = self.peek().lexeme;
            if (self.check(TokenType::Identifier) || word == "808") && Wave::parse(word).is_some() {
                fallback = self.advance().lexeme.to_string();
            } else {
                let mut error = Error::new(line as usize, format!("Expected a built-in instrument after 'or', found '{}'", word.trim()))
                    .with_suggestion(format!("Built-in instruments: {}", Wave::names().join(", ")));
                if let Some(s) = closest_match(word, Wave::names().into_iter()) {
                    error = error.with_suggestion(format!("Did you mean '{}'?", s));
                }
                self.report(error);
                self.skip_to_end_of_line();
                self.instrument_names.insert(name);
                return;
            }
        }
        // Optional `tune N`: cents to retune the samples by (some libraries are not at A440).
        let mut tune = 0.0;
        if self.check(TokenType::Identifier) && self.peek().lexeme == "tune" {
            self.advance();
            // An optional '+' sign; a '-' is part of the number token.
            self.match_token(TokenType::Plus);
            match self.check(TokenType::Number).then(|| self.advance().lexeme.parse::<f64>()) {
                Some(Ok(cents)) if (-100.0..=100.0).contains(&cents) => tune = cents,
                _ => {
                    self.error_at(line, "Expected cents from -100 to 100 after 'tune', like: tune -12".to_string());
                    self.skip_to_end_of_line();
                    self.instrument_names.insert(name);
                    return;
                }
            }
        }
        if fallback.is_empty() {
            fallback = catalog_fallback;
        }
        if tune == 0.0 {
            tune = catalog_tune;
        }
        // Line settings that every line of this instrument starts with
        // (`instrument flute = flute_solo volume 1.5 octave 4`).
        {
            let from = self.current;
            let mut scratch = Chunk::new();
            while self.check(TokenType::Identifier) && INSTRUMENT_SETTINGS.contains(&self.peek().lexeme) {
                let word = self.peek().lexeme;
                self.parse_voice_setting(&mut scratch, word);
            }
            if self.current > from {
                self.instrument_defaults.insert(name.clone(), (from, self.current));
            }
        }
        chunk.add_instrument(&name, &path, &fallback, tune, line);
        self.instrument_names.insert(name);
        self.end_statement("the instrument");
    }

    /// `patch name`, lines of settings, `end_patch`: a synth sound lines play by name. The
    /// lines are read from the source text (`crate::synth` knows their words).
    fn parse_patch(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'patch'
        let Some(name) = self.take_name() else {
            self.error_at(line, "Expected a name after 'patch', like: patch acid".to_string());
            self.skip_to_end_of_line();
            return;
        };
        if self.current_section.is_some() {
            self.error_at(line, format!("Patch '{}' must be outside a section: declare it before the sections that play it", name));
        }
        if self.patch_names.contains(&name) {
            self.error_at(line, format!("There is already a patch called '{}'; pick another name", name));
        } else if self.instrument_names.contains(&name) {
            self.error_at(line, format!("'{}' is already an instrument; pick another name for the patch", name));
        } else if drum_name(&name).is_some()
            || CONTEXTUAL_KEYWORDS.contains(&name.as_str())
            || name == "then"
            || Wave::parse(&name).is_some()
        {
            self.error_at(line, format!("'{}' is already a drum, built-in sound or keyword; pick another name for the patch", name));
        }
        self.end_statement("the patch's name");
        let mut lines: Vec<(u64, String)> = Vec::new();
        let mut closed = false;
        while !self.is_at_end() {
            if self.check(TokenType::NewLine) {
                self.advance();
                continue;
            }
            let at = self.peek().line;
            let words = self.source_line(at).split("//").next().unwrap_or("").trim().to_string();
            // A statement that cannot be in a patch: the patch ended without saying so. Leave
            // the line to be read as what it is.
            let first = words.split_whitespace().next().unwrap_or("");
            if matches!(first, "section" | "patch" | "play" | "instrument" | "phrase" | "end_section") {
                self.error_at(at as u64, format!("Patch '{}' needs end_patch before this line", name));
                break;
            }
            while !self.is_at_end() && self.peek().line == at {
                self.advance();
            }
            if words == "end_patch" || words == "end" {
                closed = true;
                break;
            }
            lines.push((at as u64, words));
        }
        if !closed && self.is_at_end() {
            self.error_at(line, format!("Patch '{}' has no end_patch", name));
        }
        self.patch_names.insert(name.clone());
        // An empty patch's error goes on the patch's own line.
        let lines_or_name = if lines.is_empty() { vec![(line, String::new())] } else { lines.clone() };
        match crate::synth::Patch::parse(&name, &lines_or_name) {
            Ok(_) => {
                chunk.add_patch(&name, &lines, line);
            }
            Err(errors) => {
                for (at, message) in errors {
                    let raw = self.source_line(at as usize);
                    // In characters, as the error's underline counts them.
                    let column = raw.chars().take_while(|c| c.is_whitespace()).count() + 1;
                    let length = raw.split("//").next().unwrap_or("").trim().chars().count().max(1);
                    self.report(Error::new(at as usize, message).at(column, length));
                }
            }
        }
        self.instrument_names.insert(name);
    }

    /// The text of source line `line` (1-based), without its line break.
    fn source_line(&self, line: usize) -> &str {
        let Some(&start) = line.checked_sub(1).and_then(|i| self.line_starts.get(i)) else { return "" };
        let end = self.line_starts.get(line).map_or(self.source.len(), |&next| next - 1);
        let text = &self.source[start..end];
        text.strip_suffix('\r').unwrap_or(text)
    }

    /// Apply an instrument's declared settings at the start of one of its lines.
    fn apply_instrument_defaults(&mut self, chunk: &mut Chunk, name: &str) {
        let Some((from, to)) = self.instrument_defaults.get(name).copied() else { return };
        let resume = self.current;
        self.current = from;
        while self.current < to {
            let word = self.peek().lexeme;
            self.parse_voice_setting(chunk, word);
        }
        self.current = resume;
    }

    /// `drumkit "path"`: use a sampled kit (General MIDI key layout) for the drums.
    fn parse_drumkit(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'drumkit'
        self.match_token(TokenType::Equal);
        if !self.check(TokenType::String) {
            self.error_at(line, "Expected a path in quotes after 'drumkit', like: drumkit \"/path/to/Kit.exs\"".to_string());
            self.skip_to_end_of_line();
            return;
        }
        let path = self.advance().lexeme.trim_matches('"').to_string();
        chunk.add_drumkit(&path, line);
        self.end_statement("the drum kit path");
    }

    fn parse_sample_declaration(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'sample'
        let name = match self.peek().token_type {
            TokenType::Identifier | TokenType::HiHat | TokenType::Kick | TokenType::Snare => {
                let lexeme = self.advance().lexeme;
                if lexeme == "hi_hat" {
                    "hihat"
                } else {
                    lexeme
                }
            }
            _ => {
                self.error_at(line, "Expected a sample name after 'sample', like: sample clap = \"clap.wav\"".to_string());
                self.skip_to_end_of_line();
                return;
            }
        };
        if !self.match_token(TokenType::Equal) {
            self.error_at(line, format!("Expected '=' after 'sample {}'", name));
            self.skip_to_end_of_line();
            return;
        }
        if !self.check(TokenType::String) {
            self.error_at(line, format!("Expected a file name in quotes, like: sample {} = \"{}.wav\"", name, name));
            self.skip_to_end_of_line();
            return;
        }
        let filename = self.advance().lexeme.trim_matches('"');
        if filename.trim().is_empty() {
            self.error_at(line, format!("Empty file name for sample '{}'", name));
            return;
        }
        chunk.add_define_sample(name, filename, line);
        self.sample_names.insert(name.to_string());
        self.end_statement("the sample file name");
    }

    fn parse_print_statement(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'print'
        let mut count = 0;
        loop {
            match self.peek().token_type {
                TokenType::String => {
                    let value = self.advance().lexeme.trim_matches('"');
                    chunk.add_string(value, line);
                }
                TokenType::Identifier => {
                    let name = self.advance().lexeme;
                    chunk.add_get_global(name, line);
                }
                TokenType::Number => {
                    let lexeme = self.advance().lexeme;
                    chunk.add_constant(lexeme.parse::<f64>().unwrap_or(0.0), line);
                }
                _ => break,
            }
            count += 1;
            // `print x and y` / `print x, y` print several values on one line.
            if !(self.match_token(TokenType::And) || self.match_token(TokenType::Comma)) {
                break;
            }
            if !matches!(self.peek().token_type, TokenType::String | TokenType::Identifier | TokenType::Number) {
                self.error_at(line, "Expected another value after 'and' / ','".to_string());
                return;
            }
        }
        match count {
            // A broken token (like an unterminated string) is reported by the statement parser.
            0 if self.check(TokenType::Error) => {}
            0 => self.error_at(line, "Expected a string, number or variable after 'print'".to_string()),
            1 => chunk.add_print(line),
            n => {
                chunk.add_print_many(n, line);
            }
        }
        if count > 0 {
            self.end_statement("the print statement");
        }
    }

    fn parse_var_declaration(&mut self, chunk: &mut Chunk) {
        let line = self.advance().line as u64; // consume 'var'
        if !self.check(TokenType::Identifier) {
            self.error_at(line, "Expected a variable name after 'var', like: var x = 1".to_string());
            self.skip_to_end_of_line();
            return;
        }
        let name = self.advance().lexeme;
        if !self.match_token(TokenType::Equal) {
            self.error_at(line, format!("Expected '=' after 'var {}'", name));
            self.skip_to_end_of_line();
            return;
        }
        match self.peek().token_type {
            TokenType::Number => {
                let value = self.advance().lexeme.parse::<f64>().unwrap_or(0.0);
                chunk.add_constant(value, line);
            }
            TokenType::Identifier => {
                let other = self.advance().lexeme;
                chunk.add_get_global(other, line);
            }
            _ => {
                self.error_at(line, format!("Expected a number or variable after 'var {} ='", name));
                self.skip_to_end_of_line();
                return;
            }
        }
        chunk.add_define_global(name, line);
        self.end_statement("the variable's value");
    }

    // ---- helpers ------------------------------------------------------------

    fn error_at(&mut self, line: u64, message: String) {
        self.report(Error::new(line as usize, message));
    }

    /// Record an error, underlining where parsing stopped if it has no span yet:
    /// the token being looked at, or just after the previous one for
    /// "expected ..." errors at the end of a line.
    fn report(&mut self, mut error: Error) {
        if !self.defining_phrase && self.faulty_phrase_lines.contains(&error.line) {
            return;
        }
        // A mistake inside a phrase's notes, found where it is used: point at the use.
        if let Some((name, token, use_line)) = &self.phrase_use {
            if error.line != *use_line {
                error.message = format!("{} (in phrase '{}')", error.message, name);
                error.line = *use_line;
                error.column = None;
                error.length = 1;
                if let Some((column, length)) = self.tokens.get(*token).and_then(|t| self.span_of(t)) {
                    error = error.at(column, length);
                }
            }
        }
        if error.column.is_none() {
            let line = error.line;
            let on_line = |t: &&Token| t.line == line && !matches!(t.token_type, TokenType::NewLine | TokenType::EOF);
            let current = self.tokens.get(self.current).filter(on_line);
            let previous = self.current.checked_sub(1).and_then(|i| self.tokens.get(i)).filter(on_line);
            let expecting = error.message.starts_with("Expected");
            let names = |t: &Token| !t.lexeme.is_empty() && error.message.contains(&format!("'{}'", t.lexeme));
            let span = match (current, previous) {
                (Some(cur), Some(prev)) if !expecting && names(prev) && !names(cur) => self.span_of(prev),
                (Some(cur), _) => self.span_of(cur),
                (None, Some(prev)) if expecting => self.span_of(prev).map(|(c, l)| (c + l + 1, 1)),
                (None, Some(prev)) => self.span_of(prev),
                (None, None) => None,
            };
            if let Some((column, length)) = span {
                error = error.at(column, length);
                if expecting && current.is_none() && error.label.is_none() {
                    error = error.with_label("expected here");
                }
            }
        }
        self.error_reporter.add_error(error);
    }

    /// 1-based column and length (in characters) of a token in the source.
    fn span_of(&self, token: &Token) -> Option<(usize, usize)> {
        let address = token.lexeme.as_ptr() as usize;
        if address < self.source_address || address > self.source_address + self.source.len() {
            return None;
        }
        let offset = address - self.source_address;
        let line_start = *self.line_starts.get(token.line.checked_sub(1)?)?;
        if offset < line_start || !self.source.is_char_boundary(offset) {
            return None;
        }
        let mut column = self.source[line_start..offset].chars().count() + 1;
        let mut length = token.lexeme.chars().count().max(1);
        if token.token_type == TokenType::String {
            // the lexeme excludes the quotes; underline them too
            column = column.saturating_sub(1).max(1);
            length += 2;
        }
        Some((column, length))
    }

    /// Span from token `from` through token `to` (same line), as column and length.
    fn span_between(&self, from: usize, to: usize) -> Option<(usize, usize)> {
        let (a, b) = (self.tokens.get(from)?, self.tokens.get(to)?);
        if a.line != b.line {
            return None;
        }
        let (a_col, a_len) = self.span_of(a)?;
        let (b_col, b_len) = self.span_of(b)?;
        // Phrase expansion can make the bar's first token come after its '|'.
        let start = a_col.min(b_col);
        let end = (a_col + a_len).max(b_col + b_len);
        Some((start, end - start))
    }

    fn suggest_keyword(&self, word: &str) -> Option<String> {
        crate::error::get_typo_suggestion(word).or_else(|| crate::error::check_for_typo(word)).filter(|s| s != word)
    }

    /// Every statement ends at the end of its line. Report anything left over
    /// instead of reading it as a new statement.
    fn end_statement(&mut self, after: &str) {
        if self.is_at_end() || self.check(TokenType::NewLine) || self.check(TokenType::Semicolon) {
            return;
        }
        let token = self.peek();
        let (line, lexeme) = (token.line, token.lexeme.to_string());
        self.error_at(line as u64, format!("Unexpected '{}' after {}; put each statement on its own line", lexeme, after));
        self.skip_to_end_of_line();
    }

    /// Parse the current line as statement `keyword` (the likely meaning of a
    /// misspelt word that has already been reported). Returns false if there
    /// is no sensible way to do that.
    fn recover_as(&mut self, chunk: &mut Chunk, keyword: &str) -> bool {
        match keyword {
            "time_signature" => self.parse_time_signature(chunk),
            "bpm" => self.parse_bpm(chunk),
            "division" => self.parse_division(chunk),
            "loop" => self.parse_loop_statement(chunk),
            "scale" => self.parse_scale_declaration(chunk),
            "section" => self.parse_section_declaration(chunk),
            "end_section" => self.parse_end_section(chunk),
            "play" => self.parse_play_section(chunk),
            k if CONTEXTUAL_KEYWORDS.contains(&k) => {
                let errors_before = self.error_reporter.count();
                self.parse_voice_setting(chunk, keyword);
                if self.error_reporter.count() > errors_before {
                    self.skip_to_end_of_line();
                }
            }
            k if drum_name(k).is_some() => {
                let drum = drum_name(k).unwrap();
                self.parse_instrument_notes(chunk, drum);
            }
            k if Wave::parse(k).is_some() || self.instrument_names.contains(k) => self.parse_synth_notes(chunk),
            _ => return false,
        }
        true
    }

    /// Take a name (of a section) if the next token is a word. Keywords are
    /// fine here: `section beat` and `play loop` are unambiguous.
    fn take_name(&mut self) -> Option<String> {
        if self.is_at_end() || !is_name(self.peek()) {
            return None;
        }
        Some(self.advance().lexeme.to_string())
    }

    fn advance(&mut self) -> &Token<'a> {
        if !self.is_at_end() {
            self.current += 1;
        }
        self.previous()
    }

    fn peek(&self) -> &Token<'a> {
        &self.tokens[self.current]
    }

    fn peek_next_is(&self, token_type: TokenType) -> bool {
        self.tokens.get(self.current + 1).is_some_and(|t| t.token_type == token_type)
    }

    fn previous(&self) -> &Token<'a> {
        &self.tokens[self.current.saturating_sub(1)]
    }

    fn is_at_end(&self) -> bool {
        self.peek().token_type == TokenType::EOF
    }

    fn match_token(&mut self, token_type: TokenType) -> bool {
        if self.check(token_type) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn check(&self, token_type: TokenType) -> bool {
        if self.is_at_end() {
            return false;
        }
        self.peek().token_type == token_type
    }

    fn skip_to_end_of_line(&mut self) {
        while !self.is_at_end() && self.peek().token_type != TokenType::NewLine {
            self.advance();
        }
        if !self.is_at_end() {
            self.advance();
        }
    }
}

/// Length of a note in quarter-note beats.
fn length_code(note_type: &NoteType) -> u8 {
    match note_type {
        NoteType::Quarter => 0,
        NoteType::Half => 1,
        NoteType::Whole => 2,
        NoteType::Eighth => 3,
        NoteType::Sixteenth => 4,
    }
}

fn length_beats(code: u8, dotted: bool) -> f64 {
    let base = match code {
        1 => 2.0,
        2 => 4.0,
        3 => 0.5,
        4 => 0.25,
        _ => 1.0,
    };
    if dotted {
        base * 1.5
    } else {
        base
    }
}

/// A chord symbol's tones, as semitones above C of the line's octave: the root in that
/// octave and the rest stacked above it (a 9th above the octave), a bass note after `/`
/// below the root. `Dm7`, `Bb6/9`, `F#m7b5`, `C/E`, `G7#9`.
pub fn chord_symbol(text: &str) -> Option<Vec<i32>> {
    let text = text.trim();
    let mut chars = text.chars();
    let letter = chars.next()?;
    let mut root: i32 = match letter {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let mut rest = chars.as_str();
    if let Some(r) = rest.strip_prefix('#') {
        root += 1;
        rest = r;
    } else if let Some(r) = rest.strip_prefix('b') {
        root -= 1;
        rest = r;
    }
    // A bass note after the last '/', unless that '/' belongs to 6/9.
    let mut bass = None;
    if let Some(i) = rest.rfind('/') {
        let after = &rest[i + 1..];
        if !after.chars().all(|c| c.is_ascii_digit()) {
            let bass_chord = chord_symbol(after)?;
            bass = Some(bass_chord[0].rem_euclid(12));
            rest = &rest[..i];
        }
    }
    let intervals: &[i32] = match rest {
        "" | "maj" | "M" => &[0, 4, 7],
        "m" | "min" | "-" => &[0, 3, 7],
        "dim" | "o" => &[0, 3, 6],
        "aug" | "+" => &[0, 4, 8],
        "sus2" => &[0, 2, 7],
        "sus4" | "sus" => &[0, 5, 7],
        "5" => &[0, 7],
        "6" => &[0, 4, 7, 9],
        "m6" => &[0, 3, 7, 9],
        "6/9" | "69" => &[0, 4, 7, 9, 14],
        "m6/9" | "m69" => &[0, 3, 7, 9, 14],
        "7" => &[0, 4, 7, 10],
        "maj7" | "M7" | "Δ" | "Δ7" => &[0, 4, 7, 11],
        "m7" | "min7" | "-7" => &[0, 3, 7, 10],
        "mmaj7" | "mM7" => &[0, 3, 7, 11],
        "m7b5" | "ø" | "ø7" => &[0, 3, 6, 10],
        "dim7" | "o7" => &[0, 3, 6, 9],
        "7sus4" | "7sus" => &[0, 5, 7, 10],
        "add9" | "add2" => &[0, 4, 7, 14],
        "madd9" => &[0, 3, 7, 14],
        "9" => &[0, 4, 7, 10, 14],
        "maj9" | "M9" => &[0, 4, 7, 11, 14],
        "m9" | "min9" => &[0, 3, 7, 10, 14],
        "11" => &[0, 7, 10, 14, 17],
        "m11" => &[0, 3, 7, 10, 14, 17],
        "13" => &[0, 4, 7, 10, 14, 21],
        "maj13" => &[0, 4, 7, 11, 14, 21],
        "m13" => &[0, 3, 7, 10, 14, 21],
        "7b9" => &[0, 4, 7, 10, 13],
        "7#9" => &[0, 4, 7, 10, 15],
        "7b13" => &[0, 4, 7, 10, 20],
        "7#11" => &[0, 4, 7, 10, 18],
        "maj7#11" => &[0, 4, 7, 11, 18],
        _ => return None,
    };
    let root = root.rem_euclid(12);
    let mut tones: Vec<i32> = Vec::new();
    if let Some(b) = bass {
        tones.push(b - 12);
    }
    tones.extend(intervals.iter().map(|i| root + i));
    Some(tones)
}

fn fraction_values(text: &str) -> (f64, f64) {
    let mut parts = text.split('/').map(|p| p.parse::<f64>().unwrap_or(4.0));
    (parts.next().unwrap_or(4.0), parts.next().unwrap_or(4.0))
}

fn fmt_number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{}", value)
    }
}

/// A word usable as a name: letters, digits and underscores, not starting with a digit.
/// Whether a song can use `name` for an instrument it declares: one plain word that is not
/// a keyword, statement, drum or setting (an instrument may take a built-in sound's name).
pub(crate) fn free_name(name: &str) -> bool {
    let tokens = crate::scanner::scan_tokens(name);
    let words: Vec<&Token> = tokens.token_list.iter().filter(|t| t.token_type != TokenType::EOF).collect();
    matches!(words.as_slice(), [t] if t.token_type == TokenType::Identifier && is_name(t))
        && !matches!(
            name,
            "tempo" | "end" | "key" | "instrument" | "patch" | "phrase" | "drumkit" | "then" | "tune" | "808" | "brief" | "end_brief"
        )
        && drum_name(name).is_none()
        && !CONTEXTUAL_KEYWORDS.contains(&name)
}

fn is_name(token: &Token) -> bool {
    let mut chars = token.lexeme.chars();
    token.token_type != TokenType::String
        && token.token_type != TokenType::EOF
        && matches!(chars.next(), Some(c) if c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

fn drum_name_list() -> Vec<&'static str> {
    crate::music::drum_names()
}

#[derive(Clone, Debug)]
enum Phrase {
    /// Token range of the notes after `phrase name =`.
    Notes(usize, usize),
    /// A drum pattern string.
    Drums(String),
}

/// A degree moved by `by` scale steps. Below 0 is fine (further below the
/// root); the pitch range check happens when the note is played.
fn transposed(degree: i32, by: i32) -> Option<i32> {
    let d = degree + by;
    (-120..=120).contains(&d).then_some(d)
}

fn looks_like_note(lexeme: &str) -> bool {
    let mut chars = lexeme.chars();
    matches!(chars.next(), Some('q' | 'h' | 'w' | 'e' | 's')) && matches!(chars.next(), None | Some('.' | '_' | '0'..='9'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::scan_tokens;

    fn chunk_contains_opcode(chunk: &Chunk, opcode: u8) -> bool {
        count_opcode_occurrences(chunk, opcode) > 0
    }

    fn count_opcode_occurrences(chunk: &Chunk, opcode: u8) -> usize {
        chunk.instructions().iter().filter(|(_, op)| *op == opcode).count()
    }

    fn parse_source(source: &str) -> (Chunk, Vec<String>) {
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();
        (chunk, parser.errors())
    }

    #[test]
    fn test_parse_bpm_assignment() {
        let source = "bpm 120";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have the BPM constant and a BPM opcode that uses it
        assert_eq!(chunk.constants.len(), 1);
        assert_eq!(chunk.constants[0], 120.0);
        assert!(chunk_contains_opcode(&chunk, 0x30)); // OpBpm
    }

    #[test]
    fn test_parse_time_signature_assignment() {
        let source = "time_signature 3/4";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have time signature opcode
        assert!(chunk_contains_opcode(&chunk, 0x48)); // OpTimeSignature
    }

    #[test]
    fn test_parse_section_declaration() {
        let source = "section intro\nend_section";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have section and end_section opcodes
        assert!(chunk_contains_opcode(&chunk, 0x40)); // OpSection
        assert!(chunk_contains_opcode(&chunk, 0x41)); // OpEndSection
    }

    #[test]
    fn test_parse_instrument_notes() {
        let source = "section test\nkick @ 1,2\nsnare @ 3\nhihat @ 1,2,3,4\nend_section";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have instrument opcodes
        assert!(chunk_contains_opcode(&chunk, 0x43)); // OpKick
        assert!(chunk_contains_opcode(&chunk, 0x44)); // OpSnare
        assert!(chunk_contains_opcode(&chunk, 0x45)); // OpHiHat
    }

    #[test]
    fn test_parse_play_section() {
        let source = "section intro\nend_section\nsection verse\nend_section\nplay intro, verse";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have play section opcodes
        assert!(chunk_contains_opcode(&chunk, 0x42)); // OpPlaySection
    }

    #[test]
    fn test_parse_sample_declaration() {
        let source = "sample kick = \"kick-1.wav\"";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have sample opcodes
        assert!(chunk_contains_opcode(&chunk, 0x60)); // OpDefineSample
    }

    #[test]
    fn test_parse_loop_statement() {
        let source = "section test\nloop 4\nend_section";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have loop opcode
        assert!(chunk_contains_opcode(&chunk, 0x49)); // OpLoop
    }

    #[test]
    fn test_parse_section_bpm() {
        let source = "section test\nbpm 160\nend_section";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have section BPM opcode
        assert!(chunk_contains_opcode(&chunk, 0x51)); // OpSectionBpm
    }

    #[test]
    fn test_parse_section_time_signature() {
        let source = "section test\ntime_signature 6/8\nend_section";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have section time signature opcode
        assert!(chunk_contains_opcode(&chunk, 0x50)); // OpSectionTimeSignature
    }

    #[test]
    fn test_parse_complex_music_structure() {
        let source = r#"
            bpm 120
            time_signature 4/4
            sample kick = "kick-1.wav"
            sample snare = "snare-1.wav"
            section intro
            kick @ 1,2
            snare @ 3
            end_section
            play intro
        "#;
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have various opcodes
        assert!(chunk_contains_opcode(&chunk, 0x30)); // OpBpm
        assert!(chunk_contains_opcode(&chunk, 0x48)); // OpTimeSignature
        assert!(chunk_contains_opcode(&chunk, 0x60)); // OpDefineSample
        assert!(chunk_contains_opcode(&chunk, 0x40)); // OpSection
        assert!(chunk_contains_opcode(&chunk, 0x41)); // OpEndSection
        assert!(chunk_contains_opcode(&chunk, 0x43)); // OpKick
        assert!(chunk_contains_opcode(&chunk, 0x44)); // OpSnare
        assert!(chunk_contains_opcode(&chunk, 0x42)); // OpPlaySection
    }

    #[test]
    fn test_parse_instrument_with_range() {
        let source = "section test\nkick @ 1:4\nend_section";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have multiple kick events (1,2,3,4)
        let kick_count = count_opcode_occurrences(&chunk, 0x43);
        assert_eq!(kick_count, 4);
    }

    #[test]
    fn test_parse_instrument_with_ampersand() {
        let source = "section test\nkick @ 1 & 3\nend_section";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have two kick events (1, 3)
        let kick_count = count_opcode_occurrences(&chunk, 0x43);
        assert_eq!(kick_count, 2);
    }

    #[test]
    fn test_parse_variable_reference() {
        let source = "bpm x";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have get global opcode
        assert!(chunk_contains_opcode(&chunk, 0x26)); // OpGetGlobal
    }

    #[test]
    fn test_parse_print_statement() {
        let source = "print \"hello world\";";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have print opcode
        assert!(chunk_contains_opcode(&chunk, 0x24)); // OpPrint
    }

    #[test]
    fn test_parse_var_declaration() {
        let source = "var x = 42;";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should have define global opcode
        assert!(chunk_contains_opcode(&chunk, 0x25)); // OpDefineGlobal
    }

    #[test]
    fn test_parse_whitespace_handling() {
        let source = "  bpm  120  \n  time_signature  4/4  ";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should still parse correctly despite extra whitespace
        assert!(chunk_contains_opcode(&chunk, 0x30)); // OpBpm
        assert!(chunk_contains_opcode(&chunk, 0x48)); // OpTimeSignature
    }

    #[test]
    fn test_parse_comments() {
        let source = "// This is a comment\nbpm 120 // Another comment";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should ignore comments and parse BPM
        assert!(chunk_contains_opcode(&chunk, 0x30)); // OpBpm
    }

    #[test]
    fn test_parse_empty_input() {
        let source = "";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should handle empty input gracefully
        assert_eq!(chunk.get_code_length(), 0);
    }

    #[test]
    fn test_parse_unknown_statement() {
        let source = "unknown_statement";
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        let chunk = parser.parse();

        // Should handle unknown statements gracefully
        assert_eq!(chunk.get_code_length(), 0);
    }

    #[test]
    fn test_synth_lines_in_sequence() {
        let (chunk, errors) = parse_source("section foo\nsynth q1, q2\nsynth q3, q4\nend_section\nplay foo");
        assert!(errors.is_empty(), "{:?}", errors);
        // `play foo` plays the section; its synth voices are found by the engine.
        assert_eq!(chunk.play_order(), vec!["foo"]);
        assert!(chunk.strings.contains(&"foo~1".to_string()));
        assert!(chunk.strings.contains(&"foo~2".to_string()));
    }

    #[test]
    fn test_play_order_sequential_synth_sections() {
        let (chunk, errors) =
            parse_source("section a\nsynth q1\nsynth q2\nend_section\nsection b\nsynth q3\nsynth q4\nend_section\nplay a, b");
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(chunk.play_order(), vec!["a", "b"]);
    }

    #[test]
    fn test_end_section_closes_section_for_global_settings() {
        // Regression: after the first end_section, global bpm was treated as section bpm.
        let (chunk, errors) = parse_source("section a\nkick @ 1\nend_section\nbpm 90");
        assert!(errors.is_empty(), "{:?}", errors);
        assert!(chunk_contains_opcode(&chunk, 0x30)); // OpBpm, not OpSectionBpm
        assert!(!chunk_contains_opcode(&chunk, 0x51));
    }

    #[test]
    fn test_undefined_section_reports_suggestion() {
        let (_, errors) = parse_source("section intro\nkick @ 1\nend_section\nplay intr0");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("Undefined section: 'intr0'"));
        assert!(errors[0].contains("Did you mean 'intro'?"));
    }

    #[test]
    fn test_play_repeat_shorthand() {
        let (chunk, errors) = parse_source("section a\nkick @ 1\nend_section\nplay a*3");
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(chunk.play_order(), vec!["a", "a", "a"]);
    }

    #[test]
    fn test_unclosed_section_is_an_error() {
        let (_, errors) = parse_source("section a\nkick @ 1\n");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("never closed"));
    }

    #[test]
    fn test_drum_outside_section_is_an_error() {
        let (_, errors) = parse_source("kick @ 1");
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn test_custom_sample_instrument() {
        let (chunk, errors) = parse_source("sample clap = \"clap.wav\"\nsection a\nclap @ 2, 4\nend_section");
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(count_opcode_occurrences(&chunk, 0x54), 2); // OpHit
    }

    #[test]
    fn test_chords_scales_and_voice_settings() {
        let (chunk, errors) =
            parse_source("section a\nscale AMinor\noctave 3\nwave saw\nvolume 0.5\nsynth h1 & 3 & 5, h4 & 6\nend_section");
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(count_opcode_occurrences(&chunk, 0x70), 2); // OpNote
        assert_eq!(count_opcode_occurrences(&chunk, 0x72), 3); // OpChordNote
        assert!(chunk_contains_opcode(&chunk, 0x71)); // OpScale
    }

    #[test]
    fn test_unknown_scale_is_an_error() {
        let (_, errors) = parse_source("scale HMajor");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("Unknown scale"));
    }

    #[test]
    fn test_identifier_starting_with_note_letter_is_a_name() {
        // Regression: 'ending' was scanned as a broken note.
        let (chunk, errors) = parse_source("section ending\nkick @ 1\nend_section\nplay ending");
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(chunk.play_order(), vec!["ending"]);
    }

    // ---- edge cases -----------------------------------------------------------

    fn single_error(source: &str) -> String {
        let (_, errors) = parse_source(source);
        assert_eq!(errors.len(), 1, "expected exactly one error for {:?}, got {:#?}", source, errors);
        errors[0].clone()
    }

    #[test]
    fn test_drum_steps_have_a_budget() {
        // 300 lines of 4097 hits each: past the million-step budget, reported once.
        let song = format!("section a\n{}end_section\n", "kick @ 1:4096\n".repeat(300));
        assert!(single_error(&song).contains("more than 1000000 steps"));
        let song = format!("section a\n{}end_section\n", "kick \"x...............\"*64\n".repeat(1000));
        assert!(single_error(&song).contains("more than 1000000 steps"));
    }

    #[test]
    fn test_far_beats_are_refused() {
        // A range this far out never moved on (beat + 1 == beat): it ran out of memory.
        assert!(single_error("section a\nkick @ 1e17:1e17\nend_section").contains("too far"));
        assert!(single_error("section a\nkick @ 1e300\nend_section").contains("too far"));
        assert!(parse_source("section a\nkick @ 1000000\nend_section").1.is_empty());
    }

    #[test]
    fn test_the_song_plays_a_limited_number_of_sections() {
        let error = single_error("section a\nkick @ 1\nend_section\nloop 1000\nplay a*20");
        assert!(error.contains("20000 sections") && error.contains("10000"), "{}", error);
        assert!(parse_source("section a\nkick @ 1\nend_section\nloop 10\nplay a*1000").1.is_empty());
        // Without a play list, every section plays.
        let sections: String = (0..11).map(|k| format!("section s{}\nkick @ 1\nend_section\n", k)).collect();
        assert!(single_error(&format!("{}loop 1000\n", sections)).contains("11000 sections"));
    }

    #[test]
    fn test_then_after_end_is_refused() {
        let error = single_error("section a\n  piano qC4 D4 E4 F4 |\nend\nthen qG4 A4 B4 C5 |\nsection b\n  bass wC2 |\nend\n");
        assert!(error.contains("'then' must be inside a section"), "{}", error);
    }

    #[test]
    fn test_phrase_and_instrument_names_that_read_as_notes_or_settings() {
        assert!(single_error("phrase e5 = qC5 D5 E5 F5 |").contains("reads as a note"));
        assert!(single_error("phrase A4 = hC4 C4 |").contains("reads as a note"));
        assert!(single_error("instrument e5 = \"/nonexistent.sfz\" or flute").contains("reads as a note"));
        // Other names stay usable, even a setting's: followed by a value it is the setting.
        assert!(parse_source("phrase tune = qC4 D4 E4 F4 |\nsection a\n  piano tune\nend\n").1.is_empty());
        let song = "phrase volume = qC4 D4 E4 F4 |\nsection a\n  piano volume 0.5 qC5 D5 E5 F5 |\n  flute volume\nend\n";
        assert!(parse_source(song).1.is_empty(), "{:?}", parse_source(song).1);
    }

    #[test]
    fn test_a_bad_character_in_a_note_line_leaves_the_next_line_alone() {
        for bad in ["#", "\"E4"] {
            let song = format!("section a\n  piano qC4 D4 {} E4 F4 |\n  bass wC2 |\nend\n", bad);
            let (_, errors) = parse_source(&song);
            assert_eq!(errors.len(), 1, "{:#?}", errors);
        }
    }

    #[test]
    fn test_a_hairpin_on_a_then_line_starts_from_the_line_before() {
        for song in [
            "section a\n  piano ff qC4 D4 E4 F4 |\n  then > qG4 A4 B4 C5 f |\nend\n",
            "section a\n  piano ff qC4 D4 E4 F4 |\n        > qG4 A4 B4 C5 f |\nend\n",
        ] {
            assert!(parse_source(song).1.is_empty(), "{:?}", parse_source(song).1);
        }
        assert!(single_error("section a\n  piano ff qC4 D4 E4 F4 |\n  then < qG4 A4 B4 C5 f |\nend\n").contains("not louder"));
    }

    #[test]
    fn test_phrase_mistakes_point_at_each_use() {
        let song = "phrase riff = qC4 D4 E4 F4 | G4 A4 B4 C5 |\nsection a\n  piano riff\n  flute qC5 riff\n  harp qD5 riff\nend\n";
        let (_, errors) = parse_source(song);
        assert_eq!(errors.len(), 2, "{:#?}", errors);
        assert!(errors[0].contains("(in phrase 'riff')") && errors[0].contains("line 4, column 13"), "{}", errors[0]);
        assert!(errors[1].contains("(in phrase 'riff')") && errors[1].contains("line 5, column 12"), "{}", errors[1]);
    }

    #[test]
    fn test_patch_errors_count_columns_in_characters() {
        let song = "patch acid\n\u{a0} bogus 1\nend_patch\n";
        let (_, errors) = parse_source(song);
        assert!(!errors.is_empty());
        assert!(errors[0].contains("column 3"), "{}", errors[0]);
    }

    #[test]
    fn test_keywords_can_name_sections() {
        let (chunk, errors) = parse_source("section beat\nkick @ 1\nend_section\nsection loop\nsnare @ 1\nend_section\nplay beat*2, loop");
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(chunk.play_order(), vec!["beat", "beat", "loop"]);
    }

    #[test]
    fn test_bad_section_header_does_not_cascade() {
        let error = single_error("section 1\nkick @ 1\npiano q1\nend_section");
        assert!(error.contains("Expected a section name"), "{}", error);
    }

    #[test]
    fn test_leftover_tokens_are_reported() {
        assert!(single_error("bpm 120 140").contains("Unexpected '140' after bpm"));
        assert!(single_error("section a\nkick \"x...\" q1\nend_section").contains("after the drum pattern"));
        assert!(single_error("section a kick\nend_section").contains("after the section name"));
    }

    #[test]
    fn test_missing_comma_in_beats() {
        assert!(single_error("section a\nkick @ 1 3\nend_section").contains("Missing comma before '3'"));
    }

    #[test]
    fn test_whole_numbers_and_limits() {
        assert!(single_error("section a\nkick @ 1\nloop 1.5\nend_section").contains("whole number"));
        assert!(single_error("section a\nkick @ 1\nend_section\nplay a*100000").contains("repeat count"));
        assert!(single_error("bpm 1e309").contains("Invalid BPM"));
        assert!(single_error("time_signature 2.5/4").contains("time signature"));
        assert!(single_error("time_signature 4/3").contains("time signature"));
        assert!(single_error("section a\nkick @ 1:100000000\nend_section").contains("too long"));
    }

    #[test]
    fn test_unterminated_string_stays_on_its_line() {
        let error = single_error("print \"oops\nsection a\nkick @ 1\nend_section");
        assert!(error.contains("Unterminated string"), "{}", error);
    }

    #[test]
    fn test_hash_comment_hint() {
        assert!(single_error("# hello there\nbpm 100").contains("Use // for comments"));
    }

    #[test]
    fn test_chord_hints() {
        assert!(single_error("section a\npiano q1 & q3\nend_section").contains("'& 3'"));
        assert!(single_error("section a\npiano q1 & 3 b\nend_section").contains("attach it to the number"));
        let (chunk, errors) = parse_source("section a\npiano q1 & 3b & 5s\nend_section");
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(count_opcode_occurrences(&chunk, 0x72), 2);
    }

    #[test]
    fn test_invalid_note_reports_once() {
        assert!(single_error("section a\npiano q1000\nend_section").contains("Invalid note: 'q1000'"));
    }

    #[test]
    fn test_unknown_wave_reports_once_with_suggestion() {
        let error = single_error("section a\nwave pianno\nend_section");
        assert!(error.contains("Did you mean 'piano'?"), "{}", error);
    }

    #[test]
    fn test_section_named_like_an_instrument_line() {
        // Instrument lines get internal names with '~', which a user can never write.
        let (chunk, errors) = parse_source("section a_synth_1\nkick @ 1\nend_section\nsection a\npiano q1\nend_section");
        assert!(errors.is_empty(), "{:?}", errors);
        assert!(chunk.strings.contains(&"a~1".to_string()));
    }

    #[test]
    fn test_bar_checks_in_other_meters() {
        let (_, errors) = parse_source("time_signature 6/8\nsection a\npiano q.1 q.3 | e1 e2 e3 e4 e5 e6 |\nend_section");
        assert!(errors.is_empty(), "{:?}", errors);
        let (_, errors) = parse_source("time_signature 7/8\nsection a\npiano q1 q1 q.1 |\nend_section");
        assert!(errors.is_empty(), "{:?}", errors);
        let error = single_error("time_signature 3/4\nsection a\npiano h1 h1 |\nend_section");
        assert!(error.contains("a 3/4 bar is 3 beats"), "{}", error);
    }

    /// Throw random token soup at the whole pipeline: it must never panic or hang.
    #[test]
    fn test_fuzz_never_panics() {
        const WORDS: &[&str] = &[
            "section",
            "end_section",
            "play",
            "a",
            "b",
            "beat",
            "loop",
            "bpm",
            "time_signature",
            "division",
            "scale",
            "AMinor",
            "D_dorian",
            "octave",
            "wave",
            "volume",
            "swing",
            "reverb",
            "then",
            "synth",
            "piano",
            "bass",
            "bell",
            "kick",
            "snare",
            "hihat",
            "crash",
            "tom1",
            "sample",
            "var",
            "print",
            "x",
            "q1",
            "h.3",
            "e_",
            "s5s",
            "w7b",
            "q.",
            "q121",
            "&",
            "|",
            "@",
            ",",
            ":",
            "*",
            "=",
            "/",
            ";",
            "1",
            "2",
            "3",
            "4",
            "0",
            "0.5",
            "66",
            "-1",
            "1e9",
            "\"x.X.o.|..x.\"",
            "\"x",
            "\"\"",
            "#",
            "é",
            "\n",
            "\n",
            "\n",
            "\r\n",
            "\t",
            "//c\n",
            "and",
        ];
        let mut state: u32 = 0x2545_F491;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state
        };
        for _ in 0..3000 {
            let length = 1 + next() % 40;
            let mut source = String::new();
            for _ in 0..length {
                source.push_str(WORDS[(next() as usize) % WORDS.len()]);
                source.push(' ');
            }
            let compiled = crate::driver::compile_with(&source, None, false, None, false);
            if compiled.ok() && compiled.song.duration_seconds() < 20.0 {
                let rendered = compiled.song.render(4000, next() % 2 == 0);
                assert!(rendered.mono().iter().all(|s| s.is_finite()), "non-finite audio for {:?}", source);
            }
        }
    }

    /// Mutate the real example songs (drop, duplicate and swap tokens): near-valid
    /// programs reach deep into the VM and renderer. Nothing may panic.
    #[test]
    fn test_fuzz_mutated_songs_never_panic() {
        let mut sources = Vec::new();
        for entry in std::fs::read_dir("examples/songs").unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "slt") {
                sources.push(std::fs::read_to_string(path).unwrap());
            }
        }
        assert!(!sources.is_empty());
        let mut state: u32 = 0x9E37_79B9;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as usize
        };
        let (mut compiled_ok, mut rendered) = (0, 0);
        for i in 0..1500 {
            let source = &sources[i % sources.len()];
            let mut tokens: Vec<&str> = source.split(' ').collect();
            for _ in 0..1 + next() % 3 {
                let k = next() % tokens.len();
                match next() % 3 {
                    0 => {
                        tokens.remove(k);
                    }
                    1 => tokens.insert(k, tokens[next() % tokens.len()]),
                    _ => {
                        let j = next() % tokens.len();
                        tokens.swap(k, j);
                    }
                }
                if tokens.is_empty() {
                    break;
                }
            }
            let mutated = tokens.join(" ");
            let compiled = crate::driver::compile_with(&mutated, None, false, None, false);
            if compiled.ok() {
                compiled_ok += 1;
                if i % 25 == 0 {
                    let song = compiled.song.render(4000, i % 2 == 0);
                    assert!(song.mono().iter().all(|s| s.is_finite()));
                    rendered += 1;
                }
            }
        }
        assert!(compiled_ok > 50, "mutations should often stay valid ({} did)", compiled_ok);
        assert!(rendered > 0);
    }

    // ---- phrases ----------------------------------------------------------------

    #[test]
    fn test_phrases_reuse_repeat_and_move() {
        let source = "phrase hook = q1 q2 q3 q4 |\nsection a\nlead hook hook+2 | hook-1*2 |\nend_section";
        let (chunk, errors) = parse_source(source);
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(count_opcode_occurrences(&chunk, 0x70), 16);
        // degrees: 1 2 3 4, then 3 4 5 6, then 0 1 2 3 twice
        let degrees: Vec<i64> = chunk
            .instructions()
            .into_iter()
            .filter(|(_, op)| *op == 0x70)
            .map(|(offset, _)| chunk.constants[chunk.read_index(offset + 1) + 3] as i64)
            .collect();
        assert_eq!(degrees, vec![1, 2, 3, 4, 3, 4, 5, 6, 0, 1, 2, 3, 0, 1, 2, 3]);
    }

    #[test]
    fn test_drum_phrases_chain_bars() {
        let source = "phrase beat = \"x...x...\"\nphrase fill = \"xxxxXXXX\"\nsection a\nkick beat*3 fill\nend_section";
        let (chunk, errors) = parse_source(source);
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(count_opcode_occurrences(&chunk, 0x54), 3 * 2 + 8);
        // And how many bars the whole pattern lasts.
        assert_eq!(count_opcode_occurrences(&chunk, 0x87), 1);
    }

    #[test]
    fn test_a_bar_carries_on_into_a_then_line() {
        let (_, errors) = parse_source("section a\n  piano wC4 | hD4\n  then hE4 | wF4 |\nend\n");
        assert!(errors.is_empty(), "{:?}", errors);
        let (_, errors) = parse_source("section a\n  piano wC4 |\n  then hE4 |\nend\n");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("Bar 2 is 2 beats"), "{}", errors[0]);
    }

    #[test]
    fn test_a_mistake_in_a_phrase_is_reported_once() {
        let (_, errors) =
            parse_source("phrase hook = qC4 D4 E4 |\nphrase d = q1 4s |\nsection a\n  piano wC4 |\n  then hook\n  piano d\nend\n");
        assert_eq!(errors.len(), 3, "{:?}", errors);
    }

    #[test]
    fn test_phrase_errors() {
        assert!(single_error("phrase hook = q1 q1 q1 |").contains("Bar 1"), "bar checks run at the definition");
        assert!(single_error("phrase piano = q1").contains("is an instrument"));
        assert!(single_error("phrase a = q1\nphrase b = \"x...\"\nsection s\npiano b\nend_section").contains("drum pattern"));
        assert!(single_error("phrase a = q120\nsection s\npiano a+5\nend_section").contains("leaves the range"));
        let (_, errors) = parse_source("phrase a = q1 q2 q3 q4 |\nsection s\npiano a-3\nend_section");
        assert!(errors.is_empty(), "moving below the root is fine: {:?}", errors);
        assert!(single_error("section s\npiano hook\nend_section").contains("define it first: phrase hook"));
    }

    // ---- diagnostics ------------------------------------------------------------

    fn rendered(source: &str) -> Vec<String> {
        let tokens = scan_tokens(source);
        let mut parser = Parser::new(&tokens.token_list, source);
        parser.set_file(Some("song.slt".to_string()));
        parser.parse();
        parser.errors()
    }

    #[test]
    fn test_errors_point_at_the_exact_spot() {
        let errors = rendered("section a\n  kik @ 1, 3\nend_section");
        assert_eq!(errors.len(), 1);
        let e = &errors[0];
        assert!(e.starts_with("error: Unknown identifier: 'kik'"), "{}", e);
        assert!(e.contains("--> song.slt:2:3"), "{}", e);
        assert!(e.contains("2 |   kik @ 1, 3"), "{}", e);
        assert!(e.contains("  |   ^^^\n"), "caret under kik:\n{}", e);
        assert!(e.contains("= help: Did you mean 'kick'?"), "{}", e);
    }

    #[test]
    fn test_bar_errors_underline_the_bar_and_say_how_to_fix() {
        let errors = rendered("time_signature 3/4\nsection a\n  harp e1 e3 e5 e8 e5 | h.1 |\nend_section");
        assert_eq!(errors.len(), 1);
        let e = &errors[0];
        assert!(e.contains("--> song.slt:3:8"), "{}", e);
        assert!(e.contains("^^^^^^^^^^^^^^^^ 2.5 beats"), "{}", e);
        assert!(e.contains("Add 0.5 beats to this bar"), "{}", e);
    }

    #[test]
    fn test_missing_things_point_after_the_last_token() {
        let errors = rendered("bpm");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("^ expected here"), "{}", errors[0]);
    }

    #[test]
    fn test_typos_recover_without_follow_on_errors() {
        // Before recovery, the misspelt time signature left the song in 4/4 and
        // every 3/4 bar below was reported too; the misspelt end_section left
        // the section open.
        let errors = rendered("time_singature 3/4\nsection a\n  harp h.1 | h.5 |\nend_secton\nplay a");
        assert_eq!(errors.len(), 2, "{:#?}", errors);
        assert!(errors[0].contains("Did you mean 'time_signature'?"));
        assert!(errors[1].contains("Did you mean 'end_section'?"));
    }

    #[test]
    fn test_drum_step_and_chord_errors_point_inside_the_line() {
        let errors = rendered("section a\n  snare \"x..y\"\n  piano q1 & q3 h1 h_ |\nend_section");
        assert_eq!(errors.len(), 2, "{:#?}", errors);
        assert!(errors[0].contains("--> song.slt:2:13") && errors[0].contains("^ not a drum step"), "{}", errors[0]);
        assert!(errors[1].contains("^^ write 3 here"), "{}", errors[1]);
    }

    #[test]
    fn test_scale_and_phrase_suggestions() {
        assert!(rendered("scale D_harmonic_minr")[0].contains("Did you mean 'D_harmonic_minor'?"));
        assert!(rendered("scale Bb_dorain")[0].contains("Did you mean 'Bb_dorian'?"));
        let errors = rendered("phrase hook = q1 q2 q3 q4 |\nsection a\n  flute hok |\nend_section");
        assert_eq!(errors.len(), 1, "{:#?}", errors);
        assert!(errors[0].contains("Did you mean the phrase 'hook'?"), "{}", errors[0]);
    }

    #[test]
    fn test_instrument_fallback_syntax() {
        let (_, errors) = parse_source("instrument grand = \"x.sfz\" or piano");
        assert!(errors.is_empty(), "{:?}", errors);
        let (_, errors) = parse_source("instrument grand = \"x.sfz\" or piano tune -12\ninstrument harp_ = \"h.sfz\" tune +10");
        assert!(errors.is_empty(), "{:?}", errors);
        assert!(single_error("instrument grand = \"x.sfz\" tune 500").contains("-100 to 100"));
        let error = single_error("instrument grand = \"x.sfz\" or pianno");
        assert!(error.contains("Did you mean 'piano'?"), "{}", error);
    }

    #[test]
    fn test_slide_syntax() {
        let (_, errors) = parse_source("section a\nbass q1 ~ q5 h1 ~ | h8 ~ q5 ~ q1 |\nend_section");
        assert!(errors.is_empty(), "{:?}", errors);
        assert!(single_error("section a\nbass q1 ~\nend_section").contains("no note follows"));
        assert!(single_error("section a\nbass q1 ~ q_ q1 q1 |\nend_section").contains("Cannot slide into a rest"));
        assert!(single_error("section a\nbass ~ q1\nend_section").contains("needs a note before it"));
    }

    #[test]
    fn test_808_is_an_instrument_name() {
        let (chunk, errors) =
            parse_source("section a\n808 q.1 q1 ~ q.8 |\nsynth 808 q1\nwave 808\nend_section\ninstrument x = \"y.sfz\" or 808");
        assert!(errors.is_empty(), "{:?}", errors);
        assert!(chunk.strings.contains(&"808".to_string()));
    }

    #[test]
    fn test_dynamics_parse_and_hairpin_errors() {
        let (chunk, errors) = parse_source("section a\npiano p q1 < q3 q5 f > h1 pp\nend_section");
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(count_opcode_occurrences(&chunk, 0x7b), 3);
        assert_eq!(count_opcode_occurrences(&chunk, 0x7c), 2);

        let (_, errors) = parse_source("section a\npiano p q1 < q3 q5\nend_section");
        assert!(errors.iter().any(|e| e.contains("needs a dynamic mark")), "{:?}", errors);
        let (_, errors) = parse_source("section a\npiano f q1 < q3 q5 p\nend_section");
        assert!(errors.iter().any(|e| e.contains("not louder")), "{:?}", errors);
        let (_, errors) = parse_source("phrase f = q1 q2\n");
        assert!(errors.iter().any(|e| e.contains("dynamic mark")), "{:?}", errors);
        // Dynamics inside a phrase travel with it.
        let (chunk, errors) = parse_source("phrase swell = p < q1 q3 h5 f |\nsection a\npiano swell swell\nend_section");
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(count_opcode_occurrences(&chunk, 0x7c), 2);
    }

    #[test]
    fn test_attack_release_and_humanize_settings() {
        let (chunk, errors) = parse_source("humanize 0.3\nsection a\nstrings attack 0.4 release 1 w1\nend_section");
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(count_opcode_occurrences(&chunk, 0x7d), 1);
        assert_eq!(count_opcode_occurrences(&chunk, 0x7e), 1);
        assert_eq!(count_opcode_occurrences(&chunk, 0x7f), 1);
        let (_, errors) = parse_source("section a\nstrings release 9 w1\nend_section");
        assert!(errors.iter().any(|e| e.contains("seconds from 0 to 4")), "{:?}", errors);
        let (_, errors) = parse_source("humanize 3");
        assert!(errors.iter().any(|e| e.contains("humanize amount")), "{:?}", errors);
    }

    #[test]
    fn test_drive_setting() {
        let (chunk, errors) = parse_source("section a\nguitar drive 0.6 e1 & 5 e1 & 5 q_ h_ |\nend_section");
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(count_opcode_occurrences(&chunk, 0x82), 1);
        let (_, errors) = parse_source("section a\nguitar drive 3 q1\nend_section");
        assert!(errors.iter().any(|e| e.contains("after 'drive'")), "{:?}", errors);
    }

    #[test]
    fn test_line_effects_and_sends() {
        // After an instrument: the line's send to the hall, its echo and its chain.
        let (chunk, errors) =
            parse_source("reverb 0.3\nsection a\npiano reverb 0.5 volume 1.6 h1 h3 |\nbass crush 0.4 lowpass 800 highpass 40 delay 0.3 w1 |\nend_section");
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(count_opcode_occurrences(&chunk, 0x76), 2, "the song's reverb and the line's");
        assert_eq!(count_opcode_occurrences(&chunk, 0x88), 1);
        assert_eq!(count_opcode_occurrences(&chunk, 0x89), 1);
        assert_eq!(count_opcode_occurrences(&chunk, 0x8a), 1);
        assert_eq!(count_opcode_occurrences(&chunk, 0x8b), 1);
        // On its own line inside a section, `reverb` has no line to belong to.
        let (_, errors) = parse_source("section a\nreverb 0.5\npiano q1\nend_section");
        assert!(errors.iter().any(|e| e.contains("right after an instrument")), "{:?}", errors);
        // Drum lines take settings before their pattern, `layer` too, in any order.
        let (chunk, errors) = parse_source(
            "section a\nsnare reverb 0.6 crush 0.3 volume 0.8 pan 0.2 \"....x...\"\nkick layer 1 delay 0.2 \"x...\"\nend_section",
        );
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(count_opcode_occurrences(&chunk, 0x8c), 4, "two drum lines opened and closed");
        // Out of range.
        for bad in [
            "pad eq 30000 -4 q1",
            "pad eq 300 30 q1",
            "pad eq low q1",
            "pad eq 300 q1",
            "pad eq 300 +-4 q1",
            "pad eq 300 - -4 q1",
            "bass compress 2 q1",
        ] {
            let (_, errors) = parse_source(&format!("section a\n{}\nend_section", bad));
            let word = if bad.contains("compress") { "after 'compress'" } else { "after 'eq'" };
            assert!(errors.iter().any(|e| e.contains(word)), "{}: {:?}", bad, errors);
        }
        let (_, errors) = parse_source("section a\npiano lowpass 5 q1\nend_section");
        assert!(errors.iter().any(|e| e.contains("after 'lowpass'")), "{:?}", errors);
        let (_, errors) = parse_source("section a\nsnare crush 2 \"x...\"\nend_section");
        assert!(errors.iter().any(|e| e.contains("after 'crush'")), "{:?}", errors);
    }
}
