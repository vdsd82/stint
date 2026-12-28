// One timeline per global scope. The host handles digests and PNG compression.
((binary,loadDatabase,load) => {
  'use strict';
  const define = (object,key,value) => Object.defineProperty(object,key,{value,writable:true,configurable:true});
  const expose = ctor => define(globalThis,ctor.name,ctor);
  const decode = text => Uint8Array.from(atob(text),c=>c.charCodeAt(0));
  const lazy=(target,key,make)=>Object.defineProperty(target,key,{
    configurable:true,
    get(){const value=make();define(target,key,value);return value;},
    set(value){define(target,key,value);}
  });
  let database;
  for(const key of ['indexedDB','IDBFactory','IDBDatabase','IDBTransaction','IDBObjectStore','IDBIndex','IDBRequest','IDBOpenDBRequest','IDBKeyRange'])
    lazy(globalThis,key,()=>(database??=loadDatabase())[key]);
  let subtle;
  for(const key of ['SubtleCrypto','CryptoKey']) lazy(globalThis,key,()=>(subtle??=makeCrypto())[key]);
  lazy(crypto,'subtle',()=>(subtle??=makeCrypto()).instance);
  const random=crypto.getRandomValues.bind(crypto);
  const makeCrypto=()=>load('subtle')(binary,decode,random);

  const observers=new Set();
  let timeline=[];
  const list=entries=>({
    getEntries:()=>entries.slice().sort((a,b)=>a.startTime-b.startTime),
    getEntriesByType:type=>entries.filter(e=>e.entryType===type),
    getEntriesByName:(name,type)=>entries.filter(e=>e.name===name && (!type||type===e.entryType)),
  });
  class PerformanceObserver {
    static supportedEntryTypes=Object.freeze(['mark','measure']);
    #pending=[];
    #types=new Set();
    #callback;
    constructor(callback) {
      if(typeof callback!=='function') throw new TypeError('Expected a callback');
      this.#callback=callback;
    }
    observe({entryTypes,type,buffered}) {
      if(!!entryTypes===!!type) throw new TypeError('Specify entryTypes or type');
      if(entryTypes) this.#types=new Set(entryTypes);
      else this.#types.add(type);
      observers.add(this);
      if(buffered) for(const entry of timeline) this.record(entry);
    }
    record(entry) {
      if(!this.#types.has(entry.entryType)) return;
      if(this.#pending.push(entry)===1) queueMicrotask(()=>{
        const entries=this.takeRecords();
        if(entries.length) this.#callback(list(entries),this);
      });
    }
    takeRecords() { return this.#pending.splice(0); }
    disconnect() { observers.delete(this); this.#types.clear(); this.takeRecords(); }
  }
  expose(PerformanceObserver);
  function record(name,entryType,startTime,duration,detail=null) {
    const entry={name:String(name),entryType,startTime,duration,detail};
    if(timeline.length>=4096) timeline.shift();
    timeline.push(entry);
    for(const observer of observers) observer.record(entry);
    return entry;
  }
  function time(value) {
    if(typeof value==='number') return value;
    const mark=timeline.findLast(e=>e.entryType==='mark' && e.name===value);
    if(!mark) throw new DOMException('Unknown mark','SyntaxError');
    return mark.startTime;
  }
  const clear=(type,name)=>{timeline=timeline.filter(e=>e.entryType!==type || (name!==undefined && name!==e.name));};
  Object.assign(performance,{
    mark:(name,options)=>record(name,'mark',options?.startTime??performance.now(),0,options?.detail),
    measure(name,options,endMark) {
      const start=time(typeof options==='string'?options:options?.start??0);
      const end=time(endMark??options?.end??performance.now());
      return record(name,'measure',start,options?.duration??end-start,options?.detail);
    },
    clearMarks:name=>clear('mark',name), clearMeasures:name=>clear('measure',name),
    clearResourceTimings(){},setResourceTimingBufferSize(){},
    getEntries:()=>list(timeline).getEntries(),
    getEntriesByType:type=>list(timeline).getEntriesByType(type),
    getEntriesByName:(name,type)=>list(timeline).getEntriesByName(name,type),
  });
  if(typeof document==='undefined') return;

  function mediaTest(query) {
    const features={orientation:innerWidth>innerHeight?'landscape':'portrait','prefers-color-scheme':'light',
      'prefers-reduced-motion':'no-preference',hover:'hover',pointer:'fine','display-mode':'browser'};
    return query.toLowerCase().split(',').some(part=>{
      part=part.trim();
      const matches=part.replace(/^(not|only)\s+/,'').split(/\s+and\s+/).every(term=>{
        if(['all','screen'].includes(term)) return true;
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
        if(!target) return removeEventListener('resize',changed);
        if(previous===target.matches) return;
        previous=target.matches;
        target.dispatchEvent(Object.assign(new Event('change'),{matches:previous,media:target.media}));
      };
      addEventListener('resize',changed);
    }
    get matches(){ return mediaTest(this.media); }
    addListener(fn){this.addEventListener('change',fn);}
    removeListener(fn){this.removeEventListener('change',fn);}
  }
  expose(MediaQueryList);
  define(globalThis,'matchMedia',query=>new MediaQueryList(query));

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
  expose(FontFace);
  expose(FontFaceSet);
  Object.defineProperty(document,'fonts',{configurable:true,get(){const fonts=new FontFaceSet();define(document,'fonts',fonts);return fonts;}});

  const active=new Set();
  let animation;
  const animationClass=()=>animation??=load('animation')(active,rgba);
  lazy(globalThis,'Animation',animationClass);
  define(Element.prototype,'animate',function(frames,options={}){return new (animationClass())(this,frames??[],typeof options==='number'?{duration:options}:options);});
  define(Element.prototype,'getAnimations',function(options){return [...active].filter(a=>a.effect.target===this || (options?.subtree && this.contains(a.effect.target)));});
  define(document,'getAnimations',()=>[...active]);

  // A bounded RGBA backing store per canvas, shared by readback and PNG export.
  const contexts=new WeakMap();
  function rgba(value) {
    value=String(value).trim().toLowerCase();
    value=({red:'#ff0000',green:'#008000',blue:'#0000ff',black:'#000000',white:'#ffffff',yellow:'#ffff00',transparent:'#00000000'})[value]??value;
    if(/^#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})$/.test(value)){
      const hex=value.length<=5?value.slice(1).replace(/./g,'$&$&'):value.slice(1);
      return (hex+'ff').slice(0,8).match(/../g).map(x=>parseInt(x,16));
    }
    if(/^rgba?\(/.test(value)){
      const [r,g,b,a=1]=value.match(/[\d.]+/g)?.map(Number)??[];
      if(b!==undefined) return [r,g,b,a*255];
    }
    return [0,0,0,255];
  }
  let graphics;
  const canvasAPI=()=>graphics??=load('canvas')(binary,decode,contexts,rgba);
  for(const name of ['CanvasGradient','ImageData','CanvasRenderingContext2D']) lazy(globalThis,name,()=>canvasAPI()[name]);
  for(const [key,fallback] of [['width',300],['height',150]]) {
    const original=Object.getOwnPropertyDescriptor(HTMLElement.prototype,key);
    const descriptor=Object.getOwnPropertyDescriptor({
    get [key](){
      if(this.localName!=='canvas') return original.get.call(this);
      const raw=this.getAttribute(key);
      return raw!==null && /^\d+$/.test(raw)?Number(raw):fallback;
    },
    set [key](value){
      if(this.localName!=='canvas') return original.set.call(this,value);
      this.setAttribute(key,String(Number(value)>>>0));
      contexts.get(this)?.reset();
    }
    },key);
    Object.defineProperty(HTMLElement.prototype,key,{...descriptor,enumerable:original.enumerable});
  }
  define(HTMLElement.prototype,'getContext',function(type){
    if(this.localName!=='canvas'||type!=='2d') return null;
    if(!contexts.has(this)) contexts.set(this,new (canvasAPI().CanvasRenderingContext2D)(this));
    const ctx=contexts.get(this);
    if(ctx.image.width!==this.width||ctx.image.height!==this.height) ctx.reset();
    return ctx;
  });
  define(HTMLElement.prototype,'toDataURL',function(){
    if(!this.width||!this.height) return 'data:,';
    return 'data:image/png;base64,'+binary('png',this.getContext('2d').image.data,this.width,this.height);
  });
  define(HTMLElement.prototype,'toBlob',function(callback){
    const encoded=this.toDataURL().split(',')[1];
    setTimeout(()=>callback(encoded?new Blob([decode(encoded)],{type:'image/png'}):null),0);
  });
})
