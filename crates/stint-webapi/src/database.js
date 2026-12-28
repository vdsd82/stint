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
  const keyOf=(object,path)=>path.split('.').reduce((value,key)=>value?.[key],object);
  function valid(key) {
    if(typeof key!=='string' && !(typeof key==='number' && !Number.isNaN(key))) fail('DataError');
    return key;
  }
  const compare=(a,b)=>valid(a)===valid(b)?0:typeof a===typeof b?(a<b?-1:1):typeof a==='number'?-1:1;
  class IDBKeyRange {
    constructor(lower,upper,lowerOpen=false,upperOpen=false){Object.assign(this,{lower,upper,lowerOpen,upperOpen});}
    static only(key){return new this(valid(key),key);}
    static lowerBound(key,open){return new this(valid(key),undefined,open);}
    static upperBound(key,open){return new this(undefined,valid(key),false,open);}
    static bound(a,b,left,right){if(compare(a,b)>0) fail('DataError');return new this(a,b,left,right);}
    includes(key){
      return (this.lower===undefined||compare(key,this.lower)>=(this.lowerOpen?1:0)) &&
        (this.upper===undefined||compare(key,this.upper)<=(this.upperOpen?-1:0));
    }
  }
  const matches=(query,key)=>query==null || (query instanceof IDBKeyRange?query.includes(key):query===key);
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
    request(source,work,write=false){
      if(this.#done || this.error) fail('TransactionInactiveError');
      if(write && this.mode==='readonly') fail('ReadOnlyError');
      const req=new IDBRequest(source,this);
      this.#jobs.push([req,work]);
      return req;
    }
    abort(){if(this.#done) fail('InvalidStateError');this.error=new DOMException('Aborted','AbortError');}
  }
  class Source {
    rows(query) {
      const store=this.objectStore??this;
      const result=[];
      for(const [primaryKey,value] of store.data.rows){
        const key=this===store?primaryKey:keyOf(value,this.keyPath);
        if(key!==undefined && matches(query,key)) result.push({key,primaryKey,value});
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
      if(multiEntry || typeof keyPath!=='string') fail('NotSupportedError');
      if(this.data.indexes.has(name)) fail('ConstraintError');
      this.data.indexes.set(name,{keyPath,unique});
      return this.index(name);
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
        if(add && data.rows.has(key)) fail('ConstraintError');
        for(const index of data.indexes.values()) if(index.unique){
          const indexed=keyOf(value,index.keyPath);
          if(indexed!==undefined) for(const [other,row] of data.rows)
            if(other!==key && keyOf(row,index.keyPath)===indexed) fail('ConstraintError');
        }
        if(typeof key==='number' && key>=data.next) data.next=Math.floor(key)+1;
        data.rows.set(key,value);
        return key;
      },true);
    }
    put(value,key){return this.#write(value,key,false);}
    add(value,key){return this.#write(value,key,true);}
    delete(query){
      if(query==null) fail('DataError');
      return this.transaction.request(this,()=>{for(const row of this.rows(query)) this.data.rows.delete(row.primaryKey);},true);
    }
    clear(){return this.transaction.request(this,()=>this.data.rows.clear(),true);}
  }
  class IDBDatabase extends EventTarget {
    constructor(data){super();this.data=data;this.name=data.name;this.version=data.version;}
    get objectStoreNames(){return names(this.upgrade?.stores??this.data.stores);}
    createObjectStore(name,{keyPath=null,autoIncrement=false}={}){
      const tx=this.upgrade;
      if(!tx) fail('InvalidStateError');
      if(tx.stores.has(name)) fail('ConstraintError');
      if(keyPath!==null && typeof keyPath!=='string') fail('NotSupportedError');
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
    cmp(a,b){return compare(a,b);}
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
          request.dispatchEvent(Object.assign(new Event('upgradeneeded'),{oldVersion,newVersion}));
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
  return {IDBFactory,IDBDatabase,IDBTransaction,IDBObjectStore,IDBIndex,IDBRequest,IDBOpenDBRequest,IDBKeyRange,indexedDB:new IDBFactory()};
})
