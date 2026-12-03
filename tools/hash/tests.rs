use std::sync::atomic::AtomicBool;

use md5::Md5;
use navaja_core::{Ctx, KeyValueRow, Services, Value, run_single, with_detached_ctx};
use proptest::prelude::*;
use serde_json::json;
use sha1::{Digest, Sha1};
use sha2::{Sha256, Sha512};

use super::{CHUNK, TOOL};

const ALGORITHMS: [&str; 4] = ["MD5", "SHA-1", "SHA-256", "SHA-512"];

/// One input and its four digests, as the system tools print them.
struct Vector {
    /// The file name the digests were recorded from.
    file: &'static str,
    /// The file's text: `text` repeated `repeat` times, in UTF-8.
    text: &'static str,
    repeat: usize,
    md5: &'static str,
    sha1: &'static str,
    sha256: &'static str,
    sha512: &'static str,
}

impl Vector {
    fn input(&self) -> String {
        self.text.repeat(self.repeat)
    }

    fn digests(&self) -> [&'static str; 4] {
        [self.md5, self.sha1, self.sha256, self.sha512]
    }
}

// Each file holds exactly the vector's bytes, written with Python:
//   open(file, "wb").write((text * repeat).encode("utf-8"))
// Recorded on Dec 3, 2026:
// - Windows (GitHub Actions windows-latest, certutil -hashfile): all four.
// - Linux (GNU coreutils 9 sha256sum, Perl shasum 6): SHA-1, SHA-256 and
//   SHA-512. shasum has no MD5 and sha256sum only SHA-256.
// The command that produced each digest is written beside it; where several
// commands printed the same digest, all are listed.
const VECTORS: &[Vector] = &[
    // adding-a-tool §5's edge cases: empty, ASCII, non-ASCII, multi-megabyte.
    Vector {
        file: "empty.txt",
        text: "",
        repeat: 1,
        // certutil -hashfile empty.txt MD5
        md5: "d41d8cd98f00b204e9800998ecf8427e",
        // certutil -hashfile empty.txt SHA1; shasum -a 1 empty.txt
        sha1: "da39a3ee5e6b4b0d3255bfef95601890afd80709",
        // certutil -hashfile empty.txt SHA256; sha256sum empty.txt; shasum -a 256 empty.txt
        sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        // certutil -hashfile empty.txt SHA512; shasum -a 512 empty.txt
        sha512: "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce\
                 47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e",
    },
    Vector {
        file: "ascii.txt",
        text: "The quick brown fox jumps over the lazy dog",
        repeat: 1,
        // certutil -hashfile ascii.txt MD5
        md5: "9e107d9d372bb6826bd81d3542a419d6",
        // certutil -hashfile ascii.txt SHA1; shasum -a 1 ascii.txt
        sha1: "2fd4e1c67a2d28fced849ee1bb76e7391b93eb12",
        // certutil -hashfile ascii.txt SHA256; sha256sum ascii.txt; shasum -a 256 ascii.txt
        sha256: "d7a8fbb307d7809469ca9abcb0082e4f8d5651e46d3cdb762d02d0bf37c9e592",
        // certutil -hashfile ascii.txt SHA512; shasum -a 512 ascii.txt
        sha512: "07e547d9586f6a73f73fbac0435ed76951218fb7d0c8d788a309d785436bbb64\
                 2e93a252a954f23912547d1e8a3b5ed6e1bfd7097821233fa0538f3db854fee6",
    },
    Vector {
        file: "non_ascii.txt",
        text: "Ação, ñandú, €5 — 日本語 🦀",
        repeat: 1,
        // certutil -hashfile non_ascii.txt MD5
        md5: "5042ffb05fb3b89d44170e11af607335",
        // certutil -hashfile non_ascii.txt SHA1; shasum -a 1 non_ascii.txt
        sha1: "33ce4f8116ae588f9668c986fbea31bcdac5c845",
        // certutil -hashfile non_ascii.txt SHA256; sha256sum non_ascii.txt; shasum -a 256 non_ascii.txt
        sha256: "a00ac90fc8f4ccb30a7c8379e86ef087d200903910c81ff6fa894065bf639188",
        // certutil -hashfile non_ascii.txt SHA512; shasum -a 512 non_ascii.txt
        sha512: "4bbc80fcd6f297c282014d943023e0de0c4a4e54610c3c5fc2f85be892322a93\
                 af85883eeccfa40f6e25e2aa1742b60e0754ff4f91184f22eeac5796952c65ef",
    },
    // Windows line endings: the editor keeps pasted CRLFs (architecture
    // §5), so the digests match the file the text came from.
    Vector {
        file: "crlf.txt",
        text: "line one\r\nline two\r\n",
        repeat: 1,
        // certutil -hashfile crlf.txt MD5
        md5: "a775daabdb44c57a65eaadeef4edfe51",
        // certutil -hashfile crlf.txt SHA1; shasum -a 1 crlf.txt
        sha1: "cef873906c12e04cbdf8b94ce13d735db03d97fe",
        // certutil -hashfile crlf.txt SHA256; sha256sum crlf.txt; shasum -a 256 crlf.txt
        sha256: "6612d9c94c2da8d2544e1188348fc7baf717ffff1bacde51929a166404a41ffc",
        // certutil -hashfile crlf.txt SHA512; shasum -a 512 crlf.txt
        sha512: "b0a51ea9eafc9877c04b15298786b4cf38fdb807c5734a2842e86ab2d04f07a7\
                 655e769957cfa911fc8dcb2085fc61dca7640b31ec1dd27abc48d793bcf8f2d9",
    },
    // 4,400,000 bytes: four full 1 MiB chunks and part of a fifth.
    Vector {
        file: "big.txt",
        text: "The quick brown fox jumps over the lazy dog\n",
        repeat: 100_000,
        // certutil -hashfile big.txt MD5
        md5: "d1db61c2af1c198239fddb9cdfae762c",
        // certutil -hashfile big.txt SHA1; shasum -a 1 big.txt
        sha1: "17a102e71e332210502bb81177dfad5aa0ec0a86",
        // certutil -hashfile big.txt SHA256; sha256sum big.txt; shasum -a 256 big.txt
        sha256: "36c70abb0f1bc5df5673713f3e480359350bf2fe57337e94b4bcedf34c5df4b6",
        // certutil -hashfile big.txt SHA512; shasum -a 512 big.txt
        sha512: "562b8176ab95e7c7d60f175d958a4c9144722a9b65a36c077de1fa5d1b2e0129\
                 79cf9239709beb4ba4b1b0b9003d8a03b6fdb77c0e7352f81211edcdebca13ce",
    },
];

fn hash(text: &str) -> Value {
    run_single(TOOL, "hash", json!({ "input": text })).unwrap()
}

fn rows(text: &str) -> Vec<KeyValueRow> {
    serde_json::from_value(hash(text)["digests"].clone()).unwrap()
}

/// The digests from each crate in one call, with no chunking.
fn one_shot(bytes: &[u8]) -> [String; 4] {
    [
        hex(&Md5::digest(bytes)),
        hex(&Sha1::digest(bytes)),
        hex(&Sha256::digest(bytes)),
        hex(&Sha512::digest(bytes)),
    ]
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn matches_the_recorded_system_tool_output() {
    for vector in VECTORS {
        let input = vector.input();
        let rows = rows(&input);
        let names: Vec<&str> = rows.iter().map(|row| row.key.as_str()).collect();
        assert_eq!(names, ALGORITHMS, "{}", vector.file);
        for (row, expected) in rows.iter().zip(vector.digests()) {
            assert_eq!(row.value, expected, "{} {}", vector.file, row.key);
        }
    }
}

#[test]
fn the_big_vector_spans_several_chunks() {
    let big = VECTORS.iter().find(|v| v.file == "big.txt").unwrap();
    assert_eq!(big.input().len(), 4_400_000);
    assert!(big.input().len() > 4 * CHUNK);
}

#[test]
fn rows_are_lower_case_hex_and_never_secret() {
    for row in rows("Navaja") {
        let len = match row.key.as_str() {
            "MD5" => 32,
            "SHA-1" => 40,
            "SHA-256" => 64,
            "SHA-512" => 128,
            other => panic!("unexpected row {other}"),
        };
        assert_eq!(row.value.len(), len, "{}", row.key);
        assert!(
            row.value
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "{}",
            row.key
        );
        assert!(!row.secret);
        assert_eq!(row.note, None);
    }
}

#[test]
fn line_endings_change_the_digests() {
    // The bytes are hashed as given: CRLF and LF text differ.
    assert_ne!(hash("a\r\nb"), hash("a\nb"));
    assert_ne!(hash("a\n"), hash("a"));
}

#[test]
fn refuses_unknown_keys() {
    let error = run_single(TOOL, "hash", json!({ "input": "a", "algorithm": "md5" })).unwrap_err();
    assert_eq!(error.code.as_str(), "core.invalid_input");
}

#[test]
fn cancelled_before_any_work() {
    let cancel = AtomicBool::new(true);
    let services = Services::new();
    let ctx = Ctx::new(&cancel, &|_| {}, &services, &[]);
    let error = super::digests(&vec![b'a'; 3 * CHUNK], &ctx).unwrap_err();
    assert_eq!(error.code.as_str(), "core.cancelled");
}

// ---- Proptest, 10,000 cases (roadmap M3 exit) ----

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

    /// Hashing in chunks of any size equals hashing at once, for each
    /// algorithm, and the tool returns those digests in order.
    #[test]
    fn chunks_hash_the_same_as_one_call(text in any::<String>(), chunk_len in 1usize..64) {
        let expected = one_shot(text.as_bytes());
        let chunked = with_detached_ctx(|ctx| {
            super::digests_in_chunks(text.as_bytes(), chunk_len, ctx).unwrap()
        });
        let tool = rows(&text);
        for (index, name) in ALGORITHMS.iter().enumerate() {
            prop_assert_eq!(&chunked[index].key, name);
            prop_assert_eq!(&chunked[index].value, &expected[index]);
            prop_assert_eq!(&tool[index].value, &expected[index]);
        }
    }
}

// TEMPORARY, removed before merge: records certutil's output on the Windows
// CI runner. It always fails, so the log shows what certutil printed.
#[cfg(windows)]
#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "temporary: records certutil output"
)]
fn temporary_record_certutil() {
    let dir = std::env::temp_dir().join("navaja-hash-vectors");
    std::fs::create_dir_all(&dir).unwrap();
    let mut log = String::new();
    let mut mismatches = 0;
    for vector in VECTORS {
        let path = dir.join(vector.file);
        std::fs::write(&path, vector.input().as_bytes()).unwrap();
        for (algorithm, expected) in ["MD5", "SHA1", "SHA256", "SHA512"]
            .into_iter()
            .zip(vector.digests())
        {
            let out = std::process::Command::new("certutil")
                .arg("-hashfile")
                .arg(&path)
                .arg(algorithm)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
            let printed = stdout.lines().nth(1).unwrap_or("").trim().to_owned();
            let same = printed == expected;
            if !same {
                mismatches += 1;
            }
            log.push_str(&format!(
                "== certutil -hashfile {} {algorithm} (same: {same})\n{stdout}\n",
                vector.file
            ));
        }
    }
    panic!("CERTUTIL_RECORD mismatches={mismatches}\n{log}");
}
