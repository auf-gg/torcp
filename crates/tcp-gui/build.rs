//! Gives the Windows executable its icon and version information.

fn main() {
    println!("cargo:rerun-if-changed=assets/icons/shield.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icons/shield.ico").set("ProductName", "Tor Control Panel");
        if let Err(e) = resource.compile() {
            println!("cargo:warning=no icon in the executable: {e}");
        }
    }
}
