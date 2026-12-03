//! The port inspector's engine: what holds a port, why, and how to free it
//! (docs/architecture.md §7).
//!
//! `gather` reads the OS through a [`Platform`]; `explain`, `render` and the
//! kill plan work only on the [`Facts`] it returns. Like every crate under
//! `crates/`, this one depends only on `navaja-core`, never prints or
//! prompts, and opens no connection.
//!
//! The `ContainerEngine` trait for Docker-published ports lives in
//! `navaja-docker` and arrives with #110.

pub mod explain;
pub mod gather;
pub mod kill;
pub mod list;
mod model;
mod platform;
pub mod render;
pub mod sys;
pub mod testing;

pub use model::{
    ChainEnd, Detail, Facts, Family, Field, Finding, KillError, PID_REUSE_SLACK_MS, PortRow,
    PortsError, ProcId, ProcessInfo, ProcessRow, ProcessTable, Proto, Reason, Signal, Signalled,
    Socket, SocketQuery, UnitScope, pid_reused,
};
pub use platform::Platform;

#[cfg(test)]
mod tests;
