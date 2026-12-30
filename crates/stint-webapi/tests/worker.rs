//! A dedicated worker's global scope: what it has, what it says of itself,
//! and what it does with messages, imported scripts and handlers.

use std::time::{Duration, Instant};

use stint_js::{Engine, EngineOptions, JsValue};
use stint_webapi::bindings::{Info, Kind};
use stint_webapi::structured_clone::Sent;
use stint_webapi::{Realm, RealmOptions, TimerRun, World};

/// An engine with a worker's realm on it, asked questions in JavaScript.
struct Worker {
    engine: Engine,
    realm: Realm,
}

impl Worker {
    fn new(url: &str) -> Self {
        Self::made(url, false)
    }

    fn made(url: &str, module: bool) -> Self {
        let mut engine = Engine::new(&EngineOptions::default());
        let mut options = RealmOptions::worker(url);
        options.user_agent = "Mozilla/5.0 (X11; Linux x86_64) Stint/1.0".to_owned();
        options.platform = "Linux x86_64".to_owned();
        options.module_worker = module;
        let realm = Realm::create(&mut engine, &options).expect("a worker's realm");
        Self { engine, realm }
    }

    fn json(&mut self, source: &str) -> String {
        match self.eval(source) {
            JsValue::String(text) => text,
            other => panic!("{source} gave {other:?}, not a string"),
        }
    }

    fn eval(&mut self, source: &str) -> JsValue {
        self.realm
            .eval(&mut self.engine, source, "worker.js")
            .unwrap_or_else(|error| panic!("{source} failed: {error:?}"))
    }

    fn with_world<R>(&mut self, f: impl FnOnce(&mut World) -> R) -> R {
        self.realm.with_world(&mut self.engine, f)
    }

    /// Run one timer that is due by `now`.
    fn run_timer(&mut self, now: Instant) -> TimerRun {
        self.realm.run_due_timer(&mut self.engine, now)
    }
}

/// The IDL's tables as JavaScript can read them.
fn described() -> String {
    fn members(info: &Info) -> String {
        info.members
            .iter()
            .map(|member| {
                let kind = match member.kind {
                    Kind::Method => format!("\"kind\":\"method\",\"length\":{}", member.length),
                    Kind::ArrayMethod => {
                        format!("\"kind\":\"arrayMethod\",\"length\":{}", member.length)
                    }
                    Kind::Static => format!("\"kind\":\"static\",\"length\":{}", member.length),
                    Kind::Constructor => {
                        format!("\"kind\":\"constructor\",\"length\":{}", member.length)
                    }
                    Kind::Attribute { readonly } => {
                        format!("\"kind\":\"attribute\",\"readonly\":{readonly}")
                    }
                    Kind::Constant(value) => format!("\"kind\":\"constant\",\"value\":{value}"),
                };
                format!("{{\"name\":\"{}\",{kind}}}", member.name)
            })
            .collect::<Vec<_>>()
            .join(",")
    }
    stint_webapi::bindings::INTERFACES
        .iter()
        .map(|info| {
            let parent = info
                .parent
                .map_or("null".to_owned(), |parent| format!("\"{parent}\""));
            format!(
                "{{\"name\":\"{}\",\"parent\":{parent},\"exposed\":{:?},\"members\":[{}]}}",
                info.name,
                info.exposed,
                members(info)
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

const CAUGHT: &str = "const caught = f => { try { const v = f(); return 'nothing was thrown: ' + v; } catch (e) { return e.name + ': ' + e.message; } };";

#[test]
fn every_interface_the_idl_gives_a_worker_is_on_its_global() {
    let mut worker = Worker::new("https://a.test/worker.js");
    let described = described();
    let report = worker.json(&format!(
        r#"(() => {{
            const report = [];
            const check = (ok, what) => {{ if (!ok) report.push(what); }};
            const interfaces = [{described}];
            for (const info of interfaces) {{
                const ctor = globalThis[info.name];
                if (!info.exposed.includes('*') && !info.exposed.includes('Worker') && info.exposed.length !== 0) {{
                    check(ctor === undefined, info.name + ' is on a worker global');
                    continue;
                }}
                check(typeof ctor === 'function', info.name + ' is not a constructor');
                check(ctor.name === info.name, info.name + '.name is ' + ctor.name);
                const proto = ctor.prototype;
                const parent = info.parent === null ? Object.prototype : globalThis[info.parent].prototype;
                check(Object.getPrototypeOf(proto) === parent, info.name + '.prototype has the wrong parent');
                check(proto[Symbol.toStringTag] === info.name, info.name + ' has the wrong toStringTag');
                for (const member of info.members) {{
                    if (member.kind !== 'method' && member.kind !== 'attribute') continue;
                    const d = Object.getOwnPropertyDescriptor(proto, member.name);
                    check(d !== undefined, info.name + '.prototype.' + member.name + ' is missing');
                    if (!d) continue;
                    check(d.enumerable === true, info.name + '.prototype.' + member.name + ' is not enumerable');
                    if (member.kind === 'method') {{
                        check(d.value.name === member.name, member.name + ' is named ' + d.value.name);
                        check(d.value.length === member.length, member.name + ' takes ' + d.value.length);
                        let threw = '';
                        try {{ d.value.call({{}}); }} catch (e) {{ threw = e.name + ': ' + e.message; }}
                        check(threw === 'TypeError: Illegal invocation', member.name + ' on a plain object ' + threw);
                    }} else {{
                        check(typeof d.get === 'function', member.name + ' has no getter');
                        check(d.get.name === 'get ' + member.name, member.name + '\'s getter is ' + d.get.name);
                        if (member.readonly) {{
                            check(d.set === undefined, member.name + ' has a setter');
                        }} else {{
                            check(typeof d.set === 'function', member.name + ' has no setter');
                            check(d.set.name === 'set ' + member.name, member.name + '\'s setter is ' + d.set.name);
                        }}
                        let threw = '';
                        try {{ proto[member.name]; }} catch (e) {{ threw = e.name + ': ' + e.message; }}
                        check(threw === 'TypeError: Illegal invocation', member.name + ' on the prototype ' + threw);
                    }}
                }}
                // A constant is on every interface that inherits it, as Web IDL says.
                const kept = new Set(info.members.map(member => member.name));
                for (let above = interfaces.find(other => other.name === info.parent); above;
                     above = interfaces.find(other => other.name === above.parent))
                    for (const member of above.members) if (member.kind === 'constant') kept.add(member.name);
                // `searchParams` is written in `web.js`, not bound from the IDL.
                if (info.name === 'URL') kept.add('searchParams');
                for (const own of Object.getOwnPropertyNames(proto)) {{
                    check(own === 'constructor' || kept.has(own), info.name + '.prototype.' + own + ' is not in the IDL');
                }}
            }}
            return report.join('\n');
        }})()"#
    ));
    assert_eq!(report, "", "{report}");
}

#[test]
fn a_workers_global_says_what_it_is_and_no_more() {
    let mut worker = Worker::new("https://a.test/dir/worker.js?q=1#part");
    assert_eq!(
        worker.json(
            r#"(() => {
                const has = name => typeof globalThis[name];
                const own = name => Object.prototype.hasOwnProperty.call(self, name);
                return JSON.stringify([
                    // Nothing of a window's.
                    ['document', 'window', 'Window', 'Node', 'Element', 'HTMLElement', 'HTMLImageElement', 'Document', 'DOMRectList',
                     'localStorage', 'sessionStorage', 'Storage', 'screen', 'history', 'alert', 'open', 'getComputedStyle', 'matchMedia',
                     'requestAnimationFrame', 'scrollTo', 'innerWidth', 'devicePixelRatio', 'UIEvent', 'MouseEvent', 'KeyboardEvent',
                     'Image', 'Option', 'ResizeObserver', 'MutationObserver', 'IntersectionObserver', 'PopStateEvent', 'StorageEvent',
                     'PointerEvent', 'FocusEvent'].map(has),
                    // What a worker's has, from the realm and from the platform.
                    ['postMessage', 'importScripts', 'close', 'setTimeout', 'setInterval', 'clearTimeout', 'clearInterval', 'queueMicrotask',
                     'atob', 'btoa', 'fetch', 'XMLHttpRequest', 'URL', 'Blob', 'File', 'FormData', 'FileReader', 'TextEncoder', 'TextDecoder',
                     'structuredClone', 'reportError', 'WebSocket', 'MessageChannel', 'MessagePort', 'AbortController', 'Event', 'CustomEvent',
                     'MessageEvent', 'ErrorEvent', 'PromiseRejectionEvent', 'DOMException', 'DOMRect', 'URLSearchParams', 'Request', 'Response',
                     'Headers', 'ReadableStream', 'WorkerGlobalScope', 'DedicatedWorkerGlobalScope', 'WorkerLocation', 'WorkerNavigator'].map(has),
                    ['console', 'performance', 'crypto', 'location', 'navigator'].map(has),
                    // Itself.
                    self === globalThis, Object.prototype.toString.call(self), self instanceof DedicatedWorkerGlobalScope,
                    self instanceof WorkerGlobalScope, self instanceof EventTarget,
                    Object.getPrototypeOf(DedicatedWorkerGlobalScope.prototype) === WorkerGlobalScope.prototype,
                    Object.getPrototypeOf(WorkerGlobalScope.prototype) === EventTarget.prototype,
                    self.name, self.self === self, origin, atob('aGk='), btoa('hi'),
                    // The global's interface is where its members are, and they are its own properties too.
                    ['postMessage', 'importScripts', 'close', 'name', 'onmessage', 'onmessageerror', 'onerror', 'location', 'navigator', 'origin',
                     'setTimeout', 'console'].map(own),
                    ['postMessage', 'importScripts', 'close', 'name', 'onmessage'].every(member => member in DedicatedWorkerGlobalScope.prototype),
                    postMessage.length, postMessage.name, importScripts.length, close.length,
                    own('document'), own('window'),
                ]);
            })()"#
        ),
        r#"[["undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined","undefined"],["function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function","function"],["object","object","object","object","object"],true,"[object DedicatedWorkerGlobalScope]",true,true,true,true,true,"",true,"https://a.test","hi","aGk=",[true,true,true,true,true,true,true,true,true,true,true,true],true,1,"postMessage",0,0,false,false]"#
    );
}

#[test]
fn a_worker_knows_where_its_script_came_from_and_what_it_is() {
    let mut worker = Worker::new("https://user:pw@a.test:8443/dir/worker.js?q=1#part");
    assert_eq!(
        worker.json(
            r#"(() => {
                const caught = f => { try { const v = f(); return 'nothing was thrown: ' + v; } catch (e) { return e.name + ': ' + e.message; } };
                const {location, navigator} = self;
                return JSON.stringify([
                    location.href, location.origin, location.protocol, location.host, location.hostname, location.port,
                    location.pathname, location.search, location.hash, String(location), location.toString(),
                    Object.prototype.toString.call(location), location instanceof WorkerLocation,
                    location.href === self.location.href,
                    navigator.userAgent, navigator.appVersion, navigator.platform, navigator.language, navigator.languages,
                    Object.isFrozen(navigator.languages),
                    navigator.onLine, navigator.hardwareConcurrency, navigator.webdriver,
                    Object.prototype.toString.call(navigator), navigator instanceof WorkerNavigator, navigator === self.navigator,
                    caught(() => { location.href = 'https://b.test/'; return location.href; }),
                    caught(() => WorkerLocation.prototype.pathname.call({})),
                    caught(() => WorkerNavigator.prototype.userAgent.call({})),
                    caught(() => DedicatedWorkerGlobalScope.prototype.postMessage.call({}, 'x')),
                ]);
            })()"#
        ),
        r##"["https://user:pw@a.test:8443/dir/worker.js?q=1#part","https://a.test:8443","https:","a.test:8443","a.test","8443","/dir/worker.js","?q=1","#part","https://user:pw@a.test:8443/dir/worker.js?q=1#part","https://user:pw@a.test:8443/dir/worker.js?q=1#part","[object WorkerLocation]",true,true,"Mozilla/5.0 (X11; Linux x86_64) Stint/1.0","5.0 (X11; Linux x86_64) Stint/1.0","Linux x86_64","en-US",["en-US","en"],true,true,8,true,"[object WorkerNavigator]",true,true,"nothing was thrown: https://user:pw@a.test:8443/dir/worker.js?q=1#part","TypeError: Illegal invocation","TypeError: Illegal invocation","TypeError: Illegal invocation"]"##
    );
}

#[test]
fn a_worker_hears_a_message_however_its_handler_was_set() {
    let mut worker = Worker::new("https://a.test/worker.js");
    assert_eq!(
        worker.json(&format!(
            r#"(() => {{
                const heard = [];
                self.addEventListener('message', function (event) {{ heard.push(['listener', this === self, event.type, event.data, event instanceof MessageEvent]); }});
                self.onmessage = function (event) {{ heard.push(['handler', this === self, event.data]); }};
                dispatchEvent(new MessageEvent('message', {{data: 'one'}}));
                // The handler comes first, and is replaced by the next one set.
                self.onmessage = event => heard.push(['again', event.data]);
                dispatchEvent(new MessageEvent('message', {{data: 'two'}}));
                self.onmessage = null;
                dispatchEvent(new MessageEvent('message', {{data: 'three'}}));
                const listener = event => heard.push(['once', event.data]);
                addEventListener('message', listener, {{once: true}});
                dispatchEvent(new Event('message'));
                dispatchEvent(new Event('message'));
                const control = new AbortController();
                addEventListener('message', () => heard.push(['aborted']), {{signal: control.signal}});
                control.abort();
                dispatchEvent(new Event('message'));
                onerror = () => heard.push(['error']);
                dispatchEvent(new Event('error'));
                {CAUGHT}
                return JSON.stringify([heard, String(onmessageerror), self.onmessage === null,
                    caught(() => {{ onmessage = 'no'; }}),
                    caught(() => {{ onmessage = 5; }}),
                    caught(() => {{ onerror = {{}}; }}),
                    typeof Object.getOwnPropertyDescriptor(self, 'onmessage').get,
                    Object.getOwnPropertyDescriptor(self, 'onmessage').get.name,
                    Object.getOwnPropertyDescriptor(self, 'onmessage').set.name,
                    Object.getOwnPropertyDescriptor(DedicatedWorkerGlobalScope.prototype, 'onmessage').get.name,
                    Object.getOwnPropertyDescriptor(self, 'onmessage').enumerable,
                ]);
            }})()"#
        )),
        r#"[[["listener",true,"message","one",true],["handler",true,"one"],["listener",true,"message","two",true],["again","two"],["listener",true,"message","three",true],["listener",true,"message",null,false],["once",null],["listener",true,"message",null,false],["listener",true,"message",null,false],["error"]],"null",true,"TypeError: Failed to set the 'onmessage' property on 'DedicatedWorkerGlobalScope': The provided value is not of type 'Function'.","TypeError: Failed to set the 'onmessage' property on 'DedicatedWorkerGlobalScope': The provided value is not of type 'Function'.","TypeError: Failed to set the 'onerror' property on 'WorkerGlobalScope': The provided value is not of type 'Function'.","function","get onmessage","set onmessage","get onmessage",true]"#
    );
}

#[test]
fn a_workers_timers_run_when_its_thread_gets_to_them() {
    let mut worker = Worker::new("https://a.test/worker.js");
    worker.eval(
        r#"(() => {
            self.ran = [];
            const id = setTimeout(() => ran.push('cleared'), 0);
            clearTimeout(id);
            setTimeout((a, b) => ran.push('timeout ' + a + b), 0, 'x', 'y');
            setInterval(() => ran.push('interval'), 4);
            setTimeout('ran.push("source")', 0);
            queueMicrotask(() => ran.push('microtask'));
            return ran.length;
        })()"#,
    );
    worker.realm.run_microtasks(&mut worker.engine);
    assert_eq!(worker.with_world(|world| world.pending_timers()), 3);
    let now = Instant::now();
    assert!(matches!(worker.run_timer(now), TimerRun::Ran));
    assert_eq!(
        worker.json("JSON.stringify(self.ran)"),
        r#"["microtask","timeout xy"]"#
    );
    assert!(matches!(worker.run_timer(now), TimerRun::Ran));
    assert!(matches!(worker.run_timer(now), TimerRun::None));
    // The interval waits for its delay, then fires again.
    assert!(matches!(
        worker.run_timer(now + Duration::from_millis(5)),
        TimerRun::Ran
    ));
    assert_eq!(
        worker.json("JSON.stringify([self.ran, typeof setTimeout, setTimeout.length, setInterval.length, String(clearTimeout(undefined))])"),
        r#"[["microtask","timeout xy","source","interval"],"function",1,1,"undefined"]"#
    );
    assert_eq!(worker.with_world(|world| world.pending_timers()), 1);
}

#[test]
fn import_scripts_runs_what_its_thread_fetches_in_place() {
    let mut worker = Worker::new("https://a.test/dir/worker.js");
    // Nothing to fetch with yet: a network error, as a browser reports one.
    assert_eq!(
        worker.json(&format!(
            r#"(() => {{
                {CAUGHT}
                return caught(() => importScripts('./a.js')) + '\n' + caught(() => importScripts('http://')) + '\n' + String(importScripts());
            }})()"#
        )),
        concat!(
            "NetworkError: Failed to execute 'importScripts' on 'WorkerGlobalScope': The script at 'https://a.test/dir/a.js' failed to load.\n",
            "SyntaxError: Failed to execute 'importScripts' on 'WorkerGlobalScope': The URL 'http://' is invalid.\n",
            "undefined"
        )
    );
    // With something behind it, each script runs where it is, in order.
    worker.with_world(|world| {
        world.worker.import = Some(Box::new(|url| match url {
            "https://a.test/dir/a.js" => {
                Ok("self.order = ['a']; function madeInA() { return 'a'; }".to_owned())
            }
            "https://a.test/other/b.js" => Ok("order.push('b:' + madeInA());".to_owned()),
            "https://a.test/dir/broken.js" => Ok("order.push(".to_owned()),
            "https://a.test/dir/throws.js" => {
                Ok("throw new RangeError('from the script');".to_owned())
            }
            _ => Err("not found".to_owned()),
        }))
    });
    assert_eq!(
        worker.json(&format!(
            r#"(() => {{
                {CAUGHT}
                importScripts('a.js', 'https://a.test/other/b.js');
                return JSON.stringify([order.join(','),
                    caught(() => importScripts('broken.js')),
                    caught(() => importScripts('throws.js')),
                    caught(() => importScripts('missing.js')),
                    order.join(','),
                    typeof importScripts, importScripts.name]);
            }})()"#
        )),
        concat!(
            r#"["a,b:a","#,
            r#""SyntaxError: Unexpected end of input","#,
            r#""RangeError: from the script","#,
            r#""NetworkError: Failed to execute 'importScripts' on 'WorkerGlobalScope': The script at 'https://a.test/dir/missing.js' failed to load. not found","#,
            r#""a,b:a","function","importScripts"]"#
        )
    );
}

#[test]
fn a_module_worker_has_no_import_scripts() {
    let mut worker = Worker::made("https://a.test/worker.js", true);
    assert_eq!(
        worker.json(&format!(
            r#"(() => {{
                {CAUGHT}
                return caught(() => importScripts('./a.js'));
            }})()"#
        )),
        "NetworkError: Failed to execute 'importScripts' on 'WorkerGlobalScope': Module scripts don't support importScripts()."
    );
}

#[test]
fn what_a_worker_posts_is_cloned_and_what_cannot_be_is_refused() {
    let mut worker = Worker::new("https://a.test/worker.js");
    let said = worker.json(&format!(
        r#"(() => {{
            {CAUGHT}
            const out = [];
            postMessage({{
                text: 'hi', none: null, list: [1, 2.5, true], map: new Map([['k', 'v']]), set: new Set(['x']),
                when: new Date(0), how: /re/gi, bytes: new Uint8Array([1, 2, 3]), buffer: new ArrayBuffer(4),
                nested: {{deep: [{{ deeper: undefined }}]}},
            }});
            // A cycle is one object, twice.
            const loop = {{}}; loop.self = loop; postMessage(loop);
            const moved = new ArrayBuffer(8);
            postMessage({{moved}}, [moved]);
            const copy = new Uint8Array([9]);
            postMessage({{copy}}, [copy.buffer]);
            out.push(moved.byteLength, copy.byteLength);
            out.push(caught(() => postMessage({{}}, [{{}}])));
            out.push(caught(() => postMessage({{}}, [new Uint8Array(1)])));
            out.push(caught(() => postMessage(() => 1)));
            out.push(caught(() => postMessage(Symbol('s'))));
            out.push(caught(() => postMessage(self)));
            out.push(caught(() => postMessage(location)));
            out.push(caught(() => postMessage(5, 5)));
            return JSON.stringify([out, String(close())]);
        }})()"#
    ));
    assert_eq!(
        said,
        r#"[[0,0,"TypeError: Failed to execute 'postMessage' on 'DedicatedWorkerGlobalScope': Value at index 0 does not have a transferable type","TypeError: Failed to execute 'postMessage' on 'DedicatedWorkerGlobalScope': Value at index 0 does not have a transferable type","DataCloneError: Failed to execute 'postMessage' on 'DedicatedWorkerGlobalScope': () => 1 could not be cloned.","DataCloneError: Failed to execute 'postMessage' on 'DedicatedWorkerGlobalScope': Symbol(s) could not be cloned.","DataCloneError: Failed to execute 'postMessage' on 'DedicatedWorkerGlobalScope': #<DedicatedWorkerGlobalScope> could not be cloned.","DataCloneError: Failed to execute 'postMessage' on 'DedicatedWorkerGlobalScope': #<WorkerLocation> could not be cloned.","TypeError: Failed to execute 'postMessage' on 'DedicatedWorkerGlobalScope': The provided value is not of type 'sequence<object>'."],"undefined"]"#
    );
    // `close()` was heard, and four messages are on their way.
    assert!(worker.with_world(|world| world.worker.closing));
    let sent: Vec<_> = worker.with_world(|world| world.worker.outbox.drain(..).collect());
    assert_eq!(sent.len(), 4, "{sent:?}");
    let moved = |at: usize| (sent[at].moved[0].0, sent[at].moved[0].1.byte_length());
    assert_eq!(moved(2), (0, 8));
    assert_eq!(moved(3), (0, 1));
    assert!(sent.iter().all(|one| !one.data.is_empty()));
    // Read back in another realm, it is the same value, with the buffers whole.
    let mut other = Worker::new("https://a.test/other.js");
    other.realm.with(&mut other.engine, |scope| {
        let global = scope.get_current_context().global(scope);
        for (index, one) in sent.iter().enumerate() {
            let value = stint_webapi::structured_clone::read(scope, one).unwrap_or_else(|| {
                panic!(
                    "message {index} does not read back: {:?}, moved {:?}",
                    &one.data[..one.data.len().min(24)],
                    one.moved
                )
            });
            let _ = global.set(
                scope,
                stint_webapi::interop::text(scope, &format!("kept{index}")).cast(),
                value,
            );
        }
    });
    let shown: Vec<String> = [
        "JSON.stringify(globalThis.kept0)",
        "JSON.stringify(globalThis.kept1.self === globalThis.kept1)",
        "JSON.stringify([globalThis.kept2, globalThis.kept2.moved.byteLength])",
        "JSON.stringify([globalThis.kept3, globalThis.kept3.copy.byteLength, globalThis.kept3.copy[0], globalThis.kept3.copy instanceof Uint8Array])",
    ]
    .iter()
    .map(|source| other.json(source))
    .collect();
    assert_eq!(
        shown,
        [
            r#"{"text":"hi","none":null,"list":[1,2.5,true],"map":{},"set":{},"when":"1970-01-01T00:00:00.000Z","how":{},"bytes":{"0":1,"1":2,"2":3},"buffer":{},"nested":{"deep":[{}]}}"#,
            r#"true"#,
            r#"[{"moved":{}},8]"#,
            r#"[{"copy":{"0":9}},1,9,true]"#,
        ]
    );
}

#[test]
fn a_window_has_none_of_a_workers_global() {
    let mut engine = Engine::new(&EngineOptions::default());
    let realm = Realm::create(&mut engine, &RealmOptions::new("https://a.test/")).expect("realm");
    let said = realm
        .eval(
            &mut engine,
            "JSON.stringify([typeof DedicatedWorkerGlobalScope, typeof WorkerGlobalScope, typeof WorkerLocation, typeof WorkerNavigator, typeof importScripts, Object.prototype.toString.call(globalThis)])",
            "page.js",
        )
        .expect("runs");
    assert_eq!(
        said,
        JsValue::String(
            r#"["undefined","undefined","undefined","undefined","undefined","[object Window]"]"#
                .to_owned()
        )
    );
}

/// What a page's `postMessage` leaves for its worker: `source` evaluated
/// in a realm of its own, serialized.
fn posted(source: &str) -> Sent {
    let mut page = Engine::new(&EngineOptions::default());
    let realm = Realm::create(&mut page, &RealmOptions::new("https://a.test/")).expect("realm");
    realm
        .eval(
            &mut page,
            &format!("globalThis.posted = {source};"),
            "page.js",
        )
        .expect("the page ran");
    realm.with(&mut page, |scope| {
        let global = scope.get_current_context().global(scope);
        let value = global
            .get(scope, stint_webapi::interop::name(scope, "posted").cast())
            .expect("a value");
        let array = global
            .get(scope, stint_webapi::interop::name(scope, "Array").cast())
            .expect("Array");
        let transfer = array
            .to_object(scope)
            .expect("a constructor")
            .cast::<v8::Function>()
            .new_instance(scope, &[])
            .expect("[]");
        stint_webapi::structured_clone::write(scope, value, transfer.into(), "posted: ")
            .expect("it can be cloned")
    })
}

#[test]
fn a_message_from_another_realm_arrives_as_an_event_on_the_scope() {
    let sent = posted(
        r#"{list: [1, 'two'], map: new Map([['k', 7]]), bytes: new Uint8Array([5, 6, 7]), moved: new ArrayBuffer(4)}"#,
    );
    let mut worker = Worker::new("https://a.test/worker.js");
    worker.eval(
        "const heard = []; const listen = function (event) { heard.push([event instanceof MessageEvent, event.type, event.target === self, this === self, event.data.list, event.data.map.get('k'), event.data.bytes[1], event.data.moved.byteLength]); }; addEventListener('message', listen);",
    );
    worker
        .realm
        .deliver_message(&mut worker.engine, &sent)
        .expect("the listener ran");
    assert_eq!(
        worker.json("JSON.stringify([heard.length, heard[0]])"),
        r#"[1,[true,"message",true,true,[1,"two"],7,6,4]]"#
    );
    // Nobody listening is nobody's error.
    worker.eval("removeEventListener('message', listen); heard.length = 0;");
    worker
        .realm
        .deliver_message(&mut worker.engine, &sent)
        .expect("nothing to hear it");
    assert_eq!(worker.json("String(heard.length)"), "0");
}

#[test]
fn a_message_that_does_not_read_back_is_heard_as_an_error() {
    let unreadable = Sent {
        data: vec![0xFF, 0xFF, 0x0F],
        moved: Vec::new(),
    };
    let mut worker = Worker::new("https://a.test/worker.js");
    worker.eval(
        "const heard = []; onmessageerror = event => heard.push(['handler', event instanceof MessageEvent, event.type]); addEventListener('messageerror', event => heard.push(['listener', event.data === null]));",
    );
    worker
        .realm
        .deliver_message(&mut worker.engine, &unreadable)
        .expect("the listener ran");
    assert_eq!(
        worker.json("JSON.stringify(heard)"),
        r#"[["handler",true,"messageerror"],["listener",true]]"#
    );
}
