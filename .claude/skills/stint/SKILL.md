---
name: stint
description: Use Stint, the headless browser engine built in this repo, to load web pages, run their JavaScript, and read text, HTML, links, metadata, tables, Markdown, screenshots, PDFs or the API endpoints a page calls, without launching Chrome. Use it when a task needs a page's rendered content, when a script should fetch a page with its scripts run, or when an agent needs a browser over MCP, CDP or WebDriver.
---

# Stint

Stint loads a page, runs its JavaScript in V8, and returns what the page
shows as text, HTML, Markdown, JSON or an image. It has no Chromium inside.
This repository is its source.

## Build it first

```sh
cargo build --release -p stint-cli
target/release/stint --version
```

The first build downloads V8, so it is slow. The commands below assume the
binary is `target/release/stint` from the repository root. Add that directory
to `PATH` if you want to type `stint`.

## Pick a command

| Goal | Command |
|---|---|
| Page text after its scripts ran | `stint fetch URL` |
| Document HTML after its scripts ran | `stint fetch --dump html URL` |
| Console output only | `stint fetch --dump none --console URL` |
| One JSON object per page (status, timings, console, text) | `stint fetch --json URL` |
| Many URLs, one per line on stdin | `stint fetch --stdin` |
| Links, metadata, tables or Markdown | `stint query --format links\|metadata\|tables\|markdown URL` |
| Run a script in the loaded page | `stint eval --script 'document.title' URL` |
| Run a local JS file inside a page | `stint run file.js --url URL` |
| Screenshot | `stint screenshot URL -o page.png` |
| PDF | `stint pdf URL -o page.pdf` |
| GET endpoints a page calls, plus a typed client | `stint api URL -o client.ts` (`.mjs`, `.js`, `.ts` or `.py`; never overwrites) |
| Clean text from saved HTML, no scripts or network | `stint extract < page.html` |

`query` has a `--selector` option, but it returned an empty result in a
test against example.com, so do not rely on it without checking the output.

## Rules of use

- Each load waits for the page's timers up to `--settle MS` (default 0 for
  `query`, 2000 for `screenshot`). Raise it only when the page keeps working
  after load.
- In `--json` output, a non-zero `pending_timers` means work was still
  waiting when the load ended, so the result may be incomplete.
- On sites you do not own, pass `--obey-robots`. Stint does not get past
  robots refusals or bot checks, and you should not try to either.
- Screenshots and PDFs come from a static DOM snapshot with a partial
  built-in layout engine. For faithful CSS, the renderer uses WebKit on macOS
  or Chrome if it is installed. Treat other output as approximate.
- Unsupported: downloads, new tabs, shared workers, remote font loading,
  general WebGL, GPU use and WebGL 2. The Limits section of the repository
  `README.md` lists the rest. Check it before you depend on a page working.

## Agent access over MCP

`stint mcp` serves a live browser tab over standard input and output. It
has no API key and needs no separate server.

Register it once:

```sh
claude mcp add --transport stdio --scope user stint -- "$PWD/target/release/stint" mcp
codex mcp add stint -- "$PWD/target/release/stint" mcp
```

Its tools are `navigate`, `fetch`, `read`, `wait_for`, `snapshot`, `click`,
`fill`, `set_files`, `screenshot`, `api` and `evaluate`. Use `stint serve`
for WebDriver or JSON extraction on loopback port 4444, and `stint cdp` for
Playwright or Puppeteer on port 9222.

## Working on Stint itself

Before you commit, the CI checks are:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Crates: `stint-cli` (the commands), `stint-core`, `stint-dom`, `stint-js`
(V8 bindings), `stint-net`, `stint-webapi`, `stint-codegen`, `stint-testing`
and `stint-bench`.
