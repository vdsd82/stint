//! V8 embedding for the Stint engine: isolate, contexts, wrapper table and
//! value conversions.
//!
//! Nothing here knows about the DOM. The web interfaces live one layer up, in
//! `stint-webapi`, and use this crate to talk to V8.
//!
//! ```no_run
//! let mut engine = stint_js::Engine::new(&Default::default());
//! let context = engine.create_context(None);
//! let value = context.eval(&mut engine, "1 + 1", "repl").unwrap();
//! assert_eq!(value, stint_js::JsValue::Number(2.0));
//! ```

mod buffers;
pub mod context;
pub mod convert;
pub mod engine;
pub mod error;
pub mod key;
mod memory;
pub mod platform;
pub mod watchdog;
pub mod wrappers;

pub use context::Context;
pub use convert::JsValue;
pub use engine::{Engine, EngineOptions, Rejection, Stopper};
pub use error::JsError;
pub use memory::Counting;
pub use platform::{PlatformOptions, set_timezone};
pub use watchdog::{Watchdog, Watched};
