//! What the benchmark takes from elsewhere: Lightpanda's binary, and the
//! demo site it is measured on. Each is downloaded once and kept.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use stint_net::{Client, ClientOptions, Destination, Identity, Request};

/// The Lightpanda the benchmark measures.
pub const LIGHTPANDA_VERSION: &str = "1.0.11";

const RELEASES: &str = "https://github.com/lightpanda-io/browser/releases/download";
const DEMO_ARCHIVE: &str = "https://codeload.github.com/lightpanda-io/demo/tar.gz/refs/heads/main";

/// Where Lightpanda's release is for this platform, or why there is none.
fn asset() -> Result<String, String> {
    let os = match std::env::consts::OS {
        "macos" => "macos",
        // The GNU build runs wherever the musl one does, through its static
        // V8, and on more.
        "linux" => "linux",
        other => return Err(format!("no Lightpanda release for {other}")),
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "aarch64",
        "x86_64" => "x86_64",
        other => return Err(format!("no Lightpanda release for {other}")),
    };
    Ok(format!("lightpanda-{arch}-{os}"))
}

/// The Lightpanda binary, downloaded into `cache` if it is not there.
pub fn lightpanda(cache: &Path) -> Result<PathBuf, String> {
    let path = cache
        .join("lightpanda")
        .join(LIGHTPANDA_VERSION)
        .join("lightpanda");
    if path.is_file() {
        return Ok(path);
    }
    let asset = asset()?;
    let url = format!("{RELEASES}/{LIGHTPANDA_VERSION}/{asset}");
    eprintln!("downloading {url}");
    let bytes = fetch(&url, 300 << 20)?;
    write(&path, &bytes, 0o755)?;
    Ok(path)
}

/// The demo site's `public` directory, downloaded and unpacked into `cache`
/// if it is not there.
pub fn demo(cache: &Path) -> Result<PathBuf, String> {
    let site = cache.join("demo");
    let public = site.join("demo-main").join("public");
    if public.is_dir() {
        return Ok(public);
    }
    eprintln!("downloading {DEMO_ARCHIVE}");
    let bytes = fetch(DEMO_ARCHIVE, 64 << 20)?;
    let archive = site.join("demo.tar.gz");
    write(&archive, &bytes, 0o644)?;
    let status = Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&site)
        .status()
        .map_err(|error| format!("tar: {error}"))?;
    if !status.success() {
        return Err(format!("tar exited with {status}"));
    }
    Ok(public)
}

/// Get `url`, all of it, or say what went wrong.
fn fetch(url: &str, limit: usize) -> Result<Vec<u8>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(async {
        let network = ClientOptions {
            timeout: Some(Duration::from_secs(600)),
            ..ClientOptions::default()
        };
        let client =
            Client::new(Identity::honest(), &network).map_err(|error| error.to_string())?;
        let request = Request::new(url, Destination::Document);
        let response = client
            .send(&request)
            .await
            .map_err(|error| error.to_string())?;
        if response.status() >= 400 {
            return Err(format!("{url}: status {}", response.status()));
        }
        response
            .bytes(Some(limit))
            .await
            .map_err(|error| format!("{url}: {error}"))
    })
}

/// Put `bytes` at `path`, all at once: a half-written file is never found.
fn write(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{:?} has no parent", path))?;
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let part = path.with_extension("part");
    std::fs::write(&part, bytes).map_err(|error| error.to_string())?;
    std::fs::rename(&part, path).map_err(|error| error.to_string())?;
    set_mode(path, mode);
    Ok(())
}

/// Make a downloaded program runnable.
fn set_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(permissions) = std::fs::metadata(path).map(|metadata| metadata.permissions()) {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
            let _ = permissions;
        }
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}
