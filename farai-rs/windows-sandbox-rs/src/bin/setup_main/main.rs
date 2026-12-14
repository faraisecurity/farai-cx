#[cfg(target_os = "windows")]
fn main() -> anyhow::Result<()> {
    farai_windows_sandbox::setup_helper_main()
}

#[cfg(not(target_os = "windows"))]
fn main() {
    panic!("farai-windows-sandbox-setup is Windows-only");
}
