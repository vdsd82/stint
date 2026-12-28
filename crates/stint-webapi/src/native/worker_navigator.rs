//! `WorkerNavigator`: what a worker is told of the machine and of itself.

use stint_dom::NodeKey;

use crate::glue::{Cx, Js, Thrown};
use crate::world::World;

pub fn get_app_version(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |world| {
        world
            .user_agent
            .strip_prefix("Mozilla/")
            .unwrap_or(&world.user_agent)
            .to_owned()
    })
}

pub fn get_platform(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |world| world.platform.clone())
}

pub fn get_user_agent(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |world| world.user_agent.clone())
}

pub fn get_language(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<String, Thrown> {
    read(cx, this, |world| world.language.clone())
}

pub fn get_languages<'s>(cx: &mut Cx<'_, 's, '_>, this: NodeKey) -> Result<Js<'s>, Thrown> {
    let said = read(cx, this, |world| world.languages.clone())?;
    let scope = cx.scope_mut();
    let listed: Vec<_> = said
        .iter()
        .map(|value| crate::interop::string(scope, value))
        .collect();
    let listed = crate::interop::array(scope, listed);
    // A script reads the list and cannot change it.
    let _ = listed.set_integrity_level(scope, v8::IntegrityLevel::Frozen);
    Ok(Js(listed.cast()))
}

pub fn get_on_line(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    read(cx, this, |_| true)
}

pub fn get_hardware_concurrency(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<u64, Thrown> {
    // What the window's `navigator` says, for the same reason: a number
    // that does not tell what machine the page reached.
    read(cx, this, |_| 8)
}

pub fn get_webdriver(cx: &mut Cx<'_, '_, '_>, this: NodeKey) -> Result<bool, Thrown> {
    read(cx, this, |world| world.webdriver)
}

/// Read what the realm says of itself through the `navigator` at `this`.
fn read<R>(
    cx: &Cx<'_, '_, '_>,
    this: NodeKey,
    read: impl FnOnce(&World) -> R,
) -> Result<R, Thrown> {
    let found = matches!(
        cx.world().platform_objects.get(this),
        Some(crate::platform::Object::WorkerNavigator)
    )
    .then(|| read(&cx.world()));
    found.ok_or_else(|| cx.throw("Illegal invocation"))
}
