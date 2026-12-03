//! Base64: encodes text with the standard or URL-safe alphabet, with or
//! without padding, and decodes any of those variants. Decoded bytes that are
//! not UTF-8 come back as Binary, with their hex (architecture §8).

use std::borrow::Cow;
use std::sync::LazyLock;

use data_encoding::{BASE64, BASE64_NOPAD, BASE64URL, BASE64URL_NOPAD, Encoding};
use navaja_core::{
    ActionMeta, BinaryValue, Category, Choice, Control, Ctx, ErrorCode, InputSpec, OptionSpec,
    OutputKind, OutputSpec, SPEC_VERSION, Tool, ToolError, ToolId, ToolMeta, TransformSpec, UiSpec,
    Value, typed,
};
use serde::Deserialize;
use serde_json::json;

pub(crate) const TOOL: Base64Tool = Base64Tool;

pub(crate) struct Base64Tool;

const INVALID_CHARACTER: ErrorCode = ErrorCode::from_static("base64.invalid_character");
const INVALID_LENGTH: ErrorCode = ErrorCode::from_static("base64.invalid_length");
const BAD_PADDING: ErrorCode = ErrorCode::from_static("base64.bad_padding");

/// Input bytes encoded between two `ctx.check()` calls: a multiple of 3, so
/// no chunk but the last needs padding.
const ENCODE_CHUNK: usize = 3 * 256 * 1024;

/// Base64 characters decoded between two `ctx.check()` calls: a multiple of
/// 4, so every chunk but the last decodes to whole bytes.
const DECODE_CHUNK: usize = 4 * 256 * 1024;

/// Input bytes scanned for whitespace between two `ctx.check()` calls.
const SCAN_CHUNK: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Alphabet {
    #[default]
    Standard,
    UrlSafe,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    input: String,
    #[serde(default)]
    alphabet: Alphabet,
    #[serde(default = "padded")]
    padding: bool,
}

fn padded() -> bool {
    true
}

/// Decodes either alphabet, even mixed: `-` and `_` read as `+` and `/`.
/// Padding is checked and stripped before this runs, and the unused low bits
/// of the last character are not checked, as browsers' `atob` and most
/// decoders do.
static DECODER: LazyLock<Encoding> = LazyLock::new(|| {
    let mut spec = BASE64_NOPAD.specification();
    spec.translate.from.push_str("-_");
    spec.translate.to.push_str("+/");
    spec.check_trailing_bits = false;
    spec.encoding().expect("a valid Base64 specification")
});

impl Tool for Base64Tool {
    fn meta(&self) -> ToolMeta {
        ToolMeta {
            spec_version: SPEC_VERSION,
            id: ToolId::from_static("base64"),
            name: "Base64".into(),
            description: "Encodes text as Base64, standard or URL-safe, and decodes any \
                          variant."
                .into(),
            category: Category::ENCODERS,
            keywords: [
                "b64",
                "base64url",
                "atob",
                "btoa",
                "url-safe",
                "encode",
                "decode",
            ]
            .map(String::from)
            .to_vec(),
            icon: include_str!("icon.svg").into(),
            capabilities: vec![],
            actions: vec![
                ActionMeta::new("encode", "Encode"),
                ActionMeta::new("decode", "Decode"),
            ],
            tray: false,
            ui: UiSpec::Transform(TransformSpec {
                modes: vec!["encode".into(), "decode".into()],
                input: InputSpec {
                    lang: None,
                    placeholder: Some("Paste text, or Base64 to decode".into()),
                },
                options: vec![
                    OptionSpec {
                        key: "alphabet".into(),
                        label: "Alphabet".into(),
                        control: Control::Choice {
                            choices: vec![
                                Choice::new("standard", "Standard (+ /)"),
                                Choice::new("url_safe", "URL-safe (- _)"),
                            ],
                            default: "standard".into(),
                        },
                        modes: vec!["encode".into()],
                    },
                    OptionSpec {
                        key: "padding".into(),
                        label: "Padding (=)".into(),
                        control: Control::Toggle { default: true },
                        modes: vec!["encode".into()],
                    },
                ],
                outputs: vec![
                    OutputSpec {
                        key: "text".into(),
                        label: "Result".into(),
                        format: OutputKind::Text,
                    },
                    OutputSpec {
                        key: "bytes".into(),
                        label: "Bytes".into(),
                        format: OutputKind::Binary,
                    },
                ],
                live: true,
            }),
        }
    }

    fn invoke(&self, action: &str, input: Value, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
        let input: Input = typed(input)?;
        ctx.check()?;
        match action {
            "encode" => {
                let text = encode(input.input.as_bytes(), input.alphabet, input.padding, ctx)?;
                Ok(json!({ "text": text, "bytes": null }))
            }
            "decode" => match String::from_utf8(decode(&input.input, ctx)?) {
                Ok(text) => Ok(json!({ "text": text, "bytes": null })),
                Err(not_utf8) => {
                    let bytes = BinaryValue::from_bytes(not_utf8.as_bytes());
                    Ok(json!({ "text": null, "bytes": bytes }))
                }
            },
            _ => unreachable!("the registry passes only declared actions"),
        }
    }
}

fn encode(
    bytes: &[u8],
    alphabet: Alphabet,
    padding: bool,
    ctx: &Ctx<'_>,
) -> Result<String, ToolError> {
    let encoding = match (alphabet, padding) {
        (Alphabet::Standard, true) => &BASE64,
        (Alphabet::Standard, false) => &BASE64_NOPAD,
        (Alphabet::UrlSafe, true) => &BASE64URL,
        (Alphabet::UrlSafe, false) => &BASE64URL_NOPAD,
    };
    let mut out = String::with_capacity(encoding.encode_len(bytes.len()));
    for chunk in bytes.chunks(ENCODE_CHUNK) {
        ctx.check()?;
        encoding.encode_append(chunk, &mut out);
    }
    Ok(out)
}

/// Decodes standard or URL-safe Base64, padded or not. ASCII whitespace
/// anywhere is skipped, so wrapped (MIME, PEM) Base64 decodes too.
fn decode(text: &str, ctx: &Ctx<'_>) -> Result<Vec<u8>, ToolError> {
    let symbols = without_whitespace(text.as_bytes(), ctx)?;
    let data_len = symbols.len() - symbols.iter().rev().take_while(|&&b| b == b'=').count();
    let data = &symbols[..data_len];
    let found = symbols.len() - data_len;
    let expected = (4 - data_len % 4) % 4;

    // A bad character says more than a bad length, so it is reported first.
    if (data_len % 4 == 1 || (found > 0 && found != expected))
        && let Some(at) = data.iter().position(|&b| !is_symbol(b))
    {
        return Err(invalid_character(text, at));
    }

    // Two to four characters make a group; one alone can't hold a byte.
    if data_len % 4 == 1 {
        let (line, column) = place(text, data_len - 1);
        return Err(ToolError::new(
            INVALID_LENGTH,
            format!(
                "The Base64 ends with a single character in its last group, at line {line}, \
                 column {column}; a character is missing or extra."
            ),
        )
        .with_details(json!({ "line": line, "column": column })));
    }
    if found > 0 && found != expected {
        let (line, column) = place(text, data_len);
        return Err(ToolError::new(
            BAD_PADDING,
            format!(
                "The padding at line {line}, column {column} has {found} \"=\" but this Base64 \
                 needs {expected}."
            ),
        )
        .with_details(json!({
            "line": line,
            "column": column,
            "expected": expected,
            "found": found,
        })));
    }

    let mut out = Vec::with_capacity(data_len / 4 * 3 + 2);
    for (index, chunk) in data.chunks(DECODE_CHUNK).enumerate() {
        ctx.check()?;
        let start = out.len();
        let len = DECODER
            .decode_len(chunk.len())
            .expect("the length was checked above");
        out.resize(start + len, 0);
        if let Err(partial) = DECODER.decode_mut(chunk, &mut out[start..]) {
            return Err(invalid_character(
                text,
                index * DECODE_CHUNK + partial.error.position,
            ));
        }
    }
    Ok(out)
}

fn is_symbol(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'-' | b'_')
}

fn invalid_character(text: &str, symbol: usize) -> ToolError {
    let (line, column) = place(text, symbol);
    ToolError::new(
        INVALID_CHARACTER,
        format!("The character at line {line}, column {column} is not Base64."),
    )
    .with_details(json!({ "line": line, "column": column }))
}

/// The input without ASCII whitespace, borrowed when it has none.
fn without_whitespace<'a>(bytes: &'a [u8], ctx: &Ctx<'_>) -> Result<Cow<'a, [u8]>, ToolError> {
    if !bytes.iter().any(u8::is_ascii_whitespace) {
        return Ok(Cow::Borrowed(bytes));
    }
    let mut kept = Vec::with_capacity(bytes.len());
    for chunk in bytes.chunks(SCAN_CHUNK) {
        ctx.check()?;
        kept.extend(chunk.iter().filter(|b| !b.is_ascii_whitespace()));
    }
    Ok(Cow::Owned(kept))
}

/// The 1-based line and column (in UTF-16 code units, as the editor counts)
/// of the `symbol`th character that is not whitespace, or of the end of the
/// text when there are fewer.
fn place(text: &str, symbol: usize) -> (usize, usize) {
    let mut seen = 0;
    let mut offset = text.len();
    for (at, byte) in text.bytes().enumerate() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if seen == symbol {
            offset = at;
            break;
        }
        seen += 1;
    }
    // Errors are reported at the first bad character, and everything before
    // it is ASCII, so this only matters if that ever changes.
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = &text[..offset];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line = before.matches('\n').count() + 1;
    let column = before[line_start..].encode_utf16().count() + 1;
    (line, column)
}

#[cfg(test)]
mod tests;
