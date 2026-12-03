# Spike S4.1 (docs/spikes.md): a TCP listener on 127.0.0.1 for the probe to
# ask about. It sets the process's working directory to -Dir (Set-Location
# alone changes only PowerShell's), carries -Marker in its command line, and
# exits after -Seconds. s4-1.ps1 and s4-1-person.ps1 start it.
param(
  [Parameter(Mandatory)] [int] $Port,
  [Parameter(Mandatory)] [string] $Dir,
  [Parameter(Mandatory)] [string] $Marker,
  [int] $Seconds = 1200
)

[IO.Directory]::SetCurrentDirectory($Dir)
$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, $Port)
$listener.Start()
Start-Sleep -Seconds $Seconds
$listener.Stop()
