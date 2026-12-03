#!/usr/bin/env bash
# Spike S4.3a (docs/spikes.md, S4.3), on Linux and macOS: for each common
# supervisor, does `explain` choose the topmost socket holder (R, which the
# kill takes) and name the supervisor above it? And S4.3b (#89): does the
# kill free the port and leave every ancestor alive, and which supervisors
# start the server again? spikes.yml's s4-3 job runs it.
#
# Each row starts one supervised server on 127.0.0.1, waits until it
# listens, captures the port with `cargo xtask capture-ports --name
# s4-3-<row> --keep-args` (the arguments are the job's own, so nothing in
# them is secret), and stops it again. The rows: nodemon, `node --watch`,
# dotnet watch, watchexec, uvicorn --reload, pm2 in fork mode and in cluster
# mode, and on Linux a systemd system unit (systemd-run) and a user unit
# (systemd-run --user), a user unit whose holder runs under `sh` in the
# unit (S4.3b), plus two controls with no supervisor: the same
# shell-started Python listeners (TCP and UDP) as #85's fixtures, captured
# with their arguments redacted. The servers (s4-3-server.js, s4-3-app.py,
# s4-3-Program.cs) write their own PID once they listen.
#
# The supervisor's PID comes from the tree, not from Navaja: the PID the
# job started, or for dotnet watch the ancestor running dotnet-watch.dll,
# and for pm2 its daemon's pid file. The socket's holders come from
# `sudo lsof`. Then the check, the #[ignore]d test
# crates/navaja-ports/tests/s4_3_check.rs, runs `explain` on each fixture and
# compares (its doc comment has the rule).
#
# S4.3b: right after each capture, the #[ignore]d test s4_3b_kill (same
# file) plans the kill with plan_kill and carries it out with kill, as
# Navaja would, then watches the port and R's ancestors for 10 s. It kills
# only the tree this job started on that port. A unit whose holder heads it
# is refused (systemd_unit); the job then stops the unit and checks the
# port. s4_3b_table writes the table.
#
# Supervisors are installed at pinned versions: nodemon and pm2 from npm,
# uvicorn from PyPI, watchexec from its GitHub release, checked against the
# SHA-256 in the release's SHA256SUMS first. dotnet is the runner's own SDK,
# whose version goes in os.txt.
#
# Results go to $S4_3_DIR (default $RUNNER_TEMP/s4-3): rows.tsv, the
# check's JSON, Markdown table and why texts, S4.3b's kills.jsonl, stops.tsv
# and Markdown table, os.txt, and each server's log.
# The fixtures go to crates/navaja-ports/tests/fixtures/captured/.
# Exit status: 0 when the check wrote its results, 1 otherwise. A row that
# fails is a result for the spike, not a failed job.
#
# Lifetime: deleted with spikes.yml's s4-3 job (docs/spikes.md, S4.3).
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
ROOT=$PWD

OUT=${S4_3_DIR:-${RUNNER_TEMP:-/tmp}/s4-3}
# Servers, tools and pid files: outside the checkout, so no watcher sees
# the repository and nothing is left in it.
WORK=/tmp/s4-3
OS=$(uname -s)
case "$OS" in
  Linux) RUST_OS=linux ;;
  Darwin) RUST_OS=macos ;;
  *) echo "unsupported OS: $OS" >&2; exit 1 ;;
esac
CAPTURED=crates/navaja-ports/tests/fixtures/captured

NODEMON_VERSION=3.1.14
PM2_VERSION=7.1.2
UVICORN_VERSION=0.55.0
WATCHEXEC_VERSION=2.8.0
# From the v2.8.0 release's SHA256SUMS.
WATCHEXEC_SHA256_LINUX_X64=21839e9840ef592b4d571885ccbd692f54ae5bd4231f3caf29fcf31fa7723afe
WATCHEXEC_SHA256_MACOS_ARM64=8da8bdbfb8568138616a082c05a87224e08d5cb2994feb956426291cf0c6fe10

mkdir -p "$OUT"
sudo rm -rf /tmp/s4-3
mkdir -p "$WORK"/srv "$WORK"/py "$WORK"/pid "$WORK"/log
cp scripts/spikes/s4-3-server.js "$WORK/srv/server.js"
cp scripts/spikes/s4-3-app.py "$WORK/py/app.py"
: > "$OUT/rows.tsv"
: > "$OUT/kills.jsonl"
: > "$OUT/stops.tsv"

export DOTNET_CLI_TELEMETRY_OPTOUT=1 DOTNET_NOLOGO=1 DOTNET_SKIP_FIRST_TIME_EXPERIENCE=1

sha256_check() { # file sha
  echo "$2  $1" | shasum -a 256 -c -
}

echo "== Building xtask and the check"
cargo build -p xtask --locked
XTASK=$ROOT/target/debug/xtask
cargo test -p navaja-ports --test s4_3_check --no-run --locked

echo "== Installing the supervisors"
npm install --prefix "$WORK/npm" --no-save --no-audit --no-fund --ignore-scripts \
  "nodemon@$NODEMON_VERSION" "pm2@$PM2_VERSION"
NODEMON=$WORK/npm/node_modules/nodemon/bin/nodemon.js
PM2=$WORK/npm/node_modules/pm2/bin/pm2
python3 -m venv "$WORK/venv"
"$WORK/venv/bin/pip" install --quiet --disable-pip-version-check "uvicorn==$UVICORN_VERSION"
if [ -n "${S4_3_WATCHEXEC:-}" ]; then
  # A person's run may bring its own watchexec of the same version.
  WATCHEXEC=$S4_3_WATCHEXEC
else
  case "$OS-$(uname -m)" in
    Linux-x86_64) target=x86_64-unknown-linux-gnu sha=$WATCHEXEC_SHA256_LINUX_X64 ;;
    Darwin-arm64) target=aarch64-apple-darwin sha=$WATCHEXEC_SHA256_MACOS_ARM64 ;;
    *) echo "no pinned watchexec for $OS $(uname -m)" >&2; exit 1 ;;
  esac
  archive=watchexec-$WATCHEXEC_VERSION-$target.tar.xz
  curl -fsSL --retry 3 -o "$WORK/$archive" \
    "https://github.com/watchexec/watchexec/releases/download/v$WATCHEXEC_VERSION/$archive"
  (cd "$WORK" && sha256_check "$archive" "$sha")
  tar -xJf "$WORK/$archive" -C "$WORK"
  WATCHEXEC=$WORK/watchexec-$WATCHEXEC_VERSION-$target/watchexec
fi
HAVE_DOTNET=0
if command -v dotnet >/dev/null 2>&1; then
  HAVE_DOTNET=1
  dotnet new console --output "$WORK/dotnet" --name s43app --force >/dev/null
  cp scripts/spikes/s4-3-Program.cs "$WORK/dotnet/Program.cs"
  # Built once first, so that the watch below starts in seconds.
  dotnet build "$WORK/dotnet" --nologo -v quiet
fi

{
  echo "uname: $(uname -a)"
  [ "$OS" = Darwin ] && sw_vers
  [ -f /etc/os-release ] && grep -E '^(PRETTY_NAME|VERSION_ID)=' /etc/os-release
  echo "runner image: ${ImageOS:-?} ${ImageVersion:-?}"
  echo "node: $(node --version)"
  echo "python: $(python3 --version 2>&1)"
  echo "nodemon: $NODEMON_VERSION, pm2: $PM2_VERSION, uvicorn: $UVICORN_VERSION"
  echo "watchexec: $("$WATCHEXEC" --version)"
  if [ "$HAVE_DOTNET" = 1 ]; then echo "dotnet sdk: $(dotnet --version)"; else echo "dotnet: none"; fi
  [ "$OS" = Linux ] && echo "systemd: $(systemctl --version | head -n 1)"
} > "$OUT/os.txt" 2>&1 || true
cat "$OUT/os.txt"

# The PIDs holding a port, from lsof under sudo, comma-separated.
holders() { # tcp|udp port
  local spec
  if [ "$1" = tcp ]; then spec=(-iTCP:"$2" -sTCP:LISTEN); else spec=(-iUDP:"$2"); fi
  sudo lsof -nP -t "${spec[@]}" 2>/dev/null | sort -n | uniq | paste -sd, - || true
}

# Waits until the port is held and, with a pid file, until it is written.
wait_ready() { # tcp|udp port pidfile|-
  local i
  for i in $(seq 1 240); do
    if [ -n "$(holders "$1" "$2")" ] && { [ "$3" = - ] || [ -s "$3" ]; }; then
      return 0
    fi
    sleep 0.5
  done
  return 1
}

# A process and all its descendants, deepest last.
tree() { # pid
  local child
  echo "$1"
  for child in $(pgrep -P "$1" 2>/dev/null || true); do tree "$child"; done
}

# The nearest ancestor of a process whose command line matches a pattern.
ancestor_matching() { # pid pattern
  local pid=$1 ppid
  while [ "$pid" -gt 1 ]; do
    ppid=$(ps -o ppid= -p "$pid" | tr -d ' ')
    [ -n "$ppid" ] || return 1
    if ps -o args= -p "$ppid" | grep -qE -- "$2"; then
      echo "$ppid"
      return 0
    fi
    pid=$ppid
  done
  return 1
}

stop_tree() { # pid...
  local all=() pid
  for pid in "$@"; do
    [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null && all+=($(tree "$pid"))
  done
  [ ${#all[@]} -gt 0 ] || return 0
  kill -TERM "${all[@]}" 2>/dev/null || true
  sleep 1
  kill -KILL "${all[@]}" 2>/dev/null || true
}

# S4.3b: plans and carries out the kill of a row's port through navaja-ports,
# then watches it for 10 s (s4_3b_kill's doc comment has the rule).
kill_row() { # label proto port supervisor_pid|- shell_pid|- kill|systemd_unit
  echo "-- kill $1: holders before $(holders "$2" "$3")"
  S4_3B_ROW=$1 S4_3B_PROTO=$2 S4_3B_PORT=$3 S4_3B_SUPERVISOR=$4 S4_3B_SHELL=$5 \
    S4_3B_EXPECT=$6 S4_3B_OUT=$OUT/kills.jsonl \
    cargo test -p navaja-ports --test s4_3_check --locked -q -- --ignored --exact s4_3b_kill --nocapture ||
    echo "::warning::$1: the kill check failed to run"
  tail -n 1 "$OUT/kills.jsonl"
  echo "-- kill $1: holders after $(holders "$2" "$3")"
}

# S4.3b: stops a refused unit and records whether its port is free.
stop_unit() { # label tcp|udp port command...
  local label=$1 proto=$2 port=$3 freed=no
  shift 3
  "$@" || true
  for _ in $(seq 1 20); do
    if [ -z "$(holders "$proto" "$port")" ]; then freed=yes; break; fi
    sleep 0.25
  done
  printf '%s\t%s\n' "$label" "$freed" >> "$OUT/stops.tsv"
  echo "-- $label: port free after the unit's stop: $freed"
}

# Captures a row and writes its line for the check.
# row label proto port server_pid supervisor_pid holder fix unit note [args]
row() {
  local label=$1 proto=$2 port=$3 server=$4 supervisor=$5 holder=$6 fix=$7 unit=$8 note=$9
  local redact=${10:-} as=${11:-} name fixture
  local extra=() run=("$XTASK")
  [ "$as" = sudo ] && run=(sudo "$XTASK")
  [ "$proto" = udp ] && extra+=(--udp)
  if [ "$redact" = redact ]; then
    name=$label
    fixture=$CAPTURED/$RUST_OS-$proto-$port-$name.json
  else
    name=s4-3-$label
    extra+=(--keep-args)
    fixture=$CAPTURED/$RUST_OS-$proto-$port-$name-keep-args.json
  fi
  echo "-- $label: server $server, supervisor $supervisor, holders $(holders "$proto" "$port")"
  ps -o pid=,ppid=,args= -p "$(tree "${supervisor/#-/$server}" | paste -sd, -)" || true
  if "${run[@]}" capture-ports "$port" --name "$name" "${extra[@]}"; then
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$label" "$fixture" "$server" "$supervisor" \
      "$holder" "$fix" "$unit" "$(holders "$proto" "$port" | sed 's/^$/-/')" "$note" >> "$OUT/rows.tsv"
  else
    echo "::warning::$label: port $port not captured"
  fi
}

not_ready() { # label
  echo "::warning::$1: the server didn't listen in time"
  sed -n '1,200p' "$WORK/log/$1.log" || true
}

srv_env() { # port label
  echo "S43_PORT=$1 S43_PIDFILE=$WORK/pid/$2"
}

echo "== nodemon"
env $(srv_env 47301 nodemon) node "$NODEMON" --watch "$WORK/srv" "$WORK/srv/server.js" \
  > "$WORK/log/nodemon.log" 2>&1 &
sup=$!
if wait_ready tcp 47301 "$WORK/pid/nodemon"; then
  row nodemon tcp 47301 "$(cat "$WORK/pid/nodemon")" "$sup" server kill - "nodemon $NODEMON_VERSION"
  kill_row nodemon tcp 47301 "$sup" $$ kill
else not_ready nodemon; fi
stop_tree "$sup"

echo "== node --watch"
(cd "$WORK/srv" && exec env $(srv_env 47302 node-watch) node --watch server.js) \
  > "$WORK/log/node-watch.log" 2>&1 &
sup=$!
if wait_ready tcp 47302 "$WORK/pid/node-watch"; then
  row node-watch tcp 47302 "$(cat "$WORK/pid/node-watch")" "$sup" server kill - "node $(node --version)"
  kill_row node-watch tcp 47302 "$sup" $$ kill
else not_ready node-watch; fi
stop_tree "$sup"

echo "== dotnet watch"
if [ "$HAVE_DOTNET" = 1 ]; then
  (cd "$WORK/dotnet" && exec env $(srv_env 47303 dotnet-watch) dotnet watch run --non-interactive) \
    > "$WORK/log/dotnet-watch.log" 2>&1 &
  sup=$!
  if wait_ready tcp 47303 "$WORK/pid/dotnet-watch"; then
    server=$(cat "$WORK/pid/dotnet-watch")
    watch=$(ancestor_matching "$server" 'dotnet-watch\.dll' || echo 0) # 0: not found, so the row fails
    row dotnet-watch tcp 47303 "$server" "$watch" server kill - "dotnet sdk $(dotnet --version)"
    kill_row dotnet-watch tcp 47303 "$watch" $$ kill
  else not_ready dotnet-watch; fi
  stop_tree "$sup"
else
  echo "::warning::dotnet-watch: no dotnet SDK on this runner"
fi

echo "== watchexec"
(cd "$WORK/srv" && exec env $(srv_env 47304 watchexec) "$WATCHEXEC" --restart --watch "$WORK/srv" -- node server.js) \
  > "$WORK/log/watchexec.log" 2>&1 &
sup=$!
if wait_ready tcp 47304 "$WORK/pid/watchexec"; then
  row watchexec tcp 47304 "$(cat "$WORK/pid/watchexec")" "$sup" server kill - "watchexec $WATCHEXEC_VERSION, its default shell"
  kill_row watchexec tcp 47304 "$sup" $$ kill
else not_ready watchexec; fi
stop_tree "$sup"

echo "== uvicorn --reload"
# The reloader binds the socket and hands it to the worker it starts, so
# both hold it, and the reloader is the topmost holder.
(cd "$WORK/py" && exec env $(srv_env 47305 uvicorn) "$WORK/venv/bin/uvicorn" app:app --reload \
  --reload-dir "$WORK/py" --host 127.0.0.1 --port 47305 --lifespan off) \
  > "$WORK/log/uvicorn.log" 2>&1 &
sup=$!
if wait_ready tcp 47305 "$WORK/pid/uvicorn"; then
  row uvicorn tcp 47305 "$(cat "$WORK/pid/uvicorn")" "$sup" supervisor kill - "uvicorn $UVICORN_VERSION, the reloader holds the socket"
  kill_row uvicorn tcp 47305 "$sup" $$ kill
else not_ready uvicorn; fi
stop_tree "$sup"

echo "== pm2 (fork mode)"
export PM2_HOME=$WORK/pm2
env $(srv_env 47306 pm2) node "$PM2" start "$WORK/srv/server.js" --name s43-fork \
  > "$WORK/log/pm2.log" 2>&1 || true
if wait_ready tcp 47306 "$WORK/pid/pm2"; then
  row pm2 tcp 47306 "$(cat "$WORK/pid/pm2")" "$(cat "$PM2_HOME/pm2.pid")" server kill - "pm2 $PM2_VERSION, fork mode (its default)"
  kill_row pm2 tcp 47306 "$(cat "$PM2_HOME/pm2.pid")" - kill
else not_ready pm2; fi
node "$PM2" delete s43-fork >> "$WORK/log/pm2.log" 2>&1 || true

echo "== pm2 (cluster mode)"
# Node's cluster: the primary, pm2's daemon, holds the listening socket.
env $(srv_env 47307 pm2-cluster) node "$PM2" start "$WORK/srv/server.js" --name s43-cluster -i 2 \
  >> "$WORK/log/pm2.log" 2>&1 || true
if wait_ready tcp 47307 "$WORK/pid/pm2-cluster"; then
  row pm2-cluster tcp 47307 "$(cat "$WORK/pid/pm2-cluster")" "$(cat "$PM2_HOME/pm2.pid")" supervisor kill - "pm2 $PM2_VERSION, cluster mode (-i 2)"
  kill_row pm2-cluster tcp 47307 "$(cat "$PM2_HOME/pm2.pid")" - kill
else not_ready pm2-cluster; fi
node "$PM2" kill >> "$WORK/log/pm2.log" 2>&1 || true
unset PM2_HOME

if [ "$OS" = Linux ] && [ ! -d /run/systemd/system ]; then
  echo "::warning::systemd rows skipped: systemd is not this machine's init"
elif [ "$OS" = Linux ]; then
  echo "== systemd system unit (systemd-run)"
  sudo systemd-run --unit=navaja-s4-3 --uid="$(id -u)" --gid="$(id -g)" \
    --property=Restart=always --working-directory="$WORK/srv" \
    --setenv=S43_PORT=47308 --setenv=S43_PIDFILE="$WORK/pid/systemd" \
    "$(command -v node)" "$WORK/srv/server.js" > "$WORK/log/systemd.log" 2>&1 || true
  if wait_ready tcp 47308 "$WORK/pid/systemd"; then
    row systemd tcp 47308 "$(cat "$WORK/pid/systemd")" - server stop_unit navaja-s4-3.service "systemd-run, Restart=always"
    kill_row systemd tcp 47308 1 - systemd_unit
    stop_unit systemd tcp 47308 sudo systemctl stop navaja-s4-3.service
  else not_ready systemd; fi
  sudo systemctl stop navaja-s4-3.service 2>/dev/null || true

  echo "== systemd user unit (systemd-run --user)"
  # The runner user has no session; lingering starts its manager.
  sudo loginctl enable-linger "$(id -un)" || true
  export XDG_RUNTIME_DIR=/run/user/$(id -u)
  for _ in $(seq 1 40); do [ -S "$XDG_RUNTIME_DIR/bus" ] && break; sleep 0.5; done
  systemd-run --user --unit=navaja-s4-3-user --property=Restart=always \
    --working-directory="$WORK/srv" \
    --setenv=S43_PORT=47309 --setenv=S43_PIDFILE="$WORK/pid/systemd-user" \
    "$(command -v node)" "$WORK/srv/server.js" > "$WORK/log/systemd-user.log" 2>&1 || true
  if wait_ready tcp 47309 "$WORK/pid/systemd-user"; then
    row systemd-user tcp 47309 "$(cat "$WORK/pid/systemd-user")" - server stop_unit navaja-s4-3-user.service "systemd-run --user, Restart=always"
    manager=$(ps -o ppid= -p "$(cat "$WORK/pid/systemd-user")" | tr -d ' ')
    kill_row systemd-user tcp 47309 "$manager" - systemd_unit
    stop_unit systemd-user tcp 47309 systemctl --user stop navaja-s4-3-user.service
  else not_ready systemd-user; fi
  systemctl --user stop navaja-s4-3-user.service 2>/dev/null || true

  echo "== systemd user unit, holder under sh (S4.3b)"
  # The holder doesn't head its unit (its parent, sh, runs in it), so the
  # plan kills it (ADR 0007); sh then exits and Restart=always starts the
  # unit again. The user's systemd manager is the supervisor.
  systemd-run --user --unit=navaja-s4-3-deep --property=Restart=always \
    --working-directory="$WORK/srv" \
    --setenv=S43_PORT=47310 --setenv=S43_PIDFILE="$WORK/pid/systemd-deep" \
    /bin/sh -c "$(command -v node) server.js; true" > "$WORK/log/systemd-deep.log" 2>&1 || true
  if wait_ready tcp 47310 "$WORK/pid/systemd-deep"; then
    deep=$(cat "$WORK/pid/systemd-deep")
    shpid=$(ps -o ppid= -p "$deep" | tr -d ' ')
    manager=$(ps -o ppid= -p "$shpid" | tr -d ' ')
    ps -o pid=,ppid=,args= -p "$deep,$shpid,$manager" || true
    kill_row systemd-deep tcp 47310 "$manager" - kill
  else not_ready systemd-deep; fi
  systemctl --user stop navaja-s4-3-deep.service 2>/dev/null || true
fi

if [ "$OS" = Linux ]; then
  echo "== controls: no supervisor (#85's shell-started listeners)"
  # The same commands as #85's fixtures, captured again now that the Linux
  # findings carry the ancestors' units, with arguments redacted.
  bash -c 'python3 -m http.server 8765 --bind 127.0.0.1 --directory "$RUNNER_TEMP"; true' \
    > /dev/null 2>&1 &
  ctl_tcp=$!
  python3 -c 'import socket, time; s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.bind(("127.0.0.1", 8767)); time.sleep(600)' &
  ctl_udp=$!
  if wait_ready tcp 8765 - && wait_ready udp 8767 -; then
    row shell-python tcp 8765 "$(holders tcp 8765)" - server kill - "control: python launched by the job's shell" redact
    row python udp 8767 "$(holders udp 8767)" - server kill - "control: a bound UDP socket" redact
    kill_row shell-python tcp 8765 - $$ kill
    kill_row python udp 8767 - $$ kill
  else not_ready controls; fi
  stop_tree "$ctl_tcp" "$ctl_udp"
  # #85's systemd-resolved fixture, captured again as root: a unit its
  # holder heads, so the fix stays stop_unit (ADR 0007).
  resolved=$(holders tcp 53)
  if [ -d /run/systemd/system ] && [ -n "$resolved" ]; then
    row systemd-resolved-as-root tcp 53 "${resolved%%,*}" - server stop_unit systemd-resolved.service \
      "control: systemd-resolved, captured as root" redact sudo
  else
    echo "::warning::systemd-resolved: nothing listens on TCP 53"
  fi
fi

echo "== Checking explain on each capture"
S4_3_ROWS=$OUT/rows.tsv S4_3_OUT=$OUT/s4-3-$RUST_OS.json \
  cargo test -p navaja-ports --test s4_3_check --locked -- --ignored --exact s4_3_check
echo "== S4.3b: the kills"
S4_3B_OUT=$OUT/kills.jsonl S4_3B_MD=$OUT/s4-3b-$RUST_OS.md S4_3B_STOPS=$OUT/stops.tsv \
  cargo test -p navaja-ports --test s4_3_check --locked -q -- --ignored --exact s4_3b_table --nocapture ||
  echo "::warning::S4.3b: the table wasn't written"
cat "$OUT/s4-3b-$RUST_OS.md" 2>/dev/null || true
cp "$WORK"/log/*.log "$OUT/" 2>/dev/null || true
test -s "$OUT/s4-3-$RUST_OS.json"
cat "$OUT/s4-3-$RUST_OS.md" "$OUT/s4-3-$RUST_OS-why.txt"
