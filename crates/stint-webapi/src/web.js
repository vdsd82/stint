// This closure owns the native request bridge. Page scripts can only queue
// requests. The loader validates the URL again and owns all network I/O.
((submit, storage, platform, retarget, templateContent) => {
  'use strict';
  function expose(name, value) {
    Object.defineProperty(globalThis, name, {value, configurable: true, writable: true});
  }

  // Whether this is a window's global scope or a worker's.
  const inAWindow = typeof document !== 'undefined';
  // Where a page is, which a window reads from its document and a worker
  // from its location, and the origin that means.
  const here = () => inAWindow ? document.baseURI ?? document.URL : location.href;
  const origin = () => inAWindow ? new URL(document.URL).origin : location.origin;

  // Every element is an HTMLElement here. These classes tell them apart by
  // tag, and are made when a page first asks for one.
  function lazy(name, make) {
    Object.defineProperty(globalThis, name, {
      get() { const value = make(); expose(name, value); return value; },
      set(value) { expose(name, value); },
      configurable: true,
    });
  }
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
    if (name === 'HTMLScriptElement') made.supports = type => /^(classic|module|importmap)$/.test(type);
    return made;
  }
  // Element classes are a window's: a worker has no elements.
  if (inAWindow) {
    for (const tag of `
      Anchor Area Audio BR Base Body Button Canvas DList Data DataList Details Dialog Div
      Embed FieldSet Form HR Head Heading Html IFrame Image Input LI Label Legend Link Map
      Menu Meta Meter Mod OList Object OptGroup Option Output Paragraph Picture Pre
      Progress Quote Script Select Slot Source Span Style Table TableCaption TableCell
      TableCol TableRow TableSection Template TextArea Time Title Track UList Video`.trim().split(/\s+/)) {
      const name = `HTML${tag}Element`;
      const media = tag === 'Audio' || tag === 'Video';
      lazy(name, () => elementClass(name, own => own === name, media ? HTMLMediaElement : HTMLElement));
    }
    lazy('HTMLMediaElement', () => elementClass('HTMLMediaElement',
      own => own === 'HTMLAudioElement' || own === 'HTMLVideoElement'));

    // SVG elements are plain elements here; these are for `instanceof`.
    const svgClass = (name, base, matches) => lazy(name, () => {
      const made = {[name]: function () { throw new TypeError('Illegal constructor'); }}[name];
      Object.setPrototypeOf(made, base());
      made.prototype = Object.create(base().prototype, {
        constructor: {value: made, configurable: true, writable: true},
      });
      Object.defineProperty(made, Symbol.hasInstance, {
        value: el => el instanceof Element && el.namespaceURI === 'http://www.w3.org/2000/svg' && matches(el.localName),
      });
      return made;
    });
    svgClass('SVGElement', () => Element, () => true);
    // The ones that are drawn, which scripts ask for as one.
    const drawn = /^(a|circle|clippath|defs|ellipse|foreignobject|g|image|line|path|polygon|polyline|rect|svg|switch|symbol|text|textpath|tspan|use)$/i;
    for (const tag of `A Circle ClipPath Defs Desc Ellipse Filter ForeignObject G Image Line LinearGradient Marker Mask Path Pattern
      Polygon Polyline RadialGradient Rect SVG Script Stop Style Switch Symbol TSpan Text TextPath Title Use View`.split(/\s+/))
      svgClass(`SVG${tag}Element`, () => drawn.test(tag) ? SVGGraphicsElement : SVGElement, name => name.toLowerCase() === tag.toLowerCase());
    svgClass('SVGGraphicsElement', () => SVGElement, name => drawn.test(name));
    svgClass('SVGGeometryElement', () => SVGGraphicsElement, name => /^(circle|ellipse|line|path|polygon|polyline|rect)$/.test(name));

  }

  let rest;
  // What only a window has: an `Image` and an `Option` to make from its
  // document, and the observers and events of its page.
  const windowOnly = /^(Image|Option|ResizeObserver|Worker|PopStateEvent|HashChangeEvent|PageTransitionEvent|StorageEvent|SubmitEvent|AnimationEvent|TransitionEvent|ClipboardEvent)$/;
  for (const name of `
    TextEncoder TextDecoder TextEncoderStream TextDecoderStream ReadableStream
    WritableStream TransformStream AbortController AbortSignal MessageChannel
    MessagePort BroadcastChannel structuredClone reportError Blob File FileReader FileList DataTransfer FormData
    ResizeObserver WebSocket Worker Image Option ErrorEvent PromiseRejectionEvent MessageEvent
    ProgressEvent PopStateEvent HashChangeEvent PageTransitionEvent StorageEvent
    SubmitEvent CloseEvent AnimationEvent TransitionEvent ClipboardEvent FocusEvent
    InputEvent CompositionEvent TouchEvent PointerEvent WheelEvent DragEvent`.trim().split(/\s+/)) {
    if (inAWindow || !windowOnly.test(name))
      lazy(name, () => (rest ??= platform()(retarget))[name]);
  }
  const {prototype} = EventTarget;
  expose('EventTarget', function EventTarget() {
    if (!new.target) throw new TypeError("Class constructor EventTarget cannot be invoked without 'new'");
    return (rest ??= platform()(retarget)).eventTarget(new.target);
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
    constructor(init) {
      if (init) for (const [k, v] of init[Symbol.iterator] ? init : Object.entries(init)) this.append(k, v);
    }
    append(k, v) {
      k = headerName(k);
      v = headerValue(v);
      this.#map.set(k, this.#map.has(k) ? this.#map.get(k) + ', ' + v : v);
    }
    set(k, v) { this.#map.set(headerName(k), headerValue(v)); }
    get(k) { return this.#map.get(String(k).toLowerCase()) ?? null; }
    has(k) { return this.#map.has(String(k).toLowerCase()); }
    delete(k) { this.#map.delete(String(k).toLowerCase()); }
    forEach(fn, receiver) { for (const [k, v] of this) fn.call(receiver, v, k, this); }
    *entries() { yield* [...this.#map].sort(([a], [b]) => a < b ? -1 : 1); }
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
    return (rest ??= platform()(retarget)).bodyOf(body);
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
    const roots = new WeakMap();
    Object.defineProperty(Element.prototype, 'attachShadow', {
      configurable: true, writable: true, enumerable: false, value: function attachShadow({mode}) {
        if (roots.has(this)) throw new DOMException('The element already has a shadow root', 'NotSupportedError');
        const root = document.createDocumentFragment();
        const holder = () => document.createElement('div');
        Object.defineProperties(root, {[Symbol.toStringTag]: {value: 'ShadowRoot'}, host: {value: this}, mode: {value: mode}, innerHTML: {
          get() { const box = holder(); box.append(root.cloneNode(true)); return box.innerHTML; },
          set(html) { const box = holder(); box.innerHTML = html; root.replaceChildren(...box.childNodes); },
        }});
        roots.set(this, root);
        return root;
      },
    });
    Object.defineProperty(Element.prototype, 'shadowRoot', {
      configurable: true, enumerable: false, get() {
        const root = roots.get(this);
        return root?.mode === 'open' ? root : null;
      },
    });
    const isDialog = el => el.localName === 'dialog';
    const dialog = el => {
      if (!isDialog(el)) throw new TypeError('Illegal invocation');
      return el;
    };
    const returned = new WeakMap();
    const show = modal => function () {
      if (dialog(this).hasAttribute('open')) {
        if (modal) throw new DOMException('The dialog is already open', 'InvalidStateError');
        return;
      }
      if (modal && !this.isConnected) throw new DOMException('The dialog is not in a document', 'InvalidStateError');
      this.setAttribute('open', '');
    };
    // Every element shares one prototype, so these are on all of them. An
    // `open` that means nothing to an element stays an ordinary property.
    const property = (name, applies, get, set) => Object.defineProperty(HTMLElement.prototype, name, {
      configurable: true, enumerable: false,
      get() { return applies(this) ? get(this) : undefined; },
      set(value) {
        if (applies(this)) set(this, value);
        else Object.defineProperty(this, name, {value, configurable: true, writable: true, enumerable: true});
      },
    });
    property('open', el => isDialog(el) || el.localName === 'details',
      el => el.hasAttribute('open'), (el, on) => { el.toggleAttribute('open', !!on); });
    property('returnValue', isDialog, el => returned.get(el) ?? '', (el, value) => { returned.set(el, String(value)); });
    property('content', el => el.localName === 'template' || el.localName === 'meta',
      el => el.localName === 'meta' ? el.getAttribute('content') ?? '' : templateContent(el),
      (el, value) => { if (el.localName === 'meta') el.setAttribute('content', value); });
    const isForm = el => el.localName === 'form';
    const isControl = el => /^(button|fieldset|input|object|output|select|textarea)$/.test(el.localName);
    const named = (el, name) => el.id === name || el.getAttribute('name') === name;
    // The fields that share a name, which radio buttons answer as one.
    const group = fields => Object.defineProperties(fields, {
      item: {value: i => fields[i] ?? null},
      value: {
        get: () => fields.find(el => el.type === 'radio' && el.checked)?.value ?? '',
        set(value) { const el = fields.find(el => el.type === 'radio' && el.value === String(value)); if (el) el.checked = true; },
      },
      [Symbol.toStringTag]: {value: 'RadioNodeList'},
    });
    const formOf = el => {
      const id = el.getAttribute('form');
      const form = id === null ? el.parentElement?.closest('form') : document.getElementById(id);
      return form && isForm(form) ? form : null;
    };
    property('form', isControl, formOf, () => {});
    property('elements', isForm, form => {
      const list = [...form.getRootNode().querySelectorAll('button,fieldset,input,object,output,select,textarea')]
        .filter(el => formOf(el) === form && el.type !== 'image');
      list.item = i => list[i] ?? null;
      list.namedItem = name => {
        const found = list.filter(el => named(el, String(name)));
        return found.length > 1 ? group(found) : found[0] ?? null;
      };
      for (const el of list) for (const name of [el.id, el.getAttribute('name')])
        if (name && !(name in list)) Object.defineProperty(list, name, {get: () => list.namedItem(name), configurable: true});
      return list;
    }, () => {});
    const selectedFiles = new WeakMap();
    property('files', el => el.localName === 'input', el => {
      if (el.type !== 'file') return null;
      if (!selectedFiles.has(el)) selectedFiles.set(el, new DataTransfer().files);
      return selectedFiles.get(el);
    }, (el, files) => {
      if (files == null || el.type !== 'file') return;
      if (!(files instanceof FileList)) throw new TypeError('Expected a FileList');
      selectedFiles.set(el, files);
    });
    const isSelect = el => el.localName === 'select';
    const options = el => el.querySelectorAll('option');
    property('options', isSelect, options, () => {});
    property('selectedOptions', isSelect, el => [...options(el)].filter(option => option.selected), () => {});
    property('selectedIndex', isSelect, el => [...options(el)].findIndex(option => option.selected),
      (el, at) => { [...options(el)].forEach((option, i) => { option.selected = i === +at; }); });
    property('index', el => el.localName === 'option',
      el => Math.max(0, [...el.closest('select')?.querySelectorAll('option') ?? []].indexOf(el)), () => {});
    property('text', el => /^(option|script|title|a)$/.test(el.localName),
      el => el.localName === 'option' ? el.textContent.trim().replace(/\s+/g, ' ') : el.textContent,
      (el, text) => { el.textContent = text; });
    for (const [name, value] of Object.entries({
      show: show(false),
      showModal: show(true),
      close(result) {
        if (!dialog(this).hasAttribute('open')) return;
        this.removeAttribute('open');
        if (result !== undefined) returned.set(this, String(result));
        setTimeout(() => this.dispatchEvent(new Event('close')));
      },
    })) Object.defineProperty(HTMLElement.prototype, name, {value, configurable: true, writable: true, enumerable: false});
  }
  // The headers of an answer, which come one to a line.
  const received = lines => lines.split('\n').slice(0, -1).map(line => {
    const at = line.indexOf(':');
    return [line.slice(0, at), line.slice(at + 1)];
  });
  // A `data:` URL holds its own answer.
  function dataResponse(url) {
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
    const type = head.replace(/;\s*base64\s*$/i, '');
    return new Response(body, {url, type: 'basic', headers: {'content-type': type.startsWith(';') ? 'text/plain' + type : type || 'text/plain;charset=US-ASCII'}});
  }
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

  class XMLHttpRequest {
    #listeners = new Map();
    // Pages look for these with `in` before they set them.
    onreadystatechange = null;
    onloadstart = null;
    onprogress = null;
    onload = null;
    onerror = null;
    onabort = null;
    ontimeout = null;
    onloadend = null;
    timeout = 0;
    statusText = '';
    responseXML = null;
    upload = Object.assign(new EventTarget(), {onprogress: null, onload: null, onerror: null, onloadend: null});
    overrideMimeType() {}
    addEventListener(type, fn) {
      if (!this.#listeners.has(type)) this.#listeners.set(type, new Set());
      this.#listeners.get(type).add(fn);
    }
    removeEventListener(type, fn) { this.#listeners.get(type)?.delete(fn); }
    dispatchEvent(event) {
      retarget(event, this);
      for (const fn of this.#listeners.get(event.type) ?? []) (typeof fn === 'function' ? fn : fn.handleEvent).call(typeof fn === 'function' ? this : fn, event);
      return !event.defaultPrevented;
    }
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
      const event = type === 'readystatechange' ? new Event(type) : new ProgressEvent(type);
      this.dispatchEvent(event);
      if (typeof this['on'+type] === 'function') this['on'+type](event);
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
  for (const [i, key] of ['UNSENT','OPENED','HEADERS_RECEIVED','LOADING','DONE'].entries()) {
    for (const obj of [XMLHttpRequest, XMLHttpRequest.prototype])
      Object.defineProperty(obj, key, {value:i, enumerable:true});
  }
  expose('XMLHttpRequest', XMLHttpRequest);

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

  Object.defineProperty(performance, 'timing', {configurable: true, get() {
    // Without a record of each step, all of them are when the load began.
    const start = Math.round(performance.timeOrigin);
    return Object.fromEntries(`navigationStart fetchStart domainLookupStart domainLookupEnd connectStart
      connectEnd requestStart responseStart responseEnd domLoading domInteractive domContentLoadedEventStart
      domContentLoadedEventEnd domComplete loadEventStart loadEventEnd`.split(/\s+/).map(name => [name, start]));
  }});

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
  return {foreignWindow};
})
