mod cli;
mod controller;
mod import;
mod logging;
mod paths;
mod peer_auth;
mod readiness;
mod recovery;
mod rpc;
mod server;
mod signals;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use v2ray_rs_core::instance::{InstanceError, InstanceLock};
use v2ray_rs_core::persistence::AppPaths;
use v2ray_rs_core::workspace::WorkspaceStore;
use v2ray_rs_process::StopReason;
use v2ray_rs_protocol::ProcessState;

use crate::cli::{Args, Command};
use crate::controller::Controller;
use crate::peer_auth::{PeerAuthorizer, SystemAuthorizer, UserAuthorizer};

const SESSION_STOP_TIMEOUT: Duration = Duration::from_secs(15);

fn main() {
    let args = Args::parse();
    let code = match run(args) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("v2ray-rsd: {err}");
            1
        }
    };
    std::process::exit(code);
}

fn run(args: Args) -> Result<i32, String> {
    if let Some(Command::ImportUserData { .. }) = &args.command {
        return import::run(&args);
    }

    let resolved = paths::resolve(&args)?;
    let paths = resolved.paths;
    let socket = resolved.listener_socket;

    // The daemon is still single-threaded here, so setting the environment
    // variable before the Tokio runtime starts is sound.
    let antidpi_state = recovery::antidpi_journal(&paths);
    unsafe {
        std::env::set_var("V2RAYRS_ANTIDPI_STATE", &antidpi_state);
    }

    let _lock = InstanceLock::acquire_daemon(&paths).map_err(|err| match err {
        InstanceError::LockHeld { .. } => {
            format!("another instance holds {}", paths.runtime_dir().display())
        }
        other => format!("acquire instance lock: {other}"),
    })?;

    import::startup_gate(&paths)?;

    paths
        .ensure_dirs()
        .map_err(|err| format!("create workspace directories: {err}"))?;
    paths::verify_prepared_workspace(&paths, args.system, &socket)?;

    logging::init(&paths, args.log_level.as_deref())?;
    if let Err(err) = rustls::crypto::ring::default_provider().install_default() {
        log::debug!("rustls crypto provider already installed or unavailable: {err:?}");
    }

    let store = Arc::new(WorkspaceStore::new(paths.clone()));
    let warm = store
        .warm()
        .map_err(|err| format!("warm workspace: {err}"))?;
    if let Err(err) = warm.settings {
        return Err(format!("load settings: {err}"));
    }
    if let Err(err) = warm.subscriptions {
        return Err(format!("load subscriptions: {err}"));
    }
    if let Err(err) = warm.manual_nodes {
        return Err(format!("load manual nodes: {err}"));
    }
    if let Err(err) = warm.routing_rules {
        return Err(format!("load routing rules: {err}"));
    }
    if let Err(err) = warm.presets {
        return Err(format!("load presets: {err}"));
    }
    if let Err(err) = warm.latency {
        return Err(format!("load latency: {err}"));
    }

    let pid_file = args
        .pid_file
        .clone()
        .unwrap_or_else(|| paths.runtime_dir().join("v2ray-rsd.pid"));

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|err| format!("build tokio runtime: {err}"))?;
    runtime.block_on(async move { run_daemon(args, paths, socket, store, pid_file).await })
}

async fn run_daemon(
    args: Args,
    paths: AppPaths,
    socket: PathBuf,
    store: Arc<WorkspaceStore>,
    pid_file: PathBuf,
) -> Result<i32, String> {
    let system = args.system;
    let recovery_state = recovery::startup(&paths).await;
    log::info!("startup recovery state: {recovery_state:?}");

    let controller = Controller::new(paths.clone(), Arc::clone(&store), recovery_state);
    let auth: Arc<dyn PeerAuthorizer> = if system {
        let service_uid = unsafe { libc::geteuid() };
        let authorizer =
            tokio::task::spawn_blocking(move || SystemAuthorizer::for_service(service_uid))
                .await
                .map_err(|err| format!("resolve system peer group: {err}"))?;
        Arc::new(authorizer)
    } else {
        Arc::new(UserAuthorizer::current())
    };

    let listener = server::bind(&socket, auth.as_ref(), system).await?;

    let signal_handlers = signals::register()?;
    let signal_controller = controller.clone();
    tokio::spawn(async move {
        let reason = signal_handlers.wait().await;
        signal_controller.request_shutdown(reason);
    });

    let mut pid_file = readiness::write_pid_file(&pid_file, std::process::id())?;
    if let Err(err) = readiness::notify_ready() {
        pid_file.remove();
        return Err(err);
    }
    log::info!(
        "v2ray-rsd listening on {} (profile {})",
        socket.display(),
        paths.profile().qualifier()
    );

    let background = controller.spawn_background();

    server::serve(listener, controller.clone(), auth).await;

    let reason = controller.wait_for_shutdown().await;
    log::info!("shutting down: {reason:?}");
    if let Err(err) = readiness::notify_stopping() {
        log::warn!("{err}");
    }
    let session_result = stop_active_session(&controller).await;
    let background_result = background
        .await
        .map_err(|err| format!("background tasks join failed: {err}"));
    let barrier_result = flush_workspace(&store).await;
    let cleanup_result = recovery::shutdown_clean(&paths);
    pid_file.remove();

    let mut failures = Vec::new();
    if let Err(err) = session_result {
        failures.push(err);
    }
    if let Err(err) = background_result {
        failures.push(err);
    }
    if let Err(err) = barrier_result {
        failures.push(err);
    }
    if let Err(err) = cleanup_result {
        failures.push(err);
    }
    if failures.is_empty() {
        return Ok(0);
    }
    for detail in &failures {
        log::error!("{detail}");
        eprintln!("v2ray-rsd: {detail}");
    }
    Ok(1)
}

async fn flush_workspace(store: &WorkspaceStore) -> Result<(), String> {
    match store.enqueue_barrier().await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(format!("flush workspace writes: {err}")),
        Err(_) => Err("workspace writer stopped before shutdown".to_string()),
    }
}

async fn stop_active_session(controller: &Controller) -> Result<(), String> {
    let generation = {
        let mut slot = controller.session.lock().await;
        let active = slot.handle.is_some()
            || !matches!(
                slot.status.state,
                ProcessState::Stopped | ProcessState::Error { .. }
            );
        if !active {
            return Ok(());
        }
        let generation = slot.generation;
        if slot.status.generation == generation
            && let ProcessState::Error { message } = &slot.status.state
        {
            return Err(format!(
                "session generation {generation} teardown failed: {message}"
            ));
        }
        let handle = slot
            .handle
            .as_ref()
            .ok_or_else(|| format!("active session generation {generation} has no handle"))?;
        handle
            .stop(StopReason::AppQuit)
            .map_err(|err| format!("stop session generation {generation}: {err:?}"))?;
        slot.stop_requested = true;
        if slot.status.generation == generation {
            slot.status.state = ProcessState::Stopping;
        }
        generation
    };
    controller.notify_session_changed();

    let mut updates = controller.session_updates.subscribe();
    let deadline = tokio::time::Instant::now() + SESSION_STOP_TIMEOUT;
    loop {
        {
            let slot = controller.session.lock().await;
            if slot.generation != generation {
                return Err(format!(
                    "session generation changed from {generation} to {} while stopping",
                    slot.generation
                ));
            }
            if slot.status.generation == generation {
                match &slot.status.state {
                    ProcessState::Stopped => return Ok(()),
                    ProcessState::Error { message } => {
                        return Err(format!(
                            "session generation {generation} teardown failed: {message}"
                        ));
                    }
                    _ => {}
                }
            }
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(format!(
                "session generation {generation} did not stop within {}s",
                SESSION_STOP_TIMEOUT.as_secs()
            ));
        }
        match tokio::time::timeout(remaining, updates.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => {
                return Err(format!(
                    "session generation {generation} update channel closed while stopping"
                ));
            }
            Err(_) => {
                return Err(format!(
                    "session generation {generation} did not stop within {}s",
                    SESSION_STOP_TIMEOUT.as_secs()
                ));
            }
        }
    }
}
