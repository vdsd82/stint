//! The engine's core: loading a page the way a browser does.
//!
//! [`load`] fetches a document, parses it while running its scripts in
//! parser order, and hands back the document they left behind, all under a
//! [`Budget`] that stops whatever takes too long.
//!
//! A load runs on one thread, which becomes the isolate's: V8 has thread
//! affinity. The network is asynchronous, so the load reaches it through a
//! tokio runtime handle, waiting only while bytes are on their way. The
//! runtime's own threads must not be the one loading, so give [`load`] the
//! handle of a runtime that runs elsewhere and call it from a thread of
//! your own, as the CLI does from `main`.
//!
//! ```no_run
//! use stint_core::{Options, load};
//!
//! # fn main() {
//! let runtime = tokio::runtime::Builder::new_multi_thread()
//!     .enable_all()
//!     .build()
//!     .expect("a runtime");
//! let url = std::env::args().nth(1).expect("a URL");
//! let outcome = load(runtime.handle(), &url, &Options::default());
//! print!("{}", outcome.text());
//! # }
//! ```

mod ahead;
pub mod budget;
mod cors;
mod frames;
mod framing;
pub mod loader;
pub mod options;
pub mod outcome;
mod page;
pub mod resources;
mod scripts;
pub mod service;
pub mod shape;
mod styles;
mod worker;

pub use budget::Budget;
pub use loader::load;
pub use options::{DEFAULT_VIEWPORT, Options, Stylesheets};
pub use outcome::{LoadOutcome, LoadState, Timings};
pub use service::ServiceWorkers;
pub use styles::Cascade;

/// The crate version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
