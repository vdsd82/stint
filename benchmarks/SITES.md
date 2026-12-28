# Real sites: what works and what does not

One load of each of 32 public pages, by Stint (its own identity, 3 s settle)
and by headless Chrome through Playwright, on 2026-12-28. The score is the
share of the distinct words Chrome showed that Stint's text also had. It is
rough: sites vary what they serve, and hidden text counts differently.

## Results

| Score | Pages |
|---|---|
| 90% or more (23) | Wikipedia, MDN, Python docs, GitHub, Hacker News, BBC News, CNN Lite, The Guardian, react.dev, vuejs.org, angular.dev, svelte.dev, TodoMVC React and Vue, Playwright TodoMVC, HN Algolia, books.toscrape, quotes.toscrape (`/js/`, `/scroll`), webscraper.io, saucedemo, PyPI, Hugging Face |
| 80 to 89% (2) | example.com, IKEA India |
| Under 80% (4) | crates.io (0%), Rust book (14%), TodoMVC Angular (16%), Flipkart (51%) |
| Refused (3) | Stack Overflow, npm, Times of India. Chrome headless was refused by all three too |

Stint does not try to get past refusals.

## Gaps, most urgent first

| # | Gap | Seen on |
|---|---|---|
| 1 | Links have `href` but no `protocol`, `pathname`, `search` or `hash`; `form.action` is missing | Local test, likely the Rust book |
| 2 | More than 256 queued requests throw, where a browser queues them | IKEA (about 1,000 errors) |
| 3 | No `CSS`, `CSSStyleSheet.replaceSync`, `DOMParser`, `Range`, canvas, `document.fonts`, `Element.animate`, `indexedDB`, `Worker` or `PerformanceObserver` | MDN, PyPI, probes |
| 4 | `history.pushState` does not change the address | Probe |
| 5 | Scripts from `data:` URLs do not load | Local test |

Custom elements have two limits. Elements the parser adds after their
definition are upgraded only once the document has been parsed, and setting a
property that reflects to an observed attribute does not call
`attributeChangedCallback`.

## Not yet explained

- crates.io: `Cannot read properties of undefined (reading 'resetIndex')`.
- TodoMVC Angular: `... (reading 'call')`.
- Rust book: `... (reading 'replace')`.
- GitHub: one `... (reading 'classList')`, though the page's text is there.
- Flipkart's lower score may be different content, not a fault.
