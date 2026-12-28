//! `DedicatedWorkerGlobalScope`: the one worker that a `Worker` object
//! owns, and what its script says to the owner.

use crate::glue::{Cx, Js, Thrown};
use crate::world::Target;

pub fn get_name(cx: &mut Cx<'_, '_, '_>, _this: Target) -> Result<String, Thrown> {
    Ok(cx.world().window_name.clone())
}

/// `postMessage(message, transfer)`: the value, serialized, waits for the
/// thread that runs the owner to take it.
pub fn post_message<'s>(
    cx: &mut Cx<'_, 's, '_>,
    _this: Target,
    message: Js<'s>,
    transfer: Js<'s>,
) -> Result<(), Thrown> {
    let said = "Failed to execute 'postMessage' on 'DedicatedWorkerGlobalScope': ";
    let sent = crate::structured_clone::write(cx.scope_mut(), message.0, transfer.0, said)?;
    cx.world_mut().worker.outbox.push_back(sent);
    Ok(())
}

/// `close()`: the task at hand ends, and nothing more runs.
pub fn close(cx: &mut Cx<'_, '_, '_>, _this: Target) -> Result<(), Thrown> {
    cx.world_mut().worker.closing = true;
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
            super::events::set_handler_at(cx, this, $kind, value, "DedicatedWorkerGlobalScope")
        }
    };
}

handled!(get_onmessage, set_onmessage, "message");
handled!(get_onmessageerror, set_onmessageerror, "messageerror");
