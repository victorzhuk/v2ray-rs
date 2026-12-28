use std::path::PathBuf;

use clap::{Parser, Subcommand};
use v2ray_rs_core::cli::CliPaths;

#[derive(Debug, Parser)]
#[command(name = "v2ray-rsd", version, about = "v2ray-rs daemon")]
pub struct Args {
    #[arg(long, global = true)]
    pub system: bool,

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
    pub pid_file: Option<PathBuf>,

    #[arg(long, global = true)]
    pub log_level: Option<String>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Copy an existing user profile into the system workspace.
    ImportUserData {
        #[arg(long)]
        source_config: Option<PathBuf>,
        #[arg(long)]
        source_data: Option<PathBuf>,
        #[arg(long)]
        source_state: Option<PathBuf>,
        #[arg(long)]
        source_runtime: Option<PathBuf>,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        recover: bool,
    },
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
