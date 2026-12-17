// Puts the Oxide icon and version details into oxide-browser.exe (what Explorer and the taskbar show).
fn main() {
    println!("cargo:rerun-if-changed=assets/oxide.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/oxide.ico")
            .set("ProductName", "Oxide Browser")
            .set("FileDescription", "Oxide Browser")
            .set("CompanyName", "Oxide Browser");
        // The icon needs the Windows SDK's resource compiler. Without it, build anyway.
        if let Err(e) = res.compile() {
            println!("cargo:warning=icon not embedded: {e}");
        }
    }
}
