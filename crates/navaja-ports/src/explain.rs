//! `explain()`: turns [`Facts`](crate::Facts) into the answer to "what holds
//! this port and why": the holder, its parent chain (an edge counts only if
//! the child started at or after the parent), uptime, working directory,
//! container or service, and the suggested fix. Pure: it reads nothing but
//! its input (docs/architecture.md §7).
