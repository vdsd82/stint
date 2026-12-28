//! `CustomEvent`: an event carrying whatever a script wants, as `detail`.

use stint_dom::NodeKey;
use v8::{Global, Value};

use crate::glue::{Cx, Js, Thrown};
use crate::interop;
use crate::native::event::{self, Init};
use crate::world::Interface;

/// `new CustomEvent(type, eventInitDict)`.
pub fn construct<'s>(
    cx: &mut Cx<'_, 's, '_>,
    kind: String,
    given: Js<'s>,
) -> Result<NodeKey, Thrown> {
    let init = Init::read(cx, "CustomEvent", "CustomEventInit", given)?;
    let key = event::build(cx, Interface::CustomEvent, kind, &init);
    // The detail is whatever the script gave, kept as it is: `null` when
    // it gave none.
    let detail = interop::object_of(cx.scope_mut(), given.0)
        .and_then(|init| {
            let scope = cx.scope_mut();
            init.get(scope, interop::name(scope, "detail").cast())
        })
        .filter(|detail| !detail.is_undefined())
        .map(|detail| Global::new(cx.scope_mut(), detail));
    if let Some(data) = cx.world_mut().event_mut(key) {
        data.detail = detail;
    }
    Ok(key)
}

pub fn get_detail<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey) -> Result<Js<'s>, Thrown> {
    let detail = event::read(cx, this, |event| event.detail.clone())?;
    let scope = cx.scope_mut();
    let value = detail.map_or_else(
        || interop::null(scope),
        |detail| interop::local(scope, &detail).cast::<Value>(),
    );
    Ok(Js(value))
}
