// All fields in a row are evaluated relative to the same matching element.
// Use arrays of pairs so even unusual caller-supplied field names are data.
// `shown` is what hidden.js returns: text leaves out what the page hides.
({fields, rows, limit, formats}) => {
  const all = (selector, root=document) => Array.from(root.querySelectorAll(selector));
  const {clean, text, isHidden} = shown;
  // The first `limit` that pass, looking no further than those.
  const first = (nodes, passes) => {
    const taken = [];
    for (const node of nodes) {
      if (taken.length===limit) break;
      if (passes(node)) taken.push(node);
    }
    return taken;
  };
  const absolute = value => {
    try { return new URL(value,document.baseURI).href; } catch { return null; }
  };
  const results = {};
  if (fields.length) {
    const read = (el,attr) => attr ? el.getAttribute(attr) : text(el);
    const readable = rule => el => rule.attribute || !isHidden(el);
    const extract = root => Object.fromEntries(fields.map(([name,rule]) => {
      const nodes = rule.selector ? all(rule.selector,root) : [root];
      const values = first(nodes,readable(rule)).map(el=>read(el,rule.attribute));
      return [name,rule.all ? values : values[0] ?? null];
    }));
    results.fields=rows ? all(rows).slice(0,limit).map(extract) : extract(document.documentElement);
  }
  if (formats.includes('images')) results.images=all('img[src]').slice(0,limit).map(img=>({
    src:absolute(img.getAttribute('src')), alt:img.getAttribute('alt') ?? ''
  }));
  if (formats.includes('headings')) results.headings=first(all('h1,h2,h3,h4,h5,h6'),el=>!isHidden(el))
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
    const source=['article','main'].flatMap(tag=>all(tag)).find(el=>!isHidden(el)) || document.body;
    const aside=el=>el.matches('nav,footer,aside,[aria-hidden="true"]');
    const beside=el=>{
      for (; el!==source; el=el.parentElement) if (aside(el)) return true;
      return false;
    };
    const heading=all('h1',source).find(el=>!isHidden(el) && !beside(el));
    const meta=name=>document.querySelector('meta[name="'+name+'"]')?.getAttribute('content') ?? null;
    results.article={title:heading && text(heading,aside) || clean(document.title),
      author:meta('author'),description:meta('description'),text:text(source,aside)};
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
