use std::sync::atomic::AtomicBool;

use navaja_core::{BinaryValue, Ctx, Services, Value, run_single};
use percent_encoding::{NON_ALPHANUMERIC, percent_encode};
use proptest::prelude::*;
use serde_json::json;

use super::{CHUNK, MAX_OUTPUT_BYTES, Style, TOOL};

const STYLES: [&str; 2] = ["component", "form"];

fn encode_with(text: &str, style: &str) -> String {
    let out = run_single(TOOL, "encode", json!({ "input": text, "style": style })).unwrap();
    assert_eq!(out["bytes"], Value::Null);
    out["text"].as_str().expect("text").to_owned()
}

/// A decode that succeeds: the whole output object.
fn decode_with(text: &str, style: &str) -> Value {
    run_single(TOOL, "decode", json!({ "input": text, "style": style }))
        .unwrap_or_else(|e| panic!("decode {text:?} as {style}: {e:?}"))
}

fn decode_text(text: &str, style: &str) -> String {
    let out = decode_with(text, style);
    assert_eq!(out["bytes"], Value::Null, "{text:?}");
    out["text"].as_str().expect("text").to_owned()
}

/// A decode that fails: `(code, details)`.
fn decode_error(text: &str, style: &str) -> (String, Value) {
    let error = run_single(TOOL, "decode", json!({ "input": text, "style": style })).unwrap_err();
    (
        error.code.as_str().to_owned(),
        error.details.unwrap_or(Value::Null),
    )
}

#[test]
fn component_is_the_default_style() {
    let out = run_single(TOOL, "encode", json!({ "input": "a b+c" })).unwrap();
    assert_eq!(out["text"], "a%20b%2Bc");
    let out = run_single(TOOL, "decode", json!({ "input": "a+b%20c" })).unwrap();
    assert_eq!(out["text"], "a+b c");
}

// RFC 3986 §2.3: only unreserved characters stay as they are, and the hex
// is upper case (§2.1).
#[test]
fn component_keeps_only_unreserved_characters() {
    assert_eq!(encode_with("AZaz09-._~", "component"), "AZaz09-._~");
    assert_eq!(
        encode_with(" !\"#$%&'()*+,/:;<=>?@[\\]^`{|}", "component"),
        "%20%21%22%23%24%25%26%27%28%29%2A%2B%2C%2F%3A%3B%3C%3D%3E%3F%40%5B%5C%5D%5E%60%7B%7C%7D"
    );
    assert_eq!(encode_with("a=1&b=2", "component"), "a%3D1%26b%3D2");
    assert_eq!(encode_with("\n\t\0\u{7f}", "component"), "%0A%09%00%7F");
}

// The WHATWG application/x-www-form-urlencoded serializer: alphanumerics and
// `*-._` stay, a space is `+`, and everything else is escaped (`~` too).
#[test]
fn form_matches_the_html_form_encoding() {
    assert_eq!(encode_with("AZaz09*-._", "form"), "AZaz09*-._");
    assert_eq!(encode_with("a b+c", "form"), "a+b%2Bc");
    assert_eq!(encode_with("~!'()", "form"), "%7E%21%27%28%29");
    assert_eq!(encode_with("name=Jo & Ana", "form"), "name%3DJo+%26+Ana");
}

#[test]
fn encodes_non_ascii_text_as_utf8() {
    for style in STYLES {
        assert_eq!(encode_with("é", style), "%C3%A9");
        assert_eq!(encode_with("日本", style), "%E6%97%A5%E6%9C%AC");
        assert_eq!(encode_with("🦀", style), "%F0%9F%A6%80");
    }
    assert_eq!(encode_with("São Paulo", "component"), "S%C3%A3o%20Paulo");
    assert_eq!(encode_with("São Paulo", "form"), "S%C3%A3o+Paulo");
}

#[test]
fn decodes_either_case_of_hex() {
    for style in STYLES {
        assert_eq!(decode_text("%C3%A9%c3%a9%2f%2F", style), "éé//");
        assert_eq!(decode_text("%E6%97%A5%e6%9c%ac", style), "日本");
    }
}

#[test]
fn a_plus_is_a_space_only_in_a_form() {
    assert_eq!(decode_text("a+b%2Bc", "component"), "a+b+c");
    assert_eq!(decode_text("a+b%2Bc", "form"), "a b+c");
    assert_eq!(decode_text("++", "form"), "  ");
}

// Only escapes (and a form's `+`) change: anything else, already-decoded
// text and whitespace included, is kept as it is.
#[test]
fn everything_else_is_kept() {
    for style in STYLES {
        assert_eq!(decode_text("a b\r\nc", style), "a b\r\nc");
        assert_eq!(decode_text("é日本🦀=&?#/", style), "é日本🦀=&?#/");
        assert_eq!(decode_text("%2525", style), "%25");
    }
}

#[test]
fn empty_input_gives_empty_text() {
    for style in STYLES {
        assert_eq!(encode_with("", style), "");
        assert_eq!(decode_text("", style), "");
    }
}

#[test]
fn bytes_that_are_not_utf8_come_back_as_binary() {
    for style in STYLES {
        let out = decode_with("%FF%FEa%00", style);
        assert_eq!(out["text"], Value::Null);
        assert_eq!(
            out["bytes"],
            json!(BinaryValue::from_bytes(&[0xff, 0xfe, b'a', 0]))
        );
        // A UTF-8 sequence cut short is not UTF-8 either.
        let out = decode_with("%C3", style);
        assert_eq!(out["bytes"], json!(BinaryValue::from_bytes(&[0xc3])));
    }
}

#[test]
fn utf8_with_control_characters_is_text() {
    assert_eq!(decode_text("%00%07%1B", "component"), "\0\u{7}\u{1b}");
}

#[test]
fn a_bad_escape_says_where() {
    let cases: &[(&str, u64, u64)] = &[
        ("%", 1, 1),
        ("abc%", 1, 4),
        ("abc%4", 1, 4),
        ("%zz", 1, 1),
        ("%4g", 1, 1),
        ("%g4", 1, 1),
        ("ok%20then%%41", 1, 10),
        ("line\nnext%2", 2, 5),
        ("a\r\nb\nc%x", 3, 2),
        // Columns count UTF-16 units: é is one, 🦀 is two.
        ("é🦀%", 1, 4),
        // A % before a non-ASCII character.
        ("%é", 1, 1),
        ("%4é", 1, 1),
    ];
    for &(text, line, column) in cases {
        for style in STYLES {
            let (code, details) = decode_error(text, style);
            assert_eq!(code, "url.invalid_escape", "{text:?}");
            assert_eq!(
                details,
                json!({ "line": line, "column": column }),
                "{text:?}"
            );
        }
    }
}

#[test]
fn messages_never_repeat_the_input() {
    let canary = "SECRETZZ";
    for text in [
        format!("{canary}%"),
        format!("{canary}%zz"),
        format!("{canary}é%4{canary}"),
        format!("{canary}\n{canary}%Q{canary}"),
    ] {
        for style in STYLES {
            let error =
                run_single(TOOL, "decode", json!({ "input": text, "style": style })).unwrap_err();
            assert_eq!(error.code.as_str(), "url.invalid_escape", "{text:?}");
            assert!(!error.message.contains(canary), "{}", error.message);
            assert!(
                !error.message.contains(['é', 'z', 'Q']),
                "{}",
                error.message
            );
            let details = error.details.unwrap().to_string();
            assert!(!details.contains(canary), "{details}");
        }
    }
}

#[test]
fn unknown_keys_and_wrong_types_are_refused() {
    for input in [
        json!({ "input": "a", "plus": true }),
        json!({ "input": "a", "style": "query" }),
        json!({ "input": "a", "style": 1 }),
        json!({ "input": 1 }),
    ] {
        for action in ["encode", "decode"] {
            let error = run_single(TOOL, action, input.clone()).unwrap_err();
            assert_eq!(
                error.code.as_str(),
                "core.invalid_input",
                "{action} {input}"
            );
        }
    }
}

#[test]
fn cancelled_before_any_work() {
    let cancel = AtomicBool::new(true);
    let services = Services::new();
    let ctx = Ctx::new(&cancel, &|_| {}, &services, &[]);
    for style in [Style::Component, Style::Form] {
        let error = super::encode(b"a b", style, &ctx).unwrap_err();
        assert_eq!(error.code.as_str(), "core.cancelled");
        let error = super::decode("a%20b", style, &ctx).unwrap_err();
        assert_eq!(error.code.as_str(), "core.cancelled");
    }
}

// Inputs spanning several chunks, so chunk edges and positions after the
// first chunk are exercised, with an escape split across a chunk edge.
#[test]
fn large_inputs_cross_chunk_boundaries() {
    let text: String = (0..CHUNK * 2 + 7)
        .map(|i| match i % 7 {
            0 => 'é',
            1 => ' ',
            _ => char::from(b'!' + (i % 94) as u8),
        })
        .collect();
    for style in STYLES {
        let encoded = encode_with(&text, style);
        let reference: String = match style {
            "component" => percent_encode(text.as_bytes(), super::COMPONENT).collect(),
            _ => form_urlencoded::byte_serialize(text.as_bytes()).collect(),
        };
        assert!(encoded == reference, "{style}");
        assert!(decode_text(&encoded, style) == text, "{style}");
    }

    // The result is written into a buffer of its exact size.
    for style in [Style::Component, Style::Form] {
        let direct =
            navaja_core::with_detached_ctx(|ctx| super::encode(text.as_bytes(), style, ctx))
                .unwrap();
        assert_eq!(direct.capacity(), direct.len());
    }

    // A bad escape well past the first chunk, on a later line.
    let mut lines = "x".repeat(CHUNK * 2);
    lines.push_str("\nab%2");
    let (code, details) = decode_error(&lines, "component");
    assert_eq!(code, "url.invalid_escape");
    assert_eq!(details, json!({ "line": 2, "column": 3 }));
}

// Escaping can triple the size: a result over the 64 MiB copy cap is refused
// after counting, before it is built.
#[test]
fn a_result_over_the_limit_is_refused() {
    // Each "é" is 2 bytes and 6 encoded: 11,184,811 of them make 67,108,866.
    let over = "é".repeat(MAX_OUTPUT_BYTES / 6 + 1);
    for style in STYLES {
        let error =
            run_single(TOOL, "encode", json!({ "input": over, "style": style })).unwrap_err();
        assert_eq!(error.code.as_str(), "url.output_too_large");
        assert_eq!(error.details, Some(json!({ "limit": MAX_OUTPUT_BYTES })));
    }
    // Exactly at the limit is fine: 22,369,621 "!" encode to 67,108,863
    // bytes, and one "a" more brings it to 67,108,864.
    let at = format!("{}a", "!".repeat(MAX_OUTPUT_BYTES / 3));
    let encoded = encode_with(&at, "component");
    assert_eq!(encoded.len(), MAX_OUTPUT_BYTES);
}

// ---- Proptest round trips, 10,000 cases each (roadmap M3 exit) ----

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: 10_000,
        // Don't write proptest-regressions/ into the tool folder (tool-gate).
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(config())]

    /// decode(encode(x)) == x for component and for form encoding: each case
    /// runs both, so each gets 10,000 cases.
    #[test]
    fn decode_reverses_encode(text in any::<String>()) {
        for style in STYLES {
            let encoded = encode_with(&text, style);
            prop_assert!(
                encoded.bytes().all(|b| b.is_ascii_graphic()),
                "{} {:?}", style, encoded
            );
            prop_assert_eq!(decode_text(&encoded, style), text.clone(), "{}", style);
        }
    }

    /// Any bytes, escaped in full, decode to the same bytes in either style:
    /// as text when they are UTF-8, otherwise as Binary.
    #[test]
    fn decodes_any_escaped_bytes(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
        let expected = match std::str::from_utf8(&bytes) {
            Ok(text) => json!({ "text": text, "bytes": null }),
            Err(_) => json!({ "text": null, "bytes": BinaryValue::from_bytes(&bytes) }),
        };
        let escaped: String = percent_encode(&bytes, NON_ALPHANUMERIC).collect();
        for style in STYLES {
            prop_assert_eq!(decode_with(&escaped, style), expected.clone());
            let lower: String = bytes.iter().map(|b| format!("%{b:02x}")).collect();
            prop_assert_eq!(decode_with(&lower, style), expected.clone());
        }
    }
}
