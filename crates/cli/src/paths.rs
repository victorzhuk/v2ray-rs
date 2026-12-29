use std::env;
use std::path::{Path, PathBuf};

use v2ray_rs_core::cli::PathOverrides;
use v2ray_rs_core::persistence::{AppPaths, DAEMON_SOCKET_FILE, SYSTEM_SOCKET_PARENT_DIR};
use v2ray_rs_core::profile::{AppProfile, StdEnv};
use v2ray_rs_protocol::{SocketDiscovery, resolve_socket};

use crate::Args;

#[derive(Debug)]
pub struct ResolvedPaths {
    pub paths: AppPaths,
    pub socket: PathBuf,
}

pub fn resolve(args: &Args) -> Result<ResolvedPaths, String> {
    let cli_paths = args.cli_paths();
    let profile = AppProfile::resolve(args.profile.as_deref(), &StdEnv)
        .map_err(|err| format!("invalid profile: {err}"))?;
    let overrides = PathOverrides::resolve(&cli_paths, &StdEnv);
    let user_paths = AppPaths::with_overrides(profile.clone(), &overrides)
        .map_err(|err| format!("resolve profile paths: {err}"))?;

    let system_socket = Path::new(SYSTEM_SOCKET_PARENT_DIR).join(DAEMON_SOCKET_FILE);
    let socket = resolve_socket(&SocketDiscovery {
        explicit: args.socket.clone(),
        env: env::var_os("V2RAY_RS_SOCKET"),
        system_socket: system_socket.clone(),
        production_profile: profile == AppProfile::Production,
        directory_overrides: overrides.has_directory_overrides(),
        user_socket: user_paths.daemon_socket_path().to_path_buf(),
    });

    let paths = if socket == system_socket {
        AppPaths::for_system(&PathOverrides::default())
            .map_err(|err| format!("resolve system paths: {err}"))?
    } else {
        user_paths
    };

    Ok(ResolvedPaths { paths, socket })
}
