#![allow(unsafe_code, reason = "dlopen probe for the tray library")]

use std::ffi::OsStr;
use std::sync::OnceLock;
use std::sync::mpsc;
use std::time::Duration;

use zbus::blocking::Connection;
use zbus::blocking::connection::Builder as ConnectionBuilder;
use zbus::blocking::proxy::Builder as ProxyBuilder;
use zbus::proxy::CacheProperties;

use super::ShellPlatform;

mod handoff;

/// The names tray-icon (through libappindicator-sys) tries, in its order:
/// the Ayatana fork first, then the original, then the unversioned names an
/// AppImage may carry.
const TRAY_LIBRARIES: &[&str] = &[
    "libayatana-appindicator3.so.1",
    "libappindicator3.so.1",
    "libayatana-appindicator3.so",
    "libappindicator3.so",
];

/// The StatusNotifierItem specification's watcher, on the session bus. Its
/// `IsStatusNotifierHostRegistered` property says whether something (a
/// panel, or GNOME's AppIndicator extension) shows the icons.
const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_INTERFACE: &str = "org.kde.StatusNotifierWatcher";
const HOST_REGISTERED: &str = "IsStatusNotifierHostRegistered";

/// How long the whole host check may take, connecting included.
const HOST_CHECK_TIMEOUT: Duration = Duration::from_millis(200);

type Connect = fn() -> zbus::Result<Connection>;

/// Linux: the tray depends on the desktop, so the shell checks for it.
pub struct Linux {
    tray_host: HostCheck<Connect>,
}

impl Linux {
    pub const fn new() -> Self {
        Self {
            tray_host: HostCheck::new(session_bus),
        }
    }
}

impl ShellPlatform for Linux {
    fn is_elevated(&self) -> bool {
        super::unix::is_elevated()
    }

    fn tray_available(&self) -> bool {
        tray_available()
    }

    fn tray_host_registered(&self) -> bool {
        self.tray_host.registered()
    }

    fn global_shortcut_available(&self) -> bool {
        !wayland_session(
            std::env::var_os("XDG_SESSION_TYPE").as_deref(),
            std::env::var_os("WAYLAND_DISPLAY").as_deref(),
        )
    }

    fn hand_off_launch(&self, identifier: &str) -> bool {
        handoff::hand_off(identifier) != handoff::Outcome::NoPrimary
    }

    fn start_tray_host_check(&'static self) {
        let started = std::thread::Builder::new()
            .name("tray-host-check".to_owned())
            .spawn(move || {
                self.tray_host_registered();
            });
        if let Err(error) = started {
            tracing::warn!(%error, "could not start the tray host check");
        }
    }
}

/// Whether the session is Wayland, from `XDG_SESSION_TYPE` and
/// `WAYLAND_DISPLAY`. Either one is enough: GTK draws on Wayland whenever
/// `WAYLAND_DISPLAY` is set, and even an X11 window forced onto Xwayland
/// only sees keys while one of Xwayland's own windows has focus, so a global
/// grab would not work there either.
fn wayland_session(session_type: Option<&OsStr>, wayland_display: Option<&OsStr>) -> bool {
    session_type.is_some_and(|value| value.eq_ignore_ascii_case("wayland"))
        || wayland_display.is_some_and(|value| !value.is_empty())
}

/// Whether an appindicator library can be loaded. tray-icon panics when
/// none can, instead of returning an error, so the tray is skipped then.
fn tray_available() -> bool {
    TRAY_LIBRARIES.iter().any(|name| {
        // SAFETY: loading runs the library's initialisers. These are the
        // libraries tray-icon loads moments later anyway, so the probe runs
        // nothing the tray would not.
        match unsafe { libloading::Library::new(*name) } {
            // Kept loaded for tray-icon: GLib libraries are not always safe
            // to unload.
            Ok(library) => {
                std::mem::forget(library);
                true
            }
            Err(_) => false,
        }
    })
}

/// Whether a StatusNotifier host is registered, asked once and then kept for
/// the life of the process (docs/architecture.md §5). The first answer is
/// logged, as `registered` and nothing else, so that spike S2.4 can read it
/// on each desktop.
struct HostCheck<C> {
    connect: C,
    registered: OnceLock<bool>,
}

impl<C> HostCheck<C>
where
    C: Fn() -> zbus::Result<Connection> + Clone + Send + 'static,
{
    const fn new(connect: C) -> Self {
        Self {
            connect,
            registered: OnceLock::new(),
        }
    }

    /// Blocks for at most [`HOST_CHECK_TIMEOUT`] the first time; later calls
    /// return the kept answer without touching D-Bus.
    fn registered(&self) -> bool {
        *self.registered.get_or_init(|| {
            let registered = ask_watcher(self.connect.clone());
            tracing::info!(registered, "StatusNotifier host check");
            registered
        })
    }
}

/// Asks the watcher on a thread of its own and waits at most
/// [`HOST_CHECK_TIMEOUT`] for the whole exchange. No session bus, no
/// watcher, an error or no answer in time all mean no host. A late answer is
/// dropped; the thread ends at the connection's own method timeout.
fn ask_watcher<C>(connect: C) -> bool
where
    C: FnOnce() -> zbus::Result<Connection> + Send + 'static,
{
    let (sender, receiver) = mpsc::sync_channel(1);
    let worker = std::thread::Builder::new()
        .name("tray-host-dbus".to_owned())
        .spawn(move || {
            // The receiver is gone when the answer came too late.
            let _ = sender.send(watcher_reports_host(connect).unwrap_or(false));
        });
    worker.is_ok() && receiver.recv_timeout(HOST_CHECK_TIMEOUT).unwrap_or(false)
}

/// Reads `IsStatusNotifierHostRegistered` once. The proxy caches nothing, so
/// it subscribes to no signals and makes no other call.
fn watcher_reports_host<C>(connect: C) -> zbus::Result<bool>
where
    C: FnOnce() -> zbus::Result<Connection>,
{
    let connection = connect()?;
    let watcher: zbus::blocking::Proxy<'_> = ProxyBuilder::new(&connection)
        .destination(WATCHER_NAME)?
        .path(WATCHER_PATH)?
        .interface(WATCHER_INTERFACE)?
        .cache_properties(CacheProperties::No)
        .build()?;
    watcher.get_property(HOST_REGISTERED)
}

/// The session bus, with calls that give up after [`HOST_CHECK_TIMEOUT`].
fn session_bus() -> zbus::Result<Connection> {
    ConnectionBuilder::session()?
        .method_timeout(HOST_CHECK_TIMEOUT)
        .build()
}

#[cfg(test)]
mod tests {
    //! The check against a stub watcher over a peer-to-peer connection in
    //! this process, since CI's test step has no session bus and the lints
    //! ban starting `dbus-daemon`.

    use std::os::unix::net::UnixStream;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use super::*;

    #[test]
    fn wayland_sessions_have_no_global_shortcut() {
        let some = |value: &'static str| Some(OsStr::new(value));
        // A Wayland session, however it shows.
        assert!(wayland_session(some("wayland"), some("wayland-0")));
        assert!(wayland_session(some("wayland"), None));
        assert!(wayland_session(some("Wayland"), None));
        assert!(wayland_session(None, some("wayland-0")));
        assert!(wayland_session(some("x11"), some("wayland-1")));
        // X11, or nothing to go on (a bare Xvfb, say).
        assert!(!wayland_session(some("x11"), None));
        assert!(!wayland_session(some("x11"), some("")));
        assert!(!wayland_session(some("tty"), None));
        assert!(!wayland_session(None, None));
    }

    /// Answers `IsStatusNotifierHostRegistered` with `registered`, after
    /// `delay`, counting the questions.
    struct StubWatcher {
        registered: bool,
        delay: Duration,
        asked: Arc<AtomicUsize>,
    }

    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl StubWatcher {
        #[zbus(property, name = "IsStatusNotifierHostRegistered")]
        fn is_status_notifier_host_registered(&self) -> bool {
            self.asked.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(self.delay);
            self.registered
        }
    }

    fn watcher(registered: bool, delay: Duration) -> (StubWatcher, Arc<AtomicUsize>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let stub = StubWatcher {
            registered,
            delay,
            asked: Arc::clone(&asked),
        };
        (stub, asked)
    }

    /// A connection to a peer that serves `watcher` at the watcher's path, or
    /// nothing at all, and the peer's end, which must outlive the client.
    fn peer(watcher: Option<StubWatcher>) -> (Connection, Connection) {
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let mut builder = ConnectionBuilder::async_io_unix_stream(server_end)
                .server(zbus::Guid::generate())
                .unwrap()
                .p2p();
            if let Some(watcher) = watcher {
                builder = builder.serve_at(WATCHER_PATH, watcher).unwrap();
            }
            builder.build().unwrap()
        });
        let client = ConnectionBuilder::async_io_unix_stream(client_end)
            .p2p()
            .build()
            .unwrap();
        (client, server.join().unwrap())
    }

    #[test]
    fn no_session_bus_means_no_host() {
        let registered = ask_watcher(|| {
            ConnectionBuilder::address("unix:path=/nonexistent/navaja-test/bus")?.build()
        });
        assert!(!registered);
    }

    #[test]
    fn a_bus_without_a_watcher_means_no_host() {
        let (client, _server) = peer(None);
        assert!(!ask_watcher(move || Ok(client)));
    }

    #[test]
    fn a_watcher_without_a_host_means_no_host() {
        let (stub, asked) = watcher(false, Duration::ZERO);
        let (client, _server) = peer(Some(stub));
        assert!(!ask_watcher(move || Ok(client)));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_watcher_that_does_not_answer_in_time_means_no_host() {
        let (stub, asked) = watcher(true, Duration::from_secs(2));
        let (client, _server) = peer(Some(stub));
        let start = Instant::now();
        let registered = ask_watcher(move || Ok(client));
        let waited = start.elapsed();
        assert!(!registered);
        assert!(waited >= HOST_CHECK_TIMEOUT, "gave up after {waited:?}");
        assert!(waited < Duration::from_secs(1), "waited {waited:?}");
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_registered_host_is_reported() {
        let (stub, asked) = watcher(true, Duration::ZERO);
        let (client, _server) = peer(Some(stub));
        assert!(ask_watcher(move || Ok(client)));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_second_call_returns_the_kept_answer_without_d_bus() {
        let (stub, asked) = watcher(true, Duration::ZERO);
        let (client, _server) = peer(Some(stub));
        let connects = Arc::new(AtomicUsize::new(0));
        let check = HostCheck::new({
            let connects = Arc::clone(&connects);
            move || {
                connects.fetch_add(1, Ordering::SeqCst);
                Ok(client.clone())
            }
        });
        assert!(check.registered());
        assert!(check.registered());
        assert_eq!(connects.load(Ordering::SeqCst), 1);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }
}
