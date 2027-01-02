// `shown` is what hidden.js returns: text leaves out what the page hides.
(format, selector) => {
  const all = (s, root=document) => Array.from(root.querySelectorAll(s));
  const {gone, veiled, lined, spaced, silent, raw, text, lines, isRemoved, isHidden} = shown;
  const url = el => {
    const href = el.getAttribute('href');
    try { return new URL(href, document.URL).href; } catch { return href; }
  };
  if (selector) return all(selector).filter(el => !isHidden(el)).map(el => lines(el));
  switch (format) {
    case 'links': return all('a[href]').map(a => ({text:text(a), href:url(a)}));
    case 'metadata': {
      const link = document.querySelector('link[rel="canonical"]');
      return {title:document.title, url:document.URL, canonical:link && url(link),
        meta:all('meta[content]').map(el => ({
          name:el.getAttribute('name') || el.getAttribute('property'), content:el.getAttribute('content')
        }))};
    }
    case 'tables': return all('table').filter(el => !isRemoved(el)).map(table =>
      all('tr',table).filter(el => !isRemoved(el)).map(row =>
        all('th,td',row).filter(el => !isRemoved(el)).map(el => text(el))));
    // What the page says of itself for search engines and link previews.
    case 'structured': {
      const data = {title:document.title, url:document.URL, language:document.documentElement.lang || null};
      const canonical = document.querySelector('link[rel="canonical"]');
      if (canonical) data.canonical = url(canonical);
      const put = (into, name, value) => { into[name] = name in into ? [].concat(into[name], value) : value; };
      const meta = {}, openGraph = {}, twitter = {}, unreadable = [];
      for (const el of all('meta[content]')) {
        const name = el.getAttribute('property') || el.getAttribute('name') || el.getAttribute('http-equiv');
        if (!name) continue;
        const content = el.getAttribute('content');
        if (/^twitter:/i.test(name)) put(twitter, name.slice(8), content);
        else if (/^(og|article|product|book|profile|video|music):/i.test(name)) put(openGraph, name.replace(/^og:/i,''), content);
        else put(meta, name, content);
      }
      const jsonLd = all('script[type="application/ld+json" i]').flatMap(el => {
        try { return JSON.parse(el.textContent); } catch (error) { unreadable.push(error.message); return []; }
      });
      const read = scope => {
        const item = {type:scope.getAttribute('itemtype'), properties:{}};
        for (const el of all('[itemprop]',scope)) {
          if (el.parentElement.closest('[itemscope]')!==scope) continue;
          const value = el.hasAttribute('itemscope') ? read(el)
            : el.localName==='meta' ? el.getAttribute('content')
            : el.hasAttribute('href') ? url(el)
            : el.hasAttribute('src') ? new URL(el.getAttribute('src'), document.baseURI).href
            : el.getAttribute('datetime') ?? text(el);
          for (const name of el.getAttribute('itemprop').split(/\s+/).filter(Boolean)) put(item.properties, name, value);
        }
        return item;
      };
      const microdata = all('[itemscope]:not([itemprop])').map(read);
      const alternates = all('link[rel~="alternate"][href]').map(el => ({href:url(el), type:el.getAttribute('type'), language:el.getAttribute('hreflang')}));
      return {...data, meta, openGraph, twitter, jsonLd, microdata, alternates, ...unreadable.length && {unreadable}};
    }
    case 'markdown': {
      const cells = row => Array.from(row.children).filter(el => /^t[dh]$/.test(el.localName) && !gone.has(el));
      // Lines after the first are set in under the mark before it.
      const inset = (mark, content) => mark + content.replace(/\n(?=.)/g, '\n' + ' '.repeat(mark.length));
      const table = (node, walk) => {
        const rows = all('tr',node).filter(row => row.closest('table')===node && !isRemoved(row))
          .map(row => cells(row).map(el => walk(el).trim().replace(/\s*\n\s*/g,' ').replace(/\|/g,'\\|')));
        const width = Math.max(0, ...rows.map(row => row.length));
        // One column is a layout, and so is one with a table in it.
        if (width<2 || node.querySelector('table')) return null;
        const line = row => '| '+Array.from({length:width}, (_,i) => row[i] ?? '').join(' | ')+' |';
        const [head, ...rest] = rows;
        return [line(head), '|'+' --- |'.repeat(width), ...rest.map(line)].join('\n');
      };
      const walk = (node, quiet) => {
        if(node.nodeType === 3) return quiet ? '' : node.textContent.replace(/\s+/g,' ');
        if(node.nodeType !== 1) return '';
        const tag=node.localName;
        if(silent.has(tag) || tag==='head' || gone.has(node)) return '';
        if(tag==='pre') return !raw(node).trim() ? '' : '\n\n```\n'+raw(node).replace(/\n$/,'')+'\n```\n\n';
        if(tag==='img') {
          const alt=(node.getAttribute('alt') ?? '').trim(), src=node.getAttribute('src');
          if(!alt || !src || src.startsWith('data:')) return alt;
          try { return `![${alt}](${new URL(src, document.baseURI).href})`; } catch { return alt; }
        }
        if(tag==='hr') return '\n\n---\n\n';
        // What a style sets apart does not run into what is beside it.
        const inner = node => {
          const parts=[];
          let due='';
          for(const child of node.childNodes) {
            const text=walk(child,veiled.has(node)), mark=lined.has(child) ? '\n' : spaced.has(child) ? ' ' : '';
            if(!text.trim()) { if(!due) parts.push(text); continue; }
            const gap=mark==='\n' ? mark : due || mark;
            const said=parts.at(-1) ?? '\n';
            if(gap==='\n' ? !/\n\s*$/.test(said) && !/^\s*\n/.test(text) : gap && !/\s$/.test(said) && !/^\s/.test(text)) parts.push(gap);
            parts.push(gap==='\n' ? text.replace(/^[ \t]+/,'') : text);
            due=mark;
          }
          return parts.join('');
        };
        if(tag==='table') {
          const made=table(node, inner);
          if(made) return '\n\n'+made+'\n\n';
        }
        const content=inner(node);
        // No empty heading, item or link where the text was hidden.
        if(content.trim()==='' && veiled.has(node) && node.textContent.trim()!=='') return '';
        if(/^h[1-6]$/.test(tag)) return content.trim() ? '\n\n'+'#'.repeat(+tag[1])+' '+content.trim().replace(/\s*\n\s*/g,' ')+'\n\n' : '';
        if(tag==='a' && node.hasAttribute('href')) return content.trim() ? '['+content.trim().replace(/\s*\n\s*/g,' ')+']('+url(node)+')' : '';
        if(tag==='li') {
          // An item with nothing to read, as pages use for spacing, is no item.
          if(!content.trim()) return '';
          const list=node.parentElement;
          const mark=list?.localName==='ol' ? (Number(list.getAttribute('start') ?? 1)+Array.from(list.children).filter(el => el.localName==='li').indexOf(node))+'. ' : '- ';
          return '\n'+inset(mark, content.trim().replace(/\n{2,}/g,'\n'));
        }
        if(tag==='br') return '\n';
        if(tag==='code' || tag==='kbd' || tag==='samp') return content.trim() ? '`'+content.trim()+'`' : '';
        if(tag==='blockquote') return '\n\n'+content.trim().replace(/\n{3,}/g,'\n\n').replace(/^/gm,'> ').replace(/^> $/gm,'>')+'\n\n';
        const marked = mark => content.trim() ? content.replace(/^(\s*)([^]*?)(\s*)$/, `$1${mark}$2${mark}$3`) : content;
        if(tag==='strong' || tag==='b') return marked('**');
        if(tag==='em' || tag==='i') return marked('*');
        if(tag==='del' || tag==='s') return marked('~~');
        if(['p','article','div','section','ul','ol','tr','main','header','footer','nav','aside','figure','figcaption','details','summary','dl','dt','dd','form','fieldset','address'].includes(tag)) return '\n\n'+content.trim()+'\n\n';
        return content;
      };
      return walk(document.body,false).trim().replace(/[ \t]+\n/g,'\n').replace(/\n{3,}/g,'\n\n');
    }
    // The addresses on this site that the page links to, each once, without
    // fragments. Other sites and non-web links are left out.
    case 'map': {
      const origin = new URL(document.URL).origin;
      const found = new Set();
      for (const a of all('a[href]')) {
        let next;
        try { next = new URL(a.getAttribute('href'), document.URL); } catch { continue; }
        if (!/^https?:$/.test(next.protocol) || next.origin !== origin) continue;
        next.hash = '';
        found.add(next.href);
      }
      return [...found];
    }
    default: throw new Error('Unknown output format');
  }
}
