use super::*;
use crate::logs::{LogsMsg, LogsPage};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use v2ray_rs_core::models::{SubscriptionNode, VlessConfig};
use v2ray_rs_core::profile::AppProfile;

#[path = "trace.rs"]
mod trace;

use trace::{Action, CAPACITY, INTERVAL, NODES, SOURCES, STEPS};

fn fixture() -> Vec<Subscription> {
    (0..SOURCES)
        .map(|source| {
            let mut sub =
                Subscription::new_from_file(format!("Source {}", source % 10), "fixture-only.txt");
            sub.id = Uuid::from_u128(source as u128 + 1);
            sub.nodes = (0..NODES)
                .map(|node| {
                    let id = Uuid::from_u128((SOURCES + source * NODES + node + 1) as u128);
                    SubscriptionNode {
                        id,
                        node: ProxyNode::Vless(VlessConfig {
                            address: "192.0.2.1".into(),
                            port: 443,
                            uuid: id.to_string(),
                            encryption: None,
                            flow: None,
                            transport: Default::default(),
                            tls: None,
                            remark: Some(format!("Node {}", node % 10)),
                        }),
                        enabled: true,
                        last_latency_ms: None,
                        last_real_delay_ms: None,
                    }
                })
                .collect();
            sub
        })
        .collect()
}

fn wait_until(context: &gtk::glib::MainContext, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "GTK event loop exceeded deadline"
        );
        if !context.iteration(false) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn find_widget<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> Option<T> {
    if let Ok(widget) = root.clone().downcast::<T>() {
        return Some(widget);
    }
    let mut child = root.first_child();
    while let Some(widget) = child {
        if let Some(found) = find_widget(&widget) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

#[test]
fn gtk_replay() {
    assert_eq!(
        std::env::var("V2RAY_RS_REQUIRE_DISPLAY").as_deref(),
        Ok("1")
    );
    let variant = std::env::var("V2RAY_RS_GTK_TRIAL").expect("select baseline or keyed");
    assert!(matches!(variant.as_str(), "baseline" | "keyed"));
    crate::gtk_test::run(move || replay(variant == "keyed"));
}

fn replay(keyed: bool) {
    adw::init().unwrap();
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("install the TLS provider before constructing the subscription service");
    let work = tempfile::tempdir().unwrap();
    let paths = AppPaths::for_profile_in(AppProfile::Test, work.path());
    paths.ensure_dirs().unwrap();
    let store = WorkspaceStore::new(paths.clone());
    let sources = fixture();
    store.save_subscriptions(&sources).unwrap();
    let original = std::fs::read(paths.subscriptions_path()).unwrap();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .unwrap();
    let _runtime = runtime.enter();
    let subscriptions = SubscriptionsPage::builder()
        .launch((
            store,
            AppSettings {
                auto_update_subscriptions: false,
                auto_update_geodata: false,
                ..AppSettings::default()
            },
        ))
        .detach();
    let logs = LogsPage::builder().launch(()).detach();
    let pane = gtk::Paned::new(gtk::Orientation::Vertical);
    pane.set_position(420);
    pane.set_start_child(Some(subscriptions.widget()));
    pane.set_end_child(Some(logs.widget()));
    let status = gtk::Label::new(Some("pending"));
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    pane.set_vexpand(true);
    content.append(&pane);
    content.append(&status);
    let window = gtk::Window::builder()
        .title("GTK qualification")
        .default_width(1000)
        .default_height(720)
        .child(&content)
        .build();
    let dialog = gtk::Window::builder()
        .title("Edit source")
        .transient_for(&window)
        .modal(true)
        .build();
    let entry = gtk::Entry::new();
    dialog.set_child(Some(&entry));
    window.present();

    let context = gtk::glib::MainContext::default();
    wait_until(&context, || {
        !subscriptions.model().loading && window.is_mapped()
    });
    assert_eq!(subscriptions.model().node_widgets.len(), SOURCES * NODES);
    let log_view: gtk::TextView = find_widget(logs.widget().upcast_ref()).unwrap();
    let subs_scroll: gtk::ScrolledWindow =
        find_widget(subscriptions.widget().upcast_ref()).unwrap();
    let source = subscriptions.model().sub_expanders[&sources[0].id].clone();
    logs.emit(LogsMsg::SetRunning(true));

    replay_ticks(
        keyed,
        &context,
        &subscriptions,
        &logs,
        &sources,
        Ui {
            log_view,
            subs_scroll,
            source,
            status,
            dialog,
            entry,
        },
    );
    assert_eq!(std::fs::read(paths.subscriptions_path()).unwrap(), original);
    window.close();
}

struct Ui {
    log_view: gtk::TextView,
    subs_scroll: gtk::ScrolledWindow,
    source: adw::ExpanderRow,
    status: gtk::Label,
    dialog: gtk::Window,
    entry: gtk::Entry,
}

fn replay_ticks(
    keyed: bool,
    context: &gtk::glib::MainContext,
    subscriptions: &Controller<SubscriptionsPage>,
    logs: &Controller<LogsPage>,
    sources: &[Subscription],
    ui: Ui,
) {
    let mut expected = vec![vec![None; NODES]; SOURCES];
    let mut expected_log = VecDeque::with_capacity(CAPACITY);
    let mut sample_ns = Vec::with_capacity(STEPS);
    let mut late = 0;
    let mut actions = [0; 5];
    let started = Instant::now();
    for tick in trace::ticks() {
        let due = started + INTERVAL * tick.step as u32;
        while Instant::now() < due {
            if !context.iteration(false) {
                std::thread::sleep(
                    due.saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(1)),
                );
            }
        }
        late += usize::from(due.elapsed() >= INTERVAL);

        let submitted = Instant::now();
        {
            let model = &mut subscriptions.state().get_mut().model;
            let sub = &mut model.subscriptions[tick.source];
            let node = &mut sub.nodes[tick.node];
            node.last_latency_ms = Some(tick.latency_ms);
            if keyed {
                let widgets = &model.node_widgets[&(sub.id, node.id)];
                update_latency_label(&widgets.latency, node.last_latency_ms);
            } else {
                refresh_node_widgets(
                    &model.node_widgets,
                    &model.subscriptions,
                    &model.egress_samples,
                );
            }
        }
        sample_ns.push(submitted.elapsed().as_nanos());
        expected[tick.source][tick.node] = Some(tick.latency_ms);
        for line in &tick.lines {
            if expected_log.len() == CAPACITY {
                expected_log.pop_front();
            }
            expected_log.push_back(line.clone());
        }
        logs.emit(LogsMsg::AppendLines(Vec::from(tick.lines)));

        if let Some(action) = tick.action {
            match action {
                Action::Expand => {
                    let expanded = !ui.source.is_expanded();
                    ui.source.set_expanded(expanded);
                    assert_eq!(ui.source.is_expanded(), expanded);
                    actions[0] += 1;
                }
                Action::Scroll => {
                    let scroll = ui.subs_scroll.vadjustment();
                    let value = if ui.source.is_expanded() {
                        let node = &subscriptions.model().node_widgets
                            [&(sources[0].id, sources[0].nodes[NODES / 2].id)]
                            .row;
                        let target = ui.subs_scroll.child().unwrap();
                        let point = gtk::graphene::Point::new(0.0, 0.0);
                        let y = f64::from(node.compute_point(&target, &point).unwrap().y());
                        assert!(y > 0.0, "source view cannot scroll");
                        y.clamp(scroll.lower(), scroll.upper() - scroll.page_size())
                    } else {
                        0.0
                    };
                    scroll.set_value(value);
                    assert_eq!(scroll.value(), value);
                    actions[1] += 1;
                }
                Action::Edit => {
                    let draft = format!("edit-{}", tick.step);
                    ui.dialog.present();
                    ui.entry.set_text(&draft);
                    ui.source.set_title(&ui.entry.text());
                    assert_eq!(ui.source.title(), draft.as_str());
                    actions[2] += 1;
                }
                Action::Cancel => {
                    ui.dialog.set_visible(false);
                    ui.status.set_label("canceled");
                    assert_eq!(ui.status.label(), "canceled");
                    actions[3] += 1;
                }
                Action::Retry => {
                    ui.status.set_label("pending");
                    assert_eq!(ui.status.label(), "pending");
                    actions[4] += 1;
                }
            }
        }
        for _ in 0..8 {
            if !context.iteration(false) {
                break;
            }
        }
    }
    let elapsed = started.elapsed();

    assert_eq!(sample_ns.len(), STEPS);
    let buffer = ui.log_view.buffer();
    let log = || buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
    let first = expected_log.front().unwrap().clone();
    let last = expected_log.back().unwrap().clone();
    let expected_log = expected_log.into_iter().collect::<Vec<_>>().join("\n");
    wait_until(context, || log().ends_with(&last));
    assert_eq!(log(), expected_log.as_str());
    assert_eq!(buffer.line_count() as usize, CAPACITY);
    let mut latency_sum = 0;
    let model = subscriptions.model();
    for (s, sub) in sources.iter().enumerate() {
        for (n, node) in sub.nodes.iter().enumerate() {
            let label = &model.node_widgets[&(sub.id, node.id)].latency;
            match expected[s][n] {
                Some(ms) => {
                    assert!(label.is_visible());
                    assert_eq!(label.label(), format!("{ms}ms").as_str());
                    latency_sum += ms;
                }
                None => assert!(!label.is_visible()),
            }
        }
    }
    assert_eq!(actions, [STEPS / 125; 5]);

    println!(
        "RESULT ticks={STEPS} probes={STEPS} latency_sum={latency_sum} logs={} first={first} last={last} label={} actions={actions:?} pending={} expanded={}",
        buffer.line_count(),
        ui.source.title(),
        ui.status.label() == "pending",
        ui.source.is_expanded(),
    );
    sample_ns.sort_unstable();
    println!(
        "TIMING keyed={keyed} dispatch_p95_us={} dispatch_total_ms={} elapsed_ms={} late_ticks={late}",
        sample_ns[(STEPS * 95).div_ceil(100) - 1] / 1000,
        sample_ns.iter().sum::<u128>() / 1_000_000,
        elapsed.as_millis(),
    );
    ui.dialog.close();
}
