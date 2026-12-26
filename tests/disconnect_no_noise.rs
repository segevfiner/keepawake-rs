//! Regression test (ticket 03): a Wayland compositor that disconnects
//! during display-inhibitor setup must not make keepawake print raw
//! backend I/O noise (e.g. `Io error: Broken pipe`) to stderr.
//!
//! The Wayland backend used to `eprintln!` connection errors
//! unconditionally when its `log` feature was disabled. Enabling the
//! `log` feature on wayland-client/wayland-backend routes those errors
//! to the `log` facade, which is silent unless the application installs
//! a logger. This test drives the CLI against a fake Wayland socket
//! that accepts and immediately closes, and asserts a clean failure:
//! non-zero exit, command not run, and no "Broken pipe" noise.
//!
//! It cannot reproduce a full live-compositor disconnect in CI (there
//! is no compositor), so the fake-socket close during setup is the
//! closest CI-seam equivalent; the live Sway verification for ticket
//! 03 additionally exercised disconnect while held.

#![cfg(all(target_os = "linux", feature = "bin"))]

use std::io::Read;
use std::os::unix::net::UnixListener;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

fn wait_child(child: &mut Child, timeout: Duration) -> ExitStatus {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => return status,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("keepawake did not exit within {timeout:?}");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn bogus_dbus_env(cmd: &mut Command) -> &mut Command {
    cmd.env(
        "DBUS_SESSION_BUS_ADDRESS",
        "unix:path=/nonexistent-keepawake-test/session-bus",
    )
    .env(
        "DBUS_SYSTEM_BUS_ADDRESS",
        "unix:path=/nonexistent-keepawake-test/system-bus",
    )
}

#[test]
fn compositor_disconnect_during_setup_is_quiet_failure() {
    let dir =
        std::env::temp_dir().join(format!("keepawake-disconnect-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let sock_path = dir.join("fake-wayland");
    let listener = UnixListener::bind(&sock_path).expect("bind fake wayland socket");

    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let _ = stream.read(&mut buf);
            drop(stream);
        }
    });

    let marker = dir.join("command-ran");
    let mut child = Command::new(env!("CARGO_BIN_EXE_keepawake"))
        .args(["-d", "-i"])
        .arg("touch")
        .arg(&marker)
        .env("WAYLAND_DISPLAY", &sock_path)
        // Force both D-Bus fallbacks to fail regardless of the host
        // session (e.g. a GNOME/KDE dev host with a ScreenSaver service
        // would otherwise succeed and run the command).
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            "unix:path=/nonexistent-keepawake-test/session-bus",
        )
        .env(
            "DBUS_SYSTEM_BUS_ADDRESS",
            "unix:path=/nonexistent-keepawake-test/system-bus",
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn keepawake");

    let status = wait_child(&mut child, Duration::from_secs(20));
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    let _ = server.join();

    assert!(
        !status.success(),
        "creation must fail when no display mechanism is usable; stderr: {stderr}"
    );
    assert!(
        !marker.exists(),
        "command must not run when creation fails; stderr: {stderr}"
    );
    // The raw backend noise is a standalone line (`Io error: Broken pipe
    // (os error 32)`); the aggregated error legitimately embeds the same
    // cause text after `Backend error:`, so match whole lines only.
    assert!(
        !stderr.lines().any(|l| l.starts_with("Io error:")),
        "disconnect must not print raw backend I/O noise to stderr; stderr: {stderr}"
    );
    assert!(
        !stderr.contains("panicked"),
        "disconnect must not panic; stderr: {stderr}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// A compositor/socket that accepts the connection but never replies must
/// not wedge setup forever: the 5s setup timeout must fire, Wayland must
/// fall through to the ScreenSaver fallback, and (with a bogus session bus)
/// creation must fail cleanly without running the command.
#[test]
fn unresponsive_compositor_times_out_and_falls_back() {
    let dir = std::env::temp_dir().join(format!(
        "keepawake-unresponsive-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let sock_path = dir.join("fake-wayland");
    let listener = UnixListener::bind(&sock_path).expect("bind fake wayland socket");

    let server = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            // Accept and then say nothing, holding the connection open.
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut buf = [0u8; 4096];
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(30) {
                match stream.read(&mut buf) {
                    Ok(0) => break, // client closed the connection
                    Ok(_) => {}
                    Err(_) => {
                        if start.elapsed() > Duration::from_secs(25) {
                            break;
                        }
                    }
                }
            }
        }
    });

    let marker = dir.join("command-ran");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_keepawake"));
    cmd.args(["-d"])
        .arg("touch")
        .arg(&marker)
        .env("WAYLAND_DISPLAY", &sock_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    bogus_dbus_env(&mut cmd);
    let mut child = cmd.spawn().expect("spawn keepawake");

    let status = wait_child(&mut child, Duration::from_secs(20));
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    let _ = server.join();

    assert!(
        !status.success(),
        "creation must fail when Wayland times out and ScreenSaver is unavailable; stderr: {stderr}"
    );
    assert!(
        !marker.exists(),
        "command must not run when creation fails; stderr: {stderr}"
    );
    assert!(
        !stderr.contains("panicked"),
        "setup timeout must not panic; stderr: {stderr}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
