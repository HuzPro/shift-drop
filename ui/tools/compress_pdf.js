Editors.compress_pdf = {
  async mount(ctx) {
    const files = ctx.files, many = files.length > 1, f0 = files[0];
    const LEVELS = {
      Light: 'Tidies the file and gently recompresses images',
      Medium: 'Good for email; images stay clear on screen',
      Strong: 'Smallest file; images get noticeably softer',
    };
    const serial = ui.queue(1);
    const pages = (n) => n == null ? '' : n === 1 ? '1 page' : `${n} pages`;
    const stage = ui.el('div', many ? 'stage-fill' : 'cmp');
    ctx.stage.append(stage);
    let est = null, sub = null;

    if (!many) {
      const count = await sd.call('pdf_page_count', f0.path).catch(() => null);
      try {
        const im = await ui.img(await sd.call('pdf_render_page', f0.path, 0, 1200));
        im.className = 'shot page';
        stage.append(im);
        const place = () => {
          const r = ctx.stage.getBoundingClientRect();
          const k = ui.fit(im.naturalWidth, im.naturalHeight, r.width - 48, r.height - 150, 1);
          im.style.width = Math.round(im.naturalWidth * k) + 'px';
          im.style.height = Math.round(im.naturalHeight * k) + 'px';
        };
        new ResizeObserver(place).observe(ctx.stage);
        place();
      } catch { ui.empty(stage, 'No preview for this PDF', 'You can still compress it.'); }
      const pills = ui.el('div', 'pills static', `<div class="pill glass"><small>Original</small><b>${sd.fmtSize(f0.size)}</b><span>${pages(count) || 'PDF'}</span></div>
        <div class="pill glass good"><small>Saved copy</small><b class="e"></b><span class="a"></span></div>`);
      est = $('.e', pills);
      sub = $('.a', pills);
      stage.append(pills);
    } else {
      const total = files.reduce((a, f) => a + f.size, 0);
      stage.innerHTML = `<div class="list big"><div class="sum"><b>${files.length} PDFs</b><span class="dim">${sd.fmtSize(total)} in total</span></div></div>`;
      const thumbs = ui.queue(3);
      for (const f of files) {
        const li = ui.el('div', 'li', `<img class="thumb page" alt=""><div class="grow"><b></b><span>${sd.fmtSize(f.size)}</span></div>`);
        $('b', li).textContent = f.name;
        stage.firstElementChild.append(li);
        thumbs(() => sd.call('pdf_render_page', f.path, 0, 160)).then((p) => { const u = ui.url(p); if (u) $('img', li).src = u; }).catch(() => {});
        sd.call('pdf_page_count', f.path).then((n) => { $('span', li).textContent = `${pages(n)} · ${sd.fmtSize(f.size)}`; }).catch(() => {});
      }
    }

    const sq = ui.squeeze({ modes: ['level', 'percent', 'target_kb'], level: ctx.prefs.compress_level || 'Medium', size: f0.size, levels: LEVELS, onChange: () => update() });
    ui.note(many ? 'Each PDF gets the same settings. Target sizes apply to each file.' : 'Text stays sharp and searchable. Only images and wasted space are squeezed.');

    let gen = 0;
    const run = ui.debounce(async () => {
      const g = ++gen;
      est.textContent = 'Estimating…';
      est.classList.add('busy');
      sub.textContent = '';
      ui.status('');
      try {
        const s = await serial(() => g === gen ? sd.call('estimate', params(), f0.path) : null);
        if (g !== gen || s == null) return;
        est.textContent = 'about ' + sd.fmtSize(s);
        const pct = Math.round((1 - s / f0.size) * 100);
        sub.textContent = pct > 0 ? `${pct}% smaller` : pct < 0 ? 'Already well compressed' : 'about the same';
      } catch (e) {
        if (g !== gen) return;
        est.textContent = /small as it gets/.test(e.message) ? 'Already small' : 'No estimate';
        ui.status(e.message);
      }
      est.classList.remove('busy');
    }, 400);
    const params = () => ({ tool: 'compress', squeeze: sq.get(), max_side: null, format: null });
    const update = () => {
      if (!many) { if (sq.get()) run(); else { gen++; est.textContent = '—'; sub.textContent = ''; } }
      ui.check();
    };
    update();

    return {
      params,
      valid() {
        const s = sq.get();
        if (!s) return 'Enter a target size above 0';
        if (!many && s.mode === 'target_kb' && s.kb * 1024 >= f0.size) return `Pick a target smaller than the file (${sd.fmtSize(f0.size)})`;
        return true;
      },
    };
  },
};
