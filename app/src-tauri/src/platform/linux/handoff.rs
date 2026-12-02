//! A second launch on Linux hands itself to the running Navaja over the
//! single-instance plugin's own D-Bus interface, adding the launcher's
//! activation token. The plugin's own hand-off forwards only argv and the
//! working directory, so GNOME and KDE would refuse to focus the window
//! (roadmap M2b, item 8; docs/architecture.md §5).
//!
//! The plugin stays registered for the primary, which serves the interface.
//! If a primary appears between this check and the plugin's setup, the
//! plugin's own path forwards argv without the token and exits: the window
//! then shows without focus, as before.

use std::time::Duration;

use zbus::blocking::Connection;
use zbus::blocking::connection::Builder as ConnectionBuilder;

use crate::args::ActivationToken;

/// The plugin's interface and method (tauri-plugin-single-instance 2.5.2,
/// `platform_impl/linux.rs`).
const INTERFACE: &str = "org.SingleInstance.DBus";
const METHOD: &str = "ExecuteCallback";

/// The bus itself, which says whether a name has an owner.
const BUS_NAME: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";

/// How long the bus and the primary may take to answer each call. The
/// primary only queues the request for its main thread before it answers.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// What became of a second launch's hand-off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// No running Navaja owns the name: this launch starts as the primary.
    NoPrimary,
    /// The running Navaja took the launch.
    HandedOff,
    /// A running Navaja owns the name but the call failed. This launch
    /// exits all the same, as the plugin's own hand-off does.
    Failed,
}

/// Why a call failed.
#[derive(Debug)]
pub enum CallError {
    /// The name had no owner by the time the call arrived.
    NoOwner,
    Other(String),
}

impl From<zbus::Error> for CallError {
    fn from(error: zbus::Error) -> Self {
        const NO_OWNER: [&str; 2] = [
            "org.freedesktop.DBus.Error.ServiceUnknown",
            "org.freedesktop.DBus.Error.NameHasNoOwner",
        ];
        let name = match &error {
            zbus::Error::MethodError(name, _, _) => Some(name.as_str().to_owned()),
            zbus::Error::FDO(fdo) => Some(zbus::DBusError::name(fdo.as_ref()).as_str().to_owned()),
            _ => None,
        };
        if name.is_some_and(|name| NO_OWNER.contains(&name.as_str())) {
            Self::NoOwner
        } else {
            Self::Other(error.to_string())
        }
    }
}

/// The two calls a hand-off makes.
pub trait Bus {
    /// Whether `name` has an owner on the bus.
    fn has_owner(&self, name: &str) -> Result<bool, CallError>;
    /// The plugin's `ExecuteCallback(argv, cwd)` on the owner of `name`.
    fn execute_callback(
        &self,
        name: &str,
        path: &str,
        argv: &[String],
        cwd: &str,
    ) -> Result<(), CallError>;
}

impl Bus for Connection {
    fn has_owner(&self, name: &str) -> Result<bool, CallError> {
        let reply = self.call_method(
            Some(BUS_NAME),
            BUS_PATH,
            Some(BUS_NAME),
            "NameHasOwner",
            &(name,),
        )?;
        Ok(reply.body().deserialize::<bool>()?)
    }

    fn execute_callback(
        &self,
        name: &str,
        path: &str,
        argv: &[String],
        cwd: &str,
    ) -> Result<(), CallError> {
        self.call_method(Some(name), path, Some(INTERFACE), METHOD, &(argv, cwd))?;
        Ok(())
    }
}

/// The plugin's bus name for the app identifier (built without the plugin's
/// `semver` feature, which Navaja does not enable).
fn bus_name(identifier: &str) -> String {
    format!("{identifier}.SingleInstance")
}

/// The object path the plugin serves at for `name`: dots become slashes and
/// hyphens underscores, under `/`.
fn object_path(name: &str) -> String {
    let path = name.replace('.', "/").replace('-', "_");
    if path.starts_with('/') {
        path
    } else {
        format!("/{path}")
    }
}

/// The launcher's activation token, from `XDG_ACTIVATION_TOKEN` (Wayland)
/// or else `DESKTOP_STARTUP_ID` (X11): the first one Navaja accepts.
fn token_from_env() -> Option<ActivationToken> {
    ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find_map(|value| value.to_str().and_then(ActivationToken::new))
}

/// Hands this launch to the Navaja that runs with `identifier`, if one does.
/// No session bus means no primary to find: the launch starts as today.
pub fn hand_off(identifier: &str) -> Outcome {
    let Ok(bus) = ConnectionBuilder::session()
        .and_then(|builder| builder.method_timeout(CALL_TIMEOUT).build())
    else {
        return Outcome::NoPrimary;
    };
    // Each argument keeps its place, so one that is not valid Unicode can't
    // move `--tool`'s value: replaced characters make it no tool id.
    let argv = std::env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    let cwd = cwd.to_str().unwrap_or_default();
    hand_off_over(&bus, identifier, argv, cwd, token_from_env())
}

fn hand_off_over(
    bus: &impl Bus,
    identifier: &str,
    mut argv: Vec<String>,
    cwd: &str,
    token: Option<ActivationToken>,
) -> Outcome {
    let name = bus_name(identifier);
    match bus.has_owner(&name) {
        Ok(true) => {}
        Ok(false) => return Outcome::NoPrimary,
        Err(error) => {
            tracing::warn!(?error, "could not ask whether Navaja already runs");
            return Outcome::NoPrimary;
        }
    }
    let activation_token = token.is_some();
    // Last, so it wins over one already on the command line.
    argv.extend(token.map(|token| token.to_arg()));
    match bus.execute_callback(&name, &object_path(&name), &argv, cwd) {
        Ok(()) => {
            tracing::info!(
                activation_token,
                "handed the launch to the running instance"
            );
            Outcome::HandedOff
        }
        // The primary quit in between: this launch takes its place.
        Err(CallError::NoOwner) => Outcome::NoPrimary,
        Err(CallError::Other(error)) => {
            tracing::warn!(%error, "could not hand the launch to the running instance");
            Outcome::Failed
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use zbus::fdo;

    use super::*;

    const IDENTIFIER: &str = "io.github.joaovitorpina.Navaja.e2e";

    #[test]
    fn the_name_and_path_are_the_plugins() {
        let name = bus_name(IDENTIFIER);
        assert_eq!(name, "io.github.joaovitorpina.Navaja.e2e.SingleInstance");
        assert_eq!(
            object_path(&name),
            "/io/github/joaovitorpina/Navaja/e2e/SingleInstance"
        );
        assert_eq!(
            object_path("my-app.SingleInstance"),
            "/my_app/SingleInstance"
        );
    }

    /// One `ExecuteCallback` call: name, path, argv and working directory.
    type Call = (String, String, Vec<String>, String);

    /// A bus with a scripted owner and call result that records each call.
    struct FakeBus {
        owner: fn() -> Result<bool, CallError>,
        call: fn() -> Result<(), CallError>,
        calls: RefCell<Vec<Call>>,
    }

    impl FakeBus {
        fn new(
            owner: fn() -> Result<bool, CallError>,
            call: fn() -> Result<(), CallError>,
        ) -> Self {
            Self {
                owner,
                call,
                calls: RefCell::default(),
            }
        }
    }

    impl Bus for FakeBus {
        fn has_owner(&self, name: &str) -> Result<bool, CallError> {
            assert_eq!(name, bus_name(IDENTIFIER));
            (self.owner)()
        }

        fn execute_callback(
            &self,
            name: &str,
            path: &str,
            argv: &[String],
            cwd: &str,
        ) -> Result<(), CallError> {
            self.calls.borrow_mut().push((
                name.to_owned(),
                path.to_owned(),
                argv.to_vec(),
                cwd.to_owned(),
            ));
            (self.call)()
        }
    }

    fn argv() -> Vec<String> {
        vec!["navaja".to_owned(), "--tool".to_owned(), "uuid".to_owned()]
    }

    fn token() -> Option<ActivationToken> {
        ActivationToken::new("gnome-shell/navaja/1-2-host_TIME3")
    }

    #[test]
    fn with_no_navaja_running_the_launch_starts_normally() {
        let bus = FakeBus::new(|| Ok(false), || panic!("no call without an owner"));
        assert_eq!(
            hand_off_over(&bus, IDENTIFIER, argv(), "/home", token()),
            Outcome::NoPrimary
        );
        assert!(bus.calls.borrow().is_empty());
    }

    #[test]
    fn a_bus_that_cannot_answer_means_no_primary() {
        let bus = FakeBus::new(
            || Err(CallError::Other("no bus".to_owned())),
            || panic!("no call without an owner"),
        );
        assert_eq!(
            hand_off_over(&bus, IDENTIFIER, argv(), "/home", token()),
            Outcome::NoPrimary
        );
    }

    #[test]
    fn the_running_navaja_gets_argv_the_token_and_the_working_directory() {
        let bus = FakeBus::new(|| Ok(true), || Ok(()));
        assert_eq!(
            hand_off_over(&bus, IDENTIFIER, argv(), "/home", token()),
            Outcome::HandedOff
        );
        let calls = bus.calls.borrow();
        let (name, path, argv, cwd) = &calls[0];
        assert_eq!(calls.len(), 1);
        assert_eq!(name, "io.github.joaovitorpina.Navaja.e2e.SingleInstance");
        assert_eq!(path, "/io/github/joaovitorpina/Navaja/e2e/SingleInstance");
        assert_eq!(
            argv,
            &[
                "navaja",
                "--tool",
                "uuid",
                "--activation-token=gnome-shell/navaja/1-2-host_TIME3"
            ]
        );
        assert_eq!(cwd, "/home");
        let parsed = crate::args::parse(argv.clone());
        assert_eq!(parsed.tool.as_deref(), Some("uuid"));
        assert_eq!(parsed.activation_token, token());
    }

    #[test]
    fn without_a_token_only_argv_is_handed_over() {
        let bus = FakeBus::new(|| Ok(true), || Ok(()));
        assert_eq!(
            hand_off_over(&bus, IDENTIFIER, argv(), "/home", None),
            Outcome::HandedOff
        );
        assert_eq!(bus.calls.borrow()[0].2, argv());
    }

    #[test]
    fn a_primary_that_quit_in_between_leaves_the_launch_to_start() {
        let bus = FakeBus::new(|| Ok(true), || Err(CallError::NoOwner));
        assert_eq!(
            hand_off_over(&bus, IDENTIFIER, argv(), "/home", token()),
            Outcome::NoPrimary
        );
    }

    #[test]
    fn a_failed_call_to_a_running_navaja_still_ends_this_launch() {
        let bus = FakeBus::new(|| Ok(true), || Err(CallError::Other("timeout".to_owned())));
        assert_eq!(
            hand_off_over(&bus, IDENTIFIER, argv(), "/home", token()),
            Outcome::Failed
        );
    }

    #[test]
    fn unknown_names_count_as_no_owner() {
        let error = CallError::from(zbus::Error::FDO(Box::new(fdo::Error::ServiceUnknown(
            "gone".to_owned(),
        ))));
        assert!(matches!(error, CallError::NoOwner));
        let error = CallError::from(zbus::Error::FDO(Box::new(fdo::Error::NameHasNoOwner(
            "gone".to_owned(),
        ))));
        assert!(matches!(error, CallError::NoOwner));
        let error = CallError::from(zbus::Error::FDO(Box::new(fdo::Error::NoReply(
            "slow".to_owned(),
        ))));
        assert!(matches!(error, CallError::Other(_)));
    }

    /// The plugin's interface, as it declares it, recording what it gets.
    struct StubPrimary(Arc<Mutex<Vec<Received>>>);

    /// What the primary got: argv and the working directory.
    type Received = (Vec<String>, String);

    #[zbus::interface(name = "org.SingleInstance.DBus")]
    impl StubPrimary {
        fn execute_callback(&mut self, argv: Vec<String>, cwd: String) {
            self.0.lock().unwrap().push((argv, cwd));
        }
    }

    /// The real call reaches the plugin's interface with the plugin's
    /// signature, over a peer-to-peer connection, since the test step has
    /// no session bus.
    #[test]
    fn the_call_matches_the_plugins_interface() {
        let name = bus_name(IDENTIFIER);
        let path = object_path(&name);
        let got = Arc::new(Mutex::new(Vec::new()));
        let (server_end, client_end) = UnixStream::pair().unwrap();
        let server = std::thread::spawn({
            let path = path.clone();
            let stub = StubPrimary(Arc::clone(&got));
            move || {
                ConnectionBuilder::async_io_unix_stream(server_end)
                    .server(zbus::Guid::generate())
                    .unwrap()
                    .p2p()
                    .serve_at(path.as_str(), stub)
                    .unwrap()
                    .build()
                    .unwrap()
            }
        });
        let client = ConnectionBuilder::async_io_unix_stream(client_end)
            .p2p()
            .build()
            .unwrap();
        let _server = server.join().unwrap();

        let argv = vec!["navaja".to_owned(), "--activation-token=kwin-12".to_owned()];
        client
            .execute_callback(&name, &path, &argv, "/tmp")
            .unwrap();
        assert_eq!(*got.lock().unwrap(), vec![(argv, "/tmp".to_owned())]);
    }
}
