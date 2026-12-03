use std::path::Path;

use navaja_ports::explain::explain;
use navaja_ports::{Facts, Field, ProcessInfo, ProcessRow, ProcessTable, Proto, Reason, Socket};

use super::*;

fn s(text: &str) -> String {
    text.to_owned()
}

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|a| s(a)).collect()
}

fn process(pid: u32, user: &str, cmdline: Field<Vec<String>>) -> ProcessInfo {
    ProcessInfo {
        pid,
        started_ms: Field::Value(1_000),
        name: Field::Value(s("node")),
        exe: Field::Value(s("/home/jo/.nvm/versions/node/v24/bin/node")),
        cmdline,
        user: Field::Value(s(user)),
        cwd: Some(Field::Value(s("/home/jo/src/shop"))),
    }
}

/// Unix facts with a holder, its parent and an unreadable command line.
fn unix_facts() -> Facts {
    Facts {
        port: 3000,
        proto: Proto::Tcp,
        now_ms: 2_000,
        sockets: Vec::new(),
        table: ProcessTable {
            taken_ms: 2_000,
            rows: vec![ProcessRow {
                pid: 10,
                ppid: Some(1),
                started_ms: Field::Value(900),
                image: Field::Value(s("/home/jo/.cargo/bin/watch")),
            }],
        },
        processes: vec![
            process(
                11,
                "jo",
                Field::Value(args(&[
                    "/home/jo/.nvm/versions/node/v24/bin/node",
                    "server.js",
                    "--token=ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "--config",
                    "/home/jo/shop.toml",
                    "",
                ])),
            ),
            process(
                10,
                "postgres",
                Field::Value(args(&["watch", "-x", "run", "/home/joan/x"])),
            ),
            process(12, "jo", Field::Value(args(&["sh"]))),
            process(13, "jo", Field::Unavailable(Reason::NeedsRoot)),
        ],
        findings: Vec::new(),
    }
}

fn jo() -> Accounts {
    Accounts {
        names: vec![s("jo")],
        homes: vec![s("/home/jo")],
        hosts: Vec::new(),
        ignore_case: false,
    }
}

fn cmdlines(facts: &Facts) -> Vec<Option<Vec<String>>> {
    facts
        .processes
        .iter()
        .map(|p| p.cmdline.value().cloned())
        .collect()
}

#[test]
fn without_the_flag_every_argument_of_every_command_line_is_replaced() {
    let before = unix_facts();
    let after = redact(
        before.clone(),
        &Redaction {
            args: true,
            accounts: Accounts::default(),
        },
    );
    let mut replaced = 0;
    for (old, new) in before.processes.iter().zip(&after.processes) {
        match (&old.cmdline, &new.cmdline) {
            (Field::Value(old), Field::Value(new)) => {
                assert_eq!(old.len(), new.len(), "same number of arguments");
                assert_eq!(old[0], new[0], "the program is kept");
                for arg in &new[1..] {
                    assert_eq!(arg, REDACTED_ARG);
                    replaced += 1;
                }
            }
            (old, new) => assert_eq!(old, new, "an unavailable command line stays so"),
        }
    }
    assert_eq!(
        replaced, 8,
        "every argument after a program, empty ones too"
    );
    let json = serde_json::to_string(&after).unwrap();
    for secret in ["ghp_", "server.js", "shop.toml", "\"run\""] {
        assert!(!json.contains(secret), "{secret} left in {json}");
    }
}

#[test]
fn the_parse_defaults_redact_arguments_and_the_account() {
    let options = parse(&[s("3000")]).unwrap();
    assert_eq!(
        options,
        Options {
            port: 3000,
            proto: Proto::Tcp,
            label: None,
            keep_args: false,
            keep_user: false,
        }
    );
    let options = parse(&args(&["--udp", "5353", "--name", "mdns", "--keep-args"])).unwrap();
    assert_eq!(options.proto, Proto::Udp);
    assert_eq!(options.label.as_deref(), Some("mdns"));
    assert!(options.keep_args && !options.keep_user);
    assert!(parse(&[]).is_err());
    assert!(parse(&[s("0")]).is_err());
    assert!(parse(&[s("70000")]).is_err());
    assert!(parse(&args(&["80", "--name", "Bad/Name"])).is_err());
    assert!(parse(&args(&["80", "81"])).is_err());
}

#[test]
fn keep_args_keeps_them_but_still_redacts_the_home_directory() {
    let after = redact(
        unix_facts(),
        &Redaction {
            args: false,
            accounts: jo(),
        },
    );
    assert_eq!(
        cmdlines(&after)[0].as_deref().unwrap(),
        args(&[
            "~/.nvm/versions/node/v24/bin/node",
            "server.js",
            "--token=ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--config",
            "~/shop.toml",
            "",
        ])
    );
    // Another user's path that merely starts with the same letters.
    assert_eq!(
        cmdlines(&after)[1].as_deref().unwrap(),
        args(&["watch", "-x", "run", "/home/joan/x"])
    );
}

#[test]
fn the_account_reads_user_and_its_home_reads_tilde() {
    let after = redact(
        unix_facts(),
        &Redaction {
            args: true,
            accounts: jo(),
        },
    );
    let holder = &after.processes[0];
    assert_eq!(holder.user, Field::Value(s(REDACTED_USER)));
    assert_eq!(
        holder.exe,
        Field::Value(s("~/.nvm/versions/node/v24/bin/node"))
    );
    assert_eq!(holder.cwd, Some(Field::Value(s("~/src/shop"))));
    assert_eq!(
        after.table.rows[0].image,
        Field::Value(s("~/.cargo/bin/watch"))
    );
    // Other accounts keep their names.
    assert_eq!(after.processes[1].user, Field::Value(s("postgres")));
    let json = serde_json::to_string(&after).unwrap();
    assert!(!json.contains("/home/jo/"), "{json}");
    assert!(!json.contains("\"jo\""), "{json}");
}

#[test]
fn windows_names_hide_the_machine_and_compare_paths_ignoring_case() {
    let accounts = Accounts {
        names: vec![s("DESKTOP-7Q2\\Jo")],
        homes: vec![s("C:\\Users\\Jo")],
        hosts: vec![s("DESKTOP-7Q2")],
        ignore_case: true,
    };
    assert_eq!(accounts.user("DESKTOP-7Q2\\Jo"), "HOST\\user");
    assert_eq!(accounts.user("desktop-7q2\\backup"), "HOST\\backup");
    assert_eq!(
        accounts.user("NT AUTHORITY\\SYSTEM"),
        "NT AUTHORITY\\SYSTEM"
    );
    assert_eq!(
        accounts.paths("c:\\users\\jo\\AppData\\Local\\Programs\\Code.exe"),
        "~\\AppData\\Local\\Programs\\Code.exe"
    );
    assert_eq!(
        accounts.paths("\"C:\\Users\\Jo\" and C:\\Users\\Joan"),
        "\"~\" and C:\\Users\\Joan"
    );
}

#[test]
fn a_root_home_is_never_redacted() {
    let mut accounts = Accounts::default();
    accounts.add_home("/");
    accounts.add_home("C:\\");
    accounts.add_home("/home/jo/");
    assert_eq!(accounts.homes, vec![s("/home/jo")]);
    assert!(is_system_account("root"));
    assert!(is_system_account("NT AUTHORITY\\SYSTEM"));
    assert!(!is_system_account("jo"));
}

fn brief() -> Facts {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../crates/navaja-ports/tests/golden/brief-why-5000/facts.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn trimming_keeps_the_holders_chains_and_the_same_explanation() {
    let mut full = brief();
    // Unrelated processes, which the trimmed table drops.
    for pid in [70_001, 70_002] {
        full.table.rows.push(ProcessRow {
            pid,
            ppid: Some(1),
            started_ms: Field::Value(1),
            image: Field::Value(s("C:\\Users\\dev\\secret-project\\tool.exe")),
        });
    }
    let trimmed = trim_table(&full);
    assert_eq!(explain(&trimmed), explain(&full));
    let kept: Vec<u32> = trimmed.table.rows.iter().map(|r| r.pid).collect();
    assert!(
        !kept.contains(&70_001) && !kept.contains(&70_002),
        "{kept:?}"
    );
    assert!(kept.contains(&18_244), "the holder: {kept:?}");
}

#[test]
fn trimming_keeps_the_parent_that_ended_a_chain() {
    // The holder's parent number now names a later process: the chain ends
    // there, and explain needs that row to know why.
    let facts = Facts {
        port: 8080,
        proto: Proto::Tcp,
        now_ms: 10_000,
        sockets: vec![Socket {
            proto: Proto::Tcp,
            family: navaja_ports::Family::V4,
            local_addr: "127.0.0.1".parse().unwrap(),
            local_port: 8080,
            pid: Field::Value(20),
            uid: Field::Value(1000),
            created_ms: Field::Unavailable(Reason::NotSupported),
            pid_reused: Field::Unavailable(Reason::NotSupported),
        }],
        table: ProcessTable {
            taken_ms: 10_000,
            rows: vec![
                ProcessRow {
                    pid: 20,
                    ppid: Some(5),
                    started_ms: Field::Value(1_000),
                    image: Field::Value(s("/usr/bin/python3")),
                },
                ProcessRow {
                    pid: 5,
                    ppid: Some(1),
                    started_ms: Field::Value(5_000),
                    image: Field::Value(s("/usr/bin/bash")),
                },
                ProcessRow {
                    pid: 6,
                    ppid: Some(1),
                    started_ms: Field::Value(5_000),
                    image: Field::Value(s("/usr/bin/bash")),
                },
            ],
        },
        processes: vec![process(20, "jo", Field::Value(args(&["python3"])))],
        findings: Vec::new(),
    };
    let trimmed = trim_table(&facts);
    let kept: Vec<u32> = trimmed.table.rows.iter().map(|r| r.pid).collect();
    assert_eq!(kept, vec![20, 5]);
    assert_eq!(explain(&trimmed), explain(&facts));
}
