// Platform classes many applications need and simple pages do not. Compiled
// the first time a page reads one of these names. See `lazy` in web.js.
((retarget, shared, engine) => {
  'use strict';
  const bytesOf = data => {
    if (data instanceof ArrayBuffer) return new Uint8Array(data);
    if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    throw new TypeError('Expected a buffer');
  };

  class TextEncoder {
    get encoding() { return 'utf-8'; }
    encode(input = '') {
      const text = String(input).toWellFormed();
      const out = new Uint8Array(text.length * 3);
      const {written} = this.encodeInto(text, out);
      return out.slice(0, written);
    }
    encodeInto(source, out) {
      let read = 0, written = 0;
      for (const char of String(source).toWellFormed()) {
        const c = char.codePointAt(0);
        const size = c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
        if (written + size > out.length) break;
        if (size === 1) out[written++] = c;
        else {
          out[written++] = [0, 0, 0xc0, 0xe0, 0xf0][size] | c >> 6 * (size - 1);
          for (let i = size - 2; i >= 0; i--) out[written++] = 0x80 | c >> 6 * i & 63;
        }
        read += char.length;
      }
      return {read, written};
    }
  }

  class TextDecoder {
    #rest = [];
    #started = false;
    constructor(label = 'utf-8', {fatal = false, ignoreBOM = false} = {}) {
      if (!/^\s*(utf-?8|unicode-1-1-utf-8)\s*$/i.test(label)) throw new RangeError('Only UTF-8 is supported');
      this.encoding = 'utf-8';
      this.fatal = fatal;
      this.ignoreBOM = ignoreBOM;
    }
    decode(input, {stream = false} = {}) {
      let bytes = input === undefined ? new Uint8Array() : bytesOf(input);
      if (this.#rest.length) bytes = Uint8Array.from([...this.#rest, ...bytes]);
      this.#rest = [];
      const parts = [];
      let units = [];
      const push = c => {
        if (c > 0xffff) units.push(0xd800 + (c - 0x10000 >> 10), 0xdc00 + (c - 0x10000 & 0x3ff));
        else units.push(c);
        if (units.length > 8192) { parts.push(String.fromCharCode(...units)); units = []; }
      };
      const bad = () => {
        if (this.fatal) throw new TypeError('The encoded data was not valid');
        push(0xfffd);
      };
      for (let i = 0; i < bytes.length;) {
        const b = bytes[i];
        if (b < 0x80) { push(b); i++; continue; }
        const need = b >= 0xc2 && b < 0xe0 ? 1 : b >= 0xe0 && b < 0xf0 ? 2 : b >= 0xf0 && b < 0xf5 ? 3 : 0;
        if (!need) { bad(); i++; continue; }
        let c = b & 0x3f >> need, n = 1;
        for (; n <= need && i + n < bytes.length; n++) {
          const next = bytes[i + n];
          const low = n > 1 ? 0x80 : b === 0xe0 ? 0xa0 : b === 0xf0 ? 0x90 : 0x80;
          const high = n > 1 ? 0xbf : b === 0xed ? 0x9f : b === 0xf4 ? 0x8f : 0xbf;
          if (next < low || next > high) break;
          c = c << 6 | next & 63;
        }
        if (n > need) push(c);
        else if (stream && i + n === bytes.length) { this.#rest = [...bytes.subarray(i)]; break; }
        else bad();
        i += n;
      }
      parts.push(String.fromCharCode(...units));
      let text = parts.join('');
      if (!this.#started && text) {
        if (!this.ignoreBOM && text[0] === '\ufeff') text = text.slice(1);
        this.#started = true;
      }
      if (!stream) this.#started = false;
      return text;
    }
  }

  class ReadableStream {
    #queue = [];
    #waiting = [];
    #state = 'readable';
    #error;
    #source;
    #controller;
    #reader = null;
    #started = false;
    #pulling = false;
    #limit;
    constructor(source = {}, {highWaterMark = 1} = {}) {
      this.#source = source ?? {};
      this.#limit = highWaterMark;
      const stream = this;
      this.#controller = {
        get desiredSize() {
          return stream.#state === 'errored' ? null : stream.#state === 'closed' ? 0 : stream.#limit - stream.#queue.length;
        },
        enqueue(value) {
          if (stream.#state !== 'readable' || stream.#closing) throw new TypeError('The stream is closed');
          const next = stream.#waiting.shift();
          if (next) next.resolve({value, done: false});
          else stream.#queue.push(value);
          stream.#pull();
        },
        close() {
          if (stream.#state !== 'readable' || stream.#closing) throw new TypeError('The stream is closed');
          stream.#closing = true;
          if (!stream.#queue.length) stream.#finish('closed');
        },
        error(reason) { if (stream.#state === 'readable') stream.#finish('errored', reason); },
      };
      const started = this.#source.start?.(this.#controller);
      Promise.resolve(started).then(() => { this.#started = true; this.#pull(); },
        reason => this.#controller.error(reason));
    }
    #closing = false;
    #again = false;
    #finish(state, reason) {
      this.#state = state;
      this.#error = reason;
      if (state === 'errored') this.#queue = [];
      for (const {resolve, reject} of this.#waiting.splice(0))
        state === 'closed' ? resolve({value: undefined, done: true}) : reject(reason);
      this.#reader?.settle(state, reason);
    }
    #pull() {
      if (!this.#started || this.#closing || this.#state !== 'readable' || !this.#source.pull) return;
      if (!this.#waiting.length && this.#queue.length >= this.#limit) return;
      // A read that comes while the source is still at the last pull is not
      // to be forgotten.
      if (this.#pulling) { this.#again = true; return; }
      this.#pulling = true;
      new Promise(done => done(this.#source.pull(this.#controller))).then(() => {
        this.#pulling = false;
        if (this.#again) { this.#again = false; this.#pull(); }
      }, reason => this.#controller.error(reason));
    }
    #disturbed = false;
    get disturbed() { return this.#disturbed; }
    #read() {
      this.#disturbed = true;
      if (this.#queue.length) {
        const value = this.#queue.shift();
        if (this.#closing && !this.#queue.length) this.#finish('closed');
        this.#pull();
        return Promise.resolve({value, done: false});
      }
      if (this.#state === 'closed') return Promise.resolve({value: undefined, done: true});
      if (this.#state === 'errored') return Promise.reject(this.#error);
      return new Promise((resolve, reject) => { this.#waiting.push({resolve, reject}); this.#pull(); });
    }
    async #cancel(reason) {
      this.#disturbed = true;
      if (this.#state === 'errored') throw this.#error;
      if (this.#state === 'closed') return;
      this.#queue = [];
      this.#finish('closed');
      await this.#source.cancel?.(reason);
    }
    get locked() { return this.#reader !== null; }
    cancel(reason) {
      return this.locked ? Promise.reject(new TypeError('The stream is locked')) : this.#cancel(reason);
    }
    getReader(options) {
      if (options?.mode) throw new TypeError('Byte readers are not supported');
      if (this.locked) throw new TypeError('The stream is locked');
      const stream = this;
      const closed = Promise.withResolvers();
      closed.promise.catch(() => {});
      const own = {settle: (state, reason) => state === 'closed' ? closed.resolve() : closed.reject(reason)};
      const held = () => { if (stream.#reader !== own) throw new TypeError('The reader was released'); };
      this.#reader = own;
      if (this.#state !== 'readable') own.settle(this.#state, this.#error);
      return {
        closed: closed.promise,
        async read() { held(); return stream.#read(); },
        async cancel(reason) { held(); return stream.#cancel(reason); },
        releaseLock() {
          if (stream.#reader !== own) return;
          const released = new TypeError('The reader was released');
          for (const {reject} of stream.#waiting.splice(0)) reject(released);
          stream.#reader = null;
        },
      };
    }
    tee() {
      const reader = this.getReader();
      const controllers = [];
      let reading = null;
      const pull = () => reading ??= read();
      const read = async () => {
        try {
          const {value, done} = await reader.read();
          for (const c of controllers) if (c.live) done ? c.close() : c.enqueue(value);
        } catch (reason) { for (const c of controllers) c.error(reason); }
        reading = null;
      };
      const branch = () => new ReadableStream({
        start(c) { this.c = {live: true, close: () => c.close(), enqueue: v => c.enqueue(v), error: e => c.error(e)}; controllers.push(this.c); },
        pull,
        cancel(reason) { this.c.live = false; if (controllers.every(c => !c.live)) return reader.cancel(reason); },
      });
      return [branch(), branch()];
    }
    async pipeTo(target, options) {
      const sink = target.getWriter();
      const reader = this.getReader();
      try {
        for (;;) {
          const {value, done} = await reader.read();
          if (done) break;
          await sink.write(value);
        }
        if (!options?.preventClose) await sink.close();
      } catch (reason) {
        if (!options?.preventAbort) await sink.abort(reason).catch(() => {});
        throw reason;
      } finally { reader.releaseLock(); sink.releaseLock(); }
    }
    pipeThrough({readable, writable}, options) {
      this.pipeTo(writable, options).catch(() => {});
      return readable;
    }
    async *values({preventCancel = false} = {}) {
      const reader = this.getReader();
      let finished = false;
      try {
        for (;;) {
          const {value, done} = await reader.read();
          if (done) { finished = true; return; }
          yield value;
        }
      } finally {
        if (!finished && !preventCancel) await reader.cancel();
        reader.releaseLock();
      }
    }
    [Symbol.asyncIterator](options) { return this.values(options); }
  }

  class WritableStream {
    #sink;
    #writer = null;
    #last;
    #error;
    #failed = false;
    #closed = Promise.withResolvers();
    constructor(sink = {}) {
      this.#sink = sink ?? {};
      this.#closed.promise.catch(() => {});
      const fail = reason => this.#fail(reason);
      this.controller = {error: fail};
      this.#last = Promise.resolve(this.#sink.start?.(this.controller));
      this.#last.catch(fail);
    }
    #fail(reason) {
      if (this.#failed) return;
      this.#failed = true;
      this.#error = reason;
      this.#closed.reject(reason);
    }
    #then(step) {
      const next = this.#last.then(() => {
        if (this.#failed) throw this.#error;
        return step();
      });
      next.catch(reason => this.#fail(reason));
      this.#last = next.then(() => {});
      this.#last.catch(() => {});
      return this.#last;
    }
    get locked() { return this.#writer !== null; }
    getWriter() {
      if (this.locked) throw new TypeError('The stream is locked');
      const stream = this;
      return this.#writer = {
        get ready() { return stream.#last; },
        closed: stream.#closed.promise,
        desiredSize: 1,
        write: chunk => stream.#then(() => stream.#sink.write?.(chunk, stream.controller)),
        close: () => stream.#then(async () => { await stream.#sink.close?.(); stream.#closed.resolve(); }),
        abort: async reason => { stream.#fail(reason); await stream.#sink.abort?.(reason); },
        releaseLock() { stream.#writer = null; },
      };
    }
  }

  class TransformStream {
    constructor(transformer = {}) {
      let out;
      this.readable = new ReadableStream({start(c) { out = c; }});
      const controller = {
        enqueue: value => out.enqueue(value),
        error: reason => out.error(reason),
        terminate: () => out.close(),
        get desiredSize() { return out.desiredSize; },
      };
      this.writable = new WritableStream({
        start: () => transformer.start?.(controller),
        write: async chunk => {
          try { await (transformer.transform ? transformer.transform(chunk, controller) : out.enqueue(chunk)); }
          catch (reason) { out.error(reason); throw reason; }
        },
        close: async () => {
          try { await transformer.flush?.(controller); } catch (reason) { out.error(reason); throw reason; }
          out.close();
        },
        abort: reason => out.error(reason),
      });
    }
  }
  class TextDecoderStream extends TransformStream {
    constructor(label, options) {
      const decoder = new TextDecoder(label, options);
      super({
        transform(chunk, c) { const text = decoder.decode(chunk, {stream: true}); if (text) c.enqueue(text); },
        flush(c) { const text = decoder.decode(); if (text) c.enqueue(text); },
      });
    }
  }
  class TextEncoderStream extends TransformStream {
    constructor() {
      const encoder = new TextEncoder();
      super({transform(chunk, c) { c.enqueue(encoder.encode(chunk)); }});
    }
  }

  // Events that add plain fields to an existing class.
  const eventClass = (name, base, defaults) => ({[name]: class extends base {
    constructor(type, init = {}) {
      super(type, init);
      for (const [key, value] of Object.entries(defaults))
        Object.defineProperty(this, key, {value: init?.[key] ?? value, enumerable: true, configurable: true});
    }
  }})[name];
  const events = {
    ErrorEvent: [Event, {message: '', filename: '', lineno: 0, colno: 0, error: null}],
    PromiseRejectionEvent: [Event, {promise: null, reason: undefined}],
    MessageEvent: [Event, {data: null, origin: '', lastEventId: '', source: null, ports: []}],
    ProgressEvent: [Event, {lengthComputable: false, loaded: 0, total: 0}],
    PopStateEvent: [Event, {state: null}],
    HashChangeEvent: [Event, {oldURL: '', newURL: ''}],
    PageTransitionEvent: [Event, {persisted: false}],
    StorageEvent: [Event, {key: null, oldValue: null, newValue: null, url: '', storageArea: null}],
    SubmitEvent: [Event, {submitter: null}],
    CloseEvent: [Event, {wasClean: false, code: 0, reason: ''}],
    AnimationEvent: [Event, {animationName: '', elapsedTime: 0, pseudoElement: ''}],
    TransitionEvent: [Event, {propertyName: '', elapsedTime: 0, pseudoElement: ''}],
    ClipboardEvent: [Event, {clipboardData: null}],
    ToggleEvent: [Event, {oldState: '', newState: '', source: null}],
    FormDataEvent: [Event, {formData: null}],
    MediaQueryListEvent: [Event, {media: '', matches: false}],
  };
  // Those of a window's user interface descend from its `UIEvent` and
  // `MouseEvent`, which a worker's global scope does not have.
  if (typeof UIEvent !== 'undefined') Object.assign(events, {
    FocusEvent: [UIEvent, {relatedTarget: null}],
    InputEvent: [UIEvent, {data: null, inputType: '', isComposing: false}],
    CompositionEvent: [UIEvent, {data: ''}],
    TouchEvent: [UIEvent, {touches: [], targetTouches: [], changedTouches: []}],
    PointerEvent: [MouseEvent, {pointerId: 0, width: 1, height: 1, pressure: 0, pointerType: '', isPrimary: false}],
    WheelEvent: [MouseEvent, {deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0}],
    DragEvent: [MouseEvent, {dataTransfer: null}],
  });
  // Each is made the first time it is used: a page uses few of them.
  const later = (target, name, make) => {
    let made;
    Object.defineProperty(target, name, {enumerable: true, get: () => made ??= make()});
  };
  const eventClasses = {};
  for (const name in events) later(eventClasses, name, () => eventClass(name, ...events[name]));

  // Targets a script makes are plain objects. The shared methods learn
  // about them when the first one is made, and nodes keep the native ones.
  const targets = new WeakMap();
  function own(methods) {
    const proto = EventTarget.prototype;
    for (const [name, method] of Object.entries(methods)) {
      const native = proto[name];
      Object.defineProperty(proto, name, {configurable: true, writable: true, enumerable: true, value: {
        [name](...args) {
          const list = targets.get(this);
          return list ? method.call(this, list, ...args) : native.apply(this, args);
        },
      }[name]});
    }
  }
  let installed = false;
  function eventTarget(made) {
    if (!installed) {
      installed = true;
      own({
        addEventListener(all, type, fn, options) {
          if (!fn) return;
          type = String(type);
          if (!all.has(type)) all.set(type, new Map());
          const list = all.get(type);
          if (!list.has(fn)) list.set(fn, options?.once === true);
          options?.signal?.addEventListener('abort', () => list.delete(fn), {once: true});
        },
        removeEventListener(all, type, fn) { all.get(String(type))?.delete(fn); },
        dispatchEvent(all, event) {
          retarget(event, this);
          const call = fn => {
            try { typeof fn === 'function' ? fn.call(this, event) : fn.handleEvent(event); }
            catch (error) { reportError(error); }
          };
          const handler = this['on' + event.type];
          if (typeof handler === 'function') call(handler);
          const list = all.get(event.type);
          for (const [fn, once] of [...list ?? []]) {
            if (!list.has(fn)) continue;
            if (once) list.delete(fn);
            call(fn);
          }
          return !event.defaultPrevented;
        },
      });
    }
    const target = Object.create(made.prototype);
    targets.set(target, new Map());
    return target;
  }
  const reportError = error => { setTimeout(() => { throw error; }, 0); };

  class AbortSignal extends EventTarget {
    aborted = false;
    reason = undefined;
    onabort = null;
    throwIfAborted() { if (this.aborted) throw this.reason; }
    static abort(reason) { const c = new AbortController(); c.abort(reason); return c.signal; }
    static timeout(ms) {
      const c = new AbortController();
      setTimeout(() => c.abort(new DOMException('The operation timed out', 'TimeoutError')), ms);
      return c.signal;
    }
    static any(signals) {
      const c = new AbortController();
      for (const signal of signals) {
        if (signal.aborted) { c.abort(signal.reason); break; }
        signal.addEventListener('abort', () => c.abort(signal.reason), {once: true});
      }
      return c.signal;
    }
  }
  class AbortController {
    signal = new AbortSignal();
    abort(reason = new DOMException('The operation was aborted', 'AbortError')) {
      if (this.signal.aborted) return;
      this.signal.aborted = true;
      this.signal.reason = reason;
      this.signal.dispatchEvent(new Event('abort'));
    }
  }

  // There is no socket transport. Pages hear what a browser says when a
  // connection cannot be made, and use what they have for that.
  class WebSocket extends EventTarget {
    onopen = null;
    onmessage = null;
    onerror = null;
    onclose = null;
    readyState = 0;
    bufferedAmount = 0;
    binaryType = 'blob';
    extensions = '';
    protocol = '';
    #id;
    #poll() {
      const raw = engine.socket('poll', this.#id, '');
      if (raw) {
        const [kind,value,reason] = JSON.parse(raw);
        if (kind === 'error' || kind === 'close') {
          this.readyState = 3;
          if (kind === 'error') this.dispatchEvent(new Event('error'));
          this.dispatchEvent(new eventClasses.CloseEvent('close', {code:value??1006, reason:reason??'', wasClean:kind==='close'}));
          return;
        }
        if (kind === 'open') {
          if (this.readyState === 0) {
            this.readyState = 1;
            this.protocol = value;
            this.dispatchEvent(new Event('open'));
          }
        } else {
          let data = value;
          if (kind === 'binary') {
            const bytes = Uint8Array.from(atob(value), ch=>ch.charCodeAt(0));
            data = this.binaryType === 'arraybuffer' ? bytes.buffer : new Blob([bytes]);
          }
          this.dispatchEvent(new eventClasses.MessageEvent('message', {data,origin:new URL(this.url).origin}));
        }
      }
      setTimeout(()=>this.#poll(),raw ? 0 : 10);
    }
    constructor(address, protocols=[]) {
      super();
      const url = new URL(address, typeof document === 'undefined' ? location.href : document.URL);
      const scheme = {'http:': 'ws:', 'https:': 'wss:'}[url.protocol] ?? url.protocol;
      protocols = typeof protocols === 'string' ? [protocols] : Array.from(protocols, String);
      if (!/^wss?:$/.test(scheme) || url.href.includes('#') || new Set(protocols).size !== protocols.length ||
          protocols.some(p=>!/^[!#$%&'*+.^_\x60|~0-9a-z-]+$/i.test(p))) throw new DOMException('Invalid WebSocket address or protocol', 'SyntaxError');
      this.url = scheme + url.href.slice(url.protocol.length);
      this.#id = engine.socket('open', this.url, protocols.join(', '));
      setTimeout(()=>this.#poll(),0);
    }
    send(data) {
      if (this.readyState === 0) throw new DOMException('Still connecting', 'InvalidStateError');
      if (this.readyState !== 1) return;
      if (data instanceof Blob || data instanceof ArrayBuffer || ArrayBuffer.isView(data)) {
        const bytes = data instanceof Blob ? blobBytes(data) : bytesOf(data);
        let raw = '';
        for(let i=0;i<bytes.length;i+=8192) raw+=String.fromCharCode(...bytes.subarray(i,i+8192));
        engine.socket('binary',this.#id,btoa(raw));
      } else engine.socket('text',this.#id,String(data));
    }
    close(code=1000,reason='') {
      if (code!==1000 && !(code>=3000 && code<=4999)) throw new DOMException('Invalid close code','InvalidAccessError');
      if (new TextEncoder().encode(reason).length>123) throw new DOMException('Reason too long','SyntaxError');
      if (this.readyState<2) {
        engine.socket('close',this.#id,JSON.stringify([code,String(reason)]));
        this.readyState=2;
      }
    }
  }
  for (const [i, name] of ['CONNECTING', 'OPEN', 'CLOSING', 'CLOSED'].entries())
    for (const at of [WebSocket, WebSocket.prototype]) Object.defineProperty(at, name, {value: i, enumerable: true});

  // A dedicated worker: the engine runs its thread, and what the thread
  // says back is an event here.
  class Worker extends EventTarget {
    onmessage = null;
    onmessageerror = null;
    onerror = null;
    #id;
    constructor(address, {type = 'classic', name = ''} = {}) {
      super();
      if (type !== 'classic' && type !== 'module')
        throw new TypeError(`Failed to construct 'Worker': Unknown worker type '${type}'.`);
      this.#id = engine.start(new URL(address, document.baseURI).href, type === 'module', String(name), this);
    }
    postMessage(message, transfer = []) { engine.post(this.#id, message, transfer); }
    terminate() { engine.end(this.#id); }
  }

  function structuredClone(value) {
    const seen = new Map();
    const copy = v => {
      if (typeof v === 'function' || typeof v === 'symbol') throw new DOMException('The value could not be cloned', 'DataCloneError');
      if (typeof v !== 'object' || v === null) return v;
      if (seen.has(v)) return seen.get(v);
      const keep = made => { seen.set(v, made); return made; };
      if (v instanceof Date) return keep(new Date(v));
      if (v instanceof RegExp) return keep(new RegExp(v.source, v.flags));
      if (v instanceof ArrayBuffer) return keep(v.slice(0));
      if (ArrayBuffer.isView(v)) {
        const buffer = copy(v.buffer);
        return keep(new v.constructor(buffer, v.byteOffset, v instanceof DataView ? v.byteLength : v.length));
      }
      if (v instanceof Map) { const m = keep(new Map()); for (const [k, x] of v) m.set(copy(k), copy(x)); return m; }
      if (v instanceof Set) { const s = keep(new Set()); for (const x of v) s.add(copy(x)); return s; }
      if (v instanceof Error) return keep(Object.assign(new (globalThis[v.name] ?? Error)(v.message), {stack: v.stack}));
      if ((typeof Node !== 'undefined' && v instanceof Node) || v === globalThis) throw new DOMException('The value could not be cloned', 'DataCloneError');
      const made = keep(Array.isArray(v) ? new Array(v.length) : {});
      for (const key of Object.keys(v)) made[key] = copy(v[key]);
      return made;
    };
    return copy(value);
  }

  // Each message is a task of its own, as a zero timer is.
  class MessagePort extends EventTarget {
    #peer = null;
    #open = false;
    #held = [];
    #handler = null;
    static link(a, b) { a.#peer = b; b.#peer = a; }
    get onmessage() { return this.#handler; }
    set onmessage(fn) { this.#handler = fn; this.start(); }
    postMessage(data) {
      const peer = this.#peer;
      if (!peer) return;
      const copy = structuredClone(data);
      if (peer.#open) peer.#deliver(copy); else peer.#held.push(copy);
    }
    #deliver(data) {
      setTimeout(() => { if (this.#peer) this.dispatchEvent(new eventClasses.MessageEvent('message', {data})); }, 0);
    }
    start() {
      if (this.#open) return;
      this.#open = true;
      for (const data of this.#held.splice(0)) this.#deliver(data);
    }
    close() { if (this.#peer) this.#peer.#peer = null; this.#peer = null; }
  }
  class MessageChannel {
    port1 = new MessagePort();
    port2 = new MessagePort();
    constructor() { MessagePort.link(this.port1, this.port2); }
  }
  // The channels of one name in this realm. Other tabs are other pages.
  const channels = new Map();
  class BroadcastChannel extends EventTarget {
    onmessage = null;
    onmessageerror = null;
    #closed = false;
    constructor(name) {
      super();
      this.name = String(name);
      if (!channels.has(this.name)) channels.set(this.name, new Set());
      channels.get(this.name).add(this);
    }
    postMessage(data) {
      if (this.#closed) throw new DOMException('The channel is closed', 'InvalidStateError');
      for (const other of channels.get(this.name)) {
        if (other === this) continue;
        const copy = structuredClone(data);
        setTimeout(() => { if (!other.#closed) other.dispatchEvent(new eventClasses.MessageEvent('message', {data: copy, origin: globalThis.origin ?? location.origin})); }, 0);
      }
    }
    close() { this.#closed = true; channels.get(this.name).delete(this); }
  }
  let blobBytes;
  class Blob {
    #bytes;
    static { blobBytes = blob => blob.#bytes; }
    constructor(parts = [], {type = ''} = {}) {
      const all = Array.from(parts, part => part instanceof Blob ? part.#bytes
        : part instanceof ArrayBuffer || ArrayBuffer.isView(part) ? bytesOf(part) : new TextEncoder().encode(part));
      this.#bytes = new Uint8Array(all.reduce((n, b) => n + b.length, 0));
      let at = 0;
      for (const b of all) { this.#bytes.set(b, at); at += b.length; }
      this.type = String(type).toLowerCase();
    }
    get size() { return this.#bytes.length; }
    async arrayBuffer() { return this.#bytes.slice().buffer; }
    async bytes() { return this.#bytes.slice(); }
    async text() { return new TextDecoder().decode(this.#bytes); }
    slice(start, end, type = '') { return new Blob([this.#bytes.slice(start, end)], {type}); }
    stream() {
      const bytes = this.#bytes;
      return new ReadableStream({start(c) { if (bytes.length) c.enqueue(bytes.slice()); c.close(); }});
    }
  }
  // What `URL.createObjectURL` keeps of a `Blob`: its bytes and its type,
  // or nothing for what is not one. The native `URL` asks with it.
  const blobOf = blob => blob instanceof Blob ? [blobBytes(blob), blob.type] : null;
  for (const [name, made] of Object.entries({Blob}))
    Object.defineProperty(made.prototype, Symbol.toStringTag, {value: name, configurable: true});
  class File extends Blob {
    get [Symbol.toStringTag]() { return 'File'; }
    constructor(parts, name, options = {}) {
      super(parts, options);
      this.name = String(name);
      this.lastModified = options.lastModified ?? Date.now();
    }
  }
  class FileReader extends EventTarget {
    readyState = 0;
    result = null;
    error = null;
    #read(make) {
      this.readyState = 1;
      make().then(result => {
        this.readyState = 2;
        this.result = result;
        for (const type of ['load', 'loadend']) this.dispatchEvent(new eventClasses.ProgressEvent(type));
      });
    }
    readAsText(blob) { this.#read(() => blob.text()); }
    readAsArrayBuffer(blob) { this.#read(() => blob.arrayBuffer()); }
    readAsDataURL(blob) {
      this.#read(async () => {
        let text = '';
        for (const b of await blob.bytes()) text += String.fromCharCode(b);
        return `data:${blob.type || 'application/octet-stream'};base64,${btoa(text)}`;
      });
    }
  }
  const fileToken = {};
  class FileList {
    constructor(token, files) {
      if (token !== fileToken) throw new TypeError('Illegal constructor');
      files.forEach((file, i) => Object.defineProperty(this, i, {value:file, enumerable:true}));
      Object.defineProperty(this, 'length', {value:files.length});
      Object.freeze(this);
    }
    item(index) { return this[index] ?? null; }
    [Symbol.iterator]() { return Array.prototype.values.call(this); }
  }
  class DataTransfer {
    #files = [];
    #kept = new Map();
    dropEffect = 'none';
    effectAllowed = 'none';
    get files() { return new FileList(fileToken, this.#files); }
    get types() { return [...this.#kept.keys(), ...this.#files.length ? ['Files'] : []]; }
    #name(type) { type = String(type).toLowerCase(); return type === 'text' ? 'text/plain' : type === 'url' ? 'text/uri-list' : type; }
    setData(type, data) { this.#kept.set(this.#name(type), String(data)); }
    getData(type) { return this.#kept.get(this.#name(type)) ?? ''; }
    clearData(type) { if (type === undefined) this.#kept.clear(); else this.#kept.delete(this.#name(type)); }
    setDragImage() {}
    constructor() {
      const files = this.#files;
      this.items = {
        get length() { return files.length; },
        add(file) {
          if (!(file instanceof File)) throw new TypeError('Expected a File');
          files.push(file);
          return {kind:'file', type:file.type, getAsFile:()=>file};
        },
        remove(i) { files.splice(i, 1); },
        clear() { files.length = 0; },
      };
    }
  }
  const building = new WeakSet();
  class FormData {
    #entries = [];
    constructor(form, submitter) {
      if (!form) return;
      if (building.has(form)) throw new DOMException('The form is constructing its entry list', 'InvalidStateError');
      building.add(form);
      for (const el of form.elements) {
        const name = el.getAttribute('name');
        const own = shared.associated.get(el);
        if (own) {
          // What a custom element gave for itself.
          if (own.value instanceof FormData) for (const [key, value] of own.value) this.append(key, value);
          else if (name && own.value != null && !el.hasAttribute('disabled')) this.append(name, own.value);
          continue;
        }
        if (!name || el.disabled || el.closest('fieldset[disabled]') || el.closest('datalist')) continue;
        if (el === submitter) this.append(name, el.value);
        else if (el.localName === 'select') {
          for (const option of el.selectedOptions) if (!option.disabled) this.append(name, option.value);
        } else if (el.files) {
          if (!el.files.length) this.append(name, new File([], '', {type:'application/octet-stream'}));
          for (const file of el.files) this.append(name, file);
        } else if (/^(checkbox|radio)$/.test(el.type)) {
          if (el.checked) this.append(name, el.getAttribute('value') ?? 'on');
        } else if (/^(input|textarea)$/.test(el.localName) && !/^(submit|button|reset|image)$/.test(el.type)) this.append(name, el.value);
      }
      try { form.dispatchEvent(new eventClasses.FormDataEvent('formdata', {bubbles: true, formData: this})); }
      finally { building.delete(form); }
    }
    append(name, value, filename) {
      if (value instanceof Blob) {
        if (!(value instanceof File) || filename !== undefined)
          value = new File([value], filename ?? 'blob', {type:value.type, lastModified:value.lastModified});
      } else {
        if (filename !== undefined) throw new TypeError('Expected a Blob');
        value = String(value);
      }
      this.#entries.push([String(name), value]);
    }
    // The controlled tab passes JSON to its navigation driver.
    __stintMultipart() {
      const [bytes, mime] = bodyOf(this);
      let raw = '';
      for (let i=0; i<bytes.length; i+=8192) raw += String.fromCharCode(...bytes.subarray(i,i+8192));
      return {mime, base64:btoa(raw)};
    }
    delete(name) { this.#entries = this.#entries.filter(([k]) => k !== String(name)); }
    get(name) { return this.#entries.find(([k]) => k === String(name))?.[1] ?? null; }
    getAll(name) { return this.#entries.filter(([k]) => k === String(name)).map(([, v]) => v); }
    has(name) { return this.#entries.some(([k]) => k === String(name)); }
    set(name, value, filename) { this.delete(name); this.append(name, value, filename); }
    forEach(fn, receiver) { for (const [k, v] of this) fn.call(receiver, v, k, this); }
    *entries() { yield* this.#entries; }
    *keys() { for (const [k] of this.#entries) yield k; }
    *values() { for (const [, v] of this.#entries) yield v; }
    [Symbol.iterator]() { return this.entries(); }
  }

  // What a request sends for a body object, and its type.
  function bodyOf(body) {
    if (body instanceof Blob) return [blobBytes(body), body.type];
    if (body instanceof ArrayBuffer || ArrayBuffer.isView(body)) return [bytesOf(body).slice(), ''];
    if (body instanceof ReadableStream) throw new TypeError('Streams cannot be sent');
    if (!(body instanceof FormData)) return [String(body), 'text/plain;charset=UTF-8'];
    const line = '----StintForm' + Math.random().toString(36).slice(2) + Date.now().toString(36);
    const quoted = name => name.replace(/\r\n?|\n/g, '%0D%0A').replace(/"/g, '%22');
    const parts = [];
    for (const [name, value] of body) {
      const head = `--${line}\r\nContent-Disposition: form-data; name="${quoted(name)}"`;
      if (value instanceof Blob)
        parts.push(`${head}; filename="${quoted(value.name ?? 'blob')}"\r\nContent-Type: ${/^[\x20-\x7e]+$/.test(value.type) ? value.type : 'application/octet-stream'}\r\n\r\n`, value, '\r\n');
      else parts.push(`${head}\r\n\r\n${value.replace(/\r\n?|\n/g, '\r\n')}\r\n`);
    }
    parts.push(`--${line}--\r\n`);
    return [blobBytes(new Blob(parts)), 'multipart/form-data; boundary=' + line];
  }

  class BeforeUnloadEvent extends Event {
    returnValue = '';
    constructor() { super('beforeunload', {cancelable: true}); }
  }
  // How a stream counts what waits in it.
  class CountQueuingStrategy { constructor({highWaterMark}) { this.highWaterMark = highWaterMark; } size() { return 1; } }
  class ByteLengthQueuingStrategy { constructor({highWaterMark}) { this.highWaterMark = highWaterMark; } size(chunk) { return chunk.byteLength; } }

  // Reports each target once, with the size the layout has then.
  class ResizeObserver {
    #targets = new Set();
    #pending = new Set();
    #callback;
    constructor(callback) {
      if (typeof callback !== 'function') throw new TypeError('Expected a callback');
      this.#callback = callback;
    }
    observe(target) {
      if (!(target instanceof Element)) throw new TypeError('Expected Element');
      if (this.#targets.has(target)) return;
      this.#targets.add(target);
      if (!this.#pending.size) requestAnimationFrame(() => {
        const entries = [...this.#pending].map(target => {
          const {width, height} = target.getBoundingClientRect();
          const size = [{inlineSize: width, blockSize: height}];
          return {target, contentRect: new DOMRect(0, 0, width, height), contentBoxSize: size, borderBoxSize: size, devicePixelContentBoxSize: size};
        });
        this.#pending.clear();
        if (entries.length) this.#callback(entries, this);
      });
      this.#pending.add(target);
    }
    unobserve(target) { this.#targets.delete(target); this.#pending.delete(target); }
    disconnect() { this.#targets.clear(); this.#pending.clear(); }
  }

  function Image(width, height) {
    const image = document.createElement('img');
    if (width !== undefined) image.setAttribute('width', width);
    if (height !== undefined) image.setAttribute('height', height);
    return image;
  }
  function Option(text = '', value, selected = false) {
    const option = document.createElement('option');
    option.textContent = text;
    if (value !== undefined) option.setAttribute('value', value);
    if (selected) option.setAttribute('selected', '');
    return option;
  }

  const all = {
    bodyOf, blobOf, eventTarget, TextEncoder, TextDecoder, TextEncoderStream, TextDecoderStream, ReadableStream, WritableStream, TransformStream,
    AbortController, AbortSignal, MessageChannel, MessagePort, BroadcastChannel, structuredClone, reportError, CountQueuingStrategy, ByteLengthQueuingStrategy, BeforeUnloadEvent,
    Blob, File, FileReader, FileList, DataTransfer, FormData, ResizeObserver, WebSocket, Worker,
  };
  for (const name in events) later(all, name, () => eventClasses[name]);
  for (const [make, base] of [[Image, 'HTMLImageElement'], [Option, 'HTMLOptionElement']])
    later(all, make.name, () => { make.prototype = globalThis[base].prototype; return make; });
  return all;
})
