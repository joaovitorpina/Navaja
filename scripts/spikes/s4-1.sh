#!/usr/bin/env bash
# Spike S4.1 (docs/spikes.md), the runner half on Linux and macOS: does each
# field the Platform trait returns give a value or one classified reason, for
# a listener of each class? spikes.yml's s4-1 job runs it.
#
# It starts three Python listeners on 127.0.0.1, each in a working directory
# of its own and with a marker in its command line: as the runner user, as
# root (sudo) and as a second local user it creates (s41other). Then it runs
# the probe, the #[ignore]d test crates/navaja-ports/tests/s4_1_probe.rs,
# twice: as the runner user, as Navaja runs, and as root, which shows whether
# a `needs_root` is right. The PID of each listener comes from a privileged
# tool (ss or lsof under sudo); the probe checks its own attribution against
# it, and asks the other fields of that PID when it can't attribute.
#
# Results go to $S4_1_DIR (default $RUNNER_TEMP/s4-1): one JSON and one
# Markdown table per run, and os.txt. The tables go to the run summary.
# Exit status: 0 when both runs wrote their JSON, 1 otherwise. A cell that
# fails is a result for the spike, not a failed job.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

OUT=${S4_1_DIR:-${RUNNER_TEMP:-/tmp}/s4-1}
# Listeners' working directories, under /tmp so that every user reaches them.
WORK=/tmp/s4-1
OTHER=s41other
OS=$(uname -s)

LISTENER='import os, socket, sys, time
os.chdir(sys.argv[2])
s = socket.socket()
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(("127.0.0.1", int(sys.argv[1])))
s.listen()
time.sleep(1200)'

mkdir -p "$OUT"
sudo rm -rf "$WORK"
mkdir -p "$WORK"/same "$WORK"/root "$WORK"/other
chmod 755 "$WORK"
chmod 777 "$WORK"/same "$WORK"/root "$WORK"/other

echo "== Building the probe"
exe=$(cargo test -p navaja-ports --test s4_1_probe --no-run --locked --message-format=json |
  python3 -c 'import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if m.get("reason") == "compiler-artifact" and m.get("executable"):
        print(m["executable"])' | tail -n 1)
cp "$exe" "$WORK/probe"
chmod 755 "$WORK/probe"

echo "== Creating the second user ($OTHER)"
if [ "$OS" = Linux ]; then
  id "$OTHER" >/dev/null 2>&1 || sudo useradd --no-create-home --shell /usr/sbin/nologin "$OTHER"
else
  if ! id "$OTHER" >/dev/null 2>&1; then
    sudo dscl . -create "/Users/$OTHER"
    sudo dscl . -create "/Users/$OTHER" UniqueID 5041
    sudo dscl . -create "/Users/$OTHER" PrimaryGroupID 20
    sudo dscl . -create "/Users/$OTHER" UserShell /usr/bin/false
    sudo dscl . -create "/Users/$OTHER" NFSHomeDirectory /var/empty
    sudo dscacheutil -flushcache
  fi
fi
id "$OTHER"

PY=$(python3 -c 'import os, sys; print(os.path.realpath(sys.executable))')
echo "== Python: $PY"

echo "== Starting the listeners"
nohup "$PY" -c "$LISTENER" 47101 "$WORK/same" s4-1-same >"$WORK/same.log" 2>&1 &
sudo nohup "$PY" -c "$LISTENER" 47102 "$WORK/root" s4-1-root >"$WORK/root.log" 2>&1 &
# No nohup here: macOS nohup refuses to run as another user ("can't detach
# from console").
sudo -u "$OTHER" "$PY" -c "$LISTENER" 47103 "$WORK/other" s4-1-other >"$WORK/other.log" 2>&1 &

pid_of() {
  if [ "$OS" = Linux ]; then
    sudo ss -ltnpH "sport = :$1" | grep -o 'pid=[0-9]*' | head -n 1 | cut -d= -f2
  else
    sudo lsof -nP -iTCP:"$1" -sTCP:LISTEN -t | head -n 1
  fi
}

# Plain variables, not an associative array: macOS may run bash 3.2.
PIDS=()
for port in 47101 47102 47103; do
  pid=
  for _ in $(seq 1 40); do
    pid=$(pid_of "$port" || true)
    [ -z "$pid" ] || break
    sleep 0.5
  done
  if [ -z "$pid" ]; then
    echo "::error::no listener on port $port"
    tail -n 20 "$WORK"/*.log || true
    exit 1
  fi
  PIDS+=("$pid")
  echo "port $port: PID $pid"
done

me=$(id -un)
printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
  same "same user" 47101 "${PIDS[0]}" "$WORK/same" s4-1-same python "$me" \
  root root 47102 "${PIDS[1]}" "$WORK/root" s4-1-root python root \
  other "other user" 47103 "${PIDS[2]}" "$WORK/other" s4-1-other python "$OTHER" \
  >"$WORK/targets.tsv"
chmod 644 "$WORK/targets.tsv"
cp "$WORK/targets.tsv" "$OUT/targets.tsv"

os=$(echo "$OS" | tr '[:upper:]' '[:lower:]')
{
  echo "runner image: ${ImageOS:-?} ${ImageVersion:-?}"
  if [ "$OS" = Linux ]; then
    . /etc/os-release
    echo "os: $PRETTY_NAME, kernel $(uname -r)"
    echo "kernel.yama.ptrace_scope: $(cat /proc/sys/kernel/yama/ptrace_scope 2>/dev/null || echo none)"
    echo "/proc mount: $(grep ' /proc ' /proc/mounts)"
  else
    echo "os: $(sw_vers -productName) $(sw_vers -productVersion) ($(sw_vers -buildVersion)), $(uname -m)"
    echo "SIP: $(csrutil status 2>/dev/null || echo unknown)"
  fi
  echo "python: $PY"
} >"$OUT/os.txt"
cat "$OUT/os.txt"

status=0
echo "== Probe as $me"
S4_1_TARGETS="$WORK/targets.tsv" S4_1_OUT="$OUT/$os-runner.json" S4_1_VANTAGE="runner user" \
  "$WORK/probe" s4_1_probe --ignored --exact || status=1
echo "== Probe as root"
sudo env S4_1_TARGETS="$WORK/targets.tsv" S4_1_OUT="$OUT/$os-root.json" S4_1_VANTAGE=root \
  "$WORK/probe" s4_1_probe --ignored --exact || status=1
sudo chown -R "$me" "$OUT"

echo "== Stopping the listeners"
sudo kill "${PIDS[@]}" 2>/dev/null || true

for f in "$OUT/$os-runner.json" "$OUT/$os-root.json"; do
  [ -s "$f" ] || { echo "::error::$f was not written"; status=1; }
done

if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  {
    for f in "$OUT"/*.md; do
      [ -f "$f" ] && cat "$f" && echo
    done
    echo '```'
    cat "$OUT/os.txt"
    echo '```'
  } >>"$GITHUB_STEP_SUMMARY"
fi
cat "$OUT"/*.md 2>/dev/null || true
# The JSON in the log too, for a reader who can't download the artifact.
for f in "$OUT"/*.json; do
  echo "::group::$(basename "$f")"
  echo "=== BEGIN $(basename "$f")"
  cat "$f"
  echo "=== END $(basename "$f")"
  echo "::endgroup::"
done
exit "$status"
