//! Process-wide V8 setup. V8 is initialised once per process; the first
//! [`crate::Engine`] decides the flags.

use std::sync::{Mutex, Once, PoisonError};

/// Process-wide V8 settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlatformOptions {
    /// Extra V8 flags, for example `--invocation-count-for-maglev=2000`.
    pub flags: Vec<String>,
    /// Worker threads for background compilation and GC. `0` lets V8 choose.
    pub thread_pool_size: u32,
}

static INIT: Once = Once::new();

/// Initialise V8 with `options`. Later calls do nothing.
pub fn init(options: &PlatformOptions) {
    INIT.call_once(|| {
        // Flags have to be in place before the platform comes up.
        if !options.flags.is_empty() {
            v8::V8::set_flags_from_string(&options.flags.join(" "));
        }
        let platform = v8::new_default_platform(options.thread_pool_size, false).make_shared();
        v8::V8::initialize_platform(platform);
        v8::V8::initialize();
    });
}

/// The time zone of pages that ask for none, once there are others.
static HOME: Mutex<Option<String>> = Mutex::new(None);

/// Have the engines of this process be in this time zone, by its IANA name,
/// unless one is told another. `false` if there is none of that name.
pub fn set_timezone(zone: &str) -> bool {
    let mut home = HOME.lock().unwrap_or_else(PoisonError::into_inner);
    init(&headless_defaults());
    let known = v8::icu::set_default_time_zone(zone);
    if known {
        *home = Some(zone.to_owned());
    }
    known
}

/// Put the process in this time zone, or back in its own. Answers whether
/// there is such a zone, and whether anything may have changed.
pub(crate) fn enter_timezone(zone: Option<&str>) -> (bool, bool) {
    let mut home = HOME.lock().unwrap_or_else(PoisonError::into_inner);
    match (zone, &*home) {
        (None, None) => (true, false),
        (None, Some(home)) => (v8::icu::set_default_time_zone(home), true),
        (Some(zone), _) => {
            let before = v8::icu::get_default_time_zone();
            let known = v8::icu::set_default_time_zone(zone);
            if known {
                home.get_or_insert(before);
            }
            (known, known)
        }
    }
}

/// The flags a headless, short-lived page wants: skip the optimisations that
/// only pay off on long-running scripts.
pub fn headless_defaults() -> PlatformOptions {
    PlatformOptions {
        flags: vec![
            // Chrome tiers up to Maglev after 400 calls, which suits tabs open
            // for hours. A page that lives for a second rarely gets there, and
            // pays the compile cost for nothing.
            "--invocation-count-for-maglev=2000".to_owned(),
            // V8 starts with room for about half a megabyte of new objects, and
            // setting up a page alone fills that twice. It is only touched as
            // it fills.
            "--min-semi-space-size=2".to_owned(),
        ],
        thread_pool_size: 2,
    }
}
