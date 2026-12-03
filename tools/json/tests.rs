use std::sync::atomic::AtomicBool;

use navaja_core::{Ctx, Services, Value, run_single};
use proptest::prelude::*;
use serde_json::json;

use super::TOOL;
use super::format::{self, MAX_OUTPUT_BYTES, MAX_WARNINGS, Style};

/// A diagnostic as `(severity, code, line, column)`.
type Found = (String, String, Value, Value);

/// One run through the registry: the result text and the diagnostics.
fn run(action: &str, input: Value) -> (Option<String>, Vec<Found>) {
    let out = run_single(TOOL, action, input).unwrap_or_else(|e| panic!("{action}: {e:?}"));
    let output = out["output"].as_str().map(str::to_owned);
    let diagnostics = out["diagnostics"]
        .as_array()
        .expect("diagnostics is an array")
        .iter()
        .map(|d| {
            (
                d["severity"].as_str().unwrap().to_owned(),
                d["code"].as_str().unwrap().to_owned(),
                d["line"].clone(),
                d["column"].clone(),
            )
        })
        .collect();
    (output, diagnostics)
}

fn format(text: &str) -> Option<String> {
    run("format", json!({ "input": text })).0
}

fn minify(text: &str) -> Option<String> {
    run("minify", json!({ "input": text })).0
}

/// The one error a document has: `(code, line, column)`.
fn error(text: &str) -> (String, u64, u64) {
    let (output, diagnostics) = run("validate", json!({ "input": text }));
    assert_eq!(output, None);
    let errors: Vec<_> = diagnostics.iter().filter(|d| d.0 == "error").collect();
    assert_eq!(errors.len(), 1, "{text:?}: {diagnostics:?}");
    let (_, code, line, column) = errors[0];
    (
        code.clone(),
        line.as_u64().expect("line"),
        column.as_u64().expect("column"),
    )
}

fn codes(text: &str) -> Vec<String> {
    run("validate", json!({ "input": text }))
        .1
        .into_iter()
        .map(|d| d.1)
        .collect()
}

/// S3.2's Decision (docs/spikes.md): live in every mode, with no live limit
/// of the tool's own (the view keeps live runs in the editor's 1 MiB band),
/// and nothing destructive, which a live spec may not have.
#[test]
fn transform_spec_follows_s3_2() {
    use navaja_core::{Tool, UiSpec};
    let meta = TOOL.meta();
    let UiSpec::Transform(spec) = &meta.ui else {
        panic!("JSON is a Transform tool");
    };
    assert!(spec.live, "S3.2 decided live formatting");
    assert_eq!(spec.modes, ["format", "minify", "validate"]);
    assert!(meta.actions.iter().all(|action| !action.destructive));
}

#[test]
fn formats_with_each_indent() {
    let text = r#"{"a":[1,{"b":null}],"c":{},"d":[]}"#;
    let two = "{\n  \"a\": [\n    1,\n    {\n      \"b\": null\n    }\n  ],\n  \"c\": {},\n  \"d\": []\n}";
    assert_eq!(format(text).as_deref(), Some(two));
    let (four, _) = run("format", json!({ "input": text, "indent": "four_spaces" }));
    assert_eq!(four.as_deref(), Some(two.replace("  ", "    ").as_str()));
    let (tab, _) = run("format", json!({ "input": text, "indent": "tab" }));
    assert_eq!(tab.as_deref(), Some(two.replace("  ", "\t").as_str()));
}

#[test]
fn minifies_and_validates() {
    let text = " {\r\n  \"a\" : [ 1 , 2 ] ,\n\t\"b\" : \"x y\" }\n";
    assert_eq!(minify(text).as_deref(), Some(r#"{"a":[1,2],"b":"x y"}"#));
    let (output, diagnostics) = run("validate", json!({ "input": text }));
    assert_eq!(output, None);
    assert!(diagnostics.is_empty());
}

#[test]
fn scalars_at_the_top_level() {
    for text in ["0", "-1.5e+10", "\"s\"", "true", "false", "null"] {
        assert_eq!(format(&format!("  {text}\n")).as_deref(), Some(text));
        assert_eq!(minify(text).as_deref(), Some(text));
    }
}

#[test]
fn tokens_stay_exactly_as_written() {
    let text = r#"{"esc":"\u00E9\n\/\"","raw":"é😀","n":1.0E+2,"z":-0.0}"#;
    assert_eq!(minify(text).as_deref(), Some(text));
    let formatted = format(text).unwrap();
    assert!(formatted.contains(r#""esc": "\u00E9\n\/\"""#));
    assert!(formatted.contains(r#""n": 1.0E+2"#));
    assert!(formatted.contains(r#""z": -0.0"#));
}

// Fixture class: huge numbers. serde_json would read them as f64 and lose
// digits, so the check is on the text.
#[test]
fn huge_numbers_keep_every_digit() {
    let big = "123456789012345678901234567890123456789012345678901234567890";
    let text = format!("[{big},-{big}.{big}e999,1e-400,1E400,0.{big}]");
    let out = minify(&text).unwrap();
    assert_eq!(out, text);
    let pretty = format(&text).unwrap();
    assert!(pretty.contains(&format!("\n  -{big}.{big}e999,\n")));
    assert!(pretty.contains("\n  1e-400,\n  1E400,\n"));
}

// Fixture class: duplicate keys. serde_json keeps the last one; the tool
// keeps every member, in order.
#[test]
fn duplicate_keys_are_all_kept() {
    let text = r#"{"a":1,"a":2,"b":{"a":[],"a":{}},"a":3}"#;
    assert_eq!(minify(text).as_deref(), Some(text));
    assert_eq!(
        format(text).as_deref(),
        Some(
            "{\n  \"a\": 1,\n  \"a\": 2,\n  \"b\": {\n    \"a\": [],\n    \"a\": {}\n  },\n  \"a\": 3\n}"
        )
    );
    assert!(codes(text).is_empty());
}

// Fixture class: deep nesting. The parser has no recursion, so 100,000
// levels (S3.2's target) validate and minify.
#[test]
fn deep_nesting_does_not_overflow() {
    const LEVELS: usize = 100_000;
    let arrays = format!("{}{}", "[".repeat(LEVELS), "]".repeat(LEVELS));
    assert_eq!(minify(&arrays).as_deref(), Some(arrays.as_str()));
    assert!(codes(&arrays).is_empty());

    let objects = format!("{}1{}", r#"{"k":"#.repeat(LEVELS), "}".repeat(LEVELS));
    assert_eq!(minify(&objects).as_deref(), Some(objects.as_str()));

    // One bracket missing at the bottom: the error is at the very end.
    let open = format!("{}{}", "[".repeat(LEVELS), "]".repeat(LEVELS - 1));
    assert_eq!(
        error(&open),
        ("json.unexpected_end".into(), 1, (2 * LEVELS) as u64)
    );
}

#[test]
fn deep_nesting_formats_until_the_output_limit() {
    // 1,000 levels: about a million bytes of indentation, well under the limit.
    let text = format!("{}{}", "[".repeat(1_000), "]".repeat(1_000));
    let out = format(&text).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 1_999);
    assert_eq!(lines[999], format!("{}[]", "  ".repeat(999)));

    // 100,000 levels would need about 20 GB of indentation: the run stops at
    // the limit and says so, without echoing anything.
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    let (output, diagnostics) = run("format", json!({ "input": deep }));
    assert_eq!(output, None);
    assert_eq!(
        diagnostics,
        vec![(
            "error".into(),
            "json.output_too_large".into(),
            Value::Null,
            Value::Null
        )]
    );
    let raw = run_single(TOOL, "format", json!({ "input": deep })).unwrap();
    assert_eq!(
        raw["diagnostics"][0]["details"],
        json!({ "limit": MAX_OUTPUT_BYTES })
    );
}

// S3.2: a formatted result is written into a buffer of exactly its size, so
// the peak memory is the input plus the result, however much formatting
// grows the document. Here it grows about 3.4 times.
#[test]
fn format_writes_into_a_buffer_of_its_exact_size() {
    let text = format!("[{}]", vec![r#"{"a":[1,{"b":null}]}"#; 1_000].join(","));
    let outcome =
        navaja_core::with_detached_ctx(|ctx| format::process(&text, Style::Pretty("    "), ctx))
            .unwrap();
    let out = outcome.output.unwrap();
    assert!(
        out.len() > 3 * text.len(),
        "{} vs {}",
        out.len(),
        text.len()
    );
    assert_eq!(out.capacity(), out.len());
    let (four, _) = run("format", json!({ "input": text, "indent": "four_spaces" }));
    assert_eq!(Some(out), four);

    let pretty = format(&text).unwrap();
    let outcome =
        navaja_core::with_detached_ctx(|ctx| format::process(&pretty, Style::Minify, ctx)).unwrap();
    let out = outcome.output.unwrap();
    assert_eq!(out, text);
    assert_eq!(out.capacity(), pretty.len());
}

// Fixture class: surrogates. A pair is one character; a lone half is valid
// JSON (RFC 8259 §8.2) that some parsers refuse, so it is kept with a warning.
#[test]
fn surrogate_pairs_pass_and_lone_halves_warn() {
    let pair = r#"["\ud83d\ude00","\uD83D\uDE00"]"#;
    assert_eq!(minify(pair).as_deref(), Some(pair));
    assert!(codes(pair).is_empty());

    let cases = [
        // (text, columns of the lone halves)
        (r#"["\ud800"]"#, vec![3]),
        (r#"["\udc00"]"#, vec![3]),
        (r#"["\ud800x"]"#, vec![3]),
        (r#"["\ud800\n"]"#, vec![3]),
        (r#"["\ud800\ud800\udc00"]"#, vec![3]),
        (r#"["\udc00\ud800"]"#, vec![3, 9]),
        (r#"{"\ud800":"\udfff"}"#, vec![3, 12]),
    ];
    for (text, columns) in cases {
        let (output, diagnostics) = run("minify", json!({ "input": text }));
        assert_eq!(output.as_deref(), Some(text), "kept as written");
        let found: Vec<_> = diagnostics
            .iter()
            .map(|(severity, code, line, column)| {
                assert_eq!(
                    (severity.as_str(), code.as_str()),
                    ("warning", "json.lone_surrogate")
                );
                assert_eq!(line, &json!(1));
                column.as_u64().unwrap()
            })
            .collect();
        assert_eq!(found, columns, "{text}");
    }
}

#[test]
fn many_lone_surrogates_are_summarised() {
    let text = format!("[{}]", vec![r#""\ud800""#; MAX_WARNINGS + 5].join(","));
    let (output, diagnostics) = run("validate", json!({ "input": text }));
    assert_eq!(output, None);
    assert_eq!(diagnostics.len(), MAX_WARNINGS + 1);
    let last = diagnostics.last().unwrap();
    assert_eq!(
        (last.0.as_str(), last.1.as_str()),
        ("info", "json.more_warnings")
    );
    let raw = run_single(TOOL, "validate", json!({ "input": text })).unwrap();
    assert_eq!(
        raw["diagnostics"][MAX_WARNINGS]["details"],
        json!({ "shown": MAX_WARNINGS, "total": MAX_WARNINGS + 5 })
    );
}

// Fixture class: a byte order mark. RFC 8259 §8.1 lets a parser ignore a
// leading one; it is never written back, but it still counts as a column.
#[test]
fn a_leading_bom_is_accepted_and_dropped() {
    assert_eq!(
        minify("\u{feff}{ \"a\" : 1 }").as_deref(),
        Some(r#"{"a":1}"#)
    );
    assert_eq!(format("\u{feff}[]").as_deref(), Some("[]"));
    assert_eq!(
        error("\u{feff}{,"),
        ("json.unexpected_character".into(), 1, 3)
    );
    assert_eq!(error("\u{feff}"), ("json.empty".into(), 1, 2));
    // Anywhere else it is just an unexpected character.
    assert_eq!(
        error("[\u{feff}1]"),
        ("json.unexpected_character".into(), 1, 2)
    );
    assert_eq!(error("1\u{feff}"), ("json.trailing_content".into(), 1, 2));
}

#[test]
fn every_error_code_with_its_place() {
    let cases: &[(&str, &str, u64, u64)] = &[
        ("", "json.empty", 1, 1),
        ("  \n ", "json.empty", 2, 2),
        ("[1,", "json.unexpected_end", 1, 4),
        ("{\"a\"", "json.unexpected_end", 1, 5),
        ("[tru", "json.unexpected_end", 1, 5),
        ("{\n  \"a\": 1,\n  2\n}", "json.unexpected_character", 3, 3),
        ("[1 2]", "json.unexpected_character", 1, 4),
        ("{\"a\" 1}", "json.unexpected_character", 1, 6),
        ("{\"a\":1]", "json.unexpected_character", 1, 7),
        ("[1}", "json.unexpected_character", 1, 3),
        ("[,]", "json.unexpected_character", 1, 2),
        ("[1,]", "json.unexpected_character", 1, 4),
        ("{'a':1}", "json.unexpected_character", 1, 2),
        ("[nope]", "json.invalid_literal", 1, 2),
        ("[True]", "json.invalid_literal", 1, 2),
        ("[nullx]", "json.invalid_literal", 1, 2),
        ("NaN", "json.invalid_literal", 1, 1),
        ("[01]", "json.invalid_number", 1, 3),
        ("[-]", "json.invalid_number", 1, 3),
        ("[1.]", "json.invalid_number", 1, 4),
        ("[1.e5]", "json.invalid_number", 1, 4),
        ("[1e]", "json.invalid_number", 1, 4),
        ("[+1]", "json.unexpected_character", 1, 2),
        ("[.5]", "json.unexpected_character", 1, 2),
        (r#"["a\x"]"#, "json.invalid_escape", 1, 4),
        (r#"["\u12G4"]"#, "json.invalid_escape", 1, 3),
        ("[\"a\tb\"]", "json.control_character", 1, 4),
        ("[\"a\nb\"]", "json.control_character", 1, 4),
        ("[\"abc", "json.unterminated_string", 1, 2),
        ("[\"abc\\", "json.unterminated_string", 1, 2),
        ("[\"\\u12", "json.unterminated_string", 1, 2),
        ("{} {}", "json.trailing_content", 1, 4),
        ("1 2", "json.trailing_content", 1, 3),
    ];
    for &(text, code, line, column) in cases {
        assert_eq!(error(text), (code.into(), line, column), "{text:?}");
        // Format and minify find the same error and return no output.
        for action in ["format", "minify"] {
            let (output, diagnostics) = run(action, json!({ "input": text }));
            assert_eq!(output, None, "{action} {text:?}");
            assert_eq!(diagnostics.last().unwrap().1, code, "{action} {text:?}");
        }
    }
}

// Columns count UTF-16 code units, as the editor does, and lines end at
// `\n`, `\r\n` or `\r`.
#[test]
fn places_follow_the_editor() {
    // é is one unit, 😀 two.
    assert_eq!(
        error("[\"é😀\", #]"),
        ("json.unexpected_character".into(), 1, 9)
    );
    assert_eq!(
        error("[1,\r\n\r\n  #]"),
        ("json.unexpected_character".into(), 3, 3)
    );
    assert_eq!(
        error("[1,\r\r  #]"),
        ("json.unexpected_character".into(), 3, 3)
    );
    assert_eq!(
        error("[1,\n\r\n\r#]"),
        ("json.unexpected_character".into(), 4, 1)
    );
    // An unterminated string points back at its opening quote, before the
    // warnings found inside it.
    let (_, diagnostics) = run("validate", json!({ "input": "[\n \"\\ud800 é" }));
    let found: Vec<_> = diagnostics
        .iter()
        .map(|d| (d.1.as_str(), d.2.as_u64().unwrap(), d.3.as_u64().unwrap()))
        .collect();
    assert_eq!(
        found,
        vec![
            ("json.lone_surrogate", 2, 3),
            ("json.unterminated_string", 2, 2)
        ]
    );
}

#[test]
fn messages_never_repeat_the_input() {
    let canary = "c4n4ry";
    let texts = [
        canary.to_owned(),
        format!("[\"{canary}"),
        format!("[1 \"{canary}\"]"),
        format!("{{\"{canary}\" 1}}"),
        format!("[\"\\{canary}\"]"),
        format!("[\"{canary}\t\"]"),
        format!("[\"\\ud800{canary}\"]"),
        format!("1 {canary}"),
    ];
    for text in texts {
        for action in ["format", "minify", "validate"] {
            let out = run_single(TOOL, action, json!({ "input": text })).unwrap();
            let shown = out["diagnostics"].to_string();
            assert!(
                !out["diagnostics"].as_array().unwrap().is_empty(),
                "{text:?}"
            );
            assert!(!shown.contains(canary), "{action} {text:?}: {shown}");
        }
    }
}

#[test]
fn cancelled_before_any_work() {
    let cancel = AtomicBool::new(true);
    let services = Services::new();
    let ctx = Ctx::new(&cancel, &|_| {}, &services, &[]);
    for style in [Style::Validate, Style::Minify, Style::Pretty("  ")] {
        let error = format::process("[1,2,3]", style, &ctx).unwrap_err();
        assert_eq!(error.code.as_str(), "core.cancelled");
    }
}

// ---- Proptest against serde_json, 10,000 cases each (roadmap M3 exit) ----

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: 10_000,
        // Don't write proptest-regressions/ into the tool folder (tool-gate).
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// Any JSON value serde_json can write, a few levels deep.
fn any_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<u64>().prop_map(Value::from),
        any::<f64>()
            .prop_filter_map("finite", serde_json::Number::from_f64)
            .prop_map(Value::Number),
        ".{0,8}".prop_map(Value::String),
    ];
    leaf.prop_recursive(4, 48, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            prop::collection::vec((".{0,6}", inner), 0..6)
                .prop_map(|members| Value::Object(members.into_iter().collect())),
        ]
    })
}

/// Fragments that make JSON, near-JSON and junk when strung together.
const FRAGMENTS: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ":",
    ",",
    " ",
    "\n",
    "\r\n",
    "\t",
    "\"a\"",
    "\"\"",
    "\"é😀\"",
    "\"\\n\\u00e9\"",
    "\"\\ud83d\\ude00\"",
    "\"\\ud800\"",
    "\"\\udc00\"",
    "\"\\x\"",
    "\"\\u12\"",
    "\"\t\"",
    "\"",
    "\\",
    "0",
    "1",
    "-",
    "12.5",
    "1e9",
    "-0.0E-3",
    "01",
    "1.",
    ".5",
    "+1",
    "true",
    "false",
    "null",
    "nul",
    "tru",
    "NaN",
    "x",
    "é",
    "'a'",
];

fn near_json() -> impl Strategy<Value = String> {
    prop::collection::vec(prop::sample::select(FRAGMENTS), 0..24).prop_map(|parts| parts.concat())
}

/// serde_json's own output, kept whole or with one character taken out or
/// one fragment put in, so about half the cases are valid.
fn edited_json() -> impl Strategy<Value = String> {
    (
        any_value(),
        any::<bool>(),
        0..3u8,
        any::<prop::sample::Index>(),
        prop::sample::select(FRAGMENTS),
    )
        .prop_map(|(value, pretty, edit, at, fragment)| {
            let mut text = if pretty {
                serde_json::to_string_pretty(&value).unwrap()
            } else {
                serde_json::to_string(&value).unwrap()
            };
            let boundaries: Vec<usize> = text
                .char_indices()
                .map(|(i, _)| i)
                .chain([text.len()])
                .collect();
            let i = boundaries[at.index(boundaries.len())];
            match edit {
                0 => {}
                1 if i < text.len() => {
                    text.remove(i);
                }
                _ => text.insert_str(i, fragment),
            }
            text
        })
}

fn pretty_with(value: &Value, indent: &[u8]) -> String {
    use serde::Serialize;
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent);
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    value.serialize(&mut serializer).unwrap();
    String::from_utf8(out).unwrap()
}

proptest! {
    #![proptest_config(config())]

    /// On anything serde_json writes, the tool's format matches serde_json's
    /// pretty printer byte for byte, with each indent, and minify matches its
    /// compact writer.
    #[test]
    fn matches_serde_json_writers(value in any_value()) {
        let compact = serde_json::to_string(&value).unwrap();
        let two = pretty_with(&value, b"  ");
        prop_assert_eq!(format(&compact), Some(two.clone()));
        prop_assert_eq!(format(&two), Some(two.clone()));
        prop_assert_eq!(minify(&two), Some(compact.clone()));
        let (four, _) = run("format", json!({ "input": compact, "indent": "four_spaces" }));
        prop_assert_eq!(four, Some(pretty_with(&value, b"    ")));
        let (tab, diagnostics) = run("format", json!({ "input": compact, "indent": "tab" }));
        prop_assert_eq!(tab, Some(pretty_with(&value, b"\t")));
        prop_assert!(diagnostics.is_empty());
    }

    /// On near-JSON, the tool and serde_json agree on what is valid, except
    /// for lone surrogates, which only the tool accepts (with a warning), and
    /// numbers beyond f64, which only the tool keeps. What the tool writes
    /// reads back as the same value.
    #[test]
    fn agrees_with_serde_json_on_validity(text in prop_oneof![near_json(), edited_json()]) {
        let oracle = serde_json::from_str::<Value>(&text);
        let (_, diagnostics) = run("validate", json!({ "input": text }));
        let valid = !diagnostics.iter().any(|d| d.0 == "error");
        let lone = diagnostics.iter().any(|d| d.1 == "json.lone_surrogate");
        match &oracle {
            Ok(_) => prop_assert!(valid, "serde_json accepts {:?}: {:?}", text, diagnostics),
            Err(e) if valid => {
                // serde_json's default build reads numbers as f64.
                let huge = e.to_string().starts_with("number out of range");
                prop_assert!(lone || huge, "serde_json refuses {:?} ({}), the tool accepts it", text, e);
            }
            Err(_) => {}
        }
        if let Ok(expected) = oracle {
            for out in [minify(&text), format(&text)] {
                let out = out.expect("valid input has output");
                prop_assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), expected.clone());
            }
        }
    }
}
