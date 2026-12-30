// Points, matrices and rectangles as the Geometry Interfaces standard has
// them. A matrix is kept by its columns, sixteen numbers from `m11` on.
(kit => {
  'use strict';
  const {define} = kit;
  const number = (value, missing) => value === undefined ? missing : Number(value);

  let pointAt;
  class DOMPointReadOnly {
    #at;
    static { pointAt = point => point.#at; }
    constructor(x = 0, y = 0, z = 0, w = 1) { this.#at = [x, y, z, w].map(Number); }
    static fromPoint(from = {}) { return new this(number(from.x, 0), number(from.y, 0), number(from.z, 0), number(from.w, 1)); }
    matrixTransform(matrix) { return DOMMatrixReadOnly.fromMatrix(matrix).transformPoint(this); }
    toJSON() { const [x, y, z, w] = this.#at; return {x, y, z, w}; }
  }
  class DOMPoint extends DOMPointReadOnly {}
  ['x', 'y', 'z', 'w'].forEach((name, i) => {
    const get = function () { return pointAt(this)[i]; };
    Object.defineProperty(DOMPointReadOnly.prototype, name, {get, configurable: true, enumerable: true});
    Object.defineProperty(DOMPoint.prototype, name, {get, set(value) { pointAt(this)[i] = Number(value); }, configurable: true, enumerable: true});
  });

  const IDENTITY = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
  // `a` after `b`: a point goes through `b` first.
  const times = (a, b) => {
    const out = new Array(16);
    for (let column = 0; column < 4; column++) for (let row = 0; row < 4; row++)
      out[column * 4 + row] = a[row] * b[column * 4] + a[4 + row] * b[column * 4 + 1] + a[8 + row] * b[column * 4 + 2] + a[12 + row] * b[column * 4 + 3];
    return out;
  };
  const flat = ([a, b, c, d, e, f]) => [a, b, 0, 0, c, d, 0, 0, 0, 0, 1, 0, e, f, 0, 1];
  const moved = (x = 0, y = 0, z = 0) => [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, y, z, 1];
  const scaled = (x = 1, y = x, z = 1) => [x, 0, 0, 0, 0, y, 0, 0, 0, 0, z, 0, 0, 0, 0, 1];
  const radians = degrees => degrees * Math.PI / 180;
  const turned = (x, y, z, degrees) => {
    const length = Math.hypot(x, y, z);
    if (!length) return IDENTITY;
    x /= length; y /= length; z /= length;
    // Whole quarter turns come out whole.
    const quarter = degrees % 90 === 0 ? ((degrees / 90) % 4 + 4) % 4 : -1;
    const s = quarter < 0 ? Math.sin(radians(degrees)) : [0, 1, 0, -1][quarter], c = quarter < 0 ? Math.cos(radians(degrees)) : [1, 0, -1, 0][quarter], t = 1 - c;
    return [t * x * x + c, t * x * y + s * z, t * x * z - s * y, 0, t * x * y - s * z, t * y * y + c, t * y * z + s * x, 0,
      t * x * z + s * y, t * y * z - s * x, t * z * z + c, 0, 0, 0, 0, 1];
  };
  const skewed = (x, y) => [1, Math.tan(radians(y)), 0, 0, Math.tan(radians(x)), 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
  const inverted = m => {
    // Gauss and Jordan's, with the largest pivot of each column.
    const rows = [0, 1, 2, 3].map(row => [0, 1, 2, 3].map(column => m[column * 4 + row]).concat([0, 1, 2, 3].map(i => +(i === row))));
    for (let i = 0; i < 4; i++) {
      const best = [0, 1, 2, 3].slice(i).reduce((a, b) => Math.abs(rows[b][i]) > Math.abs(rows[a][i]) ? b : a, i);
      if (!rows[best][i]) return null;
      [rows[i], rows[best]] = [rows[best], rows[i]];
      const pivot = rows[i][i];
      rows[i] = rows[i].map(value => value / pivot);
      for (let j = 0; j < 4; j++) if (j !== i && rows[j][i]) { const by = rows[j][i]; rows[j] = rows[j].map((value, k) => value - by * rows[i][k]); }
    }
    const out = new Array(16);
    for (let row = 0; row < 4; row++) for (let column = 0; column < 4; column++) out[column * 4 + row] = rows[row][column + 4] + 0;
    return out;
  };

  const UNITS = {px: 1, cm: 96 / 2.54, mm: 96 / 25.4, q: 96 / 101.6, in: 96, pc: 16, pt: 96 / 72};
  const TURNS = {deg: 1, grad: .9, rad: 180 / Math.PI, turn: 360};
  const bad = text => new DOMException(`Failed to parse '${text}'.`, 'SyntaxError');
  // A CSS transform list. A matrix that needs three dimensions says so.
  function parse(text) {
    let matrix = IDENTITY, plane = true;
    const rest = text.trim();
    if (!rest || rest === 'none') return [matrix, plane];
    if (rest.replace(/([\w]+)\(([^()]*)\)\s*/g, '')) throw bad(text);
    for (const [, name, inside] of rest.matchAll(/(\w+)\(([^()]*)\)/g)) {
      const given = inside.split(/\s*,\s*|\s+/).filter(Boolean).map(part => {
        const [, value, unit] = /^([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)([a-z%]*)$/i.exec(part) ?? [];
        if (value === undefined) throw bad(text);
        return [Number(value), unit.toLowerCase()];
      });
      const plain = () => given.map(([value, unit]) => { if (unit) throw bad(text); return value; });
      const lengths = () => given.map(([value, unit]) => { if (unit ? !(unit in UNITS) : value) throw bad(text); return value * (UNITS[unit] ?? 1); });
      const angles = () => given.map(([value, unit]) => { if (unit ? !(unit in TURNS) : value) throw bad(text); return value * (TURNS[unit] ?? 1); });
      const of = name.toLowerCase();
      if (/3d$|z$|^rotate[xy]$|^perspective$/.test(of)) plane = false;
      matrix = times(matrix, of === 'matrix' && given.length === 6 ? flat(plain()) : of === 'matrix3d' && given.length === 16 ? plain()
        : of === 'translate' || of === 'translate3d' ? moved(...lengths()) : of === 'translatex' ? moved(lengths()[0]) : of === 'translatey' ? moved(0, lengths()[0]) : of === 'translatez' ? moved(0, 0, lengths()[0])
        : of === 'scale' || of === 'scale3d' ? scaled(...plain()) : of === 'scalex' ? scaled(plain()[0], 1) : of === 'scaley' ? scaled(1, plain()[0]) : of === 'scalez' ? scaled(1, 1, plain()[0])
        : of === 'rotate' || of === 'rotatez' ? turned(0, 0, 1, angles()[0]) : of === 'rotatex' ? turned(1, 0, 0, angles()[0]) : of === 'rotatey' ? turned(0, 1, 0, angles()[0])
        : of === 'skew' ? skewed(angles()[0], angles()[1] ?? 0) : of === 'skewx' ? skewed(angles()[0], 0) : of === 'skewy' ? skewed(0, angles()[0])
        : (() => { throw bad(text); })());
    }
    return [matrix, plane];
  }

  let valuesOf, write;
  class DOMMatrixReadOnly {
    #m;
    #plane;
    static {
      valuesOf = matrix => matrix.#m;
      write = (matrix, values, plane) => { matrix.#m = values; matrix.#plane = plane; return matrix; };
    }
    constructor(init) {
      this.#m = IDENTITY;
      this.#plane = true;
      if (init === undefined) return;
      if (typeof init === 'string') {
        if (typeof document === 'undefined') throw new TypeError('A worker cannot read a transform list');
        [this.#m, this.#plane] = parse(init);
        return;
      }
      const given = init instanceof DOMMatrixReadOnly ? [...init.#m] : Array.from(init, Number);
      if (given.length !== 6 && given.length !== 16) throw new TypeError('The sequence must contain 6 or 16 elements');
      this.#m = given.length === 6 ? flat(given) : given;
      this.#plane = init instanceof DOMMatrixReadOnly ? init.#plane : given.length === 6;
    }
    static fromMatrix(from = {}) {
      if (from instanceof DOMMatrixReadOnly) return new this(from);
      const values = [...IDENTITY];
      const old = {m11: 'a', m12: 'b', m21: 'c', m22: 'd', m41: 'e', m42: 'f'};
      let plane = from.is2D ?? true;
      NAMES.forEach((name, i) => {
        const value = from[name] ?? from[old[name]];
        if (value === undefined) return;
        values[i] = Number(value);
        if (!old[name] && values[i] !== IDENTITY[i]) plane = false;
      });
      if (from.is2D && !plane) throw new TypeError('The matrix is not two-dimensional');
      return write(new this(), values, plane);
    }
    static fromFloat32Array(array) { return new this(array); }
    static fromFloat64Array(array) { return new this(array); }
    get is2D() { return this.#plane; }
    get isIdentity() { return this.#m.every((value, i) => value === IDENTITY[i]); }
    #then(values, plane = true) { return write(new DOMMatrix(), times(this.#m, values), this.#plane && plane); }
    multiply(other) { other = DOMMatrixReadOnly.fromMatrix(other); return this.#then(other.#m, other.#plane); }
    translate(x = 0, y = 0, z = 0) { return this.#then(moved(+x, +y, +z), !z); }
    scale(x = 1, y = x, z = 1, ox = 0, oy = 0, oz = 0) {
      return this.#then(times(times(moved(+ox, +oy, +oz), scaled(+x, +y, +z)), moved(-ox, -oy, -oz)), z === 1 && !oz);
    }
    scaleNonUniform(x = 1, y = 1) { return this.scale(x, y); }
    scale3d(by = 1, ox = 0, oy = 0, oz = 0) { return this.scale(by, by, by, ox, oy, oz); }
    rotate(x = 0, y, z) {
      if (y === undefined && z === undefined) return this.#then(turned(0, 0, 1, +x));
      return this.#then(times(times(turned(0, 0, 1, +(z ?? 0)), turned(0, 1, 0, +(y ?? 0))), turned(1, 0, 0, +x)), !x && !y);
    }
    rotateFromVector(x = 0, y = 0) { return this.#then(turned(0, 0, 1, x || y ? Math.atan2(y, x) * 180 / Math.PI : 0)); }
    rotateAxisAngle(x = 0, y = 0, z = 0, angle = 0) { return this.#then(turned(+x, +y, +z, +angle), !x && !y); }
    skewX(x = 0) { return this.#then(skewed(+x, 0)); }
    skewY(y = 0) { return this.#then(skewed(0, +y)); }
    flipX() { return this.#then(scaled(-1, 1)); }
    flipY() { return this.#then(scaled(1, -1)); }
    inverse() {
      const values = inverted(this.#m);
      return write(new DOMMatrix(), values ?? new Array(16).fill(NaN), values !== null && this.#plane);
    }
    transformPoint(point = {}) {
      const {x = 0, y = 0, z = 0, w = 1} = point, m = this.#m;
      return new DOMPoint(...[0, 1, 2, 3].map(row => m[row] * x + m[4 + row] * y + m[8 + row] * z + m[12 + row] * w));
    }
    toFloat32Array() { return Float32Array.from(this.#m); }
    toFloat64Array() { return Float64Array.from(this.#m); }
    toString() {
      if (!this.#m.every(Number.isFinite)) throw new DOMException('The matrix has values that are not finite', 'InvalidStateError');
      const m = this.#m;
      return this.#plane ? `matrix(${[m[0], m[1], m[4], m[5], m[12], m[13]].join(', ')})` : `matrix3d(${m.join(', ')})`;
    }
    toJSON() {
      const out = {};
      for (const name of ['a', 'b', 'c', 'd', 'e', 'f', ...NAMES, 'is2D', 'isIdentity']) out[name] = this[name];
      return out;
    }
  }
  class DOMMatrix extends DOMMatrixReadOnly {
    #becomes(other) { return write(this, valuesOf(other), other.is2D); }
    multiplySelf(other) { return this.#becomes(this.multiply(other)); }
    preMultiplySelf(other) { return this.#becomes(DOMMatrixReadOnly.fromMatrix(other).multiply(this)); }
    invertSelf() { return this.#becomes(this.inverse()); }
    setMatrixValue(text) { return this.#becomes(new DOMMatrixReadOnly(String(text))); }
  }
  for (const name of ['translate', 'scale', 'scale3d', 'rotate', 'rotateFromVector', 'rotateAxisAngle', 'skewX', 'skewY'])
    define(DOMMatrix.prototype, name + 'Self', {[name + 'Self'](...args) {
      const made = this[name](...args);
      return write(this, valuesOf(made), made.is2D);
    }}[name + 'Self']);
  const NAMES = [1, 2, 3, 4].flatMap(column => [1, 2, 3, 4].map(row => `m${column}${row}`));
  const entry = (name, i) => {
    const get = function () { return valuesOf(this)[i]; };
    Object.defineProperty(DOMMatrixReadOnly.prototype, name, {get, configurable: true, enumerable: true});
    Object.defineProperty(DOMMatrix.prototype, name, {get, configurable: true, enumerable: true, set(value) {
      const values = [...valuesOf(this)];
      values[i] = Number(value);
      write(this, values, this.is2D && ([0, 1, 4, 5, 12, 13].includes(i) || values[i] === IDENTITY[i]));
    }});
  };
  NAMES.forEach(entry);
  Object.entries({a: 0, b: 1, c: 4, d: 5, e: 12, f: 13}).forEach(([name, i]) => entry(name, i));

  class DOMRectReadOnly {
    #at;
    constructor(x = 0, y = 0, width = 0, height = 0) { this.#at = [x, y, width, height].map(Number); }
    static fromRect(from = {}) { return new this(number(from.x, 0), number(from.y, 0), number(from.width, 0), number(from.height, 0)); }
    get x() { return this.#at[0]; }
    get y() { return this.#at[1]; }
    get width() { return this.#at[2]; }
    get height() { return this.#at[3]; }
    get top() { return Math.min(this.y, this.y + this.height); }
    get right() { return Math.max(this.x, this.x + this.width); }
    get bottom() { return Math.max(this.y, this.y + this.height); }
    get left() { return Math.min(this.x, this.x + this.width); }
    toJSON() { const {x, y, width, height, top, right, bottom, left} = this; return {x, y, width, height, top, right, bottom, left}; }
  }
  // The native rectangle is one of these that can be written.
  Object.setPrototypeOf(DOMRect.prototype, DOMRectReadOnly.prototype);

  class DOMQuad {
    constructor(...corners) {
      ['p1', 'p2', 'p3', 'p4'].forEach((name, i) => Object.defineProperty(this, name, {value: DOMPoint.fromPoint(corners[i]), enumerable: true}));
    }
    static fromRect({x = 0, y = 0, width = 0, height = 0} = {}) {
      return new DOMQuad({x, y}, {x: x + width, y}, {x: x + width, y: y + height}, {x, y: y + height});
    }
    static fromQuad({p1, p2, p3, p4} = {}) { return new DOMQuad(p1, p2, p3, p4); }
    getBounds() {
      const xs = [this.p1.x, this.p2.x, this.p3.x, this.p4.x], ys = [this.p1.y, this.p2.y, this.p3.y, this.p4.y];
      const x = Math.min(...xs), y = Math.min(...ys);
      return new DOMRect(x, y, Math.max(...xs) - x, Math.max(...ys) - y);
    }
    toJSON() { const {p1, p2, p3, p4} = this; return {p1, p2, p3, p4}; }
  }

  const all = {DOMPoint, DOMPointReadOnly, DOMMatrix, DOMMatrixReadOnly, DOMRectReadOnly, DOMQuad};
  for (const [name, made] of Object.entries(all)) Object.defineProperty(made.prototype, Symbol.toStringTag, {value: name, configurable: true});
  return {...all, WebKitCSSMatrix: DOMMatrix};
})
