# keepawake-rs
[![Crates.io](https://img.shields.io/crates/v/keepawake)](https://crates.io/crates/keepawake)
[![docs.rs](https://img.shields.io/docsrs/keepawake)](https://docs.rs/keepawake)
[![CI](https://github.com/segevfiner/keepawake-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/segevfiner/keepawake-rs/actions/workflows/ci.yml)

Keep your computer awake. Like [`caffeinate`], [`systemd-inhibit`]/[`gnome-session-inhibit`], or [PowerToys Awake], but cross-platform and written in [Rust].

Also available as a [Rust crate], and as a [C library](#c-library-experimental) (experimental).

[`caffeinate`]: https://ss64.com/osx/caffeinate.html
[`systemd-inhibit`]: https://www.freedesktop.org/software/systemd/man/systemd-inhibit.html
[`gnome-session-inhibit`]: https://manpages.ubuntu.com/manpages/jammy/man1/gnome-session-inhibit.1.html
[PowerToys Awake]: https://learn.microsoft.com/en-us/windows/powertoys/awake
[Rust]: https://www.rust-lang.org/
[Rust crate]: https://docs.rs/keepawake

## Usage
```
Keep your computer awake

Usage: keepawake [OPTIONS] [COMMAND]...

Arguments:
  [COMMAND]...  Run the command and wait for it to exit, keeping the computer awake while it runs

Options:
  -d, --display              Keep display on
  -i, --idle                 Keep system from idle sleeping
  -s, --sleep                Keep system from explicitly sleeping (Functionality and conditions for this to work vary by OS)
      --completions <SHELL>  Generate shell completions [possible values: bash, elvish, fish, powershell, zsh]
  -w <PID>                   Wait for the process with the specified pid to exit. This option is ignored when used with the COMMAND argument
  -h, --help                 Print help information
  -V, --version              Print version information
```

See [docs.rs/keepawake](https://docs.rs/keepawake) for library crate documentation and usage.

## Installation

### Cargo
```sh
cargo install keepawake -F bin
```

### Binaries
Download from https://github.com/segevfiner/keepawake-rs/releases/latest.

## Completions
Use: `keepawake --completions <SHELL>` to generate a completion script, you will have to install it
as appropriate for the specific shell you are using.

## C library (experimental)
Built using [cargo-c].

```sh
# build the library, create the .h header, create the .pc file
$ cargo cbuild --destdir=${D} --prefix=/usr --libdir=/usr/lib64
```

```sh
# build the library, create the .h header, create the .pc file and install all of it
$ cargo cinstall --destdir=${D} --prefix=/usr --libdir=/usr/lib64
```

See the generated header file for details on the API. See [cargo-c] for futher details on cargo-c usage.

[cargo-c]: https://crates.io/crates/cargo-c

## Technical Details
|               | Windows                     | macOS                           | Linux                                                                                                          |
| ------------- | --------------------------- | ------------------------------- | -------------------------------------------------------------------------------------------------------------- |
| API           | [`SetThreadExecutionState`] | [`IOPMAssertionCreateWithName`] | Wayland idle-inhibit & [`org.freedesktop.ScreenSaver`] fallback & [systemd Inhibitor Locks]                     |
| Debug command | `powercfg /requests`        | `pmset -g assertions`           | `systemd-inhibit --list` (logind inhibitors only; Wayland inhibitors are not shown), `gnome-session-inhibit --list` |
| display       | `ES_DISPLAY_REQUIRED`       | `PreventUserIdleDisplaySleep`   | Wayland `zwp_idle_inhibit_manager_v1` on a mapped `wlr-layer-shell` background layer surface (preferred, Sway 1.11+); fallback `org.freedesktop.ScreenSaver.Inhibit` |
| idle          | `ES_SYSTEM_REQUIRED`        | `PreventUserIdleSystemSleep`    | `org.freedesktop.login1.Manager.Inhibit("idle")` (unchanged)                                                     |
| sleep         | `ES_AWAYMODE_REQUIRED`      | `PreventSystemSleep`            | `org.freedesktop.login1.Manager.Inhibit("sleep")` (unchanged)                                                    |

### Linux / Sway notes

- **Display (`-d`) on Wayland/Sway:** when `WAYLAND_DISPLAY` is set and the compositor advertises both `zwp_idle_inhibit_manager_v1` and `zwlr_layer_shell_v1`, keepawake prefers the Wayland mechanism: it creates a 1×1 background layer surface, waits for the initial configure, maps it by committing a buffer, and only then creates the idle inhibitor on that mapped surface, holding it for the value's lifetime. There is no visible window, focus change, or workspace dependence. The surface is bound to the first advertised `wl_output`, so disabling or hot-unplugging that output may silently deactivate the inhibitor (no per-output rebinding is done). This targets and was verified on **Sway 1.11+** (verified live on Sway 1.12); Sway 1.11+ does not honour inhibitors on unmapped/bare surfaces, which is why the surface is mapped first. Behaviour on other compositors is not promised.
- **ScreenSaver fallback:** if the Wayland mechanism is unavailable or fails, display inhibition falls back to `org.freedesktop.ScreenSaver.Inhibit` (provided by sessions such as GNOME/KDE, not by Sway). The two mechanisms are **never both engaged** for one request: Wayland success means ScreenSaver is not attempted, and ScreenSaver is attempted only after Wayland fails. If neither works, creation fails (see failure policy below).
- **Idle/sleep (`-i`/`-s`) are unchanged:** they still use logind inhibitor locks (`Manager.Inhibit("idle"/"sleep", …, "block")`) and are orthogonal to display inhibition. Caveat: `-i` only suppresses `swayidle` configurations that contain a logind event (e.g. `before-sleep`, `after-resume`, `lock`, `unlock`, or `idlehint`); a timeout-only `swayidle` setup ignores logind inhibitors, so `-i` alone will not stop its timeouts — use `-d` for that. This was verified live in tickets 02–03.
- **Failure policy (combined flags):** every requested mechanism is attempted, even if an earlier one failed (no short-circuit). Creation is **all-or-nothing**: if any requested mechanism ultimately cannot be established, everything acquired for the request is released again, no partially-effective `KeepAwake` is handed out, and the CLI does not run its command. The returned error names each mechanism that failed, with its cause; for display, when both Wayland and ScreenSaver were tried, both causes are reported, e.g. `Error: system: display: wayland: WAYLAND_DISPLAY not set (or empty); no Wayland display available; org.freedesktop.DBus.Error.ServiceUnknown: The name is not activatable`. A mechanism that succeeded and was then rolled back is not listed as failed.
- **Session-lock behaviour:** holding an inhibitor prevents *entering* idle/lock from an unlocked state. Once the session is locked, Sway only honours inhibitors on the lock surface, so keepawake neither helps nor hinders the lock screen's own idle handling. (Entering the locked state is prevented by the held inhibitor; the lock-screen behaviour itself was reasoned from Sway's rules, not live-tested with `swaylock` in ticket 03.)
- **Already idle:** the idle-inhibit protocol states that an inhibitor created while the system is already idle takes effect after the next de-idle/re-idle (activity) cycle, so the screen may already have turned off or locked before keepawake starts. On Sway 1.12, ticket 03 observed the opposite timing — creating the inhibitor while already idle cleared idle immediately (a `RESUMED` notification about 5 ms later, in a nested Sway) — so do not rely on either timing; other compositors may require the next activity cycle.
- **Compositor disconnect limitation:** if the compositor disconnects or the layer surface closes after creation, the Wayland inhibition ends silently — the objects are gone, there is no callback/notification API, and the `KeepAwake` value gives no signal that display inhibition was lost. Any logind inhibitors requested alongside it remain held, and dropping the value still releases them without panicking or printing Wayland-backend noise to stderr (verified in ticket 03, including with a nested Sway whose compositor was killed).

`idle` prevents the system from going to sleep on an idle timer, while `sleep` tries to prevent the system from going to sleep explicitly by the user (Whether `sleep` also prevents idle sleep varies by OS). `sleep` is restricted and will only work under certain conditions, most notably, the computer must be on AC power (AKA plugged in, not on battery), and is not allowed on Windows on any computer that has modern standby on (Which is unfortunate as modern standby is also used in laptops not only in handheld mobile devices).

[`SetThreadExecutionState`]: https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-setthreadexecutionstate
[`IOPMAssertionCreateWithName`]: https://developer.apple.com/documentation/iokit/1557134-iopmassertioncreatewithname
[`org.freedesktop.ScreenSaver`]: https://people.freedesktop.org/~hadess/idle-inhibition-spec/re01.html
[systemd Inhibitor Locks]: https://www.freedesktop.org/wiki/Software/systemd/inhibit/

## Notes
Preventing the computer from explicitly sleeping, and/or by closing the lid, is often restricted in various ways by the OS, e.g. Only on AC power, not in any PC running Windows with [Modern Standby](https://learn.microsoft.com/en-us/windows-hardware/design/device-experiences/modern-standby). Also note that Modern Standby ignores/terminates power requests on DC (Battery) power, [PowerSetRequest - Remarks](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-powersetrequest#remarks).

## License
MIT License.
