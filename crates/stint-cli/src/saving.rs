//! `stint download`: save what is at an address, or what a click gives.
use crate::{
    actions,
    tab::{Shared, Tab, usual},
};
use clap::Args;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

#[derive(Args, Clone, Debug)]
#[group(skip)]
pub struct Download {
    /// The file's address, or with `--click` the page that leads to it.
    pub url: String,

    /// Where to write it: a new file, or a directory. The server's name for
    /// it in this directory otherwise.
    #[arg(short, long, value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Open the address as a page and click the first element this CSS
    /// selector matches, for files behind a button or a login.
    #[arg(long, value_name = "CSS")]
    pub click: Option<String>,

    /// Start with the cookies in this file, as `fetch --cookie` reads them.
    #[arg(long, value_name = "FILE")]
    pub cookie: Option<PathBuf>,

    /// The most bytes to save.
    #[arg(long, default_value_t = 4 << 30)]
    pub max_bytes: u64,
}

/// Where a file of this name goes. Never over what is there.
fn place(output: Option<&Path>, name: &str) -> Result<PathBuf, String> {
    let path = match output {
        Some(path) if path.is_dir() => path.join(name),
        Some(path) => path.to_owned(),
        None => PathBuf::from(name),
    };
    if path.exists() {
        return Err(format!("{}: it exists already", path.display()));
    }
    Ok(path)
}

/// Keep the page going until it has given a file, if it does.
pub fn wait_for_file(tab: &mut Tab, most: Duration) -> Result<(), String> {
    let until = Instant::now() + most;
    while tab.files.is_empty() && Instant::now() < until {
        actions::linger(tab, Duration::from_millis(50))?;
        tab.follow(false)?;
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

impl Download {
    fn save(&self) -> Result<PathBuf, String> {
        let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
        let io = runtime.handle();
        let session = Shared::default();
        if let Some(path) = &self.cookie {
            let text = fs::read_to_string(path);
            let text = text.map_err(|e| format!("{}: {e}", path.display()))?;
            session.cookies()?.load(&text)?;
        }
        let output = self.output.as_deref();
        if let Some(selector) = &self.click {
            let mut tab = Tab::new(io, session);
            tab.load(&self.url)?;
            let click = serde_json::json!({"name":"click","arguments":{"selector":selector}});
            crate::mcp::call(&mut tab, &click)?;
            wait_for_file(&mut tab, Duration::from_secs(10))?;
            let file = tab.files.pop().ok_or("The click gave no file")?;
            let path = place(output, &file.name)?;
            let written = fs::File::create_new(&path).and_then(|mut to| to.write_all(&file.bytes));
            written.map_err(|e| format!("{}: {e}", path.display()))?;
            return Ok(path);
        }
        let arrived = session.ask(io, &usual(), &self.url)?;
        if arrived.status() >= 400 {
            return Err(format!(
                "The server answered with status {}",
                arrived.status()
            ));
        }
        let path = place(output, &arrived.name())?;
        // Under its own name only once it is whole.
        let mut part = path.clone().into_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        let wrong = |e: std::io::Error| format!("{}: {e}", part.display());
        let mut file = fs::File::create_new(&part).map_err(wrong)?;
        let saved = arrived
            .save(io, self.max_bytes, |bytes| file.write_all(bytes))
            .and_then(|_| {
                // Still over nothing, should something be there by now.
                let taken = |e: std::io::Error| format!("{}: {e}", path.display());
                fs::File::create_new(&path).map_err(taken)?;
                fs::rename(&part, &path).map_err(wrong)
            });
        if saved.is_err() {
            let _ = fs::remove_file(&part);
        }
        saved.map(|()| path)
    }

    pub fn run(&self) -> ExitCode {
        match self.save() {
            Ok(path) => {
                println!("{}", path.display());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("stint: {error}");
                ExitCode::FAILURE
            }
        }
    }
}
