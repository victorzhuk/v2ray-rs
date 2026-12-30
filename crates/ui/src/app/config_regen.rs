use super::*;

pub(super) fn runtime_process_active(state: &ProcessState) -> bool {
    matches!(state, ProcessState::Starting | ProcessState::Running)
}

pub(super) fn restart_banner_visible_for_state(
    restart_required: bool,
    state: &ProcessState,
) -> bool {
    restart_required && runtime_process_active(state)
}

/// Tray and resumed connect requests stay blocked while onboarding or the
/// broken-settings repair flow is active.
pub(super) fn setup_blocks_connect(show_wizard: bool, settings_load_error: Option<&str>) -> bool {
    show_wizard || settings_load_error.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_blocks_connect_during_onboarding_and_settings_repair() {
        assert!(setup_blocks_connect(true, None));
        assert!(setup_blocks_connect(false, Some("corrupt settings")));
        assert!(setup_blocks_connect(true, Some("corrupt settings")));
        assert!(!setup_blocks_connect(false, None));
    }
}
