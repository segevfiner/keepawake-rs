//! Keep your computer awake.
//!
//! # Examples
//!
//! ```
//! # fn try_main() -> keepawake::Result<()> {
//! let _awake = keepawake::Builder::default()
//!     .display(true)
//!     .reason("Video playback")
//!     .app_name("My prog")
//!     .app_reverse_domain("io.github.myprog")
//!     .create()?;
//! # Ok(())
//! # }
//! # try_main();
//! ```
//!
//! ```
//! # fn try_main() -> keepawake::Result<()> {
//! let _awake = keepawake::Builder::default()
//!     .display(true)
//!     .idle(true)
//!     .sleep(true)
//!     .create()?;
//! # Ok(())
//! # }
//! # try_main();
//! ```
//!
//! # Linux notes
//!
//! Display inhibition on Linux prefers the Wayland idle-inhibit
//! protocol (`zwp_idle_inhibit_manager_v1`) on a mapped 1×1
//! `wlr-layer-shell` background layer surface when `WAYLAND_DISPLAY`
//! is set and the compositor advertises both protocols. This targets
//! Sway 1.11+ (verified live on Sway 1.12): Sway 1.11+ only honours
//! inhibitors on mapped layer surfaces, so the surface is mapped
//! before the inhibitor is created on it. If Wayland is unavailable
//! or fails, display inhibition falls back to the
//! `org.freedesktop.ScreenSaver` D-Bus mechanism; the two are never
//! both engaged for one request. Idle and sleep inhibition are
//! unchanged logind inhibitor locks (`idle`/`sleep`, `"block"`).
//!
//! Caveats: the layer surface is bound to the first advertised
//! `wl_output`, so disabling or hot-unplugging that output may
//! silently deactivate the inhibitor. `-i` only suppresses `swayidle`
//! configurations containing a logind event (a timeout-only
//! `swayidle` ignores logind). A held
//! inhibitor prevents entering idle/lock from an unlocked state, but
//! once locked Sway only honours inhibitors on the lock surface, so
//! lock-screen idle handling is unaffected. An inhibitor created
//! while already idle takes effect, per the protocol, after the next
//! de-idle/re-idle cycle; on Sway 1.12 it was instead observed to
//! clear idle immediately, so do not rely on that timing.
//!
//! Creation attempts every requested mechanism and is
//! all-or-nothing on Linux: if any mechanism fails, everything
//! acquired is released and the returned [`SystemError`] message
//! identifies each failed mechanism (for display, both the Wayland
//! and ScreenSaver causes when both were tried). If the compositor disconnects after
//! creation, Wayland inhibition ends silently with no callback API.

use derive_builder::Builder;
use thiserror::Error;

mod sys;

#[cfg(feature = "capi")]
pub mod capi;

/// A system error whose actual type varies by target.
pub use sys::Error as SystemError;

/// Error type.
#[derive(Error, Debug)]
pub enum Error {
    #[error("builder: {0}")]
    Builder(#[from] BuilderError),

    #[error("system: {0}")]
    System(#[from] SystemError),
}

/// A specialized [`Result`](std::result::Result) type for this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Builder, Debug)]
#[builder(public, name = "Builder", build_fn(private))]
#[allow(dead_code)] // Some fields are unused on some platforms
struct Options {
    /// Prevent the display from turning off.
    #[builder(default)]
    display: bool,

    /// Prevent the system from sleeping due to idleness.
    #[builder(default)]
    idle: bool,

    /// Prevent the system from explicitly sleeping. Only works under certain, OS dependant, conditions.
    #[builder(default)]
    sleep: bool,

    // TODO Reconsider this defaults. They are really meant for the CLI.
    /// Reason the consumer is keeping the system awake. Defaults to `"User requested"`. (Used on Linux & macOS)
    #[builder(setter(into), default = "\"User requested\".to_string()")]
    reason: String,

    /// Name of the program keeping the system awake. Defaults to `"keepawake-rs"`. (Used on Linux)
    #[builder(setter(into), default = "\"keepawake-rs\".to_string()")]
    app_name: String,

    /// Reverse domain name of the program keeping the system awake. Defaults to `"io.github.segevfiner.keepawake-rs"`. (Used on Linux)
    #[builder(
        setter(into),
        default = "\"io.github.segevfiner.keepawake-rs\".to_string()"
    )]
    app_reverse_domain: String,
}

impl Builder {
    /// Create the [`KeepAwake`].
    ///
    /// On Linux, every requested mechanism is attempted and creation
    /// is all-or-nothing: if any requested mechanism fails, anything
    /// acquired for the request is released and the error identifies
    /// each failed mechanism.
    pub fn create(&self) -> Result<KeepAwake> {
        Ok(KeepAwake {
            _imp: sys::KeepAwake::new(self.build()?)?,
        })
    }
}

/// Keeps the machine or display awake (as configured), until dropped. Create using [struct@Builder].
pub struct KeepAwake {
    _imp: sys::KeepAwake,
}
