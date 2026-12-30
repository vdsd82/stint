// What a page finds on elements, the document and the window beside what the
// native side gives them. Every element shares one prototype here, so each
// member asks which element it is on. A controlled tab replaces the clicks
// and focus with its own, which can also open pages.
((load, attached, native) => {
  'use strict';
  const proto = HTMLElement.prototype;
  const define = (object, key, value) => Object.defineProperty(object, key, {value, writable: true, configurable: true});
  const lazy = (key, make) => Object.defineProperty(globalThis, key, {configurable: true,
    get() { const value = make(); define(globalThis, key, value); return value; },
    set(value) { define(globalThis, key, value); }});
  const is = tags => { const all = new Set(tags.split(' ')); return el => all.has(el.localName); };
  // Do something else where a native function was. A proxy still says it is
  // native, and what is not an element is still refused.
  const over = (native, does) => new Proxy(native, {apply: (fn, self, args) => does(self, args, () => Reflect.apply(fn, self, args))});
  // What gives `proto` members that only some elements have.
  const members = proto => {
    // A property of some elements. On the others it is what it was before,
    // or an ordinary one a page may use for itself.
    function property(names, applies, get, set) {
      for (const name of names.split(' ')) {
        const before = Object.getOwnPropertyDescriptor(proto, name);
        const own = (el, value) => Object.defineProperty(el, name, {value, configurable: true, writable: true, enumerable: true});
        const made = Object.getOwnPropertyDescriptor({
          get [name]() { return applies(this) ? get(this, name) : undefined; },
          set [name](value) { if (!applies(this)) own(this, value); else set?.(this, value, name); },
        }, name);
        Object.defineProperty(proto, name, {configurable: true, enumerable: before?.enumerable ?? false,
          get: before?.get ? over(before.get, (el, _, was) => applies(el) ? get(el, name) : was()) : made.get,
          set: before?.set ? over(before.set, (el, args, was) => applies(el) ? set?.(el, args[0], name) : was()) : made.set});
      }
    }
    // The same for a method. Where it does not apply there is none, as pages
    // tell a list from an element by its `item`.
    function method(name, applies, does) {
      const before = Object.getOwnPropertyDescriptor(proto, name)?.value;
      if (before) {
        define(proto, name, over(before, (el, args, was) => applies(el) ? does(el, ...args) : was()));
        return;
      }
      const fn = {[name](...args) {
        if (!applies(this)) throw new TypeError('Illegal invocation');
        return does(this, ...args);
      }}[name];
      Object.defineProperty(proto, name, {configurable: true,
        get() { try { return applies(this) ? fn : undefined; } catch { return fn; } },
        set(value) { define(this, name, value); }});
    }
    const attribute = (names, applies, spelt) => property(names, applies,
      (el, name) => el.getAttribute(spelt?.[name] ?? name.toLowerCase()) ?? '',
      (el, value, name) => el.setAttribute(spelt?.[name] ?? name.toLowerCase(), value));
    const flag = (names, applies) => property(names, applies,
      (el, name) => el.hasAttribute(name.toLowerCase()), (el, on, name) => { el.toggleAttribute(name.toLowerCase(), !!on); });
    const count = (name, applies, missing) => property(name, applies, el => {
      const value = parseInt(el.getAttribute(name) ?? '', 10);
      return value >= 0 ? value : missing(el);
    }, (el, value) => el.setAttribute(name, String(Math.trunc(Number(value)) || 0)));
    return {property, method, attribute, flag, count};
  };
  // A page may put its own in place of this before `controls.js` is run.
  const {URL} = globalThis;
  const any = () => true;
  const isElement = el => el instanceof HTMLElement;
  const all = members(proto);
  const emit = (el, type, init = {bubbles: true}) => el.dispatchEvent(new Event(type, init));

  // ---- What the elements of some tags have ----
  // Each line is a tag or more, then the members `controls.js` gives them
  // beside those `members.rs` lists: these were there already, and it adds to
  // them. A method ends in `()`, and what is only written differently in `=`.
  // Few pages use any, so it is run when one first does.
  const TABLE = `
    form: method
    input li meter output progress select textarea: value
    input: checked=
    option: selected=
    datalist select: options
    meter progress: max
    meter: min
    *: focus() blur() click()
    details: open
    embed iframe img video: width height`;
  // What the prototype had, which `controls.js` then adds to. Made so, it is
  // a dictionary to V8, which copies the layout of any other for each member.
  const kept = Object.create(null);
  let made;
  const controls = () => {
    if (made) return made;
    made = load('controls')(kept, {define, is, over, isElement, emit, URL, ...members(kept)});
    // A name missing above would be one no page can reach.
    if (native) for (const name of Object.getOwnPropertyNames(kept)) if (!listed.has(name)) throw new Error(`${name} is not in the table`);
    return made;
  };
  // Every name there is one for, when that is to be checked.
  const listed = new Set(native);
  for (const line of TABLE.trim().split('\n')) {
    const [tags, names] = line.trim().split(': ');
    const applies = tags === '*' ? any : is(tags);
    for (const word of names.split(' ')) {
      const called = word.endsWith('()'), written = word.endsWith('=');
      const name = called ? word.slice(0, -2) : written ? word.slice(0, -1) : word;
      listed.add(name);
      const before = Object.getOwnPropertyDescriptor(proto, name);
      if (before) Object.defineProperty(kept, name, before);
      if (called) all.method(name, applies, (el, ...args) => { controls(); return Reflect.apply(Reflect.get(kept, name, el), el, args); });
      else if (written) Object.defineProperty(proto, name, {...before,
        set: over(before.set, (el, args, was) => { if (applies(el)) { controls(); Reflect.set(kept, name, args[0], el); } else was(); })});
      else all.property(name, applies, el => { controls(); return Reflect.get(kept, name, el); },
        (el, value) => { controls(); Reflect.set(kept, name, value, el); });
    }
  }
  Object.defineProperty(document, 'activeElement', {configurable: true, get: () => made?.current() ?? document.body ?? document.documentElement});
  // `select.remove(1)` drops an option; with no position it is any element's.
  define(proto, 'remove', function remove(at) {
    if (arguments.length && this.localName === 'select') this.options[at]?.remove(); else Element.prototype.remove.call(this);
  });

  // ---- What any element has ----
  const link = is('a area'), string = proto.toString;
  define(proto, 'toString', function toString() { return link(this) ? this.href : string.call(this); });
  // Seen unless it, or something it is in, is not drawn.
  define(Element.prototype, 'checkVisibility', function checkVisibility(options) {
    if (!this.isConnected) return false;
    for (let el = this; el; el = el.parentElement) if (getComputedStyle(el).display === 'none') return false;
    return !((options?.visibilityProperty || options?.checkVisibilityCSS) && /^(hidden|collapse)$/.test(getComputedStyle(this).visibility));
  });
  all.attribute('autocomplete nonce enterKeyHint autocapitalize', any);
  all.flag('autofocus', any);

  // ---- Loading ----
  // Nothing is drawn, so stylesheets and images are not fetched for a
  // script, but one that waits to hear they have loaded goes on.
  const told = new WeakMap();
  const settle = (el, url) => {
    if (!url || told.get(el) === url) return;
    told.set(el, url);
    setTimeout(() => { if (told.get(el) === url) el.dispatchEvent(new Event('load')); });
  };
  const linked = el => {
    if (/(^|\s)(stylesheet|preload|modulepreload|prefetch)(\s|$)/i.test(el.getAttribute('rel') ?? '')) settle(el, el.getAttribute('href'));
  };
  const src = Object.getOwnPropertyDescriptor(proto, 'src');
  Object.defineProperty(proto, 'src', {...src, set: over(src.set, (el, [to], was) => { was(); if (el.localName === 'img') settle(el, String(to)); })});
  lazy('Audio', () => {
    const Audio = function Audio(url) {
      const el = document.createElement('audio');
      el.setAttribute('preload', 'auto');
      if (url !== undefined) el.setAttribute('src', url);
      return el;
    };
    Audio.prototype = HTMLAudioElement.prototype;
    return Audio;
  });

  // ---- Shadow trees and custom elements ----
  const attach = Element.prototype.attachShadow;
  define(Element.prototype, 'attachShadow', function attachShadow(options) {
    if (!/^(open|closed)$/.test(options?.mode)) throw new TypeError('Expected a mode');
    const root = attach.call(this, options);
    attached(root, this);
    return root;
  });
  const slotted = node => {
    const root = node.parentElement?.shadowRoot;
    if (!root) return null;
    const name = node.nodeType === 1 ? node.getAttribute('slot') ?? '' : '';
    return [...root.querySelectorAll('slot')].find(slot => (slot.getAttribute('name') ?? '') === name) ?? null;
  };
  for (const target of [Element.prototype, Text.prototype])
    Object.defineProperty(target, 'assignedSlot', {configurable: true, get() { return slotted(this); }});
  const inside = new WeakMap();
  define(proto, 'attachInternals', function attachInternals() {
    if (!this.localName.includes('-')) throw new DOMException('Not a custom element', 'NotSupportedError');
    if (inside.has(this)) throw new DOMException('Already attached', 'NotSupportedError');
    const el = this;
    let message = '', flags = {};
    const made = {
      states: new Set(), setFormValue() {},
      setValidity(to = {}, text = '') { flags = to; message = text; },
      get validity() { return {...flags, valid: !Object.values(flags).includes(true)}; },
      get validationMessage() { return message; },
      get willValidate() { return true; },
      checkValidity() { return this.validity.valid || (emit(el, 'invalid', {cancelable: true}), false); },
      reportValidity() { return this.checkValidity(); },
      get form() { return el.closest('form'); },
      get labels() { return []; },
      get shadowRoot() { return el.shadowRoot; },
    };
    inside.set(this, made);
    return made;
  });

  // ---- Events ----
  const create = document.createEvent;
  define(Document.prototype, 'createEvent', over(create, (page, [name], was) => {
    const more = /^(message|storage|focus|hashchange|composition|text|drag|beforeunload|deviceorientation|devicemotion|touch)events?$/i.exec(name)?.[1].toLowerCase();
    if (!more || !(page instanceof Document)) return was();
    const made = {message: 'MessageEvent', storage: 'StorageEvent', focus: 'FocusEvent', hashchange: 'HashChangeEvent',
      composition: 'CompositionEvent', drag: 'DragEvent', touch: 'TouchEvent'}[more];
    return made ? new globalThis[made]('') : create.call(page, 'Event');
  }));
  const fill = (event, names, values) => names.split(' ').forEach((name, i) => {
    if (name && values[i] !== undefined) Object.defineProperty(event, name, {value: values[i], configurable: true, enumerable: true});
  });
  const init = (Class, name, names) => define(Class.prototype, name, {[name](type, bubbles = false, cancelable = false, ...rest) {
    this.initEvent(type, bubbles, cancelable);
    fill(this, names, rest);
  }}[name]);
  init(CustomEvent, 'initCustomEvent', 'detail');
  init(UIEvent, 'initUIEvent', 'view detail');
  init(MouseEvent, 'initMouseEvent', 'view detail screenX screenY clientX clientY ctrlKey altKey shiftKey metaKey button relatedTarget');
  init(KeyboardEvent, 'initKeyboardEvent', 'view key location ctrlKey altKey shiftKey metaKey');
  for (const Class of [KeyboardEvent, MouseEvent]) define(Class.prototype, 'getModifierState', function getModifierState(key) {
    return !!this[{Control: 'ctrlKey', Shift: 'shiftKey', Alt: 'altKey', Meta: 'metaKey'}[key]];
  });
  const changed = new WeakMap();
  Object.defineProperty(document, 'onreadystatechange', {configurable: true, enumerable: true, get: () => changed.get(document) ?? null, set(fn) {
    document.removeEventListener('readystatechange', changed.get(document) ?? null);
    changed.delete(document);
    if (typeof fn === 'function') { changed.set(document, fn); document.addEventListener('readystatechange', fn); }
  }});
  const idle = globalThis.requestIdleCallback;
  define(globalThis, 'requestIdleCallback', function requestIdleCallback(callback) {
    if (typeof callback !== 'function') throw new TypeError('Expected a callback');
    return idle(() => {
      const until = performance.now() + 50;
      callback({didTimeout: false, timeRemaining: () => Math.max(0, until - performance.now())});
    });
  });
  const later = (fn, {delay = 0, signal} = {}) => new Promise((done, fail) => {
    signal?.throwIfAborted();
    const timer = setTimeout(() => { try { done(fn?.()); } catch (error) { fail(error); } }, delay);
    signal?.addEventListener('abort', () => { clearTimeout(timer); fail(signal.reason); }, {once: true});
  });
  lazy('scheduler', () => ({postTask: (fn, options) => later(fn, options), yield: () => later()}));
  // An error in a listener for errors is not told to that listener again.
  let reporting = false;
  const report = (message, filename, lineno, colno, error) => {
    if (reporting) return false;
    reporting = true;
    try { return !dispatchEvent(new ErrorEvent('error', {cancelable: true, message, filename, lineno, colno, error})); }
    finally { reporting = false; }
  };
  const rejected = (promise, reason) => !dispatchEvent(new PromiseRejectionEvent('unhandledrejection', {cancelable: true, promise, reason}));

  // ---- The document and the window ----
  const reader = (object, name, get, set) => Object.defineProperty(object, name, {configurable: true, enumerable: true, get, set});
  // A date is only made when asked for: the first one loads the time zones.
  reader(document, 'lastModified', () => {
    const when = new Date(performance.timeOrigin);
    const two = n => String(n).padStart(2, '0');
    return `${two(when.getMonth() + 1)}/${two(when.getDate())}/${when.getFullYear()} ${two(when.getHours())}:${two(when.getMinutes())}:${two(when.getSeconds())}`;
  });
  reader(document, 'dir', () => document.documentElement?.dir ?? '', value => { if (document.documentElement) document.documentElement.dir = value; });
  const spaced = Element.prototype.getElementsByTagNameNS;
  if (spaced) define(Document.prototype, 'getElementsByTagNameNS', function getElementsByTagNameNS(space, name) {
    const root = this.documentElement;
    if (!root) return [];
    const below = [...spaced.call(root, space, name)];
    return (space === '*' || root.namespaceURI === space) && (name === '*' || root.localName === name) ? [root, ...below] : below;
  });
  const secure = location.protocol === 'https:' || /^(localhost|127\.\d+\.\d+\.\d+|\[::1\]|.*\.localhost)$/.test(location.hostname);
  reader(globalThis, 'isSecureContext', () => secure);
  reader(globalThis, 'crossOriginIsolated', () => false);
  reader(globalThis, 'clientInformation', () => navigator);
  for (const name of ['screenLeft', 'screenTop']) define(globalThis, name, 0);
  for (const name of ['close', 'print', 'captureEvents', 'releaseEvents']) define(globalThis, name, {[name]() {}}[name]);
  lazy('visualViewport', () => Object.assign(new EventTarget(), {get width() { return innerWidth; }, get height() { return innerHeight; },
    width: innerWidth, height: innerHeight, scale: 1, offsetLeft: 0, offsetTop: 0, pageLeft: 0, pageTop: 0, onresize: null, onscroll: null}));

  // ---- Interfaces a page asks about by name ----
  const abstract = (name, object) => {
    const made = {[name]: function () { throw new TypeError('Illegal constructor'); }}[name];
    Object.defineProperty(made.prototype, Symbol.toStringTag, {value: name, configurable: true});
    if (object) Object.setPrototypeOf(object, made.prototype);
    define(globalThis, name, made);
    return made;
  };
  for (const [name, object] of Object.entries({Navigator: navigator, Location: location, History: history, Screen: screen,
    Selection: getSelection(), CustomElementRegistry: customElements, DOMImplementation: document.implementation, ValidityState: null})) abstract(name, object);
  for (const name of ['plugins', 'mimeTypes']) {
    let none;
    reader(Navigator.prototype, name, () => none ??= Object.assign([], {item: () => null, namedItem: () => null, refresh() {}}));
  }
  Object.defineProperty(abstract('ShadowRoot'), Symbol.hasInstance, {value: root => root?.nodeType === 11 && root[Symbol.toStringTag] === 'ShadowRoot'});
  Object.defineProperty(abstract('HTMLUnknownElement'), Symbol.hasInstance, {value: el => el?.[Symbol.toStringTag] === 'HTMLUnknownElement'});

  // Known by the names of the properties and the look of the value: there
  // is no style engine to ask.
  const unitless = /^(-webkit-|-moz-|-ms-)?[a-z]+(-[a-z]+)*$/;
  const displays = /^(none|block|inline|inline-block|flex|inline-flex|grid|inline-grid|table(-[a-z]+)?|contents|list-item|flow-root)$/;
  const supports = (name, value) => {
    name = String(name).trim();
    value = String(value).trim();
    return !!value && (name.startsWith('--') || unitless.test(name) && (name !== 'display' || displays.test(value)));
  };
  define(CSS, 'supports', function supportsCondition(name, value) {
    if (arguments.length > 1) return supports(name, value);
    let text = String(name).trim();
    text = /^\(\s*((?:not\b|\(|selector\().*)\)$/s.exec(text)?.[1].trim() ?? text;
    const selector = /^selector\((.*)\)$/s.exec(text);
    if (selector) { try { document.createDocumentFragment().querySelector(selector[1]); return true; } catch { return false; } }
    if (/^not\s/i.test(text)) return !CSS.supports(text.slice(4));
    // Those in brackets of their own are asked as one.
    const parts = text.split(/\)\s+(and|or)\s+(?=\(|not\s|selector\()/i);
    if (parts.length > 1) {
      const each = parts.filter((_, i) => i % 2 === 0).map((part, i, all) => CSS.supports(i < all.length - 1 ? part + ')' : part));
      return parts[1].toLowerCase() === 'or' ? each.includes(true) : !each.includes(false);
    }
    const [, property_, wanted] = /^\(?\s*([\w-]+)\s*:\s*(.+?)\s*\)?$/s.exec(text) ?? [];
    return property_ !== undefined && supports(property_, wanted);
  });

  // ---- Markup other than HTML ----
  let markup;
  const xml = () => markup ??= load('markup')();
  lazy('XMLSerializer', () => xml().XMLSerializer);
  const parseHTML = DOMParser.prototype.parseFromString;
  define(DOMParser.prototype, 'parseFromString', function parseFromString(source, type) {
    if (/^(text\/xml|application\/xml|application\/xhtml\+xml|image\/svg\+xml)$/.test(type)) return xml().parse(String(source), type);
    return parseHTML.call(this, source, type);
  });

  return {report, rejected, linked, field: (form, name) => controls().field(form, name), item: (el, at) => controls().item(el, at),
    get: (el, name) => { controls(); return Reflect.get(kept, name, el); }, set: (el, name, value) => { controls(); Reflect.set(kept, name, value, el); }};
})
