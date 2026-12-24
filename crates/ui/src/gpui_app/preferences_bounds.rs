use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Mutex;

use gpui_kit::base::Root;
use gpui_kit::test::{ElementSnapshot, TestQueryExt, TestWindowExt};
use gpui_kit::{
    App, AppContext as _, ElementId, Entity, Pixels, Role, Size, TestAppContext, Window,
    WindowHandle, point, px, size,
};
use tempfile::TempDir;
use uuid::Uuid;
use v2ray_rs_core::backend::DetectedBackend;
use v2ray_rs_core::config::effective_dns::effective_dns;
use v2ray_rs_core::models::{
    AutoResolveStrategy, BackendType, DnsConfig, DnsProtocol, DnsRule, DnsRuleMatch,
    DnsServerConfig, HostOverride, Language, RoutingRule, RoutingRuleSet, RuleAction, RuleMatch,
    ThemePreference, builtin_dns_presets, builtin_presets,
};
use v2ray_rs_core::persistence::{AppPaths, load_settings, save_settings};
use v2ray_rs_core::profile::AppProfile;

use super::fixture::{build_fixture_state, fixture_callbacks};
use super::preferences::{KEY_SCROLL_END, KEY_SCROLL_HOME, key_scroll_delta, reveal_delta};
use super::shell::{
    DnsEditKey, DnsEditKind, DnsEditTarget, PreferencesSection, ShellState, ShellView,
};
use super::theme;
use super::workflows::DnsDetourChoice;

const LONG_XRAY_BANNER: &str =
    "Xray 26.11.9 (Xray, Penetrates Everything.) cc94037-dirty (go1.27.5-X:nodwarf5 linux/amd64)";
const LONG_CUSTOM_BINARY_PATH: &str =
    "/home/operator/.local/share/v2ray-rs/backends/xray-26.11.9-linux-amd64/bin/xray";

// Locale selection and gettext bindings are process-global, so keep both
// language passes in one test and serialize locale-sensitive tests.
static LOCALE_TEST_LOCK: Mutex<()> = Mutex::new(());

fn lock_locale() -> std::sync::MutexGuard<'static, ()> {
    LOCALE_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

struct BoundsCheck {
    buttons: usize,
    measured: Vec<String>,
    violations: Vec<String>,
    summary_text: Vec<String>,
}

fn fixture_state(section: PreferencesSection) -> ShellState {
    let mut state = build_fixture_state();
    state.open_preferences(section);
    state.desktop.settings.appearance.theme_mode = ThemePreference::Light;
    state.detected_backends = vec![
        DetectedBackend {
            backend_type: BackendType::Xray,
            binary_path: PathBuf::from(LONG_CUSTOM_BINARY_PATH),
            version: Some(LONG_XRAY_BANNER.to_string()),
            version_error: None,
        },
        DetectedBackend {
            backend_type: BackendType::SingBox,
            binary_path: PathBuf::from("/usr/local/bin/sing-box"),
            version: Some("sing-box 1.14.9".to_string()),
            version_error: None,
        },
    ];
    state.desktop.settings.backend.binary_path = Some(PathBuf::from(LONG_CUSTOM_BINARY_PATH));
    state
}

fn dns_bounds_fixture(backend: BackendType) -> ShellState {
    let mut state = fixture_state(PreferencesSection::Dns);
    let settings = &mut state.desktop.settings;
    settings.backend.backend_type = backend;
    settings.dns.enabled = true;
    settings.dns.use_custom_rules = true;
    settings.dns.servers = vec![DnsServerConfig {
        tag: "scoped".to_string(),
        protocol: DnsProtocol::Doh,
        address: "https://dns.example.com/dns-query".to_string(),
        port: None,
        detour: None,
    }];
    settings.dns.rules = (0..20)
        .map(|index| DnsRule {
            match_condition: DnsRuleMatch::DomainSuffix {
                suffix: format!("example{index}.com"),
            },
            server_tag: "scoped".to_string(),
        })
        .collect();
    settings.dns.fakeip.enabled = true;
    settings.dns.fakeip.inet4_range = "198.18.0.0/15".to_string();
    settings.dns.fakeip.inet6_range = "fd00:0000:0000:0000:0000:0000:0000:0000/18".to_string();
    state
}

fn assert_dns_scope_fixture(state: &ShellState) {
    let rules: Vec<_> = state.routing_rules.enabled_rules().cloned().collect();
    let effective = effective_dns(
        state.desktop.settings.backend.backend_type,
        &state.desktop.settings,
        &rules,
        &[],
    );
    assert!(
        effective
            .entries()
            .iter()
            .any(|entry| { entry.scope().to_string().matches("example").count() == 20 }),
        "fixture must put twenty domain suffixes into one Effective DNS scope"
    );
}

fn is_control(role: Role) -> bool {
    matches!(
        role,
        Role::Button | Role::TextInput | Role::Switch | Role::CheckBox
    )
}

fn identity(element: &ElementSnapshot) -> String {
    match element.label() {
        Some(label) => format!("{label:?} path={:?}", element.path()),
        None => format!("path={:?}", element.path()),
    }
}

fn bounds_text(element: &ElementSnapshot) -> String {
    let bounds = element.bounds();
    format!(
        "x={:.1} y={:.1} w={:.1} h={:.1}",
        bounds.origin.x.as_f32(),
        bounds.origin.y.as_f32(),
        bounds.size.width.as_f32(),
        bounds.size.height.as_f32()
    )
}

fn inspect_controls(window: &Window, viewport: Size<Pixels>) -> BoundsCheck {
    let mut check = BoundsCheck {
        buttons: 0,
        measured: Vec::new(),
        violations: Vec::new(),
        summary_text: Vec::new(),
    };
    for element in window.elements() {
        let Some(role) = element.role() else {
            continue;
        };
        if !is_control(role) {
            continue;
        }
        if role == Role::Button {
            check.buttons += 1;
        }
        let bounds = element.bounds();
        let right = bounds.origin.x + bounds.size.width;
        let identity = identity(&element);
        let formatted = bounds_text(&element);
        check.measured.push(format!("({identity}, {formatted})"));
        if bounds.size.width <= px(0.0) {
            check.violations.push(format!(
                "{identity} role={role:?} bounds={formatted} has non-positive width"
            ));
        }
        if bounds.origin.x < px(0.0) || right > viewport.width {
            check.violations.push(format!(
                "{identity} role={role:?} bounds={formatted} right={:.1} viewport_width={:.1}",
                right.as_f32(),
                viewport.width.as_f32()
            ));
        }
    }
    assert!(
        check.buttons >= 5,
        "expected at least 5 Button controls, observed {}; measured: [{}]",
        check.buttons,
        check.measured.join(", ")
    );
    check
}

fn measure_effective_summary_text(
    window: &Window,
    viewport: Size<Pixels>,
) -> (Vec<String>, Vec<String>) {
    let mut found: Vec<(String, f32, f32, f32, f32)> = Vec::new();
    for element in window.elements() {
        let Some(label) = element.label() else {
            continue;
        };
        if label == "Effective DNS Summary" || label.starts_with("Resolved for ") {
            let bounds = element.bounds();
            found.push((
                label.to_string(),
                bounds.origin.x.as_f32(),
                bounds.origin.y.as_f32(),
                bounds.size.width.as_f32(),
                bounds.size.height.as_f32(),
            ));
        }
    }
    for text in gpui_kit::base::test_support::texts(window) {
        let label = text.text();
        if label == "Effective DNS Summary"
            || label.starts_with("Resolved for ")
            || label.starts_with("• ")
        {
            let bounds = text.bounds();
            found.push((
                label.to_string(),
                bounds.origin.x.as_f32(),
                bounds.origin.y.as_f32(),
                bounds.size.width.as_f32(),
                bounds.size.height.as_f32(),
            ));
        }
    }
    let mut measured = Vec::new();
    let mut violations = Vec::new();
    for (label, x, y, width, height) in found {
        let right = x + width;
        let formatted = format!("x={x:.1} y={y:.1} w={width:.1} h={height:.1}");
        measured.push(format!("({label:?}, {formatted})"));
        if width <= 0.0 {
            violations.push(format!(
                "Effective DNS summary text {label:?} bounds={formatted} has non-positive width"
            ));
        }
        if x < 0.0 || right > viewport.width.as_f32() {
            violations.push(format!(
                "Effective DNS summary text {label:?} bounds={formatted} right={right:.1} viewport_width={:.1}",
                viewport.width.as_f32()
            ));
        }
    }
    (measured, violations)
}

fn with_section_window<R>(
    cx: &mut TestAppContext,
    state: ShellState,
    viewport: Size<Pixels>,
    inspect: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
    let handle: WindowHandle<Root> = cx.open_window(viewport, move |window, cx| {
        let view = cx.new(|cx| {
            theme::apply_theme_preference(&state.desktop.settings.appearance, Some(window), cx);
            ShellView::new(state, fixture_callbacks(), window, cx)
        });
        Root::new(view, window, cx)
    });
    let result = cx
        .update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            inspect(window, cx)
        })
        .expect("render preferences window");
    cx.update_window(handle.into(), |_, window, _| window.remove_window())
        .expect("remove preferences window");
    result
}

fn render_check(cx: &mut TestAppContext, state: ShellState, viewport: Size<Pixels>) -> BoundsCheck {
    with_section_window(cx, state, viewport, |window, _cx| {
        inspect_controls(window, viewport)
    })
}

fn assert_all_sections(cx: &mut TestAppContext, locale: &str, viewports: &[Size<Pixels>]) {
    for section in PreferencesSection::ALL {
        for &viewport in viewports {
            let state = fixture_state(section);
            let check = render_check(cx, state, viewport);
            assert!(
                check.violations.is_empty(),
                "{locale} PreferencesSection::{section:?} at {}x{} overflowed: {}",
                viewport.width.as_f32(),
                viewport.height.as_f32(),
                check.violations.join("; ")
            );
        }
    }
}

#[gpui_kit::test]
fn preferences_controls_stay_within_viewport_in_english_and_russian(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    cx.update(gpui_kit::init);
    cx.update(theme::load_builtin_themes);
    let viewports = [size(px(640.0), px(480.0)), size(px(1280.0), px(800.0))];

    crate::i18n::init(Language::English);
    assert_all_sections(cx, "English", &viewports);

    crate::i18n::init(Language::Russian);
    assert_all_sections(cx, "Russian", &viewports);
}

fn assert_control_inside_viewport(label: &str, element: &ElementSnapshot, viewport: Size<Pixels>) {
    let bounds = element.bounds();
    let formatted = bounds_text(element);
    let right = bounds.origin.x + bounds.size.width;
    assert!(
        bounds.size.width > px(0.0),
        "{label} bounds={formatted} must have positive width"
    );
    assert!(
        bounds.origin.x >= px(0.0) && right <= viewport.width,
        "{label} bounds={formatted} right={:.1} viewport_width={:.1} must stay inside the viewport",
        right.as_f32(),
        viewport.width.as_f32()
    );
}

#[gpui_kit::test]
fn dns_scope_and_fakeip_fit_viewport_and_report_measured_bounds(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    cx.update(gpui_kit::init);
    cx.update(theme::load_builtin_themes);
    crate::i18n::init(Language::English);
    let viewport = size(px(640.0), px(480.0));

    let scope_state = dns_bounds_fixture(BackendType::Xray);
    assert_dns_scope_fixture(&scope_state);
    let scope_check = with_section_window(cx, scope_state, viewport, |window, _cx| {
        let mut check = inspect_controls(window, viewport);
        let (summary_text, summary_violations) = measure_effective_summary_text(window, viewport);
        check.summary_text = summary_text;
        check.violations.extend(summary_violations);
        check
    });
    assert!(
        !scope_check.summary_text.is_empty(),
        "Effective DNS summary was not observable in the Xray snapshot; missing labels or text \
         nodes for \"Effective DNS Summary\" and \"Resolved for xray (... entries)\"; measured \
         controls:\n{}",
        scope_check.measured.join("\n")
    );
    if !scope_check.violations.is_empty() {
        panic!(
            "Xray DNS PreferencesSection at 640x480 overflowed: {}\nmeasured controls:\n{}\nmeasured summary text:\n{}",
            scope_check.violations.join("; "),
            scope_check.measured.join("\n"),
            scope_check.summary_text.join("\n")
        );
    }

    let mut fakeip_state = dns_bounds_fixture(BackendType::SingBox);
    fakeip_state.dns_advanced_open = true;
    let fakeip_check = with_section_window(cx, fakeip_state, viewport, |window, _cx| {
        let check = inspect_controls(window, viewport);
        let switch = window
            .try_find("pref-dns-fakeip")
            .expect("sing-box DNS bounds fixture must render the FakeIP switch");
        assert_control_inside_viewport("FakeIP switch", &switch, viewport);
        for placeholder in ["198.18.0.0/15", "fc00::/18"] {
            let input = text_input_by_placeholder(window, placeholder);
            assert_control_inside_viewport(
                &format!("FakeIP range input {placeholder:?}"),
                &input,
                viewport,
            );
        }
        check
    });
    assert!(
        fakeip_check.violations.is_empty(),
        "Sing-box DNS PreferencesSection at 640x480 overflowed: {}\nmeasured controls:\n{}",
        fakeip_check.violations.join("; "),
        fakeip_check.measured.join("\n")
    );
}

struct DnsScene {
    view: Entity<ShellView>,
    saves: Rc<Cell<usize>>,
}

impl DnsScene {
    fn dns(&self, cx: &App) -> DnsConfig {
        self.view.read(cx).state.desktop.settings.dns.clone()
    }

    fn error(&self, cx: &App) -> Option<String> {
        self.view.read(cx).state.preferences_error.clone()
    }

    fn edit(&self, cx: &App) -> Option<DnsEditTarget> {
        self.view.read(cx).state.dns_edit.clone()
    }

    fn detour(&self, cx: &App) -> DnsDetourChoice {
        self.view.read(cx).state.add_dns_detour
    }

    fn revision(&self, cx: &App) -> u64 {
        self.view.read(cx).state.dns_revision
    }

    fn provider_picker_open(&self, cx: &App) -> bool {
        self.view.read(cx).state.dns_provider_picker_open
    }

    fn pending_provider(&self, cx: &App) -> Option<usize> {
        self.view.read(cx).state.dns_pending_provider
    }

    fn saves(&self) -> usize {
        self.saves.get()
    }
}

fn init_dns_scene_test(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(theme::load_builtin_themes);
    crate::i18n::init(Language::English);
}

fn dns_server_state(
    backend: BackendType,
    servers: Vec<DnsServerConfig>,
    rules: Vec<DnsRule>,
) -> ShellState {
    let mut state = fixture_state(PreferencesSection::Dns);
    state.desktop.settings.backend.backend_type = backend;
    state.desktop.settings.dns.enabled = true;
    state.desktop.settings.dns.use_custom_rules = true;
    state.desktop.settings.dns.servers = servers;
    state.desktop.settings.dns.rules = rules;
    state
}

fn dns_server(
    tag: &str,
    protocol: DnsProtocol,
    address: &str,
    port: Option<u16>,
    detour: Option<&str>,
) -> DnsServerConfig {
    DnsServerConfig {
        tag: tag.to_string(),
        protocol,
        address: address.to_string(),
        port,
        detour: detour.map(str::to_string),
    }
}

fn dns_rule(suffix: &str, server_tag: &str) -> DnsRule {
    DnsRule {
        match_condition: DnsRuleMatch::DomainSuffix {
            suffix: suffix.to_string(),
        },
        server_tag: server_tag.to_string(),
    }
}

fn with_dns_scene(
    cx: &mut TestAppContext,
    state: ShellState,
    run: impl FnOnce(&mut Window, &DnsScene, &mut App),
) {
    let view_slot = Rc::new(RefCell::new(None));
    let saves = Rc::new(Cell::new(0));
    let mut callbacks = fixture_callbacks();
    let callback_saves = saves.clone();
    callbacks.on_save_settings = Box::new(move |state, settings, seq| {
        callback_saves.set(callback_saves.get() + 1);
        state.on_settings_saved(seq, Ok(std::sync::Arc::new(settings)));
    });
    let slot = view_slot.clone();
    let handle: WindowHandle<Root> =
        cx.open_window(size(px(1440.0), px(4000.0)), move |window, cx| {
            let view = cx.new(|cx| {
                theme::apply_theme_preference(&state.desktop.settings.appearance, Some(window), cx);
                ShellView::new(state, callbacks, window, cx)
            });
            *slot.borrow_mut() = Some(view.clone());
            Root::new(view, window, cx)
        });
    let view = view_slot
        .borrow_mut()
        .take()
        .expect("preferences view was created");
    let scene = DnsScene { view, saves };
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        run(window, &scene, cx);
    })
    .expect("update preferences window");
    cx.update_window(handle.into(), |_, window, _| window.remove_window())
        .expect("remove preferences window");
}

fn click_control(window: &mut Window, id: impl Into<ElementId>, cx: &mut App) {
    window.click(id, cx);
    window.render_frame(cx);
}

fn open_dns_advanced(window: &mut Window, cx: &mut App) {
    click_control(window, "pref-dns-advanced", cx);
}

fn text_input_by_placeholder(window: &Window, placeholder: &str) -> ElementSnapshot {
    let inputs = window.find_all_by_role(Role::TextInput);
    let mut matches: Vec<_> = inputs
        .iter()
        .filter(|input| input.placeholder() == Some(placeholder))
        .cloned()
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "expected one text input with placeholder {placeholder:?}; found {:?}",
        inputs
            .iter()
            .map(|input| (input.placeholder(), input.value(), input.label()))
            .collect::<Vec<_>>()
    );
    matches.pop().expect("single matching input")
}

fn type_into_input(window: &mut Window, placeholder: &str, text: &str, cx: &mut App) {
    window.render_frame(cx);
    let input = text_input_by_placeholder(window, placeholder);
    let scope = input
        .path()
        .get(input.path().len().saturating_sub(3))
        .expect("input has a stable scope id")
        .clone();
    window.within(scope).click("input-state", cx);
    window.press("ctrl-a", cx);
    if text.is_empty() {
        window.press("backspace", cx);
    } else {
        window.input(text, cx);
    }
    window.render_frame(cx);
}

#[gpui_kit::test]
fn dns_server_tag_rename_updates_dependent_rules(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![
            dns_server("alpha", DnsProtocol::Doh, "dns.example.com", None, None),
            dns_server("beta", DnsProtocol::Udp, "9.9.9.9", None, None),
        ],
        vec![
            dns_rule("alpha.example", "alpha"),
            dns_rule("alpha2.example", "alpha"),
            dns_rule("beta.example", "beta"),
        ],
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-server-edit", 0usize), cx);
        type_into_input(window, "custom-dns", "gamma", cx);
        click_control(window, "dns-submit-server", cx);

        let dns = scene.dns(cx);
        let tags: Vec<_> = dns.servers.iter().map(|s| s.tag.as_str()).collect();
        assert_eq!(tags, vec!["gamma", "beta"]);
        let rule_tags: Vec<_> = dns.rules.iter().map(|r| r.server_tag.as_str()).collect();
        assert_eq!(rule_tags, vec!["gamma", "gamma", "beta"]);
        assert_eq!(scene.saves(), 1);
        assert_eq!(scene.revision(cx), 1);
        assert!(scene.edit(cx).is_none());
    });
}

#[gpui_kit::test]
fn dns_server_duplicate_tag_is_rejected_and_editor_stays_open(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![
            dns_server("alpha", DnsProtocol::Doh, "dns.example.com", None, None),
            dns_server("beta", DnsProtocol::Udp, "9.9.9.9", None, None),
        ],
        vec![
            dns_rule("alpha.example", "alpha"),
            dns_rule("beta.example", "beta"),
        ],
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        let before = scene.dns(cx);
        click_control(window, ("dns-server-edit", 0usize), cx);
        type_into_input(window, "custom-dns", "beta", cx);
        click_control(window, "dns-submit-server", cx);

        assert_eq!(scene.dns(cx), before);
        let error = scene.error(cx).expect("duplicate tag sets an error");
        assert!(error.contains("already exists"), "{error}");
        let edit = scene.edit(cx).expect("editor stays open");
        assert_eq!(edit.kind, DnsEditKind::Server);
        assert_eq!(edit.key, DnsEditKey::Tag("alpha".to_string()));
        assert_eq!(scene.saves(), 0);
        assert!(window.try_find("dns-cancel-server").is_some());
    });
}

#[gpui_kit::test]
fn dns_server_referenced_delete_confirms_then_removes_dependents(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![
            dns_server("alpha", DnsProtocol::Doh, "dns.example.com", None, None),
            dns_server("beta", DnsProtocol::Udp, "9.9.9.9", None, None),
        ],
        vec![
            dns_rule("alpha.example", "alpha"),
            dns_rule("alpha2.example", "alpha"),
            dns_rule("beta.example", "beta"),
        ],
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        let before_delete = scene.dns(cx);
        click_control(window, ("dns-server-del", 0usize), cx);
        assert!(
            window
                .try_find(("dns-server-delete-confirm", 0usize))
                .is_some()
        );
        assert!(
            window
                .try_find(("dns-server-delete-cancel", 0usize))
                .is_some()
        );
        assert_eq!(scene.dns(cx), before_delete);
        assert_eq!(scene.saves(), 0);

        click_control(window, ("dns-server-delete-confirm", 0usize), cx);
        let dns = scene.dns(cx);
        assert_eq!(dns.servers.len(), 1);
        assert_eq!(dns.servers[0].tag, "beta");
        let rule_tags: Vec<_> = dns.rules.iter().map(|r| r.server_tag.as_str()).collect();
        assert_eq!(rule_tags, vec!["beta"]);
        assert_eq!(scene.saves(), 1);
        assert_eq!(scene.revision(cx), 1);

        let before_cancel = scene.dns(cx);
        click_control(window, ("dns-server-del", 0usize), cx);
        assert!(
            window
                .try_find(("dns-server-delete-confirm", 0usize))
                .is_some()
        );
        assert_eq!(scene.dns(cx), before_cancel);
        click_control(window, ("dns-server-delete-cancel", 0usize), cx);
        assert!(
            window
                .try_find(("dns-server-delete-confirm", 0usize))
                .is_none()
        );
        assert!(
            window
                .try_find(("dns-server-delete-cancel", 0usize))
                .is_none()
        );
        assert_eq!(scene.dns(cx), before_cancel);
        assert_eq!(scene.saves(), 1);
    });
}

#[gpui_kit::test]
fn dns_server_protocol_change_keeps_unset_port_and_shows_default_placeholder(
    cx: &mut TestAppContext,
) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "doh",
            DnsProtocol::Doh,
            "dns.example.com",
            None,
            None,
        )],
        Vec::new(),
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-server-edit", 0usize), cx);
        let doh_port = text_input_by_placeholder(window, "443");
        assert_eq!(doh_port.placeholder(), Some("443"));
        assert!(matches!(doh_port.value(), None | Some("")));

        click_control(window, ("dns-proto", 0usize), cx);
        let udp_port = text_input_by_placeholder(window, "53");
        assert_eq!(udp_port.placeholder(), Some("53"));
        assert!(matches!(udp_port.value(), None | Some("")));

        click_control(window, "dns-submit-server", cx);
        let dns = scene.dns(cx);
        assert_eq!(dns.servers[0].protocol, DnsProtocol::Udp);
        assert_eq!(dns.servers[0].port, None);
        assert_eq!(dns.servers[0].address, "dns.example.com");
        assert_eq!(scene.saves(), 1);
    });
}

#[gpui_kit::test]
fn dns_server_explicit_port_survives_protocol_change(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "doh",
            DnsProtocol::Doh,
            "dns.example.com",
            None,
            None,
        )],
        Vec::new(),
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-server-edit", 0usize), cx);
        type_into_input(window, "443", "8443", cx);
        click_control(window, ("dns-proto", 0usize), cx);
        let port = text_input_by_placeholder(window, "53");
        assert_eq!(port.placeholder(), Some("53"));
        assert_eq!(port.value(), Some("8443"));

        click_control(window, "dns-submit-server", cx);
        let dns = scene.dns(cx);
        assert_eq!(dns.servers[0].protocol, DnsProtocol::Udp);
        assert_eq!(dns.servers[0].port, Some(8443));
        assert_eq!(scene.saves(), 1);
    });

    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "doh",
            DnsProtocol::Doh,
            "dns.example.com",
            None,
            None,
        )],
        Vec::new(),
    );
    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-server-edit", 0usize), cx);
        type_into_input(window, "443", "443", cx);
        click_control(window, ("dns-proto", 0usize), cx);
        let port = text_input_by_placeholder(window, "53");
        assert_eq!(port.placeholder(), Some("53"));
        assert_eq!(port.value(), Some("443"));

        click_control(window, "dns-submit-server", cx);
        let dns = scene.dns(cx);
        assert_eq!(dns.servers[0].protocol, DnsProtocol::Udp);
        assert_eq!(dns.servers[0].port, Some(443));
        assert_eq!(scene.saves(), 1);
    });
}

#[gpui_kit::test]
fn dns_server_detour_defaults_for_singbox_and_preserves_xray_proxy(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let singbox_state = dns_server_state(
        BackendType::SingBox,
        vec![dns_server(
            "singbox-dns",
            DnsProtocol::Doh,
            "dns.example.com",
            None,
            None,
        )],
        Vec::new(),
    );
    with_dns_scene(cx, singbox_state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-server-edit", 0usize), cx);
        assert_eq!(scene.detour(cx), DnsDetourChoice::Direct);
        assert_eq!(window.find(("dns-detour", 1usize)).label(), Some("Direct"));

        click_control(window, "dns-submit-server", cx);
        let dns = scene.dns(cx);
        assert_eq!(dns.servers[0].detour.as_deref(), Some("direct"));
        assert_eq!(scene.saves(), 1);
    });

    let xray_state = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "xray-dns",
            DnsProtocol::Doh,
            "dns.example.com",
            None,
            Some("proxy"),
        )],
        Vec::new(),
    );
    with_dns_scene(cx, xray_state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-server-edit", 0usize), cx);
        assert_eq!(scene.detour(cx), DnsDetourChoice::Proxy);
        click_control(window, "dns-submit-server", cx);
        let dns = scene.dns(cx);
        assert_eq!(dns.servers[0].detour.as_deref(), Some("proxy"));
        assert_eq!(scene.saves(), 1);
    });
}

#[gpui_kit::test]
fn dns_server_rejected_save_keeps_editor_and_settings(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "alpha",
            DnsProtocol::Doh,
            "dns.example.com",
            None,
            None,
        )],
        vec![dns_rule("alpha.example", "alpha")],
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-server-edit", 0usize), cx);
        type_into_input(window, "443", "70000", cx);
        let before_save = scene.dns(cx);
        click_control(window, "dns-submit-server", cx);

        assert_eq!(scene.dns(cx), before_save);
        let error = scene.error(cx).expect("invalid port sets an error");
        assert!(error.contains("port"), "{error}");
        let edit = scene.edit(cx).expect("editor stays open");
        assert_eq!(edit.kind, DnsEditKind::Server);
        assert_eq!(edit.key, DnsEditKey::Tag("alpha".to_string()));
        assert_eq!(scene.saves(), 0);
        assert!(window.try_find("dns-cancel-server").is_some());
        let port = text_input_by_placeholder(window, "443");
        assert_eq!(port.value(), Some("70000"));
    });
}

fn host_override(domain: &str, ip: &str) -> HostOverride {
    HostOverride {
        domain: domain.to_string(),
        ip: ip.to_string(),
    }
}

fn snapshot_has_text(window: &Window, needle: &str) -> bool {
    window
        .elements()
        .iter()
        .any(|element| element.label() == Some(needle) || element.value() == Some(needle))
        || gpui_kit::base::test_support::texts(window)
            .iter()
            .any(|text| text.text() == needle)
}

fn has_text_input_with_placeholder(window: &Window, placeholder: &str) -> bool {
    window
        .find_all_by_role(Role::TextInput)
        .iter()
        .any(|input| input.placeholder() == Some(placeholder))
}

fn observed_text_labels(window: &Window) -> BTreeSet<String> {
    window
        .elements()
        .into_iter()
        .filter_map(|element| match element.role() {
            Some(Role::Label) => element
                .value()
                .or_else(|| element.label())
                .map(str::to_owned),
            _ => element.label().map(str::to_owned),
        })
        .collect()
}

#[gpui_kit::test]
fn dns_flow_exact_host_delete_removes_only_matching_pair(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let mut state = dns_server_state(
        BackendType::Xray,
        vec![dns_server("alpha", DnsProtocol::Udp, "9.9.9.9", None, None)],
        Vec::new(),
    );
    state.desktop.settings.dns.hosts = vec![
        host_override("a.example", "1.1.1.1"),
        host_override("a.example", "2.2.2.2"),
    ];

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-host-del", 0usize), cx);
        let dns = scene.dns(cx);
        assert_eq!(dns.hosts, vec![host_override("a.example", "2.2.2.2")]);
        assert_eq!(scene.saves(), 1);
    });
}

#[gpui_kit::test]
fn dns_flow_duplicate_host_add_is_rejected(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let mut state = dns_server_state(
        BackendType::Xray,
        vec![dns_server("alpha", DnsProtocol::Udp, "9.9.9.9", None, None)],
        Vec::new(),
    );
    state.desktop.settings.dns.hosts = vec![host_override("a.example", "1.1.1.1")];

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        let before = scene.dns(cx);
        type_into_input(window, "example.local", "a.example", cx);
        type_into_input(window, "127.0.0.1", "1.1.1.1", cx);
        click_control(window, "dns-add-host", cx);

        assert_eq!(scene.dns(cx), before);
        let error = scene.error(cx).expect("duplicate host sets an error");
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(scene.saves(), 0);
    });
}

#[gpui_kit::test]
fn dns_flow_host_edit_sibling_pair_collision_is_rejected(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let mut state = dns_server_state(
        BackendType::Xray,
        vec![dns_server("alpha", DnsProtocol::Udp, "9.9.9.9", None, None)],
        Vec::new(),
    );
    state.desktop.settings.dns.hosts = vec![
        host_override("a.example", "2.2.2.2"),
        host_override("b.example", "3.3.3.3"),
    ];

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        let before = scene.dns(cx);
        click_control(window, ("dns-host-edit", 1usize), cx);
        assert_eq!(
            text_input_by_placeholder(window, "example.local").value(),
            Some("b.example")
        );
        assert_eq!(
            text_input_by_placeholder(window, "127.0.0.1").value(),
            Some("3.3.3.3")
        );
        type_into_input(window, "example.local", "a.example", cx);
        type_into_input(window, "127.0.0.1", "2.2.2.2", cx);
        click_control(window, "dns-add-host", cx);

        assert_eq!(scene.dns(cx), before);
        assert_eq!(
            scene.dns(cx).hosts,
            vec![
                host_override("a.example", "2.2.2.2"),
                host_override("b.example", "3.3.3.3"),
            ]
        );
        let error = scene.error(cx).expect("colliding host edit sets an error");
        assert!(error.contains("already exists"), "{error}");
        assert_eq!(scene.saves(), 0);
    });
}

#[gpui_kit::test]
fn dns_flow_stale_rule_draft_after_delete_is_rejected(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![
            dns_server("remote", DnsProtocol::Doh, "1.1.1.1", None, None),
            dns_server("domestic", DnsProtocol::Udp, "223.5.5.5", None, None),
        ],
        vec![
            dns_rule("one.example", "remote"),
            dns_rule("two.example", "domestic"),
        ],
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-rule-edit", 1usize), cx);
        click_control(window, ("dns-rule-del", 0usize), cx);
        let after_delete = scene.dns(cx);
        assert_eq!(after_delete.rules.len(), 1);
        assert_eq!(after_delete.rules[0].server_tag, "domestic");
        assert_eq!(scene.saves(), 1);
        assert_eq!(scene.revision(cx), 1);

        type_into_input(window, "geosite category or domain", "stale.example", cx);
        click_control(window, "dns-add-rule", cx);

        let dns = scene.dns(cx);
        assert_eq!(dns, after_delete);
        assert!(!dns.rules.iter().any(|rule| {
            rule.match_condition
                == DnsRuleMatch::DomainSuffix {
                    suffix: "stale.example".to_string(),
                }
        }));
        let error = scene.error(cx).expect("stale draft sets an error");
        assert!(error.contains("stale"), "{error}");
        assert_eq!(scene.saves(), 1);
    });
}

#[gpui_kit::test]
fn dns_flow_provider_cancel_and_apply(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server("alpha", DnsProtocol::Udp, "9.9.9.9", None, None)],
        Vec::new(),
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        let before = scene.dns(cx);
        click_control(window, "pref-dns-providers", cx);
        assert!(scene.provider_picker_open(cx));
        click_control(window, ("pref-dns-provider", 2usize), cx);
        assert_eq!(scene.pending_provider(cx), Some(2));
        assert_eq!(scene.dns(cx), before);
        assert_eq!(scene.saves(), 0);

        click_control(window, "pref-dns-provider-cancel", cx);
        assert_eq!(scene.pending_provider(cx), None);
        assert!(scene.provider_picker_open(cx));
        assert_eq!(scene.dns(cx), before);
        assert_eq!(scene.saves(), 0);

        click_control(window, "pref-dns-providers", cx);
        assert!(!scene.provider_picker_open(cx));
        click_control(window, "pref-dns-providers", cx);
        assert!(scene.provider_picker_open(cx));
        click_control(window, ("pref-dns-provider", 2usize), cx);
        assert_eq!(scene.pending_provider(cx), Some(2));
        click_control(window, "pref-dns-provider-apply", cx);

        let mut expected = before.clone();
        expected.apply_dns_preset(&builtin_dns_presets()[2]);
        assert_eq!(scene.dns(cx), expected);
        assert_eq!(scene.dns(cx).servers, builtin_dns_presets()[2].servers);
        assert_eq!(scene.saves(), 1);
        assert_eq!(scene.pending_provider(cx), None);
        assert!(!scene.provider_picker_open(cx));
    });
}

#[gpui_kit::test]
fn dns_flow_fakeip_visibility_follows_backend(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let xray = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "remote",
            DnsProtocol::Doh,
            "1.1.1.1",
            None,
            Some("proxy"),
        )],
        Vec::new(),
    );
    with_dns_scene(cx, xray, |window, _scene, cx| {
        open_dns_advanced(window, cx);
        assert!(
            !snapshot_has_text(window, "Enable FakeIP"),
            "xray must not expose Enable FakeIP"
        );
        assert!(window.try_find("pref-dns-fakeip").is_none());
        assert!(
            !snapshot_has_text(window, "FakeIP IPv4 / IPv6 Ranges"),
            "xray must not expose FakeIP ranges"
        );
        assert!(!has_text_input_with_placeholder(window, "198.18.0.0/15"));
        assert!(!has_text_input_with_placeholder(window, "fc00::/18"));
    });

    let singbox = dns_server_state(
        BackendType::SingBox,
        vec![dns_server(
            "remote",
            DnsProtocol::Doh,
            "1.1.1.1",
            None,
            Some("proxy"),
        )],
        Vec::new(),
    );
    with_dns_scene(cx, singbox, |window, _scene, cx| {
        open_dns_advanced(window, cx);
        assert!(snapshot_has_text(window, "Enable FakeIP"));
        assert!(window.try_find("pref-dns-fakeip").is_some());
        assert!(snapshot_has_text(window, "FakeIP IPv4 / IPv6 Ranges"));
        assert!(has_text_input_with_placeholder(window, "198.18.0.0/15"));
        assert!(has_text_input_with_placeholder(window, "fc00::/18"));
    });
}

#[gpui_kit::test]
fn dns_flow_effective_dns_refreshes_after_routing_rule_added(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let mut state = dns_server_state(
        BackendType::Xray,
        vec![
            dns_server("remote", DnsProtocol::Doh, "1.1.1.1", None, Some("proxy")),
            dns_server(
                "domestic",
                DnsProtocol::Udp,
                "223.5.5.5",
                None,
                Some("direct"),
            ),
        ],
        Vec::new(),
    );
    state.desktop.settings.dns.use_custom_rules = false;

    with_dns_scene(cx, state, |window, _scene, cx| {
        let before = observed_text_labels(window);
        assert!(
            before.contains("Resolved for xray (2 entries)"),
            "{before:?}"
        );

        click_control(
            window,
            ("pref-nav", PreferencesSection::Routing as usize),
            cx,
        );
        click_control(window, ("rule-action-kind", 1usize), cx);
        type_into_input(
            window,
            "example.com / cn / 10.0.0.0/8",
            "direct.example",
            cx,
        );
        click_control(window, "routing-add-rule", cx);
        click_control(window, ("rule-action-kind", 0usize), cx);
        type_into_input(window, "example.com / cn / 10.0.0.0/8", "proxy.example", cx);
        click_control(window, "routing-add-rule", cx);

        click_control(window, ("pref-nav", PreferencesSection::Dns as usize), cx);
        let after = observed_text_labels(window);
        assert_ne!(
            before, after,
            "DNS page labels must change after routing edit"
        );
        assert!(after.contains("Resolved for xray (3 entries)"), "{after:?}");
        assert!(!after.contains("Resolved for xray (2 entries)"));
    });
}

#[gpui_kit::test]
fn dns_flow_each_matcher_type_adds_rule(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server("alpha", DnsProtocol::Udp, "9.9.9.9", None, None)],
        Vec::new(),
    );
    let cases = [
        (
            0usize,
            "example.com",
            DnsRuleMatch::DomainSuffix {
                suffix: "example.com".to_string(),
            },
        ),
        (
            1usize,
            "example",
            DnsRuleMatch::DomainKeyword {
                keyword: "example".to_string(),
            },
        ),
        (
            2usize,
            "exact.example.com",
            DnsRuleMatch::DomainFull {
                domain: "exact.example.com".to_string(),
            },
        ),
        (
            3usize,
            "google",
            DnsRuleMatch::GeoSite {
                category: "google".to_string(),
            },
        ),
    ];

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        for (idx, value, _) in &cases {
            click_control(window, ("dns-rule-kind", *idx), cx);
            type_into_input(window, "geosite category or domain", value, cx);
            click_control(window, "dns-rule-server-dropdown", cx);
            click_control(window, ("dns-rule-server", 0usize), cx);
            click_control(window, "dns-add-rule", cx);
        }

        let dns = scene.dns(cx);
        assert_eq!(scene.saves(), 4);
        assert!(scene.error(cx).is_none());
        assert_eq!(dns.rules.len(), 4);
        let observed: Vec<_> = dns
            .rules
            .iter()
            .map(|rule| (rule.match_condition.clone(), rule.server_tag.as_str()))
            .collect();
        let expected: Vec<_> = cases
            .iter()
            .map(|(_, _, expected)| (expected.clone(), "alpha"))
            .collect();
        assert_eq!(observed, expected);
    });
}

#[gpui_kit::test]
fn dns_flow_rejected_save_keeps_settings_and_form_focus(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "alpha",
            DnsProtocol::Doh,
            "dns.example.com",
            None,
            None,
        )],
        Vec::new(),
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        let before = scene.dns(cx);
        click_control(window, ("dns-server-edit", 0usize), cx);
        type_into_input(window, "443", "70000", cx);
        click_control(window, "dns-submit-server", cx);

        assert!(scene.error(cx).is_some());
        assert_eq!(scene.dns(cx), before);
        assert_eq!(scene.saves(), 0);
        assert!(window.try_find("dns-cancel-server").is_some());
        let inputs = window.find_all_by_role(Role::TextInput);
        let focused_in_form = inputs.iter().any(|input| {
            matches!(
                input.placeholder(),
                Some("custom-dns") | Some("https://1.1.1.1/dns-query or 1.1.1.1") | Some("443")
            ) && input.focused() == Some(true)
        });
        assert!(
            focused_in_form,
            "rejected save must keep focus in the open form"
        );
    });
}

#[gpui_kit::test]
fn dns_advanced_toggle_hides_then_shows_servers_list(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "alpha",
            DnsProtocol::Doh,
            "dns.example.com",
            None,
            None,
        )],
        Vec::new(),
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        assert!(window.try_find(("dns-server-edit", 0usize)).is_none());
        assert!(window.try_find(("dns-server-del", 0usize)).is_none());
        assert!(window.try_find("dns-add-server-open").is_none());

        click_control(window, "pref-dns-advanced", cx);
        assert!(window.try_find(("dns-server-edit", 0usize)).is_some());
        assert!(window.try_find(("dns-server-del", 0usize)).is_some());
        assert!(window.try_find("dns-add-server-open").is_some());

        click_control(window, "pref-dns-advanced", cx);
        assert!(window.try_find(("dns-server-edit", 0usize)).is_none());
        assert!(window.try_find(("dns-server-del", 0usize)).is_none());
        assert!(window.try_find("dns-add-server-open").is_none());
        assert_eq!(scene.saves(), 0);
    });
}

#[gpui_kit::test]
fn dns_add_server_open_shows_empty_form_and_cancel_closes_it(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "alpha",
            DnsProtocol::Doh,
            "dns.example.com",
            None,
            None,
        )],
        Vec::new(),
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        assert!(window.try_find("dns-cancel-server").is_none());
        click_control(window, "dns-add-server-open", cx);
        assert!(window.try_find("dns-cancel-server").is_some());
        assert!(window.try_find("dns-submit-server").is_some());
        for placeholder in ["custom-dns", "https://1.1.1.1/dns-query or 1.1.1.1", "443"] {
            let value = text_input_by_placeholder(window, placeholder)
                .value()
                .unwrap_or("")
                .to_string();
            assert!(
                value.is_empty(),
                "{placeholder} must start empty, got {value:?}"
            );
        }
        assert_eq!(scene.saves(), 0);

        click_control(window, "dns-cancel-server", cx);
        assert!(window.try_find("dns-cancel-server").is_none());
        assert!(window.try_find("dns-submit-server").is_none());
        assert!(!has_text_input_with_placeholder(window, "custom-dns"));
        assert!(scene.edit(cx).is_none());
        assert_eq!(scene.saves(), 0);
    });
}

#[gpui_kit::test]
fn dns_rule_target_selector_saves_selected_tag(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![
            dns_server("alpha", DnsProtocol::Doh, "dns.example.com", None, None),
            dns_server("beta", DnsProtocol::Udp, "9.9.9.9", None, None),
        ],
        Vec::new(),
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        type_into_input(window, "geosite category or domain", "selected.example", cx);
        click_control(window, "dns-rule-server-dropdown", cx);
        click_control(window, ("dns-rule-server", 1usize), cx);
        click_control(window, "dns-add-rule", cx);

        let dns = scene.dns(cx);
        assert_eq!(dns.rules.len(), 1);
        assert_eq!(
            dns.rules[0].match_condition,
            DnsRuleMatch::DomainSuffix {
                suffix: "selected.example".to_string(),
            }
        );
        assert_eq!(dns.rules[0].server_tag, "beta");
        assert_eq!(scene.saves(), 1);
    });
}

#[gpui_kit::test]
fn dns_server_cancel_after_edit_focuses_row_edit_button(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "alpha",
            DnsProtocol::Doh,
            "dns.example.com",
            None,
            None,
        )],
        Vec::new(),
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-server-edit", 0usize), cx);
        assert!(window.try_find("dns-cancel-server").is_some());
        click_control(window, "dns-cancel-server", cx);

        assert!(window.try_find("dns-cancel-server").is_none());
        assert!(scene.edit(cx).is_none());
        assert_eq!(scene.saves(), 0);
        assert_eq!(
            scene
                .view
                .read(cx)
                .inputs
                .dns_server_tag
                .read(cx)
                .value()
                .to_string(),
            ""
        );
        assert_eq!(
            scene
                .view
                .read(cx)
                .inputs
                .dns_server_address
                .read(cx)
                .value()
                .to_string(),
            ""
        );
        assert_eq!(
            scene
                .view
                .read(cx)
                .inputs
                .dns_server_port_input
                .read(cx)
                .value()
                .to_string(),
            ""
        );
        assert_eq!(
            window.find(("dns-server-edit", 0usize)).focused(),
            Some(true)
        );
    });
}

#[gpui_kit::test]
fn dns_add_server_cancel_focuses_add_opener(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(BackendType::Xray, Vec::new(), Vec::new());

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, "dns-add-server-open", cx);
        type_into_input(window, "custom-dns", "draft", cx);
        assert!(window.try_find("dns-cancel-server").is_some());

        click_control(window, "dns-cancel-server", cx);
        assert!(window.try_find("dns-cancel-server").is_none());
        assert!(scene.edit(cx).is_none());
        assert!(!scene.view.read(cx).state.dns_server_editor_open);
        assert_eq!(scene.saves(), 0);
        assert_eq!(
            scene
                .view
                .read(cx)
                .inputs
                .dns_server_tag
                .read(cx)
                .value()
                .to_string(),
            ""
        );
        assert_eq!(window.find("dns-add-server-open").focused(), Some(true));
    });
}

#[gpui_kit::test]
fn dns_server_save_clears_inputs_and_focuses_row_edit_button(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "alpha",
            DnsProtocol::Doh,
            "dns.example.com",
            None,
            None,
        )],
        Vec::new(),
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-server-edit", 0usize), cx);
        type_into_input(window, "custom-dns", "gamma", cx);
        click_control(window, "dns-submit-server", cx);

        assert_eq!(scene.dns(cx).servers[0].tag, "gamma");
        assert_eq!(scene.saves(), 1);
        assert!(window.try_find("dns-cancel-server").is_none());
        assert!(scene.edit(cx).is_none());
        assert_eq!(
            scene
                .view
                .read(cx)
                .inputs
                .dns_server_tag
                .read(cx)
                .value()
                .to_string(),
            ""
        );
        assert_eq!(
            scene
                .view
                .read(cx)
                .inputs
                .dns_server_address
                .read(cx)
                .value()
                .to_string(),
            ""
        );
        assert_eq!(
            scene
                .view
                .read(cx)
                .inputs
                .dns_server_port_input
                .read(cx)
                .value()
                .to_string(),
            ""
        );
        assert_eq!(
            window.find(("dns-server-edit", 0usize)).focused(),
            Some(true)
        );
    });
}

#[gpui_kit::test]
fn dns_server_form_shows_live_downgrade_warning_for_unsupported_protocol(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "alpha",
            DnsProtocol::Doh,
            "dns.example.com",
            None,
            None,
        )],
        Vec::new(),
    );

    with_dns_scene(cx, state, |window, _scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, "dns-add-server-open", cx);
        let baseline_top = window.find("dns-cancel-server").bounds().origin.y.as_f32();

        click_control(window, ("dns-proto", 3usize), cx);
        let downgraded_top = window.find("dns-cancel-server").bounds().origin.y.as_f32();
        assert!(
            downgraded_top > baseline_top + 1.0,
            "downgrade warning must add note rows above the form actions: baseline={baseline_top}, downgraded={downgraded_top}"
        );

        click_control(window, ("dns-proto", 2usize), cx);
        let restored_top = window.find("dns-cancel-server").bounds().origin.y.as_f32();
        assert!(
            (restored_top - baseline_top).abs() < 0.5,
            "warning rows must disappear for a supported protocol: baseline={baseline_top}, restored={restored_top}"
        );
    });
}

#[gpui_kit::test]
fn dns_flow_provider_apply_discards_open_server_editor(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server("alpha", DnsProtocol::Udp, "9.9.9.9", None, None)],
        Vec::new(),
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, "dns-add-server-open", cx);
        type_into_input(window, "custom-dns", "draft", cx);
        assert!(window.try_find("dns-cancel-server").is_some());

        click_control(window, "pref-dns-providers", cx);
        click_control(window, ("pref-dns-provider", 2usize), cx);
        click_control(window, "pref-dns-provider-apply", cx);

        assert!(window.try_find("dns-cancel-server").is_none());
        assert!(scene.edit(cx).is_none());
        assert!(!scene.view.read(cx).state.dns_server_editor_open);
        assert_eq!(scene.dns(cx).servers, builtin_dns_presets()[2].servers);
        assert_eq!(scene.saves(), 1);
    });
}

#[gpui_kit::test]
fn dns_flow_rule_and_host_edit_clear_pending_server_delete_confirm(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let mut state = dns_server_state(
        BackendType::Xray,
        vec![dns_server("alpha", DnsProtocol::Udp, "9.9.9.9", None, None)],
        vec![dns_rule("alpha.example", "alpha")],
    );
    state.desktop.settings.dns.hosts = vec![host_override("a.example", "1.1.1.1")];

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-server-del", 0usize), cx);
        assert!(
            window
                .try_find(("dns-server-delete-confirm", 0usize))
                .is_some()
        );
        click_control(window, ("dns-rule-edit", 0usize), cx);
        assert!(
            window
                .try_find(("dns-server-delete-confirm", 0usize))
                .is_none()
        );
        assert_eq!(
            scene.edit(cx).map(|edit| edit.kind),
            Some(DnsEditKind::Rule)
        );

        click_control(window, ("dns-server-del", 0usize), cx);
        assert!(
            window
                .try_find(("dns-server-delete-confirm", 0usize))
                .is_some()
        );
        click_control(window, ("dns-host-edit", 0usize), cx);
        assert!(
            window
                .try_find(("dns-server-delete-confirm", 0usize))
                .is_none()
        );
        assert_eq!(
            scene.edit(cx).map(|edit| edit.kind),
            Some(DnsEditKind::Host)
        );
        assert_eq!(scene.saves(), 0);
    });
}

#[gpui_kit::test]
fn dns_flow_host_delete_survives_profile_reload(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let tmp = TempDir::new().expect("temporary profile dir");
    let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
    let mut state = dns_server_state(
        BackendType::Xray,
        vec![dns_server("alpha", DnsProtocol::Udp, "9.9.9.9", None, None)],
        vec![dns_rule("alpha.example", "alpha")],
    );
    state.desktop.settings.dns.hosts = vec![
        host_override("a.example", "1.1.1.1"),
        host_override("a.example", "2.2.2.2"),
        host_override("b.example", "3.3.3.3"),
    ];
    let initial = state.desktop.settings.clone();
    save_settings(&paths, &initial).expect("save initial settings");

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-host-del", 0usize), cx);
        assert_eq!(scene.saves(), 1);
        let surviving = vec![
            host_override("a.example", "2.2.2.2"),
            host_override("b.example", "3.3.3.3"),
        ];
        assert_eq!(scene.dns(cx).hosts, surviving);

        save_settings(&paths, &scene.view.read(cx).state.desktop.settings)
            .expect("save after host delete");
        let reloaded = load_settings(&paths).expect("reload after host delete");
        assert_eq!(reloaded.dns.hosts, surviving);
        assert!(
            !reloaded
                .dns
                .hosts
                .contains(&host_override("a.example", "1.1.1.1"))
        );
        assert_eq!(reloaded.dns.rules[0].server_tag, "alpha");

        click_control(window, ("dns-host-edit", 0usize), cx);
        type_into_input(window, "example.local", "edited.example", cx);
        type_into_input(window, "127.0.0.1", "4.4.4.4", cx);
        click_control(window, "dns-add-host", cx);
        assert_eq!(scene.saves(), 2);
        let edited_hosts = vec![
            host_override("edited.example", "4.4.4.4"),
            host_override("b.example", "3.3.3.3"),
        ];
        assert_eq!(scene.dns(cx).hosts, edited_hosts);

        save_settings(&paths, &scene.view.read(cx).state.desktop.settings)
            .expect("save after host edit");
        let reloaded = load_settings(&paths).expect("reload after host edit");
        assert_eq!(reloaded.dns.hosts, edited_hosts);
        assert_eq!(reloaded.dns.rules[0].server_tag, "alpha");

        click_control(window, ("dns-server-edit", 0usize), cx);
        type_into_input(window, "custom-dns", "gamma", cx);
        click_control(window, "dns-submit-server", cx);
        assert_eq!(scene.saves(), 3);
        let dns = scene.dns(cx);
        assert_eq!(dns.servers[0].tag, "gamma");
        assert_eq!(dns.rules[0].server_tag, "gamma");

        save_settings(&paths, &scene.view.read(cx).state.desktop.settings)
            .expect("save after server rename");
        let reloaded = load_settings(&paths).expect("reload after server rename");
        let rule_tags: Vec<_> = reloaded
            .dns
            .rules
            .iter()
            .map(|rule| rule.server_tag.as_str())
            .collect();
        assert_eq!(rule_tags, vec!["gamma"]);
        assert_eq!(reloaded.dns.servers[0].tag, "gamma");
        assert_eq!(reloaded.dns.hosts, edited_hosts);
    });
}

fn assert_dns_rule_matcher_saves(
    cx: &mut TestAppContext,
    kind_index: usize,
    value: &str,
    expected: DnsRuleMatch,
) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let state = dns_server_state(
        BackendType::Xray,
        vec![
            dns_server("alpha", DnsProtocol::Udp, "9.9.9.9", None, None),
            dns_server("beta", DnsProtocol::Udp, "1.1.1.1", None, None),
        ],
        Vec::new(),
    );

    with_dns_scene(cx, state, |window, scene, cx| {
        open_dns_advanced(window, cx);
        click_control(window, ("dns-rule-kind", kind_index), cx);
        type_into_input(window, "geosite category or domain", value, cx);
        click_control(window, "dns-rule-server-dropdown", cx);
        click_control(window, ("dns-rule-server", 1usize), cx);
        click_control(window, "dns-add-rule", cx);

        let dns = scene.dns(cx);
        assert_eq!(dns.rules.len(), 1);
        assert_eq!(dns.rules[0].match_condition, expected);
        assert_eq!(dns.rules[0].server_tag, "beta");
        assert_eq!(scene.saves(), 1);
        assert!(scene.error(cx).is_none());
    });
}

#[gpui_kit::test]
fn dns_rule_matcher_domain_suffix_saves(cx: &mut TestAppContext) {
    assert_dns_rule_matcher_saves(
        cx,
        0,
        "suffix.example",
        DnsRuleMatch::DomainSuffix {
            suffix: "suffix.example".to_string(),
        },
    );
}

#[gpui_kit::test]
fn dns_rule_matcher_domain_keyword_saves(cx: &mut TestAppContext) {
    assert_dns_rule_matcher_saves(
        cx,
        1,
        "keyword",
        DnsRuleMatch::DomainKeyword {
            keyword: "keyword".to_string(),
        },
    );
}

#[gpui_kit::test]
fn dns_rule_matcher_domain_full_saves(cx: &mut TestAppContext) {
    assert_dns_rule_matcher_saves(
        cx,
        2,
        "full.example",
        DnsRuleMatch::DomainFull {
            domain: "full.example".to_string(),
        },
    );
}

#[gpui_kit::test]
fn dns_rule_matcher_geosite_saves(cx: &mut TestAppContext) {
    assert_dns_rule_matcher_saves(
        cx,
        3,
        "category",
        DnsRuleMatch::GeoSite {
            category: "category".to_string(),
        },
    );
}

#[gpui_kit::test]
fn dns_flow_detour_retained_on_xray_across_effective_refresh(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    init_dns_scene_test(cx);
    let mut state = dns_server_state(
        BackendType::Xray,
        vec![dns_server(
            "remote",
            DnsProtocol::Doh,
            "1.1.1.1",
            None,
            Some("proxy"),
        )],
        Vec::new(),
    );
    state.desktop.settings.dns.use_custom_rules = false;

    with_dns_scene(cx, state, |window, scene, cx| {
        let before = observed_text_labels(window);
        assert!(
            before.contains("Resolved for xray (1 entries)"),
            "{before:?}"
        );

        click_control(
            window,
            ("pref-nav", PreferencesSection::Routing as usize),
            cx,
        );
        click_control(window, ("rule-action-kind", 0usize), cx);
        type_into_input(window, "example.com / cn / 10.0.0.0/8", "proxy.example", cx);
        click_control(window, "routing-add-rule", cx);

        click_control(window, ("pref-nav", PreferencesSection::Dns as usize), cx);
        let dns = scene.dns(cx);
        assert_eq!(dns.servers[0].detour.as_deref(), Some("proxy"));
        let after = observed_text_labels(window);
        assert!(after.contains("Resolved for xray (2 entries)"), "{after:?}");
        assert!(!after.contains("Resolved for xray (1 entries)"));
    });
}

#[test]
fn reveal_delta_covers_inside_above_and_below() {
    assert_eq!(reveal_delta(100.0, 300.0, 120.0, 180.0), 0.0);
    assert_eq!(reveal_delta(100.0, 300.0, 40.0, 90.0), -60.0);
    assert_eq!(reveal_delta(100.0, 300.0, 250.0, 340.0), 40.0);
}

#[test]
fn key_scroll_delta_maps_navigation_keys() {
    assert_eq!(key_scroll_delta("pagedown", 400.0), Some(360.0));
    assert_eq!(key_scroll_delta("pageup", 400.0), Some(-360.0));
    assert_eq!(key_scroll_delta("down", 400.0), Some(40.0));
    assert_eq!(key_scroll_delta("up", 400.0), Some(-40.0));
    assert_eq!(key_scroll_delta("home", 400.0), Some(KEY_SCROLL_HOME));
    assert_eq!(key_scroll_delta("end", 400.0), Some(KEY_SCROLL_END));
    assert_eq!(key_scroll_delta("left", 400.0), None);
    assert_eq!(key_scroll_delta("escape", 400.0), None);
}

fn with_scroll_view(
    cx: &mut TestAppContext,
    state: ShellState,
    viewport: Size<Pixels>,
    run: impl FnOnce(&mut Window, &Entity<ShellView>, &mut App),
) {
    let view_slot = Rc::new(RefCell::new(None));
    let slot = view_slot.clone();
    let handle: WindowHandle<Root> = cx.open_window(viewport, move |window, cx| {
        let view = cx.new(|cx| {
            theme::apply_theme_preference(&state.desktop.settings.appearance, Some(window), cx);
            ShellView::new(state, fixture_callbacks(), window, cx)
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let view = view_slot.borrow_mut().take().expect("scroll view created");
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        run(window, &view, cx);
    })
    .expect("update scroll window");
    cx.update_window(handle.into(), |_, window, _| window.remove_window())
        .expect("remove scroll window");
}

fn with_scroll_scene(
    cx: &mut TestAppContext,
    state: ShellState,
    run: impl FnOnce(&mut Window, &Entity<ShellView>, &mut App),
) {
    init_dns_scene_test(cx);
    with_scroll_view(cx, state, size(px(640.0), px(480.0)), run);
}

fn scroll_offset(view: &Entity<ShellView>, cx: &mut App) -> Pixels {
    view.read(cx).pref_scroll.read(cx).offset().y
}

#[gpui_kit::test]
fn tab_focus_reveals_below_fold_control(cx: &mut TestAppContext) {
    let state = fixture_state(PreferencesSection::System);
    with_scroll_scene(cx, state, |window, view, cx| {
        let mut focused = false;
        for _ in 0..120 {
            if window
                .try_find("pref-reset-defaults")
                .and_then(|snapshot| snapshot.focused())
                == Some(true)
            {
                focused = true;
                break;
            }
            window.press("tab", cx);
        }
        assert!(focused, "Reset to Defaults never received keyboard focus");
        for _ in 0..3 {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        }
        let scroll = view.read(cx).pref_scroll.read(cx);
        let viewport = scroll.bounds();
        let offset = scroll.offset();
        let reset = window.find("pref-reset-defaults").bounds();
        assert!(
            reset.top() >= viewport.top() && reset.bottom() <= viewport.bottom(),
            "Reset bounds {reset:?} are outside scroll viewport {viewport:?} at offset {offset:?}"
        );
    });
}

#[gpui_kit::test]
fn page_down_scrolls_and_home_resets_offset(cx: &mut TestAppContext) {
    let state = fixture_state(PreferencesSection::System);
    with_scroll_scene(cx, state, |window, view, cx| {
        window.press("tab", cx);
        let before = scroll_offset(view, cx);
        assert_eq!(before, px(0.0));
        window.press("pagedown", cx);
        window.simulate_next_frame(cx);
        window.render_frame(cx);
        let after = scroll_offset(view, cx);
        assert!(
            after < before,
            "PageDown must decrease scroll offset: before={before:?} after={after:?}"
        );
        window.press("home", cx);
        window.simulate_next_frame(cx);
        window.render_frame(cx);
        assert_eq!(scroll_offset(view, cx), px(0.0));
    });
}

#[gpui_kit::test]
fn down_arrow_while_text_input_focused_keeps_scroll_offset(cx: &mut TestAppContext) {
    let state = fixture_state(PreferencesSection::System);
    with_scroll_scene(cx, state, |window, view, cx| {
        let mut focused_input = false;
        for _ in 0..120 {
            if window
                .find_all_by_role(Role::TextInput)
                .iter()
                .any(|input| input.focused() == Some(true))
            {
                focused_input = true;
                break;
            }
            window.press("tab", cx);
        }
        assert!(focused_input, "no text input received keyboard focus");
        for _ in 0..3 {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        }
        let before = scroll_offset(view, cx);
        window.press("down", cx);
        window.simulate_next_frame(cx);
        window.render_frame(cx);
        assert_eq!(
            scroll_offset(view, cx),
            before,
            "Down inside a text input must not scroll the preferences page"
        );
    });
}

fn focus_tracked_control(
    window: &mut Window,
    view: &Entity<ShellView>,
    cx: &mut App,
    key: &str,
    control_id: impl Into<ElementId>,
) {
    let handle = {
        let shell = view.read(cx);
        let registry = shell.pref_focus_bounds.borrow();
        registry
            .get(key)
            .map(|(handle, _)| handle.clone())
            .unwrap_or_else(|| panic!("focus region {key} was not tracked"))
    };
    handle.focus(window, cx);
    for _ in 0..4 {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    }
    let scroll = view.read(cx).pref_scroll.read(cx);
    let viewport = scroll.bounds();
    let offset = scroll.offset();
    let control = window.find(control_id).bounds();
    assert!(
        control.top() >= viewport.top() && control.bottom() <= viewport.bottom(),
        "{key} bounds {control:?} are outside scroll viewport {viewport:?} at offset {offset:?}"
    );
}

#[gpui_kit::test]
fn dns_last_card_focus_reveals(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let mut state = dns_bounds_fixture(BackendType::Xray);
    state.dns_advanced_open = true;
    with_scroll_scene(cx, state, |window, view, cx| {
        focus_tracked_control(window, view, cx, "dns:save-advanced", "dns-save-advanced");
    });
}

#[gpui_kit::test]
fn routing_last_card_focus_reveals(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let mut state = fixture_state(PreferencesSection::Routing);
    let last_id = Uuid::from_u128(0x1000 + 11);
    for idx in 0..12u128 {
        state
            .routing_rules
            .add_validated(RoutingRule {
                id: Uuid::from_u128(0x1000 + idx),
                match_condition: RuleMatch::Domain {
                    pattern: format!("rule{idx}.example"),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: None,
            })
            .unwrap();
    }
    with_scroll_scene(cx, state, |window, view, cx| {
        focus_tracked_control(
            window,
            view,
            cx,
            &format!("routing:rule-delete:{}", last_id.as_u128()),
            ("rule-delete", last_id.as_u128() as u64),
        );
    });
}

#[gpui_kit::test]
fn tun_last_card_focus_reveals(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let state = fixture_state(PreferencesSection::Tun);
    with_scroll_scene(cx, state, |window, view, cx| {
        focus_tracked_control(window, view, cx, "tun:bypass-run", "tun-run-bypass");
    });
}

#[gpui_kit::test]
fn antidpi_last_card_focus_reveals(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let mut state = fixture_state(PreferencesSection::AntiDpi);
    state.desktop.settings.antidpi.domains =
        (0..10).map(|idx| format!("domain{idx}.example")).collect();
    with_scroll_scene(cx, state, |window, view, cx| {
        focus_tracked_control(window, view, cx, "antidpi:domain-add", "antidpi-add-domain");
    });
}

fn settle_frames(window: &mut Window, cx: &mut App) {
    for _ in 0..3 {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    }
}

fn tab_to_focused(
    window: &mut Window,
    cx: &mut App,
    target: impl Into<ElementId>,
    max_tabs: usize,
) -> ElementSnapshot {
    let target = target.into();
    for tab in 0..=max_tabs {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
        let snapshot = window.find(target.clone());
        if snapshot.focused() == Some(true) {
            settle_frames(window, cx);
            return window.find(target);
        }
        assert!(
            tab < max_tabs,
            "{target:?} did not receive keyboard focus within {max_tabs} Tabs"
        );
        window.press("tab", cx);
    }
    unreachable!("loop returns or panics")
}

fn tab_to_text_input(window: &mut Window, cx: &mut App, placeholder: &str, max_tabs: usize) {
    for tab in 0..=max_tabs {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
        let focused = window
            .find_all_by_role(Role::TextInput)
            .iter()
            .any(|input| input.placeholder() == Some(placeholder) && input.focused() == Some(true));
        if focused {
            settle_frames(window, cx);
            return;
        }
        assert!(
            tab < max_tabs,
            "text input {placeholder:?} did not receive keyboard focus within {max_tabs} Tabs"
        );
        window.press("tab", cx);
    }
}

fn activate_focused(window: &mut Window, cx: &mut App, key: &str) {
    window.press(key, cx);
    settle_frames(window, cx);
}

fn scroll_preferences_to_bottom(window: &mut Window, view: &Entity<ShellView>, cx: &mut App) {
    window.simulate_next_frame(cx);
    window.render_frame(cx);
    let scroll = view.read(cx).pref_scroll.clone();
    let max = scroll.read(cx).max_offset();
    scroll.update(cx, |handle, _| {
        handle.set_offset(point(px(0.0), -max.y));
    });
    settle_frames(window, cx);
}

#[gpui_kit::test]
fn key_activation_toggles_theme_button(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let state = fixture_state(PreferencesSection::System);
    with_scroll_scene(cx, state, |window, view, cx| {
        tab_to_focused(window, cx, ("pref-theme-mode", 2usize), 20);
        activate_focused(window, cx, "space");
        assert_eq!(
            view.read(cx).state.desktop.settings.appearance.theme_mode,
            ThemePreference::Dark
        );
        let dark = window.find(("pref-theme-mode", 2usize));
        assert_eq!(dark.focused(), Some(true));
        assert_eq!(dark.label(), Some("Dark"));
    });
}

#[gpui_kit::test]
fn key_activation_selects_resolve_strategy_and_health_switch(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let mut state = fixture_state(PreferencesSection::Network);
    state.desktop.settings.auto_resolve_strategy = AutoResolveStrategy::ListOrder;
    with_scroll_scene(cx, state, |window, view, cx| {
        tab_to_focused(window, cx, ("pref-resolve-strategy", 2usize), 40);
        activate_focused(window, cx, "space");
        assert_eq!(
            view.read(cx).state.desktop.settings.auto_resolve_strategy,
            AutoResolveStrategy::Random
        );

        let before = view.read(cx).state.desktop.settings.health_check.enabled;
        tab_to_focused(window, cx, "pref-health-enabled", 10);
        activate_focused(window, cx, "space");
        assert_eq!(
            view.read(cx).state.desktop.settings.health_check.enabled,
            !before
        );
    });
}

#[gpui_kit::test]
fn key_activation_applies_routing_preset(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let mut state = fixture_state(PreferencesSection::Routing);
    state.routing_rules = RoutingRuleSet::new();
    let preset = builtin_presets()
        .into_iter()
        .find(|preset| preset.name == "Block Ads")
        .expect("Block Ads preset exists");
    let expected = preset.rules().len();
    with_scroll_scene(cx, state, |window, view, cx| {
        tab_to_focused(window, cx, ("routing-preset", 3usize), 30);
        activate_focused(window, cx, "space");
        if window.try_find_by_label("Confirm").is_some() {
            activate_focused(window, cx, "enter");
        }
        assert_eq!(view.read(cx).state.routing_rules.rules().len(), expected);
    });
}

#[gpui_kit::test]
fn key_activation_opens_dns_editor(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let state = dns_server_state(
        BackendType::Xray,
        vec![dns_server("alpha", DnsProtocol::Udp, "9.9.9.9", None, None)],
        Vec::new(),
    );
    with_scroll_scene(cx, state, |window, view, cx| {
        assert!(!view.read(cx).state.dns_advanced_open);
        tab_to_focused(window, cx, "pref-dns-advanced", 40);
        activate_focused(window, cx, "space");
        assert!(view.read(cx).state.dns_advanced_open);

        tab_to_focused(window, cx, "dns-add-server-open", 60);
        activate_focused(window, cx, "space");
        assert!(view.read(cx).state.dns_server_editor_open);
        assert!(view.read(cx).state.dns_edit.is_none());

        tab_to_text_input(window, cx, "custom-dns", 20);
        window.press("ctrl-a", cx);
        window.press("backspace", cx);
        window.input("draft", cx);
        settle_frames(window, cx);
        tab_to_focused(window, cx, "dns-cancel-server", 40);
        activate_focused(window, cx, "space");
        let shell = view.read(cx);
        assert!(!shell.state.dns_server_editor_open);
        assert!(shell.state.dns_edit.is_none());
        assert_eq!(shell.inputs.dns_server_tag.read(cx).value(), "");
        assert_eq!(shell.inputs.dns_server_address.read(cx).value(), "");
        assert_eq!(shell.inputs.dns_server_port_input.read(cx).value(), "");
    });
}

#[gpui_kit::test]
fn key_activation_flips_tun_switch_twice(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let mut state = fixture_state(PreferencesSection::Tun);
    state.desktop.settings.tun.enabled = false;
    with_scroll_scene(cx, state, |window, view, cx| {
        tab_to_focused(window, cx, "pref-tun-enabled", 40);
        activate_focused(window, cx, "space");
        assert!(view.read(cx).state.desktop.settings.tun.enabled);
        activate_focused(window, cx, "space");
        assert!(!view.read(cx).state.desktop.settings.tun.enabled);
    });
}

#[gpui_kit::test]
fn key_activation_adds_antidpi_chain(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    let state = fixture_state(PreferencesSection::AntiDpi);
    with_scroll_scene(cx, state, |window, view, cx| {
        tab_to_text_input(
            window,
            cx,
            "split:2,fake:ttl=5 (empty = built-in defaults)",
            40,
        );
        window.press("ctrl-a", cx);
        window.press("backspace", cx);
        window.input("fake_2", cx);
        settle_frames(window, cx);

        tab_to_focused(window, cx, "antidpi-add-strategy", 10);
        activate_focused(window, cx, "space");
        assert!(
            view.read(cx)
                .state
                .desktop
                .settings
                .antidpi
                .strategies
                .iter()
                .any(|strategy| strategy == "fake_2")
        );
    });
}

#[gpui_kit::test]
fn pointer_clicks_below_fold_controls_all_sections(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    cx.update(gpui_kit::init);
    cx.update(theme::load_builtin_themes);
    crate::i18n::init(Language::English);
    let viewport = size(px(640.0), px(480.0));

    let state = fixture_state(PreferencesSection::System);
    with_scroll_view(cx, state, viewport, |window, view, cx| {
        scroll_preferences_to_bottom(window, view, cx);
        click_control(window, "pref-reset-defaults", cx);
        let shell = view.read(cx);
        assert_eq!(
            shell.state.preferences_feedback.as_deref(),
            Some("Settings reset to defaults")
        );
        assert_eq!(
            shell.state.desktop.settings.appearance.theme_mode,
            ThemePreference::System
        );
    });

    let state = fixture_state(PreferencesSection::Network);
    with_scroll_view(cx, state, viewport, |window, view, cx| {
        scroll_preferences_to_bottom(window, view, cx);
        click_control(window, "pref-apply-real-delay", cx);
        assert_eq!(
            view.read(cx).state.preferences_feedback.as_deref(),
            Some("Real Delay settings saved")
        );
    });

    let state = fixture_state(PreferencesSection::Routing);
    with_scroll_view(cx, state, viewport, |window, view, cx| {
        scroll_preferences_to_bottom(window, view, cx);
        click_control(window, "routing-add-rule", cx);
        assert_eq!(
            view.read(cx).state.preferences_error.as_deref(),
            Some("Enter a rule match value")
        );
    });

    let mut state = dns_server_state(
        BackendType::Xray,
        vec![dns_server("alpha", DnsProtocol::Udp, "9.9.9.9", None, None)],
        Vec::new(),
    );
    state.dns_advanced_open = true;
    with_scroll_view(cx, state, viewport, |window, view, cx| {
        scroll_preferences_to_bottom(window, view, cx);
        click_control(window, "dns-save-advanced", cx);
        assert_eq!(
            view.read(cx).state.preferences_feedback.as_deref(),
            Some("DNS advanced settings saved")
        );
    });

    let state = fixture_state(PreferencesSection::Tun);
    with_scroll_view(cx, state, viewport, |window, view, cx| {
        let tun_exclude_route = view.read(cx).inputs.tun_exclude_route.clone();
        tun_exclude_route.update(cx, |input, cx| {
            input.set_value("192.0.2.0/24", window, cx);
        });
        focus_tracked_control(
            window,
            view,
            cx,
            "tun:exclude-route-add",
            "tun-add-exclude-route",
        );
        click_control(window, "tun-add-exclude-route", cx);
        settle_frames(window, cx);
        assert_eq!(
            view.read(cx).state.desktop.settings.tun.exclude_routes,
            vec!["192.0.2.0/24".to_string()]
        );
        click_control(window, ("tun-ex-route-del", 0usize), cx);
        settle_frames(window, cx);
        assert!(
            view.read(cx)
                .state
                .desktop
                .settings
                .tun
                .exclude_routes
                .is_empty()
        );
        assert!(window.try_find(("tun-ex-route-del", 0usize)).is_none());
    });

    let state = fixture_state(PreferencesSection::AntiDpi);
    with_scroll_view(cx, state, viewport, |window, view, cx| {
        scroll_preferences_to_bottom(window, view, cx);
        click_control(window, "antidpi-save-hostlist", cx);
        assert_eq!(
            view.read(cx).state.preferences_feedback.as_deref(),
            Some("Hostlist path saved")
        );
    });
}

const LONG_DNS_LAYOUT_VALUE: &str =
    "a-very-long-remote-dns-hostname-for-layout-check.example-provider.invalid";

fn assert_long_dns_values_fit(
    window: &mut Window,
    view: &Entity<ShellView>,
    viewport: Size<Pixels>,
    cx: &mut App,
) {
    let scroll = view.read(cx).pref_scroll.clone();
    window.simulate_next_frame(cx);
    window.render_frame(cx);
    let mut collected: BTreeMap<String, (String, Pixels, Pixels)> = BTreeMap::new();
    let mut previous_offset = None;
    let mut reached_end = false;
    for step in 0..200 {
        scroll.update(cx, |handle, _| {
            handle.set_offset(point(px(0.0), -px(step as f32 * 300.0)));
        });
        window.simulate_next_frame(cx);
        window.render_frame(cx);
        let offset = scroll.read(cx).offset().y;
        if previous_offset == Some(offset) {
            reached_end = true;
            break;
        }
        previous_offset = Some(offset);
        for text in gpui_kit::base::test_support::texts(window) {
            let bounds = text.bounds();
            let right = bounds.origin.x + bounds.size.width;
            let label = text.text().to_string();
            let key = format!("text:{label}");
            let descriptor = format!("DNS text {label:?}");
            let entry = collected
                .entry(key)
                .or_insert_with(|| (descriptor, right, bounds.size.height));
            if right > entry.1 {
                entry.1 = right;
            }
            if bounds.size.height > entry.2 {
                entry.2 = bounds.size.height;
            }
        }
        for element in window.elements() {
            let Some(role) = element.role() else {
                continue;
            };
            let bounds = element.bounds();
            let right = bounds.origin.x + bounds.size.width;
            let (key, descriptor) = if role == Role::Label {
                let Some(label) = element
                    .value()
                    .or_else(|| element.label())
                    .map(str::to_owned)
                else {
                    continue;
                };
                (
                    format!("text:{label}"),
                    format!("DNS label {label:?} role={role:?}"),
                )
            } else if is_control(role) {
                let identity = identity(&element);
                (
                    format!("control:{identity}:role={role:?}"),
                    format!("DNS control {identity} role={role:?}"),
                )
            } else {
                continue;
            };
            let entry = collected
                .entry(key)
                .or_insert_with(|| (descriptor, right, bounds.size.height));
            if right > entry.1 {
                entry.1 = right;
            }
            if bounds.size.height > entry.2 {
                entry.2 = bounds.size.height;
            }
        }
    }
    assert!(
        reached_end,
        "DNS preferences scroll did not reach the end within 200 steps at {}x{}",
        viewport.width.as_f32(),
        viewport.height.as_f32()
    );
    for (descriptor, right, height) in collected.values() {
        assert!(
            *right <= viewport.width,
            "{descriptor} right={:.1} exceeds viewport width {:.1}",
            right.as_f32(),
            viewport.width.as_f32()
        );
        assert!(
            *height < px(80.0),
            "{descriptor} height={:.1} exceeds three lines at {}x{}",
            height.as_f32(),
            viewport.width.as_f32(),
            viewport.height.as_f32()
        );
    }
    let has_summary = collected.keys().any(|key| {
        key.strip_prefix("text:")
            .is_some_and(|label| label.contains("Resolved for xray ("))
    });
    assert!(
        has_summary,
        "Effective DNS Summary subtitle was not rendered"
    );
    let dns = &view.read(cx).state.desktop.settings.dns;
    assert!(
        dns.servers
            .iter()
            .any(|server| server.address.contains(LONG_DNS_LAYOUT_VALUE)),
        "long server value fixture is missing"
    );
    assert!(
        dns.rules.iter().any(|rule| matches!(
            &rule.match_condition,
            DnsRuleMatch::DomainSuffix { suffix } if suffix.contains(LONG_DNS_LAYOUT_VALUE)
        )),
        "long rule value fixture is missing"
    );
    assert!(
        dns.hosts
            .iter()
            .any(|host| host.domain.contains(LONG_DNS_LAYOUT_VALUE)),
        "long host value fixture is missing"
    );
    for id in [
        ("dns-server-edit", 0usize),
        ("dns-rule-edit", 0usize),
        ("dns-host-edit", 0usize),
    ] {
        assert!(
            window.try_find(id).is_some(),
            "DNS row control {id:?} is missing"
        );
    }
}

#[gpui_kit::test]
fn effective_dns_long_values_fit_640_and_1280(cx: &mut TestAppContext) {
    let _locale_guard = lock_locale();
    cx.update(gpui_kit::init);
    cx.update(theme::load_builtin_themes);
    crate::i18n::init(Language::English);

    for viewport in [size(px(640.0), px(480.0)), size(px(1280.0), px(720.0))] {
        let servers = (0..5)
            .map(|idx| {
                dns_server(
                    &format!("server-{idx}"),
                    DnsProtocol::Doh,
                    &format!("{LONG_DNS_LAYOUT_VALUE}-{idx}"),
                    None,
                    None,
                )
            })
            .collect();
        let rules = (0..5)
            .map(|idx| {
                dns_rule(
                    &format!("{LONG_DNS_LAYOUT_VALUE}-{idx}"),
                    &format!("server-{idx}"),
                )
            })
            .collect();
        let mut state = dns_server_state(BackendType::Xray, servers, rules);
        state.desktop.settings.dns.hosts = (0..5)
            .map(|idx| {
                host_override(
                    &format!("{LONG_DNS_LAYOUT_VALUE}-{idx}"),
                    &format!("198.51.100.{}", idx + 1),
                )
            })
            .collect();
        state.dns_advanced_open = true;
        with_scroll_view(cx, state, viewport, |window, view, cx| {
            assert_long_dns_values_fit(window, view, viewport, cx)
        });
    }
}
