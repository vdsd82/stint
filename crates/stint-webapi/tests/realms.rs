//! Several realms on one isolate: what a page's frames are. Each has a
//! document of its own, and same-origin frames reach one another's nodes
//! from their scripts, each node read and changed in its own document.

use stint_js::{Engine, EngineOptions, JsValue};
use stint_webapi::interop;
use stint_webapi::{Realm, RealmOptions};

/// A window's realm at `url`, showing `html`.
fn frame(engine: &mut Engine, url: &str, html: &str) -> Realm {
    let realm = Realm::create(engine, &RealmOptions::new(url)).expect("a realm");
    realm.with_world(engine, |world| {
        world.feed(html.as_bytes());
        world.finish_parsing();
    });
    realm
}

/// What `source` says in `realm`, which must say a string.
fn says(realm: &Realm, engine: &mut Engine, source: &str) -> String {
    match realm
        .eval(&mut *engine, source, "page.js")
        .unwrap_or_else(|error| panic!("{source} failed: {error:?}"))
    {
        JsValue::String(text) => text,
        other => panic!("{source} gave {other:?}, not a string"),
    }
}

/// Hand the scripts of `to` the node with `id` of `from`'s document, as
/// `name`: what `contentDocument` does for a frame's parent.
fn hand_over(engine: &mut Engine, to: &Realm, from: &Realm, id: &str, name: &str) {
    let key = from
        .with_world(engine, |world| {
            world.with_document(|document| document.element_by_id(id))
        })
        .expect("the node");
    to.with(engine, |scope| {
        let wrapper = interop::wrap_node_in(scope, from.id(), key).expect("a wrapper");
        let global = scope.get_current_context().global(scope);
        global
            .set(scope, interop::name(scope, name).cast(), wrapper.into())
            .expect("the global takes it");
    });
}

/// Hand the scripts of `to` the window of `from`, as `name`.
fn hand_window(engine: &mut Engine, to: &Realm, from: &Realm, name: &str) {
    to.with(engine, |scope| {
        let window = interop::window_in(scope, from.id());
        let global = scope.get_current_context().global(scope);
        global
            .set(scope, interop::name(scope, name).cast(), window.into())
            .expect("the global takes it");
    });
}

const PARENT: &str = r#"<body><p id="who" title="of the parent">parent</p></body>"#;
const CHILD: &str = r#"<body><div id="who" title="of the child">child</div></body>"#;

/// A page and a frame of the same origin, which trust one another.
fn same_origin(engine: &mut Engine) -> (Realm, Realm) {
    let parent = frame(engine, "https://a.test/", PARENT);
    let child = frame(engine, "https://a.test/child.html", CHILD);
    child.trust(engine, &parent);
    (parent, child)
}

#[test]
fn two_frames_on_one_isolate_each_know_their_own_document() {
    let mut engine = Engine::new(&EngineOptions::default());
    let (parent, child) = same_origin(&mut engine);
    assert_ne!(parent.id(), child.id());
    assert_eq!(
        says(
            &parent,
            &mut engine,
            "document.getElementById('who').textContent"
        ),
        "parent"
    );
    assert_eq!(
        says(
            &child,
            &mut engine,
            "document.getElementById('who').textContent"
        ),
        "child"
    );
    // Each has its own globals and classes, a frame's window being its own.
    assert_eq!(
        says(&parent, &mut engine, "globalThis.mark = 1; typeof mark"),
        "number"
    );
    assert_eq!(says(&child, &mut engine, "typeof mark"), "undefined");
    assert_eq!(says(&parent, &mut engine, "typeof mark"), "number");
    hand_window(&mut engine, &child, &parent, "above");
    assert_eq!(
        says(
            &child,
            &mut engine,
            "[above !== window, above.document === document, above.HTMLElement === HTMLElement, above.mark].join('|')"
        ),
        "true|false|false|1"
    );
}

#[test]
fn a_frame_reads_and_changes_another_frames_node_in_its_own_document() {
    let mut engine = Engine::new(&EngineOptions::default());
    let (parent, child) = same_origin(&mut engine);
    hand_over(&mut engine, &parent, &child, "who", "childWho");
    hand_over(&mut engine, &child, &parent, "who", "parentWho");
    assert_eq!(
        says(
            &parent,
            &mut engine,
            r#"[
  childWho.textContent, childWho.title, childWho.getAttribute('id'),
  childWho.ownerDocument === document,
  childWho.ownerDocument.getElementById('who') === childWho,
  childWho.cloneNode(false).textContent, childWho.parentNode.tagName,
  childWho instanceof HTMLElement,
  childWho.ownerDocument.body.isSameNode(childWho.parentNode),
  childWho.ownerDocument.defaultView === window,
  childWho.ownerDocument.defaultView.document === childWho.ownerDocument,
  typeof childWho.ownerDocument.createElement,
  childWho.ownerDocument.createElement('b').ownerDocument === childWho.ownerDocument,
  childWho.ownerDocument.defaultView.HTMLElement !== HTMLElement,
  childWho.matches('[title]'),
  childWho.ownerDocument.querySelectorAll('[title]').length,
  childWho instanceof childWho.ownerDocument.defaultView.HTMLElement,
].join('|')"#
        ),
        [
            "child",
            "of the child",
            "who",
            "false",
            "true",
            "",
            "BODY",
            "false",
            "true",
            "false",
            "true",
            "function",
            "true",
            "true",
            "true",
            "1",
            "true",
        ]
        .join("|")
    );
    // And the other way round.
    assert_eq!(
        says(
            &child,
            &mut engine,
            "parentWho.textContent + '|' + (parentWho.ownerDocument === document)"
        ),
        "parent|false"
    );

    // Changed from the parent's script, it is the child's document that changes.
    assert_eq!(
        says(
            &parent,
            &mut engine,
            "childWho.textContent = 'changed by the parent'; childWho.setAttribute('data-from', 'parent'); 'done'"
        ),
        "done"
    );
    assert_eq!(
        says(
            &child,
            &mut engine,
            "document.getElementById('who').textContent + ' ' + document.getElementById('who').getAttribute('data-from')"
        ),
        "changed by the parent parent"
    );
    // What the child's script does is seen by the parent.
    assert_eq!(
        says(
            &child,
            &mut engine,
            "document.getElementById('who').removeAttribute('title'); 'done'"
        ),
        "done"
    );
    assert_eq!(
        says(
            &parent,
            &mut engine,
            "String(childWho.getAttribute('title'))"
        ),
        "null"
    );
    // A node the parent's script makes in the child's document is the child's.
    assert_eq!(
        says(
            &parent,
            &mut engine,
            "const made = childWho.ownerDocument.createElement('i'); made.textContent = 'there'; childWho.appendChild(made); 'done'"
        ),
        "done"
    );
    assert_eq!(
        says(
            &child,
            &mut engine,
            "document.getElementById('who').textContent"
        ),
        "changed by the parentthere"
    );
    // What hangs off the node is the child's too: its style, its data and
    // its classes, read and written through the handlers.
    assert_eq!(
        says(
            &parent,
            &mut engine,
            r#"(() => {
  childWho.style.color = 'red'; childWho.dataset.from = 'parent';
  childWho.classList.add('one', 'two');
  return [
    childWho.style.color, childWho.dataset.from, childWho.classList[0],
    Object.keys(childWho.dataset).join(','), childWho.classList.length,
  ].join('|');
})()"#
        ),
        "red|parent|one|from|2"
    );
    assert_eq!(
        says(
            &child,
            &mut engine,
            "(() => { const who = document.getElementById('who'); return [who.style.color, who.dataset.from, who.className].join('|'); })()"
        ),
        "red|parent|one two"
    );
    assert_eq!(
        says(
            &parent,
            &mut engine,
            "delete childWho.dataset.from; childWho.style.removeProperty('color'); 'done'"
        ),
        "done"
    );
    assert_eq!(
        says(
            &child,
            &mut engine,
            "(() => { const who = document.getElementById('who'); return [who.getAttribute('style'), who.hasAttribute('data-from')].join('|'); })()"
        ),
        // The attribute stays, empty, as a browser leaves it.
        "|false"
    );
    // The child's live collections answer from the parent's script.
    assert_eq!(
        says(
            &parent,
            &mut engine,
            r#"[
  childWho.ownerDocument.body.children.length,
  childWho.ownerDocument.body.children[0] === childWho,
  Object.keys(childWho.ownerDocument.body.children).join(','),
  childWho.ownerDocument.querySelectorAll('div').length,
].join('|')"#
        ),
        "1|true|0|1"
    );
}

#[test]
fn an_event_at_another_frames_node_reaches_that_frames_listeners() {
    let mut engine = Engine::new(&EngineOptions::default());
    let parent = frame(&mut engine, "https://a.test/", r#"<body></body>"#);
    let child = frame(
        &mut engine,
        "https://a.test/child.html",
        r#"<body><button id="go">go</button></body>"#,
    );
    child.trust(&mut engine, &parent);
    assert_eq!(
        says(
            &child,
            &mut engine,
            "globalThis.heard = []; const go = document.getElementById('go'); go.addEventListener('click', function (event) { heard.push([this === go, event.target === go, document === go.ownerDocument]); }); go.onclick = () => heard.push('handler'); 'set'"
        ),
        "set"
    );
    hand_over(&mut engine, &parent, &child, "go", "childGo");
    assert_eq!(
        says(&parent, &mut engine, "childGo.click(); 'clicked'"),
        "clicked"
    );
    // The child's listeners heard it, in the child's document.
    assert_eq!(
        says(&child, &mut engine, "JSON.stringify(heard)"),
        r#"[[true,true,true],"handler"]"#
    );
    // An event the parent made is of the parent's, as its nodes are.
    assert_eq!(
        says(
            &parent,
            &mut engine,
            "(() => { try { childGo.dispatchEvent(new Event('custom')); return 'nothing was thrown'; } catch (e) { return e.name + ': ' + e.message; } })()"
        ),
        "TypeError: Failed to execute 'dispatchEvent' on 'EventTarget': parameter 1 is not of type 'Event'."
    );
}

#[test]
fn a_node_of_another_frame_is_not_an_argument_a_document_takes() {
    let mut engine = Engine::new(&EngineOptions::default());
    let (parent, child) = same_origin(&mut engine);
    hand_over(&mut engine, &parent, &child, "who", "childWho");
    assert_eq!(
        says(
            &parent,
            &mut engine,
            r#"const caught = f => { try { f(); return 'nothing was thrown'; } catch (e) { return e.name + ': ' + e.message; } };
JSON.stringify([
  caught(() => document.body.appendChild(childWho)),
  caught(() => document.adoptNode(childWho)),
  caught(() => document.body.insertBefore(childWho, null)),
  caught(() => document.body.contains(childWho)),
  document.body.contains(document.body.firstChild),
  childWho.ownerDocument.body.contains(childWho),
])"#
        ),
        r#"["TypeError: Failed to execute 'appendChild' on 'Node': parameter 1 is not of type 'Node'.","TypeError: Failed to execute 'adoptNode' on 'Document': parameter 1 is not of type 'Node'.","TypeError: Failed to execute 'insertBefore' on 'Node': parameter 1 is not of type 'Node'.","TypeError: Failed to execute 'contains' on 'Node': parameter 1 is not of type 'Node'.",true,true]"#
    );
}

#[test]
fn frames_of_other_origins_do_not_reach_one_anothers_windows() {
    let mut engine = Engine::new(&EngineOptions::default());
    let parent = frame(&mut engine, "https://a.test/", PARENT);
    let other = frame(&mut engine, "https://b.test/", CHILD);
    // The page's window is closed to the other origin, as V8 keeps it.
    hand_window(&mut engine, &other, &parent, "above");
    assert_eq!(
        says(
            &other,
            &mut engine,
            "(() => { try { return typeof above.document; } catch (e) { return e.name + ': ' + e.message; } })()"
        ),
        "TypeError: no access"
    );
    // Until the two are said to be of the same origin.
    other.trust(&mut engine, &parent);
    assert_eq!(says(&other, &mut engine, "typeof above.document"), "object");
}

// ---- Frames: the window members that lead from one frame to another ----

/// A page showing a frame in its `#f`: the two realms, and the `iframe`.
fn showing(engine: &mut Engine, child_url: &str) -> (Realm, Realm, stint_dom::NodeKey) {
    let parent = frame(
        engine,
        "https://a.test/",
        r#"<body><iframe id="f"></iframe><p id="who">parent</p></body>"#,
    );
    let child = frame(engine, child_url, CHILD);
    let element = parent
        .with_world(engine, |world| {
            world.with_document(|d| d.element_by_id("f"))
        })
        .expect("the iframe");
    parent.shows(engine, &child, element, &parent);
    (parent, child, element)
}

#[test]
fn a_frame_knows_the_frame_that_shows_it_as_it_knows_the_frame() {
    let mut engine = Engine::new(&EngineOptions::default());
    let (parent, child, _) = showing(&mut engine, "https://a.test/child.html");
    child.trust(&mut engine, &parent);
    hand_window(&mut engine, &parent, &child, "childWindow");
    hand_window(&mut engine, &child, &parent, "above");
    assert_eq!(
        says(
            &parent,
            &mut engine,
            r#"[
  window.parent === window, window.top === window, frames === window, window.length,
  window[0] === childWindow, window.frames[0] === window[0],
  document.getElementById('f').contentWindow === childWindow,
  document.getElementById('f').contentDocument === childWindow.document,
  childWindow.frameElement === document.getElementById('f'),
  childWindow.frameElement.ownerDocument === document,
  String(window.frameElement), window[1] === undefined,
  String(document.createElement('div').contentWindow),
  String(document.createElement('div').contentDocument),
].join('|')"#
        ),
        "true|true|true|1|true|true|true|true|true|true|null|true|null|null"
    );
    assert_eq!(
        says(
            &child,
            &mut engine,
            r#"[
  window.parent === above, window.top === above, window.length, window[0] === undefined,
  window.frameElement.tagName, window.parent.document.getElementById('who').textContent,
].join('|')"#
        ),
        "true|true|0|true|IFRAME|parent"
    );
}

#[test]
fn a_message_posted_to_a_frame_is_an_event_there() {
    let mut engine = Engine::new(&EngineOptions::default());
    let (parent, child, _) = showing(&mut engine, "https://a.test/child.html");
    child.trust(&mut engine, &parent);
    hand_window(&mut engine, &child, &parent, "above");
    hand_window(&mut engine, &parent, &child, "childWindow");
    assert_eq!(
        says(
            &parent,
            &mut engine,
            "globalThis.heard = []; addEventListener('message', e => heard.push([e.data, e.origin, e.source === childWindow, e.source === window, e instanceof MessageEvent])); 'listening'"
        ),
        "listening"
    );
    assert_eq!(
        says(&child, &mut engine, "above.postMessage({n: 1}); 'posted'"),
        "posted"
    );
    // Nothing arrives until the frame's messages are delivered.
    assert_eq!(says(&parent, &mut engine, "String(heard.length)"), "0");
    parent.deliver_posted(&mut engine).expect("delivered");
    assert_eq!(
        says(&parent, &mut engine, "JSON.stringify(heard)"),
        r#"[[{"n":1},"https://a.test",true,false,true]]"#
    );
    // The poster may name the origin it posts to, or refuse itself.
    assert_eq!(
        says(
            &child,
            &mut engine,
            r#"[
  (above.postMessage('kept', 'https://a.test'), above.postMessage('dropped', 'https://other.test'), 'posted'),
  (() => { try { above.postMessage(1, 'https://a.test/path'); return 'nothing was thrown'; } catch (e) { return e.name; } })(),
].join('|')"#
        ),
        "posted|SyntaxError"
    );
    parent.deliver_posted(&mut engine).expect("delivered");
    assert_eq!(
        says(
            &parent,
            &mut engine,
            "heard.slice(1).map(h => h[0]).join('|')"
        ),
        "kept"
    );
    // A window posts to itself the same way.
    assert_eq!(
        says(
            &parent,
            &mut engine,
            "postMessage('me', '*'); String(heard.length)"
        ),
        "2"
    );
    parent.deliver_posted(&mut engine).expect("delivered");
    assert_eq!(
        says(
            &parent,
            &mut engine,
            "(h => [h[0], h[1], h[2], h[3]].join('|'))(heard[heard.length - 1])"
        ),
        "me|https://a.test|false|true"
    );
}

#[test]
fn a_frame_of_another_origin_is_reached_through_a_stand_in() {
    let mut engine = Engine::new(&EngineOptions::default());
    let (parent, child, _) = showing(&mut engine, "https://b.test/child.html");
    assert_eq!(
        says(
            &parent,
            &mut engine,
            r#"[
  document.getElementById('f').contentDocument === null,
  typeof document.getElementById('f').contentWindow,
  document.getElementById('f').contentWindow === window[0],
  window[0] === window[0].window && window[0].self === window[0] && window[0].frames === window[0],
  window[0].parent === window, window[0].top === window, window[0].closed, window[0].length,
  typeof window[0].postMessage, window.postMessage.length, Object.prototype.toString.call(window[0]),
  (() => { try { window[0].document; return 'reached'; } catch (e) { return e.name; } })(),
  (() => { try { window[0].location.href; return 'reached'; } catch (e) { return e.name; } })(),
  (() => { try { window[0].foo = 1; return 'set'; } catch (e) { return e.name; } })(),
].join('|')"#
        ),
        "true|object|true|true|true|true|false|0|function|1|[object Window]|SecurityError|SecurityError|SecurityError"
    );
    assert_eq!(
        says(
            &child,
            &mut engine,
            r#"[
  window.parent === window.top, window.parent === window.parent, window.parent === window,
  window.frameElement === null, typeof window.parent.postMessage,
  (() => { try { parent.document.URL; return 'reached'; } catch (e) { return e.name; } })(),
].join('|')"#
        ),
        "true|true|false|true|function|SecurityError"
    );
    // What each posts the other still receives.
    assert_eq!(
        says(
            &child,
            &mut engine,
            "globalThis.heard = []; addEventListener('message', e => heard.push([e.data, e.origin, e.source === parent, typeof e.source.postMessage])); 'listening'"
        ),
        "listening"
    );
    assert_eq!(
        says(
            &parent,
            &mut engine,
            "window[0].postMessage('down', '*'); 'posted'"
        ),
        "posted"
    );
    assert_eq!(says(&child, &mut engine, "String(heard.length)"), "0");
    child.deliver_posted(&mut engine).expect("delivered");
    assert_eq!(
        says(&child, &mut engine, "JSON.stringify(heard)"),
        r#"[["down","https://a.test",true,"function"]]"#
    );
}
