// One timeline per global scope. The host handles digests and PNG compression.
((binary,loadDatabase,load,loadCaches) => {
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
  for(const key of ['indexedDB','IDBCursor','IDBCursorWithValue','IDBFactory','IDBDatabase','IDBTransaction','IDBObjectStore','IDBIndex','IDBRequest','IDBOpenDBRequest','IDBKeyRange'])
    lazy(globalThis,key,()=>(database??=loadDatabase())[key]);
  // Only a secure context has these. `add` is to fetch as the scope itself
  // does, whatever a page later puts in the place of its `fetch`.
  if(loadCaches){
    const {fetch,Request,Response}=globalThis;
    let caches;
    for(const key of ['caches','Cache','CacheStorage'])
      lazy(globalThis,key,()=>(caches??=loadCaches()(fetch,Request,Response))[key]);
  }
  let subtle;
  for(const key of ['SubtleCrypto','CryptoKey']) lazy(globalThis,key,()=>(subtle??=makeCrypto())[key]);
  lazy(crypto,'subtle',()=>(subtle??=makeCrypto()).instance);
  const random=crypto.getRandomValues.bind(crypto);
  const makeCrypto=()=>load('subtle')(binary,decode,random);

  // All of the stream is worked on at its end, as one piece.
  for(const [name,op] of [['CompressionStream','compress'],['DecompressionStream','decompress']])
    lazy(globalThis,name,()=>({[name]:class extends TransformStream {
      constructor(format) {
        if(!/^(gzip|deflate|deflate-raw)$/.test(format)) throw new TypeError('Unsupported compression format');
        const parts=[];
        super({
          transform(chunk) { parts.push(ArrayBuffer.isView(chunk) ? new Uint8Array(chunk.buffer,chunk.byteOffset,chunk.byteLength).slice() : new Uint8Array(chunk).slice()); },
          flush(controller) {
            const whole=new Uint8Array(parts.reduce((size,part)=>size+part.length,0));
            let at=0;
            for(const part of parts) { whole.set(part,at); at+=part.length; }
            const out=binary(op,whole,format);
            if(out.byteLength) controller.enqueue(new Uint8Array(out));
          },
        });
      }
    }})[name]);

  const observers=new Set();
  // A page's own load comes first. It is all at once, when the page began.
  let timeline=typeof document==='undefined'?[]:[Object.assign({name:document.URL,entryType:'navigation',type:'navigate',initiatorType:'navigation',
    startTime:0,duration:0,redirectCount:0,transferSize:0,encodedBodySize:0,decodedBodySize:0,nextHopProtocol:'',toJSON(){return {...this};}},
    Object.fromEntries(['fetchStart','domainLookupStart','domainLookupEnd','connectStart','connectEnd','secureConnectionStart','requestStart','responseStart',
      'responseEnd','domInteractive','domContentLoadedEventStart','domContentLoadedEventEnd','domComplete','loadEventStart','loadEventEnd','redirectStart','redirectEnd'].map(key=>[key,0])))];
  const list=entries=>({
    getEntries:()=>entries.slice().sort((a,b)=>a.startTime-b.startTime),
    getEntriesByType:type=>entries.filter(e=>e.entryType===type),
    getEntriesByName:(name,type)=>entries.filter(e=>e.name===name && (!type||type===e.entryType)),
  });
  class PerformanceObserver {
    static supportedEntryTypes=Object.freeze(['mark','measure','navigation']);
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
    if(mark) return mark.startTime;
    // A step of the load may be named too. All of them are when it began.
    if(performance.timing && Object.hasOwn(performance.timing,value)) return 0;
    throw new DOMException('Unknown mark','SyntaxError');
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
    toJSON:()=>({timeOrigin:performance.timeOrigin,timing:performance.timing}),
    getEntries:()=>list(timeline).getEntries(),
    getEntriesByType:type=>list(timeline).getEntriesByType(type),
    getEntriesByName:(name,type)=>list(timeline).getEntriesByName(name,type),
  });
  if(typeof document==='undefined') return;

  let media;
  const interfaces=()=>media??=load('media')();
  for(const name of ['MediaQueryList','FontFace','FontFaceSet']) lazy(globalThis,name,()=>interfaces()[name]);
  define(globalThis,'matchMedia',query=>new (interfaces().MediaQueryList)(query));
  lazy(document,'fonts',()=>new (interfaces().FontFaceSet)());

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
  let gl;
  const webGL=()=>gl??=load('webgl')(binary);
  for(const name of ['WebGLRenderingContext','WebGLProgram','WebGLShader','WebGLBuffer','WebGLUniformLocation'])
    lazy(globalThis,name,()=>webGL()[name]);
  define(HTMLElement.prototype,'getContext',function(type,options){
    if(this.localName!=='canvas'||!['2d','webgl','experimental-webgl'].includes(type)) return null;
    const graphics=type!=='2d';
    if(contexts.has(this)&&graphics!==(gl!==undefined&&contexts.get(this) instanceof gl.WebGLRenderingContext))return null;
    if(!contexts.has(this)) contexts.set(this,graphics?new (webGL().WebGLRenderingContext)(this,options):new (canvasAPI().CanvasRenderingContext2D)(this));
    const ctx=contexts.get(this);
    if(ctx.image.width!==this.width||ctx.image.height!==this.height) ctx.reset();
    return ctx;
  });
  define(HTMLElement.prototype,'toDataURL',function(){
    if(!this.width||!this.height) return 'data:,';
    return 'data:image/png;base64,'+binary('png',(contexts.get(this)??this.getContext('2d')).image.data,this.width,this.height);
  });
  define(HTMLElement.prototype,'toBlob',function(callback){
    const encoded=this.toDataURL().split(',')[1];
    setTimeout(()=>callback(encoded?new Blob([decode(encoded)],{type:'image/png'}):null),0);
  });
})
