//! Forms as a person sends them: typed into, clicked, and answered.

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use stint_testing::{FixtureServer, Route};

const LOGIN: &str = r#"<title>Sign in</title>
<form id="f" method="post" action="/echo?from=form">
  <input type="hidden" name="token" value="a b&c">
  <input name="user" required>
  <input name="password" type="password" required>
  <label id="keep">Stay <input type="checkbox" name="stay"></label>
  <input type="radio" name="kind" value="tea" checked><input type="radio" name="kind" value="coffee" id="coffee">
  <select name="size"><option>S</option><option value="l" selected>Large</option></select>
  <textarea name="note">one
two</textarea>
  <input name="off" value="x" disabled><input value="no name">
  <button name="go" value="cancel" id="cancel" formnovalidate formmethod="get" formaction="/echo">Cancel</button>
  <button name="go" value="in" id="in">Sign in</button>
</form>
<input form="f" name="outside" value="é">"#;

/// Run `calls` in one tab and return what each answered.
fn session(server: &FixtureServer, start: &str, calls: &[(&str, Value)]) -> Vec<String> {
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_stint"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = mcp.stdin.take().unwrap();
    let first = [("navigate", json!({"url":server.url(start)}))];
    for (name, arguments) in first.iter().chain(calls) {
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}});
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    String::from_utf8(mcp.wait_with_output().unwrap().stdout)
        .unwrap()
        .lines()
        .skip(1)
        .map(|line| {
            let answer: Value = serde_json::from_str(line).unwrap();
            answer["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn serve(routes: Vec<(&'static str, Route)>) -> (tokio::runtime::Runtime, FixtureServer) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = runtime.block_on(FixtureServer::start(routes)).unwrap();
    (runtime, server)
}

fn click(selector: &str) -> (&'static str, Value) {
    ("click", json!({"selector":selector}))
}

fn fill(selector: &str, value: &str) -> (&'static str, Value) {
    ("fill", json!({"selector":selector,"value":value}))
}

fn read() -> (&'static str, Value) {
    ("evaluate", json!({"script":"document.body.textContent"}))
}

#[test]
fn a_clicked_form_posts_what_a_browser_would() {
    let (_runtime, server) = serve(vec![
        ("/login", Route::html(LOGIN)),
        ("/echo", Route::EchoRequest),
    ]);
    let said = session(
        &server,
        "/login",
        &[
            fill("[name=user]", "tea fan"),
            click("#in"),
            fill("[name=password]", "p&=ß"),
            click("#keep"),
            click("#coffee"),
            click("#in"),
            read(),
        ],
    );
    assert!(said[1].contains("\"password\""), "{}", said[1]);
    assert!(said[5].contains("/echo?from=form"), "{}", said[5]);
    let sent: String = serde_json::from_str(&said[6]).unwrap();
    assert!(sent.starts_with("POST /echo?from=form\n"), "{sent}");
    let origin = server.url("");
    let origin = origin.trim_end_matches('/');
    for header in [
        "content-type:application/x-www-form-urlencoded".to_owned(),
        format!("origin:{origin}"),
        format!("referer:{origin}/login"),
        "sec-fetch-site:same-origin".to_owned(),
    ] {
        assert!(sent.contains(&header), "{header}: {sent}");
    }
    assert!(
        sent.ends_with(
            "\n\ntoken=a+b%26c&user=tea+fan&password=p%26%3D%C3%9F&stay=on&kind=coffee\
             &size=l&note=one%0D%0Atwo&go=in&outside=%C3%A9"
        ),
        "{sent}"
    );
}

#[test]
fn a_button_can_send_the_form_elsewhere_with_get() {
    let (_runtime, server) = serve(vec![
        ("/login", Route::html(LOGIN)),
        ("/echo", Route::EchoRequest),
    ]);
    let said = session(&server, "/login", &[click("#cancel"), read()]);
    assert!(said[1].contains("GET /echo?token=a+b%26c&user=&password=&kind=tea"));
    assert!(said[1].contains("go=cancel"), "{}", said[1]);
}

#[test]
fn a_login_is_kept_and_redirects_become_gets() {
    let (_runtime, server) = serve(vec![
        (
            "/login",
            Route::html(
                r#"<form method=post action=/enter><input name=a><button>Go</button></form>"#,
            ),
        ),
        (
            "/enter",
            Route::SetCookie {
                cookie: "session=demo; HttpOnly; Path=/".into(),
            },
        ),
        (
            "/moved",
            Route::Redirect {
                location: "/echo".into(),
                status: 302,
            },
        ),
        (
            "/hop",
            Route::html(
                r#"<form method=post action=/moved><input name=a value=1><button>Go</button></form>"#,
            ),
        ),
        ("/echo", Route::EchoRequest),
    ]);
    let hop = json!({"url":server.url("/hop")});
    let said = session(
        &server,
        "/login",
        &[click("button"), ("navigate", hop), click("button"), read()],
    );
    assert!(said[3].contains("GET /echo"), "{}", said[3]);
    assert!(said[3].contains("cookie:session=demo"), "{}", said[3]);
    assert!(!said[3].contains("content-type:"), "{}", said[3]);
}

#[test]
fn a_page_can_handle_its_form_itself_or_send_it_from_a_script() {
    let (_runtime, server) = serve(vec![
        (
            "/own",
            Route::html(
                r#"<form action=/echo><input name=q value=1><button name=b>Go</button></form><script>
                const form = document.forms?.[0] ?? document.querySelector('form');
                form.addEventListener('submit', event => {
                  event.preventDefault();
                  document.title = 'mine ' + event.submitter.name + ' ' + event.target.elements.q.value;
                });</script>"#,
            ),
        ),
        (
            "/later",
            Route::html(
                r#"<form method=post enctype=multipart/form-data action=/echo><input name='a"b' value=1></form>
                <button type=button onclick="Promise.resolve().then(() => document.querySelector('form').submit())">Go</button>"#,
            ),
        ),
        ("/echo", Route::EchoRequest),
    ]);
    let title = ("evaluate", json!({"script":"document.title"}));
    let said = session(&server, "/own", &[click("button"), title]);
    assert_eq!(said, ["ok", "\"mine b 1\""]);
    let said = session(&server, "/later", &[click("button"), read()]);
    let sent: String = serde_json::from_str(&said[1]).unwrap();
    assert!(sent.contains("content-type:multipart/form-data; boundary=----StintForm"));
    assert!(sent.contains("form-data; name=\"a%22b\"\n\n1\n"), "{sent}");
}

/// The tab's cookies go with a form, so a page must not send one to another
/// site without the person's hand.
#[test]
fn a_script_cannot_send_a_form_to_another_site() {
    let (_other, elsewhere) = serve(vec![("/echo", Route::EchoRequest)]);
    let page = format!(
        "<form method=post action=\"{}\"><input name=a value=1><button>Go</button></form>",
        elsewhere.url("/echo")
    );
    let (_runtime, server) = serve(vec![("/", Route::html(&page))]);
    let script = json!({"script":"document.querySelector('form').submit()"});
    let said = session(
        &server,
        "/",
        &[("evaluate", script), click("button"), read()],
    );
    assert!(
        said[0].contains("a script tried to submit it"),
        "{}",
        said[0]
    );
    assert!(said[2].contains("POST /echo"), "{}", said[2]);
    assert!(said[2].contains("sec-fetch-site:cross-site"), "{}", said[2]);
}

#[test]
fn link_activation_respects_cancellation_and_nested_targets() {
    let (_runtime, server) = serve(vec![
        (
            "/",
            Route::html(
                r#"<a href="/other" id="cancel">stay</a><a href="/next"><span>go</span></a>
        <script>document.querySelector('#cancel').addEventListener('click',e=>e.preventDefault())</script>"#,
            ),
        ),
        ("/next", Route::html("<body>arrived</body>")),
    ]);
    let said = session(&server, "/", &[click("#cancel"), click("span"), read()]);
    assert_eq!(said[0], "ok", "{said:?}");
    assert!(said[1].contains("/next"), "{said:?}");
    assert_eq!(said[2], r#""arrived""#);
}

#[test]
fn selected_files_reach_formdata_and_multipart_navigation() {
    let (_runtime, server) = serve(vec![
        (
            "/",
            Route::html(
                r#"<form action="/echo" method="post" enctype="multipart/form-data">
        <input type="file" name="docs" multiple required><button>go</button></form>"#,
            ),
        ),
        ("/echo", Route::EchoRequest),
    ]);
    let said = session(
        &server,
        "/",
        &[
            (
                "set_files",
                json!({"selector":"input","files":[{"name":"a.txt","type":"text/plain","base64":"aGVsbG8="},{"name":"b.txt","base64":"d29ybGQ="}]}),
            ),
            (
                "evaluate",
                json!({"script":"new FormData(document.querySelector('form')).getAll('docs').map(f=>[f.name,f.size])"}),
            ),
            click("button"),
            read(),
        ],
    );
    assert_eq!(said[1], r#"[["a.txt",5],["b.txt",5]]"#, "{said:?}");
    let sent: String = serde_json::from_str(&said[3]).unwrap();
    for part in [
        "POST /echo",
        "multipart/form-data; boundary=",
        "filename=\"a.txt\"",
        "text/plain",
        "hello",
        "filename=\"b.txt\"",
        "world",
    ] {
        assert!(sent.contains(part), "{part} missing from {said:?}");
    }
}
