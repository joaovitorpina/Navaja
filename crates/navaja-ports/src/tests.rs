use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde_json::{Value, json};

use crate::testing::FakePlatform;
use crate::*;

fn wire<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("serialises")
}

fn back<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).expect("deserialises")
}

const ALL_REASONS: [(Reason, &str); 7] = [
    (Reason::NeedsElevation, "needs_elevation"),
    (Reason::NeedsRoot, "needs_root"),
    (Reason::OtherUser, "other_user"),
    (Reason::Protected, "protected"),
    (Reason::Exited, "exited"),
    (Reason::NotSupported, "not_supported"),
    (Reason::QueryFailed, "query_failed"),
];

#[test]
fn reason_wire_shape() {
    for (reason, text) in ALL_REASONS {
        assert_eq!(wire(&reason), json!(text));
        assert_eq!(back::<Reason>(json!(text)), reason);
    }
    assert!(serde_json::from_value::<Reason>(json!("NeedsRoot")).is_err());
}

#[test]
fn field_wire_shape() {
    let value: Field<u32> = Field::Value(18244);
    assert_eq!(wire(&value), json!({ "value": 18244 }));
    assert_eq!(back::<Field<u32>>(json!({ "value": 18244 })), value);

    let missing: Field<u32> = Field::Unavailable(Reason::NeedsElevation);
    assert_eq!(wire(&missing), json!({ "unavailable": "needs_elevation" }));
    assert_eq!(
        back::<Field<u32>>(json!({ "unavailable": "needs_elevation" })),
        missing
    );

    let text: Field<String> = Field::Value("C:\\projects\\expenses\\api".into());
    assert_eq!(
        wire(&text),
        json!({ "value": "C:\\projects\\expenses\\api" })
    );

    let args: Field<Vec<String>> = Field::Value(vec!["dotnet".into(), "run".into()]);
    assert_eq!(wire(&args), json!({ "value": ["dotnet", "run"] }));

    // A bare value or null is not a Field: the UI never shows a blank.
    assert!(serde_json::from_value::<Field<u32>>(json!(18244)).is_err());
    assert!(serde_json::from_value::<Field<u32>>(json!(null)).is_err());
}

#[test]
fn field_accessors() {
    let value: Field<u32> = Ok::<_, Reason>(7).into();
    assert_eq!(value.value(), Some(&7));
    assert_eq!(value.reason(), None);
    let missing: Field<u32> = Err(Reason::Exited).into();
    assert_eq!(missing.value(), None);
    assert_eq!(missing.reason(), Some(Reason::Exited));
}

#[test]
fn proc_id_equal_only_when_pid_and_start_match() {
    let a = ProcId {
        pid: 18244,
        started_ms: 1_764_700_000_000,
    };
    assert_eq!(a, a);
    assert_eq!(
        a,
        ProcId {
            pid: 18244,
            started_ms: 1_764_700_000_000
        }
    );
    // Same PID, other start time: a reused PID.
    assert_ne!(
        a,
        ProcId {
            pid: 18244,
            started_ms: 1_764_700_000_001
        }
    );
    // Same start time, other PID.
    assert_ne!(
        a,
        ProcId {
            pid: 18245,
            started_ms: 1_764_700_000_000
        }
    );
    assert_eq!(
        wire(&a),
        json!({ "pid": 18244, "startedMs": 1_764_700_000_000_i64 })
    );
    assert_eq!(back::<ProcId>(wire(&a)), a);
}

#[test]
fn socket_query_defaults_to_tcp_on_every_port() {
    let q = SocketQuery::default();
    assert!(q.wants(Proto::Tcp));
    assert!(!q.wants(Proto::Udp));
    assert_eq!(q.port, None);
}

/// macOS stays a stub until #81; Linux and Windows have their own tests in
/// `sys/linux/tests.rs` (#77) and `sys/windows/tests.rs` (#78).
#[test]
#[cfg(target_os = "macos")]
fn native_platform_is_a_stub_until_its_issue() {
    let p = sys::native();
    let not_supported = PortsError::not_supported();

    assert_eq!(p.sockets(&SocketQuery::default()), Err(not_supported));
    let both = SocketQuery {
        tcp: true,
        udp: true,
        port: Some(5000),
    };
    assert_eq!(p.sockets(&both), Err(not_supported));
    assert_eq!(p.process_table(), Err(not_supported));

    let basic = p.process(1, Detail::Basic);
    assert_eq!(
        basic,
        ProcessInfo::unavailable(1, Detail::Basic, Reason::NotSupported)
    );
    assert_eq!(basic.cwd, None);
    let why = p.process(1, Detail::Why);
    assert_eq!(why.cwd, Some(Field::Unavailable(Reason::NotSupported)));
    assert_eq!(why.exe, Field::Unavailable(Reason::NotSupported));

    assert!(p.findings(5000, Proto::Tcp, &sample_facts()).is_empty());
    assert_eq!(
        p.signal(
            ProcId {
                pid: 1,
                started_ms: 0
            },
            Signal::Term
        ),
        Err(KillError::Unavailable {
            reason: Reason::NotSupported
        })
    );
}

/// The process behind BRIEF.md's first target output, written by hand.
fn sample_facts() -> Facts {
    let started = 1_764_700_000_000;
    let row = |pid, ppid, started_ms, image: &str| ProcessRow {
        pid,
        ppid,
        started_ms: Field::Value(started_ms),
        image: Field::Value(image.into()),
    };
    Facts {
        port: 5000,
        proto: Proto::Tcp,
        now_ms: started + (2 * 60 + 14) * 60_000,
        sockets: vec![
            Socket {
                proto: Proto::Tcp,
                family: Family::V4,
                local_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
                local_port: 5000,
                pid: Field::Value(18244),
                uid: Field::Unavailable(Reason::NotSupported),
                created_ms: Field::Value(started + 3_000),
                pid_reused: Field::Value(false),
            },
            Socket {
                proto: Proto::Tcp,
                family: Family::V6,
                local_addr: IpAddr::V6(Ipv6Addr::LOCALHOST),
                local_port: 5000,
                pid: Field::Value(18244),
                uid: Field::Unavailable(Reason::NotSupported),
                created_ms: Field::Value(started + 3_000),
                pid_reused: Field::Value(false),
            },
            Socket {
                proto: Proto::Udp,
                family: Family::V4,
                local_addr: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                local_port: 5353,
                pid: Field::Unavailable(Reason::NeedsElevation),
                uid: Field::Unavailable(Reason::NotSupported),
                created_ms: Field::Unavailable(Reason::NeedsElevation),
                pid_reused: Field::Unavailable(Reason::NeedsElevation),
            },
        ],
        table: ProcessTable {
            taken_ms: started + 8_040_000,
            rows: vec![
                row(4100, Some(1), started - 60_000, "C:\\Code\\Code.exe"),
                row(9120, Some(4100), started - 30_000, "C:\\pwsh\\pwsh.exe"),
                row(18244, Some(9120), started, "C:\\dotnet\\dotnet.exe"),
            ],
        },
        processes: vec![ProcessInfo {
            pid: 18244,
            started_ms: Field::Value(started),
            name: Field::Value("dotnet.exe".into()),
            exe: Field::Value("C:\\dotnet\\dotnet.exe".into()),
            cmdline: Field::Value(vec![
                "dotnet".into(),
                "run".into(),
                "--project".into(),
                "Api".into(),
            ]),
            user: Field::Value("dev".into()),
            cwd: Some(Field::Value("C:\\projects\\expenses\\api".into())),
        }],
        findings: vec![Finding::SystemdUnit {
            pid: 18244,
            unit: "example.service".into(),
            scope: UnitScope::User,
        }],
    }
}

#[test]
fn facts_round_trip() {
    let facts = sample_facts();
    let json = wire(&facts);
    assert_eq!(json["sockets"][1]["localAddr"], json!("::1"));
    assert_eq!(json["table"]["rows"][0]["ppid"], json!(1));
    assert_eq!(
        json["findings"][0],
        json!({
            "kind": "systemd_unit",
            "pid": 18244,
            "unit": "example.service",
            "scope": "user"
        })
    );
    assert_eq!(back::<Facts>(json), facts);
}

#[test]
fn errors_wire_shape() {
    assert_eq!(
        wire(&PortsError {
            reason: Reason::NeedsRoot,
            os_error: Some(13)
        }),
        json!({ "reason": "needs_root", "osError": 13 })
    );
    assert_eq!(wire(&KillError::Gone), json!({ "kind": "gone" }));
    assert_eq!(
        wire(&KillError::Unavailable {
            reason: Reason::Protected
        }),
        json!({ "kind": "unavailable", "reason": "protected" })
    );
    assert_eq!(
        wire(&KillError::Failed { os_error: Some(5) }),
        json!({ "kind": "failed", "osError": 5 })
    );
    let sent = Signalled {
        target: ProcId {
            pid: 7,
            started_ms: 9,
        },
        signal: Signal::Term,
    };
    assert_eq!(
        wire(&sent),
        json!({ "target": { "pid": 7, "startedMs": 9 }, "signal": "term" })
    );
}

#[test]
fn fake_platform_serves_its_facts() {
    let facts = sample_facts();
    let p = FakePlatform::from_facts(&facts);

    let tcp = p.sockets(&SocketQuery::default()).unwrap();
    assert_eq!(tcp.len(), 2, "TCP only, IPv4 and IPv6");
    let udp_5353 = p
        .sockets(&SocketQuery {
            tcp: false,
            udp: true,
            port: Some(5353),
        })
        .unwrap();
    assert_eq!(udp_5353.len(), 1);
    let on_5000 = p
        .sockets(&SocketQuery {
            tcp: true,
            udp: true,
            port: Some(5000),
        })
        .unwrap();
    assert_eq!(on_5000.len(), 2);

    assert_eq!(p.process_table().unwrap(), facts.table);
    assert_eq!(p.process(18244, Detail::Why), facts.processes[0]);
    assert_eq!(p.process(18244, Detail::Basic).cwd, None);
    assert_eq!(
        p.process(4100, Detail::Why),
        ProcessInfo::unavailable(4100, Detail::Why, Reason::Exited)
    );
    assert_eq!(p.findings(5000, Proto::Tcp, &facts), facts.findings);
}

#[test]
fn fake_platform_signals_only_a_verified_identity() {
    let facts = sample_facts();
    let mut p = FakePlatform::from_facts(&facts);
    let dotnet = facts.table.get(18244).unwrap().id().unwrap();

    let reused = ProcId {
        started_ms: dotnet.started_ms + 1,
        ..dotnet
    };
    assert_eq!(p.signal(reused, Signal::Term), Err(KillError::Gone));
    let unknown = ProcId {
        pid: 1,
        started_ms: 0,
    };
    assert_eq!(p.signal(unknown, Signal::Kill), Err(KillError::Gone));
    assert!(p.sent().is_empty());

    assert_eq!(
        p.signal(dotnet, Signal::Term),
        Ok(Signalled {
            target: dotnet,
            signal: Signal::Term
        })
    );
    assert_eq!(p.sent().len(), 1);

    p.signal_errors.push((
        9120,
        KillError::Unavailable {
            reason: Reason::OtherUser,
        },
    ));
    let pwsh = facts.table.get(9120).unwrap().id().unwrap();
    assert_eq!(
        p.signal(pwsh, Signal::Kill),
        Err(KillError::Unavailable {
            reason: Reason::OtherUser
        })
    );
    assert_eq!(p.sent().len(), 1);
}

#[test]
fn fake_platform_query_errors() {
    let p = FakePlatform {
        sockets_error: Some(PortsError::new(Reason::QueryFailed)),
        table_error: Some(PortsError::new(Reason::NeedsRoot)),
        ..FakePlatform::default()
    };
    assert_eq!(
        p.sockets(&SocketQuery::default()),
        Err(PortsError::new(Reason::QueryFailed))
    );
    assert_eq!(p.process_table(), Err(PortsError::new(Reason::NeedsRoot)));
}

#[test]
fn platform_is_object_safe_and_shareable() {
    fn shareable<T: Send + Sync + ?Sized>() {}
    shareable::<dyn Platform>();
    let boxed: Box<dyn Platform> = Box::new(sys::native());
    assert_eq!(boxed.process(1, Detail::Basic).pid, 1);
}

#[test]
fn owner_started_after_the_socket_is_a_reused_pid() {
    let created = Field::Value(1_764_700_000_000);
    let started = |ms: i64| Field::Value(1_764_700_000_000 + ms);
    // A hand-built Windows row: the process behind the PID started a minute
    // after the socket, so it can't have created it.
    assert_eq!(pid_reused(&created, &started(60_000)), Field::Value(true));
    // The owner started first, as a socket's creator always does.
    assert_eq!(pid_reused(&created, &started(-5_000)), Field::Value(false));
    // Within the slack of the 15.6 ms clock both times come from.
    assert_eq!(
        pid_reused(&created, &started(PID_REUSE_SLACK_MS)),
        Field::Value(false)
    );
    assert_eq!(
        pid_reused(&created, &started(PID_REUSE_SLACK_MS + 1)),
        Field::Value(true)
    );
}

#[test]
fn owner_verification_keeps_the_reason_it_could_not_check() {
    let created = Field::Value(1_764_700_000_000);
    let unreadable = Field::Unavailable(Reason::NeedsElevation);
    assert_eq!(
        pid_reused(&created, &unreadable),
        Field::Unavailable(Reason::NeedsElevation)
    );
    assert_eq!(
        pid_reused(&Field::Unavailable(Reason::NotSupported), &Field::Value(0)),
        Field::Unavailable(Reason::NotSupported)
    );
}
