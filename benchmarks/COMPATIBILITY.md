# Stint compatibility report

## Run the interactive dashboard

From the repository root, use Node 20 or newer and a local Stint build.

```sh
cargo build --locked -p stint-cli
node benchmarks/compat/run.mjs --baseline benchmarks/compat/baseline.json
```

For an independent reference install Google Chrome and run:

```sh
npm ci --prefix benchmarks --ignore-scripts
node benchmarks/compat/run.mjs --chrome --repeat 3 --baseline benchmarks/compat/baseline.json
```

Open `benchmarks/results/compat/index.html` locally. Filter by result or
search names and source, then expand a row to inspect its expression,
expected value and each actual result. The same directory contains
`results.json` for automation and `summary.md` for code review. The
[workflow](../.github/workflows/compatibility.yml) attaches all three to
a GitHub Actions run and writes the summary even when the comparison fails.

The [34 local checks](compat/cases.mjs) start with the same loopback HTML.
Each Stint sample launches a new CLI process. Each optional Chrome reference
uses a fresh page context and runs once per check. Expectations are explicit,
independent of Chrome. The [reviewed baseline](compat/baseline.json) now requires all 34 checks.
The previous baseline passed 26. The eight additional passes cover template
fragments, detached HTML parsing, reflected attribute mutation records,
anchor paths and fragments, same-document history, CSS escaping and ranges.

DOMParser currently handles text/html with a detached tree backed by the
current arena. It does not provide an independent browsing context or XML.
Ranges implement text boundaries and selection without layout or automatic
boundary adjustment during DOM edits. History traversal runs synchronously.
The observer instrumentation covers common reflected setters and DOM methods.
This is a selected feature sample. It cannot predict the fraction of
real websites that will work. The timings include process startup and are
separate from the performance measurements below.

- `--bin PATH` selects another Stint build. `--out DIR` keeps a separate run.
- `--repeat 1..20` requires every sample to pass. Mixed results are unstable.
- `--baseline FILE` accepts a previous results file or the compact baseline.
  The fixture fingerprint and ordered names must match. A previously passing
  check that now fails causes a nonzero exit. Verify and promote new passes by
  updating the reviewed baseline. Never refresh it blindly after a regression.
- `--strict` fails on any failed check. Zero passes or a Chrome reference
  mismatch also fail the run. Inspect reports before interpreting failures.
- When adding checks, run without a baseline and review the new results.
  Copy the suite fingerprint, date and ordered name/pass pairs into the
  compact baseline in the same review. The runner records binary and suite
  digests, platform, version and, in CI, the commit.

## Measured results

The three-way run used native arm64 executables on
macOS. Each engine loaded the same 29 local demo URLs five times. The
harness warmed up each binary once, rotated process order, and used an
800 ms settle setting. It measured the entire CLI process, including
startup and HTML serialization. Each engine decides when to stop waiting.

| Metric | Stint 0.1.0 | Lightpanda 1.0.11 | Blood 0.1.12 |
|---|---:|---:|---:|
| Sum of per-page median wall times | 820 ms | 1,236 ms | 4,926 ms |
| Lowest median among the three | 17 | 1 | 11 |
| Largest process peak RSS | 62.1 MiB | 72.3 MiB | 115.4 MiB |
| Successful exits with nonempty output | 145/145 | 145/145 | 145/145 |
| HTML matches with Stint | — | 26/29 | 28/29 |

Stint used 34% less total median time than Lightpanda and 83% less than
Blood on this workload. For the 25 pages with matching normalized output
across all three, the sums in table order were 521, 987, 3,720 ms.
The eleven Amiibo pages have a large effect on Blood's total. Excluding
them gives 694, 995, 2,623 ms. Blood won several small documents.
These figures do not predict performance on other sites or long-lived tabs.

The original Stint and Lightpanda comparison improved from 7 to 26
matching pages. The harness compares normalized serialized HTML from the
last successful pair, ignoring some whitespace, empty attributes and
self-closing syntax. Matching strings can hide script errors or layout
differences. The separate two-way run also matched 26/29 pages.

### Small static pages

The small-page test uses 20 distinct HTML
responses. It verifies the heading and final listing of every document.
Each engine gets one warmup. The harness rotates launch order and times
the process directly. This test uses its own local HTTP server. Its absolute
times are separate from the three-way measurements above.

| Median process time | Stint | Blood default | Blood serial |
|---|---:|---:|---:|
| Single URL per launch | 7.44 ms | 5.14 ms | — |
| 20 URLs per launch | 10.64 ms | 11.31 ms | 14.97 ms |

Stint fetches sequentially and reuses its HTTP client within the batch.
Blood defaults to four concurrent pages. The serial column sets concurrency
to one. Single-URL timing uses one process per distinct page. Batch timing
uses 20 repetitions of the full list with JSON Lines output.

### Module fixture

A separate module run exercises a static import,
a dynamic import, top-level await and a shared dependency. All engines
produced the expected heading with one initialization. Median wall
times were 11 ms for Stint, 21 ms for Lightpanda and 7 ms for Blood.
This one-page check is outside the 29-page totals.

```sh
blood=benchmarks/node_modules/@context-dot-dev/blood-browser-darwin-arm64/bin/blood-browser
python3 benchmarks/small-pages.py "$blood"
python3 benchmarks/stream.py "$blood"
python3 benchmarks/check-modules.py "$blood"
target/release/stint-bench --site benchmarks/modules --blood "$blood" --runs 5 --json benchmarks/results/modules.json
```

### Reusing a process

The stream benchmark rotates two fresh CLI processes
and a single persistent Stint worker over 25 samples after one warmup.
Each request finishes before the next one starts. The local server keeps
HTTP connections open. The worker emits JSON with HTML and each result is
checked for the expected heading. These are separate fixtures from the
20-page test. Only the first two columns of results compare startup.

| Fixture | Stint fresh | Blood fresh | Stint warm stdin |
|---|---:|---:|---:|
| Static listing | 6.77 ms | 5.12 ms | 0.29 ms |
| Module graph | 10.39 ms | 6.93 ms | 2.39 ms |

Blood still wins both fresh launches. No warm Blood worker was measured.
Stint precompiles bundled JavaScript at build time and uses two V8
background workers. The 38-byte startup check
took 8 ms for Stint, 20 ms for Lightpanda and 5 ms for Blood.
These fetch benchmarks exclude screenshot and PDF rendering.

### What changed

| Pages | Original obstacle | Change |
|---|---|---|
| Amiibo index and ten entries | Missing fetch | Async JSON reads and DOM updates |
| Campfire Commerce | Both XHR and fetch needed | Two requests can complete independently |
| CDP fixture | A leading noscript was parsed into the head and lost | Context-aware HTML fragments |
| Computed, fonts and flex | Query parameters and missing style values | URLSearchParams, basic CSSOM and style defaults |
| Converge | Observer missing and box size always zero | Initial intersection reports and simple explicit box sizes |
| Frame examples | Query parameters and unescaped markup in attributes | Query parsing and attribute escaping |

The frame outputs match despite incomplete iframe and worker execution.
The standalone child fixture also calls a string method on a null query
parameter after populating its list. Do not interpret an HTML match as a
clean JavaScript run.

### Remaining differences

* The source files for `/cache.html` and `/sync_block.html` have no doctype.
  Lightpanda prepends an HTML doctype. Stint preserves its absence, which
  matters when reparsing a document in quirks mode.
* The DOM fixture schedules 20 mutation tasks. Lightpanda's default
  benchmark wait captured an earlier state. In a diagnostic run with
  `--wait-selector '[data-state="19"]' --wait-ms 800` for Lightpanda, both
  engines reached the last task and produced the same normalized HTML.
  This check did not change the benchmark configuration or scores.

* The only Stint and Blood serialization difference was the fonts fixture.
  The comparison does not establish which output is more accurate.

See the [build and benchmark commands](../README.md#measure-it).
The JSON report is replaced on rerun.

## Blood Browser feature comparison

The Blood column summarizes the project's [support matrix](https://github.com/context-dot-dev/blood-browser/blob/main/docs/SUPPORT.md),
[DevTools documentation](https://github.com/context-dot-dev/blood-browser/blob/main/docs/CDP.md)
and [client tests](https://github.com/context-dot-dev/blood-browser/blob/main/tests/cdp/connect.mjs).
The local run used the pinned npm distribution of the native executable.

| Need | Stint | Blood Browser, as documented |
|---|---|---|
| HTML and text after scripts | Rust, V8, classic scripts and modules with anonymous CORS | Blood, including module support |
| Visual output | WebKit on macOS, native text, boxes and external images elsewhere, optional Chrome CSS snapshots or WeasyPrint. Element, dark and high-density pictures, paper PDFs | CSS layout, screenshots, PDF |
| Automation | Playwright and Puppeteer navigation, pointer input, typing, selectors, frames, popups, downloads, time zones, cookies, headers, request routing, console and network events, Selenium and standalone BiDi subsets | Playwright and Puppeteer integration, WebDriver and BiDi |
| Structured output | Markdown, links, metadata, tables, CSS extraction, JSON, GET client export | Markdown, links, tables, metadata, structured extraction |
| Agent integration | CLI, Rust API, MCP over stdio and HTTP, HTTP API with sessions, crawls, webhooks and audits, local page scripts | MCP, HTTP service and local-model integrations |
| Browser verification | Detect some explicit challenge headers, support offline extraction | Project documents that automated traffic can still be blocked |

For text and HTML jobs, check required fields on representative URLs before
optimizing process time. For visual tests or existing Playwright scripts,
Blood has broader documented support. Its maintainers describe it as
pre-alpha and list compatibility and audit limitations.

## Request inspection

Stint has a small, opt-in request inspection workflow for
apps you control. It lists same-origin page GETs and emits a JavaScript
module. It does not capture interactive browser sessions, infer credentials,
automatically replay requests or generate multi-language clients.
See [usage and boundaries](../README.md#inspecting-requests-on-your-own-app).
