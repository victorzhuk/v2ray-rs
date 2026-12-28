use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct SocketDiscovery {
    pub explicit: Option<PathBuf>,
    pub env: Option<OsString>,
    pub system_socket: PathBuf,
    pub production_profile: bool,
    pub directory_overrides: bool,
    pub user_socket: PathBuf,
}

pub fn resolve_socket(input: &SocketDiscovery) -> PathBuf {
    if let Some(explicit) = &input.explicit {
        return explicit.clone();
    }
    if let Some(env) = &input.env {
        if !env.is_empty() {
            return PathBuf::from(env);
        }
    }
    if input.production_profile && !input.directory_overrides {
        match std::fs::metadata(&input.system_socket) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return input.system_socket.clone(),
        }
    }
    input.user_socket.clone()
}
