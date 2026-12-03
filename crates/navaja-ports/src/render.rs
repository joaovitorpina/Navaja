//! `render::why_text()`: formats an explanation as the text in `BRIEF.md`,
//! byte for byte, with the command prefix passed in (the golden tests pass
//! `pd`). Every unavailable field shows its reason, and arguments that look
//! like secrets are masked (docs/architecture.md §7).
