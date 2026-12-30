//! A request on behalf of a page.

use bytes::Bytes;
use url::Url;

use crate::destination::Destination;
use crate::identity::Identity;

/// What a request sends. It may hold a password, so it never prints.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Body {
    pub(crate) mime: String,
    pub(crate) data: Bytes,
}

impl std::fmt::Debug for Body {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Body({}, {} bytes)", self.mime, self.data.len())
    }
}

/// Which of the session's cookies go with a request, and may come back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Credentials {
    /// All that match the address.
    #[default]
    All,
    /// Those `SameSite` lets a page of another origin use.
    OtherOrigin,
    None,
}

/// A GET, or a POST when it has a body, unless the caller names another
/// method, described the way a page causes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    url: String,
    destination: Destination,
    /// The URL of the document or script that caused the request.
    referrer: Option<String>,
    /// Headers the caller insists on.
    headers: Vec<(String, String)>,
    body: Option<Body>,
    method: Option<String>,
    credentials: Credentials,
    /// The frame that is to show what comes, for who watches the requests.
    shower: Option<Shower>,
}

/// The frame a document is asked for, as its page counts them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shower {
    pub frame: u64,
    /// The frame that shows that one.
    pub over: u64,
    /// The number the document will have.
    pub document: u64,
}

impl Request {
    pub fn new(url: impl Into<String>, destination: Destination) -> Self {
        Self {
            url: url.into(),
            destination,
            referrer: None,
            headers: Vec::new(),
            body: None,
            method: None,
            credentials: Credentials::All,
            shower: None,
        }
    }

    /// The same request, for what a frame of a page is to show.
    pub fn shown_in_frame(mut self) -> Self {
        self.destination = Destination::Iframe;
        self
    }

    /// Say which frame is to show what comes.
    pub fn for_frame(mut self, shower: Shower) -> Self {
        self.shower = Some(shower);
        self
    }

    pub fn shower(&self) -> Option<Shower> {
        self.shower
    }

    /// Send `data` with POST, as a submitted form is.
    pub fn with_form(mut self, mime: impl Into<String>, data: impl Into<String>) -> Self {
        self.body = Some(Body {
            mime: mime.into(),
            data: Bytes::from(data.into()),
        });
        self
    }

    /// Send `data` as it is. Its type, if any, is among the headers.
    pub fn with_body(mut self, data: impl Into<Bytes>) -> Self {
        self.body = Some(Body {
            mime: String::new(),
            data: data.into(),
        });
        self
    }

    pub fn with_method(mut self, method: impl Into<String>) -> Self {
        self.method = Some(method.into());
        self
    }

    pub fn with_credentials(mut self, credentials: Credentials) -> Self {
        self.credentials = credentials;
        self
    }

    pub fn method(&self) -> &str {
        match &self.method {
            Some(method) => method,
            None if self.body.is_some() => "POST",
            None => "GET",
        }
    }

    pub fn credentials(&self) -> Credentials {
        self.credentials
    }

    pub fn is_post(&self) -> bool {
        self.method() == "POST"
    }

    /// The body it sends, if it has one.
    pub fn data(&self) -> Option<&Bytes> {
        self.body.as_ref().map(|body| &body.data)
    }

    /// The request as a watcher changed it.
    pub(crate) fn changed(mut self, changes: crate::watch::Changes) -> Self {
        if let Some(url) = changes.url {
            self.url = url;
        }
        if let Some(method) = changes.method {
            self.method = Some(method);
        }
        for (name, value) in changes.headers {
            self.headers
                .retain(|(own, _)| !own.eq_ignore_ascii_case(&name));
            self.headers.push((name, value));
        }
        if let Some(data) = changes.body {
            match &mut self.body {
                Some(body) => body.data = data,
                None => self = self.with_body(data),
            }
        }
        self
    }

    pub(crate) fn body(&self) -> Option<&Body> {
        self.body.as_ref()
    }

    /// The request was caused by the page or script at `referrer`.
    pub fn with_referrer(mut self, referrer: impl Into<String>) -> Self {
        self.referrer = Some(referrer.into());
        self
    }

    /// Send `value` for `name`, in place of what the page would have sent.
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn destination(&self) -> Destination {
        self.destination
    }

    pub fn referrer(&self) -> Option<&str> {
        self.referrer.as_deref()
    }

    /// As much of the referrer as the server is told, which is what a
    /// document says of itself.
    pub fn referer(&self) -> Option<String> {
        referer_for(self.referrer(), &self.url)
    }

    pub(crate) fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    /// The headers a browser adds for a request like this one.
    pub(crate) fn page_headers(&self, identity: &Identity) -> Vec<(&'static str, String)> {
        // A browser profile's own `Accept` for a navigation is more faithful
        // than anything we could write for it.
        let keeps_profile_accept =
            self.destination == Destination::Document && !identity.is_honest();
        let mut headers = Vec::with_capacity(7);
        if !keeps_profile_accept {
            headers.push(("accept", self.destination.accept().to_owned()));
        }
        headers.push(("sec-fetch-dest", self.destination.as_str().to_owned()));
        headers.push(("sec-fetch-mode", self.destination.mode().to_owned()));
        headers.push(("sec-fetch-site", fetch_site(self.referrer(), &self.url)));
        if let Some(referer) = referer_for(self.referrer(), &self.url) {
            headers.push(("referer", referer));
        }
        // Sites check where a form came from before they act on it.
        if !matches!(self.method(), "GET" | "HEAD")
            && let Some(from) = self.referrer().and_then(|from| Url::parse(from).ok())
        {
            headers.push(("origin", from.origin().ascii_serialization()));
        }
        if let Some(body) = &self.body
            && !body.mime.is_empty()
        {
            headers.push(("content-type", body.mime.clone()));
        }
        headers
    }
}

/// The `Sec-Fetch-Site` value: how the target stands to its referrer.
///
/// Origins of different hosts are reported as `cross-site` even when they
/// share a registrable domain, which needs a public suffix list to tell.
fn fetch_site(referrer: Option<&str>, target: &str) -> String {
    let Some(referrer) = referrer.and_then(|referrer| Url::parse(referrer).ok()) else {
        return "none".to_owned();
    };
    match Url::parse(target) {
        Ok(target) if target.origin() == referrer.origin() => "same-origin",
        Ok(_) => "cross-site",
        Err(_) => "none",
    }
    .to_owned()
}

/// The `Referer` under the `strict-origin-when-cross-origin` policy: the full
/// URL for a same-origin target, the origin alone for any other.
fn referer_for(referrer: Option<&str>, target: &str) -> Option<String> {
    let referrer = Url::parse(referrer?).ok()?;
    let target = Url::parse(target).ok()?;
    let mut sent = referrer;
    if sent.origin() != target.origin() {
        sent.set_path("/");
        sent.set_query(None);
    }
    sent.set_fragment(None);
    let _ = sent.set_username("");
    let _ = sent.set_password(None);
    Some(sent.to_string())
}
