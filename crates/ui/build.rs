fn main() {
    #[cfg(feature = "gtk-ui")]
    glib_build_tools::compile_resources(&["icons"], "icons.gresource.xml", "icons.gresource");
}
