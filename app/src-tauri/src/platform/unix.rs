/// Running as root (effective uid 0). Navaja never needs it. Linux and macOS
/// share it.
pub fn is_elevated() -> bool {
    rustix::process::geteuid().is_root()
}
