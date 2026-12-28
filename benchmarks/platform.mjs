// End-to-end checks against the Stint CDP endpoint and a separate Chrome.
// All fixtures, HTTP requests and WebSocket servers live on loopback.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {webcrypto} from 'node:crypto';
import {once} from 'node:events';
import {createServer} from 'node:http';
import {createInterface} from 'node:readline';
import {resolve} from 'node:path';
import {chromium} from 'playwright-core';
import {WebSocketServer} from 'ws';
import cases, {html} from './compat/cases.mjs';

const bin=resolve(process.env.STINT || 'target/debug/stint');
const listen=async server=>{
  server.listen(0,'127.0.0.1');
  await once(server,'listening');
  return 'http://127.0.0.1:'+server.address().port;
};
const foreign=createServer((req,res)=>{
  if(req.url==='/allowed')res.setHeader('Access-Control-Allow-Origin','*');
  res.end('other');
});
const other=await listen(foreign);
const pending=new Map();
const server=createServer(async (req,res)=>{
  const path=new URL(req.url,'http://localhost').pathname;
  const redirect=location=>{res.writeHead(302,{location});res.end();};
  if(path==='/redirect')return redirect('/value');
  if(path==='/blocked')return redirect(other+'/private');
  if(path==='/cors')return redirect(other+'/allowed');
  if(path==='/value')return res.end('done');
  if(path.startsWith('/chunks/')){
    const key=path.split('/').pop();
    pending.set(key,res);
    res.on('close',()=>pending.delete(key));
    res.write(Buffer.from([255,0]));
    setTimeout(()=>{if(!res.writableEnded)res.destroy();},4000).unref();
    return;
  }
  if(path.startsWith('/ack/')){
    pending.get(path.split('/').pop())?.end(Buffer.from([128]));
    return res.end('ok');
  }
  if(path==='/upload'){
    const chunks=[];
    for await(const chunk of req)chunks.push(chunk);
    const body=Buffer.concat(chunks);
    return res.end(String(body.includes('filename="data.bin"') && body.includes(Buffer.from([0,128,255]))));
  }
  res.setHeader('Content-Type','text/html');
  if(path==='/cases')return res.end(html);
  if(path==='/next')return res.end('<title>Arrived</title><p>Next</p>');
  res.end('<!doctype html><title>Platform</title><body style="margin:0"><a href="/next"><span>Next</span></a><form><input name="file" type="file"></form><canvas width="100" height="60"></canvas><div id="box"></div></body>');
});
const origin=await listen(server);
const sockets=[server,foreign].map(site=>{
  const ws=new WebSocketServer({server:site});
  ws.on('connection',(peer,req)=>{
    if(req.headers.origin!==origin)return peer.close(1008);
    peer.on('message',(data,binary)=>peer.send(data,{binary}));
  });
  return ws;
});
const child=spawn(bin,['cdp','--port','0'],{env:{...process.env,STINT_RENDER_RUST:'1',STINT_IDB_DIR:'',STINT_CSS_CHROME:undefined,STINT_RENDER_PYTHON:undefined}});
const timeout=setTimeout(()=>{child.kill();console.error('Platform suite exceeded its deadline');process.exit(2);},120000);
let failures=0;
async function exercise(browser,name){
  const ctx=await browser.newContext({viewport:{width:1280,height:720}});
  const page=await ctx.newPage();
  page.setDefaultTimeout(5000);
  let passed=0,total=0;
  async function check(title,run,expected){
    total++;
    let timer;
    try{
      const actual=await Promise.race([run(),new Promise((_,reject)=>{timer=setTimeout(()=>reject(Error('Timed out')),8500);})]);
      assert.deepEqual(actual,expected);
      passed++;
    }catch(e){
      failures++;
      console.error(name+' / '+title, e.message);
    }finally{clearTimeout(timer);}
  }
  const evaluate=(fn,arg)=>page.evaluate(fn,arg);
  for(const {name:title,source,expected} of cases)await check(title,async()=>{
    await page.goto(origin+'/cases');
    return evaluate(source);
  },expected);
  await page.goto(origin+'/');
  await check('grid and media cascade',()=>evaluate(()=>{
    const sheet=new CSSStyleSheet();
    sheet.replaceSync('@media screen and (min-width:600px){ #box {width:300px;display:grid;grid-template-columns:80px 1fr 2fr;gap:5px} }');
    document.adoptedStyleSheets=[sheet];
    const el=document.getElementById('box');
    el.innerHTML='<div></div><div></div><div></div>';
    const before=Array.from(el.children,c=>c.offsetWidth);
    sheet.replaceSync('#box {width:calc(300px + 20px);display:flex;padding:0 10px;box-sizing:border-box} #box>div{flex:1}');
    return [...before,getComputedStyle(el).width,el.firstChild.offsetWidth,matchMedia('print').matches];
  }),[80,70,140,'320px',100,false]);
  await check('canvas path, gradient, pixel readback, PNG',()=>evaluate(()=>{
    const canvas=document.querySelector('canvas'),c=canvas.getContext('2d');
    c.save();c.translate(15,15);c.fillStyle='red';c.beginPath();c.arc(0,0,10,0,Math.PI*2);c.fill();c.restore();
    const g=c.createLinearGradient(0,0,100,0);
    g.addColorStop(0,'red');g.addColorStop(1,'blue');c.fillStyle=g;c.fillRect(0,30,100,10);
    c.fillStyle='black';c.fillText('Hi',1,55);
    return [...c.getImageData(15,15,1,1).data,c.getImageData(98,31,1,1).data[2]>230,
      c.measureText('Hi').width>0,canvas.toDataURL().startsWith('data:image/png;base64,iVBOR')];
  }),[255,0,0,255,true,true,true]);
  await check('animation midpoint and cancellation',()=>evaluate(()=>{
    const el=document.querySelector('canvas');
    const a=el.animate({opacity:[0,1],width:['10px','90px']},{duration:1000,fill:'both'});
    a.pause();a.currentTime=250;
    const values=[getComputedStyle(el).opacity,getComputedStyle(el).width];
    a.cancel();return [...values,a.playState];
  }),['0.25','30px','idle']);
  await check('font readiness',()=>evaluate(async()=>{await document.fonts.ready;return document.fonts.check('12px sans-serif');}),true);
  await check('performance observer',()=>evaluate(()=>new Promise(resolve=>{
    const po=new PerformanceObserver(entries=>{po.disconnect();resolve(entries.getEntries()[0].name);});
    po.observe({type:'mark'});performance.mark('platform-ready');
  })),'platform-ready');
  await check('Web Crypto',()=>evaluate(async()=>{
    const {subtle}=crypto,data=new Uint8Array([0,128,255]),iv=crypto.getRandomValues(new Uint8Array(12));
    const aes=await subtle.generateKey({name:'AES-GCM',length:256},false,['encrypt','decrypt']);
    const opts={name:'AES-GCM',iv}, enc=await subtle.encrypt(opts,aes,data);
    const plain=await subtle.decrypt(opts,aes,enc);
    let refused=false;
    try{await subtle.exportKey('raw',aes);}catch(e){refused=e.name==='InvalidAccessError';}
    const key=await subtle.importKey('raw',data,{name:'HMAC',hash:'SHA-256'},true,['sign','verify']);
    const sig=await subtle.sign('HMAC',key,data);
    return [new Uint8Array(plain).join(),refused,await subtle.verify('HMAC',key,sig,data),
      (await subtle.digest('SHA-512',data)).byteLength,crypto.randomUUID().length];
  }),['0,128,255',true,true,64,36]);
  await check('database write and commit',()=>evaluate(()=>new Promise((ok,fail)=>{
    const open=indexedDB.open('birds',1);
    open.onupgradeneeded=()=>open.result.createObjectStore('notes',{keyPath:'id'}).createIndex('byName','name');
    open.onerror=()=>fail(open.error);
    open.onsuccess=()=>{
      const tx=open.result.transaction('notes','readwrite');
      tx.objectStore('notes').put({id:1,name:'stint'});
      tx.oncomplete=()=>{open.result.close();ok(true);};tx.onabort=()=>fail(tx.error);
    };
  })),true);
  await page.goto(origin+'/?again');
  await check('database survives navigation',()=>evaluate(()=>new Promise((ok,fail)=>{
    const open=indexedDB.open('birds');
    open.onerror=()=>fail(open.error);
    open.onsuccess=()=>{
      const db=open.result;
      if(!db.objectStoreNames.contains('notes'))return ok(null);
      const read=db.transaction('notes').objectStore('notes').index('byName').get('stint');
      read.onsuccess=()=>{db.close();ok(read.result?.id);};
    };
  })),1);
  await check('redirect modes and CORS',()=>evaluate(async()=>{
    const r=await fetch('/redirect'),manual=await fetch('/redirect',{redirect:'manual'});
    let blocked=false;try{await fetch('/blocked');}catch{blocked=true;}
    return [r.redirected,r.url.endsWith('/value'),await r.text(),manual.type,blocked,await (await fetch('/cors')).text()];
  }),[true,true,'done','opaqueredirect',true,'other']);
  await check('stream before EOF',()=>evaluate(async id=>{
    const reader=(await fetch('/chunks/'+id)).body.getReader();
    const {value}=await reader.read();
    await fetch('/ack/'+id);
    return [value.join(),(await reader.read()).value.join(),(await reader.read()).done];
  },name),['255,0','128',true]);
  await check('synchronous XHR',()=>evaluate(()=>{
    const x=new XMLHttpRequest();x.open('GET','/redirect',false);x.send();return [x.status,x.readyState,x.responseText];
  }),[200,4,'done']);
  for(const url of [origin,other])await check(url===origin?'same-origin socket':'cross-origin socket',()=>evaluate(endpoint=>new Promise((ok,fail)=>{
    const ws=new WebSocket(endpoint);ws.binaryType='arraybuffer';
    ws.onopen=()=>ws.send(new Uint8Array([0,128,255]));
    ws.onmessage=e=>{ok(new Uint8Array(e.data).join());ws.close();};
    ws.onerror=()=>fail(Error('socket error'));
  }),url.replace('http:','ws:')+'/echo'),'0,128,255');
  await check('Playwright file input',async()=>{
    await page.locator('input[type=file]').setInputFiles({name:'bird.txt',mimeType:'text/plain',buffer:Buffer.from('coast')});
    return evaluate(async()=>{const f=document.querySelector('input').files[0];return [f.name,await f.text()];});
  },['bird.txt','coast']);
  await check('Web Crypto typed array bounds',()=>evaluate(()=>{
    const data=new Uint8Array(24);
    crypto.getRandomValues(data.subarray(4,20));
    let quota;
    try{crypto.getRandomValues(new Uint8Array(65537));}catch(e){quota=e.name;}
    return [data.slice(0,4).some(Boolean),data.slice(4,20).some(Boolean),data.slice(20).some(Boolean),quota];
  }),[false,true,false,'QuotaExceededError']);
  await check('animation plays to completion',()=>evaluate(async()=>{
    const a=document.getElementById('box').animate([{opacity:0},{opacity:1}],{duration:30,fill:'forwards'});
    await a.finished;
    return [a.playState,getComputedStyle(document.getElementById('box')).opacity];
  }),['finished','1']);
  await check('database origin isolation',async()=>{
    const peer=await ctx.newPage();
    try {await peer.goto(other+'/');return await peer.evaluate(async()=>(await indexedDB.databases()).some(db=>db.name==='birds'));}
    finally {await peer.close();}
  },false);
  await check('file selection and binary upload',()=>evaluate(async()=>{
    const input=document.querySelector('input'),transfer=new DataTransfer();
    transfer.items.add(new File([new Uint8Array([0,128,255])],'data.bin'));
    input.files=transfer.files;
    const body=new FormData(input.form);
    return [input.files.item(0).name,body.get('file').size,await (await fetch('/upload',{method:'POST',body})).text()];
  }),['data.bin',3,'true']);
  for(const [title,style,items,expected] of [
    ['nested CSS math','width:400px',['width:clamp(50px, calc((100% - 20px) / 2), 210px);height:max(10px,min(30px,40px))'],[[0,0,190,30]]],
    ['flex wrap and alignment','display:flex;width:220px;height:100px;gap:10px;flex-wrap:wrap;justify-content:space-between;align-content:center',
      Array(3).fill('width:100px;height:20px'),[[0,25,100,20],[120,25,100,20],[0,55,100,20]]],
    ['reverse flex column','display:flex;flex-direction:column-reverse;width:100px;height:100px;gap:5px;align-items:center',
      ['width:20px;height:15px','width:40px;height:25px'],[[40,85,20,15],[30,55,40,25]]],
    ['grid spans and minmax','display:grid;width:320px;grid-template-columns:repeat(3,minmax(60px,1fr));grid-template-rows:40px 30px;gap:10px',
      ['grid-column:span 2','','grid-column:2 / 4'],[[0,0,210,40],[220,0,100,40],[110,50,210,30]]],
  ])await check(title,()=>evaluate(([style,items])=>{
    const parent=document.createElement('div');
    parent.setAttribute('style',style);
    const children=items.map(item=>{const el=document.createElement('div');el.setAttribute('style',item);parent.appendChild(el);return el;});
    document.body.appendChild(parent);
    try{
      const origin=parent.getBoundingClientRect();
      return children.map(el=>{const b=el.getBoundingClientRect();return [b.x-origin.x,b.y-origin.y,b.width,b.height].map(n=>Math.round(n*1000)/1000);});
    }finally{parent.remove();}
  },[style,items]),expected);
  await check('WebGL context, scissor, readback and errors',()=>evaluate(()=>{
    const c=document.createElement('canvas');c.width=c.height=4;
    const gl=c.getContext('webgl',{preserveDrawingBuffer:true}),pixels=new Uint8Array(8);
    gl.clearColor(0,0,1,1);gl.clear(gl.COLOR_BUFFER_BIT);
    gl.enable(gl.SCISSOR_TEST);gl.scissor(0,0,1,1);
    gl.clearColor(1,0,0,1);gl.clear(gl.COLOR_BUFFER_BIT);
    gl.readPixels(0,0,1,2,gl.RGBA,gl.UNSIGNED_BYTE,pixels);
    gl.viewport(0,0,-1,4);
    return [c.getContext('2d')===null,c.getContext('webgl')===gl,pixels.join(),gl.getError(),gl.getError(),c.toDataURL().startsWith('data:image/png')];
  }),[true,true,'255,0,0,255,0,0,255,255',1281,0,true]);
  await check('WebGL buffered triangle and shader failure',()=>evaluate(()=>{
    const c=document.createElement('canvas');c.width=c.height=16;
    const g=c.getContext('webgl',{antialias:false}),p=g.createProgram();
    function compile(type,src){
      const shader=g.createShader(type);g.shaderSource(shader,src);g.compileShader(shader);
      return shader;
    }
    g.attachShader(p,compile(g.VERTEX_SHADER,'attribute vec2 pos; void main(){gl_Position=vec4(pos,0.0,1.0);}'));
    g.attachShader(p,compile(g.FRAGMENT_SHADER,'precision mediump float; uniform vec4 tint; void main(){gl_FragColor=tint;}'));
    g.linkProgram(p);
    if(!g.getProgramParameter(p,g.LINK_STATUS))throw Error(g.getProgramInfoLog(p));
    g.useProgram(p);
    g.uniform4f(g.getUniformLocation(p,'tint'),0,1,0,1);
    g.bindBuffer(g.ARRAY_BUFFER,g.createBuffer());
    g.bufferData(g.ARRAY_BUFFER,new Float32Array([-1,-1,1,-1,0,1]),g.STATIC_DRAW);
    const loc=g.getAttribLocation(p,'pos');
    g.enableVertexAttribArray(loc);g.vertexAttribPointer(loc,2,g.FLOAT,false,0,0);
    g.drawArrays(g.TRIANGLES,0,3);
    const pixel=new Uint8Array(4);
    g.readPixels(8,8,1,1,g.RGBA,g.UNSIGNED_BYTE,pixel);
    return [pixel.join(),g.getError(),g.getShaderParameter(compile(g.FRAGMENT_SHADER,'invalid'),g.COMPILE_STATUS)];
  }),['0,255,0,255',0,false]);
  await check('compound IndexedDB keys, multiEntry, cursor update and delete',()=>evaluate(()=>new Promise((resolve,reject)=>{
    const open=indexedDB.open('catalog',1);
    open.onerror=()=>reject(open.error);
    open.onupgradeneeded=()=>{
      const store=open.result.createObjectStore('books',{keyPath:['series','id']});
      store.createIndex('tags','tags',{multiEntry:true});
      store.createIndex('edition',['series','title'],{unique:true});
      for(const id of [3,1,2])store.add({series:'a',id,title:'vol'+id,tags:id===2?['red','red']:['red','blue']});
    };
    open.onsuccess=()=>{
      const db=open.result,tx=db.transaction('books','readwrite'),store=tx.objectStore('books'),seen=[];
      tx.onabort=()=>reject(tx.error);
      const index=store.index('tags').openKeyCursor(null,'prevunique');
      index.onsuccess=()=>{const c=index.result;if(c){seen.push(c.key+c.primaryKey[1]);c.continue();}else mutate();};
      function mutate(){
        const q=store.openCursor(IDBKeyRange.bound(['a',1],['a',3]));
        q.onsuccess=()=>{
          const c=q.result;if(!c)return;
          if(c.value.id===1){c.update({...c.value,title:'revised'});c.advance(2);}
          else {c.delete();c.continue();}
        };
      }
      tx.oncomplete=()=>{
        const read=db.transaction('books').objectStore('books');
        const count=read.index('tags').count('red'),key=read.index('edition').getKey(['a','revised']),rows=read.getAll();
        rows.onsuccess=()=>{db.close();resolve([seen,count.result,key.result,rows.result.map(r=>r.id)]);};
      };
    };
  })),[['red1','blue1'],2,['a',1],[1,2]]);
  await check('IndexedDB date and binary ordering',()=>evaluate(()=>[
    indexedDB.cmp(new Date(1),new Date(2)),indexedDB.cmp(new Uint8Array([0,255]),new Uint8Array([1])),
    indexedDB.cmp(['a',new Date(3)],['a',new Date(3)]),indexedDB.cmp('s',new Uint8Array([0]))
  ]),[-1,-1,0,-1]);
  for(const algorithm of [{name:'ECDSA',namedCurve:'P-256',hash:'SHA-256'},{name:'Ed25519'},
    ...['RSA-PSS','RSASSA-PKCS1-v1_5'].map(name=>({name,modulusLength:2048,hash:'SHA-256',saltLength:32}))]){
    await check(algorithm.name+' DER roundtrip, sign and verify',()=>evaluate(async alg=>{
      if(alg.modulusLength)alg.publicExponent=new Uint8Array([1,0,1]);
      const s=crypto.subtle,pair=await s.generateKey(alg,true,['sign','verify']),data=new Uint8Array([0,255,2]);
      const priv=await s.importKey('pkcs8',await s.exportKey('pkcs8',pair.privateKey),alg,false,['sign']);
      const pub=await s.importKey('spki',await s.exportKey('spki',pair.publicKey),alg,true,['verify']);
      const sig=await s.sign(alg,priv,data),ok=await s.verify(alg,pub,sig,data);
      data[0]=1;
      let error;
      try{await s.exportKey('pkcs8',priv);}catch(e){error=e.name;}
      return [ok,await s.verify(alg,pub,sig,data),error];
    },algorithm),[true,false,'InvalidAccessError']);
  }
  for(const alg of [{name:'ECDH',namedCurve:'P-256'},{name:'X25519'}])
    await check(alg.name+' shared secret agreement',()=>evaluate(async alg=>{
      const s=crypto.subtle,generate=()=>s.generateKey(alg,false,['deriveBits']);
      const a=await generate(),b=await generate();
      const bits=async(a,b)=>new Uint8Array(await s.deriveBits({...alg,public:b.publicKey},a.privateKey,256));
      const left=await bits(a,b),right=await bits(b,a);
      return [left.length,left.some(Boolean),left.join()===right.join()];
    },alg),[32,true,true]);
  await check('ECDSA P-384 interoperates with Node Web Crypto',async()=>{
    const alg={name:'ECDSA',hash:'SHA-384',namedCurve:'P-384'};
    const {spki,signature}=await evaluate(async algorithm=>{
      const s=crypto.subtle,pair=await s.generateKey(algorithm,false,['sign','verify']);
      return {spki:Array.from(new Uint8Array(await s.exportKey('spki',pair.publicKey))),
        signature:Array.from(new Uint8Array(await s.sign(algorithm,pair.privateKey,new Uint8Array([42]))))};
    },alg);
    const publicKey=await webcrypto.subtle.importKey('spki',Uint8Array.from(spki),alg,false,['verify']);
    return webcrypto.subtle.verify(alg,publicKey,Uint8Array.from(signature),new Uint8Array([42]));
  },true);
  await check('ECDH derives an AES-GCM key',()=>evaluate(async()=>{
    const s=crypto.subtle,alg={name:'ECDH',namedCurve:'P-256'},gen=()=>s.generateKey(alg,false,['deriveKey']);
    const a=await gen(),b=await gen();
    const derive=(a,b,usage)=>s.deriveKey({...alg,public:b.publicKey},a.privateKey,{name:'AES-GCM',length:128},false,[usage]);
    const params={name:'AES-GCM',iv:crypto.getRandomValues(new Uint8Array(12))};
    const encrypted=await s.encrypt(params,await derive(a,b,'encrypt'),new Uint8Array([3,5,7]));
    return new Uint8Array(await s.decrypt(params,await derive(b,a,'decrypt'),encrypted)).join();
  }),'3,5,7');
  await check('unique multiEntry conflict rolls back the transaction',()=>evaluate(()=>new Promise((resolve,reject)=>{
    const req=indexedDB.open('unique-tags',1);
    req.onerror=()=>reject(req.error);
    req.onupgradeneeded=()=>req.result.createObjectStore('items').createIndex('tags','tags',{multiEntry:true,unique:true});
    req.onsuccess=()=>{
      const db=req.result,tx=db.transaction('items','readwrite'),store=tx.objectStore('items');
      tx.oncomplete=()=>reject(Error('Duplicate entry committed'));
      tx.onabort=()=>{
        const count=db.transaction('items').objectStore('items').count();
        count.onsuccess=()=>{db.close();resolve([tx.error.name,count.result]);};
      };
      store.add({tags:['first','shared']},1);
      store.add({tags:['shared','last']},2);
    };
  })),['ConstraintError',0]);
  await check('PNG screenshot',async()=>Buffer.from(await page.screenshot()).subarray(1,4).toString(),'PNG');
  await check('preventDefault cancels a link',async()=>{
    await evaluate(()=>document.querySelector('a').addEventListener('click',e=>e.preventDefault(),{once:true}));
    await page.click('a span');
    return page.title();
  },'Platform');
  await check('link navigation',async()=>{
    await page.click('a span');
    await page.waitForURL('**/next');
    return page.title();
  },'Arrived');
  console.log(name+' via Playwright: '+passed+'/'+total+' passed');
  await ctx.close();
}
try{
  const [line]=await once(createInterface({input:child.stderr}),'line');
  const endpoint='http://'+new URL(line.split(' ').at(-1)).host;
  const stint=await chromium.connectOverCDP(endpoint,{timeout:5000});
  try{await exercise(stint,'Stint');}finally{await stint.close();}
  const chrome=await chromium.launch(process.env.CHROME?{executablePath:process.env.CHROME}:{channel:'chrome'});
  try{await exercise(chrome,'Chrome');}finally{await chrome.close();}
  if(failures)process.exitCode=1;
}finally{
  child.kill();
  for(const ws of sockets){for(const peer of ws.clients)peer.terminate();ws.close();}
  for(const site of [foreign,server]){site.close();site.closeAllConnections();}
  clearTimeout(timeout);
}
