//! Interactive GPUI Preferences modal covering all 6 configuration sections:
//! System, Network, Routing, DNS, TUN, and Anti-DPI.

use std::path::PathBuf;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::label::Label;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::theme::{ActiveTheme, ThemeMode};
use gpui_kit::component::{Disableable, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use uuid::Uuid;
use v2ray_rs_core::backend::install_guidance;
use v2ray_rs_core::config::effective_dns::effective_dns;
use v2ray_rs_core::models::{
    AppSettings, AutoResolveStrategy, BackendLogLevel, BackendType, ConnectionNodeRef,
    DnsHijackMode, DnsProtocol, DnsRule, DnsRuleMatch, DnsServerConfig, DnsStrategy, HostOverride,
    Language, RoutingRule, RoutingRuleSet, RuleAction, RuleMatch, ThemePreference, TunStack,
    builtin_dns_presets, builtin_presets, validate_dns_rule_match,
};

use crate::gpui_app::shell::{ModalView, PreferencesSection, ShellView};
use crate::gpui_app::theme;
use crate::i18n::tr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleMatchKind {
    Domain,
    DomainKeyword,
    DomainFull,
    GeoSite,
    GeoIp,
    IpCidr,
    Protocol,
    Port,
    Network,
}

impl RuleMatchKind {
    pub const ALL: [Self; 9] = [
        Self::Domain,
        Self::DomainKeyword,
        Self::DomainFull,
        Self::GeoSite,
        Self::GeoIp,
        Self::IpCidr,
        Self::Protocol,
        Self::Port,
        Self::Network,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Domain => "Domain",
            Self::DomainKeyword => "Keyword",
            Self::DomainFull => "Full Domain",
            Self::GeoSite => "GeoSite",
            Self::GeoIp => "GeoIP",
            Self::IpCidr => "IP CIDR",
            Self::Protocol => "Protocol",
            Self::Port => "Port",
            Self::Network => "Network",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsRuleMatchKind {
    DomainSuffix,
    DomainKeyword,
    DomainFull,
    GeoSite,
}

impl DnsRuleMatchKind {
    pub const ALL: [Self; 4] = [
        Self::DomainSuffix,
        Self::DomainKeyword,
        Self::DomainFull,
        Self::GeoSite,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::DomainSuffix => "Suffix",
            Self::DomainKeyword => "Keyword",
            Self::DomainFull => "Full",
            Self::GeoSite => "GeoSite",
        }
    }
}

pub(crate) fn render_preferences_modal(
    view: &ShellView,
    section: PreferencesSection,
    modal_focus: &FocusHandle,
    return_focus: &FocusHandle,
    cx: &mut Context<ShellView>,
) -> AnyElement {
    let bg = cx.theme().background;
    let sidebar_bg = cx.theme().secondary.opacity(0.45);
    let border = cx.theme().border;
    let danger_bg = cx.theme().danger.opacity(0.14);
    let success_bg = cx.theme().success.opacity(0.14);
    let return_focus = return_focus.clone();

    let mut nav = v_flex()
        .id("preferences-sidebar")
        .flex_none()
        .w(px(200.))
        .h_full()
        .min_h_0()
        .overflow_y_scrollbar()
        .bg(sidebar_bg)
        .p_3()
        .gap_1()
        .border_r_1()
        .border_color(border);

    for page in PreferencesSection::ALL {
        nav = nav.child(
            Button::new(("pref-nav", page as usize))
                .w_full()
                .justify_start()
                .when(page == section, |b| b.primary())
                .when(page != section, |b| b.ghost())
                .icon(page.icon())
                .label(page.label())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.inputs
                        .sync_from_settings(&this.state.desktop.settings, window, cx);
                    this.state.preferences_error = None;
                    this.state.preferences_feedback = None;
                    this.state.modal = ModalView::Preferences(page);
                    cx.notify();
                })),
        );
    }

    let page_body: AnyElement = match section {
        PreferencesSection::System => render_system_page(view, cx).into_any_element(),
        PreferencesSection::Network => render_network_page(view, cx).into_any_element(),
        PreferencesSection::Routing => render_routing_page(view, cx).into_any_element(),
        PreferencesSection::Dns => render_dns_page(view, cx).into_any_element(),
        PreferencesSection::Tun => render_tun_page(view, cx).into_any_element(),
        PreferencesSection::AntiDpi => render_antidpi_page(view, cx).into_any_element(),
    };

    v_flex()
        .id("preferences-modal")
        .track_focus(modal_focus)
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .bg(bg)
        .child(
            h_flex()
                .flex_none()
                .w_full()
                .px_4()
                .py_2()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(border)
                .child(Label::new(tr("Preferences")).font_semibold())
                .child(
                    Button::new("preferences-close")
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .label(tr("Close"))
                        .accessibility_label(tr("Close"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.state.close_modal();
                            return_focus.focus(window, cx);
                            cx.notify();
                        })),
                ),
        )
        .when_some(view.state.preferences_error.clone(), |col, err| {
            col.child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .px_4()
                    .py_2()
                    .bg(danger_bg)
                    .border_b_1()
                    .border_color(border)
                    .child(Label::new(err).text_sm()),
            )
        })
        .when_some(view.state.preferences_feedback.clone(), |col, msg| {
            col.child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .px_4()
                    .py_2()
                    .bg(success_bg)
                    .border_b_1()
                    .border_color(border)
                    .child(Label::new(msg).text_sm()),
            )
        })
        .child(
            h_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(nav)
                .child(
                    v_flex()
                        .id("preferences-page-scroll")
                        .flex_1()
                        .min_h_0()
                        .h_full()
                        .overflow_y_scrollbar()
                        .p_6()
                        .gap_5()
                        .child(page_body),
                ),
        )
        .into_any_element()
}

fn section_card(title: String, subtitle: Option<String>, cx: &Context<ShellView>) -> Div {
    let border = cx.theme().border;
    let card_bg = cx.theme().secondary.opacity(0.35);
    let muted = cx.theme().muted_foreground;

    v_flex()
        .w_full()
        .p_4()
        .gap_3()
        .rounded_lg()
        .bg(card_bg)
        .border_1()
        .border_color(border)
        .child(
            v_flex()
                .gap(px(2.))
                .child(Label::new(title).font_semibold())
                .when_some(subtitle, |col, sub| {
                    col.child(Label::new(sub).text_xs().text_color(muted))
                }),
        )
}

fn setting_row(
    title: impl Into<SharedString>,
    description: Option<&str>,
    control: impl IntoElement,
    cx: &Context<ShellView>,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .w_full()
        .gap_4()
        .items_center()
        .justify_between()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(Label::new(title.into()).text_sm())
                .when_some(description, |col, desc| {
                    col.child(Label::new(desc.to_string()).text_xs().text_color(muted))
                }),
        )
        .child(div().flex_none().child(control))
}

fn render_system_page(view: &ShellView, cx: &mut Context<ShellView>) -> impl IntoElement {
    let settings = &view.state.desktop.settings;
    let muted = cx.theme().muted_foreground;
    let theme_mode = settings.appearance.theme_mode;
    let light_themes = theme::registered_theme_choices(ThemeMode::Light, cx);
    let dark_themes = theme::registered_theme_choices(ThemeMode::Dark, cx);
    let active_light = settings
        .appearance
        .light_theme
        .clone()
        .unwrap_or_else(|| "Default Light".to_string());
    let active_dark = settings
        .appearance
        .dark_theme
        .clone()
        .unwrap_or_else(|| "Default Dark".to_string());
    let border = cx.theme().border;
    let themes_dir_path = PathBuf::from(&view.state.themes_dir_display);
    let language = settings.language;
    let selected_backend = settings.backend.backend_type;
    let log_level = settings.logging.backend_level;
    let sub_interval = settings.subscription_update_interval_secs;
    let geo_interval = settings.geodata_update_interval_secs;

    let selected_detected = view
        .state
        .detected_backends
        .iter()
        .find(|b| b.backend_type == selected_backend);
    let install_hint = if selected_detected.is_none() {
        Some(install_guidance(selected_backend).to_string())
    } else {
        None
    };

    v_flex()
        .w_full()
        .gap_4()
        // Appearance & Theming
        .child(
            section_card(
                tr("Appearance & Theme"),
                Some(format!(
                    "{}: {}",
                    tr("Custom themes directory (Zed/GPUI JSON)"),
                    view.state.themes_dir_display
                )),
                cx,
            )
            .child(setting_row(
                tr("Color Scheme"),
                Some("Follow desktop portal preference or pin Light / Dark"),
                h_flex()
                    .gap_1()
                    .children(ThemePreference::ALL.into_iter().map(|pref| {
                        let label = match pref {
                            ThemePreference::System => tr("System"),
                            ThemePreference::Light => tr("Light"),
                            ThemePreference::Dark => tr("Dark"),
                        };
                        Button::new(("pref-theme-mode", pref as usize))
                            .small()
                            .when(pref == theme_mode, |b| b.primary())
                            .when(pref != theme_mode, |b| b.ghost())
                            .label(label)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let mut next = this.state.desktop.settings.clone();
                                next.appearance.theme_mode = pref;
                                this.commit_settings(next, window, cx);
                            }))
                    })),
                cx,
            ))
            .when(!light_themes.is_empty(), |card| {
                card.child(setting_row(
                    tr("Light Theme"),
                    Some("Used in Light mode and when System reports a light desktop"),
                    h_flex().gap_1().flex_wrap().children(
                        light_themes.into_iter().enumerate().map(|(idx, choice)| {
                            let selected = active_light == choice.name;
                            let name_for_cb = choice.name.clone();
                            Button::new(("pref-light-theme", idx))
                                .xsmall()
                                .when(selected, |b| b.primary())
                                .when(!selected, |b| b.ghost())
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .child(
                                            div()
                                                .size(px(10.))
                                                .rounded_full()
                                                .bg(choice.background)
                                                .border_1()
                                                .border_color(border),
                                        )
                                        .child(
                                            div()
                                                .size(px(10.))
                                                .rounded_full()
                                                .bg(choice.secondary)
                                                .border_1()
                                                .border_color(border),
                                        )
                                        .child(
                                            div().size(px(10.)).rounded_full().bg(choice.primary),
                                        )
                                        .child(Label::new(choice.name).text_xs()),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.appearance.light_theme = Some(name_for_cb.clone());
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                ))
            })
            .when(!dark_themes.is_empty(), |card| {
                card.child(setting_row(
                    tr("Dark Theme"),
                    Some("Used in Dark mode and when System reports a dark desktop"),
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .children(dark_themes.into_iter().enumerate().map(|(idx, choice)| {
                            let selected = active_dark == choice.name;
                            let name_for_cb = choice.name.clone();
                            Button::new(("pref-dark-theme", idx))
                                .xsmall()
                                .when(selected, |b| b.primary())
                                .when(!selected, |b| b.ghost())
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .child(
                                            div()
                                                .size(px(10.))
                                                .rounded_full()
                                                .bg(choice.background)
                                                .border_1()
                                                .border_color(border),
                                        )
                                        .child(
                                            div()
                                                .size(px(10.))
                                                .rounded_full()
                                                .bg(choice.secondary)
                                                .border_1()
                                                .border_color(border),
                                        )
                                        .child(
                                            div().size(px(10.)).rounded_full().bg(choice.primary),
                                        )
                                        .child(Label::new(choice.name).text_xs()),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.appearance.dark_theme = Some(name_for_cb.clone());
                                    this.commit_settings(next, window, cx);
                                }))
                        })),
                    cx,
                ))
            })
            .child(setting_row(
                tr("Custom Theme Files"),
                Some("Drop Zed/GPUI JSON theme files here for instant hot-reload"),
                Button::new("pref-open-themes-dir")
                    .ghost()
                    .small()
                    .icon(IconName::FolderOpen)
                    .label(tr("Open Themes Folder"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        match theme::open_user_themes_dir(&themes_dir_path) {
                            Ok(()) => {
                                this.state.preferences_error = None;
                                this.state.preferences_feedback = Some(format!(
                                    "{}: {}",
                                    tr("Opened themes directory"),
                                    themes_dir_path.display()
                                ));
                            }
                            Err(err) => {
                                this.state.preferences_error = Some(err);
                            }
                        }
                        cx.notify();
                    })),
                cx,
            )),
        )
        // Language & Backend
        .child(
            section_card(tr("Backend & Language"), None, cx)
                .child(setting_row(
                    tr("Language"),
                    Some("Restart app to reload all translated strings"),
                    h_flex().gap_1().children(
                        [
                            (Language::English, "English"),
                            (Language::Russian, "Русский"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (lang, label))| {
                            Button::new(("pref-lang", idx))
                                .small()
                                .when(lang == language, |b| b.primary())
                                .when(lang != language, |b| b.ghost())
                                .label(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.language = lang;
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                ))
                .child(setting_row(
                    tr("Proxy Backend"),
                    None,
                    h_flex().gap_1().children(
                        [
                            (BackendType::Xray, "Xray"),
                            (BackendType::SingBox, "sing-box"),
                            (BackendType::V2ray, "V2Ray"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (bt, label))| {
                            let version = view
                                .state
                                .detected_backends
                                .iter()
                                .find(|b| b.backend_type == bt)
                                .and_then(|b| b.version.clone());
                            let caption = match version {
                                Some(v) => format!("{label} ({v})"),
                                None => label.to_string(),
                            };
                            Button::new(("pref-backend", idx))
                                .small()
                                .when(bt == selected_backend, |b| b.primary())
                                .when(bt != selected_backend, |b| b.ghost())
                                .label(caption)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.backend.backend_type = bt;
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                ))
                .when_some(install_hint, |card, hint| {
                    card.child(
                        Label::new(format!("{}: {hint}", tr("Backend not found on PATH")))
                            .text_xs()
                            .text_color(muted),
                    )
                })
                .child(setting_row(
                    tr("Custom Binary Path"),
                    Some("Override PATH detection for the selected backend"),
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .w(px(280.))
                                .child(Input::new(&view.inputs.custom_binary_path)),
                        )
                        .child(
                            Button::new("pref-apply-binary-path")
                                .small()
                                .label(tr("Save"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let raw = this
                                        .inputs
                                        .custom_binary_path
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_string();
                                    let mut next = this.state.desktop.settings.clone();
                                    next.backend.binary_path = if raw.is_empty() {
                                        None
                                    } else {
                                        Some(PathBuf::from(raw))
                                    };
                                    this.state.preferences_feedback = Some(tr("Binary path saved"));
                                    this.commit_settings(next, window, cx);
                                })),
                        ),
                    cx,
                ))
                .child(setting_row(
                    tr("Config Output Directory"),
                    Some("Optional directory where generated backend JSON files are written"),
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .w(px(280.))
                                .child(Input::new(&view.inputs.config_output_dir)),
                        )
                        .child(
                            Button::new("pref-apply-config-dir")
                                .small()
                                .label(tr("Save"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let raw = this
                                        .inputs
                                        .config_output_dir
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_string();
                                    let mut next = this.state.desktop.settings.clone();
                                    next.backend.config_output_dir = if raw.is_empty() {
                                        None
                                    } else {
                                        Some(PathBuf::from(raw))
                                    };
                                    this.state.preferences_feedback =
                                        Some(tr("Config output directory saved"));
                                    this.commit_settings(next, window, cx);
                                })),
                        ),
                    cx,
                )),
        )
        // Desktop & Auto-update
        .child(
            section_card(tr("Desktop & Updates"), None, cx)
                .child(setting_row(
                    tr("Minimize to Tray"),
                    Some("Closing the window hides it when a StatusNotifier tray host is active"),
                    Switch::new("pref-minimize-tray")
                        .checked(settings.minimize_to_tray)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.minimize_to_tray = !next.minimize_to_tray;
                            this.state.lifecycle.minimize_to_tray = next.minimize_to_tray;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Desktop Notifications"),
                    Some("Notify on connect, disconnect, and error state transitions"),
                    Switch::new("pref-notifications")
                        .checked(settings.notifications_enabled)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.notifications_enabled = !next.notifications_enabled;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Auto-update Subscriptions"),
                    None,
                    h_flex()
                        .gap_2()
                        .items_center()
                        .children(
                            [
                                (3600_u64, "1h"),
                                (21600, "6h"),
                                (43200, "12h"),
                                (86400, "24h"),
                            ]
                            .into_iter()
                            .enumerate()
                            .map(|(idx, (secs, lbl))| {
                                Button::new(("pref-sub-interval", idx))
                                    .xsmall()
                                    .when(sub_interval == secs, |b| b.primary())
                                    .when(sub_interval != secs, |b| b.ghost())
                                    .label(lbl)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let mut next = this.state.desktop.settings.clone();
                                        next.subscription_update_interval_secs = secs;
                                        this.commit_settings(next, window, cx);
                                    }))
                            }),
                        )
                        .child(
                            Switch::new("pref-auto-update-subs")
                                .checked(settings.auto_update_subscriptions)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.auto_update_subscriptions =
                                        !next.auto_update_subscriptions;
                                    this.commit_settings(next, window, cx);
                                })),
                        ),
                    cx,
                ))
                .child(setting_row(
                    tr("Auto-update Geodata"),
                    None,
                    h_flex()
                        .gap_2()
                        .items_center()
                        .children(
                            [(86400_u64, "24h"), (604800, "7d"), (2592000, "30d")]
                                .into_iter()
                                .enumerate()
                                .map(|(idx, (secs, lbl))| {
                                    Button::new(("pref-geo-interval", idx))
                                        .xsmall()
                                        .when(geo_interval == secs, |b| b.primary())
                                        .when(geo_interval != secs, |b| b.ghost())
                                        .label(lbl)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let mut next = this.state.desktop.settings.clone();
                                            next.geodata_update_interval_secs = secs;
                                            this.commit_settings(next, window, cx);
                                        }))
                                }),
                        )
                        .child(
                            Switch::new("pref-auto-update-geo")
                                .checked(settings.auto_update_geodata)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.auto_update_geodata = !next.auto_update_geodata;
                                    this.commit_settings(next, window, cx);
                                })),
                        ),
                    cx,
                )),
        )
        // Logging & Maintenance
        .child(
            section_card(tr("Logging & Maintenance"), None, cx)
                .child(setting_row(
                    tr("Backend Log Level"),
                    None,
                    h_flex()
                        .gap_1()
                        .children(BackendLogLevel::ALL.into_iter().enumerate().map(
                            |(idx, lvl)| {
                                Button::new(("pref-log-level", idx))
                                    .small()
                                    .when(lvl == log_level, |b| b.primary())
                                    .when(lvl != log_level, |b| b.ghost())
                                    .label(lvl.as_str())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let mut next = this.state.desktop.settings.clone();
                                        next.logging.backend_level = lvl;
                                        this.commit_settings(next, window, cx);
                                    }))
                            },
                        )),
                    cx,
                ))
                .child(setting_row(
                    tr("Connection Access Log"),
                    Some("Log per-connection routing decisions in xray/v2ray"),
                    Switch::new("pref-conn-log")
                        .checked(settings.logging.connection_log)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.logging.connection_log = !next.logging.connection_log;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Reset Settings"),
                    Some("Restore default settings.toml (keeps subscriptions and routing rules)"),
                    Button::new("pref-reset-defaults")
                        .danger()
                        .small()
                        .label(tr("Reset to Defaults"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            let fresh = AppSettings {
                                onboarding_complete: true,
                                ..Default::default()
                            };
                            this.inputs.sync_from_settings(&fresh, window, cx);
                            this.state.preferences_feedback =
                                Some(tr("Settings reset to defaults"));
                            this.commit_settings(fresh, window, cx);
                        })),
                    cx,
                )),
        )
}

fn render_network_page(view: &ShellView, cx: &mut Context<ShellView>) -> impl IntoElement {
    let settings = &view.state.desktop.settings;
    let strategy = settings.auto_resolve_strategy;

    v_flex()
        .w_full()
        .gap_4()
        .child(
            section_card(tr("Local Proxy Listeners"), None, cx)
                .child(setting_row(
                    tr("Listen Address"),
                    Some("IPv4/IPv6 literal (e.g. 127.0.0.1 or 0.0.0.0)"),
                    div()
                        .w(px(200.))
                        .child(Input::new(&view.inputs.listen_address)),
                    cx,
                ))
                .child(setting_row(
                    tr("SOCKS5 Port"),
                    None,
                    div().w(px(140.)).child(Input::new(&view.inputs.socks_port)),
                    cx,
                ))
                .child(setting_row(
                    tr("HTTP Port"),
                    None,
                    div().w(px(140.)).child(Input::new(&view.inputs.http_port)),
                    cx,
                ))
                .child(setting_row(
                    tr("Idle Timeout / Keepalive / WS Heartbeat (s)"),
                    Some("Seconds; 0 disables WS heartbeat"),
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .w(px(80.))
                                .child(Input::new(&view.inputs.idle_timeout)),
                        )
                        .child(
                            div()
                                .w(px(80.))
                                .child(Input::new(&view.inputs.tcp_keepalive)),
                        )
                        .child(
                            div()
                                .w(px(80.))
                                .child(Input::new(&view.inputs.ws_heartbeat)),
                        ),
                    cx,
                ))
                .child(
                    h_flex().w_full().justify_end().child(
                        Button::new("pref-apply-network")
                            .primary()
                            .small()
                            .label(tr("Apply Network Settings"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let listen = this
                                    .inputs
                                    .listen_address
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .to_string();
                                if let Err(err) = AppSettings::validate_listen_address(&listen) {
                                    this.state.preferences_error = Some(err.to_string());
                                    this.state.preferences_feedback = None;
                                    cx.notify();
                                    return;
                                }
                                let Ok(socks) = this
                                    .inputs
                                    .socks_port
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .parse::<u16>()
                                else {
                                    this.state.preferences_error =
                                        Some(tr("SOCKS port must be 1..=65535"));
                                    cx.notify();
                                    return;
                                };
                                let Ok(http) =
                                    this.inputs.http_port.read(cx).value().trim().parse::<u16>()
                                else {
                                    this.state.preferences_error =
                                        Some(tr("HTTP port must be 1..=65535"));
                                    cx.notify();
                                    return;
                                };
                                if socks == 0 || http == 0 || socks == http {
                                    this.state.preferences_error = Some(tr(
                                        "SOCKS and HTTP ports must be non-zero and distinct",
                                    ));
                                    cx.notify();
                                    return;
                                }
                                let Ok(idle) = this
                                    .inputs
                                    .idle_timeout
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .parse::<u32>()
                                else {
                                    this.state.preferences_error =
                                        Some(tr("Idle timeout must be a valid integer"));
                                    cx.notify();
                                    return;
                                };
                                let Ok(keepalive) = this
                                    .inputs
                                    .tcp_keepalive
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .parse::<u32>()
                                else {
                                    this.state.preferences_error =
                                        Some(tr("TCP keepalive must be a valid integer"));
                                    cx.notify();
                                    return;
                                };
                                let Ok(ws_hb) = this
                                    .inputs
                                    .ws_heartbeat
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .parse::<u32>()
                                else {
                                    this.state.preferences_error =
                                        Some(tr("WS heartbeat must be a valid integer"));
                                    cx.notify();
                                    return;
                                };

                                let mut next = this.state.desktop.settings.clone();
                                next.listen_address = listen;
                                next.socks_port = socks;
                                next.http_port = http;
                                next.idle_timeout_secs = idle;
                                next.tcp_keepalive_secs = keepalive;
                                next.ws_heartbeat_secs = ws_hb;
                                if let Err(err) = next.validate_tcp_keepalive() {
                                    this.state.preferences_error = Some(err.to_string());
                                    cx.notify();
                                    return;
                                }
                                this.state.preferences_error = None;
                                this.state.preferences_feedback =
                                    Some(tr("Network settings saved"));
                                this.commit_settings(next, window, cx);
                            })),
                    ),
                ),
        )
        .child(
            section_card(tr("Node Selection & Health"), None, cx)
                .child(setting_row(
                    tr("Auto-Resolve Strategy"),
                    None,
                    h_flex().gap_1().children(
                        [
                            (AutoResolveStrategy::ListOrder, "List Order"),
                            (AutoResolveStrategy::LowestLatency, "Lowest Latency"),
                            (AutoResolveStrategy::Random, "Random"),
                            (AutoResolveStrategy::LastSuccessful, "Last Successful"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (st, label))| {
                            Button::new(("pref-resolve-strategy", idx))
                                .xsmall()
                                .when(st == strategy, |b| b.primary())
                                .when(st != strategy, |b| b.ghost())
                                .label(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.auto_resolve_strategy = st;
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                ))
                .child(setting_row(
                    tr("Connection Health Check"),
                    Some("Periodically probe proxy liveness while connected"),
                    Switch::new("pref-health-enabled")
                        .checked(settings.health_check.enabled)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.health_check.enabled = !next.health_check.enabled;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Automatic Failover"),
                    Some("Switch to the next candidate node when health checks fail"),
                    Switch::new("pref-health-failover")
                        .checked(settings.health_check.failover)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.health_check.failover = !next.health_check.failover;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                )),
        )
        .child(
            section_card(tr("Real Delay Probe"), None, cx)
                .child(setting_row(
                    tr("Enable Real Delay"),
                    Some("Measure end-to-end HTTP delay through an ephemeral backend"),
                    Switch::new("pref-real-delay-enabled")
                        .checked(settings.real_delay.enabled)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.real_delay.enabled = !next.real_delay.enabled;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Prefer Real Delay for Lowest Latency"),
                    None,
                    Switch::new("pref-real-delay-lowest")
                        .checked(settings.real_delay.use_for_lowest_latency)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.real_delay.use_for_lowest_latency =
                                !next.real_delay.use_for_lowest_latency;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Test URL & Timeout (ms)"),
                    None,
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .w(px(240.))
                                .child(Input::new(&view.inputs.real_delay_url)),
                        )
                        .child(
                            div()
                                .w(px(80.))
                                .child(Input::new(&view.inputs.real_delay_timeout)),
                        )
                        .child(
                            Button::new("pref-apply-real-delay")
                                .small()
                                .label(tr("Save"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let url = this
                                        .inputs
                                        .real_delay_url
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_string();
                                    let Ok(timeout) = this
                                        .inputs
                                        .real_delay_timeout
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .parse::<u32>()
                                    else {
                                        this.state.preferences_error =
                                            Some(tr("Timeout must be a positive integer (ms)"));
                                        cx.notify();
                                        return;
                                    };
                                    let mut next = this.state.desktop.settings.clone();
                                    next.real_delay.test_url = url;
                                    next.real_delay.timeout_ms = timeout.max(500);
                                    this.state.preferences_error = None;
                                    this.state.preferences_feedback =
                                        Some(tr("Real Delay settings saved"));
                                    this.commit_settings(next, window, cx);
                                })),
                        ),
                    cx,
                )),
        )
}

fn render_routing_page(view: &ShellView, cx: &mut Context<ShellView>) -> impl IntoElement {
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let match_kind = view.state.add_rule_match_kind;
    let action_kind = view.state.add_rule_action;
    let rules = view.state.routing_rules.rules();
    let rule_count = rules.len();
    let detour_targets: Vec<(Option<ConnectionNodeRef>, String)> = {
        let mut list = vec![(None, tr("via: Default"))];
        for manual in &view.state.manual_nodes {
            if manual.enabled {
                let label = manual.node.remark().unwrap_or("Manual Node").to_string();
                list.push((
                    Some(ConnectionNodeRef::Manual { node_id: manual.id }),
                    format!("via: {label}"),
                ));
            }
        }
        for sub in &view.state.subscriptions {
            if !sub.enabled {
                continue;
            }
            for node in &sub.nodes {
                if node.enabled {
                    let label = node.node.remark().unwrap_or("Node");
                    list.push((
                        Some(ConnectionNodeRef::Subscription {
                            subscription_id: sub.id,
                            node_id: node.id,
                        }),
                        format!("via: {} / {}", sub.name, label),
                    ));
                }
            }
        }
        list
    };

    let mut rules_card = section_card(
        format!("{} ({})", tr("Routing Rules"), rule_count),
        Some(tr("Rules are evaluated top-to-bottom; first match wins.")),
        cx,
    );

    if rules.is_empty() {
        rules_card = rules_card.child(
            Label::new(tr(
                "No routing rules configured. Apply a preset or add a rule above.",
            ))
            .text_sm()
            .text_color(muted),
        );
    } else {
        for (idx, rule) in rules.iter().enumerate() {
            let rule_id = rule.id;
            let match_desc = format_rule_match(&rule.match_condition);
            let action_label = match rule.action {
                RuleAction::Proxy => "Proxy",
                RuleAction::Direct => "Direct",
                RuleAction::Block => "Block",
            };
            let is_proxy_rule = rule.action == RuleAction::Proxy;
            let via_label = detour_targets
                .iter()
                .find(|(target, _)| *target == rule.via_node)
                .map(|(_, lbl)| lbl.clone())
                .unwrap_or_else(|| {
                    if rule.via_node.is_some() {
                        tr("via: Missing node")
                    } else {
                        tr("via: Default")
                    }
                });
            let next_via = {
                let pos = detour_targets
                    .iter()
                    .position(|(target, _)| *target == rule.via_node);
                let next_idx = match pos {
                    Some(i) => (i + 1) % detour_targets.len(),
                    None => 0,
                };
                detour_targets[next_idx].0
            };
            rules_card = rules_card.child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new(("rule-action-cycle", rule_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .label(action_label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(r) = this
                                            .state
                                            .routing_rules
                                            .rules_mut()
                                            .iter_mut()
                                            .find(|r| r.id == rule_id)
                                        {
                                            r.action = match r.action {
                                                RuleAction::Proxy => RuleAction::Direct,
                                                RuleAction::Direct => RuleAction::Block,
                                                RuleAction::Block => RuleAction::Proxy,
                                            };
                                            if r.action != RuleAction::Proxy {
                                                r.via_node = None;
                                            }
                                            (this.callbacks.on_save_routing_rules)(&mut this.state);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .when(is_proxy_rule && detour_targets.len() > 1, |row| {
                                row.child(
                                    Button::new(("rule-via-cycle", rule_id.as_u128() as u64))
                                        .ghost()
                                        .xsmall()
                                        .label(via_label)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(r) = this
                                                .state
                                                .routing_rules
                                                .rules_mut()
                                                .iter_mut()
                                                .find(|r| r.id == rule_id)
                                            {
                                                r.via_node = next_via;
                                                (this.callbacks.on_save_routing_rules)(
                                                    &mut this.state,
                                                );
                                                cx.notify();
                                            }
                                        })),
                                )
                            })
                            .child(Label::new(match_desc).text_sm()),
                    )
                    .child(
                        h_flex()
                            .flex_none()
                            .gap_1()
                            .items_center()
                            .child(
                                Button::new(("rule-up", rule_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ArrowUp)
                                    .disabled(idx == 0)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.state.routing_rules.move_rule(idx, idx - 1) {
                                            (this.callbacks.on_save_routing_rules)(&mut this.state);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new(("rule-down", rule_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::ArrowDown)
                                    .disabled(idx + 1 >= rule_count)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.state.routing_rules.move_rule(idx, idx + 1) {
                                            (this.callbacks.on_save_routing_rules)(&mut this.state);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Switch::new(("rule-enable", rule_id.as_u128() as u64))
                                    .checked(rule.enabled)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(r) = this
                                            .state
                                            .routing_rules
                                            .rules_mut()
                                            .iter_mut()
                                            .find(|r| r.id == rule_id)
                                        {
                                            r.enabled = !r.enabled;
                                            (this.callbacks.on_save_routing_rules)(&mut this.state);
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new(("rule-delete", rule_id.as_u128() as u64))
                                    .ghost()
                                    .xsmall()
                                    .icon(IconName::Delete)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.state.routing_rules.remove(&rule_id).is_some() {
                                            (this.callbacks.on_save_routing_rules)(&mut this.state);
                                            cx.notify();
                                        }
                                    })),
                            ),
                    ),
            );
        }
    }

    v_flex()
        .w_full()
        .gap_4()
        .child(
            section_card(tr("Presets"), None, cx)
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .justify_between()
                        .child(
                            h_flex().gap_1().flex_wrap().children(
                                builtin_presets()
                                    .into_iter()
                                    .enumerate()
                                    .map(|(idx, preset)| {
                                        let name = preset.name.clone();
                                        Button::new(("routing-preset", idx))
                                            .small()
                                            .ghost()
                                            .label(name.clone())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.state.routing_rules.apply_preset(&preset);
                                                this.state.preferences_feedback = Some(format!(
                                                    "{}: {name}",
                                                    tr("Applied preset")
                                                ));
                                                (this.callbacks.on_save_routing_rules)(
                                                    &mut this.state,
                                                );
                                                cx.notify();
                                            }))
                                    }),
                            ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("routing-update-geodata")
                                        .ghost()
                                        .small()
                                        .icon(IconName::RefreshCw)
                                        .disabled(view.state.downloading_geodata)
                                        .label(if view.state.downloading_geodata {
                                            tr("Updating Geodata...")
                                        } else {
                                            tr("Update Geodata")
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            (this.callbacks.on_download_geodata)(&mut this.state);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("routing-reset-rules")
                                        .danger()
                                        .small()
                                        .label(tr("Clear Rules"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state.routing_rules = RoutingRuleSet::new();
                                            this.state.preferences_feedback =
                                                Some(tr("Routing rules cleared"));
                                            (this.callbacks.on_save_routing_rules)(&mut this.state);
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .when(!view.state.custom_presets.is_empty(), |card| {
                    card.child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .flex_wrap()
                            .items_center()
                            .children(view.state.custom_presets.iter().cloned().enumerate().map(
                                |(idx, preset)| {
                                    let apply_name = preset.name.clone();
                                    let del_name = preset.name.clone();
                                    h_flex()
                                        .gap_1()
                                        .items_center()
                                        .px_2()
                                        .py(px(2.))
                                        .rounded_md()
                                        .border_1()
                                        .border_color(border)
                                        .child(
                                            Button::new(("custom-preset-apply", idx))
                                                .ghost()
                                                .xsmall()
                                                .label(apply_name.clone())
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.state.routing_rules.apply_preset(&preset);
                                                    this.state.preferences_feedback =
                                                        Some(format!(
                                                            "{}: {apply_name}",
                                                            tr("Applied preset")
                                                        ));
                                                    (this.callbacks.on_save_routing_rules)(
                                                        &mut this.state,
                                                    );
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new(("custom-preset-delete", idx))
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::Delete)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    (this.callbacks.on_delete_custom_preset)(
                                                        &mut this.state,
                                                        del_name.clone(),
                                                    );
                                                    cx.notify();
                                                })),
                                        )
                                },
                            )),
                    )
                })
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&view.inputs.custom_preset_name)),
                        )
                        .child(
                            Button::new("routing-save-custom-preset")
                                .small()
                                .ghost()
                                .disabled(rule_count == 0)
                                .label(tr("Save Current as Preset"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let name = this
                                        .inputs
                                        .custom_preset_name
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .to_string();
                                    if name.is_empty() {
                                        this.state.preferences_error =
                                            Some(tr("Enter a preset name"));
                                        cx.notify();
                                        return;
                                    }
                                    (this.callbacks.on_save_custom_preset)(&mut this.state, name);
                                    this.inputs
                                        .custom_preset_name
                                        .update(cx, |s, cx| s.set_value("", window, cx));
                                    cx.notify();
                                })),
                        ),
                ),
        )
        .child(
            section_card(tr("Add Routing Rule"), None, cx)
                .child(
                    h_flex().gap_1().flex_wrap().children(
                        RuleMatchKind::ALL
                            .into_iter()
                            .enumerate()
                            .map(|(idx, kind)| {
                                Button::new(("rule-match-kind", idx))
                                    .xsmall()
                                    .when(kind == match_kind, |b| b.primary())
                                    .when(kind != match_kind, |b| b.ghost())
                                    .label(kind.label())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.state.add_rule_match_kind = kind;
                                        cx.notify();
                                    }))
                            }),
                    ),
                )
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().child(Input::new(&view.inputs.rule_value)))
                        .child(
                            h_flex().gap_1().children(
                                [
                                    (RuleAction::Proxy, "Proxy"),
                                    (RuleAction::Direct, "Direct"),
                                    (RuleAction::Block, "Block"),
                                ]
                                .into_iter()
                                .enumerate()
                                .map(|(idx, (act, lbl))| {
                                    Button::new(("rule-action-kind", idx))
                                        .xsmall()
                                        .when(act == action_kind, |b| b.primary())
                                        .when(act != action_kind, |b| b.ghost())
                                        .label(lbl)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.state.add_rule_action = act;
                                            cx.notify();
                                        }))
                                }),
                            ),
                        )
                        .child(
                            Button::new("routing-add-rule")
                                .primary()
                                .small()
                                .icon(IconName::Plus)
                                .label(tr("Add Rule"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let val =
                                        this.inputs.rule_value.read(cx).value().trim().to_string();
                                    if val.is_empty() {
                                        this.state.preferences_error =
                                            Some(tr("Enter a rule match value"));
                                        cx.notify();
                                        return;
                                    }
                                    let match_condition = match this.state.add_rule_match_kind {
                                        RuleMatchKind::Domain => RuleMatch::Domain { pattern: val },
                                        RuleMatchKind::DomainKeyword => {
                                            RuleMatch::DomainKeyword { keyword: val }
                                        }
                                        RuleMatchKind::DomainFull => {
                                            RuleMatch::DomainFull { domain: val }
                                        }
                                        RuleMatchKind::GeoSite => {
                                            RuleMatch::GeoSite { category: val }
                                        }
                                        RuleMatchKind::GeoIp => {
                                            RuleMatch::GeoIp { country_code: val }
                                        }
                                        RuleMatchKind::IpCidr => match val.parse() {
                                            Ok(cidr) => RuleMatch::IpCidr { cidr },
                                            Err(err) => {
                                                this.state.preferences_error =
                                                    Some(format!("Invalid CIDR: {err}"));
                                                cx.notify();
                                                return;
                                            }
                                        },
                                        RuleMatchKind::Protocol => {
                                            RuleMatch::Protocol { name: val }
                                        }
                                        RuleMatchKind::Port => RuleMatch::Port { spec: val },
                                        RuleMatchKind::Network => RuleMatch::Network { spec: val },
                                    };
                                    let rule = RoutingRule {
                                        id: Uuid::new_v4(),
                                        match_condition,
                                        action: this.state.add_rule_action,
                                        enabled: true,
                                        group: None,
                                        via_node: None,
                                    };
                                    match this.state.routing_rules.add_validated(rule) {
                                        Ok(()) => {
                                            this.state.preferences_error = None;
                                            this.state.preferences_feedback =
                                                Some(tr("Routing rule added"));
                                            this.inputs
                                                .rule_value
                                                .update(cx, |s, cx| s.set_value("", window, cx));
                                            (this.callbacks.on_save_routing_rules)(&mut this.state);
                                        }
                                        Err(err) => {
                                            this.state.preferences_error = Some(err.to_string());
                                        }
                                    }
                                    cx.notify();
                                })),
                        ),
                ),
        )
        .child(rules_card)
}

fn render_dns_page(view: &ShellView, cx: &mut Context<ShellView>) -> impl IntoElement {
    let settings = &view.state.desktop.settings;
    let dns = &settings.dns;
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let selected_proto = view.state.add_dns_protocol;

    let enabled_rules: Vec<RoutingRule> =
        view.state.routing_rules.enabled_rules().cloned().collect();
    let effective = effective_dns(settings.backend.backend_type, settings, &enabled_rules, &[]);

    let mut servers_card = section_card(
        format!("{} ({})", tr("DNS Servers"), dns.servers.len()),
        None,
        cx,
    );
    for (idx, server) in dns.servers.iter().enumerate() {
        let tag = server.tag.clone();
        let detour_suffix = server
            .detour
            .as_deref()
            .map(|d| format!(" (detour: {d})"))
            .unwrap_or_default();
        servers_card = servers_card.child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .child(
                    Label::new(format!(
                        "{} · {:?} · {}{detour_suffix}",
                        server.tag, server.protocol, server.address
                    ))
                    .text_sm(),
                )
                .child(
                    Button::new(("dns-server-del", idx))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Delete)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.dns.servers.retain(|s| s.tag != tag);
                            this.commit_settings(next, window, cx);
                        })),
                ),
        );
    }
    servers_card = servers_card.child(
        h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .child(
                div()
                    .w(px(120.))
                    .child(Input::new(&view.inputs.dns_server_tag)),
            )
            .child(
                h_flex().gap_1().children(
                    [
                        (DnsProtocol::Udp, "UDP"),
                        (DnsProtocol::Doh, "DoH"),
                        (DnsProtocol::Dot, "DoT"),
                        (DnsProtocol::Doq, "DoQ"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (proto, lbl))| {
                        Button::new(("dns-proto", idx))
                            .xsmall()
                            .when(proto == selected_proto, |b| b.primary())
                            .when(proto != selected_proto, |b| b.ghost())
                            .label(lbl)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.add_dns_protocol = proto;
                                cx.notify();
                            }))
                    }),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&view.inputs.dns_server_address)),
            )
            .child(
                Button::new("dns-detour-toggle")
                    .xsmall()
                    .when(view.state.add_dns_detour_direct, |b| b.primary())
                    .when(!view.state.add_dns_detour_direct, |b| b.ghost())
                    .label(if view.state.add_dns_detour_direct {
                        "direct"
                    } else {
                        "default"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.add_dns_detour_direct = !this.state.add_dns_detour_direct;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("dns-add-server")
                    .primary()
                    .small()
                    .icon(IconName::Plus)
                    .label(tr("Add"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let tag = this
                            .inputs
                            .dns_server_tag
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        let address = this
                            .inputs
                            .dns_server_address
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        if tag.is_empty() || address.is_empty() {
                            this.state.preferences_error =
                                Some(tr("Enter both DNS server tag and address"));
                            cx.notify();
                            return;
                        }
                        let mut next = this.state.desktop.settings.clone();
                        next.dns.servers.push(DnsServerConfig {
                            tag,
                            protocol: this.state.add_dns_protocol,
                            address,
                            port: None,
                            detour: this
                                .state
                                .add_dns_detour_direct
                                .then(|| "direct".to_string()),
                        });
                        this.state.preferences_error = None;
                        this.inputs
                            .dns_server_tag
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.inputs
                            .dns_server_address
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.commit_settings(next, window, cx);
                    })),
            ),
    );

    let selected_dns_rule_kind = view.state.add_dns_rule_kind;
    let mut dns_rules_card = section_card(
        format!("{} ({})", tr("DNS Rules"), dns.rules.len()),
        Some(tr(
            "Map domains or GeoSite categories to a specific DNS server tag.",
        )),
        cx,
    )
    .child(setting_row(
        tr("Use Custom DNS Rules"),
        Some("When off, automatic split-horizon DNS routing is used"),
        Switch::new("pref-dns-custom-rules")
            .checked(dns.use_custom_rules)
            .on_click(cx.listener(|this, _, window, cx| {
                let mut next = this.state.desktop.settings.clone();
                next.dns.use_custom_rules = !next.dns.use_custom_rules;
                this.commit_settings(next, window, cx);
            })),
        cx,
    ));
    for (idx, rule) in dns.rules.iter().enumerate() {
        let desc = format_dns_rule_match(&rule.match_condition);
        dns_rules_card = dns_rules_card.child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .child(Label::new(format!("{desc} → {}", rule.server_tag)).text_sm())
                .child(
                    Button::new(("dns-rule-del", idx))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Delete)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            if idx < next.dns.rules.len() {
                                next.dns.rules.remove(idx);
                                this.commit_settings(next, window, cx);
                            }
                        })),
                ),
        );
    }
    dns_rules_card = dns_rules_card
        .child(
            h_flex()
                .gap_1()
                .children(
                    DnsRuleMatchKind::ALL
                        .into_iter()
                        .enumerate()
                        .map(|(idx, kind)| {
                            Button::new(("dns-rule-kind", idx))
                                .xsmall()
                                .when(kind == selected_dns_rule_kind, |b| b.primary())
                                .when(kind != selected_dns_rule_kind, |b| b.ghost())
                                .label(kind.label())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.add_dns_rule_kind = kind;
                                    cx.notify();
                                }))
                        }),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(&view.inputs.dns_rule_value)),
                )
                .child(
                    div()
                        .w(px(160.))
                        .child(Input::new(&view.inputs.dns_rule_server)),
                )
                .child(
                    Button::new("dns-add-rule")
                        .primary()
                        .small()
                        .icon(IconName::Plus)
                        .label(tr("Add"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            let val = this
                                .inputs
                                .dns_rule_value
                                .read(cx)
                                .value()
                                .trim()
                                .to_string();
                            let server_tag = this
                                .inputs
                                .dns_rule_server
                                .read(cx)
                                .value()
                                .trim()
                                .to_string();
                            if val.is_empty() || server_tag.is_empty() {
                                this.state.preferences_error =
                                    Some(tr("Enter both DNS match value and server tag"));
                                cx.notify();
                                return;
                            }
                            let match_condition = match this.state.add_dns_rule_kind {
                                DnsRuleMatchKind::DomainSuffix => {
                                    DnsRuleMatch::DomainSuffix { suffix: val }
                                }
                                DnsRuleMatchKind::DomainKeyword => {
                                    DnsRuleMatch::DomainKeyword { keyword: val }
                                }
                                DnsRuleMatchKind::DomainFull => {
                                    DnsRuleMatch::DomainFull { domain: val }
                                }
                                DnsRuleMatchKind::GeoSite => {
                                    DnsRuleMatch::GeoSite { category: val }
                                }
                            };
                            if let Err(err) = validate_dns_rule_match(&match_condition) {
                                this.state.preferences_error = Some(err.to_string());
                                cx.notify();
                                return;
                            }
                            let mut next = this.state.desktop.settings.clone();
                            next.dns.rules.push(DnsRule {
                                match_condition,
                                server_tag,
                            });
                            this.state.preferences_error = None;
                            this.inputs
                                .dns_rule_value
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.inputs
                                .dns_rule_server
                                .update(cx, |s, cx| s.set_value("", window, cx));
                            this.commit_settings(next, window, cx);
                        })),
                ),
        );

    let dns_advanced_card = section_card(tr("FakeIP & Client Subnet"), None, cx)
        .child(setting_row(
            tr("Client Subnet (ECS)"),
            Some("Optional CIDR sent as EDNS Client Subnet"),
            div()
                .w(px(240.))
                .child(Input::new(&view.inputs.dns_client_subnet)),
            cx,
        ))
        .child(setting_row(
            tr("FakeIP IPv4 / IPv6 Ranges"),
            None,
            h_flex()
                .gap_2()
                .child(
                    div()
                        .w(px(150.))
                        .child(Input::new(&view.inputs.dns_fakeip_v4)),
                )
                .child(
                    div()
                        .w(px(150.))
                        .child(Input::new(&view.inputs.dns_fakeip_v6)),
                ),
            cx,
        ))
        .child(
            h_flex().w_full().justify_end().child(
                Button::new("dns-save-advanced")
                    .primary()
                    .small()
                    .label(tr("Save DNS Advanced"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let ecs = this
                            .inputs
                            .dns_client_subnet
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        let v4 = this
                            .inputs
                            .dns_fakeip_v4
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        let v6 = this
                            .inputs
                            .dns_fakeip_v6
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        let mut next = this.state.desktop.settings.clone();
                        next.dns.client_subnet = if ecs.is_empty() { None } else { Some(ecs) };
                        if !v4.is_empty() {
                            next.dns.fakeip.inet4_range = v4;
                        }
                        if !v6.is_empty() {
                            next.dns.fakeip.inet6_range = v6;
                        }
                        this.state.preferences_error = None;
                        this.state.preferences_feedback = Some(tr("DNS advanced settings saved"));
                        this.commit_settings(next, window, cx);
                    })),
            ),
        );

    let mut hosts_card = section_card(
        format!("{} ({})", tr("Static Host Overrides"), dns.hosts.len()),
        None,
        cx,
    );
    for (idx, host) in dns.hosts.iter().enumerate() {
        let dom = host.domain.clone();
        hosts_card = hosts_card.child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .child(Label::new(format!("{} → {}", host.domain, host.ip)).text_sm())
                .child(
                    Button::new(("dns-host-del", idx))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Delete)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.dns.hosts.retain(|h| h.domain != dom);
                            this.commit_settings(next, window, cx);
                        })),
                ),
        );
    }
    hosts_card = hosts_card.child(
        h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&view.inputs.dns_host_domain)),
            )
            .child(
                div()
                    .w(px(160.))
                    .child(Input::new(&view.inputs.dns_host_ip)),
            )
            .child(
                Button::new("dns-add-host")
                    .primary()
                    .small()
                    .icon(IconName::Plus)
                    .label(tr("Add"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let domain = this
                            .inputs
                            .dns_host_domain
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        let ip = this.inputs.dns_host_ip.read(cx).value().trim().to_string();
                        if domain.is_empty() || ip.is_empty() {
                            this.state.preferences_error =
                                Some(tr("Enter both domain and IP address"));
                            cx.notify();
                            return;
                        }
                        let mut next = this.state.desktop.settings.clone();
                        next.dns.hosts.push(HostOverride { domain, ip });
                        this.state.preferences_error = None;
                        this.inputs
                            .dns_host_domain
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.inputs
                            .dns_host_ip
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.commit_settings(next, window, cx);
                    })),
            ),
    );

    let mut effective_card = section_card(
        tr("Effective DNS Summary"),
        Some(format!(
            "Resolved for {} ({} entries)",
            settings.backend.backend_type,
            effective.entries().len()
        )),
        cx,
    );
    for entry in effective.entries().iter().take(12) {
        effective_card = effective_card.child(
            Label::new(format!(
                "• {} [{} / {} / {}]",
                entry.address(),
                entry.path().as_str(),
                entry.source().as_str(),
                entry.scope()
            ))
            .text_xs()
            .text_color(muted),
        );
    }

    v_flex()
        .w_full()
        .gap_4()
        .child(
            section_card(tr("DNS Configuration"), None, cx)
                .child(setting_row(
                    tr("Enable Custom DNS"),
                    None,
                    Switch::new("pref-dns-enabled")
                        .checked(dns.enabled)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.dns.enabled = !next.dns.enabled;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("DNS Strategy"),
                    None,
                    h_flex().gap_1().children(
                        [
                            (DnsStrategy::PreferIpv4, "Prefer IPv4"),
                            (DnsStrategy::PreferIpv6, "Prefer IPv6"),
                            (DnsStrategy::Ipv4Only, "IPv4 Only"),
                            (DnsStrategy::Ipv6Only, "IPv6 Only"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (st, lbl))| {
                            Button::new(("pref-dns-strategy", idx))
                                .xsmall()
                                .when(st == dns.strategy, |b| b.primary())
                                .when(st != dns.strategy, |b| b.ghost())
                                .label(lbl)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.dns.strategy = st;
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                ))
                .child(setting_row(
                    tr("Disable DNS Cache"),
                    None,
                    Switch::new("pref-dns-nocache")
                        .checked(dns.disable_cache)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.dns.disable_cache = !next.dns.disable_cache;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Enable FakeIP"),
                    Some("Synthetic IP pool for TUN/transparent DNS routing"),
                    Switch::new("pref-dns-fakeip")
                        .checked(dns.fakeip.enabled)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.dns.fakeip.enabled = !next.dns.fakeip.enabled;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Provider Presets"),
                    Some("Quickly populate DNS servers from a built-in provider"),
                    h_flex().gap_1().flex_wrap().children(
                        builtin_dns_presets()
                            .into_iter()
                            .enumerate()
                            .map(|(idx, preset)| {
                                let label = preset.name.to_string();
                                Button::new(("dns-preset", idx))
                                    .xsmall()
                                    .ghost()
                                    .label(label.clone())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        let mut next = this.state.desktop.settings.clone();
                                        next.dns.apply_dns_preset(&preset);
                                        this.state.preferences_feedback =
                                            Some(format!("{}: {label}", tr("Applied DNS preset")));
                                        this.commit_settings(next, window, cx);
                                    }))
                            }),
                    ),
                    cx,
                )),
        )
        .child(servers_card)
        .child(dns_rules_card)
        .child(dns_advanced_card)
        .child(hosts_card)
        .child(effective_card)
}

fn render_tun_page(view: &ShellView, cx: &mut Context<ShellView>) -> impl IntoElement {
    let settings = &view.state.desktop.settings;
    let tun = &settings.tun;
    let border = cx.theme().border;
    let ready = view.state.tun_net_admin_ready;

    let mut exclusions_card = section_card(tr("TUN Exclusions"), None, cx);
    for (idx, route) in tun.exclude_routes.iter().enumerate() {
        let r = route.clone();
        exclusions_card = exclusions_card.child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .child(Label::new(format!("CIDR: {route}")).text_sm())
                .child(
                    Button::new(("tun-ex-route-del", idx))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Delete)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.tun.exclude_routes.retain(|x| x != &r);
                            this.commit_settings(next, window, cx);
                        })),
                ),
        );
    }
    exclusions_card = exclusions_card.child(
        h_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&view.inputs.tun_exclude_route)),
            )
            .child(
                Button::new("tun-add-exclude-route")
                    .small()
                    .label(tr("Add Route"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let val = this
                            .inputs
                            .tun_exclude_route
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        if val.is_empty() {
                            return;
                        }
                        let mut next = this.state.desktop.settings.clone();
                        next.tun.exclude_routes.push(val);
                        if let Err(err) = next.tun.validate() {
                            this.state.preferences_error = Some(err.to_string());
                            cx.notify();
                            return;
                        }
                        this.state.preferences_error = None;
                        this.inputs
                            .tun_exclude_route
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.commit_settings(next, window, cx);
                    })),
            ),
    );
    for (idx, dom) in tun.exclude_domains.iter().enumerate() {
        let d = dom.clone();
        exclusions_card = exclusions_card.child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .child(Label::new(format!("Domain: {dom}")).text_sm())
                .child(
                    Button::new(("tun-ex-dom-del", idx))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Delete)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.tun.exclude_domains.retain(|x| x != &d);
                            this.commit_settings(next, window, cx);
                        })),
                ),
        );
    }
    exclusions_card = exclusions_card.child(
        h_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&view.inputs.tun_exclude_domain)),
            )
            .child(
                Button::new("tun-add-exclude-domain")
                    .small()
                    .label(tr("Add Domain"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let val = this
                            .inputs
                            .tun_exclude_domain
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        if val.is_empty() {
                            return;
                        }
                        let mut next = this.state.desktop.settings.clone();
                        next.tun.exclude_domains.push(val);
                        if let Err(err) = next.tun.validate() {
                            this.state.preferences_error = Some(err.to_string());
                            cx.notify();
                            return;
                        }
                        this.state.preferences_error = None;
                        this.inputs
                            .tun_exclude_domain
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.commit_settings(next, window, cx);
                    })),
            ),
    );

    for (idx, proc_name) in tun.exclude_processes.iter().enumerate() {
        let p = proc_name.clone();
        exclusions_card = exclusions_card.child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .child(Label::new(format!("Process: {proc_name}")).text_sm())
                .child(
                    Button::new(("tun-ex-proc-del", idx))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Delete)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.tun.exclude_processes.retain(|x| x != &p);
                            this.commit_settings(next, window, cx);
                        })),
                ),
        );
    }
    exclusions_card = exclusions_card.child(
        h_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&view.inputs.tun_exclude_process)),
            )
            .child(
                Button::new("tun-add-exclude-process")
                    .small()
                    .label(tr("Add Process"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let val = this
                            .inputs
                            .tun_exclude_process
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        if val.is_empty() {
                            return;
                        }
                        let mut next = this.state.desktop.settings.clone();
                        next.tun.exclude_processes.push(val);
                        if let Err(err) = next.tun.validate() {
                            this.state.preferences_error = Some(err.to_string());
                            cx.notify();
                            return;
                        }
                        this.state.preferences_error = None;
                        this.inputs
                            .tun_exclude_process
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.commit_settings(next, window, cx);
                    })),
            ),
    );

    v_flex()
        .w_full()
        .gap_4()
        .child(
            section_card(tr("TUN Mode & Privileges"), None, cx)
                .child(setting_row(
                    tr("CAP_NET_ADMIN Status"),
                    Some(if ready {
                        "Required capabilities detected on backend/helper"
                    } else {
                        "Grant CAP_NET_ADMIN before enabling TUN mode"
                    }),
                    Button::new("tun-grant-privs")
                        .when(!ready, |b| b.primary())
                        .when(ready, |b| b.ghost())
                        .small()
                        .label(if ready {
                            tr("Re-grant Privileges")
                        } else {
                            tr("Grant TUN Privileges")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            (this.callbacks.on_grant_privileges)(&mut this.state);
                            cx.notify();
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Enable TUN Mode"),
                    Some("Route all system traffic through the virtual interface"),
                    Switch::new("pref-tun-enabled")
                        .checked(tun.enabled)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.tun.enabled = !next.tun.enabled;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Strict Route"),
                    Some("Prevent traffic leaks outside the TUN interface"),
                    Switch::new("pref-tun-strict")
                        .checked(tun.strict_route)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.tun.strict_route = !next.tun.strict_route;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Network Stack"),
                    None,
                    h_flex().gap_1().children(
                        [
                            (TunStack::System, "System"),
                            (TunStack::Gvisor, "gVisor"),
                            (TunStack::Mixed, "Mixed"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (st, lbl))| {
                            Button::new(("pref-tun-stack", idx))
                                .xsmall()
                                .when(st == tun.stack, |b| b.primary())
                                .when(st != tun.stack, |b| b.ghost())
                                .label(lbl)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.tun.stack = st;
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                ))
                .child(setting_row(
                    tr("DNS Hijack"),
                    None,
                    h_flex().gap_1().children(
                        [
                            (DnsHijackMode::Hijack, "Hijack"),
                            (DnsHijackMode::Native, "Native"),
                            (DnsHijackMode::Disabled, "Disabled"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (mode, lbl))| {
                            Button::new(("pref-tun-dns-hijack", idx))
                                .xsmall()
                                .when(mode == tun.dns_hijack, |b| b.primary())
                                .when(mode != tun.dns_hijack, |b| b.ghost())
                                .label(lbl)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let mut next = this.state.desktop.settings.clone();
                                    next.tun.dns_hijack = mode;
                                    this.commit_settings(next, window, cx);
                                }))
                        }),
                    ),
                    cx,
                )),
        )
        .child(
            section_card(tr("Interface & Addressing"), None, cx)
                .child(setting_row(
                    tr("Interface Name & MTU"),
                    None,
                    h_flex()
                        .gap_2()
                        .child(div().w(px(140.)).child(Input::new(&view.inputs.tun_iface)))
                        .child(div().w(px(100.)).child(Input::new(&view.inputs.tun_mtu))),
                    cx,
                ))
                .child(setting_row(
                    tr("IPv4 CIDR"),
                    None,
                    div().w(px(220.)).child(Input::new(&view.inputs.tun_v4)),
                    cx,
                ))
                .child(setting_row(
                    tr("IPv6 CIDR (optional)"),
                    None,
                    div().w(px(260.)).child(Input::new(&view.inputs.tun_v6)),
                    cx,
                ))
                .child(
                    h_flex().w_full().justify_end().child(
                        Button::new("pref-apply-tun")
                            .primary()
                            .small()
                            .label(tr("Apply TUN Interface"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let iface =
                                    this.inputs.tun_iface.read(cx).value().trim().to_string();
                                let Ok(mtu) =
                                    this.inputs.tun_mtu.read(cx).value().trim().parse::<u16>()
                                else {
                                    this.state.preferences_error =
                                        Some(tr("MTU must be a valid integer"));
                                    cx.notify();
                                    return;
                                };
                                let v4 = this.inputs.tun_v4.read(cx).value().trim().to_string();
                                let v6 = this.inputs.tun_v6.read(cx).value().trim().to_string();
                                let mut next = this.state.desktop.settings.clone();
                                next.tun.interface_name = iface;
                                next.tun.mtu = mtu;
                                next.tun.address_v4 = v4;
                                next.tun.address_v6 = if v6.is_empty() { None } else { Some(v6) };
                                if let Err(err) = next.tun.validate() {
                                    this.state.preferences_error = Some(err.to_string());
                                    cx.notify();
                                    return;
                                }
                                this.state.preferences_error = None;
                                this.state.preferences_feedback = Some(tr("TUN settings saved"));
                                this.commit_settings(next, window, cx);
                            })),
                    ),
                ),
        )
        .child(exclusions_card)
        .child(
            section_card(
                tr("Run Command with Bypass"),
                Some(tr(
                    "Runs a command under v2ray-rs-bypass UID to skip xray TUN",
                )),
                cx,
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&view.inputs.bypass_command)),
                    )
                    .child(
                        Button::new("tun-run-bypass")
                            .small()
                            .icon(IconName::SquareTerminal)
                            .label(tr("Run"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                let cmd = this
                                    .inputs
                                    .bypass_command
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .to_string();
                                if !cmd.is_empty() {
                                    (this.callbacks.on_run_with_bypass)(&mut this.state, cmd);
                                    cx.notify();
                                }
                            })),
                    ),
            ),
        )
}

fn render_antidpi_page(view: &ShellView, cx: &mut Context<ShellView>) -> impl IntoElement {
    let settings = &view.state.desktop.settings;
    let antidpi = &settings.antidpi;
    let border = cx.theme().border;
    let muted = cx.theme().muted_foreground;
    let ready = view.state.antidpi_caps_ready;

    let mut strategies_card = section_card(
        format!(
            "{} ({})",
            tr("Desync Strategy Chains"),
            antidpi.strategies.len()
        ),
        Some(tr(
            "Empty list uses built-in default desync chains from v2ray-rs-antidpi.",
        )),
        cx,
    );
    if antidpi.strategies.is_empty() {
        strategies_card = strategies_card.child(
            Label::new(tr("Using built-in DEFAULT_CHAINS"))
                .text_xs()
                .text_color(muted),
        );
    } else {
        for (idx, strat) in antidpi.strategies.iter().enumerate() {
            let s = strat.clone();
            strategies_card = strategies_card.child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(border)
                    .items_center()
                    .justify_between()
                    .child(Label::new(strat.clone()).text_sm())
                    .child(
                        Button::new(("antidpi-strat-del", idx))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Delete)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let mut next = this.state.desktop.settings.clone();
                                next.antidpi.strategies.retain(|x| x != &s);
                                this.commit_settings(next, window, cx);
                            })),
                    ),
            );
        }
    }
    strategies_card = strategies_card.child(
        h_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&view.inputs.antidpi_strategy)),
            )
            .child(
                Button::new("antidpi-add-strategy")
                    .small()
                    .icon(IconName::Plus)
                    .label(tr("Add Chain"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let val = this
                            .inputs
                            .antidpi_strategy
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        if val.is_empty() {
                            return;
                        }
                        let mut next = this.state.desktop.settings.clone();
                        next.antidpi.strategies.push(val);
                        if let Err(err) = next.antidpi.validate() {
                            this.state.preferences_error = Some(err.to_string());
                            cx.notify();
                            return;
                        }
                        this.state.preferences_error = None;
                        this.inputs
                            .antidpi_strategy
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.commit_settings(next, window, cx);
                    })),
            ),
    );

    let mut domains_card = section_card(
        format!("{} ({})", tr("Anti-DPI Target Domains"), antidpi.domains.len()),
        Some(tr(
            "Inline domains (and optional hostlist file) to desync; empty matches all outbound TLS/HTTP.",
        )),
        cx,
    )
    .child(setting_row(
        tr("Hostlist File Path"),
        Some("Optional newline-separated hostlist file passed via --hosts"),
        h_flex()
            .gap_2()
            .child(
                div()
                    .w(px(260.))
                    .child(Input::new(&view.inputs.antidpi_hostlist_path)),
            )
            .child(
                Button::new("antidpi-save-hostlist")
                    .small()
                    .label(tr("Save"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let raw = this
                            .inputs
                            .antidpi_hostlist_path
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        let mut next = this.state.desktop.settings.clone();
                        next.antidpi.hostlist_path = if raw.is_empty() { None } else { Some(raw) };
                        if let Err(err) = next.antidpi.validate() {
                            this.state.preferences_error = Some(err.to_string());
                            cx.notify();
                            return;
                        }
                        this.state.preferences_error = None;
                        this.state.preferences_feedback = Some(tr("Hostlist path saved"));
                        this.commit_settings(next, window, cx);
                    })),
            ),
        cx,
    ));
    for (idx, dom) in antidpi.domains.iter().enumerate() {
        let d = dom.clone();
        domains_card = domains_card.child(
            h_flex()
                .w_full()
                .px_3()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(border)
                .items_center()
                .justify_between()
                .child(Label::new(dom.clone()).text_sm())
                .child(
                    Button::new(("antidpi-dom-del", idx))
                        .ghost()
                        .xsmall()
                        .icon(IconName::Delete)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.antidpi.domains.retain(|x| x != &d);
                            this.commit_settings(next, window, cx);
                        })),
                ),
        );
    }
    domains_card = domains_card.child(
        h_flex()
            .w_full()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&view.inputs.antidpi_domain)),
            )
            .child(
                Button::new("antidpi-add-domain")
                    .small()
                    .icon(IconName::Plus)
                    .label(tr("Add Domain"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let val = this
                            .inputs
                            .antidpi_domain
                            .read(cx)
                            .value()
                            .trim()
                            .to_string();
                        if val.is_empty() {
                            return;
                        }
                        let mut next = this.state.desktop.settings.clone();
                        next.antidpi.domains.push(val);
                        if let Err(err) = next.antidpi.validate() {
                            this.state.preferences_error = Some(err.to_string());
                            cx.notify();
                            return;
                        }
                        this.state.preferences_error = None;
                        this.inputs
                            .antidpi_domain
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        this.commit_settings(next, window, cx);
                    })),
            ),
    );

    v_flex()
        .w_full()
        .gap_4()
        .child(
            section_card(tr("Anti-DPI Engine"), None, cx)
                .child(setting_row(
                    tr("Engine Capabilities"),
                    Some(if ready {
                        "v2ray-rs-antidpi has CAP_NET_ADMIN + CAP_NET_RAW"
                    } else {
                        "Grant helper capabilities to run the NFQUEUE desync engine"
                    }),
                    Button::new("antidpi-grant-privs")
                        .when(!ready, |b| b.primary())
                        .when(ready, |b| b.ghost())
                        .small()
                        .label(tr("Grant Privileges"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            (this.callbacks.on_grant_privileges)(&mut this.state);
                            cx.notify();
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("Enable Anti-DPI"),
                    Some("Run NFQUEUE DPI circumvention alongside the proxy"),
                    Switch::new("pref-antidpi-enabled")
                        .checked(antidpi.enabled)
                        .on_click(cx.listener(|this, _, window, cx| {
                            let mut next = this.state.desktop.settings.clone();
                            next.antidpi.enabled = !next.antidpi.enabled;
                            this.commit_settings(next, window, cx);
                        })),
                    cx,
                ))
                .child(setting_row(
                    tr("NFQUEUE Number"),
                    None,
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .w(px(120.))
                                .child(Input::new(&view.inputs.antidpi_queue)),
                        )
                        .child(
                            Button::new("antidpi-save-queue")
                                .small()
                                .label(tr("Save"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let Ok(q) = this
                                        .inputs
                                        .antidpi_queue
                                        .read(cx)
                                        .value()
                                        .trim()
                                        .parse::<u16>()
                                    else {
                                        this.state.preferences_error =
                                            Some(tr("Queue number must be 0..=65535"));
                                        cx.notify();
                                        return;
                                    };
                                    let mut next = this.state.desktop.settings.clone();
                                    next.antidpi.queue = q;
                                    this.state.preferences_error = None;
                                    this.state.preferences_feedback =
                                        Some(tr("Anti-DPI queue saved"));
                                    this.commit_settings(next, window, cx);
                                })),
                        ),
                    cx,
                )),
        )
        .child(strategies_card)
        .child(domains_card)
}

fn format_dns_rule_match(cond: &DnsRuleMatch) -> String {
    match cond {
        DnsRuleMatch::GeoSite { category } => format!("GeoSite: {category}"),
        DnsRuleMatch::DomainSuffix { suffix } => format!("Suffix: {suffix}"),
        DnsRuleMatch::DomainKeyword { keyword } => format!("Keyword: {keyword}"),
        DnsRuleMatch::DomainFull { domain } => format!("Full: {domain}"),
    }
}

fn format_rule_match(cond: &RuleMatch) -> String {
    match cond {
        RuleMatch::GeoIp { country_code } => format!("GeoIP: {country_code}"),
        RuleMatch::GeoSite { category } => format!("GeoSite: {category}"),
        RuleMatch::Domain { pattern } => format!("Domain: {pattern}"),
        RuleMatch::DomainKeyword { keyword } => format!("Keyword: {keyword}"),
        RuleMatch::DomainFull { domain } => format!("Full: {domain}"),
        RuleMatch::IpCidr { cidr } => format!("CIDR: {cidr}"),
        RuleMatch::Protocol { name } => format!("Protocol: {name}"),
        RuleMatch::Port { spec } => format!("Port: {spec}"),
        RuleMatch::Network { spec } => format!("Network: {spec}"),
    }
}
