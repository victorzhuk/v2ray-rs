use tokio::signal::unix::{Signal, SignalKind, signal};
use v2ray_rs_protocol::ShutdownReason;

pub struct SignalHandlers {
    sigterm: Signal,
    sigint: Signal,
    sighup: Signal,
}

pub fn register() -> Result<SignalHandlers, String> {
    let sigterm =
        signal(SignalKind::terminate()).map_err(|err| format!("install SIGTERM handler: {err}"))?;
    let sigint =
        signal(SignalKind::interrupt()).map_err(|err| format!("install SIGINT handler: {err}"))?;
    let sighup =
        signal(SignalKind::hangup()).map_err(|err| format!("install SIGHUP handler: {err}"))?;
    Ok(SignalHandlers {
        sigterm,
        sigint,
        sighup,
    })
}

impl SignalHandlers {
    pub async fn wait(mut self) -> ShutdownReason {
        tokio::select! {
            _ = self.sigterm.recv() => ShutdownReason::Signal { name: "SIGTERM".into() },
            _ = self.sigint.recv() => ShutdownReason::Signal { name: "SIGINT".into() },
            _ = self.sighup.recv() => ShutdownReason::Signal { name: "SIGHUP".into() },
        }
    }
}
