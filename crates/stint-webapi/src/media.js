// Load media and font interfaces only when a document asks for them.
(() => {
  'use strict';
  function mediaTest(query) {
    const features={orientation:innerWidth>innerHeight?'landscape':'portrait','prefers-color-scheme':'light',
      'prefers-reduced-motion':'no-preference',hover:'hover',pointer:'fine','display-mode':'browser',
      ...globalThis.__stintMedia};
    return query.toLowerCase().split(',').some(part=>{
      part=part.trim();
      const matches=part.replace(/^(not|only)\s+/,'').split(/\s+and\s+/).every(term=>{
        if(term==='all' || term===(features.media||'screen')) return true;
        const m=/^\(\s*(?:(min|max)-)?([\w-]+)\s*:\s*([\w.-]+)\s*\)$/.exec(term);
        if(!m) return false;
        const [,bound,key,value]=m;
        if(Object.hasOwn(features,key)) return features[key]===value;
        const actual={width:innerWidth,height:innerHeight,resolution:globalThis.devicePixelRatio||1}[key];
        if(typeof actual!=='number' || !/^[\d.]+(px|em|rem|dppx|dpi)?$/.test(value)) return false;
        const n=parseFloat(value)*(value.endsWith('em')?16:value.endsWith('dpi')?1/96:1);
        return bound==='min'?actual>=n:bound==='max'?actual<=n:actual===n;
      });
      return /^not\s/.test(part)?!matches:matches;
    });
  }
  // The lists a script listens to, and what each last said. The window has
  // one listener for all of them, and none while there are none: pages ask
  // `matchMedia` thousands of times and keep few of the answers.
  const watched=new Map();
  const changed=()=>{
    for(const [list,before] of [...watched]) {
      const {matches,media}=list;
      if(matches===before || !watched.has(list)) continue;
      watched.set(list,matches);
      list.dispatchEvent(Object.assign(new Event('change'),{matches,media}));
    }
  };
  class MediaQueryList extends EventTarget {
    #told=new Set();
    constructor(query) {
      super();
      this.media=String(query);
    }
    get matches(){ return mediaTest(this.media); }
    addEventListener(type,fn,options){
      super.addEventListener(type,fn,options);
      if(String(type)!=='change' || !fn) return;
      this.#told.add(fn);
      if(!watched.size) for(const kind of ['resize','__stintmedia']) globalThis.addEventListener(kind,changed);
      if(!watched.has(this)) watched.set(this,this.matches);
    }
    removeEventListener(type,fn,options){
      super.removeEventListener(type,fn,options);
      if(String(type)!=='change' || !this.#told.delete(fn) || this.#told.size) return;
      watched.delete(this);
      if(!watched.size) for(const kind of ['resize','__stintmedia']) globalThis.removeEventListener(kind,changed);
    }
    addListener(fn){this.addEventListener('change',fn);}
    removeListener(fn){this.removeEventListener('change',fn);}
  }
  class FontFace {
    status='unloaded';
    #loaded=Promise.withResolvers();
    constructor(family,source,{weight='normal',style='normal'}={}) {
      Object.assign(this,{family,source,weight,style});
      this.#loaded.promise.catch(()=>{});
    }
    get loaded(){ return this.#loaded.promise; }
    load(){
      if(this.status==='unloaded') {
        if(typeof this.source==='string' && !this.source.startsWith('local(')) {
          this.status='error';
          this.#loaded.reject(new DOMException('Remote fonts unavailable','NetworkError'));
        } else { this.status='loaded'; this.#loaded.resolve(this); }
      }
      return this.loaded;
    }
  }
  class FontFaceSet extends EventTarget {
    #faces=new Set();
    ready=Promise.resolve(this);
    get status(){return 'loaded';}
    get size(){return this.#faces.size;}
    add(face){if(!(face instanceof FontFace)) throw new TypeError('Expected a FontFace'); this.#faces.add(face); return this;}
    has(face){return this.#faces.has(face);}
    delete(face){return this.#faces.delete(face);}
    clear(){this.#faces.clear();}
    entries(){return this.#faces.entries();}
    values(){return this.#faces.values();}
    keys(){return this.values();}
    [Symbol.iterator](){return this.values();}
    forEach(fn,receiver){for(const face of this) fn.call(receiver,face,face,this);}
    #matching(font){return [...this].filter(face=>String(font).toLowerCase().includes(face.family.toLowerCase()));}
    check(font){return this.#matching(font).every(face=>face.status==='loaded');}
    load(font){return Promise.all(this.#matching(font).map(face=>face.load()));}
  }
  return {MediaQueryList,FontFace,FontFaceSet};
})
