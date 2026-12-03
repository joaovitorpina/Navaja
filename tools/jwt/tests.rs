use std::sync::atomic::AtomicBool;

use data_encoding::{BASE64, BASE64URL_NOPAD};
use jiff::Timestamp;
use navaja_core::{Ctx, KeyValueRow, Services, Value, run_single, with_detached_ctx};
use proptest::prelude::*;
use serde_json::json;

use super::{Decoded, NOT_VERIFIED, Status, TOOL, Time, read_time, relative, status, utc};

/// The fixed "now" of these tests: 2026-12-03 02:00:00 UTC.
const NOW: i64 = 1_796_263_200;

fn now() -> Timestamp {
    Timestamp::from_second(NOW).unwrap()
}

fn b64(text: &str) -> String {
    BASE64URL_NOPAD.encode(text.as_bytes())
}

/// A token with this header and payload JSON, and a made-up signature.
fn token(header: &str, payload: &str) -> String {
    format!("{}.{}.c2lnbmF0dXJl", b64(header), b64(payload))
}

fn hs256(payload: &str) -> String {
    token(r#"{"alg":"HS256","typ":"JWT"}"#, payload)
}

fn decode_at(text: &str, now: Timestamp) -> Result<Option<Decoded>, navaja_core::ToolError> {
    with_detached_ctx(|ctx| super::decode(text, now, ctx))
}

fn decoded(text: &str) -> Decoded {
    decode_at(text, now())
        .unwrap_or_else(|e| panic!("decode failed: {e:?}"))
        .expect("a token")
}

/// A decode that fails: `(code, details)`.
fn failure(text: &str) -> (String, Option<Value>, String) {
    let error = decode_at(text, now()).expect_err("an error");
    (error.code.as_str().to_owned(), error.details, error.message)
}

fn find<'a>(rows: &'a [KeyValueRow], key: &str) -> &'a KeyValueRow {
    rows.iter()
        .find(|r| r.key == key)
        .unwrap_or_else(|| panic!("no row {key} in {rows:?}"))
}

/// A JWS's payload rows; a JWE has none.
fn payload_rows(out: &Decoded) -> &[KeyValueRow] {
    out.payload.as_deref().expect("a signed token's payload")
}

fn pairs(rows: &[KeyValueRow]) -> Vec<(&str, &str)> {
    rows.iter()
        .map(|r| (r.key.as_str(), r.value.as_str()))
        .collect()
}

// ---- The issue's "Done when" ----

#[test]
fn an_expired_token_shows_expired_with_the_relative_time() {
    let exp = NOW - 3 * 3600 - 12 * 60;
    let out = decoded(&hs256(&format!(r#"{{"sub":"1","exp":{exp}}}"#)));
    let status = find(&out.token, "Status");
    assert_eq!(status.value, "expired");
    assert_eq!(
        status.note.as_deref(),
        Some("exp was 3 hours 12 minutes ago")
    );
    let exp_row = find(payload_rows(&out), "exp");
    assert_eq!(exp_row.value, exp.to_string());
    assert_eq!(
        exp_row.note.as_deref(),
        Some("2026-12-02 22:48:00 UTC, 3 hours 12 minutes ago")
    );
}

#[test]
fn a_future_nbf_shows_not_yet_valid() {
    let nbf = NOW + 2 * 86_400 + 3600;
    let out = decoded(&hs256(&format!(r#"{{"nbf":{nbf},"exp":{}}}"#, nbf + 3600)));
    let status = find(&out.token, "Status");
    assert_eq!(status.value, "not yet valid");
    assert_eq!(status.note.as_deref(), Some("nbf is in 2 days 1 hour"));
}

#[test]
fn a_bearer_prefix_is_ignored() {
    let plain = hs256(r#"{"sub":"1234567890"}"#);
    let expected = pairs(payload_rows(&decoded(&plain)))
        .iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect::<Vec<_>>();
    for text in [
        format!("Bearer {plain}"),
        format!("bearer {plain}"),
        format!("BEARER\t{plain}"),
        format!("  Bearer   {plain}\n"),
    ] {
        let got = decoded(&text);
        let got: Vec<_> = pairs(payload_rows(&got))
            .iter()
            .map(|&(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        assert_eq!(got, expected, "{text:?}");
    }
    // "Bearer" alone, or with nothing after it, is blank input.
    assert!(decode_at("Bearer", now()).unwrap().is_none());
    assert!(decode_at("  bearer  ", now()).unwrap().is_none());
    // Only a whole word is stripped: "Bearer" glued to the token stays.
    assert!(decode_at(&format!("Bearer{plain}"), now()).is_err());
}

#[test]
fn every_result_says_the_signature_is_not_verified() {
    for text in [
        hs256("{}"),
        token(r#"{"alg":"none"}"#, r#"{"a":1}"#)
            .trim_end_matches("c2lnbmF0dXJl")
            .to_owned(),
        token(r#"{"alg":"RS256"}"#, r#"{"exp":1}"#),
    ] {
        let out = decoded(&text);
        assert_eq!(find(&out.token, "Signature").value, NOT_VERIFIED);
    }
    let unsigned = token(r#"{"alg":"none"}"#, "{}");
    let unsigned = &unsigned[..unsigned.len() - "c2lnbmF0dXJl".len()];
    let out = decoded(unsigned);
    assert_eq!(
        find(&out.token, "Signature").note.as_deref(),
        Some("The token carries no signature")
    );
}

// ---- Through the registry ----

#[test]
fn the_tool_returns_three_key_value_outputs() {
    // The clock is real here, so only shapes and labels are checked.
    let text = hs256(r#"{"sub":"1234567890","name":"José","iat":1516239022}"#);
    let out = run_single(TOOL, "decode", json!({ "input": text })).unwrap();
    let token: Vec<KeyValueRow> = serde_json::from_value(out["token"].clone()).unwrap();
    assert_eq!(token[0].key, "Status");
    assert_eq!(token[0].value, "valid");
    assert_eq!(token[1].value, NOT_VERIFIED);
    let header: Vec<KeyValueRow> = serde_json::from_value(out["header"].clone()).unwrap();
    assert_eq!(pairs(&header), [("alg", "HS256"), ("typ", "JWT")]);
    assert_eq!(header[0].note.as_deref(), Some("HMAC with SHA-256"));
    let payload: Vec<KeyValueRow> = serde_json::from_value(out["payload"].clone()).unwrap();
    assert_eq!(
        pairs(&payload),
        [
            ("sub", "1234567890"),
            ("name", "José"),
            ("iat", "1516239022")
        ]
    );
    assert!(
        payload[2]
            .note
            .as_deref()
            .unwrap()
            .starts_with("2018-01-18 01:30:22 UTC, ")
    );
}

#[test]
fn blank_input_gives_empty_outputs() {
    for text in ["", "   ", "\n\t", "Bearer "] {
        let out = run_single(TOOL, "decode", json!({ "input": text })).unwrap();
        assert_eq!(
            out,
            json!({ "token": null, "header": null, "payload": null }),
            "{text:?}"
        );
    }
}

// ---- Claims ----

#[test]
fn claims_keep_their_order_and_show_non_strings_as_json() {
    let out = decoded(&hs256(
        r#"{"z":1,"a":"text","n":null,"b":true,"arr":[1,"x"],"obj":{"k":"v"},"f":1.5,"u":"é\n"}"#,
    ));
    assert_eq!(
        pairs(payload_rows(&out)),
        [
            ("z", "1"),
            ("a", "text"),
            ("n", "null"),
            ("b", "true"),
            ("arr", r#"[1,"x"]"#),
            ("obj", r#"{"k":"v"}"#),
            ("f", "1.5"),
            ("u", "é\n"),
        ]
    );
}

#[test]
fn a_repeated_claim_is_shown_twice_and_the_last_one_counts() {
    let out = decoded(&hs256(&format!(
        r#"{{"exp":{},"sub":"a","exp":{}}}"#,
        NOW + 60,
        NOW - 60
    )));
    let exps: Vec<_> = payload_rows(&out)
        .iter()
        .filter(|r| r.key == "exp")
        .collect();
    assert_eq!(exps.len(), 2);
    assert!(
        exps[0]
            .note
            .as_deref()
            .unwrap()
            .contains("appears more than once")
    );
    assert_eq!(find(&out.token, "Status").value, "expired");
}

#[test]
fn header_alg_names_its_algorithm() {
    let out = decoded(&token(r#"{"alg":"ES256","kid":"key-1"}"#, "{}"));
    assert_eq!(
        find(&out.header, "alg").note.as_deref(),
        Some("ECDSA P-256 with SHA-256")
    );
    assert_eq!(find(&out.header, "kid").note, None);
    let out = decoded(&token(r#"{"alg":"XY999"}"#, "{}"));
    assert_eq!(find(&out.header, "alg").note, None);
}

// ---- Times ----

#[test]
fn times_show_epoch_utc_and_relative_time() {
    let cases: &[(&str, &str)] = &[
        (&NOW.to_string(), "2026-12-03 02:00:00 UTC, now"),
        (
            &(NOW + 1).to_string(),
            "2026-12-03 02:00:01 UTC, in 1 second",
        ),
        (
            &(NOW - 90).to_string(),
            "2026-12-03 01:58:30 UTC, 1 minute 30 seconds ago",
        ),
        ("0", "1970-01-01 00:00:00 UTC, 56 years 11 months ago"),
        ("1796263200.25", "2026-12-03 02:00:00.25 UTC, now"),
        ("-1", "1969-12-31 23:59:59 UTC, 56 years 11 months ago"),
        ("1828800000", "2027-12-14 16:00:00 UTC, in 1 year 11 days"),
        (
            "1e300",
            "After the year 9999, too far ahead to show as a date",
        ),
        (
            "18446744073709551615",
            "After the year 9999, too far ahead to show as a date",
        ),
        (
            "-1e300",
            "Before the year -9999, too far back to show as a date",
        ),
        (
            r#""1796263200""#,
            "Not a number of seconds, so not read as a time",
        ),
        ("true", "Not a number of seconds, so not read as a time"),
    ];
    for &(value, note) in cases {
        let out = decoded(&hs256(&format!(r#"{{"iat":{value}}}"#)));
        assert_eq!(
            find(payload_rows(&out), "iat").note.as_deref(),
            Some(note),
            "{value}"
        );
    }
}

#[test]
fn utc_and_relative_round_down_to_seconds() {
    let t = Timestamp::new(NOW, 999_999_999).unwrap();
    assert_eq!(utc(t), "2026-12-03 02:00:00.999999999 UTC");
    // 0.999999999 s ahead rounds down to the second: "now".
    assert_eq!(relative(t, now()).as_deref(), Some("now"));
    let later = Timestamp::from_second(NOW + 86_400 * 31).unwrap();
    assert_eq!(relative(later, now()).as_deref(), Some("in 1 month"));
}

#[test]
fn status_follows_rfc_7519_with_no_leeway() {
    let at = |s: i64| Some(Time::At(Timestamp::from_second(s).unwrap()));
    // exp: expired from the instant it names.
    assert_eq!(status(at(NOW), None, now()), Status::Expired);
    assert_eq!(status(at(NOW + 1), None, now()), Status::Valid);
    // nbf: valid from the instant it names.
    assert_eq!(status(None, at(NOW), now()), Status::Valid);
    assert_eq!(status(None, at(NOW + 1), now()), Status::NotYetValid);
    // Expired wins over not yet valid.
    assert_eq!(status(at(NOW - 1), at(NOW + 1), now()), Status::Expired);
    assert_eq!(status(None, None, now()), Status::Valid);
    assert_eq!(status(Some(Time::NotNumber), None, now()), Status::Unknown);
    assert_eq!(status(Some(Time::AfterMax), None, now()), Status::Valid);
    assert_eq!(status(Some(Time::BeforeMin), None, now()), Status::Expired);
    assert_eq!(
        status(None, Some(Time::AfterMax), now()),
        Status::NotYetValid
    );
}

#[test]
fn status_notes() {
    let note = |payload: &str| {
        let out = decoded(&hs256(payload));
        let row = find(&out.token, "Status");
        (row.value.clone(), row.note.clone().unwrap())
    };
    assert_eq!(
        note("{}"),
        ("valid".into(), "No exp claim, so it does not expire".into())
    );
    assert_eq!(
        note(&format!(r#"{{"exp":{}}}"#, NOW + 300)),
        ("valid".into(), "exp is in 5 minutes".into())
    );
    assert_eq!(
        note(r#"{"exp":"tomorrow"}"#),
        ("unknown".into(), "exp is not a number of seconds".into())
    );
    assert_eq!(
        note(r#"{"nbf":null}"#),
        ("unknown".into(), "nbf is not a number of seconds".into())
    );
    assert_eq!(
        note(r#"{"exp":1e300}"#),
        ("valid".into(), "exp is after the year 9999".into())
    );
}

#[test]
fn read_time_accepts_integers_and_fractions() {
    assert_eq!(
        read_time(&NOW.to_string()),
        Time::At(Timestamp::from_second(NOW).unwrap())
    );
    assert_eq!(
        read_time("1.5"),
        Time::At(Timestamp::new(1, 500_000_000).unwrap())
    );
    // A plain decimal is exact to the nanosecond; extra digits are cut.
    assert_eq!(
        read_time("1796263200.1234567891"),
        Time::At(Timestamp::new(NOW, 123_456_789).unwrap())
    );
    assert_eq!(
        read_time("-1.25"),
        Time::At(Timestamp::new(-1, -250_000_000).unwrap())
    );
    assert_eq!(
        read_time("1.5e3"),
        Time::At(Timestamp::from_second(1500).unwrap())
    );
    assert_eq!(read_time(r#""1""#), Time::NotNumber);
    assert_eq!(read_time("null"), Time::NotNumber);
    assert_eq!(read_time(&i64::MIN.to_string()), Time::BeforeMin);
    assert_eq!(read_time("1e400"), Time::AfterMax);
    assert_eq!(read_time("99999999999999999999999"), Time::AfterMax);
}

// ---- Lenient input ----

#[test]
fn whitespace_padding_and_either_alphabet_are_accepted() {
    // "?>" encodes to "Pz4" in URL-safe Base64 and "Pz4" in standard; "~~~"
    // encodes to "fn5-" and "fn5+", so both alphabets are exercised.
    let header = r#"{"alg":"HS256","x":"~~~"}"#;
    let payload = r#"{"s":"???"}"#;
    let url = format!("{}.{}.c2ln", b64(header), b64(payload));
    let standard = format!(
        "{}.{}.c2ln",
        BASE64.encode(header.as_bytes()),
        BASE64.encode(payload.as_bytes())
    );
    assert_ne!(url.replace('=', ""), standard.replace('=', ""));
    let wrapped: String = url
        .chars()
        .enumerate()
        .flat_map(|(i, c)| if i % 10 == 9 { vec![c, '\n'] } else { vec![c] })
        .collect();
    let expected = pairs(payload_rows(&decoded(&url)))
        .iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect::<Vec<_>>();
    for text in [standard, wrapped] {
        let got: Vec<_> = pairs(payload_rows(&decoded(&text)))
            .iter()
            .map(|&(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        assert_eq!(got, expected, "{text:?}");
    }
}

// ---- Encrypted tokens (JWE) ----

/// RFC 7516 appendix A.3: A128KW and A128CBC-HS256. Its four encrypted parts.
const JWE_PARTS: [&str; 4] = [
    "6KB707dM9YTIgHtLvtgWQ8mKwboJW3of9locizkDTHzBC2IlrT1oOQ",
    "AxY8DCtDaGlsbGljb3RoZQ",
    "KDlTtXchhZTGufMYmOYGS4HffxPSUrfmqCHXaI9wOGY",
    "U0m_YmjN04DJvceFICbCVQ",
];

fn jwe(header: &str) -> String {
    format!("{}.{}", b64(header), JWE_PARTS.join("."))
}

fn rfc_jwe() -> String {
    jwe(r#"{"alg":"A128KW","enc":"A128CBC-HS256"}"#)
}

#[test]
fn a_jwe_shows_its_header_only() {
    let text = rfc_jwe();
    assert!(text.starts_with("eyJhbGciOiJBMTI4S1ciLCJlbmMiOiJBMTI4Q0JDLUhTMjU2In0."));
    let out = decoded(&text);
    assert_eq!(
        pairs(&out.header),
        [("alg", "A128KW"), ("enc", "A128CBC-HS256")]
    );
    assert_eq!(
        out.header[0].note.as_deref(),
        Some("Key wrapped with AES-128 Key Wrap")
    );
    assert_eq!(
        out.header[1].note.as_deref(),
        Some("Content encrypted with AES-128 CBC and HMAC SHA-256")
    );
    assert!(out.payload.is_none());
    assert_eq!(
        pairs(&out.token),
        [
            ("Type", "encrypted (JWE)"),
            ("Status", "unknown"),
            ("Signature", NOT_VERIFIED),
        ]
    );
    assert_eq!(
        out.token[0].note.as_deref(),
        Some("Only the header is shown: the payload was not decrypted")
    );
}

#[test]
fn a_jwe_shows_nothing_from_its_encrypted_parts() {
    let text = rfc_jwe();
    let out = run_single(TOOL, "decode", json!({ "input": text })).unwrap();
    assert_eq!(out["payload"], Value::Null);
    let shown = out.to_string();
    for part in JWE_PARTS {
        assert!(!shown.contains(part), "{part} in {shown}");
        // Nor any of its decoded bytes as text, such as the IV's "Cthilicothe".
        let bytes = data_encoding::BASE64URL_NOPAD
            .decode(part.as_bytes())
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        for word in text.split(|c: char| !c.is_ascii_alphanumeric()) {
            if word.len() >= 6 {
                assert!(!shown.contains(word), "{word:?} in {shown}");
            }
        }
    }
}

#[test]
fn a_jwe_with_dir_has_an_empty_encrypted_key() {
    let text = format!(
        "{}..{}.{}.{}",
        b64(r#"{"alg":"dir","enc":"A256GCM","zip":"DEF","kid":"k1"}"#),
        JWE_PARTS[1],
        JWE_PARTS[2],
        JWE_PARTS[3]
    );
    let out = decoded(&text);
    let notes: Vec<_> = out.header.iter().map(|r| r.note.as_deref()).collect();
    assert_eq!(
        notes,
        [
            Some("A shared key used directly, with no encrypted key"),
            Some("Content encrypted with AES-256 GCM"),
            Some("Compressed with DEFLATE before encryption"),
            None,
        ]
    );
}

#[test]
fn a_jwe_takes_the_same_lenient_input() {
    let plain = rfc_jwe();
    let wrapped: String = plain
        .chars()
        .enumerate()
        .flat_map(|(i, c)| if i % 20 == 19 { vec![c, '\n'] } else { vec![c] })
        .collect();
    let standard = plain.replace('_', "/");
    for text in [format!("BEARER {plain}"), wrapped, standard] {
        assert_eq!(
            pairs(&decoded(&text).header),
            [("alg", "A128KW"), ("enc", "A128CBC-HS256")],
            "{text:?}"
        );
    }
}

#[test]
fn a_jwe_header_keeps_unknown_values_and_repeats() {
    let out = decoded(&jwe(
        r#"{"alg":"HS256","enc":"X","enc":"A128GCM","cty":"JWT"}"#,
    ));
    // A JWS algorithm in a JWE header gets no note: it names no key method.
    assert_eq!(out.header[0].note, None);
    assert_eq!(
        out.header[1].note.as_deref(),
        Some("This name appears more than once; most libraries use the last")
    );
    assert_eq!(
        out.header[2].note.as_deref(),
        Some(
            "Content encrypted with AES-128 GCM. This name appears more than once; most \
             libraries use the last"
        )
    );
    assert_eq!(out.header[3].value, "JWT");
}

#[test]
fn a_large_jwe_ciphertext_is_checked_to_the_end() {
    // Past the 64 KiB chunk the check reads in, both ways.
    let ciphertext = "A".repeat(200_003 * 4);
    let good = format!(
        "{}.{}.{}.{ciphertext}.{}",
        b64("{}"),
        JWE_PARTS[0],
        JWE_PARTS[1],
        JWE_PARTS[3]
    );
    assert!(decoded(&good).payload.is_none());
    let bad = good.replacen(&ciphertext, &format!("{}*", &ciphertext[1..]), 1);
    let (code, details, _) = failure(&bad);
    assert_eq!(code, "jwt.invalid_base64");
    assert_eq!(details, Some(json!({ "part": "ciphertext" })));
    // One symbol too many is a length no Base64 text can have.
    let long = good.replacen(&ciphertext, &format!("{ciphertext}A"), 1);
    assert_eq!(failure(&long).0, "jwt.invalid_base64");
}

#[test]
fn a_wrong_part_count_names_both_shapes() {
    let (_, _, message) = failure("a.b.c.d");
    assert_eq!(
        message,
        "A JWT has three parts separated by dots, or five if it is encrypted, but this has 4. \
         Check that the whole token was pasted."
    );
}

// ---- Errors ----

#[test]
fn every_error_code() {
    let good = b64("{}");
    let cases: Vec<(String, &str, Value)> = vec![
        (
            "abc".into(),
            "jwt.wrong_part_count",
            json!({ "expected": 3, "found": 1 }),
        ),
        (
            format!("{good}.{good}"),
            "jwt.wrong_part_count",
            json!({ "expected": 3, "found": 2 }),
        ),
        (
            format!("{good}.{good}.{good}.x"),
            "jwt.wrong_part_count",
            json!({ "expected": 3, "found": 4 }),
        ),
        (
            format!("{good}.a.b.c.d"),
            "jwt.invalid_base64",
            json!({ "part": "encrypted key" }),
        ),
        (
            format!("{good}..a*b.c.d"),
            "jwt.invalid_base64",
            json!({ "part": "initialization vector" }),
        ),
        (
            format!("{good}...a.d"),
            "jwt.invalid_base64",
            json!({ "part": "ciphertext" }),
        ),
        (
            format!("{good}....d$"),
            "jwt.invalid_base64",
            json!({ "part": "authentication tag" }),
        ),
        (
            format!("{}....", b64("[]")),
            "jwt.not_object",
            json!({ "part": "header" }),
        ),
        (
            format!("{}....", b64("{")),
            "jwt.invalid_json",
            json!({ "part": "header", "line": 1, "column": 1 }),
        ),
        (
            format!("{good}.{good}.a*b"),
            "jwt.invalid_base64",
            json!({ "part": "signature" }),
        ),
        (
            format!("a.{good}."),
            "jwt.invalid_base64",
            json!({ "part": "header" }),
        ),
        (
            format!("{good}.{}.", BASE64URL_NOPAD.encode(&[0xff, 0xfe])),
            "jwt.not_utf8",
            json!({ "part": "payload" }),
        ),
        (
            format!(".{good}."),
            "jwt.invalid_json",
            json!({ "part": "header", "line": null, "column": null }),
        ),
        (
            format!("{good}.{}.", b64("{\"a\":}")),
            "jwt.invalid_json",
            json!({ "part": "payload", "line": 1, "column": 6 }),
        ),
        (
            format!("{good}.{}.", b64("[1,2]")),
            "jwt.not_object",
            json!({ "part": "payload" }),
        ),
        (
            format!("{}.{good}.", b64("\"text\"")),
            "jwt.not_object",
            json!({ "part": "header" }),
        ),
    ];
    for (text, code, details) in cases {
        let (got_code, got_details, message) = failure(&text);
        assert_eq!(got_code, code, "{text:?}: {message}");
        let details = if details.is_null() {
            None
        } else {
            Some(details)
        };
        assert_eq!(got_details, details, "{text:?}");
    }
}

#[test]
fn messages_never_repeat_the_token() {
    let secret = "c2VjcmV0LXRva2VuLXBhcnQ";
    for text in [
        format!("{secret}.{secret}"),
        format!("{secret}.{secret}.{secret}"),
        format!("{}.{secret}*.x", b64("{}")),
        format!("{}.{secret}.{secret}.{secret}*.{secret}", b64("{}")),
    ] {
        let (_, details, message) = failure(&text);
        assert!(!message.contains(secret), "{message}");
        assert!(!format!("{details:?}").contains(secret));
    }
}

#[test]
fn cancelled_before_any_work() {
    let cancel = AtomicBool::new(true);
    let services = Services::new();
    let ctx = Ctx::new(&cancel, &|_| {}, &services, &[]);
    let error = super::decode(&hs256("{}"), now(), &ctx).unwrap_err();
    assert_eq!(error.code.as_str(), "core.cancelled");
}

// ---- Proptest, 10,000 cases each (roadmap M3 exit) ----

fn config() -> ProptestConfig {
    ProptestConfig {
        cases: 10_000,
        // Don't write proptest-regressions/ into the tool folder (tool-gate).
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// JSON values a claim may hold, nested a little.
fn json_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        (-1.0e12f64..1.0e12).prop_map(Value::from),
        any::<String>().prop_map(Value::from),
    ];
    leaf.prop_recursive(2, 8, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::btree_map(any::<String>(), inner, 0..4)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

proptest! {
    #![proptest_config(config())]

    /// Any claims, in any order, come back as rows in that order with the
    /// same values, with or without Bearer, and the result always says the
    /// signature is not verified.
    #[test]
    fn claims_round_trip(
        claims in prop::collection::vec(("[a-z]{1,6}", json_value()), 0..6),
        bearer in any::<bool>(),
        signature in prop::collection::vec(any::<u8>(), 0..16),
    ) {
        let mut payload = String::from("{");
        for (i, (name, value)) in claims.iter().enumerate() {
            if i > 0 {
                payload.push(',');
            }
            payload.push_str(&serde_json::to_string(name).unwrap());
            payload.push(':');
            payload.push_str(&value.to_string());
        }
        payload.push('}');
        let signature = BASE64URL_NOPAD.encode(&signature);
        let text = format!(
            "{}{}.{}.{signature}",
            if bearer { "Bearer " } else { "" },
            b64(r#"{"alg":"HS256"}"#),
            b64(&payload),
        );
        let out = decoded(&text);
        prop_assert_eq!(payload_rows(&out).len(), claims.len());
        for (row, (name, value)) in payload_rows(&out).iter().zip(&claims) {
            prop_assert_eq!(&row.key, name);
            prop_assert_eq!(&row.value, &shown(value));
        }
        prop_assert_eq!(&find(&out.token, "Signature").value, NOT_VERIFIED);
    }

    /// Any text either decodes or fails with a `jwt.*` code, and a failure
    /// never repeats the text.
    #[test]
    fn any_text_decodes_or_fails_cleanly(text in "[A-Za-z0-9_.=+/ -]{0,60}") {
        match decode_at(&text, now()) {
            Ok(Some(out)) => {
                prop_assert_eq!(&find(&out.token, "Signature").value, NOT_VERIFIED);
            }
            Ok(None) => prop_assert!(text.trim().is_empty() || text.trim().eq_ignore_ascii_case("bearer")),
            Err(error) => {
                prop_assert!(error.code.as_str().starts_with("jwt."));
                let token: String = text.split_whitespace().collect();
                if token.len() >= 8 {
                    prop_assert!(!error.message.contains(&token));
                }
            }
        }
    }

    /// The status is "expired" exactly when exp is at or before now, and the
    /// relative time says "ago" for the past and "in" for the future.
    #[test]
    fn status_matches_exp(exp in -10_000_000_000i64..10_000_000_000, now_s in 0i64..4_000_000_000) {
        let now = Timestamp::from_second(now_s).unwrap();
        let out = decode_at(&hs256(&format!(r#"{{"exp":{exp}}}"#)), now).unwrap().unwrap();
        let status = find(&out.token, "Status");
        let note = status.note.as_deref().unwrap();
        if exp <= now_s {
            prop_assert_eq!(&status.value, "expired");
            prop_assert!(note.ends_with(" ago") || note == "exp was now", "{}", note);
        } else {
            prop_assert_eq!(&status.value, "valid");
            prop_assert!(note.starts_with("exp is in "), "{}", note);
        }
    }
}
