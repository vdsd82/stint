//! Bridge from a realm's asynchronous requests to the loader. Only the
//! loader performs I/O. Callbacks stay on the isolate's thread.
use crate::interop::{self, Args, Rv};
use stint_js::{Engine, JsError};
use v8::{Global, PinScope};

/// How a request treats another origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The server must agree to it.
    Cors,
    /// The page cannot read the answer.
    NoCors,
}

/// When a request carries cookies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Include {
    Never,
    SameOrigin,
    Always,
}

impl Include {
    pub fn same_origin(self) -> bool {
        self != Self::Never
    }
    pub fn other_origins(self) -> bool {
        self == Self::Always
    }
}

/// A request a script made.
#[derive(Clone, Debug)]
pub struct Call {
    pub url: String,
    pub xhr: bool,
    pub method: String,
    pub body: Option<Vec<u8>>,
    /// Headers the page set itself.
    pub headers: Vec<(String, String)>,
    /// Whether it goes to another origin than the page's.
    pub cross_origin: bool,
    pub mode: Mode,
    pub credentials: Include,
}

pub struct Pending {
    pub call: Call,
    callback: Global<v8::Function>,
}

/// Whether any page may send this header anywhere, since a form could have
/// caused much the same request.
pub fn simple_header(name: &str, value: &str) -> bool {
    let odd = |byte: u8| (byte < 0x20 && byte != b'\t') || b"\"():<>?@[\\]{}\x7f".contains(&byte);
    if value.len() > 128 {
        return false;
    }
    match name.to_ascii_lowercase().as_str() {
        "accept" => !value.bytes().any(odd),
        "accept-language" | "content-language" => value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b" *,-.;=".contains(&byte)),
        "content-type" => {
            let essence = value.split(';').next().unwrap_or_default().trim();
            !value.bytes().any(odd)
                && [
                    "application/x-www-form-urlencoded",
                    "multipart/form-data",
                    "text/plain",
                ]
                .iter()
                .any(|simple| essence.eq_ignore_ascii_case(simple))
        }
        _ => false,
    }
}

/// How far inside a host is: 0 on the internet, 1 on a private network, 2
/// on this machine. Names are taken at their word, not looked up.
fn depth(url: &url::Url) -> u8 {
    let v4 = |ip: std::net::Ipv4Addr| {
        let [a, b, ..] = ip.octets();
        if ip.is_loopback() || ip.is_unspecified() {
            2
        } else {
            u8::from(ip.is_private() || ip.is_link_local() || (a == 100 && b & 0xc0 == 64))
        }
    };
    match url.host() {
        Some(url::Host::Ipv4(ip)) => v4(ip),
        Some(url::Host::Ipv6(ip)) => match ip.to_ipv4_mapped() {
            Some(ip) => v4(ip),
            None if ip.is_loopback() || ip.is_unspecified() => 2,
            None => u8::from(ip.is_unique_local() || ip.is_unicast_link_local()),
        },
        Some(url::Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            if name == "localhost" || name.ends_with(".localhost") {
                2
            } else {
                u8::from(name.ends_with(".local"))
            }
        }
        None => 0,
    }
}

/// Why a page at `base` may not even ask `url`.
fn refused(base: &url::Url, url: &url::Url) -> Option<&'static str> {
    if !matches!(url.scheme(), "http" | "https") {
        Some("Only http and https requests are supported")
    } else if !url.username().is_empty() || url.password().is_some() {
        Some("Request URLs cannot include credentials")
    } else if base.origin() == url.origin() {
        None
    } else if depth(url) > depth(base) {
        Some("A page cannot reach further into the local network than it is")
    } else if base.scheme() == "https" && url.scheme() == "http" {
        Some("A secure page cannot make insecure requests")
    } else {
        None
    }
}

/// The bytes of a string or of a `Uint8Array`.
fn body<'s>(
    scope: &mut PinScope<'s, '_>,
    args: &Args<'s>,
    index: i32,
) -> Result<Option<Vec<u8>>, interop::Thrown> {
    let value = args.get(index);
    if value.is_null_or_undefined() {
        return Ok(None);
    }
    if let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(value) {
        let mut bytes = vec![0; view.byte_length()];
        view.copy_contents(&mut bytes);
        return Ok(Some(bytes));
    }
    interop::string_arg(scope, args, index).map(|text| Some(text.into_bytes()))
}

fn enqueue<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let input = interop::string_arg(scope, &args, 0)?;
        let xhr = args.get(1).is_true();
        let callback = interop::optional_function_arg(scope, &args, 2)?
            .ok_or_else(|| interop::illegal(scope))?;
        // One to a line; `web.js` has checked them.
        let mut headers: Vec<(String, String)> = interop::string_arg(scope, &args, 3)?
            .lines()
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let method = interop::string_arg(scope, &args, 4)?;
        let body = body(scope, &args, 5)?;
        let credentials = match interop::string_arg(scope, &args, 6)?.as_str() {
            "omit" => Include::Never,
            "include" => Include::Always,
            _ => Include::SameOrigin,
        };
        let mode = interop::string_arg(scope, &args, 7)?;
        let base = interop::world(scope).url.clone();
        let base = url::Url::parse(&base).map_err(|_| interop::throw(scope, "Invalid origin"))?;
        let mut url = base
            .join(&input)
            .map_err(|_| interop::throw(scope, "Invalid URL"))?;
        if let Some(why) = refused(&base, &url) {
            return Err(interop::throw(scope, why));
        }
        let cross_origin = base.origin() != url.origin();
        if cross_origin && mode == "same-origin" {
            return Err(interop::throw(scope, "The request is not same-origin"));
        }
        let mode = if mode == "no-cors" {
            if !matches!(method.as_str(), "GET" | "HEAD" | "POST") {
                return Err(interop::throw(scope, "The method needs CORS"));
            }
            headers.retain(|(name, value)| simple_header(name, value));
            Mode::NoCors
        } else {
            Mode::Cors
        };
        url.set_fragment(None);
        if interop::world(scope).requests.len() >= 256 {
            return Err(interop::throw(scope, "Too many pending requests"));
        }
        interop::world_mut(scope).requests.push_back(Pending {
            call: Call {
                url: url.into(),
                xhr,
                method,
                body,
                headers,
                cross_origin,
                mode,
                credentials,
            },
            callback,
        });
        Ok(interop::undefined(scope))
    });
}

/// Compile the classes a page asked for by name. They share the realm.
fn platform<'s>(scope: &mut PinScope<'s, '_>, _args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        Ok(bundled(
            scope,
            include_str!("platform.js"),
            include_bytes!(concat!(env!("OUT_DIR"), "/platform.js.bin")),
        ))
    });
}

/// `HTMLTemplateElement.content`.
fn template_content<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let element = interop::node_arg(scope, &args, 0)?;
        let contents = interop::world_mut(scope)
            .with_document_mut(|document| document.ensure_template_contents(element));
        Ok(contents
            .and_then(|key| interop::wrap_node(scope, key))
            .map_or_else(|| interop::undefined(scope), Into::into))
    });
}

/// Parse HTML without running loaders or connecting any imported nodes.
fn parse_document<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let source = interop::string_arg(scope, &args, 0)?;
        let parsed = stint_dom::parse_html(source.as_bytes()).document;
        let root = interop::world_mut(scope).with_document_mut(|doc| {
            let fragment = doc.create_document_fragment();
            if let Some(html) = parsed.document_element()
                && let Some(copy) = stint_dom::import_subtree(doc, &parsed, html)
            {
                doc.append_child(fragment, copy);
            }
            fragment
        });
        interop::wrap_node(scope, root)
            .map(Into::into)
            .ok_or_else(|| interop::throw(scope, "Cannot create detached document"))
    });
}

/// History writes must stay within the original document's origin, even
/// if a page replaces the JS URL constructor or location properties.
fn history_url<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let text = interop::string_arg(scope, &args, 0)?;
        let current = interop::world(scope).url.clone();
        let Ok(base) = url::Url::parse(&current) else {
            return Ok(interop::undefined(scope));
        };
        let Ok(next) = base.join(&text) else {
            return Ok(interop::undefined(scope));
        };
        let allowed = if matches!(base.scheme(), "http" | "https") {
            base.origin() == next.origin()
                && base.username() == next.username()
                && base.password() == next.password()
        } else {
            base[..url::Position::AfterQuery] == next[..url::Position::AfterQuery]
        };
        if !allowed {
            return Ok(interop::undefined(scope));
        }
        let href = next.to_string();
        interop::world_mut(scope).url.clone_from(&href);
        Ok(interop::string(scope, &href))
    });
}

fn bundled<'s>(
    scope: &mut PinScope<'s, '_>,
    js: &str,
    data: &'static [u8],
) -> v8::Local<'s, v8::Value> {
    use v8::script_compiler as compiler;
    let code = v8::String::new(scope, js).unwrap();
    let script = if data.is_empty() {
        v8::Script::compile(scope, code, None)
    } else {
        let mut source =
            compiler::Source::new_with_cached_data(code, None, v8::CachedData::new(data));
        compiler::compile(
            scope,
            &mut source,
            compiler::CompileOptions::ConsumeCodeCache,
            compiler::NoCacheReason::NoReason,
        )
    };
    script.unwrap().run(scope).expect("install web bindings")
}

pub(crate) fn install(scope: &mut PinScope<'_, '_>) {
    // Keep the document wrapper, including its expandos, for the whole realm.
    let key = interop::world(scope).document_node();
    let doc = interop::wrap_node(scope, key).unwrap();
    interop::world_mut(scope).set_object("document", Global::new(scope, doc));
    let storage = v8::Function::new(scope, crate::storage::access).unwrap();
    bundled(
        scope,
        include_str!("observers.js"),
        include_bytes!(concat!(env!("OUT_DIR"), "/observers.js.bin")),
    );
    let factory = bundled(
        scope,
        include_str!("web.js"),
        include_bytes!(concat!(env!("OUT_DIR"), "/web.js.bin")),
    );
    let factory = v8::Local::<v8::Function>::try_from(factory).unwrap();
    let submit = v8::Function::new(scope, enqueue).unwrap();
    let platform = v8::Function::new(scope, platform).unwrap();
    let retarget = v8::Function::new(scope, crate::events::retarget).unwrap();
    let content = v8::Function::new(scope, template_content).unwrap();
    factory
        .call(
            scope,
            interop::undefined(scope),
            &[
                submit.cast(),
                storage.cast(),
                platform.cast(),
                retarget.cast(),
                content.cast(),
            ],
        )
        .expect("install web APIs");
    {
        let init = bundled(
            scope,
            include_str!("document.js"),
            include_bytes!(concat!(env!("OUT_DIR"), "/document.js.bin")),
        );
        let init = v8::Local::<v8::Function>::try_from(init).unwrap();
        let parse = v8::Function::new(scope, parse_document).unwrap();
        let update = v8::Function::new(scope, history_url).unwrap();
        init.call(
            scope,
            interop::undefined(scope),
            &[parse.cast(), update.cast()],
        )
        .expect("install document APIs");
    }
}

/// A number that changes whenever the document does.
fn version<'s>(scope: &mut PinScope<'s, '_>, _args: Args<'s>, mut rv: Rv<'s>) {
    let version = interop::world(scope).with_document(|document| document.version());
    rv.set_double(version as f64);
}

impl crate::Realm {
    /// Give the layout script of a controlled tab `__stintVersion`, which
    /// it takes and removes.
    pub fn expose_version(&self, engine: &mut Engine) {
        self.with(engine, |scope| {
            let name = interop::string(scope, "__stintVersion");
            let version = v8::Function::new(scope, version).unwrap();
            let global = scope.get_current_context().global(scope);
            global.set(scope, name, version.cast());
        });
    }

    pub fn deliver(
        &self,
        engine: &mut Engine,
        request: Pending,
        status: u16,
        body: &str,
        headers: &[(String, String)],
        opaque: bool,
    ) -> Result<(), JsError> {
        self.with(engine, |scope| {
            v8::tc_scope!(let tc,scope);
            let callback = interop::local(tc, &request.callback);
            let headers: String = headers
                .iter()
                .map(|(name, value)| format!("{name}:{}\n", value.replace(['\r', '\n'], " ")))
                .collect();
            let args = [
                interop::number(tc, status.into()),
                interop::string(tc, body),
                interop::string(tc, &request.call.url),
                interop::string(tc, &headers),
                v8::Boolean::new(tc, opaque).cast(),
            ];
            if callback.call(tc, interop::undefined(tc), &args).is_none() {
                return Err(stint_js::caught!(tc));
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_reach_no_further_inside_than_they_are() {
        let ask =
            |from: &str, to: &str| refused(&from.parse().unwrap(), &to.parse().unwrap()).is_none();
        for (from, to, allowed) in [
            ("https://a.test/", "https://b.test/", true),
            ("http://a.test/", "https://b.test/", true),
            ("https://a.test/", "http://b.test/", false),
            ("https://a.test/", "https://user:pw@a.test/", false),
            ("https://a.test/", "file:///etc/passwd", false),
            ("http://a.test/", "http://127.0.0.1:9222/", false),
            ("http://a.test/", "http://localhost./", false),
            ("http://a.test/", "http://[::1]/", false),
            ("http://a.test/", "http://[::ffff:10.0.0.1]/", false),
            ("http://a.test/", "http://0/", false),
            ("http://a.test/", "http://192.168.1.1/", false),
            ("http://a.test/", "http://169.254.169.254/", false),
            ("http://a.test/", "http://printer.local/", false),
            ("http://192.168.1.2/", "http://192.168.1.1/", true),
            ("http://192.168.1.2/", "http://127.0.0.1/", false),
            ("http://localhost:3000/", "http://127.0.0.1:8080/", true),
            ("http://localhost:3000/", "https://b.test/", true),
        ] {
            assert_eq!(ask(from, to), allowed, "{from} -> {to}");
        }
    }

    #[test]
    fn only_headers_a_form_could_cause_are_simple() {
        for (name, value, simple) in [
            ("Accept", "application/json", true),
            ("Accept", "a(b)", false),
            ("Content-Type", "text/plain; charset=utf-8", true),
            ("Content-Type", "application/json", false),
            ("Content-Type", "text/plain, application/json", false),
            ("Accept-Language", "en-US,en;q=0.9", true),
            ("Authorization", "x", false),
            ("X-A", "1", false),
        ] {
            assert_eq!(simple_header(name, value), simple, "{name}: {value}");
        }
        assert!(!simple_header("accept", &"a".repeat(129)));
    }
}
