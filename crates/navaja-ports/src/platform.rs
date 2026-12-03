//! The one interface each OS implements (docs/architecture.md §7).

use crate::model::{
    Detail, Facts, Finding, KillError, PortsError, ProcId, ProcessInfo, ProcessTable, Proto,
    Signal, Signalled, Socket, SocketQuery,
};

/// What the port inspector needs from the OS. `sys` picks one implementation
/// per target OS; tests use [`crate::testing::FakePlatform`].
///
/// Methods never print, prompt or open a connection. A field the platform
/// can't read is a [`Field::Unavailable`](crate::Field::Unavailable) with its
/// reason, never a blank.
pub trait Platform: Send + Sync {
    /// TCP listeners by default, bound UDP sockets as an option, IPv4 and IPv6.
    fn sockets(&self, q: &SocketQuery) -> Result<Vec<Socket>, PortsError>;

    /// PID, parent PID, start time and image path of every visible process.
    fn process_table(&self) -> Result<ProcessTable, PortsError>;

    /// Executable, command line and user; the working directory only for
    /// [`Detail::Why`].
    fn process(&self, pid: u32, detail: Detail) -> ProcessInfo;

    /// What else this OS knows about `port`, such as the systemd unit or the
    /// Windows service behind a socket.
    fn findings(&self, port: u16, proto: Proto, facts: &Facts) -> Vec<Finding>;

    /// Sends `sig` to `target`, after re-checking that `target.pid` still
    /// started at `target.started_ms`: one signal per call. A process that
    /// changed, or has exited (a zombie included), is
    /// [`KillError::Gone`] and gets nothing. On Windows both signals are
    /// `TerminateProcess`.
    fn signal(&self, target: ProcId, sig: Signal) -> Result<Signalled, KillError>;

    /// Whether `target` still runs: its PID names a process that started at
    /// its start time and hasn't exited. A zombie has exited. When the OS
    /// won't say, the answer is `true`, so a kill never reports a process
    /// as gone that might still run.
    fn running(&self, target: ProcId) -> bool;
}
