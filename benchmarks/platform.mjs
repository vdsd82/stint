// End-to-end checks against the Stint CDP endpoint and a separate Chrome.
// All fixtures, HTTP requests and WebSocket servers live on loopback.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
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
