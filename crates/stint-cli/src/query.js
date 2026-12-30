// `shown` is what hidden.js returns: text leaves out what the page hides.
(format, selector) => {
  const all = (s, root=document) => Array.from(root.querySelectorAll(s));
  const {gone, veiled, silent, raw, text, isRemoved, isHidden} = shown;
  const url = el => {
    const href = el.getAttribute('href');
    try { return new URL(href, document.URL).href; } catch { return href; }
  };
  if (selector) return all(selector).filter(el => !isHidden(el)).map(el => text(el));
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
    case 'markdown': {
      const walk = (node, quiet) => {
        if(node.nodeType === 3) return quiet ? '' : node.textContent.replace(/\s+/g,' ');
        if(node.nodeType !== 1) return '';
        const tag=node.localName;
        if(silent.has(tag) || tag==='head' || gone.has(node)) return '';
        const content=Array.from(node.childNodes,child => walk(child,veiled.has(node))).join('');
        // No empty heading, item or link where the text was hidden.
        if(content.trim()==='' && veiled.has(node) && node.textContent.trim()!=='') return '';
        if(/^h[1-6]$/.test(tag)) return '\n\n'+'#'.repeat(+tag[1])+' '+content.trim()+'\n\n';
        if(tag==='a' && node.hasAttribute('href')) return '['+content+']('+url(node)+')';
        if(tag==='li') return '\n- '+content.trim();
        if(tag==='br') return '\n';
        if(tag==='strong' || tag==='b') return '**'+content+'**';
        if(tag==='em' || tag==='i') return '*'+content+'*';
        if(tag==='pre') return '\n\n```\n'+raw(node)+'\n```\n\n';
        if(['p','article','div','section','ul','ol','tr'].includes(tag)) return '\n\n'+content.trim()+'\n\n';
        return content;
      };
      return walk(document.body,false).trim().replace(/\n{3,}/g,'\n\n');
    }
    default: throw new Error('Unknown output format');
  }
}
