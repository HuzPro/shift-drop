Editors.redact_pdf = {
  async mount(ctx) {
    const file = ctx.files[0];
    const count = await sd.call('pdf_page_count', file.path);
    if (!(count > 0)) throw new Error('This PDF has no pages');
    const COLORS = ['#000000', '#ffffff', '#8e8e93', '#ff3b30', '#ffcc00', '#34c759', '#0a84ff', '#af52de'];
    const boxes = Array.from({ length: count }, () => []);
    const sizes = new Map(), renders = new Map(), q = ui.queue(3);
    let page = 0, k = 1, size = [612, 792], gen = 0;
    const terms = [];

    const stage = ui.el('div', 'pdfx', '<div class="side scroll"></div><div class="view scroll"><div class="canvas-wrap page"><img alt=""><div class="overlay draw"></div></div></div>');
    ctx.stage.append(stage);
    const side = $('.side', stage), view = $('.view', stage), wrap = $('.page', stage), img = $('img', wrap), ov = $('.overlay', wrap);

    const pageSize = (i) => {
      if (!sizes.has(i)) sizes.set(i, sd.call('pdf_page_size', file.path, i).catch(() => [612, 792]));
      return sizes.get(i);
    };
    const bx = ui.boxes(ov, {
      size: () => size,
      k: () => k,
      look: () => ({ cover: 'solid', color: colour.get() }),
      onChange: () => { badges(); ui.check(); },
      onRemove: () => badges(),
    });
    bx.list = boxes[0];

    // page thumbnails, loaded as they scroll into view
    const io = new IntersectionObserver((es) => {
      for (const e of es) {
        if (!e.isIntersecting) continue;
        io.unobserve(e.target);
        const i = +e.target.dataset.p;
        q(() => sd.call('pdf_render_page', file.path, i, 180)).then((p) => { const u = ui.url(p); if (u) $('img', e.target).src = u; }).catch(() => e.target.classList.add('blank'));
      }
    }, { root: side, rootMargin: '400px' });
    for (let i = 0; i < count; i++) {
      const t = ui.el('button', 'pg', `<img alt=""><span>${i + 1}</span><i></i>`);
      t.dataset.p = i;
      t.title = `Page ${i + 1}`;
      t.onclick = () => show(i);
      side.append(t);
      io.observe(t);
    }

    async function show(i) {
      const g = ++gen;
      page = ui.clamp(i, 0, count - 1);
      side.querySelectorAll('.pg').forEach((t) => t.classList.toggle('on', +t.dataset.p === page));
      const cur = side.children[page];
      if (cur && cur.scrollIntoView) cur.scrollIntoView({ block: 'nearest' });
      bx.list = boxes[page];
      bx.sel = -1;
      wrap.classList.add('loading');
      if (!renders.has(page)) renders.set(page, sd.call('pdf_render_page', file.path, page, 1400).then((p) => ui.url(p)).catch(() => null));
      const [u, sz] = await Promise.all([renders.get(page), pageSize(page)]);
      if (g !== gen) return;
      size = sz;
      wrap.classList.toggle('blank', !u);
      if (u) img.src = u; else img.removeAttribute('src');
      wrap.classList.remove('loading');
      place();
      ui.status(`Page ${page + 1} of ${count}`);
    }
    function place() {
      const r = view.getBoundingClientRect();
      k = ui.fit(size[0], size[1], r.width - 40, Math.max(r.height - 40, 200), 3);
      wrap.style.width = size[0] * k + 'px';
      wrap.style.height = size[1] * k + 'px';
      bx.layout();
    }
    function badges() {
      side.querySelectorAll('.pg').forEach((t) => { const n = boxes[+t.dataset.p].length; $('i', t).textContent = n || ''; });
      const total = boxes.reduce((a, b) => a + b.length, 0), pagesWith = boxes.filter((b) => b.length).length;
      chipsPaint();
      sum.textContent = total ? `${total} ${total === 1 ? 'area' : 'areas'} on ${pagesWith} ${pagesWith === 1 ? 'page' : 'pages'} will be blacked out.` : '';
      clear.hidden = !total;
    }

    const find = ui.field('Find and cover text', '<div class="num"><input type="text" placeholder="A word or phrase" spellcheck="false"><button>Find</button></div>');
    const term = $('input', find), findB = $('button', find);
    const result = ui.note('');
    const chips = ui.el('div', 'chips');
    ctx.panel.append(chips);
    const colour = ui.swatches('Cover colour', COLORS, COLORS[0], () => bx.layout());
    const sum = ui.note('');
    const clear = ui.el('button', 'ghost full', 'Remove all boxes');
    clear.onclick = () => { boxes.forEach((b) => { b.length = 0; }); terms.length = 0; chipsPaint(); bx.layout(); badges(); ui.check(); };
    ctx.panel.append(clear);
    ui.note('Drag on the page to cover anything. Page Up and Page Down change pages. The text under each box is removed, not just hidden.');

    const overlap = (a, b) => {
      const w = Math.min(a.x + a.w, b.x + b.w) - Math.max(a.x, b.x), h = Math.min(a.y + a.h, b.y + b.h) - Math.max(a.y, b.y);
      return w > 0 && h > 0 ? w * h / Math.min(a.w * a.h, b.w * b.h) : 0;
    };
    function chipsPaint() {
      for (const t of terms) t.n = boxes.reduce((a, list) => a + list.filter((b) => b.term === t.text).length, 0);
      for (let i = terms.length - 1; i >= 0; i--) if (!terms[i].n) terms.splice(i, 1);
      chips.replaceChildren(...terms.map((t) => {
        const c = ui.el('span', 'chip', '<b></b><span></span><button class="icon" title="Uncover these">&#xE711;</button>');
        $('b', c).textContent = t.text;
        $('span', c).textContent = t.n;
        $('button', c).onclick = () => {
          boxes.forEach((list) => { for (let i = list.length - 1; i >= 0; i--) if (list[i].term === t.text) list.splice(i, 1); });
          terms.splice(terms.indexOf(t), 1);
          chipsPaint();
          bx.sel = -1;
          bx.layout();
          badges();
          ui.check();
        };
        return c;
      }));
    }
    async function search() {
      const text = term.value.trim();
      if (!text) return;
      findB.disabled = true;
      result.textContent = 'Searching…';
      try {
        const hits = await sd.call('pdf_find_text', file.path, text);
        let added = 0;
        const pagesHit = new Set();
        for (const [p, r] of hits) {
          if (!(p >= 0 && p < count) || !(r.w > 0 && r.h > 0)) continue;
          pagesHit.add(p);
          const b = { x: r.x - 1, y: r.y - 1, w: r.w + 2, h: r.h + 2, term: text.toLowerCase() };
          if (!boxes[p].some((x) => overlap(x, b) > 0.8)) { boxes[p].push(b); added++; }
        }
        if (added && !terms.some((t) => t.text === text.toLowerCase())) terms.push({ text: text.toLowerCase(), n: added });
        result.textContent = !hits.length ? `No matches for “${text}”.` : `Found ${hits.length} ${hits.length === 1 ? 'match' : 'matches'} on ${pagesHit.size} ${pagesHit.size === 1 ? 'page' : 'pages'}${added < hits.length ? `, ${hits.length - added} already covered` : ''}.`;
        if (added && !boxes[page].length) show([...pagesHit][0]);
        term.select();
      } catch (e) { result.textContent = "Couldn't search this PDF: " + e.message; }
      findB.disabled = false;
      chipsPaint();
      bx.layout();
      badges();
      ui.check();
    }
    findB.onclick = search;
    term.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); search(); } });

    document.addEventListener('keydown', (e) => {
      if (ui.typing(e)) return;
      if (e.key === 'PageDown') { e.preventDefault(); show(page + 1); }
      if (e.key === 'PageUp') { e.preventDefault(); show(page - 1); }
    });
    new ResizeObserver(place).observe(view);
    await show(0);
    badges();

    const r = (v) => Math.round(v * 100) / 100;
    return {
      params: () => ({
        tool: 'redact_pdf',
        areas: boxes.flatMap((list, p) => list.map((b) => [p, { x: r(b.x), y: r(b.y), w: r(b.w), h: r(b.h) }])),
        terms: [],
        color: colour.rgba(),
      }),
      valid: () => boxes.some((b) => b.length) || 'Drag over what to hide, or find a word to cover it everywhere',
    };
  },
};
