//! Wayland display inhibition via zwp_idle_inhibit_manager_v1 on a mapped
//! 1x1 zwlr_layer_shell_v1 background surface.
//!
//! The surface is mapped before the inhibitor is created on it:
//! Sway 1.11+ only honours inhibitors on mapped layer surfaces (or
//! visible views), not on bare/unmapped surfaces. This is the
//! preferred display mechanism on Linux; the ScreenSaver D-Bus
//! provider is the fallback, and the two are never both engaged.
//!
//! The connection, event queue, proxies, and inhibitor are owned by a
//! dedicated dispatch thread for the lifetime of WaylandHandle. Dropping
//! the handle signals the thread to stop, destroys the inhibitor first,
//! and waits (bounded) for the thread; if the thread is wedged it is
//! detached so it can clean up whenever it unsticks instead of blocking
//! the drop forever. Failures on a dead connection are swallowed.
//!
//! Setup is poll-based with stop/deadline checks between polls (never a
//! blocking roundtrip), so a compositor that accepts but never replies
//! cannot wedge acquisition past the setup timeout.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_callback::WlCallback;
use wayland_client::protocol::wl_compositor::WlCompositor;
use wayland_client::protocol::wl_output::WlOutput;
use wayland_client::protocol::wl_registry::{Event as RegistryEvent, WlRegistry};
use wayland_client::protocol::wl_shm::WlShm;
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::wp::idle_inhibit::zv1::client::zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1;
use wayland_protocols::wp::idle_inhibit::zv1::client::zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1;
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_shell_v1::{
    Layer, ZwlrLayerShellV1,
};
use wayland_protocols_wlr::layer_shell::v1::client::zwlr_layer_surface_v1::{
    Anchor, Event as LayerEvent, KeyboardInteractivity, ZwlrLayerSurfaceV1,
};

use super::{io_error, wayland_message, Error, Provider};
use crate::Options;

/// Overall bound for inhibitor setup (registry, configure, mapping).
const SETUP_TIMEOUT: Duration = Duration::from_secs(5);
/// How long timeout/drop paths wait for the dispatch thread to finish
/// before detaching it rather than joining unboundedly.
const THREAD_GRACE: Duration = Duration::from_secs(2);

/// Pure presence check: a bare `WAYLAND_DISPLAY` name is not threaded
/// through because `Connection::connect_to_env()` re-reads the environment.
fn display_env_from(value: Option<&std::ffi::OsStr>) -> Result<(), Error> {
    match value {
        Some(value) if !value.is_empty() => Ok(()),
        _ => Err(wayland_message(
            "WAYLAND_DISPLAY not set (or empty); no Wayland display available",
        )),
    }
}

/// Wait (bounded) for the dispatch thread to report completion, then drop
/// its `JoinHandle`. If completion arrived, the thread is at exit and
/// detaching is a no-op in practice; if the grace elapsed, the thread is
/// wedged and is left to clean up whenever it unsticks, instead of
/// blocking the caller forever in `join()`.
fn finish_thread(
    join: Option<std::thread::JoinHandle<()>>,
    done: Option<mpsc::Receiver<()>>,
    grace: Duration,
) {
    if let Some(done) = done {
        let _ = done.recv_timeout(grace);
    }
    drop(join);
}

pub(super) struct WaylandProvider;

impl Provider for WaylandProvider {
    type Handle = WaylandHandle;
    fn acquire(&self, _options: &Options) -> Result<Self::Handle, Error> {
        display_env_from(std::env::var_os("WAYLAND_DISPLAY").as_deref())?;
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), Error>>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let thread_stop = Arc::clone(&stop);
        let join = std::thread::Builder::new()
            .name("keepawake-wayland".to_string())
            .spawn(move || run(thread_stop, ready_tx, done_tx))
            .map_err(|e| wayland_message(format!("failed to spawn dispatch thread: {e}")))?;
        match ready_rx.recv_timeout(SETUP_TIMEOUT) {
            Ok(Ok(())) => Ok(WaylandHandle {
                stop,
                join: Some(join),
                done: Some(done_rx),
            }),
            Ok(Err(err)) => {
                stop.store(true, Ordering::Relaxed);
                finish_thread(Some(join), Some(done_rx), THREAD_GRACE);
                Err(err)
            }
            Err(e) => {
                stop.store(true, Ordering::Relaxed);
                finish_thread(Some(join), Some(done_rx), THREAD_GRACE);
                Err(wayland_message(format!(
                    "timed out waiting for Wayland inhibitor setup: {e}"
                )))
            }
        }
    }
}

pub(super) struct WaylandHandle {
    stop: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
    done: Option<mpsc::Receiver<()>>,
}

impl Drop for WaylandHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        finish_thread(self.join.take(), self.done.take(), THREAD_GRACE);
    }
}

struct ClientState {
    compositor: Option<WlCompositor>,
    shm: Option<WlShm>,
    layer_shell: Option<ZwlrLayerShellV1>,
    idle_manager: Option<ZwpIdleInhibitManagerV1>,
    output: Option<WlOutput>,
    configured: bool,
    closed: bool,
    sync_done: bool,
}

impl Dispatch<WlRegistry, ()> for ClientState {
    fn event(
        state: &mut Self,
        proxy: &WlRegistry,
        event: RegistryEvent,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let RegistryEvent::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_compositor" => {
                    state.compositor = Some(proxy.bind(
                        name,
                        version.min(<WlCompositor as Proxy>::interface().version),
                        qh,
                        (),
                    ))
                }
                "wl_shm" => {
                    state.shm = Some(proxy.bind(
                        name,
                        version.min(<WlShm as Proxy>::interface().version),
                        qh,
                        (),
                    ))
                }
                "wl_output" => {
                    if state.output.is_none() {
                        state.output = Some(proxy.bind(
                            name,
                            version.min(<WlOutput as Proxy>::interface().version),
                            qh,
                            (),
                        ));
                    }
                }
                "zwp_idle_inhibit_manager_v1" => {
                    state.idle_manager = Some(proxy.bind(
                        name,
                        version.min(<ZwpIdleInhibitManagerV1 as Proxy>::interface().version),
                        qh,
                        (),
                    ))
                }
                "zwlr_layer_shell_v1" => {
                    state.layer_shell = Some(proxy.bind(
                        name,
                        version.min(<ZwlrLayerShellV1 as Proxy>::interface().version),
                        qh,
                        (),
                    ))
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<WlCallback, ()> for ClientState {
    fn event(
        state: &mut Self,
        _proxy: &WlCallback,
        _event: <WlCallback as Proxy>::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        state.sync_done = true;
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, ()> for ClientState {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: LayerEvent,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            LayerEvent::Configure { serial, .. } => {
                layer.ack_configure(serial);
                state.configured = true;
            }
            LayerEvent::Closed => state.closed = true,
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(ClientState: ignore WlCompositor);
wayland_client::delegate_noop!(ClientState: ignore WlShm);
wayland_client::delegate_noop!(ClientState: ignore WlOutput);
wayland_client::delegate_noop!(ClientState: ignore ZwpIdleInhibitManagerV1);
wayland_client::delegate_noop!(ClientState: ignore ZwlrLayerShellV1);
wayland_client::delegate_noop!(ClientState: ignore ZwpIdleInhibitorV1);
wayland_client::delegate_noop!(ClientState: ignore WlSurface);
wayland_client::delegate_noop!(ClientState: ignore WlBuffer);
wayland_client::delegate_noop!(ClientState: ignore WlShmPool);

struct Held {
    queue: EventQueue<ClientState>,
    state: ClientState,
    registry: WlRegistry,
    inhibitor: Option<ZwpIdleInhibitorV1>,
    buffer: Option<WlBuffer>,
    pool: Option<WlShmPool>,
    layer: Option<ZwlrLayerSurfaceV1>,
    surface: Option<WlSurface>,
}

fn is_would_block(err: &(dyn std::error::Error + 'static)) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = current {
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            return io.kind() == std::io::ErrorKind::WouldBlock;
        }
        current = e.source();
    }
    false
}

/// Flush pending requests, wait up to `timeout` for compositor readability,
/// and dispatch whatever arrived. A fatal IO/dispatch error is returned;
/// a timeout (nothing readable) is `Ok`.
fn poll_and_dispatch(
    queue: &mut EventQueue<ClientState>,
    state: &mut ClientState,
    timeout: Duration,
) -> Result<(), Error> {
    queue.flush().map_err(|e| wayland_message(format!("{e}")))?;
    let Some(guard) = queue.prepare_read() else {
        queue
            .dispatch_pending(state)
            .map_err(|e| wayland_message(format!("{e}")))?;
        std::thread::sleep(Duration::from_millis(10));
        return Ok(());
    };
    let fd = guard.connection_fd();
    let mut fds = [rustix::event::PollFd::new(
        &fd,
        rustix::event::PollFlags::IN | rustix::event::PollFlags::ERR,
    )];
    let timespec = rustix::event::Timespec {
        tv_sec: timeout.as_secs().try_into().unwrap_or(i64::MAX),
        tv_nsec: timeout.subsec_nanos() as _,
    };
    match rustix::event::poll(&mut fds, Some(&timespec)) {
        Ok(_) => {
            let revents = fds[0].revents();
            if revents.contains(rustix::event::PollFlags::IN)
                || revents.contains(rustix::event::PollFlags::ERR)
                || revents.contains(rustix::event::PollFlags::HUP)
            {
                match guard.read() {
                    Ok(_) => {
                        queue
                            .dispatch_pending(state)
                            .map_err(|e| wayland_message(format!("{e}")))?;
                    }
                    Err(e) if is_would_block(&e) => {
                        queue
                            .dispatch_pending(state)
                            .map_err(|e| wayland_message(format!("{e}")))?;
                    }
                    Err(e) => return Err(wayland_message(format!("{e}"))),
                }
            } else {
                drop(guard);
                queue
                    .dispatch_pending(state)
                    .map_err(|e| wayland_message(format!("{e}")))?;
            }
            Ok(())
        }
        Err(rustix::io::Errno::INTR) => {
            drop(guard);
            Ok(())
        }
        Err(e) => Err(io_error(std::io::Error::from(e))),
    }
}

/// Poll (checking `stop` and `deadline` between polls) until `done` holds.
fn pump_until(
    queue: &mut EventQueue<ClientState>,
    state: &mut ClientState,
    stop: &AtomicBool,
    deadline: Instant,
    what: &str,
    mut done: impl FnMut(&ClientState) -> bool,
) -> Result<(), Error> {
    loop {
        if done(state) {
            return Ok(());
        }
        if stop.load(Ordering::Relaxed) {
            return Err(wayland_message(format!("stopped while {what}")));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(wayland_message(format!("timed out while {what}")));
        }
        poll_and_dispatch(queue, state, remaining.min(Duration::from_millis(100)))?;
    }
}

/// `wl_display.sync` roundtrip equivalent, but poll-based so it honours
/// `stop`/`deadline`: returns once the compositor answers the sync.
fn sync_roundtrip(
    conn: &Connection,
    queue: &mut EventQueue<ClientState>,
    state: &mut ClientState,
    stop: &AtomicBool,
    deadline: Instant,
    what: &str,
) -> Result<(), Error> {
    let qh = queue.handle();
    state.sync_done = false;
    conn.display().sync(&qh, ());
    pump_until(queue, state, stop, deadline, what, |s| s.sync_done)
}

fn setup(stop: &AtomicBool) -> Result<Held, Error> {
    let deadline = Instant::now() + SETUP_TIMEOUT;
    let conn = Connection::connect_to_env().map_err(|e| wayland_message(format!("{e}")))?;
    let mut queue = conn.new_event_queue::<ClientState>();
    let qh = queue.handle();
    let registry = conn.display().get_registry(&qh, ());
    let mut state = ClientState {
        compositor: None,
        shm: None,
        layer_shell: None,
        idle_manager: None,
        output: None,
        configured: false,
        closed: false,
        sync_done: false,
    };
    sync_roundtrip(
        &conn,
        &mut queue,
        &mut state,
        stop,
        deadline,
        "waiting for registry globals",
    )?;
    let mut missing: Vec<&str> = Vec::new();
    if state.compositor.is_none() {
        missing.push("wl_compositor");
    }
    if state.shm.is_none() {
        missing.push("wl_shm");
    }
    if state.layer_shell.is_none() {
        missing.push("zwlr_layer_shell_v1");
    }
    if state.idle_manager.is_none() {
        missing.push("zwp_idle_inhibit_manager_v1");
    }
    if !missing.is_empty() {
        return Err(wayland_message(format!(
            "missing required Wayland global(s): {}",
            missing.join(", ")
        )));
    }
    // Take the four checked proxies into locals now; dispatch must not be
    // relied on to leave the `Option`s untouched afterwards.
    let compositor = state
        .compositor
        .take()
        .ok_or_else(|| wayland_message("wl_compositor disappeared during setup"))?;
    let shm = state
        .shm
        .take()
        .ok_or_else(|| wayland_message("wl_shm disappeared during setup"))?;
    let layer_shell = state
        .layer_shell
        .take()
        .ok_or_else(|| wayland_message("zwlr_layer_shell_v1 disappeared during setup"))?;
    let idle_manager = state
        .idle_manager
        .take()
        .ok_or_else(|| wayland_message("zwp_idle_inhibit_manager_v1 disappeared during setup"))?;
    if stop.load(Ordering::Relaxed) {
        return Err(wayland_message("stopped before creating layer surface"));
    }
    let file = rustix::fs::memfd_create("keepawake-rs", rustix::fs::MemfdFlags::CLOEXEC)
        .map_err(|e| io_error(std::io::Error::from(e)))?;
    rustix::fs::ftruncate(&file, 4).map_err(|e| io_error(std::io::Error::from(e)))?;
    let surface = compositor.create_surface(&qh, ());
    let layer = layer_shell.get_layer_surface(
        &surface,
        state.output.as_ref(),
        Layer::Background,
        "keepawake-rs".to_string(),
        &qh,
        (),
    );
    layer.set_anchor(Anchor::Top | Anchor::Left);
    layer.set_size(1, 1);
    layer.set_exclusive_zone(0);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    surface.commit();
    pump_until(
        &mut queue,
        &mut state,
        stop,
        deadline,
        "waiting for initial layer configure",
        |s| s.configured || s.closed,
    )?;
    if state.closed {
        return Err(wayland_message(
            "layer surface closed before initial configure",
        ));
    }
    let pool = shm.create_pool(std::os::fd::AsFd::as_fd(&file), 4, &qh, ());
    let buffer = pool.create_buffer(
        0,
        1,
        1,
        4,
        wayland_client::protocol::wl_shm::Format::Argb8888,
        &qh,
        (),
    );
    surface.attach(Some(&buffer), 0, 0);
    surface.damage(0, 0, 1, 1);
    surface.commit();
    sync_roundtrip(
        &conn,
        &mut queue,
        &mut state,
        stop,
        deadline,
        "mapping layer surface",
    )?;
    if state.closed {
        return Err(wayland_message(
            "layer surface closed before inhibitor creation",
        ));
    }
    if stop.load(Ordering::Relaxed) {
        return Err(wayland_message("stopped before creating inhibitor"));
    }
    let inhibitor = idle_manager.create_inhibitor(&surface, &qh, ());
    sync_roundtrip(
        &conn,
        &mut queue,
        &mut state,
        stop,
        deadline,
        "creating inhibitor",
    )?;
    Ok(Held {
        queue,
        state,
        registry,
        inhibitor: Some(inhibitor),
        buffer: Some(buffer),
        pool: Some(pool),
        layer: Some(layer),
        surface: Some(surface),
    })
}

fn run(stop: Arc<AtomicBool>, ready: mpsc::Sender<Result<(), Error>>, done: mpsc::Sender<()>) {
    run_inner(&stop, &ready);
    let _ = done.send(());
}

fn run_inner(stop: &Arc<AtomicBool>, ready: &mpsc::Sender<Result<(), Error>>) {
    let mut held = match setup(stop) {
        Ok(held) => held,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        stop.store(true, Ordering::Relaxed);
    }
    while !stop.load(Ordering::Relaxed) && !held.state.closed {
        if poll_and_dispatch(&mut held.queue, &mut held.state, Duration::from_millis(100)).is_err()
        {
            break;
        }
    }
    if let Some(inhibitor) = held.inhibitor.take() {
        inhibitor.destroy();
    }
    let _ = held.queue.flush();
    if let Some(buffer) = held.buffer.take() {
        buffer.destroy();
    }
    if let Some(pool) = held.pool.take() {
        pool.destroy();
    }
    if let Some(layer) = held.layer.take() {
        layer.destroy();
    }
    if let Some(surface) = held.surface.take() {
        surface.destroy();
    }
    drop(held.registry);
    let _ = held.queue.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    #[test]
    fn missing_display_env_is_wayland_error() {
        let err = display_env_from(None).expect_err("absent WAYLAND_DISPLAY must fail");
        assert!(matches!(err, zbus::Error::Failure(_)), "{err:?}");
        assert!(err.to_string().contains("WAYLAND_DISPLAY"), "{err}");
    }
    #[test]
    fn empty_display_env_is_wayland_error() {
        let err = display_env_from(Some(OsStr::new(""))).expect_err("empty must fail");
        assert!(err.to_string().contains("WAYLAND_DISPLAY"), "{err}");
    }
    #[test]
    fn present_display_env_is_used() {
        display_env_from(Some(OsStr::new("wayland-1"))).expect("present");
    }
}
