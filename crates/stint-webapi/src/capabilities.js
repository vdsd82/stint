// One timeline per global scope. The host handles digests and PNG compression.
((binary,loadDatabase,load,loadCaches,shared) => {
  'use strict';
  const {makers}=shared;
  shared.secure=!!loadCaches;
  const define = (object,key,value) => Object.defineProperty(object,key,{value,writable:true,configurable:true});
  const expose = ctor => define(globalThis,ctor.name,ctor);
  const decode = text => Uint8Array.from(atob(text),c=>c.charCodeAt(0));
  const lazy=(target,key,make)=>Object.defineProperty(target,key,{
    configurable:true,
    get(){const value=make();define(target,key,value);return value;},
    set(value){define(target,key,value);}
  });
  // A script made only when `demand.rs` asks for something of it. Each is
  // run once, and answers with what it has by name.
  const kit={define,lazy,load,binary,decode,shared,fetch:globalThis.fetch};
  const once=(group,make)=>{let made;makers[group]=name=>(made??=make())[name];};
  once('database',loadDatabase);
  for(const group of ['timing','geometry','ranges','xpath','extras','lists','rules']) once(group,()=>load(group)(kit));
  kit.of=(group,name)=>makers[group](name);
  // Its methods are found on `performance` itself before anything else of it.
  for(const name of ['mark','measure','clearMarks','clearMeasures','getEntries','getEntriesByType','getEntriesByName','toJSON','clearResourceTimings','setResourceTimingBufferSize'])
    define(performance,name,{[name](...args){return kit.of('timing','performance')[name](...args);}}[name]);
  for(const name of ['timing','navigation','eventCounts'])
    Object.defineProperty(performance,name,{configurable:true,enumerable:true,get:()=>kit.of('timing','performance')[name]});
  // Only a secure context has these. `add` is to fetch as the scope itself
  // does, whatever a page later puts in the place of its `fetch`.
  if(loadCaches){
    const {fetch,Request,Response}=globalThis;
    let caches;
    for(const key of ['caches','Cache','CacheStorage'])
      lazy(globalThis,key,()=>(caches??=loadCaches()(fetch,Request,Response))[key]);
  }
  const random=crypto.getRandomValues.bind(crypto);
  once('subtle',()=>load('subtle')(binary,decode,random));
  lazy(crypto,'subtle',()=>makers.subtle('instance'));

  // All of the stream is worked on at its end, as one piece.
  makers.compression=name=>{
    const op=name==='CompressionStream'?'compress':'decompress';
    return ({[name]:class extends TransformStream {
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
    }})[name];
  };

  const make=(group,name)=>makers[group](name);
  if(typeof document==='undefined') return {make};

  once('media',()=>load('media')());
  define(globalThis,'matchMedia',function matchMedia(query){return new (makers.media('MediaQueryList'))(query);});
  lazy(document,'fonts',()=>new (makers.media('FontFaceSet'))());

  const active=new Set();
  let animation;
  const animationClass=()=>animation??=load('animation')(active,rgba);
  makers.animation=animationClass;
  define(Element.prototype,'animate',function(frames,options={}){return new (animationClass())(this,frames??[],typeof options==='number'?{duration:options}:options);});
  define(Element.prototype,'getAnimations',function(options){return [...active].filter(a=>a.effect.target===this || (options?.subtree && this.contains(a.effect.target)));});
  define(document,'getAnimations',()=>[...active]);

  // A bounded RGBA backing store per canvas, shared by readback and PNG export.
  const contexts=shared.contexts=new WeakMap();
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
  makers.canvas=name=>canvasAPI()[name];
  let gl;
  const webGL=()=>gl??=load('webgl')(binary);
  makers.webgl=name=>webGL()[name];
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
  return {make};
})
