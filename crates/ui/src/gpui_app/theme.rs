//! GPUI appearance and theming integration.
//!
//! Resolves `AppearanceSettings` against the live desktop color-scheme
//! (`xdg-desktop-portal` via GPUI `WindowAppearance`, plus Linux `GTK_THEME` /
//! `gsettings` / `gtk-3.0/settings.ini` fallbacks when a minimal WM has no
//! portal preference) and watches `<config_dir>/themes` for custom JSON themes.

use gpui_kit::component::theme::{Theme, ThemeColor, ThemeMode, ThemeRegistry};
use gpui_kit::{App, Global, Hsla, SharedString, Window, WindowAppearance};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use v2ray_rs_core::models::{AppearanceSettings, ThemePreference};
use v2ray_rs_core::persistence::AppPaths;

const BUILTIN_THEMES_JSON: &str = include_str!("builtin_themes.json");

const BUILTIN_THEME_NAMES: &[&str] = &[
    "Adwaita Light",
    "Adwaita Dark",
    "Catppuccin Latte",
    "Catppuccin Mocha",
    "Tokyo Night Day",
    "Tokyo Night",
    "Nord Light",
    "Nord Dark",
];

#[derive(Default)]
struct ThemeWatcherState {
    appearance: AppearanceSettings,
    fallback_dark: bool,
    reloading: bool,
}

impl Global for ThemeWatcherState {}

fn ensure_watcher_state(cx: &mut App) {
    if !cx.has_global::<ThemeWatcherState>() {
        cx.set_global(ThemeWatcherState::default());
    }
}

fn ensure_builtin_themes_present(cx: &mut App) {
    let missing = {
        let registry = ThemeRegistry::global(cx);
        BUILTIN_THEME_NAMES
            .iter()
            .any(|name| !registry.themes().contains_key(&SharedString::from(*name)))
    };
    if missing {
        load_builtin_themes(cx);
    }
}

/// Returns `(filename, message)` pairs for theme JSON files that failed to load
/// on the most recent directory scan.
pub fn theme_load_errors(cx: &App) -> Vec<(String, String)> {
    ThemeRegistry::global(cx)
        .failed_files()
        .iter()
        .map(|err| {
            let name = err
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| err.path.display().to_string());
            (name, err.message.to_string())
        })
        .collect()
}

/// Preview swatch colors for one registered theme.
#[derive(Debug, Clone)]
pub struct ThemeChoice {
    pub name: String,
    pub background: Hsla,
    pub secondary: Hsla,
    pub primary: Hsla,
}

/// Registers the bundled curated light/dark themes into `ThemeRegistry`.
pub fn load_builtin_themes(cx: &mut App) {
    if let Err(err) = ThemeRegistry::global_mut(cx).load_themes_from_str(BUILTIN_THEMES_JSON) {
        log::warn!("failed to load built-in GPUI themes: {err}");
    }
}

/// Opens (creating if needed) the user's custom themes directory with `xdg-open`.
pub fn open_user_themes_dir(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("failed to create {}: {e}", dir.display()))?;
    }
    let mut child = Command::new("xdg-open")
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to open {}: {e}", dir.display()))?;
    let _ = std::thread::Builder::new()
        .name("reap-xdg-open".into())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

/// Directory where user-installed GPUI/Zed JSON themes live.
pub fn user_themes_dir(paths: &AppPaths) -> PathBuf {
    paths.config_dir().join("themes")
}

/// Pure resolver mapping user preference + window appearance + fallback signal
/// to a concrete `ThemeMode`.
pub fn resolve_theme_mode(
    preference: ThemePreference,
    window_appearance: WindowAppearance,
    fallback_dark: bool,
) -> ThemeMode {
    match preference {
        ThemePreference::Light => ThemeMode::Light,
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::System => match window_appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => {
                if fallback_dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                }
            }
        },
    }
}

/// Best-effort dark-mode detection for Linux desktops where
/// `xdg-desktop-portal` is absent or reports `NoPreference` (which GPUI maps to
/// `WindowAppearance::Light`). Only invoked on startup / appearance change.
pub fn detect_linux_dark_fallback() -> bool {
    if let Ok(gtk_theme) = std::env::var("GTK_THEME")
        && theme_name_implies_dark(&gtk_theme)
    {
        return true;
    }

    if let Some(scheme) = read_gsettings("org.gnome.desktop.interface", "color-scheme") {
        let lower = scheme.to_ascii_lowercase();
        if lower.contains("prefer-dark") {
            return true;
        }
        if lower.contains("prefer-light") {
            return false;
        }
    }

    if let Some(theme) = read_gsettings("org.gnome.desktop.interface", "gtk-theme")
        && theme_name_implies_dark(&theme)
    {
        return true;
    }

    if let Some(path) = gtk3_settings_ini_path()
        && gtk3_ini_prefers_dark(&path)
    {
        return true;
    }

    false
}

fn theme_name_implies_dark(name: &str) -> bool {
    let lower = name.trim().trim_matches('\'').to_ascii_lowercase();
    lower.ends_with(":dark") || lower.ends_with("-dark") || lower == "dark"
}

fn read_gsettings(schema: &str, key: &str) -> Option<String> {
    let output = Command::new("gsettings")
        .args(["get", schema, key])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn gtk3_settings_ini_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("gtk-3.0/settings.ini"));
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".config/gtk-3.0/settings.ini"))
}

fn gtk3_ini_prefers_dark(path: &Path) -> bool {
    let Ok(content) = std::fs::read_to_string(path) else {
        return false;
    };
    parse_gtk3_prefers_dark(&content)
}

fn parse_gtk3_prefers_dark(content: &str) -> bool {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if let Some((key, val)) = trimmed.split_once('=')
            && key.trim() == "gtk-application-prefer-dark-theme"
        {
            let v = val.trim().to_ascii_lowercase();
            return v == "1" || v == "true" || v == "yes";
        }
    }
    false
}

/// Lists all theme choices registered for `mode` with resolved preview swatch
/// colors (built-in defaults + curated presets + user JSON themes).
pub fn registered_theme_choices(mode: ThemeMode, cx: &App) -> Vec<ThemeChoice> {
    let registry = ThemeRegistry::global(cx);
    let base_colors = if mode.is_dark() {
        ThemeColor::dark()
    } else {
        ThemeColor::light()
    };
    let mut choices: Vec<ThemeChoice> = registry
        .themes()
        .values()
        .filter(|cfg| cfg.mode == mode)
        .map(|cfg| {
            let mut resolved = Theme::from(&*base_colors);
            resolved.apply_config(cfg);
            ThemeChoice {
                name: cfg.name.to_string(),
                background: resolved.background,
                secondary: resolved.secondary,
                primary: resolved.primary,
            }
        })
        .collect();
    choices.sort_by(|a, b| a.name.cmp(&b.name));
    choices.dedup_by(|a, b| a.name == b.name);
    choices
}

/// Applies `appearance` (mode + optional custom light/dark theme names) to the
/// global `gpui_kit::component::theme::Theme` using the cached Linux dark
/// fallback so UI calls never block on `gsettings` or disk reads.
pub fn apply_theme_preference(
    appearance: &AppearanceSettings,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    ensure_watcher_state(cx);
    let fallback_dark = {
        let state = cx.global_mut::<ThemeWatcherState>();
        state.appearance = appearance.clone();
        state.fallback_dark
    };
    apply_theme_with_fallback(appearance, fallback_dark, window, cx);
}

/// Updates the asynchronously detected Linux dark-mode fallback and re-applies
/// the active `AppearanceSettings` if System mode is selected.
pub fn set_linux_dark_fallback(fallback_dark: bool, window: Option<&mut Window>, cx: &mut App) {
    ensure_watcher_state(cx);
    let appearance = {
        let state = cx.global_mut::<ThemeWatcherState>();
        state.fallback_dark = fallback_dark;
        state.appearance.clone()
    };
    apply_theme_with_fallback(&appearance, fallback_dark, window, cx);
}

fn apply_theme_with_fallback(
    appearance: &AppearanceSettings,
    fallback_dark: bool,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    let window_appearance = window
        .as_ref()
        .map(|w| w.appearance())
        .unwrap_or_else(|| cx.window_appearance());
    let mode = resolve_theme_mode(appearance.theme_mode, window_appearance, fallback_dark);

    let (light_cfg, dark_cfg) = {
        let registry = ThemeRegistry::global(cx);
        let light = appearance
            .light_theme
            .as_deref()
            .and_then(|name| registry.themes().get(&SharedString::from(name.to_string())))
            .cloned()
            .unwrap_or_else(|| registry.default_light_theme().clone());
        let dark = appearance
            .dark_theme
            .as_deref()
            .and_then(|name| registry.themes().get(&SharedString::from(name.to_string())))
            .cloned()
            .unwrap_or_else(|| registry.default_dark_theme().clone());
        (light, dark)
    };

    if cx.has_global::<Theme>() {
        let theme = Theme::global_mut(cx);
        theme.light_theme = light_cfg;
        theme.dark_theme = dark_cfg;
    }

    Theme::change(mode, window, cx);
}

fn reapply_after_reload(cx: &mut App) {
    ensure_watcher_state(cx);
    if cx.global::<ThemeWatcherState>().reloading {
        return;
    }
    cx.global_mut::<ThemeWatcherState>().reloading = true;
    ensure_builtin_themes_present(cx);
    let (appearance, fallback_dark) = {
        let state = cx.global::<ThemeWatcherState>();
        (state.appearance.clone(), state.fallback_dark)
    };
    apply_theme_with_fallback(&appearance, fallback_dark, None, cx);
    cx.refresh_windows();
    cx.global_mut::<ThemeWatcherState>().reloading = false;
}

/// Starts watching `<config_dir>/themes` for custom JSON theme sets so user
/// themes hot-reload without restarting the app or wiping built-in themes.
pub fn init_user_theme_watcher(paths: &AppPaths, cx: &mut App) {
    ensure_watcher_state(cx);
    cx.observe_global::<ThemeRegistry>(|cx| {
        reapply_after_reload(cx);
    })
    .detach();
    let dir = user_themes_dir(paths);
    if let Err(err) = ThemeRegistry::watch_dir(dir.clone(), cx, |cx| {
        reapply_after_reload(cx);
    }) {
        log::debug!(
            "theme directory watcher unavailable ({}): {err}",
            dir.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_mode_follows_window_appearance_and_fallback() {
        assert_eq!(
            resolve_theme_mode(ThemePreference::System, WindowAppearance::Dark, false),
            ThemeMode::Dark
        );
        assert_eq!(
            resolve_theme_mode(
                ThemePreference::System,
                WindowAppearance::VibrantDark,
                false
            ),
            ThemeMode::Dark
        );
        assert_eq!(
            resolve_theme_mode(ThemePreference::System, WindowAppearance::Light, false),
            ThemeMode::Light
        );
        assert_eq!(
            resolve_theme_mode(ThemePreference::System, WindowAppearance::Light, true),
            ThemeMode::Dark
        );
    }

    #[test]
    fn explicit_light_or_dark_overrides_system() {
        assert_eq!(
            resolve_theme_mode(ThemePreference::Light, WindowAppearance::Dark, true),
            ThemeMode::Light
        );
        assert_eq!(
            resolve_theme_mode(ThemePreference::Dark, WindowAppearance::Light, false),
            ThemeMode::Dark
        );
    }

    #[test]
    fn parses_gtk3_dark_preference_and_theme_names() {
        assert!(theme_name_implies_dark("Adwaita:dark"));
        assert!(theme_name_implies_dark("'Catppuccin-Mocha-Dark'"));
        assert!(!theme_name_implies_dark("Adwaita"));

        assert!(parse_gtk3_prefers_dark(
            "[Settings]\ngtk-application-prefer-dark-theme=1\n"
        ));
        assert!(parse_gtk3_prefers_dark(
            "[Settings]\ngtk-application-prefer-dark-theme = true\n"
        ));
        assert!(!parse_gtk3_prefers_dark(
            "[Settings]\n# gtk-application-prefer-dark-theme=1\ngtk-application-prefer-dark-theme=0\n"
        ));
    }

    #[test]
    fn builtin_themes_json_parses_all_curated_pairs() {
        let parsed: gpui_kit::component::theme::ThemeSet =
            serde_json::from_str(BUILTIN_THEMES_JSON).expect("builtin_themes.json must parse");
        assert_eq!(parsed.themes.len(), 8);
        let light = parsed.themes.iter().filter(|t| !t.mode.is_dark()).count();
        let dark = parsed.themes.iter().filter(|t| t.mode.is_dark()).count();
        assert_eq!(light, 4);
        assert_eq!(dark, 4);
    }

    #[gpui_kit::test]
    fn watch_dir_reload_preserves_builtins_custom_theme_and_reports_errors(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        cx.executor().allow_parking();
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(v2ray_rs_core::profile::AppProfile::Test, tmp.path());
        let themes_dir = user_themes_dir(&paths);
        std::fs::create_dir_all(&themes_dir).unwrap();

        let mut custom_set: gpui_kit::component::theme::ThemeSet =
            serde_json::from_str(BUILTIN_THEMES_JSON).expect("builtin themes parse");
        custom_set.themes.truncate(1);
        custom_set.themes[0].name = SharedString::from("User Test Theme");
        let custom_mode = custom_set.themes[0].mode;
        let custom_json = serde_json::to_string(&custom_set).unwrap();
        std::fs::write(themes_dir.join("user-theme.json"), custom_json).unwrap();
        std::fs::write(themes_dir.join("broken.json"), "{invalid json").unwrap();

        let mut appearance = AppearanceSettings::default();
        if custom_mode.is_dark() {
            appearance.theme_mode = ThemePreference::Dark;
            appearance.dark_theme = Some("User Test Theme".to_string());
        } else {
            appearance.theme_mode = ThemePreference::Light;
            appearance.light_theme = Some("User Test Theme".to_string());
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            load_builtin_themes(cx);
            apply_theme_preference(&appearance, None, cx);
            init_user_theme_watcher(&paths, cx);
        });
        cx.run_until_parked();

        cx.update(|cx| {
            let parsed: gpui_kit::component::theme::ThemeSet =
                serde_json::from_str(BUILTIN_THEMES_JSON).expect("parse builtin_themes.json");
            let parsed_names: Vec<&str> = parsed.themes.iter().map(|t| t.name.as_ref()).collect();
            assert_eq!(parsed_names, BUILTIN_THEME_NAMES);
            let registry = ThemeRegistry::global(cx);
            for name in BUILTIN_THEME_NAMES {
                assert!(
                    registry.themes().contains_key(&SharedString::from(*name)),
                    "missing built-in theme after reload: {name}"
                );
            }
            assert!(
                registry
                    .themes()
                    .contains_key(&SharedString::from("User Test Theme")),
                "custom theme missing after reload"
            );
            let active = Theme::global(cx);
            let active_name = if custom_mode.is_dark() {
                active.dark_theme.name.as_ref()
            } else {
                active.light_theme.name.as_ref()
            };
            assert_eq!(active_name, "User Test Theme");
            let errors = theme_load_errors(cx);
            assert!(
                errors.iter().any(|(name, _)| name == "broken.json"),
                "expected broken.json load error, got {errors:?}"
            );
        });
    }
}
