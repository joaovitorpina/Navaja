//! URL: percent-encodes text as a URL component (RFC 3986) or as a form value
//! (`application/x-www-form-urlencoded`), and decodes either. Decoded bytes
//! that are not UTF-8 come back as Binary, with their hex (architecture §8).

use form_urlencoded::byte_serialize;
use navaja_core::{
    ActionMeta, BinaryValue, Category, Choice, Control, Ctx, ErrorCode, InputSpec, OptionSpec,
    OutputKind, OutputSpec, SPEC_VERSION, Tool, ToolError, ToolId, ToolMeta, TransformSpec, UiSpec,
    Value, typed,
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_encode};
use serde::Deserialize;
use serde_json::json;

pub(crate) const TOOL: UrlTool = UrlTool;

pub(crate) struct UrlTool;

const INVALID_ESCAPE: ErrorCode = ErrorCode::from_static("url.invalid_escape");
const OUTPUT_TOO_LARGE: ErrorCode = ErrorCode::from_static("url.output_too_large");

/// The largest result the tool builds: the host's input and copy cap
/// (`MAX_INPUT_BYTES` and the clipboard's `MAX_BYTES`, architecture §5), as
/// JSON's formatter uses. Encoding can triple the input, so the size is
/// counted first and an over-large result is refused before it is built.
pub(crate) const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// Input bytes handled between two `ctx.check()` calls.
pub(crate) const CHUNK: usize = 1024 * 1024;

/// Every byte but RFC 3986's unreserved characters (`A-Z a-z 0-9 - . _ ~`)
/// is escaped in a component.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Style {
    /// RFC 3986 percent-encoding, as for a path segment or query value:
    /// a space is `%20` and `+` is literal.
    #[default]
    Component,
    /// HTML form encoding (WHATWG URL Standard): a space is `+`.
    Form,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    input: String,
    #[serde(default)]
    style: Style,
}

impl Tool for UrlTool {
    fn meta(&self) -> ToolMeta {
        ToolMeta {
            spec_version: SPEC_VERSION,
            id: ToolId::from_static("url"),
            name: "URL".into(),
            description: "Percent-encodes text for a URL component or a form, and decodes it."
                .into(),
            category: Category::ENCODERS,
            keywords: [
                "percent",
                "urlencode",
                "urldecode",
                "uri",
                "encodeuricomponent",
                "query",
                "form",
                "x-www-form-urlencoded",
                "escape",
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
                    placeholder: Some("Paste text, or percent-encoded text to decode".into()),
                },
                options: vec![OptionSpec {
                    key: "style".into(),
                    label: "Style".into(),
                    control: Control::Choice {
                        choices: vec![
                            Choice::new("component", "Component (space is %20)"),
                            Choice::new("form", "Form (space is +)"),
                        ],
                        default: "component".into(),
                    },
                    modes: vec![],
                }],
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
                let text = encode(input.input.as_bytes(), input.style, ctx)?;
                Ok(json!({ "text": text, "bytes": null }))
            }
            "decode" => match String::from_utf8(decode(&input.input, input.style, ctx)?) {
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

/// Whether `byte` takes one character in the result rather than a `%XX`
/// escape. In a form the space is one of them: it becomes `+`.
fn kept(byte: u8, style: Style) -> bool {
    match style {
        // COMPONENT's escaped set, written out: its `contains` is private.
        Style::Component => {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
        }
        // form_urlencoded's set: alphanumerics, `*-._`, and the space as `+`.
        Style::Form => {
            byte.is_ascii_alphanumeric() || matches!(byte, b'*' | b'-' | b'.' | b'_' | b' ')
        }
    }
}

/// Encodes `bytes` into a buffer of the result's exact size, after counting
/// it, so a result over [`MAX_OUTPUT_BYTES`] is refused before it is built.
fn encode(bytes: &[u8], style: Style, ctx: &Ctx<'_>) -> Result<String, ToolError> {
    let mut len = 0usize;
    for chunk in bytes.chunks(CHUNK) {
        ctx.check()?;
        len += chunk
            .iter()
            .map(|&b| if kept(b, style) { 1 } else { 3 })
            .sum::<usize>();
        if len > MAX_OUTPUT_BYTES {
            return Err(ToolError::new(
                OUTPUT_TOO_LARGE,
                "The result would be larger than the 64 MiB limit.",
            )
            .with_details(json!({ "limit": MAX_OUTPUT_BYTES })));
        }
    }

    let mut out = String::with_capacity(len);
    for chunk in bytes.chunks(CHUNK) {
        ctx.check()?;
        match style {
            Style::Component => out.extend(percent_encode(chunk, COMPONENT)),
            Style::Form => out.extend(byte_serialize(chunk)),
        }
    }
    debug_assert_eq!(out.len(), len);
    Ok(out)
}

/// Decodes every `%XX` escape (either case of hex), and in a form every `+`
/// to a space. Everything else is kept as it is. A `%` without two hex
/// digits after it is an error at its place.
fn decode(text: &str, style: Style, ctx: &Ctx<'_>) -> Result<Vec<u8>, ToolError> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    let mut next_check = 0;
    while at < bytes.len() {
        if at >= next_check {
            ctx.check()?;
            next_check = at + CHUNK;
        }
        match bytes[at] {
            b'%' => {
                let high = bytes.get(at + 1).copied().and_then(hex_value);
                let low = bytes.get(at + 2).copied().and_then(hex_value);
                let (Some(high), Some(low)) = (high, low) else {
                    return Err(invalid_escape(text, at));
                };
                out.push(high << 4 | low);
                at += 3;
            }
            b'+' if style == Style::Form => {
                out.push(b' ');
                at += 1;
            }
            byte => {
                out.push(byte);
                at += 1;
            }
        }
    }
    Ok(out)
}

fn hex_value(byte: u8) -> Option<u8> {
    char::from(byte)
        .to_digit(16)
        .map(|digit| u8::try_from(digit).expect("a hex digit fits in a byte"))
}

fn invalid_escape(text: &str, offset: usize) -> ToolError {
    let (line, column) = place(text, offset);
    ToolError::new(
        INVALID_ESCAPE,
        format!(
            "The \"%\" at line {line}, column {column} isn't followed by two hex digits. A \
             literal \"%\" is written \"%25\"."
        ),
    )
    .with_details(json!({ "line": line, "column": column }))
}

/// The 1-based line and column (in UTF-16 code units, as the editor counts)
/// of byte `offset`, which is the start of a character.
fn place(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line = before.matches('\n').count() + 1;
    let column = before[line_start..].encode_utf16().count() + 1;
    (line, column)
}

#[cfg(test)]
mod tests;
