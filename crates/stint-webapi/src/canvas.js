((binary,decode,contexts,rgba) => {
  'use strict';
  function checked(width,height) {
    if(!Number.isInteger(width)||!Number.isInteger(height)||width<0||height<0||width>4194304||height>4194304||width*height>4194304)
      throw new DOMException('Invalid image dimensions','IndexSizeError');
    return width*height*4;
  }
  class ImageData {
    constructor(first,second,third) {
      const data=first instanceof Uint8ClampedArray?first:null;
      this.width=data?second:first;
      this.height=data?third??data.length/(4*second):second;
      const size=checked(this.width,this.height);
      if(data && data.length!==size) throw new DOMException('Wrong buffer size','IndexSizeError');
      this.data=data??new Uint8ClampedArray(size);
      this.colorSpace='srgb';
    }
  }
  class CanvasGradient {
    stops=[];
    constructor(shape){Object.assign(this,shape);}
    addColorStop(offset,color){
      if(!(offset>=0&&offset<=1))throw new DOMException('Bad offset','IndexSizeError');
      this.stops.push([+offset,rgba(color)]);
      this.stops.sort((a,b)=>a[0]-b[0]);
    }
  }
  const identity=[1,0,0,1,0,0];
  const finite=Number.isFinite;
  const times=([u,v,w,z,x,y],[a,b,c,d,e,f])=>[u*a+w*b,v*a+z*b,u*c+w*d,v*c+z*d,u*e+w*f+x,v*e+z*f+y];
  const through=([a,b,c,d,e,f],x,y)=>[a*x+c*y+e,b*x+d*y+f];
  const matrixOf=m=>[m?.a??m?.m11??1,m?.b??m?.m12??0,m?.c??m?.m21??0,m?.d??m?.m22??1,m?.e??m?.m41??0,m?.f??m?.m42??0].map(Number);
  class CanvasPattern {
    #matrix=identity;
    constructor(image,repeat){this.image=image;this.repeat=repeat;}
    setTransform(matrix){const m=matrixOf(matrix);if(m.every(finite))this.#matrix=m;}
    static at(pattern,matrix){return times(matrix,pattern.#matrix);}
  }
  const patternAt=CanvasPattern.at;
  delete CanvasPattern.at;
  class TextMetrics {constructor(all){Object.assign(this,all);}}
  // The path methods that a context and a `Path2D` share. Each keeps its
  // path as [op, x, y, ...], op being 0 to move, 1 for a line, 2 and 3 for
  // curves and 4 to close, with the points where its matrix puts them.
  const trace=Symbol();
  class Trace {
    closePath(){const {path}=this[trace];if(path.length)path.push([4]);}
    moveTo(x,y){x=+x;y=+y;const t=this[trace];if(finite(x+y))t.path.push([0,...through(t.matrix,x,y)]);}
    lineTo(x,y){x=+x;y=+y;const t=this[trace];if(finite(x+y))t.path.push([t.path.length?1:0,...through(t.matrix,x,y)]);}
    quadraticCurveTo(a,b,x,y){
      a=+a;b=+b;x=+x;y=+y;
      if(!finite(a+b+x+y))return;
      const {path,matrix}=this[trace];
      if(!path.length)this.moveTo(a,b);
      path.push([2,...through(matrix,a,b),...through(matrix,x,y)]);
    }
    bezierCurveTo(a,b,c,d,x,y){
      a=+a;b=+b;c=+c;d=+d;x=+x;y=+y;
      if(!finite(a+b+c+d+x+y))return;
      const {path,matrix}=this[trace];
      if(!path.length)this.moveTo(a,b);
      path.push([3,...through(matrix,a,b),...through(matrix,c,d),...through(matrix,x,y)]);
    }
    rect(x,y,w,h){
      x=+x;y=+y;w=+w;h=+h;
      if(!finite(x+y+w+h))return;
      this.moveTo(x,y);this.lineTo(x+w,y);this.lineTo(x+w,y+h);this.lineTo(x,y+h);this.closePath();
    }
    roundRect(x,y,w,h,radii=0){
      x=+x;y=+y;w=+w;h=+h;
      if(!finite(x+y+w+h))return;
      const given=typeof radii==='object'&&radii!==null&&Symbol.iterator in radii?[...radii]:[radii];
      if(!given.length||given.length>4)throw new RangeError(`${given.length} radii provided. Between one and four radii are necessary.`);
      const all=given.map(r=>typeof r==='object'&&r!==null?[+(r.x??0),+(r.y??0)]:[+r,+r]);
      if(!all.flat().every(finite))return;
      if(all.flat().some(r=>r<0))throw new RangeError('Radius value is negative.');
      let [a,b=a,c=a,d=b]=all.map(r=>[...r]);
      // From the top left corner, as the sides go.
      let corners=[a,b,c,d].map(r=>[...r]);
      if(w<0){x+=w;w=-w;corners=[corners[1],corners[0],corners[3],corners[2]];}
      if(h<0){y+=h;h=-h;corners=[corners[3],corners[2],corners[1],corners[0]];}
      [a,b,c,d]=corners;
      const fit=Math.min(1,w/(a[0]+b[0]),h/(b[1]+c[1]),w/(c[0]+d[0]),h/(a[1]+d[1]));
      if(fit<1)corners.forEach(r=>{r[0]*=fit;r[1]*=fit;});
      const k=1-0.5522847498;
      this.moveTo(x+a[0],y);
      this.lineTo(x+w-b[0],y);
      this.bezierCurveTo(x+w-b[0]*k,y,x+w,y+b[1]*k,x+w,y+b[1]);
      this.lineTo(x+w,y+h-c[1]);
      this.bezierCurveTo(x+w,y+h-c[1]*k,x+w-c[0]*k,y+h,x+w-c[0],y+h);
      this.lineTo(x+d[0],y+h);
      this.bezierCurveTo(x+d[0]*k,y+h,x,y+h-d[1]*k,x,y+h-d[1]);
      this.lineTo(x,y+a[1]);
      this.bezierCurveTo(x,y+a[1]*k,x+a[0]*k,y,x+a[0],y);
      this.closePath();
      this.moveTo(x,y);
    }
    arc(x,y,r,start,end,ccw=false){this.ellipse(x,y,r,r,0,start,end,ccw);}
    ellipse(x,y,rx,ry,rotation,start,end,ccw=false){
      x=+x;y=+y;rx=+rx;ry=+ry;rotation=+rotation;start=+start;end=+end;
      if(!finite(x+y+rx+ry+rotation+start+end))return;
      if(rx<0||ry<0)throw new DOMException('Negative radius','IndexSizeError');
      const turn=2*Math.PI;
      let angle=end-start;
      if(ccw)angle=angle<=-turn?-turn:angle>0?angle%turn-turn:angle;
      else angle=angle>=turn?turn:angle<0?angle%turn+turn:angle;
      const count=Math.min(1024,Math.max(1,Math.ceil(Math.abs(angle)*Math.sqrt(Math.max(rx,ry,1)*2))));
      const c=Math.cos(rotation),s=Math.sin(rotation);
      for(let i=0;i<=count;i++){
        const t=start+angle*i/count,u=rx*Math.cos(t),v=ry*Math.sin(t);
        this.lineTo(x+c*u-s*v,y+s*u+c*v);
      }
    }
    arcTo(x1,y1,x2,y2,r){
      x1=+x1;y1=+y1;x2=+x2;y2=+y2;r=+r;
      if(!finite(x1+y1+x2+y2+r))return;
      if(r<0)throw new DOMException('Negative radius','IndexSizeError');
      const {path,matrix}=this[trace];
      if(!path.length)return this.moveTo(x1,y1);
      const [x0,y0]=back(matrix,...lastOf(path))??[x1,y1];
      const ux=x0-x1,uy=y0-y1,vx=x2-x1,vy=y2-y1;
      const u=Math.hypot(ux,uy),v=Math.hypot(vx,vy),cross=ux*vy-uy*vx;
      if(!u||!v||!r||Math.abs(cross)<1e-9*u*v)return this.lineTo(x1,y1);
      // The circle touches both lines, this far from where they meet.
      const half=Math.acos(Math.max(-1,Math.min(1,(ux*vx+uy*vy)/(u*v))))/2;
      const far=r/Math.tan(half),out=r/Math.sin(half);
      const mx=ux/u+vx/v,my=uy/u+vy/v,m=Math.hypot(mx,my);
      const cx=x1+mx/m*out,cy=y1+my/m*out;
      const from=Math.atan2(y1+uy/u*far-cy,x1+ux/u*far-cx),to=Math.atan2(y1+vy/v*far-cy,x1+vx/v*far-cx);
      this.arc(cx,cy,r,from,to,cross>0);
    }
  }
  // Where a path stands, and where that is before a matrix.
  function lastOf(path){
    let at=path.length-1;
    if(path[at][0]===4)while(at&&path[at][0]!==0)at--;
    return path[at].slice(-2);
  }
  function back([a,b,c,d,e,f],x,y){
    const det=a*d-b*c;
    return det?[(d*(x-e)-c*(y-f))/det,(a*(y-f)-b*(x-e))/det]:null;
  }
  const moved=(path,matrix)=>matrix===identity?path:path.map(([op,...at])=>{
    const out=[op];
    for(let i=0;i<at.length;i+=2)out.push(...through(matrix,at[i],at[i+1]));
    return out;
  });
  class Path2D {
    constructor(path){
      Object.defineProperty(this,trace,{value:{path:[],matrix:identity}});
      if(path instanceof Path2D)this.addPath(path);
      else if(path!==undefined)read(String(path),this);
    }
    addPath(path,matrix){
      const m=matrixOf(matrix);
      if(m.every(finite))for(const segment of moved(path[trace].path,m))this[trace].path.push(segment);
    }
  }
  // Draw what an SVG `d` attribute says, as far as it can be read.
  function read(source,to){
    let at=0,command='',before='';
    const take=pattern=>{
      pattern.lastIndex=at;
      const found=pattern.exec(source);
      if(found)at=pattern.lastIndex;
      return found?.[1];
    };
    const letter=/[\s,]*([mlhvcsqtaz])/iy,number=/[\s,]*([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)/iy,flag=/[\s,]*([01])/y;
    const counts={M:2,L:2,H:1,V:1,C:6,S:4,Q:4,T:2,A:7,Z:0};
    let x=0,y=0,startX=0,startY=0,cx=0,cy=0;
    for(;;){
      const next=take(letter);
      // What follows the first point of a move are lines.
      if(next)command=next;else if(command==='M')command='L';else if(command==='m')command='l';
      const kind=command.toUpperCase();
      if(!next&&(!kind||kind==='Z')||!before&&kind!=='M')return;
      const v=[];
      for(let i=0;i<counts[kind];i++){
        const found=take(kind==='A'&&(i===3||i===4)?flag:number);
        if(found===undefined)return;
        v.push(+found);
      }
      if(command!==kind){
        if(kind==='V')v[0]+=y;
        else if(kind==='A'){v[5]+=x;v[6]+=y;}
        else for(let i=0;i<v.length;i++)v[i]+=i%2?y:x;
      }
      const end=kind==='H'?[v[0],y]:kind==='V'?[x,v[0]]:kind==='Z'?[startX,startY]:v.slice(-2);
      // The control point that `S` and `T` go on from, mirrored.
      const mirrored=('CS'.includes(before)&&kind==='S'||'QT'.includes(before)&&kind==='T')&&before?[2*x-cx,2*y-cy]:[x,y];
      if(kind==='M'){to.moveTo(...end);[startX,startY]=end;}
      else if('LHV'.includes(kind))to.lineTo(...end);
      else if(kind==='C'){to.bezierCurveTo(...v);cx=v[2];cy=v[3];}
      else if(kind==='S'){to.bezierCurveTo(...mirrored,...v);cx=v[0];cy=v[1];}
      else if(kind==='Q'){to.quadraticCurveTo(...v);cx=v[0];cy=v[1];}
      else if(kind==='T'){[cx,cy]=mirrored;to.quadraticCurveTo(cx,cy,...v);}
      else if(kind==='A')arcOf(to,x,y,...v);
      else to.closePath();
      [x,y]=end;
      before=kind;
    }
  }
  // An arc between two points, as SVG gives it, by its center.
  function arcOf(to,x1,y1,rx,ry,turned,large,sweep,x2,y2){
    rx=Math.abs(rx);ry=Math.abs(ry);
    if(!rx||!ry||x1===x2&&y1===y2)return to.lineTo(x2,y2);
    const phi=turned*Math.PI/180,c=Math.cos(phi),s=Math.sin(phi);
    const dx=(x1-x2)/2,dy=(y1-y2)/2,px=c*dx+s*dy,py=c*dy-s*dx;
    const over=Math.sqrt((px/rx)**2+(py/ry)**2);
    if(over>1){rx*=over;ry*=over;}
    const part=(rx*py)**2+(ry*px)**2;
    const k=(large===sweep?-1:1)*Math.sqrt(Math.max(0,((rx*ry)**2-part)/part));
    const qx=k*rx*py/ry,qy=-k*ry*px/rx;
    const from=Math.atan2((py-qy)/ry,(px-qx)/rx),until=Math.atan2((-py-qy)/ry,(-px-qx)/rx);
    to.ellipse(c*qx-s*qy+(x1+x2)/2,s*qx+c*qy+(y1+y2)/2,rx,ry,phi,from,until,!sweep);
    to.lineTo(x2,y2);
  }
  // The straight lines a path comes to, each of its parts a list of points.
  function flat(path){
    const parts=[];
    let now=null;
    const start=p=>{now=[p];now.closed=false;parts.push(now);};
    for(const [op,...v] of path){
      if(op===0){start(v);continue;}
      if(op===4){if(now){now.closed=true;start(now[0]);}continue;}
      if(!now)start(v.slice(0,2));
      if(op===1){now.push(v);continue;}
      const [x,y]=now.at(-1);
      for(let i=1;i<=16;i++){
        const t=i/16,u=1-t;
        now.push(op===2?[u*u*x+2*u*t*v[0]+t*t*v[2],u*u*y+2*u*t*v[1]+t*t*v[3]]
          :[u**3*x+3*u*u*t*v[0]+3*u*t*t*v[2]+t**3*v[4],u**3*y+3*u*u*t*v[1]+3*u*t*t*v[3]+t**3*v[5]]);
      }
    }
    return parts;
  }
  const glyphs=new Map();
  function glyph(ch,size){
    const key=size+':'+ch;
    if(!glyphs.has(key)){
      if(glyphs.size>=128)glyphs.clear();
      // Without a font nothing is drawn, and a letter is taken to be as wide
      // as most are.
      let made=[size/2,0,0,0,0,''];
      try{made=JSON.parse(binary('glyph','',ch,size));}catch{}
      glyphs.set(key,made);
    }
    return glyphs.get(key);
  }
  // What `save` keeps, and what each is to begin with. Shadows, filters and
  // `globalCompositeOperation` are only kept: nothing is drawn by them.
  const settings={
    fillStyle:'#000000',strokeStyle:'#000000',globalAlpha:1,globalCompositeOperation:'source-over',filter:'none',
    lineWidth:1,lineCap:'butt',lineJoin:'miter',miterLimit:10,lineDashOffset:0,
    font:'10px sans-serif',textAlign:'start',textBaseline:'alphabetic',direction:'ltr',letterSpacing:'0px',wordSpacing:'0px',fontKerning:'auto',
    shadowBlur:0,shadowColor:'rgba(0, 0, 0, 0)',shadowOffsetX:0,shadowOffsetY:0,imageSmoothingEnabled:true,imageSmoothingQuality:'low',
  };
  const names=Object.keys(settings);
  // The style that clears what it is drawn on.
  const nothing=Symbol();
  const isShape=style=>style instanceof CanvasGradient||style instanceof CanvasPattern;
  class CanvasRenderingContext2D {
    #stack=[];
    #dash=[];
    // How much of each pixel may be drawn on, when a clip says.
    #clip=null;
    constructor(canvas){
      this.canvas=canvas;
      Object.defineProperty(this,trace,{value:{path:[],matrix:identity}});
      this.reset();
    }
    get #path(){return this[trace].path;}
    set #path(path){this[trace].path=path;}
    get #matrix(){return this[trace].matrix;}
    set #matrix(matrix){this[trace].matrix=matrix;}
    reset(){
      this.image=new ImageData(this.canvas.width,this.canvas.height);
      Object.assign(this,settings);
      this.#matrix=identity;
      this.#stack=[];
      this.#dash=[];
      this.#clip=null;
      this.beginPath();
    }
    save(){this.#stack.push([names.map(name=>this[name]),this.#matrix,this.#dash,this.#clip]);}
    restore(){
      if(!this.#stack.length)return;
      let values;
      [values,this.#matrix,this.#dash,this.#clip]=this.#stack.pop();
      names.forEach((name,i)=>{this[name]=values[i];});
    }
    isContextLost(){return false;}
    getContextAttributes(){return {alpha:true,colorSpace:'srgb',desynchronized:false,willReadFrequently:false};}
    drawFocusIfNeeded(){}
    getTransform(){const [a,b,c,d,e,f]=this.#matrix;return {a,b,c,d,e,f};}
    resetTransform(){this.#matrix=identity;}
    setTransform(a=1,b=0,c=0,d=1,e=0,f=0){
      const m=a!==null&&typeof a==='object'?matrixOf(a):[a,b,c,d,e,f].map(Number);
      if(m.every(finite))this.#matrix=m.every((n,i)=>n===identity[i])?identity:m;
    }
    transform(...m){this.setTransform(...times(this.#matrix,m.map(Number)));}
    translate(x,y){this.transform(1,0,0,1,x,y);}
    scale(x,y){this.transform(x,0,0,y,0,0);}
    rotate(angle){const c=Math.cos(angle),s=Math.sin(angle);this.transform(c,s,-s,c,0,0);}
    #point(x,y){return through(this.#matrix,x,y);}
    // How much longer the matrix makes a line, sides taken together.
    #scale(){const [a,b,c,d]=this.#matrix;return Math.sqrt(Math.abs(a*d-b*c));}
    beginPath(){this.#path=[];}
    createLinearGradient(x,y,u,v){return new CanvasGradient({points:[...this.#point(x,y),...this.#point(u,v)]});}
    createRadialGradient(x,y,r,u,v,R){
      if(r<0||R<0)throw new DOMException('Negative radius','IndexSizeError');
      // From the smaller circle to the larger one, which it starts within.
      const points=r<=R?[x,y,u,v]:[u,v,x,y],large=Math.max(r,R);
      return new CanvasGradient({points:[...this.#point(points[0],points[1]),...this.#point(points[2],points[3])],
        radius:large*this.#scale(),inner:large?Math.min(r,R)/large:0,inward:r>R});
    }
    createConicGradient(angle,x,y){
      const [a,b]=this.#matrix;
      return new CanvasGradient({around:[+angle+Math.atan2(b,a),...this.#point(x,y)]});
    }
    createPattern(source,repeat){
      repeat=repeat===null||repeat===''?'repeat':String(repeat);
      if(!['repeat','repeat-x','repeat-y','no-repeat'].includes(repeat))throw new DOMException('Bad repetition','SyntaxError');
      const image=contexts.get(source)?.image??(source?.localName==='canvas'?new ImageData(source.width,source.height):null);
      // As for an image that has not loaded: none is decoded here.
      if(!image)return null;
      if(!image.width||!image.height)throw new DOMException('The canvas is empty','InvalidStateError');
      return new CanvasPattern({width:image.width,height:image.height,data:image.data.slice()},repeat);
    }
    // What to draw with, and the pixels of a pattern.
    #ink(ink){
      if(ink instanceof CanvasPattern){
        const {image,repeat}=ink;
        return [{pattern:[image.width,image.height],repeat,matrix:patternAt(ink,this.#matrix)},image.data];
      }
      if(!(ink instanceof CanvasGradient))return [ink===nothing?null:rgba(ink)];
      let {points,radius,around,stops,inner=0,inward}=ink;
      if(!stops.length)return [];
      if(radius!==undefined){
        if(inward)stops=stops.map(([at,color])=>[1-at,color]).reverse();
        stops=stops.map(([at,color])=>[inner+at*(1-inner),color]);
      }
      return [{points,radius,around,stops}];
    }
    #draw(path,ink,line,rule){
      const {width,height,data}=this.image;
      if(!width||!height||!path.length)return;
      const [style,image]=this.#ink(ink);
      if(style===undefined)return;
      const spec={size:[width,height],path,style,rule,alpha:this.globalAlpha};
      if(line){
        const scale=this.#scale();
        Object.assign(spec,{line:this.lineWidth*scale,cap:this.lineCap,join:this.lineJoin,miter:+this.miterLimit||10,
          dash:this.#dash.map(length=>length*scale),offset:(+this.lineDashOffset||0)*scale});
      }
      const text=JSON.stringify(spec);
      // Too much to draw is left out, and the page goes on.
      if(text.length<4<<20)data.set(binary('draw',data,text,this.#clip,image));
    }
    // The path a method is given, or the context's own, and the rule.
    #given(path,rule){
      return path instanceof Path2D?[moved(path[trace].path,this.#matrix),rule]:[this.#path,path];
    }
    fill(path,rule){const [drawn,by]=this.#given(path,rule);this.#draw(drawn,this.fillStyle,false,by);}
    stroke(path){this.#draw(this.#given(path)[0],this.strokeStyle,true);}
    clip(path,rule){
      const {width,height}=this.image,[drawn,by]=this.#given(path,rule);
      if(!width||!height)return;
      const text=JSON.stringify({size:[width,height],path:drawn,rule:by});
      if(text.length<4<<20)this.#clip=binary('clip',this.#clip??'',text);
    }
    isPointInPath(...args){
      const own=!(args[0] instanceof Path2D),[path,rule]=this.#given(own?args[2]:args[0],args[3]);
      const [x,y]=(own?args:args.slice(1)).map(Number);
      let turns=0,crossed=0;
      for(const part of flat(path))for(let i=0;i<part.length;i++){
        const [a,b]=part[i],[c,d]=part[(i+1)%part.length];
        // On the edge counts as in.
        if(Math.abs((c-a)*(y-b)-(d-b)*(x-a))<1e-9&&x>=Math.min(a,c)&&x<=Math.max(a,c)&&y>=Math.min(b,d)&&y<=Math.max(b,d))return true;
        if(b<=y!==d<=y&&x<a+(y-b)/(d-b)*(c-a)){crossed++;turns+=d>b?1:-1;}
      }
      return rule==='evenodd'?crossed%2===1:turns!==0;
    }
    isPointInStroke(...args){
      const own=!(args[0] instanceof Path2D),[path]=this.#given(args[0]);
      const [x,y]=(own?args:args.slice(1)).map(Number),near=this.lineWidth*this.#scale()/2;
      return flat(path).some(part=>part.some((from,i)=>{
        const to=part[i+1]??(part.closed?part[0]:null);
        if(!to)return false;
        const dx=to[0]-from[0],dy=to[1]-from[1],long=dx*dx+dy*dy;
        const t=long?Math.max(0,Math.min(1,((x-from[0])*dx+(y-from[1])*dy)/long)):0;
        return Math.hypot(from[0]+t*dx-x,from[1]+t*dy-y)<=near;
      }));
    }
    setLineDash(lengths){
      const dash=Array.from(lengths,Number);
      if(dash.every(length=>length>=0&&finite(length)))this.#dash=dash.length%2?[...dash,...dash]:dash;
    }
    getLineDash(){return [...this.#dash];}
    #box(x,y,w,h,style,line){
      const box=new Path2D();
      box.rect(x,y,w,h);
      this.#draw(moved(box[trace].path,this.#matrix),style,line);
    }
    strokeRect(x,y,w,h){this.#box(x,y,w,h,this.strokeStyle,true);}
    #fontSize(){return parseFloat(/[\d.]+px/.exec(this.font)?.[0])||10;}
    measureText(text){
      const size=this.#fontSize();
      let width=0,left=0,right=0,ascent=0,descent=0;
      for(const ch of String(text)){
        const [advance,from,bottom,w,h]=glyph(ch,size);
        if(w){
          left=Math.max(left,-(width+from));right=Math.max(right,width+from+w);
          ascent=Math.max(ascent,bottom+h);descent=Math.max(descent,-bottom);
        }
        width+=advance;
      }
      return new TextMetrics({width,actualBoundingBoxLeft:left,actualBoundingBoxRight:right,
        actualBoundingBoxAscent:ascent,actualBoundingBoxDescent:descent,
        fontBoundingBoxAscent:size*0.905,fontBoundingBoxDescent:size*0.212,
        emHeightAscent:size*0.81,emHeightDescent:size*0.19,
        alphabeticBaseline:0,hangingBaseline:size*0.72,ideographicBaseline:-size*0.212});
    }
    // Text is drawn in one color: of a gradient, the first.
    #text(text,x,y,style){
      const size=this.#fontSize(),color=style instanceof CanvasGradient?rgba(style.stops[0]?.[1]?`rgba(${style.stops[0][1].map((n,i)=>i===3?n/255:n)})`:'transparent'):rgba(style);
      x=+x;y=+y;
      if(!finite(x+y))return;
      y+=size*({top:0.905,hanging:0.72,middle:0.31,bottom:-0.212,ideographic:-0.212}[this.textBaseline]??0);
      if(this.textAlign==='center')x-=this.measureText(text).width/2;
      if(this.textAlign==='right'||this.textAlign===(this.direction==='rtl'?'start':'end'))x-=this.measureText(text).width;
      for(const ch of String(text)){
        const [advance,left,bottom,w,h,encoded]=glyph(ch,size),mask=decode(encoded);
        for(let i=0;i<mask.length;i++)if(mask[i]){
          const [px,py]=this.#point(x+left+i%w,y-bottom-h+Math.floor(i/w));
          this.#rect(Math.round(px),Math.round(py),1,1,[...color.slice(0,3),color[3]*mask[i]/255]);
        }
        x+=advance;
      }
    }
    fillText(text,x,y){this.#text(text,x,y,this.fillStyle);}
    // The letters are filled and not outlined.
    strokeText(text,x,y){this.#text(text,x,y,this.strokeStyle);}
    drawImage(source,...args){
      const src=contexts.get(source)?.image;
      if(!src)throw new DOMException('Expected a canvas source','NotSupportedError');
      const [sx,sy,sw,sh,dx,dy,dw=sw,dh=sh]=args.length===8?args:[0,0,src.width,src.height,...args];
      const data=src===this.image?src.data.slice():src.data;
      if(Math.abs(dw*dh)>4194304) throw new RangeError('Image too large');
      for(let y=0;y<dh;y++)for(let x=0;x<dw;x++){
        const u=Math.floor(sx+x*sw/dw),v=Math.floor(sy+y*sh/dh);
        if(u<0||v<0||u>=src.width||v>=src.height)continue;
        const at=(v*src.width+u)*4;
        const [a,b]=this.#point(dx+x,dy+y);
        this.#rect(Math.round(a),Math.round(b),1,1,data.subarray(at,at+4));
      }
    }
    createImageData(w,h){return typeof w==='object'?new ImageData(w.width,w.height):new ImageData(w,h);}
    getImageData(x,y,w,h) {
      const result=new ImageData(w,h), src=this.image;
      for(let j=0;j<h;j++) for(let i=0;i<w;i++){
        const a=x+i,b=y+j;
        if(a<0||a>=src.width||b<0||b>=src.height) continue;
        const at=(b*src.width+a)*4;
        result.data.set(src.data.subarray(at,at+4),(j*w+i)*4);
      }
      return result;
    }
    putImageData(image,x,y) {
      const dest=this.image;
      for(let j=Math.max(0,-y);j<Math.min(image.height,dest.height-y);j++) {
        const start=Math.max(0,-x), end=Math.min(image.width,dest.width-x);
        if(end>start) dest.data.set(image.data.subarray((j*image.width+start)*4,(j*image.width+end)*4),((y+j)*dest.width+x+start)*4);
      }
    }
    #rect(x,y,w,h,color) {
      const {width,height,data}=this.image, clip=this.#clip;
      const right=Math.min(width,Math.ceil(Math.max(x,x+w))), bottom=Math.min(height,Math.ceil(Math.max(y,y+h)));
      for(let j=Math.max(0,Math.floor(Math.min(y,y+h)));j<bottom;j++)
        for(let i=Math.max(0,Math.floor(Math.min(x,x+w)));i<right;i++){
          const at=(j*width+i)*4, open=clip?clip[j*width+i]/255:1;
          if(!open)continue;
          if(!color){
            if(open===1)data.fill(0,at,at+4);else data[at+3]*=1-open;
            continue;
          }
          const alpha=color[3]/255*this.globalAlpha*open, previous=(1-alpha)*data[at+3]/255;
          const sum=alpha+previous;
          if(sum) for(let k=0;k<3;k++) data[at+k]=(color[k]*alpha+data[at+k]*previous)/sum;
          data[at+3]=sum*255;
        }
    }
    fillRect(x,y,w,h){
      if(!finite(+x+ +y+ +w+ +h))return;
      if(this.#matrix!==identity||isShape(this.fillStyle))this.#box(x,y,w,h,this.fillStyle);
      else this.#rect(+x,+y,+w,+h,rgba(this.fillStyle));
    }
    clearRect(x,y,w,h){
      if(!finite(+x+ +y+ +w+ +h))return;
      if(this.#matrix!==identity)this.#box(x,y,w,h,nothing);
      else this.#rect(+x,+y,+w,+h,null);
    }
  }
  const {constructor:_,...shared}=Object.getOwnPropertyDescriptors(Trace.prototype);
  for(const drawn of [CanvasRenderingContext2D,Path2D])Object.defineProperties(drawn.prototype,shared);
  return {CanvasGradient,CanvasPattern,ImageData,CanvasRenderingContext2D,Path2D,TextMetrics};
})
