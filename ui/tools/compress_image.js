Editors.compress_image = {
  async mount(ctx) {
    const files = ctx.files, many = files.length > 1, f0 = files[0];
    const ext = (n) => (n.split('.').pop() || '').toUpperCase();
    let maxSide = null, format = null;
    const LEVELS = { Light: 'Barely visible changes, modest savings', Medium: 'Good balance for sharing and the web', Strong: 'Smallest files, a little softer' };
    const SIDES = [3840, 2560, 1920, 1280];
    // ponytail: estimates run one at a time through the real encoder, so the list only estimates the first few
    const ESTIMATE_MAX = 8;
    const serial = ui.queue(1);

    const stage = ui.el('div', many ? 'stage-fill' : 'cmp');
    ctx.stage.append(stage);
    let dims = null, est = null, after = null;

    if (!many) {
      const pills = ui.el('div', 'pills static', `<div class="pill glass"><small>Original</small><b>${sd.fmtSize(f0.size)}</b><span class="o"></span></div>
        <div class="pill glass good"><small>Saved copy</small><b class="e">Estimating…</b><span class="a"></span></div>`);
      est = $('.e', pills);
      after = $('.a', pills);
      try {
        const [im, d] = await Promise.all([ui.preview(f0.path, 1800), sd.call('image_dimensions', f0.path).catch(() => null)]);
        dims = d;
        im.className = 'shot';
        stage.append(im);
        const place = () => {
          const r = ctx.stage.getBoundingClientRect();
          const k = ui.fit(im.naturalWidth, im.naturalHeight, r.width - 48, r.height - 150, 1);
          im.style.width = Math.round(im.naturalWidth * k) + 'px';
          im.style.height = Math.round(im.naturalHeight * k) + 'px';
        };
        new ResizeObserver(place).observe(ctx.stage);
        place();
      } catch (e) {
        ui.empty(stage, 'No preview for this image', 'You can still compress it.');
      }
      $('.o', pills).textContent = [dims ? `${dims[0]} × ${dims[1]}` : '', ext(f0.name)].filter(Boolean).join(' · ');
      stage.append(pills);
    } else {
      const total = files.reduce((a, f) => a + f.size, 0);
      stage.innerHTML = `<div class="list big"><div class="sum"><b>${files.length} images</b><span class="dim">${sd.fmtSize(total)} in total</span><span class="spacer"></span><b class="e"></b></div></div>`;
      const list = $('.list', stage);
      est = $('.sum .e', stage);
      const thumbs = ui.queue(3);
      files.forEach((f, i) => {
        const li = ui.el('div', 'li', `<img class="thumb" alt=""><div class="grow"><b></b><span>${sd.fmtSize(f.size)} · ${ext(f.name)}</span></div><span class="out dim">${i < ESTIMATE_MAX ? '' : '—'}</span>`);
        $('b', li).textContent = f.name;
        list.append(li);
        const img = $('img', li);
        thumbs(() => sd.call('image_preview', f.path, 160)).then((p) => { const u = ui.url(p); if (u) img.src = u; }).catch(() => img.classList.add('none'));
      });
    }

    const sq = ui.squeeze({ modes: ['quality', 'percent', 'target_kb', 'level'], level: ctx.prefs.compress_level || 'Medium', size: f0.size, levels: LEVELS, onChange: () => update() });
    const side = ui.choice('Longest side', [['orig', 'Original'], ...SIDES.map((s) => [String(s), String(s)]), ['custom', 'Custom']], 'orig', (v) => {
      sideIn.closest('.field').hidden = v !== 'custom';
      maxSide = v === 'orig' ? null : v === 'custom' ? ui.num(sideIn) : +v;
      update();
    });
    const sideIn = ui.number('Custom longest side', dims ? Math.round(Math.max(...dims) / 2) : 1600, { min: 16, max: 65535, unit: 'px' });
    sideIn.closest('.field').hidden = true;
    sideIn.addEventListener('input', () => { maxSide = ui.num(sideIn); update(); });
    if (dims) {
      const long = Math.max(...dims);
      side.el.querySelectorAll('button').forEach((b) => { if (+b.dataset.v >= long) { b.disabled = true; b.title = 'The image is already smaller'; } });
    }
    ui.choice('Format', [['keep', 'Keep'], ['Jpg', 'JPG'], ['Webp', 'WEBP'], ['Avif', 'AVIF'], ['Png', 'PNG']], 'keep', (v) => {
      format = v === 'keep' ? null : v;
      fmtNote.hidden = format !== 'Png';
      update();
    });
    const fmtNote = ui.note('PNG is lossless, so the squeeze setting mostly trims colours and metadata.');
    fmtNote.hidden = true;
    ui.note('Originals are never changed. The smaller copy is saved beside each one.');

    const sideOk = () => maxSide === null || (Number.isInteger(maxSide) && maxSide >= 16);
    const params = () => ({ tool: 'compress', squeeze: sq.get(), max_side: sideOk() ? maxSide : null, format });
    const outDims = () => {
      if (!dims) return '';
      const long = Math.max(...dims), k = maxSide && maxSide < long ? maxSide / long : 1;
      return `${Math.round(dims[0] * k)} × ${Math.round(dims[1] * k)}`;
    };

    let gen = 0;
    const run = ui.debounce(async () => {
      const g = ++gen, p = params();
      if (!many) {
        est.textContent = 'Estimating…';
        est.classList.add('busy');
        ui.status('');
        try {
          const s = await serial(() => g === gen ? sd.call('estimate', p, f0.path) : null);
          if (g !== gen || s == null) return;
          const pct = Math.round((1 - s / f0.size) * 100);
          est.textContent = 'about ' + sd.fmtSize(s);
          after.textContent = [pct > 0 ? `${pct}% smaller` : pct < 0 ? `${-pct}% larger` : 'about the same', outDims(), format ? ext('x.' + format) : ext(f0.name)].filter(Boolean).join(' · ');
        } catch (e) {
          if (g !== gen) return;
          est.textContent = /small as it gets/.test(e.message) ? 'Already small' : 'No estimate';
          ui.status(e.message);
          after.textContent = [outDims(), format ? ext('x.' + format) : ext(f0.name)].filter(Boolean).join(' · ');
        }
        est.classList.remove('busy');
        return;
      }
      const rows = [...stage.querySelectorAll('.li')];
      let before = 0, got = 0;
      est.textContent = 'Estimating…';
      for (let i = 0; i < Math.min(files.length, ESTIMATE_MAX); i++) {
        const out = $('.out', rows[i]);
        out.textContent = '…';
        try {
          const s = await serial(() => g === gen ? sd.call('estimate', p, files[i].path) : null);
          if (g !== gen) return;
          if (s == null) continue;
          out.textContent = ui.saving(files[i].size, s);
          before += files[i].size;
          got += s;
        } catch (e) { if (g !== gen) return; out.textContent = /small as it gets/.test(e.message) ? 'Already small' : 'No estimate'; }
      }
      est.textContent = before ? `about ${Math.round((1 - got / before) * 100)}% smaller` : '';
    }, 400);
    const update = () => {
      if (sq.get() && sideOk()) run(); else { gen++; if (est) est.textContent = '—'; }
      ui.check();
    };
    update();

    return {
      params,
      valid() {
        const s = sq.get();
        if (!s) return 'Enter a target size above 0';
        if (!many && s.mode === 'target_kb' && s.kb * 1024 >= f0.size) return `Pick a target smaller than the file (${sd.fmtSize(f0.size)})`;
        return sideOk() ? true : 'Enter a longest side of at least 16 px';
      },
    };
  },
};
