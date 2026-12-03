# Spike S4.1 (docs/spikes.md), the runner half on Windows: does each field
# the Platform trait returns give a value or one classified reason, for a
# listener of each class? spikes.yml's s4-1 job runs it, in pwsh.
#
# Listeners (s4-1-listener.ps1, Windows PowerShell 5.1, on 127.0.0.1):
# - runner: as the runner's account, an administrator whose runner already
#   runs elevated (its full token), so its processes are elevated;
# - standard user: as s41std, a local user it creates, through
#   Start-Process -Credential;
# - SYSTEM: a scheduled task as LocalSystem;
# - WOW64: the 32-bit PowerShell from SysWOW64, as the runner's account;
# - PPL: a listener a protected process already holds (wininit or services).
# Then the probe, the #[ignore]d test crates/navaja-ports/tests/s4_1_probe.rs,
# runs twice: as the runner's account (elevated) and as s41std (a standard
# user, unelevated). The runner's job runs with its full token, so it can't
# give an ordinary user's UAC split token, so the same-user rows with UAC on come from a person's run
# (s4-1-person.ps1).
#
# Results go to $env:S4_1_DIR (default $env:RUNNER_TEMP\s4-1): one JSON and
# one Markdown table per run, os.txt and privileges.txt. The tables go to the
# run summary. Exit status: 0 when both runs wrote their JSON. A cell that
# fails is a result for the spike, not a failed job.
$ErrorActionPreference = 'Stop'

$repo = (git rev-parse --show-toplevel).Trim()
Set-Location $repo
$out = if ($env:S4_1_DIR) { $env:S4_1_DIR } else { Join-Path $env:RUNNER_TEMP 's4-1' }
$work = 'C:\s4-1'
$ps64 = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
$ps32 = "$env:SystemRoot\SysWOW64\WindowsPowerShell\v1.0\powershell.exe"
$utf8 = [Text.UTF8Encoding]::new($false)

New-Item -ItemType Directory -Force -Path $out | Out-Null
if (Test-Path $work) { Remove-Item -Recurse -Force $work }
foreach ($d in 'runner', 'std', 'system', 'wow64', 'out') {
  New-Item -ItemType Directory -Force -Path (Join-Path $work $d) | Out-Null
}
# Everyone (by SID, so any display language works) may read and write.
icacls $work /grant '*S-1-1-0:(OI)(CI)F' | Out-Null
Copy-Item "$repo\scripts\spikes\s4-1-listener.ps1" "$work\listener.ps1"

Write-Host '== Building the probe'
$exe = cargo test -p navaja-ports --test s4_1_probe --no-run --locked --message-format=json |
  ForEach-Object { $_ | ConvertFrom-Json } |
  Where-Object { $_.reason -eq 'compiler-artifact' -and $_.PSObject.Properties['executable'] -and $_.executable } |
  Select-Object -Last 1 -ExpandProperty executable
if ($LASTEXITCODE -ne 0 -or -not $exe) { throw 'building the probe failed' }
Copy-Item $exe "$work\probe.exe"

Write-Host '== Creating the standard user (s41std)'
$plain = 'S41!' + [guid]::NewGuid().ToString('N')
$secure = ConvertTo-SecureString $plain -AsPlainText -Force
if (Get-LocalUser -Name s41std -ErrorAction SilentlyContinue) { Remove-LocalUser -Name s41std }
New-LocalUser -Name s41std -Password $secure -PasswordNeverExpires -AccountNeverExpires | Out-Null
$cred = [pscredential]::new("$env:COMPUTERNAME\s41std", $secure)
# Start-Process -Credential goes through the Secondary Logon service.
Set-Service seclogon -StartupType Manual
Start-Service seclogon

function ListenerArgs([int] $port, [string] $dir, [string] $marker) {
  @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "$work\listener.ps1",
    '-Port', $port, '-Dir', $dir, '-Marker', $marker)
}

Write-Host '== Starting the listeners'
Start-Process $ps64 -ArgumentList (ListenerArgs 47111 "$work\runner" 's4-1-runner') -WindowStyle Hidden | Out-Null
Start-Process $ps64 -Credential $cred -WorkingDirectory "$work\std" -ArgumentList (ListenerArgs 47112 "$work\std" 's4-1-std') -WindowStyle Hidden | Out-Null
$action = New-ScheduledTaskAction -Execute $ps64 -Argument ((ListenerArgs 47113 "$work\system" 's4-1-system') -join ' ')
$principal = New-ScheduledTaskPrincipal -UserId 'S-1-5-18' -LogonType ServiceAccount -RunLevel Highest
Register-ScheduledTask -TaskName s41system -Action $action -Principal $principal -Force | Out-Null
Start-ScheduledTask -TaskName s41system
Start-Process $ps32 -ArgumentList (ListenerArgs 47114 "$work\wow64" 's4-1-wow64') -WindowStyle Hidden | Out-Null

function PidOf([int] $port) {
  for ($i = 0; $i -lt 60; $i++) {
    $c = Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($c) { return [int] $c.OwningProcess }
    Start-Sleep -Milliseconds 500
  }
  throw "no listener on port $port"
}

$me = "$env:USERDOMAIN\$env:USERNAME"
$rows = @(
  @('runner', 'runner account (elevated)', 47111, (PidOf 47111), "$work\runner", 's4-1-runner', 'System32\WindowsPowerShell', $me),
  @('std', 'standard user', 47112, (PidOf 47112), "$work\std", 's4-1-std', 'System32\WindowsPowerShell', "$env:COMPUTERNAME\s41std"),
  @('system', 'SYSTEM', 47113, (PidOf 47113), "$work\system", 's4-1-system', 'System32\WindowsPowerShell', 'NT AUTHORITY\SYSTEM'),
  @('wow64', 'WOW64 (32-bit), runner account', 47114, (PidOf 47114), "$work\wow64", 's4-1-wow64', 'SysWOW64\WindowsPowerShell', $me)
)

# A protected process that already listens: wininit or services, else lsass.
$ppl = $null
foreach ($name in 'wininit', 'services', 'lsass') {
  $procIds = @(Get-Process -Name $name -ErrorAction SilentlyContinue | ForEach-Object Id)
  $ppl = Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue |
    Where-Object { $procIds -contains $_.OwningProcess } | Select-Object -First 1
  if ($ppl) {
    $rows += , @('ppl', "PPL ($name.exe)", $ppl.LocalPort, $ppl.OwningProcess, '-', '-', "$name.exe", 'NT AUTHORITY\SYSTEM')
    break
  }
}
if (-not $ppl) { Write-Host '::warning::no protected process holds a listener; the PPL row is missing' }

$tsv = ($rows | ForEach-Object { $_ -join "`t" }) -join "`n"
[IO.File]::WriteAllText("$work\targets.tsv", "$tsv`n", $utf8)
Copy-Item "$work\targets.tsv" "$out\targets.tsv"
Get-Content "$work\targets.tsv"

$os = Get-CimInstance Win32_OperatingSystem
$cv = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
$lua = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System').EnableLUA
$info = @(
  "runner image: $env:ImageOS $env:ImageVersion",
  "os: $($os.Caption), version $($os.Version), build $($cv.CurrentBuild).$($cv.UBR), $env:PROCESSOR_ARCHITECTURE",
  "UAC EnableLUA: $lua",
  "probe account: $me"
)
[IO.File]::WriteAllText("$out\os.txt", ($info -join "`n") + "`n", $utf8)
$info | Write-Host
whoami /priv | Out-File -Encoding utf8 "$out\privileges.txt"

$status = 0
Write-Host "== Probe as $me (elevated)"
$env:S4_1_TARGETS = "$work\targets.tsv"
$env:S4_1_OUT = "$out\windows-runner.json"
$env:S4_1_VANTAGE = 'runner account (elevated)'
& "$work\probe.exe" s4_1_probe --ignored --exact
if ($LASTEXITCODE -ne 0) { $status = 1 }

Write-Host '== Probe as s41std (standard user, unelevated)'
$cmd = @(
  '@echo off',
  "set S4_1_TARGETS=$work\targets.tsv",
  "set S4_1_OUT=$work\out\windows-standard-user.json",
  'set S4_1_VANTAGE=standard user (unelevated)',
  "`"$work\probe.exe`" s4_1_probe --ignored --exact > `"$work\out\standard-user.log`" 2>&1"
) -join "`r`n"
[IO.File]::WriteAllText("$work\run-std.cmd", "$cmd`r`n", [Text.Encoding]::ASCII)
Start-Process cmd.exe -Credential $cred -WorkingDirectory $work -ArgumentList '/c', "$work\run-std.cmd" -Wait -WindowStyle Hidden
Copy-Item "$work\out\*" $out
Get-Content "$out\standard-user.log" -ErrorAction SilentlyContinue

Write-Host '== Stopping the listeners'
foreach ($r in $rows) {
  if ($r[0] -ne 'ppl') { Stop-Process -Id $r[3] -Force -ErrorAction SilentlyContinue }
}
Unregister-ScheduledTask -TaskName s41system -Confirm:$false -ErrorAction SilentlyContinue
Remove-LocalUser -Name s41std -ErrorAction SilentlyContinue

foreach ($f in "$out\windows-runner.json", "$out\windows-standard-user.json") {
  if (-not (Test-Path $f) -or (Get-Item $f).Length -eq 0) {
    Write-Host "::error::$f was not written"
    $status = 1
  }
}

$md = Get-ChildItem "$out\*.md" | ForEach-Object { Get-Content -Raw $_ }
$md | Write-Host
if ($env:GITHUB_STEP_SUMMARY) {
  $summary = ($md -join "`n") + "`n``````n" + (Get-Content -Raw "$out\os.txt") + "``````n"
  [IO.File]::AppendAllText($env:GITHUB_STEP_SUMMARY, $summary, $utf8)
}
# The JSON in the log too, for a reader who can't download the artifact.
foreach ($f in Get-ChildItem "$out\*.json") {
  Write-Host "::group::$($f.Name)"
  Write-Host "=== BEGIN $($f.Name)"
  Get-Content -Raw $f | Write-Host
  Write-Host "=== END $($f.Name)"
  Write-Host '::endgroup::'
}
exit $status
