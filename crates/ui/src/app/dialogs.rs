use super::*;
/// Confirmed escape hatch for leftover TUN state the ownership checks refuse
/// to touch: the elevated helper force-removes the device and its routing
/// rules. Runs only on the explicit "recover" response.
pub(super) fn show_recover_tun_dialog(
    window: &adw::ApplicationWindow,
    iface: &str,
    sender: &ComponentSender<App>,
) {
    let sender = sender.clone();
    let dialog = adw::AlertDialog::builder()
        .heading("Recover TUN routes")
        .body(format!(
            "Force-remove the TUN device {iface}, its routing rules, and the \
             routing reservation? Use this only when no v2ray-rs tunnel is active."
        ))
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
