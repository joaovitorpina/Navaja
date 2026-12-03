//! Windows (roadmap M4 item 3): owner tables with `liCreateTimestamp`,
//! Toolhelp, and a PEB read for the command line and working directory. A
//! stub until #78 and #79: every method answers `NotSupported` or an empty
//! list.

mod ffi;

use crate::model::{
    Detail, Facts, Finding, KillError, PortsError, ProcId, ProcessInfo, ProcessTable, Proto,
    Reason, Signal, Signalled, Socket, SocketQuery,
};
use crate::platform::Platform;

/// The Windows [`Platform`].
#[derive(Debug, Default)]
pub struct WindowsPlatform;

impl Platform for WindowsPlatform {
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
