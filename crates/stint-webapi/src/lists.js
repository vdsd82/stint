// Interfaces that tell one kind of list, node or entry from another. What a
// page is given says which it is by its `Symbol.toStringTag`; these are for
// `instanceof` and for pages that look at a prototype.
(kit => {
  'use strict';
  const abstract = (name, base, is) => {
    const made = {[name]: function () { throw new TypeError('Illegal constructor'); }}[name];
    if (base) Object.setPrototypeOf(made, base);
    made.prototype = Object.create(base?.prototype ?? Object.prototype, {
      constructor: {value: made, configurable: true, writable: true},
      [Symbol.toStringTag]: {value: name, configurable: true},
    });
    Object.defineProperty(made, Symbol.hasInstance, {value: is ?? (value => value !== null && typeof value === 'object' && value[Symbol.toStringTag] === name)});
    return made;
  };
  const readable = (made, ...names) => {
    for (const name of names) Object.defineProperty(made.prototype, name, {configurable: true, enumerable: true, get() { throw new TypeError('Illegal invocation'); }});
    return made;
  };
  // An entry is a plain object with the names of its interface.
  const entry = (name, ...names) => readable(abstract(name, null, value => value !== null && typeof value === 'object' && names.every(name => Object.hasOwn(value, name))), ...names);
  return {
    HTMLFormControlsCollection: abstract('HTMLFormControlsCollection', HTMLCollection),
    HTMLOptionsCollection: abstract('HTMLOptionsCollection', HTMLCollection),
    RadioNodeList: abstract('RadioNodeList', NodeList),
    XMLDocument: abstract('XMLDocument', Document),
    CDATASection: abstract('CDATASection', Text),
    PluginArray: abstract('PluginArray'),
    MimeTypeArray: abstract('MimeTypeArray'),
    Plugin: abstract('Plugin'),
    MimeType: abstract('MimeType'),
    IntersectionObserverEntry: entry('IntersectionObserverEntry', 'time', 'rootBounds', 'boundingClientRect', 'intersectionRect', 'isIntersecting', 'intersectionRatio', 'target'),
    ResizeObserverEntry: entry('ResizeObserverEntry', 'target', 'contentRect', 'borderBoxSize', 'contentBoxSize', 'devicePixelContentBoxSize'),
    ResizeObserverSize: entry('ResizeObserverSize', 'inlineSize', 'blockSize'),
  };
})
