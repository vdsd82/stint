//! Write `bindings.rs` from the Web IDL in `idl/`.

use std::path::{Path, PathBuf};

// Only bundled sources enter this cache. V8 validates its version and
// flags at load time and falls back to compiling the embedded source.
fn cache_scripts() {
    use v8::script_compiler as compiler;
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let native = std::env::var_os("HOST") == std::env::var_os("TARGET");
    if native {
        stint_js::platform::init(&stint_js::platform::headless_defaults());
    }
    for name in [
        "observers.js",
        "web.js",
        "platform.js",
        "document.js",
        "capabilities.js",
        "members.js",
        "controls.js",
        "markup.js",
        "database.js",
        "canvas.js",
        "webgl.js",
        "media.js",
        "animation.js",
        "subtle.js",
        "container.js",
        "service.js",
        "caches.js",
        "ranges.js",
        "timing.js",
        "geometry.js",
        "xpath.js",
        "extras.js",
        "lists.js",
        "rules.js",
    ] {
        println!("cargo:rerun-if-changed=src/{name}");
        let data = if native {
            let isolate = &mut v8::Isolate::new(Default::default());
            v8::scope!(let scope,isolate);
            let context = v8::Context::new(scope, Default::default());
            let scope = &mut v8::ContextScope::new(scope, context);
            let js = std::fs::read_to_string(format!("src/{name}")).unwrap();
            let code = v8::String::new(scope, &js).unwrap();
            // Only what is run at once is compiled: the rest is as a page asks
            // for it, which few do, and would be read back for nothing. Most
            // pages fetch something, which is what these two are for.
            let options = if matches!(name, "web.js" | "platform.js") {
                compiler::CompileOptions::EagerCompile
            } else {
                compiler::CompileOptions::NoCompileOptions
            };
            let mut source = compiler::Source::new(code, None);
            let script = compiler::compile_unbound_script(
                scope,
                &mut source,
                options,
                compiler::NoCacheReason::NoReason,
            )
            .unwrap();
            script.create_code_cache().unwrap().to_vec()
        } else {
            Vec::new()
        };
        std::fs::write(out.join(format!("{name}.bin")), data).unwrap();
    }
}

fn main() {
    cache_scripts();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("idl");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("idl/ is there")
        .map_while(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "widl"))
        .collect();
    files.sort();
    let mut texts = Vec::new();
    for file in &files {
        println!("cargo:rerun-if-changed={}", file.display());
        let text = std::fs::read_to_string(file).expect("the IDL is readable");
        texts.push((file.display().to_string(), text));
    }
    let sources: Vec<(&str, &str)> = texts
        .iter()
        .map(|(file, text)| (file.as_str(), text.as_str()))
        .collect();
    // What the IDL names without describing, or holds in a way it does
    // not say: `Node`, which every node interface descends from; the
    // elements, whose one interface stands for them all; `EventTarget`,
    // whose members a node or the window answer; the window, which a
    // script is handed as it is; and the objects the realm keeps.
    let config = stint_codegen::Config {
        known: &[
            ("Node", stint_codegen::Wrapper::Node),
            ("Document", stint_codegen::Wrapper::Node),
            ("Element", stint_codegen::Wrapper::Node),
            ("HTMLElement", stint_codegen::Wrapper::Node),
            ("DocumentFragment", stint_codegen::Wrapper::Node),
            ("EventTarget", stint_codegen::Wrapper::Target),
            // An event the realm keeps, by key.
            ("Event", stint_codegen::Wrapper::Event),
            ("Window", stint_codegen::Wrapper::Kept),
            ("Location", stint_codegen::Wrapper::Kept),
            ("DOMImplementation", stint_codegen::Wrapper::Kept),
            ("WindowProxy", stint_codegen::Wrapper::Kept),
            // The platform's own `Blob`, in `platform.js`, which keeps its
            // bytes to itself: `URL.createObjectURL` asks it for them.
            ("Blob", stint_codegen::Wrapper::Kept),
            ("CSSStyleSheet", stint_codegen::Wrapper::Object),
            // An `Attr` stands for an attribute the element holds, so it is
            // a platform object although the IDL has it descend from `Node`.
            ("Attr", stint_codegen::Wrapper::Object),
        ],
        // `members.rs` has these do more on the elements of some tags.
        kept: &[
            ("HTMLElement", "value"),
            ("HTMLElement", "checked"),
            ("HTMLElement", "selected"),
            ("HTMLElement", "max"),
            ("HTMLElement", "min"),
            ("HTMLElement", "method"),
            ("HTMLElement", "width"),
            ("HTMLElement", "height"),
            ("HTMLElement", "focus"),
            ("HTMLElement", "blur"),
            ("HTMLElement", "click"),
        ],
    };
    let rust = stint_codegen::bindings(&sources, &config)
        .unwrap_or_else(|error| panic!("the Web IDL cannot be bound: {error}"));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("bindings.rs");
    std::fs::write(&out, rust).expect("the bindings can be written");
}
