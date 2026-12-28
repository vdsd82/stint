//! Who the client says it is.
//!
//! The default identity is honest: the user agent names Stint and nothing
//! pretends otherwise. An emulated identity instead presents as a browser,
//! down to its TLS fingerprint and HTTP/2 settings, which is something the
//! operator chooses on purpose and can answer for.

use std::borrow::Cow;

use wreq::IntoEmulation;
use wreq::header::USER_AGENT;
use wreq_util::{Emulation, Platform as WirePlatform, Profile};

/// The user agent of the honest identity.
pub const HONEST_USER_AGENT: &str = concat!("Stint/", env!("CARGO_PKG_VERSION"));

/// The browser an emulated identity presents as.
///
/// Each stands for the most recent profile `wreq` ships.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Browser {
    /// No emulation. The user agent names Stint.
    #[default]
    Honest,
    Chrome,
    Firefox,
    Safari,
}

/// The operating system an emulated identity presents as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Platform {
    #[default]
    Windows,
    Macos,
    Linux,
    Android,
    Ios,
}

impl Platform {
    /// The platform this binary runs on, as browsers name it.
    pub fn host() -> Self {
        match std::env::consts::OS {
            "macos" => Self::Macos,
            "windows" => Self::Windows,
            "android" => Self::Android,
            "ios" => Self::Ios,
            _ => Self::Linux,
        }
    }
}

/// Everything a request says about who is making it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub browser: Browser,
    pub platform: Platform,
    /// Replaces the user agent of the browser profile, when set.
    pub user_agent: Option<String>,
    pub accept_language: String,
    /// Sent with every request, after the identity's own headers.
    pub extra_headers: Vec<(String, String)>,
}

impl Default for Identity {
    fn default() -> Self {
        Self::honest()
    }
}

impl Identity {
    pub fn honest() -> Self {
        Self {
            browser: Browser::Honest,
            platform: Platform::default(),
            user_agent: None,
            accept_language: "en-US,en;q=0.9".to_owned(),
            extra_headers: Vec::new(),
        }
    }

    /// An identity presenting as `browser` running on `platform`.
    pub fn emulated(browser: Browser, platform: Platform) -> Self {
        Self {
            browser,
            platform,
            ..Self::honest()
        }
    }

    pub fn with_user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = Some(user_agent.into());
        self
    }

    pub fn is_honest(&self) -> bool {
        self.browser == Browser::Honest
    }

    /// The headers sent with every request: the user agent, the language and
    /// the operator's own. A browser profile's user agent is left to it.
    pub(crate) fn base_headers(&self) -> Vec<(String, String)> {
        let mut headers = Vec::with_capacity(2 + self.extra_headers.len());
        match (&self.user_agent, self.is_honest()) {
            (Some(agent), _) => {
                headers.push(("user-agent".to_owned(), agent.clone()));
            }
            (None, true) => {
                headers.push(("user-agent".to_owned(), HONEST_USER_AGENT.to_owned()));
            }
            (None, false) => {}
        }
        headers.push(("accept-language".to_owned(), self.accept_language.clone()));
        headers.extend(self.extra_headers.iter().cloned());
        headers
    }

    /// The user agent every request carries.
    pub fn user_agent(&self) -> Cow<'_, str> {
        if let Some(agent) = &self.user_agent {
            return Cow::Borrowed(agent);
        }
        match self.emulation() {
            None => Cow::Borrowed(HONEST_USER_AGENT),
            Some(emulation) => Cow::Owned(profile_user_agent(emulation)),
        }
    }

    /// The transport emulation, when the identity has one.
    pub(crate) fn emulation(&self) -> Option<Emulation> {
        let profile = match self.browser {
            Browser::Honest => return None,
            Browser::Chrome => Profile::Chrome149,
            Browser::Firefox => Profile::Firefox151,
            Browser::Safari => Profile::Safari26_4,
        };
        let platform = match self.platform {
            Platform::Macos => WirePlatform::MacOS,
            Platform::Linux => WirePlatform::Linux,
            Platform::Windows => WirePlatform::Windows,
            Platform::Android => WirePlatform::Android,
            Platform::Ios => WirePlatform::IOS,
        };
        Some(
            Emulation::builder()
                .profile(profile)
                .platform(platform)
                .build(),
        )
    }
}

/// The user agent of a browser profile.
fn profile_user_agent(emulation: Emulation) -> String {
    emulation
        .into_emulation()
        .headers
        .get(USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}
