//! What pages may ask of servers: cookies, bodies, and other origins.

use stint_core::{LoadOutcome, Options, load};
use stint_testing::{FixtureServer, Route};

struct Net(tokio::runtime::Runtime);

impl Net {
    fn new() -> Self {
        Self(tokio::runtime::Runtime::new().unwrap())
    }
    fn server(&self, routes: Vec<(&str, Route)>) -> FixtureServer {
        self.0.block_on(FixtureServer::start(routes)).unwrap()
    }
    fn load(&self, url: &str) -> LoadOutcome {
        load(self.0.handle(), url, &Options::default())
    }
}

fn said(outcome: &LoadOutcome) -> String {
    outcome
        .console
        .iter()
        .map(|entry| entry.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn page(script: &str) -> Route {
    Route::html(&format!("<script>{script}</script>"))
}

#[test]
fn scripts_and_the_server_share_cookies_except_http_only_ones() {
    let net = Net::new();
    let server = net.server(vec![
        (
            "/",
            page(
                "(async () => {
                  document.cookie = 'city=Pune; Path=/';
                  await fetch('/hidden'); await fetch('/shown');
                  document.cookie = 'session=forged; Path=/';
                  console.log('sees ' + document.cookie);
                  const cookies = async init => (await (await fetch('/echo', init)).text()).match(/^cookie:.*/m)?.[0];
                  console.log('sends ' + await cookies());
                  console.log('omits ' + await cookies({credentials: 'omit'}));
                  document.cookie = 'city=; Path=/; Max-Age=0';
                  console.log('keeps ' + document.cookie);
                })()",
            ),
        ),
        ("/hidden", Route::SetCookie { cookie: "session=s1; HttpOnly; Path=/".into() }),
        ("/shown", Route::SetCookie { cookie: "theme=dark; Path=/".into() }),
        ("/echo", Route::EchoRequest),
    ]);
    let said = said(&net.load(&server.url("/")));
    for line in [
        "sees city=Pune; theme=dark",
        "sends cookie:city=Pune; session=s1; theme=dark",
        "omits undefined",
        "keeps theme=dark",
    ] {
        assert!(said.lines().any(|own| own == line), "{line}: {said}");
    }
}

#[test]
fn every_kind_of_body_is_sent_with_its_type() {
    let net = Net::new();
    let server = net.server(vec![
        (
            "/",
            page(
                r#"(async () => {
                  const show = async (name, init) => {
                    const text = await (await fetch('/echo', {method: 'POST', ...init})).text();
                    const [head, ...body] = text.split('\n\n');
                    console.log([name, head.split(' ')[0], /^content-type:(.*)/m.exec(head)?.[1], /^content-length:(.*)/m.exec(head)?.[1],
                      /^origin:/m.test(head), body.join('\n\n')].join('|').replace(/-StintForm\w+/g, '-B').replace(/[\r\n]+/g, '~'));
                  };
                  await show('text', {body: 'tea ☕'});
                  await show('json', {body: '{"a":1}', headers: {'Content-Type': 'application/json'}});
                  await show('query', {body: new URLSearchParams({q: 'a b'})});
                  await show('bytes', {body: new Uint8Array([0, 65, 66, 67]).subarray(1, 3)});
                  await show('blob', {body: new Blob(['hi'], {type: 'text/csv'})});
                  const form = new FormData(); form.append('na"me', 'v'); form.append('f', new File(['data'], 'a.txt', {type: 'text/plain'}));
                  await show('form', {body: form});
                  await show('empty', {});
                  await show('put', {method: 'put', body: 'x'});
                  await show('delete', {method: 'DELETE'});
                  await show('request', new Request('/echo', {method: 'POST', body: 'kept'}));
                  await fetch('/echo', {body: 'x'}).catch(e => console.log('get: ' + e.message));
                  await fetch('/echo', {method: 'TRACE'}).catch(e => console.log('trace: ' + e.message));
                  const xhr = new XMLHttpRequest();
                  xhr.open('post', '/echo');
                  xhr.onload = () => console.log('xhr|' + xhr.responseText.split(' ')[0] + '|' + xhr.responseText.split('\n\n')[1]);
                  xhr.send(new URLSearchParams({user: 'me'}));
                })()"#,
            ),
        ),
        ("/echo", Route::EchoRequest),
    ]);
    let said = said(&net.load(&server.url("/")));
    for line in [
        "text|POST|text/plain;charset=UTF-8|7|true|tea ☕",
        r#"json|POST|application/json|7|true|{"a":1}"#,
        "query|POST|application/x-www-form-urlencoded;charset=UTF-8|5|true|q=a+b",
        "bytes|POST||2|true|AB",
        "blob|POST|text/csv|2|true|hi",
        "empty|POST||0|true|",
        "put|PUT|text/plain;charset=UTF-8|1|true|x",
        "request|POST|text/plain;charset=UTF-8|4|true|kept",
        "get: Request with GET/HEAD method cannot have body",
        "trace: Forbidden method",
        "xhr|POST|user=me",
    ] {
        assert!(said.lines().any(|own| own == line), "{line}: {said}");
    }
    assert!(said.contains("delete|DELETE||"), "{said}");
    assert!(
        said.contains("form|POST|multipart/form-data; boundary=----B|")
            && said.contains(r#"------B~Content-Disposition: form-data; name="na%22me"~v~------B~Content-Disposition: form-data; name="f"; filename="a.txt"~Content-Type: text/plain~data~------B--~"#),
        "{said}"
    );
}

/// A server that echoes what it is asked, and allows `origin` some of it.
fn api(net: &Net, origin: &str) -> FixtureServer {
    let with = |more: &[(&'static str, &str)]| Route::EchoWith {
        headers: more
            .iter()
            .map(|(name, value)| (*name, (*value).to_owned()))
            .collect(),
    };
    let allow = ("access-control-allow-origin", origin);
    let trust = ("access-control-allow-credentials", "true");
    net.server(vec![
        ("/closed", with(&[])),
        (
            "/open",
            with(&[
                ("access-control-allow-origin", "*"),
                ("access-control-expose-headers", "X-Shown"),
                ("x-shown", "yes"),
                ("x-secret", "no"),
            ]),
        ),
        (
            "/mine",
            with(&[allow, trust, ("set-cookie", "api=1; Path=/")]),
        ),
        (
            "/orders",
            with(&[
                allow,
                trust,
                ("access-control-allow-methods", "PUT"),
                ("access-control-allow-headers", "content-type"),
            ]),
        ),
    ])
}

/// Load `script` as a page that knows `API`, the other origin.
fn across(host: &str, script: &str, options: &Options) -> String {
    let net = Net::new();
    // The page's port has to be known before the other server can allow it,
    // so the page learns the other's from its address.
    let site = net.server(vec![(
        "/",
        page(&format!(
            "const API = decodeURIComponent(location.search.slice(1));
             const get = async (path, init) => {{
               try {{ const r = await fetch(API + path, init); return [r.status, r.type, await r.text(), r.headers]; }}
               catch (e) {{ return ['failed', e.message, '', new Headers()]; }}
             }};
             (async () => {{ {script} }})()"
        )),
    )]);
    let api = api(&net, &site.base());
    let api = api.base().replace("127.0.0.1", host);
    let url = format!("{}/?{api}", site.base());
    said(&load(net.0.handle(), &url, options))
}

#[test]
fn another_origin_is_readable_only_where_it_agrees() {
    let mut options = Options {
        trace_api: true,
        ..Options::default()
    };
    options
        .identity
        .extra_headers
        .push(("Authorization".into(), "caller-secret".into()));
    let said = across(
        "127.0.0.1",
        "let r = await get('/closed'); console.log('closed', r[0], r[1]);
         r = await get('/open'); console.log('open', r[0], r[1], r[3].get('x-shown'), r[3].get('x-secret'), /^origin:http/m.test(r[2]), r[2].includes('caller-secret'));
         r = await get('/open', {credentials: 'include'}); console.log('wildcard', r[0]);
         r = await get('/mine', {credentials: 'include'}); console.log('mine', r[0], r[3].get('set-cookie'));
         const cookie = r => /^cookie:.*/m.exec(r[2])?.[0];
         r = await get('/mine', {credentials: 'include'}); console.log('again', cookie(r));
         r = await get('/mine'); console.log('without', cookie(r));
         r = await get('/closed', {mode: 'no-cors', method: 'POST', body: 'x', headers: {'X-A': '1'}}); console.log('blind', r[0], r[1], '[' + r[2] + ']');
         r = await get('/open', {mode: 'same-origin'}); console.log('strict', r[0]);
         const xhr = new XMLHttpRequest(); xhr.open('GET', API + '/open');
         xhr.onload = () => console.log('xhr', xhr.status, xhr.getResponseHeader('X-Shown'), xhr.getAllResponseHeaders().includes('secret')); xhr.send();
         const no = new XMLHttpRequest(); no.open('GET', API + '/closed');
         no.onerror = () => console.log('xhr closed', no.status, '[' + no.responseText + ']'); no.send();",
        &options,
    );
    for line in [
        "closed failed Failed to fetch",
        "open 200 cors yes null true false",
        "wildcard failed",
        "mine 200 null",
        // One host is one site, whatever its port.
        "again cookie:api=1",
        "without undefined",
        "blind 0 opaque []",
        "strict failed",
        "xhr 200 yes false",
        "xhr closed 0 []",
    ] {
        assert!(said.lines().any(|own| own == line), "{line}: {said}");
    }
    assert!(said.contains("no Access-Control-Allow-Origin header"));
}

#[test]
fn unusual_requests_ask_first() {
    let said = across(
        "127.0.0.1",
        "const json = {method: 'PUT', body: '{}', headers: {'Content-Type': 'application/json'}};
         let r = await get('/orders', json); console.log('put', r[0], r[2].split(' ')[0], r[2].split('\\n\\n')[1]);
         r = await get('/orders', {...json, method: 'DELETE'}); console.log('delete', r[0]);
         r = await get('/orders', {headers: {'X-Token': 'a'}}); console.log('token', r[0]);
         r = await get('/open', json); console.log('unasked', r[0]);",
        &Options::default(),
    );
    for line in [
        "put 200 PUT {}",
        "delete failed",
        "token failed",
        "unasked failed",
    ] {
        assert!(said.lines().any(|own| own == line), "{line}: {said}");
    }
    assert!(said.contains("method DELETE is not allowed"), "{said}");
    assert!(said.contains("header x-token is not allowed"), "{said}");
}

#[test]
fn a_refused_preflight_keeps_the_request_from_being_sent() {
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut buffer = [0; 4096];
            let read = stream.read(&mut buffer).unwrap();
            let head = String::from_utf8_lossy(&buffer[..read]).to_lowercase();
            log.lock().unwrap().push(head);
            let _ = stream.write_all(b"HTTP/1.1 403 No\r\nContent-Length: 0\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: *\r\nConnection: close\r\n\r\n");
        }
    });
    let net = Net::new();
    let site = net.server(vec![(
        "/",
        page(&format!(
            "document.cookie = 'mine=1'; fetch('http://127.0.0.1:{port}/', {{method: 'DELETE', credentials: 'include'}}).catch(() => console.log('refused'))"
        )),
    )]);
    let said = said(&net.load(&site.url("/")));
    assert!(said.contains("refused"), "{said}");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(seen[0].starts_with("options / "));
    assert!(seen[0].contains("access-control-request-method: delete"));
    assert!(!seen[0].contains("cookie:"));
}

#[test]
fn another_site_does_not_get_cookies_it_was_not_meant_to() {
    // `localhost` and `127.0.0.1` are the same machine and different sites.
    let said = across(
        "localhost",
        "for (let i = 0; i < 2; i++) {
           const r = await get('/mine', {credentials: 'include'});
           console.log(r[0], /^cookie:/m.test(r[2]));
         }",
        &Options::default(),
    );
    assert_eq!(said.matches("200 false").count(), 2, "{said}");
}

#[test]
fn a_blob_url_is_answered_from_what_the_page_holds() {
    let net = Net::new();
    let server = net.server(vec![(
        "/",
        page(
            r#"(async () => {
              const made = (parts, type) => URL.createObjectURL(new Blob(parts, type ? {type} : {}));
              const fails = ask => ask.then(() => 'answered', error => error.name + ': ' + error.message);
              // What a script element says of how its load ended.
              const settled = async (script, name) => {
                await new Promise(resolve => {
                  script.onload = script.onerror = event => { console.log(name + ' ' + event.type); resolve(); };
                  document.head.append(script);
                });
              };
              const script = (code, type) => {
                const element = document.createElement('script');
                if (type) element.type = type;
                element.src = made([code], 'text/javascript');
                return element;
              };
              const url = made(['{"n":1}'], 'application/json');
              console.log('made ' + /^blob:http:\/\/127\.0\.0\.1:\d+\/[0-9a-f-]{36}$/.test(url));
              const response = await fetch(url);
              console.log('fetch ' + [response.status, response.type, response.url === url, response.headers.get('content-type'),
                response.headers.get('content-length'), await response.text()].join(' '));
              // Looked up as the request is made: revoked after that, it still answers.
              const late = made(['late']);
              const asked = fetch(late);
              URL.revokeObjectURL(late);
              console.log('late ' + await (await asked).text());
              // One that was revoked, or was never made, is a network error.
              URL.revokeObjectURL(url);
              console.log('revoked ' + await fails(fetch(url)));
              console.log('never ' + await fails(fetch(url.slice(0, -1) + (url.endsWith('0') ? '1' : '0'))));
              console.log('other ' + await fails(fetch('blob:https://elsewhere.test/' + url.split('/').pop())));
              // `fetch` is not the only one to read one.
              await new Promise(resolve => {
                const xhr = new XMLHttpRequest();
                xhr.open('GET', made(['<i>hi</i>'], 'text/html'));
                xhr.onload = () => { console.log('xhr ' + [xhr.status, xhr.getResponseHeader('content-type'), xhr.responseText].join(' ')); resolve(); };
                xhr.onerror = () => { console.log('xhr failed'); resolve(); };
                xhr.send();
              });
              await settled(script("console.log('classic ran')"), 'classic');
              const dependency = made(['export const n = 4;'], 'text/javascript');
              await settled(script(`import {n} from '${dependency}'; console.log('module ran', n);`, 'module'), 'module');
              const imported = await import(made(['export default 7;'], 'text/javascript'));
              console.log('imported ' + imported.default);
              // A module that does not say it is JavaScript does not run, nor does a revoked
              // script, nor one of a type a browser refuses outright.
              const untyped = document.createElement('script');
              untyped.type = 'module';
              untyped.src = made(['console.log("never")']);
              await settled(untyped, 'untyped');
              const revoked = script('console.log("never")');
              URL.revokeObjectURL(revoked.src);
              await settled(revoked, 'revoked script');
              const json = document.createElement('script');
              json.src = made(['1'], 'application/json');
              await settled(json, 'json');
            })()"#,
        ),
    )]);
    let outcome = net.load(&server.url("/"));
    let said = said(&outcome);
    for line in [
        "made true",
        "fetch 200 basic true application/json 7 {\"n\":1}",
        "late late",
        "revoked TypeError: Failed to fetch",
        "never TypeError: Failed to fetch",
        "other TypeError: Failed to fetch",
        "xhr 200 text/html <i>hi</i>",
        "classic ran",
        "classic load",
        "module ran 4",
        "module load",
        "imported 7",
        "untyped error",
        "revoked script error",
        "json error",
    ] {
        assert!(said.lines().any(|own| own == line), "{line}:\n{said}");
    }
    // Why each failure, as the network layer says it.
    for part in [
        " net::ERR_FILE_NOT_FOUND",
        "net::ERR_FILE_NOT_FOUND fetching blob:",
        "Expected JavaScript MIME type for module blob:",
        "refused to execute blob:",
        ": its MIME type (application/json) is not executable",
    ] {
        assert!(said.contains(part), "{part}:\n{said}");
    }
    // The three requests, and the one script, that found nothing.
    assert_eq!(said.matches("net::ERR_FILE_NOT_FOUND").count(), 4, "{said}");
    // None of the three that may not run did.
    assert!(!said.lines().any(|line| line == "never"), "{said}");
}
