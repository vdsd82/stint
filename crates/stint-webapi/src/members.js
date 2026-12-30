// What a page finds on elements, the document and the window beside what the
// native side gives them. Every element shares one prototype here, so each
// member asks which element it is on. A controlled tab replaces the clicks
// and focus with its own, which can also open pages.
((load, attached, native, shared, natives, mark) => {
  'use strict';
  const {makers} = shared;
  shared.mark = mark;
  const proto = HTMLElement.prototype;
  const define = (object, key, value) => Object.defineProperty(object, key, {value, writable: true, configurable: true, enumerable: Object.getOwnPropertyDescriptor(object, key)?.enumerable ?? object !== globalThis});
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
        Object.defineProperty(proto, name, {configurable: true, enumerable: true,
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
  const isElement = el => el instanceof HTMLElement;
  const emit = (el, type, init = {bubbles: true}) => el.dispatchEvent(new Event(type, init));

  // ---- What the elements of some tags have ----
  // `members.rs` has the names, and `controls.js` what they do. Few pages use
  // any, so it is run when one first does: it adds to this, which has the
  // native members they stand before. Made so, it is a dictionary to V8,
  // which copies the layout of any other for each member.
  const kept = Object.create(null);
  let made;
  const controls = () => {
    if (made) return made;
    for (const [name, member] of Object.entries(natives())) Object.defineProperty(kept, name, {...member, configurable: true, enumerable: true, ...'value' in member && {writable: true}});
    made = load('controls')(kept, {...shared, define, is, over, isElement, emit, URL, ...members(kept)});
    // A name missing there would be one no page can reach.
    if (native) for (const name of Object.getOwnPropertyNames(kept)) if (!native.includes(name)) throw new Error(`${name} is not in the table`);
    return made;
  };
  Object.defineProperty(document, 'activeElement', {configurable: true, get: () => made?.current() ?? document.body ?? document.documentElement});
  // `select.remove(1)` drops an option; with no position it is any element's.
  define(proto, 'remove', function remove(at) {
    if (arguments.length && this.localName === 'select') this.options[at]?.remove(); else Element.prototype.remove.call(this);
  });

  // ---- What any element has ----
  const link = is('a area'), string = proto.toString;
  define(proto, 'toString', function toString() { return link(this) ? this.href : string.call(this); });
  // Writing one of these writes a part of the object it holds: the
  // `PutForwards` of the IDL.
  for (const [type, name, part] of [[Element, 'style', 'cssText'], [HTMLElement, 'style', 'cssText'], [Element, 'classList', 'value'], [Document, 'location', 'href']]) {
    const before = Object.getOwnPropertyDescriptor(type.prototype, name);
    if (!before) continue;
    const {set} = Object.getOwnPropertyDescriptor({set [name](value) { this[name][part] = value; }}, name);
    Object.defineProperty(type.prototype, name, {...before, set});
  }
  // The tokens of an attribute, as `classList` has those of `class`.
  shared.tokens = (el, name, supported) => {
    const read = () => [...new Set((el.getAttribute(name) ?? '').split(/\s+/).filter(Boolean))];
    const write = list => el.setAttribute(name, list.join(' '));
    return {
      get length() { return read().length; },
      get value() { return el.getAttribute(name) ?? ''; },
      set value(to) { el.setAttribute(name, to); },
      item: i => read()[i] ?? null,
      contains: token => read().includes(token),
      add: (...more) => write([...new Set([...read(), ...more])]),
      remove: (...less) => write(read().filter(token => !less.includes(token))),
      replace(old, token) { const list = read(), at = list.indexOf(old); if (at < 0) return false; list[at] = token; write([...new Set(list)]); return true; },
      toggle(token, force) { const on = force ?? !read().includes(token); on ? this.add(token) : this.remove(token); return on; },
      supports(token) {
        if (!supported) throw new TypeError('This list has no supported tokens');
        return supported.includes(String(token).toLowerCase());
      },
      forEach: (fn, receiver) => read().forEach(fn, receiver),
      keys: () => read().keys(), values: () => read().values(), entries: () => read().entries(),
      toString: () => el.getAttribute(name) ?? '',
      [Symbol.iterator]: () => read()[Symbol.iterator](),
      [Symbol.toStringTag]: 'DOMTokenList',
    };
  };
  // Seen unless it, or something it is in, is not drawn.
  define(Element.prototype, 'checkVisibility', function checkVisibility(options) {
    if (!this.isConnected) return false;
    const {visibilityProperty, checkVisibilityCSS, opacityProperty, checkOpacity} = options ?? {};
    for (let el = this, inside; el; inside = el, el = el.parentElement ?? el.getRootNode().host) {
      const {display} = getComputedStyle(el);
      if (display === 'none' || display === 'contents' && el === this) return false;
      // A `details` that is closed shows its first `summary` alone.
      if (inside && el.localName === 'details' && !el.hasAttribute('open') && inside !== el.querySelector(':scope > summary')) return false;
      if ((opacityProperty || checkOpacity) && getComputedStyle(el).opacity === '0') return false;
    }
    return !((visibilityProperty || checkVisibilityCSS) && getComputedStyle(this).visibility !== 'visible');
  });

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
  const page = {};
  const pages = {};
  makers.page = name => pages[name] ??= page[name]();
  page.Audio = () => {
    const Audio = function Audio(url) {
      const el = document.createElement('audio');
      el.setAttribute('preload', 'auto');
      if (url !== undefined) el.setAttribute('src', url);
      return el;
    };
    Audio.prototype = HTMLAudioElement.prototype;
    return Audio;
  };

  // ---- Shadow trees and custom elements ----
  const attach = Element.prototype.attachShadow;
  page.ShadowRoot = () => {
    const kept = new WeakMap();
    class ShadowRoot extends DocumentFragment {
      constructor() { throw new TypeError('Illegal constructor'); }
      static made(host, {mode, delegatesFocus = false, slotAssignment = 'named', clonable = false, serializable = false}) {
        const root = document.createDocumentFragment();
        kept.set(root, {host, mode, delegatesFocus: !!delegatesFocus, slotAssignment, clonable: !!clonable, serializable: !!serializable, sheets: []});
        return Object.setPrototypeOf(root, ShadowRoot.prototype);
      }
      get innerHTML() { const box = document.createElement('div'); box.append(this.cloneNode(true)); return box.innerHTML; }
      set innerHTML(html) { const box = document.createElement('div'); box.innerHTML = html; this.replaceChildren(...box.childNodes); }
      get activeElement() { const el = document.activeElement; return el && this.contains(el) ? el : null; }
      get adoptedStyleSheets() { return kept.get(this).sheets; }
      set adoptedStyleSheets(sheets) { kept.get(this).sheets = Array.from(sheets); }
      get styleSheets() { return [...this.querySelectorAll('style')].map(el => el.sheet); }
      get fullscreenElement() { return null; }
      get pointerLockElement() { return null; }
      get pictureInPictureElement() { return null; }
      elementFromPoint() { return null; }
      elementsFromPoint() { return []; }
      getAnimations() { return []; }
      getHTML(options) { return makers.extras('getHTML').call(this, options); }
      setHTMLUnsafe(html) { this.innerHTML = html; }
    }
    for (const name of ['host', 'mode', 'delegatesFocus', 'slotAssignment', 'clonable', 'serializable'])
      Object.defineProperty(ShadowRoot.prototype, name, {configurable: true, enumerable: true, get() { return kept.get(this)[name]; }});
    Object.defineProperty(ShadowRoot.prototype, Symbol.toStringTag, {value: 'ShadowRoot', configurable: true});
    const {made} = ShadowRoot;
    delete ShadowRoot.made;
    shared.shadow = made;
    return ShadowRoot;
  };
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
  page.scheduler = () => ({postTask: (fn, options) => later(fn, options), yield: () => later()});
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
  const {secure} = shared;
  reader(globalThis, 'isSecureContext', () => secure);
  reader(globalThis, 'crossOriginIsolated', () => false);
  reader(globalThis, 'clientInformation', () => navigator);
  for (const name of ['screenLeft', 'screenTop']) define(globalThis, name, 0);
  for (const name of ['close', 'print', 'captureEvents', 'releaseEvents']) define(globalThis, name, {[name]() {}}[name]);
  page.visualViewport = () => makers.extras('visualViewport');

  // ---- Interfaces a page asks about by name ----
  const abstract = (name, object) => {
    const made = {[name]: function () { throw new TypeError('Illegal constructor'); }}[name];
    Object.defineProperty(made.prototype, Symbol.toStringTag, {value: name, configurable: true});
    if (object) Object.setPrototypeOf(object, made.prototype);
    define(globalThis, name, made);
    return made;
  };
  for (const [name, object] of Object.entries({Navigator: navigator, Location: location, History: history, Screen: screen,
    CustomElementRegistry: customElements, DOMImplementation: document.implementation, ValidityState: null})) abstract(name, object);
  for (const name of ['plugins', 'mimeTypes']) {
    let none;
    reader(Navigator.prototype, name, () => none ??= Object.assign([], {item: () => null, namedItem: () => null, refresh() {}}));
  }
  Object.defineProperty(abstract('HTMLUnknownElement'), Symbol.hasInstance, {value: el => el?.[Symbol.toStringTag] === 'HTMLUnknownElement'});

  // Made when one is first used, by `extras.js`. A page has some of these
  // only where it was sent securely.
  const offers = (object, names) => { for (const name of names) reader(object, name, () => makers.extras(name)); };
  offers(Navigator.prototype, secure ? ['permissions', 'geolocation', 'storage', 'locks', 'clipboard'] : ['permissions', 'geolocation']);
  offers(Screen.prototype, ['orientation']);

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
  page.XMLSerializer = () => xml().XMLSerializer;
  const parseHTML = DOMParser.prototype.parseFromString;
  define(DOMParser.prototype, 'parseFromString', function parseFromString(source, type) {
    if (/^(text\/xml|application\/xml|application\/xhtml\+xml|image\/svg\+xml)$/.test(type)) return xml().parse(String(source), type);
    return parseHTML.call(this, source, type);
  });

  // What a handler written in the markup sees beside the globals: its
  // element, the form that is in and the document.
  const scope = el => {
    const from = name => {
      if (typeof name !== 'string' || name in globalThis) return undefined;
      for (const object of [el, el.form ?? (isElement(el) ? el.closest('form') : null), document])
        if (object && name in object && object[name] !== undefined) return object;
      return undefined;
    };
    return new Proxy(Object.create(null), {
      has: (_, name) => from(name) !== undefined,
      get(_, name) {
        const object = from(name), value = object?.[name];
        return typeof value === 'function' && !value.prototype ? value.bind(object) : value;
      },
      set(_, name, value) { const object = from(name); if (object) object[name] = value; return true; },
    });
  };

  return {report, rejected, linked, scope, field: (form, name) => controls().field(form, name), item: (el, at) => controls().item(el, at),
    get: (el, name) => { controls(); return Reflect.get(kept, name, el); }, set: (el, name, value) => { controls(); Reflect.set(kept, name, value, el); }};
})
