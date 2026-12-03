// Spike S4.3a's server (docs/spikes.md, S4.3): listens on 127.0.0.1 at
// $S43_PORT and writes its PID to $S43_PIDFILE once it listens. Each
// supervisor in scripts/spikes/s4-3.sh and s4-3.ps1 runs it (node's cluster
// too, where the primary holds the socket).
// Lifetime: deleted with spikes.yml's s4-3 job (docs/spikes.md, S4.3).
'use strict';

const fs = require('node:fs');
const net = require('node:net');

const server = net.createServer((socket) => socket.end());
server.listen(Number(process.env.S43_PORT), '127.0.0.1', () => {
  fs.writeFileSync(process.env.S43_PIDFILE, String(process.pid));
});
