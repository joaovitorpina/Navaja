# ADR 0006: The JSON formatter counts its result, then writes it into a buffer of that size

- **Status:** Accepted
- **Date:** 2026-12-03
- **Decider:** João Vitor Pina (picked overnight on his go-ahead to take the recommended option, for his review)

## Context

Spike S3.2 asks whether `tools/json/format.rs` formats a 50 MB document in 1 s or less, with peak memory at most 3 times the input, and handles 100,000 nesting levels without overflow. Its fallback is to profile, or to lower the live limit. [spikes.md](../spikes.md) S3.2 has the method and every number.

`format.rs` wrote a formatted result into a `String` reserved at 1.5 times the input. The first run, [47008031000](https://github.com/joaovitorpina/Navaja/actions/runs/47008031000) on `9257e04`, passed on time everywhere (210 ms or less at 50 MiB) and failed on memory everywhere:

- A minified document grows by about 1.56 times when formatted, so formatting 40 MiB of it outgrew the buffer, which doubled. Counting both blocks of the `realloc`, the peak was 5.5 times the input on every OS. The same holds at any size: 1 MiB peaked at 5.5 times too.
- A deeply nested document grows quadratically: 100,000 levels (0.38 MiB) wrote 110 MiB of indentation before stopping at the 64 MiB output cap, 289 times its input.
- Pretty input (2.5 times, the unused reserve included), minify (2 times) and validate (1 time) passed.

The time had room to spare, so lowering the live limit would not have helped: memory, not speed, failed, and only in Run-sized documents.

## Options

1. **Count, then write.** A first pass runs the same tokenizer without a buffer and counts the result's bytes; the second writes into a `String` of exactly that size. Peak: the input plus the result. Format reads the input twice.
2. **A larger fixed reserve,** say 2 times the input. One pass, but it wastes memory on pretty input, still doubles on deep nesting, and only moves the threshold.
3. **Write in chunks** and join them at the end. One pass, but the join copies everything, so the peak is the input plus twice the result.

## Decision

Option 1, for format only.

- Format counts first. Invalid JSON and a result over the 64 MiB cap stop in that pass, before any buffer exists, with the same diagnostics as before.
- Minify keeps one pass: it only removes whitespace, so the input's size always suffices.
- Validate keeps one pass and no buffer.

The run of record, [47008453732](https://github.com/joaovitorpina/Navaja/actions/runs/47008453732) on `e8f000d`, passed every row: formatting peaked at 2.05 times for pretty input and 2.56 times for 40 MiB of minified input, and the 100k-level format holds only its input. Formatting takes 342 ms or less at 50 MiB on every OS.

## Consequences

- Format takes about 1.7 to 2 times as long as before (342 ms against 162 ms on Linux for 40 MiB of minified JSON). Live runs stay at 1 MiB or less, where it is 8 ms.
- The peak memory of any format run is now bounded by the input plus the result, and so by the input plus 64 MiB.
- The 64 MiB output cap is unchanged: a minified document over about 41 MiB still can't be formatted, only minified or validated.
- If the double read ever matters, a one-pass format with a growth step sized from the remaining input is the next step; it needs a new measurement against S3.2's targets.
