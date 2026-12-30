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
  class MediaQueryList extends EventTarget {
    constructor(query) {
      super();
      this.media=String(query);
      let previous=this.matches;
      const weak=new WeakRef(this);
      const changed=()=>{
        const target=weak.deref();
        if(!target) return ['resize','__stintmedia'].forEach(type=>removeEventListener(type,changed));
        if(previous===target.matches) return;
        previous=target.matches;
        target.dispatchEvent(Object.assign(new Event('change'),{matches:previous,media:target.media}));
      };
      for(const type of ['resize','__stintmedia']) addEventListener(type,changed);
    }
    get matches(){ return mediaTest(this.media); }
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
