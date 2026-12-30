//! Answers kept in a directory, each in a file of its own: a line of JSON
//! about it, and then its body. Several browsers may share one.

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use serde::{Deserialize, Serialize};

use crate::cache::{Entry, Key};
use crate::request::Credentials;
use crate::response::Head;

/// The most the directory holds. Past it, the oldest go when a browser starts.
const MAX_BYTES: u64 = 512 << 20;
/// What the files are called, so that nothing else is ever removed.
const ENDING: &str = "stint-cache";

#[derive(Debug)]
pub(crate) struct Disk(PathBuf);

#[derive(Serialize, Deserialize)]
struct About {
    asked: String,
    url: String,
    status: u16,
    headers: Vec<(String, String)>,
    /// Until when it is fresh, and for how long it was, in seconds.
    until: u64,
    keeps: u64,
    etag: Option<String>,
    modified: Option<String>,
    varies: Vec<(String, String)>,
    length: usize,
}

fn seconds(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

impl Disk {
    /// The directory, made if it is not there. A session does without one it
    /// cannot have.
    pub fn open(dir: PathBuf) -> Option<Self> {
        let mut make = fs::DirBuilder::new();
        make.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.create(&dir).ok()?;
        let disk = Self(dir);
        disk.prune();
        Some(disk)
    }

    /// Remove the oldest files past what the directory may hold.
    fn prune(&self) {
        let files = fs::read_dir(&self.0).into_iter().flatten().flatten();
        let mut files: Vec<(SystemTime, u64, PathBuf)> = files
            .filter(|file| file.path().extension().is_some_and(|e| e == ENDING))
            .filter_map(|file| {
                let about = file.metadata().ok()?;
                Some((about.modified().ok()?, about.len(), file.path()))
            })
            .collect();
        let mut held: u64 = files.iter().map(|(_, size, _)| size).sum();
        files.sort();
        for (_, size, path) in files {
            if held <= MAX_BYTES {
                break;
            }
            let _ = fs::remove_file(path);
            held -= size;
        }
    }

    fn path(&self, url: &str, credentials: Credentials) -> PathBuf {
        // The same from one run to the next, as this hasher is.
        let mut name = DefaultHasher::new();
        (url, credentials).hash(&mut name);
        self.0.join(format!("{:016x}.{ENDING}", name.finish()))
    }

    pub fn has(&self, key: &Key) -> bool {
        self.path(&key.url, key.credentials).exists()
    }

    pub fn read(&self, key: &Key, now: Instant) -> Option<Entry> {
        let data = fs::read(self.path(&key.url, key.credentials)).ok()?;
        let line = data.iter().position(|c| *c == b'\n')?;
        let about: About = serde_json::from_slice(&data[..line]).ok()?;
        let body = Bytes::from(data).slice(line + 1..);
        // Two addresses may share a name, and a file may be cut short.
        if about.asked != key.url || about.length != body.len() {
            return None;
        }
        let left = about.until.saturating_sub(seconds(SystemTime::now()));
        Some(Entry {
            head: Head {
                status: about.status,
                headers: about.headers,
                url: about.url,
                http_version: "1.1",
            },
            body,
            fresh_until: now + Duration::from_secs(left.min(about.keeps)),
            keeps: Duration::from_secs(about.keeps),
            etag: about.etag,
            modified: about.modified,
            varies: about.varies,
            used: now,
        })
    }

    /// Keep an entry. One that cannot be written is not kept.
    pub fn write(&self, key: &Key, entry: &Entry, until: SystemTime) {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let about = About {
            asked: key.url.clone(),
            url: entry.head.url.clone(),
            status: entry.head.status,
            headers: entry.head.headers.clone(),
            until: seconds(until),
            keeps: entry.keeps.as_secs(),
            etag: entry.etag.clone(),
            modified: entry.modified.clone(),
            varies: entry.varies.clone(),
            length: entry.body.len(),
        };
        let path = self.path(&key.url, key.credentials);
        // Written aside first, so that nobody reads half of one.
        let number = LAST.fetch_add(1, Ordering::Relaxed);
        let aside = path.with_extension(format!("{}-{number}.{ENDING}", std::process::id()));
        let written = fs::File::create(&aside).and_then(|mut file| {
            serde_json::to_writer(&mut file, &about)?;
            file.write_all(b"\n")?;
            file.write_all(&entry.body)?;
            fs::rename(&aside, &path)
        });
        if written.is_err() {
            let _ = fs::remove_file(aside);
        }
    }

    pub fn forget(&self, url: &str) {
        for credentials in [
            Credentials::All,
            Credentials::OtherOrigin,
            Credentials::None,
        ] {
            let _ = fs::remove_file(self.path(url, credentials));
        }
    }
}
