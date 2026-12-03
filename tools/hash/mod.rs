//! Hash: the MD5, SHA-1, SHA-256 and SHA-512 digests of the input's UTF-8
//! bytes at once, in lower-case hex (architecture §8). The bytes are exactly
//! the editor's, so pasted Windows text keeps its CRLFs and matches
//! `certutil -hashfile` on the file it came from.

use data_encoding::HEXLOWER;
use md5::Md5;
use navaja_core::{
    ActionMeta, Category, Ctx, InputSpec, KeyValueRow, OutputKind, OutputSpec, SPEC_VERSION, Tool,
    ToolError, ToolId, ToolMeta, TransformSpec, UiSpec, Value, typed,
};
use serde::Deserialize;
use serde_json::json;
use sha1::{Digest, Sha1};
use sha2::{Sha256, Sha512};

pub(crate) const TOOL: HashTool = HashTool;

pub(crate) struct HashTool;

/// Input bytes fed to the four hashers between two `ctx.check()` calls.
const CHUNK: usize = 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    input: String,
}

impl Tool for HashTool {
    fn meta(&self) -> ToolMeta {
        ToolMeta {
            spec_version: SPEC_VERSION,
            id: ToolId::from_static("hash"),
            name: "Hash".into(),
            description: "Shows the MD5, SHA-1, SHA-256 and SHA-512 digests of text, in hex."
                .into(),
            category: Category::GENERATORS,
            keywords: [
                "md5", "sha1", "sha-1", "sha256", "sha-256", "sha512", "sha-512", "checksum",
                "digest",
            ]
            .map(String::from)
            .to_vec(),
            icon: include_str!("icon.svg").into(),
            capabilities: vec![],
            actions: vec![ActionMeta::new("hash", "Hash")],
            tray: false,
            ui: UiSpec::Transform(TransformSpec {
                modes: vec!["hash".into()],
                input: InputSpec {
                    lang: None,
                    placeholder: Some("Paste text to hash".into()),
                },
                options: vec![],
                outputs: vec![OutputSpec {
                    key: "digests".into(),
                    label: "Digests".into(),
                    format: OutputKind::KeyValue,
                }],
                live: true,
            }),
        }
    }

    fn invoke(&self, _action: &str, input: Value, ctx: &Ctx<'_>) -> Result<Value, ToolError> {
        let input: Input = typed(input)?;
        ctx.check()?;
        let digests = digests(input.input.as_bytes(), ctx)?;
        Ok(json!({ "digests": digests }))
    }
}

/// One row per algorithm, from the shortest digest to the longest.
fn digests(bytes: &[u8], ctx: &Ctx<'_>) -> Result<Vec<KeyValueRow>, ToolError> {
    digests_in_chunks(bytes, CHUNK, ctx)
}

/// [`digests`] with the chunk size as a parameter, so tests can cut a small
/// input into many chunks.
fn digests_in_chunks(
    bytes: &[u8],
    chunk_len: usize,
    ctx: &Ctx<'_>,
) -> Result<Vec<KeyValueRow>, ToolError> {
    let mut md5 = Md5::new();
    let mut sha1 = Sha1::new();
    let mut sha256 = Sha256::new();
    let mut sha512 = Sha512::new();
    for chunk in bytes.chunks(chunk_len) {
        ctx.check()?;
        md5.update(chunk);
        sha1.update(chunk);
        sha256.update(chunk);
        sha512.update(chunk);
    }
    Ok(vec![
        row("MD5", &md5.finalize()),
        row("SHA-1", &sha1.finalize()),
        row("SHA-256", &sha256.finalize()),
        row("SHA-512", &sha512.finalize()),
    ])
}

fn row(name: &str, digest: &[u8]) -> KeyValueRow {
    KeyValueRow {
        key: name.into(),
        value: HEXLOWER.encode(digest),
        secret: false,
        note: None,
    }
}

#[cfg(test)]
mod tests;
