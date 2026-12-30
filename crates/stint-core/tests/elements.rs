//! Templates, custom elements, and errors nothing catches.

use stint_core::{LoadOutcome, Options, load};
use stint_testing::{FixtureServer, Route};

fn page(html: &str) -> LoadOutcome {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = runtime
        .block_on(FixtureServer::start(vec![("/", Route::html(html))]))
        .unwrap();
    load(runtime.handle(), &server.url("/"), &Options::default())
}

fn said(outcome: &LoadOutcome) -> Vec<&str> {
    outcome.console.iter().map(|e| e.text.as_str()).collect()
}

#[test]
fn errors_in_microtasks_reach_the_console() {
    let outcome = page(
        "<script>
          queueMicrotask(() => { throw new Error('micro') });
          new MutationObserver(() => { throw new Error('observer') }).observe(document.documentElement, {childList: true});
          document.documentElement.append('x');
        </script>",
    );
    for text in ["Uncaught Error: micro", "Uncaught Error: observer"] {
        assert!(said(&outcome).contains(&text), "{:?}", said(&outcome));
    }
}

#[test]
fn adjacent_positions_ignore_case() {
    let outcome = page(
        "<p>b</p><script>
          const p = document.querySelector('p');
          p.insertAdjacentHTML('afterBegin', '<i>a</i>');
          p.insertAdjacentText('BeforeEnd', 'c');
          console.log(p.textContent);
        </script>",
    );
    assert_eq!(said(&outcome), ["abc"]);
}

#[test]
fn template_contents_are_apart_from_the_document() {
    let outcome = page(
        "<meta name=a content=b><template id=t><li>one<template><b>in</b></template></li></template><ul></ul><div></div><script>
          const t = document.getElementById('t');
          console.log(t.childNodes.length, t.content === t.content, t.content.firstChild.tagName, document.querySelectorAll('li').length);
          console.log(t.innerHTML);
          document.querySelector('ul').append(t.content.cloneNode(true));
          console.log(document.querySelector('ul').innerHTML);
          const made = document.createElement('template');
          made.innerHTML = '<td>cell</td>';
          document.querySelector('div').append(made);
          console.log(made.childNodes.length, made.content.firstElementChild.tagName, made.outerHTML);
          console.log(t.cloneNode(true).content.childNodes.length, document.querySelector('meta').content);
        </script>",
    );
    let inner = "<li>one<template><b>in</b></template></li>";
    assert_eq!(
        said(&outcome),
        [
            "0 true LI 0",
            inner,
            inner,
            "0 TD <template><td>cell</td></template>",
            "1 b",
        ]
    );
    assert!(!outcome.text().contains("cell"), "{}", outcome.text());
}

#[test]
fn custom_elements_are_upgraded_and_told_what_happens() {
    let outcome = page(
        "<x-hi name=early></x-hi><script>
          class Hi extends HTMLElement {
            static observedAttributes = ['name'];
            #seen = 0;
            connectedCallback() { this.textContent = 'hi ' + this.getAttribute('name'); console.log('on', this.getAttribute('name'), ++this.#seen); }
            disconnectedCallback() { console.log('off', this.getAttribute('name')); }
            attributeChangedCallback(attribute, from, to) { console.log(attribute, from, to); }
          }
          customElements.whenDefined('x-hi').then(c => console.log('defined', c === Hi));
          customElements.define('x-hi', Hi);
          const made = document.createElement('x-hi');
          console.log(made instanceof Hi, made instanceof HTMLElement);
          made.setAttribute('name', 'made');
          document.body.append(made);
          made.remove();
          const made2 = new Hi();
          console.log(made2.localName);
          document.body.insertAdjacentHTML('beforeend', '<div><x-hi name=markup></x-hi></div>');
          try { new HTMLElement() } catch (e) { console.log(e.message) }
          try { customElements.define('x-hi', class {}) } catch (e) { console.log(e.name) }
        </script><x-hi name=late></x-hi>",
    );
    assert_eq!(
        said(&outcome),
        [
            "name null early",
            "on early 1",
            "true true",
            "name null made",
            "on made 1",
            "off made",
            "x-hi",
            "name null markup",
            "on markup 1",
            "Illegal constructor",
            "NotSupportedError",
            "defined true",
            "name null late",
            "on late 1",
        ]
    );
    for text in ["hi early", "hi markup", "hi late"] {
        assert!(outcome.text().contains(text), "{}", outcome.text());
    }
}

#[test]
fn a_query_looks_below_the_element_it_was_asked_of() {
    let outcome = page(
        "<div id=a><p></p></div><script>
          const a = document.getElementById('a');
          console.log(a.querySelector('div'), a.querySelectorAll('*').length);
        </script>",
    );
    assert_eq!(said(&outcome), ["null 1"]);
}

#[test]
fn state_selectors_parse_and_defined_follows_the_registry() {
    let outcome = page(
        "<x-a></x-a><p></p><script>
          const count = s => document.body.querySelectorAll(s).length;
          console.log(count(':popover-open, :target, :modal'), count('x-a:defined'), count('p:defined'));
          customElements.define('x-a', class extends HTMLElement {});
          console.log(count('x-a:defined'), count('x-a:not(:defined)'));
        </script>",
    );
    assert_eq!(said(&outcome), ["0 0 1", "1 0"]);
}

#[test]
fn element_siblings_are_found_past_text_and_comments() {
    let outcome = page(
        "<div><b></b> text <!-- note --><i></i>
          <u></u> end</div><script>
          const [b, i, u] = document.querySelector('div').children;
          console.log(b.nextElementSibling === i, i.nextElementSibling === u, u.nextElementSibling);
          console.log(u.previousElementSibling === i, i.previousElementSibling === b, b.previousElementSibling);
          console.log(b.nextSibling.nextElementSibling === i, u.nextSibling.previousElementSibling === u);
        </script>",
    );
    assert_eq!(
        said(&outcome),
        ["true true null", "true true null", "true true"]
    );
}
