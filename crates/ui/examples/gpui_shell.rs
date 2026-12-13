fn main() {
    if let Err(err) = v2ray_rs_ui::gpui_app::run_fixture_shell() {
        eprintln!("gpui_shell failed: {err}");
        std::process::exit(1);
    }
}
