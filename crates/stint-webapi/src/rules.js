// The rules of a style sheet as objects. A sheet keeps each as its text; one
// becomes what it is here when a page first asks it for more than that.
(kit => {
  'use strict';
  const {shared} = kit;
  const upgraded = new WeakSet();
  const abstract = name => { throw new TypeError(`Failed to construct '${name}': Illegal constructor`); };
  const parts = new WeakMap();
  const of = rule => parts.get(rule);
  const list = (rules, name = 'CSSRuleList') => Object.defineProperties(rules, {item: {value: i => rules[i] ?? null, configurable: true, writable: true}, [Symbol.toStringTag]: {value: name, configurable: true}});

  // The text up to the block, and what is in the block.
  function open(text) {
    const at = shared.sheets.braceOf(text);
    return at < 0 ? [text.trim().replace(/;$/, ''), null] : [text.slice(0, at).trim(), text.slice(at + 1, text.lastIndexOf('}')).trim()];
  }
  // The declarations of a block are those of an element nobody sees.
  const holder = text => {
    const el = document.createElement('p');
    el.setAttribute('style', text);
    return el;
  };

  class CSSRule {
    constructor() { abstract(new.target.name); }
    get cssText() { return of(this).text(); }
    set cssText(_) {}
    get type() { return 0; }
    get parentStyleSheet() { return of(this).sheet; }
    get parentRule() { return of(this).parent; }
  }
  ['UNKNOWN', 'STYLE', 'CHARSET', 'IMPORT', 'MEDIA', 'FONT_FACE', 'PAGE', 'KEYFRAMES', 'KEYFRAME', , 'NAMESPACE', 'COUNTER_STYLE', 'SUPPORTS'].forEach((name, value) => {
    for (const on of [CSSRule, CSSRule.prototype]) Object.defineProperty(on, name + '_RULE', {value, enumerable: true});
  });
  const styled = {
    get() { shared.sheets.touched(this); return of(this).el.style; },
    set(value) { shared.sheets.touched(this); of(this).el.setAttribute('style', value); }, configurable: true, enumerable: true,
  };
  // A rule with others in it.
  const nested = {
    cssRules: {get() { return of(this).rules; }, configurable: true, enumerable: true},
    insertRule: {value: function insertRule(text, index = 0) {
      const {rules, sheet} = of(this);
      if (index < 0 || index > rules.length) throw new DOMException('Index out of range', 'IndexSizeError');
      shared.sheets.touched(this);
      rules.splice(index, 0, shared.sheets.rule(String(text), sheet, this));
      return index;
    }, configurable: true, writable: true, enumerable: true},
    deleteRule: {value: function deleteRule(index) {
      const {rules} = of(this);
      if (index < 0 || index >= rules.length) throw new DOMException('Index out of range', 'IndexSizeError');
      shared.sheets.touched(this);
      rules.splice(index, 1);
    }, configurable: true, writable: true, enumerable: true},
  };
  class CSSGroupingRule extends CSSRule {}
  Object.defineProperties(CSSGroupingRule.prototype, nested);
  class CSSStyleRule extends CSSGroupingRule {
    get type() { return 1; }
    get selectorText() { return of(this).head; }
    set selectorText(text) {
      try { document.createDocumentFragment().querySelector(String(text)); } catch { return; }
      shared.sheets.touched(this);
      of(this).head = String(text);
    }
  }
  class CSSConditionRule extends CSSGroupingRule {
    get conditionText() { return of(this).media?.mediaText ?? of(this).head.replace(/^@[\w-]+\s*/, ''); }
  }
  class CSSMediaRule extends CSSConditionRule { get type() { return 4; } get media() { return of(this).media; } }
  class CSSSupportsRule extends CSSConditionRule { get type() { return 12; } }
  class CSSContainerRule extends CSSConditionRule {
    get containerName() { return /^([\w-]+)\s*\(/.exec(this.conditionText)?.[1] ?? ''; }
    get containerQuery() { return this.conditionText.slice(this.containerName.length).trim(); }
  }
  class CSSLayerBlockRule extends CSSGroupingRule { get name() { return of(this).head.replace(/^@layer\s*/i, ''); } }
  class CSSImportRule extends CSSRule {
    get type() { return 3; }
    get href() { return /^@import\s+(?:url\(\s*)?(["']?)(.*?)\1\s*(?:\)|\s|$)/i.exec(of(this).head)?.[2] ?? ''; }
    get media() { return of(this).media; }
    get styleSheet() { return null; }
  }
  class CSSFontFaceRule extends CSSRule { get type() { return 5; } }
  class CSSPageRule extends CSSGroupingRule { get type() { return 6; } get selectorText() { return of(this).head.replace(/^@page\s*/i, ''); } }
  class CSSNamespaceRule extends CSSRule {
    get type() { return 10; }
    get prefix() { return /^@namespace\s+([\w-]+)\s+(?:url\(|["'])/i.exec(of(this).head)?.[1] ?? ''; }
    get namespaceURI() { return /(?:url\(\s*["']?|["'])(.*?)["')\s]/.exec(of(this).head)?.[1] ?? ''; }
  }
  class CSSKeyframeRule extends CSSRule {
    get type() { return 8; }
    get keyText() { return of(this).head.replace(/\bfrom\b/gi, '0%').replace(/\bto\b/gi, '100%'); }
    set keyText(text) { shared.sheets.touched(this); of(this).head = String(text); }
  }
  class CSSKeyframesRule extends CSSRule {
    get type() { return 7; }
    get name() { return of(this).head.replace(/^@[\w-]+\s*/, '').replace(/^(["'])(.*)\1$/, '$2'); }
    set name(name) { shared.sheets.touched(this); of(this).head = '@keyframes ' + name; }
    get cssRules() { return of(this).rules; }
    get length() { return of(this).rules.length; }
    appendRule(text) { shared.sheets.touched(this); of(this).rules.push(shared.sheets.rule(String(text), of(this).sheet, this)); }
    #at(key) { key = String(key).trim().replace(/^from$/i, '0%').replace(/^to$/i, '100%'); return of(this).rules.findLastIndex(rule => rule.keyText === key); }
    deleteRule(key) { const at = this.#at(key); if (at >= 0) { shared.sheets.touched(this); of(this).rules.splice(at, 1); } }
    findRule(key) { return of(this).rules[this.#at(key)] ?? null; }
  }
  for (const made of [CSSStyleRule, CSSFontFaceRule, CSSPageRule, CSSKeyframeRule]) Object.defineProperty(made.prototype, 'style', styled);
  class MediaList { constructor() { abstract('MediaList'); } }
  class CSSRuleList { constructor() { abstract('CSSRuleList'); } }
  Object.defineProperty(CSSRuleList, Symbol.hasInstance, {value: value => Array.isArray(value) && value[Symbol.toStringTag] === 'CSSRuleList'});
  class StyleSheet { constructor() { abstract('StyleSheet'); } }
  Object.setPrototypeOf(CSSStyleSheet, StyleSheet);
  Object.setPrototypeOf(CSSStyleSheet.prototype, StyleSheet.prototype);
  function mediaOf(text, rule) {
    const read = text => text.split(',').map(one => one.trim().replace(/\s+/g, ' ').replace(/\s*:\s*/g, ': ')).filter(Boolean);
    let queries = read(text);
    const change = to => { queries = to; if (rule) shared.sheets.touched(rule); };
    const media = Object.create(MediaList.prototype);
    return new Proxy(Object.defineProperties(media, {
      mediaText: {get: () => queries.join(', '), set: text => change(read(String(text))), enumerable: true},
      length: {get: () => queries.length, enumerable: true},
      item: {value: i => queries[i] ?? null},
      appendMedium: {value: medium => { const [one] = read(String(medium)); if (one && !queries.includes(one)) change([...queries, one]); }},
      deleteMedium: {value: medium => {
        const [one] = read(String(medium));
        if (!queries.includes(one)) throw new DOMException(`Failed to delete '${medium}'.`, 'NotFoundError');
        change(queries.filter(other => other !== one));
      }},
      toString: {value: () => queries.join(', ')},
      [Symbol.iterator]: {value: () => queries[Symbol.iterator]()},
    }), {get: (media, key) => typeof key === 'string' && /^\d+$/.test(key) ? queries[key] : media[key]});
  }

  // Make a rule what its text says it is.
  function upgrade(rule) {
    if (upgraded.has(rule)) return rule;
    upgraded.add(rule);
    const {text, sheet, parent} = shared.sheets.raw(rule);
    let [head, body] = open(text);
    const kind = /^@(?:-\w+-)?([\w-]+)/.exec(head)?.[1].toLowerCase();
    const Class = !kind ? parent instanceof CSSKeyframesRule ? CSSKeyframeRule : CSSStyleRule
      : ({media: CSSMediaRule, supports: CSSSupportsRule, container: CSSContainerRule, import: CSSImportRule, 'font-face': CSSFontFaceRule,
        page: CSSPageRule, keyframes: CSSKeyframesRule, namespace: CSSNamespaceRule, layer: body === null ? CSSRule : CSSLayerBlockRule})[kind] ?? CSSRule;
    const own = {head, sheet, parent, rules: list([]), el: null, media: null, text: () => text};
    parts.set(rule, own);
    delete rule.cssText;
    Object.setPrototypeOf(rule, Class.prototype);
    const indent = rules => rules.map(rule => '  ' + rule.cssText).join('\n');
    if (Class.prototype instanceof CSSGroupingRule || Class === CSSKeyframesRule) {
      const plain = Class === CSSStyleRule || Class === CSSPageRule;
      // Rules may stand among the declarations of another.
      const inner = [];
      let plainly = '';
      for (const [piece, block] of shared.sheets.split(body ?? '')) if (block) inner.push(piece); else plainly += piece + ';';
      own.rules.push(...inner.map(text => shared.sheets.rule(text, sheet, rule)));
      if (plain) own.el = holder(plainly);
      if (Class === CSSMediaRule) own.media = mediaOf(head.replace(/^@media\s*/i, ''), rule);
      own.text = plain ? () => {
        const said = own.el.style.cssText;
        return own.rules.length ? `${own.head} {${said ? `\n  ${said}` : ''}\n${indent(own.rules)}\n}` : `${own.head} { ${said ? said + ' ' : ''}}`;
      } : () => `${own.media ? '@media ' + own.media.mediaText : own.head} {\n${indent(own.rules)}\n}`;
    } else if (Class === CSSKeyframeRule || Class === CSSFontFaceRule) {
      own.el = holder(body ?? '');
      own.text = () => `${Class === CSSKeyframeRule ? rule.keyText : own.head} { ${own.el.style.cssText} }`;
    } else if (Class === CSSImportRule) {
      own.media = mediaOf(head.replace(/^@import\s+(url\([^)]*\)|"[^"]*"|'[^']*')\s*/i, ''));
      own.text = () => `@import url("${rule.href}")${own.media.length ? ' ' + own.media.mediaText : ''};`;
    }
    return rule;
  }

  const all = {CSSRule, CSSRuleList, CSSStyleRule, CSSGroupingRule, CSSConditionRule, CSSMediaRule, CSSSupportsRule, CSSImportRule, CSSFontFaceRule,
    CSSKeyframesRule, CSSKeyframeRule, CSSLayerBlockRule, CSSContainerRule, CSSPageRule, CSSNamespaceRule, MediaList, StyleSheet};
  for (const [name, made] of Object.entries(all)) {
    Object.defineProperty(made.prototype, Symbol.toStringTag, {value: name, configurable: true});
    // One nobody has asked anything of yet does not say what it is.
    if (made === CSSRule || made.prototype instanceof CSSRule) Object.defineProperty(made, Symbol.hasInstance, {value: rule => {
      if (rule === null || typeof rule !== 'object') return false;
      if (shared.sheets.raw(rule)) upgrade(rule);
      return made.prototype.isPrototypeOf(rule);
    }});
  }
  return {...all, upgrade, list, mediaOf};
})
