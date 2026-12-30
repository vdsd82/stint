//! What the text of a page leaves out for its stylesheets: the external
//! ones, those its scripts write, and those of its frames.

use std::time::{Duration, Instant};

use stint_core::{Budget, LoadOutcome, LoadState, Options, Stylesheets, load};
use stint_testing::{FixtureServer, Route};

fn css(body: &str) -> Route {
    Route::text("text/css", body)
}

fn fetch(routes: Vec<(&str, Route)>, options: &Options) -> LoadOutcome {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = runtime.block_on(FixtureServer::start(routes)).unwrap();
    load(runtime.handle(), &server.url("/"), options)
}

fn said(outcome: &LoadOutcome) -> String {
    let lines: Vec<_> = outcome.console.iter().map(|e| e.text.as_str()).collect();
    lines.join("\n")
}

const LINKED: &str = r#"<base href="/css/"><link rel="stylesheet" href="main.css">
    <link rel="stylesheet" media="print" href="/print.css">
    <p class="a">secret</p><p class="b">secret</p><p class="c">kept</p>"#;

fn linked(page: &str) -> Vec<(&'static str, Route)> {
    vec![
        ("/", Route::html(page)),
        (
            "/css/main.css",
            css("@import 'more/b.css'; .a { display: none }"),
        ),
        ("/css/more/b.css", css(".b { visibility: hidden }")),
        ("/print.css", css(".c { display: none }")),
    ]
}

#[test]
fn external_stylesheets_and_their_imports_hide_text() {
    // Without a script a page takes a shorter way, which reads them too.
    for page in [LINKED.to_owned(), format!("{LINKED}<script>1</script>")] {
        let outcome = fetch(linked(&page), &Options::default());
        assert_eq!(outcome.text(), "kept\n", "{}", said(&outcome));
        assert_eq!(outcome.state, LoadState::Loaded);
        assert!(outcome.console.is_empty(), "{}", said(&outcome));

        let options = Options {
            stylesheets: Stylesheets::Page,
            ..Options::default()
        };
        assert_eq!(
            fetch(linked(&page), &options).text(),
            "secret\nsecret\nkept\n"
        );
    }
}

#[test]
fn a_stylesheet_that_cannot_be_had_hides_nothing_and_is_said() {
    let page = "<link rel=stylesheet href=/gone.css><link rel=stylesheet href=/page.html>\
        <link rel=stylesheet href='file:///etc/x.css'><p class=a>kept</p>";
    let outcome = fetch(
        vec![
            ("/", Route::html(page)),
            ("/gone.css", Route::status(404, ".a { display: none }")),
            ("/page.html", Route::html(".a { display: none }")),
        ],
        &Options::default(),
    );
    assert_eq!(outcome.text(), "kept\n");
    assert_eq!(outcome.state, LoadState::Loaded);
    let said = said(&outcome);
    for part in ["status of 404", "not text/css", "Only http and https"] {
        assert!(said.contains(part), "{said}");
    }
}

#[test]
fn a_slow_stylesheet_does_not_outlast_the_load() {
    let options = Options::default().with_budget(Budget {
        timeout: Duration::from_millis(600),
        ..Budget::default()
    });
    let page = "<link rel=stylesheet href=/slow.css><p>kept</p><script>1</script>";
    let started = Instant::now();
    let outcome = fetch(
        vec![
            ("/", Route::html(page)),
            (
                "/slow.css",
                Route::Delay {
                    milliseconds: 20_000,
                },
            ),
        ],
        &options,
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(outcome.text(), "kept\n");
    assert!(
        said(&outcome).contains("did not arrive in time"),
        "{}",
        said(&outcome)
    );
}

#[test]
fn rules_scripts_add_hide_text() {
    let page = "<style id=own>.kept { color: red }</style><style>.x { display: none }</style>\
        <p class=a>secret</p><p class=b>secret</p><p class=x>shown again</p><p class=kept>kept</p>\
        <script>
          document.styleSheets[0].insertRule('.a { display: none }');
          document.styleSheets[1].deleteRule(0);
          const sheet = new CSSStyleSheet();
          sheet.replaceSync('.b { display: none }');
          document.adoptedStyleSheets = [sheet];
        </script>";
    let outcome = fetch(vec![("/", Route::html(page))], &Options::default());
    assert_eq!(outcome.text(), "shown again\nkept\n", "{}", said(&outcome));
}

#[test]
fn a_frame_goes_by_its_own_styles() {
    let page = "<style>.x { display: none }</style><p class=x>secret</p><p class=y>outer</p>\
        <iframe src=/in/frame></iframe><iframe src=/veiled></iframe>";
    let frame = "<html><head><style>.y { display: none }</style>\
        <link rel=stylesheet href=own.css></head><body><p class=y>secret</p>\
        <p class=z>secret</p><p class=x>inner</p></body></html>";
    let veiled = "<style>body { visibility: hidden } b { visibility: visible }</style>\
        <p>secret</p><b>seen</b>";
    let options = Options {
        frames: true,
        ..Options::default()
    };
    let outcome = fetch(
        vec![
            ("/", Route::html(page)),
            ("/in/frame", Route::html(frame)),
            ("/in/own.css", css(".z { display: none }")),
            ("/veiled", Route::html(veiled)),
        ],
        &options,
    );
    assert_eq!(outcome.text(), "outer\ninner\nseen\n", "{}", said(&outcome));
}
