// The performance timeline: what a page marks and measures, and what it can
// ask of its own load. Run when a page first uses one of these; `now` and
// `timeOrigin` are native.
(() => {
  'use strict';
  const key={}, inAPage=typeof document!=='undefined';
  const only=given=>{if(given!==key) throw new TypeError('Illegal constructor');};
  const hold=(object,fields)=>{for(const [name,value] of Object.entries(fields)) Object.defineProperty(object,name,{value,enumerable:true,configurable:true});};
  class PerformanceEntry {
    constructor(given,fields) { only(given); hold(this,fields); }
    toJSON() { return {...this}; }
  }
  const mark=(name,options)=>{
    const startTime=options?.startTime??performance.now();
    if(startTime<0) throw new TypeError('A mark cannot have a negative start time');
    return {name:String(name),entryType:'mark',startTime,duration:0,detail:options?.detail??null};
  };
  class PerformanceMark extends PerformanceEntry {
    constructor(name,options) { super(key,mark(name,options)); }
  }
  class PerformanceMeasure extends PerformanceEntry {}
  class PerformanceResourceTiming extends PerformanceEntry {}
  class PerformanceNavigationTiming extends PerformanceResourceTiming {}
  const steps=['fetchStart','domainLookupStart','domainLookupEnd','connectStart','connectEnd','secureConnectionStart','requestStart','responseStart',
    'responseEnd','domInteractive','domContentLoadedEventStart','domContentLoadedEventEnd','domComplete','loadEventStart','loadEventEnd','redirectStart','redirectEnd'];
  // A page's own load comes first. It is all at once, when the page began.
  let timeline=!inAPage?[]:[new PerformanceNavigationTiming(key,{name:document.URL,entryType:'navigation',startTime:0,duration:0,
    initiatorType:'navigation',type:'navigate',redirectCount:0,transferSize:0,encodedBodySize:0,decodedBodySize:0,nextHopProtocol:'',
    serverTiming:[],workerStart:0,unloadEventStart:0,unloadEventEnd:0,responseStatus:200,...Object.fromEntries(steps.map(name=>[name,0]))})];
  class PerformanceObserverEntryList {
    #entries;
    constructor(given,entries) { only(given); this.#entries=entries; }
    getEntries() { return this.#entries.slice().sort((a,b)=>a.startTime-b.startTime); }
    getEntriesByType(type) { return this.getEntries().filter(e=>e.entryType===String(type)); }
    getEntriesByName(name,type) { return this.getEntries().filter(e=>e.name===String(name) && (type===undefined || type===e.entryType)); }
  }
  const observers=new Set();
  class PerformanceObserver {
    static supportedEntryTypes=Object.freeze(['mark','measure','navigation','resource']);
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
      if(buffered) for(const entry of timeline) this.record(entry,key);
    }
    record(entry,from) {
      if(from!==key) throw new TypeError('Illegal invocation');
      if(!this.#types.has(entry.entryType)) return;
      if(this.#pending.push(entry)===1) queueMicrotask(()=>{
        const entries=this.takeRecords();
        if(entries.length) this.#callback.call(this,new PerformanceObserverEntryList(key,entries),this);
      });
    }
    takeRecords() { return this.#pending.splice(0); }
    disconnect() { observers.delete(this); this.#types.clear(); this.takeRecords(); }
  }
  function add(entry) {
    if(timeline.length>=4096) timeline.shift();
    timeline.push(entry);
    for(const observer of observers) observer.record(entry,key);
    return entry;
  }
  // Without a record of each step, all of them are when the load began.
  class PerformanceTiming {
    constructor(given) {
      only(given);
      const start=Math.round(performance.timeOrigin);
      hold(this,Object.fromEntries(['navigationStart','domLoading',...steps].map(name=>[name,/^(redirect|secure)/.test(name)?0:start])));
      hold(this,{unloadEventStart:0,unloadEventEnd:0});
    }
    toJSON() { return {...this}; }
  }
  class PerformanceNavigation {
    static { ['TYPE_NAVIGATE','TYPE_RELOAD','TYPE_BACK_FORWARD'].forEach((name,value)=>{
      for(const at of [this,this.prototype]) Object.defineProperty(at,name,{value,enumerable:true}); }); }
    constructor(given) { only(given); hold(this,{type:0,redirectCount:0}); }
    toJSON() { return {...this}; }
  }
  const timing=inAPage?new PerformanceTiming(key):undefined, navigation=inAPage?new PerformanceNavigation(key):undefined;
  const eventCounts=new Map();
  function time(value) {
    if(typeof value==='number') return value;
    const mark=timeline.findLast(e=>e.entryType==='mark' && e.name===value);
    if(mark) return mark.startTime;
    // A step of the load may be named too. All of them are when it began.
    if(timing && Object.hasOwn(timing,value)) return 0;
    throw new DOMException('Unknown mark','SyntaxError');
  }
  const clear=(type,name)=>{timeline=timeline.filter(e=>e.entryType!==type || (name!==undefined && String(name)!==e.name));};
  const all=()=>new PerformanceObserverEntryList(key,timeline);
  // `performance` is not a target the native side knows, so another hears.
  const events=new EventTarget();
  const own={
    mark:(name,options)=>add(new PerformanceMark(name,options)),
    measure(name,options,endMark) {
      const named=typeof options==='string', end=time(endMark??options?.end??(options?.duration!==undefined && options?.start!==undefined ? time(options.start)+options.duration : performance.now()));
      const start=named?time(options):options?.start!==undefined?time(options.start):options?.duration!==undefined?end-options.duration:0;
      return add(new PerformanceMeasure(key,{name:String(name),entryType:'measure',startTime:start,duration:end-start,detail:options?.detail??null}));
    },
    clearMarks:name=>clear('mark',name), clearMeasures:name=>clear('measure',name),
    clearResourceTimings(){}, setResourceTimingBufferSize(){},
    toJSON:()=>({timeOrigin:performance.timeOrigin,timing,navigation}),
    getEntries:()=>all().getEntries(),
    getEntriesByType:type=>all().getEntriesByType(type),
    getEntriesByName:(name,type)=>all().getEntriesByName(name,type),
    addEventListener:(...args)=>events.addEventListener(...args),
    removeEventListener:(...args)=>events.removeEventListener(...args),
    dispatchEvent:event=>events.dispatchEvent(event),
  };
  class Performance extends EventTarget {
    constructor() { throw new TypeError('Illegal constructor'); }
  }
  for(const [name,value] of Object.entries(own)) Object.defineProperty(Performance.prototype,name,{value,writable:true,configurable:true,enumerable:true});
  Object.setPrototypeOf(performance,Performance.prototype);
  const made={Performance,PerformanceEntry,PerformanceMark,PerformanceMeasure,PerformanceObserver,PerformanceObserverEntryList,
    PerformanceResourceTiming,PerformanceNavigationTiming,PerformanceTiming,PerformanceNavigation};
  for(const [name,Class] of Object.entries(made)) Object.defineProperty(Class.prototype,Symbol.toStringTag,{value:name,configurable:true});
  return {...made,performance:{...own,timing,navigation,eventCounts}};
})
