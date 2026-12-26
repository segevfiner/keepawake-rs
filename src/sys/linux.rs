//! Linux backend.
//!
//! Display inhibition prefers Wayland idle inhibition
//! (`zwp_idle_inhibit_manager_v1`) on a mapped 1×1
//! `wlr-layer-shell` background layer surface (namespace
//! `keepawake-rs`) when `WAYLAND_DISPLAY` is set and the compositor
//! advertises both protocols. This targets Sway 1.11+ (verified live
//! on Sway 1.12); Sway 1.11+ only honours an inhibitor whose surface
//! is a mapped layer surface (or a visible view), so the surface is
//! mapped (buffer committed after the initial configure) before the
//! inhibitor is created on it. The surface is bound to the first
//! advertised `wl_output`, if any.
//!
//! If Wayland acquisition fails for any reason, display inhibition
//! falls back to [`org.freedesktop.ScreenSaver`]. The two mechanisms
//! are never both engaged for one request: Wayland success means
//! ScreenSaver is not attempted, and ScreenSaver is attempted only
//! after Wayland has failed. If both fail, the display failure
//! reports both causes in attempt order in the returned error message.
//!
//! Idle and sleep inhibition are unchanged [systemd Inhibitor Locks]
//! via logind (`Manager.Inhibit("idle"/"sleep", …, "block")`);
//! dropping the lock fd releases them. `-i` only suppresses
//! `swayidle` configurations containing a logind event — a
//! timeout-only `swayidle` ignores logind inhibitors.
//!
//! Acquisition attempts every requested mechanism (no
//! short-circuit) and is all-or-nothing: if any mechanism fails,
//! every handle acquired for the request is dropped (released, in
//! reverse order) and the returned error names each failed mechanism
//! with its cause. No partially-effective value is handed out.
//!
//! Limitations: the layer surface is bound to the first advertised
//! `wl_output`, so disabling or hot-unplugging that output may
//! silently deactivate the inhibitor (no rebinding is done). While
//! the session is locked, Sway only honours inhibitors on the lock
//! surface, so a held inhibitor prevents *entering* idle/lock but
//! does not alter lock-screen idle handling. Per the idle-inhibit protocol, an inhibitor created
//! while already idle takes effect after the next de-idle/re-idle
//! cycle; on Sway 1.12 it was observed to take effect immediately
//! instead, so that timing is not reliable. If the compositor
//! disconnects or the layer surface closes after creation, Wayland
//! inhibition ends silently — there is no callback/notification API
//! and the [`KeepAwake`] value does not signal the loss — while any
//! logind handles remain held until dropped.
//!
//! For VT, should we add support for using `setterm -blank`? is there something better?
//!
//! Debug with `systemd-inhibit --list` (logind inhibitors only;
//! Wayland inhibitors are never listed there),
//! `gnome-session-inhibit --list`, `swayidle -d`, and `WAYLAND_DEBUG=1`.
//!
//! [`org.freedesktop.ScreenSaver`]: https://people.freedesktop.org/~hadess/idle-inhibition-spec/re01.html
//! [`zwp_idle_inhibit_manager_v1`]: https://wayland.app/protocols/wayland-protocols#zwp_idle_inhibit_manager_v1
//! [`wlr-layer-shell`]: https://wayland.app/protocols/wlr-protocols#zwlr_layer_shell_v1
//! [systemd Inhibitor Locks]: https://www.freedesktop.org/wiki/Software/systemd/inhibit/

use std::fmt;

use zbus::{blocking::Connection, proxy};

use crate::Options;

/// A mechanism by which inhibition can be requested on Linux.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
enum Mechanism {
    /// Prevent the display from turning off.
    Display,
    /// Prevent the system from sleeping due to idleness.
    Idle,
    /// Prevent the system from explicitly sleeping.
    Sleep,
}

impl fmt::Display for Mechanism {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Display => "display",
            Self::Idle => "idle",
            Self::Sleep => "sleep",
        })
    }
}

/// Failure of a single requested [`Mechanism`], with its underlying cause.
#[derive(Debug)]
struct MechanismFailure {
    mechanism: Mechanism,
    // Normalised at the acquisition boundary: aggregation happens only at
    // the top level returned by acquisition, where several failures (or
    // several attempts at one mechanism, e.g. Wayland then ScreenSaver)
    // are combined into a single `zbus::Error` message.
    source: Box<Error>,
}

impl MechanismFailure {
    fn new(mechanism: Mechanism, source: Error) -> Self {
        Self {
            mechanism,
            source: Box::new(source),
        }
    }
}

impl fmt::Display for MechanismFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.mechanism, self.source)
    }
}

impl std::error::Error for MechanismFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.source)
    }
}

/// The Linux system error type.
///
/// This is the crate's original design: a plain alias for
/// [`zbus::Error`], kept unchanged. Failures that are not D-Bus
/// failures (Wayland setup problems, or several mechanisms/attempts
/// failing during acquisition) are rendered into this same type as
/// a message-carrying `zbus::Error` (see `wayland_message` and
/// `failed_error`), so `keepawake::SystemError` does not change.
pub type Error = zbus::Error;

/// A Wayland-side failure described only by a message (no underlying
/// error preserved), in the crate's `zbus::Error` alias.
pub(crate) fn wayland_message(msg: impl Into<String>) -> Error {
    zbus::Error::Failure(format!("wayland: {}", msg.into()))
}

/// A plain I/O failure in the crate's `zbus::Error` alias, preserving
/// the underlying `std::io::Error` in the source chain.
pub(crate) fn io_error(err: std::io::Error) -> Error {
    zbus::Error::InputOutput(std::sync::Arc::new(err))
}

/// Combine the causes of several attempts at one mechanism (in attempt
/// order) into a single error message.
fn combine_errors(primary: Error, fallback: Error) -> Error {
    zbus::Error::Failure(format!("{primary}; {fallback}"))
}

/// Combine per-mechanism acquisition failures into a single error whose
/// message names each failed mechanism with its cause, in the order the
/// mechanisms were attempted.
fn failed_error(failures: &[MechanismFailure]) -> Error {
    let msg = failures
        .iter()
        .map(|failure| failure.to_string())
        .collect::<Vec<_>>()
        .join("; ");
    zbus::Error::Failure(msg)
}

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Manager {
    /// Inhibit method
    fn inhibit(
        &self,
        what: &str,
        who: &str,
        why: &str,
        mode: &str,
    ) -> zbus::Result<zbus::zvariant::OwnedFd>;
}

#[proxy(assume_defaults = true)]
trait ScreenSaver {
    /// Inhibit method
    fn inhibit(&self, application_name: &str, reason_for_inhibit: &str) -> zbus::Result<u32>;

    /// UnInhibit method
    fn un_inhibit(&self, cookie: u32) -> zbus::Result<()>;
}

/// A provider for one mechanism slot (display, idle, or sleep).
///
/// Dropping `Handle` must release the inhibition it acquired. Providers
/// must not return an aggregated multi-mechanism error; aggregation
/// is [`acquire_all`]'s job.
trait Provider {
    type Handle;

    fn acquire(&self, options: &Options) -> Result<Self::Handle, Error>;
}

/// A provider that tries `primary` first and falls back to `fallback`
/// only when the primary fails. At most one handle is ever engaged: on
/// primary success the fallback is never attempted; on fallback success no
/// primary handle exists (its acquisition failed). When both fail, the
/// causes are reported in attempt order in the returned error message.
struct FallbackProvider<P, F> {
    primary: P,
    fallback: F,
}

impl<P, F> FallbackProvider<P, F> {
    fn new(primary: P, fallback: F) -> Self {
        Self { primary, fallback }
    }
}

/// Handle engaged by [`FallbackProvider`]: exactly one alternative.
enum FallbackHandle<P, F>
where
    P: Provider,
    F: Provider,
{
    Primary(<P as Provider>::Handle),
    Fallback(<F as Provider>::Handle),
}

impl<P, F> fmt::Debug for FallbackHandle<P, F>
where
    P: Provider,
    F: Provider,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Primary(_) => "FallbackHandle::Primary(..)",
            Self::Fallback(_) => "FallbackHandle::Fallback(..)",
        })
    }
}

impl<P, F> Provider for FallbackProvider<P, F>
where
    P: Provider,
    F: Provider,
{
    type Handle = FallbackHandle<P, F>;

    fn acquire(&self, options: &Options) -> Result<Self::Handle, Error> {
        match self.primary.acquire(options) {
            Ok(handle) => Ok(FallbackHandle::Primary(handle)),
            Err(primary_err) => match self.fallback.acquire(options) {
                Ok(handle) => Ok(FallbackHandle::Fallback(handle)),
                Err(fallback_err) => Err(combine_errors(primary_err, fallback_err)),
            },
        }
    }
}

/// Handles acquired for one request, held purely for their `Drop` release.
#[derive(Debug)]
#[allow(dead_code)]
struct Acquired<D, I, S> {
    display: Option<D>,
    idle: Option<I>,
    sleep: Option<S>,
}

/// Attempt every requested mechanism, even if an earlier one fails.
///
/// Creation is all-or-nothing: if any requested mechanism fails, every
/// handle acquired for this request is dropped (released, in reverse
/// acquisition order) and an error naming each failed mechanism
/// is returned. No partially-effective value is handed to the caller.
type AcquireResult<Dp, Ip, Sp> = Result<
    Acquired<<Dp as Provider>::Handle, <Ip as Provider>::Handle, <Sp as Provider>::Handle>,
    Error,
>;

fn acquire_all<Dp, Ip, Sp>(
    display: &Dp,
    idle: &Ip,
    sleep: &Sp,
    options: &Options,
) -> AcquireResult<Dp, Ip, Sp>
where
    Dp: Provider,
    Ip: Provider,
    Sp: Provider,
{
    let mut failures = Vec::new();

    let mut display_handle = None;
    if options.display {
        match display.acquire(options) {
            Ok(handle) => display_handle = Some(handle),
            Err(err) => failures.push(MechanismFailure::new(Mechanism::Display, err)),
        }
    }

    let mut idle_handle = None;
    if options.idle {
        match idle.acquire(options) {
            Ok(handle) => idle_handle = Some(handle),
            Err(err) => failures.push(MechanismFailure::new(Mechanism::Idle, err)),
        }
    }

    let mut sleep_handle = None;
    if options.sleep {
        match sleep.acquire(options) {
            Ok(handle) => sleep_handle = Some(handle),
            Err(err) => failures.push(MechanismFailure::new(Mechanism::Sleep, err)),
        }
    }

    if failures.is_empty() {
        Ok(Acquired {
            display: display_handle,
            idle: idle_handle,
            sleep: sleep_handle,
        })
    } else {
        // Roll back: releasing is dropping. Reverse acquisition order.
        drop(sleep_handle);
        drop(idle_handle);
        drop(display_handle);
        Err(failed_error(&failures))
    }
}

struct ScreenSaverHandle {
    proxy: ScreenSaverProxyBlocking<'static>,
    cookie: u32,
}

impl Drop for ScreenSaverHandle {
    fn drop(&mut self) {
        // Best effort: the session bus may already be gone.
        let _ = self.proxy.un_inhibit(self.cookie);
    }
}

/// Display inhibition via `org.freedesktop.ScreenSaver`.
///
/// This is the fallback half of the composed display provider: it is
/// attempted only after the Wayland provider has failed, and the two
/// engages are never both held (see [`FallbackProvider`]). When both
/// fail, their causes are composed into one error message in attempt
/// order.
struct ScreenSaverProvider;

impl Provider for ScreenSaverProvider {
    type Handle = ScreenSaverHandle;

    fn acquire(&self, options: &Options) -> Result<Self::Handle, Error> {
        let connection = Connection::session()?;
        let proxy = ScreenSaverProxyBlocking::new(&connection)?;
        let cookie = proxy.inhibit(&options.app_reverse_domain, &options.reason)?;
        Ok(Self::Handle { proxy, cookie })
    }
}

/// Inhibition via a logind inhibitor lock: dropping the fd releases it.
/// Each provider opens its own connection, so a bus failure is reported
/// independently for idle and for sleep.
#[allow(dead_code)] // Held solely so dropping it closes the fd (release).
struct LogindHandle(zbus::zvariant::OwnedFd);

struct LogindProvider {
    what: &'static str,
}

impl Provider for LogindProvider {
    type Handle = LogindHandle;

    fn acquire(&self, options: &Options) -> Result<Self::Handle, Error> {
        let connection = Connection::system()?;
        let proxy = ManagerProxyBlocking::new(&connection)?;
        let fd = proxy.inhibit(self.what, &options.app_name, &options.reason, "block")?;
        Ok(LogindHandle(fd))
    }
}

mod wayland;

pub struct KeepAwake {
    #[allow(dead_code)] // Held for the handles' `Drop` release side effects.
    acquired: Acquired<
        FallbackHandle<wayland::WaylandProvider, ScreenSaverProvider>,
        LogindHandle,
        LogindHandle,
    >,
}

impl KeepAwake {
    pub fn new(options: Options) -> Result<Self, Error> {
        let acquired = acquire_all(
            &FallbackProvider::new(wayland::WaylandProvider, ScreenSaverProvider),
            &LogindProvider { what: "idle" },
            &LogindProvider { what: "sleep" },
            &options,
        )?;
        Ok(Self { acquired })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Debug)]
    struct FakeHandle {
        mechanism: Mechanism,
        released: Arc<Mutex<Vec<Mechanism>>>,
    }

    impl Drop for FakeHandle {
        fn drop(&mut self) {
            self.released.lock().unwrap().push(self.mechanism);
        }
    }

    struct FakeProvider {
        mechanism: Mechanism,
        fail: bool,
        attempts: Arc<Mutex<Vec<Mechanism>>>,
        released: Arc<Mutex<Vec<Mechanism>>>,
    }

    impl FakeProvider {
        fn new(
            mechanism: Mechanism,
            fail: bool,
            attempts: Arc<Mutex<Vec<Mechanism>>>,
            released: Arc<Mutex<Vec<Mechanism>>>,
        ) -> Self {
            Self {
                mechanism,
                fail,
                attempts,
                released,
            }
        }
    }

    impl Provider for FakeProvider {
        type Handle = FakeHandle;

        fn acquire(&self, _options: &Options) -> Result<Self::Handle, Error> {
            self.attempts.lock().unwrap().push(self.mechanism);
            if self.fail {
                Err(zbus::Error::Failure(format!(
                    "fake {} failure",
                    self.mechanism
                )))
            } else {
                Ok(FakeHandle {
                    mechanism: self.mechanism,
                    released: Arc::clone(&self.released),
                })
            }
        }
    }

    fn options(display: bool, idle: bool, sleep: bool) -> Options {
        Options {
            display,
            idle,
            sleep,
            reason: "User requested".to_string(),
            app_name: "keepawake-rs".to_string(),
            app_reverse_domain: "io.github.segevfiner.keepawake-rs".to_string(),
        }
    }

    type FakeProviders = (
        FakeProvider,
        FakeProvider,
        FakeProvider,
        Arc<Mutex<Vec<Mechanism>>>,
        Arc<Mutex<Vec<Mechanism>>>,
    );

    fn fake_providers(display_fail: bool, idle_fail: bool, sleep_fail: bool) -> FakeProviders {
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let released = Arc::new(Mutex::new(Vec::new()));
        (
            FakeProvider::new(
                Mechanism::Display,
                display_fail,
                Arc::clone(&attempts),
                Arc::clone(&released),
            ),
            FakeProvider::new(
                Mechanism::Idle,
                idle_fail,
                Arc::clone(&attempts),
                Arc::clone(&released),
            ),
            FakeProvider::new(
                Mechanism::Sleep,
                sleep_fail,
                Arc::clone(&attempts),
                Arc::clone(&released),
            ),
            attempts,
            released,
        )
    }

    fn failed_mechanisms(err: &Error) -> Vec<Mechanism> {
        // Acquisition failures are combined into one `zbus::Error` whose
        // message names each failed mechanism as `<mechanism>: <cause>`.
        let text = err.to_string();
        [Mechanism::Display, Mechanism::Idle, Mechanism::Sleep]
            .into_iter()
            .filter(|mechanism| text.contains(&format!("{mechanism}:")))
            .collect()
    }

    #[test]
    fn all_succeed_attempts_all_and_releases_on_drop() {
        let (display, idle, sleep, attempts, released) = fake_providers(false, false, false);
        let acquired = acquire_all(&display, &idle, &sleep, &options(true, true, true))
            .expect("all mechanisms succeed");
        assert_eq!(
            *attempts.lock().unwrap(),
            vec![Mechanism::Display, Mechanism::Idle, Mechanism::Sleep]
        );
        assert!(acquired.display.is_some());
        assert!(acquired.idle.is_some());
        assert!(acquired.sleep.is_some());
        assert!(released.lock().unwrap().is_empty());
        drop(acquired);
        assert_eq!(
            *released.lock().unwrap(),
            vec![Mechanism::Display, Mechanism::Idle, Mechanism::Sleep]
        );
    }

    #[test]
    fn display_failure_still_attempts_idle_and_sleep_and_rolls_back() {
        let (display, idle, sleep, attempts, released) = fake_providers(true, false, false);
        let err = acquire_all(&display, &idle, &sleep, &options(true, true, true))
            .expect_err("display failure must fail creation");
        assert_eq!(
            *attempts.lock().unwrap(),
            vec![Mechanism::Display, Mechanism::Idle, Mechanism::Sleep]
        );
        assert_eq!(failed_mechanisms(&err), vec![Mechanism::Display]);
        // Rollback releases everything acquired, in reverse acquisition order.
        assert_eq!(
            *released.lock().unwrap(),
            vec![Mechanism::Sleep, Mechanism::Idle]
        );
        assert!(err.to_string().contains("display"));
        assert!(err.to_string().contains("fake display failure"));
    }

    #[test]
    fn idle_failure_still_attempts_sleep_and_rolls_back() {
        let (display, idle, sleep, attempts, released) = fake_providers(false, true, false);
        let err = acquire_all(&display, &idle, &sleep, &options(true, true, true))
            .expect_err("idle failure must fail creation");
        assert_eq!(
            *attempts.lock().unwrap(),
            vec![Mechanism::Display, Mechanism::Idle, Mechanism::Sleep]
        );
        assert_eq!(failed_mechanisms(&err), vec![Mechanism::Idle]);
        assert_eq!(
            *released.lock().unwrap(),
            vec![Mechanism::Sleep, Mechanism::Display]
        );
    }

    #[test]
    fn all_fail_reports_each_mechanism_with_its_cause() {
        let (display, idle, sleep, attempts, released) = fake_providers(true, true, true);
        let err = acquire_all(&display, &idle, &sleep, &options(true, true, true))
            .expect_err("all failures must fail creation");
        assert_eq!(
            *attempts.lock().unwrap(),
            vec![Mechanism::Display, Mechanism::Idle, Mechanism::Sleep]
        );
        assert_eq!(
            failed_mechanisms(&err),
            vec![Mechanism::Display, Mechanism::Idle, Mechanism::Sleep]
        );
        assert!(released.lock().unwrap().is_empty());
        let text = err.to_string();
        assert!(text.contains("display: fake display failure"), "{text}");
        assert!(text.contains("idle: fake idle failure"), "{text}");
        assert!(text.contains("sleep: fake sleep failure"), "{text}");
    }

    #[test]
    fn only_requested_mechanisms_are_attempted() {
        let (display, idle, sleep, attempts, released) = fake_providers(false, true, false);
        let err = acquire_all(&display, &idle, &sleep, &options(false, true, false))
            .expect_err("idle-only failure must fail creation");
        assert_eq!(*attempts.lock().unwrap(), vec![Mechanism::Idle]);
        assert_eq!(failed_mechanisms(&err), vec![Mechanism::Idle]);
        assert!(released.lock().unwrap().is_empty());
    }

    #[test]
    fn display_only_success_attempts_only_display() {
        let (display, idle, sleep, attempts, _released) = fake_providers(false, true, true);
        let acquired = acquire_all(&display, &idle, &sleep, &options(true, false, false))
            .expect("display-only success");
        assert_eq!(*attempts.lock().unwrap(), vec![Mechanism::Display]);
        assert!(acquired.display.is_some());
        assert!(acquired.idle.is_none());
        assert!(acquired.sleep.is_none());
    }
    struct LabelHandle {
        label: &'static str,
        released: Arc<Mutex<Vec<&'static str>>>,
    }

    impl Drop for LabelHandle {
        fn drop(&mut self) {
            self.released.lock().unwrap().push(self.label);
        }
    }

    struct LabelProvider {
        label: &'static str,
        fail: bool,
        attempts: Arc<Mutex<Vec<&'static str>>>,
        released: Arc<Mutex<Vec<&'static str>>>,
    }

    impl Provider for LabelProvider {
        type Handle = LabelHandle;

        fn acquire(&self, _options: &Options) -> Result<Self::Handle, Error> {
            self.attempts.lock().unwrap().push(self.label);
            if self.fail {
                Err(zbus::Error::Failure(format!("fake {} failure", self.label)))
            } else {
                Ok(LabelHandle {
                    label: self.label,
                    released: Arc::clone(&self.released),
                })
            }
        }
    }

    fn display_fallback(
        attempts: Arc<Mutex<Vec<&'static str>>>,
        released: Arc<Mutex<Vec<&'static str>>>,
        primary_fail: bool,
        fallback_fail: bool,
    ) -> FallbackProvider<LabelProvider, LabelProvider> {
        FallbackProvider::new(
            LabelProvider {
                label: "wayland",
                fail: primary_fail,
                attempts: Arc::clone(&attempts),
                released: Arc::clone(&released),
            },
            LabelProvider {
                label: "screensaver",
                fail: fallback_fail,
                attempts,
                released,
            },
        )
    }

    #[test]
    fn fallback_primary_success_never_tries_fallback() {
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let released = Arc::new(Mutex::new(Vec::new()));
        let provider = display_fallback(Arc::clone(&attempts), Arc::clone(&released), false, true);
        let handle = provider
            .acquire(&options(true, false, false))
            .expect("primary succeeds");
        assert!(matches!(handle, FallbackHandle::Primary(_)));
        assert_eq!(*attempts.lock().unwrap(), vec!["wayland"]);
        drop(handle);
        assert_eq!(*released.lock().unwrap(), vec!["wayland"]);
    }

    #[test]
    fn fallback_fallback_success_engages_only_fallback() {
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let released = Arc::new(Mutex::new(Vec::new()));
        let provider = display_fallback(Arc::clone(&attempts), Arc::clone(&released), true, false);
        let handle = provider
            .acquire(&options(true, false, false))
            .expect("fallback succeeds");
        assert!(matches!(handle, FallbackHandle::Fallback(_)));
        assert_eq!(*attempts.lock().unwrap(), vec!["wayland", "screensaver"]);
        drop(handle);
        assert_eq!(*released.lock().unwrap(), vec!["screensaver"]);
    }

    #[test]
    fn fallback_both_fail_reports_multiple_in_attempt_order() {
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let released = Arc::new(Mutex::new(Vec::new()));
        let provider = display_fallback(Arc::clone(&attempts), Arc::clone(&released), true, true);
        let err = provider
            .acquire(&options(true, false, false))
            .expect_err("both fail");
        let text = err.to_string();
        let wayland_pos = text
            .find("fake wayland failure")
            .expect("primary cause must be in the combined error");
        let fallback_pos = text
            .find("fake screensaver failure")
            .expect("fallback cause must be in the combined error");
        assert!(
            wayland_pos < fallback_pos,
            "causes must appear in attempt order: {text}"
        );
        assert!(released.lock().unwrap().is_empty());
    }

    #[test]
    fn wayland_error_displays_cause() {
        let err = wayland_message("WAYLAND_DISPLAY not set");
        assert!(err.to_string().contains("WAYLAND_DISPLAY not set"), "{err}");
    }

    fn chain_contains_io_error(err: &Error) -> bool {
        let mut current: Option<&(dyn std::error::Error + 'static)> = Some(err);
        while let Some(e) = current {
            // zbus wraps the io error in an `Arc` inside `InputOutput`.
            if e.downcast_ref::<std::io::Error>().is_some()
                || e.downcast_ref::<std::sync::Arc<std::io::Error>>().is_some()
            {
                return true;
            }
            current = e.source();
        }
        false
    }

    #[test]
    fn wayland_io_cause_is_preserved_in_source_chain() {
        let err = io_error(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "boom-wayland-io",
        ));
        assert!(err.to_string().contains("boom-wayland-io"), "{err}");
        assert!(
            chain_contains_io_error(&err),
            "source chain must reach the io::Error cause: {err:?}"
        );
    }

    #[test]
    fn mechanism_failure_source_is_its_cause() {
        let failure = MechanismFailure::new(
            Mechanism::Display,
            zbus::Error::Failure("fake cause".to_string()),
        );
        assert_eq!(failure.to_string(), "display: fake cause");
        let source: &(dyn std::error::Error + 'static) =
            std::error::Error::source(&failure).expect("failure must expose its cause");
        assert_eq!(source.to_string(), "fake cause");
        let cause = source.downcast_ref::<Error>().expect("cause is an Error");
        assert!(matches!(cause, zbus::Error::Failure(_)), "{cause:?}");
    }
}
