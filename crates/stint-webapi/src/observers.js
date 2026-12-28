// Non-rendering observers. Geometry uses the same rectangles as the rest
// of the engine, so it cannot infer visibility from a CSS layout.
(() => {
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
  class CSSStyleSheet {
    constructor() { this.cssRules = []; }
    insertRule(rule, index = 0) {
      if (index < 0 || index > this.cssRules.length) throw new DOMException('Index out of range','IndexSizeError');
      this.cssRules.splice(index,0,{cssText:String(rule)});
      return index;
    }
    deleteRule(index) {
      if (index < 0 || index >= this.cssRules.length) throw new DOMException('Index out of range','IndexSizeError');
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
      sheet.ownerNode = owner;
      sheet.source = text;
      for (const rule of text.match(/[^{}]+\{[^{}]*\}/g) ?? []) sheet.insertRule(rule.trim(),sheet.cssRules.length);
      sheets.set(owner,sheet);
    }
    return sheet;
  }
  const list = new Proxy(document.styleSheets,{get(target,key) {
    if (key === 'length') return inline().length;
    if (key === 'item') return item;
    if (typeof key === 'string' && /^(0|[1-9][0-9]*)$/.test(key)) return item(Number(key)) ?? undefined;
    return Reflect.get(target,key);
  }});
  Object.defineProperty(document, 'styleSheets', {configurable:true, get:()=>list});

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
})();
