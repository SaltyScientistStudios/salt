use std::collections::HashMap;

/// A diagnostic: what went wrong, where (line, and the column span when
/// known), and how to fix it.
#[derive(Debug, Clone)]
pub struct Error {
    pub line: usize,
    /// 1-based column (in characters) of the first character to underline.
    pub column: Option<usize>,
    /// How many characters to underline (at least 1).
    pub length: usize,
    pub message: String,
    /// A short note printed beside the underline.
    pub label: Option<String>,
    pub suggestion: Option<String>,
    pub context: Option<String>,
}

impl Error {
    pub fn new(line: usize, message: String) -> Self {
        Self { line, column: None, length: 1, message, label: None, suggestion: None, context: None }
    }

    pub fn with_suggestion(mut self, suggestion: String) -> Self {
        self.suggestion = Some(suggestion);
        self
    }

    pub fn with_context(mut self, context: String) -> Self {
        self.context = Some(context);
        self
    }

    /// Underline `length` characters from `column` (1-based).
    pub fn at(mut self, column: usize, length: usize) -> Self {
        self.column = Some(column.max(1));
        self.length = length.max(1);
        self
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Render in the style of modern compilers:
    ///
    /// ```text
    /// error: Unknown identifier: 'kik'
    ///   --> song.slt:12:3
    ///    |
    /// 12 |   kik @ 1, 3
    ///    |   ^^^ unknown name
    ///    |
    ///    = help: Did you mean 'kick'?
    /// ```
    pub fn render(&self, source_lines: &[&str], file: Option<&str>) -> String {
        let mut out = format!("error: {}\n", self.message);
        let width = self.line.to_string().len();
        let pad = " ".repeat(width);
        let location = match (file, self.column) {
            (Some(f), Some(c)) => format!("{}:{}:{}", f, self.line, c),
            (Some(f), None) => format!("{}:{}", f, self.line),
            (None, Some(c)) => format!("line {}, column {}", self.line, c),
            (None, None) => format!("line {}", self.line),
        };
        out.push_str(&format!("{}--> {}\n", pad, location));
        if let Some(text) = source_lines.get(self.line.saturating_sub(1)) {
            let shown = expand_tabs(text);
            out.push_str(&format!("{} |\n", pad));
            out.push_str(&format!("{} | {}\n", self.line, shown.trim_end()));
            if let Some(column) = self.column {
                let start = display_column(text, column);
                let end = display_column(text, column + self.length);
                let carets = "^".repeat((end.saturating_sub(start)).max(1));
                let label = self.label.as_ref().map(|l| format!(" {}", l)).unwrap_or_default();
                out.push_str(&format!("{} | {}{}{}\n", pad, " ".repeat(start), carets, label));
            }
        }
        if self.context.is_some() || self.suggestion.is_some() {
            out.push_str(&format!("{} |\n", pad));
        }
        if let Some(context) = &self.context {
            out.push_str(&format!("{} = note: {}\n", pad, context));
        }
        if let Some(suggestion) = &self.suggestion {
            out.push_str(&format!("{} = help: {}\n", pad, suggestion));
        }
        out.trim_end().to_string()
    }

    /// Kept for callers that want the old name.
    pub fn display(&self, source_lines: &[&str]) -> String {
        self.render(source_lines, None)
    }
}

/// Tabs shown as four spaces, so carets line up.
fn expand_tabs(text: &str) -> String {
    text.replace('\t', "    ")
}

/// Display offset (0-based, tabs expanded) of 1-based character `column`.
fn display_column(text: &str, column: usize) -> usize {
    text.chars().take(column.saturating_sub(1)).map(|c| if c == '\t' { 4 } else { 1 }).sum::<usize>()
        + column.saturating_sub(1).saturating_sub(text.chars().count())
}

pub struct ErrorReporter {
    errors: Vec<Error>,
    source_lines: Vec<String>,
    file: Option<String>,
}

impl ErrorReporter {
    pub fn new(source: &str) -> Self {
        Self { errors: Vec::new(), source_lines: source.lines().map(|s| s.to_string()).collect(), file: None }
    }

    /// Name shown in locations (`song.slt:3:5`).
    pub fn set_file(&mut self, file: Option<String>) {
        self.file = file;
    }

    pub fn add_error(&mut self, error: Error) {
        self.errors.push(error);
    }

    pub fn count(&self) -> usize {
        self.errors.len()
    }

    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    /// Render any errors against this source, sorted by position, duplicates removed.
    pub fn render(&self, errors: &[Error]) -> Vec<String> {
        let source_lines: Vec<&str> = self.source_lines.iter().map(|s| s.as_str()).collect();
        let mut sorted: Vec<&Error> = errors.iter().collect();
        sorted.sort_by_key(|e| (e.line, e.column.unwrap_or(0)));
        let mut out: Vec<String> = Vec::new();
        for e in sorted {
            let text = e.render(&source_lines, self.file.as_deref());
            if !out.contains(&text) {
                out.push(text);
            }
        }
        out
    }

    /// All errors, formatted with the offending source line.
    pub fn messages(&self) -> Vec<String> {
        self.render(&self.errors)
    }

    pub fn report_all(&self) {
        for message in self.messages() {
            eprintln!("{}\n", message);
        }
    }

    pub fn get_errors(&self) -> &[Error] {
        &self.errors
    }
}

// Common typo suggestions
pub fn get_typo_suggestion(word: &str) -> Option<String> {
    let suggestions: HashMap<&str, &str> = [
        ("divison", "division"),
        ("divsion", "division"),
        ("divison", "division"),
        ("bmp", "bpm"),
        ("bpm", "bpm"), // correct
        ("time_sigature", "time_signature"),
        ("time_signatue", "time_signature"),
        ("secton", "section"),
        ("sectoin", "section"),
        ("end_secton", "end_section"),
        ("end_sectoin", "end_section"),
        ("hi_hat", "hihat"),
        ("hihat", "hihat"), // correct
        ("kick", "kick"),   // correct
        ("snare", "snare"), // correct
        ("loop", "loop"),   // correct
        ("play", "play"),   // correct
    ]
    .iter()
    .cloned()
    .collect();

    suggestions.get(word).map(|&s| s.to_string())
}

// Check if a word might be a typo of a known keyword
pub fn check_for_typo(word: &str) -> Option<String> {
    let known_keywords = [
        "division",
        "bpm",
        "time_signature",
        "section",
        "end_section",
        "hihat",
        "kick",
        "snare",
        "loop",
        "play",
        "synth",
        "scale",
        "sample",
        "print",
        "octave",
        "wave",
        "volume",
        "reverb",
        "delay",
        "crush",
        "lowpass",
        "highpass",
        "compress",
        "swing",
        "then",
        "sidechain",
        "master",
        "instrument",
        "drumkit",
        "phrase",
    ];

    // Simple Levenshtein distance check for common typos
    for keyword in &known_keywords {
        if word != *keyword && is_similar(word, keyword) {
            return Some(keyword.to_string());
        }
    }

    None
}

fn is_similar(a: &str, b: &str) -> bool {
    if a.len() < 3 || b.len() < 3 {
        return false;
    }

    // Check for common typo patterns
    if a.len() == b.len() {
        let mut differences = 0;
        for (c1, c2) in a.chars().zip(b.chars()) {
            if c1 != c2 {
                differences += 1;
            }
        }
        return differences <= 2; // Allow up to 2 character differences
    }

    // Check for missing/extra characters
    if (a.len() as i32 - b.len() as i32).abs() <= 1 {
        let shorter = if a.len() < b.len() { a } else { b };
        let longer = if a.len() < b.len() { b } else { a };

        // Check if shorter is a subsequence of longer
        let mut short_iter = shorter.chars();
        for long_char in longer.chars() {
            if let Some(short_char) = short_iter.next() {
                if short_char == long_char {
                    continue;
                } else {
                    short_iter = shorter.chars(); // Reset
                }
            }
        }
        return short_iter.next().is_none();
    }

    false
}

/// Levenshtein edit distance between two strings.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The candidate closest to `word`, if it is plausibly a typo of it.
pub fn closest_match<'a>(word: &str, candidates: impl Iterator<Item = &'a str>) -> Option<String> {
    let limit = (word.chars().count() / 3).clamp(1, 3);
    candidates.map(|c| (edit_distance(word, c), c)).filter(|(d, _)| *d <= limit).min_by_key(|(d, _)| *d).map(|(_, c)| c.to_string())
}
