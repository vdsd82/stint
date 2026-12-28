//! What `document.cookie` reads and writes. The jar itself belongs to the
//! transport, which this crate does not know, so the loader connects them.

/// The cookies of a session, as far as scripts may use them.
pub trait Cookies: Send + Sync {
    /// The `name=value` pairs a script at `url` may see.
    fn read(&self, url: &str) -> String;
    /// Apply one assignment to `document.cookie` made at `url`.
    fn write(&self, url: &str, cookie: &str);
}
