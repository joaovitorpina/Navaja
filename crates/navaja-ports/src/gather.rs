//! `gather()`: collects one port's [`Facts`](crate::Facts) from a
//! [`Platform`](crate::Platform): its sockets, the process table, the owners
//! and their ancestors with [`Detail::Why`](crate::Detail::Why), and the
//! platform's findings. It is the only step that reads the OS, so everything
//! after it is pure and tested from hand-written facts (roadmap M4 item 5).
