Editors.redact_image = {
  async mount(ctx) {
    const file = ctx.files[0];
    const [img, dims] = await Promise.all([ui.preview(file.path, 1800), sd.call('image_dimensions', file.path).catch(() => null)]);
    const W = dims ? dims[0] : img.naturalWidth, H = dims ? dims[1] : img.naturalHeight;
    const COLORS = ['#000000', '#ffffff', '#8e8e93', '#ff3b30', '#ffcc00', '#34c759', '#0a84ff', '#af52de'];
    let cover = 'solid', k = 1, words = [];

    const wrap = ui.el('div', 'canvas-wrap');
    img.className = 'base';
    const ov = ui.el('div', 'overlay draw');
    wrap.append(img, ov);
    ctx.stage.append(wrap);

    const bx = ui.boxes(ov, {
      size: () => [W, H],
      k: () => k,
      look: () => ({ cover, color: colour.get() }),
      onChange: () => { count(); ui.check(); },
      onRemove: (b) => { if (b.word != null) { const c = list.querySelector(`[data-w="${b.word}"] input`); if (c) c.checked = false; } },
    });
    const place = () => {
      const r = ctx.stage.getBoundingClientRect();
      k = ui.fit(W, H, r.width - 48, r.height - 48, 1.5);
      img.style.width = W * k + 'px';
      img.style.height = H * k + 'px';
      bx.layout();
    };

    ui.seg('Cover with', [['solid', 'Solid colour'], ['blur', 'Blur'], ['pixelate', 'Pixelate']], cover, (v) => { cover = v; colour.el.hidden = v !== 'solid'; bx.layout(); });
    const colour = ui.swatches('Colour', COLORS, COLORS[0], () => bx.layout());

    ui.heading('Find automatically');
    const finds = ui.field('', '<div class="pair"><button class="faces">Find faces</button><button class="text">Find text</button></div>');
    const facesB = $('.faces', finds), textB = $('.text', finds);
    const search = ui.field('Words in the image', '<div class="num"><input type="text" placeholder="Search, then Enter"><button class="add">Add all</button></div><div class="words scroll"></div>');
    search.hidden = true;
    const term = $('input', search), list = $('.words', search), addAll = $('.add', search);
    const found = ui.note('');
    const total = ui.note('');
    const clear = ui.el('button', 'ghost full', 'Remove all boxes');
    clear.onclick = () => { bx.clear(); list.querySelectorAll('input').forEach((c) => c.checked = false); };
    ctx.panel.append(clear);
    ui.note('Drag on the image to cover an area. Drag a box to move it, its corners to resize, Delete removes it.');

    const pad = (r, f) => {
      const p = Math.min(r.w, r.h) * f;
      const x = ui.clamp(r.x - p, 0, W), y = ui.clamp(r.y - p, 0, H);
      return { x, y, w: Math.min(W - x, r.w + p * 2), h: Math.min(H - y, r.h + p * 2) };
    };
    const overlap = (a, b) => {
      const w = Math.min(a.x + a.w, b.x + b.w) - Math.max(a.x, b.x), h = Math.min(a.y + a.h, b.y + b.h) - Math.max(a.y, b.y);
      return w > 0 && h > 0 ? w * h / Math.min(a.w * a.h, b.w * b.h) : 0;
    };
    const busy = async (b, label, fn) => {
      const was = b.textContent;
      b.disabled = true;
      b.innerHTML = `<span class="spinner sm"></span>${label}`;
      try { await fn(); } finally { b.disabled = false; b.textContent = was; }
    };
    facesB.onclick = () => busy(facesB, 'Looking…', async () => {
      try {
        const faces = await sd.call('detect_faces', file.path);
        let added = 0;
        for (const f of faces) {
          const r = pad(f, 0.08);
          if (r.w > 0 && r.h > 0 && !bx.list.some((b) => overlap(b, r) > 0.6)) { bx.list.push(r); added++; }
        }
        bx.layout();
        count();
        found.textContent = !faces.length ? 'No faces found.' : added ? `Covered ${added} ${added === 1 ? 'face' : 'faces'}.` : 'Those faces are already covered.';
      } catch (e) { found.textContent = "Couldn't look for faces: " + e.message; }
      ui.check();
    });
    const toggleWord = (i, on) => {
      const at = bx.list.findIndex((b) => b.word === i);
      if (on && at < 0) bx.list.push({ ...pad(words[i][1], 0.15), word: i });
      if (!on && at >= 0) bx.list.splice(at, 1);
    };
    textB.onclick = () => busy(textB, 'Reading…', async () => {
      try {
        words = (await sd.call('detect_text', file.path)).filter(([t, r]) => String(t).trim() && r.w > 0 && r.h > 0);
        list.innerHTML = '';
        words.forEach(([t], i) => {
          const row = ui.el('label', 'word', '<input type="checkbox"><span></span>');
          row.dataset.w = i;
          $('span', row).textContent = t;
          $('input', row).checked = bx.list.some((b) => b.word === i);
          $('input', row).addEventListener('change', (e) => { toggleWord(i, e.target.checked); bx.layout(); count(); });
          list.append(row);
        });
        search.hidden = !words.length;
        found.textContent = words.length ? `Found ${words.length} ${words.length === 1 ? 'word' : 'words'}. Tick the ones to hide.` : 'No text found.';
        term.focus();
      } catch (e) { found.textContent = "Couldn't read the text: " + e.message; }
      ui.check();
    });
    const matches = () => {
      const q = term.value.trim().toLowerCase();
      return q ? words.map((w, i) => [String(w[0]).toLowerCase(), i]).filter(([t]) => t.includes(q)).map(([, i]) => i) : [];
    };
    const filter = () => {
      const q = term.value.trim().toLowerCase(), hits = new Set(matches());
      list.querySelectorAll('.word').forEach((row) => { row.hidden = !!q && !hits.has(+row.dataset.w); });
      addAll.textContent = q ? `Add ${hits.size}` : 'Add all';
      addAll.disabled = !!q && !hits.size;
    };
    term.addEventListener('input', filter);
    const addMatches = () => {
      const hits = term.value.trim() ? matches() : words.map((_, i) => i);
      for (const i of hits) { toggleWord(i, true); const c = list.querySelector(`[data-w="${i}"] input`); if (c) c.checked = true; }
      bx.layout();
      count();
      found.textContent = `Covered ${hits.length} ${hits.length === 1 ? 'match' : 'matches'}.`;
      ui.check();
    };
    addAll.onclick = addMatches;
    term.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); addMatches(); } });
    function count() {
      const n = bx.list.length;
      total.textContent = n ? `${n} ${n === 1 ? 'area' : 'areas'} will be covered.` : '';
      clear.hidden = !n;
    }

    new ResizeObserver(place).observe(ctx.stage);
    place();
    count();
    ui.status('Drag over anything you want to hide');

    const r = (v) => Math.round(v * 10) / 10;
    return {
      params: () => ({
        tool: 'redact_image',
        areas: bx.list.map((b) => ({ x: r(b.x), y: r(b.y), w: r(b.w), h: r(b.h) })),
        cover: { kind: cover },
        color: colour.rgba(),
      }),
      valid: () => bx.list.length > 0 || 'Drag over what you want to hide, or use Find faces',
    };
  },
};
