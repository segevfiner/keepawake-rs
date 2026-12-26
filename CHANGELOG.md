# Changelog
All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## Unreleased
### Added
- Wayland display inhibition on Linux: when a Wayland display is available and the compositor advertises both `zwp_idle_inhibit_manager_v1` and `zwlr_layer_shell_v1`, `-d`/`Builder::display(true)` now prefer a Wayland idle inhibitor on a mapped 1×1 background layer surface. This targets Sway 1.11+ (verified live on Sway 1.12), where it stops `swayidle` timeouts that the previous ScreenSaver-only mechanism could not affect because Sway provides no `org.freedesktop.ScreenSaver` service. On other Wayland sessions without the required protocols the mechanism is not promised.
- `org.freedesktop.ScreenSaver` D-Bus display inhibition remains as the fallback when Wayland is unavailable or fails; the two display mechanisms are never both engaged for one request.

### Changed
- The public Linux system error type is unchanged (`keepawake::SystemError` remains a plain `zbus::Error` alias, as before); Wayland failures and aggregated per-mechanism acquisition failures are rendered into that same type as message-carrying errors naming each failed mechanism and its cause. The crate-level `Error::System` wrapper and the C API's null-on-failure convention are unchanged.
- Combined-flag failure behaviour on Linux: every requested mechanism is now attempted even if an earlier one fails, and creation is all-or-nothing — if any requested mechanism ultimately fails, everything acquired is released, no partially-effective value is returned, the command is not run, and the error identifies each failed mechanism with its cause (display reports both the Wayland and ScreenSaver causes when both were tried).
- Documented, unchanged `-i` semantics: idle inhibition still uses a logind inhibitor lock and only suppresses `swayidle` configurations containing a logind event; timeout-only `swayidle` setups ignore `-i` (use `-d` there). Also documented: the Sway 1.11+ floor, the session-lock and already-idle caveats, and that compositor disconnect ends Wayland inhibition silently with no callback API.

## v0.6.1 - 2026-08-21
### Changed
- Updated deps.

## v0.6.0 - 2025-10-10
### Added
- Prebuilt binaries for more platforms.

### Changed
- Replaced apple-sys by objc2 (Thanks to @brian-contio-ai in [#32](https://github.com/segevfiner/keepawake-rs/pull/32))
- Updated dependencies

## v0.5.1 - 2024-02-11
### Changed
- Updated dependencies.

## v0.5.0 - 2024-02-11
### Added
- An experimental C API buildable using [cargo-c]. See the generated header file for details on the API. See [cargo-c] for futher details on cargo-c usage.

[cargo-c]: https://crates.io/crates/cargo-c

### Changed
- **BREAKING** Switched to `derive_builder` for the builder (The builder is now created using `default()`).
- **BREAKING** Renamed `AwakeHandle` to `KeepAwake`.
- **BREAKING** New custom `Error` type instead of using `anyhow` for the library.
- Made `winresource` to only be included in the `bin` feature.
- Updated dependencies.

## 0.4.5 - 2023-11-08
### Changed
- Migrate to winresource from winres.
- Make manifest conditional on "bin" feature to avoid it propogating to dependents
  (https://github.com/BenjaminRi/winresource/issues/16).
- Make shadow-rs conditional on "bin" feature.

## 0.4.4 - 2023-10-25
### Changed
- Updated dependencies.

## 0.4.3 - 2023-06-09
### Fixed
- Bad drop for idle display assertion in macOS.

## 0.4.2 - 2023-04-12
### Changed
- Updated dependencies.
- Made `shadow-rs` only be included in the `bin` feature.

## 0.4.1 - 2023-02-26
### Changed
- Updated dependencies.

## 0.4.0 - 2022-12-02
### Changed
- The binary of the crate is now behind the feature `bin` so users of the library crate bring in
  less dependencies.

## 0.3.0 - 2022-11-30
### Changed
- Bump required `zbus`, and add `assume_defaults` to avoid a warning. [#8](https://github.com/segevfiner/keepawake-rs/pull/8)
- Use `impl Into<String>` in builder parameters to make usage more ergonomic. [#9](https://github.com/segevfiner/keepawake-rs/pull/9)

## 0.2.0 - 2022-11-12
### Changed
- The library crate now allows setting the reason and application name used on some operating
  systems. [#5](https://github.com/segevfiner/keepawake-rs/pull/5)
- The libray crate now exposes a builder API instead of a struct.

### Fixed
- Fixed drop panic on Linux when failing to connect to dbus `ScreenSaver`.

## 0.1.3 - 2022-10-14
### Added
- shadow-rs long_version.
- Windows version resource & application manifest.

## 0.1.2 - 2022-10-09
### Added
- Prebuilt binaries.

## 0.1.1 - 2022-10-06
### Changed
- Improve CLI parsing in edge cases, and completions.

## 0.1.0 - 2022-10-02
Initial Release
