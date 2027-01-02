// What form controls, tables and media elements have of their own, and what
// a browser does after a click. `members.js` has the names of all this, and
// runs this the first time a script uses one: `proto` stands in for the
// prototype, with what the native side has under those names.
((proto, helpers) => {
  'use strict';
  const {define, is, over, isElement, emit, property, method, attribute, flag, count, URL, contexts} = helpers;

  const isForm = is('form'), isInput = is('input'), isText = is('input textarea'), isSelect = is('select');
  const isControl = is('button fieldset input object output select textarea');
  const kind = el => isInput(el) ? el.type : el.localName;
  const ticks = el => isInput(el) && (el.type === 'checkbox' || el.type === 'radio');
  const submits = el => is('button input')(el) && (el.type === 'submit' || el.type === 'image');
  const off = el => is('button fieldset input optgroup option select textarea')(el)
    && (el.hasAttribute('disabled') || !!el.parentElement?.closest('fieldset[disabled]'));
  const group = el => [...el.getRootNode().querySelectorAll('input[type=radio]')]
    .filter(other => other.getAttribute('name') === el.getAttribute('name') && other.form === el.form);

  // ---- Fields and forms ----
  const named = (el, name) => el.id === name || el.getAttribute('name') === name;
  // The fields that share a name, which radio buttons answer as one.
  const sharing = fields => Object.defineProperties(fields, {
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
    const list = [...form.getRootNode().querySelectorAll('*')]
      .filter(el => (isControl(el) && el.type !== 'image' || helpers.associated.has(el)) && formOf(el) === form);
    list.item = i => list[i] ?? null;
    list.namedItem = name => {
      const found = list.filter(el => named(el, String(name)));
      return found.length > 1 ? sharing(found) : found[0] ?? null;
    };
    for (const el of list) for (const name of [el.id, el.getAttribute('name')])
      if (name && !(name in list)) Object.defineProperty(list, name, {get: () => list.namedItem(name), configurable: true});
    return Object.defineProperty(list, Symbol.toStringTag, {value: 'HTMLFormControlsCollection'});
  }, () => {});
  const selectedFiles = new WeakMap();
  property('files', isInput, el => {
    if (el.type !== 'file') return null;
    if (!selectedFiles.has(el)) selectedFiles.set(el, new DataTransfer().files);
    return selectedFiles.get(el);
  }, (el, files) => {
    if (files == null || el.type !== 'file') return;
    if (!(files instanceof FileList)) throw new TypeError('Expected a FileList');
    selectedFiles.set(el, files);
  });
  const optionsIn = el => [...el.querySelectorAll('option')];
  property('selectedOptions', isSelect, el => optionsIn(el).filter(option => option.selected), () => {});
  property('selectedIndex', isSelect, el => optionsIn(el).findIndex(option => option.selected),
    (el, at) => { optionsIn(el).forEach((option, i) => { option.selected = i === +at; }); });
  property('index', is('option'), el => Math.max(0, optionsIn(el.closest('select') ?? el).indexOf(el)), () => {});
  property('text', is('a option script title'),
    el => el.localName === 'option' ? el.textContent.trim().replace(/\s+/g, ' ') : el.textContent,
    (el, text) => { el.textContent = text; });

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
    if (helpers.associated.has(el)) return helpers.associated.get(el).internals.checkValidity();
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
  const focused = el => { if (active) helpers.mark(active, 'focus', false); active = el; if (el) helpers.mark(el, 'focus', true); };
  define(proto, 'focus', over(proto.focus, (el, _, was) => {
    const before = current();
    if (!isElement(el)) return was();
    if (before === el || !el.isConnected || !focusable(el)) return;
    focused(null);
    if (before) focusEvent(before, 'blur', el);
    focused(el);
    focusEvent(el, 'focus', before);
  }));
  define(proto, 'blur', over(proto.blur, (el, _, was) => {
    if (!isElement(el)) return was();
    if (current() === el) { focused(null); focusEvent(el, 'blur', null); }
  }));
  const submit = (form, submitter) => {
    if (!form.isConnected) return;
    if (!form.hasAttribute('novalidate') && !submitter?.hasAttribute('formnovalidate') && !check(form)) return;
    const event = new SubmitEvent('submit', {bubbles: true, cancelable: true, submitter});
    if (form.dispatchEvent(event)) send(form, submitter);
  };
  // The page is left for what answers the form, as it is for a new address.
  const send = (form, submitter) => {
    const ask = name => submitter?.getAttribute('form' + name) ?? form.getAttribute(name) ?? '';
    const how = ask('method').toLowerCase(), target = ask('target');
    if (how === 'dialog') { form.closest('dialog')?.close(submitter?.getAttribute('value') ?? undefined); return; }
    // What is for another window, or for a frame, does not take this page's place.
    if (target && !/^_self$/i.test(target) && !(/^_(top|parent)$/i.test(target) && window === window.top)) return;
    const url = URL.parse(ask('action') || document.URL, document.baseURI || document.URL);
    if (!url || !/^https?:$/.test(url.protocol)) return;
    const data = new FormData(form, submitter ?? undefined);
    const encoded = () => new URLSearchParams([...data].map(([name, value]) =>
      [name, (value instanceof File ? value.name : value).replace(/\r\n?|\n/g, '\r\n')])).toString();
    if (how !== 'post') {
      url.search = encoded();
      helpers.leave(url.href, true);
    } else if (ask('enctype').toLowerCase() === 'multipart/form-data') {
      const {mime, base64} = data.__stintMultipart();
      helpers.leave(url.href, true, mime, base64);
    } else helpers.leave(url.href, true, 'application/x-www-form-urlencoded', btoa(encoded()));
  };
  method('submit', isForm, form => { if (form.isConnected) send(form); });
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
      if (off(control)) return;
      if (control.hasAttribute('popovertarget') && /^(button|reset|submit|image)$/.test(control.type) && (!control.form || control.type === 'button') && helpers.makers.extras('invoke')(control)) return;
      if (!control.form) return;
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
      el.dispatchEvent(new ToggleEvent('toggle', {oldState: was ? 'open' : 'closed', newState: now ? 'open' : 'closed'}));
    });
  };
  property('open', is('details dialog'), el => el.hasAttribute('open'), (el, on) => {
    if (el.localName === 'details') toggled(el, el.hasAttribute('open'));
    el.toggleAttribute('open', !!on);
  });

  // ---- Dialogs ----
  const isDialog = is('dialog');
  const returned = new WeakMap(), before = new WeakMap();
  property('returnValue', isDialog, el => returned.get(el) ?? '', (el, value) => { returned.set(el, String(value)); });
  const show = modal => el => {
    if (el.hasAttribute('open')) {
      if (modal) throw new DOMException('The dialog is already open', 'InvalidStateError');
      return;
    }
    if (modal && !el.isConnected) throw new DOMException('The dialog is not in a document', 'InvalidStateError');
    if (!el.dispatchEvent(new ToggleEvent('beforetoggle', {cancelable: true, oldState: 'closed', newState: 'open'})) || el.hasAttribute('open')) return;
    before.set(el, current());
    el.setAttribute('open', '');
    if (modal) helpers.mark(el, 'modal', true);
    helpers.makers.extras('toggled')(el, 'closed', 'open');
    // What asks for the focus has it, or else the first that can.
    const inside = [...el.querySelectorAll('*')].filter(focusable);
    const first = el.hasAttribute('autofocus') ? el : inside.find(one => one.hasAttribute('autofocus')) ?? inside[0] ?? el;
    first.focus();
    if (current() !== first) { active?.blur(); focused(el); }
  };
  method('show', isDialog, show(false));
  method('showModal', isDialog, show(true));
  const close = (el, result) => {
    if (!el.hasAttribute('open')) return;
    el.dispatchEvent(new ToggleEvent('beforetoggle', {oldState: 'open', newState: 'closed'}));
    el.removeAttribute('open');
    helpers.mark(el, 'modal', false);
    helpers.makers.extras('toggled')(el, 'open', 'closed');
    if (result !== undefined) returned.set(el, String(result));
    const last = before.get(el);
    before.delete(el);
    if (last?.isConnected) last.focus(); else if (el.contains(current())) focused(null);
    setTimeout(() => el.dispatchEvent(new Event('close')));
  };
  method('close', isDialog, close);
  method('requestClose', isDialog, (el, result) => {
    if (el.hasAttribute('open') && emit(el, 'cancel', {cancelable: true})) close(el, result);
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
  attribute('srcset', is('img source'));
  attribute('decoding', is('img'));
  attribute('srcdoc allow', is('iframe'));
  attribute('httpEquiv', is('meta'), {httpEquiv: 'http-equiv'});
  attribute('as', is('link'));
  attribute('accept', isInput);
  attribute('dateTime', is('time ins del'));
  attribute('cite', is('blockquote q ins del'));
  attribute('scope abbr headers', is('td th'));
  flag('noModule', is('script'));
  flag('default', is('track'));
  // Media and images measure in numbers.
  for (const [name, most] of [['width', 300], ['height', 150]]) property(name, is('canvas'), el => {
    const raw = el.getAttribute(name);
    return raw !== null && /^\d+$/.test(raw) ? Number(raw) : most;
  }, (el, value) => {
    el.setAttribute(name, String(Number(value) >>> 0));
    contexts.get(el)?.reset();
  });
  property('width height', is('img video iframe embed'), (el, name) => {
    const raw = el.getAttribute(name);
    if (el.localName === 'iframe') return raw ?? '';
    return parseInt(raw ?? '', 10) || (raw === null && el.localName === 'img' ? helpers.sizeOf(el)[name === 'width' ? 0 : 1] : 0);
  }, (el, value, name) => el.setAttribute(name, value));
  const {tokens} = helpers;
  property('relList', is('a area link form'), el => tokens(el, 'rel', el.localName === 'link'
    ? ['stylesheet', 'preload', 'modulepreload', 'icon', 'alternate', 'canonical', 'prefetch', 'preconnect', 'dns-prefetch', 'manifest'] : ['noopener', 'noreferrer', 'opener']),
    (el, value) => el.setAttribute('rel', value));
  property('sandbox', is('iframe'), el => tokens(el, 'sandbox', ['allow-scripts', 'allow-same-origin', 'allow-forms', 'allow-popups', 'allow-modals']),
    (el, value) => el.setAttribute('sandbox', value));
  property('naturalWidth naturalHeight', is('img'), (el, name) => helpers.sizeOf(el)[name === 'naturalWidth' ? 0 : 1]);
  flag('isMap', is('img'));
  property('sheet', is('style link'), el => el.localName === 'style' ? helpers.sheets.of(el) : null, () => {});
  // What HTML had before style sheets, which mail and old pages still use.
  attribute('align', is('caption col colgroup div embed h1 h2 h3 h4 h5 h6 hr iframe img input legend object p table tbody td tfoot th thead tr'));
  attribute('border', is('table img object'));
  attribute('cellPadding cellSpacing frame rules summary', is('table'));
  attribute('bgColor', is('body table td th tr'));
  attribute('vAlign', is('col colgroup tbody td tfoot th thead tr'));
  flag('noWrap', is('td th'));
  attribute('axis', is('td th'));
  attribute('link vLink aLink background', is('body'));
  attribute('text', is('body'));
  attribute('face', is('font'));
  attribute('color', is('font hr'));
  attribute('size', is('font hr'));
  flag('noShade', is('hr'));
  attribute('clear', is('br'));
  flag('compact', is('dir dl menu ol ul'));
  attribute('hreflang', is('a link'));
  attribute('ping', is('a area'));
  attribute('coords shape', is('a area'));
  attribute('charset', is('a link script meta'));
  attribute('rev', is('a link'));
  attribute('frameBorder scrolling marginWidth marginHeight', is('iframe frame'));
  attribute('longDesc', is('iframe frame img'));
  flag('allowFullscreen', is('iframe'));
  attribute('fetchPriority', is('iframe img link script'));
  attribute('data', is('object'));
  attribute('dirName', is('input textarea'));
  attribute('capture', isInput);
  attribute('imageSrcset imageSizes', is('link'));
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
  const HAVE = ['HAVE_NOTHING', 'HAVE_METADATA', 'HAVE_CURRENT_DATA', 'HAVE_FUTURE_DATA', 'HAVE_ENOUGH_DATA'];
  HAVE.forEach((name, i) => property(name, isMedia, () => i));
  ['NETWORK_EMPTY', 'NETWORK_IDLE', 'NETWORK_LOADING', 'NETWORK_NO_SOURCE'].forEach((name, i) => property(name, isMedia, () => i));
  property('buffered played seekable', isMedia, () => helpers.makers.extras('ranges')());
  property('defaultMuted', isMedia, el => el.hasAttribute('muted'), (el, on) => { el.toggleAttribute('muted', !!on); });
  property('videoWidth videoHeight', is('video'), () => 0);
  flag('disablePictureInPicture', is('video'));
  method('requestPictureInPicture', is('video'), async () => { throw new DOMException('Metadata for the video element are not loaded yet', 'InvalidStateError'); });
  method('addTextTrack', isMedia, (el, kind, label = '', language = '') => {
    const track = document.createElement('track');
    track.setAttribute('kind', kind);
    track.setAttribute('label', label);
    track.setAttribute('srclang', language);
    return textTrack(track);
  });
  method('canPlayType', isMedia, () => '');
  method('play', isMedia, async () => { throw new DOMException('Nothing here plays media', 'NotSupportedError'); });
  method('pause', isMedia, () => {});
  method('load', isMedia, () => {});
  const assigned = (slot, options) => {
    const host = slot.getRootNode().host;
    const name = slot.getAttribute('name') ?? '';
    const found = [...host?.childNodes ?? []].filter(node => node.nodeType === 1 ? (node.getAttribute('slot') ?? '') === name : node.nodeType === 3 && !name);
    return found.length || !options?.flatten ? found : [...slot.childNodes];
  };
  method('assignedNodes', is('slot'), assigned);
  method('assignedElements', is('slot'), (slot, options) => assigned(slot, options).filter(node => node.nodeType === 1));

  return {field, item, current};
})
