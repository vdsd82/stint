// Compact DOM outline, not a computed accessibility tree. No input values,
// page URLs, arbitrary attributes or persistent handles in the result.
// `shown` is what hidden.js returns: what the page's styles hide is left out.
(scope, interactive, limit) => {
  const {gone, veiled, silent, isRemoved} = shown;
  const root = scope ? document.querySelector(scope) : document.body;
  if (!root) throw Error('No matching snapshot root');
  const controls = new Set(['button','link','checkbox','radio','textbox','searchbox',
    'combobox','listbox','switch','slider','spinbutton','tab','menuitem','option']);
  const implicit = {__proto__:null,a:'link',button:'button',textarea:'textbox',select:'combobox',
    summary:'button',nav:'navigation',main:'main',article:'article',form:'form',
    img:'img',table:'table',progress:'progressbar',output:'status'};
  const inputs = {__proto__:null,button:'button',reset:'button',submit:'button',checkbox:'checkbox',
    radio:'radio',range:'slider',number:'spinbutton',search:'searchbox'};
  const short = text => (text || '').replace(/\s+/g,' ').trim().slice(0,140);
  const attr = (el,key) => el.getAttribute(key) || '';
  // Leaves out all that is inside as well. An invisible element is not one of
  // these, as what is inside it may be visible again.
  const hidden = el => gone.has(el) || attr(el,'aria-hidden')==='true' ||
    (el.localName==='input' && attr(el,'type').toLowerCase()==='hidden');
  const content = el => {
    let text='';
    const pending=el && !isRemoved(el) ? [el] : [];
    while(pending.length && text.length<200) {
      const node=pending.pop();
      if (node.nodeType===3 && !(veiled.size && veiled.has(node.parentNode))) text+=node.textContent.slice(0,200);
      if (node.nodeType!==1 || hidden(node) ||
          silent.has(node.localName) || ['textarea','input','select'].includes(node.localName)) continue;
      const children=node.childNodes;
      for(let i=children.length-1;i>=0;i--) pending.push(children[i]);
    }
    return short(text);
  };
  const labels = new Map();
  for (const label of document.querySelectorAll('label[for]'))
    labels.set(attr(label,'for'),label);
  function name(el,role) {
    const refs=short(attr(el,'aria-labelledby'));
    const labelled=refs && refs.split(' ').map(id=>content(document.getElementById(id))).join(' ');
    return short(labelled || attr(el,'aria-label') || content(labels.get(el.id)) ||
      (controls.has(role) && content(el.closest('label'))) || attr(el,'alt') ||
      ((controls.has(role) || ['heading','status','alert'].includes(role)) && content(el)) ||
      attr(el,'placeholder') || attr(el,'title'));
  }
  function selector(el) {
    const parts=[];
    while(el && el.nodeType===1) {
      const id=attr(el,'id');
      if(/^[A-Za-z_][\w-]{0,63}$/.test(id) && document.querySelectorAll('#'+id).length===1) {
        parts.unshift('#'+id);
        break;
      }
      const parent=el.parentElement;
      if (!parent) {parts.unshift(el.localName);break}
      const index=Array.from(parent.children).indexOf(el)+1;
      parts.unshift(':nth-child('+index+')');
      el=parent;
    }
    return parts.join(' > ');
  }
  const nodes=[];
  const stack=[root];
  for(let p=root.parentElement;p;p=p.parentElement)
    if(hidden(p)) return {nodes,truncated:false};
  while(stack.length) {
    const el=stack.pop(), tag=el.localName;
    if(hidden(el) || silent.has(tag)) continue;
    const children=el.children;
    for(let i=children.length-1;i>=0;i--) stack.push(children[i]);
    if(veiled.has(el)) continue;
    const type=attr(el,'type').toLowerCase();
    const role=short(attr(el,'role')).split(' ')[0] || (tag==='input' ? inputs[type] || 'textbox' :
      /^h[1-6]$/.test(tag) ? 'heading' : tag==='a' && !el.hasAttribute('href') ? '' : implicit[tag]);
    if(!role || role==='none' || role==='presentation' || (interactive && !controls.has(role))) continue;
    if(nodes.length===limit) return {nodes,truncated:true};
    const item={selector:selector(el),role,name:name(el,role)};
    if(role==='heading') item.level=Number(attr(el,'aria-level') || tag[1]) || 0;
    if(el.hasAttribute('disabled') || attr(el,'aria-disabled')==='true') item.disabled=true;
    if(el.hasAttribute('required') || attr(el,'aria-required')==='true') item.required=true;
    if(type==='checkbox' || type==='radio') item.checked=!!el.checked;
    for (const key of ['expanded','checked','selected','pressed']) {
      const state=attr(el,'aria-'+key);
      if(state==='true' || state==='false') item[key]=state==='true';
      if(state==='mixed') item[key]=state;
    }
    nodes.push(item);
  }
  return {nodes,truncated:false};
}
