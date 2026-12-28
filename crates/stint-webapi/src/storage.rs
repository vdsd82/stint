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
    session: Areas,
}
impl Storage {
    pub fn new_tab(&self) -> Self {
        Self {
            local: self.local.clone(),
            session: Default::default(),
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
