//! `URL`, on the URL Standard's own parser, with the two statics the File
//! API adds.
//!
//! The `url` crate parses; the setters here follow the standard's setter
//! steps, which run the parser on part of a URL. Of them only `href`
//! throws: the others leave the URL as it was when the parser refuses.

use stint_dom::NodeKey;
use url::Url;

use crate::blobs::Blob;
use crate::glue::{Cx, Js, Platform, Thrown};
use crate::interop;
use crate::platform::Object;
use crate::world::Interface;

/// `new URL(url, base)`.
pub fn construct(
    cx: &mut Cx<'_, '_, '_>,
    url: String,
    base: Option<String>,
) -> Result<NodeKey, Thrown> {
    let Some(parsed) = parse_url(&url, base.as_deref()) else {
        return Err(cx.throw("Failed to construct 'URL': Invalid URL"));
    };
    Ok(cx.world_mut().platform_objects.insert(Object::Url(parsed)))
}

/// `URL.parse(url, base)`.
pub fn parse(
    cx: &mut Cx<'_, '_, '_>,
    url: String,
    base: Option<String>,
) -> Result<Option<Platform>, Thrown> {
    let Some(parsed) = parse_url(&url, base.as_deref()) else {
        return Ok(None);
    };
    let key = cx.world_mut().platform_objects.insert(Object::Url(parsed));
    Ok(Some(Platform {
        interface: Interface::Url,
        key,
    }))
}

/// `URL.canParse(url, base)`.
pub fn can_parse(
    _cx: &mut Cx<'_, '_, '_>,
    url: String,
    base: Option<String>,
) -> Result<bool, Thrown> {
    Ok(parse_url(&url, base.as_deref()).is_some())
}

/// `URL.createObjectURL(blob)`. The store is the realm's own, and the URL
/// names the page's origin, or `null` when the page has none.
pub fn create_object_url<'s>(cx: &mut Cx<'_, 's, '_>, blob: Js<'s>) -> Result<String, Thrown> {
    // Browsers overload this for a `MediaSource` too, and say so when
    // nothing fits.
    let Some((bytes, kind)) = read_blob(cx, blob)? else {
        return Err(
            cx.throw("Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.")
        );
    };
    let origin = cx.world().origin();
    // A document whose URL does not parse has no origin to name.
    let origin = if origin.is_empty() { "null" } else { &origin };
    Ok(cx.world_mut().blobs.insert(origin, Blob { kind, bytes }))
}

/// `URL.revokeObjectURL(url)`. One that was never made is nothing to say.
pub fn revoke_object_url(cx: &mut Cx<'_, '_, '_>, url: String) -> Result<(), Thrown> {
    cx.world_mut().blobs.remove(&url);
    Ok(())
}

pub fn get_href(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |url| url.to_string())
}

pub fn set_href(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    // The parser is given the value alone: a relative one is refused.
    let parsed = Url::parse(&value);
    let refused = parsed.is_err();
    if let Some(url) = cx.world_mut().platform_objects.url_mut(this) {
        if let Ok(parsed) = parsed {
            *url = parsed;
        }
        // Of the setters, only this one throws.
        if refused {
            return Err(cx.throw("Failed to set the 'href' property on 'URL': Invalid URL"));
        }
        Ok(())
    } else {
        Err(cx.throw("Illegal invocation"))
    }
}

pub fn get_origin(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |url| url.origin().ascii_serialization())
}

pub fn get_protocol(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |url| format!("{}:", url.scheme()))
}

pub fn set_protocol(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    // The parser stops at the first colon; what follows is not looked at.
    let scheme = value.split(':').next().unwrap_or_default().to_owned();
    change(cx, this, |url| set_scheme(url, &scheme))
}

pub fn get_username(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |url| url.username().to_owned())
}

pub fn set_username(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    // A URL that cannot have a username, such as one without a host,
    // keeps what it has.
    change(cx, this, |url| {
        let _ = url.set_username(&value);
    })
}

pub fn get_password(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |url| {
        url.password().unwrap_or_default().to_owned()
    })
}

pub fn set_password(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    change(cx, this, |url| {
        let _ = url.set_password(Some(&value));
    })
}

pub fn get_host(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, host)
}

pub fn set_host(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    change(cx, this, |url| {
        // The host state reads a host, then a port when one follows, and
        // stops at the first path, query or fragment.
        let (hostname, port) = split_host(&value, is_special(url.scheme()));
        let Some(hostname) = hostname else {
            return;
        };
        // A URL with an opaque path has no host to set.
        if url.set_host(Some(hostname)).is_err() {
            return;
        }
        if let Some(port) = port {
            set_port_text(url, port);
        }
    })
}

pub fn get_hostname(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |url| {
        url.host_str().unwrap_or_default().to_owned()
    })
}

pub fn set_hostname(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    change(cx, this, |url| {
        // A port in the value is refused: the hostname state returns
        // failure at a colon outside brackets.
        let (hostname, port) = split_host(&value, is_special(url.scheme()));
        if port.is_some() {
            return;
        }
        if let Some(hostname) = hostname {
            let _ = url.set_host(Some(hostname));
        }
    })
}

pub fn get_port(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |url| {
        url.port().map_or_default(|port| port.to_string())
    })
}

pub fn set_port(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    change(cx, this, |url| {
        if value.is_empty() {
            let _ = url.set_port(None);
        } else {
            set_port_text(url, &value);
        }
    })
}

pub fn get_pathname(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |url| url.path().to_owned())
}

pub fn set_pathname(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    change(cx, this, |url| {
        if url.cannot_be_a_base() {
            return;
        }
        if value.is_empty() && url.host_str().is_none() {
            // An empty path of a URL without a host is one empty segment.
            url.set_path("/");
            return;
        }
        // Under the override, a question mark or a hash is path, not
        // where the query or the fragment starts.
        let path = value.replace('?', "%3F").replace('#', "%23");
        url.set_path(&path);
    })
}

pub fn get_search(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |url| {
        url.query()
            .filter(|query| !query.is_empty())
            .map_or_default(|query| format!("?{query}"))
    })
}

pub fn set_search(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    change(cx, this, |url| {
        if value.is_empty() {
            url.set_query(None);
            return;
        }
        // A lone question mark makes an empty query, which is not none.
        let query = value.strip_prefix('?').unwrap_or(&value);
        // Under the override, a hash is query.
        url.set_query(Some(&query.replace('#', "%23")));
    })
}

pub fn get_hash(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |url| {
        url.fragment()
            .filter(|fragment| !fragment.is_empty())
            .map_or_default(|fragment| format!("#{fragment}"))
    })
}

pub fn set_hash(cx: &mut Cx<'_, '_, '_>, this: NodeKey, value: String) -> Result<(), Thrown> {
    change(cx, this, |url| {
        if value.is_empty() {
            url.set_fragment(None);
            return;
        }
        // A lone hash makes an empty fragment, which is not none.
        let fragment = value.strip_prefix('#').unwrap_or(&value);
        url.set_fragment(Some(fragment));
    })
}

pub fn to_json(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    get_href(cx, this)
}

/// The API URL parser: `url` read against `base` when there is one, and
/// nothing when either cannot be parsed.
fn parse_url(url: &str, base: Option<&str>) -> Option<Url> {
    let base = base.map(Url::parse).transpose().ok()?;
    Url::options().base_url(base.as_ref()).parse(url).ok()
}

/// `host`: the hostname, with the port when the URL has one that is not
/// its scheme's own.
fn host(url: &Url) -> String {
    match (url.host_str(), url.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_owned(),
        (None, _) => String::new(),
    }
}

fn is_special(scheme: &str) -> bool {
    matches!(scheme, "ftp" | "file" | "http" | "https" | "ws" | "wss")
}

/// The protocol setter: the scheme start state, with the URL as the
/// subject. A special scheme and one that is not do not trade places,
/// and neither does `file` with a URL that has an authority.
fn set_scheme(url: &mut Url, scheme: &str) {
    let valid = scheme
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte));
    if !valid || is_special(scheme) != is_special(url.scheme()) {
        return;
    }
    let old = url.scheme().len();
    let href = url.as_str();
    if let Ok(parsed) = Url::parse(&format!("{scheme}:{}", &href[old + 1..])) {
        *url = parsed;
    }
}

/// What the host state reads from `value`: the hostname, and the port
/// when a colon follows it outside brackets. The state stops at the
/// first path, query or fragment. `None` for a host that is the empty
/// string before a colon, which the parser refuses.
fn split_host(value: &str, special: bool) -> (Option<&str>, Option<&str>) {
    let mut inside_brackets = false;
    for (index, letter) in value.char_indices() {
        match letter {
            '[' => inside_brackets = true,
            ']' => inside_brackets = false,
            ':' if !inside_brackets => {
                let hostname = &value[..index];
                if hostname.is_empty() {
                    return (None, None);
                }
                // The port state stops at the first that is not a digit.
                let digits = value[index + 1..]
                    .find(|letter: char| !letter.is_ascii_digit())
                    .map_or(&value[index + 1..], |end| {
                        &value[index + 1..index + 1 + end]
                    });
                return (Some(hostname), Some(digits));
            }
            '/' | '?' | '#' | '\\' if special || letter != '\\' => {
                return (Some(&value[..index]), None);
            }
            _ => {}
        }
    }
    (Some(value), None)
}

/// The port state on `text`: its leading digits, as a port, when they
/// are one. A URL that cannot have a port keeps what it has.
fn set_port_text(url: &mut Url, text: &str) {
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    if let Ok(port) = digits.parse::<u32>()
        && let Ok(port) = u16::try_from(port)
    {
        let _ = url.set_port(Some(port));
    }
}

/// Read the URL at `this`.
fn read<R>(cx: &Cx<'_, '_, '_>, this: NodeKey, read: impl FnOnce(&Url) -> R) -> Result<R, Thrown> {
    let found = cx.world().platform_objects.url(this).map(read);
    found.ok_or_else(|| cx.throw("Illegal invocation"))
}

/// Change the URL at `this`.
fn change(cx: &Cx<'_, '_, '_>, this: NodeKey, change: impl FnOnce(&mut Url)) -> Result<(), Thrown> {
    let found = cx.world_mut().platform_objects.url_mut(this).map(change);
    found.ok_or_else(|| cx.throw("Illegal invocation"))
}

/// What the platform's `Blob` holds, by the reader it registered: its
/// bytes and its type, or nothing for what is not a `Blob`.
fn read_blob<'s>(
    cx: &mut Cx<'_, 's, '_>,
    blob: Js<'s>,
) -> Result<Option<(Vec<u8>, String)>, Thrown> {
    let Some(reader) = cx.world().blob_reader() else {
        return Ok(None);
    };
    let scope = cx.scope_mut();
    let read = interop::call(scope, &reader, interop::undefined(scope), &[blob.0]);
    let Some(read) = read else {
        // The reader threw, which is on its way to JavaScript.
        return Err(Thrown);
    };
    let Ok(pair) = v8::Local::<v8::Array>::try_from(read) else {
        return Ok(None);
    };
    let kind = pair
        .get_index(scope, 1)
        .map_or_else(String::new, |kind| kind.to_rust_string_lossy(scope));
    let Some(bytes) = pair.get_index(scope, 0) else {
        return Ok(None);
    };
    let Ok(view) = v8::Local::<v8::ArrayBufferView>::try_from(bytes) else {
        return Ok(None);
    };
    let mut bytes = vec![0; view.byte_length()];
    view.copy_contents(&mut bytes);
    Ok(Some((bytes, kind)))
}
