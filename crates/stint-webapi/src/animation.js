((active,rgba) => {
  'use strict';
  function interpolate(a,b,t,key) {
    if(/color|background$/i.test(key)){
      const start=rgba(a),end=rgba(b);
      const channels=start.map((n,i)=>n+(end[i]-n)*t);
      return 'rgba('+channels.slice(0,3).map(Math.round).join(', ')+', '+channels[3]/255+')';
    }
    const numbers=/-?(?:\d*\.)?\d+(?:e[+-]?\d+)?/gi;
    const from=String(a),to=String(b);
    if(from.replace(numbers,'#')!==to.replace(numbers,'#')) return t<0.5?from:to;
    const values=from.match(numbers)?.map(Number);
    let index=0;
    return to.replace(numbers,value=>{
      const start=values[index++];
      return String(Math.round((start+(Number(value)-start)*t)*1e6)/1e6);
    });
  }
  function ease(name,t){
    if(name==='linear'||!name) return t;
    const preset={'ease':[.25,.1,.25,1],'ease-in':[.42,0,1,1],'ease-out':[0,0,.58,1],'ease-in-out':[.42,0,.58,1]};
    const steps=/^steps\((\d+)(?:,\s*(start|end))?\)$/.exec(name);
    if(steps && +steps[1]) return Math.min(1,(Math.floor(t*steps[1])+(steps[2]==='start'?1:0))/steps[1]);
    const points=preset[name]??(/^cubic-bezier\(/.test(name)?name.slice(13,-1).split(',').map(Number):null);
    if(!points||points.length!==4||!points.every(Number.isFinite)||t===0||t===1) return t;
    const curve=(p,a,b)=>3*p*(1-p)*((1-p)*a+p*b)+p*p*p;
    let lo=0,hi=1;
    for(let i=0;i<18;i++){
      const mid=(lo+hi)/2;
      if(curve(mid,points[0],points[2])<t) lo=mid; else hi=mid;
    }
    return curve((lo+hi)/2,points[1],points[3]);
  }
  class Animation extends EventTarget {
    playState='idle';
    ready=Promise.resolve(this);
    #timer;
    #promise;
    #duration;
    #options;
    #tracks=[];
    #time=0;
    constructor(target,frames,options) {
      super();
      this.effect={target,getKeyframes:()=>frames};
      this.#options={duration:0,iterations:1,delay:0,...options};
      const {duration,iterations,delay}=this.#options;
      if(duration<0||iterations<0) throw new TypeError('Invalid timing');
      this.#duration=Math.max(0,duration*iterations+delay);
      this.id=options.id??'';
      const keys=new Set(Array.isArray(frames)?frames.flatMap(Object.keys):Object.keys(frames));
      for(const key of keys){
        if(['offset','easing','composite'].includes(key)) continue;
        const original=target.style[key]??'';
        const values=Array.isArray(frames)?frames.filter(f=>key in f).map(f=>f[key]):[].concat(frames[key]);
        if(!values.length) continue;
        if(values.length===1) values.unshift(original||getComputedStyle(target)[key]||(key==='opacity'?'1':'0'));
        const offsets=values.map((_,i)=>frames[i]?.offset??i/(values.length-1));
        this.#tracks.push({key,values,original,offsets});
      }
      this.play();
    }
    get finished(){return this.#promise.promise;}
    get currentTime(){return this.playState==='running'?Math.min(this.#duration,performance.now()-this.startTime):this.#time;}
    set currentTime(value){
      this.#time=Number(value);
      if(this.playState==='running') this.startTime=performance.now()-this.#time;
      this.#apply(this.#time);
    }
    #restore(){for(const {key,original} of this.#tracks)this.effect.target.style[key]=original;}
    #apply(time){
      const {duration,delay,iterations,direction,easing,fill}=this.#options;
      if(time<delay && !['backwards','both'].includes(fill)) return this.#restore();
      const position=duration?Math.min(iterations,Math.max(0,time-delay)/duration):1;
      const iteration=Math.max(0,position===iterations?Math.ceil(position)-1:Math.floor(position));
      let t=duration?position-iteration:1;
      if(direction==='reverse'||(direction==='alternate'&&iteration%2)||(direction==='alternate-reverse'&&!(iteration%2))) t=1-t;
      t=ease(easing,t);
      for(const {key,values,offsets} of this.#tracks){
        let i=1;
        while(i<values.length-1 && offsets[i]<t) i++;
        const part=(t-offsets[i-1])/(offsets[i]-offsets[i-1]||1);
        this.effect.target.style[key]=interpolate(values[i-1],values[i],part,key);
      }
    }
    #tick(){
      if(this.playState!=='running') return;
      const time=this.currentTime;
      if(time>=this.#duration) return this.finish();
      this.#apply(time);
      this.#timer=setTimeout(()=>this.#tick(),Math.min(16,Math.ceil(this.#duration-time)));
    }
    play(){
      if(this.playState==='running') return;
      if(this.playState!=='paused') {this.#time=0;this.#promise=Promise.withResolvers();this.finished.catch(()=>{});}
      this.startTime=performance.now()-this.#time;
      this.playState='running';
      active.add(this);
      this.#timer=setTimeout(()=>this.#tick(),0);
    }
    pause(){
      if(this.playState!=='running')return;
      clearTimeout(this.#timer);
      this.#time=this.currentTime;
      this.playState='paused';
      this.#apply(this.#time);
    }
    cancel(){
      clearTimeout(this.#timer);
      active.delete(this);
      this.playState='idle';
      this.#time=null;
      this.#restore();
      this.#promise.reject(new DOMException('Cancelled','AbortError'));
      this.dispatchEvent(new Event('cancel'));
    }
    finish(){
      if(this.playState==='finished') return;
      if(!Number.isFinite(this.#duration))throw new DOMException('Infinite animation','InvalidStateError');
      clearTimeout(this.#timer);
      active.delete(this);
      this.#time=this.#duration;
      this.playState='finished';
      if(['both','forwards'].includes(this.#options.fill))this.#apply(this.#time);
      else this.#restore();
      this.#promise.resolve(this);
      this.dispatchEvent(new Event('finish'));
    }
  }
  return Animation;
})
