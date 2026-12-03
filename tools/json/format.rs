//! The JSON tool's own tokenizer: minify or validate in one pass, format in
//! two (it counts its result first, see `process`).
//!
//! - **Tokens as written:** strings and numbers are copied byte for byte, so
//!   escapes, huge numbers and duplicate keys come back exactly as pasted.
//!   Only the whitespace between tokens changes (architecture §8).
//! - **No recursion:** nesting lives on an explicit stack, so S3.2's 100,000
//!   levels can't overflow the thread's stack.
//! - **Positions:** a problem carries a 1-based line and a 1-based column in
//!   UTF-16 code units, which is what the editor counts. `\n`, `\r\n` and
//!   `\r` each end a line, as in CodeMirror.
//! - **Messages never repeat the input.** They name what was expected
//!   instead, and `details` carries the same as data.

use navaja_core::{Ctx, Diagnostic, ErrorCode, Severity, ToolError};
use serde_json::{Value, json};

pub(crate) const UNEXPECTED_END: ErrorCode = ErrorCode::from_static("json.unexpected_end");
pub(crate) const UNEXPECTED_CHARACTER: ErrorCode =
    ErrorCode::from_static("json.unexpected_character");
pub(crate) const INVALID_LITERAL: ErrorCode = ErrorCode::from_static("json.invalid_literal");
pub(crate) const INVALID_NUMBER: ErrorCode = ErrorCode::from_static("json.invalid_number");
pub(crate) const INVALID_ESCAPE: ErrorCode = ErrorCode::from_static("json.invalid_escape");
pub(crate) const CONTROL_CHARACTER: ErrorCode = ErrorCode::from_static("json.control_character");
pub(crate) const UNTERMINATED_STRING: ErrorCode =
    ErrorCode::from_static("json.unterminated_string");
pub(crate) const TRAILING_CONTENT: ErrorCode = ErrorCode::from_static("json.trailing_content");
pub(crate) const EMPTY: ErrorCode = ErrorCode::from_static("json.empty");
pub(crate) const OUTPUT_TOO_LARGE: ErrorCode = ErrorCode::from_static("json.output_too_large");
pub(crate) const LONE_SURROGATE: ErrorCode = ErrorCode::from_static("json.lone_surrogate");
pub(crate) const MORE_WARNINGS: ErrorCode = ErrorCode::from_static("json.more_warnings");

/// The largest result the tool builds: the host's input and copy cap
/// (`MAX_INPUT_BYTES` and the clipboard's `MAX_BYTES`, architecture §5).
/// Formatting can grow a document past it, and deep nesting grows its
/// indentation quadratically, so the tool stops instead of exhausting memory.
pub(crate) const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// Warnings listed one by one; past this, one info diagnostic gives the count.
pub(crate) const MAX_WARNINGS: usize = 100;

/// Bytes read between two `ctx.check()` calls.
const CHECK_EVERY: usize = 64 * 1024;

const BOM: &str = "\u{feff}";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Style {
    /// Check only; no output.
    Validate,
    /// No whitespace between tokens.
    Minify,
    /// One member per line, indented by this unit per level.
    Pretty(&'static str),
}

/// What a run found: the result (`None` for Validate or when the input is
/// not valid JSON) and its problems: warnings in input order, then the error
/// that stopped the run, if any.
#[derive(Debug, Default)]
pub(crate) struct Outcome {
    pub(crate) output: Option<String>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

/// Formats, minifies or validates `text`. The only error is `core.cancelled`;
/// invalid JSON is an error diagnostic in the outcome.
pub(crate) fn process(text: &str, style: Style, ctx: &Ctx<'_>) -> Result<Outcome, ToolError> {
    let (parser, result) = match style {
        // A formatted result can outgrow its input by an amount only a full
        // pass knows (a minified document grows by about half, a deep one
        // quadratically). So a first pass counts it without writing, and the
        // second writes into a buffer of exactly that size: the peak stays
        // the input plus the result, with no buffer doubling on the way
        // (S3.2, ADR 0006). Invalid JSON and a result over the cap stop at
        // the first pass, before any buffer exists.
        Style::Pretty(_) => {
            let mut count = Parser::new(text, style, None);
            let counted = count.run(ctx)?;
            if counted.is_err() {
                (count, counted)
            } else {
                let mut write = Parser::new(text, style, Some(count.len));
                let written = write.run(ctx)?;
                (write, written)
            }
        }
        // Minifying only drops whitespace, so the input's size is enough.
        Style::Minify => {
            let mut parser = Parser::new(text, style, Some(text.len()));
            let result = parser.run(ctx)?;
            (parser, result)
        }
        Style::Validate => {
            let mut parser = Parser::new(text, style, None);
            let result = parser.run(ctx)?;
            (parser, result)
        }
    };
    let Parser {
        out,
        warnings,
        warning_count,
        ..
    } = parser;

    let mut locator = Locator::new(text);
    let mut diagnostics: Vec<Diagnostic> = warnings
        .into_iter()
        .map(|at| {
            let (line, column) = locator.at(at);
            diagnostic(
                Severity::Warning,
                LONE_SURROGATE,
                "This escape is half of a UTF-16 surrogate pair. JSON allows it, but some \
                 parsers refuse it or replace it.",
                Some((line, column)),
                None,
            )
        })
        .collect();
    if warning_count > MAX_WARNINGS {
        diagnostics.push(diagnostic(
            Severity::Info,
            MORE_WARNINGS,
            "More warnings like these were found; only the first ones are listed.",
            None,
            Some(json!({ "shown": MAX_WARNINGS, "total": warning_count })),
        ));
    }

    match result {
        Ok(()) => Ok(Outcome {
            output: out,
            diagnostics,
        }),
        Err(Fault::TooLarge) => {
            diagnostics.push(diagnostic(
                Severity::Error,
                OUTPUT_TOO_LARGE,
                "The result would be larger than the 64 MiB limit.",
                None,
                Some(json!({ "limit": MAX_OUTPUT_BYTES })),
            ));
            Ok(Outcome {
                output: None,
                diagnostics,
            })
        }
        Err(Fault::Syntax { at, problem }) => {
            let place = locator.at(at);
            let (code, message, details) = problem.describe();
            diagnostics.push(diagnostic(
                Severity::Error,
                code,
                &message,
                Some(place),
                details,
            ));
            Ok(Outcome {
                output: None,
                diagnostics,
            })
        }
    }
}

fn diagnostic(
    severity: Severity,
    code: ErrorCode,
    message: &str,
    place: Option<(u32, u32)>,
    details: Option<Value>,
) -> Diagnostic {
    Diagnostic {
        severity,
        code,
        message: message.to_owned(),
        line: place.map(|(line, _)| line),
        column: place.map(|(_, column)| column),
        details,
    }
}

/// What the parser expects next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// A value: at the top, or after `:` or `,` in an array.
    Value,
    /// Just after `[`: a value or `]`.
    ValueOrClose,
    /// Just after `{`: a key or `}`.
    KeyOrClose,
    /// After `,` in an object.
    Key,
    Colon,
    /// After a value inside an object or array.
    CommaOrClose,
    /// After the top-level value: only whitespace may follow.
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Problem {
    Empty,
    UnexpectedEnd(Wanted),
    UnexpectedCharacter(Wanted),
    InvalidLiteral,
    InvalidNumber,
    InvalidEscape,
    ControlCharacter,
    UnterminatedString,
    TrailingContent,
}

/// What would have been accepted where a problem was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    Value,
    ValueOrBracket,
    KeyOrBrace,
    Key,
    Colon,
    CommaOrBracket,
    CommaOrBrace,
}

impl Wanted {
    fn words(self) -> &'static str {
        match self {
            Self::Value => "a value",
            Self::ValueOrBracket => "a value or `]`",
            Self::KeyOrBrace => "a key in double quotes or `}`",
            Self::Key => "a key in double quotes",
            Self::Colon => "`:` after the key",
            Self::CommaOrBracket => "`,` or `]`",
            Self::CommaOrBrace => "`,` or `}`",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Value => "value",
            Self::ValueOrBracket => "value_or_bracket",
            Self::KeyOrBrace => "key_or_brace",
            Self::Key => "key",
            Self::Colon => "colon",
            Self::CommaOrBracket => "comma_or_bracket",
            Self::CommaOrBrace => "comma_or_brace",
        }
    }
}

impl Problem {
    fn describe(self) -> (ErrorCode, String, Option<Value>) {
        let expected = |wanted: Wanted| Some(json!({ "expected": wanted.id() }));
        match self {
            Self::Empty => (EMPTY, "There is no JSON here.".into(), None),
            Self::UnexpectedEnd(wanted) => (
                UNEXPECTED_END,
                format!("The JSON ends too early: expected {}.", wanted.words()),
                expected(wanted),
            ),
            Self::UnexpectedCharacter(wanted) => (
                UNEXPECTED_CHARACTER,
                format!("Unexpected character: expected {}.", wanted.words()),
                expected(wanted),
            ),
            Self::InvalidLiteral => (
                INVALID_LITERAL,
                "Unknown word: the only words JSON allows are true, false and null.".into(),
                None,
            ),
            Self::InvalidNumber => (
                INVALID_NUMBER,
                "Invalid number: JSON numbers have no leading zeros, plus sign or trailing \
                 dot, and need digits after `.` and `e`."
                    .into(),
                None,
            ),
            Self::InvalidEscape => (
                INVALID_ESCAPE,
                "Invalid escape: JSON allows \\\" \\\\ \\/ \\b \\f \\n \\r \\t and \\u \
                 followed by four hex digits."
                    .into(),
                None,
            ),
            Self::ControlCharacter => (
                CONTROL_CHARACTER,
                "A string holds a raw control character, such as a tab or a line break. \
                 Write it as an escape, such as \\t or \\n."
                    .into(),
                None,
            ),
            Self::UnterminatedString => (
                UNTERMINATED_STRING,
                "This string has no closing double quote.".into(),
                None,
            ),
            Self::TrailingContent => (
                TRAILING_CONTENT,
                "Unexpected content after the end of the JSON value.".into(),
                None,
            ),
        }
    }
}

enum Fault {
    Syntax { at: usize, problem: Problem },
    TooLarge,
}

fn syntax<T>(at: usize, problem: Problem) -> Result<T, Fault> {
    Err(Fault::Syntax { at, problem })
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    /// The result, when this pass writes one.
    out: Option<String>,
    /// The result's length in bytes so far, counted whether or not `out`
    /// holds it (not when validating).
    len: usize,
    /// Whether this pass measures a result (format and minify).
    measure: bool,
    /// The indent unit when formatting.
    indent: Option<&'static str>,
    /// One entry per open container: `true` for an object.
    stack: Vec<bool>,
    /// Inside a container that has no member written yet.
    just_opened: bool,
    /// Byte offsets of lone surrogate escapes, at most `MAX_WARNINGS`.
    warnings: Vec<usize>,
    warning_count: usize,
}

impl<'a> Parser<'a> {
    /// A pass over `text`. With a `capacity`, it writes the result into a
    /// buffer of that size; without one, it only counts the result's length.
    fn new(text: &'a str, style: Style, capacity: Option<usize>) -> Self {
        let indent = match style {
            Style::Pretty(unit) => Some(unit),
            Style::Minify | Style::Validate => None,
        };
        Self {
            text,
            bytes: text.as_bytes(),
            pos: 0,
            out: capacity.map(String::with_capacity),
            len: 0,
            measure: style != Style::Validate,
            indent,
            stack: Vec::new(),
            just_opened: false,
            warnings: Vec::new(),
            warning_count: 0,
        }
    }

    /// Runs to the end of the input. The outer error is cancellation.
    fn run(&mut self, ctx: &Ctx<'_>) -> Result<Result<(), Fault>, ToolError> {
        ctx.check()?;
        // RFC 8259 §8.1: a parser may ignore a leading byte order mark. It is
        // never written back.
        if self.text.starts_with(BOM) {
            self.pos = BOM.len();
        }
        let mut next_check = self.pos + CHECK_EVERY;
        let mut expect = Expect::Value;
        loop {
            self.skip_whitespace();
            if self.pos >= next_check {
                ctx.check()?;
                next_check = self.pos + CHECK_EVERY;
            }
            let step = match self.bytes.get(self.pos) {
                None => match self.at_end(expect) {
                    Ok(()) => return Ok(Ok(())),
                    Err(fault) => return Ok(Err(fault)),
                },
                Some(&byte) => self.step(expect, byte),
            };
            match step {
                Ok(next) => expect = next,
                Err(fault) => return Ok(Err(fault)),
            }
        }
    }

    fn at_end(&self, expect: Expect) -> Result<(), Fault> {
        let at = self.pos;
        let wanted = match expect {
            Expect::End => return Ok(()),
            Expect::Value if self.stack.is_empty() => return syntax(at, Problem::Empty),
            Expect::Value => Wanted::Value,
            Expect::ValueOrClose => Wanted::ValueOrBracket,
            Expect::KeyOrClose => Wanted::KeyOrBrace,
            Expect::Key => Wanted::Key,
            Expect::Colon => Wanted::Colon,
            Expect::CommaOrClose => self.comma_or_close(),
        };
        syntax(at, Problem::UnexpectedEnd(wanted))
    }

    fn comma_or_close(&self) -> Wanted {
        if self.stack.last() == Some(&true) {
            Wanted::CommaOrBrace
        } else {
            Wanted::CommaOrBracket
        }
    }

    /// Reads one token at `self.pos` (`byte` is its first byte).
    fn step(&mut self, expect: Expect, byte: u8) -> Result<Expect, Fault> {
        let at = self.pos;
        match expect {
            Expect::Value | Expect::ValueOrClose => {
                if expect == Expect::ValueOrClose && byte == b']' {
                    return self.close(b']');
                }
                let wanted = if expect == Expect::Value {
                    Wanted::Value
                } else {
                    Wanted::ValueOrBracket
                };
                self.value(byte, wanted)
            }
            Expect::KeyOrClose | Expect::Key => {
                if expect == Expect::KeyOrClose && byte == b'}' {
                    return self.close(b'}');
                }
                if byte != b'"' {
                    let wanted = if expect == Expect::Key {
                        Wanted::Key
                    } else {
                        Wanted::KeyOrBrace
                    };
                    return syntax(at, Problem::UnexpectedCharacter(wanted));
                }
                self.begin_member()?;
                self.string()?;
                Ok(Expect::Colon)
            }
            Expect::Colon => {
                if byte != b':' {
                    return syntax(at, Problem::UnexpectedCharacter(Wanted::Colon));
                }
                self.pos += 1;
                let colon = if self.indent.is_some() { ": " } else { ":" };
                self.write(colon)?;
                Ok(Expect::Value)
            }
            Expect::CommaOrClose => {
                let object = self.stack.last() == Some(&true);
                match byte {
                    b',' => {
                        self.pos += 1;
                        self.write(",")?;
                        self.newline()?;
                        Ok(if object { Expect::Key } else { Expect::Value })
                    }
                    b'}' if object => self.close(b'}'),
                    b']' if !object => self.close(b']'),
                    _ => syntax(at, Problem::UnexpectedCharacter(self.comma_or_close())),
                }
            }
            Expect::End => syntax(at, Problem::TrailingContent),
        }
    }

    fn value(&mut self, byte: u8, wanted: Wanted) -> Result<Expect, Fault> {
        let at = self.pos;
        match byte {
            b'{' | b'[' => {
                self.begin_member()?;
                self.pos += 1;
                self.write(if byte == b'{' { "{" } else { "[" })?;
                self.stack.push(byte == b'{');
                self.just_opened = true;
                Ok(if byte == b'{' {
                    Expect::KeyOrClose
                } else {
                    Expect::ValueOrClose
                })
            }
            b'"' => {
                self.begin_member()?;
                self.string()?;
                Ok(self.after_value())
            }
            b'-' | b'0'..=b'9' => {
                self.begin_member()?;
                self.number()?;
                Ok(self.after_value())
            }
            b't' | b'f' | b'n' => {
                self.begin_member()?;
                self.literal()?;
                Ok(self.after_value())
            }
            b'a'..=b'z' | b'A'..=b'Z' => syntax(at, Problem::InvalidLiteral),
            _ => syntax(at, Problem::UnexpectedCharacter(wanted)),
        }
    }

    fn after_value(&self) -> Expect {
        if self.stack.is_empty() {
            Expect::End
        } else {
            Expect::CommaOrClose
        }
    }

    fn close(&mut self, bracket: u8) -> Result<Expect, Fault> {
        self.pos += 1;
        self.stack.pop();
        if self.just_opened {
            // An empty object or array stays on one line: `{}`, `[]`.
            self.just_opened = false;
        } else {
            self.newline()?;
        }
        self.write(if bracket == b'}' { "}" } else { "]" })?;
        Ok(self.after_value())
    }

    /// Before the first member of a container, the line break that opens it.
    fn begin_member(&mut self) -> Result<(), Fault> {
        if self.just_opened {
            self.just_opened = false;
            self.newline()?;
        }
        Ok(())
    }

    /// A line break and the current depth's indentation, when formatting.
    fn newline(&mut self) -> Result<(), Fault> {
        let Some(unit) = self.indent else {
            return Ok(());
        };
        let depth = self.stack.len();
        self.grow(1 + depth.saturating_mul(unit.len()))?;
        if let Some(out) = self.out.as_mut() {
            out.push('\n');
            for _ in 0..depth {
                out.push_str(unit);
            }
        }
        Ok(())
    }

    fn write(&mut self, text: &str) -> Result<(), Fault> {
        if self.measure {
            self.grow(text.len())?;
        }
        if let Some(out) = self.out.as_mut() {
            out.push_str(text);
        }
        Ok(())
    }

    /// Counts `bytes` more of the result, or stops at the output cap.
    fn grow(&mut self, bytes: usize) -> Result<(), Fault> {
        let len = self.len.saturating_add(bytes);
        if len > MAX_OUTPUT_BYTES {
            return Err(Fault::TooLarge);
        }
        self.len = len;
        Ok(())
    }

    /// Copies the input from `start` to the current position.
    fn copy_from(&mut self, start: usize) -> Result<(), Fault> {
        // Tokens start and end at ASCII bytes, so both ends are char boundaries.
        let text = self.text;
        self.write(&text[start..self.pos])
    }

    fn skip_whitespace(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.bytes.get(self.pos) {
            self.pos += 1;
        }
    }

    fn string(&mut self) -> Result<(), Fault> {
        let start = self.pos;
        self.pos += 1;
        // The backslash of a high surrogate escape still waiting for its pair.
        let mut high: Option<usize> = None;
        loop {
            let Some(&byte) = self.bytes.get(self.pos) else {
                return syntax(start, Problem::UnterminatedString);
            };
            match byte {
                b'"' => {
                    self.pos += 1;
                    break;
                }
                b'\\' => {
                    let escape = self.pos;
                    match self.bytes.get(self.pos + 1) {
                        None => return syntax(start, Problem::UnterminatedString),
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => {
                            self.pos += 2;
                            self.lone(high.take());
                        }
                        Some(b'u') => {
                            let unit = self.hex4(start, escape)?;
                            self.pos += 6;
                            match unit {
                                0xD800..=0xDBFF => {
                                    self.lone(high.replace(escape));
                                }
                                0xDC00..=0xDFFF => {
                                    if high.take().is_none() {
                                        self.lone(Some(escape));
                                    }
                                }
                                _ => self.lone(high.take()),
                            }
                        }
                        Some(_) => return syntax(escape, Problem::InvalidEscape),
                    }
                }
                0x00..=0x1F => return syntax(self.pos, Problem::ControlCharacter),
                _ => {
                    self.pos += 1;
                    self.lone(high.take());
                }
            }
        }
        self.lone(high.take());
        self.copy_from(start)
    }

    /// The four hex digits after `\u` at `escape`.
    fn hex4(&self, start: usize, escape: usize) -> Result<u16, Fault> {
        let mut unit: u16 = 0;
        for i in 0..4 {
            let Some(&byte) = self.bytes.get(escape + 2 + i) else {
                return syntax(start, Problem::UnterminatedString);
            };
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return syntax(escape, Problem::InvalidEscape),
            };
            unit = unit << 4 | u16::from(digit);
        }
        Ok(unit)
    }

    /// Records a lone surrogate escape found at `at`, if any.
    fn lone(&mut self, at: Option<usize>) {
        if let Some(at) = at {
            self.warning_count += 1;
            if self.warnings.len() < MAX_WARNINGS {
                self.warnings.push(at);
            }
        }
    }

    /// `-? (0 | [1-9][0-9]*) (.[0-9]+)? ([eE][+-]?[0-9]+)?`, RFC 8259 §6.
    fn number(&mut self) -> Result<(), Fault> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if let Some(b'0'..=b'9') = self.peek() {
                    return syntax(self.pos, Problem::InvalidNumber);
                }
            }
            Some(b'1'..=b'9') => self.digits(),
            _ => return syntax(self.pos, Problem::InvalidNumber),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            self.required_digits()?;
        }
        if let Some(b'e' | b'E') = self.peek() {
            self.pos += 1;
            if let Some(b'+' | b'-') = self.peek() {
                self.pos += 1;
            }
            self.required_digits()?;
        }
        self.copy_from(start)
    }

    fn required_digits(&mut self) -> Result<(), Fault> {
        if let Some(b'0'..=b'9') = self.peek() {
            self.digits();
            Ok(())
        } else {
            syntax(self.pos, Problem::InvalidNumber)
        }
    }

    fn digits(&mut self) {
        while let Some(b'0'..=b'9') = self.peek() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn literal(&mut self) -> Result<(), Fault> {
        let start = self.pos;
        let word: &[u8] = match self.bytes[start] {
            b't' => b"true",
            b'f' => b"false",
            _ => b"null",
        };
        for &expected in word {
            match self.peek() {
                Some(byte) if byte == expected => self.pos += 1,
                None => return syntax(self.pos, Problem::UnexpectedEnd(Wanted::Value)),
                Some(_) => return syntax(start, Problem::InvalidLiteral),
            }
        }
        // `nullx` or `true1`: one unknown word, not a literal and junk.
        if let Some(b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_') = self.peek() {
            return syntax(start, Problem::InvalidLiteral);
        }
        self.copy_from(start)
    }
}

/// Turns byte offsets into editor positions, moving forward.
struct Locator<'a> {
    text: &'a str,
    offset: usize,
    line: u32,
    column: u32,
    after_cr: bool,
}

impl<'a> Locator<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            offset: 0,
            line: 1,
            column: 1,
            after_cr: false,
        }
    }

    /// The 1-based line and UTF-16 column of byte offset `at`. Offsets come
    /// in input order, except an unterminated string's, which points back at
    /// its opening quote: that one starts over from the beginning.
    fn at(&mut self, at: usize) -> (u32, u32) {
        if at < self.offset {
            *self = Self::new(self.text);
        }
        for ch in self.text[self.offset..at].chars() {
            match ch {
                '\n' if self.after_cr => {}
                '\n' | '\r' => {
                    self.line += 1;
                    self.column = 1;
                }
                _ => self.column += ch.len_utf16() as u32,
            }
            self.after_cr = ch == '\r';
        }
        self.offset = at;
        (self.line, self.column)
    }
}
