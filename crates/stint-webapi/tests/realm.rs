//! A realm, end to end: parse, run scripts, dispatch events, run timers.

use std::collections::BTreeMap;
use std::ops::Range;
use std::time::{Duration, Instant};

use stint_dom::serialize::to_html;
use stint_js::{Engine, EngineOptions, JsError, JsValue};
use stint_webapi::{Interface, Level, Realm, RealmError, RealmOptions, Script, Source, Target};

const URL: &str = "http://example.test/page?a=1#frag";

/// An engine with a realm on it, driven the way the loader in `stint-core`
/// drives it: the parser is fed up to each `</script>`, the scripts run in
/// parser order, `document.write` goes back to the parser, and deferred
/// scripts wait for the document.
struct Page {
    engine: Engine,
    realm: Realm,
    /// What fetching a script URL returns.
    network: BTreeMap<&'static str, &'static str>,
    /// The names of the scripts that ran, in order.
    ran: Vec<String>,
}

impl Page {
    fn new(url: &str) -> Self {
        let mut options = RealmOptions::new(url);
        options.user_agent = "Stint/0.1".to_owned();
        let mut engine = Engine::new(&EngineOptions::default());
        let realm = Realm::create(&mut engine, &options).expect("realm");
        Self {
            engine,
            realm,
            network: BTreeMap::new(),
            ran: Vec::new(),
        }
    }

    fn eval(&mut self, source: &str) -> Result<JsValue, JsError> {
        self.realm.eval(&mut self.engine, source, "test.js")
    }

    fn js(&mut self, source: &str) -> JsValue {
        self.eval(source)
            .unwrap_or_else(|error| panic!("{source} failed: {error:?}"))
    }

    /// Evaluate `source` and expect a string back.
    fn string(&mut self, source: &str) -> String {
        match self.js(source) {
            JsValue::String(text) => text,
            other => panic!("{source} gave {other:?}, not a string"),
        }
    }

    /// Evaluate `source` and expect a boolean back.
    fn boolean(&mut self, source: &str) -> bool {
        match self.js(source) {
            JsValue::Bool(value) => value,
            other => panic!("{source} gave {other:?}, not a boolean"),
        }
    }

    /// Evaluate `source` and expect a number back.
    fn number(&mut self, source: &str) -> f64 {
        match self.js(source) {
            JsValue::Number(value) => value,
            other => panic!("{source} gave {other:?}, not a number"),
        }
    }

    fn world<R>(&mut self, f: impl FnOnce(&mut stint_webapi::World) -> R) -> R {
        self.realm.with_world(&mut self.engine, f)
    }

    fn run(&mut self, script: Script) {
        let name = self.world(|world| {
            world.set_current_script(Some(script.key));
            world.with_document(|document| document.attribute(script.key, "src").map(str::to_owned))
        });
        let code = match &script.source {
            Source::Inline(code) => Some(code.clone()),
            Source::External(url) => self
                .network
                .get(url.as_str())
                .map(|code| (*code).to_owned()),
        };
        if let Some(code) = code {
            let name = name.unwrap_or_else(|| "inline".to_owned());
            let result = self.realm.eval(&mut self.engine, &code, &name);
            self.realm.run_microtasks(&mut self.engine);
            let writes = self.world(|world| {
                world.set_current_script(None);
                world.take_writes()
            });
            self.world(|world| {
                for write in writes {
                    world.feed(write.as_bytes());
                }
            });
            self.ran.push(name);
            if let Err(error) = result {
                let text = format!("Uncaught {}", error.describe());
                self.world(|world| world.log(Level::Uncaught, text));
            }
        }
    }

    /// Run the parser's scripts in order, as far as they are ready.
    fn parser_scripts(&mut self) {
        loop {
            let next = self.world(|world| {
                world.sync_scripts();
                world.next_parser_script()
            });
            let Some(script) = next else {
                break;
            };
            self.run(script);
        }
    }

    /// Run what scripts inserted or deferred, until nothing is left.
    fn queued_scripts(&mut self) {
        loop {
            self.realm.run_microtasks(&mut self.engine);
            let next = self.world(|world| world.next_queued_script(true));
            let Some(script) = next else {
                break;
            };
            self.run(script);
        }
    }

    /// Load a document the way a page load goes: parse with its scripts
    /// blocking, then the deferred ones, then the load events.
    fn load(&mut self, html: &str) {
        let mut rest = html;
        while let Some((piece, end)) = up_to_script_end(rest) {
            self.world(|world| world.feed(rest[piece].as_bytes()));
            rest = &rest[end..];
            if rest.is_empty() {
                break;
            }
            self.parser_scripts();
        }
        self.world(|world| world.finish_parsing());
        self.parser_scripts();
        self.world(|world| world.queue_deferred_scripts());
        self.queued_scripts();
        let document = Target::Node(self.world(|world| world.document_node()));
        self.realm
            .fire(
                &mut self.engine,
                document,
                Interface::Event,
                "DOMContentLoaded",
                true,
                false,
            )
            .expect("DOMContentLoaded");
        self.realm
            .fire(
                &mut self.engine,
                Target::Window,
                Interface::Event,
                "load",
                false,
                false,
            )
            .expect("load");
        self.queued_scripts();
        self.realm.run_microtasks(&mut self.engine);
    }

    fn html(&mut self) -> String {
        self.realm.with_world(&mut self.engine, |world| {
            world.with_document(|document| to_html(document, None))
        })
    }

    fn console(&mut self) -> Vec<(Level, String)> {
        self.world(|world| {
            world
                .take_console()
                .into_iter()
                .map(|entry| (entry.level, entry.text))
                .collect()
        })
    }
}

/// The piece of `html` to feed the parser next: up to the end of the next
/// `</script>` tag, so that the script is complete when the parser pauses
/// for it, or the rest of the document. Returns the range, and where the
/// following piece starts.
fn up_to_script_end(html: &str) -> Option<(Range<usize>, usize)> {
    if html.is_empty() {
        return None;
    }
    let lowered = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lowered[from..].find("</script") {
        let at = from + at;
        let after = &lowered[at + 8..];
        let ends_tag = |c: char| c.is_whitespace() || c == '>' || c == '/';
        if after.starts_with(ends_tag)
            && let Some(end) = lowered[at..].find('>')
        {
            return Some((0..at + end + 1, at + end + 1));
        }
        from = at + 8;
    }
    Some((0..html.len(), html.len()))
}

fn body(document: &stint_dom::Document) -> Option<stint_dom::NodeKey> {
    document.document_element().and_then(|root| {
        document
            .child_elements(root)
            .find(|key| document.is_html_element(*key, "body"))
    })
}

#[test]
fn a_shadow_root_belongs_to_its_host() {
    let mut page = Page::new("https://example.com/");
    assert_eq!(
        page.string(
            "(() => { const el = document.createElement('div'), root = el.attachShadow({mode: 'open'}); \
             root.appendChild(document.createElement('p')); let twice = ''; \
             try { el.attachShadow({mode: 'open'}); } catch (e) { twice = e.name; } \
             return [el.shadowRoot === root, root.host === el, root.querySelector('p') !== null, \
               el.childNodes.length, twice, document.createElement('p').shadowRoot === null].join(); })()"
        ),
        "true,true,true,0,NotSupportedError,true"
    );
}

#[test]
fn a_url_and_its_search_params_follow_each_other() {
    let mut page = Page::new("https://example.com/");
    assert_eq!(
        page.string(
            "(() => { const url = new URL('https://a.com/p?x=1&y=2#h'), q = url.searchParams; \
             const said = [q.has('x'), q === url.searchParams, [...q.entries()].length]; \
             q.set('x', 'a b&c'); q.append('z', '3'); q.delete('y'); said.push(url.href); \
             url.search = '?n=5'; said.push(url.searchParams.get('n'), q.has('x')); \
             q.delete('n'); said.push(url.href, performance.mark('m').name, performance.timing.navigationStart > 0); \
             performance.clearMarks(); return said.join(' '); })()"
        ),
        "true true 2 https://a.com/p?x=a+b%26c&z=3#h 5 false https://a.com/p#h m true"
    );
}

#[test]
fn selects_know_their_options_and_dialogs_open() {
    let mut page = Page::new("https://example.com/");
    assert_eq!(
        page.string(
            "(() => { const box = document.createElement('div'); \
             box.innerHTML = '<select><option>A  b</option><option value=c>C</option></select><textarea>t</textarea><dialog></dialog>'; \
             const [select, area, dialog] = box.children, [a, c] = select.options; \
             const said = [select.value, select.selectedIndex, a.selected]; \
             c.selected = true; said.push(select.value, a.selected, select.selectedOptions.length); \
             select.value = 'A b'; said.push(select.selectedIndex, c.selected, area.value); \
             select.selectedIndex = 1; said.push(select.value); \
             dialog.close(); dialog.show(); said.push(dialog.open); dialog.close('x'); \
             said.push(dialog.open, dialog.returnValue, box.open); box.open = 5; said.push(box.open); \
             const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg'); \
             said.push(svg instanceof SVGElement, svg instanceof SVGSVGElement, box instanceof SVGElement); \
             return said.join(' '); })()"
        ),
        "A b 0 true c false 1 0 false t c true false x  5 true true false"
    );
}

#[test]
fn a_handler_that_returns_false_prevents_what_the_event_would_do() {
    let mut page = Page::new("https://example.com/");
    assert_eq!(
        page.string(
            "(() => { const send = (type, set) => { const el = document.createElement('form'); set(el); \
             return el.dispatchEvent(new Event(type, {cancelable: true})); }; \
             return [send('submit', el => { el.onsubmit = () => false; }), \
             send('submit', el => { el.setAttribute('onsubmit', 'return false'); }), \
             send('submit', el => { el.onsubmit = () => 0; }), \
             send('submit', el => { el.addEventListener('submit', () => false); })].join(' '); })()"
        ),
        "false false true true"
    );
}

#[test]
fn shadow_roots_take_markup_and_input_events_are_ui_events() {
    let mut page = Page::new("https://example.com/");
    assert_eq!(
        page.string(
            "(() => { const root = document.createElement('p').attachShadow({mode: 'open'}); \
             root.innerHTML = '<i>a</i>b'; const key = new KeyboardEvent('keydown', {key: 'a'}); \
             return [root.childNodes.length, root.querySelector('i') !== null, root.innerHTML, root.childNodes.length, \
               key instanceof UIEvent, new MouseEvent('click') instanceof UIEvent, new WheelEvent('wheel') instanceof MouseEvent, \
               key instanceof Event, key.key].join(); })()"
        ),
        "2,true,<i>a</i>b,2,true,true,true,true,a"
    );
}

#[test]
fn selectors_find_attributes_scripts_set() {
    let mut page = Page::new("https://example.com/");
    assert_eq!(
        page.string(
            "(() => { const box = document.createElement('div'); box.innerHTML = '<svg><use xlink:href=\"#a\"/></svg>'; \
             const p = document.createElement('p'), use = box.querySelector('use'); box.append(p); \
             p.setAttribute('clip-path', 'url(#k)'); p.id = 'n'; \
             use.setAttribute('href', '#b'); use.setAttribute('xlink:href', '#c'); \
             return [box.querySelector('[clip-path=\"url(#k)\"]') === p, box.querySelector('[id=n]') === p, \
               p.getAttributeNode('id').namespaceURI, use.attributes.length, \
               use.getAttribute('href'), use.getAttribute('xlink:href')].join(); })()"
        ),
        "true,true,,2,#b,#c"
    );
}

#[test]
fn scripts_can_make_event_targets() {
    let mut page = Page::new("https://example.com/");
    assert_eq!(
        page.string(
            "(() => { class Bus extends EventTarget { n = 0 } const bus = new Bus(), said = []; \
             const f = e => said.push(e.target === bus); \
             bus.addEventListener('a', f); bus.addEventListener('a', f); \
             bus.addEventListener('a', () => said.push('once'), {once: true}); \
             bus.dispatchEvent(new Event('a')); bus.removeEventListener('a', f); bus.dispatchEvent(new Event('a')); \
             const el = document.createElement('p'); el.addEventListener('b', () => said.push('node')); \
             el.dispatchEvent(new Event('b')); \
             return [...said, bus.n, bus instanceof EventTarget, el instanceof EventTarget, \
               new AbortController().signal instanceof EventTarget, new Bus() instanceof Node].join(); })()"
        ),
        "true,once,node,0,true,true,true,false"
    );
}

#[test]
fn platform_classes_are_made_on_demand() {
    let mut page = Page::new("https://example.com/");
    assert_eq!(
        page.string(
            "(() => { const e = new TextEncoder(), d = new TextDecoder(), text = 'a\u{e9}\u{20ac}\u{1f600}'; \
             const bytes = e.encode(text); let split = ''; \
             for (const b of bytes) split += d.decode(Uint8Array.of(b), {stream: true}); \
             split += d.decode(); \
             const c = new AbortController(); let heard = 0; c.signal.addEventListener('abort', () => heard++); c.abort(); c.abort(); \
             const o = {when: new Date(5), list: [1, new Set([2])]}; o.self = o; const copy = structuredClone(o); \
             return [bytes.length, split === text, d.decode(Uint8Array.of(0xff, 65)), heard, c.signal.reason.name, \
               copy !== o && copy.self === copy && copy.when.getTime() === 5 && copy.list[1].has(2), \
               new Image(3) instanceof HTMLImageElement, new Headers({'X-A': 'b'}).get('x-a'), \
               new MessageEvent('m', {data: 7}).data, new PointerEvent('p') instanceof MouseEvent, new FormData().get('x')].join(); })()"
        ),
        "10,true,\u{fffd}A,1,AbortError,true,true,b,7,true,"
    );
}

#[test]
fn element_classes_tell_tags_apart() {
    let mut page = Page::new("https://example.com/");
    assert!(page.boolean(
        "(() => { const el = tag => document.createElement(tag); return \
         el('script') instanceof HTMLScriptElement && !(el('div') instanceof HTMLScriptElement) && \
         el('img') instanceof HTMLImageElement && el('ul') instanceof HTMLUListElement && \
         el('video') instanceof HTMLMediaElement && el('script') instanceof HTMLElement && \
         !({} instanceof HTMLScriptElement) && !(null instanceof HTMLScriptElement) && \
         HTMLInputElement.prototype instanceof HTMLElement && \
         HTMLScriptElement === window.HTMLScriptElement && HTMLScriptElement.name === 'HTMLScriptElement'; })()"
    ));
}

#[test]
fn the_global_object_is_the_window() {
    let mut page = Page::new(URL);
    assert!(page.boolean("window === globalThis"));
    assert!(page.boolean("globalThis instanceof Window"));
    assert!(page.boolean("window instanceof Window"));
    assert!(page.boolean("window.window === window && window.self === window"));
    assert!(page.boolean("window.parent === window && window.top === window"));
    assert_eq!(
        page.string("Object.prototype.toString.call(window)"),
        "[object Window]"
    );
    assert_eq!(page.string("typeof document"), "object");
    assert!(page.boolean("document instanceof Document"));
    assert!(page.boolean("document.defaultView === window"));
    assert_eq!(
        page.string(
            "[typeof location, typeof navigator, typeof console, typeof performance, typeof screen, typeof history, typeof crypto].join()"
        ),
        "object,object,object,object,object,object,object"
    );
    assert_eq!(page.string("window.name"), "");
    assert_eq!(
        page.string("[innerWidth, innerHeight, devicePixelRatio, outerWidth].join()"),
        "1280,720,1,1280"
    );
}

#[test]
fn constructors_and_constants_are_published() {
    let mut page = Page::new(URL);
    page.load("<!DOCTYPE html><html><head></head><body></body></html>");
    assert_eq!(
        page.string(
            "[typeof Node, typeof Element, typeof HTMLElement, typeof Event, typeof MouseEvent, typeof document.write].join()"
        ),
        "function,function,function,function,function,function"
    );
    assert_eq!(
        page.string(
            "[Node.ELEMENT_NODE, Node.TEXT_NODE, Node.DOCUMENT_NODE, Node.prototype.COMMENT_NODE].join()"
        ),
        "1,3,9,8"
    );
    assert_eq!(
        page.string(
            "[Event.NONE, Event.CAPTURING_PHASE, Event.AT_TARGET, Event.BUBBLING_PHASE].join()"
        ),
        "0,1,2,3"
    );
    assert!(page.boolean("document.documentElement instanceof HTMLElement"));
    assert!(page.boolean("document.body instanceof HTMLElement"));
    assert!(page.boolean(
        "document.body instanceof Element && document.body instanceof Node && document.body instanceof EventTarget"
    ));
    assert!(page.boolean("document.firstChild instanceof DocumentType"));
    assert!(page.boolean("Node.prototype.isPrototypeOf(Element.prototype)"));
    assert_eq!(page.string("Event.prototype[Symbol.toStringTag]"), "Event");
    // Accessors are the prototypes', not the instances': a fresh element has
    // no own properties at all.
    assert_eq!(
        page.string(
            "JSON.stringify([Object.getOwnPropertyNames(document.createElement('div')), Object.keys(document.body), 'nodeType' in Node.prototype, Object.getOwnPropertyDescriptor(Node.prototype, 'nodeType').enumerable, Object.getOwnPropertyDescriptor(Node.prototype, 'nodeType').configurable, Object.keys(Node.prototype).length])"
        ),
        "[[],[],true,true,true,47]"
    );
    // Read on the prototype itself, where there is no wrapper to answer
    // for, the accessor is refused, as a browser refuses it.
    let refused = page
        .eval("Node.prototype.nodeType")
        .expect_err("no node to answer for");
    assert_eq!(
        (refused.name.as_str(), refused.message.as_str()),
        ("TypeError", "Illegal invocation")
    );
    assert!(page.boolean("new Event('x') instanceof Event"));
    assert_eq!(page.string("new Event('x').type"), "x");
    assert_eq!(
        page.string("[new Event('x').bubbles, new Event('y', {bubbles: true}).bubbles].join()"),
        "false,true"
    );
    assert_eq!(page.number("new CustomEvent('c', {detail: 7}).detail"), 7.0);
    assert_eq!(
        page.string(
            "[new MouseEvent('click').clientX, new MouseEvent('click', {clientX: 5}).clientX, new KeyboardEvent('keydown', {key: 'a'}).key].join()"
        ),
        "0,5,a"
    );
    // Elements share an implementation but each says which interface it has.
    assert_eq!(
        page.string(
            "[String(document.createElement('div')), String(document.createElement('p')), String(document.createElement('blockquote')), String(document.createElement('unknown')), String(document.body)].join()"
        ),
        "[object HTMLDivElement],[object HTMLParagraphElement],[object HTMLQuoteElement],[object HTMLElement],[object HTMLBodyElement]"
    );
}

#[test]
fn the_page_says_what_it_is() {
    let mut page = Page::new(URL);
    page.load("<!DOCTYPE html><html><head><title>t</title></head><body></body></html>");
    assert_eq!(page.string("navigator.userAgent"), "Stint/0.1");
    assert_eq!(page.string("navigator.appVersion"), "Stint/0.1");
    assert!(page.boolean("navigator.webdriver"));
    assert_eq!(page.string("navigator.language"), "en-US");
    assert_eq!(page.string("navigator.languages.join()"), "en-US,en");
    assert_eq!(page.string("location.href"), URL);
    assert_eq!(
        page.string(
            "[location.protocol, location.host, location.hostname, location.port, location.pathname, location.search, location.hash].join(' ')"
        ),
        "http: example.test example.test  /page ?a=1 #frag"
    );
    assert_eq!(
        page.string(
            "[document.URL, document.documentURI, document.referrer, document.domain, document.contentType, document.characterSet, document.compatMode, document.visibilityState, document.hidden].join(' ')"
        ),
        "http://example.test/page?a=1#frag http://example.test/page?a=1#frag  example.test text/html UTF-8 CSS1Compat visible false"
    );
    assert_eq!(page.string("document.title"), "t");
    assert_eq!(page.string("document.doctype.name"), "html");
    assert_eq!(
        page.string("[document.doctype.publicId, document.doctype.systemId].join()"),
        ","
    );
}

#[test]
fn the_document_is_queryable() {
    let mut page = Page::new(URL);
    page.load(
        "<!DOCTYPE html><html><head><title>Titles &amp; things</title></head><body class='page'>\
         <h1 id='title'>Hello</h1><p class='intro first'>One<p class='intro'>Two\
         <div><span data-x='1'>Deep</span></div>\
         <a href='/other?b=2#x' name='link1'>Link</a>\
         </body></html>",
    );
    assert_eq!(page.string("document.title"), "Titles & things");
    assert_eq!(page.string("document.contentType"), "text/html");
    assert_eq!(page.string("document.readyState"), "loading");
    assert_eq!(
        page.string(
            "[document.documentElement.tagName, document.documentElement.localName, document.documentElement.namespaceURI].join(' ')"
        ),
        "HTML html http://www.w3.org/1999/xhtml"
    );
    assert_eq!(
        page.string(
            "[document.head.tagName, document.body.tagName, document.body.getAttribute('class')].join(' ')"
        ),
        "HEAD BODY page"
    );
    assert_eq!(
        page.string("document.getElementById('title').textContent"),
        "Hello"
    );
    assert_eq!(
        page.string("document.querySelector('.intro').textContent"),
        "One"
    );
    assert_eq!(
        page.number("document.querySelectorAll('.intro').length"),
        2.0
    );
    assert_eq!(
        page.number("document.querySelectorAll('div > span[data-x]').length"),
        1.0
    );
    assert_eq!(
        page.number("document.getElementsByTagName('p').length"),
        2.0
    );
    assert_eq!(page.number("document.body.children.length"), 5.0);
    assert_eq!(page.number("document.body.childElementCount"), 5.0);
    assert!(page.boolean("document.getElementsByClassName('intro') instanceof HTMLCollection"));
    assert!(page.boolean("document.querySelectorAll('p') instanceof NodeList"));
    assert_eq!(
        page.string("document.body.children[1].nextElementSibling.textContent"),
        "Two"
    );
    assert_eq!(page.string("document.body.firstElementChild.tagName"), "H1");
    assert_eq!(page.number("document.links.length"), 1.0);
    assert_eq!(
        page.string("document.anchors.namedItem('link1').href"),
        "http://example.test/other?b=2#x"
    );
    assert!(page.boolean(
        "document.querySelector('span').closest('div > *') !== null && document.querySelector('span').matches('[data-x=\"1\"]')"
    ));
    assert!(matches!(
        page.js("document.querySelector('#missing')"),
        JsValue::Null
    ));
    assert_eq!(
        page.string("document.querySelector('p').getAttributeNames().join()"),
        "class"
    );
}

#[test]
fn scripts_in_the_page_change_its_dom() {
    let mut page = Page::new(URL);
    page.load(
        "<html><head><script>\
         window.marks = [document.body === null, document.head.tagName];\
         </script></head><body><p id='a'>Before</p><script>\
         document.getElementById('a').textContent = 'After';\
         var li = document.body.appendChild(document.createElement('div'));\
         li.className = 'added'; li.innerHTML = '<b>inner</b>';\
         marks.push(document.currentScript === document.scripts[1]);\
         marks.push(document.body.children.length);\
         marks.push(document.scripts.length);\
         </script><p>After script</p></body></html>",
    );
    assert_eq!(page.string("marks.join()"), "true,HEAD,true,3,2");
    assert!(page.console().is_empty());
    assert_eq!(
        page.string("document.getElementById('a').textContent"),
        "After"
    );
    assert_eq!(
        page.string("document.querySelector('div.added b').textContent"),
        "inner"
    );
    let html = page.html();
    assert!(
        html.contains("<p id=\"a\">After</p>")
            && html.contains("</script><div class=\"added\"><b>inner</b></div><p>After script</p>"),
        "{html}"
    );
}

#[test]
fn document_write_feeds_the_parser() {
    let mut page = Page::new(URL);
    page.load(
        "<html><body><p>One</p><script>\
         document.write('<p id=\"w\">Written</p>');\
         document.writeln('<p>Line</p>');\
         </script><p>Two</p><script>document.write('<b>')\
         </script>bold</b></body></html>",
    );
    let html = page.html();
    let body = html.split("<body>").nth(1).expect("a body");
    assert!(
        body.starts_with(
            "<p>One</p><script>\
             document.write('<p id=\"w\">Written</p>');\
             document.writeln('<p>Line</p>');\
             </script><p id=\"w\">Written</p><p>Line</p>\n<p>Two</p><script>document.write('<b>')\
             </script><b>bold</b></body>"
        ),
        "{html}"
    );
}

#[test]
fn external_and_deferred_scripts_run_in_order() {
    let mut page = Page::new(URL);
    page.network
        .insert("http://example.test/one.js", "order.push('external-1')");
    page.network
        .insert("http://example.test/sub/two.js", "order.push('external-2')");
    page.load(
        "<html><head><script>var order = ['inline-head']</script>\
         <script src='/one.js'></script><script src='/missing.js'></script>\
         <script src='sub/two.js' defer></script>\
         <script defer>order.push('deferred-inline')</script>\
         <script>order.push('inline-2')</script></head><body>\
         <p id='state'></p><script>document.getElementById('state').textContent = document.readyState</script>\
         <script>document.addEventListener('DOMContentLoaded', function () { order.push('domcontentloaded:' + document.readyState) });\
         window.addEventListener('load', function () { order.push('load') })</script>\
         </body></html>",
    );
    // `defer` means something for a script with a `src` only: an inline
    // script runs where the parser finds it, attribute or no attribute.
    assert_eq!(
        page.string("order.join('|')"),
        "inline-head|external-1|deferred-inline|inline-2|external-2|domcontentloaded:loading|load"
    );
    assert_eq!(
        page.string("document.getElementById('state').textContent"),
        "loading"
    );
    assert_eq!(
        page.ran,
        [
            "inline",
            "/one.js",
            "inline",
            "inline",
            "inline",
            "inline",
            "sub/two.js"
        ]
    );
}

#[test]
fn a_script_that_throws_does_not_stop_the_rest() {
    let mut page = Page::new(URL);
    page.load(
        "<html><body><script>undefinedFunction()</script><script>window.after = 'ran'</script>\
         </body></html>",
    );
    assert_eq!(page.string("window.after"), "ran");
    let console = page.console();
    assert_eq!(console.len(), 1);
    assert_eq!(console[0].0, Level::Uncaught);
    assert_eq!(
        console[0].1,
        "Uncaught ReferenceError: undefinedFunction is not defined"
    );
}

#[test]
fn a_rejection_nobody_catches_is_reported() {
    let mut page = Page::new(URL);
    page.load(
        "<html><body><script>
  (async function () { await null; throw new Error('in an async function'); })();
  Promise.reject(new TypeError('plain')).catch(() => {});
  var soon = Promise.reject('caught at once');
  Promise.resolve().then(() => console.log('done'));
  soon.catch(() => {});
</script><script>
  Promise.reject(42);
  Promise.reject({ code: 7 });
  var next = Promise.reject('caught by the next script');
</script><script>next.catch(() => {})</script>
</body></html>",
    );
    let console = page.console();
    let said: Vec<(Level, String)> = console
        .into_iter()
        .filter(|(level, _)| *level == Level::Uncaught)
        .collect();
    // A rejection is reported at the end of the microtasks of the script
    // that left it, as a browser does: what was caught by then is not,
    // whenever it was rejected; what was caught only by a later script is.
    assert_eq!(
        said,
        [
            (
                Level::Uncaught,
                "Uncaught (in promise) Error: in an async function".to_owned(),
            ),
            (Level::Uncaught, "Uncaught (in promise) 42".to_owned()),
            (
                Level::Uncaught,
                "Uncaught (in promise) [object Object]".to_owned(),
            ),
            (
                Level::Uncaught,
                "Uncaught (in promise) caught by the next script".to_owned(),
            ),
        ]
    );
}

#[test]
fn listeners_run_in_order_and_can_be_removed() {
    let mut page = Page::new(URL);
    page.load("<html><body><div id='outer'><p id='inner'>x</p></div></body></html>");
    page.js(
        "window.seen = [];\
         var outer = document.getElementById('outer'), inner = document.getElementById('inner');\
         outer.addEventListener('click', function (e) { seen.push('outer-capture ' + e.eventPhase + ' ' + (e.target === inner) + ' ' + (e.currentTarget === outer)) }, true);\
         outer.addEventListener('click', function () { seen.push('outer-bubble') });\
         inner.addEventListener('click', function (e) { seen.push('inner ' + e.eventPhase + ' ' + (e.target === inner)) });\
         var once = function () { seen.push('once') };\
         inner.addEventListener('click', once, { once: true });\
         var gone = function () { seen.push('gone') };\
         inner.addEventListener('click', gone);\
         inner.removeEventListener('click', gone);\
         var returned = inner.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));",
    );
    assert_eq!(
        page.string("seen.join(' | ')"),
        "outer-capture 1 true true | inner 2 true | once | outer-bubble"
    );
    assert!(matches!(page.js("returned"), JsValue::Bool(true)));
    // A `once` listener is gone once it ran, and the capture listeners on
    // the ancestors still hear an event that does not bubble.
    page.js("inner.dispatchEvent(new Event('click'))");
    assert_eq!(
        page.string("seen.slice(4).join(' | ')"),
        "outer-capture 1 true true | inner 2 true"
    );
    page.js("outer.dispatchEvent(new Event('click', { bubbles: true }))");
    assert_eq!(
        page.string("seen.slice(6).join(' | ')"),
        "outer-capture 2 false true | outer-bubble"
    );
}

#[test]
fn prevent_default_and_stop_propagation_are_reported() {
    let mut page = Page::new(URL);
    page.load("<html><body><div id='a'><p id='b'>x</p></div></body></html>");
    page.js(
        "window.seen = [];\
         var a = document.getElementById('a'), b = document.getElementById('b');\
         a.addEventListener('x', function () { seen.push('a') });\
         b.addEventListener('x', function (e) { seen.push('b'); e.preventDefault(); e.stopPropagation() });\
         window.cancelled = b.dispatchEvent(new Event('x', { bubbles: true, cancelable: true }));\
         b.dispatchEvent(new Event('y'));",
    );
    assert_eq!(page.string("seen.join()"), "b");
    assert!(!page.boolean("window.cancelled"));
    // An event that cannot be cancelled comes back uncancelled, whatever a
    // listener says, and a listener removed along the way does not run.
    page.js("var kept = b.dispatchEvent(new Event('x'));\
         seen.push(kept, b.dispatchEvent(new Event('x')));");
    assert_eq!(page.string("seen.join()"), "b,b,b,true,true");
    page.js("a.addEventListener('y', function () { seen.push('a-y') });\
         b.dispatchEvent(new Event('y', { bubbles: true }));");
    assert_eq!(page.string("seen.pop()"), "a-y");
    page.js(
        "a.addEventListener('z', function () { seen.push('a-capture') }, true);\
         a.addEventListener('z', function () { seen.push('a-bubble') });\
         b.addEventListener('z', function (e) { seen.push('b'); e.stopImmediatePropagation() });\
         b.addEventListener('z', function () { seen.push('b-second') });\
         b.dispatchEvent(new Event('z', { bubbles: true }));",
    );
    assert_eq!(page.string("seen.slice(-2).join()"), "a-capture,b");
}

#[test]
fn on_properties_and_attributes_are_handlers() {
    let mut page = Page::new(URL);
    page.load(
        "<html><body><button id='b1' onclick='hits.push(\"attribute\")'>One</button>\
         <button id='b2'>Two</button><button id='b3'>Three</button></body></html>",
    );
    page.js(
        "window.hits = [];\
         document.getElementById('b2').onclick = function (e) { hits.push('property:' + e.type + ':' + (this === document.getElementById('b2'))) };\
         document.getElementById('b3').onclick = function () { hits.push('replaced') };\
         document.getElementById('b3').onclick = function () { hits.push('property-2') };\
         document.getElementById('b1').click(); document.getElementById('b2').click(); document.getElementById('b3').click();\
         hits.push(typeof document.getElementById('b1').onclick, document.getElementById('b2').onclick === null, document.getElementById('b1').getAttribute('onclick'));",
    );
    assert_eq!(
        page.string("hits.join(' | ')"),
        "attribute | property:click:true | property-2 | function | false | hits.push(\"attribute\")"
    );
}

#[test]
fn a_handler_and_a_listener_may_be_the_same_function() {
    let mut page = Page::new(URL);
    page.load("<html><body></body></html>");
    page.js(
        "window.hits = 0; const f = () => { hits++ }; const b = document.body;\
         b.onclick = f; b.addEventListener('click', f); b.addEventListener('click', f);\
         b.click(); window.both = hits;\
         b.removeEventListener('click', f); b.click();",
    );
    assert_eq!(page.string("[both, hits].join()"), "2,3");
}

#[test]
fn asking_for_media_leaves_nothing_behind() {
    let mut page = Page::new(URL);
    page.load("<html><body></body></html>");
    page.js("window.added = 0; const add = globalThis.addEventListener;\
         globalThis.addEventListener = function (...a) { added++; return add.apply(this, a) };\
         for (let i = 0; i < 5000; i++) matchMedia('(min-width: ' + i + 'px)').matches;\
         window.idle = added; window.told = [];\
         const wide = matchMedia('(min-width: 5000px)'), f = e => told.push(e.matches);\
         wide.addListener(f); const other = matchMedia('(min-width: 5000px)');\
         other.addEventListener('change', f); other.removeEventListener('change', f);\
         Object.defineProperty(globalThis, 'innerWidth', { value: 6000, configurable: true });\
         dispatchEvent(new Event('resize')); dispatchEvent(new Event('resize'));\
         wide.removeListener(f);\
         Object.defineProperty(globalThis, 'innerWidth', { value: 100, configurable: true });\
         dispatchEvent(new Event('resize'));");
    assert_eq!(
        page.string("[idle, added, told.join()].join('|')"),
        "0|2|true"
    );
}

#[test]
fn the_engine_can_fire_events() {
    let mut page = Page::new(URL);
    page.load(
        "<html><body><script>\
         window.seen = [];\
         document.addEventListener('DOMContentLoaded', function () { seen.push('domcontentloaded:' + document.readyState) });\
         document.body.addEventListener('x', function () { seen.push('body-x') });\
         window.addEventListener('load', function () { seen.push('load') });\
         window.onpopstate = function () { seen.push('popstate') };\
         </script></body></html>",
    );
    page.js("seen.length = 0");
    let document = Target::Node(page.world(|world| world.document_node()));
    let body = Target::Node(
        page.world(|world| world.with_document(body))
            .expect("a body"),
    );
    page.realm
        .fire(
            &mut page.engine,
            document,
            Interface::Event,
            "DOMContentLoaded",
            true,
            false,
        )
        .expect("fire");
    page.realm
        .fire(
            &mut page.engine,
            Target::Window,
            Interface::Event,
            "load",
            false,
            false,
        )
        .expect("fire");
    page.realm
        .fire(&mut page.engine, body, Interface::Event, "x", true, false)
        .expect("fire");
    page.realm
        .fire(
            &mut page.engine,
            Target::Window,
            Interface::Event,
            "popstate",
            false,
            false,
        )
        .expect("fire");
    assert_eq!(
        page.string("seen.join()"),
        "domcontentloaded:loading,load,body-x,popstate"
    );
}

#[test]
fn timers_run_when_due() {
    let mut page = Page::new(URL);
    page.load(
        "<html><body><script>\
         window.log = [];\
         setTimeout(function (a, b) { log.push('timeout:' + a + b) }, 50, 1, 2);\
         var cancelled = setTimeout(function () { log.push('cancelled') }, 10);\
         clearTimeout(cancelled);\
         window.count = 0;\
         window.interval = setInterval(function () { log.push('interval'); if (++count === 3) clearInterval(interval) }, 20);\
         setTimeout('log.push(\"string callback\")', 5);\
         requestAnimationFrame(function (time) { log.push('raf:' + (typeof time)) });\
         window.uncleared = setTimeout(function () { log.push('never') }, 1000);\
         </script></body></html>",
    );
    assert!(page.world(|world| world.has_timers()));
    let start = Instant::now();
    assert_eq!(page.realm.run_due_timers(&mut page.engine, start), 0);
    assert_eq!(
        page.realm
            .run_due_timers(&mut page.engine, start + Duration::from_millis(6)),
        1
    );
    assert_eq!(page.string("log.join()"), "string callback");
    assert_eq!(
        page.realm
            .run_due_timers(&mut page.engine, start + Duration::from_millis(55)),
        3
    );
    assert_eq!(
        page.string("log.join()"),
        "string callback,raf:number,interval,timeout:12"
    );
    assert_eq!(
        page.realm
            .run_due_timers(&mut page.engine, start + Duration::from_millis(200)),
        1
    );
    assert_eq!(
        page.string("log.join()"),
        "string callback,raf:number,interval,timeout:12,interval"
    );
    assert_eq!(
        page.realm
            .run_due_timers(&mut page.engine, start + Duration::from_secs(5)),
        2
    );
    assert!(!page.world(|world| world.has_timers()));
    assert_eq!(page.string("log.pop()"), "never");
}

#[test]
fn a_throwing_timer_is_reported_and_the_rest_run() {
    let mut page = Page::new(URL);
    page.js("window.log = [];\
         setTimeout(function () { null.crash }, 0);\
         setTimeout(function () { log.push('second') }, 0);");
    assert_eq!(
        page.realm.run_due_timers(&mut page.engine, Instant::now()),
        2
    );
    assert_eq!(page.string("log.join()"), "second");
    let console = page.console();
    assert_eq!(console.len(), 1);
    assert_eq!(console[0].0, Level::Uncaught);
    assert_eq!(
        console[0].1,
        "Uncaught TypeError: Cannot read properties of null (reading 'crash')"
    );
}

#[test]
fn the_console_collects_what_is_written() {
    let mut page = Page::new(URL);
    page.js(
        "console.log('a', 1, true, null, undefined, {b: 2}, [1, 'x'], function f () {});\
         console.info('i'); console.warn('w'); console.error('e'); console.debug('d');\
         console.log('%s has %d items', 'list', 3);",
    );
    let function = page.string("String(function f () {})");
    let console = page.console();
    let entries: Vec<(Level, &str)> = console
        .iter()
        .map(|entry| (entry.0, entry.1.as_str()))
        .collect();
    let first = format!("a 1 true null undefined {{\"b\":2}} [1,\"x\"] {function}");
    assert_eq!(
        entries,
        [
            (Level::Log, first.as_str()),
            (Level::Info, "i"),
            (Level::Warn, "w"),
            (Level::Error, "e"),
            (Level::Debug, "d"),
            (Level::Log, "list has 3 items"),
        ]
    );
    assert!(page.console().is_empty());
}

#[test]
fn microtasks_run_when_asked() {
    let mut page = Page::new(URL);
    page.js(
        "window.log = []; Promise.resolve().then(function () { log.push('promise') });\
         queueMicrotask(function () { log.push('queued') });\
         (async function () { log.push('async-start'); await null; log.push('async-end') })();\
         log.push('sync');",
    );
    assert_eq!(page.string("log.join()"), "async-start,sync");
    page.realm.run_microtasks(&mut page.engine);
    assert_eq!(
        page.string("log.join()"),
        "async-start,sync,promise,queued,async-end"
    );
}

#[test]
fn nodes_can_be_moved_copied_and_compared() {
    let mut page = Page::new(URL);
    page.load(
        "<!DOCTYPE html><html><body><div id='a'><p id='p1'>1</p><p id='p2'>2</p></div><section id='s'></section><!-- c --></body></html>",
    );
    page.js(
        "window.out = [];\
         var a = document.getElementById('a'), p1 = document.getElementById('p1'), p2 = document.getElementById('p2'), s = document.getElementById('s');\
         out.push([a.contains(p1), p1.contains(p1), s.contains(p1), a.hasChildNodes(), p1.parentNode === a, p1.parentElement === a]);\
         out.push([s.appendChild(p2) === p2, a.children.length, s.firstChild === p2]);\
         var p3 = p1.cloneNode(true); out.push([p3 !== p1, p3.isEqualNode(p1), p3.isSameNode(p1), p3.textContent]);\
         out.push([a.insertBefore(p3, p1) === p3, a.firstChild === p3]);\
         out.push([a.replaceChild(p2, p1) === p1, a.removeChild(p2) === p2, a.firstChild === p3, p1.parentNode === null, p1.isConnected]);\
         var f = document.createDocumentFragment(); f.appendChild(p1); f.appendChild(p2);\
         out.push([f.childNodes.length, p1.isConnected, String(a.appendChild(f)), f.childNodes.length, a.childNodes.length, a.textContent]);\
         out.push([document.body.compareDocumentPosition(p1)]);\
         out.push([p1.getRootNode() === document, document.querySelector('section').previousSibling.textContent, document.querySelector('section').previousElementSibling.id]);\
         out.push([document.createTextNode('t').data, document.createComment('c').data, document.doctype.name, document.doctype.publicId, document.doctype.systemId, typeof document.doctype.outerHTML]);\
         out.push([typeof document.importNode(p3, true), document.adoptNode(p3) === p3]);\
         p3.remove(); out.push([a.innerHTML, a.getElementsByTagName('p').length]);\
         out.push([typeof p1.lookupPrefix, p1.namespaceURI, p1.prefix, p1.localName, p1.tagName, p1.nodeName, p1.ownerDocument === document, p1.baseURI]);\
         out.push([document.doctype.previousSibling === null, document.body.previousElementSibling.tagName, document.head.nextElementSibling === document.body]);",
    );
    assert_eq!(
        page.string("JSON.stringify(out)"),
        "[[true,true,false,true,true,true],[true,1,true],[true,true,false,\"1\"],[true,true],[true,true,true,true,false],[2,false,\"[object DocumentFragment]\",0,3,\"112\"],[20],[true,\"112\",\"a\"],[\"t\",\"c\",\"html\",\"\",\"\",\"undefined\"],[\"object\",true],[\"<p id=\\\"p1\\\">1</p><p id=\\\"p2\\\">2</p>\",2],[\"function\",\"http://www.w3.org/1999/xhtml\",null,\"p\",\"P\",\"P\",true,\"http://example.test/page?a=1#frag\"],[true,\"HEAD\",true]]"
    );
}

#[test]
fn text_nodes_merge_on_normalize() {
    let mut page = Page::new(URL);
    page.load("<html><body><p id='p'>a</p></body></html>");
    page.js("var p = document.getElementById('p');\
         p.append('b', document.createTextNode('c'), 'd');\
         window.out = [p.childNodes.length, p.textContent];\
         p.normalize();\
         out.push(p.childNodes.length, p.firstChild.data, p.firstChild === p.lastChild);");
    assert_eq!(
        page.string("JSON.stringify(out)"),
        "[4,\"abcd\",1,\"abcd\",true]"
    );
}

#[test]
fn attributes_class_dataset_and_style() {
    let mut page = Page::new(URL);
    page.load(
        "<html><body><div id='a' class='x y' data-name='Value' style='color: red; margin-top: 1px !important' title='T' hidden></div>\
         <input id='i' disabled value='v'></body></html>",
    );
    page.js(
        "var a = document.getElementById('a'), i = document.getElementById('i');\
         window.out = [];\
         a.setAttribute('data-other', '2'); a.id = 'b'; a.className = 'z';\
         out.push(a.getAttribute('data-other'), a.hasAttribute('title'), a.hasAttributes(), a.title, a.id, a.className, a.classList.value, a.classList.length);\
         out.push(a.classList.contains('z'), a.classList.add('q', 'r'), a.classList.toggle('z'), a.classList.item(0), a.classList.toString(), a.className);\
         out.push(a.dataset.other, a.dataset.name, a.getAttribute('data-name')); a.dataset.third = '3';\
         out.push(a.getAttribute('data-third'), a.dataset.third, Object.keys(a.dataset).join(), a.dataset instanceof DOMTokenList ? 'tokens' : 'plain');\
         out.push(a.style.color, a.style.getPropertyValue('margin-top'), a.style.getPropertyPriority('margin-top'), a.style.length, Object.keys(a.style).join());\
         a.style.backgroundColor = 'blue'; a.style.setProperty('margin-left', '2px', 'important'); a.style.removeProperty('color');\
         out.push(a.style.color, a.style.cssText, a.getAttribute('style'), Object.keys(a.style).join());\
         a.removeAttribute('title'); out.push(a.getAttribute('title'), a.title, a.getAttributeNames().join());\
         out.push(a.hidden, i.disabled, i.value, i.tabIndex, a.tabIndex);\
         out.push(a.getAttributeNS(null, 'id'), typeof a.setAttributeNS, a.getAttributeNS('', 'class'), a.getAttributeNS('http://www.w3.org/1999/xhtml', 'id'));\
         out.push(a.attributes.length, a.attributes[0].name, Array.from(a.attributes).map(function (x) { return x.name }).join(','));\
         out.push(typeof a.scrollIntoView, typeof a.getBoundingClientRect, typeof a.focus, typeof a.blur);\
         out.push(a.lang, typeof a.dir, a.accessKey, typeof a.draggable, typeof a.spellcheck, typeof a.contentEditable, typeof a.inputMode, typeof a.translate);\
         delete a.dataset.third; out.push(a.getAttribute('data-third'), Object.keys(a.dataset).join());\
         delete a.style.marginTop; out.push(a.style.cssText, Object.keys(a.style).join(), Object.keys(a.classList).join());",
    );
    assert_eq!(
        page.string("JSON.stringify(out)"),
        "[\"2\",true,true,\"T\",\"b\",\"z\",\"z\",1,true,null,false,\"q\",\"q r\",\"q r\",\"2\",\"Value\",\"Value\",\"3\",\"3\",\"name,other,third\",\"plain\",\"red\",\"1px\",\"important\",2,\"color,marginTop\",\"\",\"margin-top: 1px !important; background-color: blue; margin-left: 2px !important;\",\"margin-top: 1px !important; background-color: blue; margin-left: 2px !important;\",\"marginTop,backgroundColor,marginLeft\",null,\"\",\"id,class,data-name,style,hidden,data-other,data-third\",true,true,\"v\",0,0,\"b\",\"function\",\"q r\",null,7,\"id\",\"id,class,data-name,style,hidden,data-other,data-third\",\"function\",\"function\",\"function\",\"function\",\"\",\"string\",\"\",\"boolean\",\"boolean\",\"string\",\"string\",\"boolean\",null,\"name,other\",\"background-color: blue; margin-left: 2px !important;\",\"backgroundColor,marginLeft\",\"0,1\"]"
    );
    assert!(
        page.html().contains(
            "<div id=\"b\" class=\"q r\" data-name=\"Value\" style=\"background-color: blue; margin-left: 2px !important;\" hidden=\"\" data-other=\"2\">"
        ),
        "{}",
        page.html()
    );
}

#[test]
fn removing_an_attribute_keeps_the_order_of_the_rest() {
    let mut page = Page::new(URL);
    page.load("<html><body><p one='1' two='2' three='3' four='4'></p></body></html>");
    assert_eq!(
        page.string(
            "document.querySelector('p').getAttributeNames().join() + ' ' + document.querySelector('p').outerHTML"
        ),
        "one,two,three,four <p one=\"1\" two=\"2\" three=\"3\" four=\"4\"></p>"
    );
    page.js("var p = document.querySelector('p');\
         p.removeAttribute('two'); p.setAttribute('five', '5'); p.removeAttributeNS(null, 'four');\
         out = p.getAttributeNames().join() + ' ' + p.outerHTML;");
    assert_eq!(
        page.string("out"),
        "one,three,five <p one=\"1\" three=\"3\" five=\"5\"></p>"
    );
}

#[test]
fn html_and_text_round_trip() {
    let mut page = Page::new(URL);
    page.load("<html><body><div id='a'><p>One<p>Two<br>Three</div></body></html>");
    assert_eq!(
        page.string("document.getElementById('a').innerHTML"),
        "<p>One</p><p>Two<br>Three</p>"
    );
    page.js(
        "var a = document.getElementById('a');\
         a.innerHTML = '<b>bold</b> text &amp; more<ul><li>x</li></ul>';\
         window.out = [a.innerHTML, a.textContent, a.childNodes.length, a.outerHTML];\
         a.innerText = 'flat';\
         var b = document.createElement('div'); b.textContent = '<i>not parsed</i>'; out.push(b.innerHTML, b.textContent);\
         out.push(document.body.outerHTML.length > 0, typeof a.innerText, a.innerText);\
         a.insertAdjacentHTML('beforeend', '<i>tail</i>'); out.push(a.lastChild.outerHTML, a.innerHTML);\
         a.insertAdjacentText('afterbegin', 'head:'); out.push(a.firstChild.nodeValue);\
         var c = b.cloneNode(false); c.append('x', document.createElement('span')); out.push(c.innerHTML);\
         c.prepend(document.createTextNode('p:'), 'q'); out.push(c.innerHTML, c.textContent);\
         c.replaceChildren('only'); out.push(c.innerHTML);\
         var d = c.cloneNode(false); d.before('no'); out.push(d.innerHTML);\
         d.replaceWith(document.createTextNode('gone')); out.push(document.body.textContent.indexOf('gone') >= 0);",
    );
    assert_eq!(
        page.string("JSON.stringify(out)"),
        "[\"<b>bold</b> text &amp; more<ul><li>x</li></ul>\",\"bold text & morex\",3,\"<div id=\\\"a\\\"><b>bold</b> text &amp; more<ul><li>x</li></ul></div>\",\"&lt;i&gt;not parsed&lt;/i&gt;\",\"<i>not parsed</i>\",true,\"string\",\"flat\",\"<i>tail</i>\",\"flat<i>tail</i>\",\"head:\",\"x<span></span>\",\"p:qx<span></span>\",\"p:qx\",\"only\",\"\",false]"
    );
    assert!(!page.html().contains("gone"), "{}", page.html());
}

#[test]
fn collections_iterate() {
    let mut page = Page::new(URL);
    page.load("<html><body><p id='p1' name='n1'>a</p><p>b</p><p>c</p></body></html>");
    page.js(
        "window.out = [];\
         var all = document.querySelectorAll('p'), byTag = document.getElementsByTagName('p'), cls = document.getElementsByClassName('nothing');\
         out.push(all.length, all.item(1).textContent, all[2].textContent, all.item(9), typeof all.forEach, all instanceof NodeList);\
         out.push(Array.from(all).map(function (p) { return p.textContent }).join(), [...all].length);\
         var names = []; all.forEach(function (p, i, list) { names.push(i, p.textContent, list === all) }); out.push(names.join());\
         out.push(Array.from(all.keys()).join(), Array.from(all.values()).length, Array.from(all.entries())[0][0], all[0] === all[0], all[0] === document.getElementById('p1'));\
         out.push(byTag.length, byTag.namedItem('n1').id, byTag.namedItem('missing'), byTag instanceof HTMLCollection, typeof byTag.item, byTag.item(0).textContent);\
         out.push(Array.from(byTag).length, [...cls].length, cls.length, typeof cls[0], cls[0], typeof all.namedItem);\
         out.push(document.forms.length, document.images.length, document.scripts.length, document.embeds.length, document.plugins.length, document.anchors.length, document.links.length);\
         document.body.appendChild(document.createElement('p')); out.push(byTag.length, all.length);\
         out.push(document.head.children.length, document.styleSheets.length, document.children.length, document.body.children instanceof HTMLCollection);",
    );
    assert_eq!(
        page.string("JSON.stringify(out)"),
        "[3,\"b\",\"c\",null,\"function\",true,\"a,b,c\",3,\"0,a,true,1,b,true,2,c,true\",\"0,1,2\",3,0,true,true,3,\"p1\",null,true,\"function\",\"a\",3,0,0,\"undefined\",null,\"undefined\",0,0,0,0,0,0,0,4,3,0,0,1,true]"
    );
}

#[test]
fn wrappers_keep_identity() {
    let mut page = Page::new(URL);
    page.load("<html><body><p id='a'>x</p></body></html>");
    assert!(page.boolean(
        "document.getElementById('a') === document.querySelector('p') && document.body.firstChild === document.querySelector('p')"
    ));
    page.js("window.kept = document.getElementById('a'); document.body.removeChild(kept)");
    assert!(page.boolean(
        "kept.parentNode === null && kept.isConnected === false && kept.textContent === 'x'"
    ));
    page.js("document.body.appendChild(kept)");
    assert!(page.boolean("document.getElementById('a') === kept"));
    page.js("document.body.innerHTML = '<p id=\"a\">new</p>'");
    assert!(page.boolean("document.getElementById('a') !== kept && kept.textContent === 'x'"));
    // An attribute marked `[SameObject]` answers with one object; a
    // method's collection is a new one each time.
    assert!(page.boolean(
        "document.body.childNodes === document.body.childNodes && document.children === document.children && document.forms === document.forms"
    ));
    assert!(page.boolean(
        "document.getElementsByTagName('p') !== document.getElementsByTagName('p') && document.querySelectorAll('p') !== document.querySelectorAll('p')"
    ));
    // What hangs off an element is one object each, and each element's
    // is its own.
    page.js("document.body.innerHTML = '<p id=\"a\"></p><p id=\"b\"></p>'");
    assert!(page.boolean(
        "var a = document.getElementById('a'), b = document.getElementById('b');\
         a.style === a.style && a.dataset === a.dataset && a.classList === a.classList &&\
         a.style !== b.style && a.dataset !== b.dataset && a.classList !== b.classList &&\
         Object.prototype.toString.call(a.style) === '[object CSSStyleDeclaration]' &&\
         Object.prototype.toString.call(a.dataset) === '[object DOMStringMap]' &&\
         Object.prototype.toString.call(a.classList) === '[object DOMTokenList]'"
    ));
}

#[test]
fn errors_come_back_with_positions() {
    let mut page = Page::new(URL);
    let error = page.eval("var a = 1;\na.b.c();").expect_err("throws");
    assert_eq!(error.name, "TypeError");
    assert_eq!(error.line, Some(2));
    assert!(error.column.is_some_and(|column| column > 0));
    assert!(
        error
            .stack
            .as_deref()
            .is_some_and(|stack| stack.contains("test.js"))
    );
    let error = page.eval("syntax ! here").expect_err("throws");
    assert!(error.name.contains("SyntaxError"), "{error:?}");
    let error = page
        .eval("throw new RangeError('bad range')")
        .expect_err("throws");
    assert_eq!(error.message, "bad range");
    assert_eq!(page.string("typeof window"), "object");
}

#[test]
fn a_realm_requires_http_or_about_blank() {
    let mut engine = Engine::new(&EngineOptions::default());
    assert!(matches!(
        Realm::create(&mut engine, &RealmOptions::new("about:config")),
        Err(RealmError::InvalidUrl(url)) if url == "about:config"
    ));
    assert!(matches!(
        Realm::create(&mut engine, &RealmOptions::new("example.test/page")),
        Err(RealmError::InvalidUrl(_))
    ));
    assert!(Realm::create(&mut engine, &RealmOptions::new("https://example.test/")).is_ok());
}

#[test]
fn object_helpers_convert_and_report() {
    let mut page = Page::new(URL);
    page.load("<html><body></body></html>");
    assert_eq!(
        page.string(
            "[atob('aGVsbG8='), btoa('hello'), typeof window.matchMedia('(min-width: 1px)').matches, window.matchMedia('(min-width 1px)').matches].join()"
        ),
        "hello,aGVsbG8=,boolean,false"
    );
    assert_eq!(
        page.string("JSON.stringify(window.matchMedia('print').media)"),
        "\"print\""
    );
    assert_eq!(
        page.string(
            "[typeof window.alert, typeof window.confirm, typeof window.prompt, typeof window.open, typeof window.getComputedStyle, typeof window.getSelection].join()"
        ),
        "function,function,function,function,function,function"
    );
    assert_eq!(
        page.string("const s = getComputedStyle(document.body); [s.display, s.color, s.length > 100].join('|')"),
        "block|rgb(0, 0, 0)|true"
    );
    assert_eq!(page.string("window.origin"), "http://example.test");
    assert_eq!(
        page.string("[window.closed, window.opener, window.status].join()"),
        "false,,"
    );
    assert_eq!(
        page.string(
            "[typeof window.performance.now, typeof window.crypto.getRandomValues, typeof window.history.pushState, typeof window.screen.width].join()"
        ),
                "function,function,function,number"
    );
    assert!(page.boolean("window.performance.now() >= 0"));
    assert!(page.boolean("window.performance.timeOrigin > 0"));
    assert_eq!(page.string("typeof window.queueMicrotask"), "function");
}
