//! The Web IDL and what a realm exposes must say the same thing.
//!
//! [`stint_webapi::bindings::INTERFACES`] is what the IDL in `idl/` says,
//! as the generator read it. The first test here asks a realm about every
//! interface and member in it, and refuses anything a script can find on
//! an IDL-described prototype that the IDL does not tell of. The others
//! are about what the generated members do.

use stint_js::{Engine, EngineOptions, JsValue};
use stint_webapi::bindings::{Info, Kind};
use stint_webapi::{Interface, Realm, RealmOptions};

/// An engine with a realm on it, asked questions in JavaScript.
struct Page {
    engine: Engine,
    realm: Realm,
}

impl Page {
    fn new(source: &str) -> Self {
        let mut engine = Engine::new(&EngineOptions::default());
        let realm = Realm::create(&mut engine, &RealmOptions::new("http://example.test/page"))
            .expect("realm");
        let mut page = Self { engine, realm };
        page.load(source);
        page
    }

    fn load(&mut self, html: &str) {
        // The fixtures here have no scripts: the parser can have it all.
        self.realm.with_world(&mut self.engine, |world| {
            world.feed(html.as_bytes());
            world.finish_parsing();
        });
    }

    /// What `source` answers, as JSON.
    fn json(&mut self, source: &str) -> String {
        match self.eval(source) {
            JsValue::String(text) => text,
            other => panic!("{source} gave {other:?}, not a string"),
        }
    }

    fn eval(&mut self, source: &str) -> JsValue {
        self.realm
            .eval(&mut self.engine, source, "idl.js")
            .unwrap_or_else(|error| panic!("{source} failed: {error:?}"))
    }

    /// The message of what `source` throws.
    fn throws(&mut self, source: &str) -> String {
        let wrapped = format!(
            "(() => {{ try {{ {source}; return 'nothing was thrown'; }} catch (e) {{ return e.name + ': ' + e.message; }} }})()"
        );
        self.json(&wrapped)
    }
}

/// The IDL's tables as JavaScript can read them.
fn described() -> String {
    fn members(info: &Info) -> String {
        info.members
            .iter()
            .map(|member| {
                let kind = match member.kind {
                    Kind::Method => {
                        format!("\"kind\":\"method\",\"length\":{}", member.length)
                    }
                    Kind::ArrayMethod => {
                        format!("\"kind\":\"arrayMethod\",\"length\":{}", member.length)
                    }
                    Kind::Static => {
                        format!("\"kind\":\"static\",\"length\":{}", member.length)
                    }
                    Kind::Constructor => {
                        format!("\"kind\":\"constructor\",\"length\":{}", member.length)
                    }
                    Kind::Attribute { readonly } => {
                        format!("\"kind\":\"attribute\",\"readonly\":{readonly}")
                    }
                    Kind::Constant(value) => {
                        format!("\"kind\":\"constant\",\"value\":{value}")
                    }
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

/// What scripts answer for on each prototype, as an object of names.
fn on_demand() -> String {
    let mut found = std::collections::BTreeMap::<_, Vec<_>>::new();
    for (interface, name) in stint_webapi::demand::members() {
        found.entry(interface.name()).or_default().push(name);
    }
    let found: Vec<_> = found
        .iter()
        .map(|(interface, names)| format!("{interface}: {:?}", names.join(" ")))
        .collect();
    format!("{{{}}}", found.join(","))
}

/// What the realm has for every interface the IDL describes: a line for
/// each thing wrong, or the empty string.
fn audit() -> String {
    let mut page = Page::new("");
    page.json(&format!(
        r#"(() => {{
            const report = [];
            const check = (ok, what) => {{ if (!ok) report.push(what); }};
            const interfaces = [{described}];
            const on_demand = {on_demand};
            // Only what the IDL exposes to a window is on a window's global.
            for (const info of interfaces) {{
                if (info.exposed.length && !info.exposed.includes('*') && !info.exposed.includes('Window')) continue;
                const ctor = globalThis[info.name];
                check(typeof ctor === 'function', info.name + ' is not a constructor');
                check(ctor.name === info.name, info.name + '.name is ' + ctor.name);
                const proto = ctor.prototype;
                const onTheConstructor = new Set(['length', 'name', 'prototype']);
                const parent = info.parent === null ? Object.prototype : globalThis[info.parent].prototype;
                check(Object.getPrototypeOf(proto) === parent, info.name + '.prototype has the wrong parent');
                check(proto[Symbol.toStringTag] === info.name, info.name + ' has the wrong toStringTag');
                const documented = new Set(['constructor', ...(on_demand[info.name] ?? '').split(' ')]);
                // Written in `web.js`, not bound from the IDL.
                if (info.name === 'Element') for (const own of ['attachShadow', 'shadowRoot', 'animate', 'getAnimations', 'webkitMatchesSelector', 'getHTML', 'setHTMLUnsafe']) documented.add(own);
                // Script-installed document and hyperlink APIs, outside the generated IDL.
                if (info.name === 'Document') documented.add('adoptedStyleSheets');
                if (info.name === 'Document') {{
                    documented.add('createRange');
                    check(typeof proto.createRange === 'function', 'missing createRange');
                }}
                if (info.name === 'HTMLElement') {{
                    for (const part of ['protocol','host','hostname','port','pathname','search','hash','origin','username','password','content','files']) {{
                        documented.add(part);
                        check(typeof Object.getOwnPropertyDescriptor(proto,part)?.get === 'function', 'missing getter for ' + part);
                    }}
                }}
                if (info.name === 'HTMLElement') for (const own of ['getContext', 'toDataURL', 'toBlob', 'open', 'returnValue', 'show', 'showModal', 'close', 'form', 'elements', 'options', 'selectedOptions', 'selectedIndex', 'index', 'text', 'isContentEditable']) documented.add(own);
                if (info.name === 'URL') documented.add('searchParams');
                // A constant is on every interface that inherits it, as Web IDL says: on the prototype and on the constructor.
                for (let above = interfaces.find(other => other.name === info.parent); above;
                     above = interfaces.find(other => other.name === above.parent))
                    for (const member of above.members) if (member.kind === 'constant') {{ documented.add(member.name); onTheConstructor.add(member.name); }}
                for (const member of info.members) {{
                    if (member.kind === 'constructor') {{
                        check(ctor.length === member.length, info.name + ' takes ' + ctor.length + ' arguments to construct, not ' + member.length);
                        continue;
                    }}
                    if (member.kind === 'static') {{
                        onTheConstructor.add(member.name);
                        const where = info.name + '.' + member.name;
                        const d = Object.getOwnPropertyDescriptor(ctor, member.name);
                        check(d !== undefined, where + ' is not an own property of the constructor');
                        if (d === undefined) continue;
                        check(typeof d.value === 'function', where + ' is not a function');
                        check(d.enumerable === (member.name !== '@@iterator'), where + (d.enumerable ? ' is' : ' is not') + ' enumerable');
                        check(d.writable === true, where + ' is not writable');
                        check(d.configurable === true, where + ' cannot be defined again');
                        check(d.value.name === member.name, where + ' is named ' + d.value.name);
                        check(d.value.length === member.length, where + ' takes ' + d.value.length + ' arguments, not ' + member.length);
                        check(Function.prototype.toString.call(d.value).indexOf('[native code]') !== -1, where + ' does not print as native');
                        continue;
                    }}
                    documented.add(member.name);
                    const where = info.name + '.prototype.' + member.name;
                    if (member.kind === 'constant') {{
                        onTheConstructor.add(member.name);
                        check(ctor[member.name] === member.value, where + ' is not ' + member.value + ' on the constructor');
                        check(proto[member.name] === member.value, where + ' is not ' + member.value + ' on the prototype');
                        continue;
                    }}
                    const d = Object.getOwnPropertyDescriptor(proto, member.name);
                    check(d !== undefined, where + ' is not an own property of the prototype');
                    if (d === undefined) continue;
                    check(d.enumerable === (member.name !== '@@iterator'), where + (d.enumerable ? ' is' : ' is not') + ' enumerable');
                    check(d.configurable === true, where + ' cannot be defined again');
                    if (member.kind === 'arrayMethod') {{
                        // Web IDL gives an iterable interface Array.prototype's own methods, which any array-like can use.
                        check(d.value === Array.prototype[member.name], where + ' is not Array.prototype\'s');
                        check(d.value.name === member.name, where + ' is named ' + d.value.name);
                        check(d.value.length === member.length, where + ' takes ' + d.value.length + ' arguments, not ' + member.length);
                        continue;
                    }}
                    if (member.kind === 'method') {{
                        check(typeof d.value === 'function', where + ' is not a function');
                        check(d.writable === true, where + ' is not writable');
                        check(d.value.name === member.name, where + ' is named ' + d.value.name);
                        check(d.value.length === member.length, where + ' takes ' + d.value.length + ' arguments, not ' + member.length);
                        check(Function.prototype.toString.call(d.value).indexOf('[native code]') !== -1, where + ' does not print as native');
                        let threw = '';
                        try {{ d.value.call({{}}); }} catch (e) {{ threw = e.name + ': ' + e.message; }}
                        check(threw === 'TypeError: Illegal invocation', where + ' on a plain object ' + (threw === '' ? 'did not throw' : 'threw ' + threw));
                    }} else {{
                        check(typeof d.get === 'function', where + ' has no getter');
                        check(d.get.name === 'get ' + member.name, where + '\'s getter is named ' + d.get.name);
                        check(d.get.length === 0, where + '\'s getter takes arguments');
                        if (member.readonly) {{
                            check(d.set === undefined, where + ' has a setter though it is read-only');
                        }} else {{
                            check(typeof d.set === 'function', where + ' has no setter');
                            check(d.set.name === 'set ' + member.name, where + '\'s setter is named ' + d.set.name);
                            check(d.set.length === 1, where + '\'s setter takes ' + d.set.length + ' arguments');
                        }}
                        let threw = '';
                        try {{ proto[member.name]; }} catch (e) {{ threw = e.name + ': ' + e.message; }}
                        check(threw === 'TypeError: Illegal invocation', where + ' read on the prototype ' + (threw === '' ? 'did not throw' : 'threw ' + threw));
                    }}
                }}
                // What `members.js` and `document.js` add prints as script: it is no binding of the IDL's.
                const scripted = own => {{
                    const {{value, get, set}} = Object.getOwnPropertyDescriptor(proto, own);
                    return [value, get, set].some(fn => typeof fn === 'function' && !Function.prototype.toString.call(fn).includes('[native code]'));
                }};
                // `members.rs` has those that only some tags have.
                const byTag = new Set(info.name === 'HTMLElement' ? {by_tag:?} : []);
                for (const own of Object.getOwnPropertyNames(proto)) {{
                    if (scripted(own) || byTag.has(own)) continue;
                    check(documented.has(own), info.name + '.prototype.' + own + ' is not in the IDL');
                }}
                // An iterable interface iterates as an array does.
                if (info.members.some(member => member.kind === 'arrayMethod')) {{
                    check(proto[Symbol.iterator] === Array.prototype[Symbol.iterator], info.name + ' does not iterate as an array does');
                }}
                for (const own of Object.getOwnPropertyNames(ctor)) {{
                    check(onTheConstructor.has(own), info.name + '.' + own + ' is not in the IDL');
                }}
                // `web.js` gives `EventTarget` a constructor, for the targets a script makes.
                if (info.name !== 'EventTarget' && !info.members.some(member => member.kind === 'constructor')) {{
                    let threw = '';
                    try {{ new ctor(); }} catch (e) {{ threw = e.name + ': ' + e.message; }}
                    check(threw === 'TypeError: Illegal constructor', info.name + ' constructs though the IDL gives it no constructor: ' + (threw === '' ? 'nothing was thrown' : threw));
                }}
            }}
            return report.join('\n');
        }})()"#,
        described = described(),
        on_demand = on_demand(),
        by_tag = stint_webapi::members::names().collect::<Vec<_>>()
    ))
}

#[test]
fn every_interface_the_idl_describes_is_installed_as_the_idl_tells_it() {
    assert!(!stint_webapi::bindings::INTERFACES.is_empty());
    let report = audit();
    assert_eq!(report, "", "the realm and the IDL disagree:\n{report}");
}

#[test]
fn the_idl_and_the_engine_agree_on_inheritance() {
    for info in stint_webapi::bindings::INTERFACES {
        let interface = Interface::ALL
            .iter()
            .find(|known| known.name() == info.name)
            .unwrap_or_else(|| panic!("{} is in the IDL but not an Interface", info.name));
        let parent = interface.parent().map(Interface::name);
        assert_eq!(parent, info.parent, "{}", info.name);
    }
}

#[test]
fn the_generator_ran_on_the_idl() {
    // A member of each kind, from `idl/dom.widl`, and what the mixins
    // `CharacterData` includes add to it, in the order the IDL has them.
    let character_data = stint_webapi::bindings::INTERFACES
        .iter()
        .find(|info| info.name == "CharacterData")
        .expect("CharacterData");
    let names: Vec<&str> = character_data
        .members
        .iter()
        .map(|member| member.name)
        .collect();
    assert_eq!(
        names,
        [
            "data",
            "length",
            "appendData",
            "insertData",
            "deleteData",
            "replaceData",
            "substringData",
            "previousElementSibling",
            "nextElementSibling",
            "before",
            "after",
            "replaceWith",
            "remove",
        ]
    );
    assert_eq!(character_data.parent, Some("Node"));
    assert_eq!(
        character_data.members[2].kind,
        Kind::Method,
        "appendData is a method"
    );
    assert_eq!(character_data.members[2].length, 1);
    assert_eq!(
        character_data.members[1].kind,
        Kind::Attribute { readonly: true },
        "length is read-only"
    );
}

// ---- What the members do ----

#[test]
fn character_data_reads_and_writes_its_text() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const text = document.createTextNode('hello');
                const comment = document.createComment('note');
                const out = [];
                out.push([text.data, text.length, comment.data, comment.length]);
                text.data = 'again';
                comment.data = null;
                out.push([text.data, text.length, comment.data]);
                text.data = 42;
                out.push(text.data, typeof text.data);
                out.push(text instanceof Text, text instanceof CharacterData, text instanceof Node, comment instanceof Text);
                out.push(Object.prototype.toString.call(text), Object.prototype.toString.call(comment));
                return JSON.stringify(out);
            })()"#
        ),
        r#"[["hello",5,"note",4],["again",5,""],"42","string",true,true,true,false,"[object Text]","[object Comment]"]"#
    );
    assert_eq!(
        page.throws("document.createTextNode('x').data = Symbol('s')"),
        "TypeError: Cannot convert a Symbol value to a string"
    );
}

#[test]
fn length_counts_what_the_dom_counts() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(r#"JSON.stringify([document.createTextNode('a\u{1F600}b').length, document.createTextNode('').length, document.createComment('\u00e9\u00e9').length])"#),
        "[4,0,2]"
    );
}

#[test]
fn the_methods_of_character_data() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const text = document.createTextNode('hello world');
                const out = [];
                out.push([text.appendData('!'), text.data]);
                out.push([text.insertData(5, ','), text.data]);
                out.push([text.deleteData(0, 6), text.data]);
                out.push([text.replaceData(0, 6, 'WORLD'), text.data]);
                out.push([text.substringData(0, 5), text.substringData(5, 100), text.substringData(3, 100), text.substringData(6, 1)]);
                out.push(text.data);
                // Numbers convert as Web IDL says: toward zero, modulo 2^32,
                // and a count past the end is cut to what is left.
                const other = document.createTextNode('abcdef');
                other.deleteData(1.9, 2.9);
                out.push(other.data);
                other.deleteData(1, -1);
                out.push(other.data);
                other.replaceData(0, 0, '0');
                out.push(other.data);
                out.push([other.substringData(NaN, Infinity), other.substringData('1', '2')]);
                return JSON.stringify(out);
            })()"#
        ),
        // The methods answer `undefined`, which JSON writes as null.
        r#"[[null,"hello world!"],[null,"hello, world!"],[null," world!"],[null,"WORLD!"],["WORLD","!","LD!",""],"WORLD!","adef","a","0a",["","a"]]"#
    );
}

#[test]
fn a_wrong_call_is_refused_as_a_browser_refuses_it() {
    let mut page = Page::new("");
    for (source, expected) in [
        (
            "document.createTextNode('x').deleteData(1)",
            "TypeError: Failed to execute 'deleteData' on 'CharacterData': 2 arguments required, but only 1 present.",
        ),
        (
            "document.createTextNode('x').appendData()",
            "TypeError: Failed to execute 'appendData' on 'CharacterData': 1 argument required, but only 0 present.",
        ),
        (
            "document.createTextNode('abc').substringData(4, 1)",
            "IndexSizeError: Failed to execute 'substringData' on 'CharacterData': The offset 4 is greater than the node's length (3).",
        ),
        (
            "document.createTextNode('abc').insertData(-1, 'x')",
            "IndexSizeError: Failed to execute 'insertData' on 'CharacterData': The offset 4294967295 is greater than the node's length (3).",
        ),
        (
            "document.createTextNode('abc').appendData(Symbol('s'))",
            "TypeError: Cannot convert a Symbol value to a string",
        ),
        (
            "CharacterData.prototype.appendData.call({}, 'x')",
            "TypeError: Illegal invocation",
        ),
        (
            "CharacterData.prototype.data",
            "TypeError: Illegal invocation",
        ),
        (
            "Object.getOwnPropertyDescriptor(CharacterData.prototype, 'data').get.call(document.body)",
            "TypeError: Illegal invocation",
        ),
        // A primitive receiver is refused too, by the hand-written members
        // of `Node` as by the generated ones.
        (
            "Node.prototype.appendChild.call(5, document.body)",
            "TypeError: Illegal invocation",
        ),
        (
            "CharacterData.prototype.substringData.call('text', 0, 1)",
            "TypeError: Illegal invocation",
        ),
        (
            "document.createTextNode('x').substringData('a', Symbol('s'))",
            "TypeError: Cannot convert a Symbol value to a number",
        ),
    ] {
        assert_eq!(page.throws(source), expected, "{source}");
    }
}

#[test]
fn accessors_are_where_a_browser_has_them() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const text = document.createTextNode('t');
                const own = Object.getOwnPropertyDescriptor(Text.prototype, 'data');
                const described = Object.getOwnPropertyDescriptor(CharacterData.prototype, 'data');
                const length = Object.getOwnPropertyDescriptor(CharacterData.prototype, 'length');
                const out = [];
                out.push(own === undefined);
                out.push([typeof described.get, described.get.name, described.get.length, typeof described.set, described.set.name, described.set.length]);
                out.push([described.enumerable, described.configurable]);
                out.push([typeof length.get, length.set, length.enumerable, length.configurable]);
                out.push([text.hasOwnProperty('data'), 'data' in text, Object.keys(text).length]);
                out.push(Object.getOwnPropertyDescriptor(CharacterData.prototype, 'substringData').value.name);
                out.push(Object.getOwnPropertyNames(Text.prototype).join());
                out.push(CharacterData.name, Text.name, Comment.name, ProcessingInstruction.name, DocumentType.name);
                return JSON.stringify(out);
            })()"#
        ),
        r#"[true,["function","get data",0,"function","set data",1],[true,true],["function",null,true,true],[false,true,0],"substringData","splitText,wholeText,ELEMENT_NODE,ATTRIBUTE_NODE,TEXT_NODE,CDATA_SECTION_NODE,ENTITY_REFERENCE_NODE,ENTITY_NODE,PROCESSING_INSTRUCTION_NODE,COMMENT_NODE,DOCUMENT_NODE,DOCUMENT_TYPE_NODE,DOCUMENT_FRAGMENT_NODE,NOTATION_NODE,DOCUMENT_POSITION_DISCONNECTED,DOCUMENT_POSITION_PRECEDING,DOCUMENT_POSITION_FOLLOWING,DOCUMENT_POSITION_CONTAINS,DOCUMENT_POSITION_CONTAINED_BY,DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC,constructor,assignedSlot","CharacterData","Text","Comment","ProcessingInstruction","DocumentType"]"#
    );
}

#[test]
fn text_splits_and_reads_whole() {
    let mut page = Page::new("<!DOCTYPE html><html><body><p>ab<!-- c -->cd</p></body></html>");
    assert_eq!(
        page.json(
            r#"(() => {
                const p = document.querySelector('p');
                const first = p.firstChild;
                const out = [];
                out.push([first.data, first.wholeText]);
                const tail = first.splitText(1);
                out.push([first.data, tail.data, tail instanceof Text, first.nextSibling === tail, first.wholeText, p.textContent]);
                out.push(document.createTextNode('alone').splitText(2).isConnected);
                out.push(document.body.firstChild.firstChild.wholeText);
                return JSON.stringify(out);
            })()"#
        ),
        // The comment ends the run of text nodes, so the first text's
        // `wholeText` stops at it.
        r#"[["ab","ab"],["a","b",true,true,"ab","abcd"],false,"ab"]"#
    );
    assert_eq!(
        page.throws("document.createTextNode('ab').splitText(3)"),
        "IndexSizeError: Failed to execute 'splitText' on 'Text': The offset 3 is greater than the node's length (2)."
    );
}

#[test]
fn processing_instructions_and_doctypes_say_what_they_are() {
    let mut page = Page::new(
        "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.01//EN\" \"http://www.w3.org/TR/html4/strict.dtd\"><html><body></body></html>",
    );
    assert_eq!(
        page.json(
            r#"(() => {
                const doctype = document.doctype;
                const out = [[doctype.name, doctype.publicId, doctype.systemId, doctype instanceof DocumentType, Object.prototype.toString.call(doctype)]];
                out.push([typeof doctype.data, typeof doctype.appendData, typeof doctype.outerHTML]);
                return JSON.stringify(out);
            })()"#
        ),
        r#"[["html","-//W3C//DTD HTML 4.01//EN","http://www.w3.org/TR/html4/strict.dtd",true,"[object DocumentType]"],["undefined","undefined","undefined"]]"#
    );
}

// ---- `URL` ----

#[test]
fn a_url_is_read_as_the_url_standard_writes_it() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const url = new URL('http://user:pw@example.com:8080/p?a=1#f');
                const out = [];
                out.push([url.href, url.protocol, url.username, url.password, url.host, url.hostname, url.port, url.pathname, url.search, url.hash, url.origin]);
                // What the parser makes of what it is given: one case, the default port dropped, dot segments resolved.
                const normalized = new URL('https://EXAMPLE.com:443/a/../b?q=1#frag');
                out.push([normalized.href, normalized.origin, normalized.host, normalized.port]);
                // Read against a base: another string, or a `URL`, which stringifies.
                out.push([
                    new URL('../x', 'https://a.test/dir/page').href,
                    new URL('', 'https://a.test/dir/page').href,
                    new URL('/x', new URL('https://a.test/d/')).href,
                    new URL('x', 'https://a.test/d/').href,
                    new URL('  https://a.test/x  ').href,
                ]);
                // A lone surrogate is U+FFFD, as `USVString` says.
                out.push(new URL('https://a.test/\ud800').pathname);
                out.push([new URL('https://faß.example/').host, new URL('https://a.test/a b').href]);
                // A tuple origin for the schemes that have one, and `null` for the rest.
                out.push([
                    new URL('https://a.test:443/x').origin,
                    new URL('ws://a.test:8000/x').origin,
                    new URL('data:text/plain,x').origin,
                    new URL('file:///tmp/x').origin,
                    new URL('mailto:x@y.z').origin,
                    new URL('foo://host:1/x').origin,
                    new URL('blob:https://a.test/uuid').origin,
                ]);
                // The path of an opaque-path URL is its whole opaque path, and an empty
                // query or fragment reads as none.
                out.push([new URL('data:text/plain,x').pathname, new URL('data:text/plain,x').search, new URL('https://a.test/?').search, new URL('https://a.test/#').hash]);
                return JSON.stringify(out);
            })()"#
        ),
        r##"[["http://user:pw@example.com:8080/p?a=1#f","http:","user","pw","example.com:8080","example.com","8080","/p","?a=1","#f","http://example.com:8080"],["https://example.com/b?q=1#frag","https://example.com","example.com",""],["https://a.test/x","https://a.test/dir/page","https://a.test/x","https://a.test/d/x","https://a.test/x"],"/%EF%BF%BD",["xn--fa-hia.example","https://a.test/a%20b"],["https://a.test","ws://a.test:8000","null","null","null","null","https://a.test"],["text/plain,x","","",""]]"##
    );
}

#[test]
fn the_parts_of_a_url_are_set_as_the_url_standard_sets_them() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const fresh = () => new URL('http://user:pw@example.com:8080/p?a=1#f');
                const out = [];
                // A scheme of the same kind is taken, with or without its colon; any other is refused, and so is a wrong name.
                const scheme = fresh();
                scheme.protocol = 'https';
                out.push(scheme.href);
                scheme.protocol = 'ftp:';
                out.push(scheme.href);
                scheme.protocol = 'bogus';
                out.push(scheme.href);
                scheme.protocol = '1abc';
                out.push(scheme.href);
                out.push(new URL('http://a.test/x').protocol = 'https', new URL('http://a.test/x').href);
                const swapped = new URL('https://a.test/x');
                swapped.protocol = 'file';
                out.push(swapped.href);
                // Credentials are percent-encoded, and a URL without a host has none to set.
                const credentials = fresh();
                credentials.username = 'new user';
                out.push(credentials.href);
                credentials.password = '';
                out.push(credentials.href);
                credentials.password = 'p w';
                out.push([credentials.href, credentials.password]);
                const data = new URL('data:text/plain,x');
                data.username = 'x';
                out.push(data.href);
                // The host takes a port with it when one is given, keeps its own when none is, and ignores the rest of the value.
                const host = fresh();
                host.host = 'other.test:9090';
                out.push(host.href);
                host.host = 'third.test';
                out.push(host.href);
                host.host = 'bad host';
                out.push(host.href);
                host.host = 'fourth.test/ignored?q#f';
                out.push(host.href);
                // The hostname takes no port.
                const hostname = fresh();
                hostname.hostname = 'third.test:99';
                out.push(hostname.href);
                hostname.hostname = '[::1]';
                out.push(hostname.href);
                hostname.hostname = '';
                out.push(hostname.href);
                // A port is its leading digits, when they are one; the scheme's own is no port.
                const port = fresh();
                port.port = '';
                out.push(port.href);
                port.port = '8080x';
                out.push(port.href);
                for (const refused of ['x', '70000']) { port.port = refused; }
                out.push(port.href);
                port.port = '0';
                out.push(port.href);
                port.port = '80';
                out.push(port.href);
                // A path has its dot segments resolved, and a question mark or hash in it is encoded.
                const path = fresh();
                path.pathname = '';
                out.push(path.href);
                path.pathname = 'a/../b/./c?d#e';
                out.push(path.href);
                path.pathname = '/a b';
                out.push([path.href, path.pathname]);
                out.push(new URL('foo://h/a').pathname = '', new URL('foo://h/a').href);
                const hostless = new URL('foo:/a');
                hostless.pathname = '';
                out.push(hostless.href);
                const opaque = new URL('data:text/plain,x');
                opaque.pathname = 'q';
                out.push(opaque.href);
                // The empty string removes a query or a fragment; a lone marker makes an empty one; the leading marker is optional.
                const search = fresh();
                search.search = '';
                out.push(search.href);
                search.search = '?q=2';
                out.push(search.href);
                search.search = 'q=3';
                out.push(search.href);
                search.search = 'a b';
                out.push(search.href);
                search.search = 'a#b';
                out.push(search.href);
                search.search = '?';
                out.push([search.href, search.search]);
                const hash = fresh();
                hash.hash = '';
                out.push(hash.href);
                hash.hash = '#g';
                out.push(hash.href);
                hash.hash = 'g g';
                out.push(hash.href);
                hash.hash = '#';
                out.push([hash.href, hash.hash]);
                hash.hash = 'a>b';
                out.push(hash.href);
                // `href` takes a whole URL, and is the setter that throws.
                const href = fresh();
                href.href = 'https://other.test/x';
                out.push([href.href, href.host]);
                return JSON.stringify(out);
            })()"#
        ),
        r##"["https://user:pw@example.com:8080/p?a=1#f","ftp://user:pw@example.com:8080/p?a=1#f","ftp://user:pw@example.com:8080/p?a=1#f","ftp://user:pw@example.com:8080/p?a=1#f","https","http://a.test/x","file://a.test/x","http://new%20user:pw@example.com:8080/p?a=1#f","http://new%20user@example.com:8080/p?a=1#f",["http://new%20user:p%20w@example.com:8080/p?a=1#f","p%20w"],"data:text/plain,x","http://user:pw@other.test:9090/p?a=1#f","http://user:pw@third.test:9090/p?a=1#f","http://user:pw@third.test:9090/p?a=1#f","http://user:pw@fourth.test:9090/p?a=1#f","http://user:pw@example.com:8080/p?a=1#f","http://user:pw@[::1]:8080/p?a=1#f","http://user:pw@[::1]:8080/p?a=1#f","http://user:pw@example.com/p?a=1#f","http://user:pw@example.com:8080/p?a=1#f","http://user:pw@example.com:8080/p?a=1#f","http://user:pw@example.com:0/p?a=1#f","http://user:pw@example.com/p?a=1#f","http://user:pw@example.com:8080/?a=1#f","http://user:pw@example.com:8080/b/c%3Fd%23e?a=1#f",["http://user:pw@example.com:8080/a%20b?a=1#f","/a%20b"],"","foo://h/a","foo:/","data:text/plain,x","http://user:pw@example.com:8080/p#f","http://user:pw@example.com:8080/p?q=2#f","http://user:pw@example.com:8080/p?q=3#f","http://user:pw@example.com:8080/p?a%20b#f","http://user:pw@example.com:8080/p?a%23b#f",["http://user:pw@example.com:8080/p?#f",""],"http://user:pw@example.com:8080/p?a=1","http://user:pw@example.com:8080/p?a=1#g","http://user:pw@example.com:8080/p?a=1#g%20g",["http://user:pw@example.com:8080/p?a=1#",""],"http://user:pw@example.com:8080/p?a=1#a%3Eb",["https://other.test/x","other.test"]]"##
    );
}

#[test]
fn a_url_stringifies_to_its_href() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const url = new URL('https://a.test/x');
                return JSON.stringify([
                    String(url), `${url}`, JSON.stringify(url), url.toString(), url.toJSON(),
                    url.toString.name, url.toString.length, typeof url.toJSON,
                    Object.prototype.toString.call(url), url instanceof URL, Object.getPrototypeOf(url) === URL.prototype,
                    Object.getOwnPropertyNames(url).length,
                ]);
            })()"#
        ),
        r#"["https://a.test/x","https://a.test/x","\"https://a.test/x\"","https://a.test/x","https://a.test/x","toString",0,"function","[object URL]",true,true,0]"#
    );
}

#[test]
fn url_parses_and_says_whether_it_can() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const made = URL.parse('/x', 'https://a.test/d/');
                return JSON.stringify([
                    URL.canParse('https://x.test'), URL.canParse('/x'), URL.canParse('/x', 'https://a.test/'), URL.canParse('/x', 'nope'), URL.canParse('x', 'https://a.test/'),
                    URL.parse('/x'), URL.parse('x', 'nope'), made.href, made instanceof URL,
                    // A new object every time.
                    URL.parse('https://a.test/') === URL.parse('https://a.test/'),
                    URL.name, URL.length, URL.parse.name, URL.parse.length, URL.canParse.length,
                    // A static does not care what it is called on.
                    URL.canParse.call({}, 'https://x.test'),
                ]);
            })()"#
        ),
        r#"[true,false,true,false,true,null,null,"https://a.test/x",true,false,"URL",1,"parse",1,1,true]"#
    );
}

#[test]
fn a_blob_is_kept_under_a_url_the_page_made() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const caught = f => { try { const v = f(); return 'nothing was thrown: ' + v; } catch (e) { return e.name + ': ' + e.message; } };
                const under = 'blob:http://example.test/';
                const key = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
                const fresh = url => url.startsWith(under) && key.test(url.slice(under.length));
                const blob = new Blob(['hi'], {type: 'TEXT/PLAIN'});
                const url = URL.createObjectURL(blob);
                const again = URL.createObjectURL(blob);
                const parsed = new URL(url);
                const own = Object.getOwnPropertyDescriptor(URL, 'createObjectURL');
                return JSON.stringify([
                    // The page's origin, and a UUID that no other URL has.
                    fresh(url), fresh(again) && again !== url,
                    // A URL of its own, whose path is opaque.
                    parsed.href === url, parsed.origin, parsed.protocol, parsed.host, parsed.pathname === url.slice('blob:'.length),
                    parsed.search, parsed.hash,
                    // A `File` is a `Blob`, and so is a class a script derives from one.
                    fresh(URL.createObjectURL(new File(['x'], 'f.txt'))),
                    fresh(URL.createObjectURL(new (class extends Blob {})(['y']))),
                    // Too few arguments is one complaint...
                    caught(() => URL.createObjectURL()),
                    // ...and what is not a `Blob` is another: browsers overload this for a `MediaSource`.
                    caught(() => URL.createObjectURL(undefined)),
                    caught(() => URL.createObjectURL(null)),
                    caught(() => URL.createObjectURL('x')),
                    caught(() => URL.createObjectURL({})),
                    caught(() => URL.createObjectURL(document)),
                    caught(() => URL.createObjectURL(new Uint8Array(3))),
                    caught(() => URL.createObjectURL(blob.text)),
                    caught(() => URL.createObjectURL({get size() { return 1; }, get type() { return ''; }})),
                    // An ordinary static, whatever it is called on.
                    URL.createObjectURL.name, URL.createObjectURL.length, typeof url,
                    own.writable, own.enumerable, own.configurable,
                    fresh(URL.createObjectURL.call({}, blob)),
                    (() => { const apart = URL.createObjectURL; return fresh(apart(blob)); })(),
                    // Revoking is by the whole string that was made: it says nothing, and repeats quietly.
                    String(URL.revokeObjectURL(url)), String(URL.revokeObjectURL(url)), String(URL.revokeObjectURL(under + 'never')),
                    URL.revokeObjectURL.name, URL.revokeObjectURL.length,
                    Object.getOwnPropertyNames(URL).sort().join(),
                ]);
            })()"#
        ),
        r#"[true,true,true,"http://example.test","blob:","",true,"","",true,true,"TypeError: Failed to execute 'createObjectURL' on 'URL': 1 argument required, but only 0 present.","TypeError: Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.","TypeError: Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.","TypeError: Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.","TypeError: Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.","TypeError: Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.","TypeError: Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.","TypeError: Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.","TypeError: Failed to execute 'createObjectURL' on 'URL': Overload resolution failed.","createObjectURL",1,"string",true,true,true,true,true,"undefined","undefined","undefined","revokeObjectURL",1,"canParse,createObjectURL,length,name,parse,prototype,revokeObjectURL"]"#
    );
}

#[test]
fn a_url_is_refused_as_a_browser_refuses_it() {
    let mut page = Page::new("");
    for (source, expected) in [
        (
            "new URL()",
            "TypeError: Failed to construct 'URL': 1 argument required, but only 0 present.",
        ),
        (
            "new URL('/x')",
            "TypeError: Failed to construct 'URL': Invalid URL",
        ),
        (
            "new URL('https://a.test', 'nope')",
            "TypeError: Failed to construct 'URL': Invalid URL",
        ),
        // `null` is the string "null", as `USVString` says of it; `undefined` is no base at all.
        (
            "new URL('/x', null)",
            "TypeError: Failed to construct 'URL': Invalid URL",
        ),
        (
            "new URL(42)",
            "TypeError: Failed to construct 'URL': Invalid URL",
        ),
        (
            "new URL(Symbol('s'))",
            "TypeError: Cannot convert a Symbol value to a string",
        ),
        (
            "URL('https://a.test/')",
            "TypeError: Failed to construct 'URL': Please use the 'new' operator, this DOM object constructor cannot be called as a function.",
        ),
        ("new Node()", "TypeError: Illegal constructor"),
        ("new Element()", "TypeError: Illegal constructor"),
        (
            "Node()",
            "TypeError: Failed to construct 'Node': Please use the 'new' operator, this DOM object constructor cannot be called as a function.",
        ),
        ("URL.prototype.href", "TypeError: Illegal invocation"),
        (
            "URL.prototype.toString.call({})",
            "TypeError: Illegal invocation",
        ),
        (
            "Object.getOwnPropertyDescriptor(URL.prototype, 'href').get.call(document.createTextNode('x'))",
            "TypeError: Illegal invocation",
        ),
        (
            "(() => { const url = new URL('https://a.test/'); url.href = '/relative'; })()",
            "TypeError: Failed to set the 'href' property on 'URL': Invalid URL",
        ),
        (
            "(() => { const url = new URL('https://a.test/'); url.href = Symbol('s'); })()",
            "TypeError: Cannot convert a Symbol value to a string",
        ),
        (
            "URL.parse(Symbol('s'))",
            "TypeError: Cannot convert a Symbol value to a string",
        ),
    ] {
        assert_eq!(page.throws(source), expected, "{source}");
    }
}

// ---- `Node` ----

#[test]
fn the_tree_of_a_node_is_read_and_changed_as_the_dom_says() {
    let mut page = Page::new(
        "<!DOCTYPE html><html><head></head><body><p id='p'>a<!-- c -->b</p></body></html>",
    );
    assert_eq!(
        page.json(
            r#"(() => {
                const body = document.body, p = document.getElementById('p'), text = p.firstChild;
                const out = [];
                out.push([text.nodeType, text.nodeName, text.nodeValue, text.nodeValue = null, text.nodeValue, p.nodeName, document.doctype.nodeName, document.nodeType, text.baseURI, p.isConnected]);
                out.push([p.parentNode === body, p.parentElement === body, p.firstChild === text, p.lastChild.data, text.nextSibling.data, p.childNodes.length, p.childNodes instanceof NodeList, p.childNodes === p.childNodes, text.ownerDocument === document, p.getRootNode() === document]);
                out.push([p.hasChildNodes(), p.contains(text), p.contains(null), p.contains(document.body), p.isSameNode(p), p.isSameNode(null), p.isEqualNode(p.cloneNode(true)), p.isEqualNode(null)]);
                out.push(p.compareDocumentPosition(text), text.compareDocumentPosition(p), Node.DOCUMENT_POSITION_CONTAINED_BY, Node.prototype.compareDocumentPosition.length);
                const clone = p.cloneNode();
                out.push([clone.childNodes.length, clone.id, clone.ownerDocument === document, clone.isConnected, clone.nodeName]);
                out.push([p.textContent, p.cloneNode(true).textContent]);
                out.push([typeof p.lookupPrefix(null), typeof p.lookupNamespaceURI(null), p.isDefaultNamespace(null), document.createElement('div').isDefaultNamespace('http://www.w3.org/1999/xhtml'), document.createElementNS('http://www.w3.org/2000/svg', 'svg').isDefaultNamespace('http://www.w3.org/2000/svg')]);
                // Changing the tree answers with the nodes a browser answers with.
                const moved = body.appendChild(text), made = document.createTextNode('x');
                out.push([moved === text, text.parentNode === body, p.firstChild.data]);
                out.push([p.insertBefore(made, p.firstChild) === made, p.replaceChild(text, made) === made, p.removeChild(text) === text, text.parentNode]);
                p.normalize();
                out.push([p.textContent, p.childNodes.length]);
                return JSON.stringify(out);
            })()"#
        ),
r##"[[3,"#text","a",null,"","P","html",9,"http://example.test/page",true],[true,true,true,"b"," c ",3,true,true,true,true],[true,true,false,false,true,false,true,false],20,10,16,1,[0,"p",true,false,"P"],["b","b"],["object","object",false,true,true],[true,true," c "],[true,true,true,null],["b",2]]"##
    );
}

#[test]
fn a_node_call_is_refused_as_a_browser_refuses_it() {
    let mut page = Page::new("<html><body><p></p></body></html>");
    for (source, expected) in [
        (
            "document.body.appendChild()",
            "TypeError: Failed to execute 'appendChild' on 'Node': 1 argument required, but only 0 present.",
        ),
        (
            "document.body.appendChild('text')",
            "TypeError: Failed to execute 'appendChild' on 'Node': parameter 1 is not of type 'Node'.",
        ),
        (
            "document.body.appendChild(null)",
            "TypeError: Failed to execute 'appendChild' on 'Node': parameter 1 is not of type 'Node'.",
        ),
        (
            "document.body.insertBefore(document.createElement('br'))",
            "TypeError: Failed to execute 'insertBefore' on 'Node': 2 arguments required, but only 1 present.",
        ),
        (
            "document.body.removeChild(document.documentElement)",
            "NotFoundError: the node is not a child of this one",
        ),
        (
            "document.body.appendChild(document.documentElement)",
            "HierarchyRequestError: the node cannot go there",
        ),
        // A nullable argument is not an optional one.
        (
            "document.body.contains()",
            "TypeError: Failed to execute 'contains' on 'Node': 1 argument required, but only 0 present.",
        ),
        (
            "document.body.contains('x')",
            "TypeError: Failed to execute 'contains' on 'Node': parameter 1 is not of type 'Node'.",
        ),
        (
            "document.body.compareDocumentPosition({})",
            "TypeError: Failed to execute 'compareDocumentPosition' on 'Node': parameter 1 is not of type 'Node'.",
        ),
    ] {
        assert_eq!(page.throws(source), expected, "{source}");
    }
}

// ---- `Document` ----

#[test]
fn a_document_says_what_it_is_and_what_it_holds() {
    let mut page = Page::new(
        "<!DOCTYPE html><html><head><title>Old</title></head><body><form name='f'></form><img><p id='p' name='n'>text</p></body></html>",
    );
    assert_eq!(
        page.json(
            r#"(() => {
                const out = [];
                out.push([document instanceof Document, document instanceof HTMLDocument, document instanceof Node, Object.prototype.toString.call(document), Object.getPrototypeOf(Document.prototype) === Node.prototype]);
                // Parsed, but not loaded by the loader: still `loading`.
                out.push([document.nodeType, document.URL, document.documentURI, document.origin, document.contentType, document.characterSet, document.charset, document.inputEncoding, document.compatMode, document.readyState, document.visibilityState, document.hidden, document.domain, document.referrer, document.cookie, document.defaultView === window]);
                out.push([document.doctype.name, document.documentElement.tagName, document.head.tagName, document.body.tagName, document.title, document.activeElement === document.body, document.scrollingElement === document.documentElement, document.fullscreenElement, document.currentScript]);
                // The document's collections are its own objects, each time.
                out.push([document.children instanceof HTMLCollection, document.children.length, document.forms.length, document.images.length, document.embeds.length, document.plugins.length, document.scripts.length, document.anchors.length, document.links.length]);
                out.push([document.forms === document.forms, document.getElementsByTagName('form') !== document.getElementsByTagName('form'), document.getElementsByName('n') instanceof NodeList, document.getElementsByName('n')[0] === document.getElementById('p'), document.querySelectorAll('p') instanceof NodeList]);
                out.push([document.styleSheets instanceof StyleSheetList, document.styleSheets === document.styleSheets, document.styleSheets.length, document.styleSheets.item(0), StyleSheetList.prototype.forEach === Array.prototype.forEach]);
                document.title = 'New';
                out.push(document.title, document.querySelector('title').textContent);
                document.title = null;
                out.push(document.title);
                out.push([document.createElement('div') instanceof HTMLElement, document.createElementNS('http://www.w3.org/2000/svg', 'svg').localName, document.createDocumentFragment() instanceof DocumentFragment, document.createTextNode('t').data, document.createComment('c').data]);
                out.push([document.createEvent('Event') instanceof Event, document.createEvent('MouseEvents') instanceof MouseEvent, document.createEvent('customevent') instanceof CustomEvent]);
                out.push([document.hasFocus(), document.elementFromPoint(1, 2), document.elementsFromPoint(1, 2), document.execCommand('bold'), document.queryCommandSupported('bold')]);
                out.push([typeof document.location, typeof document.implementation, typeof document.getElementById, Document.prototype.getElementsByTagName.length, Document.prototype.createElement.length, Document.prototype.importNode.length, Document.prototype.execCommand.length]);
                // The `on*` attributes are accessors on the prototype, and work.
                const onclick = Object.getOwnPropertyDescriptor(Document.prototype, 'onclick');
                out.push([typeof onclick.get, onclick.get.name, onclick.set.name, document.onclick === null, document.body.onclick === undefined]);
                let fired = 0;
                document.onclick = function (e) { fired += this === document ? e.type === 'click' : 0; };
                document.dispatchEvent(new Event('click'));
                document.onclick = null;
                document.dispatchEvent(new Event('click'));
                out.push(fired, document.onclick);
                return JSON.stringify(out);
            })()"#
        ),
        r##"[[true,true,true,"[object HTMLDocument]",true],[9,"http://example.test/page","http://example.test/page","http://example.test","text/html","UTF-8","UTF-8","UTF-8","CSS1Compat","loading","visible",false,"example.test","","",true],["html","HTML","HEAD","BODY","Old",true,true,null,null],[true,1,1,1,0,0,0,0,0],[true,true,true,true,true],[true,true,0,null,true],"New","New","null",[true,"svg",true,"t","c"],[true,true,true],[true,null,[],false,false],["object","object","function",1,1,1,1],["function","get onclick","set onclick",true,false],1,null]"##
    );
}

#[test]
fn a_document_call_is_refused_as_a_browser_refuses_it() {
    let mut page = Page::new("<html><head></head><body></body></html>");
    for (source, expected) in [
        (
            "document.getElementById()",
            "TypeError: Failed to execute 'getElementById' on 'Document': 1 argument required, but only 0 present.",
        ),
        (
            "document.querySelector('[')",
            "SyntaxError: invalid selector `[`: unbalanced brackets or quotes",
        ),
        (
            "document.body = document.createElement('div')",
            "HierarchyRequestError: body must be a body or frameset element",
        ),
        (
            "document.body = null",
            "HierarchyRequestError: body must be a body or frameset element",
        ),
        (
            "document.body = 'body'",
            "TypeError: Failed to set the 'body' property on 'Document': The provided value is not of type 'HTMLElement'.",
        ),
        (
            "document.createElement('di v')",
            "InvalidCharacterError: not a valid tag name",
        ),
        (
            "document.createEvent('nope')",
            "NotSupportedError: Failed to execute 'createEvent' on 'Document': The provided event type ('nope') does not exist.",
        ),
        ("Document.prototype.title", "TypeError: Illegal invocation"),
        (
            "Document.prototype.getElementById.call(document.body, 'x')",
            "TypeError: Illegal invocation",
        ),
        ("new Document()", "TypeError: Illegal constructor"),
    ] {
        assert_eq!(page.throws(source), expected, "{source}");
    }
}

#[test]
fn an_element_holds_its_attributes_as_objects() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const p = document.createElement('p');
                p.setAttribute('title', 'T');
                p.id = 'x';
                const a = p.attributes;
                const out = [];
                out.push([a === p.attributes, a.length, Object.prototype.toString.call(a), a instanceof NamedNodeMap, [...a].length, Array.from(a).map(x => x.name).join()]);
                const first = a[0];
                out.push([first.name, first.value, first.specified, first.ownerElement === p, Object.prototype.toString.call(first), first instanceof Attr, first instanceof Node, first.localName, first.prefix, first.namespaceURI]);
                out.push([a.item(0) === first, a.getNamedItem('title') === first, a.getNamedItem('nope'), a.getNamedItemNS(null, 'title').value, a.getNamedItemNS('', 'id').value, a.item(9)]);
                const made = document.createAttribute('data-x');
                out.push([made.name, made.value, made.ownerElement, made.namespaceURI, made.prefix, made.localName, Object.prototype.toString.call(made)]);
                made.value = '1';
                out.push([p.setAttributeNode(made), p.getAttribute('data-x'), made.ownerElement === p, p.attributes.getNamedItem('data-x') === made, made.value]);
                const title = p.getAttributeNode('title');
                out.push([title === p.getAttributeNode('title'), title === first, a.item(1).name]);
                title.value = 'U';
                out.push([p.getAttribute('title'), p.attributes[0].value]);
                p.setAttribute('title', 'V');
                out.push(title.value);
                const q = document.createElement('div');
                out.push(caught(() => q.setAttributeNode(title)));
                out.push(q.hasAttribute('title'));
                const second = document.createAttribute('title');
                second.value = 'W';
                out.push([p.setAttributeNode(second) === title, p.getAttribute('title'), second.ownerElement === p, title.ownerElement, title.value, p.attributes.getNamedItem('title') === second]);
                out.push([p.removeAttributeNode(second) === second, p.hasAttribute('title'), second.ownerElement, second.value]);
                out.push(caught(() => p.removeAttributeNode(second)));
                out.push(caught(() => a.removeNamedItem('title')));
                out.push(a.removeNamedItem('id').name, p.getAttributeNames().join(), a.length);
                out.push([p.toggleAttribute('hidden'), p.hasAttribute('hidden'), p.toggleAttribute('hidden', true), p.toggleAttribute('hidden', false), p.hasAttribute('hidden'), p.hasAttributes()]);
                p.setAttributeNS('http://www.w3.org/2000/xmlns/', 'xmlns:x', 'urn:x');
                const ns = p.getAttributeNodeNS('http://www.w3.org/2000/xmlns/', 'x');
                out.push([ns.name, ns.prefix, ns.localName, ns.value, ns.namespaceURI, p.getAttributeNames().join()]);
                out.push([p.hasAttributeNS('http://www.w3.org/2000/xmlns/', 'x'), p.getAttributeNS('', 'x'), p.removeAttributeNS('http://www.w3.org/2000/xmlns/', 'x'), p.hasAttributeNS('http://www.w3.org/2000/xmlns/', 'x'), ns.ownerElement, ns.value]);
                for (const bad of ['a b', 'a=b', '', 'a>b', 'a/b']) { out.push(caught(() => p.setAttribute(bad, 'x')).split(': ')[0]); }
                out.push(p.setAttribute('FOO:Bar', 'x'), p.getAttribute('foo:Bar'), p.attributes.getNamedItem('foo:bar').name);
                for (const [ns, n] of [[null, 'x:y'], ['http://www.w3.org/1999/xhtml', 'xml:lang'], [null, 'xmlns'], ['urn:x', 'xmlns'], ['http://www.w3.org/2000/xmlns/', 'foo'], [null, 'a b'], [null, 'x:']]) { out.push(caught(() => p.setAttributeNS(ns, n, 'x')).split(': ')[0]); }
                out.push(caught(() => document.createAttributeNS(null, 'a:b')).split(': ')[0]);
                out.push(p.setAttributeNS('http://www.w3.org/XML/1998/namespace', 'xml:lang', 'en'), p.getAttributeNS('http://www.w3.org/XML/1998/namespace', 'lang'), p.attributes.getNamedItemNS('http://www.w3.org/XML/1998/namespace', 'lang').name);
                return JSON.stringify(out);
                function caught(f) { try { f(); return 'nothing was thrown'; } catch (e) { return e.name + ': ' + e.message; } }
            })()"#
        ),
        concat!(
            r#"[[true,2,"[object NamedNodeMap]",true,2,"title,id"],["title","T",true,true,"[object "#,
            r#"Attr]",true,true,"title",null,null],[true,true,null,"T","x"#,
            r#"",null],["data-x","",null,null,null,"data-x","[object Attr]"],[null,"1",true,true,"1"#,
            r#""],[true,true,"id"],["U","U"],"V","InUseAttributeError: The attribute is in use.",fa"#,
            r#"lse,[true,"W",true,null,"V",true],[true,false,null,"W"],"NotFoundError: Failed to ex"#,
            r#"ecute 'removeAttributeNode' on 'Element': The node provided is not an attribute of t"#,
            r#"his element.","NotFoundError: Failed to execute 'removeNamedItem' on 'NamedNodeMap':"#,
            r#" No item with name 'title' was found.","id","data-x",1,[true,true,true,false,false,t"#,
            r#"rue],["xmlns:x","xmlns","x","urn:x","http://www.w3.org/2000/xmlns/","data-x,xmlns:x""#,
            r#"],[true,null,null,false,null,"urn:x"],"InvalidCharacterError","InvalidCharacterEr"#,
            r#"ror","InvalidCharacterError","InvalidCharacterError","InvalidCharacterError",null,"x"#,
            r#"","foo:bar","NamespaceError","NamespaceError","NamespaceError","NamespaceError","Nam"#,
            r#"espaceError","InvalidCharacterError","InvalidCharacterError","NamespaceError",null,""#,
            r#"en","xml:lang"]"#
        )
    );
}

#[test]
fn the_mixins_reach_every_node_that_includes_them() {
    let mut page = Page::new("<!DOCTYPE html><html><body><p id='a'>x</p><!--c--></body></html>");
    assert_eq!(
        page.json(
            r#"(() => {
                const body = document.body, p = document.getElementById('a'), text = p.firstChild, comment = body.lastChild, doctype = document.firstChild;
                const out = [];
                out.push([p.children instanceof HTMLCollection, p.children.length, p.childElementCount, p.firstElementChild, p.lastElementChild]);
                out.push([body.firstElementChild === p, body.lastElementChild === p, body.childElementCount, p.nextElementSibling, p.previousElementSibling]);
                out.push([comment.previousElementSibling === p, comment.nextElementSibling, text.previousElementSibling, text.nextElementSibling]);
                text.before('1');
                out.push([p.childNodes.length, p.firstChild.data, typeof text.before, typeof text.after, typeof text.replaceWith, typeof text.remove]);
                text.after(document.createElement('b'));
                out.push(p.lastChild.tagName);
                text.replaceWith('2');
                out.push(p.innerHTML);
                comment.remove();
                out.push(body.innerHTML);
                out.push([typeof doctype.before, typeof document.createDocumentFragment().before, typeof document.createDocumentFragment().append, typeof document.createDocumentFragment().getElementById]);
                const fragment = document.createDocumentFragment();
                fragment.append(p, 'tail');
                out.push([fragment.children.length, fragment.querySelector('#a') === p, fragment.getElementById('a') === p, fragment.firstElementChild === p, fragment.lastElementChild === p, body.innerHTML]);
                fragment.replaceChildren('only');
                out.push([fragment.childElementCount, fragment.textContent]);
                p.append('a', document.createTextNode('b'), 'c');
                out.push(p.textContent);
                p.prepend('<i>', 0);
                out.push(p.textContent);
                p.replaceChildren();
                out.push(p.innerHTML, p.childNodes.length);
                const b = document.createElement('div');
                body.append(b);
                b.before('x', 'y');
                b.after(document.createElement('i'));
                out.push(body.innerHTML);
                b.replaceWith('z');
                out.push(body.innerHTML);
                return JSON.stringify(out);
            })()"#
        ),
        concat!(
            r#"[[true,0,0,null,null],[true,true,1,null,null],[true,null,null,null],[2,"1","function"#,
            r#"","function","function","function"],"B","12<b></b>","<p id=\"a\">12<b></b></p>",["fu"#,
            r#"nction","undefined","function","function"],[1,true,true,true,true,""],[0,"only"],"12"#,
            r#"abc","<i>012abc","",0,"xy<div></div><i></i>","xyz<i></i>"]"#
        )
    );
}

#[test]
fn a_node_that_moves_next_to_itself_is_not_lost() {
    let mut page = Page::new("<html><body></body></html>");
    assert_eq!(
        page.json(
            r#"(() => {
                const run = move => {
                    const d = document.createElement('div');
                    d.innerHTML = '<a></a><b></b><i></i>';
                    move(d, ...d.children);
                    return [...d.childNodes].map(n => n.localName || n.data).join('');
                };
                return JSON.stringify([
                    run((d, a) => d.prepend(a)),
                    run((d, a, b) => d.prepend(b, a)),
                    run((d, a, b, i) => d.prepend(i, 'x', a)),
                    run((d, a, b) => b.before(b)),
                    run((d, a, b) => b.before('x', b, a)),
                    run((d, a, b) => a.after(b)),
                    run((d, a, b, i) => a.after(i, b)),
                    run((d, a) => a.after(a)),
                    run((d, a) => a.replaceWith(a)),
                    run((d, a, b) => a.replaceWith(b)),
                    run((d, a, b) => a.replaceWith(b, 'x', a)),
                    run((d, a, b) => d.replaceChild(b, a)),
                    run((d, a) => d.replaceChild(a, a)),
                    run((d, a) => d.insertBefore(a, a)),
                    run((d, a) => d.insertAdjacentElement('afterbegin', a)),
                    run((d, a, b) => a.insertAdjacentElement('afterend', b)),
                ]);
            })()"#
        ),
        concat!(
            r#"["abi","bai","ixab","abi","xbai","abi","aib","abi","abi","bi","bxai","#,
            r#""bi","abi","abi","abi","abi"]"#
        )
    );
}

#[test]
fn the_body_set_to_itself_stays() {
    let mut page = Page::new("<html><head></head><body><p>x</p></body></html>");
    assert_eq!(
        page.json("document.body = document.body; document.documentElement.outerHTML"),
        "<html><head></head><body><p>x</p></body></html>"
    );
}

#[test]
fn markup_is_read_and_written_as_a_whole() {
    let mut page = Page::new("<html><body><div id='d'><span>a</span>t</div></body></html>");
    assert_eq!(
        page.json(
            r#"(() => {
                const d = document.getElementById('d');
                const out = [];
                out.push(d.innerHTML, d.outerHTML);
                d.innerHTML = '<b>x</b>y<script>window.ran = true</script>';
                out.push(d.innerHTML, window.ran);
                d.insertAdjacentHTML('beforebegin', '<i>1</i>');
                d.insertAdjacentHTML('afterbegin', '<u>2</u>');
                d.insertAdjacentHTML('beforeend', '3');
                d.insertAdjacentHTML('afterend', '4');
                out.push(document.body.innerHTML);
                out.push(caught(() => d.insertAdjacentHTML('sideways', 'x')));
                const e = document.createElement('em');
                out.push(d.insertAdjacentElement('afterend', e) === e);
                out.push(caught(() => d.insertAdjacentElement('beforebegin', null)));
                out.push(document.body.innerHTML);
                d.insertAdjacentText('afterbegin', 't:');
                out.push(d.outerHTML);
                d.outerHTML = '<p>replaced</p>';
                out.push(document.body.innerHTML, document.getElementById('d'));
                const alone = document.createElement('q');
                alone.outerHTML = '<r></r>';
                out.push(alone.tagName);
                const d2 = document.querySelector('p');
                out.push([d2.scrollTop, d2.scrollLeft, d2.scrollWidth, d2.scrollHeight, d2.clientTop, d2.clientWidth, d2.clientHeight]);
                out.push([d2.scroll(), d2.scroll(0, 10), d2.scrollTo({top: 5}), d2.scrollBy(1, 2), d2.scrollIntoView(), d2.scrollIntoView(true)]);
                d2.scrollTop = 50;
                d2.scrollLeft = 5;
                out.push(d2.scrollTop);
                const r = d2.getBoundingClientRect();
                out.push([r.x, r.y, r.width, r.height, r.top, r.right, r.bottom, r.left, Object.prototype.toString.call(r), r instanceof DOMRect]);
                const rects = d2.getClientRects();
                out.push([rects.length, rects[0], rects.item(0), Object.prototype.toString.call(rects), [...rects].length]);
                const made = new DOMRect(1, 2, 3, 4);
                out.push([made.x, made.y, made.width, made.height, made.top, made.right, made.bottom, made.left, JSON.stringify(made.toJSON()), made instanceof DOMRect]);
                made.width = -10;
                out.push([made.left, made.right, made.top, made.bottom]);
                out.push(caught(() => DOMRect()), caught(() => new DOMRect('a')), caught(() => Element.prototype.scrollTop));
                return JSON.stringify(out);
                function caught(f) { try { f(); return 'nothing was thrown'; } catch (e) { return e.name + ': ' + e.message; } }
            })()"#
        ),
        concat!(
            r#"["<span>a</span>t","<div id=\"d\"><span>a</span>t</div>","<b>x</b>y<script>window.ra"#,
            r#"n = true</script>",null,"<i>1</i><div id=\"d\"><u>2</u><b>x</b>y<script>window.ran ="#,
            r#" true</script>3</div>4","SyntaxError: Failed to execute 'insertAdjacentHTML' on 'Ele"#,
            r#"ment': The value provided ('sideways') is not one of 'beforebegin', 'afterbegin', 'b"#,
            r#"eforeend', or 'afterend'.",true,"TypeError: Failed to execute 'insertAdjacentElement"#,
            r#"' on 'Element': parameter 2 is not of type 'Element'.","<i>1</i><div id=\"d\"><u>2</"#,
            r#"u><b>x</b>y<script>window.ran = true</script>3</div><em></em>4","<div id=\"d\">t:<u>"#,
            r#"2</u><b>x</b>y<script>window.ran = true</script>3</div>","<i>1</i><p>replaced</p><em"#,
            r#"></em>4",null,"Q",[0,0,0,0,0,0,0],[null,null,null,null,null,null],0,[0,0,0,0,0,0,0,0"#,
            r#","[object DOMRect]",true],[0,null,null,"[object DOMRectList]",0],[1,2,3,4,2,4,6,1,"{"#,
            r#"\"x\":1,\"y\":2,\"width\":3,\"height\":4,\"top\":2,\"right\":4,\"bottom\":6,\"left\""#,
            r#":1}",true],[-9,1,2,6],"TypeError: Failed to construct 'DOMRect': Please use the 'new"#,
            r#"' operator, this DOM object constructor cannot be called as a function.","nothing wa"#,
            r#"s thrown","TypeError: Illegal invocation"]"#
        )
    );
}

#[test]
fn the_dom_throws_its_own_exceptions() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const out = [];
                try { document.createElement('p').setAttribute('a b', 'x'); } catch (e) {
                    out.push([e.name, e.message, e.code, Object.prototype.toString.call(e), e instanceof DOMException, e instanceof Error, e instanceof RangeError, Object.getPrototypeOf(DOMException.prototype) === Error.prototype, Object.keys(e).length, String(e), typeof e.stack]);
                }
                const made = new DOMException('why', 'NotSupportedError');
                out.push([made.name, made.message, made.code, new DOMException().name, new DOMException('m').message, new DOMException('m', 'Nope').code]);
                out.push([DOMException.NOT_SUPPORTED_ERR, DOMException.prototype.NOT_SUPPORTED_ERR, DOMException.INUSE_ATTRIBUTE_ERR]);
                out.push([Object.getOwnPropertyDescriptor(made, 'name').writable, Object.getOwnPropertyDescriptor(made, 'message').enumerable]);
                try { DOMException(); } catch (e) { out.push(e.name + ': ' + e.message); }
                try { document.createTextNode('abc').splitText(9); } catch (e) { out.push([e.name, e.code, e instanceof DOMException]); }
                return JSON.stringify(out);
            })()"#
        ),
        concat!(
            "[",
            r#"["InvalidCharacterError","Failed to execute 'setAttribute' on 'Element': 'a b' is not a valid attribute name.",5,"[object DOMException]",true,true,false,true,0,"InvalidCharacterError: Failed to execute 'setAttribute' on 'Element': 'a b' is not a valid attribute name.","string"],"#,
            r#"["NotSupportedError","why",9,"Error","m",0],"#,
            r#"[9,9,10],"#,
            r#"[true,false],"#,
            r#""TypeError: Failed to construct 'DOMException': Please use the 'new' operator, this DOM object constructor cannot be called as a function.","#,
            r#"["IndexSizeError",1,true]"#,
            "]"
        )
    );
}

#[test]
fn a_class_list_is_a_token_list() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const p = document.createElement('p');
                p.className = 'a b';
                const list = p.classList;
                const out = [];
                out.push([list.length, list.value, list.item(0), list.item(2), list.contains('b'), list.contains('B')]);
                out.push([list.add('c', 'a'), list.add('d'), p.getAttribute('class')]);
                out.push([list.remove('a', 'zz'), p.getAttribute('class')]);
                out.push([list.toggle('b'), p.getAttribute('class'), list.toggle('b'), list.toggle('b', true), list.toggle('b', false), p.getAttribute('class')]);
                out.push([list.replace('c', 'C'), list.replace('zz', 'y'), p.getAttribute('class')]);
                out.push([list.toString(), String(list), `${list}`]);
                list.value = 'x  y ';
                out.push([p.getAttribute('class'), list.length, [...list].join(), Array.from(list).join(), list[0], list[1], list[5], Object.keys(list).join()]);
                out.push([typeof list.forEach, list.forEach === Array.prototype.forEach, DOMTokenList.prototype[Symbol.iterator] === Array.prototype[Symbol.iterator], list instanceof DOMTokenList, Object.prototype.toString.call(list)]);
                const seen = [];
                list.forEach(function (token, index, all) { seen.push([token, index, all === list]); });
                out.push(seen);
                out.push([list.entries === Array.prototype.entries, list.keys === Array.prototype.keys, list.values === Array.prototype.values]);
                for (const call of [() => list.contains(''), () => list.add('a b'), () => list.toggle(''), () => list.remove('x y'), () => list.replace('x', ''), () => list.toggle(), () => list.item()]) { out.push(caught(call)); }
                out.push(caught(() => Element.prototype.classList), caught(() => Object.getOwnPropertyDescriptor(Element.prototype, 'classList').get.call({})));
                out.push([Object.getOwnPropertyDescriptor(DOMTokenList.prototype, 'length').get.name, Object.getOwnPropertyDescriptor(DOMTokenList.prototype, 'value').set.name, DOMTokenList.prototype.add.length, DOMTokenList.prototype.toggle.length]);
                return JSON.stringify(out);
                function caught(f) { try { const v = f(); return 'nothing was thrown: ' + v; } catch (e) { return e.name + ': ' + e.message; } }
            })()"#
        ),
        concat!(
            "[",
            r#"[2,"a b","a",null,true,false],"#,
            r#"[null,null,"a b c d"],"#,
            r#"[null,"b c d"],"#,
            r#"[false,"c d",true,true,false,"c d"],"#,
            r#"[true,false,"C d"],"#,
            r#"["C d","C d","C d"],"#,
            r#"["x y",2,"x,y","x,y","x","y",null,"0,1"],"#,
            r#"["function",true,true,true,"[object DOMTokenList]"],"#,
            r#"[["x",0,true],["y",1,true]],"#,
            r#"[true,true,true],"#,
            r#""nothing was thrown: false","InvalidCharacterError: The token provided must not contain any space characters.","SyntaxError: The token provided must not be empty.","InvalidCharacterError: The token provided must not contain any space characters.","SyntaxError: The token provided must not be empty.","TypeError: Failed to execute 'toggle' on 'DOMTokenList': 1 argument required, but only 0 present.","TypeError: Failed to execute 'item' on 'DOMTokenList': 1 argument required, but only 0 present.","#,
            r#""TypeError: Illegal invocation","TypeError: Illegal invocation","#,
            r#"["get length","set value",0,1]"#,
            "]"
        )
    );
}

#[test]
fn a_style_holds_the_declarations() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const p = document.createElement('p');
                p.setAttribute('style', 'color: red; margin-top: 1px !important');
                const s = p.style;
                const out = [];
                out.push([Object.prototype.toString.call(s), s instanceof CSSStyleDeclaration, s === p.style, s.length, s.item(0), s.item(1), s.item(5), s[0], s[1], s[5], s.getPropertyValue('color'), s.getPropertyValue('margin-top'), s.getPropertyValue('MARGIN-TOP'), s.getPropertyPriority('margin-top'), s.getPropertyPriority('color'), s.getPropertyValue('nope')]);
                out.push([s.setProperty('color', 'green'), s.getPropertyValue('color'), s.setProperty('margin-left', '2px', 'important'), s.removeProperty('margin-top'), s.removeProperty('margin-top'), p.getAttribute('style')]);
                out.push([caught(() => s.setProperty('width', '1px', 'URGENT')), caught(() => s.setProperty(null, 'x')), s.length]);
                s.backgroundColor = 'blue';
                s.setProperty('border', '');
                out.push([s.backgroundColor, s['background-color'], s.color, p.getAttribute('style'), Object.keys(s).join()]);
                out.push([delete s.marginLeft, delete s.nope, p.getAttribute('style'), s.length]);
                out.push(caught(() => CSSStyleDeclaration.prototype.getPropertyValue.call({}, 'color')));
                out.push([s.item.length, s.setProperty.length, Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'style').get.name]);
                s.cssText = 'top: 1px';
                out.push([p.getAttribute('style'), s.length, s.top, s.cssText, Object.keys(s).join()]);
                return JSON.stringify(out);
                function caught(f) { try { const v = f(); return 'nothing was thrown: ' + v; } catch (e) { return e.name + ': ' + e.message; } }
            })()"#
        ),
        concat!(
            r#"[["[object CSSStyleDeclaration]",true,true,2,"color","margin-top","","colo"#,
            r#"r","margin-top","","red","1px","1px","important","",""],[null,"green",null"#,
            r#","1px","","color: green; margin-left: 2px !important;"],["nothing was thro"#,
            r#"wn: undefined","nothing was thrown: undefined",2],["blue","blue","green",""#,
            r#"color: green; margin-left: 2px !important; background-color: blue;","color"#,
            r#",marginLeft,backgroundColor"],[true,true,"color: green; background-color: "#,
            r#"blue;",2],"TypeError: Illegal invocation",[1,2,"get style"],["top: 1px",1,"#,
            r#""1px","top: 1px;","top"]]"#,
        )
    );
}

#[test]
fn a_dataset_is_the_data_attributes() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const p = document.createElement('p');
                const d = p.dataset;
                d.fooBar = '1';
                d.x = 2;
                const out = [];
                out.push([Object.prototype.toString.call(d), d instanceof DOMStringMap, d === p.dataset, p.getAttribute('data-foo-bar'), p.getAttribute('data-x'), d.fooBar, d.nope, d.foo_bar, Object.keys(d).join()]);
                p.setAttribute('data-another-one', '3');
                out.push([d.anotherOne, d.constructor === DOMStringMap, Object.keys(d).join()]);
                d.x = null;
                delete d.fooBar;
                d.y = undefined;
                out.push([p.hasAttribute('data-x'), p.hasAttribute('data-foo-bar'), p.hasAttribute('data-y'), d.anotherOne, Object.keys(d).join()]);
                d['bad-'] = 'x';
                d.Caps = 'y';
                out.push([p.hasAttribute('bad-'), p.hasAttribute('Caps'), p.hasAttribute('caps'), d['bad-'], d.Caps, delete d.unknown, caught(() => HTMLElement.prototype.dataset)]);
                return JSON.stringify(out);
                function caught(f) { try { const v = f(); return 'nothing was thrown: ' + v; } catch (e) { return e.name + ': ' + e.message; } }
            })()"#
        ),
        concat!(
            "[",
            r#"["[object DOMStringMap]",true,true,"1","2","1",null,null,"fooBar,x"],"#,
            r#"["3",true,"fooBar,x,anotherOne"],"#,
            r#"[false,false,false,"3","anotherOne"],"#,
            r#"[false,false,false,"x","y",true,"TypeError: Illegal invocation"]"#,
            "]"
        )
    );
}

#[test]
fn replacing_a_class_preserves_an_ordered_set() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(()=>{
 const p=document.createElement('p');p.className='a b a c';
 const l=p.classList; const out=[l.length,l[2]];
 l.replace('a','b');out.push(p.className);
 l.replace('c','b');out.push(p.className);
 for(const t of [' a','a ',' ']){try{l.add(t)}catch(e){out.push(e.name)}}
 return JSON.stringify(out)})()"#
        ),
        r#"[3,"c","b c","b","InvalidCharacterError","InvalidCharacterError","InvalidCharacterError"]"#
    );
}

#[test]
fn editing_style_preserves_embedded_semicolons_case_and_priority() {
    let mut page = Page::new("");
    let result = page.json(r#"(()=>{
 const s=document.createElement('p').style;
 s.cssText="background-image:url('data:image/png;base64,AAAA'); color:red;color:blue; --Brand:MiXeD !important; --Brand:other; content:'a;b'";
 s.margin='0';
 return JSON.stringify([s.backgroundImage,s.color,s.getPropertyValue('--Brand'),s.content,s.length])})()"#);
    assert_eq!(
        result,
        r#"["url('data:image/png;base64,AAAA')","blue","MiXeD","'a;b'",5]"#
    );
}
#[test]
fn an_event_is_made_and_dispatched_as_the_dom_standard_says() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const caught = f => { try { const v = f(); return 'nothing was thrown: ' + v; } catch (e) { return e.name + ': ' + e.message; } };
                const out = [];
                const e = new Event('x');
                out.push([Object.prototype.toString.call(e), e instanceof Event, e instanceof EventTarget, e instanceof Object, Event.prototype[Symbol.toStringTag], Object.getPrototypeOf(Event.prototype) === Object.prototype]);
                out.push([e.type, e.bubbles, e.cancelable, e.composed, e.isTrusted, e.defaultPrevented, e.eventPhase, e.returnValue, e.cancelBubble, e.target, e.currentTarget, typeof e.timeStamp]);
                out.push([new Event(5).type, new Event('y', {bubbles: 1, cancelable: 'yes', composed: true}).bubbles, new Event('y', {composed: true}).composed, new Event('y', null).bubbles, new Event('y', {composed: true}).composedPath().length]);
                out.push([Event.length, CustomEvent.length, UIEvent.length, MouseEvent.length, KeyboardEvent.length, Event.name, Object.getOwnPropertyDescriptor(Event.prototype, 'constructor').value === Event]);
                out.push([Event.NONE, Event.CAPTURING_PHASE, Event.AT_TARGET, Event.BUBBLING_PHASE, MouseEvent.NONE, UIEvent.BUBBLING_PHASE, CustomEvent.prototype.AT_TARGET, KeyboardEvent.prototype.CAPTURING_PHASE, Object.getOwnPropertyDescriptor(MouseEvent.prototype, 'NONE').writable, Object.getOwnPropertyDescriptor(MouseEvent.prototype, 'NONE').enumerable]);
                const type = Object.getOwnPropertyDescriptor(Event.prototype, 'type'), returnValue = Object.getOwnPropertyDescriptor(Event.prototype, 'returnValue');
                out.push([type.get.name, type.get.length, type.set, type.enumerable, type.configurable, returnValue.get.name, returnValue.set.name, returnValue.set.length, Object.getOwnPropertyDescriptor(Event.prototype, 'isTrusted').set === undefined]);
                out.push(Object.getOwnPropertyNames(Event.prototype).join());
                for (const call of [() => Event('x'), () => new Event(), () => new Event('x', 5), () => new Event('x', 'y'), () => Event.prototype.preventDefault.call({}), () => Object.getOwnPropertyDescriptor(Event.prototype, 'isTrusted').get.call({}), () => MouseEvent.prototype.stopPropagation.call(new Event('x')), () => Event.prototype.stopPropagation.call(new UIEvent('u')), () => new CustomEvent('c', false)]) out.push(caught(call));
                const outer = document.createElement('div'), inner = document.createElement('p');
                outer.appendChild(inner); document.body.appendChild(outer);
                const name = t => t === inner ? 'inner' : t === outer ? 'outer' : t === document.body ? 'body' : t === document.documentElement ? 'html' : t === document ? 'document' : t === window ? 'window' : '?';
                const seen = [];
                outer.addEventListener('go', ev => seen.push(['capture', ev.eventPhase, ev.target === inner, ev.currentTarget === outer, ev.composedPath().map(name).join(' ')]), true);
                inner.addEventListener('go', function (ev) { seen.push(['target', this === inner, ev.eventPhase, ev.composedPath().length, ev.composedPath()[0] === inner, name(ev.composedPath().at(-1)), name(ev.composedPath().at(-2))]); ev.stopPropagation(); seen.push([ev.cancelBubble]); ev.cancelBubble = false; seen.push([ev.cancelBubble]); });
                inner.addEventListener('go', ev => seen.push(['second', ev.eventPhase]));
                outer.addEventListener('go', ev => seen.push(['bubble']));
                const ev = new Event('go', {bubbles: true, cancelable: true});
                out.push([inner.dispatchEvent(ev), ev.eventPhase, ev.composedPath().length, ev.target === inner, ev.currentTarget, ev.isTrusted, seen.map(s => s.join(' ')).join(' | ')]);
                const quick = new Event('q'); const order = [];
                inner.addEventListener('q', () => order.push(1)); inner.addEventListener('q', ev => { order.push(2); ev.stopImmediatePropagation(); }); inner.addEventListener('q', () => order.push(3));
                outer.addEventListener('q', () => order.push('outer'));
                inner.dispatchEvent(new Event('q', {bubbles: true})); out.push(order.join());
                const made = document.createEvent('Event');
                const unready = caught(() => inner.dispatchEvent(made));
                made.initEvent('late', true, true);
                out.push([unready, made.type, made.bubbles, made.cancelable, made.isTrusted, inner.dispatchEvent(made), made.target === inner, made instanceof Event]);
                out.push([document.createEvent('MouseEvents') instanceof MouseEvent, document.createEvent('Events') instanceof Event, caught(() => document.createEvent('MousseEvents'))]);
                const again = new Event('x'); let inside = '';
                inner.addEventListener('x', () => { inside = caught(() => inner.dispatchEvent(again)); });
                inner.dispatchEvent(again); out.push(inside);
                out.push([caught(() => inner.dispatchEvent()), caught(() => inner.dispatchEvent({})), inner.dispatchEvent(new UIEvent('u'))]);
                let click = null; inner.addEventListener('click', ev => { click = [ev.isTrusted, ev instanceof MouseEvent, ev.bubbles, ev.cancelable, ev.composed, ev.view === window, ev.target === inner]; });
                inner.click(); out.push(click);
                return JSON.stringify(out);
            })()"#
        ),
                concat!(
            r#"[["[object Event]",true,false,true,"Event",true],["x",false,false,false,fa"#,
            r#"lse,false,0,true,false,null,null,"number"],["5",true,true,false,0],[1,1,1,"#,
            r#"1,1,"Event",true],[0,1,2,3,0,3,2,1,false,true],["get type",0,null,true,t"#,
            r#"rue,"get returnValue","set returnValue",1,true],"composedPath,stopPropagat"#,
            r#"ion,stopImmediatePropagation,preventDefault,initEvent,type,tar"#,
            r#"get,srcElement,currentTarget,eventPhase,bubbles,cancelable,returnValue,def"#,
            r#"aultPrevented,cancelBubble,composed,isTrusted,timeStamp,NONE,CAPTURING_PHA"#,
            r#"SE,AT_TARGET,BUBBLING_PHASE,constructor","TypeError: Failed to construct 'Event': Plea"#,
            r#"se use the 'new' operator, this DOM object constructor cannot be called as"#,
            r#" a function.","TypeError: Failed to construct 'Event': 1 argument required"#,
            r#", but only 0 present.","TypeError: Failed to construct 'Event': The provid"#,
            r#"ed value is not of type 'EventInit'.","TypeError: Failed to construct 'Eve"#,
            r#"nt': The provided value is not of type 'EventInit'.","TypeError: Illegal i"#,
            r#"nvocation","TypeError: Illegal invocation","nothing was thrown: undefined""#,
            r#","nothing was thrown: undefined","TypeError: Failed to construct 'CustomEv"#,
            r#"ent': The provided value is not of type 'CustomEventInit'.",[true,0,0,true"#,
            r#",null,false,"capture 1 true true inner outer body html document window | t"#,
            r#"arget true 2 6 true window document | true | true | second 2"],"1,2",["Inv"#,
            r#"alidStateError: Failed to execute 'dispatchEvent' on 'HTMLElement': The ev"#,
            r#"ent is already being dispatched.","late",true,true,false,true,true,true],["#,
            r#"true,true,"NotSupportedError: Failed to execute 'createEvent' on 'Document"#,
            r#"': The provided event type ('MousseEvents') does not exist."],"InvalidStat"#,
            r#"eError: Failed to execute 'dispatchEvent' on 'HTMLElement': The event is a"#,
            r#"lready being dispatched.",["TypeError: Failed to execute 'dispatchEvent' o"#,
            r#"n 'EventTarget': 1 argument required, but only 0 present.","TypeError: Fai"#,
            r#"led to execute 'dispatchEvent' on 'EventTarget': parameter 1 is not of typ"#,
            r#"e 'Event'.",true],[false,true,true,true,true,true,true]]"#,
        )
    );
}

#[test]
fn a_listener_is_what_the_script_registered() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const caught = f => { try { const v = f(); return 'nothing was thrown: ' + v; } catch (e) { return e.name + ': ' + e.message; } };
                const out = [];
                const el = document.createElement('p'); document.body.appendChild(el);
                let calls = 0;
                const listener = {handleEvent() { calls++; }};
                el.addEventListener('o', listener); el.addEventListener('o', listener); el.addEventListener('o', listener, {capture: false});
                el.dispatchEvent(new Event('o')); out.push(calls);
                listener.handleEvent = function () { calls += 10; };
                el.dispatchEvent(new Event('o')); out.push(calls);
                let both = '';
                const fn = () => { both += 'f'; };
                el.addEventListener('f', fn); el.addEventListener('f', fn, true);
                el.dispatchEvent(new Event('f')); out.push(both);
                el.removeEventListener('f', fn, {capture: false}); el.dispatchEvent(new Event('f')); out.push(both);
                el.removeEventListener('f', fn, true); el.dispatchEvent(new Event('f')); out.push(both);
                el.removeEventListener('o', listener); calls = 0; el.dispatchEvent(new Event('o')); out.push(calls);
                el.addEventListener('h', {});
                out.push(caught(() => el.dispatchEvent(new Event('h'))));
                out.push([caught(() => el.addEventListener('x', 5)), caught(() => el.addEventListener('x', null)), caught(() => el.addEventListener('x')), caught(() => el.removeEventListener('x', 'nope'))]);
                const order = [];
                document.body.addEventListener('c', () => order.push('body-capture'), true);
                document.body.addEventListener('c', () => order.push('body-bubble'));
                el.addEventListener('c', () => order.push('el-1'));
                el.addEventListener('c', () => order.push('el-capture'), true);
                el.addEventListener('c', () => order.push('el-2'));
                el.addEventListener('c', () => order.push('el-once'), {once: true});
                el.dispatchEvent(new Event('c', {bubbles: true})); out.push(order.join(' '));
                order.length = 0; el.dispatchEvent(new Event('c')); out.push(order.join(' '));
                const a = document.createElement('p'), b = document.createElement('p');
                a.addEventListener('p', ev => ev.preventDefault(), {passive: true});
                b.addEventListener('p', ev => ev.preventDefault());
                const pa = new Event('p', {cancelable: true}), pb = new Event('p', {cancelable: true});
                out.push([a.dispatchEvent(pa), pa.defaultPrevented, b.dispatchEvent(pb), pb.defaultPrevented]);
                const controller = new AbortController(); let signalled = 0;
                el.addEventListener('s', () => signalled++, {signal: controller.signal});
                el.dispatchEvent(new Event('s')); controller.abort(); el.dispatchEvent(new Event('s')); out.push(signalled);
                const gone = new AbortController(); gone.abort(); let never = 0;
                el.addEventListener('s', () => never++, {signal: gone.signal}); el.dispatchEvent(new Event('s')); out.push(never);
                const byHandler = new Event('click', {cancelable: true}), byProperty = new Event('click', {cancelable: true});
                const c = document.createElement('p'); c.onclick = () => false; c.dispatchEvent(byHandler);
                const d = document.createElement('p'); d.onclick = function (ev) { ev.returnValue = false; }; d.dispatchEvent(byProperty);
                out.push([byHandler.defaultPrevented, byProperty.defaultPrevented]);
                out.push([caught(() => { c.onclick = 5; }), typeof c.onclick, (c.onclick = null, typeof c.onclick), caught(() => { window.onload = 'x'; }), caught(() => { window.onnope = 5; })]);
                document.body.innerHTML = '<p id="inline" onclick="window.said = event.type + (this.id === \'inline\')">x</p>';
                document.getElementById('inline').dispatchEvent(new Event('click'));
                out.push([window.said, typeof document.body.firstChild.onclick]);
                const bus = new EventTarget(); let heard = 0; bus.addEventListener('t', () => heard++); bus.dispatchEvent(new Event('t'));
                out.push([heard, bus instanceof EventTarget, caught(() => EventTarget.prototype.addEventListener.call({}, 't', () => {}))]);
                return JSON.stringify(out);
            })()"#
        ),
                concat!(
            r#"[1,11,"ff","fff","fff",0,"nothing was thrown: true",["TypeError: Failed to"#,
            r#" execute 'addEventListener' on 'EventTarget': parameter 2 is not of type '"#,
            r#"EventListener'.","nothing was thrown: undefined","TypeError: Failed to exe"#,
            r#"cute 'addEventListener' on 'EventTarget': 2 arguments required, but only 1"#,
            r#" present.","TypeError: Failed to execute 'removeEventListener' on 'EventTa"#,
            r#"rget': parameter 2 is not of type 'EventListener'."],"body-capture el"#,
            r#"-capture el-1 el-2 el-once body-bubble","body-capture el-capture el-1 el-2",[tr"#,
            r#"ue,false,false,true],1,0,[true,true],["TypeError: Failed to set the 'oncli"#,
            r#"ck' property on 'HTMLElement': The provided value is not of type 'Function"#,
            r#"'.","function","object","TypeError: Failed to set the 'onload' property on"#,
            r#" 'Window': The provided value is not of type 'Function'.","nothing was thr"#,
            r#"own: undefined"],["clicktrue","function"],[1,true,"TypeError: Illegal invo"#,
            r#"cation"]]"#,
        )
    );
}

#[test]
fn the_other_events_carry_what_they_were_given() {
    let mut page = Page::new("");
    assert_eq!(
        page.json(
            r#"(() => {
                const caught = f => { try { const v = f(); return 'nothing was thrown: ' + v; } catch (e) { return e.name + ': ' + e.message; } };
                const out = [];
                const custom = new CustomEvent('c', {detail: {a: 1}});
                out.push([Object.prototype.toString.call(custom), custom instanceof CustomEvent, custom instanceof Event, new CustomEvent('c').detail, custom.detail.a, custom.type]);
                out.push([Object.prototype.toString.call(new UIEvent('u')), new UIEvent('u').detail, new UIEvent('u', {detail: 3.7}).detail, new UIEvent('u').view, new UIEvent('u', {view: window}).view === window, new UIEvent('u').which]);
                const mouse = new MouseEvent('m', {bubbles: true, screenX: 1.9, screenY: -2, clientX: 4, clientY: -2.5, button: 1, buttons: 7, ctrlKey: 1, metaKey: true, relatedTarget: document.body});
                out.push([Object.prototype.toString.call(mouse), mouse instanceof MouseEvent, mouse instanceof UIEvent, mouse.x, mouse.y, mouse.screenX, mouse.screenY, mouse.clientX, mouse.clientY, mouse.offsetX, mouse.offsetY, mouse.pageX, mouse.pageY]);
                out.push([mouse.ctrlKey, mouse.shiftKey, mouse.altKey, mouse.metaKey, mouse.button, mouse.buttons, mouse.which, mouse.relatedTarget === document.body, new MouseEvent('m').relatedTarget, new MouseEvent('m', {button: -1}).which, new MouseEvent('m').which]);
                const key = new KeyboardEvent('keydown', {key: 'a', code: 'KeyA', keyCode: 65, location: 2, repeat: true, shiftKey: true, bubbles: true});
                out.push([Object.prototype.toString.call(key), key instanceof KeyboardEvent, key instanceof UIEvent, key.key, key.code, key.keyCode, key.which, key.location, key.repeat, key.shiftKey, key.ctrlKey, key.isComposing, key.bubbles, new KeyboardEvent('k').key]);
                out.push([caught(() => MouseEvent.prototype.ctrlKey), caught(() => Event.prototype.type), Object.getOwnPropertyDescriptor(MouseEvent.prototype, 'clientX').get.name, Object.getOwnPropertyDescriptor(KeyboardEvent.prototype, 'key').get.name, Object.getOwnPropertyDescriptor(UIEvent.prototype, 'view').set, caught(() => new MouseEvent('m', 'nope'))]);
                class Mine extends Event { extra = 1; }
                const mine = new Mine('mine', {bubbles: true});
                let got = null; const el = document.createElement('p'); el.addEventListener('mine', ev => { got = [ev instanceof Mine, ev instanceof Event, ev.type, ev.bubbles, ev.extra, Object.prototype.toString.call(ev)]; });
                out.push([el.dispatchEvent(mine), got.join(), Object.getPrototypeOf(mine) === Mine.prototype]);
                out.push([new MessageEvent('m', {data: 7}).data, new MessageEvent('m', {data: 7}) instanceof Event, new PointerEvent('p', {clientX: 3, ctrlKey: true}).clientX, new PointerEvent('p') instanceof MouseEvent, new WheelEvent('w').deltaX, new ProgressEvent('pe').lengthComputable]);
                const fragment = new DocumentFragment();
                fragment.appendChild(document.createElement('p'));
                out.push([fragment instanceof DocumentFragment, fragment instanceof Node, fragment.childNodes.length, fragment.firstChild.tagName, Object.prototype.toString.call(fragment), new DocumentFragment().children.length, DocumentFragment.length]);
                return JSON.stringify(out);
            })()"#
        ),
                concat!(
            r#"[["[object CustomEvent]",true,true,null,1,"c"],["[object UIEvent]",0,3,nul"#,
            r#"l,true,0],["[object MouseEvent]",true,true,4,-2,1,-2,4,-2,4,-2,4,-2],[true"#,
            r#",false,false,true,1,7,2,true,null,0,1],["[object KeyboardEvent]",true,true"#,
            r#","a","KeyA",65,65,2,true,true,false,false,true,""],["TypeError: Illegal in"#,
            r#"vocation","TypeError: Illegal invocation","get clientX","get key",null,"Ty"#,
            r#"peError: Failed to construct 'MouseEvent': The provided value is not of ty"#,
            r#"pe 'MouseEventInit'."],[true,"true,true,mine,true,1,[object Event]",true],"#,
            r#"[7,true,3,true,0,false],[true,true,1,"P","[object DocumentFragment]",0,0]]"#,
        )
    );
}
