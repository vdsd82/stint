// Software WebGL subset for flat-colour triangles. Only accept shaders we
// can execute. Shader source is never evaluated as JavaScript.
(binary=>{
  'use strict';
  const constants={
    NO_ERROR:0,INVALID_ENUM:1280,INVALID_VALUE:1281,INVALID_OPERATION:1282,
    COLOR_BUFFER_BIT:16384,DEPTH_BUFFER_BIT:256,STENCIL_BUFFER_BIT:1024,
    SCISSOR_TEST:3089,SCISSOR_BOX:3088,VIEWPORT:2978,COLOR_CLEAR_VALUE:3106,
    RGBA:6408,UNSIGNED_BYTE:5121,FLOAT:5126,ARRAY_BUFFER:34962,STATIC_DRAW:35044,
    DYNAMIC_DRAW:35048,STREAM_DRAW:35040,TRIANGLES:4,TRIANGLE_STRIP:5,TRIANGLE_FAN:6,
    VERTEX_SHADER:35633,FRAGMENT_SHADER:35632,COMPILE_STATUS:35713,LINK_STATUS:35714,
    VERSION:7938,RENDERER:7937,VENDOR:7936,SHADING_LANGUAGE_VERSION:35724,
    CURRENT_PROGRAM:35725,ARRAY_BUFFER_BINDING:34964,MAX_VERTEX_ATTRIBS:34921
  };
  class WebGLProgram {shaders=new Map();linked=false;}
  class WebGLShader {source='';compiled=false;}
  class WebGLBuffer {bytes=new Uint8Array();}
  class WebGLUniformLocation {}
  function parse(shader){
    const src=shader.source.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g,'').replace(/\s+/g,' ').trim()
      .replace(/^precision (?:lowp|mediump|highp) float\s*;\s*/,'');
    const main=/^(.*?)void main\s*\(\s*(?:void)?\s*\)\s*\{\s*(gl_Position|gl_FragColor)\s*=\s*([^;]+);\s*\}$/.exec(src);
    if(!main)return null;
    const expr=main[3].replace(/\s/g,''),decl=main[1].trim();
    if(shader.type===constants.VERTEX_SHADER){
      const attr=/^attribute vec([234]) (\w+)\s*;$/.exec(decl);
      if(!attr||main[2]!=='gl_Position')return null;
      const name=attr[2],normalized=expr.replace(/([01])\.0*(?=[,)])/g,'$1');
      const expected={2:'vec4('+name+',0,1)',3:'vec4('+name+',1)',4:name};
      return normalized===expected[attr[1]]?{name}:null;
    }
    if(main[2]!=='gl_FragColor')return null;
    const uniform=/^uniform vec4 (\w+)\s*;$/.exec(decl);
    if(uniform&&uniform[1]===expr)return {name:expr,color:[0,0,0,0]};
    if(decl||!/^vec4\([+\-.\deE,]+\)$/.test(expr))return null;
    let color=expr.slice(5,-1).split(',').map(Number);
    if(color.length===1)color=Array(4).fill(color[0]);
    return color.length===4&&color.every(Number.isFinite)?{color}:null;
  }
  const rgba=color=>color.map(v=>Math.round(255*Math.min(1,Math.max(0,v))));
  class WebGLRenderingContext {
    #error=0;#clear=[0,0,0,0];#clip=false;#scissor;#viewport;#program=null;#buffer=null;#attr;#enabled=false;
    constructor(canvas,options){
      this.canvas=canvas;
      this.attributes={alpha:options?.alpha!==false,depth:false,stencil:false,antialias:false,
        premultipliedAlpha:true,preserveDrawingBuffer:!!options?.preserveDrawingBuffer};
      this.reset();
      this.#viewport=[...this.#scissor];
    }
    reset(){
      const {width,height}=this.canvas;
      if(width*height>4194304||width>16384||height>16384)throw new RangeError('Drawing buffer too large');
      this.image={width,height,data:new Uint8Array(width*height*4)};
      this.#scissor=[0,0,width,height];
      if(!this.attributes.alpha)this.clear(this.COLOR_BUFFER_BIT);
    }
    get drawingBufferWidth(){return this.image.width;}
    get drawingBufferHeight(){return this.image.height;}
    #fail(code){this.#error||=code;}
    getError(){const code=this.#error;this.#error=0;return code;}
    getContextAttributes(){return {...this.attributes};}
    getSupportedExtensions(){return [];}
    getExtension(){return null;}
    isContextLost(){return false;}
    getParameter(key){
      switch(key){
        case this.VERSION:return 'WebGL 1.0 (Stint software subset)';
        case this.SHADING_LANGUAGE_VERSION:return 'WebGL GLSL ES 1.0 (subset)';
        case this.RENDERER:return 'Stint software';
        case this.VENDOR:return 'Stint';
        case this.VIEWPORT:return new Int32Array(this.#viewport);
        case this.SCISSOR_BOX:return new Int32Array(this.#scissor);
        case this.COLOR_CLEAR_VALUE:return new Float32Array(this.#clear);
        case this.CURRENT_PROGRAM:return this.#program;
        case this.ARRAY_BUFFER_BINDING:return this.#buffer;
        case this.MAX_VERTEX_ATTRIBS:return 1;
        default:this.#fail(this.INVALID_ENUM);return null;
      }
    }
    viewport(x,y,w,h){if(w<0||h<0)return this.#fail(this.INVALID_VALUE);this.#viewport=[x|0,y|0,w|0,h|0];}
    scissor(x,y,w,h){if(w<0||h<0)return this.#fail(this.INVALID_VALUE);this.#scissor=[x|0,y|0,w|0,h|0];}
    enable(cap){if(cap!==this.SCISSOR_TEST)return this.#fail(this.INVALID_ENUM);this.#clip=true;}
    disable(cap){if(cap!==this.SCISSOR_TEST)return this.#fail(this.INVALID_ENUM);this.#clip=false;}
    clearColor(r,g,b,a){this.#clear=[r,g,b,a].map(v=>Math.min(1,Math.max(0,v)));}
    clear(mask){
      if(mask&~(this.COLOR_BUFFER_BIT|this.DEPTH_BUFFER_BIT|this.STENCIL_BUFFER_BIT))return this.#fail(this.INVALID_VALUE);
      if(!(mask&this.COLOR_BUFFER_BIT))return;
      const {width,height,data}=this.image;
      const [x,y,w,h]=this.#clip?this.#scissor:[0,0,width,height];
      const color=new Uint8Array(rgba(this.#clear));
      if(!this.attributes.alpha)color[3]=255;
      const pixels=new Uint32Array(data.buffer),value=new Uint32Array(color.buffer)[0];
      const left=Math.max(0,x),right=Math.min(width,x+w);
      if(left>=right)return;
      for(let j=Math.max(0,y);j<Math.min(height,y+h);j++){
        const offset=(height-1-j)*width;
        pixels.fill(value,offset+left,offset+right);
      }
    }
    readPixels(x,y,w,h,format,type,out){
      if(format!==this.RGBA||type!==this.UNSIGNED_BYTE)return this.#fail(this.INVALID_ENUM);
      if(w<0||h<0)return this.#fail(this.INVALID_VALUE);
      if(!(out instanceof Uint8Array)||out.length<4*w*h)return this.#fail(this.INVALID_OPERATION);
      const {width,height,data}=this.image;
      out.fill(0,0,4*w*h);
      const left=Math.max(x,0),right=Math.min(x+w,width);
      if(left>=right)return;
      for(let j=Math.max(0,y);j<Math.min(height,y+h);j++){
        const offset=(height-1-j)*width;
        out.set(data.subarray(4*(offset+left),4*(offset+right)),4*((j-y)*w+left-x));
      }
    }
    createShader(type){
      if(type!==this.VERTEX_SHADER&&type!==this.FRAGMENT_SHADER){this.#fail(this.INVALID_ENUM);return null;}
      return Object.assign(new WebGLShader(),{type});
    }
    shaderSource(shader,src){shader.source=String(src);}
    compileShader(shader){shader.code=parse(shader);shader.compiled=!!shader.code;}
    getShaderParameter(shader,p){if(p===this.COMPILE_STATUS)return shader.compiled;this.#fail(this.INVALID_ENUM);return null;}
    getShaderInfoLog(shader){return shader.compiled?'':'Expected a position attribute or flat vec4 fragment color';}
    createProgram(){return new WebGLProgram();}
    attachShader(p,s){p.shaders.set(s.type,s);}
    linkProgram(p){
      p.vertex=p.shaders.get(this.VERTEX_SHADER)?.code;
      p.fragment=structuredClone(p.shaders.get(this.FRAGMENT_SHADER)?.code);
      p.linked=!!(p.vertex&&p.fragment);
    }
    getProgramParameter(p,k){if(k===this.LINK_STATUS)return p.linked;this.#fail(this.INVALID_ENUM);return null;}
    getProgramInfoLog(p){return p.linked?'':'Both shaders must compile';}
    useProgram(p){if(p&&!p.linked)return this.#fail(this.INVALID_OPERATION);this.#program=p;}
    getAttribLocation(p,name){return p.vertex?.name===name?0:-1;}
    getUniformLocation(p,name){return p.fragment?.name===name?Object.assign(new WebGLUniformLocation(),{program:p}):null;}
    uniform4f(loc,r,g,b,a){
      if(!loc)return;
      if(loc.program!==this.#program)return this.#fail(this.INVALID_OPERATION);
      loc.program.fragment.color=[r,g,b,a];
    }
    uniform4fv(loc,v){this.uniform4f(loc,v[0],v[1],v[2],v[3]);}
    createBuffer(){return new WebGLBuffer();}
    bindBuffer(target,b){if(target!==this.ARRAY_BUFFER)return this.#fail(this.INVALID_ENUM);this.#buffer=b;}
    bufferData(target,data,usage){
      if(target!==this.ARRAY_BUFFER||![this.STATIC_DRAW,this.DYNAMIC_DRAW,this.STREAM_DRAW].includes(usage))return this.#fail(this.INVALID_ENUM);
      if(!this.#buffer)return this.#fail(this.INVALID_OPERATION);
      if(typeof data!=='number'&&!ArrayBuffer.isView(data)&&!(data instanceof ArrayBuffer))return this.#fail(this.INVALID_VALUE);
      const size=typeof data==='number'?data:data.byteLength;
      if(!Number.isInteger(size)||size<0||size>16777216)return this.#fail(this.INVALID_VALUE);
      this.#buffer.bytes=ArrayBuffer.isView(data)?new Uint8Array(data.buffer,data.byteOffset,data.byteLength).slice():new Uint8Array(typeof data==='number'?data:data.slice(0));
    }
    enableVertexAttribArray(i){if(i!==0)return this.#fail(this.INVALID_VALUE);this.#enabled=true;}
    vertexAttribPointer(i,size,type,normalized,stride,offset){
      if(type!==this.FLOAT)return this.#fail(this.INVALID_ENUM);
      if(i!==0||size<1||size>4||stride<0||stride>255||offset<0)return this.#fail(this.INVALID_VALUE);
      if(!this.#buffer||offset%4||stride%4)return this.#fail(this.INVALID_OPERATION);
      this.#attr={buffer:this.#buffer,size,stride:stride||4*size,offset};
    }
    drawArrays(mode,first,count){
      if(![this.TRIANGLES,this.TRIANGLE_STRIP,this.TRIANGLE_FAN].includes(mode))return this.#fail(this.INVALID_ENUM);
      if(first<0||count<0||count>32768)return this.#fail(this.INVALID_VALUE);
      if(!this.#program||!this.#attr||!this.#enabled)return this.#fail(this.INVALID_OPERATION);
      if(count<3)return;
      const {size,stride,offset,buffer}=this.#attr;
      if(offset+(first+count-1)*stride+size*4>buffer.bytes.length)return this.#fail(this.INVALID_OPERATION);
      const {width,height,data}=this.image,[x,y,w,h]=this.#viewport;
      const floats=new Float32Array(buffer.bytes.buffer,0,Math.floor(buffer.bytes.length/4));
      const point=(i,op)=>{
        const idx=(offset+(first+i)*stride)/4,scale=size===4?floats[idx+3]:1;
        return [op,x+w*(1+floats[idx]/scale)/2,height-y-h*(1+(size>1?floats[idx+1]:0)/scale)/2];
      };
      const path=[];
      for(let i=2;i<count;i+=mode===this.TRIANGLES?3:1){
        const flip=mode===this.TRIANGLE_STRIP&&i%2;
        path.push(point(mode===this.TRIANGLE_FAN?0:i-(flip?1:2),0),point(i-(flip?2:1),1),point(i,1),[4]);
      }
      const style=rgba(this.#program.fragment.color);
      if(!this.attributes.alpha)style[3]=255;
      const result=binary('draw',data,JSON.stringify({size:[width,height],path,style,rule:'nonzero',alpha:1,replace:true}));
      if(!this.#clip)this.image.data=result;
      else{
        const [sx,sy,sw,sh]=this.#scissor,left=Math.max(0,sx),right=Math.min(width,sx+sw);
        if(left>=right)return;
        for(let j=Math.max(0,sy);j<Math.min(height,sy+sh);j++){
          const base=(height-1-j)*width;
          data.set(result.subarray(4*(base+left),4*(base+right)),4*(base+left));
        }
      }
    }
  }
  Object.assign(WebGLRenderingContext.prototype,constants);
  return {WebGLRenderingContext,WebGLShader,WebGLBuffer,WebGLProgram,WebGLUniformLocation};
})
