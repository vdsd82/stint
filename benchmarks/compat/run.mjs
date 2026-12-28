// No external URLs, page recordings or private credentials.
import {createServer} from 'node:http';
import {once} from 'node:events';
import {execFile, execFileSync} from 'node:child_process';
import {mkdir, readFile, writeFile} from 'node:fs/promises';
import {isDeepStrictEqual, parseArgs, promisify} from 'node:util';
import {resolve} from 'node:path';
import {createHash} from 'node:crypto';
import cases, {html} from './cases.mjs';

const {values: args} = parseArgs({options:{
  bin:{type:'string',default:'target/debug/stint'},
  out:{type:'string',default:'benchmarks/results/compat'},
  chrome:{type:'boolean'}, baseline:{type:'string'}, strict:{type:'boolean'},
  repeat:{type:'string',default:'1'},
}});
const repeat = Number(args.repeat);
if (!Number.isInteger(repeat) || repeat<1 || repeat>20) throw Error('Use --repeat 1..20');
const digest = data => createHash('sha256').update(data).digest('hex');
const suite = digest(JSON.stringify([html,cases]));
const baseline = args.baseline && JSON.parse(await readFile(args.baseline,'utf8'));
if (baseline && (suite!==baseline.suite || baseline.rows?.length!==cases.length))
  throw Error('Baseline has a different fixture suite. Review and regenerate it.');
const bin = resolve(args.bin);
const report = {
  suite, date:new Date().toISOString(), platform:process.platform+' '+process.arch,
  version:execFileSync(bin,['--version'],{encoding:'utf8'}).trim(),
  binary:digest(await readFile(bin)), revision:process.env.GITHUB_SHA || null,
  repeat, baseline:baseline?.date, rows:[],
};
const server = createServer((req,res)=>{
  res.setHeader('Content-Type','text/html; charset=utf-8');
  res.end(html);
});
server.listen(0,'127.0.0.1');
await once(server,'listening');
const url = 'http://127.0.0.1:'+server.address().port+'/';
const exec = promisify(execFile);
async function stint(source) {
  try {
    const result = await exec(bin,['eval',url,'--script',source],{timeout:8000,killSignal:'SIGKILL'});
    return JSON.parse(result.stdout);
  } catch (e) {
    if (e.code==='ENOENT' || e.code==='EACCES') throw e;
    return {error:(e.stderr || e.message).split('\n')[0].replaceAll(url,'<fixture>/').slice(0,300)};
  }
}
let browser;
try {
  if (args.chrome) {
    const {chromium} = await import('playwright-core');
    browser = await chromium.launch({channel:'chrome'});
    report.chrome = browser.version();
  }
  for (const [i,test] of cases.entries()) {
    const samples=[];
    for(let n=0;n<repeat;n++){
      const start=performance.now();
      const actual=await stint(test.source);
      samples.push({actual,ms:Math.round((performance.now()-start)*10)/10,pass:isDeepStrictEqual(actual,test.expected)});
    }
    const pass=samples.every(s=>s.pass);
    const row={...test,samples,pass,flaky:!pass && samples.some(s=>s.pass)};
    if (baseline) {
      const previous=baseline.rows[i];
      if(previous.name!==test.name || typeof previous.pass!=='boolean') throw Error('Invalid baseline row '+i);
      row.change=previous.pass===pass?'same':pass?'fixed':'regressed';
    }
    if(browser) {
      const page=await browser.newPage();
      try {
        await page.goto(url,{timeout:8000});
        try {
          row.chrome=await page.evaluate(test.source);
        } catch(e) {
          row.chrome={error:e.message.split('\n')[0].slice(0,300)};
        }
        row.referencePass=isDeepStrictEqual(row.chrome,test.expected);
      } finally {await page.close()}
    }
    report.rows.push(row);
  }
} finally {
  server.close();
  await browser?.close();
}
const count=pred=>report.rows.filter(pred).length;
const passed=count(r=>r.pass), regressed=count(r=>r.change==='regressed');
const invalid=count(r=>r.referencePass===false);
const summary=`${passed}/${cases.length} passed · ${count(r=>r.flaky)} unstable · ${regressed} regressed · ${count(r=>r.change==='fixed')} fixed`;
console.log(summary);
const template=await readFile(new URL('./report.html',import.meta.url),'utf8');
const raw=JSON.stringify(report,null,2);
await mkdir(args.out,{recursive:true});
await writeFile(resolve(args.out,'results.json'),raw+'\n');
await writeFile(resolve(args.out,'index.html'),template.replace('/*RESULTS*/',()=>raw.replaceAll('<','\\u003c')));
const md=['## Stint compatibility',summary,report.chrome ? 'Chrome '+report.chrome+' · '+invalid+' reference mismatches' : 'Chrome reference skipped','',report.version+' · '+report.platform+' · '+report.date,'',
  '| Group | Check | Result | Change |','|---|---|---|---|',
  ...report.rows.map(r=>`| ${r.category} | ${r.name} | ${r.pass?'Pass':r.flaky?'Unstable':'Fail'} | ${r.change||'—'} |`)];
await writeFile(resolve(args.out,'summary.md'),md.join('\n')+'\n');
if(invalid)console.error(invalid+' Chrome reference mismatches');
if(regressed || invalid || !passed || (args.strict && passed!==cases.length)) process.exitCode=1;
