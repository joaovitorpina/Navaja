use std::sync::atomic::AtomicBool;

use data_encoding::{BASE64, BASE64_NOPAD, BASE64URL, BASE64URL_NOPAD};
use navaja_core::{BinaryValue, Ctx, Services, Value, run_single};
use proptest::prelude::*;
use serde_json::json;

use super::{DECODE_CHUNK, ENCODE_CHUNK, TOOL};

const SETTINGS: [(&str, bool); 4] = [
    ("standard", true),
    ("standard", false),
    ("url_safe", true),
    ("url_safe", false),
];

fn encode_with(text: &str, alphabet: &str, padding: bool) -> String {
    let input = json!({ "input": text, "alphabet": alphabet, "padding": padding });
    let out = run_single(TOOL, "encode", input).unwrap();
    assert_eq!(out["bytes"], Value::Null);
    out["text"].as_str().expect("text").to_owned()
}

fn encode(text: &str) -> String {
    let out = run_single(TOOL, "encode", json!({ "input": text })).unwrap();
    out["text"].as_str().expect("text").to_owned()
}

/// A decode that succeeds: the whole output object.
fn decode(text: &str) -> Value {
    run_single(TOOL, "decode", json!({ "input": text }))
        .unwrap_or_else(|e| panic!("decode {text:?}: {e:?}"))
}

fn decode_text(text: &str) -> String {
    let out = decode(text);
    assert_eq!(out["bytes"], Value::Null, "{text:?}");
    out["text"].as_str().expect("text").to_owned()
}

/// A decode that fails: `(code, details)`.
fn decode_error(text: &str) -> (String, Value) {
    let error = run_single(TOOL, "decode", json!({ "input": text })).unwrap_err();
    (
        error.code.as_str().to_owned(),
        error.details.unwrap_or(Value::Null),
    )
}

// RFC 4648 §10, plus text that uses the two alphabet-specific characters.
#[test]
fn encodes_the_rfc_vectors_and_each_alphabet() {
    let vectors = [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];
    for (text, base64) in vectors {
        assert_eq!(encode(text), base64);
        assert_eq!(
            encode_with(text, "standard", false),
            base64.trim_end_matches('=')
        );
        assert_eq!(decode_text(base64), text);
    }
    // 0x3f 0x3e 0x3f: "?>?" uses index 63, and "<<???>>" uses 62 and 63.
    assert_eq!(encode("?>?"), "Pz4/");
    assert_eq!(encode_with("?>?", "url_safe", true), "Pz4_");
    assert_eq!(encode("<<???>>"), "PDw/Pz8+Pg==");
    assert_eq!(encode_with("<<???>>", "standard", false), "PDw/Pz8+Pg");
    assert_eq!(encode_with("<<???>>", "url_safe", true), "PDw_Pz8-Pg==");
    assert_eq!(encode_with("<<???>>", "url_safe", false), "PDw_Pz8-Pg");
}

#[test]
fn encodes_non_ascii_text_as_utf8() {
    assert_eq!(encode("é😀"), "w6nwn5iA");
    assert_eq!(encode("a\r\nb\n"), "YQ0KYgo=");
    assert_eq!(decode_text("w6nwn5iA"), "é😀");
}

#[test]
fn decodes_every_variant_and_a_mix() {
    for base64 in [
        "PDw/Pz8+Pg==",
        "PDw/Pz8+Pg",
        "PDw_Pz8-Pg==",
        "PDw_Pz8-Pg",
        "PDw_Pz8+Pg=",
        "PDw/Pz8-Pg",
    ] {
        if base64.ends_with("Pg=") {
            // One "=" where two are needed is an error, not a variant.
            assert_eq!(decode_error(base64).0, "base64.bad_padding");
            continue;
        }
        assert_eq!(decode_text(base64), "<<???>>", "{base64}");
    }
}

#[test]
fn skips_whitespace_anywhere() {
    // MIME wraps at 76 characters with CRLF; PEM at 64 with LF.
    let text = "The quick brown fox jumps over the lazy dog, twice: the quick brown fox.";
    let wrapped: String = encode(text)
        .as_bytes()
        .chunks(20)
        .map(|line| format!("  {}\r\n", std::str::from_utf8(line).unwrap()))
        .collect();
    assert_eq!(decode_text(&wrapped), text);
    assert_eq!(decode_text("Zm9v\tYmFy \n"), "foobar");
    assert_eq!(decode_text("Zm9vYg =\n="), "foob");
}

#[test]
fn empty_and_blank_input_give_empty_text() {
    assert_eq!(encode(""), "");
    for setting in SETTINGS {
        assert_eq!(encode_with("", setting.0, setting.1), "");
    }
    assert_eq!(decode_text(""), "");
    assert_eq!(decode_text(" \r\n\t"), "");
}

#[test]
fn bytes_that_are_not_utf8_come_back_as_binary() {
    for (base64, bytes) in [
        ("/w==", &[0xff][..]),
        ("AP8", &[0x00, 0xff][..]),
        ("gICA", &[0x80, 0x80, 0x80][..]),
        ("w6g", &[0xc3, 0xa8][..]), // valid UTF-8: "è"
        ("w6", &[0xc3][..]),        // the same, cut short
        ("iVBORw0KGgo=", b"\x89PNG\r\n\x1a\n"),
    ] {
        let out = decode(base64);
        match std::str::from_utf8(bytes) {
            Ok(text) => {
                assert_eq!(out["text"], text);
                assert_eq!(out["bytes"], Value::Null);
            }
            Err(_) => {
                assert_eq!(out["text"], Value::Null, "{base64}");
                assert_eq!(
                    out["bytes"],
                    serde_json::to_value(BinaryValue::from_bytes(bytes)).unwrap()
                );
            }
        }
    }
    assert_eq!(decode("/w==")["bytes"], json!({ "len": 1, "hex": "ff" }));
}

// UTF-8 that holds control characters, even NUL, is still text.
#[test]
fn utf8_with_control_characters_is_text() {
    assert_eq!(decode_text("AAEC"), "\0\u{1}\u{2}");
}

// The unused low bits of the last character are ignored, as atob does:
// "QR" and "QQ" both decode to "A".
#[test]
fn ignores_the_unused_bits_of_the_last_character() {
    assert_eq!(decode_text("QQ=="), "A");
    assert_eq!(decode_text("QR=="), "A");
    assert_eq!(decode_text("QUJ"), "AB");
    assert_eq!(decode_text("QUL"), "AB");
}

#[test]
fn invalid_characters_say_where() {
    let cases: &[(&str, u64, u64)] = &[
        ("QUJD!", 1, 5),
        ("QUJD\nQé==", 2, 2),
        ("QUJD\r\n  Q.", 2, 4),
        ("😀QUJD", 1, 1),
        ("QQ==QQ==", 1, 3),
        ("QQ=A", 1, 3),
        ("é", 1, 1),
        // Also when the length or padding is wrong: the character comes first.
        ("QUJDé", 1, 5),
        ("Q!=", 1, 2),
        ("a😀b😀c\nxy😀z", 1, 2),
    ];
    for &(text, line, column) in cases {
        let (code, details) = decode_error(text);
        assert_eq!(code, "base64.invalid_character", "{text:?}");
        assert_eq!(
            details,
            json!({ "line": line, "column": column }),
            "{text:?}"
        );
    }
    // Columns count UTF-16 code units, as the editor does.
    let (_, details) = decode_error("Zm9v\n\u{2028}");
    assert_eq!(details, json!({ "line": 2, "column": 1 }));
}

#[test]
fn a_lone_character_in_the_last_group_is_a_length_error() {
    for (text, line, column) in [
        ("Q", 1, 1),
        ("QUJDR", 1, 5),
        ("QUJD\nR", 2, 1),
        ("QUJDR=", 1, 5),
        ("QUJD R ==", 1, 6),
    ] {
        let (code, details) = decode_error(text);
        assert_eq!(code, "base64.invalid_length", "{text:?}");
        assert_eq!(
            details,
            json!({ "line": line, "column": column }),
            "{text:?}"
        );
    }
}

#[test]
fn padding_must_be_complete_or_absent() {
    for (text, column, expected, found) in [
        ("QQ=", 3, 2, 1),
        ("QQ===", 3, 2, 3),
        ("QUI==", 4, 1, 2),
        ("QUJD=", 5, 0, 1),
        ("QUJD====", 5, 0, 4),
    ] {
        let (code, details) = decode_error(text);
        assert_eq!(code, "base64.bad_padding", "{text:?}");
        assert_eq!(
            details,
            json!({ "line": 1, "column": column, "expected": expected, "found": found }),
            "{text:?}"
        );
    }
    let (_, details) = decode_error("QQ\n =");
    assert_eq!(details["line"], 2);
    assert_eq!(details["column"], 2);
}

#[test]
fn messages_never_repeat_the_input() {
    let canary = "SECRETZZ";
    for text in [
        format!("{canary}!"),
        format!("{canary}Q"),
        format!("{canary}QQ="),
        format!("{canary}é"),
        format!("{canary}\n{canary}?{canary}"),
    ] {
        let error = run_single(TOOL, "decode", json!({ "input": text })).unwrap_err();
        assert!(error.code.as_str().starts_with("base64."), "{text:?}");
        assert!(!error.message.contains(canary), "{}", error.message);
        assert!(
            !error.message.contains(['!', '?', 'é']),
            "{}",
            error.message
        );
        let details = error.details.unwrap().to_string();
        assert!(!details.contains(canary), "{details}");
    }
}

#[test]
fn unknown_keys_and_wrong_types_are_refused() {
    for input in [
        json!({ "input": "QQ==", "wrap": 76 }),
        json!({ "input": "QQ==", "alphabet": "base64url" }),
        json!({ "input": "QQ==", "padding": "yes" }),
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
    let error = super::encode(b"foo", super::Alphabet::Standard, true, &ctx).unwrap_err();
    assert_eq!(error.code.as_str(), "core.cancelled");
    for text in ["Zm9v", "Zm9v\n"] {
        let error = super::decode(text, &ctx).unwrap_err();
        assert_eq!(error.code.as_str(), "core.cancelled");
    }
}

// Inputs spanning several chunks, so chunk edges, padding and positions
// after the first chunk are all exercised.
#[test]
fn large_inputs_cross_chunk_boundaries() {
    let text: String = (0..ENCODE_CHUNK * 2 + 7)
        .map(|i| char::from(b' ' + (i % 95) as u8))
        .collect();
    for (alphabet, padding) in SETTINGS {
        let encoded = encode_with(&text, alphabet, padding);
        let reference = match (alphabet, padding) {
            ("standard", true) => BASE64.encode(text.as_bytes()),
            ("standard", false) => BASE64_NOPAD.encode(text.as_bytes()),
            ("url_safe", true) => BASE64URL.encode(text.as_bytes()),
            _ => BASE64URL_NOPAD.encode(text.as_bytes()),
        };
        assert!(encoded == reference, "{alphabet} {padding}");
        assert!(decode_text(&encoded) == text, "{alphabet} {padding}");
    }

    // The result is written into a buffer of its exact size.
    let direct = navaja_core::with_detached_ctx(|ctx| {
        super::encode(text.as_bytes(), super::Alphabet::UrlSafe, false, ctx)
    })
    .unwrap();
    assert_eq!(direct.capacity(), direct.len());

    // A bad character in the third decode chunk, after wrapped lines.
    let encoded = encode(&text);
    let mut wrapped: String = encoded
        .as_bytes()
        .chunks(76)
        .map(|line| format!("{}\n", std::str::from_utf8(line).unwrap()))
        .collect();
    let at = DECODE_CHUNK * 2 + 10;
    let lines_before = at / 76;
    let byte = at + lines_before;
    wrapped.replace_range(byte..=byte, "*");
    let (code, details) = decode_error(&wrapped);
    assert_eq!(code, "base64.invalid_character");
    assert_eq!(
        details,
        json!({ "line": lines_before + 1, "column": at % 76 + 1 })
    );
}

// Issue #63's note: 50,000,000 bytes encode to about 66.7 million, just
// under the 64 MiB copy cap. Release builds only: debug is too slow.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug builds")]
fn fifty_megabytes_encode_and_decode() {
    let text = "a".repeat(50_000_000);
    let encoded = encode(&text);
    assert_eq!(encoded.len(), 66_666_668);
    assert!(encoded.len() < 64 * 1024 * 1024);
    assert!(decode_text(&encoded) == text);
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

    /// decode(encode(x)) == x for every alphabet and padding setting: each
    /// case runs all four, so each setting gets 10,000 cases.
    #[test]
    fn decode_reverses_encode(text in any::<String>()) {
        for (alphabet, padding) in SETTINGS {
            let encoded = encode_with(&text, alphabet, padding);
            prop_assert_eq!(decode_text(&encoded), text.clone(), "{} {}", alphabet, padding);
        }
    }

    /// Any bytes, encoded by data-encoding in each variant, decode to the
    /// same bytes: as text when they are UTF-8, otherwise as Binary.
    #[test]
    fn decodes_any_bytes_in_any_variant(bytes in proptest::collection::vec(any::<u8>(), 0..300)) {
        let expected = match std::str::from_utf8(&bytes) {
            Ok(text) => json!({ "text": text, "bytes": null }),
            Err(_) => json!({ "text": null, "bytes": BinaryValue::from_bytes(&bytes) }),
        };
        for encoding in [&BASE64, &BASE64_NOPAD, &BASE64URL, &BASE64URL_NOPAD] {
            let encoded = encoding.encode(&bytes);
            prop_assert_eq!(decode(&encoded), expected.clone());
        }
    }
}
