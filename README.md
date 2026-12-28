<p align="center">
  <img src="assets/banner.png" width="100%" alt="Stint: a fast headless browser engine, written in Rust. A small shorebird runs along the tide line.">
</p>

<p align="center">
  <a href="https://github.com/vdsd82/stint/actions/workflows/ci.yml"><img src="https://github.com/vdsd82/stint/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-17323A" alt="License: Apache 2.0"></a>
  <a href="rust-toolchain.toml"><img src="https://img.shields.io/badge/rust-1.101-B4562C" alt="Rust 1.101"></a>
  <a href="https://buymeacoffee.com/vdsd82"><img src="https://img.shields.io/badge/Buy%20Me%20a%20Coffee-FFDD00?logo=buymeacoffee&amp;logoColor=14272C" alt="Buy Me a Coffee"></a>
</p>

<p align="center">
  <a href="https://vdsd82.github.io/stint/">Guide</a> &nbsp;
  <a href="#quick-start">Quick start</a> &nbsp;
  <a href="EXAMPLES.md">Examples</a> &nbsp;
  <a href="#speed">Speed</a> &nbsp;
  <a href="#limits">Limits</a> &nbsp;
  <a href="#how-it-is-built">How it is built</a>
</p>

# Stint

Stint loads web pages, runs their JavaScript in V8, and gives you the result
as text, HTML, Markdown, JSON or an image. It is one program with no
Chromium inside, made for scripts, crawlers and AI agents that need the page
and not the window.

- **Quick to start.** A small page takes about 6 ms on an Apple Silicon Mac,
  process start included.
- **Works with your tools.** Playwright, Puppeteer, Selenium, curl, and any
  MCP client can drive it.
- **Finds the API behind a page.** `stint api` lists the requests a page
  makes and writes a JavaScript, TypeScript or Python client for them.
- **Holds its limits.** Every load has a time, script and size budget, and a
  page that breaks one still returns what it had.

Stint is young. It covers a useful part of the web platform, not all of it:
read the [limits](#limits) before you depend on it.

## Quick start

You need [Rust](https://rustup.rs). The first build also downloads V8.

```sh
git clone https://github.com/vdsd82/stint
cd stint
cargo build --release -p stint-cli
export PATH="$PWD/target/release:$PATH"
```

```console
$ stint query https://example.com --format links
[{"href":"https://iana.org/help/example-domains","text":"Learn more"}]
```

| To | Run |
|---|---|
| Read a page as text | `stint fetch https://example.com` |
| Get it as Markdown | `stint query --format markdown https://example.com` |
| Save an image or PDF | `stint screenshot https://example.com -o page.png` |
| Run JavaScript in it | `stint eval https://example.com --script 'document.title'` |
| Describe its API | `stint api https://example.com` |
| Connect an AI agent | `stint mcp` |
| Use Playwright or Puppeteer | `stint cdp --port 9222` |
| Use Selenium or curl | `stint serve --port 4444` |

[EXAMPLES.md](EXAMPLES.md) has a worked example for each, with its output.

## Speed

29 pages of the Lightpanda demo site, five loads each, on an Apple Silicon
Mac, from launching the program to its exit:

| | Stint 0.1.0 | Lightpanda 1.0.11 | Blood 0.1.12 |
|---|---:|---:|---:|
| Total of the median times | **820 ms** | 1,236 ms | 4,926 ms |
| Pages where it was fastest | **17** | 1 | 11 |
| Most memory used | **62 MiB** | 72 MiB | 115 MiB |

Not every page favours Stint: Blood is faster on many small pages, and
both are faster on some script-heavy ones. The site is a local copy, so
these numbers leave out the network and do not predict other sites. The
[report](benchmarks/COMPATIBILITY.md) has the method, the page matches and
the feature comparison, and [`stint-bench`](#measure-it) repeats the run.

## Limits

- Pages can request data only with `GET`, and only from their own site.
- Forms are sent only in live sessions, by a click, Enter or a script. File
  uploads are not supported. See [logins](EXAMPLES.md#11-log-in-and-stay-logged-in).
- Clicking a link does not open it. Navigate to its address instead.
- WebSockets do not connect, and iframes and workers are incomplete.
- Layout is partial. The built-in renderer handles simple pages. For
  full CSS, screenshots use WebKit on macOS, or
  [Chrome](#full-css-snapshots-with-chrome) if you have it.
- Sites that check for robots may refuse it. Stint does not try to get past
  those checks.

## Command line

[EXAMPLES.md](EXAMPLES.md) has a worked example for every command.

```sh
cargo build --release -p stint-cli

# The page's text, a line for each block, after its scripts ran.
stint fetch https://example.com --dump text

# The document as the scripts left it.
stint fetch --dump html https://example.com

# What the page said, without the document.
stint fetch --dump none --console https://example.com

# One JSON object a page: status, state, timings, console, and the dump.
stint fetch --json --dump html https://example.com https://example.org

# Present as a browser, and give a page a second to finish its timers.
stint fetch --browser chrome --platform windows --settle 1000 https://example.com
```

`stint fetch --help` lists the rest: `--user-agent`, `--language`,
`--header`, `--proxy`, `--timeout`, `--script-timeout`, `--max-bytes`,
`--no-scripts`, `--no-timers`.

The exit code is 0 when every page loaded, 1 when a load could not happen,
2 for a wrong command line. A page that was cut short, or whose scripts
were stopped, still loads and still says so. HTTP errors (400–599) keep the response body
on stdout and report the status on stderr, or in the JSON report.

A page has limits so that it cannot take the process down: a script that
fills V8's heap is stopped, `ArrayBuffer`s stop at 1 GiB together, and
elements nest at most 512 deep, as in Chrome. The tree itself is bounded
only by the script time limit, so a hostile page can still use a few
gigabytes before it is stopped. Run untrusted pages under an operating
system memory limit.

### Reuse a process

```sh
printf '%s\n' https://example.com/ https://example.org/ | stint fetch --stdin --json --dump html
```

Keep stdin open and send one URL per line. Stint flushes one JSON report
per URL before reading the next. EOF ends the session. Each document gets
fresh JavaScript state. Connections, cookies and origin-scoped storage
follow the same rules as a multi-URL fetch. Use separate processes for
unrelated users. This saves process startup on subsequent requests.

On native builds, Cargo precompiles the bundled web API and observer
scripts using V8. V8 can fall back to the embedded source when the cache
is incompatible. Page code and responses are never baked into the binary.

### Loading dynamic pages

Pages may request text or JSON with `fetch` and `XMLHttpRequest`, using any
method and text, form or binary bodies. Stint schedules up to six
downloads concurrently after load, using the page client, timeout and
per-resource byte limit. The loader drains responses even with
`--no-timers`. Use `--settle` for delayed timers. Redirects of these
requests, streamed bodies and synchronous XHR are unsupported, and answers
are read as text. A page's own request
headers are sent, except those a browser keeps for itself, like `Cookie`. HTTP errors resolve with their status, while transport
errors reject fetch or fire XHR error events. Check the console for script
errors even when the process exits successfully.

Requests to another origin follow CORS: unusual ones ask with a preflight
first, a page reads only what the server allows it to, and the console says
why something was blocked. They never carry headers given with `--header`.
Cookies go along only with `credentials: 'include'` or `withCredentials`,
and only those `SameSite` lets through. Without a public suffix list, Stint
counts `www.shop.com` and `api.shop.com` as two sites, so between them it
sends only `SameSite=None; Secure` cookies and those with
`Domain=shop.com`. A page on the internet cannot reach private addresses or
this machine, and an `https` page cannot call an `http` address. Addresses
are judged as written, not by what a name resolves to.

`document.cookie` reads and writes the session's cookies, except those
marked `HttpOnly`.

Within one fetch command, URLs share the HTTP connection pool and cookie
jar. Same-origin navigations also share in-memory local and
session storage. Tabs of `mcp`, `serve` and `cdp` keep their cookies from
page to page, and CDP tabs share them within a browser context. See
[logins](EXAMPLES.md#11-log-in-and-stay-logged-in). Rust callers can
provide `Options.storage` and use `Storage::new_tab()` to share local data
while starting fresh session storage. Nothing is written to disk.

### JavaScript modules

Inline and external `type="module"` scripts run after parsing. V8 handles
imports, re-exports, cycles, top-level await and `import.meta.url`. A page
shares one module map across entry points and dynamic `import()` calls.
Classic `nomodule` scripts are skipped. Inline import maps support direct
aliases and slash-terminated prefixes in `imports`.

Modules require HTTP(S), successful responses and a JavaScript MIME type.
For cross-origin modules Stint sends the document Origin and accepts only
a single Access-Control-Allow-Origin matching that origin or a wildcard.
Cookies and custom headers are omitted on these requests. This applies to
static and dynamic dependencies. Redirects, credentialed cross-origin
modules, HTTPS downgrades, import attributes, scoped maps and
non-JavaScript modules are unsupported. These limits are for
modules, not for `fetch` and XHR.
Downloads are serial. Dynamic imports and timer-dependent continuations
run through the page task loop, so event timing can differ from Chrome.

### Inspecting requests on your own app

```sh
stint fetch --json --dump none --trace-api http://127.0.0.1:3000/
stint fetch --dump none --api-client ./client.mjs http://127.0.0.1:3000/
```

The optional trace describes completed fetch and XHR calls. The optional
JavaScript module exports `paths` and `get(base, path, query)` for successful
GETs. Review it before use. No replay takes place during generation.
The route list omits query values, headers and bodies. Paths can contain
private identifiers. The ordinary JSON report still includes the document
URL, console messages and selected dump, so handle it accordingly.

```js
import {paths, get} from './client.mjs';
console.log(paths);
// After reviewing the observed paths, supply the intended origin and query.
const items = await get('http://127.0.0.1:3000', '/items', {page: 1});
```

### Turning an app's requests into a client

```sh
stint api http://127.0.0.1:3000/
stint api --check -o client.py http://127.0.0.1:3000/ http://127.0.0.1:3000/orders
```

`api` loads pages of one origin and prints the GET endpoints their fetch
and XHR calls used: path, query parameter names, statuses and a JSON Schema
of the answers. Segments that look like identifiers become parameters, so
`/users/42` is `/users/{user_id}`. With `-o` it also writes a client with
one method per endpoint that answered, in JavaScript (`.mjs`, `.js`),
TypeScript (`.ts`) or Python (`.py`), without dependencies.

```python
from client import Client
api = Client("http://127.0.0.1:3000", headers={"Authorization": "..."})
api.get_users_by_id(42)
```

`--check` requests each endpoint once more without the page's cookies and
compares the structure of the answer. It exits with an error if one
differs. It tests the endpoints, not the generated source. `--header` adds
a header to every request, subresources included, and is not written to
the client.

Over MCP, the `api` tool does the same for a live tab: call it with a `url`
to load the page and start recording, use `click` and `fill`, then call it
without one to include what they requested. Pass `language` for the client
source. Nothing is recorded unless one of these is used.

Reports and clients leave out origins, parameter values, headers and
bodies. Identifiers are recognised by a guess, so review both before
sharing them. Only same-origin GET requests are listed.
Headers a page needs for its requests are not part of the report. Use it on
apps you are allowed to automate.

### Local DevTools endpoint

```sh
stint cdp --port 9222
curl http://127.0.0.1:9222/json/version
```

Connect a local WebSocket client to `ws://127.0.0.1:9222/devtools/page/1`.
Each connection starts with one blank tab. Send JSON messages in order, waiting for
the matching response ID. Navigation returns after the load. The endpoint
also sends a `Page.loadEventFired` event.

```json
{"id":1,"method":"Page.navigate","params":{"url":"https://example.com/"}}
{"id":2,"method":"Runtime.evaluate","params":{"expression":"document.title","returnByValue":true}}
{"id":3,"method":"DOM.getOuterHTML","params":{"nodeId":1}}
```

Playwright and Puppeteer can connect directly. Install the pinned test
clients with `npm ci --prefix benchmarks --ignore-scripts`. Run the
following JavaScript from `benchmarks/` with the CDP server running.

```js
import { chromium } from 'playwright-core'
import puppeteer from 'puppeteer-core'

const endpoint = 'http://127.0.0.1:9222'
const browser = await chromium.connectOverCDP(endpoint)
const context = await browser.newContext()
const page = await context.newPage()
await page.goto('https://example.com/')
console.log(await page.locator('h1').textContent())
await browser.close()

const client = await puppeteer.connect({browserURL: endpoint})
const tab = await client.newPage()
await tab.goto('https://example.com/')
console.log(await tab.$eval('h1', el => el.textContent))
client.disconnect()
```

The [client tests](benchmarks/smoke.mjs) cover navigation and response
status, headers and body, title, page content, selectors, promises,
clicks, keyboard typing, form logins, initialization scripts,
object handles and storage across two tabs. Each tab has a V8 isolate.
Tabs in a browser context share local storage. Automation worlds within a
tab share its JavaScript realm. Commands drive the event loop. Network
events describe the main document and are emitted after loading.
Several setup commands for fonts, emulation, downloads and instrumentation
are acknowledged without implementing their underlying behavior.
Mouse clicks and keyboard input use DOM hit testing and event dispatch, and
send forms as a browser would.
Scrolling outside the viewport, complex gestures, native text editing,
downloads, runtime bindings and full CDP coverage remain open.

The same listener accepts standalone [WebDriver BiDi](https://w3c.github.io/webdriver-bidi/)
commands at `ws://127.0.0.1:9222/session`. The subset covers session
creation and closure, tab creation, listing and navigation, and JSON-compatible
script evaluation. Event subscriptions are unsupported.

### Extraction and automation

```sh
stint query https://example.com/ --format markdown
stint query https://example.com/ --selector a
stint eval https://example.com/ --script 'document.title'
stint run script.js --url https://example.com/
stint mcp
stint serve --port 4444
```

`query` supports text, HTML, Markdown, links, metadata and tables. A CSS
selector returns a JSON array of matching text. `run` evaluates a local
script in the page realm, awaits the final expression, and prints JSON.
The default URL for `run` is `about:blank`.

Configure an MCP client with the absolute Stint executable and argument
`mcp` for stdio. Each session keeps a live tab. Tools include `navigate`,
`fetch`, `read`, `click`, `fill`, `api`, `evaluate` and `screenshot`.
`screenshot` first keeps the page running for up to two seconds, or for
the milliseconds in its `settle` argument.
`click` also checks boxes and sends forms, and then returns the address and
status of the page that opened. Use `navigate` to follow a link.

`serve` provides JSON responses over Streamable HTTP MCP at
`http://127.0.0.1:4444/mcp`, a JSON extraction endpoint at `POST /fetch`
and a WebDriver subset at the server root. Selenium clients should request
browser name `stint`. Tests cover CSS element lookup, text, script execution,
form input, DOM clicks and form logins. HTTP requests are processed sequentially.

```sh
curl -H 'Content-Type: application/json' -d '{"url":"https://example.com/","format":"links"}' http://127.0.0.1:4444/fetch
```

Both listeners bind to IPv4 loopback and reject browser Origin headers.
Local processes can load URLs and execute page scripts. Keep ports private
and use trusted clients. Stint has no built-in language model or autonomous
agent. An MCP client can supply that orchestration.

### Native snapshots

```sh
stint screenshot https://example.com/ -o page.png
stint screenshot https://example.com/ --format jpeg -o page.jpg
stint pdf https://example.com/ -o page.pdf
```

Both commands keep running the page's timers for up to two seconds after
load. Change that with `--settle <MS>`, after the subcommand. On macOS,
if the page's scripts were told sizes that WebKit finds to be wrong, they
get the real ones and a `resize` event before the picture is taken.
`--settle 0` leaves that out, and so do pictures taken over CDP.

Use new output paths. Native snapshots need a system TrueType font.
Set `STINT_FONT` to a font path if automatic discovery fails. The browser
uses the same on-demand JavaScript layout code for tab geometry, hit tests
and drawing commands. Rust paints opaque backgrounds and rasterized text
and encodes PNG, JPEG or a single-page image PDF. The default viewport
is 1280 × 720. Ordinary fetches skip this work. Small, complete HTML
documents without scripts can also skip creating a V8 isolate.

Native layout approximates block flow, flex rows, fractional grid columns,
simple CSS variables, explicit positions, text wrapping and form controls.
Snapshots load same-origin UTF-8 `text/css` links and HTTP(S) `img src`
images on demand. PNG, JPEG, GIF and WebP are drawn as static images with
alpha blending, intrinsic dimensions and basic scaling. Asset requests omit
cookies and custom headers. Redirects, HTTPS downgrades, unsupported and
oversized assets are skipped. Each snapshot tries up to 32 resources per
kind with four seconds per kind, 512 KiB of CSS and 16 MiB of image data.
Native image dimensions are limited to 4096 per side and decoded RGBA
storage to 64 MiB. External styles and intrinsic sizes affect tab geometry
after capture. The native engine lacks a full cascade and complex typography.

#### Full CSS snapshots with Chrome

Install Node and Chrome, then use the pinned Playwright Core dependency.
The following example uses the macOS Chrome path.

```sh
npm ci --prefix benchmarks --ignore-scripts
export STINT_PLAYWRIGHT="$PWD/benchmarks/node_modules/playwright-core"
export STINT_CSS_CHROME="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
target/release/stint screenshot https://example.com/ -o styled.png
target/release/stint pdf https://example.com/ -o styled.pdf
unset STINT_CSS_CHROME STINT_PLAYWRIGHT
```

This setting takes precedence over Python. It starts a fresh headless browser
per snapshot, serves Stint’s serialized DOM at the document URL, and allows
external stylesheets, fonts and images. Use it on trusted pages with
appropriate network isolation. It makes additional network requests and
uses Chrome’s own resource limits. Page JavaScript and service workers are
disabled in Chrome. Stint cookies, canvas pixels, shadow trees and other
state outside serialized HTML do not transfer. Live hit testing and
JavaScript geometry continue to use Stint’s approximate layout. To verify
the CSS grid and background image fixture while the variables are set,
run `benchmarks/.cache/render/bin/python benchmarks/check-css.py` with
Pillow installed in the environment below.

For print-media layout and multi-page PDFs, opt into the alternative
WeasyPrint renderer. Install Python and Pango, then run the following.

```sh
python3 -m venv benchmarks/.cache/render
benchmarks/.cache/render/bin/python -m pip install -r benchmarks/render-requirements.txt
export STINT_RENDER_PYTHON="$PWD/benchmarks/.cache/render/bin/python"
```

This backend uses serialized HTML and embedded assets. It blocks network
and filesystem resource requests. Unset `STINT_RENDER_PYTHON` to return
to native rendering.

### Browser verification and saved pages

A 403 or an HTTP 202 challenge can be the site’s own HTML. Inspect
`--json --no-scripts --dump none` and the `status` and `challenge` fields.
The latter recognizes explicit AWS WAF and Cloudflare challenge headers.
When permitted, open the page in your normal browser and copy the rendered
document element’s outer HTML. On macOS, run `pbpaste | stint extract`.
For a saved HTML file use `stint extract < page.html`. Extraction never
loads remote resources or executes scripts. Keep private page data local.

### What a load promises

- It ends within `--timeout`, however slow the network is.
- No script runs longer than `--script-timeout`; a script's timers and
  event handlers count as scripts.
- The rest of the page is parsed even after a script is cut off.

The engine says on the console what it stopped and why, reports uncaught
errors and unhandled promise rejections with their positions, and refuses
a script served as something other than JavaScript.

### Scripts run as a browser runs them

- A parser script runs where it is, after its `</script>`, and holds the
  parser up until it has run. It sees what precedes it and nothing more.
- `document.write` lands where the parser is.
- `defer` scripts, and `async` ones, run in document order once the
  document is parsed, before `DOMContentLoaded`.
- A script a script inserted runs once the parser has moved on, as an
  async script does; an inline one runs as soon as its inserter is done.
- `DOMContentLoaded` and `load` fire in order; timers that are due run
  after `load`, and `--settle` keeps running them for a while.

## How it is built

A Cargo workspace of small crates, each behind its own boundary:

| Crate | What it owns |
|---|---|
| `stint-dom` | The document: nodes in generational arenas, the html5ever tree sink, serialization, text, selectors |
| `stint-js` | V8: isolate, contexts, the wrapper table, conversions, errors |
| `stint-codegen` | Reads Web IDL and writes the Rust that binds an interface's members to native functions |
| `stint-webapi` | What scripts see: `window`, `document`, elements, events, timers, `console`, `URL` |
| `stint-net` | HTTP through `wreq`: identities, proxies, streaming bodies |
| `stint-core` | The loader, script order, the budget and the watchdog |
| `stint-cli` | The `stint` command |
| `stint-testing` | A local HTTP server for tests |
| `stint-bench` | The benchmark against Lightpanda and optionally Blood Browser |

**Threads.** V8 has thread affinity, so a page lives on the thread that
loads it. That thread owns the isolate and the document; the network runs
on a tokio runtime elsewhere and is reached through its handle. The
`stint` command loads on the main thread. [`stint_core::load`] is
synchronous for that reason: call it from a thread of your own, never from
one of the runtime's.

**Web IDL.** An interface's members are described once, in Web IDL under
`crates/stint-webapi/idl/`, transcribed from the standards. When the crate
is built, `stint-codegen` reads it and writes the glue V8 calls: for each
member a function that finds the receiver, converts the arguments as Web
IDL says, and calls a native function in `src/native/` whose signature the
IDL fixes. A member with no native function, or one with the wrong type,
does not compile. Enumerations, dictionaries, callback types and mixins
are read as Web IDL means them, and an iterable interface gets
`Array.prototype`'s own iteration methods, as Web IDL says. To scripts
the result looks as a browser's does: a
method has its `length` and `name`, an attribute is an accessor whose
`get` and `set` are functions on the prototype, a static operation is on
the constructor, an interface the IDL gives no constructor cannot be
constructed, and a call on anything that is not the interface's own is
an `Illegal invocation` `TypeError`, refused by V8 itself. The test in
`tests/idl.rs` asks a realm about every member the IDL lists, about
constructors and statics, and about anything the IDL does not.

**What scripts see.** Pages get `querySelector` and friends, elements, attributes,
live collections, events, timers, `console` and `URL`. `Node`,
`Document`, the text nodes, comments, processing instructions and doctypes
(`CharacterData`, `Text`, `Comment`, `ProcessingInstruction`, `DocumentType`),
`DocumentFragment`, `Element` with the mixins the DOM Standard spreads over
it (`ParentNode`, `ChildNode`, `NonDocumentTypeChildNode`, `InnerHTML`),
the attribute objects (`Attr`, `NamedNodeMap`), `DOMRect` and
`DOMRectList`, the live collections (`NodeList`, `HTMLCollection`,
`StyleSheetList`) and `URL` are generated from
[`idl/dom.widl`](crates/stint-webapi/idl/dom.widl),
[`idl/element.widl`](crates/stint-webapi/idl/element.widl) and
[`idl/url.widl`](crates/stint-webapi/idl/url.widl), including `splitText`,
`wholeText`, `URL.parse` and `URL.canParse`. A collection an
attribute marks `[SameObject]` is one object each time, as a browser's is,
and so is an element's `attributes`, its `style`, its `dataset` and its
`classList`.

The DOM's errors are `DOMException`s: an `InvalidCharacterError` from
`setAttribute` has that name and that code, is an `Error`, and its
prototype is `DOMException.prototype`. That one interface is bound by
hand, since a thrown value has to be an error as V8 sees one.

The realm also has a standalone `URLSearchParams`, basic web storage,
`document.cookie`, requests through `fetch` and `XMLHttpRequest`, mutation
notifications for common DOM methods, initial intersection observations,
and forward tree walking. `HTML*Element` classes, `Blob`, `FormData`,
`AbortController`, streams, `MessageChannel` and similar platform classes
are made on first use. Shadow roots are not rendered, and a `WebSocket`
never connects: it fires `error` and `close`. Explicit box dimensions support pixels and
percentages from simple embedded rules and inline styles. Text layout,
flex/grid, external stylesheets and worker and iframe execution are
incomplete in the live engine. See [automation](#local-devtools-endpoint)
for tested clients and protocol limits.

**The watchdog.** A second thread watches the clock and tells V8 to stop
the running script when it has had its time. V8 drops the script where it
is; the load notes the stop, and nothing more of that page runs.

**The budget.** Every limit is a promise to the caller. See
[`stint_core::Budget`] and [`stint_core::Options`].

**Dependencies.** `v8` for JavaScript, `html5ever` for parsing, `wreq`
for HTTP, `selectors`, `tokio`, `clap`. `cargo deny check` keeps the graph
advisory-free, permissively licensed and crates.io-only. The workspace denies unsafe code by default. V8 callbacks for promise
rejection, module linking and import metadata document the scope boundary.

## Measure it

See the [compatibility report](benchmarks/COMPATIBILITY.md) for the measured Lightpanda results and the Blood Browser feature comparison.

```sh
cargo build --release -p stint-cli -p stint-bench
target/release/stint-bench
```

`stint-bench` downloads Lightpanda 1.0.11 and its demo site once (into
`benchmarks/.cache`), serves the site from this machine, and loads 29 of
its pages with both engines, five times each, interleaved. It reports the
median wall time and peak resident memory of each `fetch --dump html`
process, how many loads ended well, and whether Stint's document is
Lightpanda's. Results are written to `benchmarks/results/latest.json`.

The timed runs also supply the documents for comparison. Both commands
get an 800 ms wait setting by default (Stint `--settle`, Lightpanda
`--wait-until settled --wait-ms`). Each engine decides when it is quiet.
Process success alone does not guarantee that both browsers ran the same
scripts. Check document matches alongside the timings. CPU measurements
from the system time utility can round down to zero on short loads.

For three engines, pass the native Blood executable to `--blood`. This
example uses Apple Silicon. Select the matching platform package elsewhere.

```sh
npm ci --prefix benchmarks --ignore-scripts
target/release/stint-bench --runs 5 --blood benchmarks/node_modules/@context-dot-dev/blood-browser-darwin-arm64/bin/blood-browser --json benchmarks/results/three-way.json
STINT=target/release/stint node benchmarks/smoke.mjs
```

Blood receives `html --wait-until settled --settle-ms 800`. The harness
rotates process order and excludes the warmup. The client tests exercise
native snapshots by default. To measure cold launches and batches of
small static pages, run `python3 benchmarks/small-pages.py "$blood"`
with `blood` set to the native Blood executable path. Run
`python3 benchmarks/stream.py "$blood"` for paired fresh launches and
a separate warmed Stint stream on small and module fixtures.

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
cargo deny check
```

Tests need no network: `stint-testing` serves everything from memory or a
directory on 127.0.0.1.

To see the Rust the IDL generates, or to check a copy of it:

```sh
cargo run -p stint-codegen -- --known Node crates/stint-webapi/idl
cargo run -p stint-codegen -- --known Node --out /tmp/bindings.rs crates/stint-webapi/idl
cargo run -p stint-codegen -- --known Node --check --out /tmp/bindings.rs crates/stint-webapi/idl
```

[`stint_core::load`]: crates/stint-core/src/loader.rs
[`stint_core::Budget`]: crates/stint-core/src/budget.rs
[`stint_core::Options`]: crates/stint-core/src/options.rs
