//! The brand a site shows, read by the command, over HTTP and over MCP.
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Output, Stdio};
use stint_testing::{FixtureServer, Route};

const PAGE: &str = r##"<!doctype html><html lang=en><head><title>Tea at home | Acme</title>
<meta name=description content="Tea by post"><meta property=og:image content=/share.png>
<link rel=icon href=/icon.svg type=image/svg+xml sizes=any><link rel=stylesheet href=/css/site.css>
<script type=application/ld+json>{"@context":"https://schema.org","@graph":[{"@type":"Organization",
"name":"Acme, Inc.","legalName":"Acme, Inc.","logo":"/declared.png","sameAs":["https://www.linkedin.com/company/acme"],
"address":{"@type":"PostalAddress","addressLocality":"Pune","addressCountry":"IN"},"numberOfEmployees":{"value":12}}]}</script>
</head><body>
<svg style="display:none"><symbol id=mark viewBox="0 0 9 9"><path d="M0 0h9v9z"/></symbol></svg>
<header><a href=/ aria-label="Acme home"><svg class=logo viewBox="0 0 90 30" :junk=1><use href="#mark"/></svg></a>
<a class="btn hidden" href=/x>Hidden</a><a class="btn main" href=/buy>Buy tea</a><a class="btn quiet" href=/more>More</a></header>
<main><h1>Tea</h1><p>Leaves and <a href=/leaves>more leaves</a></p>
<section class=customers><img class=logo src=/other-logo.png alt="Other logo"></section></main>
<footer><a href="https://twitter.com/intent/tweet?text=x">Share</a><a href="https://x.com/acme?ref=1">X</a>
<a href="https://github.com/someone">Friend</a><a href="https://github.com/acme">Code</a>
<a href=/privacy-policy>Privacy</a><a href="mailto:tea@acme.test?subject=Hi">Mail</a><a href="tel:+91%2020">Call</a></footer>
<script>window.seen = getComputedStyle(document.querySelector("h1")).color</script></body></html>"##;

const CSS: &str = r#"@font-face{font-family:"Leaf Sans";src:url(../fonts/leaf.woff2) format("woff2");font-weight:400 700}
:root{--brand:oklch(62.8% .2577 29.23);--unused-brand:#00f}
body{margin:0;color:#222;font:16px/1.5 "Leaf Sans",Arial,sans-serif;background:#fffaf0}
h1{font-size:calc(4px * 10);font-weight:700}a{color:#0a58ca}
.btn{padding:calc(4px * 2) 16px;border-radius:6px;color:#fff}.main{background:var(--brand)}
.quiet{background:#eee;color:#222}.hidden{display:none;background:#0f0}"#;

fn site() -> (tokio::runtime::Runtime, FixtureServer) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let routes = vec![
        ("/", Route::html(PAGE)),
        ("/css/site.css", Route::text("text/css", CSS)),
        (
            "/refused",
            Route::answer(|_, _, _| (403, "<h1>Are you a robot?</h1>".into())).typed("text/html"),
        ),
        (
            "/busy",
            Route::html("<title>Busy</title><h1>Busy</h1><script>setInterval(()=>{},0)</script>"),
        ),
    ];
    let server = runtime.block_on(FixtureServer::start(routes)).unwrap();
    (runtime, server)
}

fn stint(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_stint"))
        .args(args)
        .output()
        .unwrap()
}

fn brand(url: &str) -> Value {
    let output = stint(&["brand", url]);
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn a_brand_is_read_from_the_page_and_its_stylesheets() {
    let (_runtime, site) = site();
    let brand = brand(&site.url("/"));
    assert_eq!(brand["name"], "Acme");
    assert_eq!(brand["description"], "Tea by post");
    assert_eq!(brand["images"], json!([site.url("/share.png")]));
    assert_eq!(brand["icons"][0]["url"], site.url("/icon.svg"));

    // The drawing in the header, with the shape it borrows from the page.
    let logo = &brand["logo"];
    let svg = logo["svg"].as_str().unwrap();
    assert!(svg.contains("M0 0h9v9z") && !svg.contains(":junk"), "{svg}");
    assert_eq!([&logo["width"], &logo["height"]], [90, 30]);
    // A customer's is not the site's.
    let logos = brand["logos"].as_array().unwrap();
    assert!(!format!("{logos:?}").contains("other-logo"), "{logos:?}");
    assert_eq!(logos[1]["url"], site.url("/declared.png"));

    let colors = &brand["colors"];
    assert_eq!(colors["primary"], "#ff0000");
    assert_eq!(colors["background"], "#fffaf0");
    assert_eq!(colors["text"], "#222222");
    assert_eq!(colors["link"], "#0a58ca");
    let palette = colors["palette"].to_string();
    assert!(!palette.contains("#00ff00"), "hidden: {palette}");
    assert!(!palette.contains("#000000"), "in the head: {palette}");

    let font = &brand["fonts"][0];
    assert_eq!(font["family"], "Leaf Sans");
    assert_eq!(font["source"], "site");
    // Relative to its stylesheet, not to the page.
    assert_eq!(font["faces"][0]["url"], site.url("/fonts/leaf.woff2"));
    assert_eq!(font["faces"][0]["weight"], "400 700");

    let guide = &brand["styleguide"];
    assert_eq!(guide["mode"], "light");
    assert_eq!(guide["typography"]["h1"]["fontSize"], "40px");
    assert_eq!(
        guide["typography"]["h1"]["fontFallbacks"],
        json!(["Arial", "sans-serif"])
    );
    assert_eq!(guide["button"]["primary"]["background"], "#ff0000");
    assert_eq!(guide["button"]["primary"]["padding"], "8px 16px 8px 16px");
    assert_eq!(guide["button"]["secondary"]["background"], "#eeeeee");

    let socials = json!({"linkedin":"https://www.linkedin.com/company/acme",
        "x":"https://x.com/acme","github":"https://github.com/acme"});
    assert_eq!(brand["socials"], socials);
    assert_eq!(brand["links"]["privacy"], site.url("/privacy-policy"));
    let company = &brand["company"];
    assert_eq!(company["legalName"], "Acme, Inc.");
    assert_eq!(company["email"], "tea@acme.test");
    assert_eq!(company["phone"], "+91 20");
    assert_eq!(company["employees"], "12");
    assert_eq!(company["address"]["city"], "Pune");
    // What the site does not say is not made up.
    assert_eq!(company["ticker"], Value::Null);
}

#[test]
fn the_page_of_an_error_has_no_brand() {
    let (_runtime, site) = site();
    let refused = stint(&["brand", &site.url("/refused")]);
    assert_eq!(refused.status.code(), Some(1));
    let said = String::from_utf8(refused.stderr).unwrap();
    assert!(said.contains("status 403"), "{said}");
    assert!(refused.stdout.is_empty());
}

#[test]
fn a_page_whose_timers_never_end_is_read_all_the_same() {
    let (_runtime, site) = site();
    assert_eq!(
        brand(&site.url("/busy"))["styleguide"]["typography"]["h1"]["fontWeight"],
        "700"
    );
}

#[test]
fn an_agent_can_ask_for_a_brand() {
    let (_runtime, site) = site();
    let mut child = Command::new(env!("CARGO_BIN_EXE_stint"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for (name, arguments) in [
        ("brand", json!({"url":site.url("/")})),
        // The page's own scripts are told no more than before.
        (
            "evaluate",
            json!({"script":"[window.seen, getComputedStyle(document.querySelector('h1')).color]"}),
        ),
    ] {
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}});
        writeln!(input, "{call}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    let answers: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| {
            let answer: Value = serde_json::from_str(line).unwrap();
            let text = answer["result"]["content"][0]["text"].as_str().unwrap();
            serde_json::from_str(text).unwrap()
        })
        .collect();
    assert_eq!(answers[0]["colors"]["primary"], "#ff0000");
    assert_eq!(answers[1], json!(["rgb(0, 0, 0)", "rgb(0, 0, 0)"]));
}
