use std::sync::OnceLock;

use log::{LevelFilter, Log, Metadata, Record};
use v2ray_rs_core::persistence::AppPaths;
use v2ray_rs_core::rotating_log::{DEFAULT_MAX_BYTES, RotatingFileWriter};

struct DaemonLogger {
    file: Option<RotatingFileWriter>,
}

static LOGGER: OnceLock<DaemonLogger> = OnceLock::new();

impl Log for DaemonLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let message = format!("{} {}: {}", record.level(), record.target(), record.args());
        eprintln!("{message}");
        if let Some(file) = &self.file {
            file.append(&message);
        }
    }

    fn flush(&self) {}
}

pub fn init(paths: &AppPaths, level: Option<&str>) -> Result<(), String> {
    let env_level = std::env::var("RUST_LOG").ok();
    let level = parse_level(level.or(env_level.as_deref()));
    log::set_max_level(level);

    let file =
        match RotatingFileWriter::open(paths.logs_dir().join("v2ray-rsd.log"), DEFAULT_MAX_BYTES) {
            Ok(writer) => Some(writer),
            Err(err) => {
                eprintln!("warning: open daemon log file: {err}");
                None
            }
        };

    let logger = LOGGER.get_or_init(|| DaemonLogger { file });
    if let Err(err) = log::set_logger(logger) {
        eprintln!("warning: install daemon logger: {err}");
    }
    Ok(())
}

fn parse_level(raw: Option<&str>) -> LevelFilter {
    let Some(raw) = raw else {
        return LevelFilter::Info;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return LevelFilter::Info;
    }
    let general = trimmed
        .split(',')
        .filter_map(|directive| directive.rsplit('=').next())
        .find_map(parse_single)
        .filter(|level| *level != LevelFilter::Off);
    general.unwrap_or(LevelFilter::Info)
}

fn parse_single(token: &str) -> Option<LevelFilter> {
    match token.trim().to_ascii_lowercase().as_str() {
        "off" => Some(LevelFilter::Off),
        "error" => Some(LevelFilter::Error),
        "warn" | "warning" => Some(LevelFilter::Warn),
        "info" => Some(LevelFilter::Info),
        "debug" => Some(LevelFilter::Debug),
        "trace" => Some(LevelFilter::Trace),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_levels_and_defaults_to_info() {
        assert_eq!(parse_level(Some("debug")), LevelFilter::Debug);
        assert_eq!(parse_level(Some("v2ray_rsd=warn")), LevelFilter::Warn);
        assert_eq!(parse_level(Some("garbage")), LevelFilter::Info);
        assert_eq!(parse_level(None), LevelFilter::Info);
    }
}
