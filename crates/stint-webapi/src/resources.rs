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

/// What a request for a `blob:` URL is answered with: the realm holds it,
/// or never did.
#[derive(Clone, Debug)]
pub enum Kept {
    Blob(crate::blobs::Blob),
    /// Revoked, or never made: a network error, as a browser says.
    Missing,
}

/// A request a script made.
#[derive(Clone, Debug)]
pub struct Call {
    pub url: String,
    pub xhr: bool,
    /// For an image that a script draws, which it has the bytes of.
    pub image: bool,
    pub method: String,
    pub body: Option<Vec<u8>>,
    /// Headers the page set itself.
    pub headers: Vec<(String, String)>,
    /// Whether it goes to another origin than the page's.
    pub cross_origin: bool,
    pub same_origin_only: bool,
    pub redirect: String,
    pub mode: Mode,
    pub credentials: Include,
    /// The page that asks, when a service worker may answer it.
    pub client: Option<u64>,
    /// Set for a `blob:` URL, which never reaches the network.
    pub stored: Option<Kept>,
}

/// What a request that the script waits for is answered with.
pub enum Answered {
    /// The status, the text, the URL and the headers, as JSON.
    Text(String),
    /// The bytes of an image.
    Image(Vec<u8>),
}

pub type SyncRequest =
    std::sync::Arc<dyn Fn(Call, String, String) -> Option<Answered> + Send + Sync>;

#[derive(Clone)]
pub struct Pending {
    pub stage: &'static str,
    pub bytes: Vec<u8>,
    pub redirected: bool,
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
pub fn refused(base: &url::Url, url: &url::Url) -> Option<&'static str> {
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
        url.set_fragment(None);
        // A blob URL is answered from what the page holds, looked up as the
        // request is made: revoked after that, it still answers, as in a
        // browser. Nothing else is asked of it.
        let stored = if url.scheme() == "blob" {
            Some(
                interop::world(scope)
                    .blobs
                    .get(url.as_str())
                    .cloned()
                    .map_or(Kept::Missing, Kept::Blob),
            )
        } else {
            if let Some(why) = refused(&base, &url) {
                return Err(interop::throw(scope, why));
            }
            None
        };
        let cross_origin = base.origin() != url.origin();
        if cross_origin && mode == "same-origin" {
            return Err(interop::throw(scope, "The request is not same-origin"));
        }
        let same_origin_only = mode == "same-origin";
        let redirect = interop::string_arg(scope, &args, 8)?;
        let mode = if mode == "no-cors" {
            if !matches!(method.as_str(), "GET" | "HEAD" | "POST") {
                return Err(interop::throw(scope, "The method needs CORS"));
            }
            headers.retain(|(name, value)| simple_header(name, value));
            Mode::NoCors
        } else {
            Mode::Cors
        };
        if interop::world(scope).requests.len() >= 256 {
            return Err(interop::throw(scope, "Too many pending requests"));
        }
        let call = Call {
            same_origin_only,
            redirect,
            url: url.into(),
            xhr,
            image: args.get(10).is_true(),
            method,
            body,
            headers,
            cross_origin,
            mode,
            credentials,
            client: interop::world(scope).service.client,
            stored,
        };
        if xhr && args.get(9).is_true() {
            let answer = {
                let world = interop::world(scope);
                let run = world.sync_request.clone();
                run.and_then(|run| run(call, world.url.clone(), world.origin()))
            };
            return match answer {
                Some(Answered::Text(text)) => Ok(interop::string(scope, &text)),
                Some(Answered::Image(bytes)) => Ok(array(scope, bytes)),
                None => Err(interop::throw(scope, "Failed to load")),
            };
        }
        interop::world_mut(scope).requests.push_back(Pending {
            call,
            stage: "",
            bytes: Vec::new(),
            redirected: false,
            callback,
        });
        Ok(interop::undefined(scope))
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

/// A custom element name has been defined, which `:defined` asks about.
fn define_element<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let name = args.get(0).to_rust_string_lossy(scope);
        // No attribute's name has a space in it.
        let observed = args.get(1).to_rust_string_lossy(scope);
        let observed = observed.split(' ').map(str::to_owned).collect();
        interop::world_mut(scope)
            .with_document_mut(|document| document.define_element(name, observed));
        Ok(interop::undefined(scope))
    });
}

/// Say that an element has the focus, is a popover that is open or a dialog
/// that is modal, or no longer is, which selectors ask about.
fn mark<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, _rv: Rv<'s>) {
    let node = args
        .get(0)
        .to_object(scope)
        .filter(|_| args.get(0).is_object())
        .and_then(|object| interop::node_of(scope, object));
    let mark = match args.get(1).to_rust_string_lossy(scope).as_str() {
        "focus" => stint_dom::Mark::Focus,
        "popover" => stint_dom::Mark::Popover,
        "modal" => stint_dom::Mark::Modal,
        _ => return,
    };
    let on = args.get(2).boolean_value(scope);
    if let Some(node) = node {
        interop::world_mut(scope).with_document_mut(|document| document.mark(node, mark, on));
    }
}

/// Note the host of a shadow root, for the events that cross it.
fn attached<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, _rv: Rv<'s>) {
    let node = |index| {
        let object = args.get(index).to_object(scope)?;
        interop::node_of(scope, object)
    };
    if let (Some(root), Some(host)) = (node(0), node(1)) {
        interop::world_mut(scope).add_shadow_root(root, host);
    }
}

/// `new Worker(url, {type, name})`: the object is kept for what the
/// worker's thread will say, and the start is the loader's to make.
fn start_worker<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let url = interop::string_arg(scope, &args, 0)?;
        let module = args.get(1).is_true();
        let name = interop::string_arg(scope, &args, 2)?;
        let object = args
            .get(3)
            .to_object(scope)
            .ok_or_else(|| interop::illegal(scope))?;
        let id = interop::world_mut(scope).workers.start(
            url.clone(),
            module,
            name,
            Global::new(scope, object),
        );
        Ok(interop::number(scope, id as f64))
    });
}

/// `worker.postMessage(message, transfer)`: serialized at once, as the
/// value is now, for the loader to pass on.
fn post_worker<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let id = interop::number_arg(scope, &args, 0, 0.0)? as u64;
        if !interop::world(scope).workers.objects.contains_key(&id) {
            return Ok(interop::undefined(scope));
        }
        let said = "Failed to execute 'postMessage' on 'Worker': ";
        let sent = crate::structured_clone::write(scope, args.get(1), args.get(2), said)?;
        interop::world_mut(scope).workers.post(id, sent);
        Ok(interop::undefined(scope))
    });
}

/// `worker.terminate()`: nothing more is posted to it, and the loader
/// ends its thread.
fn end_worker<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let id = interop::number_arg(scope, &args, 0, 0.0)? as u64;
        interop::world_mut(scope).workers.end(id);
        Ok(interop::undefined(scope))
    });
}

/// Compile the classes a page asked for by name. They share the realm. The
/// answer is the factory behind [`made`], which keeps one thing of what
/// it makes.
fn platform<'s>(scope: &mut PinScope<'s, '_>, _args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let factory = bundled(
            scope,
            include_str!("platform.js"),
            include_bytes!(concat!(env!("OUT_DIR"), "/platform.js.bin")),
        );
        Ok(v8::Function::builder(made)
            .data(factory)
            .build(scope)
            .map_or_else(|| interop::undefined(scope), |made| made.cast()))
    });
}

/// Call the platform's factory, after its arguments and then what only
/// the engine can do for it, which workers need. Note how a `Blob` gives
/// up its bytes, which `URL.createObjectURL` asks with. The callback's
/// data is the factory.
fn made<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    let Ok(factory) = v8::Local::<v8::Function>::try_from(args.data()) else {
        return;
    };
    let mut passed: Vec<_> = (0..args.length()).map(|i| args.get(i)).collect();
    let engine = v8::Object::new(scope);
    let socket = v8::Function::new(scope, crate::socket::bridge).unwrap();
    engine
        .set(scope, interop::name(scope, "socket").cast(), socket.cast())
        .unwrap();
    let start = v8::Function::new(scope, start_worker).unwrap();
    let post = v8::Function::new(scope, post_worker).unwrap();
    let end = v8::Function::new(scope, end_worker).unwrap();
    engine
        .set(scope, interop::name(scope, "start").cast(), start.cast())
        .unwrap();
    engine
        .set(scope, interop::name(scope, "post").cast(), post.cast())
        .unwrap();
    engine
        .set(scope, interop::name(scope, "end").cast(), end.cast())
        .unwrap();
    passed.push(engine.into());
    let Some(result) = factory.call(scope, args.this().into(), &passed) else {
        return;
    };
    if let Ok(result) = v8::Local::<v8::Object>::try_from(result) {
        if let Some(reader) = result.get(scope, interop::name(scope, "blobOf").cast())
            && let Ok(reader) = v8::Local::<v8::Function>::try_from(reader)
        {
            interop::world_mut(scope).set_blob_reader(Global::new(scope, reader));
        }
        if let Some(targets) = result.get(scope, interop::name(scope, "targetMember").cast())
            && let Ok(targets) = v8::Local::<v8::Function>::try_from(targets)
        {
            interop::world_mut(scope).set_made_targets(Global::new(scope, targets));
        }
        if !interop::world(scope).workers_allowed {
            let _ = result.delete(scope, interop::name(scope, "Worker").cast());
        }
    }
    rv.set(result);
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

/// Ask for the page to be left for another, or for itself again. Whoever
/// loads the page does so, once the script is done.
fn leave<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        use base64::{Engine, engine::general_purpose::STANDARD};
        let url = interop::string_arg(scope, &args, 0)?;
        let form = args.get(1).is_true();
        let body = if args.get(2).is_string() {
            let mime = interop::string_arg(scope, &args, 2)?;
            let data = STANDARD.decode(interop::string_arg(scope, &args, 3)?);
            Some((mime, data.map_err(|_| interop::illegal(scope))?))
        } else {
            None
        };
        interop::world_mut(scope).leave_by(&url, form, body);
        Ok(interop::undefined(scope))
    });
}

pub(crate) fn bundled<'s>(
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

// Keep the large drawing, animation and crypto bindings off the page load path.
fn load_extra<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        macro_rules! script {
            ($name:literal) => {
                bundled(
                    scope,
                    include_str!(concat!($name, ".js")),
                    include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".js.bin")),
                )
            };
        }
        Ok(match interop::string_arg(scope, &args, 0)?.as_str() {
            "canvas" => script!("canvas"),
            "webgl" => script!("webgl"),
            "media" => script!("media"),
            "animation" => script!("animation"),
            "subtle" => script!("subtle"),
            "markup" => script!("markup"),
            "controls" => script!("controls"),
            "ranges" => script!("ranges"),
            "timing" => script!("timing"),
            "geometry" => script!("geometry"),
            "xpath" => script!("xpath"),
            "extras" => script!("extras"),
            "lists" => script!("lists"),
            "rules" => script!("rules"),
            _ => return Err(interop::illegal(scope)),
        })
    });
}

fn load_database<'s>(scope: &mut PinScope<'s, '_>, _args: Args<'s>, mut rv: Rv<'s>) {
    let init = bundled(
        scope,
        include_str!("database.js"),
        include_bytes!(concat!(env!("OUT_DIR"), "/database.js.bin")),
    );
    let init = v8::Local::<v8::Function>::try_from(init).unwrap();
    let exchange = v8::Function::new(scope, crate::storage::database).unwrap();
    if let Some(value) = init.call(scope, interop::undefined(scope), &[exchange.cast()]) {
        rv.set(value);
    }
}

fn load_caches<'s>(scope: &mut PinScope<'s, '_>, _args: Args<'s>, mut rv: Rv<'s>) {
    let init = bundled(
        scope,
        include_str!("caches.js"),
        include_bytes!(concat!(env!("OUT_DIR"), "/caches.js.bin")),
    );
    let init = v8::Local::<v8::Function>::try_from(init).unwrap();
    let ask = v8::Function::new(scope, crate::caches::ask).unwrap();
    if let Some(value) = init.call(scope, interop::undefined(scope), &[ask.cast()]) {
        rv.set(value);
    }
}

pub(crate) fn array<'s>(scope: &mut PinScope<'s, '_>, bytes: Vec<u8>) -> v8::Local<'s, v8::Value> {
    let len = bytes.len();
    let store = v8::ArrayBuffer::new_backing_store_from_vec(bytes).make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    v8::Uint8Array::new(scope, buffer, 0, len).unwrap().cast()
}

// Binary APIs keep typed-array slices intact at the V8 boundary.
fn binary<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use ring::digest;
    interop::run(scope, &mut rv, |scope| {
        let op = interop::string_arg(scope, &args, 0)?;
        let data = body(scope, &args, 1)?.ok_or_else(|| interop::illegal(scope))?;
        if op == "asymmetric" {
            let key = body(scope, &args, 2)?.unwrap_or_default();
            let extra = body(scope, &args, 3)?.unwrap_or_default();
            let spec = interop::string_arg(scope, &args, 4)?;
            let out = crate::asymmetric::run(&data, &key, &extra, &spec)
                .ok_or_else(|| interop::throw(scope, "Key operation failed"))?;
            return Ok(array(scope, out));
        }
        if op == "compress" || op == "decompress" {
            let format = interop::string_arg(scope, &args, 2)?;
            let out = crate::compression::run(&data, &format, op == "compress")
                .ok_or_else(|| interop::throw(scope, "The compressed data was not valid"))?;
            return Ok(array(scope, out));
        }
        if op == "draw" {
            let spec = interop::string_arg(scope, &args, 2)?;
            let (clip, image) = (body(scope, &args, 3)?, body(scope, &args, 4)?);
            let pixels = crate::canvas::draw(data, &spec, clip, image)
                .ok_or_else(|| interop::throw(scope, "Invalid drawing"))?;
            return Ok(array(scope, pixels));
        }
        if op == "clip" {
            let spec = interop::string_arg(scope, &args, 2)?;
            let mask = crate::canvas::clip(data, &spec)
                .ok_or_else(|| interop::throw(scope, "Invalid drawing"))?;
            return Ok(array(scope, mask));
        }
        if op == "size" {
            let size = crate::picture::size(&data);
            let size = size.map(|[w, h]| format!("{w},{h}")).unwrap_or_default();
            return Ok(interop::string(scope, &size));
        }
        // How wide it is, in four bytes, and then its pixels.
        if op == "picture" {
            let Some(([width, _], pixels)) = crate::picture::pixels(&data) else {
                return Ok(interop::undefined(scope));
            };
            let mut out = width.to_le_bytes().to_vec();
            out.extend(pixels);
            return Ok(array(scope, out));
        }
        if op == "color" {
            let name = String::from_utf8_lossy(&data);
            let color = cssparser::color::parse_named_color(&name);
            let color = color.map(|(r, g, b)| format!("{r},{g},{b}"));
            return Ok(interop::string(scope, &color.unwrap_or_default()));
        }
        if op == "glyph" {
            let text = interop::string_arg(scope, &args, 2)?;
            let size = interop::number_arg(scope, &args, 3, 10.)? as f32;
            let glyph = crate::canvas::glyph(&text, size)
                .ok_or_else(|| interop::throw(scope, "No system font available"))?;
            return Ok(interop::string(scope, &glyph));
        }
        if matches!(op.as_str(), "encrypt" | "decrypt" | "sign" | "verify") {
            let key = body(scope, &args, 2)?.ok_or_else(|| interop::illegal(scope))?;
            if op == "sign" || op == "verify" {
                use ring::hmac;
                let alg = match interop::string_arg(scope, &args, 3)?.as_str() {
                    "SHA-256" => hmac::HMAC_SHA256,
                    "SHA-384" => hmac::HMAC_SHA384,
                    "SHA-512" => hmac::HMAC_SHA512,
                    _ => return Err(interop::illegal(scope)),
                };
                let key = hmac::Key::new(alg, &key);
                if op == "verify" {
                    let tag = body(scope, &args, 4)?.ok_or_else(|| interop::illegal(scope))?;
                    return Ok(interop::boolean(
                        scope,
                        hmac::verify(&key, &data, &tag).is_ok(),
                    ));
                }
                return Ok(array(scope, hmac::sign(&key, &data).as_ref().to_vec()));
            }
            use ring::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};
            let alg = match key.len() {
                16 => &aead::AES_128_GCM,
                32 => &aead::AES_256_GCM,
                _ => return Err(interop::illegal(scope)),
            };
            let key =
                LessSafeKey::new(UnboundKey::new(alg, &key).map_err(|_| interop::illegal(scope))?);
            let iv = body(scope, &args, 3)?.ok_or_else(|| interop::illegal(scope))?;
            let nonce =
                Nonce::try_assume_unique_for_key(&iv).map_err(|_| interop::illegal(scope))?;
            let aad = Aad::from(body(scope, &args, 4)?.unwrap_or_default());
            let mut bytes = data;
            if op == "encrypt" {
                key.seal_in_place_append_tag(nonce, aad, &mut bytes)
                    .map_err(|_| interop::illegal(scope))?;
            } else {
                let size = key
                    .open_in_place(nonce, aad, &mut bytes)
                    .map_err(|_| interop::illegal(scope))?
                    .len();
                bytes.truncate(size);
            }
            return Ok(array(scope, bytes));
        }
        if op == "png" {
            let width = interop::number_arg(scope, &args, 2, 0.)? as u32;
            let height = interop::number_arg(scope, &args, 3, 0.)? as u32;
            if width == 0
                || height == 0
                || u64::from(width) * u64::from(height) > 4_194_304
                || width as usize * height as usize * 4 != data.len()
            {
                return Err(interop::illegal(scope));
            }
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .and_then(|mut writer| writer.write_image_data(&data))
                .map_err(|_| interop::throw(scope, "PNG encoding failed"))?;
            return Ok(interop::string(scope, &STANDARD.encode(bytes)));
        }
        let alg = match op.as_str() {
            "SHA-1" => &digest::SHA1_FOR_LEGACY_USE_ONLY,
            "SHA-256" => &digest::SHA256,
            "SHA-384" => &digest::SHA384,
            "SHA-512" => &digest::SHA512,
            _ => return Err(interop::throw(scope, "Unknown digest")),
        };
        Ok(interop::string(
            scope,
            &STANDARD.encode(digest::digest(alg, &data).as_ref()),
        ))
    });
}

pub(crate) fn install(scope: &mut PinScope<'_, '_>, worker: bool) {
    let storage = v8::Function::new(scope, crate::storage::access).unwrap();
    // What the scripts below share, each adding its own.
    let mut shared = interop::undefined(scope);
    if !worker {
        // Keep the document wrapper, including its expandos, for the whole
        // realm, and the observers, which all watch a document.
        let key = interop::world(scope).document_node();
        let doc = interop::wrap_node(scope, key).unwrap();
        interop::world_mut(scope).set_object("document", Global::new(scope, doc));
        let observers = bundled(
            scope,
            include_str!("observers.js"),
            include_bytes!(concat!(env!("OUT_DIR"), "/observers.js.bin")),
        );
        let observers = v8::Local::<v8::Function>::try_from(observers).unwrap();
        let defined = v8::Function::new(scope, define_element).unwrap();
        let noted = v8::Function::new(scope, crate::hooks::attributes).unwrap();
        let hooks: v8::Local<'_, v8::Value> = observers
            .call(
                scope,
                interop::undefined(scope),
                &[defined.cast(), noted.cast()],
            )
            .expect("install observers");
        crate::hooks::keep(scope, hooks);
        shared = hooks;
    }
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
    let made = factory
        .call(
            scope,
            interop::undefined(scope),
            &[
                submit.cast(),
                storage.cast(),
                platform.cast(),
                retarget.cast(),
                content.cast(),
                shared,
            ],
        )
        .expect("install web APIs");
    // How another origin's window is stood in for, which only web.js says.
    if let Ok(made) = v8::Local::<v8::Object>::try_from(made)
        && let Some(stand_in) = made.get(scope, interop::name(scope, "foreignWindow").cast())
        && let Ok(stand_in) = stand_in.try_cast::<v8::Function>()
    {
        interop::world_mut(scope)
            .frames
            .set_stand_in(Global::new(scope, stand_in));
    }
    if !worker {
        let init = bundled(
            scope,
            include_str!("document.js"),
            include_bytes!(concat!(env!("OUT_DIR"), "/document.js.bin")),
        );
        let init = v8::Local::<v8::Function>::try_from(init).unwrap();
        let parse = v8::Function::new(scope, parse_document).unwrap();
        let update = v8::Function::new(scope, history_url).unwrap();
        let leave = v8::Function::new(scope, leave).unwrap();
        init.call(
            scope,
            interop::undefined(scope),
            &[parse.cast(), update.cast(), made, leave.cast()],
        )
        .expect("install document APIs");
    }
    let init = bundled(
        scope,
        include_str!("capabilities.js"),
        include_bytes!(concat!(env!("OUT_DIR"), "/capabilities.js.bin")),
    );
    let init = v8::Local::<v8::Function>::try_from(init).unwrap();
    let binary = v8::Function::new(scope, binary).unwrap();
    let database = v8::Function::new(scope, load_database).unwrap();
    let load = v8::Function::new(scope, load_extra).unwrap();
    let origin = interop::world(scope).origin();
    let caches = if crate::caches::secure(&origin) {
        v8::Function::new(scope, load_caches).unwrap().cast()
    } else {
        interop::undefined(scope)
    };
    let hooks = init
        .call(
            scope,
            interop::undefined(scope),
            &[binary.cast(), database.cast(), load.cast(), caches, made],
        )
        .expect("install capabilities");
    crate::hooks::keep(scope, hooks);
    if !worker {
        let init = bundled(
            scope,
            include_str!("members.js"),
            include_bytes!(concat!(env!("OUT_DIR"), "/members.js.bin")),
        );
        let attached = v8::Function::new(scope, attached).unwrap();
        let natives = v8::Function::new(scope, crate::members::natives).unwrap();
        let marked = v8::Function::new(scope, mark).unwrap();
        // A build with checks compares the names with those `controls.js` has.
        let native = if cfg!(debug_assertions) {
            let names: Vec<_> = crate::members::names()
                .map(|name| interop::string(scope, name))
                .collect();
            interop::array(scope, names).cast()
        } else {
            interop::undefined(scope)
        };
        let init = v8::Local::<v8::Function>::try_from(init).unwrap();
        let hooks = init
            .call(
                scope,
                interop::undefined(scope),
                &[
                    load.cast(),
                    attached.cast(),
                    native,
                    made,
                    natives.cast(),
                    marked.cast(),
                ],
            )
            .expect("install members");
        crate::hooks::keep(scope, hooks);
        interop::world(scope).names_elements.set(true);
    }
}

/// A number that changes whenever the document does.
fn version<'s>(scope: &mut PinScope<'s, '_>, _args: Args<'s>, mut rv: Rv<'s>) {
    let version = interop::world(scope).with_document(|document| document.version());
    rv.set_double(version as f64);
}

/// A number greater than any it gave before, in whichever frame.
fn turn<'s>(_scope: &mut PinScope<'s, '_>, _args: Args<'s>, mut rv: Rv<'s>) {
    static TURN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let turn = TURN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    rv.set_double(turn.into());
}

fn layout_boxes<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let spec = interop::string_arg(scope, &args, 0)?;
        let boxes = crate::layout::compute(&spec).unwrap_or_else(|| "null".into());
        Ok(interop::string(scope, &boxes))
    });
}

impl crate::Realm {
    /// Give the layout script of a controlled tab `__stintVersion` and the
    /// like, which it takes and removes.
    pub fn expose_version(&self, engine: &mut Engine) {
        self.with(engine, |scope| {
            let name = interop::string(scope, "__stintVersion");
            let version = v8::Function::new(scope, version).unwrap();
            let global = scope.get_current_context().global(scope);
            global.set(scope, name, version.cast());
            let name = interop::string(scope, "__stintLayout");
            let layout = v8::Function::new(scope, layout_boxes).unwrap();
            global.set(scope, name, layout.cast());
            let name = interop::string(scope, "__stintTurn");
            let turn = v8::Function::new(scope, turn).unwrap();
            global.set(scope, name, turn.cast());
            let name = interop::string(scope, "__stintMark");
            let mark = v8::Function::new(scope, mark).unwrap();
            global.set(scope, name, mark.cast());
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
            let data = if request.bytes.is_empty() {
                interop::undefined(tc)
            } else {
                let len = request.bytes.len();
                let store =
                    v8::ArrayBuffer::new_backing_store_from_vec(request.bytes).make_shared();
                let buffer = v8::ArrayBuffer::with_backing_store(tc, &store);
                v8::Uint8Array::new(tc, buffer, 0, len).unwrap().cast()
            };
            let args = [
                interop::number(tc, status.into()),
                interop::string(tc, if request.stage == "end" { "" } else { body }),
                interop::string(tc, &request.call.url),
                interop::string(tc, &headers),
                v8::Boolean::new(tc, opaque).cast(),
                interop::string(tc, request.stage),
                data,
                v8::Boolean::new(tc, request.redirected).cast(),
                v8::Boolean::new(tc, request.call.cross_origin).cast(),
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
