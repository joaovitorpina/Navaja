//! Large text across the IPC as raw bytes (ADR 0005, architecture §5).
//!
//! JSON costs too much for text of many megabytes: the webview encodes it
//! and Rust parses it, and Windows' WebView2 adds its own copy (spike S3.1).
//! So a string over [`RAW_MIN_BYTES`] crosses as raw UTF-8 bytes, both ways,
//! framed the same way:
//!
//! ```text
//! request  (run_tool_raw):             [u32 LE n][head: n bytes of JSON][tail texts]
//! response (run_tool, run_tool_raw):  [0x00][u32 LE n][head: n bytes of JSON][tail texts]
//! ```
//!
//! The head lists the texts as `"tail": [[key, bytes], …]`, in the order
//! their bytes follow it. Each is a top-level string of the input object or
//! of the `ok` output object. A request's head also carries the run's ids and
//! progress channel and the rest of the input; a response's is the envelope,
//! with `""` in place of each tail text. A response with no text that large
//! stays plain JSON, which starts with `{`, never `0x00`.
//!
//! The front end's side is `app/src/lib/ipc.ts`, with the same size.

use navaja_core::{ToolError, Value};
use serde::{Deserialize, Serialize};
use serde_json::Map;

use crate::commands::RunEnvelope;

/// Strings over this many UTF-8 bytes cross the IPC raw: 1 MiB, the
/// editor's language band. Below it both paths took 35 ms or less on every
/// OS (S3.1). `RAW_MIN_BYTES` in `app/src/lib/ipc.ts` is the same size.
pub const RAW_MIN_BYTES: usize = 1 << 20;

/// `run_tool_raw`'s answer to a body it cannot read. Never echoes the body.
pub const MALFORMED: &str = "malformed run_tool_raw request";

/// The first byte of a response with a tail. A JSON envelope starts with `{`.
const TAIL_MARK: u8 = 0;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RequestHead {
    tool: String,
    action: String,
    run_id: String,
    /// The progress channel, as `Channel` serializes in the page
    /// (`__CHANNEL__:<id>`).
    progress: String,
    /// The input without its tail texts.
    input: Map<String, Value>,
    tail: Vec<(String, usize)>,
}

/// A `run_tool_raw` request, read but not yet checked: `commands::execute_raw`
/// checks the ids and the size, in `run_tool`'s order.
pub struct RawRequest {
    pub tool: String,
    pub action: String,
    pub run_id: String,
    pub progress: String,
    /// The whole input, its tails back in place. `Err` when the tails are
    /// over `max_bytes` or not UTF-8, without echoing them.
    pub input: Result<Value, ToolError>,
}

/// Reads a `run_tool_raw` body. `Err` (an IPC refusal) when the framing or
/// the head is malformed; a tail over `max_bytes` in all, or not valid UTF-8,
/// is a `core.invalid_input` in [`RawRequest::input`] instead, as `run_tool`
/// answers an input over its cap.
pub fn decode_request(body: &[u8], max_bytes: usize) -> Result<RawRequest, String> {
    let malformed = || MALFORMED.to_owned();
    let (head, mut texts) = split_head(body).ok_or_else(malformed)?;
    let head: RequestHead = serde_json::from_slice(head).map_err(|_| malformed())?;

    let mut total = 0usize;
    for (i, (key, bytes)) in head.tail.iter().enumerate() {
        total = total.checked_add(*bytes).ok_or_else(malformed)?;
        let repeated = head.tail[..i].iter().any(|(earlier, _)| earlier == key);
        if repeated || head.input.contains_key(key) {
            return Err(malformed());
        }
    }
    if total != texts.len() {
        return Err(malformed());
    }

    let input = if total > max_bytes {
        Err(ToolError::invalid_input("The input is too large."))
    } else {
        let mut input = head.input;
        let mut utf8 = true;
        for (key, bytes) in head.tail {
            let (text, rest) = texts.split_at(bytes);
            texts = rest;
            match std::str::from_utf8(text) {
                Ok(text) => {
                    input.insert(key, Value::String(text.to_owned()));
                }
                Err(_) => {
                    utf8 = false;
                    break;
                }
            }
        }
        if utf8 {
            Ok(Value::Object(input))
        } else {
            Err(ToolError::invalid_input("The input is not valid UTF-8."))
        }
    };
    Ok(RawRequest {
        tool: head.tool,
        action: head.action,
        run_id: head.run_id,
        progress: head.progress,
        input,
    })
}

/// Splits `[u32 LE n][n bytes][rest]`.
fn split_head(body: &[u8]) -> Option<(&[u8], &[u8])> {
    let (len, rest) = body.split_first_chunk::<4>()?;
    let len = usize::try_from(u32::from_le_bytes(*len)).ok()?;
    (len <= rest.len()).then(|| rest.split_at(len))
}

#[derive(Serialize)]
struct ResponseHead<'a> {
    ok: &'a Map<String, Value>,
    tail: Vec<(&'a str, usize)>,
}

/// A `RunEnvelope` as the bytes of an `ipc::Response`: plain JSON, or, when
/// the `ok` output object holds strings over [`RAW_MIN_BYTES`], the head and
/// those strings as a raw tail. Each text is moved, not copied, until the
/// final buffer.
pub fn encode_envelope(envelope: RunEnvelope) -> Result<Vec<u8>, String> {
    let mut map = match envelope {
        RunEnvelope::Ok(Value::Object(map)) => map,
        other => return serde_json::to_vec(&other).map_err(|error| error.to_string()),
    };
    let mut texts: Vec<(String, String)> = Vec::new();
    for (key, value) in &mut map {
        if let Value::String(text) = value
            && text.len() > RAW_MIN_BYTES
        {
            texts.push((key.clone(), std::mem::take(text)));
        }
    }
    if texts.is_empty() {
        return serde_json::to_vec(&RunEnvelope::Ok(Value::Object(map)))
            .map_err(|error| error.to_string());
    }
    let head = ResponseHead {
        ok: &map,
        tail: texts
            .iter()
            .map(|(key, text)| (key.as_str(), text.len()))
            .collect(),
    };
    let head = serde_json::to_vec(&head).map_err(|error| error.to_string())?;
    let len = u32::try_from(head.len()).map_err(|_| "response head too large".to_owned())?;
    let tails: usize = texts.iter().map(|(_, text)| text.len()).sum();
    let mut out = Vec::with_capacity(1 + 4 + head.len() + tails);
    out.push(TAIL_MARK);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&head);
    for (_, text) in &texts {
        out.extend_from_slice(text.as_bytes());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use navaja_core::ErrorCode;
    use serde_json::json;

    /// A request body as the page builds it (`ipc.ts`).
    fn body(head: &Value, tails: &[&[u8]]) -> Vec<u8> {
        let head = serde_json::to_vec(head).unwrap();
        let mut out = u32::try_from(head.len()).unwrap().to_le_bytes().to_vec();
        out.extend_from_slice(&head);
        for tail in tails {
            out.extend_from_slice(tail);
        }
        out
    }

    fn head(tail: Value) -> Value {
        json!({
            "tool": "uuid", "action": "generate", "runId": "run-1",
            "progress": "__CHANNEL__:7", "input": { "indent": 2 }, "tail": tail,
        })
    }

    /// Escapes and 1-, 2-, 3- and 4-byte UTF-8.
    const TEXT: &str = "{\"a\": \"b\\n\"}\r\n\té ñ € 中文 😀\0";

    #[test]
    fn reads_the_head_and_puts_each_tail_back() {
        let raw = decode_request(
            &body(
                &head(json!([["input", TEXT.len()], ["other", 3]])),
                &[TEXT.as_bytes(), b"xyz"],
            ),
            1024,
        )
        .unwrap();
        assert_eq!(
            (raw.tool.as_str(), raw.action.as_str(), raw.run_id.as_str()),
            ("uuid", "generate", "run-1")
        );
        assert_eq!(raw.progress, "__CHANNEL__:7");
        assert_eq!(
            raw.input.unwrap(),
            json!({ "indent": 2, "input": TEXT, "other": "xyz" })
        );
    }

    #[test]
    fn an_empty_tail_list_is_the_input_alone() {
        let raw = decode_request(&body(&head(json!([])), &[]), 1024).unwrap();
        assert_eq!(raw.input.unwrap(), json!({ "indent": 2 }));
    }

    #[test]
    fn malformed_framing_is_refused_without_echo() {
        let canary = "navaja-canary-raw";
        let good = head(json!([["input", canary.len()]]));
        let mut bad_heads = vec![
            // lengths that do not add up
            body(
                &head(json!([["input", canary.len() + 1]])),
                &[canary.as_bytes()],
            ),
            body(&head(json!([["input", 1]])), &[canary.as_bytes()]),
            // a key twice, or already in the input
            body(&head(json!([["input", 1], ["input", 1]])), &[b"ab"]),
            body(
                &head(json!([["indent", canary.len()]])),
                &[canary.as_bytes()],
            ),
            // a length that overflows
            body(&head(json!([["a", usize::MAX], ["b", 2]])), &[b"x"]),
        ];
        let mut unknown = good.clone();
        unknown["extra"] = json!(canary);
        bad_heads.push(body(&unknown, &[canary.as_bytes()]));
        let mut not_object = good.clone();
        not_object["input"] = json!(canary);
        bad_heads.push(body(&not_object, &[canary.as_bytes()]));
        // the head's length past the end, a short prefix, a head that is not JSON
        let mut past = body(&good, &[canary.as_bytes()]);
        past[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        bad_heads.push(past);
        bad_heads.push(vec![1, 0]);
        bad_heads.push(Vec::new());
        let mut not_json = 9u32.to_le_bytes().to_vec();
        not_json.extend_from_slice(b"{\"navaja-");
        bad_heads.push(not_json);

        for bad in bad_heads {
            let error = decode_request(&bad, 1024).err().unwrap();
            assert_eq!(error, MALFORMED);
        }
    }

    #[test]
    fn invalid_utf8_and_oversize_tails_are_invalid_input() {
        for bytes in [&b"ab\xffcd"[..], b"\xc3", b"\xed\xa0\x80"] {
            let raw = decode_request(
                &body(&head(json!([["input", bytes.len()]])), &[bytes]),
                1024,
            )
            .unwrap();
            let error = raw.input.unwrap_err();
            assert_eq!(error.code, ErrorCode::INVALID_INPUT);
            assert_eq!(error.message, "The input is not valid UTF-8.");
            assert_eq!(error.details, None);
        }
        let text = "a".repeat(11);
        let over = decode_request(
            &body(
                &head(json!([["input", 6], ["more", 5]])),
                &[text.as_bytes()],
            ),
            10,
        )
        .unwrap();
        let error = over.input.unwrap_err();
        assert_eq!(error.code, ErrorCode::INVALID_INPUT);
        assert_eq!(error.message, "The input is too large.");
        // At the cap exactly, it passes.
        let at = decode_request(
            &body(&head(json!([["input", 10]])), &[&text.as_bytes()[..10]]),
            10,
        );
        assert!(at.unwrap().input.is_ok());
    }

    /// Reads a response the way `decodeEnvelope` does.
    fn read_response(bytes: &[u8]) -> Value {
        if bytes.first() != Some(&TAIL_MARK) {
            return serde_json::from_slice(bytes).unwrap();
        }
        let (head, mut texts) = split_head(&bytes[1..]).unwrap();
        let head: Value = serde_json::from_slice(head).unwrap();
        let mut ok = head["ok"].clone();
        for entry in head["tail"].as_array().unwrap() {
            let key = entry[0].as_str().unwrap();
            let len = usize::try_from(entry[1].as_u64().unwrap()).unwrap();
            assert_eq!(ok[key], json!(""), "placeholder for {key}");
            let (text, rest) = texts.split_at(len);
            ok[key] = json!(std::str::from_utf8(text).unwrap());
            texts = rest;
        }
        assert!(texts.is_empty());
        json!({ "ok": ok })
    }

    #[test]
    fn small_envelopes_stay_plain_json() {
        let at_size = "a".repeat(RAW_MIN_BYTES);
        for envelope in [
            RunEnvelope::Ok(json!({ "text": at_size, "n": 1 })),
            RunEnvelope::Ok(json!("x".repeat(RAW_MIN_BYTES + 1))),
            RunEnvelope::Ok(json!([at_size.clone() + "a"])),
            RunEnvelope::Err(ToolError::cancelled()),
        ] {
            let expected = serde_json::to_vec(&envelope).unwrap();
            assert_eq!(encode_envelope(envelope).unwrap(), expected);
        }
    }

    #[test]
    fn large_outputs_follow_the_head_as_a_raw_tail() {
        let big = TEXT.repeat(RAW_MIN_BYTES / TEXT.len() + 1);
        assert!(big.len() > RAW_MIN_BYTES);
        let other = "é".repeat(RAW_MIN_BYTES);
        let value = json!({ "text": big, "small": "s", "n": null, "other": other });
        let bytes = encode_envelope(RunEnvelope::Ok(value.clone())).unwrap();
        assert_eq!(bytes[0], TAIL_MARK);
        assert_eq!(read_response(&bytes), json!({ "ok": value }));
        // The head is small: the texts are not in it.
        let (head, _) = split_head(&bytes[1..]).unwrap();
        assert!(head.len() < 200, "{}", head.len());
    }
}
