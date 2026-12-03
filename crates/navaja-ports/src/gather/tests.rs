use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::{chain, gather, gather_at};
use crate::testing::FakePlatform;
use crate::*;

const T0: i64 = 1_764_700_000_000;

fn row(pid: u32, ppid: Option<u32>, started_ms: Field<i64>) -> ProcessRow {
    ProcessRow {
        pid,
        ppid,
        started_ms,
        image: Field::Value(format!("/usr/bin/p{pid}")),
    }
}

fn started(offset_ms: i64) -> Field<i64> {
    Field::Value(T0 + offset_ms)
}

fn table(rows: Vec<ProcessRow>) -> ProcessTable {
    ProcessTable {
        taken_ms: T0 + 60_000,
        rows,
    }
}

fn socket(proto: Proto, addr: IpAddr, port: u16, pid: Field<u32>) -> Socket {
    Socket {
        proto,
        family: if addr.is_ipv4() {
            Family::V4
        } else {
            Family::V6
        },
        local_addr: addr,
        local_port: port,
        pid,
        uid: Field::Value(1000),
        created_ms: Field::Unavailable(Reason::NotSupported),
        pid_reused: Field::Unavailable(Reason::NotSupported),
    }
}

fn info(pid: u32, name: &str) -> ProcessInfo {
    ProcessInfo {
        pid,
        started_ms: Field::Value(T0),
        name: Field::Value(name.into()),
        exe: Field::Value(format!("/usr/bin/{name}")),
        cmdline: Field::Value(vec![name.into()]),
        user: Field::Value("dev".into()),
        cwd: Some(Field::Value("/home/dev/app".into())),
    }
}

const V4_ANY: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
const V6_ANY: IpAddr = IpAddr::V6(Ipv6Addr::UNSPECIFIED);

/// systemd (1) > terminal (100) > nodemon (200) > node (300), with node on
/// 3000 over IPv4 and IPv6, another process on 3001 and a UDP socket on 3000.
fn platform() -> FakePlatform {
    FakePlatform {
        sockets: vec![
            socket(Proto::Tcp, V4_ANY, 3000, Field::Value(300)),
            socket(Proto::Tcp, V6_ANY, 3000, Field::Value(300)),
            socket(Proto::Tcp, V4_ANY, 3001, Field::Value(900)),
            socket(Proto::Udp, V4_ANY, 3000, Field::Value(901)),
        ],
        table: table(vec![
            row(1, None, started(-10_000)),
            row(100, Some(1), started(-3_000)),
            row(200, Some(100), started(-2_000)),
            row(300, Some(200), started(-1_000)),
            row(900, Some(1), started(-500)),
            row(901, Some(1), started(-500)),
        ]),
        processes: vec![
            info(1, "systemd"),
            info(100, "bash"),
            info(200, "nodemon"),
            info(300, "node"),
            info(900, "other"),
            info(901, "udp"),
        ],
        ..FakePlatform::default()
    }
}

fn pids(facts: &Facts) -> Vec<u32> {
    facts.processes.iter().map(|p| p.pid).collect()
}

#[test]
fn gathers_one_port_and_protocol_with_holders_and_ancestors() {
    let p = platform();
    let facts = gather_at(&p, 3000, Proto::Tcp, || T0 + 90_000).expect("gathers");
    assert_eq!(facts.port, 3000);
    assert_eq!(facts.proto, Proto::Tcp);
    assert_eq!(facts.now_ms, T0 + 90_000);
    assert_eq!(facts.table, p.table);
    // Both IP versions of 3000/TCP, and nothing on 3001 or UDP.
    assert_eq!(facts.sockets, p.sockets[..2].to_vec());
    // The holder once, then its ancestors nearest first.
    assert_eq!(pids(&facts), [300, 200, 100, 1]);
}

#[test]
fn the_holder_gets_the_why_detail_and_ancestors_the_basic_one() {
    let facts = gather_at(&platform(), 3000, Proto::Tcp, || T0).expect("gathers");
    let holder = &facts.processes[0];
    assert_eq!(holder.cwd, Some(Field::Value("/home/dev/app".into())));
    assert!(facts.processes[1..].iter().all(|p| p.cwd.is_none()));
}

#[test]
fn udp_is_gathered_only_for_udp() {
    let facts = gather_at(&platform(), 3000, Proto::Udp, || T0).expect("gathers");
    assert_eq!(facts.sockets.len(), 1);
    assert_eq!(facts.sockets[0].proto, Proto::Udp);
    assert_eq!(pids(&facts), [901, 1]);
}

#[test]
fn a_parent_that_started_after_its_child_is_left_out_of_the_chain() {
    // node's parent PID 200 now names a process that started after node:
    // nodemon exited and its number was given to a later process.
    let mut p = platform();
    p.table.rows[2].started_ms = started(5_000);
    assert_eq!(chain(&p.table, 300), [300]);
    let facts = gather_at(&p, 3000, Proto::Tcp, || T0).expect("gathers");
    assert_eq!(pids(&facts), [300]);
}

#[test]
fn a_parent_that_started_at_the_same_moment_counts() {
    let mut p = platform();
    p.table.rows[2].started_ms = started(-1_000);
    assert_eq!(chain(&p.table, 300), [300, 200, 100, 1]);
}

#[test]
fn the_chain_ends_where_it_cannot_be_checked() {
    let mut t = platform().table;
    // A start time that can't be read, on either side of an edge.
    t.rows[1].started_ms = Field::Unavailable(Reason::NeedsRoot);
    assert_eq!(chain(&t, 300), [300, 200]);
    assert_eq!(chain(&t, 100), [100]);
    // A parent the table doesn't list.
    let t = table(vec![row(300, Some(42), started(0))]);
    assert_eq!(chain(&t, 300), [300]);
    // A holder the table doesn't list.
    assert_eq!(chain(&t, 77), [77]);
    // A loop of parent PIDs, all started at once.
    let t = table(vec![
        row(5, Some(6), started(0)),
        row(6, Some(5), started(0)),
        row(7, Some(7), started(0)),
    ]);
    assert_eq!(chain(&t, 5), [5, 6]);
    assert_eq!(chain(&t, 7), [7]);
}

#[test]
fn an_unattributed_socket_keeps_its_reason_and_adds_no_process() {
    let mut p = platform();
    p.sockets.push(socket(
        Proto::Tcp,
        V4_ANY,
        22,
        Field::Unavailable(Reason::NeedsRoot),
    ));
    let facts = gather_at(&p, 22, Proto::Tcp, || T0).expect("gathers");
    assert_eq!(facts.sockets.len(), 1);
    assert_eq!(facts.sockets[0].pid, Field::Unavailable(Reason::NeedsRoot));
    assert!(facts.processes.is_empty());
}

#[test]
fn several_holders_come_first_and_shared_ancestors_once() {
    let mut p = platform();
    // A forking server: the parent and a worker both hold 3000.
    p.sockets
        .push(socket(Proto::Tcp, V4_ANY, 3000, Field::Value(200)));
    let facts = gather_at(&p, 3000, Proto::Tcp, || T0).expect("gathers");
    assert_eq!(pids(&facts), [300, 200, 100, 1]);
    assert!(facts.processes[..2].iter().all(|p| p.cwd.is_some()));
    assert!(facts.processes[2..].iter().all(|p| p.cwd.is_none()));
}

#[test]
fn a_free_port_still_has_the_table_and_findings() {
    let mut p = platform();
    p.findings = vec![Finding::SystemdUnit {
        pid: 1,
        unit: "x.service".into(),
        scope: UnitScope::System,
        heads: true,
    }];
    let facts = gather(&p, 4999, Proto::Tcp).expect("gathers");
    assert!(facts.sockets.is_empty());
    assert!(facts.processes.is_empty());
    assert_eq!(facts.table, p.table);
    assert_eq!(facts.findings, p.findings);
    assert!(facts.now_ms > 0);
}

#[test]
fn query_errors_are_returned() {
    let mut p = platform();
    p.table_error = Some(PortsError::new(Reason::QueryFailed));
    assert_eq!(
        gather(&p, 3000, Proto::Tcp),
        Err(PortsError::new(Reason::QueryFailed))
    );
    p.sockets_error = Some(PortsError::new(Reason::NeedsElevation));
    assert_eq!(
        gather(&p, 3000, Proto::Tcp),
        Err(PortsError::new(Reason::NeedsElevation))
    );
}

/// Serves every socket whatever the query, and checks what it was asked.
struct Loose(FakePlatform);

impl Platform for Loose {
    fn sockets(&self, q: &SocketQuery) -> Result<Vec<Socket>, PortsError> {
        assert_eq!(
            *q,
            SocketQuery {
                tcp: true,
                udp: false,
                port: Some(3000),
            }
        );
        Ok(self.0.sockets.clone())
    }
    fn process_table(&self) -> Result<ProcessTable, PortsError> {
        self.0.process_table()
    }
    fn process(&self, pid: u32, detail: Detail) -> ProcessInfo {
        self.0.process(pid, detail)
    }
    fn findings(&self, port: u16, proto: Proto, facts: &Facts) -> Vec<Finding> {
        // Findings see the facts gathered so far, the clock included.
        assert_eq!(facts.now_ms, T0 + 1);
        assert_eq!(facts.processes.len(), 4);
        self.0.findings(port, proto, facts)
    }
    fn signal(&self, target: ProcId, sig: Signal) -> Result<Signalled, KillError> {
        self.0.signal(target, sig)
    }
    fn running(&self, target: ProcId) -> bool {
        self.0.running(target)
    }
}

#[test]
fn asks_for_one_port_and_drops_what_else_comes_back() {
    let facts = gather_at(&Loose(platform()), 3000, Proto::Tcp, || T0 + 1).expect("gathers");
    assert_eq!(facts.sockets.len(), 2);
    assert!(
        facts
            .sockets
            .iter()
            .all(|s| s.local_port == 3000 && s.proto == Proto::Tcp)
    );
}
