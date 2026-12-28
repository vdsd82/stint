//! Bridge from a realm's asynchronous requests to the loader. Only the
//! loader performs I/O. Callbacks stay on the isolate's thread.
use crate::interop::{self, Args, Rv};
use stint_js::{Engine, JsError};
use v8::{Global, PinScope};

pub struct Pending {
    pub url: String,
    pub xhr: bool,
    /// Headers the page set itself.
    pub headers: Vec<(String, String)>,
    callback: Global<v8::Function>,
}

fn enqueue<'s>(scope: &mut PinScope<'s, '_>, args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        let input = interop::string_arg(scope, &args, 0)?;
        let xhr = args.get(1).is_true();
        let callback = interop::optional_function_arg(scope, &args, 2)?
            .ok_or_else(|| interop::illegal(scope))?;
        // One to a line; `web.js` has checked them.
        let headers = interop::string_arg(scope, &args, 3)?
            .lines()
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        let base = interop::world(scope).url.clone();
        let base = url::Url::parse(&base).map_err(|_| interop::throw(scope, "Invalid origin"))?;
        let mut url = base
            .join(&input)
            .map_err(|_| interop::throw(scope, "Invalid URL"))?;
        if base.origin() != url.origin() || !url.username().is_empty() || url.password().is_some() {
            return Err(interop::throw(
                scope,
                "Only same-origin requests are supported",
            ));
        }
        url.set_fragment(None);
        if interop::world(scope).requests.len() >= 256 {
            return Err(interop::throw(scope, "Too many pending requests"));
        }
        interop::world_mut(scope).requests.push_back(Pending {
            url: url.into(),
            xhr,
            headers,
            callback,
        });
        Ok(interop::undefined(scope))
    });
}

/// Compile the classes a page asked for by name. They share the realm.
fn platform<'s>(scope: &mut PinScope<'s, '_>, _args: Args<'s>, mut rv: Rv<'s>) {
    interop::run(scope, &mut rv, |scope| {
        Ok(bundled(
            scope,
            include_str!("platform.js"),
            include_bytes!(concat!(env!("OUT_DIR"), "/platform.js.bin")),
        ))
    });
}

fn bundled<'s>(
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

pub(crate) fn install(scope: &mut PinScope<'_, '_>) {
    // Keep the document wrapper, including its expandos, for the whole realm.
    let key = interop::world(scope).document_node();
    let doc = interop::wrap_node(scope, key).unwrap();
    interop::world_mut(scope).set_object("document", Global::new(scope, doc));
    let storage = v8::Function::new(scope, crate::storage::access).unwrap();
    bundled(
        scope,
        include_str!("observers.js"),
        include_bytes!(concat!(env!("OUT_DIR"), "/observers.js.bin")),
    );
    let factory = bundled(
        scope,
        include_str!("web.js"),
        include_bytes!(concat!(env!("OUT_DIR"), "/web.js.bin")),
    );
    let factory = v8::Local::<v8::Function>::try_from(factory).unwrap();
    let submit = v8::Function::new(scope, enqueue).unwrap();
    let platform = v8::Function::new(scope, platform).unwrap();
    let retarget = v8::Function::new(scope, crate::events::retarget).unwrap();
    factory
        .call(
            scope,
            interop::undefined(scope),
            &[
                submit.cast(),
                storage.cast(),
                platform.cast(),
                retarget.cast(),
            ],
        )
        .expect("install web APIs");
}

/// A number that changes whenever the document does.
fn version<'s>(scope: &mut PinScope<'s, '_>, _args: Args<'s>, mut rv: Rv<'s>) {
    let version = interop::world(scope).with_document(|document| document.version());
    rv.set_double(version as f64);
}

impl crate::Realm {
    /// Give the layout script of a controlled tab `__stintVersion`, which
    /// it takes and removes.
    pub fn expose_version(&self, engine: &mut Engine) {
        self.with(engine, |scope| {
            let name = interop::string(scope, "__stintVersion");
            let version = v8::Function::new(scope, version).unwrap();
            let global = scope.get_current_context().global(scope);
            global.set(scope, name, version.cast());
        });
    }

    pub fn deliver(
        &self,
        engine: &mut Engine,
        request: Pending,
        status: u16,
        body: &str,
        mime: &str,
    ) -> Result<(), JsError> {
        self.with(engine, |scope| {
            v8::tc_scope!(let tc,scope);
            let callback = interop::local(tc, &request.callback);
            let args = [
                interop::number(tc, status.into()),
                interop::string(tc, body),
                interop::string(tc, &request.url),
                interop::string(tc, mime),
            ];
            if callback.call(tc, interop::undefined(tc), &args).is_none() {
                return Err(stint_js::caught!(tc));
            }
            Ok(())
        })
    }
}
