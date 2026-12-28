//! Local fixture HTTP server and test pages.
//!
//! ```no_run
//! # async fn example() -> std::io::Result<()> {
//! let server = stint_testing::FixtureServer::start(vec![
//!     ("/page", stint_testing::Route::html("<p>hi</p>")),
//! ])
//! .await?;
//! let url = server.url("/page");
//! # let _ = url;
//! # Ok(())
//! # }
//! # fn main() {}
//! ```

pub mod pages;
pub mod server;

pub use server::{FixtureServer, Route};
