//! A [`Platform`] over hand-written data, for the gather, kill and snapshot
//! tests (roadmap M4 items 5 and 6). It never touches the OS: signals are
//! recorded, not sent, and a signalled process leaves the table and its
//! sockets as a real one would.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::model::{
    Detail, Facts, Finding, KillError, PortsError, ProcId, ProcessInfo, ProcessTable, Proto,
    Reason, Signal, Signalled, Socket, SocketQuery,
};
use crate::platform::Platform;

/// Serves the sockets, process table, process details and findings it was
/// built with, and records every signal it is asked to send.
#[derive(Debug, Default)]
pub struct FakePlatform {
    pub sockets: Vec<Socket>,
    /// `Err` makes [`Platform::sockets`] fail with it.
    pub sockets_error: Option<PortsError>,
    pub table: ProcessTable,
    /// `Err` makes [`Platform::process_table`] fail with it.
    pub table_error: Option<PortsError>,
    pub processes: Vec<ProcessInfo>,
    pub findings: Vec<Finding>,
    /// PIDs whose signal fails with this error instead of being recorded.
    pub signal_errors: Vec<(u32, KillError)>,
    /// PIDs that ignore SIGTERM: only `Signal::Kill` ends them.
    pub ignores_term: Vec<u32>,
    /// PIDs that no signal ends, like a process stuck in the kernel.
    pub unkillable: Vec<u32>,
    /// From this many [`Platform::process_table`] reads on, the table is
    /// this one instead: a process that started, exited or was replaced
    /// after the snapshot. Signals and [`Platform::running`] check it too.
    pub table_after: Option<(usize, ProcessTable)>,
    /// How many times [`Platform::process_table`] was read.
    pub table_reads: AtomicUsize,
    /// The signals delivered so far, in order; [`Self::sent`] copies them.
    pub delivered: Mutex<Vec<Signalled>>,
    /// PIDs a delivered signal ended: gone from the table and the sockets.
    pub ended: Mutex<HashSet<u32>>,
    /// How many [`Platform::sockets`] reads, once a signal has ended a
    /// process, still list the ended processes' sockets, as Windows does
    /// for a moment after `TerminateProcess`.
    pub lingering_reads: AtomicUsize,
}

impl FakePlatform {
    /// A platform that serves exactly what `facts` holds.
    pub fn from_facts(facts: &Facts) -> Self {
        Self {
            sockets: facts.sockets.clone(),
            table: facts.table.clone(),
            processes: facts.processes.clone(),
            findings: facts.findings.clone(),
            ..Self::default()
        }
    }

    /// The signals delivered so far, in order.
    pub fn sent(&self) -> Vec<Signalled> {
        self.delivered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn ended(&self, pid: u32) -> bool {
        self.ended
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&pid)
    }

    /// The table as it stands now, without the processes signals ended.
    fn current(&self) -> ProcessTable {
        let reads = self.table_reads.load(Ordering::SeqCst);
        let mut table = match &self.table_after {
            Some((after, table)) if reads >= *after => table.clone(),
            _ => self.table.clone(),
        };
        table.rows.retain(|r| !self.ended(r.pid));
        table
    }
}

impl Platform for FakePlatform {
    fn sockets(&self, q: &SocketQuery) -> Result<Vec<Socket>, PortsError> {
        if let Some(e) = self.sockets_error {
            return Err(e);
        }
        let any_ended = !self
            .ended
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty();
        let lingers = any_ended && {
            let left = self.lingering_reads.load(Ordering::SeqCst);
            if left > 0 {
                self.lingering_reads.store(left - 1, Ordering::SeqCst);
            }
            left > 0
        };
        Ok(self
            .sockets
            .iter()
            .filter(|s| q.wants(s.proto) && q.port.is_none_or(|p| p == s.local_port))
            .filter(|s| lingers || s.pid.value().is_none_or(|&pid| !self.ended(pid)))
            .cloned()
            .collect())
    }

    fn process_table(&self) -> Result<ProcessTable, PortsError> {
        if let Some(e) = self.table_error {
            return Err(e);
        }
        let table = self.current();
        self.table_reads.fetch_add(1, Ordering::SeqCst);
        Ok(table)
    }

    fn process(&self, pid: u32, detail: Detail) -> ProcessInfo {
        let Some(info) = self.processes.iter().find(|p| p.pid == pid) else {
            return ProcessInfo::unavailable(pid, detail, Reason::Exited);
        };
        let mut info = info.clone();
        match detail {
            Detail::Basic => info.cwd = None,
            Detail::Why => {
                info.cwd
                    .get_or_insert(crate::Field::Unavailable(Reason::NotSupported));
            }
        }
        info
    }

    fn findings(&self, _port: u16, _proto: Proto, _facts: &Facts) -> Vec<Finding> {
        self.findings.clone()
    }

    /// Recorded only when the table holds a process with the same PID and
    /// start time; otherwise the target is `Gone`, as a real platform's
    /// identity re-check would find. The process then ends, unless it
    /// ignores SIGTERM (`ignores_term`) or every signal (`unkillable`).
    fn signal(&self, target: ProcId, sig: Signal) -> Result<Signalled, KillError> {
        if let Some((_, e)) = self
            .signal_errors
            .iter()
            .find(|(pid, _)| *pid == target.pid)
        {
            return Err(*e);
        }
        if !self.running(target) {
            return Err(KillError::Gone);
        }
        let done = Signalled {
            target,
            signal: sig,
        };
        self.delivered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(done);
        let ends = !self.unkillable.contains(&target.pid)
            && (sig == Signal::Kill || !self.ignores_term.contains(&target.pid));
        if ends {
            self.ended
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(target.pid);
        }
        Ok(done)
    }

    fn running(&self, target: ProcId) -> bool {
        self.current()
            .get(target.pid)
            .and_then(|row| row.id())
            .is_some_and(|id| id == target)
    }
}
