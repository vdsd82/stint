(format, selector) => {
  const all = (s, root=document) => Array.from(root.querySelectorAll(s));
  const text = el => el.textContent.trim().replace(/\s+/g, ' ');
  const url = el => {
    const href = el.getAttribute('href');
    try { return new URL(href, document.URL).href; } catch { return href; }
  };
  if (selector) return all(selector).map(text);
  switch (format) {
    case 'links': return all('a[href]').map(a => ({text:text(a), href:url(a)}));
    case 'metadata': {
      const link = document.querySelector('link[rel="canonical"]');
      return {title:document.title, url:document.URL, canonical:link && url(link),
        meta:all('meta[content]').map(el => ({
          name:el.getAttribute('name') || el.getAttribute('property'), content:el.getAttribute('content')
        }))};
    }
    case 'tables': return all('table').map(table =>
      all('tr',table).map(row => all('th,td',row).map(text)));
    case 'markdown': {
      const walk = node => {
        if(node.nodeType === 3) return node.textContent.replace(/\s+/g,' ');
        if(node.nodeType !== 1) return '';
        const tag=node.localName;
        if(['script','style','template','noscript','head'].includes(tag) || node.hasAttribute('hidden')) return '';
        const content=Array.from(node.childNodes,walk).join('');
        if(/^h[1-6]$/.test(tag)) return '\n\n'+'#'.repeat(+tag[1])+' '+content.trim()+'\n\n';
        if(tag==='a' && node.hasAttribute('href')) return '['+content+']('+url(node)+')';
        if(tag==='li') return '\n- '+content.trim();
        if(tag==='br') return '\n';
        if(tag==='strong' || tag==='b') return '**'+content+'**';
        if(tag==='em' || tag==='i') return '*'+content+'*';
        if(tag==='pre') return '\n\n```\n'+node.textContent+'\n```\n\n';
        if(['p','article','div','section','ul','ol','tr'].includes(tag)) return '\n\n'+content.trim()+'\n\n';
        return content;
      };
      return walk(document.body).trim().replace(/\n{3,}/g,'\n\n');
    }
    default: throw new Error('Unknown output format');
  }
}
