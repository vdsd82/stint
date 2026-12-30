// What fewer pages use: popovers, element internals, cookies as a store,
// server-sent events, URL patterns, locks, permissions and the like. One
// script, run when a page first asks for any of it.
(kit => {
  'use strict';
  const {define, shared, fetch, of} = kit;
  const inAWindow = typeof document !== 'undefined';
  const here = () => inAWindow ? document.baseURI ?? document.URL : location.href;
  const key = {};
  const illegal = token => { if (token !== key) throw new TypeError('Illegal constructor'); };
  const refused = (name, text) => Promise.reject(new DOMException(text, name));
  // An `on*` attribute: a target a script makes calls what is under it.
  const hears = (target, ...names) => { for (const name of names) target['on' + name] = null; };
  const all = {};

  // ---- Server-sent events ----
  class EventSource extends EventTarget {
    #state = 0;
    #stop;
    #last = '';
    #wait = 3000;
    #timer;
    constructor(url, {withCredentials = false} = {}) {
      super();
      let full;
      try { full = new URL(url, here()).href; } catch { throw new DOMException(`Cannot open an EventSource to '${url}'. The URL is invalid.`, 'SyntaxError'); }
      Object.defineProperties(this, {url: {value: full, enumerable: true}, withCredentials: {value: !!withCredentials, enumerable: true}});
      hears(this, 'open', 'message', 'error');
      this.#connect();
    }
    get readyState() { return this.#state; }
    close() { this.#state = 2; clearTimeout(this.#timer); this.#stop?.abort(); }
    async #connect() {
      this.#stop = new AbortController();
      const headers = {accept: 'text/event-stream', 'cache-control': 'no-cache'};
      if (this.#last) headers['last-event-id'] = this.#last;
      let answer;
      try { answer = await fetch(this.url, {headers, credentials: this.withCredentials ? 'include' : 'same-origin', signal: this.#stop.signal}); }
      catch { this.#again(); return; }
      if (this.#state === 2) return;
      // What is not a stream of events is not asked for again.
      if (answer.status !== 200 || !/^text\/event-stream\s*(;|$)/i.test(answer.headers.get('content-type') ?? '')) {
        this.close();
        this.dispatchEvent(new Event('error'));
        return;
      }
      this.#state = 1;
      this.dispatchEvent(new Event('open'));
      const reader = answer.body.getReader(), decoder = new TextDecoder(), origin = new URL(answer.url || this.url).origin;
      let rest = '', kind = '', data = [], id = this.#last;
      const line = text => {
        if (!text) {
          this.#last = id;
          if (data.length) this.dispatchEvent(new MessageEvent(kind || 'message', {data: data.join('\n'), origin, lastEventId: id}));
          kind = '';
          data = [];
          return;
        }
        const [, field, value = ''] = /^([^:]*)(?:: ?(.*))?$/s.exec(text);
        if (field === 'data') data.push(value);
        else if (field === 'event') kind = value;
        else if (field === 'id' && !value.includes('\0')) id = value;
        else if (field === 'retry' && /^\d+$/.test(value)) this.#wait = Number(value);
      };
      try {
        for (;;) {
          const {value, done} = await reader.read();
          if (done || this.#state === 2) break;
          rest += decoder.decode(value, {stream: true});
          for (let end; this.#state !== 2 && (end = /\r\n|\n|\r(?!$)/.exec(rest));) {
            const text = rest.slice(0, end.index);
            rest = rest.slice(end.index + end[0].length);
            line(text);
          }
        }
      } catch {}
      this.#again();
    }
    #again() {
      if (this.#state === 2) return;
      this.#state = 0;
      this.dispatchEvent(new Event('error'));
      if (this.#state !== 2) this.#timer = setTimeout(() => this.#connect(), this.#wait);
    }
  }
  ['CONNECTING', 'OPEN', 'CLOSED'].forEach((name, value) => { for (const on of [EventSource, EventSource.prototype]) Object.defineProperty(on, name, {value, enumerable: true}); });
  all.EventSource = EventSource;

  // ---- URL patterns ----
  const PARTS = ['protocol', 'username', 'password', 'hostname', 'port', 'pathname', 'search', 'hash'];
  const escaped = text => text.replace(/[.+*?^${}()[\]|/\\]/g, '\\$&');
  // One part of a pattern as an expression, with the names of its groups.
  function partOf(pattern, part, ignoreCase) {
    const names = [], edge = part === 'pathname' ? '/' : part === 'hostname' ? '.' : '';
    const segment = edge ? `[^${escaped(edge)}]+?` : '.+?';
    let source = '', unnamed = 0, at = 0;
    const group = (name, inside, before, after, modifier) => {
      if (names.includes(name)) throw new TypeError(`Duplicate name '${name}' in the pattern`);
      names.push(name);
      if (!before && !after) return modifier === '?' ? `(${inside})?` : modifier === '*' ? `((?:${inside})*)` : modifier === '+' ? `((?:${inside})+)` : `(${inside})`;
      if (modifier === '+' || modifier === '*') return `(?:${before}((?:${inside})(?:${after}${before}(?:${inside}))*)${after})${modifier === '*' ? '?' : ''}`;
      return `(?:${before}(${inside})${after})${modifier}`;
    };
    const token = /\\(.)|:([\p{ID_Start}_$][\p{ID_Continue}$]*)(?:\(((?:[^()\\]|\\.|\((?:[^()\\]|\\.)*\))*)\))?([?+*])?|\(((?:[^()\\]|\\.|\((?:[^()\\]|\\.)*\))*)\)([?+*])?|(\*)([?+*])?|\{([^{}]*)\}([?+*])?|(.)/suy;
    while (at < pattern.length) {
      token.lastIndex = at;
      const found = token.exec(pattern);
      at = token.lastIndex;
      const [, plain, name, own, m1 = '', regex, m2 = '', star, m3 = '', braces, m4 = '', letter] = found;
      // An edge right before a group belongs to it.
      const lead = m => { if (m && edge && source.endsWith(escaped(edge))) { source = source.slice(0, -escaped(edge).length); return escaped(edge); } return ''; };
      const pathLead = m => part === 'pathname' ? lead(m) : '';
      if (plain !== undefined) source += escaped(plain);
      else if (name !== undefined) { const before = pathLead(m1); source += group(name, own ?? segment, before, '', m1); }
      else if (regex !== undefined) { const before = pathLead(m2); source += group(String(unnamed++), regex, before, '', m2); }
      else if (star !== undefined) { const before = pathLead(m3); source += group(String(unnamed++), '.*', before, '', m3); }
      else if (braces !== undefined) {
        const inner = /^(.*?)(?::([\p{ID_Start}_$][\p{ID_Continue}$]*)(?:\(([^()]*)\))?|\(([^()]*)\)|(\*))(.*)$/su.exec(braces);
        if (inner) source += group(inner[2] ?? String(unnamed++), inner[3] ?? inner[4] ?? (inner[5] ? '.*' : segment), escaped(inner[1]), escaped(inner[6]), m4);
        else source += `(?:${escaped(braces.replace(/\\(.)/g, '$1'))})${m4}`;
      } else {
        if (letter === '(' || letter === ')' || letter === '{' || letter === '}') throw new TypeError(`Invalid ${part} pattern '${pattern}'`);
        source += escaped(letter);
      }
    }
    try { return {pattern, names, exp: new RegExp(`^(?:${source})$`, ignoreCase ? 'vi' : 'v')}; }
    catch { throw new TypeError(`Invalid ${part} pattern '${pattern}'`); }
  }
  // Where the parts of a whole pattern begin, outside its groups.
  function taken(text) {
    const out = {};
    const find = (from, wanted) => {
      for (let i = from, deep = 0; i < text.length; i++) {
        if (text[i] === '\\') i++;
        else if (text[i] === '(' || text[i] === '{') deep++;
        else if (text[i] === ')' || text[i] === '}') deep--;
        else if (!deep && wanted(i)) return i;
      }
      return -1;
    };
    const end = find(0, i => text.startsWith('://', i));
    const hash = find(Math.max(end, 0), i => text[i] === '#');
    const until = hash < 0 ? text.length : hash;
    if (hash >= 0) out.hash = text.slice(hash + 1);
    // A `?` after a group says how often it comes, and is no query.
    const query = find(Math.max(end, 0), i => i < until && text[i] === '?' && !/([)}*]|:[\p{ID_Start}_$][\p{ID_Continue}$]*)$/u.test(text.slice(0, i)));
    const stop = query < 0 ? until : query;
    if (query >= 0) out.search = text.slice(query + 1, until);
    if (end >= 0) {
      out.protocol = text.slice(0, end);
      const at = end + 3;
      const slash = find(at, i => text[i] === '/');
      let host = text.slice(at, slash < 0 || slash > stop ? stop : slash);
      const user = host.lastIndexOf('@');
      if (user >= 0) { [out.username, out.password = '*'] = host.slice(0, user).split(':'); host = host.slice(user + 1); }
      const port = /:(\d+|\*|\([^)]*\))?$/.exec(host);
      out.port = port ? port[1] ?? '' : '';
      out.hostname = port ? host.slice(0, port.index) : host;
      out.pathname = slash < 0 || slash > stop ? stop < text.length ? '/' : '*' : text.slice(slash, stop);
      if (hash >= 0) out.search ??= '';
    } else if (stop > 0) out.pathname = text.slice(0, stop);
    return out;
  }
  class URLPattern {
    #parts = {};
    constructor(input = {}, base, options) {
      if (base && typeof base === 'object') { options = base; base = undefined; }
      const from = {};
      let given = input;
      if (typeof input === 'string') {
        given = taken(input);
        if (given.protocol === undefined && base === undefined) throw new TypeError('A relative pattern must have a base URL');
      } else base = input.baseURL;
      if (base !== undefined) {
        const url = new URL(base);
        from.protocol = url.protocol.slice(0, -1); from.hostname = url.hostname; from.port = url.port;
        const first = PARTS.find(part => given[part] !== undefined && part !== 'username' && part !== 'password');
        const after = part => first !== undefined && PARTS.indexOf(part) > PARTS.indexOf(first);
        for (const part of ['protocol', 'hostname', 'port']) if (after(part)) delete from[part];
        if (!after('pathname')) from.pathname = url.pathname;
        if (!after('search') && given.pathname === undefined) from.search = url.search.slice(1);
        if (given.pathname !== undefined && !/^[/*{(\\]/.test(given.pathname)) from.lead = url.pathname.replace(/[^/]*$/, '');
      }
      for (const part of PARTS) {
        let pattern = given[part] ?? from[part] ?? '*';
        pattern = String(pattern);
        if (part === 'protocol') pattern = pattern.replace(/:$/, '');
        if (part === 'pathname' && given.pathname !== undefined && from.lead) pattern = from.lead + pattern;
        if (part === 'search' && given.search !== undefined) pattern = pattern.replace(/^\?/, '');
        if (part === 'hash' && given.hash !== undefined) pattern = pattern.replace(/^#/, '');
        this.#parts[part] = partOf(pattern, part, !!options?.ignoreCase);
      }
      const {protocol, port} = this.#parts;
      if ({http: '80', https: '443', ws: '80', wss: '443'}[protocol.pattern] === port.pattern) this.#parts.port = partOf('', 'port', false);
    }
    #values(input, base) {
      if (input !== null && typeof input === 'object' && !(input instanceof URL)) {
        const out = Object.fromEntries(PARTS.map(part => [part, String(input[part] ?? '')]));
        if (input.baseURL !== undefined) {
          const url = new URL(input.baseURL);
          for (const part of PARTS) if (input[part] === undefined) out[part] = url[part]; else break;
        }
        return Object.assign(out, {protocol: out.protocol.replace(/:$/, ''), search: out.search.replace(/^\?/, ''), hash: out.hash.replace(/^#/, '')});
      }
      const url = URL.parse(String(input), base);
      return url && {protocol: url.protocol.slice(0, -1), username: url.username, password: url.password, hostname: url.hostname, port: url.port,
        pathname: url.pathname, search: url.search.slice(1), hash: url.hash.slice(1)};
    }
    test(input = {}, base) { return this.exec(input, base) !== null; }
    exec(input = {}, base) {
      const values = this.#values(input, base);
      if (!values) return null;
      const out = {inputs: base === undefined ? [input] : [input, base]};
      for (const part of PARTS) {
        const found = this.#parts[part].exp.exec(values[part]);
        if (!found) return null;
        out[part] = {input: values[part], groups: Object.fromEntries(this.#parts[part].names.map((name, i) => [name, found[i + 1]]))};
      }
      return out;
    }
    get hasRegExpGroups() { return PARTS.some(part => /(^|[^\\])\(/.test(this.#parts[part].pattern)); }
    static { for (const part of PARTS) Object.defineProperty(this.prototype, part, {configurable: true, enumerable: true, get() { return this.#parts[part]?.pattern; }}); }
  }
  all.URLPattern = URLPattern;

  const labelled = made => {
    for (const [name, value] of Object.entries(made)) if (typeof value === 'function' && value.prototype && /^[A-Z]/.test(name))
      Object.defineProperty(value.prototype, Symbol.toStringTag, {value: name, configurable: true});
    return made;
  };

  // ---- Locks ----
  class Lock {
    constructor(token, name, mode) { illegal(token); Object.defineProperties(this, {name: {value: name, enumerable: true}, mode: {value: mode, enumerable: true}}); }
  }
  class LockManager {
    #held = [];
    #pending = [];
    constructor(token) { illegal(token); }
    request(name, options, callback) {
      if (typeof options === 'function') { callback = options; options = {}; }
      if (typeof callback !== 'function') return Promise.reject(new TypeError('Expected a callback'));
      name = String(name);
      const {mode = 'exclusive', ifAvailable = false, steal = false, signal} = options ?? {};
      if (name.startsWith('-')) return refused('NotSupportedError', "Names starting with '-' are reserved");
      if (mode !== 'exclusive' && mode !== 'shared') return Promise.reject(new TypeError(`Unknown mode '${mode}'`));
      if (steal && (ifAvailable || mode !== 'exclusive') || signal && (steal || ifAvailable)) return refused('NotSupportedError', 'These options cannot be used together');
      if (signal?.aborted) return Promise.reject(signal.reason);
      return new Promise((done, fail) => {
        const asked = {name, mode, callback, done, fail};
        if (steal) {
          for (const held of this.#held.filter(held => held.name === name)) { this.#held.splice(this.#held.indexOf(held), 1); held.fail(new DOMException('The lock was stolen', 'AbortError')); }
          this.#grant(asked);
        } else if (ifAvailable && !this.#free(asked, this.#pending)) Promise.resolve().then(() => callback(null)).then(done, fail);
        else {
          this.#pending.push(asked);
          signal?.addEventListener('abort', () => { const at = this.#pending.indexOf(asked); if (at >= 0) { this.#pending.splice(at, 1); fail(signal.reason); this.#next(); } }, {once: true});
          this.#next();
        }
      });
    }
    #free({name, mode}, before) {
      const against = other => other.name === name && (mode === 'exclusive' || other.mode === 'exclusive');
      return !this.#held.some(against) && !before.some(against);
    }
    #next() {
      for (let i = 0; i < this.#pending.length;) {
        if (this.#free(this.#pending[i], this.#pending.slice(0, i))) this.#grant(this.#pending.splice(i, 1)[0]); else i++;
      }
    }
    #grant(asked) {
      this.#held.push(asked);
      Promise.resolve().then(() => asked.callback(new Lock(key, asked.name, asked.mode))).then(asked.done, asked.fail).finally(() => {
        const at = this.#held.indexOf(asked);
        if (at >= 0) this.#held.splice(at, 1);
        this.#next();
      });
    }
    async query() {
      const told = ({name, mode}) => ({name, mode, clientId: ''});
      return {held: this.#held.map(told), pending: this.#pending.map(told)};
    }
  }
  Object.assign(all, {Lock, LockManager});

  // ---- Permissions, storage, the clipboard and places ----
  const ASKED = 'accelerometer ambient-light-sensor background-fetch background-sync camera clipboard-read clipboard-write display-capture geolocation gyroscope idle-detection local-fonts magnetometer microphone midi nfc notifications payment-handler periodic-background-sync persistent-storage push screen-wake-lock speaker-selection storage-access top-level-storage-access window-management'.split(' ');
  class PermissionStatus extends EventTarget {
    constructor(token, name) {
      super();
      illegal(token);
      // There is nobody to ask, so nothing is allowed yet, or ever is.
      Object.defineProperties(this, {name: {value: name, enumerable: true}, state: {value: 'prompt', enumerable: true}});
      hears(this, 'change');
    }
  }
  class Permissions {
    constructor(token) { illegal(token); }
    async query(wanted) {
      if (!ASKED.includes(wanted?.name)) throw new TypeError(`Failed to execute 'query' on 'Permissions': The provided value '${wanted?.name}' is not a valid enum value of type PermissionName.`);
      return new PermissionStatus(key, wanted.name);
    }
  }
  class StorageManager {
    constructor(token) { illegal(token); }
    async estimate() { return {quota: 10737418240, usage: 0, usageDetails: {}}; }
    async persisted() { return false; }
    async persist() { return false; }
    getDirectory() { return refused('SecurityError', 'There are no private files here'); }
  }
  class ClipboardItem {
    #of;
    constructor(items, {presentationStyle = 'unspecified'} = {}) {
      if (!Object.keys(items ?? {}).length) throw new TypeError('A ClipboardItem must hold something');
      this.#of = {...items};
      this.presentationStyle = presentationStyle;
    }
    get types() { return Object.keys(this.#of); }
    async getType(type) {
      if (!Object.hasOwn(this.#of, type)) throw new DOMException(`The type '${type}' was not found`, 'NotFoundError');
      const value = await this.#of[type];
      return value instanceof Blob ? value : new Blob([value], {type});
    }
    static supports(type) { return /^(text\/plain|text\/html|image\/png)$/.test(type); }
  }
  // What a page puts there it can read back; no other program sees it.
  class Clipboard extends EventTarget {
    #items = [];
    constructor(token) { super(); illegal(token); }
    async write(items) { this.#items = [...items]; }
    async read() { return [...this.#items]; }
    async writeText(text) { this.#items = [new ClipboardItem({'text/plain': String(text)})]; }
    async readText() { const item = this.#items.find(item => item.types.includes('text/plain')); return item ? (await item.getType('text/plain')).text() : ''; }
  }
  class GeolocationPositionError {
    constructor(token) { illegal(token); Object.defineProperties(this, {code: {value: 1, enumerable: true}, message: {value: 'User denied Geolocation', enumerable: true}}); }
  }
  ['PERMISSION_DENIED', 'POSITION_UNAVAILABLE', 'TIMEOUT'].forEach((name, i) => { for (const on of [GeolocationPositionError, GeolocationPositionError.prototype]) Object.defineProperty(on, name, {value: i + 1, enumerable: true}); });
  let watching = 0;
  class Geolocation {
    constructor(token) { illegal(token); }
    getCurrentPosition(done, failed) {
      if (typeof done !== 'function') throw new TypeError('Expected a callback');
      if (typeof failed === 'function') setTimeout(() => failed(new GeolocationPositionError(key)));
    }
    watchPosition(done, failed) { this.getCurrentPosition(done, failed); return ++watching; }
    clearWatch() {}
  }
  class GeolocationPosition { constructor(token) { illegal(token); } }
  class GeolocationCoordinates { constructor(token) { illegal(token); } }
  Object.assign(all, {Permissions, PermissionStatus, StorageManager, Clipboard, ClipboardItem, Geolocation, GeolocationPosition, GeolocationCoordinates, GeolocationPositionError});
  const single = {permissions: Permissions, storage: StorageManager, locks: LockManager, clipboard: Clipboard, geolocation: Geolocation};
  for (const [name, Class] of Object.entries(single)) kit.lazy(all, name, () => new Class(key));
  if (!inAWindow) return labelled(all);

  // ---- Cookies ----
  class CookieChangeEvent extends Event {
    constructor(type, {changed = [], deleted = [], ...init} = {}) { super(type, init); Object.defineProperties(this, {changed: {value: changed, enumerable: true}, deleted: {value: deleted, enumerable: true}}); }
  }
  class CookieStore extends EventTarget {
    constructor(token) { super(); illegal(token); hears(this, 'change'); }
    #all() {
      return document.cookie.split('; ').filter(Boolean).map(pair => { const at = pair.indexOf('='); return at < 0 ? {name: '', value: pair} : {name: pair.slice(0, at), value: pair.slice(at + 1)}; });
    }
    async get(asked) { return (await this.getAll(asked))[0] ?? null; }
    async getAll(asked) {
      const name = typeof asked === 'object' && asked ? asked.name : asked;
      return this.#all().filter(cookie => name === undefined || cookie.name === String(name));
    }
    async set(name, value) {
      const cookie = {path: '/', sameSite: 'strict', expires: null, domain: null, ...typeof name === 'object' ? name : {name, value}};
      if (/[;=\x00-\x1f]/.test(cookie.name) || /[;\x00-\x1f]/.test(cookie.value)) throw new TypeError('The cookie has characters it may not');
      document.cookie = `${cookie.name}=${cookie.value}; path=${cookie.path}; samesite=${cookie.sameSite}${cookie.expires === null ? '' : '; expires=' + new Date(cookie.expires).toUTCString()}${cookie.domain ? '; domain=' + cookie.domain : ''}${location.protocol === 'https:' ? '; secure' : ''}`;
      const now = this.#all().find(one => one.name === String(cookie.name));
      this.#tell(now ? {changed: [now]} : {deleted: [{name: String(cookie.name)}]});
    }
    async delete(asked) {
      const {name, path = '/', domain} = typeof asked === 'object' ? asked : {name: asked};
      const had = this.#all().some(cookie => cookie.name === String(name));
      document.cookie = `${name}=; path=${path}; max-age=0${domain ? '; domain=' + domain : ''}`;
      if (had) this.#tell({deleted: [{name: String(name)}]});
    }
    #tell(what) { setTimeout(() => this.dispatchEvent(new CookieChangeEvent('change', what))); }
  }
  Object.assign(all, {CookieStore, CookieChangeEvent});
  if (shared.secure) kit.lazy(all, 'cookieStore', () => new CookieStore(key));

  // ---- The screen ----
  class ScreenOrientation extends EventTarget {
    constructor(token) { super(); illegal(token); hears(this, 'change'); }
    get type() { return screen.height > screen.width ? 'portrait-primary' : 'landscape-primary'; }
    get angle() { return 0; }
    lock() { return refused('NotSupportedError', 'screen.orientation.lock() is not available on this device.'); }
    unlock() {}
  }
  class VisualViewport extends EventTarget {
    constructor(token) { super(); illegal(token); hears(this, 'resize', 'scroll', 'scrollend'); }
    get offsetLeft() { return 0; }
    get offsetTop() { return 0; }
    get pageLeft() { return scrollX; }
    get pageTop() { return scrollY; }
    get width() { return innerWidth; }
    get height() { return innerHeight; }
    get scale() { return 1; }
  }
  Object.assign(all, {ScreenOrientation, VisualViewport});
  kit.lazy(all, 'orientation', () => new ScreenOrientation(key));
  kit.lazy(all, 'visualViewport', () => new VisualViewport(key));

  // ---- Media and touch ----
  class TimeRanges {
    constructor(token) { illegal(token); }
    get length() { return 0; }
    start(index) { throw new DOMException(`The index provided (${index}) is greater than or equal to the maximum bound (0).`, 'IndexSizeError'); }
    end(index) { return this.start(index); }
  }
  all.ranges = () => new TimeRanges(key);
  class MediaError { constructor(token) { illegal(token); } }
  ['MEDIA_ERR_ABORTED', 'MEDIA_ERR_NETWORK', 'MEDIA_ERR_DECODE', 'MEDIA_ERR_SRC_NOT_SUPPORTED'].forEach((name, i) => { for (const on of [MediaError, MediaError.prototype]) Object.defineProperty(on, name, {value: i + 1, enumerable: true}); });
  class Touch {
    constructor(init) {
      if (init?.identifier === undefined || !(init.target instanceof EventTarget)) throw new TypeError("Failed to construct 'Touch': the identifier and target are required.");
      const from = {screenX: 0, screenY: 0, clientX: 0, clientY: 0, pageX: 0, pageY: 0, radiusX: 0, radiusY: 0, rotationAngle: 0, force: 0, ...init};
      for (const [name, value] of Object.entries(from)) Object.defineProperty(this, name, {value, enumerable: true});
    }
  }
  class TouchList {
    constructor(token) { illegal(token); }
    static [Symbol.hasInstance](list) { return Array.isArray(list) && list.every(touch => touch instanceof Touch); }
  }
  Object.assign(all, {TimeRanges, MediaError, Touch, TouchList});

  // ---- Element internals ----
  class CustomStateSet extends Set { constructor(token) { illegal(token); super(); } }
  const associated = shared.associated, inside = new WeakSet();
  const ARIA = 'Atomic AutoComplete Busy Checked ColCount ColIndex ColSpan Current Description Disabled Expanded HasPopup Hidden Invalid KeyShortcuts Label Level Live Modal MultiLine MultiSelectable Orientation Placeholder PosInSet Pressed ReadOnly Required RoleDescription RowCount RowIndex RowSpan Selected SetSize Sort ValueMax ValueMin ValueNow ValueText';
  const FLAWS = ['valueMissing', 'typeMismatch', 'patternMismatch', 'tooLong', 'tooShort', 'rangeUnderflow', 'rangeOverflow', 'stepMismatch', 'badInput', 'customError'];
  class ElementInternals {
    #el;
    #form;
    #flaws = {};
    #message = '';
    #states;
    constructor(token, el, form) {
      illegal(token);
      this.#el = el;
      this.#form = form;
      this.role = null;
      for (const name of ARIA.split(' ')) this['aria' + name] = null;
    }
    #field() { if (!this.#form) throw new DOMException('The target element is not a form-associated custom element.', 'NotSupportedError'); return this.#el; }
    get shadowRoot() { return shared.roots.get(this.#el) ?? null; }
    get states() { return this.#states ??= new CustomStateSet(key); }
    get form() {
      const el = this.#field(), id = el.getAttribute('form'), form = id === null ? el.parentElement?.closest('form') : document.getElementById(id);
      return form?.localName === 'form' ? form : null;
    }
    get labels() { const el = this.#field(); return [...el.getRootNode().querySelectorAll('label')].filter(label => label.htmlFor ? label.htmlFor === el.id : label.contains(el)); }
    setFormValue(value) { associated.get(this.#field()).value = value; }
    setValidity(flaws = {}, message = '') {
      this.#field();
      this.#flaws = Object.fromEntries(FLAWS.map(name => [name, !!flaws[name]]));
      const wrong = Object.values(this.#flaws).includes(true);
      if (wrong && !message) throw new TypeError('The second argument should not be empty if one or more flags in the first argument are true.');
      this.#message = wrong ? String(message) : '';
    }
    get validity() {
      this.#field();
      const state = Object.fromEntries(FLAWS.map(name => [name, !!this.#flaws[name]]));
      state.valid = !Object.values(state).includes(true);
      return Object.setPrototypeOf(state, ValidityState.prototype);
    }
    get validationMessage() { this.#field(); return this.#message; }
    get willValidate() { const el = this.#field(); return !el.hasAttribute('disabled') && !el.closest('fieldset[disabled]') && !el.hasAttribute('readonly'); }
    checkValidity() {
      if (!this.willValidate || this.validity.valid) return true;
      this.#el.dispatchEvent(new Event('invalid', {cancelable: true}));
      return false;
    }
    reportValidity() { return this.checkValidity(); }
  }
  Object.assign(all, {ElementInternals, CustomStateSet});
  all.attachInternals = function attachInternals() {
    const Class = customElements.get(this.localName);
    if (!Class) throw new DOMException('Unable to attach ElementInternals to non-custom elements.', 'NotSupportedError');
    if (inside.has(this)) throw new DOMException('ElementInternals for the specified element was already attached.', 'NotSupportedError');
    inside.add(this);
    const internals = new ElementInternals(key, this, !!Class.formAssociated);
    if (Class.formAssociated) associated.set(this, {value: null, internals});
    return internals;
  };

  // ---- Popovers ----
  const {mark} = shared;
  const open = [], isPopover = el => el.hasAttribute('popover');
  const opener = new WeakMap(), focusBefore = new WeakMap(), telling = new WeakMap();
  const kindOf = el => { const kind = el.getAttribute('popover'); return kind === null ? null : /^(auto|)$/i.test(kind) ? 'auto' : /^hint$/i.test(kind) ? 'hint' : 'manual'; };
  // The first state of a burst and the last are told as one.
  const toggled = (el, oldState, newState) => {
    const before = telling.get(el);
    if (before) { clearTimeout(before.timer); oldState = before.oldState; }
    telling.set(el, {oldState, timer: setTimeout(() => { telling.delete(el); el.dispatchEvent(new ToggleEvent('toggle', {oldState, newState})); })});
  };
  all.toggled = toggled;
  const able = (el, showing) => {
    if (!isPopover(el)) throw new DOMException('Not supported on elements that do not have a valid value for the \'popover\' attribute.', 'NotSupportedError');
    if (open.includes(el) === showing) return false;
    if (!el.isConnected) throw new DOMException('Invalid on disconnected popover elements.', 'InvalidStateError');
    if (showing && el.localName === 'dialog' && el.hasAttribute('open')) throw new DOMException('The dialog is already open.', 'InvalidStateError');
    return true;
  };
  function show(el, source) {
    if (!able(el, true)) return;
    if (!el.dispatchEvent(new ToggleEvent('beforetoggle', {cancelable: true, oldState: 'closed', newState: 'open', source})) || !isPopover(el) || !el.isConnected || open.includes(el)) return;
    // One that is not `manual` closes the others it is not in.
    if (kindOf(el) === 'auto') for (const other of [...open].reverse())
      if (kindOf(other) !== 'manual' && !other.contains(el) && !(source && other.contains(source))) hide(other);
    open.push(el);
    if (source) opener.set(el, source); else opener.delete(el);
    focusBefore.set(el, document.activeElement);
    mark(el, 'popover', true);
    (el.hasAttribute('autofocus') ? el : el.querySelector('[autofocus]'))?.focus();
    toggled(el, 'closed', 'open');
  }
  function hide(el) {
    if (!open.includes(el)) return;
    // Those opened from inside it go first.
    if (kindOf(el) !== 'manual') for (const other of open.slice(open.indexOf(el) + 1).reverse())
      if (kindOf(other) !== 'manual' && (el.contains(other) || el.contains(opener.get(other) ?? null))) hide(other);
    if (el.isConnected) el.dispatchEvent(new ToggleEvent('beforetoggle', {oldState: 'open', newState: 'closed', source: opener.get(el) ?? null}));
    const at = open.indexOf(el);
    if (at < 0) return;
    open.splice(at, 1);
    mark(el, 'popover', false);
    if (el.contains(document.activeElement) && focusBefore.get(el)?.isConnected) focusBefore.get(el).focus();
    toggled(el, 'open', 'closed');
  }
  // One that left the page is closed, as is one that stopped being one.
  const swept = () => { for (const el of [...open]) if (!el.isConnected || !isPopover(el)) { open.splice(open.indexOf(el), 1); mark(el, 'popover', false); } };
  const methods = {
    showPopover({source} = {}) { swept(); show(this, source); },
    hidePopover() { swept(); if (able(this, false)) hide(this); },
    togglePopover(options) {
      swept();
      const force = typeof options === 'boolean' ? options : options?.force, showing = open.includes(this);
      if (showing && force !== true) { able(this, false); hide(this); } else if (!showing && force !== false) { able(this, true); show(this, options?.source); } else able(this, showing);
      return open.includes(this);
    },
  };
  Object.assign(all, methods);
  all['get popover'] = function () { return kindOf(this); };
  all['set popover'] = function (value) { if (value == null) this.removeAttribute('popover'); else this.setAttribute('popover', value); swept(); };
  const targets = new WeakMap(), invokes = el => /^(button|input)$/.test(el.localName);
  const targetOf = el => {
    const own = targets.get(el);
    if (own && el.getAttribute('popovertarget') === '') return own;
    const id = el.getAttribute('popovertarget');
    return id ? el.getRootNode().getElementById?.(id) ?? document.getElementById(id) : null;
  };
  all['get popoverTargetElement'] = function () { return invokes(this) ? targetOf(this) : undefined; };
  all['set popoverTargetElement'] = function (el) {
    if (!invokes(this)) { Object.defineProperty(this, 'popoverTargetElement', {value: el, writable: true, configurable: true, enumerable: true}); return; }
    if (el === null) { targets.delete(this); this.removeAttribute('popovertarget'); return; }
    this.setAttribute('popovertarget', '');
    targets.set(this, el);
  };
  const action = el => /^(show|hide)$/i.exec(el.getAttribute('popovertargetaction') ?? '')?.[0].toLowerCase() ?? 'toggle';
  all['get popoverTargetAction'] = function () { return invokes(this) ? action(this) : undefined; };
  all['set popoverTargetAction'] = function (value) { this.setAttribute('popovertargetaction', value); };
  // A click on what opens or closes one. Whether it did.
  all.invoke = el => {
    const target = targetOf(el);
    if (!target || !isPopover(target)) return false;
    swept();
    const showing = open.includes(target), does = action(el);
    if (showing && does !== 'show') hide(target); else if (!showing && does !== 'hide') show(target, el);
    return true;
  };

  // ---- Members of the document and of elements ----
  const attribute = (name, missing = '') => {
    all['get ' + name] = function () { return this.getAttribute(name.toLowerCase()) ?? missing; };
    all['set ' + name] = function (value) { this.setAttribute(name.toLowerCase(), value); };
  };
  attribute('writingSuggestions', 'true');
  attribute('virtualKeyboardPolicy');
  const parts = new WeakMap();
  all['get part'] = function () { if (!parts.has(this)) parts.set(this, shared.tokens(this, 'part', null)); return parts.get(this); };
  all['set part'] = function (value) { this.setAttribute('part', value); };
  for (const [name, on] of Object.entries({alinkColor: 'alink', bgColor: 'bgcolor', fgColor: 'text', linkColor: 'link', vlinkColor: 'vlink'})) {
    all['get ' + name] = function () { return this.body?.getAttribute(on) ?? ''; };
    all['set ' + name] = function (value) { this.body?.setAttribute(on, value); };
  }
  const captured = new WeakMap();
  const pointer = id => { if (id !== 1) throw new DOMException("No active pointer with the given id is found.", 'NotFoundError'); };
  let design = 'off';
  Object.assign(all, {
    'get fullscreenEnabled'() { return false; },
    exitFullscreen() { return Promise.reject(new TypeError('Document not active')); },
    requestFullscreen() { return Promise.reject(new TypeError('Permissions check failed')); },
    'get pictureInPictureEnabled'() { return false; },
    exitPictureInPicture() { return refused('InvalidStateError', 'There is no Picture-in-Picture element in this document.'); },
    exitPointerLock() {},
    requestPointerLock() { return refused('NotAllowedError', 'A user gesture is required to request Pointer Lock.'); },
    queryCommandEnabled() { return false; },
    queryCommandState() { return false; },
    queryCommandIndeterm() { return false; },
    queryCommandValue() { return ''; },
    'get designMode'() { return design; },
    'set designMode'(value) { if (/^(on|off)$/i.test(value)) design = String(value).toLowerCase(); },
    'get applets'() { return document.getElementsByTagName('applet'); },
    createCDATASection() { throw new DOMException('This operation is not supported for HTML documents.', 'NotSupportedError'); },
    clear() {},
    captureEvents() {},
    releaseEvents() {},
    async hasStorageAccess() { return true; },
    async requestStorageAccess() {},
    startViewTransition(update) {
      const does = typeof update === 'function' ? update : update?.update;
      const updateCallbackDone = Promise.resolve().then(() => does?.());
      const ready = updateCallbackDone.then(() => {}), finished = updateCallbackDone.then(() => {});
      ready.catch(() => {}); finished.catch(() => {});
      return {ready, finished, updateCallbackDone, types: new Set(update?.types ?? []), skipTransition() {}};
    },
    'get wasDiscarded'() { return false; },
    'get prerendering'() { return false; },
    setPointerCapture(id) { pointer(id); captured.set(this, id); },
    releasePointerCapture(id) { pointer(id); captured.delete(this); },
    hasPointerCapture(id) { return captured.get(this) === id; },
    scrollIntoViewIfNeeded() {},
    'get currentCSSZoom'() { return 1; },
    // It keeps what the nodes hold as they move, which any move does here.
    moveBefore(node, child = null) {
      if (!(node instanceof Node)) throw new TypeError('Expected a Node');
      if (node.getRootNode() !== this.getRootNode() || node.nodeType !== 1 && !(node instanceof CharacterData))
        throw new DOMException('State-preserving atomic move cannot be performed on nodes participating in an invalid hierarchy.', 'HierarchyRequestError');
      this.insertBefore(node, child);
    },
  });
  // Markup with the shadow trees it was asked for, each as a template.
  all.getHTML = function (options) {
    const wanted = options?.shadowRoots ?? [];
    const shown = root => root && (options?.serializableShadowRoots && root.serializable || wanted.includes(root));
    const flag = (el, name, on) => { if (on) el.setAttribute(name, ''); };
    const copy = (node, made) => {
      const kids = [...node.childNodes];
      [...made.childNodes].forEach((kid, i) => { if (kid.nodeType === 1) copy(kids[i], kid); });
      const root = node.nodeType === 1 ? shared.roots.get(node) : null;
      if (!shown(root)) return;
      const template = document.createElement('template');
      template.setAttribute('shadowrootmode', root.mode);
      flag(template, 'shadowrootdelegatesfocus', root.delegatesFocus);
      flag(template, 'shadowrootserializable', root.serializable);
      flag(template, 'shadowrootclonable', root.clonable);
      const inside = root.cloneNode(true);
      copy(root, inside);
      template.content.append(inside);
      made.prepend(template);
    };
    const holder = document.createElement('div');
    if (this.nodeType === 11) { const inside = this.cloneNode(true); copy(this, inside); holder.append(inside); return holder.innerHTML; }
    const made = this.cloneNode(true);
    copy(this, made);
    return made.innerHTML;
  };
  return labelled(all);
})
