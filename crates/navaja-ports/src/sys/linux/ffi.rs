//! Raw OS calls for this platform. The workspace denies `unsafe_code`; this
//! module is the one place in the OS module that may use it
//! (docs/architecture.md §2). Keep each `unsafe` block small, with a
//! `// SAFETY:` comment, and expose only safe functions.
#![allow(
    unsafe_code,
    reason = "FFI module: the only place this OS module may call the OS unsafely"
)]

use std::ffi::{CStr, c_char};
use std::ptr;

/// The largest buffer `user_name` grows to before giving up.
const MAX_BUF: usize = 1 << 20;

/// This process's effective uid.
pub(super) fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// The user name for `uid` from the system's user database (NSS included),
/// or `None` when it has no entry.
pub(super) fn user_name(uid: u32) -> Option<String> {
    let mut buf: Vec<c_char> = vec![0; 1024];
    loop {
        // SAFETY: `passwd` is a plain C struct of pointers and integers, for
        // which all zero bytes is a valid value.
        let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = ptr::null_mut();
        // SAFETY: every pointer is valid for the call: `pwd` and `result` are
        // live locals, and `buf` is writable for `buf.len()` bytes.
        let rc =
            unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result) };
        if rc == libc::ERANGE && buf.len() < MAX_BUF {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || result.is_null() || pwd.pw_name.is_null() {
            return None;
        }
        // SAFETY: on success `pw_name` points to a NUL-terminated string
        // inside `buf`, which outlives this borrow.
        let name = unsafe { CStr::from_ptr(pwd.pw_name) }
            .to_string_lossy()
            .into_owned();
        return (!name.is_empty()).then_some(name);
    }
}
