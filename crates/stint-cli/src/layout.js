// Installed only in controlled tabs. Compute boxes on demand so ordinary
// navigation and DOM reads do not pay for layout.
(() => {
  const px = (s, fallback, total) => {
    const n = parseFloat(s);
    return Number.isFinite(n) ? (s.endsWith('%') ? total*n/100 : n) : fallback;
  };
  function declarations(text) {
    const result = {};
    for (const pair of text.split(';')) {
      const at = pair.indexOf(':');
      if (at <= 0) continue;
      const name=pair.slice(0,at).trim();
      result[name.startsWith('--') ? name : name.toLowerCase()] = pair.slice(at+1).trim();
    }
    return result;
  }
  const version = globalThis.__stintVersion;
  delete globalThis.__stintVersion;
  let sheets = new Map(), sizes = new Map();
  // Boxes and rules are kept until the document or the viewport changes.
  let boxes = [], byElement = new Map(), state = '';
  // Rules by the id, class or tag their last part needs, so that an element
  // is only compared with those that could match it.
  let rules = new Map(), source = '';
  function addRule(order, text, rule) {
    const bare = text.replace(/\([^()]*(\([^()]*\)[^()]*)*\)/g, '');
    const parts = bare === text ? text.split(',') : [text];
    for (const part of parts) {
      const selector = part.trim();
      try { document.documentElement.matches(selector); } catch { continue; }
      const last = bare === text ? /[^\s>+~]*$/.exec(selector.replace(/\[[^\]]*\]/g, ''))[0].replace(/:.*$/, '') : '';
      const key = last.includes('\\') ? '*' : (/#[\w-]+/.exec(last) || /\.[\w-]+/.exec(last) || /^[a-z][\w-]*/i.exec(last) || ['*'])[0];
      const name = /^[a-z]/i.test(key) ? key.toLowerCase() : key;
      if (!rules.has(name)) rules.set(name, []);
      rules.get(name).push([order, selector, rule]);
    }
  }
  function rulesFor(el) {
    const found = [];
    const take = key => { const some = rules.get(key); if (some) for (const rule of some) if (el.matches(rule[1])) found.push(rule); };
    take('*');
    take(el.localName);
    const id = el.getAttribute('id');
    if (id) take('#' + id);
    const names = el.getAttribute('class');
    if (names) for (const name of new Set(names.split(/\s+/))) if (name) take('.' + name);
    return found.length > 1 ? found.sort((a, b) => a[0] - b[0]) : found;
  }
  function layout() {
    const now = `${version()} ${innerWidth} ${innerHeight}`;
    if (now !== state) {
      boxes = compute();
      byElement = new Map(boxes.map(box => [box.el, box]));
      state = now;
    }
    return boxes;
  }
  function compute() {
    const boxes = [];
    let all = '';
    for (const style of document.querySelectorAll('style,link[rel=stylesheet]'))
      all += (style.localName==='style' ? style.textContent : sheets.get(style.getAttribute('href')) || '') + '\n';
    if (all !== source) {
      source = all;
      rules = new Map();
      let order = 0;
      for (const m of all.replace(/\/\*[\s\S]*?\*\//g,'').matchAll(/([^{}]+)\{([^{}]*)\}/g))
        addRule(order++, m[1].trim(), declarations(m[2]));
    }
    function computed(el,parent) {
      const s=Object.create(null);
      if (rules.size) for (const [,,rule] of rulesFor(el)) Object.assign(s,rule);
      Object.assign(s,declarations(el.getAttribute('style')||''));
      const vars=Object.create(parent);
      for(const k of Object.keys(s)) if(k.startsWith('--')) vars[k]=s[k];
      for(const k of Object.keys(s)) {
        if(s[k].includes('var('))
          s[k]=s[k].replace(/var\(\s*(--[\w-]+)\s*(?:,\s*([^)]*))?\)/g,
            (_,key,fallback)=>vars[key]??fallback??'');
      }
      return {s,vars};
    }
    function tracks(value) {
      const repeat=/^repeat\(\s*(\d+)\s*,\s*([\d.]+fr)\s*\)$/.exec(value);
      const parts=repeat ? Array(Math.min(256,Number(repeat[1]))).fill(repeat[2]) : value.trim().split(/\s+/);
      return parts.length && parts.every(v=>/^[\d.]+fr$/.test(v) && parseFloat(v)>0)
        ? parts.map(parseFloat) : [1];
    }
    function visit(el,x,y,width,inherit,depth,parent) {
      if (depth>128 || boxes.length>=20000) return 0;
      const tag = el.localName;
      if (['head','script','style','template','noscript'].includes(tag) || el.hasAttribute('hidden')) return 0;
      const {s,vars}=computed(el,parent);
      if (s.display==='none' || s.visibility==='hidden') return 0;
      const control = ['input','textarea','button','select'].includes(tag);
      const size = Math.min(180,Math.max(1,px(s['font-size'],({h1:32,h2:24,h3:20})[tag]||inherit.size,inherit.size)));
      const margin = px(s.margin, tag==='body'?8:/^(p|h[1-6])$/.test(tag)?10:0,width);
      const pad = px(s.padding,control?5:0,width);
      const color = s.color || (tag==='a'?'blue':inherit.color);
      const absolute = ['fixed','absolute'].includes(s.position);
      x = (absolute?0:x)+margin+px(s.left,0,width);
      y = (absolute?0:y)+margin+px(s.top,0,innerHeight);
      const image = tag==='img' ? el.getAttribute('src') : null;
      const [iw,ih] = sizes.get(image)||[0,0];
      const height=s.height || (image && el.getAttribute('height')) || '';
      const autoWidth=image ? (ih ? iw*px(height,ih,innerHeight)/ih : 0) : width-2*margin;
      const w = Math.max(0,px(s.width || (image && el.getAttribute('width')) || '',control?Math.min(width,180):autoWidth,width));
      const box = {el,image,x,y,w,h:0,size,color,bg:s['background-color']||s.background||(control?'#e5e7eb':''),lines:[]};
      boxes.push(box);
      let cursor=y+pad;
      const text = t => {
        const columns=Math.max(1,Math.floor((w-2*pad)/(0.55*size)));
        let line='';
        for(const word of t.trim().split(/\s+/)){
          if(line && line.length+word.length+1>columns){
            box.lines.push([x+pad,cursor,line]);cursor+=size*1.3;line='';
          }
          line+=(line?' ':'')+word;
        }
        if(line){box.lines.push([x+pad,cursor,line]);cursor+=size*1.3;}
      };
      if(control && tag!=='button') text(el.value??el.getAttribute('value')??el.getAttribute('placeholder')??'');
      else {
        const flex=s.display==='flex' && s['flex-direction']!=='column';
        const children=Array.from(el.childNodes);
        const gap=px(s.gap,0,w);
        const grid=s.display==='grid';
        const weights=grid ? tracks(s['grid-template-columns']||'') : [1];
        const count=flex ? Math.max(1,el.children.length) : weights.length;
        const unit=Math.max(0,w-pad*2-gap*(count-1))/(flex ? count : weights.reduce((a,b)=>a+b));
        let col=0,row=0,offset=0;
        for(const child of children){
          if(child.nodeType===3) text(child.textContent);
          if(child.nodeType!==1) continue;
          if(grid && col===count){cursor+=row+gap;col=0;row=0;offset=0;}
          const cw=unit*(grid?weights[col]:1);
          const h=visit(child,x+pad+offset,cursor,cw,box,depth+1,vars);
          if(grid||flex){row=Math.max(row,h);col++;offset+=cw+gap;}else cursor+=h;
        }
        cursor+=row;
      }
      box.h=Math.max(0,px(height,image && iw ? ih*w/iw : Math.max(cursor-y+pad,control?30:tag==='br'?size:0),innerHeight));
      return absolute?0:box.h+2*margin;
    }
    if(document.body) visit(document.body,0,0,innerWidth,{color:'black',size:16},0,computed(document.documentElement,null).vars);
    return boxes;
  }
  const define=(obj,key,value)=>Object.defineProperty(obj,key,{value,configurable:true,writable:true});
  // What scripts were told of elements' sizes, and the sizes a renderer
  // measured, which stand in for the estimates while a picture is prepared.
  const told=new Map();
  let measured=null;
  const rect=el=>{
    const real=measured?.get(el);
    if(real) return new DOMRect(...real);
    layout();
    const box=byElement.get(el);
    if(!measured) told.set(el,box?[box.w,box.h]:[0,0]);
    return box?new DOMRect(box.x,box.y,box.w,box.h):new DOMRect(0,0,0,0);
  };
  define(globalThis,'__stintTold',()=>told.size>0);
  // Take the measured boxes and tell the page to fit itself to them, if it
  // was told anything else. Without boxes, go back to the estimates.
  define(globalThis,'__stintMeasured',boxes=>{
    measured=null;
    if(!boxes) return false;
    const all=document.querySelectorAll('*');
    const real=new Map();
    for(const [place,...box] of boxes) if(all[place] && !real.has(all[place])) real.set(all[place],box);
    const wrong=[...told].some(([el,[w,h]])=>{
      const box=real.get(el);
      return box && (Math.abs(box[2]-w)>1 || Math.abs(box[3]-h)>1);
    });
    if(!wrong) return false;
    measured=real;
    dispatchEvent(new Event('resize'));
    return true;
  });
  const hit=(x,y)=>layout().toReversed().filter(b=>x>=b.x && y>=b.y && x<b.x+b.w && y<b.y+b.h).map(b=>b.el);
  const calls=[], bindings=new Map();
  define(globalThis,'__stintBind',(name,add)=>{
    if(!add){
      if(bindings.has(name) && globalThis[name]===bindings.get(name)) delete globalThis[name];
      bindings.delete(name);
      return;
    }
    if(bindings.has(name)) return;
    const binding=(...args)=>{
      if(args.length!==1 || typeof args[0]!=='string') throw new TypeError('Binding requires one string');
      if(bindings.get(name)!==binding) return;
      if(calls.length>=1024) throw new Error('Binding queue full');
      calls.push([name,args[0]]);
    };
    define(globalThis,name,binding);
    bindings.set(name,binding);
  });
  define(globalThis,'__stintDrain',()=>calls.splice(0));
  if (!globalThis.SVGElement) define(globalThis,"SVGElement",class SVGElement extends Element {});
  if (!globalThis.ShadowRoot) define(globalThis,"ShadowRoot",class ShadowRoot extends DocumentFragment {});
  if (!Element.prototype.checkVisibility) define(Element.prototype,"checkVisibility",function(){return rect(this).height>0});
  define(globalThis,'__stintPaint',(css,images)=>{
    sheets=new Map(css);
    sizes=new Map(images);
    state="";
    return layout().map(({el,...box})=>box);
  });
  define(Element.prototype,'getBoundingClientRect',function(){return rect(this)});
  define(Element.prototype,'getClientRects',function(){return [rect(this)]});
  for(const [key,dimension] of [["clientWidth","width"],["clientHeight","height"]]){
    Object.defineProperty(Element.prototype,key,{configurable:true,get(){
      return this===document.documentElement?(dimension==="width"?innerWidth:innerHeight):Math.round(rect(this)[dimension]);
    }});
  }
  for(const [key,dimension] of [["offsetWidth","width"],["offsetHeight","height"]])
    Object.defineProperty(HTMLElement.prototype,key,{configurable:true,get(){return Math.round(rect(this)[dimension])}});
  // An SVG element's box in its own units, from its attributes. Text is
  // estimated as it is elsewhere here. Transforms are not applied.
  const SVG='http://www.w3.org/2000/svg';
  function fontSize(el) {
    for(let at=el; at instanceof Element; at=at.parentNode) {
      const given=declarations(at.getAttribute('style')||'')['font-size']||at.getAttribute('font-size');
      const n=parseFloat(given);
      if(n>0 && !given.endsWith('%')) return /r?em$/.test(given) ? n*16 : n;
    }
    return 16;
  }
  function bounds(el) {
    const n=key=>parseFloat(el.getAttribute(key))||0;
    const tag=el.localName;
    if(tag==='text'||tag==='tspan') {
      const text=el.textContent.trim(), size=fontSize(el);
      if(!text) return null;
      return [n('x'),n('y')-size*0.8,text.length*size*0.55,size*1.2];
    }
    if(tag==='rect'||tag==='image'||tag==='use') return [n('x'),n('y'),n('width'),n('height')];
    if(tag==='circle') return [n('cx')-n('r'),n('cy')-n('r'),2*n('r'),2*n('r')];
    if(tag==='ellipse') return [n('cx')-n('rx'),n('cy')-n('ry'),2*n('rx'),2*n('ry')];
    let xs=[], ys=[];
    if(tag==='line') { xs=[n('x1'),n('x2')]; ys=[n('y1'),n('y2')]; }
    else if(tag==='path'||tag==='polyline'||tag==='polygon') {
      // Absolute commands with x,y pairs cover what chart libraries draw.
      const points=((tag==='path'?el.getAttribute('d'):el.getAttribute('points'))||'').match(/-?[\d.]+(e-?\d+)?/gi)||[];
      points.forEach((v,i)=>(i%2?ys:xs).push(+v));
    } else for(const child of el.children) {
      if(child.localName==='defs'||child.localName.toLowerCase()==='clippath') continue;
      const b=bounds(child);
      if(b) { xs.push(b[0],b[0]+b[2]); ys.push(b[1],b[1]+b[3]); }
    }
    if(!xs.length||!ys.length) return null;
    const low=v=>v.reduce((a,b)=>Math.min(a,b)), high=v=>v.reduce((a,b)=>Math.max(a,b));
    return [low(xs),low(ys),high(xs)-low(xs),high(ys)-low(ys)];
  }
  define(Element.prototype,'getBBox',function getBBox(){
    if(this.namespaceURI!==SVG) throw new TypeError('Illegal invocation');
    // Libraries copy this with `for in`, so its fields are its own.
    const [x,y,width,height]=bounds(this)??[0,0,0,0];
    return {x,y,width,height};
  });
  define(document,'elementsFromPoint',hit);
  define(document,'elementFromPoint',(x,y)=>hit(x,y)[0]||null);
  let active=null,pressed=null;
  Object.defineProperty(document,'activeElement',{configurable:true,get:()=>active||document.body});
  function emit(el,type,props={}){
    const ev=new Event(type,{bubbles:true,cancelable:true});
    for(const [k,v] of Object.entries(props)) Object.defineProperty(ev,k,{value:v});
    return el.dispatchEvent(ev);
  }
  define(HTMLElement.prototype,'focus',function(){
    if(active===this)return;
    if(active)emit(active,'blur');
    active=this;emit(this,'focus');
  });
  define(HTMLElement.prototype,'blur',function(){if(active===this){active=null;emit(this,'blur')}});
  define(globalThis,'__stintInput',p=>{
    if(p.type?.startsWith('mouse')){
      const el=document.elementFromPoint(p.x,p.y);
      if(!el)return;
      const props={clientX:p.x,clientY:p.y,button:0};
      if(p.type==='mousePressed'){pressed=el; if(emit(el,'mousedown',props)) el.focus?.();}
      else if(p.type==='mouseReleased'){
        emit(el,'mouseup',props);
        if(pressed===el && !el.hasAttribute('disabled')) el.dispatchEvent(new MouseEvent('click',{...props,bubbles:true,cancelable:true}));
        pressed=null;
      }else emit(el,'mousemove',props);
      return;
    }
    const el=document.activeElement;
    if(!el)return;
    if(p.type==='keyUp'){emit(el,'keyup',{key:p.key,code:p.code});return}
    if(p.key && !emit(el,'keydown',{key:p.key,code:p.code}))return;
    if(!['input','textarea'].includes(el.localName)||el.hasAttribute('readonly')||el.hasAttribute('disabled'))return;
    if(p.key==='Enter'){emit(el,'change');return}
    if(!p.text && p.key!=='Backspace')return;
    if(!emit(el,'beforeinput',{data:p.text}))return;
    const old=el.value??el.getAttribute('value')??'';
    el.value=p.key==='Backspace'?old.slice(0,-1):old+p.text;
    emit(el,'input',{data:p.text});
  });
})();
