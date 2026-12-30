//! A storage profile lives in memory. Local data is shared by tabs in a
//! profile, session data only by successive navigations of one tab.
use crate::interop::{self, Args, Rv};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

type Areas = Arc<Mutex<HashMap<String, String>>>;
#[derive(Clone, Default)]
pub struct Storage {
    local: Areas,
    databases: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    session: Areas,
    caches: Arc<Mutex<crate::caches::Caches>>,
}
impl Storage {
    pub(crate) fn caches(&self) -> Arc<Mutex<crate::caches::Caches>> {
        self.caches.clone()
    }
    pub fn new_tab(&self) -> Self {
        Self {
            local: self.local.clone(),
            databases: self.databases.clone(),
            session: Default::default(),
            caches: self.caches.clone(),
        }
    }
}
impl std::fmt::Debug for Storage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Storage(..)")
    }
}
impl PartialEq for Storage {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.local, &other.local) && Arc::ptr_eq(&self.session, &other.session)
    }
}
impl Eq for Storage {}

pub(crate) fn access<'s>(scope: &mut v8::PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let (areas, origin) = {
            let world = interop::world(scope);
            let storage = &world.storage;
            let areas = if args.get(0).is_true() {
                &storage.local
            } else {
                &storage.session
            };
            (areas.clone(), world.origin())
        };
        if args.length() > 1 {
            let value = interop::string_arg(scope, &args, 1)?;
            if value.len() > 5 * 1024 * 1024 {
                return Err(interop::throw(scope, "Storage quota exceeded"));
            }
            areas.lock().unwrap().insert(origin, value);
            Ok(interop::undefined(scope))
        } else {
            let areas = areas.lock().unwrap();
            Ok(interop::string(
                scope,
                areas.get(&origin).map_or("[]", String::as_str),
            ))
        }
    })
}

// V8's clone format preserves dates, typed arrays, cyclic objects and Maps.
// A snapshot covers one origin. Compare the revision under the same lock as
// publication so stale tabs abort instead of overwriting a newer commit.
const QUOTA: usize = 32 << 20;
fn revision(data: &[u8]) -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use ring::digest::{SHA256, digest};
    URL_SAFE_NO_PAD.encode(digest(&SHA256, data))
}
fn exchange(
    storage: &Storage,
    origin: &str,
    update: Option<(String, Vec<u8>)>,
) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, Read, Write};
    let check = |expected: String, current: &[u8]| {
        if revision(current) != expected {
            Err(Error::other("Concurrent database update"))
        } else {
            Ok(())
        }
    };
    if let Some(directory) = std::env::var_os("STINT_IDB_DIR")
        .filter(|d| !d.is_empty() && origin != "null" && !origin.is_empty())
    {
        let dir = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{}.idb", revision(origin.as_bytes())));
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))?;
        lock.try_lock().map_err(|_| Error::other("Database busy"))?;
        let mut current = Vec::new();
        match std::fs::File::open(&path) {
            Ok(file) => {
                file.take(QUOTA as u64 + 1).read_to_end(&mut current)?;
                if current.len() > QUOTA {
                    return Err(Error::other("Database too large"));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        if let Some((expected, data)) = update {
            check(expected, &current)?;
            let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
            tmp.write_all(&data)?;
            tmp.as_file().sync_all()?;
            tmp.persist(&path)?;
            return Ok(data);
        }
        return Ok(current);
    }
    let mut databases = storage.databases.lock().unwrap();
    let current = databases.entry(origin.into()).or_default();
    if let Some((expected, data)) = update {
        check(expected, current)?;
        *current = data;
    }
    Ok(current.clone())
}

pub(crate) fn database<'s>(scope: &mut v8::PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    use crate::structured_clone::{self, Sent};
    interop::run(scope, &mut rv, |scope| {
        let (storage, origin) = {
            let world = interop::world(scope);
            (world.storage.clone(), world.origin())
        };
        let update = if args.length() > 0 {
            let expected = interop::string_arg(scope, &args, 0)?;
            let empty = v8::Array::new(scope, 0);
            let sent = structured_clone::write(scope, args.get(1), empty.cast(), "IndexedDB: ")?;
            if sent.data.len() > QUOTA {
                return Err(interop::throw(scope, "Database quota exceeded"));
            }
            Some((expected, sent.data))
        } else {
            None
        };
        let data = exchange(&storage, &origin, update)
            .map_err(|_| interop::throw(scope, "Database unavailable or changed"))?;
        let rev = interop::string(scope, &revision(&data));
        if args.length() > 0 {
            return Ok(rev);
        }
        let value = if data.is_empty() {
            interop::undefined(scope)
        } else {
            structured_clone::read(
                scope,
                &Sent {
                    data,
                    moved: vec![],
                },
            )
            .ok_or_else(|| interop::throw(scope, "Invalid database snapshot"))?
        };
        Ok(v8::Array::new_with_elements(scope, &[rev, value]).cast())
    });
}
