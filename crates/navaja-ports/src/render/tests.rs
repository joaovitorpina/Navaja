use super::{CHAIN_SHOWN, uptime, why_text};
use crate::explain::{Chain, ChainLink, Explanation, Fix, Holder, Unit};
use crate::*;

fn holder(pid: u32, name: &str) -> Holder {
    Holder {
        pid: Field::Value(pid),
        uid: Field::Value(1000),
        pid_reused: false,
        name: Field::Value(name.into()),
        user: Field::Value("dev".into()),
        started_ms: Field::Value(0),
        uptime_ms: Field::Value(45_000),
        cwd: Field::Value("/home/dev".into()),
        command: Field::Value(vec![name.into()]),
        launched_by: Field::Value(Chain {
            links: vec![
                ChainLink {
                    pid: 1,
                    name: Field::Value("bash".into()),
                },
                ChainLink {
                    pid,
                    name: Field::Value(name.into()),
                },
            ],
            end: ChainEnd::NoParent,
        }),
        unit: None,
    }
}

fn explanation(holder: Holder, fix: Fix) -> Explanation {
    Explanation {
        port: 4000,
        proto: Proto::Tcp,
        holder: Some(holder),
        also_held_by: Vec::new(),
        fix,
    }
}

#[test]
fn uptimes_show_their_two_largest_units() {
    assert_eq!(uptime(0), "0s");
    assert_eq!(uptime(-5_000), "0s");
    assert_eq!(uptime(45_999), "45s");
    assert_eq!(uptime(14 * 60_000 + 5_000), "14m 5s");
    assert_eq!(uptime((2 * 3600 + 14 * 60 + 59) * 1000), "2h 14m");
    assert_eq!(uptime(2 * 3_600_000), "2h");
    assert_eq!(uptime((3 * 86_400 + 2 * 3600) * 1000), "3d 2h");
}

#[test]
fn the_prefix_comes_before_kill() {
    let text = why_text(&explanation(holder(9, "mix"), Fix::Kill), "Kill:");
    assert!(
        text.ends_with("\n\nTo free it:  Kill: kill 4000\n"),
        "{text}"
    );
}

#[test]
fn a_udp_port_with_nothing_bound_says_so() {
    let e = Explanation {
        port: 53,
        proto: Proto::Udp,
        holder: None,
        also_held_by: Vec::new(),
        fix: Fix::Nothing,
    };
    assert_eq!(why_text(&e, "pd"), "Port 53 (UDP) has no bound socket.\n");
}

#[test]
fn unavailable_name_and_uptime_show_their_reasons() {
    let mut h = holder(9, "x");
    h.name = Field::Unavailable(Reason::OtherUser);
    h.uptime_ms = Field::Unavailable(Reason::NeedsElevation);
    let text = why_text(&explanation(h, Fix::Kill), "pd");
    assert!(
        text.starts_with(
            "Port 4000 (TCP) is held by PID 9 (name unavailable: owned by another user), \
             uptime unavailable (needs administrator rights)\n"
        ),
        "{text}"
    );
}

#[test]
fn a_long_chain_shows_its_nearest_processes() {
    let mut h = holder(9, "node");
    let links = (1..=7)
        .map(|pid| ChainLink {
            pid,
            name: Field::Value(format!("p{pid}")),
        })
        .collect::<Vec<_>>();
    assert!(links.len() > CHAIN_SHOWN);
    h.launched_by = Field::Value(Chain {
        links,
        end: ChainEnd::NoParent,
    });
    let text = why_text(&explanation(h, Fix::Kill), "pd");
    assert!(
        text.contains("\n  launched by   ... > p4 > p5 > p6 > p7\n"),
        "{text}"
    );
}

#[test]
fn a_chain_of_only_the_holder_says_why() {
    let mut h = holder(9, "node");
    h.launched_by = Field::Value(Chain {
        links: vec![ChainLink {
            pid: 9,
            name: Field::Value("node".into()),
        }],
        end: ChainEnd::ParentGone { ppid: 7 },
    });
    let text = why_text(&explanation(h, Fix::Kill), "pd");
    assert!(
        text.contains("\n  launched by   unavailable (parent PID 7 has exited)\n"),
        "{text}"
    );
}

#[test]
fn arguments_with_spaces_are_quoted_and_an_empty_command_says_so() {
    let mut h = holder(9, "dotnet.exe");
    h.command = Field::Value(vec![
        r"C:\Program Files\dotnet\dotnet.exe".into(),
        "run".into(),
        String::new(),
    ]);
    let text = why_text(&explanation(h.clone(), Fix::Kill), "pd");
    assert!(
        text.contains(r#"  command       "C:\Program Files\dotnet\dotnet.exe" run """#),
        "{text}"
    );
    h.command = Field::Value(Vec::new());
    let text = why_text(&explanation(h, Fix::Kill), "pd");
    assert!(
        text.contains("  command       none (empty command line)\n"),
        "{text}"
    );
}

#[test]
fn a_user_unit_fix_uses_systemctl_user() {
    let unit = Unit {
        name: "web.service".into(),
        scope: UnitScope::User,
    };
    let mut h = holder(9, "node");
    h.unit = Some(unit.clone());
    let text = why_text(&explanation(h, Fix::StopUnit { unit }), "pd");
    assert!(text.contains("\n  systemd unit  web.service\n"), "{text}");
    assert!(
        text.ends_with("To free it:  systemctl --user stop web.service\n"),
        "{text}"
    );
}

#[test]
fn pm2s_daemon_is_stopped_with_pm2_not_killed() {
    let text = why_text(&explanation(holder(9, "node"), Fix::StopPm2App), "pd");
    assert!(
        text.ends_with(
            "To free it:  pm2 stop <app> (pm2 ls lists the apps; killing pm2's daemon stops them all)\n"
        ),
        "{text}"
    );
    assert!(!text.contains("pd kill"), "{text}");
}

#[test]
fn a_reused_pid_and_an_elevated_kill_read_plainly() {
    let mut h = holder(18244, "dotnet.exe");
    h.pid_reused = true;
    let text = why_text(
        &explanation(
            h,
            Fix::Unavailable {
                reason: Reason::Exited,
            },
        ),
        "pd",
    );
    assert!(
        text.starts_with(
            "Port 4000 (TCP) is held by an exited process that had PID 18244 \
             (the PID now names a later process)\n"
        ),
        "{text}"
    );
    assert!(
        text.ends_with("To free it:  not possible from here (the process exited)\n"),
        "{text}"
    );

    let text = why_text(
        &explanation(
            holder(5, "svc"),
            Fix::KillElevated {
                reason: Reason::NeedsElevation,
            },
        ),
        "pd",
    );
    assert!(
        text.ends_with("To free it:  pd kill 4000, as an administrator\n"),
        "{text}"
    );
}

#[test]
fn many_other_holders_are_counted_past_the_first_five() {
    let mut e = explanation(holder(1, "master"), Fix::Kill);
    e.also_held_by = (2..=8).map(|pid| holder(pid, "worker")).collect();
    let text = why_text(&e, "pd");
    assert!(
        text.contains(
            "\n  also held by  worker (PID 2), worker (PID 3), worker (PID 4), \
             worker (PID 5), worker (PID 6), and 2 more\n"
        ),
        "{text}"
    );
}
