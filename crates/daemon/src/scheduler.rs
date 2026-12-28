use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use v2ray_rs_core::geodata_service::{
    GeodataRefreshConfig, GeodataRefreshService, backend_available,
};
use v2ray_rs_core::models::{AppSettings, RoutingRuleSet, Subscription};
use v2ray_rs_protocol::{Event, ShutdownReason};
use v2ray_rs_subscription::{SubscriptionService, commit_refreshed_subscription};

use super::Controller;

const SUBSCRIPTION_STARTUP_DELAY: Duration = Duration::from_secs(30);
const SUBSCRIPTION_INTERVAL: Duration = Duration::from_secs(900);

pub(super) fn spawn_background(controller: &Controller) -> tokio::task::JoinHandle<()> {
    let controller = controller.clone();
    let revision = controller.revision.subscribe();
    let subscription_shutdown = controller.shutdown.subscribe();
    let geodata_shutdown = controller.shutdown.subscribe();
    tokio::spawn(async move {
        tokio::join!(
            run_subscription_scheduler(controller.clone(), subscription_shutdown),
            run_geodata_scheduler(controller, revision, geodata_shutdown),
        );
    })
}

async fn wait_for_shutdown(shutdown: &mut watch::Receiver<Option<ShutdownReason>>) {
    if shutdown.borrow_and_update().is_some() {
        return;
    }
    loop {
        if shutdown.changed().await.is_err() {
            return;
        }
        if shutdown.borrow_and_update().is_some() {
            return;
        }
    }
}

async fn run_subscription_scheduler(
    controller: Controller,
    mut shutdown: watch::Receiver<Option<ShutdownReason>>,
) {
    let service = SubscriptionService::new();
    tokio::select! {
        biased;
        _ = wait_for_shutdown(&mut shutdown) => return,
        _ = tokio::time::sleep(SUBSCRIPTION_STARTUP_DELAY) => {}
    }
    let mut ticker = tokio::time::interval(SUBSCRIPTION_INTERVAL);
    loop {
        if shutdown.borrow_and_update().is_some() {
            return;
        }
        tokio::select! {
            biased;
            _ = wait_for_shutdown(&mut shutdown) => return,
            _ = ticker.tick() => {}
        }
        if !run_subscription_cycle(&controller, &service, &mut shutdown).await {
            return;
        }
    }
}

async fn run_subscription_cycle(
    controller: &Controller,
    service: &SubscriptionService,
    shutdown: &mut watch::Receiver<Option<ShutdownReason>>,
) -> bool {
    if shutdown.borrow_and_update().is_some() {
        return false;
    }
    let settings = match controller.store.settings_snapshot() {
        Ok(settings) => settings,
        Err(err) => {
            log::warn!("auto-update settings unavailable: {err}");
            return true;
        }
    };
    if !settings.auto_update_subscriptions {
        return true;
    }
    let subscriptions = match controller.store.subscriptions_snapshot() {
        Ok(subscriptions) => subscriptions,
        Err(err) => {
            log::warn!("auto-update subscriptions unavailable: {err}");
            return true;
        }
    };
    if subscriptions.is_empty() {
        return true;
    }
    let outcomes = tokio::select! {
        biased;
        _ = wait_for_shutdown(shutdown) => return false,
        outcomes = service.refresh_all_overdue(
            (*subscriptions).clone(),
            settings.subscription_update_interval_secs,
        ) => outcomes,
    };
    for (sub_id, result) in outcomes {
        if shutdown.borrow().is_some() {
            return false;
        }
        match result {
            Ok((updated, _)) => {
                let expected_source = updated.source.clone();
                let _guard = tokio::select! {
                    biased;
                    _ = wait_for_shutdown(shutdown) => return false,
                    guard = controller.lock_mutations() => guard,
                };
                if shutdown.borrow().is_some() {
                    return false;
                }
                let outcome =
                    commit_refreshed_subscription(&controller.store, updated, expected_source)
                        .await;
                match outcome {
                    Ok(_) => {
                        let revision = controller.store.revisioned().0;
                        controller.after_commit(revision);
                    }
                    Err(err) => {
                        log::warn!("auto-update subscription {sub_id} commit failed: {err}");
                    }
                }
            }
            Err(err) => {
                log::warn!("auto-update subscription {sub_id} failed: {err}");
            }
        }
    }
    true
}

struct GeodataInputs {
    settings: Arc<AppSettings>,
    rules: Arc<RoutingRuleSet>,
    subscriptions: Arc<Vec<Subscription>>,
}

impl GeodataInputs {
    fn load(controller: &Controller) -> Result<(Self, GeodataRefreshConfig), String> {
        let (_, snapshot) = controller.store.revisioned();
        let settings = snapshot.settings().map_err(|err| err.to_string())?;
        let rules = snapshot.routing_rules().map_err(|err| err.to_string())?;
        let subscriptions = snapshot.subscriptions().map_err(|err| err.to_string())?;
        let config = GeodataRefreshConfig::from_settings(
            &controller.paths,
            &settings,
            &rules,
            &subscriptions,
            backend_available(&settings),
        );
        Ok((
            Self {
                settings,
                rules,
                subscriptions,
            },
            config,
        ))
    }

    fn same_inputs(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.settings, &other.settings)
            && Arc::ptr_eq(&self.rules, &other.rules)
            && Arc::ptr_eq(&self.subscriptions, &other.subscriptions)
    }
}

async fn run_geodata_scheduler(
    controller: Controller,
    mut revision: watch::Receiver<u64>,
    mut shutdown: watch::Receiver<Option<ShutdownReason>>,
) {
    let (toast_tx, mut toast_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut inputs = None;
    let mut service = None;
    match GeodataInputs::load(&controller) {
        Ok((loaded_inputs, config)) => {
            service = Some(GeodataRefreshService::spawn(config, toast_tx.clone()));
            inputs = Some(loaded_inputs);
        }
        Err(err) => log::warn!("geodata auto-update configuration unavailable: {err}"),
    }

    loop {
        if shutdown.borrow_and_update().is_some() {
            break;
        }
        tokio::select! {
            biased;
            _ = wait_for_shutdown(&mut shutdown) => break,
            toast = toast_rx.recv() => {
                if let Some(message) = toast {
                    controller.publish_event(Event::Advisory {
                        message,
                        subscription_id: None,
                    });
                    let _ = controller.publish_geodata_status();
                }
            }
            changed = revision.changed() => {
                if changed.is_err() {
                    break;
                }
                match GeodataInputs::load(&controller) {
                    Ok((loaded_inputs, config)) => {
                        let relevant = inputs
                            .as_ref()
                            .is_none_or(|previous| !previous.same_inputs(&loaded_inputs));
                        if relevant {
                            match service.take() {
                                Some(existing) => {
                                    existing.update(config);
                                    service = Some(existing);
                                }
                                None => {
                                    service = Some(GeodataRefreshService::spawn(
                                        config,
                                        toast_tx.clone(),
                                    ));
                                }
                            }
                            let _ = controller.publish_geodata_status();
                            inputs = Some(loaded_inputs);
                        }
                    }
                    Err(err) => {
                        log::warn!("geodata auto-update configuration unavailable: {err}");
                    }
                }
            }
        }
    }

    drop(toast_tx);
    if let Some(service) = service.take() {
        service.shutdown().await;
    }
    while let Ok(message) = toast_rx.try_recv() {
        controller.publish_event(Event::Advisory {
            message,
            subscription_id: None,
        });
    }
}
