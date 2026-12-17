// Packs the freshly built oxide-browser.exe into the installer, and gives the installer the Oxide icon.
use std::{env, fs, path::PathBuf};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    // make-installer.bat builds in its own target folder and says where the browser is.
    println!("cargo:rerun-if-env-changed=OXIDE_BROWSER_EXE");
    let browser = env::var_os("OXIDE_BROWSER_EXE")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("../target/release/oxide-browser.exe"));
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("payload.exe");
    println!("cargo:rerun-if-changed={}", browser.display());
    println!("cargo:rerun-if-changed=../assets/oxide.ico");
    if browser.exists() {
        fs::copy(&browser, &out).expect("copy oxide-browser.exe into the installer");
    } else {
        // Build Oxide first (cargo build --release). An empty payload makes the installer refuse to run.
        println!("cargo:warning=target/release/oxide-browser.exe not found; the installer will be empty");
        fs::write(&out, b"").unwrap();
    }
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../assets/oxide.ico")
            .set("ProductName", "Oxide Browser")
            .set("FileDescription", "Oxide Browser Setup")
            .set("CompanyName", "Oxide Browser");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icon not embedded: {e}");
        }
    }
}
