//! The HTTP client.

use std::fmt;
use std::time::Duration;

use wreq::header::{HeaderMap, HeaderName, HeaderValue};
use wreq::redirect::Policy;

use crate::error::{ErrorKind, NetError};
use crate::identity::Identity;
use crate::request::Request;
use crate::response::Response;

/// Where requests go on their way out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxySetting {
    /// Whatever the environment and the system configure.
    System,
    /// Connect directly.
    None,
    /// A proxy URL, such as `http://proxy:8080` or `socks5h://proxy:1080`.
    Url(String),
}

/// The limits of a [`Client`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientOptions {
    /// How long a connection may take to establish.
    pub connect_timeout: Option<Duration>,
    /// How long one read of a body may wait.
    pub read_timeout: Option<Duration>,
    /// How long a whole request may take, body included.
    pub timeout: Option<Duration>,
    /// Redirects to follow before giving up.
    pub max_redirects: usize,
    /// How long an idle connection is kept for reuse.
    pub pool_idle_timeout: Duration,
    /// Idle connections kept per host.
    pub pool_max_idle_per_host: usize,
    pub proxy: ProxySetting,
    /// Keep cookies and send them back.
    pub cookies: bool,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Some(Duration::from_secs(10)),
            read_timeout: Some(Duration::from_secs(30)),
            timeout: None,
            max_redirects: 20,
            pool_idle_timeout: Duration::from_secs(90),
            pool_max_idle_per_host: 4,
            proxy: ProxySetting::System,
            cookies: true,
        }
    }
}

/// A client with one identity.
///
/// It is cheap to clone in spirit: connections are pooled inside it, so one
/// client serves a whole session.
#[derive(Clone)]
pub struct Client {
    inner: wreq::Client,
    identity: Identity,
    options: ClientOptions,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

impl Client {
    pub fn new(identity: Identity, options: &ClientOptions) -> Result<Self, NetError> {
        let mut builder = wreq::Client::builder()
            .cookie_store(options.cookies)
            .redirect(Policy::limited(options.max_redirects))
            .pool_idle_timeout(options.pool_idle_timeout)
            .pool_max_idle_per_host(options.pool_max_idle_per_host);
        if let Some(emulation) = identity.emulation() {
            builder = builder.emulation(emulation);
        }
        if let Some(timeout) = options.connect_timeout {
            builder = builder.connect_timeout(timeout);
        }
        if let Some(timeout) = options.read_timeout {
            builder = builder.read_timeout(timeout);
        }
        if let Some(timeout) = options.timeout {
            builder = builder.timeout(timeout);
        }
        match &options.proxy {
            ProxySetting::System => {}
            ProxySetting::None => builder = builder.no_proxy(),
            ProxySetting::Url(url) => {
                let proxy = wreq::Proxy::all(url)
                    .map_err(|error| NetError::new(ErrorKind::Proxy, error.to_string()))?;
                builder = builder.proxy(proxy);
            }
        }
        // After the emulation, so a user agent of our own replaces the
        // profile's.
        builder = builder.default_headers(base_headers(&identity)?);
        let inner = builder
            .build()
            .map_err(|error| NetError::from_wreq(&error))?;
        Ok(Self {
            inner,
            identity,
            options: options.clone(),
        })
    }

    /// Anonymous CORS subresources use a fresh cookie-free transport and
    /// never inherit application headers (including Authorization).
    pub fn anonymous(&self) -> Result<Self, NetError> {
        let mut identity = self.identity.clone();
        identity.extra_headers.clear();
        Self::new(
            identity,
            &ClientOptions {
                cookies: false,
                ..self.options.clone()
            },
        )
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Send a request and wait for its head.
    pub async fn send(&self, request: &Request) -> Result<Response, NetError> {
        check_url(request.url())?;
        let mut outgoing = match request.body() {
            Some(body) => self.inner.post(request.url()).body(body.data.clone()),
            None => self.inner.get(request.url()),
        };
        // Script-created requests must never follow an unchecked cross-origin redirect.
        if matches!(
            request.destination(),
            crate::Destination::Fetch
                | crate::Destination::Xhr
                | crate::Destination::Style
                | crate::Destination::Image
        ) {
            outgoing = outgoing.redirect(Policy::none());
        }
        for (name, value) in request.page_headers(&self.identity) {
            let replaced = |(own, _): &(String, String)| own.eq_ignore_ascii_case(name);
            if !request.headers().iter().any(replaced) {
                outgoing = outgoing.header(name, value);
            }
        }
        for (name, value) in request.headers() {
            outgoing = outgoing.header(name.as_str(), value.as_str());
        }
        let response = outgoing
            .send()
            .await
            .map_err(|error| NetError::from_wreq(&error))?;
        Ok(Response::from_wreq(response))
    }
}

/// The identity's headers as the transport wants them.
fn base_headers(identity: &Identity) -> Result<HeaderMap, NetError> {
    let mut headers = HeaderMap::new();
    for (name, value) in identity.base_headers() {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|error| NetError::new(ErrorKind::Request, error.to_string()))?;
        let value = HeaderValue::from_str(&value)
            .map_err(|error| NetError::new(ErrorKind::Request, error.to_string()))?;
        headers.insert(name, value);
    }
    Ok(headers)
}

/// Refuse what the transport would only fail at less conveniently.
fn check_url(url: &str) -> Result<(), NetError> {
    let parsed = url::Url::parse(url)
        .map_err(|error| NetError::new(ErrorKind::InvalidUrl, format!("{url:?}: {error}")))?;
    match parsed.scheme() {
        "http" | "https" => Ok(()),
        scheme => Err(NetError::new(
            ErrorKind::InvalidUrl,
            format!("{url:?}: unsupported scheme {scheme:?}"),
        )),
    }
}
