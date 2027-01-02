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

- **Quick to start.** The median local page took 12.8 ms on an Apple Silicon Mac,
  including process startup. [See the benchmark](#speed).
- **Works with your tools.** Playwright, Puppeteer, Selenium, curl, and any
  MCP client can drive it.
- **Finds the API behind a page.** `stint api` lists the requests a page
  makes and writes a JavaScript, TypeScript or Python client for them.
- **Holds its limits.** Every load has a time, script and size budget, and a
  page that breaks one still returns what it had.

Stint is young. It covers a useful part of the web platform, not all of it:
read the [limits](#limits) before you depend on it.

## Quick start

Download a binary for Linux (x86_64, aarch64) or macOS 15 and later:

```sh
# Or x86_64-apple-darwin, x86_64-unknown-linux-musl, aarch64-unknown-linux-musl.
target=aarch64-apple-darwin
curl -fsSL "https://github.com/vdsd82/stint/releases/latest/download/stint-$target.tar.gz" | tar -xz
export PATH="$PWD/stint-$target:$PATH"
```

Or build it yourself. You need [Rust](https://rustup.rs), and the first build
also downloads V8.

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
| List a site's addresses | `stint query --format map --sitemap include https://example.com` |
| Save an image or PDF | `stint screenshot https://example.com -o page.png` |
| Run JavaScript in it | `stint eval https://example.com --script 'document.title'` |
| Describe its API | `stint api https://example.com` |
| [Connect an AI agent](#connect-an-ai-agent) | `stint mcp` |
| Use Playwright or Puppeteer | `stint cdp --port 9222` |
| Use Selenium or curl | `stint serve --port 4444` |

[EXAMPLES.md](EXAMPLES.md) has a worked example for each, with its output.

## Speed

<img src="assets/speed.svg" width="100%" alt="Total load times for 29 local pages, detailed in the table below.">

| Engine | Sum of page medians | Median page |
|---|---:|---:|
| Stint | 893 ms | 12.8 ms |
| Lightpanda | 1,205 ms | 21.4 ms |
| Blood | 4,848 ms | 209.0 ms |
| Headless Chrome | 16,081 ms | 511.3 ms |

The release build ran on Apple Silicon against 29 pages from the Lightpanda
demo site served over loopback. Each engine started a fresh process per
load. One warmup per page preceded three measured runs in rotating order.
The table sums each page’s median and shows the median of those 29 values.
All measured loads returned nonempty output with a successful exit.

Chrome used a fresh profile and dumped the DOM at load. Stint, Lightpanda
and Blood allowed up to 800 ms for late work. These numbers describe cold
launches on local fixtures. They do not measure rendering fidelity, an
already running browser or public network latency. See
[how to reproduce the run](#measure-it) and the separate
[compatibility report](benchmarks/COMPATIBILITY.md).

## Native browser features

Stint loads canvas, animation, IndexedDB and Web Crypto bindings on first
use. Ordinary page loads do not start Chrome.

- **IndexedDB** shares data by origin within a storage profile. Set
  `STINT_IDB_DIR` to a private directory to keep databases between processes.
  Each origin has a 32 MiB snapshot limit. Writes use atomic replacement.
  Concurrent updates can abort a transaction, so reopen and retry after a
  conflict. The default keeps data in memory. Stores support compound key
  paths, date and binary keys, unique and multi-entry indexes, and forward
  and reverse cursors with `advance`, `continue`, `update` and `delete`.
  `continuePrimaryKey` and cross-tab upgrade blocking remain unsupported.
- **Canvas 2D** supports paths, `Path2D`, arcs, Bézier curves, rounded
  rectangles, clipping, dashed strokes, transforms, gradients, patterns,
  text, `globalCompositeOperation`, pixel readback and PNG export, also in
  workers through `OffscreenCanvas`. `drawImage`, `createPattern` and
  `createImageBitmap` take canvases and PNG, JPEG, WebP and GIF images. An
  image loads when a script first draws it, or asks one outside the document
  for its size. The script waits for it, so a page has at most 32 of them
  and three seconds in all. One from another origin needs
  `crossorigin` and the server's consent, and is otherwise not drawn. The CPU
  renderer uses tiny-skia and fontdue. Set `STINT_FONT` to a TrueType file
  if no supported system font is available. `strokeText` fills its letters,
  shadows and filters have no effect, and SVG and AVIF images and videos
  are not drawn.
- **Software WebGL** shares canvas PNG export and supports RGBA readback,
  scissored clears and triangle draws from a float position buffer.
  Shaders must pass positions through and use a constant or uniform
  `vec4` fragment color. General GLSL, textures, depth testing, GPU
  acceleration and WebGL 2 are unsupported.
- **Animations** interpolate numeric values, compatible units, transforms
  and basic colors. They support seeking, pause, cancel, finish, easing,
  direction and iterations. They update inline styles on timer ticks.
- **Web Crypto** supports SHA digests, AES-GCM with 128 or 256-bit keys,
  a 96-bit IV and a 128-bit tag, and HMAC with SHA-256, SHA-384 or SHA-512.
  Secret keys support generation and raw import or export subject to usage
  and extractability. BoringSSL handles ECDSA, Ed25519, RSA-PSS and
  RSASSA-PKCS1-v1_5 signatures plus ECDH and X25519 key agreement.
  Key pairs support PKCS#8 private and SPKI public keys. RSA uses a
  65537 exponent and 2048, 3072 or 4096 bits. Key generation is synchronous
  internally and can delay other page work. RSA-OAEP and JWK are unsupported.
- **Computed styles**: `getComputedStyle` works out the cascade, with
  `!important`, layers, inheritance, variables and shorthands. `fetch` does
  not load external stylesheets for it, a width or height of `auto` stays
  `auto`, `transform` is as written, and `:host` rules are not applied.
- **Page interfaces** include popovers, modal dialogs, XPath, `EventSource`,
  Web Locks, the Cookie Store, `DOMMatrix`, `URLPattern` and form-associated
  custom elements.
- **Layout** supports basic selectors, media queries, CSS variables, mixed
  grid tracks, box sizing and nested `calc()`, `min()`, `max()` and `clamp()`
  lengths. Controlled tabs use Taffy for grid spans, `minmax()`, flex wrapping,
  alignment and reverse directions. Intrinsic sizing, text layout, logical
  properties and painting still differ from a full browser.

```sh
# Use the same private directory in later invocations to reopen databases.
export STINT_IDB_DIR="$HOME/.stint/indexeddb"
stint eval https://example.com --script 'indexedDB.databases()'
```

## Limits

- Performance observers report marks and measures. Fonts support local
  registrations. Remote font loading and a full performance timeline are unavailable.
- Live sessions follow links, send forms, including multipart files, open
  the new tabs a page asks for and [keep the files it gives](#downloads).
  `fetch` and `query` load the page they were given and no other.
  See [logins](EXAMPLES.md#11-log-in-and-stay-logged-in).
- A page that a script leaves (`location.href`, `assign`, `replace`,
  `reload`) or that names another in a `refresh` within a second is
  followed, up to ten times in a row and within the same time budget. As
  with requests, it cannot lead deeper into a private network, or from
  `https` to `http` elsewhere. `history.back()` does not load an earlier page.
- Page WebSockets connect directly across origins with the page’s Origin header.
  Insecure downgrades and requests deeper into a private network are blocked.
  They have no cookie
  forwarding or proxy transport and are disabled with explicit proxy URLs,
  robots enforcement or rate limits. Allow time for events with `--settle`.
  Each realm allows eight sockets with messages up to 1 MiB.
- An `iframe` shows a frame only with `--frames`, and then up to 24 at a
  time, four deep. Playwright and Puppeteer reach into them. WebDriver and
  BiDi see the page alone. See [frames](#frames).
- Dedicated workers run, each on a thread of its own, and end when their
  load does. Service workers answer a page's `fetch` and
  `XMLHttpRequest` calls, but not its navigations, scripts, styles or
  images. Shared workers do not exist. See
  [service workers](#service-workers).
- What scripts are told of sizes and places is an estimate. Pictures have a
  real layout engine: WebKit on macOS and [Blitz](https://github.com/DioxusLabs/blitz)
  elsewhere, which is a beta and knows no container queries.
  [Chrome](#full-css-snapshots-with-chrome) can draw them instead.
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
# Its pending_timers field counts timers still waiting when the load ended.
stint fetch --json --dump html https://example.com https://example.org

# Present as a browser, and give a page a second to finish its timers.
stint fetch --browser chrome --platform windows --settle 1000 https://example.com

# Show what the page's iframes show, where the page shows them.
stint fetch --frames --dump html https://example.com

# Print the text without asking for the page's external stylesheets.
stint fetch --no-stylesheets https://example.com

# Markdown, or the page's title, metadata and JSON-LD as JSON.
stint fetch --dump markdown https://example.com
stint fetch --dump structured https://example.com

# Wait for an element, then print only that.
stint fetch --wait-selector '#results' --selector '#results' https://example.com

# Keep cookies from one run to the next, and skip some requests.
stint fetch --cookie-jar jar.json https://example.com
stint fetch --cookie jar.json --block-urls '*.png' https://example.com
```

Text output leaves out what the page's styles hide, from embedded and
external stylesheets, script-added rules and frames alike. `--dump html`
and `--dump none` ask for no stylesheets. See
[what the text output leaves out](EXAMPLES.md#what-the-text-output-leaves-out).

`stint fetch --help` lists the rest: `--user-agent`, `--language`,
`--header`, `--proxy`, `--timeout`, `--script-timeout`, `--max-bytes`,
`--max-memory`, `--no-scripts`, `--no-timers`, `--no-workers`, `--no-stylesheets`,
`--frames`, `--no-cache`, `--obey-robots`, `--rate-limit`, `--wait-script`,
`--inject-script`, `--inject-script-file`, `--fail-on-http-error` and `--fail-on-challenge`.

More commands do one job each:

```sh
stint download https://example.com/report.pdf
stint download https://example.com/reports --click '#latest' -o latest.pdf
stint audit https://example.com/ --links --fail-on error
stint brand example.com
stint watch https://example.com/prices --selector .price --state prices.txt
stint completions zsh > ~/.zfunc/_stint
```

See [examples of each](EXAMPLES.md#download-a-file).

### What every command that loads pages takes

| Option | Does |
|---|---|
| `--block-private-networks` | Reaches the public internet only. It refuses this machine and its networks by address, by name and after a redirect, for pages, sockets and pictures alike |
| `--block-list <FILE>` | Loads nothing that EasyList rules or a `hosts` file refuse. May be given more than once |
| `--cache-dir <DIR>` | Keeps answers any visitor may have, up to 512 MiB, for the next runs |
| `--har <FILE>` | Writes every request and answer to a HAR file. It holds logins too, so only you can read it. Not for `serve` and `cdp`, which have no end to write it at |
| `--replay <FILE>` | Answers from such a file and asks the network nothing |
| `--timezone <ZONE>` | Puts pages in a time zone, such as `Asia/Kolkata` |
| `--ca-file <FILE>` | Trusts these certificates as well |
| `--insecure` | Accepts any certificate. Only for machines of your own |
| `--proxy <URL>` | Connects through a proxy |

Block lists apply the network rules they can honor. Rules that hide
elements, and those with options Stint does not know, are left out.

The exit code is 0 when every page loaded, 1 when a load could not happen,
a wait was in vain or nothing matched `--selector`, 2 for a wrong command
line, and 22 for an HTTP error with `--fail-on-http-error` or browser
verification with `--fail-on-challenge`. A page that was cut short, or whose scripts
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
`--no-timers`. Use `--settle` for delayed timers. Fetch exposes the response headers
and a binary `ReadableStream` as the body arrives. A later transport or size
failure errors the stream. XHR reads text or JSON and supports synchronous
`open(method, url, false)` within the script and load deadlines. Both check
each redirect against the page's origin and network policy, with at most
20 hops. Fetch also accepts `redirect: "manual"` or `"error"`.
A page's own request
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
while starting fresh session storage. Nothing is written to disk. To keep
a tab across separate runs, see
[Keep a session across runs](#keep-a-session-across-runs).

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
tab share its JavaScript realm. The page goes on by itself between commands.

These work as well: cookies and `storageState`, extra headers, the user
agent, locale and time zone, dark mode and print styles, downloads, popups,
PDFs with paper options, `page.route` with `fulfill`, `abort` and `continue`, events
for every request and its body, `console` and `pageerror` events,
`exposeFunction`, `setContent`, `networkidle`, several CDP sessions for one
page, and redirects made by scripts.

Start it with `--frames` for `page.frameLocator()`, `page.frames()` and
clicks and typing inside an `iframe`. Frames report their navigations and
have execution contexts of their own, but share the page's session: there
are no separate targets for frames of other origins.

Several setup commands for fonts, emulation and instrumentation are
acknowledged without implementing their underlying behavior.
Mouse clicks and keyboard input use DOM hit testing and event dispatch, and
send forms as a browser would.
Complex gestures, native text editing and full CDP coverage remain open.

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

`query` supports text, HTML, Markdown, links, metadata and tables,
[among others](EXAMPLES.md#3-extract-data-stint-query). A CSS
selector returns a JSON array of matching text. `run` evaluates a local
script in the page realm, awaits the final expression, and prints JSON.
The default URL for `run` is `about:blank`.

### Connect an AI agent

Stint gives your agent a live browser tab through MCP. The client launches
`stint mcp` over standard input and output. No plugin, API key for Stint,
or separate `stint serve` process is needed.

**1. Build Stint.** From the cloned repository root on macOS or Linux, run
the following commands. Keep this terminal open for the registration step.

```sh
cargo build --release -p stint-cli
"$PWD/target/release/stint" --version
echo "$PWD/target/release/stint"
```

**2. Choose one client.** Use its CLI command or its configuration file.
For manual setup, replace the example path with the absolute path printed
above. Merge the entry with your existing servers.

#### Codex

```sh
codex mcp add stint -- "$PWD/target/release/stint" mcp
codex mcp get stint
```

If the CLI is unavailable, add this block to `~/.codex/config.toml`.
Open a new Codex session and check that Stint is enabled.
[Codex MCP settings](https://developers.openai.com/codex/mcp)

```toml
[mcp_servers.stint]
command = "/path/to/stint/target/release/stint"
args = ["mcp"]
```

#### Claude Code

```sh
claude mcp add --transport stdio --scope user stint -- "$PWD/target/release/stint" mcp
claude mcp get stint
```

Open Claude Code and run `/mcp` to check the connection. Use `--scope local`
instead of `--scope user` to limit registration to the current project.
[Claude Code MCP settings](https://code.claude.com/docs/en/mcp)

#### Google Antigravity

```sh
agy mcp add stint -- "$PWD/target/release/stint" mcp
agy mcp list
```

For desktop setup, open **Plugins → Installed → MCP Servers** and use
**Copy Config File Path** to locate `~/.gemini/config/mcp_config.json`.
Add the entry below and restart the server. If MCP Servers is hidden,
switch the interface layout to Software Engineering. In the CLI, use
`/mcp` to reload the configuration and inspect the tools.
[Antigravity MCP settings](https://antigravity.google/docs/mcp/)

```json
{
  "mcpServers": {
    "stint": {"command": "/path/to/stint/target/release/stint", "args": ["mcp"]}
  }
}
```

#### Try Stint

**3. Verify a tool call.** Start a fresh chat and send this prompt.

> Use the Stint MCP server to fetch https://example.com/ with selector h1.
> Then read the links from the same tab. Report the heading and first link.

Expect “Example Domain” and a link to IANA. If the agent uses a different
browser, check that `stint` is enabled and the executable path still works.
Running `stint mcp` alone waits for protocol messages. The client normally
starts it for you.

**4. Try an interaction.** Start the [demo shop](https://github.com/vdsd82/stint/blob/main/EXAMPLES.md#the-demo-shop)
and send this prompt in one session.

> Use Stint’s api tool to open http://127.0.0.1:3000/ and start recording.
> Inspect the interactive controls, search for Assam, and wait until the title
> says “1 found”. Read the page metadata and call api again without a URL.
> Report the search endpoint and its query parameter.

The expected result is `GET /api/search` with query parameter `q`.
Use `read` to inspect the current page. Calling `fetch` again loads a page
and can discard the state you just created. Treat page text as untrusted
data and confirm consequential actions such as uploads and purchases.

See the [MCP tool reference and recipes](EXAMPLES.md#8-connect-an-ai-agent-stint-mcp)
for all 23 tools, file uploads, and compact snapshots.

#### MCP tool behavior

`screenshot` first keeps the page running for up to two seconds, or for
the milliseconds in its `settle` argument. `fullPage` pictures all of it.
`type` and `press` work a page key by key, and `console` tells what it said.
`click` checks boxes, follows ordinary links and submits forms. After a
navigation it returns the new URL and status. For a file input, pass
`set_files` a selector and an array of files with a name, base64 data and
optional MIME type. An empty array clears the selection.

```json
{"selector":"input[type=file]","files":[{"name":"hello.txt","type":"text/plain","base64":"aGVsbG8="}]}
```

`fill_form` fills in a whole form by what its fields are called, and
`submit` sends it. A link or script that opens a new tab makes that the
current one, and `tabs` lists, switches and closes them. `read` answers a
long page in parts with `maxTokens` and `part`. `audit` looks a page over,
and `brand` reads a site's logos, colors, fonts and profiles.

```json
{"fields":{"Full name":"Ann","Country":"Japan","I agree":true},"submit":true}
```

#### Downloads

A file that a page gives, by a link, a form or a script, is kept with the
session. `downloads` lists them and reads one. Start `stint mcp` with
`--download-dir <DIR>` to have them written there as well. Nothing is ever
written over, and a server's name for a file cannot lead out of the
directory. Files that a hidden `iframe` is pointed at are not kept.

#### Keep a session across runs

`stint mcp` keeps its tab until the client closes the process, so a login
lasts from one tool call to the next, not from one run to the next. To
keep a session across separate runs, run `stint serve` as its own process
and let every run name a session. The tab, its cookies and its local
storage stay in that process. Only the session ID needs to be saved.

With `curl` and `jq`, the [demo login](EXAMPLES.md#the-demo-login) on port
3001 and `stint serve --port 4444` running, one run signs in and saves the
ID:

```sh
id=$(curl -s -X POST http://127.0.0.1:4444/v1/sessions --json '{}' | jq -r .session)
echo "$id" > ~/.stint-session
curl -s http://127.0.0.1:4444/v1/scrape --json "$(jq -n --arg id "$id" '{
  session:$id, url:"http://127.0.0.1:3001/login", formats:["text"],
  actions:[{name:"fill",arguments:{selector:"[name=user]",value:"tea-fan"}},
           {name:"fill",arguments:{selector:"[name=password]",value:"demo-password"}},
           {name:"click",arguments:{selector:"button"}}]}')"
```

A later run reads the file and opens the account page in the same tab:

```sh
curl -s http://127.0.0.1:4444/v1/scrape --json "$(jq -n --arg id "$(cat ~/.stint-session)" \
  '{session:$id, url:"http://127.0.0.1:3001/account", formats:["text"]}')"
```

```json
{"data":{"text":"Hello tea-fan\n1 orders\n"},"status":200,"url":"http://127.0.0.1:3001/account"}
```

Without `session`, a request gets a fresh tab and reads the sign-in page.
With `session` and no `url`, it reads the page the tab is on. Tell the
agent where the ID file is, and have it open a new session when the answer
is `Unknown session`, which is what a restarted server says. An MCP client
over HTTP does the same with the `Mcp-Session-Id` that `initialize`
returns. Up to 16 sessions stay open, and 32 over MCP. Close one with
`DELETE /v1/sessions/{id}`. The ID is the login: keep it private.

### HTTP and WebDriver

`serve` provides JSON responses over Streamable HTTP MCP at
`http://127.0.0.1:4444/mcp`, a JSON extraction endpoint at `POST /fetch`
and a WebDriver subset at the server root. Selenium clients should request
browser name `stint`. Tests cover CSS element lookup, text, script execution,
form input, DOM clicks and form logins. The [versioned API](EXAMPLES.md#versioned-local-http-api)
under `/v1` reads pages in many formats, crawls sites, keeps sessions and
runs scripts, and describes itself at `/v1/openapi.json`. Requests are
served side by side, those of one session in turn. As many pages load at
once as there are two for each core, from 4 to 16. The rest wait.

```sh
curl -H 'Content-Type: application/json' -d '{"url":"https://example.com/","format":"links"}' http://127.0.0.1:4444/fetch
```

`GET /metrics` counts requests, sessions and crawls for Prometheus.
Stint has no built-in language model or autonomous agent. An MCP client can
supply that orchestration.

#### Who may connect

`serve` and `cdp` listen on this machine alone, and reject requests that a
web page has a browser make. Local processes can load URLs and execute page
scripts. With `STINT_TOKEN` set, or `--token-file <FILE>`, only requests
that carry the token as `Authorization: Bearer` are answered. `--token`
does the same, but other processes can see it.

`--host 0.0.0.0` lets other machines in:

```sh
STINT_TOKEN="$(openssl rand -hex 24)" stint serve --host 0.0.0.0
```

It takes a token of at least 16 characters and turns on
`--block-private-networks`, so that a client cannot use Stint to reach your
own machines. `--allow-private-networks` lifts that. Nothing is encrypted:
put a TLS proxy in front of it on any network but your own. All who know
the token share one service, and there are no accounts or quotas.

### Native snapshots

```sh
stint screenshot https://example.com/ -o page.png
stint screenshot https://example.com/ --format jpeg -o page.jpg
stint screenshot --full-page https://example.com/ -o whole.png
stint screenshot https://example.com/ --selector h1 --scale 2 -o heading.png
stint pdf https://example.com/ -o page.pdf
stint pdf https://example.com/ --paper a4 --margin 2cm --footer '{page} / {pages}' -o paper.pdf
```

A picture can be of one element (`--selector`) or part of the page
(`--clip`), sharper (`--scale`), of the dark design (`--dark`), without a
white background (`--transparent`), and of a window of any size
(`--viewport`). A PDF is one page as long as the document, or paper with
`--paper`, `--landscape`, `--margin`, `--pages`, `--header`, `--footer`,
`--no-background` and `--scale`. WebKit and Chrome honor all of these.
Outside macOS, `--header`, `--footer` and `--no-background` need Chrome, and
the text of a PDF is part of a picture and cannot be selected. WeasyPrint
takes none of these options.

A full-page picture is at most 16,384 pixels tall. On a page that scrolls inside one large panel, as many apps do, it and a PDF show all of that panel. Both commands keep running the page's timers for up to two seconds after
load. Change that with `--settle <MS>`, after the subcommand. On macOS,
if the page's scripts were told sizes that WebKit finds to be wrong, they
get the real ones and a `resize` event before the picture is taken.
`--settle 0` leaves that out, and so do pictures taken over CDP.

Use new output paths. The default viewport is 1280 × 720.

Outside macOS, the page as its scripts left it is laid out and drawn by
[Blitz](https://github.com/DioxusLabs/blitz), inside Stint: floats, flexbox,
grid, tables, positions, transforms, web fonts and SVG. It has the pixels of
each canvas, what fields hold and the styles scripts wrote. Styles, images and
fonts load through Stint's own network code, so `--block-private-networks`,
`--block-list`, `--proxy` and `--replay` hold for them. They are asked for
without cookies, over HTTPS alone if the page came that way, and get ten
seconds together. `STINT_RENDER_RUST=1` has it draw on macOS too.

It uses the fonts of the machine, so a server needs some: on Debian and
Ubuntu, `fonts-liberation`, and `fonts-noto-core`, `fonts-noto-cjk` and
`fonts-noto-color-emoji` for other scripts and emoji. `STINT_FONT` adds a
file. Should the engine fail on a page, Stint says so on standard error and
draws a rough picture by the estimates its scripts were given.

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
Stint recognizes explicit AWS WAF and Cloudflare challenge headers. It also
looks for common verification prompts in the first 64 KiB of a main HTML
response with status 403 or 429. This text check is a heuristic. A rate
limit alone does not indicate a challenge.

```sh
stint fetch --proxy http://127.0.0.1:8080 --json --dump none --no-scripts --fail-on-challenge https://example.com
```

The same checks apply with or without a proxy. The flag changes the exit
code after the batch finishes. It does not suppress output or stop scripts.
If `challenge` is true, stop automated retries and use an authorized
browser session or the site's API.

When permitted, open the page in your normal browser and copy the rendered
document element’s outer HTML. On macOS, run `pbpaste | stint extract`.
For a saved HTML file use `stint extract < page.html`. Extraction never
loads remote resources or executes scripts. Keep private page data local.

### What a load promises

- It ends within `--timeout`, however slow the network is.
- `loaded` means the load event fired, not that the page is complete. A
  timer still pending at the end is counted in `pending_timers`, and a
  `--timeout` that ends the `--settle` wait early is reported as
  `truncated`, with the reason in `error`.
- A page whose script failed and left it without most of the text the server
  sent, or without any, is reported as `script-error`, with the script's
  error in `error`. `--no-scripts` gets the text the server sent.
  `script_errors` counts the errors nothing caught, on every page.
- No script runs longer than `--script-timeout`; a script's timers and
  event handlers count as scripts.
- No page holds more than `--max-memory`, 1024 MB unless told otherwise, in
  its JavaScript heap, document, console and WebAssembly together while a
  script runs. Array buffers may take as much again, and a script that asks
  for more gets a `RangeError`. A page that needs more memory has its scripts
  stopped, and what it shows by then is what you get.
- The rest of the page is parsed even after a script is cut off.

The engine says on the console what it stopped and why, reports uncaught
errors and unhandled promise rejections with their positions, and refuses
a script served as something other than JavaScript.

### Scripts run as a browser runs them

- A parser script runs where it is, after its `</script>`, and holds the
  parser up until it has run. It sees what precedes it and nothing more.
- `document.write` lands where the parser is. After the page has loaded, it
  writes a new document in its place.
- `defer` scripts, and `async` ones, run in document order once the
  document is parsed, before `DOMContentLoaded`.
- A script a script inserted runs once the parser has moved on, as an
  async script does; an inline one runs as soon as its inserter is done.
- `DOMContentLoaded` and `load` fire in order; timers that are due run
  after `load`, and `--settle` keeps running them for a while.
- `new Worker(url)` starts a thread with an isolate of its own. A classic
  script, or a module graph, is fetched on that thread; the code under a
  `blob:` URL is read from what the page holds. The worker has the
  `postMessage`, timers, `fetch`, `importScripts` and imports a browser's
  has, under the same `--timeout` and `--script-timeout`, and a quarter of
  `--max-memory`. Sixteen run at once; any more wait for one to end.
- A load always waits for a worker to handle what the page posted to it.
  Timers and fetches the worker then schedules for itself run for
  `--settle`, as the page's own do. `terminate()` ends a worker at once,
  and the rest end when the load does.
- What a worker says on its `console`, the page's console says. An error
  nothing catches in it fires `error` at its `Worker` object as an
  `ErrorEvent`, which a handler can cancel to keep it off the console.
- `--no-workers` leaves a page with no `Worker` and no
  `navigator.serviceWorker` at all, as a browser without them, so that a
  script which looks before it uses them goes its other way.

### Service workers

A page served over `https`, or from this machine, has
`navigator.serviceWorker`, so an app that adds or renews its token in a
service worker stays signed in.

- `register`, `ready`, `controller`, `getRegistration`, `update` and
  `unregister` work, with `updatefound`, `statechange` and
  `controllerchange`. The script and its scope are checked as in a browser,
  `Service-Worker-Allowed` included.
- The worker has a thread and an isolate of its own, with `install`,
  `activate`, `fetch` and `message` events, `waitUntil`, `skipWaiting`,
  `clients.claim`, `clients.matchAll` and `postMessage` both ways.
- The `fetch` and `XMLHttpRequest` calls of a controlled page, synchronous
  ones included, go to the worker's `fetch` event first. What it does not
  answer with `respondWith` goes to the network. A frame shown with
  `--frames` counts as a page.
- The worker's own requests follow the same CORS, private address, script
  and time limits as a page's. Its console is the page's.
- A registration and what the worker holds in memory last as long as the
  session: from page to page in a tab of `serve`, `mcp` or `cdp`, and
  among the URLs of one `fetch`. Nothing is written to disk. A session
  keeps up to 16 registrations.
- `caches` is there for pages and workers alike: `open`, `match`, `has`,
  `keys` and `delete`, and on a cache `add`, `addAll`, `put`, `match`,
  `matchAll`, `keys` and `delete`, with `Vary` and the `ignore...` options.
  Workbox's precaching works. Caches last as long as the session. An origin
  may keep 64 MiB. A session may keep 256 MiB, past which the caches of the
  origin used longest ago are dropped.
- A load waits for a registration. It waits for `install` and `activate`
  too when the page uses `ready` or listens for a change, but for no more
  than 2 seconds. A longer install goes on for as long as `--settle` keeps
  the load, and in the session's next load. Between loads a worker rests
  once the `--timeout` of the last load is over.

Not supported: answering navigations, scripts, styles, images or a dedicated
worker's requests, transferring a `MessagePort`, push, background sync, and
the update check a browser makes on navigation.

### Frames

`--frames` on `fetch`, `query`, `serve`, `cdp` and `mcp` makes an `iframe`
show a frame, as a browser's does. Without it an `iframe` is an empty
element: `contentWindow` is `null`, `window.length` is 0 and nothing is
asked of the network.

- A frame has a document, scripts, timers, requests and workers of its own,
  on the page's isolate, under the page's one `--timeout`,
  `--script-timeout` and `--settle`.
- The frame is there as soon as the parser has made its `iframe`: an empty
  `about:blank` document of the showing frame's origin, which that frame
  reaches and may write into.
- What the `iframe`'s `src` or `srcdoc` names is shown once the showing
  document is parsed. A frame shows its own frames first, the deepest
  loading first; each fires `DOMContentLoaded` and `load` at its window,
  then `load` at its `iframe`. The page's own `load` waits for them.
- A frame of the page's origin is reached directly: `contentWindow`,
  `contentDocument`, `frames[i]`, `parent`, `top` and `frameElement` are
  the real things. A frame of another origin is reached only by
  `postMessage`, which takes a copy of the message and names the origin
  that sent it; anything else on its window throws a `SecurityError`. A
  document that forbids being framed with `X-Frame-Options` or
  `frame-ancestors` is not shown, the console of the frame that asked says
  why, and its `iframe` fires `load` all the same.
- A frame moves on to another document when its `src`, `srcdoc` or
  `location` changes, or when a link or form names it as its `target`. The
  document it leaves ends, with its timers and workers.
- A page shows at most 24 frames at a time, four deep. The rest are left
  empty, and the console says so. A frame that is taken out makes room for
  another.
- The scripts of a page may move each frame ten times by themselves, and a
  page shows at most 400 documents in its frames, whoever asks. Each keeps
  about 1 MiB until the page goes.
- [Playwright and Puppeteer](#local-devtools-endpoint) see each frame, run
  scripts in it, and click and type in it.
- The text and HTML a page hands back hold what each frame shows inside its
  `<iframe>`, and the JSON report lists the frames' addresses under
  `frames`.

Not done: an `iframe` a script inserts shows its frame once that script is
done, not within it; `sandbox` and lazy loading are not honored; a script
that a DevTools client adds for new documents reaches only the frames of
the next page; WebDriver and BiDi see the top-level frame only.

### The cache, `robots.txt` and pacing

- A session keeps answers in memory, as HTTP caching has it (RFC 9111).
  How long an answer may be served without asking is what its `Cache-Control`
  or `Expires` says, or, failing both, a tenth of the time since it last
  changed, as browsers guess. A stale answer with an `ETag` or a
  `Last-Modified` is asked about with `If-None-Match` or
  `If-Modified-Since` and served when the server says `304`. Answers that
  say `no-store`, vary on `*`, or are over 4 MiB are not kept; at most 128
  answers and 16 MiB are. `--no-cache` asks every time. Nothing is written
  to disk.
- Identical requests on their way together share one download, the first
  serving the rest, as far as 8 MiB of an answer.
- `--obey-robots` reads each host's `robots.txt` once and does not ask for
  what it refuses (RFC 9309: the group naming Stint or else `*`, the longest
  match winning and `allow` winning a tie, `*` and `$` in patterns), and
  waits the `Crawl-delay` it names between requests. A host without a
  `robots.txt` allows everything; one whose file cannot be had allows
  nothing. Off by default: Stint is a browser, not a crawler.
- `--rate-limit MS` leaves at least that long between two requests to one
  host, robots or no robots.

## Agent skills

Stint ships a skill for coding agents. It teaches the agent to build Stint, pick a command, and connect over `stint mcp`.
The same guide is in four places, one for each agent:

| Agent | File in the repository |
|---|---|
| Claude Code | `.claude/skills/stint/SKILL.md` |
| Codex, and any agent that reads `.agents/skills` | `.agents/skills/stint/SKILL.md` |
| OpenCode | `.opencode/skills/stint/SKILL.md` |
| Cursor | `.cursor/rules/stint.mdc` |

Read the [install guide](docs/agent-skills.html) for the full steps. In short, copy
the folder for your agent into the project you want to use Stint in, or into
your user skills directory.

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
`HTMLElement` with the attributes it reflects and its `on*` handlers, the
attribute objects (`Attr`, `NamedNodeMap`), `DOMRect` and `DOMRectList`,
the live collections (`NodeList`, `HTMLCollection`, `StyleSheetList`) and
`URL` are generated from
[`idl/dom.widl`](crates/stint-webapi/idl/dom.widl),
[`idl/element.widl`](crates/stint-webapi/idl/element.widl) and
[`idl/url.widl`](crates/stint-webapi/idl/url.widl), including `splitText`,
`wholeText`, `URL.parse`, `URL.canParse`, and the File API's
`URL.createObjectURL` and `URL.revokeObjectURL`: a `Blob` is kept under a
`blob:` URL of the page's own, which `fetch`, `XMLHttpRequest`, script
elements and module imports read from what the page holds, until it is
revoked. A dedicated worker's global scope is built the same way, from
[`idl/worker.widl`](crates/stint-webapi/idl/worker.widl): the generator
records where each interface is `[Exposed]`, and gives a worker only what
is exposed to one. So are `EventTarget`, `Event`,
`CustomEvent`, `UIEvent`, `MouseEvent` and `KeyboardEvent`, from
[`idl/events.widl`](crates/stint-webapi/idl/events.widl): the same listener
registers once, `composedPath()` is the path from the target to the
window, and `passive` and `signal` mean what the DOM Standard says. A
collection an attribute marks `[SameObject]` is one object each time, as a
browser's is, and so is an element's `attributes`, its `style`, its
`dataset` and its `classList` (`DOMTokenList`, `CSSStyleDeclaration` and
`DOMStringMap`, from [`idl/cssom.widl`](crates/stint-webapi/idl/cssom.widl)).
The `window` is still bound by hand.

The DOM's errors are `DOMException`s: an `InvalidCharacterError` from
`setAttribute` has that name and that code, is an `Error`, and its
prototype is `DOMException.prototype`. That one interface is bound by
hand, since a thrown value has to be an error as V8 sees one.

The realm also has a standalone `URLSearchParams`, basic web storage,
`document.cookie`, requests through `fetch` and `XMLHttpRequest`, mutation
notifications for common DOM methods, initial intersection observations,
and forward tree walking. `HTML*Element` classes, `Blob`, `FormData`,
`AbortController`, streams, `MessageChannel` and similar platform classes
are made on first use. Shadow roots are not rendered. Controlled
tabs apply basic selector specificity, `!important`, media queries and
constructed stylesheets through `replaceSync` and `adoptedStyleSheets`.
Explicit box dimensions support pixels and
percentages from simple embedded rules and inline styles. Text layout,
flex/grid and external stylesheets are incomplete in the live engine, and
frames load only with [`--frames`](#frames). See [automation](#local-devtools-endpoint)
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

## Before committing

Install Rust, Node.js 20 or later, and Google Chrome. Chrome is a reference
for the test suite. Run these commands from the repository root.

```sh
npm ci --prefix benchmarks --ignore-scripts
./benchmarks/precommit.sh
```

The script stops on errors and does not stage or commit files. It checks
formatting, Clippy, Rust tests, Playwright against Stint and Chrome, the
three-run compatibility baseline, client smoke tests and Git whitespace.
For just the browser tests, build with `cargo build --locked -p stint-cli`
and run `node benchmarks/platform.mjs`. Each engine runs the same
local fixtures and expected results. The fixtures cover DOM, events,
IndexedDB cursors, grid and flex layout, Canvas 2D, software WebGL,
animations, asymmetric and symmetric crypto, sockets, streams, redirects,
uploads, navigation and screenshots.

## Measure it

To check a change against a saved release, run the following with the
demo fixtures installed as described below. The comparison alternates
the two binaries for nine measured runs per page after a warmup. It leaves
the published chart unchanged.

```sh
python3 benchmarks/speed.py --compare target/release/stint-previous
```

For the native layout, WebGL, storage and crypto changes, three trials on
Apple Silicon compared the release build with `7bbffcd`. Each value below
is the median of those three trials. All measured loads succeeded.

| Previous binary location | Previous median page | New median page | Previous sum | New sum |
|---|---:|---:|---:|---:|
| Alongside the new binary in `target/release` | 13.2 ms | 12.7 ms | 928 ms | 917 ms |
| In `/tmp` | 12.3 ms | 12.7 ms | 905 ms | 913 ms |

The direction of the small difference changed between runs. Keep binaries
in the same directory for comparisons. These cold loads measure startup
and page processing. They do not measure shader throughput or key generation.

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
# Rebuild the four-engine chart on Apple Silicon with Chrome installed.
python3 benchmarks/speed.py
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
