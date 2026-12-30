//! Errors from the network layer.

/// What went wrong, without the details.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum ErrorKind {
    /// The URL could not be parsed, or its scheme is not one we fetch.
    #[error("invalid url")]
    InvalidUrl,
    /// The host name did not resolve.
    #[error("dns error")]
    Dns,
    /// The connection could not be established.
    #[error("connection failed")]
    Connect,
    /// The TLS handshake failed.
    #[error("tls error")]
    Tls,
    /// A deadline passed.
    #[error("timed out")]
    Timeout,
    /// The redirect chain was longer than allowed, or looped.
    #[error("too many redirects")]
    TooManyRedirects,
    /// The proxy could not be reached or refused the request.
    #[error("proxy error")]
    Proxy,
    /// The request could not be built, for example because of an invalid header.
    #[error("invalid request")]
    Request,
    /// The body could not be read to the end.
    #[error("body error")]
    Body,
    /// The body was larger than the caller allows.
    #[error("body too large")]
    TooLarge,
    /// The host's `robots.txt` does not allow the request.
    #[error("not allowed by robots.txt")]
    Robots,
    /// The caller asked for addresses like it not to be loaded.
    #[error("blocked")]
    Blocked,
    /// Anything else.
    #[error("network error")]
    Other,
}

/// A failed request.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{kind}: {message}")]
pub struct NetError {
    kind: ErrorKind,
    message: String,
}

impl NetError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Classify an error from the transport.
    pub(crate) fn from_wreq(error: &wreq::Error) -> Self {
        use ErrorKind::{
            Body, Connect, Dns, Other, Proxy, Request, Timeout, Tls, TooManyRedirects,
        };
        let kind = if error.is_timeout() {
            Timeout
        } else if error.is_dns() {
            Dns
        } else if error.is_proxy_connect() {
            Proxy
        } else if error.is_redirect() {
            TooManyRedirects
        } else if error.is_tls() {
            Tls
        } else if error.is_connect() {
            Connect
        } else if error.is_body() || error.is_decode() {
            Body
        } else if error.is_builder() || error.is_request() {
            Request
        } else {
            Other
        };
        // What lies deepest says why, such as what is wrong with a certificate.
        let mut text = error.to_string();
        let mut cause = std::error::Error::source(error);
        while let Some(deeper) = cause.and_then(std::error::Error::source) {
            cause = Some(deeper);
        }
        let why = cause.map(ToString::to_string).unwrap_or_default();
        if !why.is_empty() && !text.contains(&why) {
            text = format!("{text}: {why}");
        }
        Self::new(kind, text)
    }
}
