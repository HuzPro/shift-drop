Editors.collage = {
  async mount(ctx) {
    const BG = ['#ffffff', '#f2f2f7', '#1c1c1e', '#000000', '#ffe9d9', '#dcecff', '#e2f5e2', '#efe2ff'];
    const AUTO_W = 2400;
    const st = { layout: 'Grid', width: 0, spacing: 16, radius: 12, clear: false };
    const items = ctx.files.map((f) => ({ path: f.path, name: f.name, img: null, a: 1.5, url: null }));
    const thumbs = ui.queue(3);

    const cv = ui.el('canvas', 'collage');
    ctx.stage.append(cv);

    ui.seg('Layout', [['Grid', 'Grid'], ['Row', 'Row'], ['Column', 'Column'], ['Featured', 'Featured']], st.layout, (v) => { st.layout = v; rows(); draw(); });
    ui.choice('Width', [['0', 'Auto'], ['1200', '1200'], ['1920', '1920'], ['2400', '2400'], ['3840', '3840']], '0', (v) => { st.width = +v; draw(); });
    const sp = ui.range('Spacing', 0, 100, st.spacing, 1, (v) => v + ' px');
    sp.addEventListener('input', () => { st.spacing = +sp.value; draw(); });
    const rd = ui.range('Corner radius', 0, 100, st.radius, 1, (v) => v ? v + ' px' : 'Square');
    rd.addEventListener('input', () => { st.radius = +rd.value; draw(); });
    const bg = ui.swatches('Background', BG, BG[0], () => draw());
    const clear = ui.toggle('Transparent background', false);
    clear.addEventListener('change', () => { st.clear = clear.checked; bg.el.classList.toggle('off', st.clear); draw(); });

    ui.heading('Order');
    const list = ui.el('div', 'list order');
    ctx.panel.append(list);
    ui.note('Drag to reorder, or focus a row and press Alt+Up or Alt+Down.');

    function rows() {
      list.replaceChildren(...items.map((it, i) => {
        const li = it.li || (it.li = ui.el('div', 'li', `<span class="grab">${ui.icons.grip}</span><img class="thumb" alt=""><div class="grow"><b></b><span></span></div><button class="icon" title="Leave out">&#xE711;</button>`));
        li.tabIndex = 0;
        li.item = it;
        $('b', li).textContent = it.name;
        $('.grow span', li).textContent = i === 0 && st.layout === 'Featured' ? 'Featured' : `#${i + 1}`;
        if (it.url) $('img', li).src = it.url;
        const x = $('button', li);
        x.disabled = items.length <= 2;
        x.onclick = () => { items.splice(items.indexOf(it), 1); rows(); draw(); ui.check(); };
        return li;
      }));
    }
    ui.sortable(list, () => {
      const order = [...list.children].map((li) => li.item);
      items.splice(0, items.length, ...order);
      rows();
      draw();
    }, { scroller: ctx.panel });

    function layout(W) {
      const s = st.spacing, n = items.length, sum = (a) => a.reduce((t, it) => t + it.a, 0), cells = [];
      if (st.layout === 'Row') {
        const h = Math.max(1, (W - s * (n + 1)) / sum(items));
        let x = s;
        for (const it of items) { cells.push([x, s, it.a * h, h, false]); x += it.a * h + s; }
        return [cells, h + 2 * s];
      }
      if (st.layout === 'Column') {
        const w = Math.max(1, W - 2 * s);
        let y = s;
        for (const it of items) { cells.push([s, y, w, w / it.a, false]); y += w / it.a + s; }
        return [cells, y];
      }
      if (st.layout === 'Featured') {
        const w0 = Math.max(1, W - 2 * s), h0 = w0 / ui.clamp(items[0].a, 0.75, 2.2), rest = items.slice(1);
        cells.push([s, s, w0, h0, true]);
        if (!rest.length) return [cells, h0 + 2 * s];
        const hr = Math.max(1, (W - s * (rest.length + 1)) / sum(rest));
        let x = s;
        for (const it of rest) { cells.push([x, 2 * s + h0, it.a * hr, hr, false]); x += it.a * hr + s; }
        return [cells, 3 * s + h0 + hr];
      }
      const cols = Math.ceil(Math.sqrt(n)), rowsN = Math.ceil(n / cols);
      const cw = Math.max(1, (W - s * (cols + 1)) / cols), ch = cw / ui.clamp(sum(items) / n, 0.66, 1.6);
      items.forEach((_, i) => cells.push([s + (i % cols) * (cw + s), s + Math.floor(i / cols) * (ch + s), cw, ch, true]));
      return [cells, s + rowsN * (ch + s)];
    }

    let queued = false;
    const draw = () => {
      if (queued) return;
      queued = true;
      requestAnimationFrame(() => { queued = false; paint(); });
    };
    function paint() {
      const W = st.width || AUTO_W, [cells, Hout] = layout(W);
      const r = ctx.stage.getBoundingClientRect(), dpr = devicePixelRatio || 1;
      const z = ui.fit(W, Hout, r.width - 48, r.height - 48, 1);
      cv.style.width = W * z + 'px';
      cv.style.height = Hout * z + 'px';
      cv.width = Math.max(1, Math.round(W * z * dpr));
      cv.height = Math.max(1, Math.round(Hout * z * dpr));
      const c = cv.getContext('2d'), q = z * dpr;
      c.setTransform(1, 0, 0, 1, 0, 0);
      c.clearRect(0, 0, cv.width, cv.height);
      if (!st.clear) { c.fillStyle = bg.get(); c.fillRect(0, 0, cv.width, cv.height); }
      else {
        const t = 10 * dpr;
        for (let y = 0; y * t < cv.height; y++) for (let x = 0; x * t < cv.width; x++) { c.fillStyle = (x + y) % 2 ? '#d9d9de' : '#f4f4f7'; c.fillRect(x * t, y * t, t, t); }
      }
      cells.forEach(([x, y, w, h, crop], i) => {
        const it = items[i];
        c.save();
        c.beginPath();
        c.roundRect(x * q, y * q, w * q, h * q, Math.min(st.radius, w / 2, h / 2) * q);
        c.clip();
        if (it.img) {
          const iw = it.img.naturalWidth, ih = it.img.naturalHeight;
          const sc = crop ? Math.max(w / iw, h / ih) : Math.min(w / iw, h / ih);
          const dw = iw * sc, dh = ih * sc;
          c.drawImage(it.img, (x + (w - dw) / 2) * q, (y + (h - dh) / 2) * q, dw * q, dh * q);
        } else {
          c.fillStyle = 'rgba(128,128,128,.25)';
          c.fill();
        }
        c.restore();
      });
      ui.status(`${st.width ? '' : 'About '}${W} × ${Math.round(Hout)} px · ${items.length} images`);
    }

    for (const it of items) {
      thumbs(async () => {
        it.img = await ui.preview(it.path, 400);
        it.a = it.img.naturalWidth / Math.max(1, it.img.naturalHeight) || 1.5;
        it.url = it.img.src;
        if (it.li) $('img', it.li).src = it.url;
        draw();
      }).catch(() => { if (it.li) $('img', it.li).classList.add('none'); });
    }
    rows();
    new ResizeObserver(draw).observe(ctx.stage);
    paint();

    return {
      params: () => ({
        tool: 'collage',
        order: items.map((it) => it.path),
        layout: st.layout,
        width: st.width,
        spacing: st.spacing,
        radius: st.radius,
        background: st.clear ? { ...bg.rgba(), a: 0 } : bg.rgba(),
      }),
      valid: () => items.length >= 2 || 'A collage needs at least two images',
    };
  },
};
