// Origin-scoped IndexedDB. Transactions share a FIFO so a later reader sees
// either the whole committed write or the state before an aborted write.
(exchange => {
  'use strict';
  let databases, revision;
  function refresh() {
    const [id,snapshot]=exchange();
    if(id===revision) return;
    revision=id;
    const next=snapshot??new Map();
    for(const [name,data] of next) {
      const old=databases?.get(name);
      if(old && old.version===data.version) next.set(name,Object.assign(old,data));
    }
    databases=next;
  }
  function commit(next) {
    revision=exchange(revision,next);
    databases=next;
  }
  const fail=(name,message=name)=>{throw new DOMException(message,name);};
  const names=map=>{
    const result=[...map.keys()].sort();
    result.contains=name=>result.includes(name);
    result.item=index=>result[index]??null;
    return result;
  };
  const keyOf=(value,path)=>Array.isArray(path)?path.map(p=>keyOf(value,p)):
    path===''?value:path.split('.').reduce((v,k)=>v?.[k],value);
  const binary=k=>k instanceof ArrayBuffer||ArrayBuffer.isView(k);
  const bytes=k=>k instanceof ArrayBuffer?new Uint8Array(k):new Uint8Array(k.buffer,k.byteOffset,k.byteLength);
  function type(k){
    if(typeof k==='number'&&!Number.isNaN(k))return 1;
    if(k instanceof Date&&Number.isFinite(+k))return 2;
    if(typeof k==='string')return 3;
    if(binary(k))return 4;
    if(Array.isArray(k))return 5;
    fail('DataError');
  }
  function valid(key,seen=new Set()){
    if(type(key)===5){
      if(seen.has(key)||seen.size>=128)fail('DataError');
      seen.add(key);
      for(const item of key)valid(item,seen);
      seen.delete(key);
    }
    return key;
  }
  function compare(a,b){
    const kind=type(a),other=type(b);
    if(kind!==other)return Math.sign(kind-other);
    if(kind===2){a=+a;b=+b;}
    if(kind<4)return a===b?0:a<b?-1:1;
    if(kind===4){a=bytes(a);b=bytes(b);}
    for(let i=0;i<Math.min(a.length,b.length);i++){
      const cmp=compare(a[i],b[i]);
      if(cmp)return cmp;
    }
    return Math.sign(a.length-b.length);
  }
  function indexedKeys(index,value){
    const key=keyOf(value,index.keyPath);
    const all=index.multiEntry&&Array.isArray(key)?key:[key], result=[];
    for(const item of all){
      try{valid(item);}catch{continue;}
      if(!result.some(k=>compare(k,item)===0))result.push(item);
    }
    return result;
  }
  function pathFor(path){
    if(typeof path==='string')return path;
    if(!Array.isArray(path)||!path.length||path.some(k=>typeof k!=='string'))fail('SyntaxError');
    return Object.freeze(path.slice());
  }
  class IDBKeyRange {
    constructor(lower,upper,lowerOpen=false,upperOpen=false){Object.assign(this,{lower,upper,lowerOpen,upperOpen});}
    static only(key){return new this(valid(key),key);}
    static lowerBound(key,open){return new this(valid(key),undefined,open);}
    static upperBound(key,open){return new this(undefined,valid(key),false,open);}
    static bound(a,b,left,right){if(compare(valid(a),valid(b))>0 || ((left||right)&&compare(a,b)===0)) fail('DataError');return new this(a,b,left,right);}
    includes(key){
      return (this.lower===undefined||compare(key,this.lower)>=(this.lowerOpen?1:0)) &&
        (this.upper===undefined||compare(key,this.upper)<=(this.upperOpen?-1:0));
    }
  }
  const matches=(query,key)=>query==null || (query instanceof IDBKeyRange?query.includes(key):compare(query,key)===0);
  class IDBRequest extends EventTarget {
    readyState='pending';
    error=null;
    result=undefined;
    constructor(source=null,transaction=null){super();this.source=source;this.transaction=transaction;}
    complete(value,error=null){
      this.readyState='done';
      this.result=value;
      this.error=error;
      return this.dispatchEvent(new Event(error?'error':'success',{cancelable:!!error}));
    }
  }
  class IDBVersionChangeEvent extends Event {
    #versions;
    constructor(type,{oldVersion=0,newVersion=null,...init}={}){super(type,init);this.#versions=[oldVersion,newVersion];}
    get oldVersion(){return this.#versions[0];}
    get newVersion(){return this.#versions[1];}
  }
  Object.defineProperty(IDBVersionChangeEvent.prototype,Symbol.toStringTag,{value:'IDBVersionChangeEvent',configurable:true});
  class IDBOpenDBRequest extends IDBRequest {}
  const queue=[];
  function schedule(task){
    queue.push(task);
    if(queue.length===1) queueMicrotask(task);
  }
  function advance(){
    queue.shift();
    if(queue.length) queueMicrotask(queue[0]);
  }
  class IDBTransaction extends EventTarget {
    error=null;
    #jobs=[];
    #done=false;
    constructor(db,scope,mode,upgrade,finish){
      super();
      this.db=db;
      this.mode=mode;
      this.scope=scope;
      const run=()=>{
        try {
          if(!upgrade) {
            refresh();
            if(databases.get(db.name)!==db.data) fail('InvalidStateError');
          }
        } catch(e) {this.error=e;}
        this.stores=mode==='readonly'?db.data.stores:structuredClone(db.data.stores);
        try {if(!this.error) upgrade?.();} catch(e){this.error=e;}
        const next=()=>{
          const job=this.#jobs.shift();
          if(job){
            const [request,work]=job;
            if(this.error) request.complete(undefined,new DOMException('Aborted','AbortError'));
            else try {request.complete(work());}
            catch(e){if(request.complete(undefined,e)) this.error=e;}
            queueMicrotask(next);
            return;
          }
          this.#done=true;
          if(!this.error && mode!=='readonly') {
            try {
              const next=new Map(databases);
              next.set(db.name,{name:db.name,version:db.version,stores:this.stores});
              commit(next);
              db.data.stores=this.stores;
              db.data.version=db.version;
              databases.set(db.name,db.data);
            } catch(e) {this.error=e;}
          }
          this.dispatchEvent(new Event(this.error?'abort':'complete'));
          finish?.(this.error);
          advance();
        };
        queueMicrotask(next);
      };
      if(upgrade) queueMicrotask(run); else schedule(run);
    }
    get objectStoreNames(){return names(this.scope);}
    objectStore(name){
      if(this.#done) fail('InvalidStateError');
      if(!this.scope.has(name)) fail('NotFoundError');
      return new IDBObjectStore(this,name);
    }
    request(source,work,write=false,req=new IDBRequest(source,this)){
      if(this.#done || this.error) fail('TransactionInactiveError');
      if(write && this.mode==='readonly') fail('ReadOnlyError');
      req.readyState='pending';
      this.#jobs.push([req,work]);
      return req;
    }
    abort(){if(this.#done) fail('InvalidStateError');this.error=new DOMException('Aborted','AbortError');}
  }
  // Cursor movement reuses the opening request, preserving FIFO event order.
  class IDBCursor {
    #at=null;
    #rows;
    #offset=0;
    #revision;
    #pending=true;
    #query;
    #store;
    #keysOnly;
    constructor(source,query,direction,keysOnly){
      this.source=source;
      this.direction=direction;
      this.#store=source.objectStore??source;
      this.#query=query;
      this.#keysOnly=keysOnly;
      this.request=this.#store.transaction.request(source,()=>this.#move(1));
    }
    #move(count,target){
      const reverse=this.direction.startsWith('prev'),unique=this.direction.endsWith('unique');
      const sign=reverse?-1:1;
      const revision=this.#store.data.revision;
      if(!this.#rows||this.#revision!==revision){
        let rows=this.source.rows(this.#query);
        if(unique)rows=rows.filter((r,i)=>!i||compare(rows[i-1].key,r.key)!==0);
        this.#rows=reverse?rows.reverse():rows;
        this.#offset=0;
        this.#revision=revision;
      }
      while(this.#offset<this.#rows.length){
        const row=this.#rows[this.#offset++];
        if(this.#at){
          const cmp=compare(row.key,this.#at.key) || (unique?0:compare(row.primaryKey,this.#at.primaryKey));
          if(sign*cmp<=0)continue;
        }
        if(target!==undefined && sign*compare(row.key,target)<0)continue;
        if(--count)continue;
        this.#at=structuredClone({key:row.key,primaryKey:row.primaryKey});
        this.key=structuredClone(row.key);
        this.primaryKey=structuredClone(row.primaryKey);
        if(!this.#keysOnly)this.value=structuredClone(row.value);
        this.#pending=false;
        return this;
      }
      this.#at=null;
      return null;
    }
    #ready(){if(!this.#at||this.#pending)fail('InvalidStateError');}
    #step(count,target){
      this.#ready();
      if(target!==undefined && compare(valid(target),this.#at.key)*(this.direction.startsWith('prev')?-1:1)<=0)fail('DataError');
      this.#pending=true;
      this.#store.transaction.request(this.source,()=>this.#move(count,target),false,this.request);
    }
    continue(target){this.#step(1,target);}
    advance(n){if(!Number.isInteger(n)||n<1)throw new TypeError('Invalid count');this.#step(n);}
    update(value){
      this.#ready();
      if(this.#keysOnly)fail('InvalidStateError');
      if(this.#store.keyPath===null)return this.#store.put(value,this.#at.primaryKey);
      if(compare(keyOf(value,this.#store.keyPath),this.#at.primaryKey)!==0)fail('DataError');
      return this.#store.put(value);
    }
    delete(){this.#ready();if(this.#keysOnly)fail('InvalidStateError');return this.#store.delete(this.#at.primaryKey);}
  }
  class IDBCursorWithValue extends IDBCursor {}
  class Source {
    openCursor(query,direction='next'){return this.cursor(query,direction,false);}
    openKeyCursor(query,direction='next'){return this.cursor(query,direction,true);}
    cursor(query,direction,keysOnly){
      if(!['next','prev','nextunique','prevunique'].includes(direction))throw new TypeError('Invalid cursor direction');
      const Cursor=keysOnly?IDBCursor:IDBCursorWithValue;
      return new Cursor(this,query,direction,keysOnly).request;
    }
    rows(query) {
      const store=this.objectStore??this;
      const result=[];
      for(const [primaryKey,value] of store.data.rows){
        const keys=this===store?[primaryKey]:indexedKeys(this,value);
        for(const key of keys)if(matches(query,key))result.push({key,primaryKey,value});
      }
      return result.sort((a,b)=>compare(a.key,b.key)||compare(a.primaryKey,b.primaryKey));
    }
    read(query,select){return (this.objectStore??this).transaction.request(this,()=>structuredClone(select(this.rows(query))));}
    get(query){return this.read(query,rows=>rows[0]?.value);}
    getKey(query){return this.read(query,rows=>rows[0]?.primaryKey);}
    getAll(query,count){return this.read(query,rows=>rows.slice(0,count).map(r=>r.value));}
    getAllKeys(query,count){return this.read(query,rows=>rows.slice(0,count).map(r=>r.primaryKey));}
    count(query){return this.read(query,rows=>rows.length);}
  }
  class IDBIndex extends Source {
    constructor(objectStore,name){super();this.objectStore=objectStore;this.name=name;Object.assign(this,objectStore.data.indexes.get(name));}
  }
  class IDBObjectStore extends Source {
    constructor(transaction,name){super();this.transaction=transaction;this.name=name;}
    get data(){return (this.transaction.stores??this.transaction.db.data.stores).get(this.name);}
    get keyPath(){return this.data.keyPath;}
    get autoIncrement(){return this.data.autoIncrement;}
    get indexNames(){return names(this.data.indexes);}
    createIndex(name,keyPath,{unique=false,multiEntry=false}={}){
      if(this.transaction.mode!=='versionchange') fail('InvalidStateError');
      keyPath=pathFor(keyPath);
      if(multiEntry&&Array.isArray(keyPath))fail('InvalidAccessError');
      if(this.data.indexes.has(name)) fail('ConstraintError');
      const index={keyPath,unique,multiEntry};
      if(unique){
        const all=[...this.data.rows.values()].flatMap(v=>indexedKeys(index,v)).sort(compare);
        if(all.some((k,i)=>i>0&&compare(k,all[i-1])===0))fail('ConstraintError');
      }
      this.data.indexes.set(name,index);
      return this.index(name);
    }
    deleteIndex(name){
      if(this.transaction.mode!=='versionchange')fail('InvalidStateError');
      if(!this.data.indexes.delete(name))fail('NotFoundError');
    }
    index(name){if(!this.data.indexes.has(name)) fail('NotFoundError');return new IDBIndex(this,name);}
    #write(value,key,add){
      value=structuredClone(value);
      const path=this.keyPath;
      if(path!==null){if(key!==undefined) fail('DataError');key=keyOf(value,path);}
      if(key!==undefined || !this.autoIncrement) valid(key);
      return this.transaction.request(this,()=>{
        const data=this.data;
        if(key===undefined){
          key=data.next;
          if(path!==null) Object.defineProperty(value,path,{value:key,enumerable:true,writable:true,configurable:true});
        }
        // IndexedDB keys compare by value. Maps compare object keys by identity.
        if(typeof key==='object'){
          const existing=[...data.rows.keys()].find(k=>compare(k,key)===0);
          key=existing??structuredClone(key);
        }
        if(add && data.rows.has(key)) fail('ConstraintError');
        for(const index of data.indexes.values()) if(index.unique){
          const indexed=indexedKeys(index,value);
          for(const [other,row] of data.rows)if(other!==key && indexedKeys(index,row).some(k=>indexed.some(item=>compare(k,item)===0)))fail('ConstraintError');
        }
        if(typeof key==='number' && key>=data.next) data.next=Math.floor(key)+1;
        data.rows.set(key,value);
        data.revision=(data.revision??0)+1;
        return structuredClone(key);
      },true);
    }
    put(value,key){return this.#write(value,key,false);}
    add(value,key){return this.#write(value,key,true);}
    delete(query){
      if(query==null) fail('DataError');
      return this.transaction.request(this,()=>{this.data.revision=(this.data.revision??0)+1;for(const row of this.rows(query)) this.data.rows.delete(row.primaryKey);},true);
    }
    clear(){return this.transaction.request(this,()=>{this.data.revision=(this.data.revision??0)+1;this.data.rows.clear();},true);}
  }
  class IDBDatabase extends EventTarget {
    constructor(data){super();this.data=data;this.name=data.name;this.version=data.version;}
    get objectStoreNames(){return names(this.upgrade?.stores??this.data.stores);}
    createObjectStore(name,{keyPath=null,autoIncrement=false}={}){
      const tx=this.upgrade;
      if(!tx) fail('InvalidStateError');
      if(tx.stores.has(name)) fail('ConstraintError');
      if(keyPath!==null)keyPath=pathFor(keyPath);
      if(autoIncrement&&(Array.isArray(keyPath)||keyPath===''))fail('InvalidAccessError');
      tx.stores.set(name,{keyPath,autoIncrement,next:1,rows:new Map(),indexes:new Map()});
      tx.scope.add(name);
      return tx.objectStore(name);
    }
    deleteObjectStore(name){
      if(!this.upgrade) fail('InvalidStateError');
      if(!this.upgrade.stores.delete(name)) fail('NotFoundError');
      this.upgrade.scope.delete(name);
    }
    transaction(names,mode='readonly'){
      if(this.closed||this.upgrade) fail('InvalidStateError');
      if(!['readonly','readwrite'].includes(mode)) throw new TypeError('Invalid transaction mode');
      const scope=new Set(typeof names==='string'?[names]:names);
      if(!scope.size) fail('InvalidAccessError');
      for(const name of scope) if(!this.data.stores.has(name)) fail('NotFoundError');
      return new IDBTransaction(this,scope,mode);
    }
    close(){this.closed=true;}
  }
  class IDBFactory {
    cmp(a,b){return compare(valid(a),valid(b));}
    async databases(){refresh();return [...databases.values()].map(({name,version})=>({name,version}));}
    deleteDatabase(name){
      const request=new IDBOpenDBRequest();
      schedule(()=>{
        try {refresh();const next=new Map(databases);next.delete(String(name));commit(next);request.complete();}
        catch(e){request.complete(undefined,e);}
        advance();
      });
      return request;
    }
    open(name,version){
      name=String(name);
      if(version!==undefined && (!Number.isSafeInteger(version)||version<1)) throw new TypeError('Invalid version');
      const request=new IDBOpenDBRequest();
      schedule(()=>{
        try {refresh();} catch(e) {request.complete(undefined,e);advance();return;}
        const data=databases.get(name)??{name,version:0,stores:new Map()};
        const oldVersion=data.version, newVersion=version??(oldVersion||1);
        const db=new IDBDatabase(data);
        if(newVersion<=oldVersion){
          if(newVersion<oldVersion) request.complete(undefined,new DOMException('Older version','VersionError'));
          else request.complete(db);
          advance();
          return;
        }
        db.version=newVersion;
        const upgrade=()=>{
          db.upgrade=request.transaction;
          request.result=db;
          request.readyState='done';
          request.dispatchEvent(new IDBVersionChangeEvent('upgradeneeded',{oldVersion,newVersion}));
        };
        const finish=error=>{
          db.upgrade=request.transaction=null;
          if(error) request.complete(undefined,error);
          else {data.version=newVersion;databases.set(name,data);request.complete(db);}
        };
        // The upgrade runs as part of the open task, before later transactions.
        request.transaction=new IDBTransaction(db,new Set(data.stores.keys()),'versionchange',upgrade,finish);
      });
      return request;
    }
  }
  return {IDBCursor,IDBCursorWithValue,IDBFactory,IDBDatabase,IDBTransaction,IDBObjectStore,IDBIndex,IDBRequest,IDBOpenDBRequest,IDBVersionChangeEvent,IDBKeyRange,indexedDB:new IDBFactory()};
})
