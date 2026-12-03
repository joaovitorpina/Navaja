//! PEB version fixtures (`tests/fixtures/windows/peb-*.json`): the memory
//! the PEB layout code read from a 64-bit and a WOW64 process on one
//! Windows build, with the values it got, so the layout is tested against
//! each build without that build (roadmap §3, "locale and version
//! fixtures").
//!
//! A fixture is written by `capture_peb_fixture` (ignored; steps in
//! `tests/fixtures/windows/README.md`) and replayed here on every Windows
//! run. Arguments after the program are redacted: each UTF-16 unit that
//! isn't a space, tab, quote or backslash becomes `x`, so lengths and the
//! layout stay as read.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::peb::{self, Memory, Param, Peb};

/// The directory the fixtures are in.
pub(super) fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/windows")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn unhex(s: &str) -> Vec<u8> {
    s.as_bytes()
        .chunks(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).expect("ascii"), 16).expect("hex"))
        .collect()
}

fn address(v: &Value) -> u64 {
    let s = v.as_str().expect("an address string");
    u64::from_str_radix(s.trim_start_matches("0x"), 16).expect("a hex address")
}

/// A process's memory as a fixture recorded it: the reads the layout code
/// made, each at its address.
pub(super) struct Replay(Vec<(u64, Vec<u8>)>);

impl Memory for Replay {
    fn read(&self, addr: u64, len: usize) -> Result<Vec<u8>, u32> {
        self.0
            .iter()
            .find_map(|(at, bytes)| {
                let from = usize::try_from(addr.checked_sub(*at)?).ok()?;
                bytes.get(from..from.checked_add(len)?).map(<[u8]>::to_vec)
            })
            // ERROR_PARTIAL_COPY: the layout asked for memory it didn't read
            // when the fixture was taken.
            .ok_or(299)
    }
}

/// One target in a fixture.
pub(super) struct Target {
    pub label: String,
    pub peb: Peb,
    pub memory: Replay,
    pub command_line: String,
    pub current_directory: String,
}

/// Every target of the fixture at `path`, with the OS it was taken on.
pub(super) fn load(path: &Path) -> (String, Vec<Target>) {
    let text = std::fs::read_to_string(path).expect("read fixture");
    let v: Value = serde_json::from_str(&text).expect("fixture JSON");
    let os = v["os"].as_str().expect("os").to_owned();
    let targets = v["targets"]
        .as_array()
        .expect("targets")
        .iter()
        .map(|t| {
            let at = address(&t["pebAddress"]);
            Target {
                label: t["target"].as_str().expect("target").to_owned(),
                peb: match t["peb"].as_str() {
                    Some("native") => Peb::Native(at),
                    Some("wow64") => Peb::Wow64(at),
                    other => panic!("peb: {other:?}"),
                },
                memory: Replay(
                    t["reads"]
                        .as_array()
                        .expect("reads")
                        .iter()
                        .map(|r| {
                            (
                                address(&r["address"]),
                                unhex(r["bytes"].as_str().expect("bytes")),
                            )
                        })
                        .collect(),
                ),
                command_line: t["commandLine"].as_str().expect("commandLine").to_owned(),
                current_directory: t["currentDirectory"]
                    .as_str()
                    .expect("currentDirectory")
                    .to_owned(),
            }
        })
        .collect();
    (os, targets)
}

/// Records each read the layout code makes through `inner`.
pub(super) struct Recorder<'a, M: Memory> {
    pub inner: &'a M,
    pub reads: RefCell<Vec<(u64, Vec<u8>)>>,
}

impl<M: Memory> Memory for Recorder<'_, M> {
    fn read(&self, addr: u64, len: usize) -> Result<Vec<u8>, u32> {
        let bytes = self.inner.read(addr, len)?;
        self.reads.borrow_mut().push((addr, bytes.clone()));
        Ok(bytes)
    }
}

const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;
const QUOTE: u16 = b'"' as u16;
const BACKSLASH: u16 = b'\\' as u16;
const X: u16 = b'x' as u16;

/// `line` with every argument after the program redacted: each UTF-16 unit
/// that isn't a space, tab, quote or backslash becomes `x`. The program
/// ends where [`super::args::split`] ends it.
pub(super) fn redact_arguments(line: &[u16]) -> Vec<u16> {
    let mut quoted = false;
    let end = line
        .iter()
        .position(|&u| {
            if u == QUOTE {
                quoted = !quoted;
            }
            (u == SPACE || u == TAB) && !quoted
        })
        .unwrap_or(line.len());
    line.iter()
        .enumerate()
        .map(|(i, &u)| {
            if i < end || matches!(u, SPACE | TAB | QUOTE | BACKSLASH) {
                u
            } else {
                X
            }
        })
        .collect()
}

fn utf16le(units: &[u16]) -> Vec<u8> {
    units.iter().flat_map(|u| u.to_le_bytes()).collect()
}

/// One target's entry for a fixture: reads both strings through `mem` at
/// `at`, then redacts the command line in the reads and in the value.
pub(super) fn capture(label: &str, mem: &impl Memory, at: Peb) -> Value {
    let rec = Recorder {
        inner: mem,
        reads: RefCell::new(Vec::new()),
    };
    let line = peb::read(&rec, at, Param::CommandLine).expect("command line");
    let cwd = peb::read(&rec, at, Param::CurrentDirectory).expect("current directory");
    let units: Vec<u16> = line.encode_utf16().collect();
    let (raw, redacted) = (utf16le(&units), redact_arguments(&units));
    // Each address once: both strings read the same PEB and parameters.
    let mut reads = rec.reads.into_inner();
    let mut seen = std::collections::HashSet::new();
    reads.retain(|(a, b)| seen.insert((*a, b.clone())));
    let mut replaced = 0;
    for (_, bytes) in &mut reads {
        if *bytes == raw {
            *bytes = utf16le(&redacted);
            replaced += 1;
        }
    }
    assert_eq!(replaced, 1, "the command line's buffer, read once");
    let (kind, addr) = match at {
        Peb::Native(a) => ("native", a),
        Peb::Wow64(a) => ("wow64", a),
    };
    json!({
        "target": label,
        "peb": kind,
        "pebAddress": format!("{addr:#x}"),
        "reads": reads
            .iter()
            .map(|(a, b)| json!({ "address": format!("{a:#x}"), "bytes": hex(b) }))
            .collect::<Vec<_>>(),
        "commandLine": String::from_utf16_lossy(&redacted),
        "currentDirectory": cwd,
    })
}
