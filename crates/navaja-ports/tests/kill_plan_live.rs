//! `plan_kill` over a real listener on the machine the tests run on (every
//! runner): a Python server the test starts, with a child of its own. The
//! plan names the server as R and its child before it, and refuses both
//! when the planning process is their ancestor, as Navaja's own tree is.
//!
//! Nothing here signals: the test ends its processes by closing their
//! stdin, which they wait on.

use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStdin, Stdio};

use navaja_ports::explain::explain;
use navaja_ports::gather::gather;
use navaja_ports::kill::{NavajaProcess, Refusal, Role, plan_kill};
use navaja_ports::sys::native;
use navaja_ports::{Field, Proto};

/// Listens on 127.0.0.1, starts a child that waits on a pipe from it,
/// prints its port, its PID and the child's, then waits on its own stdin.
const SERVER: &str = r#"
import os, socket, subprocess, sys
s = socket.socket()
s.bind(("127.0.0.1", 0))
s.listen()
c = subprocess.Popen([sys.executable, "-c", "import sys; sys.stdin.read()"], stdin=subprocess.PIPE)
print(s.getsockname()[1], os.getpid(), c.pid, flush=True)
sys.stdin.read()
c.stdin.close()
c.wait()
"#;

const PYTHON: &str = if cfg!(windows) { "python" } else { "python3" };

/// The server; closing its stdin ends it and its child.
struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the test starts a listener of its own to plan a kill of it"
)]
fn start() -> (Server, u16, u32, u32) {
    let mut child = std::process::Command::new(PYTHON)
        .args(["-c", SERVER])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap_or_else(|e| panic!("start {PYTHON}: {e}"));
    let stdin = child.stdin.take();
    let mut line = String::new();
    BufReader::new(child.stdout.take().expect("stdout"))
        .read_line(&mut line)
        .expect("the server's first line");
    let mut parts = line.split_whitespace();
    let mut next = || parts.next().unwrap_or_else(|| panic!("line {line:?}"));
    let port = next().parse().expect("port");
    let server = next().parse().expect("server pid");
    let worker = next().parse().expect("child pid");
    (Server { child, stdin }, port, server, worker)
}

#[test]
fn a_real_listener_is_planned_with_its_child_first() {
    let (_server, port, server, worker) = start();
    let platform = native();
    let facts = gather(&platform, port, Proto::Tcp).expect("gather");
    assert_eq!(
        explain(&facts).holder.map(|h| h.pid),
        Some(Field::Value(server)),
        "{facts:#?}"
    );

    // Another process plans the kill: the server and its child, the child
    // first, and nothing above the server.
    let other = NavajaProcess {
        pid: u32::MAX - 1,
        ..NavajaProcess::current()
    };
    let plan = plan_kill(&facts, &other);
    assert!(!plan.is_refused(), "{:?}", plan.refusals);
    let pids: Vec<u32> = plan.targets.iter().map(|t| t.id.pid).collect();
    assert_eq!(pids.last(), Some(&server), "{plan:#?}");
    let worker_at = pids.iter().position(|&p| p == worker);
    assert!(
        worker_at.is_some_and(|i| i + 1 < pids.len()),
        "the child comes before the server: {plan:#?}"
    );
    assert_eq!(plan.targets.last().map(|t| t.role), Some(Role::Holder));
    assert_eq!(plan.root.map(|r| r.pid), Some(server));
    assert!(
        !pids.contains(&std::process::id()),
        "the test is an ancestor"
    );

    // This test started the server, as Navaja starts its webview: planning
    // from here refuses it.
    let plan = plan_kill(&facts, &NavajaProcess::current());
    assert_eq!(plan.refusals, [Refusal::Navaja { pid: server }]);
    assert!(plan.targets.is_empty());
}
