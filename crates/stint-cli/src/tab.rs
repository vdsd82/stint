//! V8 isolates stay on their owner thread. Commands and owned results cross
//! the channel, never V8 handles. Dropping the last sender closes a tab.
use std::sync::{
    Arc, OnceLock,
    mpsc::{self, Sender},
};
use std::time::Duration;
use stint_core::{
    Options,
    loader::{LivePage, inspect, inspect_with},
};
use stint_net::Client;
use stint_webapi::storage::Storage;

type Action = Box<dyn FnOnce(&mut LivePage<'_>) + Send>;
type Navigation = Sender<Result<(String, u16), String>>;
enum Job {
    Load(String, Navigation, Vec<String>, (u32, u32), bool, Duration),
    Run(Action),
}

/// What the tabs of one browser context share, and a login lives in: local
/// storage, and the client with its cookies and connections.
#[derive(Clone, Default)]
pub struct Shared {
    storage: Storage,
    /// Made by the first load that needs it.
    client: Arc<OnceLock<Client>>,
}
impl Shared {
    pub fn new_tab(&self) -> Self {
        Self {
            storage: self.storage.new_tab(),
            client: self.client.clone(),
        }
    }
    fn client(&self, options: &Options) -> Option<&Client> {
        if self.client.get().is_none() {
            // An error is left for the load to meet and report.
            let client = Client::new(options.identity.clone(), &options.network).ok()?;
            let _ = self.client.set(client);
        }
        self.client.get()
    }
}

pub struct Tab {
    tx: Sender<Job>,
    pub url: String,
    pub status: u16,
    pub scripts: std::collections::BTreeMap<u64, String>,
    pub size: (u32, u32),
    /// Whether the next loads record the requests their pages make.
    pub trace: bool,
    /// How long the next loads keep running their pages' timers.
    pub settle: Duration,
}
fn control(
    io: &tokio::runtime::Handle,
    url: &str,
    options: &Options,
    session: &Shared,
    controller: impl FnOnce(&mut LivePage<'_>),
) -> stint_core::LoadOutcome {
    match session.client(options) {
        Some(client) => inspect_with(io, url, options, client, controller),
        None => inspect(io, url, options, controller),
    }
}
impl Tab {
    pub fn new(io: &tokio::runtime::Handle, session: Shared) -> Self {
        let (tx, rx) = mpsc::channel();
        let io = io.clone();
        std::thread::spawn(move || {
            let mut options = Options {
                storage: Some(session.storage.clone()),
                ..Default::default()
            };
            let mut next = rx.recv();
            while let Ok(job) = next {
                let Job::Load(url, reply, init, size, trace, settle) = job else {
                    drop(job);
                    next = rx.recv();
                    continue;
                };
                options.init_scripts = vec![include_str!("layout.js").to_owned()];
                options.init_scripts.extend(init);
                options.viewport = Some(size);
                options.trace_api = trace;
                options.settle = settle;
                let mut loaded = false;
                next = Err(mpsc::RecvError);
                let outcome = control(&io, &url, &options, &session, |page| {
                    loaded = true;
                    let _ = reply.send(Ok((page.url().into(), page.status().unwrap_or(0))));
                    loop {
                        match rx.recv() {
                            Ok(Job::Run(f)) => f(page),
                            other => {
                                next = other;
                                break;
                            }
                        }
                    }
                });
                if !loaded {
                    let _ = reply.send(Err(outcome
                        .error
                        .unwrap_or_else(|| "Navigation failed".into())));
                    next = rx.recv();
                }
            }
        });
        Self {
            tx,
            url: String::new(),
            status: 0,
            scripts: Default::default(),
            size: (1280, 720),
            trace: false,
            settle: Duration::ZERO,
        }
    }
    pub fn load(&mut self, url: &str) -> Result<(), String> {
        self.url.clear();
        self.status = 0;
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Job::Load(
                url.into(),
                tx,
                self.scripts.values().cloned().collect(),
                self.size,
                self.trace,
                self.settle,
            ))
            .map_err(|_| "Tab closed")?;
        (self.url, self.status) = rx.recv().map_err(|_| "Tab closed")??;
        Ok(())
    }
    pub fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut LivePage<'_>) -> T + Send + 'static,
    ) -> Result<T, String> {
        if self.url.is_empty() {
            return Err("No active page".into());
        }
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(Job::Run(Box::new(move |page| {
                let _ = tx.send(f(page));
            })))
            .map_err(|_| "Tab closed")?;
        rx.recv().map_err(|_| "No active page".into())
    }
}
