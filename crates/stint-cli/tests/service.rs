//! `stint serve`: the endpoints under `/v1/`, over HTTP as clients ask.
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use stint_testing::{FixtureServer, Route};

struct Server {
    child: Child,
    host: String,
    token: Option<&'static str>,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Answer {
    status: u16,
    head: String,
    body: Vec<u8>,
}
impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

impl Server {
    fn start(token: Option<&'static str>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_stint"));
        command.args(["serve", "--port", "0"]);
        command.env_remove("STINT_TOKEN");
        if let Some(token) = token {
            command.env("STINT_TOKEN", token);
        }
        let mut child = command.stderr(Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        let mut log = BufReader::new(child.stderr.take().unwrap());
        log.read_line(&mut line).unwrap();
        // What it says later has somewhere to go.
        std::thread::spawn(move || std::io::copy(&mut log, &mut std::io::sink()));
        let host = line.trim().rsplit('/').next().unwrap().to_owned();
        Self { child, host, token }
    }
    fn ask(&self, method: &str, path: &str, headers: &str, body: &str) -> Answer {
        let mut stream = TcpStream::connect(&self.host).unwrap();
        let token = self.token.map_or_else(String::new, |token| {
            format!("Authorization: Bearer {token}\r\n")
        });
        let host = if headers.contains("Host:") {
            String::new()
        } else {
            format!("Host: {}\r\n", self.host)
        };
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\n{host}{token}{headers}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).unwrap();
        let end = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8(answer[..end].to_vec()).unwrap();
        Answer {
            status: head.split(' ').nth(1).unwrap().parse().unwrap(),
            head,
            body: answer.split_off(end + 4),
        }
    }
    fn get(&self, route: &str) -> Answer {
        self.ask("GET", &format!("/v1/{route}"), "", "")
    }
    fn post(&self, route: &str, body: Value) -> Answer {
        self.ask("POST", &format!("/v1/{route}"), "", &body.to_string())
    }
    /// The data of a request that is carried out.
    fn data(&self, route: &str, body: Value) -> Value {
        let answer = self.post(route, body);
        assert_eq!(answer.status, 200, "{}", answer.json());
        answer.json()["data"].take()
    }
    /// The code of one that is not.
    fn refusal(&self, route: &str, body: Value) -> String {
        let answer = self.post(route, body);
        assert_ne!(answer.status, 200, "{}", answer.json());
        let error = answer.json();
        assert!(error["error"].is_string(), "{error}");
        error["code"].as_str().unwrap().to_owned()
    }
}

fn site(routes: Vec<(&'static str, Route)>) -> (tokio::runtime::Runtime, FixtureServer) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = runtime.block_on(FixtureServer::start(routes)).unwrap();
    (runtime, server)
}

#[test]
fn a_page_is_asked_for_and_waited_for_as_the_request_says() {
    let page = "<title>t</title><button>go</button><input><select><option>a<option>b</select>\
        <input type=checkbox><script src='/ad.js'></script><script>console.log('said', globalThis.early);\
        document.querySelector('button').onclick = () => setTimeout(() => {\
          document.body.append(Object.assign(document.createElement('p'), {id: 'late', textContent: 'late'}));\
        }, 60);\
        </script>";
    let (_runtime, site) = site(vec![
        ("/", Route::html(page)),
        ("/ad.js", Route::script("globalThis.ad = true")),
        ("/echo", Route::EchoHeaders),
    ]);
    let server = Server::start(None);

    let echoed = server.data(
        "scrape",
        json!({"url":site.url("/echo"),"formats":["text","cookies"],"headers":{"X-Tea":"green"},
            "userAgent":"Tea/1","cookies":[{"name":"cup","value":"full"}]}),
    );
    let text = echoed["text"].as_str().unwrap().to_ascii_lowercase();
    for sent in ["x-tea:green", "user-agent:tea/1", "cup=full"] {
        assert!(text.contains(sent), "{sent}: {text}");
    }
    assert_eq!(echoed["cookies"][0]["domain"], "127.0.0.1");

    let url = site.url("/");
    let data = server.data(
        "scrape",
        json!({"url":url,"formats":["console"],"initScript":"globalThis.early = 'first'",
            "block":["*/ad.js"],"actions":[
                {"name":"click","arguments":{"selector":"button"}},
                {"name":"wait_for","arguments":{"selector":"#late"}},
                {"name":"type","arguments":{"selector":"input","text":"tea"}},
                {"name":"press","arguments":{"key":"Backspace"}},
                {"name":"select","arguments":{"selector":"select","label":"b"}},
                {"name":"check","arguments":{"selector":"[type=checkbox]"}}],
            "script":"[document.querySelector('input').value, document.querySelector('select').value,\
                document.querySelector('[type=checkbox]').checked, typeof ad]"}),
    );
    assert_eq!(data["result"], json!(["te", "b", true, "undefined"]));
    let said = data["console"].as_array().unwrap();
    assert!(
        said.contains(&json!({"level":"log","text":"said first"})),
        "{said:?}"
    );

    // Without its scripts, a page is still one to read.
    let still = json!({"url":url,"formats":["metadata","console"],"scripts":false});
    let still = server.data("scrape", still);
    assert_eq!(still["metadata"]["title"], "t");
    assert_eq!(still["console"], json!([]));

    let waits =
        json!({"url":url,"formats":["metadata"],"waitFor":{"selector":"#never","timeout":80}});
    assert_eq!(server.refusal("scrape", waits.clone()), "wait_timeout");
    let mut anyway = waits;
    anyway["bestAttempt"] = json!(true);
    let answer = server.post("scrape", anyway).json();
    assert_eq!(answer["warning"]["code"], "wait_timeout");
    assert_eq!(answer["data"]["metadata"]["title"], "t");

    assert_eq!(
        server.data(
            "evaluate",
            json!({"url":url,"script":"Promise.resolve(6 * 7)"})
        ),
        json!({"result":42})
    );
    for (route, body, code) in [
        ("evaluate", json!({"url":url}), "invalid_request"),
        (
            "evaluate",
            json!({"url":url,"script":"nope()"}),
            "script_failed",
        ),
        (
            "scrape",
            json!({"url":"http://127.0.0.1:1/"}),
            "load_failed",
        ),
        ("scrape", json!({"session":"none"}), "unknown_session"),
        (
            "scrape",
            json!({"url":url,"colour":"red"}),
            "invalid_request",
        ),
        (
            "scrape",
            json!({"url":url,"headers":{"Host":"a.test"}}),
            "invalid_request",
        ),
        (
            "scrape",
            json!({"url":url,"headers":{"X-A":"b\r\nX-C: d"}}),
            "invalid_request",
        ),
        (
            "scrape",
            json!({"url":url,"cookies":[{"name":"a","value":"b; Domain=c"}]}),
            "invalid_request",
        ),
        (
            "scrape",
            json!({"url":url,"actions":[{"name":"evaluate"}]}),
            "invalid_request",
        ),
        (
            "scrape",
            json!({"url":url,"actions":[{"name":"click","arguments":{"selector":"#no"}}]}),
            "action_failed",
        ),
    ] {
        assert_eq!(server.refusal(route, body.clone()), code, "{body}");
    }
}

#[test]
fn requests_do_not_wait_for_each_other_and_a_batch_keeps_its_order() {
    // One page takes its time.
    let (_runtime, site) = site(vec![
        (
            "/slow",
            Route::html("<title>slow</title><script>setTimeout(() => done = 1, 1200)</script>"),
        ),
        ("/a", Route::html("<title>a</title>")),
        ("/b", Route::html("<title>b</title>")),
    ]);
    let server = Server::start(None);
    std::thread::scope(|scope| {
        let slow = scope.spawn(|| {
            let body = json!({"url":site.url("/slow"),"waitFor":{"script":"globalThis.done"},"formats":["metadata"]});
            let data = server.data("scrape", body);
            (data, Instant::now())
        });
        std::thread::sleep(Duration::from_millis(100));
        let quick = json!({"url":site.url("/a"),"formats":["metadata"]});
        assert_eq!(server.data("scrape", quick)["metadata"]["title"], "a");
        let done = Instant::now();
        let (data, later) = slow.join().unwrap();
        assert_eq!(data["metadata"]["title"], "slow");
        assert!(done < later);
    });
    let urls = json!([
        site.url("/a"),
        "http://127.0.0.1:1/",
        site.url("/b"),
        site.url("/a"),
        site.url("/b")
    ]);
    let batch = server.post("batch/scrape", json!({"urls":urls,"formats":["metadata"]}));
    let batch = batch.json();
    let titles: Vec<&Value> = batch["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| &item["data"]["metadata"]["title"])
        .collect();
    assert_eq!(json!(titles), json!(["a", null, "b", "a", "b"]));
    assert_eq!(batch["results"][1]["code"], "load_failed");
}

#[test]
fn a_session_is_listed_and_its_cookies_go_with_it() {
    let (_runtime, site) = site(vec![("/echo", Route::EchoHeaders)]);
    let server = Server::start(None);
    let open = || {
        let id = server.post("sessions", json!({})).json()["session"].take();
        id.as_str().unwrap().to_owned()
    };
    let (first, second) = (open(), open());
    let cookies =
        json!({"cookies":[{"name":"login","value":"1","domain":"127.0.0.1"}]}).to_string();
    let path = format!("/v1/sessions/{first}/cookies");
    let set = server.ask("PUT", &path, "", &cookies);
    assert_eq!(set.json(), json!({"set":1}));
    let read = |session: &str| {
        let body = json!({"url":site.url("/echo"),"session":session,"formats":["text"]});
        server.data("scrape", body)["text"].to_string()
    };
    assert!(read(&first).contains("login=1"));
    assert!(!read(&second).contains("login=1"));
    let kept = server.get(&format!("sessions/{first}/cookies")).json();
    assert_eq!(kept["cookies"][0]["value"], "1");

    let listed = server.get("sessions").json();
    assert_eq!(listed["sessions"].as_array().unwrap().len(), 2);
    let about = server.get(&format!("sessions/{first}")).json();
    assert_eq!(about["url"], site.url("/echo"));
    assert_eq!(server.ask("DELETE", &path, "", "").status, 204);
    assert!(!read(&first).contains("login=1"));
    let path = format!("/v1/sessions/{first}");
    assert_eq!(server.ask("DELETE", &path, "", "").status, 204);
    assert_eq!(server.ask("GET", &path, "", "").status, 404);
}

#[test]
fn a_site_is_crawled_by_its_links_and_sitemap_and_listed() {
    let page = |links: &[&str]| {
        let links: String = links
            .iter()
            .map(|link| format!("<a href='{link}'>{link}</a>"))
            .collect();
        Route::html(&format!("<title>page</title>{links}"))
    };
    let (_runtime, site) = site(vec![
        (
            "/",
            page(&[
                "/a#x",
                "/a",
                "/private",
                "/skip/1",
                "http://other.test/",
                "mailto:a@b.test",
            ]),
        ),
        ("/a", page(&["/", "/deep"])),
        ("/deep", page(&["/deeper"])),
        ("/deeper", page(&[])),
        ("/listed", page(&[])),
        ("/private", page(&[])),
        ("/skip/1", page(&[])),
        (
            "/robots.txt",
            Route::text(
                "text/plain",
                "User-agent: *\nDisallow: /private\nSitemap: /map.xml\n",
            ),
        ),
        (
            "/map.xml",
            Route::answer(|_, headers, _| {
                // Addresses in a sitemap are whole ones.
                let host = headers.iter().find(|(name, _)| name == "host");
                let host = &host.unwrap().1;
                let urls = format!("<url><loc>http://{host}/listed</loc></url>");
                (200, format!("<urlset>{urls}</urlset>"))
            }),
        ),
    ]);
    let server = Server::start(None);
    let crawl = |ask: Value| {
        let started = server.post("crawl", ask).json();
        let id = started["id"].as_str().expect("an ID").to_owned();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let now = server.get(&format!("crawl/{id}?limit=100")).json();
            if now["status"] != "running" {
                return (id, now);
            }
            assert!(Instant::now() < deadline, "{now}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let paths = |crawl: &Value| {
        let results = crawl["results"].as_array().unwrap().iter();
        let mut paths: Vec<String> = results
            .map(|page| {
                let url = page["requested"].as_str().or(page["url"].as_str()).unwrap();
                let path = url.strip_prefix(&site.base()).unwrap().to_owned();
                if page["error"].is_string() {
                    format!("!{path}")
                } else {
                    path
                }
            })
            .collect();
        paths.sort();
        paths
    };
    let ask = json!({"url":site.url("/"),"maxDepth":2,"exclude":["/skip/*"],"scrape":{"formats":["metadata"]}});
    let (id, done) = crawl(ask);
    assert_eq!(done["status"], "completed", "{done}");
    // `/deeper` is a link too far, and robots.txt refuses `/private`.
    assert_eq!(paths(&done), ["!/private", "/", "/a", "/deep", "/listed"]);
    assert_eq!(
        (&done["completed"], &done["failed"]),
        (&json!(4), &json!(1))
    );
    assert_eq!(done["next"], Value::Null);
    assert_eq!(done["results"][0]["data"]["metadata"]["title"], "page");
    let part = server.get(&format!("crawl/{id}?offset=1&limit=2")).json();
    assert_eq!(
        (part["results"].as_array().unwrap().len(), &part["next"]),
        (2, &json!(3))
    );
    assert_eq!(server.get("crawl").json()["crawls"][0]["id"], id);
    let path = format!("/v1/crawl/{id}");
    assert_eq!(
        server.ask("DELETE", &path, "", "").json()["status"],
        "deleted"
    );
    assert_eq!(server.ask("GET", &path, "", "").status, 404);

    let (_, few) = crawl(json!({"url":site.url("/"),"limit":2,"sitemap":"skip"}));
    assert_eq!(few["results"].as_array().unwrap().len(), 2);
    let (_, only) =
        crawl(json!({"url":site.url("/"),"sitemap":"only","scrape":{"formats":["links"]}}));
    assert_eq!(paths(&only), ["/listed"]);
    for ask in [
        json!({"url":"file:///etc/passwd"}),
        json!({"url":site.url("/"),"limit":0}),
        json!({"url":site.url("/"),"scrape":{"url":site.url("/a")}}),
        json!({"url":site.url("/"),"scrape":{"formats":["smell"]}}),
    ] {
        assert_eq!(server.refusal("crawl", ask), "invalid_request");
    }

    let map = |more: Value| {
        let mut ask = json!({"url":site.url("/")});
        ask.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        let map = server.data("map", ask)["map"].take();
        let map: Vec<String> = serde_json::from_value(map).unwrap();
        map.iter()
            .map(|url| url.strip_prefix(&site.base()).unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(map(json!({})), ["/a", "/private", "/skip/1"]);
    assert_eq!(map(json!({"sitemap":"only"})), ["/listed"]);
    assert_eq!(
        map(json!({"sitemap":"include","search":"A"})),
        ["/a", "/private"]
    );
}

#[test]
fn pictures_come_raw_and_of_supplied_html_and_of_whole_pages() {
    let server = Server::start(None);
    let html = "<body style='margin:0'><div style='height:900px'>tall</div><script>document.title='x'</script>";
    let body = json!({"html":html,"viewport":[200,100]}).to_string();
    let first = server.ask("POST", "/v1/screenshot", "Accept: image/png\r\n", &body);
    assert!(
        first.head.contains("Content-Type: image/png"),
        "{}{}",
        first.head,
        String::from_utf8_lossy(&first.body)
    );
    let size = |png: &[u8]| {
        let read = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        (read(16), read(20))
    };
    assert_eq!(size(&first.body), (200, 100));
    let body = json!({"html":html,"viewport":[200,100],"fullPage":true}).to_string();
    let whole = server.ask("POST", "/v1/screenshot", "Accept: image/png\r\n", &body);
    let (width, height) = size(&whole.body);
    assert_eq!(width, 200);
    assert!(height >= 900, "{height}");
    let pdf = server.ask("POST", "/v1/pdf", "Accept: application/pdf\r\n", &body);
    assert!(pdf.body.starts_with(b"%PDF"));
    // JSON for who does not ask for more.
    let plain = server.post("screenshot", json!({"html":html,"formats":["jpeg"]}));
    assert!(
        plain.json()["data"]["jpeg"]
            .as_str()
            .unwrap()
            .starts_with("/9j/")
    );
}

#[test]
fn a_page_that_scrolls_in_a_panel_is_pictured_whole() {
    let server = Server::start(None);
    let rows = "<p style='height:100px;margin:0'>row</p>".repeat(12);
    let picture = |kind: &str, ask: Value| {
        let accept = match kind {
            "pdf" => "Accept: application/pdf\r\n",
            _ => "Accept: image/png\r\n",
        };
        let answer = server.ask("POST", &format!("/v1/{kind}"), accept, &ask.to_string());
        assert_eq!(answer.status, 200);
        answer.body
    };
    let height = |png: &[u8]| u32::from_be_bytes(png[20..24].try_into().unwrap());
    // How high the first page of a PDF is, of those that say it in plain text.
    let paper = |pdf: &[u8]| {
        let text = String::from_utf8_lossy(pdf);
        let sides = text.split("/MediaBox").nth(1).unwrap();
        let sides = sides.split(['[', ']']).nth(1).unwrap();
        let high = sides.split_whitespace().nth(3).unwrap();
        high.parse::<f64>().unwrap()
    };
    let shut = "html,body{height:100%;margin:0;overflow:hidden}";
    for (style, open) in [
        ("#a{height:100vh;overflow-y:auto}", "<div id=a>"),
        ("#a{position:absolute;inset:0;overflow:auto}", "<div id=a>"),
        ("body{overflow:auto!important}", "<div>"),
        (
            "#b{display:flex;flex-direction:column;height:100vh}#a{flex:1;min-height:0;overflow:auto}",
            "<div id=b><header>top</header><div id=a>",
        ),
        (
            "#c{display:flex;height:100vh}#b{flex:1;display:flex;flex-direction:column}#a{flex:1;min-height:0;overflow-y:auto}",
            "<div id=c><nav>menu</nav><div id=b><header>top</header><div id=a>",
        ),
    ] {
        let html = format!("<!doctype html><style>{shut}{style}</style>{open}{rows}");
        let ask = |full: bool| json!({"html":html,"viewport":[300,200],"fullPage":full});
        assert_eq!(height(&picture("screenshot", ask(false))), 200, "{style}");
        let tall = height(&picture("screenshot", ask(true)));
        assert!((1200..1400).contains(&tall), "{style}: {tall}");
        let tall = paper(&picture("pdf", json!({"html":html,"viewport":[300,200]})));
        assert!((900.0..1400.0).contains(&tall), "{style}: {tall}");
    }
    // A box that scrolls on a page is not the page.
    let html = format!(
        "<!doctype html><body style='margin:0'><div style='height:60px;overflow:auto'>{rows}</div>"
    );
    let ask = json!({"html":html,"viewport":[300,200],"fullPage":true});
    assert_eq!(height(&picture("screenshot", ask)), 200);
}

#[test]
fn a_server_answers_who_it_is_meant_for() {
    let mut server = Server::start(Some("s3cret"));
    let described = server.get("openapi.json");
    assert_eq!(described.status, 200);
    let described = described.json();
    assert!(described["paths"]["/v1/crawl/{id}"]["get"].is_object());
    let port = server.host.rsplit(':').next().unwrap().to_owned();
    let local = format!("Host: localhost:{port}\r\n");
    assert_eq!(server.ask("GET", "/v1/health", &local, "").status, 200);
    let named = "Host: evil.test\r\n";
    assert_eq!(server.ask("GET", "/v1/health", named, "").status, 403);
    let page = "Origin: http://evil.test\r\n";
    assert_eq!(server.ask("GET", "/v1/health", page, "").status, 403);
    assert_eq!(server.get("nothing").status, 404);
    assert_eq!(server.get("scrape").status, 405);
    for wrong in [None, Some("s3creT"), Some("s3cre"), Some("")] {
        server.token = wrong;
        let answer = server.get("health");
        assert_eq!(answer.status, 401);
        assert_eq!(answer.json()["code"], "unauthorized");
        // Whether its body was read or not, whoever asks hears why.
        let long = "x".repeat(1 << 20);
        assert_eq!(server.ask("POST", "/mcp", "", &long).status, 401);
        assert_eq!(server.ask("POST", "/mcp", "", "{}").status, 401);
    }
}

#[test]
fn files_forms_and_audits_are_asked_for_like_pages() {
    let named = [(
        "Content-Disposition",
        "attachment; filename=a.csv".to_owned(),
    )];
    let busy = std::sync::atomic::AtomicU32::new(0);
    let form = "<form action=/sent><label>Full name <input name=n></label>\
        <label for=m>E-mail:</label><input id=m name=mail type=email>\
        <select name=c><option>India<option>Japan</select><input type=checkbox name=ok>\
        <textarea placeholder=Notes name=t></textarea><button>Send</button></form>\
        <a id=file href=/a>file</a><a id=beside href=/sent target=_blank>beside</a>";
    let long = format!(
        "<h1>Long</h1><h2>One</h2><p>{0}</p><h2>Two</h2><p>{0}</p>",
        "some words here ".repeat(100)
    );
    let (_runtime, site) = site(vec![
        ("/form", Route::html(form)),
        (
            "/sent",
            Route::answer(|request, _, _| (200, format!("<p>{request}</p>"))).typed("text/html"),
        ),
        ("/a", Route::html_with("x,y", &named)),
        ("/long", Route::html(&long)),
        (
            "/busy",
            Route::answer(move |_, _, _| {
                match busy.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                    0 | 1 => (503, "busy".into()),
                    _ => (200, "<h1>up</h1>".into()),
                }
            })
            .typed("text/html"),
        ),
    ]);
    let server = Server::start(None);
    let act = |name: &str, arguments: Value| json!({"name":name,"arguments":arguments});

    let file = server.data("download", json!({"url":site.url("/a")}));
    assert_eq!(
        (&file["name"], &file["base64"]),
        (&json!("a.csv"), &json!("eCx5"))
    );
    let raw = json!({"url":site.url("/a")}).to_string();
    let raw = server.ask(
        "POST",
        "/v1/download",
        "Accept: application/octet-stream\r\n",
        &raw,
    );
    assert_eq!(raw.body, b"x,y");
    // A file is no page.
    assert_eq!(
        server.refusal("scrape", json!({"url":site.url("/a")})),
        "load_failed"
    );

    // What a page led to beside itself is told of with it.
    let clicks = ["#file", "#beside"].map(|css| act("click", json!({"selector":css})));
    let told = server.post("scrape", json!({"url":site.url("/form"),"actions":clicks}));
    let told = told.json();
    assert_eq!(told["downloaded"][0]["name"], "a.csv");
    assert_eq!(told["opened"], json!([site.url("/sent")]));

    // Fields by what a person calls them.
    let fields = json!({"Full name":"Ann B","e-mail":"a@b.c","c":"Japan","ok":true,"notes":"hi"});
    let fill = act("fill_form", json!({"fields":fields,"submit":true}));
    let sent = server.data(
        "scrape",
        json!({"url":site.url("/form"),"actions":[fill],"formats":["text"]}),
    );
    assert_eq!(
        sent["text"].as_str().unwrap().trim(),
        "GET /sent?n=Ann+B&mail=a%40b.c&c=Japan&ok=on&t=hi"
    );
    let missing = act("fill_form", json!({"fields":{"nope":1}}));
    let missing = json!({"url":site.url("/form"),"actions":[missing]});
    assert_eq!(server.refusal("scrape", missing), "action_failed");

    let up = json!({"url":site.url("/busy"),"retries":2});
    assert_eq!(server.data("scrape", up)["markdown"], "# up");

    let parts = json!({"url":site.url("/long"),"formats":["chunks"],"maxTokens":300});
    let parts = server.data("scrape", parts)["chunks"].take();
    let parts = parts.as_array().unwrap();
    assert!(parts.len() >= 3, "{parts:?}");
    for part in parts {
        assert!(part["tokens"].as_u64().unwrap() <= 300, "{part}");
    }
    assert_eq!(parts.last().unwrap()["headings"], json!(["Long", "Two"]));

    let seen = json!({"url":site.url("/form"),"formats":["har"]});
    let seen = server.data("scrape", seen)["har"].take();
    assert_eq!(
        seen["log"]["entries"][0]["request"]["url"],
        site.url("/form")
    );
    let audit = server.data("audit", json!({"url":site.url("/form")}));
    let findings = audit["audit"]["findings"].as_array().unwrap();
    assert!(
        findings.iter().any(|f| f["rule"] == "title"),
        "{findings:?}"
    );

    let brand = server.data("brand", json!({"url":site.url("/form")}));
    assert_eq!(brand["brand"]["colors"]["background"], "#ffffff");

    let counted = server.ask("GET", "/metrics", "", "");
    let counted = String::from_utf8(counted.body).unwrap();
    assert!(
        counted.contains("stint_requests_total{endpoint=\"audit\",status=\"200\"} 1"),
        "{counted}"
    );
}

#[test]
fn a_crawl_tells_its_webhook_of_each_page_and_the_end() {
    let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let hear = heard.clone();
    let hook = Route::answer(move |_, headers, body| {
        let secret = headers.iter().find(|(name, _)| name == "x-secret");
        let secret = secret.map(|(_, value)| value.clone());
        let body: Value = serde_json::from_str(body).unwrap();
        hear.lock().unwrap().push((secret, body));
        (200, String::new())
    });
    let (_runtime, site) = site(vec![
        ("/", Route::html("<a href=/two>two</a>")),
        ("/two", Route::html("<p>two")),
        ("/hook", hook),
    ]);
    let server = Server::start(None);
    let hook =
        json!({"url":site.url("/hook"),"headers":{"x-secret":"s"},"events":["page","completed"]});
    let asked = server.post(
        "crawl",
        json!({"url":site.url("/"),"sitemap":"skip","webhook":hook}),
    );
    assert_eq!(asked.status, 200, "{}", asked.json());
    let started = Instant::now();
    while heard.lock().unwrap().len() < 3 {
        assert!(started.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(20));
    }
    let heard = heard.lock().unwrap();
    let events: Vec<&str> = heard
        .iter()
        .map(|(_, body)| body["event"].as_str().unwrap())
        .collect();
    assert_eq!(events, ["page", "page", "completed"]);
    assert!(
        heard
            .iter()
            .all(|(secret, _)| secret.as_deref() == Some("s"))
    );
    assert!(
        heard
            .iter()
            .all(|(_, body)| body["id"] == asked.json()["id"])
    );
}

#[test]
fn other_machines_are_let_in_only_with_a_token() {
    let refused = Command::new(env!("CARGO_BIN_EXE_stint"))
        .args(["serve", "--port", "0", "--host", "0.0.0.0"])
        .env_remove("STINT_TOKEN")
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(said.contains("STINT_TOKEN"), "{said}");
}
