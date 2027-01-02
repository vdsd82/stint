// Window-only DOM conveniences. The native parser imports an inert, detached
// tree. The history bridge checks each write against the actual realm URL.
((parseHTML, writeURL, shared, leave) => {
  'use strict';
  shared.leave = leave;
  // A page may put its own in place of this.
  const {URL} = globalThis;
  const define = (object, key, value) => Object.defineProperty(object, key,
    {value, writable:true, configurable:true});
  const parts = ['protocol','host','hostname','port','pathname','search','hash','origin'];
  for (const key of [...parts, 'username', 'password']) {
    Object.defineProperty(HTMLElement.prototype, key, {
      configurable:true, enumerable:true,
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
    const by = Math.trunc(Number(delta)) || 0, next = position + by;
    if (!by) return location.reload();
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
    if (!newURL) throw new DOMException('Invalid URL', 'SyntaxError');
    if (!newURL.includes('#') || !same(newURL)) return leave(newURL);
    if (newURL===oldURL) return;
    change(push,null,newURL);
    announce(oldURL,newURL);
  }
  const announce = (oldURL,newURL) => setTimeout(()=>{
    const event=new Event('popstate');
    define(event,'state',history.state);
    dispatchEvent(event);
    dispatchEvent(new HashChangeEvent('hashchange',{oldURL,newURL}));
  });
  const {location} = globalThis;
  for (const key of ['href',...parts]) {
    if (key==='origin') continue;
    let value=location[key];
    Object.defineProperty(location,key,{enumerable:true,configurable:true,get:()=>value,set(to){
      to=String(to);
      if (writing) value=to;
      else if (key==='href') moveTo(to,true);
      else if (key==='hash') moveTo('#'+to.replace(/^#/,''),true);
      else {
        const url=new URL(document.URL);
        url[key]=to;
        moveTo(url.href,true);
      }
    }});
  }
  location.assign = url => { moveTo(String(url),true); };
  location.replace = url => { moveTo(String(url),false); };
  location.reload = () => { leave(document.URL); };
  // Writing `location` itself is writing its address.
  Object.defineProperty(globalThis,'location',
    {get:()=>location,set(to){ location.href=to; },enumerable:true,configurable:false});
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

  define(globalThis,'getSelection',function getSelection(){return document.getSelection();});

  define(Element.prototype,'webkitMatchesSelector',function webkitMatchesSelector(selectors) {
    return this.matches(selectors);
  });
  // It reads declarative shadow roots when asked, and never makes them.
  define(Element.prototype,'getHTML',function getHTML(options){return options ? shared.makers.extras('getHTML').call(this,options) : this.innerHTML});
  define(Element.prototype,'setHTMLUnsafe',function setHTMLUnsafe(html){this.innerHTML=html});
  Object.defineProperty(HTMLElement.prototype,'isContentEditable',{configurable:true,enumerable:true,get() {
    for (let element=this; element; element=element.parentElement) {
      const value=element.getAttribute('contenteditable')?.toLowerCase();
      if (value==='' || value==='true' || value==='plaintext-only') return true;
      if (value==='false') return false;
    }
    return false;
  }});
})
