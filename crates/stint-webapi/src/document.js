// Window-only DOM conveniences. The native parser imports an inert, detached
// tree. The history bridge checks each write against the actual realm URL.
((parseHTML, writeURL) => {
  'use strict';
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
  let position = 0;
  function apply(href) {
    const resolved = writeURL(href);
    if (!resolved) throw new DOMException('Invalid history URL', 'SecurityError');
    const url = new URL(resolved);
    for (const key of ['href', ...parts]) location[key] = url[key];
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
    apply(entries[next].href);
    position = next;
    const event = new Event('popstate');
    define(event,'state',history.state);
    dispatchEvent(event);
  };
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

  class DOMParser {
    parseFromString(source,type) {
      if (type !== 'text/html') throw new TypeError('Only text/html is supported');
      const detached = parseHTML(String(source));
      const root = detached.firstElementChild;
      Object.defineProperties(detached,{
        documentElement:{get:()=>detached.firstElementChild},
        head:{get:()=>root.querySelector('head')},
        body:{get:()=>root.querySelector('body')},
        title:{get:()=>root.querySelector('title')?.textContent ?? ''},
        contentType:{value:type}, defaultView:{value:null}, location:{value:null},
        URL:{value:document.URL}, nodeType:{value:9}, nodeName:{value:'#document'},
      });
      for (const key of ['createElement','createTextNode','createComment','createDocumentFragment','createRange'])
        define(detached,key,document[key].bind(document));
      return detached;
    }
  }
  define(globalThis,'DOMParser',DOMParser);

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
      return t.content;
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
})
