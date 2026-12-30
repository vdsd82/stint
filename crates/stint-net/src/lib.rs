//! HTTP for the engine: who we say we are, what a request is for, and bodies
//! that stream.
//!
//! ```no_run
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use stint_net::{Client, ClientOptions, Destination, Identity, Request};
//!
//! let client = Client::new(Identity::honest(), &ClientOptions::default())?;
//! let response = client
//!     .send(&Request::new("https://example.com/", Destination::Document))
//!     .await?;
//! let html = response.bytes(Some(4 << 20)).await?;
//! # let _ = html;
//! # Ok(())
//! # }
//! # fn main() {}
//! ```

mod cache;
mod client;
mod cookies;
mod date;
mod destination;
mod disk;
mod error;
mod flights;
mod har;
mod identity;
mod limiter;
mod lists;
mod private;
mod request;
mod response;
mod robots;
mod watch;

pub use bytes::Bytes;
pub use client::{Client, ClientOptions, ProxySetting, like};
pub use cookies::Jar;
pub use destination::Destination;
pub use error::{ErrorKind, NetError};
pub use har::{Recording, Replay};
pub use identity::{Browser, HONEST_USER_AGENT, Identity, Platform};
pub use lists::Blocklist;
pub use private::{is_private, names_private};
pub use request::{Credentials, Request, Shower};
pub use response::{Body, Response};
pub use robots::Rules;
pub use watch::{Changes, Ending, Verdict, Watch};
