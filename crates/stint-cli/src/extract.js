// All fields in a row are evaluated relative to the same matching element.
// Use arrays of pairs so even unusual caller-supplied field names are data.
({fields, rows, limit, formats}) => {
  const all = (selector, root=document) => Array.from(root.querySelectorAll(selector));
  const clean = text => text.trim().replace(/\s+/g,' ');
  const text = node => clean(node.textContent);
  const absolute = value => {
    try { return new URL(value,document.baseURI).href; } catch { return null; }
  };
  const results = {};
  if (fields.length) {
    const read = (el,attr) => attr ? el.getAttribute(attr) : text(el);
    const extract = root => Object.fromEntries(fields.map(([name,rule]) => {
      const nodes = rule.selector ? all(rule.selector,root).slice(0,limit) : [root];
      const values = nodes.map(el=>read(el,rule.attribute));
      return [name,rule.all ? values : values[0] ?? null];
    }));
    results.fields=rows ? all(rows).slice(0,limit).map(extract) : extract(document.documentElement);
  }
  if (formats.includes('images')) results.images=all('img[src]').slice(0,limit).map(img=>({
    src:absolute(img.getAttribute('src')), alt:img.getAttribute('alt') ?? ''
  }));
  if (formats.includes('headings')) results.headings=all('h1,h2,h3,h4,h5,h6').slice(0,limit)
    .map(el=>({level:Number(el.localName[1]),text:text(el)}));
  if (formats.includes('jsonld') || formats.includes('products')) {
    const blocks=[];
    for (const el of all('script[type="application/ld+json"]').slice(0,limit)) {
      try { blocks.push(JSON.parse(el.textContent)); } catch {}
    }
    if (formats.includes('jsonld')) results.jsonld=blocks;
    if (formats.includes('products')) {
      const products=[];
      const pending=blocks.slice().reverse();
      while (pending.length && products.length<limit) {
        const item=pending.pop();
        if (!item || typeof item!=='object') continue;
        if ([item['@type']].flat().includes('Product')) products.push(item);
        const children=Array.isArray(item) ? item : item['@graph'];
        if (Array.isArray(children))
          for (let i=children.length-1;i>=0;i--) pending.push(children[i]);
      }
      results.products=products;
    }
  }
  if (formats.includes('article')) {
    const source=document.querySelector('article') || document.querySelector('main') || document.body;
    const copy=source.cloneNode(true);
    for (const el of all('script,style,nav,footer,aside,template,noscript,[hidden],[aria-hidden="true"]',copy))
      el.remove();
    const meta=name=>document.querySelector('meta[name="'+name+'"]')?.getAttribute('content') ?? null;
    results.article={title:clean(copy.querySelector('h1')?.textContent || document.title),
      author:meta('author'),description:meta('description'),text:text(copy)};
  }
  if (formats.includes('map')) {
    const seen=new Set();
    const origin=new URL(document.URL).origin;
    for (const a of all('a[href]')) {
      const link=URL.parse(a.getAttribute('href'),document.baseURI);
      if (!link || link.origin!==origin || !['http:','https:'].includes(link.protocol) ||
          link.username || link.password) continue;
      link.hash='';
      seen.add(link.href);
      if (seen.size===limit) break;
    }
    results.map=Array.from(seen);
  }
  return results;
}
