// Read a post-script DOM and let an explicitly configured Chrome paint it.
const {readFileSync} = require('node:fs');
const {isAbsolute} = require('node:path');
const {STINT_PLAYWRIGHT, STINT_CSS_CHROME} = process.env;
if (!isAbsolute(STINT_PLAYWRIGHT || '') || !isAbsolute(STINT_CSS_CHROME))
  throw Error('Set absolute paths for STINT_PLAYWRIGHT and STINT_CSS_CHROME');
const {chromium} = require(STINT_PLAYWRIGHT);

async function render() {
  const {url, html, format, width, height, full} = JSON.parse(readFileSync(0, 'utf8'));
  const browser = await chromium.launch({
    executablePath: STINT_CSS_CHROME, chromiumSandbox: true, timeout: 15000,
  });
  try {
    const page = await browser.newPage({
      viewport: {width,height}, javaScriptEnabled: false, serviceWorkers: 'block',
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
    const bytes = format === 'pdf'
      ? await page.pdf({printBackground:true, preferCSSPageSize:true})
      : await page.screenshot({type:format, animations:'disabled', fullPage:!!full});
    process.stdout.write(bytes);
  } finally {
    await browser.close();
  }
}
render().catch(err => {console.error(err);process.exitCode=1});
