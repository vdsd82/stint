// Installed only in controlled tabs. Compute boxes on demand so ordinary
// navigation and DOM reads do not pay for layout.
(() => {
  const px = (s, fallback, total) => {
    if(typeof s==='string' && /^(calc|min|max|clamp)\(/.test(s)){
      // Parse only CSS math tokens, with bounded nesting and no script evaluation.
      if(s.length>2048)return fallback;
      const tokens=s.match(/(?:calc|min|max|clamp)|(?:\d*\.)?\d+(?:px|%|rem|vw|vh)?|\S/g);
      let i=0;
      function atom(depth){
        if(depth>32)throw Error();
        const token=tokens[i++];
        if(token==='-'||token==='+')return (token==='-'?-1:1)*atom(depth+1);
        if(/^[.\d]/.test(token))return px(token,NaN,total);
        if(token!=='('&&tokens[i++]!=='(')throw Error();
        const args=[sum(depth+1)];
        while(tokens[i]===','){i++;args.push(sum(depth+1));}
        if(tokens[i++]!==')')throw Error();
        if(token==='min')return Math.min(...args);
        if(token==='max')return Math.max(...args);
        if(token==='clamp'&&args.length===3)return Math.max(args[0],Math.min(args[1],args[2]));
        if((token==='calc'||token==='(')&&args.length===1)return args[0];
        throw Error();
      }
      function product(depth){
        let n=atom(depth);
        while(tokens[i]==='*'||tokens[i]==='/')n=tokens[i++]==='*'?n*atom(depth):n/atom(depth);
        return n;
      }
      function sum(depth){
        let n=product(depth);
        while(tokens[i]==='+'||tokens[i]==='-')n+=tokens[i++]==='+'?product(depth):-product(depth);
        return n;
      }
      try{const n=sum(0);return i===tokens.length&&Number.isFinite(n)?n:fallback;}catch{return fallback;}
    }
    const n = parseFloat(s);
    if (typeof s==='string' && Number.isFinite(n)) {
      if (s.endsWith('vw')) return n*innerWidth/100;
      if (s.endsWith('vh')) return n*innerHeight/100;
      if (s.endsWith('rem')) return n*16;
    }
    return Number.isFinite(n) ? (s.endsWith('%') ? total*n/100 : n) : fallback;
  };
  function declarations(text) {
    const result = {};
    for (const pair of text.split(';')) {
      const at = pair.indexOf(':');
      if (at <= 0) continue;
      const name=pair.slice(0,at).trim();
      const key=name.startsWith('--') ? name : name.toLowerCase(), value=pair.slice(at+1).trim();
      result[key] = value;
      // The shorthand says the size, and the height of the lines after it.
      const [,size,line,important='']=key==='font'&&/(?:^|\s)((?:\d*\.)?\d+(?:[a-z]+|%))(?:\s*\/\s*([\d.]+[a-z%]*|normal))?\s[^!]*(!\s*important)?/i.exec(value)||[];
      if(size) { result['font-size']=size+important; result['line-height']=(line??'normal')+important; }
    }
    return result;
  }
  const solve=globalThis.__stintLayout;
  delete globalThis.__stintLayout;
  const version = globalThis.__stintVersion;
  delete globalThis.__stintVersion;
  const turn=globalThis.__stintTurn;
  delete globalThis.__stintTurn;
  // The paddings and margins the boxes were made with.
  let around=new WeakMap();
  let computedStyles=new WeakMap();
  let sheets = new Map(), sizes = new Map();
  // How wide the font a picture is drawn in has each character, for a size of
  // one pixel. Without it that is an estimate.
  let advances = null;
  const wide = /[\u1100-\u11ff\u2e80-\ua4cf\uac00-\ud7a3\uf900-\ufaff\uff00-\uff60]/;
  const measure = (text,size) => {
    if(!advances) return text.length*0.55*size;
    let sum=0;
    for(const c of text) sum+=advances[c.codePointAt(0)-32]??(wide.test(c)?1:0.55);
    return sum*size;
  };
  const SIZE = Symbol('size');
  const usual = {h1:32,h2:24,h3:20};
  // A size of text, given the one around it.
  const sizeOf = (value,around,tag) => {
    const by=/^((?:\d*\.)?\d+)em$/i.exec(value??'');
    return Math.min(180,Math.max(1,by?by[1]*around:px(value,usual[tag]||around,around)));
  };
  // Boxes and rules are kept until the document or the viewport changes.
  let boxes = [], byElement = new Map(), state = '';
  // Rules by the id, class or tag their last part needs, so that an element
  // is only compared with those that could match it.
  let rules = new Map(), source = '';
  function addRule(order, text, rule) {
    // An escaped character, as in Tailwind's `.md\:flex`, and a string mean
    // nothing to what follows, so a character of no other use stands in.
    const held=[];
    const plain=text.replace(/\\(?:([0-9a-f]{1,6})\s?|([^]))|"[^"]*"|'[^']*'/gi,(raw,hex,char)=>{
      const code=parseInt(hex,16);
      held.push([raw,hex?(code&&code<=0x10ffff?String.fromCodePoint(code):'\ufffd'):char??'']);
      return String.fromCharCode(0xdfff+held.length);
    });
    const back=(text,which)=>held.length?text.replace(/[\ue000-\uf8ff]/g,char=>held[char.charCodeAt(0)-0xe000]?.[which]??char):text;
    if(held.length>6400) return;
    // What is in brackets may hold commas and spaces of its own.
    const inside=[];
    let flat=plain;
    for(let was; was!==flat;) { was=flat; flat=flat.replace(/\([^()]*\)/g,part=>{ inside.push(part); return `<${inside.length-1}>`; }); }
    const whole=part=>{ while(/<\d+>/.test(part)) part=part.replace(/<(\d+)>/g,(_,i)=>inside[i]); return part; };
    for (const part of flat.split(',')) {
      const said=whole(part.trim()), selector=back(said,0);
      const last=/[^\s>+~]*$/.exec(part.trim().replace(/<\d+>/g,'').replace(/\[\s*([^\]=~|^$*\s]*)[^\]]*\]/g,'[$1]'))[0];
      // What a pseudo-element looks like is not what its element does.
      if(/::|:(?:before|after|first-line|first-letter)\b/i.test(last)) continue;
      try { document.documentElement.matches(selector); } catch { continue; }
      const bare=last.replace(/:.*$/,''), attribute=/\[[\w-]+(?=\])/.exec(last)?.[0].toLowerCase();
      const key=back((/#[\w\x80-\uffff-]+/.exec(bare) || /\.[\w\x80-\uffff-]+/.exec(bare) || /^[a-z][\w-]*/i.exec(bare) || [/:root\b/i.test(last)?'html':attribute??'*'])[0],1);
      const name=/^[a-z]/i.test(key) ? key.toLowerCase() : key;
      if (!rules.has(name)) rules.set(name, []);
      const simple=said.replace(/:where\([^()]*\)/g,'').replace(/:(?:not|is|has)\(/g,' ');
      const rank=[(simple.match(/#[\w\x80-\uffff-]+/g)||[]).length,
        (simple.match(/\.[\w\x80-\uffff-]+|\[[^\]]*\]|:[\w-]+/g)||[]).length,
        (simple.match(/(?:^|[\s>+~])[a-z][\w-]*/gi)||[]).length];
      rules.get(name).push([order, selector, rule, rank]);
    }
  }
  function rulesFor(el) {
    const found = [];
    const take = key => { const some = rules.get(key); if (some) for (const rule of some) if (el.matches(rule[1])) found.push(rule); };
    take('*');
    take(el.localName);
    for (const name of el.getAttributeNames()) take('[' + name);
    const id = el.getAttribute('id');
    if (id) take('#' + id);
    const names = el.getAttribute('class');
    if (names) for (const name of new Set(names.split(/\s+/))) if (name) take('.' + name);
    return found.length > 1 ? found.sort((a,b)=>a[3][0]-b[3][0] || a[3][1]-b[3][1] || a[3][2]-b[3][2] || a[0]-b[0]) : found;
  }
  function layout() {
    const adopted = document.adoptedStyleSheets.map(sheet=>sheet.cssRules.map(r=>r.cssText).join('\n')).join('\n');
    const now = `${version()} ${innerWidth} ${innerHeight} ${document.__stintCSSVersion} ${adopted}`;
    if (now !== state) {
      computedStyles=new WeakMap();
      around=new WeakMap();
      boxes = compute(adopted);
      byElement = new Map(boxes.map(box => [box.el, box]));
      state = now;
    }
    return boxes;
  }
  function compute(adopted) {
    const boxes = [];
    // Each question is asked once: the answer holds until the next layout.
    const answers=new Map();
    const media=query=>{
      if(!answers.has(query)) answers.set(query,matchMedia(query).matches);
      return answers.get(query);
    };
    let all = '';
    let sheetIndex=0;
    for (const style of document.querySelectorAll('style,link[rel=stylesheet]')) {
      const text=style.localName==='style' ? document.styleSheets[sheetIndex++]?.cssRules.map(rule=>rule.cssText).join('\n') : sheets.get(style.getAttribute('href'));
      const only=style.getAttribute('media');
      if(text && (!only||media(only))) all+=text+'\n';
    }
    all=(all+adopted).replace(/@media\s*([^{}]+)\{((?:[^{}]|\{[^{}]*\})*)\}/gi,
      (_,query,body)=>media(query)?body:'');
    if (all !== source) {
      source = all;
      rules = new Map();
      let order = 0;
      for (const m of all.replace(/\/\*[\s\S]*?\*\//g,'').matchAll(/([^{}]+)\{([^{}]*)\}/g))
        addRule(order++, m[1].trim(), declarations(m[2]));
    }
    function computed(el,parent) {
      const cached=computedStyles.get(el);
      if(cached) return cached;
      const s=Object.create(null);
      const important=Object.create(null);
      function apply(rule) {
        for(const [key,value] of Object.entries(rule)) {
          if(/!\s*important\s*$/i.test(value)) important[key]=value.replace(/!\s*important\s*$/i,'').trim();
          else s[key]=value;
        }
      }
      if (rules.size) for (const [,,rule] of rulesFor(el)) apply(rule);
      apply(declarations(el.getAttribute('style')||''));
      Object.assign(s,important);
      const vars=Object.create(parent);
      for(const k of Object.keys(s)) if(k.startsWith('--')) vars[k]=s[k];
      for(const k of Object.keys(s)) {
        if(s[k].includes('var('))
          s[k]=s[k].replace(/var\(\s*(--[\w-]+)\s*(?:,\s*([^)]*))?\)/g,
            (_,key,fallback)=>vars[key]??fallback??'');
      }
      // Lengths in the size of the element's own text, which is known here.
      const around=parent?.[SIZE]??16;
      if(s['font-size']) s['font-size']=s['font-size'].replace(/((?:\d*\.)?\d+)em\b/gi,(_,n)=>n*around+'px');
      const size=vars[SIZE]=sizeOf(s['font-size'],around,el.localName);
      for(const k of Object.keys(s)) {
        if(k.startsWith('--')||/url\(|["']/.test(s[k])) continue;
        if(/\d(?:em|ch|ex)\b/i.test(s[k]))
          s[k]=s[k].replace(/(^|[\s(,+\-*\/])((?:\d*\.)?\d+)(em|ch|ex)\b/gi,(_,before,n,unit)=>before+n*size*(/em/i.test(unit)?1:0.5)+'px');
        if(/light-dark\(/i.test(s[k]))
          s[k]=s[k].replace(/light-dark\(\s*((?:[^(),]|\([^()]*\))+),\s*((?:[^(),]|\([^()]*\))+)\)/gi,(_,light,night)=>(media('(prefers-color-scheme: dark)')?night:light).trim());
      }
      computedStyles.set(el,{s,vars,important});
      return {s,vars};
    }
    function tracks(value,width,gap){
      const repeat=/^repeat\(\s*(\d+)\s*,\s*([^()]+)\)$/.exec(value);
      const parts=repeat?Array(Math.min(256,+repeat[1])).fill(repeat[2].trim()):value.trim().split(/\s+/);
      if(!parts.length)return [width];
      let remaining=width-gap*(parts.length-1),weight=0;
      const lengths=parts.map(part=>{
        if(part.endsWith('fr')||part==='auto'||!part){
          const share=part.endsWith('fr')?Math.max(0,parseFloat(part)||0):1;
          weight+=share;return -share;
        }
        const fixed=Math.max(0,px(part,0,width));
        remaining-=fixed;return fixed;
      });
      return lengths.map(n=>n<0?-n*Math.max(0,remaining)/weight:n);
    }
    function edges(s,name,defaultValue,basis){
      const parts=s[name]?.split(/\s+/)??[];
      const top=parts[0],right=parts[1]??top,bottom=parts[2]??top,left=parts[3]??right;
      const side=value=>value==='auto'?0:px(value,defaultValue,basis);
      return [side(s[name+'-top']??top),side(s[name+'-right']??right),side(s[name+'-bottom']??bottom),side(s[name+'-left']??left)];
    }
    function template(value,basis){
      const list=[];
      for(const part of (value||'').match(/repeat\((?:minmax\([^)]*\)|[^()])*\)|minmax\([^)]*\)|\S+/g)??[]){
        const repeated=/^repeat\(\s*(\d+)\s*,\s*(.+)\)$/.exec(part);
        const track=repeated?.[2]??part;
        const range=/^minmax\(\s*([^,]+),\s*([^)]+)\)$/.exec(track);
        const max=range?.[2]??track,fr=max.endsWith('fr')?parseFloat(max):null;
        const fixed=fr===null?px(max,null,basis):null;
        const min=range?px(range[1],null,basis):fixed;
        for(let i=0;i<(repeated?+repeated[1]:1)&&list.length<129;i++)list.push([min,fixed,fr]);
      }
      return list;
    }
    function formatting(s,children,vars,grid,w,h,gap,rowGap){
      if(!solve||children.length>4096||children.some(c=>c.nodeType===3&&c.textContent.trim()))return;
      const elements=children.filter(c=>c.nodeType===1&&!c.hidden&&computed(c,vars).s.display!=='none');
      const items=elements.map(el=>{
        const css=computed(el,vars).s,parts=css.flex?.split(/\s+/);
        const grow=parseFloat(css['flex-grow']??parts?.[0]??(css.flex==='auto'?1:0));
        const shrink=css.flex==='none'?0:parseFloat(css['flex-shrink']??parts?.[1]);
        const basis=px(css['flex-basis']??parts?.[2],parts?.length===1&&Number.isFinite(grow)?0:null,w);
        return {css,grow,shrink,basis,w:px(css.width,null,w),h:px(css.height,null,h??innerHeight),
          minW:px(css['min-width'],null,w),maxW:px(css['max-width'],null,w),
          minH:px(css['min-height'],null,h??innerHeight),maxH:px(css['max-height'],null,h??innerHeight)};
      });
      const result=JSON.parse(solve(JSON.stringify({css:s,grid,w,h,gap,rowGap,items,
        columns:template(s['grid-template-columns'],w),rows:template(s['grid-template-rows'],h??innerHeight)})));
      if(result)return {elements,height:result[0],positions:result[1]};
    }
    function visit(el,x,y,width,inherit,depth,parent,forced) {
      if (depth>128 || boxes.length>=20000) return 0;
      const tag = el.localName;
      if (['head','script','style','template','noscript'].includes(tag) || el.hasAttribute('hidden')) return 0;
      const {s,vars}=computed(el,parent);
      if (s.display==='none' || s.visibility==='hidden') return 0;
      const control = ['input','textarea','button','select'].includes(tag);
      const size = vars[SIZE];
      // A number is inherited as it is, and a length as what it comes to.
      const height1 = s['line-height'];
      const leading = !height1||height1==='inherit' ? inherit.leading : /^[\d.]+$/.test(height1) ? +height1
        : height1==='normal' ? null : px(height1,null,size)===null ? null : px(height1,null,size)+'px';
      const line1 = leading===null||leading===undefined ? size*1.3 : typeof leading==='number' ? leading*size : parseFloat(leading);
      const said = s['text-align']?.replace(/^-webkit-/,'').toLowerCase();
      const align = !said||said==='inherit' ? (tag==='button'||tag==='center'||tag==='th'?'center':inherit.align) : said;
      const [mt,mr,mb,ml]=edges(s,'margin',tag==='body'?8:/^(p|h[1-6])$/.test(tag)?10:0,width);
      const [pt,pr,pb,pl]=edges(s,'padding',control?5:0,width);
      around.set(el,{padding:[pt,pr,pb,pl],margin:[mt,mr,mb,ml]});
      const sizing=s['box-sizing']==='border-box'||control;
      const color = s.color || (tag==='a'?'blue':inherit.color);
      const absolute = ['fixed','absolute'].includes(s.position);
      x = (absolute?0:x)+ml+px(s.left,0,width);
      y = (absolute?0:y)+mt+px(s.top,0,innerHeight);
      const image = tag==='img' ? el.getAttribute('src') : null;
      const canvas=tag==='canvas';
      const framed=tag==='iframe';
      const [iw,ih] = framed ? [300,150] : canvas ? [el.width,el.height] : sizes.get(image)||[0,0];
      const height=s.height || ((image||framed) && el.getAttribute('height')) || '';
      const autoWidth=framed ? 300 : image||canvas ? (ih ? iw*px(height,ih,innerHeight)/ih : 0) : width-ml-mr;
      const preferred=s.width || ((image||framed) && el.getAttribute('width')) || '';
      const extra=sizing?0:pl+pr;
      const w=forced?.[2]??Math.max(0,px(s['min-width'],0,width)+extra,Math.min(px(s['max-width'],Infinity,width)+extra,
        px(preferred,control?Math.min(width,180):autoWidth-extra,width)+extra));
      if(s.margin?.endsWith(' auto')||s.margin==='auto'||(s['margin-left']==='auto'&&s['margin-right']==='auto'))x+=Math.max(0,(width-w)/2);
      const inside=Math.max(0,w-pl-pr);
      const box = {el,image,x,y,w,h:0,fixed:s.position==='fixed'||!!inherit.fixed,
        scrolls:/auto|scroll|hidden|clip/.test(`${s.overflow} ${s['overflow-y']}`),
        clipped:!!(inherit.clipped||inherit.scrolls),size,color,leading,align,bg:s['background-color']||s.background||(control?'#e5e7eb':''),lines:[]};
      boxes.push(box);
      let cursor=y+pt;
      const text = t => {
        let line='', used=0;
        const space=measure(' ',size);
        const put=()=>{
          const over=align==='center'?(inside-used)/2:align==='right'||align==='end'?inside-used:0;
          box.lines.push([x+pl+Math.max(0,over),cursor+(line1-size*1.3)/2,line]);
          cursor+=line1;line='';used=0;
        };
        for(const word of t.trim().split(/\s+/)){
          // Chinese and Japanese may break between any two characters.
          const parts=wide.test(word)?word.match(/[\u1100-\u11ff\u2e80-\ua4cf\uac00-\ud7a3\uf900-\ufaff\uff00-\uff60][\u3001\u3002\uff01\uff0c\uff1a\uff1b\uff1f]*|[^\u1100-\u11ff\u2e80-\ua4cf\uac00-\ud7a3\uf900-\ufaff\uff00-\uff60]+/g):[word];
          parts.forEach((part,i)=>{
            const more=measure(part,size), before=line&&!i?space:0;
            if(line && used+before+more>inside+0.01) put();
            else if(before) {line+=' ';used+=space;}
            line+=part;used+=more;
          });
        }
        if(line) put();
      };
      if(canvas||framed) { /* What it shows replaces fallback content. */ }
      else if(control && tag!=='button') text(el.value??el.getAttribute('value')??el.getAttribute('placeholder')??'');
      else {
        const flex=s.display==='flex' && s['flex-direction']!=='column';
        const children=Array.from(el.childNodes);
        const gaps=s.gap?.split(/\s+/);
        const gap=px(s['column-gap']??gaps?.[1]??gaps?.[0],0,w);
        const rowGap=px(s['row-gap']??s.gap,0,w);
        const grid=s.display==='grid';
        const complex=grid||s.display==='flex'&&(s['flex-wrap']||s['flex-direction']||s['align-items']||s['justify-content']||height);
        const plan=complex&&formatting(s,children,vars,grid,inside,px(height,null,innerHeight),gap,rowGap);
        if(plan){
          plan.elements.forEach((child,i)=>{
            const pos=plan.positions[i];
            visit(child,x+pl+pos[0],cursor+pos[1],pos[2],box,depth+1,vars,pos);
          });
          cursor+=plan.height;
        }else{
          let widths=grid?tracks(s['grid-template-columns']||'',inside,gap):[inside];
          let offset=0,spacing=gap;
          if(flex){
            const items=children.filter(child=>child.nodeType===1).map(child=>computed(child,vars).s);
            let remaining=inside-gap*Math.max(0,items.length-1),total=0;
            const shares=[];
            widths=items.map(style=>{
              const parts=style.flex?.split(/\s+/);
              const grow=parseFloat(style['flex-grow']??parts?.[0]);
              const basis=px(style['flex-basis']??parts?.[2]??style.width,0,inside);
              const share=Number.isFinite(grow)?Math.max(0,grow):basis||style.flex==='none'?0:1;
              shares.push(share);total+=share;remaining-=basis;
              return basis;
            });
            remaining=Math.max(0,remaining);
            if(total) widths=widths.map((basis,i)=>basis+remaining*shares[i]/total);
            else if(s['justify-content']==='center')offset=remaining/2;
            else if(s['justify-content']==='flex-end')offset=remaining;
            else if(s['justify-content']==='space-between'&&items.length>1)spacing+=remaining/(items.length-1);
          }
          let col=0,row=0;
          for(const child of children){
            if(child.nodeType===3) text(child.textContent);
            if(child.nodeType!==1) continue;
            if(grid && col===widths.length){cursor+=row+rowGap;col=0;row=0;offset=0;}
            const cw=widths[col]??inside;
            const h=visit(child,x+pl+offset,cursor,cw,box,depth+1,vars);
            if(grid||flex){row=Math.max(row,h);col++;offset+=cw+spacing;}else cursor+=h;
          }
          cursor+=row;
        }
      }
      const vertical=sizing?0:pt+pb;
      const natural=framed?ih:(image||canvas)&&iw?ih*w/iw:Math.max(cursor-y+pb,control?30:tag==='br'?size:0);
      box.h=forced?.[3]??Math.max(0,px(s['min-height'],0,innerHeight)+vertical,Math.min(px(s['max-height'],Infinity,innerHeight)+vertical,px(height,natural-vertical,innerHeight)+vertical));
      return absolute?0:box.h+mt+mb;
    }
    if(document.body) visit(document.body,0,0,innerWidth,{color:'black',size:16,align:'start'},0,computed(document.documentElement,null).vars);
    return boxes;
  }
  const define=(obj,key,value)=>Object.defineProperty(obj,key,{value,configurable:true,writable:true});
  // What scripts were told of elements' sizes, and the sizes a renderer
  // measured, which stand in for the estimates while a picture is prepared.
  const told=new Map();
  let measured=null;
  // How far the window is scrolled, and the elements that scroll within.
  let left=0, top=0;
  const inner=new Map();
  // How far scrolling has moved a box from where the page has it.
  const moved=(el,box)=>{
    let x=box?.fixed?0:left, y=box?.fixed?0:top;
    if(inner.size) for(let at=el.parentElement; at; at=at.parentElement) {
      const by=inner.get(at);
      if(by) { x+=by[0]; y+=by[1]; }
    }
    return [x,y];
  };
  const rect=el=>{
    layout();
    const box=byElement.get(el), real=measured?.get(el), [dx,dy]=moved(el,box);
    if(real) return new DOMRect(real[0]-dx,real[1]-dy,real[2],real[3]);
    if(!measured) told.set(el,box?[box.w,box.h]:[0,0]);
    return box?new DOMRect(box.x-dx,box.y-dy,box.w,box.h):new DOMRect(0,0,0,0);
  };
  // All there is of the page from its top, whatever part is in view.
  let tall=0, tallOf;
  const height=()=>{
    layout();
    if(tallOf!==boxes) {
      tallOf=boxes;
      tall=0;
      for(const box of boxes) if(!box.fixed&&!box.clipped) tall=Math.max(tall,box.y+box.h+(box.el===document.body?8:0));
    }
    return Math.max(innerHeight,Math.ceil(tall));
  };
  const isRoot=el=>el===document.documentElement||el===document.body;
  const within=el=>{
    if(isRoot(el)) return height();
    layout();
    const own=byElement.get(el);
    if(!own) return 0;
    let end=own.y+own.h;
    for(const child of el.querySelectorAll('*')) {
      const box=byElement.get(child);
      if(box) end=Math.max(end,box.y+box.h);
    }
    return Math.round(end-own.y);
  };
  const scrolls=el=>{
    layout();
    const box=byElement.get(el);
    return !!box?.scrolls&&within(el)>Math.round(box.h);
  };
  const waiting=new Set();
  // Scroll the window, for the root, or an element. Its events come later,
  // as in a browser.
  function scroll(el,x,y) {
    const root=el===document.documentElement;
    if(!root&&!scrolls(el)) return;
    const [wasX,wasY]=root?[left,top]:inner.get(el)??[0,0];
    const most=root?height()-innerHeight:within(el)-Math.round(byElement.get(el).h);
    const number=(n,was)=>{ n=Number(n); return n===undefined||Number.isNaN(n)?was:n; };
    const nextY=Math.max(0,Math.min(number(y,wasY),most)), nextX=root?0:Math.max(0,number(x,wasX));
    if(nextX===wasX&&nextY===wasY) return;
    if(root) [left,top]=[nextX,nextY];
    else if(nextX||nextY) inner.set(el,[nextX,nextY]);
    else inner.delete(el);
    const target=root?document:el;
    if(waiting.has(target)) return;
    waiting.add(target);
    requestAnimationFrame(()=>{
      waiting.delete(target);
      target.dispatchEvent(new Event('scroll',{bubbles:root}));
      target.dispatchEvent(new Event('scrollend',{bubbles:root}));
    });
  }
  const placed=(args,by=[0,0])=>{
    const at=typeof args[0]==='object'&&args[0]!==null?[args[0].left,args[0].top]:args;
    return [0,1].map(i=>at[i]===undefined?undefined:Number(at[i])+by[i]);
  };
  const root=()=>document.documentElement;
  for(const name of ['scroll','scrollTo']) {
    define(globalThis,name,(...args)=>scroll(root(),...placed(args)));
    define(Element.prototype,name,function(...args){scroll(this,...placed(args))});
  }
  define(globalThis,'scrollBy',(...args)=>scroll(root(),...placed(args,[left,top])));
  define(Element.prototype,'scrollBy',function(...args){scroll(this,...placed(args,[this.scrollLeft,this.scrollTop]))});
  for(const name of ['scrollX','pageXOffset']) Object.defineProperty(globalThis,name,{configurable:true,get:()=>left});
  for(const name of ['scrollY','pageYOffset']) Object.defineProperty(globalThis,name,{configurable:true,get:()=>top});
  for(const [i,name] of ['scrollLeft','scrollTop'].entries())
    Object.defineProperty(Element.prototype,name,{configurable:true,enumerable:true,
      get(){return this===root()?[left,top][i]:inner.get(this)?.[i]??0},
      set(n){n=Number(n)||0;i?scroll(this,undefined,n):scroll(this,n,undefined)}});
  Object.defineProperty(Element.prototype,'scrollHeight',{configurable:true,enumerable:true,get(){return within(this)}});
  Object.defineProperty(Element.prototype,'scrollWidth',{configurable:true,enumerable:true,get(){return this.clientWidth}});
  // Bring an element into view: what scrolls around it first.
  function show(el,block) {
    const place=(box,from,to)=>{
      const over=box.y-from, under=box.y+box.height-to;
      if(block==='nearest'||block==='needed') {
        if(over>=0&&under<=0) return 0;
        return block==='needed'?over-(to-from-box.height)/2:over<0?over:Math.min(over,under);
      }
      return block==='end'?under:block==='center'?(over+under)/2:over;
    };
    for(let at=el.parentElement; at&&!isRoot(at); at=at.parentElement) if(scrolls(at)) {
      const around=rect(at);
      scroll(at,undefined,at.scrollTop+place(rect(el),around.y,around.y+around.height));
    }
    if(byElement.get(el)&&!byElement.get(el).fixed) scroll(root(),undefined,top+place(rect(el),0,innerHeight));
  }
  define(Element.prototype,'scrollIntoView',function scrollIntoView(how){
    show(this,how===false?'end':typeof how==='object'&&how?.block||'start');
  });
  define(Element.prototype,'scrollIntoViewIfNeeded',function scrollIntoViewIfNeeded(){show(this,'needed')});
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
  const hit=(x,y)=>layout().toReversed().filter(b=>{
    const [dx,dy]=moved(b.el,b), bx=b.x-dx, by=b.y-dy;
    return x>=bx && y>=by && x<bx+b.w && y<by+b.h;
  }).map(b=>b.el);
  const calls=[], bindings=new Map();
  // Pages to open beside this one, and files its scripts made to save.
  const opened=[], made=[];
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
  // With an entry that calls nothing, when there is something to see to.
  define(globalThis,'__stintDrain',()=>[...calls.splice(0),...opened.length||made.length?[[]]:[]]);
  if (!globalThis.SVGElement) define(globalThis,"SVGElement",class SVGElement extends Element {});
  if (!globalThis.ShadowRoot) define(globalThis,"ShadowRoot",class ShadowRoot extends DocumentFragment {});
  if (!Element.prototype.checkVisibility) define(Element.prototype,"checkVisibility",function(){return rect(this).height>0});
  define(globalThis,'__stintPaint',(css,images,widths)=>{
    sheets=new Map(css);
    sizes=new Map(images);
    advances=widths;
    state="";
    let pixels=16*1024*1024;
    const painted=layout();
    // The background of the page, or else of its body, is behind all of it.
    const of=el=>{ const s=computedStyles.get(el)?.s; return s&&(s['background-color']||s.background); };
    const behind=of(document.documentElement)||of(document.body);
    const canvas=behind?[{el:document.documentElement,x:0,y:0,w:innerWidth,h:height(),size:16,color:'black',bg:behind,lines:[]}]:[];
    return [...canvas,...painted].map(({el,...box})=>{
      if(el.localName==='canvas' && el.width*el.height<=pixels && el.width<=4096 && el.height<=4096){
        pixels-=el.width*el.height;
        box.image=el.toDataURL();
      }
      return box;
    });
  });
  const inlineStyle=globalThis.getComputedStyle;
  define(globalThis,'getComputedStyle',function getComputedStyle(el,pseudo){
    const defaults=inlineStyle.call(globalThis,el,pseudo);
    layout();
    const resolved=computedStyles.get(el);
    if(!resolved) return defaults;
    const {s,vars}=resolved, box=byElement.get(el);
    const camel=key=>key.replace(/-([a-z])/g,(_,ch)=>ch.toUpperCase());
    // What the realm says, with the sizes there are here. Only the tab has
    // the stylesheets that were fetched, so with those its styles count.
    const known=Object.create(null);
    if(sheets.size) for(const [key,value] of Object.entries(s)) if(!key.startsWith('--')) known[camel(key)]=value;
    if(box) {
      known.width=box.w+'px';
      known.height=box.h+'px';
      known.fontSize=box.size+'px';
      for(const [name,sides] of Object.entries(around.get(el)))
        ['Top','Right','Bottom','Left'].forEach((side,i)=>{known[name+side]=sides[i]+'px'});
      for(const side of ['Top','Right','Bottom','Left']) known[`border${side}Width`]=defaults[`border${side}Width`]||'0px';
      if(sheets.size && !s.color && box.color!=='black') known.color=box.color;
    }
    known.getPropertyValue=name=>{
      const key=String(name);
      if(key.startsWith('--') && sheets.size) return vars[key]??'';
      return known[camel(key.toLowerCase())]??defaults.getPropertyValue(key);
    };
    return new Proxy(defaults,{get(target,key){
      if(typeof key==='string') {
        const value=known[key]??known[camel(key)];
        if(value!==undefined) return value;
      }
      const value=target[key];
      return typeof value==='function'?value.bind(target):value;
    }});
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
  // When it last got the focus, by which the frame that has it is told.
  let focused=0;
  define(globalThis,'__stintFocused',()=>focused);
  define(HTMLElement.prototype,'focus',function(){
    focused=turn();
    if(active===this)return;
    if(active)emit(active,'blur');
    active=this;emit(this,'focus');
  });
  define(HTMLElement.prototype,'blur',function(){if(active===this){active=null;emit(this,'blur')}});
  // Forms. A page's own handlers see each step first and can stop it. What
  // is left to send waits here for the tab, which opens the answer.
  let submitted=null;
  define(globalThis,'__stintSubmitted',()=>{const form=submitted; submitted=null; return form});
  define(globalThis,'__stintOpened',()=>[opened.splice(0),made.splice(0)]);
  // Each goes by a number, under which its page may be another later.
  let window=Math.floor(Math.random()*2**40);
  const beside=(address,number=++window)=>{
    let url;
    try { url=new URL(address,document.baseURI||document.URL); } catch { throw new DOMException('Invalid URL','SyntaxError'); }
    if((/^https?:$/.test(url.protocol)&&!url.username&&!url.password||url.href==='about:blank')&&opened.length<20) opened.push([number,url.href]);
  };
  // Where a target is, if it is not a window of its own: here, in a frame
  // over this one, or in one that goes by the name.
  const placeOf=target=>{
    const name=String(target??'');
    if(!name||/^_self$/i.test(name)) return {};
    if(/^_(top|parent)$/i.test(name)) return globalThis===globalThis.top?{}:{up:name.slice(1).toLowerCase()};
    for(const el of document.querySelectorAll('iframe[name]')) if(el.getAttribute('name')===name&&el.contentWindow) return {into:name};
    return null;
  };
  // A window whose page is a tab of its own, out of this one's reach.
  define(globalThis,'open',function open(address='',target='_blank'){
    let url=address===''?'about:blank':String(address);
    const where=placeOf(target);
    if(where) { if(address!=='') { if(where.up||where.into) submitted={url:new URL(url,document.baseURI||document.URL).href,link:true,...where}; else location.href=url; } return globalThis; }
    const number=++window, go=to=>beside(url=String(to),number);
    go(url);
    let closed=false;
    const place={toString:()=>url,assign:go,replace:go,reload(){},get href(){return url},set href(to){go(to)}};
    const nothing=()=>{};
    return {
      get closed(){return closed}, close(){closed=true}, focus:nothing, blur:nothing, postMessage:nothing,
      moveTo:nothing, resizeTo:nothing, addEventListener:nothing, removeEventListener:nothing, opener:globalThis,
      name:String(target), document:document.implementation.createHTMLDocument(''),
      get location(){return place}, set location(to){go(to)},
    };
  });
  // Save what a link leads to. Only the page can read what its scripts made.
  function save(link,url) {
    const name=link.getAttribute('download')||'';
    if(/^https?:$/.test(url.protocol)) { submitted={url:url.href,link:true,save:name}; return; }
    if(!/^(blob|data):$/.test(url.protocol)) return;
    fetch(url.href).then(async answer=>{
      const file=new File([await answer.blob()],name,{type:answer.headers.get('content-type')||''});
      if(made.length<20) made.push({name,mime:file.type,...(await contents(file))});
    }).catch(error=>console.error(`The file was not saved: ${error}`));
  }
  const contents=async file=>{
    const bytes=new Uint8Array(await file.arrayBuffer());
    let text='';
    for(let at=0; at<bytes.length; at+=32768) text+=String.fromCharCode(...bytes.subarray(at,at+32768));
    return {base64:btoa(text)};
  };
  const formOf=el=>{
    const id=el.getAttribute('form');
    const form=id===null?el.closest('form'):document.getElementById(id);
    return form?.localName==='form'?form:null;
  };
  const off=el=>el.hasAttribute('disabled')||!!el.closest('fieldset[disabled]');
  const kind=el=>(el.getAttribute('type')||'').toLowerCase();
  const submits=el=>el.localName==='button'?!['button','reset'].includes(kind(el)):el.localName==='input'&&['submit','image'].includes(kind(el));
  const ticks=el=>el.localName==='input'&&['checkbox','radio'].includes(kind(el));
  const fields=form=>[...document.querySelectorAll('input,select,textarea,button')].filter(el=>formOf(el)===form);
  const group=el=>[...document.querySelectorAll('input[type=radio]')].filter(other=>
    other.getAttribute('name')===el.getAttribute('name')&&formOf(other)===formOf(el));
  function missing(form) {
    return fields(form).find(el=>{
      if(off(el)||el.localName==='button'||el.hasAttribute('readonly')) return false;
      if(kind(el)==='email'&&el.value&&!/^[^\s@]+@[^\s@]+$/.test(el.value)) return true;
      if(!el.hasAttribute('required')) return false;
      if(kind(el)==='file') return !el.files.length;
      if(kind(el)==='radio') return !group(el).some(other=>other.checked);
      return ticks(el)?!el.checked:!el.value;
    });
  }
  function entries(form,submitter) {
    const list=[];
    for(const el of fields(form)) {
      const name=el.getAttribute('name');
      if(off(el)||el.closest('datalist')) continue;
      if(el===submitter&&kind(el)==='image') {
        list.push([name?name+'.x':'x','0'],[name?name+'.y':'y','0']);
        continue;
      }
      if(!name) continue;
      if(el.localName==='button'||['submit','button','reset','image'].includes(kind(el))) {
        if(el===submitter) list.push([name,el.getAttribute('value')??'']);
      } else if(ticks(el)) {
        if(el.checked) list.push([name,el.getAttribute('value')??'on']);
      } else if(el.localName==='select') {
        for(const option of el.selectedOptions) if(!off(option)) list.push([name,option.value]);
      } else if(kind(el)==='file') {
        if (!el.files.length) list.push([name,new File([], '', {type:'application/octet-stream'})]);
        for (const file of el.files) list.push([name,file]);
      } else list.push([name,String(el.value).replace(/\r\n?|\n/g,'\r\n')]);
    }
    return list;
  }
  function send(form,submitter) {
    const ask=name=>submitter?.getAttribute('form'+name)??form.getAttribute(name)??'';
    const method=ask('method').toLowerCase();
    if(method==='dialog') { form.closest('dialog')?.close(submitter?.getAttribute('value')??undefined); return; }
    const url=new URL(ask('action')||document.URL,document.baseURI||document.URL);
    const list=entries(form,submitter), where=placeOf(ask('target'));
    const encoded=()=>new URLSearchParams(list.map(([k,v])=>[k,v instanceof File?v.name:v])).toString();
    if(method!=='post') {
      url.search=encoded();
      submitted={url:url.href,...where};
    } else if(ask('enctype').toLowerCase()==='multipart/form-data') {
      const data=new FormData();
      for (const [name,value] of list) data.append(name,value);
      submitted={url:url.href,...where,...data.__stintMultipart()};
    } else submitted={url:url.href,...where,mime:'application/x-www-form-urlencoded',body:encoded()};
  }
  function request(form,submitter) {
    if(!form.isConnected) return;
    if(!form.hasAttribute('novalidate')&&!submitter?.hasAttribute('formnovalidate')) {
      const el=missing(form);
      if(el) {
        el.dispatchEvent(new Event('invalid',{cancelable:true}));
        submitted={missing:JSON.stringify(el.getAttribute('name')||el.id||el.localName)};
        return;
      }
    }
    if(form.dispatchEvent(new SubmitEvent('submit',{bubbles:true,cancelable:true,submitter}))) send(form,submitter);
  }
  const only=form=>{if(form.localName!=='form') throw new TypeError('Illegal invocation'); return form};
  // While the page loads, one that a script sends is followed as a new
  // address is. What is for another place waits for the tab.
  const leaveBy=HTMLElement.prototype.submit;
  define(HTMLElement.prototype,'submit',function submit(){
    if(!only(this).isConnected) return;
    const where=placeOf(this.getAttribute('target'));
    if(where&&!where.up&&!where.into) leaveBy.call(this); else send(this,null);
  });
  define(HTMLElement.prototype,'requestSubmit',function requestSubmit(submitter=null){
    if(submitter&&(!submits(submitter)||formOf(submitter)!==this)) throw new TypeError('Not a submit button of this form');
    request(only(this),submitter);
  });
  // A click with what a browser does after it.
  function press(el,props={}) {
    const control=el.closest('button,input,select,textarea');
    if(control&&off(control)) return;
    const tick=ticks(el), before=tick&&(kind(el)==='radio'?group(el).filter(other=>other.checked):el.checked);
    const mark=(on,was)=>{
      if(kind(el)!=='radio') el.checked=on;
      else for(const other of group(el)) other.checked=on?other===el:was.includes(other);
    };
    if(tick) mark(kind(el)==='radio'||!before);
    if(!el.dispatchEvent(new MouseEvent('click',{...props,bubbles:true,cancelable:true,composed:true}))) {
      if(tick) kind(el)==='radio'?mark(false,before):mark(before);
      return;
    }
    if(tick) {
      if(kind(el)!=='radio'||!before.includes(el)) { emit(el,'input'); emit(el,'change'); }
      return;
    }
    if(control) {
      const form=submits(control)&&formOf(control);
      if(form) request(form,control);
      return;
    }
    const link=el.closest('a[href],area[href]');
    if(link) {
      if(props.button || props.altKey) return;
      const target=link.getAttribute('target') ?? document.querySelector('base[target]')?.getAttribute('target');
      let url;
      try { url=new URL(link.getAttribute('href'), document.baseURI||document.URL); } catch { return; }
      // One a script made to click on need not be in the document.
      if(link.hasAttribute('download')) return save(link,url);
      const where=placeOf(target);
      if(!where || props.metaKey || props.ctrlKey || props.shiftKey) return beside(url.href);
      if(!link.isConnected) return;
      if(!/^https?:$/.test(url.protocol)||url.username||url.password) return;
      if(where.up||where.into) submitted={url:url.href,link:true,...where};
      else if(url.href.includes('#') && url.href.split('#')[0]===document.URL.split('#')[0]) {
        const oldURL=document.URL;
        if(oldURL!==url.href) {
          history.pushState(null,'',url.href);
          dispatchEvent(new HashChangeEvent('hashchange',{oldURL,newURL:url.href}));
        }
        let name=url.hash.slice(1);
        try { name=decodeURIComponent(name); } catch {}
        if(!name||name==='top') scroll(root(),0,0);
        else document.getElementById(name)?.scrollIntoView();
      } else submitted={url:url.href,link:true};
      return;
    }
    const label=el.closest('label');
    if(!label) return;
    const id=label.getAttribute('for');
    const target=id===null?label.querySelector('input,select,textarea,button'):document.getElementById(id);
    if(target) { target.focus?.(); press(target); }
  }
  define(HTMLElement.prototype,'click',function click(){press(this)});
  // Enter in a field presses the form's button.
  function enter(el) {
    if(el.localName==='button'||submits(el)) return press(el);
    const form=el.localName==='input'&&formOf(el);
    if(!form) return;
    const all=fields(form), button=all.find(submits);
    if(button) press(button);
    else if(all.filter(other=>other.localName==='input'&&!ticks(other)&&!['hidden','button','reset','file','range','color'].includes(kind(other))).length===1) request(form,null);
  }
  define(globalThis,'__stintType',(el,text)=>{
    el.focus?.();
    // WebDriver's own codes for Return and Enter.
    const parts=el.localName==='textarea'?[text.replace(/[\uE006\uE007]/g,'\n')]:text.split(/[\n\uE006\uE007]/);
    parts.forEach((part,i)=>{
      if(part){ el.value=(el.value||'')+part; emit(el,'input',{data:part}); }
      if(i<parts.length-1 && emit(el,'keydown',{key:'Enter',code:'Enter'})) { emit(el,'change'); enter(el); }
    });
  });
  // What is selected in a field, which typing replaces.
  const picked=new WeakMap();
  const isField=el=>el.localName==='input'||el.localName==='textarea';
  const range=el=>{
    const length=el.value.length, [from,to]=picked.get(el)??[length,length];
    return [Math.min(from,length),Math.min(to,length)];
  };
  define(HTMLElement.prototype,'select',function select(){
    if(!isField(this)) throw new TypeError('Illegal invocation');
    picked.set(this,[0,this.value.length]);
    emit(this,'select');
  });
  define(HTMLElement.prototype,'setSelectionRange',function setSelectionRange(from,to){
    if(!isField(this)) throw new TypeError('Illegal invocation');
    const end=Math.max(0,to>>>0);
    picked.set(this,[Math.min(from>>>0,end),end]);
  });
  for(const [i,key] of ['selectionStart','selectionEnd'].entries())
    Object.defineProperty(HTMLElement.prototype,key,{configurable:true,
      get(){return isField(this)?range(this)[i]:undefined},
      set(at){if(isField(this)){const now=range(this);now[i]=at>>>0;if(now[0]>now[1])now[1-i]=now[i];picked.set(this,now)}}});
  define(globalThis,'__stintInput',p=>{
    if(p.type?.startsWith('mouse')){
      const el=document.elementFromPoint(p.x,p.y);
      if(!el)return;
      const mods=p.modifiers||0;
      const props={clientX:p.x,clientY:p.y,button:0,altKey:!!(mods&1),ctrlKey:!!(mods&2),metaKey:!!(mods&4),shiftKey:!!(mods&8)};
      if(p.type==='mouseWheel'){
        if(!emit(el,'wheel',{...props,deltaX:p.deltaX??0,deltaY:p.deltaY??0,deltaMode:0})) return;
        let at=el;
        while(at&&!isRoot(at)&&!scrolls(at)) at=at.parentElement;
        (at&&!isRoot(at)?at:globalThis).scrollBy(p.deltaX??0,p.deltaY??0);
        return;
      }
      if(p.type==='mousePressed'){pressed=el; if(emit(el,'mousedown',props)) el.focus?.();}
      else if(p.type==='mouseReleased'){
        emit(el,'mouseup',props);
        if(pressed===el) press(el,props);
        pressed=null;
      }else emit(el,'mousemove',props);
      return;
    }
    const el=document.activeElement;
    if(!el)return;
    if(p.type==='keyUp'){emit(el,'keyup',{key:p.key,code:p.code});return}
    if(p.key && !emit(el,'keydown',{key:p.key,code:p.code}))return;
    if(p.key==='Enter'&&el.localName==='button') return enter(el);
    if(!['input','textarea'].includes(el.localName)||el.hasAttribute('readonly')||el.hasAttribute('disabled'))return;
    if(p.key==='Enter'&&el.localName!=='textarea'){emit(el,'change');enter(el);return}
    if(p.key==='Enter') p.text='\n';
    const erases=p.key==='Backspace'||p.key==='Delete';
    if(!p.text && !erases)return;
    if(!emit(el,'beforeinput',{data:p.text}))return;
    const old=el.value;
    let [from,to]=range(el);
    if(erases && from===to) p.key==='Backspace'?from=Math.max(0,from-1):to++;
    const text=erases?'':p.text;
    el.value=old.slice(0,from)+text+old.slice(to);
    if(from+text.length===el.value.length) picked.delete(el);
    else picked.set(el,[from+text.length,from+text.length]);
    emit(el,'input',{data:p.text});
  });
})();
