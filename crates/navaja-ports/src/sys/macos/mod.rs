//! macOS (roadmap M4 item 4): libproc and `sysctl KERN_PROC_PID`, plus
//! `pcblist_n` only if spike S4.2 passes. A stub until #81 and #82: every
//! method answers `NotSupported` or an empty list.

mod ffi;

use crate::model::{
    Detail, Facts, Finding, KillError, PortsError, ProcId, ProcessInfo, ProcessTable, Proto,
    Reason, Signal, Signalled, Socket, SocketQuery,
};
use crate::platform::Platform;

/// The macOS [`Platform`].
#[derive(Debug, Default)]
pub struct MacosPlatform;

impl Platform for MacosPlatform {
    fn sockets(&self, _q: &SocketQuery) -> Result<Vec<Socket>, PortsError> {
        Err(PortsError::not_supported())
    }

    fn process_table(&self) -> Result<ProcessTable, PortsError> {
        Err(PortsError::not_supported())
    }

    fn process(&self, pid: u32, detail: Detail) -> ProcessInfo {
        ProcessInfo::unavailable(pid, detail, Reason::NotSupported)
    }

    fn findings(&self, _port: u16, _proto: Proto, _facts: &Facts) -> Vec<Finding> {
        Vec::new()
    }

    fn signal(&self, _target: ProcId, _sig: Signal) -> Result<Signalled, KillError> {
        Err(KillError::Unavailable {
            reason: Reason::NotSupported,
        })
    }
}
