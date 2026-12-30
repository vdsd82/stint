// Non-rendering observers. Geometry uses the same rectangles as the rest
// of the engine, so it cannot infer visibility from a CSS layout.
(defined => {
  const expose = (name, value) => Object.defineProperty(globalThis, name,
    {value, writable:true, configurable:true});
  class IntersectionObserver {
    #targets = new Set();
    #pending = new Set();
    #callback;
    #frame;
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
      this.#frame ??= requestAnimationFrame(() => {
        this.#frame = undefined;
        const entries = this.takeRecords();
        if (entries.length) this.#callback(entries,this);
      });
    }
    unobserve(target) { this.#targets.delete(target); this.#pending.delete(target); }
    disconnect() { this.#targets.clear(); this.#pending.clear(); }
    takeRecords() {
      const rootBounds = this.root?.getBoundingClientRect() ?? new DOMRect(0,0,innerWidth,innerHeight);
      const result = [];
      for (const target of this.#pending) {
        const rect = target.getBoundingClientRect();
        const x = Math.max(rootBounds.left,rect.left), y = Math.max(rootBounds.top,rect.top);
        const w = Math.min(rootBounds.right,rect.right)-x, h = Math.min(rootBounds.bottom,rect.bottom)-y;
        const isIntersecting = target.isConnected && (!this.root || this.root.contains(target)) && w >= 0 && h >= 0;
        result.push({target,time:performance.now(),rootBounds,boundingClientRect:rect,isIntersecting,
          intersectionRect:isIntersecting ? new DOMRect(x,y,w,h) : new DOMRect(),
          intersectionRatio:!isIntersecting ? 0 : rect.width*rect.height ? w*h/(rect.width*rect.height) : 1});
      }
      this.#pending.clear();
      return result;
    }
  }
  expose('IntersectionObserver', IntersectionObserver);

  // Keep a live list of inline sheets. CSSOM edits are separate from
  // the style node's text and do not imply layout or a full cascade.
  const sheets = new WeakMap();
  const inline = () => document.getElementsByTagName('style');
  let revision = 0;
  // The sheets of `style` elements whose rules are no longer their text.
  // Held here, as nothing else may keep the element's wrapper.
  const edited = new Set();
  const written = sheet => sheet.cssRules.map(rule => rule.cssText).join('\n');
  Object.defineProperty(document,'adoptedStyleSheets',{value:[],configurable:true,writable:true});
  Object.defineProperty(document,'__stintCSSVersion',{get:()=>revision});
  class CSSStyleSheet {
    replaceSync(text) {
      if(this.ownerNode) throw new DOMException('Not a constructed sheet','NotAllowedError');
      this.cssRules.length=0;
      for(const match of String(text).replace(/\/\*[\s\S]*?\*\//g,'').replace(/@import[^;]*;/gi,'').matchAll(/[^{}]+\{(?:[^{}]|\{[^{}]*\})*\}/g))
        this.cssRules.push({cssText:match[0].trim()});
      revision++;
    }
    async replace(text) { this.replaceSync(text); return this; }
    constructor() { this.cssRules = []; }
    insertRule(rule, index = 0) {
      if (index < 0 || index > this.cssRules.length) throw new DOMException('Index out of range','IndexSizeError');
      revision++;
      edited.add(this);
      this.cssRules.splice(index,0,{cssText:String(rule)});
      return index;
    }
    deleteRule(index) {
      if (index < 0 || index >= this.cssRules.length) throw new DOMException('Index out of range','IndexSizeError');
      revision++;
      edited.add(this);
      this.cssRules.splice(index,1);
    }
  }
  expose('CSSStyleSheet', CSSStyleSheet);
  function item(index) {
    const owner = inline()[index];
    if (!owner) return null;
    let sheet = sheets.get(owner);
    const text = owner.textContent;
    if (!sheet || sheet.source !== text) {
      sheet = new CSSStyleSheet();
      sheet.replaceSync(text);
      sheet.ownerNode = owner;
      sheet.source = text;
      sheets.set(owner,sheet);
    }
    return sheet;
  }
  // For the engine, which leaves what these hide out of the page's text.
  Object.defineProperty(document,'__stintScriptedStyles',{get() {
    const owned = [];
    const adopted = Array.from(document.adoptedStyleSheets);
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
          for (const node of after) if (!before[i].has(node)) added(node);
        });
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
    for (const key of ['setAttribute','removeAttribute','toggleAttribute']) {
      const original = Element.prototype[key];
      Object.defineProperty(Element.prototype, key, {configurable: true, writable: true, enumerable: true, value: new Proxy(original, {apply(fn, target, args) {
        const definition = upgraded.has(target) && definitions.get(target.localName);
        const name = String(args[0]).toLowerCase();
        if (!definition || !definition.observed.includes(name)) return Reflect.apply(fn, target, args);
        const old = target.getAttribute(name);
        const value = Reflect.apply(fn, target, args);
        const now = target.getAttribute(name);
        if (old !== null || now !== null) react(target, 'attributeChangedCallback', name, old, now, null);
        return value;
      }})});
    }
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
      defined(name);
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
    for (const [observer, {targets, enqueue}] of registrations) {
      for (const [root, opts] of targets) {
        if (!opts[type] || (target !== root && !(opts.subtree && root.contains(target)))) continue;
        if (type === 'attributes' && opts.attributeFilter && !opts.attributeFilter.includes(detail.attributeName)) continue;
        const record = {target,type,addedNodes:[],removedNodes:[],previousSibling:null,nextSibling:null,
          attributeName:null,attributeNamespace:null,...detail,oldValue:opts[type === 'attributes' ? 'attributeOldValue' : 'characterDataOldValue'] ? detail.oldValue ?? null : null};
        enqueue(record);
        break;
      }
    }
  }
  function instrument() {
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
    const attr = (el, [name]) => {
      const attributeName = String(name).toLowerCase(), oldValue = el.getAttribute(attributeName);
      return () => {
        if (oldValue !== null || el.hasAttribute(attributeName))
          notify(el,'attributes',{attributeName,oldValue});
      };
    };
    for (const key of ['setAttribute','removeAttribute','toggleAttribute']) wrap(Element.prototype,key,attr);
    // Reflected native setters bypass the JS setAttribute method.
    for (const [key, name] of [['id','id'],['className','class'],['slot','slot']])
      wrap(Element.prototype, key, el => attr(el, [name]), true);
    for (const key of ['title','lang','dir','hidden','href','src','name'])
      wrap(HTMLElement.prototype, key, el => attr(el, [key]), true);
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
        if (addedNodes.length || removedNodes.length) notify(node,'childList',{addedNodes,removedNodes});
      };
    };
    for (const key of ['appendChild','insertBefore','removeChild','replaceChild']) wrap(Node.prototype,key,children);
    for (const key of ['append','prepend','replaceChildren']) wrap(Element.prototype,key,children);
    wrap(Node.prototype,'textContent',children,true);
    wrap(CharacterData.prototype,'data',children,true);
    wrap(Element.prototype,'innerHTML',children,true);
    installed = true;
  }
  class MutationObserver {
    #records = [];
    #scheduled = false;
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
      if (!registrations.has(this)) registrations.set(this,{targets:new Map(),enqueue:record=>{
        this.#records.push(record);
        if (this.#scheduled) return;
        this.#scheduled = true;
        queueMicrotask(() => {
          this.#scheduled = false;
          const list = this.takeRecords();
          if (list.length) this.#callback(list,this);
        });
      }});
      registrations.get(this).targets.set(target,opts);
    }
    disconnect() { registrations.delete(this); this.#records = []; }
    takeRecords() { const records=this.#records; this.#records=[]; return records; }
  }
  expose('MutationObserver',MutationObserver);
  expose('NodeFilter',Object.freeze({SHOW_ALL:0xffffffff,SHOW_ELEMENT:1,SHOW_TEXT:4,SHOW_COMMENT:128,
    FILTER_ACCEPT:1,FILTER_REJECT:2,FILTER_SKIP:3}));
  Object.defineProperty(document,'createTreeWalker',{configurable:true,writable:true,value:
    function createTreeWalker(root, whatToShow=0xffffffff, filter=null) {
      if (!(root instanceof Node)) throw new TypeError('Expected Node');
      return {root,whatToShow,filter,currentNode:root,nextNode() {
        let node=this.currentNode, descend=true;
        while (node) {
          if (descend && node.firstChild) node=node.firstChild;
          else {
            while (node && node!==root && !node.nextSibling) node=node.parentNode;
            if (!node || node===root) return null;
            node=node.nextSibling;
          }
          const decision = !(whatToShow & (1 << (node.nodeType-1))) ? 3 : !filter ? 1 :
            typeof filter === 'function' ? filter(node) : filter.acceptNode(node);
          if (decision===1) return this.currentNode=node;
          descend=decision!==2;
        }
        return null;
      }};
    }});
})
