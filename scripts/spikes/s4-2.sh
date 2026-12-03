#!/usr/bin/env bash
# Spike S4.2 (docs/spikes.md): does macOS's pcblist_n give the right PID for
# a root listener to a process running without root? spikes.yml's s4-2 job
# runs it on macos-26 (arm64); a person runs it on an Intel Mac with macOS 14
# or later (docs/spikes.md, S4.2, the person's steps). It needs sudo and
# python3 (the Xcode Command Line Tools have both).
#
# It starts four Python listeners on 127.0.0.1: TCP and UDP as the current
# user (the control, whose PIDs the probe must also get right) and TCP and
# UDP as root (sudo). The PID of each comes from `sudo lsof`. Then the probe,
# scripts/spikes/s4-2-probe.py, reads net.inet.tcp.pcblist_n and
# net.inet.udp.pcblist_n as the current user, as Navaja would, and again as
# root, and the table compares its so_last_pid and so_e_pid with lsof's PID.
# `netstat -anv` as the current user, which reads the same lists, goes
# beside it.
#
# Results go to $S4_2_DIR: on a runner $RUNNER_TEMP/s4-2, elsewhere
# crates/navaja-ports/tests/fixtures/s4-2/. File names start with
# darwin-<arch> (uname -m): the probe's JSON as the user and as root, the
# redacted hex dumps of the spike's own records, the netstat lines, os.txt and
# the table (.md).
# Exit status: 0 when both probe runs read and parsed both lists (whether the
# PIDs match is the spike's result, not the script's), 1 otherwise.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

if [ "$(uname -s)" != Darwin ]; then
  echo "S4.2 runs on macOS only." >&2
  exit 1
fi

if [ -n "${RUNNER_TEMP:-}" ]; then
  OUT=${S4_2_DIR:-$RUNNER_TEMP/s4-2}
else
  OUT=${S4_2_DIR:-crates/navaja-ports/tests/fixtures/s4-2}
fi
ARCH=$(uname -m)
P="darwin-$ARCH"
WORK=$(mktemp -d /tmp/s4-2.XXXXXX)
chmod 755 "$WORK"
mkdir -p "$OUT"

PY=$(python3 -c 'import os, sys; print(os.path.realpath(sys.executable))')

TCP='import socket, sys, time
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", int(sys.argv[1])))
s.listen()
time.sleep(1200)'
UDP='import socket, sys, time
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.bind(("127.0.0.1", int(sys.argv[1])))
time.sleep(1200)'

# Name, protocol, port, who runs it.
ROWS=(
  "user-tcp tcp 47201 user"
  "root-tcp tcp 47202 root"
  "user-udp udp 47203 user"
  "root-udp udp 47204 root"
)
PORTS=47201,47202,47203,47204

echo "== Asking for sudo once"
sudo -v

started=()
stop() {
  [ "${#started[@]}" -eq 0 ] || sudo kill "${started[@]}" 2>/dev/null || true
  rm -rf "$WORK"
}
trap stop EXIT

echo "== Starting the listeners"
for row in "${ROWS[@]}"; do
  set -- $row
  code=$TCP
  [ "$2" = udp ] && code=$UDP
  if [ "$4" = root ]; then
    sudo "$PY" -c "$code" "$3" >"$WORK/$1.log" 2>&1 &
  else
    "$PY" -c "$code" "$3" >"$WORK/$1.log" 2>&1 &
  fi
done

lsof_pid() {
  if [ "$1" = tcp ]; then
    sudo lsof -nP -iTCP:"$2" -sTCP:LISTEN -t 2>/dev/null | head -n 1
  else
    sudo lsof -nP -iUDP:"$2" -t 2>/dev/null | head -n 1
  fi
}

PIDS=()
for row in "${ROWS[@]}"; do
  set -- $row
  pid=
  for _ in $(seq 1 40); do
    pid=$(lsof_pid "$2" "$3" || true)
    [ -z "$pid" ] || break
    sleep 0.5
  done
  if [ -z "$pid" ]; then
    echo "::error::no $2 listener on port $3"
    cat "$WORK"/*.log || true
    exit 1
  fi
  PIDS+=("$pid")
  started+=("$pid")
  echo "$1: port $3, PID $pid (sudo lsof)"
done

{
  echo "runner image: ${ImageOS:-none} ${ImageVersion:-}"
  echo "os: $(sw_vers -productName) $(sw_vers -productVersion) ($(sw_vers -buildVersion))"
  echo "uname -m: $ARCH"
  echo "cpu: $(sysctl -n machdep.cpu.brand_string 2>/dev/null || echo unknown)"
  echo "hw.optional.arm64: $(sysctl -n hw.optional.arm64 2>/dev/null || echo absent)"
  echo "sysctl.proc_translated (Rosetta): $(sysctl -n sysctl.proc_translated 2>/dev/null || echo absent)"
  echo "SIP: $(csrutil status 2>/dev/null || echo unknown)"
  echo "python: $("$PY" -c 'import platform, sys; print(sys.version.split()[0], platform.machine())')"
} >"$OUT/$P-os.txt"
cat "$OUT/$P-os.txt"
if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || echo 0)" = 1 ] && [ "$ARCH" = x86_64 ]; then
  echo "::warning::x86_64 under Rosetta on Apple silicon: still an arm64 kernel, not the Intel check"
fi

status=0
echo "== Probe as the current user"
"$PY" -I scripts/spikes/s4-2-probe.py --ports "$PORTS" --json "$OUT/$P-user.json" \
  --dump-dir "$OUT" --dump-prefix "$P" || status=1
echo "== Probe as root"
sudo "$PY" -I scripts/spikes/s4-2-probe.py --ports "$PORTS" --json "$WORK/root.json" || status=1
sudo cat "$WORK/root.json" >"$OUT/$P-root.json" 2>/dev/null || status=1

echo "== netstat -anv as the current user"
{
  for proto in tcp udp; do
    echo "netstat -anv -p $proto (header and the spike's ports)"
    netstat -anv -p "$proto" | awk 'NR <= 2 || /\.4720[1-4] /'
    echo
  done
} >"$OUT/$P-netstat.txt" 2>&1 || true
cat "$OUT/$P-netstat.txt"

# The table: lsof's PID next to what each probe run read.
"$PY" -I - "$OUT" "$P" "${ROWS[@]}" "--pids" "${PIDS[@]}" >"$OUT/$P.md" <<'PYEOF' || status=1
import json, sys
out, p = sys.argv[1], sys.argv[2]
rest = sys.argv[3:]
i = rest.index("--pids")
rows, pids = rest[:i], rest[i + 1:]
runs = {}
for who in ("user", "root"):
    try:
        with open(f"{out}/{p}-{who}.json") as f:
            runs[who] = json.load(f)
    except (OSError, ValueError):
        runs[who] = {"sockets": []}
def find(run, proto, port):
    return next((s for s in run["sockets"] if s["proto"] == proto and s["port"] == port), None)
def cell(s, pid):
    if s is None:
        return "not listed"
    ok = "right" if s["so_last_pid"] == pid else "WRONG"
    return f"{s['so_last_pid']} ({ok}), e_pid {s['so_e_pid']}, uid {s['so_uid']}"
macos = runs["user"].get("macos", "?")
print(f"| {p}, macOS {macos} | sudo lsof PID | probe as the user: so_last_pid | probe as root: so_last_pid |")
print("|---|---|---|---|")
verdict = True
for row, pid in zip(rows, pids):
    name, proto, port, who = row.split()
    pid, port = int(pid), int(port)
    u, r = find(runs["user"], proto, port), find(runs["root"], proto, port)
    if u is None or u["so_last_pid"] != pid:
        verdict = False
    print(f"| {name} ({proto} 127.0.0.1:{port}, as {who}) | {pid} | {cell(u, pid)} | {cell(r, pid)} |")
print()
print(f"Root listeners' PIDs read without root: {'PASS' if verdict else 'FAIL'} on {p}")
PYEOF
cat "$OUT/$P.md"

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  {
    cat "$OUT/$P.md"
    echo
    echo '```'
    cat "$OUT/$P-os.txt"
    echo '```'
  } >>"$GITHUB_STEP_SUMMARY"
fi
# Every file in the log too, for a reader who can't download the artifact.
for f in "$OUT/$P"*; do
  echo "::group::$(basename "$f")"
  echo "=== BEGIN $(basename "$f")"
  cat "$f"
  echo "=== END $(basename "$f")"
  echo "::endgroup::"
done
exit "$status"
