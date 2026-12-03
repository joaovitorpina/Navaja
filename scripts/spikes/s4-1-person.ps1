# Spike S4.1 (docs/spikes.md), the person's half on Windows 11 with UAC on:
# what an unelevated Navaja reads of the same user's processes, one started
# normally and one started elevated. A hosted runner's job already runs elevated, so it can't
# give this split token. The steps are in docs/spikes.md, S4.1.
#
#   -Step listen   Starts a listener from this terminal: port 47121 from a
#                  normal terminal, 47122 from an elevated one (Run as
#                  administrator). It inherits the terminal's token and
#                  exits by itself after 20 minutes.
#   -Step probe    From a normal (unelevated) terminal: builds the probe,
#                  asks both listeners every field, and writes the result to
#                  crates/navaja-ports/tests/fixtures/s4-1/, with this
#                  machine's name and your user name replaced.
#   -Step stop     Stops the listener this terminal can stop (run it in both).
param(
  [Parameter(Mandatory)] [ValidateSet('listen', 'probe', 'stop')] [string] $Step
)
$ErrorActionPreference = 'Stop'

$repo = (git rev-parse --show-toplevel).Trim()
Set-Location $repo
$base = Join-Path $env:LOCALAPPDATA 'Temp\navaja-s4-1'
$utf8 = [Text.UTF8Encoding]::new($false)
$principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
$elevated = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
$ps64 = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"

function PidOf([int] $port) {
  $c = Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($c) { [int] $c.OwningProcess } else { $null }
}

switch ($Step) {
  'listen' {
    $name = if ($elevated) { 'elevated' } else { 'normal' }
    $port = if ($elevated) { 47122 } else { 47121 }
    if (PidOf $port) { throw "port $port is already in use; run -Step stop first" }
    $dir = Join-Path $base $name
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Copy-Item "$repo\scripts\spikes\s4-1-listener.ps1" "$base\listener.ps1" -Force
    $listenArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "$base\listener.ps1",
      '-Port', $port, '-Dir', $dir, '-Marker', "s4-1-$name")
    Start-Process $ps64 -ArgumentList $listenArgs -WindowStyle Hidden | Out-Null
    for ($i = 0; $i -lt 40 -and -not (PidOf $port); $i++) { Start-Sleep -Milliseconds 500 }
    if (-not (PidOf $port)) { throw "the listener did not start on port $port" }
    Write-Host "The $name listener runs on port $port, PID $(PidOf $port). It stops by itself in 20 minutes."
  }
  'probe' {
    if ($elevated) { throw 'Run -Step probe from a normal (not elevated) terminal: S4.1 asks what an unelevated Navaja reads.' }
    $normal = PidOf 47121
    $high = PidOf 47122
    if (-not $normal) { throw 'No normal listener: run -Step listen in a normal terminal first.' }
    if (-not $high) { throw 'No elevated listener: run -Step listen in an elevated terminal first.' }

    Write-Host '== Building the probe'
    $exe = cargo test -p navaja-ports --test s4_1_probe --no-run --locked --message-format=json |
      ForEach-Object { $_ | ConvertFrom-Json } |
      Where-Object { $_.reason -eq 'compiler-artifact' -and $_.PSObject.Properties['executable'] -and $_.executable } |
      Select-Object -Last 1 -ExpandProperty executable
    if ($LASTEXITCODE -ne 0 -or -not $exe) { throw 'building the probe failed' }

    $me = "$env:USERDOMAIN\$env:USERNAME"
    $ps = 'System32\WindowsPowerShell'
    $tsv = @(
      "normal`tsame user, not elevated`t47121`t$normal`t$base\normal`ts4-1-normal`t$ps`t$me",
      "elevated`tsame user, elevated (UAC)`t47122`t$high`t$base\elevated`ts4-1-elevated`t$ps`t$me"
    ) -join "`n"
    [IO.File]::WriteAllText("$base\targets.tsv", "$tsv`n", $utf8)

    $fixtures = "$repo\crates\navaja-ports\tests\fixtures\s4-1"
    New-Item -ItemType Directory -Force -Path $fixtures | Out-Null
    $json = "$fixtures\windows11-person.json"
    $env:S4_1_TARGETS = "$base\targets.tsv"
    $env:S4_1_OUT = $json
    $env:S4_1_VANTAGE = 'person, unelevated (UAC on)'
    & $exe s4_1_probe --ignored --exact
    if ($LASTEXITCODE -ne 0) { throw 'the probe failed' }

    $os = Get-CimInstance Win32_OperatingSystem
    $cv = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    $lua = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System').EnableLUA
    $info = "os: $($os.Caption), version $($os.Version), build $($cv.CurrentBuild).$($cv.UBR), $env:PROCESSOR_ARCHITECTURE`nUAC EnableLUA: $lua`n"
    [IO.File]::WriteAllText("$fixtures\windows11-person-os.txt", $info, $utf8)

    # Keep your machine's and account's names out of the repository.
    foreach ($f in $json, ($json -replace '\.json$', '.md')) {
      $text = [IO.File]::ReadAllText($f)
      foreach ($pair in @(
          @(($env:USERPROFILE -replace '\\', '\\'), '<profile>'),
          @($env:USERPROFILE, '<profile>'),
          @($env:COMPUTERNAME, '<machine>'),
          @($env:USERDOMAIN, '<machine>'),
          @($env:USERNAME, '<user>'))) {
        if ($pair[0]) { $text = $text.Replace($pair[0], $pair[1]) }
      }
      [IO.File]::WriteAllText($f, $text, $utf8)
    }
    Get-Content ($json -replace '\.json$', '.md')
    Write-Host ''
    Write-Host "Written: $json, the .md beside it and windows11-person-os.txt."
    Write-Host 'Now run -Step stop in both terminals.'
  }
  'stop' {
    foreach ($port in 47121, 47122) {
      $p = PidOf $port
      if ($p) {
        try { Stop-Process -Id $p -Force; Write-Host "Stopped the listener on port $port." }
        catch { Write-Host "Port $port's listener needs the other terminal to stop it." }
      }
    }
  }
}
