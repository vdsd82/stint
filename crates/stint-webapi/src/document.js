// Window-only DOM conveniences. The native parser imports an inert, detached
// tree. The history bridge checks each write against the actual realm URL.
((parseHTML, writeURL) => {
  'use strict';
  // A page may put its own in place of this.
  const {URL} = globalThis;
  const define = (object, key, value) => Object.defineProperty(object, key,
    {value, writable:true, configurable:true});
  const parts = ['protocol','host','hostname','port','pathname','search','hash','origin'];
  for (const key of [...parts, 'username', 'password']) {
    Object.defineProperty(HTMLElement.prototype, key, {
      configurable:true,
      get() {
        if (this.localName !== 'a' && this.localName !== 'area') return undefined;
        if (!this.hasAttribute('href')) return '';
        return URL.parse(this.href)?.[key] ?? '';
      },
      set(value) {
        if (this.localName !== 'a' && this.localName !== 'area') {
          define(this,key,value);
          return;
        }
        if (key === 'origin' || !this.hasAttribute('href')) return;
        const url = URL.parse(this.href);
        if (url) { url[key] = value; this.href = url.href; }
      },
    });
  }

  const entries = [{href:document.URL, state:null}];
  let position = 0, writing = false;
  function apply(href) {
    const resolved = writeURL(href);
    if (!resolved) throw new DOMException('Invalid history URL', 'SecurityError');
    const url = new URL(resolved);
    writing = true;
    for (const key of ['href', ...parts]) location[key] = url[key];
    writing = false;
    return resolved;
  }
  function change(push, state, url) {
    const copy = structuredClone(state);
    const href = url == null || url === '' ? document.URL : apply(String(url));
    if (push) entries.length = ++position;
    entries[position] = {href, state:copy};
  }
  Object.defineProperties(history, {
    length:{get:()=>entries.length, configurable:true},
    state:{get:()=>entries[position].state, configurable:true},
  });
  history.pushState = (state, unused, url) => change(true,state,url);
  history.replaceState = (state, unused, url) => change(false,state,url);
  history.go = delta => {
    const next = position + Math.trunc(Number(delta));
    if (next === position || !entries[next]) return;
    const oldURL = document.URL;
    apply(entries[next].href);
    position = next;
    const event = new Event('popstate');
    define(event,'state',history.state);
    dispatchEvent(event);
    if (oldURL!==document.URL && same(oldURL)) dispatchEvent(new HashChangeEvent('hashchange',{oldURL,newURL:document.URL}));
  };
  // A script that writes a new fragment stays on the page. Both events are
  // tasks of their own, as a browser makes them.
  const same = url => url.split('#')[0]===document.URL.split('#')[0];
  function moveTo(url, push) {
    const oldURL=document.URL, newURL=URL.parse(url,document.baseURI||oldURL)?.href;
    if (!newURL || !newURL.includes('#') || !same(newURL)) return false;
    if (newURL===oldURL) return true;
    change(push,null,newURL);
    announce(oldURL,newURL);
    return true;
  }
  const announce = (oldURL,newURL) => setTimeout(()=>{
    const event=new Event('popstate');
    define(event,'state',history.state);
    dispatchEvent(event);
    dispatchEvent(new HashChangeEvent('hashchange',{oldURL,newURL}));
  });
  for (const key of ['href','hash']) {
    let value=location[key];
    Object.defineProperty(location,key,{enumerable:true,configurable:true,get:()=>value,set(to){
      to=String(to);
      if (writing) value=to;
      else if (!moveTo(key==='href' ? to : '#'+to.replace(/^#/,''),true) && key==='href') value=to;
    }});
  }
  location.assign = url => { moveTo(String(url),true); };
  location.replace = url => { moveTo(String(url),false); };
  history.back = () => history.go(-1);
  history.forward = () => history.go(1);

  // CSSOM serialization of an identifier, including initial digits,
  // controls, lone hyphens, and non-ASCII code points.
  define(globalThis,'CSS',{escape(value) {
    if (!arguments.length) throw new TypeError('Expected an identifier');
    const input = String(value);
    let out = '';
    for (let i=0;i<input.length;i++) {
      const ch=input[i], code=input.charCodeAt(i);
      if (code===0) out+='\uFFFD';
      else if (code<32 || code===127 || (code>=48 && code<=57 && (!i || (i===1 && input[0]==='-'))))
        out+='\\'+code.toString(16)+' ';
      else if (input!=='-' && (code>=128 || /[a-zA-Z0-9_-]/.test(ch))) out+=ch;
      else out+='\\'+ch;
    }
    return out;
  }});

  function detach(source) {
    const detached = parseHTML(source);
    const root = detached.firstElementChild;
    Object.defineProperties(detached,{
      documentElement:{get:()=>detached.firstElementChild},
      head:{get:()=>root.querySelector('head')},
      body:{get:()=>root.querySelector('body')},
      title:{get:()=>root.querySelector('title')?.textContent ?? ''},
      contentType:{value:'text/html'}, defaultView:{value:null}, location:{value:null},
      URL:{value:document.URL}, nodeType:{value:9}, nodeName:{value:'#document'},
    });
    for (const key of ['createElement','createTextNode','createComment','createDocumentFragment','createRange'])
      define(detached,key,document[key].bind(document));
    return detached;
  }

  class DOMParser {
    parseFromString(source,type) {
      if (type !== 'text/html') throw new TypeError('Only text/html is supported');
      return detach(String(source));
    }
  }
  define(globalThis,'DOMParser',DOMParser);

  define(document.implementation,'createHTMLDocument',function createHTMLDocument(title = undefined) {
    const made = detach('<!DOCTYPE html><html><head></head><body></body></html>');
    if (title !== undefined) {
      const element = document.createElement('title');
      element.textContent = String(title);
      made.head.appendChild(element);
    }
    return made;
  });

  // Text ranges operate on UTF-16 character data and element child offsets.
  const character = n => n.nodeType === 3 || n.nodeType === 8;
  const length = n => character(n) ? n.data.length : n.childNodes.length;
  function ancestors(node) {
    const list=[];
    for (let p=node;p;p=p.parentNode) list.push(p);
    return list.reverse();
  }
  function index(node) {
    if (!node.parentNode) throw new DOMException('No parent','InvalidNodeTypeError');
    return Array.from(node.parentNode.childNodes).indexOf(node);
  }
  function check(node,offset) {
    if (!(node instanceof Node)) throw new TypeError('Expected Node');
    if (!Number.isInteger(offset) || offset<0 || offset>length(node))
      throw new DOMException('Offset out of bounds','IndexSizeError');
  }
  function compare(a,i,b,j) {
    if (a===b) return i-j;
    const left=ancestors(a), right=ancestors(b);
    if (left[0]!==right[0]) return NaN;
    let k=0;
    while (left[k]===right[k]) k++;
    if (k===left.length) return i<=index(right[k]) ? -1 : 1;
    if (k===right.length) return j<=index(left[k]) ? 1 : -1;
    return index(left[k])-index(right[k]);
  }
  class Range {
    #start=document; #end=document; #from=0; #to=0;
    get startContainer(){return this.#start}
    get endContainer(){return this.#end}
    get startOffset(){return this.#from}
    get endOffset(){return this.#to}
    get collapsed(){return this.#start===this.#end && this.#from===this.#to}
    get commonAncestorContainer(){
      const parents=new Set(ancestors(this.#start));
      for(let n=this.#end;n;n=n.parentNode) if(parents.has(n)) return n;
      return null;
    }
    setStart(n,i){
      check(n,i);
      this.#start=n; this.#from=i;
      if (!(compare(n,i,this.#end,this.#to)<=0)) this.collapse(true);
    }
    setEnd(n,i){
      check(n,i);
      this.#end=n; this.#to=i;
      if (!(compare(this.#start,this.#from,n,i)<=0)) this.collapse(false);
    }
    setStartBefore(n){this.setStart(n.parentNode,index(n))}
    setStartAfter(n){this.setStart(n.parentNode,index(n)+1)}
    setEndBefore(n){this.setEnd(n.parentNode,index(n))}
    setEndAfter(n){this.setEnd(n.parentNode,index(n)+1)}
    selectNode(n){this.setStartBefore(n);this.setEndAfter(n)}
    selectNodeContents(n){this.setStart(n,0);this.setEnd(n,length(n))}
    collapse(start=false){
      if(start){this.#end=this.#start;this.#to=this.#from}
      else{this.#start=this.#end;this.#from=this.#to}
    }
    cloneRange(){
      const copy=new Range();
      copy.setStart(this.#start,this.#from);copy.setEnd(this.#end,this.#to);
      return copy;
    }
    createContextualFragment(html){
      const t=document.createElement('template');
      t.innerHTML=html;
      // Markup's scripts are dead, but not those of a fragment made here.
      for (const old of t.content.querySelectorAll('script')) {
        const live=document.createElement('script');
        for (const {name,value} of old.attributes) live.setAttribute(name,value);
        live.textContent=old.textContent;
        old.replaceWith(live);
      }
      return t.content;
    }
    // What of the tree is in the range: whole nodes, and parts of those at
    // its ends. It is read before anything moves.
    #plan(node){
      const from=node===this.#start?this.#from:0;
      if (character(node)) return {node,from,to:node===this.#end?this.#to:length(node)};
      const kids=[];
      Array.from(node.childNodes).forEach((kid,i)=>{
        if (!(compare(node,i,this.#end,this.#to)<0 && compare(node,i+1,this.#start,this.#from)>0)) return;
        const whole=compare(node,i,this.#start,this.#from)>=0 && compare(node,i+1,this.#end,this.#to)<=0;
        kids.push(whole?{node:kid,whole}:this.#plan(kid));
      });
      return {node,kids};
    }
    #take(copy,move){
      const made=document.createDocumentFragment();
      const root=this.commonAncestorContainer;
      if (this.collapsed || !root) return made;
      const plan=this.#plan(root);
      let at=[this.#start,this.#from];
      if (move && !this.#start.contains(this.#end)) {
        let n=this.#start;
        while (!n.parentNode.contains(this.#end)) n=n.parentNode;
        at=[n.parentNode,index(n)+1];
      }
      const part=p=>{
        if (p.whole) {
          if (move) p.node.remove();
          return !copy ? null : move ? p.node : p.node.cloneNode(true);
        }
        if (p.kids) {
          const shell=copy ? p.node.cloneNode(false) : null;
          for (const kid of p.kids) { const n=part(kid); if (n) shell.appendChild(n); }
          return shell;
        }
        const text=p.node.data;
        let piece=null;
        if (copy) { piece=p.node.cloneNode(false); piece.data=text.slice(p.from,p.to); }
        if (move) p.node.data=text.slice(0,p.from)+text.slice(p.to);
        return piece;
      };
      for (const p of plan.kids ?? [plan]) { const n=part(p); if (n) made.appendChild(n); }
      if (move) { [this.#start,this.#from]=at; this.collapse(true); }
      return made;
    }
    cloneContents(){return this.#take(true,false)}
    extractContents(){return this.#take(true,true)}
    deleteContents(){this.#take(false,true)}
    insertNode(node){
      let parent=this.#start, before;
      const collapsed=this.collapsed;
      if (character(parent)) { before=parent.splitText(this.#from); parent=before.parentNode; }
      else before=parent.childNodes[this.#from] ?? null;
      const last=node.nodeType===11 ? node.lastChild : node;
      parent.insertBefore(node,before);
      if (collapsed && last) { this.#end=parent; this.#to=index(last)+1; }
    }
    surroundContents(parent){
      const inside=this.extractContents();
      parent.replaceChildren();
      this.insertNode(parent);
      parent.append(inside);
      this.selectNode(parent);
    }
    comparePoint(n,i){
      check(n,i);
      return compare(n,i,this.#start,this.#from)<0 ? -1 : compare(n,i,this.#end,this.#to)>0 ? 1 : 0;
    }
    isPointInRange(n,i){return ancestors(n)[0]===ancestors(this.#start)[0] && this.comparePoint(n,i)===0}
    intersectsNode(n){
      if (!n.parentNode) return ancestors(this.#start)[0]===n;
      const i=index(n);
      return compare(n.parentNode,i,this.#end,this.#to)<0 && compare(n.parentNode,i+1,this.#start,this.#from)>0;
    }
    compareBoundaryPoints(how,other){
      const [mine,theirs]=[[this.#start,this.#from,other.startContainer,other.startOffset],[this.#end,this.#to,other.startContainer,other.startOffset],
        [this.#end,this.#to,other.endContainer,other.endOffset],[this.#start,this.#from,other.endContainer,other.endOffset]].map(p=>[p.slice(0,2),p.slice(2)])[how];
      return Math.sign(compare(...mine,...theirs));
    }
    detach(){}
    toString(){
      if (this.collapsed || !this.commonAncestorContainer) return '';
      const text=[], stack=[this.commonAncestorContainer];
      while(stack.length){
        const n=stack.pop();
        if (n.nodeType===3) {
          text.push(n.data.slice(n===this.#start?this.#from:0,n===this.#end?this.#to:undefined));
          continue;
        }
        const children=n.childNodes;
        const first=n===this.#start?this.#from:0;
        for(let i=(n===this.#end?this.#to:children.length)-1;i>=first;i--){
          if (compare(n,i,this.#end,this.#to)<0 && compare(n,i+1,this.#start,this.#from)>0)
            stack.push(children[i]);
        }
      }
      return text.join('');
    }
  }
  define(globalThis,'Range',Range);
  define(Document.prototype,'createRange',()=>new Range());

  // One selection for the document, holding at most one range.
  let selected = null;
  const selection = {
    get rangeCount(){return selected ? 1 : 0},
    get isCollapsed(){return selected?.collapsed ?? true},
    get type(){return !selected ? 'None' : selected.collapsed ? 'Caret' : 'Range'},
    get anchorNode(){return selected?.startContainer ?? null},
    get anchorOffset(){return selected?.startOffset ?? 0},
    get focusNode(){return selected?.endContainer ?? null},
    get focusOffset(){return selected?.endOffset ?? 0},
    getRangeAt(i){
      if (i !== 0 || !selected) throw new DOMException('No such range','IndexSizeError');
      return selected;
    },
    addRange(range){selected ??= range},
    removeRange(range){
      if (range !== selected) throw new DOMException('Not selected','NotFoundError');
      selected=null;
    },
    removeAllRanges(){selected=null},
    empty(){selected=null},
    collapse(node,offset=0){
      if (node === null) { selected=null; return; }
      const range=new Range();
      range.setStart(node,offset);
      range.collapse(true);
      selected=range;
    },
    setPosition(node,offset=0){this.collapse(node,offset)},
    collapseToStart(){this.getRangeAt(0).collapse(true)},
    collapseToEnd(){this.getRangeAt(0).collapse(false)},
    selectAllChildren(node){
      const range=new Range();
      range.selectNodeContents(node);
      selected=range;
    },
    toString(){return selected?.toString() ?? ''},
  };
  define(globalThis,'getSelection',function getSelection(){return selection});
  define(document,'getSelection',function getSelection(){return selection});

  // Walks `root` and what is below it in document order, in both directions.
  define(document,'createNodeIterator',function createNodeIterator(root, whatToShow=0xffffffff, filter=null) {
    if (!(root instanceof Node)) throw new TypeError('Expected Node');
    let reference=root, before=true;
    const following = node => {
      if (node.firstChild) return node.firstChild;
      for (; node && node!==root; node=node.parentNode) if (node.nextSibling) return node.nextSibling;
      return null;
    };
    const preceding = node => {
      if (node===root) return null;
      let previous=node.previousSibling;
      if (!previous) return node.parentNode;
      while (previous.lastChild) previous=previous.lastChild;
      return previous;
    };
    const accepts = node => (whatToShow & (1 << (node.nodeType-1))) &&
      (!filter || (typeof filter === 'function' ? filter(node) : filter.acceptNode(node)) === 1);
    function traverse(forward) {
      let node=reference, side=before;
      for (;;) {
        if (side===forward) side=!forward;
        else node=forward ? following(node) : preceding(node);
        if (!node) return null;
        if (accepts(node)) { reference=node; before=side; return node; }
      }
    }
    return {root, whatToShow, filter,
      get referenceNode(){return reference},
      get pointerBeforeReferenceNode(){return before},
      nextNode:()=>traverse(true), previousNode:()=>traverse(false), detach(){}};
  });

  define(Element.prototype,'webkitMatchesSelector',function webkitMatchesSelector(selectors) {
    return this.matches(selectors);
  });
  // Neither reads nor makes declarative shadow roots.
  define(Element.prototype,'getHTML',function getHTML(){return this.innerHTML});
  define(Element.prototype,'setHTMLUnsafe',function setHTMLUnsafe(html){this.innerHTML=html});
  Object.defineProperty(HTMLElement.prototype,'isContentEditable',{configurable:true,get() {
    for (let element=this; element; element=element.parentElement) {
      const value=element.getAttribute('contenteditable')?.toLowerCase();
      if (value==='' || value==='true' || value==='plaintext-only') return true;
      if (value==='false') return false;
    }
    return false;
  }});
})
