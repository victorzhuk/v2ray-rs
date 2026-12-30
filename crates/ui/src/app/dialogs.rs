use super::*;
use v2ray_rs_protocol::RecoveryKind;

/// Confirmed escape hatch for leftover daemon recovery state the automatic
/// pass refuses to touch. Runs only on the explicit "recover" response.
pub(super) fn show_recover_tun_dialog(
    window: &adw::ApplicationWindow,
    kind: &RecoveryKind,
    sender: &ComponentSender<App>,
) {
    let sender = sender.clone();
    let (heading, body) = match kind {
        RecoveryKind::Tun => (
            "Recover TUN routes",
            "Force-remove the TUN device, its routing rules, and the routing \
             reservation? Use this only when no v2ray-rs tunnel is active.",
        ),
        RecoveryKind::AntiDpi => (
            "Recover anti-DPI state",
            "Force-remove leftover anti-DPI interception state? Use this only \
             when no v2ray-rs tunnel is active.",
        ),
        RecoveryKind::Import => (
            "Release leftover session state",
            "Release leftover daemon session state so a new connection can start?",
        ),
    };
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .build();

    dialog.add_response("cancel", "Cancel");
    dialog.add_response("recover", "Recover");
    dialog.set_response_appearance("recover", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");

    dialog.connect_response(None, move |_, response| {
        if response == "recover" {
            sender.input(AppMsg::RecoverTunOperator);
        }
    });

    dialog.present(Some(window));
}
