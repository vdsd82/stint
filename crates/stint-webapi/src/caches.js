// `caches`: answers a script keeps by the request they were for. `ask` holds
// them, and does the matching; requests and responses cross as text.
(ask => (fetch, Request, Response) => {
  'use strict';
  const secret = Symbol();
  const only = key => { if (key !== secret) throw new TypeError('Illegal constructor'); };
  const requestOf = input => input instanceof Request ? input : new Request(input);
  const lines = headers => {
    let text = '';
    for (const [name, value] of headers) text += name + ':' + value + '\n';
    return text;
  };

  // What to look for, or null when nothing can be found: only answers to
  // GET requests are kept.
  const query = (input, {ignoreSearch, ignoreMethod, ignoreVary} = {}) => {
    const request = requestOf(input);
    if (request.method !== 'GET' && !ignoreMethod) return null;
    return [request.url, lines(request.headers), !!ignoreSearch, !!ignoreVary];
  };
  const responseOf = ([told, body]) => new Response(body, JSON.parse(told));

  const keepable = input => {
    const request = requestOf(input);
    if (!/^https?:/.test(request.url)) throw new TypeError(`Request scheme '${new URL(request.url).protocol.slice(0, -1)}' is unsupported`);
    if (request.method !== 'GET') throw new TypeError(`Request method '${request.method}' is unsupported`);
    return request;
  };
  const varies = response => response.headers.get('vary') ?? '';
  const answerable = response => {
    if (response.status === 206) throw new TypeError('Partial response (status code 206) is unsupported');
    if (varies(response).split(',').some(name => name.trim() === '*')) throw new TypeError('Vary header contains *');
    if (response.bodyUsed || response.body?.locked) throw new TypeError('Response body is already used');
  };
  // An entry as it is kept, once the whole body is there.
  const entry = async (request, response) => {
    const {url, mode, credentials, redirect} = request;
    const {status, statusText, redirected, type} = response;
    const told = [
      url, lines(request.headers), varies(response),
      JSON.stringify({url, mode, credentials, redirect, headers: [...request.headers]}),
      JSON.stringify({status, statusText, redirected, type, url: response.url, headers: [...response.headers]}),
    ];
    return [...told, response.body === null ? null : await response.bytes()];
  };

  class Cache {
    #id;
    constructor(key, id) { only(key); this.#id = id; }
    async match(request, options) {
      const wanted = query(request, options ?? {});
      const [found] = wanted ? ask('match', this.#id, wanted, true) : [];
      return found && responseOf(found);
    }
    async matchAll(request, options) {
      const wanted = request === undefined ? undefined : query(request, options ?? {});
      return wanted === null ? [] : ask('match', this.#id, wanted).map(responseOf);
    }
    async keys(request, options) {
      const wanted = request === undefined ? undefined : query(request, options ?? {});
      if (wanted === null) return [];
      return ask('keys', this.#id, wanted).map(told => {
        const {url, ...init} = JSON.parse(told);
        return new Request(url, init);
      });
    }
    async put(request, response) {
      const id = this.#id;
      request = keepable(request);
      if (!(response instanceof Response)) throw new TypeError('Expected a Response');
      answerable(response);
      ask('put', id, [await entry(request, response)]);
    }
    add(request) { return this.addAll([request]); }
    async addAll(requests) {
      const id = this.#id;
      const stop = new AbortController();
      const wanted = Array.from(requests, keepable);
      try {
        ask('put', id, await Promise.all(wanted.map(async request => {
          const response = await fetch(new Request(request, {signal: request.signal ?? stop.signal}));
          if (!response.ok) throw new TypeError('Request failed');
          answerable(response);
          return entry(request, response);
        })));
      } catch (error) {
        // All of them or none: the rest need not come.
        stop.abort();
        throw error;
      }
    }
    async delete(request, options) {
      const wanted = query(request, options ?? {});
      return wanted !== null && ask('remove', this.#id, wanted);
    }
  }

  class CacheStorage {
    #own;
    constructor(key) { only(key); this.#own = true; }
    async open(name) { this.#own; return new Cache(secret, ask('open', String(name))); }
    async has(name) { this.#own; return ask('has', String(name)); }
    async delete(name) { this.#own; return ask('drop', String(name)); }
    async keys() { this.#own; return ask('names'); }
    async match(request, options) {
      this.#own;
      options ??= {};
      const wanted = query(request, options);
      const name = options.cacheName === undefined ? null : String(options.cacheName);
      const found = wanted ? ask('search', name, wanted) : undefined;
      return found && responseOf(found);
    }
  }
  for (const made of [Cache, CacheStorage])
    Object.defineProperty(made.prototype, Symbol.toStringTag, {value: made.name, configurable: true});
  return {Cache, CacheStorage, caches: new CacheStorage(secret)};
})
