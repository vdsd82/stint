//! `WorkerLocation`: where a worker's script came from, which a script
//! can only read.

use stint_dom::NodeKey;
use url::{Position, Url};

use crate::glue::{Cx, Thrown};

pub fn get_href(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    let found = matches!(
        cx.world().platform_objects.get(this),
        Some(crate::platform::Object::WorkerLocation)
    );
    if !found {
        return Err(cx.throw("Illegal invocation"));
    }
    Ok(cx.world().url.clone())
}

pub fn to_string(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    get_href(cx, this)
}

pub fn get_origin(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    part(cx, this, |url| url.origin().ascii_serialization())
}

pub fn get_protocol(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    part(cx, this, |url| format!("{}:", url.scheme()))
}

pub fn get_host(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    part(cx, this, |url| {
        url[Position::BeforeHost..Position::AfterPort].to_owned()
    })
}

pub fn get_hostname(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    part(cx, this, |url| {
        url.host_str().unwrap_or_default().to_owned()
    })
}

pub fn get_port(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    part(cx, this, |url| {
        url.port().map_or_else(String::new, |port| port.to_string())
    })
}

pub fn get_pathname(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    part(cx, this, |url| url.path().to_owned())
}

pub fn get_search(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    part(cx, this, |url| {
        url.query()
            .map_or_else(String::new, |query| format!("?{query}"))
    })
}

pub fn get_hash(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    part(cx, this, |url| {
        url.fragment()
            .map_or_else(String::new, |fragment| format!("#{fragment}"))
    })
}

/// A part of the worker's URL, read through the `location` at `this`.
fn part<R>(
    cx: &mut Cx<'_, '_, '_>,
    this: NodeKey,
    read: impl FnOnce(&Url) -> R,
) -> Result<R, Thrown> {
    get_href(cx, this)?;
    let url = cx.world().url.clone();
    let parsed = Url::parse(&url).unwrap_or_else(|_| Url::parse("about:blank").expect("parses"));
    Ok(read(&parsed))
}
