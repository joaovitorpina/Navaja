//! A [`Platform`] over hand-written data, for the gather, kill and snapshot
//! tests (roadmap M4 items 5 and 6). It never touches the OS: signals are
//! recorded, not sent.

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
    /// The signals delivered so far, in order; [`Self::sent`] copies them.
    pub delivered: Mutex<Vec<Signalled>>,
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
}

impl Platform for FakePlatform {
    fn sockets(&self, q: &SocketQuery) -> Result<Vec<Socket>, PortsError> {
        if let Some(e) = self.sockets_error {
            return Err(e);
        }
        Ok(self
            .sockets
            .iter()
            .filter(|s| q.wants(s.proto) && q.port.is_none_or(|p| p == s.local_port))
            .cloned()
            .collect())
    }

    fn process_table(&self) -> Result<ProcessTable, PortsError> {
        match self.table_error {
            Some(e) => Err(e),
            None => Ok(self.table.clone()),
        }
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
    /// identity re-check would find.
    fn signal(&self, target: ProcId, sig: Signal) -> Result<Signalled, KillError> {
        if let Some((_, e)) = self
            .signal_errors
            .iter()
            .find(|(pid, _)| *pid == target.pid)
        {
            return Err(*e);
        }
        let alive = self
            .table
            .get(target.pid)
            .and_then(|row| row.id())
            .is_some_and(|id| id == target);
        if !alive {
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
        Ok(done)
    }
}
