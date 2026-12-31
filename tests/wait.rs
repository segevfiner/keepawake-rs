#![cfg(all(unix, feature = "bin"))]

use std::{
    process::{Child, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

struct TestProcess(Child);

impl Drop for TestProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn target() -> TestProcess {
    TestProcess(Command::new("sleep").arg("30").spawn().unwrap())
}

fn waiter(pid: u32) -> TestProcess {
    TestProcess(
        Command::new(env!("CARGO_BIN_EXE_keepawake"))
            .arg("-w")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    )
}

fn signal(process: &Child, signal: &str) {
    assert!(Command::new("kill")
        .args(["-s", signal, &process.id().to_string()])
        .status()
        .unwrap()
        .success());
}

fn wait_for_exit(process: &mut Child) -> ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = process.try_wait().unwrap() {
            return status;
        }
        assert!(Instant::now() < deadline, "process did not exit in time");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn wait_exits_when_target_exits() {
    let mut target = target();
    let mut waiter = waiter(target.0.id());
    thread::sleep(Duration::from_millis(300));
    assert!(waiter.0.try_wait().unwrap().is_none());
    target.0.kill().unwrap();
    target.0.wait().unwrap();
    assert!(wait_for_exit(&mut waiter.0).success());
}

#[test]
fn wait_exits_when_target_does_not_exist() {
    let mut waiter = waiter(u32::MAX);
    assert!(wait_for_exit(&mut waiter.0).success());
}

#[test]
fn termination_signals_interrupt_wait_but_ignored_signals_do_not() {
    for termination_signal in ["INT", "TERM"] {
        let mut target = target();
        let mut waiter = waiter(target.0.id());
        thread::sleep(Duration::from_millis(300));
        assert!(waiter.0.try_wait().unwrap().is_none());

        signal(&waiter.0, "CHLD");
        thread::sleep(Duration::from_millis(200));
        assert!(waiter.0.try_wait().unwrap().is_none());

        signal(&waiter.0, termination_signal);
        assert_eq!(wait_for_exit(&mut waiter.0).code(), Some(130));
        assert!(target.0.try_wait().unwrap().is_none());
    }
}
