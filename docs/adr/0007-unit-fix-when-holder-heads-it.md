# ADR 0007: A systemd unit is the fix only when the holder heads it

- **Status:** Accepted
- **Date:** 2026-12-03
- **Decider:** João Vitor Pina (picked overnight on his go-ahead to take the recommended option, for his review)

## Context

`explain()` suggests a fix for the port's holder, R (architecture §7). Since #84, the fix was `StopUnit` (`systemctl [--user] stop <unit>`) whenever a systemd unit ran the holder or any of its ancestors, the nearest one winning.

#85 captured shell-started listeners on the ubuntu-24.04 runner. Everything a job starts there runs inside the runner's own `hosted-compute-agent.service`: the agent starts the job's shell, and the shell starts the server. So the why text for a plain `python3 -m http.server` said to stop `hosted-compute-agent.service`, which would end the job, and with it every process the agent runs (PR #220). The same shape appears off CI wherever a unit runs something that launches other programs: a service whose `ExecStart` is `npm start` or `sh -c`, a desktop session that puts an app and everything it starts in one `app-*.service`, or a CI agent on a developer's own machine. Stopping the unit stops far more than the port's holder.

Spike S4.3a ([spikes.md](../spikes.md#s43-supervisors)) checks that `explain` names the right processes for each common supervisor, systemd included, before the kill rule is written, so this had to be settled there.

Its first run, [47073805409](https://github.com/joaovitorpina/Navaja/actions/runs/47073805409) on `0a7c2e7`, tried option 1 alone and failed one row: pm2 in cluster mode on ubuntu-24.04. pm2's daemon starts inside the runner's agent unit, its launcher exits, and the kernel gives it to PID 1, so its parent runs in no unit and it looked like it headed `hosted-compute-agent.service`.

## Options

1. **The holder's parent is outside the unit.** The unit is the fix only when the holder runs in it and its parent (the next link of its chain, `gather::walk`) doesn't, or when its chain ends at it. It needs the unit of every process on the chain, which the Linux reader already reads from `/proc/<pid>/cgroup` for the holder. It fails for a daemon whose launcher exited (the first run's pm2 row).
2. **The holder is the unit's main process.** Ask systemd for the unit's `MainPID` (D-Bus or `systemctl show`) and compare. Exact for simple services, but it adds a D-Bus client or a subprocess to `gather()`, and a forking service's main PID is the parent that forked the holder, so it needs the same chain comparison anyway.
3. **A denylist of units** never to suggest (`hosted-compute-agent.service` and the like). It fixes the runner, not the shape: any wrapper service or session unit would still be suggested.
4. **The holder is the oldest process in the unit,** and its parent is outside it. The Linux reader lists the unit's processes from its cgroup (`cgroup.procs` in the unit's cgroup and every cgroup below it) and compares their start times. The process systemd started is the oldest one left; a forking service's main process is the oldest once its launcher exits. The parent check of option 1 stays for a parent and child that started in the same clock tick.

## Decision

Option 4.

- The Linux reader's findings cover each holder and each of its ancestors (`sys/linux/mod.rs`), so `Facts` carries the unit of every process on the chain. Each `Finding::SystemdUnit` says whether its process heads the unit (`heads`): no other process in the unit's cgroups started before it. It is `false` when the cgroups or start times can't be read, or the unit holds more than 4096 processes, and in fixtures captured before it existed, so a unit is never the fix by default.
- `explain()` (`fix_for`, `heads_unit`) returns `StopUnit` only when the holder heads its unit and its parent doesn't run in the same unit (with the same scope), or the chain ends at the holder.
- `Holder.unit` is unchanged: the holder's own unit, or its nearest ancestor's, so the why text still shows `systemd unit` for a holder deeper in a unit.

A `systemd-run` unit whose program is the server, `systemd-resolved`, and a forking daemon whose master holds the socket keep `StopUnit`. The runner's controls there, captured again by S4.3a, get `Kill`. pm2's daemon there no longer heads the unit either, and since the picks review (2026-12-03) it gets `StopPm2App` whatever its unit, because killing it stops every pm2 app.

## Consequences

- A service that runs its server through a wrapper (`npm start`, `sh -c`, `uv run`) gets `Kill` for the server, with the unit named. With `Restart=` set, systemd may start it again after the kill. S4.3b (#89) runs after kill and decides how a restart is handled; until then the why text's `systemd unit` line shows where to look.
- `Facts` grows by one finding per ancestor that runs in a unit. The chain is short, and the cgroup file is read once per process. Reading a unit's processes costs one `stat` per process in it; the cap keeps a desktop session's unit cheap.
- `Finding::SystemdUnit` gains `heads` (in the TypeScript bindings too). Older fixtures without it read as `false`; the golden `systemd-service-with-workers` sets it, and S4.3a captures #85's Linux fixtures again.
- macOS and Windows are unaffected: they have no systemd findings. Windows services, which get a copyable command too (architecture §7, Kill), are #87's.
