//! `why_text()`: writes an [`Explanation`] as the text in `BRIEF.md`, byte for
//! byte, with the command prefix passed in (the golden tests pass `pd`; the
//! app names its Kill action instead). Every unavailable field shows its
//! reason, so no line has an empty value (docs/architecture.md §7).
//!
//! The text is English data, like other tools' output values (#66): the
//! ports view translates [`Reason`]s and its own labels through `t()`.
//!
//! ```text
//! Port 5000 (TCP) is held by dotnet.exe (PID 18244), running 2h 14m
//!   started from  C:\projects\expenses\api
//!   launched by   Code.exe > pwsh.exe > dotnet.exe
//!   command       dotnet run --project Api
//!
//! To free it:  pd kill 5000
//! ```

use std::fmt::Write as _;

use crate::explain::{Chain, Explanation, Fix, Holder};
use crate::model::{ChainEnd, Field, Proto, Reason, UnitScope};

/// At most this many processes of a parent chain are shown, the holder
/// included; a longer chain starts with `... > `.
pub const CHAIN_SHOWN: usize = 4;

/// At most this many other holders are named on the `also held by` line.
pub const OTHERS_SHOWN: usize = 5;

/// Width of a detail line's label column, after its two-space indent.
const LABEL_WIDTH: usize = 14;

/// `explanation` as text, every line ending in `\n`. `prefix` is what comes
/// before `kill <port>` in the suggested fix, such as `pd`.
pub fn why_text(explanation: &Explanation, prefix: &str) -> String {
    let mut out = String::new();
    let port = explanation.port;
    let proto = proto_name(explanation.proto);
    let Some(holder) = &explanation.holder else {
        let what = match explanation.proto {
            Proto::Tcp => "no listener",
            Proto::Udp => "no bound socket",
        };
        let _ = writeln!(out, "Port {port} ({proto}) has {what}.");
        return out;
    };

    let _ = writeln!(out, "Port {port} ({proto}) is held by {}", headline(holder));
    detail(&mut out, "started from", &text(&holder.cwd));
    detail(&mut out, "launched by", &launched_by(&holder.launched_by));
    detail(&mut out, "command", &command(&holder.command));
    if let Some(unit) = &holder.unit {
        detail(&mut out, "systemd unit", &unit.name);
    }
    if !explanation.also_held_by.is_empty() {
        detail(&mut out, "also held by", &others(&explanation.also_held_by));
    }

    let fix = match &explanation.fix {
        Fix::Nothing => return out,
        Fix::Kill => format!("{prefix} kill {port}"),
        Fix::KillElevated { reason } => {
            let who = if *reason == Reason::NeedsElevation {
                "an administrator"
            } else {
                "root"
            };
            format!("{prefix} kill {port}, as {who}")
        }
        Fix::StopUnit { unit } => match unit.scope {
            UnitScope::System => format!("systemctl stop {}", unit.name),
            UnitScope::User => format!("systemctl --user stop {}", unit.name),
        },
        Fix::StopPm2App => {
            "pm2 stop <app> (pm2 ls lists the apps; killing pm2's daemon stops them all)".to_owned()
        }
        Fix::Unavailable { reason } => format!("not possible from here ({})", reason_text(*reason)),
    };
    let _ = write!(out, "\nTo free it:  {fix}\n");
    out
}

/// The first line's end: who holds the port and for how long.
fn headline(holder: &Holder) -> String {
    match (&holder.pid, holder.pid_reused) {
        (Field::Value(pid), true) => {
            format!("an exited process that had PID {pid} (the PID now names a later process)")
        }
        (Field::Value(pid), false) => {
            let who = match &holder.name {
                Field::Value(name) if !name.is_empty() => format!("{name} (PID {pid})"),
                Field::Value(_) => format!("PID {pid} (name empty)"),
                Field::Unavailable(r) => {
                    format!("PID {pid} (name unavailable: {})", reason_text(*r))
                }
            };
            let uptime = match holder.uptime_ms {
                Field::Value(ms) => format!("running {}", uptime(ms)),
                Field::Unavailable(r) => format!("uptime unavailable ({})", reason_text(r)),
            };
            format!("{who}, {uptime}")
        }
        (Field::Unavailable(r), _) => {
            let whose = match holder.uid {
                Field::Value(uid) => format!("a process of uid {uid}"),
                Field::Unavailable(_) => "a process".to_owned(),
            };
            format!("{whose} that can't be named ({})", reason_text(*r))
        }
    }
}

fn detail(out: &mut String, label: &str, value: &str) {
    let _ = writeln!(out, "  {label:<LABEL_WIDTH$}{value}");
}

/// A text field, or why it's missing; never empty.
fn text(field: &Field<String>) -> String {
    match field {
        Field::Value(v) if v.is_empty() => "none (empty)".to_owned(),
        Field::Value(v) => v.clone(),
        Field::Unavailable(r) => unavailable(*r),
    }
}

fn unavailable(reason: Reason) -> String {
    format!("unavailable ({})", reason_text(reason))
}

fn launched_by(chain: &Field<Chain>) -> String {
    let chain = match chain {
        Field::Value(chain) => chain,
        Field::Unavailable(r) => return unavailable(*r),
    };
    if chain.links.len() < 2 {
        return match chain.end {
            ChainEnd::NoParent => "nothing (no parent process)".to_owned(),
            ChainEnd::ParentGone { ppid } => format!("unavailable (parent PID {ppid} has exited)"),
            ChainEnd::Unverified { reason, .. } => unavailable(reason),
            ChainEnd::Loop { .. } => "unavailable (the parent PIDs form a loop)".to_owned(),
            ChainEnd::NotListed => "unavailable (not in the process table)".to_owned(),
        };
    }
    let skip = chain.links.len().saturating_sub(CHAIN_SHOWN);
    let names: Vec<String> = chain.links[skip..]
        .iter()
        .map(|link| match &link.name {
            Field::Value(name) if !name.is_empty() => name.clone(),
            _ => format!("PID {}", link.pid),
        })
        .collect();
    let shown = names.join(" > ");
    if skip > 0 {
        format!("... > {shown}")
    } else {
        shown
    }
}

/// The command line, arguments with whitespace (or none at all) quoted.
fn command(field: &Field<Vec<String>>) -> String {
    let args = match field {
        Field::Value(args) => args,
        Field::Unavailable(r) => return unavailable(*r),
    };
    if args.is_empty() {
        return "none (empty command line)".to_owned();
    }
    args.iter()
        .map(|arg| {
            if arg.is_empty() || arg.contains(char::is_whitespace) {
                format!("\"{}\"", arg.replace('"', "\\\""))
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn others(holders: &[Holder]) -> String {
    let mut names: Vec<String> = holders
        .iter()
        .take(OTHERS_SHOWN)
        .map(|h| match (&h.pid, &h.name) {
            (Field::Value(pid), Field::Value(name)) if !name.is_empty() && !h.pid_reused => {
                format!("{name} (PID {pid})")
            }
            (Field::Value(pid), _) => format!("PID {pid}"),
            (Field::Unavailable(r), _) => match h.uid {
                Field::Value(uid) => format!("a process of uid {uid} ({})", reason_text(*r)),
                Field::Unavailable(_) => format!("a process ({})", reason_text(*r)),
            },
        })
        .collect();
    if holders.len() > OTHERS_SHOWN {
        names.push(format!("and {} more", holders.len() - OTHERS_SHOWN));
    }
    names.join(", ")
}

/// An uptime as its two largest units, a zero second unit left out:
/// `45s`, `14m 5s`, `2h 14m`, `3d 2h`, `2h`.
pub fn uptime(ms: i64) -> String {
    let secs = ms.max(0) / 1000;
    let (d, h, m, s) = (
        secs / 86_400,
        secs % 86_400 / 3600,
        secs % 3600 / 60,
        secs % 60,
    );
    let (big, small) = if d > 0 {
        ((d, 'd'), (h, 'h'))
    } else if h > 0 {
        ((h, 'h'), (m, 'm'))
    } else if m > 0 {
        ((m, 'm'), (s, 's'))
    } else {
        return format!("{s}s");
    };
    if small.0 == 0 {
        format!("{}{}", big.0, big.1)
    } else {
        format!("{}{} {}{}", big.0, big.1, small.0, small.1)
    }
}

fn proto_name(proto: Proto) -> &'static str {
    match proto {
        Proto::Tcp => "TCP",
        Proto::Udp => "UDP",
    }
}

/// A [`Reason`] in a few English words.
pub fn reason_text(reason: Reason) -> &'static str {
    match reason {
        Reason::NeedsElevation => "needs administrator rights",
        Reason::NeedsRoot => "needs root",
        Reason::OtherUser => "owned by another user",
        Reason::Protected => "protected process",
        Reason::Exited => "the process exited",
        Reason::NotSupported => "not supported on this system",
        Reason::QueryFailed => "the query failed",
    }
}

#[cfg(test)]
mod tests;
