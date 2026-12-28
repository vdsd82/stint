use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/WebKitRenderer.swift");
    println!("cargo:rustc-check-cfg=cfg(native_webkit)");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos")
        || env::var_os("HOST") != env::var_os("TARGET")
    {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let status = Command::new("swiftc")
        .args(["-O", "-module-cache-path"])
        .arg(out.join("swift-cache"))
        .args(["src/WebKitRenderer.swift", "-o"])
        .arg(out.join("stint-webkit"))
        .status()
        .expect("Install the Xcode command line tools for native WebKit snapshots");
    assert!(status.success(), "Failed to build the WebKit renderer");
    println!("cargo:rustc-cfg=native_webkit");
}
