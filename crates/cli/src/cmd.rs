use v2ray_rs_protocol::{DaemonShutdownResult, DaemonStatus, Method, ProcessState, SessionStatus};

use crate::output::{self, CliError};
use crate::{Args, Command, DaemonCommand, client, logs, manage, select, utilities};

pub async fn run(args: &Args) -> Result<(), CliError> {
    match &args.command {
        Command::Connect { node } => connect(args, node.as_deref()).await,
        Command::Disconnect => disconnect(args).await,
        Command::Status => status(args).await,
        Command::Logs { tail, follow } => logs::run(args, *tail, *follow).await,
        Command::Daemon { command } => daemon(args, command).await,
        Command::Node { command } => manage::run_node(args, command).await,
        Command::Sub { command } => manage::run_sub(args, command).await,
        Command::Geodata { command } => utilities::run_geodata(args, command).await,
        Command::Tun { command } => utilities::run_tun(args, command).await,
        Command::Config { command } => utilities::run_config(args, command).await,
        Command::Settings { command } => utilities::run_settings(args, command).await,
    }
}

async fn connect(args: &Args, selector: Option<&str>) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let method = match selector {
        Some(selector) => {
            let snapshot = client::snapshot(&mut client).await?;
            let node_ref = select::node(&snapshot, selector)?;
            Method::ConnectNode { node_ref }
        }
        None => Method::Connect { target: None },
    };
    let status: SessionStatus = client.call(method).await?;
    emit_session(args, &status)
}

async fn disconnect(args: &Args) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let status: SessionStatus = client.call(Method::Disconnect).await?;
    emit_session(args, &status)
}

fn emit_session(args: &Args, status: &SessionStatus) -> Result<(), CliError> {
    let value = serde_json::to_value(status)
        .map_err(|err| CliError::Operation(format!("encode session response: {err}")))?;
    output::emit(args.json, value, session_human(status))
}

fn session_human(status: &SessionStatus) -> String {
    let mut lines = vec![format!("session: {}", process_state_label(&status.state))];
    if let Some(metadata) = &status.metadata {
        lines.push(format!(
            "node: {}/{} ({}:{})",
            metadata.source, metadata.node_name, metadata.node_address, metadata.node_port
        ));
    }
    lines.join("\n")
}

fn process_state_label(state: &ProcessState) -> String {
    match state {
        ProcessState::Stopped => "stopped".to_string(),
        ProcessState::Starting => "starting".to_string(),
        ProcessState::Running => "running".to_string(),
        ProcessState::Stopping => "stopping".to_string(),
        ProcessState::Error { message } => format!("error ({message})"),
    }
}

async fn status(args: &Args) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let status: DaemonStatus = client.call(Method::DaemonStatus).await?;
    let value = serde_json::to_value(&status)
        .map_err(|err| CliError::Operation(format!("encode status response: {err}")))?;
    output::emit(args.json, value, output::status_human(&status))
}

async fn daemon(args: &Args, command: &DaemonCommand) -> Result<(), CliError> {
    match command {
        DaemonCommand::Status => status(args).await,
        DaemonCommand::Stop => daemon_stop(args).await,
    }
}

async fn daemon_stop(args: &Args) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let result: DaemonShutdownResult = client.call(Method::DaemonShutdown).await?;
    let value = serde_json::to_value(&result)
        .map_err(|err| CliError::Operation(format!("encode shutdown response: {err}")))?;
    let human = if result.accepted {
        "shutdown requested"
    } else {
        "shutdown not accepted"
    };
    output::emit(args.json, value, human)
}
