// What a visitor sees of an element's text, for the scripts that read a page.
// Rust reads the page's styles and passes the hidden elements by their place
// in tree order: those not displayed, and those whose own text is invisible.
(document, [removed, invisible]) => {
  const gone = new Set(), veiled = new Set();
  // Walk once by hand: indexing a node list costs its length each time.
  let removedAt = 0, invisibleAt = 0, place = 0;
  for (let el=document.firstElementChild; el && (removedAt<removed.length || invisibleAt<invisible.length); place++) {
    if (removed[removedAt]===place) { gone.add(el); removedAt++; }
    if (invisible[invisibleAt]===place) { veiled.add(el); invisibleAt++; }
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
    const part = node => {
      if (node!==root && apart.has(node.localName) && parts.length && !parts.at(-1).endsWith('\n')) parts.push('\n');
    };
    let node = root;
    for (;;) {
      const kind = node.nodeType;
      if (kind===3 && !(veiled.size && veiled.has(node.parentNode))) parts.push(node.data);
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
  return {gone, veiled, silent, clean, raw, text, lines, isRemoved, isHidden};
}
