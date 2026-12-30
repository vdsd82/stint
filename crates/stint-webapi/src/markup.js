// XML, read and written. It is loaded when a page first asks for it.
(() => {
  'use strict';
  const XHTML = 'http://www.w3.org/1999/xhtml', XMLNS = 'http://www.w3.org/2000/xmlns/', XML = 'http://www.w3.org/XML/1998/namespace';
  const text = value => value.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
  const quoted = value => text(value).replace(/"/g, '&quot;').replace(/\t/g, '&#9;').replace(/\n/g, '&#10;').replace(/\r/g, '&#13;');
  const empty = /^(area|base|br|col|embed|hr|img|input|link|meta|param|source|track|wbr)$/;
  function write(node, space) {
    switch (node.nodeType) {
      case 1: {
        const own = node.namespaceURI ?? '';
        const html = own === XHTML;
        const name = html ? node.localName : node.prefix ? node.prefix + ':' + node.localName : node.localName;
        let out = '<' + name;
        const bound = [...node.attributes].some(({name}) => name === (node.prefix ? 'xmlns:' + node.prefix : 'xmlns'));
        if (own !== space && !bound) out += node.prefix && !html ? ` xmlns:${node.prefix}="${quoted(own)}"` : ` xmlns="${quoted(own)}"`;
        for (const {name, value} of node.attributes) out += ` ${name}="${quoted(value)}"`;
        const from = html && node.localName === 'template' ? node.content : node;
        if (!from.firstChild) return out + (html && !empty.test(node.localName) ? `></${name}>` : html ? ' />' : '/>');
        out += '>';
        for (const child of from.childNodes) out += write(child, own);
        return out + `</${name}>`;
      }
      case 3: return text(node.data);
      case 4: return `<![CDATA[${node.data}]]>`;
      case 7: return `<?${node.target} ${node.data}?>`;
      case 8: return `<!--${node.data}-->`;
      case 10: return `<!DOCTYPE ${node.name}${node.publicId ? ` PUBLIC "${node.publicId}"` : node.systemId ? ' SYSTEM' : ''}${node.systemId ? ` "${node.systemId}"` : ''}>`;
      case 9: case 11: {
        let out = '';
        for (const child of node.childNodes) out += write(child, space);
        return out;
      }
      default: throw new TypeError('Expected a Node');
    }
  }
  class XMLSerializer {
    serializeToString(node) {
      if (!(node instanceof Node)) throw new TypeError('Expected a Node');
      return write(node, '');
    }
  }

  const named = {amp: '&', lt: '<', gt: '>', quot: '"', apos: "'"};
  const decode = value => value.replace(/&(?:#x([\da-f]+)|#(\d+)|(\w+));/gi, (all, hex, decimal, name) => {
    if (name) { if (!(name in named)) throw new Error(`Unknown entity ${all}`); return named[name]; }
    return String.fromCodePoint(hex ? parseInt(hex, 16) : Number(decimal));
  });
  // Text that says it is a CDATA section, and is kept so that it goes on
  // saying so.
  const sections = [];
  function cdata(data) {
    const section = document.createTextNode(data);
    Object.defineProperties(section, {nodeType: {value: 4}, nodeName: {value: '#cdata-section'}, [Symbol.toStringTag]: {value: 'CDATASection'}});
    sections.push(section);
    return section;
  }
  function build(source, root) {
    const token = /<!--([\s\S]*?)-->|<!\[CDATA\[([\s\S]*?)\]\]>|<\?([\s\S]*?)\?>|<!DOCTYPE(?:[^\[>]|\[[\s\S]*?\])*>|<\/([^\s>]+)\s*>|<([^\s/>!?]+)((?:\s+[^\s=/>]+\s*=\s*(?:"[^"<]*"|'[^'<]*'))*)\s*(\/?)>|([^<]+)/gy;
    const open = [{node: root, spaces: {'': null, xml: XML, xmlns: XMLNS}}];
    source = source.replace(/^\ufeff/, '').replace(/\r\n?/g, '\n');
    let at = 0;
    while (at < source.length) {
      token.lastIndex = at;
      const found = token.exec(source);
      if (!found) throw new Error('Malformed markup');
      at = token.lastIndex;
      const [, comment, data, , end, start, attributes, closed, words] = found;
      const top = open.at(-1);
      if (comment !== undefined) top.node.appendChild(document.createComment(comment));
      else if (data !== undefined || words !== undefined) {
        if (open.length > 1) top.node.appendChild(data === undefined ? document.createTextNode(decode(words)) : cdata(data));
        else if ((data ?? words).trim()) throw new Error('Text outside the root element');
      } else if (end !== undefined) {
        if (top.name !== end) throw new Error(`Opening and ending tag mismatch: ${top.name} and ${end}`);
        open.pop();
      } else if (start !== undefined) {
        if (open.length === 1 && root.firstElementChild) throw new Error('Extra content at the end of the document');
        const spaces = {...top.spaces}, list = [];
        for (const [, name, , double, single] of attributes.matchAll(/([^\s=]+)\s*=\s*("([^"]*)"|'([^']*)')/g)) {
          const value = decode(double ?? single);
          if (list.some(([other]) => other === name)) throw new Error(`Attribute ${name} redefined`);
          list.push([name, value]);
          if (name === 'xmlns') spaces[''] = value || null;
          else if (name.startsWith('xmlns:')) spaces[name.slice(6)] = value;
        }
        const space = name => {
          const prefix = name.includes(':') ? name.split(':')[0] : '';
          if (!(prefix in spaces)) throw new Error(`Namespace prefix ${prefix} is not defined`);
          return spaces[prefix];
        };
        const element = document.createElementNS(space(start), start);
        for (const [name, value] of list)
          element.setAttributeNS(name === 'xmlns' ? XMLNS : name.includes(':') ? space(name) : null, name, value);
        top.node.appendChild(element);
        if (!closed) open.push({node: element, name: start, spaces});
      }
    }
    if (open.length > 1) throw new Error(`Premature end of data in tag ${open.at(-1).name}`);
    if (!root.firstElementChild) throw new Error('Document is empty');
  }
  // An inert tree that answers as a document does. One that cannot be read
  // holds a `parsererror`, as pages check for.
  function parse(source, type) {
    const made = document.createDocumentFragment();
    try { build(source, made); }
    catch (error) {
      made.replaceChildren();
      const failed = document.createElementNS('http://www.mozilla.org/newlayout/xml/parsererror.xml', 'parsererror');
      failed.textContent = error.message;
      made.appendChild(failed);
    }
    const every = () => [...made.querySelectorAll('*')];
    const listed = list => Object.assign(list, {item: i => list[i] ?? null});
    Object.defineProperties(made, {
      documentElement: {get: () => made.firstElementChild}, contentType: {value: type}, defaultView: {value: null},
      nodeType: {value: 9}, nodeName: {value: '#document'}, URL: {value: document.URL},
      getElementsByTagName: {value: name => listed(every().filter(el => name === '*' || el.tagName === name))},
      getElementsByTagNameNS: {value: (space, name) => listed(every().filter(el => (space === '*' || el.namespaceURI === space) && (name === '*' || el.localName === name)))},
      getElementsByClassName: {value: name => made.querySelectorAll('.' + CSS.escape(name))},
      [Symbol.toStringTag]: {value: 'XMLDocument'},
    });
    for (const key of ['createElement', 'createElementNS', 'createTextNode', 'createComment', 'createDocumentFragment'])
      Object.defineProperty(made, key, {value: document[key].bind(document), configurable: true, writable: true});
    return made;
  }
  return {XMLSerializer, parse};
})
