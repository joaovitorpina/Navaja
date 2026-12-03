//! `plan_kill` and `kill` (docs/architecture.md §7, "Kill").
//!
//! `plan_kill` is the dry run: the topmost socket holder and its descendants,
//! deepest first, plus refusals (the denylist, and ancestors by default).
//! `kill` builds the plan again from a fresh snapshot, refuses on any
//! mismatch (`ports.plan_stale`), and signals only the confirmed set,
//! re-checking each [`ProcId`](crate::ProcId) just before its signal.
