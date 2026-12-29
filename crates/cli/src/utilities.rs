use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::Subcommand;
use serde_json::Value;
use v2ray_rs_core::models::AppSettings;
use v2ray_rs_protocol::{
    ClientError, ConfigPreviewResult, DaemonClient, DaemonStatus, ErrorCode, GeodataStatus, Method,
    ProtocolError, RecoveryKind, RecoveryState, SettingsUpdateResult,
};

use crate::output::{self, CliError};
use crate::{Args, client};

const GEODATA_UPDATE_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Subcommand)]
pub enum GeodataCommand {
    /// Show geodata file status.
    Status,
    /// Download updated geodata files.
    Update,
}

#[derive(Debug, Subcommand)]
pub enum TunCommand {
    /// Recover a pending TUN or anti-DPI cleanup state.
    Recover {
        /// Confirm operator-approved TUN cleanup.
        #[arg(long)]
        operator_release: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Preview the redacted backend config for a node.
    Preview {
        /// Node selector (id, subscription/name, or unique name).
        #[arg(long)]
        node: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum SettingsCommand {
    /// Export current settings to a JSON or TOML file.
    Export {
        /// Destination file; `.json` selects JSON, other extensions use TOML.
        file: PathBuf,
    },
    /// Import settings from a JSON or TOML file.
    Import {
        /// Source file; `.json` selects JSON, other extensions use TOML.
        file: PathBuf,
        /// Retry once against the daemon's latest settings after a conflict.
        #[arg(long)]
        force: bool,
    },
}

pub async fn run_geodata(args: &Args, command: &GeodataCommand) -> Result<(), CliError> {
    match command {
        GeodataCommand::Status => geodata_status(args).await,
        GeodataCommand::Update => geodata_update(args).await,
    }
}

pub async fn run_tun(args: &Args, command: &TunCommand) -> Result<(), CliError> {
    match command {
        TunCommand::Recover { operator_release } => recover(args, *operator_release).await,
    }
}

pub async fn run_config(args: &Args, command: &ConfigCommand) -> Result<(), CliError> {
    match command {
        ConfigCommand::Preview { node } => config_preview(args, node).await,
    }
}

pub async fn run_settings(args: &Args, command: &SettingsCommand) -> Result<(), CliError> {
    match command {
        SettingsCommand::Export { file } => settings_export(args, file).await,
        SettingsCommand::Import { file, force } => settings_import(args, file, *force).await,
    }
}

async fn geodata_status(args: &Args) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let status: GeodataStatus = client.call(Method::GeodataStatus).await?;
    emit_geodata(args, &status)
}

async fn geodata_update(args: &Args) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let status: GeodataStatus = client
        .call_with_timeout(Method::GeodataRefresh, GEODATA_UPDATE_TIMEOUT)
        .await?;
    emit_geodata(args, &status)
}

fn emit_geodata(args: &Args, status: &GeodataStatus) -> Result<(), CliError> {
    let value = serde_json::to_value(status).map_err(encode_error)?;
    output::emit(args.json, value, geodata_human(status))
}

fn geodata_human(status: &GeodataStatus) -> String {
    let mut lines = vec![
        format!("geoip: {}", present_label(status.geoip_present)),
        format!("geosite: {}", present_label(status.geosite_present)),
        format!("updating: {}", status.updating),
    ];
    match &status.metadata {
        Some(metadata) => {
            lines.push(format!("last_check: {}", metadata.last_check));
            lines.push(format!(
                "geoip_version: {}",
                metadata.geoip_version.as_deref().unwrap_or("unknown")
            ));
            lines.push(format!(
                "geosite_version: {}",
                metadata.geosite_version.as_deref().unwrap_or("unknown")
            ));
        }
        None => lines.push("metadata: none".to_string()),
    }
    lines.join("\n")
}

fn present_label(present: bool) -> &'static str {
    if present { "present" } else { "missing" }
}

async fn recover(args: &Args, operator_release: bool) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let status: DaemonStatus = client.call(Method::DaemonStatus).await?;
    let expected_kind = match &status.recovery {
        RecoveryState::Clean => {
            return Err(CliError::Operation("no recovery is pending".to_string()));
        }
        RecoveryState::Pending {
            kind: RecoveryKind::Import,
            ..
        } => {
            return Err(CliError::Operation(
                "import recovery requires running v2ray-rsd import-user-data --recover".to_string(),
            ));
        }
        RecoveryState::Pending {
            kind: RecoveryKind::Tun,
            operator_action,
            ..
        } if !operator_release => {
            return Err(CliError::Usage(format!(
                "TUN cleanup is pending; pass --operator-release to proceed. operator action: {operator_action}"
            )));
        }
        RecoveryState::Pending { kind, .. } => kind.clone(),
    };

    let state: RecoveryState = client
        .call(Method::RecoverPending {
            expected_kind,
            operator_release,
        })
        .await
        .map_err(recover_error)?;
    recover_outcome(&state)?;
    let value = serde_json::to_value(&state).map_err(encode_error)?;
    output::emit(args.json, value, recovery_human(&state))
}

fn recover_outcome(state: &RecoveryState) -> Result<(), CliError> {
    match state {
        RecoveryState::Clean => Ok(()),
        RecoveryState::Pending { .. } => Err(CliError::Operation(format!(
            "recovery is still pending\n{}",
            recovery_human(state)
        ))),
    }
}

fn recovery_human(state: &RecoveryState) -> String {
    match state {
        RecoveryState::Clean => "recovery: clean".to_string(),
        RecoveryState::Pending {
            kind,
            detail,
            operator_action,
        } => format!(
            "recovery: pending ({}) {detail}\noperator_action: {operator_action}",
            recovery_kind_label(kind)
        ),
    }
}

fn recovery_kind_label(kind: &RecoveryKind) -> &'static str {
    match kind {
        RecoveryKind::Tun => "tun",
        RecoveryKind::AntiDpi => "anti_dpi",
        RecoveryKind::Import => "import",
    }
}

async fn config_preview(args: &Args, selector: &str) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let snapshot = client::snapshot(&mut client).await?;
    let node_ref = crate::select::node(&snapshot, selector)?;
    let preview: ConfigPreviewResult = client.call(Method::ConfigPreview { node_ref }).await?;
    let value: Value = serde_json::from_str(&preview.config)
        .map_err(|err| CliError::Operation(format!("decode config preview: {err}")))?;
    output::emit(args.json, value, preview.config)
}

async fn settings_export(args: &Args, file: &Path) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let snapshot = client::snapshot(&mut client).await?;
    let format = SettingsFormat::from_path(file);
    let rendered = match format {
        SettingsFormat::Json => {
            let mut text = serde_json::to_string_pretty(&snapshot.settings)
                .map_err(|err| CliError::Operation(format!("encode settings JSON: {err}")))?;
            text.push('\n');
            text
        }
        SettingsFormat::Toml => toml::to_string_pretty(&snapshot.settings)
            .map_err(|err| CliError::Operation(format!("encode settings TOML: {err}")))?,
    };
    write_settings_file(file, &rendered)?;
    let value = serde_json::json!({
        "path": file.display().to_string(),
        "format": format.label(),
        "revision": snapshot.revision,
    });
    output::emit(
        args.json,
        value,
        format!(
            "exported settings ({}) to {}",
            format.label(),
            file.display()
        ),
    )
}

async fn settings_import(args: &Args, file: &Path, force: bool) -> Result<(), CliError> {
    let contents = crate::input::read_utf8_bounded(file)
        .map_err(|err| CliError::Usage(format!("read settings file {}: {err}", file.display())))?;
    let next = parse_settings_file(file, &contents)?;
    let mut client = client::connect(args).await?;
    let snapshot = client::snapshot(&mut client).await?;
    let result = submit_settings(&mut client, snapshot.settings, next, force).await?;
    let value = serde_json::to_value(&result).map_err(encode_error)?;
    output::emit(
        args.json,
        value,
        format!("imported settings (revision {})", result.revision),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsFormat {
    Json,
    Toml,
}

impl SettingsFormat {
    fn from_path(path: &Path) -> Self {
        match path.extension().and_then(|ext| ext.to_str()) {
            Some(ext) if ext.eq_ignore_ascii_case("json") => Self::Json,
            _ => Self::Toml,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Toml => "toml",
        }
    }
}

fn parse_settings_file(path: &Path, contents: &str) -> Result<AppSettings, CliError> {
    match SettingsFormat::from_path(path) {
        SettingsFormat::Json => serde_json::from_str::<AppSettings>(contents).map_err(|err| {
            CliError::Usage(format!(
                "invalid JSON settings file {}: {err}",
                path.display()
            ))
        }),
        SettingsFormat::Toml => {
            toml::from_str::<AppSettings>(contents).map_err(|err: toml::de::Error| {
                CliError::Usage(format!(
                    "invalid TOML settings file {}: {}",
                    path.display(),
                    err.message()
                ))
            })
        }
    }
}

async fn submit_settings(
    client: &mut DaemonClient,
    expected: AppSettings,
    next: AppSettings,
    force: bool,
) -> Result<SettingsUpdateResult, CliError> {
    let request = Method::SettingsUpdate {
        expected,
        next: next.clone(),
    };
    match client.call::<SettingsUpdateResult>(request).await {
        Ok(result) => Ok(result),
        Err(error) => {
            let baseline = if force {
                match &error {
                    ClientError::Protocol(protocol) => force_baseline(protocol),
                    _ => None,
                }
            } else {
                None
            };
            match baseline {
                Some(baseline) => {
                    let request = Method::SettingsUpdate {
                        expected: baseline,
                        next,
                    };
                    client
                        .call::<SettingsUpdateResult>(request)
                        .await
                        .map_err(settings_error)
                }
                None => Err(settings_error(error)),
            }
        }
    }
}

fn settings_error(error: ClientError) -> CliError {
    match &error {
        ClientError::Protocol(ProtocolError::Remote(body))
            if body.code == ErrorCode::SettingsConflict =>
        {
            CliError::Operation(
                "settings changed since the baseline was read; re-export and retry, or pass --force"
                    .to_string(),
            )
        }
        _ => CliError::Client(error),
    }
}

fn recover_error(error: ClientError) -> CliError {
    match &error {
        // The daemon answers with this exact validation message when the
        // pending recovery cleared after the status read.
        ClientError::Protocol(ProtocolError::Remote(body))
            if body.code == ErrorCode::ValidationFailed
                && body.message == "no recovery is pending" =>
        {
            CliError::Operation("no recovery is pending".to_string())
        }
        _ => CliError::Client(error),
    }
}

pub(crate) fn force_baseline(error: &ProtocolError) -> Option<AppSettings> {
    let ProtocolError::Remote(body) = error else {
        return None;
    };
    if body.code != ErrorCode::SettingsConflict {
        return None;
    }
    let settings = body.details.get("settings")?;
    serde_json::from_value(settings.clone()).ok()
}

fn encode_error(err: serde_json::Error) -> CliError {
    CliError::Operation(format!("encode JSON output: {err}"))
}

fn write_settings_file(file: &Path, rendered: &str) -> Result<(), CliError> {
    let destination = if file
        .parent()
        .is_none_or(|parent| parent.as_os_str().is_empty())
    {
        Path::new(".").join(file)
    } else {
        file.to_path_buf()
    };
    v2ray_rs_core::fs::atomic_write(&destination, rendered.as_bytes()).map_err(|err| {
        CliError::Operation(format!("write settings file {}: {err}", file.display()))
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use v2ray_rs_protocol::ErrorBody;

    use super::*;

    #[test]
    fn force_baseline_reads_conflict_settings() {
        let settings = AppSettings {
            socks_port: 1234,
            ..AppSettings::default()
        };
        let body = ErrorBody::settings_conflict(
            serde_json::to_value(&settings).expect("encode settings"),
            9,
        );
        let error = ProtocolError::Remote(body);
        assert_eq!(force_baseline(&error), Some(settings));
    }

    #[test]
    fn force_baseline_rejects_other_errors_and_malformed_details() {
        let settings = serde_json::to_value(AppSettings::default()).expect("encode settings");
        let wrong_code = ProtocolError::Remote(ErrorBody::new(
            ErrorCode::ValidationFailed,
            "invalid",
            json!({ "settings": settings }),
        ));
        assert_eq!(force_baseline(&wrong_code), None);

        let missing = ProtocolError::Remote(ErrorBody::new(
            ErrorCode::SettingsConflict,
            "conflict",
            json!({ "revision": 3 }),
        ));
        assert_eq!(force_baseline(&missing), None);

        let malformed = ProtocolError::Remote(ErrorBody::new(
            ErrorCode::SettingsConflict,
            "conflict",
            json!({ "settings": { "version": "not-a-number" }, "revision": 3 }),
        ));
        assert_eq!(force_baseline(&malformed), None);

        assert_eq!(force_baseline(&ProtocolError::UnexpectedEof), None);
    }

    #[test]
    fn recover_outcome_requires_clean_and_preserves_guidance() {
        assert!(recover_outcome(&RecoveryState::Clean).is_ok());

        let pending = RecoveryState::Pending {
            kind: RecoveryKind::Tun,
            detail: "rules remain".to_string(),
            operator_action: "remove rules manually".to_string(),
        };
        let error = recover_outcome(&pending).expect_err("pending must fail");
        assert!(matches!(error, CliError::Operation(_)));
        let message = error.to_string();
        assert!(message.contains("rules remain"));
        assert!(message.contains("operator_action: remove rules manually"));
    }

    #[test]
    fn recover_error_maps_cleared_pending_to_exit_1() {
        let cleared = ClientError::Protocol(ProtocolError::Remote(ErrorBody::new(
            ErrorCode::ValidationFailed,
            "no recovery is pending",
            serde_json::Value::Null,
        )));
        let error = recover_error(cleared);
        assert_eq!(crate::output::exit_code_for(&error), 1);
        assert!(matches!(error, CliError::Operation(_)));

        let other = ClientError::Protocol(ProtocolError::Remote(ErrorBody::new(
            ErrorCode::ValidationFailed,
            "requested recovery target does not match the TUN journal or configured fallback",
            serde_json::Value::Null,
        )));
        let error = recover_error(other);
        assert_eq!(crate::output::exit_code_for(&error), 2);
    }

    #[test]
    fn settings_format_uses_json_extension_else_toml() {
        assert_eq!(
            SettingsFormat::from_path(Path::new("settings.json")),
            SettingsFormat::Json
        );
        assert_eq!(
            SettingsFormat::from_path(Path::new("settings.JSON")),
            SettingsFormat::Json
        );
        assert_eq!(
            SettingsFormat::from_path(Path::new("settings.toml")),
            SettingsFormat::Toml
        );
        assert_eq!(
            SettingsFormat::from_path(Path::new("settings.conf")),
            SettingsFormat::Toml
        );
    }

    #[test]
    fn write_settings_file_uses_owner_only_mode() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        write_settings_file(&path, "socks_port = 1080\n").expect("write settings");
        let mode = std::fs::metadata(&path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(
            std::fs::read_to_string(&path).expect("read settings"),
            "socks_port = 1080\n"
        );
    }

    #[test]
    fn write_settings_file_replaces_symlink_without_touching_target() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("target.toml");
        std::fs::write(&target, "unchanged\n").expect("write target");
        let link = dir.path().join("settings.toml");
        symlink(&target, &link).expect("create symlink");

        write_settings_file(&link, "socks_port = 1080\n").expect("write settings");

        assert_eq!(
            std::fs::read_to_string(&target).expect("read target"),
            "unchanged\n"
        );
        assert!(
            !std::fs::symlink_metadata(&link)
                .expect("metadata")
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_to_string(&link).expect("read settings"),
            "socks_port = 1080\n"
        );
    }

    #[test]
    fn parse_settings_error_does_not_echo_file_contents() {
        let invalid_port = "invalid-port-must-not-appear";
        let contents = format!("socks_port = '{invalid_port}\n");
        let error = parse_settings_file(Path::new("settings.toml"), &contents)
            .expect_err("invalid TOML must fail");
        assert!(matches!(error, CliError::Usage(_)));
        assert!(!error.to_string().contains(invalid_port));
    }
}
