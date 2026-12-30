---
name: stint
description: Use Stint, the headless browser engine in this repo, to read what a web page shows after its JavaScript runs, with no Chrome. Use it to get a page's rendered text, links, tables, metadata, HTML, screenshot or PDF; to run JavaScript in a page and get JSON back; to find the GET API a page calls and generate a typed client for it; or to drive a live page over MCP. Do not use it for static files, for pages you can read with curl, or for logged-in flows that need a real Chrome profile.
---

# Stint

Stint loads a URL, runs the page's scripts in V8, and returns what the page
shows: text, HTML, links, tables, metadata, Markdown, JSON from scripts, or an
image. It has no Chromium. The source is this repository.

## When to use it

| Task | Use | Why |
|---|---|---|
| Page's visible text, after JavaScript | `stint fetch` | Scripts run; `curl` would miss rendered content |
| Structured data from a page | `stint query --format links\|tables\|metadata` | Parsed output, not HTML to scrape |
| Data a page loads from its own API | `stint api URL -o client.ts` | Finds the GET endpoints and writes a client |
| A value computed by the page's JS | `stint eval --script 'EXPR' URL` | Returns the JSON result |
| Interact with a page (click, fill, read) | `stint mcp` tools | Keeps one live tab across steps |
| JSON or text from a plain API | `curl` | Stint adds nothing there |
| Pixel-exact layout or a logged-in site | Chrome or Playwright | Stint's layout is partial and it has no profile |

## Setup

```sh
cargo build --release -p stint-cli     # first build downloads V8, so it is slow
target/release/stint --version
```

Commands below use `target/release/stint`. Put that directory on `PATH` to
type `stint`. A failed build is not a reason to fall back to a different
tool without telling the user.

## Commands and what they print

**`stint fetch URL`** prints the page text, one line per block.
`--dump html` prints the document after scripts ran. `--dump none` prints
nothing, which pairs with `--console` (console output goes to stderr).

**`stint fetch --json URL`** prints one JSON object per page:

```json
{"url":"https://example.com/","status":200,"challenge":false,"mime":"text/html",
 "bytes":577,"state":"loaded","error":null,"scripts":1,"timers":0,
 "timings":{"response_ms":66,"dom_content_loaded_ms":134,"load_ms":134},
 "console":[],"text":"..."}
```

Read these fields first:
- `state`: `loaded` means the page finished. `failed` means `error` says why.
- `status`: HTTP status, or `null` if there was no response.
- `challenge`: `true` means the site showed a browser verification page.
  Stint prints "browser verification required" and suggests an authorized
  browser session or the site's official API. Stop there and tell the user;
  do not try to get past it.
- `timers`, and `pending_timers` when present: non-zero means work was still
  waiting when the load ended, so the output may be incomplete. Retry with a
  longer `--settle MS`.
- `console`: script messages, useful when text is missing.

Exit code is `1` when a page fails (for example DNS errors), so check it
before you trust the output.

Several URLs: `fetch URL1 URL2`, or `--stdin` with one URL per line.

**`stint query --format F URL`** prints:

| `F` | Output |
|---|---|
| `text` | Page text, one line per block (the default) |
| `links` | `[{"href":"...","text":"..."}]` |
| `tables` | `[[["Item","Price"],["Tea","4"]]]`: a list of tables, each a list of rows |
| `metadata` | `{"title":"...","canonical":null,"meta":[...],"url":"..."}` |
| `markdown` | Markdown. Table cells are dropped, so use `tables` for tables |
| `html` | HTML after scripts ran |
| `snapshot` | DOM snapshot |

`--selector` returned an empty array in a test against example.com. Do not
rely on it until you have checked the output for your page.

**`stint eval --script 'EXPR' URL`** runs `EXPR` in the loaded page and
prints its result as JSON. A string result is printed quoted, so parse it
before you use it. Example: `stint eval --script 'document.title' URL`
prints `"Example Domain"`.

**`stint run file.js --url URL`** runs a local JavaScript file inside a page
and prints its JSON result. Use it for scripts longer than one expression.

**`stint api URL [URL...]`** loads the pages, records the same-origin GET
requests they make, and prints them as JSON: each endpoint's `method`,
`path`, `query` parameters, `calls` count and a `response` shape. Add
`-o client.ts` (`.mjs`, `.js`, `.ts`, `.py`) to write a typed client. It
never overwrites a file, and it says "Review it before use" at the top, so
read it before you call it.

If no requests were seen, `api` says so on stderr and prints
`"endpoints": []`. That means the page makes no same-origin GET calls, or
they happen after load. Retry with `--settle MS`, or use `fetch --console`
to see script errors.

**`stint screenshot URL -o out.png`** and **`stint pdf URL -o out.pdf`**
render a static snapshot with a partial built-in layout engine. Check the
image before you trust its layout; complex CSS may differ from a browser.

**`stint extract < page.html`** prints text from saved HTML with no scripts
and no network.

## Rules

- `--settle MS` keeps timers running after load, up to that limit. Raise it
  only when the page loads data later. Otherwise it only adds time.
- On sites you do not own, pass `--obey-robots`. Stint does not get past
  robots refusals or bot checks, and you should not try to either.
- Stint does not support downloads, new tabs, shared workers, remote fonts,
  general WebGL, GPU use or WebGL 2. The Limits section of the repository
  `README.md` has the full list.

## Recipes

**Read a page as data.** Use `query --format` for the shape you need, and
`fetch --json` when you also need `state`, `status` or `console`.

```sh
stint query --format tables https://example.com/prices
stint fetch --json https://example.com/ | jq '{state, status, text}'
```

**Find a site's API and call it.** Load a page that uses the API, then
generate the client and read it before use.

```sh
stint api https://shop.example.com/ -o shop.ts
```

**Check a value the page computes.**

```sh
stint eval --script 'document.querySelectorAll(".item").length' URL
```

**Many pages.** One URL per line; each load prints a JSON report.

```sh
printf '%s\n' URL1 URL2 | stint fetch --stdin
```

**Interactive page over MCP.** Register it once, then call its tools in
order: `navigate` to a URL, `read` or `snapshot` to see the page, `fill` and
`click` to act, `wait_for` before reading the result, `evaluate` for a value.

```sh
claude mcp add --transport stdio --scope user stint -- "$PWD/target/release/stint" mcp
codex mcp add stint -- "$PWD/target/release/stint" mcp
```

Tools: `navigate`, `fetch`, `read`, `wait_for`, `snapshot`, `click`,
`fill`, `set_files`, `screenshot`, `api`, `evaluate`.

Other ways to connect: `stint serve --port 4444` gives WebDriver and JSON
extraction on loopback; `stint cdp --port 9222` gives DevTools and BiDi for
Playwright or Puppeteer.

## Working on Stint itself

Command code is in `crates/stint-cli/src/`: `fetch.rs`, `query.rs`,
`api.rs`, `mcp.rs` (tool list and dispatch), `render.rs`, `snapshot.rs`,
`cdp.rs`, `webdriver.rs`. The engine is in `stint-core` (loading, budgets),
`stint-js` (V8), `stint-dom` (HTML and selectors), `stint-net` (HTTP),
`stint-webapi` (browser APIs), `stint-codegen` (`api` client output),
`stint-testing` and `stint-bench`.

Before committing, run the CI checks:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
