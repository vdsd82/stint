//! A request on behalf of a page.

use url::Url;

use crate::destination::Destination;
use crate::identity::Identity;

/// A GET, described the way a page causes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    url: String,
    destination: Destination,
    /// The URL of the document or script that caused the request.
    referrer: Option<String>,
    /// Headers the caller insists on.
    headers: Vec<(String, String)>,
}

impl Request {
    pub fn new(url: impl Into<String>, destination: Destination) -> Self {
        Self {
            url: url.into(),
            destination,
            referrer: None,
            headers: Vec::new(),
        }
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

    pub(crate) fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    /// The headers a browser adds for a request like this one.
    pub(crate) fn page_headers(&self, identity: &Identity) -> Vec<(&'static str, String)> {
        // A browser profile's own `Accept` for a navigation is more faithful
        // than anything we could write for it.
        let keeps_profile_accept =
            self.destination == Destination::Document && !identity.is_honest();
        let mut headers = Vec::with_capacity(5);
        if !keeps_profile_accept {
            headers.push(("accept", self.destination.accept().to_owned()));
        }
        headers.push(("sec-fetch-dest", self.destination.as_str().to_owned()));
        headers.push(("sec-fetch-mode", self.destination.mode().to_owned()));
        headers.push(("sec-fetch-site", fetch_site(self.referrer(), &self.url)));
        if let Some(referer) = referer_for(self.referrer(), &self.url) {
            headers.push(("referer", referer));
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
