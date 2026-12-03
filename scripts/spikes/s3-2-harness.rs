//! S3.2 (#62), JSON at scale: times `format::process` in each mode on about
//! 50 MiB of mixed JSON and on a document nested 100,000 levels deep, and
//! counts the heap it uses. `scripts/spikes/s3-2.sh` copies this file to
//! `tools/json/s3_2.rs` and adds `#[cfg(test)] mod s3_2;` to the tool's
//! `mod.rs` at run time; nothing commits either. Run it in release mode:
//! `cargo test --release -p navaja-tools --lib json::s3_2 -- --nocapture`.
//!
//! - **Time:** one warm-up run, then `RUNS` runs; the median is recorded, with
//!   the fastest and the slowest.
//! - **Memory:** a counting global allocator. A run's peak is the input's
//!   bytes plus the most the run itself had allocated at any moment above
//!   what was live before it (its output, the parser's stack, warnings). A
//!   `realloc` counts the old and the new block together, as if it moved.
//!   The documents are built before the runs and are not counted, except the
//!   one being processed.
//! - **Output:** a table on stdout, and one tab-separated line per row in
//!   the file named by `S3_2_OUT`, if set.

#![allow(unsafe_code, clippy::print_stdout)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use navaja_core::with_detached_ctx;

use super::format::{self, Style};

const MIB: usize = 1024 * 1024;
/// The mixed document's size: 50 MiB of UTF-8, as S3.1 counted sizes.
const TARGET: usize = 50 * MIB;
/// A minified document whose formatted result (about 1.56 times its size)
/// stays under the tool's 64 MiB output cap, so format writes all of it.
const FITS: usize = 40 * MIB;
const DEPTH: usize = 100_000;
const RUNS: usize = 7;

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(size: usize) {
    let now = LIVE.fetch_add(size, Relaxed) + size;
    PEAK.fetch_max(now, Relaxed);
}

// SAFETY: every call goes straight to `System` with the caller's arguments;
// the counters only observe sizes.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            grew(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            grew(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // Worst case: the block moves, and both are live during the copy.
        PEAK.fetch_max(LIVE.load(Relaxed) + new_size, Relaxed);
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        if !new.is_null() {
            LIVE.fetch_add(new_size, Relaxed);
            LIVE.fetch_sub(layout.size(), Relaxed);
        }
        new
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// A small deterministic generator, so every OS formats the same bytes.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const WORDS: &[&str] = &[
    "alpha",
    "beta",
    "gamma",
    "delta",
    "navaja",
    "café",
    "Zaragoza",
    "naïve",
    "日本語",
    "emoji 😀",
    "tab\\there",
    "quote \\\"q\\\"",
    "back\\\\slash",
    "line\\nbreak",
    "\\u00e9t\\u00e9",
    "\\ud83d\\ude00",
    "path\\/to\\/file",
];

fn word(rng: &mut Lcg) -> &'static str {
    WORDS[rng.below(WORDS.len() as u64) as usize]
}

fn number(rng: &mut Lcg, out: &mut String) {
    match rng.below(6) {
        0 => write!(out, "{}", rng.below(1_000)),
        1 => write!(out, "-{}", rng.below(1_000_000_000)),
        2 => write!(out, "{}.{:03}", rng.below(100_000), rng.below(1_000)),
        3 => write!(out, "{}.{}e-{}", rng.below(10), rng.below(100_000), rng.below(30)),
        4 => write!(out, "123456789012345678901234567890{}", rng.below(10)),
        _ => write!(out, "{}E+{}", 1 + rng.below(9), rng.below(300)),
    }
    .unwrap();
}

/// The two shapes of mixed JSON: `Pretty` (two spaces, one member per line) and
/// `Minified` (no whitespace).
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Pretty,
    Minified,
}

/// About `target` bytes of mixed JSON, the shape most pastes have: an array
/// of records with strings (escapes and non-ASCII included), numbers of every
/// form, literals, a nested object and small arrays.
fn mixed(target: usize, layout: Shape) -> String {
    let pretty = layout == Shape::Pretty;
    let nl = |out: &mut String, depth: usize| {
        if pretty {
            out.push('\n');
            for _ in 0..depth {
                out.push_str("  ");
            }
        }
    };
    let colon = if pretty { ": " } else { ":" };
    let mut rng = Lcg(0x5332);
    let mut out = String::with_capacity(target + 4096);
    out.push('[');
    let mut id = 0u64;
    while out.len() < target {
        if id > 0 {
            out.push(',');
        }
        nl(&mut out, 1);
        out.push('{');
        let flag = if rng.below(2) == 0 { "true" } else { "false" };
        let (first, second) = (word(&mut rng), word(&mut rng));
        let fields = [
            format!("\"id\"{colon}{id}"),
            format!("\"name\"{colon}\"{first} {second} {id}\""),
            format!("\"active\"{colon}{flag}"),
        ];
        for field in fields {
            nl(&mut out, 2);
            out.push_str(&field);
            out.push(',');
        }
        nl(&mut out, 2);
        write!(out, "\"score\"{colon}").unwrap();
        number(&mut rng, &mut out);
        out.push(',');
        nl(&mut out, 2);
        write!(out, "\"tags\"{colon}[").unwrap();
        for i in 0..rng.below(5) {
            if i > 0 {
                out.push_str(if pretty { ", " } else { "," });
            }
            write!(out, "\"{}\"", word(&mut rng)).unwrap();
        }
        out.push_str("],");
        nl(&mut out, 2);
        write!(out, "\"detail\"{colon}{{").unwrap();
        nl(&mut out, 3);
        write!(out, "\"note\"{colon}\"").unwrap();
        for i in 0..1 + rng.below(4) {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(word(&mut rng));
        }
        out.push_str("\",");
        nl(&mut out, 3);
        write!(out, "\"values\"{colon}[").unwrap();
        for i in 0..1 + rng.below(4) {
            if i > 0 {
                out.push(',');
            }
            nl(&mut out, 4);
            number(&mut rng, &mut out);
        }
        nl(&mut out, 3);
        out.push_str("],");
        nl(&mut out, 3);
        write!(out, "\"missing\"{colon}null,").unwrap();
        nl(&mut out, 3);
        write!(out, "\"empty\"{colon}{{}}").unwrap();
        nl(&mut out, 2);
        out.push('}');
        nl(&mut out, 1);
        out.push('}');
        id += 1;
    }
    nl(&mut out, 0);
    out.push(']');
    if pretty {
        out.push('\n');
    }
    out
}

/// `{"a":[{"a":[ … 0 … ]}]}`, `depth` containers deep, objects and arrays
/// taking turns.
fn nested(depth: usize) -> String {
    let mut out = String::with_capacity(depth * 7);
    for level in 0..depth {
        out.push_str(if level % 2 == 0 { "{\"a\":" } else { "[" });
    }
    out.push('0');
    for level in (0..depth).rev() {
        out.push(if level % 2 == 0 { '}' } else { ']' });
    }
    out
}

struct Row {
    doc: &'static str,
    mode: &'static str,
    input: usize,
    median_ms: f64,
    min_ms: f64,
    max_ms: f64,
    peak: usize,
    output: Option<usize>,
    result: String,
}

fn measure(doc: &'static str, text: &str, mode: &'static str, style: Style) -> Row {
    let mut times = Vec::with_capacity(RUNS);
    let mut peak = 0;
    let mut output = None;
    let mut result = String::new();
    for run in 0..=RUNS {
        let before = LIVE.load(Relaxed);
        PEAK.store(before, Relaxed);
        let start = Instant::now();
        let outcome = with_detached_ctx(|ctx| format::process(text, style, ctx))
            .expect("nothing cancels the run");
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        let own = PEAK.load(Relaxed) - before;
        output = outcome.output.as_ref().map(String::len);
        result = match outcome.diagnostics.iter().find(|d| d.severity == navaja_core::Severity::Error) {
            Some(error) => error.code.to_string(),
            None => format!("ok, {} warnings", outcome.diagnostics.len()),
        };
        drop(outcome);
        if run > 0 {
            times.push(elapsed);
            peak = peak.max(text.len() + own);
        }
    }
    times.sort_by(f64::total_cmp);
    Row {
        doc,
        mode,
        input: text.len(),
        median_ms: times[RUNS / 2],
        min_ms: times[0],
        max_ms: times[RUNS - 1],
        peak,
        output,
        result,
    }
}

#[test]
fn s3_2() {
    assert!(
        !cfg!(debug_assertions),
        "S3.2 runs in release mode: cargo test --release"
    );
    let pretty = mixed(TARGET, Shape::Pretty);
    let minified = mixed(TARGET, Shape::Minified);
    let fits = mixed(FITS, Shape::Minified);
    let live = mixed(MIB, Shape::Minified);
    let deep = nested(DEPTH);

    let docs: [(&'static str, &str); 5] = [
        ("mixed-pretty-50", &pretty),
        ("mixed-min-50", &minified),
        ("mixed-min-40", &fits),
        ("mixed-min-1", &live),
        ("nested-100k", &deep),
    ];
    let modes = [
        ("format", Style::Pretty("  ")),
        ("minify", Style::Minify),
        ("validate", Style::Validate),
    ];
    let cases = docs
        .iter()
        .flat_map(|&(doc, text)| modes.iter().map(move |&(mode, style)| (doc, text, mode, style)));
    let rows: Vec<Row> = cases
        .into_iter()
        .map(|(doc, text, mode, style)| measure(doc, text, mode, style))
        .collect();

    let os = std::env::consts::OS;
    let mut tsv = String::new();
    println!(
        "| OS | Document | Mode | Input MiB | Median ms | Min-max ms | Peak MiB | Peak / input | \
         Output MiB | Result | Verdict |"
    );
    println!("|---|---|---|---|---|---|---|---|---|---|---|");
    for row in &rows {
        let mib = |n: usize| n as f64 / MIB as f64;
        let output = row.output.map_or("-".to_owned(), |n| format!("{:.2}", mib(n)));
        let multiple = row.peak as f64 / row.input as f64;
        // The PASS line in docs/spikes.md: time and memory for the three
        // large documents; the nested one passes by finishing at all.
        let verdict = match row.doc {
            "mixed-pretty-50" | "mixed-min-50" | "mixed-min-40" => {
                if row.median_ms <= 1000.0 && multiple <= 3.0 {
                    "PASS"
                } else {
                    "FAIL"
                }
            }
            "nested-100k" => "PASS",
            _ => "-",
        };
        println!(
            "| {os} | {} | {} | {:.2} | {:.0} | {:.0}-{:.0} | {:.1} | {:.2} | {output} | {} | {verdict} |",
            row.doc,
            row.mode,
            mib(row.input),
            row.median_ms,
            row.min_ms,
            row.max_ms,
            mib(row.peak),
            multiple,
            row.result,
        );
        writeln!(
            tsv,
            "{os}\t{}\t{}\t{}\t{:.1}\t{:.1}\t{:.1}\t{}\t{}\t{}\t{verdict}",
            row.doc,
            row.mode,
            row.input,
            row.median_ms,
            row.min_ms,
            row.max_ms,
            row.peak,
            row.output.map_or("-".to_owned(), |n| n.to_string()),
            row.result,
        )
        .unwrap();
    }
    if let Some(path) = std::env::var_os("S3_2_OUT") {
        std::fs::write(path, tsv).expect("S3_2_OUT is writable");
    }
}
