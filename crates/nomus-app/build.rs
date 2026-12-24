//! Embeds the app icon and version details in the Windows executable.
//!
//! Explorer, the taskbar, shortcuts and `.nomus` files all take their icon from the
//! resources of `nomus.exe`; the icon set on the window at run time does not reach them.

fn main() {
    const ICON: &str = "../../assets/brand/icons/nomus.ico";
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon(ICON)
        .set("ProductName", "Nomus")
        // The name Windows shows in Task Manager and "Open with".
        .set("FileDescription", "Nomus")
        .set("CompanyName", "The Nomus contributors")
        .set("OriginalFilename", "nomus.exe");
    if let Err(e) = res.compile() {
        // A release without its icon is a bug, so do not let it build.
        panic!("cannot embed the Windows resources: {e}");
    }
}
