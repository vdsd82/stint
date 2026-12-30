//! One module map per document. The loader downloads dependencies between
//! V8 calls. Linking itself is synchronous and performs no network I/O.
use crate::{Realm, interop};
use std::collections::{HashMap, VecDeque};
use stint_js::{Engine, JsError};
use url::Url;
use v8::{Global, Local, Module, PinScope, PromiseResolver};

struct Entry {
    handle: Global<Module>,
    imports: Vec<String>,
}

#[derive(Default)]
pub struct Graph {
    entries: HashMap<String, Entry>,
    aliases: HashMap<String, String>,
    bases: HashMap<i32, String>,
    pub pending: VecDeque<Import>,
}

pub struct Import {
    pub url: String,
    resolver: Global<PromiseResolver>,
}

impl Graph {
    /// Inline import maps support bare specifiers and slash-terminated prefixes.
    pub fn add_map(&mut self, document: &str, source: &str) -> Result<(), String> {
        let map: serde_json::Value =
            serde_json::from_str(source).map_err(|e| format!("Invalid import map: {e}"))?;
        let imports = map["imports"]
            .as_object()
            .ok_or("Expected an imports object")?;
        for (key, value) in imports {
            if key.is_empty() {
                continue;
            }
            if let Some(target) = value
                .as_str()
                .and_then(|v| resolve_url(document, document, v))
                && (!key.ends_with('/') || target.ends_with('/'))
            {
                self.aliases.entry(key.clone()).or_insert(target);
            }
        }
        Ok(())
    }
    fn resolve(&self, document: &str, base: &str, spec: &str) -> Option<String> {
        if let Some(url) = self.aliases.get(spec) {
            return Some(url.clone());
        }
        if let Some((prefix, url)) = self
            .aliases
            .iter()
            .filter(|(key, _)| key.ends_with('/') && spec.starts_with(key.as_str()))
            .max_by_key(|(key, _)| key.len())
        {
            let joined = Url::parse(url).ok()?.join(&spec[prefix.len()..]).ok()?;
            return joined.as_str().starts_with(url).then(|| joined.to_string());
        }
        resolve_url(document, base, spec)
    }

    /// The modules `import()` asked for that are not here, each a module.
    pub fn wanted(&self) -> Vec<(String, bool)> {
        let pending = self.pending.iter().map(|import| &import.url);
        let missing = pending.filter(|url| !self.entries.contains_key(*url));
        missing.map(|url| (url.clone(), true)).collect()
    }

    pub fn dependencies(&self, key: &str) -> Option<Vec<String>> {
        self.entries.get(key).map(|e| e.imports.clone())
    }
}

pub fn resolve_url(document: &str, base: &str, spec: &str) -> Option<String> {
    let doc = Url::parse(document).ok()?;
    let url = if spec.starts_with('/') || spec.starts_with("./") || spec.starts_with("../") {
        Url::parse(base)
            .unwrap_or_else(|_| doc.clone())
            .join(spec)
            .ok()?
    } else {
        Url::parse(spec).ok()?
    };
    // A blob URL is the page's own: the loader takes it from what the page
    // holds, not from a server.
    (matches!(url.scheme(), "http" | "https" | "blob")
        && !(doc.scheme() == "https" && url.scheme() == "http")
        && matches!(doc.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

pub(crate) fn install(engine: &mut Engine) {
    engine
        .isolate_mut()
        .set_host_initialize_import_meta_object_callback(meta);
    engine
        .isolate_mut()
        .set_host_import_module_dynamically_callback(dynamic);
}

#[allow(unsafe_code)]
extern "C" fn meta(context: Local<v8::Context>, module: Local<Module>, object: Local<v8::Object>) {
    // SAFETY: V8 supplies its current context during this callback.
    v8::callback_scope!(unsafe scope,context);
    let Some(url) = module
        .script_id()
        .and_then(|id| interop::world(scope).modules.bases.get(&id).cloned())
    else {
        return;
    };
    let key = interop::text(scope, "url");
    let value = interop::text(scope, &url);
    object.create_data_property(scope, key.into(), value.into());
}

#[allow(unsafe_code)]
fn link<'s>(
    context: Local<'s, v8::Context>,
    spec: Local<'s, v8::String>,
    _: Local<'s, v8::FixedArray>,
    parent: Local<'s, Module>,
) -> Option<Local<'s, Module>> {
    // SAFETY: the callback and the returned handle use V8's current scope.
    v8::callback_scope!(unsafe scope,context);
    let spec = spec.to_rust_string_lossy(scope);
    let found = {
        let w = interop::world(scope);
        parent
            .script_id()
            .and_then(|id| w.modules.bases.get(&id))
            .and_then(|base| w.modules.resolve(&w.url, base, &spec))
            .and_then(|url| w.modules.entries.get(&url))
            .map(|e| Local::new(scope, &e.handle))
    };
    if found.is_none() {
        let message = interop::text(scope, "Unresolved module");
        scope.throw_exception(message.into());
    }
    found
}

fn dynamic<'s>(
    scope: &mut PinScope<'s, '_>,
    _: Local<'s, v8::Data>,
    resource: Local<'s, v8::Value>,
    spec: Local<'s, v8::String>,
    attributes: Local<'s, v8::FixedArray>,
) -> Option<Local<'s, v8::Promise>> {
    let resolver = PromiseResolver::new(scope)?;
    let base = resource.to_rust_string_lossy(scope);
    let spec = spec.to_rust_string_lossy(scope);
    let url = {
        let world = interop::world(scope);
        world.modules.resolve(&world.url, &base, &spec)
    };
    if let Some(url) = url
        && attributes.length() == 0
    {
        let resolver = Global::new(scope, resolver);
        interop::world_mut(scope)
            .modules
            .pending
            .push_back(Import { url, resolver });
    } else {
        let msg = interop::text(scope, "Unsupported module specifier or attributes");
        let err = v8::Exception::type_error(scope, msg);
        resolver.reject(scope, err);
    }
    Some(resolver.get_promise(scope))
}

pub fn compile(
    realm: &Realm,
    engine: &mut Engine,
    key: &str,
    base: &str,
    code: &str,
) -> Result<Vec<String>, JsError> {
    realm.with(engine, |scope| {
        v8::tc_scope!(let tc,scope);
        let name = interop::text(tc, base);
        let origin = v8::ScriptOrigin::new(
            tc,
            name.into(),
            0,
            0,
            false,
            -1,
            None,
            false,
            false,
            true,
            None,
        );
        let mut source = v8::script_compiler::Source::new(interop::text(tc, code), Some(&origin));
        let Some(module) = v8::script_compiler::compile_module(tc, &mut source) else {
            return Err(stint_js::caught!(tc));
        };
        let requests = module.get_module_requests();
        let document = interop::world(tc).url.clone();
        let mut imports = Vec::new();
        for i in 0..requests.length() {
            let request =
                Local::<v8::ModuleRequest>::try_from(requests.get(tc, i).unwrap()).unwrap();
            if request.get_import_attributes().length() != 0 {
                return Err(JsError::message("Unsupported import attributes"));
            }
            let spec = request.get_specifier().to_rust_string_lossy(tc);
            imports.push(
                interop::world(tc)
                    .modules
                    .resolve(&document, base, &spec)
                    .ok_or_else(|| {
                        JsError::message(format!("Unsupported module specifier {spec}"))
                    })?,
            );
        }
        let handle = Global::new(tc, module);
        let graph = &mut interop::world_mut(tc).modules;
        graph.bases.insert(module.script_id().unwrap(), base.into());
        graph.entries.insert(
            key.into(),
            Entry {
                handle,
                imports: imports.clone(),
            },
        );
        Ok(imports)
    })
}

fn namespace(_: &mut PinScope, args: v8::FunctionCallbackArguments, mut rv: v8::ReturnValue) {
    rv.set(args.data());
}

pub fn run(
    realm: &Realm,
    engine: &mut Engine,
    key: &str,
    request: Option<Import>,
    failed: bool,
) -> Result<(), JsError> {
    realm.with(engine, |scope| {
        v8::tc_scope!(let tc,scope);
        let resolver = request.map(|r| Local::new(tc, &r.resolver));
        if failed {
            if let Some(resolver) = resolver {
                let msg = interop::text(tc, "Module download or compilation failed");
                let error = v8::Exception::type_error(tc, msg);
                resolver.reject(tc, error);
            }
            return Ok(());
        }
        let module = Local::new(tc, &interop::world(tc).modules.entries[key].handle);
        if module.get_status() == v8::ModuleStatus::Uninstantiated
            && module.instantiate_module(tc, link) != Some(true)
        {
            if let Some(resolver) = resolver
                && let Some(e) = tc.exception()
            {
                tc.reset();
                resolver.reject(tc, e);
                return Ok(());
            }
            return Err(stint_js::caught!(tc));
        }
        let Some(value) = module.evaluate(tc) else {
            return Err(stint_js::caught!(tc));
        };
        let promise = Local::<v8::Promise>::try_from(value).unwrap();
        if let Some(resolver) = resolver {
            // Resolve only after top-level awaits complete, propagating rejection.
            let callback = v8::Function::builder(namespace)
                .data(module.get_module_namespace())
                .build(tc)
                .unwrap();
            let Some(chained) = promise.then(tc, callback) else {
                return Err(stint_js::caught!(tc));
            };
            resolver.resolve(tc, chained.into());
        } else if promise.state() == v8::PromiseState::Rejected {
            promise.mark_as_handled();
            return Err(JsError::message(
                promise.result(tc).to_rust_string_lossy(tc),
            ));
        }
        Ok(())
    })
}
