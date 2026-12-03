use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Mutex;

use super::{DEV_PORTS, is_dev_port, list};
use crate::testing::FakePlatform;
use crate::*;

const T0: i64 = 1_764_700_000_000;
const V4_ANY: IpAddr = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
const V6_ANY: IpAddr = IpAddr::V6(Ipv6Addr::UNSPECIFIED);
const V4_LO: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const V6_LO: IpAddr = IpAddr::V6(Ipv6Addr::LOCALHOST);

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

fn tcp(addr: IpAddr, port: u16, pid: u32) -> Socket {
    socket(Proto::Tcp, addr, port, Field::Value(pid))
}

fn info(pid: u32, name: &str) -> ProcessInfo {
    ProcessInfo {
        pid,
        started_ms: Field::Value(T0 + i64::from(pid)),
        name: Field::Value(name.into()),
        exe: Field::Value(format!("/usr/bin/{name}")),
        cmdline: Field::Value(vec![name.into()]),
        user: Field::Value("dev".into()),
        cwd: None,
    }
}

fn platform(sockets: Vec<Socket>) -> FakePlatform {
    FakePlatform {
        sockets,
        processes: vec![
            info(5000, "dotnet"),
            info(5173, "node"),
            info(6000, "other"),
            info(53, "resolver"),
        ],
        ..FakePlatform::default()
    }
}

fn tcp_only() -> SocketQuery {
    SocketQuery::default()
}

fn with_udp() -> SocketQuery {
    SocketQuery {
        udp: true,
        ..SocketQuery::default()
    }
}

#[test]
fn a_process_on_ipv4_and_ipv6_of_one_port_is_one_row() {
    let p = platform(vec![tcp(V6_ANY, 5000, 5000), tcp(V4_ANY, 5000, 5000)]);
    let rows = list(&p, &tcp_only()).expect("lists");
    assert_eq!(
        rows,
        [PortRow {
            proto: Proto::Tcp,
            port: 5000,
            addrs: vec![V4_ANY, V6_ANY],
            pid: Field::Value(5000),
            uid: Field::Value(1000),
            started_ms: Field::Value(T0 + 5000),
            name: Field::Value("dotnet".into()),
            user: Field::Value("dev".into()),
            pid_reused: Field::Unavailable(Reason::NotSupported),
            dev: true,
        }]
    );
}

#[test]
fn addresses_are_merged_once_each_ipv4_first() {
    let p = platform(vec![
        tcp(V6_LO, 5173, 5173),
        tcp(V4_LO, 5173, 5173),
        tcp(V6_LO, 5173, 5173),
        tcp(V4_ANY, 5173, 5173),
    ]);
    let rows = list(&p, &tcp_only()).expect("lists");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].addrs, [V4_ANY, V4_LO, V6_LO]);
}

#[test]
fn udp_sockets_appear_only_when_the_query_asks_for_udp() {
    let sockets = vec![
        tcp(V4_ANY, 5000, 5000),
        socket(Proto::Udp, V4_ANY, 53, Field::Value(53)),
        socket(Proto::Udp, V6_ANY, 53, Field::Value(53)),
    ];
    let p = platform(sockets);
    let rows = list(&p, &tcp_only()).expect("lists");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].proto, Proto::Tcp);

    let rows = list(&p, &with_udp()).expect("lists");
    let protos: Vec<_> = rows.iter().map(|r| (r.port, r.proto)).collect();
    assert_eq!(protos, [(53, Proto::Udp), (5000, Proto::Tcp)]);
    assert_eq!(rows[0].addrs, [V4_ANY, V6_ANY]);

    let udp_only = SocketQuery {
        tcp: false,
        udp: true,
        port: None,
    };
    let rows = list(&p, &udp_only).expect("lists");
    assert!(rows.iter().all(|r| r.proto == Proto::Udp));
}

#[test]
fn tcp_and_udp_on_one_port_and_process_are_two_rows() {
    let p = platform(vec![
        socket(Proto::Udp, V4_ANY, 5000, Field::Value(5000)),
        tcp(V4_ANY, 5000, 5000),
    ]);
    let rows = list(&p, &with_udp()).expect("lists");
    let protos: Vec<_> = rows.iter().map(|r| r.proto).collect();
    assert_eq!(protos, [Proto::Tcp, Proto::Udp]);
}

#[test]
fn a_row_on_a_dev_port_is_flagged_and_one_off_the_list_is_not() {
    let p = platform(vec![
        tcp(V4_LO, 5173, 5173),
        tcp(V4_LO, 6000, 6000),
        socket(Proto::Udp, V4_ANY, 5000, Field::Value(5000)),
    ]);
    let rows = list(&p, &with_udp()).expect("lists");
    let flags: Vec<_> = rows.iter().map(|r| (r.port, r.proto, r.dev)).collect();
    assert_eq!(
        flags,
        [
            (5000, Proto::Udp, false),
            (5173, Proto::Tcp, true),
            (6000, Proto::Tcp, false),
        ]
    );
}

#[test]
fn macos_airplay_receiver_on_port_5000_is_not_flagged() {
    // ControlCenter runs AirPlay Receiver on 5000 (macOS 12 and later); a
    // Flask app on 5000 elsewhere is still a dev server.
    let mut p = platform(vec![tcp(V4_ANY, 5000, 700), tcp(V4_LO, 5000, 5000)]);
    p.processes.push(info(700, "ControlCenter"));
    let rows = list(&p, &tcp_only()).expect("lists");
    let flags: Vec<_> = rows
        .iter()
        .map(|r| (r.pid.value().copied(), r.dev))
        .collect();
    assert_eq!(flags, [(Some(700), false), (Some(5000), true)]);
}

#[test]
fn the_dev_port_list_is_sorted_and_tcp_only() {
    assert!(DEV_PORTS.is_sorted_by(|a, b| a < b));
    for &port in DEV_PORTS {
        assert!(is_dev_port(Proto::Tcp, port));
        assert!(!is_dev_port(Proto::Udp, port));
    }
    assert!(!is_dev_port(Proto::Tcp, 22));
    assert!(!is_dev_port(Proto::Tcp, 5432));
}

#[test]
fn an_unattributed_socket_carries_its_reason_in_place_of_a_pid() {
    let mut root_v4 = socket(
        Proto::Tcp,
        V4_ANY,
        22,
        Field::Unavailable(Reason::NeedsRoot),
    );
    root_v4.uid = Field::Value(0);
    let mut root_v6 = root_v4.clone();
    root_v6.family = Family::V6;
    root_v6.local_addr = V6_ANY;
    let p = platform(vec![root_v4, root_v6]);
    let rows = list(&p, &tcp_only()).expect("lists");
    assert_eq!(
        rows,
        [PortRow {
            proto: Proto::Tcp,
            port: 22,
            addrs: vec![V4_ANY, V6_ANY],
            pid: Field::Unavailable(Reason::NeedsRoot),
            uid: Field::Value(0),
            started_ms: Field::Unavailable(Reason::NeedsRoot),
            name: Field::Unavailable(Reason::NeedsRoot),
            user: Field::Unavailable(Reason::NeedsRoot),
            pid_reused: Field::Unavailable(Reason::NotSupported),
            dev: false,
        }]
    );
}

#[test]
fn unattributed_sockets_merge_only_with_the_same_reason_and_uid() {
    let unheld = |addr, uid, reason| {
        let mut s = socket(Proto::Tcp, addr, 631, Field::Unavailable(reason));
        s.uid = uid;
        s
    };
    let p = platform(vec![
        unheld(V4_LO, Field::Value(0), Reason::NeedsRoot),
        unheld(V6_LO, Field::Value(0), Reason::NeedsRoot),
        unheld(V4_ANY, Field::Value(7), Reason::NeedsRoot),
        unheld(V6_ANY, Field::Value(0), Reason::Protected),
        tcp(V4_ANY, 631, 6000),
    ]);
    let rows = list(&p, &tcp_only()).expect("lists");
    let keys: Vec<_> = rows
        .iter()
        .map(|r| (r.pid.clone(), r.uid.clone()))
        .collect();
    assert_eq!(
        keys,
        [
            (Field::Value(6000), Field::Value(1000)),
            (Field::Unavailable(Reason::NeedsRoot), Field::Value(0)),
            (Field::Unavailable(Reason::NeedsRoot), Field::Value(7)),
            (Field::Unavailable(Reason::Protected), Field::Value(0)),
        ]
    );
    assert_eq!(rows[1].addrs, [V4_LO, V6_LO]);
}

#[test]
fn each_holder_of_a_shared_port_has_its_own_row_sorted_by_pid() {
    let p = platform(vec![
        tcp(V4_ANY, 8080, 6000),
        tcp(V4_ANY, 8080, 5173),
        tcp(V6_ANY, 8080, 6000),
        tcp(V4_ANY, 80, 5000),
    ]);
    let rows = list(&p, &tcp_only()).expect("lists");
    let keys: Vec<_> = rows
        .iter()
        .map(|r| (r.port, r.pid.clone(), r.addrs.len()))
        .collect();
    assert_eq!(
        keys,
        [
            (80, Field::Value(5000), 1),
            (8080, Field::Value(5173), 1),
            (8080, Field::Value(6000), 2),
        ]
    );
}

#[test]
fn a_holder_that_exited_keeps_its_pid_with_its_details_exited() {
    let p = platform(vec![tcp(V4_ANY, 4000, 4242)]);
    let rows = list(&p, &tcp_only()).expect("lists");
    assert_eq!(rows[0].pid, Field::Value(4242));
    assert_eq!(rows[0].name, Field::Unavailable(Reason::Exited));
    assert_eq!(rows[0].started_ms, Field::Unavailable(Reason::Exited));
}

#[test]
fn a_reused_pid_shows_exited_details_not_the_later_process() {
    let verified = |reused| {
        let mut s = tcp(V4_ANY, 5000, 5000);
        s.pid_reused = reused;
        s
    };
    let mut v6 = verified(Field::Value(true));
    v6.local_addr = V6_ANY;
    v6.family = Family::V6;
    let p = platform(vec![verified(Field::Value(false)), v6]);
    let rows = list(&p, &tcp_only()).expect("lists");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].pid, Field::Value(5000));
    assert_eq!(rows[0].pid_reused, Field::Value(true));
    assert_eq!(rows[0].name, Field::Unavailable(Reason::Exited));
    assert_eq!(rows[0].user, Field::Unavailable(Reason::Exited));
    assert_eq!(rows[0].started_ms, Field::Unavailable(Reason::Exited));

    // One socket checked and one that couldn't be: the check that ran counts.
    let p = platform(vec![
        verified(Field::Value(false)),
        verified(Field::Unavailable(Reason::NeedsElevation)),
    ]);
    let rows = list(&p, &tcp_only()).expect("lists");
    assert_eq!(rows[0].pid_reused, Field::Value(false));
    assert_eq!(rows[0].name, Field::Value("dotnet".into()));
}

#[test]
fn a_known_uid_wins_over_a_missing_one() {
    let mut a = tcp(V4_ANY, 5000, 5000);
    a.uid = Field::Unavailable(Reason::NotSupported);
    let b = tcp(V6_ANY, 5000, 5000);
    let rows = list(&platform(vec![a, b]), &tcp_only()).expect("lists");
    assert_eq!(rows[0].uid, Field::Value(1000));
}

/// Counts detail reads and serves sockets the query didn't ask for.
struct Counting {
    inner: FakePlatform,
    reads: Mutex<Vec<(u32, Detail)>>,
}

impl Platform for Counting {
    fn sockets(&self, _q: &SocketQuery) -> Result<Vec<Socket>, PortsError> {
        Ok(self.inner.sockets.clone())
    }
    fn process_table(&self) -> Result<ProcessTable, PortsError> {
        self.inner.process_table()
    }
    fn process(&self, pid: u32, detail: Detail) -> ProcessInfo {
        self.reads.lock().expect("lock").push((pid, detail));
        self.inner.process(pid, detail)
    }
    fn findings(&self, port: u16, proto: Proto, facts: &Facts) -> Vec<Finding> {
        self.inner.findings(port, proto, facts)
    }
    fn signal(&self, target: ProcId, sig: Signal) -> Result<Signalled, KillError> {
        self.inner.signal(target, sig)
    }
    fn running(&self, target: ProcId) -> bool {
        self.inner.running(target)
    }
}

#[test]
fn details_are_read_once_per_holder_and_strays_are_dropped() {
    let p = Counting {
        inner: platform(vec![
            tcp(V4_ANY, 5000, 5000),
            tcp(V6_ANY, 5000, 5000),
            tcp(V4_ANY, 5001, 5000),
            socket(Proto::Udp, V4_ANY, 53, Field::Value(53)),
            socket(
                Proto::Tcp,
                V4_ANY,
                22,
                Field::Unavailable(Reason::NeedsRoot),
            ),
        ]),
        reads: Mutex::new(Vec::new()),
    };
    let only_5000 = SocketQuery {
        port: Some(5000),
        ..SocketQuery::default()
    };
    let rows = list(&p, &only_5000).expect("lists");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].port, 5000);
    assert_eq!(*p.reads.lock().expect("lock"), [(5000, Detail::Basic)]);

    p.reads.lock().expect("lock").clear();
    let rows = list(&p, &tcp_only()).expect("lists");
    assert_eq!(rows.len(), 3);
    assert_eq!(*p.reads.lock().expect("lock"), [(5000, Detail::Basic)]);
}

#[test]
fn an_empty_machine_lists_nothing_and_errors_are_returned() {
    assert_eq!(list(&platform(Vec::new()), &tcp_only()), Ok(Vec::new()));
    let mut p = platform(Vec::new());
    p.sockets_error = Some(PortsError::new(Reason::NeedsElevation));
    assert_eq!(
        list(&p, &tcp_only()),
        Err(PortsError::new(Reason::NeedsElevation))
    );
}

#[test]
fn rows_round_trip_on_the_wire() {
    let p = platform(vec![tcp(V4_ANY, 5000, 5000), tcp(V6_LO, 5000, 5000)]);
    let rows = list(&p, &tcp_only()).expect("lists");
    let json = serde_json::to_value(&rows[0]).expect("serialises");
    assert_eq!(json["addrs"], serde_json::json!(["0.0.0.0", "::1"]));
    assert_eq!(json["startedMs"], serde_json::json!({ "value": T0 + 5000 }));
    assert_eq!(
        json["pidReused"],
        serde_json::json!({ "unavailable": "not_supported" })
    );
    assert_eq!(json["dev"], serde_json::json!(true));
    let back: PortRow = serde_json::from_value(json).expect("deserialises");
    assert_eq!(back, rows[0]);
}
