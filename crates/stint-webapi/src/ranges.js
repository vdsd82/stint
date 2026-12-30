// Ranges, the selection, and the objects that walk a tree. Run when a page
// first asks for one; `demand.rs` has the names.
(() => {
  'use strict';
  // Text ranges operate on UTF-16 character data and element child offsets.
  const character = n => n.nodeType === 3 || n.nodeType === 8;
  const length = n => character(n) ? n.data.length : n.childNodes.length;
  function ancestors(node) {
    const list=[];
    for (let p=node;p;p=p.parentNode) list.push(p);
    return list.reverse();
  }
  function index(node) {
    if (!node.parentNode) throw new DOMException('No parent','InvalidNodeTypeError');
    return Array.from(node.parentNode.childNodes).indexOf(node);
  }
  function check(node,offset) {
    if (!(node instanceof Node)) throw new TypeError('Expected Node');
    if (!Number.isInteger(offset) || offset<0 || offset>length(node))
      throw new DOMException('Offset out of bounds','IndexSizeError');
  }
  function compare(a,i,b,j) {
    if (a===b) return i-j;
    const left=ancestors(a), right=ancestors(b);
    if (left[0]!==right[0]) return NaN;
    let k=0;
    while (left[k]===right[k]) k++;
    if (k===left.length) return i<=index(right[k]) ? -1 : 1;
    if (k===right.length) return j<=index(left[k]) ? 1 : -1;
    return index(left[k])-index(right[k]);
  }
  // The rectangle the layout has for what holds a range's text.
  const near = node => { for (let n=node; n; n=n.parentNode) if (n.nodeType===1) return n; return null; };
  class AbstractRange {
    constructor(){if (new.target===AbstractRange) throw new TypeError('Illegal constructor');}
  }
  class StaticRange extends AbstractRange {
    constructor(init){
      if (!init || !('startContainer' in init)) throw new TypeError('Expected where the range is');
      super();
      const {startContainer,startOffset,endContainer,endOffset}=init;
      for (const [name,value] of Object.entries({startContainer,startOffset,endContainer,endOffset,
        collapsed:startContainer===endContainer && startOffset===endOffset})) Object.defineProperty(this,name,{value,enumerable:true});
    }
  }
  class Range extends AbstractRange {
    static { ['START_TO_START','START_TO_END','END_TO_END','END_TO_START'].forEach((name,value)=>{
      for (const at of [this,this.prototype]) Object.defineProperty(at,name,{value,enumerable:true}); }); }
    getBoundingClientRect(){
      const element=this.startContainer.isConnected ? near(this.commonAncestorContainer) : null;
      const within=!element || this.collapsed ? null : near(this.startContainer)===near(this.endContainer)
        ? near(this.startContainer.childNodes?.[this.startOffset] ?? this.startContainer) : element;
      return (within ?? element)?.getBoundingClientRect() ?? new DOMRect();
    }
    getClientRects(){
      const rect=this.getBoundingClientRect();
      return Object.assign(this.startContainer.isConnected && !this.collapsed ? [rect] : [],{item(i){return this[i] ?? null}});
    }
    #start=document; #end=document; #from=0; #to=0;
    get startContainer(){return this.#start}
    get endContainer(){return this.#end}
    get startOffset(){return this.#from}
    get endOffset(){return this.#to}
    get collapsed(){return this.#start===this.#end && this.#from===this.#to}
    get commonAncestorContainer(){
      const parents=new Set(ancestors(this.#start));
      for(let n=this.#end;n;n=n.parentNode) if(parents.has(n)) return n;
      return null;
    }
    setStart(n,i){
      check(n,i);
      this.#start=n; this.#from=i;
      if (!(compare(n,i,this.#end,this.#to)<=0)) this.collapse(true);
    }
    setEnd(n,i){
      check(n,i);
      this.#end=n; this.#to=i;
      if (!(compare(this.#start,this.#from,n,i)<=0)) this.collapse(false);
    }
    setStartBefore(n){this.setStart(n.parentNode,index(n))}
    setStartAfter(n){this.setStart(n.parentNode,index(n)+1)}
    setEndBefore(n){this.setEnd(n.parentNode,index(n))}
    setEndAfter(n){this.setEnd(n.parentNode,index(n)+1)}
    selectNode(n){this.setStartBefore(n);this.setEndAfter(n)}
    selectNodeContents(n){this.setStart(n,0);this.setEnd(n,length(n))}
    collapse(start=false){
      if(start){this.#end=this.#start;this.#to=this.#from}
      else{this.#start=this.#end;this.#from=this.#to}
    }
    cloneRange(){
      const copy=new Range();
      copy.setStart(this.#start,this.#from);copy.setEnd(this.#end,this.#to);
      return copy;
    }
    createContextualFragment(html){
      const t=document.createElement('template');
      t.innerHTML=html;
      // Markup's scripts are dead, but not those of a fragment made here.
      for (const old of t.content.querySelectorAll('script')) {
        const live=document.createElement('script');
        for (const {name,value} of old.attributes) live.setAttribute(name,value);
        live.textContent=old.textContent;
        old.replaceWith(live);
      }
      return t.content;
    }
    // What of the tree is in the range: whole nodes, and parts of those at
    // its ends. It is read before anything moves.
    #plan(node){
      const from=node===this.#start?this.#from:0;
      if (character(node)) return {node,from,to:node===this.#end?this.#to:length(node)};
      const kids=[];
      Array.from(node.childNodes).forEach((kid,i)=>{
        if (!(compare(node,i,this.#end,this.#to)<0 && compare(node,i+1,this.#start,this.#from)>0)) return;
        const whole=compare(node,i,this.#start,this.#from)>=0 && compare(node,i+1,this.#end,this.#to)<=0;
        kids.push(whole?{node:kid,whole}:this.#plan(kid));
      });
      return {node,kids};
    }
    #take(copy,move){
      const made=document.createDocumentFragment();
      const root=this.commonAncestorContainer;
      if (this.collapsed || !root) return made;
      const plan=this.#plan(root);
      let at=[this.#start,this.#from];
      if (move && !this.#start.contains(this.#end)) {
        let n=this.#start;
        while (!n.parentNode.contains(this.#end)) n=n.parentNode;
        at=[n.parentNode,index(n)+1];
      }
      const part=p=>{
        if (p.whole) {
          if (move) p.node.remove();
          return !copy ? null : move ? p.node : p.node.cloneNode(true);
        }
        if (p.kids) {
          const shell=copy ? p.node.cloneNode(false) : null;
          for (const kid of p.kids) { const n=part(kid); if (n) shell.appendChild(n); }
          return shell;
        }
        const text=p.node.data;
        let piece=null;
        if (copy) { piece=p.node.cloneNode(false); piece.data=text.slice(p.from,p.to); }
        if (move) p.node.data=text.slice(0,p.from)+text.slice(p.to);
        return piece;
      };
      for (const p of plan.kids ?? [plan]) { const n=part(p); if (n) made.appendChild(n); }
      if (move) { [this.#start,this.#from]=at; this.collapse(true); }
      return made;
    }
    cloneContents(){return this.#take(true,false)}
    extractContents(){return this.#take(true,true)}
    deleteContents(){this.#take(false,true)}
    insertNode(node){
      let parent=this.#start, before;
      const collapsed=this.collapsed;
      if (character(parent)) { before=parent.splitText(this.#from); parent=before.parentNode; }
      else before=parent.childNodes[this.#from] ?? null;
      const last=node.nodeType===11 ? node.lastChild : node;
      parent.insertBefore(node,before);
      if (collapsed && last) { this.#end=parent; this.#to=index(last)+1; }
    }
    surroundContents(parent){
      const inside=this.extractContents();
      parent.replaceChildren();
      this.insertNode(parent);
      parent.append(inside);
      this.selectNode(parent);
    }
    comparePoint(n,i){
      check(n,i);
      return compare(n,i,this.#start,this.#from)<0 ? -1 : compare(n,i,this.#end,this.#to)>0 ? 1 : 0;
    }
    isPointInRange(n,i){return ancestors(n)[0]===ancestors(this.#start)[0] && this.comparePoint(n,i)===0}
    intersectsNode(n){
      if (!n.parentNode) return ancestors(this.#start)[0]===n;
      const i=index(n);
      return compare(n.parentNode,i,this.#end,this.#to)<0 && compare(n.parentNode,i+1,this.#start,this.#from)>0;
    }
    compareBoundaryPoints(how,other){
      const [mine,theirs]=[[this.#start,this.#from,other.startContainer,other.startOffset],[this.#end,this.#to,other.startContainer,other.startOffset],
        [this.#end,this.#to,other.endContainer,other.endOffset],[this.#start,this.#from,other.endContainer,other.endOffset]].map(p=>[p.slice(0,2),p.slice(2)])[how];
      return Math.sign(compare(...mine,...theirs));
    }
    detach(){}
    toString(){
      if (this.collapsed || !this.commonAncestorContainer) return '';
      const text=[], stack=[this.commonAncestorContainer];
      while(stack.length){
        const n=stack.pop();
        if (n.nodeType===3) {
          text.push(n.data.slice(n===this.#start?this.#from:0,n===this.#end?this.#to:undefined));
          continue;
        }
        const children=n.childNodes;
        const first=n===this.#start?this.#from:0;
        for(let i=(n===this.#end?this.#to:children.length)-1;i>=first;i--){
          if (compare(n,i,this.#end,this.#to)<0 && compare(n,i+1,this.#start,this.#from)>0)
            stack.push(children[i]);
        }
      }
      return text.join('');
    }
  }

  // One selection for the document, holding at most one range, and which
  // end of it was put there first.
  let selected = null, backward = false;
  const select = (range, reversed = false) => { selected = range; backward = reversed; };
  const between = (node, from, other, to) => {
    check(node, from);
    check(other, to);
    const range = new Range(), reversed = compare(node, from, other, to) > 0;
    const [first, last] = reversed ? [[other, to], [node, from]] : [[node, from], [other, to]];
    range.setStart(...first);
    range.setEnd(...last);
    select(range, reversed);
  };
  const make = {};
  class Selection {
    constructor(key){if (key!==make) throw new TypeError('Illegal constructor')}
    get rangeCount(){return selected ? 1 : 0}
    get isCollapsed(){return selected?.collapsed ?? true}
    get type(){return !selected ? 'None' : selected.collapsed ? 'Caret' : 'Range'}
    get direction(){return !selected || selected.collapsed ? 'none' : backward ? 'backward' : 'forward'}
    get anchorNode(){return (backward ? selected?.endContainer : selected?.startContainer) ?? null}
    get anchorOffset(){return (backward ? selected?.endOffset : selected?.startOffset) ?? 0}
    get focusNode(){return (backward ? selected?.startContainer : selected?.endContainer) ?? null}
    get focusOffset(){return (backward ? selected?.startOffset : selected?.endOffset) ?? 0}
    get baseNode(){return this.anchorNode}
    get baseOffset(){return this.anchorOffset}
    get extentNode(){return this.focusNode}
    get extentOffset(){return this.focusOffset}
    getRangeAt(i){
      if (i !== 0 || !selected) throw new DOMException('No such range','IndexSizeError');
      return selected;
    }
    getComposedRanges(){return selected ? [new StaticRange(selected)] : []}
    addRange(range){
      if (!(range instanceof Range)) throw new TypeError('Expected a Range');
      if (!selected) select(range);
    }
    removeRange(range){
      if (range !== selected) throw new DOMException('Not selected','NotFoundError');
      select(null);
    }
    removeAllRanges(){select(null)}
    empty(){select(null)}
    collapse(node,offset=0){if (node === null) select(null); else between(node,offset,node,offset)}
    setPosition(node,offset=0){this.collapse(node,offset)}
    #edge(start){
      if (!selected) throw new DOMException('Nothing is selected','InvalidStateError');
      const range=selected.cloneRange();
      range.collapse(start);
      select(range);
    }
    collapseToStart(){this.#edge(true)}
    collapseToEnd(){this.#edge(false)}
    extend(node,offset=0){
      if (!selected) throw new DOMException('Nothing is selected','InvalidStateError');
      between(this.anchorNode,this.anchorOffset,node,offset);
    }
    setBaseAndExtent(node,from,other,to){between(node,from,other,to)}
    selectAllChildren(node){
      const range=new Range();
      range.selectNodeContents(node);
      select(range);
    }
    containsNode(node,partly=false){
      if (!selected || !node.parentNode || ancestors(node)[0]!==ancestors(selected.startContainer)[0]) return false;
      const at=index(node), {startContainer,startOffset,endContainer,endOffset}=selected;
      if (compare(node.parentNode,at,startContainer,startOffset)>=0 && compare(node.parentNode,at+1,endContainer,endOffset)<=0) return true;
      // A text that is only partly selected counts, as in Chromium.
      return selected.intersectsNode(node) && (partly || node.nodeType===3);
    }
    deleteFromDocument(){selected?.deleteContents()}
    // By characters within one text; there are no lines or words to go by.
    modify(how,direction,by){
      const {focusNode,focusOffset}=this;
      if (!focusNode || by!=='character') return;
      const to=focusOffset+(/^(backward|left)$/.test(direction) ? -1 : 1);
      if (to<0 || to>length(focusNode)) return;
      if (how==='extend') this.extend(focusNode,to); else this.collapse(focusNode,to);
    }
    toString(){return selected?.toString() ?? ''}
  }
  const selection=new Selection(make);

  class NodeIterator { constructor(){throw new TypeError('Illegal constructor')} }
  class TreeWalker { constructor(){throw new TypeError('Illegal constructor')} }
  // Walks `root` and what is below it in document order, in both directions.
  function createNodeIterator(root, whatToShow=0xffffffff, filter=null) {
    if (!(root instanceof Node)) throw new TypeError('Expected Node');
    let reference=root, before=true;
    const following = node => {
      if (node.firstChild) return node.firstChild;
      for (; node && node!==root; node=node.parentNode) if (node.nextSibling) return node.nextSibling;
      return null;
    };
    const preceding = node => {
      if (node===root) return null;
      let previous=node.previousSibling;
      if (!previous) return node.parentNode;
      while (previous.lastChild) previous=previous.lastChild;
      return previous;
    };
    const accepts = node => (whatToShow & (1 << (node.nodeType-1))) &&
      (!filter || (typeof filter === 'function' ? filter(node) : filter.acceptNode(node)) === 1);
    function traverse(forward) {
      let node=reference, side=before;
      for (;;) {
        if (side===forward) side=!forward;
        else node=forward ? following(node) : preceding(node);
        if (!node) return null;
        if (accepts(node)) { reference=node; before=side; return node; }
      }
    }
    return Object.setPrototypeOf({root, whatToShow, filter,
      get referenceNode(){return reference},
      get pointerBeforeReferenceNode(){return before},
      nextNode:()=>traverse(true), previousNode:()=>traverse(false), detach(){}},NodeIterator.prototype);
  }
  function createTreeWalker(root, whatToShow=0xffffffff, filter=null) {
    if (!(root instanceof Node)) throw new TypeError('Expected Node');
    // 1 takes a node, 2 leaves it with all below it, 3 leaves only it.
    const ask = node => !(whatToShow & (1 << (node.nodeType-1))) ? 3 : !filter ? 1 :
      typeof filter === 'function' ? filter(node) : filter.acceptNode(node);
    const child = (walker, first, next) => {
      let node = walker.currentNode[first];
      while (node) {
        const answer = ask(node);
        if (answer === 1) return walker.currentNode = node;
        if (answer === 3 && node[first]) { node = node[first]; continue; }
        while (!node[next]) {
          node = node.parentNode;
          if (!node || node === root || node === walker.currentNode) return null;
        }
        node = node[next];
      }
      return null;
    };
    const sibling = (walker, first, next) => {
      let node = walker.currentNode;
      while (node && node !== root) {
        let other = node[next];
        while (other) {
          node = other;
          const answer = ask(node);
          if (answer === 1) return walker.currentNode = node;
          other = answer === 3 && node[first] || node[next];
        }
        node = node.parentNode;
        if (!node || node === root || ask(node) === 1) return null;
      }
      return null;
    };
    return Object.setPrototypeOf({root,whatToShow,filter,currentNode:root,
      firstChild() { return child(this,'firstChild','nextSibling'); },
      lastChild() { return child(this,'lastChild','previousSibling'); },
      nextSibling() { return sibling(this,'firstChild','nextSibling'); },
      previousSibling() { return sibling(this,'lastChild','previousSibling'); },
      parentNode() {
        let node = this.currentNode;
        while (node && node !== root) {
          node = node.parentNode;
          if (node && ask(node) === 1) return this.currentNode = node;
        }
        return null;
      },
      previousNode() {
        let node = this.currentNode;
        while (node && node !== root) {
          let other = node.previousSibling;
          while (other) {
            node = other;
            let answer = ask(node);
            while (answer !== 2 && node.lastChild) { node = node.lastChild; answer = ask(node); }
            if (answer === 1) return this.currentNode = node;
            other = node.previousSibling;
          }
          node = node.parentNode;
          if (node && ask(node) === 1) return this.currentNode = node;
        }
        return null;
      },
      nextNode() {
      let node=this.currentNode, descend=true;
      while (node) {
        if (descend && node.firstChild) node=node.firstChild;
        else {
          while (node && node!==root && !node.nextSibling) node=node.parentNode;
          if (!node || node===root) return null;
          node=node.nextSibling;
        }
        const decision = ask(node);
        if (decision===1) return this.currentNode=node;
        descend=decision!==2;
      }
      return null;
    }},TreeWalker.prototype);
  }

  const all={Range,StaticRange,AbstractRange,Selection,NodeIterator,TreeWalker};
  for (const [name,made] of Object.entries(all)) Object.defineProperty(made.prototype,Symbol.toStringTag,{value:name,configurable:true});
  return {...all,createNodeIterator,createTreeWalker,createRange(){return new Range()},
    getSelection(){return this.defaultView===null ? null : selection}};
})
