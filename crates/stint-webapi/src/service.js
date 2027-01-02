// The global scope of a service worker, over the one all workers have.
// `ask` is the loader's side of it; what comes back is what the loader
// dispatches events with.
(ask => {
  'use strict';
  const define = (name, value) => Object.defineProperty(self, name, {value, configurable: true, writable: true});
  // What only a dedicated worker has.
  for (const name of ['postMessage', 'close', 'name', 'DedicatedWorkerGlobalScope', 'XMLHttpRequest', 'XMLHttpRequestEventTarget', 'XMLHttpRequestUpload'])
    if (!Reflect.deleteProperty(self, name) || name in self) define(name, undefined);

  const secret = Symbol();
  const only = key => { if (key !== secret) throw new TypeError('Illegal constructor'); };

  // Whether an event still takes promises, and what it waits for.
  const waits = new WeakMap();
  const wait = (event, promise) => {
    const state = waits.get(event);
    if (!state?.left) throw new DOMException('The event handler is already finished.', 'InvalidStateError');
    state.left++;
    Promise.resolve(promise).then(() => done(state), error => {
      state.failure ??= String(error?.stack || error);
      done(state);
    });
  };
  const done = state => {
    if (--state.left === 0) ask('settled', state.id, state.failure);
  };

  class ExtendableEvent extends Event {
    waitUntil(promise) { wait(this, promise); }
  }
  class InstallEvent extends ExtendableEvent {}
  class ExtendableMessageEvent extends ExtendableEvent {
    constructor(type, init = {}) {
      super(type, init);
      const {data = null, origin = '', lastEventId = '', source = null, ports = []} = init;
      for (const [name, value] of Object.entries({data, origin, lastEventId, source, ports}))
        Object.defineProperty(this, name, {value, enumerable: true});
    }
  }
  const answers = new WeakMap();
  class FetchEvent extends ExtendableEvent {
    constructor(type, init) {
      super(type, init);
      if (!(init?.request instanceof Request)) throw new TypeError('A FetchEvent needs a request');
      const {request, clientId = '', resultingClientId = '', replacesClientId = ''} = init;
      for (const [name, value] of Object.entries({request, clientId, resultingClientId, replacesClientId}))
        Object.defineProperty(this, name, {value, enumerable: true});
      Object.defineProperty(this, 'preloadResponse', {value: Promise.resolve(undefined), enumerable: true});
    }
    respondWith(response) {
      const answer = answers.get(this);
      if (!answer?.open) throw new DOMException('The event handler is already finished.', 'InvalidStateError');
      if (answer.given) throw new DOMException('The event has already been responded to.', 'InvalidStateError');
      this.stopImmediatePropagation();
      answer.given = Promise.resolve(response);
      wait(this, answer.given);
    }
  }

  class Client {
    #told;
    constructor(key, told) { only(key); this.#told = told; }
    get id() { return this.#told.id; }
    get url() { return this.#told.url; }
    get type() { return 'window'; }
    get frameType() { return this.#told.frame ? 'nested' : 'top-level'; }
    postMessage(message, transfer = []) {
      if (transfer && !Array.isArray(transfer) && typeof transfer === 'object') transfer = transfer.transfer ?? [];
      ask('post', this.id, message, transfer);
    }
  }
  class WindowClient extends Client {
    get focused() { return true; }
    get visibilityState() { return 'visible'; }
    async focus() { return this; }
    async navigate() { throw new TypeError('Service workers cannot navigate pages here'); }
  }
  class Clients {
    constructor(key) { only(key); }
    async get(id) {
      const told = JSON.parse(ask('clients')).find(told => told.id === String(id));
      return told && new WindowClient(secret, told);
    }
    async matchAll({includeUncontrolled = false, type = 'window'} = {}) {
      if (type !== 'window' && type !== 'all') return [];
      return JSON.parse(ask('clients')).filter(told => told.controlled || includeUncontrolled)
        .map(told => new WindowClient(secret, told));
    }
    async claim() {
      if (!ask('claim')) throw new DOMException('Only the active worker can claim clients.', 'InvalidStateError');
    }
    async openWindow() { throw new DOMException('Not allowed to open a window.', 'InvalidAccessError'); }
  }

  // This worker and its registration, as they are when looked at.
  class ServiceWorker extends EventTarget {
    #id; #url;
    constructor(key, {id, url}) { only(key); super(); this.#id = id; this.#url = url; }
    get scriptURL() { return this.#url; }
    get state() { return find(worker => worker.id === this.#id)?.state ?? 'redundant'; }
  }
  const now = () => JSON.parse(ask('state'));
  const find = wanted => {
    const {worker, registration: r} = now();
    return [worker, r?.installing, r?.waiting, r?.active].find(worker => worker && wanted(worker));
  };
  const workers = new Map();
  const workerOf = told => {
    if (!told) return null;
    if (!workers.has(told.id)) workers.set(told.id, new ServiceWorker(secret, told));
    return workers.get(told.id);
  };
  class ServiceWorkerRegistration extends EventTarget {
    #scope = now().registration?.scope ?? '';
    constructor(key) { only(key); super(); }
    get scope() { return this.#scope; }
    get installing() { return workerOf(now().registration?.installing); }
    get waiting() { return workerOf(now().registration?.waiting); }
    get active() { return workerOf(now().registration?.active); }
    async unregister() { return ask('unregister'); }
    async update() { return this; }
    async showNotification() { throw new TypeError('No notification permission has been granted for this origin.'); }
    async getNotifications() { return []; }
  }

  class ServiceWorkerGlobalScope {
    constructor() { throw new TypeError('Illegal constructor'); }
    static [Symbol.hasInstance](it) { return it === self; }
  }
  for (const made of [ExtendableEvent, InstallEvent, ExtendableMessageEvent, FetchEvent, Client, WindowClient,
    Clients, ServiceWorker, ServiceWorkerRegistration, ServiceWorkerGlobalScope]) define(made.name, made);
  for (const made of [Client, WindowClient, Clients, ServiceWorker, ServiceWorkerRegistration])
    Object.defineProperty(made.prototype, Symbol.toStringTag, {value: made.name, configurable: true});
  define('clients', new Clients(secret));
  define('skipWaiting', async () => { ask('skipWaiting'); });
  let registration;
  const read = (name, get) => Object.defineProperty(self, name, {get, configurable: true, enumerable: true});
  read('registration', () => registration ??= new ServiceWorkerRegistration(secret));
  read('serviceWorker', () => workerOf(now().worker));
  for (const type of ['install', 'activate', 'fetch', 'message', 'messageerror']) {
    let set = null;
    Object.defineProperty(self, 'on' + type, {
      configurable: true, enumerable: true,
      get: () => set,
      set(fn) {
        if (set === null) self.addEventListener(type, event => { if (typeof set === 'function') set.call(self, event); });
        set = typeof fn === 'function' ? fn : undefined;
      },
    });
  }

  // Hand the page what `respondWith` was given.
  const reply = async (id, request, given) => {
    const fail = why => ask('fail', id,
      `The FetchEvent for "${request.url}" resulted in a network error response: ${why}`);
    let response;
    try { response = await given; } catch { return fail('the promise was rejected.'); }
    if (!(response instanceof Response)) return fail('an object that was not a Response was passed to respondWith().');
    const {type} = response;
    if (type === 'error') return fail('the promise was resolved with an error response object.');
    if (type === 'opaque' && request.mode !== 'no-cors')
      return fail('an "opaque" response was used for a request whose type is not no-cors');
    if (type === 'cors' && request.mode === 'same-origin')
      return fail('a response from another origin was used for a request that must stay on its own.');
    if (type === 'opaqueredirect' && request.redirect !== 'manual')
      return fail('an "opaqueredirect" type response was used for a request whose redirect mode is not "manual".');
    if (response.redirected && request.redirect !== 'follow')
      return fail('a redirected response was used for a request whose redirect mode is not "follow".');
    if (response.bodyUsed || response.body?.locked)
      return fail('a Response whose "bodyUsed" is "true" cannot be used to respond to a request.');
    const opaque = type.startsWith('opaque');
    let lines = '';
    for (const [name, value] of response.headers) if (!/^set-cookie2?$/.test(name)) lines += name + ':' + value + '\n';
    if (!ask('head', id, opaque ? 200 : response.status, lines, response.url, response.redirected, opaque, type === 'cors')) return;
    try {
      const reader = opaque ? null : response.body?.getReader();
      while (reader) {
        const {value, done} = await reader.read();
        if (done) break;
        if (!ask('chunk', id, value)) return void reader.cancel();
      }
      ask('end', id);
    } catch { fail('its body could not be read.'); }
  };

  const window = told => told ? new WindowClient(secret, told) : null;
  return (kind, about, data, id) => {
    about = JSON.parse(about);
    // The dispatch itself is the first thing the event waits for.
    const state = {id, left: 1, failure: undefined};
    let event, answer;
    switch (kind) {
      case 'install': event = new InstallEvent(kind); break;
      case 'activate': event = new ExtendableEvent(kind); break;
      case 'fetch': {
        const request = new Request(about.url, {...about.init, body: data ?? null});
        event = new FetchEvent(kind, {request, clientId: about.client, cancelable: true});
        answers.set(event, answer = {open: true, given: null});
        break;
      }
      default:
        event = new ExtendableMessageEvent(kind, {data, origin: about.origin, source: window(about.client)});
    }
    waits.set(event, state);
    try { self.dispatchEvent(event); } finally {
      if (answer) {
        answer.open = false;
        if (answer.given) reply(id, event.request, answer.given);
        else if (event.defaultPrevented) ask('fail', id, `The FetchEvent for "${event.request.url}" was cancelled`);
        else ask('pass', id);
      }
      done(state);
    }
  };
})
