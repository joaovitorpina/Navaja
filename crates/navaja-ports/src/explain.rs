//! `explain()`: turns [`Facts`] into the answer to "what holds this port and
//! why": the holder, its uptime, working directory, parent chain (an edge
//! counts only if the child started at or after the parent), command, any
//! systemd unit, and the suggested fix. Pure: it reads nothing but its
//! argument, calls no [`Platform`](crate::Platform) method and reads no
//! clock, since uptimes are measured to [`Facts::now_ms`]
//! (docs/architecture.md §7, "From facts to text").
//!
//! Arguments that look like secrets are masked here, before the explanation
//! reaches the view or [`crate::render`]: see [`mask`] for the rule.

pub mod mask;

use serde::{Deserialize, Serialize};

use crate::gather::walk;
use crate::kill::{SupervisorKind, supervisor_kind};
use crate::model::{
    ChainEnd, Facts, Field, Finding, ProcessInfo, Proto, Reason, Socket, UnitScope,
};

/// The answer to `why` for one port and protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Explanation {
    pub port: u16,
    pub proto: Proto,
    /// The process the answer is about: the first socket holder, in socket
    /// order, that no other holder launched (the topmost holder, which the
    /// kill takes as R). `None` when nothing holds the port.
    pub holder: Option<Holder>,
    /// The port's other holders, in socket order: a forking server's
    /// workers, or another process on the other IP version. Sockets that
    /// can't be attributed come once per reason and uid.
    pub also_held_by: Vec<Holder>,
    pub fix: Fix,
}

/// One process holding the port, or a socket whose process can't be named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Holder {
    /// The PID, or why the socket can't be attributed to one.
    pub pid: Field<u32>,
    /// The sockets' owner uid (Unix). `NotSupported` on Windows.
    pub uid: Field<u32>,
    /// `true` when the PID was reused (Windows owner verification): the
    /// socket is held by an earlier process, or a child that inherited it,
    /// and every field below is `Exited`, since it would describe the later
    /// process.
    pub pid_reused: bool,
    /// Display name, such as `dotnet.exe`; the image's file name when the
    /// platform gave no name.
    pub name: Field<String>,
    pub user: Field<String>,
    /// Start time, in milliseconds since the Unix epoch.
    pub started_ms: Field<i64>,
    /// Milliseconds from the start to [`Facts::now_ms`], never negative.
    pub uptime_ms: Field<i64>,
    pub cwd: Field<String>,
    /// The command line, the program first, with secrets masked
    /// ([`mask::args`]).
    pub command: Field<Vec<String>>,
    /// Who launched it.
    pub launched_by: Field<Chain>,
    /// The systemd unit it runs in (Linux), its own or its nearest
    /// ancestor's.
    pub unit: Option<Unit>,
}

/// The parent chain, oldest first and ending with the holder: BRIEF.md's
/// `Code.exe > pwsh.exe > dotnet.exe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Chain {
    pub links: Vec<ChainLink>,
    /// Why the chain stops above its first link.
    pub end: ChainEnd,
}

/// One process in a [`Chain`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct ChainLink {
    pub pid: u32,
    pub name: Field<String>,
}

/// A systemd unit (from [`Finding::SystemdUnit`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Unit {
    pub name: String,
    pub scope: UnitScope,
}

/// The suggested way to free the port. It is only a suggestion: the kill
/// plan (#87) decides what may be signalled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Fix {
    /// Nothing holds the port.
    Nothing,
    /// Kill the holder's tree (`pd kill <port>`).
    Kill,
    /// Kill it with more rights than Navaja has: `reason` is `NeedsRoot` or
    /// `NeedsElevation`.
    KillElevated { reason: Reason },
    /// Stop the systemd unit instead, which would otherwise start it again.
    StopUnit { unit: Unit },
    /// pm2's daemon holds the socket (cluster mode): stop the app with
    /// `pm2 stop <app>`, since killing the daemon stops every app it runs.
    StopPm2App,
    /// Navaja can't suggest one: the kernel or a protected process holds it,
    /// or the PID was reused (`Exited`).
    Unavailable { reason: Reason },
}

/// PIDs whose process is never suggested for a kill: the idle process and
/// init or launchd (0 and 1), and Windows' System process (4).
const SYSTEM_PIDS: [u32; 3] = [0, 1, 4];

/// Explains `facts`. Reads nothing but its argument.
pub fn explain(facts: &Facts) -> Explanation {
    let mut attributed: Vec<u32> = Vec::new();
    let mut unattributed: Vec<(Reason, Field<u32>)> = Vec::new();
    for socket in &facts.sockets {
        match &socket.pid {
            Field::Value(pid) => {
                if !attributed.contains(pid) {
                    attributed.push(*pid);
                }
            }
            Field::Unavailable(reason) => {
                let key = (*reason, socket.uid.clone());
                if !unattributed.contains(&key) {
                    unattributed.push(key);
                }
            }
        }
    }

    // The first holder that no other holder launched.
    let top = attributed.iter().position(|&pid| {
        walk(&facts.table, pid)
            .0
            .iter()
            .skip(1)
            .all(|ancestor| !attributed.contains(ancestor))
    });

    let mut holders: Vec<Holder> = attributed
        .iter()
        .map(|&pid| attributed_holder(facts, pid))
        .collect();
    if let Some(i) = top {
        let first = holders.remove(i);
        holders.insert(0, first);
    }
    holders.extend(
        unattributed
            .into_iter()
            .map(|(reason, uid)| unattributed_holder(reason, uid)),
    );

    let mut holders = holders.into_iter();
    let holder = holders.next();
    let fix = holder
        .as_ref()
        .map_or(Fix::Nothing, |holder| fix_for(facts, holder));
    Explanation {
        port: facts.port,
        proto: facts.proto,
        holder,
        also_held_by: holders.collect(),
        fix,
    }
}

fn attributed_holder(facts: &Facts, pid: u32) -> Holder {
    let sockets: Vec<&Socket> = facts
        .sockets
        .iter()
        .filter(|s| s.pid.value() == Some(&pid))
        .collect();
    // The first uid a socket knows, else the first socket's reason.
    let uid = sockets
        .iter()
        .find(|s| s.uid.value().is_some())
        .or_else(|| sockets.first())
        .map_or(Field::Unavailable(Reason::QueryFailed), |s| s.uid.clone());
    if sockets.iter().any(|s| s.pid_reused == Field::Value(true)) {
        let gone = Reason::Exited;
        return Holder {
            pid: Field::Value(pid),
            uid,
            pid_reused: true,
            name: Field::Unavailable(gone),
            user: Field::Unavailable(gone),
            started_ms: Field::Unavailable(gone),
            uptime_ms: Field::Unavailable(gone),
            cwd: Field::Unavailable(gone),
            command: Field::Unavailable(gone),
            launched_by: Field::Unavailable(gone),
            unit: None,
        };
    }

    let info = facts.processes.iter().find(|p| p.pid == pid);
    let field = |get: fn(&ProcessInfo) -> &Field<String>| {
        info.map_or(Field::Unavailable(Reason::Exited), |i| get(i).clone())
    };
    // The details' start time, or the table's when the details lack one.
    let started_ms = match info.map(|i| &i.started_ms) {
        Some(Field::Value(v)) => Field::Value(*v),
        Some(Field::Unavailable(reason)) => match started_from_table(facts, pid) {
            Field::Value(v) => Field::Value(v),
            Field::Unavailable(_) => Field::Unavailable(*reason),
        },
        None => started_from_table(facts, pid),
    };
    let uptime_ms = match &started_ms {
        Field::Value(started) => Field::Value(facts.now_ms.saturating_sub(*started).max(0)),
        Field::Unavailable(reason) => Field::Unavailable(*reason),
    };
    let cwd = info.map_or(Field::Unavailable(Reason::Exited), |i| {
        i.cwd
            .clone()
            .unwrap_or(Field::Unavailable(Reason::NotSupported))
    });
    let command = info.map_or(Field::Unavailable(Reason::Exited), |i| match &i.cmdline {
        Field::Value(args) => Field::Value(mask::args(args)),
        Field::Unavailable(reason) => Field::Unavailable(*reason),
    });

    let (pids, end) = walk(&facts.table, pid);
    let links = pids
        .iter()
        .rev()
        .map(|&p| ChainLink {
            pid: p,
            name: name_of(facts, p),
        })
        .collect();
    let unit = pids.iter().find_map(|&p| {
        facts.findings.iter().find_map(|f| match f {
            Finding::SystemdUnit {
                pid: unit_pid,
                unit,
                scope,
                ..
            } if *unit_pid == p => Some(Unit {
                name: unit.clone(),
                scope: *scope,
            }),
            Finding::SystemdUnit { .. } => None,
        })
    });

    Holder {
        pid: Field::Value(pid),
        uid,
        pid_reused: false,
        name: name_of(facts, pid),
        user: field(|i| &i.user),
        started_ms,
        uptime_ms,
        cwd,
        command,
        launched_by: Field::Value(Chain { links, end }),
        unit,
    }
}

fn unattributed_holder(reason: Reason, uid: Field<u32>) -> Holder {
    Holder {
        pid: Field::Unavailable(reason),
        uid,
        pid_reused: false,
        name: Field::Unavailable(reason),
        user: Field::Unavailable(reason),
        started_ms: Field::Unavailable(reason),
        uptime_ms: Field::Unavailable(reason),
        cwd: Field::Unavailable(reason),
        command: Field::Unavailable(reason),
        launched_by: Field::Unavailable(reason),
        unit: None,
    }
}

fn fix_for(facts: &Facts, holder: &Holder) -> Fix {
    if holder.pid_reused {
        return Fix::Unavailable {
            reason: Reason::Exited,
        };
    }
    match holder.pid {
        Field::Unavailable(reason @ (Reason::NeedsRoot | Reason::NeedsElevation)) => {
            Fix::KillElevated { reason }
        }
        Field::Unavailable(reason) => Fix::Unavailable { reason },
        Field::Value(pid) if SYSTEM_PIDS.contains(&pid) => Fix::Unavailable {
            reason: Reason::Protected,
        },
        Field::Value(pid) if is_pm2_daemon(facts, pid) => Fix::StopPm2App,
        Field::Value(pid) => match &holder.unit {
            Some(unit) if heads_unit(facts, pid, unit) => Fix::StopUnit { unit: unit.clone() },
            _ => Fix::Kill,
        },
    }
}

/// Whether `pid` is pm2's daemon, by its command line (spike S4.3a). It
/// runs every pm2 app, so it gets [`Fix::StopPm2App`] even when it heads a
/// unit (`pm2 startup`): stopping the unit stops every app too.
fn is_pm2_daemon(facts: &Facts, pid: u32) -> bool {
    let Some(info) = facts.processes.iter().find(|p| p.pid == pid) else {
        return false;
    };
    let image = facts.table.get(pid).and_then(|r| r.image.value());
    supervisor_kind(info, image.map(String::as_str)) == Some(SupervisorKind::Pm2)
}

/// The unit a process runs in, from its [`Finding::SystemdUnit`], and
/// whether the platform found that it heads it.
fn unit_of(facts: &Facts, pid: u32) -> Option<(&str, UnitScope, bool)> {
    facts.findings.iter().find_map(|f| match f {
        Finding::SystemdUnit {
            pid: unit_pid,
            unit,
            scope,
            heads,
        } if *unit_pid == pid => Some((unit.as_str(), *scope, *heads)),
        Finding::SystemdUnit { .. } => None,
    })
}

/// Whether `pid` heads `unit`, so the unit is the fix: no other process in
/// the unit started before it (the platform's `heads`), and its parent
/// (along [`walk`]) doesn't run in the unit, or the chain ends at it. It is
/// then the process the unit started, which systemd starts again. A holder
/// deeper in a unit, such as a server a terminal or a CI runner's agent
/// started, or a daemon such a process left behind, is killed instead:
/// stopping the unit would stop everything else in it (spike S4.3a,
/// ADR 0007).
fn heads_unit(facts: &Facts, pid: u32, unit: &Unit) -> bool {
    let same = |p: u32| {
        unit_of(facts, p).is_some_and(|(name, scope, _)| name == unit.name && scope == unit.scope)
    };
    let Some((_, _, heads)) = unit_of(facts, pid).filter(|_| same(pid)) else {
        return false;
    };
    let (chain, _) = walk(&facts.table, pid);
    heads && chain.get(1).is_none_or(|&parent| !same(parent))
}

/// The process's name, or its image's file name from the table.
pub(crate) fn name_of(facts: &Facts, pid: u32) -> Field<String> {
    let from_info = facts
        .processes
        .iter()
        .find(|p| p.pid == pid)
        .map(|p| p.name.clone());
    if let Some(Field::Value(name)) = &from_info {
        return Field::Value(name.clone());
    }
    let from_image = facts
        .table
        .get(pid)
        .and_then(|row| row.image.value())
        .map(|image| file_name(image).to_owned())
        .filter(|name| !name.is_empty());
    match (from_image, from_info) {
        (Some(name), _) => Field::Value(name),
        (None, Some(info_name)) => info_name,
        (None, None) => Field::Unavailable(Reason::Exited),
    }
}

fn started_from_table(facts: &Facts, pid: u32) -> Field<i64> {
    facts
        .table
        .get(pid)
        .map_or(Field::Unavailable(Reason::Exited), |row| {
            row.started_ms.clone()
        })
}

/// The last component of a Unix or Windows path.
pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests;
