//! Raw OS calls for this platform. The workspace denies `unsafe_code`; this
//! module is the one place in the OS module that may use it
//! (docs/architecture.md §2). Keep each `unsafe` block small, with a
//! `// SAFETY:` comment, and expose only safe functions.
#![allow(
    unsafe_code,
    reason = "FFI module: the only place this OS module may call the OS unsafely"
)]
