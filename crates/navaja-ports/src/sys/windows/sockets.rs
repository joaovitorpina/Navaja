//! Sockets from `GetExtendedTcpTable(TCP_TABLE_OWNER_MODULE_LISTENER)` and
//! `GetExtendedUdpTable(UDP_TABLE_OWNER_MODULE)`, IPv4 and IPv6, and owner
//! verification against each owner's start time.
//!
//! The tables name every row's owner without elevation, SYSTEM's and a
//! PPL's included (spike S4.1). They don't say whether that PID still names
//! the process that created the socket: an owner that started after the
//! socket's `liCreateTimestamp` is a later process with a reused PID.

use std::collections::HashMap;

use super::ffi::{self, RawSocket};
use super::{filetime_ms, table_error};
use crate::model::{Family, Field, PortsError, Proto, Reason, Socket, SocketQuery, pid_reused};

/// One owner-table row with its protocol and family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Row {
    pub proto: Proto,
    pub family: Family,
    pub raw: RawSocket,
}

/// The rows `q` asks for: TCP listeners, then bound UDP sockets, IPv4 before
/// IPv6, in the tables' order.
pub(super) fn read(q: &SocketQuery) -> Result<Vec<Row>, PortsError> {
    let mut out = Vec::new();
    for proto in [Proto::Tcp, Proto::Udp] {
        if !q.wants(proto) {
            continue;
        }
        for family in [Family::V4, Family::V6] {
            let v6 = family == Family::V6;
            let raws = match proto {
                Proto::Tcp => ffi::tcp_listeners(v6),
                Proto::Udp => ffi::udp_bound(v6),
            }
            .map_err(table_error)?;
            out.extend(
                raws.into_iter()
                    .filter(|r| q.port.is_none_or(|p| p == r.port))
                    .map(|raw| Row { proto, family, raw }),
            );
        }
    }
    Ok(out)
}

/// The sockets for `rows`, each owner verified against its start time from
/// `started_ms`, asked once per PID.
pub(super) fn verify(rows: &[Row], started_ms: impl Fn(u32) -> Field<i64>) -> Vec<Socket> {
    let mut starts: HashMap<u32, Field<i64>> = HashMap::new();
    rows.iter()
        .map(|row| {
            let created_ms: Field<i64> = filetime_ms(row.raw.created)
                .ok_or(Reason::NotSupported)
                .into();
            let owner = starts
                .entry(row.raw.pid)
                .or_insert_with(|| started_ms(row.raw.pid));
            Socket {
                proto: row.proto,
                family: row.family,
                local_addr: row.raw.addr,
                local_port: row.raw.port,
                pid: Field::Value(row.raw.pid),
                uid: Field::Unavailable(Reason::NotSupported),
                pid_reused: pid_reused(&created_ms, owner),
                created_ms,
            }
        })
        .collect()
}
