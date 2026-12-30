// Read a post-script DOM and let an explicitly configured Chrome paint it.
const {readFileSync} = require('node:fs');
const {isAbsolute} = require('node:path');
const {STINT_PLAYWRIGHT, STINT_CSS_CHROME} = process.env;
if (!isAbsolute(STINT_PLAYWRIGHT || '') || !isAbsolute(STINT_CSS_CHROME))
  throw Error('Set absolute paths for STINT_PLAYWRIGHT and STINT_CSS_CHROME');
const {chromium} = require(STINT_PLAYWRIGHT);

async function render() {
  const {url, html, format, width, height, full, unfold, scale, quality, dark, transparent, selector, clip, scrolled, paper, relay, offline} = JSON.parse(readFileSync(0, 'utf8'));
  const browser = await chromium.launch({
    executablePath: STINT_CSS_CHROME, chromiumSandbox: true, timeout: 15000,
    // Everything goes this way, this machine's own addresses too.
    ...(relay ? {proxy: {server: `http://127.0.0.1:${relay}`, bypass: '<-loopback>'}} : {}),
  });
  try {
    const page = await browser.newPage({
      viewport: {width,height}, javaScriptEnabled: false, serviceWorkers: 'block',
      deviceScaleFactor: scale, colorScheme: dark ? 'dark' : 'light',
    });
    page.setDefaultTimeout(15000);
    let initial = true;
    await page.route('**/*', route => {
      const req = route.request();
      const target = new URL(req.url());
      if (!['https:', 'http:'].includes(target.protocol) || target.username || target.password)
        return route.abort();
      if (initial && req.isNavigationRequest() && req.frame() === page.mainFrame()) {
        initial = false;
        return route.fulfill({contentType:'text/html; charset=utf-8', body:html});
      }
      if (offline && target.protocol !== 'data:') return route.abort();
      if (req.method() === 'GET' && ['image','font','stylesheet'].includes(req.resourceType()))
        return route.continue();
      return route.abort();
    });
    if (url === 'about:blank') {
      initial = false;
      await page.setContent(html);
    } else {
      if (!/^https?:\/\//.test(url)) throw Error('Unsupported document URL');
      await page.goto(url);
    }
    if (unfold) await page.evaluate(`void ${unfold}`);
    let bytes;
    if (format === 'pdf') {
      const inches = points => `${points / 72}in`;
      const line = text => {
        const escaped = text.replace(/[&<>"]/g, c => `&#${c.charCodeAt(0)};`);
        const spans = {'{page}': 'pageNumber', '{pages}': 'totalPages', '{title}': 'title', '{url}': 'url'};
        return `<div style="font-size:8px;width:100%;text-align:center;color:#555">${
          escaped.replace(/\{(?:pages?|title|url)\}/g, name => `<span class="${spans[name]}"></span>`)
            .replaceAll('{date}', new Date().toISOString().slice(0, 10))}</div>`;
      };
      bytes = await page.pdf(paper ? {
        width: inches(paper.width), height: inches(paper.height), scale: paper.scale,
        margin: Object.fromEntries(['top','right','bottom','left'].map((side, i) => [side, inches(paper.margin[i])])),
        printBackground: paper.background,
        pageRanges: paper.pages.map(([from, to]) => `${from}-${to ?? ''}`).join(','),
        displayHeaderFooter: paper.header != null || paper.footer != null,
        headerTemplate: line(paper.header ?? ''), footerTemplate: line(paper.footer ?? ''),
      } : {printBackground:true, preferCSSPageSize:true});
    } else {
      const how = {type:format, animations:'disabled', omitBackground:transparent,
        ...(format === 'jpeg' ? {quality: Math.round(quality * 100)} : {})};
      if (scrolled) clip[1] = Math.max(0, Math.min(clip[1], await page.evaluate(() => document.documentElement.scrollHeight) - clip[3]));
      if (selector && !await page.locator(selector).count()) throw Error('Nothing matches the selector');
      bytes = selector ? await page.locator(selector).first().screenshot(how)
        : await page.screenshot({...how, fullPage: !!full || !!clip,
          ...(clip ? {clip: {x:clip[0], y:clip[1], width:clip[2], height:clip[3]}} : {})});
    }
    process.stdout.write(bytes);
  } finally {
    await browser.close();
  }
}
render().catch(err => {console.error(err);process.exitCode=1});
