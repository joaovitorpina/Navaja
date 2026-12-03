#!/usr/bin/env python3
"""Spike S4.2 (docs/spikes.md): the probe.

Reads macOS's net.inet.tcp.pcblist_n and net.inet.udp.pcblist_n as whoever
runs it, and prints, for each socket on one of the ports it is given, the
local port and address, so_uid, so_last_pid and so_e_pid. s4-2.sh runs it as
the runner user (as Navaja would) and as root, and compares the PIDs with
`sudo lsof`.

The layout comes from xnu's bsd/netinet/in_pcblist.c (get_pcblist_n,
sotoxsocket_n) and bsd/sys/socketvar.h, bsd/netinet/in_pcb.h (xsocket_n,
xinpcb_n), all under #ifdef PRIVATE, so no SDK header has them:

- the list starts and ends with a struct xinpgen (xig_len first);
- each socket is a run of items, each starting with a u32 length and a u32
  kind, each padded to 8 bytes: xinpcb_n (XSO_INPCB), xsocket_n
  (XSO_SOCKET), two xsockbuf_n, xsockstat_n, and xtcpcb_n for TCP;
- both structures are under #pragma pack(4), so a u64 after a u32 isn't
  padded to 8 (the first run on macos-26 assumed natural alignment and read
  so_last_pid as so_uid);
- xinpcb_n: inp_fport at 16, inp_lport at 18 (network order), inp_ppcb at
  20, inp_vflag at 44, the local address union at 64 (an IPv4 address in its
  last 4 bytes);
- xsocket_n: so_type at 16, so_options at 20, so_pcb at 28, xso_protocol at
  36, xso_family at 40, so_uid at 64, so_last_pid at 68, so_e_pid at 72.
  macOS 26's xsocket_n is 104 bytes, not the 80 of older xnu: fields follow
  so_e_pid (in netstat -anv's order, gencnt, flags, flags1, usecnt, rtncnt,
  filters), and the probe reads none of them.

The probe checks what it can: every item's length and kind, that each
xsocket_n follows an xinpcb_n, and the address and protocol of each socket
it reports: each of the spike's sockets must have TCP's or UDP's type and
protocol, AF_INET and 127.0.0.1. A layout it doesn't recognise is exit 2,
with a hex dump.

Usage: s4-2-probe.py --ports 47201,47202 --json OUT.json [--dump-dir DIR]
With --dump-dir it writes the records of the matched sockets as a UTF-8 hex
dump, one file per protocol, with the four kernel handles zeroed.
Exit status: 0 when both lists were read and parsed, 2 otherwise.
"""

import argparse
import ctypes
import ctypes.util
import json
import os
import platform
import struct
import sys

XSO_SOCKET = 0x001
XSO_INPCB = 0x010
KNOWN_KINDS = {0x001, 0x002, 0x004, 0x008, 0x010, 0x020}
INP_IPV4 = 0x1
INP_IPV6 = 0x2
SO_ACCEPTCONN = 0x0002

# Byte ranges zeroed in the dump: kernel handles (VM_KERNEL_ADDRPERM'd
# pointers). Offsets within the item.
REDACT = {
    XSO_INPCB: [(8, 16), (20, 28)],  # xi_inpp, inp_ppcb
    XSO_SOCKET: [(8, 16), (28, 36)],  # xso_so, so_pcb
}


def roundup8(n):
    return (n + 7) & ~7


def read_sysctl(name):
    libc = ctypes.CDLL(ctypes.util.find_library("c"), use_errno=True)
    size = ctypes.c_size_t(0)
    for _ in range(5):
        if libc.sysctlbyname(name.encode(), None, ctypes.byref(size), None, 0) != 0:
            err = ctypes.get_errno()
            raise OSError(err, f"sysctlbyname({name}) size: {os.strerror(err)}")
        size.value += size.value // 4 + 4096
        buf = ctypes.create_string_buffer(size.value)
        if libc.sysctlbyname(name.encode(), buf, ctypes.byref(size), None, 0) == 0:
            return buf.raw[: size.value]
        err = ctypes.get_errno()
        if err != 12:  # ENOMEM: the list grew, try again
            raise OSError(err, f"sysctlbyname({name}): {os.strerror(err)}")
    raise OSError(12, f"sysctlbyname({name}): the list kept growing")


class LayoutError(Exception):
    pass


def parse(raw):
    """Returns (records, header_len). A record is a list of (offset, len, kind)."""
    if len(raw) < 8:
        raise LayoutError(f"only {len(raw)} bytes")
    xig_len = struct.unpack_from("<I", raw, 0)[0]
    if xig_len < 8 or xig_len > 64 or len(raw) < 2 * xig_len:
        raise LayoutError(f"xig_len {xig_len} doesn't fit a {len(raw)}-byte list")
    end = len(raw) - xig_len
    if struct.unpack_from("<I", raw, end)[0] != xig_len:
        raise LayoutError("no trailing xinpgen of the same length")
    records = []
    off = roundup8(xig_len)
    while off < end:
        if off + 8 > end:
            raise LayoutError(f"item header past the end at {off}")
        ilen, kind = struct.unpack_from("<II", raw, off)
        if ilen < 8 or off + ilen > end:
            raise LayoutError(f"item at {off}: length {ilen}")
        if kind not in KNOWN_KINDS:
            raise LayoutError(f"item at {off}: unknown kind {kind:#x}")
        if kind == XSO_INPCB:
            records.append([])
        elif not records:
            raise LayoutError(f"item at {off}: kind {kind:#x} before any xinpcb_n")
        records[-1].append((off, ilen, kind))
        off += roundup8(ilen)
    return records, xig_len


def decode(raw, record, proto):
    inp = next(((o, n) for o, n, k in record if k == XSO_INPCB), None)
    so = next(((o, n) for o, n, k in record if k == XSO_SOCKET), None)
    if inp is None or so is None:
        raise LayoutError("a record without xinpcb_n or xsocket_n")
    io, ilen = inp
    so_off, slen = so
    if ilen < 80 or slen < 76:
        raise LayoutError(f"xinpcb_n {ilen} or xsocket_n {slen} bytes, too short")
    lport = struct.unpack_from(">H", raw, io + 18)[0]
    vflag = raw[io + 44]
    if vflag & INP_IPV4:
        laddr = ".".join(str(b) for b in raw[io + 76 : io + 80])
    else:
        laddr = raw[io + 64 : io + 80].hex()
    so_type, so_options = struct.unpack_from("<hxxI", raw, so_off + 16)
    protocol, family = struct.unpack_from("<ii", raw, so_off + 36)
    uid, last_pid, e_pid = struct.unpack_from("<Iii", raw, so_off + 64)
    return {
        "proto": proto,
        "port": lport,
        "local_address": laddr,
        "ip_version": 4 if vflag & INP_IPV4 else (6 if vflag & INP_IPV6 else 0),
        "so_type": so_type,
        "listening": bool(so_options & SO_ACCEPTCONN),
        "xso_protocol": protocol,
        "xso_family": family,
        "so_uid": uid,
        "so_last_pid": last_pid,
        "so_e_pid": e_pid,
        "item_lengths": {f"{k:#x}": n for _, n, k in record},
    }


def check(sock):
    """The spike's own sockets are live and on 127.0.0.1, so their type,
    protocol, family and address show whether the offsets are right. Other
    records can hold no socket (TIME_WAIT keeps a pcb whose xsocket_n is
    mostly zero), so they aren't checked."""
    want = {"tcp": (1, 6), "udp": (2, 17)}[sock["proto"]]  # SOCK_*, IPPROTO_*
    got = (sock["so_type"], sock["xso_protocol"])
    if got != want or sock["xso_family"] != 2 or sock["local_address"] != "127.0.0.1":
        raise LayoutError(
            f"{sock['proto']} socket on port {sock['port']}: type and protocol {got}, "
            f"family {sock['xso_family']}, address {sock['local_address']}; expected "
            f"{want}, AF_INET and 127.0.0.1"
        )


def hexdump(raw, header_len, records, title):
    lines = [
        f"# {title}",
        "# S4.2 (docs/spikes.md): records of the spike's listeners only, from the",
        "# list above, as read by scripts/spikes/s4-2-probe.py. Each section is one",
        "# item (u32 length, u32 kind, padded to 8 bytes). Kernel handles are zeroed:",
        "# xi_inpp and inp_ppcb in xinpcb_n, xso_so and so_pcb in xsocket_n.",
        "",
        f"xinpgen ({header_len} bytes)",
    ]

    def dump(data):
        for i in range(0, len(data), 16):
            chunk = data[i : i + 16]
            lines.append(f"  {i:04x}: " + " ".join(f"{b:02x}" for b in chunk))

    dump(raw[:header_len])
    for n, record in enumerate(records):
        for off, ilen, kind in record:
            item = bytearray(raw[off : off + roundup8(ilen)])
            for a, b in REDACT.get(kind, []):
                item[a:b] = bytes(b - a)
            lines.append("")
            lines.append(f"socket {n} item kind {kind:#x}, length {ilen}")
            dump(bytes(item))
    return "\n".join(lines) + "\n"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ports", required=True)
    ap.add_argument("--json", required=True)
    ap.add_argument("--dump-dir")
    ap.add_argument("--dump-prefix", default="darwin")
    args = ap.parse_args()
    ports = {int(p) for p in args.ports.split(",")}

    out = {
        "euid": os.geteuid(),
        "python_machine": platform.machine(),
        "macos": platform.mac_ver()[0],
        "lists": {},
        "sockets": [],
    }
    status = 0
    for proto in ("tcp", "udp"):
        name = f"net.inet.{proto}.pcblist_n"
        try:
            raw = read_sysctl(name)
        except OSError as e:
            out["lists"][name] = {"error": str(e), "errno": e.errno}
            print(f"{name}: {e}", file=sys.stderr)
            status = 2
            continue
        try:
            records, header_len = parse(raw)
            mine = []
            for record in records:
                sock = decode(raw, record, proto)
                if sock["port"] in ports:
                    check(sock)
                    out["sockets"].append(sock)
                    mine.append(record)
        except LayoutError as e:
            out["lists"][name] = {"bytes": len(raw), "layout_error": str(e)}
            print(f"{name}: layout not recognised: {e}", file=sys.stderr)
            sys.stderr.write(hexdump(raw[:2048], 0, [], f"first 2 KiB of {name}"))
            status = 2
            continue
        out["lists"][name] = {"bytes": len(raw), "sockets": len(records)}
        if args.dump_dir:
            path = os.path.join(args.dump_dir, f"{args.dump_prefix}-{proto}.hexdump.txt")
            with open(path, "w", encoding="utf-8") as f:
                f.write(hexdump(raw, header_len, mine, f"{name}, {len(raw)} bytes, {len(records)} sockets in all"))

    with open(args.json, "w", encoding="utf-8") as f:
        json.dump(out, f, indent=2)
        f.write("\n")
    for s in out["sockets"]:
        print(
            f"{s['proto']} {s['local_address']}:{s['port']} uid {s['so_uid']} "
            f"last_pid {s['so_last_pid']} e_pid {s['so_e_pid']}"
        )
    return status


if __name__ == "__main__":
    sys.exit(main())
