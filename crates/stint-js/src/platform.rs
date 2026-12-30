//! Process-wide V8 setup. V8 is initialised once per process; the first
//! [`crate::Engine`] decides the flags.

use std::sync::Once;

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
