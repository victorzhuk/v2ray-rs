mod client;
mod cmd;
mod input;
mod logs;
mod manage;
mod output;
mod paths;
mod select;
mod utilities;

use std::io::{self, Write};
use std::path::PathBuf;

use clap::{Parser, Subcommand, error::ErrorKind};
use v2ray_rs_core::cli::CliPaths;

#[derive(Debug, Parser)]
#[command(name = "v2ray-rsctl", version, about = "v2ray-rs daemon CLI client")]
pub struct Args {
    #[arg(long, global = true)]
    pub profile: Option<String>,

    #[arg(long, global = true)]
    pub config_dir: Option<PathBuf>,

    #[arg(long, global = true)]
    pub data_dir: Option<PathBuf>,

    #[arg(long, global = true)]
    pub cache_dir: Option<PathBuf>,

    #[arg(long, global = true)]
    pub runtime_dir: Option<PathBuf>,

    #[arg(long, global = true)]
    pub state_dir: Option<PathBuf>,

    #[arg(long, global = true)]
    pub socket: Option<PathBuf>,

    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Connect using the default strategy or a selected node.
    #[command(
        long_about = "Connect using the default strategy or a selected node.\n\nThe command returns once the daemon accepts the request. Poll `v2ray-rsctl status` to follow session progress."
    )]
    Connect {
        /// Node selector: UUID, sub/name, or unique node name.
        #[arg(long)]
        node: Option<String>,
    },
    /// Disconnect the active session.
    Disconnect,
    /// Show daemon and connection status.
    Status,
    /// Show backend logs from the daemon log file or follow live log batches.
    Logs {
        /// Number of trailing lines to print (defaults to 20 without --follow).
        #[arg(long)]
        tail: Option<usize>,
        /// Follow live backend log batches until interrupted.
        #[arg(long)]
        follow: bool,
    },
    /// Inspect or stop the daemon.
    Daemon {
        #[command(subcommand)]
        command: DaemonCommand,
    },
    /// Manage manual and subscription nodes.
    Node {
        #[command(subcommand)]
        command: manage::NodeCommand,
    },
    /// Manage subscriptions.
    Sub {
        #[command(subcommand)]
        command: manage::SubCommand,
    },
    /// Inspect or update geodata files.
    Geodata {
        #[command(subcommand)]
        command: utilities::GeodataCommand,
    },
    /// TUN recovery operations.
    Tun {
        #[command(subcommand)]
        command: utilities::TunCommand,
    },
    /// Configuration inspection commands.
    Config {
        #[command(subcommand)]
        command: utilities::ConfigCommand,
    },
    /// Export or import settings.
    Settings {
        #[command(subcommand)]
        command: utilities::SettingsCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum DaemonCommand {
    /// Show daemon status.
    Status,
    /// Request daemon shutdown.
    Stop,
}

impl Args {
    pub fn cli_paths(&self) -> CliPaths {
        CliPaths {
            config_dir: self.config_dir.clone(),
            data_dir: self.data_dir.clone(),
            cache_dir: self.cache_dir.clone(),
            runtime_dir: self.runtime_dir.clone(),
            state_dir: self.state_dir.clone(),
            install_icons: false,
        }
    }
}

struct ParseFailure {
    stdout: bool,
    code: i32,
    text: String,
}

fn parse_failure(err: clap::Error) -> ParseFailure {
    let text = err.to_string();
    match err.kind() {
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion => ParseFailure {
            stdout: true,
            code: 0,
            text,
        },
        _ => ParseFailure {
            stdout: false,
            code: 2,
            text: output::redact_text(&text),
        },
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args = match Args::try_parse() {
        Ok(args) => args,
        Err(err) => {
            let failure = parse_failure(err);
            if failure.stdout {
                let mut stdout = io::stdout().lock();
                let _ = stdout.write_all(failure.text.as_bytes());
                let _ = stdout.flush();
            } else {
                eprint!("{}", failure.text);
            }
            std::process::exit(failure.code);
        }
    };
    let code = match cmd::run(&args).await {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("v2ray-rsctl: {}", output::redact_text(&err.to_string()));
            output::exit_code_for(&err)
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
pub(crate) fn test_args(root: &std::path::Path, socket: &std::path::Path) -> Args {
    let dir = |name: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(&path).expect("create test directory");
        path
    };
    Args {
        profile: Some("test".into()),
        config_dir: Some(dir("config")),
        data_dir: Some(dir("data")),
        cache_dir: Some(dir("cache")),
        runtime_dir: Some(dir("run")),
        state_dir: Some(dir("state")),
        socket: Some(socket.to_path_buf()),
        json: false,
        command: Command::Status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_failure_for(argv: &[&str]) -> ParseFailure {
        let err = Args::try_parse_from(argv).expect_err("argv must be rejected");
        parse_failure(err)
    }

    #[test]
    fn clap_usage_errors_redact_user_input_and_exit_2() {
        let failure = parse_failure_for(&[
            "v2ray-rsctl",
            "https://user:secret@example.com/sub?token=abc",
        ]);
        assert!(!failure.stdout);
        assert_eq!(failure.code, 2);
        assert!(
            failure.text.contains("https://example.com"),
            "{}",
            failure.text
        );
        assert!(!failure.text.contains("user:secret"));
        assert!(!failure.text.contains("token=abc"));
    }

    #[test]
    fn clap_help_and_version_keep_stdout_and_exit_0() {
        for argv in [
            &["v2ray-rsctl", "--help"][..],
            &["v2ray-rsctl", "--version"][..],
        ] {
            let failure = parse_failure_for(argv);
            assert!(failure.stdout, "argv {argv:?}");
            assert_eq!(failure.code, 0);
            assert!(!failure.text.is_empty());
        }
    }
}
