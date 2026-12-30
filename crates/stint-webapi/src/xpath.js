// XPath 1.0, as `document.evaluate` has it. An expression becomes a tree of
// functions of where it is asked: a node, its position and how many there are.
(() => {
  'use strict';
  const HTML = 'http://www.w3.org/1999/xhtml';
  const wrong = text => new DOMException(`The string '${text}' is not a valid XPath expression.`, 'SyntaxError');

  // ---- Reading ----
  const TOKEN = /\s*(?:(\d+(?:\.\d*)?|\.\d+)|"([^"]*)"|'([^']*)'|(\/\/|::|\.\.|!=|<=|>=|[()[\]@,|+=<>/*$.-])|([\p{L}_][\p{L}\p{N}\p{M}_.\u00b7-]*(?::(?!:)(?:\*|[\p{L}_][\p{L}\p{N}\p{M}_.\u00b7-]*))?))/uy;
  function read(text) {
    const tokens = [];
    let at = 0;
    const end = text.trimEnd().length;
    while (at < end) {
      TOKEN.lastIndex = at;
      const found = TOKEN.exec(text);
      if (!found) throw wrong(text);
      at = TOKEN.lastIndex;
      const [, number, double, single, sign, name] = found;
      // After something that has a value, a word or a star joins it to the next.
      const last = tokens.at(-1);
      const joins = last && !(last.kind === 'sign' && /^(\/\/|::|!=|<=|>=|[([@,|+=<>/$-])$/.test(last.value) || last.kind === 'join');
      if (number !== undefined) tokens.push({kind: 'number', value: Number(number)});
      else if (double !== undefined || single !== undefined) tokens.push({kind: 'text', value: double ?? single});
      else if (sign !== undefined) tokens.push(sign === '*' && !joins ? {kind: 'name', value: '*'} : {kind: joins && sign === '*' ? 'join' : 'sign', value: sign});
      else if (joins) {
        if (!/^(and|or|div|mod)$/.test(name)) throw wrong(text);
        tokens.push({kind: 'join', value: name});
      } else tokens.push({kind: 'name', value: name});
    }
    return tokens;
  }

  // ---- Values ----
  const words = node => node.nodeType === 2 ? node.value : node.nodeType === 9 || node.nodeType === 1 || node.nodeType === 11 ? inside(node) : node.data ?? '';
  // A document's own `textContent` is null.
  const inside = node => node.nodeType === 1 ? node.textContent : [...node.childNodes].filter(child => /^[134]$/.test(child.nodeType)).map(words).join('');
  const string = value => Array.isArray(value) ? value.length ? words(value[0]) : '' : typeof value === 'number' ? plain(value) : String(value);
  const plain = value => {
    const text = String(value);
    // There is no exponent in XPath.
    return text.includes('e') ? Number.isInteger(value) ? BigInt(value).toString() : value.toFixed(20).replace(/\.?0+$/, '') : text;
  };
  const number = value => {
    if (typeof value === 'number') return value;
    if (typeof value === 'boolean') return +value;
    const text = string(value).trim();
    return /^-?(\d+(\.\d*)?|\.\d+)$/.test(text) ? Number(text) : NaN;
  };
  const boolean = value => Array.isArray(value) ? value.length > 0 : !!value;
  const compare = (sign, a, b) => {
    const one = (a, b) => {
      if (sign === '=' || sign === '!=') {
        const same = typeof a === 'boolean' || typeof b === 'boolean' ? boolean(a) === boolean(b)
          : typeof a === 'number' || typeof b === 'number' ? number(a) === number(b) : string(a) === string(b);
        return same === (sign === '=');
      }
      a = number(a); b = number(b);
      return sign === '<' ? a < b : sign === '>' ? a > b : sign === '<=' ? a <= b : a >= b;
    };
    // Any node of a set may be the one that compares.
    if (Array.isArray(a) && typeof b === 'boolean') return one(boolean(a), b);
    if (Array.isArray(b) && typeof a === 'boolean') return one(a, boolean(b));
    if (Array.isArray(a)) return a.some(node => Array.isArray(b) ? compare(sign, words(node), b) : one(words(node), b));
    if (Array.isArray(b)) return b.some(node => one(a, words(node)));
    return one(a, b);
  };

  // ---- Nodes ----
  const parentOf = node => node.nodeType === 2 ? node.ownerElement : node.parentNode;
  const rootOf = node => { for (let up; (up = parentOf(node));) node = up; return node; };
  const above = node => { const list = []; for (let up = parentOf(node); up; up = parentOf(up)) list.push(up); return list; };
  const below = (node, list = []) => {
    if (node.nodeType !== 2) for (let child = node.firstChild; child; child = child.nextSibling) { list.push(child); below(child, list); }
    return list;
  };
  const beside = (node, key) => { const list = []; if (node.nodeType !== 2) for (let next = node[key]; next; next = next[key]) list.push(next); return list; };
  const AXES = {
    child: node => node.nodeType === 2 ? [] : [...node.childNodes],
    descendant: node => below(node),
    'descendant-or-self': node => below(node, [node]),
    parent: node => { const up = parentOf(node); return up ? [up] : []; },
    ancestor: above,
    'ancestor-or-self': node => [node, ...above(node)],
    self: node => [node],
    'following-sibling': node => beside(node, 'nextSibling'),
    'preceding-sibling': node => beside(node, 'previousSibling'),
    following: node => (node.nodeType === 2 ? [...below(node.ownerElement), ...AXES.following(node.ownerElement)]
      : [node, ...above(node)].flatMap(at => beside(at, 'nextSibling').flatMap(next => below(next, [next])))),
    preceding: node => (node.nodeType === 2 ? AXES.preceding(node.ownerElement)
      : [node, ...above(node)].flatMap(at => beside(at, 'previousSibling').flatMap(next => below(next, [next]).reverse()))),
    attribute: node => node.nodeType === 1 ? [...node.attributes].filter(attribute => attribute.namespaceURI !== 'http://www.w3.org/2000/xmlns/') : [],
    namespace: () => [],
  };
  const ordered = nodes => {
    const list = [...new Set(nodes)];
    if (list.length < 2) return list;
    const place = node => node.nodeType === 2 ? node.ownerElement : node;
    return list.sort((a, b) => {
      const [x, y] = [place(a), place(b)];
      if (x !== y) return x.compareDocumentPosition(y) & 4 ? -1 : 1;
      if (a.nodeType !== 2 || b.nodeType !== 2) return a.nodeType === 2 ? 1 : -1;
      const all = [...x.attributes];
      return all.indexOf(a) - all.indexOf(b);
    });
  };

  // ---- Functions ----
  const spaced = text => text.replace(/^[ \t\r\n]+|[ \t\r\n]+$/g, '').replace(/[ \t\r\n]+/g, ' ');
  const nearest = value => Number.isFinite(value) ? Math.floor(value + .5) : value;
  const first = (at, set) => { if (set && !Array.isArray(set)) throw new TypeError('Expected a node set'); return set ? set[0] : at.node; };
  const set = value => { if (!Array.isArray(value)) throw new DOMException('Expected a node set', 'SyntaxError'); return value; };
  // Each with the fewest and most arguments it takes.
  const FUNCTIONS = {
    last: [0, 0, at => at.size], position: [0, 0, at => at.position], count: [1, 1, (_, nodes) => set(nodes).length],
    id: [1, 1, (at, value) => {
      const root = rootOf(at.node), ids = (Array.isArray(value) ? value.map(words).join(' ') : string(value)).split(/\s+/).filter(Boolean);
      return ordered(ids.map(id => root.getElementById?.(id) ?? root.querySelector?.('#' + CSS.escape(id))).filter(Boolean));
    }],
    'local-name': [0, 1, (at, nodes) => { const node = first(at, nodes); return node?.localName ?? (node?.nodeType === 7 ? node.target : ''); }],
    'namespace-uri': [0, 1, (at, nodes) => first(at, nodes)?.namespaceURI ?? ''],
    name: [0, 1, (at, nodes) => {
      const node = first(at, nodes);
      return node?.nodeType === 2 ? node.name : node?.nodeType === 7 ? node.target : node?.nodeType === 1 ? (node.prefix ? node.prefix + ':' : '') + node.localName : '';
    }],
    string: [0, 1, (at, value) => value === undefined ? words(at.node) : string(value)],
    concat: [2, Infinity, (_, ...parts) => parts.map(string).join('')],
    'starts-with': [2, 2, (_, a, b) => string(a).startsWith(string(b))], contains: [2, 2, (_, a, b) => string(a).includes(string(b))],
    'substring-before': [2, 2, (_, a, b) => { a = string(a); const at = a.indexOf(string(b)); return at < 0 ? '' : a.slice(0, at); }],
    'substring-after': [2, 2, (_, a, b) => { a = string(a); b = string(b); const at = a.indexOf(b); return at < 0 ? '' : a.slice(at + b.length); }],
    substring: [2, 3, (_, text, from, length) => {
      from = nearest(number(from));
      const to = length === undefined ? Infinity : from + nearest(number(length));
      return [...string(text)].filter((_, i) => i + 1 >= from && i + 1 < to).join('');
    }],
    'string-length': [0, 1, (at, value) => [...value === undefined ? words(at.node) : string(value)].length],
    'normalize-space': [0, 1, (at, value) => spaced(value === undefined ? words(at.node) : string(value))],
    translate: [3, 3, (_, text, from, to) => { from = [...string(from)]; to = [...string(to)]; return [...string(text)].map(c => { const i = from.indexOf(c); return i < 0 ? c : to[i] ?? ''; }).join(''); }],
    boolean: [1, 1, (_, value) => boolean(value)], not: [1, 1, (_, value) => !boolean(value)], true: [0, 0, () => true], false: [0, 0, () => false],
    lang: [1, 1, (at, wanted) => {
      for (const node of [at.node, ...above(at.node)]) {
        const lang = node.nodeType === 1 ? node.getAttribute('xml:lang') ?? node.getAttribute('lang') : null;
        if (lang !== null) return (lang.toLowerCase() + '-').startsWith(string(wanted).toLowerCase() + '-');
      }
      return false;
    }],
    number: [0, 1, (at, value) => number(value === undefined ? words(at.node) : value)],
    sum: [1, 1, (_, nodes) => set(nodes).reduce((total, node) => total + number(words(node)), 0)],
    floor: [1, 1, (_, value) => Math.floor(number(value))], ceiling: [1, 1, (_, value) => Math.ceil(number(value))], round: [1, 1, (_, value) => nearest(number(value))],
  };
  const KINDS = /^(node|text|comment|processing-instruction)$/;

  // ---- Expressions ----
  function compile(text, resolver) {
    const tokens = read(text);
    let at = 0;
    const peek = (value, kind = 'sign') => tokens[at]?.kind === kind && tokens[at].value === value;
    const take = (value, kind) => peek(value, kind) && !!++at;
    const need = value => { if (!take(value)) throw wrong(text); };
    const chain = (next, signs, kind, does) => () => {
      let left = next();
      while (tokens[at]?.kind === kind && signs.includes(tokens[at].value)) {
        const sign = tokens[at++].value, a = left, b = next();
        left = at => does(sign, a, b, at);
      }
      return left;
    };
    const space = name => {
      const prefix = name.includes(':') ? name.split(':')[0] : null;
      if (prefix === null) return undefined;
      const found = typeof resolver === 'function' ? resolver(prefix) : resolver?.lookupNamespaceURI?.(prefix);
      if (!found) throw new DOMException(`The string '${text}' contains unresolvable namespaces.`, 'NamespaceError');
      return found;
    };
    function test(axis) {
      const token = tokens[at++];
      if (token?.kind !== 'name') throw wrong(text);
      const name = token.value;
      if (peek('(') && KINDS.test(name)) {
        at++;
        const target = name === 'processing-instruction' && tokens[at]?.kind === 'text' ? tokens[at++].value : null;
        need(')');
        const type = {text: [3, 4], comment: [8], 'processing-instruction': [7]}[name];
        return {passes: node => !type || type.includes(node.nodeType) && (target === null || node.target === target)};
      }
      const main = axis === 'attribute' ? 2 : 1;
      if (name === '*') return {passes: node => node.nodeType === main, tag: '*'};
      const wanted = space(name), local = name.split(':').at(-1);
      if (wanted !== undefined) return {passes: node => node.nodeType === main && node.namespaceURI === wanted && (local === '*' || node.localName === local)};
      // A name with no prefix is of HTML elements in an HTML page, however
      // it is spelt, and of no namespace anywhere else.
      const lower = local.toLowerCase();
      return {tag: /^[a-z][a-z\d]*$/.test(lower) ? lower : undefined, passes: main === 2 ? node => node.nodeType === 2 && !node.namespaceURI && (node.localName === local || node.ownerElement?.namespaceURI === HTML && node.localName === lower)
        : node => node.nodeType === 1 && (node.namespaceURI === HTML ? node.localName === lower : !node.namespaceURI && node.localName === local)};
    }
    const predicates = () => {
      const list = [];
      while (take('[')) {
        const from = at, does = or();
        need(']');
        // One that can only be true or false, and asks for no position.
        const own = tokens.slice(from, at - 1);
        const free = !own.some((token, i) => token.kind === 'name' && /^(position|last)$/.test(token.value)
          || /^([+*-]|div|mod)$/.test(token.value) && token.kind !== 'text' && token.kind !== 'name' && depth(own, i) === 0) && (own.some((token, i) => token.kind === 'sign' && /^(=|!=|<|>|<=|>=)$/.test(token.value) && depth(own, i) === 0
          || token.kind === 'join' && /^(and|or)$/.test(token.value) && depth(own, i) === 0) || own[0]?.kind === 'sign' && own[0].value === '@' || own[0]?.kind === 'name' && /^(not|contains|starts-with|boolean)$/.test(own[0].value) && depth(own, own.length - 1) === 1);
        list.push({does, free});
      }
      return list;
    };
    const depth = (list, end) => list.slice(0, end).reduce((n, {kind, value}) => kind !== 'sign' ? n : value === '(' || value === '[' ? n + 1 : value === ')' || value === ']' ? n - 1 : n, 0);
    const filter = (nodes, list) => {
      for (const {does} of list) {
        const size = nodes.length;
        nodes = nodes.filter((node, i) => {
          const value = does({node, position: i + 1, size});
          return typeof value === 'number' ? value === i + 1 : boolean(value);
        });
      }
      return nodes;
    };
    function step() {
      if (take('.')) return {axis: 'self', passes: () => true, list: []};
      if (take('..')) return {axis: 'parent', passes: () => true, list: []};
      let axis = 'child';
      if (take('@')) axis = 'attribute';
      else if (tokens[at + 1]?.kind === 'sign' && tokens[at + 1].value === '::') {
        axis = tokens[at].value;
        if (!Object.hasOwn(AXES, axis)) throw wrong(text);
        at += 2;
      }
      const {passes, tag} = test(axis);
      return {axis, passes, tag, list: predicates()};
    }
    const walk = (from, steps) => {
      let nodes = from;
      for (const {axis, passes, tag, list} of steps) {
        // The engine finds elements by name far faster than a walk does.
        const quick = tag && axis === 'descendant' && nodes.length === 1 && nodes[0].querySelectorAll;
        const found = nodes.map(node => filter((quick ? [...node.querySelectorAll(tag)] : AXES[axis](node)).filter(passes), list));
        nodes = found.length === 1 ? /^(ancestor|preceding)/.test(axis) ? found[0].reverse() : found[0] : ordered(found.flat());
      }
      return nodes;
    };
    function steps(list = []) {
      const all = {axis: 'descendant-or-self', passes: () => true, list: []};
      const add = () => {
        const next = step(), last = list.at(-1);
        // `//a` is every `a` below, unless it asks which child one is.
        if (last === all && next.axis === 'child' && next.list.every(one => one.free)) list[list.length - 1] = {...next, axis: 'descendant'};
        else list.push(next);
      };
      if (list[0] === 'all') list[0] = all;
      add();
      for (;;) {
        if (take('//')) list.push(all); else if (!take('/')) return list;
        add();
      }
    }
    const starts = () => tokens[at]?.kind === 'name' || ['.', '..', '@'].some(sign => peek(sign));
    function path() {
      if (take('//')) { const list = steps(['all']); return at => walk([rootOf(at.node)], list); }
      if (take('/')) { const list = starts() ? steps() : []; return at => walk([rootOf(at.node)], list); }
      const token = tokens[at], calls = token?.kind === 'name' && !KINDS.test(token.value) && tokens[at + 1]?.kind === 'sign' && tokens[at + 1].value === '(';
      if (!calls && starts()) { const list = steps(); return at => walk([at.node], list); }
      let main;
      if (take('(')) { main = or(); need(')'); }
      else if (token?.kind === 'number' || token?.kind === 'text') { at++; main = () => token.value; }
      else if (calls) {
        at += 2;
        const args = [];
        if (!take(')')) { do args.push(or()); while (take(',')); need(')'); }
        if (!Object.hasOwn(FUNCTIONS, token.value)) throw wrong(text);
        const [least, most, does] = FUNCTIONS[token.value];
        if (args.length < least || args.length > most) throw wrong(text);
        main = at => does(at, ...args.map(arg => arg(at)));
      } else throw wrong(text);
      const list = predicates();
      const more = take('//') ? steps(['all']) : take('/') ? steps() : null;
      if (!list.length && !more) return main;
      return at => { const nodes = filter(set(main(at)), list); return more ? walk(nodes, more) : nodes; };
    }
    const union = chain(path, ['|'], 'sign', (_, a, b, at) => ordered([...set(a(at)), ...set(b(at))]));
    const minus = () => { let odd = false, any = false; while (take('-')) { odd = !odd; any = true; } const value = union(); return any ? at => odd ? -number(value(at)) : number(value(at)) : value; };
    const product = chain(minus, ['*', 'div', 'mod'], 'join', (sign, a, b, at) => { a = number(a(at)); b = number(b(at)); return sign === '*' ? a * b : sign === 'div' ? a / b : a % b; });
    const sum = chain(product, ['+', '-'], 'sign', (sign, a, b, at) => sign === '+' ? number(a(at)) + number(b(at)) : number(a(at)) - number(b(at)));
    const order = chain(sum, ['<', '>', '<=', '>='], 'sign', (sign, a, b, at) => compare(sign, a(at), b(at)));
    const same = chain(order, ['=', '!='], 'sign', (sign, a, b, at) => compare(sign, a(at), b(at)));
    const and = chain(same, ['and'], 'join', (_, a, b, at) => boolean(a(at)) && boolean(b(at)));
    const or = chain(and, ['or'], 'join', (_, a, b, at) => boolean(a(at)) || boolean(b(at)));
    const made = or();
    if (at < tokens.length) throw wrong(text);
    return made;
  }

  // ---- What a page is given ----
  const key = {};
  const TYPES = ['ANY_TYPE', 'NUMBER_TYPE', 'STRING_TYPE', 'BOOLEAN_TYPE', 'UNORDERED_NODE_ITERATOR_TYPE', 'ORDERED_NODE_ITERATOR_TYPE',
    'UNORDERED_NODE_SNAPSHOT_TYPE', 'ORDERED_NODE_SNAPSHOT_TYPE', 'ANY_UNORDERED_NODE_TYPE', 'FIRST_ORDERED_NODE_TYPE'];
  class XPathResult {
    #value;
    #at = 0;
    #type;
    constructor(token, value, type) {
      if (token !== key) throw new TypeError('Illegal constructor');
      if (!type) type = Array.isArray(value) ? 4 : typeof value === 'number' ? 1 : typeof value === 'string' ? 2 : 3;
      if (type > 3 && !Array.isArray(value)) throw new TypeError('The result is not a node set, and therefore cannot be converted to the desired type.');
      this.#type = type;
      this.#value = type === 1 ? number(value) : type === 2 ? string(value) : type === 3 ? boolean(value) : value;
    }
    #as(...types) {
      if (!types.includes(this.#type)) throw new TypeError(`The result type is not ${types[0] < 4 ? 'one of that kind' : 'a node set of that kind'}.`);
      return this.#value;
    }
    get resultType() { return this.#type; }
    get numberValue() { return this.#as(1); }
    get stringValue() { return this.#as(2); }
    get booleanValue() { return this.#as(3); }
    get invalidIteratorState() { return false; }
    get snapshotLength() { return this.#as(6, 7).length; }
    get singleNodeValue() { return this.#as(8, 9)[0] ?? null; }
    iterateNext() { return this.#as(4, 5)[this.#at++] ?? null; }
    snapshotItem(index) { return this.#as(6, 7)[index >>> 0] ?? null; }
  }
  TYPES.forEach((name, value) => { for (const on of [XPathResult, XPathResult.prototype]) Object.defineProperty(on, name, {value, enumerable: true}); });
  class XPathExpression {
    #does;
    constructor(token, does) {
      if (token !== key) throw new TypeError('Illegal constructor');
      this.#does = does;
    }
    evaluate(node, type = 0) {
      if (!(node instanceof Node)) throw new TypeError('Expected a Node');
      type = Number(type) & 0xffff;
      if (type > 9) throw new DOMException('Unknown result type', 'NotSupportedError');
      return new XPathResult(key, this.#does({node, position: 1, size: 1}), type);
    }
  }
  // Pages ask for the same few over and over.
  const kept = new Map();
  const expression = (text, resolver) => {
    text = String(text);
    if (resolver) return new XPathExpression(key, compile(text, resolver));
    let made = kept.get(text);
    if (!made) {
      if (kept.size >= 200) kept.clear();
      kept.set(text, made = new XPathExpression(key, compile(text, null)));
    }
    return made;
  };
  const methods = {
    evaluate(text, node, resolver = null, type = 0) { return expression(text, resolver).evaluate(node, type); },
    createExpression(text, resolver = null) { return expression(text, resolver); },
    createNSResolver(node) { return node; },
  };
  class XPathEvaluator {}
  for (const [name, value] of Object.entries(methods)) Object.defineProperty(XPathEvaluator.prototype, name, {value, writable: true, configurable: true, enumerable: true});
  const all = {XPathResult, XPathExpression, XPathEvaluator};
  for (const [name, made] of Object.entries(all)) Object.defineProperty(made.prototype, Symbol.toStringTag, {value: name, configurable: true});
  return {...all, ...methods};
})
