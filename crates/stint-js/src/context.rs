//! A context: one global object and the JavaScript that runs against it.

use crate::caught;
use crate::convert::JsValue;
use crate::error::JsError;

/// One V8 context, kept alive across calls. Dropping it releases the global
/// object and everything only it referenced.
pub struct Context {
    context: v8::Global<v8::Context>,
}

impl std::fmt::Debug for Context {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context").finish_non_exhaustive()
    }
}

impl Context {
    /// Create a context inside `scope`. `global_template` shapes the global
    /// object; `None` gives a plain one.
    pub fn new(
        scope: &mut v8::PinScope<'_, '_, ()>,
        global_template: Option<v8::Local<'_, v8::ObjectTemplate>>,
    ) -> Self {
        let options = v8::ContextOptions {
            global_template,
            global_object: None,
            microtask_queue: None,
        };
        let context = v8::Context::new(scope, options);
        Self {
            context: v8::Global::new(scope.as_mut(), context),
        }
    }

    pub fn handle(&self) -> &v8::Global<v8::Context> {
        &self.context
    }

    /// Compile and run `source` as a classic script named `name`.
    ///
    /// Microtasks it queues are left for the scheduler; see
    /// [`crate::Engine::run_microtasks`].
    pub fn eval(
        &self,
        engine: &mut crate::Engine,
        source: &str,
        name: &str,
    ) -> Result<JsValue, JsError> {
        engine.with_context(self, |scope| {
            v8::tc_scope!(let tc, scope);
            let code = v8::String::new(tc, source).expect("out of memory");
            let resource = v8::String::new(tc, name).expect("out of memory");
            let origin = v8::ScriptOrigin::new(
                tc,
                resource.cast(),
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
            let Some(script) = v8::Script::compile(tc, code, Some(&origin)) else {
                return Err(caught!(tc));
            };
            match script.run(tc) {
                Some(value) => Ok(JsValue::from_v8(tc, value)),
                None => Err(caught!(tc)),
            }
        })
    }
}
