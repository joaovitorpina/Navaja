//! Spike S4.3a's throwaway check (docs/spikes.md, S4.3): for each supervised
//! server the `s4-3` job started and captured with `cargo xtask
//! capture-ports`, does `explain` choose the topmost socket holder as its
//! holder (R, which the kill takes), and name the supervisor above it?
//!
//! Only `spikes.yml`'s `s4-3` job uses it (`scripts/spikes/s4-3.sh` and
//! `s4-3.ps1`). It is `#[ignore]`d, so `cargo nextest run` never starts it,
//! and it is deleted with the job (its `Lifetime:` line).
//!
//! Input, from the environment:
//! - `S4_3_ROWS`: a tab-separated file, one row per server: label, the
//!   fixture's path, the server's PID (it writes its own), the supervisor's
//!   PID (`-` for none), which of the two should be the holder (`server` or
//!   `supervisor`), the expected fix (`kill`, `stop_unit` or
//!   `stop_pm2_app`), the systemd unit the fix should stop (`-` for none),
//!   the PIDs the OS's own tool lists on the port (comma-separated, `-` when
//!   it listed none), and a note.
//! - `S4_3_OUT`: the JSON file to write; a Markdown table goes beside it
//!   (`.md`), and the why text of every row beside that (`-why.txt`).
//!
//! A row passes when the holder is the expected one, the supervisor is named
//! (in the holder's chain within the four processes the why text shows, or
//! as the holder itself), and the fix and unit are the expected ones. A row
//! that fails is a result, not a failed test: the test fails only when it
//! can't read its input or write its output.

use std::fmt::Write as _;
use std::path::Path;
use std::{env, fs};

use navaja_ports::explain::{Explanation, Fix, explain};
use navaja_ports::render::why_text;
use navaja_ports::{Facts, Field};
use serde::Serialize;

/// The why text shows the holder and the three processes above it.
const SHOWN_LINKS: usize = 4;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    label: String,
    fixture: String,
    server_pid: u32,
    supervisor_pid: Option<u32>,
    expected_holder: String,
    expected_fix: String,
    expected_unit: Option<String>,
    os_holders: Vec<u32>,
    note: String,
    /// The holder `explain` chose.
    holder_pid: Option<u32>,
    /// Its parent chain, oldest first, as `name (PID)`.
    chain: Vec<String>,
    also_held_by: Vec<String>,
    unit: Option<String>,
    fix: String,
    holder_ok: bool,
    supervisor_named: bool,
    supervisor_shown: bool,
    fix_ok: bool,
    pass: bool,
}

fn pid(text: &str) -> Option<u32> {
    if text == "-" {
        None
    } else {
        Some(
            text.parse()
                .unwrap_or_else(|e| panic!("not a PID: {text:?}: {e}")),
        )
    }
}

fn name(field: &Field<String>) -> String {
    match field {
        Field::Value(name) => name.clone(),
        Field::Unavailable(reason) => format!("({reason:?})"),
    }
}

fn fix_name(fix: &Fix) -> String {
    match fix {
        Fix::Nothing => "nothing".into(),
        Fix::Kill => "kill".into(),
        Fix::KillElevated { reason } => format!("kill_elevated ({reason:?})"),
        Fix::StopUnit { .. } => "stop_unit".into(),
        Fix::StopPm2App => "stop_pm2_app".into(),
        Fix::Unavailable { reason } => format!("unavailable ({reason:?})"),
    }
}

fn check(cols: &[&str], root: &Path) -> (Row, String) {
    let [
        label,
        fixture,
        server,
        supervisor,
        holder,
        fix,
        unit,
        os_holders,
        note,
    ] = cols
    else {
        panic!("a row needs 9 tab-separated columns: {cols:?}");
    };
    let path = root.join(fixture);
    let json =
        fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
    let facts: Facts =
        serde_json::from_str(&json).unwrap_or_else(|e| panic!("parsing {}: {e}", path.display()));
    let e: Explanation = explain(&facts);
    let why = why_text(&e, "pd");

    let server_pid = pid(server).expect("the server's PID");
    let supervisor_pid = pid(supervisor);
    let expected_r = match *holder {
        "server" => Some(server_pid),
        "supervisor" => supervisor_pid,
        other => panic!("holder must be server or supervisor: {other:?}"),
    };

    let holder_pid = e.holder.as_ref().and_then(|h| h.pid.value().copied());
    let links = match e.holder.as_ref().map(|h| &h.launched_by) {
        Some(Field::Value(chain)) => chain.links.clone(),
        _ => Vec::new(),
    };
    let chain: Vec<String> = links
        .iter()
        .map(|l| format!("{} ({})", name(&l.name), l.pid))
        .collect();
    let shown: Vec<u32> = links
        .iter()
        .rev()
        .take(SHOWN_LINKS)
        .map(|l| l.pid)
        .collect();
    let (supervisor_named, supervisor_shown) = match supervisor_pid {
        None => (true, true),
        Some(s) if holder_pid == Some(s) => (true, true),
        Some(s) => (links.iter().any(|l| l.pid == s), shown.contains(&s)),
    };
    let held_unit = e.holder.as_ref().and_then(|h| h.unit.as_ref());
    let expected_unit = (*unit != "-").then(|| (*unit).to_owned());
    // The unit counts only as the fix: a holder deeper in a unit (a CI
    // runner's agent) still names it, with the fix `kill`.
    let fix_ok = fix_name(&e.fix) == *fix
        && match &e.fix {
            Fix::StopUnit { unit } => Some(&unit.name) == expected_unit.as_ref(),
            _ => expected_unit.is_none(),
        };
    let holder_ok = holder_pid.is_some() && holder_pid == expected_r;
    let also_held_by = e
        .also_held_by
        .iter()
        .map(|h| match h.pid.value() {
            Some(p) => format!("{} ({p})", name(&h.name)),
            None => format!("{:?}", h.pid),
        })
        .collect();
    let os_holders = if *os_holders == "-" {
        Vec::new()
    } else {
        os_holders.split(',').filter_map(pid).collect()
    };
    let row = Row {
        label: (*label).to_owned(),
        fixture: (*fixture).to_owned(),
        server_pid,
        supervisor_pid,
        expected_holder: (*holder).to_owned(),
        expected_fix: (*fix).to_owned(),
        expected_unit,
        os_holders,
        note: (*note).to_owned(),
        holder_pid,
        chain,
        also_held_by,
        unit: held_unit.map(|u| u.name.clone()),
        fix: fix_name(&e.fix),
        holder_ok,
        supervisor_named,
        supervisor_shown,
        fix_ok,
        pass: holder_ok && supervisor_named && supervisor_shown && fix_ok,
    };
    (row, why)
}

fn mark(pid: u32, row: &Row) -> &'static str {
    if Some(pid) == row.supervisor_pid {
        " **S**"
    } else if pid == row.server_pid {
        " **srv**"
    } else {
        ""
    }
}

/// The name the chain shows for a PID.
fn shown_as(row: &Row, pid: u32) -> String {
    let suffix = format!(" ({pid})");
    row.chain
        .iter()
        .find_map(|link| link.strip_suffix(&suffix))
        .unwrap_or("?")
        .to_owned()
}

fn table(rows: &[Row]) -> String {
    let mut md = String::from(
        "| Row | Process tree (explain's chain, holder last) | OS's holders | Holder explain chose | Supervisor named | Fix | Result |\n\
         |---|---|---|---|---|---|---|\n",
    );
    for row in rows {
        let tree = row
            .chain
            .iter()
            .map(|link| {
                let p: u32 = link
                    .rsplit_once('(')
                    .and_then(|(_, p)| p.trim_end_matches(')').parse().ok())
                    .unwrap_or(0);
                format!("{link}{}", mark(p, row))
            })
            .collect::<Vec<_>>()
            .join(" > ");
        let holders = if row.os_holders.is_empty() {
            "-".to_owned()
        } else {
            row.os_holders
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        let holder = match row.holder_pid {
            Some(p) => format!("{p}{}", if row.holder_ok { "" } else { " (wrong)" }),
            None => "none".into(),
        };
        let supervisor = match row.supervisor_pid {
            None => "none expected".to_owned(),
            Some(s) if row.holder_pid == Some(s) => format!("{s}, the holder itself"),
            Some(s) if row.supervisor_shown => {
                format!("{s} as `{}`, in the chain", shown_as(row, s))
            }
            Some(s) if row.supervisor_named => {
                format!("{s} as `{}`, in the chain but not shown", shown_as(row, s))
            }
            Some(s) => format!("{s} missing"),
        };
        let fix = match &row.unit {
            Some(unit) => format!("{} (unit {unit})", row.fix),
            None => row.fix.clone(),
        };
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {} | {} | {} |",
            row.label,
            if tree.is_empty() { "-".into() } else { tree },
            holders,
            holder,
            supervisor,
            fix,
            if row.pass { "PASS" } else { "FAIL" },
        );
    }
    md
}

#[test]
#[ignore = "spike S4.3a: run only by spikes.yml's s4-3 job"]
fn s4_3_check() {
    let rows_path = env::var("S4_3_ROWS").expect("S4_3_ROWS names the rows file");
    let out = env::var("S4_3_OUT").expect("S4_3_OUT names the JSON file to write");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let text = fs::read_to_string(&rows_path).expect("the rows file");
    let mut rows = Vec::new();
    let mut whys = String::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let cols: Vec<&str> = line.split('\t').collect();
        let (row, why) = check(&cols, &root);
        let _ = writeln!(whys, "== {} ({})\n{why}", row.label, row.fixture);
        rows.push(row);
    }
    assert!(!rows.is_empty(), "no rows in {rows_path}");
    let md = table(&rows);
    let json = serde_json::to_string_pretty(&rows).expect("rows serialise");
    fs::write(&out, json + "\n").expect("writing the JSON");
    let stem = out.trim_end_matches(".json");
    fs::write(format!("{stem}.md"), &md).expect("writing the table");
    fs::write(format!("{stem}-why.txt"), &whys).expect("writing the why texts");
}
