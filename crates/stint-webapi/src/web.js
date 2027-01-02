// This closure owns the native request bridge. Page scripts can only queue
// requests. The loader validates the URL again and owns all network I/O.
((submit, storage, platform, retarget, templateContent, shared) => {
  'use strict';
  shared ??= {};
  function expose(name, value) {
    Object.defineProperty(globalThis, name, {value, configurable: true, writable: true});
  }

  // Whether this is a window's global scope or a worker's.
  const inAWindow = typeof document !== 'undefined';
  // Where a page is, which a window reads from its document and a worker
  // from its location, and the origin that means.
  const here = () => inAWindow ? document.baseURI ?? document.URL : location.href;
  const origin = () => inAWindow ? new URL(document.URL).origin : location.origin;

  // What `demand.rs` has made when a page first asks for it, by group.
  const makers = shared.makers = {};
  // The custom elements that take part in forms, with what each has to send,
  // and the shadow root of each element that has one.
  shared.associated = new WeakMap();
  const roots = shared.roots = new WeakMap();
  const made = () => rest ??= platform()(retarget, shared);
  // Every element is an HTMLElement here. These classes tell them apart by
  // tag.
  function elementClass(name, matches, base = HTMLElement) {
    const made = {[name]: function() { throw new TypeError('Illegal constructor'); }}[name];
    Object.setPrototypeOf(made, base);
    made.prototype = Object.create(base.prototype, {
      constructor: {value: made, configurable: true, writable: true},
    });
    Object.defineProperty(made, 'prototype', {writable: false});
    Object.defineProperty(made, Symbol.hasInstance, {
      value: el => el instanceof HTMLElement && matches(el[Symbol.toStringTag]),
    });
    // Scripts that fill in a field borrow these from its own class.
    const own = {HTMLInputElement: ['value', 'checked', 'files'], HTMLTextAreaElement: ['value'],
      HTMLSelectElement: ['value', 'selectedIndex'], HTMLOptionElement: ['selected']}[name];
    for (const key of own ?? []) Object.defineProperty(made.prototype, key, Object.getOwnPropertyDescriptor(HTMLElement.prototype, key));
    if (name === 'HTMLMediaElement') ['HAVE_NOTHING', 'HAVE_METADATA', 'HAVE_CURRENT_DATA', 'HAVE_FUTURE_DATA', 'HAVE_ENOUGH_DATA'].concat(['NETWORK_EMPTY', 'NETWORK_IDLE', 'NETWORK_LOADING', 'NETWORK_NO_SOURCE'])
      .forEach((name, i) => Object.defineProperty(made, name, {value: i > 4 ? i - 5 : i, enumerable: true}));
    if (name === 'HTMLScriptElement') made.supports = type => /^(classic|module|importmap)$/.test(type);
    return made;
  }
  makers.element = name => name === 'HTMLMediaElement'
    ? elementClass(name, own => own === 'HTMLAudioElement' || own === 'HTMLVideoElement')
    : elementClass(name, own => own === name, /^HTML(Audio|Video)Element$/.test(name) ? HTMLMediaElement : HTMLElement);
  // SVG elements are plain elements here; these are for `instanceof`.
  makers.svg = name => {
    // The ones that are drawn, which scripts ask for as one.
    const drawn = /^(a|circle|clippath|defs|ellipse|foreignobject|g|image|line|path|polygon|polyline|rect|svg|switch|symbol|text|textpath|tspan|use)$/i;
    const tag = name.slice(3, -7).toLowerCase();
    const [base, matches] = !tag ? [Element, () => true]
      : tag === 'graphics' ? [SVGElement, name => drawn.test(name)]
      : tag === 'geometry' ? [SVGGraphicsElement, name => /^(circle|ellipse|line|path|polygon|polyline|rect)$/.test(name)]
      : [drawn.test(tag) ? SVGGraphicsElement : SVGElement, name => name.toLowerCase() === tag];
    const made = {[name]: function () { throw new TypeError('Illegal constructor'); }}[name];
    Object.setPrototypeOf(made, base);
    made.prototype = Object.create(base.prototype, {
      constructor: {value: made, configurable: true, writable: true},
    });
    Object.defineProperty(made, Symbol.hasInstance, {
      value: el => el instanceof Element && el.namespaceURI === 'http://www.w3.org/2000/svg' && matches(el.localName),
    });
    return made;
  };

  let rest;
  makers.platform = name => made()[name];
  const {prototype} = EventTarget;
  expose('EventTarget', function EventTarget() {
    if (!new.target) throw new TypeError("Class constructor EventTarget cannot be invoked without 'new'");
    return made().eventTarget(new.target);
  });
  EventTarget.prototype = prototype;

  // Header names a page may not send, as the Fetch standard lists them.
  const FORBIDDEN = /^(accept-charset|accept-encoding|access-control-request-.*|connection|content-length|cookie2?|date|dnt|expect|host|keep-alive|origin|referer|set-cookie|te|trailer|transfer-encoding|upgrade|via|proxy-.*|sec-.*)$/;
  const headerName = name => {
    name = String(name).toLowerCase();
    if (!/^[!#$%&'*+.^_`|~0-9a-z-]+$/.test(name)) throw new TypeError('Invalid header name');
    return name;
  };
  const headerValue = value => {
    value = String(value).replace(/^[\t\n\r ]+|[\t\n\r ]+$/g, '');
    if (/[\0\r\n]|[^\0-\xff]/.test(value)) throw new TypeError('Invalid header value');
    return value;
  };
  class Headers {
    #map = new Map();
    #cookies = [];
    constructor(init) {
      if (init) for (const [k, v] of init[Symbol.iterator] ? init : Object.entries(init)) this.append(k, v);
    }
    append(k, v) {
      k = headerName(k);
      v = headerValue(v);
      // Each cookie stays a header of its own.
      if (k === 'set-cookie') this.#cookies.push(v);
      this.#map.set(k, this.#map.has(k) ? this.#map.get(k) + ', ' + v : v);
    }
    set(k, v) { k = headerName(k); if (k === 'set-cookie') this.#cookies = [headerValue(v)]; this.#map.set(k, headerValue(v)); }
    getSetCookie() { return [...this.#cookies]; }
    get(k) { return this.#map.get(String(k).toLowerCase()) ?? null; }
    has(k) { return this.#map.has(String(k).toLowerCase()); }
    delete(k) { k = String(k).toLowerCase(); if (k === 'set-cookie') this.#cookies = []; this.#map.delete(k); }
    forEach(fn, receiver) { for (const [k, v] of this) fn.call(receiver, v, k, this); }
    *entries() {
      for (const [k, v] of [...this.#map].sort(([a], [b]) => a < b ? -1 : 1))
        if (k === 'set-cookie') for (const cookie of this.#cookies) yield [k, cookie]; else yield [k, v];
    }
    *keys() { for (const [k] of this) yield k; }
    *values() { for (const [, v] of this) yield v; }
    [Symbol.iterator]() { return this.entries(); }
  }
  expose('Headers', Headers);
  // What the loader is to send of a page's own headers, one to a line.
  const sent = headers => {
    let lines = '';
    for (const [k, v] of headers) if (!FORBIDDEN.test(k)) lines += k + ':' + v + '\n';
    return lines;
  };

  const METHODS = /^(delete|get|head|options|post|put)$/i;
  const methodName = method => {
    method = String(method);
    if (!/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(method)) throw new DOMException('Invalid method', 'SyntaxError');
    if (/^(connect|trace|track)$/i.test(method)) throw new DOMException('Forbidden method', 'SecurityError');
    return METHODS.test(method) ? method.toUpperCase() : method;
  };
  // A body as text or bytes, and the type it has unless the page says.
  const payload = body => {
    if (body == null) return [null, ''];
    if (typeof body !== 'object') return [String(body), 'text/plain;charset=UTF-8'];
    if (body instanceof URLSearchParams) return [body.toString(), 'application/x-www-form-urlencoded;charset=UTF-8'];
    return made().bodyOf(body);
  };
  let dataOf;
  class Request {
    #data;
    static { dataOf = request => request.#data; }
    constructor(input, init) {
      init ??= {};
      const from = input instanceof Request ? input : null;
      this.url = from?.url ?? new URL(input, here()).href;
      // Other names than these are sent as they are spelt.
      try { this.method = methodName(init.method ?? from?.method ?? 'GET'); }
      catch (error) { throw new TypeError(error.message); }
      this.headers = new Headers(init.headers ?? from?.headers);
      this.body = init.body ?? from?.body ?? null;
      this.signal = init.signal ?? from?.signal ?? null;
      this.credentials = init.credentials ?? from?.credentials ?? 'same-origin';
      this.redirect = init.redirect ?? from?.redirect ?? 'follow';
      if (!['follow','manual','error'].includes(this.redirect)) throw new TypeError('Invalid redirect mode');
      this.mode = init.mode ?? from?.mode ?? 'cors';
      if (this.body != null && /^(GET|HEAD)$/.test(this.method))
        throw new TypeError('Request with GET/HEAD method cannot have body');
      let type = '';
      if (init.body == null && from) this.#data = from.#data;
      else [this.#data, type] = payload(this.body);
      if (type && !this.headers.has('content-type')) this.headers.set('content-type', type);
    }
    get destination() { return ''; }
    get referrer() { return 'about:client'; }
    get cache() { return 'default'; }
    clone() {
      if (this.#read) throw new TypeError('Body already consumed');
      return new Request(this);
    }
    // The body is read as a response's is.
    #read = false;
    get bodyUsed() { return this.#read; }
    #whole() {
      if (this.#read) throw new TypeError('Body already consumed');
      this.#read = this.#data != null;
      return new Response(this.#data, {headers: this.headers});
    }
    async text() { return this.#whole().text(); }
    async json() { return this.#whole().json(); }
    async bytes() { return this.#whole().bytes(); }
    async arrayBuffer() { return this.#whole().arrayBuffer(); }
    async blob() { return this.#whole().blob(); }
    async formData() { return this.#whole().formData(); }
    get referrerPolicy() { return ''; }
    get integrity() { return ''; }
    get keepalive() { return false; }
  }
  expose('Request', Request);

  class Response {
    static error() {
      const response = new Response(null);
      response.status = 0;
      response.type = 'error';
      return response;
    }
    static json(data, init = {}) {
      const headers = new Headers(init.headers);
      if (!headers.has('content-type')) headers.set('content-type', 'application/json');
      return new Response(JSON.stringify(data), {...init, headers});
    }
    #body;
    #used = false;
    constructor(body = '', init = {}) {
      let kind = '';
      this.redirected = !!init.redirected;
      if (body instanceof ReadableStream) this.#stream = body;
      else if (body == null) this.#body = null;
      else {
        const [data, type] = payload(body);
        kind = type;
        this.#body = data instanceof Uint8Array ? data : new TextEncoder().encode(data);
      }
      this.status = init.status ?? 200;
      this.statusText = init.statusText ?? '';
      this.type = init.type ?? 'default';
      this.url = init.url ?? '';
      this.headers = new Headers(init.headers);
      if (kind && !this.headers.has('content-type')) this.headers.set('content-type', kind);
    }
    get ok() { return this.status >= 200 && this.status < 300; }
    get bodyUsed() { return this.#used || !!this.#stream?.disturbed; }
    async text() { return new TextDecoder().decode(await this.bytes()); }
    async json() { return JSON.parse(await this.text()); }
    async bytes() {
      if (this.bodyUsed || this.#stream?.locked) throw new TypeError('Body already consumed');
      if (!this.body) return new Uint8Array();
      this.#used = true;
      const chunks = [];
      let size = 0;
      const reader = this.body.getReader();
      while (true) {
        const {value, done} = await reader.read();
        if (done) break;
        chunks.push(value);
        size += value.length;
      }
      const data = new Uint8Array(size);
      let at = 0;
      for (const chunk of chunks) { data.set(chunk, at); at += chunk.length; }
      return data;
    }
    async arrayBuffer() { return (await this.bytes()).buffer; }
    async blob() { return new Blob([await this.bytes()], {type: this.headers.get('content-type') ?? ''}); }
    async formData() {
      const type = this.headers.get('content-type') ?? '';
      const data = new FormData();
      if (/^application\/x-www-form-urlencoded/i.test(type)) {
        for (const [name, value] of new URLSearchParams(await this.text())) data.append(name, value);
        return data;
      }
      const line = /^multipart\/form-data;.*boundary="?([^";]+)/i.exec(type)?.[1];
      if (!line) throw new TypeError('The body is not form data');
      // One character to a byte, so that a file comes out as it went in.
      const bytes = await this.bytes();
      let raw = '';
      for (let i = 0; i < bytes.length; i += 8192) raw += String.fromCharCode(...bytes.subarray(i, i + 8192));
      const plain = text => Uint8Array.from(text, c => c.charCodeAt(0));
      const read = text => new TextDecoder().decode(plain(text));
      for (const part of ('\r\n' + raw).split('\r\n--' + line).slice(1, -1)) {
        const at = part.indexOf('\r\n\r\n');
        const head = read(part.slice(0, at)), body = part.slice(at + 4);
        const name = /[; ]name="([^"]*)"/i.exec(head)?.[1];
        const filename = /[; ]filename="([^"]*)"/i.exec(head)?.[1];
        if (name === undefined) continue;
        if (filename === undefined) data.append(name, read(body));
        else data.append(name, new File([plain(body)], filename, {type: /^content-type:\s*(.+)$/im.exec(head)?.[1].trim() ?? 'text/plain'}));
      }
      return data;
    }
    static json(value, init = {}) {
      const headers = new Headers(init.headers);
      if (!headers.has('content-type')) headers.set('content-type', 'application/json');
      return new Response(JSON.stringify(value), {...init, headers});
    }
    static error() { return new Response(null, {status: 0, type: 'error'}); }
    static redirect(url, status = 302) {
      if (![301, 302, 303, 307, 308].includes(status)) throw new RangeError('Invalid redirect status');
      return new Response(null, {status, headers: {location: new URL(url, here()).href}});
    }
    #stream;
    get body() {
      if (this.#body === null) return null;
      return this.#stream ??= new ReadableStream({start: c => { c.enqueue(this.#body); c.close(); }});
    }
    clone() {
      if (this.bodyUsed || this.#stream?.locked) throw new TypeError('Body already consumed');
      if (!this.body) return new Response(null, this);
      const [left, right] = this.body.tee();
      this.#stream = left;
      return new Response(right, this);
    }
  }
  expose('Response', Response);
  // What hangs off an element, and what a window has: none of it in a worker.
  if (inAWindow) {
    // What is put in a shadow root works for scripts, but is not rendered,
    // serialized or part of the page's text.
    Object.defineProperty(Element.prototype, 'attachShadow', {
      configurable: true, writable: true, enumerable: true, value: function attachShadow(options) {
        if (roots.has(this)) throw new DOMException('The element already has a shadow root', 'NotSupportedError');
        const root = (makers.page('ShadowRoot'), shared.shadow)(this, options);
        roots.set(this, root);
        return root;
      },
    });
    Object.defineProperty(Element.prototype, 'shadowRoot', {
      configurable: true, enumerable: true, get() {
        const root = roots.get(this);
        return root?.mode === 'open' ? root : null;
      },
    });
    // Every element shares one prototype, so this is on all of them. One that
    // means nothing to an element stays an ordinary property.
    Object.defineProperty(HTMLElement.prototype, 'content', {
      configurable: true, enumerable: true,
      get() { return this.localName === 'meta' ? this.getAttribute('content') ?? '' : this.localName === 'template' ? templateContent(this) : undefined; },
      set(value) {
        if (this.localName === 'meta') this.setAttribute('content', value);
        else if (this.localName !== 'template') Object.defineProperty(this, 'content', {value, configurable: true, writable: true, enumerable: true});
      },
    });
  }
  // The headers of an answer, which come one to a line.
  const received = lines => lines.split('\n').slice(0, -1).map(line => {
    const at = line.indexOf(':');
    return [line.slice(0, at), line.slice(at + 1)];
  });
  // A `data:` URL holds its own answer.
  function dataParts(url) {
    const [, head, text] = /^data:([^,]*),([^#]*)/s.exec(url) ?? [];
    if (head === undefined) throw new TypeError('Failed to fetch');
    const bytes = [];
    for (let i = 0; i < text.length; i++) {
      const hex = text[i] === '%' && /^[\da-f]{2}$/i.test(text.slice(i + 1, i + 3));
      bytes.push(hex ? parseInt(text.slice(i + 1, i + 3), 16) : text.charCodeAt(i));
      if (hex) i += 2;
    }
    const encoded = /;\s*base64\s*$/i.test(head);
    const body = encoded ? Uint8Array.from(atob(String.fromCharCode(...bytes)), c => c.charCodeAt(0)) : Uint8Array.from(bytes);
    return [head.replace(/;\s*base64\s*$/i, ''), body];
  }
  function dataResponse(url) {
    const [type, body] = dataParts(url);
    return new Response(body, {url, type: 'basic', headers: {'content-type': type.startsWith(';') ? 'text/plain' + type : type || 'text/plain;charset=US-ASCII'}});
  }
  // The bytes of an image, for a script that draws it: null if there are
  // none, or if it is another origin's that has not said it may be read.
  shared.file = (url, crossOrigin) => {
    try {
      if (/^data:/i.test(url)) return dataParts(url)[1];
      if (crossOrigin === null && !/^blob:/i.test(url) && new URL(url).origin !== origin()) return null;
      const credentials = crossOrigin === null || crossOrigin === 'use-credentials' ? 'include' : 'same-origin';
      return submit(url, true, () => {}, '', 'GET', null, credentials, 'cors', 'follow', true, true);
    } catch { return null; }
  };
  expose('fetch', function fetch(input, init) {
    return new Promise((resolve, reject) => {
      const request = new Request(input, init);
      const signal = request.signal;
      if (signal?.aborted) throw signal.reason;
      let controller, cancelled = false;
      signal?.addEventListener('abort', () => {
        cancelled = true;
        controller?.error(signal.reason);
        reject(signal.reason);
      }, {once: true});
      if (request.url.startsWith('data:')) return resolve(dataResponse(request.url));
      submit(request.url, false, (status, body, url, headers, opaque, stage, data, redirected, foreign) => {
        if (cancelled) return;
        if (!status) {
          const failure = new TypeError('Failed to fetch');
          controller?.error(failure);
          return reject(failure);
        }
        if (stage === 'chunk') return controller.enqueue(data);
        if (stage === 'end') return controller.close();
        if (opaque) return resolve(new Response(null, {status: 0, type: stage === 'manual' ? 'opaqueredirect' : 'opaque'}));
        if (stage === 'headers') body = new ReadableStream({start(c) { controller = c; }, cancel() { cancelled = true; }});
        else if (request.method === 'HEAD' || [204,205,304].includes(status)) body = null;
        resolve(new Response(body, {status, url, redirected, headers: received(headers), type: foreign ? 'cors' : 'basic'}));
      }, sent(request.headers), request.method, dataOf(request), request.credentials, request.mode, request.redirect);
    });
  });

  // The classes are as a browser has them, each handler an accessor of a
  // prototype: zone.js, which Angular runs on, wraps them there, and takes
  // the methods it listens with from `EventTarget`. What dispatches reads
  // them here, past what such a library has put over the accessor.
  const handlers = shared.handlers = new WeakMap();
  const handled = (prototype, kinds) => {
    for (const kind of kinds) Object.defineProperty(prototype, 'on' + kind, {
      configurable: true, enumerable: true,
      get() { return handlers.get(this)[kind] ?? null; },
      set(fn) { handlers.get(this)[kind] = typeof fn === 'function' || typeof fn === 'object' ? fn : null; },
    });
  };
  const making = Symbol();
  class XMLHttpRequestEventTarget extends EventTarget {
    constructor(key) {
      if (key !== making) throw new TypeError('Illegal constructor');
      super();
      handlers.set(this, {});
    }
  }
  handled(XMLHttpRequestEventTarget.prototype, ['loadstart', 'progress', 'abort', 'error', 'load', 'timeout', 'loadend']);
  class XMLHttpRequestUpload extends XMLHttpRequestEventTarget {}
  class XMLHttpRequest extends XMLHttpRequestEventTarget {
    constructor() { super(making); }
    timeout = 0;
    statusText = '';
    responseXML = null;
    #upload;
    get upload() { return this.#upload ??= new XMLHttpRequestUpload(making); }
    overrideMimeType() {}
    #version = 0;
    #sent = false;
    #url;
    #method;
    #async;
    #headers;
    #received = new Headers();
    status = 0;
    readyState = 0;
    responseType = '';
    response = null;
    responseText = '';
    responseURL = '';
    withCredentials = false;
    #fire(type) {
      this.dispatchEvent(type === 'readystatechange' ? new Event(type) : new ProgressEvent(type));
    }
    #state(n) { this.readyState = n; this.#fire('readystatechange'); }
    open(method, url, async = true) {
      this.#method = methodName(method);
      this.#async = !!async;
      this.#headers = new Headers();
      this.#received = new Headers();
      this.#url = String(url);
      this.#version++;
      this.#sent = false;
      this.status = 0;
      this.statusText = '';
      this.response = null;
      this.responseText = this.responseURL = '';
      this.#state(1);
    }
    setRequestHeader(name, value) {
      if (this.readyState !== 1 || this.#sent) throw new DOMException('Not open', 'InvalidStateError');
      this.#headers.append(name, value);
    }
    getResponseHeader(name) {
      return this.#received.get(name);
    }
    getAllResponseHeaders() { return [...this.#received].map(([k, v]) => `${k}: ${v}\r\n`).join(''); }
    abort() {
      this.#version++;
      if (this.#sent) {
        this.#sent = false;
        this.status = 0;
        this.#state(4);
        this.#fire('abort');
        this.#fire('loadend');
      }
      this.readyState = 0;
    }
    send(body = null) {
      if (this.readyState !== 1 || this.#sent) throw new DOMException('Not open', 'InvalidStateError');
      const [data, kind] = payload(/^(GET|HEAD)$/.test(this.#method) ? null : body);
      if (kind && !this.#headers.has('content-type')) this.#headers.set('content-type', kind);
      this.#sent = true;
      const version = this.#version;
      this.#fire('loadstart');
      if (version !== this.#version) return;
      const finish = (status, body, url, headers = '') => {
        if (version !== this.#version) return;
        this.#received = new Headers(received(headers));
        this.status = status;
        if (status) {
          this.responseURL = url;
          this.#state(2);
          if (version !== this.#version) return;
          this.#state(3);
          if (version !== this.#version) return;
          if (this.responseType === 'json') {
            try { this.response = JSON.parse(body); } catch { this.response = null; }
          } else if (typeof body !== 'string') this.response = body;
          else {
            this.response = this.responseText = body;
            if (this.responseType === 'document' || !this.responseType && /[/+]xml\b/i.test(this.#received.get('content-type') ?? '')) {
              const html = /^text\/html/i.test(this.#received.get('content-type') ?? '');
              this.responseXML = typeof DOMParser === 'function' ? new DOMParser().parseFromString(body, html ? 'text/html' : 'text/xml') : null;
              if (this.responseType) { this.response = this.responseXML; this.responseText = ''; }
            }
          }
        }
        this.#sent = false;
        if (status) this.#fire('progress');
        this.#state(4);
        this.#fire(status ? 'load' : 'error');
        this.#fire('loadend');
      };
      // Bytes, and a URL that holds its answer, come as `fetch` has them.
      const bytes = /^(arraybuffer|blob)$/.test(this.responseType);
      if (this.#async && (bytes || this.#url.startsWith('data:'))) {
        fetch(this.#url, {method: this.#method, headers: this.#headers, body: data, credentials: this.withCredentials ? 'include' : 'same-origin'})
          .then(async answer => finish(answer.status, await (bytes ? answer[this.responseType === 'blob' ? 'blob' : 'arrayBuffer']() : answer.text()),
            answer.url, [...answer.headers].map(([k, v]) => `${k}:${v}\n`).join('')))
          .catch(() => finish(0));
        return;
      }
      try { const result = submit(this.#url, true, finish, sent(this.#headers), this.#method, data, this.withCredentials ? 'include' : 'same-origin', 'cors', 'follow', !this.#async);
        if (!this.#async) {
          const [status, text, url, headers] = JSON.parse(result);
          finish(status, text, url, sent(new Headers(headers)));
        }
      }
      catch (error) {
        if (!this.#async) {
          this.#sent = false;
          this.readyState = 4;
          throw new DOMException('Failed to load', 'NetworkError');
        }
        console.error(error.message);
        queueMicrotask(() => finish(0));
      }
    }
  }
  handled(XMLHttpRequest.prototype, ['readystatechange']);
  for (const [i, key] of ['UNSENT','OPENED','HEADERS_RECEIVED','LOADING','DONE'].entries()) {
    for (const obj of [XMLHttpRequest, XMLHttpRequest.prototype])
      Object.defineProperty(obj, key, {value:i, enumerable:true});
  }
  for (const made of [XMLHttpRequest, XMLHttpRequestEventTarget, XMLHttpRequestUpload]) {
    Object.defineProperty(made.prototype, Symbol.toStringTag, {value: made.name, configurable: true});
    expose(made.name, made);
  }

  const decode = s => {
    s = s.replace(/\+/g, ' ');
    try { return decodeURIComponent(s); } catch { return s; }
  };
  const encode = s => encodeURIComponent(s).replace(/%20/g, '+')
    .replace(/[!'()~]/g, c => '%' + c.charCodeAt(0).toString(16).toUpperCase());
  // `url.searchParams`, made when a page first asks for one.
  let paramsOf;
  const urlParams = new WeakMap();
  class URLSearchParams {
    #pairs = [];
    // The URL these are of, and its query when last looked at.
    #url = null;
    #query = '';
    static {
      paramsOf = url => {
        let params = urlParams.get(url);
        if (!params) {
          params = new URLSearchParams();
          params.#url = url;
          urlParams.set(url, params);
        }
        if (params.#query !== url.search) {
          params.#query = url.search;
          params.#pairs = new URLSearchParams(url.search).#pairs;
        }
        return params;
      };
    }
    #save() {
      if (!this.#url) return;
      this.#url.search = this.toString();
      this.#query = this.#url.search;
    }
    constructor(init = '') {
      if (init && typeof init === 'object') {
        for (const pair of init[Symbol.iterator] ? init : Object.entries(init)) {
          const parts = Array.from(pair, String);
          if (parts.length !== 2) throw new TypeError('Expected a name and value');
          this.#pairs.push(parts);
        }
      } else for (const pair of String(init).replace(/^\?/, '').split('&')) {
        if (!pair) continue;
        const [k, ...rest] = pair.split('=');
        this.#pairs.push([decode(k),decode(rest.join('='))]);
      }
    }
    get size() { return this.#pairs.length; }
    get(name) { return this.#pairs.find(([k]) => k === String(name))?.[1] ?? null; }
    getAll(name) { return this.#pairs.filter(([k]) => k === String(name)).map(p => p[1]); }
    has(name, value) { return this.#pairs.some(([k,v]) => k === String(name) && (value === undefined || v === String(value))); }
    append(k, v) { this.#pairs.push([String(k),String(v)]); this.#save(); }
    delete(name, value) {
      this.#pairs = this.#pairs.filter(([k,v]) => k !== String(name) || (value !== undefined && v !== String(value)));
      this.#save();
    }
    set(name, value) {
      const i = this.#pairs.findIndex(([k]) => k === String(name));
      this.#pairs = this.#pairs.filter(([k]) => k !== String(name));
      this.#pairs.splice(i < 0 ? this.size : i, 0, [String(name),String(value)]);
      this.#save();
    }
    sort() { this.#pairs.sort(([a],[b]) => a < b ? -1 : a > b ? 1 : 0); this.#save(); }
    *entries() { for (const [k,v] of this.#pairs) yield [k,v]; }
    *keys() { for (const [k] of this.#pairs) yield k; }
    *values() { for (const [,v] of this.#pairs) yield v; }
    [Symbol.iterator]() { return this.entries(); }
    forEach(fn, receiver) { for (const [k,v] of this) fn.call(receiver,v,k,this); }
    toString() { return this.#pairs.map(([k,v]) => encode(k)+'='+encode(v)).join('&'); }
  }
  expose('URLSearchParams', URLSearchParams);
  Object.defineProperty(URL.prototype, 'searchParams', {
    configurable: true, enumerable: true, get() { return paramsOf(this); },
  });

  // Storage is a window's, and a worker has none.
  if (inAWindow) {
    const stores = new WeakMap();
    // No storage copies or lookups unless a page actually accesses an area.
    class Area extends Map {
      constructor(local) {
        super();
        this.local = local;
        for (const [k,v] of JSON.parse(storage(local))) super.set(k,v);
      }
      save() { storage(this.local, JSON.stringify([...this])); }
      set(k,v) {
        const old = this.get(k);
        super.set(k,v);
        try { this.save(); } catch (e) {
          if (old === undefined) super.delete(k); else super.set(k,old);
          throw e;
        }
        return this;
      }
      delete(k) { const removed = super.delete(k); if (removed) this.save(); return removed; }
      clear() { super.clear(); this.save(); }
    }
    class Storage {
      get length() { return stores.get(this).size; }
      key(i) { return [...stores.get(this).keys()][i >>> 0] ?? null; }
      getItem(k) { return stores.get(this).get(String(k)) ?? null; }
      setItem(k,v) { stores.get(this).set(String(k),String(v)); }
      removeItem(k) { stores.get(this).delete(String(k)); }
      clear() { stores.get(this).clear(); }
    }
    expose('Storage',Storage);
    for (const name of ['localStorage','sessionStorage']) {
      let data;
      const area = new Proxy(new Storage(), {
        get: (t,k,r) => k in t ? Reflect.get(t,k,r) : data.get(k),
        set(t,k,v) { data.set(k,String(v)); return true; },
        deleteProperty(t,k) { data.delete(k); return true; },
        has: (t,k) => k in t || data.has(k),
        ownKeys: () => [...data.keys()],
        getOwnPropertyDescriptor: (t,k) => data.has(k)
          ? {value:data.get(k), writable:true, enumerable:true, configurable:true} : undefined
      });
      Object.defineProperty(globalThis,name,{get() {
        if (!data) {
          data = new Area(name === 'localStorage');
          stores.set(area,data);
        }
        return area;
      }, configurable:true});
    }
  }

  // The window of a frame of another origin, as this one may have it: it
  // takes a message, says whether it is closed and which frames are over
  // it, and refuses the rest, as a browser's does. `post` goes to the
  // frame; `parts` are those frames' windows, as this one may have them.
  function foreignWindow(post, parts) {
    const refuse = () => new DOMException(`Blocked a frame with origin "${origin()}" from accessing a cross-origin frame.`, 'SecurityError');
    const location = new Proxy(Object.create(null), {get() { throw refuse(); }, set() { return true; }});
    const own = {postMessage: post, closed: false, length: 0, opener: null, close() {}, focus() {}, blur() {}};
    own.location = location;
    const itself = ['window', 'self', 'frames'];
    const window = new Proxy(own, {
      get(target, key) {
        if (key in target) return target[key];
        if (itself.includes(key)) return window;
        if (key === Symbol.toStringTag) return 'Window';
        if (key === 'Infinity') return Infinity;
        if (key === 'NaN') return NaN;
        if (key === 'undefined') return undefined;
        throw refuse();
      },
      set() { throw refuse(); },
      has(target, key) { return key in target || itself.includes(key); },
      getPrototypeOf() { return null; },
    });
    // The frames over it; none says it is its own.
    own.top = parts.top ?? window;
    own.parent = parts.parent ?? window;
    return window;
  }
  return Object.assign(shared, {foreignWindow});
})
