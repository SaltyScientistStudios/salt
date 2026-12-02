#[derive(Debug, PartialEq, Clone)]
pub enum TokenType {
    ParenLeft,
    ParenRight,
    BraceLeft,
    BraceRight,
    Comma,
    Dot,
    Minus,
    Plus,
    Semicolon,
    Slash,
    ForwardSlash,
    Star,
    // multiple char
    Bang,
    BangEqual,
    Equal,
    EqualEqual,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
    // Literals
    Identifier,
    String,
    Number,
    // Keywords
    And,
    Class,
    Division,
    Else,
    False,
    Fun,
    For,
    If,
    Null,
    Or,
    Print,
    Return,
    Sample,
    Super,
    This,
    True,
    Var,
    While,
    // Music keywords
    Bpm,
    KickAt,
    // Enhanced music syntax
    Section,
    EndSection,
    Play,
    Loop,
    At,
    HiHat,
    Snare,
    Kick,
    Beat,
    Intro,
    TimeSignature,
    // New synth and scale keywords
    Scale,
    Synth,
    // Unified note system - contains all note information
    Note,
    BracketLeft,
    BracketRight,
    // Operators
    Ampersand,
    Colon,
    AtSymbol,
    Pipe,
    Tilde,
    // Comments
    EOF,
    NewLine,
    Tab,
    Whitespace,
    Error,
}

#[derive(Debug, PartialEq, Clone)]
pub enum NoteType {
    Quarter,
    Half,
    Whole,
    Eighth,
    Sixteenth,
}

#[derive(Debug, PartialEq, Clone)]
pub struct NoteInfo {
    pub note_type: NoteType,
    pub is_dotted: bool,
    pub is_rest: bool,
    pub scale_degree: Option<u8>, // None for rests
    /// Semitones added to the degree: +1 for a trailing `s` (sharp), -1 for `b` (flat).
    pub accidental: i8,
    /// An absolute pitch as a MIDI note (`A4` = 69), instead of a degree.
    pub midi: Option<i32>,
    /// No length was written: it carries over from the note before.
    pub carried: bool,
    /// A length written directly before `{chord}` or `[notes]`.
    pub chord_follows: bool,
}

#[derive(Debug)]
pub struct Token<'a> {
    pub token_type: TokenType,
    pub lexeme: &'a str,
    pub line: usize,
    pub note_info: Option<NoteInfo>, // Only Some for Note tokens
}

#[derive(Debug)]
pub struct TokenList<'a> {
    pub token_list: Vec<Token<'a>>,
    pub has_error: bool,
}

pub fn scan_tokens(source: &str) -> TokenList<'_> {
    let mut start: usize;
    let mut current: usize = 0;
    let mut line: usize = 1;
    let mut tokens: Vec<Token> = Vec::new();
    let mut has_error: bool = false;
    let bytes = source.as_bytes();

    loop {
        start = current;
        if current >= source.len() {
            break;
        }
        let c = source[current..].chars().next().unwrap();
        let char_len = c.len_utf8();

        // Check if this is the start of an identifier
        if c.is_alphabetic() || c == '_' || c >= '\u{80}' {
            let mut end = current + char_len;
            while end < source.len() {
                let nc = source[end..].chars().next().unwrap();
                if nc.is_alphanumeric() || nc == '_' || nc >= '\u{80}' || nc == '#' || nc == '.' {
                    end += nc.len_utf8();
                } else {
                    break;
                }
            }
            let lexeme = &source[start..end];
            current = end;
            // Check if it's a keyword
            let mut _token_type = match lexeme {
                "and" => TokenType::And,
                "at" => TokenType::At,
                "beat" => TokenType::Beat,
                "bpm" => TokenType::Bpm,
                "class" => TokenType::Class,
                "division" => TokenType::Division,
                "else" => TokenType::Else,
                "end_section" => TokenType::EndSection,
                "false" => TokenType::False,
                "for" => TokenType::For,
                "fun" => TokenType::Fun,
                "hihat" => TokenType::HiHat,
                "hi_hat" => TokenType::HiHat,
                "if" => TokenType::If,
                "intro" => TokenType::Intro,
                "kick" => TokenType::Kick,
                "kick_at" => TokenType::KickAt,
                "loop" => TokenType::Loop,
                "null" => TokenType::Null,
                "or" => TokenType::Or,
                "play" => TokenType::Play,
                "print" => TokenType::Print,
                "return" => TokenType::Return,
                "sample" => TokenType::Sample,
                "scale" => TokenType::Scale,
                "section" => TokenType::Section,
                "snare" => TokenType::Snare,
                "super" => TokenType::Super,
                "synth" => TokenType::Synth,
                "this" => TokenType::This,
                "time_signature" => TokenType::TimeSignature,
                "true" => TokenType::True,
                "var" => TokenType::Var,
                "while" => TokenType::While,
                _ => TokenType::Identifier,
            };
            // Note names, carried lengths and chord prefixes.
            if _token_type == TokenType::Identifier {
                let next = source[end..].chars().next();
                if let Some(note_info) = parse_note_v2(lexeme, next) {
                    tokens.push(Token { token_type: TokenType::Note, lexeme, line, note_info: Some(note_info) });
                    continue;
                }
            }
            // If not a keyword, and starts with a note letter, check for note pattern
            if _token_type == TokenType::Identifier {
                let chars: Vec<char> = lexeme.chars().collect();
                if chars.len() >= 2
                    && matches!(chars[0], 'q' | 'h' | 'w' | 'e' | 's')
                    && (chars[1].is_ascii_digit() || chars[1] == '.' || chars[1] == '_')
                {
                    match parse_note(lexeme) {
                        Some(note_info) => tokens.push(Token { token_type: TokenType::Note, lexeme, line, note_info: Some(note_info) }),
                        None => {
                            tokens.push(Token { token_type: TokenType::Error, lexeme, line, note_info: None });
                            has_error = true;
                        }
                    }
                    continue;
                }
                // If it's a single note letter and the entire input is just that letter, treat as error
                if chars.len() == 1 && matches!(lexeme, "q" | "h" | "w" | "e" | "s") && lexeme == source.trim() {
                    tokens.push(Token { token_type: TokenType::Error, lexeme, line, note_info: None });
                    has_error = true;
                    continue;
                }
            }
            tokens.push(Token { token_type: _token_type, lexeme, line, note_info: None });
            continue;
        }

        // Handle single characters
        let mut lexeme = &source[start..current + char_len];
        let mut _token_type = scan_token(lexeme);
        current += char_len;

        match _token_type {
            TokenType::Whitespace => continue,
            TokenType::Tab => continue,
            TokenType::NewLine => {
                tokens.push(Token { token_type: _token_type, lexeme, line, note_info: None });
                line += 1;
                continue;
            }
            TokenType::Slash => {
                // handle comments - check if next character is also a slash
                if bytes.get(current) == Some(&b'/') {
                    // Skip the entire comment line (byte based so UTF-8 text in comments is fine)
                    while current < source.len() && bytes[current] != b'\n' {
                        current += 1;
                    }
                    continue;
                }
            }
            TokenType::Minus => {
                // If next char is a digit, treat as negative number
                if current < source.len() {
                    let next_c = source[current..].chars().next().unwrap();
                    if next_c.is_ascii_digit() {
                        // Scan the number (including decimals and scientific notation)
                        let mut end = current + next_c.len_utf8();
                        let mut has_dot = false;
                        let mut has_e = false;
                        while end < source.len() {
                            let nc = source[end..].chars().next().unwrap();
                            if nc.is_ascii_digit() {
                                end += nc.len_utf8();
                            } else if nc == '.' && !has_dot && !has_e {
                                has_dot = true;
                                end += 1;
                            } else if (nc == 'e' || nc == 'E') && !has_e {
                                has_e = true;
                                end += 1;
                                // Optional plus or minus after e
                                if end < source.len() {
                                    let after_e = source[end..].chars().next().unwrap();
                                    if after_e == '-' || after_e == '+' {
                                        end += 1;
                                    }
                                }
                            } else {
                                break;
                            }
                        }
                        lexeme = &source[start..end];
                        _token_type = TokenType::Number;
                        current = end;
                    }
                }
            }
            TokenType::Dot => {
                // Check if the dot is followed by a digit (decimal number)
                if bytes.get(current).is_some_and(|b| b.is_ascii_digit()) {
                    // This is a decimal number starting with a dot
                    let mut end = current + 1;
                    let mut has_e = false;
                    while end < source.len() {
                        let nc = source[end..].chars().next().unwrap();
                        if nc.is_ascii_digit() {
                            end += nc.len_utf8();
                        } else if (nc == 'e' || nc == 'E') && !has_e {
                            has_e = true;
                            end += 1;
                            // Optional plus or minus after e
                            if end < source.len() {
                                let after_e = source[end..].chars().next().unwrap();
                                if after_e == '-' || after_e == '+' {
                                    end += 1;
                                }
                            }
                        } else {
                            break;
                        }
                    }
                    lexeme = &source[start..end];
                    _token_type = TokenType::Number;
                    current = end;
                }
            }
            TokenType::Number => {
                // Scan the rest of the number (including decimals and scientific notation)
                let mut end = current;
                let mut has_dot = false;
                let mut has_e = false;
                while end < source.len() {
                    let nc = source[end..].chars().next().unwrap();
                    if nc.is_ascii_digit() {
                        end += nc.len_utf8();
                    } else if nc == '.' && !has_dot && !has_e {
                        has_dot = true;
                        end += 1;
                    } else if (nc == 'e' || nc == 'E') && !has_e {
                        has_e = true;
                        end += 1;
                        // Optional plus or minus after e
                        if end < source.len() {
                            let after_e = source[end..].chars().next().unwrap();
                            if after_e == '-' || after_e == '+' {
                                end += 1;
                            }
                        }
                    } else {
                        break;
                    }
                }
                lexeme = &source[start..end];
                current = end;
            }

            TokenType::String => {
                // Find the closing quote (byte based: '"' never appears inside a UTF-8 sequence)
                let line_end = source[current..].find('\n').map_or(source.len(), |o| current + o);
                match source[current..line_end].find('"') {
                    Some(offset) => {
                        let close = current + offset;
                        lexeme = &source[start + 1..close];
                        line += lexeme.matches('\n').count();
                        current = close + 1;
                    }
                    None => {
                        // Unterminated string: report it and stop scanning
                        tokens.push(Token { token_type: TokenType::Error, lexeme: &source[start..line_end], line, note_info: None });
                        has_error = true;
                        current = line_end;
                        continue;
                    }
                }
            }
            TokenType::Equal => {
                // Check for '=='
                if bytes.get(current) == Some(&b'=') {
                    lexeme = &source[start..current + 1];
                    _token_type = TokenType::EqualEqual;
                    current += 1;
                }
            }
            TokenType::Bang => {
                // Check for '!='
                if bytes.get(current) == Some(&b'=') {
                    lexeme = &source[start..current + 1];
                    _token_type = TokenType::BangEqual;
                    current += 1;
                }
            }
            TokenType::Less => {
                // Check for '<='
                if bytes.get(current) == Some(&b'=') {
                    lexeme = &source[start..current + 1];
                    _token_type = TokenType::LessEqual;
                    current += 1;
                }
            }
            TokenType::Greater => {
                // Check for '>='
                if bytes.get(current) == Some(&b'=') {
                    lexeme = &source[start..current + 1];
                    _token_type = TokenType::GreaterEqual;
                    current += 1;
                }
            }
            TokenType::Error => {
                has_error = true;
                tokens.push(Token { token_type: TokenType::Error, lexeme, line, note_info: None });
                continue;
            }
            _ => {}
        }

        tokens.push(Token { token_type: _token_type, lexeme, line, note_info: None });
    }
    tokens.push(Token { token_type: TokenType::EOF, lexeme: "", line, note_info: None });
    TokenList { token_list: tokens, has_error }
}

/// Parse a note lexeme: a length letter (w h q e s), an optional `.` (dotted),
/// then `_` (rest) or a scale degree 0-120 with an optional `s` (sharp) or `b` (flat).
pub fn parse_note(lexeme: &str) -> Option<NoteInfo> {
    let mut rest = lexeme;
    let note_type = match rest.chars().next()? {
        'q' => NoteType::Quarter,
        'h' => NoteType::Half,
        'w' => NoteType::Whole,
        'e' => NoteType::Eighth,
        's' => NoteType::Sixteenth,
        _ => return None,
    };
    rest = &rest[1..];
    let is_dotted = rest.starts_with('.');
    if is_dotted {
        rest = &rest[1..];
    }
    if rest == "_" {
        return Some(NoteInfo {
            note_type,
            is_dotted,
            is_rest: true,
            scale_degree: None,
            accidental: 0,
            midi: None,
            carried: false,
            chord_follows: false,
        });
    }
    let digits_end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
    if digits_end == 0 || digits_end > 3 {
        return None;
    }
    let degree: u8 = rest[..digits_end].parse().ok().filter(|d| *d <= 120)?;
    let accidental = match &rest[digits_end..] {
        "" => 0,
        "s" => 1,
        "b" => -1,
        _ => return None,
    };
    Some(NoteInfo {
        note_type,
        is_dotted,
        is_rest: false,
        scale_degree: Some(degree),
        accidental,
        midi: None,
        carried: false,
        chord_follows: false,
    })
}

/// The version of the salt language this build reads. A song states the version it
/// is written in with `@salt N` as its first line; a song without one is read as this
/// version. A later version that changes the syntax will be gated on that line, and
/// `salt-lang upgrade` moves songs forward.
pub const LANGUAGE_VERSION: u32 = 1;

/// The language version a song asks for: `@salt N` as its first line (blank lines
/// and comments aside), or `LANGUAGE_VERSION` without one.
pub fn source_version(source: &str) -> u32 {
    for line in source.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("@salt") {
            let number: String = rest.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
            return number.parse().unwrap_or(0);
        }
        return LANGUAGE_VERSION;
    }
    LANGUAGE_VERSION
}

/// A note name: a letter A-G, an optional `#` or `b`, and an octave 0-9 (`A4` = MIDI 69,
/// middle C = `C4`). Returns the MIDI note.
pub fn note_name_midi(text: &str) -> Option<i32> {
    let mut chars = text.chars();
    let pc = match chars.next()? {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest: &str = chars.as_str();
    let (accidental, octave) = if let Some(o) = rest.strip_prefix('#') {
        (1, o)
    } else if let Some(o) = rest.strip_prefix('b') {
        (-1, o)
    } else {
        (0, rest)
    };
    if octave.len() != 1 {
        return None;
    }
    let octave: i32 = octave.parse().ok()?;
    Some((octave + 1) * 12 + pc + accidental)
}

/// Note forms beyond a scale degree (`q.5`, `e_`): a note name after
/// the length (`q.A4`, `eBb3`), a bare note name or `_` that carries the last length
/// over (`D5`, `_`), and a bare length right before `{chord}` or `[notes]` (`q{Dm7}`).
pub fn parse_note_v2(lexeme: &str, next: Option<char>) -> Option<NoteInfo> {
    let blank = |note_type| NoteInfo {
        note_type,
        is_dotted: false,
        is_rest: false,
        scale_degree: None,
        accidental: 0,
        midi: None,
        carried: false,
        chord_follows: false,
    };
    if lexeme == "_" {
        return Some(NoteInfo { is_rest: true, carried: true, ..blank(NoteType::Quarter) });
    }
    if let Some(midi) = note_name_midi(lexeme) {
        return Some(NoteInfo { midi: Some(midi), carried: true, ..blank(NoteType::Quarter) });
    }
    let note_type = match lexeme.chars().next()? {
        'q' => NoteType::Quarter,
        'h' => NoteType::Half,
        'w' => NoteType::Whole,
        'e' => NoteType::Eighth,
        's' => NoteType::Sixteenth,
        _ => return None,
    };
    let mut rest = &lexeme[1..];
    let is_dotted = rest.starts_with('.');
    if is_dotted {
        rest = &rest[1..];
    }
    if rest.is_empty() {
        return matches!(next, Some('{') | Some('[')).then(|| NoteInfo { is_dotted, chord_follows: true, ..blank(note_type) });
    }
    if let Some(midi) = note_name_midi(rest) {
        return Some(NoteInfo { is_dotted, midi: Some(midi), ..blank(note_type) });
    }
    None
}

fn scan_token(source: &str) -> TokenType {
    match source {
        "(" => TokenType::ParenLeft,
        ")" => TokenType::ParenRight,
        "{" => TokenType::BraceLeft,
        "}" => TokenType::BraceRight,
        ";" => TokenType::Semicolon,
        "," => TokenType::Comma,
        "." => TokenType::Dot,
        "+" => TokenType::Plus,
        "-" => TokenType::Minus,
        "*" => TokenType::Star,
        "/" => TokenType::Slash,
        "\\" => TokenType::ForwardSlash,
        "\t" => TokenType::Tab,
        "\n" => TokenType::NewLine,
        "!" => TokenType::Bang,
        "=" => TokenType::Equal,
        "<" => TokenType::Less,
        ">" => TokenType::Greater,
        "\"" => TokenType::String,
        "&" => TokenType::Ampersand,
        ":" => TokenType::Colon,
        "@" => TokenType::AtSymbol,
        "~" => TokenType::Tilde,
        "|" => TokenType::Pipe,
        "[" => TokenType::BracketLeft,
        "]" => TokenType::BracketRight,
        "0" => TokenType::Number,
        "1" => TokenType::Number,
        "2" => TokenType::Number,
        "3" => TokenType::Number,
        "4" => TokenType::Number,
        "5" => TokenType::Number,
        "6" => TokenType::Number,
        "7" => TokenType::Number,
        "8" => TokenType::Number,
        "9" => TokenType::Number,
        " " => TokenType::Whitespace,
        "\r" => TokenType::Whitespace,
        _ => {
            // Check if it's a valid identifier start character
            if let Some(c) = source.chars().next() {
                if c.is_alphabetic() || c == '_' || c >= '\u{80}' {
                    TokenType::Identifier
                } else {
                    TokenType::Error
                }
            } else {
                TokenType::Error
            }
        }
    }
}

impl std::fmt::Display for Token<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} {} {}", self.token_type, self.lexeme, self.line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! assert_token_types {
    ($command:expr, $(($token_type:expr, $lexeme:expr)),*) => {
        let tokens = scan_tokens($command).token_list;
        let mut index = 0;
        $(
            let (expected_token_type, expected_lexeme) = ($token_type, $lexeme);
            let token = tokens.get(index).unwrap();
            assert_eq!(token.token_type, expected_token_type);
            assert_eq!(token.lexeme, expected_lexeme);
            index += 1;
        )*
        assert_eq!(tokens.len(), index);
    };
    }

    macro_rules! assert_note_tokens {
    ($command:expr, $(($token_type:expr, $lexeme:expr, $note_type:expr, $is_dotted:expr, $is_rest:expr, $scale_degree:expr)),*) => {
        let tokens = scan_tokens($command).token_list;
        let mut index = 0;
        $(
            let (expected_token_type, expected_lexeme, expected_note_type, expected_is_dotted, expected_is_rest, expected_scale_degree) =
                ($token_type, $lexeme, $note_type, $is_dotted, $is_rest, $scale_degree);
            let token = tokens.get(index).unwrap();
            assert_eq!(token.token_type, expected_token_type);
            assert_eq!(token.lexeme, expected_lexeme);
            if let Some(note_info) = &token.note_info {
                assert_eq!(note_info.note_type, expected_note_type);
                assert_eq!(note_info.is_dotted, expected_is_dotted);
                assert_eq!(note_info.is_rest, expected_is_rest);
                assert_eq!(note_info.scale_degree, expected_scale_degree);
            } else {
                panic!("Expected note_info to be Some for Note token");
            }
            index += 1;
        )*
        assert_eq!(tokens.len() - 1, index); // -1 for EOF
    };
    }
    #[test]
    fn scan_tokens_returns_parentheses() {
        assert_token_types!("()", (TokenType::ParenLeft, "("), (TokenType::ParenRight, ")"), (TokenType::EOF, ""));
    }

    #[test]
    fn scan_tokens_returns_braces() {
        assert_token_types!("{}", (TokenType::BraceLeft, "{"), (TokenType::BraceRight, "}"), (TokenType::EOF, ""));
    }

    #[test]
    fn scan_tokens_returns_number_identifier_number() {
        assert_token_types!("1.0a290", (TokenType::Number, "1.0"), (TokenType::Identifier, "a290"), (TokenType::EOF, ""));
    }

    #[test]
    fn scan_tokens_returns_commadotminusplus() {
        assert_token_types!(
            ",.-+",
            (TokenType::Comma, ","),
            (TokenType::Dot, "."),
            (TokenType::Minus, "-"),
            (TokenType::Plus, "+"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_returns_equal_equalequal() {
        assert_token_types!(
            "= == ! != < <= > >=",
            (TokenType::Equal, "="),
            (TokenType::EqualEqual, "=="),
            (TokenType::Bang, "!"),
            (TokenType::BangEqual, "!="),
            (TokenType::Less, "<"),
            (TokenType::LessEqual, "<="),
            (TokenType::Greater, ">"),
            (TokenType::GreaterEqual, ">="),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_returns_print_string_semicolon_eof() {
        assert_token_types!(
            "print \"hello world\";",
            (TokenType::Print, "print"),
            (TokenType::String, "hello world"),
            (TokenType::Semicolon, ";"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_returns_literal_equal_number() {
        assert_token_types!(
            "var xxx = 1;",
            (TokenType::Var, "var"),
            (TokenType::Identifier, "xxx"),
            (TokenType::Equal, "="),
            (TokenType::Number, "1"),
            (TokenType::Semicolon, ";"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_minus_returns_correct_tokens() {
        assert_token_types!(
            "-109 - 20; -(20 * 30);",
            (TokenType::Number, "-109"),
            (TokenType::Minus, "-"),
            (TokenType::Number, "20"),
            (TokenType::Semicolon, ";"),
            (TokenType::Minus, "-"),
            (TokenType::ParenLeft, "("),
            (TokenType::Number, "20"),
            (TokenType::Star, "*"),
            (TokenType::Number, "30"),
            (TokenType::ParenRight, ")"),
            (TokenType::Semicolon, ";"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_number() {
        assert_token_types!(
            "1; 1.0; 20.20; -120.3;",
            (TokenType::Number, "1"),
            (TokenType::Semicolon, ";"),
            (TokenType::Number, "1.0"),
            (TokenType::Semicolon, ";"),
            (TokenType::Number, "20.20"),
            (TokenType::Semicolon, ";"),
            (TokenType::Number, "-120.3"),
            (TokenType::Semicolon, ";"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_newline() {
        let _tokens = scan_tokens("var x = 1;\nvar y = 2;\n");

        assert_token_types!(
            "var x = 1;\nvar y = 2;\n",
            (TokenType::Var, "var"),
            (TokenType::Identifier, "x"),
            (TokenType::Equal, "="),
            (TokenType::Number, "1"),
            (TokenType::Semicolon, ";"),
            (TokenType::NewLine, "\n"),
            (TokenType::Var, "var"),
            (TokenType::Identifier, "y"),
            (TokenType::Equal, "="),
            (TokenType::Number, "2"),
            (TokenType::Semicolon, ";"),
            (TokenType::NewLine, "\n"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_music_keywords() {
        assert_token_types!(
            "bpm 140 time_signature 4/4 section intro kick @ 1 hihat @ 2,3,4 snare @ 3 loop 4 end_section",
            (TokenType::Bpm, "bpm"),
            (TokenType::Number, "140"),
            (TokenType::TimeSignature, "time_signature"),
            (TokenType::Number, "4"),
            (TokenType::Slash, "/"),
            (TokenType::Number, "4"),
            (TokenType::Section, "section"),
            (TokenType::Intro, "intro"),
            (TokenType::Kick, "kick"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "1"),
            (TokenType::HiHat, "hihat"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "2"),
            (TokenType::Comma, ","),
            (TokenType::Number, "3"),
            (TokenType::Comma, ","),
            (TokenType::Number, "4"),
            (TokenType::Snare, "snare"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "3"),
            (TokenType::Loop, "loop"),
            (TokenType::Number, "4"),
            (TokenType::EndSection, "end_section"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_comments() {
        assert_token_types!(
            "// this is a comment\nbpm 140 // another comment",
            (TokenType::NewLine, "\n"),
            (TokenType::Bpm, "bpm"),
            (TokenType::Number, "140"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_music_syntax_with_spaces() {
        assert_token_types!(
            "section intro\n  kick @ 1\n  hihat @ 2,3,4\n  loop 4\nend_section",
            (TokenType::Section, "section"),
            (TokenType::Intro, "intro"),
            (TokenType::NewLine, "\n"),
            (TokenType::Kick, "kick"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "1"),
            (TokenType::NewLine, "\n"),
            (TokenType::HiHat, "hihat"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "2"),
            (TokenType::Comma, ","),
            (TokenType::Number, "3"),
            (TokenType::Comma, ","),
            (TokenType::Number, "4"),
            (TokenType::NewLine, "\n"),
            (TokenType::Loop, "loop"),
            (TokenType::Number, "4"),
            (TokenType::NewLine, "\n"),
            (TokenType::EndSection, "end_section"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_play_syntax() {
        assert_token_types!(
            "play intro, verse, intro",
            (TokenType::Play, "play"),
            (TokenType::Intro, "intro"),
            (TokenType::Comma, ","),
            (TokenType::Identifier, "verse"),
            (TokenType::Comma, ","),
            (TokenType::Intro, "intro"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_ampersand_and_colon() {
        assert_token_types!(
            "kick @ 1 & 3 hihat @ 1:4",
            (TokenType::Kick, "kick"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "1"),
            (TokenType::Ampersand, "&"),
            (TokenType::Number, "3"),
            (TokenType::HiHat, "hihat"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "1"),
            (TokenType::Colon, ":"),
            (TokenType::Number, "4"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_variable_assignment() {
        assert_token_types!(
            "var x = 1\nvar y = 2\nprint x and y",
            (TokenType::Var, "var"),
            (TokenType::Identifier, "x"),
            (TokenType::Equal, "="),
            (TokenType::Number, "1"),
            (TokenType::NewLine, "\n"),
            (TokenType::Var, "var"),
            (TokenType::Identifier, "y"),
            (TokenType::Equal, "="),
            (TokenType::Number, "2"),
            (TokenType::NewLine, "\n"),
            (TokenType::Print, "print"),
            (TokenType::Identifier, "x"),
            (TokenType::And, "and"),
            (TokenType::Identifier, "y"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_string_literals() {
        assert_token_types!(
            "print \"hello world\"\nprint \"test string\"",
            (TokenType::Print, "print"),
            (TokenType::String, "hello world"),
            (TokenType::NewLine, "\n"),
            (TokenType::Print, "print"),
            (TokenType::String, "test string"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_complex_music_structure() {
        assert_token_types!(
            "section verse\n  time_signature 3/4\n  bpm 280\n  kick @ 1,2\n  snare @ 3\n  loop 4\nend_section",
            (TokenType::Section, "section"),
            (TokenType::Identifier, "verse"),
            (TokenType::NewLine, "\n"),
            (TokenType::TimeSignature, "time_signature"),
            (TokenType::Number, "3"),
            (TokenType::Slash, "/"),
            (TokenType::Number, "4"),
            (TokenType::NewLine, "\n"),
            (TokenType::Bpm, "bpm"),
            (TokenType::Number, "280"),
            (TokenType::NewLine, "\n"),
            (TokenType::Kick, "kick"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "1"),
            (TokenType::Comma, ","),
            (TokenType::Number, "2"),
            (TokenType::NewLine, "\n"),
            (TokenType::Snare, "snare"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "3"),
            (TokenType::NewLine, "\n"),
            (TokenType::Loop, "loop"),
            (TokenType::Number, "4"),
            (TokenType::NewLine, "\n"),
            (TokenType::EndSection, "end_section"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_edge_cases() {
        let _tokens = scan_tokens("var x = 1;\nvar y = 2;\n");

        assert_token_types!(
            "var x = 1;\nvar y = 2;\n",
            (TokenType::Var, "var"),
            (TokenType::Identifier, "x"),
            (TokenType::Equal, "="),
            (TokenType::Number, "1"),
            (TokenType::Semicolon, ";"),
            (TokenType::NewLine, "\n"),
            (TokenType::Var, "var"),
            (TokenType::Identifier, "y"),
            (TokenType::Equal, "="),
            (TokenType::Number, "2"),
            (TokenType::Semicolon, ";"),
            (TokenType::NewLine, "\n"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_empty_string() {
        let tokens = scan_tokens("");
        assert_eq!(tokens.token_list.len(), 1);
        assert_eq!(tokens.token_list[0].token_type, TokenType::EOF);
        assert!(!tokens.has_error);
    }

    #[test]
    fn scan_tokens_whitespace_only() {
        let tokens = scan_tokens("   \n\t   ");
        assert_eq!(tokens.token_list.len(), 2);
        assert_eq!(tokens.token_list[0].token_type, TokenType::NewLine);
        assert_eq!(tokens.token_list[1].token_type, TokenType::EOF);
        assert!(!tokens.has_error);
    }

    #[test]
    fn scan_tokens_unknown_characters() {
        let tokens = scan_tokens("var x = 1; @#$%");
        assert!(tokens.has_error);
        // Should still parse the valid part
        assert_eq!(tokens.token_list[0].token_type, TokenType::Var);
    }

    #[test]
    fn scan_tokens_numbers_edge_cases() {
        assert_token_types!(
            "0 0.0 .5 1.5e2 1.5e-2",
            (TokenType::Number, "0"),
            (TokenType::Number, "0.0"),
            (TokenType::Number, ".5"),
            (TokenType::Number, "1.5e2"),
            (TokenType::Number, "1.5e-2"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_strings_edge_cases() {
        assert_token_types!(
            "\"\" \"hello\" \"hello world\" \"\\n\\t\"",
            (TokenType::String, ""),
            (TokenType::String, "hello"),
            (TokenType::String, "hello world"),
            (TokenType::String, "\\n\\t"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_identifiers_edge_cases() {
        assert_token_types!(
            "a a1 a_1 _a1 a1_",
            (TokenType::Identifier, "a"),
            (TokenType::Identifier, "a1"),
            (TokenType::Identifier, "a_1"),
            (TokenType::Identifier, "_a1"),
            (TokenType::Identifier, "a1_"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_operators_edge_cases() {
        assert_token_types!(
            "== != <= >= < > =",
            (TokenType::EqualEqual, "=="),
            (TokenType::BangEqual, "!="),
            (TokenType::LessEqual, "<="),
            (TokenType::GreaterEqual, ">="),
            (TokenType::Less, "<"),
            (TokenType::Greater, ">"),
            (TokenType::Equal, "="),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_music_specific_edge_cases() {
        assert_token_types!(
            "hi_hat hihat kick snare",
            (TokenType::HiHat, "hi_hat"),
            (TokenType::HiHat, "hihat"),
            (TokenType::Kick, "kick"),
            (TokenType::Snare, "snare"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_time_signature_edge_cases() {
        assert_token_types!(
            "time_signature 1/1 2/2 3/4 4/4 6/8 12/8",
            (TokenType::TimeSignature, "time_signature"),
            (TokenType::Number, "1"),
            (TokenType::Slash, "/"),
            (TokenType::Number, "1"),
            (TokenType::Number, "2"),
            (TokenType::Slash, "/"),
            (TokenType::Number, "2"),
            (TokenType::Number, "3"),
            (TokenType::Slash, "/"),
            (TokenType::Number, "4"),
            (TokenType::Number, "4"),
            (TokenType::Slash, "/"),
            (TokenType::Number, "4"),
            (TokenType::Number, "6"),
            (TokenType::Slash, "/"),
            (TokenType::Number, "8"),
            (TokenType::Number, "12"),
            (TokenType::Slash, "/"),
            (TokenType::Number, "8"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_instrument_patterns() {
        assert_token_types!(
            "kick @ 1,2,3,4 snare @ 2,4 hihat @ 1:4",
            (TokenType::Kick, "kick"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "1"),
            (TokenType::Comma, ","),
            (TokenType::Number, "2"),
            (TokenType::Comma, ","),
            (TokenType::Number, "3"),
            (TokenType::Comma, ","),
            (TokenType::Number, "4"),
            (TokenType::Snare, "snare"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "2"),
            (TokenType::Comma, ","),
            (TokenType::Number, "4"),
            (TokenType::HiHat, "hihat"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "1"),
            (TokenType::Colon, ":"),
            (TokenType::Number, "4"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_ampersand_patterns() {
        assert_token_types!(
            "kick @ 1 & 3 snare @ 2 & 4",
            (TokenType::Kick, "kick"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "1"),
            (TokenType::Ampersand, "&"),
            (TokenType::Number, "3"),
            (TokenType::Snare, "snare"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "2"),
            (TokenType::Ampersand, "&"),
            (TokenType::Number, "4"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_sample_declarations() {
        assert_token_types!(
            "sample kick = \"kick-1.wav\" sample snare = \"snare-1.wav\"",
            (TokenType::Sample, "sample"),
            (TokenType::Kick, "kick"),
            (TokenType::Equal, "="),
            (TokenType::String, "kick-1.wav"),
            (TokenType::Sample, "sample"),
            (TokenType::Snare, "snare"),
            (TokenType::Equal, "="),
            (TokenType::String, "snare-1.wav"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_section_declarations() {
        assert_token_types!(
            "section intro end_section section verse end_section",
            (TokenType::Section, "section"),
            (TokenType::Intro, "intro"),
            (TokenType::EndSection, "end_section"),
            (TokenType::Section, "section"),
            (TokenType::Identifier, "verse"),
            (TokenType::EndSection, "end_section"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_play_statements() {
        assert_token_types!(
            "play intro, verse, chorus",
            (TokenType::Play, "play"),
            (TokenType::Intro, "intro"),
            (TokenType::Comma, ","),
            (TokenType::Identifier, "verse"),
            (TokenType::Comma, ","),
            (TokenType::Identifier, "chorus"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_loop_statements() {
        assert_token_types!(
            "loop 4 loop 8",
            (TokenType::Loop, "loop"),
            (TokenType::Number, "4"),
            (TokenType::Loop, "loop"),
            (TokenType::Number, "8"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_bpm_statements() {
        assert_token_types!(
            "bpm 120 bpm 140",
            (TokenType::Bpm, "bpm"),
            (TokenType::Number, "120"),
            (TokenType::Bpm, "bpm"),
            (TokenType::Number, "140"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_mixed_content() {
        assert_token_types!(
            "// Comment\nbpm 120\nsection intro\n  kick @ 1,3\n  snare @ 2,4\nend_section",
            (TokenType::NewLine, "\n"),
            (TokenType::Bpm, "bpm"),
            (TokenType::Number, "120"),
            (TokenType::NewLine, "\n"),
            (TokenType::Section, "section"),
            (TokenType::Intro, "intro"),
            (TokenType::NewLine, "\n"),
            (TokenType::Kick, "kick"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "1"),
            (TokenType::Comma, ","),
            (TokenType::Number, "3"),
            (TokenType::NewLine, "\n"),
            (TokenType::Snare, "snare"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Number, "2"),
            (TokenType::Comma, ","),
            (TokenType::Number, "4"),
            (TokenType::NewLine, "\n"),
            (TokenType::EndSection, "end_section"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_unicode_identifiers() {
        let tokens = scan_tokens("var café = 1; var naïve = 2;");
        assert!(!tokens.has_error);
        // Should handle unicode identifiers gracefully
        assert_eq!(tokens.token_list[0].token_type, TokenType::Var);
    }

    #[test]
    fn scan_tokens_line_numbers() {
        let tokens = scan_tokens("var x = 1;\nvar y = 2;");
        assert_eq!(tokens.token_list[0].line, 1); // var
        assert_eq!(tokens.token_list[1].line, 1); // x
        assert_eq!(tokens.token_list[2].line, 1); // =
        assert_eq!(tokens.token_list[3].line, 1); // 1
        assert_eq!(tokens.token_list[4].line, 1); // ;
        assert_eq!(tokens.token_list[5].line, 1); // \n
        assert_eq!(tokens.token_list[6].line, 2); // var (second line)
    }

    #[test]
    fn scan_tokens_scientific_notation_edge_cases() {
        assert_token_types!(
            "1e2 1.5e-2 1e+3 1.23e4 1e0 1e-0",
            (TokenType::Number, "1e2"),
            (TokenType::Number, "1.5e-2"),
            (TokenType::Number, "1e+3"),
            (TokenType::Number, "1.23e4"),
            (TokenType::Number, "1e0"),
            (TokenType::Number, "1e-0"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_negative_number_edge_cases() {
        assert_token_types!(
            "-1 -1.5 -1e2 -1.5e-2 -0 -0.0",
            (TokenType::Number, "-1"),
            (TokenType::Number, "-1.5"),
            (TokenType::Number, "-1e2"),
            (TokenType::Number, "-1.5e-2"),
            (TokenType::Number, "-0"),
            (TokenType::Number, "-0.0"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_unicode_identifier_edge_cases() {
        assert_token_types!(
            "café naïve résumé 变量 変数",
            (TokenType::Identifier, "café"),
            (TokenType::Identifier, "naïve"),
            (TokenType::Identifier, "résumé"),
            (TokenType::Identifier, "变量"),
            (TokenType::Identifier, "変数"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_mixed_whitespace_handling() {
        assert_token_types!(
            "a\tb\nc d\te\nf",
            (TokenType::Identifier, "a"),
            (TokenType::Identifier, "b"),
            (TokenType::NewLine, "\n"),
            (TokenType::Identifier, "c"),
            (TokenType::Identifier, "d"),
            (TokenType::Identifier, "e"),
            (TokenType::NewLine, "\n"),
            (TokenType::Identifier, "f"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_error_propagation() {
        let tokens = scan_tokens("var x = 1; # $ % &");
        assert!(tokens.has_error);
        // Should still parse valid tokens
        assert_eq!(tokens.token_list[0].token_type, TokenType::Var);
        assert_eq!(tokens.token_list[1].token_type, TokenType::Identifier);
        assert_eq!(tokens.token_list[2].token_type, TokenType::Equal);
        assert_eq!(tokens.token_list[3].token_type, TokenType::Number);
        assert_eq!(tokens.token_list[4].token_type, TokenType::Semicolon);
        // Should have error tokens
        assert_eq!(tokens.token_list[5].token_type, TokenType::Error);
        assert_eq!(tokens.token_list[6].token_type, TokenType::Error);
        assert_eq!(tokens.token_list[7].token_type, TokenType::Error);
        // Ampersand should be valid
        assert_eq!(tokens.token_list[8].token_type, TokenType::Ampersand);
    }

    #[test]
    fn scan_tokens_identifier_with_unicode_numbers() {
        assert_token_types!(
            "var1 var_1 var_变量 var_123_变量",
            (TokenType::Identifier, "var1"),
            (TokenType::Identifier, "var_1"),
            (TokenType::Identifier, "var_变量"),
            (TokenType::Identifier, "var_123_变量"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_decimal_edge_cases() {
        assert_token_types!(
            ".5 .123 .0 .5e2 .5e-2",
            (TokenType::Number, ".5"),
            (TokenType::Number, ".123"),
            (TokenType::Number, ".0"),
            (TokenType::Number, ".5e2"),
            (TokenType::Number, ".5e-2"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_scale_and_synth_keywords() {
        assert_token_types!(
            "scale CMajor synth @ q1, q3, q5",
            (TokenType::Scale, "scale"),
            (TokenType::Identifier, "CMajor"),
            (TokenType::Synth, "synth"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Note, "q1"),
            (TokenType::Comma, ","),
            (TokenType::Note, "q3"),
            (TokenType::Comma, ","),
            (TokenType::Note, "q5"),
            (TokenType::EOF, "")
        );
    }

    #[test]
    fn scan_tokens_quarter_notes_and_rests() {
        assert_note_tokens!(
            "q1 q3 q5 q_ q2 q4 q6 q7 q8 q9 q0",
            (TokenType::Note, "q1", NoteType::Quarter, false, false, Some(1)),
            (TokenType::Note, "q3", NoteType::Quarter, false, false, Some(3)),
            (TokenType::Note, "q5", NoteType::Quarter, false, false, Some(5)),
            (TokenType::Note, "q_", NoteType::Quarter, false, true, None),
            (TokenType::Note, "q2", NoteType::Quarter, false, false, Some(2)),
            (TokenType::Note, "q4", NoteType::Quarter, false, false, Some(4)),
            (TokenType::Note, "q6", NoteType::Quarter, false, false, Some(6)),
            (TokenType::Note, "q7", NoteType::Quarter, false, false, Some(7)),
            (TokenType::Note, "q8", NoteType::Quarter, false, false, Some(8)),
            (TokenType::Note, "q9", NoteType::Quarter, false, false, Some(9)),
            (TokenType::Note, "q0", NoteType::Quarter, false, false, Some(0))
        );
    }

    #[test]
    fn scan_tokens_half_whole_eighth_notes_and_rests() {
        assert_note_tokens!(
            "h1 h2 h_ w1 w_ e1 e2 e_ e8",
            (TokenType::Note, "h1", NoteType::Half, false, false, Some(1)),
            (TokenType::Note, "h2", NoteType::Half, false, false, Some(2)),
            (TokenType::Note, "h_", NoteType::Half, false, true, None),
            (TokenType::Note, "w1", NoteType::Whole, false, false, Some(1)),
            (TokenType::Note, "w_", NoteType::Whole, false, true, None),
            (TokenType::Note, "e1", NoteType::Eighth, false, false, Some(1)),
            (TokenType::Note, "e2", NoteType::Eighth, false, false, Some(2)),
            (TokenType::Note, "e_", NoteType::Eighth, false, true, None),
            (TokenType::Note, "e8", NoteType::Eighth, false, false, Some(8))
        );
    }

    #[test]
    fn scan_tokens_mixed_note_types() {
        assert_note_tokens!(
            "q1 h1 w1 e1 q_ h_ w_ e_",
            (TokenType::Note, "q1", NoteType::Quarter, false, false, Some(1)),
            (TokenType::Note, "h1", NoteType::Half, false, false, Some(1)),
            (TokenType::Note, "w1", NoteType::Whole, false, false, Some(1)),
            (TokenType::Note, "e1", NoteType::Eighth, false, false, Some(1)),
            (TokenType::Note, "q_", NoteType::Quarter, false, true, None),
            (TokenType::Note, "h_", NoteType::Half, false, true, None),
            (TokenType::Note, "w_", NoteType::Whole, false, true, None),
            (TokenType::Note, "e_", NoteType::Eighth, false, true, None)
        );
    }

    #[test]
    fn scan_tokens_dotted_notes() {
        assert_note_tokens!(
            "q.1 h.2 w.3 e.4 q.5 h.6 w.7 e.8",
            (TokenType::Note, "q.1", NoteType::Quarter, true, false, Some(1)),
            (TokenType::Note, "h.2", NoteType::Half, true, false, Some(2)),
            (TokenType::Note, "w.3", NoteType::Whole, true, false, Some(3)),
            (TokenType::Note, "e.4", NoteType::Eighth, true, false, Some(4)),
            (TokenType::Note, "q.5", NoteType::Quarter, true, false, Some(5)),
            (TokenType::Note, "h.6", NoteType::Half, true, false, Some(6)),
            (TokenType::Note, "w.7", NoteType::Whole, true, false, Some(7)),
            (TokenType::Note, "e.8", NoteType::Eighth, true, false, Some(8))
        );
    }

    #[test]
    fn scan_tokens_incomplete_dotted_notes_error() {
        let tokens = scan_tokens("q. h. w. e.");
        assert!(tokens.has_error);
        // Should have error tokens for incomplete dotted notes
        assert_eq!(tokens.token_list[0].token_type, TokenType::Error);
        assert_eq!(tokens.token_list[1].token_type, TokenType::Error);
        assert_eq!(tokens.token_list[2].token_type, TokenType::Error);
        assert_eq!(tokens.token_list[3].token_type, TokenType::Error);
    }

    #[test]
    fn scan_tokens_valid_notes_and_rests() {
        assert_note_tokens!(
            "q1 h2 w3 e4 q_ h_ w_ e_ q.1 h.2 w.3 e.4 q._ h._ w._ e._",
            (TokenType::Note, "q1", NoteType::Quarter, false, false, Some(1)),
            (TokenType::Note, "h2", NoteType::Half, false, false, Some(2)),
            (TokenType::Note, "w3", NoteType::Whole, false, false, Some(3)),
            (TokenType::Note, "e4", NoteType::Eighth, false, false, Some(4)),
            (TokenType::Note, "q_", NoteType::Quarter, false, true, None),
            (TokenType::Note, "h_", NoteType::Half, false, true, None),
            (TokenType::Note, "w_", NoteType::Whole, false, true, None),
            (TokenType::Note, "e_", NoteType::Eighth, false, true, None),
            (TokenType::Note, "q.1", NoteType::Quarter, true, false, Some(1)),
            (TokenType::Note, "h.2", NoteType::Half, true, false, Some(2)),
            (TokenType::Note, "w.3", NoteType::Whole, true, false, Some(3)),
            (TokenType::Note, "e.4", NoteType::Eighth, true, false, Some(4)),
            (TokenType::Note, "q._", NoteType::Quarter, true, true, None),
            (TokenType::Note, "h._", NoteType::Half, true, true, None),
            (TokenType::Note, "w._", NoteType::Whole, true, true, None),
            (TokenType::Note, "e._", NoteType::Eighth, true, true, None)
        );
    }

    #[test]
    fn scan_tokens_invalid_note_patterns() {
        let invalid_patterns = ["q", "q.", "q1.", "q1_", "q.1_", "q..1", "q.1.", "q1.2", "q._1", "q1.2_", "q.1.2", "e.", "h.", "w."];
        for pattern in &invalid_patterns {
            let tokens = scan_tokens(pattern);
            let first_token = tokens.token_list.iter().find(|t| t.token_type != TokenType::EOF).unwrap();
            assert_eq!(
                first_token.token_type,
                TokenType::Error,
                "Expected error for pattern '{}', got {:?} for lexeme {}",
                pattern,
                first_token.token_type,
                first_token.lexeme
            );
        }
    }

    #[test]
    fn scan_tokens_synth_syntax_with_rests() {
        assert_token_types!(
            "synth @ q1, q_, q3, q_",
            (TokenType::Synth, "synth"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Note, "q1"),
            (TokenType::Comma, ","),
            (TokenType::Note, "q_"),
            (TokenType::Comma, ","),
            (TokenType::Note, "q3"),
            (TokenType::Comma, ","),
            (TokenType::Note, "q_"),
            (TokenType::EOF, "")
        );
        // Check note_info for the note tokens
        let tokens = scan_tokens("synth @ q1, q_, q3, q_").token_list;
        assert_eq!(
            tokens[2].note_info,
            Some(NoteInfo {
                note_type: NoteType::Quarter,
                is_dotted: false,
                is_rest: false,
                scale_degree: Some(1),
                accidental: 0,
                midi: None,
                carried: false,
                chord_follows: false
            })
        );
        assert_eq!(
            tokens[4].note_info,
            Some(NoteInfo {
                note_type: NoteType::Quarter,
                is_dotted: false,
                is_rest: true,
                scale_degree: None,
                accidental: 0,
                midi: None,
                carried: false,
                chord_follows: false
            })
        );
        assert_eq!(
            tokens[6].note_info,
            Some(NoteInfo {
                note_type: NoteType::Quarter,
                is_dotted: false,
                is_rest: false,
                scale_degree: Some(3),
                accidental: 0,
                midi: None,
                carried: false,
                chord_follows: false
            })
        );
        assert_eq!(
            tokens[8].note_info,
            Some(NoteInfo {
                note_type: NoteType::Quarter,
                is_dotted: false,
                is_rest: true,
                scale_degree: None,
                accidental: 0,
                midi: None,
                carried: false,
                chord_follows: false
            })
        );
    }

    #[test]
    fn scan_tokens_complex_synth_pattern() {
        assert_token_types!(
            "synth @ q1, q1, q_, q_ synth @ q3, q_, q3, q_",
            (TokenType::Synth, "synth"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Note, "q1"),
            (TokenType::Comma, ","),
            (TokenType::Note, "q1"),
            (TokenType::Comma, ","),
            (TokenType::Note, "q_"),
            (TokenType::Comma, ","),
            (TokenType::Note, "q_"),
            (TokenType::Synth, "synth"),
            (TokenType::AtSymbol, "@"),
            (TokenType::Note, "q3"),
            (TokenType::Comma, ","),
            (TokenType::Note, "q_"),
            (TokenType::Comma, ","),
            (TokenType::Note, "q3"),
            (TokenType::Comma, ","),
            (TokenType::Note, "q_"),
            (TokenType::EOF, "")
        );
        let tokens = scan_tokens("synth @ q1, q1, q_, q_ synth @ q3, q_, q3, q_").token_list;
        assert_eq!(
            tokens[2].note_info,
            Some(NoteInfo {
                note_type: NoteType::Quarter,
                is_dotted: false,
                is_rest: false,
                scale_degree: Some(1),
                accidental: 0,
                midi: None,
                carried: false,
                chord_follows: false
            })
        );
        assert_eq!(
            tokens[4].note_info,
            Some(NoteInfo {
                note_type: NoteType::Quarter,
                is_dotted: false,
                is_rest: false,
                scale_degree: Some(1),
                accidental: 0,
                midi: None,
                carried: false,
                chord_follows: false
            })
        );
        assert_eq!(
            tokens[6].note_info,
            Some(NoteInfo {
                note_type: NoteType::Quarter,
                is_dotted: false,
                is_rest: true,
                scale_degree: None,
                accidental: 0,
                midi: None,
                carried: false,
                chord_follows: false
            })
        );
        assert_eq!(
            tokens[8].note_info,
            Some(NoteInfo {
                note_type: NoteType::Quarter,
                is_dotted: false,
                is_rest: true,
                scale_degree: None,
                accidental: 0,
                midi: None,
                carried: false,
                chord_follows: false
            })
        );
        assert_eq!(
            tokens[11].note_info,
            Some(NoteInfo {
                note_type: NoteType::Quarter,
                is_dotted: false,
                is_rest: false,
                scale_degree: Some(3),
                accidental: 0,
                midi: None,
                carried: false,
                chord_follows: false
            })
        );
        assert_eq!(
            tokens[13].note_info,
            Some(NoteInfo {
                note_type: NoteType::Quarter,
                is_dotted: false,
                is_rest: true,
                scale_degree: None,
                accidental: 0,
                midi: None,
                carried: false,
                chord_follows: false
            })
        );
        assert_eq!(
            tokens[15].note_info,
            Some(NoteInfo {
                note_type: NoteType::Quarter,
                is_dotted: false,
                is_rest: false,
                scale_degree: Some(3),
                accidental: 0,
                midi: None,
                carried: false,
                chord_follows: false
            })
        );
        assert_eq!(
            tokens[17].note_info,
            Some(NoteInfo {
                note_type: NoteType::Quarter,
                is_dotted: false,
                is_rest: true,
                scale_degree: None,
                accidental: 0,
                midi: None,
                carried: false,
                chord_follows: false
            })
        );
    }

    #[test]
    fn scan_end_section_keyword() {
        let tokens = scan_tokens("end_section");
        assert_eq!(tokens.token_list[0].token_type, TokenType::EndSection);
    }

    #[test]
    fn scan_q1_dot_is_one_error() {
        let tokens = scan_tokens("q1.");
        // Should be a single error token, not q1 + .
        assert_eq!(tokens.token_list[0].token_type, TokenType::Error);
    }

    #[test]
    fn scan_q_dot_is_an_error() {
        let tokens = scan_tokens("q.");
        assert_eq!(tokens.token_list[0].token_type, TokenType::Error);
    }
}
