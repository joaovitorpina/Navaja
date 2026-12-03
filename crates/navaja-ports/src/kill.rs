//! `plan_kill` and `kill` (docs/architecture.md §7, "Kill").
//!
//! `plan_kill` is the dry run: the topmost socket holder (R) and its
//! descendants, deepest first, plus refusals (the denylist, Navaja's own
//! tree, a reused PID no child inherited, and a holder Navaja can't signal).
//! Ancestors are never in the plan; the respawners among them are named.
//! It reads one snapshot ([`Facts`]) and returns data: it signals nothing.
//!
//! [`kill`] (#88, in `kill/run.rs`) builds the plan again from a fresh
//! snapshot, refuses on any mismatch ([`PLAN_STALE`]), and signals only the
//! confirmed set, re-checking each [`ProcId`] just before its signal, then
//! rescans the port.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::explain::{Fix, Unit, explain, file_name, name_of};
use crate::gather::walk;
use crate::model::{
    ChainEnd, Facts, Field, PID_REUSE_SLACK_MS, ProcId, ProcessInfo, ProcessRow, Proto, Reason,
};

mod run;

pub use run::{Failure, KillDenied, KillReport, PLAN_STALE, kill};

/// Navaja's own process, which no plan may reach: the plan refuses it, the
/// processes it started (its webview's) and its ancestors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NavajaProcess {
    pub pid: u32,
    /// Effective uid (Unix); `None` on Windows. A holder owned by another
    /// uid is refused unless this is 0.
    pub uid: Option<u32>,
}

impl NavajaProcess {
    /// The calling process. In tests, the test binary stands in for Navaja.
    pub fn current() -> Self {
        Self {
            pid: std::process::id(),
            uid: crate::sys::euid(),
        }
    }
}

/// The dry run of a kill for one port and protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct KillPlan {
    pub port: u16,
    pub proto: Proto,
    /// When the snapshot the plan reads was taken
    /// ([`ProcessTable::taken_ms`](crate::ProcessTable::taken_ms)).
    pub taken_ms: i64,
    /// R, the topmost socket holder, when it could be named and verified.
    /// `None` when nothing holds the port, the holder can't be attributed or
    /// verified, or its PID was reused (the heirs are the plan's roots then).
    pub root: Option<ProcId>,
    /// What a kill would signal, deepest first: every process comes before
    /// its parent, and R (or each heir) comes last. Empty when refused.
    pub targets: Vec<Target>,
    /// Why nothing may be signalled. Any refusal refuses the whole plan:
    /// part of a tree is never killed.
    pub refusals: Vec<Refusal>,
    /// Processes whose parent PID names a process in the tree, but whose
    /// edge doesn't count (Kill rule 1): the parent started after them (a
    /// stale PPID: their parent exited and its PID was reused), or a start
    /// time is unavailable. They are not killed.
    pub left_out: Vec<LeftOut>,
    /// Respawners on R's parent chain, R included, nearest first, one per
    /// kind (spike S4.3a). Only R itself can be a target: ancestors are
    /// never killed ("Stop <supervisor>" is #96).
    pub supervisors: Vec<Supervisor>,
    /// The systemd unit R runs in, its own or its nearest ancestor's
    /// (Linux), for #91's copyable command.
    pub unit: Option<Unit>,
    /// The port's other holders that the plan doesn't reach, in socket order:
    /// a kill leaves the port held while any remain. Sockets that can't be
    /// attributed come once per reason, with that reason.
    pub outside: Vec<Field<u32>>,
}

impl KillPlan {
    /// Whether the plan may not be carried out.
    pub fn is_refused(&self) -> bool {
        !self.refusals.is_empty()
    }
}

/// One process a kill would signal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Target {
    pub id: ProcId,
    /// The parent along a counted edge; `None` for R or an heir.
    pub parent: Option<u32>,
    pub name: Field<String>,
    pub role: Role,
}

/// Why a process is in the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Role {
    /// R, the topmost socket holder.
    Holder,
    /// A descendant of R that holds a socket on the port too, such as
    /// uvicorn's worker or a forking server's.
    AlsoHolds,
    /// A child of the process whose PID was reused (Windows owner
    /// verification), started after the socket was created and before the
    /// PID's current process: it may have inherited the socket.
    Heir,
    /// Started by a process in the plan.
    Descendant,
}

/// Why a plan is refused. Variants that name a process name the one the
/// rule matched, R or a process in its tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Refusal {
    /// Nothing holds the port.
    NotHeld,
    /// The holder's PID can't be named: `NeedsRoot` or `NeedsElevation` for
    /// another user's or an elevated process, `Protected` for the kernel's.
    Unattributed { reason: Reason },
    /// The socket's owner PID was reused and no child that could have
    /// inherited the socket is running.
    PidReused { pid: u32 },
    /// PID 0, 1 or 4: the idle process, init or launchd, Windows' System.
    SystemPid { pid: u32 },
    /// Navaja itself, or a process it started, such as its webview's.
    Navaja { pid: u32 },
    /// A process Navaja runs under, such as the terminal that started it.
    NavajaAncestor { pid: u32 },
    /// The start time is unavailable, so the identity a kill re-checks
    /// can't be known.
    Unverified { pid: u32, reason: Reason },
    /// Neither the image nor a name can be read, so the denylist can't be
    /// checked.
    Unidentified { pid: u32, reason: Reason },
    /// A process the OS can't run without (csrss, wininit, winlogon, lsass,
    /// services, smss, launchd, loginwindow, kernel_task).
    Critical { pid: u32, name: String },
    /// The window compositor or display server (dwm, WindowServer, Xorg,
    /// Xwayland, gnome-shell, kwin and others): killing it ends the session.
    Compositor { pid: u32, name: String },
    /// A Windows service host; #105 turns this into Stop-Service.
    Svchost { pid: u32 },
    /// A container engine's process, such as docker-proxy; M5 (#115) turns
    /// this into "Stop container".
    Container { pid: u32, name: String },
    /// A WSL process, such as wslrelay; M5 (#109) explains it.
    Wsl { pid: u32, name: String },
    /// One of WebKit's XPC services on macOS (WebContent, Networking, GPU),
    /// which launchd starts for Navaja's webview and for other apps'.
    #[serde(rename = "webkit")]
    WebKit { pid: u32, name: String },
    /// The holder belongs to another user, and Navaja isn't root: `reason`
    /// is `NeedsRoot` (#91's guarded command).
    OtherUser { pid: u32, uid: u32, reason: Reason },
    /// The holder heads a systemd unit, which would start it again: stop
    /// the unit instead (#91's copyable command, ADR 0007).
    SystemdUnit { pid: u32, unit: Unit },
    /// The holder is pm2's daemon (cluster mode), which runs every pm2 app:
    /// killing it stops them all, so stop the one app with `pm2 stop <app>`
    /// instead.
    Pm2Daemon { pid: u32 },
}

/// A process left out of the plan, and why its edge doesn't count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct LeftOut {
    pub pid: u32,
    /// `ParentGone` for a stale PPID, `Unverified` when a start time is
    /// unavailable.
    pub end: ChainEnd,
}

/// A respawner on R's chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Supervisor {
    pub pid: u32,
    pub name: Field<String>,
    pub kind: SupervisorKind,
    /// The supervisor is R: it holds the socket itself. uvicorn's reloader
    /// is killed with its worker; pm2's daemon in cluster mode refuses the
    /// plan ([`Refusal::Pm2Daemon`]), since it runs every pm2 app.
    pub holds: bool,
}

/// Which respawner, recognised by its command line (spike S4.3a): the Node
/// ones show as `node`, so their names say nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum SupervisorKind {
    /// `nodemon.js` or `nodemon` in the arguments.
    Nodemon,
    /// `node --watch` (or `--watch-path`) before the script.
    NodeWatch,
    /// `dotnet-watch.dll` in the arguments.
    DotnetWatch,
    /// The program is `watchexec`.
    Watchexec,
    /// uvicorn with `--reload`.
    Uvicorn,
    /// pm2's daemon: its title (`PM2 v… God Daemon`) on Linux and macOS,
    /// its `pm2/lib/Daemon.js` script on Windows.
    Pm2,
}

/// PIDs that are never killed: the idle process (0), init or launchd (1)
/// and Windows' System process (4).
const SYSTEM_PIDS: [u32; 3] = [0, 1, 4];

/// Image file names, lower case and without `.exe`, the OS can't run
/// without.
const CRITICAL: &[&str] = &[
    "csrss",
    "wininit",
    "winlogon",
    "lsass",
    "services",
    "smss",
    "launchd",
    "loginwindow",
    "kernel_task",
];

/// The compositor or display server on each OS (#87's question): DWM on
/// Windows, WindowServer on macOS, and on Linux the X servers and the
/// Wayland compositors of the common desktops and window managers.
const COMPOSITORS: &[&str] = &[
    "dwm",
    "windowserver",
    "xorg",
    "x",
    "xwayland",
    "gnome-shell",
    "mutter",
    "kwin_wayland",
    "kwin_x11",
    "kwin",
    "sway",
    "hyprland",
    "weston",
    "wayfire",
    "labwc",
    "river",
    "niri",
    "cosmic-comp",
    "gamescope",
    "xfwm4",
    "cinnamon",
    "muffin",
    "marco",
];

/// Container engines' processes, matched until M5 redirects them to "Stop
/// container" (#115): Docker Engine and Desktop, containerd, Podman's and
/// Rancher's port forwarders.
const CONTAINER: &[&str] = &[
    "docker-proxy",
    "dockerd",
    "containerd",
    "vpnkit",
    "gvproxy",
    "rootlessport",
    "slirp4netns",
    "pasta",
    "conmon",
];

/// Prefixes of container engines' image names (`containerd-shim-runc-v2`,
/// `com.docker.backend`).
const CONTAINER_PREFIXES: &[&str] = &["containerd-shim", "com.docker."];

/// WSL's processes on Windows, until M5 explains them (#109).
const WSL: &[&str] = &["wslrelay", "wslhost", "wslservice", "wsl"];

/// Plans a kill of `facts`'s port: R and its descendants, deepest first,
/// or the refusals that stop it. Reads nothing but its arguments and
/// signals nothing; `navaja` is the calling process (in the app,
/// [`NavajaProcess::current`]), whose own tree is never planned.
///
/// R is [`explain`]'s holder, so `why` and the kill name the same process.
/// An edge counts only when the child started at or after its parent (Kill
/// rule 1), so a process whose PPID is stale is left out, never planned.
pub fn plan_kill(facts: &Facts, navaja: &NavajaProcess) -> KillPlan {
    let explanation = explain(facts);
    let mut plan = KillPlan {
        port: facts.port,
        proto: facts.proto,
        taken_ms: facts.table.taken_ms,
        root: None,
        targets: Vec::new(),
        refusals: Vec::new(),
        left_out: Vec::new(),
        supervisors: Vec::new(),
        unit: None,
        outside: Vec::new(),
    };
    let Some(holder) = &explanation.holder else {
        plan.refusals.push(Refusal::NotHeld);
        return plan;
    };
    let pid = match holder.pid {
        Field::Value(pid) => pid,
        Field::Unavailable(reason) => {
            plan.refusals.push(Refusal::Unattributed { reason });
            plan.outside = outside(&explanation, &[]);
            return plan;
        }
    };
    plan.unit.clone_from(&holder.unit);

    let tree = Tree::new(facts, navaja);
    let roots: Vec<(u32, Role)> = if holder.pid_reused {
        let heirs = heirs(facts, pid);
        if heirs.is_empty() {
            plan.refusals.push(Refusal::PidReused { pid });
        }
        heirs.into_iter().map(|p| (p, Role::Heir)).collect()
    } else {
        plan.supervisors = supervisors(facts, pid);
        vec![(pid, Role::Holder)]
    };

    // The roots first: a refused root isn't descended into, so PID 1 lists
    // one refusal, not one per process on the machine.
    for &(root, _) in &roots {
        if let Some(refusal) = tree.denied(root) {
            plan.refusals.push(refusal);
        } else if let Some(refusal) = root_refusal(
            facts,
            &explanation.fix,
            pid,
            holder.pid_reused,
            root,
            navaja,
        ) {
            plan.refusals.push(refusal);
        }
    }
    if plan.refusals.is_empty() && !holder.pid_reused {
        plan.root = facts.table.get(pid).and_then(ProcessRow::id);
    }

    let holders: HashSet<u32> = facts
        .sockets
        .iter()
        .filter_map(|s| s.pid.value().copied())
        .collect();
    let mut planned: Vec<(Target, usize)> = Vec::new();
    if plan.refusals.is_empty() {
        for &(root, role) in &roots {
            for (pid, parent, depth) in tree.descend(root, &mut plan.left_out) {
                if depth > 0 {
                    match tree.denied(pid) {
                        // A zombie: it has exited, and there is nothing to
                        // signal.
                        Some(Refusal::Unidentified {
                            reason: Reason::Exited,
                            ..
                        }) => continue,
                        Some(refusal) => {
                            plan.refusals.push(refusal);
                            continue;
                        }
                        None => {}
                    }
                }
                let Some(id) = facts.table.get(pid).and_then(ProcessRow::id) else {
                    continue; // descend() only follows edges with start times
                };
                let role = match (depth, holders.contains(&pid)) {
                    (0, _) => role,
                    (_, true) => Role::AlsoHolds,
                    (_, false) => Role::Descendant,
                };
                planned.push((
                    Target {
                        id,
                        parent,
                        name: name_of(facts, pid),
                        role,
                    },
                    depth,
                ));
            }
        }
    }
    let reached: Vec<u32> = planned.iter().map(|(t, _)| t.id.pid).collect();
    plan.outside = outside(&explanation, &reached);
    if plan.refusals.is_empty() {
        // Deepest first, so every process comes before its parent; the
        // newest first within a depth.
        planned.sort_by_key(|(t, depth)| (Reverse(*depth), Reverse(t.id.started_ms), t.id.pid));
        plan.targets = planned.into_iter().map(|(t, _)| t).collect();
    }
    plan
}

/// The refusals only a root (R or an heir) can get: another user's process,
/// by the uid of the sockets `holder` (the socket's PID) owns, and a holder
/// that heads a systemd unit or is pm2's daemon.
fn root_refusal(
    facts: &Facts,
    fix: &Fix,
    holder: u32,
    reused: bool,
    root: u32,
    navaja: &NavajaProcess,
) -> Option<Refusal> {
    let uid = facts
        .sockets
        .iter()
        .filter(|s| s.pid.value() == Some(&holder))
        .find_map(|s| s.uid.value().copied());
    if let (Some(uid), Some(own)) = (uid, navaja.uid)
        && own != 0
        && uid != own
    {
        return Some(Refusal::OtherUser {
            pid: root,
            uid,
            reason: Reason::NeedsRoot,
        });
    }
    match fix {
        Fix::StopUnit { unit } if !reused => Some(Refusal::SystemdUnit {
            pid: root,
            unit: unit.clone(),
        }),
        Fix::StopPm2App if !reused => Some(Refusal::Pm2Daemon { pid: root }),
        _ => None,
    }
}

/// The table's parent edges, and Navaja's own tree.
struct Tree<'a> {
    facts: &'a Facts,
    children: HashMap<u32, Vec<&'a ProcessRow>>,
    navaja: HashSet<u32>,
    navaja_ancestors: HashSet<u32>,
}

impl<'a> Tree<'a> {
    fn new(facts: &'a Facts, navaja: &NavajaProcess) -> Self {
        let mut children: HashMap<u32, Vec<&ProcessRow>> = HashMap::new();
        for row in &facts.table.rows {
            if let Some(ppid) = row.ppid
                && ppid != row.pid
            {
                children.entry(ppid).or_default().push(row);
            }
        }
        let mut tree = Self {
            facts,
            children,
            navaja: HashSet::new(),
            navaja_ancestors: HashSet::new(),
        };
        let mut ignored = Vec::new();
        tree.navaja = tree
            .descend(navaja.pid, &mut ignored)
            .into_iter()
            .map(|(pid, _, _)| pid)
            .collect();
        tree.navaja_ancestors = walk(&facts.table, navaja.pid)
            .0
            .into_iter()
            .skip(1)
            .collect();
        tree
    }

    /// `root` and every process below it along counted edges, breadth
    /// first, each with its parent and depth. Children whose edge doesn't
    /// count go to `left_out`.
    fn descend(&self, root: u32, left_out: &mut Vec<LeftOut>) -> Vec<(u32, Option<u32>, usize)> {
        let mut out = vec![(root, None, 0)];
        let mut seen = HashSet::from([root]);
        let mut queue = VecDeque::from([(root, 0)]);
        while let Some((parent, depth)) = queue.pop_front() {
            let Some(parent_row) = self.facts.table.get(parent) else {
                continue;
            };
            for child in self.children.get(&parent).into_iter().flatten() {
                if seen.contains(&child.pid) {
                    continue;
                }
                let end = match (&child.started_ms, &parent_row.started_ms) {
                    (Field::Value(c), Field::Value(p)) if c >= p => None,
                    (Field::Value(_), Field::Value(_)) => {
                        Some(ChainEnd::ParentGone { ppid: parent })
                    }
                    (Field::Unavailable(reason), _) | (_, Field::Unavailable(reason)) => {
                        Some(ChainEnd::Unverified {
                            ppid: parent,
                            reason: *reason,
                        })
                    }
                };
                if let Some(end) = end {
                    if !left_out.iter().any(|l| l.pid == child.pid) {
                        left_out.push(LeftOut {
                            pid: child.pid,
                            end,
                        });
                    }
                    continue;
                }
                seen.insert(child.pid);
                out.push((child.pid, Some(parent), depth + 1));
                queue.push_back((child.pid, depth + 1));
            }
        }
        out
    }

    /// The denylist, for one process: by PID, by Navaja's tree, by verified
    /// identity, then by image name.
    fn denied(&self, pid: u32) -> Option<Refusal> {
        if SYSTEM_PIDS.contains(&pid) {
            return Some(Refusal::SystemPid { pid });
        }
        if self.navaja.contains(&pid) {
            return Some(Refusal::Navaja { pid });
        }
        if self.navaja_ancestors.contains(&pid) {
            return Some(Refusal::NavajaAncestor { pid });
        }
        let row = self.facts.table.get(pid);
        match row.map(|r| &r.started_ms) {
            Some(Field::Value(_)) => {}
            Some(Field::Unavailable(reason)) => {
                return Some(Refusal::Unverified {
                    pid,
                    reason: *reason,
                });
            }
            None => {
                return Some(Refusal::Unverified {
                    pid,
                    reason: Reason::Exited,
                });
            }
        }
        let name = match image_name(self.facts, pid) {
            Ok(name) => name,
            Err(reason) => return Some(Refusal::Unidentified { pid, reason }),
        };
        let key = key(&name);
        let key = key.as_str();
        if key.starts_with("com.apple.webkit.") {
            Some(Refusal::WebKit { pid, name })
        } else if CRITICAL.contains(&key) {
            Some(Refusal::Critical { pid, name })
        } else if COMPOSITORS.contains(&key) {
            Some(Refusal::Compositor { pid, name })
        } else if key == "svchost" {
            Some(Refusal::Svchost { pid })
        } else if CONTAINER.contains(&key) || CONTAINER_PREFIXES.iter().any(|p| key.starts_with(p))
        {
            Some(Refusal::Container { pid, name })
        } else if WSL.contains(&key) {
            Some(Refusal::Wsl { pid, name })
        } else {
            None
        }
    }
}

/// The name the denylist matches: the image's file name from the table,
/// else the executable's from the details, else the details' name.
fn image_name(facts: &Facts, pid: u32) -> Result<String, Reason> {
    let row = facts.table.get(pid);
    let info = facts.processes.iter().find(|p| p.pid == pid);
    let mut reason = Reason::Exited;
    let candidates = [
        row.map(|r| &r.image),
        info.map(|i| &i.exe),
        info.map(|i| &i.name),
    ];
    for field in candidates.into_iter().flatten() {
        match field {
            Field::Value(path) => {
                let name = file_name(path);
                if !name.is_empty() {
                    return Ok(name.to_owned());
                }
            }
            Field::Unavailable(r) if reason == Reason::Exited => reason = *r,
            Field::Unavailable(_) => {}
        }
    }
    Err(reason)
}

/// Lower case, without a trailing `.exe`.
fn key(name: &str) -> String {
    let lower = name.to_lowercase();
    match lower.strip_suffix(".exe") {
        Some(stem) => stem.to_owned(),
        None => lower,
    }
}

/// Children of the process that held `pid` before it was reused: listed
/// under `pid`, started after the socket was created (less the clock's
/// slack) and before `pid`'s current process. Any of them may have
/// inherited the socket (architecture §7, Reused PIDs).
fn heirs(facts: &Facts, pid: u32) -> Vec<u32> {
    let created = facts
        .sockets
        .iter()
        .filter(|s| s.pid.value() == Some(&pid))
        .filter_map(|s| s.created_ms.value().copied())
        .min();
    let owner_started = facts
        .table
        .get(pid)
        .and_then(|row| row.started_ms.value().copied());
    facts
        .table
        .rows
        .iter()
        .filter(|row| row.ppid == Some(pid) && row.pid != pid)
        .filter(|row| {
            row.started_ms.value().is_some_and(|&started| {
                created.is_none_or(|c| started >= c.saturating_sub(PID_REUSE_SLACK_MS))
                    && owner_started.is_none_or(|o| started < o)
            })
        })
        .map(|row| row.pid)
        .collect()
}

/// The holders and unattributed sockets the plan doesn't reach.
fn outside(explanation: &crate::explain::Explanation, reached: &[u32]) -> Vec<Field<u32>> {
    explanation
        .holder
        .iter()
        .chain(&explanation.also_held_by)
        .map(|h| h.pid.clone())
        .filter(|pid| pid.value().is_none_or(|p| !reached.contains(p)))
        .collect()
}

/// The respawners on `pid`'s chain, `pid` included, nearest first, the
/// nearest of each kind (on Windows uvicorn's launchers carry `--reload`
/// too, and stand above the reloader).
fn supervisors(facts: &Facts, pid: u32) -> Vec<Supervisor> {
    let mut found: Vec<Supervisor> = Vec::new();
    for p in walk(&facts.table, pid).0 {
        let Some(info) = facts.processes.iter().find(|i| i.pid == p) else {
            continue;
        };
        let image = facts.table.get(p).and_then(|r| r.image.value());
        if let Some(kind) = supervisor_kind(info, image.map(String::as_str))
            && !found.iter().any(|s| s.kind == kind)
        {
            found.push(Supervisor {
                pid: p,
                name: name_of(facts, p),
                kind,
                holds: p == pid,
            });
        }
    }
    found
}

/// Which respawner `info` is, by its command line (spike S4.3a, Decision).
pub(crate) fn supervisor_kind(info: &ProcessInfo, image: Option<&str>) -> Option<SupervisorKind> {
    let args: &[String] = info.cmdline.value().map_or(&[], Vec::as_slice);
    let program = image
        .or_else(|| info.exe.value().map(String::as_str))
        .or_else(|| args.first().map(String::as_str))
        .or_else(|| info.name.value().map(String::as_str))
        .map(|p| key(file_name(p)))
        .unwrap_or_default();
    let file = |arg: &String| key(file_name(arg));

    let pm2_title = args
        .first()
        .is_some_and(|a| a.starts_with("PM2 v") && a.contains("God Daemon"));
    let pm2_script = args.iter().any(|a| {
        let a = a.replace('\\', "/");
        a.ends_with("/pm2/lib/Daemon.js")
    });
    if pm2_title || pm2_script {
        return Some(SupervisorKind::Pm2);
    }
    if args
        .iter()
        .any(|a| matches!(file(a).as_str(), "nodemon" | "nodemon.js"))
    {
        return Some(SupervisorKind::Nodemon);
    }
    if args.iter().any(|a| file(a) == "dotnet-watch.dll") {
        return Some(SupervisorKind::DotnetWatch);
    }
    if program == "watchexec" {
        return Some(SupervisorKind::Watchexec);
    }
    if args.iter().any(|a| a == "--reload")
        && args
            .iter()
            .any(|a| matches!(file(a).as_str(), "uvicorn" | "uvicorn.py"))
    {
        return Some(SupervisorKind::Uvicorn);
    }
    if program == "node" {
        // Node's own options come before the script; `--watch` after it is
        // the script's (nodemon's, for one).
        let watch = args
            .iter()
            .skip(1)
            .take_while(|a| a.starts_with('-'))
            .any(|a| {
                a == "--watch"
                    || a.starts_with("--watch=")
                    || a == "--watch-path"
                    || a.starts_with("--watch-path=")
            });
        if watch {
            return Some(SupervisorKind::NodeWatch);
        }
    }
    None
}

#[cfg(test)]
mod tests;
