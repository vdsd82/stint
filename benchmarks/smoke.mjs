// Run against Stint directly. Neither client launches a browser.
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StdioClientTransport } from '@modelcontextprotocol/sdk/client/stdio.js';
import { StreamableHTTPClientTransport } from '@modelcontextprotocol/sdk/client/streamableHttp.js';
import selenium from 'selenium-webdriver';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { resolve } from 'node:path';
import { chromium } from 'playwright-core';
import puppeteer from 'puppeteer-core';

const bin = resolve(process.env.STINT || 'target/debug/stint');
const site = createServer(async (req, res) => {
  if (req.url === '/login') {
    let body = '';
    for await (const part of req) body += part;
    if (body === 'user=tea-fan&password=demo') res.setHeader('Set-Cookie', 'session=demo; HttpOnly');
    if (req.method === 'POST') { res.writeHead(302, {Location: '/account'}); return res.end(); }
    res.setHeader('Content-Type', 'text/html');
    return res.end('<title>Sign in</title><form method="post"><input name="user" required><input name="password" type="password"><button>Go</button></form>');
  }
  if (req.url === '/account') {
    res.setHeader('Content-Type', 'text/html');
    return res.end(`<title>${req.headers.cookie === 'session=demo' ? 'Account' : 'Signed out'}</title>`);
  }
  if (req.url === '/value.js') {
    res.setHeader('Content-Type', 'text/javascript');
    res.end('export const value = 42');
  } else {
    res.setHeader('Content-Type', 'text/html');
    res.end(`<title>Local test</title><h1>loading</h1><a href="/a">Test</a>
      <table><tr><td>test</td></tr></table><button id="btn">Go</button><input id="name">
      <script>document.querySelector('button').addEventListener('click',()=>document.title=document.querySelector('input').value)</script>
      <script type="module">import {value} from './value.js'; document.querySelector('h1').textContent='Answer '+value</script>`);
  }
});
site.listen(0, '127.0.0.1');
await once(site, 'listening');
const url = 'http://127.0.0.1:' + site.address().port + '/';
const server = spawn(bin, ['cdp', '--port', '0']);
const stderr = createInterface({input:server.stderr});
stderr.on('line', line => {if(process.env.STINT_CDP_TRACE) console.error(line)});
const api = spawn(bin,['serve','--port','0']);
const apiURL = once(createInterface({input:api.stderr}), 'line').then(([line])=>line.split(' ').at(-1));
const timeout = setTimeout(() => {server.kill();api.kill();process.exit(2)}, 45000);
try {
  const [line] = await once(stderr, 'line');
  const endpoint = 'http://' + new URL(line.split(' ').at(-1)).host;
  for(const name of ['playwright','puppeteer']){
    let browser;
    try {
      console.log('Testing',name);
      browser = name === 'playwright' ?
        await chromium.connectOverCDP(endpoint, {timeout:5000}) :
        await puppeteer.connect({browserURL:endpoint,protocolTimeout:5000});
      const context = name === 'playwright' ? await browser.newContext() : browser;
      const page = await context.newPage();
      const init=()=>{globalThis.started=true};
      if(name==='playwright') await page.addInitScript(init);
      else await page.evaluateOnNewDocument(init);
      const response = await page.goto(url, {timeout:5000});
      assert.equal(response?.status(),200);
      assert.equal(response.headers()['content-type'],'text/html');
      assert.match(await response.text(),/<h1>loading<\/h1>/);
      assert.equal(await page.evaluate(()=>globalThis.started),true);
      assert.equal(await page.title(),'Local test');
      assert.equal(await page.evaluate(sel => document.querySelector(sel).textContent, 'h1'),'Answer 42');
      assert.deepEqual(await page.evaluate(async x => ({n:await Promise.resolve(x+1)}),41), {n:42});
      const handle=await page.evaluateHandle(()=>({answer:42}));
      assert.equal(await page.evaluate(obj=>obj.answer,handle),42);
      await handle.dispose();
      assert.match(await page.content(), /Answer 42/);
      if(name==='playwright') assert.equal(await page.locator('h1').textContent({timeout:2000}),'Answer 42');
      else assert.equal(await page.$eval('h1', el=>el.textContent),'Answer 42');
      if (name==='puppeteer') {
        const data=await page.screenshot();
        assert.equal(Buffer.from(data).subarray(1,4).toString(),'PNG');
      }
      await page.click('#name',{timeout:2000});
      await page.keyboard.type('typed');
      await page.click('#btn',{timeout:2000});
      assert.equal(await page.title(),'typed');
      const peer = name === 'playwright' ? await page.context().newPage() : await browser.newPage();
      await page.evaluate(()=>{localStorage.shared='yes';sessionStorage.tab='first'});
      await peer.goto(url,{timeout:5000});
      assert.equal(await peer.evaluate(()=>localStorage.shared),'yes');
      assert.equal(await peer.evaluate(()=>sessionStorage.getItem('tab')),null);
      await peer.close();
      assert.equal(await page.evaluate(()=>sessionStorage.tab),'first');
      await page.goto(url+'login',{timeout:5000});
      for (const [field,value] of [['user','tea-fan'],['password','demo']]) {
        if (name==='playwright') await page.fill(`[name=${field}]`,value,{timeout:2000});
        else await page.type(`[name=${field}]`,value);
      }
      if (name==='playwright') { await page.click('button',{timeout:2000}); await page.waitForURL('**/account',{timeout:5000}); }
      else await Promise.all([page.waitForNavigation({timeout:5000}),page.click('button')]);
      assert.equal(await page.title(),'Account');
      await page.close();
      console.log(name,'passed');
    } catch(err) {
      console.error(err);
      process.exitCode=1;
    } finally {
      if (browser) await (name==='playwright'?browser.close():browser.disconnect());
    }
  }
  const client = new Client({name:'stint-test',version:'1'});
  try {
    await client.connect(new StdioClientTransport({command:bin,args:['mcp'],env:Object.fromEntries(['STINT_RENDER_PYTHON','STINT_CSS_CHROME','STINT_PLAYWRIGHT','PATH'].filter(k=>process.env[k]).map(k=>[k,process.env[k]]))}));
    const empty=await client.callTool({name:'read',arguments:{}});
    assert.equal(empty.isError,true);
    const names=(await client.listTools()).tools.map(t=>t.name);
    assert.ok(names.includes('navigate') && names.includes('read'));
    async function call(name,args={}) {
      const result=await client.callTool({name,arguments:args});
      assert.equal(result.isError,false,result.content[0].text);
      return result.content[0].text;
    }
    assert.equal(await call('fetch',{url,selector:'h1'}),'["Answer 42"]');
    assert.equal(JSON.parse(await call('read',{format:'links'}))[0].href,url+'a');
    assert.match(await call('read',{format:'markdown'}),/# Answer 42/);
    assert.deepEqual(JSON.parse(await call('read',{format:'tables'})),[[['test']]]);
    assert.equal(JSON.parse(await call('read',{format:'metadata'})).title,'Local test');
    await call('fill',{selector:'#name',value:'changed'});
    await call('click',{selector:'#btn'});
    assert.equal(await call('evaluate',{script:'document.title'}),'"changed"');
    {
      const snap=await client.callTool({name:'screenshot',arguments:{}});
      assert.equal(snap.content[0].type,'image');
      const png=Buffer.from(snap.content[0].data,'base64');
      assert.equal(png.readUInt32BE(16),1280);
      assert.equal(png.readUInt32BE(20),720);
    }
    console.log('MCP passed');
  } finally { await client.close() }
  const httpClient = new Client({name:'stint-http-test',version:'1'});
  const transport = new StreamableHTTPClientTransport(new URL((await apiURL)+'/mcp'));
  try {
    await httpClient.connect(transport);
    const result=await httpClient.callTool({name:'fetch',arguments:{url,selector:'h1'}});
    assert.equal(result.content[0].text,'["Answer 42"]');
    await transport.terminateSession();
    console.log('MCP HTTP passed');
  } finally { await httpClient.close(); }
  const driver = await new selenium.Builder().usingServer(await apiURL).forBrowser("stint").build();
  try {
    await driver.get(url);
    assert.equal(await driver.getTitle(),'Local test');
    const title=await driver.findElement(selenium.By.css('h1'));
    assert.equal(await title.getText(),'Answer 42');
    assert.equal(await driver.executeScript('return arguments[0].textContent',title),'Answer 42');
    await driver.findElement(selenium.By.css('input')).sendKeys('Selenium');
    await driver.findElement(selenium.By.css('button')).click();
    assert.equal(await driver.getTitle(),'Selenium');
    await driver.get(url+'login');
    await driver.findElement(selenium.By.css('[name=user]')).sendKeys('tea-fan');
    await driver.findElement(selenium.By.css('[name=password]')).sendKeys('demo',selenium.Key.RETURN);
    assert.equal(await driver.getTitle(),'Account');
    console.log('Selenium passed');
  } finally { await driver.quit(); }
  {
    const base=(await apiURL)+'/v1/';
    async function post(route,body,status=200){
      const response=await fetch(base+route,{method:'POST',body:JSON.stringify(body)});
      const value=await response.json();
      assert.equal(response.status,status,JSON.stringify(value).slice(0,300));
      return value;
    }
    const health=await (await fetch(base+'health')).json();
    assert.ok(health.formats.includes('jsonld'));
    const {data}=await post('scrape',{url,formats:['markdown','html','links','tables','metadata','snapshot','headings','map','article','images','jsonld']});
    assert.match(data.markdown,/# Answer 42/);
    assert.equal(data.headings[0].text,'Answer 42');
    assert.equal(data.snapshot.nodes[0].role,'heading');
    assert.deepEqual(data.tables,[[['test']]]);
    assert.equal(data.metadata.title,'Local test');
    assert.deepEqual(data.map,[url+'a']);
    assert.match(data.article.text,/Answer 42/);
    assert.deepEqual(data.images,[]);
    assert.deepEqual(data.jsonld,[]);
    const fields={title:{selector:'h1'},href:{selector:'a',attribute:'href'},missing:{selector:'figure'},rows:{selector:'td',all:true}};
    const extracted=await post('extract',{url,fields});
    assert.deepEqual(extracted.data.fields,{title:'Answer 42',href:'/a',missing:null,rows:['test']});
    const rows=await post('extract',{url,rows:'tr',fields:{value:{selector:'td'}}});
    assert.deepEqual(rows.data.fields,[{value:'test'}]);
    const batch=await post('batch/scrape',{urls:[url,'file:///invalid',url+'login'],formats:['metadata']});
    assert.equal(batch.results[0].data.metadata.title,'Local test');
    assert.ok(batch.results[1].error);
    assert.equal(batch.results[2].data.metadata.title,'Sign in');
    const {session}=await post('sessions',{});
    await post('scrape',{url,session,formats:['text']});
    const next=await post('scrape',{session,formats:['metadata'],previous:{metadata:data.metadata},actions:[
      {name:'fill',arguments:{selector:'#name',value:'Red'}},
      {name:'click',arguments:{selector:'#btn'}},
      {name:'wait_for',arguments:{selector:'h1',text:'Answer',timeout:100}},
    ]});
    assert.equal(next.data.metadata.title,'Red');
    assert.deepEqual(next.changed,['metadata']);
    const stable=await post('scrape',{session,formats:['metadata'],previous:next.data});
    assert.deepEqual(stable.changed,[]);
    assert.equal((await fetch(base+'sessions/'+session,{method:'DELETE'})).status,204);
    await post('scrape',{session},400);
    await post('scrape',{url,formats:['unknown']},400);
    await post('scrape',{url,actions:[{name:'evaluate'}]},400);
    await post('batch/scrape',{urls:Array(21).fill(url)},400);
    await post('content',{url,viewport:[0,10]},400);
    for(const [route,format,signature] of [['screenshot','png','PNG'],['pdf','pdf','%PDF']]){
      const page=await post(route,{url,viewport:[640,480]});
      assert.ok(Buffer.from(page.data[format],'base64').subarray(0,8).includes(signature));
    }
    const html='<title>Shop</title><article><h1>Tea</h1><p>Oolong</p></article>'+
      '<script>document.title="Executed"</script><script type="application/ld+json">'+
      '{"@graph":[{"@type":"Product","name":"Oolong"}]}</script>';
    const parsed=await post('parse',{html,formats:['text','markdown','article','metadata','products','jsonld'],fields:{tea:{selector:'p'}}});
    assert.equal(parsed.data.metadata.title,'Shop');
    assert.equal(parsed.data.fields.tea,'Oolong');
    assert.equal(parsed.data.products[0].name,'Oolong');
    assert.match(parsed.data.markdown,/# Tea/);
    assert.match(parsed.data.text,/Oolong/);
    assert.equal(parsed.data.article.title,'Tea');
    await post('parse',{url,html},400);
    console.log('Versioned API passed');
  }
  const response=await fetch((await apiURL)+'/fetch',{method:'POST',body:JSON.stringify({url,format:'text'})});
  assert.match((await response.json()).content,/Answer 42/);
  const rejected=await fetch((await apiURL)+'/fetch',{method:'POST',headers:{Origin:'https://example.org'},body:'{}'});
  assert.equal(rejected.status,403);
  console.log('HTTP extraction and Origin check passed');
  {
    const dir = mkdtempSync(tmpdir()+'/stint-');
    try {
      for (const [cmd,signature] of [['pdf','%PDF'],['screenshot','PNG']]) {
        const file=dir+'/'+cmd;
        await promisify(execFile)(bin,[cmd,url,'-o',file],{timeout:15000});
        assert.ok(readFileSync(file).subarray(0,8).includes(signature));
      }
      await promisify(execFile)(bin,['screenshot',url,'--format','jpeg','-o',dir+'/jpeg'],{timeout:15000});
      assert.equal(readFileSync(dir+'/jpeg').readUInt16BE(),0xffd8);
      console.log('PDF, PNG and JPEG passed');
    } finally {rmSync(dir,{recursive:true,force:true});}
  }
} finally {
  api.kill();
  clearTimeout(timeout);
  site.close();
  server.kill();
}
