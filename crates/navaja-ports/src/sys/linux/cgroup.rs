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

/// A process's systemd unit, with where its cgroup lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UnitCgroup {
    pub unit: String,
    pub scope: UnitScope,
    /// The unit's own cgroup, from the hierarchy's root: the path up to and
    /// including the unit's component (`/system.slice/nginx.service`).
    pub path: String,
    /// Whether the path is in the cgroup v2 hierarchy (`0::`), or in v1's
    /// `name=systemd` one.
    pub unified: bool,
}

/// The unit, its scope and its cgroup, from the text of a
/// `/proc/<pid>/cgroup` file, or `None` for a process outside any systemd
/// service.
///
/// The cgroup v2 line (`0::/…`) is read first; on a v1-only system the
/// `name=systemd` hierarchy's line stands in for it.
pub(super) fn unit_cgroup(text: &str) -> Option<UnitCgroup> {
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
    let (group, is_unified) = match unified {
        Some(g) => (g, true),
        None => (named()?, false),
    };
    let (unit, scope, path) = unit_from_path(&group.pathname)?;
    Some(UnitCgroup {
        unit,
        scope,
        path,
        unified: is_unified,
    })
}

/// The unit for a cgroup path, and the path up to it. The deepest component
/// that names a unit decides: a `.service` is the unit, a `.scope` or
/// `.slice` means none. Components without a unit suffix are sub-cgroups a
/// service made itself.
fn unit_from_path(path: &str) -> Option<(String, UnitScope, String)> {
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
    let own = format!("/{}", parts[..=at].join("/"));
    Some(((*unit).to_owned(), scope, own))
}

/// The cgroup file systems a unit's path may live under, in the order they
/// are tried: v2 at `/sys/fs/cgroup` (or `unified` on a hybrid system), v1's
/// `name=systemd` at `/sys/fs/cgroup/systemd`.
pub(super) fn mounts(unified: bool) -> &'static [&'static str] {
    if unified {
        &["/sys/fs/cgroup", "/sys/fs/cgroup/unified"]
    } else {
        &["/sys/fs/cgroup/systemd"]
    }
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
