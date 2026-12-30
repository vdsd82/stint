//! Isolate optional print dependencies from browser startup and ordinary loads.
use crate::tab::Tab;
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, ExitCode, Stdio},
};

#[cfg(native_webkit)]
fn webkit() -> std::io::Result<(Command, tempfile::TempDir)> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = tempfile::Builder::new()
        .prefix("stint-")
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir()?;
    let file = dir.path().join("webkit");
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o700)
        .open(&file)?
        .write_all(include_bytes!(concat!(env!("OUT_DIR"), "/stint-webkit")))?;
    Ok((Command::new(file), dir))
}

/// How long a page may take to fit itself to its real sizes: the usual
/// delay before a `resize` is answered, and the short animation after it.
#[cfg(native_webkit)]
const FIT: std::time::Duration = std::time::Duration::from_millis(700);

/// Give the page the boxes the renderer measured, and return the document
/// it makes of them, if that is another one.
#[cfg(native_webkit)]
fn fitted(tab: &Tab, boxes: &str) -> Option<String> {
    let told = |boxes: &str| crate::query::evaluate(tab, format!("__stintMeasured({boxes})"));
    // Only what the helper wrote as data may go into the script.
    let boxes: Vec<Vec<f64>> = serde_json::from_str(boxes).ok()?;
    let changed = told(&serde_json::to_string(&boxes).ok()?);
    let html = (changed == Ok(serde_json::Value::Bool(true)))
        .then(|| {
            tab.run(|page| {
                page.wait(FIT);
                page.html()
            })
            .ok()
        })
        .flatten();
    let _ = told("null");
    html
}

/// The most of a page a picture of all of it shows, in pixels from its top.
const TALLEST: u32 = 16384;

/// Picture the page: what fits `size`, or with `full` all there is of that
/// width. With `fit`, its scripts first learn the real sizes of
/// what they measured, where the renderer can tell. That is a `resize` to
/// the page, so clients that drive it themselves do without.
pub fn snapshot(
    tab: &Tab,
    format: &str,
    encode: bool,
    size: (u32, u32),
    fit: bool,
    full: bool,
) -> Result<Vec<u8>, String> {
    if !matches!(format, "png" | "jpeg" | "pdf") {
        return Err("Unsupported snapshot format".into());
    }
    let chrome = std::env::var_os("STINT_CSS_CHROME").is_some();
    if chrome || std::env::var_os("STINT_RENDER_PYTHON").is_none() {
        use base64::Engine;
        let system = cfg!(native_webkit) && std::env::var_os("STINT_RENDER_RUST").is_none();
        let bytes = if chrome || system {
            let measure = fit
                && cfg!(native_webkit)
                && !chrome
                && crate::query::evaluate(tab, "__stintTold()".into())
                    == Ok(serde_json::Value::Bool(true));
            let html = tab.run(move |page| {
                if measure {
                    page.marked_html()
                } else {
                    page.html()
                }
            })?;
            let input = serde_json::json!({"url":tab.url,"html":html,
                "width":size.0,"height":size.1,"format":format,"measure":measure,
                "full":full.then_some(TALLEST)});
            let mut command = Command::new("node");
            command.args(["-e", include_str!("browser.cjs")]);
            #[cfg(native_webkit)]
            let _helper;
            #[cfg(native_webkit)]
            if !chrome {
                (command, _helper) = webkit().map_err(|err| err.to_string())?;
            }
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(if chrome {
                    Stdio::inherit()
                } else {
                    Stdio::piped()
                })
                .spawn()
                .map_err(|e| e.to_string())?;
            let mut stdin = child.stdin.take().unwrap();
            let write = writeln!(stdin, "{input}");
            #[cfg(native_webkit)]
            if measure && write.is_ok() {
                use std::io::BufRead;
                let mut boxes = String::new();
                // The helper writes nothing after this line until it is
                // answered, so the reader holds none of the picture.
                let read =
                    std::io::BufReader::new(child.stdout.as_mut().unwrap()).read_line(&mut boxes);
                let html = read.ok().and_then(|_| fitted(tab, &boxes));
                // A helper that is gone says so in its exit status.
                let _ = writeln!(stdin, "{}", serde_json::json!({ "html": html }));
            }
            drop(stdin);
            let output = child.wait_with_output().map_err(|e| e.to_string())?;
            if !output.status.success() {
                return Err(if chrome {
                    "Chrome snapshot failed. Check STINT_CSS_CHROME and STINT_PLAYWRIGHT".into()
                } else {
                    let why = String::from_utf8_lossy(&output.stderr);
                    let why = why.lines().rfind(|line| !line.trim().is_empty());
                    format!(
                        "Native WebKit snapshot failed: {}",
                        why.map_or_else(|| output.status.to_string(), str::to_owned)
                    )
                });
            }
            write.map_err(|e| e.to_string())?;
            output.stdout
        } else {
            let mut size = size;
            if full {
                let tall = "document.documentElement.scrollHeight".to_owned();
                let tall = crate::query::evaluate(tab, tall)?;
                size.1 = (tall.as_f64().unwrap_or(0.0) as u32).clamp(size.1, TALLEST);
            }
            crate::paint::snapshot(tab, format, size)?
        };
        return Ok(if encode {
            base64::engine::general_purpose::STANDARD
                .encode(bytes)
                .into_bytes()
        } else {
            bytes
        });
    }
    let html = tab.run(|page| page.html())?;
    let python = std::env::var_os("STINT_RENDER_PYTHON").unwrap_or_else(|| "python3".into());
    let mut child = Command::new(python)
        .args([
            "-I",
            "-c",
            include_str!("render.py"),
            format,
            if encode { "base64" } else { "raw" },
            &size.0.to_string(),
            &size.1.to_string(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let write = child.stdin.take().unwrap().write_all(html.as_bytes());
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err("Static renderer failed. Check STINT_RENDER_PYTHON and benchmarks/render-requirements.txt".into());
    }
    write.map_err(|e| e.to_string())?;
    Ok(output.stdout)
}

/// How long an image keeps its page running first, unless told otherwise.
pub const SETTLE_MS: u64 = 2000;

pub fn run(url: String, path: PathBuf, kind: &str, settle: u64, full: bool) -> ExitCode {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut tab = Tab::new(rt.handle(), Default::default());
    tab.settle = std::time::Duration::from_millis(settle);
    let result = tab
        .load(&url)
        .and_then(|()| snapshot(&tab, kind, false, (1280, 720), settle > 0, full))
        .and_then(|bytes| {
            std::fs::File::create_new(path)
                .and_then(|mut f| f.write_all(&bytes))
                .map_err(|e| e.to_string())
        });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("stint: {err}");
            ExitCode::FAILURE
        }
    }
}
