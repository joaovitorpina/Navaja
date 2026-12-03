//! Linux (roadmap M4 item 2): sockets from `/proc/net` and fd inodes,
//! processes from `/proc/<pid>`, systemd units from cgroups. A stub until
//! #77: every method answers `NotSupported` or an empty list.

use crate::model::{
    Detail, Facts, Finding, KillError, PortsError, ProcId, ProcessInfo, ProcessTable, Proto,
    Reason, Signal, Signalled, Socket, SocketQuery,
};
use crate::platform::Platform;

/// The Linux [`Platform`].
#[derive(Debug, Default)]
pub struct LinuxPlatform;

impl Platform for LinuxPlatform {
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
