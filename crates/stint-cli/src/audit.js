// What is amiss with a page, as far as its document says. Each finding is
// [area, severity, rule, what it means, the elements it is about].
() => {
  const found = [];
  const all = selector => Array.from(document.querySelectorAll(selector));
  const say = (area,severity,rule,message,about=[]) => found.push([area,severity,rule,message,about.map(outline)]);
  const outline = el => {
    if (typeof el === 'string') return el.slice(0,200);
    const open = el.cloneNode(false).outerHTML.replace(/<\/[^>]*>$/,'');
    const words = el.textContent.trim().replace(/\s+/g,' ').slice(0,60);
    return (open.length>160 ? open.slice(0,157)+'...' : open) + words;
  };
  const meta = name => document.querySelector(`meta[name="${name}" i],meta[property="${name}" i]`)?.getAttribute('content')?.trim() || '';
  const hidden = el => !!el.closest('[hidden],[aria-hidden="true"],template,noscript');
  const labels = id => (id||'').split(/\s+/).filter(Boolean).map(id=>document.getElementById(id)?.textContent||'').join(' ').trim();
  const named = el => !!(el.getAttribute('aria-label')?.trim() || labels(el.getAttribute('aria-labelledby')) ||
    el.getAttribute('title')?.trim() || el.textContent.trim() ||
    el.querySelector?.('img[alt]:not([alt=""]),svg title,[aria-label]'));

  const title = document.title.trim();
  if (!title) say('seo','error','title','The page has no title');
  else if (title.length>65) say('seo','notice','title-length',`The title has ${title.length} characters. Search results show about 60`,[title]);
  const description = meta('description');
  if (!description) say('seo','warning','description','There is no meta description');
  else if (description.length>170) say('seo','notice','description-length',`The meta description has ${description.length} characters. Search results show about 160`);
  const main = all('h1').filter(el=>!hidden(el));
  if (!main.length) say('seo','warning','h1','There is no h1 heading');
  else if (main.length>1) say('seo','notice','h1-many',`There are ${main.length} h1 headings`,main);
  const canonical = all('link[rel~="canonical" i]').map(el=>el.getAttribute('href')||'');
  if (!canonical.length) say('seo','notice','canonical','There is no canonical address');
  else if (canonical.length>1) say('seo','warning','canonical-many','There is more than one canonical address',canonical);
  if (/\bnoindex\b/i.test(meta('robots'))) say('seo','warning','noindex','The page asks search engines to leave it out');
  if (!meta('viewport')) say('seo','warning','viewport','There is no viewport for phones');
  else if (/user-scalable\s*=\s*(no|0)|maximum-scale\s*=\s*1(\.0*)?\s*(,|$)/i.test(meta('viewport')))
    say('accessibility','warning','zoom','The viewport keeps people from zooming in');
  const missing = ['og:title','og:image'].filter(name=>!meta(name));
  if (missing.length) say('seo','notice','social',`Shared links show less without ${missing.join(' and ')}`);
  const broken = all('script[type="application/ld+json"]').filter(el=>{ try { JSON.parse(el.textContent); } catch { return true; } });
  if (broken.length) say('seo','error','structured-data','Structured data that is not JSON is ignored',broken);

  if (!document.documentElement.getAttribute('lang')?.trim()) say('accessibility','error','lang','The page does not say which language it is in');
  const images = all('img').filter(el=>!hidden(el) && !['presentation','none'].includes(el.getAttribute('role')));
  const silent = images.filter(el=>!el.hasAttribute('alt') && !el.getAttribute('aria-label') && !el.getAttribute('aria-labelledby'));
  if (silent.length) say('accessibility','error','image-alt','Images have no alt text',silent);
  const fields = all('input,select,textarea').filter(el=>!hidden(el) && !['hidden','submit','button','reset','image'].includes((el.getAttribute('type')||'').toLowerCase()));
  const forId = new Set(all('label[for]').filter(el=>el.textContent.trim()).map(el=>el.getAttribute('for')));
  const bare = fields.filter(el=>!(el.id && forId.has(el.id)) && !el.closest('label') && !el.getAttribute('aria-label')?.trim() && !labels(el.getAttribute('aria-labelledby')) && !el.getAttribute('title')?.trim());
  if (bare.length) say('accessibility','error','label','Form fields have no label',bare);
  const buttons = all('button,[role=button]').filter(el=>!hidden(el) && !named(el));
  if (buttons.length) say('accessibility','error','button-name','Buttons have no name',buttons);
  const links = all('a[href]').filter(el=>!hidden(el) && !named(el));
  if (links.length) say('accessibility','error','link-name','Links have no text',links);
  const frames = all('iframe').filter(el=>!hidden(el) && !el.getAttribute('title')?.trim() && !el.getAttribute('aria-label')?.trim());
  if (frames.length) say('accessibility','warning','frame-title','Frames have no title',frames);
  const ids = new Map();
  for (const el of all('[id]')) if (el.id) ids.set(el.id,(ids.get(el.id)||0)+1);
  const twice = [...ids].filter(([,count])=>count>1).map(([id])=>'#'+id);
  if (twice.length) say('accessibility','warning','duplicate-id','Elements share an id',twice);
  let level = 0;
  const jumps = all('h1,h2,h3,h4,h5,h6').filter(el=>{
    if (hidden(el)) return false;
    const now = Number(el.localName[1]), jump = level && now>level+1;
    level = now;
    return jump;
  });
  if (jumps.length) say('accessibility','notice','heading-order','Headings skip a level',jumps);
  if (!document.querySelector('main,[role=main]')) say('accessibility','notice','main','Nothing is marked as the main part of the page');
  const ahead = all('[tabindex]').filter(el=>Number(el.getAttribute('tabindex'))>0);
  if (ahead.length) say('accessibility','notice','tabindex','A tabindex over 0 changes the order keys go in',ahead);

  const blocking = all('head script[src]').filter(el=>!el.hasAttribute('async') && !el.hasAttribute('defer') && el.getAttribute('type')!=='module');
  if (blocking.length) say('performance','warning','blocking-scripts','Scripts in the head hold the page up. Use defer or async',blocking);
  const unsized = images.filter(el=>!(el.hasAttribute('width') && el.hasAttribute('height')) && !/(^|;)\s*(width|height|aspect-ratio)\s*:/.test(el.getAttribute('style')||''));
  if (unsized.length) say('performance','notice','image-size','Images without width and height may move the page as they load',unsized);
  const count = all('*').length;
  if (count>3000) say('performance','warning','dom-size',`The page has ${count} elements`);

  const secure = location.protocol==='https:';
  const resolve = value => { try { return new URL(value,document.baseURI); } catch { return null; } };
  if (secure) {
    const mixed = all('script[src],link[rel~=stylesheet][href],img[src],iframe[src],video[src],audio[src],source[src]')
      .filter(el=>resolve(el.getAttribute('src')||el.getAttribute('href'))?.protocol==='http:');
    if (mixed.length) say('security','error','mixed-content','Parts of the page are asked for over plain HTTP',mixed);
  }
  const plain = all('form').filter(el=>resolve(el.getAttribute('action')||'')?.protocol==='http:');
  if (plain.length && (secure || all('input[type=password]').length)) say('security','error','plain-form','Forms are sent over plain HTTP',plain);

  const seen = new Set();
  for (const el of all('a[href]')) {
    const to = resolve(el.getAttribute('href'));
    if (!to || !/^https?:$/.test(to.protocol) || to.username || to.password) continue;
    to.hash = '';
    seen.add(to.href);
  }
  return {found, links:[...seen], elements:count, canonical:canonical[0] ? resolve(canonical[0])?.href ?? null : null};
}
