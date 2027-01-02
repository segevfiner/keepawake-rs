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

### Power requests

- `--display` requests that the display stay on.
- `--idle` requests that the system not sleep due to inactivity.
- `--sleep` requests protection against system sleep, including explicit sleep where supported.

Select the flags you need: no power request is made by default, even when running a command. Flags make separate requests, though their effects may overlap depending on the OS. For example, `keepawake --idle COMMAND` keeps the request active until the command exits.

When using `-w`, Ctrl-C or a termination signal stops waiting without terminating the target process.

Sleep requests are subject to OS policy and are not guarantees:

- **Windows:** `--display` does not prevent idle sleep, and `--idle` does not keep the display on. Away mode (`--sleep`) also does not prevent idle sleep; combine it with `--idle` when needed. Away mode is not supported on [Modern Standby] systems. On those systems, `--idle` should prevent idle sleep on AC power, but not explicit sleep or lid-close sleep. On battery, Windows ends its system-required request five minutes after the sleep timeout. This program does not use execution-required requests. See [PowerSetRequest remarks].
- **macOS:** `--sleep` is effective only on AC power. Sleep may still occur in exceptional conditions.
- **Linux:** `--idle` and `--sleep` use systemd-logind inhibitors, which can be overridden. Desktop behavior varies: on GNOME, `--idle` alone may not prevent automatic suspend; `--sleep` can also inhibit suspend. Lid-close behavior depends on configuration; when logind handles the lid, it ignores sleep inhibitors by default.

[Modern Standby]: https://learn.microsoft.com/en-us/windows-hardware/design/device-experiences/modern-standby
[PowerSetRequest remarks]: https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-powersetrequest#remarks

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
|               | Windows                     | macOS                           | Linux                                                       |
| ------------- | --------------------------- | ------------------------------- | ----------------------------------------------------------- |
| API           | [`SetThreadExecutionState`] | [`IOPMAssertionCreateWithName`] | [`org.freedesktop.ScreenSaver`] & [systemd Inhibitor Locks] |
| Debug command | `powercfg /requests`        | `pmset -g assertions`           | `systemd-inhibit --list`, `gnome-session-inhibit --list`    |
| display       | `ES_DISPLAY_REQUIRED`       | `PreventUserIdleDisplaySleep`   | `org.freedesktop.ScreenSaver.Inhibit`                       |
| idle          | `ES_SYSTEM_REQUIRED`        | `PreventUserIdleSystemSleep`    | `org.freedesktop.login1.Manager.Inhibit("idle")`            |
| sleep         | `ES_AWAYMODE_REQUIRED`      | `PreventSystemSleep`            | `org.freedesktop.login1.Manager.Inhibit("sleep")`           |

[`SetThreadExecutionState`]: https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-setthreadexecutionstate
[`IOPMAssertionCreateWithName`]: https://developer.apple.com/documentation/iokit/1557134-iopmassertioncreatewithname
[`org.freedesktop.ScreenSaver`]: https://people.freedesktop.org/~hadess/idle-inhibition-spec/re01.html
[systemd Inhibitor Locks]: https://www.freedesktop.org/wiki/Software/systemd/inhibit/

## License
MIT License.
