//! Structured clone between two isolates, on V8's own wire format: what a
//! `postMessage` hands over. What a realm wraps, a node or a `URL`, belongs
//! to that realm alone, and is refused as a browser refuses it.

use std::fmt;

use v8::{Local, PinScope, Value, ValueDeserializerHelper, ValueSerializerHelper};

use crate::glue::Thrown;

/// A value on its way to another isolate.
#[derive(Clone, Default)]
pub struct Sent {
    /// The value in V8's wire format, header included.
    pub data: Vec<u8>,
    /// The `ArrayBuffer`s that moved instead of being copied: the id the
    /// wire format gives each, and its memory, which crosses threads.
    pub moved: Vec<(u32, v8::SharedRef<v8::BackingStore>)>,
}

impl fmt::Debug for Sent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let moved: Vec<_> = self.moved.iter().map(|(id, _)| id).collect();
        f.debug_struct("Sent")
            .field("bytes", &self.data.len())
            .field("moved", &moved)
            .finish()
    }
}

const fn is_send<T: Send>() {}
const _: () = is_send::<Sent>();

/// The one who says what could not be cloned.
struct Cloning<'a> {
    said: &'a str,
}

impl v8::ValueSerializerImpl for Cloning<'_> {
    fn throw_data_clone_error<'s>(
        &self,
        scope: &mut PinScope<'s, '_>,
        message: Local<'s, v8::String>,
    ) {
        let text = message.to_rust_string_lossy(scope);
        let _ =
            crate::dom_exception::throw(scope, "DataCloneError", format!("{}{text}", self.said));
    }

    fn write_host_object<'s>(
        &self,
        scope: &mut PinScope<'s, '_>,
        object: Local<'s, v8::Object>,
        _serializer: &dyn ValueSerializerHelper,
    ) -> Option<bool> {
        let name = object.get_constructor_name().to_rust_string_lossy(scope);
        let _ = crate::dom_exception::throw(
            scope,
            "DataCloneError",
            format!("{}#<{name}> could not be cloned.", self.said),
        );
        None
    }
}

/// Nothing in the wire format stands for an object of another realm, so
/// there is nothing to hand back.
struct Reviving;

impl v8::ValueDeserializerImpl for Reviving {}

/// Serialize `value` as `postMessage` would, with `said` in front of a
/// refusal. The `ArrayBuffer`s among `transfer` move with it, detached
/// here; anything else among them is refused.
pub fn write<'s>(
    scope: &mut PinScope<'s, '_>,
    value: Local<'s, Value>,
    transfer: Local<'s, Value>,
    said: &str,
) -> Result<Sent, Thrown> {
    // The global scope is not a thing a script can hand over.
    let current = scope.get_current_context().global(scope);
    let is_global = value
        .is_object()
        .then(|| value.to_object(scope))
        .flatten()
        .is_some_and(|object| object.strict_equals(current.cast()));
    if is_global {
        let name = current.get_constructor_name().to_rust_string_lossy(scope);
        let _ = crate::dom_exception::throw(
            scope,
            "DataCloneError",
            format!("{said}#<{name}> could not be cloned."),
        );
        return Err(Thrown);
    }
    // A sequence comes from an object, as Web IDL says of every sequence.
    if !transfer.is_object() {
        let message = v8::String::new(
            scope,
            &format!("{said}The provided value is not of type 'sequence<object>'."),
        )
        .expect("out of memory");
        scope.throw_exception(v8::Exception::type_error(scope, message));
        return Err(Thrown);
    }
    let Some(listed) = crate::interop::collect_iterable(scope, transfer) else {
        return Err(Thrown);
    };
    let mut buffers = Vec::new();
    for (index, item) in listed.into_iter().enumerate() {
        let Ok(buffer) = v8::Local::<v8::ArrayBuffer>::try_from(item) else {
            let message = v8::String::new(
                scope,
                &format!("{said}Value at index {index} does not have a transferable type"),
            )
            .expect("out of memory");
            scope.throw_exception(v8::Exception::type_error(scope, message));
            return Err(Thrown);
        };
        buffers.push((index as u32, buffer));
    }
    let serializer = v8::ValueSerializer::new(scope, Box::new(Cloning { said }));
    // The version comes first, so the reader takes the newer kinds of value.
    serializer.write_header();
    for (id, buffer) in &buffers {
        serializer.transfer_array_buffer(*id, *buffer);
    }
    if serializer.write_value(scope.get_current_context(), value) != Some(true) {
        // V8 has said what could not be cloned.
        return Err(Thrown);
    }
    // A moved buffer leaves its memory behind for the other isolate.
    let moved = buffers
        .into_iter()
        .map(|(id, buffer)| {
            let store = buffer.get_backing_store();
            buffer.detach(None);
            (id, store)
        })
        .collect();
    Ok(Sent {
        data: serializer.release(),
        moved,
    })
}

/// The value `sent` carried, in this isolate.
pub fn read<'s>(scope: &PinScope<'s, '_>, sent: &Sent) -> Option<Local<'s, Value>> {
    let deserializer = v8::ValueDeserializer::new(scope, Box::new(Reviving), &sent.data);
    let context = scope.get_current_context();
    deserializer.read_header(context)?;
    for (id, store) in &sent.moved {
        let buffer = v8::ArrayBuffer::with_backing_store(scope, store);
        deserializer.transfer_array_buffer(*id, buffer);
    }
    deserializer.read_value(context)
}
