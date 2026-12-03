//! `kill`: carries out a plan the user confirmed (architecture §7, Kill
//! steps 3 to 6).
//!
//! 3. It plans again from a fresh snapshot, and any difference from the
//!    confirmed plan refuses the kill as stale (`ports.plan_stale`) before
//!    anything is signalled.
//! 4. [`Platform::signal`] re-checks each process's identity (PID plus start
//!    time) just before its signal; a process that changed is skipped.
//! 5. On Unix every target gets SIGTERM in the plan's order, deepest first,
//!    then up to 3 s to exit, then SIGKILL if it still runs. Windows has no
//!    SIGTERM: every target gets `TerminateProcess`.
//! 6. A rescan reports what was killed, gone or failed, the survivors, and
//!    whether the port is free. While a socket the rescan lists belongs to a
//!    target that no longer runs, the rescan is taken again, for up to 1 s:
//!    Windows lists a socket for a moment after `TerminateProcess` (spike
//!    S4.3b).

use std::time::{Duration, Instant};

use navaja_core::ErrorCode;
use serde::{Deserialize, Serialize};

use super::{KillPlan, NavajaProcess, plan_kill};
use crate::gather::gather;
use crate::model::{Facts, Field, KillError, PortsError, ProcId, Proto, Signal, Signalled};
use crate::platform::Platform;

/// The error code the ports tool reports for [`KillDenied::Stale`].
pub const PLAN_STALE: ErrorCode = ErrorCode::from_static("ports.plan_stale");

/// Why a confirmed plan was not carried out. Nothing was signalled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum KillDenied {
    /// The plan was refused: it has nothing that may be signalled.
    Refused,
    /// A fresh snapshot plans something else ([`PLAN_STALE`]): a process
    /// started, exited or changed since the plan was shown. `fresh` is the
    /// plan to show and confirm instead.
    Stale { fresh: Box<KillPlan> },
    /// The fresh snapshot couldn't be taken.
    Snapshot { error: PortsError },
}

impl std::fmt::Display for KillDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused => f.write_str("the kill plan is refused"),
            Self::Stale { .. } => f.write_str("the kill plan is stale: the processes changed"),
            Self::Snapshot { error } => write!(f, "cannot read the processes: {error}"),
        }
    }
}

impl std::error::Error for KillDenied {}

/// What a kill did, from a rescan after the last signal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct KillReport {
    pub port: u16,
    pub proto: Proto,
    /// Signalled and no longer running, each with the last signal it got,
    /// in the plan's order.
    pub killed: Vec<Signalled>,
    /// Got no signal and no longer runs: it exited, or its PID now names
    /// another process, before its signal (Kill step 4).
    pub gone: Vec<ProcId>,
    /// Got no signal and still runs: the signal failed.
    pub failed: Vec<Failure>,
    /// Signalled, SIGKILL included on Unix, and still running.
    pub survivors: Vec<ProcId>,
    /// Whether nothing holds the port at the rescan; unavailable when the
    /// rescan failed.
    pub port_free: Field<bool>,
    /// The port's holders at the rescan, each once: ones the plan didn't
    /// reach, or a server a supervisor started again.
    pub held_by: Vec<Field<u32>>,
}

/// A process whose signal failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Failure {
    pub target: ProcId,
    pub signal: Signal,
    pub error: KillError,
}

/// How long a kill waits, and what it sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Escalation {
    /// SIGTERM first, then SIGKILL after this long (Unix); `None` sends
    /// only `Signal::Kill` (Windows).
    pub term_grace: Option<Duration>,
    /// How long the last signal gets to end the targets before the rescan.
    pub settle: Duration,
    /// How long the rescan is taken again while it lists a socket of a
    /// target that no longer runs.
    pub release: Duration,
    /// How often the targets, and the port, are checked while waiting.
    pub poll: Duration,
}

impl Escalation {
    /// Unix: SIGTERM, up to 3 s, SIGKILL (architecture §7, Kill step 5).
    pub(crate) const UNIX: Self = Self {
        term_grace: Some(Duration::from_secs(3)),
        settle: Duration::from_secs(2),
        release: Duration::from_secs(1),
        poll: Duration::from_millis(50),
    };

    /// Windows: `TerminateProcess` only.
    pub(crate) const WINDOWS: Self = Self {
        term_grace: None,
        ..Self::UNIX
    };

    /// The escalation for the OS this build targets.
    pub(crate) const fn native() -> Self {
        if cfg!(windows) {
            Self::WINDOWS
        } else {
            Self::UNIX
        }
    }
}

/// Time, as the waits see it, so tests don't sleep.
pub(crate) trait Clock {
    /// Time since an arbitrary start.
    fn now(&self) -> Duration;
    fn sleep(&self, d: Duration);
}

/// The real clock.
pub(crate) struct SystemClock(Instant);

impl SystemClock {
    pub(crate) fn new() -> Self {
        Self(Instant::now())
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }

    fn sleep(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// Carries out `confirmed`, the plan the user saw and confirmed, for
/// `navaja`, the calling process (in the app, [`NavajaProcess::current`]).
///
/// It takes a fresh snapshot of the port and plans again. Unless the new
/// plan is the confirmed one, nothing is signalled ([`KillDenied::Stale`]
/// with the new plan). The snapshot's time is the only difference allowed.
/// Then each target, in the plan's order (deepest first), gets SIGTERM, and
/// SIGKILL if it still runs 3 s later; on Windows, `TerminateProcess`. Each
/// signal re-checks the target's identity first, so a process that exited
/// or whose PID was reused meanwhile is skipped. A rescan of the port
/// reports the outcome; while it lists a socket of a target that no longer
/// runs, it is taken again, for up to 1 s. This blocks for up to about 6 s.
///
/// # Errors
///
/// [`KillDenied`] when nothing was signalled: the plan was refused, is
/// stale, or the snapshot failed.
pub fn kill<P: Platform + ?Sized>(
    platform: &P,
    confirmed: &KillPlan,
    navaja: &NavajaProcess,
) -> Result<KillReport, KillDenied> {
    kill_with(
        platform,
        confirmed,
        navaja,
        Escalation::native(),
        &SystemClock::new(),
    )
}

/// [`kill`] with the escalation and the clock passed in.
pub(crate) fn kill_with<P: Platform + ?Sized>(
    platform: &P,
    confirmed: &KillPlan,
    navaja: &NavajaProcess,
    escalation: Escalation,
    clock: &dyn Clock,
) -> Result<KillReport, KillDenied> {
    if confirmed.is_refused() || confirmed.targets.is_empty() {
        return Err(KillDenied::Refused);
    }
    let facts = gather(platform, confirmed.port, confirmed.proto)
        .map_err(|error| KillDenied::Snapshot { error })?;
    let fresh = plan_kill(&facts, navaja);
    if !same_plan(&fresh, confirmed) {
        return Err(KillDenied::Stale {
            fresh: Box::new(fresh),
        });
    }

    let targets: Vec<ProcId> = confirmed.targets.iter().map(|t| t.id).collect();
    let mut report = stop(platform, &targets, escalation, clock);
    report.port = confirmed.port;
    report.proto = confirmed.proto;
    let ended: Vec<u32> = report
        .killed
        .iter()
        .map(|k| k.target.pid)
        .chain(report.gone.iter().map(|g| g.pid))
        .collect();
    match rescan(platform, confirmed, &ended, escalation, clock) {
        Ok(after) => {
            report.port_free = Field::Value(after.sockets.is_empty());
            for socket in &after.sockets {
                if !report.held_by.contains(&socket.pid) {
                    report.held_by.push(socket.pid.clone());
                }
            }
        }
        Err(e) => report.port_free = Field::Unavailable(e.reason),
    }
    Ok(report)
}

/// Gathers the port again until no socket belongs to a process in `ended`,
/// or `escalation.release` has passed. A process that exited can still be
/// listed with its socket for a moment: Windows does after
/// `TerminateProcess` (spike S4.3b).
fn rescan<P: Platform + ?Sized>(
    platform: &P,
    confirmed: &KillPlan,
    ended: &[u32],
    escalation: Escalation,
    clock: &dyn Clock,
) -> Result<Facts, PortsError> {
    let until = clock.now() + escalation.release;
    loop {
        let after = gather(platform, confirmed.port, confirmed.proto);
        let lingers = after.as_ref().is_ok_and(|f| {
            f.sockets
                .iter()
                .any(|s| s.pid.value().is_some_and(|p| ended.contains(p)))
        });
        if !lingers || clock.now() >= until {
            return after;
        }
        clock.sleep(escalation.poll.min(until.saturating_sub(clock.now())));
    }
}

/// Whether `fresh` plans what `confirmed` did. Only the snapshot's time may
/// differ, and the order of the lists that follow the OS's listing order
/// (`left_out`, `outside`). Targets are compared whole: a target whose
/// name changed with the same PID and start time ran `exec`, and is
/// another program now.
fn same_plan(fresh: &KillPlan, confirmed: &KillPlan) -> bool {
    fn normal(plan: &KillPlan) -> KillPlan {
        let mut plan = plan.clone();
        plan.taken_ms = 0;
        plan.left_out.sort_by_key(|l| l.pid);
        plan.outside.sort_by_key(|f| match f {
            Field::Value(pid) => (0, *pid, String::new()),
            Field::Unavailable(reason) => (1, 0, format!("{reason:?}")),
        });
        plan
    }
    normal(fresh) == normal(confirmed)
}

/// What happened to one target so far.
#[derive(Debug, Clone, Copy)]
enum State {
    /// The last signal it got.
    Signalled(Signal),
    /// Its identity was gone before its first signal.
    Skipped,
    /// Its first signal failed.
    Failed(Signal, KillError),
}

/// Signals `targets` in order, waits, escalates, and sorts them by what
/// became of them. The port fields are left for the rescan to fill.
pub(crate) fn stop<P: Platform + ?Sized>(
    platform: &P,
    targets: &[ProcId],
    escalation: Escalation,
    clock: &dyn Clock,
) -> KillReport {
    let first = if escalation.term_grace.is_some() {
        Signal::Term
    } else {
        Signal::Kill
    };
    let mut states: Vec<(ProcId, State)> = targets
        .iter()
        .map(|&target| {
            let state = match platform.signal(target, first) {
                Ok(_) => State::Signalled(first),
                Err(KillError::Gone) => State::Skipped,
                Err(e) => State::Failed(first, e),
            };
            (target, state)
        })
        .collect();

    if let Some(grace) = escalation.term_grace {
        wait(platform, &states, grace, escalation.poll, clock);
        for (target, state) in &mut states {
            if !matches!(state, State::Signalled(_)) || !platform.running(*target) {
                continue;
            }
            // A target that exits between the check and SIGKILL is `Gone`
            // here: SIGTERM ended it, and stays its last signal.
            if platform.signal(*target, Signal::Kill).is_ok() {
                *state = State::Signalled(Signal::Kill);
            }
        }
    }
    wait(platform, &states, escalation.settle, escalation.poll, clock);

    let mut report = KillReport {
        port: 0,
        proto: Proto::Tcp,
        killed: Vec::new(),
        gone: Vec::new(),
        failed: Vec::new(),
        survivors: Vec::new(),
        port_free: Field::Value(false),
        held_by: Vec::new(),
    };
    for (target, state) in states {
        let running = platform.running(target);
        match state {
            State::Signalled(_) if running => report.survivors.push(target),
            State::Signalled(signal) => report.killed.push(Signalled { target, signal }),
            State::Failed(signal, error) if running => report.failed.push(Failure {
                target,
                signal,
                error,
            }),
            State::Skipped | State::Failed(..) => report.gone.push(target),
        }
    }
    report
}

/// Waits until no signalled target runs, or `limit` has passed.
fn wait<P: Platform + ?Sized>(
    platform: &P,
    states: &[(ProcId, State)],
    limit: Duration,
    poll: Duration,
    clock: &dyn Clock,
) {
    let until = clock.now() + limit;
    loop {
        let any = states
            .iter()
            .any(|(t, s)| matches!(s, State::Signalled(_)) && platform.running(*t));
        if !any || clock.now() >= until {
            return;
        }
        clock.sleep(poll.min(until.saturating_sub(clock.now())));
    }
}

#[cfg(test)]
mod tests;
