# Stint by example

Every command, with an example you can copy and what it prints. Start with
[setup](#1-set-up), then jump to what you need.

| I want to | Use |
|---|---|
| Read a page as text or HTML | [`stint fetch`](#2-read-pages-stint-fetch) |
| Get links, tables, Markdown or matching elements | [`stint query`](#3-extract-data-stint-query) |
| Run JavaScript in a page | [`stint eval`, `stint run`](#4-run-javascript-stint-eval-and-stint-run) |
| Turn a page's requests into an API client | [`stint api`](#5-write-an-api-client-stint-api) |
| Export OpenAPI or test local responses | [`stint contract`](#review-a-saved-contract-offline) |
| Save an image or a PDF | [`stint screenshot`, `stint pdf`](#6-save-images-and-pdfs) |
| Save a file a site gives | [`stint download`](#download-a-file) |
| Find what is wrong with a page | [`stint audit`](#audit-a-page) |
| Get a site's logos, colors and fonts | [`stint brand`](#read-a-sites-brand) |
| Know when a page changes | [`stint watch`](#watch-a-page-for-changes) |
| Read HTML I already saved | [`stint extract`](#7-read-saved-html-stint-extract) |
| Give an AI agent a browser | [`stint mcp`](#8-connect-an-ai-agent-stint-mcp) |
| Call Stint over HTTP, or from Selenium | [`stint serve`](#9-use-it-over-http-stint-serve) |
| Use Playwright, Puppeteer or raw DevTools | [`stint cdp`](#10-use-playwright-or-puppeteer-stint-cdp) |
| Log in, and stay logged in | [Sessions](#11-log-in-and-stay-logged-in) |
| Call it from Rust | [`stint_core`](#12-use-it-from-rust) |

## 1. Set up

Build Stint from the repository's root and put it on your `PATH`:

```sh
cargo build --release -p stint-cli
export PATH="$PWD/target/release:$PATH"
stint --version
```

`stint --help` lists the commands and `stint fetch --help` one command's options.

### The demo shop

The examples use a small local site, so their output is the same for you.
Save this as `shop.py` in an empty folder and run `python3 shop.py` in a
second terminal. It serves `http://127.0.0.1:3000/`. To try a real site,
use its address instead.

<details>
<summary><code>shop.py</code></summary>

```python
import json
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import urlsplit

PAGE = """<!doctype html><html><head><title>Tea shop</title>
<meta name="description" content="A small demo shop">
<style>h1 { color: green } table { width: 300px }</style></head><body>
<h1>Loading</h1>
<p>Open <b>daily</b>. See <a href="/about">about us</a>.</p>
<ul id="teas"></ul>
<table><tr><th>Size</th><th>Price</th></tr><tr><td>Small</td><td>3</td></tr></table>
<input id="search" placeholder="Search"><button id="go">Search</button>
<p id="late"></p>
<script>
fetch('/api/teas?page=1').then(r => r.json()).then(teas => {
  document.querySelector('h1').textContent = 'Tea shop';
  document.querySelector('#teas').innerHTML = teas.map(t => `<li>${t.name}</li>`).join('');
  console.log('loaded', teas.length);
});
fetch('/api/teas/1');
document.querySelector('#go').addEventListener('click', () => {
  const q = document.querySelector('#search').value;
  fetch('/api/search?q=' + encodeURIComponent(q)).then(r => r.json())
    .then(found => { document.title = found.length + ' found'; });
});
setTimeout(() => { document.querySelector('#late').textContent = 'Fresh stock'; }, 500);
</script></body></html>"""
TEAS = [
    {"id": 1, "name": "Assam", "price": 4.5},
    {"id": 2, "name": "Sencha", "price": 6, "sale": True},
]


class Shop(BaseHTTPRequestHandler):
    def do_GET(self):
        path = urlsplit(self.path).path
        kind, status = "application/json", 200
        if path == "/":
            kind, body = "text/html", PAGE
        elif path == "/about":
            kind, body = "text/html", "<title>About</title><h1>About us</h1>"
        elif path == "/api/teas":
            body = json.dumps(TEAS)
        elif path == "/api/teas/1":
            body = json.dumps(TEAS[0])
        elif path == "/api/search":
            body = json.dumps(TEAS[:1])
        else:
            status, body = 404, "{}"
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.end_headers()
        self.wfile.write(body.encode())

    def log_message(self, *args):
        pass


HTTPServer(("127.0.0.1", 3000), Shop).serve_forever()
```

</details>

## 2. Read pages: `stint fetch`

### Text

```sh
stint fetch http://127.0.0.1:3000/
```

```text
Tea shop
Open daily. See about us.
Assam
Sencha
Size	Price
Small	3
Search
```

The tea names come from the page's own `fetch` call: Stint ran its scripts.

### HTML after the scripts ran

```sh
stint fetch --dump html http://127.0.0.1:3000/
```

### Wait for late content

Timers due after the load do not run unless you give the page time. The
shop adds a line after 500 ms:

```sh
stint fetch --settle 1000 http://127.0.0.1:3000/
```

The output now ends with `Fresh stock`. If a page looks incomplete, try
`--settle` first.

When you know what you are waiting for, say so, and the load ends as soon
as it is there:

```sh
stint fetch --wait-selector '#results li' https://example.com/
stint fetch --wait-script 'window.ready === true' https://example.com/
```

If it never comes, Stint prints the page as it is and exits with 1.

### Markdown, data, or one part of the page

```sh
stint fetch --dump markdown http://127.0.0.1:3000/
stint fetch --dump links http://127.0.0.1:3000/
stint fetch --selector h1 http://127.0.0.1:3000/
```

`--dump` also takes `tables`, and `structured` for the title, metadata,
Open Graph, JSON-LD and microdata as JSON.

### Keep cookies between runs

```sh
stint fetch --cookie-jar jar.json https://example.com/
stint fetch --cookie jar.json https://example.com/account
```

`--cookie` also reads the `cookies.txt` of curl and wget, and the JSON that
Puppeteer and Playwright write. The jar can hold logins: only you can read
the file Stint makes, and it should not be shared or committed.

### Skip requests, and run a script first

```sh
stint fetch --block-urls '*://*.example.net/*' --block-urls '*.png' https://example.com/
stint fetch --inject-script 'window.testing = true' https://example.com/
```

A blocked address is not asked for by the page or its scripts. A redirect
to one, and a WebSocket, are not stopped.

### Frames

An `iframe` stays empty unless you ask for what it shows:

```sh
stint fetch --frames --dump html https://example.com/
```

Each `iframe` then loads its document as a frame of its own, and the text
and HTML hold it inside the `<iframe>`. A page shows at most 24 frames,
four deep. See [Frames](README.md#frames).

### Record a page and replay it

```sh
stint fetch --har shop.har http://127.0.0.1:3000/
stint fetch --replay shop.har http://127.0.0.1:3000/
```

The second prints the same page, and works with the shop stopped: every
answer comes from the file. A request that is not in it fails. The file
opens in browser developer tools too. It holds cookies and page contents,
so treat it as a login.

### Load less, or nothing private

```sh
stint fetch --block-list easylist.txt https://example.com/
stint fetch --cache-dir ~/.cache/stint https://example.com/
stint fetch --block-private-networks http://127.0.0.1:3000/
stint eval --timezone Asia/Tokyo about:blank --script 'new Date().getTimezoneOffset()'
```

The third is refused, whatever name the address goes by. Use it whenever
someone else chooses the addresses. The last prints `-540`.

### Obey robots.txt, and do not hurry

```sh
stint fetch --obey-robots --rate-limit 500 https://example.com/
```

With `--obey-robots`, a page a host's `robots.txt` refuses is not asked
for, and the exit code says the load could not happen. `--rate-limit` waits
at least that many milliseconds between requests to one host. Both are off
by default. See [the cache, robots.txt and pacing](README.md#the-cache-robotstxt-and-pacing).

### Without scripts or timers

```sh
stint fetch --no-scripts http://127.0.0.1:3000/
stint fetch --no-timers http://127.0.0.1:3000/
```

Without scripts the heading is still `Loading` and the list is empty.

### What the page logged

```sh
stint fetch --dump none --console http://127.0.0.1:3000/
```

```text
[log] loaded 2
```

This goes to stderr, and includes uncaught errors. It is the first thing
to check when a page does not work.

### JSON, for scripts

One line per page:

```sh
stint fetch --json --dump none http://127.0.0.1:3000/ http://127.0.0.1:3000/about
```

```json
{"url":"http://127.0.0.1:3000/about","status":200,"challenge":false,"mime":"text/html","bytes":37,"state":"loaded","error":null,"scripts":0,"script_errors":0,"timers":0,"pending_timers":0,"timings":{"response_ms":0,"dom_content_loaded_ms":2,"load_ms":2},"console":[]}
```

With `--dump text` or `--dump html`, the object also has a `text` or `html`
field. `state` is one of:

| `state` | Meaning |
|---|---|
| `loaded` | The whole page arrived and its load event fired. The page may still change: see `pending_timers` |
| `truncated` | The network ran out of time or bytes, or `--timeout` ended the settle wait while timers were pending. What arrived was parsed. See `error` |
| `script-limit` | Scripts were stopped. The rest was parsed without them |
| `script-error` | The load event fired, but a script failed and most of the text the server sent is gone, or the page shows none. See `error`, and try `--no-scripts` |
| `failed` | Nothing could be loaded. See `error` |

`loaded` does not mean the page is complete. `pending_timers` counts the
timers still waiting to run when the load ended, across every frame. A
page that fills in its content from a timer reports `loaded` with a
pending timer until `--settle` is long enough for it to run. `timers`
counts the timer callbacks that did run.

### What the text output leaves out

`stint fetch`, `stint extract` and the `text` format of `stint query`, the
server and the MCP tools leave out text the page hides with:

- the `hidden` attribute
- `display: none`, with the `@media` rules that match the page's viewport
  (1280 by 720 unless you set one)
- `visibility: hidden`, but not what is set back to `visible` inside it

These count wherever a page sets them: inline, in a `<style>` block, in an
external stylesheet or one it imports, in rules a script adds with
`insertRule` or `adoptedStyleSheets`, and in the styles of a frame shown
with `--frames`, which apply to that frame alone.

External stylesheets are extra requests, made after the page has loaded and
only for text. A page may use 64 of them, up to 4 MiB each and 16 MiB
together, and a read waits at most 5 seconds. One that cannot be had is
named on the console, and the text is printed without it. To ask for none:

```sh
stint fetch --no-stylesheets http://127.0.0.1:3000/
```

Each block is on a line of its own, and so is each item of a flex or grid
container, as in a browser's `innerText`. The items of an `inline-flex` or
`inline-grid` one have a space between them, so that a sentence stays whole.

Text hidden in any other way is still printed: `opacity: 0`, text placed
off screen, `aria-hidden` and a closed `<details>`.

The Markdown, article, headings and tables formats, text read through a
selector and the text of `extract` fields follow the same rules. A field
skips hidden elements and takes the first one shown, or `null`. Reading an
`attribute` still works on a hidden element, `links` still lists hidden
links, and naming a `script` in a selector still gives its source. For the
raw text of a hidden element, use `stint eval`.

The `snapshot` format follows them too, and also leaves out `aria-hidden`
elements. A control hidden behind a styled label, as some checkboxes and
file inputs are, is not in the outline, but a selector still reaches it.

`innerText` inside a page goes by `hidden` and inline styles alone. Do not
rely on any of this to keep hidden text from an agent.

### Many pages, one process

This is the fastest way to read many pages: they share the process, its
connections and its cookies.

```sh
printf '%s\n' http://127.0.0.1:3000/ http://127.0.0.1:3000/about | stint fetch --stdin --json --dump text
```

A program can keep stdin open, write one address, and read one line back:

```python
# many.py
import json
import subprocess

stint = subprocess.Popen(
    ["stint", "fetch", "--stdin", "--json", "--dump", "text"],
    stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
)
for path in ["/", "/about"]:
    stint.stdin.write(f"http://127.0.0.1:3000{path}\n")
    stint.stdin.flush()
    page = json.loads(stint.stdout.readline())
    print(page["status"], page["text"].splitlines()[0])
stint.stdin.close()
stint.wait()
```

```text
200 Tea shop
200 About us
```

Use separate processes for unrelated users, since cookies are shared.

### Headers, language, browser identity and proxy

```sh
stint fetch --header 'Authorization: Bearer TOKEN' --header 'X-Team: tea' http://127.0.0.1:3000/
stint fetch --language 'de-DE,de;q=0.9' http://127.0.0.1:3000/
stint fetch --user-agent 'my-crawler/1.0' http://127.0.0.1:3000/
stint fetch --browser chrome --platform windows http://127.0.0.1:3000/
stint fetch --proxy none http://127.0.0.1:3000/
```

- `--header` is sent with every request the page causes, so use a secret
  only on pages whose resources you trust.
- `--browser` takes `chrome`, `firefox` or `safari`. `--platform` takes
  `windows`, `macos`, `linux`, `android` or `ios`.
- For a proxy, pass its address: `--proxy http://127.0.0.1:8080`.
  `none` connects directly. The default follows your environment.

### Limits

```sh
stint fetch --timeout 5 --script-timeout 2 --max-bytes 1000000 http://127.0.0.1:3000/
```

Times are in seconds. The defaults are 30 seconds for a load, 10 for one
script and 16 MiB for a document.

### Errors and exit codes

| Exit code | Meaning |
|---|---|
| 0 | Every page loaded, including pages that answered 404 or 500 |
| 1 | A page could not be loaded, a wait was in vain, or nothing matched `--selector` |
| 2 | The command line is wrong |
| 22 | A page answered 400 or more, with `--fail-on-http-error` |

An HTTP error still prints the body, and is named on stderr. In a script,
check `status` in the JSON too:

```sh
stint fetch --json --dump none http://127.0.0.1:3000/nope | python3 -c 'import json, sys; print(json.load(sys.stdin)["status"])'
```

```text
404
```

If `challenge` is `true`, the site wants to verify a browser. Use its
official API, or [save the page yourself](#7-read-saved-html-stint-extract).

## 3. Extract data: `stint query`

### Elements by CSS selector

```sh
stint query http://127.0.0.1:3000/ --selector '#teas li'
```

```json
["Assam","Sencha"]
```

### Links

```sh
stint query http://127.0.0.1:3000/ --format links
```

```json
[{"href":"http://127.0.0.1:3000/about","text":"about us"}]
```

`--format map` lists only addresses of the same site, each once and without
its fragment:

```json
["http://127.0.0.1:3000/about"]
```

### Tables

```sh
stint query http://127.0.0.1:3000/ --format tables
```

```json
[[["Size","Price"],["Small","3"]]]
```

That is a list of tables, each a list of rows, each a list of cells.

### Title and meta tags

```sh
stint query http://127.0.0.1:3000/ --format metadata
```

```json
{"canonical":null,"meta":[{"content":"A small demo shop","name":"description"}],"title":"Tea shop","url":"http://127.0.0.1:3000/"}
```

### Markdown, text and HTML

```sh
stint query http://127.0.0.1:3000/ --format markdown
stint query http://127.0.0.1:3000/ --format text
stint query http://127.0.0.1:3000/ --format html
stint query --settle 1000 http://127.0.0.1:3000/ --selector '#teas li'
```

Markdown keeps headings, links, lists and emphasis. It does not lay out
tables, so use `--format tables` for those.

## 4. Run JavaScript: `stint eval` and `stint run`

### One expression

```sh
stint eval http://127.0.0.1:3000/ --script 'document.title'
```

```json
"Tea shop"
```

### Await a promise

The result is printed as JSON. A promise is awaited:

```sh
stint eval http://127.0.0.1:3000/ --script 'fetch("/api/teas").then(r => r.json())'
```

```json
[{"id":1,"name":"Assam","price":4.5},{"id":2,"name":"Sencha","price":6,"sale":true}]
```

### A script file

The value of the last expression is printed.

```js
// names.js
Array.from(document.querySelectorAll('#teas li'), li => li.textContent.toUpperCase());
```

```sh
stint run names.js --url http://127.0.0.1:3000/
```

```json
["ASSAM","SENCHA"]
```

Without `--url`, the file runs in a blank page.

### Fill a form and click

```js
// search.js
(async () => {
  document.querySelector('#search').value = 'assam';
  document.querySelector('#go').click();
  while (document.title === 'Tea shop') await new Promise(done => setTimeout(done, 20));
  return document.title;
})();
```

```sh
stint run search.js --url http://127.0.0.1:3000/
```

```json
"1 found"
```

## 5. Write an API client: `stint api`

Many pages arrive almost empty and then ask their own server for the data.
`stint api` finds those requests, so a script can ask for the data itself
instead of reading it off the page.

It works in four steps:

1. **Load.** The page is loaded and its scripts run, as with `stint fetch`.
2. **Watch.** Each `fetch` and `XMLHttpRequest` call the page makes is
   noted. `--settle MS` keeps watching after the load (1000 by default), so
   raise it for a page that asks late: `--settle 5000`.
3. **Group.** Calls to one path become one endpoint. Parts that look like
   identifiers become parameters, and the answers of all its calls are
   merged into one description of their structure.
4. **Write.** The description is printed as JSON. With `-o` a ready client
   is written too.

### See what a page requests

```sh
stint api http://127.0.0.1:3000/
```

It prints each endpoint with its parameters and a JSON Schema of its
answer. This is one of the two, shortened:

```json
{
  "method": "GET",
  "path": "/api/teas/{tea_id}",
  "query": [],
  "calls": 1,
  "statuses": [200],
  "mime": "application/json",
  "response": {
    "type": "object",
    "properties": {"id": {"type": "integer"}, "name": {"type": "string"}, "price": {"type": "number"}},
    "required": ["id", "name", "price"]
  }
}
```

The page asked for `/api/teas/1`. The number became a parameter.

| Field | What it says |
| --- | --- |
| `path` | The address without the origin. `{tea_id}` is a part you fill in. |
| `query` | The names after `?`. `always_sent` is false when only some calls had it. |
| `calls` | How many times the page asked. |
| `statuses` | The HTTP statuses it got. |
| `mime` | The type of the answer. |
| `response` | A JSON Schema of the answer: its fields and their types. |

The values the page sent and received are left out, so a report can be
shared after a look through it. To see the values, open the
site in a browser and look at its network panel.

Save the report, or list only the paths with [jq](https://jqlang.org):

```sh
stint api http://127.0.0.1:3000/ > api.json
jq -r '.endpoints[] | "\(.calls)  \(.path)"' api.json
```

### Review a saved contract offline

Use the tea shop's `api.json` from above. These commands only read files.
Redirect each output to a new file you want to keep.

```sh
stint contract openapi api.json --title "Tea shop" --api-version 1.0.0 > openapi.json
stint contract docs api.json > reference.md
stint contract fixtures api.json > cases.json
stint contract test api.json cases.json --require-all
printf '%s\n' '{"id":2,"name":"Sencha","price":5}' > tea.json
stint contract verify api.json '/api/teas/{tea_id}' tea.json
```

The OpenAPI 3.1 document keeps path parameters, observed status codes and
the inferred JSON response shape. Query fields stay optional.
`x-stint-always-sent` describes what the sample contained. Stint merges
successful response shapes for a route, so review the schemas if different
status codes have different bodies. Error responses get descriptions only.
Review literal paths and field names before sharing a report.

`fixtures` writes an array of synthetic `{"path": "...", "response": ...}`
cases. Replace or extend them with sanitized examples from your own tests.
Generated examples exercise the inferred schema alone. The suite checks
each case, reports failures by index and field path, and lists untested
paths with known schemas. `--require-all` fails on missing coverage.
Additional fields are allowed. The checker supports Stint's own schema
subset, including nested arrays, dictionaries, optional and nullable fields.

Compare reports from two versions using the same local scenarios.

```sh
stint contract diff api.json next.json
stint contract diff api.json next.json --fail-on-any
```

The JSON result splits potential breaks from other changes. Missing paths,
removed parameters, lost successful statuses, changed media types, fields
becoming optional and broader response types merit review. A change in
sample coverage can also cause a warning. Call counts are ignored.
Exit status 0 means the check passed, 1 means a comparison or fixture
failed, and 2 means unusable input. Treat an empty report as insufficient
evidence when setting up a baseline.

### When `endpoints` is empty

The page made no request that Stint can see. The usual reasons are:

- the data was already in the HTML, so `stint query` can read it;
- the request comes later: try `--settle 5000`;
- a script stopped with an error: `stint fetch --console URL` shows it;
- the page uses `POST` or another domain, which the report leaves out, or a
  WebSocket, which the endpoint report also excludes;
- the site wants a login or answered with a check for robots.

### Write a client

The file's extension picks the language. An existing file is never
overwritten.

```sh
stint api -o shop_client.py http://127.0.0.1:3000/
stint api -o shop_client.mjs http://127.0.0.1:3000/
stint api -o shop_client.ts http://127.0.0.1:3000/
```

```python
# use_client.py
from shop_client import Client

shop = Client("http://127.0.0.1:3000")
print(shop.get_teas({"page": 1})[0]["name"])
print(shop.get_teas_by_id(1)["price"])
```

```js
// use_client.mjs
import {Client} from './shop_client.mjs';

const shop = new Client('http://127.0.0.1:3000');
console.log((await shop.getTeas({page: 1}))[0].name);
console.log((await shop.getTeasById(1)).price);
```

Both print `Assam` and `4.5`. If the API needs a login, pass its headers:
`Client(origin, headers={"Authorization": "Bearer ..."})` in Python,
`new Client(origin, {headers: {Authorization: 'Bearer ...'}})` in
JavaScript.

### Cover several pages, and check the endpoints

```sh
stint api --check http://127.0.0.1:3000/ http://127.0.0.1:3000/about
```

Pages must be of one origin. `--check` requests each endpoint again
without cookies and adds `"check": "ok"`, or the reason it failed, and
then exits with 1. `HTTP 401` there means the endpoint needs a login.

To include requests that only a click causes, use the
[MCP `api` tool](#8-connect-an-ai-agent-stint-mcp).

### The simpler forms

`fetch` can list the calls in its report, or write a small JavaScript
module with one `get(base, path, query)`:

```sh
stint fetch --json --dump none --trace-api http://127.0.0.1:3000/
stint fetch --dump none --api-client paths.mjs http://127.0.0.1:3000/
```

The trace shows paths as they were, identifiers included.

## 6. Save images and PDFs

```sh
stint screenshot http://127.0.0.1:3000/ -o shop.png
stint screenshot http://127.0.0.1:3000/ --format jpeg -o shop.jpg
stint screenshot --settle 6000 http://127.0.0.1:3000/ -o slow.png
stint screenshot --full-page http://127.0.0.1:3000/ -o whole.png
stint pdf http://127.0.0.1:3000/ -o shop.pdf
```

Images are 1280 × 720, the first screen, or the whole page with
`--full-page`. The PDF has one page unless you ask for paper. Existing
files are not overwritten: `File exists` means you need another name.

```sh
stint screenshot http://127.0.0.1:3000/ --selector '#teas' --scale 2 -o teas.png
stint screenshot http://127.0.0.1:3000/ --viewport 390x844 --dark -o phone.png
stint screenshot http://127.0.0.1:3000/ --clip 0,0,400,200 --transparent -o corner.png
stint pdf http://127.0.0.1:3000/ --paper a4 --landscape --margin '1cm 2cm' -o a4.pdf
stint pdf http://127.0.0.1:3000/ --paper letter --header '{title}' --footer '{page} of {pages}' -o letter.pdf
```

`stint screenshot --help` and `stint pdf --help` list the rest, and
[native snapshots](README.md#native-snapshots) says which renderer honors
what.

Both keep running the page for up to two seconds after it loads, so late
values can arrive. If some are still missing, raise that with `--settle`,
in milliseconds. It goes after `screenshot` or `pdf`, not before.

On macOS WebKit draws the page. The built-in renderer used elsewhere
approximates layout. For exact CSS there, see [native snapshots](README.md#native-snapshots) for the
optional Chrome and WeasyPrint renderers.

## Download, audit and watch

### Download a file

```sh
stint download https://example.com/report.pdf
stint download https://example.com/report.pdf -o reports/
stint download https://example.com/reports --click '#latest' --cookie cookies.txt -o latest.pdf
```

The file gets the server's name for it, or yours. With `--click`, Stint
opens the address as a page, clicks, and saves what that gives. Nothing is
written over, and `--max-bytes` limits the size.

### Audit a page

```sh
stint audit http://127.0.0.1:3000/
stint audit http://127.0.0.1:3000/ --links --json
stint audit http://127.0.0.1:3000/ --fail-on warning
```

It looks at how the page is found in a search, who can use it, what it
costs to load and what its server leaves open, and names the elements each
finding is about. `--links` follows up to 200 links and names the broken
ones. `--fail-on` exits with 1 for a finding as bad as that, for use in
CI. These are fixed rules: a page without findings is not proven good, and
colors and contrast are not judged.

### Read a site's brand

```sh
stint brand example.com
stint brand https://example.com/ | jq '.logo, .colors.primary'
```

It prints one JSON object, read from the page itself, without an account or
another service:

| Key | Holds |
|---|---|
| `name`, `domain`, `description`, `slogan`, `language` | What the page calls itself |
| `logo`, `logos` | The likeliest logo, then the others. Each has a `url`, or an `svg` drawn in the page. A `declared` one is from the page's JSON-LD |
| `icons`, `images` | The icons it names, and its pictures for link previews |
| `colors` | `primary`, `background`, `text`, `link`, and a `palette` with how many elements have each |
| `fonts` | Each family in use, what for, its files, and whether it is from `google`, `adobe`, the `site` or the `system` |
| `styleguide` | `light` or `dark`, the type of `h1` to `h4` and `p`, and the look of buttons and links |
| `socials`, `links` | Profiles elsewhere, and the about, careers, contact, blog, pricing, docs, privacy and terms pages |
| `company` | Legal name, email, phone, address, founding date, ticker and employees, where the page states them |

The logo, the primary color and the main button are picked by fixed rules, so
look at them before you print them on anything. A page does not say what it
leaves out: that is `null`, and Stint does not guess an industry or look a
company up. It reads the external stylesheets for this. A page that answers
with an error, such as a check for robots, is refused with exit code 1.

### Watch a page for changes

```sh
stint watch http://127.0.0.1:3000/ --state shop.txt
stint watch http://127.0.0.1:3000/ --selector '#teas' --every 60
```

The first remembers the page in a file. Run it again, from `cron` say, and
it prints the lines that went with `-` and those that came with `+`, and
exits with 1 if there are any, or 2 if the page could not be read. With `--every` it keeps going until you stop
it. `--format` compares links, tables or Markdown instead of text.

### Complete commands in your shell

```sh
stint completions zsh > ~/.zfunc/_stint
```

It writes the script for `bash`, `zsh`, `fish`, `elvish` or `powershell`.

## 7. Read saved HTML: `stint extract`

No network and no scripts:

```sh
echo '<h1>Saved</h1><p>page</p>' | stint extract
```

```text
Saved
page
```

For a file, use `stint extract < page.html`. On macOS,
`pbpaste | stint extract` reads HTML you copied.

## 8. Connect an AI agent: `stint mcp`

Follow the [Codex, Claude Code or Google Antigravity setup](README.md#connect-an-ai-agent).
Start the [demo shop](#the-demo-shop) and keep one MCP session open.
Ask your agent to search for Assam and identify the search endpoint.
Here is the sequence the agent can use.

| Tool | JSON arguments | What to check |
|---|---|---|
| `api` | `{"url":"http://127.0.0.1:3000/"}` | Initial same-origin GET requests |
| `snapshot` | `{"interactive":true}` | Search field and button selectors |
| `fill` | `{"selector":"#search","value":"Assam"}` | Field updated |
| `click` | `{"selector":"#go"}` | Search triggered |
| `wait_for` | `{"selector":"title","text":"1 found"}` | Asynchronous result arrived |
| `read` | `{"format":"metadata"}` | Title is `1 found` |
| `api` | `{}` | `GET /api/search` includes the query parameter `q` |

### MCP tool reference

| Tool | Arguments | Does |
|---|---|---|
| `navigate` | `url` | Opens a page in the session's tab |
| `fetch` | `url`, `format`, `selector` | Opens a page and extracts from it |
| `read` | `format`, `selector`, `maxTokens`, `part` | Extracts from the open page. With `maxTokens`, text and Markdown come in parts of about that size |
| `snapshot` | `selector`, `interactive`, `limit`, `diff` | Returns a compact outline or changed controls |
| `wait_for` | `selector`, `text`, `absent`, `script`, `timeout` | Waits for a DOM condition, or until a script says something true |
| `wait` | `time` | Keeps the page running for some milliseconds |
| `reload` | | Opens the page again |
| `click` | `selector` | Clicks the first match. If that sends a form, opens the page it leads to |
| `fill` | `selector`, `value` | Sets a field |
| `fill_form` | `fields`, `submit` | Fills in several fields by name, id, label, placeholder or selector, and sends the form if `submit` is true |
| `type` | `selector`, `text` | Types key by key, for fields that listen to keys |
| `press` | `key`, `selector` | Presses a key such as `Enter`, `Escape` or `ArrowDown` |
| `select` | `selector`, `value` or `label` | Chooses an option of a `select` |
| `check` | `selector`, `checked` | Checks or unchecks a box |
| `hover` | `selector` | Moves the pointer over an element |
| `scroll` | `selector` or `y` | Scrolls to an element, a height or the end of the page |
| `set_files` | `selector`, `files` | Selects inline files by name and base64 data. Pass an empty array to clear them |
| `evaluate` | `script` | Runs JavaScript and returns its result |
| `tabs` | `action`, `tab`, `url` | Lists the tabs, or with `new`, `switch` and `close` changes them |
| `downloads` | `download` | Lists the files pages gave, or reads one by its number |
| `audit` | `url`, `links` | Says what is amiss with the page |
| `brand` | `url` | Reads the site's logos, colors, fonts, profiles and company details |
| `console` | | What the page said since this was last asked, errors included |
| `get_cookies` | | The session's cookies. They are the login |
| `set_cookies` | `cookies` | Takes cookies as `get_cookies` lists them |
| `clear_cookies` | | Forgets them |
| `screenshot` | `settle`, `fullPage`, `selector`, `scale`, `dark` | Returns a PNG, once late values have had up to `settle` ms to arrive (2000 unless given) |
| `api` | `url`, `language` | Describes the page's endpoints, or writes a client |

`format` takes the same values as `stint query`. For `api`, `language` is
`javascript`, `typescript` or `python`.

### Read less on each turn

```sh
stint query http://127.0.0.1:3000/ --format snapshot
stint query http://127.0.0.1:3000/ --format snapshot --selector body
```

The result includes up to 100 semantic nodes in document order, plus
`truncated`. With this format, a selector scopes the snapshot to the first
matching element. A typical entry is
`{"selector":"#go","role":"button","name":"Search"}`.

In an MCP session, open the demo shop, then call these tools in order.

| Tool | Arguments |
|---|---|
| `snapshot` | `{"interactive":true,"limit":40}` |
| `fill` | `{"selector":"#search","value":"Assam"}` |
| `click` | `{"selector":"#go"}` |
| `wait_for` | `{"selector":"#late","text":"Fresh stock","timeout":1500}` |
| `snapshot` | `{"interactive":true,"limit":40,"diff":true}` |

The demo changes its title and a paragraph, so the controls can be unchanged.
Use `read` for prose. The dedicated `snapshot` tool keeps one baseline per tab.
A successful diff advances it. It returns added and changed nodes and removed
selectors. A full navigation clears it. Keep the same scope, interactive
flag and limit (1–500). Truncated snapshots cannot be compared. Narrow the
scope or increase the limit and take a fresh snapshot first.

Selectors identify positions when a unique simple ID is unavailable. Check
the current page again after a reorder. This DOM outline uses implicit roles,
ARIA labels, label elements and some control states. It skips hidden attributes
and common inline hiding styles, but does not compute all CSS or a complete
accessibility tree. It omits form values. Text, labels and IDs are still
untrusted page content and may contain private information.

`wait_for` checks DOM presence, optionally with a case-sensitive text
substring. Use `absent:true` without text to wait for removal. The polling
budget defaults to 3000 ms and accepts 0–30000 ms. A zero budget checks once.

### Try it without a client

MCP is one JSON message per line. This session records a page's requests,
searches, and asks for a client that includes the search:

```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"api","arguments":{"url":"http://127.0.0.1:3000/"}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"fill","arguments":{"selector":"#search","value":"assam"}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"click","arguments":{"selector":"#go"}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"evaluate","arguments":{"script":"document.title"}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"api","arguments":{"language":"python"}}}
```

Save it as `session.jsonl` and run:

```sh
stint mcp < session.jsonl
```

The fifth answer holds `"1 found"`, and the sixth a client with a
`get_search` method.

## 9. Use it over HTTP: `stint serve`

Start it in one terminal. It listens on this machine only.

```sh
stint serve --port 4444
```

`localhost` works in place of `127.0.0.1`. To answer only those who know a
secret, set it before you start the server, and send it with every request:

```sh
export STINT_TOKEN=$(openssl rand -hex 16)
stint serve --port 4444
```

```sh
curl -H "Authorization: Bearer $STINT_TOKEN" http://127.0.0.1:4444/v1/health
```

### Extract with curl

```sh
curl -d '{"url":"http://127.0.0.1:3000/","format":"links"}' http://127.0.0.1:4444/fetch
curl -d '{"url":"http://127.0.0.1:3000/","selector":"#teas li"}' http://127.0.0.1:4444/fetch
```

```json
{"content":"[\"Assam\",\"Sencha\"]","status":200,"url":"http://127.0.0.1:3000/"}
```

`content` is a string. For selectors, links, metadata and tables it holds
JSON, so parse it once more.

### Versioned local HTTP API

Start `stint serve --port 4444` and the local tea shop from section 1.
Beside the one token, it has no user authentication or tenant isolation.
[Who may connect](README.md#who-may-connect) says how to let other
machines in. Requests with
a browser Origin header are rejected. The existing `/fetch`, WebDriver
and MCP endpoints continue to work.

```sh
base=http://127.0.0.1:4444/v1
curl -s "$base/health"
curl -s "$base/scrape" --json '{
  "url":"http://127.0.0.1:3000/",
  "formats":["markdown","links","metadata","tables","headings","snapshot"],
  "fields":{"teas":{"selector":"#teas li","all":true}}
}'
```

`status` is the HTTP status of the loaded document. `url` is its loaded
address. `data` contains one value per requested format and, if requested,
a `fields` object or array. JSON results are already decoded. A successful
API call can still describe a page with a 404 status. What fails answers
`{"error":"…","code":"…"}`, where `code` is `load_failed`, `wait_timeout`,
`action_failed`, `script_failed`, `unknown_session`, `too_large`, `too_many`
or another that names the reason. Requests are served side by side, those
of one session in turn.

| Method and path under `/v1` | Result |
|---|---|
| GET `/health` | Stint version, formats and batch limit |
| GET `/openapi.json` | This API as an OpenAPI document, for client generators |
| POST `/scrape` | Multiple formats from one rendered page. Defaults to Markdown when fields and formats are absent |
| POST `/extract` | Named CSS fields, optionally repeated for each row |
| POST `/batch/scrape` | Ordered results for 1–20 explicit URLs, one isolated tab per item |
| POST `/parse` | Static extraction from an HTML string, without executing its scripts |
| POST `/content`, `/markdown`, `/links` | Rendered HTML, Markdown or links |
| POST `/map` | Unique same-origin HTTP(S) links on this page, with fragments removed. `sitemap` (`include` or `only`) adds the site's sitemaps, and `search` keeps the addresses that hold a text |
| POST `/evaluate` | What a `script` comes to in the page |
| POST `/screenshot`, `/pdf` | Base64 PNG or PDF in the JSON response, or the file itself when `Accept` is `image/png`, `image/jpeg` or `application/pdf` |
| POST `/download` | The file at an address, or what the `actions` on a page give, as Base64. Raw when `Accept` is `application/octet-stream` |
| POST `/audit` | What is amiss with a page. `"audit":{"links":true}` follows its links |
| POST `/brand` | A site's logos, colors, fonts, profiles and company details |
| POST `/crawl` | Start reading a site, page after page |
| GET `/crawl`, `/crawl/{id}` | The crawls, or one with its results from `?offset=` up to `?limit=` |
| DELETE `/crawl/{id}` | Stop one |
| POST `/sessions` | A new tab and session ID |
| GET `/sessions`, `/sessions/{id}` | The open sessions, or where one is |
| GET, PUT, DELETE `/sessions/{id}/cookies` | A session's cookies, as Playwright writes them |
| DELETE `/sessions/{id}` | Close a tab and release its state |

Use `formats` on the general routes. Shortcuts such as `/content` already
choose a format. The available keys are `text`, `html`, `markdown`, `links`,
`metadata`, `tables`, `snapshot`, `images`, `headings`, `article`, `jsonld`,
`products`, `map`, `console`, `cookies`, `chunks`, `downloads`, `har`,
`audit`, `brand`, `png`, `jpeg` and `pdf`. `chunks` is the page's Markdown in parts of about
`maxTokens` (500 unless given), each with the headings it stands under, for
search indexes and language models. Tokens are estimated. Article extraction prefers
`article`, then `main`, then the body, removing common navigation and hidden
elements. Products come from explicit JSON-LD Product records, including
arrays and graphs. Invalid JSON-LD blocks are skipped. These are deterministic
rules and cannot infer missing product details.

#### How a page is asked for

The routes that load a page take these too:

| Key | Does |
|---|---|
| `headers`, `cookies`, `userAgent` | Go with the requests. A cookie without a domain is for the page's address |
| `timeout` | Milliseconds the load may take, up to 120,000 |
| `block` | Addresses not to ask for, `*` standing for anything |
| `scripts` | `false` leaves the page's scripts out |
| `initScript` | Runs before the page's own scripts |
| `waitFor` | `{"selector":"…"}` or `{"script":"…"}`, with a `timeout` of its own |
| `script` | Runs last. Its result is in `data` as `result` |
| `bestAttempt` | Answers what there is when a wait or an action fails, with a `warning` |
| `retries` | Up to 5 more tries when a server fails or is busy, waiting longer each time or as long as it says |
| `fullPage` | Pictures the whole page |
| `picture` | `scale`, `dark`, `transparent`, `quality`, `selector` or `clip` of a PNG or JPEG |
| `paper` | `paper`, `landscape`, `margin`, `pages`, `header`, `footer`, `noBackground` and `scale` of a PDF |

`/screenshot` and `/pdf` also take `html`, a document to draw in place of
a `url`:

```sh
curl -s "$base/pdf" -H 'Accept: application/pdf' --json '{
  "html":"<h1>Invoice 7</h1><p>Two teas</p>",
  "paper":{"paper":"a4","footer":"{page} / {pages}"}
}' -o invoice.pdf
```

```sh
curl -s "$base/scrape" --json '{
  "url":"http://127.0.0.1:3000/",
  "headers":{"Accept-Language":"de"},
  "block":["*.png"],
  "waitFor":{"selector":"#late","timeout":3000},
  "script":"document.title",
  "formats":["text","console"]
}'
curl -s "$base/evaluate" --json '{"url":"http://127.0.0.1:3000/","script":"document.links.length"}'
curl -s "$base/screenshot" -H 'Accept: image/png' --json '{"url":"http://127.0.0.1:3000/","fullPage":true}' -o shop.png
```

#### Crawl a site

```sh
crawl=$(curl -s "$base/crawl" --json '{
  "url":"http://127.0.0.1:3000/",
  "limit":20, "maxDepth":2, "exclude":["/cart*"], "delay":200,
  "scrape":{"formats":["markdown","metadata"]}
}' | jq -r .id)
curl -s "$base/crawl/$crawl?offset=0&limit=20"
curl -X DELETE "$base/crawl/$crawl"
```

A crawl stays on the site, follows its links and reads its sitemaps, and
obeys `robots.txt` unless `obeyRobots` is `false`. `include` and `exclude`
take patterns, those with a leading `/` for the path. `subdomains` widens
it, `concurrency` (1–8, 2 unless given) says how many pages are read at
once, and `scrape` holds what to read of each as `/scrape` has it. Results
stay in memory: up to 8 crawls of 64 MiB each, an hour after they end.
Ask again for more.

To be told instead, name a `webhook`:

```json
{"url":"https://example.com/","webhook":{
  "url":"https://hooks.example.com/stint",
  "headers":{"X-Secret":"…"},
  "events":["page","completed"]}}
```

It gets a `POST` for each page, for the end, or for the end alone when
`events` is left out. It is tried three times, and a crawl that could not
tell it says so in its `warnings`. The secret header is how the receiver
knows it was you.

#### Rows and supplied HTML

```sh
curl -s "$base/extract" --json '{
  "url":"http://127.0.0.1:3000/",
  "rows":"#teas li",
  "fields":{"tea":{}},
  "limit":10
}'
curl -s "$base/parse" --json '{
  "html":"<article><h1>Tea</h1><p>Fresh stock</p></article>",
  "formats":["article","text","markdown"],
  "fields":{"heading":{"selector":"h1"}}
}'
```

Each field reads text from its first match, or an attribute when supplied
as `"attribute":"href"`. Set `all` to true for an array. Missing matches
produce null or an empty array. An omitted selector uses the row itself.
The default limit of 100 applies to rows, matches per field, images,
headings, JSON-LD blocks, products and map entries. Use 1–1000. The
snapshot format has its own 100-node cap. Static parsing accepts no URL,
session, viewport, actions, timers, binary formats, map or snapshot.
Relative links in supplied HTML may stay relative.

#### Batch requests and comparisons

```sh
curl -s "$base/batch/scrape" --json '{
  "urls":["http://127.0.0.1:3000/","http://127.0.0.1:3000/about"],
  "formats":["metadata","headings"]
}'
curl -s "$base/scrape" --json '{
  "url":"http://127.0.0.1:3000/about",
  "formats":["headings"],
  "previous":{"headings":[{"level":1,"text":"About"}]}
}'
```

Batch processing is synchronous. Check each entry in `results` for `error`.
Batches accept no actions, session or previous data. For single requests,
pass a saved `data` object as `previous`. The response lists newly requested
or changed top-level keys in `changed`. Unrequested keys are ignored.

#### Keep a page open

```sh
session=$(curl -s "$base/sessions" --json '{}' | jq -r .session)
curl -s "$base/scrape" --json "{
  \"session\":\"$session\",\"url\":\"http://127.0.0.1:3000/\",
  \"viewport\":[1280,720],\"settle\":100,\"formats\":[\"metadata\"]
}"
curl -s "$base/scrape" --json "$(jq -n --arg id "$session" '{
  session:$id, formats:["metadata"], actions:[
    {name:"fill",arguments:{selector:"#search",value:"Assam"}},
    {name:"click",arguments:{selector:"#go"}},
    {name:"wait_for",arguments:{selector:"#late",text:"Fresh stock",timeout:1500}}
  ]}')"
curl -X DELETE "$base/sessions/$session"
```

A session without a URL reuses its current page. Actions use the MCP
arguments from section 8. They can submit forms. An error does not undo
earlier actions. Close sessions explicitly. Up to 16 can remain open
until the server exits. Keep IDs private. This service is intended for
trusted clients.

Each viewport dimension accepts 1–4096 pixels. The settle budget is 0–5000 ms.
Requests allow 64 fields, 50 actions and a 2 MiB JSON body. Keep output
below 16 MiB, including Base64 overhead. This size check happens after
extraction and does not bound peak memory.

### MCP over HTTP

Point a client that supports Streamable HTTP at
`http://127.0.0.1:4444/mcp`.

### Selenium

The Node examples from here on need their client library. The repository
pins tested versions: run `npm ci --prefix benchmarks --ignore-scripts`
and save the files in `benchmarks/`.

```js
// selenium.mjs
import {Builder, By} from 'selenium-webdriver';

const driver = await new Builder().usingServer('http://127.0.0.1:4444').forBrowser('stint').build();
try {
  await driver.get('http://127.0.0.1:3000/');
  console.log(await driver.findElement(By.css('h1')).getText());
  await driver.findElement(By.css('#search')).sendKeys('assam');
  await driver.findElement(By.css('#go')).click();
  console.log(await driver.getTitle());
} finally {
  await driver.quit();
}
```

It prints `Tea shop` and `1 found`. Only CSS selectors find elements.

## 10. Use Playwright or Puppeteer: `stint cdp`

Start it in one terminal. The default port is 9222, which Chrome's own
debugging also uses, so these examples take another.

```sh
stint cdp --port 9333
```

### Playwright

```js
// playwright.mjs
import {chromium} from 'playwright-core';

const browser = await chromium.connectOverCDP('http://127.0.0.1:9333');
const page = await (await browser.newContext()).newPage();
await page.goto('http://127.0.0.1:3000/');
console.log(await page.locator('#teas li').allTextContents());
await page.click('#search');
await page.keyboard.type('assam');
await page.click('#go');
await page.waitForFunction(() => document.title !== 'Tea shop');
console.log(await page.title());
await browser.close();
```

It prints `[ 'Assam', 'Sencha' ]` and `1 found`.

Requests can be watched, changed and answered, and a login kept:

```js
// more.mjs
import {chromium} from 'playwright-core';

const browser = await chromium.connectOverCDP('http://127.0.0.1:9333');
const context = await browser.newContext({locale: 'de-DE'});
await context.setExtraHTTPHeaders({'X-Shop': 'demo'});
const page = await context.newPage();
page.on('console', message => console.log('page:', message.text()));
page.on('request', request => console.log(request.method(), request.url()));
await page.route('**/*.png', route => route.abort());
await page.goto('http://127.0.0.1:3000/', {waitUntil: 'networkidle'});
await context.storageState({path: 'login.json'});
await browser.close();
```

Files, popups and time zones work as they do with Chrome:

```js
const context = await browser.newContext({timezoneId: 'Asia/Tokyo', colorScheme: 'dark'});
const page = await context.newPage();
await page.goto('https://example.com/reports');
const [file] = await Promise.all([page.waitForEvent('download'), page.click('#latest')]);
await file.saveAs('latest.pdf');
const [popup] = await Promise.all([page.waitForEvent('popup'), page.click('a[target=_blank]')]);
console.log(await popup.title());
await page.pdf({path: 'page.pdf', format: 'A4', printBackground: true});
```

To work inside an `iframe`, start `stint cdp --frames`:

```js
await page.frameLocator('#checkout').getByLabel('Name').fill('Ann');
await page.frameLocator('#checkout').getByRole('button').click();
```

Known limit: a route handler that sends the same page other commands while
its load is held waits for that load.

### Puppeteer

```js
// puppeteer.mjs
import puppeteer from 'puppeteer-core';
import {writeFileSync} from 'node:fs';

const browser = await puppeteer.connect({browserURL: 'http://127.0.0.1:9333'});
const page = await browser.newPage();
await page.goto('http://127.0.0.1:3000/');
console.log(await page.$$eval('#teas li', items => items.map(li => li.textContent)));
writeFileSync('puppeteer.png', await page.screenshot());
await page.close();
browser.disconnect();
```

### Raw DevTools and WebDriver BiDi

Both speak JSON over a WebSocket: DevTools at `/devtools/page/1`, BiDi at
`/session`. Wait for each answer before sending the next message.

```js
// sockets.mjs
import WebSocket from 'ws';

async function connect(path) {
  const socket = new WebSocket('ws://127.0.0.1:9333' + path);
  const waiting = new Map();
  let id = 0;
  socket.on('message', data => {
    const message = JSON.parse(data);
    waiting.get(message.id)?.(message.result);
  });
  await new Promise(done => socket.once('open', done));
  return {
    close: () => socket.close(),
    send: (method, params) => new Promise(done => {
      waiting.set(++id, done);
      socket.send(JSON.stringify({id, method, params}));
    }),
  };
}

const url = 'http://127.0.0.1:3000/';

const devtools = await connect('/devtools/page/1');
await devtools.send('Page.navigate', {url});
console.log(await devtools.send('Runtime.evaluate', {expression: 'document.title', returnByValue: true}));
devtools.close();

const bidi = await connect('/session');
await bidi.send('session.new', {capabilities: {}});
const {context} = await bidi.send('browsingContext.create', {type: 'tab'});
await bidi.send('browsingContext.navigate', {context, url});
console.log(await bidi.send('script.evaluate', {expression: 'document.title', target: {context}, awaitPromise: true}));
bidi.close();
```

## 11. Log in and stay logged in

A site knows who you are from something sent with every request: usually a
cookie, sometimes an `Authorization` header. Stint keeps the cookies a site
sets, and sends them back, for as long as one session lasts:

| Session | Lasts | Shared with |
|---|---|---|
| `stint fetch URL1 URL2 ...` | The command | Its other URLs |
| `stint mcp` | Until the process ends | Every page the tab opens |
| `stint serve`, WebDriver | Until the session is deleted | Nothing else |
| `stint cdp`, Playwright, Puppeteer | Until the client disconnects | Pages of one browser context |
| `query`, `eval`, `screenshot`, one `POST /fetch` | One page | Nothing |

Nothing is written to disk, so the next command starts signed out.
`localStorage` follows the same rules.

### The demo login

Save this as `login.py` and run `python3 login.py`. It serves
`http://127.0.0.1:3001/`. The account and tokens are made up.

<details>
<summary><code>login.py</code></summary>

```python
# A small site with a login. The user, password and tokens are made up.
import json
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlsplit

FORM = """<title>Sign in</title><form method="post" action="/login">
<input name="user"><input name="password" type="password"><button>Sign in</button></form>"""
ACCOUNT = """<title>Account</title><h1>Hello tea-fan</h1><p id="orders"></p><script>
fetch('/api/orders').then(r => r.json()).then(o => {
  document.querySelector('#orders').textContent = o.length + ' orders';
});</script>"""


class Site(BaseHTTPRequestHandler):
    def signed_in(self):
        return ("session=demo-session" in self.headers.get("Cookie", "")
                or self.headers.get("Authorization") == "Bearer demo-token")

    def answer(self, status, body="", kind="text/html", **headers):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        for name, value in headers.items():
            self.send_header(name.replace("_", "-"), value)
        self.end_headers()
        self.wfile.write(body.encode())

    def do_GET(self):
        url = urlsplit(self.path)
        if url.path == "/login":
            self.answer(200, FORM)
        elif url.path == "/enter" and url.query == "code=demo-code":
            self.answer(302, Location="/account", Set_Cookie="session=demo-session; HttpOnly; Path=/")
        elif url.path == "/account":
            if self.signed_in():
                self.answer(200, ACCOUNT)
            else:
                self.answer(302, Location="/login")
        elif url.path == "/api/orders" and self.signed_in():
            self.answer(200, json.dumps([{"id": 7, "tea": "Assam"}]), "application/json")
        else:
            self.answer(401, "{}", "application/json")

    def do_POST(self):
        form = parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode())
        if form == {"user": ["tea-fan"], "password": ["demo-password"]}:
            self.answer(302, Location="/account", Set_Cookie="session=demo-session; HttpOnly; Path=/")
        else:
            self.answer(403, "<title>Wrong password</title>")

    def log_message(self, *args):
        pass


HTTPServer(("127.0.0.1", 3001), Site).serve_forever()
```

</details>

Without a login, the account page sends you to the sign-in page:

```sh
stint fetch http://127.0.0.1:3001/account
```

```text
Sign in
```

### With the login form

A live session fills in the form and sends it, as you would. Over MCP:

```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"navigate","arguments":{"url":"http://127.0.0.1:3001/login"}}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"fill","arguments":{"selector":"[name=user]","value":"tea-fan"}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"fill","arguments":{"selector":"[name=password]","value":"demo-password"}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"click","arguments":{"selector":"button"}}}
{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"read","arguments":{"format":"text"}}}
```

Save it as `login.jsonl` and run `stint mcp < login.jsonl`. The fifth
answer names the page that opened, `http://127.0.0.1:3001/account`, and the
sixth holds `Hello tea-fan` and `1 orders`. Read the page to know whether a
login worked: many sites answer a wrong password with status 200.

With Playwright, and `stint cdp --port 9333` running:

```js
// form.mjs
import {chromium} from 'playwright-core';

const browser = await chromium.connectOverCDP('http://127.0.0.1:9333');
const page = await (await browser.newContext()).newPage();
await page.goto('http://127.0.0.1:3001/login');
await page.fill('[name=user]', 'tea-fan');
await page.fill('[name=password]', process.env.DEMO_PASSWORD);
await page.click('button');
await page.waitForURL('**/account');
console.log(await page.title());
await browser.close();
```

```sh
DEMO_PASSWORD=demo-password node form.mjs
```

It prints `Account`. In Puppeteer, use `page.type` for the fields and wait
with `page.waitForNavigation()`. In Selenium, with `stint serve` running,
use `sendKeys` and click the button, or send `Key.RETURN` in the last field.

Three things to know:

- A field that is `required`, or holds a malformed email address, stops the
  form as it does in a browser. MCP's `click` then names the field.
- A form that leads to another site is sent only when you click or press
  Enter, not when a script sends it. Stint never sends a form from an
  `https` page to an `http` address.
- `stint fetch`, `query` and `eval` never send forms, so opening a page
  cannot submit anything.

### With a token

```sh
stint fetch --header "Authorization: Bearer demo-token" http://127.0.0.1:3001/account
stint api --header "Authorization: Bearer demo-token" http://127.0.0.1:3001/account
```

```text
Hello tea-fan
1 orders
```

The first prints this text, and the second describes `/api/orders`, which
answers only when you are signed in. Only `fetch` and `api` take
`--header`.

### With a cookie

Use the cookie of a login you already have. For a site with a plain form,
curl can sign in and hand over the cookie:

```sh
cookie=$(curl -s -o /dev/null -c - -d 'user=tea-fan&password=demo-password' http://127.0.0.1:3001/login | awk '$6 == "session" {print $6 "=" $7}')
stint fetch --header "Cookie: $cookie" http://127.0.0.1:3001/account
```

From your own browser, copy the `Cookie` request header out of the
network panel instead. It stops working when the site ends that login.

### With a sign-in link

A link that signs you in sets the cookie itself. Open it first, and the
other URLs of the command are signed in too:

```sh
stint fetch 'http://127.0.0.1:3001/enter?code=demo-code' http://127.0.0.1:3001/account
```

Over MCP it is the same: `navigate` to the link once, then open any page.
In Playwright, pages of one context share the login, and a new context
starts signed out:

```js
// login.mjs, with `stint cdp --port 9333` running
import {chromium} from 'playwright-core';

const browser = await chromium.connectOverCDP('http://127.0.0.1:9333');
const context = await browser.newContext();
const page = await context.newPage();
await page.goto('http://127.0.0.1:3001/enter?code=demo-code');
await page.goto('http://127.0.0.1:3001/account');
console.log(await page.title());
const guest = await (await browser.newContext()).newPage();
await guest.goto('http://127.0.0.1:3001/account');
console.log(await guest.title());
await browser.close();
```

It prints `Account` and `Sign in`.

### What does not work yet

- Forms that a page sends by script as it loads, under `stint fetch`. Use a
  live session.
- Opening a native file picker. Use the MCP `set_files` tool with inline base64 data.
- One-time codes, passkeys and robot checks. Do those in your browser.

### Keep it safe

- A cookie or token is as good as your password. Do not put it in a
  script you share, and end the login on the site when you are done.
- `--header` goes with the page and the classic scripts it loads, from other
  domains too, though not with its `fetch` and XHR calls to them.
  Use it only on pages whose resources you trust.
- Log in only to accounts that are yours or that you may automate.

## 12. Use it from Rust

`stint_core` loads a page on the calling thread. The network needs a tokio
runtime running elsewhere. Save this as `crates/stint-core/examples/read.rs`
in the repository:

```rust
use std::time::Duration;

use stint_core::{Options, load};

fn main() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let options = Options {
        settle: Duration::from_millis(1000),
        trace_api: true,
        ..Options::default()
    };
    let outcome = load(runtime.handle(), "http://127.0.0.1:3000/", &options);
    println!("{:?} {:?}", outcome.status, outcome.state);
    print!("{}", outcome.text());
    for call in &outcome.api_calls {
        println!("{} {}", call.status, call.path);
    }
}
```

```sh
cargo run --release -p stint-core --example read
```

## What to expect

- Pages can send requests of any method with `fetch` and
  `XMLHttpRequest`, to other domains too where those allow it. So `fetch`,
  `query` and `eval` run a page that sends a `POST` as it loads, as a
  browser would. Check with `--console` when a site looks incomplete.
  Forms are sent only by [live sessions](#with-the-login-form).
- Some sites, search engines among them, answer an unknown browser with a
  check page that has no text. Stint does not try to get past those.
- WebSockets support same-origin and cross-origin connections. Use `--settle` to wait for messages
  and timer callbacks after the initial load.
- `cdp` and `serve` ask for a password only if you give them a token.
  Keep their ports on this machine, or see
  [who may connect](README.md#who-may-connect).
- Load and automate only sites you are allowed to.

The [README](README.md) has the details and limits of each part.
