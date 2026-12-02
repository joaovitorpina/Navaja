# ADR 0005: Large text crosses the IPC as raw bytes, and Windows' input stays over 300 ms

- **Status:** Accepted
- **Date:** 2026-12-02
- **Decider:** João Vitor Pina

## Context

Spike S3.1 asks how long `run_tool`'s input and its response envelope take across the IPC at 20 MB. Its PASS is 300 ms or less each, the median of 7 runs, on each OS. Its fallback is a raw IPC tail: `run_tool_raw` and/or a raw output tail (roadmap M3, item 1). [spikes.md](../spikes.md) S3.1 has the method and every number.

Today `run_tool` takes its input as JSON, which the page encodes and Rust parses into a `Value`, and answers with the `RunEnvelope` as JSON bytes in an `ipc::Response`, which `decodeEnvelope` parses in the page (architecture §5).

The run of record, [46968182907](https://github.com/joaovitorpina/Navaja/actions/runs/46968182907) on `020d392`, timed both, and the fallback's two spike commands at the same sizes. Medians at 20 MB, in ms:

| | Linux (WebKitGTK) | macOS (WebKit) | Windows (WebView2) |
|---|---|---|---|
| `run_tool` input | 218 | 218 | **489** |
| `run_tool` envelope | 297 | 191 | **338** |
| Raw input (`s31_raw_in`) | 93 | 80 | **415** |
| Raw envelope (`s31_raw_out`) | 176 | 47 | 242 |

- Windows failed both directions, here and in [46963706075](https://github.com/joaovitorpina/Navaja/actions/runs/46963706075) (696 and 416 ms). Linux and macOS passed.
- Raw bytes bring Windows' envelope under 300 ms, but not its input. Rust's own part of a run is at most 22 ms at 50 MB on every OS, so the rest is the webview's: WebView2 moves a 20 MB request body at about 50 MB/s.
- That matches what Tauri's maintainers report, about 200 ms for 10 MB of binary IPC on Windows against about 5 ms on macOS, and they do not expect the system webviews to allow much better ([tauri-apps discussion 11915](https://github.com/orgs/tauri-apps/discussions/11915)).

## Options

1. **Raw bytes both ways, and accept about 0.4 s for a 20 MB input on Windows.** The roadmap's fallback, in full.
2. **Option 1, and Rust reads large pastes and files itself,** so text over 10 MB never crosses the IPC. Likely under 300 ms on Windows, but Rust would read the clipboard, a new permission and a new thing to disclose, and M3 gets more work.
3. **A raw output tail only.** The smaller change: the envelope passes on every OS, and Windows' input stays at about 0.5 s.

## Decision

Option 1.

- **`run_tool_raw`:** a large input's text goes to Rust as the raw request body, UTF-8 checked in Rust, with the same caps, id checks, log line and cancellation as `run_tool`.
- **A raw output tail:** a large text output follows the envelope's JSON as raw bytes in the same `ipc::Response`, and `decodeEnvelope` puts it back, so views see the same `RunResult`.
- Small runs keep plain `run_tool`. The size above which the raw paths are used is set in one place on each side, by the PR that adds them.
- **Accepted:** on Windows a 20 MB input still takes about 0.4 s. The editor keeps text over 10 MB out of it (S3.1's decision, #55), and such text runs only on an explicit Run, so the wait comes once per run, not per keystroke.

Issue [#187](https://github.com/joaovitorpina/Navaja/issues/187) builds it, as a `host-change` PR before TransformView (#57).

## Consequences

- One more command, granted on its own, and a second framing for `run_tool`'s answer, both in architecture §5.
- Linux and macOS gain the most: raw input is 2 to 3 times faster there, and macOS's raw envelope 4 times.
- Rust still does not read the clipboard. If the Windows wait on large inputs proves a problem in use, option 2 is the next step, and needs its own decision.
