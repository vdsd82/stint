// Self-contained checks, each in a fresh document on the same loopback server.
// Keep expected values independent of either implementation.
export const html = `<!doctype html><html lang="en"><title>Field notes</title>
<main id="notes"><h1>Shorebirds</h1><ul><li data-id="1">Stint</li><li>Avocet</li></ul>
<a href="/species?id=7#notes">Species</a><button>Save</button>
<form><input name="region" value="coast"><input type="checkbox" checked></form></main></html>`;

const cases = [];
function group(category, checks) {
  for (const [name, source, expected] of checks)
    cases.push({category, name, source: `(() => { ${source} })()`, expected});
}
group('DOM', [
  ['Title', 'return document.title', 'Field notes'],
  ['Child selectors', "return document.querySelectorAll('main > ul > li').length", 2],
  ['Adjacent sibling', "return document.querySelector('li + li').textContent", 'Avocet'],
  ['Closest ancestor', "return document.querySelector('li').closest('main').id", 'notes'],
  ['Dataset', "return document.querySelector('li').dataset.id", '1'],
  ['Class tokens', "const n=document.body; n.classList.add('a','b'); n.classList.toggle('a'); return n.className", 'b'],
  ['Deep clone', "return document.querySelector('ul').cloneNode(true).children.length", 2],
  ['Template content', "const t=document.createElement('template');t.innerHTML='<b>bird</b>';return t.content.firstChild.textContent", 'bird'],
  ['HTML parsing', "return new DOMParser().parseFromString('<p>sand</p>','text/html').body.textContent", 'sand'],
  ['Document fragments', "const f=document.createDocumentFragment();f.append('a','b');return f.textContent", 'ab'],
  ['Text replacement', "const n=document.querySelector('ul');n.textContent='shore';return n.children.length", 0],
  ['Mutation records', "const m=new MutationObserver(()=>{});m.observe(document.body,{attributes:true});document.body.id='b';return m.takeRecords().length",1],
]);
group('Forms and events', [
  ['Input default', "return document.querySelector('input').value",'coast'],
  ['Checked state', "return document.querySelector('[checked]').checked",true],
  ['Form fields', "return new FormData(document.querySelector('form')).get('region')",'coast'],
  ['Click bubbles', "let count=0;document.body.addEventListener('click',()=>count++);document.querySelector('button').click();return count",1],
  ['One-shot listener', "let n=0;document.addEventListener('x',()=>n++,{once:true});for(let i=0;i<2;i++)document.dispatchEvent(new Event('x'));return n",1],
  ['Custom detail', "return new CustomEvent('x',{detail:42}).detail",42],
  ['Cancelable event', "const e=new Event('x',{cancelable:true});e.preventDefault();return e.defaultPrevented",true],
  ['Keyboard event', "return new KeyboardEvent('keydown',{key:'Enter'}).key",'Enter'],
]);
group('URLs and navigation', [
  ['Relative URL', "return new URL('../birds',document.URL).pathname",'/birds'],
  ['Anchor pathname', "return document.querySelector('a').pathname",'/species'],
  ['Anchor fragment', "return document.querySelector('a').hash",'#notes'],
  ['Repeated query keys', "return new URLSearchParams('x=a&x=b').getAll('x')",['a','b']],
  ['Push state', "history.pushState({},'', '/coast');return location.pathname",'/coast'],
  ['Location protocol', 'return location.protocol','http:'],
]);
group('Web platform', [
  ['UTF-8 round trip', "return new TextDecoder().decode(new TextEncoder().encode('潮'))",'潮'],
  ['Base64', "return atob(btoa('stint'))",'stint'],
  ['Structured clone', "const a={v:[1]};const b=structuredClone(a);b.v.push(2);return a.v.length",1],
  ['Blob size', "return new Blob(['sand']).size",4],
  ['Storage round trip', "localStorage.setItem('bird','stint');return localStorage.getItem('bird')",'stint'],
  ['CSS escaping', "return CSS.escape('a b')",'a\\ b'],
  ['Shadow root', "const n=document.createElement('div');n.attachShadow({mode:'open'}).innerHTML='<span>sand</span>';return n.shadowRoot.textContent",'sand'],
  ['Range selection', "const r=document.createRange();r.selectNodeContents(document.querySelector('h1'));return r.toString()",'Shorebirds'],
]);
export default cases;
