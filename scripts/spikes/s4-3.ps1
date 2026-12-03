# Spike S4.3a (docs/spikes.md, S4.3), on Windows: for each common
# supervisor, does `explain` choose the topmost socket holder (R, which the
# kill takes) and name the supervisor above it? spikes.yml's s4-3 job runs
# it, in pwsh; s4-3.sh is the Linux and macOS half, and its comment says
# more.
#
# The rows: nodemon, `node --watch`, dotnet watch, watchexec, uvicorn
# --reload, pm2 in fork mode and in cluster mode. Each server writes its own
# PID once it listens; the supervisor's PID comes from the tree (the process
# the job started, the nearest ancestor whose command line names it, or
# pm2's pid file), and the socket's owner from Get-NetTCPConnection. Each row
# is captured with `cargo xtask capture-ports --name s4-3-<row> --keep-args`,
# then the check, the #[ignore]d test crates/navaja-ports/tests/s4_3_check.rs,
# compares `explain` with the tree.
#
# S4.3b (#89): right after each capture, the #[ignore]d test s4_3b_kill in
# the same file plans the kill with plan_kill and carries it out with kill,
# as Navaja would (TerminateProcess), then watches the port and R's
# ancestors for 10 s; s4_3b_table writes the table. It kills only the tree
# this job started on that port.
#
# Results go to $env:S4_3_DIR (default $env:RUNNER_TEMP\s4-3), the fixtures
# to crates\navaja-ports\tests\fixtures\captured\. Exit status: 0 when the
# check wrote its results. A row that fails is a result, not a failed job.
#
# Lifetime: deleted with spikes.yml's s4-3 job (docs/spikes.md, S4.3).
$ErrorActionPreference = 'Stop'

$repo = (git rev-parse --show-toplevel).Trim()
Set-Location $repo
$out = if ($env:S4_3_DIR) { $env:S4_3_DIR } else { Join-Path $env:RUNNER_TEMP 's4-3' }
$work = 'C:\s4-3'
$captured = 'crates/navaja-ports/tests/fixtures/captured'
$utf8 = [Text.UTF8Encoding]::new($false)

$nodemonVersion = '3.1.14'
$pm2Version = '7.1.2'
$uvicornVersion = '0.55.0'
$watchexecVersion = '2.8.0'
# From the v2.8.0 release's SHA256SUMS.
$watchexecSha256 = '0c872fc18c8e801f21614c6daf2504a5826d5c705bb67f7a583d879f5410d9ea'

$env:DOTNET_CLI_TELEMETRY_OPTOUT = '1'
$env:DOTNET_NOLOGO = '1'
$env:DOTNET_SKIP_FIRST_TIME_EXPERIENCE = '1'

New-Item -ItemType Directory -Force -Path $out | Out-Null
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
foreach ($d in 'srv', 'py', 'pid', 'log') {
  New-Item -ItemType Directory -Force -Path (Join-Path $work $d) | Out-Null
}
Copy-Item "$repo\scripts\spikes\s4-3-server.js" "$work\srv\server.js"
Copy-Item "$repo\scripts\spikes\s4-3-app.py" "$work\py\app.py"
$rows = Join-Path $out 'rows.tsv'
[IO.File]::WriteAllText($rows, '', $utf8)
$kills = Join-Path $out 'kills.jsonl'
[IO.File]::WriteAllText($kills, '', $utf8)

function Check([string] $what) {
  if ($LASTEXITCODE -ne 0) { throw "$what failed ($LASTEXITCODE)" }
}

Write-Host '== Building xtask and the check'
cargo build -p xtask --locked; Check 'building xtask'
$xtask = "$repo\target\debug\xtask.exe"
cargo test -p navaja-ports --test s4_3_check --no-run --locked; Check 'building the check'

Write-Host '== Installing the supervisors'
npm install --prefix "$work\npm" --no-save --no-audit --no-fund --ignore-scripts "nodemon@$nodemonVersion" "pm2@$pm2Version"
Check 'npm install'
$nodemon = "$work\npm\node_modules\nodemon\bin\nodemon.js"
$pm2 = "$work\npm\node_modules\pm2\bin\pm2"
python -m venv "$work\venv"; Check 'python -m venv'
& "$work\venv\Scripts\python.exe" -m pip install --quiet --disable-pip-version-check "uvicorn==$uvicornVersion"
Check 'pip install'
$zip = "$work\watchexec-$watchexecVersion-x86_64-pc-windows-msvc.zip"
Invoke-WebRequest -UseBasicParsing -Uri "https://github.com/watchexec/watchexec/releases/download/v$watchexecVersion/watchexec-$watchexecVersion-x86_64-pc-windows-msvc.zip" -OutFile $zip
$hash = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
if ($hash -ne $watchexecSha256) { throw "watchexec's SHA-256 is $hash, not $watchexecSha256" }
Expand-Archive -Path $zip -DestinationPath $work
$watchexec = "$work\watchexec-$watchexecVersion-x86_64-pc-windows-msvc\watchexec.exe"
$haveDotnet = [bool] (Get-Command dotnet -ErrorAction SilentlyContinue)
if ($haveDotnet) {
  dotnet new console --output "$work\dotnet" --name s43app --force | Out-Null; Check 'dotnet new'
  Copy-Item "$repo\scripts\spikes\s4-3-Program.cs" "$work\dotnet\Program.cs" -Force
  dotnet build "$work\dotnet" --nologo -v quiet; Check 'dotnet build'
}

$os = @(
  "os: $((Get-CimInstance Win32_OperatingSystem).Caption) $([Environment]::OSVersion.Version)",
  "runner image: $env:ImageOS $env:ImageVersion",
  "node: $(node --version)",
  "python: $(python --version 2>&1)",
  "nodemon: $nodemonVersion, pm2: $pm2Version, uvicorn: $uvicornVersion",
  "watchexec: $(& $watchexec --version)",
  "dotnet sdk: $(if ($haveDotnet) { dotnet --version } else { 'none' })"
)
[IO.File]::WriteAllLines((Join-Path $out 'os.txt'), [string[]] $os, $utf8)
$os | ForEach-Object { Write-Host $_ }

# The PIDs that own the listening socket, comma-separated.
function Holders([int] $port) {
  $p = Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue |
    Select-Object -ExpandProperty OwningProcess | Sort-Object -Unique
  ($p | ForEach-Object { [string] $_ }) -join ','
}

function WaitReady([int] $port, [string] $pidFile) {
  for ($i = 0; $i -lt 240; $i++) {
    if ((Holders $port) -and (Test-Path $pidFile) -and (Get-Item $pidFile).Length -gt 0) { return $true }
    Start-Sleep -Milliseconds 500
  }
  $false
}

function Proc([int] $id) {
  Get-CimInstance Win32_Process -Filter "ProcessId=$id" -ErrorAction SilentlyContinue
}

# The nearest ancestor whose command line matches a pattern.
function AncestorMatching([int] $id, [string] $pattern) {
  $p = Proc $id
  for ($i = 0; $p -and $i -lt 20; $i++) {
    $parent = Proc ([int] $p.ParentProcessId)
    if (-not $parent) { return $null }
    if ($parent.CommandLine -match $pattern) { return [int] $parent.ProcessId }
    $p = $parent
  }
  $null
}

function ShowTree([int] $id) {
  $p = Proc $id
  for ($i = 0; $p -and $i -lt 10; $i++) {
    Write-Host ("   {0} <- {1}: {2}" -f $p.ProcessId, $p.ParentProcessId, $p.CommandLine)
    $p = Proc ([int] $p.ParentProcessId)
  }
}

function StopTree([int] $id) {
  if ($id) { taskkill /T /F /PID $id 2>&1 | Out-Null }
  $global:LASTEXITCODE = 0
}

function Row([string] $label, [int] $port, [int] $server, $supervisor, [string] $holder, [string] $note) {
  # A supervisor the job couldn't find is PID 0, which no chain holds, so
  # the row fails rather than passing as one with no supervisor.
  $sup = if ($supervisor) { [string] $supervisor } else { '0' }
  $held = Holders $port
  Write-Host "-- ${label}: server $server, supervisor $sup, holders $held"
  ShowTree $server
  & $xtask capture-ports $port --name "s4-3-$label" --keep-args
  if ($LASTEXITCODE -ne 0) {
    Write-Output "::warning::${label}: port $port not captured"
    $global:LASTEXITCODE = 0
    return
  }
  $fixture = "$captured/windows-tcp-$port-s4-3-$label-keep-args.json"
  $line = @($label, $fixture, $server, $sup, $holder, 'kill', '-', $(if ($held) { $held } else { '-' }), $note) -join "`t"
  [IO.File]::AppendAllText($rows, "$line`n", $utf8)
}

# S4.3b: plans and carries out the kill of a row's port through navaja-ports,
# then watches it for 10 s (s4_3b_kill's doc comment has the rule).
function KillRow([string] $label, [int] $port, $supervisor, $shell) {
  Write-Host "-- kill ${label}: holders before $(Holders $port)"
  $env:S4_3B_ROW = $label
  $env:S4_3B_PROTO = 'tcp'
  $env:S4_3B_PORT = [string] $port
  $env:S4_3B_SUPERVISOR = if ($supervisor) { [string] $supervisor } else { '-' }
  $env:S4_3B_SHELL = if ($shell) { [string] $shell } else { '-' }
  $env:S4_3B_EXPECT = 'kill'
  $env:S4_3B_OUT = $kills
  cargo test -p navaja-ports --test s4_3_check --locked -q -- --ignored --exact s4_3b_kill --nocapture
  if ($LASTEXITCODE -ne 0) {
    Write-Output "::warning::${label}: the kill check failed to run"
    $global:LASTEXITCODE = 0
  }
  Get-Content $kills -Tail 1
  Write-Host "-- kill ${label}: holders after $(Holders $port)"
}

function NotReady([string] $label) {
  Write-Output "::warning::${label}: the server didn't listen in time"
  Get-ChildItem "$work\log\$label*" -ErrorAction SilentlyContinue | ForEach-Object { Get-Content $_ -TotalCount 200 }
}

function SrvEnv([int] $port, [string] $label) {
  $env:S43_PORT = [string] $port
  $env:S43_PIDFILE = "$work\pid\$label"
}

function StartRow([string] $label, [string] $file, [string[]] $argList, [string] $dir) {
  Start-Process $file -ArgumentList $argList -WorkingDirectory $dir -NoNewWindow -PassThru `
    -RedirectStandardOutput "$work\log\$label.out.log" -RedirectStandardError "$work\log\$label.err.log"
}

Write-Host '== nodemon'
SrvEnv 47301 'nodemon'
$p = StartRow 'nodemon' 'node' @("`"$nodemon`"", '--watch', "`"$work\srv`"", "`"$work\srv\server.js`"") "$work\srv"
if (WaitReady 47301 "$work\pid\nodemon") {
  Row 'nodemon' 47301 ([int] (Get-Content "$work\pid\nodemon")) $p.Id 'server' "nodemon $nodemonVersion"
  KillRow 'nodemon' 47301 $p.Id $PID
} else { NotReady 'nodemon' }
StopTree $p.Id

Write-Host '== node --watch'
SrvEnv 47302 'node-watch'
$p = StartRow 'node-watch' 'node' @('--watch', 'server.js') "$work\srv"
if (WaitReady 47302 "$work\pid\node-watch") {
  Row 'node-watch' 47302 ([int] (Get-Content "$work\pid\node-watch")) $p.Id 'server' "node $(node --version)"
  KillRow 'node-watch' 47302 $p.Id $PID
} else { NotReady 'node-watch' }
StopTree $p.Id

Write-Host '== dotnet watch'
if ($haveDotnet) {
  SrvEnv 47303 'dotnet-watch'
  $p = StartRow 'dotnet-watch' 'dotnet' @('watch', 'run', '--non-interactive') "$work\dotnet"
  if (WaitReady 47303 "$work\pid\dotnet-watch") {
    $server = [int] (Get-Content "$work\pid\dotnet-watch")
    $watch = AncestorMatching $server 'dotnet-watch\.dll'
    Row 'dotnet-watch' 47303 $server $watch 'server' "dotnet sdk $(dotnet --version)"
    KillRow 'dotnet-watch' 47303 $watch $PID
  } else { NotReady 'dotnet-watch' }
  StopTree $p.Id
} else {
  Write-Output '::warning::dotnet-watch: no dotnet SDK on this runner'
}

Write-Host '== watchexec'
SrvEnv 47304 'watchexec'
$p = StartRow 'watchexec' $watchexec @('--restart', '--watch', "`"$work\srv`"", '--', 'node', 'server.js') "$work\srv"
if (WaitReady 47304 "$work\pid\watchexec") {
  Row 'watchexec' 47304 ([int] (Get-Content "$work\pid\watchexec")) $p.Id 'server' "watchexec $watchexecVersion, its default shell"
  KillRow 'watchexec' 47304 $p.Id $PID
} else { NotReady 'watchexec' }
StopTree $p.Id

Write-Host '== uvicorn --reload'
# uvicorn.exe is a launcher, and a venv's python.exe starts the base
# interpreter, so the reloader that binds the socket is the nearest
# ancestor of the worker whose command line has --reload.
SrvEnv 47305 'uvicorn'
$p = StartRow 'uvicorn' "$work\venv\Scripts\uvicorn.exe" @('app:app', '--reload', '--reload-dir', "`"$work\py`"", '--host', '127.0.0.1', '--port', '47305', '--lifespan', 'off') "$work\py"
if (WaitReady 47305 "$work\pid\uvicorn") {
  $server = [int] (Get-Content "$work\pid\uvicorn")
  $reloader = AncestorMatching $server '--reload'
  Row 'uvicorn' 47305 $server $reloader 'supervisor' "uvicorn $uvicornVersion, the reloader holds the socket"
  KillRow 'uvicorn' 47305 $reloader $PID
} else { NotReady 'uvicorn' }
StopTree $p.Id

Write-Host '== pm2 (fork mode)'
$env:PM2_HOME = "$work\pm2"
SrvEnv 47306 'pm2'
node $pm2 start "$work\srv\server.js" --name s43-fork *> "$work\log\pm2.log"
$global:LASTEXITCODE = 0
if (WaitReady 47306 "$work\pid\pm2") {
  Row 'pm2' 47306 ([int] (Get-Content "$work\pid\pm2")) ([int] (Get-Content "$env:PM2_HOME\pm2.pid")) 'server' "pm2 $pm2Version, fork mode (its default)"
  KillRow 'pm2' 47306 ([int] (Get-Content "$env:PM2_HOME\pm2.pid")) $null
} else { NotReady 'pm2' }
node $pm2 delete s43-fork *>> "$work\log\pm2.log"

Write-Host '== pm2 (cluster mode)'
SrvEnv 47307 'pm2-cluster'
node $pm2 start "$work\srv\server.js" --name s43-cluster -i 2 *>> "$work\log\pm2.log"
$global:LASTEXITCODE = 0
if (WaitReady 47307 "$work\pid\pm2-cluster") {
  Row 'pm2-cluster' 47307 ([int] (Get-Content "$work\pid\pm2-cluster")) ([int] (Get-Content "$env:PM2_HOME\pm2.pid")) 'supervisor' "pm2 $pm2Version, cluster mode (-i 2)"
  KillRow 'pm2-cluster' 47307 ([int] (Get-Content "$env:PM2_HOME\pm2.pid")) $null
} else { NotReady 'pm2-cluster' }
node $pm2 kill *>> "$work\log\pm2.log"
$global:LASTEXITCODE = 0
Remove-Item Env:PM2_HOME

Write-Host '== Checking explain on each capture'
$env:S4_3_ROWS = $rows
$env:S4_3_OUT = Join-Path $out 's4-3-windows.json'
cargo test -p navaja-ports --test s4_3_check --locked -- --ignored --exact s4_3_check
Check 'the check'
Write-Host '== S4.3b: the kills'
$env:S4_3B_OUT = $kills
$env:S4_3B_MD = Join-Path $out 's4-3b-windows.md'
cargo test -p navaja-ports --test s4_3_check --locked -q -- --ignored --exact s4_3b_table --nocapture
if ($LASTEXITCODE -ne 0) {
  Write-Output "::warning::S4.3b: the table wasn't written"
  $global:LASTEXITCODE = 0
}
Get-Content $env:S4_3B_MD -ErrorAction SilentlyContinue
Copy-Item "$work\log\*" $out -ErrorAction SilentlyContinue
Get-Content (Join-Path $out 's4-3-windows.md'), (Join-Path $out 's4-3-windows-why.txt')
if (-not (Test-Path $env:S4_3_OUT)) { throw 'the check wrote no results' }
