//! What every command that opens pages is told of how to go about it.
use clap::Args;
use std::{fs, path::PathBuf, process::ExitCode, sync::Arc};
use stint_core::Options;
use stint_net::{Blocklist, ClientOptions, ProxySetting, Recording, Replay};

/// How the network is used, by `fetch` as by the others.
#[derive(Args, Clone, Debug, Default)]
pub struct Network {
    /// Reach the public internet only: refuse this machine and the networks
    /// it is on, whatever name they go by. The system's proxies are not used
    /// then.
    #[arg(long, alias = "public-only")]
    pub block_private_networks: bool,

    /// Load nothing that this list refuses: a file of ad blocker rules, as
    /// EasyList has them, or a `hosts` file. May be given more than once.
    #[arg(long, value_name = "FILE")]
    pub block_list: Vec<PathBuf>,

    /// Keep answers that any visitor may have in this directory, and use
    /// them in the next runs for as long as their headers allow.
    #[arg(long, value_name = "DIR")]
    pub cache_dir: Option<PathBuf>,

    /// Trust the certificates in this PEM file beside the usual ones.
    #[arg(long, value_name = "FILE")]
    pub ca_file: Vec<PathBuf>,

    /// Accept any certificate. Anybody on the way can then read and change
    /// what is sent: only for machines of your own.
    #[arg(long)]
    pub insecure: bool,

    /// Answer every request from this HAR file and ask the network nothing.
    #[arg(long, value_name = "FILE")]
    pub replay: Option<PathBuf>,

    /// Write every request and answer to this new HAR file at the end. It
    /// holds what the pages held, logins included. Only you can read it.
    #[arg(long, value_name = "FILE")]
    pub har: Option<PathBuf>,
}

fn read(path: &PathBuf) -> Result<String, String> {
    let data = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(String::from_utf8_lossy(&data).into_owned())
}

impl Network {
    /// Change `options` as told.
    pub fn apply(&self, options: &mut ClientOptions) -> Result<(), String> {
        options.public_only |= self.block_private_networks;
        options.insecure = self.insecure;
        options.cache_dir = self.cache_dir.clone();
        if !self.block_list.is_empty() {
            let lists: Vec<String> = self.block_list.iter().map(read).collect::<Result<_, _>>()?;
            options.blocklist = Blocklist::parse(lists.iter().map(String::as_str));
            if options.blocklist.is_empty() {
                return Err("--block-list has no rule that can be used".into());
            }
        }
        if !self.ca_file.is_empty() {
            let mut all = String::new();
            for path in &self.ca_file {
                let pem = read(path)?;
                if !pem.contains("-----BEGIN CERTIFICATE-----") {
                    return Err(format!("{}: no PEM certificate in it", path.display()));
                }
                all.push_str(&pem);
                all.push('\n');
            }
            options.authorities = Some(Arc::from(all));
        }
        if let Some(path) = &self.replay {
            let replay = Replay::parse(&read(path)?);
            options.replay = Some(replay.map_err(|e| format!("{}: {e}", path.display()))?);
            // What is kept would answer in place of the recording.
            options.cache = false;
        }
        if let Some(path) = &self.har {
            if path.exists() {
                return Err(format!("{}: it exists already", path.display()));
            }
            options.record = Some(Recording::default());
        }
        Ok(())
    }

    /// Write down what was recorded, if it was to be.
    pub fn finish(&self, options: &ClientOptions) -> Result<(), String> {
        let (Some(path), Some(record)) = (&self.har, &options.record) else {
            return Ok(());
        };
        let mut open = fs::OpenOptions::new();
        open.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        let written = open
            .open(path)
            .and_then(|file| Ok(serde_json::to_writer(file, &record.har())?));
        written.map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// How pages are opened, by the commands that do so in tabs.
#[derive(Args, Clone, Debug, Default)]
pub struct Browsing {
    /// Show what the pages' `iframe` elements show, as frames of their
    /// own: text and HTML then hold it where the page shows it.
    #[arg(long)]
    pub frames: bool,

    /// Obey each host's `robots.txt`: do not ask for what it refuses a
    /// crawler, and leave between requests the wait it asks for.
    #[arg(long)]
    pub obey_robots: bool,

    /// Connect through this proxy. `none` connects directly, `system`
    /// leaves it to the environment.
    #[arg(long, value_name = "URL", default_value = "system")]
    pub proxy: String,

    /// The time zone pages are in, by its IANA name, as `Asia/Kolkata`.
    /// This machine's otherwise.
    #[arg(long, value_name = "ZONE")]
    pub timezone: Option<String>,

    #[command(flatten)]
    pub network: Network,
}

pub fn proxy(told: &str) -> ProxySetting {
    match told {
        "" | "system" => ProxySetting::System,
        "none" => ProxySetting::None,
        url => ProxySetting::Url(url.to_owned()),
    }
}

/// Have every page of this process in a time zone.
pub fn set_timezone(zone: &str) -> Result<(), String> {
    if stint_js::set_timezone(zone) {
        Ok(())
    } else {
        Err(format!(
            "There is no time zone {zone:?}. Use a name such as Europe/Paris"
        ))
    }
}

impl Browsing {
    /// Open pages this way from now on.
    pub fn begin(&self) -> Result<Options, String> {
        if let Some(zone) = &self.timezone {
            set_timezone(zone)?;
        }
        let mut options = Options {
            frames: self.frames,
            ..Options::default()
        };
        options.network.robots = self.obey_robots;
        options.network.proxy = proxy(&self.proxy);
        self.network.apply(&mut options.network)?;
        crate::tab::begin(options.clone());
        Ok(options)
    }

    /// Do something that opens pages this way, and write down what they
    /// asked for if that is wanted.
    pub fn with(&self, run: impl FnOnce() -> ExitCode) -> ExitCode {
        let options = match self.begin() {
            Ok(options) => options,
            Err(error) => {
                eprintln!("stint: {error}");
                return ExitCode::from(2);
            }
        };
        let done = run();
        match self.network.finish(&options.network) {
            Ok(()) => done,
            Err(error) => {
                eprintln!("stint: {error}");
                ExitCode::FAILURE
            }
        }
    }
}
