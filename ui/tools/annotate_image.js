Editors.annotate_image = {
  async mount(ctx) {
    const file = ctx.files[0];
    const [img, dims] = await Promise.all([ui.preview(file.path, 2000), sd.call('image_dimensions', file.path).catch(() => null)]);
    const W = dims ? dims[0] : img.naturalWidth, H = dims ? dims[1] : img.naturalHeight;
    const U = Math.max(W, H) / 1000;
    const COLORS = ['#ff3b30', '#ff9500', '#ffcc00', '#34c759', '#0a84ff', '#af52de', '#ffffff', '#1c1c1e'];
    const WIDTHS = { s: 3, m: 6, l: 12 }, SIZES = { s: 16, m: 24, l: 38 };
    const HIGHLIGHT_ALPHA = 110;
    const TOOLS = [
      ['select', 'Select and move (V)', 'v', 'Click a mark to select it, drag to move it'],
      ['arrow', 'Arrow (A)', 'a', 'Drag to draw an arrow. Hold Shift to snap the angle'],
      ['line', 'Line (L)', 'l', 'Drag to draw a line. Hold Shift to snap the angle'],
      ['rect', 'Rectangle (R)', 'r', 'Drag to draw a rectangle. Hold Shift for a square'],
      ['ellipse', 'Ellipse (E)', 'e', 'Drag to draw an ellipse. Hold Shift for a circle'],
      ['pen', 'Pen (P)', 'p', 'Draw freely'],
      ['highlight', 'Highlighter (H)', 'h', 'Drag over what to highlight'],
      ['text', 'Text (T)', 't', 'Click where the text goes. Enter finishes, Shift+Enter adds a line'],
      ['callout', 'Numbered callout (N)', 'n', 'Click to drop numbered callouts in order'],
      ['magnify', 'Magnifier (M)', 'm', 'Click the spot to enlarge, then drag the lens or its source'],
    ];
    const st = { tool: 'arrow', color: COLORS[0], width: 'm', size: 'm', fill: false, radius: 8, bg: false, zoom: 2, lens: 90 };
    let marks = [], sel = -1, drag = null, editing = null, k = 1;
    const hist = ['[]'];
    let hi = 0;

    const wrap = ui.el('div', 'canvas-wrap annot');
    const cv = ui.el('canvas');
    const ov = ui.el('div', 'overlay');
    wrap.append(cv, ov);
    ctx.stage.append(wrap);

    const r1 = (x) => Math.round(x * 10) / 10;
    const css = (c) => `rgba(${c.r},${c.g},${c.b},${(c.a / 255).toFixed(3)})`;
    const light = (c) => 0.299 * c.r + 0.587 * c.g + 0.114 * c.b > 165;
    const bgFor = (hex) => light(ui.rgba(hex)) ? { r: 28, g: 28, b: 30, a: 225 } : { r: 255, g: 255, b: 255, a: 235 };
    const clone = (m) => JSON.parse(JSON.stringify(m));
    const norm = (a, b) => ({ x: Math.min(a[0], b[0]), y: Math.min(a[1], b[1]), w: Math.abs(a[0] - b[0]), h: Math.abs(a[1] - b[1]) });
    const square = (a, b) => { const s = Math.max(Math.abs(b[0] - a[0]), Math.abs(b[1] - a[1])); return norm(a, [a[0] + Math.sign(b[0] - a[0] || 1) * s, a[1] + Math.sign(b[1] - a[1] || 1) * s]); };
    const snap = (a, b) => {
      const ang = Math.round(Math.atan2(b[1] - a[1], b[0] - a[0]) / (Math.PI / 4)) * (Math.PI / 4), len = Math.hypot(b[0] - a[0], b[1] - a[1]);
      return [a[0] + Math.cos(ang) * len, a[1] + Math.sin(ang) * len];
    };
    const meas = ui.el('canvas').getContext('2d');
    const font = (size, w = 600) => `${w} ${size}px "Segoe UI Variable Display", "Segoe UI", sans-serif`;
    const textBox = (m) => {
      meas.font = font(m.size);
      const lines = m.text.split('\n');
      const w = Math.max(m.size * 0.3, ...lines.map((l) => meas.measureText(l).width));
      const pad = m.background ? m.size * 0.35 : 0;
      return { x: m.at[0] - pad, y: m.at[1] - pad, w: w + pad * 2, h: lines.length * m.size * 1.25 + pad * 2 };
    };
    function bounds(m) {
      switch (m.kind) {
        case 'arrow': case 'line': return norm(m.from, m.to);
        case 'pen': {
          let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
          for (const [x, y] of m.points) { x0 = Math.min(x0, x); y0 = Math.min(y0, y); x1 = Math.max(x1, x); y1 = Math.max(y1, y); }
          return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
        }
        case 'text': return textBox(m);
        case 'callout': return { x: m.at[0] - m.size / 2, y: m.at[1] - m.size / 2, w: m.size, h: m.size };
        case 'magnify': return { x: m.at[0] - m.radius, y: m.at[1] - m.radius, w: m.radius * 2, h: m.radius * 2 };
        default: return m.rect;
      }
    }
    const segDist = (p, a, b) => {
      const dx = b[0] - a[0], dy = b[1] - a[1], l = dx * dx + dy * dy;
      const t = l ? ui.clamp(((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l, 0, 1) : 0;
      return Math.hypot(p[0] - a[0] - t * dx, p[1] - a[1] - t * dy);
    };
    const inBox = (p, b, pad) => p[0] >= b.x - pad && p[0] <= b.x + b.w + pad && p[1] >= b.y - pad && p[1] <= b.y + b.h + pad;
    const inSource = (m, p) => m.kind === 'magnify' && Math.hypot(p[0] - m.source[0], p[1] - m.source[1]) <= m.radius / m.zoom + 6 / k;
    function hit(m, p) {
      const tol = 6 / k;
      switch (m.kind) {
        case 'arrow': case 'line': return segDist(p, m.from, m.to) <= m.width / 2 + tol;
        case 'pen': return m.points.some((q, i) => segDist(p, m.points[Math.max(0, i - 1)], q) <= m.width / 2 + tol);
        case 'ellipse': {
          const r = m.rect, rx = r.w / 2 + tol, ry = r.h / 2 + tol;
          return ((p[0] - r.x - r.w / 2) / rx) ** 2 + ((p[1] - r.y - r.h / 2) / ry) ** 2 <= 1;
        }
        case 'callout': return Math.hypot(p[0] - m.at[0], p[1] - m.at[1]) <= m.size / 2 + tol;
        case 'magnify': return Math.hypot(p[0] - m.at[0], p[1] - m.at[1]) <= m.radius + tol;
        default: return inBox(p, bounds(m), tol);
      }
    }
    const topHit = (p) => { for (let i = marks.length - 1; i >= 0; i--) if (hit(marks[i], p) || inSource(marks[i], p) && i === sel) return i; return -1; };
    function handles(m) {
      switch (m.kind) {
        case 'arrow': case 'line': return { from: m.from, to: m.to };
        case 'rect': case 'ellipse': case 'highlight': { const r = m.rect; return { nw: [r.x, r.y], ne: [r.x + r.w, r.y], sw: [r.x, r.y + r.h], se: [r.x + r.w, r.y + r.h] }; }
        case 'magnify': return { size: [m.at[0] + m.radius * Math.SQRT1_2, m.at[1] + m.radius * Math.SQRT1_2] };
        default: return {};
      }
    }
    const handleAt = (m, p) => {
      for (const [n, q] of Object.entries(handles(m))) if (Math.hypot(p[0] - q[0], p[1] - q[1]) <= 10 / k) return n;
      return inSource(m, p) ? 'source' : null;
    };

    function smooth(c, pts) {
      c.beginPath();
      c.moveTo(pts[0][0], pts[0][1]);
      if (pts.length < 3) { for (const p of pts.slice(1)) c.lineTo(p[0], p[1]); return; }
      for (let i = 1; i < pts.length - 1; i++) c.quadraticCurveTo(pts[i][0], pts[i][1], (pts[i][0] + pts[i + 1][0]) / 2, (pts[i][1] + pts[i + 1][1]) / 2);
      const l = pts[pts.length - 1];
      c.lineTo(l[0], l[1]);
    }
    // Chaikin corner cutting so the saved strokes are as smooth as the preview.
    function chaikin(pts) {
      const simple = [pts[0]];
      for (const p of pts.slice(1)) { const l = simple[simple.length - 1]; if (Math.hypot(p[0] - l[0], p[1] - l[1]) * k >= 1.5) simple.push(p); }
      if (simple.length < 3) return simple.length > 1 ? simple : [pts[0], pts[pts.length - 1]];
      let out = simple;
      for (let n = 0; n < 2; n++) {
        const next = [out[0]];
        for (let i = 0; i < out.length - 1; i++) {
          const [a, b] = [out[i], out[i + 1]];
          next.push([a[0] * 0.75 + b[0] * 0.25, a[1] * 0.75 + b[1] * 0.25], [a[0] * 0.25 + b[0] * 0.75, a[1] * 0.25 + b[1] * 0.75]);
        }
        next.push(out[out.length - 1]);
        out = next;
      }
      return out;
    }

    function drawMark(c, m, s) {
      c.save();
      c.setTransform(s, 0, 0, s, 0, 0);
      c.lineCap = 'round';
      c.lineJoin = 'round';
      const col = m.color ? css(m.color) : '#fff';
      c.strokeStyle = col;
      c.fillStyle = col;
      switch (m.kind) {
        case 'line':
          c.lineWidth = m.width;
          c.beginPath(); c.moveTo(m.from[0], m.from[1]); c.lineTo(m.to[0], m.to[1]); c.stroke();
          break;
        case 'arrow': {
          const [x1, y1] = m.from, [x2, y2] = m.to, a = Math.atan2(y2 - y1, x2 - x1), len = Math.hypot(x2 - x1, y2 - y1);
          const hl = Math.min(Math.max(m.width * 3.6, 10 * U), len * 0.7);
          c.lineWidth = m.width;
          c.beginPath(); c.moveTo(x1, y1); c.lineTo(x2 - Math.cos(a) * hl * 0.7, y2 - Math.sin(a) * hl * 0.7); c.stroke();
          c.beginPath();
          c.moveTo(x2, y2);
          c.lineTo(x2 - hl * Math.cos(a - 0.42), y2 - hl * Math.sin(a - 0.42));
          c.lineTo(x2 - hl * Math.cos(a + 0.42), y2 - hl * Math.sin(a + 0.42));
          c.closePath();
          c.fill();
          break;
        }
        case 'rect': {
          const r = m.rect;
          c.lineWidth = m.width;
          c.beginPath();
          c.roundRect(r.x, r.y, r.w, r.h, Math.max(0, Math.min(m.radius, r.w / 2, r.h / 2)));
          if (m.fill) { c.fillStyle = css(m.fill); c.fill(); }
          c.stroke();
          break;
        }
        case 'ellipse': {
          const r = m.rect;
          c.lineWidth = m.width;
          c.beginPath();
          c.ellipse(r.x + r.w / 2, r.y + r.h / 2, r.w / 2, r.h / 2, 0, 0, Math.PI * 2);
          if (m.fill) { c.fillStyle = css(m.fill); c.fill(); }
          c.stroke();
          break;
        }
        case 'pen':
          c.lineWidth = m.width;
          smooth(c, m.points);
          c.stroke();
          break;
        case 'highlight':
          c.globalCompositeOperation = 'multiply';
          c.fillRect(m.rect.x, m.rect.y, m.rect.w, m.rect.h);
          break;
        case 'text': {
          const b = textBox(m);
          if (m.background) { c.fillStyle = css(m.background); c.beginPath(); c.roundRect(b.x, b.y, b.w, b.h, m.size * 0.45); c.fill(); }
          c.fillStyle = col;
          c.font = font(m.size);
          c.textBaseline = 'top';
          m.text.split('\n').forEach((l, i) => c.fillText(l, m.at[0], m.at[1] + i * m.size * 1.25 + m.size * 0.08));
          break;
        }
        case 'callout': {
          const r = m.size / 2;
          c.shadowColor = 'rgba(0,0,0,.3)';
          c.shadowBlur = r * 0.35 * s;
          c.shadowOffsetY = r * 0.08 * s;
          c.beginPath(); c.arc(m.at[0], m.at[1], r, 0, Math.PI * 2); c.fill();
          c.shadowColor = 'transparent';
          c.fillStyle = light(m.color) ? '#1c1c1e' : '#fff';
          c.font = font(m.size * 0.56, 700);
          c.textAlign = 'center';
          c.textBaseline = 'middle';
          c.fillText(String(m.number), m.at[0], m.at[1] + m.size * 0.03);
          break;
        }
        case 'magnify': {
          const [ax, ay] = m.at, [sx, sy] = m.source, r = m.radius;
          c.save();
          c.beginPath(); c.arc(ax, ay, r, 0, Math.PI * 2); c.clip();
          c.translate(ax, ay); c.scale(m.zoom, m.zoom); c.translate(-sx, -sy);
          c.drawImage(img, 0, 0, W, H);
          c.restore();
          c.shadowColor = 'rgba(0,0,0,.35)';
          c.shadowBlur = r * 0.12 * s;
          c.lineWidth = Math.max(2 * U, r * 0.045);
          c.strokeStyle = '#fff';
          c.beginPath(); c.arc(ax, ay, r, 0, Math.PI * 2); c.stroke();
          break;
        }
      }
      c.restore();
    }
    function drawSel(c, m, s) {
      const px = cv.width / Math.max(1, parseFloat(cv.style.width) || cv.width);
      const acc = ui.css('--accent2') || '#ff621f';
      c.save();
      c.setTransform(1, 0, 0, 1, 0, 0);
      if (m.kind === 'magnify') {
        const rs = m.radius / m.zoom;
        c.strokeStyle = 'rgba(255,255,255,.9)';
        c.lineWidth = 1.5 * px;
        c.setLineDash([4 * px, 3 * px]);
        c.beginPath(); c.arc(m.source[0] * s, m.source[1] * s, rs * s, 0, Math.PI * 2); c.stroke();
        const a = Math.atan2(m.at[1] - m.source[1], m.at[0] - m.source[0]);
        c.beginPath();
        c.moveTo((m.source[0] + Math.cos(a) * rs) * s, (m.source[1] + Math.sin(a) * rs) * s);
        c.lineTo((m.at[0] - Math.cos(a) * m.radius) * s, (m.at[1] - Math.sin(a) * m.radius) * s);
        c.stroke();
      } else if (m.kind !== 'arrow' && m.kind !== 'line') {
        const b = bounds(m), pad = 5 * px;
        c.strokeStyle = acc;
        c.lineWidth = 1.5 * px;
        c.setLineDash([5 * px, 4 * px]);
        c.strokeRect(b.x * s - pad, b.y * s - pad, b.w * s + pad * 2, b.h * s + pad * 2);
      }
      c.setLineDash([]);
      for (const q of Object.values(handles(m))) {
        c.beginPath(); c.arc(q[0] * s, q[1] * s, 6 * px, 0, Math.PI * 2);
        c.fillStyle = '#fff'; c.fill();
        c.strokeStyle = acc; c.lineWidth = 2 * px; c.stroke();
      }
      c.restore();
    }
    let queued = false;
    function paint() {
      const c = cv.getContext('2d'), s = cv.width / W;
      c.setTransform(1, 0, 0, 1, 0, 0);
      c.globalAlpha = 1;
      c.globalCompositeOperation = 'source-over';
      c.clearRect(0, 0, cv.width, cv.height);
      c.drawImage(img, 0, 0, cv.width, cv.height);
      marks.forEach((m, i) => { if (!(editing && editing.i === i)) drawMark(c, m, s); });
      if (marks[sel] && !(editing && editing.i === sel)) drawSel(c, marks[sel], s);
    }
    const draw = () => {
      if (queued) return;
      queued = true;
      requestAnimationFrame(() => { queued = false; paint(); });
    };
    function place() {
      const r = ctx.stage.getBoundingClientRect(), dpr = devicePixelRatio || 1;
      k = ui.fit(W, H, r.width - 48, r.height - 48, 1.5);
      cv.style.width = W * k + 'px';
      cv.style.height = H * k + 'px';
      cv.width = Math.max(1, Math.round(W * k * dpr));
      cv.height = Math.max(1, Math.round(H * k * dpr));
      if (editing) styleText();
      paint();
    }

    const snapshot = () => JSON.stringify(marks);
    function commit() {
      const s = snapshot();
      if (s === hist[hi]) return;
      hist.length = hi + 1;
      hist.push(s);
      hi++;
      if (hist.length > 200) { hist.shift(); hi--; }
      buttons();
      ui.check();
    }
    const commitSoon = ui.debounce(commit, 350);
    function restore(i) {
      finishText(true);
      hi = i;
      marks = JSON.parse(hist[hi]);
      sel = -1;
      sync();
      draw();
      buttons();
      ui.check();
    }
    const undo = () => { finishText(true); commit(); if (hi > 0) restore(hi - 1); };
    const redo = () => { if (hi < hist.length - 1) restore(hi + 1); };
    const del = () => { if (sel < 0) return; marks.splice(sel, 1); sel = -1; sync(); draw(); commit(); };
    const nextNumber = () => marks.reduce((n, m) => m.kind === 'callout' ? Math.max(n, m.number) : n, 0) + 1;

    // text editing happens in a textarea laid over the mark
    function styleText() {
      const { ta, m } = editing, fs = m.size * k, pad = m.background ? m.size * 0.35 * k : 0;
      Object.assign(ta.style, {
        left: m.at[0] * k - pad + 'px', top: m.at[1] * k - pad + 'px', font: font(fs), lineHeight: '1.25', padding: pad + 'px',
        color: css(m.color), background: m.background ? css(m.background) : 'transparent', borderRadius: m.size * 0.45 * k + 'px',
      });
      meas.font = font(fs);
      const lines = ta.value.split('\n');
      ta.style.width = Math.max(fs * 2, ...lines.map((l) => meas.measureText(l).width + fs * 0.8)) + pad * 2 + 'px';
      ta.style.height = lines.length * fs * 1.25 + pad * 2 + 4 + 'px';
    }
    function startText(p, i = -1) {
      const m = i >= 0 ? marks[i] : { kind: 'text', at: p, text: '', size: SIZES[st.size] * U, color: ui.rgba(st.color), background: st.bg ? bgFor(st.color) : null };
      const ta = ui.el('textarea', 'tedit');
      ta.value = m.text;
      ta.spellcheck = false;
      ta.placeholder = 'Type here';
      if (i < 0) { marks.push(m); i = marks.length - 1; }
      editing = { i, m, ta, before: m.text };
      sel = i;
      ov.append(ta);
      styleText();
      ta.addEventListener('input', styleText);
      ta.addEventListener('keydown', (e) => {
        if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); finishText(false); }
        else if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); e.stopPropagation(); finishText(true); }
      });
      ta.addEventListener('blur', () => finishText(true));
      sync();
      draw();
      setTimeout(() => ta.focus(), 0);
    }
    function finishText(keep) {
      const ed = editing;
      if (!ed) return;
      editing = null;
      const text = ed.ta.value.replace(/\s+$/, '');
      ed.ta.remove();
      if (!keep) ed.m.text = ed.before;
      else ed.m.text = text;
      if (!ed.m.text.trim()) { marks.splice(marks.indexOf(ed.m), 1); sel = -1; }
      sync();
      draw();
      commit();
    }

    const pt = (e) => {
      const r = ov.getBoundingClientRect();
      return [ui.clamp((e.clientX - r.left) / k, 0, W), ui.clamp((e.clientY - r.top) / k, 0, H)];
    };
    function create(p) {
      const color = ui.rgba(st.color), width = WIDTHS[st.width] * U, rect = { x: p[0], y: p[1], w: 0, h: 0 };
      let m;
      switch (st.tool) {
        case 'arrow': case 'line': m = { kind: st.tool, from: p, to: p, color, width }; break;
        case 'rect': m = { kind: 'rect', rect, color, width, fill: st.fill ? color : null, radius: st.radius * U }; break;
        case 'ellipse': m = { kind: 'ellipse', rect, color, width, fill: st.fill ? color : null }; break;
        case 'pen': m = { kind: 'pen', points: [p], color, width }; break;
        case 'highlight': m = { kind: 'highlight', rect, color: ui.rgba(st.color, HIGHLIGHT_ALPHA) }; break;
        case 'callout': m = { kind: 'callout', at: p, number: nextNumber(), color, size: SIZES[st.size] * 1.25 * U }; break;
        case 'magnify': {
          const r = Math.min(st.lens * U, W / 3, H / 3), gap = r * 1.9;
          const side = p[0] + gap + r <= W ? 1 : -1, up = p[1] - gap - r >= 0 ? -1 : 1;
          m = { kind: 'magnify', at: [ui.clamp(p[0] + side * gap, r, W - r), ui.clamp(p[1] + up * gap, r, H - r)], source: p, radius: r, zoom: st.zoom };
          break;
        }
        default: return;
      }
      marks.push(m);
      sel = marks.length - 1;
      drag = { mode: 'create', p0: p, m, m0: clone(m), moved: false };
      sync();
      draw();
    }
    function moveBy(m, m0, dx, dy) {
      const sh = (q) => [ui.clamp(q[0] + dx, 0, W), ui.clamp(q[1] + dy, 0, H)];
      if (m0.from) { m.from = sh(m0.from); m.to = sh(m0.to); }
      if (m0.rect) m.rect = { ...m0.rect, x: ui.clamp(m0.rect.x + dx, 0, W - m0.rect.w), y: ui.clamp(m0.rect.y + dy, 0, H - m0.rect.h) };
      if (m0.points) m.points = m0.points.map((q) => [q[0] + dx, q[1] + dy]);
      if (m0.at) m.at = sh(m0.at);
    }
    function dragHandle(m, m0, h, p, dp, shift) {
      if (h === 'from' || h === 'to') { const other = h === 'from' ? m0.to : m0.from; m[h] = shift ? snap(other, p) : p; }
      else if (h === 'source') m.source = [ui.clamp(m0.source[0] + dp[0], 0, W), ui.clamp(m0.source[1] + dp[1], 0, H)];
      else if (h === 'size') m.radius = ui.clamp(Math.hypot(p[0] - m.at[0], p[1] - m.at[1]), 10 * U, Math.min(W, H) / 2);
      else {
        const r = m0.rect, opp = [h.includes('w') ? r.x + r.w : r.x, h.includes('n') ? r.y + r.h : r.y];
        m.rect = shift && m.kind !== 'highlight' ? square(opp, p) : norm(opp, p);
      }
    }
    ov.addEventListener('pointerdown', (e) => {
      if (e.button !== 0) return;
      if (editing) { finishText(true); return; }
      const p = pt(e), m = marks[sel];
      ov.setPointerCapture(e.pointerId);
      const h = m && handleAt(m, p);
      if (h) { drag = { mode: 'handle', h, p0: p, m0: clone(m), moved: false }; return; }
      if (st.tool === 'text') {
        const i = topHit(p);
        if (i >= 0 && marks[i].kind === 'text') startText(null, i); else startText(p);
        return;
      }
      if (st.tool === 'select' || (m && hit(m, p))) {
        const i = st.tool === 'select' ? topHit(p) : sel;
        sel = i;
        if (i >= 0) drag = { mode: 'move', p0: p, m0: clone(marks[i]), moved: false };
        sync();
        draw();
        return;
      }
      create(p);
    });
    ov.addEventListener('pointermove', (e) => {
      if (!drag) {
        const p = pt(e), m = marks[sel];
        ov.style.cursor = m && handleAt(m, p) ? 'grab' : (st.tool === 'select' ? (topHit(p) >= 0 ? 'move' : 'default') : st.tool === 'text' ? 'text' : 'crosshair');
        return;
      }
      const p = pt(e), dp = [p[0] - drag.p0[0], p[1] - drag.p0[1]];
      if (!drag.moved && Math.hypot(dp[0], dp[1]) * k < 2) return;
      drag.moved = true;
      const m = drag.mode === 'create' ? drag.m : marks[sel];
      if (!m) return;
      if (drag.mode === 'move') moveBy(m, drag.m0, dp[0], dp[1]);
      else if (drag.mode === 'handle') dragHandle(m, drag.m0, drag.h, p, dp, e.shiftKey);
      else switch (m.kind) {
        case 'arrow': case 'line': m.to = e.shiftKey ? snap(m.from, p) : p; break;
        case 'rect': case 'ellipse': m.rect = e.shiftKey ? square(drag.p0, p) : norm(drag.p0, p); break;
        case 'highlight': m.rect = norm(drag.p0, p); break;
        case 'pen': { const l = m.points[m.points.length - 1]; if (Math.hypot(p[0] - l[0], p[1] - l[1]) * k >= 1.5) m.points.push(p); break; }
        case 'callout': m.at = p; break;
        case 'magnify': m.at = [ui.clamp(drag.m0.at[0] + dp[0], 0, W), ui.clamp(drag.m0.at[1] + dp[1], 0, H)]; break;
      }
      draw();
    });
    const up = () => {
      const dr = drag;
      drag = null;
      if (!dr) return;
      if (dr.mode === 'create') {
        const m = dr.m;
        const gone = (m.from && Math.hypot(m.to[0] - m.from[0], m.to[1] - m.from[1]) * k < 4)
          || (m.rect && (m.rect.w * k < 4 || m.rect.h * k < 4));
        if (gone) { marks.splice(marks.indexOf(m), 1); sel = -1; sync(); draw(); return; }
        if (m.kind === 'pen') m.points = m.points.length > 1 ? chaikin(m.points) : [m.points[0], [m.points[0][0] + 0.1, m.points[0][1]]];
        draw();
        commit();
        return;
      }
      if (dr.moved) commit();
    };
    ov.addEventListener('pointerup', up);
    ov.addEventListener('pointercancel', up);
    ov.addEventListener('dblclick', (e) => {
      const i = topHit(pt(e));
      if (i >= 0 && marks[i].kind === 'text') startText(null, i);
    });

    // panel: shows the settings that matter for the current tool or selected mark
    let syncing = false;
    const applySel = (fn) => {
      const m = marks[sel];
      if (!m || editing || syncing) return;
      fn(m);
      draw();
      commitSoon();
    };
    const colour = ui.swatches('Colour', COLORS, st.color, (c) => {
      st.color = c;
      if (editing) { editing.m.color = ui.rgba(c); if (editing.m.background) editing.m.background = bgFor(c); styleText(); return; }
      applySel((m) => {
        if (m.color) m.color = ui.rgba(c, m.kind === 'highlight' ? HIGHLIGHT_ALPHA : 255);
        if (m.fill) m.fill = ui.rgba(c);
        if (m.background) m.background = bgFor(c);
      });
    });
    const stroke = ui.seg('Line width', [['s', 'Thin'], ['m', 'Medium'], ['l', 'Thick']], st.width, (v) => { st.width = v; applySel((m) => { if (m.width) m.width = WIDTHS[v] * U; }); });
    const radius = ui.range('Corner radius', 0, 40, st.radius, 1, (v) => v ? v + '' : 'Square');
    radius.addEventListener('input', () => { if (syncing) return; st.radius = +radius.value; applySel((m) => { if (m.kind === 'rect') m.radius = st.radius * U; }); });
    const fill = ui.toggle('Fill the shape', st.fill);
    fill.addEventListener('change', () => { st.fill = fill.checked; applySel((m) => { if (m.kind === 'rect' || m.kind === 'ellipse') m.fill = st.fill ? { ...m.color, a: 255 } : null; }); });
    const size = ui.seg('Size', [['s', 'Small'], ['m', 'Medium'], ['l', 'Large']], st.size, (v) => {
      st.size = v;
      if (editing) { editing.m.size = SIZES[v] * U; styleText(); return; }
      applySel((m) => { if (m.kind === 'text') m.size = SIZES[v] * U; if (m.kind === 'callout') m.size = SIZES[v] * 1.25 * U; });
    });
    const bg = ui.toggle('Background pill', st.bg);
    bg.addEventListener('change', () => {
      st.bg = bg.checked;
      if (editing) { editing.m.background = st.bg ? bgFor(st.color) : null; styleText(); return; }
      applySel((m) => { if (m.kind === 'text') m.background = st.bg ? bgFor(ui.hex(m.color)) : null; });
    });
    const zoom = ui.range('Zoom', 1.5, 4, st.zoom, 0.25, (v) => v + '×');
    zoom.addEventListener('input', () => { if (syncing) return; st.zoom = +zoom.value; applySel((m) => { if (m.kind === 'magnify') m.zoom = st.zoom; }); });
    const lens = ui.range('Lens size', 40, 220, st.lens, 5, (v) => v < 80 ? 'Small' : v < 150 ? 'Medium' : 'Large');
    lens.addEventListener('input', () => { if (syncing) return; st.lens = +lens.value; applySel((m) => { if (m.kind === 'magnify') m.radius = Math.min(st.lens * U, W / 3, H / 3); }); });
    const next = ui.note('');
    ui.note('Ctrl+Z undoes, Delete removes the selected mark. Double-click text to edit it.');
    const SHOW = {
      colour: (t) => t !== 'magnify', stroke: (t) => ['arrow', 'line', 'rect', 'ellipse', 'pen'].includes(t),
      radius: (t) => t === 'rect', fill: (t) => t === 'rect' || t === 'ellipse', size: (t) => t === 'text' || t === 'callout',
      bg: (t) => t === 'text', zoom: (t) => t === 'magnify', lens: (t) => t === 'magnify', next: (t) => t === 'callout',
    };
    const fields = { colour: colour.el, stroke: stroke.el, radius: radius.closest('.field'), fill: fill.closest('.field'), size: size.el, bg: bg.closest('.field'), zoom: zoom.closest('.field'), lens: lens.closest('.field'), next };
    const near = (val, table, f = 1) => Object.entries(table).reduce((a, [n, x]) => Math.abs(x * f * U - val) < Math.abs(table[a] * f * U - val) ? n : a, 'm');
    function sync() {
      const m = editing ? editing.m : marks[sel];
      const t = m ? m.kind : st.tool;
      for (const [n, el] of Object.entries(fields)) el.hidden = !SHOW[n](t);
      syncing = true;
      if (m) {
        if (m.color) colour.set(ui.hex(m.color));
        if (m.width) stroke.set(near(m.width, WIDTHS));
        if (m.kind === 'text') { size.set(near(m.size, SIZES)); bg.checked = !!m.background; }
        if (m.kind === 'callout') size.set(near(m.size, SIZES, 1.25));
        if (m.kind === 'rect') { ui.setRange(radius, Math.round(m.radius / U)); fill.checked = !!m.fill; }
        if (m.kind === 'ellipse') fill.checked = !!m.fill;
        if (m.kind === 'magnify') { ui.setRange(zoom, m.zoom); ui.setRange(lens, Math.round(m.radius / U)); }
      }
      syncing = false;
      next.textContent = `Next callout: ${nextNumber()}`;
      for (const [t2, b] of Object.entries(btns)) b.classList.toggle('on', t2 === st.tool);
      ui.status(TOOLS.find((x) => x[0] === st.tool)[3]);
      buttons();
    }

    const btns = {};
    const setTool = (t) => { finishText(true); st.tool = t; if (t !== 'select') sel = -1; sync(); draw(); };
    for (const [t, title] of TOOLS) btns[t] = ui.tool(ui.icons[t], title, () => setTool(t), t === st.tool);
    ui.sep();
    const undoB = ui.tool('&#xE7A7;', 'Undo (Ctrl+Z)', undo);
    const redoB = ui.tool('&#xE7A6;', 'Redo (Ctrl+Y)', redo);
    const delB = ui.tool('&#xE74D;', 'Delete the selected mark (Delete)', del);
    function buttons() {
      undoB.disabled = hi <= 0 && snapshot() === hist[0];
      redoB.disabled = hi >= hist.length - 1;
      delB.disabled = sel < 0;
    }

    window.addEventListener('keydown', (e) => {
      if (ui.typing(e)) return;
      if (e.key === 'Escape' && (sel >= 0 || drag)) { e.preventDefault(); e.stopPropagation(); sel = -1; drag = null; sync(); draw(); return; }
      const key = e.key.toLowerCase();
      if (e.ctrlKey && key === 'z') { e.preventDefault(); e.shiftKey ? redo() : undo(); return; }
      if (e.ctrlKey && key === 'y') { e.preventDefault(); redo(); return; }
      if ((e.key === 'Delete' || e.key === 'Backspace') && sel >= 0) { e.preventDefault(); del(); return; }
      if (e.key.startsWith('Arrow') && marks[sel]) {
        e.preventDefault();
        const d = (e.shiftKey ? 10 : 1) / k, m = marks[sel], m0 = clone(m);
        moveBy(m, m0, e.key === 'ArrowLeft' ? -d : e.key === 'ArrowRight' ? d : 0, e.key === 'ArrowUp' ? -d : e.key === 'ArrowDown' ? d : 0);
        draw();
        commitSoon();
        return;
      }
      if (e.ctrlKey || e.altKey || e.metaKey) return;
      const t = TOOLS.find((x) => x[2] === key);
      if (t) setTool(t[0]);
    }, true);

    new ResizeObserver(place).observe(ctx.stage);
    ui.onTheme(draw);
    place();
    sync();

    const tidy = (m) => JSON.parse(JSON.stringify(m), (key, v) => typeof v === 'number' && !['r', 'g', 'b', 'a', 'number'].includes(key) ? r1(v) : v);
    return {
      params: () => { finishText(true); return { tool: 'annotate', marks: marks.map(tidy) }; },
      valid: () => marks.length > 0 || 'Draw on the image to add a mark',
    };
  },
};
