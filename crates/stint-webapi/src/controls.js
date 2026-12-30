// What form controls, tables and media elements have of their own, and what
// a browser does after a click. Every element shares one prototype here, so
// each member asks which element it is on. A controlled tab replaces the
// clicks and focus with its own, which can also open pages.
((load, attached) => {
  'use strict';
  const proto = HTMLElement.prototype;
  // A page may put its own in place of this.
  const {URL} = globalThis;
  const define = (object, key, value) => Object.defineProperty(object, key, {value, writable: true, configurable: true});
  const lazy = (key, make) => Object.defineProperty(globalThis, key, {configurable: true,
    get() { const value = make(); define(globalThis, key, value); return value; },
    set(value) { define(globalThis, key, value); }});
  const is = tags => { const all = new Set(tags.split(' ')); return el => all.has(el.localName); };
  // Do something else where a native function was. A proxy still says it is
  // native, and what is not an element is still refused.
  const over = (native, does) => new Proxy(native, {apply: (fn, self, args) => does(self, args, () => Reflect.apply(fn, self, args))});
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
  const any = () => true;
  const isElement = el => el instanceof HTMLElement;

  const isForm = is('form'), isInput = is('input'), isText = is('input textarea'), isSelect = is('select');
  const isControl = is('button fieldset input object output select textarea');
  const kind = el => isInput(el) ? el.type : el.localName;
  const ticks = el => isInput(el) && (el.type === 'checkbox' || el.type === 'radio');
  const submits = el => is('button input')(el) && (el.type === 'submit' || el.type === 'image');
  const off = el => is('button fieldset input optgroup option select textarea')(el)
    && (el.hasAttribute('disabled') || !!el.parentElement?.closest('fieldset[disabled]'));
  const group = el => [...el.getRootNode().querySelectorAll('input[type=radio]')]
    .filter(other => other.getAttribute('name') === el.getAttribute('name') && other.form === el.form);
  const emit = (el, type, init = {bubbles: true}) => el.dispatchEvent(new Event(type, init));

  // ---- Names and positions ----
  const field = (form, name) => isForm(form) ? form.elements.namedItem(name)
    ?? [...form.querySelectorAll('img')].find(el => el.id === name || el.getAttribute('name') === name) : undefined;
  const item = (el, at) => (isForm(el) ? el.elements : [...el.querySelectorAll('option')])[at];
  property('length', is('form select'), el => isForm(el) ? el.elements.length : el.options.length,
    (el, size) => { if (isSelect(el)) el.options.length = size; });
  property('action', isForm, el => new URL(el.getAttribute('action') || document.URL, document.baseURI || document.URL).href,
    (el, value) => el.setAttribute('action', value));
  attribute('acceptCharset', isForm, {acceptCharset: 'accept-charset'});
  property('method', isForm, el => /^(post|dialog)$/i.exec(el.getAttribute('method') ?? '')?.[0].toLowerCase() ?? 'get',
    (el, value) => el.setAttribute('method', value));
  property('enctype encoding', isForm, el => /^(multipart\/form-data|text\/plain)$/i.exec(el.getAttribute('enctype') ?? '')?.[0].toLowerCase()
    ?? 'application/x-www-form-urlencoded', (el, value) => el.setAttribute('enctype', value));
  attribute('formAction formMethod formEnctype formTarget', is('button input'));
  flag('formNoValidate', is('button input'));
  attribute('autocomplete', any);

  // ---- What a control started with ----
  // Its value is its attribute here, so the first change keeps the old one.
  const started = new WeakMap();
  const remember = el => {
    if (!started.has(el)) started.set(el, isSelect(el) ? [...el.querySelectorAll('option[selected]')]
      : {value: el.getAttribute('value'), checked: el.hasAttribute('checked')});
  };
  const value = Object.getOwnPropertyDescriptor(proto, 'value');
  Object.defineProperty(proto, 'value', {...value,
    get: over(value.get, (el, _, was) => {
      switch (el.localName) {
        case 'progress': case 'meter': return Math.min(Math.max(Number(el.getAttribute('value')) || 0, el.min || 0), el.max);
        case 'li': return parseInt(el.getAttribute('value'), 10) || 0;
        case 'output': return el.textContent;
        case 'input': {
          if (el.hasAttribute('value')) break;
          const type = el.type;
          if (type === 'checkbox' || type === 'radio') return 'on';
          if (type === 'color') return '#000000';
          if (type === 'range') {
            const min = Number(el.min || 0), max = Number(el.max || 100);
            return String(max < min ? min : min + (max - min) / 2);
          }
        }
      }
      return was();
    }),
    set: over(value.set, (el, [to]) => {
      if (el.localName === 'output') { el.textContent = to; return; }
      if (isText(el) || isSelect(el)) remember(el);
      // `null` empties a text field and is a word everywhere else.
      value.set.call(el, to === null && isText(el) ? '' : to);
    })});
  for (const name of ['checked', 'selected']) {
    const desc = Object.getOwnPropertyDescriptor(proto, name);
    Object.defineProperty(proto, name, {...desc, set: over(desc.set, (el, [on], was) => {
      const of = name === 'selected' ? el.closest('select') : el;
      if (of) remember(of);
      if (on && name === 'checked' && isInput(el) && el.type === 'radio' && el.getAttribute('name'))
        for (const other of group(el)) if (other !== el && other.hasAttribute('checked')) { remember(other); desc.set.call(other, false); }
      was();
    })});
  }
  property('defaultValue', is('input textarea output'), el => started.get(el)?.value ?? (isInput(el) ? el.getAttribute('value') ?? '' : el.textContent),
    (el, to) => {
      if (isInput(el)) { if (started.has(el)) started.get(el).value = String(to); else el.setAttribute('value', to); }
      else el.textContent = to;
    });
  property('defaultChecked', isInput, el => started.get(el)?.checked ?? el.hasAttribute('checked'),
    (el, on) => { if (started.has(el)) started.get(el).checked = !!on; else el.toggleAttribute('checked', !!on); });
  property('defaultSelected', is('option'), el => started.get(el.closest('select'))?.includes(el) ?? el.hasAttribute('selected'),
    (el, on) => { el.toggleAttribute('selected', !!on); });
  method('reset', isForm, form => {
    if (!emit(form, 'reset', {bubbles: true, cancelable: true})) return;
    for (const el of form.elements) {
      const was = started.get(el);
      if (!was) continue;
      if (isSelect(el)) for (const option of el.querySelectorAll('option')) option.toggleAttribute('selected', was.includes(option));
      else {
        if (was.value === null) el.removeAttribute('value'); else el.setAttribute('value', was.value);
        el.toggleAttribute('checked', was.checked);
      }
      started.delete(el);
    }
  });

  // ---- Options ----
  const lists = new WeakMap();
  const optionsOf = select => {
    if (lists.has(select)) return lists.get(select);
    const all = () => [...select.querySelectorAll('option')];
    const own = {
      item: at => all()[at] ?? null,
      namedItem: name => all().find(el => el.id === name || el.getAttribute('name') === name) ?? null,
      add: (option, before) => select.add(option, before),
      remove: at => { all()[at]?.remove(); },
      forEach: (fn, receiver) => all().forEach(fn, receiver),
      [Symbol.iterator]: () => all()[Symbol.iterator](),
      [Symbol.toStringTag]: 'HTMLOptionsCollection',
    };
    const at = key => typeof key === 'string' && /^\d+$/.test(key) ? Number(key) : -1;
    const list = new Proxy(own, {
      get: (own, key) => at(key) >= 0 ? all()[at(key)] : key === 'length' ? all().length : key === 'selectedIndex' ? select.selectedIndex
        : key in own ? own[key] : typeof key === 'string' ? own.namedItem(key) ?? undefined : undefined,
      set(own, key, value) {
        const now = all();
        if (key === 'length') {
          for (const option of now.slice(value)) option.remove();
          for (let i = now.length; i < value; i++) select.append(document.createElement('option'));
        } else if (key === 'selectedIndex') select.selectedIndex = value;
        else if (at(key) >= 0) {
          if (value === null) now[at(key)]?.remove();
          else if (now[at(key)]) now[at(key)].replaceWith(value);
          else { list.length = at(key); select.append(value); }
        } else own[key] = value;
        return true;
      },
      has: (own, key) => key in own || key === 'length' || at(key) >= 0 && at(key) < all().length,
      ownKeys: own => [...all().keys()].map(String).concat(Reflect.ownKeys(own)),
      getOwnPropertyDescriptor: (own, key) => at(key) >= 0 && at(key) < all().length
        ? {value: all()[at(key)], enumerable: true, configurable: true, writable: true} : Reflect.getOwnPropertyDescriptor(own, key),
    });
    lists.set(select, list);
    return list;
  };
  property('options', isSelect, optionsOf);
  property('options', is('datalist'), el => el.querySelectorAll('option'));
  method('add', isSelect, (select, option, before = null) => {
    if (typeof before === 'number') before = select.options[before] ?? null;
    (before?.parentNode ?? select).insertBefore(option, before);
  });
  // `select.remove(1)` drops an option; with no position it is any element's.
  define(proto, 'remove', function remove(at) {
    if (arguments.length && isSelect(this)) this.options[at]?.remove(); else Element.prototype.remove.call(this);
  });
  method('item', isSelect, (select, at) => select.options.item(at));
  method('namedItem', isSelect, (select, name) => select.options.namedItem(name));
  property('list', isInput, el => { const list = document.getElementById(el.getAttribute('list') ?? ''); return list?.localName === 'datalist' ? list : null; });

  // ---- Labels ----
  const labelled = is('button input meter output progress select textarea');
  property('control', is('label'), label => {
    const id = label.getAttribute('for');
    const el = id === null ? [...label.querySelectorAll('*')].find(labelled) : label.getRootNode().querySelector('#' + CSS.escape(id));
    return el && labelled(el) && el.getAttribute('type') !== 'hidden' ? el : null;
  });
  property('labels', el => labelled(el) && !(isInput(el) && el.type === 'hidden'),
    el => [...el.getRootNode().querySelectorAll('label')].filter(label => label.control === el));

  // ---- Validation ----
  const custom = new WeakMap();
  const checks = el => isControl(el) && !is('fieldset object output')(el) && !off(el) && !el.closest('datalist')
    && !(isText(el) && el.hasAttribute('readonly')) && !(is('button input')(el) && /^(hidden|button|reset)$/.test(el.type));
  const numeric = el => isInput(el) && /^(number|range)$/.test(el.type);
  const dated = /^(date|month|week|time|datetime-local)$/;
  function validity(el) {
    const state = {valueMissing: false, typeMismatch: false, patternMismatch: false, tooLong: false, tooShort: false,
      rangeUnderflow: false, rangeOverflow: false, stepMismatch: false, badInput: false, customError: !!custom.get(el)};
    if (checks(el)) {
      const type = kind(el), value = el.value;
      if (el.hasAttribute('required')) state.valueMissing = type === 'checkbox' ? !el.checked
        : type === 'radio' ? !group(el).some(other => other.checked) : type === 'file' ? !el.files.length : value === '';
      if (value && isText(el) && !ticks(el)) {
        if (type === 'email') state.typeMismatch = !(el.multiple ? value.split(',') : [value])
          .every(one => /^[\w.!#$%&'*+/=?^`{|}~-]+@[a-z\d](?:[a-z\d-]*[a-z\d])?(?:\.[a-z\d](?:[a-z\d-]*[a-z\d])?)*$/i.test(one.trim()));
        if (type === 'url') state.typeMismatch = !URL.canParse(value);
        const pattern = el.getAttribute('pattern');
        if (pattern !== null && /^(text|search|url|tel|email|password)$/.test(type)) {
          try { state.patternMismatch = !new RegExp(`^(?:${pattern})$`, 'v').test(value); } catch {}
        }
        // Only what someone typed can be too long or too short.
        const typed = started.has(el), least = parseInt(el.getAttribute('minlength'), 10), most = parseInt(el.getAttribute('maxlength'), 10);
        state.tooShort = typed && value.length < least;
        state.tooLong = typed && value.length > most;
        if (numeric(el)) {
          const number = Number(value), min = parseFloat(el.min), max = parseFloat(el.max);
          state.badInput = Number.isNaN(number);
          state.rangeUnderflow = number < min;
          state.rangeOverflow = number > max;
          const step = el.step === 'any' ? 0 : parseFloat(el.step) > 0 ? parseFloat(el.step) : 1;
          const steps = (number - (Number.isNaN(min) ? parseFloat(el.defaultValue) || 0 : min)) / step;
          state.stepMismatch = step > 0 && Math.abs(steps - Math.round(steps)) > 1e-7;
        } else if (dated.test(type)) {
          state.rangeUnderflow = !!el.min && value < el.min;
          state.rangeOverflow = !!el.max && value > el.max;
        }
      }
    }
    state.valid = !Object.values(state).includes(true);
    return Object.setPrototypeOf(state, ValidityState.prototype);
  }
  property('validity', isControl, validity);
  property('willValidate', isControl, checks);
  property('validationMessage', isControl, el => {
    const state = validity(el);
    if (state.valid || !checks(el)) return '';
    return custom.get(el) || (state.valueMissing ? 'Please fill out this field.' : state.typeMismatch ? `Please enter a valid ${kind(el)}.`
      : state.patternMismatch ? 'Please match the requested format.' : 'Please enter a valid value.');
  });
  method('setCustomValidity', isControl, (el, text) => { custom.set(el, String(text)); });
  const check = el => {
    if (isForm(el)) return el.elements.filter(one => !check(one)).length === 0;
    return !checks(el) || validity(el).valid || (emit(el, 'invalid', {cancelable: true}), false);
  };
  method('checkValidity', el => isForm(el) || isControl(el), check);
  method('reportValidity', el => isForm(el) || isControl(el), check);

  // ---- Numbers, dates and the caret ----
  const DAY = 86400000;
  property('valueAsNumber', isInput, el => {
    const {type, value} = el;
    if (!value) return NaN;
    if (numeric(el)) return parseFloat(value);
    if (type === 'date' || type === 'datetime-local') return Date.parse(type === 'date' ? value : value + 'Z');
    if (type === 'time') return Date.parse(`1970-01-01T${value}Z`);
    return NaN;
  }, (el, value) => {
    if (numeric(el)) el.value = Number.isNaN(value) ? '' : String(value);
    else if (el.type === 'date') el.value = Number.isNaN(value) ? '' : new Date(value).toISOString().slice(0, 10);
    else throw new DOMException('This input has no number', 'InvalidStateError');
  });
  property('valueAsDate', isInput, el => {
    const at = /^(date|time)$/.test(el.type) ? el.valueAsNumber : NaN;
    return Number.isNaN(at) ? null : new Date(at);
  }, (el, value) => { el.value = value === null ? '' : value.toISOString().slice(...el.type === 'time' ? [11, 16] : [0, 10]); });
  const steps = sign => (el, n = 1) => {
    const date = el.type === 'date';
    if (!numeric(el) && !date) throw new DOMException('This input has no steps', 'InvalidStateError');
    const step = (parseFloat(el.step) || 1) * (date ? DAY : 1), now = el.valueAsNumber || 0;
    let to = Number((now + sign * n * step).toPrecision(15));
    if (!date && el.max !== '' && to > Number(el.max) || !date && el.min !== '' && to < Number(el.min)) return;
    el.valueAsNumber = to;
  };
  method('stepUp', isInput, steps(1));
  method('stepDown', isInput, steps(-1));
  const picked = new WeakMap();
  const range = el => {
    const end = el.value.length, [from, to] = picked.get(el) ?? [end, end];
    return [Math.min(from, end), Math.min(to, end)];
  };
  method('setSelectionRange', isText, (el, from, to) => { to = Math.max(0, to >>> 0); picked.set(el, [Math.min(from >>> 0, to), to]); });
  method('select', isText, el => { picked.set(el, [0, el.value.length]); emit(el, 'select'); });
  for (const [i, name] of ['selectionStart', 'selectionEnd'].entries())
    property(name, isText, el => range(el)[i], (el, at) => {
      const now = range(el);
      now[i] = at >>> 0;
      if (now[0] > now[1]) now[1 - i] = now[i];
      picked.set(el, now);
    });
  property('selectionDirection', isText, () => 'none');
  method('setRangeText', isText, (el, text, from = el.selectionStart, to = el.selectionEnd, how = 'preserve') => {
    text = String(text);
    const caret = [el.selectionStart, el.selectionEnd];
    el.value = el.value.slice(0, from) + text + el.value.slice(to);
    const end = from + text.length, shift = at => at > to ? at + end - to : at > from ? Math.min(at, end) : at;
    el.setSelectionRange(...how === 'select' ? [from, end] : how === 'start' ? [from, from] : how === 'end' ? [end, end] : caret.map(shift));
  });
  property('textLength', is('textarea'), el => el.value.length);
  count('cols', is('textarea'), () => 20);
  count('size', is('input select'), el => isInput(el) ? 20 : 0);
  property('minLength', isText, el => { const n = parseInt(el.getAttribute('minlength'), 10); return n >= 0 ? n : -1; },
    (el, n) => el.setAttribute('minlength', n));
  const unsure = new WeakSet();
  property('indeterminate', isInput, el => unsure.has(el), (el, on) => { on ? unsure.add(el) : unsure.delete(el); });
  property('position', is('progress'), el => el.hasAttribute('value') ? el.value / el.max : -1);
  property('max', is('progress meter'), el => parseFloat(el.getAttribute('max')) || 1, (el, n) => el.setAttribute('max', n));
  property('min low high optimum', is('meter'), (el, name) => parseFloat(el.getAttribute(name)) || 0, (el, n, name) => el.setAttribute(name, n));

  // ---- Clicks ----
  let active = null;
  const focusable = el => !off(el) && (is('button input select textarea iframe summary')(el) && !(isInput(el) && el.type === 'hidden')
    || is('a area')(el) && el.hasAttribute('href') || el.hasAttribute('tabindex') || el.isContentEditable);
  const focusEvent = (el, type, relatedTarget) => {
    el.dispatchEvent(new FocusEvent(type, {relatedTarget, composed: true}));
    el.dispatchEvent(new FocusEvent(type === 'focus' ? 'focusin' : 'focusout', {bubbles: true, relatedTarget, composed: true}));
  };
  const current = () => active?.isConnected ? active : active = null;
  Object.defineProperty(document, 'activeElement', {configurable: true, get: () => current() ?? document.body ?? document.documentElement});
  define(proto, 'focus', over(proto.focus, (el, _, was) => {
    const before = current();
    if (!isElement(el)) return was();
    if (before === el || !el.isConnected || !focusable(el)) return;
    active = null;
    if (before) focusEvent(before, 'blur', el);
    active = el;
    focusEvent(el, 'focus', before);
  }));
  define(proto, 'blur', over(proto.blur, (el, _, was) => {
    if (!isElement(el)) return was();
    if (current() === el) { active = null; focusEvent(el, 'blur', null); }
  }));
  const submit = (form, submitter) => {
    if (!form.isConnected) return;
    if (!form.hasAttribute('novalidate') && !submitter?.hasAttribute('formnovalidate') && !check(form)) return;
    const event = new SubmitEvent('submit', {bubbles: true, cancelable: true, submitter});
    if (form.dispatchEvent(event) && form.method === 'dialog') form.closest('dialog')?.close(submitter?.getAttribute('value') ?? undefined);
  };
  // There is nowhere to send a form: only a controlled tab opens pages.
  method('submit', isForm, () => {});
  method('requestSubmit', isForm, (form, submitter = null) => {
    if (submitter && (!submits(submitter) || submitter.form !== form)) throw new TypeError('Not a submit button of this form');
    submit(form, submitter);
  });
  const clicking = new WeakSet();
  define(proto, 'click', over(proto.click, (el, _, was) => {
    if (!isElement(el)) return was();
    if (off(el) || clicking.has(el)) return;
    clicking.add(el);
    try { press(el); } finally { clicking.delete(el); }
  }));
  function press(el) {
    const tick = ticks(el), radio = tick && el.type === 'radio';
    const before = tick && (radio ? group(el).find(other => other.checked) : el.checked);
    if (tick) el.checked = radio || !before;
    const event = new MouseEvent('click', {bubbles: true, cancelable: true, composed: true, view: window});
    if (!el.dispatchEvent(event)) {
      if (radio) { el.checked = false; if (before) before.checked = true; } else if (tick) el.checked = before;
      return;
    }
    if (tick) {
      if (el.isConnected && !(radio && before === el)) { emit(el, 'input', {bubbles: true, composed: true}); emit(el, 'change'); }
      return;
    }
    const control = el.closest('button,input,select,textarea');
    if (control) {
      if (off(control) || !control.form) return;
      if (submits(control)) submit(control.form, control);
      else if (control.type === 'reset') control.form.reset();
      return;
    }
    const link = el.closest('a[href],area[href]');
    if (link) { if (link.getAttribute('href').startsWith('#')) location.hash = link.hash; return; }
    const summary = el.closest('summary'), details = summary?.parentElement;
    if (details?.localName === 'details' && details.querySelector(':scope > summary') === summary) { details.open = !details.open; return; }
    const target = el.closest('label')?.control;
    if (target && !target.contains(el)) { target.focus(); target.click(); }
  }
  // `details` says when it opens and closes; a burst is told once.
  const toggling = new WeakMap();
  const toggled = (el, was) => {
    if (toggling.has(el)) return;
    toggling.set(el, was);
    setTimeout(() => {
      toggling.delete(el);
      const now = el.hasAttribute('open');
      if (now === was) return;
      const event = new Event('toggle');
      define(event, 'oldState', was ? 'open' : 'closed');
      define(event, 'newState', now ? 'open' : 'closed');
      el.dispatchEvent(event);
    });
  };
  property('open', is('details'), el => el.hasAttribute('open'), (el, on) => {
    toggled(el, el.hasAttribute('open'));
    el.toggleAttribute('open', !!on);
  });

  // ---- Tables ----
  const isTable = is('table'), isSection = is('thead tbody tfoot'), isRow = is('tr');
  const kids = (el, tags) => [...el.children].filter(is(tags));
  const rowsOf = el => isTable(el) ? [...kids(el, 'thead').flatMap(rowsOf),
    ...[...el.children].flatMap(kid => isRow(kid) ? [kid] : kid.localName === 'tbody' ? rowsOf(kid) : []), ...kids(el, 'tfoot').flatMap(rowsOf)] : kids(el, 'tr');
  const listed = list => { list.item = i => list[i] ?? null; return list; };
  property('rows', is('table thead tbody tfoot textarea'), el => el.localName !== 'textarea' ? listed(rowsOf(el))
    : parseInt(el.getAttribute('rows'), 10) || 2, (el, n) => { if (el.localName === 'textarea') el.setAttribute('rows', n); });
  property('tBodies', isTable, el => listed(kids(el, 'tbody')));
  property('cells', isRow, el => listed(kids(el, 'td th')));
  property('cellIndex', is('td th'), el => isRow(el.parentElement ?? {}) ? el.parentElement.cells.indexOf(el) : -1);
  property('rowIndex', isRow, el => el.closest('table')?.rows.indexOf(el) ?? -1);
  property('sectionRowIndex', isRow, el => el.parentElement?.rows?.indexOf(el) ?? -1);
  const at = (list, i, most) => {
    if (i < -1 || i > most) throw new DOMException('No such position', 'IndexSizeError');
    return list[i] ?? null;
  };
  method('insertRow', el => isTable(el) || isSection(el), (el, i = -1) => {
    const list = el.rows, before = at(list, i, list.length), row = document.createElement('tr');
    if (before) before.before(row);
    else if (isSection(el)) el.append(row);
    else if (list.length) list.at(-1).after(row);
    else {
      let body = el.tBodies.at(-1);
      if (!body) { body = document.createElement('tbody'); el.append(body); }
      body.append(row);
    }
    return row;
  });
  method('deleteRow', el => isTable(el) || isSection(el), (el, i) => {
    const list = el.rows;
    at(list, i, list.length - 1);
    list.at(i)?.remove();
  });
  method('insertCell', isRow, (row, i = -1) => {
    const list = row.cells, cell = document.createElement('td');
    row.insertBefore(cell, at(list, i, list.length));
    return cell;
  });
  method('deleteCell', isRow, (row, i) => { const list = row.cells; at(list, i, list.length - 1); list.at(i)?.remove(); });
  for (const [name, tag, method_] of [['caption', 'caption', 'Caption'], ['tHead', 'thead', 'THead'], ['tFoot', 'tfoot', 'TFoot']]) {
    property(name, isTable, el => kids(el, tag)[0] ?? null, (el, made) => { el[name]?.remove(); if (made) place(el, made, tag); });
    method('create' + method_, isTable, el => {
      if (el[name]) return el[name];
      const made = document.createElement(tag);
      place(el, made, tag);
      return made;
    });
    method('delete' + method_, isTable, el => { el[name]?.remove(); });
  }
  function place(table, made, tag) {
    if (tag === 'caption') table.prepend(made);
    else if (tag === 'tfoot') table.append(made);
    else table.insertBefore(made, [...table.children].find(kid => !is('caption colgroup')(kid)) ?? null);
  }
  method('createTBody', isTable, el => {
    const made = document.createElement('tbody'), last = el.tBodies.at(-1);
    if (last) last.after(made); else el.append(made);
    return made;
  });

  // ---- Attributes under another name ----
  const link = is('a area'), string = proto.toString;
  define(proto, 'toString', function toString() { return link(this) ? this.href : string.call(this); });
  // Seen unless it, or something it is in, is not drawn.
  define(Element.prototype, 'checkVisibility', function checkVisibility(options) {
    if (!this.isConnected) return false;
    for (let el = this; el; el = el.parentElement) if (getComputedStyle(el).display === 'none') return false;
    return !((options?.visibilityProperty || options?.checkVisibilityCSS) && /^(hidden|collapse)$/.test(getComputedStyle(this).visibility));
  });
  attribute('srcset', is('img source'));
  attribute('decoding', is('img'));
  attribute('srcdoc allow', is('iframe'));
  attribute('httpEquiv', is('meta'), {httpEquiv: 'http-equiv'});
  attribute('as', is('link'));
  attribute('accept', isInput);
  attribute('dateTime', is('time ins del'));
  attribute('cite', is('blockquote q ins del'));
  attribute('scope abbr headers', is('td th'));
  attribute('nonce enterKeyHint autocapitalize', any);
  flag('noModule', is('script'));
  flag('autofocus', any);
  flag('default', is('track'));
  // Media and images measure in numbers.
  property('width height', is('img video iframe embed'), (el, name) => {
    const raw = el.getAttribute(name);
    return el.localName === 'iframe' ? raw ?? '' : parseInt(raw ?? '', 10) || 0;
  }, (el, value, name) => el.setAttribute(name, value));
  const tokens = (el, name, supported) => {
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
      toggle(token, force) { const on = force ?? !read().includes(token); on ? this.add(token) : this.remove(token); return on; },
      supports: token => supported.includes(String(token).toLowerCase()),
      forEach: (fn, receiver) => read().forEach(fn, receiver),
      toString: () => el.getAttribute(name) ?? '',
      [Symbol.iterator]: () => read()[Symbol.iterator](),
    };
  };
  property('relList', is('a area link form'), el => tokens(el, 'rel', el.localName === 'link'
    ? ['stylesheet', 'preload', 'modulepreload', 'icon', 'alternate', 'canonical', 'prefetch', 'preconnect', 'dns-prefetch', 'manifest'] : ['noopener', 'noreferrer', 'opener']),
    (el, value) => el.setAttribute('rel', value));
  property('sandbox', is('iframe'), el => tokens(el, 'sandbox', ['allow-scripts', 'allow-same-origin', 'allow-forms', 'allow-popups', 'allow-modals']),
    (el, value) => el.setAttribute('sandbox', value));
  for (const name of `Atomic AutoComplete Busy Checked ColCount ColIndex ColSpan Current Description Disabled Expanded HasPopup Hidden
    Invalid KeyShortcuts Label Level Live Modal MultiLine MultiSelectable Orientation Placeholder PosInSet Pressed ReadOnly Required
    RoleDescription RowCount RowIndex RowSpan Selected SetSize Sort ValueMax ValueMin ValueNow ValueText`.split(/\s+/)) {
    const spelt = 'aria-' + name.toLowerCase();
    Object.defineProperty(Element.prototype, 'aria' + name, {configurable: true, enumerable: true,
      get() { return this.getAttribute(spelt); },
      set(value) { if (value == null) this.removeAttribute(spelt); else this.setAttribute(spelt, value); }});
  }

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
  property('complete', is('img'), () => true);
  property('currentSrc', is('img audio video'), el => el.src);
  method('decode', is('img'), async () => {});
  const isMedia = is('audio video');
  for (const [name, value] of Object.entries({paused: true, ended: false, seeking: false, duration: NaN, readyState: 0, networkState: 0, error: null}))
    property(name, isMedia, () => value);
  for (const [name, value] of Object.entries({currentTime: 0, volume: 1, playbackRate: 1, defaultPlaybackRate: 1})) {
    const kept = new WeakMap();
    property(name, isMedia, el => kept.get(el) ?? value, (el, to) => { kept.set(el, Number(to)); });
  }
  // The tracks of the markup, which are off and so have no cues to show.
  const tracks = new WeakMap();
  const textTrack = el => {
    if (!tracks.has(el)) tracks.set(el, Object.assign(new EventTarget(), {kind: el.getAttribute('kind') ?? 'subtitles', label: el.getAttribute('label') ?? '',
      language: el.getAttribute('srclang') ?? '', id: el.id, mode: 'disabled', cues: null, activeCues: null, oncuechange: null}));
    return tracks.get(el);
  };
  property('track', is('track'), textTrack);
  property('textTracks', isMedia, el => {
    const list = [...el.querySelectorAll('track')].map(textTrack);
    return Object.assign(list, {getTrackById: id => list.find(track => track.id === id) ?? null, addEventListener() {}, removeEventListener() {}});
  });
  method('canPlayType', isMedia, () => '');
  method('play', isMedia, async () => { throw new DOMException('Nothing here plays media', 'NotSupportedError'); });
  method('pause', isMedia, () => {});
  method('load', isMedia, () => {});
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
  const assigned = (slot, options) => {
    const host = slot.getRootNode().host;
    const name = slot.getAttribute('name') ?? '';
    const found = [...host?.childNodes ?? []].filter(node => node.nodeType === 1 ? (node.getAttribute('slot') ?? '') === name : node.nodeType === 3 && !name);
    return found.length || !options?.flatten ? found : [...slot.childNodes];
  };
  method('assignedNodes', is('slot'), assigned);
  method('assignedElements', is('slot'), (slot, options) => assigned(slot, options).filter(node => node.nodeType === 1));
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
  // The rest of the `on*` properties, as listeners.
  const handlers = new WeakMap();
  for (const kind of `pointerdown pointerup pointermove pointerover pointerout pointerenter pointerleave pointercancel transitionstart
    transitionend animationstart animationend animationiteration beforeinput selectionchange slotchange cancel canplay play pause ended
    playing timeupdate loadeddata loadedmetadata volumechange`.split(/\s+/)) {
    const name = 'on' + kind;
    const both = {configurable: true, enumerable: true,
      get() { return handlers.get(this ?? globalThis)?.[kind] ?? null; },
      set(fn) {
        const on = this ?? globalThis;
        if (!handlers.has(on)) handlers.set(on, {});
        const kept = handlers.get(on);
        if (kept[kind]) on.removeEventListener(kind, kept[kind]);
        kept[kind] = typeof fn === 'function' ? fn : null;
        if (kept[kind]) on.addEventListener(kind, fn);
      }};
    for (const target of [proto, document, globalThis]) Object.defineProperty(target, name, both);
  }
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

  return {report, rejected, field, item, linked};
})
