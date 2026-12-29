// Shell for every tool window. Each tool script registers Editors[key] = { title, wide?, mount(ctx) }
// where mount returns { params() } and optionally valid(). params() is the JSON the host's
// tools::Params expects, tagged with `tool`. valid() returns true, or a sentence saying what's missing.
const Editors = {};
const $ = (q, el = document) => el.querySelector(q);

const svg = (body) => `<svg viewBox="0 0 20 20" width="17" height="17" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">${body}</svg>`;

let current = null;
let statusText = '', hint = '';
const themeFns = [];

function paintStatus() {
  const s = $('#status');
  s.textContent = hint || statusText;
  s.classList.toggle('hint', !!hint);
}

const ui = {
  url: () => null,
  clamp: (v, a, b) => Math.min(b, Math.max(a, v)),

  el(tag, cls, html) {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (html != null) e.innerHTML = html;
    return e;
  },
  esc: (s) => String(s).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`),

  field(label, inner, out) {
    const f = document.createElement('div');
    f.className = 'field';
    f.innerHTML = label || out ? `<label><span>${label}</span>${out ? '<output></output>' : ''}</label>` : '';
    if (typeof inner === 'string') f.insertAdjacentHTML('beforeend', inner); else f.append(inner);
    $('#panel').append(f);
    return f;
  },
  range(label, min, max, value, step = 1, fmt = (v) => v) {
    const f = ui.field(label, `<input type="range" min="${min}" max="${max}" step="${step}" value="${value}">`, true);
    const r = $('input', f), o = $('output', f);
    o.textContent = fmt(+r.value);
    sd.fillRange(r);
    r.addEventListener('input', () => o.textContent = fmt(+r.value));
    return r;
  },
  setRange(r, v) {
    r.value = v;
    r.dispatchEvent(new Event('input'));
  },
  choice(label, options, value, onChange) {
    const f = ui.field(label, '<div class="wrap"></div>');
    const w = $('.wrap', f);
    const set = (v) => { value = v; [...w.children].forEach((b) => b.classList.toggle('on', b.dataset.v === String(v))); };
    for (const [v, text] of options) {
      const b = document.createElement('button');
      b.dataset.v = v;
      b.textContent = text;
      b.onclick = () => { set(v); onChange && onChange(v); };
      w.append(b);
    }
    set(value);
    return { get: () => value, set, el: f };
  },
  seg(label, options, value, onChange) {
    const f = ui.field(label, '<div class="seg"></div>');
    const w = $('.seg', f);
    const set = (v) => { value = v; [...w.children].forEach((b) => b.classList.toggle('on', b.dataset.v === String(v))); };
    for (const [v, text] of options) {
      const b = ui.el('button', '', text);
      b.dataset.v = v;
      b.onclick = () => { if (String(value) === String(v)) return; set(v); onChange && onChange(v); };
      w.append(b);
    }
    set(value);
    return { get: () => value, set, el: f };
  },
  // Option cards with a title and a one-line description each.
  options(label, options, value, onChange) {
    const f = ui.field(label, '<div class="opts"></div>');
    const w = $('.opts', f);
    const set = (v) => { value = v; [...w.children].forEach((b) => b.classList.toggle('on', b.dataset.v === String(v))); };
    for (const [v, title, desc] of options) {
      const b = ui.el('button', '', `<b>${title}</b><span>${desc}</span>`);
      b.dataset.v = v;
      b.onclick = () => { set(v); onChange && onChange(v); };
      w.append(b);
    }
    set(value);
    return { get: () => value, set, el: f };
  },
  toggle(label, checked) {
    const f = ui.field('', `<label class="row toggle"><span class="grow">${label}</span><span class="switch"><input type="checkbox" ${checked ? 'checked' : ''}><span></span></span></label>`);
    return $('input', f);
  },
  number(label, value, { min = 0, max = 1e9, step = 1, unit = '' } = {}) {
    const f = ui.field(label, `<div class="num"><input type="number" min="${min}" max="${max}" step="${step}" value="${value}">${unit ? `<span class="dim">${unit}</span>` : ''}</div>`);
    return $('input', f);
  },
  // A number input's value, or NaN when it's empty, not a number or out of its min/max.
  num(input) {
    const v = parseFloat(String(input.value).replace(',', '.'));
    if (!isFinite(v)) return NaN;
    if (input.min !== '' && v < +input.min) return NaN;
    if (input.max !== '' && v > +input.max) return NaN;
    return v;
  },
  heading(text) {
    const e = ui.el('h3', 'sec');
    e.textContent = text;
    $('#panel').append(e);
    return e;
  },
  note(text) {
    const e = ui.el('p', 'note');
    e.textContent = text;
    $('#panel').append(e);
    return e;
  },
  tool(icon, title, onClick, on = false) {
    const b = document.createElement('button');
    b.className = 'icon' + (on ? ' on' : '');
    b.innerHTML = icon;
    b.title = title;
    b.onclick = onClick;
    $('#toolbar').append(b);
    return b;
  },
  sep() { $('#toolbar').append(ui.el('span', 'tsep')); },
  busy(on) { $('#busy').classList.toggle('on', on); },
  status(t) { statusText = t || ''; paintStatus(); },

  // Re-checks valid(): greys out Save copy and shows the reason in the footer.
  check() {
    if (ui._queued) return;
    ui._queued = true;
    requestAnimationFrame(() => {
      ui._queued = false;
      let v = !!current;
      if (current && current.valid) {
        try { v = current.valid(); } catch { v = false; }
      }
      hint = typeof v === 'string' ? v : '';
      $('#apply').disabled = v !== true;
      paintStatus();
    });
  },

  empty(el, title, text = '') {
    const e = ui.el('div', 'empty rise', '<span class="ico">&#xE946;</span><b></b><span class="dim"></span>');
    $('b', e).textContent = title;
    $('.dim', e).textContent = text;
    el.append(e);
    return e;
  },

  swatches(label, colors, value, onChange) {
    const f = ui.field(label, '<div class="swatches"></div>');
    const w = $('.swatches', f);
    const custom = ui.el('label', 'sw custom', '<input type="color" title="Custom colour">');
    const input = $('input', custom);
    const set = (hex) => {
      value = hex.toLowerCase();
      let hit = false;
      for (const b of w.querySelectorAll('button.sw')) {
        const on = b.dataset.c === value;
        b.classList.toggle('on', on);
        hit = hit || on;
      }
      custom.classList.toggle('on', !hit);
      if (!hit) custom.style.setProperty('--c', value);
      input.value = value;
    };
    for (const c of colors) {
      const b = ui.el('button', 'sw');
      b.dataset.c = c.toLowerCase();
      b.style.setProperty('--c', c);
      b.title = c;
      b.onclick = () => { set(c); onChange && onChange(value); };
      w.append(b);
    }
    w.append(custom);
    input.addEventListener('input', () => { set(input.value); onChange && onChange(value); });
    set(value);
    return { get: () => value, set, el: f, rgba: (a = 255) => ui.rgba(value, a) };
  },
  rgba(hex, a = 255) {
    const n = parseInt(String(hex).replace('#', '').padEnd(6, '0').slice(0, 6), 16) || 0;
    return { r: n >> 16 & 255, g: n >> 8 & 255, b: n & 255, a: Math.round(ui.clamp(a, 0, 255)) };
  },
  hex: (c) => '#' + [c.r, c.g, c.b].map((v) => v.toString(16).padStart(2, '0')).join(''),

  // Scale that fits w x h inside bw x bh, never above `max`.
  fit: (w, h, bw, bh, max = 1) => Math.max(0.01, Math.min(bw / w, bh / h, max)),

  async img(path) {
    const u = path && ui.url(path);
    if (!u) throw new Error("Couldn't load the preview");
    const im = new Image();
    im.src = u;
    try { await im.decode(); } catch { throw new Error("Couldn't show the preview"); }
    return im;
  },
  async preview(path, side = 1600) { return ui.img(await sd.call('image_preview', path, side)); },

  // Runs async jobs at most `n` at a time.
  queue(n = 3) {
    let active = 0;
    const q = [];
    const pump = () => {
      while (active < n && q.length) {
        const [fn, res, rej] = q.shift();
        active++;
        Promise.resolve().then(fn).then(res, rej).finally(() => { active--; pump(); });
      }
    };
    return (fn) => new Promise((res, rej) => { q.push([fn, res, rej]); pump(); });
  },
  debounce(fn, ms) {
    let t = null;
    return (...a) => { clearTimeout(t); t = setTimeout(() => fn(...a), ms); };
  },
  typing: (e) => !!(e.target && e.target.closest && e.target.closest('input, textarea, select, [contenteditable]')),

  tc(t, d = 2) {
    const f = 10 ** d;
    t = Math.round(Math.max(0, +t || 0) * f) / f;
    const h = Math.floor(t / 3600), m = Math.floor(t % 3600 / 60), s = t % 60;
    const ss = s.toFixed(d).padStart(d ? d + 3 : 2, '0');
    return h ? `${h}:${String(m).padStart(2, '0')}:${ss}` : `${m}:${ss}`;
  },
  // "1:02.5", "62.5" or "1:02:03" to seconds; NaN when it isn't a time.
  parseTime(s) {
    const parts = String(s).trim().replace(',', '.').split(':');
    if (parts.length > 3 || parts.some((p) => !/^(\d+(\.\d*)?|\.\d+)$/.test(p.trim()))) return NaN;
    return parts.reduce((a, p) => a * 60 + parseFloat(p), 0);
  },
  secs: (t) => t < 60 ? `${(Math.round(t * 10) / 10).toFixed(1)} s` : ui.tc(t, 1),
  // A timecode box; commit(seconds) runs on Enter or blur when the text is a valid time.
  tcField(label, commit) {
    const f = ui.field(label, '<input type="text" class="tcbox" spellcheck="false">');
    const i = $('input', f);
    let shown = '';
    i.addEventListener('input', () => i.classList.toggle('bad', !isFinite(ui.parseTime(i.value))));
    i.addEventListener('keydown', (e) => {
      if (e.key === 'Enter') { e.preventDefault(); i.blur(); }
      if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); i.value = shown; i.blur(); }
    });
    i.addEventListener('blur', () => {
      const v = ui.parseTime(i.value);
      i.classList.remove('bad');
      if (isFinite(v) && i.value !== shown) commit(v);
      i.value = shown;
    });
    return { el: f, input: i, set(t) { shown = ui.tc(t); if (document.activeElement !== i) i.value = shown; } };
  },
  // Two fields side by side in the panel.
  pair(a, b) {
    const p = ui.el('div', 'pair');
    p.append(a, b);
    $('#panel').append(p);
    return p;
  },

  css: (name) => getComputedStyle(document.documentElement).getPropertyValue(name).trim(),
  onTheme(fn) { themeFns.push(fn); },

  saving(before, after, about = true) {
    const p = Math.round((1 - after / before) * 100);
    const s = (about ? 'about ' : '') + sd.fmtSize(Math.round(after));
    return p > 0 ? `${s}, ${p}% smaller` : p < 0 ? `${s}, ${-p}% larger` : `${s}, about the same`;
  },

  // Drag-to-reorder for a list or grid of children; Alt+arrows move the focused child.
  sortable(box, onChange, { grid = false, scroller = box } = {}) {
    box.classList.add('sortable');
    let d = null;
    const spots = () => new Map([...box.children].map((c) => [c, [c.offsetLeft, c.offsetTop]]));
    const flip = (before) => {
      for (const c of box.children) {
        const a = before.get(c);
        if (!a || (d && c === d.el)) continue;
        const dx = a[0] - c.offsetLeft, dy = a[1] - c.offsetTop;
        if (!dx && !dy) continue;
        c.style.transition = 'none';
        c.style.transform = `translate(${dx}px, ${dy}px)`;
        void c.offsetWidth;
        c.style.transition = '';
        c.style.transform = '';
      }
    };
    const local = (e) => {
      const r = box.getBoundingClientRect();
      return [e.clientX - r.left + box.scrollLeft, e.clientY - r.top + box.scrollTop];
    };
    const place = (e) => {
      const [px, py] = local(e);
      const others = [...box.children].filter((c) => c !== d.el);
      let best = Infinity, idx = -1;
      others.forEach((c, i) => {
        const cx = c.offsetLeft + c.offsetWidth / 2, cy = c.offsetTop + c.offsetHeight / 2;
        const dist = Math.hypot(px - cx, py - cy);
        if (dist >= best) return;
        best = dist;
        const after = grid && Math.abs(py - cy) < c.offsetHeight / 2 ? px > cx : py > cy;
        idx = i + (after ? 1 : 0);
      });
      if (idx < 0) return;
      const now = others.indexOf(d.el.nextElementSibling);
      if ((now < 0 ? others.length : now) === idx) return;
      const before = spots();
      box.insertBefore(d.el, others[idx] || null);
      flip(before);
    };
    const follow = (e) => {
      const [px, py] = local(e);
      d.el.style.transform = `translate(${px - d.gx - d.el.offsetLeft}px, ${py - d.gy - d.el.offsetTop}px)`;
    };
    box.addEventListener('pointerdown', (e) => {
      if (e.button !== 0 || e.target.closest('button, input, select, textarea, .no-drag')) return;
      const el = [...box.children].find((c) => c.contains(e.target));
      if (!el) return;
      const [px, py] = local(e);
      d = { el, x0: e.clientX, y0: e.clientY, on: false, id: e.pointerId, gx: px - el.offsetLeft, gy: py - el.offsetTop };
    });
    box.addEventListener('pointermove', (e) => {
      if (!d) return;
      if (!d.on) {
        if (Math.hypot(e.clientX - d.x0, e.clientY - d.y0) < 5) return;
        d.on = true;
        d.el.classList.add('dragging');
        box.classList.add('sorting');
        box.setPointerCapture(d.id);
      }
      const sr = scroller.getBoundingClientRect();
      if (e.clientY < sr.top + 36) scroller.scrollTop -= 14;
      else if (e.clientY > sr.bottom - 36) scroller.scrollTop += 14;
      place(e);
      follow(e);
    });
    const end = () => {
      if (!d) return;
      const { el, on } = d;
      d = null;
      if (!on) return;
      el.classList.remove('dragging');
      box.classList.remove('sorting');
      el.style.transform = '';
      onChange && onChange(el);
    };
    box.addEventListener('pointerup', end);
    box.addEventListener('pointercancel', end);
    box.addEventListener('keydown', (e) => {
      const keys = grid ? ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'] : ['ArrowUp', 'ArrowDown'];
      if (!e.altKey || !keys.includes(e.key)) return;
      const el = [...box.children].find((c) => c.contains(document.activeElement));
      if (!el) return;
      e.preventDefault();
      const back = e.key === 'ArrowUp' || e.key === 'ArrowLeft';
      const before = spots();
      if (back && el.previousElementSibling) box.insertBefore(el, el.previousElementSibling);
      else if (!back && el.nextElementSibling) box.insertBefore(el.nextElementSibling, el);
      else return;
      flip(before);
      el.focus();
      onChange && onChange(el);
    });
  },

  // Reorderable rows of files (drag, Alt+arrows, or leave one out). `items` is reordered in place;
  // render(item, row, index) fills in the thumbnail slot (.pic) and the detail line.
  orderList(box, items, { min = 2, render, onChange, scroller } = {}) {
    const paint = () => {
      box.replaceChildren(...items.map((it, i) => {
        const li = it.li || (it.li = ui.el('div', 'li', `<span class="grab">${ui.icons.grip}</span><span class="idx"></span><span class="pic"></span><div class="grow"><b></b><span></span></div><button class="icon" title="Leave this one out">&#xE711;</button>`));
        li.tabIndex = 0;
        li.item = it;
        $('.idx', li).textContent = i + 1;
        $('b', li).textContent = it.name;
        const x = $('button', li);
        x.disabled = items.length <= min;
        x.onclick = () => { items.splice(items.indexOf(it), 1); paint(); onChange && onChange(); ui.check(); };
        if (render) render(it, li, i);
        return li;
      }));
    };
    ui.sortable(box, () => {
      items.splice(0, items.length, ...[...box.children].map((li) => li.item));
      paint();
      onChange && onChange();
    }, { scroller: scroller || box });
    paint();
    return paint;
  },

  // Rectangles drawn over an image. Coordinates are in source units (pixels or PDF points);
  // k() is CSS pixels per source unit and size() the source width and height.
  boxes(ov, { size, k, look, onChange, onSelect, onRemove, extra } = {}) {
    const bx = { list: [], sel: -1, visible: () => true };
    const els = [];
    let drag = null;
    const pt = (e) => {
      const r = ov.getBoundingClientRect(), s = k();
      return [(e.clientX - r.left) / s, (e.clientY - r.top) / s];
    };
    const span = (x1, y1, x2, y2) => {
      const [W, H] = size(), c = ui.clamp;
      const l = c(Math.min(x1, x2), 0, W), r = c(Math.max(x1, x2), 0, W), t = c(Math.min(y1, y2), 0, H), b = c(Math.max(y1, y2), 0, H);
      return { x: l, y: t, w: r - l, h: b - t };
    };
    bx.layout = () => {
      const s = k(), { cover, color } = look();
      while (els.length > bx.list.length) els.pop().remove();
      bx.list.forEach((b, i) => {
        let d = els[i];
        if (!d) {
          d = ui.el('div', 'rbox', '<i data-h="nw"></i><i data-h="ne"></i><i data-h="sw"></i><i data-h="se"></i><button class="x" tabindex="-1" title="Remove">&#xE711;</button>');
          els.push(d);
          ov.append(d);
        }
        d.dataset.i = i;
        d.className = `rbox ${cover}${i === bx.sel ? ' on' : ''}${bx.visible(b) ? '' : ' later'}${b.y * s < 34 ? ' low' : ''}`;
        d.style.left = b.x * s + 'px';
        d.style.top = b.y * s + 'px';
        d.style.width = Math.max(2, b.w * s) + 'px';
        d.style.height = Math.max(2, b.h * s) + 'px';
        d.style.background = cover === 'solid' && bx.visible(b) ? color : '';
      });
    };
    bx.select = (i) => { bx.sel = i; bx.layout(); onSelect && onSelect(i); };
    bx.add = (b, select = false) => {
      bx.list.push(b);
      if (select) bx.sel = bx.list.length - 1;
      bx.layout();
      onChange && onChange();
    };
    bx.remove = (i) => {
      if (i < 0 || i >= bx.list.length) return;
      const [b] = bx.list.splice(i, 1);
      bx.sel = -1;
      bx.layout();
      onRemove && onRemove(b);
      onChange && onChange();
      onSelect && onSelect(-1);
    };
    bx.clear = () => { bx.list.length = 0; bx.sel = -1; bx.layout(); onChange && onChange(); };
    ov.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      const box = e.target.closest('.rbox');
      if (e.target.closest('.x') && box) { bx.remove(+box.dataset.i); e.preventDefault(); return; }
      const p = pt(e);
      if (box) {
        const i = +box.dataset.i;
        if (i !== bx.sel) bx.select(i);
        drag = { mode: e.target.dataset.h || 'move', i, p0: p, r0: { ...bx.list[i] } };
      } else {
        if (bx.sel >= 0) bx.select(-1);
        drag = { mode: 'new', i: -1, p0: p };
      }
      drag.moved = false;
      ov.setPointerCapture(e.pointerId);
      e.preventDefault();
    });
    ov.addEventListener('pointermove', (e) => {
      if (!drag) return;
      const p = pt(e), dx = p[0] - drag.p0[0], dy = p[1] - drag.p0[1];
      if (!drag.moved && Math.hypot(dx, dy) * k() < 4) return;
      drag.moved = true;
      const [W, H] = size(), r = drag.r0;
      if (drag.mode === 'new') {
        if (drag.i < 0) {
          drag.i = bx.list.push({ x: 0, y: 0, w: 0, h: 0, ...(extra ? extra() : {}) }) - 1;
          bx.sel = drag.i;
          onSelect && onSelect(drag.i);
        }
        Object.assign(bx.list[drag.i], span(drag.p0[0], drag.p0[1], p[0], p[1]));
      } else if (drag.mode === 'move') {
        bx.list[drag.i].x = ui.clamp(r.x + dx, 0, W - r.w);
        bx.list[drag.i].y = ui.clamp(r.y + dy, 0, H - r.h);
      } else {
        let l = r.x, t = r.y, rr = r.x + r.w, b = r.y + r.h;
        if (drag.mode.includes('w')) l += dx;
        if (drag.mode.includes('e')) rr += dx;
        if (drag.mode.includes('n')) t += dy;
        if (drag.mode.includes('s')) b += dy;
        Object.assign(bx.list[drag.i], span(l, t, rr, b));
      }
      bx.layout();
    });
    const up = () => {
      if (!drag) return;
      const dr = drag;
      drag = null;
      if (!dr.moved || dr.i < 0) return;
      const b = bx.list[dr.i];
      if (b.w * k() < 3 || b.h * k() < 3) { bx.remove(dr.i); return; }
      onChange && onChange();
    };
    ov.addEventListener('pointerup', up);
    ov.addEventListener('pointercancel', up);
    document.addEventListener('keydown', (e) => {
      if ((e.key === 'Delete' || e.key === 'Backspace') && bx.sel >= 0 && !ui.typing(e) && ov.isConnected) {
        e.preventDefault();
        bx.remove(bx.sel);
      }
    });
    return bx;
  },

  // A time strip with a playhead, a waveform or frame thumbnails behind it, and optionally
  // ranges (`one` fixed range, or `many` drawn by dragging) and markers (`edit` or `show`).
  timeline(duration, { ranges = null, markers = null, shade = false, onSeek, onChange, onSelect } = {}) {
    const el = ui.el('div', 'timeline' + (ranges === 'many' ? ' draw' : ''));
    const cv = ui.el('canvas'), layer = ui.el('div', 'tl-layer'), head = ui.el('div', 'head');
    el.append(cv, layer, head);
    const ticks = ui.el('div', 'ticks');
    const d = Math.max(duration, 0.001), MIN = Math.min(0.05, d / 2);
    const tl = { el, ticks, ranges: [], markers: [], sel: -1, msel: -1, duration: d, frozen: false };
    const editM = () => markers === 'edit' && !tl.frozen;
    let bg = null, painting = false;
    const pct = (t) => (ui.clamp(t / d, 0, 1) * 100).toFixed(4) + '%';
    const tick = (t) => d < 10 ? t.toFixed(1) + ' s' : ui.tc(t, 0);
    ticks.innerHTML = [0, .25, .5, .75, 1].map((f) => `<span style="left:${f * 100}%">${tick(f * d)}</span>`).join('');
    tl.timeAt = (x) => {
      const r = el.getBoundingClientRect();
      return ui.clamp((x - r.left) / Math.max(1, r.width) * d, 0, d);
    };
    tl.head = (t) => { head.style.left = pct(t); };
    const inRange = (t) => tl.ranges.some((r) => t >= r.start && t <= r.end);
    tl.paint = () => {
      if (painting) return;
      painting = true;
      requestAnimationFrame(() => {
        painting = false;
        const r = el.getBoundingClientRect(), dpr = devicePixelRatio || 1;
        cv.width = Math.max(1, Math.round(r.width * dpr));
        cv.height = Math.max(1, Math.round(r.height * dpr));
        const c = cv.getContext('2d'), W = cv.width, H = cv.height;
        c.clearRect(0, 0, W, H);
        if (bg && bg.frames) {
          const n = bg.frames.length, tw = W / n;
          bg.frames.forEach((f, i) => {
            if (!f.img) return;
            const iw = f.img.naturalWidth || f.img.width, ih = f.img.naturalHeight || f.img.height;
            const s = Math.max(tw / iw, H / ih), sw = tw / s, sh = H / s;
            c.drawImage(f.img, (iw - sw) / 2, (ih - sh) / 2, sw, sh, i * tw, 0, tw + 1, H);
          });
        } else if (bg && bg.peaks && bg.peaks.length) {
          const p = bg.peaks, bars = Math.max(1, Math.floor(W / (3 * dpr))), bw = W / bars, mid = H / 2;
          const dim = ui.css('--faint') || '#999', hot = ui.css('--accent2') || '#f60';
          for (let i = 0; i < bars; i++) {
            const a = Math.floor(i * p.length / bars), b = Math.max(a + 1, Math.floor((i + 1) * p.length / bars));
            let v = 0;
            for (let j = a; j < b; j++) v = Math.max(v, p[j] || 0);
            const hgt = Math.max(dpr, v * H * 0.44);
            c.fillStyle = ranges && inRange((i + .5) / bars * d) ? hot : dim;
            c.fillRect(i * bw, mid - hgt, Math.max(dpr, bw - dpr), hgt * 2);
          }
        }
      });
    };
    tl.wave = (peaks) => { bg = { peaks: peaks || [] }; tl.paint(); };
    tl.frames = (frames) => { bg = { frames }; tl.paint(); };
    tl.render = () => {
      const parts = [];
      if (shade && tl.ranges[0]) {
        parts.push(`<div class="shade" style="left:0;width:${pct(tl.ranges[0].start)}"></div>`);
        parts.push(`<div class="shade" style="left:${pct(tl.ranges[0].end)};right:0"></div>`);
      }
      tl.ranges.forEach((r, i) => parts.push(`<div class="sel${i === tl.sel || ranges === 'one' ? ' on' : ''}" data-r="${i}" style="left:${pct(r.start)};width:${pct(r.end - r.start)}"><i class="grip" data-g="start"></i><i class="grip" data-g="end"></i></div>`));
      tl.markers.forEach((m, i) => parts.push(`<div class="mk${i === tl.msel && editM() ? ' on' : ''}${editM() ? ' edit' : ''}" data-m="${i}" style="left:${pct(m)}"></div>`));
      layer.innerHTML = parts.join('');
      if (bg && bg.peaks) tl.paint();
    };
    tl.addMarker = (t) => {
      if (t < 0.1 || t > d - 0.1 || tl.markers.some((m) => Math.abs(m - t) < 0.15)) return false;
      tl.markers.push(t);
      tl.markers.sort((a, b) => a - b);
      tl.msel = tl.markers.indexOf(t);
      tl.render();
      onChange && onChange();
      return true;
    };
    tl.removeSelected = () => {
      if (ranges === 'many' && tl.sel >= 0) { tl.ranges.splice(tl.sel, 1); tl.sel = -1; }
      else if (editM() && tl.msel >= 0) { tl.markers.splice(tl.msel, 1); tl.msel = -1; }
      else return false;
      tl.render();
      onChange && onChange();
      onSelect && onSelect();
      return true;
    };
    let drag = null;
    el.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      const t = tl.timeAt(e.clientX);
      const g = e.target.closest('.grip'), s = e.target.closest('.sel'), m = e.target.closest('.mk');
      drag = { x0: e.clientX, t0: t, moved: false, edited: false, kind: 'empty' };
      if (g && s) Object.assign(drag, { kind: 'grip', i: +s.dataset.r, side: g.dataset.g });
      else if (m && editM()) Object.assign(drag, { kind: 'marker', i: +m.dataset.m });
      else if (m) Object.assign(drag, { kind: 'seek', t0: tl.markers[+m.dataset.m] });
      else if (s && ranges === 'many') Object.assign(drag, { kind: 'move', i: +s.dataset.r, r0: { ...tl.ranges[+s.dataset.r] } });
      if (drag.kind === 'grip' || drag.kind === 'move') { tl.sel = drag.i; tl.msel = -1; tl.render(); onSelect && onSelect(); }
      if (drag.kind === 'marker') { tl.msel = drag.i; tl.sel = -1; tl.render(); onSelect && onSelect(); }
      el.setPointerCapture(e.pointerId);
      e.preventDefault();
    });
    el.addEventListener('pointermove', (e) => {
      if (!drag) return;
      if (!drag.moved && Math.abs(e.clientX - drag.x0) < 3) return;
      drag.moved = true;
      const t = tl.timeAt(e.clientX);
      if (drag.kind === 'empty' && ranges === 'many') {
        tl.ranges.push({ start: Math.min(t, drag.t0), end: Math.max(t, drag.t0) });
        tl.sel = tl.ranges.length - 1;
        Object.assign(drag, { kind: 'grip', i: tl.sel, side: t >= drag.t0 ? 'end' : 'start' });
        onSelect && onSelect();
      }
      if (drag.kind === 'grip') {
        const r = tl.ranges[drag.i];
        if (drag.side === 'start') r.start = ui.clamp(t, 0, r.end - MIN); else r.end = ui.clamp(t, r.start + MIN, d);
        onSeek && onSeek(drag.side === 'start' ? r.start : r.end);
        drag.edited = true;
      } else if (drag.kind === 'marker') {
        tl.markers[drag.i] = ui.clamp(t, 0.1, d - 0.1);
        onSeek && onSeek(tl.markers[drag.i]);
        drag.edited = true;
      } else if (drag.kind === 'move') {
        const len = drag.r0.end - drag.r0.start, st = ui.clamp(drag.r0.start + t - drag.t0, 0, d - len);
        Object.assign(tl.ranges[drag.i], { start: st, end: st + len });
        drag.edited = true;
      } else onSeek && onSeek(t);
      tl.render();
      if (drag.edited) onChange && onChange();
    });
    const up = () => {
      if (!drag) return;
      const dr = drag;
      drag = null;
      if (dr.moved) {
        if (dr.kind === 'marker') {
          const v = tl.markers[dr.i];
          tl.markers.sort((a, b) => a - b);
          tl.msel = tl.markers.indexOf(v);
          tl.render();
          onChange && onChange();
        }
        return;
      }
      if (dr.kind === 'marker') { onSeek && onSeek(tl.markers[dr.i]); return; }
      if (dr.kind === 'empty' && (tl.sel >= 0 || tl.msel >= 0) && ranges === 'many') { tl.sel = -1; tl.render(); onSelect && onSelect(); }
      if (dr.kind === 'empty' && editM()) tl.addMarker(dr.t0);
      onSeek && onSeek(dr.t0);
    };
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
    document.addEventListener('keydown', (e) => {
      if ((e.key === 'Delete' || e.key === 'Backspace') && !ui.typing(e) && el.isConnected && tl.removeSelected()) e.preventDefault();
    });
    new ResizeObserver(() => tl.paint()).observe(el);
    ui.onTheme(tl.paint);
    tl.head(0);
    return tl;
  },

  // Player, transport and timeline for one audio or video file. Throws when the file can't be read.
  async media(ctx, opts = {}) {
    const file = ctx.files[0];
    const info = await sd.call('media_probe', file.path);
    const dur = +info.duration;
    if (!(dur > 0)) throw new Error("This file doesn't have a length ShiftDrop can read");
    const isVideo = !!info.has_video && ctx.kind !== 'Audio' && info.width > 0 && info.height > 0;
    const step = isVideo ? 1 / (info.fps > 0 ? info.fps : 30) : 0.1;
    const m = { info, dur, isVideo, step, t: 0, onTime: [], onLayout: [], playing: false };
    const root = ui.el('div', 'mstage' + (isVideo ? '' : ' audio'));
    const view = ui.el('div', 'mview');
    const bar = ui.el('div', 'transport', `<button class="icon play" title="Play or pause (Space)">&#xE768;</button>
      <button class="icon" data-step="-1" title="${isVideo ? 'Previous frame' : 'Back 0.1 s'} (Left arrow)">&#xE76B;</button>
      <button class="icon" data-step="1" title="${isVideo ? 'Next frame' : 'Forward 0.1 s'} (Right arrow)">&#xE76C;</button>
      <span class="tc"><b>0:00.00</b><span class="faint"> / ${ui.tc(dur)}</span></span><span class="spacer"></span><span class="slot row"></span>`);
    const tl = ui.timeline(dur, { ...opts, onSeek: (t) => { m.pause(); m.seek(t); } });
    if (isVideo) root.append(view, bar, tl.el, tl.ticks);
    else {
      const col = ui.el('div', 'wavecol');
      col.append(tl.el, tl.ticks);
      view.append(col);
      tl.el.classList.add('tall');
      root.append(view, bar);
    }
    ctx.stage.append(root);
    Object.assign(m, { root, view, bar, tl, slot: $('.slot', bar) });

    let src = null;
    try { src = ui.url(await sd.call('media_playable', file.path)); } catch { src = null; }
    const media = document.createElement(isVideo ? 'video' : 'audio');
    media.preload = 'auto';
    m.media = media;
    m.canPlay = !!src;
    const playBtn = $('.play', bar);
    const tcEl = $('.tc b', bar);

    const wrap = ui.el('div', 'canvas-wrap'), still = ui.el('img', 'still'), ov = ui.el('div', 'overlay');
    m.wrap = wrap;
    m.overlay = ov;
    let k = 1;
    m.k = () => k;
    const loadFrame = ui.debounce(async (t) => {
      try {
        const u = ui.url(await sd.call('media_frame', file.path, t, 1280));
        if (!u) throw new Error();
        still.src = u;
        wrap.classList.remove('blank');
      } catch { wrap.classList.add('blank'); }
    }, 120);
    const stills = () => {
      m.canPlay = false;
      playBtn.disabled = true;
      if (!isVideo || wrap.contains(still)) return;
      media.remove();
      wrap.prepend(still);
      loadFrame(m.t);
    };
    if (isVideo) {
      wrap.append(media, ov);
      view.append(wrap);
      still.onerror = () => wrap.classList.add('blank');
    }
    if (src) media.src = src; else stills();
    media.addEventListener('error', () => { if (m.canPlay) { stills(); ui.status("This file can't play here, so you'll see still frames"); } });

    const layout = () => {
      if (!isVideo) return;
      const r = view.getBoundingClientRect();
      k = ui.fit(info.width, info.height, r.width - 24, r.height - 24, 2);
      wrap.style.width = Math.round(info.width * k) + 'px';
      wrap.style.height = Math.round(info.height * k) + 'px';
      m.onLayout.forEach((f) => f());
    };
    new ResizeObserver(layout).observe(view);

    const fire = () => {
      tl.head(m.t);
      tcEl.textContent = ui.tc(m.t);
      m.onTime.forEach((f) => f(m.t));
    };
    let stopAt = null;
    m.seek = (t) => {
      m.t = ui.clamp(+t || 0, 0, dur);
      if (m.canPlay) { try { media.currentTime = m.t; } catch { /* not seekable yet */ } }
      else if (isVideo) loadFrame(m.t);
      fire();
    };
    m.play = () => {
      if (!m.canPlay) return;
      if (m.t >= dur - 0.02) m.seek(0);
      media.play().catch(() => {});
    };
    m.pause = () => { stopAt = null; if (!media.paused) media.pause(); };
    m.toggle = () => media.paused ? m.play() : m.pause();
    m.playRange = (a, b) => {
      if (!m.canPlay) return;
      m.seek(a);
      stopAt = b;
      media.play().catch(() => {});
    };
    const loop = () => {
      if (media.paused) return;
      m.t = media.currentTime;
      if (stopAt != null && m.t >= stopAt) { m.t = stopAt; media.pause(); stopAt = null; }
      fire();
      requestAnimationFrame(loop);
    };
    media.addEventListener('play', () => { m.playing = true; playBtn.innerHTML = '&#xE769;'; requestAnimationFrame(loop); });
    media.addEventListener('pause', () => { m.playing = false; playBtn.innerHTML = '&#xE768;'; fire(); });
    playBtn.onclick = () => m.toggle();
    bar.querySelectorAll('[data-step]').forEach((b) => b.onclick = () => { m.pause(); m.seek(m.t + +b.dataset.step * step); });
    m.button = (html, title, fn, cls = '') => {
      const b = ui.el('button', cls, html);
      b.title = title;
      b.onclick = fn;
      m.slot.append(b);
      return b;
    };
    document.addEventListener('keydown', (e) => {
      if (ui.typing(e) || e.ctrlKey || e.altKey || e.metaKey || !root.isConnected) return;
      if (e.key === ' ') {
        e.preventDefault();
        if (document.activeElement && document.activeElement.blur) document.activeElement.blur();
        m.toggle();
      } else if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
        e.preventDefault();
        m.pause();
        m.seek(m.t + (e.key === 'ArrowLeft' ? -1 : 1) * (e.shiftKey ? 1 : step));
      } else if (e.key === 'Home') { m.pause(); m.seek(0); } else if (e.key === 'End') { m.pause(); m.seek(dur); }
    });

    const wave = () => sd.call('media_waveform', file.path, 1200).then((p) => tl.wave(p)).catch(() => tl.wave([]));
    if (isVideo) {
      const frames = Array.from({ length: 10 }, (_, i) => ({ t: (i + .5) / 10 * dur, img: null }));
      const q = ui.queue(2);
      let failed = false;
      tl.frames(frames);
      for (const f of frames) {
        q(async () => {
          if (failed) return;
          f.img = await ui.img(await sd.call('media_frame', file.path, f.t, 160));
          tl.paint();
        }).catch(() => { if (!failed) { failed = true; if (info.has_audio) wave(); } });
      }
    } else wave();
    layout();
    fire();
    return m;
  },

  // Squeeze mode picker shared by the compress windows. get() returns the Squeeze JSON or null.
  squeeze({ modes, level = 'Medium', size = 0, units = ['KB', 'MB'], levels, onChange }) {
    const labels = { quality: 'Quality', percent: 'Size %', target_kb: 'Target', level: 'Level' };
    let mode = 'level';
    const fields = {};
    const show = () => {
      for (const k in fields) {
        const f = fields[k];
        f.hidden = k !== mode;
        f.classList.remove('rise');
        if (k === mode) { void f.offsetWidth; f.classList.add('rise'); }
      }
    };
    ui.seg('Squeeze', modes.map((v) => [v, labels[v]]), mode, (v) => { mode = v; show(); onChange(); });
    const lv = ui.options('', ['Light', 'Medium', 'Strong'].map((v) => [v, v, levels[v]]), level, (v) => { level = v; onChange(); });
    fields.level = lv.el;
    let q = null, pc = null;
    if (modes.includes('quality')) {
      q = ui.range('Quality', 1, 100, 80, 1, (v) => v < 50 ? `${v} · small` : v < 80 ? `${v} · balanced` : `${v} · high`);
      q.addEventListener('input', onChange);
      fields.quality = q.closest('.field');
    }
    pc = ui.range('Output size', 5, 95, 50, 1, (v) => `${v}% of the original`);
    pc.addEventListener('input', onChange);
    fields.percent = pc.closest('.field');
    let unit = units.includes('MB') && (size >= 2 * 1024 * 1024 || !units.includes('KB')) ? 'MB' : 'KB';
    const half = size / 2 / (unit === 'MB' ? 1024 * 1024 : 1024);
    const start = size ? (half >= 10 ? Math.round(half) : Math.max(0.1, Math.round(half * 10) / 10)) : (unit === 'MB' ? 10 : 500);
    const tf = ui.field('Target size', `<div class="num"><input type="number" min="0.01" step="any" value="${start}">${units.length > 1
      ? `<div class="seg sm">${units.map((u) => `<button data-u="${u}" class="${u === unit ? 'on' : ''}">${u}</button>`).join('')}</div>`
      : `<span class="dim">${units[0]}</span>`}</div>`);
    const tIn = $('input', tf);
    tIn.addEventListener('input', onChange);
    tf.querySelectorAll('[data-u]').forEach((b) => b.onclick = () => {
      if (b.dataset.u === unit) return;
      const v = parseFloat(tIn.value);
      unit = b.dataset.u;
      if (v > 0) tIn.value = unit === 'MB' ? Math.round(v / 1024 * 100) / 100 : Math.round(v * 1024);
      tf.querySelectorAll('[data-u]').forEach((x) => x.classList.toggle('on', x === b));
      onChange();
    });
    fields.target_kb = tf;
    show();
    const kb = () => {
      const v = parseFloat(String(tIn.value).replace(',', '.'));
      return isFinite(v) && v > 0 ? Math.round(unit === 'MB' ? v * 1024 : v) : 0;
    };
    return {
      mode: () => mode,
      kb,
      get() {
        if (mode === 'quality') return { mode, quality: +q.value };
        if (mode === 'percent') return { mode, percent: +pc.value };
        if (mode === 'target_kb') return kb() >= 1 ? { mode, kb: kb() } : null;
        return { mode: 'level', level };
      },
    };
  },

  icons: {
    select: svg('<path d="M5.5 3.5l9.5 6.2-4.4 1-2.4 4.6z"/>'),
    arrow: svg('<path d="M4 16L15.5 4.5M8.5 4h7.5v7.5"/>'),
    line: svg('<path d="M4 16L16 4"/>'),
    rect: svg('<rect x="3.5" y="5" width="13" height="10" rx="2"/>'),
    ellipse: svg('<ellipse cx="10" cy="10" rx="7" ry="5.5"/>'),
    pen: svg('<path d="M3 14.5c2.5-.5 2.7-6 5.5-6s1.6 5.5 4.6 4.6S15.5 6 17 5"/>'),
    highlight: svg('<rect x="3" y="6.5" width="14" height="7" rx="1.5" fill="currentColor" opacity=".3" stroke="none"/><path d="M3 15.5h14"/>'),
    text: svg('<path d="M4.5 5h11M10 5v11"/>'),
    callout: svg('<circle cx="10" cy="10" r="7"/><path d="M8.6 7.6L10.4 6.5V13.6"/>'),
    magnify: svg('<circle cx="8.5" cy="8.5" r="5"/><path d="M12.3 12.3L16.5 16.5M6.4 8.5h4.2M8.5 6.4v4.2"/>'),
    compare: svg('<rect x="3" y="4" width="14" height="12" rx="2"/><path d="M10 4v12"/><path d="M3 4h7v12H3z" fill="currentColor" opacity=".3" stroke="none"/>'),
    grip: svg('<path d="M7 5.5h.01M13 5.5h.01M7 10h.01M13 10h.01M7 14.5h.01M13 14.5h.01" stroke-width="2.6"/>'),
  },
};

new MutationObserver(() => requestAnimationFrame(() => themeFns.forEach((f) => f())))
  .observe(document.documentElement, { attributes: true, attributeFilter: ['class', 'style'] });
for (const t of ['input', 'change', 'pointerup', 'keyup', 'click']) document.addEventListener(t, () => ui.check(), true);

sd.on('init', async (m) => {
  const key = m.editor;
  const f = m.files[0];
  $('#title').textContent = m.title;
  $('#subtitle').textContent = m.files.length > 1 ? `${m.files.length} files` : `${f.name} · ${sd.fmtSize(f.size)}`;
  const ctx = {
    ...m,
    stage: $('#stage'),
    panel: $('#panel'),
    url: (p) => {
      const norm = (s) => s.replace(/\//g, '\\').replace(/\\+$/, '').toLowerCase();
      const np = p.replace(/\//g, '\\');
      for (const [host, dir] of Object.entries(m.hosts)) {
        const nd = norm(dir);
        const baseLen = dir.replace(/[\\/]+$/, '').length;
        if (np.toLowerCase().startsWith(nd + '\\')) return `https://${host}/` + np.slice(baseLen + 1).split('\\').map(encodeURIComponent).join('/');
      }
      return null;
    },
  };
  ui.url = ctx.url;
  ui.busy(true);
  try {
    await new Promise((res, rej) => {
      const s = document.createElement('script');
      s.src = `tools/${key}.js`;
      s.onload = res;
      s.onerror = () => rej(new Error("This tool's window is missing"));
      document.body.append(s);
    });
    const ed = Editors[key];
    if (ed.wide) $('#body').classList.add('wide');
    if (ed.applyLabel) $('#apply').textContent = ed.applyLabel;
    current = await ed.mount(ctx);
  } catch (e) {
    current = null;
    ctx.stage.replaceChildren();
    ctx.panel.replaceChildren();
    $('#toolbar').replaceChildren();
    $('#body').classList.add('wide');
    ui.empty(ctx.stage, "Couldn't open this file", 'Nothing was changed. Check that the file opens in another app, then try again.');
    ui.status(e.message);
  }
  ui.busy(false);
  ui.check();
});

let sent = false;
$('#cancel').onclick = () => sd.post('close');
$('#apply').onclick = async () => {
  if (!current || sent) return;
  if (current.valid && current.valid() !== true) { ui.check(); return; }
  sent = true;
  setTimeout(() => sent = false, 1500);
  const p = await current.params();
  sd.post('apply', { params: p });
};
document.addEventListener('keydown', (e) => {
  if (e.key !== 'Enter' || e.defaultPrevented) return;
  if (e.ctrlKey || e.target === document.body || (e.target.matches && e.target.matches('#panel input[type=text]'))) $('#apply').click();
});
