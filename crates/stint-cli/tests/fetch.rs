//! The `stint fetch` command, run the way a user runs it: the binary, a
//! local server, and what comes out.

use std::process::{Command, Output};

use serde_json::Value;
use stint_testing::{FixtureServer, Route};

/// The binary under test.
const STINT: &str = env!("CARGO_BIN_EXE_stint");

/// A page that says on the console who it is told is looking at it, and
/// echoes the request's headers as its text.
const ECHO: &str = "/echo";

/// A runtime for the fixture server.
struct Pages {
    runtime: tokio::runtime::Runtime,
}

impl Pages {
    fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        Self { runtime }
    }

    fn server(&self, routes: Vec<(&str, Route)>) -> FixtureServer {
        self.runtime
            .block_on(FixtureServer::start(routes))
            .expect("the fixture server")
    }
}

/// Run `stint` with these arguments.
fn stint(args: &[&str]) -> Output {
    Command::new(STINT)
        .args(args)
        .output()
        .expect("the stint binary runs")
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap_or(-1)
}

/// A server with a page its scripts change, and the echo route.
fn changing() -> (Pages, FixtureServer) {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/page",
            Route::html(
                r#"<body><h1 id="title">Before</h1><p>kept</p>
<script>document.getElementById("title").textContent = "After"; console.log("changed")</script>
<script src="/late.js"></script></body>"#,
            ),
        ),
        (
            "/late.js",
            Route::script(
                r#"var p = document.createElement("p"); p.textContent = "inserted"; document.body.appendChild(p);"#,
            ),
        ),
        (
            "/timed",
            Route::html(r#"<body><script>setTimeout(() => { document.body.dataset.done = "yes"; }, 50);</script></body>"#),
        ),
        (
            "/loop",
            Route::html(r#"<body><p>before</p><script>for (;;) {}</script></body>"#),
        ),
        (ECHO, Route::EchoHeaders),
    ]);
    (pages, server)
}

#[test]
fn prints_the_text_scripts_leave_behind() {
    let (_pages, server) = changing();
    let output = stint(&["fetch", &server.url("/page")]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert_eq!(text(&output), "After\nkept\ninserted\n");
    assert!(err(&output).is_empty(), "{}", err(&output));
}

#[test]
fn dumps_the_document_as_html() {
    let (_pages, server) = changing();
    let output = stint(&["fetch", "--dump", "html", &server.url("/page")]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    let html = text(&output);
    assert!(html.starts_with("<html>"), "{html}");
    assert!(html.contains(r#"<h1 id="title">After</h1>"#), "{html}");
    assert!(html.contains("<p>inserted</p>"), "{html}");
    assert!(html.ends_with("</html>\n"), "{html}");
}

#[test]
fn the_console_goes_to_stderr_and_nothing_to_stdout() {
    let (_pages, server) = changing();
    let output = stint(&["fetch", "--dump", "none", "--console", &server.url("/page")]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert_eq!(text(&output), "");
    assert_eq!(err(&output), "[log] changed\n");
}

#[test]
fn json_is_one_object_a_page() {
    let (_pages, server) = changing();
    let output = stint(&[
        "fetch",
        "--json",
        "--dump",
        "html",
        &server.url("/page"),
        &format!("{}{}", server.base(), "/missing"),
    ]);
    // A 404 is still a page: only a load that could not happen fails.
    assert_eq!(code(&output), 0, "{}", err(&output));
    let out = text(&output);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert!(
        err(&output).is_empty(),
        "the report says it all: {}",
        err(&output)
    );

    let page: Value = serde_json::from_str(lines[0]).expect("a JSON object");
    assert_eq!(page["url"], server.url("/page").as_str());
    assert_eq!(page["status"], 200);
    assert_eq!(page["mime"], "text/html");
    assert_eq!(page["state"], "loaded");
    assert_eq!(page["error"], Value::Null);
    assert_eq!(page["scripts"], 2);
    assert_eq!(page["console"][0]["level"], "log");
    assert_eq!(page["console"][0]["text"], "changed");
    assert!(
        page["html"]
            .as_str()
            .is_some_and(|html| html.contains("<p>inserted</p>"))
    );
    assert!(page.get("text").is_none());
    let timings = &page["timings"];
    assert!(
        timings["response_ms"].is_u64() && timings["load_ms"].is_u64(),
        "{timings}"
    );

    let missing: Value = serde_json::from_str(lines[1]).expect("a JSON object");
    assert_eq!(
        missing["url"],
        format!("{}/missing", server.base()).as_str()
    );
    assert_eq!(missing["status"], 404);
    assert_eq!(missing["state"], "loaded");
    assert!(
        missing["console"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["level"] == "error"
                && entry["text"].as_str().unwrap().contains("404"))
    );
}

#[test]
fn a_load_that_cannot_start_exits_unhappily_and_says_why() {
    // A port that was listening a moment ago, and is not any more.
    let address = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let url = format!("http://{address}/page");
    let output = stint(&["fetch", &url]);
    assert_eq!(code(&output), 1);
    assert_eq!(text(&output), "");
    assert!(
        err(&output).starts_with("stint: http://"),
        "{}",
        err(&output)
    );

    let output = stint(&["fetch", "--json", &url]);
    assert_eq!(code(&output), 1);
    let report: Value = serde_json::from_str(&text(&output)).expect("a JSON object");
    assert_eq!(report["state"], "failed");
    assert_eq!(report["status"], Value::Null);
    assert!(
        report["error"]
            .as_str()
            .is_some_and(|error| !error.is_empty())
    );
}

#[test]
fn scripts_and_timers_can_be_switched_off() {
    let (_pages, server) = changing();
    let output = stint(&["fetch", "--no-scripts", &server.url("/page")]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert_eq!(text(&output), "Before\nkept\n");

    let output = stint(&["fetch", "--no-timers", &server.url("/timed")]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    let plain = stint(&["fetch", "--dump", "none", "--json", &server.url("/timed")]);
    let report: Value = serde_json::from_str(&text(&plain)).expect("a JSON object");
    assert_eq!(report["timers"], 0);
}

#[test]
fn settle_lets_timers_finish() {
    let (_pages, server) = changing();
    let at_once = stint(&["fetch", "--dump", "html", &server.url("/timed")]);
    assert!(!text(&at_once).contains("data-done"), "{}", text(&at_once));
    let settled = stint(&[
        "fetch",
        "--dump",
        "html",
        "--settle",
        "500",
        &server.url("/timed"),
    ]);
    assert_eq!(code(&settled), 0, "{}", err(&settled));
    assert!(
        text(&settled).contains(r#"data-done="yes""#),
        "{}",
        text(&settled)
    );
}

#[test]
fn identity_flags_reach_the_page() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/who",
        Route::html(
            r#"<body><script>console.log(navigator.userAgent, navigator.platform, navigator.language)</script></body>"#,
        ),
    )]);
    let output = stint(&[
        "fetch",
        "--dump",
        "none",
        "--console",
        "--user-agent",
        "Stint/1.0 (test)",
        "--platform",
        "linux",
        "--language",
        "fr-FR,fr;q=0.9",
        &server.url("/who"),
    ]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert_eq!(text(&output), "");
    assert_eq!(err(&output), "[log] Stint/1.0 (test) Linux x86_64 fr-FR\n");

    // With nothing said, the honest identity and this machine's platform.
    let output = stint(&["fetch", "--dump", "none", "--console", &server.url("/who")]);
    let line = err(&output);
    assert!(
        line.starts_with(&format!("[log] Stint/{} ", stint_core::VERSION)),
        "{line}"
    );
    assert!(line.ends_with(" en-US\n"), "{line}");
}

#[test]
fn a_header_flag_is_sent_with_the_request() {
    let pages = Pages::new();
    let server = pages.server(vec![(ECHO, Route::EchoHeaders)]);
    let output = stint(&[
        "fetch",
        "--header",
        "X-Probe: yes",
        "--user-agent",
        "Stint/probe",
        &server.url(ECHO),
    ]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    let text = text(&output);
    assert!(text.contains("x-probe:yes\n"), "{text}");
    assert!(text.contains("user-agent:Stint/probe\n"), "{text}");
    assert!(text.contains("accept-language:en-US,en;q=0.9\n"), "{text}");

    let output = stint(&["fetch", "--header", "X-Probe", &server.url(ECHO)]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("--header wants"), "{}", err(&output));
}

#[test]
fn a_runaway_script_is_cut_off_and_reported() {
    let (_pages, server) = changing();
    let output = stint(&[
        "fetch",
        "--json",
        "--dump",
        "text",
        "--script-timeout",
        "0.1",
        &server.url("/loop"),
    ]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    let report: Value = serde_json::from_str(&text(&output)).expect("a JSON object");
    assert_eq!(report["state"], "script-limit");
    assert_eq!(report["scripts"], 1);
    assert_eq!(report["text"], "before\n");
    assert!(
        report["error"]
            .as_str()
            .is_some_and(|error| error.starts_with("Stopped: a script ran past the 100 ms"))
    );
}

#[test]
fn waits_for_what_a_page_adds_and_says_when_it_never_comes() {
    let (_pages, server) = changing();
    let url = server.url("/timed");
    for wait in [
        ["--wait-selector", "body[data-done]"],
        ["--wait-script", "document.body.dataset.done === 'yes'"],
    ] {
        let output = stint(&["fetch", "--dump", "html", wait[0], wait[1], &url]);
        assert_eq!(code(&output), 0, "{}", err(&output));
        assert!(text(&output).contains("data-done"), "{}", text(&output));
    }
    let output = stint(&["fetch", "--wait-selector", "#never", &url]);
    assert_eq!(code(&output), 1);
    assert!(err(&output).contains("waited in vain"), "{}", err(&output));
}

#[test]
fn a_selector_narrows_what_is_printed() {
    let (_pages, server) = changing();
    let url = server.url("/page");
    let output = stint(&["fetch", "--selector", "p", &url]);
    assert_eq!(text(&output), "kept\ninserted\n", "{}", err(&output));
    let output = stint(&["fetch", "--selector", "h1", "--dump", "html", &url]);
    assert_eq!(text(&output), "<h1 id=\"title\">After</h1>\n");
    assert_eq!(code(&stint(&["fetch", "--selector", "#none", &url])), 1);
    assert_eq!(code(&stint(&["fetch", "--selector", "<<", &url])), 2);
}

#[test]
fn selected_text_keeps_words_apart_and_the_lines_of_code() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/",
        Route::html(
            "<main><p>a<b>b</b></p><p>c<br>d</p><ul><li>e<li>f</ul></main><pre>x\ty\n  z\n</pre>",
        ),
    )]);
    let read = |css: &str| text(&stint(&["fetch", "--selector", css, &server.url("/")]));
    assert_eq!(read("main"), "ab c d e f\n");
    assert_eq!(read("pre"), "x\ty\n  z\n");
}

#[test]
fn injected_scripts_run_before_the_page() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/",
        Route::html("<body><script>console.log(window.first, window.second)</script>"),
    )]);
    let kept = tempfile::tempdir().unwrap();
    let file = kept.path().join("first.js");
    std::fs::write(&file, "window.first = 1").unwrap();
    let output = stint(&[
        "fetch",
        "--dump",
        "none",
        "--console",
        "--inject-script-file",
        file.to_str().unwrap(),
        "--inject-script",
        "window.second = first + 1",
        &server.url("/"),
    ]);
    assert_eq!(err(&output), "[log] 1 2\n");
}

#[test]
fn cookies_are_kept_from_one_run_to_the_next() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/set",
            Route::html("<body><script>document.cookie = 'seen=1; Max-Age=600'</script>"),
        ),
        (ECHO, Route::EchoHeaders),
    ]);
    let kept = tempfile::tempdir().unwrap();
    let jar = kept.path().join("jar.json");
    let jar = jar.to_str().unwrap();
    let output = stint(&["fetch", "--cookie-jar", jar, &server.url("/set")]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(jar).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let output = stint(&["fetch", "--cookie", jar, &server.url(ECHO)]);
    assert!(
        text(&output).contains("cookie:seen=1\n"),
        "{}",
        text(&output)
    );
    let output = stint(&["fetch", "--cookie", "/no/such/file", &server.url(ECHO)]);
    assert_eq!(code(&output), 2);
}

#[test]
fn blocked_addresses_are_not_asked_for() {
    let (_pages, server) = changing();
    let url = server.url("/page");
    let output = stint(&["fetch", "--block-urls", "*/late.js", &url]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert_eq!(text(&output), "After\nkept\n");
    let output = stint(&["fetch", "--block-urls", "*/page", &url]);
    assert_eq!(code(&output), 1);
    assert!(err(&output).contains("blocked"), "{}", err(&output));
}

#[test]
fn an_http_error_can_fail_the_command() {
    let (_pages, server) = changing();
    let missing = format!("{}/missing", server.base());
    assert_eq!(code(&stint(&["fetch", &missing])), 0);
    let flag = "--fail-on-http-error";
    assert_eq!(code(&stint(&["fetch", flag, &missing])), 22);
    assert_eq!(code(&stint(&["fetch", flag, &server.url("/page")])), 0);
}

#[test]
fn dumps_markdown_and_data() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/",
        Route::html(
            "<title>T</title><meta name=description content=D><h1>Head</h1>\
             <p>one <b>two</b> <a href=/x>x</a></p><ul><li aria-hidden=true></li><li>a<ul><li>b</ul></ul>\
             <table><tr><th>c<th>d<tr><td>1<td>2</table>",
        ),
    )]);
    let url = server.url("/");
    let read = |dump: &str| text(&stint(&["fetch", "--dump", dump, &url]));
    assert_eq!(
        read("markdown"),
        format!(
            "# Head\n\none **two** [x]({}/x)\n\n- a\n  - b\n\n| c | d |\n| --- | --- |\n| 1 | 2 |\n",
            server.base()
        )
    );
    let data = |dump: &str| -> Value { serde_json::from_str(&read(dump)).expect("JSON") };
    assert_eq!(data("structured")["meta"]["description"], "D");
    assert_eq!(data("links")[0]["text"], "x");
    assert_eq!(data("tables")[0][1][1], "2");
}

#[test]
fn bad_arguments_are_refused() {
    let output = stint(&[]);
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("fetch"), "{}", err(&output));

    let output = stint(&["fetch", "--timeout", "0", "http://127.0.0.1:1/"]);
    assert_eq!(code(&output), 2);
    assert!(
        err(&output).contains("--timeout must be more than zero"),
        "{}",
        err(&output)
    );

    let output = stint(&["fetch", "--dump", "postscript", "http://127.0.0.1:1/"]);
    assert_eq!(code(&output), 2);
}

#[test]
fn help_and_version_speak_for_themselves() {
    let help = stint(&["fetch", "--help"]);
    assert_eq!(code(&help), 0);
    for flag in [
        "--dump",
        "--json",
        "--console",
        "--user-agent",
        "--browser",
        "--proxy",
        "--settle",
    ] {
        assert!(text(&help).contains(flag), "{flag}");
    }
    let version = stint(&["--version"]);
    assert_eq!(code(&version), 0);
    let version = text(&version);
    assert!(
        version.starts_with(&format!("stint {} ", stint_core::VERSION)),
        "{version}"
    );
    assert!(version.contains("v8 "), "{version}");
}

#[test]
fn http_failure_is_visible_without_polluting_the_dump() {
    let pages = Pages::new();
    let server = pages.server(vec![("/", Route::status(403, "Unavailable"))]);
    let output = stint(&["fetch", &server.url("/")]);
    assert_eq!(code(&output), 0);
    assert_eq!(text(&output), "Unavailable\n");
    assert!(err(&output).contains("HTTP 403"));
}

#[test]
fn stream_reports_each_page_before_eof() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let (_pages, server) = changing();
    let mut child = Command::new(STINT)
        .args(["fetch", "--stdin", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    for path in ["/page", ECHO] {
        let url = server.url(path);
        writeln!(input, "{url}").unwrap();
        let report: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(report["url"], url);
        assert_eq!(report["status"], 200);
    }
    drop(input);
    assert!(child.wait().unwrap().success());
    assert!(!stint(&["fetch", "--stdin"]).status.success());
}

#[test]
fn frames_are_shown_when_asked_for() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/page",
            Route::html(r#"<body><h1>Top</h1><iframe src="/child"></iframe><p>After</p></body>"#),
        ),
        ("/child", Route::html("<body><h2>Child</h2></body>")),
    ]);
    // Off, an `iframe` is an empty element and its document is not asked for.
    let without = stint(&["fetch", "--dump", "none", "--json", &server.url("/page")]);
    let report: Value = serde_json::from_str(&text(&without)).expect("a JSON object");
    assert_eq!(report["frames"], Value::Null);
    let plain = stint(&["fetch", &server.url("/page")]);
    assert_eq!(text(&plain), "Top\nAfter\n");

    let output = stint(&["fetch", "--frames", &server.url("/page")]);
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert_eq!(text(&output), "Top\nChild\nAfter\n");
    let with = stint(&[
        "fetch",
        "--frames",
        "--dump",
        "none",
        "--json",
        &server.url("/page"),
    ]);
    let report: Value = serde_json::from_str(&text(&with)).expect("a JSON object");
    assert_eq!(report["frames"], serde_json::json!([server.url("/child")]));

    // The same from a page kept live, as the service commands read it.
    let queried = stint(&[
        "query",
        "--frames",
        "--format",
        "text",
        &server.url("/page"),
    ]);
    assert_eq!(code(&queried), 0, "{}", err(&queried));
    assert_eq!(text(&queried), "Top\nChild\nAfter\n\n");
    let html = stint(&[
        "query",
        "--frames",
        "--format",
        "html",
        &server.url("/page"),
    ]);
    assert!(
        text(&html).contains("<iframe src=\"/child\"><h2>Child</h2></iframe>"),
        "{}",
        text(&html)
    );
}

#[test]
fn a_map_lists_each_address_of_the_same_site_once() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/dir/page",
        Route::html(
            "<a href=/one>1</a><a href='/one#part'>1 again</a><a href=two?q=1>2</a>
             <a href=https://other.test/>other</a><a href=mailto:a@b.test>mail</a>
             <a href='http://['>broken</a><a>none</a>",
        ),
    )]);
    let mapped = stint(&["query", "--format", "map", &server.url("/dir/page")]);
    assert_eq!(code(&mapped), 0, "{}", err(&mapped));
    let found: Value = serde_json::from_str(&text(&mapped)).expect("a JSON list");
    assert_eq!(
        found,
        serde_json::json!([server.url("/one"), server.url("/dir/two?q=1")])
    );
}

#[test]
fn a_map_adds_what_sitemaps_list_and_runs_scripts_only_if_it_must() {
    let made = "<script>document.body.append(Object.assign(document.createElement('a'),{href:'/made'}))</script>";
    let links: String = (0..10).map(|n| format!("<a href=/{n}>{n}</a>")).collect();
    let xml = |body: &'static str| {
        // Addresses in a sitemap are whole ones.
        Route::answer(move |_, headers, _| {
            let host = headers.iter().find(|(name, _)| name == "host");
            let base = format!("http://{}", host.unwrap().1);
            (200, body.replace("BASE", &base))
        })
    };
    let pages = Pages::new();
    let server = pages.server(vec![
        ("/full", Route::html(&format!("<body>{links}{made}"))),
        ("/shell", Route::html(&format!("<body>{made}"))),
        ("/robots.txt", Route::text("text/plain", "Sitemap: /index.xml\n")),
        (
            "/index.xml",
            xml("<sitemapindex><sitemap><loc>BASE/one.xml</loc></sitemap><sitemap><loc>BASE/gone.xml</loc></sitemap></sitemapindex>"),
        ),
        (
            "/one.xml",
            xml("<urlset><url><loc>BASE/1</loc></url><url><loc>BASE/listed</loc></url><url><loc>https://other.test/</loc></url></urlset>"),
        ),
    ]);
    let map = |which: &str, path: &str| -> Vec<String> {
        let mapped = stint(&[
            "query",
            "--format",
            "map",
            "--sitemap",
            which,
            &server.url(path),
        ]);
        assert_eq!(code(&mapped), 0, "{}", err(&mapped));
        let found: Vec<String> = serde_json::from_str(&text(&mapped)).expect("a JSON list");
        let base = server.url("/");
        found.iter().map(|url| url.replace(&base, "")).collect()
    };
    let own: Vec<String> = (0..10).map(|n| n.to_string()).collect();
    let and = |more: &str| [own.clone(), vec![more.to_owned()]].concat();
    assert_eq!(map("include", "/full"), and("listed"));
    assert_eq!(map("skip", "/full"), and("made"));
    assert_eq!(map("only", "/full"), ["1", "listed"]);
    assert_eq!(map("include", "/shell"), ["made", "1", "listed"]);

    // A site that lists nothing.
    let bare = pages.server(vec![(
        "/full",
        Route::html(&format!("<body>{links}{made}")),
    )]);
    let mapped = stint(&[
        "query",
        "--format",
        "map",
        "--sitemap",
        "include",
        &bare.url("/full"),
    ]);
    assert!(text(&mapped).contains("/made"), "{}", text(&mapped));

    let wrong = stint(&["query", "--sitemap", "only", &server.url("/full")]);
    assert_ne!(code(&wrong), 0);
}

#[test]
fn a_page_that_asks_for_a_human_is_a_challenge() {
    let refused = |body: &str| Route::Body {
        content_type: "text/html",
        body: body.into(),
        status: 403,
    };
    let pages = Pages::new();
    let server = pages.server(vec![
        ("/robot", refused("<h1>Are you a robot?</h1>")),
        ("/closed", refused("<h1>Forbidden</h1>")),
    ]);
    for (path, asks) in [("/robot", true), ("/closed", false)] {
        let fetched = stint(&["fetch", "--json", "--dump", "none", &server.url(path)]);
        let report: Value = serde_json::from_str(&text(&fetched)).expect("a JSON object");
        assert_eq!(report["status"], 403);
        assert_eq!(report["challenge"], asks, "{report}");
    }
}

#[test]
fn robots_txt_is_obeyed_when_asked() {
    let pages = Pages::new();
    let server = pages.server(vec![
        (
            "/robots.txt",
            Route::text("text/plain", "User-agent: *\nDisallow: /private\n"),
        ),
        ("/page", Route::html("<body><h1>Public</h1></body>")),
        ("/private", Route::html("<body><h1>Secret</h1></body>")),
    ]);
    // A browser by default: the file is not even read.
    let plain = stint(&["fetch", "--dump", "none", "--json", &server.url("/private")]);
    let report: Value = serde_json::from_str(&text(&plain)).expect("a JSON object");
    assert_eq!(report["state"], "loaded", "{report}");

    let public = stint(&["fetch", "--obey-robots", &server.url("/page")]);
    assert_eq!(code(&public), 0, "{}", err(&public));
    assert_eq!(text(&public), "Public\n");

    let refused = stint(&[
        "fetch",
        "--obey-robots",
        "--dump",
        "none",
        "--json",
        &server.url("/private"),
    ]);
    assert_eq!(code(&refused), 1, "{}", err(&refused));
    let report: Value = serde_json::from_str(&text(&refused)).expect("a JSON object");
    assert_eq!(report["state"], "failed");
    let error = report["error"].as_str().expect("why");
    assert!(error.contains("robots.txt does not allow"), "{error}");
}

#[test]
fn verification_through_an_http_proxy_is_reported() {
    let pages = Pages::new();
    let target = "http://example.invalid/check";
    let proxy = pages.server(vec![(
        target,
        Route::Body {
            content_type: "text/html",
            body: format!(
                "<html>{}<h1>Verify you are human</h1>{}",
                " ".repeat(32000),
                " ".repeat(40000)
            )
            .into_bytes(),
            status: 403,
        },
    )]);
    let output = stint(&[
        "fetch",
        "--json",
        "--fail-on-challenge",
        "--proxy",
        &proxy.url("/"),
        target,
    ]);
    assert_eq!(code(&output), 22, "{} {}", text(&output), err(&output));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], 403);
    assert_eq!(report["challenge"], true);
}

#[test]
fn verification_exit_is_optional_and_independent_of_http_errors() {
    let pages = Pages::new();
    let site = pages.server(vec![
        (
            "/check",
            Route::With {
                content_type: "text/html",
                body: vec![],
                headers: vec![("cf-mitigated", "challenge".into())],
            },
        ),
        ("/limit", Route::status(429, "Too many requests")),
    ]);
    assert_eq!(code(&stint(&["fetch", &site.url("/check")])), 0);
    assert_eq!(
        code(&stint(&[
            "fetch",
            "--fail-on-challenge",
            &site.url("/check")
        ])),
        22
    );
    assert_eq!(
        code(&stint(&[
            "fetch",
            "--fail-on-challenge",
            &site.url("/limit")
        ])),
        0
    );
}

#[test]
fn the_items_of_a_flex_container_do_not_run_together() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/",
        Route::html(
            "<style>nav, button { display: flex } .badge { display: inline-flex }</style>\
             <nav><a href=/d>Docs</a><a href=/t>Tutorial</a> <a href=/b>Blog</a></nav>\
             <h2 style='display: grid'><span>Title</span><a href=#x>#</a></h2>\
             <p>See <b class=badge><i>the</i><span>guide</span></b> now.</p>\
             <pre><code style='display: grid'><span>let a;</span><span>  let b;</span></code></pre>",
        ),
    )]);
    let url = server.url("/");
    let lines = "Docs\nTutorial\nBlog\nTitle\n#\nSee the guide now.\nlet a;\n  let b;\n";
    assert_eq!(text(&stint(&["fetch", "--dump", "text", &url])), lines);
    assert_eq!(text(&stint(&["query", &url])).trim_end(), lines.trim_end());
    let marked = text(&stint(&["query", "--format", "markdown", &url]));
    assert_eq!(
        marked.trim_end(),
        format!(
            "[Docs]({url}d)\n[Tutorial]({url}t)\n[Blog]({url}b)\n\n## Title [#]({url}#x)\n\n\
             See ***the* guide** now.\n\n```\nlet a;\n  let b;\n```"
        )
    );
    let chosen = text(&stint(&["query", "--selector", "nav", &url]));
    assert_eq!(chosen.trim_end(), "[\"Docs Tutorial Blog\"]");
}

#[test]
fn a_page_its_scripts_wiped_is_not_reported_as_loaded() {
    let pages = Pages::new();
    let server = pages.server(vec![(
        "/",
        Route::html(
            "<main>Words the server sent</main><script>document.body.textContent = ''; missing()</script>",
        ),
    )]);
    let url = server.url("/");
    let out = stint(&["fetch", "--json", "--dump", "text", &url]);
    assert_eq!(code(&out), 0);
    let report: serde_json::Value = serde_json::from_str(&text(&out)).expect("a report");
    assert_eq!(report["state"], "script-error");
    assert_eq!(report["script_errors"], 1);
    let why = report["error"].as_str().unwrap_or_default();
    assert!(why.contains("the text the server sent is gone"), "{why}");
    let plain = err(&stint(&["fetch", "--dump", "text", &url]));
    assert!(plain.contains("missing is not defined"), "{plain}");
    assert!(plain.contains("--no-scripts"), "{plain}");
    let kept = stint(&["fetch", "--dump", "text", "--no-scripts", &url]);
    assert_eq!(text(&kept), "Words the server sent\n");
}
