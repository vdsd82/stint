// Non-rendering observers. Geometry uses the same rectangles as the rest
// of the engine, so it cannot infer visibility from a CSS layout.
((defined, attributes) => {
  const expose = (name, value) => Object.defineProperty(globalThis, name,
    {value, writable:true, configurable:true});
  // What moves targets in or out of view. The last is for a frame, whose
  // own window may be out of view: a tab says how much of it is not.
  const changes = ['scroll','resize','__stintseen'];
  class IntersectionObserver {
    #targets = new Set();
    #pending = new Set();
    #callback;
    #frame;
    // What was last said of each target, for what scrolling changes.
    #said = new WeakMap();
    #scrolled = () => { for (const target of this.#targets) this.#pending.add(target); this.#look(); };
    constructor(callback, options = {}) {
      if (typeof callback !== 'function') throw new TypeError('Expected a callback');
      this.#callback = callback;
      this.root = options.root ?? null;
      this.rootMargin = options.rootMargin || '0px 0px 0px 0px';
      this.thresholds = [].concat(options.threshold ?? 0).sort((a,b) => a-b);
    }
    observe(target) {
      if (!(target instanceof Element)) throw new TypeError('Expected Element');
      if (this.#targets.has(target)) return;
      this.#targets.add(target);
      this.#pending.add(target);
      if (this.#targets.size === 1) for (const type of changes) addEventListener(type,this.#scrolled,true);
      this.#look();
    }
    #look() {
      this.#frame ??= requestAnimationFrame(() => {
        this.#frame = undefined;
        const entries = this.takeRecords();
        if (entries.length) this.#callback(entries,this);
      });
    }
    #still() { if (!this.#targets.size) for (const type of changes) removeEventListener(type,this.#scrolled,true); }
    unobserve(target) { this.#targets.delete(target); this.#pending.delete(target); this.#said.delete(target); this.#still(); }
    disconnect() { this.#targets.clear(); this.#pending.clear(); this.#said = new WeakMap(); this.#still(); }
    takeRecords() {
      const rootBounds = this.root?.getBoundingClientRect() ?? new DOMRect(0,0,innerWidth,innerHeight);
      const seen = this.root ? undefined : globalThis.__stintSeen;
      const [left,top,right,bottom] = seen ?? [rootBounds.left,rootBounds.top,rootBounds.right,rootBounds.bottom];
      const result = [];
      for (const target of this.#pending) {
        const rect = target.getBoundingClientRect();
        const x = Math.max(left,rect.left), y = Math.max(top,rect.top);
        const w = Math.min(right,rect.right)-x, h = Math.min(bottom,rect.bottom)-y;
        const isIntersecting = target.isConnected && (!this.root || this.root.contains(target)) && w >= 0 && h >= 0;
        const ratio = !isIntersecting ? 0 : rect.width*rect.height ? w*h/(rect.width*rect.height) : 1;
        // Told again only as it comes into view, leaves it, or passes a threshold.
        const now = isIntersecting ? 1+this.thresholds.filter(least => ratio >= least).length : 0;
        if (this.#said.get(target) === now) continue;
        this.#said.set(target,now);
        result.push({target,time:performance.now(),rootBounds,boundingClientRect:rect,isIntersecting,
          intersectionRect:isIntersecting ? new DOMRect(x,y,w,h) : new DOMRect(),
          intersectionRatio:ratio});
      }
      this.#pending.clear();
      return result;
    }
  }
  expose('IntersectionObserver', IntersectionObserver);

  // Keep a live list of inline sheets. CSSOM edits are separate from
  // the style node's text and do not imply layout or a full cascade.
  // What the scripts share: `web.js` adds to it, and so do those after it.
  const shared = {};
  const sheets = new WeakMap();
  const inline = () => document.getElementsByTagName('style');
  let revision = 0;
  // The sheets of `style` elements whose rules are no longer their text.
  // Held here, as nothing else may keep the element's wrapper.
  const edited = new Set();
  // A rule is its text until a page asks for more. `rules.js` has the rest.
  let raw;
  class Rule {
    #raw;
    static { raw = rule => #raw in rule ? rule.#raw : undefined; }
    constructor(text, sheet, parent) { this.cssText = text; this.#raw = {text, sheet, parent}; }
  }
  const whole = rule => shared.makers.rules('upgrade')(rule);
  for (const name of ['type','selectorText','style','cssRules','media','conditionText','name','keyText','href','parentStyleSheet','parentRule','insertRule','deleteRule','appendRule','findRule',Symbol.toStringTag])
    Object.defineProperty(Rule.prototype,name,{configurable:true,get() {return whole(this)[name];},set(value) {whole(this)[name]=value;}});
  const PIECE = /"(?:[^"\\]|\\[\s\S])*"|'(?:[^'\\]|\\[\s\S])*'|\/\*[\s\S]*?\*\/|[{};]/g;
  // The rules in some text, each with whether it has a block.
  function split(text) {
    if (text.includes('/*')) text = text.replace(PIECE,piece=>piece.startsWith('/*') ? '' : piece);
    const pieces = [];
    let start = 0, deep = 0;
    const end = (at,block) => {
      const piece = text.slice(start,at).trim();
      if (piece) pieces.push([piece,block]);
    };
    for (const {0:mark,index} of text.matchAll(PIECE)) {
      if (mark === '{') deep++;
      else if (mark === '}') {
        if (deep && !--deep) end(index+1,true);
        if (!deep) start = index+1;
      } else if (mark === ';' && !deep) { end(index,false); start = index+1; }
    }
    // What the text leaves open ends with it.
    if (deep) { text += '}'.repeat(deep); end(text.length,true); } else end(text.length,false);
    return pieces;
  }
  const braceOf = text => { for (const {0:mark,index} of text.matchAll(PIECE)) if (mark === '{') return index; return -1; };
  const written = sheet => sheet.disabled ? '' : sheet.cssRules.map(rule => rule.cssText).filter(text => !/^@(import|charset)/i.test(text)).join('\n');
  // A page may write to the style of a rule it was given, which is only
  // seen by looking at what the rule says now.
  const watched = new Map();
  const looked = () => {
    for (const [sheet,before] of watched) {
      const now = written(sheet);
      if (now === before) continue;
      watched.set(sheet,now);
      edited.add(sheet);
      revision++;
    }
  };
  let adopted = [];
  Object.defineProperty(Document.prototype,'adoptedStyleSheets',{configurable:true,enumerable:true,get() { return adopted; },set(value) {
    adopted = Array.from(value);
    revision++;
  }});
  Object.defineProperty(document,'__stintCSSVersion',{get:()=>{ if (watched.size) looked(); return revision; }});
  const listed = rules => Object.defineProperties(rules,{item:{value:i=>rules[i] ?? null},[Symbol.toStringTag]:{value:'CSSRuleList'}});
  class CSSStyleSheet {
    #off = false;
    #media;
    ownerNode = null;
    ownerRule = null;
    parentStyleSheet = null;
    href = null;
    constructor({media = '', disabled = false} = {}) {
      this.cssRules = listed([]);
      this.#media = media;
      this.#off = !!disabled;
    }
    get type() { return 'text/css'; }
    get title() { return this.ownerNode?.getAttribute('title') ?? null; }
    get rules() { return this.cssRules; }
    get disabled() { return this.#off; }
    set disabled(off) {
      if (this.#off === !!off) return;
      this.#off = !!off;
      revision++;
      edited.add(this);
    }
    get media() {
      if (typeof this.#media === 'string') this.#media = shared.makers.rules('mediaOf')(this.ownerNode?.getAttribute('media') ?? this.#media);
      return this.#media;
    }
    replaceSync(text) {
      if (this.ownerNode) throw new DOMException('Not a constructed sheet','NotAllowedError');
      this.cssRules.length = 0;
      for (const [piece,block] of split(String(text))) if (block) this.cssRules.push(new Rule(piece,this,null));
      revision++;
    }
    async replace(text) { this.replaceSync(text); return this; }
    insertRule(rule, index = 0) {
      if (index < 0 || index > this.cssRules.length) throw new DOMException('Index out of range','IndexSizeError');
      revision++;
      edited.add(this);
      this.cssRules.splice(index,0,new Rule(String(rule),this,null));
      return index;
    }
    deleteRule(index) {
      if (index < 0 || index >= this.cssRules.length) throw new DOMException('Index out of range','IndexSizeError');
      revision++;
      edited.add(this);
      this.cssRules.splice(index,1);
    }
    addRule(selector = 'undefined', style = 'undefined', index = this.cssRules.length) { this.insertRule(`${selector} { ${style} }`,index); return -1; }
    removeRule(index = 0) { this.deleteRule(index); }
  }
  expose('CSSStyleSheet', CSSStyleSheet);
  function sheetOf(owner) {
    if (!owner?.isConnected) return null;
    let sheet = sheets.get(owner);
    const text = owner.textContent;
    if (!sheet || sheet.source !== text) {
      sheet = new CSSStyleSheet();
      for (const [piece,block] of split(text)) if (block || /^@(import|namespace|layer)\b/i.test(piece)) sheet.cssRules.push(new Rule(block ? piece : piece+';',sheet,null));
      revision++;
      sheet.ownerNode = owner;
      Object.defineProperty(sheet,'source',{value:text});
      sheets.set(owner,sheet);
    }
    return sheet;
  }
  const item = index => sheetOf(inline()[index]);
  shared.sheets = {raw,split,braceOf,of:sheetOf,rule:(text,sheet,parent)=>new Rule(text,sheet,parent),
    touched(rule) { const {sheet} = raw(rule); if (!watched.has(sheet)) watched.set(sheet,written(sheet)); }};
  // For the engine, which leaves what these hide out of the page's text.
  Object.defineProperty(document,'__stintScriptedStyles',{get() {
    if (watched.size) looked();
    const owned = [];
    Array.from(inline()).forEach((owner,index) => {
      const sheet = sheets.get(owner);
      if (sheet && edited.has(sheet) && sheet.source === owner.textContent) owned.push([index,written(sheet)]);
    });
    return JSON.stringify([owned,adopted.map(written)]);
  }});
  const list = new Proxy(document.styleSheets,{get(target,key) {
    if (key === 'length') return inline().length;
    if (key === 'item') return item;
    if (typeof key === 'string' && /^(0|[1-9][0-9]*)$/.test(key)) return item(Number(key)) ?? undefined;
    return Reflect.get(target,key);
  }});
  Object.defineProperty(document, 'styleSheets', {configurable:true, get:()=>list});

  // Custom elements. Only a page that defines one pays for them.
  const NativeElement = HTMLElement;
  const definitions = new Map(), constructors = new Map(), waiting = new Map();
  // Wrappers are otherwise dropped when unused, and their class with them.
  const upgraded = new Map();
  let upgrading = null, make = null;
  function Base() {
    const made = new.target;
    let element = upgrading;
    upgrading = null;
    if (!element) {
      const name = constructors.get(made);
      if (!name) throw new TypeError('Illegal constructor');
      element = make.call(document, name);
      upgraded.set(element, false);
    }
    Object.setPrototypeOf(element, made.prototype);
    return element;
  }
  Object.defineProperty(Base, 'name', {value: 'HTMLElement'});
  Object.setPrototypeOf(Base, Object.getPrototypeOf(NativeElement));
  Object.defineProperty(Base, 'prototype', {value: NativeElement.prototype, writable: false});
  Object.defineProperty(NativeElement.prototype, 'constructor', {value: Base, writable: true, configurable: true});
  expose('HTMLElement', Base);

  // An error in a page's callback is reported, and stops nothing else.
  const report = error => queueMicrotask(() => { throw error; });
  const react = (element, callback, ...args) => {
    try { element[callback]?.(...args); } catch (error) { report(error); }
  };
  function connect(element) {
    const connected = element.isConnected;
    if (upgraded.get(element) === connected) return;
    upgraded.set(element, connected);
    react(element, connected ? 'connectedCallback' : 'disconnectedCallback');
  }
  function upgrade(element) {
    const definition = definitions.get(element.localName);
    if (!definition || upgraded.has(element) || element.namespaceURI !== 'http://www.w3.org/1999/xhtml') return;
    upgraded.set(element, false);
    upgrading = element;
    try { new definition.constructor(); }
    catch (error) { report(error); return; }
    finally { upgrading = null; }
    for (const name of definition.observed)
      if (element.hasAttribute(name)) react(element, 'attributeChangedCallback', name, null, element.getAttribute(name), null);
    connect(element);
  }
  const tree = node => node.nodeType === 1 ? [node, ...node.querySelectorAll('*')]
    : node.querySelectorAll ? [...node.querySelectorAll('*')] : [];
  function added(node) {
    for (const element of tree(node)) {
      if (!upgraded.has(element)) { if (element.isConnected) upgrade(element); }
      else {
        // Moved: it leaves where it was before it arrives.
        if (upgraded.get(element) && element.isConnected) { upgraded.set(element, false); react(element, 'disconnectedCallback'); }
        connect(element);
      }
    }
  }
  const removed = node => { for (const element of tree(node)) if (upgraded.has(element)) connect(element); };
  // Some of these methods are built on others; only the outermost reports.
  let changing = false;
  // An inline script runs inside the call that inserts it. What it changes
  // is reported as it goes, and not again when that call is done.
  const told = new Set();
  let within = 0;
  const pause = () => { const was = changing; changing = false; within++; return was; };
  const resume = was => { changing = was; within--; };
  function hook() {
    // `where` names the node whose children the call changes.
    function wrap(proto, name, where, setter = false) {
      const desc = Object.getOwnPropertyDescriptor(proto, name);
      const field = setter ? 'set' : 'value';
      const original = desc?.[field];
      if (!original || !desc.configurable) return;
      desc[field] = new Proxy(original, {apply(fn, target, args) {
        if (changing) return Reflect.apply(fn, target, args);
        const parents = where(target).filter(Boolean);
        const before = parents.map(parent => new Set(parent.childNodes));
        let value;
        changing = true;
        try { value = Reflect.apply(fn, target, args); }
        finally { changing = false; }
        parents.forEach((parent, i) => {
          const after = new Set(parent.childNodes);
          for (const node of before[i]) if (!after.has(node)) removed(node);
          for (const node of after) if (!before[i].has(node)) {
            if (within) told.add(node);
            if (within || !told.has(node)) added(node);
          }
        });
        if (!within) told.clear();
        // A child moved to another place among the same children.
        if (/^(appendChild|insertBefore|append|prepend)$/.test(name))
          for (const node of args) if (node?.nodeType === 1 && before.some(set => set.has(node))) added(node);
        return value;
      }});
      Object.defineProperty(proto, name, desc);
    }
    const self = target => [target], parent = target => [target.parentNode];
    for (const key of ['appendChild','insertBefore','removeChild','replaceChild']) wrap(Node.prototype, key, self);
    wrap(Node.prototype, 'textContent', self, true);
    for (const proto of [Element.prototype, Document.prototype, DocumentFragment.prototype])
      for (const key of ['append','prepend','replaceChildren']) wrap(proto, key, self);
    for (const proto of [Element.prototype, CharacterData.prototype])
      for (const key of ['before','after','replaceWith','remove']) wrap(proto, key, parent);
    wrap(Element.prototype, 'innerHTML', self, true);
    wrap(Element.prototype, 'outerHTML', parent, true);
    for (const key of ['insertAdjacentHTML','insertAdjacentElement']) wrap(Element.prototype, key, target => [target, target.parentNode]);
    make = Document.prototype.createElement;
    Object.defineProperty(Document.prototype, 'createElement', {configurable: true, writable: true, enumerable: true, value: new Proxy(make, {apply(fn, target, args) {
      const element = Reflect.apply(fn, target, args);
      upgrade(element);
      return element;
    }})});
    // What the parser adds after a definition is upgraded once it is done.
    if (document.readyState === 'loading')
      document.addEventListener('DOMContentLoaded', () => { for (const element of tree(document)) upgrade(element); });
  }
  const validName = /^[a-z][^A-Z\s/>]*-[^A-Z\s/>]*$/;
  expose('customElements', {
    define(name, constructor) {
      name = String(name);
      if (typeof constructor !== 'function') throw new TypeError('Expected a constructor');
      if (!validName.test(name)) throw new DOMException(`"${name}" is not a valid custom element name`, 'SyntaxError');
      if (definitions.has(name) || constructors.has(constructor)) throw new DOMException(`"${name}" is already defined`, 'NotSupportedError');
      if (!make) hook();
      definitions.set(name, {constructor, observed: Array.from(constructor.observedAttributes ?? [], String)});
      constructors.set(constructor, name);
      defined(name, definitions.get(name).observed.join(' '));
      for (const element of document.querySelectorAll('*')) if (element.localName === name) upgrade(element);
      waiting.get(name)?.resolve(constructor);
      waiting.delete(name);
    },
    get(name) { return definitions.get(name)?.constructor; },
    getName(constructor) { return constructors.get(constructor) ?? null; },
    whenDefined(name) {
      if (definitions.has(name)) return Promise.resolve(definitions.get(name).constructor);
      if (!waiting.has(name)) {
        let resolve;
        waiting.set(name, {promise: new Promise(done => resolve = done), resolve});
      }
      return waiting.get(name).promise;
    },
    upgrade(root) { for (const element of tree(root)) upgrade(element); },
  });

  // Install mutation instrumentation only in documents using observers.
  const registrations = new Map();
  let installed = false;
  function notify(target, type, detail) {
    // What was noted of attributes until now came before this.
    if (type !== 'attributes') noted();
    for (const [observer, {targets, enqueue}] of registrations) {
      for (const [root, opts] of targets) {
        if (!opts[type] || (target !== root && !(opts.subtree && root.contains(target)))) continue;
        if (type === 'attributes' && opts.attributeFilter && !opts.attributeFilter.includes(detail.attributeName)) continue;
        const record = Object.assign(new MutationRecord(), {target,type,addedNodes:[],removedNodes:[],previousSibling:null,nextSibling:null,
          attributeName:null,attributeNamespace:null,...detail,oldValue:opts[type === 'attributes' ? 'attributeOldValue' : 'characterDataOldValue'] ? detail.oldValue ?? null : null});
        enqueue(record);
        break;
      }
    }
  }
  // The native side notes each attribute that changes, however it was
  // written, and has `deliver` called once the script is done.
  let attributed = false;
  function noted() {
    if (!attributed) return;
    const changes = attributes();
    for (let i = 0; i < changes.length; i += 4)
      notify(changes[i],'attributes',{attributeName:changes[i+1],attributeNamespace:changes[i+2],oldValue:changes[i+3]});
  }
  let scheduled = false;
  function deliver() {
    scheduled = true;
    noted();
    scheduled = false;
    for (const [observer, {callback}] of [...registrations]) {
      const list = observer.takeRecords();
      if (list.length) try { callback.call(observer,list,observer); } catch (error) { report(error); }
    }
  }
  function wrap(proto, name, mutation, setter = false) {
    const desc = Object.getOwnPropertyDescriptor(proto, name);
    const field = setter ? 'set' : 'value';
    const original = desc?.[field];
    if (!original || !desc.configurable) return;
    desc[field] = new Proxy(original, {apply(fn,target,args) {
      if (!registrations.size) return Reflect.apply(fn,target,args);
      const after = mutation(target,args);
      const value = Reflect.apply(fn,target,args);
      after();
      return value;
    }});
    Object.defineProperty(proto,name,desc);
  }
  function instrument() {
    const children = node => {
      if (node.nodeType === 3 || node.nodeType === 8) {
        const oldValue = node.data;
        return () => notify(node,'characterData',{oldValue});
      }
      const before = Array.from(node.childNodes);
      return () => {
        const after = Array.from(node.childNodes);
        const old = new Set(before), current = new Set(after);
        const addedNodes = after.filter(n=>!old.has(n)), removedNodes = before.filter(n=>!current.has(n));
        if (addedNodes.length || removedNodes.length) {
          const gone = before.indexOf(removedNodes[0]);
          notify(node,'childList',{addedNodes,removedNodes,
            previousSibling:addedNodes.length ? addedNodes[0].previousSibling : before[gone-1] ?? null,
            nextSibling:addedNodes.length ? addedNodes.at(-1).nextSibling : before[gone+removedNodes.length] ?? null});
        }
      };
    };
    // A node that moves leaves one parent as it joins another.
    const all = nodes => {
      const done = [...new Set(nodes)].filter(Boolean).map(children);
      return () => { for (const fn of done) fn(); };
    };
    const from = args => args.map(node => node instanceof Node ? node.parentNode : null);
    // Most often the nodes are new.
    const into = (target, args) => args.some(node => node?.parentNode) ? all([...from(args), target]) : children(target);
    const beside = (target, args) => all([...from(args), target.parentNode]);
    const around = target => all([target, target.parentNode]);
    wrap(Node.prototype,'removeChild',children);
    for (const key of ['appendChild','insertBefore','replaceChild']) wrap(Node.prototype,key,into);
    for (const proto of [Element.prototype,Document.prototype,DocumentFragment.prototype])
      for (const key of ['append','prepend','replaceChildren']) wrap(proto,key,into);
    for (const proto of [Element.prototype,CharacterData.prototype])
      for (const key of ['before','after','replaceWith','remove']) wrap(proto,key,beside);
    for (const key of ['insertAdjacentHTML','insertAdjacentElement','insertAdjacentText']) wrap(Element.prototype,key,around);
    wrap(Element.prototype,'outerHTML',around,true);
    wrap(Node.prototype,'textContent',children,true);
    wrap(CharacterData.prototype,'data',children,true);
    wrap(Node.prototype,'nodeValue',node => node.nodeType === 3 || node.nodeType === 8 ? children(node) : () => {},true);
    for (const key of ['appendData','insertData','deleteData','replaceData']) wrap(CharacterData.prototype,key,children);
    wrap(Text.prototype,'splitText',text => all([text,text.parentNode]));
    wrap(HTMLElement.prototype,'innerText',children,true);
    wrap(Node.prototype,'normalize',node => all([node,...node.querySelectorAll?.('*') ?? []]));
    wrap(Element.prototype,'innerHTML',children,true);
    installed = true;
  }
  class MutationRecord {}
  expose('MutationRecord',MutationRecord);
  class MutationObserver {
    #records = [];
    #callback;
    constructor(callback) {
      if (typeof callback !== 'function') throw new TypeError('Expected a callback');
      this.#callback = callback;
    }
    observe(target, options = {}) {
      if (!(target instanceof Node)) throw new TypeError('Expected Node');
      const opts = {...options};
      opts.attributes ??= 'attributeOldValue' in opts || 'attributeFilter' in opts;
      opts.characterData ??= 'characterDataOldValue' in opts;
      if (!opts.childList && !opts.attributes && !opts.characterData) throw new TypeError('Missing observation type');
      if (!installed) instrument();
      noted();
      if (opts.attributes && !attributed) { attributed = true; attributes(true); }
      if (!registrations.has(this)) registrations.set(this,{targets:new Map(),callback:this.#callback,enqueue:record=>{
        this.#records.push(record);
        if (scheduled) return;
        scheduled = true;
        queueMicrotask(deliver);
      }});
      registrations.get(this).targets.set(target,opts);
    }
    disconnect() {
      noted();
      registrations.delete(this);
      this.#records = [];
      if (attributed && !registrations.size) { attributed = false; attributes(false); }
    }
    takeRecords() { noted(); const records=this.#records; this.#records=[]; return records; }
  }
  expose('MutationObserver',MutationObserver);
  expose('NodeFilter',Object.freeze({FILTER_ACCEPT:1,FILTER_REJECT:2,FILTER_SKIP:3,SHOW_ALL:0xffffffff,SHOW_ELEMENT:1,SHOW_ATTRIBUTE:2,SHOW_TEXT:4,
    SHOW_CDATA_SECTION:8,SHOW_ENTITY_REFERENCE:16,SHOW_ENTITY:32,SHOW_PROCESSING_INSTRUCTION:64,SHOW_COMMENT:128,SHOW_DOCUMENT:256,
    SHOW_DOCUMENT_TYPE:512,SHOW_DOCUMENT_FRAGMENT:1024,SHOW_NOTATION:2048}));
  const heard = (element, name, namespace, old, now) => { if (upgraded.has(element)) react(element, 'attributeChangedCallback', name, old, now, namespace); };
  return Object.assign(shared, {pause, resume, deliver, react: heard});
})
