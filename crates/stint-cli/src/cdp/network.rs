//! The `Network` domain, and what of `Storage` and `Emulation` says who asks
//! and with what: cookies, headers, the user agent and its language.
use super::{BTreeMap, Shared, Target, Value, json};
use base64::{Engine, engine::general_purpose::STANDARD};
use stint_net::Jar;

/// A context's cookies as CDP has them, or those that go to `urls`.
fn cookies(jar: &Jar, urls: Option<&[&str]>) -> Result<Value, String> {
    let list: Vec<Value> = serde_json::from_str(&jar.save()).map_err(|e| e.to_string())?;
    let urls: Option<Vec<_>> =
        urls.map(|urls| urls.iter().flat_map(|url| url::Url::parse(url)).collect());
    let mut found = Vec::new();
    for mut cookie in list {
        let text = |key: &str| cookie[key].as_str().unwrap_or("");
        if let Some(urls) = &urls
            && !urls.iter().any(|url| {
                goes(url, text("domain"), text("path")) && (cookie["secure"] != true || secure(url))
            })
        {
            continue;
        }
        let size = text("name").len() + text("value").len();
        let ends = cookie["expires"].as_f64().filter(|at| *at > 0.0);
        cookie["size"] = json!(size);
        cookie["session"] = json!(ends.is_none());
        cookie["expires"] = json!(ends.unwrap_or(-1.0));
        cookie["priority"] = json!("Medium");
        cookie["sourceScheme"] = json!("Unset");
        cookie["sourcePort"] = json!(-1);
        found.push(cookie);
    }
    Ok(json!({"cookies":found}))
}

fn secure(url: &url::Url) -> bool {
    url.scheme() == "https" || matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// Whether a cookie of this domain and path goes to `url`.
fn goes(url: &url::Url, domain: &str, path: &str) -> bool {
    let host = url.host_str().unwrap_or("");
    let below = domain.starts_with('.') && host.ends_with(domain);
    let rest = url.path().strip_prefix(path);
    (below || host == domain.trim_start_matches('.'))
        && rest.is_some_and(|rest| rest.is_empty() || path.ends_with('/') || rest.starts_with('/'))
}

fn set(jar: &Jar, list: &Value) -> Result<(), String> {
    let list = list.as_array().ok_or("Missing cookies")?;
    // All of them or none.
    Jar::default().load(&json!(list).to_string())?;
    // One that has ended takes away what it would replace.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.map_or(0.0, |t| t.as_secs_f64());
    for ended in list {
        if ended["expires"]
            .as_f64()
            .is_some_and(|at| at > 0.0 && at <= now)
        {
            remove(jar, ended)?;
        }
    }
    jar.load(&json!(list).to_string()).map(drop)
}

fn remove(jar: &Jar, p: &Value) -> Result<(), String> {
    let name = p["name"].as_str().ok_or("Missing cookie name")?;
    let url = p["url"].as_str().and_then(|url| url::Url::parse(url).ok());
    let host = url.as_ref().and_then(url::Url::host_str);
    let domain = p["domain"].as_str().or(host);
    let domain = domain.ok_or("At least one of the url and domain needs to be specified")?;
    jar.remove(Some(name), Some(domain), p["path"].as_str());
    Ok(())
}

/// Carry out a command about the cookies of a context. [`None`] for any
/// other.
pub(super) fn storage(
    contexts: &BTreeMap<String, Shared>,
    method: &str,
    p: &Value,
) -> Option<Result<Value, String>> {
    let act: fn(&Jar, &Value) -> Result<Value, String> = match method {
        "Storage.getCookies" => |jar, _| cookies(jar, None),
        "Storage.setCookies" => |jar, p| set(jar, &p["cookies"]).map(|()| json!({})),
        "Storage.clearCookies" => |jar, _| {
            jar.remove(None, None, None);
            Ok(json!({}))
        },
        _ => return None,
    };
    let context = p["browserContextId"].as_str().unwrap_or("default");
    let context = contexts.get(context).ok_or("No such browser context");
    Some(match context {
        Ok(context) => context.cookies().and_then(|jar| act(jar, p)),
        Err(message) => Err(message.into()),
    })
}

fn texts(list: &Value) -> Vec<&str> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

impl Target {
    /// Carry out a command of the `Network` domain, or one about who asks.
    /// [`None`] for any other.
    pub(super) fn network(&mut self, method: &str, p: &Value) -> Option<Result<Value, String>> {
        let done = match method {
            "Network.enable" | "Network.disable" => Ok(()),
            "Network.getCookies" => {
                let mut urls = texts(&p["urls"]);
                if urls.is_empty() {
                    urls.push(&self.tab.url);
                }
                let jar = self.tab.cookies();
                return Some(jar.and_then(|jar| cookies(jar, Some(&urls))));
            }
            "Network.getAllCookies" => {
                return Some(self.tab.cookies().and_then(|jar| cookies(jar, None)));
            }
            "Network.setCookie" => {
                let mut cookie = p.clone();
                if cookie["url"].is_null() && cookie["domain"].is_null() {
                    cookie["url"] = json!(self.tab.url);
                }
                let set = self.tab.cookies();
                let set = set.and_then(|jar| set_one(jar, cookie));
                return Some(set.map(|()| json!({"success":true})));
            }
            "Network.setCookies" => self.tab.cookies().and_then(|jar| set(jar, &p["cookies"])),
            "Network.deleteCookies" => self.tab.cookies().and_then(|jar| remove(jar, p)),
            "Network.clearBrowserCookies" => {
                self.tab.cookies().map(|jar| jar.remove(None, None, None))
            }
            "Network.setExtraHTTPHeaders" => {
                let headers = p["headers"].as_object().into_iter().flatten();
                let headers = headers.filter_map(|(name, value)| {
                    Some((name.to_ascii_lowercase(), value.as_str()?.to_owned()))
                });
                self.wire.set_headers(headers.collect());
                Ok(())
            }
            "Network.setUserAgentOverride" | "Emulation.setUserAgentOverride" => {
                let identity = &mut self.tab.options.identity;
                let agent = p["userAgent"].as_str().filter(|agent| !agent.is_empty());
                identity.user_agent = agent.map(str::to_owned);
                if let Some(language) = p["acceptLanguage"].as_str().filter(|l| !l.is_empty()) {
                    identity.accept_language = language.into();
                }
                Ok(())
            }
            "Emulation.setLocaleOverride" => {
                let locale = p["locale"].as_str().filter(|l| !l.is_empty());
                let locale = locale.map(|locale| locale.replace('_', "-"));
                let usual = || stint_net::Identity::honest().accept_language;
                self.tab.options.identity.accept_language = locale.unwrap_or_else(usual);
                Ok(())
            }
            "Network.setCacheDisabled" => {
                self.tab.options.network.cache = p["cacheDisabled"] != true;
                Ok(())
            }
            "Network.setBlockedURLs" => {
                let listed = p["urlPatterns"].as_array().into_iter().flatten();
                let listed = listed.filter(|p| p["block"] != false);
                let mut urls: Vec<String> = listed
                    .filter_map(|p| p["urlPattern"].as_str().map(str::to_owned))
                    .collect();
                urls.extend(texts(&p["urls"]).into_iter().map(str::to_owned));
                self.wire.block(urls);
                Ok(())
            }
            "Network.setBypassServiceWorker" => {
                // Until it is taken back, the pages find none.
                let bypass = p["bypass"] == true;
                self.tab.bypass_service_workers(bypass);
                Ok(())
            }
            "Network.getResponseBody" if p["requestId"] != self.loader_id() => {
                let body = self.wire.body(&p["requestId"]);
                let body = body.ok_or("No resource with given identifier found");
                return Some(body.map_err(str::to_owned).map(|body| {
                    match std::str::from_utf8(&body) {
                        Ok(text) => json!({"body":text,"base64Encoded":false}),
                        Err(_) => json!({"body":STANDARD.encode(&body),"base64Encoded":true}),
                    }
                }));
            }
            _ => return None,
        };
        Some(done.map(|()| json!({})))
    }
}

fn set_one(jar: &Jar, cookie: Value) -> Result<(), String> {
    set(jar, &json!([cookie]))
}
