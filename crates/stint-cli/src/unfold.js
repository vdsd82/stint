// Lay out a page that scrolls inside one of its elements, as many apps do,
// as one that scrolls itself, for a picture of all of it. Returns what puts
// it back. `rough` is set where the layout is Stint's own, which finds no
// height for some panels that share a column.
const root = document.documentElement, changed = new Map();
const open = (el, styles) => {
  if (!changed.has(el)) changed.set(el, el.getAttribute('style'));
  for (const [name, value] of Object.entries(styles)) el.style.setProperty(name, value, 'important');
};
// The panel that has the most of the window, if that is most of it and hides
// something. A long page may well have scrolling boxes: those stay.
const panel = () => {
  if (root.scrollHeight > innerHeight * 1.5) return null;
  let found = null, most = 0;
  for (const el of document.querySelectorAll('body, body *')) {
    const width = el.clientWidth;
    const height = el.clientHeight || (rough && el.parentElement.clientHeight) || 0;
    if (width * 2 < innerWidth || height * 2 < innerHeight || width * height <= most) continue;
    if (el.scrollHeight <= height + 1 || changed.has(el) || el.localName === 'textarea') continue;
    const scrolls = getComputedStyle(el).overflowY;
    if (!/auto|scroll|overlay/.test(scrolls) && !(el === document.body && scrolls === 'hidden')) continue;
    found = el;
    most = width * height;
  }
  return found;
};
for (let depth = 0, el; depth < 4 && (el = panel()); depth++) {
  for (; el; el = el.parentElement) {
    const {position} = getComputedStyle(el);
    open(el, {height: 'auto', 'max-height': 'none', overflow: 'visible', 'overflow-y': 'visible', 'flex-basis': 'auto', 'flex-shrink': '0',
      ...(position === 'absolute' || position === 'fixed' ? {position: 'relative', inset: 'auto'} : {})});
  }
}
return () => {
  for (const [el, style] of changed) style === null ? el.removeAttribute('style') : el.setAttribute('style', style);
};
