// What a visitor sees of an element's text, for the scripts that read a page.
// Rust reads the page's styles and passes the hidden elements by their place
// in tree order: those not displayed, and those whose own text is invisible.
// With them come those a style sets on lines of their own, or only apart.
(document, places) => {
  const found = places.map(() => new Set()), [gone, veiled, lined, spaced] = found;
  // Walk once by hand: indexing a node list costs its length each time.
  const at = places.map(() => 0);
  let left = places.reduce((sum, list) => sum+list.length, 0), place = 0;
  for (let el=document.firstElementChild; el && left; place++) {
    for (let i=0; i<places.length; i++) if (places[i][at[i]]===place) { found[i].add(el); at[i]++; left--; }
    let next = el.firstElementChild;
    while (el && !next) { next = el.nextElementSibling; if (!next) el = el.parentElement; }
    el = next;
  }
  const silent = new Set(['script','style','template','noscript']);
  // What starts on a line of its own, so that words do not run together.
  const apart = new Set(('address article aside blockquote br dd details div dl dt fieldset figcaption figure footer form '
    + 'h1 h2 h3 h4 h5 h6 header hr li main nav ol option p pre section summary table td th tr ul').split(' '));
  const clean = text => text.trim().replace(/\s+/g,' ');
  const isRemoved = el => {
    if (gone.size) for (let at=el; at; at=at.parentElement) if (gone.has(at)) return true;
    return false;
  };
  // Without recursion, as a page may nest deeper than the stack goes.
  const raw = (root, skip) => {
    if (isRemoved(root)) return '';
    // Asked for by name, a script or a style is its source.
    if (silent.has(root.localName)) return root.textContent;
    const parts = [];
    // What a style has come before the next text.
    let due = '';
    const part = node => {
      if (node===root || !parts.length || parts.at(-1).endsWith('\n')) return;
      if (apart.has(node.localName)) { parts.push('\n'); due = ''; }
      else if (lined.has(node)) due = '\n';
      else if (spaced.has(node)) due ||= ' ';
    };
    let node = root;
    for (;;) {
      const kind = node.nodeType;
      if (kind===3 && node.data && !(veiled.size && veiled.has(node.parentNode))) {
        if (due && !node.data.startsWith('\n')) parts.push(due);
        due = '';
        parts.push(node.data);
      }
      if (kind===1 && !gone.has(node)) part(node);
      const enter = node===root || kind===1 && !gone.has(node) && !silent.has(node.localName) && !skip?.(node);
      let next = enter ? node.firstChild : null;
      while (!next) {
        if (node===root) return parts.join('');
        if (node.nodeType===1 && !gone.has(node)) part(node);
        next = node.nextSibling;
        if (!next) node = node.parentNode;
      }
      node = next;
    }
  };
  const text = (el, skip) => clean(raw(el, skip));
  // The lines of preformatted text are part of it.
  const lines = el => el.localName==='pre' ? raw(el).replace(/^\n+|\s+$/g,'') : text(el);
  // Whether styles hide all the text an element has.
  const isHidden = el => isRemoved(el) || text(el)==='' && clean(el.textContent)!=='';
  return {gone, veiled, lined, spaced, silent, clean, raw, text, lines, isRemoved, isHidden};
}
