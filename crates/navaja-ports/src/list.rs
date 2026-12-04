//! `list()`: every listening port with its process, the data behind `pd ls`
//! (BRIEF.md): one [`PortRow`] per port, protocol and holding process.
//!
//! TCP listeners by default and bound UDP sockets only when the query asks
//! for them; IPv4 and IPv6 sockets of the same port and process are one row
//! (ADR 0001); and the ports dev servers use by default are flagged
//! ([`DEV_PORTS`]), unless a system service that shares them holds the port
//! ([`NOT_DEV_SERVERS`]).

use std::collections::HashMap;
use std::net::IpAddr;

use crate::model::{
    Detail, Field, PortRow, PortsError, ProcessInfo, Proto, Reason, Socket, SocketQuery,
};
use crate::platform::Platform;

/// The TCP ports that common dev servers and debuggers listen on by default,
/// sorted (BRIEF.md: "common dev ports highlighted"). Databases and other
/// services that also run outside development are left out, so the flag
/// points at the servers a developer started.
pub const DEV_PORTS: &[u16] = &[
    1313, // Hugo
    1420, // Tauri's Vite template
    3000, // Next.js, Nuxt, Rails, Express examples, Create React App
    3001, // the usual next try when 3000 is taken
    4000, // Phoenix, Jekyll
    4173, // vite preview
    4200, // Angular CLI
    4321, // Astro
    5000, // Flask, ASP.NET Core (HTTP)
    5001, // ASP.NET Core (HTTPS)
    5173, // Vite: Vue, React, Svelte, SvelteKit
    5500, // VS Code Live Server
    6006, // Storybook
    8000, // Django, uvicorn, python -m http.server, Gatsby
    8080, // webpack-dev-server, Vue CLI, Spring Boot, Tomcat
    8081, // Metro (React Native, Expo)
    8787, // Cloudflare wrangler dev
    8888, // Jupyter
    9229, // Node.js inspector
];

/// System services that listen on a dev port, by process name, so their
/// rows aren't flagged: macOS's AirPlay Receiver, which `ControlCenter`
/// runs on 5000 and 7000 (macOS 12 and later).
pub const NOT_DEV_SERVERS: &[&str] = &["ControlCenter"];

/// Whether a row on `port` and `proto` is a dev server's: TCP only, since
/// dev servers and their debuggers listen on TCP.
pub fn is_dev_port(proto: Proto, port: u16) -> bool {
    proto == Proto::Tcp && DEV_PORTS.binary_search(&port).is_ok()
}

/// Every port `q` asks for, one row per port, protocol and holding process,
/// sorted by port, then TCP before UDP, then PID (unattributed rows last).
///
/// Sockets of one process on the same port and protocol merge into one row,
/// whatever their IP version or address. Sockets the platform couldn't
/// attribute merge when they share the reason and the owner uid: from here
/// they are one listener whose process can't be named. A listener several
/// processes hold comes back once per holder, as the platform reports it.
///
/// Each holder's details are read once, with [`Detail::Basic`].
///
/// # Errors
///
/// Whatever [`Platform::sockets`] returns.
pub fn list<P: Platform + ?Sized>(
    platform: &P,
    q: &SocketQuery,
) -> Result<Vec<PortRow>, PortsError> {
    let mut groups: Vec<(Holder, Vec<Socket>)> = Vec::new();
    for socket in platform.sockets(q)? {
        // The platform filters already; a stray socket must not leak in.
        if !q.wants(socket.proto) || q.port.is_some_and(|p| p != socket.local_port) {
            continue;
        }
        let holder = Holder::of(&socket);
        match groups.iter_mut().find(|(h, s)| {
            *h == holder && s[0].proto == socket.proto && s[0].local_port == socket.local_port
        }) {
            Some((_, sockets)) => sockets.push(socket),
            None => groups.push((holder, vec![socket])),
        }
    }

    let mut details: HashMap<u32, ProcessInfo> = HashMap::new();
    let mut rows: Vec<PortRow> = groups
        .into_iter()
        .map(|(holder, sockets)| {
            let info = match holder {
                Holder::Pid(pid) => Some(
                    &*details
                        .entry(pid)
                        .or_insert_with(|| platform.process(pid, Detail::Basic)),
                ),
                Holder::Unattributed(..) => None,
            };
            row(&sockets, info)
        })
        .collect();
    rows.sort_by_key(|r| {
        (
            r.port,
            r.proto == Proto::Udp,
            r.pid.value().map_or((1, 0), |&pid| (0, pid)),
        )
    });
    Ok(rows)
}

/// What a row is keyed on besides port and protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Holder {
    Pid(u32),
    /// No PID: the reason, and the owner uid when the platform has it.
    Unattributed(Reason, Option<u32>),
}

impl Holder {
    fn of(socket: &Socket) -> Self {
        match socket.pid {
            Field::Value(pid) => Self::Pid(pid),
            Field::Unavailable(reason) => Self::Unattributed(reason, socket.uid.value().copied()),
        }
    }
}

/// One row from a non-empty group of sockets with one holder.
fn row(sockets: &[Socket], info: Option<&ProcessInfo>) -> PortRow {
    let first = &sockets[0];
    let mut addrs: Vec<IpAddr> = sockets.iter().map(|s| s.local_addr).collect();
    addrs.sort_unstable();
    addrs.dedup();
    let uid = sockets
        .iter()
        .find(|s| s.uid.value().is_some())
        .unwrap_or(first)
        .uid
        .clone();
    let pid_reused = merge_reused(sockets);
    let (started_ms, name, user) = match (info, &first.pid) {
        (_, Field::Unavailable(reason)) => (
            Field::Unavailable(*reason),
            Field::Unavailable(*reason),
            Field::Unavailable(*reason),
        ),
        (_, Field::Value(_)) if pid_reused == Field::Value(true) => (
            Field::Unavailable(Reason::Exited),
            Field::Unavailable(Reason::Exited),
            Field::Unavailable(Reason::Exited),
        ),
        (Some(info), Field::Value(_)) => (
            info.started_ms.clone(),
            info.name.clone(),
            info.user.clone(),
        ),
        // Not reached: `list` reads details for every attributed group.
        (None, Field::Value(_)) => (
            Field::Unavailable(Reason::QueryFailed),
            Field::Unavailable(Reason::QueryFailed),
            Field::Unavailable(Reason::QueryFailed),
        ),
    };
    let dev = is_dev_port(first.proto, first.local_port)
        && !name
            .value()
            .is_some_and(|n| NOT_DEV_SERVERS.contains(&n.as_str()));
    PortRow {
        proto: first.proto,
        port: first.local_port,
        addrs,
        pid: first.pid.clone(),
        uid,
        started_ms,
        name,
        user,
        pid_reused,
        dev,
    }
}

/// `true` if any socket's PID was reused, else `false` if any passed the
/// check, else the first socket's reason.
fn merge_reused(sockets: &[Socket]) -> Field<bool> {
    let values = || sockets.iter().filter_map(|s| s.pid_reused.value());
    if values().any(|&reused| reused) {
        Field::Value(true)
    } else if values().next().is_some() {
        Field::Value(false)
    } else {
        sockets[0].pid_reused.clone()
    }
}

#[cfg(test)]
mod tests;
