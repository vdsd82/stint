// Symmetric operations and digests are dispatched to ring.
((binary,decode,random) => {
  'use strict';
  const material=new WeakMap();

  const algorithmName=value=>String(value?.name??value).toUpperCase();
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
  class SubtleCrypto {
    async importKey(format,data,algorithm,extractable,usages) {
      const name=algorithmName(algorithm), hash=algorithmName(algorithm.hash);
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
      const length=algorithm.length??(algorithmName(algorithm)==='HMAC'?(algorithmName(algorithm.hash)==='SHA-256'?512:1024):0);
      if(!Number.isInteger(length)||length<=0||length>524288||length%8) throw new DOMException('Invalid length','OperationError');
      return this.importKey('raw',random(new Uint8Array(length/8)),algorithm,extractable,usages);
    }
    async exportKey(format,key){
      if(!material.has(key)||!key.extractable) throw new DOMException('Key cannot be exported','InvalidAccessError');
      if(format!=='raw') throw new DOMException('Expected raw format','NotSupportedError');
      return material.get(key).slice().buffer;
    }
    async encrypt(algorithm,key,data){return cipher('encrypt',algorithm,key,data);}
    async decrypt(algorithm,key,data){return cipher('decrypt',algorithm,key,data);}
    async sign(algorithm,key,data){return binary('sign',buffer(data),useKey(key,algorithm,'sign'),key.algorithm.hash.name).buffer;}
    async verify(algorithm,key,signature,data){return binary('verify',buffer(data),useKey(key,algorithm,'verify'),key.algorithm.hash.name,buffer(signature));}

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
