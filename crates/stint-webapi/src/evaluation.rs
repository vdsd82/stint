//! Hold an evaluation result across checkpoints without exposing a global
//! variable to the page. The controller drives timers and I/O between calls.
use crate::{Realm, interop};
use stint_js::{Engine, JsError, JsValue};
use v8::{Global, Local, PromiseState, Value};

pub struct Evaluation(Global<Value>);

impl Evaluation {
    pub fn start(
        realm: &Realm,
        engine: &mut Engine,
        source: &str,
        arguments: Option<&[String]>,
        wait: bool,
    ) -> Result<Self, JsError> {
        realm.with(engine, |scope| {
            v8::tc_scope!(let tc,scope);
            let code = interop::text(tc, source);
            let Some(mut result) =
                v8::Script::compile(tc, code, None).and_then(|script| script.run(tc))
            else {
                return Err(stint_js::caught!(tc));
            };
            if let Some(ids) = arguments {
                let function = Local::<v8::Function>::try_from(result)
                    .map_err(|_| JsError::message("Expected a function"))?;
                let args = ids
                    .iter()
                    .map(|id| {
                        interop::world(tc)
                            .handles
                            .get(id)
                            .map(|h| Local::new(tc, h))
                            .ok_or_else(|| JsError::message("Unknown or released object"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let receiver = v8::undefined(tc);
                let Some(value) = function.call(tc, receiver.into(), &args) else {
                    return Err(stint_js::caught!(tc));
                };
                result = value;
            }
            if wait && let Ok(promise) = Local::<v8::Promise>::try_from(result) {
                promise.mark_as_handled();
            }
            Ok(Self(Global::new(tc, result)))
        })
    }

    pub fn pending(&self, realm: &Realm, engine: &mut Engine) -> bool {
        realm.with(engine, |scope| {
            Local::<v8::Promise>::try_from(interop::local(scope, &self.0))
                .is_ok_and(|p| p.state() == PromiseState::Pending)
        })
    }

    pub fn finish(
        self,
        realm: &Realm,
        engine: &mut Engine,
        wait: bool,
        by_value: bool,
        retain: Option<&str>,
    ) -> Result<JsValue, JsError> {
        realm.with(engine, |scope| {
            v8::tc_scope!(let tc,scope);
            let mut value = interop::local(tc, &self.0);
            if wait && let Ok(promise) = Local::<v8::Promise>::try_from(value) {
                match promise.state() {
                    PromiseState::Pending => return Err(JsError::message("Promise still pending")),
                    PromiseState::Rejected => {
                        return Err(JsError::message(
                            promise.result(tc).to_rust_string_lossy(tc),
                        ));
                    }
                    PromiseState::Fulfilled => value = promise.result(tc),
                }
            }
            if by_value && !value.is_undefined() {
                let Some(string) = v8::json::stringify(tc, value) else {
                    return Err(stint_js::caught!(tc));
                };
                return Ok(JsValue::String(string.to_rust_string_lossy(tc)));
            }
            if let Some(id) = retain
                && value.is_object()
            {
                let handle = Global::new(tc, value);
                interop::world_mut(tc).handles.insert(id.to_owned(), handle);
            }
            Ok(JsValue::from_v8(tc, value))
        })
    }
}

/// A live DOM wrapper can be transferred between automation clients by node key.
pub fn describe(
    realm: &Realm,
    engine: &mut Engine,
    id: &str,
) -> Option<(stint_dom::NodeKey, u8, String)> {
    realm.with(engine, |scope| {
        let value = Local::new(scope, interop::world(scope).handles.get(id)?);
        let key = interop::node_of(scope, Local::<v8::Object>::try_from(value).ok()?)?;
        interop::world(scope).with_document(|doc| {
            let kind = doc.kind(key)?;
            let name = doc
                .local_name(key)
                .map_or_else(|| kind.default_node_name().to_owned(), ToString::to_string);
            Some((key, kind.node_type(), name))
        })
    })
}
pub fn resolve(
    realm: &Realm,
    engine: &mut Engine,
    key: stint_dom::NodeKey,
    id: &str,
) -> Option<()> {
    realm.with(engine, |scope| {
        if !interop::world(scope).with_document(|doc| doc.contains(key)) {
            return None;
        }
        let node = interop::wrap_node(scope, key)?;
        let handle = Global::new(scope, Local::<Value>::from(node));
        interop::world_mut(scope)
            .handles
            .insert(id.to_owned(), handle);
        Some(())
    })
}
