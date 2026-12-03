//! The port inspector's data model (docs/architecture.md §7).
//!
//! Every type is serialisable in both directions: `xtask capture-ports`
//! writes [`Facts`], and the golden and snapshot tests read it back. With the
//! `ts` feature each type derives a TypeScript binding for the ports view.

use std::fmt;
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

/// A value, or the classified reason it could not be read. The UI never
/// shows a blank: an unavailable field always names its [`Reason`].
///
/// On the wire: `{"value": …}` or `{"unavailable": "<reason>"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Field<T> {
    Value(T),
    Unavailable(Reason),
}

impl<T> Field<T> {
    /// The value, if there is one.
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Value(v) => Some(v),
            Self::Unavailable(_) => None,
        }
    }

    /// Why the value is missing, if it is.
    pub fn reason(&self) -> Option<Reason> {
        match self {
            Self::Value(_) => None,
            Self::Unavailable(r) => Some(*r),
        }
    }
}

impl<T> From<Result<T, Reason>> for Field<T> {
    fn from(r: Result<T, Reason>) -> Self {
        match r {
            Ok(v) => Self::Value(v),
            Err(reason) => Self::Unavailable(reason),
        }
    }
}

/// Why a field, a query or a signal is unavailable. The front end translates
/// each one (`tools/ports/ui/i18n/en.ts`, roadmap M4 item 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Reason {
    /// Windows: needs an elevated (administrator) process.
    NeedsElevation,
    /// Unix: needs root.
    NeedsRoot,
    /// Owned by another user, and this platform won't show it.
    OtherUser,
    /// A protected or system process (Windows PPL, SYSTEM, kernel threads).
    Protected,
    /// The process exited, or its PID now names another process.
    Exited,
    /// This platform, or this build, can't read it.
    NotSupported,
    /// The OS call failed for another reason.
    QueryFailed,
}

/// A process's identity: PID plus start time, so a reused PID is never
/// mistaken for the process that held it before. Two `ProcId`s are equal
/// only when both match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ProcId {
    pub pid: u32,
    /// Start time, in milliseconds since the Unix epoch.
    pub started_ms: i64,
}

/// Transport protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Proto {
    Tcp,
    Udp,
}

/// IP version of a socket. IPv4 and IPv6 are always queried together and
/// merged in the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Family {
    V4,
    V6,
}

/// Which sockets [`Platform::sockets`](crate::Platform::sockets) returns:
/// TCP listeners by default, bound UDP sockets as an option, IPv4 and IPv6.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SocketQuery {
    pub tcp: bool,
    pub udp: bool,
    /// Only this local port; `None` for every port.
    pub port: Option<u16>,
}

impl Default for SocketQuery {
    fn default() -> Self {
        Self {
            tcp: true,
            udp: false,
            port: None,
        }
    }
}

impl SocketQuery {
    /// Whether this query asks for `proto`.
    pub fn wants(&self, proto: Proto) -> bool {
        match proto {
            Proto::Tcp => self.tcp,
            Proto::Udp => self.udp,
        }
    }
}

/// A TCP listener or a bound UDP socket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Socket {
    pub proto: Proto,
    pub family: Family,
    #[cfg_attr(feature = "ts", ts(type = "string"))]
    pub local_addr: IpAddr,
    pub local_port: u16,
    /// The owning process's PID. On Linux a socket that can't be attributed
    /// without root keeps its uid and has `NeedsRoot` here.
    pub pid: Field<u32>,
    /// Owner uid (Unix). `NotSupported` on Windows.
    pub uid: Field<u32>,
    /// When the socket was created, in milliseconds since the Unix epoch
    /// (Windows `liCreateTimestamp`, used to spot a reused owner PID).
    /// `NotSupported` where the OS doesn't record it.
    pub created_ms: Field<i64>,
    /// Owner verification (architecture §7, Reused PIDs): `true` when the
    /// process `pid` names now started after the socket was created, so the
    /// PID was reused and the socket is held by an earlier process (or a
    /// child that inherited it). `false` once the check passed. Unavailable
    /// with the reason of whichever time couldn't be read, and `NotSupported`
    /// where the OS finds the holder itself (Linux, macOS), so the PID can't
    /// be stale. See [`pid_reused`].
    pub pid_reused: Field<bool>,
}

/// How far an owner's start time may pass a socket's creation time before
/// the PID counts as reused: the Windows clock behind both ticks every
/// 15.6 ms, and the two are read separately.
pub const PID_REUSE_SLACK_MS: i64 = 1_000;

/// Owner verification for one socket: whether the owner that started at
/// `owner_started_ms` can have created a socket at `created_ms`. An owner
/// that started more than [`PID_REUSE_SLACK_MS`] after the socket is a later
/// process that got the same PID.
pub fn pid_reused(created_ms: &Field<i64>, owner_started_ms: &Field<i64>) -> Field<bool> {
    match (created_ms, owner_started_ms) {
        (Field::Value(created), Field::Value(started)) => {
            Field::Value(*started > created.saturating_add(PID_REUSE_SLACK_MS))
        }
        (Field::Unavailable(reason), _) | (_, Field::Unavailable(reason)) => {
            Field::Unavailable(*reason)
        }
    }
}

/// A snapshot of every process the platform can see: the parent chain and
/// the kill plan are built from it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ProcessTable {
    /// When the snapshot was taken, in milliseconds since the Unix epoch.
    pub taken_ms: i64,
    pub rows: Vec<ProcessRow>,
}

impl ProcessTable {
    /// The row for `pid`, if the snapshot has one.
    pub fn get(&self, pid: u32) -> Option<&ProcessRow> {
        self.rows.iter().find(|row| row.pid == pid)
    }
}

/// One process in a [`ProcessTable`]: PID, parent, start time and image path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ProcessRow {
    pub pid: u32,
    /// `None` for a process with no parent (PID 0 or 1).
    pub ppid: Option<u32>,
    /// Start time, in milliseconds since the Unix epoch.
    pub started_ms: Field<i64>,
    /// Full path of the executable image.
    pub image: Field<String>,
}

impl ProcessRow {
    /// The verified identity, when the start time is known.
    pub fn id(&self) -> Option<ProcId> {
        self.started_ms.value().map(|&started_ms| ProcId {
            pid: self.pid,
            started_ms,
        })
    }
}

/// How much [`Platform::process`](crate::Platform::process) reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Detail {
    /// Name, executable, command line and user: what the list shows.
    Basic,
    /// `Basic` plus the working directory, for `why`.
    Why,
}

/// One process's details.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ProcessInfo {
    pub pid: u32,
    /// Start time, in milliseconds since the Unix epoch.
    pub started_ms: Field<i64>,
    /// Display name, such as `dotnet.exe`.
    pub name: Field<String>,
    /// Full path of the executable.
    pub exe: Field<String>,
    /// Arguments, the program first, as the OS reports them (not yet masked).
    pub cmdline: Field<Vec<String>>,
    /// User name, or uid where it can't be resolved.
    pub user: Field<String>,
    /// Working directory. `None` unless [`Detail::Why`] was asked for.
    pub cwd: Option<Field<String>>,
}

impl ProcessInfo {
    /// A process with every field unavailable for the same reason, such as
    /// `Exited` for a PID that's gone or `NotSupported` from a stub.
    pub fn unavailable(pid: u32, detail: Detail, reason: Reason) -> Self {
        Self {
            pid,
            started_ms: Field::Unavailable(reason),
            name: Field::Unavailable(reason),
            exe: Field::Unavailable(reason),
            cmdline: Field::Unavailable(reason),
            user: Field::Unavailable(reason),
            cwd: (detail == Detail::Why).then_some(Field::Unavailable(reason)),
        }
    }
}

/// Something the platform knows about a port beyond its sockets and
/// processes. Each OS module adds the variants its milestone needs: the
/// Windows service, PID 4 and reserved-range cases come in M5.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Finding {
    /// Linux: the process runs in this systemd unit (from its cgroup), so it
    /// is stopped with `systemctl` (`systemctl --user` for a user unit), not
    /// killed.
    SystemdUnit {
        pid: u32,
        unit: String,
        scope: UnitScope,
        /// No other process in the unit (its cgroup and those below it)
        /// started before this one: it is the process systemd started, or
        /// what a forking service left running. A process that a unit's
        /// program launched, or a daemon it left behind that the kernel gave
        /// to PID 1, doesn't head it ([ADR 0007]). `false` when the unit's
        /// processes couldn't be read, and in fixtures captured before it
        /// existed.
        ///
        /// [ADR 0007]: https://github.com/joaovitorpina/Navaja/blob/main/docs/adr/0007-unit-fix-when-holder-heads-it.md
        #[serde(default)]
        heads: bool,
    },
}

/// Which systemd manager a unit belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum UnitScope {
    /// The system manager (PID 1): `systemctl`.
    System,
    /// A user's manager (`user@<uid>.service`): `systemctl --user`.
    User,
}

/// Why a parent chain ([`crate::gather::walk`]) ended above its last
/// process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum ChainEnd {
    /// The process table doesn't list the last process.
    NotListed,
    /// The last process has no parent (PID 0 or 1, or a parent the OS
    /// doesn't report).
    NoParent,
    /// The parent has exited: the table doesn't list `ppid`, or the process
    /// it lists under that number started after its child, so the PID was
    /// reused.
    ParentGone { ppid: u32 },
    /// A start time on either side of the edge is unavailable, so the edge
    /// can't be checked.
    Unverified { ppid: u32, reason: Reason },
    /// `ppid` is already in the chain.
    Loop { ppid: u32 },
}

/// Everything known about one port at one moment. `gather()` collects it,
/// and `explain()` and `render` read nothing else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Facts {
    pub port: u16,
    pub proto: Proto,
    /// When gathering finished, in milliseconds since the Unix epoch;
    /// uptimes are measured to it.
    pub now_ms: i64,
    /// The sockets on `port` and `proto`, both IP versions.
    pub sockets: Vec<Socket>,
    pub table: ProcessTable,
    /// Details of the socket owners and their ancestors.
    pub processes: Vec<ProcessInfo>,
    /// Filled by `gather()` from [`Platform::findings`](crate::Platform::findings),
    /// which reads the other fields and ignores this one.
    pub findings: Vec<Finding>,
}

/// One row of the port list (`pd ls`, [`crate::list::list`]): one port,
/// protocol and holding process, with its IPv4 and IPv6 sockets merged
/// (ADR 0001).
///
/// Every field is a value or the [`Reason`] it couldn't be read. A row whose
/// sockets the platform couldn't attribute carries that reason in place of a
/// PID, such as `NeedsRoot` for another user's listener on Linux.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct PortRow {
    pub proto: Proto,
    pub port: u16,
    /// Each local address the holder has a socket on for this port, once,
    /// IPv4 first (`0.0.0.0` and `::` for a process on both).
    #[cfg_attr(feature = "ts", ts(type = "Array<string>"))]
    pub addrs: Vec<IpAddr>,
    /// The holder's PID, or why it can't be named.
    pub pid: Field<u32>,
    /// The sockets' owner uid (Unix). `NotSupported` on Windows.
    pub uid: Field<u32>,
    /// The holder's start time, in milliseconds since the Unix epoch, which
    /// with `pid` makes its [`ProcId`].
    pub started_ms: Field<i64>,
    /// Display name, such as `node`.
    pub name: Field<String>,
    /// User name, or uid where it can't be resolved.
    pub user: Field<String>,
    /// Owner verification across the row's sockets (see
    /// [`Socket::pid_reused`]): `true` when any socket's PID was reused, and
    /// then `started_ms`, `name` and `user` are `Exited`, since they would
    /// describe the later process.
    pub pid_reused: Field<bool>,
    /// A TCP port that dev servers use by default
    /// ([`crate::list::DEV_PORTS`]), highlighted in the list, unless a known
    /// system service holds it ([`crate::list::NOT_DEV_SERVERS`]).
    pub dev: bool,
}

/// What [`Platform::signal`](crate::Platform::signal) sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Signal {
    /// Unix SIGTERM. Windows has no equivalent and treats it as `Kill`.
    Term,
    /// Unix SIGKILL; Windows `TerminateProcess`.
    Kill,
}

/// A signal that was delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Signalled {
    pub target: ProcId,
    pub signal: Signal,
}

/// Why a signal was not delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum KillError {
    /// No process has that identity any more: it exited, or its PID was
    /// reused. Nothing was signalled.
    Gone,
    /// The process exists but can't be signalled from here.
    Unavailable { reason: Reason },
    /// The OS refused for another reason.
    Failed { os_error: Option<i32> },
}

impl fmt::Display for KillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gone => f.write_str("the process is gone"),
            Self::Unavailable { reason } => write!(f, "cannot signal: {reason:?}"),
            Self::Failed {
                os_error: Some(code),
            } => write!(f, "signal failed (OS error {code})"),
            Self::Failed { os_error: None } => f.write_str("signal failed"),
        }
    }
}

impl std::error::Error for KillError {}

/// Why a socket or process query failed as a whole. Per-field gaps use
/// [`Field`] instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct PortsError {
    pub reason: Reason,
    /// The OS error code, when there is one.
    pub os_error: Option<i32>,
}

impl PortsError {
    pub const fn new(reason: Reason) -> Self {
        Self {
            reason,
            os_error: None,
        }
    }

    pub const fn not_supported() -> Self {
        Self::new(Reason::NotSupported)
    }
}

impl fmt::Display for PortsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.os_error {
            Some(code) => write!(f, "port query failed: {:?} (OS error {code})", self.reason),
            None => write!(f, "port query failed: {:?}", self.reason),
        }
    }
}

impl std::error::Error for PortsError {}
