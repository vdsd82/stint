//! The HTTP client: a request goes through what the session keeps and
//! knows of its hosts before it goes on the wire.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use url::{Position, Url};
use wreq::Method;
use wreq::header::{HeaderMap, HeaderName, HeaderValue};
use wreq::redirect::Policy;

use crate::cache::{Cache, MAX_ENTRY};
use crate::cookies::{Jar, NoCookies};
use crate::error::{ErrorKind, NetError};
use crate::flights::{Flights, Joined, Leading, MAX_BYTES};
use crate::har::{Recording, Replay};
use crate::identity::Identity;
use crate::limiter::Limiter;
use crate::lists::Blocklist;
use crate::private::{self, PublicOnly};
use crate::request::{Credentials, Request};
use crate::response::{Head, Keeping, Kept, Reads, Response};
use crate::robots::Rules;
use crate::watch::{Ending, Verdict, Watch, Watched, Watcher};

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
    /// Keep answers, and ask again only as their headers allow (RFC 9111).
    pub cache: bool,
    /// Obey each host's `robots.txt`: do not ask for what it refuses a
    /// crawler, and wait between asks as it asks (RFC 9309).
    pub robots: bool,
    /// Addresses not to ask for, each a whole one in which `*` stands for
    /// anything, in either case.
    pub blocked: Vec<String>,
    /// The least time between two requests to one host.
    pub rate_limit: Option<Duration>,
    /// Requests on their way together that are the same share one download.
    pub single_flight: bool,
    /// Reach the public internet only: not this machine, nor the networks it
    /// is on, whatever name they go by. The proxies of the system are left
    /// out then, since what they reach is theirs to say.
    pub public_only: bool,
    /// Lists of what not to load, as ad blockers keep them.
    pub blocklist: Blocklist,
    /// Where answers any visitor may have are kept from one run to the next.
    pub cache_dir: Option<PathBuf>,
    /// Certificates to trust beside the usual ones, as PEM.
    pub authorities: Option<Arc<str>>,
    /// Trust any certificate, so that anybody on the way may read along.
    pub insecure: bool,
    /// Where each request and its answer are written down.
    pub record: Option<Recording>,
    /// What to answer every request from, in place of the network.
    pub replay: Option<Replay>,
}

impl ClientOptions {
    /// Which of the blocked addresses this one is like, if any.
    pub fn blocks(&self, url: &str) -> Option<&str> {
        let blocked = self.blocked.iter().map(String::as_str);
        blocked.into_iter().find(|pattern| like(pattern, url))
    }
}

/// Whether `text` is as `pattern` says, `*` standing for anything.
pub fn like(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.as_bytes(), text.as_bytes());
    let (mut p, mut t) = (0, 0);
    // The last `*`, and how much of the text it stands for so far.
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if pattern.get(p) == Some(&b'*') {
            star = Some((p, t));
            p += 1;
        } else if pattern
            .get(p)
            .is_some_and(|c| c.eq_ignore_ascii_case(&text[t]))
        {
            p += 1;
            t += 1;
        } else if let Some((at, taken)) = star {
            star = Some((at, taken + 1));
            p = at + 1;
            t = taken + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == b'*')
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
            cache: true,
            robots: false,
            blocked: Vec::new(),
            rate_limit: None,
            single_flight: true,
            public_only: false,
            blocklist: Blocklist::default(),
            cache_dir: None,
            authorities: None,
            insecure: false,
            record: None,
            replay: None,
        }
    }
}

/// A client with one identity.
///
/// It is cheap to clone in spirit: connections are pooled inside it, so one
/// client serves a whole session, with one cookie jar, one cache and one
/// notion of each host's `robots.txt`.
#[derive(Clone)]
pub struct Client {
    inner: wreq::Client,
    identity: Identity,
    options: ClientOptions,
    jar: Jar,
    cache: Cache,
    limiter: Limiter,
    flights: Flights,
    watch: Watcher,
    /// What each host's `robots.txt` says, asked once a session.
    rules: Arc<Mutex<HashMap<String, Arc<Rules>>>>,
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
        Self::with_jar(identity, options, Jar::default(), None)
    }

    /// A client over the transport of `shared`'s, keeping what it keeps.
    fn with_jar(
        identity: Identity,
        options: &ClientOptions,
        jar: Jar,
        shared: Option<&Client>,
    ) -> Result<Self, NetError> {
        let mut builder = wreq::Client::builder()
            .redirect(following(options))
            .pool_idle_timeout(options.pool_idle_timeout)
            .pool_max_idle_per_host(options.pool_max_idle_per_host);
        if options.cookies {
            builder = builder.cookie_provider(jar.store());
        }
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
        if options.public_only {
            let proxy = match &options.proxy {
                ProxySetting::Url(url) => Url::parse(url).ok(),
                _ => None,
            };
            let proxy = proxy.and_then(|url| url.host_str().map(str::to_owned));
            builder = builder.dns_resolver(PublicOnly { proxy });
        }
        if options.insecure {
            builder = builder.tls_cert_verification(false);
        } else if let Some(pem) = &options.authorities {
            builder = builder.tls_cert_store(trusting(pem)?);
        }
        match &options.proxy {
            ProxySetting::System if options.public_only => builder = builder.no_proxy(),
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
            jar,
            cache: shared.map_or_else(
                || Cache::at(options.cache_dir.clone()),
                |client| client.cache.clone(),
            ),
            limiter: shared.map_or_else(Limiter::default, |client| client.limiter.clone()),
            flights: Flights::default(),
            watch: shared.map_or_else(Watcher::default, |client| client.watch.clone()),
            rules: shared.map_or_else(
                || Arc::new(Mutex::new(HashMap::new())),
                |client| Arc::clone(&client.rules),
            ),
        })
    }

    /// Anonymous CORS subresources use a fresh cookie-free transport and
    /// never inherit application headers (including Authorization). A
    /// request can still ask for the jar with [`Credentials::OtherOrigin`].
    pub fn anonymous(&self) -> Result<Self, NetError> {
        let mut identity = self.identity.clone();
        identity.extra_headers.clear();
        Self::with_jar(
            identity,
            &ClientOptions {
                cookies: false,
                ..self.options.clone()
            },
            self.jar.clone(),
            Some(self),
        )
    }

    /// The same session, its cookies and what it keeps of hosts, asking as
    /// another identity or with other options, and watched by `watch`.
    pub fn variant(
        &self,
        identity: &Identity,
        options: &ClientOptions,
        watch: Option<Arc<dyn Watch>>,
    ) -> Result<Self, NetError> {
        // What the transport has no part in takes no new one.
        let transport = ClientOptions {
            cache: options.cache,
            robots: options.robots,
            blocked: options.blocked.clone(),
            rate_limit: options.rate_limit,
            single_flight: options.single_flight,
            blocklist: options.blocklist.clone(),
            record: options.record.clone(),
            replay: options.replay.clone(),
            ..self.options.clone()
        };
        let mut client = if *identity == self.identity && *options == transport {
            Self {
                options: options.clone(),
                ..self.clone()
            }
        } else {
            Self::with_jar(identity.clone(), options, self.jar.clone(), Some(self))?
        };
        client.watch = Watcher(watch);
        Ok(client)
    }

    /// The session's cookies, unless it keeps none.
    pub fn cookies(&self) -> Option<&Jar> {
        self.options.cookies.then_some(&self.jar)
    }

    /// Restrictions shared by the loader's script request transports.
    pub fn options(&self) -> &ClientOptions {
        &self.options
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// How many answers are kept from asking again.
    pub fn cached(&self) -> usize {
        self.cache.len()
    }

    /// Send a request and wait for its head.
    ///
    /// What is kept and fresh answers at once. Otherwise the request waits
    /// its turn at the host, after `robots.txt` was asked whether it may
    /// come at all, and what was kept and stale is asked about rather than
    /// asked for again.
    ///
    /// A session that is watched asks its watcher first, who may change the
    /// request or answer it.
    pub async fn send(&self, request: &Request) -> Result<Response, NetError> {
        match (&self.watch.0, &self.options.record) {
            (None, None) => self.ask(request).await,
            (None, Some(record)) => {
                let record: Arc<dyn Watch> = Arc::new(record.clone());
                self.watched(&record, request, None).await
            }
            (Some(watch), record) => self.watched(watch, request, record.as_ref()).await,
        }
    }

    /// Send a request that `watch` hears of, and then a recording.
    fn watched<'a>(
        &'a self,
        watch: &'a Arc<dyn Watch>,
        request: &'a Request,
        record: Option<&'a Recording>,
    ) -> Pin<Box<dyn Future<Output = Result<Response, NetError>> + Send + 'a>> {
        Box::pin(async move {
            let sent = self.sent_headers(request)?;
            let (id, verdict) = watch.before(request, &sent).await;
            let mut watched = Watched {
                watch: watch.clone(),
                id,
                request: request.clone(),
                over: false,
            };
            let answer = match verdict {
                Verdict::Continue(changes) => {
                    watched.request = request.clone().changed(changes);
                    match record {
                        None => self.ask(&watched.request).await,
                        Some(record) => {
                            let record: Arc<dyn Watch> = Arc::new(record.clone());
                            self.watched(&record, &watched.request, None).await
                        }
                    }
                }
                Verdict::Fail(why) => Err(NetError::new(ErrorKind::Blocked, why)),
                Verdict::Fulfil {
                    status,
                    headers,
                    body,
                } => {
                    let head = Head {
                        status,
                        headers,
                        url: request.url().to_owned(),
                        http_version: "1.1",
                    };
                    Ok(Response::from_kept(head, body))
                }
            };
            match answer {
                Ok(response) => {
                    let lasting = response.mime() == Some("text/event-stream");
                    watched.tell(Ending::Answered {
                        url: response.url(),
                        status: response.status(),
                        headers: response.headers(),
                        lasting,
                    });
                    Ok(if lasting {
                        response
                    } else {
                        response.watched(watched)
                    })
                }
                Err(error) => {
                    watched.tell(Ending::Failed(&error));
                    Err(error)
                }
            }
        })
    }

    async fn ask(&self, request: &Request) -> Result<Response, NetError> {
        check_url(request.url())?;
        if let Some(pattern) = self.options.blocks(request.url()) {
            return Err(NetError::new(
                ErrorKind::Blocked,
                format!("{} is blocked by {pattern:?}", request.url()),
            ));
        }
        if let Some(rule) = self.options.blocklist.refuses(request) {
            return Err(NetError::new(
                ErrorKind::Blocked,
                format!("{} is on a blocklist: {rule}", request.url()),
            ));
        }
        if let Some(replay) = &self.options.replay {
            let (head, body) = replay.answer(request)?;
            return Ok(Response::from_kept(head, body));
        }
        if self.options.public_only {
            check_public(request.url())?;
        }
        let sent = self.sent_headers(request)?;
        let get = request.method() == "GET" && request.body().is_none();
        if get && let Some(fresh) = self.cache.fresh(request, &sent, Instant::now()) {
            return Ok(fresh);
        }
        if !get {
            // What may change a resource makes what was kept for it stale.
            self.cache.forget(request.url());
        }
        let stale = self.cache.to_check(request, &sent);
        // The same request on its way together shares one download.
        // Ask until this one goes itself, or an answer on its way is had.
        let flight = if stale.is_none() && self.options.single_flight {
            loop {
                match self.flights.enter(request) {
                    Some(Joined::Follows(flight)) => match flight.answer().await {
                        Ok((head, body)) => return Ok(Response::from_kept(head, body)),
                        // It could not be shared: ask again.
                        Err(_) => continue,
                    },
                    // The one this request leads, if it leads.
                    other => {
                        break other.and_then(|joined| match joined {
                            Joined::Leads(flight) => Some(flight),
                            Joined::Follows(_) => None,
                        });
                    }
                }
            }
        } else {
            None
        };
        // Until the answer has a head, giving up is this one's to say.
        let mut leading = flight.map(Leading::new);
        let rules = self.permits(request).await?;
        self.limiter
            .wait(&host_of(request.url()), self.least(&rules))
            .await;
        // What is asked about is not kept anew: it is kept already.
        let (asking, check) = (stale.is_some(), stale.unwrap_or_default());
        let response = match self
            .transmit(
                request,
                &sent,
                &check,
                leading.as_ref().and_then(Leading::flight).cloned(),
                !asking,
            )
            .await
        {
            Ok(response) => response,
            Err(error) => {
                if let Some(flight) = leading.as_ref().and_then(Leading::flight) {
                    flight.land(Err(error.clone()));
                }
                return Err(error);
            }
        };
        if let Some(leading) = leading.take() {
            leading.armed();
        }
        // The server says what it said before still stands.
        if response.status() == 304
            && let Some(again) = self.cache.confirmed(request, &sent)
        {
            return Ok(again);
        }
        Ok(response)
    }

    /// Put the request on the wire, with `check` besides its own headers,
    /// keeping what its body reads for the cache and for a flight.
    async fn transmit(
        &self,
        request: &Request,
        sent: &[(String, String)],
        check: &[(String, String)],
        flight: Option<Arc<crate::flights::Flight>>,
        cacheable: bool,
    ) -> Result<Response, NetError> {
        let method = Method::from_bytes(request.method().as_bytes())
            .map_err(|error| NetError::new(ErrorKind::Request, error.to_string()))?;
        let mut outgoing = self.inner.request(method, request.url());
        match request.body() {
            Some(body) => outgoing = outgoing.body(body.data.clone()),
            // Servers want to hear that nothing follows.
            None if matches!(request.method(), "POST" | "PUT" | "PATCH") => {
                outgoing = outgoing.header("content-length", "0");
            }
            None => {}
        }
        match request.credentials() {
            Credentials::All => {}
            Credentials::OtherOrigin => {
                outgoing = outgoing.cookie_provider(self.jar.for_other_origin(request.referrer()));
            }
            Credentials::None => outgoing = outgoing.cookie_provider(NoCookies),
        }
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
        for (name, value) in self.page_and_own_headers(request) {
            outgoing = outgoing.header(name.as_str(), value.as_str());
        }
        for (name, value) in check {
            outgoing = outgoing.header(name.as_str(), value.as_str());
        }
        let response = outgoing
            .send()
            .await
            .map_err(|error| NetError::from_wreq(&error))?;
        // What the body is kept for, as its head says: the cache when it
        // may be kept, and the flight for those waiting.
        let (client, request, sent) = (self.clone(), request.clone(), sent.to_vec());
        let cacheable = cacheable && self.options.cache;
        Ok(Response::from_wreq(response, move |head| {
            let cacheable = cacheable && client.cache.would_keep(&request, head);
            if flight.is_none() && !cacheable {
                return None;
            }
            let keeping = kept_for_cache(&client, &request, &sent, head.clone());
            Some(match &flight {
                None => Reads {
                    limit: MAX_ENTRY,
                    wanted: Arc::new(|_: usize| true) as Keeping,
                    done: keeping,
                },
                Some(flight) => {
                    let (wanted, landing) = flight.reading(head.clone(), cacheable);
                    Reads {
                        limit: MAX_BYTES,
                        wanted,
                        done: Box::new(move |kept| {
                            keeping(kept.clone());
                            landing(kept);
                        }),
                    }
                }
            })
        }))
    }

    /// Whether `robots.txt` lets the request be made, and what it says of
    /// waiting, when the session obeys it.
    async fn permits(&self, request: &Request) -> Result<Option<Arc<Rules>>, NetError> {
        if !self.options.robots {
            return Ok(None);
        }
        let url = Url::parse(request.url()).map_err(|error| {
            NetError::new(ErrorKind::InvalidUrl, format!("{}: {error}", request.url()))
        })?;
        let origin = url.origin().ascii_serialization();
        // Asking for the file itself is how anything else is allowed.
        if url.path() == "/robots.txt" && url.query().is_none() {
            return Ok(Some(Arc::new(Rules::everything())));
        }
        let rules = self.rules_of(&origin).await?;
        if !rules.allows(&url) {
            return Err(NetError::new(
                ErrorKind::Robots,
                format!("{origin}/robots.txt does not allow {}", request.url()),
            ));
        }
        Ok(Some(rules))
    }

    /// What the host's `robots.txt` says, asked once: without the cache,
    /// the limiter or the rules themselves in the way.
    async fn rules_of(&self, origin: &str) -> Result<Arc<Rules>, NetError> {
        if let Some(rules) = self
            .rules
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(origin)
            .cloned()
        {
            return Ok(rules);
        }
        let request = Request::new(format!("{origin}/robots.txt"), crate::Destination::Other)
            .with_header("accept", "text/plain");
        let rules = match self
            .transmit(&request, &self.sent_headers(&request)?, &[], None, false)
            .await
        {
            Ok(mut response) if response.is_ok() => {
                let text = response
                    .body_mut()
                    .read_to_end(Some(crate::robots::MAX_BYTES))
                    .await
                    .unwrap_or_default();
                Arc::new(Rules::parse(
                    &String::from_utf8_lossy(&text),
                    &self.product(),
                ))
            }
            // Not there, or not for us: everything is allowed (RFC 9309, §2.3.1.3).
            Ok(response) if (400..500).contains(&response.status()) => {
                Arc::new(Rules::everything())
            }
            // Not to be had: nothing is (RFC 9309, §2.3.1.4).
            _ => Arc::new(Rules::nothing()),
        };
        self.rules
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(origin.to_owned(), Arc::clone(&rules));
        Ok(rules)
    }

    /// The least time to wait between requests, as the session says and as
    /// the host asks.
    fn least(&self, rules: &Option<Arc<Rules>>) -> Option<Duration> {
        match (
            self.options.rate_limit,
            rules.as_ref().and_then(|rules| rules.crawl_delay()),
        ) {
            (Some(told), Some(asked)) => Some(told.max(asked)),
            (told, asked) => told.or(asked),
        }
    }

    /// The product token of the identity's user agent, as `robots.txt`
    /// names a crawler.
    fn product(&self) -> String {
        self.identity
            .user_agent()
            .split('/')
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned()
    }

    /// Every header the request goes with: the identity's, the ones a page
    /// adds for a request like this, and the caller's.
    fn sent_headers(&self, request: &Request) -> Result<Vec<(String, String)>, NetError> {
        let mut sent: Vec<(String, String)> = self
            .identity
            .base_headers()
            .into_iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), value))
            .collect();
        sent.extend(self.page_and_own_headers(request));
        Ok(sent)
    }

    /// The headers a page adds for a request like this one, which the
    /// caller's own replace, and then the caller's.
    fn page_and_own_headers(&self, request: &Request) -> Vec<(String, String)> {
        let mut headers: Vec<(String, String)> = request
            .page_headers(&self.identity)
            .into_iter()
            .filter(|(name, _)| {
                !request
                    .headers()
                    .iter()
                    .any(|(own, _)| own.eq_ignore_ascii_case(name))
            })
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        headers.extend(request.headers().iter().cloned());
        headers
    }
}

/// What to do with an answer's body once it has been read whole: the cache
/// keeps it, as its headers say.
fn kept_for_cache(
    client: &Client,
    request: &Request,
    sent: &[(String, String)],
    head: Head,
) -> Box<dyn FnOnce(Kept) + Send> {
    let (client, request, sent) = (client.clone(), request.clone(), sent.to_vec());
    Box::new(move |kept| {
        if let Kept::Whole(body) = kept {
            let known = request.credentials() != Credentials::None && client.jar.has(request.url());
            client
                .cache
                .keep(&request, head, body, &sent, known, SystemTime::now());
        }
    })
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

/// The host of an address, with its port when it is not the scheme's own:
/// what requests to it are counted by.
fn host_of(url: &str) -> String {
    Url::parse(url)
        .map(|url| url[Position::BeforeHost..Position::AfterPort].to_owned())
        .unwrap_or_default()
}

/// How many redirects are followed, and where to.
fn following(options: &ClientOptions) -> Policy {
    let limited = Policy::limited(options.max_redirects);
    if !options.public_only {
        return limited;
    }
    Policy::custom(
        move |attempt| match check_public(&attempt.uri.to_string()) {
            Ok(()) => limited.redirect(attempt),
            Err(error) => attempt.error(error),
        },
    )
}

/// Refuse an address that says it is of this machine or its networks.
fn check_public(url: &str) -> Result<(), NetError> {
    match Url::parse(url) {
        Ok(url) if !private::names_private(&url) => Ok(()),
        _ => Err(NetError::new(
            ErrorKind::Blocked,
            format!("{url} is not on the public internet"),
        )),
    }
}

/// The usual certificates, and these.
fn trusting(pem: &str) -> Result<wreq::tls::trust::CertStore, NetError> {
    wreq::tls::trust::CertStore::builder()
        .add_der_certs(webpki_root_certs::TLS_SERVER_ROOT_CERTS)
        .add_stack_pem_certs(pem)
        .build()
        .map_err(|error| NetError::new(ErrorKind::Tls, error.to_string()))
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
