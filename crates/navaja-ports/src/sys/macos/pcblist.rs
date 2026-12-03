//! The kernel's socket lists, `net.inet.tcp.pcblist_n` and
//! `net.inet.udp.pcblist_n`, which any user may read (spike S4.2). They are
//! how Navaja lists a listener whose process it can't read, such as root's,
//! with its uid and the PID of the last process to use it (`so_last_pid`,
//! the PID `lsof` and `netstat -anv` give; #82).
//!
//! The layout is xnu's private one (`bsd/netinet/in_pcblist.c`,
//! `bsd/sys/socketvar.h`, `bsd/netinet/in_pcb.h`), as S4.2 recorded it: an
//! `xinpgen` before and after, and for each socket a run of items, each with
//! a `u32` length and a `u32` kind and padded to 8 bytes, starting with an
//! `xinpcb_n`. Items are walked by length, not a fixed record size, since
//! `xsocket_n` grew between releases; the offsets read inside each item
//! haven't moved. Anything that doesn't fit is a [`Layout`] error, never a
//! guess.

use super::sockets::{Endpoint, endpoint};
use crate::model::Proto;

/// Item kinds (`XSO_*`).
const XSO_SOCKET: u32 = 0x001;
const XSO_INPCB: u32 = 0x010;
const KNOWN_KINDS: [u32; 6] = [0x001, 0x002, 0x004, 0x008, 0x010, 0x020];

/// The shortest items that hold every offset read below, but the PID's.
const INPCB_MIN: usize = 80;
const SOCKET_MIN: usize = 68;
/// The shortest `xsocket_n` that also holds `so_last_pid`.
const SOCKET_PID_MIN: usize = 72;

/// Offsets in `xinpcb_n`.
const INP_FPORT: usize = 16;
const INP_LPORT: usize = 18;
const INP_VFLAG: usize = 44;
const INP_LADDR: usize = 64;
/// Offsets in `xsocket_n` (`#pragma pack(4)`, so no padding before a u64).
const XSO_SO: usize = 8;
const SO_OPTIONS: usize = 20;
const XSO_FAMILY: usize = 40;
const SO_UID: usize = 64;
const SO_LAST_PID: usize = 68;

/// `SO_ACCEPTCONN` in `so_options`: a listening socket.
const SO_ACCEPTCONN: u32 = 0x0002;
/// Darwin's `AF_INET` and `AF_INET6` in `xso_family`.
const AF_INET: i32 = 2;
const AF_INET6: i32 = 30;

/// The list didn't have the layout this module reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Layout(pub String);

/// One socket in the kernel's list, before attribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct KernelSocket {
    pub proto: Proto,
    pub local: Endpoint,
    pub uid: u32,
    /// The kernel's handle for the socket (`xso_so`), which libproc's
    /// `soi_so` matches.
    pub so: u64,
    /// The last process to use the socket (`so_last_pid`): `Some(0)` for a
    /// socket the kernel made, `None` where the record is too short to hold
    /// it or holds a negative one, so it is never guessed.
    pub last_pid: Option<u32>,
}

impl KernelSocket {
    /// Whether `other` is the same socket, whichever process used it last.
    pub fn same_socket(&self, other: &Self) -> bool {
        (self.proto, self.local, self.uid, self.so)
            == (other.proto, other.local, other.uid, other.so)
    }
}

/// One socket's items: the (offset, length) of its `xinpcb_n`, which
/// starts the record, and of its `xsocket_n`.
struct Record {
    inpcb: (usize, usize),
    socket: Option<(usize, usize)>,
}

/// A field read inside an item whose length was already checked.
fn field<T>(v: Option<T>) -> Result<T, Layout> {
    v.ok_or_else(|| Layout("a field past its item".into()))
}

fn roundup8(n: usize) -> usize {
    n.div_ceil(8) * 8
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)?.try_into().ok().map(u32::from_le_bytes)
}

fn i32_at(b: &[u8], at: usize) -> Option<i32> {
    b.get(at..at + 4)?.try_into().ok().map(i32::from_le_bytes)
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    b.get(at..at + 8)?.try_into().ok().map(u64::from_le_bytes)
}

fn port_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2)?.try_into().ok().map(u16::from_be_bytes)
}

/// The sockets in one list (`raw`, read from `pcblist_n` for `proto`) that
/// are TCP listeners or UDP sockets bound and not connected, on `port` when
/// one is given.
pub(super) fn parse(
    raw: &[u8],
    proto: Proto,
    port: Option<u16>,
) -> Result<Vec<KernelSocket>, Layout> {
    let bad = |what: String| Err(Layout(what));
    let Some(xig_len) = u32_at(raw, 0).and_then(|n| usize::try_from(n).ok()) else {
        return bad(format!("only {} bytes", raw.len()));
    };
    if !(8..=64).contains(&xig_len) || raw.len() < 2 * xig_len {
        return bad(format!(
            "xig_len {xig_len} doesn't fit a {}-byte list",
            raw.len()
        ));
    }
    let end = raw.len() - xig_len;
    if u32_at(raw, end).and_then(|n| usize::try_from(n).ok()) != Some(xig_len) {
        return bad("no trailing xinpgen of the same length".into());
    }

    let mut records: Vec<Record> = Vec::new();
    let mut off = roundup8(xig_len);
    while off < end {
        let (Some(len), Some(kind)) = (u32_at(raw, off), u32_at(raw, off + 4)) else {
            return bad(format!("item header past the end at {off}"));
        };
        let len = usize::try_from(len).unwrap_or(usize::MAX);
        if len < 8 || off.checked_add(len).is_none_or(|e| e > end) {
            return bad(format!("item at {off}: length {len}"));
        }
        if !KNOWN_KINDS.contains(&kind) {
            return bad(format!("item at {off}: unknown kind {kind:#x}"));
        }
        if kind == XSO_INPCB {
            records.push(Record {
                inpcb: (off, len),
                socket: None,
            });
        } else if let Some(last) = records.last_mut() {
            if kind == XSO_SOCKET {
                last.socket = Some((off, len));
            }
        } else {
            return bad(format!("item at {off}: kind {kind:#x} before any xinpcb_n"));
        }
        off += roundup8(len);
    }

    let mut sockets = Vec::new();
    for record in records {
        let (io, ilen) = record.inpcb;
        let Some((so, slen)) = record.socket else {
            return bad("a record without xsocket_n".into());
        };
        if ilen < INPCB_MIN || slen < SOCKET_MIN {
            return bad(format!(
                "xinpcb_n {ilen} or xsocket_n {slen} bytes, too short"
            ));
        }
        let inp = &raw[io..io + ilen];
        let xso = &raw[so..so + slen];
        let lport = field(port_at(inp, INP_LPORT))?;
        let fport = field(port_at(inp, INP_FPORT))?;
        let vflag = field(inp.get(INP_VFLAG).copied())?;
        let laddr: [u8; 16] = field(inp.get(INP_LADDR..INP_LADDR + 16))?
            .try_into()
            .map_err(|_| Layout("short address".into()))?;
        let family = field(i32_at(xso, XSO_FAMILY))?;
        let options = field(u32_at(xso, SO_OPTIONS))?;
        // A socket the kernel is tearing down (TIME_WAIT, for one) keeps its
        // pcb with a mostly empty xsocket_n: no family, no options.
        if family != AF_INET && family != AF_INET6 {
            continue;
        }
        let wanted = match proto {
            Proto::Tcp => options & SO_ACCEPTCONN != 0,
            Proto::Udp => fport == 0,
        };
        let Some(local) = endpoint(vflag, laddr, lport) else {
            continue;
        };
        if !wanted || lport == 0 || port.is_some_and(|p| p != lport) {
            continue;
        }
        sockets.push(KernelSocket {
            proto,
            local,
            uid: field(u32_at(xso, SO_UID))?,
            so: field(u64_at(xso, XSO_SO))?,
            last_pid: if slen >= SOCKET_PID_MIN {
                i32_at(xso, SO_LAST_PID).and_then(|p| u32::try_from(p).ok())
            } else {
                None
            },
        });
    }
    Ok(sockets)
}
