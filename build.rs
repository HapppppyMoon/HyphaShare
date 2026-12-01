// Embed the app icon into hyphashare.exe (Explorer, taskbar, Start menu).
// Only when building on Windows: the resource compiler is not available on Linux.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/icon.ico");
        r.compile().expect("embedding the icon failed");
    }
}
