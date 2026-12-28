// Symmetric operations and digests are dispatched to ring.
((binary,decode,random) => {
  'use strict';
  const material=new WeakMap();

  const algorithmName=value=>{
    const name=String(value?.name??value).toUpperCase();
    return ({ED25519:'Ed25519','RSASSA-PKCS1-V1_5':'RSASSA-PKCS1-v1_5'})[name]??name;
  };
  function buffer(value) {
    if(value instanceof ArrayBuffer) return new Uint8Array(value);
    if(ArrayBuffer.isView(value)) return new Uint8Array(value.buffer,value.byteOffset,value.byteLength);
    throw new TypeError('Expected a buffer');
  }
  class CryptoKey {
    constructor(){throw new TypeError('Illegal constructor');}
  }

  function useKey(key,algorithm,usage) {
    if(!material.has(key)||key.algorithm.name!==algorithmName(algorithm)||!key.usages.includes(usage))
      throw new DOMException('Invalid key or usage','InvalidAccessError');
    return material.get(key);
  }
  async function cipher(op,algorithm,key,data) {
    const bytes=useKey(key,algorithm,op);
    if(buffer(algorithm.iv).length!==12 || (algorithm.tagLength??128)!==128)
      throw new DOMException('Expected a 96-bit IV and 128-bit tag','OperationError');
    try {return binary(op,buffer(data),bytes,buffer(algorithm.iv),algorithm.additionalData==null?null:buffer(algorithm.additionalData)).buffer;}
    catch {throw new DOMException('AES-GCM operation failed','OperationError');}
  }
  const asymmetric=new Set(['ECDSA','ECDH','Ed25519','X25519','RSA-PSS','RSASSA-PKCS1-v1_5']);
  function native(op,info,key=null,data=new Uint8Array(),extra=null,params={}){
    const hash=info.hash?.name??algorithmName(params.hash);
    try {
      return binary('asymmetric',data,key,extra,JSON.stringify({...info,op,hash,salt:params.saltLength}));
    } catch {throw new DOMException('Key operation failed',op==='validate'||op==='public'?'DataError':'OperationError');}
  }
  function keyInfo(algorithm){
    const name=algorithmName(algorithm),info={name};
    if(name.startsWith('EC')){
      if(!['P-256','P-384','P-521'].includes(algorithm.namedCurve))throw new DOMException('Unsupported curve','NotSupportedError');
      info.namedCurve=algorithm.namedCurve;
    }
    if(name.startsWith('RSA')){
      const hash=algorithmName(algorithm.hash);
      if(!['SHA-256','SHA-384','SHA-512'].includes(hash))throw new DOMException('Unsupported hash','NotSupportedError');
      info.hash=Object.freeze({name:hash});
      info.publicExponent=new Uint8Array([1,0,1]);
    }
    return info;
  }
  function permitted(info,type){
    const derive=info.name==='ECDH'||info.name==='X25519';
    return type==='private'?(derive?['deriveBits','deriveKey']:['sign']):(derive?[]:['verify']);
  }
  function makeKey(info,type,bytes,extractable,usages){
    const allowed=permitted(info,type);
    if((type==='private'&&!usages.length)||usages.some(u=>!allowed.includes(u))) throw new DOMException('Invalid usages','SyntaxError');
    const key=Object.freeze(Object.assign(Object.create(CryptoKey.prototype),{algorithm:Object.freeze(info),type,extractable:!!extractable,usages:Object.freeze(usages)}));
    material.set(key,bytes);
    return key;
  }
  function derive(algorithm,key,length,usage){
    const secret=useKey(key,algorithm,usage),peer=algorithm.public;
    if(!material.has(peer)||peer.type!=='public'||peer.algorithm.name!==key.algorithm.name||peer.algorithm.namedCurve!==key.algorithm.namedCurve)
      throw new DOMException('Invalid public key','InvalidAccessError');
    const bytes=native('derive',key.algorithm,secret,undefined,material.get(peer));
    length??=bytes.length*8;
    if(!Number.isInteger(length)||length<0||length>bytes.length*8) throw new DOMException('Invalid length','OperationError');
    const out=bytes.slice(0,Math.ceil(length/8));
    if(length%8)out[out.length-1]&=255<<(8-length%8);
    return out.buffer;
  }
  class SubtleCrypto {
    async deriveBits(algorithm,key,length=null){return derive(algorithm,key,length,'deriveBits');}
    async deriveKey(algorithm,key,target,extractable,usages){
      return this.importKey('raw',derive(algorithm,key,target.length,'deriveKey'),target,extractable,usages);
    }
    async importKey(format,data,algorithm,extractable,usages) {
      const name=algorithmName(algorithm), hash=algorithmName(algorithm.hash);
      if(asymmetric.has(name)&&['pkcs8','spki'].includes(format)){
        const info=keyInfo(algorithm),bytes=new Uint8Array(buffer(data)),privateKey=format==='pkcs8';
        const pub=privateKey?native('public',info,bytes):bytes;
        const meta=native('validate',info,pub);
        if(name.startsWith('RSA'))info.modulusLength=new DataView(meta.buffer).getUint32(0);
        return makeKey(info,privateKey?'private':'public',bytes,extractable,Array.from(usages));
      }
      if(format!=='raw'||!(name==='AES-GCM'||(name==='HMAC'&&['SHA-256','SHA-384','SHA-512'].includes(hash))))
        throw new DOMException('Unsupported key format or algorithm','NotSupportedError');
      const allowed=name==='AES-GCM'?['encrypt','decrypt']:['sign','verify'];
      usages=Array.from(usages);
      if(!usages.length||usages.some(u=>!allowed.includes(u))) throw new DOMException('Invalid usages','SyntaxError');
      const bytes=new Uint8Array(buffer(data)), length=bytes.length*8;
      if(!length || (name==='AES-GCM'&&![128,256].includes(length)) || (algorithm.length!==undefined&&algorithm.length!==length))
        throw new DOMException('Invalid key length','DataError');
      const info={name,length};
      if(name==='HMAC') info.hash=Object.freeze({name:hash});
      const key=Object.freeze(Object.assign(Object.create(CryptoKey.prototype),{algorithm:Object.freeze(info),type:'secret',extractable:!!extractable,usages:Object.freeze(usages)}));
      material.set(key,bytes);
      return key;
    }
    async generateKey(algorithm,extractable,usages){
      if(asymmetric.has(algorithmName(algorithm))){
        const info=keyInfo(algorithm);
        if(info.name.startsWith('RSA')){
          if(buffer(algorithm.publicExponent).join()!=='1,0,1')throw new DOMException('Unsupported exponent','NotSupportedError');
          info.modulusLength=algorithm.modulusLength;
        }
        usages=Array.from(usages);
        const priv=permitted(info,'private'),pub=permitted(info,'public');
        if(usages.some(u=>!priv.includes(u)&&!pub.includes(u)))throw new DOMException('Invalid usages','SyntaxError');
        const bytes=native('generate',info);
        return {privateKey:makeKey(info,'private',bytes,extractable,usages.filter(u=>priv.includes(u))),
          publicKey:makeKey(info,'public',native('public',info,bytes),true,usages.filter(u=>pub.includes(u)))};
      }
      const length=algorithm.length??(algorithmName(algorithm)==='HMAC'?(algorithmName(algorithm.hash)==='SHA-256'?512:1024):0);
      if(!Number.isInteger(length)||length<=0||length>524288||length%8) throw new DOMException('Invalid length','OperationError');
      return this.importKey('raw',random(new Uint8Array(length/8)),algorithm,extractable,usages);
    }
    async exportKey(format,key){
      if(!material.has(key)||!key.extractable) throw new DOMException('Key cannot be exported','InvalidAccessError');
      if(format!==({public:'spki',private:'pkcs8',secret:'raw'})[key.type]) throw new DOMException('Unsupported key format','NotSupportedError');
      return material.get(key).slice().buffer;
    }
    async encrypt(algorithm,key,data){return cipher('encrypt',algorithm,key,data);}
    async decrypt(algorithm,key,data){return cipher('decrypt',algorithm,key,data);}
    async sign(algorithm,key,data){
      if(asymmetric.has(algorithmName(algorithm)))return native('sign',key.algorithm,useKey(key,algorithm,'sign'),buffer(data),null,algorithm).buffer;
      return binary('sign',buffer(data),useKey(key,algorithm,'sign'),key.algorithm.hash.name).buffer;}
    async verify(algorithm,key,signature,data){
      if(asymmetric.has(algorithmName(algorithm)))return !!native('verify',key.algorithm,useKey(key,algorithm,'verify'),buffer(data),buffer(signature),algorithm)[0];
      return binary('verify',buffer(data),useKey(key,algorithm,'verify'),key.algorithm.hash.name,buffer(signature));}

    async digest(algorithm, data) {
      const name=String(algorithm?.name ?? algorithm).toUpperCase();
      if (!['SHA-1','SHA-256','SHA-384','SHA-512'].includes(name)) throw new DOMException('Unknown digest','NotSupportedError');
      if (data instanceof ArrayBuffer) data=new Uint8Array(data);
      if (!ArrayBuffer.isView(data)) throw new TypeError('Expected a buffer');
      return decode(binary(name,data)).buffer;
    }
  }
  return {SubtleCrypto,CryptoKey,instance:new SubtleCrypto()};
  })
