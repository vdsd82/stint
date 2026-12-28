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
    constructor(points,radius){this.points=points;this.radius=radius;}
    addColorStop(offset,color){
      if(!(offset>=0&&offset<=1))throw new DOMException('Bad offset','IndexSizeError');
      this.stops.push([+offset,rgba(color)]);
      this.stops.sort((a,b)=>a[0]-b[0]);
    }
  }
  const identity=[1,0,0,1,0,0];
  const glyphs=new Map();
  function glyph(ch,size){
    const key=size+':'+ch;
    if(!glyphs.has(key)){
      if(glyphs.size>=128)glyphs.clear();
      glyphs.set(key,JSON.parse(binary('glyph','',ch,size)));
    }
    return glyphs.get(key);
  }
  class CanvasRenderingContext2D {
    #stack=[];
    #path=[];
    #matrix=identity;
    constructor(canvas){this.canvas=canvas;this.reset();}
    reset(){
      this.image=new ImageData(this.canvas.width,this.canvas.height);
      this.fillStyle=this.strokeStyle='#000000';
      this.globalAlpha=this.lineWidth=1;
      this.font='10px sans-serif';
      this.textAlign='start';
      this.#matrix=identity;
      this.#stack=[];
      this.beginPath();
    }
    save(){this.#stack.push([this.fillStyle,this.strokeStyle,this.lineWidth,this.globalAlpha,this.font,this.textAlign,this.#matrix]);}
    restore(){if(this.#stack.length) [this.fillStyle,this.strokeStyle,this.lineWidth,this.globalAlpha,this.font,this.textAlign,this.#matrix]=this.#stack.pop();}
    getTransform(){const [a,b,c,d,e,f]=this.#matrix;return {a,b,c,d,e,f};}
    resetTransform(){this.#matrix=identity;}
    setTransform(a=1,b=0,c=0,d=1,e=0,f=0){
      if(typeof a==='object')return this.setTransform(a.a,a.b,a.c,a.d,a.e,a.f);
      this.#matrix=[a,b,c,d,e,f].map(Number);
    }
    transform(a,b,c,d,e,f){
      const [u,v,w,z,x,y]=this.#matrix;
      this.setTransform(u*a+w*b,v*a+z*b,u*c+w*d,v*c+z*d,u*e+w*f+x,v*e+z*f+y);
    }
    translate(x,y){this.transform(1,0,0,1,x,y);}
    scale(x,y){this.transform(x,0,0,y,0,0);}
    rotate(angle){const c=Math.cos(angle),s=Math.sin(angle);this.transform(c,s,-s,c,0,0);}
    #point(x,y){const [a,b,c,d,e,f]=this.#matrix;return [a*x+c*y+e,b*x+d*y+f];}
    beginPath(){this.#path=[];}
    closePath(){if(this.#path.length)this.#path.push([4]);}
    moveTo(x,y){this.#path.push([0,...this.#point(x,y)]);}
    lineTo(x,y){this.#path.push([this.#path.length?1:0,...this.#point(x,y)]);}
    quadraticCurveTo(a,b,x,y){this.#path.push([2,...this.#point(a,b),...this.#point(x,y)]);}
    bezierCurveTo(a,b,c,d,x,y){this.#path.push([3,...this.#point(a,b),...this.#point(c,d),...this.#point(x,y)]);}
    rect(x,y,w,h){this.moveTo(x,y);this.lineTo(x+w,y);this.lineTo(x+w,y+h);this.lineTo(x,y+h);this.closePath();}
    arc(x,y,r,start,end,ccw=false){this.ellipse(x,y,r,r,0,start,end,ccw);}
    ellipse(x,y,rx,ry,rotation,start,end,ccw=false){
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
    createLinearGradient(x,y,u,v){return new CanvasGradient([...this.#point(x,y),...this.#point(u,v)]);}
    createRadialGradient(x,y,r,u,v,R){
      if(r<0||R<0)throw new DOMException('Negative radius','IndexSizeError');
      if(r!==0)throw new DOMException('Only zero inner radius supported','NotSupportedError');
      return new CanvasGradient([...this.#point(x,y),...this.#point(u,v)],R);
    }
    #draw(ink,line,rule){
      const {width,height,data}=this.image;
      if(!width||!height||!this.#path.length)return;
      const style=ink instanceof CanvasGradient?ink:ink===null?null:rgba(ink);
      if(style?.stops?.length===0)return;
      const spec={size:[width,height],path:this.#path,style,line,rule,alpha:this.globalAlpha};
      data.set(binary('draw',data,JSON.stringify(spec)));
    }
    fill(rule='nonzero'){this.#draw(this.fillStyle,undefined,rule);}
    stroke(){this.#draw(this.strokeStyle,this.lineWidth);}
    #box(x,y,w,h,style,line){
      const previous=this.#path;
      try{this.beginPath();this.rect(x,y,w,h);this.#draw(style,line);}
      finally{this.#path=previous;}
    }
    strokeRect(x,y,w,h){this.#box(x,y,w,h,this.strokeStyle,this.lineWidth);}
    #fontSize(){return parseFloat(/[\d.]+px/.exec(this.font)?.[0])||10;}
    measureText(text){
      const size=this.#fontSize();
      let width=0;
      for(const ch of String(text))width+=glyph(ch,size)[0];
      return {width};
    }
    fillText(text,x,y){
      const size=this.#fontSize(),color=rgba(this.fillStyle);
      if(this.textAlign==='center')x-=this.measureText(text).width/2;
      if(['right','end'].includes(this.textAlign))x-=this.measureText(text).width;
      for(const ch of String(text)){
        const [advance,left,bottom,w,h,encoded]=glyph(ch,size),mask=decode(encoded);
        for(let i=0;i<mask.length;i++)if(mask[i]){
          const [px,py]=this.#point(x+left+i%w,y-bottom-h+Math.floor(i/w));
          this.#rect(Math.round(px),Math.round(py),1,1,[...color.slice(0,3),color[3]*mask[i]/255]);
        }
        x+=advance;
      }
    }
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
      const {width,height,data}=this.image;
      const right=Math.min(width,Math.ceil(Math.max(x,x+w))), bottom=Math.min(height,Math.ceil(Math.max(y,y+h)));
      for(let j=Math.max(0,Math.floor(Math.min(y,y+h)));j<bottom;j++)
        for(let i=Math.max(0,Math.floor(Math.min(x,x+w)));i<right;i++){
          const at=(j*width+i)*4;
          if(!color){data.fill(0,at,at+4);continue;}
          const alpha=color[3]/255*this.globalAlpha, previous=(1-alpha)*data[at+3]/255;
          const sum=alpha+previous;
          if(sum) for(let k=0;k<3;k++) data[at+k]=(color[k]*alpha+data[at+k]*previous)/sum;
          data[at+3]=sum*255;
        }
    }
    fillRect(x,y,w,h){if(this.#matrix!==identity||this.fillStyle instanceof CanvasGradient)return this.#box(x,y,w,h,this.fillStyle);this.#rect(+x,+y,+w,+h,rgba(this.fillStyle));}
    clearRect(x,y,w,h){if(this.#matrix!==identity)return this.#box(x,y,w,h,null);this.#rect(+x,+y,+w,+h,null);}
  }
  return {CanvasGradient,ImageData,CanvasRenderingContext2D};
})
