//! The systemd unit behind a process, from `/proc/<pid>/cgroup`.
//!
//! systemd puts every process it starts in a cgroup named after its unit:
//! `/system.slice/nginx.service` for a system service, or
//! `/user.slice/user-1000.slice/user@1000.service/app.slice/vite.service`
//! for a user service under the user's manager. A process started from a
//! terminal sits in a `.scope` (a login session or a terminal tab), which is
//! not something to stop with `systemctl`, so it has no unit here.

use procfs::FromBufRead;
use procfs::ProcessCGroups;

use crate::model::UnitScope;

/// The unit and its scope from the text of a `/proc/<pid>/cgroup` file, or
/// `None` for a process outside any systemd service.
///
/// The cgroup v2 line (`0::/…`) is read first; on a v1-only system the
/// `name=systemd` hierarchy's line stands in for it.
pub(super) fn unit_from_cgroup(text: &str) -> Option<(String, UnitScope)> {
    let groups = ProcessCGroups::from_buf_read(text.as_bytes()).ok()?;
    let unified = groups
        .0
        .iter()
        .find(|g| g.hierarchy == 0 && g.controllers.is_empty() && g.pathname != "/");
    let named = || {
        groups
            .0
            .iter()
            .find(|g| g.controllers.iter().any(|c| c == "name=systemd"))
    };
    unit_from_path(&unified.or_else(named)?.pathname)
}

/// The unit for a cgroup path. The deepest component that names a unit
/// decides: a `.service` is the unit, a `.scope` or `.slice` means none.
/// Components without a unit suffix are sub-cgroups a service made itself.
fn unit_from_path(path: &str) -> Option<(String, UnitScope)> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let (at, unit) = parts.iter().enumerate().rev().find(|(_, p)| is_unit(p))?;
    if !unit.ends_with(".service") {
        return None;
    }
    // A service inside a user's manager (`user@<uid>.service`) is that user's
    // unit; the manager's own service is a system unit.
    let under_manager = parts[..at].iter().any(|p| is_user_manager(p));
    let scope = if under_manager {
        UnitScope::User
    } else {
        UnitScope::System
    };
    Some(((*unit).to_owned(), scope))
}

fn is_unit(part: &str) -> bool {
    [".service", ".scope", ".slice"]
        .iter()
        .any(|suffix| part.len() > suffix.len() && part.ends_with(suffix))
}

fn is_user_manager(part: &str) -> bool {
    part.strip_prefix("user@")
        .and_then(|rest| rest.strip_suffix(".service"))
        .is_some_and(|uid| !uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit()))
}
