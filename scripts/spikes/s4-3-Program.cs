// Spike S4.3a's server for dotnet watch (docs/spikes.md, S4.3): listens on
// 127.0.0.1 at S43_PORT and writes its PID to S43_PIDFILE once it listens.
// scripts/spikes/s4-3.sh and s4-3.ps1 copy it into a fresh console project.
// Lifetime: deleted with spikes.yml's s4-3 job (docs/spikes.md, S4.3).
using System.Net;
using System.Net.Sockets;

var port = int.Parse(Environment.GetEnvironmentVariable("S43_PORT")!);
var listener = new TcpListener(IPAddress.Loopback, port);
listener.Start();
File.WriteAllText(Environment.GetEnvironmentVariable("S43_PIDFILE")!, Environment.ProcessId.ToString());
while (true)
{
    using var client = listener.AcceptTcpClient();
}
