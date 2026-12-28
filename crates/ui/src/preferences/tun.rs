use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use relm4::gtk::glib;
use relm4::{adw, gtk};

use v2ray_rs_core::models::{
    AppSettings, BackendType, DnsHijackMode, TunStack, validate_domain_pattern,
    validate_exclude_route, validate_ip_cidr, validate_tun_interface_name,
};

use crate::desktop::privileges::{capability_status, grant_confirmed, probe_helper};
use crate::i18n::tr;

use super::{SettingsCallback, SettingsObservers, ToastCallback, subscribe_settings};

type RenderFn = Rc<dyn Fn()>;

pub(crate) const TUN_PAGE_NAME: &str = "tun";

/// Turns the elevation result into the single toast the grant click shows.
/// Only a verified receipt reaches the post-grant probe; a refusal carries no
/// destinations and can never be reported as a granted repair.
async fn grant_toast(
    result: Result<v2ray_rs_process::GrantedTargets, String>,
    helper_needed: bool,
) -> String {
    let targets = match result {
        Ok(targets) => targets,
        Err(err) => return format!("Grant failed: {err}"),
    };
    let verified = tokio::task::spawn_blocking(move || {
        let backend_caps =
            v2ray_rs_process::has_net_admin(&targets.backend).map_err(|err| err.to_string());
        let probe = probe_helper();
        let confirmed = grant_confirmed(Some(&backend_caps), helper_needed, &targets, &probe);
        let (message, _) = capability_status(Some(&backend_caps), helper_needed, &probe);
        (confirmed, message)
    })
    .await
    .unwrap_or_else(|_| (false, "capability verification task aborted".to_string()));
    if verified.0 {
        "TUN privileges granted.".to_string()
    } else {
        format!("Grant did not fully verify: {}", verified.1)
    }
}

pub(super) fn build_tun_page(
    state: &Rc<RefCell<AppSettings>>,
    cb: &SettingsCallback,
    observers: &SettingsObservers,
    toast_cb: &ToastCallback,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title(tr("TUN"))
        .icon_name("network-vpn-symbolic")
        .build();
    page.set_name(Some(TUN_PAGE_NAME));

    let backend = state.borrow().backend.backend_type;
    let is_v2ray = backend == BackendType::V2ray;

    // --- Primary group ------------------------------------------------------
    let primary = adw::PreferencesGroup::builder()
        .title(tr("TUN mode"))
        .description(tr("Route all system traffic through the active proxy"))
        .build();

    let enable_row = adw::SwitchRow::builder()
        .title(tr("Enable TUN"))
        .active(state.borrow().tun.enabled)
        .sensitive(!is_v2ray)
        .build();
    primary.add(&enable_row);

    let backend_note = adw::ActionRow::builder()
        .title("TUN requires sing-box or xray")
        .subtitle("v2ray-core has no native TUN inbound")
        .sensitive(false)
        .visible(is_v2ray)
        .build();
    primary.add(&backend_note);

    let iface_row = adw::EntryRow::builder()
        .title("Interface name")
        .text(&state.borrow().tun.interface_name)
        .show_apply_button(true)
        .build();
    primary.add(&iface_row);

    let address_row = adw::EntryRow::builder()
        .title("IPv4 address (CIDR)")
        .text(&state.borrow().tun.address_v4)
        .show_apply_button(true)
        .build();
    primary.add(&address_row);

    let address_v6_row = adw::EntryRow::builder()
        .title("IPv6 address (CIDR, optional)")
        .text(state.borrow().tun.address_v6.as_deref().unwrap_or(""))
        .show_apply_button(true)
        .sensitive(!is_v2ray)
        .build();
    primary.add(&address_v6_row);

    let mtu_row = adw::SpinRow::builder()
        .title("MTU")
        .adjustment(&gtk::Adjustment::new(
            state.borrow().tun.mtu as f64,
            576.0,
            9000.0,
            1.0,
            0.0,
            0.0,
        ))
        .build();
    primary.add(&mtu_row);

    // Both generators act on this, so it does not belong with the sing-box-only
    // advanced rows: xray gets a udp/53 routing rule plus a `dns` outbound.
    let hijack_row = adw::ComboRow::builder()
        .title("DNS hijack")
        .subtitle(
            "Hijack routes captured DNS to the backend resolver; native and disabled \
             currently behave the same",
        )
        .model(&gtk::StringList::new(&["hijack", "native", "disabled"]))
        .selected(hijack_to_index(state.borrow().tun.dns_hijack))
        .build();
    primary.add(&hijack_row);
    page.add(&primary);

    // --- Advanced -----------------------------------------------------------
    let advanced_group = adw::PreferencesGroup::new();
    let advanced = adw::ExpanderRow::builder()
        .title("Advanced")
        .subtitle("Stack, routing, DNS, and exclusions")
        .build();

    let advanced_note = adw::ActionRow::builder()
        .title("Stack applies to sing-box only")
        .sensitive(false)
        .visible(backend == BackendType::Xray)
        .build();
    advanced.add_row(&advanced_note);

    let stack_row = adw::ComboRow::builder()
        .title("Stack")
        .model(&gtk::StringList::new(&["system", "gvisor", "mixed"]))
        .selected(stack_to_index(state.borrow().tun.stack))
        .build();
    advanced.add_row(&stack_row);

    let strict_row = adw::SwitchRow::builder()
        .title("Strict route")
        .subtitle(
            "Applies to sing-box and xray. With xray, traffic is blocked while the tunnel \
             reconnects, and IPv6 is blocked without an IPv6 tunnel address",
        )
        .active(state.borrow().tun.strict_route)
        .build();
    advanced.add_row(&strict_row);

    advanced_group.add(&advanced);
    page.add(&advanced_group);

    // --- Excluded routes ----------------------------------------------------
    let routes_group = adw::PreferencesGroup::builder()
        .title("Excluded routes")
        .description(EXCLUDED_ROUTES_DESCRIPTION)
        .build();
    let add_row = adw::ActionRow::builder()
        .title("Add excluded route")
        .activatable(true)
        .build();
    add_row.add_prefix(&gtk::Image::from_icon_name("list-add-symbolic"));
    routes_group.add(&add_row);
    page.add(&routes_group);

    let added_rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::new(RefCell::new(Vec::new()));
    let render_slot: Rc<RefCell<Option<RenderFn>>> = Rc::new(RefCell::new(None));
    let render_routes: RenderFn = {
        let routes_group = routes_group.clone();
        let state = state.clone();
        let cb = cb.clone();
        let toast_cb = toast_cb.clone();
        let render_slot = render_slot.clone();
        Rc::new(move || {
            for row in added_rows.borrow().iter() {
                routes_group.remove(row);
            }
            added_rows.borrow_mut().clear();
            let routes = state.borrow().tun.exclude_routes.clone();
            for (index, route) in routes.into_iter().enumerate() {
                let row = adw::ActionRow::builder().title(&route).build();
                let delete = gtk::Button::builder()
                    .icon_name("user-trash-symbolic")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                {
                    let state = state.clone();
                    let cb = cb.clone();
                    let toast_cb = toast_cb.clone();
                    let render_slot = render_slot.clone();
                    delete.connect_clicked(move |_| {
                        if let Err(err) = apply_tun_mutation(&state, &cb, |s| {
                            if index < s.tun.exclude_routes.len() {
                                s.tun.exclude_routes.remove(index);
                            }
                            Ok(())
                        }) {
                            toast_cb(&err);
                        }
                        if let Some(render) = render_slot.borrow().as_ref() {
                            render();
                        }
                    });
                }
                row.add_suffix(&delete);
                routes_group.add(&row);
                added_rows.borrow_mut().push(row);
            }
        })
    };
    *render_slot.borrow_mut() = Some(render_routes.clone());
    render_routes();

    {
        let state = state.clone();
        let cb = cb.clone();
        let render_routes = render_routes.clone();
        let toast_cb = toast_cb.clone();
        add_row.connect_activated(move |_| {
            let state = state.clone();
            let cb = cb.clone();
            let render_routes = render_routes.clone();
            present_add_dialog(
                "Add excluded route",
                "CIDR (e.g. 192.168.0.0/16)",
                &toast_cb,
                move |value| validate_exclude_route(value).map_err(|err| err.to_string()),
                Rc::new(move |value: &str| {
                    apply_tun_mutation(&state, &cb, |s| {
                        s.tun.exclude_routes.push(value.to_string());
                        Ok(())
                    })
                }),
                render_routes,
            );
        });
    }

    // --- Excluded domains ---------------------------------------------------
    let domains_group = adw::PreferencesGroup::builder()
        .title("Excluded domains")
        .description(excluded_domains_description(backend))
        .build();
    let add_domain_row = adw::ActionRow::builder()
        .title("Add excluded domain")
        .activatable(true)
        .build();
    add_domain_row.add_prefix(&gtk::Image::from_icon_name("list-add-symbolic"));
    domains_group.add(&add_domain_row);
    page.add(&domains_group);

    let domains_added_rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::new(RefCell::new(Vec::new()));
    let domains_render_slot: Rc<RefCell<Option<RenderFn>>> = Rc::new(RefCell::new(None));
    let render_domains: RenderFn = {
        let domains_group = domains_group.clone();
        let state = state.clone();
        let cb = cb.clone();
        let toast_cb = toast_cb.clone();
        let added_rows = domains_added_rows.clone();
        let render_slot = domains_render_slot.clone();
        Rc::new(move || {
            for row in added_rows.borrow().iter() {
                domains_group.remove(row);
            }
            added_rows.borrow_mut().clear();
            let domains = state.borrow().tun.exclude_domains.clone();
            for (index, domain) in domains.into_iter().enumerate() {
                let row = adw::ActionRow::builder().title(&domain).build();
                let delete = gtk::Button::builder()
                    .icon_name("user-trash-symbolic")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                {
                    let state = state.clone();
                    let cb = cb.clone();
                    let toast_cb = toast_cb.clone();
                    let render_slot = render_slot.clone();
                    delete.connect_clicked(move |_| {
                        if let Err(err) = apply_tun_mutation(&state, &cb, |s| {
                            if index < s.tun.exclude_domains.len() {
                                s.tun.exclude_domains.remove(index);
                            }
                            Ok(())
                        }) {
                            toast_cb(&err);
                        }
                        if let Some(render) = render_slot.borrow().as_ref() {
                            render();
                        }
                    });
                }
                row.add_suffix(&delete);
                domains_group.add(&row);
                added_rows.borrow_mut().push(row);
            }
        })
    };
    *domains_render_slot.borrow_mut() = Some(render_domains.clone());
    render_domains();

    {
        let state = state.clone();
        let cb = cb.clone();
        let render_domains = render_domains.clone();
        let toast_cb = toast_cb.clone();
        add_domain_row.connect_activated(move |_| {
            let state = state.clone();
            let cb = cb.clone();
            let render_domains = render_domains.clone();
            present_add_dialog(
                "Add excluded domain",
                "Domain suffix (e.g. example.com)",
                &toast_cb,
                |value| validate_domain_pattern(value).map_err(|err| err.to_string()),
                Rc::new(move |value: &str| {
                    apply_tun_mutation(&state, &cb, |s| {
                        s.tun.exclude_domains.push(value.to_string());
                        Ok(())
                    })
                }),
                render_domains,
            );
        });
    }

    // --- Excluded applications ----------------------------------------------
    let apps_group = adw::PreferencesGroup::builder()
        .title("Excluded applications")
        .description("Process names that bypass the tunnel (sing-box only)")
        .build();
    let apps_note = adw::ActionRow::builder()
        .title("xray cannot match TUN traffic by process name")
        .sensitive(false)
        .visible(backend == BackendType::Xray)
        .build();
    apps_group.add(&apps_note);
    let add_app_row = adw::ActionRow::builder()
        .title("Add excluded application")
        .activatable(true)
        .build();
    add_app_row.add_prefix(&gtk::Image::from_icon_name("list-add-symbolic"));
    apps_group.add(&add_app_row);
    page.add(&apps_group);

    let apps_added_rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::new(RefCell::new(Vec::new()));
    let apps_render_slot: Rc<RefCell<Option<RenderFn>>> = Rc::new(RefCell::new(None));
    let render_apps: RenderFn = {
        let apps_group = apps_group.clone();
        let state = state.clone();
        let cb = cb.clone();
        let toast_cb = toast_cb.clone();
        let added_rows = apps_added_rows.clone();
        let render_slot = apps_render_slot.clone();
        Rc::new(move || {
            for row in added_rows.borrow().iter() {
                apps_group.remove(row);
            }
            added_rows.borrow_mut().clear();
            let processes = state.borrow().tun.exclude_processes.clone();
            for (index, process) in processes.into_iter().enumerate() {
                let row = adw::ActionRow::builder().title(&process).build();
                let delete = gtk::Button::builder()
                    .icon_name("user-trash-symbolic")
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .build();
                {
                    let state = state.clone();
                    let cb = cb.clone();
                    let toast_cb = toast_cb.clone();
                    let render_slot = render_slot.clone();
                    delete.connect_clicked(move |_| {
                        if let Err(err) = apply_tun_mutation(&state, &cb, |s| {
                            if index < s.tun.exclude_processes.len() {
                                s.tun.exclude_processes.remove(index);
                            }
                            Ok(())
                        }) {
                            toast_cb(&err);
                        }
                        if let Some(render) = render_slot.borrow().as_ref() {
                            render();
                        }
                    });
                }
                row.add_suffix(&delete);
                apps_group.add(&row);
                added_rows.borrow_mut().push(row);
            }
        })
    };
    *apps_render_slot.borrow_mut() = Some(render_apps.clone());
    render_apps();

    {
        let state = state.clone();
        let cb = cb.clone();
        let render_apps = render_apps.clone();
        let toast_cb = toast_cb.clone();
        add_app_row.connect_activated(move |_| {
            let state = state.clone();
            let cb = cb.clone();
            let render_apps = render_apps.clone();
            present_add_dialog(
                "Add excluded application",
                "Process name (e.g. cloudflared)",
                &toast_cb,
                |value| {
                    if value.is_empty() {
                        return Err("Process name must not be empty".to_string());
                    }
                    if value.contains('/') || value.contains('\\') {
                        return Err("Process name must not contain path separators".to_string());
                    }
                    Ok(())
                },
                Rc::new(move |value: &str| {
                    apply_tun_mutation(&state, &cb, |s| {
                        s.tun.exclude_processes.push(value.to_string());
                        Ok(())
                    })
                }),
                render_apps,
            );
        });
    }

    // --- Run with bypass (xray only) ----------------------------------------
    let run_group = adw::PreferencesGroup::builder()
        .title("Run with bypass")
        .description("Launch a command routed outside the xray TUN")
        .visible(backend == BackendType::Xray)
        .build();

    // Wrapper resolution stats the filesystem, so it waits for the worker:
    // the row starts hidden and the probe result decides its final state.
    let run_note = adw::ActionRow::builder()
        .title("Wrapper not available")
        .subtitle("Checking the v2ray-rs-bypass system user...")
        .visible(false)
        .build();
    run_group.add(&run_note);

    let run_entry = adw::EntryRow::builder()
        .title("Command (e.g. cloudflared tunnel run)")
        .sensitive(false)
        .build();
    let launch_button = gtk::Button::builder()
        .label("Launch")
        .valign(gtk::Align::Center)
        .sensitive(false)
        .css_classes(["suggested-action"])
        .build();
    run_entry.add_suffix(&launch_button);
    run_group.add(&run_entry);
    page.add(&run_group);

    {
        let run_note = run_note.clone();
        let run_entry = run_entry.clone();
        let launch_button = launch_button.clone();
        glib::MainContext::default().spawn_local(async move {
            let probe = tokio::task::spawn_blocking(|| {
                let run_bin = v2ray_rs_process::run_path();
                let wrapper_on_disk = run_bin.is_file()
                    || std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                        .any(|dir| dir.join(&run_bin).is_file());
                let bypass_user_exists = wrapper_on_disk
                    && nix::unistd::User::from_name(v2ray_rs_process::BYPASS_USER)
                        .ok()
                        .flatten()
                        .is_some();
                (wrapper_on_disk, bypass_user_exists)
            })
            .await;

            match probe {
                Ok((_, true)) => {
                    run_note.set_visible(false);
                    run_entry.set_sensitive(true);
                    launch_button.set_sensitive(true);
                }
                Ok((true, false)) => {
                    run_note.set_subtitle(
                        "The v2ray-rs-bypass system user is missing; install the distribution package",
                    );
                    run_note.set_visible(true);
                }
                _ => {
                    run_note.set_subtitle("Install v2ray-rs-run and grant privileges first");
                    run_note.set_visible(true);
                }
            }
        });
    }

    {
        let toast_cb = toast_cb.clone();
        let run_entry = run_entry.clone();
        launch_button.connect_clicked(move |_| {
            let text = run_entry.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            let args = match glib::shell_parse_argv(&text) {
                Ok(args) => args,
                Err(err) => {
                    toast_cb(&format!("Invalid command: {err}"));
                    return;
                }
            };
            if args.is_empty() {
                return;
            }
            // run_path() stats the filesystem; resolve it off the GTK thread.
            let run_bin = tokio::task::spawn_blocking(v2ray_rs_process::run_path);
            let toast_cb = toast_cb.clone();
            glib::MainContext::default().spawn_local(async move {
                let run_bin = match run_bin.await {
                    Ok(run_bin) => run_bin,
                    Err(_) => {
                        toast_cb("Launch failed: task aborted");
                        return;
                    }
                };
                let mut cmd = tokio::process::Command::new(run_bin);
                cmd.args(&args);
                match cmd.spawn() {
                    Ok(mut child) => {
                        let toast_wait = toast_cb.clone();
                        glib::MainContext::default().spawn_local(async move {
                            match child.wait().await {
                                Ok(status) if status.success() => {}
                                Ok(status) => {
                                    toast_wait(&format!("Command exited with {status}"));
                                }
                                Err(err) => toast_wait(&format!("Command failed: {err}")),
                            }
                        });
                        toast_cb("Launched via bypass wrapper.");
                    }
                    Err(err) => toast_cb(&format!("Launch failed: {err}")),
                }
            });
        });
    }

    // --- Capabilities -------------------------------------------------------
    let cap_group = adw::PreferencesGroup::builder().title("Privileges").build();
    let cap_row = adw::ActionRow::builder().title("Capability status").build();
    let grant_button = gtk::Button::builder()
        .label("Grant TUN privileges")
        .valign(gtk::Align::Center)
        .build();
    cap_row.add_suffix(&grant_button);
    cap_group.add(&cap_row);
    page.add(&cap_group);

    let refresh_caps: RenderFn = {
        let state = state.clone();
        // The button's click handler strongly owns this closure, so the widget
        // edges stay weak: a strong capture would cycle through the handler,
        // and through the row that owns the button, and leak the page.
        let cap_row = cap_row.downgrade();
        let grant_button = grant_button.downgrade();
        let generation = Rc::new(Cell::new(0_u64));
        let running = Rc::new(Cell::new(false));
        let pending = Rc::new(Cell::new(false));
        // The resumable spawn: while a probe is in flight, further requests
        // only set `pending`, and the in-flight completion re-spawns once.
        // The slot back-references the closure weakly: a strong one would
        // cycle `spawn` through its own slot and leak the captured widgets.
        let spawn_refresh = Rc::new(RefCell::new(None::<Weak<dyn Fn()>>));
        let spawn_refresh_ref = spawn_refresh.clone();
        let spawn: Rc<dyn Fn()> = Rc::new(move || {
            if running.get() {
                pending.set(true);
                return;
            }
            running.set(true);
            let request = generation.get().wrapping_add(1);
            generation.set(request);
            let generation = generation.clone();
            let running = running.clone();
            let pending = pending.clone();
            let cap_row = cap_row.clone();
            let grant_button = grant_button.clone();
            let state = state.clone();
            let spawn_refresh = spawn_refresh_ref.clone();
            glib::MainContext::default().spawn_local(async move {
                let helper_needed = state.borrow().backend.backend_type == BackendType::Xray;
                let backend_path = state.borrow().backend.binary_path.clone();
                let probed = tokio::task::spawn_blocking(move || {
                    let backend_caps = backend_path.as_ref().map(|path| {
                        v2ray_rs_process::has_net_admin(path).map_err(|err| err.to_string())
                    });
                    let helper = probe_helper();
                    (backend_caps, helper)
                })
                .await
                .ok();
                // An obsolete response: a newer refresh superseded this one.
                if generation.get() != request {
                    return;
                }
                running.set(false);
                if pending.take() {
                    if let Some(spawn) = spawn_refresh
                        .borrow()
                        .as_ref()
                        .and_then(|weak| weak.upgrade())
                    {
                        spawn();
                    }
                    return;
                }
                let (message, grant) = match probed {
                    None => (
                        "Cannot read TUN capability state: probe task aborted".to_string(),
                        false,
                    ),
                    Some((backend_caps, helper)) => {
                        capability_status(backend_caps.as_ref(), helper_needed, &helper)
                    }
                };
                let (Some(cap_row), Some(grant_button)) =
                    (cap_row.upgrade(), grant_button.upgrade())
                else {
                    return;
                };
                cap_row.set_subtitle(&message);
                grant_button.set_visible(grant);
            });
        });
        *spawn_refresh.borrow_mut() = Some(Rc::downgrade(&spawn));
        spawn
    };
    refresh_caps();

    {
        let state = state.clone();
        let refresh = refresh_caps.clone();
        let toast_cb = toast_cb.clone();
        grant_button.connect_clicked(move |btn| {
            let backend_path = state.borrow().backend.binary_path.clone();
            let Some(backend_path) = backend_path else {
                return;
            };
            // The backend chosen at click time owns the whole attempt: a
            // later editor change must not retarget the elevation or the
            // verdict that follows it.
            let helper_needed = state.borrow().backend.backend_type == BackendType::Xray;
            // grant() blocks on the polkit dialog; run it off the GTK thread so
            // the whole app doesn't freeze until the prompt is answered.
            btn.set_sensitive(false);
            let btn = btn.clone();
            let refresh = refresh.clone();
            let toast_cb = toast_cb.clone();
            glib::MainContext::default().spawn_local(async move {
                // Resolving the helpers hits the filesystem, so it runs beside
                // the elevation itself. The elevation's receipt, not a local
                // prediction, names the destinations checked afterwards.
                let prepared = tokio::task::spawn_blocking(move || {
                    let helper = v2ray_rs_process::helper_path();
                    // The anti-DPI helper rides along in the same elevation
                    // when it is installed; grant() skips absent targets
                    // itself.
                    let antidpi = v2ray_rs_process::antidpi_path();
                    (backend_path, helper, antidpi)
                })
                .await;
                let (backend_path, helper, antidpi) = match prepared {
                    Ok(prepared) => prepared,
                    // Fail closed if the capture probe cannot run.
                    Err(_) => {
                        btn.set_sensitive(true);
                        toast_cb("Cannot probe helpers: task aborted");
                        refresh();
                        return;
                    }
                };
                let result = tokio::task::spawn_blocking(move || {
                    v2ray_rs_process::grant(&backend_path, &helper, Some(&antidpi))
                        .map_err(|e| e.to_string())
                })
                .await;
                btn.set_sensitive(true);
                let result = match result {
                    Ok(result) => result,
                    Err(_) => Err("elevation task aborted".to_string()),
                };
                toast_cb(&grant_toast(result, helper_needed).await);
                refresh();
            });
        });
    }

    // --- Handlers -----------------------------------------------------------
    let suppress = Rc::new(Cell::new(false));
    {
        let state = state.clone();
        let cb = cb.clone();
        let toast_cb = toast_cb.clone();
        let warned = Rc::new(Cell::new(false));
        let guard = suppress.clone();
        enable_row.connect_active_notify(move |row| {
            if guard.get() {
                return;
            }
            let enabled = row.is_active();
            if let Err(err) = apply_tun_mutation(&state, &cb, |s| {
                s.tun.enabled = enabled;
                Ok(())
            }) {
                toast_cb(&format!("Failed to save TUN setting: {err}"));
                with_rollback_guard(&guard, || {
                    row.set_active(state.borrow().tun.enabled);
                });
                return;
            }
            if enabled && !warned.replace(true) {
                toast_cb("TUN routes all system traffic through the active proxy.");
            }
        });
    }
    {
        let state = state.clone();
        let cb = cb.clone();
        let toast_cb = toast_cb.clone();
        let guard = suppress.clone();
        iface_row.connect_apply(move |row| {
            if guard.get() {
                return;
            }
            let value = row.text().trim().to_string();
            match validate_tun_interface_name(&value) {
                Ok(()) => {
                    row.remove_css_class("error");
                    if let Err(err) = apply_tun_mutation(&state, &cb, |s| {
                        s.tun.interface_name = value.clone();
                        Ok(())
                    }) {
                        toast_cb(&format!("Failed to save TUN setting: {err}"));
                        with_rollback_guard(&guard, || {
                            row.set_text(&state.borrow().tun.interface_name);
                        });
                    }
                }
                Err(_) => {
                    row.add_css_class("error");
                    with_rollback_guard(&guard, || {
                        row.set_text(&state.borrow().tun.interface_name);
                    });
                }
            }
        });
    }
    {
        let state = state.clone();
        let cb = cb.clone();
        let toast_cb = toast_cb.clone();
        let guard = suppress.clone();
        address_row.connect_apply(move |row| {
            if guard.get() {
                return;
            }
            let value = row.text().trim().to_string();
            match validate_ip_cidr(&value) {
                Ok(()) => {
                    row.remove_css_class("error");
                    if let Err(err) = apply_tun_mutation(&state, &cb, |s| {
                        s.tun.address_v4 = value.clone();
                        Ok(())
                    }) {
                        toast_cb(&format!("Failed to save TUN setting: {err}"));
                        with_rollback_guard(&guard, || {
                            row.set_text(&state.borrow().tun.address_v4);
                        });
                    }
                }
                Err(_) => {
                    row.add_css_class("error");
                    with_rollback_guard(&guard, || {
                        row.set_text(&state.borrow().tun.address_v4);
                    });
                }
            }
        });
    }
    {
        let state = state.clone();
        let cb = cb.clone();
        let toast_cb = toast_cb.clone();
        let guard = suppress.clone();
        address_v6_row.connect_apply(move |row| {
            if guard.get() {
                return;
            }
            let value = row.text().trim().to_string();
            let next_v6 = if value.is_empty() {
                None
            } else if validate_ip_cidr(&value).is_ok() {
                Some(value.clone())
            } else {
                row.add_css_class("error");
                with_rollback_guard(&guard, || {
                    row.set_text(state.borrow().tun.address_v6.as_deref().unwrap_or(""));
                });
                return;
            };
            row.remove_css_class("error");
            if let Err(err) = apply_tun_mutation(&state, &cb, |s| {
                s.tun.address_v6 = next_v6.clone();
                Ok(())
            }) {
                toast_cb(&format!("Failed to save TUN setting: {err}"));
                with_rollback_guard(&guard, || {
                    row.set_text(state.borrow().tun.address_v6.as_deref().unwrap_or(""));
                });
            }
        });
    }
    {
        let state = state.clone();
        let cb = cb.clone();
        let toast_cb = toast_cb.clone();
        let guard = suppress.clone();
        mtu_row.connect_changed(move |row| {
            if guard.get() {
                return;
            }
            let mtu = row.value() as u16;
            if let Err(err) = apply_tun_mutation(&state, &cb, |s| {
                s.tun.mtu = mtu;
                Ok(())
            }) {
                toast_cb(&format!("Failed to save TUN setting: {err}"));
                with_rollback_guard(&guard, || {
                    row.set_value(state.borrow().tun.mtu as f64);
                });
            }
        });
    }
    {
        let state = state.clone();
        let cb = cb.clone();
        let toast_cb = toast_cb.clone();
        let guard = suppress.clone();
        stack_row.connect_selected_notify(move |row| {
            if guard.get() {
                return;
            }
            let stack = index_to_stack(row.selected());
            if let Err(err) = apply_tun_mutation(&state, &cb, |s| {
                s.tun.stack = stack;
                Ok(())
            }) {
                toast_cb(&format!("Failed to save TUN setting: {err}"));
                with_rollback_guard(&guard, || {
                    row.set_selected(stack_to_index(state.borrow().tun.stack));
                });
            }
        });
    }
    {
        let state = state.clone();
        let cb = cb.clone();
        let toast_cb = toast_cb.clone();
        let guard = suppress.clone();
        strict_row.connect_active_notify(move |row| {
            if guard.get() {
                return;
            }
            let active = row.is_active();
            if let Err(err) = apply_tun_mutation(&state, &cb, |s| {
                s.tun.strict_route = active;
                Ok(())
            }) {
                toast_cb(&format!("Failed to save TUN setting: {err}"));
                with_rollback_guard(&guard, || {
                    row.set_active(state.borrow().tun.strict_route);
                });
            }
        });
    }
    {
        let state = state.clone();
        let cb = cb.clone();
        let toast_cb = toast_cb.clone();
        let guard = suppress.clone();
        hijack_row.connect_selected_notify(move |row| {
            if guard.get() {
                return;
            }
            let mode = index_to_hijack(row.selected());
            if let Err(err) = apply_tun_mutation(&state, &cb, |s| {
                s.tun.dns_hijack = mode;
                Ok(())
            }) {
                toast_cb(&format!("Failed to save TUN setting: {err}"));
                with_rollback_guard(&guard, || {
                    row.set_selected(hijack_to_index(state.borrow().tun.dns_hijack));
                });
            }
        });
    }

    // --- Reactive backend / capability gating -------------------------------
    {
        let enable_row = enable_row.clone();
        let iface_row = iface_row.clone();
        let address_row = address_row.clone();
        let address_v6_row = address_v6_row.clone();
        let mtu_row = mtu_row.clone();
        let backend_note = backend_note.clone();
        let advanced_note = advanced_note.clone();
        let apps_note = apps_note.clone();
        let stack_row = stack_row.clone();
        let strict_row = strict_row.clone();
        let hijack_row = hijack_row.clone();
        let routes_group = routes_group.clone();
        let domains_group = domains_group.clone();
        let run_group = run_group.clone();
        let apps_group = apps_group.clone();
        let render_routes = render_routes.clone();
        let render_domains = render_domains.clone();
        let render_apps = render_apps.clone();
        let refresh_caps = refresh_caps.clone();
        let suppress = suppress.clone();
        subscribe_settings(observers, move |settings| {
            let backend = settings.backend.backend_type;
            let singbox_only = backend == BackendType::SingBox;
            suppress.set(true);
            enable_row.set_active(settings.tun.enabled);
            iface_row.remove_css_class("error");
            iface_row.set_text(&settings.tun.interface_name);
            address_row.remove_css_class("error");
            address_row.set_text(&settings.tun.address_v4);
            address_v6_row.remove_css_class("error");
            address_v6_row.set_text(settings.tun.address_v6.as_deref().unwrap_or(""));
            mtu_row.set_value(f64::from(settings.tun.mtu));
            stack_row.set_selected(stack_to_index(settings.tun.stack));
            strict_row.set_active(settings.tun.strict_route);
            hijack_row.set_selected(hijack_to_index(settings.tun.dns_hijack));
            render_routes();
            render_domains();
            render_apps();
            suppress.set(false);
            enable_row.set_sensitive(backend != BackendType::V2ray);
            address_v6_row.set_sensitive(backend != BackendType::V2ray);
            backend_note.set_visible(backend == BackendType::V2ray);
            advanced_note.set_visible(backend == BackendType::Xray);
            run_group.set_visible(backend == BackendType::Xray);
            apps_note.set_visible(backend == BackendType::Xray);
            stack_row.set_sensitive(singbox_only);
            strict_row.set_sensitive(strict_route_applies(backend));
            hijack_row.set_sensitive(backend != BackendType::V2ray);
            routes_group.set_sensitive(backend != BackendType::V2ray);
            domains_group.set_sensitive(backend != BackendType::V2ray);
            domains_group.set_description(Some(excluded_domains_description(backend)));
            apps_group.set_sensitive(singbox_only);
            refresh_caps();
        });
    }
    // Apply the initial backend gating for the advanced rows.
    let singbox_only = backend == BackendType::SingBox;
    stack_row.set_sensitive(singbox_only);
    strict_row.set_sensitive(strict_route_applies(backend));
    hijack_row.set_sensitive(backend != BackendType::V2ray);
    routes_group.set_sensitive(backend != BackendType::V2ray);
    domains_group.set_sensitive(backend != BackendType::V2ray);
    apps_group.set_sensitive(singbox_only);

    page
}

fn strict_route_applies(backend: BackendType) -> bool {
    matches!(backend, BackendType::SingBox | BackendType::Xray)
}

// User-edited exclusions plus the automatic ones merged at config generation.
const EXCLUDED_ROUTES_DESCRIPTION: &str = "CIDRs routed outside the tunnel; the host's own attached networks are excluded \
     automatically; applies on next connect";

// xray has no TUN-level domain bypass: matching flows enter the device and are
// only sent out directly by its routing.
fn excluded_domains_description(backend: BackendType) -> &'static str {
    match backend {
        BackendType::Xray => {
            "Matching traffic still passes through the tunnel and is sent directly by xray; applies on next connect"
        }
        BackendType::SingBox | BackendType::V2ray => {
            "Domain suffixes that bypass the tunnel; applies on next connect"
        }
    }
}

type ApplyMutation = Rc<dyn Fn(&str) -> Result<(), String>>;

/// Small add-item dialog. Validation failures stay inline with the dialog
/// open; a mutation failure (the value itself was accepted but the settings
/// write rejected it) is toasted and the dialog stays open on the bad value.
fn present_add_dialog(
    title: &str,
    entry_title: &str,
    toast_cb: &ToastCallback,
    validate: impl Fn(&str) -> Result<(), String> + 'static,
    apply: ApplyMutation,
    applied: Rc<dyn Fn()>,
) {
    let dialog = adw::Dialog::builder()
        .title(title)
        .width_request(420)
        .build();

    let entry = adw::EntryRow::builder().title(entry_title).build();
    let error_label = gtk::Label::builder()
        .visible(false)
        .wrap(true)
        .xalign(0.0)
        .css_classes(["error"])
        .build();
    let group = adw::PreferencesGroup::new();
    group.add(&entry);

    let cancel = gtk::Button::builder().label("Cancel").build();
    let add = gtk::Button::builder()
        .label("Add")
        .css_classes(["suggested-action"])
        .build();

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(24)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&group);
    content.append(&error_label);
    let buttons = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(12)
        .halign(gtk::Align::End)
        .build();
    buttons.append(&cancel);
    buttons.append(&add);
    content.append(&buttons);
    dialog.set_child(Some(&content));
    dialog.set_default_widget(Some(&add));

    {
        let dialog = dialog.clone();
        cancel.connect_clicked(move |_| {
            dialog.close();
        });
    }
    {
        let dialog = dialog.clone();
        let entry = entry.clone();
        let error_label = error_label.clone();
        let toast_cb = toast_cb.clone();
        // gtk handlers are Fn; every closure here is callable repeatedly.
        add.connect_clicked(move |_| {
            error_label.set_visible(false);
            let value = entry.text().trim().to_string();
            if let Err(err) = validate(&value) {
                error_label.set_text(&err);
                error_label.set_visible(true);
                return;
            }
            if let Err(err) = apply(&value) {
                toast_cb(&format!("Failed to save: {err}"));
                return;
            }
            dialog.close();
            applied();
        });
    }
    dialog.present(crate::active_window().as_ref());
}

/// Restores a widget after a rejected mutation without letting the restore
/// re-enter its own change handler.
fn with_rollback_guard(guard: &Cell<bool>, rollback: impl FnOnce()) {
    if guard.replace(true) {
        return;
    }
    rollback();
    guard.set(false);
}

fn apply_tun_mutation<F>(
    state: &Rc<RefCell<AppSettings>>,
    cb: &SettingsCallback,
    mutate: F,
) -> Result<(), String>
where
    F: FnOnce(&mut AppSettings) -> Result<(), String>,
{
    let mut next = state.borrow().clone();
    mutate(&mut next)?;
    next.tun.validate().map_err(|e| e.to_string())?;
    *state.borrow_mut() = next.clone();
    cb(next);
    Ok(())
}

fn stack_to_index(stack: TunStack) -> u32 {
    match stack {
        TunStack::System => 0,
        TunStack::Gvisor => 1,
        TunStack::Mixed => 2,
    }
}

fn index_to_stack(index: u32) -> TunStack {
    match index {
        1 => TunStack::Gvisor,
        2 => TunStack::Mixed,
        _ => TunStack::System,
    }
}

fn hijack_to_index(mode: DnsHijackMode) -> u32 {
    match mode {
        DnsHijackMode::Hijack => 0,
        DnsHijackMode::Native => 1,
        DnsHijackMode::Disabled => 2,
    }
}

fn index_to_hijack(index: u32) -> DnsHijackMode {
    match index {
        1 => DnsHijackMode::Native,
        2 => DnsHijackMode::Disabled,
        _ => DnsHijackMode::Hijack,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_route_row_sensitive_for_xray() {
        assert!(strict_route_applies(BackendType::Xray));
        assert!(strict_route_applies(BackendType::SingBox));
        assert!(!strict_route_applies(BackendType::V2ray));
    }

    #[test]
    fn excluded_routes_description_names_next_connect() {
        assert!(EXCLUDED_ROUTES_DESCRIPTION.contains("outside the tunnel"));
        assert!(EXCLUDED_ROUTES_DESCRIPTION.ends_with("applies on next connect"));
    }

    #[test]
    fn excluded_domains_description_per_backend() {
        let xray = excluded_domains_description(BackendType::Xray);
        assert!(xray.contains("still passes through the tunnel"));
        assert!(!xray.contains("bypass"));
        assert!(xray.ends_with("applies on next connect"));
        let bypass = "Domain suffixes that bypass the tunnel; applies on next connect";
        assert_eq!(excluded_domains_description(BackendType::SingBox), bypass);
        assert_eq!(excluded_domains_description(BackendType::V2ray), bypass);
    }

    /// The dialog surfaces exactly this error string inline, and
    /// `apply_tun_mutation` must have left the settings untouched.
    #[test]
    fn rejected_exclusion_is_reported_and_not_saved() {
        let state = Rc::new(RefCell::new(AppSettings::default()));
        let notifications = Rc::new(Cell::new(0_u32));
        let cb: SettingsCallback = {
            let notifications = notifications.clone();
            Rc::new(move |_| notifications.set(notifications.get() + 1))
        };

        let err = apply_tun_mutation(&state, &cb, |s| {
            s.tun.exclude_routes.push("0.0.0.0/0".to_string());
            Ok(())
        })
        .expect_err("an all-address exclusion must be rejected");

        assert!(err.contains("0.0.0.0/0"), "{err}");
        assert!(
            state.borrow().tun.exclude_routes.is_empty(),
            "rejected input must not mutate settings"
        );
        assert_eq!(
            notifications.get(),
            0,
            "rejected input must not notify observers"
        );
    }

    #[test]
    fn overflowing_exclusion_is_reported_and_not_saved() {
        let state = Rc::new(RefCell::new(AppSettings::default()));
        for octet in 0..=255u8 {
            state
                .borrow_mut()
                .tun
                .exclude_routes
                .push(format!("10.0.{octet}.0/24"));
        }
        let cb: SettingsCallback = Rc::new(|_| {});

        let err = apply_tun_mutation(&state, &cb, |s| {
            s.tun.exclude_routes.push("10.1.0.0/24".to_string());
            Ok(())
        })
        .expect_err("entry 257 must be rejected");

        assert!(err.contains("at most 256"), "{err}");
        assert_eq!(state.borrow().tun.exclude_routes.len(), 256);
    }

    /// A refused elevation returns no receipt, so the click can only report
    /// failure -- never a partially applied repair.
    #[tokio::test]
    async fn refusal_without_receipt_is_reported_as_failure() {
        let message = grant_toast(Err("polkit authorization denied".into()), true).await;
        assert_eq!(message, "Grant failed: polkit authorization denied");
    }
}
