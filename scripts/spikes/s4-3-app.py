"""Spike S4.3a's ASGI app for uvicorn --reload (docs/spikes.md, S4.3).

The reloader binds the socket; the worker it starts imports this module and
writes its own PID to $S43_PIDFILE.

Lifetime: deleted with spikes.yml's s4-3 job (docs/spikes.md, S4.3).
"""

import os

with open(os.environ["S43_PIDFILE"], "w", encoding="utf-8") as f:
    f.write(str(os.getpid()))


async def app(scope, receive, send):
    if scope["type"] != "http":
        return
    await send({"type": "http.response.start", "status": 204, "headers": []})
    await send({"type": "http.response.body", "body": b""})
