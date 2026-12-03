//! `cargo xtask capture-ports <port> [--udp] [--name <label>] [--keep-args]
//! [--keep-user]`: gathers one port's `Facts` on this machine and writes them
//! as a JSON fixture under `crates/navaja-ports/tests/fixtures/captured/`
//! (roadmap M4 item 5, §2 "Secrets in fixtures"). The snapshot tests
//! (`crates/navaja-ports/tests/snapshots.rs`) run `explain` and `why_text`
//! over every file there, on every OS.
//!
//! The file is `<os>-<proto>-<port>.json`, with `-<label>` added by `--name`
//! and `-keep-args` by `--keep-args`. Before it is written:
//!
//! - **Arguments are redacted.** Every command line keeps its program (the
//!   first element) and has each argument after it replaced by
//!   [`REDACTED_ARG`]. `--keep-args` keeps them, for a capture whose
//!   arguments are known to hold nothing secret.
//! - **The capturing account is redacted.** Its user name reads
//!   [`REDACTED_USER`] (`HOST\user` on Windows), its home directory reads `~`
//!   in every path and kept argument, and on Windows the machine name in any
//!   `DOMAIN\name` reads `HOST`. Under `sudo`, the account that ran sudo is
//!   redacted the same way; root and SYSTEM are not. `--keep-user` keeps
//!   them.
//! - **The process table is trimmed** to the rows `explain` reads: each
//!   holder's parent chain, and the parent row that ended it. The full table
//!   lists every process on the machine. The command checks that `explain`
//!   gives the same answer for the trimmed facts as for the full ones.
//!
//! Review the file before committing it, and run
//! `bash scripts/check-fixture-secrets.sh`, which gitleaks runs in CI too.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use navaja_ports::explain::explain;
use navaja_ports::gather::{gather, walk};
use navaja_ports::{ChainEnd, Detail, Facts, Field, Platform, Proto};

use crate::util::root;

/// What each redacted argument reads.
pub const REDACTED_ARG: &str = "<redacted>";
/// What the capturing account's user name reads.
pub const REDACTED_USER: &str = "user";
/// What the machine name reads in a Windows `DOMAIN\name`.
pub const REDACTED_HOST: &str = "HOST";

const USAGE: &str =
    "usage: cargo xtask capture-ports <port> [--udp] [--name <label>] [--keep-args] [--keep-user]";

/// The parsed command line.
#[derive(Debug, PartialEq, Eq)]
struct Options {
    port: u16,
    proto: Proto,
    label: Option<String>,
    keep_args: bool,
    keep_user: bool,
}

fn parse(args: &[String]) -> Result<Options> {
    let mut port = None;
    let mut options = Options {
        port: 0,
        proto: Proto::Tcp,
        label: None,
        keep_args: false,
        keep_user: false,
    };
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--udp" => options.proto = Proto::Udp,
            "--keep-args" => options.keep_args = true,
            "--keep-user" => options.keep_user = true,
            "--name" => {
                let label = rest.next().context(USAGE)?;
                ensure!(
                    !label.is_empty()
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                    "--name takes lower-case letters, digits and '-': {label:?}"
                );
                options.label = Some(label.clone());
            }
            other if port.is_none() && !other.starts_with('-') => {
                let n: u16 = other
                    .parse()
                    .with_context(|| format!("not a port: {other:?}\n{USAGE}"))?;
                ensure!(n != 0, "port 0 is not a port\n{USAGE}");
                port = Some(n);
            }
            other => bail!("unexpected argument {other:?}\n{USAGE}"),
        }
    }
    options.port = port.context(USAGE)?;
    Ok(options)
}

/// Runs the command: gather, trim, redact, write.
pub fn run(args: &[String]) -> Result<()> {
    let options = parse(args)?;
    let platform = navaja_ports::sys::native();
    let full = gather(&platform, options.port, options.proto)
        .with_context(|| format!("gathering {} {}", proto_name(options.proto), options.port))?;
    ensure!(
        !full.sockets.is_empty(),
        "nothing holds {} {} on this machine, so there is nothing to capture",
        proto_name(options.proto),
        options.port
    );

    let trimmed = trim_table(&full);
    ensure!(
        explain(&trimmed) == explain(&full),
        "trimming the process table changed the explanation; this is a bug in capture-ports"
    );

    let accounts = if options.keep_user {
        Accounts::default()
    } else {
        Accounts::of_this_machine(&platform)
    };
    let facts = redact(
        trimmed,
        &Redaction {
            args: !options.keep_args,
            accounts,
        },
    );

    let mut name = format!(
        "{}-{}-{}",
        std::env::consts::OS,
        proto_name(options.proto),
        options.port
    );
    if let Some(label) = &options.label {
        name.push('-');
        name.push_str(label);
    }
    // The snapshot tests check that every other fixture's arguments are
    // redacted.
    if options.keep_args {
        name.push_str("-keep-args");
    }
    let dir = fixtures_dir();
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let path = dir.join(format!("{name}.json"));
    let mut json = serde_json::to_string_pretty(&facts).context("serialising the facts")?;
    json.push('\n');
    fs::write(&path, json).with_context(|| format!("writing {}", path.display()))?;

    println!("wrote {}", path.display());
    println!(
        "{} socket(s), {} process(es), {} table row(s) of {}; arguments {}, account {}",
        facts.sockets.len(),
        facts.processes.len(),
        facts.table.rows.len(),
        full.table.rows.len(),
        if options.keep_args {
            "kept"
        } else {
            "redacted"
        },
        if options.keep_user {
            "kept"
        } else {
            "redacted"
        },
    );
    println!(
        "Review it, run `bash scripts/check-fixture-secrets.sh`, then \
         `cargo insta test -p navaja-ports --test snapshots` (or \
         INSTA_UPDATE=always) and review the new .snap files."
    );
    Ok(())
}

fn fixtures_dir() -> PathBuf {
    root().join("crates/navaja-ports/tests/fixtures/captured")
}

fn proto_name(proto: Proto) -> &'static str {
    match proto {
        Proto::Tcp => "tcp",
        Proto::Udp => "udp",
    }
}

/// `facts` with only the table rows `explain` reads: every row on a
/// holder's parent chain ([`walk`]), and the row of the parent that ended
/// the chain, which `walk` compares start times with.
fn trim_table(facts: &Facts) -> Facts {
    let mut keep = BTreeSet::new();
    for pid in facts.sockets.iter().filter_map(|s| s.pid.value().copied()) {
        let (chain, end) = walk(&facts.table, pid);
        keep.extend(chain);
        match end {
            ChainEnd::ParentGone { ppid }
            | ChainEnd::Unverified { ppid, .. }
            | ChainEnd::Loop { ppid } => {
                keep.insert(ppid);
            }
            ChainEnd::NotListed | ChainEnd::NoParent => {}
        }
    }
    let mut out = facts.clone();
    out.table.rows.retain(|row| keep.contains(&row.pid));
    out
}

/// What [`redact`] replaces.
#[derive(Debug, Default)]
struct Redaction {
    /// Replace every argument after the program with [`REDACTED_ARG`].
    args: bool,
    accounts: Accounts,
}

/// The accounts whose names and home directories are redacted.
#[derive(Debug, Default)]
struct Accounts {
    /// User names as the platform writes them (`DOMAIN\name` on Windows).
    names: Vec<String>,
    /// Home directories, without a trailing separator.
    homes: Vec<String>,
    /// Windows: domains (the machine name, the user's own domain) that read
    /// [`REDACTED_HOST`].
    hosts: Vec<String>,
    /// Compare paths and domains ignoring ASCII case (Windows).
    ignore_case: bool,
}

impl Accounts {
    /// The account running this command, and the one that ran `sudo`.
    fn of_this_machine(platform: &impl Platform) -> Self {
        let windows = cfg!(windows);
        let me = platform.process(std::process::id(), Detail::Basic).user;
        let mut accounts = Self {
            ignore_case: windows,
            ..Self::default()
        };
        if let Field::Value(name) = &me
            && !is_system_account(name)
        {
            accounts.names.push(name.clone());
            let home_var = if windows { "USERPROFILE" } else { "HOME" };
            if let Some(home) = std::env::var_os(home_var).and_then(|h| h.into_string().ok()) {
                accounts.add_home(&home);
            }
            if windows && let Some((domain, _)) = name.split_once('\\') {
                accounts.hosts.push(domain.to_owned());
            }
        }
        if !windows
            && let Ok(sudo_user) = std::env::var("SUDO_USER")
            && !sudo_user.is_empty()
            && !is_system_account(&sudo_user)
        {
            let base = if cfg!(target_os = "macos") {
                "/Users"
            } else {
                "/home"
            };
            accounts.add_home(&format!("{base}/{sudo_user}"));
            accounts.names.push(sudo_user);
        }
        if windows && let Ok(host) = std::env::var("COMPUTERNAME") {
            accounts.hosts.push(host);
        }
        accounts.hosts.retain(|h| !h.is_empty());
        accounts
    }

    fn add_home(&mut self, home: &str) {
        let home = home.trim_end_matches(['/', '\\']);
        // A home of `/` or `C:` would turn every path into `~`.
        if home.len() > 3 {
            self.homes.push(home.to_owned());
        }
    }

    fn user(&self, user: &str) -> String {
        if self.names.iter().any(|n| n == user) {
            return match user.split_once('\\') {
                Some(_) => format!("{REDACTED_HOST}\\{REDACTED_USER}"),
                None => REDACTED_USER.to_owned(),
            };
        }
        if let Some((domain, name)) = user.split_once('\\')
            && self.hosts.iter().any(|h| self.same(h, domain))
        {
            return format!("{REDACTED_HOST}\\{name}");
        }
        user.to_owned()
    }

    fn same(&self, a: &str, b: &str) -> bool {
        if self.ignore_case {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    }

    /// `text` with each home directory that starts a path in it replaced by
    /// `~`. A home counts only where a separator, a quote or the end of the
    /// text follows it, so `/home/jo` leaves `/home/joan` alone.
    fn paths(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for home in &self.homes {
            out = replace_home(&out, home, self.ignore_case);
        }
        out
    }
}

fn is_system_account(name: &str) -> bool {
    name == "root" || name == "0" || name.eq_ignore_ascii_case("NT AUTHORITY\\SYSTEM")
}

fn replace_home(text: &str, home: &str, ignore_case: bool) -> String {
    let (hay, needle) = (text.as_bytes(), home.as_bytes());
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        let candidate = &hay[i..i + needle.len()];
        let matched = if ignore_case {
            candidate.eq_ignore_ascii_case(needle)
        } else {
            candidate == needle
        };
        let ends = hay
            .get(i + needle.len())
            .is_none_or(|b| matches!(b, b'/' | b'\\' | b'"' | b'\''));
        // `needle` is UTF-8 and ASCII case folding leaves other bytes alone,
        // so a match starts and ends on character boundaries.
        if matched && ends && text.is_char_boundary(i) {
            out.push_str(&text[last..i]);
            out.push('~');
            i += needle.len();
            last = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// `facts` with arguments and the capturing account redacted, as
/// [`Redaction`] says.
fn redact(mut facts: Facts, how: &Redaction) -> Facts {
    let accounts = &how.accounts;
    let path = |field: &mut Field<String>| {
        if let Field::Value(s) = field {
            *s = accounts.paths(s);
        }
    };
    for row in &mut facts.table.rows {
        path(&mut row.image);
    }
    for process in &mut facts.processes {
        path(&mut process.name);
        path(&mut process.exe);
        if let Some(cwd) = &mut process.cwd {
            path(cwd);
        }
        if let Field::Value(user) = &mut process.user {
            *user = accounts.user(user);
        }
        if let Field::Value(cmdline) = &mut process.cmdline {
            for (i, arg) in cmdline.iter_mut().enumerate() {
                *arg = if i > 0 && how.args {
                    REDACTED_ARG.to_owned()
                } else {
                    accounts.paths(arg)
                };
            }
        }
    }
    facts
}

#[cfg(test)]
mod tests;
