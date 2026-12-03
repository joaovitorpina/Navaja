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
//!   `supervisor`), the expected fix (`kill` or `stop_unit`), the systemd
//!   unit the fix should stop (`-` for none), the PIDs the OS's own tool lists on the
//!   port (comma-separated, `-` when it listed none), and a note.
//! - `S4_3_OUT`: the JSON file to write; a Markdown table goes beside it
//!   (`.md`), and the why text of every row beside that (`-why.txt`).
//!
//! A row passes when the holder is the expected one, the supervisor is named
//! (in the holder's chain within the four processes the why text shows, or
//! as the holder itself), and the fix and unit are the expected ones. A row
//! that fails is a result, not a failed test: the test fails only when it
//! can't read its input or write its output.
//!
//! S4.3b (#89) adds two more `#[ignore]`d tests. `s4_3b_kill` plans and
//! carries out the kill of one port as Navaja would (`plan_kill`, then
//! `kill`), then watches the port and R's ancestors; the job runs it once
//! per row, right after the capture. `s4_3b_table` turns its lines into the
//! table. Their input and the rule are on each.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, fs};

use navaja_ports::explain::{Explanation, Fix, explain};
use navaja_ports::gather::{chain, gather};
use navaja_ports::kill::{KillPlan, NavajaProcess, Refusal, kill, plan_kill};
use navaja_ports::render::why_text;
use navaja_ports::sys::native;
use navaja_ports::{Facts, Field, Platform, ProcId, Proto};
use serde::{Deserialize, Serialize};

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

/// One process on R's parent chain, and whether it ran after the kill.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ancestor {
    pid: u32,
    name: String,
    /// The supervisor, or the job's shell when the supervisor is R: it and
    /// every process above it must still run. Launchers and shells between
    /// it and R may end with their child, and are only recorded. With
    /// neither on the chain, every ancestor must still run.
    must_live: bool,
    alive_after_kill: bool,
    alive_after_watch: bool,
}

/// What the port did after the kill.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Respawn {
    /// Time from the kill's return until a holder showed up again.
    after_ms: u64,
    pid: Option<u32>,
    name: String,
    /// Its chain, nearest first, as `name (PID)`, four at most.
    chain: Vec<String>,
    /// Whether the supervisor is on that chain.
    under_supervisor: bool,
}

/// One row of S4.3b: the plan, the kill and what followed.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct KillRow {
    label: String,
    port: u16,
    proto: Proto,
    supervisor_pid: Option<u32>,
    shell_pid: Option<u32>,
    /// `kill`, or `systemd_unit` for a holder that heads its unit.
    expected: String,
    root: Option<u32>,
    /// `name (PID) role`, deepest first.
    targets: Vec<String>,
    /// The respawners the plan names, `kind (PID)`, with `holds` when R.
    supervisors: Vec<String>,
    unit: Option<String>,
    refusals: Vec<String>,
    /// Whether `kill` ran; it doesn't for a refused plan.
    killed_run: bool,
    kill_error: Option<String>,
    kill_ms: u64,
    /// `PID signal` for each target that ended.
    killed: Vec<String>,
    survivors: Vec<u32>,
    failed: Vec<String>,
    gone: Vec<u32>,
    /// The kill's own rescan.
    port_free: Option<bool>,
    held_by: Vec<String>,
    ancestors: Vec<Ancestor>,
    watch_ms: u64,
    respawn: Option<Respawn>,
    /// Whether the port was free when the watch ended.
    free_after_watch: bool,
    /// Filled in by the job for a refused unit: whether its stop freed the
    /// port (`s4_3b_table` reads `S4_3B_STOPS`).
    #[serde(default)]
    unit_stop_freed: Option<bool>,
    plan_ok: bool,
    port_ok: bool,
    ancestors_ok: bool,
    pass: bool,
}

fn env_pid(key: &str) -> Option<u32> {
    env::var(key).ok().as_deref().and_then(pid)
}

fn tag<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::Object(map)) => map
            .get("kind")
            .and_then(|k| k.as_str())
            .unwrap_or("?")
            .to_owned(),
        Ok(serde_json::Value::String(s)) => s,
        _ => "?".to_owned(),
    }
}

/// A process's name as the snapshot has it: `ProcessInfo`'s, or the image's
/// file name.
fn proc_name(facts: &Facts, pid: u32) -> String {
    if let Some(Field::Value(n)) = facts
        .processes
        .iter()
        .find(|p| p.pid == pid)
        .map(|p| &p.name)
    {
        return n.clone();
    }
    match facts.table.get(pid).map(|r| &r.image) {
        Some(Field::Value(image)) => image.rsplit(['/', '\\']).next().unwrap_or(image).to_owned(),
        _ => "?".to_owned(),
    }
}

fn holder_field(f: &Field<u32>) -> String {
    match f {
        Field::Value(p) => p.to_string(),
        Field::Unavailable(r) => format!("({r:?})"),
    }
}

/// Plans and carries out the kill of `S4_3B_PORT` as Navaja would, then
/// watches the port and R's ancestors for `S4_3B_WATCH_MS` (default 10 s),
/// and appends one JSON line to `S4_3B_OUT`.
///
/// Input, from the environment: `S4_3B_ROW` (the row's label),
/// `S4_3B_PORT`, `S4_3B_PROTO` (`tcp` or `udp`, default `tcp`),
/// `S4_3B_SUPERVISOR` (its PID, `-` for none), `S4_3B_SHELL` (the job's
/// shell that started the row, `-` when it isn't an ancestor), and
/// `S4_3B_EXPECT` (`kill`, or `systemd_unit` for a holder that heads its
/// unit, default `kill`).
///
/// The rule (docs/spikes.md, S4.3, PASS if (S4.3b)): the plan is the
/// expected one and names no ancestor of R as a target; for a kill, no
/// target survives or fails, and at the kill's rescan no target holds the
/// port and nothing else does unless it was started again under the
/// supervisor; the supervisor (or, when the supervisor is R, the job's
/// shell) and every process above it still run after the kill and after the
/// watch. A server started again is recorded, and fails nothing.
///
/// This test kills: only ever the tree the job started on its port.
#[test]
#[ignore = "spike S4.3b: run only by spikes.yml's s4-3 job"]
fn s4_3b_kill() {
    let label = env::var("S4_3B_ROW").expect("S4_3B_ROW names the row");
    let port: u16 = env::var("S4_3B_PORT")
        .expect("S4_3B_PORT")
        .parse()
        .expect("a port");
    let proto = match env::var("S4_3B_PROTO").as_deref() {
        Ok("udp") => Proto::Udp,
        _ => Proto::Tcp,
    };
    let supervisor_pid = env_pid("S4_3B_SUPERVISOR");
    let shell_pid = env_pid("S4_3B_SHELL");
    let expected = env::var("S4_3B_EXPECT").unwrap_or_else(|_| "kill".into());
    let watch = Duration::from_millis(
        env::var("S4_3B_WATCH_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10_000),
    );
    let out = env::var("S4_3B_OUT").expect("S4_3B_OUT names the JSON lines file");

    let platform = native();
    let navaja = NavajaProcess::current();
    let facts = gather(&platform, port, proto).expect("gather");
    let plan: KillPlan = plan_kill(&facts, &navaja);

    // R's ancestors, nearest first: from the root, or from an heir.
    let r = plan
        .root
        .map(|id| id.pid)
        .or_else(|| plan.targets.last().map(|t| t.id.pid))
        .or_else(|| explain(&facts).holder.and_then(|h| h.pid.value().copied()));
    let above: Vec<u32> = r
        .map(|r| chain(&facts.table, r).into_iter().skip(1).collect())
        .unwrap_or_default();
    // The process that must live, with everything above it: the supervisor
    // when it isn't R, else the job's shell.
    let anchor = supervisor_pid
        .filter(|s| Some(*s) != r && above.contains(s))
        .or_else(|| shell_pid.filter(|s| above.contains(s)));
    let anchor_at = anchor.and_then(|a| above.iter().position(|&p| p == a));
    let ids: HashMap<u32, Option<ProcId>> = above
        .iter()
        .map(|&p| (p, facts.table.get(p).and_then(|row| row.id())))
        .collect();
    let alive = |p: u32| ids[&p].is_some_and(|id| platform.running(id));

    let targets: Vec<String> = plan
        .targets
        .iter()
        .map(|t| {
            format!(
                "{} ({}) {}",
                match &t.name {
                    Field::Value(n) => n.clone(),
                    Field::Unavailable(r) => format!("({r:?})"),
                },
                t.id.pid,
                tag(&t.role)
            )
        })
        .collect();
    let supervisors: Vec<String> = plan
        .supervisors
        .iter()
        .map(|s| {
            format!(
                "{} ({}){}",
                tag(&s.kind),
                s.pid,
                if s.holds { " holds" } else { "" }
            )
        })
        .collect();
    let refusals: Vec<String> = plan.refusals.iter().map(tag).collect();
    let target_pids: Vec<u32> = plan.targets.iter().map(|t| t.id.pid).collect();
    let plan_ok = match expected.as_str() {
        "systemd_unit" => {
            matches!(plan.refusals.as_slice(), [Refusal::SystemdUnit { .. }])
        }
        _ => !plan.is_refused() && !plan.targets.is_empty(),
    } && !above.iter().any(|p| target_pids.contains(p));

    let mut row = KillRow {
        label,
        port,
        proto,
        supervisor_pid,
        shell_pid,
        expected,
        root: plan.root.map(|id| id.pid),
        targets,
        supervisors,
        unit: plan.unit.as_ref().map(|u| u.name.clone()),
        refusals,
        killed_run: false,
        kill_error: None,
        kill_ms: 0,
        killed: Vec::new(),
        survivors: Vec::new(),
        failed: Vec::new(),
        gone: Vec::new(),
        port_free: None,
        held_by: Vec::new(),
        ancestors: Vec::new(),
        watch_ms: 0,
        respawn: None,
        free_after_watch: false,
        unit_stop_freed: None,
        plan_ok,
        port_ok: false,
        ancestors_ok: false,
        pass: false,
    };

    if !plan.is_refused() {
        let start = Instant::now();
        let result = kill(&platform, &plan, &navaja);
        row.kill_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        row.killed_run = true;
        match result {
            Ok(report) => {
                row.killed = report
                    .killed
                    .iter()
                    .map(|s| format!("{} {}", s.target.pid, tag(&s.signal)))
                    .collect();
                row.survivors = report.survivors.iter().map(|p| p.pid).collect();
                row.failed = report
                    .failed
                    .iter()
                    .map(|f| format!("{} {}", f.target.pid, f.error))
                    .collect();
                row.gone = report.gone.iter().map(|p| p.pid).collect();
                row.port_free = report.port_free.value().copied();
                row.held_by = report.held_by.iter().map(holder_field).collect();
            }
            Err(e) => row.kill_error = Some(e.to_string()),
        }
    }
    let after_kill: Vec<bool> = above.iter().map(|&p| alive(p)).collect();

    // Watch the port: does anything hold it again, and how soon?
    let watch_start = Instant::now();
    if row.killed_run {
        while watch_start.elapsed() < watch {
            if let Ok(f) = gather(&platform, port, proto)
                && let Some(socket) = f.sockets.first()
            {
                let pid = socket.pid.value().copied();
                let mut chain_text = Vec::new();
                let mut under = false;
                if let Some(p) = pid {
                    let links = chain(&f.table, p);
                    under = supervisor_pid.is_some_and(|s| links.contains(&s));
                    chain_text = links
                        .iter()
                        .take(4)
                        .map(|&l| format!("{} ({l})", proc_name(&f, l)))
                        .collect();
                }
                row.respawn = Some(Respawn {
                    after_ms: u64::try_from(watch_start.elapsed().as_millis()).unwrap_or(u64::MAX),
                    pid,
                    name: pid.map_or_else(|| "?".into(), |p| proc_name(&f, p)),
                    chain: chain_text,
                    under_supervisor: under,
                });
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // Wait out the rest, so the ancestors get the whole watch.
        if let Some(rest) = watch.checked_sub(watch_start.elapsed()) {
            std::thread::sleep(rest);
        }
        row.watch_ms = u64::try_from(watch_start.elapsed().as_millis()).unwrap_or(u64::MAX);
        row.free_after_watch = gather(&platform, port, proto).is_ok_and(|f| f.sockets.is_empty());
    }

    row.ancestors = above
        .iter()
        .enumerate()
        .map(|(i, &p)| Ancestor {
            pid: p,
            name: proc_name(&facts, p),
            // With no supervisor or shell on the chain (pm2's daemon under
            // init), every ancestor counts.
            must_live: anchor_at.is_none_or(|a| i >= a),
            alive_after_kill: after_kill[i],
            alive_after_watch: alive(p),
        })
        .collect();
    row.ancestors_ok = row
        .ancestors
        .iter()
        .filter(|a| a.must_live)
        .all(|a| a.alive_after_kill && a.alive_after_watch);
    if !row.killed_run {
        // A refused plan signals nothing: the ancestors are untouched, and
        // the job's stop of the unit decides the port.
        row.ancestors_ok = true;
    }
    // The rescan: no target holds the port, and anything that does was
    // started again under the supervisor.
    let respawned_under = row.respawn.as_ref().is_some_and(|r| r.under_supervisor);
    row.port_ok = row.killed_run
        && row.kill_error.is_none()
        && row.survivors.is_empty()
        && row.failed.is_empty()
        && row.held_by.iter().all(|h| {
            h.parse::<u32>()
                .is_ok_and(|p| !target_pids.contains(&p) && respawned_under)
        });
    row.pass = row.plan_ok && row.ancestors_ok && (row.port_ok || !row.killed_run);

    let line = serde_json::to_string(&row).expect("the row serialises");
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&out)
        .expect("opening S4_3B_OUT");
    writeln!(file, "{line}").expect("writing S4_3B_OUT");
}

/// Turns `s4_3b_kill`'s lines (`S4_3B_OUT`) into a Markdown table
/// (`S4_3B_MD`). `S4_3B_STOPS`, when set, is a tab-separated file of
/// `label` and `yes` or `no`: whether stopping a refused unit freed the port;
/// a refused row passes only with `yes`.
#[test]
#[ignore = "spike S4.3b: run only by spikes.yml's s4-3 job"]
fn s4_3b_table() {
    let lines = env::var("S4_3B_OUT").expect("S4_3B_OUT names the JSON lines file");
    let md_path = env::var("S4_3B_MD").expect("S4_3B_MD names the table to write");
    let stops: HashMap<String, bool> = env::var("S4_3B_STOPS")
        .ok()
        .and_then(|p| fs::read_to_string(p).ok())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(label, freed)| (label.to_owned(), freed.trim() == "yes"))
        .collect();
    let mut rows: Vec<KillRow> = fs::read_to_string(&lines)
        .expect("the JSON lines")
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("a row"))
        .collect();
    assert!(!rows.is_empty(), "no rows in {lines}");
    let mut md = String::from(
        "| Row | Plan (targets, deepest first) | Supervisors named | Kill | Port at the kill's rescan | Ancestors after the kill and 10 s | Started again | Result |\n\
         |---|---|---|---|---|---|---|---|\n",
    );
    for row in &mut rows {
        if !row.killed_run {
            row.unit_stop_freed = stops.get(&row.label).copied();
            row.port_ok = row.unit_stop_freed == Some(true);
            row.pass = row.plan_ok && row.port_ok;
        }
        let plan = if row.refusals.is_empty() {
            row.targets.join(", ")
        } else {
            format!(
                "refused: {}{}",
                row.refusals.join(", "),
                row.unit
                    .as_ref()
                    .map(|u| format!(" ({u})"))
                    .unwrap_or_default()
            )
        };
        let kill = if !row.killed_run {
            "not run".to_owned()
        } else if let Some(e) = &row.kill_error {
            format!("error: {e}")
        } else {
            let mut k = format!("{} ms: {}", row.kill_ms, row.killed.join(", "));
            if !row.survivors.is_empty() {
                let _ = write!(k, "; survivors {:?}", row.survivors);
            }
            if !row.failed.is_empty() {
                let _ = write!(k, "; failed {:?}", row.failed);
            }
            k
        };
        let port = if row.killed_run {
            match row.port_free {
                Some(true) => "free".to_owned(),
                Some(false) => format!("held by {}", row.held_by.join(", ")),
                None => "unknown".to_owned(),
            }
        } else {
            match row.unit_stop_freed {
                Some(true) => "free after the unit's stop".to_owned(),
                Some(false) => "held after the unit's stop".to_owned(),
                None => "unit not stopped".to_owned(),
            }
        };
        let ancestors = row
            .ancestors
            .iter()
            .take(4)
            .map(|a| {
                let state = match (a.alive_after_kill, a.alive_after_watch) {
                    (true, true) => "alive",
                    (true, false) => "ended later",
                    (false, _) => "ended",
                };
                format!(
                    "{} ({}) {state}{}",
                    a.name,
                    a.pid,
                    if a.must_live { "" } else { " (not counted)" }
                )
            })
            .collect::<Vec<_>>()
            .join(" < ");
        let respawn = match &row.respawn {
            Some(r) => format!(
                "yes, after {} ms: {}{}",
                r.after_ms,
                r.chain.join(" < "),
                if r.under_supervisor {
                    ""
                } else {
                    " (not under the supervisor)"
                }
            ),
            None if row.killed_run => format!("no ({} s)", row.watch_ms / 1000),
            None => "-".to_owned(),
        };
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {} | {} | {} | {} |",
            row.label,
            if plan.is_empty() { "-".into() } else { plan },
            if row.supervisors.is_empty() {
                "-".into()
            } else {
                row.supervisors.join(", ")
            },
            kill,
            port,
            if ancestors.is_empty() {
                "-".into()
            } else {
                ancestors
            },
            respawn,
            if row.pass { "PASS" } else { "FAIL" },
        );
    }
    fs::write(&md_path, &md).expect("writing the table");
    let json: Vec<String> = rows
        .iter()
        .map(|r| serde_json::to_string(r).expect("a row"))
        .collect();
    fs::write(&lines, json.join("\n") + "\n").expect("rewriting the rows");
}
