//! What scripts can expect of a page as a browser has it: elements by their
//! names, form controls, tables, events, errors and mutation records. Each
//! answer here is what Chrome gives to the same page.

use std::time::Duration;

use stint_core::{LoadState, Options, load};
use stint_testing::{FixtureServer, Route};

const PAGE: &str = r##"<!doctype html><html><head><title>Scripting</title></head><body>
<div id="box"></div><div id="twice" class="a"></div><div id="twice"></div>
<form id="login" name="enter"><input name="user" value="joe" required>
<input type="radio" name="size" value="s"><input type="radio" name="size" value="m" checked>
<select name="pick"><option value="a">A</option><option value="b" selected>B</option></select>
<button name="go">Go</button></form>
<table id="grid"><thead><tr><th>h</th></tr></thead><tbody><tr><td>1</td><td>2</td></tr></tbody></table>
<details id="more"><summary>s</summary>x</details><a id="there" href="#there"><i>go</i></a>
<script>
const make = html => { const d = document.createElement('div'); d.innerHTML = html; return d; };
const later = ms => new Promise(done => setTimeout(done, ms));
const checks = [];
const check = fn => checks.push(fn);
CHECKS
(async () => {
  for (const fn of checks) {
    let answer;
    try { answer = JSON.stringify(await fn()); } catch (error) { answer = 'threw ' + error; }
    console.log(answer);
  }
})();
</script></body></html>"##;

/// Run each script in one page, and compare what it answers, as JSON.
fn answers(cases: &[(&str, &str)]) {
    let checks: String = cases
        .iter()
        .map(|(script, _)| format!("check({script});\n"))
        .collect();
    let page: &'static str = Box::leak(PAGE.replace("CHECKS", &checks).into_boxed_str());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = runtime
        .block_on(FixtureServer::start(vec![
            ("/page", Route::html(page)),
            ("/data.json", Route::html(r#"{"a":1}"#)),
        ]))
        .unwrap();
    let options = Options {
        settle: Duration::from_millis(300),
        ..Options::default()
    };
    let outcome = load(runtime.handle(), &server.url("/page"), &options);
    assert_eq!(outcome.state, LoadState::Loaded, "{:?}", outcome.error);
    let said: Vec<&str> = outcome
        .console
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(said.len(), cases.len(), "{said:#?}");
    for ((script, expected), said) in cases.iter().zip(said) {
        assert_eq!(said, *expected, "{script}");
    }
}

#[test]
fn elements_are_globals_by_their_ids() {
    answers(&[
        (
            "() => [box === document.getElementById('box'), typeof missing]",
            r#"[true,"undefined"]"#,
        ),
        (
            "() => [twice.length, enter === login, 'box' in window]",
            "[2,true,true]",
        ),
        // A variable, a function and the window's own members come first.
        (
            "() => { window.box = 5; const own = box; delete window.box; return [own, box.id]; }",
            r#"[5,"box"]"#,
        ),
        (
            "() => { const e = document.createElement('p'); e.style = 'color: red'; e.classList = 'a b'; return [e.style.color, e.className]; }",
            r#"["red","a b"]"#,
        ),
        (
            "() => { const d = make('<b id=location></b>'); document.body.append(d); const is = typeof location.href; d.remove(); return is; }",
            r#""string""#,
        ),
        (
            "() => { const d = make('<b id=late></b>'); document.body.append(d); const there = late.id; d.remove(); return [there, typeof late]; }",
            r#"["late","undefined"]"#,
        ),
        (
            "() => [document.enter === login, document.forms.login === login, document.box === undefined]",
            "[true,true,true]",
        ),
    ]);
}

#[test]
fn a_form_answers_to_its_fields() {
    answers(&[
        (
            "() => [login.user.value, login.size.value, login.size.length, login[0].name, login.length]",
            r#"["joe","m",2,"user",5]"#,
        ),
        (
            "() => { const f = login.cloneNode(true); f.user.value = 'x'; const now = f.elements.user.value; f.reset(); return [now, f.user.value]; }",
            r#"["x","joe"]"#,
        ),
        (
            "() => { login.user.value = ''; const bad = [login.checkValidity(), login.user.validity.valueMissing]; login.user.value = 'joe'; return [...bad, login.checkValidity()]; }",
            "[false,true,true]",
        ),
        (
            "() => { const seen = []; login.onsubmit = event => { seen.push(event.submitter?.name ?? null); return false; }; login.go.click(); login.requestSubmit(); login.onsubmit = null; return seen; }",
            r#"["go",null]"#,
        ),
        (
            "() => { const s = login.pick; s.options[2] = new Option('C', 'c'); const all = [s.length, s.options.length, s.value]; s.options.length = 2; return [...all, s.length]; }",
            r#"[3,3,"b",2]"#,
        ),
        (
            "() => { const i = make('<input type=number value=5 step=2 max=9 min=1>').firstChild; i.stepUp(); return [i.value, i.valueAsNumber]; }",
            r#"["7",7]"#,
        ),
        (
            "() => { const i = make('<input value=hello>').firstChild; i.setSelectionRange(1, 3); i.setRangeText('XX'); return [i.value, i.selectionStart]; }",
            r#"["hXXlo",1]"#,
        ),
        (
            "() => { const i = document.createElement('input'); Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(i, 'v'); return i.value; }",
            r#""v""#,
        ),
        // A field comes before the form's own member of that name.
        (
            "() => { const f = make('<form id=a action=/x><input name=name value=1><input name=id value=2><input name=action value=3><input name=elements><input name=localName></form>').firstChild; return [f.name.value, f.id.value, f.action.value, f.getAttribute('action'), f.elements.tagName]; }",
            r#"["1","2","3","/x","INPUT"]"#,
        ),
        // Pages tell a list from an element by its `item`.
        (
            "() => [typeof box.item, typeof box.reset, typeof login.reset]",
            r#"["undefined","undefined","function"]"#,
        ),
    ]);
}

#[test]
fn clicks_do_what_they_do_in_a_browser() {
    answers(&[
        (
            "() => { const log = [], d = make('<label>a<input type=checkbox></label>'); document.body.append(d); const i = d.querySelector('input'); for (const kind of ['click', 'input', 'change']) i.addEventListener(kind, () => log.push(kind + i.checked)); d.firstChild.click(); d.remove(); return log; }",
            r#"["clicktrue","inputtrue","changetrue"]"#,
        ),
        (
            "() => { const i = make('<input type=checkbox>').firstChild; let during; i.onclick = event => { during = i.checked; event.preventDefault(); }; i.click(); return [during, i.checked]; }",
            "[true,false]",
        ),
        (
            "async () => { let state; more.ontoggle = event => state = event.newState; more.firstChild.click(); await later(5); return [more.open, state]; }",
            r#"[true,"open"]"#,
        ),
        (
            "async () => { const seen = []; const on = event => seen.push(event.type); addEventListener('hashchange', on); there.firstChild.click(); await later(5); removeEventListener('hashchange', on); return [location.hash, seen]; }",
            r##"["#there",["hashchange"]]"##,
        ),
        (
            "() => { const log = []; const i = login.user; i.onfocus = () => log.push('f'); i.onblur = () => log.push('b'); i.focus(); const on = document.activeElement === i; i.blur(); return [log, on, document.activeElement === document.body]; }",
            r#"[["f","b"],true,true]"#,
        ),
    ]);
}

#[test]
fn inline_handlers_can_be_read_replaced_and_cleared() {
    answers(&[
        (
            "() => { const b = make('<b onclick=\"return 5\"></b>').firstChild; return [typeof b.onclick, b.onclick()]; }",
            r#"["function",5]"#,
        ),
        (
            "() => { let n = 0; window.hit = by => n += by; const b = make('<b onclick=\"hit(1)\"></b>').firstChild; b.click(); b.setAttribute('onclick', 'hit(10)'); b.click(); b.removeAttribute('onclick'); b.click(); return n; }",
            "11",
        ),
        (
            "() => { let n = 0; window.hit = by => n += by; const b = make('<b onclick=\"hit(1)\"></b>').firstChild; b.onclick = null; b.click(); return n; }",
            "0",
        ),
        (
            "() => { let n = 0; box.onpointerdown = () => n++; box.dispatchEvent(new PointerEvent('pointerdown')); box.onpointerdown = null; box.dispatchEvent(new PointerEvent('pointerdown')); return n; }",
            "1",
        ),
    ]);
}

#[test]
fn tables_are_built_and_measured() {
    answers(&[
        (
            "() => [grid.rows.length, grid.tHead.rows.length, grid.tBodies.length, grid.rows[1].cells.length, grid.rows[1].rowIndex, grid.rows[1].cells[1].cellIndex]",
            "[2,1,1,2,1,1]",
        ),
        (
            "() => { const t = document.createElement('table'); t.insertRow().insertCell().textContent = 'x'; t.createCaption(); return t.outerHTML; }",
            r#""<table><caption></caption><tbody><tr><td>x</td></tr></tbody></table>""#,
        ),
    ]);
}

#[test]
fn uncaught_errors_and_rejections_reach_the_window() {
    answers(&[
        (
            "() => new Promise(done => { window.onerror = (text, file, line, column, error) => { window.onerror = null; done([text, typeof line, error.message]); return true; }; setTimeout(() => { throw new Error('oops'); }); })",
            r#"["Uncaught Error: oops","number","oops"]"#,
        ),
        (
            "() => new Promise(done => { window.onunhandledrejection = event => { event.preventDefault(); window.onunhandledrejection = null; done([event.reason, event.promise instanceof Promise]); }; Promise.reject(5); })",
            "[5,true]",
        ),
    ]);
}

#[test]
fn an_event_goes_through_shadow_trees_and_captures_first() {
    answers(&[
        (
            "() => { const log = [], b = make('<b></b>').firstChild; b.addEventListener('x', () => log.push('bubble')); b.addEventListener('x', () => log.push('capture'), true); b.dispatchEvent(new Event('x')); return log; }",
            r#"["capture","bubble"]"#,
        ),
        (
            "() => { const host = document.createElement('div'); document.body.append(host); const root = host.attachShadow({mode: 'open'}); root.innerHTML = '<b></b>'; let seen; host.addEventListener('click', event => seen = [event.target === host, event.eventPhase, event.composedPath()[0].nodeName]); root.firstChild.click(); host.remove(); return seen; }",
            r#"[true,2,"B"]"#,
        ),
        (
            "() => { let kind; box.addEventListener('q', () => kind = window.event.type, {once: true}); box.dispatchEvent(new Event('q')); return [kind, window.event === undefined]; }",
            r#"["q",true]"#,
        ),
    ]);
}

#[test]
fn a_mutation_observer_hears_of_every_change() {
    let watch = |html: &str, change: &str| {
        format!(
            "async () => {{ const d = make('{html}'), log = []; const o = new MutationObserver(all => {{ for (const r of all) log.push([r.type, r.attributeName, r.addedNodes.length, r.removedNodes.length].join()); }}); o.observe(d, {{subtree: true, childList: true, attributes: true, characterData: true}}); {change}; await later(0); o.disconnect(); return log; }}"
        )
    };
    let cases: Vec<(String, &str)> = [
        ("<b></b>", "d.firstChild.remove()", r#"["childList,,0,1"]"#),
        (
            "<b></b>",
            "d.firstChild.after('x')",
            r#"["childList,,1,0"]"#,
        ),
        (
            "<b></b>",
            "d.firstChild.replaceWith('x')",
            r#"["childList,,1,1"]"#,
        ),
        (
            "<b></b>",
            "d.firstChild.insertAdjacentHTML('afterend', '<i></i>')",
            r#"["childList,,1,0"]"#,
        ),
        (
            "<p><b></b></p><u></u>",
            "d.lastChild.append(d.querySelector('b'))",
            r#"["childList,,0,1","childList,,1,0"]"#,
        ),
        (
            "<b></b>",
            "d.firstChild.classList.add('on')",
            r#"["attributes,class,0,0"]"#,
        ),
        (
            "<b></b>",
            "d.firstChild.style.color = 'red'",
            r#"["attributes,style,0,0"]"#,
        ),
        (
            "<b></b>",
            "d.firstChild.dataset.key = '1'",
            r#"["attributes,data-key,0,0"]"#,
        ),
        (
            "<input>",
            "d.firstChild.disabled = true; d.firstChild.value = 'x'",
            r#"["attributes,disabled,0,0"]"#,
        ),
        (
            "x",
            "d.firstChild.nodeValue = 'y'",
            r#"["characterData,,0,0"]"#,
        ),
    ]
    .iter()
    .map(|(html, change, expected)| (watch(html, change), *expected))
    .collect();
    let cases: Vec<(&str, &str)> = cases
        .iter()
        .map(|(script, expected)| (script.as_str(), *expected))
        .collect();
    answers(&cases);
}

#[test]
fn custom_elements_hear_of_being_added_and_removed() {
    answers(&[
        (
            "() => { window.log = []; customElements.define('x-a', class extends HTMLElement { connectedCallback() { log.push('in'); } disconnectedCallback() { log.push('out'); } }); const e = document.createElement('x-a'); document.body.append(e); e.remove(); return log; }",
            r#"["in","out"]"#,
        ),
        // One an inserted script adds is told once.
        (
            "() => { log.length = 0; const s = document.createElement('script'); s.textContent = \"document.body.append(document.createElement('x-a')); log.push('ran')\"; document.body.append(s); log.push('after'); document.querySelector('x-a').remove(); return log; }",
            r#"["in","ran","after","out"]"#,
        ),
    ]);
}

#[test]
fn requests_and_streams_give_what_was_asked_for() {
    answers(&[
        (
            "() => new Promise(done => { const x = new XMLHttpRequest(); x.open('GET', '/data.json'); x.responseType = 'arraybuffer'; x.onload = () => done([x.response instanceof ArrayBuffer, x.response.byteLength]); x.send(); })",
            "[true,7]",
        ),
        (
            "async () => (await fetch('data:application/json;base64,eyJhIjoxfQ==')).json()",
            r#"{"a":1}"#,
        ),
        (
            "async () => { const [a, b] = new Response('x').body.tee(); return [await new Response(a).text(), await new Response(b).text()]; }",
            r#"["x","x"]"#,
        ),
        (
            "async () => { const data = new FormData(); data.append('a', '1'); return [...await new Response(data).formData()]; }",
            r#"[["a","1"]]"#,
        ),
    ]);
}

#[test]
fn ranges_selectors_walkers_and_xml_work_on_trees() {
    answers(&[
        (
            "() => { const d = make('<ul><li>1</li></ul>'); return [d.querySelectorAll(':scope > ul').length, d.querySelectorAll(':scope > li').length, d.firstChild.matches(':scope')]; }",
            "[1,0,true]",
        ),
        (
            "() => { const d = make('<p>abc<b>def</b>ghi</p>'), p = d.firstChild, r = document.createRange(); r.setStart(p.firstChild, 1); r.setEnd(p.childNodes[1].firstChild, 2); const taken = make(''); taken.append(r.extractContents()); return [taken.innerHTML, d.innerHTML]; }",
            r#"["bc<b>de</b>","<p>a<b>f</b>ghi</p>"]"#,
        ),
        (
            "() => { const w = document.createTreeWalker(make('<p><b></b><i></i></p>'), 1), names = []; while (w.nextNode()) names.push(w.currentNode.nodeName); while (w.previousNode()) names.push(w.currentNode.nodeName); return names; }",
            r#"["P","B","I","B","P","DIV"]"#,
        ),
        (
            "() => { const x = new DOMParser().parseFromString('<a n=\"1\"><b>t&amp;</b></a>', 'text/xml'); return [x.querySelector('b').textContent, new XMLSerializer().serializeToString(x), new DOMParser().parseFromString('<a>', 'text/xml').querySelector('parsererror') !== null]; }",
            r#"["t&","<a n=\"1\"><b>t&amp;</b></a>",true]"#,
        ),
        (
            "() => [there.attributes.href.value, String(there) === there.href]",
            r##"["#there",true]"##,
        ),
    ]);
}

#[test]
fn streams_are_compressed_and_unpacked() {
    answers(&[
        (
            "async () => { const packed = new Blob(['abcabc']).stream().pipeThrough(new CompressionStream('gzip')); return new Response(packed.pipeThrough(new DecompressionStream('gzip'))).text(); }",
            r#""abcabc""#,
        ),
        (
            "async () => { try { return await new Response(new Blob(['nonsense']).stream().pipeThrough(new DecompressionStream('gzip'))).text(); } catch { return 'refused'; } }",
            r#""refused""#,
        ),
    ]);
}

#[test]
fn svg_elements_have_classes_and_a_page_may_replace_url() {
    answers(&[
        (
            "() => { const d = make('<svg><a></a><path></path><title></title></svg>'), [a, p, t] = d.firstChild.children; return [a instanceof SVGAElement, a instanceof SVGPathElement, p instanceof SVGGeometryElement, t instanceof SVGGraphicsElement, box instanceof SVGElement]; }",
            "[true,false,true,false,false]",
        ),
        (
            "() => { const own = window.URL; window.URL = function () {}; try { return [there.hash, login.action.length > 0]; } finally { window.URL = own; } }",
            r##"["#there",true]"##,
        ),
    ]);
}
