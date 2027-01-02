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

  // A bounded RGBA backing store per canvas, shared by readback and PNG export.
  const contexts=shared.contexts=new WeakMap();
  const colors=new Map([['transparent',[0,0,0,0]]]);
  function rgba(value) {
    value=String(value).trim().toLowerCase();
    if(/^#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})$/.test(value)){
      const hex=value.length<=5?value.slice(1).replace(/./g,'$&$&'):value.slice(1);
      return (hex+'ff').slice(0,8).match(/../g).map(x=>parseInt(x,16));
    }
    const call=/^(rgb|hsl)a?\(([^()]*)\)$/.exec(value);
    if(call){
      const parts=call[2].split(/[\s,/]+/).filter(Boolean);
      const part=(i,whole,most=whole)=>Math.min(most,Math.max(0,parseFloat(parts[i])*(parts[i].endsWith('%')?whole/100:1)||0));
      if(parts.length<3)return [0,0,0,255];
      const a=parts.length>3?part(3,1)*255:255;
      if(call[1]==='rgb')return [part(0,255),part(1,255),part(2,255),a];
      const turn=/turn$/.test(parts[0])?360:/grad$/.test(parts[0])?0.9:/rad$/.test(parts[0])?180/Math.PI:1;
      const h=((parseFloat(parts[0])||0)*turn%360+360)%360/30,s=part(1,100)/100,l=part(2,100)/100;
      const at=n=>{const k=(n+h)%12;return 255*(l-s*Math.min(l,1-l)*Math.max(-1,Math.min(k-3,9-k,1)));};
      return [at(0),at(8),at(4),a];
    }
    if(!colors.has(value)){
      const named=value?binary('color',value):'';
      if(colors.size>=256)return [0,0,0,255];
      colors.set(value,named?[...named.split(',').map(Number),255]:[0,0,0,255]);
    }
    return [...colors.get(value)];
  }
  // The pixels of an image file, or null if it is not one that can be read.
  function decoded(file){
    const made=file?.length?binary('picture',file):null;
    if(!made)return null;
    const width=new DataView(made.buffer).getUint32(0,true),data=made.subarray(4);
    return {width,height:data.length/4/width,data};
  }
  // The files of `img` elements. Pictures are not loaded with a page, so one
  // is when a script draws it, or asks one in no document how large it is.
  // Both wait for it, on the script's own time, so there is a limit to how
  // many a page has and to how long it waits for them in all.
  const pictures=new WeakMap();
  const now=performance.now.bind(performance);
  let loads=0,waited=0;
  function fileOf(el,wanted){
    const url=el.src;
    let kept=pictures.get(el);
    if(kept?.url!==url)pictures.set(el,kept={url,size:[0,0]});
    if(kept.file===undefined&&url){
      const held=/^(data|blob):/i.test(url);
      if(!held&&!wanted)return kept;
      const asked=now();
      kept.file=held||waited<1500&&loads++<32?shared.file(url,el.getAttribute('crossorigin')):null;
      if(!held)waited+=now()-asked;
      const size=kept.file?.length?binary('size',kept.file):'';
      if(size)kept.size=size.split(',').map(Number);
    }
    return kept;
  }
  shared.sizeOf=el=>fileOf(el,!el.isConnected).size;
  function picture(el){
    const kept=fileOf(el,true);
    if(kept.image===undefined){kept.image=decoded(kept.file);kept.file=null;}
    return kept.image;
  }
  let graphics;
  const canvasAPI=()=>graphics??=load('canvas')(binary,decode,contexts,rgba,picture,decoded,contextOf);
  makers.canvas=name=>canvasAPI()[name];
  let gl;
  const webGL=()=>gl??=load('webgl')(binary);
  makers.webgl=name=>webGL()[name];
  function contextOf(canvas,type,options,made='CanvasRenderingContext2D'){
    if(!['2d','webgl','experimental-webgl'].includes(type)) return null;
    const graphics=type!=='2d';
    if(contexts.has(canvas)&&graphics!==(gl!==undefined&&contexts.get(canvas) instanceof gl.WebGLRenderingContext))return null;
    if(!contexts.has(canvas)) contexts.set(canvas,graphics?new (webGL().WebGLRenderingContext)(canvas,options):new (canvasAPI()[made])(canvas));
    const ctx=contexts.get(canvas);
    if(ctx.image.width!==canvas.width||ctx.image.height!==canvas.height) ctx.reset();
    return ctx;
  }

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

  define(HTMLElement.prototype,'getContext',function(type,options){return this.localName==='canvas'?contextOf(this,type,options):null;});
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
