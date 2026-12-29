use std::time::Duration;

use v2ray_rs_protocol::{DaemonClient, ExpectedIdentity, Method, WorkspaceSnapshot};

use crate::output::CliError;
use crate::{Args, paths};

const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(10);

pub async fn connect(args: &Args) -> Result<DaemonClient, CliError> {
    let resolved = paths::resolve(args).map_err(CliError::Usage)?;
    let expected = ExpectedIdentity::from_paths(&resolved.paths);
    DaemonClient::connect(&resolved.socket, &expected)
        .await
        .map_err(CliError::Client)
}

pub async fn snapshot(client: &mut DaemonClient) -> Result<WorkspaceSnapshot, CliError> {
    let snapshot = client.subscribe_snapshot(SNAPSHOT_TIMEOUT).await?;
    client.call::<()>(Method::Unsubscribe).await?;
    Ok(snapshot)
}
