//! `WorkerGlobalScope`: what every worker's global scope answers, and what
//! it does when a script imports another script.

use crate::glue::{Cx, Js, Platform, Thrown};
use crate::world::{Interface, Target};

pub fn get_location(cx: &mut Cx<'_, '_, '_>, _this: Target) -> Result<Platform, Thrown> {
    let key = cx
        .world_mut()
        .platform_objects
        .singleton(Interface::WorkerLocation);
    Ok(Platform {
        interface: Interface::WorkerLocation,
        key,
    })
}

pub fn get_navigator(cx: &mut Cx<'_, '_, '_>, _this: Target) -> Result<Platform, Thrown> {
    let key = cx
        .world_mut()
        .platform_objects
        .singleton(Interface::WorkerNavigator);
    Ok(Platform {
        interface: Interface::WorkerNavigator,
        key,
    })
}

/// `self`: the global scope itself.
pub fn get_self<'s>(cx: &mut Cx<'_, 's, '_>, _this: Target) -> Result<Js<'s>, Thrown> {
    Ok(Js(crate::interop::window(cx.scope()).cast()))
}

pub fn get_origin(cx: &mut Cx<'_, '_, '_>, _this: Target) -> Result<String, Thrown> {
    Ok(cx.world().origin())
}

/// `importScripts(urls)`: each is fetched and run in place, in order, and
/// a script that cannot be had stops the ones after it.
pub fn import_scripts(
    cx: &mut Cx<'_, '_, '_>,
    _this: Target,
    urls: Vec<String>,
) -> Result<(), Thrown> {
    let said = "Failed to execute 'importScripts' on 'WorkerGlobalScope': ";
    if cx.world().worker.module {
        return Err(cx.error(
            "NetworkError",
            format!("{said}Module scripts don't support importScripts()."),
        ));
    }
    for url in &urls {
        let Some(resolved) = cx.world().resolve(url) else {
            return Err(cx.error("SyntaxError", format!("{said}The URL '{url}' is invalid.")));
        };
        let fetched = match &mut cx.world_mut().worker.import {
            Some(fetch) => fetch(&resolved),
            None => Err(String::new()),
        };
        let code = match fetched {
            Ok(code) => code,
            Err(why) => {
                let why = if why.is_empty() {
                    String::new()
                } else {
                    format!(" {why}")
                };
                return Err(cx.error(
                    "NetworkError",
                    format!("{said}The script at '{resolved}' failed to load.{why}"),
                ));
            }
        };
        let scope = cx.scope_mut();
        let code = v8::String::new(scope, &code).expect("out of memory");
        let name = v8::String::new(scope, &resolved).expect("out of memory");
        let origin = v8::ScriptOrigin::new(
            scope,
            name.cast(),
            0,
            0,
            false,
            0,
            None,
            false,
            false,
            false,
            None,
        );
        let run =
            v8::Script::compile(scope, code, Some(&origin)).and_then(|script| script.run(scope));
        if run.is_none() {
            // The script threw, and JavaScript has it.
            return Err(Thrown);
        }
    }
    Ok(())
}

macro_rules! handled {
    ($get:ident, $set:ident, $kind:literal) => {
        pub fn $get<'s>(cx: &mut Cx<'_, 's, '_>, this: Target) -> Result<Js<'s>, Thrown> {
            super::events::handler_at(cx, this, $kind)
        }

        pub fn $set<'s>(
            cx: &mut Cx<'_, 's, '_>,
            this: Target,
            value: Js<'s>,
        ) -> Result<(), Thrown> {
            super::events::set_handler_at(cx, this, $kind, value, "WorkerGlobalScope")
        }
    };
}

handled!(get_onerror, set_onerror, "error");
handled!(get_onlanguagechange, set_onlanguagechange, "languagechange");
handled!(get_onoffline, set_onoffline, "offline");
handled!(get_ononline, set_ononline, "online");
handled!(
    get_onrejectionhandled,
    set_onrejectionhandled,
    "rejectionhandled"
);
handled!(
    get_onunhandledrejection,
    set_onunhandledrejection,
    "unhandledrejection"
);
