//! JWT decoder: shows a signed token's header and payload, and reads `exp`,
//! `nbf` and `iat` as epoch, UTC and relative time, with a status. It never
//! checks the signature, and every result says so (architecture §8).
//!
//! An encrypted token (a five-part compact JWE) shows its protected header
//! only. Its other four parts are checked to be Base64url, so a cut paste is
//! caught, but nothing from them is shown, and nothing is decrypted.
//!
//! Decoding is lenient, as a pasting tool should be: a `Bearer` prefix and
//! whitespace anywhere are ignored, and each part may use either Base64
//! alphabet, with or without padding.

use std::borrow::Cow;
use std::fmt::Write as _;
use std::sync::LazyLock;

use data_encoding::{BASE64_NOPAD, DecodeKind, Encoding};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, Unit};
use navaja_core::{
    ActionMeta, Category, Ctx, ErrorCode, InputSpec, KeyValueRow, OutputKind, OutputSpec,
    SPEC_VERSION, Tool, ToolError, ToolId, ToolMeta, TransformSpec, UiSpec, Value, typed,
};
use serde::de::{self, Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::json;
use serde_json::value::RawValue;

pub(crate) const TOOL: JwtTool = JwtTool;

pub(crate) struct JwtTool;

const WRONG_PART_COUNT: ErrorCode = ErrorCode::from_static("jwt.wrong_part_count");
const INVALID_BASE64: ErrorCode = ErrorCode::from_static("jwt.invalid_base64");
const NOT_UTF8: ErrorCode = ErrorCode::from_static("jwt.not_utf8");
const INVALID_JSON: ErrorCode = ErrorCode::from_static("jwt.invalid_json");
const NOT_OBJECT: ErrorCode = ErrorCode::from_static("jwt.not_object");

/// The label every result carries: Navaja decodes, it never verifies.
pub(crate) const NOT_VERIFIED: &str = "signature not verified";

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    input: String,
}

/// Decodes either Base64 alphabet, even mixed: `+` and `/` read as `-` and
/// `_`. Padding is stripped before this runs, and the unused low bits of the
/// last character are not checked.
static DECODER: LazyLock<Encoding> = LazyLock::new(|| {
    let mut spec = BASE64_NOPAD.specification();
    spec.translate.from.push_str("-_");
    spec.translate.to.push_str("+/");
    spec.check_trailing_bits = false;
    spec.encoding().expect("a valid Base64 specification")
});

impl Tool for JwtTool {
    fn meta(&self) -> ToolMeta {
        ToolMeta {
            spec_version: SPEC_VERSION,
            id: ToolId::from_static("jwt"),
            name: "JWT decoder".into(),
            description: "Shows a JSON Web Token's header, claims and expiry, or an encrypted \
                          token's header. The signature is not verified."
                .into(),
            category: Category::ENCODERS,
            keywords: [
                "json web token",
                "bearer",
                "token",
                "claims",
                "exp",
                "jws",
                "jwe",
                "encrypted",
                "decode",
            ]
            .map(String::from)
            .to_vec(),
            icon: include_str!("icon.svg").into(),
            capabilities: vec![],
            actions: vec![ActionMeta::new("decode", "Decode")],
            tray: false,
            ui: UiSpec::Transform(TransformSpec {
                modes: vec!["decode".into()],
                input: InputSpec {
                    lang: None,
                    placeholder: Some("Paste a JWT, with or without Bearer".into()),
                },
                options: vec![],
                outputs: vec![
                    OutputSpec {
                        key: "token".into(),
                        label: "Token".into(),
                        format: OutputKind::KeyValue,
                    },
                    OutputSpec {
                        key: "header".into(),
                        label: "Header".into(),
                        format: OutputKind::KeyValue,
                    },
                    OutputSpec {
                        key: "payload".into(),
                        label: "Payload".into(),
                        format: OutputKind::KeyValue,
                    },
                ],
                live: true,
            }),
        }
    }

    fn invoke(&self, _action: &str, input: Value, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
        let input: Input = typed(input)?;
        ctx.check()?;
        // The clock is read once, here, so everything else takes "now".
        match decode(&input.input, Timestamp::now(), ctx)? {
            // A JWE's payload is null, so it shows as empty.
            Some(decoded) => Ok(json!({
                "token": decoded.token,
                "header": decoded.header,
                "payload": decoded.payload,
            })),
            None => Ok(json!({ "token": null, "header": null, "payload": null })),
        }
    }
}

/// The three outputs of a decoded token.
#[derive(Debug)]
pub(crate) struct Decoded {
    pub(crate) token: Vec<KeyValueRow>,
    pub(crate) header: Vec<KeyValueRow>,
    /// `None` for a JWE, whose payload is encrypted and never shown.
    pub(crate) payload: Option<Vec<KeyValueRow>>,
}

#[derive(Debug, Clone, Copy)]
enum Part {
    Header,
    Payload,
    Signature,
    // A JWE's other four parts (RFC 7516 §7.1).
    EncryptedKey,
    Iv,
    Ciphertext,
    Tag,
}

impl Part {
    fn name(self) -> &'static str {
        match self {
            Part::Header => "header",
            Part::Payload => "payload",
            Part::Signature => "signature",
            Part::EncryptedKey => "encrypted key",
            Part::Iv => "initialization vector",
            Part::Ciphertext => "ciphertext",
            Part::Tag => "authentication tag",
        }
    }
}

/// Decodes `text` as of `now`. Blank input, or `Bearer` alone, gives `None`.
pub(crate) fn decode(
    text: &str,
    now: Timestamp,
    ctx: &Ctx<'_>,
) -> Result<Option<Decoded>, ToolError> {
    let token = without_whitespace(strip_bearer(text));
    ctx.check()?;
    if token.is_empty() {
        return Ok(None);
    }

    // Counted before splitting, so text full of dots allocates nothing.
    match token.bytes().filter(|&b| b == b'.').count() + 1 {
        3 => {}
        5 => return decode_jwe(&token, ctx).map(Some),
        found => {
            return Err(ToolError::new(
                WRONG_PART_COUNT,
                format!(
                    "A JWT has three parts separated by dots, or five if it is encrypted, but \
                     this has {found}. Check that the whole token was pasted."
                ),
            )
            .with_details(json!({ "expected": 3, "found": found })));
        }
    }

    let mut parts = token.split('.');
    let mut next = || parts.next().expect("three parts were counted");
    let header = claims(next(), Part::Header)?;
    ctx.check()?;
    let payload = claims(next(), Part::Payload)?;
    ctx.check()?;
    let signature = base64(next(), Part::Signature)?;
    ctx.check()?;

    let alg = last(&header, "alg").and_then(as_string);
    let token = vec![
        status_row(&payload, now),
        signature_row(alg.as_deref(), signature.is_empty()),
    ];
    let header = header
        .iter()
        .map(|(name, value)| claim_row(&header, name, value, header_note(name, value)))
        .collect();
    let payload = payload
        .iter()
        .map(|(name, value)| claim_row(&payload, name, value, time_note(name, value, now)))
        .collect();
    Ok(Some(Decoded {
        token,
        header,
        payload: Some(payload),
    }))
}

/// A five-part compact JWE: its protected header, and nothing from the
/// encrypted key, IV, ciphertext or tag, which are only checked to be
/// Base64url. The encrypted key is empty when `alg` is `dir`.
fn decode_jwe(token: &str, ctx: &Ctx<'_>) -> Result<Decoded, ToolError> {
    let mut parts = token.split('.');
    let header = claims(parts.next().expect("five parts were counted"), Part::Header)?;
    ctx.check()?;
    for which in [Part::EncryptedKey, Part::Iv, Part::Ciphertext, Part::Tag] {
        is_base64(parts.next().expect("five parts were counted"), which)?;
        ctx.check()?;
    }

    let token = vec![
        row(
            "Type",
            "encrypted (JWE)".into(),
            Some("Only the header is shown: the payload was not decrypted".into()),
        ),
        row(
            "Status",
            Status::Unknown.label().into(),
            Some("The claims are encrypted, so exp and nbf can't be read".into()),
        ),
        row(
            "Signature",
            NOT_VERIFIED.into(),
            Some(
                "An encrypted token carries no signature, and Navaja never decrypts it or \
                 checks its authentication tag"
                    .into(),
            ),
        ),
    ];
    let header = header
        .iter()
        .map(|(name, value)| claim_row(&header, name, value, jwe_header_note(name, value)))
        .collect();
    Ok(Decoded {
        token,
        header,
        payload: None,
    })
}

/// Trims the text and drops a leading `Bearer` (any case) and the whitespace
/// after it, as an `Authorization` header's value has.
fn strip_bearer(text: &str) -> &str {
    let text = text.trim_ascii();
    match text.get(..6) {
        Some(word) if word.eq_ignore_ascii_case("bearer") => {
            let rest = &text[6..];
            if rest.is_empty() || rest.starts_with(|c: char| c.is_ascii_whitespace()) {
                rest.trim_ascii_start()
            } else {
                text
            }
        }
        _ => text,
    }
}

/// The token without ASCII whitespace, so a token wrapped over lines decodes.
fn without_whitespace(text: &str) -> Cow<'_, str> {
    if text.bytes().any(|b| b.is_ascii_whitespace()) {
        Cow::Owned(text.split_ascii_whitespace().collect())
    } else {
        Cow::Borrowed(text)
    }
}

fn base64(part: &str, which: Part) -> Result<Vec<u8>, ToolError> {
    let symbols = part.trim_end_matches('=').as_bytes();
    DECODER
        .decode(symbols)
        .map_err(|error| not_base64(error.kind, which))
}

/// Checks a part is Base64url without keeping its bytes: the decoded part
/// goes into one reused buffer, so a large ciphertext is never held whole.
fn is_base64(part: &str, which: Part) -> Result<(), ToolError> {
    // A multiple of 4 symbols, so every chunk but the last decodes whole.
    const CHUNK: usize = 64 * 1024;
    let symbols = part.trim_end_matches('=').as_bytes();
    let mut buffer = vec![0; DECODER.decode_len(CHUNK.min(symbols.len())).unwrap_or(0)];
    for chunk in symbols.chunks(CHUNK) {
        let len = DECODER
            .decode_len(chunk.len())
            .map_err(|error| not_base64(error.kind, which))?;
        DECODER
            .decode_mut(chunk, &mut buffer[..len])
            .map_err(|partial| not_base64(partial.error.kind, which))?;
    }
    Ok(())
}

fn not_base64(kind: DecodeKind, which: Part) -> ToolError {
    let reason = match kind {
        DecodeKind::Length => "its length is not one Base64 can have",
        _ => "it holds a character Base64 doesn't use",
    };
    let name = which.name();
    ToolError::new(
        INVALID_BASE64,
        format!("The {name} is not Base64url: {reason}."),
    )
    .with_details(json!({ "part": name }))
}

/// A part's JSON object, as `(name, value)` pairs in the token's order,
/// repeated names included. Each value is kept as the JSON text the token
/// holds, so numbers show exactly as written.
fn claims(part: &str, which: Part) -> Result<Pairs, ToolError> {
    let name = which.name();
    let bytes = base64(part, which)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        ToolError::new(
            NOT_UTF8,
            format!("The {name} does not decode to UTF-8 text."),
        )
        .with_details(json!({ "part": name }))
    })?;
    if text.trim_ascii().is_empty() {
        return Err(
            ToolError::new(INVALID_JSON, format!("The {name} is empty."))
                .with_details(json!({ "part": name, "line": null, "column": null })),
        );
    }
    match serde_json::from_str::<Object>(text) {
        Ok(Object(Some(pairs))) => Ok(pairs),
        Ok(Object(None)) => Err(ToolError::new(
            NOT_OBJECT,
            format!("The {name} is JSON, but not an object."),
        )
        .with_details(json!({ "part": name }))),
        // The message names a place in the decoded JSON, never its text.
        Err(error) => {
            let (line, column) = (error.line(), error.column());
            Err(ToolError::new(
                INVALID_JSON,
                format!(
                    "The {name} is not valid JSON: the decoded text has an error at line \
                     {line}, column {column}."
                ),
            )
            .with_details(json!({ "part": name, "line": line, "column": column })))
        }
    }
}

type Pairs = Vec<(String, Box<RawValue>)>;

/// A JSON object kept in order with repeated names, or `None` for any other
/// JSON value. `serde_json::Map` would sort the names and drop repeats.
struct Object(Option<Pairs>);

impl<'de> Deserialize<'de> for Object {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ObjectVisitor)
    }
}

struct ObjectVisitor;

impl<'de> Visitor<'de> for ObjectVisitor {
    type Value = Object;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Object, A::Error> {
        let mut pairs = Vec::new();
        while let Some(pair) = map.next_entry::<String, Box<RawValue>>()? {
            pairs.push(pair);
        }
        Ok(Object(Some(pairs)))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Object, A::Error> {
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Object(None))
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Object, E> {
        Ok(Object(None))
    }

    fn visit_i64<E: de::Error>(self, _: i64) -> Result<Object, E> {
        Ok(Object(None))
    }

    fn visit_u64<E: de::Error>(self, _: u64) -> Result<Object, E> {
        Ok(Object(None))
    }

    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Object, E> {
        Ok(Object(None))
    }

    fn visit_str<E: de::Error>(self, _: &str) -> Result<Object, E> {
        Ok(Object(None))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Object, E> {
        Ok(Object(None))
    }
}

/// The last value of a claim, which is the one most libraries use.
fn last<'a>(pairs: &'a [(String, Box<RawValue>)], name: &str) -> Option<&'a RawValue> {
    pairs
        .iter()
        .rev()
        .find(|(n, _)| n == name)
        .map(|(_, v)| &**v)
}

/// The text of a JSON string, or `None` for any other JSON value.
fn as_string(raw: &RawValue) -> Option<String> {
    raw.get()
        .starts_with('"')
        .then(|| serde_json::from_str(raw.get()).ok())
        .flatten()
}

fn row(key: &str, value: String, note: Option<String>) -> KeyValueRow {
    KeyValueRow {
        key: key.into(),
        value,
        secret: false,
        note,
    }
}

/// One header or payload row. A string shows its text, anything else the
/// JSON the token holds. A repeated name says so in its note.
fn claim_row(
    pairs: &[(String, Box<RawValue>)],
    name: &str,
    value: &RawValue,
    note: Option<String>,
) -> KeyValueRow {
    let shown = as_string(value).unwrap_or_else(|| value.get().to_owned());
    let repeated = pairs.iter().filter(|(n, _)| n == name).count() > 1;
    let note = match (note, repeated) {
        (note, false) => note,
        (None, true) => Some(REPEATED.into()),
        (Some(note), true) => Some(format!("{note}. {REPEATED}")),
    };
    row(name, shown, note)
}

const REPEATED: &str = "This name appears more than once; most libraries use the last";

fn header_note(name: &str, value: &RawValue) -> Option<String> {
    if name != "alg" {
        return None;
    }
    let algorithm = match as_string(value)?.as_str() {
        "HS256" => "HMAC with SHA-256",
        "HS384" => "HMAC with SHA-384",
        "HS512" => "HMAC with SHA-512",
        "RS256" => "RSA PKCS#1 v1.5 with SHA-256",
        "RS384" => "RSA PKCS#1 v1.5 with SHA-384",
        "RS512" => "RSA PKCS#1 v1.5 with SHA-512",
        "PS256" => "RSA-PSS with SHA-256",
        "PS384" => "RSA-PSS with SHA-384",
        "PS512" => "RSA-PSS with SHA-512",
        "ES256" => "ECDSA P-256 with SHA-256",
        "ES384" => "ECDSA P-384 with SHA-384",
        "ES512" => "ECDSA P-521 with SHA-512",
        "ES256K" => "ECDSA secp256k1 with SHA-256",
        "EdDSA" => "EdDSA (Ed25519 or Ed448)",
        "Ed25519" => "EdDSA with Ed25519",
        "Ed448" => "EdDSA with Ed448",
        "none" => "No signature (an unsecured JWT)",
        _ => return None,
    };
    Some(algorithm.into())
}

/// The note for a JWE header's `alg` (how the content key is managed), `enc`
/// (how the content is encrypted) and `zip`, from RFC 7518 §4.1 and §5.1.
fn jwe_header_note(name: &str, value: &RawValue) -> Option<String> {
    let value = as_string(value)?;
    let note = match (name, value.as_str()) {
        ("alg", "RSA1_5") => "Key encrypted with RSAES PKCS#1 v1.5",
        ("alg", "RSA-OAEP") => "Key encrypted with RSAES OAEP (SHA-1)",
        ("alg", "RSA-OAEP-256") => "Key encrypted with RSAES OAEP (SHA-256)",
        ("alg", "RSA-OAEP-384") => "Key encrypted with RSAES OAEP (SHA-384)",
        ("alg", "RSA-OAEP-512") => "Key encrypted with RSAES OAEP (SHA-512)",
        ("alg", "A128KW") => "Key wrapped with AES-128 Key Wrap",
        ("alg", "A192KW") => "Key wrapped with AES-192 Key Wrap",
        ("alg", "A256KW") => "Key wrapped with AES-256 Key Wrap",
        ("alg", "dir") => "A shared key used directly, with no encrypted key",
        ("alg", "ECDH-ES") => "Key agreed with ECDH-ES, used directly",
        ("alg", "ECDH-ES+A128KW") => "Key agreed with ECDH-ES, wrapped with AES-128 Key Wrap",
        ("alg", "ECDH-ES+A192KW") => "Key agreed with ECDH-ES, wrapped with AES-192 Key Wrap",
        ("alg", "ECDH-ES+A256KW") => "Key agreed with ECDH-ES, wrapped with AES-256 Key Wrap",
        ("alg", "A128GCMKW") => "Key wrapped with AES-128 GCM",
        ("alg", "A192GCMKW") => "Key wrapped with AES-192 GCM",
        ("alg", "A256GCMKW") => "Key wrapped with AES-256 GCM",
        ("alg", "PBES2-HS256+A128KW") => {
            "Key from a password (PBES2, HMAC SHA-256, AES-128 Key Wrap)"
        }
        ("alg", "PBES2-HS384+A192KW") => {
            "Key from a password (PBES2, HMAC SHA-384, AES-192 Key Wrap)"
        }
        ("alg", "PBES2-HS512+A256KW") => {
            "Key from a password (PBES2, HMAC SHA-512, AES-256 Key Wrap)"
        }
        ("enc", "A128CBC-HS256") => "Content encrypted with AES-128 CBC and HMAC SHA-256",
        ("enc", "A192CBC-HS384") => "Content encrypted with AES-192 CBC and HMAC SHA-384",
        ("enc", "A256CBC-HS512") => "Content encrypted with AES-256 CBC and HMAC SHA-512",
        ("enc", "A128GCM") => "Content encrypted with AES-128 GCM",
        ("enc", "A192GCM") => "Content encrypted with AES-192 GCM",
        ("enc", "A256GCM") => "Content encrypted with AES-256 GCM",
        ("zip", "DEF") => "Compressed with DEFLATE before encryption",
        _ => return None,
    };
    Some(note.into())
}

/// The note for `exp`, `nbf` and `iat`: the UTC time and how long ago or
/// ahead it is.
fn time_note(name: &str, value: &RawValue, now: Timestamp) -> Option<String> {
    if !matches!(name, "exp" | "nbf" | "iat") {
        return None;
    }
    Some(match read_time(value.get()) {
        Time::At(time) => match relative(time, now) {
            Some(relative) => format!("{}, {relative}", utc(time)),
            None => utc(time),
        },
        Time::AfterMax => "After the year 9999, too far ahead to show as a date".into(),
        Time::BeforeMin => "Before the year -9999, too far back to show as a date".into(),
        Time::NotNumber => NOT_A_TIME.into(),
    })
}

const NOT_A_TIME: &str = "Not a number of seconds, so not read as a time";

/// A NumericDate claim: seconds since 1970-01-01 UTC, maybe fractional.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Time {
    At(Timestamp),
    /// Past the last instant Jiff can show (the end of 9999).
    AfterMax,
    /// Before the first instant Jiff can show (the start of -9999).
    BeforeMin,
    NotNumber,
}

/// Reads a claim's JSON text as a NumericDate. A plain decimal is read
/// exactly, to the nanosecond; exponent notation goes through `f64`.
pub(crate) fn read_time(json: &str) -> Time {
    let json = json.trim_ascii();
    let is_number = json
        .bytes()
        .next()
        .is_some_and(|b| b == b'-' || b.is_ascii_digit());
    if !is_number {
        return Time::NotNumber;
    }
    let negative = json.starts_with('-');
    let at = if let Ok(whole) = json.parse::<i64>() {
        Timestamp::from_second(whole).ok()
    } else if let Some((whole, fraction)) = json
        .split_once('.')
        .filter(|(_, f)| f.bytes().all(|b| b.is_ascii_digit()))
    {
        let digits: String = fraction
            .chars()
            .chain("000000000".chars())
            .take(9)
            .collect();
        let nanos: i32 = digits.parse().unwrap_or(0);
        match whole.parse::<i64>() {
            Ok(seconds) => {
                let nanos = if negative { -nanos } else { nanos };
                Timestamp::new(seconds, nanos).ok()
            }
            Err(_) => None,
        }
    } else {
        json.parse::<f64>()
            .ok()
            .and_then(|seconds| SignedDuration::try_from_secs_f64(seconds).ok())
            .and_then(|duration| Timestamp::from_duration(duration).ok())
    };
    match at {
        Some(time) => Time::At(time),
        None if negative => Time::BeforeMin,
        None => Time::AfterMax,
    }
}

/// `2026-12-03 02:27:27 UTC`, with any fraction of a second after the seconds.
pub(crate) fn utc(time: Timestamp) -> String {
    let civil = time.to_zoned_datetime(TimeZone::UTC).datetime();
    let mut out = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        civil.year(),
        civil.month(),
        civil.day(),
        civil.hour(),
        civil.minute(),
        civil.second(),
    );
    let nanos = civil.subsec_nanosecond();
    if nanos != 0 {
        let digits = format!("{nanos:09}");
        let _ = write!(out, ".{}", digits.trim_end_matches('0'));
    }
    out.push_str(" UTC");
    out
}

/// `3 hours 12 minutes ago`, `in 2 days`, or `now`: the two largest calendar
/// units between `time` and `now`, in UTC, rounded down to whole seconds.
pub(crate) fn relative(time: Timestamp, now: Timestamp) -> Option<String> {
    let (earlier, later) = if time <= now {
        (time, now)
    } else {
        (now, time)
    };
    let earlier = earlier.to_zoned_datetime(TimeZone::UTC);
    let later = later.to_zoned_datetime(TimeZone::UTC);
    let span = earlier.until((Unit::Year, &later)).ok()?;
    let units = [
        (i64::from(span.get_years()), "year"),
        (i64::from(span.get_months()), "month"),
        (
            i64::from(span.get_weeks()) * 7 + i64::from(span.get_days()),
            "day",
        ),
        (i64::from(span.get_hours()), "hour"),
        (span.get_minutes(), "minute"),
        (span.get_seconds(), "second"),
    ];
    let words: Vec<String> = units
        .iter()
        .filter(|(count, _)| *count != 0)
        .take(2)
        .map(|&(count, unit)| {
            let count = count.abs();
            if count == 1 {
                format!("1 {unit}")
            } else {
                format!("{count} {unit}s")
            }
        })
        .collect();
    if words.is_empty() {
        return Some("now".into());
    }
    let amount = words.join(" ");
    Some(if time <= now {
        format!("{amount} ago")
    } else {
        format!("in {amount}")
    })
}

/// Whether the token is valid now, by `exp` and `nbf` only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Expired,
    NotYetValid,
    Valid,
    Unknown,
}

impl Status {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Status::Expired => "expired",
            Status::NotYetValid => "not yet valid",
            Status::Valid => "valid",
            Status::Unknown => "unknown",
        }
    }
}

fn is_past(time: Time, now: Timestamp) -> Option<bool> {
    match time {
        Time::At(time) => Some(time <= now),
        Time::BeforeMin => Some(true),
        Time::AfterMax => Some(false),
        Time::NotNumber => None,
    }
}

/// RFC 7519 with no leeway: expired from the instant `exp` names, and not yet
/// valid before the instant `nbf` names. Expired wins when both hold.
pub(crate) fn status(exp: Option<Time>, nbf: Option<Time>, now: Timestamp) -> Status {
    let expired = exp.map(|t| is_past(t, now));
    let started = nbf.map(|t| is_past(t, now));
    match (expired, started) {
        (Some(Some(true)), _) => Status::Expired,
        (_, Some(Some(false))) => Status::NotYetValid,
        (Some(None), _) | (_, Some(None)) => Status::Unknown,
        _ => Status::Valid,
    }
}

fn status_row(payload: &[(String, Box<RawValue>)], now: Timestamp) -> KeyValueRow {
    let exp = last(payload, "exp").map(|raw| read_time(raw.get()));
    let nbf = last(payload, "nbf").map(|raw| read_time(raw.get()));
    let status = status(exp, nbf, now);
    let when = |time: Option<Time>| match time {
        Some(Time::At(time)) => relative(time, now),
        _ => None,
    };
    let note = match status {
        Status::Expired => match when(exp) {
            Some(ago) => format!("exp was {ago}"),
            None => "exp is before the year -9999".into(),
        },
        Status::NotYetValid => match when(nbf) {
            Some(ahead) => format!("nbf is {ahead}"),
            None => "nbf is after the year 9999".into(),
        },
        Status::Valid => match exp {
            None => "No exp claim, so it does not expire".into(),
            Some(Time::AfterMax) => "exp is after the year 9999".into(),
            Some(time) => match when(Some(time)) {
                Some(ahead) => format!("exp is {ahead}"),
                None => "exp is later".into(),
            },
        },
        Status::Unknown => {
            let unreadable = if exp == Some(Time::NotNumber) {
                "exp"
            } else {
                "nbf"
            };
            format!("{unreadable} is not a number of seconds")
        }
    };
    row("Status", status.label().into(), Some(note))
}

fn signature_row(alg: Option<&str>, empty: bool) -> KeyValueRow {
    let note = if empty || alg == Some("none") {
        "The token carries no signature"
    } else {
        "Decoded only: Navaja never checks the signature"
    };
    row("Signature", NOT_VERIFIED.into(), Some(note.into()))
}

#[cfg(test)]
mod tests;
