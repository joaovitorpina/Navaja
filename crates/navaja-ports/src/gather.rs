//! `gather()`: collects one port's [`Facts`](crate::Facts) from a
//! [`Platform`](crate::Platform): its sockets, the process table, the owners
//! and their ancestors with [`Detail::Why`](crate::Detail::Why), and the
//! platform's findings. It is the only step that reads the OS, so everything
//! after it is pure and tested from hand-written facts (roadmap M4 item 5).
//!
//! The parent chain counts an edge only when the child started at or after
//! the parent (architecture §7, Kill rule 1), so a stale parent PID ends it:
//! see [`chain`].

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::{ChainEnd, Detail, Facts, Field, PortsError, ProcessTable, Proto, SocketQuery};
use crate::platform::Platform;

/// Everything known about `port` on `proto`, IPv4 and IPv6 together.
///
/// Reads the sockets on that port, then the process table, then the details
/// of each holder ([`Detail::Why`], with the working directory) and of each
/// holder's ancestors along [`chain`] ([`Detail::Basic`]: the chain shows
/// their names, never their working directory). Holders come first in
/// [`Facts::processes`], in the order their sockets came, then the ancestors
/// nearest first; each process once. Last come the platform's findings,
/// which read the facts gathered so far.
///
/// A socket the platform couldn't attribute keeps its reason in
/// [`Socket::pid`](crate::Socket::pid) and adds no process. A port with no
/// socket still gets the table and the findings, which explain why a bind
/// can fail with no listener (M5).
///
/// # Errors
///
/// Whatever [`Platform::sockets`] or [`Platform::process_table`] returns.
pub fn gather<P: Platform + ?Sized>(
    platform: &P,
    port: u16,
    proto: Proto,
) -> Result<Facts, PortsError> {
    gather_at(platform, port, proto, now_ms)
}

/// [`gather`] with the clock passed in, so tests fix [`Facts::now_ms`].
pub(crate) fn gather_at<P: Platform + ?Sized>(
    platform: &P,
    port: u16,
    proto: Proto,
    now: impl FnOnce() -> i64,
) -> Result<Facts, PortsError> {
    let query = SocketQuery {
        tcp: proto == Proto::Tcp,
        udp: proto == Proto::Udp,
        port: Some(port),
    };
    let mut sockets = platform.sockets(&query)?;
    // The query already asks for this; a platform that returns more must not
    // mix another port's holders into the answer.
    sockets.retain(|s| s.proto == proto && s.local_port == port);
    let table = platform.process_table()?;

    let mut seen = HashSet::new();
    let holders: Vec<u32> = sockets
        .iter()
        .filter_map(|s| s.pid.value().copied())
        .filter(|&pid| seen.insert(pid))
        .collect();
    let ancestors: Vec<u32> = holders
        .iter()
        .flat_map(|&pid| chain(&table, pid).into_iter().skip(1))
        .filter(|&pid| seen.insert(pid))
        .collect();
    let processes = holders
        .iter()
        .map(|&pid| platform.process(pid, Detail::Why))
        .chain(
            ancestors
                .iter()
                .map(|&pid| platform.process(pid, Detail::Basic)),
        )
        .collect();

    // Taken once every process is read, before the findings, which may
    // measure against it.
    let mut facts = Facts {
        port,
        proto,
        now_ms: now(),
        sockets,
        table,
        processes,
        findings: Vec::new(),
    };
    facts.findings = platform.findings(port, proto, &facts);
    Ok(facts)
}

/// `pid` and its ancestors in `table`, nearest first: the "launched by" line
/// of `why`, read from the holder up.
///
/// An edge to a parent counts only when the child started at or after the
/// parent (architecture §7, Kill rule 1). A parent that started later is a
/// later process that was given the number of the child's exited parent, so
/// the chain ends before it. The chain also ends at a parent the table
/// doesn't list, where either start time is unavailable (the edge can't be
/// checked, and an unchecked edge must not lead a kill plan upwards), at a
/// process with no parent, and at a PID already in the chain.
///
/// `pid` itself always comes first, even when the table doesn't list it.
/// [`walk`] also says why the chain ended.
pub fn chain(table: &ProcessTable, pid: u32) -> Vec<u32> {
    walk(table, pid).0
}

/// [`chain`], and why it ended above its last process.
pub fn walk(table: &ProcessTable, pid: u32) -> (Vec<u32>, ChainEnd) {
    let mut out = vec![pid];
    let mut child = pid;
    let end = loop {
        let Some(row) = table.get(child) else {
            break ChainEnd::NotListed;
        };
        let Some(ppid) = row.ppid else {
            break ChainEnd::NoParent;
        };
        let Some(parent) = table.get(ppid) else {
            break ChainEnd::ParentGone { ppid };
        };
        let (child_start, parent_start) = match (&row.started_ms, &parent.started_ms) {
            (Field::Value(c), Field::Value(p)) => (*c, *p),
            (Field::Unavailable(reason), _) | (_, Field::Unavailable(reason)) => {
                break ChainEnd::Unverified {
                    ppid,
                    reason: *reason,
                };
            }
        };
        if child_start < parent_start {
            break ChainEnd::ParentGone { ppid };
        }
        if out.contains(&ppid) {
            break ChainEnd::Loop { ppid };
        }
        out.push(ppid);
        child = ppid;
    };
    (out, end)
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests;
