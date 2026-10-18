// A small fake DOM, just enough to run the editor pages' scripts under Node without a browser.
'use strict';

const VOID = new Set(['input', 'br', 'img', 'hr', 'meta', 'link', 'source', 'col', 'wbr']);
const ENT = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: ' ', times: '×', middot: '·', hellip: '…', rarr: '→', larr: '←', ndash: '–', mdash: '—' };
const decode = (s) => s.replace(/&(#x[0-9a-f]+|#\d+|[a-z]+);/gi, (m, e) => {
  if (e[0] === '#') return String.fromCodePoint(e[1] === 'x' || e[1] === 'X' ? parseInt(e.slice(2), 16) : +e.slice(1));
  return ENT[e] ?? m;
});

const CollectionProto = {
  item(i) { return this[i] ?? null; },
  [Symbol.iterator]: function* () { for (let i = 0; i < this.length; i++) yield this[i]; },
};
const NodeListProto = Object.assign(Object.create(CollectionProto), {
  forEach(fn, t) { for (let i = 0; i < this.length; i++) fn.call(t, this[i], i, this); },
  entries() { return [...this].entries(); },
  values() { return [...this].values(); },
  keys() { return [...this].keys(); },
});
// NodeList (with forEach) or HTMLCollection (without), never a full array, like a real browser.
function list(items, nodeList) {
  const o = Object.create(nodeList ? NodeListProto : CollectionProto);
  items.forEach((x, i) => { o[i] = x; });
  Object.defineProperty(o, 'length', { value: items.length });
  return o;
}

function makeDom(opts = {}) {
  const imgSize = opts.imgSize || (() => [1200, 800]);
  const loadScript = opts.loadScript || (() => {});
  let doc;

  class Event {
    constructor(type, init = {}) {
      Object.assign(this, { bubbles: false, cancelable: false, ...init });
      this.type = type;
      this.defaultPrevented = false;
      this._stop = false;
    }
    preventDefault() { this.defaultPrevented = true; }
    stopPropagation() { this._stop = true; }
    stopImmediatePropagation() { this._stop = true; }
  }

  class Node {
    constructor() { this.parentNode = null; this.childNodes = []; this._l = {}; }
    get isConnected() { let n = this; while (n.parentNode) n = n.parentNode; return n === doc; }
    get firstChild() { return this.childNodes[0] || null; }
    get lastChild() { return this.childNodes[this.childNodes.length - 1] || null; }
    get nextSibling() { const p = this.parentNode; return p ? p.childNodes[p.childNodes.indexOf(this) + 1] || null : null; }
    get previousSibling() { const p = this.parentNode; return p ? p.childNodes[p.childNodes.indexOf(this) - 1] || null : null; }
    get parentElement() { return this.parentNode instanceof Element ? this.parentNode : null; }
    _adopt(c) {
      if (typeof c === 'string') return new Text(c);
      if (c instanceof Fragment) return c;
      if (c.parentNode) c.parentNode.removeChild(c);
      return c;
    }
    _insert(c, i) {
      c = this._adopt(c);
      if (c instanceof Fragment) { const kids = [...c.childNodes]; kids.forEach((k, j) => { k.parentNode = null; this._insert(k, i + j); }); c.childNodes = []; return; }
      this.childNodes.splice(i, 0, c);
      c.parentNode = this;
      if (c.isConnected) c._connected();
    }
    _connected() { this.childNodes.forEach((c) => c._connected()); }
    appendChild(c) { this._insert(c, this.childNodes.length); return c; }
    append(...cs) { cs.forEach((c) => this.appendChild(c)); }
    prepend(...cs) { cs.reverse().forEach((c) => this._insert(c, 0)); }
    insertBefore(c, ref) {
      if (!ref) return this.appendChild(c);
      if (c === ref) return c;
      c = this._adopt(c);
      this._insert(c, this.childNodes.indexOf(ref));
      return c;
    }
    removeChild(c) { const i = this.childNodes.indexOf(c); if (i >= 0) this.childNodes.splice(i, 1); c.parentNode = null; return c; }
    remove() { if (this.parentNode) this.parentNode.removeChild(this); }
    replaceChildren(...cs) { this.childNodes.forEach((c) => c.parentNode = null); this.childNodes = []; this.append(...cs); }
    before(...cs) { const p = this.parentNode; cs.forEach((c) => p.insertBefore(c, this)); }
    after(...cs) { const p = this.parentNode, n = this.nextSibling; cs.forEach((c) => p.insertBefore(c, n)); }
    contains(n) { while (n) { if (n === this) return true; n = n.parentNode; } return false; }
    get textContent() { return this.childNodes.map((c) => c.textContent).join(''); }
    set textContent(v) { this.replaceChildren(); if (v !== '' && v != null) this.appendChild(new Text(String(v))); }
    addEventListener(t, fn, o) { (this._l[t] = this._l[t] || []).push({ fn, cap: o === true || !!(o && o.capture) }); }
    removeEventListener(t, fn) { this._l[t] = (this._l[t] || []).filter((x) => x.fn !== fn); }
    _fire(e, cap) {
      for (const { fn, cap: c } of [...(this._l[e.type] || [])]) {
        if (cap !== null && c !== cap) continue;
        e.currentTarget = this;
        fn.call(this, e);
      }
      const h = this['on' + e.type];
      if (cap !== true && typeof h === 'function') h.call(this, e);
    }
    dispatchEvent(e) {
      e.target = this;
      const path = [];
      for (let n = this.parentNode; n; n = n.parentNode) path.push(n);
      if (path.length && path[path.length - 1] === doc) path.push(win);
      for (const n of [...path].reverse()) { if (e._stop) break; n._fire(e, true); }
      if (!e._stop) this._fire(e, null);
      if (e.bubbles) for (const n of path) { if (e._stop) break; n._fire(e, false); }
      return !e.defaultPrevented;
    }
  }
  class Text extends Node {
    constructor(d) { super(); this.data = d; }
    get textContent() { return this.data; }
    set textContent(v) { this.data = String(v); }
  }
  class Fragment extends Node {}

  const camel = (s) => s.replace(/-([a-z])/g, (_, c) => c.toUpperCase());
  const kebab = (s) => s.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
  function styleObj() {
    const props = {};
    const st = { setProperty: (k, v) => { props[k] = v; }, getPropertyValue: (k) => props[k] ?? st[camel(k)] ?? '', removeProperty: (k) => { delete props[k]; } };
    Object.defineProperty(st, 'cssText', { get: () => '', set: (v) => { String(v).split(';').forEach((d) => { const [k, ...r] = d.split(':'); if (k && r.length) st[camel(k.trim())] = r.join(':').trim(); }); } });
    return st;
  }

  class Element extends Node {
    constructor(tag) {
      super();
      this.tagName = tag.toUpperCase();
      this.localName = tag.toLowerCase();
      this.attrs = new Map();
      this.style = styleObj();
      this.scrollTop = 0;
      this.scrollLeft = 0;
      const self = this;
      this.dataset = new Proxy({}, {
        get: (_, k) => typeof k === 'string' ? self.getAttribute('data-' + kebab(k)) ?? undefined : undefined,
        set: (_, k, v) => { self.setAttribute('data-' + kebab(k), String(v)); return true; },
        deleteProperty: (_, k) => { self.removeAttribute('data-' + kebab(k)); return true; },
        has: (_, k) => self.hasAttribute('data-' + kebab(k)),
      });
    }
    get nodeName() { return this.tagName; }
    _kids() { return this.childNodes.filter((c) => c instanceof Element); }
    get children() { return list(this._kids(), false); }
    get childElementCount() { return this._kids().length; }
    get firstElementChild() { return this._kids()[0] || null; }
    get lastElementChild() { const c = this._kids(); return c[c.length - 1] || null; }
    get nextElementSibling() { let n = this.nextSibling; while (n && !(n instanceof Element)) n = n.nextSibling; return n; }
    get previousElementSibling() { let n = this.previousSibling; while (n && !(n instanceof Element)) n = n.previousSibling; return n; }
    getAttribute(k) { return this.attrs.has(k) ? this.attrs.get(k) : null; }
    setAttribute(k, v) { this.attrs.set(k, String(v)); if (k === 'style') this.style.cssText = v; }
    removeAttribute(k) { this.attrs.delete(k); }
    hasAttribute(k) { return this.attrs.has(k); }
    toggleAttribute(k, on) { on = on === undefined ? !this.hasAttribute(k) : on; on ? this.setAttribute(k, '') : this.removeAttribute(k); return on; }
    get id() { return this.getAttribute('id') || ''; }
    set id(v) { this.setAttribute('id', v); }
    get className() { return this.getAttribute('class') || ''; }
    set className(v) { this.setAttribute('class', v); }
    get classList() {
      const get = () => this.className.split(/\s+/).filter(Boolean), put = (a) => this.className = a.join(' ');
      return {
        add: (...c) => put([...new Set([...get(), ...c])]),
        remove: (...c) => put(get().filter((x) => !c.includes(x))),
        toggle: (c, on) => { const has = get().includes(c); on = on === undefined ? !has : !!on; on ? put([...new Set([...get(), c])]) : put(get().filter((x) => x !== c)); return on; },
        contains: (c) => get().includes(c),
        get length() { return get().length; },
      };
    }
    get hidden() { return this.hasAttribute('hidden'); }
    set hidden(v) { this.toggleAttribute('hidden', !!v); }
    get disabled() { return this.hasAttribute('disabled'); }
    set disabled(v) { this.toggleAttribute('disabled', !!v); }
    get src() { return this.getAttribute('src') || ''; }
    set src(v) { this.setAttribute('src', v); if (this.localName === 'script' && this.isConnected && !this._ran) this._connected(); }
    get title() { return this.getAttribute('title') || ''; }
    set title(v) { this.setAttribute('title', v); }
    get type() { return (this.getAttribute('type') || (this.localName === 'button' ? 'submit' : 'text')).toLowerCase(); }
    set type(v) { this.setAttribute('type', v); }
    get min() { return this.getAttribute('min') ?? ''; }
    set min(v) { this.setAttribute('min', v); }
    get max() { return this.getAttribute('max') ?? ''; }
    set max(v) { this.setAttribute('max', v); }
    get step() { return this.getAttribute('step') ?? ''; }
    set step(v) { this.setAttribute('step', v); }
    get placeholder() { return this.getAttribute('placeholder') || ''; }
    set placeholder(v) { this.setAttribute('placeholder', v); }
    get tabIndex() { return +(this.getAttribute('tabindex') ?? -1); }
    set tabIndex(v) { this.setAttribute('tabindex', v); }
    get draggable() { return this.getAttribute('draggable') === 'true'; }
    set draggable(v) { this.setAttribute('draggable', String(v)); }
    get spellcheck() { return true; }
    set spellcheck(v) {}
    get contentEditable() { return this.getAttribute('contenteditable') || 'inherit'; }
    set contentEditable(v) { this.setAttribute('contenteditable', v); }
    get checked() { return this._checked ?? this.hasAttribute('checked'); }
    set checked(v) { this._checked = !!v; }
    get value() {
      if (this._value !== undefined) return this._value;
      if (this.localName === 'textarea') return this.textContent;
      if (this.localName === 'select') { const o = [...this.querySelectorAll('option')]; const s = o.find((x) => x.selected) || o[0]; return s ? s.value : ''; }
      if (this.localName === 'option') return this.getAttribute('value') ?? this.textContent;
      const v = this.getAttribute('value');
      if (this.type === 'range') return v ?? String(((+this.min || 0) + (+this.max || 100)) / 2);
      if (this.type === 'color') return v ?? '#000000';
      return v ?? '';
    }
    set value(v) {
      v = String(v);
      if (this.type === 'range') {
        const lo = this.min === '' ? 0 : +this.min, hi = this.max === '' ? 100 : +this.max;
        const n = Math.min(hi, Math.max(lo, +v || 0));
        v = String(n);
      }
      if (this.localName === 'select') { this.querySelectorAll('option').forEach((o) => o.selected = o.value === v); return; }
      this._value = v;
    }
    get valueAsNumber() { return parseFloat(this.value); }
    get innerHTML() { return this.childNodes.map(ser).join(''); }
    set innerHTML(html) { this.replaceChildren(); parse(String(html), this); }
    get outerHTML() { return ser(this); }
    get innerText() { return this.textContent; }
    set innerText(v) { this.textContent = v; }
    insertAdjacentHTML(pos, html) {
      const f = new Fragment();
      parse(html, f);
      if (pos === 'beforeend') this.append(f);
      else if (pos === 'afterbegin') this.prepend(...[...f.childNodes]);
      else if (pos === 'beforebegin') this.before(...[...f.childNodes]);
      else this.after(...[...f.childNodes]);
    }
    insertAdjacentElement(pos, el) { if (pos === 'beforeend') this.append(el); else if (pos === 'afterbegin') this.prepend(el); else if (pos === 'beforebegin') this.before(el); else this.after(el); return el; }
    querySelectorAll(sel) { const out = []; const sl = parseSel(sel); walk(this, (n) => { if (sl.some((s) => matchComplex(n, s, this))) out.push(n); }); return list(out, true); }
    querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
    getElementsByTagName(t) { return this.querySelectorAll(t); }
    matches(sel) { return parseSel(sel).some((s) => matchComplex(this, s, null)); }
    closest(sel) { const sl = parseSel(sel); for (let n = this; n instanceof Element; n = n.parentNode) if (sl.some((s) => matchComplex(n, s, null))) return n; return null; }
    click() { if (this.disabled) return; this.dispatchEvent(new Event('click', { bubbles: true, cancelable: true, button: 0 })); }
    focus() { doc.activeElement = this; }
    blur() { if (doc.activeElement === this) doc.activeElement = doc.body; }
    select() {}
    scrollIntoView() {}
    scrollTo() {}
    setPointerCapture() {}
    releasePointerCapture() {}
    hasPointerCapture() { return false; }
    animate() { return { finished: Promise.resolve(), cancel() {}, onfinish: null }; }
    _px(k, d) { const v = parseFloat(this.style[k]); return isFinite(v) ? v : d; }
    getBoundingClientRect() {
      const width = this._px('width', 800), height = this._px('height', 500);
      return { left: 0, top: 0, x: 0, y: 0, width, height, right: width, bottom: height };
    }
    getClientRects() { return [this.getBoundingClientRect()]; }
    get clientWidth() { return this.getBoundingClientRect().width; }
    get clientHeight() { return this.getBoundingClientRect().height; }
    get offsetWidth() { return this._px('width', 100); }
    get offsetHeight() { return this._px('height', 40); }
    get offsetLeft() { return 0; }
    get offsetTop() { return 0; }
    get scrollHeight() { return this.clientHeight; }
    get scrollWidth() { return this.clientWidth; }
    get clientLeft() { return 0; }
    get clientTop() { return 0; }
    get offsetParent() { return this.parentNode; }
    _connected() {
      super._connected();
      if (this.localName === 'script' && this.getAttribute('src') && !this._ran) { this._ran = true; setTimeout(() => loadScript(this), 0); }
    }
  }

  class Canvas extends Element {
    constructor() { super('canvas'); this.width = 300; this.height = 150; }
    getContext() {
      if (this._ctx) return this._ctx;
      const grad = { addColorStop() {} };
      const base = {
        canvas: this,
        measureText: (t) => ({ width: String(t).length * 8, actualBoundingBoxAscent: 8, actualBoundingBoxDescent: 2 }),
        getImageData: (x, y, w, h) => ({ width: w, height: h, data: new Uint8ClampedArray(Math.max(0, w * h * 4)) }),
        createImageData: (w, h) => ({ width: w, height: h, data: new Uint8ClampedArray(Math.max(0, w * h * 4)) }),
        createLinearGradient: () => grad, createRadialGradient: () => grad, createConicGradient: () => grad,
        createPattern: () => ({}), getTransform: () => ({ a: 1, b: 0, c: 0, d: 1, e: 0, f: 0 }),
        isPointInPath: () => false, isPointInStroke: () => false, getLineDash: () => [],
      };
      this._ctx = new Proxy(base, { get: (t, k) => k in t ? t[k] : () => {}, set: (t, k, v) => { t[k] = v; return true; } });
      return this._ctx;
    }
    toDataURL() { return 'data:image/png;base64,'; }
  }
  class Img extends Element {
    constructor() { super('img'); this.complete = false; }
    get src() { return this.getAttribute('src') || ''; }
    set src(v) {
      this.setAttribute('src', v);
      const [w, h] = imgSize(v);
      this.naturalWidth = w; this.naturalHeight = h; this.complete = true;
      setTimeout(() => this.dispatchEvent(new Event('load')), 0);
    }
    get width() { return this._w ?? this.naturalWidth ?? 0; }
    set width(v) { this._w = v; }
    get height() { return this._h ?? this.naturalHeight ?? 0; }
    set height(v) { this._h = v; }
    decode() { return this.src ? Promise.resolve() : Promise.reject(new Error('no src')); }
  }
  class Media extends Element {
    constructor(tag) { super(tag); this.currentTime = 0; this.duration = 60; this.paused = true; this.playbackRate = 1; this.muted = false; this.volume = 1; this.preservesPitch = true; this.videoWidth = 1920; this.videoHeight = 1080; this.readyState = 4; }
    get src() { return this.getAttribute('src') || ''; }
    set src(v) { this.setAttribute('src', v); }
    play() { this.paused = false; this.dispatchEvent(new Event('play')); return Promise.resolve(); }
    pause() { this.paused = true; this.dispatchEvent(new Event('pause')); }
    load() {}
  }

  function create(tag) {
    tag = tag.toLowerCase();
    if (tag === 'canvas') return new Canvas();
    if (tag === 'img') return new Img();
    if (tag === 'video' || tag === 'audio') return new Media(tag);
    return new Element(tag);
  }

  function ser(n) {
    if (n instanceof Text) return n.data.replace(/&/g, '&amp;').replace(/</g, '&lt;');
    if (!(n instanceof Element)) return '';
    const a = [...n.attrs].map(([k, v]) => ` ${k}="${v.replace(/"/g, '&quot;')}"`).join('');
    return VOID.has(n.localName) ? `<${n.localName}${a}>` : `<${n.localName}${a}>${n.childNodes.map(ser).join('')}</${n.localName}>`;
  }

  function parse(html, root) {
    const stack = [root];
    const re = /<!--[\s\S]*?-->|<\/([a-zA-Z][\w-]*)\s*>|<([a-zA-Z][\w-]*)((?:\s+[^\s=\/>]+(?:\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+))?)*)\s*(\/?)>|([^<]+|<)/g;
    let m;
    while ((m = re.exec(html))) {
      const top = stack[stack.length - 1];
      if (m[1]) {
        const t = m[1].toLowerCase();
        for (let i = stack.length - 1; i > 0; i--) if (stack[i].localName === t) { stack.length = i; break; }
      } else if (m[2]) {
        const el = create(m[2]);
        const ar = /([^\s=\/>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+)))?/g;
        let a;
        while ((a = ar.exec(m[3] || ''))) el.setAttribute(a[1].toLowerCase(), decode(a[2] ?? a[3] ?? a[4] ?? ''));
        top.appendChild(el);
        if (!m[4] && !VOID.has(el.localName)) {
          if (el.localName === 'script' || el.localName === 'style') {
            const end = html.toLowerCase().indexOf(`</${el.localName}`, re.lastIndex);
            const stop = end < 0 ? html.length : end;
            el.appendChild(new Text(html.slice(re.lastIndex, stop)));
            re.lastIndex = stop;
          } else stack.push(el);
        }
      } else if (m[5] !== undefined) top.appendChild(new Text(decode(m[5])));
    }
  }

  function walk(n, fn) { for (const c of n.childNodes) if (c instanceof Element) { fn(c); walk(c, fn); } }

  function splitTop(s, ch) {
    const out = [];
    let depth = 0, quote = null, cur = '';
    for (const c of s) {
      if (quote) { if (c === quote) quote = null; cur += c; continue; }
      if (c === '"' || c === "'") quote = c;
      if (c === '(' || c === '[') depth++;
      if (c === ')' || c === ']') depth--;
      if (c === ch && depth === 0) { out.push(cur); cur = ''; continue; }
      cur += c;
    }
    out.push(cur);
    return out;
  }
  const selCache = new Map();
  function parseSel(sel) {
    if (selCache.has(sel)) return selCache.get(sel);
    const list = splitTop(sel, ',').map((part) => {
      const toks = [];
      const re = /\s*(>|\+|~)\s*|\s+|((?:[^\s>+~[\]()]|\[[^\]]*\]|\([^)]*\))+)/g;
      let m, comb = ' ';
      const p = part.trim();
      while ((m = re.exec(p))) {
        if (m[2]) { toks.push({ comb, comp: compound(m[2]) }); comb = ' '; } else if (m[1]) comb = m[1];
        if (m[0] === '') re.lastIndex++;
      }
      return toks;
    });
    selCache.set(sel, list);
    return list;
  }
  function compound(s) {
    const c = { tag: null, ids: [], cls: [], attrs: [], pseudo: [] };
    const re = /^(\*|[a-zA-Z][\w-]*)|#([\w-]+)|\.([\w-]+)|\[([^\]=~|^$*]+)(?:([~|^$*]?=)\s*(?:"([^"]*)"|'([^']*)'|([^\]]*)))?\]|:([\w-]+)(?:\(([^)]*)\))?/g;
    let m;
    while ((m = re.exec(s))) {
      if (m[1]) c.tag = m[1] === '*' ? null : m[1].toLowerCase();
      else if (m[2]) c.ids.push(m[2]);
      else if (m[3]) c.cls.push(m[3]);
      else if (m[4]) c.attrs.push({ k: m[4].trim(), op: m[5], v: m[6] ?? m[7] ?? (m[8] || '').trim() });
      else if (m[9]) c.pseudo.push({ n: m[9], arg: m[10] });
      if (m[0] === '') re.lastIndex++;
    }
    return c;
  }
  function matchCompound(n, c, scope) {
    if (!(n instanceof Element)) return false;
    if (c.tag && n.localName !== c.tag) return false;
    if (c.ids.some((i) => n.id !== i)) return false;
    const cl = n.className.split(/\s+/);
    if (c.cls.some((x) => !cl.includes(x))) return false;
    for (const a of c.attrs) {
      const v = n.getAttribute(a.k);
      if (v === null) return false;
      if (a.op === '=' && v !== a.v) return false;
      if (a.op === '^=' && !v.startsWith(a.v)) return false;
      if (a.op === '*=' && !v.includes(a.v)) return false;
      if (a.op === '~=' && !v.split(/\s+/).includes(a.v)) return false;
    }
    for (const p of c.pseudo) {
      if (p.n === 'checked' && !n.checked) return false;
      if (p.n === 'disabled' && !n.disabled) return false;
      if (p.n === 'scope' && n !== scope) return false;
      if (p.n === 'not' && parseSel(p.arg).some((s) => matchComplex(n, s, scope))) return false;
      if (p.n === 'first-child' && n.parentNode && n.parentNode._kids()[0] !== n) return false;
      if (p.n === 'last-child' && n.parentNode && n.parentNode._kids().slice(-1)[0] !== n) return false;
    }
    return true;
  }
  function matchComplex(n, toks, scope) {
    const rec = (el, i) => {
      if (!matchCompound(el, toks[i].comp, scope)) return false;
      if (i === 0) return true;
      const comb = toks[i].comb;
      if (comb === '>') return el.parentNode instanceof Element && rec(el.parentNode, i - 1);
      for (let p = el.parentNode; p instanceof Element; p = p.parentNode) if (rec(p, i - 1)) return true;
      return false;
    };
    return toks.length > 0 && rec(n, toks.length - 1);
  }

  class Document extends Node {
    constructor() {
      super();
      this.documentElement = create('html');
      this.head = create('head');
      this.body = create('body');
      this.appendChild(this.documentElement);
      this.documentElement.append(this.head, this.body);
      this.activeElement = this.body;
      this.readyState = 'complete';
    }
    createElement(t) { return create(t); }
    createElementNS(_, t) { return create(t); }
    createTextNode(t) { return new Text(t); }
    createDocumentFragment() { return new Fragment(); }
    querySelector(s) { return this.documentElement.matches(s) ? this.documentElement : this.documentElement.querySelector(s); }
    querySelectorAll(s) { return this.documentElement.querySelectorAll(s); }
    _kids() { return [this.documentElement]; }
    getElementById(id) { return this.querySelector('#' + id); }
    get isConnected() { return true; }
    elementFromPoint() { return this.body; }
  }
  doc = new Document();

  class Win extends Node {}
  const win = new Win();

  const raf = (fn) => setTimeout(() => fn(performance.now()), 4);
  class Observer { constructor(fn) { this.fn = fn; } observe() {} unobserve() {} disconnect() {} takeRecords() { return []; } }
  class Intersect extends Observer {
    observe(el) { setTimeout(() => this.fn([{ target: el, isIntersecting: true, intersectionRatio: 1 }], this), 0); }
  }
  const globals = {
    document: doc,
    Event,
    CustomEvent: class extends Event { constructor(t, i = {}) { super(t, i); this.detail = i.detail; } },
    KeyboardEvent: Event, PointerEvent: Event, MouseEvent: Event, WheelEvent: Event, FocusEvent: Event, InputEvent: Event,
    Image: class extends Img {},
    HTMLElement: Element, Element, Node, HTMLCanvasElement: Canvas, HTMLImageElement: Img, HTMLVideoElement: Media, HTMLMediaElement: Media,
    ResizeObserver: Observer, MutationObserver: Observer, IntersectionObserver: Intersect,
    requestAnimationFrame: raf, cancelAnimationFrame: (id) => clearTimeout(id),
    devicePixelRatio: 1,
    innerWidth: 1060, innerHeight: 720,
    getComputedStyle: () => ({ getPropertyValue: (k) => (k.startsWith('--') ? '#888888' : ''), fontFamily: 'Segoe UI' }),
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    getSelection: () => ({ removeAllRanges() {}, addRange() {}, selectAllChildren() {} }),
    createRange: () => ({ selectNodeContents() {}, collapse() {} }),
    navigator: { userAgent: 'node', platform: 'Win32' },
    location: { href: 'https://app.shiftdrop/editor.html' },
    addEventListener: (t, fn, o) => win.addEventListener(t, fn, o),
    removeEventListener: (t, fn) => win.removeEventListener(t, fn),
    dispatchEvent: (e) => { e.target = win; win._fire(e, null); return true; },
    AudioContext: class { constructor() { this.currentTime = 0; this.destination = {}; this.state = 'running'; } createOscillator() { return { frequency: { value: 0, setValueAtTime() {} }, type: 'sine', connect() {}, start() {}, stop() {} }; } createGain() { return { gain: { value: 0, setValueAtTime() {}, setTargetAtTime() {}, linearRampToValueAtTime() {} }, connect() {} }; } resume() { return Promise.resolve(); } close() { return Promise.resolve(); } },
  };
  doc.createRange = globals.createRange;
  return { doc, win, globals, Event, parse };
}

module.exports = { makeDom };
