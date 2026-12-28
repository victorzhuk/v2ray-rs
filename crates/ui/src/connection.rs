use std::sync::Arc;

use tokio::runtime::Handle;
use v2ray_rs_process::session::{EventSender, SessionEvent, SessionStopError};

use crate::app::AppMsg;
use crate::desktop::runner::ServiceRunner;
use crate::logs::LogsMsg;

pub use v2ray_rs_process::session::{
    HealthTiming, SessionHandle as ConnectionHandle, SessionRequest as ConnectionRequest,
    TunLifecycle, v2ray_tun_warning,
};

pub fn spawn(
    runtime: &Handle,
    runner: &ServiceRunner,
    mut request: ConnectionRequest,
    sender: relm4::Sender<AppMsg>,
    paint: relm4::Sender<LogsMsg>,
) -> Arc<ConnectionHandle> {
    request
        .health_prober
        .get_or_insert_with(|| Arc::new(v2ray_rs_subscription::HttpHealthProber::new()));
    let generation = request.generation;
    let events = runner.session_events(
        runtime,
        generation,
        move || paint.emit(LogsMsg::Paint),
        move |source, event| {
            sender.emit(AppMsg::SessionControl(Box::new(to_app_msg(source, event))))
        },
    );
    let _runtime = runtime.enter();
    let handle = Arc::new(session_spawn(request, events));
    let stop = Arc::downgrade(&handle);
    runner.set_stop_handler(generation, move |reason| {
        stop.upgrade()
            .ok_or(SessionStopError::SessionGone)?
            .stop(reason)
    });
    handle
}

#[cfg(not(test))]
fn session_spawn(request: ConnectionRequest, events: EventSender) -> ConnectionHandle {
    v2ray_rs_process::session::spawn(request, events)
}

#[cfg(test)]
type TestConfigure = Box<
    dyn Fn(v2ray_rs_process::ProcessManager) -> v2ray_rs_process::ProcessManager + Send + 'static,
>;

#[cfg(test)]
thread_local! {
    static TEST_CONFIGURE: std::cell::RefCell<Option<TestConfigure>> =
        const { std::cell::RefCell::new(None) };
}

/// Installs a one-shot manager hook for the next [`spawn`] on this thread.
/// Joined GTK tests use it to pin host probes and a helper stub; production
/// builds contain no hook at all.
#[cfg(test)]
pub(crate) fn inject_test_configure(configure: TestConfigure) {
    TEST_CONFIGURE.with(|slot| *slot.borrow_mut() = Some(configure));
}

#[cfg(test)]
fn session_spawn(request: ConnectionRequest, events: EventSender) -> ConnectionHandle {
    match TEST_CONFIGURE.with(|slot| slot.borrow_mut().take()) {
        Some(configure) => {
            v2ray_rs_process::session::spawn_configured(request, events, configure, |_| {
                Ok(Vec::new())
            })
        }
        None => v2ray_rs_process::session::spawn(request, events),
    }
}

fn to_app_msg(source: u64, event: SessionEvent) -> AppMsg {
    match event {
        SessionEvent::State(generation, state, connection) => {
            AppMsg::ProcessStateConnection(generation, state, connection)
        }
        SessionEvent::Toast(text) => AppMsg::SessionToast(source, text),
        SessionEvent::Health(generation, health) => AppMsg::ConnectionHealth(generation, health),
        SessionEvent::DnsHealth(generation, failing) => AppMsg::DnsHealth(generation, failing),
        SessionEvent::TunGrantRequired(generation) => AppMsg::TunGrantRequired(generation),
        SessionEvent::CleanupPending(generation, message) => {
            AppMsg::CleanupPending(generation, message)
        }
        SessionEvent::CleanupRecoveryRequired(generation, message) => {
            AppMsg::CleanupRecoveryRequired(generation, message)
        }
        SessionEvent::EngineDegraded { generation, detail } => {
            AppMsg::EngineDegraded(generation, detail)
        }
        SessionEvent::NodePins(generation, pins) => AppMsg::NodePins(generation, pins),
        SessionEvent::OfferSubscriptionRefresh {
            subscription_id,
            message,
        } => AppMsg::OfferSubscriptionRefresh {
            generation: source,
            subscription_id,
            message,
        },
    }
}
