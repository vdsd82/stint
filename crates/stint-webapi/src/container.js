// `navigator.serviceWorker`. `ask` is the loader's side of it, which keeps
// the registrations; what becomes of them is told to `hear`.
(ask => {
  'use strict';
  const secret = Symbol();
  const only = key => { if (key !== secret) throw new TypeError('Illegal constructor'); };

  // `on...` attributes, which dispatching an event calls. A page that sets
  // one listens as much as with `addEventListener`.
  const handled = (made, ...types) => {
    for (const type of types) {
      const set = new WeakMap();
      Object.defineProperty(made.prototype, 'on' + type, {
        configurable: true, enumerable: true,
        get() { return set.get(this) ?? null; },
        set(fn) { ask('heed'); set.set(this, typeof fn === 'function' ? fn : null); },
      });
    }
  };
  // A page that listens waits for what it listens for.
  class Heard extends EventTarget {
    addEventListener(type, ...rest) {
      ask('heed');
      return super.addEventListener(type, ...rest);
    }
  }

  let stateOf, idOf, change;
  class ServiceWorker extends Heard {
    #id; #url; #state;
    static {
      idOf = worker => worker.#id;
      change = (worker, state) => {
        if (worker.#state === state) return;
        worker.#state = state;
        worker.dispatchEvent(new Event('statechange'));
      };
    }
    constructor(key, told) {
      only(key);
      super();
      this.#id = told.id;
      this.#url = told.url;
      this.#state = told.state;
    }
    get scriptURL() { return this.#url; }
    get state() { return this.#state; }
    postMessage(message, transfer = []) {
      if (transfer && !Array.isArray(transfer) && typeof transfer === 'object') transfer = transfer.transfer ?? [];
      if (this.#state === 'redundant') throw new DOMException('The service worker is redundant', 'InvalidStateError');
      ask('post', this.#id, message, transfer);
    }
  }
  handled(ServiceWorker, 'statechange', 'error');

  const workers = new Map();
  const workerOf = told => {
    if (!told) return null;
    let worker = workers.get(told.id);
    if (!worker) workers.set(told.id, worker = new ServiceWorker(secret, told));
    return worker;
  };

  // A promise the loader settles, by the number it is told of it under.
  const jobs = new Map();
  let count = 0;
  const job = start => new Promise((resolve, reject) => {
    const id = ++count;
    jobs.set(id, {resolve, reject});
    start(id);
  });

  class ServiceWorkerRegistration extends Heard {
    #now;
    static { stateOf = (registration, now) => { registration.#now = now; }; }
    constructor(key, now) { only(key); super(); this.#now = now; }
    get scope() { return this.#now.scope; }
    get installing() { return workerOf(this.#now.installing); }
    get waiting() { return workerOf(this.#now.waiting); }
    get active() { return workerOf(this.#now.active); }
    get updateViaCache() { return 'imports'; }
    async update() { return job(id => ask('update', id, this.#now.id)); }
    async unregister() {
      registrations.delete(this.#now.id);
      return ask('unregister', this.#now.id);
    }
  }
  handled(ServiceWorkerRegistration, 'updatefound');

  const registrations = new Map();
  const registrationOf = now => {
    // Its workers are there from the start, to be told how they get on even
    // before the page looks at them.
    for (const told of [now.installing, now.waiting, now.active]) workerOf(told);
    const known = registrations.get(now.id);
    if (known) {
      known.now = now;
      stateOf(known.shown, now);
      return known.shown;
    }
    const shown = new ServiceWorkerRegistration(secret, now);
    registrations.set(now.id, {now, shown});
    return shown;
  };
  // The registration a URL falls to: that of the longest scope.
  const matching = url => {
    let best = null;
    for (const {now, shown} of registrations.values())
      if (url.startsWith(now.scope) && !(best && best.now.scope.length > now.scope.length)) best = {now, shown};
    return best;
  };

  const here = document.URL.split('#')[0];
  let controller = null;
  let ready, whenReady;
  const checkReady = () => {
    if (!whenReady) return;
    const mine = matching(here);
    const state = workerOf(mine?.now.active)?.state;
    if (state === 'activating' || state === 'activated') { whenReady(mine.shown); whenReady = null; }
  };
  class ServiceWorkerContainer extends Heard {
    constructor(key) { only(key); super(); }
    get controller() { return controller; }
    get ready() {
      if (!ready) {
        ask('heed');
        ready = new Promise(resolve => { whenReady = resolve; });
        checkReady();
      }
      return ready;
    }
    async register(script, {scope, type = 'classic'} = {}) {
      if (type !== 'classic' && type !== 'module') throw new TypeError(`Unknown service worker type '${type}'`);
      const base = document.baseURI ?? document.URL;
      const url = new URL(script, base);
      const within = scope === undefined ? new URL('./', url) : new URL(scope, base);
      url.hash = within.hash = '';
      return job(id => ask('register', id, url.href, within.href, type === 'module'));
    }
    async getRegistration(url = '') {
      return matching(new URL(url, document.baseURI ?? document.URL).href)?.shown;
    }
    async getRegistrations() { return [...registrations.values()].map(({shown}) => shown); }
    startMessages() {}
  }
  handled(ServiceWorkerContainer, 'controllerchange', 'message', 'messageerror');
  for (const made of [ServiceWorker, ServiceWorkerRegistration, ServiceWorkerContainer]) {
    Object.defineProperty(made.prototype, Symbol.toStringTag, {value: made.name, configurable: true});
    Object.defineProperty(globalThis, made.name, {value: made, configurable: true, writable: true});
  }

  const container = new ServiceWorkerContainer(secret);
  const began = JSON.parse(ask('open'));
  for (const now of began.registrations) registrationOf(now);
  controller = workerOf(began.controller);

  const settle = (id, how, value) => {
    jobs.get(id)?.[how](value);
    jobs.delete(id);
  };
  const hear = (kind, about, data) => {
    about = JSON.parse(about);
    switch (kind) {
      case 'registration': {
        const shown = registrationOf(about);
        if (about.found) shown.dispatchEvent(new Event('updatefound'));
        checkReady();
        break;
      }
      case 'unregistered': registrations.delete(about.id); break;
      case 'worker': {
        const worker = workers.get(about.id);
        if (worker) change(worker, about.state);
        checkReady();
        break;
      }
      case 'registered': settle(about.job, 'resolve', registrationOf(about.registration)); break;
      case 'failed':
        settle(about.job, 'reject', about.name === 'TypeError'
          ? new TypeError(about.message) : new DOMException(about.message, about.name));
        break;
      case 'controller':
        controller = workerOf(about.worker);
        container.dispatchEvent(new Event('controllerchange'));
        break;
      case 'message': case 'messageerror':
        container.dispatchEvent(new MessageEvent(kind, {data, origin: about.origin, source: workerOf(about.worker)}));
        break;
    }
  };
  return {container, hear};
})
